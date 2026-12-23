//! Salud de la ventana de contexto, relevo entre proveedores y poda de resultados.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::sistema;

pub const MAX_INLINE_OBSERVACION_BYTES: usize = 4096;
const MAX_LINEAS_RANGO: usize = 250;
const RETENCION_SCRATCH_SEGS: u64 = 7 * 24 * 3600;

fn ahora_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn mtime_ns_de(ruta: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(ruta).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

fn resolver_ruta_hilo(cwd: &str, ruta_raw: &str) -> Option<PathBuf> {
    let limpia = ruta_raw.trim();
    if limpia.is_empty() {
        return None;
    }
    let expandida = if let Some(rest) = limpia.strip_prefix("~/") {
        sistema::home().join(rest)
    } else {
        let p = Path::new(limpia);
        if p.is_absolute() {
            p.to_path_buf()
        } else if !cwd.trim().is_empty() {
            Path::new(cwd).join(p)
        } else {
            return None;
        }
    };
    Some(expandida)
}

#[derive(Debug, Clone)]
struct RegistroLecturaArchivo {
    mtime_ns: u128,
    tamano: u64,
    lecturas: u32,
}

#[derive(Debug, Default, Clone)]
struct EstadoContextoHilo {
    cwd: String,
    archivos_leidos: HashMap<PathBuf, RegistroLecturaArchivo>,
    bytes_herramientas: u64,
    bytes_salidas_largas: u64,
    bytes_dialogo: u64,
    errores_consecutivos: u32,
    errores_totales: u32,
    ultimo_comando_test: Option<String>,
    ultimo_error_tool: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PesosSaludInput {
    pub peso_stale: Option<f64>,
    pub peso_ruido: Option<f64>,
    pub alerta_rot_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaludContextoReporte {
    pub hilo_id: String,
    pub score: f64,
    pub semaforo: String,
    pub ventana_pct: f64,
    pub usados_tokens: u64,
    pub ventana_tokens: u64,
    pub stale_reads: usize,
    pub archivos_desactualizados: Vec<String>,
    pub lecturas_rastreadas: usize,
    pub ratio_ruido_pct: f64,
    pub errores_consecutivos: u32,
    pub penalizaciones: DesglosePenalizaciones,
    pub accion_sugerida: String,
    pub motivo_alerta: Option<String>,

    #[serde(default)]
    pub zero_token_relay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesglosePenalizaciones {
    pub volumen: f64,
    pub lecturas_obsoletas: f64,
    pub ruido_herramientas: f64,
    pub errores_recientes: f64,
}

#[derive(Default)]
pub struct MotorContexto {
    hilos: Mutex<HashMap<String, EstadoContextoHilo>>,
}

impl MotorContexto {
    pub fn nuevo() -> Arc<Self> {
        let m = Arc::new(Self {
            hilos: Mutex::new(HashMap::new()),
        });
        let _ = limpiar_scratch_antiguo();
        m
    }

    pub fn reiniciar_hilo(&self, hilo_id: &str, cwd: Option<&str>) {
        let mut g = self.hilos.lock().unwrap();
        let st = g.entry(hilo_id.to_owned()).or_default();
        let cwd_prev = st.cwd.clone();
        *st = EstadoContextoHilo {
            cwd: cwd.map(str::to_owned).unwrap_or(cwd_prev),
            ..Default::default()
        };
    }

    pub fn registrar_evento_herramienta(
        &self,
        hilo_id: &str,
        cwd: &str,
        tipo: &str,
        rutas: &[String],
        bytes_salida: u64,
        es_error: bool,
        resumen_texto: Option<&str>,
    ) {
        let mut g = self.hilos.lock().unwrap();
        let st = g.entry(hilo_id.to_owned()).or_default();
        if !cwd.trim().is_empty() {
            st.cwd = cwd.to_owned();
        }
        let base_cwd = st.cwd.clone();

        match tipo {
            "read" => {
                for r in rutas {
                    if let Some(pb) = resolver_ruta_hilo(&base_cwd, r) {
                        if let Some((mtime_ns, tamano)) = mtime_ns_de(&pb) {
                            let entry = st
                                .archivos_leidos
                                .entry(pb)
                                .or_insert(RegistroLecturaArchivo {
                                    mtime_ns,
                                    tamano,
                                    lecturas: 0,
                                });
                            entry.mtime_ns = mtime_ns;
                            entry.tamano = tamano;
                            entry.lecturas = entry.lecturas.saturating_add(1);
                        }
                    }
                }
            }
            "edit" => {
                for r in rutas {
                    if let Some(pb) = resolver_ruta_hilo(&base_cwd, r) {
                        if let Some((mtime_ns, tamano)) = mtime_ns_de(&pb) {
                            let entry = st
                                .archivos_leidos
                                .entry(pb)
                                .or_insert(RegistroLecturaArchivo {
                                    mtime_ns,
                                    tamano,
                                    lecturas: 1,
                                });

                            entry.mtime_ns = mtime_ns;
                            entry.tamano = tamano;
                        }
                    }
                }
            }
            "cmd" => {
                if let Some(cmd) = resumen_texto.map(str::trim).filter(|s| !s.is_empty()) {
                    let lower = cmd.to_ascii_lowercase();
                    if lower.contains("test")
                        || lower.contains("check")
                        || lower.contains("pytest")
                        || lower.contains("vitest")
                        || lower.contains("jest")
                        || lower.contains("node --check")
                        || lower.contains("clippy")
                    {
                        st.ultimo_comando_test = Some(truncar_seguro(cmd, 220));
                    }
                }
            }
            "dialogo" => {
                st.bytes_dialogo = st.bytes_dialogo.saturating_add(bytes_salida);
            }
            _ => {}
        }

        if tipo != "dialogo" && bytes_salida > 0 {
            st.bytes_herramientas = st.bytes_herramientas.saturating_add(bytes_salida);
            if bytes_salida > MAX_INLINE_OBSERVACION_BYTES as u64 {
                st.bytes_salidas_largas = st
                    .bytes_salidas_largas
                    .saturating_add(bytes_salida - MAX_INLINE_OBSERVACION_BYTES as u64);
            }
        }

        if tipo == "tool_output" {
            if es_error {
                st.errores_consecutivos = st.errores_consecutivos.saturating_add(1);
                st.errores_totales = st.errores_totales.saturating_add(1);
                if let Some(err) = resumen_texto.map(str::trim).filter(|s| !s.is_empty()) {
                    st.ultimo_error_tool =
                        Some(super::telemetria::sanitizar_texto_telemetria(&truncar_seguro(err, 280)));
                }
            } else {
                st.errores_consecutivos = 0;
            }
        }
    }

    pub fn evaluar_salud(
        &self,
        hilo_id: &str,
        cwd: &str,
        usados_tokens: u64,
        ventana_tokens: u64,
        pesos: Option<PesosSaludInput>,
    ) -> SaludContextoReporte {
        let snapshot_hilo = {
            let mut g = self.hilos.lock().unwrap();
            let st = g.entry(hilo_id.to_owned()).or_default();
            if !cwd.trim().is_empty() && st.cwd.is_empty() {
                st.cwd = cwd.to_owned();
            }
            st.clone()
        };

        let base_cwd = if !cwd.trim().is_empty() {
            cwd
        } else {
            snapshot_hilo.cwd.as_str()
        };

        let mut archivos_desactualizados = Vec::new();
        for (pb, reg) in &snapshot_hilo.archivos_leidos {
            let cambio = match mtime_ns_de(pb) {
                Some((m_actual, t_actual)) => m_actual != reg.mtime_ns || t_actual != reg.tamano,
                None => true,
            };
            if cambio {
                let rel = if !base_cwd.is_empty() {
                    pb.strip_prefix(base_cwd)
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| pb.to_string_lossy().into_owned())
                } else {
                    pb.to_string_lossy().into_owned()
                };
                archivos_desactualizados.push(rel);
            }
        }
        archivos_desactualizados.sort();

        let ventana_pct = if ventana_tokens > 0 {
            ((usados_tokens as f64 / ventana_tokens as f64) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };

        let p_vol = calcular_penalizacion_volumen(ventana_pct);
        let stale_reads = archivos_desactualizados.len();
        let p_stale = ((stale_reads as f64) * 28.0).clamp(0.0, 100.0);

        let denom_bytes = snapshot_hilo
            .bytes_herramientas
            .saturating_add(snapshot_hilo.bytes_dialogo)
            .max(96 * 1024);
        let ratio_ruido = (snapshot_hilo.bytes_salidas_largas as f64 / denom_bytes as f64).clamp(0.0, 1.0);
        let p_ruido = (ratio_ruido * 135.0).clamp(0.0, 100.0);
        let p_err = ((snapshot_hilo.errores_consecutivos as f64) * 34.0).clamp(0.0, 100.0);

        let w_stale = pesos
            .as_ref()
            .and_then(|p| p.peso_stale)
            .unwrap_or(0.25)
            .clamp(0.05, 0.55);
        let w_ruido = pesos
            .as_ref()
            .and_then(|p| p.peso_ruido)
            .unwrap_or(0.15)
            .clamp(0.05, 0.45);
        let w_err = 0.15_f64;
        let w_vol = (1.0 - (w_stale + w_ruido + w_err)).max(0.15);
        let suma_w = w_vol + w_stale + w_ruido + w_err;

        let penalizacion_base =
            (w_vol * p_vol + w_stale * p_stale + w_ruido * p_ruido + w_err * p_err) / suma_w;

        let sobrecarga_saturacion = if ventana_pct > 80.0 {
            (ventana_pct - 80.0) * 1.15
        } else {
            0.0
        };
        let penalizacion_total = penalizacion_base + sobrecarga_saturacion;
        let score = ((100.0 - penalizacion_total).clamp(0.0, 100.0) * 10.0).round() / 10.0;

        let semaforo = if score >= 70.0 {
            "optimo"
        } else if score >= 45.0 {
            "atencion"
        } else {
            "critico"
        }
        .to_owned();

        let umbral_rot_pct = pesos
            .as_ref()
            .and_then(|p| p.alerta_rot_pct)
            .unwrap_or(60.0)
            .clamp(30.0, 95.0);

        let (accion_sugerida, motivo_alerta) = if score < 45.0 || ventana_pct >= 84.0 {
            (
                "relevo_hibrido".to_owned(),
                Some(format!(
                    "Salud de contexto crítica ({score:.0}/100 · ventana al {ventana_pct:.0}%). Conviene ejecutar Relevo Híbrido para continuar con 0% de degradación."
                )),
            )
        } else if stale_reads >= 2 {
            (
                "relevo_hibrido".to_owned(),
                Some(format!(
                    "{stale_reads} archivos leídos en este hilo cambiaron en disco fuera del turno actual."
                )),
            )
        } else if ventana_pct >= umbral_rot_pct && (snapshot_hilo.errores_consecutivos >= 2 || ratio_ruido >= 0.35) {
            (
                "podar_o_relevo".to_owned(),
                Some(format!(
                    "Degradación temprana detectada ({ventana_pct:.0}% usado, {} errores recientes).",
                    snapshot_hilo.errores_consecutivos
                )),
            )
        } else if stale_reads == 1 {
            ("releer_desactualizados".to_owned(), None)
        } else {
            ("ninguna".to_owned(), None)
        };

        SaludContextoReporte {
            hilo_id: hilo_id.to_owned(),
            score,
            semaforo,
            ventana_pct: (ventana_pct * 10.0).round() / 10.0,
            usados_tokens,
            ventana_tokens,
            stale_reads,
            archivos_desactualizados,
            lecturas_rastreadas: snapshot_hilo.archivos_leidos.len(),
            ratio_ruido_pct: (ratio_ruido * 1000.0).round() / 10.0,
            errores_consecutivos: snapshot_hilo.errores_consecutivos,
            penalizaciones: DesglosePenalizaciones {
                volumen: (p_vol * 10.0).round() / 10.0,
                lecturas_obsoletas: (p_stale * 10.0).round() / 10.0,
                ruido_herramientas: (p_ruido * 10.0).round() / 10.0,
                errores_recientes: (p_err * 10.0).round() / 10.0,
            },
            accion_sugerida,
            motivo_alerta,
            zero_token_relay: super::telemetria::flag_ab("zeroTokenRelay"),
        }
    }

    pub fn contexto_aux_hilo(&self, hilo_id: &str) -> (Option<String>, Option<String>, usize) {
        let g = self.hilos.lock().unwrap();
        match g.get(hilo_id) {
            Some(st) => (
                st.ultimo_comando_test.clone(),
                st.ultimo_error_tool.clone(),
                st.archivos_leidos.len(),
            ),
            None => (None, None, 0),
        }
    }
}

fn calcular_penalizacion_volumen(pct: f64) -> f64 {
    if pct <= 55.0 {
        pct * 0.35
    } else if pct <= 80.0 {
        19.25 + (pct - 55.0) * 1.6
    } else {
        (59.25 + (pct - 80.0) * 2.0375).clamp(0.0, 100.0)
    }
}

fn truncar_seguro(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let recorte: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{recorte}…")
    } else {
        recorte
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasoPlanInput {
    pub titulo: String,
    pub estado: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SolicitudSnapshotRelevo {
    pub hilo_id: Option<String>,
    pub cwd: String,
    pub conv_id: Option<String>,
    pub proveedor_origen: Option<String>,
    pub proveedor_destino: Option<String>,
    pub pasos_plan: Vec<PasoPlanInput>,
    pub archivos_tocados: Vec<String>,
    pub ultimo_test: Option<String>,
    pub ultimo_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivoDiffStat {
    pub ruta: String,
    pub estado: String,
    pub lineas_mas: i64,
    pub lineas_menos: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRelevoDeterminista {
    pub latencia_ms: u64,
    pub cwd: String,
    pub rama_git: Option<String>,
    pub head_corto: Option<String>,
    pub archivos_modificados: Vec<ArchivoDiffStat>,
    pub firmas_ast_modificadas: Vec<String>,
    pub pasos_plan: Vec<PasoPlanInput>,
    pub ultimo_test: Option<String>,
    pub ultimo_error: Option<String>,
    pub conv_id: Option<String>,
    pub markdown: String,
    pub tokens_estimados: usize,

    #[serde(default)]
    pub zero_token_relay: bool,
}

fn git_rapido(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(super::sistema::ruta_bin("git")?);

    super::git_studio::endurecer_comando_git_en(&mut cmd, true, cwd);
    let out = cmd
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

pub fn construir_snapshot_relevo(
    motor: Option<&MotorContexto>,
    req: SolicitudSnapshotRelevo,
) -> SnapshotRelevoDeterminista {
    let t0 = Instant::now();
    let cwd_str = sistema::normalizar_ruta(&req.cwd);
    let cwd_path = Path::new(&cwd_str);

    let (cmd_mem, err_mem, _) = req
        .hilo_id
        .as_deref()
        .and_then(|id| motor.map(|m| m.contexto_aux_hilo(id)))
        .unwrap_or((None, None, 0));

    let ultimo_test = req.ultimo_test.or(cmd_mem);
    let ultimo_error = req.ultimo_error.or(err_mem);

    let mut rama_git = None;
    let mut head_corto = None;
    let mut archivos_modificados: Vec<ArchivoDiffStat> = Vec::new();

    if cwd_path.exists() {
        rama_git = git_rapido(cwd_path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .filter(|s| !s.is_empty());
        head_corto = git_rapido(cwd_path, &["rev-parse", "--short", "HEAD"])
            .filter(|s| !s.is_empty());

        if rama_git.is_some() {
            let mut stats_map: HashMap<String, (i64, i64)> = HashMap::new();
            if let Some(numstat) = git_rapido(cwd_path, &["diff", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "HEAD", "--numstat"])
                .or_else(|| git_rapido(cwd_path, &["diff", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--numstat"]))
            {
                for linea in numstat.lines().take(60) {
                    let mut it = linea.split('\t');
                    if let (Some(a), Some(b), Some(ruta)) = (it.next(), it.next(), it.next()) {
                        let mas = a.parse::<i64>().unwrap_or(0);
                        let menos = b.parse::<i64>().unwrap_or(0);
                        stats_map.insert(ruta.trim().to_owned(), (mas, menos));
                    }
                }
            }

            if let Some(porcelain) = git_rapido(cwd_path, &["status", "--porcelain=v1", "-unormal", "--ignore-submodules=all"]) {
                for linea in porcelain.lines().take(32) {
                    if linea.len() < 4 {
                        continue;
                    }
                    let est = linea[..2].trim().to_owned();
                    let ruta_raw = linea[3..].trim();
                    let ruta = ruta_raw
                        .rsplit_once(" -> ")
                        .map(|(_, nuevo)| nuevo)
                        .unwrap_or(ruta_raw)
                        .trim_matches('"')
                        .to_owned();
                    let (lineas_mas, lineas_menos) = stats_map.get(&ruta).copied().unwrap_or((0, 0));
                    archivos_modificados.push(ArchivoDiffStat {
                        ruta,
                        estado: if est.is_empty() { "M".into() } else { est },
                        lineas_mas,
                        lineas_menos,
                    });
                }
            }
        }
    }

    for r in &req.archivos_tocados {
        let rel = if !cwd_str.is_empty() {
            Path::new(r)
                .strip_prefix(&cwd_str)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| r.clone())
        } else {
            r.clone()
        };
        if !rel.is_empty() && !archivos_modificados.iter().any(|a| a.ruta == rel) && archivos_modificados.len() < 32 {
            archivos_modificados.push(ArchivoDiffStat {
                ruta: rel,
                estado: "SESION".into(),
                lineas_mas: 0,
                lineas_menos: 0,
            });
        }
    }

    let rutas_para_ast: Vec<String> = archivos_modificados
        .iter()
        .take(8)
        .map(|a| a.ruta.clone())
        .collect();
    let firmas_ast_modificadas = if cwd_path.exists() && !rutas_para_ast.is_empty() {
        super::repomap::firmas_rapidas_archivos(cwd_path, &rutas_para_ast, 18)
    } else {
        Vec::new()
    };

    let mut md = String::with_capacity(1400);
    md.push_str("### A. Estado Determinista del Espacio de Trabajo (verificado en disco)\n");
    md.push_str(&format!("- **Proyecto:** `{}`\n", cwd_str));
    if let Some(ref r) = rama_git {
        let h = head_corto.as_deref().unwrap_or("-");
        md.push_str(&format!("- **Git:** rama `{r}` (`HEAD {h}`)\n"));
    }
    if let (Some(orig), Some(dest)) = (
        req.proveedor_origen.as_deref().filter(|s| !s.is_empty()),
        req.proveedor_destino.as_deref().filter(|s| !s.is_empty()),
    ) {
        if orig != dest {
            md.push_str(&format!(
                "- **Traspaso Cross-Provider:** `{orig}` -> `{dest}` (sin mutar prefijo de sistema)\n"
            ));
        }
    }

    if archivos_modificados.is_empty() {
        md.push_str("- **Árbol de trabajo:** limpio (sin cambios sin confirmar)\n");
    } else {
        md.push_str(&format!(
            "- **Archivos modificados/activos ({}):**\n",
            archivos_modificados.len()
        ));
        for a in archivos_modificados.iter().take(18) {
            if a.lineas_mas > 0 || a.lineas_menos > 0 {
                md.push_str(&format!(
                    "  - `[{}]` `{}` (`+{}` / `-{}`)\n",
                    a.estado, a.ruta, a.lineas_mas, a.lineas_menos
                ));
            } else {
                md.push_str(&format!("  - `[{}]` `{}`\n", a.estado, a.ruta));
            }
        }
    }

    if !firmas_ast_modificadas.is_empty() {
        md.push_str("- **Símbolos AST actuales en archivos tocados:**\n");
        for f in &firmas_ast_modificadas {
            md.push_str(&format!("  - `{f}`\n"));
        }
    }

    if !req.pasos_plan.is_empty() {
        md.push_str("- **Checklist activo:**\n");
        for p in req.pasos_plan.iter().take(12) {
            let marca = match p.estado.as_str() {
                "done" => "[x]",
                "in_progress" => "[/]",
                "failed" => "[!]",
                _ => "[ ]",
            };
            md.push_str(&format!("  - {marca} {}\n", p.titulo));
        }
    }

    if let Some(ref cmd) = ultimo_test {
        md.push_str(&format!("- **Última verificación detectada:** `{cmd}`\n"));
    }
    if let Some(ref err) = ultimo_error {
        md.push_str(&format!("- **Último error pendiente de herramienta:** `{err}`\n"));
    }
    if let Some(ref cid) = req.conv_id.as_ref().filter(|s| !s.is_empty()) {
        md.push_str(&format!(
            "- **Diario completo bajo demanda:** `mcp__gestor__historial` (`id: \"{cid}\"`) si necesitas recuperar un detalle literal anterior.\n"
        ));
    }

    let markdown = super::telemetria::sanitizar_texto_telemetria(&md);
    let tokens_estimados = markdown.len().div_ceil(4);
    let latencia_ms = t0.elapsed().as_millis() as u64;

    SnapshotRelevoDeterminista {
        latencia_ms,
        cwd: cwd_str,
        rama_git,
        head_corto,
        archivos_modificados,
        firmas_ast_modificadas,
        pasos_plan: req.pasos_plan,
        ultimo_test,
        ultimo_error,
        conv_id: req.conv_id,
        markdown,
        tokens_estimados,
        zero_token_relay: super::telemetria::flag_ab("zeroTokenRelay"),
    }
}

fn carpeta_scratch() -> PathBuf {
    let dir = sistema::soporte().join("scratch");
    let _ = fs::create_dir_all(&dir);
    #[cfg(unix)]
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    dir
}

pub fn limpiar_scratch_antiguo() -> usize {
    let dir = sistema::soporte().join("scratch");
    let Ok(rd) = fs::read_dir(&dir) else {
        return 0;
    };
    let ahora = SystemTime::now();
    let mut borrados = 0usize;
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == "traspasos") && p.is_dir() {
            borrados += limpiar_traspasos_antiguos(&p, ahora);
            continue;
        }
        if !p.is_file() {
            continue;
        }
        let viejo = fs::metadata(&p)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| ahora.duration_since(t).ok())
            .map(|d| d.as_secs() > RETENCION_SCRATCH_SEGS)
            .unwrap_or(false);
        if viejo && fs::remove_file(&p).is_ok() {
            borrados += 1;
        }
    }
    borrados
}

pub fn masking_habilitado_en_preferencias() -> bool {
    let datos = sistema::cargar_datos();
    datos
        .otros
        .get("devFlags")
        .and_then(|v| v.get("masking"))
        .and_then(|b| b.as_bool())
        .unwrap_or(true)
}

fn validar_ref_id_observacion(ref_id: &str) -> Result<&str, String> {
    let s = ref_id.trim();
    if !s.starts_with("obs_") || s.len() < 16 || s.len() > 40 {
        return Err("Identificador de observación inválido".into());
    }
    if !s[4..]
        .chars()
        .all(|c| c.is_ascii_hexdigit() || c == '_')
    {
        return Err("Identificador de observación con caracteres no permitidos".into());
    }
    Ok(s)
}

fn es_linea_error_relevante(linea: &str) -> bool {
    let lower = linea.to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("panic")
        || lower.contains("failed")
        || lower.contains("exception")
        || lower.contains("denied")
        || lower.contains("fatal:")
}

pub fn enmascarar_observacion_si_excede(
    servidor_mcp: &str,
    herramienta: &str,
    salida: String,
    umbral_bytes: usize,
) -> String {
    if servidor_mcp == "sala"
        || matches!(
            herramienta,
            "leer_rango" | "mapa_repo" | "memoria_buscar" | "memoria_timeline"

                            | "transcribir_audio" | "reunion_listar" | "reunion_detalle" | "reunion_tramos" | "reunion_minuta"
        )
        || salida.len() <= umbral_bytes
    {
        return salida;
    }
    let tool_rango = format!("mcp__{servidor_mcp}__leer_rango");

    let Ok(rand_bytes) = super::cripto_pq::csprng_bytes::<10>() else {
        return salida;
    };
    let ref_id = format!("obs_{}_{}", ahora_unix_s(), hex::encode(rand_bytes));
    let ruta = carpeta_scratch().join(format!("{ref_id}.txt"));
    if sistema::escribir_privado_0600(&ruta, salida.as_bytes()).is_err() {
        return salida;
    }

    let lineas: Vec<&str> = salida.lines().collect();
    let total_lineas = lineas.len();
    if total_lineas <= 45 {
        let cab = truncar_seguro(&salida, 1400);
        let cola: String = salida
            .chars()
            .rev()
            .take(900)
            .collect::<Vec<char>>()
            .into_iter()
            .rev()
            .collect();
        return serde_json::to_string_pretty(&json!({
            "observacion_enmascarada": true,
            "ref_id": ref_id,
            "servidor": servidor_mcp,
            "herramienta": herramienta,
            "total_bytes": salida.len(),
            "total_lineas": total_lineas,
            "extracto_inicial": cab,
            "extracto_final": cola,
            "instruccion": format!("Salida extensa guardada localmente. Usa `{tool_rango}` con `ref_id: \"{ref_id}\"`, `inicio: 1`, `fin: {total_lineas}` para inspeccionarla.")
        }))
        .unwrap_or(salida);
    }

    let cabecera: Vec<String> = lineas
        .iter()
        .take(20)
        .enumerate()
        .map(|(i, l)| format!("L{}: {}", i + 1, truncar_seguro(l, 240)))
        .collect();
    let ini_cola = total_lineas.saturating_sub(20);
    let cola: Vec<String> = lineas[ini_cola..]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("L{}: {}", ini_cola + i + 1, truncar_seguro(l, 240)))
        .collect();

    let mut errores = Vec::new();
    for (idx, l) in lineas.iter().enumerate() {
        if idx >= 20 && idx < ini_cola && es_linea_error_relevante(l) {
            errores.push(format!("L{}: {}", idx + 1, truncar_seguro(l.trim(), 220)));
            if errores.len() >= 12 {
                break;
            }
        }
    }

    serde_json::to_string_pretty(&json!({
        "observacion_enmascarada": true,
        "ref_id": ref_id,
        "servidor": servidor_mcp,
        "herramienta": herramienta,
        "total_bytes": salida.len(),
        "total_lineas": total_lineas,
        "cabecera_20_lineas": cabecera,
        "cola_20_lineas": cola,
        "lineas_error_intermedias": errores,
        "instruccion": format!("Observación de {} bytes ({} líneas) archivada fuera de la ventana activa. Usa `{}(ref_id: \"{}\", inicio: 21, fin: 120)` para leer cualquier rango intermedio.", salida.len(), total_lineas, tool_rango, ref_id)
    }))
    .unwrap_or(salida)
}

pub fn leer_rango_observacion(ref_id: &str, inicio: Option<usize>, fin: Option<usize>) -> Result<Value, String> {
    if ref_id.trim().starts_with(PREFIJO_REF_TRASPASO) {
        let (id, contenido) = leer_blob_traspaso_verificado(ref_id)?;
        return paginar_observacion(&id, &contenido, inicio, fin);
    }
    let id_limpio = validar_ref_id_observacion(ref_id)?;
    let ruta = carpeta_scratch().join(format!("{id_limpio}.txt"));
    if !ruta.is_file() {
        return Err(format!("No existe o ya expiró la observación `{id_limpio}`"));
    }
    let contenido = fs::read_to_string(&ruta).map_err(|e| format!("No se pudo leer observación: {e}"))?;
    paginar_observacion(id_limpio, &contenido, inicio, fin)
}

fn paginar_observacion(id_limpio: &str, contenido: &str, inicio: Option<usize>, fin: Option<usize>) -> Result<Value, String> {
    let lineas: Vec<&str> = contenido.lines().collect();
    let total = lineas.len();
    if total == 0 {
        return Ok(json!({
            "ref_id": id_limpio,
            "total_lineas": 0,
            "inicio": 0,
            "fin": 0,
            "hay_mas": false,
            "contenido": ""
        }));
    }

    let ini_1 = inicio.unwrap_or(1).max(1).min(total);
    let max_fin = (ini_1 + MAX_LINEAS_RANGO - 1).min(total);
    let fin_1 = fin.unwrap_or(max_fin).max(ini_1).min(max_fin);

    let mut cuerpo = String::new();
    for idx in (ini_1 - 1)..fin_1 {
        cuerpo.push_str(&format!("L{}: {}\n", idx + 1, lineas[idx]));
    }

    Ok(json!({
        "ref_id": id_limpio,
        "total_bytes": contenido.len(),
        "total_lineas": total,
        "inicio": ini_1,
        "fin": fin_1,
        "hay_mas": fin_1 < total,
        "siguiente_inicio": if fin_1 < total { Some(fin_1 + 1) } else { None },
        "contenido": cuerpo.trim_end(),
    }))
}

const PREFIJO_REF_TRASPASO: &str = "obs_trp_";

const MAX_BREVE_INYECCION_CHARS: usize = 280;

const UMBRAL_ARCHIVO_TRASPASO: usize = 2048;
const MAX_TEXTO_INYECCION: usize = 12 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EntradaTraspasoInput {
    pub seq: Option<u64>,
    pub rol: String,
    pub etiqueta: Option<String>,

    pub tipo: String,
    pub contenido: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EntradaIndiceTraspaso {
    pub ref_id: String,
    pub seq: u64,
    pub rol: String,
    pub etiqueta: Option<String>,
    pub tipo: String,
    pub lineas: usize,
    pub bytes: usize,
    pub sha256: String,
    pub resumen_cabeza: String,
    pub resumen_cola: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MensajeBreveTraspaso {
    pub seq: u64,
    pub rol: String,
    pub texto: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct IndiceTraspaso {
    pub conv_id: String,
    pub actualizado_ms: u64,
    pub entradas: Vec<EntradaIndiceTraspaso>,
    pub breves: Vec<MensajeBreveTraspaso>,
    pub total_bytes_archivados: usize,

    pub deduplicados: usize,
    pub escritos: usize,
    pub snapshot: Option<SnapshotRelevoDeterminista>,

    pub texto_inyeccion: String,
    pub tokens_estimados: usize,

    pub zero_token_relay: bool,
}

pub fn validar_conv_id_traspaso(conv_id: &str) -> Result<&str, String> {
    let c = conv_id.trim();
    if c.is_empty() || c.len() > 96 || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
        return Err("conv_id inválido (sólo [A-Za-z0-9_-], 1-96 caracteres)".into());
    }
    Ok(c)
}

fn crear_dir_0700(d: &Path) -> Result<(), String> {
    fs::create_dir_all(d).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    fs::set_permissions(d, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    Ok(())
}

fn carpeta_traspasos() -> PathBuf {
    carpeta_scratch().join("traspasos")
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(b))
}

fn validar_ref_traspaso(ref_id: &str) -> Result<String, String> {
    let r = ref_id.trim();
    let hash = r.strip_prefix(PREFIJO_REF_TRASPASO).ok_or("Identificador de traspaso inválido")?;
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return Err("Identificador de traspaso inválido (se espera obs_trp_<sha256 hex>)".into());
    }
    Ok(hash.to_owned())
}

fn aad_blob_traspaso(hash: &str) -> String {
    format!("traspaso:blob:{hash}")
}

fn aad_indice_traspaso(conv: &str) -> String {
    format!("traspaso:{conv}:indice")
}

fn es_error_boveda_bloqueada(e: &str) -> bool {
    e.starts_with("AUTH_LOCKED")
}

fn leer_blob_traspaso_verificado(ref_id: &str) -> Result<(String, String), String> {
    let hash = validar_ref_traspaso(ref_id)?;
    let nombre = format!("{PREFIJO_REF_TRASPASO}{hash}.txt");
    let base = carpeta_traspasos();
    let rd = fs::read_dir(&base).map_err(|_| format!("No existe el traspaso `{PREFIJO_REF_TRASPASO}{hash}`"))?;
    for e in rd.flatten() {
        let dir = e.path();
        let es_dir = fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir());
        if !es_dir || validar_conv_id_traspaso(&e.file_name().to_string_lossy()).is_err() {
            continue;
        }
        let ruta = dir.join(&nombre);
        let Ok(md) = fs::symlink_metadata(&ruta) else { continue };
        if !md.is_file() {
            return Err("Blob de traspaso inválido (no es un archivo regular)".into());
        }
        let crudo = fs::read(&ruta).map_err(|e| format!("No se pudo leer el traspaso: {e}"))?;
        let abierto = super::auth::abrir_scratch_si_cifrado(&aad_blob_traspaso(&hash), &crudo);
        let bytes = match abierto {
            Err(e) if es_error_boveda_bloqueada(&e) => return Err(e),
            Err(_) => None,
            Ok(b) => Some(b),
        };
        if bytes.as_deref().is_none_or(|b| sha256_hex(b) != hash) {
            super::bitacora::seguridad(
                "crit",
                "contexto",
                "traspaso_blob_adulterado",
                "sistema",
                "rechazado",
                json!({ "refId": format!("{PREFIJO_REF_TRASPASO}{hash}") }),
            );
            return Err("Integridad del traspaso comprometida: el SHA-256 del blob no coincide".into());
        }
        let bytes = bytes.unwrap_or_default();
        let txt = String::from_utf8(bytes).map_err(|_| "Blob de traspaso no es UTF-8 válido".to_string())?;
        return Ok((format!("{PREFIJO_REF_TRASPASO}{hash}"), txt));
    }
    Err(format!("No existe o ya expiró el traspaso `{PREFIJO_REF_TRASPASO}{hash}`"))
}

fn limpiar_traspasos_antiguos(base: &Path, ahora: SystemTime) -> usize {
    let Ok(rd) = fs::read_dir(base) else { return 0 };
    let mut borrados = 0;
    for e in rd.flatten() {
        let dir = e.path();
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }

        let ref_tiempo = if dir.join("indice.json").is_file() { dir.join("indice.json") } else { dir.clone() };
        let viejo = fs::metadata(&ref_tiempo)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| ahora.duration_since(t).ok())
            .is_some_and(|d| d.as_secs() > RETENCION_SCRATCH_SEGS);
        if viejo && fs::remove_dir_all(&dir).is_ok() {
            borrados += 1;
        }
    }
    borrados
}

fn lineas_borde(texto: &str, cabeza: bool, n: usize) -> String {
    let l: Vec<&str> = texto.lines().filter(|x| !x.trim().is_empty()).collect();
    let tramo: Vec<&str> = if cabeza { l.iter().take(n).copied().collect() } else { l.iter().rev().take(n).rev().copied().collect() };
    truncar_seguro(&tramo.iter().map(|x| truncar_seguro(x.trim(), 160)).collect::<Vec<_>>().join(" ⏎ "), 360)
}

pub fn archivar_traspaso_conversacion(conv_id: &str, entradas: Vec<EntradaTraspasoInput>, cwd: Option<&str>) -> Result<IndiceTraspaso, String> {
    let conv = validar_conv_id_traspaso(conv_id)?.to_owned();
    crear_dir_0700(&carpeta_traspasos())?;
    let dir = carpeta_traspasos().join(&conv);
    if fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir()) {
        return Err("La carpeta del traspaso no es un directorio".into());
    }
    crear_dir_0700(&dir)?;

    let mut indice = match obtener_indice_traspaso(&conv) {
        Err(e) if es_error_boveda_bloqueada(&e) => return Err(e),
        r => r.unwrap_or_default(),
    };
    indice.conv_id = conv.clone();
    indice.deduplicados = 0;
    indice.escritos = 0;
    let mut sig_seq = indice.entradas.iter().map(|e| e.seq).chain(indice.breves.iter().map(|b| b.seq)).max().unwrap_or(0) + 1;
    for e in entradas {
        let seq = e.seq.unwrap_or_else(|| {
            let s = sig_seq;
            sig_seq += 1;
            s
        });
        sig_seq = sig_seq.max(seq + 1);
        let tipo = if e.tipo.trim().is_empty() { "mensaje".to_owned() } else { e.tipo.trim().to_owned() };
        let archivar = e.contenido.trim().chars().count() > MAX_BREVE_INYECCION_CHARS
            || e.contenido.len() >= UMBRAL_ARCHIVO_TRASPASO
            || (matches!(tipo.as_str(), "herramienta" | "diff") && e.contenido.len() >= 1024);
        if !archivar {
            if !e.contenido.trim().is_empty() {
                indice.breves.retain(|b| b.seq != seq);
                indice.breves.push(MensajeBreveTraspaso { seq, rol: e.rol.clone(), texto: truncar_seguro(e.contenido.trim(), 600) });
            }
            continue;
        }
        let hash = sha256_hex(e.contenido.as_bytes());
        let ref_id = format!("{PREFIJO_REF_TRASPASO}{hash}");
        let ruta = dir.join(format!("{ref_id}.txt"));
        let aad = aad_blob_traspaso(&hash);
        let intacto = fs::symlink_metadata(&ruta).is_ok_and(|m| m.is_file())
            && fs::read(&ruta).ok().and_then(|b| super::auth::abrir_scratch_si_cifrado(&aad, &b).ok()).is_some_and(|b| sha256_hex(&b) == hash);
        if intacto {
            indice.deduplicados += 1;
        } else {
            let sellado = super::auth::cifrar_scratch_si_protegido(&aad, e.contenido.as_bytes())?;
            sistema::escribir_privado_0600(&ruta, &sellado)?;
            indice.escritos += 1;
        }

        indice.breves.retain(|b| b.seq != seq);
        if indice.entradas.iter().any(|x| x.seq == seq && x.sha256 == hash) {
            continue;
        }
        indice.entradas.push(EntradaIndiceTraspaso {
            ref_id,
            seq,
            rol: e.rol,
            etiqueta: e.etiqueta.filter(|t| !t.trim().is_empty()),
            tipo,
            lineas: e.contenido.lines().count(),
            bytes: e.contenido.len(),
            sha256: hash,
            resumen_cabeza: super::telemetria::sanitizar_texto_telemetria(&lineas_borde(&e.contenido, true, 3)),
            resumen_cola: super::telemetria::sanitizar_texto_telemetria(&lineas_borde(&e.contenido, false, 2)),
        });
    }
    indice.entradas.sort_by_key(|x| x.seq);
    indice.breves.sort_by_key(|x| x.seq);
    indice.total_bytes_archivados = indice.entradas.iter().map(|x| x.bytes).sum();
    indice.snapshot = cwd.filter(|c| !c.trim().is_empty()).map(|c| {
        construir_snapshot_relevo(None, SolicitudSnapshotRelevo { cwd: c.to_owned(), conv_id: Some(conv.clone()), ..Default::default() })
    });
    indice.zero_token_relay = super::telemetria::flag_ab("zeroTokenRelay");
    indice.texto_inyeccion = construir_texto_inyeccion(&indice);
    indice.tokens_estimados = indice.texto_inyeccion.len().div_ceil(4);
    indice.actualizado_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let json_idx = serde_json::to_vec_pretty(&indice).map_err(|e| e.to_string())?;
    let sellado = super::auth::cifrar_scratch_si_protegido(&aad_indice_traspaso(&conv), &json_idx)?;
    sistema::escribir_privado_0600(&dir.join("indice.json"), &sellado)?;
    Ok(indice)
}

fn construir_texto_inyeccion(ix: &IndiceTraspaso) -> String {
    let mut t = format!(
        "<traspaso_zero_loss conv=\"{}\" archivados=\"{}\" bytes=\"{}\">\n### Índice Estructurado de Punteros (0 tokens de resumen; contenido íntegro bajo demanda)\n",
        ix.conv_id,
        ix.entradas.len(),
        ix.total_bytes_archivados
    );
    for (i, e) in ix.entradas.iter().rev().enumerate() {
        let etq = e.etiqueta.as_deref().map(|x| format!(" · {x}")).unwrap_or_default();
        let linea = format!(
            "- [#{} · {} · {}{}] {} líneas / {} B → `mcp__gestor__leer_rango(ref_id: \"{}\", inicio: 1, fin: 250)` · «{}»\n",
            e.seq, e.rol, e.tipo, etq, e.lineas, e.bytes, e.ref_id, e.resumen_cabeza
        );
        if t.len() + linea.len() > MAX_TEXTO_INYECCION / 2 {
            t.push_str(&format!("- … {} punteros más en `mcp__gestor__indice_traspaso(conv_id: \"{}\")`\n", ix.entradas.len() - i, ix.conv_id));
            break;
        }
        t.push_str(&linea);
    }
    if !ix.breves.is_empty() {
        t.push_str("### Últimos mensajes breves (literal)\n");
        let mut bloque: Vec<String> = Vec::new();
        let mut usado = 0usize;
        for b in ix.breves.iter().rev() {
            let texto = if b.texto.ends_with('…') && b.texto.chars().count() == 601 {
                format!("{} [fragmento truncado; recupera el original en `mcp__gestor__historial` desde #{}]", b.texto, b.seq)
            } else {
                b.texto.clone()
            };
            let l = format!("- [#{} · {}] {}\n", b.seq, b.rol, texto.replace('\n', " "));
            if t.len() + usado + l.len() > MAX_TEXTO_INYECCION - 2048 {
                let omitidos: Vec<u64> = ix.breves.iter().filter(|x| x.seq <= b.seq).map(|x| x.seq).collect();
                if let (Some(primero), Some(ultimo)) = (omitidos.first(), omitidos.last()) {
                    t.push_str(&format!("- {} mensajes breves omitidos por presupuesto; íntegros en `mcp__gestor__historial` desde #{primero} (hasta #{ultimo}).\n", omitidos.len()));
                }
                break;
            }
            usado += l.len();
            bloque.push(l);
        }
        bloque.reverse();
        t.push_str(&bloque.concat());
    }
    if let Some(s) = &ix.snapshot {
        let mut resumen = truncar_seguro(&s.markdown, 2000);
        let libres = MAX_TEXTO_INYECCION.saturating_sub(t.len() + "\n</traspaso_zero_loss>".len());
        while resumen.len() > libres { resumen.pop(); }
        t.push_str(&resumen);
        t.push('\n');
    }
    t.push_str("</traspaso_zero_loss>");
    super::telemetria::sanitizar_texto_telemetria(&t)
}

pub fn obtener_indice_traspaso(conv_id: &str) -> Result<IndiceTraspaso, String> {
    let conv = validar_conv_id_traspaso(conv_id)?;
    let ruta = carpeta_traspasos().join(conv).join("indice.json");
    let md = fs::symlink_metadata(&ruta).map_err(|_| format!("No hay traspaso archivado para `{conv}`"))?;
    if !md.is_file() {
        return Err("Índice de traspaso inválido".into());
    }
    let crudo = fs::read(&ruta).map_err(|e| e.to_string())?;
    let plano = super::auth::abrir_scratch_si_cifrado(&aad_indice_traspaso(conv), &crudo).map_err(|e| {
        if es_error_boveda_bloqueada(&e) {
            e
        } else {
            "Integridad del índice de traspaso comprometida (sobre adulterado o de otra conversación)".to_string()
        }
    })?;
    serde_json::from_slice(&plano).map_err(|e| format!("Índice de traspaso corrupto: {e}"))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct EntradaGuardiaArchivo {
    mtime_ns: String,
    tamano: u64,
    rangos: Vec<(u64, u64)>,
    bloqueos_consecutivos: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct EstadoGuardiaLecturaActor {
    archivos: HashMap<String, EntradaGuardiaArchivo>,
}

fn dir_guardia_lecturas() -> PathBuf {
    let d = sistema::soporte().join("run").join("read_guard");
    let _ = fs::create_dir_all(&d);
    #[cfg(unix)]
    let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
    d
}

fn sanitizar_id_guardia(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect()
}

fn ruta_ledger_actor(session_id: &str, actor_raw: &str) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let sid = sanitizar_id_guardia(session_id);
    if sid.is_empty() {
        return None;
    }
    let mut h = Sha256::new();
    h.update(actor_raw.as_bytes());
    let hex_actor: String = h.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect();
    Some(dir_guardia_lecturas().join(format!("rg_{sid}_{hex_actor}.json")))
}

pub fn limpiar_guardia_lecturas_sesion(session_id: &str) {
    let sid = sanitizar_id_guardia(session_id);
    if sid.is_empty() {
        return;
    }
    let pref = format!("rg_{sid}_");
    if let Ok(rd) = fs::read_dir(dir_guardia_lecturas()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&pref) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn pretool_guard_habilitado() -> bool {
    super::telemetria::flag_ab("preToolReadGuard")
}

pub fn evaluar_pretool_read_payload(o: &Value) -> Option<Value> {
    if o["tool_name"].as_str() != Some("Read") {
        return None;
    }
    let sid = o["session_id"].as_str().unwrap_or("").trim();
    if sid.is_empty() {
        return None;
    }

    let actor = o["agent_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| o["transcript_path"].as_str().filter(|s| !s.trim().is_empty()))
        .unwrap_or("root");
    let ledger_path = ruta_ledger_actor(sid, actor)?;

    let cwd = o["cwd"].as_str().unwrap_or("");
    let raw_file = o["tool_input"]["file_path"].as_str().unwrap_or("").trim();
    if raw_file.is_empty() {
        return None;
    }
    let resuelta = resolver_ruta_hilo(cwd, raw_file)?;
    let canon = fs::canonicalize(&resuelta).ok()?;
    let (mtime_ns, tamano) = mtime_ns_de(&canon)?;
    let mtime_s = mtime_ns.to_string();

    let offset = o["tool_input"]["offset"].as_u64().unwrap_or(1).max(1);
    let limit = o["tool_input"]["limit"].as_u64().unwrap_or(2000).max(1);
    let fin_pedido = offset.saturating_add(limit).saturating_sub(1);

    let mut estado: EstadoGuardiaLecturaActor = fs::read_to_string(&ledger_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();

    let clave_arch = canon.to_string_lossy().into_owned();
    let entrada = estado.archivos.entry(clave_arch).or_default();
    if entrada.mtime_ns != mtime_s || entrada.tamano != tamano {
        entrada.mtime_ns = mtime_s;
        entrada.tamano = tamano;
        entrada.rangos.clear();
        entrada.bloqueos_consecutivos = 0;
    }

    let ya_cubierto = entrada
        .rangos
        .iter()
        .any(|&(ini, fin)| ini <= offset && fin >= fin_pedido);

    let guardar_estado = |st: &EstadoGuardiaLecturaActor| {
        if let Ok(txt) = serde_json::to_string(st) {
            let _ = fs::write(&ledger_path, txt.as_bytes());
            #[cfg(unix)]
            let _ = fs::set_permissions(&ledger_path, fs::Permissions::from_mode(0o600));
        }
    };

    if ya_cubierto {
        if entrada.bloqueos_consecutivos >= 1 {
            entrada.bloqueos_consecutivos = 0;
            guardar_estado(&estado);
            return None;
        }
        entrada.bloqueos_consecutivos = 1;
        guardar_estado(&estado);
        return Some(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": format!(
                    "Lectura duplicada ahorrada: ya tienes las líneas {offset}..{fin_pedido} íntegras en tu contexto activo y el archivo no ha cambiado en disco (mtime idéntico). Reutiliza el contenido ya leído; si realmente necesitas releerlo, invoca Read una vez más y pasará libre."
                )
            }
        }));
    }

    entrada.rangos.push((offset, fin_pedido));
    entrada.bloqueos_consecutivos = 0;
    guardar_estado(&estado);

    if tamano > 36_000 && tamano <= 4_500_000 {
        if let Ok(bytes) = fs::read(&canon) {
            let total_lineas = bytes.iter().filter(|&&b| b == b'\n').count() + 1;
            if (total_lineas as u64) > fin_pedido {
                let sig = fin_pedido + 1;
                return Some(json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": "allow",
                        "additionalContext": format!(
                            "Lectura parcial ({offset}..{fin_pedido} de {total_lineas} líneas). Quedan líneas pendientes ({sig}..{total_lineas}): usa Grep o Read(offset: {sig}) antes de concluir que un símbolo o dato no existe en este archivo."
                        )
                    }
                }));
            }
        }
    }

    None
}

pub fn ejecutar_hook_pretool_claude() -> i32 {
    use std::io::Read;
    if !pretool_guard_habilitado() {
        return 0;
    }
    let mut entrada = String::new();
    if std::io::stdin().read_to_string(&mut entrada).is_err() {
        return 0;
    }
    let Ok(val) = serde_json::from_str::<Value>(&entrada) else {
        return 0;
    };
    if let Some(resp) = evaluar_pretool_read_payload(&val) {
        println!("{resp}");
    }
    0
}
