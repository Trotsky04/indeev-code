//! Diario de control del daemon con escritura única.

#![forbid(unsafe_code)]

mod pasantes;
use super::ahora_ms;
use crate::motor::{
    auth::MotorAuth, cripto_pq::hkdf_sha256_32, ffi_daemon, flujos_v2::hmac_sha256_bytes,
};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

pub(super) const SIETE_DIAS: u64 = 7 * 24 * 60 * 60 * 1000;
const MIB: u64 = 1024 * 1024;
pub(super) const DIARIO_ILEGIBLE: &str = "DIARIO_ILEGIBLE";
pub(super) const DOMINIO: &str = "daemon-diario-v1";
type Confirmar = Box<dyn FnOnce(R<()>) + Send>;
enum Trabajo {
    Directo(Box<dyn FnOnce(&mut Escritor) + Send>),
    Lote(Box<dyn FnOnce(&mut Escritor) -> Confirmar + Send>),
    Retirar(std::sync::mpsc::SyncSender<()>),
}
type R<T> = Result<T, String>;

fn entero(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<u64> {
    let v = r.get::<_, i64>(i)?;
    u64::try_from(v).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(i, v))
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(super) fn uuid() -> R<String> {
    let mut b = [0_u8; 16];
    getrandom::fill(&mut b).map_err(err)?;
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    Ok(format!(
        "{}-{}-{}-{}-{}",
        hex::encode(&b[..4]),
        hex::encode(&b[4..6]),
        hex::encode(&b[6..8]),
        hex::encode(&b[8..10]),
        hex::encode(&b[10..])
    ))
}

#[derive(Clone)]
pub(super) struct Diario {
    db: PathBuf,
    tx: mpsc::Sender<Trabajo>,
    #[cfg_attr(not(test), allow(dead_code))]
    retraso: Arc<AtomicU64>,
    claves: Arc<Mutex<Option<Arc<Claves>>>>,
    dominio: &'static str,
    instancia: Arc<str>,
}

impl Diario {
    pub(super) fn abrir(run: &Path, salida: bool) -> R<Self> {
        Self::abrir_con_plazo(run, salida, Duration::from_secs(2))
    }

    pub(super) fn abrir_para_borrado(run: &Path, salida: bool) -> R<Self> {
        Self::abrir_con_plazo(run, salida, Duration::from_millis(25))
    }

    pub(super) fn epoca_existente(run: &Path, salida: bool) -> R<u64> {
        let ruta = run.join(if salida {
            "salida-app.v1.db"
        } else {
            "diario.v1.db"
        });
        if !ruta.try_exists().map_err(err)? {
            return Ok(0);
        }
        let c = Connection::open_with_flags(ruta, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        c.busy_timeout(Duration::from_millis(25)).map_err(err)?;
        numero(&c, "epoca")
    }

    pub(super) fn bandeja_corrupta(run: &Path) -> bool {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        let revisar = || -> rusqlite::Result<bool> {
            let c = Connection::open_with_flags(
                run.join("salida-app.v1.db"),
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            c.busy_timeout(Duration::from_millis(25))?;
            let integral = c.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))?;
            let tiene_meta: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",
                [],
                |r| r.get(0),
            )?;
            Ok(integral != "ok" || !tiene_meta)
        };
        match revisar() {
            Ok(corrupta) => corrupta,
            Err(e) => matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase)),
        }
    }

    pub(super) fn borrar_archivos(run: &Path, nombre: &str) -> R<()> {
        for archivo in [
            format!("{nombre}.sal"),
            format!(".{nombre}.sal.tmp"),
            format!("{nombre}.v1.db"),
            format!("{nombre}.v1.db-wal"),
            format!("{nombre}.v1.db-shm"),
        ] {
            match fs::remove_file(run.join(archivo)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(err(e)),
            }
        }
        sincronizar_dir(run)
    }

    fn abrir_con_plazo(run: &Path, salida: bool, plazo: Duration) -> R<Self> {
        let nombre = if salida { "salida-app" } else { "diario" };
        let db = run.join(format!("{nombre}.v1.db"));
        let sal = run.join(format!("{nombre}.sal"));
        let (tx, mut rx) = mpsc::channel::<Trabajo>(128);
        let (listo, receptor) = std::sync::mpsc::sync_channel(1);
        let retraso = Arc::new(AtomicU64::new(0));
        let dominio = if salida {
            "daemon-salida-app-v1"
        } else {
            DOMINIO
        };
        let claves = Arc::new(Mutex::new(None));
        let (db_hilo, demora, llaves) = (db.clone(), retraso.clone(), claves.clone());
        std::thread::Builder::new()
            .name(format!("indeev-{nombre}"))
            .spawn(
                move || match Escritor::abrir(db_hilo, sal, salida, dominio, llaves, plazo) {
                    Ok(mut w) => {
                        let _ = listo.send(meta(&w.c, "instancia"));
                        let mut pendiente = None;
                        while let Some(trabajo) = pendiente.take().or_else(|| rx.blocking_recv()) {
                            let ms = demora.swap(0, Ordering::Relaxed);
                            if ms != 0 {
                                std::thread::sleep(Duration::from_millis(ms));
                            }
                            match trabajo {
                                Trabajo::Retirar(confirmar) => {
                                    drop(w);
                                    let _ = confirmar.send(());
                                    return;
                                }
                                Trabajo::Directo(f) => f(&mut w),
                                Trabajo::Lote(f) => {
                                    let mut lote = vec![f];
                                    let limite =
                                        std::time::Instant::now() + Duration::from_millis(2);
                                    while lote.len() < 32 {
                                        match rx.try_recv() {
                                            Ok(Trabajo::Lote(f)) => lote.push(f),
                                            Ok(otro) => {
                                                pendiente = Some(otro);
                                                break;
                                            }
                                            Err(mpsc::error::TryRecvError::Empty)
                                                if std::time::Instant::now() < limite =>
                                            {
                                                std::thread::sleep(Duration::from_micros(100))
                                            }
                                            Err(_) => break,
                                        }
                                    }
                                    w.lote(lote);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let _ = listo.send(Err(e));
                    }
                },
            )
            .map_err(err)?;
        let instancia: Arc<str> = receptor.recv().map_err(err)??.into();
        Ok(Self {
            db,
            tx,
            retraso,
            claves,
            dominio,
            instancia,
        })
    }

    pub(super) async fn anotar<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Escritor) -> R<T> + Send + 'static,
    ) -> R<T> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Trabajo::Directo(Box::new(move |w| {
                let _ = tx.send(f(w));
            })))
            .await
            .map_err(err)?;
        rx.await.map_err(err)?
    }

    pub(super) fn escribir<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Escritor) -> R<T> + Send + 'static,
    ) -> R<T> {
        let (tx, rx) = oneshot::channel();
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| {
                self.tx
                    .blocking_send(Trabajo::Directo(Box::new(move |w| {
                        let _ = tx.send(f(w));
                    })))
                    .map_err(err)
                    .and_then(|_| rx.blocking_recv().map_err(err)?)
            })
        } else {
            self.tx
                .blocking_send(Trabajo::Directo(Box::new(move |w| {
                    let _ = tx.send(f(w));
                })))
                .map_err(err)?;
            rx.blocking_recv().map_err(err)?
        }
    }

    #[cfg(test)]
    pub(super) fn retrasar(&self, ms: u64) {
        self.retraso.store(ms, Ordering::Relaxed);
    }

    pub(super) async fn anotar_lote<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Escritor) -> R<T> + Send + 'static,
    ) -> R<T> {
        let (tx, rx) = oneshot::channel();
        let trabajo = Trabajo::Lote(Box::new(move |w| {
            let r = f(w);
            Box::new(move |commit| {
                let _ = tx.send(commit.and(r));
            })
        }));
        self.tx.send(trabajo).await.map_err(err)?;
        rx.await.map_err(err)?
    }

    pub(super) fn escribir_lote<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Escritor) -> R<T> + Send + 'static,
    ) -> R<T> {
        let (tx, rx) = oneshot::channel();
        let trabajo = Trabajo::Lote(Box::new(move |w| {
            let r = f(w);
            Box::new(move |commit| {
                let _ = tx.send(commit.and(r));
            })
        }));
        let enviar = || {
            self.tx.blocking_send(trabajo).map_err(err)?;
            rx.blocking_recv().map_err(err)?
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(enviar)
        } else {
            enviar()
        }
    }

    pub(super) fn leer<T>(&self, f: impl FnOnce(&Connection) -> R<T>) -> R<T> {
        let mut c =
            Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        c.busy_timeout(Duration::from_millis(25)).map_err(err)?;
        let t = c.transaction().map_err(err)?;
        f(&t)
    }

    pub(super) fn leer_carga<T>(&self, f: impl FnOnce(&Escritura<'_>) -> R<T>) -> R<T> {
        let claves = super::mutex(&self.claves).clone();
        let mut c =
            Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        c.busy_timeout(Duration::from_millis(25)).map_err(err)?;
        let t = c.transaction().map_err(err)?;
        f(&Escritura::solo_lectura(&t, claves.as_deref(), self.dominio))
    }

    pub(super) fn inspeccionar<T>(
        ruta: &Path,
        auth: Option<&MotorAuth>,
        f: impl FnOnce(&Escritura<'_>) -> R<T>,
    ) -> R<T> {
        let mut c = Connection::open_with_flags(ruta, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        c.busy_timeout(Duration::from_millis(25)).map_err(err)?;
        let t = c.transaction().map_err(err)?;
        let ok: String = t.query_row("PRAGMA quick_check(1)", [], |r| r.get(0)).map_err(err)?;
        if ok != "ok" { return Err(DIARIO_ILEGIBLE.into()); }
        let epoca = numero(&t, "epoca")?;
        let claves = if epoca == 0 { None } else {
            let sal = fs::read(ruta.with_file_name("diario.sal")).map_err(err)?;
            let auth = auth.ok_or("DAEMON_LOCKED")?;
            Some(auth.con_dek(|dek| {
                let etiqueta = format!("{DOMINIO}/sal/{epoca}");
                let sal = MotorAuth::descifrar_con_dek(dek, &etiqueta, &sal).map_err(err)?;
                Claves::derivar(&Zeroizing::new(sal), dek, DOMINIO, epoca)
            }).ok_or("DAEMON_LOCKED")??)
        };
        f(&Escritura::solo_lectura(&t, claves.as_ref(), DOMINIO))
    }

    pub(super) fn soltar_llaves(&self) {
        *super::mutex(&self.claves) = None;
    }

    pub(super) fn retirar(&self) -> R<()> {
        self.soltar_llaves();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.tx.blocking_send(Trabajo::Retirar(tx)).map_err(err)?;
        rx.recv().map_err(err)
    }

    pub(super) fn bytes(&self) -> u64 {
        [self.db.clone(), self.db.with_extension("db-wal")]
            .iter()
            .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
            .sum()
    }

    pub(super) fn foto(&self, cursor: Option<(&str, u64)>) -> R<Value> {
        self.leer_carga(|w| {
            let c = w.t;
            let instancia = meta(c, "instancia")?;
            let hasta = numero(c, "seq")?;
            let foto = cursor.is_none_or(|(i,s)| i != instancia || s < numero(c,"compactado").unwrap_or(0) || s > hasta);
            let (vivas, notas): (Vec<Tarea>, Vec<Tarea>) = if foto {
                let tareas = listar(c, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas WHERE rev > ? ORDER BY seq", 0)?;
                tareas.into_iter().partition(|t| !t.finalizada())
            } else {
                let (_,desde) = cursor.expect("cursor válido");
                let cambios = listar(c, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM registros WHERE seq > ? ORDER BY seq",desde as i64)?;
                (cambios, Vec::new())
            };
            let vivas = vivas.iter().map(|t| w.resumen_tarea(t)).collect::<R<Vec<_>>>()?;
            let notas = notas.iter().map(|t| w.resumen_tarea(t)).collect::<R<Vec<_>>>()?;
            Ok(json!({"ok":true,"diario":{"instancia":instancia,"hastaSeq":hasta},"instancia":instancia,"hastaSeq":hasta,
                "fotoCompleta":foto,"tareas":vivas,"notas":notas,
                "presion":{"activa":numero(c,"presion")? != 0,"seq":numero(c,"presionSeq")?}}))
        })
    }

    pub(super) fn instancia(&self) -> R<String> {
        Ok(self.instancia.to_string())
    }

    pub(super) fn estado(&self) -> R<Value> {
        self.leer(|c| {
            let contar = |sql| c.query_row(sql, [], |r| entero(r, 0)).map_err(err);
            Ok(
                json!({"ok":true,"registros":contar("SELECT count(*) FROM registros")?,
                "tareasVivas":contar("SELECT count(*) FROM tareas WHERE finalizada=0")?,
                "notas":contar("SELECT count(*) FROM tareas WHERE finalizada=1")?,
                "bytes":self.bytes(),"epocaClave":numero(c,"epoca")?,
                "presion":{"activa":numero(c,"presion")? != 0,"seq":numero(c,"presionSeq")?}}),
            )
        })
    }
}

struct Claves {
    carga: Zeroizing<[u8; 32]>,
    idem: Zeroizing<[u8; 32]>,
    epoca: u64,
}

impl Claves {
    fn derivar(sal: &[u8], dek: &[u8; 32], dominio: &str, epoca: u64) -> R<Self> {
        if sal.len() != 32 { return Err(DIARIO_ILEGIBLE.into()); }
        Ok(Self {
            carga: hkdf_sha256_32(sal, dek, dominio.as_bytes()),
            idem: hkdf_sha256_32(sal, dek, format!("{dominio}/idem").as_bytes()),
            epoca,
        })
    }

    fn cifrar(&self, aad: &str, plano: &[u8]) -> R<Vec<u8>> {
        let mut nonce = [0; 12];
        getrandom::fill(&mut nonce).map_err(err)?;
        let clave = Aes256Gcm::new_from_slice(&self.carga[..]).map_err(|_| "Llave inválida")?;
        let cifrado = clave
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plano,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "No se pudo cifrar la carga")?;
        Ok([nonce.as_slice(), cifrado.as_slice()].concat())
    }

    fn descifrar(&self, aad: &str, cifra: &[u8]) -> R<Zeroizing<Vec<u8>>> {
        let nonce: [u8; 12] = cifra
            .get(..12)
            .and_then(|b| b.try_into().ok())
            .ok_or("Carga truncada")?;
        let clave = Aes256Gcm::new_from_slice(&self.carga[..]).map_err(|_| "Llave inválida")?;
        clave
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &cifra[12..],
                    aad: aad.as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| "Carga no autenticada".into())
    }
}

pub(super) struct Escritor {
    c: Connection,
    sal: PathBuf,
    dominio: &'static str,
    claves: Arc<Mutex<Option<Arc<Claves>>>>,
    limites: Limites,
    error_lote: Option<String>,
    disco_real: Option<(std::time::Instant, u64)>,
    ruta: PathBuf,
    bytes_db: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Limites {
    pub(super) por_hilo: u64,
    pub(super) totales: u64,
    pub(super) bytes: u64,
    pub(super) disco: Option<u64>,
}

fn migrar_pausas(c: &Connection) -> R<()> {
    c.execute_batch("
        DELETE FROM pausas
         WHERE NOT EXISTS (SELECT 1 FROM meta WHERE clave='pausasPorChat')
           AND NOT EXISTS (SELECT 1 FROM tareas WHERE tareas.hilo=pausas.hilo
               AND (finalizada=0 OR (clase='turno' AND estado='fallida' AND motivo IN ('reinicio','incierto'))))
           AND NOT EXISTS (SELECT 1 FROM ordenes WHERE ordenes.hilo=pausas.hilo
               AND fase IN ('pendiente','intencion','entregada'));
        INSERT OR IGNORE INTO meta(clave,valor) VALUES('pausasPorChat','1');").map_err(err)
}

fn verificar_version_cola(c: &Connection) -> R<(i64, i64)> {
    let anterior: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
    let version = if cfg!(feature = "entrega-durable") { 5 } else if super::CONTINUIDAD { 4 } else { 0 };
    if !matches!(anterior, 0 | 2..=5) || anterior > version || (anterior == 3 && version == 4) {
        return Err("Este diario requiere una versión compatible de continuidad. Conserva el perfil.".into());
    }

    if anterior == 0 {
        let experimental: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name IN
                ('relevos_chat','contextos_listos','ultimo_relevo'))",
            [], |r| r.get(0),
        ).map_err(err)?;
        if experimental {
            return Err("Diario experimental sin versión: conserva el perfil y ábrelo con un lector compatible.".into());
        }
    }

    if version >= 4 && matches!(anterior, 2 | 3) {
        return Err("La versión experimental anterior no identifica con seguridad sus operaciones. Conserva el perfil.".into());
    }
    Ok((anterior, version))
}

fn preparar_version_cola(c: &Connection) -> R<()> {
    let (anterior, version) = verificar_version_cola(c)?;
    if anterior == 0 {
        migrar_pausas(c)?;
    }
    if version == 0 {
        return Ok(());
    }
    c.execute_batch("
        CREATE TABLE IF NOT EXISTS relevos_chat(ambito TEXT PRIMARY KEY,id TEXT NOT NULL UNIQUE) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS contextos_listos(ambito TEXT PRIMARY KEY, id TEXT NOT NULL,
            contexto BLOB NOT NULL, epoca INTEGER NOT NULL) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS ultimo_relevo(ambito TEXT PRIMARY KEY, id TEXT NOT NULL, item TEXT NOT NULL) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS requiere_continuidad BEFORE INSERT ON meta
          WHEN NEW.clave='pausasPorChat' BEGIN
            SELECT RAISE(ABORT,'Diario de continuidad incompatible con este lector');
          END;").map_err(err)?;
    let tiene_contexto: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('relevos_chat') WHERE name='contexto')",
        [], |r| r.get(0)).map_err(err)?;
    if !tiene_contexto {
        c.execute_batch("ALTER TABLE relevos_chat ADD COLUMN contexto BLOB;
            ALTER TABLE relevos_chat ADD COLUMN epoca INTEGER;").map_err(err)?;
    }
    if anterior != version {
        c.pragma_update(None, "user_version", version).map_err(err)?;
    }
    Ok(())
}

fn migrar_esquema_retenciones(c: &Connection) -> R<()> {
    let anterior: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('retenciones_legadas') WHERE name='alcance')",
        [], |r| r.get(0),
    ).map_err(err)?;
    if anterior {
        c.execute_batch("
            DROP INDEX IF EXISTS retenciones_legadas_alcance;
            ALTER TABLE retenciones_legadas ADD COLUMN hilo TEXT NOT NULL DEFAULT '';
            ALTER TABLE retenciones_legadas ADD COLUMN conv_id TEXT NOT NULL DEFAULT '';
            ALTER TABLE retenciones_legadas ADD COLUMN chat_id TEXT;
            ALTER TABLE retenciones_legadas ADD COLUMN liberada INTEGER NOT NULL DEFAULT 0;
            UPDATE retenciones_legadas AS r SET
                hilo=COALESCE((SELECT hilo FROM tareas WHERE tarea=r.tarea),''),
                conv_id=CASE WHEN json_valid(substr(alcance,6))
                    THEN COALESCE(json_extract(substr(alcance,6),'$[1]'),'') ELSE '' END,
                chat_id=CASE WHEN alcance LIKE 'chat:[%' AND json_valid(substr(alcance,6))
                    THEN json_extract(substr(alcance,6),'$[0]') END;
            ALTER TABLE retenciones_legadas DROP COLUMN alcance;
        ").map_err(err)?;
    }
    c.execute_batch("
        DROP TABLE IF EXISTS pausas_legadas;
        CREATE INDEX IF NOT EXISTS retenciones_legadas_conv ON retenciones_legadas(conv_id);
        CREATE INDEX IF NOT EXISTS ordenes_cola_pendientes ON ordenes(tarea)
            WHERE tipo IN ('enviar','aplicar_modelo') AND fase IN ('intencion','entregada');
    ").map_err(err)
}

fn migrar_acuses_retenciones(c: &Connection) -> R<()> {
    let existe: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('retenciones_legadas') WHERE name='acuse_incierto')",
        [], |r| r.get(0),
    ).map_err(err)?;
    if !existe {
        c.execute_batch(&format!("
            ALTER TABLE retenciones_legadas ADD COLUMN acuse_incierto INTEGER NOT NULL DEFAULT 0;
            UPDATE retenciones_legadas AS r SET acuse_incierto=1
            WHERE EXISTS(SELECT 1 FROM tareas t WHERE t.tarea=r.tarea AND {MENSAJE_LEGADO_REPUESTO});
        ")).map_err(err)?;
    }
    Ok(())
}

fn meta(c: &Connection, k: &str) -> R<String> {
    c.query_row("SELECT valor FROM meta WHERE clave=?", [k], |r| r.get(0))
        .map_err(err)
}

fn numero(c: &Connection, k: &str) -> R<u64> {
    meta(c, k)?.parse().map_err(err)
}

fn fijar(c: &Connection, k: &str, v: impl ToString) -> R<()> {
    c.execute(
        "INSERT INTO meta VALUES(?,?) ON CONFLICT(clave) DO UPDATE SET valor=excluded.valor",
        params![k, v.to_string()],
    )
    .map(|_| ())
    .map_err(err)
}

impl Escritor {
    fn abrir(
        db: PathBuf,
        sal: PathBuf,
        salida: bool,
        dominio: &'static str,
        claves: Arc<Mutex<Option<Arc<Claves>>>>,
        plazo: Duration,
    ) -> R<Self> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&db)
            .map_err(err)?;
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).map_err(err)?;
        let c = Connection::open(&db).map_err(err)?;
        c.busy_timeout(plazo).map_err(err)?;
        if !salida {
            verificar_version_cola(&c)?;
        }
        c.execute_batch("
            PRAGMA auto_vacuum=INCREMENTAL;
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            PRAGMA fullfsync=ON;
            PRAGMA checkpoint_fullfsync=ON;
            PRAGMA secure_delete=ON;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS meta(clave TEXT PRIMARY KEY, valor TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS tareas(
                tarea TEXT PRIMARY KEY, seq INTEGER, rev INTEGER, hilo TEXT, clase TEXT, estado TEXT,
                motivo TEXT, ts INTEGER, cancelando INTEGER, finalizada INTEGER, reserva INTEGER,
                epoca INTEGER, carga BLOB, conv_id TEXT NOT NULL DEFAULT '') WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS tareas_hilo ON tareas(hilo,clase,finalizada,seq);
            CREATE TABLE IF NOT EXISTS registros(
                seq INTEGER PRIMARY KEY, id TEXT, tarea TEXT, rev INTEGER, hilo TEXT, clase TEXT, tipo TEXT,
                estado TEXT, motivo TEXT, ts INTEGER, cancelando INTEGER, conv_id TEXT NOT NULL DEFAULT '');
            CREATE TABLE IF NOT EXISTS vistos(id BLOB PRIMARY KEY,seq INTEGER,ts INTEGER,epoca INTEGER,hmac BLOB) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS pasantes(
                secuencia INTEGER PRIMARY KEY,id TEXT UNIQUE NOT NULL,fase TEXT NOT NULL,ts INTEGER NOT NULL,carga BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS ordenes(
                id TEXT PRIMARY KEY,tarea TEXT,hilo TEXT,tipo TEXT,instancia TEXT,emitida INTEGER,
                fase TEXT,epoca INTEGER,carga BLOB);
            CREATE TABLE IF NOT EXISTS incorporadas(tarea TEXT PRIMARY KEY,ts INTEGER) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS confirmadas(id TEXT PRIMARY KEY,ts INTEGER,fase TEXT) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS recuperaciones_retomadas(
                tarea TEXT PRIMARY KEY, epoca INTEGER NOT NULL, carga BLOB NOT NULL
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS pausas(hilo TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS pausas_detener(chat TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS retenciones_legadas(
                tarea TEXT PRIMARY KEY, hilo TEXT NOT NULL, conv_id TEXT NOT NULL, chat_id TEXT,
                ambigua INTEGER NOT NULL, liberada INTEGER NOT NULL DEFAULT 0,
                acuse_incierto INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS contexto_flujo(
                relevo TEXT PRIMARY KEY, turno TEXT UNIQUE NOT NULL,
                confirmado INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS revisiones_liberacion(
                tarea TEXT PRIMARY KEY, rev INTEGER NOT NULL, epoca INTEGER NOT NULL,
                carga BLOB NOT NULL) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS traspasos(numero INTEGER PRIMARY KEY,direccion TEXT,ts INTEGER,ids TEXT);
            CREATE TABLE IF NOT EXISTS salida(id TEXT PRIMARY KEY,ts INTEGER,epoca INTEGER,carga BLOB,fase TEXT);
            CREATE INDEX IF NOT EXISTS salida_ts ON salida(ts);
        ").map_err(err)?;
        for tabla in ["tareas", "registros"] {
            let existe: bool = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='conv_id')",
                    [tabla],
                    |r| r.get(0),
                )
                .map_err(err)?;
            if !existe {
                c.execute_batch(&format!("ALTER TABLE {tabla} ADD COLUMN conv_id TEXT NOT NULL DEFAULT ''"))
                    .map_err(err)?;
            }
        }
        if salida {
            migrar_pausas(&c)?;
        } else {
            preparar_version_cola(&c)?;
        }
        migrar_esquema_retenciones(&c)?;
        migrar_acuses_retenciones(&c)?;
        c.execute_batch("CREATE INDEX IF NOT EXISTS modelos_vivos_seq ON tareas(seq)
            WHERE clase='modelo' AND finalizada=0;").map_err(err)?;
        if meta(&c, "instancia").is_err() {
            fijar(&c, "instancia", uuid()?)?;
            fijar(&c, "desde", ahora_ms())?;
            for (k, v) in [
                ("epoca", 1),
                ("seq", 0),
                ("compactado", 0),
                ("presion", 0),
                ("presionSeq", 0),
            ] {
                fijar(&c, k, v)?;
            }
        }
        c.execute_batch("COMMIT").map_err(err)?;
        Ok(Self {
            c,
            sal,
            dominio,
            claves,
            limites: Limites {
                por_hilo: 10_000,
                totales: 100_000,
                bytes: if salida { 16 * MIB } else { 64 * MIB },
                disco: None,
            },
            error_lote: None,
            disco_real: None,
            bytes_db: fs::metadata(&db).map_or(0, |m| m.len()),
            ruta: db,
        })
    }

    pub(super) fn epoca_salida(&mut self, epoca: u64) -> R<()> {
        let vigente = numero(&self.c, "epoca")?;
        if vigente == epoca {
            return Ok(());
        }
        if self.sal.exists() || vigente > epoca {
            return Err("DAEMON_HERMETIC_LOCK".into());
        }
        self.hermetico(epoca)?;
        Ok(())
    }

    pub(super) fn desbloquear(&mut self, dek: &[u8; 32]) -> R<u64> {
        let epoca = numero(&self.c, "epoca")?;
        let etiqueta = format!("{}/sal/{epoca}", self.dominio);
        let sal = match fs::read(&self.sal) {
            Ok(b) => {
                match MotorAuth::descifrar_con_dek(dek, &etiqueta, &b) {
                    Ok(s) => Zeroizing::new(s),
                    Err(_) => {
                        let n=self.c.query_row("SELECT (SELECT count(*) FROM tareas)+(SELECT count(*) FROM salida)",[],|r|entero(r,0)).map_err(err)?;
                        if n != 0 {
                            self.sin_claves();
                            return Err(DIARIO_ILEGIBLE.into());
                        }
                        return self.renovar_sal_vacia(dek);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut sal = Zeroizing::new(vec![0; 32]);
                getrandom::fill(&mut sal).map_err(err)?;
                let b = MotorAuth::cifrar_con_dek(dek, &etiqueta, &sal)?;
                escritura_sincronizada(&self.sal, &b)?;
                sal
            }
            Err(e) => return Err(err(e)),
        };
        if sal.len() != 32 {
            self.sin_claves();
            return Err(DIARIO_ILEGIBLE.into());
        }
        *super::mutex(&self.claves) = Some(Arc::new(Claves::derivar(&sal, dek, self.dominio, epoca)?));
        Ok(epoca)
    }

    fn renovar_sal_vacia(&mut self, dek: &[u8; 32]) -> R<u64> {
        fs::remove_file(&self.sal).map_err(err)?;
        self.desbloquear(dek)
    }

    pub(super) fn sin_claves(&mut self) {
        *super::mutex(&self.claves) = None;
    }

    fn lote(&mut self, lote: Vec<Box<dyn FnOnce(&mut Escritor) -> Confirmar + Send>>) {
        let inicio = self.c.execute_batch("BEGIN IMMEDIATE").map_err(err);
        if let Err(e) = inicio {
            self.error_lote = Some(e.clone());
            for f in lote {
                f(self)(Err(e.clone()));
            }
            self.error_lote = None;
            return;
        }
        let mut respuestas = Vec::with_capacity(lote.len());
        for f in lote {
            respuestas.push(f(self));

            if self.error_lote.is_none() && self.c.is_autocommit() {
                self.error_lote = Some("Se interrumpió la escritura del lote del diario.".into());
            }
        }
        let commit = match self.error_lote.take() {
            Some(e) => Err(e),
            None => self.c.execute_batch("COMMIT").map_err(err),
        };
        if commit.is_err() && !self.c.is_autocommit() {
            let _ = self.c.execute_batch("ROLLBACK");
        }
        for r in respuestas {
            r(commit.clone());
        }
    }

    pub(super) fn transaccion<T>(
        &mut self,
        f: impl FnOnce(&mut Escritura<'_>) -> R<T>,
    ) -> R<(T, Vec<Tarea>)> {
        if let Some(e) = &self.error_lote {
            return Err(e.clone());
        }
        self.c.execute_batch("SAVEPOINT registro").map_err(err)?;
        let claves = super::mutex(&self.claves).clone();
        let mut limites = self.limites;
        if limites.disco.is_none() {
            if self
                .disco_real
                .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1))
            {
                self.disco_real = ffi_daemon::espacio_disponible(&self.ruta)
                    .map(|b| (std::time::Instant::now(), b));
                self.bytes_db = [self.ruta.clone(), self.ruta.with_extension("db-wal")]
                    .iter()
                    .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
                    .sum();
            }
            limites.disco = self.disco_real.map(|(_, b)| b);
        }
        let mut w = Escritura {
            t: &self.c,
            claves: claves.as_deref(),
            dominio: self.dominio,
            cambios: Vec::new(),
            limites,
            bytes_db: self.bytes_db,
        };
        let r = f(&mut w);
        let cambios = w.cambios;
        match r {
            Ok(valor) => {
                self.c.execute_batch("RELEASE registro").map_err(err)?;
                Ok((valor, cambios))
            }
            Err(e) => {
                if self.c.is_autocommit() {
                    return Err(e);
                }
                self.c
                    .execute_batch("ROLLBACK TO registro; RELEASE registro")
                    .map_err(err)?;
                if e == "DIARIO_LLENO" {
                    self.presion(true)?;
                }
                Err(e)
            }
        }
    }

    fn presion(&mut self, activa: bool) -> R<()> {
        if (numero(&self.c, "presion")? != 0) != activa {
            let seq = siguiente(&self.c)?;
            fijar(&self.c, "presion", u64::from(activa))?;
            fijar(&self.c, "presionSeq", seq)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn configurar_limites(&mut self, req: &Value, disco: bool) {
        if disco {
            self.limites.disco = req["bytes"].as_u64();
        } else {
            if let Some(v) = req["tareasPorHilo"].as_u64() {
                self.limites.por_hilo = v;
            }
            if let Some(v) = req["tareasTotales"].as_u64() {
                self.limites.totales = v;
            }
            if let Some(v) = req["bytes"].as_u64() {
                self.limites.bytes = v;
            }
        }
    }

    pub(super) fn compactar(&mut self) -> R<()> {
        let ahora = ahora_ms();
        self.transaccion(|w|{
            let viejas=listar(w.t,"SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
                WHERE clase='flujo' AND estado='terminada' AND motivo='ok' AND ts<? AND carga IS NOT NULL
                AND tarea NOT IN (SELECT tarea FROM incorporadas)",ahora.saturating_sub(SIETE_DIAS) as i64)?;
            for t in viejas {w.paso(&t,"terminada","no_incorporada",&Value::Null)?;}
            if w.claves.is_some() {
                let modelos = listar(w.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas AS t
                    WHERE clase='modelo' AND finalizada=1 AND carga IS NOT NULL AND ts>=?
                    AND NOT EXISTS(SELECT 1 FROM tareas AS r WHERE r.hilo=t.hilo AND r.estado='reintentable')",
                    ahora.saturating_sub(SIETE_DIAS) as i64)?;
                for modelo in modelos {
                    let carga = w.carga(&modelo)?;
                    let mut recibo = recibo_modelo_mcp(&carga).unwrap_or(Value::Null);
                    if let Some(campos) = recibo.as_object_mut() {
                        if let Some(spec) = campos.remove("spec") {
                            campos.insert("resultadoModeloMcp".into(), spec);
                        }
                    }
                    if recibo != carga {
                        w.reemplazar_carga(&modelo, &recibo)?;
                    }
                }
            }
            Ok(())
        })?;
        let t = self.c.transaction().map_err(err)?;
        let hasta = numero(&t, "seq")?;
        t.execute(
            "DELETE FROM salida WHERE ts < CASE fase WHEN 'pendiente' THEN ? ELSE ? END",
            params![
                ahora.saturating_sub(24 * 60 * 60 * 1000) as i64,
                ahora.saturating_sub(SIETE_DIAS) as i64
            ],
        )
        .map_err(err)?;
        t.execute(
            "DELETE FROM vistos WHERE ts < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64],
        )
        .map_err(err)?;

        t.execute_batch("INSERT OR IGNORE INTO confirmadas SELECT id,emitida,fase FROM ordenes
            WHERE fase IN ('ejecutada','fallida') AND NOT (tipo='enviar' AND EXISTS(
                SELECT 1 FROM contexto_flujo WHERE turno=ordenes.tarea AND confirmado=0));
            DELETE FROM ordenes WHERE fase IN ('ejecutada','fallida')
                AND id IN (SELECT id FROM confirmadas);").map_err(err)?;
        t.execute(
            "DELETE FROM confirmadas WHERE ts < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64],
        )
        .map_err(err)?;
        t.execute(
            "DELETE FROM ordenes WHERE emitida < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64],
        )
        .map_err(err)?;
        t.execute(
            "DELETE FROM tareas WHERE finalizada=1 AND ts < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64],
        )
        .map_err(err)?;
        t.execute("DELETE FROM recuperaciones_retomadas WHERE NOT EXISTS (
            SELECT 1 FROM tareas WHERE tareas.tarea=recuperaciones_retomadas.tarea)", []).map_err(err)?;
        t.execute(&format!("DELETE FROM retenciones_legadas WHERE NOT EXISTS(
            SELECT 1 FROM tareas t WHERE t.tarea=retenciones_legadas.tarea AND {OPERACION_LEGADA_VIVA})"),
            []).map_err(err)?;
        t.execute("DELETE FROM revisiones_liberacion WHERE NOT EXISTS(
            SELECT 1 FROM tareas t WHERE t.tarea=revisiones_liberacion.tarea)", []).map_err(err)?;
        t.execute("DELETE FROM registros WHERE tarea IN (SELECT tarea FROM tareas WHERE finalizada=1) OR ts < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64]).map_err(err)?;
        t.execute(
            "UPDATE tareas AS t SET carga=NULL WHERE finalizada=1 AND clase NOT IN ('consulta','flujo')
            AND NOT (clase='turno' AND estado='fallida' AND motivo IN ('reinicio','incierto','recuperacion_resuelta','cuota'))
            AND NOT (clase='turno' AND estado='terminada' AND motivo='ok')
            AND NOT (clase='mensaje' AND estado='terminada' AND motivo='ok')
            AND NOT (clase='mensaje' AND estado='cancelada' AND motivo='cancelada')
            AND clase!='modelo'",
            [],
        )
        .map_err(err)?;
        t.execute(
            "DELETE FROM incorporadas WHERE ts < ?",
            [ahora.saturating_sub(SIETE_DIAS) as i64],
        )
        .map_err(err)?;
        fijar(&t, "compactado", hasta)?;
        t.commit().map_err(err)?;
        {
            let mut vacuum = self.c.prepare("PRAGMA incremental_vacuum").map_err(err)?;
            let mut filas = vacuum.query([]).map_err(err)?;
            while filas.next().map_err(err)?.is_some() {}
        }
        let ocupado: i64 = self
            .c
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(err)?;
        if ocupado != 0 {
            return Err("Checkpoint del diario ocupado".into());
        }
        let (hilo,total):(u64,u64) = self.c.query_row(
            "SELECT coalesce(max(n),0),coalesce(sum(n),0) FROM (SELECT count(*) n FROM tareas WHERE finalizada=0 AND reserva>0 GROUP BY hilo)",
            [],|r| Ok((entero(r,0)?,entero(r,1)?))).map_err(err)?;
        if hilo.saturating_mul(5) < self.limites.por_hilo.saturating_mul(4)
            && total.saturating_mul(5) < self.limites.totales.saturating_mul(4)
        {
            self.presion(false)?;
        }
        Ok(())
    }

    pub(super) fn hermetico(&mut self, nueva: u64) -> R<Vec<Tarea>> {
        self.sin_claves();
        if numero(&self.c, "epoca")? >= nueva {
            return Ok(Vec::new());
        }
        let con_relevos = super::CONTINUIDAD && self.dominio == DOMINIO;
        let (_, cambios) = self.transaccion(|w| {
            if con_relevos { w.t.execute_batch("DELETE FROM relevos_chat; DELETE FROM contextos_listos; DELETE FROM ultimo_relevo;").map_err(err)?; }
            fijar(w.t,"epoca",nueva)?;
            for anterior in w.vivas()? {
                let mut fin = anterior.clone();
                fin.cancelando = false;
                fin.estado = "cancelada".into();
                fin.motivo = "hermetico".into();
                w.cambiar(&uuid()?,fin,anterior.rev,&Value::Null,false)?;
            }
            w.t.execute_batch("DELETE FROM pasantes; DELETE FROM pausas; DELETE FROM pausas_detener; DELETE FROM retenciones_legadas; DELETE FROM revisiones_liberacion; DELETE FROM contexto_flujo; DELETE FROM confirmadas; DELETE FROM recuperaciones_retomadas; DELETE FROM ordenes; DELETE FROM vistos; DELETE FROM salida; UPDATE tareas SET carga=NULL;").map_err(err)?;
            Ok(())
        })?;
        Ok(cambios)
    }
}

pub(super) fn consultar_archivo_receptor(run: &Path, orden: &Orden) -> R<String> {
    let c = Connection::open_with_flags(
        run.join("salida-app.v1.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(err)?;
    let instancia = meta(&c, "instancia")?;
    let desde = numero(&c, "desde")?.max(ahora_ms().saturating_sub(SIETE_DIAS));
    if instancia != orden.instancia || orden.emitida < desde {
        return Ok("sin_historial".into());
    }
    c.query_row(
        "SELECT fase FROM salida WHERE id=? AND fase!='pendiente'",
        [&orden.id],
        |r| r.get(0),
    )
    .optional()
    .map(|f| f.unwrap_or_else(|| "desconocida".into()))
    .map_err(err)
}

pub(super) fn escritura_sincronizada(ruta: &Path, b: &[u8]) -> R<()> {
    let dir = ruta.parent().ok_or("Falta directorio de estado")?;
    let nombre = ruta
        .file_name()
        .ok_or("Falta nombre del archivo")?
        .to_string_lossy();
    let temporal = dir.join(format!(".{nombre}.tmp"));
    let _ = fs::remove_file(&temporal);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporal)
        .map_err(err)?;
    let r = f
        .write_all(b)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&temporal, ruta));
    if r.is_err() {
        let _ = fs::remove_file(temporal);
    }
    r.map_err(err)?;
    sincronizar_dir(dir)
}

pub(super) fn sincronizar_dir(dir: &Path) -> R<()> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(err)
}

fn siguiente(c: &Connection) -> R<u64> {
    let seq = numero(c, "seq")?
        .checked_add(1)
        .ok_or("Secuencia del diario agotada")?;
    fijar(c, "seq", seq)?;
    Ok(seq)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tarea {
    pub(super) seq: u64,
    pub(super) tarea: String,
    pub(super) rev: u64,
    pub(super) hilo_id: String,
    pub(super) conv_id: String,
    pub(super) clase: String,
    pub(super) estado: String,
    pub(super) motivo: String,
    pub(super) ts: u64,
    pub(super) cancelando: bool,
}

impl Tarea {
    pub(super) fn nueva(id: &str, hilo: &str, conv_id: &str, clase: &str) -> Self {
        Self {
            seq: 0,
            tarea: id.into(),
            rev: 0,
            hilo_id: hilo.into(),
            conv_id: conv_id.into(),
            clase: clase.into(),
            estado: "pendiente".into(),
            motivo: "ok".into(),
            ts: 0,
            cancelando: false,
        }
    }

    pub(super) fn finalizada(&self) -> bool {
        matches!(
            self.estado.as_str(),
            "terminada" | "fallida" | "cancelada" | "expirada" | "traspasada"
        )
    }

    pub(super) fn recuperacion_pendiente(&self) -> bool {
        self.clase == "turno" && self.estado == "fallida" && matches!(self.motivo.as_str(), "reinicio" | "incierto")
    }

    pub(super) fn pasar(&self, estado: &str, motivo: &str) -> Self {
        let mut t = self.clone();
        t.estado = estado.into();
        t.motivo = motivo.into();
        if t.finalizada() {
            t.cancelando = false;
        }
        t
    }
}

fn fila(r: &rusqlite::Row<'_>) -> rusqlite::Result<Tarea> {
    Ok(Tarea {
        seq: entero(r, 0)?,
        tarea: r.get(1)?,
        rev: entero(r, 2)?,
        hilo_id: r.get(3)?,
        clase: r.get(4)?,
        estado: r.get(5)?,
        motivo: r.get(6)?,
        ts: entero(r, 7)?,
        cancelando: r.get(8)?,
        conv_id: r.get(9)?,
    })
}

pub(super) fn clave_retencion(hilo: &str, conv: &str, chat: Option<&str>) -> String {
    match chat {
        Some(chat) => format!("chat:{}", json!([chat, conv])),
        None => format!("hilo:{}", json!([hilo, conv])),
    }
}

fn clave_vistos(id: &str) -> rusqlite::types::Value {
    if id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        }) {
        let sin_guiones = id.replace('-', "");
        if sin_guiones.len() == 32 {
            hex::decode(sin_guiones)
                .ok()
                .map(rusqlite::types::Value::Blob)
        } else {
            None
        }
    } else {
        None
    }
    .unwrap_or_else(|| rusqlite::types::Value::Text(id.into()))
}

fn recibo_modelo_mcp(carga: &Value) -> Option<Value> {
    let chat = carga["chatId"].as_str().filter(|chat| !chat.is_empty())?;
    let solicitud = carga["solicitudModeloMcp"].as_object()?;
    let spec = carga.get("resultadoModeloMcp").unwrap_or(&carga["spec"]);
    let modelo = spec["modelo"].as_str()?;
    let esfuerzo = spec["esfuerzo"].as_str()?;
    if spec["proveedor"] != "codex" {
        return None;
    }
    Some(json!({
        "chatId":chat,
        "solicitudModeloMcp":{
            "modelo":solicitud.get("modelo").and_then(Value::as_str),
            "esfuerzo":solicitud.get("esfuerzo").and_then(Value::as_str)
        },
        "spec":{"proveedor":"codex","modelo":modelo,"esfuerzo":esfuerzo}
    }))
}

#[derive(Clone)]
pub(super) struct AmbitoRetencion {
    pub(super) hilo: String,
    pub(super) conv: String,
    pub(super) chat: Option<String>,
    pub(super) conv_unica: bool,
}

impl AmbitoRetencion {
    pub(super) fn clave(&self) -> String {
        clave_retencion(&self.hilo, &self.conv, self.chat.as_deref())
    }
}

const DUENO_RETENCION: &str = "r.conv_id=?2 AND r.conv_id<>'' AND (
    (r.chat_id IS NOT NULL AND r.chat_id IS ?3)
    OR (r.chat_id IS NULL AND ?4 AND (?3 IS NOT NULL OR r.hilo=?1)))";

const MENSAJE_LEGADO_REPUESTO: &str = "(t.clase='mensaje' AND t.estado='pendiente'
    AND EXISTS(SELECT 1 FROM registros p WHERE p.tarea=t.tarea AND p.rev=t.rev-1 AND p.estado='en_curso'))";

const OPERACION_LEGADA_VIVA: &str = "(
    (t.finalizada=0 AND t.clase IN ('turno','mensaje','modelo'))
    OR (t.clase='turno' AND t.estado='fallida' AND t.motivo IN ('reinicio','incierto'))
    OR EXISTS(SELECT 1 FROM ordenes o WHERE o.tarea=t.tarea
        AND o.tipo IN ('enviar','aplicar_modelo') AND o.fase IN ('intencion','entregada')))";

fn listar(c: &Connection, sql: &str, arg: impl rusqlite::ToSql) -> R<Vec<Tarea>> {
    let mut s = c.prepare(sql).map_err(err)?;
    let filas = s.query_map([arg], fila).map_err(err)?;
    filas.collect::<rusqlite::Result<Vec<_>>>().map_err(err)
}

pub(super) struct Escritura<'a> {
    pub(super) t: &'a Connection,
    claves: Option<&'a Claves>,
    dominio: &'static str,
    cambios: Vec<Tarea>,
    limites: Limites,
    bytes_db: u64,
}

impl<'a> Escritura<'a> {
    fn solo_lectura(t: &'a Connection, claves: Option<&'a Claves>, dominio: &'static str) -> Self {
        Self { t, claves, dominio, cambios: Vec::new(), bytes_db: 0,
            limites: Limites { por_hilo: 0, totales: 0, bytes: 0, disco: None } }
    }
}

impl Escritura<'_> {
    fn fijar_liberacion(&self, tarea: &Tarea, rev: u64, anterior: Option<&str>, chat: Option<&str>) -> R<()> {
        let aad = self.aad(&rev.to_string(), &tarea.tarea, &tarea.conv_id, "liberacion");
        let hecho = self.sellar(&aad, &json!({"anterior":anterior,"chatId":chat}))?;
        self.t.execute("INSERT INTO revisiones_liberacion VALUES(?,?,?,?)",
            params![tarea.tarea,rev as i64,numero(self.t,"epoca")? as i64,hecho]).map_err(err)?;
        Ok(())
    }

    pub(super) fn migrar_retenciones_legadas(&self) -> R<()> {
        let anteriores = self.t.prepare("SELECT r.tarea,r.chat_id FROM retenciones_legadas r
            JOIN tareas t ON t.tarea=r.tarea AND t.conv_id=r.conv_id
            WHERE r.liberada=1 AND NOT EXISTS(
                SELECT 1 FROM revisiones_liberacion l WHERE l.tarea=r.tarea)")
            .map_err(err)?.query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?)))
            .map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
        for (id, legado) in anteriores {
            let t = self.tarea(&id)?.ok_or("Falta la operación liberada")?;
            let carga = self.carga(&t)?;
            let origen = carga["chatId"].as_str().or(carga["alojamiento"]["chatId"].as_str())
                .filter(|s| !s.is_empty());
            let chat = origen.or(legado.as_deref().filter(|s| !s.is_empty()));
            self.fijar_liberacion(&t, t.rev, origen, chat)?;
        }

        let hilos = self.t.prepare("SELECT hilo FROM pausas WHERE hilo NOT LIKE 'chat:[%' AND hilo NOT LIKE 'hilo:[%'")
            .map_err(err)?.query_map([], |r| r.get::<_, String>(0)).map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
        for hilo in hilos {
            let tareas = listar(self.t, &format!("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
                FROM tareas t WHERE hilo=? AND {OPERACION_LEGADA_VIVA}"), &hilo)?;
            let operaciones = tareas.iter().map(|t| {
                let carga = self.carga(t)?;
                let chat = carga["alojamiento"]["chatId"].as_str().or(carga["chatId"].as_str())
                    .filter(|id| !id.is_empty()).map(str::to_owned);
                Ok((t, chat))
            }).collect::<R<Vec<_>>>()?;
            let ambigua = operaciones.first().is_some_and(|(primera, chat)| {
                primera.conv_id.is_empty() || operaciones.iter().any(|(t, otro_chat)| {
                    t.conv_id != primera.conv_id || otro_chat != chat
                })
            });
            self.fijar_pausa(&hilo, false)?;
            for (t, chat) in operaciones {
                self.t.execute(&format!("INSERT OR IGNORE INTO retenciones_legadas
                    (tarea,hilo,conv_id,chat_id,ambigua,acuse_incierto)
                    SELECT t.tarea,?2,t.conv_id,?3,?4,{MENSAJE_LEGADO_REPUESTO} FROM tareas t WHERE t.tarea=?1"),
                    params![t.tarea, hilo, chat, ambigua]).map_err(err)?;
            }
        }
        Ok(())
    }

    pub(super) fn conciliar_guias(&mut self) -> R<()> {
        if !super::CONTINUIDAD { return Ok(()); }
        let lista: bool = self.t.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE clave='guiasP6' AND valor='2')",
            [], |r| r.get(0)).map_err(err)?;
        if lista { return Ok(()); }

        let candidatas = listar(self.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
            FROM tareas t WHERE clase='mensaje' AND estado='pendiente' AND rev>=?
            AND NOT EXISTS(SELECT 1 FROM retenciones_legadas r WHERE t.tarea=r.tarea)
            ORDER BY seq", 3)?;
        for t in candidatas {
            let mut carga = self.carga(&t)?;
            let chat = carga["chatId"].as_str().filter(|id| !id.is_empty());
            let clave = clave_retencion(&t.hilo_id, &t.conv_id, chat);
            let pausada: bool = self.t.query_row("SELECT EXISTS(SELECT 1 FROM pausas WHERE hilo=?)",
                [&clave], |r| r.get(0)).map_err(err)?;
            if !pausada || carga["errorEnvio"].is_string() { continue; }
            if chat.is_none() {
                self.t.execute("INSERT INTO retenciones_legadas
                    (tarea,hilo,conv_id,chat_id,ambigua,acuse_incierto) VALUES(?,?,?,NULL,1,1)",
                    params![t.tarea,t.hilo_id,t.conv_id]).map_err(err)?;
            }
            if carga["posicionEnvio"].is_null() { carga["posicionEnvio"] = json!(t.seq); }
            carga["revisionAnterior"] = json!(t.rev);
            self.paso(&t, "en_curso", "incierto", &carga)?;
        }
        fijar(self.t, "guiasP6", 2)
    }

    pub(super) fn comprobar_exportacion(&self) -> R<()> {
        if !super::CONTINUIDAD { return Ok(()); }
        let pendiente: bool = self.t.query_row("SELECT EXISTS(SELECT 1 FROM relevos_chat)
            OR EXISTS(SELECT 1 FROM contextos_listos) OR EXISTS(SELECT 1 FROM pausas_detener)
            OR EXISTS(SELECT 1 FROM pausas) OR EXISTS(SELECT 1 FROM retenciones_legadas WHERE liberada=0)
            OR EXISTS(SELECT 1 FROM tareas WHERE clase='mensaje' AND estado='en_curso' AND motivo='incierto')",
            [], |r| r.get(0)).map_err(err)?;
        if pendiente { return Err("Hay pausas o entregas sin confirmar que el lector anterior no puede mostrar.".into()); }
        for t in self.vivas()?.into_iter().filter(|t| t.clase == "mensaje") {
            let carga = self.carga(&t)?;
            if carga["traspasoRelevo"].is_string() || carga["origenRelevo"].is_string() {
                return Err("El lector anterior no conserva el contexto de un mensaje pendiente.".into());
            }
        }
        Ok(())
    }

    pub(super) fn registrar_apagado_explicito(&self) -> R<()> {
        self.t.execute("DELETE FROM pasantes WHERE fase IN ('pendiente','en_curso')", []).map_err(err)?;
        fijar(self.t, "apagadoExplicitoHasta", numero(self.t, "seq")?)
    }

    pub(super) fn anterior_al_apagado_explicito(&self, t: &Tarea) -> R<bool> {
        let valor: Option<String> = self.t.query_row(
            "SELECT valor FROM meta WHERE clave='apagadoExplicitoHasta'", [], |r| r.get(0),
        ).optional().map_err(err)?;
        Ok(valor.map(|v| v.parse::<u64>().map_err(err)).transpose()?.is_some_and(|seq| t.seq <= seq))
    }

    pub(super) fn resumen_tarea(&self, t: &Tarea) -> R<Value> {
        let mut resumen = json!(t);
        if self.claves.is_none() {
            return Ok(resumen);
        }
        if t.clase == "turno" && t.estado == "fallida" && t.motivo == "cuota" {
            let carga = self.carga(t)?;
            if carga["cuota"].is_object() && carga["revOrigen"].as_u64() == t.rev.checked_sub(1) {
                resumen["cuota"] = carga["cuota"].clone();
                resumen["chatId"] = carga["chatId"].clone();
            }
        }
        if let Some(recibo) = self.recibo_modelo_mcp(t)? {
            resumen["chatId"] = recibo["chatId"].clone();
        }
        if matches!(t.clase.as_str(), "turno" | "mensaje") && t.estado == "terminada"
            || t.clase == "mensaje" && t.estado == "cancelada"
        {
            let carga = self.carga(t)?;
            if let Some(chat) = carga["chatId"].as_str().or(carga["alojamiento"]["chatId"].as_str()) {
                resumen["chatId"] = json!(chat);
            }
            if t.clase == "mensaje" && carga["turnoId"].is_string() {
                resumen["turnoId"] = carga["turnoId"].clone();
            }
            if t.clase == "mensaje" && carga["acuseEnvio"].is_object() {
                resumen["gen"] = carga["gen"].clone();
                resumen["acuseEnvio"] = carga["acuseEnvio"].clone();
            }
        } else if t.recuperacion_pendiente() {
            let carga = self.carga(t)?;
            let identidad = &carga["alojamiento"];
            if let Some(chat) = identidad["chatId"].as_str().filter(|_| identidad["sesionMotor"]
                .as_str().is_some_and(|s| !s.is_empty())
                && identidad["instancia"].is_string() && identidad["gen"].is_u64()
            ) {
                let avance = &carga["avanceConfirmado"];
                let herramientas = avance["herramientas"].as_array().map(Vec::as_slice).unwrap_or_default();
                let paso = if herramientas.iter().any(|h| h["confirmada"] != true) {
                    "herramienta_incierta"
                } else if !herramientas.is_empty() {
                    "herramientas_confirmadas"
                } else if avance["texto"].as_str().is_some_and(|s| !s.is_empty()) {
                    "texto_confirmado"
                } else {
                    match (carga["acuseEnvio"]["estado"].as_str(), carga["acuseEnvio"]["fase"].as_str()) {
                        (_, Some("ejecutada")) => "envio_confirmado",
                        (Some("recibida"), _) | (_, Some("entregada")) => "envio_recibido",
                        (_, Some("intencion")) if carga["sinDespachoVerificado"] == true => "reserva",
                        _ => "envio_incierto",
                    }
                };
                resumen["recuperacion"] = json!({"chatId":chat, "sesionMotor":identidad["sesionMotor"],
                    "proveedor":identidad["proveedor"],"paso":paso,"puedeContinuar":!self.final_posterior(t, chat)?,
                    "itemId":carga["itemId"]});
            }
        }
        if matches!(t.clase.as_str(), "modelo" | "mensaje" | "turno") {
            let hecho = self.t.query_row("SELECT rev,epoca,carga FROM revisiones_liberacion WHERE tarea=?",
                [&t.tarea], |r| Ok((entero(r,0)?, entero(r,1)?, r.get::<_,Vec<u8>>(2)?)))
                .optional().map_err(err)?;
            if let Some((rev,epoca,bytes)) = hecho {
                let aad = self.aad(&rev.to_string(), &t.tarea, &t.conv_id, "liberacion");
                let hecho = self.abrir_carga(&aad, epoca, Some(bytes))?;
                let previo = t.rev < rev;
                if previo { resumen["retencionLegada"] = json!(true); }
                let dueno = &hecho[if previo { "anterior" } else { "chatId" }];
                if dueno.is_string() {
                    resumen["chatId"] = dueno.clone();
                } else {
                    resumen.as_object_mut().unwrap().remove("chatId");
                    if !previo { resumen["sinPropietario"] = json!(true); }
                }
            } else if self.tiene_retencion_legada(&t.tarea)? {
                resumen["retencionLegada"] = json!(true);
                let carga = self.carga(t)?;
                if let Some(chat) = carga["chatId"].as_str().or(carga["alojamiento"]["chatId"].as_str())
                    .filter(|s| !s.is_empty())
                {
                    resumen["chatId"] = json!(chat);
                }
            }
        }
        Ok(resumen)
    }

    pub(super) fn turno_posterior(&self, t: &Tarea) -> R<bool> {
        self.t.query_row("SELECT EXISTS(SELECT 1 FROM tareas WHERE hilo=? AND conv_id=?
            AND clase IN ('turno','modelo') AND seq>?)",params![t.hilo_id,t.conv_id,t.seq as i64],|r|r.get(0)).map_err(err)
    }

    pub(super) fn final_posterior(&self, turno: &Tarea, chat: &str) -> R<bool> {
        let mut q = self.t.prepare("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
            FROM tareas WHERE clase='turno' AND estado='terminada' AND conv_id=? AND seq>? ORDER BY seq DESC").map_err(err)?;
        let mut filas = q.query(params![turno.conv_id, turno.seq as i64]).map_err(err)?;
        while let Some(r) = filas.next().map_err(err)? {
            let cierre = self.carga(&fila(r).map_err(err)?)?;
            if cierre["chatId"].as_str().or(cierre["alojamiento"]["chatId"].as_str()) == Some(chat) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn tarea(&self, id: &str) -> R<Option<Tarea>> {
        self.t.query_row("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas WHERE tarea=?",[id],fila)
            .optional().map_err(err)
    }

    pub(super) fn envios_referenciados(&self) -> R<std::collections::HashSet<String>> {
        let mut vivos = std::collections::HashSet::new();
        let mut q = self.t.prepare("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
            FROM tareas WHERE carga IS NOT NULL AND clase IN ('mensaje','turno')").map_err(err)?;
        for t in q.query_map([], fila).map_err(err)? {
            if let Some(sha) = self.carga(&t.map_err(err)?)?["c12"]["sha"].as_str() {
                vivos.insert(sha.to_owned());
            }
        }
        for o in self.ordenes_incompletas()? {
            if let Some(sha) = o.valor["c12"]["sha"].as_str() { vivos.insert(sha.to_owned()); }
        }
        Ok(vivos)
    }

    pub(super) fn vivas(&self) -> R<Vec<Tarea>> {
        listar(self.t,"SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas WHERE finalizada=? ORDER BY seq",false)
    }

    pub(super) fn pendientes(&self, hilo: &str, clase: &str) -> R<Vec<Tarea>> {
        let mut q = self
            .t
            .prepare(
                "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE hilo=? AND clase=? AND estado='pendiente' ORDER BY seq",
            )
            .map_err(err)?;
        let filas = q.query_map(params![hilo, clase], fila).map_err(err)?;
        filas.collect::<rusqlite::Result<Vec<_>>>().map_err(err)
    }

    pub(super) fn mensajes_pendientes_en_conversacion(&self, conv: &str) -> R<Vec<Tarea>> {
        listar(self.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE conv_id=? AND clase='mensaje' AND estado='pendiente' ORDER BY seq", conv)
    }

    pub(super) fn detener_cola(&self, chat: &str, detener: bool) -> R<()> {
        let sql = if detener {
            "INSERT OR IGNORE INTO pausas_detener(chat) VALUES(?)"
        } else {
            "DELETE FROM pausas_detener WHERE chat=?"
        };
        self.t.execute(sql, [chat]).map(|_| ()).map_err(err)
    }

    pub(super) fn entregas_inciertas(&self, ambito: &AmbitoRetencion) -> R<Vec<(Tarea, Value)>> {
        if !super::CONTINUIDAD { return Ok(Vec::new()); }
        let tareas = listar(self.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id
            FROM tareas WHERE (conv_id=? OR conv_id='') AND clase='mensaje'
            AND estado='en_curso' AND motivo='incierto' ORDER BY seq", &ambito.conv)?;
        let mut filas = Vec::new();
        for t in tareas {
            let carga = self.carga(&t)?;
            let propio = match carga["chatId"].as_str() {
                Some(id) => Some(id) == ambito.chat.as_deref(),
                None => self.operacion_legada(&t.tarea, ambito)?
                    .map_or(ambito.chat.is_none() && t.hilo_id == ambito.hilo && t.conv_id == ambito.conv, |(propia, _)| propia),
            };
            if propio { filas.push((t, carga)); }
        }
        filas.sort_by_key(|(t, carga)| carga["posicionEnvio"].as_u64().unwrap_or(t.seq));
        Ok(filas)
    }

    pub(super) fn relevo(&self, ambito: &AmbitoRetencion) -> R<Option<String>> {
        if !super::CONTINUIDAD { return Ok(None); }
        self.t.query_row("SELECT id FROM relevos_chat WHERE ambito=?", [ambito.clave()],
            |r| r.get(0)).optional().map_err(err)
    }

    pub(super) fn iniciar_relevo(&self, ambito: &AmbitoRetencion) -> R<String> {
        let id = uuid()?;
        if self.t.execute("INSERT OR IGNORE INTO relevos_chat(ambito,id) VALUES(?,?)",
            params![ambito.clave(), id]).map_err(err)? != 1 {
            return Err("Ya hay un cambio de proveedor en pausa. Revisa la cola del chat.".into());
        }
        Ok(id)
    }

    pub(super) fn contexto_relevo(&self, ambito: &AmbitoRetencion, id: &str) -> R<Value> {
        self.resguardo_relevo(ambito, id).map(|(datos, _)| datos)
    }

    pub(super) fn resguardo_relevo(&self, ambito: &AmbitoRetencion, id: &str) -> R<(Value, Option<Value>)> {
        let fila = self.t.query_row("SELECT epoca,contexto FROM relevos_chat
            WHERE ambito=? AND id=? AND contexto IS NOT NULL", params![ambito.clave(),id],
            |r| Ok((entero(r,0)?, r.get::<_,Vec<u8>>(1)?))).optional().map_err(err)?;
        let Some((epoca,cifrada)) = fila else { return Ok((Value::Null, None)); };
        let mut contexto = self.abrir_carga(&self.aad(id, id, &ambito.clave(), "relevo"), epoca, Some(cifrada))?;
        if !contexto["contexto"].is_string() { return Err("Contexto de relevo no disponible".into()); }
        let anterior = contexto.as_object_mut().and_then(|c| c.remove("renovacionDe"));
        Ok((contexto, anterior))
    }

    pub(super) fn guardar_contexto_relevo(&self, ambito: &AmbitoRetencion, id: &str, datos: &Value) -> R<()> {
        if self.relevo(ambito)?.as_deref() != Some(id) { return Err("El relevo cambió".into()); }
        let previo = self.contexto_relevo(ambito, id)?;
        if previo == *datos { return Ok(()); }
        if !previo.is_null() { return Err("El relevo ya tiene otro contexto".into()); }
        let clave = ambito.clave();
        let carga = self.sellar(&self.aad(id, id, &clave, "relevo"), datos)?.ok_or("Falta el contexto")?;
        self.admitir(&Tarea::nueva(id, &ambito.hilo, &ambito.conv, "mensaje"), carga.len() as u64)?;
        self.t.execute("UPDATE relevos_chat SET contexto=?,epoca=? WHERE ambito=? AND id=?",
            params![carga, i64::try_from(numero(self.t, "epoca")?).map_err(err)?, clave, id]).map_err(err)?;
        Ok(())
    }

    pub(super) fn dejar_contexto_listo(&self, ambito: &AmbitoRetencion, id: &str) -> R<()> {
        if self.t.execute("INSERT OR REPLACE INTO contextos_listos(ambito,id,contexto,epoca)
            SELECT ambito,id,contexto,epoca FROM relevos_chat WHERE ambito=? AND id=? AND contexto IS NOT NULL",
            params![ambito.clave(),id]).map_err(err)? != 1 { return Err("El relevo cambió".into()); }
        Ok(())
    }

    pub(super) fn retirar_contexto_listo(&self, ambito: &AmbitoRetencion) -> R<()> {
        self.t.execute("DELETE FROM contextos_listos WHERE ambito=?", [ambito.clave()]).map(|_| ()).map_err(err)
    }

    pub(super) fn contexto_listo(&self, ambito: &AmbitoRetencion) -> R<Option<(String, Value)>> {
        if !super::CONTINUIDAD { return Ok(None); }
        let clave = ambito.clave();
        let fila = self.t.query_row("SELECT id,epoca,contexto FROM contextos_listos WHERE ambito=?", [&clave],
            |r| Ok((r.get::<_,String>(0)?, entero(r,1)?, r.get::<_,Vec<u8>>(2)?))).optional().map_err(err)?;
        let Some((id,epoca,cifrada)) = fila else { return Ok(None); };
        let mut datos = self.abrir_carga(&self.aad(&id,&id,&clave,"relevo"),epoca,Some(cifrada))?;
        if let Some(obj) = datos.as_object_mut() { obj.remove("renovacionDe"); }
        if !datos["contexto"].is_string() { return Err("Contexto del próximo envío no disponible".into()); }
        Ok(Some((id,datos)))
    }

    pub(super) fn liberar_relevo(&self, ambito: &AmbitoRetencion, id: &str) -> R<()> {
        if self.t.execute("DELETE FROM relevos_chat WHERE ambito=? AND id=?",
            params![ambito.clave(), id]).map_err(err)? != 1 {
            return Err("El relevo ya cambió. Actualiza la cola.".into());
        }
        Ok(())
    }

    pub(super) fn adoptar_relevo(&self, anterior: String, nueva: String) -> R<()> {
        self.t.execute("UPDATE relevos_chat SET ambito=? WHERE ambito=?", params![nueva, anterior]).map_err(err)?;
        Ok(())
    }

    pub(super) fn pausa(&self, ambito: &AmbitoRetencion, chat: &str) -> R<bool> {
        let pausada = self.t
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pausas WHERE hilo=?) OR EXISTS(SELECT 1 FROM pausas_detener WHERE chat=?)",
                [ambito.clave().as_str(), chat],
                |r| r.get(0),
            )
            .map_err(err)?;
        Ok(pausada || self.relevo(ambito)?.is_some() || self.pausa_legada(ambito)? || !self.entregas_inciertas(ambito)?.is_empty())
    }

    pub(super) fn pausa_legada(&self, ambito: &AmbitoRetencion) -> R<bool> {
        self.t.query_row(&format!("SELECT EXISTS(SELECT 1 FROM retenciones_legadas r JOIN tareas t ON t.tarea=r.tarea
            WHERE r.liberada=0 AND {DUENO_RETENCION} AND {OPERACION_LEGADA_VIVA})"),
            params![ambito.hilo, ambito.conv, ambito.chat, ambito.conv_unica], |r| r.get(0)).map_err(err)
    }

    pub(super) fn liberar_pausa_legada(&mut self, ambito: &AmbitoRetencion, solo_tecnica: bool, vinculo_verificado: bool) -> R<()> {
        let ids = self.t.prepare(&format!("SELECT r.tarea FROM retenciones_legadas r JOIN tareas t ON t.tarea=r.tarea
            WHERE r.liberada=0 AND {DUENO_RETENCION} AND {OPERACION_LEGADA_VIVA}
            AND (NOT ?5 OR (r.ambigua=0 AND r.acuse_incierto=0 AND NOT
                (t.clase='turno' AND t.estado='fallida' AND t.motivo='incierto'))) ORDER BY t.seq"))
            .map_err(err)?.query_map(params![ambito.hilo, ambito.conv, ambito.chat, ambito.conv_unica, solo_tecnica],
                |r| r.get::<_,String>(0)).map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
        for id in ids {
            let mut tarea = self.tarea(&id)?.ok_or("Falta la operación retenida")?;
            let mut carga = self.carga(&tarea)?;
            let anterior = carga["chatId"].as_str().or(carga["alojamiento"]["chatId"].as_str())
                .filter(|c| !c.is_empty()).map(str::to_owned);
            let confirmado = ambito.chat.as_deref().filter(|_| vinculo_verificado);
            if matches!((anterior.as_deref(), confirmado), (Some(a),Some(b)) if a != b) {
                return Err("VINCULO_CAMBIADO".into());
            }
            let chat = anterior.as_deref().or(confirmado);
            let rev = tarea.rev + 1;
            self.fijar_liberacion(&tarea, rev, anterior.as_deref(), chat)?;
            if let Some(chat) = chat {
                if let Some(c) = carga.as_object_mut() {
                    c.insert("chatId".into(), json!(chat));
                    self.reemplazar_carga(&tarea, &carga)?;
                }
            }
            self.t.execute("UPDATE retenciones_legadas SET liberada=1,chat_id=COALESCE(chat_id,?) WHERE tarea=?",
                params![chat,id]).map_err(err)?;

            self.t.execute("UPDATE tareas SET rev=? WHERE tarea=? AND rev=?",
                params![rev as i64,id,tarea.rev as i64]).map_err(err)?;
            tarea.rev = rev;
            tarea.seq = siguiente(self.t)?;
            self.t.execute("INSERT INTO registros VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                params![tarea.seq as i64,uuid()?,id,rev as i64,tarea.hilo_id,tarea.clase,"tarea_estado",
                    tarea.estado,tarea.motivo,tarea.ts as i64,tarea.cancelando,tarea.conv_id]).map_err(err)?;
            self.cambios.push(tarea);
        }
        Ok(())
    }

    pub(super) fn operacion_legada(&self, tarea: &str, ambito: &AmbitoRetencion) -> R<Option<(bool, bool)>> {
        self.t.query_row(&format!("SELECT ({DUENO_RETENCION}), r.liberada=0
            FROM retenciones_legadas r JOIN tareas t ON t.tarea=r.tarea
            WHERE r.tarea=?5 AND {OPERACION_LEGADA_VIVA}"),
            params![ambito.hilo, ambito.conv, ambito.chat, ambito.conv_unica, tarea],
            |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(err)
    }

    pub(super) fn tiene_retencion_legada(&self, tarea: &str) -> R<bool> {
        self.t.query_row(&format!("SELECT EXISTS(SELECT 1 FROM retenciones_legadas r JOIN tareas t ON t.tarea=r.tarea
            WHERE r.tarea=? AND r.liberada=0 AND {OPERACION_LEGADA_VIVA})"), [tarea], |r| r.get(0)).map_err(err)
    }

    pub(super) fn es_operacion_legada(&self, tarea: &str) -> R<bool> {
        self.t.query_row("SELECT EXISTS(SELECT 1 FROM retenciones_legadas WHERE tarea=?)",
            [tarea], |r| r.get(0)).map_err(err)
    }

    pub(super) fn orden_legada_bloqueada(&self, orden: &Orden, ambito: &AmbitoRetencion) -> R<bool> {
        Ok(matches!(orden.tipo.as_str(), "enviar" | "aplicar_modelo")
            && self.operacion_legada(&orden.tarea, ambito)?
                .is_some_and(|(propia, retenida)| retenida || !propia))
    }

    pub(super) fn fijar_pausa(&self, hilo: &str, pausa: bool) -> R<bool> {
        let sql = if pausa {
            "INSERT OR IGNORE INTO pausas VALUES(?)"
        } else {
            "DELETE FROM pausas WHERE hilo=?"
        };
        self.t.execute(sql, [hilo]).map(|n| n != 0).map_err(err)
    }

    pub(super) fn ultimo_modelo_aplicado(&self, hilo: &str, conv: &str) -> R<Option<Tarea>> {
        self.t.query_row("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE hilo=? AND conv_id=? AND clase='modelo' AND estado='terminada' AND carga IS NOT NULL ORDER BY seq DESC LIMIT 1",
            params![hilo, conv],fila).optional().map_err(err)
    }

    pub(super) fn recibo_modelo_mcp(&self, t: &Tarea) -> R<Option<Value>> {
        if t.clase != "modelo" {
            return Ok(None);
        }
        Ok(recibo_modelo_mcp(&self.carga(t)?))
    }

    pub(super) fn modelo_mcp_para_envio(&self, hilo: &str, conv: &str, chat: &str, item_id: &str, turno_id: &str) -> R<Option<Value>> {
        let modelo = self.t.query_row("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE hilo=? AND conv_id=? AND clase='modelo' AND estado='terminada' ORDER BY seq DESC LIMIT 1",
            params![hilo, conv], fila).optional().map_err(err)?;
        let Some(modelo) = modelo else { return Ok(None); };
        let Some(recibo) = self.recibo_modelo_mcp(&modelo)?.filter(|r| r["chatId"] == chat) else { return Ok(None); };
        let Some(item) = self.tarea(item_id)?.filter(|t| t.clase == "mensaje" && t.estado == "en_curso" && t.conv_id == conv) else {
            return Ok(None);
        };
        if self.carga(&item)?["chatId"] != chat {
            return Ok(None);
        }
        let Some(turno) = self.tarea(turno_id)?.filter(|t| t.clase == "turno" && t.hilo_id == hilo && t.conv_id == conv) else {
            return Ok(None);
        };
        let carga = self.carga(&turno)?;
        if carga["reintentos"].as_u64().unwrap_or(0) > 0 || carga["continuacionDe"].is_string() {
            return Ok(None);
        }

        let epoca = numero(self.t, "epoca")?;
        let anterior = self.t.query_row("SELECT EXISTS(SELECT 1 FROM vistos i JOIN vistos m
            ON i.epoca=m.epoca AND i.seq < m.seq WHERE i.id=? AND m.id=? AND m.epoca=?)",
            params![clave_vistos(item_id), clave_vistos(&modelo.tarea), epoca as i64],
            |r| r.get::<_, bool>(0)).map_err(err)?;
        Ok(anterior.then(|| recibo["spec"].clone()))
    }

    pub(super) fn modelo_de_chat(&self, tarea: &Tarea, ambito: &AmbitoRetencion) -> R<bool> {
        if let Some((propia, _)) = self.operacion_legada(&tarea.tarea, ambito)? {
            return Ok(propia);
        }
        Ok(tarea.hilo_id == ambito.hilo && tarea.conv_id == ambito.conv
            && self.carga(tarea)?["chatId"].as_str().is_none_or(|id| ambito.chat.as_deref() == Some(id)))
    }

    pub(super) fn modelo_vivo(&self, ambito: &AmbitoRetencion) -> R<Option<Tarea>> {
        let modelos = listar(self.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE conv_id=? AND clase='modelo' AND finalizada=0 ORDER BY seq DESC", &ambito.conv)?;
        for modelo in modelos {
            if self.modelo_de_chat(&modelo, ambito)? {
                return Ok(Some(modelo));
            }
        }
        Ok(None)
    }

    pub(super) fn viva_en_conversacion(&self, hilo: &str, clase: &str, conv: &str,
        chat: Option<&str>, gen: Option<u64>) -> R<Option<Tarea>>
    {
        let mut q = self.t.prepare(
            "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
             WHERE hilo=? AND clase=? AND conv_id=? AND finalizada=0 ORDER BY seq DESC",
        ).map_err(err)?;
        for t in q.query_map(params![hilo, clase, conv], fila).map_err(err)? {
            let t = t.map_err(err)?;
            let carga = self.carga(&t)?;
            let guardado = carga["alojamiento"]["chatId"].as_str().or(carga["chatId"].as_str());
            if guardado.is_some_and(|id| Some(id) != chat) {
                continue;
            }
            if gen.zip(carga["gen"].as_u64()).is_some_and(|(actual, anterior)| actual != anterior) {
                continue;
            }
            return Ok(Some(t));
        }
        Ok(None)
    }

    fn aad(&self, id: &str, tarea: &str, hilo: &str, clase: &str) -> String {
        format!("{}|{}", self.dominio, json!([id, tarea, hilo, clase]))
    }

    pub(super) fn carga(&self, t: &Tarea) -> R<Value> {
        let (epoca, hilo, cifrada): (u64, String, Option<Vec<u8>>) = self
            .t
            .query_row(
                "SELECT epoca,hilo,carga FROM tareas WHERE tarea=?",
                [&t.tarea],
                |r| Ok((entero(r, 0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(err)?;
        self.abrir_carga(
            &self.aad(&t.tarea, &t.tarea, &hilo, &t.clase),
            epoca,
            cifrada,
        )
    }

    fn abrir_carga(&self, aad: &str, epoca: u64, cifrada: Option<Vec<u8>>) -> R<Value> {
        let Some(cifrada) = cifrada else {
            return Ok(Value::Null);
        };
        let claves = self.claves.ok_or("DAEMON_HERMETIC_LOCK")?;
        if epoca != claves.epoca {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&claves.descifrar(aad, &cifrada)?).map_err(err)
    }

    fn sellar(&self, aad: &str, carga: &Value) -> R<Option<Vec<u8>>> {
        if carga.is_null() {
            return Ok(None);
        }
        let b = Zeroizing::new(serde_json::to_vec(carga).map_err(err)?);
        self.claves
            .ok_or("DAEMON_HERMETIC_LOCK")?
            .cifrar(aad, &b)
            .map(Some)
    }

    fn admitir(&self, t: &Tarea, bytes: u64) -> R<u64> {
        let reserva = if matches!(t.clase.as_str(), "consulta" | "flujo") {
            MIB + 8192
        } else {
            8192
        };
        let hilo: u64 = self
            .t
            .query_row(
                "SELECT count(*) FROM tareas WHERE hilo=? AND finalizada=0 AND reserva>0",
                [&t.hilo_id],
                |r| entero(r, 0),
            )
            .map_err(err)?;
        let (total,usados):(u64,u64) = self.t.query_row(
            "SELECT count(*),coalesce(sum(reserva+coalesce(length(carga),0)),0) FROM tareas WHERE finalizada=0 AND reserva>0",
            [],|r|Ok((entero(r,0)?,entero(r,1)?))).map_err(err)?;
        if hilo >= self.limites.por_hilo
            || total >= self.limites.totales
            || self
                .bytes_db
                .saturating_add(usados)
                .saturating_add(reserva + bytes)
                > self.limites.bytes
            || self
                .limites
                .disco
                .is_some_and(|b| b < 512 * MIB + reserva + bytes)
        {
            return Err("DIARIO_LLENO".into());
        }
        Ok(reserva)
    }

    pub(super) fn cambiar(
        &mut self,
        id: &str,
        t: Tarea,
        esperada: u64,
        carga: &Value,
        admitir: bool,
    ) -> R<Tarea> {
        self.cambiar_en_hilo(id, t, esperada, carga, admitir, None)
    }

    fn cambiar_en_hilo(
        &mut self,
        id: &str,
        mut t: Tarea,
        esperada: u64,
        carga: &Value,
        admitir: bool,
        reubicar_desde: Option<&str>,
    ) -> R<Tarea> {
        if !matches!(
            t.motivo.as_str(),
            "ok" | "cuota"
                | "cancelada"
                | "forzada"
                | "reinicio"
                | "vencida"
                | "incierto"
                | "no_incorporada"
                | "error_motor"
                | "rechazada"
                | "hermetico"
                | "diario_ilegible"
                | "traspasada"
                | "recuperacion_resuelta"
        ) {
            return Err("Motivo inválido".into());
        }
        let epoca = numero(self.t, "epoca")?;
        let digest = self.claves.map(|k| {
            if esperada == 0 && t.clase == "mensaje" && carga["c12"]["admision"] == 1
                && carga["c12"]["contenido"].is_string() && carga["chatId"].is_string() {
                let canon = json!(["admision/v1", t.tarea, carga["chatId"], carga["c12"]["contenido"]]);
                return hmac_sha256_bytes(&k.idem[..], canon.to_string().as_bytes());
            }
            let bytes = Zeroizing::new(
                json!([
                    t.tarea,
                    t.hilo_id,
                    t.clase,
                    esperada,
                    t.estado,
                    t.motivo,
                    t.cancelando,
                    carga
                ])
                .to_string(),
            );
            hmac_sha256_bytes(&k.idem[..], bytes.as_bytes())
        });
        let vieja = self.tarea(&t.tarea)?;
        let id_visto = clave_vistos(id);
        if let Some((seq, previa)) = self
            .t
            .query_row(
                "SELECT seq,hmac FROM vistos WHERE id=? AND epoca=?",
                params![id_visto, epoca as i64],
                |r| Ok((entero(r, 0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .map_err(err)?
        {
            if !digest.is_some_and(|d| crate::motor::flujos_v2::ct_eq(&previa, &d))
                || vieja.as_ref().is_some_and(|v| {
                    !v.conv_id.is_empty() && !t.conv_id.is_empty() && v.conv_id != t.conv_id
                })
            {
                return Err("CONFLICTO_ID".into());
            }
            t.seq = seq;
            t.rev = esperada + 1;
            return Ok(t);
        }
        if vieja.as_ref().map_or(0, |v| v.rev) != esperada {
            return Err("CONFLICTO_REV".into());
        }
        if let Some(v) = &vieja {
            if (v.hilo_id != t.hilo_id && Some(v.hilo_id.as_str()) != reubicar_desde)
                || v.clase != t.clase
                || (!v.conv_id.is_empty() && v.conv_id != t.conv_id)
                || !transicion(v, &t)
            {
                return Err("TRANSICION_INVALIDA".into());
            }
        } else if t.estado != "pendiente" {
            return Err("TRANSICION_INVALIDA".into());
        }
        let cifrada = self.sellar(&self.aad(&t.tarea, &t.tarea, &t.hilo_id, &t.clase), carga)?;
        let reserva = if admitir {
            self.admitir(&t, cifrada.as_ref().map_or(0, |b| b.len() as u64))?
        } else if vieja.is_some() && !t.finalizada() {
            self.t
                .query_row(
                    "SELECT reserva FROM tareas WHERE tarea=?",
                    [&t.tarea],
                    |r| entero(r, 0),
                )
                .map_err(err)?
        } else {
            0
        };
        t.seq = siguiente(self.t)?;
        t.rev = esperada + 1;
        t.ts = ahora_ms();
        self.t.execute("INSERT INTO tareas VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(tarea) DO UPDATE SET
            seq=excluded.seq,rev=excluded.rev,hilo=excluded.hilo,estado=excluded.estado,motivo=excluded.motivo,ts=excluded.ts,cancelando=excluded.cancelando,
            finalizada=excluded.finalizada,reserva=excluded.reserva,epoca=excluded.epoca,carga=excluded.carga,conv_id=excluded.conv_id",
            params![t.tarea,t.seq as i64,t.rev as i64,t.hilo_id,t.clase,t.estado,t.motivo,t.ts as i64,t.cancelando,t.finalizada(),reserva as i64,epoca as i64,cifrada,t.conv_id]).map_err(err)?;
        self.t
            .execute(
                "INSERT INTO registros VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    t.seq as i64,
                    id,
                    t.tarea,
                    t.rev as i64,
                    t.hilo_id,
                    t.clase,
                    "tarea_estado",
                    t.estado,
                    t.motivo,
                    t.ts as i64,
                    t.cancelando,
                    t.conv_id
                ],
            )
            .map_err(err)?;
        if let Some(d) = digest {
            self.t
                .execute(
                    "INSERT OR REPLACE INTO vistos VALUES(?,?,?,?,?)",
                    params![id_visto, t.seq as i64, t.ts as i64, epoca as i64, &d[..]],
                )
                .map_err(err)?;
        }
        self.cambios.push(t.clone());
        Ok(t)
    }

    pub(super) fn paso(
        &mut self,
        t: &Tarea,
        estado: &str,
        motivo: &str,
        carga: &Value,
    ) -> R<Tarea> {
        let siguiente = t.pasar(estado, motivo);
        if siguiente.finalizada() && self.claves.is_some() {
            if let Some(recibo) = self.recibo_modelo_mcp(t)? {
                return self.cambiar(&uuid()?, siguiente, t.rev, &recibo, false);
            }
        }
        self.cambiar(&uuid()?, siguiente, t.rev, carga, false)
    }

    pub(super) fn retomar_reserva_sin_despacho(&mut self, t: &Tarea, hilo: &str, carga: &Value) -> R<Tarea> {
        let anterior = self.carga(t)?;
        if !t.recuperacion_pendiente() || anterior["sinDespachoVerificado"] != true
            || !anterior["continuacionDe"].is_string()
        {
            return Err("La reserva no acredita una continuación sin despacho".into());
        }
        let mut actual = t.pasar("reintentable", "reinicio");
        actual.hilo_id = hilo.into();

        self.cambiar_en_hilo(&uuid()?, actual, t.rev, carga, false, Some(&t.hilo_id))
    }

    pub(super) fn decision_de_reserva_retomada(&self, turno: &str) -> R<Value> {
        let fila: Option<(u64, Vec<u8>)> = self.t.query_row(
            "SELECT epoca,carga FROM recuperaciones_retomadas WHERE tarea=?", [turno],
            |r| Ok((entero(r, 0)?, r.get(1)?)),
        ).optional().map_err(err)?;
        match fila {
            Some((epoca, carga)) => self.abrir_carga(&self.aad(turno, turno, "", "reserva_retomada"), epoca, Some(carga)),
            None => Ok(Value::Null),
        }
    }

    pub(super) fn guardar_decision_de_reserva_retomada(&self, turno: &str, recibo: &Value) -> R<()> {
        let carga = self.sellar(&self.aad(turno, turno, "", "reserva_retomada"), recibo)?;
        self.t.execute(
            "INSERT INTO recuperaciones_retomadas(tarea,epoca,carga) VALUES(?,?,?)
             ON CONFLICT(tarea) DO UPDATE SET epoca=excluded.epoca, carga=excluded.carga",
            params![turno, numero(self.t, "epoca")? as i64, carga],
        ).map_err(err)?;
        Ok(())
    }

    pub(super) fn reservar_modelo(&mut self, t: &Tarea, ambito: &AmbitoRetencion) -> R<Tarea> {
        let mut carga = self.carga(t)?;
        carga["chatId"] = json!(ambito.chat);
        if t.hilo_id == ambito.hilo {
            return self.paso(t, "en_curso", "ok", &carga);
        }
        if t.clase != "modelo" || t.estado != "pendiente"
            || self.operacion_legada(&t.tarea, ambito)? != Some((true, false))
        {
            return Err("El cambio de modelo no acredita un vínculo vigente".into());
        }
        let mut actual = t.pasar("en_curso", "ok");
        actual.hilo_id.clone_from(&ambito.hilo);
        self.cambiar_en_hilo(&uuid()?, actual, t.rev, &carga, false, Some(&t.hilo_id))
    }

    pub(super) fn reemplazar_carga(&self, t: &Tarea, carga: &Value) -> R<()> {
        let cifrada = self.sellar(&self.aad(&t.tarea, &t.tarea, &t.hilo_id, &t.clase), carga)?;
        self.t.execute("UPDATE tareas SET carga=? WHERE tarea=? AND rev=?",
            params![cifrada, t.tarea, t.rev as i64]).map_err(err)?;
        Ok(())
    }

    pub(super) fn ultimo_relevo(&self, ambito: &AmbitoRetencion) -> R<Option<Value>> {
        if !super::CONTINUIDAD { return Ok(None); }
        self.t.query_row("SELECT id,item FROM ultimo_relevo WHERE ambito=?", [ambito.clave()],
            |r| Ok(json!({"id":r.get::<_,String>(0)?,"itemId":r.get::<_,String>(1)?}))).optional().map_err(err)
    }

    pub(super) fn confirmar_relevo(&self, t: &Tarea, chat: &str, id: &str) -> R<()> {
        let clave = clave_retencion(&t.hilo_id, &t.conv_id, Some(chat));
        self.t.execute("INSERT INTO ultimo_relevo(ambito,id,item) VALUES(?,?,?)
            ON CONFLICT(ambito) DO UPDATE SET id=excluded.id,item=excluded.item",
            params![clave,id,t.tarea]).map(|_| ()).map_err(err)
    }

    pub(super) fn preparar_traspaso_de_cola(&self, t: &Tarea, mut carga: Value, contexto: &Value, id: Option<&str>) -> R<()> {
        if carga["traspasoRelevo"] == *contexto && carga["origenRelevo"].as_str() == id {
            return Ok(());
        }
        let bytes_antes = carga["traspasoRelevo"].as_str().map_or(0, str::len);
        let bytes_nuevos = contexto.as_str().map_or(0, str::len);
        if bytes_nuevos > bytes_antes {
            self.admitir(t, (bytes_nuevos - bytes_antes) as u64)?;
        }
        carga["traspasoRelevo"] = contexto.clone();
        if let Some(id) = id { carga["origenRelevo"] = json!(id); }
        self.reemplazar_carga(t, &carga)
    }

    pub(super) fn reservar_contexto_flujo(&self, relevo: &str, turno: &str) -> R<bool> {
        let creado = self.t.execute("INSERT INTO contexto_flujo(relevo,turno) VALUES(?,?)
            ON CONFLICT(relevo) DO NOTHING", params![relevo, turno]).map_err(err)?;
        if creado == 1 { return Ok(true); }
        let confirmado: bool = self.t.query_row("SELECT confirmado FROM contexto_flujo WHERE relevo=?",
            [relevo], |r| r.get(0)).map_err(err)?;
        if confirmado { Ok(false) } else { Err("El turno de relevo espera confirmación. Revisa el recibo antes de continuar".into()) }
    }

    pub(super) fn turno_contexto_pendiente(&self, relevo: &str) -> R<Option<String>> {
        self.t.query_row("SELECT turno FROM contexto_flujo WHERE relevo=? AND confirmado=0",
            [relevo], |r| r.get(0)).optional().map_err(err)
    }

    pub(super) fn liberar_contexto_no_despachado(&self, turno: &str) -> R<()> {
        self.t.execute("DELETE FROM contexto_flujo WHERE turno=? AND confirmado=0", [turno]).map_err(err)?;
        Ok(())
    }

    pub(super) fn confirmar_contexto_flujo(&self, turno: &str) -> R<()> {
        self.t.execute("UPDATE contexto_flujo SET confirmado=1 WHERE turno=? AND confirmado=0", [turno]).map_err(err)?;
        Ok(())
    }

    pub(super) fn guardar_orden(
        &mut self,
        valor: &Value,
        tarea: &Tarea,
        instancia: &str,
    ) -> R<Orden> {
        let id = uuid()?;
        let mut valor = valor.clone();
        valor["ordenId"] = json!(id);
        let tipo = valor["tipo"].as_str().ok_or("Orden inválida")?.to_owned();
        let emitida = ahora_ms();
        let epoca = numero(self.t, "epoca")?;
        let b = self.sellar(&self.aad(&id, &tarea.tarea, &tarea.hilo_id, &tipo), &valor)?;
        self.t
            .execute(
                "INSERT INTO ordenes VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    id,
                    tarea.tarea,
                    tarea.hilo_id,
                    tipo,
                    instancia,
                    emitida as i64,
                    "intencion",
                    epoca as i64,
                    b
                ],
            )
            .map_err(err)?;
        Ok(Orden {
            id,
            tarea: tarea.tarea.clone(),
            hilo: tarea.hilo_id.clone(),
            tipo,
            instancia: instancia.into(),
            emitida,
            fase: "intencion".into(),
            valor,
        })
    }

    pub(super) fn tiene_orden_permiso(&self, id: &str) -> R<bool> {
        self.t
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ordenes WHERE tarea=? AND tipo='responder_permiso'
            AND fase IN('intencion','entregada','ejecutada'))",
                [id],
                |r| r.get(0),
            )
            .map_err(err)
    }

    pub(super) fn confirmada(&self, id: &str) -> R<bool> {
        self.t
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM confirmadas WHERE id=?)",
                [id],
                |r| r.get(0),
            )
            .map_err(err)
    }

    pub(super) fn orden(&self, id: &str) -> R<Option<Orden>> {
        let base = self.t.query_row("SELECT id,tarea,hilo,tipo,instancia,emitida,fase,epoca,carga FROM ordenes WHERE id=?",[id],|r|
            Ok((Orden{id:r.get(0)?,tarea:r.get(1)?,hilo:r.get(2)?,tipo:r.get(3)?,instancia:r.get(4)?,
                emitida:entero(r,5)?,fase:r.get(6)?,valor:Value::Null},entero(r,7)?,r.get(8)?))).optional().map_err(err)?;
        let Some((mut o, epoca, b)) = base else {
            return Ok(None);
        };
        o.valor = self.abrir_carga(&self.aad(&o.id, &o.tarea, &o.hilo, &o.tipo), epoca, b)?;
        Ok(Some(o))
    }

    pub(super) fn retirar_intenciones(&self, id: &str) -> R<()> {
        self.t.execute("UPDATE ordenes SET fase='fallida' WHERE tarea=? AND fase IN('intencion','entregada')",[id]).map_err(err)?;
        Ok(())
    }

    pub(super) fn ultimo_acuse_envio(&self, turno: &str) -> R<Option<Value>> {
        self.t.query_row(
            "SELECT id, fase FROM ordenes WHERE tarea=? AND tipo='enviar' ORDER BY emitida DESC, rowid DESC LIMIT 1",
            [turno],
            |r| Ok(json!({"ordenId":r.get::<_, String>(0)?,"fase":r.get::<_, String>(1)?})),
        ).optional().map_err(err)
    }

    pub(super) fn turnos_pendientes_de_recuperacion(&self, conv: &str) -> R<Vec<Tarea>> {
        listar(self.t, "SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE conv_id=? AND clase='turno' AND estado='fallida' AND motivo='reinicio' ORDER BY seq", conv)
    }

    pub(super) fn ordenes_incompletas(&self) -> R<Vec<Orden>> {
        self.leer_ordenes("SELECT id FROM ordenes WHERE fase IN ('intencion','entregada') ORDER BY emitida")
    }

    pub(super) fn ordenes_para_conciliar(&self) -> R<Vec<Orden>> {
        self.leer_ordenes("SELECT id FROM ordenes WHERE fase IN ('intencion','entregada')
            OR (tipo='enviar' AND EXISTS(SELECT 1 FROM contexto_flujo
                WHERE turno=ordenes.tarea AND confirmado=0)) ORDER BY emitida")
    }

    fn leer_ordenes(&self, sql: &str) -> R<Vec<Orden>> {
        let mut q = self.t.prepare(sql).map_err(err)?;
        let ids = q
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        ids.iter()
            .map(|id| {
                self.orden(id)?
                    .ok_or_else(|| "Orden inexistente".to_owned())
            })
            .collect()
    }

    pub(super) fn fase(&self, id: &str, fase: &str) -> R<()> {
        self.t
            .execute("UPDATE ordenes SET fase=? WHERE id=?", params![fase, id])
            .map(|_| ())
            .map_err(err)
    }

    pub(super) fn flujos_por_incorporar(&self) -> R<Vec<(Tarea, Value)>> {
        let mut q=self.t.prepare("SELECT seq,tarea,rev,hilo,clase,estado,motivo,ts,cancelando,conv_id FROM tareas
            WHERE clase='flujo' AND estado='terminada' AND carga IS NOT NULL AND tarea NOT IN(SELECT tarea FROM incorporadas)
            ORDER BY seq LIMIT 32").map_err(err)?;
        let tareas = q.query_map([], fila).map_err(err)?;
        tareas
            .map(|x| {
                let t = x.map_err(err)?;
                let b = self.carga(&t)?;
                Ok((t, b))
            })
            .collect()
    }

    pub(super) fn incorporar(&mut self, id: &str, rev: u64) -> R<()> {
        let t = self
            .tarea(id)?
            .filter(|t| t.clase == "flujo" && t.estado == "terminada")
            .ok_or("Flujo desconocido")?;
        if t.rev != rev {
            return Err("CONFLICTO_REV".into());
        }
        self.t
            .execute(
                "INSERT OR IGNORE INTO incorporadas VALUES(?,?)",
                params![id, ahora_ms() as i64],
            )
            .map_err(err)?;
        Ok(())
    }

    pub(super) fn ultimo_traspaso(&self) -> R<Option<(u64, String)>> {
        self.t
            .query_row(
                "SELECT numero,direccion FROM traspasos ORDER BY numero DESC LIMIT 1",
                [],
                |r| Ok((entero(r, 0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)
    }

    pub(super) fn traspaso(&self, numero: u64, direccion: &str, ids: &[String]) -> R<()> {
        self.t
            .execute(
                "INSERT INTO traspasos VALUES(?,?,?,?)",
                params![
                    numero as i64,
                    direccion,
                    ahora_ms() as i64,
                    json!(ids).to_string()
                ],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub(super) fn fijar_receptor(&self, instancia: &str) -> R<()> {
        fijar(self.t, "receptor", instancia)
    }
    pub(super) fn receptor(&self) -> R<String> {
        meta(self.t, "receptor").or_else(|_| self.instancia())
    }

    pub(super) fn recibir(&self, id: &str) -> R<bool> {
        let existe = self.fase_receptor(id)?;
        if existe.is_none() {
            self.t
                .execute(
                    "INSERT INTO salida VALUES(?,?,?,NULL,'recibida')",
                    params![id, ahora_ms() as i64, numero(self.t, "epoca")? as i64],
                )
                .map_err(err)?;
        }
        Ok(existe.is_none())
    }

    pub(super) fn fase_receptor(&self, id: &str) -> R<Option<String>> {
        self.t
            .query_row(
                "SELECT fase FROM salida WHERE id=? AND fase!='pendiente'",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }

    pub(super) fn confirmar_receptor(&self, id: &str, ok: bool) -> R<()> {
        self.t
            .execute(
                "UPDATE salida SET fase=? WHERE id=?",
                params![if ok { "ejecutada" } else { "error" }, id],
            )
            .map_err(err)?;
        Ok(())
    }

    pub(super) fn estado_receptor(&self, id: &str, esperada: &str, emitida: u64) -> R<Value> {
        let instancia = self.instancia()?;
        let desde = numero(self.t, "desde")?.max(ahora_ms().saturating_sub(SIETE_DIAS));
        let fase = if instancia != esperada || emitida < desde {
            "sin_historial".into()
        } else {
            self.fase_receptor(id)?
                .map(|e| if e == "error" { "recibida".into() } else { e })
                .unwrap_or("desconocida".into())
        };
        Ok(
            json!({"accion":"orden_estado_respuesta","ordenId":id,"estado":fase,"instancia":instancia,"desde":desde}),
        )
    }

    pub(super) fn encolar_salida(&self, id: &str, carga: &Value) -> R<()> {
        let id = format!("evento:{id}");
        let epoca = numero(self.t, "epoca")?;
        let b = self.sellar(&self.aad(&id, &id, "", "salida"), carga)?;
        let usados = self
            .t
            .query_row(
                "SELECT coalesce(sum(length(carga)+128),0) FROM salida",
                [],
                |r| entero(r, 0),
            )
            .map_err(err)?;
        if usados.saturating_add(b.as_ref().map_or(0, |b| b.len() as u64) + 128)
            > self.limites.bytes
        {
            return Err("DIARIO_LLENO".into());
        }
        self.t
            .execute(
                "INSERT OR IGNORE INTO salida VALUES(?,?,?,?,'pendiente')",
                params![id, ahora_ms() as i64, epoca as i64, b],
            )
            .map_err(err)?;
        Ok(())
    }

    pub(super) fn leer_salida(&self) -> R<Vec<(String, Value)>> {
        let limite = ahora_ms().saturating_sub(24 * 60 * 60 * 1000);
        let mut s=self.t.prepare("SELECT id,epoca,carga FROM salida WHERE fase='pendiente' AND ts>=? ORDER BY rowid LIMIT 32").map_err(err)?;
        let filas = s
            .query_map([limite as i64], |r| {
                Ok((r.get::<_, String>(0)?, entero(r, 1)?, r.get(2)?))
            })
            .map_err(err)?;
        filas
            .map(|r| {
                let (id, epoca, b) = r.map_err(err)?;
                let v = self.abrir_carga(&self.aad(&id, &id, "", "salida"), epoca, b)?;
                Ok((id, v))
            })
            .collect()
    }

    pub(super) fn retirar_salida(&self, id: &str) -> R<()> {
        self.t
            .execute("DELETE FROM salida WHERE id=? AND fase='pendiente'", [id])
            .map_err(err)?;
        Ok(())
    }

    pub(super) fn instancia(&self) -> R<String> {
        meta(self.t, "instancia")
    }
}

#[derive(Clone)]
pub(super) struct Orden {
    pub(super) id: String,
    pub(super) tarea: String,
    pub(super) hilo: String,
    pub(super) tipo: String,
    pub(super) instancia: String,
    pub(super) emitida: u64,
    pub(super) fase: String,
    pub(super) valor: Value,
}

fn transicion(v: &Tarea, n: &Tarea) -> bool {
    if v.recuperacion_pendiente() || (v.clase == "mensaje" && v.estado == "fallida" && v.motivo == "incierto") {
        if n.estado == "fallida" && n.motivo == "recuperacion_resuelta"
            || v.motivo == "incierto" && n.estado == "terminada" && n.motivo == "ok"
        {
            return true;
        }
    }
    if v.clase == "turno" && v.estado == "en_curso" && n.estado == "en_curso"
        && !v.cancelando && !n.cancelando && v.conv_id.is_empty() && !n.conv_id.is_empty()
    {
        return n.motivo == "ok";
    }
    if v.clase == "mensaje" && v.estado == "terminada" && n.estado == "terminada" {
        return v.motivo == "ok" && n.motivo == "ok" && v.conv_id.is_empty() && !n.conv_id.is_empty();
    }
    if v.clase == "mensaje" && v.estado == "pendiente" && n.estado == "pendiente" {
        return v.conv_id.is_empty() && !n.conv_id.is_empty();
    }
    if v.clase == "mensaje" && v.estado == "en_curso" && v.motivo == "ok"
        && n.estado == "en_curso" && n.motivo == "incierto" {
        return true;
    }
    if v.clase == "mensaje" && n.estado == "en_curso" && n.motivo == "ok" {
        return matches!(v.estado.as_str(), "pendiente" | "en_curso")
            || v.estado == "fallida" && v.motivo == "incierto";
    }
    if v.clase == "flujo"
        && v.estado == "terminada"
        && n.estado == "terminada"
        && n.motivo == "no_incorporada"
    {
        return v.motivo != "no_incorporada";
    }
    if n.cancelando && !v.cancelando {
        return v.estado == "en_curso" && n.estado == "en_curso";
    }
    if v.cancelando {
        return matches!(n.estado.as_str(), "cancelada" | "expirada");
    }
    match (v.estado.as_str(), n.estado.as_str()) {
        ("pendiente", "en_curso" | "cancelada" | "expirada" | "traspasada")
        | ("en_curso", "terminada" | "fallida" | "cancelada" | "expirada" | "pendiente")
        | ("reintentable", "en_curso" | "cancelada" | "expirada" | "fallida") => true,
        ("fallida", "reintentable") => v.clase == "turno" && matches!(v.motivo.as_str(), "cuota" | "reinicio"),
        _ => false,
    }
}
