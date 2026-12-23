//! Bitácora operativa local, rotada y sin secretos.

#![forbid(unsafe_code)]

use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::io::Write as _;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use super::telemetria::{sanitizar_json, sanitizar_texto};

pub const MAX_BYTES_POR_ARCHIVO: u64 = 5 * 1024 * 1024;
pub const MAX_ARCHIVOS: usize = 5;
pub const RETENCION_SEGURIDAD_DIAS: i64 = 90;
pub const RETENCION_ORQUESTACION_DIAS: i64 = 30;
const NOMBRE_JSONL: &str = "indeev-ops.jsonl";
const INTERVALO_PURGA_MS: i64 = 3_600_000;
const MAX_DETALLE_BYTES: usize = 16 * 1024;

const DDL_BITACORA: &str = r#"
CREATE TABLE IF NOT EXISTS audit_seguridad (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms         INTEGER NOT NULL,
  severidad     TEXT NOT NULL,
  categoria     TEXT NOT NULL,
  accion        TEXT NOT NULL,
  actor         TEXT NOT NULL DEFAULT '',
  resultado     TEXT NOT NULL DEFAULT '',
  detalle_json  TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_audit_seg_ts ON audit_seguridad(ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_audit_seg_sev ON audit_seguridad(severidad, ts_ms DESC);

CREATE TABLE IF NOT EXISTS ops_orquestacion (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms         INTEGER NOT NULL,
  nivel         TEXT NOT NULL,
  modulo        TEXT NOT NULL,
  evento        TEXT NOT NULL,
  conv_id       TEXT,
  flujo_id      TEXT,
  duracion_ms   INTEGER,
  detalle_json  TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_ops_orq_ts ON ops_orquestacion(ts_ms DESC);
CREATE INDEX IF NOT EXISTS idx_ops_orq_nivel ON ops_orquestacion(nivel, ts_ms DESC);
"#;

fn ahora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn normalizar_nivel(n: &str) -> &'static str {
    match n.trim().to_ascii_lowercase().as_str() {
        "crit" | "critico" | "crítico" | "critical" | "fatal" => "crit",
        "error" | "err" => "error",
        "warn" | "warning" | "alerta" => "warn",
        _ => "info",
    }
}

fn recortar(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut corte = max;
    while corte > 0 && !s.is_char_boundary(corte) {
        corte -= 1;
    }
    format!("{}…", &s[..corte])
}

fn detalle_limpio(detalle: &Value) -> Value {
    let v = sanitizar_json(detalle);
    let s = serde_json::to_string(&v).unwrap_or_else(|_| "{}".into());
    if s.len() > MAX_DETALLE_BYTES {
        json!({ "truncado": true, "resumen": recortar(&s, MAX_DETALLE_BYTES) })
    } else {
        v
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FiltroBitacoraInput {
    pub tabla: Option<String>,
    pub nivel: Option<String>,
    pub buscar: Option<String>,
    #[serde(alias = "desde_ms")]
    pub desde_ms: Option<i64>,
    pub limite: Option<usize>,
}

pub struct MotorBitacora {
    ruta_db: PathBuf,
    dir_logs: PathBuf,
    max_bytes: u64,
    conn: Mutex<Option<Connection>>,
    archivo_lock: Mutex<()>,
    operaciones_omitidas: std::sync::atomic::AtomicU64,
    fallos_jsonl: std::sync::atomic::AtomicU64,
    ultima_purga_ms: AtomicI64,

    dir_logs_listo: std::sync::atomic::AtomicBool,
}

fn abrir_db(ruta_db: &Path) -> Result<Connection, String> {
    if let Some(parent) = ruta_db.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
    }
    let conn = Connection::open(ruta_db).map_err(|e| format!("No se pudo abrir la bitácora SQLite: {e}"))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 3500;",
    )
    .map_err(|e| format!("PRAGMAs de bitácora: {e}"))?;
    conn.execute_batch(DDL_BITACORA)
        .map_err(|e| format!("Esquema de bitácora: {e}"))?;
    asegurar_0600_db(ruta_db);
    Ok(conn)
}

fn asegurar_0600_db(ruta_db: &Path) {
    #[cfg(unix)]
    for suf in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{suf}", ruta_db.to_string_lossy()));
        if p.exists() {
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
        }
    }
}

fn modo_es_0600(p: &Path) -> bool {
    #[cfg(unix)]
    {
        fs::metadata(p)
            .map(|m| m.permissions().mode() & 0o777 == 0o600)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        true
    }
}

impl MotorBitacora {
    pub fn nuevo() -> Arc<Self> {
        let base = super::sistema::soporte();
        Self::con_rutas(base.join("telemetria.db"), base.join("logs"), MAX_BYTES_POR_ARCHIVO)
    }

    pub fn con_rutas(ruta_db: PathBuf, dir_logs: PathBuf, max_bytes: u64) -> Arc<Self> {
        let conn = abrir_db(&ruta_db).ok();
        let m = Arc::new(Self {
            ruta_db,
            dir_logs,
            max_bytes: max_bytes.max(1024),
            conn: Mutex::new(conn),
            archivo_lock: Mutex::new(()),
            operaciones_omitidas: Default::default(),
            fallos_jsonl: Default::default(),
            dir_logs_listo: std::sync::atomic::AtomicBool::new(false),
            ultima_purga_ms: AtomicI64::new(0),
        });
        m.asegurar_dir_logs();
        m.purgar_retencion();
        m
    }

    pub fn ruta_jsonl(&self) -> PathBuf {
        self.dir_logs.join(NOMBRE_JSONL)
    }

    fn ruta_rotada(&self, i: usize) -> PathBuf {
        self.dir_logs.join(format!("{NOMBRE_JSONL}.{i}"))
    }

    fn asegurar_dir_logs(&self) {
        if self.dir_logs.is_dir() && self.dir_logs_listo.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let _ = fs::create_dir_all(&self.dir_logs);
        #[cfg(unix)]
        let _ = fs::set_permissions(&self.dir_logs, fs::Permissions::from_mode(0o700));
        self.dir_logs_listo.store(true, std::sync::atomic::Ordering::Release);
    }

    fn con_conexion<T>(&self, f: impl FnOnce(&Connection) -> T) -> Option<T> {
        let mut g = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            *g = abrir_db(&self.ruta_db).ok();
        }
        g.as_ref().map(f)
    }

    pub fn purgar_retencion(&self) {
        let ahora = ahora_ms();
        self.ultima_purga_ms.store(ahora, Ordering::Relaxed);
        let corte_seg = ahora - RETENCION_SEGURIDAD_DIAS * 86_400_000;
        let corte_orq = ahora - RETENCION_ORQUESTACION_DIAS * 86_400_000;
        let _ = self.con_conexion(|c| {
            let _ = c.execute("DELETE FROM audit_seguridad WHERE ts_ms < ?1", params![corte_seg]);
            let _ = c.execute("DELETE FROM ops_orquestacion WHERE ts_ms < ?1", params![corte_orq]);
        });
    }

    fn purga_si_toca(&self) {
        let ult = self.ultima_purga_ms.load(Ordering::Relaxed);
        if ahora_ms() - ult >= INTERVALO_PURGA_MS {
            self.purgar_retencion();
        }
    }

    fn rotar_si_excede(&self, bytes_entrantes: u64) -> std::io::Result<()> {
        let base = self.ruta_jsonl();
        let tam = match fs::symlink_metadata(&base) {
            Ok(m) if m.is_file() => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            _ => return Err(std::io::ErrorKind::InvalidData.into()),
        };
        if bytes_entrantes > self.max_bytes {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if tam.saturating_add(bytes_entrantes) <= self.max_bytes {
            return Ok(());
        }

        for i in (0..MAX_ARCHIVOS - 1).rev() {
            let src = if i == 0 { base.clone() } else { self.ruta_rotada(i) };
            match fs::symlink_metadata(&src) {
                Ok(m) if m.is_file() => {},
                Err(e) if i > 0 && e.kind() == std::io::ErrorKind::NotFound => continue,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            }
            let destino = self.ruta_rotada(i + 1);
            fs::rename(src, &destino)?;
            #[cfg(unix)]
            fs::set_permissions(destino, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub(super) fn perdidas(&self, db: &Path) -> (u64, u64) {
        if db != self.ruta_db { return (0,0); }
        (self.operaciones_omitidas.load(Ordering::Relaxed), self.fallos_jsonl.load(Ordering::Relaxed))
    }

    fn anexar_jsonl(&self, linea: &Value) {
        let _g = self.archivo_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.asegurar_dir_logs();
        let mut s = serde_json::to_string(linea).unwrap_or_default();
        s.push('\n');
        let resultado = self.rotar_si_excede(s.len() as u64).and_then(|_| {
            let ruta = self.ruta_jsonl();
            let nuevo = !ruta.exists();
            let mut opts = fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            let mut f = opts.open(&ruta)?;
            #[cfg(unix)]
            if nuevo {
                f.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            f.write_all(s.as_bytes())
        });
        if resultado.is_err() {
            self.fallos_jsonl.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn registrar_seguridad(
        &self,
        severidad: &str,
        categoria: &str,
        accion: &str,
        actor: &str,
        resultado: &str,
        detalle: &Value,
    ) {
        let ts = ahora_ms();
        let sev = normalizar_nivel(severidad);
        let cat = recortar(&sanitizar_texto(categoria), 120);
        let acc = recortar(&sanitizar_texto(accion), 200);
        let act = recortar(&sanitizar_texto(actor), 200);
        let res = recortar(&sanitizar_texto(resultado), 400);
        let det = detalle_limpio(detalle);
        let det_s = serde_json::to_string(&det).unwrap_or_else(|_| "{}".into());
        self.purga_si_toca();
        let _ = self.con_conexion(|c| {
            c.execute(
                "INSERT INTO audit_seguridad (ts_ms, severidad, categoria, accion, actor, resultado, detalle_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![ts, sev, cat, acc, act, res, det_s],
            )
        });
        asegurar_0600_db(&self.ruta_db);
        self.anexar_jsonl(&json!({
            "tsMs": ts, "tabla": "seguridad", "nivel": sev, "origen": cat, "accion": acc,
            "actor": act, "resultado": res, "detalle": det,
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn registrar_orquestacion(
        &self,
        nivel: &str,
        modulo: &str,
        evento: &str,
        conv_id: Option<&str>,
        flujo_id: Option<&str>,
        duracion_ms: Option<i64>,
        detalle: &Value,
    ) {
        let ts = ahora_ms();
        if !super::telemetria::admite_operaciones(&self.ruta_db) {
            self.operaciones_omitidas.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let niv = normalizar_nivel(nivel);
        let modu = recortar(&sanitizar_texto(modulo), 120);
        let ev = recortar(&sanitizar_texto(evento), 200);
        let conv = conv_id.map(|s| recortar(&sanitizar_texto(s), 200));
        let flujo = flujo_id.map(|s| recortar(&sanitizar_texto(s), 200));
        let det = detalle_limpio(detalle);
        let det_s = serde_json::to_string(&det).unwrap_or_else(|_| "{}".into());
        self.purga_si_toca();
        let _ = self.con_conexion(|c| {
            c.execute(
                "INSERT INTO ops_orquestacion (ts_ms, nivel, modulo, evento, conv_id, flujo_id, duracion_ms, detalle_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![ts, niv, modu, ev, conv, flujo, duracion_ms, det_s],
            )
        });
        asegurar_0600_db(&self.ruta_db);
        self.anexar_jsonl(&json!({
            "tsMs": ts, "tabla": "orquestacion", "nivel": niv, "origen": modu, "accion": ev,
            "convId": conv, "flujoId": flujo, "duracionMs": duracion_ms, "detalle": det,
        }));
    }

    fn info_jsonl(&self) -> Value {
        let base = self.ruta_jsonl();
        let bytes = fs::metadata(&base).map(|m| m.len()).unwrap_or(0);
        let mut rotaciones = 0usize;
        let mut permisos_ok = !base.exists() || modo_es_0600(&base);
        for i in 1..MAX_ARCHIVOS {
            let p = self.ruta_rotada(i);
            if p.exists() {
                rotaciones += 1;
                permisos_ok &= modo_es_0600(&p);
            }
        }
        json!({
            "ruta": base.to_string_lossy(),
            "bytesActuales": bytes,
            "rotacionesActivas": rotaciones,
            "maxArchivos": MAX_ARCHIVOS,
            "maxBytesPorArchivo": self.max_bytes,
            "permisos0600": permisos_ok,
        })
    }

    pub fn consultar(&self, filtro: &FiltroBitacoraInput) -> Result<Value, String> {
        let tabla = filtro.tabla.as_deref().unwrap_or("todas").trim().to_ascii_lowercase();
        if !matches!(tabla.as_str(), "seguridad" | "orquestacion" | "todas") {
            return Err(format!("Tabla desconocida: {tabla} (usa seguridad | orquestacion | todas)"));
        }
        let nivel_raw = filtro.nivel.as_deref().unwrap_or("todas").trim().to_ascii_lowercase();
        let nivel: String = if nivel_raw.is_empty() || nivel_raw == "todas" || nivel_raw == "todos" {
            String::new()
        } else {
            normalizar_nivel(&nivel_raw).to_owned()
        };
        let buscar = filtro.buscar.as_deref().map(str::trim).unwrap_or("").to_owned();

        let patron = if buscar.is_empty() { String::new() } else { format!("%{}%", escapar_like(&buscar)) };
        let desde = filtro.desde_ms.unwrap_or(0).max(0);
        let limite = filtro.limite.unwrap_or(100).clamp(1, 500) as i64;

        let resultado = self.con_conexion(|c| -> Result<Value, String> {
            let mut eventos: Vec<(i64, Value)> = Vec::new();
            if tabla != "orquestacion" {
                let mut st = c
                    .prepare(
                        "SELECT id, ts_ms, severidad, categoria, accion, actor, resultado, detalle_json
                         FROM audit_seguridad
                         WHERE ts_ms >= ?1 AND (?2 = '' OR severidad = ?2)
                           AND (?3 = '' OR categoria LIKE ?3 ESCAPE '\\' OR accion LIKE ?3 ESCAPE '\\'
                                OR actor LIKE ?3 ESCAPE '\\' OR resultado LIKE ?3 ESCAPE '\\'
                                OR detalle_json LIKE ?3 ESCAPE '\\')
                         ORDER BY ts_ms DESC, id DESC LIMIT ?4",
                    )
                    .map_err(|e| e.to_string())?;
                let filas = st
                    .query_map(params![desde, nivel, patron, limite], |r| {
                        let det: String = r.get(7)?;
                        let ts: i64 = r.get(1)?;
                        Ok((
                            ts,
                            json!({
                                "id": r.get::<_, i64>(0)?,
                                "tabla": "seguridad",
                                "tsMs": ts,
                                "nivel": r.get::<_, String>(2)?,
                                "origen": r.get::<_, String>(3)?,
                                "accion": r.get::<_, String>(4)?,
                                "actor": r.get::<_, String>(5)?,
                                "resultado": r.get::<_, String>(6)?,
                                "convId": Value::Null,
                                "flujoId": Value::Null,
                                "duracionMs": Value::Null,
                                "detalle": serde_json::from_str::<Value>(&det).unwrap_or(json!({})),
                            }),
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                eventos.extend(filas.flatten());
            }
            if tabla != "seguridad" {
                let mut st = c
                    .prepare(
                        "SELECT id, ts_ms, nivel, modulo, evento, conv_id, flujo_id, duracion_ms, detalle_json
                         FROM ops_orquestacion
                         WHERE ts_ms >= ?1 AND (?2 = '' OR nivel = ?2)
                           AND (?3 = '' OR modulo LIKE ?3 ESCAPE '\\' OR evento LIKE ?3 ESCAPE '\\'
                                OR COALESCE(conv_id,'') LIKE ?3 ESCAPE '\\'
                                OR COALESCE(flujo_id,'') LIKE ?3 ESCAPE '\\' OR detalle_json LIKE ?3 ESCAPE '\\')
                         ORDER BY ts_ms DESC, id DESC LIMIT ?4",
                    )
                    .map_err(|e| e.to_string())?;
                let filas = st
                    .query_map(params![desde, nivel, patron, limite], |r| {
                        let det: String = r.get(8)?;
                        let ts: i64 = r.get(1)?;
                        Ok((
                            ts,
                            json!({
                                "id": r.get::<_, i64>(0)?,
                                "tabla": "orquestacion",
                                "tsMs": ts,
                                "nivel": r.get::<_, String>(2)?,
                                "origen": r.get::<_, String>(3)?,
                                "accion": r.get::<_, String>(4)?,
                                "actor": "",
                                "resultado": "",
                                "convId": r.get::<_, Option<String>>(5)?,
                                "flujoId": r.get::<_, Option<String>>(6)?,
                                "duracionMs": r.get::<_, Option<i64>>(7)?,
                                "detalle": serde_json::from_str::<Value>(&det).unwrap_or(json!({})),
                            }),
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                eventos.extend(filas.flatten());
            }
            eventos.sort_by(|a, b| b.0.cmp(&a.0));
            eventos.truncate(limite as usize);

            let contar = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
            let seg_total = contar("SELECT COUNT(*) FROM audit_seguridad");
            let seg_crit = contar("SELECT COUNT(*) FROM audit_seguridad WHERE severidad = 'crit'");
            let orq_total = contar("SELECT COUNT(*) FROM ops_orquestacion");
            let evs: Vec<Value> = eventos.into_iter().map(|(_, v)| v).collect();
            Ok(json!({
                "totalDevueltos": evs.len(),
                "resumen": {
                    "seguridadTotal": seg_total,
                    "seguridadCriticos": seg_crit,
                    "orquestacionTotal": orq_total,
                    "retencionSeguridadDias": RETENCION_SEGURIDAD_DIAS,
                    "retencionOrquestacionDias": RETENCION_ORQUESTACION_DIAS,
                    "archivoJsonl": Value::Null,
                },
                "eventos": evs,
            }))
        });
        let mut v = resultado.ok_or("Bitácora SQLite no disponible")??;
        v["resumen"]["archivoJsonl"] = self.info_jsonl();
        Ok(v)
    }
}

pub(crate) fn escapar_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

static GLOBAL: OnceLock<Arc<MotorBitacora>> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static CAPTURA_SEGURIDAD_TEST: std::cell::RefCell<Vec<(String, String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    static CAPTURA_SEGURIDAD_DETALLE_TEST: std::cell::RefCell<Vec<(String, String, Value)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn tomar_captura_seguridad_detalle_test() -> Vec<(String, String, Value)> {
    CAPTURA_SEGURIDAD_DETALLE_TEST.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

#[cfg(test)]
pub(crate) fn tomar_captura_seguridad_test() -> Vec<(String, String, String)> {
    CAPTURA_SEGURIDAD_TEST.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

pub fn instalar_global(m: Arc<MotorBitacora>) -> Arc<MotorBitacora> {
    GLOBAL.get_or_init(|| m).clone()
}

pub fn global() -> Option<Arc<MotorBitacora>> {
    GLOBAL.get().cloned()
}

pub fn seguridad(severidad: &str, categoria: &str, accion: &str, actor: &str, resultado: &str, detalle: Value) {
    #[cfg(test)]
    CAPTURA_SEGURIDAD_TEST.with(|c| c.borrow_mut().push((severidad.to_owned(), accion.to_owned(), resultado.to_owned())));
    #[cfg(test)]
    CAPTURA_SEGURIDAD_DETALLE_TEST.with(|c| c.borrow_mut().push((accion.to_owned(), actor.to_owned(), detalle.clone())));
    if let Some(b) = GLOBAL.get() {
        b.registrar_seguridad(severidad, categoria, accion, actor, resultado, &detalle);
    }
}

pub fn orquestacion(
    nivel: &str,
    modulo: &str,
    evento: &str,
    conv_id: Option<&str>,
    flujo_id: Option<&str>,
    duracion_ms: Option<i64>,
    detalle: Value,
) {
    if let Some(b) = GLOBAL.get() {
        b.registrar_orquestacion(nivel, modulo, evento, conv_id, flujo_id, duracion_ms, &detalle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "indeev_bitacora_{nombre}_{}_{}",
            std::process::id(),
            ahora_ms()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn registra_sanitiza_y_consulta_ambas_tablas() {
        let d = tmp("consulta");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), MAX_BYTES_POR_ARCHIVO);
        b.registrar_seguridad(
            "crit",
            "boveda",
            "integridad_boveda_corrupta",
            "arranque",
            "bloqueada",
            &json!({ "token": "abcdefghijklmnop", "nota": concat!("clave sk-", "ant-api03-", "AAAAAAAAAAAAAAAAAAAAAAAA") }),
        );
        b.registrar_orquestacion("warning", "telemetria", "flags_fijados", Some("conv-1"), None, Some(12), &json!({ "password": "hunter2-secreta" }));

        let todo = b.consultar(&FiltroBitacoraInput::default()).unwrap();
        assert_eq!(todo["totalDevueltos"], json!(2));
        assert_eq!(todo["resumen"]["seguridadCriticos"], json!(1));
        assert_eq!(todo["resumen"]["retencionSeguridadDias"], json!(90));
        assert_eq!(todo["resumen"]["retencionOrquestacionDias"], json!(30));
        assert_eq!(todo["resumen"]["archivoJsonl"]["maxArchivos"], json!(5));
        assert_eq!(todo["resumen"]["archivoJsonl"]["permisos0600"], json!(true));
        let crudo = serde_json::to_string(&todo).unwrap();
        assert!(!crudo.contains("abcdefghijklmnop"));
        assert!(!crudo.contains("hunter2-secreta"));
        assert!(!crudo.contains("sk-ant-api03"));

        let seg = b
            .consultar(&FiltroBitacoraInput { tabla: Some("seguridad".into()), nivel: Some("crit".into()), ..Default::default() })
            .unwrap();
        assert_eq!(seg["totalDevueltos"], json!(1));
        assert_eq!(seg["eventos"][0]["accion"], json!("integridad_boveda_corrupta"));

        let orq = b
            .consultar(&FiltroBitacoraInput { tabla: Some("orquestacion".into()), buscar: Some("flags".into()), ..Default::default() })
            .unwrap();
        assert_eq!(orq["eventos"][0]["nivel"], json!("warn"));
        assert_eq!(orq["eventos"][0]["convId"], json!("conv-1"));
        assert_eq!(orq["eventos"][0]["duracionMs"], json!(12));

        assert!(b.consultar(&FiltroBitacoraInput { tabla: Some("otra".into()), ..Default::default() }).is_err());

        let jsonl = fs::read_to_string(b.ruta_jsonl()).unwrap();
        assert_eq!(jsonl.lines().count(), 2);
        assert!(!jsonl.contains("hunter2-secreta"));
        #[cfg(unix)]
        {
            assert_eq!(fs::metadata(d.join("logs")).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(b.ruta_jsonl()).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(d.join("telemetria.db")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rotacion_denegada_no_extiende_el_activo() {
        let d = tmp("rotacion_denegada");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"),d.join("logs"),1024);
        fs::write(b.ruta_jsonl(),vec![0;1000]).unwrap();
        fs::create_dir(b.ruta_rotada(1)).unwrap();
        b.anexar_jsonl(&json!({"dato":"x".repeat(200)}));
        assert_eq!(fs::metadata(b.ruta_jsonl()).unwrap().len(),1000);
        assert_eq!(b.perdidas(&d.join("telemetria.db")),(0,1));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rotacion_mantiene_maximo_5_archivos_0600() {
        let d = tmp("rotacion");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), 2048);
        let relleno = "x".repeat(700);
        for i in 0..60 {
            b.registrar_orquestacion("info", "prueba", &format!("evento-{i}"), None, None, None, &json!({ "relleno": relleno }));
        }
        let mut n = 0;
        for e in fs::read_dir(d.join("logs")).unwrap().flatten() {
            let nombre = e.file_name().to_string_lossy().into_owned();
            assert!(nombre.starts_with("indeev-ops.jsonl"), "archivo inesperado {nombre}");
            #[cfg(unix)]
            assert_eq!(e.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert!(e.metadata().unwrap().len() <= 2048 + 1024);
            n += 1;
        }
        assert_eq!(n, MAX_ARCHIVOS);
        let info = b.consultar(&FiltroBitacoraInput { limite: Some(1000), ..Default::default() }).unwrap();
        assert_eq!(info["resumen"]["archivoJsonl"]["rotacionesActivas"], json!(4));
        assert_eq!(info["totalDevueltos"], json!(60));
        assert_eq!(info["eventos"][0]["accion"], json!("evento-59"));
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn chmod_solo_al_crear_o_rotar_no_por_evento() {
        let d = tmp("n3chmod");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), 4096);
        b.registrar_orquestacion("info", "prueba", "primero", None, None, None, &json!({}));
        let activo = b.ruta_jsonl();
        assert_eq!(fs::metadata(&activo).unwrap().permissions().mode() & 0o777, 0o600, "nace 0600");
        fs::set_permissions(&activo, fs::Permissions::from_mode(0o640)).unwrap();
        b.registrar_orquestacion("info", "prueba", "segundo", None, None, None, &json!({}));
        assert_eq!(fs::metadata(&activo).unwrap().permissions().mode() & 0o777, 0o640, "sin chmod por evento");
        let relleno = "x".repeat(1500);
        for i in 0..6 {
            b.registrar_orquestacion("info", "prueba", &format!("r{i}"), None, None, None, &json!({ "relleno": relleno }));
        }
        assert_eq!(fs::metadata(&activo).unwrap().permissions().mode() & 0o777, 0o600, "activo recreado 0600 tras rotar");
        for i in 1..MAX_ARCHIVOS {
            let p = d.join("logs").join(format!("indeev-ops.jsonl.{i}"));
            if p.exists() {
                assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "rotado {i} 0600");
            }
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn busqueda_escapa_comodines_like() {
        let d = tmp("like");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), MAX_BYTES_POR_ARCHIVO);
        b.registrar_seguridad("warn", "puente", "boveda_bloqueada", "x", "rechazado", &json!({}));
        b.registrar_seguridad("info", "puente", "bovedaXbloqueada", "x", "ok", &json!({}));
        b.registrar_seguridad("info", "puente", "porcentaje_100%_listo", "x", "ok", &json!({}));
        b.registrar_orquestacion("warn", "telemetria", "flags_ab_kill_switch", None, None, None, &json!({}));
        b.registrar_orquestacion("info", "telemetria", "flagsXabXkillXswitch", None, None, None, &json!({}));
        let acciones = |tabla: &str, q: &str| -> Vec<String> {
            let r = b
                .consultar(&FiltroBitacoraInput { tabla: Some(tabla.into()), buscar: Some(q.into()), limite: Some(100), ..Default::default() })
                .unwrap();
            r["eventos"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["accion"].as_str().or(e["evento"].as_str()).unwrap_or("").to_owned())
                .collect()
        };
        assert_eq!(acciones("seguridad", "boveda_bloqueada"), vec!["boveda_bloqueada"], "`_` literal, sin match de bovedaXbloqueada");
        assert_eq!(acciones("orquestacion", "flags_ab_kill_switch"), vec!["flags_ab_kill_switch"]);
        assert_eq!(acciones("seguridad", "100%_"), vec!["porcentaje_100%_listo"], "`%` literal");
        assert!(acciones("seguridad", "boveda%bloqueada").is_empty(), "`%` del usuario no es comodín");
        assert_eq!(escapar_like(r"a\b_c%d"), r"a\\b\_c\%d");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn retencion_purga_90_y_30_dias() {
        let d = tmp("retencion");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), MAX_BYTES_POR_ARCHIVO);
        let viejo_seg = ahora_ms() - 91 * 86_400_000;
        let viejo_orq = ahora_ms() - 31 * 86_400_000;
        let medio = ahora_ms() - 45 * 86_400_000;
        b.con_conexion(|c| {
            c.execute("INSERT INTO audit_seguridad (ts_ms, severidad, categoria, accion) VALUES (?1,'info','x','vieja')", params![viejo_seg]).unwrap();
            c.execute("INSERT INTO audit_seguridad (ts_ms, severidad, categoria, accion) VALUES (?1,'info','x','vigente')", params![medio]).unwrap();
            c.execute("INSERT INTO ops_orquestacion (ts_ms, nivel, modulo, evento) VALUES (?1,'info','x','vieja')", params![viejo_orq]).unwrap();
            c.execute("INSERT INTO ops_orquestacion (ts_ms, nivel, modulo, evento) VALUES (?1,'info','x','fuera_30d')", params![medio]).unwrap();
        });
        b.purgar_retencion();
        let r = b.consultar(&FiltroBitacoraInput { limite: Some(500), ..Default::default() }).unwrap();
        assert_eq!(r["resumen"]["seguridadTotal"], json!(1));
        assert_eq!(r["resumen"]["orquestacionTotal"], json!(0));
        assert_eq!(r["eventos"][0]["accion"], json!("vigente"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn normaliza_niveles_y_limites() {
        assert_eq!(normalizar_nivel("CRITICAL"), "crit");
        assert_eq!(normalizar_nivel("warning"), "warn");
        assert_eq!(normalizar_nivel("err"), "error");
        assert_eq!(normalizar_nivel("cualquiera"), "info");
        let f: FiltroBitacoraInput = serde_json::from_value(json!({ "desde_ms": 5, "limite": 9 })).unwrap();
        assert_eq!(f.desde_ms, Some(5));
        let f2: FiltroBitacoraInput = serde_json::from_value(json!({ "desdeMs": 7 })).unwrap();
        assert_eq!(f2.desde_ms, Some(7));
    }

    #[test]
    fn escritura_concurrente_durante_rotacion_deja_jsonl_valido_0600_y_sin_secretos() {
        let d = tmp("concurrente");
        let b = MotorBitacora::con_rutas(d.join("telemetria.db"), d.join("logs"), 4096);
        let pem = concat!("-----BEGIN ", "RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAsecretopemlinea1\nlinea2secretapem\n-----END ", "RSA PRIVATE KEY-----");
        let vectores: Vec<(String, &str)> = vec![
            (format!("llave {pem} fin"), "secretopemlinea1"),
            ("Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123".into(), "abcdefghijklmnopqrstuvwxyz0123"),
            (concat!("aws ", "AKIA", "IOSFODNN7EXAMPLE").into(), "IOSFODNN7EXAMPLE"),
            (concat!("gh ", "ghp", "_1234567890abcdefghijABCDEFGHIJ1234").into(), "1234567890abcdefghijABCDEFGHIJ1234"),
            ("https://api.ejemplo.dev/v1?token=tok_ultrasecreto_987&x=1".into(), "tok_ultrasecreto_987"),
        ];
        let hilos: Vec<_> = (0..8)
            .map(|h| {
                let b = b.clone();
                let vectores = vectores.clone();
                std::thread::spawn(move || {
                    for i in 0..60 {
                        let (txt, _) = &vectores[(h + i) % vectores.len()];
                        if i % 2 == 0 {
                            b.registrar_seguridad("warn", "prueba", txt, "hilo", txt, &json!({ "texto": txt, "i": i }));
                        } else {
                            b.registrar_orquestacion("info", "prueba", txt, Some(txt), None, Some(i as i64), &json!({ "nota": txt }));
                        }
                    }
                })
            })
            .collect();
        for h in hilos {
            h.join().unwrap();
        }
        let mut archivos = 0;
        let mut lineas = 0;
        for e in fs::read_dir(d.join("logs")).unwrap().flatten() {
            let nombre = e.file_name().to_string_lossy().into_owned();
            assert!(
                nombre == "indeev-ops.jsonl" || (1..MAX_ARCHIVOS).any(|i| nombre == format!("indeev-ops.jsonl.{i}")),
                "archivo inesperado {nombre}"
            );
            #[cfg(unix)]
            assert_eq!(e.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{nombre}");
            let txt = fs::read_to_string(e.path()).unwrap();
            assert!(txt.is_empty() || txt.ends_with('\n'), "línea truncada al final de {nombre}");
            for l in txt.lines() {
                let v: Value = serde_json::from_str(l).unwrap_or_else(|err| panic!("JSON inválido en {nombre}: {err}: {l}"));
                assert!(v["tsMs"].as_i64().is_some());
                lineas += 1;
            }
            for (_, prohibido) in &vectores {
                assert!(!txt.contains(prohibido), "secreto `{prohibido}` filtrado en {nombre}");
            }
            archivos += 1;
        }
        assert!(archivos <= MAX_ARCHIVOS && archivos >= 2, "rotación activa con ≤5 archivos (hay {archivos})");
        assert!(lineas > 0 && lineas <= 480);
        let r = b.consultar(&FiltroBitacoraInput { limite: Some(500), ..Default::default() }).unwrap();
        assert_eq!(
            r["resumen"]["seguridadTotal"].as_i64().unwrap() + r["resumen"]["orquestacionTotal"].as_i64().unwrap(),
            480,
            "SQLite conserva el 100 % de los eventos concurrentes"
        );
        let crudo = serde_json::to_string(&r).unwrap();
        for (_, prohibido) in &vectores {
            assert!(!crudo.contains(prohibido), "secreto `{prohibido}` filtrado en SQLite");
        }
        let _ = fs::remove_dir_all(&d);
    }
}
