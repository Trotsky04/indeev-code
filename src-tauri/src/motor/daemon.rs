//! Daemon local `indeev-coded`: propietario de procesos, sesiones y tareas en curso.

#![forbid(unsafe_code)]

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

use super::emisor::EmisorEventos;
use super::ffi_daemon as ffi;
use super::sistema;

mod permisos;
mod arranque;
mod orquestacion;
const CONTINUIDAD: bool = cfg!(feature = "continuidad-chat");
mod diario;
mod tareas;
mod contenido_envio;

pub(crate) use contenido_envio::enviar as enviar_contenido;

#[allow(dead_code)]
mod cuota;
mod salida;
mod acp_alojado;
mod claude_alojado;
mod codex_alojado;
mod modelo_mcp;
mod pty_alojado;
mod dag_alojado;
pub(crate) use dag_alojado::{
    catalogo_roles_flujo, es_envio_intento_temporal, validar_selector_intento_temporal,
};
pub(crate) mod fabrica_recursos;
pub(crate) mod traspaso_flujo;
mod salas_alojadas;
mod proxy_salas;
pub(crate) use salida::SalidaApp;

#[cfg(target_os = "macos")]
pub use super::ffi_daemon::mac_sleep;

const CAPACIDAD_ANILLO_EVENTOS: usize = 500;
const IDLE_ZEROIZE_SEGS: u64 = 120;

pub const MAX_TRAMA_DAEMON: u64 = 4 * 1024 * 1024;

pub const MAX_CONEXIONES_DAEMON: usize = 64;

pub const PLAZO_PETICION: Duration = Duration::from_secs(10);
const PLAZO_PUBLICAR_SALA_CON_TUNEL: Duration = Duration::from_secs(90);

fn plazo_motor_gemini(req: &Value) -> Option<Duration> {
    (req["accion"] == "motor_iniciar" && req["proveedor"] == "gemini")
        .then(|| PLAZO_PETICION + super::gemini::plazo_inicio_acp(req["arranque"]["reanudar"].is_string()))
}

fn publica_sala_con_tunel(req: &Value) -> bool {
    req["accion"] == "sala_host_publicar" && req["cfg"]["modo_tunel"] != "local"
}

pub(super) fn ahora_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn validar_chat_id(id: &str) -> Result<(), String> {
    if (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        Ok(())
    } else {
        Err("chatId inválido: usa de 1 a 128 caracteres de [A-Za-z0-9_-]".into())
    }
}

fn mutex<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn carpeta_run_privada(base: &Path) -> Result<PathBuf, String> {
    let run_dir = base.join("run");
    fs::create_dir_all(&run_dir).map_err(|e| format!("No se pudo crear run/: {e}"))?;
    #[cfg(unix)]
    fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("No se pudo fijar 0700 en run/: {e}"))?;
    Ok(run_dir)
}

pub fn ruta_socket_daemon() -> PathBuf {
    sistema::soporte().join("run").join("daemon.sock")
}

pub fn ruta_pid_daemon() -> PathBuf {
    sistema::soporte().join("run").join("daemon.pid")
}

pub fn ruta_gui_token() -> PathBuf {
    sistema::soporte().join("run").join("gui.token")
}

#[cfg(unix)]
fn verificar_peer_mismo_uid(stream: &UnixStream) -> Result<u32, String> {
    ffi::verificar_peer_mismo_uid_fd(stream.as_raw_fd())
}

pub fn leer_gui_token() -> Option<String> {
    leer_gui_token_en(&ruta_gui_token())
}

fn leer_gui_token_en(ruta: &Path) -> Option<String> {
    fs::read_to_string(ruta).ok().map(|t| t.trim().to_owned()).filter(|t| t.len() == 64)
}

fn token_nuevo_hex() -> String {
    let mut b = [0u8; 32];
    let _ = getrandom::fill(&mut b);
    let s = b.iter().map(|x| format!("{x:02x}")).collect();
    b.zeroize();
    s
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SesionSupervisadaDaemon {
    pub sesion_id: String,
    pub proveedor: String,
    pub cwd: String,
    pub titulo: String,
    pub estado: String,
    pub pid_hijo: Option<u32>,
    pub ultimo_seq: u64,
    pub actualizado_ms: u64,
}

struct CierrePendiente {
    sin_efectos: bool,
    senal_operativa: std::sync::atomic::AtomicU8,
    id: String,
    gen: u64,
    ev: Value,
    alojado: bool,
    turno: Option<String>,
    chat: Option<String>,
    conv: String,
    sesion: String,

    tarea: std::sync::OnceLock<Option<String>>,
    destino: (Option<String>, Option<String>),
}

struct ContenedorSesion {
    modelo_operativo: Option<(u64,tel::Ref)>,
    fin_rol: Option<Instant>,
    meta: SesionSupervisadaDaemon,
    gen: Option<u64>,
    alojada: bool,
    chat_id: Option<String>,
    conv_espacio: String,
    sesion_motor: String,
    turno: TurnoMotor,
    vistos: VecDeque<String>,
    secuencia_vista: Option<(String, u64)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum PasoTurno {
    Texto(usize, usize),
    Herramienta(usize),
    Intervencion(usize),
}

#[derive(Default, Serialize)]
struct TurnoMotor {
    #[serde(skip)]
    observacion: observacion::Turno,
    #[serde(rename = "compactandoDesde", skip_serializing_if = "Option::is_none")]
    compactando_desde: Option<u64>,
    #[serde(rename = "compactacionManual", skip_serializing_if = "Option::is_none")]
    compactacion_manual: Option<String>,
    texto: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    orden: Vec<PasoTurno>,
    #[serde(skip)]
    longitud_utf16: usize,
    #[serde(skip)]
    nuevo_bloque: bool,
    #[serde(skip)]
    avance_guardado: Option<Instant>,
    #[serde(skip)]
    cierre: Option<Arc<CierrePendiente>>,
    #[serde(skip)]
    confirmando: bool,
    #[serde(skip)]
    salida_pendiente: Option<(String, Value)>,
    herramientas: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pregunta: Option<PreguntaTurno>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    intervenciones: Vec<MensajeTurno>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreguntaTurno {
    #[serde(skip)]
    reserva_ms: u64,
    turno_id: String,
    conv_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_id: Option<String>,

    #[serde(skip_serializing_if = "std::ops::Not::not")]
    continuacion: bool,
    #[serde(flatten)]
    mensaje: MensajeTurno,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MensajeTurno {
    #[serde(flatten)]
    visible: PreguntaVisible,
    #[serde(skip_serializing_if = "Option::is_none")]
    texto_motor: Option<String>,
    #[serde(skip_serializing_if = "MensajeTurno::sin_imagenes")]
    imagenes: u32,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct PreguntaVisible {
    texto: String,
    ts: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VinculoMotor {
    chat_id: String,
    gen: u64,
    sesion_motor: Option<String>,
}

impl PreguntaTurno {
    fn nueva(turno_id: &str, conv_id: &str, texto_motor: &str, visible: &Value, imagenes: usize) -> Self {
        Self { reserva_ms: ahora_ms(), turno_id: turno_id.into(), conv_id: conv_id.into(), continuacion: false,
            item_id: visible["itemC12"].as_str().filter(|id| !id.is_empty()).map(str::to_owned),
            mensaje: MensajeTurno::nuevo(texto_motor, visible, imagenes) }
    }
}

impl MensajeTurno {
    fn nuevo(texto_motor: &str, visible: &Value, imagenes: usize) -> Self {
        let visible = PreguntaVisible::deserialize(visible).unwrap_or_else(|_| PreguntaVisible {
            texto: texto_motor.into(),
            ts: ahora_ms(),
        });
        let texto_motor = (visible.texto != texto_motor).then(|| texto_motor.to_owned());
        Self { visible, texto_motor, imagenes: u32::try_from(imagenes).unwrap_or(u32::MAX) }
    }

    fn sin_imagenes(imagenes: &u32) -> bool {
        *imagenes == 0
    }
}

impl TurnoMotor {
    fn agregar_texto(&mut self, delta: &str) {
        if delta.is_empty() { return; }
        if self.nuevo_bloque && !self.texto.is_empty() {
            let previos = self.texto.bytes().rev().take(2).take_while(|&b| b == b'\n').count();
            let siguientes = delta.bytes().take(2).take_while(|&b| b == b'\n').count();
            for _ in previos + siguientes..2 {
                self.texto.push('\n');
                self.longitud_utf16 += 1;
            }
        }
        let inicio = self.longitud_utf16;
        self.longitud_utf16 += delta.encode_utf16().count();
        match self.orden.last_mut() {
            Some(PasoTurno::Texto(_, fin)) if !self.nuevo_bloque => *fin = self.longitud_utf16,
            _ => self.orden.push(PasoTurno::Texto(inicio, self.longitud_utf16)),
        }
        self.nuevo_bloque = false;
        self.texto.push_str(delta);
    }

    fn registrar_intervencion(&mut self, mensaje: MensajeTurno) {
        self.orden.push(PasoTurno::Intervencion(self.intervenciones.len()));
        self.intervenciones.push(mensaje);
    }

    fn registrar_herramienta(&mut self, ev: &Value) {
        let Some(id) = ev["id"].as_str() else { return };
        let anterior = self.herramientas.iter_mut().find(|h| h["id"].as_str() == Some(id));
        match (ev["tipo"].as_str(), anterior) {
            (Some("herramienta"), Some(h)) => h["entrada"] = ev["entrada"].clone(),
            (Some("herramienta"), None) => {
                self.orden.push(PasoTurno::Herramienta(self.herramientas.len()));
                self.herramientas.push(ev.clone());
            }
            (Some("resultado_herramienta"), Some(h)) => h["resultado"] = ev.clone(),
            (Some("herramienta_progreso"), Some(h)) => {
                if let Some(delta) = ev["delta"].as_str() {
                    let campo = h.get_mut("progreso").and_then(|v| match v {
                        Value::String(texto) => Some(texto),
                        _ => None,
                    });
                    if let Some(texto) = campo {
                        texto.push_str(delta);
                    } else {
                        h["progreso"] = json!(delta);
                    }
                }
            }
            _ => {}
        }
    }
}

impl ContenedorSesion {
    fn nueva(id: &str, proveedor: &str, cwd: &str) -> Self {
        Self {
            modelo_operativo: None,
            fin_rol: None,
            meta: SesionSupervisadaDaemon {
                sesion_id: id.to_owned(),
                proveedor: proveedor.to_owned(),
                cwd: cwd.to_owned(),
                titulo: "Sesión".into(),
                estado: "trabajando".into(),
                pid_hijo: None,
                ultimo_seq: 0,
                actualizado_ms: ahora_ms(),
            },
            gen: None,
            alojada: false,
            chat_id: None,
            conv_espacio: String::new(),
            sesion_motor: String::new(),
            turno: TurnoMotor::default(),
            vistos: VecDeque::new(),
            secuencia_vista: None,
        }
    }

    fn evento_repetido(&mut self, gen: u64, id: &str) -> bool {
        if self.vistos.iter().any(|visto| visto == id) {
            return true;
        }
        if self.gen != Some(gen) {
            self.secuencia_vista = None;
        }

        let prefijo = id.trim_end_matches(|c: char| c.is_ascii_digit());
        let sufijo = &id[prefijo.len()..];
        if let Ok(n) = sufijo.parse::<u64>() {
            if n.to_string() == sufijo {
                match &mut self.secuencia_vista {
                    Some((serie, ultimo)) if serie == prefijo && n <= *ultimo => return true,
                    Some((serie, ultimo)) if serie == prefijo && ultimo.checked_add(1) == Some(n) => *ultimo = n,
                    None if n == 0 => self.secuencia_vista = Some((prefijo.to_owned(), n)),
                    _ => {}
                }
            }
        }
        if self.vistos.len() == CAPACIDAD_ANILLO_EVENTOS {
            self.vistos.pop_front();
        }
        self.vistos.push_back(id.to_owned());
        false
    }

    fn conv_id(&self) -> &str {
        if self.conv_espacio.is_empty() { &self.sesion_motor } else { &self.conv_espacio }
    }

    fn estado_alojada(&self) -> &'static str {
        if !self.meta.pid_hijo.is_some_and(|pid| ffi::proceso_existe(pid as i32)) {
            "inactivo"
        } else if self.turno.pregunta.is_some() || self.turno.compactando_desde.is_some() {
            "trabajando"
        } else {
            "activo"
        }
    }

    fn sesion_json(&self, estado: &str) -> Value {
        let mut sesion = json!(self.meta);
        sesion["estado"] = json!(estado);
        sesion["convId"] = json!(self.conv_id());
        sesion["sesionMotor"] = json!(self.sesion_motor);
        sesion["gen"] = json!(self.gen);
        if let Some(p) = self.turno.pregunta.as_ref().filter(|p|
            self.alojada && estado == "trabajando" && !p.continuacion && p.conv_id == self.conv_id()
        ) {
            sesion["reservaTurno"] = json!({"turnoId":p.turno_id,"desdeMs":p.reserva_ms});
        }
        if let Some(id) = &self.chat_id {
            sesion["chatId"] = json!(id);
        }
        sesion
    }

    fn instantanea(&self, estado: &str) -> Value {
        let mut foto = json!({ "seq": self.meta.ultimo_seq, "estado": estado, "convId": self.conv_id(), "sesionMotor": self.sesion_motor,
            "gen": self.gen, "turno": self.turno });
        if let Some(id) = &self.chat_id {
            foto["chatId"] = json!(id);
        }
        if self.turno.cierre.is_some() {
            foto["cierrePendiente"] = json!(true);
        }
        foto
    }
}

struct EstadoDaemon {
    iniciado_ms: u64,
    bloqueado: bool,
    apagando: bool,
    politica_bloqueo: String,
    bloqueado_desde: Option<Instant>,
    ultimo_activo_en: Instant,
    dek: Option<Box<Zeroizing<[u8; 32]>>>,
    sesiones: HashMap<String, ContenedorSesion>,
}

impl EstadoDaemon {
    fn nuevo(bloqueado: bool) -> Self {
        Self {
            iniciado_ms: ahora_ms(),
            bloqueado,
            apagando: false,
            politica_bloqueo: "continuidad_segura".into(),
            bloqueado_desde: bloqueado.then(Instant::now),
            ultimo_activo_en: Instant::now(),
            dek: None,
            sesiones: HashMap::new(),
        }
    }

    fn sesiones_trabajando(&self) -> usize {
        self.sesiones.values().filter(|s| s.meta.estado == "trabajando").count()
    }

    fn evaluar_zeroize_por_inactividad(&mut self, corrida_activa: bool) -> bool {
        if !self.bloqueado || self.dek.is_none() {
            return false;
        }
        if self.politica_bloqueo == "cierre_hermetico"
            || (!corrida_activa && self.sesiones_trabajando() == 0
                && self.ultimo_activo_en.elapsed() >= Duration::from_secs(IDLE_ZEROIZE_SEGS))
        {
            self.dek = None;
            return true;
        }
        false
    }
}

#[derive(Clone)]
pub enum FuenteBloqueo {
    Auth(Arc<super::auth::MotorAuth>),

    MetaEn(PathBuf),

    Fijo(bool),
}

pub fn bloqueo_inicial(fuente: &FuenteBloqueo) -> bool {
    match fuente {
        FuenteBloqueo::Auth(a) => a.esta_bloqueada(),
        FuenteBloqueo::Fijo(b) => *b,
        FuenteBloqueo::MetaEn(dir) => sistema::modo_protegido_para_guardar(dir).unwrap_or(true),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventoBus {
    pub canal: String,
    pub seq: u64,
    pub ts_ms: u64,
    pub tipo: String,
    pub payload: Value,
}

struct CanalBus {
    ultimo_seq: u64,
    anillo: VecDeque<EventoBus>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DrenadoBus {
    pub eventos: Vec<EventoBus>,

    pub truncado: HashMap<String, bool>,
    pub ultimos: HashMap<String, u64>,
}

pub struct BusEventos {
    canales: Mutex<HashMap<String, CanalBus>>,
    tx: tokio::sync::broadcast::Sender<EventoBus>,
    capacidad: usize,
}

pub fn canal_de_evento(payload: &Value) -> String {
    let s = |k: &str| payload.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    if let Some(h) = s("hilo") {
        return format!("hilo:{h}");
    }
    if let Some(p) = s("sesionId") {
        return format!("pty:{p}");
    }
    if let Some(sala) = s("sala_id") {
        return format!("sala:{sala}");
    }
    if let Some(f) = s("flujo_id").or_else(|| s("flujoId")).or_else(|| s("corrida_id")).or_else(|| s("corridaId")) {
        return format!("flujo:{f}");
    }
    "global".into()
}

impl BusEventos {
    pub fn nuevo(capacidad: usize) -> Arc<Self> {
        let (tx, _) = tokio::sync::broadcast::channel(1024);
        Arc::new(Self { canales: Mutex::new(HashMap::new()), tx, capacidad: capacidad.max(1) })
    }

    pub fn publicar(&self, canal: &str, tipo: &str, payload: Value) -> u64 {
        let mut g = mutex(&self.canales);
        let c = g.entry(canal.to_owned()).or_insert_with(|| CanalBus { ultimo_seq: 0, anillo: VecDeque::new() });
        c.ultimo_seq += 1;
        let ev = EventoBus { canal: canal.to_owned(), seq: c.ultimo_seq, ts_ms: ahora_ms(), tipo: tipo.to_owned(), payload };
        if c.anillo.len() >= self.capacidad {
            c.anillo.pop_front();
        }
        c.anillo.push_back(ev.clone());
        let seq = ev.seq;
        let _ = self.tx.send(ev);
        seq
    }

    fn eventos_canal(&self, canal: &str, desde: u64) -> (Vec<EventoBus>, bool) {
        let canales = mutex(&self.canales);
        let Some(c) = canales.get(canal) else { return (Vec::new(), false) };
        let truncado = c.anillo.front().is_some_and(|e| e.seq > desde.saturating_add(1));
        (c.anillo.iter().filter(|e| e.seq > desde).cloned().collect(), truncado)
    }

    pub fn drenar(&self, desde: &HashMap<String, u64>) -> DrenadoBus {
        self.leer_canales(desde, false)
    }

    fn leer_canales(&self, desde: &HashMap<String, u64>, solo_cursores: bool) -> DrenadoBus {
        let g = mutex(&self.canales);
        let mut out = DrenadoBus::default();
        let mut nombres: Vec<&String> = g.keys().collect();
        nombres.sort();
        for nombre in nombres {
            let c = &g[nombre];
            let d = desde.get(nombre).copied().unwrap_or(0);
            let primero = c.anillo.front().map(|e| e.seq).unwrap_or(c.ultimo_seq + 1);
            out.truncado.insert(nombre.clone(), primero > d.saturating_add(1) && c.ultimo_seq > d);
            out.ultimos.insert(nombre.clone(), c.ultimo_seq);
            if !solo_cursores {
                out.eventos.extend(c.anillo.iter().filter(|e| e.seq > d).cloned());
            }
        }
        out
    }

    pub fn suscribir(&self) -> tokio::sync::broadcast::Receiver<EventoBus> {
        self.tx.subscribe()
    }

    pub fn emisor(self: &Arc<Self>) -> EmisorEventos {
        let bus = self.clone();
        EmisorEventos::desde_fn(move |evento, payload| {
            let canal = canal_de_evento(&payload);
            bus.publicar(&canal, evento, payload);
        })
    }
}

#[derive(Debug, Clone)]
pub struct ConfigWatchdog {
    pub backoff_base_ms: u64,
    pub backoff_max_ms: u64,

    pub max_reintentos: u32,

    pub ventana_estable: Duration,
    pub sondeo: Duration,
}

impl Default for ConfigWatchdog {
    fn default() -> Self {
        Self {
            backoff_base_ms: 500,
            backoff_max_ms: 15_000,
            max_reintentos: 3,
            ventana_estable: Duration::from_secs(60),
            sondeo: Duration::from_millis(100),
        }
    }
}

pub fn backoff_ms(cfg: &ConfigWatchdog, intento: u32) -> u64 {
    let exp = intento.saturating_sub(1).min(30);
    cfg.backoff_base_ms.saturating_mul(1u64 << exp).min(cfg.backoff_max_ms)
}

pub type LanzadorProceso = Arc<dyn Fn() -> Result<std::process::Child, String> + Send + Sync>;

struct EntradaWatchdog {
    proveedor: String,
    cierre_explicito: Arc<AtomicBool>,
    estado: Arc<Mutex<String>>,
    pid: Arc<AtomicU32>,
    relanzamientos: Arc<AtomicU32>,
}

pub struct Watchdog {
    cfg: ConfigWatchdog,
    emisor: EmisorEventos,
    bloqueado: Arc<AtomicBool>,
    entradas: Mutex<HashMap<String, EntradaWatchdog>>,
}

impl Watchdog {
    pub fn nuevo(cfg: ConfigWatchdog, emisor: EmisorEventos) -> Arc<Self> {
        Arc::new(Self { cfg, emisor, bloqueado: Arc::new(AtomicBool::new(false)), entradas: Mutex::new(HashMap::new()) })
    }

    fn emitir(emisor: &EmisorEventos, id: &str, proveedor: &str, evento: &str, intento: u32, backoff: u64, detalle: &str) {
        emisor.emitir_valor(
            "daemon_watchdog",
            json!({ "sesionId": id, "proveedor": proveedor, "evento": evento, "intento": intento, "backoffMs": backoff, "detalle": detalle, "ts": ahora_ms() }),
        );
    }

    pub fn vigilar(self: &Arc<Self>, id: &str, proveedor: &str, lanzador: LanzadorProceso) -> Result<u32, String> {
        if self.bloqueado.load(Ordering::SeqCst) {
            return Err("Watchdog bloqueado (apagado o cierre hermético): no se lanzan procesos".into());
        }
        let hijo = lanzador()?;
        let entrada = EntradaWatchdog {
            proveedor: proveedor.to_owned(),
            cierre_explicito: Arc::new(AtomicBool::new(false)),
            estado: Arc::new(Mutex::new("vivo".into())),
            pid: Arc::new(AtomicU32::new(hijo.id())),
            relanzamientos: Arc::new(AtomicU32::new(0)),
        };
        let pid = hijo.id();
        let (cierre, estado, pid_a, relz) =
            (entrada.cierre_explicito.clone(), entrada.estado.clone(), entrada.pid.clone(), entrada.relanzamientos.clone());
        mutex(&self.entradas).insert(id.to_owned(), entrada);
        let (cfg, emisor, bloqueado) = (self.cfg.clone(), self.emisor.clone(), self.bloqueado.clone());
        let (id, proveedor) = (id.to_owned(), proveedor.to_owned());
        std::thread::Builder::new()
            .name(format!("indeev-watchdog-{id}"))
            .spawn(move || {
                let mut hijo = hijo;
                let mut intentos_ventana: u32 = 0;
                let mut inicio = Instant::now();
                let detenido = || cierre.load(Ordering::SeqCst) || bloqueado.load(Ordering::SeqCst);
                loop {
                    let status = loop {
                        match hijo.try_wait() {
                            Ok(Some(s)) => break Some(s),
                            Ok(None) => std::thread::sleep(cfg.sondeo),
                            Err(_) => break None,
                        }
                    };
                    if detenido() || status.is_some_and(|s| s.success()) {
                        *mutex(&estado) = "cerrado".into();
                        return;
                    }
                    if inicio.elapsed() >= cfg.ventana_estable {
                        intentos_ventana = 0;
                    }
                    let detalle = status.map(|s| s.to_string()).unwrap_or_else(|| "estado desconocido".into());
                    Self::emitir(&emisor, &id, &proveedor, "caida_detectada", intentos_ventana, 0, &detalle);
                    super::bitacora::seguridad(
                        "warn",
                        "daemon",
                        "watchdog_caida",
                        "sistema",
                        "detectada",
                        json!({ "sesionId": id, "proveedor": proveedor, "detalle": detalle }),
                    );
                    intentos_ventana += 1;
                    if intentos_ventana > cfg.max_reintentos {
                        *mutex(&estado) = "fallido_crash_loop".into();
                        Self::emitir(&emisor, &id, &proveedor, "agotado", intentos_ventana - 1, 0, "fallido_crash_loop");
                        super::bitacora::seguridad(
                            "crit",
                            "daemon",
                            "watchdog_crash_loop",
                            "sistema",
                            "agotado",
                            json!({ "sesionId": id, "proveedor": proveedor }),
                        );
                        return;
                    }
                    let espera = backoff_ms(&cfg, intentos_ventana);
                    *mutex(&estado) = "reintentando".into();
                    Self::emitir(&emisor, &id, &proveedor, "reintentando", intentos_ventana, espera, &detalle);
                    let t0 = Instant::now();
                    while t0.elapsed() < Duration::from_millis(espera) {
                        if detenido() {
                            *mutex(&estado) = "cerrado".into();
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    if detenido() {
                        *mutex(&estado) = "cerrado".into();
                        return;
                    }
                    match lanzador() {
                        Ok(nuevo) => {
                            pid_a.store(nuevo.id(), Ordering::SeqCst);
                            relz.fetch_add(1, Ordering::SeqCst);
                            hijo = nuevo;
                            inicio = Instant::now();
                            *mutex(&estado) = "vivo".into();
                            Self::emitir(&emisor, &id, &proveedor, "recuperado", intentos_ventana, espera, "");
                        }
                        Err(e) => {
                            Self::emitir(&emisor, &id, &proveedor, "caida_detectada", intentos_ventana, 0, &e);
                            if let Ok(c) = Command::new("/usr/bin/false").spawn() {
                                hijo = c;
                            } else {
                                *mutex(&estado) = "fallido_crash_loop".into();
                                return;
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(pid)
    }

    pub fn cierre_explicito(&self, id: &str) {
        if let Some(e) = mutex(&self.entradas).get(id) {
            e.cierre_explicito.store(true, Ordering::SeqCst);
        }
    }

    pub fn terminar(&self, id: &str) {
        let pid = mutex(&self.entradas).get(id).map(|e| {
            e.cierre_explicito.store(true, Ordering::SeqCst);
            e.pid.load(Ordering::SeqCst)
        });
        if let Some(p) = pid.filter(|p| *p > 0) {
            let _ = Command::new("/bin/kill").args(["-TERM", &p.to_string()]).status();
        }
    }

    pub fn bloquear_relanzamientos(&self) {
        self.bloqueado.store(true, Ordering::SeqCst);
    }

    pub fn estado(&self, id: &str) -> Option<String> {
        mutex(&self.entradas).get(id).map(|e| mutex(&e.estado).clone())
    }

    pub fn relanzamientos(&self, id: &str) -> u32 {
        mutex(&self.entradas).get(id).map(|e| e.relanzamientos.load(Ordering::SeqCst)).unwrap_or(0)
    }

    pub fn resumen(&self) -> Value {
        let g = mutex(&self.entradas);
        Value::Array(
            g.iter()
                .map(|(id, e)| {
                    json!({ "sesionId": id, "proveedor": e.proveedor, "estado": *mutex(&e.estado), "pid": e.pid.load(Ordering::SeqCst), "relanzamientos": e.relanzamientos.load(Ordering::SeqCst) })
                })
                .collect(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MetaHilo {
    pub hilo_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub conv_id: String,
    pub session_id: String,
    pub proveedor: String,
    pub titulo: String,
    pub cwd: String,
    pub modo: String,
    pub modo_techo: String,
    pub es_sala: bool,
    pub es_nodo_flujo: bool,
    pub flujo_id: String,
    pub principal_id: Option<String>,
    pub rol: Option<String>,
    pub rama_indice: Option<u64>,
    pub rama_nombre: Option<String>,
    pub modo_rama: Option<String>,
    pub creado_por_rust: bool,
    pub forzar_sin_bypass_http: bool,
    pub webhook_restringido: bool,
    pub nivel_control_delegado: String,
}

impl MetaHilo {
    fn mismo_rol(&self, previo: &Self) -> bool {
        self.es_nodo_flujo && previo.es_nodo_flujo && !self.flujo_id.is_empty()
            && self.flujo_id == previo.flujo_id && self.rol.as_deref().is_some_and(|r| !r.is_empty())
            && self.rol == previo.rol && self.chat_id.as_deref().is_some_and(|id| !id.is_empty())
            && self.chat_id == previo.chat_id && !self.proveedor.is_empty()
            && self.proveedor == previo.proveedor && self.cwd == previo.cwd
            && self.principal_id.is_none() && previo.principal_id.is_none()
            && self.modo_rama.is_none() && previo.modo_rama.is_none()
            && self.rama_indice.is_none() && previo.rama_indice.is_none()
            && !self.es_sala && !previo.es_sala && !self.webhook_restringido && !previo.webhook_restringido
            && !self.forzar_sin_bypass_http && !previo.forzar_sin_bypass_http
    }

    pub(crate) fn completar_vinculo(&mut self, previo: &Self) {
        if self.conv_id.is_empty() && !previo.conv_id.is_empty() && self.mismo_rol(previo)
            && !self.session_id.is_empty() && self.session_id == previo.session_id
        {
            self.conv_id.clone_from(&previo.conv_id);
        }
        if self.conv_id == previo.conv_id {
            self.creado_por_rust |= previo.creado_por_rust;
            if self.chat_id.is_none() {
                self.chat_id.clone_from(&previo.chat_id);
            }
        }
    }

    pub(crate) fn principal(&self) -> Option<&str> {
        self.principal_id.as_deref().filter(|id| !id.is_empty())
    }
}

fn nivel_modo(m: &str) -> u8 {
    match m {
        "plan" => 0,
        "acceptEdits" | "auto" => 2,
        "bypassPermissions" => 3,
        _ => 1,
    }
}

pub(crate) fn validar_modo_techo(modo: &str) -> Result<(), String> {
    match modo {
        "plan" | "default" | "acceptEdits" | "auto" | "bypassPermissions" => Ok(()),
        _ => Err("Modo de techo inválido.".into()),
    }
}

pub fn modo_efectivo(m: &MetaHilo) -> String {
    let modo = if m.modo.is_empty() { "default" } else { m.modo.as_str() };
    if !m.modo_techo.is_empty() && nivel_modo(&m.modo_techo) < nivel_modo(modo) {
        return m.modo_techo.clone();
    }
    modo.to_owned()
}

pub const ACCIONES_MUTADORAS_MCP: [&str; 24] = [
    "ventana_chat",
    "ejecutar_flujo_dag",
    "reanudar_corrida_flujo",
    "cancelar_corrida_flujo",
    "renombrar",
    "crear_carpeta",
    "git_stage",
    "git_commit",
    "git_push",
    "git_crear_pr",
    "terminal_abrir",
    "terminal_enviar",
    "terminal_capturar",
    "terminal_cerrar",
    "agentes_acp_registrar",
    "agentes_acp_probar",
    "registrar_skill",
    "vincular_skill_proyecto",
    "responder_permiso",
    "encolar_pasante",
    "verificar_proyecto",
    "recuperacion_resolver",
    "cola_retirar",

    "clis_actualizar",
];

pub const ACCIONES_EXIGEN_BYPASS_MCP: [&str; 11] = [
    "clis_actualizar",
    "ejecutar_flujo_dag",
    "reanudar_corrida_flujo",
    "git_push",
    "agentes_acp_registrar",
    "agentes_acp_probar",
    "terminal_abrir",
    "terminal_enviar",
    "terminal_capturar",
    "terminal_cerrar",
    "verificar_proyecto",
];

pub const ACCIONES_VEDADAS_A_WEBHOOK: [&str; 58] = [
    "clis_actualizar",
    "recursos_flujo",
    "alertas_flujo",
    "traspaso_flujo",
    "reanudar_corrida_flujo",
    "validar_flujo_grafo",
    "ventana_chat",
    "ejecutar_flujo_dag",
    "cancelar_corrida_flujo",
    "renombrar",
    "terminal_listar",
    "telemetria_anomalias",
    "telemetria_trazas",
    "preferencias",
    "recuperacion_resolver",
    "cola_estado",
    "cola_retirar",
    "crear_carpeta",
    "enviar",
    "rama_crear",
    "rama_solicitar",
    "preparar_reinicio",
    "git_stage",
    "git_commit",
    "git_push",
    "git_crear_pr",
    "terminal_abrir",
    "terminal_enviar",
    "terminal_capturar",
    "terminal_cerrar",
    "agentes_acp_registrar",
    "agentes_acp_probar",
    "registrar_skill",
    "vincular_skill_proyecto",
    "responder_permiso",
    "permisos_pendientes",
    "encolar_pasante",
    "esperar_pasantes",
    "enviar_a_rol",
    "iniciar_flujo",
    "consultar_flujo",
    "crear_flujo",
    "agregar_nodo_flujo",
    "configurar_nodo_flujo",
    "abrir_lienzo_flujo",
    "abrir_chat",
    "crear_sala_compartida",
    "gestionar_sala_compartida",
    "gestionar_publicacion_flujo",
    "memoria_guardar",
    "compactar_diarios",
    "telemetria_replay_offline",
    "telemetria_recursos",
    "telemetria_resumen",
    "historial",
    "leer_rango",
    "indice_traspaso",
    "verificar_proyecto",
];

pub const CONSULTAS_SENSIBLES_MCP: [&str; 38] = [
    "gestionar_publicacion_flujo",
    "recursos_flujo",
    "alertas_flujo",
    "traspaso_flujo",
    "validar_flujo_grafo",
    "tareas_listar",
    "tareas_desde",
    "tarea_detalle",
    "diario_estado",
    "terminal_listar",
    "telemetria_anomalias",
    "telemetria_trazas",
    "preferencias",
    "skills_listar",
    "chats_buscar",
    "proveedores_estado",
    "mcp_servidores_listar",
    "teams_consultar",
    "estado",
    "proyectos",
    "roles",
    "historial",
    "leer_rango",
    "mapa_repo",
    "memoria_buscar",
    "memoria_timeline",
    "bitacora_consultar",
    "indice_traspaso",
    "git_estado",
    "flujos",
    "listar_flujos",
    "ver_flujo",
    "esperar_pasantes",
    "rama_listar",
    "rama_leer",
    "estado_cola_flujo",
    "corridas_flujo",
    "seguridad_estado",
];

pub(super) fn verificar_actor_consulta_sensible(
    accion: &str,
    actor: Option<&str>,
    declarado: Option<&Value>,
) -> Result<(), String> {
    if CONSULTAS_SENSIBLES_MCP.contains(&accion) || super::cobertura_mcp::ACCIONES.contains(&accion) {
        let actor = actor.ok_or_else(|| format!(
            "[Seguridad] «{accion}» exige un chat identificado (GESTOR_HILO_TOKEN verificado)."
        ))?;
        if let Some(declarado) = declarado {
            let hilo = declarado.as_str().ok_or("[Seguridad] El campo hilo debe ser una cadena.")?;
            if hilo != actor {
                return Err("[Seguridad] El token de hilo pertenece a otro chat.".into());
            }
        }
    }
    Ok(())
}

pub fn es_accion_mutadora(accion: &str, datos: &Value) -> bool {
    match accion {
        "git_crear_pr" => {
            let preview = datos.get("solo_previsualizar").filter(|v| !v.is_null()).unwrap_or(&datos["soloPrevisualizar"]);
            preview.as_bool() != Some(true)
        }
        "telemetria_recursos" => datos.get("pausar").is_some(),
        "telemetria_flags" => datos.get("fijar").is_some(),
        "gestionar_publicacion_flujo" => datos["accion"] != "estado",
        "crear_sala_compartida" | "gestionar_sala_compartida" if datos.get("plazo").is_some() => true,
        "alertas_flujo" => fabrica_recursos::es_peticion_configurar_alertas(datos),
        "traspaso_flujo" => traspaso_flujo::es_peticion_mutadora_traspaso(datos),
        "enviar" | "enviar_a_rol" if dag_alojado::es_envio_intento_temporal(datos) => true,
        "consulta" | "rama_crear" => true,
        _ => ACCIONES_MUTADORAS_MCP.contains(&accion),
    }
}

pub fn autorizar_accion_mcp(accion: &str, datos: &Value, actor: Option<&MetaHilo>, hay_corrida_http_viva: bool) -> Result<(), String> {
    let mutadora = es_accion_mutadora(accion, datos);
    let Some(m) = actor else {
        if hay_corrida_http_viva
            && (mutadora || ACCIONES_VEDADAS_A_WEBHOOK.contains(&accion) || CONSULTAS_SENSIBLES_MCP.contains(&accion))
        {
            return Err(format!("[Seguridad] webhook_anonimo: «{accion}» vedada a peticiones sin hilo mientras vive una corrida HTTP."));
        }
        if mutadora
            || super::cobertura_mcp::ACCIONES.contains(&accion)
            || matches!(accion, "recursos_flujo" | "alertas_flujo")
            || accion == "gestionar_publicacion_flujo"
            || accion == "traspaso_flujo"
            || matches!(
                accion,
                "validar_flujo_grafo" | "tareas_listar" | "tareas_desde" | "tarea_detalle" | "diario_estado"
            )
        {
            return Err(format!("[Seguridad] «{accion}» exige un chat identificado (hilo_token verificado)."));
        }
        return Ok(());
    };
    if accion == "consulta" {
        if m.webhook_restringido || m.forzar_sin_bypass_http {
            return Err("[Seguridad] La consulta está vedada a webhooks.".into());
        }
        if m.es_sala && (datos["destino"]["clase"] != "principal" || m.principal().is_none()) {
            return Err("[Seguridad] La Sala sólo puede consultar a su principal.".into());
        }
        if modo_efectivo(m) == "plan" && datos["modoEjecucion"] != "efimero" {
            return Err("[Seguridad] El modo plan sólo admite consultas efímeras con su techo.".into());
        }
        return Ok(());
    }
    if m.es_sala && (mutadora || ACCIONES_VEDADAS_A_WEBHOOK.contains(&accion)) {
        return Err(format!("[Seguridad] «{accion}» está vedada a las Salas compartidas."));
    }
    let vedada_webhook = ACCIONES_VEDADAS_A_WEBHOOK.contains(&accion) || (accion == "telemetria_flags" && mutadora);
    if (m.webhook_restringido || m.forzar_sin_bypass_http) && vedada_webhook {
        return Err(format!("[Seguridad] «{accion}» está vedada a turnos de corridas HTTP/webhook (sinBypass)."));
    }
    let efectivo = modo_efectivo(m);
    let aprobar_permiso = accion == "responder_permiso" && datos["permitir"].as_bool() == Some(true);
    let restringida_en_plan = mutadora && (accion != "responder_permiso" || aprobar_permiso);
    if restringida_en_plan && efectivo == "plan" {
        return Err(format!("[Seguridad] «{accion}» muta estado y el chat está en modo plan."));
    }
    let exige_bypass = aprobar_permiso
        || ACCIONES_EXIGEN_BYPASS_MCP.contains(&accion)
        || match accion {
            "git_crear_pr" | "telemetria_flags" | "telemetria_recursos" | "gestionar_publicacion_flujo" => mutadora,
            "git_commit" => datos["enmendar"].as_bool() == Some(true),
            "registrar_skill" => datos["ambito"].as_str() == Some("global"),
            _ => false,
        };
    if exige_bypass && efectivo != "bypassPermissions" {
        return Err(format!("[Seguridad] «{accion}» exige techo bypassPermissions (modo efectivo: {efectivo})."));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PermisoPendiente {
    pub id: String,
    pub hilo: String,
    pub herramienta: String,
    #[serde(default)]
    pub detalle: Value,
    #[serde(default)]
    pub ts: u64,
}

pub const HERRAMIENTAS_SOLO_PERSONA: [&str; 4] = ["AskUserQuestion", "ExitPlanMode", "elicitacion", "elicitación"];

pub(crate) fn interaccion_personal_nativa(herramienta: &str) -> bool {
    HERRAMIENTAS_SOLO_PERSONA.iter().any(|h| h.eq_ignore_ascii_case(herramienta))
}

pub(crate) fn solo_persona(herramienta: &str) -> bool {
    interaccion_personal_nativa(herramienta) || herramienta.to_lowercase().contains("elicit")
}

pub(crate) fn peticion_solo_persona(herramienta: &str, interaccion: bool) -> bool {
    interaccion || solo_persona(herramienta)
}

pub fn decidir_auto_aprobacion(meta: &MetaHilo, herramienta: &str) -> bool {
    let efectivo = modo_efectivo(meta);
    meta.es_nodo_flujo
        && !meta.es_sala
        && !meta.forzar_sin_bypass_http
        && !meta.webhook_restringido
        && efectivo != "plan"
        && (efectivo == "bypassPermissions" || meta.nivel_control_delegado == "autonomo_total")
        && !solo_persona(herramienta)
}

#[derive(Debug, Clone, PartialEq)]
pub enum DecisionPermiso {
    AutoAprobado,
    Pendiente,
}

#[derive(Default)]
pub struct TablaPermisos {
    solicitudes: permisos::Solicitudes,
    reglas_sesion: permisos::ReglasSesion,
    pendientes: Mutex<Vec<PermisoPendiente>>,
    respondidos: Mutex<HashSet<String>>,
}

impl TablaPermisos {
    pub fn registrar(&self, mut p: PermisoPendiente, meta: Option<&MetaHilo>) -> DecisionPermiso {
        if p.ts == 0 {
            p.ts = ahora_ms();
        }
        if meta.is_some_and(|m| m.hilo_id == p.hilo && decidir_auto_aprobacion(m, &p.herramienta)) {
            mutex(&self.respondidos).insert(p.id.clone());
            super::bitacora::seguridad(
                "info",
                "daemon",
                "permiso_auto_aprobado",
                &p.hilo,
                "aprobado",
                json!({ "id": p.id, "herramienta": p.herramienta }),
            );
            return DecisionPermiso::AutoAprobado;
        }
        let mut g = mutex(&self.pendientes);
        g.retain(|x| x.id != p.id);
        g.push(p);
        DecisionPermiso::Pendiente
    }

    pub fn listar(&self) -> Vec<PermisoPendiente> {
        mutex(&self.pendientes).clone()
    }

    fn tomar(&self, id: &str) -> Result<PermisoPendiente, String> {
        if mutex(&self.respondidos).contains(id) {
            return Err(format!("El permiso «{id}» ya fue respondido."));
        }
        let mut g = mutex(&self.pendientes);
        let pos = g.iter().position(|p| p.id == id).ok_or_else(|| format!("No existe el permiso pendiente «{id}»."))?;
        Ok(g.remove(pos))
    }

    pub fn responder(&self, id: &str, respondedor: &MetaHilo, permitir: bool) -> Result<PermisoPendiente, String> {
        let auditar_rechazo = |motivo: &str| {
            super::bitacora::seguridad(
                "warn",
                "daemon",
                "responder_permiso_rechazado",
                &respondedor.hilo_id,
                "rechazado",
                json!({ "id": id, "motivo": motivo }),
            );
        };
        let p = {
            if mutex(&self.respondidos).contains(id) {
                auditar_rechazo("doble_respuesta");
                return Err(format!("El permiso «{id}» ya fue respondido."));
            }
            let g = mutex(&self.pendientes);
            g.iter().find(|p| p.id == id).cloned().ok_or_else(|| format!("No existe el permiso pendiente «{id}»."))?
        };
        let motivo = if permitir && respondedor.hilo_id == p.hilo {
            Some("auto_aprobacion")
        } else if respondedor.es_sala {
            Some("sala")
        } else if respondedor.webhook_restringido || respondedor.forzar_sin_bypass_http {
            Some("webhook")
        } else if permitir && modo_efectivo(respondedor) != "bypassPermissions" {
            Some("techo_insuficiente")
        } else if solo_persona(&p.herramienta) {
            Some("solo_persona")
        } else {
            None
        };
        if let Some(m) = motivo {
            auditar_rechazo(m);
            return Err(format!("[Seguridad] No se puede responder el permiso «{id}»: {m}."));
        }
        let p = self.tomar(id)?;
        mutex(&self.respondidos).insert(id.to_owned());
        super::bitacora::seguridad(
            "warn",
            "daemon",
            "permiso_respondido_por_agente",
            &respondedor.hilo_id,
            if permitir { "permitido" } else { "denegado" },
            json!({ "id": id, "hilo": p.hilo, "herramienta": p.herramienta }),
        );
        Ok(p)
    }

    pub fn responder_persona(&self, id: &str, permitir: bool) -> Result<PermisoPendiente, String> {
        let p = self.tomar(id)?;
        mutex(&self.respondidos).insert(id.to_owned());
        super::bitacora::seguridad(
            "info",
            "daemon",
            "permiso_respondido_por_persona",
            "usuario",
            if permitir { "permitido" } else { "denegado" },
            json!({ "id": id, "hilo": p.hilo, "herramienta": p.herramienta }),
        );
        Ok(p)
    }
}

pub type Manejador = Arc<dyn Fn(Value) -> Pin<Box<dyn Future<Output = Value> + Send>> + Send + Sync>;
pub type OperacionDaemon = Arc<dyn Fn(Value, ControlOperacion) -> Pin<Box<dyn Future<Output = Value> + Send>> + Send + Sync>;

#[derive(Clone)]
pub struct ControlOperacion {
    cancelar: tokio::sync::watch::Receiver<bool>,
}

impl ControlOperacion {
    pub async fn cancelada(&self) {
        let mut cancelar = self.cancelar.clone();
        let _ = cancelar.wait_for(|pedido| *pedido).await;
    }
}

struct OperacionEnDaemon {
    accion: String,
    actor: Option<String>,
    cancelar: Option<tokio::sync::watch::Sender<bool>>,
    estado: &'static str,
    salida: Option<(Instant, Option<Value>)>,
}

impl OperacionEnDaemon {
    fn estado_json(&self, id: &str) -> Value {
        json!({
            "ok": true,
            "opId": id,
            "estado": self.estado,
            "resultado": self.salida.as_ref().and_then(|(_, salida)| salida.as_ref()),
        })
    }
}

type Proveedor = Arc<dyn Fn() -> Value + Send + Sync>;
type GanchoCierre = Arc<dyn Fn() + Send + Sync>;

struct ProcesoRegistrado {
    pgid: u32,
    descripcion: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PropietarioHilo {
    motor: String,
    pid: u32,
    generacion: u64,
    inicio_proceso: u64,
}

impl PropietarioHilo {
    fn vive(&self) -> bool {
        ffi::inicio_proceso(self.pid) == Some(self.inicio_proceso)
    }

    fn es_dueño_alojado(&self, sesion: &ContenedorSesion) -> bool {
        self.pid == std::process::id() && Some(self.generacion) == sesion.gen
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentidadHilo {
    hilo_id: String,
    propietario_gen: Option<u64>,
    pid: u32,
    inicio_proceso: Option<u64>,
    huella_sha256: [u8; 32],
    emitido_en: u64,
    meta: Option<MetaHilo>,
    motor: Option<String>,
}

impl IdentidadHilo {
    fn vigente(&self) -> bool {
        self.inicio_proceso.is_some_and(|inicio| ffi::inicio_proceso(self.pid) == Some(inicio))
    }
}

pub(crate) fn daemon_propietario() -> bool {
    static ACTIVO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ACTIVO.get_or_init(|| daemon_propietario_de(&sistema::cargar_datos_disco().otros))
}

pub(crate) fn daemon_propietario_de(otros: &serde_json::Map<String, Value>) -> bool {
    otros.get("daemonPropietario").and_then(Value::as_bool).unwrap_or(true)
}

#[derive(Clone)]
pub struct OpcionesDaemon {
    pub fuente_bloqueo: FuenteBloqueo,
    pub watchdog: ConfigWatchdog,
    pub plazo_peticion: Duration,
    pub daemon_propietario: bool,

    pub configurar: Option<Arc<dyn Fn(&Arc<NucleoDaemon>) + Send + Sync>>,
}

impl OpcionesDaemon {
    pub fn con_fuente(fuente_bloqueo: FuenteBloqueo) -> Self {
        Self { fuente_bloqueo, watchdog: ConfigWatchdog::default(), plazo_peticion: PLAZO_PETICION, daemon_propietario: cfg!(test) || daemon_propietario(), configurar: None }
    }
}

use super::telemetria::operativa as tel;
mod observacion;

pub struct NucleoDaemon {
    operativa: Option<tel::Productor>,
    seguimiento: Mutex<observacion::Seguimiento>,
    base: PathBuf,
    instancia_proceso: String,
    estado: Mutex<EstadoDaemon>,
    gui_token: Mutex<String>,
    pub bus: Arc<BusEventos>,
    pub watchdog: Arc<Watchdog>,
    pub permisos: TablaPermisos,
    hilos: Mutex<HashMap<String, MetaHilo>>,
    tokens_hilo: Mutex<HashMap<String, IdentidadHilo>>,

    identidades_io: Mutex<()>,
    permisos_io: Mutex<()>,
    daemon_propietario: bool,
    claude_alojado: claude_alojado::ClaudesAlojados,
    acp_alojado: acp_alojado::AcpAlojados,
    codex_alojado: codex_alojado::CodicesAlojados,
    indice_chats: std::sync::OnceLock<Arc<super::chats::Indice>>,
    pty: super::pty::MotorPty,
    dag: dag_alojado::DagAlojado,
    fabrica_recursos: fabrica_recursos::ColectorFabricaRecursos,
    traspaso_flujo: traspaso_flujo::ColectorTraspasoFlujo,
    salas_alojadas: salas_alojadas::SalasAlojadas,
    puerto_gestor: AtomicU16,
    puerto_proxy_sala: tokio::sync::watch::Sender<u16>,
    vigilantes_proxy_sala: tokio::sync::Semaphore,
    orquestacion: orquestacion::Orquestacion,
    tareas: tareas::Tareas,
    boletos_mcp: Mutex<HashMap<String, arranque::BoletoMcp>>,
    propietarios_hilo: Mutex<HashMap<String, PropietarioHilo>>,
    procesos: Mutex<HashMap<String, ProcesoRegistrado>>,
    proveedores: Mutex<Vec<(String, Proveedor)>>,
    ganchos_cierre: Mutex<Vec<GanchoCierre>>,
    manejadores: Mutex<Vec<(String, Manejador)>>,
    operaciones: Mutex<Vec<(String, OperacionDaemon)>>,
    operaciones_por_id: Mutex<HashMap<String, OperacionEnDaemon>>,
    siguiente_operacion: AtomicU64,
    plazo_peticion: Duration,
    detener: Arc<AtomicBool>,
    conexiones_vivas: AtomicU64,
    secuencia_eventos_motor: AtomicU64,
}

impl NucleoDaemon {
    pub fn nuevo(base: &Path, opciones: &OpcionesDaemon, detener: Arc<AtomicBool>) -> Arc<Self> {
        let bus = BusEventos::nuevo(CAPACIDAD_ANILLO_EVENTOS);
        let watchdog = Watchdog::nuevo(opciones.watchdog.clone(), bus.emisor());
        let identidades: HashMap<String, IdentidadHilo> = if opciones.daemon_propietario {
            fs::read(base.join("run/hilos-identidad.v1")).ok()
                .and_then(|b| serde_json::from_slice::<Vec<IdentidadHilo>>(&b).ok())
                .unwrap_or_default().into_iter().filter(IdentidadHilo::vigente)
                .map(|i| (i.hilo_id.clone(), i)).collect()
        } else { HashMap::new() };
        let hilos = identidades.iter().filter_map(|(id, i)| Some((id.clone(), i.meta.clone()?))).collect();
        let propietarios = identidades.iter().filter_map(|(id, i)| Some((id.clone(), PropietarioHilo {
            motor: i.motor.clone()?, pid: i.pid, generacion: i.propietario_gen?, inicio_proceso: i.inicio_proceso?,
        }))).collect();
        Arc::new(Self {
            base: base.to_path_buf(),
            operativa: tel::Productor::nuevo(base),
            seguimiento: Mutex::default(),
            instancia_proceso: token_nuevo_hex(),
            estado: Mutex::new(EstadoDaemon::nuevo(bloqueo_inicial(&opciones.fuente_bloqueo))),
            gui_token: Mutex::new(token_nuevo_hex()),
            bus,
            watchdog,
            permisos: TablaPermisos::default(),
            hilos: Mutex::new(hilos),
            tokens_hilo: Mutex::new(identidades),
            identidades_io: Mutex::new(()),
            permisos_io: Mutex::new(()),
            daemon_propietario: opciones.daemon_propietario,
            claude_alojado: claude_alojado::ClaudesAlojados::nuevo(opciones.watchdog.clone()),
            acp_alojado: acp_alojado::AcpAlojados::nuevo(opciones.watchdog.clone()),
            codex_alojado: codex_alojado::CodicesAlojados::nuevo(opciones.watchdog.clone()),
            indice_chats: std::sync::OnceLock::new(),
            pty: super::pty::MotorPty::default(),
            dag: dag_alojado::DagAlojado::default(),
            fabrica_recursos: fabrica_recursos::ColectorFabricaRecursos::default(),
            traspaso_flujo: traspaso_flujo::ColectorTraspasoFlujo::default(),
            salas_alojadas: salas_alojadas::SalasAlojadas::nueva(base),
            puerto_gestor: AtomicU16::new(0),
            puerto_proxy_sala: tokio::sync::watch::channel(0).0,
            vigilantes_proxy_sala: tokio::sync::Semaphore::new(MAX_CONEXIONES_DAEMON / 2),
            orquestacion: orquestacion::Orquestacion::default(),
            tareas: tareas::Tareas::default(),
            boletos_mcp: Mutex::new(HashMap::new()),
            propietarios_hilo: Mutex::new(propietarios),
            procesos: Mutex::new(HashMap::new()),
            proveedores: Mutex::new(Vec::new()),
            ganchos_cierre: Mutex::new(Vec::new()),
            manejadores: Mutex::new(Vec::new()),
            operaciones: Mutex::new(Vec::new()),
            operaciones_por_id: Mutex::new(HashMap::new()),
            siguiente_operacion: AtomicU64::new(0),
            plazo_peticion: opciones.plazo_peticion,
            detener,
            conexiones_vivas: AtomicU64::new(0),
            secuencia_eventos_motor: AtomicU64::new(0),
        })
    }

    fn cobertura_mcp(self: &Arc<Self>, accion: &str, datos: &Value, hilo: Option<&str>) -> Result<Value, String> {
        use super::cobertura_mcp::{self, Claves};
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        if self.esta_bloqueado() || self.detener.load(Ordering::Acquire) {
            return Err("DAEMON_LOCKED".into());
        }
        let actor = hilo.and_then(|h| self.meta_hilo(h)).ok_or("Falta el chat identificado.")?;
        cobertura_mcp::autorizar(accion, datos, Some(&actor), false)?;
        match accion {
            "ejecutar_flujo_dag" | "cancelar_corrida_flujo" => self.dag_mcp(accion, datos, &actor),
            "terminal_listar" => Ok(self.pty.listar_de_chat(&actor)),
            "preferencias" => cobertura_mcp::preferencia(&self.base, datos),
            "telemetria_anomalias" | "telemetria_trazas" => super::telemetria::diagnostico_mcp(&self.base, accion, datos),
            "renombrar" => {
                let protegido = sistema::modo_protegido_para_guardar(&self.base)?;
                let dek = self.con_dek(|d| Zeroizing::new(*d));
                let r = cobertura_mcp::renombrar(
                    &self.base, datos, &actor, Claves::Daemon { dek: dek.as_deref(), protegido },
                )?;
                let evento = if r["reunionId"].is_string() { "reunion_cambio" } else { "gestor_renombrado" };
                self.emisor().emitir_valor(evento, r.clone());
                Ok(r)
            }
            _ => Err("Herramienta de gestor desconocida.".into()),
        }
    }

    fn run_dir(&self) -> PathBuf {
        self.base.join("run")
    }

    pub fn emisor(self: &Arc<Self>) -> EmisorEventos {
        let nucleo = Arc::downgrade(self);
        EmisorEventos::desde_fn(move |tipo, payload| {
            let Some(n) = nucleo.upgrade() else { return };
            if tipo == "hilo" {
                if let (Some(hilo), Some(gen)) = (payload["hilo"].as_str(), payload["gen"].as_u64()) {
                    let id = format!("motor-{}", n.secuencia_eventos_motor.fetch_add(1, Ordering::Relaxed));
                    n.publicar_evento_motor_con_origen(hilo, gen, &id, &payload["ev"], payload["alojado"] == true);
                }
            } else {
                n.bus.publicar(&canal_de_evento(&payload), tipo, payload);
            }
        })
    }

    pub fn esta_bloqueado(&self) -> bool {
        mutex(&self.estado).bloqueado
    }

    pub fn con_dek<R>(&self, f: impl FnOnce(&[u8; 32]) -> R) -> Option<R> {
        let mut estado = mutex(&self.estado);
        estado.evaluar_zeroize_por_inactividad(self.actividad_en_continuidad());
        estado.dek.as_ref().map(|dek| f(dek))
    }

    fn desbloquear(&self, codificada: Option<&str>) -> Value {
        let mut bytes = Zeroizing::new([0; 33]);
        if !codificada.is_some_and(|s| s.len() == 44 && BASE64.decode_slice(s, &mut bytes[..]) == Ok(32)) {
            return json!({ "ok": false, "error": "DEK inválida: se requieren 32 bytes en base64" });
        }
        let mut dek = Box::new(Zeroizing::new([0; 32]));
        dek.copy_from_slice(&bytes[..32]);
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        if self.hay_cierre_pendiente() {return json!({"ok":false,"error":"DAEMON_HERMETIC_LOCK"});}
        let _io = mutex(&self.permisos_io);
        if mutex(&self.estado).apagando {
            return json!({ "ok": false, "error": "El daemon se está apagando" });
        }
        if self.daemon_propietario || self.run_dir().join("diario.v1.db").is_file() {
            if let Err(e)=self.abrir_diario(&dek).and_then(|legible| {
                if !legible {
                    if self.daemon_propietario { self.cerrar_cola_pasantes(); }
                    return Ok(());
                }
                self.traspasar_diario(&dek)?;
                if self.daemon_propietario {
                    self.reconciliar_turnos_de_otro_daemon()?;

                    if self.abrir_cola_pasantes().is_err() {
                        super::bitacora::seguridad("warn", "daemon", "cola_pasantes", "daemon", "sin_verificar", json!({}));
                    }
                }
                Ok(())
            }) {
                return json!({"ok":false,"error":e});
            }
        }
        let mut g = mutex(&self.estado);
        if g.apagando { return json!({"ok":false,"error":"El daemon se está apagando"}); }
        g.dek = Some(dek);
        g.bloqueado = false;
        g.bloqueado_desde = None;
        g.ultimo_activo_en = Instant::now();
        let sesiones = g.sesiones.values().map(|c| c.meta.clone()).collect::<Vec<_>>();
        drop(g);
        if self.daemon_propietario { self.fila_reconciliar(); }
        json!({ "ok": true, "bloqueado": false, "sesiones": sesiones })
    }

    pub fn token_valido(&self, req: &Value) -> bool {
        let presentado = req["guiToken"].as_str().or_else(|| req["gui_token"].as_str()).unwrap_or("");
        let real = mutex(&self.gui_token);
        !presentado.is_empty() && super::flujos_v2::ct_eq(presentado.as_bytes(), real.as_bytes())
    }

    fn persistir_identidades(&self, tokens: &HashMap<String, IdentidadHilo>) -> Result<(), String> {
        if !self.daemon_propietario {
            return Ok(());
        }
        let run = carpeta_run_privada(&self.base)?;
        let datos: Vec<_> = tokens.values().collect();
        sistema::escribir_privado_0600(&run.join("hilos-identidad.v1"), &serde_json::to_vec(&datos).map_err(|e| e.to_string())?)
    }

    fn revocar_identidades(&self, filtro: impl Fn(&str) -> bool) {
        let registro = {
            let mut tokens = mutex(&self.tokens_hilo);
            let antes = tokens.len();
            tokens.retain(|id, _| !filtro(id));
            (antes != tokens.len()).then(|| tokens.clone())
        };
        if registro.is_some_and(|r| self.persistir_identidades(&r).is_err()) {
            let _ = fs::remove_file(self.run_dir().join("hilos-identidad.v1"));
        }
    }

    fn registrar_tokens_hilo(&self, req: &Value, pid_par: Option<u32>) -> Result<(), String> {
        let vacia = Vec::new();
        let lista = if req.get("tokens").is_none() && req.get("eliminar").is_some() {
            &vacia
        } else {
            req["tokens"].as_array().ok_or("tokens debe ser un arreglo")?
        };
        let eliminar = &req["eliminar"];
        let eliminar = eliminar.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(eliminar));
        let _io = mutex(&self.identidades_io);
        let dueños = mutex(&self.propietarios_hilo).clone();
        let hilos = mutex(&self.hilos).clone();
        let reemplazar = req["reemplazar"].as_bool().unwrap_or(req.get("tokens").is_some());
        let mut registro = if reemplazar { HashMap::new() } else { mutex(&self.tokens_hilo).clone() };
        for id in eliminar.iter().filter_map(Value::as_str) {
            registro.remove(id);
        }
        let mut vistos = HashSet::new();
        for entrada in lista {
            let hilo = entrada["hiloId"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Falta hiloId")?;
            let token = entrada["token"].as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("Token de hilo inválido")?;
            let huella: [u8; 32] = Sha256::digest(token).into();
            if !vistos.insert(hilo) || registro.iter().any(|(id, i)| id != hilo && i.huella_sha256 == huella) {
                return Err("Tokens o hilos duplicados".into());
            }
            let dueño = dueños.get(hilo);
            let pid = dueño.map(|p| p.pid).or(pid_par).unwrap_or(0);
            let inicio = dueño.map(|p| p.inicio_proceso).or_else(|| ffi::inicio_proceso(pid));
            if self.daemon_propietario && inicio.is_none() {
                return Err("No se pudo identificar el proceso del hilo".into());
            }
            registro.insert(hilo.to_owned(), IdentidadHilo {
                hilo_id: hilo.to_owned(),
                propietario_gen: dueño.map(|p| p.generacion),
                pid,
                inicio_proceso: inicio,
                huella_sha256: huella,
                emitido_en: ahora_ms(),
                meta: hilos.get(hilo).cloned(),
                motor: dueño.map(|p| p.motor.clone()),
            });
        }
        self.persistir_identidades(&registro)?;
        *mutex(&self.tokens_hilo) = registro;
        Ok(())
    }

    fn hilo_de_token(&self, token: &str) -> Option<String> {
        let huella = Sha256::digest(token);
        if self.daemon_propietario && token.starts_with("pty-") {
            let (hilo, conv_id) = self.pty.identidad_mcp(huella.as_slice())?;
            return self.meta_hilo(&hilo).filter(|m| m.conv_id == conv_id).map(|m| m.hilo_id);
        }
        let identidad = mutex(&self.tokens_hilo).values()
            .find(|i| super::flujos_v2::ct_eq(&i.huella_sha256, huella.as_slice())).cloned()?;
        (!self.daemon_propietario || identidad.vigente()).then_some(identidad.hilo_id)
    }

    fn gui_token_actual(&self) -> String {
        mutex(&self.gui_token).clone()
    }

    pub fn registrar_proveedor_estado(&self, nombre: &str, f: impl Fn() -> Value + Send + Sync + 'static) {
        let mut g = mutex(&self.proveedores);
        g.retain(|(n, _)| n != nombre);
        g.push((nombre.to_owned(), Arc::new(f)));
    }

    pub fn registrar_gancho_cierre(&self, f: impl Fn() + Send + Sync + 'static) {
        mutex(&self.ganchos_cierre).push(Arc::new(f));
    }

    pub fn registrar_manejador(&self, prefijo_accion: &str, m: Manejador) {
        let mut g = mutex(&self.manejadores);
        g.retain(|(p, _)| p != prefijo_accion);
        g.push((prefijo_accion.to_owned(), m));
        g.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
    }

    fn manejador_para(&self, accion: &str) -> Option<Manejador> {
        mutex(&self.manejadores).iter().find(|(p, _)| accion.starts_with(p.as_str())).map(|(_, m)| m.clone())
    }

    fn proveedor(&self, nombre: &str) -> Value {
        let f = mutex(&self.proveedores).iter().find(|(n, _)| n == nombre).map(|(_, f)| f.clone());
        f.map(|f| f()).unwrap_or_else(|| json!([]))
    }

    pub fn registrar_proceso(&self, id: &str, pgid: u32, descripcion: &str) {
        mutex(&self.procesos).insert(id.to_owned(), ProcesoRegistrado { pgid, descripcion: descripcion.to_owned() });
    }

    pub fn quitar_proceso(&self, id: &str) {
        mutex(&self.procesos).remove(id);
    }

    pub fn procesos_registrados(&self) -> Value {
        let g = mutex(&self.procesos);
        Value::Array(g.iter().map(|(id, p)| json!({ "id": id, "pgid": p.pgid, "descripcion": p.descripcion })).collect())
    }

    pub fn registrar_operacion(&self, prefijo: &str, f: OperacionDaemon) {
        let mut operaciones = mutex(&self.operaciones);
        operaciones.retain(|(p, _)| p != prefijo);
        operaciones.push((prefijo.to_owned(), f));
    }

    fn operacion_para(&self, accion: &str) -> Option<OperacionDaemon> {
        mutex(&self.operaciones).iter()
            .filter(|(p, _)| accion.starts_with(p))
            .max_by_key(|(p, _)| p.len())
            .map(|(_, f)| f.clone())
    }

    fn iniciar_operacion(self: &Arc<Self>, accion: &str, actor: Option<&str>, req: Value, f: OperacionDaemon) -> Value {
        let mut ops = mutex(&self.operaciones_por_id);
        let id = if let Some(id) = req.get("idOperacion") {
            let Some(id) = id.as_str().filter(|id| !id.trim().is_empty() && id.len() <= 128) else {
                return json!({ "ok": false, "error": "idOperacion debe ser una cadena no vacía de hasta 128 bytes" });
            };
            if let Some(op) = ops.get(id) {
                if op.accion == accion && op.actor.as_deref() == actor {
                    return json!({ "ok": true, "opId": id, "estado": op.estado });
                }
                return json!({ "ok": false, "error": "idOperacion ya está asignado" });
            }
            id.to_owned()
        } else {
            loop {
                let n = self.siguiente_operacion.fetch_add(1, Ordering::Relaxed);
                let id = format!("op-{n}");
                if !ops.contains_key(&id) {
                    break id;
                }
            }
        };
        let (cancelar, receptor) = tokio::sync::watch::channel(false);
        ops.insert(id.clone(), OperacionEnDaemon {
            accion: accion.to_owned(),
            actor: actor.map(str::to_owned),
            cancelar: Some(cancelar),
            estado: "en_curso",
            salida: None,
        });
        drop(ops);

        let nucleo = self.clone();
        let id_tarea = id.clone();
        tokio::spawn(async move {
            let salida = tokio::spawn(async move { f(req, ControlOperacion { cancelar: receptor }).await }).await;
            if let Some(op) = mutex(&nucleo.operaciones_por_id).get_mut(&id_tarea) {
                op.cancelar = None;
                let resultado = salida.unwrap_or_else(|_| json!({ "ok": false, "error": "La tarea del daemon falló" }));
                op.estado = if resultado["cancelada"] == true {
                    "cancelada"
                } else if resultado["ok"] == false {
                    "error"
                } else {
                    "hecha"
                };
                op.salida = Some((Instant::now(), Some(resultado)));
            }
        });
        json!({ "ok": true, "opId": id, "estado": "en_curso" })
    }

    fn estado_operacion(&self, id: &str, cancelar: bool) -> Value {
        let ops = mutex(&self.operaciones_por_id);
        let Some(op) = ops.get(id) else { return json!({ "ok": false, "error": "Operación no encontrada" }) };
        if let Some(senal) = op.cancelar.as_ref().filter(|_| cancelar) {
            senal.send_replace(true);
        }
        op.estado_json(id)
    }

    fn expirar_resultados_operaciones(&self) {
        const RETENCION_RESULTADO: Duration = Duration::from_secs(600);
        const RETENCION_ID: Duration = Duration::from_secs(24 * 3600);
        mutex(&self.operaciones_por_id).retain(|_, op| {
            let Some((fin, resultado)) = op.salida.as_mut() else { return true };
            let edad = fin.elapsed();
            if edad >= RETENCION_RESULTADO {
                *resultado = None;
            }
            edad < RETENCION_ID
        });
    }

    pub fn sincronizar_hilos(&self, hilos: Vec<MetaHilo>, reemplazar: bool) -> usize {
        self.sincronizar_espacio(hilos, reemplazar, &Value::Null)
    }

    fn sincronizar_espacio(&self, mut hilos: Vec<MetaHilo>, reemplazar: bool, flujos: &Value) -> usize {
        let _io = mutex(&self.identidades_io);
        self.recuperar_retenciones_roles(&mut hilos, flujos);
        let mut aperturas = HashMap::new();
        let mut g = mutex(&self.hilos);
        let mut colas_cambiadas = false;
        let mut cambios_conv=Vec::new();
        let mut revocadas = HashSet::new();
        if reemplazar {
            let presentes: HashSet<String> = hilos.iter().map(|h| h.hilo_id.clone())
                .chain(g.values().filter(|m| m.creado_por_rust || self.gen_alojado(&m.hilo_id).is_some())
                    .map(|m| m.hilo_id.clone())).collect();
            if self.daemon_propietario {
                for (id,meta) in g.iter().filter(|(id,_)| !presentes.contains(id.as_str())) {
                    self.invalidar_cola(id);
                    cambios_conv.push((id.clone(),meta.conv_id.clone(),None));
                }
            }
            g.retain(|id, _| presentes.contains(id.as_str()));
        }
        for mut h in hilos.into_iter().filter(|h| !h.hilo_id.is_empty()) {
            if let Some(prev) = g.get(&h.hilo_id) {
                if h.modo_rama.is_none() && (prev.conv_id.is_empty() || h.conv_id.is_empty() || prev.conv_id == h.conv_id) {
                    h.modo_rama = prev.modo_rama.clone();
                }
                h.completar_vinculo(prev);
                if self.daemon_propietario && h.chat_id != prev.chat_id && prev.chat_id.is_some() {
                    revocadas.insert(h.hilo_id.clone());
                }

                if self.daemon_propietario && !h.conv_id.is_empty() && !h.session_id.is_empty()
                    && (prev.conv_id.is_empty() || prev.session_id.is_empty())
                    && (prev.conv_id.is_empty() || prev.conv_id == h.conv_id)
                    && (prev.session_id.is_empty() || prev.session_id == h.session_id)
                    && h.mismo_rol(prev)
                {
                    if let Some(gen) = mutex(&self.estado).sesiones.get(&h.hilo_id)
                        .filter(|s| s.alojada && s.chat_id == h.chat_id
                            && s.sesion_motor == h.session_id && s.meta.proveedor == h.proveedor
                            && (s.conv_espacio.is_empty() || s.conv_espacio == h.conv_id))
                        .and_then(|s| s.gen)
                    {
                        aperturas.insert(h.hilo_id.clone(), gen);
                    }
                }
                if self.daemon_propietario && !h.conv_id.is_empty() && prev.conv_id != h.conv_id {
                    if prev.conv_id.is_empty() {
                        self.adoptar_conversacion_cola(&h.hilo_id, &h.conv_id);
                    } else {
                        self.invalidar_cola(&h.hilo_id);
                        revocadas.insert(h.hilo_id.clone());
                    }
                    colas_cambiadas = true;
                    cambios_conv.push((h.hilo_id.clone(),prev.conv_id.clone(),Some(h.conv_id.clone())));
                }
                if !prev.modo_techo.is_empty() && (h.modo_techo.is_empty() || nivel_modo(&h.modo_techo) > nivel_modo(&prev.modo_techo)) {
                    h.modo_techo = prev.modo_techo.clone();
                }
            }
            g.insert(h.hilo_id.clone(), h);
        }
        if self.daemon_propietario { self.validar_colas_registradas(&g, reemplazar); }
        let total = g.len();
        let hilos = g.clone();
        {
            let mut estado = mutex(&self.estado);
            for (id, c) in &mut estado.sesiones {
                if let Some(m) = hilos.get(id) {
                    if c.alojada && !c.conv_espacio.is_empty() {
                        continue;
                    }
                    c.conv_espacio.clone_from(&m.conv_id);
                    if let Some(pregunta) = &mut c.turno.pregunta {
                        if !m.conv_id.is_empty() && (pregunta.conv_id.is_empty() || pregunta.conv_id == c.sesion_motor) {
                            pregunta.conv_id.clone_from(&m.conv_id);
                        }
                    }
                }
            }
        }
        drop(g);
        self.salas_alojadas.notificar_cambio_hilos();
        let registro = {
            let mut tokens = mutex(&self.tokens_hilo);
            let antes = tokens.len();
            tokens.retain(|id, _| !revocadas.contains(id) && (!reemplazar || hilos.contains_key(id)));
            if self.daemon_propietario {
                for i in tokens.values_mut() {
                    i.meta = hilos.get(&i.hilo_id).cloned();
                }
            }
            (antes != tokens.len() || !tokens.is_empty()).then(|| tokens.clone())
        };
        if registro.is_some_and(|r| self.persistir_identidades(&r).is_err()) {
            let _ = fs::remove_file(self.run_dir().join("hilos-identidad.v1"));
        }
        drop(_io);
        for (id, m) in &hilos {
            if !m.flujo_id.is_empty() {
                self.actualizar_pertenencia_flujo_hilo(id, m);
            }
        }
        for (h,a,n) in cambios_conv {
            let apertura = aperturas.contains_key(&h);
            if !apertura { self.fila_conversacion(&h,&a,n.as_deref()); }
            self.conversacion_claude(&h,&a,n.as_deref());
            self.conversacion_acp(&h,&a,n.as_deref());
            self.conversacion_codex(&h,&a,n.as_deref());

            if apertura { self.fila_conversacion(&h,&a,n.as_deref()); }
        }
        for (h, gen) in aperturas {
            if self.gen_alojado(&h) == Some(gen) && self.meta_hilo(&h).as_ref() == hilos.get(&h) {
                self.fila_avanzar(&h);
            }
        }
        if colas_cambiadas { let _ = self.guardar_colas(); }
        total
    }

    pub fn meta_hilo(&self, hilo_id: &str) -> Option<MetaHilo> {
        self.meta_hilo_dag(hilo_id).or_else(|| mutex(&self.hilos).get(hilo_id).cloned())
    }

    pub fn quitar_hilo(&self, hilo_id: &str) {
        let _io = mutex(&self.identidades_io);
        let anterior=mutex(&self.hilos).remove(hilo_id);
        self.olvidar_reglas(hilo_id);
        self.salas_alojadas.notificar_cambio_hilos();
        if self.daemon_propietario { self.invalidar_cola(hilo_id); }
        self.revocar_identidades(|id| id == hilo_id);
        drop(_io);
        if let Some(m)=anterior {
            self.fila_conversacion(hilo_id,&m.conv_id,None);
            self.conversacion_claude(hilo_id,&m.conv_id,None);
            self.conversacion_acp(hilo_id,&m.conv_id,None);
            self.conversacion_codex(hilo_id,&m.conv_id,None);
        }
    }

    pub fn hilos(&self) -> Vec<MetaHilo> {
        mutex(&self.hilos).values().cloned().collect()
    }

    fn hilos_para_busqueda(&self) -> Vec<MetaHilo> {
        let mut hilos = mutex(&self.hilos).clone();

        for motor in self.motores_alojados() {
            let (Some(hilo), Some(proveedor), Some(nativo)) = (
                motor["hiloId"].as_str(),
                motor["proveedor"].as_str(),
                motor["sesionMotor"].as_str().filter(|s| !s.is_empty()),
            ) else { continue };
            if let Some(meta) = hilos.get_mut(hilo).filter(|m| {
                m.chat_id.as_deref().zip(motor["chatId"].as_str())
                    .is_none_or(|(registrado, alojado)| registrado == alojado)
            }) {
                meta.proveedor = proveedor.to_owned();
                meta.session_id = nativo.to_owned();
            }
        }
        hilos.into_values().collect()
    }

    pub fn fijar_modo_techo(&self, hilo_id: &str, techo: &str) -> Result<MetaHilo, String> {
        self.fijar_modo_techo_con_modo(hilo_id, techo, false)
    }

    fn fijar_modo_techo_con_modo(&self, hilo_id: &str, techo: &str, actualizar_modo: bool) -> Result<MetaHilo, String> {
        validar_modo_techo(techo)?;
        let _io = mutex(&self.identidades_io);
        let mut nuevo = self.meta_hilo(hilo_id).ok_or_else(|| format!("Hilo desconocido «{hilo_id}»"))?;
        nuevo.modo_techo = techo.to_owned();
        if actualizar_modo || nivel_modo(&nuevo.modo) > nivel_modo(techo) {
            nuevo.modo = techo.to_owned();
        }
        let mut registro = mutex(&self.tokens_hilo).clone();
        if let Some(i) = registro.get_mut(hilo_id) {
            i.meta = Some(nuevo.clone());
            self.persistir_identidades(&registro)?;
            *mutex(&self.tokens_hilo) = registro;
        }
        mutex(&self.hilos).insert(hilo_id.to_owned(), nuevo.clone());

        self.cambiar_regla_de_modo(&nuevo, actualizar_modo);
        Ok(nuevo)
    }

    pub fn autorizar_mcp(&self, accion: &str, datos: &Value, hilo_id: Option<&str>, hay_corrida_http_viva: bool) -> Result<(), String> {
        let meta = match hilo_id {
            Some(h) => Some(self.meta_hilo(h).ok_or_else(|| format!("[Seguridad] Hilo «{h}» no registrado en el daemon."))?),
            None => None,
        };
        let r = autorizar_accion_mcp(accion, datos, meta.as_ref(), hay_corrida_http_viva);
        if let Err(e) = &r {
            super::bitacora::seguridad(
                "warn",
                "daemon",
                "mcp_accion_denegada",
                hilo_id.unwrap_or("anonimo"),
                "rechazado",
                json!({ "accion": accion, "motivo": e }),
            );
        }
        r
    }

    pub fn registrar_permiso(&self, p: PermisoPendiente) -> DecisionPermiso {
        let meta = self.meta_hilo(&p.hilo);
        self.permisos.registrar(p, meta.as_ref())
    }

    pub fn responder_permiso_agente(&self, id: &str, respondedor_hilo: &str, permitir: bool) -> Result<PermisoPendiente, String> {
        let meta = self.meta_hilo(respondedor_hilo).ok_or_else(|| format!("[Seguridad] Hilo «{respondedor_hilo}» no registrado."))?;
        self.permisos.responder(id, &meta, permitir)
    }

    fn reclamar_hilo(&self, req: &Value) -> Value {
        self.reclamar_hilo_con_continuidad(req, false)
    }

    fn reservar_arranque_alojado(
        &self, hilo: &str, proveedor: &str, gen: u64, cwd: &str, conv_id: String, chat: Option<&Value>,
    ) -> Result<(), String> {
        let chat_id = if let Some(chat) = chat {
            let id = chat.as_str().ok_or("chatId inválido")?;
            validar_chat_id(id)?;
            let otros: Vec<_> = mutex(&self.estado).sesiones.iter()
                .filter(|(h, c)| h.as_str() != hilo && c.chat_id.as_deref() == Some(id))
                .filter_map(|(h, c)| c.gen.map(|gen| (h.clone(), gen)))
                .collect();
            if otros.iter().any(|(h, gen)| self.gen_alojado(h) == Some(*gen)) {
                return Err("chatId ya está alojado en otro hilo".into());
            }
            Some(id.to_owned())
        } else {
            None
        };
        let r = self.reclamar_hilo_con_continuidad(
            &json!({"hiloId":hilo,"motor":proveedor,"pid":std::process::id(),"generacion":gen}),
            true,
        );
        if r["ok"] != true {
            return Err(r["error"].as_str().unwrap_or("El daemon rechazó la reserva").to_owned());
        }
        let mut estado = mutex(&self.estado);
        let mut cont = ContenedorSesion::nueva(hilo, proveedor, cwd);
        if let Some(anterior) = estado.sesiones.get(hilo) {
            cont.meta.titulo.clone_from(&anterior.meta.titulo);
            cont.meta.ultimo_seq = anterior.meta.ultimo_seq;
        }
        cont.gen = Some(gen);
        cont.alojada = true;
        if CONTINUIDAD {
            if let Some(chat) = chat_id.as_deref() {
                *mutex(&self.tareas.altas).entry(chat.to_owned()).or_default() += 1;
            }
        }
        cont.chat_id = chat_id;
        cont.conv_espacio = conv_id;
        estado.sesiones.insert(hilo.to_owned(), cont);
        drop(estado);
        if self.meta_hilo(hilo).is_some_and(|m| !m.flujo_id.trim().is_empty()) {
            self.registrar_apertura_observacion_tokens(ahora_ms());
        }
        Ok(())
    }

    fn verificar_vinculo_motor(&self, req: &Value) -> Result<Option<u64>, String> {
        if req["vinculo"].is_null() {
            return Ok(None);
        }
        let vinculo = VinculoMotor::deserialize(&req["vinculo"])
            .map_err(|_| "VINCULO_CAMBIADO: vínculo de motor inválido")?;
        let hilo = req["hiloId"].as_str().unwrap_or("");
        if self.gen_alojado(hilo) == Some(vinculo.gen)
            && mutex(&self.estado).sesiones.get(hilo).is_some_and(|s| {
                s.gen == Some(vinculo.gen) && s.chat_id.as_deref() == Some(vinculo.chat_id.as_str())
                    && vinculo.sesion_motor.as_ref().is_none_or(|id| id == &s.sesion_motor)
                    && s.estado_alojada() != "inactivo"
            })
        {
            Ok(Some(vinculo.gen))
        } else {
            Err("VINCULO_CAMBIADO: el motor del chat cambió o dejó de estar vivo".into())
        }
    }

    fn reclamar_hilo_con_continuidad(&self, req: &Value, interno: bool) -> Value {
        let hilo = req["hiloId"].as_str().unwrap_or("").trim();
        let motor = req["motor"].as_str().unwrap_or("").trim();
        let pid = req["pid"].as_u64().filter(|p| (1..=i32::MAX as u64).contains(p)).map(|p| p as u32);
        let (Some(pid), Some(generacion)) = (pid, req["generacion"].as_u64()) else {
            return json!({ "ok": false, "error": "Se requieren pid y generación válidos" });
        };
        if hilo.is_empty() || motor.is_empty() {
            return json!({ "ok": false, "error": "Se requieren hiloId y motor" });
        }
        let _io = mutex(&self.identidades_io);
        if !(if interno { self.motor_puede_trabajar(hilo) } else { !self.esta_bloqueado() }) {
            return json!({ "ok": false, "error": "DAEMON_LOCKED" });
        }
        let actual = mutex(&self.propietarios_hilo).get(hilo).cloned();
        if let Some(actual) = actual.filter(|p| p.vive()) {
            if actual.motor == motor && actual.pid == pid && actual.generacion == generacion {
                return json!({ "ok": true, "propietario": actual });
            }
            if (self.daemon_propietario && actual.pid != pid)
                || actual.motor != motor || actual.generacion >= generacion
            {
                return json!({ "ok": false, "error": "un hilo = un motor: el propietario sigue vivo", "propietario": actual });
            }
        }
        let Some(inicio_proceso) = ffi::inicio_proceso(pid) else {
            return json!({ "ok": false, "error": "No se pudo identificar el proceso que reclama el hilo" });
        };
        let propietario = PropietarioHilo { motor: motor.to_owned(), pid, generacion, inicio_proceso };
        mutex(&self.propietarios_hilo).insert(hilo.to_owned(), propietario.clone());
        self.revocar_identidades(|id| id == hilo);
        json!({ "ok": true, "propietario": propietario })
    }

    fn liberar_hilo(&self, hilo: &str, generacion: Option<u64>, pid: Option<u64>, forzar: bool, pid_par: Option<u32>) -> Value {
        let io = mutex(&self.identidades_io);
        let mut propietarios = mutex(&self.propietarios_hilo);
        let Some(actual) = propietarios.get(hilo) else {
            return json!({ "ok": true, "liberado": false });
        };
        if forzar {
            if pid_par != Some(actual.pid) {
                return json!({ "ok": false, "error": "Sólo el proceso propietario puede forzar la liberación" });
            }
        } else if Some(actual.generacion) != generacion || pid.is_some_and(|p| p != u64::from(actual.pid)) {
            return json!({ "ok": false, "error": "La generación o el proceso propietario del hilo cambió" });
        }
        let gen = actual.generacion;
        propietarios.remove(hilo);
        drop(propietarios);
        self.revocar_identidades(|id| id == hilo);
        drop(io);
        self.observar_baja(hilo, gen);
        self.liberar_preparacion_propietario(hilo, gen);
        json!({ "ok": true, "liberado": true })
    }

    fn propietario(&self, hilo: &str) -> Value {
        let _io = mutex(&self.identidades_io);
        let actual = mutex(&self.propietarios_hilo).get(hilo).cloned();
        if actual.as_ref().is_some_and(|p| !p.vive()) {
            mutex(&self.propietarios_hilo).remove(hilo);
            self.revocar_identidades(|id| id == hilo);
            return json!({"ok":true,"propietario":null});
        }
        json!({ "ok": true, "propietario": actual })
    }

    fn publicar_evento_motor(&self, hilo: &str, gen: u64, evento_id: &str, ev: &Value) -> Value {
        self.publicar_evento_motor_con_origen(hilo, gen, evento_id, ev, false)
    }

    fn publicar_evento_motor_con_origen(&self, hilo: &str, gen: u64, evento_id: &str, ev: &Value, alojado: bool) -> Value {
        self.procesar_evento_motor(hilo, gen, evento_id, ev, alojado, None)
    }

    fn conciliar_cierres(&self) {
        let pendientes: Vec<_> = mutex(&self.estado).sesiones.iter().filter_map(|(h, s)| {
            let c = s.turno.cierre.as_ref()?;
            (!s.turno.confirmando).then(|| (h.clone(), c.clone()))
        }).collect();
        for (h, c) in pendientes {
            self.procesar_evento_motor(&h, c.gen, &c.id, &c.ev, c.alojado, Some(&c));
        }
    }

    fn procesar_evento_motor(&self, hilo: &str, gen: u64, evento_id: &str, ev: &Value, alojado: bool,
        reintento: Option<&Arc<CierrePendiente>>) -> Value {
        let Some(tipo) = ev["tipo"].as_str().filter(|s| !s.is_empty() && *s != "turno_fin") else {
            return json!({ "ok": false, "error": "Tipo de evento de motor inválido" });
        };
        if self.daemon_propietario && matches!(tipo, "permiso" | "permiso_cancelado") {
            let req = json!({"hiloId":hilo,"gen":gen,"requestId":ev["request_id"],"herramienta":ev["nombre"],
                "entrada":ev["entrada"], "descripcion":ev["descripcion"].as_str().unwrap_or(""),
                "razon":ev["razon"],"interaccion":ev["interaccion"].as_bool().unwrap_or(false),"sugerencias":ev["sugerencias"],"eventoId":evento_id});
            let accion = if tipo == "permiso" { "permiso_solicitar" } else { "permiso_cancelar" };
            return self.permiso_accion(accion, &req, None);
        }
        if hilo.trim().is_empty() || evento_id.trim().is_empty() {
            return json!({ "ok": false, "error": "Se requieren hilo y eventoId" });
        }
        let meta = self.meta_hilo(hilo);
        let mut g = mutex(&self.estado);
        if g.bloqueado && g.politica_bloqueo == "cierre_hermetico" {
            return json!({ "ok": false, "error": "DAEMON_HERMETIC_LOCK" });
        }
        if g.bloqueado && !g.sesiones.contains_key(hilo) && !(alojado && self.motor_interno_permitido(&g, hilo)) {
            return json!({ "ok": false, "error": "DAEMON_LOCKED: Sesión no autorizada antes del bloqueo" });
        }
        if reintento.is_some_and(|c| !g.sesiones.get(hilo).and_then(|s| s.turno.cierre.as_ref())
            .is_some_and(|actual| Arc::ptr_eq(actual, c))) {
            return json!({"ok":false,"error":"Cierre ya retirado"});
        }
        let cont = g.sesiones.entry(hilo.to_owned()).or_insert_with(|| {
            let (prov, cwd) = meta.as_ref().map_or(("claude", ""), |m| (m.proveedor.as_str(), m.cwd.as_str()));
            ContenedorSesion::nueva(hilo, prov, cwd)
        });
        if cont.chat_id.is_some() && cont.gen != Some(gen) {
            return json!({ "ok": false, "error": "La generación del motor cambió" });
        }
        if tipo == "turno" && ev["compactacionManual"].as_str().is_some_and(|id|
            cont.gen != Some(gen) || cont.turno.compactacion_manual.as_deref() != Some(id)) {
            return json!({"ok":true, "duplicado":true, "seq":cont.meta.ultimo_seq});
        }
        let pendiente = cont.turno.cierre.clone();
        if let Some(c) = &pendiente {
            if tipo == "terminado" && c.ev["tipo"] == "turno" && gen == c.gen && alojado == c.alojado {
                cont.turno.salida_pendiente.get_or_insert_with(|| (evento_id.into(), ev.clone()));
                return json!({"ok":false,"error":"Cierre de turno pendiente de confirmar"});
            }
            if cont.turno.confirmando || c.gen != gen || c.id != evento_id || c.ev != *ev || c.alojado != alojado
                || cont.gen != Some(gen) || c.chat.as_ref() != cont.chat_id.as_ref().or_else(|| meta.as_ref()?.chat_id.as_ref())
                || c.sesion != cont.sesion_motor
                || c.turno.as_ref() != cont.turno.pregunta.as_ref().map(|p| &p.turno_id)
            {
                return json!({"ok":false,"error":"Cierre de turno pendiente de confirmar"});
            }
        } else if cont.evento_repetido(gen, evento_id) {
            return json!({ "ok": true, "duplicado": true, "seq": cont.meta.ultimo_seq });
        }
        if cont.gen != Some(gen) {
            cont.gen = Some(gen);
            cont.turno = TurnoMotor::default();
            cont.sesion_motor.clear();
        }

        if alojado && cont.turno.texto.is_empty() && cont.turno.herramientas.is_empty()
            && ((tipo == "turno" && ev["ok"] == true) || tipo == "herramienta"
                || (tipo == "texto" && ev["delta"].as_str().is_some_and(|t| !t.is_empty()))) {
            if let Some(q) = &cont.turno.pregunta {
                self.consulta_con_respuesta(hilo, gen, &q.turno_id);
            }
        }
        let mut payload = json!({ "gen": gen, "ev": ev, "eventoId": evento_id });
        if !alojado {
            if let Some(datos)=payload["ev"].as_object_mut(){datos.remove("claveOperativa");}
        }
        if alojado && !self.es_hilo_dag(hilo) { payload["alojado"] = json!(true); }
        if tipo == "compactado" {
            if payload["ev"]["latencia_ms"].is_null() {
                if let Some(desde) = cont.turno.compactando_desde {
                    payload["ev"]["latencia_ms"] = json!(ahora_ms().saturating_sub(desde));
                }
            }
            if let Some(id) = cont.turno.pregunta.as_ref().map(|p| &p.turno_id).or(cont.turno.compactacion_manual.as_ref()) {
                payload["turnoId"] = json!(id);
            }
        }
        let cierre = self.daemon_propietario && matches!(tipo, "turno" | "terminado");
        let error_motor = tipo == "terminado" || ev["ok"] == false;
        let cuota = ev["motivo"] == "cuota";
        let mut destino = cierre.then(|| self.destino_cierre(hilo, gen));
        let mut fin_consulta = None;
        if tipo == "turno" && pendiente.is_none() {
            if cont.turno.texto.is_empty() {
                if let Some(texto) = ev["texto"].as_str() {
                    cont.turno.agregar_texto(texto);
                }
            }

            if alojado {
                self.guardar_avance_alojado(cont, gen, tipo, ev["ok"] == true);
            }
        }
        if cierre && (pendiente.is_some() || self.diario().is_some()) {
            let primero = pendiente.is_none();
            let c = pendiente.unwrap_or_else(|| Arc::new(CierrePendiente {
                sin_efectos: tipo=="turno" && cont.turno.herramientas.is_empty()
                    && cont.turno.intervenciones.is_empty() && cont.turno.texto.is_empty()
                    && cont.turno.compactacion_manual.is_none(),
                senal_operativa: Default::default(),
                id: evento_id.into(), gen, ev: ev.clone(), alojado,
                turno: cont.turno.pregunta.as_ref().map(|p| p.turno_id.clone()),
                chat: cont.chat_id.clone().or_else(|| meta.as_ref()?.chat_id.clone()),
                conv: if cont.alojada { cont.conv_espacio.clone() }
                    else { meta.as_ref().map(|m| m.conv_id.clone()).unwrap_or_default() },
                sesion: cont.sesion_motor.clone(), tarea: Default::default(),
                destino: destino.clone().unwrap_or_default(),
            }));
            let texto = if tipo == "turno" { cont.turno.texto.clone() } else { String::new() };
            cont.turno.cierre = Some(c.clone());
            cont.turno.confirmando = true;
            cont.meta.estado = "trabajando".into();
            destino = Some(c.destino.clone());
            drop(g);
            let resultado = self.fila_cierre_turno(hilo, &texto, error_motor, cuota, c.clone());
            g = mutex(&self.estado);
            let Some(actual) = g.sesiones.get_mut(hilo).filter(|s| s.gen == Some(gen)
                && s.turno.cierre.as_ref().is_some_and(|a| Arc::ptr_eq(a, &c))) else {
                return json!({"ok":false,"error":"El turno cambió durante el cierre"});
            };
            actual.turno.confirmando = false;
            if c.sesion != actual.sesion_motor || c.turno.as_ref() != actual.turno.pregunta.as_ref().map(|p| &p.turno_id)
                || c.chat.as_ref() != actual.chat_id.as_ref().or_else(|| meta.as_ref()?.chat_id.as_ref()) {
                return json!({"ok":false,"error":"El dueño cambió durante el cierre"});
            }
            if let Ok(fin) = resultado {
                let marca=c.senal_operativa.load(Ordering::Relaxed);
                actual.turno.observacion.cancelada=marca==1;
                actual.turno.observacion.cuota=matches!(marca,2|3);
                if marca==3 {payload["ev"]["relevoCuota"]=json!(c.turno);}
                fin_consulta = fin;
                actual.turno.cierre = None;
            } else {
                if primero {
                    let aviso = json!({"gen":gen,"alojado":alojado,"ev":{"tipo":"aviso","nivel":"error",
                        "texto":"No se confirmó el cierre del turno. Se volverá a guardar sin repetir el envío."}});
                    actual.meta.ultimo_seq = self.bus.publicar(&format!("hilo:{hilo}"), "hilo", aviso);
                }
                return json!({"ok":false,"error":"Cierre de turno pendiente de confirmar"});
            }
        }
        let cont = g.sesiones.get_mut(hilo).expect("sesión comprobada bajo el cerrojo");
        if let Some(op) = &self.operativa {
            observacion::aceptado(self, op, cont, meta.as_ref(), hilo, gen, tipo, ev);
        }
        let captura_recursos = (tipo == "turno").then(|| (
            cont.turno.pregunta.as_ref().map(|p| p.turno_id.clone()),
            cont.chat_id.clone().or_else(|| meta.as_ref().and_then(|m| m.chat_id.clone())),
            cont.meta.proveedor.clone(),
        ));
        let salida = cont.turno.salida_pendiente.take();
        let tipo_bus = match tipo {
            "compactando" => {
                if ev["activo"] == true {
                    let desde = *cont.turno.compactando_desde.get_or_insert_with(ahora_ms);
                    payload["ev"]["desde"] = json!(desde);
                    if alojado && cont.turno.pregunta.is_none() {
                        if let Some(id) = ev["compactacionManual"].as_str() {
                            cont.turno.compactacion_manual = Some(id.to_owned());
                        }
                        if let Some(id) = &cont.turno.compactacion_manual {
                            payload["ev"]["compactacionManual"] = json!(id);
                        }
                    }
                    cont.meta.estado = "trabajando".into();
                } else {
                    cont.turno.compactando_desde = None;
                }
                "hilo"
            }
            "compactado" => {
                cont.turno.compactando_desde = None;
                "hilo"
            }
            "turno" => {
                cont.meta.estado = "activo".into();

                if let Some(id) = &cont.turno.compactacion_manual {
                    payload["ev"]["compactacionManual"] = json!(id);
                }

                let herramientas = &cont.turno.herramientas;
                payload["ev"]["herramientas"] = json!(herramientas.len());
                let bytes = herramientas.iter().try_fold(0u64, |suma, h| {
                    h["resultado"]["texto"].as_str().map(|t| suma.saturating_add(t.len() as u64))
                });
                payload["ev"]["bytes_salida"] = json!(bytes);
                cont.fin_rol = Some(Instant::now());
                payload["turno"] = json!(std::mem::take(&mut cont.turno));
                "turno_fin"
            }
            "terminado" => {
                cont.meta.estado = "terminado".into();
                cont.meta.pid_hijo = None;
                cont.turno.pregunta = None;
                cont.turno.compactando_desde = None;
                cont.turno.compactacion_manual = None;
                cont.turno.intervenciones.clear();
                cont.turno.orden.retain(|paso| !matches!(paso, PasoTurno::Intervencion(_)));
                "terminado"
            }
            "iniciado" => {
                cont.meta.estado = "activo".into();
                if alojado {
                    if let Some(id) = ev["session_id"].as_str().filter(|s| !s.is_empty()) {
                        cont.sesion_motor = id.into();
                        if let Some(pregunta) = &mut cont.turno.pregunta {
                            if pregunta.conv_id.is_empty() {
                                pregunta.conv_id = cont.sesion_motor.clone();
                            }
                        }
                    }
                }
                "hilo"
            }
            "texto" => {
                if let Some(delta) = ev["delta"].as_str() {
                    cont.turno.agregar_texto(delta);
                    cont.meta.estado = "trabajando".into();
                }
                "hilo"
            }
            _ => {
                if tipo == "texto_inicio" { cont.turno.nuevo_bloque = true; }
                cont.turno.registrar_herramienta(ev);
                if matches!(tipo, "pensando" | "herramienta" | "texto_inicio") {
                    cont.meta.estado = "trabajando".into();
                }
                "hilo"
            }
        };
        if alojado && matches!(tipo, "texto" | "herramienta" | "resultado_herramienta") {
            self.guardar_avance_alojado(cont, gen, tipo, false);
        }
        let respuesta = payload["turno"]["texto"].as_str().unwrap_or("").to_owned();
        let seq = self.bus.publicar(&format!("hilo:{hilo}"), tipo_bus, payload);
        cont.meta.ultimo_seq = seq;
        if let Some((id, evento)) = salida {
            if !cont.evento_repetido(gen, &id) {
                let aviso = json!({"gen":gen,"ev":evento,"eventoId":id,"alojado":alojado});
                cont.meta.ultimo_seq = self.bus.publicar(&format!("hilo:{hilo}"), "terminado", aviso);
                cont.meta.estado = "terminado".into();
                cont.meta.pid_hijo = None;
            }
        }
        if tipo == "terminado" || cont.meta.estado == "terminado" { self.observar_baja(hilo,gen); }
        let ts_actualizado = ahora_ms();
        cont.meta.actualizado_ms = ts_actualizado;
        g.ultimo_activo_en = Instant::now();
        drop(g);
        if let Some((turno_id, chat_id, prov_fabrica)) = captura_recursos {
            self.capturar_cierre_turno_flujo(
                hilo,
                gen,
                evento_id,
                turno_id.as_deref(),
                chat_id.as_deref(),
                &prov_fabrica,
                ev,
                ts_actualizado,
            );
        }
        if let Some(destino) = destino {
            self.cancelar_permisos_del_turno(hilo, gen);
            if let Some(fin) = fin_consulta { self.aplicar_fin_consulta(fin); }
            self.proyectar_cierre_orquestado(hilo, destino, &respuesta, error_motor);
        }
        json!({ "ok": true, "duplicado": false, "seq": seq })
    }

    fn publicar_aviso_motor(&self, hilo: &str, payload: Value) {
        let mut g = mutex(&self.estado);
        if let Some(cont) = g.sesiones.get_mut(hilo) {
            cont.meta.ultimo_seq = self.bus.publicar(&format!("hilo:{hilo}"), "daemon_watchdog", payload);
        }
    }

    fn ejecutar_ganchos_cierre(&self) -> usize {
        let ganchos: Vec<GanchoCierre> = mutex(&self.ganchos_cierre).clone();
        for g in &ganchos {
            g();
        }
        ganchos.len()
    }

    pub fn bloquear(&self, politica: &str) -> Value {
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        let pol = if politica == "cierre_hermetico" || self.hay_cierre_pendiente() { "cierre_hermetico" } else { "continuidad_segura" };
        let io = mutex(&self.permisos_io);
        let continuidad = {
            let mut g = mutex(&self.estado);
            g.bloqueado = true;
            g.politica_bloqueo = pol.to_owned();
            g.bloqueado_desde = Some(Instant::now());
            if pol == "cierre_hermetico" {
                g.dek = None;
                for s in g.sesiones.values_mut() {
                    if s.meta.estado == "trabajando" {
                        s.meta.estado = "pausado_por_bloqueo".into();
                    }
                }
            }
            g.sesiones_trabajando()
        };
        if pol == "cierre_hermetico" {
            self.cancelar_dags();
            self.cerrar_cola_pasantes();
            self.salas_alojadas.cerrar_todo();
            self.descartar_llaves_diario();
            if self.daemon_propietario {
                self.cancelar_permisos_hermetico();
                self.cancelar_orquestacion_hermetica();
                self.revocar_arranques();
                self.borrar_permisos_cifrados();
            }
        }
        drop(io);
        let mut cerrados = 0;
        if pol == "cierre_hermetico" {
            if self.daemon_propietario {
                let _io = mutex(&self.identidades_io);
                self.revocar_identidades(|_| true);
            }
            self.watchdog.bloquear_relanzamientos();
            self.cerrar_claudes_alojados(true);
            self.cerrar_codices_alojados();
            self.cerrar_acp_alojados();
            self.pty.cerrar_todo();
            cerrados = self.ejecutar_ganchos_cierre();
            self.terminar_procesos_registrados();
            self.cerrar_diario();
        }
        json!({ "ok": true, "bloqueado": true, "politica": pol, "sesionesEnContinuidad": continuidad, "ganchosCierre": cerrados })
    }

    fn terminar_procesos_registrados(&self) -> usize {
        let grupos: Vec<(String, u32)> = mutex(&self.procesos).drain().map(|(id, p)| (id, p.pgid)).collect();
        for (_, pgid) in &grupos {
            let _ = super::confinamiento::killpg_grupo(*pgid, libc::SIGTERM);
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(1500) && grupos.iter().any(|(_, g)| ffi::grupo_existe(*g as i32)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        for (_, pgid) in &grupos {
            if ffi::grupo_existe(*pgid as i32) {
                let _ = super::confinamiento::killpg_grupo(*pgid, libc::SIGKILL);
            }
        }
        grupos.len()
    }

    pub fn apagar_todo(&self) -> Value {
        {
            let _ciclo = mutex(&self.tareas.ciclo_boveda);
            let bloqueado = {
                let mut g = mutex(&self.estado);
                let bloqueado = g.bloqueado;
                g.apagando = true;
                g.bloqueado = true;
                bloqueado
            };
            if let Some(d) = self.diario() {
                if let Err(e) = d.escribir(|w| w.transaccion(|t| t.registrar_apagado_explicito())) {
                    let mut g = mutex(&self.estado);
                    g.apagando = false;
                    g.bloqueado = bloqueado;
                    return json!({"ok":false,"error":e});
                }
            }
            self.cancelar_dags();
            self.cerrar_cola_pasantes();
            self.salas_alojadas.cerrar_todo();
            mutex(&self.estado).dek = None;
            self.pty.cerrar_todo();
        }
        self.watchdog.bloquear_relanzamientos();
        self.cerrar_claudes_alojados(true);
        self.cerrar_codices_alojados();
        self.cerrar_acp_alojados();
        let ganchos = self.ejecutar_ganchos_cierre();
        let procesos = self.terminar_procesos_registrados();
        let run = self.run_dir();

        for f in ["daemon.sock", "daemon.pid", "gui.token"] {
            let _ = fs::remove_file(run.join(f));
        }
        let ctrl = self.base.join("control.json");
        let es_propio = fs::read_to_string(&ctrl)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v["pid"].as_u64() == Some(std::process::id() as u64));
        if es_propio {
            let _ = fs::remove_file(&ctrl);
        }
        super::bitacora::seguridad("warn", "daemon", "daemon_apagar_todo", "usuario", "aplicado", json!({ "ganchos": ganchos, "procesos": procesos }));
        self.detener.store(true, Ordering::SeqCst);
        json!({ "ok": true, "apagando": true, "ganchosCierre": ganchos, "gruposTerminados": procesos })
    }

    fn hidratar(&self, desde_seqs: &HashMap<String, u64>, solo_cursores: bool) -> Value {
        let propietarios = mutex(&self.propietarios_hilo).clone();
        let mut motores = self.registros_motores_alojados();
        let (sesiones, agentes, trabajando) = {
            let g = mutex(&self.estado);
            Self::anotar_identidad_motores(&mut motores, &g);
            let sesiones: Vec<Value> = g.sesiones.values().map(|c| {
                let estado = if !self.daemon_propietario {
                    &c.meta.estado
                } else if let Some(p) = propietarios.get(&c.meta.sesion_id).filter(|p| p.vive()) {
                    if c.alojada && p.es_dueño_alojado(c) { c.estado_alojada() } else { &c.meta.estado }
                } else {
                    "inactivo"
                };
                c.sesion_json(estado)
            }).collect();
            let (agentes, trabajando) = Self::contar_alojados(&g, &propietarios);
            (sesiones, agentes, trabajando)
        };
        let terminales = self.terminales();
        let flujos = self.flujos_en_curso();
        let mut foto = json!({
            "ok": true,
            "daemonPid": std::process::id(),
            "relevosPorChat": CONTINUIDAD && self.daemon_propietario,
            "entregaDurable": cfg!(feature = "entrega-durable") && self.daemon_propietario,
            "sesiones": sesiones,
            "hilos": self.hilos(),
            "claudeAlojados": self.claude_alojado.hilos(),
            "motoresAlojados": motores,
            "terminales": terminales,
            "flujosEnCurso": flujos,
            "actividad": self.actividad_de(agentes, trabajando, &terminales, &flujos),
            "colasPasantes": if self.daemon_propietario { self.colas_pasantes_hidratacion() }
                else { self.proveedor("colasPasantes") },
            "permisosPendientes": self.permisos.listar(),
            "permisos": if self.daemon_propietario { self.permisos_vivos() } else { Vec::new() },
            "consultas": if self.daemon_propietario { self.consultas_abiertas() } else { Vec::new() },
            "watchdog": self.watchdog.resumen(),
            "procesos": self.procesos_registrados(),
            "eventosPerdidos": self.bus.leer_canales(desde_seqs, solo_cursores),
        });
        if let Some(d)=self.diario() {
            match d.foto(None) {
                Ok(durable) => for k in ["diario","tareas","notas","presion"] { foto[k]=durable[k].clone(); },
                Err(e) => return json!({"ok":false,"error":e}),
            }
            if self.diario_ilegible() { foto["diario"]["ilegible"] = json!(true); }
        }
        foto
    }

    pub fn conteo_actividad(&self) -> Value {
        let propietarios = mutex(&self.propietarios_hilo).clone();
        let (agentes, trabajando) = Self::contar_alojados(&mutex(&self.estado), &propietarios);
        self.actividad_de(agentes, trabajando, &self.terminales(), &self.flujos_en_curso())
    }

    fn estado_resumen_mcp(&self) -> Value {
        let mut resumen = self.conteo_actividad();
        let g = mutex(&self.estado);
        resumen["ok"] = json!(true);
        resumen["pid"] = json!(std::process::id());
        resumen["uptimeSegs"] = json!(ahora_ms().saturating_sub(g.iniciado_ms) / 1000);
        resumen["bloqueado"] = json!(g.bloqueado);
        drop(g);
        resumen["permisosPendientes"] = json!(mutex(&self.permisos.pendientes).len());
        resumen
    }

    fn contar_alojados(g: &EstadoDaemon, propietarios: &HashMap<String, PropietarioHilo>) -> (usize, usize) {
        g.sesiones.values().filter(|c| {
            c.alojada && propietarios.get(&c.meta.sesion_id).is_some_and(|p| p.es_dueño_alojado(c) && p.vive())
        }).fold((0, 0), |(vivos, trabajando), c| {
            match c.estado_alojada() {
                "trabajando" => (vivos + 1, trabajando + 1),
                "activo" => (vivos + 1, trabajando),
                _ => (vivos, trabajando),
            }
        })
    }

    fn actividad_de(&self, agentes: usize, trabajando: usize, terminales: &Value, flujos: &Value) -> Value {
        json!({
            "agentesVivos": agentes,
            "sesionesActivas": trabajando,
            "terminalesVivas": if self.daemon_propietario {
                terminales.as_array().into_iter().flatten().filter(|pty| pty["vivo"] == true).count()
            } else { terminales.as_array().map_or(0, Vec::len) },
            "flujosEnCurso": flujos.as_array().map_or(0, Vec::len),
            "salasPublicadas": self.salas_alojadas.cantidad_publicas(),
            "enDaemon": self.daemon_propietario,
        })
    }

    fn terminales(&self) -> Value {
        if self.daemon_propietario { self.pty.listar() } else { self.proveedor("terminales") }
    }

    fn flujos_en_curso(&self) -> Value {
        let mut flujos = self.proveedor("flujosEnCurso").as_array().cloned().unwrap_or_default();
        flujos.extend(self.corridas_dag_en_curso());
        json!(flujos)
    }
}

pub fn ejecutar_proceso_daemon() -> i32 {
    let _ = ffi::setsid_tolerante();
    ffi::iniciar_actividad_anti_app_nap("indeev-coded mantiene vivos agentes, terminales y flujos con la GUI cerrada");
    let soporte_dir = sistema::soporte();
    super::bitacora::instalar_global(super::bitacora::MotorBitacora::nuevo());
    let auth = super::auth::MotorAuth::nuevo();
    let mut opciones = OpcionesDaemon::con_fuente(FuenteBloqueo::Auth(auth.clone()));
    opciones.configurar = Some(Arc::new(move |n| instalar_auto_bloqueo_daemon(n, auth.clone())));
    let detener = Arc::new(AtomicBool::new(false));
    let det_srv = detener.clone();
    let hilo = std::thread::spawn(move || correr_servidor_daemon_con(&soporte_dir, opciones, Some(det_srv)));

    ffi::correr_run_loop_mientras(|| !detener.load(Ordering::SeqCst) && !hilo.is_finished());
    match hilo.join() {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            eprintln!("indeev-coded: {e}");
            1
        }
        Err(_) => 1,
    }
}

fn comprobar_inactividad(n: &NucleoDaemon, auth: &super::auth::MotorAuth, ultima_gui: &mut Instant) {
    if n.esta_bloqueado() { return; }
    let Ok((politica, plazo)) = auth.bloqueo_daemon() else {
        n.bloquear("cierre_hermetico");
        return;
    };
    if n.receptor_pid().is_some() {
        *ultima_gui = Instant::now();
        return;
    }
    let Some(plazo) = plazo else { return; };
    let vence = {
        let g = mutex(&n.estado);
        !g.bloqueado && !g.apagando && g.ultimo_activo_en.max(*ultima_gui).elapsed() >= plazo
    };
    if vence { n.bloquear(&politica); }
}

fn instalar_auto_bloqueo_daemon(nucleo: &Arc<NucleoDaemon>, auth: Arc<super::auth::MotorAuth>) {
    #[cfg(target_os = "macos")]
    {
        let n = nucleo.clone();
        let preferencias = auth.clone();
        mac_sleep::instalar_observador_reposo(move || {
            let politica = preferencias.bloqueo_daemon().map(|p| p.0)
                .unwrap_or_else(|_| "cierre_hermetico".into());
            n.bloquear(&politica);
        });
    }
    let n = Arc::downgrade(nucleo);
    std::thread::spawn(move || {
        let mut ultima_gui = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let Some(n) = n.upgrade() else { return };
            if n.detener.load(Ordering::SeqCst) { return; }
            comprobar_inactividad(&n, &auth, &mut ultima_gui);
        }
    });
}

pub fn ejecutar_lanzador_mcp(args:&[String]) -> i32 {
    match arranque::ejecutar_lanzador(args) {
        Ok(()) => 0,
        Err(e) => { eprintln!("{e}"); 1 }
    }
}

pub fn correr_servidor_daemon_en(base_dir: &Path, detener_externo: Option<Arc<AtomicBool>>) -> Result<(), String> {
    correr_servidor_daemon_con(base_dir, OpcionesDaemon::con_fuente(FuenteBloqueo::MetaEn(base_dir.to_path_buf())), detener_externo)
}

pub fn correr_servidor_daemon_con(
    base_dir: &Path,
    opciones: OpcionesDaemon,
    detener_externo: Option<Arc<AtomicBool>>,
) -> Result<(), String> {
    let run_dir = carpeta_run_privada(base_dir)?;
    let lock_path = run_dir.join("daemon.lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("No se pudo abrir daemon.lock: {e}"))?;
    let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));
    let Some(_cerrojo) = ffi::CerrojoDaemon::intentar(lock)? else {
        return Ok(());
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("indeev-coded")
        .enable_all()
        .build()
        .map_err(|e| format!("No se pudo crear el runtime Tokio del daemon: {e}"))?;
    let detener = detener_externo.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let r = rt.block_on(servir(base_dir, run_dir, opciones, detener));
    rt.shutdown_timeout(Duration::from_secs(2));
    r
}

async fn abrir_gestor(nucleo: &Arc<NucleoDaemon>) -> Result<tokio::task::JoinHandle<()>, String> {
    let ruta = nucleo.run_dir().join("gestor.json");
    let anterior: Value = fs::read(&ruta).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let puerto = anterior["puerto"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", puerto)).await {
        Ok(l) => l,
        Err(e) if puerto != 0 && e.kind() == std::io::ErrorKind::AddrInUse => {
            tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?
        }
        Err(e) => return Err(e.to_string()),
    };
    let token = anterior["token"].as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned).unwrap_or_else(token_nuevo_hex);
    let puerto = listener.local_addr().map_err(|e| e.to_string())?.port();
    let descriptor = json!({ "puerto": puerto,
        "token": token, "pid": std::process::id(), "version": 1 });
    sistema::escribir_privado_0600(&ruta, descriptor.to_string().as_bytes())?;
    nucleo.puerto_gestor.store(puerto, Ordering::Relaxed);
    let nucleo = nucleo.clone();
    let token = Arc::new(token);
    Ok(tokio::spawn(async move {
        let cupo = Arc::new(tokio::sync::Semaphore::new(MAX_CONEXIONES_DAEMON));
        while let Ok((stream, _)) = listener.accept().await {
            let Ok(cupo) = cupo.clone().try_acquire_owned() else { continue };
            let nucleo = nucleo.clone();
            let token = token.clone();
            tokio::spawn(async move {
                let _cupo = cupo;
                atender_gestor(&nucleo, stream, &token).await;
            });
        }
    }))
}

fn espera_flujo(accion: &str, datos: &Value) -> Option<Duration> {
    match accion {
        "consultar_flujo" => Some(Duration::from_secs(12 * 60)),
        "esperar_pasantes" => Some(Duration::from_millis(
            datos.get("timeout_ms").or_else(|| datos.get("timeoutMs"))
                .and_then(Value::as_u64).unwrap_or(600_000).clamp(1, 24 * 3_600_000)
        )),
        _ => None,
    }
}

fn espera_peticion_flujo(req: &Value) -> Option<Duration> {
    match req["accion"].as_str()? {
        "flujo_v2_esperar_pasantes" => espera_flujo("esperar_pasantes", req),
        a => espera_flujo(a.strip_prefix("mcp_")?, &req["datos"]),
    }
}

async fn atender_gestor(nucleo: &Arc<NucleoDaemon>, stream: tokio::net::TcpStream, token: &str) {
    use tokio::io::{AsyncReadExt, AsyncBufReadExt, AsyncWriteExt};
    let (r, mut w) = stream.into_split();
    let mut lector = tokio::io::BufReader::new(r.take(MAX_TRAMA_DAEMON));
    let mut linea = Zeroizing::new(String::new());
    let read = tokio::time::timeout(nucleo.plazo_peticion, lector.read_line(&mut linea)).await;
    let req = match read {
        Ok(Ok(n)) if n > 0 && linea.ends_with('\n') => serde_json::from_str::<Value>(&linea).ok(),
        _ => None,
    };
    let r = if let Some(req) = req {
        if req.get("sala_token").is_some() {
            let respuesta = nucleo.atender_mcp_sala(&req).await;
            let _ = tokio::time::timeout(nucleo.plazo_peticion, w.write_all(format!("{respuesta}\n").as_bytes())).await;
            return;
        }
        let espera = super::puente::normalizar_consulta_gestor(&req).is_some_and(|(_, espera)| espera);
        let adicional = if req["tipo"] == "control" {
            espera_flujo(req["accion"].as_str().unwrap_or(""), &req["datos"]).unwrap_or_default()
        } else { Duration::ZERO };
        let alta = tokio::time::timeout(nucleo.plazo_peticion + adicional, procesar_gestor(nucleo, req.clone(), token)).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Petición gestor vencida"}));
        if espera && alta["ok"] == true {
            let id = alta["consultaId"].as_str().unwrap_or("");
            let polling = async {
                loop {
                    let r = procesar(nucleo,json!({"accion":"mcp_consulta_estado","hiloToken":req["hilo_token"],"datos":{"consultaId":id}}),None).await;
                    if r["ok"] != true { return r; }
                    if !matches!(r["estado"].as_str(), Some("enviada" | "en_curso")) {
                        let mut r = r;
                        r["texto"] = r["respuesta"].clone();
                        return r;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(86400), polling).await
                .unwrap_or_else(|_| json!({"ok":false,"error":"Plazo de consulta agotado"}))
        } else {
            alta
        }
    } else {
        json!({ "ok": false, "error": "Petición gestor inválida o vencida" })
    };
    let _ = tokio::time::timeout(nucleo.plazo_peticion, w.write_all(format!("{r}\n").as_bytes())).await;
}

async fn procesar_gestor(nucleo: &Arc<NucleoDaemon>, req: Value, token: &str) -> Value {
    if !req["token"].as_str().is_some_and(|t| super::flujos_v2::ct_eq(t.as_bytes(), token.as_bytes())) {
        return json!({ "ok": false, "error": "Token de transporte inválido" });
    }
    if req["tipo"] == "ping_control" {
        return json!({ "ok": true, "indeev": true, "pid": std::process::id() });
    }
    let Some((accion, datos, _)) = super::puente::normalizar_consulta_gestor(&req)
        .map(|(d, espera)| ("consulta".to_owned(), d, espera))
        .or_else(|| (req["tipo"] == "control").then(|| (req["accion"].as_str().unwrap_or("").to_owned(), req["datos"].clone(), false))) else {
        return json!({ "ok": false, "error": "GESTOR_ACCION_NO_IMPLEMENTADA" });
    };
    if accion.is_empty() { return json!({ "ok": false, "error": "Falta acción gestor" }); }
    let mut comando = json!({
        "accion": format!("mcp_{accion}"), "hiloToken": req["hilo_token"], "datos": datos,
    });
    if let Some(hilo) = req.get("hilo") {
        comando["hilo"] = hilo.clone();
    }
    procesar(nucleo, comando, None).await
}

async fn servir(base_dir: &Path, run_dir: PathBuf, opciones: OpcionesDaemon, detener: Arc<AtomicBool>) -> Result<(), String> {
    let sock_path = run_dir.join("daemon.sock");
    let pid_path = run_dir.join("daemon.pid");
    let token_path = run_dir.join("gui.token");

    if sock_path.exists() {
        if enviar_comando_socket(&sock_path, &json!({ "accion": "ping" })).is_ok_and(|v| v["ok"] == true) {
            return Ok(());
        }
        let _ = fs::remove_file(&sock_path);
    }
    let listener = tokio::net::UnixListener::bind(&sock_path).map_err(|e| format!("Error abriendo daemon.sock: {e}"))?;
    fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)).map_err(|e| format!("Error fijando 0600 en daemon.sock: {e}"))?;
    let _ = sistema::escribir_privado_0600(&pid_path, std::process::id().to_string().as_bytes());

    let nucleo = NucleoDaemon::nuevo(base_dir, &opciones, detener.clone());
    if let Some(cfg) = &opciones.configurar {
        cfg(&nucleo);
    }
    if nucleo.hay_cierre_pendiente() {
        let n = nucleo.clone();
        let _ = tokio::task::spawn_blocking(move || n.bloquear("cierre_hermetico")).await;
    }
    let gestor = if nucleo.daemon_propietario { Some(abrir_gestor(&nucleo).await?) } else { None };
    let proxy_sala = proxy_salas::abrir(
        proxy_salas::Proveedor::Claude, nucleo.puerto_proxy_sala.clone(),
    ).await.ok();
    sistema::escribir_privado_0600(&token_path, nucleo.gui_token_actual().as_bytes())?;
    let semaforo = Arc::new(tokio::sync::Semaphore::new(MAX_CONEXIONES_DAEMON));

    let mut ultimo_mantenimiento = Instant::now();
    let mut ultima_limpieza_ops = Instant::now();
    let mut ultimo_diario = Instant::now();
    let mut ultima_muestra = Instant::now();
    let evaluando_fabrica = Arc::new(AtomicBool::new(false));
    let mut ultima_compactacion=Instant::now();
    let mantenimiento_diario=Arc::new(AtomicBool::new(false));
    while !detener.load(Ordering::SeqCst) {
        if ultimo_mantenimiento.elapsed() >= Duration::from_millis(100) {
            if let Ok(_io)=nucleo.permisos_io.try_lock() {
                let sin_dek={
                    let mut g=mutex(&nucleo.estado);
                    g.evaluar_zeroize_por_inactividad(nucleo.actividad_en_continuidad());
                    g.dek.is_none() && g.bloqueado
                };
                if sin_dek {
                    if let Some(d)=nucleo.diario(){d.soltar_llaves();}
                }
            }
            ultimo_mantenimiento = Instant::now();
        }
        if (nucleo.daemon_propietario || nucleo.hay_cierre_pendiente() || nucleo.compactacion_hermetica_pendiente()) && ultimo_diario.elapsed()>=Duration::from_secs(1)
            && !mantenimiento_diario.swap(true,Ordering::AcqRel) {
            let n=nucleo.clone();
            let en_curso=mantenimiento_diario.clone();
            let compactar=ultima_compactacion.elapsed()>=Duration::from_secs(600);
            if compactar {ultima_compactacion=Instant::now();}
            tokio::task::spawn_blocking(move||{
                n.mantenimiento_hermetico();
                n.fila_mantenimiento(compactar);
                en_curso.store(false,Ordering::Release);
            });
            if nucleo.daemon_propietario && !evaluando_fabrica.swap(true, Ordering::AcqRel) {
                let periodica = ultima_muestra.elapsed() >= Duration::from_secs(30);
                if periodica { ultima_muestra = Instant::now(); }
                let n = nucleo.clone();
                let ocupada = evaluando_fabrica.clone();
                tokio::task::spawn_blocking(move || {
                    n.revisar_alertas_fabrica(periodica);
                    ocupada.store(false, Ordering::Release);
                });
            }
            ultimo_diario=Instant::now();
        }
        if ultima_limpieza_ops.elapsed() >= Duration::from_secs(60) {
            nucleo.expirar_resultados_operaciones();
            if nucleo.daemon_propietario {
                let n = nucleo.clone();
                tokio::spawn(async move { n.liberar_roles_codex_inactivos().await; });
            }
            if nucleo.daemon_propietario {
                let n = nucleo.clone();
                tokio::task::spawn_blocking(move || {
                    let ahora = ahora_ms();
                    n.podar_permisos(ahora);
                    n.podar_consultas(ahora);
                });
            }
            ultima_limpieza_ops = Instant::now();
        }
        match tokio::time::timeout(Duration::from_millis(100), listener.accept()).await {
            Ok(Ok((stream, _))) => {
                let n = nucleo.clone();
                match semaforo.clone().try_acquire_owned() {
                    Ok(permiso) => {
                        tokio::spawn(async move {
                            n.conexiones_vivas.fetch_add(1, Ordering::SeqCst);
                            manejar_conexion(stream, &n).await;
                            n.conexiones_vivas.fetch_sub(1, Ordering::SeqCst);
                            drop(permiso);
                        });
                    }
                    Err(_) => {
                        tokio::spawn(async move {
                            use tokio::io::AsyncWriteExt;
                            let mut s = stream;
                            let _ = s.write_all(b"{\"ok\":false,\"error\":\"Demasiadas conexiones concurrentes al daemon\"}\n").await;
                        });
                    }
                }
            }
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(_) => {}
        }
    }

    if let Some(gestor) = gestor { gestor.abort(); let _ = gestor.await; }
    nucleo.puerto_proxy_sala.send_replace(0);
    if let Some(proxy) = proxy_sala { proxy.abort(); let _ = proxy.await; }
    nucleo.cancelar_dags();
    nucleo.salas_alojadas.cerrar_todo();
    nucleo.cerrar_claudes_alojados(false);
    nucleo.cerrar_codices_alojados();
    nucleo.cerrar_acp_alojados();
    if nucleo.daemon_propietario {
        let n = nucleo.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ciclo = mutex(&n.tareas.ciclo_boveda);
            n.pty.cerrar_todo();
        }).await;
    }
    mutex(&nucleo.estado).dek = None;
    for f in [&sock_path, &pid_path, &token_path] {
        let _ = fs::remove_file(f);
    }
    Ok(())
}

async fn escribir_linea(w: &mut tokio::net::unix::OwnedWriteHalf, v: &Value) -> bool {
    use tokio::io::AsyncWriteExt;
    let mut linea = v.to_string();
    linea.push('\n');
    w.write_all(linea.as_bytes()).await.is_ok() && w.flush().await.is_ok()
}

async fn leer_trama(r: &mut tokio::net::unix::OwnedReadHalf, linea: &mut Vec<u8>) -> Result<(), &'static str> {
    use tokio::io::AsyncReadExt;
    let mut bloque = Zeroizing::new([0; 8192]);
    loop {
        let n = r.read(&mut bloque[..]).await.map_err(|_| "No se pudo leer la trama")?;
        let fin = bloque[..n].iter().position(|&byte| byte == b'\n');
        let usados = fin.unwrap_or(n);
        if linea.len() + usados >= MAX_TRAMA_DAEMON as usize {
            return Err("Trama excede 4 MiB");
        }
        linea.extend_from_slice(&bloque[..usados]);
        if fin.is_some() || n == 0 {
            return Ok(());
        }
    }
}

async fn manejar_conexion(stream: tokio::net::UnixStream, nucleo: &Arc<NucleoDaemon>) {
    let peer = ffi::verificar_peer_mismo_uid_fd(stream.as_raw_fd());
    let (mut r, mut w) = stream.into_split();
    if let Err(e) = peer {
        let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": e })).await;
        return;
    }
    let mut linea = Zeroizing::new(Vec::with_capacity(8192));
    let limite = tokio::time::Instant::now() + nucleo.plazo_peticion;
    match tokio::time::timeout_at(limite, leer_trama(&mut r, &mut linea)).await {
        Ok(Ok(())) if !linea.is_empty() => {}
        Ok(Ok(())) => return,
        Ok(Err(e)) => {
            let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": e })).await;
            return;
        }
        Err(_) => {
            let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": "Plazo de lectura agotado" })).await;
            return;
        }
    }
    let req: Value = match serde_json::from_slice(&linea) {
        Ok(v) => v,
        Err(_) => {
            let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": "JSON inválido" })).await;
            return;
        }
    };
    drop(linea);
    if req.get("sala_token").is_some() {
        let respuesta = nucleo.atender_mcp_sala(&req).await;
        let _ = tokio::time::timeout(nucleo.plazo_peticion, escribir_linea(&mut w, &respuesta)).await;
        return;
    }
    if req["accion"] == "vigilar_proxy_sala" {
        use tokio::io::AsyncReadExt;
        let mut vigente = nucleo.puerto_proxy_sala.subscribe();
        let puerto = *vigente.borrow_and_update();
        let cupo = nucleo.vigilantes_proxy_sala.try_acquire();
        let ok = nucleo.token_valido(&req) && puerto != 0 && req["puerto"] == puerto && cupo.is_ok();
        let respuesta = if ok {
            json!({"ok":true})
        } else {
            json!({"ok":false,"error":"La autorización del proxy de sala no está disponible"})
        };
        if matches!(tokio::time::timeout_at(limite, escribir_linea(&mut w, &respuesta)).await, Ok(true)) && ok {
            let mut aviso = [0; 1];
            tokio::select! {
                _ = vigente.changed() => {}
                _ = r.read(&mut aviso) => {}
            }
        }
        return;
    }
    if req["accion"] == "suscribir_eventos" {
        suscripcion(nucleo, &req, w).await;
        return;
    }

    let limite = if nucleo.daemon_propietario && publica_sala_con_tunel(&req) && nucleo.token_valido(&req) {
        tokio::time::Instant::now() + PLAZO_PUBLICAR_SALA_CON_TUNEL
    } else if let Some(plazo) = plazo_motor_gemini(&req)
        .filter(|_| nucleo.daemon_propietario && nucleo.token_valido(&req))
    {
        tokio::time::Instant::now() + plazo
    } else {
        let propia = req["accion"] == "flujo_v2_esperar_pasantes";
        if propia && (!nucleo.daemon_propietario || !nucleo.token_valido(&req)) {
            limite
        } else {
            limite + espera_peticion_flujo(&req).unwrap_or_default()
        }
    };
    let pid_par = if matches!(req["accion"].as_str(), Some("registrar_tokens_hilo" | "motor_ordenes" | "mcp_lanzar_canjear" | "forja_canjear" | "receptor_registrar")) || (req["accion"] == "liberar_hilo" && req["forzar"] == true) {
        ffi::peer_pid(r.as_ref().as_raw_fd())
    } else {
        None
    };
    match tokio::time::timeout_at(limite, procesar(nucleo, req, pid_par)).await {
        Ok(resp) => { let _ = tokio::time::timeout_at(limite, escribir_linea(&mut w, &resp)).await; }
        Err(_) => {
            let error = json!({ "ok": false, "error": "Plazo total de la petición agotado" });
            let _ = tokio::time::timeout(Duration::from_millis(100), escribir_linea(&mut w, &error)).await;
        }
    }
}

async fn suscripcion(nucleo: &Arc<NucleoDaemon>, req: &Value, mut w: tokio::net::unix::OwnedWriteHalf) {
    if !nucleo.token_valido(req) {
        rechazo_privilegio(nucleo, "suscribir_eventos");
        let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": "DAEMON_GUI_TOKEN: suscripción exclusiva de la GUI" })).await;
        return;
    }
    if nucleo.esta_bloqueado() {
        let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": "DAEMON_LOCKED: desbloquea la bóveda para suscribirte" })).await;
        return;
    }
    let mut rx = nucleo.bus.suscribir();
    if !escribir_linea(&mut w, &json!({ "ok": true, "suscrito": true, "daemonPid": std::process::id() })).await {
        return;
    }
    loop {
        if nucleo.detener.load(Ordering::SeqCst) {
            return;
        }
        match tokio::time::timeout(Duration::from_millis(250), rx.recv()).await {
            Ok(Ok(ev)) => {
                let (bloqueado, hermetico) = {
                    let g = mutex(&nucleo.estado);
                    (g.bloqueado, g.bloqueado && g.politica_bloqueo == "cierre_hermetico")
                };
                if hermetico {
                    let _ = escribir_linea(&mut w, &json!({ "ok": false, "error": "DAEMON_HERMETIC_LOCK" })).await;
                    return;
                }
                if nucleo.daemon_propietario && bloqueado && matches!(ev.tipo.as_str(), "pty_salida" | "pty_estado") {
                    continue;
                }
                let Ok(v) = serde_json::to_value(&ev) else { continue };
                if !escribir_linea(&mut w, &v).await {
                    return;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(n))) => {
                if !escribir_linea(&mut w, &json!({ "tipo": "eventos_perdidos", "n": n })).await {
                    return;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return,
            Err(_) => {}
        }
    }
}

fn rechazo_privilegio(nucleo: &NucleoDaemon, accion: &str) {
    let _ = nucleo;
    super::bitacora::seguridad(
        "warn",
        "daemon",
        "daemon_accion_privilegiada_rechazada",
        "socket",
        "rechazado",
        json!({ "accion": accion, "motivo": "gui_token ausente o inválido" }),
    );
}

fn auditar_aprobacion_sin_actor(datos: &Value) {
    super::bitacora::seguridad("warn", "permisos_mcp", "responder_permiso_aprobar",
        "sin_hilo_token", "rechazado_techo_insuficiente",
        json!({"hiloObjetivo":datos.get("hiloId").or_else(|| datos.get("hilo")),
            "requestId":datos.get("requestId").or_else(|| datos.get("request_id"))}));
}

async fn leer_seccion_gestor(
    nucleo: &Arc<NucleoDaemon>, accion: &str, datos: &Value, actor: Option<&str>,
) -> Result<Value, String> {
    use super::lecturas_mcp::{self, FuentesChats};
    let meta = actor.and_then(|h| nucleo.meta_hilo(h));
    let actor = lecturas_mcp::autorizar(accion, meta.as_ref(), false)?;
    let base = nucleo.base.clone();
    let r = if accion == "chats_buscar" {
        FuentesChats {
            base,
            boveda: super::chats::FuenteDek::Daemon(nucleo.clone()),
            indice: nucleo.indice_chats.get_or_init(|| Arc::new(super::chats::Indice::default())).clone(),
        }.buscar(datos.clone(), nucleo.listar_chats_codex(), || nucleo.hilos_para_busqueda()).await
    } else {
        lecturas_mcp::leer(accion, datos, actor, base).await
    };
    if nucleo.esta_bloqueado() {
        return Err("DAEMON_LOCKED".into());
    }
    r
}

async fn procesar(nucleo: &Arc<NucleoDaemon>, mut req: Value, pid_par: Option<u32>) -> Value {
    if nucleo.fila_caido() { return json!({"ok":false,"error":"DAEMON_CAIDO"}); }
    let Some(accion) = req["accion"].as_str().filter(|s| !s.is_empty()).map(str::to_owned) else {
        return json!({ "ok": false, "error": "Acción desconocida en daemon" });
    };
    let dek = req.as_object_mut().and_then(|o| o.remove("dek")).and_then(|v| match v {
        Value::String(s) => Some(Zeroizing::new(s)),
        _ => None,
    });
    if accion == "ping" {
        return json!({ "ok": true, "pid": std::process::id() });
    }
    if accion == "mcp_cambiar_modelo" && req["datos"].get("operacion_id").is_some() {
        let token = match req.as_object_mut().and_then(|r| r.remove("hiloToken")) {
            Some(Value::String(token)) => Zeroizing::new(token),
            _ => return json!({"ok":false,"error":"Se requiere un token de chat válido"}),
        };
        return nucleo.cambiar_modelo_mcp(&req["datos"], req.get("hilo"), token).await
            .unwrap_or_else(|error| json!({"ok":false,"error":error}));
    }
    if accion == "mcp_lanzar_canjear" {
        return if nucleo.daemon_propietario { nucleo.canjear_mcp(&req,pid_par) }
            else { json!({"ok":false,"error":"Acción desconocida en daemon"}) };
    }
    if accion == "forja_canjear" {
        let r = nucleo.canjear_forja_codex(&req, pid_par);
        if let Some(Value::String(mut llave)) = req.as_object_mut().and_then(|p| p.remove("llave")) {
            llave.zeroize();
        }
        return r;
    }
    let mut actor = None;
    let mut destino_permiso = None;
    if let Some(mcp) = accion.strip_prefix("mcp_") {
        let requiere_identidad_chat = matches!(mcp, "recuperacion_resolver" | "cola_estado" | "cola_retirar");
        let verifica_tarea = matches!(mcp, "tareas_listar" | "tareas_desde" | "tarea_detalle");
        let identidad = (requiere_identidad_chat || verifica_tarea).then(|| mutex(&nucleo.identidades_io));
        let Some(hilo) = req["hiloToken"].as_str().and_then(|token| nucleo.hilo_de_token(token)) else {
            let datos = req.get("datos").unwrap_or(&req);
            if mcp == "responder_permiso" && datos["permitir"] == true { auditar_aprobacion_sin_actor(datos); }
            return json!({ "ok": false, "error": "DAEMON_HILO_TOKEN: se requiere un hiloToken válido" });
        };
        if let Err(e) = verificar_actor_consulta_sensible(mcp, Some(&hilo), req.get("hilo")) {
            return json!({ "ok": false, "error": e });
        }
        if nucleo.esta_bloqueado() {
            return json!({ "ok": false, "error": "DAEMON_LOCKED" });
        }
        let datos = req.get("datos").unwrap_or(&req);
        if let Err(e) = nucleo.autorizar_mcp(mcp, datos, Some(&hilo), false) {
            return json!({ "ok": false, "error": e });
        }
        if mcp == "responder_permiso" {
            destino_permiso = ["hiloId", "hilo", "destinoHilo"].iter()
                .find_map(|k| datos[*k].as_str().filter(|s| !s.is_empty())).map(str::to_owned);
        }
        if requiere_identidad_chat || verifica_tarea {
            let Some(meta) = nucleo.meta_hilo(&hilo).filter(|m| !requiere_identidad_chat || m.chat_id.is_some()) else {
                return json!({"ok":false,"error":"El actor carece de un chat registrado"});
            };
            if verifica_tarea && req["datos"].is_null() { req["datos"] = json!({}); }
            let Some(datos) = req.get_mut("datos").and_then(Value::as_object_mut) else {
                return json!({"ok":false,"error":"Faltan los datos del chat"});
            };
            datos.insert("actorVerificado".into(), json!({"chatId":meta.chat_id,"convId":meta.conv_id}));
        }
        req["hiloId"] = json!(hilo);
        req["hilo"] = json!(hilo);
        actor = Some(hilo);
        drop(identidad);
    } else if !nucleo.token_valido(&req) {
        rechazo_privilegio(nucleo, &accion);
        return json!({ "ok": false, "error": "DAEMON_GUI_TOKEN: se requiere la capacidad exclusiva de la GUI" });
    }
    let campos = req.as_object_mut().expect("petición con accion");
    for clave in ["guiToken", "gui_token", "hiloToken"] {
        campos.remove(clave);
    }
    if accion == "telemetria_operativa_v1" {
        if actor.is_some() || nucleo.esta_bloqueado() { return json!({"ok":false}); }
        return nucleo.operativa.as_ref().map_or_else(|| json!({"ok":false}), |op| op.atender(&req));
    }
    if accion == "c12_v1" || accion == "c12_v2" && cfg!(feature = "entrega-durable") {
        return nucleo.admitir_envio(req).await.unwrap_or_else(|error| json!({"ok":false,"error":error}));
    }

    if matches!(accion.as_str(), "motor_enviar" | "cola_encolar" | "motor_guiar") && !req["c12"].is_null() {
        return json!({"ok":false,"error":"C12_INTEGRIDAD: falta el control de envío"});
    }
    if accion == "desbloquear" {
        let n=nucleo.clone();
        return tokio::task::spawn_blocking(move || n.desbloquear(dek.as_deref().map(String::as_str))).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló el desbloqueo"}));
    }
    if accion == "sala_proxy_puerto" {
        if actor.is_some() || nucleo.esta_bloqueado() {
            return json!({"ok":false,"error":"Proxy de sala no autorizado"});
        }
        return match *nucleo.puerto_proxy_sala.borrow() {
            0 => json!({"ok":false,"error":"Proxy de sala no disponible"}),
            puerto => json!({"ok":true,"puerto":puerto}),
        };
    }
    if pty_alojado::es_accion(&accion) {
        let n = nucleo.clone();
        return tokio::task::spawn_blocking(move || n.accion_pty(&accion, &req, actor.as_deref())).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación de terminal"}));
    }
    if accion == "flujo_v2_guiar" && nucleo.daemon_propietario && actor.is_none() {
        return nucleo.guiar_dag(req).await.unwrap_or_else(|error| json!({"ok":false,"error":error}));
    }
    if matches!(accion.as_str(), "fabrica_recursos_flujo" | "fabrica_alertas_flujo") {
        if actor.is_some() {
            return json!({"ok":false,"error":"Operación reservada a la GUI"});
        }
        let n = nucleo.clone();
        let es_alerta = accion == "fabrica_alertas_flujo";
        let datos = req.get("datos").cloned().unwrap_or_else(|| req.clone());
        return tokio::task::spawn_blocking(move || {
            if es_alerta {
                n.gestionar_alertas_flujo(&datos, None)
            } else {
                n.consultar_recursos_flujo(&datos, None)
            }
        })
        .await
        .unwrap_or_else(|_| Err("Falló la lectura de recursos del flujo.".into()))
        .unwrap_or_else(|e| json!({"ok":false,"error":e}));
    }
    if accion == "fabrica_traspaso_flujo" {
        if actor.is_some() {
            return json!({"ok":false,"error":"Operación reservada a la GUI"});
        }
        let n = nucleo.clone();
        let datos = req.get("datos").cloned().unwrap_or_else(|| req.clone());
        return tokio::task::spawn_blocking(move || n.gestionar_traspaso_flujo(&datos, None))
            .await
            .unwrap_or_else(|_| Err("Falló la operación de relevo del flujo.".into()))
            .unwrap_or_else(|e| json!({"ok":false,"error":e}));
    }
    if accion == "flujo_v2_esperar_pasantes" {
        return nucleo.esperar_pasantes_gui(&req).await
            .unwrap_or_else(|error| json!({"ok":false,"error":error}));
    }
    if dag_alojado::es_accion(&accion) {
        let n = nucleo.clone();
        let runtime = tokio::runtime::Handle::current();
        return tokio::task::spawn_blocking(move || n.accion_dag(&accion, &req, runtime)).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación del DAG"}));
    }
    if salas_alojadas::es_accion(&accion) {
        return nucleo.accion_sala_alojada(&accion, req).await;
    }
    #[cfg(test)]
    if accion == "prueba_binario_claude" {
        return nucleo.claude_alojado.fijar_binario(&req);
    }
    #[cfg(test)]
    if accion == "prueba_binario_codex" {
        return nucleo.codex_alojado.fijar_binario(&req);
    }
    #[cfg(test)]
    if matches!(accion.as_str(), "prueba_binario_gemini" | "prueba_agente_acp") {
        return nucleo.acp_alojado.fijar_binario(&req, accion == "prueba_binario_gemini");
    }
    #[cfg(test)]
    if matches!(accion.as_str(),"prueba_detener_en"|"prueba_presupuesto"|"prueba_disco_libre"|"prueba_retraso_escritor") {
        if accion=="prueba_detener_en"||nucleo.daemon_propietario {
            let n=nucleo.clone();
            return tokio::task::spawn_blocking(move||n.fila_accion(&accion,&req,None)).await
                .unwrap_or_else(|_|json!({"ok":false,"error":"Falló el gancho de prueba"}));
        }
    }
    if nucleo.daemon_propietario && matches!(accion.strip_prefix("mcp_").unwrap_or(&accion),
        "diario_estado"|"diario_compactar"|"diario_descartar_ilegible"|"tareas_listar"|"tareas_desde"|"tarea_detalle"|"hilo_detener"
        |"orden_confirmar"|"orden_estado_respuesta"|"receptor_registrar"|"tarea_abrir"|"tarea_cerrar"
        |"flujo_incorporaciones"|"flujo_incorporada"|"recuperacion_resolver") {
        if actor.is_some() && !matches!(accion.as_str(),"mcp_diario_estado"|"mcp_tareas_listar"|"mcp_tareas_desde"|"mcp_tarea_detalle"|"mcp_recuperacion_resolver") {
            return json!({"ok":false,"error":"Operación reservada a la GUI"});
        }
        if accion=="receptor_registrar" {req["pidReceptor"]=json!(pid_par);}
        let n=nucleo.clone();
        return tokio::task::spawn_blocking(move || n.fila_accion(accion.strip_prefix("mcp_").unwrap_or(&accion),
            req.get("datos").unwrap_or(&req),actor.as_deref())).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación del diario"}));
    }
    if accion == "registrar_tokens_hilo" {
        return match nucleo.registrar_tokens_hilo(&req, pid_par) {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        };
    }
    if nucleo.daemon_propietario && accion == "permiso_control" {
        let mut datos = req["datos"].clone();
        let actor = req["actorHilo"].as_str();
        let operacion = req["operacion"].as_str().unwrap_or("");
        let meta = actor.and_then(|h| nucleo.meta_hilo(h));
        if operacion == "listar" {
            if meta.as_ref().is_some_and(|m| m.es_sala || m.webhook_restringido || m.forzar_sin_bypass_http) {
                return json!({"ok":false,"error":"Este hilo no puede listar permisos"});
            }
            return nucleo.permiso_accion("mcp_permisos_pendientes", &datos, actor);
        }
        if operacion != "responder" || !datos.is_object() {
            return json!({"ok":false,"error":"Operación de permiso inválida"});
        }
        if actor.is_some() || datos["permitir"] != false {
            if let Err(error) = autorizar_accion_mcp("responder_permiso", &datos, meta.as_ref(), false) {
                if actor.is_none() && datos["permitir"] == true { auditar_aprobacion_sin_actor(&datos); }
                return json!({"ok":false,"error":error});
            }
        }
        let hilo = datos["hilo"].clone();
        let id = datos["request_id"].clone();
        datos["gen"] = json!(hilo.as_str().zip(id.as_str()).and_then(|(h,id)| nucleo.permiso_buscar_gen(h,id)));
        datos["hiloId"] = hilo;
        datos["requestId"] = id;
        return nucleo.permiso_accion("mcp_responder_permiso", &datos, actor);
    }
    if matches!(accion.as_str(), "operacion_estado" | "operacion_cancelar") {
        return nucleo.estado_operacion(req["opId"].as_str().unwrap_or(""), accion == "operacion_cancelar");
    }
    if nucleo.daemon_propietario && matches!(accion.as_str(),
        "permiso_solicitar" | "permiso_estado" | "permisos_listar" | "permiso_resolver" | "permiso_cancelar"
        | "mcp_responder_permiso" | "mcp_permisos_pendientes" | "motor_permisos_decididos" | "motor_permiso_entregado"
    ) {
        if let Some(actor) = actor.as_deref() {
            let mut datos = req.get("datos").cloned().unwrap_or_else(|| req.clone());
            if accion == "mcp_responder_permiso" {
                datos["hiloId"] = json!(destino_permiso);
                if datos["requestId"].is_null() { datos["requestId"] = datos["request_id"].clone(); }
                if datos["gen"].is_null() {
                    if let Some(gen) = datos["hiloId"].as_str().zip(datos["requestId"].as_str())
                        .and_then(|(h,id)| nucleo.permiso_buscar_gen(h,id)) { datos["gen"] = json!(gen); }
                }
            }
            return nucleo.permiso_accion(&accion, &datos, Some(actor));
        }
        return nucleo.permiso_accion(&accion, &req, None);
    }
    if nucleo.daemon_propietario && accion == "eventos_d1_d2" {
        let g = mutex(&nucleo.estado);
        if g.bloqueado { return json!({"ok":false,"error":"DAEMON_LOCKED"}); }
        let mut eventos = Vec::new();
        for canal in ["permisos", "orquestacion"] {
            eventos.extend(nucleo.bus.eventos_canal(canal, req["desdeSeqs"][canal].as_u64().unwrap_or(0)).0);
        }
        return json!({"ok":true,"eventos":eventos});
    }
    if nucleo.daemon_propietario && matches!(accion.as_str(), "preparar_arranque" | "limpiar_arranques" | "liberar_arranque" | "confirmar_arranque") {
        let n = nucleo.clone();
        return tokio::task::spawn_blocking(move || n.arranque(&accion, &req)).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la preparación del arranque"}));
    }
    if nucleo.daemon_propietario {
        if matches!(accion.as_str(), "mcp_cola_estado" | "mcp_cola_retirar") {
            let n = nucleo.clone();
            return tokio::task::spawn_blocking(move || n.fila_accion(
                accion.trim_start_matches("mcp_"), req.get("datos").unwrap_or(&Value::Null), actor.as_deref(),
            )).await.unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación de cola"}));
        }
        if accion == "cola_inyectar" && actor.is_none() {
            let n = nucleo.clone();
            return tokio::spawn(async move { n.inyectar_pendientes(req).await }).await
                .unwrap_or_else(|_| Err("Falló la intervención".into()))
                .unwrap_or_else(|e| json!({"ok":false,"error":e}));
        }
        if matches!(accion.as_str(), "cola_encolar" | "cola_retirar" | "cola_estado" | "cola_pausar" | "cola_reanudar") {
            if nucleo.diario().is_some() {
                if accion=="cola_encolar" {return nucleo.fila_encolar(req).await;}
                let n=nucleo.clone();
                return tokio::task::spawn_blocking(move || {
                    let r = n.fila_accion(&accion,&req,None);
                    if accion == "cola_estado" && req["aceptaC12"] != true
                        && r["items"].as_array().is_some_and(|items| items.iter().any(|i| i["c12"].is_object())) {
                        return json!({"ok":false,"error":"C12_INCOMPATIBLE: actualiza el cliente para recuperar la cola"});
                    }
                    r
                }).await.unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación de cola"}));
            }
            if matches!(accion.as_str(), "cola_encolar" | "cola_reanudar") && !req["vinculo"].is_null() {
                return json!({"ok":false,"error":"VINCULO_CAMBIADO: no hay una cola durable para este vínculo"});
            }
            return nucleo.cola_accion(&accion, &req);
        }
        if matches!(accion.as_str(), "modelo_programar" | "modelo_cancelar") {
            if nucleo.diario().is_some() {
                let n=nucleo.clone();
                return tokio::task::spawn_blocking(move || n.fila_accion(&accion,&req,None)).await
                    .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación de modelo"}));
            }
            return nucleo.modelo_accion(&accion, &req);
        }
        if accion == "motor_modelo_aplicado" {
            return nucleo.confirmar_modelo(&req);
        }
        if accion == "motor_ordenes" { return nucleo.ordenes_compatibles(pid_par, req["aceptaC12"] == true); }
        if accion == "motor_turno_directo" { return nucleo.turno_directo(&req); }
        if accion == "motor_confirmar_entrega" {
            nucleo.confirmar_entrega(req["hiloId"].as_str().unwrap_or(""),req["turnoId"].as_str().unwrap_or(""));
            return json!({"ok":true});
        }
        if accion == "motor_error_entrega" {
            nucleo.error_entrega(req["hiloId"].as_str().unwrap_or(""), req["turnoId"].as_str().unwrap_or(""),
                req["error"].as_str().unwrap_or("Falló el motor").to_owned());
            return json!({"ok":true});
        }
        if accion == "sala_instruir" {
            let actor = req["actorHilo"].as_str();
            let datos = json!({"destino":{"clase":"sala_host","hiloId":req["salaHiloId"],"salaId":req["salaId"]},
                "mensaje":req["mensaje"]});
            let meta = actor.and_then(|h| nucleo.meta_hilo(h));
            if let Err(error) = autorizar_accion_mcp("consulta", &datos, meta.as_ref(), false) {
                return json!({"ok":false,"error":error});
            }
            if let Some(sala) = req["salaHiloId"].as_str().and_then(|h| nucleo.sala_del_hilo(h)) {
                if req["salaId"] != sala.id || actor != Some(sala.principal.as_str()) {
                    return json!({"ok":false,"error":"La Sala Host no pertenece al hilo principal"});
                }
                if let Err(error) = nucleo.asegurar_agente_sala(&sala).await {
                    return json!({"ok":false,"error":error});
                }
            }
            return nucleo.consulta_accion("consulta_crear", &datos, actor);
        }
        if accion == "consulta_completar_efimera" {
            return nucleo.completar_efimera(&req);
        }
        if matches!(accion.as_str(), "mcp_consulta" | "mcp_consulta_estado" | "consulta_estado" | "consulta_cancelar"
            | "consulta_crear" | "consulta_arranque_rol_estado" | "consulta_arranque_rol_resultado") {
            let actor = actor.as_deref().or_else(|| req["actorHilo"].as_str());
            let datos = req.get("datos").unwrap_or(&req);
            if accion == "consulta_crear" {
                let meta = actor.and_then(|h| nucleo.meta_hilo(h));
                if let Err(e) = autorizar_accion_mcp("consulta", datos, meta.as_ref(), false) {
                    return json!({"ok":false,"error":e});
                }
            }
            return nucleo.consulta_accion(&accion, datos, actor);
        }
    }
    if matches!(accion.as_str(), "cola_encolar" | "cola_reanudar") && !req["vinculo"].is_null() {
        return json!({"ok":false,"error":"VINCULO_CAMBIADO: no hay un motor alojado"});
    }
    if let Some(f) = nucleo.operacion_para(&accion) {
        if nucleo.esta_bloqueado() {
            return json!({ "ok": false, "error": "DAEMON_LOCKED" });
        }
        return nucleo.iniciar_operacion(&accion, actor.as_deref(), req, f);
    }
    if let Some(m) = nucleo.manejador_para(&accion) {
        return m(req).await;
    }
    if matches!(accion.as_str(), "motor_iniciar" | "motor_enviar" | "motor_guiar" | "motor_detener" |
        "motor_cerrar" | "motor_turno_actual" | "motor_detener_tarea" | "motor_segundo_plano" | "motor_accion") {
        return nucleo.accion_motor(&accion, req).await;
    }
    if nucleo.daemon_propietario {
        if let Some(nombre) = accion.strip_prefix("mcp_") {
            let datos = req.get("datos").unwrap_or(&req);
            return match nombre {
                "identidad_pty" => json!({"ok":true,"hiloId":actor}),
                "daemon_estado" => nucleo.estado_resumen_mcp(),
                "estado" => {
                    let mut r = nucleo.conteo_actividad();
                    r["ok"] = json!(true);
                    r
                }
                "recursos_flujo" | "alertas_flujo" | "traspaso_flujo" => {
                    let n = nucleo.clone();
                    let op = nombre.to_owned();
                    let (datos, actor) = (datos.clone(), actor);
                    tokio::task::spawn_blocking(move || match op.as_str() {
                        "alertas_flujo" => n.gestionar_alertas_flujo(&datos, actor.as_deref()),
                        "traspaso_flujo" => n.gestionar_traspaso_flujo(&datos, actor.as_deref()),
                        _ => n.consultar_recursos_flujo(&datos, actor.as_deref()),
                    })
                    .await
                    .unwrap_or_else(|_| Err("Acción gestor interrumpida.".into()))
                    .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                "roles" => dag_alojado::catalogo_roles_flujo(),
                "ver_flujo" | "esperar_pasantes" | "corridas_flujo" | "estado_cola_flujo"
                    if req.get("datos").is_none_or(Value::is_null)
                        && actor
                            .as_deref()
                            .and_then(|h| nucleo.meta_hilo(h))
                            .is_none_or(|m| m.flujo_id.is_empty()) =>
                {
                    json!({ "ok": false, "error": "GESTOR_ACCION_NO_IMPLEMENTADA" })
                }
                "flujos" | "listar_flujos" | "ver_flujo" | "validar_flujo_grafo" | "reanudar_corrida_flujo" => {
                    let n = nucleo.clone();
                    let op = nombre.to_owned();
                    let (datos, actor) = (datos.clone(), actor);
                    let rt = tokio::runtime::Handle::current();
                    tokio::task::spawn_blocking(move || {
                        let _guard_rt = rt.enter();
                        match op.as_str() {
                            "flujos" => n.mcp_flujos_daemon(actor.as_deref()),
                            "listar_flujos" => n.mcp_listar_flujos_daemon(&datos, actor.as_deref()),
                            "ver_flujo" => n.mcp_ver_flujo_daemon(&datos, actor.as_deref()),
                            "validar_flujo_grafo" => {
                                let meta = actor
                                    .as_deref()
                                    .and_then(|h| n.meta_hilo(h))
                                    .ok_or_else(|| "validar_flujo_grafo exige un hilo identificado.".to_owned())?;
                                n.validar_grafo_dag(&datos, Some(&meta))
                            }
                            _ => {
                                let meta = actor
                                    .as_deref()
                                    .and_then(|h| n.meta_hilo(h))
                                    .ok_or_else(|| "reanudar_corrida_flujo exige un hilo identificado.".to_owned())?;
                                n.dag_mcp("reanudar_corrida_flujo", &datos, &meta)
                            }
                        }
                    })
                    .await
                    .unwrap_or_else(|_| Err("Acción gestor interrumpida.".into()))
                    .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                "corridas_flujo" | "encolar_pasante" | "estado_cola_flujo" | "esperar_pasantes" => {
                    nucleo
                        .mcp_pasantes_y_corridas_daemon(nombre, datos, actor.as_deref())
                        .await
                        .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                "consultar_flujo" => {
                    nucleo
                        .mcp_consultar_flujo_daemon(datos, actor.as_deref())
                        .await
                        .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                "enviar" | "enviar_a_rol" if dag_alojado::es_envio_intento_temporal(datos) => {
                    nucleo
                        .guiar_intento_rol_mcp(datos, actor.as_deref())
                        .await
                        .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                nombre if super::cobertura_mcp::ACCIONES.contains(&nombre) => {
                    let n = nucleo.clone();
                    let (nombre, datos, actor) = (nombre.to_owned(), datos.clone(), actor);
                    tokio::task::spawn_blocking(move || n.cobertura_mcp(&nombre, &datos, actor.as_deref()))
                        .await.unwrap_or_else(|_| Err("Acción gestor interrumpida.".into()))
                        .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                lectura if super::lecturas_mcp::ACCIONES.contains(&lectura) => {
                    leer_seccion_gestor(nucleo, lectura, datos, actor.as_deref()).await
                        .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                }
                "git_estado" | "indice_traspaso" | "cuotas_estado" | "agentes_acp_listar" | "validar_skill" => {
                    let nombre = nombre.to_owned();
                    let mut datos = datos.clone();
                    if nombre == "git_estado" && datos.get("cwd").is_none() {
                        if let Some(m) = actor.as_deref().and_then(|h| nucleo.meta_hilo(h)) { datos["cwd"] = json!(m.cwd); }
                    }
                    tokio::task::spawn_blocking(move || super::puente::resolver_lectura_local(&nombre, &datos))
                        .await.ok().and_then(Result::ok)
                        .unwrap_or_else(|| json!({ "ok": false, "error": "Lectura gestor no disponible" }))
                }
                _ => json!({ "ok": false, "error": "GESTOR_ACCION_NO_IMPLEMENTADA" }),
            };
        }
    }
    if matches!(accion.as_str(),"publicar_evento_motor"|"bloquear"|"sincronizar_espacio"|"apagar_todo"|"eliminar_sesion") {
        let n=nucleo.clone();
        return tokio::task::spawn_blocking(move || procesar_sync(&n,&accion,&req,pid_par)).await
            .unwrap_or_else(|_| json!({"ok":false,"error":"Falló la operación del motor"}));
    }
    procesar_sync(nucleo, &accion, &req, pid_par)
}

fn desde_seqs_de(v: &Value) -> HashMap<String, u64> {
    v.as_object()
        .map(|o| o.iter().filter_map(|(k, x)| x.as_u64().map(|n| (k.clone(), n))).collect())
        .unwrap_or_default()
}

fn procesar_sync(nucleo: &Arc<NucleoDaemon>, accion: &str, req: &Value, pid_par: Option<u32>) -> Value {
    match accion {
        "bloquear" => return nucleo.bloquear(req["politica"].as_str().unwrap_or("continuidad_segura")),
        "apagar_todo" => return nucleo.apagar_todo(),
        "hidratar_gui" => {
            if nucleo.esta_bloqueado() {
                return json!({ "ok": false, "error": "DAEMON_LOCKED: desbloquea la bóveda para rehidratar la GUI." });
            }
            return nucleo.hidratar(&desde_seqs_de(&req["desdeSeqs"]), req["soloCursores"] == true);
        }
        "sincronizar_espacio" => {
            let reemplazar = req["reemplazar"].as_bool().unwrap_or(false);
            let mut lista: Vec<MetaHilo> = serde_json::from_value(req["hilos"].clone()).unwrap_or_default();
            if let Ok(h) = serde_json::from_value::<MetaHilo>(req["hilo"].clone()) {
                lista.push(h);
            }
            let eliminar = &req["eliminar"];
            let ids = eliminar.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(eliminar));
            for id in ids.iter().filter_map(Value::as_str) {
                if !lista.iter().any(|h| h.hilo_id == id) {
                    nucleo.quitar_hilo(id);
                }
            }
            return json!({ "ok": true, "hilos": nucleo.sincronizar_espacio(lista, reemplazar, &req["flujos"]) });
        }
        "hilos" => return json!({ "ok": true, "hilos": nucleo.hilos() }),
        "fijar_modo_techo" => {
            return match nucleo.fijar_modo_techo_con_modo(
                req["hiloId"].as_str().unwrap_or(""),
                req["modoTecho"].as_str().unwrap_or(""),
                req["actualizarModo"].as_bool() == Some(true),
            ) {
                Ok(h) => json!({ "ok": true, "hilo": h }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "autorizar_mcp" => {
            return match nucleo.autorizar_mcp(
                req["accionMcp"].as_str().unwrap_or(""),
                &req["datos"],
                req["hiloId"].as_str(),
                req["hayCorridaHttpViva"].as_bool().unwrap_or(false),
            ) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "registrar_permiso" => {
            return match serde_json::from_value::<PermisoPendiente>(req["permiso"].clone()) {
                Ok(p) => {
                    let d = nucleo.registrar_permiso(p);
                    json!({ "ok": true, "autoAprobado": d == DecisionPermiso::AutoAprobado })
                }
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            }
        }
        "permisos_pendientes" => return json!({ "ok": true, "permisos": nucleo.permisos.listar() }),
        "responder_permiso_gui" => {
            return match nucleo.permisos.responder_persona(req["id"].as_str().unwrap_or(""), req["permitir"].as_bool().unwrap_or(false)) {
                Ok(p) => json!({ "ok": true, "permiso": p }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "responder_permiso" => {
            return match nucleo.responder_permiso_agente(
                req["id"].as_str().unwrap_or(""),
                req["respondedorHilo"].as_str().unwrap_or(""),
                req["permitir"].as_bool().unwrap_or(false),
            ) {
                Ok(p) => json!({ "ok": true, "permiso": p }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "reclamar_hilo" => return nucleo.reclamar_hilo(req),
        "liberar_hilo" => return nucleo.liberar_hilo(
            req["hiloId"].as_str().unwrap_or(""), req["generacion"].as_u64(), req["pid"].as_u64(),
            req["forzar"].as_bool() == Some(true), pid_par,
        ),
        "propietario" => return nucleo.propietario(req["hiloId"].as_str().unwrap_or("")),
        "publicar_evento_motor" => {
            let propietarios = req["generacionPropietario"].as_u64().map(|_| mutex(&nucleo.propietarios_hilo));
            if let Some(p) = propietarios.as_ref().and_then(|p| p.get(req["hilo"].as_str().unwrap_or(""))) {
                if Some(p.generacion) != req["generacionPropietario"].as_u64() || Some(u64::from(p.pid)) != req["pidPropietario"].as_u64() {
                    return json!({ "ok": false, "error": "El propietario del hilo cambió" });
                }
            }
            drop(propietarios);
            let Some(gen) = req["gen"].as_u64() else {
                return json!({ "ok": false, "error": "Falta gen del motor" });
            };
            return nucleo.publicar_evento_motor(
                req["hilo"].as_str().unwrap_or(""),
                gen,
                req["eventoId"].as_str().unwrap_or(""),
                &req["ev"],
            );
        }
        "watchdog_estado" => {
            let mut procesos = nucleo.watchdog.resumen();
            if let Some(lista) = procesos.as_array_mut() {
                lista.extend(nucleo.claude_alojado.resumen());
            }
            return json!({"ok":true,"procesos":procesos});
        }
        "actividad" => {
            let mut v = nucleo.conteo_actividad();
            v["ok"] = json!(true);
            return v;
        }
        _ => {}
    }
    procesar_comando_legacy(nucleo, accion, req)
}

fn procesar_comando_legacy(nucleo: &Arc<NucleoDaemon>, accion: &str, req: &Value) -> Value {
    let ciclo = (accion == "eliminar_sesion").then(|| mutex(&nucleo.tareas.ciclo_boveda));
    let gen_alojada = ciclo.as_ref().and_then(|_| {
        nucleo.gen_alojado(req["sesionId"].as_str().unwrap_or("").trim())
    });
    let mut g = mutex(&nucleo.estado);
    g.evaluar_zeroize_por_inactividad(nucleo.actividad_en_continuidad());
    match accion {
        "estado" => {
            let lista: Vec<SesionSupervisadaDaemon> = g.sesiones.values().map(|c| c.meta.clone()).collect();
            json!({
                "ok": true,
                "pid": std::process::id(),
                "iniciadoMs": g.iniciado_ms,
                "uptimeSegs": (ahora_ms().saturating_sub(g.iniciado_ms)) / 1000,
                "bloqueado": g.bloqueado,
                "politicaBloqueo": g.politica_bloqueo,
                "memoriaEfimeraActiva": g.dek.is_some(),
                "sesionesActivas": g.sesiones_trabajando(),
                "totalSesiones": lista.len(),
                "sesiones": lista,
                "conexionesVivas": nucleo.conexiones_vivas.load(Ordering::SeqCst),
            })
        }
        "registrar_sesion" => {
            if g.bloqueado {
                return json!({ "ok": false, "error": "DAEMON_LOCKED: No se admiten sesiones ni acciones nuevas mientras la bóveda está bloqueada." });
            }
            let sid = req["sesionId"].as_str().unwrap_or("").trim();
            if sid.is_empty() {
                return json!({ "ok": false, "error": "Falta sesionId" });
            }
            g.ultimo_activo_en = Instant::now();
            let ahora = ahora_ms();
            let entry = g.sesiones.entry(sid.to_owned()).or_insert_with(|| ContenedorSesion::nueva(
                sid, req["proveedor"].as_str().unwrap_or("claude"), req["cwd"].as_str().unwrap_or(""),
            ));
            if let Some(tit) = req["titulo"].as_str().filter(|s| !s.is_empty()) {
                entry.meta.titulo = tit.to_owned();
            }
            if entry.alojada && entry.meta.pid_hijo.is_some() {
                entry.meta.actualizado_ms = ahora;
                return json!({ "ok": true, "sesion": entry.sesion_json(entry.estado_alojada()) });
            }
            if let Some(est) = req["estado"].as_str() {
                entry.meta.estado = est.to_owned();
            }

            if let Some(p) = req["proveedor"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if entry.meta.proveedor != p {
                    entry.meta.proveedor = p.to_owned();
                    entry.meta.pid_hijo = None;
                }
            }
            if let Some(c) = req["cwd"].as_str().filter(|s| !s.is_empty()) {
                entry.meta.cwd = c.to_owned();
            }
            if !req["pidHijo"].is_null() {
                entry.meta.pid_hijo = req["pidHijo"].as_u64().map(|v| v as u32);
            }
            entry.meta.actualizado_ms = ahora;
            json!({ "ok": true, "sesion": entry.meta })
        }
        "publicar_evento" => {
            let sid = req["sesionId"].as_str().unwrap_or("").trim().to_owned();
            if g.bloqueado && g.politica_bloqueo == "cierre_hermetico" {
                return json!({ "ok": false, "error": "DAEMON_HERMETIC_LOCK" });
            }
            let bloqueado = g.bloqueado;
            let Some(cont) = g.sesiones.get_mut(&sid) else {
                if bloqueado {
                    return json!({ "ok": false, "error": "DAEMON_LOCKED: Sesión no autorizada antes del bloqueo" });
                }
                return json!({ "ok": false, "error": "Sesión no encontrada en daemon" });
            };
            let tipo = req["tipo"].as_str().unwrap_or("delta");
            if matches!(tipo, "turno_fin" | "terminado") {
                return json!({ "ok": false, "error": "El daemon genera los cierres a partir de eventos del motor" });
            }
            let seq = nucleo.bus.publicar(&format!("hilo:{sid}"), tipo, req["payload"].clone());
            cont.meta.ultimo_seq = seq;
            cont.meta.actualizado_ms = ahora_ms();
            g.ultimo_activo_en = Instant::now();
            json!({ "ok": true, "seq": seq })
        }
        "drenar_eventos" | "eventos_desde" => {
            if g.bloqueado {
                return json!({ "ok": false, "error": "DAEMON_LOCKED: Desbloquea la bóveda para leer eventos del búfer." });
            }
            let clave = if accion == "eventos_desde" { "hilo" } else { "sesionId" };
            let sid = req[clave].as_str().unwrap_or("").trim();
            let desde = req["desdeSeq"].as_u64().unwrap_or(0);
            let Some(cont) = g.sesiones.get(sid) else {
                return json!({ "ok": true, "eventos": [], "ultimoSeq": 0, "truncado": false, "sesion": null, "instantanea": null });
            };
            let (eventos, truncado) = nucleo.bus.eventos_canal(&format!("hilo:{sid}"), desde);
            let estado = if cont.alojada { cont.estado_alojada() } else { &cont.meta.estado };
            json!({
                "ok": true,
                "sesion": cont.sesion_json(estado),
                "ultimoSeq": cont.meta.ultimo_seq,
                "eventos": eventos,
                "truncado": truncado,
                "instantanea": if accion == "eventos_desde" { cont.instantanea(estado) } else { Value::Null },
            })
        }
        "eliminar_sesion" => {
            if g.bloqueado {
                return json!({ "ok": false, "error": "DAEMON_LOCKED: No se permite eliminar sesiones con la bóveda bloqueada." });
            }
            let sid = req["sesionId"].as_str().unwrap_or("").trim();
            if gen_alojada.is_some() && g.sesiones.get(sid).is_some_and(|c| c.chat_id.is_some()) {
                return json!({ "ok": false, "error": "Cierra el motor alojado antes de eliminar la sesión" });
            }
            g.sesiones.remove(sid);
            mutex(&nucleo.bus.canales).remove(&format!("hilo:{sid}"));
            json!({ "ok": true })
        }
        "apagar" => {
            g.apagando = true;
            g.bloqueado = true;
            g.dek = None;
            drop(g);
            nucleo.watchdog.bloquear_relanzamientos();
            nucleo.detener.store(true, Ordering::SeqCst);
            json!({ "ok": true, "apagando": true })
        }
        _ => json!({ "ok": false, "error": format!("Acción desconocida en daemon: {accion}") }),
    }
}

fn conectar_daemon(sock_path: &Path) -> Result<UnixStream, String> {
    let stream = UnixStream::connect(sock_path).map_err(|e| format!("Daemon no conectado: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    verificar_peer_mismo_uid(&stream)?;
    Ok(stream)
}

pub(super) fn vigilar_proxy_sala(sock: &Path, puerto: u16) -> Result<UnixStream, String> {
    let token = sock.parent().and_then(|d| leer_gui_token_en(&d.join("gui.token")))
        .map(Zeroizing::new).ok_or("No está disponible la autorización del daemon")?;
    let mut s = conectar_daemon(sock)?;
    s.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    let req = json!({"accion":"vigilar_proxy_sala","puerto":puerto,"guiToken":&*token});
    writeln!(s, "{req}").map_err(|e| e.to_string())?;
    let mut linea = String::new();
    BufReader::new(&mut s).read_line(&mut linea).map_err(|e| e.to_string())?;
    if !serde_json::from_str::<Value>(&linea).is_ok_and(|r| r["ok"] == true) {
        return Err("La autorización del proxy de sala no está disponible".into());
    }
    s.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(s)
}

fn respuesta_daemon(mut stream: UnixStream) -> Result<Value, String> {
    stream.flush().map_err(|e| e.to_string())?;
    let mut resp = String::new();
    BufReader::new(stream).read_line(&mut resp).map_err(|e| e.to_string())?;
    serde_json::from_str(resp.trim()).map_err(|e| format!("Respuesta inválida del daemon: {e}"))
}

pub fn enviar_comando_socket(sock_path: &Path, comando: &Value) -> Result<Value, String> {
    let mut stream = conectar_daemon(sock_path)?;
    if publica_sala_con_tunel(comando) {
        stream.set_read_timeout(Some(PLAZO_PUBLICAR_SALA_CON_TUNEL + Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
    } else if let Some(plazo) = plazo_motor_gemini(comando) {
        stream.set_read_timeout(Some(plazo + Duration::from_secs(2))).map_err(|e| e.to_string())?;
    } else if let Some(espera) = espera_peticion_flujo(comando) {
        stream.set_read_timeout(Some(espera + PLAZO_PETICION + Duration::from_secs(2))).map_err(|e| e.to_string())?;
    } else if comando["accion"] == "actividad" {
        let plazo = Some(Duration::from_millis(500));
        stream.set_read_timeout(plazo).map_err(|e| e.to_string())?;
        stream.set_write_timeout(plazo).map_err(|e| e.to_string())?;
    }
    serde_json::to_writer(&mut stream, comando).map_err(|e| e.to_string())?;
    stream.write_all(b"\n").map_err(|e| e.to_string())?;
    respuesta_daemon(stream)
}

pub fn desbloquear_daemon_con_dek(sock: &Path, dek: &Zeroizing<[u8; 32]>) -> Result<Value, String> {
    let token = sock.parent().and_then(|d| leer_gui_token_en(&d.join("gui.token")))
        .ok_or("DAEMON_GUI_TOKEN: no está disponible la capacidad de la GUI")?;
    let mut codificada = Zeroizing::new([0; 44]);
    let n = BASE64.encode_slice(dek.as_slice(), &mut codificada[..]).map_err(|e| e.to_string())?;
    let mut stream = conectar_daemon(sock)?;
    stream.write_all(br#"{"accion":"desbloquear","guiToken":"#).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut stream, &token).map_err(|e| e.to_string())?;
    stream.write_all(br#","dek":""#).map_err(|e| e.to_string())?;
    stream.write_all(&codificada[..n]).map_err(|e| e.to_string())?;
    stream.write_all(b"\"}\n").map_err(|e| e.to_string())?;
    respuesta_daemon(stream)
}

pub fn enviar_comando_privilegiado(sock_path: &Path, comando: &Value) -> Result<Value, String> {
    let mut c = comando.clone();
    if c.get("guiToken").is_none() {
        if let Some(t) = sock_path.parent().and_then(|d| leer_gui_token_en(&d.join("gui.token"))) {
            c["guiToken"] = json!(t);
        }
    }
    let campo = match c["accion"].as_str() {
        Some("cola_estado") => "items",
        Some("motor_ordenes") => "ordenes",
        _ => return enviar_comando_socket(sock_path, &c),
    };
    c["aceptaC12"] = json!(true);
    let mut r = enviar_comando_socket(sock_path, &c)?;
    contenido_envio::recibir_gui(sock_path.parent().ok_or("Falta run")?, &mut r, campo)?;
    Ok(r)
}

pub fn asegurar_daemon_activo() -> Result<Value, String> {
    let sock = ruta_socket_daemon();
    if let Ok(st) = enviar_comando_socket(&sock, &json!({ "accion": "ping" })) {
        if st["ok"] == json!(true) {
            return Ok(st);
        }
    }

    let _ = carpeta_run_privada(&sistema::soporte());
    let exe = std::env::current_exe().map_err(|e| format!("No se pudo resolver binario actual: {e}"))?;
    Command::new(exe)
        .arg("--daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("No se pudo lanzar indeev-coded --daemon: {e}"))?;

    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(40));
        if let Ok(st) = enviar_comando_socket(&sock, &json!({ "accion": "ping" })) {
            if st["ok"] == json!(true) {
                if let Some(auth) = super::auth::global().filter(|auth| !auth.esta_bloqueada()) {
                    let _ = auth.entregar_dek_daemon(&sock);
                }
                return Ok(st);
            }
        }
    }
    Err("El daemon indeev-coded no respondió tras iniciar".into())
}

pub fn comando_daemon(comando: Value) -> Result<Value, String> {
    let sock = ruta_socket_daemon();
    if let Ok(r) = enviar_comando_privilegiado(&sock, &comando) {
        return Ok(r);
    }
    let _ = asegurar_daemon_activo()?;
    enviar_comando_privilegiado(&sock, &comando)
}

pub(crate) struct PropietarioMotorGui {
    pub(crate) generacion: u64,
    pub(crate) motor: String,
}

type ReservaMotorGui = Arc<tokio::sync::Mutex<Option<PropietarioMotorGui>>>;

#[derive(Default)]
pub(crate) struct PropietariosMotorGui {
    hilos: Mutex<HashMap<String, ReservaMotorGui>>,
    generacion: AtomicU64,
}

impl PropietariosMotorGui {
    pub(crate) async fn bloquear_hilo(&self, hilo: &str) -> tokio::sync::OwnedMutexGuard<Option<PropietarioMotorGui>> {
        let puerta = {
            let mut hilos = mutex(&self.hilos);
            hilos.retain(|_, reserva| Arc::get_mut(reserva).is_none_or(|r| r.get_mut().is_some()));
            hilos.entry(hilo.to_owned()).or_default().clone()
        };
        puerta.lock_owned().await
    }

    pub(crate) fn siguiente_generacion(&self) -> u64 {
        self.generacion.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) fn sembrar_generacion(&self, minimo: u64) {
        self.generacion.fetch_max(minimo, Ordering::Relaxed);
    }
}

pub(crate) async fn rereclamar_hilos_desde_gui(
    socket: &Path,
    propietarios: &PropietariosMotorGui,
    auth: &Arc<super::auth::MotorAuth>,
    sigue_vivo: impl Fn(&str, &str) -> bool,
    token_de_hilo: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut hilos: Vec<_> = mutex(&propietarios.hilos).keys().cloned().collect();
    hilos.sort_unstable();
    let mut rechazados = Vec::new();
    for hilo in hilos {
        let mut reserva = propietarios.bloquear_hilo(&hilo).await;
        let Some(propietario) = reserva.as_ref() else { continue; };
        if !sigue_vivo(&hilo, &propietario.motor) {
            *reserva = None;
            continue;
        }
        let generacion = propietario.generacion;
        let motor = propietario.motor.clone();
        let id = hilo.clone();
        let token = token_de_hilo(&hilo).map(Zeroizing::new);
        let auth = auth.clone();
        let socket = socket.to_path_buf();
        let resultado = tokio::task::spawn_blocking(move || {
            reclamar_hilo_desde_gui_en(
                &socket, &id, &motor, generacion, token.as_deref().map(String::as_str), &auth,
            )
        }).await.map_err(|e| e.to_string()).and_then(|r| r);
        if let Err(e) = resultado {
            rechazados.push((hilo, e));
        }
    }
    rechazados
}

pub(crate) fn reclamar_hilo_desde_gui(
    hilo: &str, motor: &str, generacion: u64, token: Option<&str>, auth: &super::auth::MotorAuth,
) -> Result<(), String> {
    reclamar_hilo_desde_gui_en(&ruta_socket_daemon(), hilo, motor, generacion, token, auth)
}

fn reclamar_hilo_desde_gui_en(
    socket: &Path, hilo: &str, motor: &str, generacion: u64, token: Option<&str>, auth: &super::auth::MotorAuth,
) -> Result<(), String> {
    let req = json!({
        "accion": "reclamar_hilo", "hiloId": hilo, "motor": motor, "pid": std::process::id(), "generacion": generacion,
    });
    let mut resp = enviar_comando_privilegiado(socket, &req)?;
    if resp["error"] == "DAEMON_LOCKED" && !auth.esta_bloqueada() && auth.entregar_dek_daemon(socket)?.get("ok") == Some(&json!(true)) {
        resp = enviar_comando_privilegiado(socket, &req)?;
    }
    if resp["ok"] != true && resp["propietario"]["pid"].as_u64() == Some(u64::from(std::process::id())) {
        let liberar = json!({ "accion": "liberar_hilo", "hiloId": hilo, "forzar": true });
        if enviar_comando_privilegiado(socket, &liberar).is_ok_and(|r| r["ok"] == true) {
            resp = enviar_comando_privilegiado(socket, &req)?;
        }
    }
    if resp["ok"] != true {
        return Err(resp["error"].as_str().unwrap_or("El daemon rechazó la reserva del hilo").to_owned());
    }
    if let Some(token) = token {
        registrar_token_hilo_en(socket, hilo, token);
    }
    Ok(())
}

fn registrar_token_hilo_en(socket: &Path, hilo: &str, token: &str) {
    let _ = enviar_comando_privilegiado(socket, &json!({
        "accion": "registrar_tokens_hilo", "reemplazar": false, "tokens": [{ "hiloId": hilo, "token": token }],
    }));
}

pub(crate) fn liberar_hilo_desde_gui(hilo: &str, generacion: u64) {
    let _ = enviar_comando_privilegiado(&ruta_socket_daemon(), &json!({
        "accion": "liberar_hilo", "hiloId": hilo, "pid": std::process::id(), "generacion": generacion,
    }));
}

fn id_emisor_gui() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(token_nuevo_hex)
}

pub(crate) struct EventosMotorGui(std::sync::mpsc::Sender<Value>, AtomicU64, Option<Mutex<observacion::Legado>>);

const MAX_REINTENTOS_PERMISO: usize = 128;
const VIGENCIA_REINTENTO_PERMISO: Duration = Duration::from_secs(24 * 60 * 60);

impl EventosMotorGui {
    pub(crate) fn nuevo(avisos: EmisorEventos) -> Self {
        Self::nuevo_en(ruta_socket_daemon(), avisos)
    }

    fn nuevo_en(socket: PathBuf, avisos: EmisorEventos) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        std::thread::spawn(move || {
            let mut pendientes = VecDeque::<(Instant, Value)>::new();
            let intervalo = Duration::from_millis(500);
            let mut siguiente = Instant::now() + intervalo;
            loop {
                let espera = siguiente.saturating_duration_since(Instant::now());
                match rx.recv_timeout(espera) {
                    Ok(evento) => {
                        let tipo = evento["ev"]["tipo"].as_str().unwrap_or("");
                        if matches!(tipo, "permiso_cancelado" | "turno" | "terminado") {
                            pendientes.retain(|(_, p)| {
                                let mismo_turno = p["hilo"] == evento["hilo"] && p["gen"] == evento["gen"];
                                let misma_solicitud = p["ev"]["request_id"] == evento["ev"]["request_id"];
                                !mismo_turno || (tipo == "permiso_cancelado" && !misma_solicitud)
                            });
                        }
                        if !Self::entregar_evento(&socket, &evento) && matches!(tipo, "permiso" | "permiso_cancelado") {
                            if pendientes.len() == MAX_REINTENTOS_PERMISO {
                                if let Some((_, omitido)) = pendientes.pop_front() {
                                    let aviso = json!({
                                        "hiloId": omitido["hilo"], "gen": omitido["gen"],
                                        "requestId": omitido["ev"]["request_id"], "motivo": "cola_llena",
                                    });
                                    super::bitacora::seguridad("warn", "daemon", "permiso_no_entregado",
                                        "sistema", "cola_llena", aviso.clone());
                                    avisos.emitir_valor("permiso_no_entregado", aviso);
                                }
                            }
                            pendientes.push_back((Instant::now() + VIGENCIA_REINTENTO_PERMISO, evento.clone()));
                        }
                        if tipo == "terminado" {
                            if let (Some(hilo), Some(gen)) = (evento["hilo"].as_str(), evento["generacionPropietario"].as_u64()) {
                                let _ = enviar_comando_privilegiado(&socket, &json!({"accion":"liberar_hilo","hiloId":hilo,
                                    "pid":std::process::id(),"generacion":gen}));
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                if Instant::now() >= siguiente {
                    pendientes.retain(|(vence, p)| *vence > Instant::now() && !Self::entregar_evento(&socket, p));
                    siguiente = Instant::now() + intervalo;
                }
            }
        });
        Self(tx, AtomicU64::new(0), tel::habilitada().then(Mutex::default))
    }

    pub(crate) fn durable(salida:Arc<SalidaApp>, denegar:Arc<dyn Fn(String,String)+Send+Sync>) -> Self {
        let socket=ruta_socket_daemon();
        let (tx,rx)=std::sync::mpsc::channel::<Value>();
        std::thread::spawn(move || {
            loop {
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(mut ev) => {
                        let curso=salida.reenviar(&socket,&*denegar);
                        let tipo=ev["ev"]["tipo"].as_str().unwrap_or("").to_owned();
                        let resultado=curso.then(||enviar_comando_privilegiado(&socket,&ev).ok()).flatten();
                        if resultado.as_ref().is_some_and(|r|Self::evento_aceptado(r,&ev)) {continue;}
                        if resultado.is_some_and(|r|r["error"]=="DIARIO_LLENO") {
                            if tipo=="permiso" {
                                if let (Some(h),Some(id))=(ev["hilo"].as_str(),ev["ev"]["request_id"].as_str()) {denegar(h.into(),id.into());}
                            }
                            continue;
                        }
                        if !matches!(tipo.as_str(),"permiso"|"permiso_cancelado"|"turno"|"terminado"|"iniciado") {continue;}
                        if matches!(tipo.as_str(),"turno"|"terminado") {
                            ev["ev"]=json!({"tipo":tipo,"ok":ev["ev"]["ok"],"motivo":ev["ev"]["motivo"]});
                        } else if tipo=="iniciado" {ev["ev"]=json!({"tipo":"iniciado"});}
                        let permiso=(tipo=="permiso").then(||(ev["hilo"].as_str().unwrap_or("").to_owned(),
                            ev["ev"]["request_id"].as_str().unwrap_or("").to_owned()));
                        if salida.encolar(ev).is_err() {
                            if let Some((h,id))=permiso {denegar(h,id);}
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {salida.reenviar(&socket,&*denegar);}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self(tx, AtomicU64::new(0), tel::habilitada().then(Mutex::default))
    }

    fn entregar_evento(socket: &Path, evento: &Value) -> bool {
        enviar_comando_privilegiado(socket, evento).is_ok_and(|r| Self::evento_aceptado(&r,evento))
    }

    fn evento_aceptado(r:&Value,evento:&Value)->bool {
        r["ok"] == true
            || r["error"] == "El propietario del hilo cambió"
            || r["error"] == "DAEMON_HERMETIC_LOCK"
            || (evento["ev"]["tipo"] == "permiso_cancelado" && matches!(r["error"].as_str(),
                Some("Permiso no encontrado" | "El permiso ya no está pendiente" | "El permiso expiró")))
    }

    pub(crate) fn observar_envio_local(&self,hilo:&str,id:Option<&str>){
        if let Some(legado)=&self.2 {mutex(legado).vincular(hilo,id);}
    }

    pub(crate) fn publicar(&self, payload: &Value, generacion_propietario: Option<u64>) {
        let id = self.1.fetch_add(1, Ordering::Relaxed);
        let mut evento=json!({
            "accion": "publicar_evento_motor",
            "hilo": payload["hilo"],
            "gen": payload["gen"],
            "ev": payload["ev"],
            "eventoId": format!("gui-{}-{id}", id_emisor_gui()),
            "generacionPropietario": generacion_propietario,
            "pidPropietario": std::process::id(),
        });
        if let (Some(legado),Some(h),Some(gen),Some(tipo))=(&self.2,payload["hilo"].as_str(),payload["gen"].as_u64(),payload["ev"]["tipo"].as_str()){
            if let Some(clave)=mutex(legado).clave(h,gen,tipo){evento["ev"]["claveOperativa"]=json!(clave);}
        }
        let _=self.0.send(evento);
    }
}

pub fn detener_daemon_si_activo() {
    let sock = ruta_socket_daemon();
    if sock.exists() {
        let _ = enviar_comando_privilegiado(&sock, &json!({ "accion": "apagar" }));
    }
}

pub fn apagar_todo_daemon() -> Result<Value, String> {
    enviar_comando_privilegiado(&ruta_socket_daemon(), &json!({ "accion": "apagar_todo" }))
}

pub fn hidratar_gui(desde_seqs: Option<HashMap<String, u64>>) -> Result<Value, String> {
    comando_daemon(json!({ "accion": "hidratar_gui", "desdeSeqs": desde_seqs.unwrap_or_default() }))
}

pub fn suscribir_eventos_daemon(sock_path: &Path, mut al_evento: impl FnMut(Value) -> bool) -> Result<(), String> {
    suscribir_eventos_daemon_con_inicio(sock_path, || {}, &mut al_evento)
}

pub(crate) fn suscribir_eventos_daemon_con_inicio(
    sock_path: &Path, al_conectar: impl FnOnce(), mut al_evento: impl FnMut(Value) -> bool,
) -> Result<(), String> {
    let mut stream = UnixStream::connect(sock_path).map_err(|e| format!("Daemon no conectado: {e}"))?;
    verificar_peer_mismo_uid(&stream)?;
    let token = sock_path.parent().and_then(|d| leer_gui_token_en(&d.join("gui.token"))).unwrap_or_default();
    writeln!(stream, "{}", json!({ "accion": "suscribir_eventos", "guiToken": token })).map_err(|e| e.to_string())?;
    let mut lector = BufReader::new(stream);
    let mut primera = String::new();
    lector.read_line(&mut primera).map_err(|e| e.to_string())?;
    let r: Value = serde_json::from_str(primera.trim()).map_err(|e| format!("Respuesta inválida del daemon: {e}"))?;
    if r["ok"] != json!(true) {
        return Err(r["error"].as_str().unwrap_or("suscripción rechazada").to_owned());
    }
    al_conectar();
    for linea in lector.lines() {
        let Ok(l) = linea else { break };
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        if !al_evento(v) {
            break;
        }
    }
    Ok(())
}
