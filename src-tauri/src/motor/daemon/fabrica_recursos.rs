//! Atribución de recursos por flujo y alertas informativas.

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zeroize::Zeroizing;

use super::super::auth::{abrir_sobre_scratch, es_sobre_scratch, sellar_scratch};
use super::super::cobertura_mcp::mismo_proyecto;
use super::super::dag_tokio::validar_id_flujo;
use super::super::sistema;
use super::super::telemetria::calcular_tok_efectivos;
use super::{ahora_ms, carpeta_run_privada, ffi, mutex, MetaHilo, NucleoDaemon};

const AAD_RECURSOS_TURNOS: &str = "fabrica:recursos:v1";
const AAD_ALERTAS_FLUJOS: &str = "fabrica:alertas:v1";
const LOTE_TURNOS: usize = 256;
const AAD_INCREMENTO: &str = "fabrica-recursos:incremento-v1";
const ARCHIVO_TURNOS_ENC: &str = "fabrica_recursos.enc";
const ARCHIVO_ALERTAS: &str = "fabrica_alertas.json";
const MAX_CORTES_RSS: usize = 256;
const MAX_TURNOS_REGISTRADOS: usize = 20_000;
const MAX_ARCHIVOS_WORKTREE_SCAN: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "clase", content = "id", rename_all = "snake_case")]
pub enum TitularProceso {
    Flujo(String),
    Externo(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuestraProcesoRss {
    pub pid: u32,
    pub inicio: u64,
    pub rss_bytes: Option<u64>,
    pub titulares: BTreeSet<TitularProceso>,
    #[serde(default)]
    pub reciclado_o_fallido: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorteRss {
    pub ts_ms: u64,
    pub muestras: Vec<MuestraProcesoRss>,

    #[serde(default)]
    pub solo_raices: bool,
    pub completo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResumenMemoriaFlujo {
    pub exclusivo_bytes: Option<u64>,
    pub compartido_bytes: Option<u64>,
    pub union_bytes: Option<u64>,
    pub pico_observado_exclusivo_bytes: Option<u64>,
    pub pico_observado_union_bytes: Option<u64>,
    pub minimo_atestiguado_exclusivo_bytes: u64,
    pub minimo_atestiguado_union_bytes: u64,
    pub procesos_exclusivos: usize,
    pub procesos_compartidos: usize,
    pub cortes_observados: usize,
    pub cortes_parciales: usize,
    pub corte_actual_ms: Option<u64>,
    pub cobertura: String,
}

pub fn muestrear_corte_rss_real(
    objetivos: Vec<(u32, BTreeSet<TitularProceso>)>,
    ts_ms: u64,
) -> CorteRss {
    let mut por_pid: BTreeMap<u32, BTreeSet<TitularProceso>> = BTreeMap::new();
    for (pid, titulares) in objetivos {
        if pid == 0 || titulares.is_empty() {
            continue;
        }
        por_pid.entry(pid).or_default().extend(titulares);
    }
    if por_pid.is_empty() {
        return CorteRss {
            ts_ms,
            muestras: Vec::new(),
            solo_raices: true,
            completo: true,
        };
    }

    let mut inicios_antes: HashMap<u32, Option<u64>> = HashMap::with_capacity(por_pid.len());
    let mut pids_vivos = Vec::new();
    for &pid in por_pid.keys() {
        let ini = ffi::inicio_proceso(pid);
        if ini.is_some() {
            pids_vivos.push(pid);
        }
        inicios_antes.insert(pid, ini);
    }

    let rss_ps = leer_rss_ps(&pids_vivos);
    let mut muestras = Vec::with_capacity(por_pid.len());
    let mut completo = true;

    for (pid, titulares) in por_pid {
        let antes = inicios_antes.get(&pid).copied().flatten();
        let despues = antes.and_then(|_| ffi::inicio_proceso(pid));
        match (antes, despues, rss_ps.as_ref().and_then(|m| m.get(&pid).copied())) {
            (Some(ini_a), Some(ini_d), Some(bytes)) if ini_a == ini_d => {
                muestras.push(MuestraProcesoRss {
                    pid,
                    inicio: ini_a,
                    rss_bytes: Some(bytes),
                    titulares,
                    reciclado_o_fallido: false,
                });
            }
            (ini_opt, _, _) => {
                completo = false;
                muestras.push(MuestraProcesoRss {
                    pid,
                    inicio: ini_opt.unwrap_or(0),
                    rss_bytes: None,
                    titulares,
                    reciclado_o_fallido: true,
                });
            }
        }
    }

    CorteRss {
        ts_ms,
        muestras,
        solo_raices: true,
        completo,
    }
}

fn leer_rss_ps(pids: &[u32]) -> Option<HashMap<u32, u64>> {
    if pids.is_empty() {
        return Some(HashMap::new());
    }
    let lista = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let salida = Command::new("/bin/ps")
        .env_clear()
        .args(["-o", "pid=,rss=", "-p", &lista])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !salida.status.success() && salida.stdout.is_empty() {
        return None;
    }
    let texto = String::from_utf8_lossy(&salida.stdout);
    let mut mapa = HashMap::with_capacity(pids.len());
    for linea in texto.lines() {
        let mut partes = linea.split_whitespace();
        let (Some(p_txt), Some(rss_txt)) = (partes.next(), partes.next()) else {
            continue;
        };
        if let (Ok(pid), Ok(kib)) = (p_txt.parse::<u32>(), rss_txt.parse::<u64>()) {
            mapa.insert(pid, kib.saturating_mul(1024));
        }
    }
    Some(mapa)
}

pub fn calcular_memoria_flujo(flujo_id: &str, cortes: &[CorteRss]) -> ResumenMemoriaFlujo {
    if cortes.is_empty() {
        return ResumenMemoriaFlujo {
            exclusivo_bytes: None,
            compartido_bytes: None,
            union_bytes: None,
            pico_observado_exclusivo_bytes: None,
            pico_observado_union_bytes: None,
            minimo_atestiguado_exclusivo_bytes: 0,
            minimo_atestiguado_union_bytes: 0,
            procesos_exclusivos: 0,
            procesos_compartidos: 0,
            cortes_observados: 0,
            cortes_parciales: 0,
            corte_actual_ms: None,
            cobertura: "sin_cobertura".into(),
        };
    }

    let objetivo = TitularProceso::Flujo(flujo_id.to_owned());
    let mut pico_exc: Option<u64> = None;
    let mut pico_uni: Option<u64> = None;
    let mut min_atest_exc = 0u64;
    let mut min_atest_uni = 0u64;
    let mut cortes_completos = 0usize;
    let mut cortes_parciales = 0usize;

    let mut ultimo_ts: Option<u64> = None;
    let mut actual_exc: Option<u64> = None;
    let mut actual_comp: Option<u64> = None;
    let mut actual_uni: Option<u64> = None;
    let mut actual_proc_exc = 0usize;
    let mut actual_proc_comp = 0usize;
    let mut ultimo_parcial = false;

    for corte in cortes {
        let mut por_identidad: BTreeMap<(u32, u64), (Option<u64>, BTreeSet<TitularProceso>, bool)> =
            BTreeMap::new();
        let mut fallos_sin_inicio = Vec::new();
        for m in &corte.muestras {
            if m.reciclado_o_fallido || m.rss_bytes.is_none() || m.inicio == 0 {
                if m.inicio == 0 {
                    fallos_sin_inicio.push(m.titulares.clone());
                    continue;
                }
            }
            let entrada = por_identidad
                .entry((m.pid, m.inicio))
                .or_insert_with(|| (m.rss_bytes, BTreeSet::new(), m.reciclado_o_fallido));
            entrada.1.extend(m.titulares.iter().cloned());
            if m.reciclado_o_fallido || m.rss_bytes.is_none() {
                entrada.0 = None;
                entrada.2 = true;
            }
        }

        let mut exc = 0u64;
        let mut comp = 0u64;
        let mut proc_exc = 0usize;
        let mut proc_comp = 0usize;
        let mut relevante_fallido = fallos_sin_inicio
            .iter()
            .any(|t| t.contains(&objetivo));

        for ((_pid, _ini), (rss_opt, titulares, fallido)) in &por_identidad {
            if !titulares.contains(&objetivo) {
                continue;
            }
            if *fallido {
                relevante_fallido = true;
                continue;
            }
            let Some(rss) = *rss_opt else {
                relevante_fallido = true;
                continue;
            };
            if titulares.len() == 1 {
                exc = exc.saturating_add(rss);
                proc_exc += 1;
            } else {
                comp = comp.saturating_add(rss);
                proc_comp += 1;
            }
        }

        let uni = exc.saturating_add(comp);
        min_atest_exc = min_atest_exc.max(exc);
        min_atest_uni = min_atest_uni.max(uni);

        let lecturas_validas = corte.completo && !relevante_fallido;
        let corte_es_completo = lecturas_validas && !(corte.solo_raices && proc_exc + proc_comp > 0);
        if corte_es_completo {
            cortes_completos += 1;
            pico_exc = Some(pico_exc.map_or(exc, |p| p.max(exc)));
            pico_uni = Some(pico_uni.map_or(uni, |p| p.max(uni)));
        } else {
            cortes_parciales += 1;
        }

        if ultimo_ts.is_none_or(|prev| corte.ts_ms >= prev) {
            ultimo_ts = Some(corte.ts_ms);
            ultimo_parcial = !corte_es_completo;
            if lecturas_validas {
                actual_exc = Some(exc);
                actual_comp = Some(comp);
                actual_uni = Some(uni);
            } else {
                actual_exc = (exc > 0).then_some(exc);
                actual_comp = (comp > 0).then_some(comp);
                actual_uni = (uni > 0).then_some(uni);
            }
            actual_proc_exc = proc_exc;
            actual_proc_comp = proc_comp;
        }
    }

    let cobertura = if cortes_completos == 0 && cortes_parciales == 0 {
        "sin_cobertura"
    } else if cortes_parciales > 0 || ultimo_parcial {
        "parcial"
    } else {
        "completa"
    };

    ResumenMemoriaFlujo {
        exclusivo_bytes: actual_exc,
        compartido_bytes: actual_comp,
        union_bytes: actual_uni,
        pico_observado_exclusivo_bytes: pico_exc,
        pico_observado_union_bytes: pico_uni,
        minimo_atestiguado_exclusivo_bytes: min_atest_exc,
        minimo_atestiguado_union_bytes: min_atest_uni,
        procesos_exclusivos: actual_proc_exc,
        procesos_compartidos: actual_proc_comp,
        cortes_observados: cortes_completos,
        cortes_parciales,
        corte_actual_ms: ultimo_ts,
        cobertura: cobertura.into(),
    }
}

#[derive(Debug, Clone)]
pub struct CandidatoDisco {
    pub ruta: PathBuf,
    pub compartido_declarado: bool,
    pub requerida: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BloqueDiscoMedido {
    pub bytes_logicos_medidos: u64,
    pub bytes_asignados_medidos: u64,
    pub bytes_estimados: u64,
    pub archivos_medidos: usize,
    #[serde(default)]
    pub enlaces_duros_deduplicados: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResumenDiscoFlujo {
    pub corte_ms: u64,
    pub desfase_ms: u64,
    pub exclusivo: BloqueDiscoMedido,
    pub compartido: BloqueDiscoMedido,
    pub rutas_faltantes: usize,
    pub sin_atribuir_bytes: u64,
    pub cobertura: String,
}

fn registrar_archivo_en_mapa(
    meta: &fs::Metadata,
    compartido_declarado: bool,
    por_inodo: &mut BTreeMap<(u64, u64), (u64, u64, bool, usize)>,
) {
    #[cfg(unix)]
    let (clave, asignados, nlink_multiple) = (
        (meta.dev(), meta.ino()),
        meta.blocks().saturating_mul(512),
        meta.nlink() > 1,
    );
    #[cfg(not(unix))]
    let (clave, asignados, nlink_multiple) = ((0u64, meta.len()), meta.len(), false);

    let es_compartido = compartido_declarado || nlink_multiple;
    let entrada = por_inodo
        .entry(clave)
        .or_insert((meta.len(), asignados, es_compartido, 0));
    if es_compartido {
        entrada.2 = true;
    }
    entrada.3 += 1;
}

fn escanear_directorio_acotado_tupla(
    raiz: &Path,
    compartido_declarado: bool,
    por_inodo: &mut BTreeMap<(u64, u64), (u64, u64, bool, usize)>,
    rutas_faltantes: &mut usize,
    visitados: &mut usize,
) -> bool {
    let mut completo = true;
    let mut cola = VecDeque::new();
    cola.push_back((raiz.to_path_buf(), 0usize));
    while let Some((dir, prof)) = cola.pop_front() {
        if prof > 6 || *visitados >= MAX_ARCHIVOS_WORKTREE_SCAN {
            return false;
        }
        let Ok(entradas) = fs::read_dir(&dir) else {
            *rutas_faltantes += 1;
            continue;
        };
        for entrada in entradas {
            if *visitados >= MAX_ARCHIVOS_WORKTREE_SCAN {
                break;
            }
            let Ok(e) = entrada else {
                *rutas_faltantes += 1;
                continue;
            };
            let ruta = e.path();
            let Ok(meta) = fs::symlink_metadata(&ruta) else {
                *rutas_faltantes += 1;
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            *visitados += 1;
            if meta.is_file() {
                registrar_archivo_en_mapa(&meta, compartido_declarado, por_inodo);
            } else if meta.is_dir() {
                let nombre = e.file_name();
                if nombre == "target" || nombre == "node_modules" {
                    completo = false;
                    continue;
                }
                cola.push_back((ruta, prof + 1));
            }
        }
    }
    completo
}

pub fn calcular_disco_flujo(
    candidatos: &[CandidatoDisco],
    bytes_estimados_exclusivos: u64,
    bytes_estimados_compartidos: u64,
    sin_atribuir_bytes: u64,
    corte_ms: u64,
) -> ResumenDiscoFlujo {
    let inicio_scan = Instant::now();
    let mut por_inodo: BTreeMap<(u64, u64), (u64, u64, bool, usize)> = BTreeMap::new();
    let mut rutas_faltantes = 0usize;
    let mut visitados = 0usize;
    let mut recorrido_completo = true;

    for cand in candidatos {
        match fs::symlink_metadata(&cand.ruta) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    recorrido_completo = false;
                    continue;
                }
                if meta.is_file() {
                    visitados += 1;
                    registrar_archivo_en_mapa(&meta, cand.compartido_declarado, &mut por_inodo);
                } else if meta.is_dir() {
                    recorrido_completo &= escanear_directorio_acotado_tupla(
                        &cand.ruta,
                        cand.compartido_declarado,
                        &mut por_inodo,
                        &mut rutas_faltantes,
                        &mut visitados,
                    );
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if cand.requerida {
                    rutas_faltantes += 1;
                }
            }
            Err(_) => {
                rutas_faltantes += 1;
            }
        }
    }

    let mut exclusivo = BloqueDiscoMedido {
        bytes_estimados: bytes_estimados_exclusivos,
        ..Default::default()
    };
    let mut compartido = BloqueDiscoMedido {
        bytes_estimados: bytes_estimados_compartidos,
        ..Default::default()
    };

    for (_id_fisico, (logicos, asignados, es_compartido, apariciones)) in por_inodo {
        let duplicados = apariciones.saturating_sub(1);
        if es_compartido {
            compartido.bytes_logicos_medidos =
                compartido.bytes_logicos_medidos.saturating_add(logicos);
            compartido.bytes_asignados_medidos =
                compartido.bytes_asignados_medidos.saturating_add(asignados);
            compartido.archivos_medidos += 1;
            compartido.enlaces_duros_deduplicados += duplicados;
        } else {
            exclusivo.bytes_logicos_medidos =
                exclusivo.bytes_logicos_medidos.saturating_add(logicos);
            exclusivo.bytes_asignados_medidos =
                exclusivo.bytes_asignados_medidos.saturating_add(asignados);
            exclusivo.archivos_medidos += 1;
            exclusivo.enlaces_duros_deduplicados += duplicados;
        }
    }

    recorrido_completo &= visitados < MAX_ARCHIVOS_WORKTREE_SCAN;
    let hay_estimados = bytes_estimados_exclusivos > 0 || bytes_estimados_compartidos > 0;
    let cobertura =
        if rutas_faltantes > 0 || sin_atribuir_bytes > 0 || hay_estimados || !recorrido_completo {
            "parcial"
        } else {
            "completa"
        };

    ResumenDiscoFlujo {
        corte_ms,
        desfase_ms: inicio_scan.elapsed().as_millis() as u64,
        exclusivo,
        compartido,
        rutas_faltantes,
        sin_atribuir_bytes,
        cobertura: cobertura.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "estado", content = "valor", rename_all = "snake_case")]
pub enum ValorToken {
    Observado(u64),
    Estimado(u64),
    Faltante,
}

impl Default for ValorToken {
    fn default() -> Self {
        Self::Faltante
    }
}

impl ValorToken {
    pub fn desde_json_opcional(v: Option<&Value>) -> Self {
        match v {
            Some(Value::Number(n)) => n.as_u64().map_or(Self::Faltante, Self::Observado),
            _ => Self::Faltante,
        }
    }
}

pub fn normalizar_turno_clave(clave: &str) -> String {
    let limpia = clave.trim();
    if let Some(hex_sufijo) = limpia.strip_prefix("turno-") {
        if hex_sufijo.len() == 64 && hex_sufijo.bytes().all(|b| b.is_ascii_hexdigit()) {
            return limpia.to_ascii_lowercase();
        }
    }
    format!("turno-{}", hex::encode(Sha256::digest(limpia.as_bytes())))
}

pub fn opaco_identificador(prefijo: &str, crudo: &str) -> String {
    let limpio = crudo.trim();
    if limpio.is_empty() {
        return String::new();
    }
    let h = hex::encode(Sha256::digest(limpio.as_bytes()));
    format!("{prefijo}-{}", &h[..24])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistroTurnoFlujo {
    pub turno_clave: String,
    pub flujo_id: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub titulares_adicionales: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrida_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_opaco: Option<String>,
    #[serde(default)]
    pub version_pertenencia: u64,
    #[serde(default)]
    pub intento: u64,
    pub ts_cierre_efectivo_ms: Option<u64>,
    pub revision: u64,
    pub entrada: ValorToken,
    pub salida: ValorToken,
    pub cache_lectura: ValorToken,
    pub cache_escritura: ValorToken,
    pub fuente: String,
}

impl RegistroTurnoFlujo {
    pub fn pertenece_a(&self, flujo_id: &str) -> bool {
        self.flujo_id == flujo_id || self.titulares_adicionales.contains(flujo_id)
    }

    pub fn es_compartido(&self) -> bool {
        !self.titulares_adicionales.is_empty()
            && (self.titulares_adicionales.len() > 1
                || !self.titulares_adicionales.contains(&self.flujo_id))
    }

    fn valores_equivalentes(&self, otro: &Self) -> bool {
        self.flujo_id == otro.flujo_id
            && self.titulares_adicionales == otro.titulares_adicionales
            && self.ts_cierre_efectivo_ms == otro.ts_cierre_efectivo_ms
            && self.entrada == otro.entrada
            && self.salida == otro.salida
            && self.cache_lectura == otro.cache_lectura
            && self.cache_escritura == otro.cache_escritura
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContadorAgregadoToken {
    pub observado: Option<u64>,
    pub estimado: u64,
    pub minimo_atestiguado: u64,
    pub turnos_observados: usize,
    pub turnos_estimados: usize,
    pub turnos_faltantes: usize,
    pub estado: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContadorAgregadoEfectivo {
    pub observado: Option<f64>,
    pub estimado: f64,
    pub minimo_atestiguado: f64,
    pub turnos_observados: usize,
    pub turnos_estimados: usize,
    pub turnos_faltantes: usize,
    pub turnos_incompatibles: usize,
    pub estado: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BloqueTokensAgregados {
    pub turnos: usize,
    pub entrada: ContadorAgregadoToken,
    pub salida: ContadorAgregadoToken,
    pub cache_lectura: ContadorAgregadoToken,
    pub cache_escritura: ContadorAgregadoToken,
    pub tokens_efectivos: ContadorAgregadoEfectivo,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConteoPorCampo {
    pub entrada: usize,
    pub salida: usize,
    pub cache_lectura: usize,
    pub cache_escritura: usize,
    pub tokens_efectivos: usize,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct HorizonteObservacionTokens {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inicio_observacion_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retenido_desde_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hasta_observado_ms: Option<u64>,
    #[serde(default)]
    pub evicciones: u64,
}

impl HorizonteObservacionTokens {
    pub fn horizonte_cubierto_ms(&self) -> Option<u64> {
        self.inicio_observacion_ms
            .map(|ini| self.retenido_desde_ms.map_or(ini, |ret| ini.max(ret)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CoberturaTokensFlujo {
    pub turnos_identificados: usize,
    pub turnos_atribuibles: usize,
    pub observados_por_campo: ConteoPorCampo,
    pub estimados_por_campo: ConteoPorCampo,
    pub faltantes_por_campo: ConteoPorCampo,
    pub conflictos: usize,
    pub turnos_sin_periodo: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inicio_observacion_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retenido_desde_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizonte_cubierto_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hasta_observado_ms: Option<u64>,
    #[serde(default)]
    pub evicciones: u64,
    pub estado: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResumenTokensFlujo {
    pub desde_ms: Option<u64>,
    pub hasta_exclusivo_ms: Option<u64>,
    pub fuente_primaria: String,
    pub fuentes_observadas: Vec<String>,
    pub exclusivo: BloqueTokensAgregados,
    pub compartido: BloqueTokensAgregados,
    pub union: BloqueTokensAgregados,
    pub cobertura: CoberturaTokensFlujo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conciliacion_tel: Option<ConciliacionTel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConciliacionTel {
    pub disponible: bool,
    pub solo_lectura: bool,
    pub turnos_evaluados: usize,
    pub coincidencias_exactas: usize,
    pub desfases_periodo: usize,
    pub diferencias_valor_revision: usize,
    pub ceros_indeterminados_tel: usize,
    pub sin_fila_en_tel: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motivo: Option<String>,
}

enum EstadoClaveTurno<'a> {
    Confirmado(Cow<'a, RegistroTurnoFlujo>),
    Conflicto {
        revision: u64,
        ts_cierre_efectivo_ms: Option<u64>,
        flujos_afectados: BTreeSet<String>,
    },
}

#[derive(Default)]
struct AcumuladorCampo {
    obs_sum: u64,
    est_sum: u64,
    n_obs: usize,
    n_est: usize,
    n_falt: usize,
}

impl AcumuladorCampo {
    fn registrar(&mut self, v: ValorToken) {
        match v {
            ValorToken::Observado(n) => {
                self.obs_sum = self.obs_sum.saturating_add(n);
                self.n_obs += 1;
            }
            ValorToken::Estimado(n) => {
                self.est_sum = self.est_sum.saturating_add(n);
                self.n_est += 1;
            }
            ValorToken::Faltante => {
                self.n_falt += 1;
            }
        }
    }

    fn finalizar(&self, cobertura_verificada: bool, hay_conflictos_o_sin_periodo: bool) -> ContadorAgregadoToken {
        let total = self.n_obs + self.n_est + self.n_falt;
        if !cobertura_verificada && total == 0 {
            return ContadorAgregadoToken {
                observado: None,
                estimado: 0,
                minimo_atestiguado: 0,
                turnos_observados: 0,
                turnos_estimados: 0,
                turnos_faltantes: 0,
                estado: "indeterminado".into(),
            };
        }
        if total == 0 {
            let estado = if hay_conflictos_o_sin_periodo {
                "indeterminado"
            } else {
                "observado"
            };
            return ContadorAgregadoToken {
                observado: (!hay_conflictos_o_sin_periodo).then_some(0),
                estimado: 0,
                minimo_atestiguado: 0,
                turnos_observados: 0,
                turnos_estimados: 0,
                turnos_faltantes: 0,
                estado: estado.into(),
            };
        }
        let (observado, estado) = if self.n_est == 0 && self.n_falt == 0 && !hay_conflictos_o_sin_periodo {
            (Some(self.obs_sum), "observado")
        } else if self.n_obs > 0 {
            let etiqueta = if self.n_est > 0 {
                "parcial_con_estimacion"
            } else {
                "parcial_faltante"
            };
            (Some(self.obs_sum), etiqueta)
        } else if self.n_est > 0 && self.n_falt == 0 && !hay_conflictos_o_sin_periodo {
            (None, "estimado")
        } else if self.n_est > 0 {
            (None, "parcial_con_estimacion")
        } else {
            (None, "indeterminado")
        };
        ContadorAgregadoToken {
            observado,
            estimado: self.est_sum,
            minimo_atestiguado: self.obs_sum,
            turnos_observados: self.n_obs,
            turnos_estimados: self.n_est,
            turnos_faltantes: self.n_falt,
            estado: estado.into(),
        }
    }
}

#[derive(Default)]
struct AcumuladorEfectivo {
    obs_sum: f64,
    est_sum: f64,
    min_atest_sum: f64,
    n_obs: usize,
    n_est: usize,
    n_falt: usize,
    n_incomp: usize,
}

impl AcumuladorEfectivo {
    fn registrar(&mut self, t: &RegistroTurnoFlujo) {
        let min_turno = match (t.entrada, t.salida, t.cache_lectura, t.cache_escritura) {
            (
                ValorToken::Observado(ein),
                ValorToken::Observado(eout),
                ValorToken::Observado(cr),
                ValorToken::Observado(cw),
            ) if cr.saturating_add(cw) <= ein => {
                let ef = calcular_tok_efectivos(ein as i64, eout as i64, cr as i64, cw as i64);
                self.obs_sum += ef;
                self.min_atest_sum += ef;
                self.n_obs += 1;
                return;
            }
            (
                ValorToken::Observado(ein),
                ValorToken::Observado(eout),
                ValorToken::Observado(cr),
                ValorToken::Observado(cw),
            ) if cr.saturating_add(cw) > ein => {
                self.n_incomp += 1;
                self.n_falt += 1;
                5.0 * (eout as f64)
            }
            (
                ValorToken::Observado(ein),
                ValorToken::Observado(eout),
                ValorToken::Observado(cr),
                ValorToken::Faltante,
            ) if cr <= ein => {
                ((ein - cr) as f64) + 0.10 * (cr as f64) + 5.0 * (eout as f64)
            }
            (ValorToken::Observado(ein), ValorToken::Observado(eout), _, _) => {
                0.10 * (ein as f64) + 5.0 * (eout as f64)
            }
            (_, ValorToken::Observado(eout), _, _) => 5.0 * (eout as f64),
            (ValorToken::Observado(ein), _, ValorToken::Observado(cr), _) if cr <= ein => {
                ((ein - cr) as f64) + 0.10 * (cr as f64)
            }
            (ValorToken::Observado(ein), _, _, _) => 0.10 * (ein as f64),
            _ => 0.0,
        };
        self.min_atest_sum += min_turno;

        let extraer_num = |v: ValorToken| match v {
            ValorToken::Observado(n) | ValorToken::Estimado(n) => Some(n),
            ValorToken::Faltante => None,
        };
        if let (Some(ein), Some(eout), Some(cr), Some(cw)) = (
            extraer_num(t.entrada),
            extraer_num(t.salida),
            extraer_num(t.cache_lectura),
            extraer_num(t.cache_escritura),
        ) {
            if cr.saturating_add(cw) <= ein {
                let ef = calcular_tok_efectivos(ein as i64, eout as i64, cr as i64, cw as i64);
                self.est_sum += ef;
                self.n_est += 1;
            } else {
                self.n_incomp += 1;
                self.n_falt += 1;
            }
        } else {
            self.n_falt += 1;
        }
    }

    fn finalizar(&self, cobertura_verificada: bool, hay_conflictos_o_sin_periodo: bool) -> ContadorAgregadoEfectivo {
        let total = self.n_obs + self.n_est + self.n_falt;
        if !cobertura_verificada && total == 0 {
            return ContadorAgregadoEfectivo {
                observado: None,
                estimado: 0.0,
                minimo_atestiguado: 0.0,
                turnos_observados: 0,
                turnos_estimados: 0,
                turnos_faltantes: 0,
                turnos_incompatibles: 0,
                estado: "indeterminado".into(),
            };
        }
        if total == 0 {
            let estado = if hay_conflictos_o_sin_periodo {
                "indeterminado"
            } else {
                "observado"
            };
            return ContadorAgregadoEfectivo {
                observado: (!hay_conflictos_o_sin_periodo).then_some(0.0),
                estimado: 0.0,
                minimo_atestiguado: 0.0,
                turnos_observados: 0,
                turnos_estimados: 0,
                turnos_faltantes: 0,
                turnos_incompatibles: 0,
                estado: estado.into(),
            };
        }
        let redondear = |x: f64| (x * 100.0).round() / 100.0;
        let (observado, estado) =
            if self.n_est == 0 && self.n_falt == 0 && !hay_conflictos_o_sin_periodo {
                (Some(redondear(self.obs_sum)), "observado")
            } else if self.n_obs > 0 {
                let etiqueta = if self.n_est > 0 {
                    "parcial_con_estimacion"
                } else {
                    "parcial_faltante"
                };
                (Some(redondear(self.obs_sum)), etiqueta)
            } else if self.n_est > 0 && self.n_falt == 0 && !hay_conflictos_o_sin_periodo {
                (None, "estimado")
            } else if self.n_est > 0 {
                (None, "parcial_con_estimacion")
            } else {
                (None, "indeterminado")
            };
        ContadorAgregadoEfectivo {
            observado,
            estimado: redondear(self.est_sum),
            minimo_atestiguado: redondear(self.min_atest_sum),
            turnos_observados: self.n_obs,
            turnos_estimados: self.n_est,
            turnos_faltantes: self.n_falt,
            turnos_incompatibles: self.n_incomp,
            estado: estado.into(),
        }
    }
}

#[derive(Default)]
struct AcumuladorBloque {
    turnos: usize,
    entrada: AcumuladorCampo,
    salida: AcumuladorCampo,
    cache_lectura: AcumuladorCampo,
    cache_escritura: AcumuladorCampo,
    efectivos: AcumuladorEfectivo,
}

impl AcumuladorBloque {
    fn registrar(&mut self, t: &RegistroTurnoFlujo) {
        self.turnos += 1;
        self.entrada.registrar(t.entrada);
        self.salida.registrar(t.salida);
        self.cache_lectura.registrar(t.cache_lectura);
        self.cache_escritura.registrar(t.cache_escritura);
        self.efectivos.registrar(t);
    }

    fn finalizar(&self, cobertura_verificada: bool, incompleto_global: bool) -> BloqueTokensAgregados {
        BloqueTokensAgregados {
            turnos: self.turnos,
            entrada: self.entrada.finalizar(cobertura_verificada, incompleto_global),
            salida: self.salida.finalizar(cobertura_verificada, incompleto_global),
            cache_lectura: self
                .cache_lectura
                .finalizar(cobertura_verificada, incompleto_global),
            cache_escritura: self
                .cache_escritura
                .finalizar(cobertura_verificada, incompleto_global),
            tokens_efectivos: self
                .efectivos
                .finalizar(cobertura_verificada, incompleto_global),
        }
    }
}

fn en_periodo_semiabierto(ts_ms: u64, desde_ms: Option<u64>, hasta_exclusivo_ms: Option<u64>) -> bool {
    desde_ms.is_none_or(|d| ts_ms >= d) && hasta_exclusivo_ms.is_none_or(|h| ts_ms < h)
}

fn reconciliar_turnos(eventos: &[RegistroTurnoFlujo]) -> BTreeMap<String, EstadoClaveTurno<'_>> {
    let mut por_clave: BTreeMap<String, EstadoClaveTurno> = BTreeMap::new();
    for ev in eventos {
        let clave = normalizar_turno_clave(&ev.turno_clave);

        let mut norm = Cow::Borrowed(ev);
        match por_clave.get_mut(&clave) {
            None => {
                por_clave.insert(clave, EstadoClaveTurno::Confirmado(norm));
            }
            Some(EstadoClaveTurno::Confirmado(actual)) => {
                if norm.revision > actual.revision {
                    if actual.ts_cierre_efectivo_ms.is_some()
                        && actual.ts_cierre_efectivo_ms != norm.ts_cierre_efectivo_ms
                    {
                        norm.to_mut().ts_cierre_efectivo_ms = actual.ts_cierre_efectivo_ms;
                    }
                    *actual = norm;
                } else if norm.revision < actual.revision {
                } else if !actual.valores_equivalentes(&norm) {
                    let mut flujos = BTreeSet::new();
                    flujos.insert(actual.flujo_id.clone());
                    flujos.extend(actual.titulares_adicionales.iter().cloned());
                    flujos.insert(norm.flujo_id.clone());
                    flujos.extend(norm.titulares_adicionales.iter().cloned());
                    let ts = actual.ts_cierre_efectivo_ms.or(norm.ts_cierre_efectivo_ms);
                    let rev = actual.revision;
                    por_clave.insert(
                        clave,
                        EstadoClaveTurno::Conflicto {
                            revision: rev,
                            ts_cierre_efectivo_ms: ts,
                            flujos_afectados: flujos,
                        },
                    );
                }
            }
            Some(EstadoClaveTurno::Conflicto {
                revision,
                ts_cierre_efectivo_ms,
                flujos_afectados,
            }) => {
                if norm.revision > *revision {
                    if ts_cierre_efectivo_ms.is_some()
                        && *ts_cierre_efectivo_ms != norm.ts_cierre_efectivo_ms
                    {
                        norm.to_mut().ts_cierre_efectivo_ms = *ts_cierre_efectivo_ms;
                    }
                    por_clave.insert(clave, EstadoClaveTurno::Confirmado(norm));
                } else if norm.revision == *revision {
                    flujos_afectados.insert(norm.flujo_id.clone());
                    flujos_afectados.extend(norm.titulares_adicionales.iter().cloned());
                }
            }
        }
    }
    por_clave
}

pub fn evaluar_cobertura_horizonte(
    horizonte: HorizonteObservacionTokens,
    desde_ms: Option<u64>,
    hasta_exclusivo_ms: Option<u64>,
) -> &'static str {
    let Some(ini) = horizonte.inicio_observacion_ms else {
        return "sin_cobertura";
    };
    let h_cubierto = horizonte.retenido_desde_ms.map_or(ini, |ret| ini.max(ret));
    if let Some(fin) = horizonte.hasta_observado_ms {
        if fin < h_cubierto {
            return "sin_cobertura";
        }
    }
    if let Some(h) = hasta_exclusivo_ms {
        if h <= h_cubierto {
            return "sin_cobertura";
        }
    }
    if let (Some(d), Some(fin)) = (desde_ms, horizonte.hasta_observado_ms) {
        if d >= fin && hasta_exclusivo_ms.is_none_or(|h| h >= fin) {
            return "sin_cobertura";
        }
    }
    let hubo_eviccion_sobre_inicio =
        horizonte.evicciones > 0 || horizonte.retenido_desde_ms.is_some_and(|ret| ret > ini);
    let empieza_antes = match desde_ms {
        Some(d) => d < h_cubierto || (horizonte.evicciones > 0 && d <= ini),
        None => hubo_eviccion_sobre_inicio,
    };
    let termina_despues = match (hasta_exclusivo_ms, horizonte.hasta_observado_ms) {
        (Some(h), Some(fin)) => h > fin,
        _ => false,
    };
    if empieza_antes || termina_despues {
        "parcial"
    } else {
        "completa"
    }
}

pub fn aplicar_retencion_turnos(
    turnos: &mut Vec<RegistroTurnoFlujo>,
    capacidad_max: usize,
    horizonte: &mut HorizonteObservacionTokens,
) {
    let cap = capacidad_max.max(1);
    if turnos.len() <= cap {
        return;
    }
    let drenar = turnos.len() - cap;
    let mut max_ts_eviccionado: Option<u64> = None;
    for ev in turnos.drain(0..drenar) {
        if let Some(ts) = ev.ts_cierre_efectivo_ms {
            max_ts_eviccionado = Some(max_ts_eviccionado.map_or(ts, |m| m.max(ts)));
        }
    }
    horizonte.evicciones = horizonte.evicciones.saturating_add(drenar as u64);
    let min_conservado = turnos
        .iter()
        .filter_map(|t| t.ts_cierre_efectivo_ms)
        .min();
    let frontera_eviccion = max_ts_eviccionado.map(|ts| ts.saturating_add(1));
    let nuevo_retenido = match (min_conservado, frontera_eviccion) {
        (Some(min_c), Some(front)) => Some(min_c.max(front)),
        (Some(min_c), None) => Some(min_c),
        (None, Some(front)) => Some(front),
        (None, None) => horizonte.hasta_observado_ms.or(horizonte.inicio_observacion_ms),
    };
    if let Some(nr) = nuevo_retenido {
        horizonte.retenido_desde_ms =
            Some(horizonte.retenido_desde_ms.map_or(nr, |prev| prev.max(nr)));
    }
}

pub fn calcular_tokens_flujo_con_horizonte(
    flujo_id: &str,
    eventos: &[RegistroTurnoFlujo],
    desde_ms: Option<u64>,
    hasta_exclusivo_ms: Option<u64>,
    horizonte: HorizonteObservacionTokens,
) -> ResumenTokensFlujo {
    let reconciliados = reconciliar_turnos(eventos);
    let mut ac_exc = AcumuladorBloque::default();
    let mut ac_comp = AcumuladorBloque::default();
    let mut ac_uni = AcumuladorBloque::default();
    let mut fuentes = BTreeSet::new();

    let mut conflictos = 0usize;
    let mut turnos_sin_periodo = 0usize;
    let mut turnos_identificados = 0usize;
    let mut turnos_atribuibles = 0usize;

    for (_clave, estado) in &reconciliados {
        match estado {
            EstadoClaveTurno::Conflicto {
                ts_cierre_efectivo_ms,
                flujos_afectados,
                ..
            } => {
                if !flujos_afectados.contains(flujo_id) {
                    continue;
                }
                let cae_en_ventana = match ts_cierre_efectivo_ms {
                    Some(ts) => en_periodo_semiabierto(*ts, desde_ms, hasta_exclusivo_ms),
                    None => true,
                };
                if cae_en_ventana {
                    turnos_identificados += 1;
                    conflictos += 1;
                }
            }
            EstadoClaveTurno::Confirmado(t) => {
                if !t.pertenece_a(flujo_id) {
                    continue;
                }
                let Some(ts) = t.ts_cierre_efectivo_ms else {
                    turnos_identificados += 1;
                    turnos_sin_periodo += 1;
                    continue;
                };
                if !en_periodo_semiabierto(ts, desde_ms, hasta_exclusivo_ms) {
                    continue;
                }
                turnos_identificados += 1;
                turnos_atribuibles += 1;
                if !t.fuente.is_empty() {
                    fuentes.insert(t.fuente.clone());
                }
                if t.es_compartido() {
                    ac_comp.registrar(t);
                } else {
                    ac_exc.registrar(t);
                }
                ac_uni.registrar(t);
            }
        }
    }

    let cob_horizonte = evaluar_cobertura_horizonte(horizonte, desde_ms, hasta_exclusivo_ms);
    let cobertura_periodo_completa = cob_horizonte == "completa";
    let incompleto_global = !cobertura_periodo_completa || conflictos > 0 || turnos_sin_periodo > 0;
    let exclusivo = ac_exc.finalizar(cobertura_periodo_completa, incompleto_global);
    let compartido = ac_comp.finalizar(cobertura_periodo_completa, incompleto_global);
    let union = ac_uni.finalizar(cobertura_periodo_completa, incompleto_global);

    let observados_por_campo = ConteoPorCampo {
        entrada: ac_uni.entrada.n_obs,
        salida: ac_uni.salida.n_obs,
        cache_lectura: ac_uni.cache_lectura.n_obs,
        cache_escritura: ac_uni.cache_escritura.n_obs,
        tokens_efectivos: ac_uni.efectivos.n_obs,
    };
    let estimados_por_campo = ConteoPorCampo {
        entrada: ac_uni.entrada.n_est,
        salida: ac_uni.salida.n_est,
        cache_lectura: ac_uni.cache_lectura.n_est,
        cache_escritura: ac_uni.cache_escritura.n_est,
        tokens_efectivos: ac_uni.efectivos.n_est,
    };
    let faltantes_por_campo = ConteoPorCampo {
        entrada: ac_uni.entrada.n_falt,
        salida: ac_uni.salida.n_falt,
        cache_lectura: ac_uni.cache_lectura.n_falt,
        cache_escritura: ac_uni.cache_escritura.n_falt,
        tokens_efectivos: ac_uni.efectivos.n_falt,
    };

    let hay_estimados_o_faltantes = estimados_por_campo.entrada > 0
        || estimados_por_campo.salida > 0
        || estimados_por_campo.cache_lectura > 0
        || estimados_por_campo.cache_escritura > 0
        || estimados_por_campo.tokens_efectivos > 0
        || faltantes_por_campo.entrada > 0
        || faltantes_por_campo.salida > 0
        || faltantes_por_campo.cache_lectura > 0
        || faltantes_por_campo.cache_escritura > 0
        || faltantes_por_campo.tokens_efectivos > 0;

    let estado_cobertura = if cob_horizonte == "sin_cobertura" && turnos_identificados == 0 {
        "sin_cobertura"
    } else if !cobertura_periodo_completa
        || conflictos > 0
        || turnos_sin_periodo > 0
        || hay_estimados_o_faltantes
    {
        "parcial"
    } else {
        "completa"
    };

    ResumenTokensFlujo {
        desde_ms,
        hasta_exclusivo_ms,
        fuente_primaria: "registro_fabrica_daemon".into(),
        fuentes_observadas: fuentes.into_iter().collect(),
        exclusivo,
        compartido,
        union,
        cobertura: CoberturaTokensFlujo {
            turnos_identificados,
            turnos_atribuibles,
            observados_por_campo,
            estimados_por_campo,
            faltantes_por_campo,
            conflictos,
            turnos_sin_periodo,
            inicio_observacion_ms: horizonte.inicio_observacion_ms,
            retenido_desde_ms: horizonte.retenido_desde_ms,
            horizonte_cubierto_ms: horizonte.horizonte_cubierto_ms(),
            hasta_observado_ms: horizonte.hasta_observado_ms,
            evicciones: horizonte.evicciones,
            estado: estado_cobertura.into(),
        },
        conciliacion_tel: None,
    }
}

pub fn conciliar_con_telemetria_ro(
    ruta_tel_db: &Path,
    flujo_id: &str,
    eventos: &[RegistroTurnoFlujo],
    desde_ms: Option<u64>,
    hasta_exclusivo_ms: Option<u64>,
) -> ConciliacionTel {
    if !ruta_tel_db.is_file() {
        return ConciliacionTel {
            disponible: false,
            solo_lectura: true,
            turnos_evaluados: 0,
            coincidencias_exactas: 0,
            desfases_periodo: 0,
            diferencias_valor_revision: 0,
            ceros_indeterminados_tel: 0,
            sin_fila_en_tel: 0,
            motivo: Some("telemetria_no_existe".into()),
        };
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(ruta_tel_db, flags) else {
        return ConciliacionTel {
            disponible: false,
            solo_lectura: true,
            turnos_evaluados: 0,
            coincidencias_exactas: 0,
            desfases_periodo: 0,
            diferencias_valor_revision: 0,
            ceros_indeterminados_tel: 0,
            sin_fila_en_tel: 0,
            motivo: Some("no_se_pudo_abrir_lectura".into()),
        };
    };

    let tiene_columna = conn
        .prepare("SELECT 1 FROM pragma_table_info('turnos_metricas') WHERE name = 'turno_clave'")
        .and_then(|mut st| st.exists([]))
        .unwrap_or(false);
    if !tiene_columna {
        return ConciliacionTel {
            disponible: false,
            solo_lectura: true,
            turnos_evaluados: 0,
            coincidencias_exactas: 0,
            desfases_periodo: 0,
            diferencias_valor_revision: 0,
            ceros_indeterminados_tel: 0,
            sin_fila_en_tel: 0,
            motivo: Some("esquema_sin_turno_clave".into()),
        };
    }

    let mut alias_crudos: HashMap<String, String> = HashMap::new();
    for ev in eventos {
        let norm = normalizar_turno_clave(&ev.turno_clave);
        if ev.turno_clave != norm {
            alias_crudos.insert(norm, ev.turno_clave.clone());
        }
    }

    let reconciliados = reconciliar_turnos(eventos);
    let mut stmt = match conn.prepare(
        "SELECT ts_ms, tokens_in, tokens_out, cache_read_tokens, cache_write_tokens
           FROM turnos_metricas
          WHERE turno_clave = ?1
          LIMIT 1",
    ) {
        Ok(s) => s,
        Err(_) => {
            return ConciliacionTel {
                disponible: false,
                solo_lectura: true,
                turnos_evaluados: 0,
                coincidencias_exactas: 0,
                desfases_periodo: 0,
                diferencias_valor_revision: 0,
                ceros_indeterminados_tel: 0,
                sin_fila_en_tel: 0,
                motivo: Some("consulta_no_disponible".into()),
            };
        }
    };

    let mut turnos_evaluados = 0usize;
    let mut coincidencias_exactas = 0usize;
    let mut desfases_periodo = 0usize;
    let mut diferencias_valor_revision = 0usize;
    let mut ceros_indeterminados_tel = 0usize;
    let mut sin_fila_en_tel = 0usize;

    for (clave_norm, estado) in &reconciliados {
        let EstadoClaveTurno::Confirmado(t) = estado else {
            continue;
        };
        if !t.pertenece_a(flujo_id) {
            continue;
        }
        let mut leer_fila = |k: &str| -> Option<(i64, i64, i64, i64, i64)> {
            stmt.query_row([k], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .ok()
        };

        let fila = leer_fila(clave_norm)
            .or_else(|| alias_crudos.get(clave_norm).and_then(|crudo| leer_fila(crudo)));

        let en_fabrica = t
            .ts_cierre_efectivo_ms
            .is_some_and(|ts| en_periodo_semiabierto(ts, desde_ms, hasta_exclusivo_ms));

        let Some((tel_ts, tel_in, tel_out, tel_cr, tel_cw)) = fila else {
            if en_fabrica {
                turnos_evaluados += 1;
                sin_fila_en_tel += 1;
            }
            continue;
        };

        let tel_ts_u64 = tel_ts.max(0) as u64;
        let en_tel = en_periodo_semiabierto(tel_ts_u64, desde_ms, hasta_exclusivo_ms);
        if !en_fabrica && !en_tel {
            continue;
        }
        turnos_evaluados += 1;
        if en_fabrica != en_tel {
            desfases_periodo += 1;
        }

        let mut dif_valor = false;
        let mut cero_indet = false;
        for (valor_fabrica, tel_val) in [
            (t.entrada, tel_in),
            (t.salida, tel_out),
            (t.cache_lectura, tel_cr),
            (t.cache_escritura, tel_cw),
        ] {
            match valor_fabrica {
                ValorToken::Observado(v) => {
                    if (tel_val.max(0) as u64) != v {
                        dif_valor = true;
                    }
                }
                ValorToken::Estimado(v) => {
                    if tel_val == 0 {
                        cero_indet = true;
                    } else if (tel_val.max(0) as u64) != v {
                        dif_valor = true;
                    }
                }
                ValorToken::Faltante => {
                    if tel_val == 0 {
                        cero_indet = true;
                    } else {
                        dif_valor = true;
                    }
                }
            }
        }
        if cero_indet {
            ceros_indeterminados_tel += 1;
        }
        if dif_valor {
            diferencias_valor_revision += 1;
        }
        if en_fabrica == en_tel && !dif_valor && !cero_indet {
            coincidencias_exactas += 1;
        }
    }

    ConciliacionTel {
        disponible: true,
        solo_lectura: true,
        turnos_evaluados,
        coincidencias_exactas,
        desfases_periodo,
        diferencias_valor_revision,
        ceros_indeterminados_tel,
        sin_fila_en_tel,
        motivo: None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfigAlertasFlujo {
    pub habilitadas: bool,
    #[serde(alias = "incluir_igualdad")]
    pub incluir_igualdad: bool,
    #[serde(alias = "alertar_en_minimo_atestiguado")]
    pub alertar_en_minimo_atestiguado: bool,
    #[serde(alias = "ram_exclusiva_bytes", skip_serializing_if = "Option::is_none")]
    pub ram_exclusiva_bytes: Option<u64>,
    #[serde(alias = "ram_union_bytes", skip_serializing_if = "Option::is_none")]
    pub ram_union_bytes: Option<u64>,
    #[serde(alias = "disco_logico_bytes", skip_serializing_if = "Option::is_none")]
    pub disco_logico_bytes: Option<u64>,
    #[serde(alias = "tokens_entrada", skip_serializing_if = "Option::is_none")]
    pub tokens_entrada: Option<u64>,
    #[serde(alias = "tokens_salida", skip_serializing_if = "Option::is_none")]
    pub tokens_salida: Option<u64>,
    #[serde(alias = "tokens_efectivos", skip_serializing_if = "Option::is_none")]
    pub tokens_efectivos: Option<u64>,
}

impl ConfigAlertasFlujo {
    pub fn tiene_umbrales(&self) -> bool {
        self.mide_ram() || self.disco_logico_bytes.is_some() || self.mide_tokens()
    }

    fn mide_ram(&self) -> bool {
        self.ram_exclusiva_bytes.is_some() || self.ram_union_bytes.is_some()
    }

    fn mide_tokens(&self) -> bool {
        self.tokens_entrada.is_some()
            || self.tokens_salida.is_some()
            || self.tokens_efectivos.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EstadoAlertaMetrica {
    pub metrica: String,
    pub umbral: u64,
    pub valor_observado: Option<f64>,
    pub minimo_atestiguado: f64,
    pub cobertura: String,
    pub estado: String,
    pub activa: bool,
    pub emitida_nueva: bool,
    pub suprimida_por_repeticion: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motivo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub huella: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EvaluacionAlertasFlujo {
    pub habilitadas: bool,
    pub solo_informativas: bool,
    pub estado_global: String,
    pub activa: bool,
    pub emitida_nueva: bool,
    pub suprimida_por_repeticion: bool,
    pub configuracion: ConfigAlertasFlujo,
    pub metricas: Vec<EstadoAlertaMetrica>,
}

fn prefijo_huella_flujo(flujo_id: &str) -> String {
    format!("{flujo_id}|alr-")
}

fn limpiar_huellas_de_flujo(huellas: &mut BTreeSet<String>, flujo_id: &str) {
    let prefijo = prefijo_huella_flujo(flujo_id);
    huellas.retain(|h| !h.starts_with(&prefijo));
}

fn huella_alerta_brecha(
    flujo_id: &str,
    metrica: &str,
    umbral: u64,
    incluir_igualdad: bool,
    minimo_atest: bool,
) -> String {
    let payload = format!(
        "{flujo_id}|{metrica}|{umbral}|{incluir_igualdad}|{minimo_atest}"
    );
    let digest = hex::encode(Sha256::digest(payload.as_bytes()));
    format!("{flujo_id}|alr-{}", &digest[..32])
}

fn supera_umbral(valor: f64, umbral: u64, incluir_igualdad: bool) -> bool {
    let u = umbral as f64;
    if incluir_igualdad {
        valor >= u
    } else {
        valor > u
    }
}

pub fn evaluar_alertas_flujo(
    flujo_id: &str,
    cfg: &ConfigAlertasFlujo,
    memoria: &ResumenMemoriaFlujo,
    disco: &ResumenDiscoFlujo,
    tokens: &ResumenTokensFlujo,
    huellas_emitidas: &mut BTreeSet<String>,
) -> EvaluacionAlertasFlujo {
    if !cfg.habilitadas {
        limpiar_huellas_de_flujo(huellas_emitidas, flujo_id);
        return EvaluacionAlertasFlujo {
            habilitadas: false,
            solo_informativas: true,
            estado_global: "deshabilitadas".into(),
            activa: false,
            emitida_nueva: false,
            suprimida_por_repeticion: false,
            configuracion: cfg.clone(),
            metricas: Vec::new(),
        };
    }

    if !cfg.tiene_umbrales() {
        limpiar_huellas_de_flujo(huellas_emitidas, flujo_id);
        return EvaluacionAlertasFlujo {
            habilitadas: true,
            solo_informativas: true,
            estado_global: "sin_umbrales".into(),
            activa: false,
            emitida_nueva: false,
            suprimida_por_repeticion: false,
            configuracion: cfg.clone(),
            metricas: Vec::new(),
        };
    }

    struct InsumoMetrica<'a> {
        nombre: &'a str,
        umbral: Option<u64>,
        observado_completo: Option<f64>,
        minimo_atestiguado: f64,
        cobertura: &'a str,
    }

    let ram_exc_obs = memoria
        .pico_observado_exclusivo_bytes
        .or(memoria.exclusivo_bytes)
        .map(|v| v as f64);
    let ram_uni_obs = memoria
        .pico_observado_union_bytes
        .or(memoria.union_bytes)
        .map(|v| v as f64);

    let cob_tok_in = if tokens.cobertura.estado == "completa"
        && tokens.union.entrada.estado == "observado"
    {
        "completa"
    } else if tokens.cobertura.estado == "sin_cobertura" {
        "sin_cobertura"
    } else {
        "parcial"
    };
    let cob_tok_out = if tokens.cobertura.estado == "completa"
        && tokens.union.salida.estado == "observado"
    {
        "completa"
    } else if tokens.cobertura.estado == "sin_cobertura" {
        "sin_cobertura"
    } else {
        "parcial"
    };
    let cob_tok_ef = if tokens.cobertura.estado == "completa"
        && tokens.union.tokens_efectivos.estado == "observado"
    {
        "completa"
    } else if tokens.cobertura.estado == "sin_cobertura" {
        "sin_cobertura"
    } else {
        "parcial"
    };

    let insumos = [
        InsumoMetrica {
            nombre: "ramExclusivaBytes",
            umbral: cfg.ram_exclusiva_bytes,
            observado_completo: (memoria.cobertura == "completa").then_some(ram_exc_obs).flatten(),
            minimo_atestiguado: memoria.minimo_atestiguado_exclusivo_bytes as f64,
            cobertura: &memoria.cobertura,
        },
        InsumoMetrica {
            nombre: "ramUnionBytes",
            umbral: cfg.ram_union_bytes,
            observado_completo: (memoria.cobertura == "completa").then_some(ram_uni_obs).flatten(),
            minimo_atestiguado: memoria.minimo_atestiguado_union_bytes as f64,
            cobertura: &memoria.cobertura,
        },
        InsumoMetrica {
            nombre: "discoLogicoBytes",
            umbral: cfg.disco_logico_bytes,
            observado_completo: (disco.cobertura == "completa")
                .then_some(disco.exclusivo.bytes_logicos_medidos as f64),
            minimo_atestiguado: disco.exclusivo.bytes_logicos_medidos as f64,
            cobertura: &disco.cobertura,
        },
        InsumoMetrica {
            nombre: "tokensEntrada",
            umbral: cfg.tokens_entrada,
            observado_completo: (cob_tok_in == "completa")
                .then(|| tokens.union.entrada.observado.map(|v| v as f64))
                .flatten(),
            minimo_atestiguado: tokens.union.entrada.minimo_atestiguado as f64,
            cobertura: cob_tok_in,
        },
        InsumoMetrica {
            nombre: "tokensSalida",
            umbral: cfg.tokens_salida,
            observado_completo: (cob_tok_out == "completa")
                .then(|| tokens.union.salida.observado.map(|v| v as f64))
                .flatten(),
            minimo_atestiguado: tokens.union.salida.minimo_atestiguado as f64,
            cobertura: cob_tok_out,
        },
        InsumoMetrica {
            nombre: "tokensEfectivos",
            umbral: cfg.tokens_efectivos,
            observado_completo: (cob_tok_ef == "completa")
                .then_some(tokens.union.tokens_efectivos.observado)
                .flatten(),
            minimo_atestiguado: tokens.union.tokens_efectivos.minimo_atestiguado,
            cobertura: cob_tok_ef,
        },
    ];

    let mut metricas = Vec::new();
    let mut huellas_activas_flujo = BTreeSet::new();
    let mut alguna_alerta = false;
    let mut alguna_indeterminada = false;
    let mut alguna_nueva = false;
    let mut alguna_suprimida = false;

    for m in insumos {
        let Some(umbral) = m.umbral else {
            continue;
        };
        let huella = huella_alerta_brecha(
            flujo_id,
            m.nombre,
            umbral,
            cfg.incluir_igualdad,
            cfg.alertar_en_minimo_atestiguado,
        );

        let (estado, motivo) = if m.cobertura == "completa" {
            if let Some(v) = m.observado_completo {
                if supera_umbral(v, umbral, cfg.incluir_igualdad) {
                    ("alerta", Some("umbral_superado".to_owned()))
                } else {
                    ("sano", None)
                }
            } else {
                ("indeterminado", Some("cobertura_incompleta".to_owned()))
            }
        } else if cfg.alertar_en_minimo_atestiguado
            && supera_umbral(m.minimo_atestiguado, umbral, cfg.incluir_igualdad)
        {
            ("alerta", Some("minimo_atestiguado_superado".to_owned()))
        } else {
            ("indeterminado", Some("cobertura_incompleta".to_owned()))
        };

        if estado == "alerta" {
            alguna_alerta = true;
            huellas_activas_flujo.insert(huella.clone());
            let ya_emitida = !huellas_emitidas.insert(huella.clone());
            let emitida_nueva = !ya_emitida;
            let suprimida = ya_emitida;
            if emitida_nueva {
                alguna_nueva = true;
            }
            if suprimida {
                alguna_suprimida = true;
            }
            metricas.push(EstadoAlertaMetrica {
                metrica: m.nombre.into(),
                umbral,
                valor_observado: m.observado_completo,
                minimo_atestiguado: m.minimo_atestiguado,
                cobertura: m.cobertura.into(),
                estado: estado.into(),
                activa: true,
                emitida_nueva,
                suprimida_por_repeticion: suprimida,
                motivo,
                huella: Some(huella),
            });
        } else {
            if estado == "indeterminado" {
                alguna_indeterminada = true;
                huellas_activas_flujo.insert(huella.clone());
            } else {
                huellas_emitidas.remove(&huella);
            }
            metricas.push(EstadoAlertaMetrica {
                metrica: m.nombre.into(),
                umbral,
                valor_observado: m.observado_completo,
                minimo_atestiguado: m.minimo_atestiguado,
                cobertura: m.cobertura.into(),
                estado: estado.into(),
                activa: false,
                emitida_nueva: false,
                suprimida_por_repeticion: false,
                motivo,
                huella: None,
            });
        }
    }

    let prefijo_flujo = prefijo_huella_flujo(flujo_id);
    huellas_emitidas.retain(|h| !h.starts_with(&prefijo_flujo) || huellas_activas_flujo.contains(h));

    let estado_global = if alguna_alerta {
        "alerta"
    } else if alguna_indeterminada {
        "indeterminado"
    } else {
        "sano"
    };

    EvaluacionAlertasFlujo {
        habilitadas: true,
        solo_informativas: true,
        estado_global: estado_global.into(),
        activa: alguna_alerta,
        emitida_nueva: alguna_nueva,
        suprimida_por_repeticion: alguna_alerta && !alguna_nueva && alguna_suprimida,
        configuracion: cfg.clone(),
        metricas,
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ArchivoTurnosPersistido {
    #[serde(skip_serializing_if = "Option::is_none")]
    secuencia_base: Option<u64>,
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    inicio_observacion_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retenido_desde_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hasta_observado_ms: Option<u64>,
    #[serde(default)]
    evicciones: u64,
    turnos: Vec<RegistroTurnoFlujo>,
}

fn leer_turnos_fabrica(
    ruta: &Path, abrir: impl Fn(&str, Vec<u8>) -> Result<Vec<u8>, String>,
) -> Result<(ArchivoTurnosPersistido, Option<u64>), String> {
    let leer = |archivo: &Path, aad: &str| -> Result<Option<ArchivoTurnosPersistido>, String> {
        let bytes = match fs::read(archivo) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("No se pudo leer recursos de fábrica: {e}")),
        };
        let plano = Zeroizing::new(abrir(aad, bytes)?);
        serde_json::from_slice(&plano).map(Some).map_err(|e| format!("Registro de recursos de fábrica inválido: {e}"))
    };
    let mut base = leer(ruta, AAD_RECURSOS_TURNOS)?;
    let secuencia = base.as_ref().map(|a| a.evicciones + a.turnos.len() as u64);
    if let Some(mut lote) = leer(&ruta.with_extension("lote.enc"), AAD_INCREMENTO)? {
        let desde = lote.secuencia_base.ok_or("Lote de fábrica sin secuencia")?;
        let n = secuencia.ok_or("Falta la base del registro de fábrica")?;
        if desde == n {
            let mut anteriores = base.take().unwrap();
            let quitar = lote.evicciones.checked_sub(anteriores.evicciones)
                .filter(|&d| d <= anteriores.turnos.len() as u64).ok_or("Horizonte de fábrica incompatible")?;
            anteriores.turnos.drain(..quitar as usize);
            anteriores.turnos.append(&mut lote.turnos);
            lote.turnos = anteriores.turnos;
            base = Some(lote);
        } else if desde.saturating_add(lote.turnos.len() as u64) > n {
            return Err("Lote de fábrica separado de su base".into());
        }
    }
    Ok((base.unwrap_or_default(), secuencia))
}

impl ArchivoTurnosPersistido {
    fn horizonte_normalizado(&self) -> HorizonteObservacionTokens {
        let min_ts = self.turnos.iter().filter_map(|t| t.ts_cierre_efectivo_ms).min();
        let max_ts = self
            .turnos
            .iter()
            .filter_map(|t| t.ts_cierre_efectivo_ms)
            .max()
            .map(|t| t.saturating_add(1));
        let inicio = self.inicio_observacion_ms.or(min_ts);
        let hasta = match (self.hasta_observado_ms, max_ts, inicio) {
            (Some(h), Some(m), _) => Some(h.max(m)),
            (Some(h), None, _) => Some(h),
            (None, Some(m), _) => Some(m),
            (None, None, Some(ini)) => Some(ini),
            (None, None, None) => None,
        };
        HorizonteObservacionTokens {
            inicio_observacion_ms: inicio,
            retenido_desde_ms: self.retenido_desde_ms,
            hasta_observado_ms: hasta,
            evicciones: self.evicciones,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ArchivoAlertasPersistido {
    version: u32,
    por_flujo: BTreeMap<String, ConfigAlertasFlujo>,
    #[serde(default)]
    huellas_emitidas: BTreeSet<String>,
}

#[derive(Default)]
struct EstadoMemoriaFabrica {
    cargado_turnos: bool,
    secuencia_base: Option<u64>,
    cambios_alertas: BTreeSet<String>,
    cargado_alertas: bool,
    turnos_corrupto: Option<String>,
    alertas_corrupto: Option<String>,
    observacion_viva_en_proceso: bool,
    horizonte_tokens: HorizonteObservacionTokens,

    turnos: Arc<Vec<RegistroTurnoFlujo>>,
    cortes_rss: VecDeque<CorteRss>,
    versiones_pertenencia: HashMap<String, ((String, String, String), u64)>,
    alertas: BTreeMap<String, ConfigAlertasFlujo>,
    huellas_emitidas: BTreeSet<String>,
}

#[derive(Default)]
pub struct ColectorFabricaRecursos {
    io: Mutex<()>,
    estado: Mutex<EstadoMemoriaFabrica>,
}

#[derive(Debug, Clone)]
pub struct MetaFlujoResuelto {
    pub id: String,
    pub slug: Option<String>,
    pub nombre: String,
    pub cwd: String,
    pub reutilizable: bool,
    pub worktrees_propios: Vec<PathBuf>,
    pub worktrees_compartidos: Vec<PathBuf>,
}

pub fn aplicar_parche_alertas(actual: &ConfigAlertasFlujo, datos: &Value) -> Result<ConfigAlertasFlujo, String> {
    if datos["limpiar"].as_bool() == Some(true) {
        return Ok(ConfigAlertasFlujo::default());
    }
    let fuente = datos
        .get("configurar")
        .filter(|v| v.is_object())
        .or_else(|| datos.get("configuracion").filter(|v| v.is_object()))
        .unwrap_or(datos);

    let mut cfg = actual.clone();
    let mut toco_umbral = false;

    let leer_umbral_u64 = |claves: &[&str]| -> Result<Option<Option<u64>>, String> {
        for k in claves {
            if let Some(v) = fuente.get(*k) {
                if v.is_null() {
                    return Ok(Some(None));
                }
                if let Some(n) = v.as_u64() {
                    return Ok(Some((n > 0).then_some(n)));
                }
                if let Some(i) = v.as_i64() {
                    if i < 0 {
                        return Err(format!("El umbral «{k}» no puede ser negativo."));
                    }
                    return Ok(Some((i > 0).then_some(i as u64)));
                }
                return Err(format!("El umbral «{k}» debe ser un entero positivo o null."));
            }
        }
        Ok(None)
    };

    let leer_mib = |claves: &[&str]| -> Result<Option<Option<u64>>, String> {
        for k in claves {
            if let Some(v) = fuente.get(*k) {
                if v.is_null() {
                    return Ok(Some(None));
                }
                if let Some(n) = v.as_f64() {
                    if !n.is_finite() || n < 0.0 {
                        return Err(format!("El umbral «{k}» debe ser un número no negativo."));
                    }
                    let bytes = (n * 1024.0 * 1024.0).round() as u64;
                    return Ok(Some((bytes > 0).then_some(bytes)));
                }
                return Err(format!("El umbral «{k}» debe ser numérico en MiB."));
            }
        }
        Ok(None)
    };

    if let Some(u) = leer_umbral_u64(&["ramExclusivaBytes", "ram_exclusiva_bytes"])? {
        cfg.ram_exclusiva_bytes = u;
        toco_umbral = true;
    } else if let Some(u) = leer_mib(&["ramExclusivaMib", "ram_exclusiva_mib", "ramMib", "ram_mib"])? {
        cfg.ram_exclusiva_bytes = u;
        toco_umbral = true;
    }

    if let Some(u) = leer_umbral_u64(&["ramUnionBytes", "ram_union_bytes"])? {
        cfg.ram_union_bytes = u;
        toco_umbral = true;
    } else if let Some(u) = leer_mib(&["ramUnionMib", "ram_union_mib"])? {
        cfg.ram_union_bytes = u;
        toco_umbral = true;
    }

    if let Some(u) = leer_umbral_u64(&["discoLogicoBytes", "disco_logico_bytes"])? {
        cfg.disco_logico_bytes = u;
        toco_umbral = true;
    } else if let Some(u) = leer_mib(&["discoLogicoMib", "disco_logico_mib", "discoMib", "disco_mib"])? {
        cfg.disco_logico_bytes = u;
        toco_umbral = true;
    }

    if let Some(u) = leer_umbral_u64(&["tokensEntrada", "tokens_entrada", "tokensIn", "tokens_in"])? {
        cfg.tokens_entrada = u;
        toco_umbral = true;
    }
    if let Some(u) = leer_umbral_u64(&["tokensSalida", "tokens_salida", "tokensOut", "tokens_out"])? {
        cfg.tokens_salida = u;
        toco_umbral = true;
    }
    if let Some(u) = leer_umbral_u64(&["tokensEfectivos", "tokens_efectivos", "tokensEf", "tokens_ef"])? {
        cfg.tokens_efectivos = u;
        toco_umbral = true;
    }

    for k in ["incluirIgualdad", "incluir_igualdad"] {
        if let Some(b) = fuente.get(k).and_then(Value::as_bool) {
            cfg.incluir_igualdad = b;
        }
    }
    for k in ["alertarEnMinimoAtestiguado", "alertar_en_minimo_atestiguado"] {
        if let Some(b) = fuente.get(k).and_then(Value::as_bool) {
            cfg.alertar_en_minimo_atestiguado = b;
        }
    }

    let mut explicito_hab = None;
    for k in ["habilitadas", "activar"] {
        if let Some(b) = fuente.get(k).and_then(Value::as_bool) {
            explicito_hab = Some(b);
        }
    }
    if fuente.get("desactivar").and_then(Value::as_bool) == Some(true) {
        explicito_hab = Some(false);
    }
    if let Some(h) = explicito_hab {
        cfg.habilitadas = h;
    } else if toco_umbral && cfg.tiene_umbrales() {
        cfg.habilitadas = true;
    } else if !cfg.tiene_umbrales() {
        cfg.habilitadas = false;
    }

    Ok(cfg)
}

pub fn es_peticion_configurar_alertas(datos: &Value) -> bool {
    if let Some(acc) = datos["accion"].as_str() {
        return acc != "leer";
    }
    [
        "configurar",
        "configuracion",
        "limpiar",
        "habilitadas",
        "activar",
        "desactivar",
        "incluirIgualdad",
        "incluir_igualdad",
        "alertarEnMinimoAtestiguado",
        "alertar_en_minimo_atestiguado",
        "ramExclusivaBytes",
        "ram_exclusiva_bytes",
        "ramMib",
        "ram_mib",
        "ramUnionBytes",
        "ram_union_bytes",
        "ramUnionMib",
        "ram_union_mib",
        "discoLogicoBytes",
        "disco_logico_bytes",
        "discoMib",
        "disco_mib",
        "tokensEntrada",
        "tokens_entrada",
        "tokensIn",
        "tokens_in",
        "tokensSalida",
        "tokens_salida",
        "tokensOut",
        "tokens_out",
        "tokensEfectivos",
        "tokens_efectivos",
        "tokensEf",
        "tokens_ef",
    ]
    .iter()
    .any(|k| datos.get(*k).is_some())
}

pub fn resolver_flujo_en_soporte(
    base: &Path,
    referencia: &str,
    defs_dag: &[super::super::dag_tokio::DefinicionFlujo],
    hilos_activos: &[MetaHilo],
) -> Result<MetaFlujoResuelto, String> {
    let buscado = referencia.trim();
    if buscado.is_empty() {
        return Err("Falta flujo_id.".into());
    }
    let slug_buscado = buscado.trim_start_matches('@').to_ascii_lowercase();

    let datos_disco = sistema::cargar_datos_disco_en(base);
    let flujos_json = datos_disco
        .as_ref()
        .and_then(|d| d.otros.get("flujos"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();

    let mut copias: BTreeMap<&Path, HashSet<&str>> = BTreeMap::new();
    for f in flujos_json {
        let Some(fid) = f["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        for n in f["nodos"].as_array().into_iter().flatten() {
            if let Some(wt) = n["_wtCwd"].as_str().filter(|s| !s.trim().is_empty()) {
                copias.entry(Path::new(wt)).or_default().insert(fid);
            }
        }
    }
    for def in defs_dag {
        for n in &def.nodos {
            if let Some(wt) = n.inicio.copia.as_deref().filter(|s| !s.trim().is_empty()) {
                copias.entry(Path::new(wt)).or_default().insert(&def.id);
            }
        }
    }
    let copias_de = |id: &str| {
        let (mut propias, mut compartidas) = (Vec::new(), Vec::new());
        for (ruta, flujos) in &copias {
            if flujos.contains(id) {
                if flujos.len() > 1 {
                    compartidas.push(ruta.to_path_buf());
                } else {
                    propias.push(ruta.to_path_buf());
                }
            }
        }
        (propias, compartidas)
    };

    let coincide = |id: &str, slug: Option<&str>, nombre: &str| -> bool {
        id == buscado
            || slug.is_some_and(|s| s.trim_start_matches('@').eq_ignore_ascii_case(&slug_buscado))
            || (!nombre.is_empty() && nombre.eq_ignore_ascii_case(buscado))
    };

    for f in flujos_json {
        let id = f["id"].as_str().unwrap_or("");
        let slug = f["slug"].as_str().filter(|s| !s.is_empty());
        let nombre = f["nombre"].as_str().unwrap_or("");
        if !id.is_empty() && coincide(id, slug, nombre) {
            let (wts_propios, wts_comp) = copias_de(id);

            let def = defs_dag.iter().find(|d| d.id == id);
            let cwd = f["cwd"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| def.map(|d| d.cwd.clone()))
                .unwrap_or_default();
            let reutilizable = f["reutilizable"]
                .as_bool()
                .or_else(|| def.map(|d| d.reutilizable))
                .unwrap_or(false);
            return Ok(MetaFlujoResuelto {
                id: id.to_owned(),
                slug: slug.map(str::to_owned).or_else(|| def.and_then(|d| d.slug.clone())),
                nombre: if nombre.is_empty() {
                    def.map(|d| d.nombre.clone()).unwrap_or_else(|| id.to_owned())
                } else {
                    nombre.to_owned()
                },
                cwd,
                reutilizable,
                worktrees_propios: wts_propios,
                worktrees_compartidos: wts_comp,
            });
        }
    }

    if let Some(d) = defs_dag
        .iter()
        .find(|d| coincide(&d.id, d.slug.as_deref(), &d.nombre))
    {
        let (worktrees_propios, worktrees_compartidos) = copias_de(&d.id);
        return Ok(MetaFlujoResuelto {
            id: d.id.clone(),
            slug: d.slug.clone(),
            nombre: if d.nombre.is_empty() {
                d.id.clone()
            } else {
                d.nombre.clone()
            },
            cwd: d.cwd.clone(),
            reutilizable: d.reutilizable,
            worktrees_propios,
            worktrees_compartidos,
        });
    }

    if let Some(m) = hilos_activos.iter().find(|m| m.flujo_id == buscado) {
        return Ok(MetaFlujoResuelto {
            id: m.flujo_id.clone(),
            slug: None,
            nombre: m.flujo_id.clone(),
            cwd: m.cwd.clone(),
            reutilizable: false,
            worktrees_propios: Vec::new(),
            worktrees_compartidos: Vec::new(),
        });
    }

    Err(format!("No se encontró el flujo «{buscado}»."))
}

pub fn validar_visibilidad_flujo(
    flujo: &MetaFlujoResuelto,
    actor: &MetaHilo,
    es_configuracion: bool,
) -> Result<(), String> {
    let propio_o_mismo_proyecto =
        flujo.id == actor.flujo_id || (!flujo.cwd.is_empty() && mismo_proyecto(&flujo.cwd, &actor.cwd));
    if es_configuracion {
        if !propio_o_mismo_proyecto {
            return Err("No puedes configurar alertas de un flujo ajeno a tu proyecto.".into());
        }
    } else if !flujo.reutilizable && !propio_o_mismo_proyecto {
        return Err("Flujo no visible para este chat.".into());
    }
    Ok(())
}

pub fn candidatos_disco_de_flujo(base: &Path, flujo: &MetaFlujoResuelto) -> Vec<CandidatoDisco> {
    let mut cands = Vec::new();
    if let Ok(id_limpio) = validar_id_flujo(&flujo.id) {
        cands.push(CandidatoDisco {
            ruta: base.join("run/dag").join(format!("{id_limpio}.jsonl")),
            compartido_declarado: false,
            requerida: false,
        });
        cands.push(CandidatoDisco {
            ruta: base.join("corridas_flujos").join(format!("{id_limpio}.jsonl")),
            compartido_declarado: false,
            requerida: false,
        });
        cands.push(CandidatoDisco {
            ruta: base.join("flujos_v2_logs").join(format!("{id_limpio}.json")),
            compartido_declarado: false,
            requerida: false,
        });
    }
    for wt in &flujo.worktrees_propios {
        cands.push(CandidatoDisco {
            ruta: wt.clone(),
            compartido_declarado: false,
            requerida: true,
        });
    }
    for wt in &flujo.worktrees_compartidos {
        cands.push(CandidatoDisco {
            ruta: wt.clone(),
            compartido_declarado: true,
            requerida: true,
        });
    }

    for rel in [
        "flujos_registrados.json",
        "datos.json",
        ARCHIVO_ALERTAS,
        "run/fabrica_recursos.enc",
        "run/fabrica_recursos.lote.enc",
        "run/diario.v1.db",
        "run/diario.v1.db-wal",
        "run/diario.v1.db-shm",
    ] {
        cands.push(CandidatoDisco {
            ruta: base.join(rel),
            compartido_declarado: true,
            requerida: false,
        });
    }
    cands
}

impl NucleoDaemon {
    fn ruta_turnos_fabrica(&self) -> Result<PathBuf, String> {
        Ok(carpeta_run_privada(&self.base)?.join(ARCHIVO_TURNOS_ENC))
    }

    fn ruta_alertas_fabrica(&self) -> PathBuf {
        self.base.join(ARCHIVO_ALERTAS)
    }

    fn sellar_bytes_fabrica(&self, aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
        if let Some(res) = self.con_dek(|dek| sellar_scratch(dek, aad, plano)) {
            return res;
        }
        if sistema::modo_protegido_para_guardar(&self.base)? {
            return Err("DAEMON_LOCKED".into());
        }
        Ok(plano.to_vec())
    }

    fn abrir_bytes_fabrica(&self, aad: &str, crudo: &[u8]) -> Result<Vec<u8>, String> {
        if es_sobre_scratch(crudo) {
            return self
                .con_dek(|dek| abrir_sobre_scratch(dek, aad, crudo))
                .ok_or_else(|| "DAEMON_LOCKED".to_owned())?;
        }
        if sistema::modo_protegido_para_guardar(&self.base)? {
            if self.esta_bloqueado() {
                return Err("DAEMON_LOCKED".into());
            }
        }
        Ok(crudo.to_vec())
    }

    fn asegurar_carga_turnos_fabrica(&self) -> Result<(), String> {
        {
            let est = mutex(&self.fabrica_recursos.estado);
            if let Some(err) = &est.turnos_corrupto {
                return Err(err.clone());
            }
            if est.cargado_turnos {
                return Ok(());
            }
        }
        let _io = mutex(&self.fabrica_recursos.io);
        {
            let est = mutex(&self.fabrica_recursos.estado);
            if let Some(err) = &est.turnos_corrupto {
                return Err(err.clone());
            }
            if est.cargado_turnos {
                return Ok(());
            }
        }
        let ruta = self.ruta_turnos_fabrica()?;
        let (archivo, secuencia) = leer_turnos_fabrica(&ruta, |aad, bytes| self.abrir_bytes_fabrica(aad, &bytes))
            .map_err(|e| {
                if e == "DAEMON_LOCKED" { return e; }
                let msg = format!("Registro de recursos de fábrica ilegible o corrupto: {e}");
                mutex(&self.fabrica_recursos.estado).turnos_corrupto = Some(msg.clone());
                msg
            })?;
        let hor_disco = secuencia.map(|_| archivo.horizonte_normalizado());
        let mut cargados = archivo.turnos;
        let mut est = mutex(&self.fabrica_recursos.estado);
        if !est.cargado_turnos {
            est.secuencia_base = secuencia;
            let previos = std::mem::take(&mut est.turnos);
            let hor_mem = est.horizonte_tokens;
            cargados.extend(Arc::unwrap_or_clone(previos));
            est.turnos = Arc::new(cargados);
            if let Some(hd) = hor_disco {
                est.horizonte_tokens.inicio_observacion_ms = match (
                    hd.inicio_observacion_ms,
                    hor_mem.inicio_observacion_ms,
                ) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                est.horizonte_tokens.retenido_desde_ms = match (
                    hd.retenido_desde_ms,
                    hor_mem.retenido_desde_ms,
                ) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                est.horizonte_tokens.hasta_observado_ms = match (
                    hd.hasta_observado_ms,
                    hor_mem.hasta_observado_ms,
                ) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                est.horizonte_tokens.evicciones =
                    hd.evicciones.saturating_add(hor_mem.evicciones);
            }
            let est_ref = &mut *est;
            aplicar_retencion_turnos(
                Arc::make_mut(&mut est_ref.turnos),
                MAX_TURNOS_REGISTRADOS,
                &mut est_ref.horizonte_tokens,
            );
            est.cargado_turnos = true;
        }
        Ok(())
    }

    fn persistir_turnos_fabrica(&self) -> Result<(), String> {
        let _io = mutex(&self.fabrica_recursos.io);
        let archivo = {
            let est = mutex(&self.fabrica_recursos.estado);
            if let Some(err) = &est.turnos_corrupto {
                return Err(err.clone());
            }
            if !est.cargado_turnos {
                return Err("Registro de recursos aún no cargado.".into());
            }
            let total = est.horizonte_tokens.evicciones + est.turnos.len() as u64;
            let base = est.secuencia_base.filter(|&n| n <= total && total - n < LOTE_TURNOS as u64
                && n >= est.horizonte_tokens.evicciones);
            let inicio = base.map_or(0, |n| (n - est.horizonte_tokens.evicciones) as usize);
            ArchivoTurnosPersistido {
                secuencia_base: base,
                version: 2,
                inicio_observacion_ms: est.horizonte_tokens.inicio_observacion_ms,
                retenido_desde_ms: est.horizonte_tokens.retenido_desde_ms,
                hasta_observado_ms: est.horizonte_tokens.hasta_observado_ms,
                evicciones: est.horizonte_tokens.evicciones,
                turnos: est.turnos[inicio..].to_vec(),
            }
        };
        let plano = Zeroizing::new(serde_json::to_vec(&archivo).map_err(|e| e.to_string())?);
        let ruta = self.ruta_turnos_fabrica()?;
        let lote = ruta.with_extension("lote.enc");
        if archivo.secuencia_base.is_some() {
            let bytes = self.sellar_bytes_fabrica(AAD_INCREMENTO, &plano)?;
            return sistema::escribir_privado_0600(&lote, &bytes);
        }
        let bytes = self.sellar_bytes_fabrica(AAD_RECURSOS_TURNOS, &plano)?;
        sistema::escribir_privado_0600(&ruta, &bytes)?;
        mutex(&self.fabrica_recursos.estado).secuencia_base = Some(archivo.evicciones + archivo.turnos.len() as u64);

        let _ = fs::remove_file(lote);
        Ok(())
    }

    fn asegurar_carga_alertas_fabrica(&self) -> Result<(), String> {
        {
            let est = mutex(&self.fabrica_recursos.estado);
            if let Some(err) = &est.alertas_corrupto {
                return Err(err.clone());
            }
            if est.cargado_alertas {
                return Ok(());
            }
        }
        let _io = mutex(&self.fabrica_recursos.io);
        {
            let est = mutex(&self.fabrica_recursos.estado);
            if let Some(err) = &est.alertas_corrupto {
                return Err(err.clone());
            }
            if est.cargado_alertas {
                return Ok(());
            }
        }
        let ruta = self.ruta_alertas_fabrica();
        let doc = match fs::read(&ruta) {
            Ok(bytes) => {
                let plano = match self.abrir_bytes_fabrica(AAD_ALERTAS_FLUJOS, &bytes) {
                    Ok(p) => Zeroizing::new(p),
                    Err(e) if e == "DAEMON_LOCKED" => return Err(e),
                    Err(e) => {
                        let msg = format!("Configuración de alertas de fábrica ilegible o corrupta: {e}");
                        mutex(&self.fabrica_recursos.estado).alertas_corrupto = Some(msg.clone());
                        return Err(msg);
                    }
                };
                match serde_json::from_slice::<ArchivoAlertasPersistido>(&plano) {
                    Ok(d) => d,
                    Err(e) => {
                        let msg = format!("Configuración de alertas de fábrica inválida: {e}");
                        mutex(&self.fabrica_recursos.estado).alertas_corrupto = Some(msg.clone());
                        return Err(msg);
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => ArchivoAlertasPersistido::default(),
            Err(e) => return Err(format!("No se pudo leer alertas de fábrica: {e}")),
        };
        let mut est = mutex(&self.fabrica_recursos.estado);
        if !est.cargado_alertas {
            for (k, v) in doc.por_flujo {
                est.alertas.entry(k).or_insert(v);
            }
            est.huellas_emitidas.extend(doc.huellas_emitidas);
            est.cargado_alertas = true;
        }
        Ok(())
    }

    fn confirmar_alertas(&self, doc: ArchivoAlertasPersistido) -> Result<(), String> {
        let plano = Zeroizing::new(serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
        let bytes = self.sellar_bytes_fabrica(AAD_ALERTAS_FLUJOS, &plano)?;
        sistema::escribir_privado_0600(&self.ruta_alertas_fabrica(), &bytes)?;
        let mut est = mutex(&self.fabrica_recursos.estado);
        est.alertas = doc.por_flujo;
        est.huellas_emitidas = doc.huellas_emitidas;
        Ok(())
    }

    pub(super) fn actualizar_pertenencia_flujo_hilo(&self, hilo_id: &str, meta: &MetaHilo) -> u64 {
        let tupla = (
            meta.flujo_id.clone(),
            meta.rol.clone().unwrap_or_default(),
            meta.chat_id.clone().unwrap_or_default(),
        );
        let mut est = mutex(&self.fabrica_recursos.estado);
        match est.versiones_pertenencia.get_mut(hilo_id) {
            Some((previa, ver)) => {
                if *previa != tupla {
                    *previa = tupla;
                    *ver += 1;
                }
                *ver
            }
            None => {
                est.versiones_pertenencia.insert(hilo_id.to_owned(), (tupla, 1));
                1
            }
        }
    }

    pub fn registrar_apertura_observacion_tokens(&self, ts_ms: u64) {
        if self.asegurar_carga_turnos_fabrica().is_err() {
            return;
        }
        let cambio = {
            let mut est = mutex(&self.fabrica_recursos.estado);
            est.observacion_viva_en_proceso = true;
            let antes = est.horizonte_tokens;
            if est.horizonte_tokens.inicio_observacion_ms.is_none() {
                est.horizonte_tokens.inicio_observacion_ms = Some(ts_ms);
            }
            est.horizonte_tokens.hasta_observado_ms = Some(
                est.horizonte_tokens
                    .hasta_observado_ms
                    .map_or(ts_ms, |h| h.max(ts_ms)),
            );
            est.horizonte_tokens != antes
        };
        if cambio {
            let _ = self.persistir_turnos_fabrica();
        }
    }

    pub fn registrar_turno_flujo(&self, entrada: RegistroTurnoFlujo) {
        self.registrar_turno_flujo_con_limite(entrada, MAX_TURNOS_REGISTRADOS);
    }

    pub fn registrar_turno_flujo_con_limite(&self, mut entrada: RegistroTurnoFlujo, max_turnos: usize) {
        if entrada.flujo_id.trim().is_empty() {
            return;
        }
        entrada.turno_clave = normalizar_turno_clave(&entrada.turno_clave);
        let cargado_ok = self.asegurar_carga_turnos_fabrica().is_ok();
        {
            let mut est = mutex(&self.fabrica_recursos.estado);
            if est.turnos_corrupto.is_some() {
                return;
            }
            est.observacion_viva_en_proceso = true;
            if let Some(ts) = entrada.ts_cierre_efectivo_ms {
                match est.horizonte_tokens.inicio_observacion_ms {
                    None => est.horizonte_tokens.inicio_observacion_ms = Some(ts),
                    Some(ini) if est.horizonte_tokens.evicciones == 0 && ts < ini => {
                        est.horizonte_tokens.inicio_observacion_ms = Some(ts);
                    }
                    _ => {}
                }
                let fin_turno = ts.saturating_add(1);
                est.horizonte_tokens.hasta_observado_ms = Some(
                    est.horizonte_tokens
                        .hasta_observado_ms
                        .map_or(fin_turno, |h| h.max(fin_turno)),
                );
            } else if est.horizonte_tokens.inicio_observacion_ms.is_none() {
                let ahora = ahora_ms();
                est.horizonte_tokens.inicio_observacion_ms = Some(ahora);
                est.horizonte_tokens.hasta_observado_ms = Some(ahora);
            }
            est.cambios_alertas.insert(entrada.flujo_id.clone());
            let est_ref = &mut *est;
            let turnos = Arc::make_mut(&mut est_ref.turnos);
            turnos.push(entrada);
            aplicar_retencion_turnos(turnos, max_turnos, &mut est_ref.horizonte_tokens);
        }
        if cargado_ok {
            let _ = self.persistir_turnos_fabrica();
        }
    }

    pub(super) fn capturar_cierre_turno_flujo(
        &self,
        hilo: &str,
        gen: u64,
        evento_id: &str,
        turno_id: Option<&str>,
        chat_id: Option<&str>,
        proveedor: &str,
        ev: &Value,
        ts_cierre_ms: u64,
    ) {
        let info_dag = self.info_hilo_dag(hilo);

        let (flujo_id, corrida_id, nodo_id, rol, intento, ver_pert) = if let Some((
            fid,
            cid,
            nid,
            rol_dag,
            intento_dag,
        )) = info_dag
        {
            (fid, cid, Some(nid), Some(rol_dag), intento_dag, 1)
        } else if let Some(meta) = self.meta_hilo(hilo).filter(|m| !m.flujo_id.trim().is_empty()) {
            let ver = self.actualizar_pertenencia_flujo_hilo(hilo, &meta);
            (
                meta.flujo_id.clone(),
                None,
                None,
                meta.rol.clone(),
                1,
                ver,
            )
        } else {
            return;
        };

        let clave_base = turno_id
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{hilo}:{gen}:{evento_id}"));
        let revision = ev
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(1);

        let reg = RegistroTurnoFlujo {
            turno_clave: normalizar_turno_clave(&clave_base),
            flujo_id,
            titulares_adicionales: BTreeSet::new(),
            corrida_id,
            nodo_id,
            rol,
            chat_opaco: chat_id.map(|c| opaco_identificador("chat", c)),
            version_pertenencia: ver_pert,
            intento,
            ts_cierre_efectivo_ms: Some(ts_cierre_ms),
            revision,
            entrada: ValorToken::desde_json_opcional(ev.get("tokens_entrada")),
            salida: ValorToken::desde_json_opcional(ev.get("tokens_salida")),
            cache_lectura: ValorToken::desde_json_opcional(ev.get("cache_read_tokens")),
            cache_escritura: ValorToken::desde_json_opcional(ev.get("cache_write_tokens")),
            fuente: format!("motor_{}", if proveedor.is_empty() { "daemon" } else { proveedor }),
        };
        self.registrar_turno_flujo(reg);
    }

    pub fn capturar_corte_rss_vivo(&self) -> CorteRss {
        let hilos_map = mutex(&self.hilos).clone();
        let dag_map: HashMap<String, String> = self.mapa_hilos_dag();
        let dueños = mutex(&self.propietarios_hilo).clone();
        let procesos_reg = mutex(&self.procesos)
            .iter()
            .map(|(k, p)| (k.clone(), p.pgid))
            .collect::<Vec<_>>();
        let codex_alojados_vivos: HashMap<String, u64> = self
            .codex_alojado
            .hilos()
            .into_iter()
            .filter_map(|v| Some((v["hiloId"].as_str()?.to_owned(), v["gen"].as_u64()?)))
            .collect();

        let (pids_sesiones, codex_sesiones_vivas, hilos_terminados): (
            Vec<(String, u32)>,
            Vec<(String, Option<u64>, Option<u32>)>,
            HashSet<String>,
        ) = {
            let g = mutex(&self.estado);
            let mut pids = Vec::new();
            let mut cx_vivas = Vec::new();
            let mut terminados = HashSet::new();
            for (h, c) in &g.sesiones {
                if c.meta.estado == "terminado" {
                    terminados.insert(h.clone());
                    continue;
                }
                if c.alojada && c.meta.proveedor == "codex" {
                    cx_vivas.push((h.clone(), c.gen, c.meta.pid_hijo));
                    if codex_alojados_vivos
                        .get(h)
                        .is_some_and(|&g_cx| c.gen == Some(g_cx))
                    {
                        if let Some(p) = c.meta.pid_hijo.filter(|&p| p > 0) {
                            pids.push((h.clone(), p));
                        }
                    }
                    continue;
                }
                if let Some(p) = c.meta.pid_hijo.filter(|&p| p > 0) {
                    pids.push((h.clone(), p));
                }
            }
            (pids, cx_vivas, terminados)
        };

        let titular_de_hilo = |hilo_id: &str| -> TitularProceso {
            if let Some(fid) = dag_map.get(hilo_id).filter(|s| !s.is_empty()) {
                return TitularProceso::Flujo(fid.clone());
            }
            if let Some(m) = hilos_map.get(hilo_id) {
                if !m.flujo_id.trim().is_empty() {
                    return TitularProceso::Flujo(m.flujo_id.clone());
                }
            }
            TitularProceso::Externo(opaco_identificador("hilo", hilo_id))
        };

        let mut objetivos_map: BTreeMap<u32, BTreeSet<TitularProceso>> = BTreeMap::new();
        for (hilo_id, pid) in pids_sesiones {
            objetivos_map
                .entry(pid)
                .or_default()
                .insert(titular_de_hilo(&hilo_id));
        }

        let mi_pid = std::process::id();
        for (hilo_id, prop) in &dueños {
            if prop.pid > 0
                && prop.pid != mi_pid
                && !hilos_terminados.contains(hilo_id)
                && prop.vive()
            {
                objetivos_map
                    .entry(prop.pid)
                    .or_default()
                    .insert(titular_de_hilo(hilo_id));
            }
        }

        for (id_proc, pgid) in procesos_reg {
            if pgid == 0 || ffi::inicio_proceso(pgid).is_none() {
                continue;
            }
            if id_proc == "codex:compartido" {
                let mut titulares_vivos = BTreeSet::new();
                for (hid, gen_sesion, pid_hijo) in &codex_sesiones_vivas {
                    if let Some(&gen_cx) = codex_alojados_vivos.get(hid) {
                        if *gen_sesion == Some(gen_cx) || *pid_hijo == Some(pgid) {
                            titulares_vivos.insert(titular_de_hilo(hid));
                        }
                    }
                }
                let set = objetivos_map.entry(pgid).or_default();
                if !titulares_vivos.is_empty() {
                    set.extend(titulares_vivos);
                } else if set.is_empty() {
                    set.insert(TitularProceso::Externo("codex_compartido".into()));
                }
            }
        }

        let ahora = ahora_ms();
        let anterior = mutex(&self.fabrica_recursos.estado).cortes_rss.back().cloned();
        if let Some(corte) = anterior {
            if corte.completo && corte.solo_raices
                && ahora.checked_sub(corte.ts_ms).is_some_and(|edad| edad < 1_000)
                && corte.muestras.len() == objetivos_map.len()
                && corte.muestras.iter().all(|m| {
                    objetivos_map.get(&m.pid) == Some(&m.titulares)
                        && ffi::inicio_proceso(m.pid) == Some(m.inicio)
                })
            {
                return corte;
            }
        }
        let corte = muestrear_corte_rss_real(objetivos_map.into_iter().collect(), ahora);
        let mut est = mutex(&self.fabrica_recursos.estado);
        if est.cortes_rss.len() >= MAX_CORTES_RSS {
            est.cortes_rss.pop_front();
        }
        est.cortes_rss.push_back(corte.clone());
        corte
    }

    fn resolver_meta_flujo(&self, referencia: &str) -> Result<MetaFlujoResuelto, String> {
        let defs = self.definiciones_dag_activas();
        let hilos: Vec<MetaHilo> = mutex(&self.hilos).values().cloned().collect();
        resolver_flujo_en_soporte(&self.base, referencia, &defs, &hilos)
    }

    fn bytes_estimados_dag_en_vuelo(&self, flujo_id: &str) -> u64 {
        self.bytes_estimados_dag(flujo_id)
    }

    pub(super) fn revisar_alertas_fabrica(self: &Arc<Self>, periodica: bool) {
        if self.esta_bloqueado() || self.asegurar_carga_alertas_fabrica().is_err() { return; }
        let (flujos, ram) = {
            let mut est = mutex(&self.fabrica_recursos.estado);
            let cambios = std::mem::take(&mut est.cambios_alertas);
            let mut ram = false;
            let mut flujos = Vec::new();
            for (id, cfg) in &est.alertas {
                if !cfg.habilitadas || !(periodica || cambios.contains(id)) { continue; }
                ram |= cfg.mide_ram();
                flujos.push(id.clone());
            }
            (flujos, ram)
        };
        if ram { self.capturar_corte_rss_vivo(); }
        for id in flujos {
            if self.esta_bloqueado() { break; }
            let _ = self.evaluar_recursos(&json!({"flujoId":id, "sinMuestreoVivo":true}), None, true);
        }
    }

    pub fn consultar_recursos_flujo(
        self: &Arc<Self>,
        datos: &Value,
        actor_hilo: Option<&str>,
    ) -> Result<Value, String> {
        self.evaluar_recursos(datos, actor_hilo, false)
    }

    fn evaluar_recursos(
        self: &Arc<Self>, datos: &Value, actor_hilo: Option<&str>, automatica: bool,
    ) -> Result<Value, String> {
        if self.esta_bloqueado() || self.detener.load(std::sync::atomic::Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let ref_flujo = datos["flujo_id"]
            .as_str()
            .or_else(|| datos["flujoId"].as_str())
            .or_else(|| datos["id"].as_str())
            .ok_or("Falta flujo_id.")?;
        let flujo = self.resolver_meta_flujo(ref_flujo)?;
        if let Some(h) = actor_hilo {
            let meta_actor = self.meta_hilo(h).ok_or("Falta el chat identificado.")?;
            validar_visibilidad_flujo(&flujo, &meta_actor, false)?;
        }

        let desde_ms = datos
            .get("desde_ms")
            .or_else(|| datos.get("desdeMs"))
            .filter(|v| !v.is_null())
            .map(|v| v.as_u64().ok_or("desde_ms debe ser un entero >= 0"))
            .transpose()?;
        let hasta_ms = datos
            .get("hasta_ms")
            .or_else(|| datos.get("hastaMs"))
            .or_else(|| datos.get("hasta_exclusivo_ms"))
            .or_else(|| datos.get("hastaExclusivoMs"))
            .filter(|v| !v.is_null())
            .map(|v| v.as_u64().ok_or("hasta_ms debe ser un entero >= 0"))
            .transpose()?;
        if let (Some(d), Some(h)) = (desde_ms, hasta_ms) {
            if h < d {
                return Err("hasta_ms no puede ser menor que desde_ms.".into());
            }
        }
        let incluir_tel = datos
            .get("incluir_conciliacion_tel")
            .or_else(|| datos.get("incluirConciliacionTel"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        self.asegurar_carga_alertas_fabrica()?;
        let cfg_alertas = mutex(&self.fabrica_recursos.estado)
            .alertas.get(&flujo.id).cloned().unwrap_or_default();
        let medir_ram = !automatica || (cfg_alertas.habilitadas && cfg_alertas.mide_ram());
        let medir_disco = !automatica || (cfg_alertas.habilitadas && cfg_alertas.disco_logico_bytes.is_some());
        let medir_tokens = !automatica || (cfg_alertas.habilitadas && cfg_alertas.mide_tokens());
        if medir_tokens {
            self.asegurar_carga_turnos_fabrica()?;
        }
        let sin_muestreo_vivo = datos["sinMuestreoVivo"].as_bool() == Some(true);
        if medir_ram && !sin_muestreo_vivo {
            self.capturar_corte_rss_vivo();
        }

        let (cortes, turnos, mut horizonte_tokens, obs_viva) = {
            let est = mutex(&self.fabrica_recursos.estado);
            (
                if medir_ram { est.cortes_rss.iter().cloned().collect::<Vec<_>>() } else { Vec::new() },
                medir_tokens.then(|| Arc::clone(&est.turnos)),
                est.horizonte_tokens,
                est.observacion_viva_en_proceso,
            )
        };
        if horizonte_tokens.inicio_observacion_ms.is_some() {
            if let Some(ahora_fijo) = datos["ahoraObservacionMs"].as_u64() {
                horizonte_tokens.hasta_observado_ms = Some(
                    horizonte_tokens
                        .hasta_observado_ms
                        .map_or(ahora_fijo, |h| h.max(ahora_fijo)),
                );
            } else if !sin_muestreo_vivo && obs_viva {
                let ahora = ahora_ms();
                horizonte_tokens.hasta_observado_ms = Some(
                    horizonte_tokens
                        .hasta_observado_ms
                        .map_or(ahora, |h| h.max(ahora)),
                );
            }
        }

        let memoria = calcular_memoria_flujo(&flujo.id, &cortes);
        let mut tokens = calcular_tokens_flujo_con_horizonte(
            &flujo.id,
            turnos.as_deref().map_or(&[][..], Vec::as_slice),
            desde_ms,
            hasta_ms,
            horizonte_tokens,
        );
        if incluir_tel {
            tokens.conciliacion_tel = Some(conciliar_con_telemetria_ro(
                &self.base.join("telemetria.db"),
                &flujo.id,
                turnos.as_deref().map_or(&[][..], Vec::as_slice),
                desde_ms,
                hasta_ms,
            ));
        }

        drop(turnos);

        let disco = medir_disco.then(|| {
            let candidatos = candidatos_disco_de_flujo(&self.base, &flujo);
            let estimados_dag = self.bytes_estimados_dag_en_vuelo(&flujo.id);
            calcular_disco_flujo(&candidatos, estimados_dag, 0, 0, ahora_ms())
        });
        let (alertas, cambio_huellas) = {
            let _io = mutex(&self.fabrica_recursos.io);
            let est = mutex(&self.fabrica_recursos.estado);
            let mut huellas = est.huellas_emitidas.clone();
            let ev = evaluar_alertas_flujo(
                &flujo.id,
                &cfg_alertas,
                &memoria,
                disco.as_ref().unwrap_or(&ResumenDiscoFlujo::default()),
                &tokens,
                &mut huellas,
            );

            let cambio = (automatica || (desde_ms.is_none() && hasta_ms.is_none()))
                && est.alertas.get(&flujo.id).cloned().unwrap_or_default() == cfg_alertas
                && est.huellas_emitidas != huellas;
            if cambio {
                let doc = ArchivoAlertasPersistido { version: 1, por_flujo: est.alertas.clone(), huellas_emitidas: huellas };
                drop(est);
                self.confirmar_alertas(doc)?;
            }
            (ev, cambio)
        };
        if cambio_huellas && alertas.emitida_nueva {
            let aviso = json!({
                "flujoId": flujo.id,
                "nombre": flujo.nombre,
                "estadoGlobal": alertas.estado_global,
                "soloInformativas": true,
                "activa": alertas.activa,
                "emitidaNueva": alertas.emitida_nueva,
                "suprimidaPorRepeticion": alertas.suprimida_por_repeticion,
                "metricasEnAlerta": alertas.metricas.iter().filter(|m| m.emitida_nueva).collect::<Vec<_>>(),
                "tsMs": ahora_ms(),
            });

            self.bus.emisor().emitir_valor("fabrica_alerta_flujo", aviso);
        }

        Ok(json!({
            "ok": true,
            "flujoId": flujo.id,
            "flujoMeta": {
                "id": flujo.id,
                "slug": flujo.slug,
                "nombre": flujo.nombre,
                "reutilizable": flujo.reutilizable,
            },
            "consultadoMs": ahora_ms(),
            "memoria": memoria,
            "disco": disco,
            "tokens": tokens,
            "alertas": alertas,
        }))
    }

    pub fn gestionar_alertas_flujo(
        self: &Arc<Self>,
        datos: &Value,
        actor_hilo: Option<&str>,
    ) -> Result<Value, String> {
        if self.esta_bloqueado() || self.detener.load(std::sync::atomic::Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let ref_flujo = datos["flujo_id"]
            .as_str()
            .or_else(|| datos["flujoId"].as_str())
            .or_else(|| datos["id"].as_str())
            .ok_or("Falta flujo_id.")?;
        let es_cfg = es_peticion_configurar_alertas(datos);
        let flujo = self.resolver_meta_flujo(ref_flujo)?;
        if let Some(h) = actor_hilo {
            let meta_actor = self.meta_hilo(h).ok_or("Falta el chat identificado.")?;
            validar_visibilidad_flujo(&flujo, &meta_actor, es_cfg)?;
        }

        self.asegurar_carga_alertas_fabrica()?;
        if es_cfg {
            let nueva = {
                let _io = mutex(&self.fabrica_recursos.io);
                let est = mutex(&self.fabrica_recursos.estado);
                let mut doc = ArchivoAlertasPersistido {
                    version: 1,
                    por_flujo: est.alertas.clone(),
                    huellas_emitidas: est.huellas_emitidas.clone(),
                };
                drop(est);
                let actual = doc.por_flujo.get(&flujo.id).cloned().unwrap_or_default();
                let actualizada = aplicar_parche_alertas(&actual, datos)?;
                if actualizada != actual || !actualizada.habilitadas || datos["limpiar"] == true {
                    limpiar_huellas_de_flujo(&mut doc.huellas_emitidas, &flujo.id);
                }
                doc.por_flujo.insert(flujo.id.clone(), actualizada.clone());
                self.confirmar_alertas(doc)?;
                actualizada
            };
            let evaluacion = self.evaluar_recursos(
                &json!({
                    "flujo_id": flujo.id,
                    "desde_ms": datos.get("desde_ms").or_else(|| datos.get("desdeMs")),
                    "hasta_ms": datos.get("hasta_ms").or_else(|| datos.get("hastaMs")),
                    "sinMuestreoVivo": datos.get("sinMuestreoVivo"),
                }),
                actor_hilo, true,
            )?;
            return Ok(json!({
                "ok": true,
                "flujoId": flujo.id,
                "accion": "configurar",
                "soloInformativas": true,
                "configuracion": nueva,
                "evaluacion": evaluacion["alertas"],
            }));
        }

        let evaluacion = self.consultar_recursos_flujo(
            &json!({
                "flujo_id": flujo.id,
                "desde_ms": datos.get("desde_ms").or_else(|| datos.get("desdeMs")),
                "hasta_ms": datos.get("hasta_ms").or_else(|| datos.get("hastaMs")),
                "sinMuestreoVivo": datos.get("sinMuestreoVivo"),
            }),
            actor_hilo,
        )?;
        Ok(json!({
            "ok": true,
            "flujoId": flujo.id,
            "accion": "leer",
            "soloInformativas": true,
            "configuracion": evaluacion["alertas"]["configuracion"],
            "evaluacion": evaluacion["alertas"],
        }))
    }
}

pub fn resolver_local_sin_daemon(
    base: &Path,
    es_alertas: bool,
    datos: &Value,
    actor: Option<&MetaHilo>,
    defs_dag: &[super::super::dag_tokio::DefinicionFlujo],
    hilos_activos: &[MetaHilo],
    auth: Option<&super::super::auth::MotorAuth>,
) -> Result<Value, String> {
    if let Some(a) = auth {
        a.requerir_desbloqueo()?;
    }
    let ref_flujo = datos["flujo_id"]
        .as_str()
        .or_else(|| datos["flujoId"].as_str())
        .or_else(|| datos["id"].as_str())
        .ok_or("Falta flujo_id.")?;
    let es_cfg = es_alertas && es_peticion_configurar_alertas(datos);
    let flujo = resolver_flujo_en_soporte(base, ref_flujo, defs_dag, hilos_activos)?;
    if let Some(m) = actor {
        validar_visibilidad_flujo(&flujo, m, es_cfg)?;
    }

    let ruta_alertas = base.join(ARCHIVO_ALERTAS);
    let mut doc_alertas = match fs::read(&ruta_alertas) {
        Ok(crudo) => {
            let plano = match auth {
                Some(a) if es_sobre_scratch(&crudo) => a
                    .abrir_scratch(AAD_ALERTAS_FLUJOS, &crudo)
                    .map_err(|e| format!("Configuración de alertas de fábrica ilegible o corrupta: {e}"))?,
                None if es_sobre_scratch(&crudo) => {
                    super::super::auth::abrir_scratch_si_cifrado(AAD_ALERTAS_FLUJOS, &crudo)
                        .map_err(|e| format!("Configuración de alertas de fábrica ilegible o corrupta: {e}"))?
                }
                _ => crudo,
            };
            serde_json::from_slice::<ArchivoAlertasPersistido>(&plano)
                .map_err(|e| format!("Configuración de alertas de fábrica inválida: {e}"))?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => ArchivoAlertasPersistido::default(),
        Err(e) => return Err(format!("No se pudo leer alertas de fábrica: {e}")),
    };

    if es_cfg {
        let actual = doc_alertas.por_flujo.get(&flujo.id).cloned().unwrap_or_default();
        let nueva = aplicar_parche_alertas(&actual, datos)?;
        if nueva != actual || !nueva.habilitadas || datos["limpiar"].as_bool() == Some(true) {
            limpiar_huellas_de_flujo(&mut doc_alertas.huellas_emitidas, &flujo.id);
        }
        doc_alertas.por_flujo.insert(flujo.id.clone(), nueva);
    }

    let cfg = doc_alertas.por_flujo.get(&flujo.id).cloned().unwrap_or_default();
    let memoria = calcular_memoria_flujo(&flujo.id, &[]);
    let disco = calcular_disco_flujo(&candidatos_disco_de_flujo(base, &flujo), 0, 0, 0, ahora_ms());
    let ruta_turnos = base.join("run").join(ARCHIVO_TURNOS_ENC);
    let (arch, _) = leer_turnos_fabrica(&ruta_turnos, |aad, crudo| {
        if !es_sobre_scratch(&crudo) { return Ok(crudo); }
        match auth {
            Some(a) => a.abrir_scratch(aad, &crudo),
            None => super::super::auth::abrir_scratch_si_cifrado(aad, &crudo),
        }.map_err(|e| format!("Registro de recursos de fábrica ilegible o corrupto: {e}"))
    })?;
    let horizonte_tokens = arch.horizonte_normalizado();
    let turnos = arch.turnos;
    let desde_ms = datos
        .get("desde_ms")
        .or_else(|| datos.get("desdeMs"))
        .filter(|v| !v.is_null())
        .map(|v| v.as_u64().ok_or("desde_ms debe ser un entero >= 0"))
        .transpose()?;
    let hasta_ms = datos
        .get("hasta_ms")
        .or_else(|| datos.get("hastaMs"))
        .or_else(|| datos.get("hasta_exclusivo_ms"))
        .or_else(|| datos.get("hastaExclusivoMs"))
        .filter(|v| !v.is_null())
        .map(|v| v.as_u64().ok_or("hasta_ms debe ser un entero >= 0"))
        .transpose()?;
    if let (Some(d), Some(h)) = (desde_ms, hasta_ms) {
        if h < d {
            return Err("hasta_ms no puede ser menor que desde_ms.".into());
        }
    }
    let tokens = calcular_tokens_flujo_con_horizonte(
        &flujo.id,
        &turnos,
        desde_ms,
        hasta_ms,
        horizonte_tokens,
    );
    let huellas_antes = doc_alertas.huellas_emitidas.clone();
    let alertas = evaluar_alertas_flujo(
        &flujo.id,
        &cfg,
        &memoria,
        &disco,
        &tokens,
        &mut doc_alertas.huellas_emitidas,
    );
    if !es_cfg && (desde_ms.is_some() || hasta_ms.is_some()) {
        doc_alertas.huellas_emitidas.clone_from(&huellas_antes);
    }
    let cambio_huellas = doc_alertas.huellas_emitidas != huellas_antes;
    if es_cfg || cambio_huellas {
        let plano = serde_json::to_vec(&doc_alertas).map_err(|e| e.to_string())?;
        let sellado = match auth {
            Some(a) => a.cifrar_scratch(AAD_ALERTAS_FLUJOS, &plano)?,
            None => super::super::auth::cifrar_scratch_si_protegido(AAD_ALERTAS_FLUJOS, &plano)?,
        };
        sistema::escribir_privado_0600(&ruta_alertas, &sellado)?;
    }

    if es_alertas {
        Ok(json!({
            "ok": true,
            "flujoId": flujo.id,
            "accion": if es_cfg { "configurar" } else { "leer" },
            "soloInformativas": true,
            "configuracion": cfg,
            "evaluacion": alertas,
        }))
    } else {
        Ok(json!({
            "ok": true,
            "flujoId": flujo.id,
            "flujoMeta": { "id": flujo.id, "slug": flujo.slug, "nombre": flujo.nombre, "reutilizable": flujo.reutilizable },
            "consultadoMs": ahora_ms(),
            "memoria": memoria,
            "disco": disco,
            "tokens": tokens,
            "alertas": alertas,
        }))
    }
}
