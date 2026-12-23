//! Traspaso atómico y reversible de un flujo a un orquestador limpio.

#![forbid(unsafe_code)]

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use zeroize::Zeroizing;

use super::super::auth::{abrir_sobre_scratch, es_sobre_scratch, sellar_scratch, MotorAuth};
use super::super::cobertura_mcp::mismo_proyecto;
use super::super::dag_tokio::{
    leer_corridas_en, validar_id_flujo, DefinicionFlujo, ModoSeguridad, NodoDag,
};
use super::super::flujos_v2::{self, BaseGitFc3};
use super::super::sistema;
use super::diario::{AmbitoRetencion, Escritura, Tarea};
use super::{ahora_ms, carpeta_run_privada, modo_efectivo, mutex, nivel_modo, MetaHilo, NucleoDaemon};

pub(crate) const AAD_TRASPASOS_FLUJO: &str = "fabrica:traspaso:v1";
const ARCHIVO_TRASPASOS_ENC: &str = "fabrica_traspasos.enc";
const MAX_HISTORIAL_TRASPASOS: usize = 256;
const MAX_OPERACIONES_VISTAS: usize = 1_024;
static SEQ_TMP_TRASPASO: AtomicU64 = AtomicU64::new(1);

const TIPOS_NODOS_DETERMINISTAS: &[&str] = &[
    "webhook",
    "if",
    "switch",
    "codigo_python",
    "codigo_rust",
    "respuesta_http",
    "verificar_proyecto",
];

fn es_tipo_determinista(tipo: &str) -> bool {
    TIPOS_NODOS_DETERMINISTAS
        .iter()
        .any(|t| t.eq_ignore_ascii_case(tipo.trim()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TitularEncargo {
    pub flujo_id: String,
    pub nodo_id: String,
    pub rol: String,
    pub nombre: String,
    pub chat_id: Option<String>,
    pub conv_id: String,
    pub hilo_id: Option<String>,
    pub instancia: Option<String>,
    pub generacion: Option<u64>,
    pub proveedor: String,
    pub modelo: String,
    pub modo_efectivo: String,
    pub modo_techo: String,
    pub cwd: String,
    pub desde_revision: u64,
    pub traspaso_id: Option<String>,
    pub actualizado_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CorteDiarioRecibo {
    pub disponible: bool,
    pub instancia: Option<String>,
    pub hasta_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReciboTraspaso {
    pub traspaso_id: String,
    pub operacion_id: String,

    pub tipo: String,
    pub revision_anterior: u64,
    pub revision_nueva: u64,
    pub origen: TitularEncargo,
    pub destino: TitularEncargo,
    pub objetivo: String,
    pub base_git: BaseGitFc3,
    pub corte_diario: CorteDiarioRecibo,
    pub token_corte: String,
    pub paquete: Value,
    pub creado_ms: u64,
    pub revertido_por: Option<String>,
    pub revierte_a: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OperacionTraspasoVista {
    pub operacion_id: String,
    pub accion: String,
    pub huella_intencion: String,
    pub resultado: Value,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EstadoTraspasoFlujo {
    pub flujo_id: String,
    pub revision_traspaso: u64,
    pub titular_actual: Option<TitularEncargo>,
    #[serde(default)]
    pub historial: Vec<ReciboTraspaso>,
    #[serde(default)]
    pub operaciones_vistas: BTreeMap<String, OperacionTraspasoVista>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentoTraspasosFlujos {
    #[serde(default = "version_doc_traspasos")]
    version: u32,
    #[serde(default)]
    flujos: BTreeMap<String, EstadoTraspasoFlujo>,
}

fn version_doc_traspasos() -> u32 {
    1
}

impl Default for DocumentoTraspasosFlujos {
    fn default() -> Self {
        Self {
            version: 1,
            flujos: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
struct CacheTraspasoMemoria {
    sin_documento: bool,
    cargado: bool,
    corrupto: Option<String>,
    doc: DocumentoTraspasosFlujos,
}

#[derive(Default)]
pub(crate) struct ColectorTraspasoFlujo {
    pub(super) io: Mutex<()>,
    estado: Mutex<CacheTraspasoMemoria>,
    #[cfg(test)]
    fallo_post_commit: std::sync::atomic::AtomicBool,
}

impl ColectorTraspasoFlujo {
}

fn ruta_traspasos_enc(base: &Path) -> PathBuf {
    base.join("run").join(ARCHIVO_TRASPASOS_ENC)
}

fn escribir_atomico_0600_fsync(ruta: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = ruta
        .parent()
        .ok_or_else(|| "Ruta de traspasos sin directorio padre.".to_owned())?;
    let nombre = ruta
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Nombre de archivo de traspasos inválido.".to_owned())?;
    let seq = SEQ_TMP_TRASPASO.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{nombre}.tmp.{}.{seq}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("No se pudo crear temporal de traspasos: {e}"))?;
    #[cfg(unix)]
    let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
    let res = f
        .write_all(bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, ruta));
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("No se pudo confirmar persistencia de traspasos: {e}"));
    }
    #[cfg(unix)]
    let _ = fs::set_permissions(ruta, fs::Permissions::from_mode(0o600));
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("No se pudo sincronizar directorio run de traspasos: {e}"))
}

fn descifrar_documento_traspasos_con_dek(
    bytes: &[u8],
    dek: Option<&[u8; 32]>,
) -> Result<DocumentoTraspasosFlujos, String> {
    if !es_sobre_scratch(bytes) {
        return Err(
            "INTEGRIDAD_TRASPASO_CORRUPTA: fabrica_traspasos.enc carece de sobre AEAD válido."
                .into(),
        );
    }
    let Some(dek) = dek else {
        return Err("DAEMON_LOCKED".into());
    };
    let plano = Zeroizing::new(
        abrir_sobre_scratch(dek, AAD_TRASPASOS_FLUJO, bytes).map_err(|e| {
            format!("INTEGRIDAD_TRASPASO_CORRUPTA: fallo autenticando fabrica_traspasos.enc: {e}")
        })?,
    );
    serde_json::from_slice::<DocumentoTraspasosFlujos>(&plano).map_err(|e| {
        format!("INTEGRIDAD_TRASPASO_CORRUPTA: JSON inválido en fabrica_traspasos.enc: {e}")
    })
}

fn leer_documento_traspasos_disco(
    base: &Path,
    dek: Option<&[u8; 32]>,
    protegido_sin_dek: bool,
) -> Result<Option<DocumentoTraspasosFlujos>, String> {
    if protegido_sin_dek && dek.is_none() {
        return Err("DAEMON_LOCKED".into());
    }
    let ruta = ruta_traspasos_enc(base);
    match fs::read(&ruta) {
        Ok(bytes) => descifrar_documento_traspasos_con_dek(&bytes, dek).map(Some),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("No se pudo leer fabrica_traspasos.enc: {e}")),
    }
}

fn sellar_documento_traspasos(
    doc: &DocumentoTraspasosFlujos,
    dek: Option<&[u8; 32]>,
) -> Result<Vec<u8>, String> {
    let Some(dek) = dek else {
        return Err("DAEMON_LOCKED".into());
    };
    let plano = Zeroizing::new(
        serde_json::to_vec(doc).map_err(|e| format!("Error serializando traspasos: {e}"))?,
    );
    sellar_scratch(dek, AAD_TRASPASOS_FLUJO, &plano)
}

pub(crate) fn es_peticion_mutadora_traspaso(datos: &Value) -> bool {
    let accion = datos
        .get("accion")
        .and_then(Value::as_str)
        .unwrap_or("previsualizar")
        .trim();
    !matches!(accion, "" | "previsualizar" | "estado")
}

fn normalizar_uuid_operacion(raw: Option<&str>) -> Result<String, String> {
    let s = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Falta operacion_id (se requiere un UUID válido).".to_owned())?
        .to_ascii_lowercase();
    let formato_ok = s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        });
    if !formato_ok || s == "00000000-0000-0000-0000-000000000000" {
        return Err(
            "operacion_id inválido: se requiere un UUID canónico no nulo (xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)."
                .into(),
        );
    }
    Ok(s)
}

fn sha256_prefijo(bytes: &[u8], hex_chars: usize) -> String {
    let full = hex::encode(Sha256::digest(bytes));
    full[..hex_chars.min(full.len())].to_owned()
}

fn raices_permitidas_flujo(cwd_flujo: &str, raiz_git: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut agregar = |p: &Path| {
        if let Ok(canon) = fs::canonicalize(p) {
            if !out.contains(&canon) {
                out.push(canon.clone());
            }
            if let Some(padre) = canon.parent() {
                if let Ok(ev) = fs::canonicalize(padre.join("evidencia")) {
                    if !out.contains(&ev) {
                        out.push(ev);
                    }
                }
            }
        }
    };
    if !cwd_flujo.trim().is_empty() {
        agregar(Path::new(cwd_flujo.trim()));
    }
    if let Some(rg) = raiz_git.filter(|s| !s.trim().is_empty()) {
        agregar(Path::new(rg.trim()));
    }
    out
}

fn resolver_archivo_confinado(
    cwd_base: &str,
    raices_permitidas: &[PathBuf],
    referencia: &str,
) -> Result<PathBuf, String> {
    let limpia = referencia.trim();
    if limpia.is_empty() || limpia.contains('\0') {
        return Err("Referencia de archivo vacía o inválida.".into());
    }
    if raices_permitidas.is_empty() {
        return Err("El flujo carece de carpeta canónica verificable para confinar archivos.".into());
    }
    let candidata = if Path::new(limpia).is_absolute() {
        PathBuf::from(limpia)
    } else {
        Path::new(cwd_base).join(limpia)
    };

    let meta_link = match fs::symlink_metadata(&candidata) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if candidata
                .components()
                .filter(|c| matches!(c, Component::ParentDir))
                .count()
                > 1
            {
                return Err(format!(
                    "[Seguridad] Ruta fuera del perímetro permitido del flujo: {limpia}"
                ));
            }
            if let Some(padre) = candidata.parent() {
                if let Ok(padre_canon) = fs::canonicalize(padre) {
                    if !raices_permitidas.iter().any(|r| padre_canon.starts_with(r)) {
                        return Err(format!(
                            "[Seguridad] Ruta fuera del perímetro permitido del flujo: {limpia}"
                        ));
                    }
                }
            }
            return Err(format!("Archivo no encontrado: {limpia}"));
        }
        Err(e) => return Err(format!("No se pudo inspeccionar {limpia}: {e}")),
    };
    let canon = fs::canonicalize(&candidata)
        .map_err(|e| format!("No se pudo resolver ruta canónica de {limpia}: {e}"))?;
    if !raices_permitidas.iter().any(|r| canon.starts_with(r)) {
        return Err(format!(
            "[Seguridad] Ruta o enlace simbólico fuera del perímetro permitido del flujo: {limpia}"
        ));
    }
    if !canon.is_file() {
        let tipo = if meta_link.file_type().is_dir() {
            "es un directorio, no un archivo"
        } else {
            "no es un archivo regular"
        };
        return Err(format!("Referencia inválida ({tipo}): {limpia}"));
    }
    Ok(canon)
}

fn decodificar_campo_hex_tsv(s: &str) -> Result<String, String> {
    if s.is_empty() || s.len() % 2 != 0 {
        return Err("Campo hexadecimal TSV de longitud inválida.".into());
    }
    let bytes = hex::decode(s).map_err(|_| "Dígito hexadecimal inválido en registro TSV.".to_owned())?;
    let txt = String::from_utf8(bytes).map_err(|_| "UTF-8 inválido en campo hexadecimal TSV.".to_owned())?;
    if txt.trim().is_empty() || txt.contains(['\n', '\r']) {
        return Err("Campo TSV decodificado vacío o con salto de línea.".into());
    }
    Ok(txt)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EstadoItemDevolucion {
    pub item: String,
    pub ciclo_activo: u32,
    pub devoluciones_en_ciclo: u8,
    pub compuerta_abierta: bool,
    pub ultimo_sha: Option<String>,
    pub ultimo_rol: Option<String>,
    pub ultima_ronda: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResumenDevolucionesFc3 {
    pub presente: bool,
    pub fuente: Option<String>,
    pub valido: bool,
    pub error_validacion: Option<String>,
    pub total_eventos: usize,
    pub total_devoluciones: usize,
    pub total_decisiones: usize,
    pub compuerta_tercer_regreso_abierta: bool,
    pub items_con_compuerta_abierta: Vec<String>,
    pub items: Vec<EstadoItemDevolucion>,
}

pub(crate) fn evaluar_devoluciones_tsv(raw: &str, etiqueta_fuente: Option<String>) -> ResumenDevolucionesFc3 {
    struct EstadoCiclo {
        ciclo: u32,
        devoluciones: u8,
        escalado: bool,
        ultimo_sha: Option<String>,
        ultimo_rol: Option<String>,
        ultima_ronda: Option<String>,
    }

    let mut por_item: BTreeMap<String, EstadoCiclo> = BTreeMap::new();
    let mut rondas_vistas: BTreeSet<(String, u32, String)> = BTreeSet::new();
    let mut total_eventos = 0usize;
    let mut total_devoluciones = 0usize;
    let mut total_decisiones = 0usize;

    for (idx, linea_cruda) in raw.lines().enumerate() {
        let linea = linea_cruda.trim_end_matches('\r');
        if linea.trim().is_empty() {
            continue;
        }
        total_eventos += 1;
        let num_linea = idx + 1;
        let cols: Vec<&str> = linea.split('\t').collect();
        let invalidar = |motivo: String| ResumenDevolucionesFc3 {
            presente: true,
            fuente: etiqueta_fuente.clone(),
            valido: false,
            error_validacion: Some(format!("Línea {num_linea}: {motivo}")),
            total_eventos,
            total_devoluciones,
            total_decisiones,
            compuerta_tercer_regreso_abierta: false,
            items_con_compuerta_abierta: Vec::new(),
            items: Vec::new(),
        };

        match cols.as_slice() {
            ["R", item_h, ciclo_s, ronda_h, rol_h, sha_h, hallazgo_h, evidencia_h, ts_s] => {
                let Ok(item) = decodificar_campo_hex_tsv(item_h) else {
                    return invalidar("item hexadecimal inválido.".into());
                };
                let Ok(ciclo) = ciclo_s.parse::<u32>() else {
                    return invalidar("ciclo inválido en evento R.".into());
                };
                if ciclo == 0 {
                    return invalidar("el ciclo debe ser >= 1.".into());
                }
                let (Ok(ronda), Ok(rol), Ok(sha), Ok(_hallazgo), Ok(_evidencia)) = (
                    decodificar_campo_hex_tsv(ronda_h),
                    decodificar_campo_hex_tsv(rol_h),
                    decodificar_campo_hex_tsv(sha_h),
                    decodificar_campo_hex_tsv(hallazgo_h),
                    decodificar_campo_hex_tsv(evidencia_h),
                ) else {
                    return invalidar("campos hexadecimales inválidos en evento R.".into());
                };
                if ts_s.parse::<u64>().is_err() {
                    return invalidar("marca temporal inválida en evento R.".into());
                }
                if !(7..=40).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return invalidar(format!("SHA de commit inválido en evento R: «{sha}»."));
                }
                let st = por_item.entry(item.clone()).or_insert(EstadoCiclo {
                    ciclo: 1,
                    devoluciones: 0,
                    escalado: false,
                    ultimo_sha: None,
                    ultimo_rol: None,
                    ultima_ronda: None,
                });
                if st.escalado {
                    return invalidar(format!(
                        "el ítem «{item}» ya alcanzó 3 devoluciones en el ciclo {} sin decisión D.",
                        st.ciclo
                    ));
                }
                if ciclo != st.ciclo {
                    return invalidar(format!(
                        "ciclo fuera de secuencia para «{item}» (esperado {}, recibido {ciclo}).",
                        st.ciclo
                    ));
                }
                if !rondas_vistas.insert((item.clone(), ciclo, ronda.clone())) {
                    return invalidar(format!(
                        "ronda duplicada «{ronda}» para «{item}» en el ciclo {ciclo}."
                    ));
                }
                st.devoluciones += 1;
                if st.devoluciones > 3 {
                    return invalidar(format!("más de 3 devoluciones en el ciclo {ciclo}."));
                }
                if st.devoluciones == 3 {
                    st.escalado = true;
                }
                st.ultimo_sha = Some(sha);
                st.ultimo_rol = Some(rol);
                st.ultima_ronda = Some(ronda);
                total_devoluciones += 1;
            }
            ["D", item_h, ciclo_s, estrategia_h, equipo_h, decision_h, evidencia_h, ts_s] => {
                let Ok(item) = decodificar_campo_hex_tsv(item_h) else {
                    return invalidar("item hexadecimal inválido en evento D.".into());
                };
                let Ok(ciclo) = ciclo_s.parse::<u32>() else {
                    return invalidar("ciclo inválido en evento D.".into());
                };
                if decodificar_campo_hex_tsv(estrategia_h).is_err()
                    || decodificar_campo_hex_tsv(equipo_h).is_err()
                    || decodificar_campo_hex_tsv(decision_h).is_err()
                    || decodificar_campo_hex_tsv(evidencia_h).is_err()
                    || ts_s.parse::<u64>().is_err()
                {
                    return invalidar("campos inválidos en evento D.".into());
                }
                let Some(st) = por_item.get_mut(&item) else {
                    return invalidar(format!(
                        "decisión D sin tercer regreso previo para «{item}»."
                    ));
                };
                if !st.escalado || st.devoluciones != 3 || ciclo != st.ciclo {
                    return invalidar(format!(
                        "decisión D inválida para «{item}» (requiere 3 devoluciones activas en ciclo {}).",
                        st.ciclo
                    ));
                }
                st.escalado = false;
                st.devoluciones = 0;
                st.ciclo = match st.ciclo.checked_add(1) {
                    Some(c) => c,
                    None => return invalidar("desbordamiento de ciclo.".into()),
                };
                total_decisiones += 1;
            }
            _ => {
                return invalidar(
                    "formato TSV desconocido (se espera fila R de 9 columnas o D de 8 columnas)."
                        .into(),
                );
            }
        }
    }

    let mut items = Vec::with_capacity(por_item.len());
    let mut abiertos = Vec::new();
    for (item, st) in por_item {
        if st.escalado {
            abiertos.push(item.clone());
        }
        items.push(EstadoItemDevolucion {
            item,
            ciclo_activo: st.ciclo,
            devoluciones_en_ciclo: st.devoluciones,
            compuerta_abierta: st.escalado,
            ultimo_sha: st.ultimo_sha,
            ultimo_rol: st.ultimo_rol,
            ultima_ronda: st.ultima_ronda,
        });
    }

    ResumenDevolucionesFc3 {
        presente: true,
        fuente: etiqueta_fuente,
        valido: true,
        error_validacion: None,
        total_eventos,
        total_devoluciones,
        total_decisiones,
        compuerta_tercer_regreso_abierta: !abiertos.is_empty(),
        items_con_compuerta_abierta: abiertos,
        items,
    }
}

fn verificar_commit_git_existe(raiz_repo: &Path, sha: &str) -> bool {
    if !(7..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let mut git = Command::new("/usr/bin/git");
    super::super::git_studio::endurecer_comando_git_en(&mut git, true, raiz_repo);
    git.current_dir(raiz_repo)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")]);
    git.status().is_ok_and(|st| st.success())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EvidenciaTraspasoFc3 {
    pub etiqueta: String,
    pub referencia: String,
    pub procedencia: String,
    pub verificada: bool,
    pub huella: Option<String>,
    pub detalle: String,
}

fn evaluar_evidencias_peticion(
    datos: &Value,
    cwd_flujo: &str,
    base_git: &BaseGitFc3,
    raices_permitidas: &[PathBuf],
) -> Vec<EvidenciaTraspasoFc3> {
    let Some(arr) = datos.get("evidencias").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let (etiqueta, referencia, procedencia) = if let Some(s) = item.as_str() {
            let r = s.trim();
            let proc = if r.starts_with("git:") || r.starts_with("commit:") {
                "git"
            } else {
                "archivo"
            };
            (format!("evidencia-{}", idx + 1), r.to_owned(), proc.to_owned())
        } else if item.is_object() {
            let r = item["referencia"]
                .as_str()
                .or_else(|| item["ruta"].as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let et = item["etiqueta"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| format!("evidencia-{}", idx + 1));
            let proc = item["procedencia"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| {
                    if r.starts_with("git:") || r.starts_with("commit:") {
                        "git".into()
                    } else {
                        "archivo".into()
                    }
                });
            (et, r, proc)
        } else {
            (
                format!("evidencia-{}", idx + 1),
                String::new(),
                "desconocida".into(),
            )
        };

        if referencia.is_empty() {
            out.push(EvidenciaTraspasoFc3 {
                etiqueta,
                referencia,
                procedencia,
                verificada: false,
                huella: None,
                detalle: "Referencia de evidencia vacía.".into(),
            });
            continue;
        }

        let sha_git = referencia
            .strip_prefix("git:")
            .or_else(|| referencia.strip_prefix("commit:"))
            .or_else(|| (procedencia == "git").then_some(referencia.as_str()));

        if let Some(sha_limpio) = sha_git.map(str::trim) {
            let ok = base_git
                .head_sha
                .as_deref()
                .is_some_and(|h| h.starts_with(sha_limpio) && sha_limpio.len() >= 7)
                || base_git
                    .raiz_repo
                    .as_deref()
                    .is_some_and(|r| verificar_commit_git_existe(Path::new(r), sha_limpio));
            out.push(EvidenciaTraspasoFc3 {
                etiqueta,
                referencia: referencia.clone(),
                procedencia: "git".into(),
                verificada: ok,
                huella: ok.then(|| sha_limpio.to_owned()),
                detalle: if ok {
                    "Commit Git verificado en el repositorio del flujo.".into()
                } else {
                    "No se pudo verificar el commit Git en el repositorio del flujo.".into()
                },
            });
            continue;
        }

        match resolver_archivo_confinado(cwd_flujo, raices_permitidas, &referencia) {
            Ok(canon) => match fs::read(&canon) {
                Ok(bytes) => {
                    let h = sha256_prefijo(&bytes, 16);
                    let nombre = canon
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("archivo");
                    out.push(EvidenciaTraspasoFc3 {
                        etiqueta,
                        referencia,
                        procedencia,
                        verificada: true,
                        huella: Some(format!("sha256:{h}")),
                        detalle: format!("Archivo verificado ({nombre}, {} bytes).", bytes.len()),
                    });
                }
                Err(e) => out.push(EvidenciaTraspasoFc3 {
                    etiqueta,
                    referencia,
                    procedencia,
                    verificada: false,
                    huella: None,
                    detalle: format!("No se pudo leer la evidencia: {e}"),
                }),
            },
            Err(e) => out.push(EvidenciaTraspasoFc3 {
                etiqueta,
                referencia,
                procedencia,
                verificada: false,
                huella: None,
                detalle: e,
            }),
        }
    }
    out
}

#[derive(Debug, Clone)]
struct VinculoNodoVivo {
    nodo_id: String,
    rol: String,
    nombre: String,
    tipo: String,
    es_determinista: bool,
    chat_id: Option<String>,
    conv_id: String,
    hilo_id: Option<String>,
    instancia: Option<String>,
    generacion: Option<u64>,
    proveedor: String,
    modelo: String,
    modo_efectivo: String,
    modo_techo: String,
    cwd: String,
    requiere_worktree: bool,
    copia_aislada_valida: bool,
    error_copia_aislada: Option<String>,
    turno_activo_memoria: bool,
    consulta_activa_memoria: bool,
    es_sala: bool,
    es_rama: bool,
    webhook_restringido: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct LecturaDiarioFlujo {
    disponible: bool,
    ilegible: bool,
    instancia: Option<String>,
    hasta_seq: u64,
    compactado_hasta_seq: u64,
    epoca: u64,
    pendientes: Vec<Value>,
    reservados_sin_acuse: Vec<Value>,
    inciertos: Vec<Value>,
    aplicados_con_recibo: Vec<Value>,
    retirados_acreditados: Vec<Value>,
    pausas: Value,
    contradicciones_legadas: Vec<Value>,
    explicacion_ausencia: Vec<Value>,
    tareas_identificadores: Vec<Value>,
    ordenes_incompletas_flujo: Vec<Value>,

    #[serde(skip)]
    actividad_por_clave: HashMap<String, ResumenActividadDestino>,
}

#[derive(Debug, Clone, Default)]
struct ResumenActividadDestino {
    pendientes: usize,
    en_curso: usize,
    inciertos: usize,
    turnos_totales: usize,
    pausa_tecnica: bool,
    relevo_en_pausa: bool,
    pausa_legada: bool,
    contradiccion_legada: bool,
    max_seq_observado: u64,
    max_ts_observado: u64,
}

fn clave_vinculo(nodo_id: &str) -> String {
    nodo_id.to_owned()
}

fn emparejar_tarea_a_vinculo<'a>(
    t: &Tarea,
    carga: &Value,
    resumen: &Value,
    flujo_id: &str,
    vinculos: &'a [VinculoNodoVivo],
) -> Option<&'a VinculoNodoVivo> {
    let chat_carga = carga["chatId"]
        .as_str()
        .or_else(|| carga["alojamiento"]["chatId"].as_str())
        .or_else(|| resumen["chatId"].as_str())
        .filter(|s| !s.is_empty());
    if let Some(cid) = chat_carga {
        if let Some(v) = vinculos.iter().find(|v| v.chat_id.as_deref() == Some(cid)) {
            return Some(v);
        }
    }
    if !t.conv_id.is_empty() {
        if let Some(v) = vinculos
            .iter()
            .find(|v| !v.conv_id.is_empty() && v.conv_id == t.conv_id)
        {
            return Some(v);
        }
    }
    if !t.hilo_id.is_empty() {
        if let Some(v) = vinculos
            .iter()
            .find(|v| v.hilo_id.as_deref() == Some(t.hilo_id.as_str()))
        {
            let conv_compatible =
                t.conv_id.is_empty() || v.conv_id.is_empty() || v.conv_id == t.conv_id;
            let chat_compatible =
                chat_carga.is_none() || v.chat_id.is_none() || v.chat_id.as_deref() == chat_carga;
            if conv_compatible && chat_compatible {
                return Some(v);
            }
        }
    }
    if tarea_declara_flujo(carga, flujo_id) {
        let rol_carga = carga["rol"]
            .as_str()
            .or_else(|| carga["destino"]["rol"].as_str())
            .filter(|r| !r.is_empty())?;
        let mut candidatos = vinculos.iter().filter(|v| v.rol == rol_carga);
        let unico = candidatos.next()?;
        return candidatos.next().is_none().then_some(unico);
    }
    None
}

fn tarea_declara_flujo(carga: &Value, flujo_id: &str) -> bool {
    carga["flujoId"].as_str().or_else(|| carga["destino"]["flujoId"].as_str()) == Some(flujo_id)
}

fn extraer_lectura_en_transaccion(
    w: &Escritura<'_>,
    flujo_id: &str,
    vinculos: &[VinculoNodoVivo],
    instancia_daemon: Option<&str>,
) -> Result<LecturaDiarioFlujo, String> {
    let c = w.t;
    let instancia_db: Option<String> = c
        .query_row("SELECT valor FROM meta WHERE clave='instancia'", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| e.to_string())?;
    let leer_num = |clave: &str| -> Result<u64, String> {
        let s: Option<String> = c
            .query_row("SELECT valor FROM meta WHERE clave=?", [clave], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(s.and_then(|v| v.parse::<u64>().ok()).unwrap_or(0))
    };
    let hasta_seq = leer_num("seq")?;
    let compactado = leer_num("compactado")?;
    let epoca = leer_num("epoca")?;

    let mut conv_conteo: HashMap<&str, usize> = HashMap::new();
    for v in vinculos {
        if !v.conv_id.is_empty() {
            *conv_conteo.entry(v.conv_id.as_str()).or_insert(0) += 1;
        }
    }

    let mut st_tareas = c
        .prepare(
            "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
             FROM tareas ORDER BY seq ASC",
        )
        .map_err(|e| e.to_string())?;
    let filas_tareas = st_tareas
        .query_map([], |r| {
            let entero = |i: usize| -> rusqlite::Result<u64> {
                let v = r.get::<_, i64>(i)?;
                u64::try_from(v).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(i, v))
            };
            Ok(Tarea {
                seq: entero(0)?,
                tarea: r.get(1)?,
                rev: entero(2)?,
                hilo_id: r.get(3)?,
                clase: r.get(4)?,
                estado: r.get(5)?,
                motivo: r.get(6)?,
                ts: entero(7)?,
                cancelando: r.get(8)?,
                conv_id: r.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;

    let mut out = LecturaDiarioFlujo {
        disponible: true,
        ilegible: false,
        instancia: instancia_db.or_else(|| instancia_daemon.map(str::to_owned)),
        hasta_seq,
        compactado_hasta_seq: compactado,
        epoca,
        ..Default::default()
    };

    let mut filas_por_nodo: HashMap<String, usize> = HashMap::new();
    let mut retiradas_por_nodo: HashMap<String, usize> = HashMap::new();
    let mut tareas_del_flujo: HashSet<String> = HashSet::new();

    for t in &filas_tareas {
        let carga = w.carga(t)?;
        let resumen = w.resumen_tarea(t)?;
        let vinculo = emparejar_tarea_a_vinculo(t, &carga, &resumen, flujo_id, vinculos);
        if vinculo.is_none() && !tarea_declara_flujo(&carga, flujo_id) {
            continue;
        }
        tareas_del_flujo.insert(t.tarea.clone());

        let nodo_id = vinculo.map(|v| v.nodo_id.as_str());
        let rol = vinculo.map(|v| v.rol.as_str());
        let chat_id = vinculo.and_then(|v| v.chat_id.as_deref());
        let conv_id = vinculo.map_or("", |v| v.conv_id.as_str());
        let mut sin_nodo = ResumenActividadDestino::default();
        let act = if let Some(id) = nodo_id {
            let k = clave_vinculo(id);
            *filas_por_nodo.entry(k.clone()).or_default() += 1;
            out.actividad_por_clave.entry(k).or_default()
        } else {
            &mut sin_nodo
        };
        act.max_seq_observado = act.max_seq_observado.max(t.seq);
        act.max_ts_observado = act.max_ts_observado.max(t.ts);
        if t.clase == "turno" {
            act.turnos_totales += 1;
        }

        let item_id = carga["itemId"]
            .as_str()
            .or_else(|| carga["consultaId"].as_str())
            .unwrap_or(&t.tarea)
            .to_owned();
        let acuse_envio = if carga["acuseEnvio"].is_object() {
            Some(carga["acuseEnvio"].clone())
        } else {
            w.ultimo_acuse_envio(&t.tarea).ok().flatten()
        };

        out.tareas_identificadores.push(json!({
            "tareaId": t.tarea,
            "itemId": item_id,
            "rev": t.rev,
            "seq": t.seq,
            "clase": t.clase,
            "estado": t.estado,
            "motivo": t.motivo,
            "nodoId": nodo_id,
            "rol": rol,
            "chatId": chat_id,
            "convId": if t.conv_id.is_empty() { conv_id } else { &t.conv_id },
            "hiloId": t.hilo_id,
            "ts": t.ts,
        }));

        if w.es_operacion_legada(&t.tarea)? {
            let chat_en_carga = carga["chatId"]
                .as_str()
                .or_else(|| carga["alojamiento"]["chatId"].as_str())
                .filter(|s| !s.is_empty());
            let chat_en_resumen = resumen["chatId"].as_str().filter(|s| !s.is_empty());
            let ret_fila: Option<(i64, i64, i64, Option<String>)> = c
                .query_row(
                    "SELECT liberada, ambigua, acuse_incierto, chat_id
                     FROM retenciones_legadas WHERE tarea=?",
                    [&t.tarea],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;

            let ambito = AmbitoRetencion {
                hilo: vinculo.and_then(|v| v.hilo_id.clone()).unwrap_or_else(|| t.hilo_id.clone()),
                conv: if conv_id.is_empty() {
                    t.conv_id.clone()
                } else {
                    conv_id.to_owned()
                },
                chat: chat_id.map(str::to_owned),
                conv_unica: conv_conteo.get(conv_id).copied().unwrap_or(1) <= 1,
            };
            let op_legada = w.operacion_legada(&t.tarea, &ambito)?;
            let retenida_viva = w.tiene_retencion_legada(&t.tarea)?;

            let migrada = chat_en_carga.is_none() && chat_en_resumen.is_some()
                && ret_fila.as_ref().is_some_and(|(lib, _, _, id)| *lib == 1 && id.as_deref() == chat_en_resumen)
                && c.query_row("SELECT EXISTS(SELECT 1 FROM revisiones_liberacion WHERE tarea=? AND rev<=?)",
                    rusqlite::params![t.tarea, i64::try_from(t.rev).map_err(|e| e.to_string())?], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())?;
            let proyeccion_divergente = !migrada && (chat_en_carga != chat_en_resumen
                || ret_fila
                    .as_ref()
                    .and_then(|(_, _, _, cid)| cid.as_deref())
                    .is_some_and(|cid| Some(cid) != chat_en_carga));
            let ambigua_o_incierta = ret_fila
                .as_ref()
                .is_some_and(|(lib, amb, inc, _)| *lib == 0 || *amb != 0 || *inc != 0);
            let dueno_ajeno = op_legada.is_some_and(|(propia, retenida)| !propia || retenida);

            if retenida_viva || proyeccion_divergente || ambigua_o_incierta || dueno_ajeno {
                act.contradiccion_legada = true;
                out.contradicciones_legadas.push(json!({
                    "tareaId": t.tarea,
                    "rev": t.rev,
                    "seq": t.seq,
                    "clase": t.clase,
                    "estado": t.estado,
                    "nodoId": nodo_id,
                    "rol": rol,
                    "chatEnCarga": chat_en_carga,
                    "chatProyectado": chat_en_resumen,
                    "retenidaViva": retenida_viva,
                    "proyeccionSinCambioRev": proyeccion_divergente,
                    "ambiguaOIncierta": ambigua_o_incierta,
                }));
            }
        }

        match t.estado.as_str() {
            "pendiente" => {
                act.pendientes += 1;
                out.pendientes.push(json!({
                    "seq": t.seq,
                    "tareaId": t.tarea,
                    "itemId": item_id,
                    "rev": t.rev,
                    "clase": t.clase,
                    "nodoId": nodo_id,
                    "rol": rol,
                    "chatId": chat_id,
                    "convId": t.conv_id,
                    "hiloId": t.hilo_id,
                    "ts": t.ts,
                }));
            }
            "en_curso" | "reintentable" => {
                if t.motivo == "incierto" {
                    act.inciertos += 1;
                    out.inciertos.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "estado": t.estado,
                        "motivo": "en_curso_incierto",
                        "nodoId": nodo_id,
                        "rol": rol,
                        "chatId": chat_id,
                        "convId": t.conv_id,
                        "hiloId": t.hilo_id,
                        "acuseEnvio": acuse_envio,
                        "ts": t.ts,
                    }));
                } else {
                    act.en_curso += 1;
                    out.reservados_sin_acuse.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "estado": t.estado,
                        "motivo": t.motivo,
                        "transicionCola": "1->0_reservado_sin_acuse",
                        "nodoId": nodo_id,
                        "rol": rol,
                        "chatId": chat_id,
                        "convId": t.conv_id,
                        "hiloId": t.hilo_id,
                        "acuseEnvio": acuse_envio,
                        "ts": t.ts,
                    }));
                }
            }
            "fallida" if matches!(t.motivo.as_str(), "incierto" | "reinicio") => {
                act.inciertos += 1;
                out.inciertos.push(json!({
                    "seq": t.seq,
                    "tareaId": t.tarea,
                    "itemId": item_id,
                    "rev": t.rev,
                    "clase": t.clase,
                    "estado": t.estado,
                    "motivo": t.motivo,
                    "transicionCola": "1->0_sin_acuse_tras_interrupcion",
                    "nodoId": nodo_id,
                    "rol": rol,
                    "chatId": chat_id,
                    "convId": t.conv_id,
                    "hiloId": t.hilo_id,
                    "acuseEnvio": acuse_envio,
                    "ts": t.ts,
                }));
            }
            "terminada" => {
                let fase_acuse = acuse_envio
                    .as_ref()
                    .and_then(|a| a["fase"].as_str().or_else(|| a["estado"].as_str()));
                let recibo_verificado = match t.clase.as_str() {
                    "mensaje" => fase_acuse == Some("ejecutada"),
                    "turno" => {
                        t.motivo == "ok"
                            && (carga.is_null()
                                || carga["ok"] != false
                                || fase_acuse == Some("ejecutada"))
                    }
                    "consulta" => {
                        t.motivo == "ok"
                            && (carga["respuesta"].is_string()
                                || carga["estado"] == "terminada"
                                || carga.is_null())
                    }
                    "modelo" => w.recibo_modelo_mcp(t).ok().flatten().is_some() || t.motivo == "ok",
                    _ => t.motivo == "ok",
                };
                if recibo_verificado {
                    out.aplicados_con_recibo.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "motivo": t.motivo,
                        "nodoId": nodo_id,
                        "rol": rol,
                        "chatId": chat_id,
                        "convId": t.conv_id,
                        "hiloId": t.hilo_id,
                        "recibo": {
                            "verificado": true,
                            "acuseEnvio": acuse_envio,
                            "turnoId": carga.get("turnoId").cloned().unwrap_or(Value::Null),
                        },
                        "ts": t.ts,
                    }));
                } else {
                    act.inciertos += 1;
                    out.inciertos.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "estado": t.estado,
                        "motivo": "terminada_sin_recibo_ejecutada",
                        "nodoId": nodo_id,
                        "rol": rol,
                        "chatId": chat_id,
                        "convId": t.conv_id,
                        "hiloId": t.hilo_id,
                        "acuseEnvio": acuse_envio,
                        "ts": t.ts,
                    }));
                }
            }
            "cancelada" => {
                let acreditada = carga["retiradaDeCola"] == true
                    || matches!(
                        t.motivo.as_str(),
                        "cancelada" | "usuario" | "retirada" | "hermetico" | "recuperacion_resuelta"
                    );
                if acreditada {
                    if let Some(id) = nodo_id {
                        *retiradas_por_nodo.entry(clave_vinculo(id)).or_default() += 1;
                    }
                    out.retirados_acreditados.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "motivo": t.motivo,
                        "retiradaDeCola": carga["retiradaDeCola"] == true,
                        "nodoId": nodo_id,
                        "rol": rol,
                        "chatId": chat_id,
                        "convId": t.conv_id,
                        "hiloId": t.hilo_id,
                        "ts": t.ts,
                    }));
                } else {
                    act.inciertos += 1;
                    out.inciertos.push(json!({
                        "seq": t.seq,
                        "tareaId": t.tarea,
                        "itemId": item_id,
                        "rev": t.rev,
                        "clase": t.clase,
                        "estado": t.estado,
                        "motivo": "cancelacion_sin_marca_acreditada",
                        "nodoId": nodo_id,
                        "rol": rol,
                        "ts": t.ts,
                    }));
                }
            }
            _ => {}
        }
    }

    let hilos_flujo: HashSet<&str> = vinculos
        .iter()
        .filter_map(|v| v.hilo_id.as_deref())
        .collect();
    for ord in w.ordenes_incompletas().unwrap_or_default() {
        if tareas_del_flujo.contains(&ord.tarea) || hilos_flujo.contains(ord.hilo.as_str()) {
            out.ordenes_incompletas_flujo.push(json!({
                "ordenId": ord.id,
                "tareaId": ord.tarea,
                "hiloId": ord.hilo,
                "tipo": ord.tipo,
                "fase": ord.fase,
                "emitida": ord.emitida,
            }));
        }
    }

    let mut detener_explicito = Vec::new();
    let mut pausa_tecnica = Vec::new();
    let mut relevo_en_pausa = Vec::new();
    let mut pausa_legada = Vec::new();

    for v in vinculos {
        let k = clave_vinculo(&v.nodo_id);
        let act = out.actividad_por_clave.entry(k.clone()).or_default();
        let ambito = AmbitoRetencion {
            hilo: v.hilo_id.clone().unwrap_or_default(),
            conv: v.conv_id.clone(),
            chat: v.chat_id.clone(),
            conv_unica: conv_conteo.get(v.conv_id.as_str()).copied().unwrap_or(1) <= 1,
        };
        let clave_amb = ambito.clave();

        if let Some(chat) = v.chat_id.as_deref().filter(|s| !s.is_empty()) {
            let det: bool = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pausas_detener WHERE chat=?)",
                    [chat],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if det {
                detener_explicito.push(json!({
                    "nodoId": v.nodo_id,
                    "rol": v.rol,
                    "chatId": chat,
                }));
            }
        }

        let tec_ambito: bool = (!v.conv_id.is_empty()
            && c.query_row(
                "SELECT EXISTS(SELECT 1 FROM pausas WHERE hilo=?)",
                [&clave_amb],
                |r| r.get(0),
            )
            .unwrap_or(false))
            || v.hilo_id.as_deref().is_some_and(|h| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pausas WHERE hilo=?)",
                    [h],
                    |r| r.get(0),
                )
                .unwrap_or(false)
            });
        if tec_ambito {
            act.pausa_tecnica = true;
            pausa_tecnica.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "ambito": clave_amb,
            }));
        }

        let rel_id: Option<String> = w.relevo(&ambito).ok().flatten().or_else(|| {
            (!v.conv_id.is_empty())
                .then(|| {
                    c.query_row(
                        "SELECT id FROM relevos_chat WHERE ambito=?",
                        [&clave_amb],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                })
                .flatten()
        });
        if let Some(id_rel) = rel_id {
            act.relevo_en_pausa = true;
            relevo_en_pausa.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "relevoId": id_rel,
                "ambito": clave_amb,
            }));
        }

        if !v.conv_id.is_empty() && w.pausa_legada(&ambito).unwrap_or(false) {
            act.pausa_legada = true;
            act.contradiccion_legada = true;
            pausa_legada.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "ambito": clave_amb,
            }));
        }

        for (t_inc, carga_inc) in w.entregas_inciertas(&ambito).unwrap_or_default() {
            let ya = out
                .inciertos
                .iter()
                .any(|x| x["tareaId"].as_str() == Some(t_inc.tarea.as_str()));
            if !ya {
                act.inciertos += 1;
                out.inciertos.push(json!({
                    "seq": t_inc.seq,
                    "tareaId": t_inc.tarea,
                    "itemId": carga_inc["itemId"].as_str().unwrap_or(&t_inc.tarea),
                    "rev": t_inc.rev,
                    "clase": t_inc.clase,
                    "estado": t_inc.estado,
                    "motivo": "entrega_incierta_ambito",
                    "nodoId": v.nodo_id,
                    "rol": v.rol,
                    "chatId": v.chat_id,
                    "convId": t_inc.conv_id,
                    "hiloId": t_inc.hilo_id,
                    "ts": t_inc.ts,
                }));
            }
        }

        let total_filas = filas_por_nodo.get(&k).copied().unwrap_or(0);
        if total_filas == 0 {
            let motivo = if v.chat_id.is_none() && v.conv_id.is_empty() && v.hilo_id.is_none() {
                "sin_actividad_verificada"
            } else if compactado > 0 {
                "compactado_o_epoca_anterior"
            } else {
                "sin_actividad_verificada"
            };
            out.explicacion_ausencia.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "chatId": v.chat_id,
                "convId": v.conv_id,
                "motivo": motivo,
            }));
        } else if act.pendientes == 0
            && act.en_curso == 0
            && act.inciertos == 0
            && retiradas_por_nodo.get(&k).copied().unwrap_or(0) > 0
        {
            out.explicacion_ausencia.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "chatId": v.chat_id,
                "convId": v.conv_id,
                "motivo": "retirada_acreditada",
            }));
        }
    }

    out.pausas = json!({
        "detenerExplicito": detener_explicito,
        "pausaTecnica": pausa_tecnica,
        "relevoChatEnPausa": relevo_en_pausa,
        "pausaLegada": pausa_legada,
    });

    Ok(out)
}

fn resolver_flujo_por_ref<'a>(
    defs: &'a [DefinicionFlujo],
    referencia: &str,
) -> Option<&'a DefinicionFlujo> {
    let r = referencia.trim().trim_start_matches('@');
    if r.is_empty() {
        return None;
    }
    defs.iter()
        .find(|d| d.id == r)
        .or_else(|| {
            defs.iter().find(|d| {
                d.slug
                    .as_deref()
                    .is_some_and(|s| s.trim().trim_start_matches('@').eq_ignore_ascii_case(r))
            })
        })
        .or_else(|| defs.iter().find(|d| d.nombre.eq_ignore_ascii_case(r)))
}

fn es_rama_meta(m: &MetaHilo) -> bool {
    m.principal().is_some() || m.rama_indice.is_some() || m.modo_rama.is_some()
}

fn construir_vinculos_flujo(
    def: &DefinicionFlujo,
    hilos_vivos: &[MetaHilo],
    sesiones_trabajando: &HashMap<String, (Option<u64>, Option<String>, bool)>,
    consultas_activas: &HashSet<String>,
    instancia_daemon: Option<&str>,
) -> Vec<VinculoNodoVivo> {
    let mut usados_hilos = HashSet::new();
    let mut out = Vec::new();
    let modo_por_defecto = "default";

    for n in &def.nodos {
        let rol = n.clave().to_owned();
        let det = !n.es_agentico() || es_tipo_determinista(&n.tipo);
        let meta = hilos_vivos.iter().find(|m| {
            !es_rama_meta(m)
                && m.flujo_id == def.id
                && m.rol
                    .as_deref()
                    .is_some_and(|r| r == rol || r == n.id)
        });
        if let Some(m) = meta {
            usados_hilos.insert(m.hilo_id.clone());
        }
        let hilo_id = meta.map(|m| m.hilo_id.clone());
        let info_ses = hilo_id
            .as_deref()
            .and_then(|h| sesiones_trabajando.get(h));
        let chat_id = meta
            .and_then(|m| m.chat_id.clone())
            .or_else(|| info_ses.and_then(|(_, cid, _)| cid.clone()))
            .or_else(|| {
                n.inicio
                    .chat
                    .as_ref()
                    .and_then(|c| c["id"].as_str().or_else(|| c.as_str()))
                    .or_else(|| n.cfg["chat"]["id"].as_str())
                    .or_else(|| n.cfg["chatId"].as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
            });
        let conv_id = meta
            .map(|m| m.conv_id.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                n.cfg["convId"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let proveedor = meta
            .map(|m| m.proveedor.as_str())
            .filter(|s| !s.is_empty())
            .or(n.proveedor.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("claude")
            .to_owned();
        let cfg_rol = n.configuracion().unwrap_or_else(|_| n.inicio.clone());
        let modelo = cfg_rol
            .modelo
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default();
        let (modo_ef, modo_tc) = if let Some(m) = meta {
            let ef = modo_efectivo(m);
            let tc = if m.modo_techo.is_empty() {
                ef.clone()
            } else {
                m.modo_techo.clone()
            };
            (ef, tc)
        } else {
            let pedido = cfg_rol
                .modo
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(modo_por_defecto);
            let cfg_m = match pedido {
                "bypassPermissions" if cfg_rol.techo_bypass == Some(false) => "default",
                "plan" | "default" | "acceptEdits" | "auto" | "dontAsk" | "bypassPermissions" => {
                    pedido
                }
                _ => modo_por_defecto,
            };
            (cfg_m.to_owned(), cfg_m.to_owned())
        };

        let requiere_worktree = cfg_rol.worktree == Some(true);
        let (cwd, copia_aislada_valida, error_copia_aislada) = if requiere_worktree {
            let mut probe = cfg_rol.clone();
            if let Some(m_cwd) = meta.map(|m| m.cwd.trim()).filter(|s| !s.is_empty()) {
                probe.copia = Some(m_cwd.to_owned());
            }
            let copia_declarada = probe
                .copia
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            match copia_declarada {
                None => (
                    String::new(),
                    false,
                    Some(
                        "El rol requiere una copia aislada (_wtCwd ausente; no puede degradarse a la carpeta base)."
                            .into(),
                    ),
                ),
                Some(ruta_copia) => match probe.resolver(&def.cwd, ModoSeguridad::default()) {
                    Ok(inicio_resuelto) => (inicio_resuelto.cwd, true, None),
                    Err(motivo_copia) => (ruta_copia, false, Some(motivo_copia)),
                },
            }
        } else {
            let cwd_resuelto = meta
                .map(|m| m.cwd.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| cfg_rol.copia.as_deref().filter(|s| !s.is_empty()))
                .or_else(|| cfg_rol.cwd.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or(def.cwd.as_str())
                .to_owned();
            (cwd_resuelto, true, None)
        };

        out.push(VinculoNodoVivo {
            nodo_id: n.id.clone(),
            rol: rol.clone(),
            nombre: if n.nombre.trim().is_empty() {
                rol
            } else {
                n.nombre.clone()
            },
            tipo: n.tipo.clone(),
            es_determinista: det,
            chat_id,
            conv_id,
            hilo_id: hilo_id.clone(),
            instancia: hilo_id
                .as_ref()
                .and_then(|_| instancia_daemon.map(str::to_owned)),
            generacion: info_ses.and_then(|(g, _, _)| *g),
            proveedor,
            modelo,
            modo_efectivo: modo_ef,
            modo_techo: modo_tc,
            cwd,
            requiere_worktree,
            copia_aislada_valida,
            error_copia_aislada,
            turno_activo_memoria: info_ses.is_some_and(|(_, _, activo)| *activo),
            consulta_activa_memoria: hilo_id
                .as_deref()
                .is_some_and(|h| consultas_activas.contains(h)),
            es_sala: meta.is_some_and(|m| m.es_sala),
            es_rama: meta.is_some_and(es_rama_meta),
            webhook_restringido: meta
                .is_some_and(|m| m.webhook_restringido || m.forzar_sin_bypass_http),
        });
    }

    for m in hilos_vivos {
        if usados_hilos.contains(&m.hilo_id) || es_rama_meta(m) || m.es_sala {
            continue;
        }
        let mismo_flujo = !m.flujo_id.is_empty() && m.flujo_id == def.id;
        let candidato_proyecto = m.flujo_id.is_empty()
            && !def.cwd.is_empty()
            && !m.cwd.is_empty()
            && mismo_proyecto(&def.cwd, &m.cwd);
        if !mismo_flujo && !candidato_proyecto {
            continue;
        }
        let info_ses = sesiones_trabajando.get(&m.hilo_id);
        let ef = modo_efectivo(m);
        let tc = if m.modo_techo.is_empty() {
            ef.clone()
        } else {
            m.modo_techo.clone()
        };
        let rol_m = m.rol.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let rol = match rol_m {
            Some(r) => r.to_owned(),
            None => format!("orquestador-hilo-{}", m.hilo_id),
        };
        let nodo_id = match rol_m.filter(|_| mismo_flujo) {
            Some(r) => r.to_owned(),
            None => format!("hilo:{}", m.hilo_id),
        };
        out.push(VinculoNodoVivo {
            nodo_id,
            rol: rol.clone(),
            nombre: if m.titulo.trim().is_empty() {
                rol
            } else {
                m.titulo.clone()
            },
            tipo: "orquestador".into(),
            es_determinista: false,
            chat_id: m
                .chat_id
                .clone()
                .or_else(|| info_ses.and_then(|(_, cid, _)| cid.clone())),
            conv_id: m.conv_id.clone(),
            hilo_id: Some(m.hilo_id.clone()),
            instancia: instancia_daemon.map(str::to_owned),
            generacion: info_ses.and_then(|(g, _, _)| *g),
            proveedor: if m.proveedor.is_empty() {
                "claude".into()
            } else {
                m.proveedor.clone()
            },
            modelo: String::new(),
            modo_efectivo: ef,
            modo_techo: tc,
            cwd: if m.cwd.is_empty() {
                def.cwd.clone()
            } else {
                m.cwd.clone()
            },
            requiere_worktree: false,
            copia_aislada_valida: true,
            error_copia_aislada: None,
            turno_activo_memoria: info_ses.is_some_and(|(_, _, activo)| *activo),
            consulta_activa_memoria: consultas_activas.contains(&m.hilo_id),
            es_sala: m.es_sala,
            es_rama: es_rama_meta(m),
            webhook_restringido: m.webhook_restringido || m.forzar_sin_bypass_http,
        });
    }

    out
}

fn titular_desde_vinculo(
    flujo_id: &str,
    v: &VinculoNodoVivo,
    desde_revision: u64,
    traspaso_id: Option<String>,
    ts_ms: u64,
) -> TitularEncargo {
    TitularEncargo {
        flujo_id: flujo_id.to_owned(),
        nodo_id: v.nodo_id.clone(),
        rol: v.rol.clone(),
        nombre: v.nombre.clone(),
        chat_id: v.chat_id.clone(),
        conv_id: v.conv_id.clone(),
        hilo_id: v.hilo_id.clone(),
        instancia: v.instancia.clone(),
        generacion: v.generacion,
        proveedor: v.proveedor.clone(),
        modelo: v.modelo.clone(),
        modo_efectivo: v.modo_efectivo.clone(),
        modo_techo: v.modo_techo.clone(),
        cwd: v.cwd.clone(),
        desde_revision,
        traspaso_id,
        actualizado_ms: ts_ms,
    }
}

fn titular_vigente_efectivo(
    def: &DefinicionFlujo,
    estado_flujo: Option<&EstadoTraspasoFlujo>,
    vinculos: &[VinculoNodoVivo],
) -> Result<TitularEncargo, String> {
    if let Some(mut t) = titular_confirmado(&def.id, estado_flujo)? {
        nodo_orquestador_de_titular(def, &t).ok_or("El titular no coincide con el nodo del flujo")?;

        if let Some(v) = vinculos.iter().find(|v| {
            v.nodo_id == t.nodo_id && v.rol == t.rol
                && t.chat_id.as_ref().is_none_or(|id| v.chat_id.as_ref() == Some(id))
                && (t.conv_id.is_empty() || v.conv_id == t.conv_id)
        }) {
            if v.hilo_id.is_some() {
                t.hilo_id.clone_from(&v.hilo_id);
            }
            if v.instancia.is_some() {
                t.instancia.clone_from(&v.instancia);
            }
            if v.generacion.is_some() {
                t.generacion = v.generacion;
            }
        }
        return Ok(t);
    }
    let orq_nodo = def
        .orquestador()
        .ok_or_else(|| format!("El flujo «{}» carece de nodo orquestador.", def.id))?;
    let v = vinculos
        .iter()
        .find(|v| v.nodo_id == orq_nodo.id && v.rol == orq_nodo.clave())
        .ok_or_else(|| format!("No se encontró el vínculo del orquestador en «{}».", def.id))?;
    Ok(titular_desde_vinculo(&def.id, v, 0, None, 0))
}

fn es_mismo_titular_y_vinculo(origen: &TitularEncargo, v: &VinculoNodoVivo) -> bool {
    if origen.nodo_id == v.nodo_id {
        return true;
    }
    if let (Some(a), Some(b)) = (origen.chat_id.as_deref(), v.chat_id.as_deref()) {
        if !a.is_empty() && a == b {
            return true;
        }
    }
    if !origen.conv_id.is_empty() && !v.conv_id.is_empty() && origen.conv_id == v.conv_id {
        return true;
    }
    if let (Some(a), Some(b)) = (origen.hilo_id.as_deref(), v.hilo_id.as_deref()) {
        if !a.is_empty() && a == b {
            return true;
        }
    }
    false
}

fn actor_es_titular_vigente(actor: &MetaHilo, titular: &TitularEncargo) -> bool {
    if actor.es_nodo_flujo && actor.flujo_id == titular.flujo_id {
        if let Some(chat) = titular.chat_id.as_deref().filter(|s| !s.is_empty()) {
            return actor.chat_id.as_deref() == Some(chat)
                && actor.rol.as_deref().is_some_and(|r| r == titular.rol || r == titular.nodo_id);
        }
        if !actor.conv_id.is_empty() && !titular.conv_id.is_empty() && actor.conv_id == titular.conv_id
        {
            return true;
        }
        if titular.hilo_id.as_deref() == Some(actor.hilo_id.as_str()) {
            return true;
        }
        if let Some(ar) = actor.rol.as_deref().filter(|s| !s.is_empty()) {
            if ar == titular.rol || ar == titular.nodo_id {
                return true;
            }
        }
    }
    false
}

fn autorizar_traspaso_flujo(
    def: &DefinicionFlujo,
    titular: &TitularEncargo,
    actor: Option<&MetaHilo>,
    mutadora: bool,
) -> Result<(), String> {
    let Some(m) = actor else {
        return Ok(());
    };
    if m.es_sala {
        return Err("[Seguridad] «traspaso_flujo» está vedada a las Salas compartidas.".into());
    }
    if m.webhook_restringido || m.forzar_sin_bypass_http {
        return Err(
            "[Seguridad] «traspaso_flujo» está vedada a turnos de corridas HTTP/webhook.".into(),
        );
    }
    let ef = modo_efectivo(m);
    let mismo_flujo = !m.flujo_id.is_empty() && m.flujo_id == def.id;
    let mismo_proy = !def.cwd.is_empty() && !m.cwd.is_empty() && mismo_proyecto(&def.cwd, &m.cwd);
    if !mutadora {
        if mismo_flujo || mismo_proy || def.reutilizable {
            return Ok(());
        }
        return Err(format!(
            "[Seguridad] No tienes visibilidad sobre el flujo «{}».",
            def.id
        ));
    }
    if ef == "plan" {
        return Err(
            "[Seguridad] «traspaso_flujo» (ejecutar/revertir) muta estado y el chat está en modo plan."
                .into(),
        );
    }
    if es_rama_meta(m) {
        return Err(
            "[Seguridad] Una rama o subagente no tiene autoridad para transferir la titularidad de un flujo."
                .into(),
        );
    }
    if m.es_nodo_flujo {
        if mismo_flujo && actor_es_titular_vigente(m, titular) {
            return Ok(());
        }
        return Err(
            "[Seguridad] Sólo el orquestador titular vigente o un chat principal del proyecto puede ejecutar o revertir el relevo."
                .into(),
        );
    }
    if mismo_proy {
        return Ok(());
    }
    Err(format!(
        "[Seguridad] El chat carece de autoridad de proyecto sobre el flujo «{}».",
        def.id
    ))
}

fn calcular_hash_definicion_y_vinculos(def: &DefinicionFlujo, vinculos: &[VinculoNodoVivo]) -> String {
    let nodos_canon: Vec<Value> = def
        .nodos
        .iter()
        .map(|n| {
            let cfg_rol = n.configuracion().unwrap_or_else(|_| n.inicio.clone());
            json!({
                "id": n.id,
                "rol": n.clave(),
                "tipo": n.tipo,
                "proveedor": n.proveedor,
                "modelo": cfg_rol.modelo,
                "worktree": cfg_rol.worktree,
                "copia": cfg_rol.copia,
                "rama": cfg_rol.rama,
                "techoBypass": cfg_rol.techo_bypass,
            })
        })
        .collect();
    let mut vincs_ordenados: Vec<&VinculoNodoVivo> = vinculos.iter().collect();
    vincs_ordenados.sort_by(|a, b| {
        a.nodo_id
            .cmp(&b.nodo_id)
            .then_with(|| a.rol.cmp(&b.rol))
            .then_with(|| a.hilo_id.cmp(&b.hilo_id))
    });
    let vincs_canon: Vec<Value> = vincs_ordenados
        .into_iter()
        .map(|v| {
            json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "hiloId": v.hilo_id,
                "chatId": v.chat_id,
                "convId": v.conv_id,
                "modoEfectivo": v.modo_efectivo,
                "modoTecho": v.modo_techo,
                "cwd": v.cwd,
                "requiereWorktree": v.requiere_worktree,
                "copiaAisladaValida": v.copia_aislada_valida,
            })
        })
        .collect();
    let payload = json!({
        "flujoId": def.id,
        "cwd": def.cwd,
        "reutilizable": def.reutilizable,
        "nodos": nodos_canon,
        "vinculos": vincs_canon,
    });
    sha256_prefijo(payload.to_string().as_bytes(), 32)
}

fn clave_canonica_destino_vinculo(v: &VinculoNodoVivo) -> String {
    format!(
        "nodo:{}|rol:{}|chat:{}|hilo:{}",
        v.nodo_id,
        v.rol,
        v.chat_id.as_deref().unwrap_or(""),
        v.hilo_id.as_deref().unwrap_or("")
    )
}

fn huella_actividad_dag(instantanea_dag: &Value) -> Value {
    let corridas_activas_en_memoria = instantanea_dag["corridasVivas"]
        .as_array()
        .map_or(0, Vec::len);
    let corridas_respaldo_en_memoria = instantanea_dag["corridasRespaldoEnMemoria"]
        .as_array()
        .map_or(0, Vec::len);
    let total_historicas_en_disco = instantanea_dag["totalHistoricasEnDisco"]
        .as_u64()
        .unwrap_or(0);
    let ultimo_ts_corrida_ms = instantanea_dag["ultimoTsCorridaMs"].as_u64();
    let ultimo_estado_corrida = instantanea_dag["ultimoEstadoCorrida"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            instantanea_dag["ultimasHistoricas"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|r| {
                    r["estado"].as_str().map(str::to_owned).or_else(|| {
                        r["ok"].as_bool().map(|ok| {
                            if ok {
                                "terminada".to_owned()
                            } else {
                                "fallida".to_owned()
                            }
                        })
                    })
                })
        });
    let pasantes_pendientes = instantanea_dag["colaPasantes"]["totalPendientes"]
        .as_u64()
        .unwrap_or(0);
    let pasantes_en_curso = instantanea_dag["colaPasantes"]["enCurso"]
        .as_u64()
        .unwrap_or(0);

    let resultados: Vec<_> = instantanea_dag["colaPasantes"]["roles"].as_array()
        .into_iter().flatten().filter_map(|r| {
            let ultimo = r["ultimos"].as_array()?.first()?;
            Some(json!({"rol":r["rol"],"encargoId":ultimo["id"],"estado":ultimo["estado"],
                "finMs":ultimo["finMs"],"inciertos":r["inciertos"]}))
        }).collect();
    let pasantes_pausada = instantanea_dag["colaPasantes"]["pausada"]
        .as_bool()
        .unwrap_or(false);
    json!({
        "corridasActivasEnMemoria": corridas_activas_en_memoria,
        "corridasRespaldoEnMemoria": corridas_respaldo_en_memoria,
        "totalHistoricasEnDisco": total_historicas_en_disco,
        "ultimoTsCorridaMs": ultimo_ts_corrida_ms,
        "ultimoEstadoCorrida": ultimo_estado_corrida,
        "pasantesPendientes": pasantes_pendientes,
        "pasantesEnCurso": pasantes_en_curso,
        "pasantesPausada": pasantes_pausada,
        "resultadosPasantes": resultados,
    })
}

#[allow(clippy::too_many_arguments)]
fn calcular_token_corte(
    flujo_id: &str,
    revision_traspaso: u64,
    diario_disponible: bool,
    diario_instancia: Option<&str>,
    diario_hasta_seq: u64,
    definicion_hash: &str,
    destino_clave: &str,
    huella_dag: &Value,
    base_git: &BaseGitFc3,
) -> String {
    let material = json!({
        "flujoId": flujo_id,
        "revisionTraspaso": revision_traspaso,
        "diarioDisponible": diario_disponible,
        "diarioInstancia": diario_instancia,
        "diarioHastaSeq": diario_hasta_seq,
        "definicionHash": definicion_hash,
        "destinoClave": destino_clave,
        "huellaDagCorridasPasantes": huella_dag,
        "baseGitSha": base_git.head_sha,
        "baseGitLimpio": base_git.limpio,
        "baseGitSucios": base_git.total_sucios,
    });
    let h = sha256_prefijo(material.to_string().as_bytes(), 32);
    format!("corte-v1-{revision_traspaso}-{h}")
}

struct EvaluacionCandidato {
    nodo_declarado: bool,
    vinculo: VinculoNodoVivo,
    cwd_compatible: bool,
    detalle_copia: Option<String>,
    limpio: bool,
    motivos_no_limpio: Vec<String>,
    amplia_permisos: bool,
    detalle_permisos: Option<String>,
    elegible: bool,
}

fn evaluar_candidato_destino(
    v: &VinculoNodoVivo,
    origen: &TitularEncargo,
    cwd_flujo: &str,
    actor: Option<&MetaHilo>,
    lectura: &LecturaDiarioFlujo,
    nodo_declarado: bool,
) -> EvaluacionCandidato {
    let es_origen = es_mismo_titular_y_vinculo(origen, v);
    let (cwd_compatible, detalle_copia) = if v.requiere_worktree {
        if v.copia_aislada_valida && !v.cwd.trim().is_empty() {
            (true, None)
        } else {
            (
                false,
                v.error_copia_aislada.clone().or_else(|| {
                    Some("El candidato requiere una copia aislada verificada.".into())
                }),
            )
        }
    } else if cwd_flujo.trim().is_empty() {
        (!v.cwd.trim().is_empty(), None)
    } else {
        (
            !v.cwd.trim().is_empty() && mismo_proyecto(cwd_flujo, &v.cwd),
            None,
        )
    };
    let k = clave_vinculo(&v.nodo_id);
    let act = lectura.actividad_por_clave.get(&k);
    let mut motivos = Vec::new();
    if v.turno_activo_memoria {
        motivos.push("turno_activo_en_memoria".into());
    }
    if v.consulta_activa_memoria {
        motivos.push("consulta_activa_en_memoria".into());
    }
    if let Some(a) = act {
        if a.en_curso > 0 {
            motivos.push("operacion_en_curso".into());
        }
        if a.pendientes > 0 {
            motivos.push("mensajes_pendientes".into());
        }
        if a.inciertos > 0 {
            motivos.push("entregas_inciertas".into());
        }
        if a.pausa_legada || a.contradiccion_legada {
            motivos.push("retencion_legada_activa".into());
        }
        if a.relevo_en_pausa || a.pausa_tecnica {
            motivos.push("cola_en_pausa_tecnica".into());
        }
        if a.turnos_totales > 0 {
            motivos.push("chat_con_turnos_previos".into());
        }
    }
    let limpio = motivos.is_empty();

    let techo_origen = nivel_modo(&origen.modo_techo).min(nivel_modo(&origen.modo_efectivo));

    let techo_autorizado_origen = nivel_modo(&origen.modo_techo).max(techo_origen);
    let nivel_cand_ef = nivel_modo(&v.modo_efectivo);
    let nivel_cand_tc = nivel_modo(&v.modo_techo);
    let mut amplia = nivel_cand_ef > nivel_modo(&origen.modo_efectivo)
        || nivel_cand_tc > techo_autorizado_origen;
    let mut det_perm = None;
    if amplia {
        det_perm = Some(format!(
            "El destino ({}/{}) supera los permisos del origen ({}/{}).",
            v.modo_efectivo, v.modo_techo, origen.modo_efectivo, origen.modo_techo
        ));
    }
    if let Some(m) = actor {
        let ef_actor = modo_efectivo(m);
        let nivel_actor = nivel_modo(&ef_actor);
        if nivel_cand_ef > nivel_actor || nivel_cand_tc > nivel_actor {
            amplia = true;
            det_perm = Some(format!(
                "El destino ({}/{}) supera el modo efectivo del actor solicitante ({ef_actor}).",
                v.modo_efectivo, v.modo_techo,
            ));
        }
    }

    let valido_tipo = !v.es_determinista && !v.es_sala && !v.es_rama && !v.webhook_restringido;
    let elegible = nodo_declarado && !es_origen && valido_tipo && cwd_compatible && limpio && !amplia;
    EvaluacionCandidato {
        nodo_declarado,
        vinculo: v.clone(),
        cwd_compatible,
        detalle_copia,
        limpio,
        motivos_no_limpio: motivos,
        amplia_permisos: amplia,
        detalle_permisos: det_perm,
        elegible,
    }
}

fn candidato_a_json(ev: &EvaluacionCandidato) -> Value {
    json!({
        "nodoId": ev.vinculo.nodo_id,
        "rol": ev.vinculo.rol,
        "nombre": ev.vinculo.nombre,
        "chatId": ev.vinculo.chat_id,
        "convId": ev.vinculo.conv_id,
        "hiloId": ev.vinculo.hilo_id,
        "instancia": ev.vinculo.instancia,
        "generacion": ev.vinculo.generacion,
        "proveedor": ev.vinculo.proveedor,
        "modelo": ev.vinculo.modelo,
        "modoEfectivo": ev.vinculo.modo_efectivo,
        "modoTecho": ev.vinculo.modo_techo,
        "cwd": ev.vinculo.cwd,
        "requiereWorktree": ev.vinculo.requiere_worktree,
        "copiaAisladaValida": ev.vinculo.copia_aislada_valida,
        "detalleCopia": ev.detalle_copia,
        "cwdCompatible": ev.cwd_compatible,
        "limpio": ev.limpio,
        "motivosNoLimpio": ev.motivos_no_limpio,
        "ampliaPermisos": ev.amplia_permisos,
        "detallePermisos": ev.detalle_permisos,
        "elegible": ev.elegible,
    })
}

fn extraer_selector_destino(datos: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let s = |a: &str, b: &str| {
        datos
            .get(a)
            .or_else(|| datos.get(b))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_owned)
    };
    (
        s("destino_nodo_id", "destinoNodoId"),
        s("destino_chat_id", "destinoChatId"),
        s("destino_hilo_id", "destinoHiloId"),
    )
}

fn buscar_candidato_pedido<'a>(
    evaluados: &'a [EvaluacionCandidato],
    sel_nodo: Option<&str>,
    sel_chat: Option<&str>,
    sel_hilo: Option<&str>,
) -> Option<&'a EvaluacionCandidato> {
    evaluados.iter().find(|ev| {
        let ok_nodo = sel_nodo.is_none_or(|n| ev.vinculo.nodo_id == n || ev.vinculo.rol == n);
        let ok_chat = sel_chat.is_none_or(|c| ev.vinculo.chat_id.as_deref() == Some(c));
        let ok_hilo = sel_hilo.is_none_or(|h| {
            ev.vinculo.hilo_id.as_deref() == Some(h) || ev.vinculo.nodo_id == format!("hilo:{h}")
        });
        ok_nodo && ok_chat && ok_hilo
    })
}

fn normalizar_decisiones(datos: &Value) -> Vec<Value> {
    let Some(arr) = datos.get("decisiones").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(i, v)| {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(json!({
                    "id": format!("dec-{}", i + 1),
                    "resumen": s,
                    "referencia": null,
                    "procedencia": "solicitud",
                }))
            } else if v.is_object() {
                let res = v["resumen"]
                    .as_str()
                    .or_else(|| v["texto"].as_str())
                    .unwrap_or("")
                    .trim();
                if res.is_empty() {
                    return None;
                }
                Some(json!({
                    "id": v["id"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| format!("dec-{}", i + 1)),
                    "resumen": res,
                    "referencia": v.get("referencia").cloned().unwrap_or(Value::Null),
                    "procedencia": v["procedencia"].as_str().unwrap_or("solicitud"),
                }))
            } else {
                None
            }
        })
        .collect()
}

fn construir_pendientes_ordenados(datos: &Value, lectura: &LecturaDiarioFlujo) -> Vec<Value> {
    let mut out = Vec::new();

    for p in &lectura.pendientes {
        out.push(json!({
            "orden": out.len() + 1,
            "seq": p["seq"],
            "rol": p["rol"],
            "nodoId": p["nodoId"],
            "tareaId": p["tareaId"],
            "itemId": p["itemId"],
            "estado": "pendiente_en_cola",
            "procedencia": "diario",
            "descripcion": format!("Envío pendiente en cola ({}) conservado en su chat original", p["clase"].as_str().unwrap_or("mensaje")),
        }));
    }

    let lista_decl = datos
        .get("pendientes_ordenados")
        .or_else(|| datos.get("pendientesOrdenados"))
        .and_then(Value::as_array);
    if let Some(arr) = lista_decl {
        for (idx, item) in arr.iter().enumerate() {
            if let Some(txt) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                out.push(json!({
                    "orden": out.len() + 1,
                    "seq": null,
                    "rol": null,
                    "nodoId": null,
                    "tareaId": format!("pend-{}", idx + 1),
                    "itemId": format!("pend-{}", idx + 1),
                    "estado": "pendiente",
                    "procedencia": "paquete_traspaso",
                    "descripcion": txt,
                }));
            } else if item.is_object() {
                let desc = item["descripcion"]
                    .as_str()
                    .or_else(|| item["resumen"].as_str())
                    .unwrap_or("")
                    .trim();
                if desc.is_empty() {
                    continue;
                }
                let tid = item["tareaId"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("pend-{}", idx + 1));
                out.push(json!({
                    "orden": out.len() + 1,
                    "seq": item.get("seq").cloned().unwrap_or(Value::Null),
                    "rol": item.get("rol").cloned().unwrap_or(Value::Null),
                    "nodoId": item.get("nodoId").cloned().unwrap_or(Value::Null),
                    "tareaId": tid.clone(),
                    "itemId": item["itemId"].as_str().map(str::to_owned).unwrap_or(tid),
                    "estado": item["estado"].as_str().unwrap_or("pendiente"),
                    "procedencia": "paquete_traspaso",
                    "descripcion": desc,
                }));
            }
        }
    }
    out
}

struct FotoCompletaTraspaso {
    flujo_id: String,
    nombre_flujo: String,
    revision_traspaso: u64,
    origen: TitularEncargo,
    destino_titular_listo: Option<TitularEncargo>,
    candidatos_limpios: Vec<Value>,
    base_git: BaseGitFc3,
    corte: Value,
    token_corte: String,
    paquete: Value,
    bloqueos_corte: Vec<Value>,
    codigos_bloqueo: Vec<String>,
    apto_para_corte: bool,
    lectura_diario: LecturaDiarioFlujo,
}

#[allow(clippy::too_many_arguments)]
fn armar_foto_traspaso(
    def: &DefinicionFlujo,
    estado_flujo: Option<&EstadoTraspasoFlujo>,
    vinculos: &[VinculoNodoVivo],
    lectura_diario: LecturaDiarioFlujo,
    instantanea_dag: Value,
    datos: &Value,
    actor: Option<&MetaHilo>,
    exigir_destino_explicito: bool,
) -> Result<FotoCompletaTraspaso, String> {
    let revision_traspaso = estado_flujo.map_or(0, |e| e.revision_traspaso);
    let origen = titular_vigente_efectivo(def, estado_flujo, vinculos)?;
    let cwd_flujo = if !def.cwd.trim().is_empty() {
        def.cwd.trim().to_owned()
    } else {
        origen.cwd.trim().to_owned()
    };
    let base_git = flujos_v2::inspeccionar_base_git(Path::new(&cwd_flujo));
    let raices_permitidas = raices_permitidas_flujo(&cwd_flujo, base_git.raiz_repo.as_deref());

    let ruta_dev_opt = datos
        .get("ruta_devoluciones")
        .or_else(|| datos.get("rutaDevoluciones"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut evidencia_devoluciones_faltante: Option<String> = None;
    let devoluciones = if let Some(ruta_dev) = ruta_dev_opt {
        match resolver_archivo_confinado(&cwd_flujo, &raices_permitidas, ruta_dev) {
            Ok(canon) => match fs::read_to_string(&canon) {
                Ok(contenido) => evaluar_devoluciones_tsv(&contenido, Some(ruta_dev.to_owned())),
                Err(e) => {
                    evidencia_devoluciones_faltante =
                        Some(format!("No se pudo leer ruta_devoluciones: {e}"));
                    ResumenDevolucionesFc3 {
                        presente: false,
                        fuente: Some(ruta_dev.to_owned()),
                        valido: false,
                        error_validacion: Some(format!("No se pudo leer el archivo: {e}")),
                        ..Default::default()
                    }
                }
            },
            Err(e) => {
                evidencia_devoluciones_faltante = Some(e.clone());
                ResumenDevolucionesFc3 {
                    presente: false,
                    fuente: Some(ruta_dev.to_owned()),
                    valido: false,
                    error_validacion: Some(e),
                    ..Default::default()
                }
            }
        }
    } else if let Some(tsv_inline) = datos
        .get("devoluciones_tsv")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        evaluar_devoluciones_tsv(tsv_inline, Some("inline".into()))
    } else {
        ResumenDevolucionesFc3::default()
    };

    let evidencias =
        evaluar_evidencias_peticion(datos, &cwd_flujo, &base_git, &raices_permitidas);

    let evaluados: Vec<EvaluacionCandidato> = vinculos
        .iter()
        .filter(|v| !es_mismo_titular_y_vinculo(&origen, v) && !v.es_determinista)
        .map(|v| {
            let mut nodos = def.nodos.iter().filter(|n| n.id == v.nodo_id);
            let declarado = nodos.next().is_some_and(|n| n.clave() == v.rol) && nodos.next().is_none();
            evaluar_candidato_destino(v, &origen, &cwd_flujo, actor, &lectura_diario, declarado)
        })
        .collect();
    let candidatos_limpios: Vec<Value> = evaluados
        .iter()
        .filter(|ev| ev.elegible)
        .map(candidato_a_json)
        .collect();
    let todos_candidatos: Vec<Value> = evaluados.iter().map(candidato_a_json).collect();

    let (sel_nodo, sel_chat, sel_hilo) = extraer_selector_destino(datos);
    let hay_selector_explicito = sel_nodo.is_some() || sel_chat.is_some() || sel_hilo.is_some();

    let mut bloqueos: Vec<Value> = Vec::new();
    let mut agregar_bloqueo = |codigo: &str, detalle: String, extra: Value| {
        let mut obj = json!({
            "codigo": codigo,
            "detalle": detalle,
        });
        if let (Some(dst), Some(ext)) = (obj.as_object_mut(), extra.as_object()) {
            for (k, v) in ext {
                dst.insert(k.clone(), v.clone());
            }
        }
        bloqueos.push(obj);
    };

    if !lectura_diario.reservados_sin_acuse.is_empty() {
        agregar_bloqueo(
            "reserva_sin_acuse",
            format!(
                "Hay {} operación(es) reservada(s) en vuelo (1→0 en cola sin recibo final).",
                lectura_diario.reservados_sin_acuse.len()
            ),
            json!({ "cantidad": lectura_diario.reservados_sin_acuse.len() }),
        );
    } else {
        let activos_mem: Vec<&str> = vinculos
            .iter()
            .filter(|v| v.turno_activo_memoria || v.consulta_activa_memoria)
            .map(|v| v.rol.as_str())
            .collect();
        if !activos_mem.is_empty() {
            agregar_bloqueo(
                "reserva_sin_acuse",
                format!(
                    "Hay turno o consulta activa en memoria sin cierre confirmado ({}).",
                    activos_mem.join(", ")
                ),
                json!({ "roles": activos_mem }),
            );
        }
    }

    if lectura_diario.ilegible {
        agregar_bloqueo(
            "acuse_incierto",
            "El diario del daemon es ilegible; no puede acreditarse ningún acuse.".into(),
            json!({ "diarioIlegible": true }),
        );
    } else if !lectura_diario.inciertos.is_empty() {
        agregar_bloqueo(
            "acuse_incierto",
            format!(
                "Hay {} operación(es) con desenlace incierto pendiente de conciliación.",
                lectura_diario.inciertos.len()
            ),
            json!({ "cantidad": lectura_diario.inciertos.len() }),
        );
    } else if !lectura_diario.ordenes_incompletas_flujo.is_empty()
        && lectura_diario.reservados_sin_acuse.is_empty()
    {
        agregar_bloqueo(
            "acuse_incierto",
            format!(
                "Hay {} orden(es) de despacho sin acuse de confirmación.",
                lectura_diario.ordenes_incompletas_flujo.len()
            ),
            json!({ "ordenes": lectura_diario.ordenes_incompletas_flujo.len() }),
        );
    }

    let corridas_vivas = instantanea_dag["corridasVivas"]
        .as_array()
        .map_or(0, Vec::len);
    if corridas_vivas > 0 {
        agregar_bloqueo(
            "corrida_dag_activa",
            format!("El flujo tiene {corridas_vivas} corrida(s) DAG activa(s)."),
            json!({ "corridasActivas": corridas_vivas }),
        );
    }

    let pasantes_en_curso = instantanea_dag["colaPasantes"]["enCurso"]
        .as_u64()
        .unwrap_or(0);
    let pasantes_pend = instantanea_dag["colaPasantes"]["totalPendientes"]
        .as_u64()
        .unwrap_or(0);
    if pasantes_en_curso > 0 || pasantes_pend > 0 {
        agregar_bloqueo(
            "pasantes_en_vuelo",
            format!(
                "Cola de pasantes activa (en curso: {pasantes_en_curso}, pendientes: {pasantes_pend})."
            ),
            json!({ "enCurso": pasantes_en_curso, "pendientes": pasantes_pend }),
        );
    }

    let n_relevos = lectura_diario.pausas["relevoChatEnPausa"]
        .as_array()
        .map_or(0, Vec::len);
    let n_pausa_tec = lectura_diario.pausas["pausaTecnica"]
        .as_array()
        .map_or(0, Vec::len);
    if n_relevos > 0 || n_pausa_tec > 0 {
        agregar_bloqueo(
            "relevo_chat_en_pausa",
            format!(
                "Existe retención técnica activa en chat del flujo (relevos: {n_relevos}, pausas técnicas: {n_pausa_tec})."
            ),
            json!({ "relevos": n_relevos, "pausasTecnicas": n_pausa_tec }),
        );
    }

    if !lectura_diario.contradicciones_legadas.is_empty() {
        agregar_bloqueo(
            "contradiccion_dueno_legado",
            format!(
                "Se detectaron {} contradicción(es) de dueño legado / retención sin versión.",
                lectura_diario.contradicciones_legadas.len()
            ),
            json!({ "cantidad": lectura_diario.contradicciones_legadas.len() }),
        );
    }

    if let Some(err_ev) = &evidencia_devoluciones_faltante {
        agregar_bloqueo("evidencia_faltante", err_ev.clone(), json!({ "fuente": "ruta_devoluciones" }));
    }
    let faltantes_ev: Vec<&str> = evidencias
        .iter()
        .filter(|e| !e.verificada)
        .map(|e| e.etiqueta.as_str())
        .collect();
    if !faltantes_ev.is_empty() {
        agregar_bloqueo(
            "evidencia_faltante",
            format!(
                "No se pudieron verificar {} evidencia(s) requerida(s): {}.",
                faltantes_ev.len(),
                faltantes_ev.join(", ")
            ),
            json!({ "etiquetas": faltantes_ev }),
        );
    }

    if devoluciones.presente && !devoluciones.valido {
        agregar_bloqueo(
            "compuerta_tercer_regreso",
            format!(
                "Registro de devoluciones inválido: {}",
                devoluciones
                    .error_validacion
                    .as_deref()
                    .unwrap_or("error de formato")
            ),
            json!({ "registroInvalido": true }),
        );
    } else if devoluciones.compuerta_tercer_regreso_abierta {
        agregar_bloqueo(
            "compuerta_tercer_regreso",
            format!(
                "Compuerta de 3.er regreso abierta sin decisión D del equipo en: {}.",
                devoluciones.items_con_compuerta_abierta.join(", ")
            ),
            json!({ "items": devoluciones.items_con_compuerta_abierta }),
        );
    }

    let mut destino_evaluado: Option<Value> = None;
    let mut destino_titular_listo: Option<TitularEncargo> = None;
    let destino_clave: String;

    if hay_selector_explicito {
        let coincide_origen = sel_nodo
            .as_deref()
            .is_some_and(|n| n == origen.nodo_id || n == origen.rol)
            || (sel_chat.is_some() && sel_chat.as_deref() == origen.chat_id.as_deref())
            || (sel_hilo.is_some() && sel_hilo.as_deref() == origen.hilo_id.as_deref());
        if coincide_origen {
            destino_clave = format!(
                "mismo_origen:nodo={}|chat={}|hilo={}",
                sel_nodo.as_deref().unwrap_or(""),
                sel_chat.as_deref().unwrap_or(""),
                sel_hilo.as_deref().unwrap_or("")
            );
            agregar_bloqueo(
                "destino_invalido",
                "El destino seleccionado coincide con el orquestador titular actual.".into(),
                json!({}),
            );
        } else if let Some(ev) = buscar_candidato_pedido(
            &evaluados,
            sel_nodo.as_deref(),
            sel_chat.as_deref(),
            sel_hilo.as_deref(),
        ) {
            destino_clave = clave_canonica_destino_vinculo(&ev.vinculo);
            let mut cj = candidato_a_json(ev);
            cj["seleccionExplicita"] = json!(true);
            destino_evaluado = Some(cj);
            if !ev.nodo_declarado {
                agregar_bloqueo(
                    "destino_invalido",
                    "El chat no corresponde a un nodo único de la definición del flujo.".into(),
                    json!({ "nodoId": ev.vinculo.nodo_id }),
                );
            } else if !ev.cwd_compatible
                || ev.vinculo.es_determinista
                || ev.vinculo.es_sala
                || ev.vinculo.es_rama
                || ev.vinculo.webhook_restringido
            {
                let detalle = ev.detalle_copia.clone().unwrap_or_else(|| {
                    "El candidato destino no pertenece a una copia verificada compatible o no es un nodo principal válido.".into()
                });
                agregar_bloqueo(
                    "destino_invalido",
                    detalle,
                    json!({ "nodoId": ev.vinculo.nodo_id }),
                );
            }
            if !ev.limpio {
                agregar_bloqueo(
                    "destino_no_limpio",
                    format!(
                        "El candidato destino «{}» no está limpio ({}).",
                        ev.vinculo.rol,
                        ev.motivos_no_limpio.join(", ")
                    ),
                    json!({ "nodoId": ev.vinculo.nodo_id, "motivos": ev.motivos_no_limpio }),
                );
            }
            if ev.amplia_permisos {
                agregar_bloqueo(
                    "ampliacion_permisos",
                    ev.detalle_permisos
                        .clone()
                        .unwrap_or_else(|| "El destino amplía el techo de permisos.".into()),
                    json!({ "nodoId": ev.vinculo.nodo_id }),
                );
            }
            if ev.elegible {
                destino_titular_listo = Some(titular_desde_vinculo(
                    &def.id,
                    &ev.vinculo,
                    revision_traspaso + 1,
                    None,
                    0,
                ));
            }
        } else {
            destino_clave = format!(
                "no_encontrado:nodo={}|chat={}|hilo={}",
                sel_nodo.as_deref().unwrap_or(""),
                sel_chat.as_deref().unwrap_or(""),
                sel_hilo.as_deref().unwrap_or("")
            );
            agregar_bloqueo(
                "destino_invalido",
                "No se encontró el orquestador destino solicitado entre los nodos/chats elegibles.".into(),
                json!({
                    "destinoNodoId": sel_nodo,
                    "destinoChatId": sel_chat,
                    "destinoHiloId": sel_hilo,
                }),
            );
        }
    } else if exigir_destino_explicito {
        destino_clave = "sin_destino_explicito".into();
        agregar_bloqueo(
            "destino_invalido",
            "Debes indicar explícitamente el orquestador destino limpio (destino_nodo_id, destino_chat_id o destino_hilo_id).".into(),
            json!({}),
        );
    } else if let Some(ev_sug) = evaluados.iter().find(|e| e.elegible) {
        destino_clave = clave_canonica_destino_vinculo(&ev_sug.vinculo);
        let mut cj = candidato_a_json(ev_sug);
        cj["seleccionExplicita"] = json!(false);
        destino_evaluado = Some(cj);
        destino_titular_listo = Some(titular_desde_vinculo(
            &def.id,
            &ev_sug.vinculo,
            revision_traspaso + 1,
            None,
            0,
        ));
    } else if let Some(ev_primero) = evaluados.first() {
        destino_clave = clave_canonica_destino_vinculo(&ev_primero.vinculo);
        let mut cj = candidato_a_json(ev_primero);
        cj["seleccionExplicita"] = json!(false);
        destino_evaluado = Some(cj);
        if !ev_primero.nodo_declarado {
            agregar_bloqueo(
                "destino_invalido",
                "No se encontró un nodo de destino inequívoco en el flujo.".into(),
                json!({}),
            );
        } else if !ev_primero.cwd_compatible {
            agregar_bloqueo(
                "destino_invalido",
                ev_primero.detalle_copia.clone().unwrap_or_else(|| {
                    "Ningún candidato comparte copia verificada compatible con el flujo.".into()
                }),
                json!({}),
            );
        }
        if !ev_primero.limpio {
            agregar_bloqueo(
                "destino_no_limpio",
                format!(
                    "No hay candidatos limpios disponibles ({}: {}).",
                    ev_primero.vinculo.rol,
                    ev_primero.motivos_no_limpio.join(", ")
                ),
                json!({ "motivos": ev_primero.motivos_no_limpio }),
            );
        }
        if ev_primero.amplia_permisos {
            agregar_bloqueo(
                "ampliacion_permisos",
                ev_primero
                    .detalle_permisos
                    .clone()
                    .unwrap_or_else(|| "El candidato amplía permisos.".into()),
                json!({}),
            );
        }
    } else {
        destino_clave = "ninguno".into();
        agregar_bloqueo(
            "destino_invalido",
            "El flujo no cuenta con un segundo nodo/chat de orquestador limpio distinto del titular actual.".into(),
            json!({}),
        );
    }

    let mut codigos_vistos = BTreeSet::new();
    let mut codigos_bloqueo = Vec::new();
    for b in &bloqueos {
        if let Some(c) = b["codigo"].as_str() {
            if codigos_vistos.insert(c.to_owned()) {
                codigos_bloqueo.push(c.to_owned());
            }
        }
    }
    let apto_para_corte = bloqueos.is_empty() && destino_titular_listo.is_some();

    let definicion_hash = calcular_hash_definicion_y_vinculos(def, vinculos);
    let huella_dag = huella_actividad_dag(&instantanea_dag);
    let token_corte = calcular_token_corte(
        &def.id,
        revision_traspaso,
        lectura_diario.disponible,
        lectura_diario.instancia.as_deref(),
        lectura_diario.hasta_seq,
        &definicion_hash,
        &destino_clave,
        &huella_dag,
        &base_git,
    );
    let corte = json!({
        "flujoId": def.id,
        "revisionTraspaso": revision_traspaso,
        "diarioDisponible": lectura_diario.disponible,
        "diarioInstancia": lectura_diario.instancia,
        "diarioHastaSeq": lectura_diario.hasta_seq,
        "compactadoHastaSeq": lectura_diario.compactado_hasta_seq,
        "definicionHash": definicion_hash,
        "destinoClave": destino_clave,
        "huellaDag": huella_dag,
        "baseGitSha": base_git.head_sha,
        "tokenCorte": token_corte,
    });

    let objetivo = datos["objetivo"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Continuación del flujo «{}»", def.nombre));
    let decisiones = normalizar_decisiones(datos);
    let pendientes_ordenados = construir_pendientes_ordenados(datos, &lectura_diario);

    let roles_identificadores: Vec<Value> = vinculos
        .iter()
        .map(|v| {
            json!({
                "flujoId": def.id,
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "nombre": v.nombre,
                "tipo": v.tipo,
                "esDeterminista": v.es_determinista,
                "chatId": v.chat_id,
                "convId": v.conv_id,
                "hiloId": v.hilo_id,
                "instancia": v.instancia,
                "generacion": v.generacion,
                "proveedor": v.proveedor,
                "modelo": v.modelo,
                "modoEfectivo": v.modo_efectivo,
                "modoTecho": v.modo_techo,
                "cwd": v.cwd,
            })
        })
        .collect();

    let paquete = json!({
        "flujoId": def.id,
        "nombreFlujo": def.nombre,
        "objetivo": objetivo,
        "baseGit": base_git,
        "origen": origen,
        "destinoCandidato": destino_evaluado,
        "candidatosLimpios": candidatos_limpios,
        "candidatosEvaluados": todos_candidatos,
        "decisiones": decisiones,
        "pendientesOrdenados": pendientes_ordenados,
        "identificadores": {
            "flujoId": def.id,
            "roles": roles_identificadores,
            "tareas": lectura_diario.tareas_identificadores,
        },
        "colasAcuses": {
            "reglaCeroPendientesNoEsAcuse": true,
            "pendientes": lectura_diario.pendientes,
            "reservadosSinAcuse": lectura_diario.reservados_sin_acuse,
            "inciertos": lectura_diario.inciertos,
            "aplicadosConRecibo": lectura_diario.aplicados_con_recibo,
            "retiradosAcreditados": lectura_diario.retirados_acreditados,
            "ordenesIncompletas": lectura_diario.ordenes_incompletas_flujo,
            "pausas": lectura_diario.pausas,
            "contradiccionesG4d": lectura_diario.contradicciones_legadas,
            "explicacionAusencia": lectura_diario.explicacion_ausencia,
            "actividadDag": instantanea_dag,
        },
        "devoluciones": devoluciones,
        "evidencias": evidencias,
        "bloqueosCorte": bloqueos,
        "codigosBloqueo": codigos_bloqueo,
        "aptoParaCorte": apto_para_corte,
    });

    Ok(FotoCompletaTraspaso {
        flujo_id: def.id.clone(),
        nombre_flujo: def.nombre.clone(),
        revision_traspaso,
        origen,
        destino_titular_listo,
        candidatos_limpios,
        base_git,
        corte,
        token_corte,
        paquete,
        bloqueos_corte: bloqueos,
        codigos_bloqueo,
        apto_para_corte,
        lectura_diario,
    })
}

fn huella_intencion_ejecutar(flujo_id: &str, datos: &Value) -> String {
    let (sel_nodo, sel_chat, sel_hilo) = extraer_selector_destino(datos);
    let objetivo = datos["objetivo"].as_str().map(str::trim).unwrap_or("");
    let token_corte = datos
        .get("token_corte")
        .or_else(|| datos.get("tokenCorte"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let corte_rev = datos
        .get("corte_revision")
        .or_else(|| datos.get("corteRevision"))
        .and_then(Value::as_u64);
    let decisiones = normalizar_decisiones(datos);
    let material = json!({
        "accion": "ejecutar",
        "flujoId": flujo_id,
        "destinoNodoId": sel_nodo,
        "destinoChatId": sel_chat,
        "destinoHiloId": sel_hilo,
        "objetivo": objetivo,
        "tokenCorte": token_corte,
        "corteRevision": corte_rev,
        "decisiones": decisiones,
        "pendientes": datos.get("pendientes_ordenados").or_else(|| datos.get("pendientesOrdenados")),
        "evidencias": datos.get("evidencias"),
        "rutaDevoluciones": datos.get("ruta_devoluciones").or_else(|| datos.get("rutaDevoluciones")),
    });
    sha256_prefijo(material.to_string().as_bytes(), 48)
}

fn huella_intencion_revertir(
    flujo_id: &str,
    traspaso_id: &str,
    revision_esperada: u64,
    ruta_devoluciones: Option<&str>,
) -> String {
    let material = json!({
        "accion": "revertir",
        "flujoId": flujo_id,
        "traspasoId": traspaso_id,
        "revisionEsperada": revision_esperada,
        "rutaDevoluciones": ruta_devoluciones,
    });
    sha256_prefijo(material.to_string().as_bytes(), 48)
}

fn podar_estado_flujo(est: &mut EstadoTraspasoFlujo) {
    if est.historial.len() > MAX_HISTORIAL_TRASPASOS {
        let exceso = est.historial.len() - MAX_HISTORIAL_TRASPASOS;
        est.historial.drain(0..exceso);
    }
    while est.operaciones_vistas.len() > MAX_OPERACIONES_VISTAS {
        let mas_antigua = est
            .operaciones_vistas
            .iter()
            .min_by_key(|(_, v)| v.ts_ms)
            .map(|(k, _)| k.clone());
        match mas_antigua {
            Some(k) => {
                est.operaciones_vistas.remove(&k);
            }
            None => break,
        }
    }
}

fn construir_respuesta_estado(
    def: &DefinicionFlujo,
    est: Option<&EstadoTraspasoFlujo>,
    titular: &TitularEncargo,
    operacion_consulta: Option<&str>,
) -> Value {
    let rev = est.map_or(0, |e| e.revision_traspaso);
    let ultimo = est.and_then(|e| e.historial.last()).cloned();
    let ultimo_corte_vigente = est.and_then(|e| {
        e.historial
            .iter()
            .rev()
            .find(|r| r.tipo == "corte" && r.revertido_por.is_none() && r.revision_nueva == rev)
            .cloned()
    });
    let historial_resumen: Vec<Value> = est
        .map(|e| {
            e.historial
                .iter()
                .rev()
                .take(25)
                .map(|r| {
                    json!({
                        "traspasoId": r.traspaso_id,
                        "operacionId": r.operacion_id,
                        "tipo": r.tipo,
                        "revisionAnterior": r.revision_anterior,
                        "revisionNueva": r.revision_nueva,
                        "origen": { "nodoId": r.origen.nodo_id, "rol": r.origen.rol, "chatId": r.origen.chat_id },
                        "destino": { "nodoId": r.destino.nodo_id, "rol": r.destino.rol, "chatId": r.destino.chat_id },
                        "objetivo": r.objetivo,
                        "creadoMs": r.creado_ms,
                        "revertidoPor": r.revertido_por,
                        "revierteA": r.revierte_a,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let conciliacion_op = operacion_consulta.map(|op_id| {
        let op_norm = op_id.trim().to_ascii_lowercase();
        match est.and_then(|e| e.operaciones_vistas.get(&op_norm)) {
            Some(vista) => json!({
                "operacionId": op_norm,
                "encontrada": true,
                "accion": vista.accion,
                "tsMs": vista.ts_ms,
                "resultado": vista.resultado,
            }),
            None => json!({
                "operacionId": op_norm,
                "encontrada": false,
            }),
        }
    });

    json!({
        "ok": true,
        "accion": "estado",
        "flujoId": def.id,
        "nombre": def.nombre,
        "revisionTraspaso": rev,
        "titularActual": titular,
        "corteVigenteReversible": ultimo_corte_vigente.as_ref().map(|r| json!({
            "traspasoId": r.traspaso_id,
            "revision": r.revision_nueva,
            "origen": r.origen,
            "destino": r.destino,
            "creadoMs": r.creado_ms,
        })),
        "ultimoTraspaso": ultimo,
        "historial": historial_resumen,
        "conciliacionOperacion": conciliacion_op,
    })
}

impl NucleoDaemon {
    pub(super) fn revision_observada(&self, flujo:&str)->Option<u64>{
        if flujo.is_empty(){return None}
        let cache=self.traspaso_flujo.estado.try_lock().ok()?;
        if cache.corrupto.is_some() || !(cache.cargado || cache.sin_documento){return None}
        let estado=cache.doc.flujos.get(flujo);
        titular_confirmado(flujo,estado).ok()?;
        Some(estado.map_or(0,|e|e.revision_traspaso))
    }

    pub(super) fn asegurar_carga_traspasos_lectura(
        &self,
        flujo_id: &str,
    ) -> Result<Option<EstadoTraspasoFlujo>, String> {
        if self.esta_bloqueado() || self.detener.load(Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let dek = self.con_dek(|d| Zeroizing::new(*d));
        if dek.is_none() {
            let protegido = sistema::modo_protegido_para_guardar(&self.base).unwrap_or(false);
            if protegido || ruta_traspasos_enc(&self.base).exists() {
                return Err("DAEMON_LOCKED".into());
            }
        }
        let mut est = mutex(&self.traspaso_flujo.estado);
        if let Some(err) = &est.corrupto {
            return Err(err.clone());
        }
        if !est.cargado {
            match leer_documento_traspasos_disco(
                &self.base,
                dek.as_deref(),
                false,
            ) {
                Ok(Some(doc)) => {
                    est.doc = doc;
                    est.cargado = true;
                }
                Ok(None) => {
                    est.sin_documento=true;

                    return Ok(None);
                }
                Err(e) => {
                    if e.starts_with("INTEGRIDAD_TRASPASO_CORRUPTA") {
                        est.corrupto = Some(e.clone());
                    }
                    return Err(e);
                }
            }
        }
        Ok(est.doc.flujos.get(flujo_id).cloned())
    }

    fn cargar_documento_bajo_io(&self) -> Result<(DocumentoTraspasosFlujos, Zeroizing<[u8; 32]>), String> {
        if self.esta_bloqueado() || self.detener.load(Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let dek = self
            .con_dek(|d| Zeroizing::new(*d))
            .ok_or_else(|| "DAEMON_LOCKED".to_owned())?;
        let mut est = mutex(&self.traspaso_flujo.estado);
        if let Some(err) = &est.corrupto {
            return Err(err.clone());
        }
        if !est.cargado {
            match leer_documento_traspasos_disco(&self.base, Some(&dek), false) {
                Ok(Some(doc)) => {
                    est.doc = doc;
                    est.cargado = true;
                }
                Ok(None) => {
                    est.doc = DocumentoTraspasosFlujos::default();
                    est.cargado = true;
                }
                Err(e) => {
                    if e.starts_with("INTEGRIDAD_TRASPASO_CORRUPTA") {
                        est.corrupto = Some(e.clone());
                    }
                    return Err(e);
                }
            }
        }
        Ok((est.doc.clone(), dek))
    }

    fn persistir_documento_bajo_io(
        &self,
        doc: DocumentoTraspasosFlujos,
        dek: &[u8; 32],
    ) -> Result<(), String> {
        {
            let est = mutex(&self.traspaso_flujo.estado);
            if let Some(err) = &est.corrupto {
                return Err(err.clone());
            }
        }
        let run_dir = carpeta_run_privada(&self.base)?;
        let ruta = run_dir.join(ARCHIVO_TRASPASOS_ENC);
        let cifrado = sellar_documento_traspasos(&doc, Some(dek))?;
        escribir_atomico_0600_fsync(&ruta, &cifrado)?;
        let mut est = mutex(&self.traspaso_flujo.estado);
        est.doc = doc;
        est.cargado = true;
        Ok(())
    }

    pub(super) fn relevo_para_consulta(&self, destino: &Value) -> Result<Option<ReciboTraspaso>, String> {
        let flujo = destino["flujoId"].as_str().ok_or("Falta flujo experto")?;
        let estado = self.asegurar_carga_traspasos_lectura(flujo)?;
        let t = titular_confirmado(flujo, estado.as_ref())?;
        let esperada = destino["revisionTraspaso"].as_u64().unwrap_or(0);
        if esperada != t.as_ref().map_or(0, |t| t.desde_revision) {
            return Err("Cambió el relevo durante el arranque. Reintenta la consulta".into());
        }
        let Some(t) = t else { return Ok(None) };
        if destino["nodoId"] != t.nodo_id || destino["rol"] != t.rol {
            return Err("El destino ya no es titular del flujo".into());
        }
        let recibo = estado.and_then(|mut e| e.historial.pop())
            .filter(|r| r.revision_nueva == esperada && r.destino == t
                && Some(&r.traspaso_id) == t.traspaso_id.as_ref())
            .ok_or("El relevo no tiene un recibo vigente")?;
        Ok(Some(recibo))
    }

    fn vinculos_del_flujo(&self, def: &DefinicionFlujo) -> Vec<VinculoNodoVivo> {
        let hilos_vivos = self.hilos();
        let sesiones_trabajando: HashMap<String, (Option<u64>, Option<String>, bool)> = {
            let g = mutex(&self.estado);
            g.sesiones
                .iter()
                .map(|(sid, s)| {
                    let activo = s.turno.pregunta.is_some()
                        || s.turno.cierre.is_some()
                        || s.turno.compactando_desde.is_some()
                        || s.meta.estado == "trabajando";
                    (sid.clone(), (s.gen, s.chat_id.clone(), activo))
                })
                .collect()
        };
        let mut consultas_activas = HashSet::new();
        for c in self.consultas_abiertas() {
            if let Some(o) = c["origen"].as_str() {
                consultas_activas.insert(o.to_owned());
            }
            if let Some(d) = c["destino"].as_str() {
                consultas_activas.insert(d.to_owned());
            }
        }
        construir_vinculos_flujo(
            def,
            &hilos_vivos,
            &sesiones_trabajando,
            &consultas_activas,
            Some(&self.instancia_proceso),
        )
    }

    fn actividad_del_flujo(
        &self,
        def: &DefinicionFlujo,
        vinculos: &[VinculoNodoVivo],
    ) -> Result<(LecturaDiarioFlujo, Value), String> {
        let lectura = if self.diario_ilegible() {
            LecturaDiarioFlujo {
                disponible: false,
                ilegible: true,
                ..Default::default()
            }
        } else if let Some(d) = self.diario() {
            d.leer_carga(|w| {
                extraer_lectura_en_transaccion(
                    w,
                    &def.id,
                    vinculos,
                    Some(&self.instancia_proceso),
                )
            })?
        } else {
            let mut sin_db = LecturaDiarioFlujo::default();
            for v in vinculos {
                sin_db.explicacion_ausencia.push(json!({
                    "nodoId": v.nodo_id,
                    "rol": v.rol,
                    "chatId": v.chat_id,
                    "convId": v.conv_id,
                    "motivo": "sin_diario_activo",
                }));
            }
            sin_db
        };
        let dag_snap = self.instantanea_dag_corte(&def.id)?;
        Ok((lectura, dag_snap))
    }

    fn destino_tuvo_turnos_posteriores_en_bus(
        &self,
        destino: &TitularEncargo,
        desde_ms: u64,
    ) -> bool {
        let Some(hid) = destino.hilo_id.as_deref().filter(|s| !s.is_empty()) else {
            return false;
        };
        let (eventos, _) = self.bus.eventos_canal(&format!("hilo:{hid}"), 0);
        if eventos
            .iter()
            .any(|e| e.tipo == "turno_fin" && e.ts_ms >= desde_ms)
        {
            return true;
        }
        let g = mutex(&self.estado);
        g.sesiones.get(hid).is_some_and(|s| {
            (s.turno.pregunta.is_some() || s.turno.cierre.is_some())
                && s.meta.actualizado_ms >= desde_ms
        })
    }

    pub fn gestionar_traspaso_flujo(
        &self,
        datos: &Value,
        actor_hilo: Option<&str>,
    ) -> Result<Value, String> {
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        if self.esta_bloqueado() || self.detener.load(Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let accion = datos
            .get("accion")
            .and_then(Value::as_str)
            .unwrap_or("previsualizar")
            .trim();
        if !matches!(accion, "previsualizar" | "ejecutar" | "revertir" | "estado") {
            return Err(format!(
                "Acción inválida «{accion}» en traspaso_flujo (usa previsualizar, ejecutar, revertir o estado)."
            ));
        }
        let ref_flujo = datos
            .get("flujo_id")
            .or_else(|| datos.get("flujoId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Falta flujo_id.".to_owned())?;

        let actor_meta = match actor_hilo {
            Some(h) => Some(
                self.meta_hilo(h)
                    .ok_or_else(|| "[Seguridad] El hilo solicitante no está registrado.".to_owned())?,
            ),
            None => None,
        };

        let mut defs = self.definiciones_dag_activas();
        if let Some(def_in) = datos
            .get("definicion_flujo")
            .and_then(|v| serde_json::from_value::<DefinicionFlujo>(v.clone()).ok())
        {
            if !defs.iter().any(|d| d.id == def_in.id) {
                defs.push(def_in);
            }
        }
        let mut def = resolver_flujo_por_ref(&defs, ref_flujo)
            .cloned()
            .ok_or_else(|| format!("Flujo no encontrado: «{ref_flujo}»."))?;
        let id_limpio = validar_id_flujo(&def.id)?;
        def.id = id_limpio;
        sistema::aplicar_nombre_flujo_guardado(&self.base, &mut def);

        let mutadora = matches!(accion, "ejecutar" | "revertir");

        if !mutadora {
            let estado_flujo = self.asegurar_carga_traspasos_lectura(&def.id)?;

            let vinculos = self.vinculos_del_flujo(&def);
            let titular = titular_vigente_efectivo(&def, estado_flujo.as_ref(), &vinculos)?;
            autorizar_traspaso_flujo(&def, &titular, actor_meta.as_ref(), false)?;

            if accion == "estado" {
                let op_q = datos
                    .get("operacion_id")
                    .or_else(|| datos.get("operacionId"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty());
                return Ok(construir_respuesta_estado(
                    &def,
                    estado_flujo.as_ref(),
                    &titular,
                    op_q,
                ));
            }

            let (lectura, dag_snap) = self.actividad_del_flujo(&def, &vinculos)?;
            let foto = armar_foto_traspaso(
                &def,
                estado_flujo.as_ref(),
                &vinculos,
                lectura,
                dag_snap,
                datos,
                actor_meta.as_ref(),
                false,
            )?;
            return Ok(json!({
                "ok": true,
                "accion": "previsualizar",
                "sinEfectos": true,
                "flujoId": foto.flujo_id,
                "nombre": foto.nombre_flujo,
                "revisionTraspaso": foto.revision_traspaso,
                "titularActual": foto.origen,
                "corte": foto.corte,
                "tokenCorte": foto.token_corte,
                "aptoParaCorte": foto.apto_para_corte,
                "bloqueosCorte": foto.bloqueos_corte,
                "codigosBloqueo": foto.codigos_bloqueo,
                "candidatosLimpios": foto.candidatos_limpios,
                "paqueteTraspaso": foto.paquete,
            }));
        }

        let _guard_io = mutex(&self.traspaso_flujo.io);
        let (mut doc, dek) = self.cargar_documento_bajo_io()?;
        let vinculos = self.vinculos_del_flujo(&def);
        let respuesta = aplicar_traspaso(
            &mut doc, &def, datos, accion, actor_meta.as_ref(), &vinculos,
            || self.actividad_del_flujo(&def, &vinculos),
            |destino, corte| self.destino_tuvo_turnos_posteriores_en_bus(destino, corte),
        )?;
        if respuesta["aplicado"] != true || respuesta["idempotente"] == true {
            return Ok(respuesta);
        }
        self.persistir_documento_bajo_io(doc, &dek)?;

        #[cfg(test)]
        if self
            .traspaso_flujo
            .fallo_post_commit
            .swap(false, Ordering::SeqCst)
        {
            return Err(
                "FALLO_SIMULADO_POST_COMMIT: caída simulada tras commit durable antes de responder."
                    .into(),
            );
        }

        self.bus.emisor().emitir_valor(
            "fabrica_traspaso_flujo",
            json!({
                "flujoId": def.id,
                "tipo": respuesta["recibo"]["tipo"],
                "revisionTraspaso": respuesta["revisionTraspaso"],
                "titularActual": respuesta["titularActual"],
            }),
        );
        Ok(respuesta)
    }
}

fn aplicar_traspaso(
    doc: &mut DocumentoTraspasosFlujos,
    def: &DefinicionFlujo,
    datos: &Value,
    accion: &str,
    actor: Option<&MetaHilo>,
    vinculos: &[VinculoNodoVivo],
    leer_actividad: impl FnOnce() -> Result<(LecturaDiarioFlujo, Value), String>,
    actividad_posterior: impl FnOnce(&TitularEncargo, u64) -> bool,
) -> Result<Value, String> {
    let op_id = normalizar_uuid_operacion(
        datos
            .get("operacion_id")
            .or_else(|| datos.get("operacionId"))
            .and_then(Value::as_str),
    )?;

    if accion == "ejecutar" {
        let huella = huella_intencion_ejecutar(&def.id, datos);
        if let Some(previa) = doc
            .flujos
            .get(&def.id)
            .and_then(|e| e.operaciones_vistas.get(&op_id))
        {
            if previa.accion == "ejecutar" && previa.huella_intencion == huella {
                let titular_chk = titular_vigente_efectivo(
                    def,
                    doc.flujos.get(&def.id),
                    vinculos,
                )?;

                autorizar_traspaso_flujo(def, &titular_chk, actor, false)?;
                let mut resp = previa.resultado.clone();
                resp["idempotente"] = json!(true);
                return Ok(resp);
            }
            return Err(format!(
                "CONFLICTO_ID: operacion_id «{op_id}» ya fue utilizado con otra intención."
            ));
        }

        let estado_actual = doc.flujos.get(&def.id).cloned();
        let (lectura, dag_snap) = leer_actividad()?;
        let titular_actual =
            titular_vigente_efectivo(def, estado_actual.as_ref(), vinculos)?;
        autorizar_traspaso_flujo(def, &titular_actual, actor, true)?;

        let objetivo = datos
            .get("objetivo")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Falta objetivo no vacío para confirmar el traspaso.".to_owned())?
            .to_owned();

        let token_esperado = datos
            .get("token_corte")
            .or_else(|| datos.get("tokenCorte"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let rev_esperada = datos
            .get("corte_revision")
            .or_else(|| datos.get("corteRevision"))
            .or_else(|| datos.get("revision_esperada"))
            .or_else(|| datos.get("revisionEsperada"))
            .and_then(Value::as_u64);
        if token_esperado.is_none() {
            return Err(
                "Falta token_corte de la vista previa para validar el estado completo."
                    .into(),
            );
        }

        let foto = armar_foto_traspaso(
            def,
            estado_actual.as_ref(),
            vinculos,
            lectura,
            dag_snap,
            datos,
            actor,
            true,
        )?;

        if let Some(r_esp) = rev_esperada {
            if r_esp != foto.revision_traspaso {
                return Err(format!(
                    "CONFLICTO_REV: la revisión del flujo cambió (esperada {r_esp}, actual {}). Vuelve a previsualizar.",
                    foto.revision_traspaso
                ));
            }
        }
        if let Some(tok_esp) = token_esperado {
            if tok_esp != foto.token_corte {
                return Err(format!(
                    "CONFLICTO_REV: la instantánea del flujo cambió respecto a token_corte (revisión actual {}). Recaptura la vista previa.",
                    foto.revision_traspaso
                ));
            }
        }

        if !foto.apto_para_corte || !foto.bloqueos_corte.is_empty() {
            return Ok(json!({
                "ok": true,
                "accion": "ejecutar",
                "aplicado": false,
                "idempotente": false,
                "estadoCorte": "corte_pendiente",
                "aptoParaCorte": false,
                "flujoId": foto.flujo_id,
                "revisionTraspaso": foto.revision_traspaso,
                "titularActual": foto.origen,
                "bloqueosCorte": foto.bloqueos_corte,
                "codigosBloqueo": foto.codigos_bloqueo,
                "corte": foto.corte,
                "paqueteTraspaso": foto.paquete,
            }));
        }

        let mut destino = foto
            .destino_titular_listo
            .ok_or_else(|| "Destino de traspaso no disponible.".to_owned())?;
        let ahora = ahora_ms();
        let rev_anterior = foto.revision_traspaso;
        let rev_nueva = rev_anterior
            .checked_add(1)
            .ok_or_else(|| "Desbordamiento de revisión de traspaso.".to_owned())?;
        let traspaso_id = format!(
            "trp-{rev_nueva}-{}",
            sha256_prefijo(format!("{}|{op_id}|{ahora}", def.id).as_bytes(), 16)
        );
        destino.desde_revision = rev_nueva;
        destino.traspaso_id = Some(traspaso_id.clone());
        destino.actualizado_ms = ahora;

        let recibo = ReciboTraspaso {
            traspaso_id: traspaso_id.clone(),
            operacion_id: op_id.clone(),
            tipo: "corte".into(),
            revision_anterior: rev_anterior,
            revision_nueva: rev_nueva,
            origen: foto.origen.clone(),
            destino: destino.clone(),
            objetivo,
            base_git: foto.base_git,
            corte_diario: CorteDiarioRecibo {
                disponible: foto.lectura_diario.disponible,
                instancia: foto.lectura_diario.instancia,
                hasta_seq: foto.lectura_diario.hasta_seq,
            },
            token_corte: foto.token_corte,
            paquete: foto.paquete,
            creado_ms: ahora,
            revertido_por: None,
            revierte_a: None,
        };

        let respuesta = json!({
            "ok": true,
            "accion": "ejecutar",
            "aplicado": true,
            "idempotente": false,
            "estadoCorte": "confirmado",
            "flujoId": def.id,
            "traspasoId": traspaso_id,
            "operacionId": op_id,
            "revisionAnterior": rev_anterior,
            "revisionTraspaso": rev_nueva,
            "titularAnterior": foto.origen,
            "titularActual": destino,
            "recibo": recibo,
        });

        let entrada_flujo =
            doc.flujos
                .entry(def.id.clone())
                .or_insert_with(|| EstadoTraspasoFlujo {
                    flujo_id: def.id.clone(),
                    ..Default::default()
                });
        entrada_flujo.revision_traspaso = rev_nueva;
        entrada_flujo.titular_actual = Some(recibo.destino.clone());
        entrada_flujo.historial.push(recibo);
        entrada_flujo.operaciones_vistas.insert(
            op_id.clone(),
            OperacionTraspasoVista {
                operacion_id: op_id,
                accion: "ejecutar".into(),
                huella_intencion: huella,
                resultado: respuesta.clone(),
                ts_ms: ahora,
            },
        );
        podar_estado_flujo(entrada_flujo);
        return Ok(respuesta);
    }

    let traspaso_id_req = datos
        .get("traspaso_id")
        .or_else(|| datos.get("traspasoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Falta traspaso_id del corte a revertir.".to_owned())?
        .to_owned();
    let rev_esperada = datos
        .get("revision_esperada")
        .or_else(|| datos.get("revisionEsperada"))
        .or_else(|| datos.get("corte_revision"))
        .or_else(|| datos.get("corteRevision"))
        .and_then(Value::as_u64)
        .ok_or_else(|| "Falta revision_esperada para revertir el traspaso.".to_owned())?;
    let ruta_dev_opt = datos
        .get("ruta_devoluciones")
        .or_else(|| datos.get("rutaDevoluciones"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let huella =
        huella_intencion_revertir(&def.id, &traspaso_id_req, rev_esperada, ruta_dev_opt);
    if let Some(previa) = doc
        .flujos
        .get(&def.id)
        .and_then(|e| e.operaciones_vistas.get(&op_id))
    {
        if previa.accion == "revertir" && previa.huella_intencion == huella {
            let titular_chk =
                titular_vigente_efectivo(def, doc.flujos.get(&def.id), vinculos)?;
            autorizar_traspaso_flujo(def, &titular_chk, actor, false)?;
            let mut resp = previa.resultado.clone();
            resp["idempotente"] = json!(true);
            return Ok(resp);
        }
        return Err(format!(
            "CONFLICTO_ID: operacion_id «{op_id}» ya fue utilizado con otra intención."
        ));
    }

    let estado_actual = doc.flujos.get(&def.id).cloned().ok_or_else(|| {
        format!(
            "CONFLICTO_REV: el flujo «{}» no tiene cortes confirmados para revertir.",
            def.id
        )
    })?;
    let (lectura, dag_snap) = leer_actividad()?;
    let titular_actual =
        titular_vigente_efectivo(def, Some(&estado_actual), vinculos)?;
    autorizar_traspaso_flujo(def, &titular_actual, actor, true)?;

    if estado_actual.revision_traspaso != rev_esperada {
        return Err(format!(
            "CONFLICTO_REV: revisión vigente {} distinta de revision_esperada {rev_esperada}.",
            estado_actual.revision_traspaso
        ));
    }

    let idx_corte = estado_actual
        .historial
        .iter()
        .rposition(|r| r.traspaso_id == traspaso_id_req)
        .ok_or_else(|| format!("No existe el traspaso «{traspaso_id_req}» en el flujo."))?;
    let corte_orig = estado_actual.historial[idx_corte].clone();
    if corte_orig.tipo != "corte" {
        return Err(format!(
            "El recibo «{traspaso_id_req}» no es un corte reversible (tipo: {}).",
            corte_orig.tipo
        ));
    }
    if corte_orig.revertido_por.is_some() {
        return Err(format!(
            "CONFLICTO_REV: el traspaso «{traspaso_id_req}» ya fue revertido."
        ));
    }
    if corte_orig.revision_nueva != estado_actual.revision_traspaso {
        return Err(format!(
            "CONFLICTO_REV: sólo puede revertirse el corte vigente (revisión {} vs {}).",
            corte_orig.revision_nueva, estado_actual.revision_traspaso
        ));
    }

    let cwd_flujo = if !def.cwd.trim().is_empty() {
        def.cwd.trim().to_owned()
    } else {
        titular_actual.cwd.trim().to_owned()
    };
    let base_git = flujos_v2::inspeccionar_base_git(Path::new(&cwd_flujo));
    let raices_permitidas = raices_permitidas_flujo(&cwd_flujo, base_git.raiz_repo.as_deref());
    if let Some(ruta_dev) = ruta_dev_opt {
        let canon = resolver_archivo_confinado(&cwd_flujo, &raices_permitidas, ruta_dev)?;
        let raw = fs::read_to_string(&canon)
            .map_err(|e| format!("No se pudo leer ruta_devoluciones: {e}"))?;
        let dev = evaluar_devoluciones_tsv(&raw, Some(ruta_dev.to_owned()));
        if !dev.valido || dev.compuerta_tercer_regreso_abierta {
            return Err(
                "COMPUERTA_TERCER_REGRESO: la compuerta de tercer regreso está abierta o el registro es inválido."
                    .into(),
            );
        }
    } else if let Some(tsv_inline) = datos
        .get("devoluciones_tsv")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let dev = evaluar_devoluciones_tsv(tsv_inline, Some("inline".into()));
        if !dev.valido || dev.compuerta_tercer_regreso_abierta {
            return Err(
                "COMPUERTA_TERCER_REGRESO: la compuerta de tercer regreso está abierta."
                    .into(),
            );
        }
    }

    if lectura.ilegible {
        return Err(
            "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: diario ilegible; no se puede descartar actividad posterior."
                .into(),
        );
    }
    let vinc_dest = vinculos
        .iter()
        .find(|v| es_mismo_titular_y_vinculo(&corte_orig.destino, v));
    if vinc_dest.is_some_and(|v| v.turno_activo_memoria || v.consulta_activa_memoria) {
        return Err(
            "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: el nuevo orquestador tiene un turno o consulta activa."
                .into(),
        );
    }
    if let Some(v_dest) = vinc_dest {
        let k_dest = clave_vinculo(&v_dest.nodo_id);
        if let Some(act) = lectura.actividad_por_clave.get(&k_dest) {
            if act.en_curso > 0 || act.pendientes > 0 || act.inciertos > 0 {
                return Err(
                    "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: el nuevo orquestador tiene operaciones en curso, pendientes o inciertas."
                        .into(),
                );
            }
            if act.turnos_totales > 0
                || (corte_orig.corte_diario.disponible
                    && act.max_seq_observado > corte_orig.corte_diario.hasta_seq)
                || act.max_ts_observado >= corte_orig.creado_ms
            {
                return Err(
                    "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: el nuevo orquestador registró actividad en el diario tras el corte."
                        .into(),
                );
            }
        }
    }
    if actividad_posterior(
        &corte_orig.destino,
        corte_orig.creado_ms,
    ) {
        return Err(
            "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: el nuevo orquestador ejecutó turnos posteriores al corte."
                .into(),
        );
    }
    let corridas_vivas = dag_snap["corridasVivas"].as_array().map_or(0, Vec::len);
    let pasantes_activos = dag_snap["colaPasantes"]["enCurso"].as_u64().unwrap_or(0)
        + dag_snap["colaPasantes"]["totalPendientes"]
            .as_u64()
            .unwrap_or(0);
    let corrida_post = dag_snap["ultimoTsCorridaMs"]
        .as_u64()
        .is_some_and(|ts| ts >= corte_orig.creado_ms);
    let pasante_post = dag_snap["colaPasantes"]["roles"].as_array().into_iter().flatten()
        .any(|r| r["ultimos"][0]["finMs"].as_u64().is_some_and(|ts| ts >= corte_orig.creado_ms));
    if corridas_vivas > 0 || pasantes_activos > 0 || corrida_post || pasante_post {
        return Err(
            "REVERSION_INVALIDADA_POR_ACTIVIDAD_POSTERIOR: hay corridas DAG o pasantes posteriores al corte."
                .into(),
        );
    }

    let ahora = ahora_ms();
    let rev_anterior = estado_actual.revision_traspaso;
    let rev_nueva = rev_anterior
        .checked_add(1)
        .ok_or_else(|| "Desbordamiento de revisión de traspaso.".to_owned())?;
    let rev_id = format!(
        "rev-{rev_nueva}-{}",
        sha256_prefijo(format!("{}|{op_id}|{ahora}", def.id).as_bytes(), 16)
    );
    let mut restaurado = corte_orig.origen.clone();
    restaurado.desde_revision = rev_nueva;
    restaurado.traspaso_id = Some(rev_id.clone());
    restaurado.actualizado_ms = ahora;

    let recibo_rev = ReciboTraspaso {
        traspaso_id: rev_id.clone(),
        operacion_id: op_id.clone(),
        tipo: "reversion".into(),
        revision_anterior: rev_anterior,
        revision_nueva: rev_nueva,
        origen: corte_orig.destino.clone(),
        destino: restaurado.clone(),
        objetivo: format!("Reversión explícita de {}", corte_orig.traspaso_id),
        base_git,
        corte_diario: CorteDiarioRecibo {
            disponible: lectura.disponible,
            instancia: lectura.instancia,
            hasta_seq: lectura.hasta_seq,
        },
        token_corte: corte_orig.token_corte.clone(),
        paquete: json!({
            "revierteTraspasoId": corte_orig.traspaso_id,
            "revisionRestauradaDesde": corte_orig.revision_anterior,
        }),
        creado_ms: ahora,
        revertido_por: None,
        revierte_a: Some(corte_orig.traspaso_id.clone()),
    };

    let respuesta = json!({
        "ok": true,
        "accion": "revertir",
        "aplicado": true,
        "idempotente": false,
        "estadoCorte": "revertido",
        "flujoId": def.id,
        "traspasoId": rev_id,
        "revierteTraspasoId": corte_orig.traspaso_id,
        "operacionId": op_id,
        "revisionAnterior": rev_anterior,
        "revisionTraspaso": rev_nueva,
        "titularAnterior": corte_orig.destino,
        "titularActual": restaurado,
        "recibo": recibo_rev,
    });

    let entrada_flujo = doc
        .flujos
        .get_mut(&def.id)
        .expect("flujo verificado en documento");
    entrada_flujo.historial[idx_corte].revertido_por = Some(rev_id);
    entrada_flujo.revision_traspaso = rev_nueva;
    entrada_flujo.titular_actual = Some(recibo_rev.destino.clone());
    entrada_flujo.historial.push(recibo_rev);
    entrada_flujo.operaciones_vistas.insert(
        op_id.clone(),
        OperacionTraspasoVista {
            operacion_id: op_id,
            accion: "revertir".into(),
            huella_intencion: huella,
            resultado: respuesta.clone(),
            ts_ms: ahora,
        },
    );
    podar_estado_flujo(entrada_flujo);
    Ok(respuesta)
}

static CERROJO_LOCAL_TRASPASO: Mutex<()> = Mutex::new(());

fn leer_documento_traspasos_local(
    base: &Path,
    auth: Option<&MotorAuth>,
) -> Result<Option<DocumentoTraspasosFlujos>, String> {
    if let Some(a) = auth {
        a.requerir_desbloqueo()?;
    } else if sistema::modo_protegido_para_guardar(base).unwrap_or(false) {
        return Err("DAEMON_LOCKED".into());
    }
    let ruta = ruta_traspasos_enc(base);
    let crudo = match fs::read(&ruta) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("No se pudo leer fabrica_traspasos.enc: {e}")),
    };
    let plano = match auth {
        Some(a) if es_sobre_scratch(&crudo) => Zeroizing::new(
            a.abrir_scratch(AAD_TRASPASOS_FLUJO, &crudo).map_err(|e| {
                format!("INTEGRIDAD_TRASPASO_CORRUPTA: fallo autenticando fabrica_traspasos.enc: {e}")
            })?,
        ),
        None if es_sobre_scratch(&crudo) => Zeroizing::new(
            super::super::auth::abrir_scratch_si_cifrado(AAD_TRASPASOS_FLUJO, &crudo).map_err(|e| {
                format!("INTEGRIDAD_TRASPASO_CORRUPTA: fallo autenticando fabrica_traspasos.enc: {e}")
            })?,
        ),
        Some(a) if a.estado_ui().modo_auth != "silencioso" => {
            return Err(
                "INTEGRIDAD_TRASPASO_CORRUPTA: fabrica_traspasos.enc carece de sobre AEAD válido."
                    .into(),
            );
        }
        _ => Zeroizing::new(crudo),
    };
    serde_json::from_slice::<DocumentoTraspasosFlujos>(&plano)
        .map(Some)
        .map_err(|e| {
            format!("INTEGRIDAD_TRASPASO_CORRUPTA: JSON inválido en fabrica_traspasos.enc: {e}")
        })
}

fn sellar_documento_traspasos_local(
    doc: &DocumentoTraspasosFlujos,
    auth: Option<&MotorAuth>,
) -> Result<Vec<u8>, String> {
    let plano = Zeroizing::new(
        serde_json::to_vec(doc).map_err(|e| format!("Error serializando traspasos: {e}"))?,
    );
    match auth {
        Some(a) => a.cifrar_scratch(AAD_TRASPASOS_FLUJO, &plano),
        None => super::super::auth::cifrar_scratch_si_protegido(AAD_TRASPASOS_FLUJO, &plano),
    }
}

pub(super) fn titular_confirmado(
    flujo: &str,
    estado: Option<&EstadoTraspasoFlujo>,
) -> Result<Option<TitularEncargo>, String> {
    let Some(e) = estado else { return Ok(None) };
    validar_titular(flujo, e.revision_traspaso, e.titular_actual.clone())
}

fn validar_titular(flujo: &str, rev: u64, titular: Option<TitularEncargo>) -> Result<Option<TitularEncargo>, String> {
    if rev == 0 && titular.is_none() { return Ok(None); }
    let t = titular.filter(|t| t.flujo_id == flujo && t.desde_revision == rev
        && !t.nodo_id.is_empty() && !t.rol.is_empty()).ok_or("Titular de relevo no verificable")?;
    Ok((rev > 0).then_some(t))
}

pub(crate) fn titular_autorizado_flujo(
    base: &Path,
    flujo_id: &str,
    auth: Option<&MotorAuth>,
) -> Result<Option<TitularEncargo>, String> {
    if super::daemon_propietario() {
        let resp = super::enviar_comando_privilegiado(
            &super::ruta_socket_daemon(),
            &json!({
                "accion": "fabrica_traspaso_flujo",
                "datos": { "flujo_id": flujo_id, "accion": "estado" }
            }),
        )?;
        if resp["ok"] != true || resp["flujoId"] != flujo_id {
            return Err("No se pudo verificar el relevo en el daemon".into());
        }
        let rev = resp["revisionTraspaso"].as_u64().ok_or("Falta revisión de relevo")?;
        let t = serde_json::from_value(resp["titularActual"].clone()).map_err(|e| e.to_string())?;
        return validar_titular(flujo_id, rev, Some(t));
    }
    let doc = leer_documento_traspasos_local(base, auth)?;
    titular_confirmado(flujo_id, doc.as_ref().and_then(|d| d.flujos.get(flujo_id)))
}

pub(crate) fn nodo_orquestador_de_titular(def: &DefinicionFlujo, titular: &TitularEncargo) -> Option<NodoDag> {
    if def.id != titular.flujo_id { return None; }
    let mut nodos = def.nodos.iter().filter(|n| n.id == titular.nodo_id && n.clave() == titular.rol);
    let nodo = nodos.next()?;
    nodos.next().is_none().then(|| nodo.clone())
}

fn inspeccionar_diario_local_solo_lectura(
    base: &Path,
    ruta_db: &Path,
    flujo_id: &str,
    vinculos: &[VinculoNodoVivo],
    auth: Option<&MotorAuth>,
) -> LecturaDiarioFlujo {
    let ruta_wal = base.join("run/diario.v1.db-wal");
    if !ruta_db.is_file() && !ruta_wal.is_file() {
        let mut vacia = LecturaDiarioFlujo::default();
        for v in vinculos {
            vacia.explicacion_ausencia.push(json!({
                "nodoId": v.nodo_id,
                "rol": v.rol,
                "chatId": v.chat_id,
                "convId": v.conv_id,
                "motivo": "sin_diario_activo",
            }));
        }
        return vacia;
    }
    if !ruta_db.is_file() {
        return LecturaDiarioFlujo {
            disponible: true,
            ilegible: true,
            ..Default::default()
        };
    }

    let marcar_ilegible = || LecturaDiarioFlujo {
        disponible: true,
        ilegible: true,
        ..Default::default()
    };

    super::diario::Diario::inspeccionar(ruta_db, auth, |w| {
        extraer_lectura_en_transaccion(w, flujo_id, vinculos, None)
    }).unwrap_or_else(|_| marcar_ilegible())
}

fn inspeccionar_dag_local_solo_lectura(
    base: &Path,
    flujo_id: &str,
    cola_pasantes: Value,
    auth: Option<&MotorAuth>,
) -> Value {
    let ruta_hist = base.join("run/dag").join(format!("{flujo_id}.jsonl"));
    let mut historicas = if ruta_hist.is_file() {
        let aad = format!("daemon-dag:{flujo_id}");
        leer_corridas_en(&ruta_hist, |bytes| match auth {
            Some(a) if es_sobre_scratch(bytes) => a.abrir_scratch(&aad, bytes),
            None if es_sobre_scratch(bytes) => super::super::auth::abrir_scratch_si_cifrado(&aad, bytes),
            _ => Ok(bytes.to_vec()),
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    historicas.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64().unwrap_or(0)));
    let total_historicas = historicas.len();
    let ultimo_ts = historicas.first().and_then(|r| r["ts"].as_u64());
    let ultimo_estado = historicas.first().and_then(|r| {
        r["estado"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                r["ok"].as_bool().map(|ok| {
                    if ok {
                        "terminada".to_owned()
                    } else {
                        "fallida".to_owned()
                    }
                })
            })
    });
    historicas.truncate(10);
    json!({
        "corridasVivas": [],
        "corridasRespaldoEnMemoria": [],
        "totalHistoricasEnDisco": total_historicas,
        "ultimoTsCorridaMs": ultimo_ts,
        "ultimoEstadoCorrida": ultimo_estado,
        "ultimasHistoricas": historicas,
        "colaPasantes": cola_pasantes,
    })
}

pub(crate) fn resolver_local_sin_daemon(
    base: &Path,
    datos: &Value,
    actor: Option<&MetaHilo>,
    defs: &[DefinicionFlujo],
    hilos_vivos: &[MetaHilo],
    cola_pasantes_fn: Option<&dyn Fn(&str) -> Value>,
    auth: Option<&MotorAuth>,
) -> Result<Value, String> {
    let accion = datos
        .get("accion")
        .and_then(Value::as_str)
        .unwrap_or("previsualizar")
        .trim();
    if !matches!(accion, "previsualizar" | "ejecutar" | "revertir" | "estado") {
        return Err(format!(
            "Acción inválida «{accion}» en traspaso_flujo (usa previsualizar, ejecutar, revertir o estado)."
        ));
    }
    let ref_flujo = datos
        .get("flujo_id")
        .or_else(|| datos.get("flujoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Falta flujo_id.".to_owned())?;
    let mut def = resolver_flujo_por_ref(defs, ref_flujo)
        .cloned()
        .ok_or_else(|| format!("Flujo no encontrado: «{ref_flujo}»."))?;
    def.id = validar_id_flujo(&def.id)?;
    sistema::aplicar_nombre_flujo_guardado(base, &mut def);

    let _guard = mutex(&CERROJO_LOCAL_TRASPASO);
    let doc_opt = leer_documento_traspasos_local(base, auth)?;
    let estado_flujo = doc_opt
        .as_ref()
        .and_then(|d| d.flujos.get(&def.id))
        .cloned();

    let vinculos = construir_vinculos_flujo(
        &def,
        hilos_vivos,
        &HashMap::new(),
        &HashSet::new(),
        None,
    );
    let titular = titular_vigente_efectivo(&def, estado_flujo.as_ref(), &vinculos)?;
    let mutadora = matches!(accion, "ejecutar" | "revertir");
    autorizar_traspaso_flujo(&def, &titular, actor, mutadora)?;

    if accion == "estado" {
        let op_q = datos
            .get("operacion_id")
            .or_else(|| datos.get("operacionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        return Ok(construir_respuesta_estado(
            &def,
            estado_flujo.as_ref(),
            &titular,
            op_q,
        ));
    }

    let ruta_diario_db = base.join("run/diario.v1.db");
    let lectura =
        inspeccionar_diario_local_solo_lectura(base, &ruta_diario_db, &def.id, &vinculos, auth);
    let cola_pasantes = cola_pasantes_fn
        .map(|f| f(&def.id))
        .unwrap_or_else(|| json!({"flujoId": def.id, "pendientes": {}, "enCurso": 0, "totalPendientes": 0, "pausada": false}));
    let dag_snap = inspeccionar_dag_local_solo_lectura(base, &def.id, cola_pasantes, auth);

    if accion == "previsualizar" {
        let foto = armar_foto_traspaso(
            &def,
            estado_flujo.as_ref(),
            &vinculos,
            lectura,
            dag_snap,
            datos,
            actor,
            false,
        )?;
        return Ok(json!({
            "ok": true,
            "accion": "previsualizar",
            "sinEfectos": true,
            "flujoId": foto.flujo_id,
            "nombre": foto.nombre_flujo,
            "revisionTraspaso": foto.revision_traspaso,
            "titularActual": foto.origen,
            "corte": foto.corte,
            "tokenCorte": foto.token_corte,
            "aptoParaCorte": foto.apto_para_corte,
            "bloqueosCorte": foto.bloqueos_corte,
            "codigosBloqueo": foto.codigos_bloqueo,
            "candidatosLimpios": foto.candidatos_limpios,
            "paqueteTraspaso": foto.paquete,
        }));
    }

    let mut doc = doc_opt.unwrap_or_default();
    let respuesta = aplicar_traspaso(
        &mut doc, &def, datos, accion, actor, &vinculos,
        || Ok((lectura, dag_snap)), |_, _| false,
    )?;
    if respuesta["aplicado"] == true && respuesta["idempotente"] != true {
        let run_dir = carpeta_run_privada(base)?;
        let cifrado = sellar_documento_traspasos_local(&doc, auth)?;
        escribir_atomico_0600_fsync(&run_dir.join(ARCHIVO_TRASPASOS_ENC), &cifrado)?;
    }
    Ok(respuesta)
}
