//! Telemetría 100 % local: turnos, relevos y consumo.

#![forbid(unsafe_code)]

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};

use super::sistema;
mod recursos;
pub(crate) mod operativa;
pub(super) use recursos::admite_operaciones;
mod mantenimiento;
mod diagnostico;
pub use diagnostico::Medicion;

const CAPACIDAD_CANAL: usize = 2048;
const LOTE_MAX_EVENTOS: usize = 128;
const INTERVALO_FLUSH_MS: u64 = 500;
const RETENCION_DIAS_DEFAULT: u32 = 60;
const ESPERA_SQLITE: Duration = Duration::from_millis(3500);

fn ahora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn es_char_token(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn es_char_b64url(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '+' | '/')
}

fn parece_jwt(tok: &str) -> bool {
    if !tok.starts_with("eyJ") || tok.len() < 36 {
        return false;
    }
    let partes: Vec<&str> = tok.split('.').collect();
    partes.len() == 3
        && partes[0].len() >= 10
        && partes[1].len() >= 10
        && partes[2].len() >= 8
        && partes
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
}

fn redactar_bloques_pem(entrada: &str) -> String {
    let mut actual = entrada.to_owned();
    let mut cursor = 0usize;
    while cursor < actual.len() {
        let Some(rel) = actual[cursor..].find("-----BEGIN ") else {
            break;
        };
        let ini = cursor + rel;
        let resto = &actual[ini..];
        let cab_fin = resto.find("-----").map(|idx| idx + 5).unwrap_or(11);
        let resto_cab = &resto[cab_fin..];
        let es_privada = match resto_cab.find("-----") {
            Some(pos) => {
                let etiqueta = &resto_cab[..pos];
                etiqueta.contains("PRIVATE KEY")
                    || etiqueta.contains("OPENSSH PRIVATE KEY")
                    || etiqueta.contains("SECRET")
            }
            None => false,
        };
        if !es_privada {
            cursor = ini + 11;
            continue;
        }
        if let Some(pos_end) = resto.find("-----END ") {
            let tras_end = &resto[pos_end + 9..];
            let cierre = tras_end
                .find("-----")
                .map(|p| ini + pos_end + 9 + p + 5)
                .unwrap_or(actual.len());
            actual.replace_range(ini..cierre, "[REDACTED_PRIVATE_KEY]");
            cursor = ini + "[REDACTED_PRIVATE_KEY]".len();
        } else {
            actual.replace_range(ini..actual.len(), "[REDACTED_PRIVATE_KEY]");
            break;
        }
    }
    actual
}

fn redactar_credenciales_url(entrada: &str) -> String {
    let mut out = String::with_capacity(entrada.len());
    let mut rest = entrada;
    while let Some(pos) = rest.find("://") {
        out.push_str(&rest[..pos + 3]);
        rest = &rest[pos + 3..];
        let fin_autoridad = rest
            .find(['/', '?', '#', ' ', '\n', '\r', '\t', '"', '\''])
            .unwrap_or(rest.len());
        let autoridad = &rest[..fin_autoridad];
        if let Some(at_pos) = autoridad.rfind('@') {
            let userinfo = &autoridad[..at_pos];
            if !userinfo.is_empty() && !userinfo.contains('[') {
                out.push_str("[REDACTED_AUTH]@");
                out.push_str(&autoridad[at_pos + 1..]);
                rest = &rest[fin_autoridad..];
                continue;
            }
        }
        out.push_str(autoridad);
        rest = &rest[fin_autoridad..];
    }
    out.push_str(rest);
    out
}

fn redactar_parametros_k_pq(entrada: &str) -> String {
    let mut out = String::with_capacity(entrada.len());
    let chars: Vec<char> = entrada.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if matches!(chars[i], '#' | '&' | '?')
            && i + 2 < n
            && (chars[i + 1] == 'k' || chars[i + 1] == 'K')
            && chars[i + 2] == '='
        {
            let sep = chars[i];
            let mut j = i + 3;
            while j < n && es_char_b64url(chars[j]) {
                j += 1;
            }
            if j - (i + 3) >= 16 {
                out.push(sep);
                out.push_str("k=[REDACTED_PQ_KEY]");
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn redactar_bearer_y_asignaciones(entrada: &str) -> String {
    const CLAVES_SENSIBLES: &[&str] = &[
        "anthropic_api_key",
        "openai_api_key",
        "gemini_api_key",
        "google_api_key",
        "api_key",
        "apikey",
        "access_token",
        "refresh_token",
        "client_secret",
        "webhook_secret",
        "wh_secret",
        "sala_token",
        "gestor_sala_token",
        "password",
        "passwd",
        "secret",
        "token",
        "private_key",
        "clave_maestra",
        "kit_recuperacion",
        "dek",
        "kit",
        "secreto",
        "llave",
        "llave_enlace",
        "secret_key",
        "access_key",
        "cookie",
        "set_cookie",
        "x_api_key",
        "sig",
        "signature",
        "contraseña",
        "contrasena",
        "pwd",
        "passphrase",
        "pgpassword",
    ];

    let frontera_previa = |pos: usize| entrada[..pos].chars().next_back().is_none_or(|p| !p.is_alphanumeric());

    let mut out = String::with_capacity(entrada.len());
    let bytes = entrada.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        for esquema in ["Bearer ", "bearer ", "Basic ", "basic "] {
            let eb = esquema.as_bytes();
            if i + eb.len() < n && &bytes[i..i + eb.len()] == eb {
                if frontera_previa(i) {
                    let mut j = i + eb.len();
                    while j < n && bytes[j] == b' ' {
                        j += 1;
                    }
                    let ini_val = j;
                    while j < n && !matches!(bytes[j], b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}') {
                        j += 1;
                    }
                    if j - ini_val >= 8 && &entrada[ini_val..j] != "[REDACTED_TOKEN]" {
                        out.push_str(esquema.trim_end());
                        out.push_str(" [REDACTED_TOKEN]");
                        i = j;
                        break;
                    }
                }
            }
        }
        if i >= n {
            break;
        }

        let c = entrada[i..].chars().next().unwrap_or('\0');
        if c.is_alphabetic() || c == '_' {
            let mut fin_id = i;
            for (off, ch) in entrada[i..].char_indices() {
                if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                    fin_id = i + off + ch.len_utf8();
                } else {
                    break;
                }
            }
            if frontera_previa(i) {
                let mut kpos = fin_id;
                if kpos < n && (bytes[kpos] == b'"' || bytes[kpos] == b'\'') {
                    kpos += 1;
                }
                while kpos < n && (bytes[kpos] == b' ' || bytes[kpos] == b'\t') {
                    kpos += 1;
                }
                if kpos < n && matches!(bytes[kpos], b'=' | b':') && {
                    let ident = &entrada[i..fin_id];

                    clave_sensible(ident, CLAVES_SENSIBLES)
                        || coincide_clave(&ident.to_lowercase().replace('-', "_"), CLAVES_SENSIBLES)
                } {
                    let sep_end = kpos + 1;
                    let mut vpos = sep_end;
                    while vpos < n && (bytes[vpos] == b' ' || bytes[vpos] == b'\t') {
                        vpos += 1;
                    }
                    let comilla = if vpos < n && (bytes[vpos] == b'"' || bytes[vpos] == b'\'') {
                        let q = bytes[vpos];
                        vpos += 1;
                        Some(q)
                    } else {
                        None
                    };
                    let val_ini = vpos;
                    if let Some(q) = comilla {
                        while vpos < n && bytes[vpos] != q && bytes[vpos] != b'\n' {
                            if bytes[vpos] == b'\\' && vpos + 1 < n {
                                vpos += 2;
                            } else {
                                vpos += 1;
                            }
                        }
                    } else {
                        while vpos < n
                            && !matches!(
                                bytes[vpos],
                                b' ' | b'\n' | b'\r' | b'\t' | b',' | b';' | b'&' | b')' | b'}' | b']'
                            )
                        {
                            vpos += 1;
                        }
                    }
                    let val = &entrada[val_ini..vpos];
                    if val.len() >= 6 && !val.starts_with("[REDACTED") && val != "null" && val != "false" && val != "true" {
                        out.push_str(&entrada[i..val_ini]);
                        out.push_str("[REDACTED_SECRET]");
                        if let Some(q) = comilla {
                            if vpos < n && bytes[vpos] == q {
                                out.push(q as char);
                                vpos += 1;
                            }
                        }
                        i = vpos;
                        continue;
                    }
                }
            }
        }

        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn clasificar_prefijo_secreto(tok: &str) -> Option<&'static str> {
    if (tok.starts_with("sk-ant-") || tok.starts_with("sk-proj-") || tok.starts_with("sk-live-") || tok.starts_with("sk-"))
        && tok.len() >= 20
        && tok[3..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Some("[REDACTED_SK]");
    }
    if (tok.starts_with("ghp_")
        || tok.starts_with("gho_")
        || tok.starts_with("ghu_")
        || tok.starts_with("ghs_")
        || tok.starts_with("ghr_")
        || tok.starts_with("github_pat_")
        || tok.starts_with("glpat-"))
        && tok.len() >= 20
    {
        return Some("[REDACTED_FORGE_TOKEN]");
    }
    if tok.starts_with("AIza") && tok.len() >= 28 {
        return Some("[REDACTED_CLOUD_KEY]");
    }
    if (tok.starts_with("AKIA") || tok.starts_with("ASIA"))
        && tok.len() == 20
        && tok.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Some("[REDACTED_CLOUD_KEY]");
    }
    if (tok.starts_with("xoxb-")
        || tok.starts_with("xoxp-")
        || tok.starts_with("xoxa-")
        || tok.starts_with("xoxr-")
        || tok.starts_with("xoxs-"))
        && tok.len() >= 20
    {
        return Some("[REDACTED_SLACK_TOKEN]");
    }
    if parece_jwt(tok) {
        return Some("[REDACTED_JWT]");
    }
    None
}

pub fn sanitizar_texto_telemetria(entrada: &str) -> String {
    if entrada.is_empty() {
        return String::new();
    }
    let paso1 = redactar_bloques_pem(entrada);
    let paso2 = redactar_credenciales_url(&paso1);
    let paso3 = redactar_parametros_k_pq(&paso2);
    let paso4 = redactar_bearer_y_asignaciones(&paso3);

    let mut out = String::with_capacity(paso4.len());
    let chars: Vec<char> = paso4.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if es_char_token(chars[i]) {
            let ini = i;
            while i < n && es_char_token(chars[i]) {
                i += 1;
            }
            let tok: String = chars[ini..i].iter().collect();
            let limpio = tok.trim_end_matches('.');
            let puntos_finales = &tok[limpio.len()..];
            if let Some(reemplazo) = clasificar_prefijo_secreto(limpio) {
                out.push_str(reemplazo);
                out.push_str(puntos_finales);
            } else {
                out.push_str(&tok);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

pub(crate) fn clave_a_snake_case(k: &str) -> String {
    normalizar_clave(k, false)
}

fn coincide_clave(ident: &str, claves: &[&str]) -> bool {
    claves.iter().any(|&clave| {
        ident == clave || ident.strip_suffix(clave).is_some_and(|prefijo| prefijo.ends_with('_'))
    })
}

fn clave_sensible(k: &str, claves: &[&str]) -> bool {
    coincide_clave(&clave_a_snake_case(k), claves)
        || (k.as_bytes().windows(2).any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase())
            && coincide_clave(&normalizar_clave(k, true), claves))
}

fn normalizar_clave(k: &str, separar_siglas: bool) -> String {
    let mut out = String::with_capacity(k.len() + 4);
    let mut previo: Option<char> = None;
    let mut chars = k.chars().peekable();
    while let Some(c) = chars.next() {
        let c = if c == '-' { '_' } else { c };
        if c.is_uppercase() && previo.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()
            || (separar_siglas && p.is_uppercase() && chars.peek().is_some_and(|n| n.is_lowercase()))) {
            out.push('_');
        }
        out.extend(c.to_lowercase());
        previo = Some(c);
    }
    out
}

pub fn sanitizar_json_telemetria(val: &Value) -> Value {
    const CLAVES_OBJ_SENSIBLES: &[&str] = &[
        "api_key",
        "apikey",
        "token",
        "access_token",
        "refresh_token",
        "secret",
        "client_secret",
        "password",
        "passwd",
        "authorization",
        "sala_token",
        "wh_secret",
        "psk",
        "private_key",
        "clave_maestra",
        "clave",
        "contrasena",
        "kit_recuperacion",
        "kit",
        "dek",
        "nonce_dek",
        "credential",
        "credentials",
        "secreto",
        "llave",
        "llave_enlace",
        "secret_key",
        "access_key",
        "cookie",
        "set_cookie",
        "x_api_key",
        "signature",
        "contraseña",
        "pwd",
        "passphrase",
        "pgpassword",
    ];
    match val {
        Value::String(s) => Value::String(sanitizar_texto_telemetria(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(sanitizar_json_telemetria).collect()),
        Value::Object(map) => {
            let mut nuevo = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if clave_sensible(k, CLAVES_OBJ_SENSIBLES) {
                    if !v.is_null() && !v.is_boolean() {
                        nuevo.insert(k.clone(), Value::String("[REDACTED_SECRET]".into()));
                        continue;
                    }
                }

                if k.len() == 3 && clave_a_snake_case(k) == "sig" && v.as_str().is_some_and(|t| t.len() >= 6) {
                    nuevo.insert(k.clone(), Value::String("[REDACTED_SECRET]".into()));
                    continue;
                }
                nuevo.insert(k.clone(), sanitizar_json_telemetria(v));
            }
            Value::Object(nuevo)
        }
        other => other.clone(),
    }
}

pub(crate) fn sanitizar_texto(entrada: &str) -> String {
    sanitizar_texto_telemetria(entrada)
}

pub(crate) fn sanitizar_json(val: &Value) -> Value {
    sanitizar_json_telemetria(val)
}

const DDL_TELEMETRIA: &str = r#"
CREATE TABLE IF NOT EXISTS turnos_metricas (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms               INTEGER NOT NULL,
  conv_id             TEXT NOT NULL,
  hilo_id             TEXT NOT NULL,
  proyecto            TEXT NOT NULL,
  proveedor           TEXT NOT NULL,
  modelo              TEXT NOT NULL,
  duracion_ms         INTEGER NOT NULL DEFAULT 0,
  tokens_in           INTEGER NOT NULL DEFAULT 0,
  tokens_out          INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
  ventana_max         INTEGER NOT NULL DEFAULT 0,
  ventana_pct_antes   REAL    NOT NULL DEFAULT 0,
  ventana_pct_despues REAL    NOT NULL DEFAULT 0,
  salud_ctx_score     REAL    NOT NULL DEFAULT 100,
  stale_reads_count   INTEGER NOT NULL DEFAULT 0,
  num_reads           INTEGER NOT NULL DEFAULT 0,
  num_greps           INTEGER NOT NULL DEFAULT 0,
  num_edits           INTEGER NOT NULL DEFAULT 0,
  num_errores_tool    INTEGER NOT NULL DEFAULT 0,
  ok                  INTEGER NOT NULL DEFAULT 1,
  experimento_flags   TEXT    NOT NULL DEFAULT '{}',
  costo_usd           REAL    NOT NULL DEFAULT 0,
  error_resumen       TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_turnos_ts ON turnos_metricas(ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_turnos_prov_mod ON turnos_metricas(proveedor, modelo, ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_turnos_conv ON turnos_metricas(conv_id, ts_ms DESC);

CREATE TABLE IF NOT EXISTS compactacion_eventos (
  id                       INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms                    INTEGER NOT NULL,
  conv_id                  TEXT NOT NULL,
  proyecto                 TEXT NOT NULL,
  proveedor_origen         TEXT NOT NULL,
  proveedor_destino        TEXT NOT NULL,
  tipo                     TEXT NOT NULL,
  tokens_antes             INTEGER NOT NULL DEFAULT 0,
  tokens_despues           INTEGER NOT NULL DEFAULT 0,
  ratio_compresion         REAL NOT NULL DEFAULT 1.0,
  latencia_ms              INTEGER NOT NULL DEFAULT 0,
  archivos_re_leidos_3t    INTEGER NOT NULL DEFAULT 0,
  errores_en_3t            INTEGER NOT NULL DEFAULT 0,
  correccion_humana_3t     INTEGER NOT NULL DEFAULT 0,
  snapshot_json            TEXT,
  feedback_humano          INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_comp_ts ON compactacion_eventos(ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_comp_conv ON compactacion_eventos(conv_id, ts_ms DESC);

CREATE TABLE IF NOT EXISTS repomap_eventos (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms               INTEGER NOT NULL,
  turno_id            INTEGER REFERENCES turnos_metricas(id) ON DELETE CASCADE,
  proyecto            TEXT NOT NULL,
  latencia_ast_ms     INTEGER NOT NULL DEFAULT 0,
  archivos_totales    INTEGER NOT NULL DEFAULT 0,
  archivos_en_mapa    INTEGER NOT NULL DEFAULT 0,
  tokens_mapa         INTEGER NOT NULL DEFAULT 0,
  archivos_editados   INTEGER NOT NULL DEFAULT 0,
  edit_hits_en_mapa   INTEGER NOT NULL DEFAULT 0,
  reads_en_turno      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_repomap_ts ON repomap_eventos(ts_ms DESC);

CREATE TABLE IF NOT EXISTS memoria_eventos (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms               INTEGER NOT NULL,
  turno_id            INTEGER REFERENCES turnos_metricas(id) ON DELETE CASCADE,
  proyecto            TEXT NOT NULL,
  modo                TEXT NOT NULL,
  query_sanitizada    TEXT NOT NULL,
  latencia_ms         INTEGER NOT NULL DEFAULT 0,
  candidatos_json     TEXT NOT NULL DEFAULT '[]',
  tokens_inyectados   INTEGER NOT NULL DEFAULT 0,
  cache_hit_pct_turno REAL,
  feedback_humano     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_memoria_ts ON memoria_eventos(ts_ms DESC);

CREATE TABLE IF NOT EXISTS anomalias_harness (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms               INTEGER NOT NULL,
  severidad           TEXT NOT NULL,
  codigo              TEXT NOT NULL,
  conv_id             TEXT,
  detalle_json        TEXT NOT NULL,
  resuelta            INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_anomalias_ts ON anomalias_harness(ts_ms DESC);
"#;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RegistroTurnoInput {
    pub medicion: Option<Medicion>,
    pub clase: String,
    pub herramientas: Option<u64>,
    pub bytes_salida: Option<u64>,
    pub reintentos: Option<u64>,
    pub texto_visible_ms: Option<u64>,
    pub espera_ms: Option<u64>,
    pub ts_ms: Option<i64>,
    pub turno_clave: Option<String>,
    pub conv_id: String,
    pub hilo_id: String,
    pub proyecto: String,
    pub proveedor: String,
    pub modelo: String,
    pub duracion_ms: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub ventana_max: i64,
    pub ventana_pct_antes: f64,
    pub ventana_pct_despues: f64,
    pub salud_ctx_score: Option<f64>,
    pub stale_reads_count: i64,
    pub num_reads: i64,
    pub num_greps: i64,
    pub num_edits: i64,
    pub num_errores_tool: i64,
    pub ok: bool,
    pub experimento_flags: Value,
    pub costo_usd: Option<f64>,
    pub error_resumen: Option<String>,
    pub archivos_leidos: Vec<String>,
    pub archivos_editados: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RegistroCompactacionInput {
    pub ts_ms: Option<i64>,
    pub turno_clave: Option<String>,
    pub evento_clave: Option<String>,
    pub conv_id: String,
    pub proyecto: String,
    pub proveedor_origen: String,
    pub proveedor_destino: String,
    pub tipo: String,
    pub tokens_antes: i64,
    pub tokens_despues: i64,
    pub latencia_ms: Option<i64>,
    pub snapshot_json: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ActualizacionPostRelevoInput {
    pub evento_id: Option<i64>,
    pub conv_id: Option<String>,
    pub archivos_re_leidos_3t: i64,
    pub errores_en_3t: i64,
    pub correccion_humana_3t: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RegistroRepomapInput {
    pub ts_ms: Option<i64>,
    pub turno_id: Option<i64>,
    pub proyecto: String,
    pub latencia_ast_ms: i64,
    pub archivos_totales: i64,
    pub archivos_en_mapa: i64,
    pub tokens_mapa: i64,
    pub archivos_editados: i64,
    pub edit_hits_en_mapa: i64,
    pub reads_en_turno: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RegistroMemoriaInput {
    pub ts_ms: Option<i64>,
    pub turno_clave: Option<String>,
    pub turno_id: Option<i64>,
    pub proyecto: String,
    pub modo: String,
    pub query: String,
    pub latencia_ms: Option<i64>,
    pub candidatos: Value,
    pub tokens_inyectados: i64,
    pub cache_hit_pct_turno: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ParametrosReplayInput {
    pub umbral_push: f64,
    pub peso_bm25: f64,
    pub peso_vector: f64,
    pub decay_dias: f64,
    pub max_tokens: i64,
    pub rot_alerta_pct: Option<f64>,
    pub rot_peso_stale: Option<f64>,
    pub rot_peso_ruido: Option<f64>,

    pub dias: Option<u32>,

    pub proyecto: Option<String>,
}

impl Default for ParametrosReplayInput {
    fn default() -> Self {
        Self {
            umbral_push: 0.78,
            peso_bm25: 0.45,
            peso_vector: 0.55,
            decay_dias: 45.0,
            max_tokens: 800,
            rot_alerta_pct: Some(60.0),
            rot_peso_stale: Some(0.25),
            rot_peso_ruido: Some(0.15),
            dias: None,
            proyecto: None,
        }
    }
}

fn desde_ms_por_dias(dias: Option<u32>) -> i64 {
    match dias {
        Some(0) | None => 0,
        Some(d) => ahora_ms().saturating_sub((d.clamp(1, 3650) as i64) * 86_400_000),
    }
}

enum MensajeWorker {
    Turno(RegistroTurnoInput),
    Compactacion(RegistroCompactacionInput, Option<oneshot::Sender<i64>>),
    ActualizarPostRelevo(ActualizacionPostRelevoInput),
    Repomap(RegistroRepomapInput),
    Memoria(RegistroMemoriaInput),
    Barrera(oneshot::Sender<()>),
    BarreraSync(std::sync::mpsc::SyncSender<()>),
}

#[derive(Default)]
struct EstadoDetectoresSesion {
    lecturas_por_archivo: HashMap<(String, String), (u32, u128)>,

    thrashing_reportados: HashSet<(String, String)>,

    amnesia_reportadas: HashSet<i64>,

    convs_con_cache_caliente: HashSet<String>,
}

fn mtime_archivo_ns(ruta: &str, proyecto: &str) -> u128 {
    let p = Path::new(ruta);
    let cand = if p.is_absolute() {
        p.to_path_buf()
    } else if !proyecto.is_empty() {
        Path::new(proyecto).join(p)
    } else {
        p.to_path_buf()
    };
    fs::metadata(cand)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn asegurar_permisos_0600_db(ruta_db: &Path) {
    #[cfg(unix)]
    {
        for suf in ["", "-wal", "-shm"] {
            let p = if suf.is_empty() {
                ruta_db.to_path_buf()
            } else {
                PathBuf::from(format!("{}{suf}", ruta_db.to_string_lossy()))
            };
            if p.exists() {
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
            }
        }
    }
}

fn abrir_conexion_wal(ruta_db: &Path, sal: &SalProyecto) -> Result<Connection, String> {
    if let Some(parent) = ruta_db.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("No se pudo crear directorio de telemetría: {e}"))?;
    }
    let conn = Connection::open(ruta_db).map_err(|e| format!("No se pudo abrir telemetria.db: {e}"))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;",
    )
    .map_err(|e| format!("Error configurando PRAGMAs WAL en telemetria.db: {e}"))?;
    conn.busy_timeout(ESPERA_SQLITE).map_err(|e| e.to_string())?;
    conn.execute_batch(DDL_TELEMETRIA)
        .map_err(|e| format!("Error inicializando esquema de telemetria.db: {e}"))?;
    conn.execute_batch(diagnostico::DDL).map_err(|e|e.to_string())?;
    migrar_tok_efectivos(&conn, ruta_db)?;
    migrar_columnas_telemetria(&conn).map_err(|e| format!("Migración de telemetría: {e}"))?;
    sal.migrar_hashes(&conn).map_err(|e| format!("Migración de proyectos de telemetría: {e}"))?;
    asegurar_permisos_0600_db(ruta_db);
    Ok(conn)
}

pub fn calcular_tok_efectivos(tokens_in: i64, tokens_out: i64, cache_read_tokens: i64, cache_write_tokens: i64) -> f64 {
    let cr = cache_read_tokens.max(0);
    let cw = cache_write_tokens.max(0);
    let uncached_in = (tokens_in.max(0) - cr - cw).max(0);
    (uncached_in as f64) + 1.25 * (cw as f64) + 0.10 * (cr as f64) + 5.0 * (tokens_out.max(0) as f64)
}

fn migrar_tok_efectivos(conn: &Connection, ruta_db: &Path) -> Result<(), String> {
    static MIGRADAS: std::sync::OnceLock<Mutex<HashSet<PathBuf>>> = std::sync::OnceLock::new();
    let mut hechas = MIGRADAS
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if hechas.contains(ruta_db) {
        return Ok(());
    }
    let existe: bool = conn
        .prepare("SELECT 1 FROM pragma_table_info('turnos_metricas') WHERE name = 'tok_efectivos'")
        .and_then(|mut st| st.exists([]))
        .map_err(|e| format!("Inspección de esquema tok_efectivos: {e}"))?;
    if !existe {
        conn.execute_batch("ALTER TABLE turnos_metricas ADD COLUMN tok_efectivos REAL NOT NULL DEFAULT 0.0;")
            .map_err(|e| format!("Migración tok_efectivos: {e}"))?;
    }
    conn.execute_batch(
        "UPDATE turnos_metricas
            SET tok_efectivos = MAX(tokens_in - MAX(cache_read_tokens, 0) - MAX(cache_write_tokens, 0), 0)
                              + 1.25 * MAX(cache_write_tokens, 0)
                              + 0.10 * MAX(cache_read_tokens, 0)
                              + 5.0 * MAX(tokens_out, 0)
          WHERE tok_efectivos = 0 AND (tokens_in > 0 OR tokens_out > 0);",
    )
    .map_err(|e| format!("Backfill tok_efectivos: {e}"))?;
    hechas.insert(ruta_db.to_path_buf());
    Ok(())
}

fn migrar_columnas_telemetria(conn: &Connection) -> rusqlite::Result<()> {
    let aplicada = |c: &Connection| c.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('turnos_metricas') WHERE name = 'turno_clave')",
        [], |r| r.get::<_, bool>(0),
    );
    if aplicada(conn)? { return Ok(()); }
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if !aplicada(&tx)? {
        tx.execute_batch(
            "ALTER TABLE turnos_metricas ADD COLUMN turno_clave TEXT;
             CREATE UNIQUE INDEX idx_turnos_clave ON turnos_metricas(turno_clave);
             ALTER TABLE compactacion_eventos ADD COLUMN turno_clave TEXT;
             CREATE INDEX idx_comp_turno ON compactacion_eventos(turno_clave);
             ALTER TABLE compactacion_eventos ADD COLUMN evento_clave TEXT;
             CREATE UNIQUE INDEX idx_comp_evento ON compactacion_eventos(evento_clave);
             ALTER TABLE memoria_eventos ADD COLUMN turno_clave TEXT;
             CREATE INDEX idx_memoria_turno ON memoria_eventos(turno_clave);
             ALTER TABLE compactacion_eventos ADD COLUMN latencia_tmp INTEGER;
             ALTER TABLE compactacion_eventos DROP COLUMN latencia_ms;
             ALTER TABLE compactacion_eventos RENAME COLUMN latencia_tmp TO latencia_ms;
             ALTER TABLE memoria_eventos ADD COLUMN latencia_tmp INTEGER;
             UPDATE memoria_eventos SET latencia_tmp = latencia_ms WHERE latencia_ms > 0;
             ALTER TABLE memoria_eventos DROP COLUMN latencia_ms;
             ALTER TABLE memoria_eventos RENAME COLUMN latencia_tmp TO latencia_ms;",
        )?;
    }
    tx.commit()
}

fn huella_telemetria(clase: &str, valor: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{clase}-{}", hex::encode(Sha256::digest(valor.as_bytes())))
}

pub(super) fn clave_turno(clave: Option<&str>) -> Option<String> {
    clave.filter(|c| !c.is_empty()).map(|c| huella_telemetria("turno", c))
}

struct SalProyecto(zeroize::Zeroizing<[u8; 32]>);

impl SalProyecto {
    fn cargar(ruta_db: &Path) -> Result<Self, String> {
        let ruta = ruta_db.with_file_name("telemetria-proyecto.sal");
        match fs::symlink_metadata(&ruta) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut sal = zeroize::Zeroizing::new([0; 32]);
                getrandom::fill(&mut *sal).map_err(|e| e.to_string())?;
                sistema::crear_privado_0600(&ruta, &*sal)?;
            }
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        let meta = fs::symlink_metadata(&ruta).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() != 32 {
            return Err("Formato inválido de la sal de telemetría".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o777 != 0o600 {
                return Err("La sal de telemetría requiere permisos 0600".into());
            }
        }
        let mut sal = zeroize::Zeroizing::new([0; 32]);
        std::io::Read::read_exact(&mut fs::File::open(ruta).map_err(|e| e.to_string())?, &mut *sal)
            .map_err(|e| e.to_string())?;
        Ok(Self(sal))
    }

    fn hash(&self, ruta: &str) -> String {
        use sha2::{Digest, Sha256};
        let ruta = ruta.trim();
        if ruta.is_empty() || ruta == "*" { return ruta.into(); }
        if digest_proyecto(ruta, "proyecto-v2-").is_some() { return ruta.into(); }

        let legado = digest_proyecto(ruta, "proyecto-")
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| hex::encode(Sha256::digest(ruta.as_bytes())));
        let digest = Sha256::new().chain_update(b"indeev:telemetria:proyecto:v2")
            .chain_update(&*self.0).chain_update(legado.as_bytes()).finalize();
        format!("proyecto-v2-{}", hex::encode(digest))
    }

    fn filtro(&self, ruta: Option<&str>) -> String {
        let hash = self.hash(ruta.unwrap_or(""));
        if hash.is_empty() { "[]".into() } else { json!([hash]).to_string() }
    }

    fn migrar_hashes(&self, conn: &Connection) -> rusqlite::Result<()> {
        let version = |c: &Connection| c.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0));
        if version(conn)? >= 2 { return Ok(()); }
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        if version(&tx)? < 2 {
            tx.execute_batch("CREATE TEMP TABLE proyectos_tmp (anterior TEXT PRIMARY KEY, hash TEXT NOT NULL)")?;
            let proyectos: Vec<String> = {
                let mut consulta = tx.prepare(
                    "SELECT proyecto FROM turnos_metricas UNION SELECT proyecto FROM compactacion_eventos
                     UNION SELECT proyecto FROM memoria_eventos UNION SELECT proyecto FROM repomap_eventos
                     UNION SELECT json_extract(detalle_json, '$.proyecto') FROM anomalias_harness
                     WHERE json_valid(detalle_json)",
                )?;
                let filas = consulta.query_map([], |r| r.get::<_, Option<String>>(0))?;
                filas.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect()
            };
            for anterior in proyectos {
                let hash = self.hash(&anterior);
                if anterior != hash {
                    tx.execute("INSERT INTO proyectos_tmp VALUES (?1, ?2)", params![anterior, hash])?;
                }
            }
            for tabla in ["turnos_metricas", "compactacion_eventos", "memoria_eventos", "repomap_eventos"] {
                tx.execute_batch(&format!(
                    "UPDATE {tabla} SET proyecto = (SELECT hash FROM proyectos_tmp WHERE anterior = proyecto)
                     WHERE proyecto IN (SELECT anterior FROM proyectos_tmp)"
                ))?;
            }
            tx.execute_batch(
                "UPDATE anomalias_harness
                    SET detalle_json = json_set(detalle_json, '$.proyecto',
                        (SELECT hash FROM proyectos_tmp WHERE anterior = json_extract(detalle_json, '$.proyecto')))
                  WHERE CASE WHEN json_valid(detalle_json)
                        THEN json_extract(detalle_json, '$.proyecto') IN (SELECT anterior FROM proyectos_tmp)
                        ELSE 0 END;
                 DROP TABLE proyectos_tmp;
                 PRAGMA user_version = 2;",
            )?;
        }
        tx.commit()
    }

    fn catalogo(&self, hashes: Vec<String>, rutas: &[String]) -> Vec<Value> {
        let mut etiquetas = HashMap::new();
        for ruta in rutas {
            let ruta = Path::new(ruta.trim());
            let Some(etiqueta) = ruta.file_name().and_then(|n| n.to_str()).filter(|n| !n.trim().is_empty()) else { continue };
            if !ruta.is_absolute() { continue; }
            etiquetas.insert(self.hash(&ruta.to_string_lossy()), etiqueta);

            if let Ok(real) = fs::canonicalize(ruta) {
                etiquetas.entry(self.hash(&real.to_string_lossy())).or_insert(etiqueta);
            }
        }
        let mut opciones: Vec<_> = hashes.into_iter().map(|hash| {
            let etiqueta = etiquetas.get(&hash).copied().unwrap_or_else(|| {
                if hash == "*" { "Memoria global" } else { "Proyecto no disponible" }
            });
            json!({ "hash": hash, "etiqueta": etiqueta })
        }).collect();
        opciones.sort_by(|a, b| a["etiqueta"].as_str().cmp(&b["etiqueta"].as_str())
            .then(a["hash"].as_str().cmp(&b["hash"].as_str())));
        opciones
    }
}

fn digest_proyecto<'a>(texto: &'a str, prefijo: &str) -> Option<&'a str> {
    let hex = texto.strip_prefix(prefijo)?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

pub(super) fn candidatos_metrica(valor: &Value) -> Value {
    let mut salida = Vec::new();
    for item in valor.as_array().into_iter().flatten().take(8) {
        let mut candidato = serde_json::Map::new();
        if let Some(id) = item["id"].as_str() {
            let id = if id.starts_with("memoria-") && id.len() == 72
                && id[8..].bytes().all(|b| b.is_ascii_hexdigit()) {
                id.to_owned()
            } else {
                huella_telemetria("memoria", id)
            };
            candidato.insert("id".into(), json!(id));
        }
        for k in ["bm25", "vec", "rrf", "edad_dias", "tokens"] {
            if item[k].is_number() { candidato.insert(k.into(), item[k].clone()); }
        }
        for k in ["obsoleta", "inyectado", "inyectada"] {
            if item[k].is_boolean() { candidato.insert(k.into(), item[k].clone()); }
        }
        salida.push(Value::Object(candidato));
    }
    Value::Array(salida)
}

fn flag_activo(flags: &Value, clave: &str) -> bool {
    match &flags[clave] {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => matches!(s.as_str(), "1" | "true" | "on"),
        _ => false,
    }
}

fn normalizar_pct(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else if v <= 1.0 && v > 0.0 {
        v.clamp(0.0, 100.0)
    } else {
        v.clamp(0.0, 100.0)
    }
}

fn procesar_lote_en_sqlite(
    conn: &mut Connection,
    det: &mut EstadoDetectoresSesion,
    lote: Vec<MensajeWorker>,
    escritos_counter: &AtomicU64,
    sal: &SalProyecto,
) -> bool {
    let mut nuevos = 0u64;
    let mut valido = true;
    let mut barreras: Vec<oneshot::Sender<()>> = Vec::new();
    let mut barreras_sync: Vec<std::sync::mpsc::SyncSender<()>> = Vec::new();
    let mut respuestas_comp: Vec<(oneshot::Sender<i64>, i64)> = Vec::new();

    let tx = match conn.transaction() {
        Ok(t) => t,
        Err(_) => return false,
    };

    for msg in lote {
        if !valido || tx.is_autocommit() {
            break;
        }
        match msg {
            MensajeWorker::Barrera(b) => barreras.push(b),
            MensajeWorker::BarreraSync(bs) => barreras_sync.push(bs),
            MensajeWorker::Turno(t) => {
                let ts = t.ts_ms.unwrap_or_else(ahora_ms);
                let conv_clean = sanitizar_texto_telemetria(t.conv_id.trim());
                let hilo_clean = sanitizar_texto_telemetria(t.hilo_id.trim());
                let proy_clean = sal.hash(&t.proyecto);
                let prov_clean = sanitizar_texto_telemetria(t.proveedor.trim());
                let mod_clean = sanitizar_texto_telemetria(t.modelo.trim());
                let flags_val = if t.experimento_flags.is_object() {
                    sanitizar_json_telemetria(&t.experimento_flags)
                } else {
                    json!({})
                };
                let flags_str = serde_json::to_string(&flags_val).unwrap_or_else(|_| "{}".into());

                let pct_antes = normalizar_pct(t.ventana_pct_antes);
                let pct_despues = normalizar_pct(t.ventana_pct_despues);

                let sesion_key = if !conv_clean.is_empty() {
                    conv_clean.clone()
                } else {
                    hilo_clean.clone()
                };
                for ed in &t.archivos_editados {
                    det.lecturas_por_archivo.remove(&(sesion_key.clone(), ed.clone()));
                }
                let mut stale_detectados = t.stale_reads_count.max(0);
                let mut thrashing_archivo: Option<(String, u32)> = None;
                if !sesion_key.is_empty() {
                    for ar in &t.archivos_leidos {
                        if ar.trim().is_empty() {
                            continue;
                        }
                        let mtime = mtime_archivo_ns(ar, &t.proyecto);
                        let llave = (sesion_key.clone(), ar.clone());
                        let entrada = det.lecturas_por_archivo.entry(llave.clone()).or_insert((0, mtime));
                        if mtime > 0 && entrada.1 > 0 && entrada.1 != mtime {
                            stale_detectados += 1;
                            *entrada = (1, mtime);
                        } else {
                            entrada.0 += 1;
                            if mtime > 0 {
                                entrada.1 = mtime;
                            }
                            if entrada.0 >= 3 && !det.thrashing_reportados.contains(&llave) {
                                det.thrashing_reportados.insert(llave);
                                thrashing_archivo = Some((huella_telemetria("archivo", ar), entrada.0));
                            }
                        }
                    }
                }

                let salud = t.salud_ctx_score.unwrap_or_else(|| {
                    let p_vol = if pct_despues <= 45.0 {
                        0.0
                    } else {
                        ((pct_despues - 45.0) / 45.0 * 100.0).clamp(0.0, 100.0)
                    };
                    let p_stale = ((stale_detectados as f64) * 25.0).clamp(0.0, 100.0);
                    let p_err = ((t.num_errores_tool.max(0) as f64) * 28.0).clamp(0.0, 100.0);
                    (100.0 - (0.45 * p_vol + 0.30 * p_stale + 0.25 * p_err)).clamp(0.0, 100.0)
                });

                let res_ins = tx.execute(
                    "INSERT INTO turnos_metricas (
                       ts_ms, conv_id, hilo_id, proyecto, proveedor, modelo, duracion_ms,
                       tokens_in, tokens_out, cache_read_tokens, cache_write_tokens,
                       ventana_max, ventana_pct_antes, ventana_pct_despues, salud_ctx_score,
                       stale_reads_count, num_reads, num_greps, num_edits, num_errores_tool,
                       ok, experimento_flags, costo_usd, error_resumen, tok_efectivos, turno_clave
                     ) VALUES (
                       ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                       ?8, ?9, ?10, ?11,
                       ?12, ?13, ?14, ?15,
                       ?16, ?17, ?18, ?19, ?20,
                       ?21, ?22, ?23, ?24, ?25, ?26
                     ) ON CONFLICT(turno_clave) DO NOTHING",
                    params![
                        ts,
                        conv_clean,
                        hilo_clean,
                        proy_clean,
                        prov_clean,
                        mod_clean,
                        t.duracion_ms.max(0),
                        t.tokens_in.max(0),
                        t.tokens_out.max(0),
                        t.cache_read_tokens.max(0),
                        t.cache_write_tokens.max(0),
                        t.ventana_max.max(0),
                        pct_antes,
                        pct_despues,
                        salud.clamp(0.0, 100.0),
                        stale_detectados,
                        t.num_reads.max(0),
                        t.num_greps.max(0),
                        t.num_edits.max(0),
                        t.num_errores_tool.max(0),
                        if t.ok { 1 } else { 0 },
                        flags_str,
                        t.costo_usd.unwrap_or(0.0).max(0.0),
                        "",
                        calcular_tok_efectivos(t.tokens_in, t.tokens_out, t.cache_read_tokens, t.cache_write_tokens),
                        clave_turno(t.turno_clave.as_deref()),
                    ],
                );
                valido &= res_ins.is_ok();
                if matches!(res_ins, Ok(1)) {
                    let turno_id = tx.last_insert_rowid();
                    if diagnostico::guardar(&tx, turno_id, ts, &t).is_err() {
                        valido = false;
                        break;
                    }
                    nuevos += 1;

                    let tok_in = t.tokens_in.max(0);
                    let cache_read = t.cache_read_tokens.max(0);
                    if cache_read >= 5_000 && !conv_clean.is_empty() {
                        det.convs_con_cache_caliente.insert(conv_clean.clone());
                    }
                    let exp_activo = flag_activo(&flags_val, "mem_push")
                        || flag_activo(&flags_val, "memPush")
                        || flag_activo(&flags_val, "repomap")
                        || flag_activo(&flags_val, "repoMap");
                    if tok_in > 15_000 {
                        let ratio = (cache_read as f64) / (tok_in as f64);
                        let tenia_cache = !conv_clean.is_empty() && det.convs_con_cache_caliente.contains(&conv_clean);
                        if (exp_activo && ratio < 0.25) || (tenia_cache && tok_in > 25_000 && ratio < 0.15) {
                            let det_json = json!({
                                "turno_id": turno_id,
                                "proveedor": prov_clean,
                                "modelo": mod_clean,
                                "proyecto": proy_clean,
                                "tokens_in": tok_in,
                                "cache_read_tokens": cache_read,
                                "cache_hit_pct": (ratio * 1000.0).round() / 10.0,
                                "experimento_flags": flags_val,
                                "mensaje": format!(
                                    "Caída de Prompt Cache a {:.1}% ({} / {} tokens) con flags experimentales o sesión caliente.",
                                    ratio * 100.0, cache_read, tok_in
                                )
                            });
                            let _ = tx.execute(
                                "INSERT INTO anomalias_harness (ts_ms, severidad, codigo, conv_id, detalle_json) VALUES (?1, ?2, 'CACHE_DROP', ?3, ?4)",
                                params![ts, if ratio < 0.10 { "crit" } else { "warn" }, conv_clean, det_json.to_string()],
                            );
                            if tx.is_autocommit() {
                                break;
                            }
                        }
                    }

                    if let Some((ruta_rep, veces)) = thrashing_archivo {
                        let det_json = json!({
                            "turno_id": turno_id,
                            "proyecto": proy_clean,
                            "proveedor": prov_clean,
                            "archivo": ruta_rep,
                            "lecturas_sin_cambio": veces,
                            "mensaje": format!("Archivo re-leído {} veces en la misma sesión sin modificaciones en disco.", veces)
                        });
                        let _ = tx.execute(
                            "INSERT INTO anomalias_harness (ts_ms, severidad, codigo, conv_id, detalle_json) VALUES (?1, 'warn', 'THRASHING_READ', ?2, ?3)",
                            params![ts, conv_clean, det_json.to_string()],
                        );
                        if tx.is_autocommit() {
                            break;
                        }
                    }

                    if t.num_errores_tool >= 3 && pct_antes >= 55.0 {
                        let det_json = json!({
                            "turno_id": turno_id,
                            "proyecto": proy_clean,
                            "proveedor": prov_clean,
                            "modelo": mod_clean,
                            "num_errores_tool": t.num_errores_tool,
                            "ventana_pct_antes": pct_antes,
                            "salud_ctx_score": (salud * 10.0).round() / 10.0,
                            "mensaje": format!(
                                "{} errores de herramientas con ventana al {:.0}% (degradación por saturación / context rot).",
                                t.num_errores_tool, pct_antes
                            )
                        });
                        let _ = tx.execute(
                            "INSERT INTO anomalias_harness (ts_ms, severidad, codigo, conv_id, detalle_json) VALUES (?1, ?2, 'HIGH_ROT', ?3, ?4)",
                            params![ts, if pct_antes >= 78.0 { "crit" } else { "warn" }, conv_clean, det_json.to_string()],
                        );
                    }
                }
            }
            MensajeWorker::Compactacion(c, responder_id) => {
                let ts = c.ts_ms.unwrap_or_else(ahora_ms);
                let evento = c.evento_clave.as_deref().filter(|s| !s.is_empty()).map(|s| huella_telemetria("evento", s));
                let antes = c.tokens_antes.max(0);
                let despues = c.tokens_despues.max(0);
                let ratio = if antes > 0 && despues > 0 {
                    (despues as f64) / (antes as f64)
                } else {
                    1.0
                };
                let res = tx.execute(
                    "INSERT INTO compactacion_eventos (
                       ts_ms, conv_id, proyecto, proveedor_origen, proveedor_destino,
                       tipo, tokens_antes, tokens_despues, ratio_compresion, latencia_ms, turno_clave, evento_clave
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                     ON CONFLICT(evento_clave) DO NOTHING",
                    params![
                        ts,
                        sanitizar_texto_telemetria(c.conv_id.trim()),
                        sal.hash(&c.proyecto),
                        sanitizar_texto_telemetria(c.proveedor_origen.trim()),
                        sanitizar_texto_telemetria(c.proveedor_destino.trim()),
                        sanitizar_texto_telemetria(c.tipo.trim()),
                        antes,
                        despues,
                        ratio,
                        c.latencia_ms.filter(|&ms| ms >= 0),
                        clave_turno(c.turno_clave.as_deref()),
                        evento,
                    ],
                );
                valido &= res.is_ok();
                let id_insertado = if matches!(res, Ok(1)) {
                    nuevos += 1;
                    tx.last_insert_rowid()
                } else if matches!(res, Ok(0)) {
                    tx.query_row("SELECT id FROM compactacion_eventos WHERE evento_clave = ?1", [evento], |r| r.get(0))
                        .unwrap_or(0)
                } else {
                    0
                };
                if let Some(ch) = responder_id {
                    respuestas_comp.push((ch, id_insertado));
                }
            }
            MensajeWorker::ActualizarPostRelevo(u) => {
                let target_id: Option<i64> = if let Some(id) = u.evento_id.filter(|&x| x > 0) {
                    Some(id)
                } else if let Some(ref cid) = u.conv_id.as_ref().filter(|s| !s.trim().is_empty()) {
                    tx.query_row(
                        "SELECT id FROM compactacion_eventos WHERE conv_id = ?1 ORDER BY ts_ms DESC LIMIT 1",
                        params![sanitizar_texto_telemetria(cid.trim())],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                } else {
                    None
                };

                if let Some(eid) = target_id {
                    let actualizado = tx.execute(
                        "UPDATE compactacion_eventos
                         SET archivos_re_leidos_3t = MAX(archivos_re_leidos_3t, ?1),
                             errores_en_3t = MAX(errores_en_3t, ?2),
                             correccion_humana_3t = MAX(correccion_humana_3t, ?3)
                         WHERE id = ?4",
                        params![
                            u.archivos_re_leidos_3t.max(0),
                            u.errores_en_3t.max(0),
                            u.correccion_humana_3t.max(0),
                            eid,
                        ],
                    );
                    valido &= actualizado.is_ok();
                    if !matches!(actualizado, Ok(1)) { continue; }
                    nuevos += 1;
                    if u.archivos_re_leidos_3t >= 3 && !det.amnesia_reportadas.contains(&eid) {
                        det.amnesia_reportadas.insert(eid);
                        let meta: Option<(String, String, String)> = tx
                            .query_row(
                                "SELECT conv_id, proyecto, tipo FROM compactacion_eventos WHERE id = ?1",
                                params![eid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()
                            .ok()
                            .flatten();
                        let (cid, proy, tipo) = meta.unwrap_or_default();
                        let det_json = json!({
                            "compactacion_id": eid,
                            "proyecto": proy,
                            "tipo": tipo,
                            "archivos_re_leidos_3t": u.archivos_re_leidos_3t,
                            "errores_en_3t": u.errores_en_3t,
                            "mensaje": format!(
                                "Amnesia post-relevo ({}): el agente re-leyó {} archivos previos en los siguientes 3 turnos.",
                                tipo, u.archivos_re_leidos_3t
                            )
                        });
                        let _ = tx.execute(
                            "INSERT INTO anomalias_harness (ts_ms, severidad, codigo, conv_id, detalle_json) VALUES (?1, 'warn', 'RELEVO_AMNESIA', ?2, ?3)",
                            params![ahora_ms(), cid, det_json.to_string()],
                        );
                    }
                }
            }
            MensajeWorker::Repomap(r) => {
                let ts = r.ts_ms.unwrap_or_else(ahora_ms);
                if tx
                    .execute(
                        "INSERT INTO repomap_eventos (
                           ts_ms, turno_id, proyecto, latencia_ast_ms, archivos_totales,
                           archivos_en_mapa, tokens_mapa, archivos_editados, edit_hits_en_mapa, reads_en_turno
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            ts,
                            r.turno_id,
                            sal.hash(&r.proyecto),
                            r.latencia_ast_ms.max(0),
                            r.archivos_totales.max(0),
                            r.archivos_en_mapa.max(0),
                            r.tokens_mapa.max(0),
                            r.archivos_editados.max(0),
                            r.edit_hits_en_mapa.max(0),
                            r.reads_en_turno.max(0),
                        ],
                    )
                    .is_ok()
                {
                    nuevos += 1;
                } else { valido = false; }
            }
            MensajeWorker::Memoria(m) => {
                let ts = m.ts_ms.unwrap_or_else(ahora_ms);
                let cands_str = candidatos_metrica(&m.candidatos).to_string();
                if tx
                    .execute(
                        "INSERT INTO memoria_eventos (
                           ts_ms, turno_id, proyecto, modo, query_sanitizada,
                           latencia_ms, candidatos_json, tokens_inyectados, cache_hit_pct_turno, turno_clave
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            ts,
                            m.turno_id,
                            sal.hash(&m.proyecto),
                            sanitizar_texto_telemetria(m.modo.trim()),
                            "",
                            m.latencia_ms.filter(|&ms| ms >= 0),
                            cands_str,
                            m.tokens_inyectados.max(0),
                            m.cache_hit_pct_turno,
                            clave_turno(m.turno_clave.as_deref()),
                        ],
                    )
                    .is_ok()
                {
                    nuevos += 1;
                } else { valido = false; }
            }
        }
    }

    if !valido || tx.is_autocommit() || tx.commit().is_err() {
        *det = Default::default();
        return false;
    }
    escritos_counter.fetch_add(nuevos, Ordering::Relaxed);
    for (ch, id) in respuestas_comp {
        let _ = ch.send(id);
    }
    for b in barreras {
        let _ = b.send(());
    }
    for bs in barreras_sync {
        let _ = bs.try_send(());
    }
    true
}

pub const FLAGS_AB: [&str; 5] = [
    "staticHarness",
    "scopedSkillsMcp",
    "preToolReadGuard",
    "turn1RepoMap",
    "zeroTokenRelay",
];

static FLAGS_AB_ESTADO: [std::sync::atomic::AtomicBool; 5] = [const { std::sync::atomic::AtomicBool::new(true) }; 5];
static FLAGS_AB_CARGADOS: std::sync::Once = std::sync::Once::new();
static FLAGS_AB_ESCRITURA: Mutex<()> = Mutex::new(());

fn ruta_flags_ab() -> PathBuf {
    #[cfg(test)]
    {
        std::env::temp_dir().join(format!("indeev_test_telemetria_flags_{}.json", std::process::id()))
    }
    #[cfg(not(test))]
    {
        sistema::soporte().join("telemetria_flags.json")
    }
}

fn indice_flag_ab(nombre: &str) -> Option<usize> {
    let n = nombre.trim();
    FLAGS_AB.iter().position(|f| f.eq_ignore_ascii_case(n)).or_else(|| {
        let plano: String = n.chars().filter(|c| *c != '_' && *c != '-').collect();
        FLAGS_AB.iter().position(|f| f.eq_ignore_ascii_case(&plano))
    })
}

pub fn parchear_flags_ab(actual: [bool; 5], parche: &Value) -> Result<[bool; 5], String> {
    let Some(obj) = parche.as_object() else {
        return Err("Los flags deben ser un objeto JSON".into());
    };
    let mut nuevo = actual;
    if obj.get("killSwitchAll").or_else(|| obj.get("kill_switch_all")).and_then(Value::as_bool) == Some(true) {
        return Ok([false; 5]);
    }
    for (k, v) in obj {
        if matches!(k.as_str(), "killSwitchAll" | "kill_switch_all") {
            continue;
        }
        let Some(i) = indice_flag_ab(k) else { continue };
        nuevo[i] = match v {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
            Value::String(t) if matches!(t.as_str(), "true" | "on" | "1") => true,
            Value::String(t) if matches!(t.as_str(), "false" | "off" | "0") => false,
            _ => return Err(format!("Valor inválido para el flag {}: se esperaba booleano", FLAGS_AB[i])),
        };
    }
    Ok(nuevo)
}

fn flags_ab_a_json(estado: [bool; 5]) -> Value {
    let mut m = serde_json::Map::new();
    for (i, f) in FLAGS_AB.iter().enumerate() {
        m.insert((*f).to_owned(), Value::Bool(estado[i]));
    }
    Value::Object(m)
}

fn leer_flags_ab_de(ruta: &Path) -> Option<[bool; 5]> {
    let txt = fs::read_to_string(ruta).ok()?;
    let v: Value = serde_json::from_str(&txt).ok()?;
    parchear_flags_ab([true; 5], &v).ok()
}

fn persistir_flags_ab_en(ruta: &Path, estado: [bool; 5]) -> Result<(), String> {
    let mut v = flags_ab_a_json(estado);
    v["actualizadoMs"] = json!(ahora_ms());
    let bytes = serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?;
    sistema::escribir_privado_0600(ruta, &bytes)
}

fn estado_flags_ab() -> [bool; 5] {
    let mut e = [true; 5];
    for (i, slot) in e.iter_mut().enumerate() {
        *slot = FLAGS_AB_ESTADO[i].load(Ordering::Acquire);
    }
    e
}

fn cargar_flags_ab_una_vez() {
    FLAGS_AB_CARGADOS.call_once(|| {
        let estado = leer_flags_ab_de(&ruta_flags_ab()).unwrap_or_else(|| {
            if cfg!(test) {
                return [true; 5];
            }
            let datos = sistema::cargar_datos_disco();
            datos
                .otros
                .get("devFlags")
                .and_then(|f| parchear_flags_ab([true; 5], f).ok())
                .unwrap_or([true; 5])
        });
        for (i, b) in estado.iter().enumerate() {
            FLAGS_AB_ESTADO[i].store(*b, Ordering::Release);
        }
    });
}

pub fn flag_ab(nombre: &str) -> bool {
    cargar_flags_ab_una_vez();
    indice_flag_ab(nombre)
        .map(|i| FLAGS_AB_ESTADO[i].load(Ordering::Acquire))
        .unwrap_or(true)
}

pub fn flags_ab_json() -> Value {
    cargar_flags_ab_una_vez();
    flags_ab_a_json(estado_flags_ab())
}

pub fn fijar_flags_ab(parche: &Value) -> Result<Value, String> {
    cargar_flags_ab_una_vez();
    let _g = FLAGS_AB_ESCRITURA.lock().unwrap_or_else(|e| e.into_inner());
    let t0 = Instant::now();
    let previo = estado_flags_ab();
    let nuevo = parchear_flags_ab(previo, parche)?;
    for (i, b) in nuevo.iter().enumerate() {
        FLAGS_AB_ESTADO[i].store(*b, Ordering::Release);
    }
    let latencia_us = t0.elapsed().as_micros() as u64;
    let persistencia = persistir_flags_ab_en(&ruta_flags_ab(), nuevo);
    let mut cambios = serde_json::Map::new();
    for (i, f) in FLAGS_AB.iter().enumerate() {
        if previo[i] != nuevo[i] {
            cambios.insert((*f).to_owned(), json!({ "antes": previo[i], "despues": nuevo[i] }));
        }
    }
    let kill = parche.get("killSwitchAll").and_then(Value::as_bool) == Some(true);
    super::bitacora::orquestacion(
        if kill { "warn" } else { "info" },
        "telemetria",
        if kill { "flags_ab_kill_switch" } else { "flags_ab_fijados" },
        None,
        None,
        Some(0),
        json!({ "cambios": cambios, "latenciaAplicacionUs": latencia_us, "persistido": persistencia.is_ok() }),
    );
    persistencia?;
    let mut out = flags_ab_a_json(nuevo);
    out["latenciaAplicacionUs"] = json!(latencia_us);
    Ok(out)
}

fn sellar_flags_ab(flags: &mut Value) {
    if !flags.is_object() {
        *flags = json!({});
    }
    let actual = flags_ab_json();
    if let (Some(dst), Some(src)) = (flags.as_object_mut(), actual.as_object()) {
        for (k, v) in src {
            dst.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

#[derive(Default, Clone, Copy)]
struct AcumBench {
    turnos: u64,
    tok_in: u64,
    cache_read: u64,
    tok_ef: f64,
    ediciones: u64,
}

impl AcumBench {
    fn sumar(&mut self, tin: i64, cread: i64, tok_ef: f64, ok: bool, edits: i64) {
        let tin_u = tin.max(0) as u64;
        self.turnos += 1;
        self.tok_in += tin_u;
        self.cache_read += (cread.max(0) as u64).min(tin_u);
        self.tok_ef += tok_ef.max(0.0);
        if ok {
            self.ediciones += edits.max(0) as u64;
        }
    }
    fn cache_hit_pct(&self) -> f64 {
        if self.tok_in > 0 { ((self.cache_read as f64 / self.tok_in as f64) * 1000.0).round() / 10.0 } else { 0.0 }
    }
    fn tok_ef_prom(&self) -> f64 {
        if self.turnos > 0 { ((self.tok_ef / self.turnos as f64) * 10.0).round() / 10.0 } else { 0.0 }
    }
    fn tok_ef_por_edicion(&self) -> Option<f64> {
        (self.ediciones > 0).then(|| ((self.tok_ef / self.ediciones as f64) * 10.0).round() / 10.0)
    }
    fn json(&self) -> Value {
        json!({
            "turnos": self.turnos,
            "cacheHitPct": self.cache_hit_pct(),
            "tokEfectivosProm": self.tok_ef_prom(),
            "edicionesExitosas": self.ediciones,
            "tokEfectivosPorEdicion": self.tok_ef_por_edicion(),
        })
    }
}

fn ahorro_pct(on: &AcumBench, off: &AcumBench) -> Option<f64> {
    if on.turnos == 0 || off.turnos == 0 {
        return None;
    }
    let (a, b) = match (on.tok_ef_por_edicion(), off.tok_ef_por_edicion()) {
        (Some(x), Some(y)) => (x, y),
        _ => (on.tok_ef_prom(), off.tok_ef_prom()),
    };
    (b > 0.0).then(|| (((b - a) / b) * 1000.0).round() / 10.0)
}

pub struct MotorTelemetria {
    operativa: Option<Arc<operativa::Salud>>,
    ruta_db: PathBuf,
    tx: mpsc::Sender<(MensajeWorker, recursos::Reserva)>,
    monitor: Arc<recursos::Monitor>,
    encolados: Arc<AtomicU64>,
    escritos: Arc<AtomicU64>,
    drops: Arc<AtomicU64>,
    ultimo_flush_us: Arc<AtomicU64>,
    lector_lock: Mutex<()>,
    sal_proyecto: Result<Arc<SalProyecto>, String>,
}

impl MotorTelemetria {
    pub fn nuevo() -> Arc<Self> {
        Self::con_ruta(sistema::soporte().join("telemetria.db"))
    }

    pub fn con_ruta(ruta_db: PathBuf) -> Arc<Self> {
        Self::con_ruta_con_mantenimiento(ruta_db, mantenimiento::Mantenimiento::default())
    }

    fn con_ruta_con_mantenimiento(
        ruta_db: PathBuf,
        mut mantenimiento: mantenimiento::Mantenimiento,
    ) -> Arc<Self> {
        let sal_proyecto = SalProyecto::cargar(&ruta_db).map(Arc::new);
        if let Ok(sal) = &sal_proyecto {
            let _ = abrir_conexion_wal(&ruta_db, sal);
        }
        let salud = Arc::new(operativa::Salud::default());
        let mut canal = operativa::Canal::nuevo(&ruta_db, salud.clone());
        let operativa = canal.is_some().then_some(salud);
        let sal_worker = sal_proyecto.clone();
        let (tx, mut rx) = mpsc::channel::<(MensajeWorker, recursos::Reserva)>(CAPACIDAD_CANAL);
        let monitor = Arc::new(recursos::Monitor::default());
        let control = monitor.clone();
        let encolados = Arc::new(AtomicU64::new(0));
        let escritos = Arc::new(AtomicU64::new(0));
        let drops = Arc::new(AtomicU64::new(0));
        let ultimo_flush_us = Arc::new(AtomicU64::new(0));

        let ruta_worker = ruta_db.clone();
        let escritos_w = escritos.clone();
        let flush_us_w = ultimo_flush_us.clone();

        std::thread::Builder::new()
            .name("indeev-telemetria-wal".into())
            .spawn(move || {
                let Ok(sal) = sal_worker else { return };
                let Ok(mut conn) = abrir_conexion_wal(&ruta_worker, &sal) else {
                    return;
                };
                let mut detectores = EstadoDetectoresSesion::default();
                mantenimiento.atender(&mut conn, &ruta_worker);

                loop {
                    let (primero, reserva) = if let Some(v1) = &mut canal {
                        v1.atender(&mut conn, &sal, &control, &mut mantenimiento, &ruta_worker);
                        match rx.try_recv() {
                            Ok(m) => m,
                            Err(mpsc::error::TryRecvError::Empty) => {
                                std::thread::sleep(Duration::from_millis(25));
                                continue;
                            }
                            Err(_) => { v1.apagar(&conn); break; }
                        }
                    } else if let Some(m) = rx.blocking_recv() { m } else { break };
                    let mut lote = Vec::with_capacity(LOTE_MAX_EVENTOS);
                    let mut tiene_barrera = matches!(
                        primero,
                        MensajeWorker::Barrera(_) | MensajeWorker::BarreraSync(_) | MensajeWorker::Compactacion(_, Some(_))
                    );
                    let mut reservas = vec![reserva];
                    lote.push(primero);

                    let deadline = Instant::now() + Duration::from_millis(INTERVALO_FLUSH_MS);
                    while lote.len() < LOTE_MAX_EVENTOS && !tiene_barrera {
                        match rx.try_recv() {
                            Ok((m, r)) => {
                                reservas.push(r);
                                if matches!(
                                    m,
                                    MensajeWorker::Barrera(_) | MensajeWorker::BarreraSync(_) | MensajeWorker::Compactacion(_, Some(_))
                                ) {
                                    tiene_barrera = true;
                                }
                                lote.push(m);
                            }
                            Err(mpsc::error::TryRecvError::Empty) => {
                                if let Some(v1) = &mut canal {
                                    v1.atender(&mut conn, &sal, &control, &mut mantenimiento, &ruta_worker);
                                }
                                let ahora = Instant::now();
                                if ahora >= deadline {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(25).min(deadline - ahora));
                            }
                            Err(mpsc::error::TryRecvError::Disconnected) => break,
                        }
                    }

                    while lote.len() < LOTE_MAX_EVENTOS {
                        match rx.try_recv() {
                            Ok((m, r)) => { reservas.push(r); lote.push(m); }
                            Err(_) => break,
                        }
                    }

                    let mut cantidad = reservas.iter().filter(|r| r.bytes > 0).count() as u64;
                    let bytes = reservas.iter().map(|r| r.bytes).sum::<u64>();

                    let disco = mantenimiento.atender(&mut conn, &ruta_worker);
                    let t0 = Instant::now();
                    if cantidad > 0 && !control.evaluar_lote(disco, bytes, mantenimiento.tope()) {
                        control.excluir(cantidad);
                        continue;
                    }
                    if control.reducido() {
                        let antes = lote.len();
                        lote.retain(|msg| !matches!(msg, MensajeWorker::Memoria(_) | MensajeWorker::Repomap(_)));
                        let omitidos = antes - lote.len();
                        control.excluir(omitidos as u64);
                        cantidad -= omitidos as u64;
                        if lote.is_empty() { continue; }
                    }
                    let ok = procesar_lote_en_sqlite(&mut conn, &mut detectores, lote, &escritos_w, &sal);
                    if cantidad > 0 {
                        control.resultado(ok, cantidad, t0.elapsed().as_micros() as u64);
                    }
                    drop(reservas);
                    asegurar_permisos_0600_db(&ruta_worker);
                    flush_us_w.store(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
                }
            })
            .expect("hilo telemetria wal");

        Arc::new(Self {
            operativa,
            ruta_db,
            monitor,
            tx,
            encolados,
            escritos,
            drops,
            ultimo_flush_us,
            lector_lock: Mutex::new(()),
            sal_proyecto,
        })
    }

    fn emitir_rapido(&self, msg: MensajeWorker) -> bool {
        let reserva = match self.monitor.reservar(&msg) {
            Ok(reserva) => reserva,
            Err(recursos::RechazoReserva::Descartada) => {
                self.drops.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            Err(recursos::RechazoReserva::Repetida) => return false,
        };
        match self.tx.try_send((msg, reserva)) {
            Ok(()) => {
                self.encolados.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(_) => {
                self.drops.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    pub fn registrar_turno(&self, mut input: RegistroTurnoInput) -> Value {
        sellar_flags_ab(&mut input.experimento_flags);
        recursos::acotar_cierre(&mut input);
        let ok = self.emitir_rapido(MensajeWorker::Turno(input));
        json!({
            "encolado": ok,
            "drops": self.drops.load(Ordering::Relaxed),
        })
    }

    pub async fn registrar_compactacion(&self, mut input: RegistroCompactacionInput) -> Result<Value, String> {
        input.snapshot_json = None;
        let (tx_id, rx_id) = oneshot::channel();
        if !self.emitir_rapido(MensajeWorker::Compactacion(input, Some(tx_id))) {
            return Err("Captura suspendida o cola sin espacio".into());
        }
        match tokio::time::timeout(Duration::from_secs(2), rx_id).await {
            Ok(Ok(id)) if id > 0 => Ok(json!({"ok": true, "id": id})),
            Err(_) => Ok(json!({"ok": false, "id": null, "estado": "incierto"})),
            _ => Ok(json!({"ok": false, "id": null, "estado": "sin_confirmacion"})),
        }
    }

    pub fn actualizar_post_relevo(&self, input: ActualizacionPostRelevoInput) -> Value {
        let ok = self.emitir_rapido(MensajeWorker::ActualizarPostRelevo(input));
        json!({ "encolado": ok })
    }

    pub fn registrar_repomap(&self, input: RegistroRepomapInput) -> Value {
        let ok = self.emitir_rapido(MensajeWorker::Repomap(input));
        json!({ "encolado": ok })
    }

    pub fn registrar_memoria(&self, input: RegistroMemoriaInput) -> Value {
        let ok = self.emitir_rapido(MensajeWorker::Memoria(input));
        json!({ "encolado": ok })
    }

    pub async fn flush(&self) {
        let (tx_b, rx_b) = oneshot::channel();

        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            if self.tx.send((MensajeWorker::Barrera(tx_b), Default::default())).await.is_ok() {
                let _ = rx_b.await;
            }
        }).await;
    }

    pub fn flush_bloqueante(&self) {
        let (tx_s, rx_s) = std::sync::mpsc::sync_channel::<()>(1);
        if self.tx.try_send((MensajeWorker::BarreraSync(tx_s),Default::default())).is_ok() {
            let _ = rx_s.recv_timeout(Duration::from_millis(1500));
        }
    }

    fn sal_proyecto(&self) -> Result<&SalProyecto, String> {
        self.sal_proyecto.as_deref().map_err(Clone::clone)
    }

    fn conexion_lectura(&self) -> Result<Connection, String> {
        abrir_conexion_wal(&self.ruta_db, self.sal_proyecto()?)
    }

    pub fn calificar_evento(
        &self,
        tabla: &str,
        id: i64,
        feedback: i32,
        marcar_obsoleta: Option<bool>,
        candidato_id: Option<&str>,
    ) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        let fb = feedback.clamp(-1, 1);
        match tabla {
            "compactacion" | "relevo" => {
                conn.execute(
                    "UPDATE compactacion_eventos SET feedback_humano = ?1 WHERE id = ?2",
                    params![fb, id],
                )
                .map_err(|e| e.to_string())?;
            }
            "memoria" => {
                conn.execute(
                    "UPDATE memoria_eventos SET feedback_humano = ?1 WHERE id = ?2",
                    params![fb, id],
                )
                .map_err(|e| e.to_string())?;
                if let Some(obs) = marcar_obsoleta {
                    let actual: Option<String> = conn
                        .query_row(
                            "SELECT candidatos_json FROM memoria_eventos WHERE id = ?1",
                            params![id],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| e.to_string())?;
                    if let Some(raw) = actual {
                        if let Ok(Value::Array(mut arr)) = serde_json::from_str::<Value>(&raw) {
                            for item in &mut arr {
                                let coincide = match candidato_id {
                                    Some(cid) if !cid.is_empty() => item["id"].as_str() == Some(cid),
                                    _ => true,
                                };
                                if coincide {
                                    item["obsoleta"] = json!(obs);
                                }
                            }
                            let nuevo_json = serde_json::to_string(&arr).unwrap_or(raw);
                            let _ = conn.execute(
                                "UPDATE memoria_eventos SET candidatos_json = ?1 WHERE id = ?2",
                                params![nuevo_json, id],
                            );
                        }
                    }
                }
            }
            "anomalia" => {
                conn.execute(
                    "UPDATE anomalias_harness SET resuelta = ?1 WHERE id = ?2",
                    params![if fb > 0 { 1 } else { 0 }, id],
                )
                .map_err(|e| e.to_string())?;
            }
            _ => return Err(format!("Tabla de calificación desconocida: {tabla}")),
        }
        Ok(json!({ "ok": true, "tabla": tabla, "id": id, "feedback": fb }))
    }

    pub fn purgar(&self, dias: Option<u32>, vaciar_todo: bool) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        if vaciar_todo {
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            operativa::vaciar(&tx).map_err(|e| e.to_string())?;
            tx.execute_batch("DELETE FROM repomap_eventos;
                 DELETE FROM memoria_eventos;
                 DELETE FROM compactacion_eventos;
                 DELETE FROM anomalias_harness;
                 DELETE FROM turnos_metricas;").map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
            if let Some(salud)=&self.operativa { salud.vaciada.store(true,Ordering::Release); }
            return Ok(json!({ "ok": true, "vaciado": true }));
        }
        let d = dias.unwrap_or(RETENCION_DIAS_DEFAULT).clamp(1, 3650);
        let corte = ahora_ms().saturating_sub((d as i64) * 86_400_000);
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut eliminados = operativa::retener(&tx, corte, false).map_err(|e| e.to_string())?;
        for tabla in ["turnos_metricas", "compactacion_eventos", "repomap_eventos", "memoria_eventos", "anomalias_harness"] {
            eliminados += tx.execute(&format!("DELETE FROM {tabla} WHERE ts_ms < ?1"), [corte])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(json!({ "ok": true, "eliminados": eliminados, "dias": d }))
    }

    pub fn dashboard(&self, dias: Option<u32>, proyecto: Option<&str>, proveedor: Option<&str>, proyectos_conocidos: &[String]) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        let desde_ms = match dias {
            Some(0) | None => 0,
            Some(d) => ahora_ms().saturating_sub((d.clamp(1, 3650) as i64) * 86_400_000),
        };
        let sal = self.sal_proyecto()?;
        let proy_f = sal.filtro(proyecto);
        let prov_f = proveedor.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");

        let mut proyectos_disp: Vec<String> = Vec::new();
        if let Ok(mut st) = conn.prepare("SELECT proyecto FROM turnos_metricas WHERE proyecto != ''
            UNION SELECT proyecto FROM compactacion_eventos WHERE proyecto != ''
            UNION SELECT proyecto FROM memoria_eventos WHERE proyecto != ''
            UNION SELECT proyecto FROM repomap_eventos WHERE proyecto != '' ORDER BY proyecto LIMIT 80") {
            if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
                proyectos_disp = rows.flatten().collect();
            }
        }

        let mut st_t = conn
            .prepare(
                "SELECT proveedor, modelo, duracion_ms, tokens_in, tokens_out,
                        cache_read_tokens, cache_write_tokens, ventana_pct_antes, ventana_pct_despues,
                        salud_ctx_score, stale_reads_count, num_reads, num_greps, num_edits,
                        num_errores_tool, ok, experimento_flags, costo_usd, tok_efectivos
                 FROM turnos_metricas
                 WHERE ts_ms >= ?1
                   AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))
                   AND (?3 = '' OR proveedor = ?3)
                 ORDER BY ts_ms DESC
                 LIMIT 10000",
            )
            .map_err(|e| e.to_string())?;

        #[derive(Default)]
        struct AcumBucket {
            turnos: u64,
            turnos_con_error_tool: u64,
            total_errores_tool: u64,
            duracion_acum_ms: u64,
            reads_acum: u64,
        }

        #[derive(Default)]
        struct AcumAb {
            on_turnos: u64,
            on_reads: u64,
            on_cache_in: u64,
            on_cache_hit: u64,
            on_err_tools: u64,
            off_turnos: u64,
            off_reads: u64,
            off_cache_in: u64,
            off_cache_hit: u64,
            off_err_tools: u64,
        }

        let etiquetas_buckets = ["0-25%", "25-50%", "50-70%", "70-85%", "85%+"];
        let mut rot_global: [AcumBucket; 5] = Default::default();
        let mut rot_por_prov: HashMap<String, [AcumBucket; 5]> = HashMap::new();
        let mut ab_por_flag: HashMap<&'static str, AcumAb> = HashMap::new();
        for fk in ["repomap", "relevoHibrido", "masking", "memPush", "alertaRot"] {
            ab_por_flag.insert(fk, AcumAb::default());
        }

        let mut total_turnos = 0u64;
        let mut total_tok_in = 0u64;
        let mut total_tok_out = 0u64;
        let mut total_cache_read = 0u64;
        let mut total_cache_in_elegible = 0u64;
        let mut total_reads = 0u64;
        let mut total_greps = 0u64;
        let mut total_edits = 0u64;
        let mut total_err_tool = 0u64;
        let mut suma_salud = 0.0f64;
        let mut suma_costo = 0.0f64;
        let mut duraciones_ms: Vec<i64> = Vec::new();

        let rows = st_t
            .query_map(params![desde_ms, proy_f, prov_f], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, f64>(7)?,
                    r.get::<_, f64>(8)?,
                    r.get::<_, f64>(9)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, String>(16)?,
                    r.get::<_, f64>(17)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, f64>(18)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut total_tok_ef = 0.0f64;
        let mut ediciones_exitosas = 0u64;
        for fila in rows.flatten() {
            let (prov, _modelo, dur, tin, tout, cread, _cwrite, pct_a, pct_d, salud, n_rd, n_gr, n_ed, n_err, flags_s, costo, ok_i, tok_ef) = fila;
            total_tok_ef += tok_ef.max(0.0);
            if ok_i != 0 {
                ediciones_exitosas += n_ed.max(0) as u64;
            }
            total_turnos += 1;
            let tin_u = tin.max(0) as u64;
            let cread_u = (cread.max(0) as u64).min(tin_u);
            total_tok_in += tin_u;
            total_tok_out += tout.max(0) as u64;
            total_cache_read += cread_u;
            if tin_u > 0 {
                total_cache_in_elegible += tin_u;
            }
            total_reads += n_rd.max(0) as u64;
            total_greps += n_gr.max(0) as u64;
            total_edits += n_ed.max(0) as u64;
            total_err_tool += n_err.max(0) as u64;
            suma_salud += salud;
            suma_costo += costo.max(0.0);
            if dur > 0 {
                duraciones_ms.push(dur);
            }

            let pct_ref = if pct_a > 0.0 { pct_a } else { pct_d };
            let b_idx = if pct_ref < 25.0 {
                0
            } else if pct_ref < 50.0 {
                1
            } else if pct_ref < 70.0 {
                2
            } else if pct_ref < 85.0 {
                3
            } else {
                4
            };
            for destino in [&mut rot_global[b_idx], &mut rot_por_prov.entry(prov.clone()).or_default()[b_idx]] {
                destino.turnos += 1;
                if n_err > 0 {
                    destino.turnos_con_error_tool += 1;
                    destino.total_errores_tool += n_err as u64;
                }
                destino.duracion_acum_ms += dur.max(0) as u64;
                destino.reads_acum += n_rd.max(0) as u64;
            }

            let fv: Value = serde_json::from_str(&flags_s).unwrap_or_else(|_| json!({}));
            let pares_flags = [
                ("repomap", flag_activo(&fv, "repomap") || flag_activo(&fv, "repoMap")),
                ("relevoHibrido", flag_activo(&fv, "relevoHibrido") || flag_activo(&fv, "relevo_hibrido")),
                ("masking", flag_activo(&fv, "masking")),
                ("memPush", flag_activo(&fv, "memPush") || flag_activo(&fv, "mem_push")),
                ("alertaRot", flag_activo(&fv, "alertaRot") || flag_activo(&fv, "alerta_rot")),
            ];
            for (fk, encendido) in pares_flags {
                if let Some(ac) = ab_por_flag.get_mut(fk) {
                    if encendido {
                        ac.on_turnos += 1;
                        ac.on_reads += n_rd.max(0) as u64;
                        ac.on_cache_in += tin_u;
                        ac.on_cache_hit += cread_u;
                        ac.on_err_tools += n_err.max(0) as u64;
                    } else {
                        ac.off_turnos += 1;
                        ac.off_reads += n_rd.max(0) as u64;
                        ac.off_cache_in += tin_u;
                        ac.off_cache_hit += cread_u;
                        ac.off_err_tools += n_err.max(0) as u64;
                    }
                }
            }
        }

        duraciones_ms.sort_unstable();
        let p95_turno_ms = if duraciones_ms.is_empty() {
            0
        } else {
            let idx = ((duraciones_ms.len() as f64 * 0.95).floor() as usize).min(duraciones_ms.len() - 1);
            duraciones_ms[idx]
        };

        let (n_relevos, prom_releidos_3t, prom_ratio_comp, relevos_utiles, relevos_calificados): (i64, f64, Option<f64>, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(AVG(archivos_re_leidos_3t), 0.0),
                        AVG(CASE WHEN tokens_antes>0 AND tokens_despues>0 THEN ratio_compresion END),
                        COALESCE(SUM(CASE WHEN feedback_humano > 0 THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN feedback_humano != 0 THEN 1 ELSE 0 END), 0)
                 FROM compactacion_eventos
                 WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2))) AND (?3 = '' OR proveedor_origen = ?3)",
                params![desde_ms, proy_f, prov_f],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap_or((0, 0.0, None, 0, 0));

        let (n_repomap, edit_hits_sum, edit_tot_sum, lat_ast_vals): (i64, i64, i64, Vec<i64>) = {
            let (c, h, t) = conn
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(edit_hits_en_mapa), 0), COALESCE(SUM(archivos_editados), 0)
                     FROM repomap_eventos
                     WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))",
                    params![desde_ms, proy_f],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap_or((0, 0, 0));
            let mut lats = Vec::new();
            if let Ok(mut st) = conn.prepare("SELECT latencia_ast_ms FROM repomap_eventos WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2))) ORDER BY latencia_ast_ms ASC") {
                if let Ok(rs) = st.query_map(params![desde_ms, proy_f], |r| r.get::<_, i64>(0)) {
                    lats = rs.flatten().collect();
                }
            }
            (c, h, t, lats)
        };
        let p95_ast_ms = if lat_ast_vals.is_empty() {
            0
        } else {
            let idx = ((lat_ast_vals.len() as f64 * 0.95).floor() as usize).min(lat_ast_vals.len() - 1);
            lat_ast_vals[idx]
        };

        let (n_memoria, mem_utiles, mem_calificados, lat_mem_vals): (i64, i64, i64, Vec<i64>) = {
            let (c, u, cal) = conn
                .query_row(
                    "SELECT COUNT(*),
                            COALESCE(SUM(CASE WHEN feedback_humano > 0 THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN feedback_humano != 0 THEN 1 ELSE 0 END), 0)
                     FROM memoria_eventos
                     WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))",
                    params![desde_ms, proy_f],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap_or((0, 0, 0));
            let mut lats = Vec::new();
            if let Ok(mut st) = conn.prepare("SELECT latencia_ms FROM memoria_eventos WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2))) AND latencia_ms IS NOT NULL ORDER BY latencia_ms ASC") {
                if let Ok(rs) = st.query_map(params![desde_ms, proy_f], |r| r.get::<_, i64>(0)) {
                    lats = rs.flatten().collect();
                }
            }
            (c, u, cal, lats)
        };
        let p95_mem_ms = if lat_mem_vals.is_empty() {
            None
        } else {
            let idx = ((lat_mem_vals.len() as f64 * 0.95).floor() as usize).min(lat_mem_vals.len() - 1);
            Some(lat_mem_vals[idx])
        };

        let mut anomalias: Vec<Value> = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, ts_ms, severidad, codigo, COALESCE(conv_id, ''), detalle_json, resuelta
             FROM anomalias_harness
             WHERE ts_ms >= ?1
             ORDER BY ts_ms DESC
             LIMIT 30",
        ) {
            if let Ok(rs) = st.query_map(params![desde_ms], |r| {
                let det_s: String = r.get(5)?;
                let det_v: Value = serde_json::from_str(&det_s).unwrap_or_else(|_| json!({ "mensaje": det_s }));
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "tsMs": r.get::<_, i64>(1)?,
                    "severidad": r.get::<_, String>(2)?,
                    "codigo": r.get::<_, String>(3)?,
                    "convId": r.get::<_, String>(4)?,
                    "detalle": det_v,
                    "resuelta": r.get::<_, i64>(6)? != 0,
                }))
            }) {
                anomalias = rs.flatten().collect();
            }
        }

        let serializar_serie_rot = |arr: &[AcumBucket; 5]| -> Vec<Value> {
            arr.iter()
                .enumerate()
                .map(|(i, b)| {
                    let tasa_err = if b.turnos > 0 {
                        (b.turnos_con_error_tool as f64 / b.turnos as f64) * 100.0
                    } else {
                        0.0
                    };
                    let err_por_turno = if b.turnos > 0 {
                        b.total_errores_tool as f64 / b.turnos as f64
                    } else {
                        0.0
                    };
                    let dur_prom_ms = if b.turnos > 0 { b.duracion_acum_ms / b.turnos } else { 0 };
                    let reads_prom = if b.turnos > 0 { b.reads_acum as f64 / b.turnos as f64 } else { 0.0 };
                    json!({
                        "bucket": etiquetas_buckets[i],
                        "turnos": b.turnos,
                        "tasaErrorPct": (tasa_err * 10.0).round() / 10.0,
                        "erroresPorTurno": (err_por_turno * 100.0).round() / 100.0,
                        "duracionPromMs": dur_prom_ms,
                        "readsProm": (reads_prom * 10.0).round() / 10.0,
                    })
                })
                .collect()
        };

        let mut rot_proveedores = serde_json::Map::new();
        for (k, v) in &rot_por_prov {
            rot_proveedores.insert(k.clone(), Value::Array(serializar_serie_rot(v)));
        }

        let comparativa_ab: Vec<Value> = ["repomap", "relevoHibrido", "masking", "memPush", "alertaRot"]
            .iter()
            .filter_map(|&fk| {
                let ac = ab_por_flag.get(fk)?;
                Some(json!({
                    "flag": fk,
                    "on": {
                        "turnos": ac.on_turnos,
                        "readsPorTurno": if ac.on_turnos > 0 { ((ac.on_reads as f64 / ac.on_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                        "cacheHitPct": if ac.on_cache_in > 0 { ((ac.on_cache_hit as f64 / ac.on_cache_in as f64) * 1000.0).round() / 10.0 } else { 0.0 },
                        "erroresPorTurno": if ac.on_turnos > 0 { ((ac.on_err_tools as f64 / ac.on_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                    },
                    "off": {
                        "turnos": ac.off_turnos,
                        "readsPorTurno": if ac.off_turnos > 0 { ((ac.off_reads as f64 / ac.off_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                        "cacheHitPct": if ac.off_cache_in > 0 { ((ac.off_cache_hit as f64 / ac.off_cache_in as f64) * 1000.0).round() / 10.0 } else { 0.0 },
                        "erroresPorTurno": if ac.off_turnos > 0 { ((ac.off_err_tools as f64 / ac.off_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                    }
                }))
            })
            .collect();

        let cache_hit_pct = if total_cache_in_elegible > 0 {
            ((total_cache_read as f64 / total_cache_in_elegible as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        let edit_recall_pct = if edit_tot_sum > 0 {
            Some(((edit_hits_sum as f64 / edit_tot_sum as f64) * 1000.0).round() / 10.0)
        } else {
            None
        };
        let precision_memoria_pct = if mem_calificados > 0 {
            Some(((mem_utiles as f64 / mem_calificados as f64) * 1000.0).round() / 10.0)
        } else if relevos_calificados > 0 {
            Some(((relevos_utiles as f64 / relevos_calificados as f64) * 1000.0).round() / 10.0)
        } else {
            None
        };

        let tamano_db = fs::metadata(&self.ruta_db).map(|m| m.len()).unwrap_or(0);
        let tok_ef_total = (total_tok_ef * 10.0).round() / 10.0;
        let tok_ef_prom = if total_turnos > 0 { ((total_tok_ef / total_turnos as f64) * 10.0).round() / 10.0 } else { 0.0 };
        let tok_ef_por_edicion: Option<f64> =
            (ediciones_exitosas > 0).then(|| ((total_tok_ef / ediciones_exitosas as f64) * 10.0).round() / 10.0);

        Ok(json!({
            "tokEfectivosTotal": tok_ef_total,
            "tokEfectivosPromedio": tok_ef_prom,
            "tokEfectivosPorEdicionExitosa": tok_ef_por_edicion,
            "flagsAb": flags_ab_json(),
            "kpis": {
                "tokEfectivosTotal": tok_ef_total,
                "tokEfectivosPromedio": tok_ef_prom,
                "tokEfectivosPorEdicionExitosa": tok_ef_por_edicion,
                "edicionesExitosas": ediciones_exitosas,
                "turnos": total_turnos,
                "tokensIn": total_tok_in,
                "tokensOut": total_tok_out,
                "cacheReadTokens": total_cache_read,
                "cacheHitPct": cache_hit_pct,
                "readsPorTurno": if total_turnos > 0 { ((total_reads as f64 / total_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                "grepsPorTurno": if total_turnos > 0 { ((total_greps as f64 / total_turnos as f64) * 100.0).round() / 100.0 } else { 0.0 },
                "editsTotales": total_edits,
                "erroresToolTotales": total_err_tool,
                "saludPromedio": if total_turnos > 0 { ((suma_salud / total_turnos as f64) * 10.0).round() / 10.0 } else { 100.0 },
                "costoUsd": (suma_costo * 10000.0).round() / 10000.0,
                "relevos": n_relevos,
                "amnesiaPostRelevo": (prom_releidos_3t * 100.0).round() / 100.0,
                "ratioCompresionProm": prom_ratio_comp.map(|r| (r*1000.0).round()/1000.0),
                "repomapEventos": n_repomap,
                "editRecallPct": edit_recall_pct,
                "memoriaEventos": n_memoria,
                "memoriaCalificados": mem_calificados,
                "relevosCalificados": relevos_calificados,
                "precisionHumanaPct": precision_memoria_pct,
                "latenciaP95TurnoMs": p95_turno_ms,
                "latenciaP95AstMs": p95_ast_ms,
                "latenciaP95MemoriaMs": p95_mem_ms,
            },
            "curvaRot": {
                "global": serializar_serie_rot(&rot_global),
                "porProveedor": Value::Object(rot_proveedores),
            },
            "comparativaAb": comparativa_ab,
            "anomalias": anomalias,
            "proyectos": sal.catalogo(proyectos_disp, proyectos_conocidos),
            "motor": {
                "encolados": self.encolados.load(Ordering::Relaxed),
                "escritos": self.escritos.load(Ordering::Relaxed),
                "drops": self.drops.load(Ordering::Relaxed) + self.monitor.repeticiones_omitidas(),
                "ultimoFlushUs": self.ultimo_flush_us.load(Ordering::Relaxed),
                "tamanoDbBytes": tamano_db,
                "rutaDb": self.ruta_db.to_string_lossy(),
            }
        }))
    }

    pub fn trazas(&self, filtro_tipo: Option<&str>, conv_id: Option<&str>, limite: Option<usize>) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        let lim = limite.unwrap_or(80).clamp(10, 300) as i64;
        let cid_f = conv_id.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
        let tipo = filtro_tipo.unwrap_or("todos");

        let mut items: Vec<Value> = Vec::new();

        if matches!(tipo, "todos" | "turnos") {
            if let Ok(mut st) = conn.prepare(
                "SELECT id, ts_ms, conv_id, hilo_id, proyecto, proveedor, modelo, duracion_ms,
                        tokens_in, tokens_out, cache_read_tokens, cache_write_tokens,
                        ventana_pct_antes, ventana_pct_despues, salud_ctx_score, stale_reads_count,
                        num_reads, num_greps, num_edits, num_errores_tool, ok, experimento_flags, error_resumen,
                        tok_efectivos, turno_clave,
                        (SELECT COUNT(*) FROM compactacion_eventos c WHERE c.turno_clave = t.turno_clave),
                        (SELECT SUM(m.tokens_inyectados) FROM memoria_eventos m
                          WHERE m.turno_clave = t.turno_clave AND m.modo = 'push')
                 FROM turnos_metricas t
                 WHERE (?1 = '' OR conv_id = ?1)
                 ORDER BY ts_ms DESC LIMIT ?2",
            ) {
                if let Ok(rs) = st.query_map(params![cid_f, lim], |r| {
                    let fl_s: String = r.get(21)?;
                    let fl_v: Value = serde_json::from_str(&fl_s).unwrap_or_else(|_| json!({}));
                    let tin = r.get::<_, i64>(8)?.max(0);
                    let cread = r.get::<_, i64>(10)?.max(0);
                    let cache_pct = if tin > 0 {
                        ((cread as f64 / tin as f64) * 1000.0).round() / 10.0
                    } else {
                        0.0
                    };
                    Ok(json!({
                        "clase": "turno",
                        "id": r.get::<_, i64>(0)?,
                        "tsMs": r.get::<_, i64>(1)?,
                        "convId": r.get::<_, String>(2)?,
                        "hiloId": r.get::<_, String>(3)?,
                        "proyecto": r.get::<_, String>(4)?,
                        "proveedor": r.get::<_, String>(5)?,
                        "modelo": r.get::<_, String>(6)?,
                        "duracionMs": r.get::<_, i64>(7)?,
                        "tokensIn": tin,
                        "tokensOut": r.get::<_, i64>(9)?,
                        "cacheReadTokens": cread,
                        "cacheWriteTokens": r.get::<_, i64>(11)?,
                        "cacheHitPct": cache_pct,
                        "ventanaPctAntes": r.get::<_, f64>(12)?,
                        "ventanaPctDespues": r.get::<_, f64>(13)?,
                        "saludCtxScore": r.get::<_, f64>(14)?,
                        "staleReads": r.get::<_, i64>(15)?,
                        "numReads": r.get::<_, i64>(16)?,
                        "numGreps": r.get::<_, i64>(17)?,
                        "numEdits": r.get::<_, i64>(18)?,
                        "numErroresTool": r.get::<_, i64>(19)?,
                        "ok": r.get::<_, i64>(20)? != 0,
                        "experimentoFlags": fl_v,
                        "turnoClave": r.get::<_, Option<String>>(24)?,
                        "compactaciones": r.get::<_, i64>(25)?,
                        "tokensInyectados": r.get::<_, Option<i64>>(26)?,
                        "tokEfectivos": r.get::<_, f64>(23)?,
                        "tok_efectivos": r.get::<_, f64>(23)?,
                    }))
                }) {
                    items.extend(rs.flatten());
                }
            }
        }

        if matches!(tipo, "todos" | "relevos") {
            if let Ok(mut st) = conn.prepare(
                "SELECT id, ts_ms, conv_id, proyecto, proveedor_origen, proveedor_destino, tipo,
                        NULLIF(tokens_antes,0), NULLIF(tokens_despues,0), CASE WHEN tokens_antes>0 AND tokens_despues>0 THEN ratio_compresion END, latencia_ms,
                        archivos_re_leidos_3t, errores_en_3t, correccion_humana_3t,
                        turno_clave, feedback_humano
                 FROM compactacion_eventos
                 WHERE (?1 = '' OR conv_id = ?1)
                 ORDER BY ts_ms DESC LIMIT ?2",
            ) {
                if let Ok(rs) = st.query_map(params![cid_f, lim], |r| {
                    Ok(json!({
                        "clase": "relevo",
                        "id": r.get::<_, i64>(0)?,
                        "tsMs": r.get::<_, i64>(1)?,
                        "convId": r.get::<_, String>(2)?,
                        "proyecto": r.get::<_, String>(3)?,
                        "proveedor": r.get::<_, String>(4)?,
                        "proveedorDestino": r.get::<_, String>(5)?,
                        "subtipo": r.get::<_, String>(6)?,
                        "tokensAntes": r.get::<_, Option<i64>>(7)?,
                        "tokensDespues": r.get::<_, Option<i64>>(8)?,
                        "ratioCompresion": r.get::<_, Option<f64>>(9)?,
                        "latenciaMs": r.get::<_, Option<i64>>(10)?,
                        "archivosReLeidos3t": r.get::<_, i64>(11)?,
                        "erroresEn3t": r.get::<_, i64>(12)?,
                        "correccionHumana3t": r.get::<_, i64>(13)?,
                        "turnoClave": r.get::<_, Option<String>>(14)?,
                        "feedbackHumano": r.get::<_, i64>(15)?,
                    }))
                }) {
                    items.extend(rs.flatten());
                }
            }
        }

        if matches!(tipo, "todos" | "memoria") {
            if let Ok(mut st) = conn.prepare(
                "SELECT m.id, m.ts_ms, t.id, m.proyecto, m.modo, m.turno_clave,
                        m.latencia_ms, m.candidatos_json, m.tokens_inyectados,
                        CASE WHEN t.tokens_in > 0 THEN ROUND(1000.0 * t.cache_read_tokens / t.tokens_in) / 10.0
                             ELSE m.cache_hit_pct_turno END, m.feedback_humano
                 FROM memoria_eventos m
                 LEFT JOIN turnos_metricas t ON t.turno_clave = m.turno_clave OR t.id = m.turno_id
                 WHERE (?2 = '' OR t.conv_id = ?2)
                 ORDER BY m.ts_ms DESC LIMIT ?1",
            ) {
                if let Ok(rs) = st.query_map(params![lim, cid_f], |r| {
                    let cd_s: String = r.get(7)?;
                    let cd_v: Value = serde_json::from_str(&cd_s).unwrap_or_else(|_| json!([]));
                    Ok(json!({
                        "clase": "memoria",
                        "id": r.get::<_, i64>(0)?,
                        "tsMs": r.get::<_, i64>(1)?,
                        "turnoId": r.get::<_, Option<i64>>(2)?,
                        "proyecto": r.get::<_, String>(3)?,
                        "modo": r.get::<_, String>(4)?,
                        "turnoClave": r.get::<_, Option<String>>(5)?,
                        "latenciaMs": r.get::<_, Option<i64>>(6)?,
                        "candidatos": candidatos_metrica(&cd_v),
                        "tokensInyectados": r.get::<_, i64>(8)?,
                        "cacheHitPctTurno": r.get::<_, Option<f64>>(9)?,
                        "feedbackHumano": r.get::<_, i64>(10)?,
                    }))
                }) {
                    items.extend(rs.flatten());
                }
            }
        }

        items.sort_by(|a, b| b["tsMs"].as_i64().unwrap_or(0).cmp(&a["tsMs"].as_i64().unwrap_or(0)));
        if items.len() > lim as usize {
            items.truncate(lim as usize);
        }

        Ok(json!({ "trazas": items }))
    }

    pub fn benchmark_flags(&self, dias: Option<u32>, proyecto: Option<&str>) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap_or_else(|e| e.into_inner());
        let conn = self.conexion_lectura()?;
        let desde = desde_ms_por_dias(dias);
        let proy = self.sal_proyecto()?.filtro(proyecto);
        let mut st = conn
            .prepare(
                "SELECT tokens_in, cache_read_tokens, tok_efectivos, ok, num_edits, experimento_flags
                 FROM turnos_metricas
                 WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))
                 ORDER BY ts_ms DESC LIMIT 20000",
            )
            .map_err(|e| e.to_string())?;
        let filas = st
            .query_map(params![desde, proy], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut global = AcumBench::default();
        let mut on = [AcumBench::default(); 5];
        let mut off = [AcumBench::default(); 5];
        for (tin, cread, tok_ef, ok, edits, flags_s) in filas.flatten() {
            global.sumar(tin, cread, tok_ef, ok, edits);
            let fv: Value = serde_json::from_str(&flags_s).unwrap_or_else(|_| json!({}));
            for (i, f) in FLAGS_AB.iter().enumerate() {
                if fv.get(*f).is_some_and(|v| !v.is_null()) {
                    if flag_activo(&fv, f) {
                        on[i].sumar(tin, cread, tok_ef, ok, edits);
                    } else {
                        off[i].sumar(tin, cread, tok_ef, ok, edits);
                    }
                }
            }
        }
        let por_flag: Vec<Value> = FLAGS_AB
            .iter()
            .enumerate()
            .map(|(i, f)| {
                json!({
                    "flag": f,
                    "on": on[i].json(),
                    "off": off[i].json(),
                    "ahorroPct": ahorro_pct(&on[i], &off[i]),
                })
            })
            .collect();
        Ok(json!({
            "dias": dias,
            "proyecto": if proy.is_empty() { Value::Null } else { json!(proy) },
            "flagsActuales": flags_ab_json(),
            "resumenGlobal": {
                "turnosTotales": global.turnos,
                "tokEfectivosTotal": (global.tok_ef * 10.0).round() / 10.0,
                "tokEfectivosProm": global.tok_ef_prom(),
                "cacheHitPctProm": global.cache_hit_pct(),
                "edicionesExitosas": global.ediciones,
                "tokEfectivosPorEdicion": global.tok_ef_por_edicion(),
            },
            "porFlag": por_flag,
        }))
    }

    pub fn replay_offline(&self, p: &ParametrosReplayInput) -> Result<Value, String> {
        let t0 = Instant::now();
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;

        let mut st_m = conn
            .prepare(
                "SELECT candidatos_json, feedback_humano FROM memoria_eventos
                 WHERE feedback_humano != 0 AND ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))",
            )
            .map_err(|e| e.to_string())?;
        let replay_desde = desde_ms_por_dias(p.dias);
        let replay_proy = self.sal_proyecto()?.filtro(p.proyecto.as_deref());

        let (mut act_tp, mut act_fp, mut act_fn, mut act_tn) = (0u64, 0u64, 0u64, 0u64);
        let (mut sim_tp, mut sim_fp, mut sim_fn, mut sim_tn) = (0u64, 0u64, 0u64, 0u64);
        let mut total_mem_etiquetados = 0u64;

        let suma_pesos = (p.peso_bm25.max(0.0) + p.peso_vector.max(0.0)).max(1e-6);
        let w_bm = p.peso_bm25.max(0.0) / suma_pesos;
        let w_vec = p.peso_vector.max(0.0) / suma_pesos;
        let decay_d = p.decay_dias.max(1.0);
        let max_tok = p.max_tokens.max(50) as u64;

        let rows_m = st_m
            .query_map(params![replay_desde, replay_proy], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;

        for row in rows_m.flatten() {
            let (cands_s, fb) = row;
            let es_util = fb > 0;
            total_mem_etiquetados += 1;
            let arr = serde_json::from_str::<Value>(&cands_s)
                .ok()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();

            let inyectado_actual = arr.is_empty()
                || arr
                    .iter()
                    .any(|c| (c["inyectado"] == true || c["inyectada"] == true) && c["obsoleta"] != true);

            let mut presupuesto = 0u64;
            let mut inyectado_sim = false;
            if arr.is_empty() {
                inyectado_sim = p.umbral_push <= 0.80;
            } else {
                let mut scores: Vec<(f64, u64)> = arr
                    .iter()
                    .filter(|c| c["obsoleta"] != true)
                    .map(|c| {
                        let bm = c["bm25"].as_f64().unwrap_or_else(|| c["rrf"].as_f64().unwrap_or(0.0));
                        let vc = c["vec"].as_f64().unwrap_or_else(|| c["rrf"].as_f64().unwrap_or(0.0));
                        let edad = c["edad_dias"].as_f64().unwrap_or(0.0).max(0.0);
                        let factor_decay = (-edad / decay_d).exp();
                        let sc = (w_bm * bm + w_vec * vc) * factor_decay;
                        let toks = c["tokens"].as_u64().unwrap_or(120);
                        (sc, toks)
                    })
                    .collect();
                scores.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                for (sc, toks) in scores {
                    if sc >= p.umbral_push && presupuesto + toks <= max_tok {
                        inyectado_sim = true;
                        presupuesto += toks;
                    }
                }
            }

            match (inyectado_actual, es_util) {
                (true, true) => act_tp += 1,
                (true, false) => act_fp += 1,
                (false, true) => act_fn += 1,
                (false, false) => act_tn += 1,
            }
            match (inyectado_sim, es_util) {
                (true, true) => sim_tp += 1,
                (true, false) => sim_fp += 1,
                (false, true) => sim_fn += 1,
                (false, false) => sim_tn += 1,
            }
        }

        let metricas_clasif = |tp: u64, fp: u64, fn_c: u64, tn: u64| -> Value {
            if tp+fp+fn_c+tn==0 {return json!({"tp":0,"fp":0,"fn":0,"tn":0,"precision":null,"recall":null,"f1":null});}
            let prec = if tp + fp > 0 { (tp as f64) / ((tp + fp) as f64) * 100.0 } else { 100.0 };
            let rec = if tp + fn_c > 0 { (tp as f64) / ((tp + fn_c) as f64) * 100.0 } else { 100.0 };
            let f1 = if prec + rec > 0.0 { 2.0 * prec * rec / (prec + rec) } else { 0.0 };
            json!({
                "tp": tp,
                "fp": fp,
                "fn": fn_c,
                "tn": tn,
                "precision": (prec * 10.0).round() / 10.0,
                "recall": (rec * 10.0).round() / 10.0,
                "f1": (f1 * 10.0).round() / 10.0,
            })
        };

        let m_act = metricas_clasif(act_tp, act_fp, act_fn, act_tn);
        let m_sim = metricas_clasif(sim_tp, sim_fp, sim_fn, sim_tn);

        let rot_umbral_pct = p.rot_alerta_pct.unwrap_or(60.0).clamp(30.0, 95.0);
        let w_stale = p.rot_peso_stale.unwrap_or(0.25).clamp(0.0, 0.8);
        let w_ruido = p.rot_peso_ruido.unwrap_or(0.15).clamp(0.0, 0.8);
        let w_vol = (1.0 - w_stale - w_ruido).clamp(0.2, 0.9);

        let mut turnos_eval = 0u64;
        let mut degradados_reales = 0u64;
        let mut degradados_anticipados_sim = 0u64;
        let mut degradados_anticipados_82 = 0u64;
        let mut alertas_totales_sim = 0u64;

        if let Ok(mut st_r) = conn.prepare(
            "SELECT ventana_pct_antes, stale_reads_count, num_reads, num_errores_tool
             FROM turnos_metricas WHERE ts_ms >= ?1 AND (?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))
             ORDER BY ts_ms DESC LIMIT 5000",
        ) {
            if let Ok(rs) = st_r.query_map(params![replay_desde, replay_proy], |r| {
                Ok((
                    r.get::<_, f64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            }) {
                for (pct_a, stale, reads, errs) in rs.flatten() {
                    turnos_eval += 1;
                    let es_degradado = errs >= 2;
                    if es_degradado {
                        degradados_reales += 1;
                        if pct_a >= 82.0 {
                            degradados_anticipados_82 += 1;
                        }
                    }
                    let presion_sim = w_vol * pct_a
                        + w_stale * ((stale.max(0) as f64) * 25.0).min(100.0)
                        + w_ruido * ((reads.max(0) as f64) * 10.0).min(100.0);
                    let umbral_equivalente = w_vol * rot_umbral_pct + (w_stale + w_ruido) * 35.0;
                    if pct_a >= rot_umbral_pct || presion_sim >= umbral_equivalente {
                        alertas_totales_sim += 1;
                        if es_degradado {
                            degradados_anticipados_sim += 1;
                        }
                    }
                }
            }
        }

        let r10 = |x: f64| (x * 10.0).round() / 10.0;
        let diferencia = |campo: &str| m_sim[campo].as_f64().zip(m_act[campo].as_f64()).map(|(a,b)|r10(a-b));
        Ok(json!({
            "duracionUs": t0.elapsed().as_micros() as u64,
            "memoria": {
                "totalEtiquetados": total_mem_etiquetados,
                "actual": m_act,
                "simulado": m_sim,
                "delta": {
                    "precision": diferencia("precision"),
                    "recall": diferencia("recall"),
                    "f1": diferencia("f1"),
                }
            },
            "contextRotSim": {
                "turnosEvaluados": turnos_eval,
                "turnosDegradados": degradados_reales,
                "anticipadosFijo82": degradados_anticipados_82,
                "anticipadosSimulado": degradados_anticipados_sim,
                "alertasTotalesSim": alertas_totales_sim,
                "coberturaRotPct": (degradados_reales > 0).then(|| r10((degradados_anticipados_sim as f64 / degradados_reales as f64) * 100.0))
            }
        }))
    }

    pub fn exportar_jsonl(&self, destino_dir: Option<&str>) -> Result<Value, String> {
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        let base_dir = match destino_dir.map(str::trim).filter(|s| !s.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => sistema::soporte().join("exports-telemetria"),
        };
        fs::create_dir_all(&base_dir).map_err(|e| format!("No se pudo crear carpeta de exportación: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&base_dir, fs::Permissions::from_mode(0o700));

        self.comprobar_exportacion(&base_dir, 1 << 20)?;
        let escribir_jsonl = |nombre: &str, filas: Vec<Value>| -> Result<(String, usize), String> {
            let ruta = base_dir.join(nombre);
            let mut f = fs::File::create(&ruta).map_err(|e| format!("No se pudo crear {nombre}: {e}"))?;
            #[cfg(unix)]
            let _ = fs::set_permissions(&ruta, fs::Permissions::from_mode(0o600));
            let mut count = 0usize;
            let mut margen = 0u64;
            for fila in filas {
                let limpia = sanitizar_json_telemetria(&fila);
                let linea = serde_json::to_string(&limpia).unwrap_or_else(|_| "{}".into());
                let longitud=linea.len() as u64+1;
                if longitud>margen {
                    margen=longitud.max(1<<20);
                    self.comprobar_exportacion(&base_dir,margen)?;
                }
                margen-=longitud;
                writeln!(f, "{linea}").map_err(|e| e.to_string())?;
                count += 1;
            }
            Ok((ruta.to_string_lossy().into_owned(), count))
        };

        let mut filas_turnos = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, ts_ms, conv_id, proyecto, proveedor, modelo, duracion_ms,
                    tokens_in, tokens_out, cache_read_tokens, cache_write_tokens,
                    ventana_pct_antes, ventana_pct_despues, salud_ctx_score, stale_reads_count,
                    num_reads, num_greps, num_edits, num_errores_tool, ok, experimento_flags, turno_clave, tok_efectivos
             FROM turnos_metricas ORDER BY ts_ms ASC",
        ) {
            if let Ok(rs) = st.query_map([], |r| {
                let fl_s: String = r.get(20)?;
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "ts_ms": r.get::<_, i64>(1)?,
                    "conv_id": r.get::<_, String>(2)?,
                    "proyecto": r.get::<_, String>(3)?,
                    "proveedor": r.get::<_, String>(4)?,
                    "modelo": r.get::<_, String>(5)?,
                    "duracion_ms": r.get::<_, i64>(6)?,
                    "tokens_in": r.get::<_, i64>(7)?,
                    "tokens_out": r.get::<_, i64>(8)?,
                    "cache_read_tokens": r.get::<_, i64>(9)?,
                    "cache_write_tokens": r.get::<_, i64>(10)?,
                    "ventana_pct_antes": r.get::<_, f64>(11)?,
                    "ventana_pct_despues": r.get::<_, f64>(12)?,
                    "salud_ctx_score": r.get::<_, f64>(13)?,
                    "stale_reads_count": r.get::<_, i64>(14)?,
                    "num_reads": r.get::<_, i64>(15)?,
                    "num_greps": r.get::<_, i64>(16)?,
                    "num_edits": r.get::<_, i64>(17)?,
                    "num_errores_tool": r.get::<_, i64>(18)?,
                    "ok": r.get::<_, i64>(19)? != 0,
                    "experimento_flags": serde_json::from_str::<Value>(&fl_s).unwrap_or_else(|_| json!({})),
                    "turno_clave": r.get::<_, Option<String>>(21)?,
                    "tok_efectivos": r.get::<_, f64>(22)?,
                }))
            }) {
                filas_turnos = rs.flatten().collect();
            }
        }

        let mut filas_relevos = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, ts_ms, conv_id, proyecto, proveedor_origen, proveedor_destino, tipo,
                    NULLIF(tokens_antes,0), NULLIF(tokens_despues,0), CASE WHEN tokens_antes>0 AND tokens_despues>0 THEN ratio_compresion END, latencia_ms,
                    archivos_re_leidos_3t, errores_en_3t, correccion_humana_3t,
                    turno_clave, feedback_humano
             FROM compactacion_eventos ORDER BY ts_ms ASC",
        ) {
            if let Ok(rs) = st.query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "ts_ms": r.get::<_, i64>(1)?,
                    "conv_id": r.get::<_, String>(2)?,
                    "proyecto": r.get::<_, String>(3)?,
                    "proveedor_origen": r.get::<_, String>(4)?,
                    "proveedor_destino": r.get::<_, String>(5)?,
                    "tipo": r.get::<_, String>(6)?,
                    "tokens_antes": r.get::<_, Option<i64>>(7)?,
                    "tokens_despues": r.get::<_, Option<i64>>(8)?,
                    "ratio_compresion": r.get::<_, Option<f64>>(9)?,
                    "latencia_ms": r.get::<_, Option<i64>>(10)?,
                    "archivos_re_leidos_3t": r.get::<_, i64>(11)?,
                    "errores_en_3t": r.get::<_, i64>(12)?,
                    "correccion_humana_3t": r.get::<_, i64>(13)?,
                    "turno_clave": r.get::<_, Option<String>>(14)?,
                    "feedback_humano": r.get::<_, i64>(15)?,
                }))
            }) {
                filas_relevos = rs.flatten().collect();
            }
        }

        let mut filas_mem = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, ts_ms, proyecto, modo, turno_clave, latencia_ms,
                    candidatos_json, tokens_inyectados, cache_hit_pct_turno, feedback_humano
             FROM memoria_eventos ORDER BY ts_ms ASC",
        ) {
            if let Ok(rs) = st.query_map([], |r| {
                let cd_s: String = r.get(6)?;
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "ts_ms": r.get::<_, i64>(1)?,
                    "proyecto": r.get::<_, String>(2)?,
                    "modo": r.get::<_, String>(3)?,
                    "turno_clave": r.get::<_, Option<String>>(4)?,
                    "latencia_ms": r.get::<_, Option<i64>>(5)?,
                    "candidatos": candidatos_metrica(&serde_json::from_str::<Value>(&cd_s).unwrap_or_default()),
                    "tokens_inyectados": r.get::<_, i64>(7)?,
                    "cache_hit_pct_turno": r.get::<_, Option<f64>>(8)?,
                    "feedback_humano": r.get::<_, i64>(9)?,
                }))
            }) {
                filas_mem = rs.flatten().collect();
            }
        }

        let (r_t, n_t) = escribir_jsonl("eval-turnos.jsonl", filas_turnos)?;
        let (r_r, n_r) = escribir_jsonl("eval-relevos.jsonl", filas_relevos)?;
        let (r_m, n_m) = escribir_jsonl("eval-memoria.jsonl", filas_mem)?;

        Ok(json!({
            "ok": true,
            "carpeta": base_dir.to_string_lossy(),
            "archivos": [
                { "nombre": "eval-turnos.jsonl", "ruta": r_t, "filas": n_t },
                { "nombre": "eval-relevos.jsonl", "ruta": r_r, "filas": n_r },
                { "nombre": "eval-memoria.jsonl", "ruta": r_m, "filas": n_m },
            ]
        }))
    }

    pub fn generar_reporte_anomalias(&self, dias: Option<u32>) -> Result<Value, String> {
        let dash = self.dashboard(dias, None, None, &[])?;
        let _g = self.lector_lock.lock().unwrap();
        let conn = self.conexion_lectura()?;
        let desde_ms = match dias {
            Some(0) | None => 0,
            Some(d) => ahora_ms().saturating_sub((d.clamp(1, 3650) as i64) * 86_400_000),
        };

        let mut peores_turnos: Vec<String> = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, proveedor, modelo, proyecto, ventana_pct_antes, num_errores_tool, num_reads, tokens_in, cache_read_tokens
             FROM turnos_metricas
             WHERE ts_ms >= ?1
             ORDER BY (num_errores_tool * 25 + num_reads * 2) DESC, duracion_ms DESC
             LIMIT 5",
        ) {
            if let Ok(rs) = st.query_map(params![desde_ms], |r| {
                let tin = r.get::<_, i64>(7)?.max(0);
                let cread = r.get::<_, i64>(8)?.max(0);
                let ch = if tin > 0 { (cread as f64 / tin as f64) * 100.0 } else { 0.0 };
                Ok(format!(
                    "- Turno #{}: `{}/{}` en `{}` · ventana {:.0}% · {} errores tool · {} reads · Prompt Cache {:.1}% ({} in)",
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    ch,
                    tin
                ))
            }) {
                peores_turnos = rs.flatten().collect();
            }
        }

        let mut peores_relevos: Vec<String> = Vec::new();
        if let Ok(mut st) = conn.prepare(
            "SELECT id, tipo, proveedor_origen, proveedor_destino, archivos_re_leidos_3t, errores_en_3t, CASE WHEN tokens_antes>0 AND tokens_despues>0 THEN ratio_compresion END, feedback_humano
             FROM compactacion_eventos
             WHERE ts_ms >= ?1
             ORDER BY archivos_re_leidos_3t DESC, errores_en_3t DESC
             LIMIT 5",
        ) {
            if let Ok(rs) = st.query_map(params![desde_ms], |r| {
                Ok(format!(
                    "- Relevo #{} (`{}`, `{}` -> `{}`): {} re-lecturas en 3t · {} errores en 3t · ratio {} · feedback {}",
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<f64>>(6)?.map(|v|format!("{v:.2}")).unwrap_or_else(||"sin medición".into()),
                    r.get::<_, i64>(7)?,
                ))
            }) {
                peores_relevos = rs.flatten().collect();
            }
        }

        let anom_lines: Vec<String> = dash["anomalias"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a["resuelta"] != true)
            .take(6)
            .map(|a| {
                format!(
                    "- [{}] `{}` (conv `{}`): {}",
                    a["severidad"].as_str().unwrap_or("warn"),
                    a["codigo"].as_str().unwrap_or("?"),
                    a["convId"].as_str().unwrap_or("-"),
                    a["detalle"]["mensaje"].as_str().unwrap_or("")
                )
            })
            .collect();

        let k = &dash["kpis"];
        let prompt = format!(
            "[Diagnóstico de Telemetría del Harness · Lab Dev]\n\n\
             Analiza las siguientes métricas reales capturadas en SQLite local y propón ajustes concretos de umbrales o mejoras quirúrgicas en el motor de contexto/compactación de `indeev-code`:\n\n\
             ### 1. Línea base del periodo\n\
             - Turnos medidos: **{}** · Salud de contexto promedio: **{}/100**\n\
             - Prompt Cache Hit global: **{}%** · Reads/turno: **{}** · Greps/turno: **{}**\n\
             - Relevos medidos: **{}** · Amnesia post-relevo (archivos re-leídos en 3t): **{}**\n\
             - Latencia p95 de turno: **{} ms** · Eventos no admitidos por el escritor: **{}**\n\n\
             ### 2. Anomalías activas detectadas\n{}\n\n\
             ### 3. Los 5 turnos con mayor fricción / lecturas / errores\n{}\n\n\
             ### 4. Los 5 relevos / compactaciones con mayor re-lectura posterior\n{}",
            k["turnos"].as_u64().unwrap_or(0),
            k["saludPromedio"].as_f64().unwrap_or(100.0),
            k["cacheHitPct"].as_f64().unwrap_or(0.0),
            k["readsPorTurno"].as_f64().unwrap_or(0.0),
            k["grepsPorTurno"].as_f64().unwrap_or(0.0),
            k["relevos"].as_i64().unwrap_or(0),
            k["amnesiaPostRelevo"].as_f64().unwrap_or(0.0),
            k["latenciaP95TurnoMs"].as_i64().unwrap_or(0),
            dash["motor"]["drops"].as_u64().unwrap_or(0),
            if anom_lines.is_empty() { "- Sin anomalías activas registradas en este periodo.".into() } else { anom_lines.join("\n") },
            if peores_turnos.is_empty() { "- Aún no hay turnos registrados.".into() } else { peores_turnos.join("\n") },
            if peores_relevos.is_empty() { "- Aún no hay relevos registrados.".into() } else { peores_relevos.join("\n") },
        );

        Ok(json!({
            "prompt": sanitizar_texto_telemetria(&prompt),
            "turnos": k["turnos"].as_u64().unwrap_or(0),
            "anomaliasActivas": anom_lines.len(),
        }))
    }
}

pub(super) fn diagnostico_mcp(base: &Path, accion: &str, datos: &Value) -> Result<Value, String> {
    let dias = datos["dias"].as_i64().unwrap_or(7).clamp(1, 365);
    let limite = datos["limite"].as_i64().unwrap_or(50).clamp(1, 100);
    let desde = ahora_ms().saturating_sub(dias * 86_400_000);
    let ruta = base.join("telemetria.db");
    if !ruta.exists() {
        return Ok(json!({"items":[],"dias":dias,"limite":limite}));
    }
    let proyecto = match datos["proyecto"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) if r.len() <= 4096 => {
            let sal = ruta.with_file_name("telemetria-proyecto.sal");
            let legado = digest_proyecto(r, "proyecto-").map(|_| r.to_owned())
                .unwrap_or_else(|| huella_telemetria("proyecto", r));
            let actual = if sal.is_file() { SalProyecto::cargar(&ruta)?.hash(r) } else { r.to_owned() };
            json!([r, legado, actual]).to_string()
        }
        Some(_) => return Err("Filtro proyecto demasiado largo.".into()),
        None => "[]".into(),
    };
    let conn = Connection::open_with_flags(&ruta, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "Telemetría no disponible.")?;
    conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|_| "Telemetría no disponible.")?;
    let filtro = "(?2 = '[]' OR proyecto IN (SELECT value FROM json_each(?2)))";
    let items = if accion == "telemetria_anomalias" {
        let mut st = conn.prepare(
            "SELECT ts_ms, codigo, severidad, resuelta FROM anomalias_harness a
             WHERE ts_ms >= ?1 AND (?2 = '[]' OR (
               EXISTS (SELECT 1 FROM turnos_metricas t WHERE t.conv_id = a.conv_id
                       AND t.proyecto IN (SELECT value FROM json_each(?2)))
               AND NOT EXISTS (SELECT 1 FROM turnos_metricas t WHERE t.conv_id = a.conv_id
                       AND t.proyecto NOT IN (SELECT value FROM json_each(?2)))
             )) ORDER BY ts_ms DESC, id DESC LIMIT ?3",
        ).map_err(|_| "Anomalías no disponibles.")?;
        let filas = st.query_map(params![desde, proyecto, limite], |r| {
            let codigo: String = r.get(1)?;
            let codigo = match codigo.as_str() {
                "CACHE_DROP" | "THRASHING_READ" | "HIGH_ROT" | "RELEVO_AMNESIA" => codigo.as_str(),
                _ => "OTRA",
            };
            let sev: String = r.get(2)?;
            let severidad = match sev.as_str() {
                "info" | "warn" | "error" | "crit" => sev.as_str(),
                _ => "warn",
            };
            Ok(json!({"tsMs":r.get::<_, i64>(0)?,"codigo":codigo,"severidad":severidad,"resuelta":r.get::<_, bool>(3)?}))
        }).map_err(|_| "Anomalías no disponibles.")?;
        filas.collect::<rusqlite::Result<Vec<_>>>().map_err(|_| "Anomalías no disponibles.")?
    } else {
        let sql = format!(
            "SELECT clase, ts_ms, duracion, entrada, salida, errores FROM (
               SELECT 'turno' clase, id, ts_ms, duracion_ms duracion, tokens_in entrada, tokens_out salida, num_errores_tool errores
                 FROM turnos_metricas WHERE ts_ms >= ?1 AND {filtro}
               UNION ALL
               SELECT 'relevo', id, ts_ms, latencia_ms, tokens_antes, tokens_despues, errores_en_3t
                 FROM compactacion_eventos WHERE ts_ms >= ?1 AND {filtro}
               UNION ALL
               SELECT 'repomap', id, ts_ms, latencia_ast_ms, NULL, tokens_mapa, NULL
                 FROM repomap_eventos WHERE ts_ms >= ?1 AND {filtro}
               UNION ALL
               SELECT 'memoria', id, ts_ms, latencia_ms, NULL, tokens_inyectados, NULL
                 FROM memoria_eventos WHERE ts_ms >= ?1 AND {filtro}
             ) ORDER BY ts_ms DESC, clase, id DESC LIMIT ?3"
        );
        let mut st = conn.prepare(&sql).map_err(|_| "Trazas no disponibles.")?;
        let filas = st.query_map(params![desde, proyecto, limite], |r| {
            Ok(json!({"clase":r.get::<_, String>(0)?,"tsMs":r.get::<_, i64>(1)?,"latenciaMs":r.get::<_, i64>(2)?,
                "tokensEntrada":r.get::<_, Option<i64>>(3)?,"tokensSalida":r.get::<_, Option<i64>>(4)?,
                "errores":r.get::<_, Option<i64>>(5)?}))
        }).map_err(|_| "Trazas no disponibles.")?;
        filas.collect::<rusqlite::Result<Vec<_>>>().map_err(|_| "Trazas no disponibles.")?
    };
    Ok(json!({"items":items,"dias":dias,"limite":limite}))
}
