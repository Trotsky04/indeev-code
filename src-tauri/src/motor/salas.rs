//! Salas compartidas entre anfitrión e invitado, aisladas y cifradas.

#![forbid(unsafe_code)]

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha384};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Write;
use std::net::UdpSocket;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use super::emisor::EmisorEventos;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::cripto_pq::{
    b64url_decode, b64url_encode, crear_solicitud_hello_cliente, csprng_bytes,
    finalizar_handshake_cliente, ip_es_privada_o_reservada, parsear_enlace_sala_con_opciones,
    preparar_handshake_cliente, HelloPublicoPq, IdentidadHostPq, RespuestaHandshakePq,
    SesionCifradaPq, SobreCifradoPq, SolicitudHandshakePq, SolicitudHelloPq, JS_CLIENTE_CRIPTO_PQ,
    PROTOCOLO_PQ,
};
use zeroize::Zeroizing;
use super::{contenido, extras, sistema};

mod tunel;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_JSON_CIFRADO: usize = 128 * 1024;
const MAX_BODY_APORTE_CIFRADO: usize = 8 * 1024 * 1024;
const MAX_ARCHIVO_BYTES_DEFAULT: usize = 5 * 1024 * 1024;
const MAX_TOTAL_APORTES_SALA: usize = 25 * 1024 * 1024;
const MAX_ARCHIVOS_POR_SALA: usize = 24;
const MAX_SESIONES_INVITADOS: usize = 10;
const MAX_EVENTOS_MEMORIA: usize = 600;
const PLAZO_FINAL_SALA: Duration = Duration::from_secs(4);

fn ahora_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn validar_sala_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.len() < 6 || s.len() > 56 {
        return Err("Identificador de sala fuera de longitud permitida (6..56)".into());
    }
    if s.starts_with('.') || s.starts_with('-') || s.contains("..") {
        return Err("Identificador de sala inválido".into());
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Identificador de sala contiene caracteres no permitidos".into());
    }
    Ok(s.to_owned())
}

pub fn generar_sala_id() -> Result<String, String> {
    let rnd = csprng_bytes::<10>()?;
    Ok(format!("sala_{}", hex::encode(rnd)))
}

pub fn dir_raiz_sala(sala_id: &str) -> Result<PathBuf, String> {
    dir_raiz_sala_en(&sistema::soporte(), sala_id)
}

pub(super) fn dir_raiz_sala_en(base: &Path, sala_id: &str) -> Result<PathBuf, String> {
    let id = validar_sala_id(sala_id)?;
    Ok(base.join("salas").join(id))
}

pub fn dir_workspace_sala(sala_id: &str) -> Result<PathBuf, String> {
    Ok(dir_raiz_sala(sala_id)?.join("workspace"))
}

fn sanitizar_nombre_aporte(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("aporte.txt");
    let limpio: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let sin_puntos_ini = limpio.trim_start_matches('.').trim_start_matches('-');
    let rec: String = sin_puntos_ini.chars().take(64).collect();
    if rec.is_empty() {
        "aporte.txt".into()
    } else {
        rec
    }
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for &b in s.as_bytes() {
        if matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn ip_lan_local() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() {
        None
    } else {
        Some(ip.to_string())
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct ConfigSalaHost {
    pub sala_id: Option<String>,
    pub epoch: Option<u64>,
    pub titulo: String,
    pub proyecto_nombre: String,
    pub mision: String,
    pub capsula_contexto: String,
    pub reglas: String,
    pub limitaciones: String,
    pub max_turnos: Option<u32>,
    pub max_archivo_mb: Option<u32>,
    pub auto_off_min: Option<u32>,
    #[serde(default)]
    pub plazo: super::vigencia_publica::Plazo,
    pub modo_tunel: Option<String>,
    pub permitir_lan: Option<bool>,
    #[serde(default)]
    pub historial_inicial: Vec<EventoSala>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct EventoSala {
    pub seq: u64,
    pub ts_ms: u64,
    pub tipo: String,
    pub autor: String,
    pub texto: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archivo: Option<Value>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct ParcialVivoSala {
    pub turno_seq: u64,
    pub texto: String,
    pub estado: String,
}

pub(super) struct TurnoInvitado {
    pub evento: EventoSala,
    pub nota: Option<String>,
}

pub(super) struct CanalAnfitrion {
    pub turnos: tokio::sync::mpsc::Sender<TurnoInvitado>,
    pub vigente: tokio::sync::watch::Receiver<bool>,
}

struct SalaHostViva {
    sala_id: String,
    epoch: Mutex<u64>,
    cfg: Mutex<ConfigSalaHost>,
    workspace: PathBuf,
    publico: AtomicBool,
    identidad_pq: Mutex<Option<Arc<IdentidadHostPq>>>,
    sesiones: Mutex<HashMap<String, Arc<SesionCifradaPq>>>,
    eventos: Mutex<Vec<EventoSala>>,
    sig_seq: AtomicU64,
    parcial_vivo: Mutex<Option<ParcialVivoSala>>,
    agente_ocupado: AtomicBool,
    plazo_apagado_claude: Arc<AtomicBool>,
    turnos_usados: AtomicU64,
    bytes_aportes: AtomicU64,
    num_aportes: AtomicU64,
    fallos_por_ip: Mutex<HashMap<String, VecDeque<Instant>>>,
    rpm_por_ip: Mutex<HashMap<String, VecDeque<Instant>>>,
    ventana_rpm: Mutex<VecDeque<Instant>>,
    ultimo_uso_ms: AtomicU64,

    vencimiento: Mutex<Option<Arc<u64>>>,
    puerto_local: Mutex<u16>,
    url_web_base: Mutex<String>,
    nivel_ssl: Mutex<String>,
    aviso_tunel: Mutex<Option<String>>,
    detener_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    tunel_child: Mutex<Option<tokio::process::Child>>,
    verificacion: Mutex<Option<tunel::Verificacion>>,
    admision: Mutex<Option<CanalAnfitrion>>,
}

struct ConexionInvitadoViva {
    sala_id: String,
    url_base_sala: String,
    epoch: Option<u64>,
    sesion: Arc<SesionCifradaPq>,
    tx_lock: tokio::sync::Mutex<()>,
    bienvenida: Mutex<Value>,
    offline: AtomicBool,
}

#[derive(Default)]
pub(super) struct OperacionesSala(Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>);

impl OperacionesSala {
    pub(super) async fn bloquear(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let operacion = {
            let mut salas = self.0.lock().unwrap();
            salas.retain(|_, operacion| operacion.strong_count() > 0);
            if let Some(operacion) = salas.get(id).and_then(Weak::upgrade) {
                operacion
            } else {
                let operacion = Arc::new(tokio::sync::Mutex::new(()));
                salas.insert(id.to_owned(), Arc::downgrade(&operacion));
                operacion
            }
        };
        operacion.lock_owned().await
    }
}

#[derive(Default)]
pub struct MotorSalas {
    base_anfitrion: Option<PathBuf>,
    operaciones: OperacionesSala,
    salas_host: Mutex<HashMap<String, Arc<SalaHostViva>>>,
    invitados: Mutex<HashMap<String, Arc<ConexionInvitadoViva>>>,
    psk_mem_fallback: Mutex<HashMap<String, Zeroizing<[u8; 32]>>>,
}

impl MotorSalas {
    pub(super) fn cantidad_publicas(&self) -> usize {
        self.salas_host.lock().unwrap().values().filter(|s| s.publico.load(Ordering::Acquire)).count()
    }

    pub(crate) fn tiene_anfitrion(&self, sala_id: &str) -> bool {
        self.salas_host.lock().unwrap().contains_key(sala_id)
    }

    pub(crate) fn plazo_apagado_claude(&self, id: &str) -> Option<Arc<AtomicBool>> {
        self.salas_host.lock().unwrap().get(id).map(|s| s.plazo_apagado_claude.clone())
    }

    pub(super) fn anfitrion_en(base: &Path) -> Self {
        Self { base_anfitrion: Some(base.to_path_buf()), ..Self::default() }
    }

    fn raiz_anfitrion(&self, sala_id: &str) -> Result<PathBuf, String> {
        let raiz = match &self.base_anfitrion {
            Some(base) => dir_raiz_sala_en(base, sala_id)?,
            None => dir_raiz_sala(sala_id)?,
        };

        for ruta in [raiz.parent().unwrap(), &raiz, &raiz.join("workspace"), &raiz.join("workspace/aportes")] {
            match fs::symlink_metadata(ruta) {
                Ok(m) if !m.is_dir() || m.file_type().is_symlink() => return Err("Directorio de sala inválido".into()),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(raiz)
    }

    pub(super) fn leer_imagen_anfitrion(&self, sala_id: &str, ruta: &str) -> Result<Option<Value>, String> {
        leer_imagen_aporte_en(&self.raiz_anfitrion(sala_id)?.join("workspace"), ruta)
    }

    pub fn cerrar_todo(&self) {
        let salas: Vec<Arc<SalaHostViva>> = self.salas_host.lock().unwrap().values().cloned().collect();
        for s in salas {
            apagar_recursos_red_sala(&s);
        }
        if self.base_anfitrion.is_some() {
            self.psk_mem_fallback.lock().unwrap().clear();
        }
        self.invitados.lock().unwrap().clear();
    }

    fn clave_llavero(sala_id: &str) -> String {
        format!("sala:{sala_id}")
    }

    fn cargar_o_crear_psk(
        &self,
        sala_id: &str,
        rotar: bool,
        usar_llavero: bool,
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        let clave = Self::clave_llavero(sala_id);
        if !rotar {
            if let Some(m) = self.psk_mem_fallback.lock().unwrap().get(sala_id).cloned() {
                return Ok(m);
            }
            if usar_llavero {
                if let Some(guardado) = extras::secreto_leer(&clave).map(Zeroizing::new) {
                    if let Ok(vec) = b64url_decode(&guardado).map(Zeroizing::new) {
                        if vec.len() == 32 {
                            let mut arr = Zeroizing::new([0u8; 32]);
                            arr.copy_from_slice(&vec);
                            self.psk_mem_fallback
                                .lock()
                                .unwrap()
                                .insert(sala_id.to_owned(), arr.clone());
                            return Ok(arr);
                        }
                    }
                }
            }
        }
        let nuevo = Zeroizing::new(csprng_bytes::<32>()?);
        if usar_llavero {
            let b64 = Zeroizing::new(b64url_encode(&*nuevo));
            let _ = extras::secreto_guardar(&clave, &b64);
        }
        self.psk_mem_fallback
            .lock()
            .unwrap()
            .insert(sala_id.to_owned(), nuevo.clone());
        Ok(nuevo)
    }

    fn borrar_psk(&self, sala_id: &str, usar_llavero: bool) {
        self.psk_mem_fallback.lock().unwrap().remove(sala_id);
        if usar_llavero {
            let _ = extras::secreto_borrar(&Self::clave_llavero(sala_id));
        }
    }

    pub fn preparar_sala_host(&self, mut cfg: ConfigSalaHost) -> Result<Value, String> {
        let sala_id = match cfg.sala_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(id) => validar_sala_id(id)?,
            None => generar_sala_id()?,
        };
        cfg.sala_id = Some(sala_id.clone());

        let raiz = self.raiz_anfitrion(&sala_id)?;
        let ws = raiz.join("workspace");
        let aportes = ws.join("aportes");
        fs::create_dir_all(&aportes).map_err(|e| format!("No se pudo crear sandbox de sala: {e}"))?;
        let _ = fs::set_permissions(&raiz, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(&ws, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(&aportes, fs::Permissions::from_mode(0o700));

        if self.base_anfitrion.is_some() {
            preparar_claude_home_en(&raiz)?;
        }
        escribir_archivo_mision(&ws, &cfg)?;

        let mut mapa = self.salas_host.lock().unwrap();
        let sala = if let Some(existente) = mapa.get(&sala_id) {
            if let Some(ep_cfg) = cfg.epoch.filter(|&e| e > 0) {
                let mut ep = existente.epoch.lock().unwrap();
                if ep_cfg > *ep {
                    *ep = ep_cfg;
                }
            }
            let mut guard = existente.cfg.lock().unwrap();
            *guard = cfg.clone();
            drop(guard);
            if !cfg.historial_inicial.is_empty() {
                let mut evs = existente.eventos.lock().unwrap();
                if evs.is_empty() {
                    let mut max_s = 0u64;
                    for mut e in cfg.historial_inicial {
                        if e.seq == 0 {
                            max_s += 1;
                            e.seq = max_s;
                        } else {
                            max_s = max_s.max(e.seq);
                        }
                        evs.push(e);
                    }
                    existente.sig_seq.store(max_s, Ordering::SeqCst);
                }
            }
            existente.clone()
        } else {
            let mut evs = Vec::new();
            let mut max_s = 0u64;
            for mut e in cfg.historial_inicial.drain(..) {
                max_s = if e.seq > max_s { e.seq } else { max_s + 1 };
                e.seq = max_s;
                evs.push(e);
            }
            let epoch_ini = cfg.epoch.unwrap_or(1).max(1);
            let nueva = Arc::new(SalaHostViva {
                sala_id: sala_id.clone(),
                epoch: Mutex::new(epoch_ini),
                cfg: Mutex::new(cfg),
                workspace: ws.clone(),
                publico: AtomicBool::new(false),
                identidad_pq: Mutex::new(None),
                sesiones: Mutex::new(HashMap::new()),
                eventos: Mutex::new(evs),
                sig_seq: AtomicU64::new(max_s),
                parcial_vivo: Mutex::new(None),
                agente_ocupado: AtomicBool::new(false),
                plazo_apagado_claude: Arc::default(),
                turnos_usados: AtomicU64::new(0),
                bytes_aportes: AtomicU64::new(calcular_bytes_dir(&aportes)),
                num_aportes: AtomicU64::new(contar_archivos_dir(&aportes)),
                fallos_por_ip: Mutex::new(HashMap::new()),
                rpm_por_ip: Mutex::new(HashMap::new()),
                ventana_rpm: Mutex::new(VecDeque::new()),
                ultimo_uso_ms: AtomicU64::new(ahora_ms()),
                vencimiento: Mutex::new(None),
                puerto_local: Mutex::new(0),
                url_web_base: Mutex::new(String::new()),
                aviso_tunel: Mutex::default(),
                nivel_ssl: Mutex::new("apagado".into()),
                detener_tx: Mutex::new(None),
                tunel_child: Mutex::new(None),
                verificacion: Mutex::new(None),
                admision: Mutex::new(None),
            });
            mapa.insert(sala_id.clone(), nueva.clone());
            nueva
        };
        drop(mapa);
        Ok(estado_sala_json(&sala, true))
    }

    pub async fn publicar_sala_con_id(
        self: &Arc<Self>,
        app: Option<EmisorEventos>,
        cfg: ConfigSalaHost,
        rotar_enlace: bool,
        usar_llavero: bool,
    ) -> Result<Value, String> {
        self.publicar_sala_con_canal(app, cfg, rotar_enlace, usar_llavero, None).await
    }

    pub(super) async fn publicar_sala_alojada(
        self: &Arc<Self>, app: EmisorEventos, cfg: ConfigSalaHost, rotar: bool, canal: CanalAnfitrion,
    ) -> Result<Value, String> {
        self.publicar_sala_con_canal(Some(app), cfg, rotar, false, Some(canal)).await
    }

    async fn publicar_sala_con_canal(
        self: &Arc<Self>,
        app: Option<EmisorEventos>,
        mut cfg: ConfigSalaHost,
        rotar_enlace: bool,
        usar_llavero: bool,
        canal: Option<CanalAnfitrion>,
    ) -> Result<Value, String> {
        let id = match cfg.sala_id.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(s) => validar_sala_id(s)?,
            None => generar_sala_id()?,
        };
        cfg.sala_id = Some(id.clone());

        let modo_req = cfg.modo_tunel.clone().unwrap_or_else(|| "auto".into());
        let mut cloudflared_auto_instalado = false;
        let mut aviso_tunel_previo: Option<String> = None;
        if modo_req != "local" && buscar_cloudflared().is_none() {
            tunel::notificar(app.as_ref(), &id, "instalacion");
            match tokio::time::timeout(Duration::from_secs(45), instalar_cloudflared()).await {
                Ok(Ok(_)) => {
                    if buscar_cloudflared().is_some() {
                        cloudflared_auto_instalado = true;
                    }
                }
                Ok(Err(err_inst)) => {
                    aviso_tunel_previo = Some(err_inst);
                }
                Err(_) => {
                    aviso_tunel_previo = Some("Se agotó el tiempo para instalar cloudflared. Reintenta la publicación.".into());
                }
            }
        }

        let _op = self.operaciones.bloquear(&id).await;

        let pendiente = self.salas_host.lock().unwrap().get(&id).cloned();
        if let Some(sala) = pendiente.filter(|s| s.verificacion.lock().unwrap().is_some()) {
            if rotar_enlace || canal.is_some() {
                return Err("La sala está verificando el enlace. Cancela antes de cambiarlo.".into());
            }
            return Ok(estado_sala_json(&sala, true));
        }
        let _ = self.preparar_sala_host(cfg)?;
        let sala = self
            .salas_host
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or("No se encontró la sala preparada")?;
        self.publicar_sala_interna(
            app,
            sala,
            canal,
            rotar_enlace,
            usar_llavero,
            cloudflared_auto_instalado,
            aviso_tunel_previo,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn publicar_sala_interna(
        self: &Arc<Self>,
        app: Option<EmisorEventos>,
        sala: Arc<SalaHostViva>,
        canal: Option<CanalAnfitrion>,
        rotar_enlace: bool,
        usar_llavero: bool,
        cloudflared_auto_instalado: bool,
        mut aviso_tunel: Option<String>,
    ) -> Result<Value, String> {
        let anterior = sala.vencimiento.lock().unwrap().as_deref().copied();
        apagar_recursos_red_sala(&sala);
        let limite = sala.cfg.lock().unwrap().plazo.vencimiento(ahora_ms())?;
        let fin = Arc::new(anterior.map_or(limite, |previo| previo.min(limite)));
        if *fin <= ahora_ms() {
            return Err("La publicación venció. Vuelve a encender la sala.".into());
        }

        let epoch = {
            let mut ep = sala.epoch.lock().unwrap();
            if rotar_enlace {
                *ep += 1;
                sala.turnos_usados.store(0, Ordering::SeqCst);
            }
            *ep
        };

        let (permitir_lan, modo_tunel, auto_off_min) = {
            let c = sala.cfg.lock().unwrap();
            (
                c.permitir_lan.unwrap_or(false),
                c.modo_tunel.clone().unwrap_or_else(|| "auto".into()),
                c.auto_off_min.unwrap_or(60).clamp(5, 1440),
            )
        };

        let bind_addr = if permitir_lan { "0.0.0.0:0" } else { "127.0.0.1:0" };
        let vigencia_host = canal.as_ref().map(|c| c.vigente.clone());
        let listener = TcpListener::bind(bind_addr)
            .await
            .map_err(|e| format!("No se pudo abrir listener local de sala: {e}"))?;
        let puerto = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        tunel::notificar(app.as_ref(), &sala.sala_id, "claves");
        {
            let mut admision = sala.admision.lock().unwrap();
            if canal.as_ref().is_some_and(|c| !*c.vigente.borrow()) {
                return Err("Publicación de sala cancelada".into());
            }
            let psk = self.cargar_o_crear_psk(&sala.sala_id, rotar_enlace, usar_llavero)?;
            *sala.identidad_pq.lock().unwrap() = Some(Arc::new(IdentidadHostPq::generar(&sala.sala_id, epoch, &*psk)?));
            sala.sesiones.lock().unwrap().clear();
            sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
            *sala.puerto_local.lock().unwrap() = puerto;
            *sala.detener_tx.lock().unwrap() = Some(stop_tx);
            *admision = canal;
            *sala.vencimiento.lock().unwrap() = Some(fin.clone());
            *sala.nivel_ssl.lock().unwrap() = "verificando".into();
        }

        let mut cierre = CierreRedSala(Some(&sala));
        let sala_srv = sala.clone();
        let app_srv = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    acc = listener.accept() => {
                        match acc {
                            Ok((stream, peer_addr)) => {
                                let peer_ip = peer_addr.ip();
                                let s_clon = sala_srv.clone();
                                let a_clon = app_srv.clone();
                                tokio::spawn(async move {
                                    let _ = atender_conexion_http_sala(stream, peer_ip, s_clon, a_clon).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        let url_base = if permitir_lan {
            ip_lan_local()
                .map(|ip| format!("http://{ip}:{puerto}"))
                .unwrap_or_else(|| format!("http://127.0.0.1:{puerto}"))
        } else {
            format!("http://127.0.0.1:{puerto}")
        };
        let nivel = if permitir_lan && !url_base.contains("127.0.0.1") {
            "lan+pq".to_owned()
        } else {
            "local+pq".to_owned()
        };

        let mut conector = None;
        if modo_tunel != "local" {
            if let Some(bin_cf) = buscar_cloudflared() {
                tunel::notificar(app.as_ref(), &sala.sala_id, "firma");
                let bin_v = bin_cf.clone();
                let firma = tokio::task::spawn_blocking(move || super::confinamiento::verificar_firma_cloudflared(&bin_v))
                    .await
                    .map_err(|e| format!("[FIRMA_CLOUDFLARED_INVALIDA] verificación interrumpida: {e}"))
                    .and_then(|r| r);
                if let Err(e) = firma {
                    auditar_firma_rechazada(&bin_cf, &e, "salas::publicar");
                    aviso_tunel = Some(format!("{e} — túnel público bloqueado."));
                } else {
                    conector = Some(bin_cf);
                }
            }
            if conector.is_none() {
                drop(cierre);
                *sala.aviso_tunel.lock().unwrap() = Some(aviso_tunel.unwrap_or_else(|| "No se pudo iniciar cloudflared.".into()));
                return Ok(estado_sala_json(&sala, true));
            }
        }

        {
            let _admision = sala.admision.lock().unwrap();
            if vigencia_host.as_ref().is_some_and(|v| !*v.borrow()) || ahora_ms() >= *fin
                || !sala.vencimiento.lock().unwrap().as_ref().is_some_and(|v| Arc::ptr_eq(v, &fin))
            {
                return Err("Publicación de sala cancelada o vencida".into());
            }
            if let Some(bin) = conector {
                tunel::iniciar(self, &sala, fin.clone(), app.clone(), bin, puerto);
            } else {
                *sala.url_web_base.lock().unwrap() = format!("{url_base}/s/{}", sala.sala_id);
                *sala.nivel_ssl.lock().unwrap() = nivel;
                sala.publico.store(true, Ordering::Release);
            }
            cierre.0.take();
        }

        let motor = Arc::downgrade(self);
        let sala_wd = sala.clone();
        let app_wd = app.clone();
        let ttl_ms = (auto_off_min as u64) * 60_000;
        tokio::spawn(async move {
            loop {
                let espera = fin.saturating_sub(ahora_ms()).min(30_000);
                tokio::time::sleep(Duration::from_millis(espera)).await;
                let Some(motor) = motor.upgrade() else { break };
                let _op = motor.operaciones.bloquear(&sala_wd.sala_id).await;
                if !sala_wd.vencimiento.lock().unwrap().as_ref().is_some_and(|v| Arc::ptr_eq(v, &fin))
                    || vigencia_host.as_ref().is_some_and(|v| !*v.borrow()) {
                    break;
                }
                let ult = sala_wd.ultimo_uso_ms.load(Ordering::SeqCst);
                let vencida = ahora_ms() >= *fin;

                if vencida || (sala_wd.publico.load(Ordering::Acquire) && ahora_ms().saturating_sub(ult) >= ttl_ms) {
                    apagar_recursos_red_sala(&sala_wd);
                    if let Some(a) = &app_wd {
                        let _ = a.emit(
                            "sala_host_evento",
                            json!({
                                "tipo": "auto_apagada",
                                "sala_id": sala_wd.sala_id,
                                "por_plazo": vencida,
                                "motivo": if vencida { "Acceso cerrado al vencer el plazo de publicación.".to_string() }
                                    else { format!("Auto-apagada tras {} min sin actividad", auto_off_min) },
                            }),
                        );
                    }
                    break;
                }
            }
        });

        let mut out = estado_sala_json(&sala, true);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("cloudflared_auto_instalado".into(), json!(cloudflared_auto_instalado));
        }
        Ok(out)
    }

    pub async fn apagar_sala_host(
        self: &Arc<Self>,
        sala_id: &str,
        eliminar_definitivo: bool,
        usar_llavero: bool,
    ) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let motor = self.clone();
        tokio::spawn(async move { motor.apagar_sala(&id, eliminar_definitivo, usar_llavero).await })
            .await.map_err(|_| "Falló el apagado de la sala".to_owned())?
    }

    async fn apagar_sala(
        &self, id: &str, eliminar_definitivo: bool, usar_llavero: bool,
    ) -> Result<Value, String> {
        let _op = self.operaciones.bloquear(id).await;
        let sala = self.salas_host.lock().unwrap().get(id).cloned();
        if let Some(s) = &sala {
            let _cierre = CierreRedSala(Some(s));
            let entregar_final = {
                let admision = s.admision.lock().unwrap();
                let activo = s.publico.load(Ordering::SeqCst);
                if activo && admision.is_some() && s.agente_ocupado.load(Ordering::SeqCst) {
                    registrar_evento_sala(s, "sistema", "Sistema",
                        "El anfitrión apagó la sala. El turno se interrumpió.", None);
                    s.agente_ocupado.store(false, Ordering::SeqCst);
                    *s.parcial_vivo.lock().unwrap() = None;
                    *s.identidad_pq.lock().unwrap() = None;
                    s.publico.store(false, Ordering::SeqCst);
                    true
                } else {
                    false
                }
            };
            if entregar_final {
                tokio::time::sleep(PLAZO_FINAL_SALA).await;
            }
        }
        if eliminar_definitivo {
            self.salas_host.lock().unwrap().remove(id);
            self.borrar_psk(id, usar_llavero);
            if let Err(e) = fs::remove_dir_all(self.raiz_anfitrion(id)?) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!("No se pudo borrar la raíz de la sala: {e}"));
                }
            }
            return Ok(json!({ "ok": true, "sala_id": id, "eliminada": true, "publico": false }));
        }
        match sala {
            Some(s) => Ok(estado_sala_json(&s, true)),
            None => Ok(json!({ "ok": true, "sala_id": id, "publico": false })),
        }
    }

    pub fn estado_sala_host(&self, sala_id: &str) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let Some(s) = self.salas_host.lock().unwrap().get(&id).cloned() else {
            return Ok(json!({ "sala_id": id, "existe": false, "publico": false }));
        };
        Ok(estado_sala_json(&s, true))
    }

    pub fn sincronizar_respuesta_host(
        &self,
        sala_id: &str,
        ocupado: bool,
        parcial: Option<String>,
        mensaje_final: Option<(String, String)>,
    ) -> Result<Value, String> {
        self.sincronizar_respuesta_host_con_etapa(sala_id, ocupado, parcial, None, mensaje_final)
    }

    pub fn sincronizar_respuesta_host_con_etapa(
        &self,
        sala_id: &str,
        ocupado: bool,
        parcial: Option<String>,
        etapa: Option<String>,
        mensaje_final: Option<(String, String)>,
    ) -> Result<Value, String> {
        self.actualizar_respuesta_host(sala_id, ocupado, parcial, etapa, mensaje_final, None)
    }

    pub(super) fn actualizar_turno_alojado(
        &self, sala_id: &str, publicacion: &tokio::sync::watch::Receiver<bool>, seq: u64,
        parcial: Option<String>, final_: Option<(String, String)>,
    ) -> Result<Value, String> {
        self.actualizar_respuesta_host(sala_id, final_.is_none(), parcial, None, final_, Some((publicacion, seq)))
    }

    fn actualizar_respuesta_host(
        &self, sala_id: &str, ocupado: bool, parcial: Option<String>, etapa: Option<String>,
        mensaje_final: Option<(String, String)>,
        turno_alojado: Option<(&tokio::sync::watch::Receiver<bool>, u64)>,
    ) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let Some(sala) = self.salas_host.lock().unwrap().get(&id).cloned() else {
            return Err("Sala no registrada en el motor".into());
        };
        let admision = sala.admision.lock().unwrap();
        if turno_alojado.is_some_and(|(publicacion, _)| admision.as_ref().is_none_or(|c| {
            !c.vigente.same_channel(publicacion) || !*c.vigente.borrow()
        })) {
            return Err("Publicación de sala cancelada".into());
        }
        let turno_seq = || turno_alojado.map_or_else(|| sala.sig_seq.load(Ordering::SeqCst) + 1, |(_, seq)| seq);
        let pendiente = turno_alojado.is_some() && admision.as_ref().is_some_and(|canal| {
            canal.turnos.capacity() < canal.turnos.max_capacity()
        });
        let estaba_ocupado = sala.agente_ocupado.swap(ocupado || pendiente, Ordering::SeqCst);
        sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
        let estado_pensando = etapa
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("pensando:{}", contenido::recortar(s, 96)))
            .unwrap_or_else(|| "pensando".into());

        let mut registro_cierre = false;
        if let Some((tipo, texto)) = mensaje_final {
            if !texto.trim().is_empty() {
                let autor = match tipo.as_str() {
                    "host" => "Host",
                    "sistema" => "Sistema",
                    _ => "Subagente",
                };
                registrar_evento_sala(&sala, &tipo, autor, &texto, None);
                registro_cierre = true;
            }
            if ocupado {
                let turno_seq = turno_seq();
                *sala.parcial_vivo.lock().unwrap() = Some(ParcialVivoSala {
                    turno_seq,
                    texto: parcial.unwrap_or_default(),
                    estado: estado_pensando,
                });
            } else {
                *sala.parcial_vivo.lock().unwrap() = None;
            }
        } else if let Some(txt) = parcial {
            let turno_seq = turno_seq();
            let est = if !ocupado {
                "listo".into()
            } else if txt.trim().is_empty() {
                estado_pensando
            } else {
                "respondiendo".into()
            };
            *sala.parcial_vivo.lock().unwrap() = Some(ParcialVivoSala {
                turno_seq,
                texto: txt,
                estado: est,
            });
        } else if ocupado && etapa.is_some() {
            let turno_seq = turno_seq();
            let mut guard = sala.parcial_vivo.lock().unwrap();
            let prev_txt = guard.as_ref().map(|p| p.texto.clone()).unwrap_or_default();
            if prev_txt.trim().is_empty() {
                *guard = Some(ParcialVivoSala {
                    turno_seq,
                    texto: String::new(),
                    estado: estado_pensando,
                });
            }
        } else if !ocupado {
            *sala.parcial_vivo.lock().unwrap() = None;
        }
        if !ocupado && estaba_ocupado && !registro_cierre {
            let requiere_cierre = sala
                .eventos
                .lock()
                .unwrap()
                .last()
                .map(|ev| matches!(ev.tipo.as_str(), "invitado" | "aporte"))
                .unwrap_or(false);
            if requiere_cierre {
                registrar_evento_sala(&sala, "sistema", "Subagente", "(Turno completado en el sandbox)", None);
            }
        }
        Ok(json!({ "ok": true, "seq": sala.sig_seq.load(Ordering::SeqCst) }))
    }

    pub async fn invitado_conectar(
        &self,
        enlace: &str,
        alias: Option<&str>,
        permitir_http_loopback: bool,
    ) -> Result<Value, String> {
        let parsed = parsear_enlace_sala_con_opciones(enlace, permitir_http_loopback)?;
        let url_base = parsed.url_base_sala.clone();
        let url_hello = format!("{url_base}/hello");
        let url_hs = format!("{url_base}/handshake");
        let alias_limpio = alias
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Colega (indeev-code)")
            .chars()
            .take(40)
            .collect::<String>();

        let (ses, bienvenida, epoch_srv) = tokio::task::spawn_blocking(move || -> Result<(SesionCifradaPq, Value, u64), String> {
            let req_hello = crear_solicitud_hello_cliente(&parsed.sala_id, &parsed.psk)?;
            let req_hello_bytes = serde_json::to_vec(&req_hello).map_err(|e| e.to_string())?;
            let (code_h, body_h) = http_json_curl("POST", &url_hello, Some(&req_hello_bytes))?;
            if code_h == 403 {
                return Err("Autenticación post-cuántica rechazada: el enlace fue rotado o la llave #k= es inválida.".into());
            }
            if code_h != 200 {
                return Err(format!("La sala no está disponible o fue apagada por el host (HTTP {code_h})"));
            }
            let hello: HelloPublicoPq = serde_json::from_slice(&body_h)
                .map_err(|_| "Respuesta /hello inválida del host".to_string())?;
            let epoch_srv = hello.epoch;
            let (req_hs, st_cli) = preparar_handshake_cliente(
                &hello,
                &parsed.psk,
                parsed.epoch,
                &alias_limpio,
                "indeev-code",
            )?;
            let req_bytes = serde_json::to_vec(&req_hs).map_err(|e| e.to_string())?;
            let (code_hs, body_hs) = http_json_curl("POST", &url_hs, Some(&req_bytes))?;
            if code_hs == 403 {
                return Err("Autenticación post-cuántica rechazada: el enlace fue rotado o la llave #k= es inválida.".into());
            }
            if code_hs != 200 {
                return Err(format!("No se pudo establecer sesión cifrada PQ (HTTP {code_hs})"));
            }
            let resp_hs: RespuestaHandshakePq = serde_json::from_slice(&body_hs)
                .map_err(|_| "Respuesta /handshake inválida".to_string())?;
            let (ses, bv) = finalizar_handshake_cliente(st_cli, &resp_hs)?;
            Ok((ses, bv, epoch_srv))
        })
        .await
        .map_err(|e| e.to_string())??;

        let sala_id = ses.sala_id.clone();
        let sas = ses.sas.clone();
        let conn = Arc::new(ConexionInvitadoViva {
            sala_id: sala_id.clone(),
            url_base_sala: url_base,
            epoch: Some(epoch_srv),
            sesion: Arc::new(ses),
            tx_lock: tokio::sync::Mutex::new(()),
            bienvenida: Mutex::new(bienvenida.clone()),
            offline: AtomicBool::new(false),
        });
        self.invitados.lock().unwrap().insert(sala_id.clone(), conn);

        Ok(json!({
            "ok": true,
            "sala_id": sala_id,
            "epoch": epoch_srv,
            "sas": sas,
            "protocolo": PROTOCOLO_PQ,
            "offline": false,
            "bienvenida": bienvenida,
        }))
    }

    pub async fn invitado_enviar(&self, sala_id: &str, texto: &str) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let txt = texto.trim().to_owned();
        if txt.is_empty() {
            return Err("El mensaje está vacío".into());
        }
        if txt.len() > 32_000 {
            return Err("El mensaje excede el límite de 32 KB por turno".into());
        }
        let conn = self
            .invitados
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or("La sesión cifrada con la sala está desconectada; pega el enlace activo para reconectar")?;
        if conn.offline.load(Ordering::SeqCst) {
            return Err("Esta sala compartida está Offline (el host apagó el enlace público)".into());
        }

        let _tx = conn.tx_lock.lock().await;
        let sobre = conn.sesion.sellar_json(&json!({ "texto": txt }))?;
        let body = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
        let url = format!("{}/enviar", conn.url_base_sala);
        let conn_clon = conn.clone();

        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            match http_json_curl("POST", &url, Some(&body)) {
                Ok((200, resp_b)) => {
                    let sobre_r: SobreCifradoPq =
                        serde_json::from_slice(&resp_b).map_err(|_| "Sobre de respuesta inválido")?;
                    conn_clon.sesion.abrir_json(&sobre_r)
                }
                Ok((404 | 410 | 502 | 503, _)) | Err(_) => {
                    conn_clon.offline.store(true, Ordering::SeqCst);
                    Ok(json!({ "ok": false, "offline": true, "error": "El host cerró o apagó temporalmente la sala compartida." }))
                }
                Ok((401 | 403, _)) => {
                    conn_clon.offline.store(true, Ordering::SeqCst);
                    Ok(json!({ "ok": false, "offline": true, "rotado": true, "error": "El host rotó o cerró las llaves de esta sala." }))
                }
                Ok((code, _)) => Err(format!("Error HTTP {code} al enviar mensaje cifrado")),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn invitado_aportar_archivo(
        &self,
        sala_id: &str,
        nombre: String,
        ruta_local: Option<String>,
        datos_b64: Option<String>,
        nota: Option<String>,
    ) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let conn = self
            .invitados
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or("La sala compartida está desconectada")?;
        if conn.offline.load(Ordering::SeqCst) {
            return Err("La sala compartida está Offline".into());
        }

        let (nom_final, b64_payload) = if let Some(ruta) = ruta_local.filter(|s| !s.trim().is_empty()) {
            let norm = sistema::normalizar_ruta(&ruta);
            let canon = fs::canonicalize(&norm).map_err(|_| format!("No existe el archivo: {norm}"))?;
            if sistema::es_ruta_sensible_preview(&canon) {
                return Err("Por seguridad, indeev-code bloqueó el envío de un archivo sensible o de credenciales.".into());
            }
            let meta = fs::metadata(&canon).map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err("La ruta seleccionada no es un archivo regular".into());
            }
            if meta.len() as usize > MAX_ARCHIVO_BYTES_DEFAULT {
                return Err("El archivo supera el límite de 5 MB permitido en salas compartidas".into());
            }
            let bytes = fs::read(&canon).map_err(|e| e.to_string())?;
            let nom = canon
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&nombre)
                .to_owned();
            (nom, B64.encode(bytes))
        } else if let Some(b64) = datos_b64.filter(|s| !s.trim().is_empty()) {
            (nombre, b64)
        } else {
            return Err("Faltan datos del archivo a compartir".into());
        };

        let _tx = conn.tx_lock.lock().await;
        let sobre = conn.sesion.sellar_json(&json!({
            "nombre": nom_final,
            "datos_b64": b64_payload,
            "nota": nota.unwrap_or_default(),
        }))?;
        let body = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
        let url = format!("{}/aporte", conn.url_base_sala);
        let conn_clon = conn.clone();

        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            match http_json_curl("POST", &url, Some(&body)) {
                Ok((200, resp_b)) => {
                    let sobre_r: SobreCifradoPq =
                        serde_json::from_slice(&resp_b).map_err(|_| "Sobre de respuesta inválido")?;
                    conn_clon.sesion.abrir_json(&sobre_r)
                }
                Ok((401 | 403 | 404 | 410 | 502 | 503, _)) | Err(_) => {
                    conn_clon.offline.store(true, Ordering::SeqCst);
                    Ok(json!({ "ok": false, "offline": true, "error": "La sala compartida pasó a estado Offline." }))
                }
                Ok((code, _)) => Err(format!("Error HTTP {code} al subir aporte cifrado")),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn invitado_sincronizar(&self, sala_id: &str, desde_seq: u64) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let Some(conn) = self.invitados.lock().unwrap().get(&id).cloned() else {
            return Ok(json!({ "ok": true, "offline": true, "motivo": "sin_sesion" }));
        };
        if conn.offline.load(Ordering::SeqCst) {
            return Ok(json!({ "ok": true, "offline": true }));
        }

        let _tx = conn.tx_lock.lock().await;
        let sobre = conn.sesion.sellar_json(&json!({ "desde_seq": desde_seq }))?;
        let body = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
        let url = format!("{}/eventos", conn.url_base_sala);
        let conn_clon = conn.clone();

        tokio::task::spawn_blocking(move || -> Result<Value, String> {
            match http_json_curl("POST", &url, Some(&body)) {
                Ok((200, resp_b)) => {
                    let sobre_r: SobreCifradoPq =
                        serde_json::from_slice(&resp_b).map_err(|_| "Sobre /eventos inválido")?;
                    let mut dec = conn_clon.sesion.abrir_json(&sobre_r)?;
                    if let Some(obj) = dec.as_object_mut() {
                        obj.insert("offline".into(), Value::Bool(false));
                    }
                    Ok(dec)
                }
                Ok((401 | 403 | 404 | 410 | 502 | 503, _)) | Err(_) => {
                    conn_clon.offline.store(true, Ordering::SeqCst);
                    Ok(json!({ "ok": true, "offline": true }))
                }
                Ok((code, _)) => Err(format!("Error HTTP {code} sincronizando sala")),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub fn invitado_desconectar(&self, sala_id: &str) -> Result<Value, String> {
        let id = validar_sala_id(sala_id)?;
        let prev = self.invitados.lock().unwrap().remove(&id);
        let info = prev.map(|c| {
            json!({
                "sala_id": c.sala_id,
                "epoch": c.epoch,
                "titulo": c.bienvenida.lock().unwrap()["titulo"],
            })
        });
        Ok(json!({ "ok": true, "sala_id": id, "cerrada": info }))
    }
}

pub(crate) const ENTORNO_PERMITIDO_SALA: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

fn claves_api_proveedor_sala(proveedor: &str) -> &'static [&'static str] {
    match proveedor {
        "codex" => &["OPENAI_API_KEY"],
        "gemini" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        _ => &[],
    }
}

pub(crate) fn filtrar_entorno_sala<'a>(
    fuente: impl IntoIterator<Item = (&'a String, &'a String)>,
    proveedor: &str,
) -> Vec<(String, String)> {
    let api = claves_api_proveedor_sala(proveedor);
    fuente
        .into_iter()
        .filter(|(k, _)| ENTORNO_PERMITIDO_SALA.contains(&k.as_str()) || api.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn entorno_limpio_sandbox(proveedor: &str) -> Vec<(String, String)> {
    let mut out = filtrar_entorno_sala(sistema::entorno().iter(), proveedor);
    if proveedor == "gemini" {
        out.retain(|(k, _)| k != "AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
        out.push(("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "true".into()));
    }

    if let Some(sid) = SALA_PERFIL_RECIENTE.with(|c| c.borrow_mut().take()) {
        if let Ok(tmp) = preparar_tmp_sala(&sid) {
            out.retain(|(k, _)| k != "TMPDIR" && k != "CLAUDE_CODE_TMPDIR");
            out.push(("TMPDIR".into(), tmp.to_string_lossy().into_owned()));
            out.push(("CLAUDE_CODE_TMPDIR".into(), tmp.to_string_lossy().into_owned()));
        }

    }
    out
}

thread_local! {
    static SALA_PERFIL_RECIENTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

static AGENTES_LOCALES: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

pub(super) struct ReservaAgenteSala {
    id: String,
    salida_pendiente: bool,
}

impl ReservaAgenteSala {
    pub(super) fn tomar(sala_id: &str) -> Result<Self, String> {
        let id = validar_sala_id(sala_id)?.to_ascii_lowercase();
        if !AGENTES_LOCALES.lock().unwrap().insert(id.clone()) {
            return Err("La sala ya tiene un agente activo o pendiente de apagado.".into());
        }
        Ok(Self { id, salida_pendiente: false })
    }

    pub(super) fn arrancado(&mut self) {
        self.salida_pendiente = true;
    }

    pub(super) fn salida_confirmada(mut self) {
        self.salida_pendiente = false;
    }
}

impl Drop for ReservaAgenteSala {
    fn drop(&mut self) {
        if !self.salida_pendiente {
            AGENTES_LOCALES.lock().unwrap().remove(&self.id);
        }
    }
}

pub fn preparar_tmp_sala(sala_id: &str) -> Result<PathBuf, String> {
    let t = dir_raiz_sala(sala_id)?.join("tmp");
    fs::create_dir_all(&t).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&t, fs::Permissions::from_mode(0o700));
    Ok(fs::canonicalize(&t).unwrap_or(t))
}

const ARCHIVOS_CREDENCIALES_SALA: &[&str] = &[
    ".credentials.json", "auth.json", "oauth_creds.json", "google_accounts.json",
    "antigravity-oauth-token", "installation_id", "jetski_state.pbtxt",
];

const DIRECTORIOS_CREDENCIALES_SALA: &[&str] = &[
    "", ".claude", "claude_home", "claude_home/.claude", "codex_home",
    "gemini_home", "gemini_home/.gemini", "gemini_home/.gemini/agy_data",
];

fn comprobar_directorio_sala(ruta: &Path) -> Result<(), String> {
    match fs::symlink_metadata(ruta) {
        Ok(meta) if !meta.is_dir() => Err("Directorio de sala inválido".into()),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn preparar_claude_home_aislado(sala_id: &str) -> Result<PathBuf, String> {
    preparar_claude_home_en(&dir_raiz_sala(sala_id)?)
}

fn preparar_claude_home_en(raiz: &Path) -> Result<PathBuf, String> {
    if let Some(padre) = raiz.parent() {
        comprobar_directorio_sala(padre)?;
    }
    comprobar_directorio_sala(raiz)?;
    for relativo in DIRECTORIOS_CREDENCIALES_SALA {
        let dir = raiz.join(relativo);
        comprobar_directorio_sala(&dir)?;
        for nombre in ARCHIVOS_CREDENCIALES_SALA.iter().copied().chain([".claude.json"]) {
            if *relativo == "claude_home" && nombre == ".claude.json" {
                continue;
            }
            match fs::remove_file(dir.join(nombre)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("No se pudieron limpiar credenciales de la sala: {e}")),
            }
        }
    }
    let ch = raiz.join("claude_home");
    fs::create_dir_all(&ch).map_err(|e| e.to_string())?;
    fs::set_permissions(raiz, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    fs::set_permissions(&ch, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    sistema::escribir_privado_0600(&ch.join(".claude.json"), br#"{"hasCompletedOnboarding":true}"#)?;
    fs::canonicalize(&ch).map_err(|e| e.to_string())
}

pub(super) const ENV_OAUTH_SALA: &str = "CLAUDE_CODE_OAUTH_TOKEN";

pub(super) fn token_claude_sala() -> Result<Zeroizing<String>, String> {
    let presente = |valor: &Zeroizing<String>| {
        !valor.is_empty() && valor.len() <= 4096 && valor.bytes().all(|b| b.is_ascii_graphic())
    };
    std::env::var(ENV_OAUTH_SALA).ok().map(Zeroizing::new).filter(presente)
        .or_else(|| extras::secreto_leer("vault:claude_sala_oauth").map(Zeroizing::new).filter(presente))
        .ok_or_else(|| "Falta el token de suscripción de Claude para salas. Configúralo en el llavero (claude_sala_oauth).".into())
}

pub(super) fn entorno_claude_sala(
    raiz: &Path, proxy: u16, token: &str,
) -> Result<Zeroizing<Vec<(String, String)>>, String> {
    let config = preparar_claude_home_en(raiz)?.to_string_lossy().into_owned();
    let tmp = raiz.join("tmp");
    comprobar_directorio_sala(&tmp)?;
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let tmp = fs::canonicalize(tmp).map_err(|e| e.to_string())?.to_string_lossy().into_owned();

    let mut env = Zeroizing::new(Vec::new());
    for nombre in ["PATH", "USER", "LOGNAME", "TERM", "LANG", "LC_ALL", "LC_CTYPE"] {
        if let Some(valor) = sistema::entorno().get(nombre) {
            env.push((nombre.into(), valor.clone()));
        }
    }
    let proxy = format!("http://127.0.0.1:{proxy}");
    env.extend([
        ("HOME".into(), config.clone()),
        ("CLAUDE_CONFIG_DIR".into(), config),
        ("TMPDIR".into(), tmp.clone()),
        ("CLAUDE_CODE_TMPDIR".into(), tmp),
        ("HTTPS_PROXY".into(), proxy.clone()),
        ("HTTP_PROXY".into(), proxy),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(), "1".into()),
        ("CLAUDE_CODE_DISABLE_ARTIFACT".into(), "1".into()),
        ("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into()),
        (ENV_OAUTH_SALA.into(), token.to_owned()),
    ]);
    Ok(env)
}

fn puerto_puente_local() -> Option<u16> {
    let t = fs::read_to_string(sistema::soporte().join("control.json")).ok()?;
    let v: Value = serde_json::from_str(&t).ok()?;
    v["puerto"].as_u64().filter(|p| *p > 0 && *p <= u16::MAX as u64).map(|p| p as u16)
}

fn escapar_sbpl(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

const RUTAS_LECTURA_SISTEMA_SALA: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library",
    "/opt/homebrew",
    "/private/etc",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
    "/private/var/select",
];

pub(crate) const RUNTIMES_HOME_SOLO_LECTURA: &[&str] = &[
    ".local/bin",
    ".local/share/claude",
    ".fnm",
    ".volta",
    ".asdf",
    ".nvm",
    ".bun",
    ".npm-global",
    ".cargo",
    ".rustup",
    ".gemini/antigravity-cli/bin",
    ".gemini/antigravity-cli/builtin",
];

pub(crate) const CLIS_SALA_DINAMICOS: &[&str] = &["claude", "codex", "gemini", "agy", "node", "python3"];

fn cubierta_por_lecturas_estaticas(p: &Path, home: &Path) -> bool {
    RUTAS_LECTURA_SISTEMA_SALA.iter().any(|r| p.starts_with(r))
        || RUNTIMES_HOME_SOLO_LECTURA.iter().any(|rt| p.starts_with(home.join(rt)))
}

pub(crate) const GESTORES_RUNTIME_SALA: &[&str] = &[
    "/.mise/",
    "/mise/",
    "/.fnm/",
    "/fnm/",
    "/.volta/",
    "/.asdf/",
    "/.nvm/",
    "/.bun/",
    "/.npm-global/",
    "/.cargo/",
    "/.rustup/",
    "/.local/share/claude",
    "/.gemini/antigravity-cli/",
    "/opt/homebrew/",
    "/usr/local/",
    "/Library/",
];

pub(crate) fn prefijo_runtime_sala_seguro(prefijo: &Path, home: &Path, soporte: &Path) -> bool {
    if !prefijo.is_absolute() || prefijo.parent().is_none() || home.starts_with(prefijo) {
        return false;
    }
    let ancestros_vedados = [
        home.join(".local"),
        home.join(".local/share"),
        home.join(".config"),
        home.join("Library"),
        home.join("Library/Application Support"),
        home.join(".ssh"),
        home.join(".aws"),
        home.join(".gnupg"),
        home.join(".claude"),
        home.join(".codex"),
        home.join(".gemini"),
        home.join(".indeev-code"),
        soporte.to_path_buf(),
    ];
    if ancestros_vedados.iter().any(|s| s.starts_with(prefijo)) {
        return false;
    }

    let con_barra = format!("{}/", prefijo.to_string_lossy());
    if !GESTORES_RUNTIME_SALA.iter().any(|m| con_barra.contains(m)) {
        return false;
    }
    if !ruta_dentro_de_sensibles(prefijo, home, soporte) {
        if let Ok(rel) = prefijo.strip_prefix(home) {
            return rel.components().count() >= 2;
        }
        return true;
    }
    false
}

fn ruta_dentro_de_sensibles(p: &Path, home: &Path, soporte: &Path) -> bool {
    [".ssh", ".aws", ".gnupg", ".claude", ".codex", ".indeev-code", "Documents", "Desktop", "Downloads"]
        .iter()
        .any(|s| p.starts_with(home.join(s)))
        || p.starts_with(soporte)
}

fn prefijo_version_runtime(canon: &Path) -> Option<PathBuf> {
    let padre = canon.parent()?;
    let mut d = Some(padre);
    for _ in 0..4 {
        let Some(x) = d else { break };
        if x.join("package.json").is_file() {
            return Some(x.to_path_buf());
        }
        d = x.parent();
    }
    if padre.file_name().is_some_and(|n| n == "bin") {
        return padre.parent().map(Path::to_path_buf);
    }
    Some(padre.to_path_buf())
}

fn interprete_shebang(script: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut buf = [0u8; 256];
    let n = fs::File::open(script).ok()?.read(&mut buf).ok()?;
    let txt = std::str::from_utf8(&buf[..n]).ok()?;
    let linea = txt.strip_prefix("#!")?.lines().next()?.trim();
    let mut tokens = linea.split_whitespace();
    let primero = tokens.next()?;
    if primero.ends_with("/env") {
        let nombre = tokens.find(|t| !t.starts_with('-') && !t.contains('='))?;
        return sistema::ruta_bin(nombre);
    }
    Some(PathBuf::from(primero))
}

pub(crate) fn rutas_runtime_dinamicas_sala(home: &Path, soporte: &Path) -> Vec<String> {
    let mut reglas: Vec<String> = Vec::new();
    let agregar = |canon: &Path, reglas: &mut Vec<String>| {
        if cubierta_por_lecturas_estaticas(canon, home) || ruta_dentro_de_sensibles(canon, home, soporte) {
            return;
        }
        let lit = format!("(literal \"{}\")", escapar_sbpl(canon));
        if !reglas.contains(&lit) {
            reglas.push(lit);
        }
        if let Some(pref) = prefijo_version_runtime(canon) {
            if prefijo_runtime_sala_seguro(&pref, home, soporte) {
                let sub = format!("(subpath \"{}\")", escapar_sbpl(&pref));
                if !reglas.contains(&sub) {
                    reglas.push(sub);
                }
            }
        }
    };
    for cli in CLIS_SALA_DINAMICOS {
        let bin = if *cli == "codex" { sistema::ruta_codex_sala() } else { sistema::ruta_bin(cli) };
        let Some(bin) = bin else { continue };
        let Ok(canon) = fs::canonicalize(&bin) else { continue };
        agregar(&canon, &mut reglas);
        if let Some(interp) = interprete_shebang(&canon).and_then(|i| fs::canonicalize(i).ok()) {
            agregar(&interp, &mut reglas);
        }
    }
    reglas
}

pub fn construir_perfil_seatbelt_sala(sala_id: &str, mcp_cfg: Option<&Path>) -> Result<String, String> {
    let sid = validar_sala_id(sala_id)?;
    let raiz = dir_raiz_sala(&sid)?;
    construir_perfil_seatbelt_en(&sid, &raiz, mcp_cfg, RedSala::Legada(puerto_puente_local()))
}

enum RedSala<'a> {
    Legada(Option<u16>),
    Antigravity(Option<u16>, &'a Path),
    Claude { puerto: u16, socket_mcp: &'a Path },
}

pub(super) fn perfil_antigravity_sala(sala_id: &str, bin: &Path) -> Result<String, String> {
    let sid = validar_sala_id(sala_id)?;
    let raiz = dir_raiz_sala(&sid)?;
    let ejecutable = fs::canonicalize(bin).map_err(|_| "No se pudo verificar la ruta de Antigravity")?;
    construir_perfil_seatbelt_en(&sid, &raiz, None, RedSala::Antigravity(puerto_puente_local(), &ejecutable))
}

pub(super) fn perfil_claude_sala(
    sid: &str, raiz: &Path, mcp_cfg: Option<&Path>, puerto: u16, socket_mcp: &Path,
) -> Result<String, String> {
    if puerto == 0 {
        return Err("Proxy de sala no disponible".into());
    }
    construir_perfil_seatbelt_en(sid, raiz, mcp_cfg, RedSala::Claude { puerto, socket_mcp })
}

fn construir_perfil_seatbelt_en(
    sid: &str, raiz: &Path, mcp_cfg: Option<&Path>, red: RedSala<'_>,
) -> Result<String, String> {
    fs::create_dir_all(raiz.join("workspace").join("aportes")).map_err(|e| e.to_string())?;
    let raiz_canon = fs::canonicalize(raiz).map_err(|e| e.to_string())?;
    let home = fs::canonicalize(sistema::home()).unwrap_or_else(|_| sistema::home());
    let soporte = fs::canonicalize(sistema::soporte()).unwrap_or_else(|_| sistema::soporte());

    let h = escapar_sbpl(&home);
    let sr = escapar_sbpl(&raiz_canon);
    let ctrl = escapar_sbpl(&soporte.join("control.json"));

    let mut p = String::from("(version 1)\n(deny default)\n");
    let legado = !matches!(&red, RedSala::Claude { .. });
    p.push_str("(import \"system.sb\")\n");
    if legado {
        p.push_str("(system-network)\n");
    }
    p.push_str("(allow process-exec process-fork)\n");
    p.push_str("(allow signal (target same-sandbox))\n");
    p.push_str("(allow sysctl-read)\n");
    p.push_str("(allow file-read-metadata)\n");
    p.push_str("(allow ipc-posix-shm-read-data ipc-posix-shm-write-data ipc-posix-shm-write-create)\n");
    p.push_str("(allow mach-lookup\n  (global-name \"com.apple.ocspd\")\n  (global-name \"com.apple.FSEvents\")\n  (global-name \"com.apple.coreservices.launchservicesd\")\n  (global-name \"com.apple.lsd.mapdb\")\n  (global-name \"com.apple.system.opendirectoryd.api\")\n  (global-name \"com.apple.powerlogd\"))\n");
    if legado {
        p.push_str("(allow mach-lookup (global-name \"com.apple.SecurityServer\"))\n");
    }
    p.push_str("(allow file-read*\n  (literal \"/\")\n");
    for r in RUTAS_LECTURA_SISTEMA_SALA {
        p.push_str(&format!("  (subpath \"{r}\")\n"));
    }
    p.push_str("  (subpath \"/dev\")");
    for rt in RUNTIMES_HOME_SOLO_LECTURA {
        p.push_str(&format!("\n  (subpath \"{h}/{rt}\")"));
    }

    for regla in rutas_runtime_dinamicas_sala(&home, &soporte) {
        p.push_str(&format!("\n  {regla}"));
    }
    if let Some(cfg_p) = mcp_cfg {
        let cp = fs::canonicalize(cfg_p).unwrap_or_else(|_| cfg_p.to_path_buf());
        p.push_str(&format!("\n  (literal \"{}\")", escapar_sbpl(&cp)));
    }
    if let Ok(exe) = std::env::current_exe() {
        let ep = fs::canonicalize(&exe).unwrap_or(exe);

        p.push_str(&format!("\n  (literal \"{}\")", escapar_sbpl(&ep)));

        if let Some(parent) = ep.parent() {
            let deps = parent.join("deps");
            if deps.is_dir() {
                p.push_str(&format!("\n  (subpath \"{}\")", escapar_sbpl(&deps)));
            }
        }
    }
    p.push_str(")\n");
    p.push_str(
        "(allow file-write* file-ioctl\n  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  (literal \"/dev/tty\")\n  (literal \"/dev/dtracehelper\")\n  (subpath \"/dev/fd\"))\n",
    );

    p.push_str(&format!("(allow file-read* file-write*\n  (subpath \"{sr}\")"));
    if legado {
        p.push_str(&format!("\n  (subpath \"/private/tmp/indeev-sala-{sid}\")"));
    }
    p.push_str(")\n");
    match red {
        RedSala::Claude { puerto, socket_mcp } => {
            let socket = fs::canonicalize(socket_mcp).map_err(|_| "Puente Unix de sala no disponible")?;

            p.push_str(&format!("(allow network-outbound (remote tcp4 \"localhost:{puerto}\"))\n"));
            p.push_str(&format!("(allow network-outbound (remote unix-socket (literal \"{}\")))\n",
                escapar_sbpl(&socket)));
            let nombres = ARCHIVOS_CREDENCIALES_SALA.iter()
                .map(|nombre| nombre.replace('.', "[.]")).collect::<Vec<_>>().join("|");
            p.push_str(&format!("(deny file-read* file-write* (require-all (subpath \"{sr}\") (regex #\"/({nombres})$\")))\n"));
            p.push_str(&format!("(deny file-read* file-write* (subpath \"{sr}/claude_home/debug\"))\n"));
        }
        RedSala::Legada(puerto) | RedSala::Antigravity(puerto, _) => {
            if let RedSala::Antigravity(_, bin) = red {
                p.push_str(&format!("(allow network-bind network-inbound (require-all (local tcp4 \"localhost:*\") (process-path \"{}\")))\n", escapar_sbpl(bin)));
            }
            p.push_str("(allow network-outbound\n  (remote tcp \"*:443\")\n  (literal \"/private/var/run/mDNSResponder\"))\n");
            if let Some(puerto) = puerto {
                p.push_str(&format!("(allow network-outbound (remote ip \"localhost:{puerto}\"))\n"));
            }
        }
    }
    if legado && super::daemon::daemon_propietario() && mcp_cfg.is_some_and(|cfg|cfg.starts_with(soporte.join("run/arranque"))) {
        let socket=super::daemon::ruta_socket_daemon();
        let canon=fs::canonicalize(&socket).unwrap_or(socket);
        p.push_str(&format!("(allow network-outbound (remote unix-socket (literal \"{}\")))\n",escapar_sbpl(&canon)));
    }

    p.push_str("(deny process-exec (literal \"/usr/bin/security\"))\n");
    p.push_str(&format!(
        "(deny file-read* file-write*\n  (literal \"/usr/bin/security\")\n  (subpath \"{h}/.ssh\")\n  (subpath \"{h}/.aws\")\n  (subpath \"{h}/.gnupg\")\n  (literal \"{h}/.claude/.credentials.json\")\n  (literal \"{ctrl}\"))\n"
    ));

    p.push_str(&super::confinamiento::regla_deny_credenciales_cargo());

    if legado { SALA_PERFIL_RECIENTE.with(|c| *c.borrow_mut() = Some(sid.to_owned())); }
    super::bitacora::orquestacion(
        "info",
        "salas",
        "sala_host_confinada",
        None,
        None,
        None,
        json!({ "sala_id": sid, "seatbelt": "deny-default", "mcpSala": ["mcp__sala__*"], "processGroupAislado": true }),
    );
    Ok(p)
}

pub fn preparar_codex_home_aislado(sala_id: &str) -> Result<PathBuf, String> {
    let raiz = dir_raiz_sala(sala_id)?;
    let ch = raiz.join("codex_home");
    fs::create_dir_all(&ch).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&ch, fs::Permissions::from_mode(0o700));
    let auth_orig = sistema::home().join(".codex").join("auth.json");
    if auth_orig.is_file() {
        if let Ok(bytes) = fs::read(&auth_orig) {
            let _ = sistema::escribir_privado_0600(&ch.join("auth.json"), &bytes);
        }
    }
    let _ = sistema::escribir_privado_0600(&ch.join("config.toml"), b"# Sandbox aislado de Sala Compartida\n");
    Ok(ch)
}

pub fn preparar_gemini_home_aislado(sala_id: &str) -> Result<PathBuf, String> {
    let raiz = dir_raiz_sala(sala_id)?;
    let gh = raiz.join("gemini_home");
    let gem_dot = gh.join(".gemini");
    let agy_data = gem_dot.join("agy_data");
    for d in [&gh, &gem_dot, &agy_data] {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
        let _ = fs::set_permissions(d, fs::Permissions::from_mode(0o700));
    }
    let home = sistema::home();
    for nombre in ["antigravity-oauth-token", "installation_id", "jetski_state.pbtxt"] {
        let orig = home.join(".gemini").join("antigravity-cli").join(nombre);
        if orig.is_file() {
            if let Ok(bytes) = fs::read(&orig) {
                let _ = sistema::escribir_privado_0600(&agy_data.join(nombre), &bytes);
            }
        }
    }
    for nombre in ["oauth_creds.json", "google_accounts.json", "installation_id"] {
        let orig = home.join(".gemini").join(nombre);
        if orig.is_file() {
            if let Ok(bytes) = fs::read(&orig) {
                let _ = sistema::escribir_privado_0600(&gem_dot.join(nombre), &bytes);
            }
        }
    }
    Ok(gh)
}

fn validar_cadena_ruta_en_workspace(
    canon_ws: &Path,
    extra_lectura_canon: Option<&Path>,
    exigir_extra: bool,
    s_raw: &str,
    es_patron_glob: bool,
) -> Result<bool, String> {
    let s = s_raw.trim();
    if s.is_empty() {
        return Ok(false);
    }
    if s.contains('\0') || s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        return Err("Ruta con expansión '~' o nulo bloqueada en sandbox de sala".into());
    }
    let tiene_parent = Path::new(s)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));
    if tiene_parent && !Path::new(s).is_absolute() && extra_lectura_canon.is_none() {
        return Err("Traversal '..' bloqueado en sandbox de sala".into());
    }
    let base_limpia = if es_patron_glob {
        let idx = s.find(['*', '?', '[', '{']).unwrap_or(s.len());
        let pref = &s[..idx];
        if pref.is_empty() {
            if exigir_extra {
                return Err("Patrón sin directorio base verificable en sandbox de sala".into());
            }
            return Ok(true);
        }
        pref.trim_end_matches('/')
    } else {
        s
    };
    if base_limpia.is_empty() {
        if s.starts_with('/') || exigir_extra {
            return Err("Raíz '/' bloqueada en sandbox de sala".into());
        }
        return Ok(true);
    }
    let p = Path::new(base_limpia);
    let cand = if p.is_absolute() {
        p.to_path_buf()
    } else {
        canon_ws.join(p)
    };
    if tiene_parent && !cand.exists() {
        return Err("Componente '..' bloqueado en sandbox de sala".into());
    }
    if let Ok(meta) = fs::symlink_metadata(&cand) {
        if meta.file_type().is_symlink() {
            return Err("Enlaces simbólicos bloqueados en sandbox de sala".into());
        }
    }
    let resuelta = if cand.exists() {
        fs::canonicalize(&cand).map_err(|_| "Ruta inaccesible en sandbox".to_string())?
    } else if let Some(parent) = cand.parent() {
        fs::canonicalize(parent).map_err(|_| "Directorio padre fuera del sandbox".to_string())?
    } else {
        return Err("Ruta fuera del sandbox".into());
    };
    let dentro_ws = resuelta.starts_with(canon_ws);
    let dentro_extra = extra_lectura_canon
        .map(|ex| resuelta.starts_with(ex))
        .unwrap_or(false);
    if !dentro_ws && !dentro_extra {
        return Err("Acceso fuera del workspace de la sala denegado.".into());
    }
    if exigir_extra && !dentro_extra {
        return Err("Lectura directa del workspace bloqueada: usa mcp__sala__leer_aporte.".into());
    }
    if tiene_parent && !dentro_extra {
        return Err("Traversal '..' fuera de esquemas MCP bloqueado en sandbox de sala".into());
    }
    Ok(true)
}

fn inspeccionar_valor_sandbox_recursivo(
    canon_ws: &Path,
    extra_lectura_canon: Option<&Path>,
    exigir_extra: bool,
    clave_actual: Option<&str>,
    val: &Value,
    rutas_verificadas: &mut usize,
) -> Result<(), String> {
    const CLAVES_RUTA: &[&str] = &[
        "file_path",
        "path",
        "paths",
        "locations",
        "Path",
        "DirectoryPath",
        "SearchPath",
        "notebook_path",
        "directory",
        "root",
        "cwd",
        "target_file",
        "absolute_path",
    ];
    const CLAVES_PATRON: &[&str] = &["glob", "include", "pattern"];

    match val {
        Value::String(s) => {
            if s.contains('\0') || s.trim() == "~" || s.trim().starts_with("~/") {
                return Err("Traversal o ruta de usuario bloqueada en sandbox de sala".into());
            }
            let k = clave_actual.unwrap_or("");
            let es_clave_ruta = CLAVES_RUTA.contains(&k);
            let es_clave_patron = CLAVES_PATRON.contains(&k);
            let parece_ruta_abs = s.trim_start().starts_with('/');
            if !es_clave_ruta
                && (s == ".." || s.starts_with("../") || s.ends_with("/..") || s.contains("/../"))
            {
                return Err("Traversal '..' bloqueado en sandbox de sala".into());
            }
            if es_clave_ruta || (es_clave_patron && parece_ruta_abs) || parece_ruta_abs {
                if validar_cadena_ruta_en_workspace(canon_ws, extra_lectura_canon, exigir_extra, s, es_clave_patron)? {
                    *rutas_verificadas += 1;
                }
            } else if es_clave_patron && k != "pattern" {
                if validar_cadena_ruta_en_workspace(canon_ws, extra_lectura_canon, exigir_extra, s, true)? {
                    *rutas_verificadas += 1;
                }
            }
            Ok(())
        }
        Value::Array(arr) => {
            for item in arr {
                inspeccionar_valor_sandbox_recursivo(canon_ws, extra_lectura_canon, exigir_extra, clave_actual, item, rutas_verificadas)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (k, v) in map {
                inspeccionar_valor_sandbox_recursivo(canon_ws, extra_lectura_canon, exigir_extra, Some(k.as_str()), v, rutas_verificadas)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub fn validar_herramienta_sandbox_sala(
    sala_workspace: &Path,
    nombre: &str,
    entrada: &Value,
) -> Result<(), String> {
    if matches!(
        nombre,
        "mcp__sala__listar_aportes"
            | "mcp__sala__leer_aporte"
            | "mcp__sala__consultar_main"
            | "mcp__sala__entregar_hallazgo"
            | "sala/listar_aportes"
            | "sala/leer_aporte"
            | "sala/consultar_main"
            | "sala/entregar_hallazgo"
    ) {
        return Ok(());
    }

    if !matches!(nombre, "read_file" | "Read") {
        return Err(format!(
            "Herramienta «{nombre}» bloqueada por la política de Sandbox duro de Sala Compartida: usa mcp__sala__listar_aportes / mcp__sala__leer_aporte."
        ));
    }
    if entrada["__acp_sin_ubicacion"] == true {
        return Err("Solicitud de herramienta ACP sin ubicación verificable en el sandbox.".into());
    }
    let canon_ws = fs::canonicalize(sala_workspace).map_err(|_| "Workspace de sala inválido".to_string())?;
    let Some(dir_mcp_sala) = canon_ws
        .parent()
        .map(|raiz| raiz.join("gemini_home/.gemini/agy_data/mcp/sala"))
        .and_then(|p| fs::canonicalize(p).ok())
    else {
        return Err("Lectura directa bloqueada: sólo se permiten esquemas MCP de la sala (directorio inexistente).".into());
    };
    let mut rutas_verificadas = 0usize;
    inspeccionar_valor_sandbox_recursivo(&canon_ws, Some(&dir_mcp_sala), true, None, entrada, &mut rutas_verificadas)?;
    if rutas_verificadas == 0 {
        return Err("Lectura sin ruta explícita verificable dentro de los esquemas MCP de la sala.".into());
    }
    Ok(())
}

pub fn leer_aporte_workspace(
    sala_id: &str,
    ruta_rel: &str,
    max_bytes: Option<usize>,
) -> Result<Value, String> {
    let ws = dir_workspace_sala(sala_id)?;
    leer_aporte_en(&ws, sala_id, ruta_rel, max_bytes)
}

pub(super) fn leer_aporte_en(ws: &Path, sala_id: &str, ruta_rel: &str, max_bytes: Option<usize>) -> Result<Value, String> {
    let canon_ws = fs::canonicalize(ws).map_err(|_| "Workspace de sala no disponible".to_string())?;
    let limpia = ruta_rel.trim().trim_start_matches("./");
    let objetivo_rel = if limpia.is_empty() { "MISION.md" } else { limpia };

    if objetivo_rel.contains('\0')
        || objetivo_rel.contains("..")
        || Path::new(objetivo_rel).is_absolute()
        || (objetivo_rel != "MISION.md" && !objetivo_rel.starts_with("aportes/"))
    {
        return Err("Solo se permite leer 'MISION.md' o archivos dentro de 'aportes/'.".into());
    }

    let cand = canon_ws.join(objetivo_rel);
    let sym_meta = fs::symlink_metadata(&cand).map_err(|_| format!("No existe el archivo «{objetivo_rel}» en el sandbox"))?;
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return Err("El destino no es un archivo regular permitido en el sandbox.".into());
    }
    let canon_arch = fs::canonicalize(&cand).map_err(|_| "No se pudo verificar la ruta canónica del archivo".to_string())?;
    if !canon_arch.starts_with(&canon_ws) {
        return Err("Ruta fuera del workspace de la sala.".into());
    }

    use std::io::Read as _;
    let tope = max_bytes.unwrap_or(128 * 1024).clamp(1024, 512 * 1024);
    let total_bytes = sym_meta.len();
    let f = fs::File::open(&canon_arch).map_err(|e| format!("No se pudo abrir «{objetivo_rel}»: {e}"))?;
    let mut buf = Vec::new();
    f.take(tope as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Error leyendo «{objetivo_rel}»: {e}"))?;

    let es_binario = buf.iter().take(4096).any(|&b| b == 0);
    let contenido = if es_binario {
        format!("[Archivo binario de {total_bytes} bytes; inspecciona su esquema o pide al invitado versión textual]")
    } else {
        String::from_utf8_lossy(&buf).into_owned()
    };

    Ok(json!({
        "sala_id": sala_id,
        "ruta": objetivo_rel,
        "total_bytes": total_bytes,
        "leidos_bytes": buf.len(),
        "truncado": (total_bytes as usize) > buf.len(),
        "binario": es_binario,
        "contenido": contenido,
    }))
}

pub fn leer_imagen_aporte_workspace(sala_id: &str, ruta_rel: &str) -> Result<Option<Value>, String> {
    let sid = validar_sala_id(sala_id)?;
    let ws = dir_workspace_sala(&sid)?;
    leer_imagen_aporte_en(&ws, ruta_rel)
}

fn leer_imagen_aporte_en(ws: &Path, ruta_rel: &str) -> Result<Option<Value>, String> {
    let canon_ws = fs::canonicalize(ws).map_err(|_| "Workspace de sala no disponible".to_string())?;
    let limpia = ruta_rel.trim().trim_start_matches("./");
    if limpia.contains('\0')
        || limpia.contains("..")
        || Path::new(limpia).is_absolute()
        || !limpia.starts_with("aportes/")
    {
        return Ok(None);
    }
    let cand = canon_ws.join(limpia);
    let Ok(sym_meta) = fs::symlink_metadata(&cand) else {
        return Ok(None);
    };
    if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
        return Ok(None);
    }
    if sym_meta.len() == 0 || sym_meta.len() as usize > MAX_ARCHIVO_BYTES_DEFAULT {
        return Ok(None);
    }
    let Ok(canon_arch) = fs::canonicalize(&cand) else {
        return Ok(None);
    };
    let canon_aportes = fs::canonicalize(canon_ws.join("aportes")).unwrap_or_else(|_| canon_ws.join("aportes"));
    if !canon_arch.starts_with(&canon_aportes) {
        return Ok(None);
    }
    let bytes = fs::read(&canon_arch).map_err(|e| format!("Error leyendo imagen del sandbox: {e}"))?;
    let mime = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    };
    Ok(mime.map(|m| {
        json!({
            "mime": m,
            "datos": B64.encode(&bytes),
            "bytes": bytes.len(),
        })
    }))
}

pub fn listar_aportes_workspace(sala_id: &str) -> Result<Value, String> {
    let ws = dir_workspace_sala(sala_id)?;
    listar_aportes_en(&ws, sala_id)
}

pub(super) fn listar_aportes_en(ws: &Path, sala_id: &str) -> Result<Value, String> {
    let aportes_dir = ws.join("aportes");
    let mut archivos = Vec::new();
    if let Ok(rd) = fs::read_dir(&aportes_dir) {
        for e in rd.flatten() {
            let p = e.path();
            let Ok(meta) = fs::symlink_metadata(&p) else { continue };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            archivos.push(json!({
                "nombre": p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                "ruta": format!("aportes/{}", p.file_name().and_then(|n| n.to_str()).unwrap_or("")),
                "bytes": meta.len(),
            }));
        }
    }
    Ok(json!({
        "sala_id": sala_id,
        "mision": "MISION.md",
        "aportes": archivos,
    }))
}

fn escribir_archivo_mision(ws: &Path, cfg: &ConfigSalaHost) -> Result<(), String> {
    let cuerpo = format!(
        "# Sala Compartida Blindada · {}\n\n\
         - **Proyecto origen:** {}\n\
         - **Aislamiento:** Sandbox estricto de sólo lectura local (`workspace/`). Sin terminal, sin escritura sobre el repositorio del host y sin acceso a credenciales.\n\n\
         ## Objetivo y misión autorizada\n\
         {}\n\n\
         ## Reglas e instrucciones para el invitado\n\
         {}\n\n\
         ## Limitaciones del entorno\n\
         {}\n\n\
         ## Cápsula de contexto curada por el Host\n\
         {}\n",
        cfg.titulo.trim(),
        cfg.proyecto_nombre.trim(),
        cfg.mision.trim(),
        cfg.reglas.trim(),
        cfg.limitaciones.trim(),
        if cfg.capsula_contexto.trim().is_empty() {
            "(Sin contexto adicional pre-cargado)"
        } else {
            cfg.capsula_contexto.trim()
        }
    );
    sistema::escribir_privado_0600(&ws.join("MISION.md"), cuerpo.as_bytes())
}

fn calcular_bytes_dir(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| m.len()))
        .sum()
}

fn contar_archivos_dir(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.metadata().map(|m| m.is_file()).unwrap_or(false))
        .count() as u64
}

fn apagar_recursos_red_sala(sala: &SalaHostViva) {
    let mut admision = sala.admision.lock().unwrap();
    sala.publico.store(false, Ordering::SeqCst);
    *sala.vencimiento.lock().unwrap() = None;
    sala.verificacion.lock().unwrap().take();
    if admision.take().is_some() {
        sala.agente_ocupado.store(false, Ordering::SeqCst);
        *sala.parcial_vivo.lock().unwrap() = None;
    }
    if let Some(tx) = sala.detener_tx.lock().unwrap().take() {
        let _ = tx.send(());
    }
    if let Some(mut ch) = sala.tunel_child.lock().unwrap().take() {
        let _ = ch.start_kill();
    }
    *sala.identidad_pq.lock().unwrap() = None;
    sala.sesiones.lock().unwrap().clear();
    *sala.puerto_local.lock().unwrap() = 0;
    *sala.nivel_ssl.lock().unwrap() = "apagado".into();
    sala.url_web_base.lock().unwrap().clear();
    *sala.aviso_tunel.lock().unwrap() = None;
}

struct CierreRedSala<'a>(Option<&'a SalaHostViva>);

impl Drop for CierreRedSala<'_> {
    fn drop(&mut self) {
        if let Some(sala) = self.0 { apagar_recursos_red_sala(sala); }
    }
}

fn reservar_turno_invitado<'a>(
    sala: &SalaHostViva, canal: Option<&'a CanalAnfitrion>, max: u64,
) -> Result<Option<tokio::sync::mpsc::Permit<'a, TurnoInvitado>>, &'static str> {
    if sala.vencida() || !sala.publico.load(Ordering::SeqCst) || canal.is_some_and(|c| !*c.vigente.borrow()) {
        return Err("apagada");
    }
    if sala.turnos_usados.load(Ordering::SeqCst) >= max {
        return Err("limite");
    }
    if let Some(canal) = canal {
        return canal.turnos.try_reserve().map(Some).map_err(|_| "ocupado");
    }
    sala.agente_ocupado.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| None).map_err(|_| "ocupado")
}

fn admitir_turno_invitado(
    sala: &SalaHostViva, turno: TurnoInvitado, reserva: Option<tokio::sync::mpsc::Permit<'_, TurnoInvitado>>,
) -> u64 {
    let usados = sala.turnos_usados.fetch_add(1, Ordering::SeqCst) + 1;
    sala.agente_ocupado.store(true, Ordering::SeqCst);
    if let Some(reserva) = reserva {
        reserva.send(turno);
    } else {
        *sala.parcial_vivo.lock().unwrap() = Some(ParcialVivoSala {
            turno_seq: turno.evento.seq + 1, texto: String::new(), estado: "pensando".into(),
        });
    }
    usados
}

fn estado_sala_json(sala: &SalaHostViva, incluir_llave_enlace: bool) -> Value {
    let admision = sala.admision.lock().unwrap();
    let fase = sala.verificacion.lock().unwrap().as_ref().map(|v| v.fase);
    let publico = sala.publico.load(Ordering::SeqCst);
    let epoch = *sala.epoch.lock().unwrap();
    let cfg = sala.cfg.lock().unwrap().clone();
    let url_base = sala.url_web_base.lock().unwrap().clone();
    let nivel = sala.nivel_ssl.lock().unwrap().clone();
    let sesiones_activas = sala.sesiones.lock().unwrap().len();
    let id_pq = sala.identidad_pq.lock().unwrap().clone();

    let (url_web, url_indeev, huella_pk) = if publico && incluir_llave_enlace {
        if let Some(id) = id_pq {
            let frag = format!("#k={}&e={epoch}", id.psk_b64url());
            let web = format!("{url_base}{frag}");
            let ind = format!("indeev://sala?u={}{frag}", percent_encode_component(&url_base));
            (Some(web), Some(ind), Some(id.huella_llave_publica()))
        } else {
            (None, None, None)
        }
    } else {
        (None, None, None)
    };
    let vence_ms = sala.vencimiento.lock().unwrap().as_deref().copied();
    let aviso = sala.aviso_tunel.lock().unwrap().clone();
    drop(admision);
    let cf_ruta = buscar_cloudflared();
    let cf_firma = super::confinamiento::estado_firma_cloudflared_cacheado(cf_ruta.as_deref());

    json!({
        "ok": true,
        "existe": true,
        "sala_id": sala.sala_id,
        "epoch": epoch,
        "publico": publico,
        "workspace": sala.workspace.to_string_lossy(),
        "nivel_ssl": nivel,
        "verificando": nivel == "verificando",
        "fase_publicacion": fase,
        "https_verificado": publico && nivel == "cloudflared+pq",
        "aviso_tunel": aviso,
        "protocolo_cripto": PROTOCOLO_PQ,
        "url_web": url_web,
        "url_indeev": url_indeev,
        "huella_pk": huella_pk,
        "sesiones_activas": sesiones_activas,
        "turnos_usados": sala.turnos_usados.load(Ordering::SeqCst),
        "max_turnos": cfg.max_turnos.unwrap_or(30),
        "max_archivo_mb": cfg.max_archivo_mb.unwrap_or(5),
        "auto_off_min": cfg.auto_off_min.unwrap_or(60),
        "plazo": cfg.plazo,
        "vence_ms": vence_ms,
        "num_aportes": sala.num_aportes.load(Ordering::SeqCst),
        "cloudflared_instalado": cf_ruta.is_some(),
        "cloudflared_ruta": cf_ruta.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "firmaVerificada": cf_firma["firmaVerificada"].as_bool().unwrap_or(false),
        "teamId": super::confinamiento::TEAM_ID_CLOUDFLARE,
        "detalleFirma": cf_firma["detalleFirma"].as_str().unwrap_or_default(),
        "confinamiento": super::confinamiento::confinamiento_info(),
    })
}

pub fn buscar_cloudflared() -> Option<PathBuf> {
    let local = sistema::soporte().join("bin").join("cloudflared");
    if local.is_file() {
        return Some(local);
    }
    sistema::ruta_bin("cloudflared")
}

pub fn buscar_cloudflared_verificado() -> Option<(PathBuf, Value)> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let local = sistema::soporte().join("bin").join("cloudflared");
    if local.is_file() {
        cands.push(local);
    }
    if let Some(p) = sistema::ruta_bin("cloudflared") {
        if !cands.contains(&p) {
            cands.push(p);
        }
    }
    cands
        .into_iter()
        .find_map(|c| super::confinamiento::verificar_firma_cloudflared(&c).ok().map(|v| (c, v)))
}

async fn buscar_cloudflared_verificado_async() -> Option<(PathBuf, Value)> {
    tokio::task::spawn_blocking(buscar_cloudflared_verificado).await.ok().flatten()
}

fn auditar_firma_rechazada(ruta: &Path, detalle: &str, origen: &str) {
    super::bitacora::seguridad(
        "crit",
        "cloudflared",
        "firma_cloudflared_rechazada",
        origen,
        "bloqueado",
        json!({ "ruta": ruta.to_string_lossy(), "detalle": detalle }),
    );
}

pub fn estado_cloudflared_json() -> Value {
    let ruta = buscar_cloudflared();
    let firma = super::confinamiento::estado_firma_cloudflared(ruta.as_deref());
    json!({
        "instalado": ruta.is_some(),
        "ruta": ruta.map(|p| p.to_string_lossy().into_owned()),
        "firmaVerificada": firma["firmaVerificada"].as_bool().unwrap_or(false),
        "teamId": super::confinamiento::TEAM_ID_CLOUDFLARE,
        "detalleFirma": firma["detalleFirma"].as_str().unwrap_or_default(),
        "confinamiento": super::confinamiento::confinamiento_info(),
    })
}

pub async fn instalar_cloudflared() -> Result<Value, String> {
    static LOCK_INSTALACION: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let _guard = LOCK_INSTALACION
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;

    if let Some((ya, firma)) = buscar_cloudflared_verificado_async().await {
        return Ok(json!({
            "ok": true,
            "ya_instalado": true,
            "ruta": ya.to_string_lossy(),
            "firmaVerificada": true,
            "teamId": super::confinamiento::TEAM_ID_CLOUDFLARE,
            "detalleFirma": firma["detalleFirma"].clone(),
            "confinamiento": super::confinamiento::confinamiento_info(),
        }));
    }
    let local_previo = sistema::soporte().join("bin").join("cloudflared");
    if local_previo.is_file() {
        auditar_firma_rechazada(&local_previo, "binario local sin firma oficial: se elimina y se reinstala", "salas::instalar");
        let _ = fs::remove_file(&local_previo);
    }

    let bin_dir = sistema::soporte().join("bin");
    fs::create_dir_all(&bin_dir).map_err(|e| format!("No se pudo crear carpeta bin local: {e}"))?;
    #[cfg(unix)]
    let _ = fs::set_permissions(&bin_dir, fs::Permissions::from_mode(0o700));

    let stage_dir = bin_dir.join(format!(".tmp-cf-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("No se pudo preparar directorio temporal: {e}"))?;

    let arch_tgz = if cfg!(target_arch = "aarch64") {
        "cloudflared-darwin-arm64.tgz"
    } else {
        "cloudflared-darwin-amd64.tgz"
    };
    let url = format!("https://github.com/cloudflare/cloudflared/releases/latest/download/{arch_tgz}");
    let tgz_path = stage_dir.join("cloudflared.tgz");

    let dl_ok = tokio::process::Command::new("/usr/bin/curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "38", "-o"])
        .arg(&tgz_path)
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await;

    let error_directo: String;
    if let Ok(out) = dl_ok {
        if out.status.success() && tgz_path.is_file() {
            let untar = tokio::process::Command::new("/usr/bin/tar")
                .arg("-xzf")
                .arg(&tgz_path)
                .arg("-C")
                .arg(&stage_dir)
                .arg("cloudflared")
                .stdin(Stdio::null())
                .output()
                .await;
            let cand = stage_dir.join("cloudflared");
            let es_reg = fs::symlink_metadata(&cand)
                .map(|m| m.is_file() && !m.file_type().is_symlink())
                .unwrap_or(false);
            if untar.as_ref().is_ok_and(|o| o.status.success()) && es_reg {
                let cand_v = cand.clone();
                let firma = tokio::task::spawn_blocking(move || super::confinamiento::verificar_firma_cloudflared(&cand_v))
                    .await
                    .map_err(|e| format!("[FIRMA_CLOUDFLARED_INVALIDA] verificación interrumpida: {e}"))
                    .and_then(|r| r);
                let firma = match firma {
                    Ok(v) => v,
                    Err(e) => {
                        auditar_firma_rechazada(&cand, &e, "salas::instalar");
                        let _ = fs::remove_dir_all(&stage_dir);
                        return Err(e);
                    }
                };
                #[cfg(unix)]
                let _ = fs::set_permissions(&cand, fs::Permissions::from_mode(0o755));
                let _ = tokio::process::Command::new("/usr/bin/xattr")
                    .args(["-d", "com.apple.quarantine"])
                    .arg(&cand)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .await;
                let ver = tokio::process::Command::new(&cand)
                    .arg("--version")
                    .stdin(Stdio::null())
                    .output()
                    .await;
                if ver.as_ref().is_ok_and(|o| o.status.success()) {
                    let destino = bin_dir.join("cloudflared");
                    fs::rename(&cand, &destino).map_err(|e| format!("No se pudo instalar cloudflared: {e}"))?;
                    let _ = fs::remove_dir_all(&stage_dir);
                    return Ok(json!({
                        "ok": true,
                        "ya_instalado": false,
                        "metodo": "github-release",
                        "ruta": destino.to_string_lossy(),
                        "firmaVerificada": true,
                        "teamId": super::confinamiento::TEAM_ID_CLOUDFLARE,
                        "detalleFirma": firma["detalleFirma"].clone(),
                        "confinamiento": super::confinamiento::confinamiento_info(),
                    }));
                } else {
                    error_directo = "El binario descargado de cloudflared no pasó la verificación --version.".into();
                }
            } else {
                error_directo = "No se pudo extraer el paquete oficial cloudflared.tgz.".into();
            }
        } else {
            error_directo = format!(
                "No se pudo descargar cloudflared desde GitHub Releases ({})",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    } else {
        error_directo = "No se pudo ejecutar curl para descargar cloudflared.".into();
    }
    let _ = fs::remove_dir_all(&stage_dir);

    if let Some(brew) = sistema::ruta_bin("brew") {
        if let Ok(Ok(out)) = tokio::time::timeout(
            Duration::from_secs(90),
            tokio::process::Command::new(brew)
                .args(["install", "cloudflared"])
                .envs(sistema::entorno())
                .stdin(Stdio::null())
                .output(),
        )
        .await
        {
            if out.status.success() {
                match buscar_cloudflared_verificado_async().await {
                    Some((p, firma)) => {
                        return Ok(json!({
                            "ok": true,
                            "ya_instalado": false,
                            "metodo": "homebrew",
                            "ruta": p.to_string_lossy(),
                            "firmaVerificada": true,
                            "teamId": super::confinamiento::TEAM_ID_CLOUDFLARE,
                            "detalleFirma": firma["detalleFirma"].clone(),
                            "confinamiento": super::confinamiento::confinamiento_info(),
                        }));
                    }
                    None => {
                        if let Some(p) = sistema::ruta_bin("cloudflared") {
                            auditar_firma_rechazada(&p, "binario de Homebrew sin firma del Team ID de Cloudflare", "salas::instalar");
                        }
                        return Err(format!(
                            "[FIRMA_CLOUDFLARED_INVALIDA] El cloudflared instalado por Homebrew no está firmado por Cloudflare ({}). {error_directo}",
                            super::confinamiento::TEAM_ID_CLOUDFLARE
                        ));
                    }
                }
            }
        }
    }

    Err(if error_directo.is_empty() {
        "No fue posible instalar cloudflared automáticamente.".into()
    } else {
        error_directo
    })
}

fn registrar_evento_sala(
    sala: &SalaHostViva,
    tipo: &str,
    autor: &str,
    texto: &str,
    archivo: Option<Value>,
) -> EventoSala {
    let seq = sala.sig_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let ev = EventoSala {
        seq,
        ts_ms: ahora_ms(),
        tipo: tipo.to_owned(),
        autor: autor.to_owned(),
        texto: texto.to_owned(),
        archivo,
    };
    let mut evs = sala.eventos.lock().unwrap();
    evs.push(ev.clone());
    if evs.len() > MAX_EVENTOS_MEMORIA {
        let sobran = evs.len() - MAX_EVENTOS_MEMORIA;
        evs.drain(0..sobran);
    }
    ev
}

fn construir_bienvenida_sala(sala: &SalaHostViva) -> Value {
    let cfg = sala.cfg.lock().unwrap().clone();
    let evs = sala.eventos.lock().unwrap().clone();
    let parcial = sala.parcial_vivo.lock().unwrap().clone();
    json!({
        "sala_id": sala.sala_id,
        "epoch": *sala.epoch.lock().unwrap(),
        "titulo": cfg.titulo,
        "proyecto": cfg.proyecto_nombre,
        "mision": cfg.mision,
        "reglas": cfg.reglas,
        "limitaciones": cfg.limitaciones,
        "max_turnos": cfg.max_turnos.unwrap_or(30),
        "turnos_usados": sala.turnos_usados.load(Ordering::SeqCst),
        "max_archivo_mb": cfg.max_archivo_mb.unwrap_or(5),
        "ocupado": sala.agente_ocupado.load(Ordering::SeqCst),
        "eventos": evs,
        "parcial_vivo": parcial,
    })
}

fn http_json_curl(metodo: &str, url: &str, body_opt: Option<&[u8]>) -> Result<(u16, Vec<u8>), String> {
    use std::net::ToSocketAddrs;

    let mut pin_resolve: Option<String> = None;
    if let Some(resto) = url.strip_prefix("https://") {
        let authority = resto.split('/').next().unwrap_or("");
        let (host, port): (&str, u16) = if authority.starts_with('[') {
            let end = authority.find(']').ok_or("Autoridad IPv6 inválida")?;
            let h = &authority[1..end];
            let p = authority[end + 1..]
                .strip_prefix(':')
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(443);
            (h, p)
        } else if let Some((h, ps)) = authority.rsplit_once(':') {
            let p = ps.parse::<u16>().map_err(|_| "Puerto HTTPS inválido")?;
            (h, p)
        } else {
            (authority, 443)
        };
        let addrs: Vec<std::net::SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("No se pudo resolver el host de la sala ({host}): {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("El dominio {host} no resolvió a ninguna dirección IP"));
        }
        for sa in &addrs {
            if ip_es_privada_o_reservada(sa.ip()) {
                return Err(format!(
                    "Conexión bloqueada por protección anti-SSRF: {host} resolvió a una dirección privada o reservada ({})",
                    sa.ip()
                ));
            }
        }
        if host.parse::<std::net::IpAddr>().is_err() {
            let ip_fija = addrs[0].ip();
            pin_resolve = Some(format!("{host}:{port}:{ip_fija}"));
        }
    }

    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args([
        "-sS",
        "--proto",
        "=http,https",
        "--max-redirs",
        "0",
        "--max-filesize",
        "10485760",
        "--max-time",
        "20",
        "--connect-timeout",
        "8",
        "-X",
        metodo,
        "-w",
        "\n__HTTP_CODE__:%{http_code}",
    ]);
    if let Some(pin) = &pin_resolve {
        cmd.args(["--resolve", pin]);
    }
    if body_opt.is_some() {
        cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.arg("--").arg(url).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Error ejecutando transporte HTTP: {e}"))?;
    if let (Some(body), Some(mut sin)) = (body_opt, child.stdin.take()) {
        sin.write_all(body).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let marker = b"\n__HTTP_CODE__:";
    let stdout = &out.stdout;
    if let Some(pos) = stdout.windows(marker.len()).rposition(|w| w == marker) {
        let code_str = String::from_utf8_lossy(&stdout[pos + marker.len()..]);
        let code = code_str.trim().parse::<u16>().unwrap_or(0);
        return Ok((code, stdout[..pos].to_vec()));
    }
    Err("Respuesta HTTP sin código de estado".into())
}

async fn escribir_respuesta_http(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    csp: Option<&str>,
    cuerpo: &[u8],
) -> Result<(), std::io::Error> {
    let csp_hdr = csp
        .map(|c| format!("Content-Security-Policy: {c}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Referrer-Policy: no-referrer\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\n\
         Permissions-Policy: camera=(), microphone=(), geolocation=()\r\n\
         Connection: close\r\n\
         {csp_hdr}\r\n",
        cuerpo.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(cuerpo).await?;
    stream.flush().await
}

fn checar_rate_limit(ventana: &Mutex<VecDeque<Instant>>, max_por_min: usize) -> bool {
    let mut q = ventana.lock().unwrap();
    let ahora = Instant::now();
    while q.front().is_some_and(|t| ahora.duration_since(*t) > Duration::from_secs(60)) {
        q.pop_front();
    }
    if q.len() >= max_por_min {
        return false;
    }
    q.push_back(ahora);
    true
}

fn desalojar_ip_mas_antigua(m: &mut HashMap<String, VecDeque<Instant>>) {
    if let Some(vieja) = m
        .iter()
        .min_by_key(|(_, q)| q.back().copied().unwrap_or_else(Instant::now))
        .map(|(k, _)| k.clone())
    {
        m.remove(&vieja);
    }
}

fn checar_rate_limit_por_ip(
    mapa: &Mutex<HashMap<String, VecDeque<Instant>>>,
    ip_key: &str,
    max_por_min: usize,
) -> bool {
    let mut m = mapa.lock().unwrap();
    let ahora = Instant::now();
    if m.len() >= 256 && !m.contains_key(ip_key) {
        m.retain(|_, q| {
            q.back()
                .is_some_and(|t| ahora.duration_since(*t) <= Duration::from_secs(60))
        });
        if m.len() >= 256 {
            desalojar_ip_mas_antigua(&mut m);
        }
    }
    let q = m.entry(ip_key.to_owned()).or_default();
    while q
        .front()
        .is_some_and(|t| ahora.duration_since(*t) > Duration::from_secs(60))
    {
        q.pop_front();
    }
    if q.len() >= max_por_min {
        return false;
    }
    q.push_back(ahora);
    true
}

fn ip_en_cooldown_fallos(
    mapa: &Mutex<HashMap<String, VecDeque<Instant>>>,
    ip_key: &str,
    max_fallos_por_min: usize,
) -> bool {
    let mut m = mapa.lock().unwrap();
    let Some(q) = m.get_mut(ip_key) else {
        return false;
    };
    let ahora = Instant::now();
    while q
        .front()
        .is_some_and(|t| ahora.duration_since(*t) > Duration::from_secs(60))
    {
        q.pop_front();
    }
    q.len() >= max_fallos_por_min
}

fn registrar_fallo_ip(mapa: &Mutex<HashMap<String, VecDeque<Instant>>>, ip_key: &str) {
    let mut m = mapa.lock().unwrap();
    let ahora = Instant::now();
    if m.len() >= 256 && !m.contains_key(ip_key) {
        m.retain(|_, q| {
            q.back()
                .is_some_and(|t| ahora.duration_since(*t) <= Duration::from_secs(60))
        });
        if m.len() >= 256 {
            desalojar_ip_mas_antigua(&mut m);
        }
    }
    m.entry(ip_key.to_owned()).or_default().push_back(ahora);
}

impl SalaHostViva {
    fn vencida(&self) -> bool {
        self.vencimiento.lock().unwrap().as_deref().is_some_and(|fin| ahora_ms() >= *fin)
    }
}

async fn atender_conexion_http_sala(
    stream: TcpStream,
    peer_ip: std::net::IpAddr,
    sala: Arc<SalaHostViva>,
    app: Option<EmisorEventos>,
) -> Result<(), String> {
    if !sala.publico.load(Ordering::SeqCst) && sala.sesiones.lock().unwrap().is_empty()
        && *sala.nivel_ssl.lock().unwrap() != "verificando" {
        return Ok(());
    }
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    let n0 = tokio::time::timeout(
        Duration::from_secs(8),
        (&mut reader).take(4097).read_line(&mut req_line),
    )
    .await
    .map_err(|_| "timeout")?
    .map_err(|e| e.to_string())?;
    if n0 == 0 || req_line.len() > 4096 || !req_line.ends_with('\n') {
        return Ok(());
    }
    let mut parts = req_line.trim_end().split_whitespace();
    let metodo = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("");
    let ruta = target.split('?').next().unwrap_or("");

    let mut content_len: usize = 0;
    let mut cf_ip: Option<String> = None;
    let mut hdr_bytes = req_line.len();
    for _ in 0..64 {
        let mut h = String::new();
        let rem = (MAX_HEADER_BYTES + 1).saturating_sub(hdr_bytes) as u64;
        let nh = tokio::time::timeout(
            Duration::from_secs(5),
            (&mut reader).take(rem.max(1)).read_line(&mut h),
        )
        .await
        .map_err(|_| "timeout")?
        .map_err(|e| e.to_string())?;
        if nh == 0 {
            return Ok(());
        }
        hdr_bytes += nh;
        if hdr_bytes > MAX_HEADER_BYTES || !h.ends_with('\n') {
            let mut s = reader.into_inner();
            let _ = escribir_respuesta_http(&mut s, 431, "Header Fields Too Large", "text/plain", None, b"431").await;
            return Ok(());
        }
        let trim = h.trim_end_matches(['\r', '\n']);
        if trim.is_empty() {
            break;
        }
        if let Some((k, v)) = trim.split_once(':') {
            let kn = k.trim();
            if kn.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse::<usize>().map_err(|_| "Content-Length inválido")?;
            } else if peer_ip.is_loopback() && kn.eq_ignore_ascii_case("cf-connecting-ip") {
                let ip_cand = v.trim();
                if !ip_cand.is_empty() && ip_cand.len() <= 64 {
                    cf_ip = Some(ip_cand.to_owned());
                }
            }
        }
    }
    let ip_cliente = cf_ip.unwrap_or_else(|| peer_ip.to_string());

    if metodo == "GET" && ruta == "/favicon.ico" {
        let mut s = reader.into_inner();
        let _ = escribir_respuesta_http(&mut s, 204, "No Content", "image/x-icon", None, b"").await;
        return Ok(());
    }

    let prefijo = format!("/s/{}", sala.sala_id);
    let subruta = match ruta.strip_prefix(&prefijo) {
        Some("") | Some("/") => "/",
        Some(r) if r.starts_with('/') => r,
        _ => {
            let mut s = reader.into_inner();
            let _ = escribir_respuesta_http(&mut s, 404, "Not Found", "application/json", None, b"{\"error\":\"not_found\"}").await;
            return Ok(());
        }
    };

    let prueba = metodo == "GET" && subruta == "/" && *sala.nivel_ssl.lock().unwrap() == "verificando";
    if sala.vencida() || (!sala.publico.load(Ordering::SeqCst) && !prueba && (metodo.as_str(), subruta) != ("POST", "/eventos")) {
        let mut stream = reader.into_inner();
        let _ = escribir_respuesta_http(&mut stream, 409, "Conflict", "application/json", None, b"{\"error\":\"closed\"}").await;
        return Ok(());
    }

    let max_body = if subruta == "/aporte" {
        MAX_BODY_APORTE_CIFRADO
    } else {
        MAX_BODY_JSON_CIFRADO
    };
    if content_len > max_body {
        let mut s = reader.into_inner();
        let _ = escribir_respuesta_http(&mut s, 413, "Payload Too Large", "application/json", None, b"{\"error\":\"payload_too_large\"}").await;
        return Ok(());
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        tokio::time::timeout(Duration::from_secs(20), reader.read_exact(&mut body))
            .await
            .map_err(|_| "timeout body")?
            .map_err(|e| e.to_string())?;
    }
    let mut stream = reader.into_inner();

    let csp_estricta = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data: blob:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";

    match (metodo.as_str(), subruta) {
        ("GET", "/favicon.ico") => {
            let _ = escribir_respuesta_http(&mut stream, 204, "No Content", "image/x-icon", None, b"").await;
        }
        ("GET", "/outfit.woff2") => {
            const OUTFIT_WOFF2: &[u8] = include_bytes!("../../../ui/fuentes/outfit-latin-500-normal.woff2");
            let _ = escribir_respuesta_http(
                &mut stream,
                200,
                "OK",
                "font/woff2",
                Some(csp_estricta),
                OUTFIT_WOFF2,
            )
            .await;
        }
        ("GET", "/") => {
            let html = construir_html_web_sala(&sala.sala_id);
            let _ = escribir_respuesta_http(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                Some(csp_estricta),
                html.as_bytes(),
            )
            .await;
        }
        ("GET", "/app.js") => {
            let js = construir_js_web_sala(&sala.sala_id);
            let _ = escribir_respuesta_http(
                &mut stream,
                200,
                "OK",
                "text/javascript; charset=utf-8",
                Some(csp_estricta),
                js.as_bytes(),
            )
            .await;
        }
        ("GET", "/sala-pq.wasm") => {
            let _ = escribir_respuesta_http(
                &mut stream,
                200,
                "OK",
                "application/wasm",
                Some(csp_estricta),
                WASM_SALA_PQ,
            )
            .await;
        }
        ("POST", "/hello") => {
            if ip_en_cooldown_fallos(&sala.fallos_por_ip, &ip_cliente, 6)
                || !checar_rate_limit_por_ip(&sala.rpm_por_ip, &ip_cliente, 24)
                || !checar_rate_limit(&sala.ventana_rpm, 120)
            {
                let _ = escribir_respuesta_http(&mut stream, 429, "Too Many Requests", "application/json", None, b"{\"error\":\"rate_limit\"}").await;
                return Ok(());
            }
            let Some(id_pq) = sala.identidad_pq.lock().unwrap().clone() else {
                let _ = escribir_respuesta_http(&mut stream, 410, "Gone", "application/json", None, b"{\"error\":\"closed\"}").await;
                return Ok(());
            };
            let Ok(req_hello) = serde_json::from_slice::<SolicitudHelloPq>(&body) else {
                registrar_fallo_ip(&sala.fallos_por_ip, &ip_cliente);
                let _ = escribir_respuesta_http(&mut stream, 400, "Bad Request", "application/json", None, b"{\"error\":\"bad_json\"}").await;
                return Ok(());
            };
            match id_pq.emitir_hello_autenticado(&req_hello) {
                Ok(hello) => {
                    let b = serde_json::to_vec(&hello).unwrap_or_default();
                    let _ = escribir_respuesta_http(&mut stream, 200, "OK", "application/json", None, &b).await;
                }
                Err(_) => {
                    registrar_fallo_ip(&sala.fallos_por_ip, &ip_cliente);
                    let _ = escribir_respuesta_http(&mut stream, 403, "Forbidden", "application/json", None, b"{\"error\":\"hello_auth_failed\"}").await;
                }
            }
        }
        ("POST", "/handshake") => {
            if ip_en_cooldown_fallos(&sala.fallos_por_ip, &ip_cliente, 6)
                || !checar_rate_limit_por_ip(&sala.rpm_por_ip, &ip_cliente, 20)
                || !checar_rate_limit(&sala.ventana_rpm, 90)
            {
                let _ = escribir_respuesta_http(&mut stream, 429, "Too Many Requests", "application/json", None, b"{\"error\":\"cooldown\"}").await;
                return Ok(());
            }
            let Some(id_pq) = sala.identidad_pq.lock().unwrap().clone() else {
                let _ = escribir_respuesta_http(&mut stream, 410, "Gone", "application/json", None, b"{\"error\":\"closed\"}").await;
                return Ok(());
            };
            let Ok(req_hs) = serde_json::from_slice::<SolicitudHandshakePq>(&body) else {
                let _ = escribir_respuesta_http(&mut stream, 400, "Bad Request", "application/json", None, b"{\"error\":\"bad_json\"}").await;
                return Ok(());
            };
            let bv = construir_bienvenida_sala(&sala);
            match id_pq.aceptar_handshake(&req_hs, &bv) {
                Ok((sesion, resp_hs)) => {
                    sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
                    let alias = sesion.alias_remoto.clone();
                    let cli = sesion.cliente_tipo.clone();
                    let sas = sesion.sas.clone();
                    {
                        let _admision = sala.admision.lock().unwrap();
                        if !sala.publico.load(Ordering::SeqCst) || !sala.identidad_pq.lock().unwrap()
                            .as_ref().is_some_and(|actual| Arc::ptr_eq(actual, &id_pq)) {
                            return Err("Publicación de sala cancelada".into());
                        }
                        let mut map = sala.sesiones.lock().unwrap();
                        if map.len() >= MAX_SESIONES_INVITADOS {
                            if let Some(vieja) = map
                                .iter()
                                .min_by_key(|(_, s)| s.ultima_actividad())
                                .map(|(k, _)| k.clone())
                            {
                                map.remove(&vieja);
                            }
                        }
                        map.insert(sesion.sid.clone(), Arc::new(sesion));
                    }
                    if let Some(a) = &app {
                        let _ = a.emit(
                            "sala_host_evento",
                            json!({
                                "tipo": "invitado_conectado",
                                "sala_id": sala.sala_id,
                                "alias": alias,
                                "cliente": cli,
                                "sas": sas,
                            }),
                        );
                    }
                    let b = serde_json::to_vec(&resp_hs).unwrap_or_default();
                    let _ = escribir_respuesta_http(&mut stream, 200, "OK", "application/json", None, &b).await;
                }
                Err(_) => {
                    registrar_fallo_ip(&sala.fallos_por_ip, &ip_cliente);
                    let _ = escribir_respuesta_http(&mut stream, 403, "Forbidden", "application/json", None, b"{\"error\":\"pq_auth_failed\"}").await;
                }
            }
        }
        ("POST", "/eventos") => {
            let Ok(sobre) = serde_json::from_slice::<SobreCifradoPq>(&body) else {
                let _ = escribir_respuesta_http(&mut stream, 400, "Bad Request", "application/json", None, b"{}").await;
                return Ok(());
            };
            let Some(ses) = sala.sesiones.lock().unwrap().get(&sobre.sid).cloned() else {
                let _ = escribir_respuesta_http(&mut stream, 401, "Unauthorized", "application/json", None, b"{\"error\":\"session_expired\"}").await;
                return Ok(());
            };
            let Ok(req) = ses.abrir_json(&sobre) else {
                let _ = escribir_respuesta_http(&mut stream, 403, "Forbidden", "application/json", None, b"{\"error\":\"bad_mac\"}").await;
                return Ok(());
            };
            let desde = req["desde_seq"].as_u64().unwrap_or(0);
            let resp_plana = {
                let _admision = sala.admision.lock().unwrap();
                if !sala.sesiones.lock().unwrap().get(&sobre.sid).is_some_and(|actual| Arc::ptr_eq(actual, &ses)) {
                    return Err("Sesión de sala cerrada".into());
                }
                let nuevos: Vec<_> = sala.eventos.lock().unwrap().iter()
                    .filter(|e| e.seq > desde).cloned().collect();
                let parcial = sala.parcial_vivo.lock().unwrap().clone();
                let max_t = sala.cfg.lock().unwrap().max_turnos.unwrap_or(30);
                json!({
                    "ok": true,
                    "activo": sala.publico.load(Ordering::SeqCst),
                    "ocupado": sala.agente_ocupado.load(Ordering::SeqCst),
                    "turnos_usados": sala.turnos_usados.load(Ordering::SeqCst),
                    "max_turnos": max_t,
                    "eventos": nuevos,
                    "parcial_vivo": parcial,
                })
            };
            if let Ok(sobre_out) = ses.sellar_json(&resp_plana) {
                let b = serde_json::to_vec(&sobre_out).unwrap_or_default();
                let _ = escribir_respuesta_http(&mut stream, 200, "OK", "application/json", None, &b).await;
            }
        }
        ("POST", "/enviar") => {
            if !checar_rate_limit(&sala.ventana_rpm, 30) {
                let _ = escribir_respuesta_http(&mut stream, 429, "Too Many Requests", "application/json", None, b"{\"error\":\"rate_limit\"}").await;
                return Ok(());
            }
            let Ok(sobre) = serde_json::from_slice::<SobreCifradoPq>(&body) else {
                let _ = escribir_respuesta_http(&mut stream, 400, "Bad Request", "application/json", None, b"{}").await;
                return Ok(());
            };
            let Some(ses) = sala.sesiones.lock().unwrap().get(&sobre.sid).cloned() else {
                let _ = escribir_respuesta_http(&mut stream, 401, "Unauthorized", "application/json", None, b"{\"error\":\"session_expired\"}").await;
                return Ok(());
            };
            let Ok(req) = ses.abrir_json(&sobre) else {
                let _ = escribir_respuesta_http(&mut stream, 403, "Forbidden", "application/json", None, b"{\"error\":\"bad_mac\"}").await;
                return Ok(());
            };

            let texto = req["texto"].as_str().unwrap_or("").trim().to_owned();
            let max_t = sala.cfg.lock().unwrap().max_turnos.unwrap_or(30) as u64;
            let resp_plana = {
                let admision = sala.admision.lock().unwrap();
                if texto.is_empty() || texto.len() > 32_000 {
                    json!({ "ok": false, "error": "El mensaje debe tener entre 1 y 32,000 caracteres." })
                } else {
                    match reservar_turno_invitado(&sala, admision.as_ref(), max_t) {
                        Err("limite") => json!({ "ok": false, "limite": true, "error": "Se alcanzó el presupuesto máximo de turnos de este enlace." }),
                        Err("apagada") => json!({ "ok": false, "error": "Sala apagada" }),
                        Err(_) => json!({ "ok": false, "ocupado": true, "error": "El subagente sigue ocupado; espera a que termine." }),
                        Ok(reserva) => {
                            sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
                            let ev = registrar_evento_sala(&sala, "invitado", &ses.alias_remoto, &texto, None);
                            let turno = TurnoInvitado { evento: ev.clone(), nota: None };
                            let usados = admitir_turno_invitado(&sala, turno, reserva);
                            if let Some(a) = &app {
                                let _ = a.emit("sala_host_evento", json!({
                                    "tipo": "mensaje_invitado",
                                    "sala_id": sala.sala_id,
                                    "seq": ev.seq,
                                    "autor": ses.alias_remoto,
                                    "cliente": ses.cliente_tipo,
                                    "texto": texto,
                                    "turnos_usados": usados,
                                    "max_turnos": max_t,
                                }));
                            }
                            json!({ "ok": true, "evento": ev, "turnos_usados": usados, "max_turnos": max_t })
                        }
                    }
                }
            };

            if let Ok(sobre_out) = ses.sellar_json(&resp_plana) {
                let b = serde_json::to_vec(&sobre_out).unwrap_or_default();
                let _ = escribir_respuesta_http(&mut stream, 200, "OK", "application/json", None, &b).await;
            }
        }
        ("POST", "/aporte") => {
            if !checar_rate_limit(&sala.ventana_rpm, 15) {
                let _ = escribir_respuesta_http(&mut stream, 429, "Too Many Requests", "application/json", None, b"{\"error\":\"rate_limit\"}").await;
                return Ok(());
            }
            let Ok(sobre) = serde_json::from_slice::<SobreCifradoPq>(&body) else {
                let _ = escribir_respuesta_http(&mut stream, 400, "Bad Request", "application/json", None, b"{}").await;
                return Ok(());
            };
            let Some(ses) = sala.sesiones.lock().unwrap().get(&sobre.sid).cloned() else {
                let _ = escribir_respuesta_http(&mut stream, 401, "Unauthorized", "application/json", None, b"{\"error\":\"session_expired\"}").await;
                return Ok(());
            };
            let Ok(req) = ses.abrir_json(&sobre) else {
                let _ = escribir_respuesta_http(&mut stream, 403, "Forbidden", "application/json", None, b"{\"error\":\"bad_mac\"}").await;
                return Ok(());
            };

            let max_mb = sala.cfg.lock().unwrap().max_archivo_mb.unwrap_or(5).clamp(1, 5) as usize;
            let max_bytes = max_mb * 1024 * 1024;
            let nom_raw = req["nombre"].as_str().unwrap_or("aporte.txt");
            let nota = contenido::recortar(req["nota"].as_str().unwrap_or("").trim(), 2000);
            let datos_b64 = req["datos_b64"].as_str().unwrap_or("");

            let bytes = B64.decode(datos_b64.trim()).or_else(|_| b64url_decode(datos_b64));
            let resp_plana = {
                let admision = sala.admision.lock().unwrap();
                match bytes {
                    _ if sala.vencida() || !sala.publico.load(Ordering::SeqCst)
                        || admision.as_ref().is_some_and(|c| !*c.vigente.borrow()) => {
                        json!({ "ok": false, "error": "Sala apagada" })
                    }
                    Err(_) => json!({ "ok": false, "error": "Codificación base64 del archivo inválida." }),
                    Ok(bytes) if bytes.is_empty() || bytes.len() > max_bytes => {
                        json!({ "ok": false, "error": format!("El archivo debe pesar entre 1 byte y {max_mb} MB.") })
                    }
                    Ok(bytes)
                        if sala.num_aportes.load(Ordering::SeqCst) as usize >= MAX_ARCHIVOS_POR_SALA
                            || (sala.bytes_aportes.load(Ordering::SeqCst) as usize + bytes.len())
                                > MAX_TOTAL_APORTES_SALA =>
                    {
                        json!({ "ok": false, "error": "Se alcanzó la cuota máxima de archivos adjuntos en esta sala." })
                    }
                    Ok(bytes) => {
                        let idx = sala.num_aportes.fetch_add(1, Ordering::SeqCst) + 1;
                        let safe_name = format!("{idx:02}_{}", sanitizar_nombre_aporte(nom_raw));
                        let dest = sala.workspace.join("aportes").join(&safe_name);
                        if let Err(e) = sistema::escribir_privado_0600(&dest, &bytes) {
                            json!({ "ok": false, "error": format!("No se pudo guardar el archivo en el sandbox: {e}") })
                        } else {
                            sala.bytes_aportes.fetch_add(bytes.len() as u64, Ordering::SeqCst);
                            sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
                            let meta_arch = json!({
                                "nombre": safe_name,
                                "ruta_relativa": format!("aportes/{safe_name}"),
                                "bytes": bytes.len(),
                            });
                            let resumen = if nota.is_empty() {
                                format!("Archivo compartido en sandbox: `aportes/{safe_name}` ({} bytes)", bytes.len())
                            } else {
                                format!("Archivo compartido en sandbox: `aportes/{safe_name}` ({} bytes)\n\n{nota}", bytes.len())
                            };
                            let ev = registrar_evento_sala(
                                &sala,
                                "aporte",
                                &ses.alias_remoto,
                                &resumen,
                                Some(meta_arch.clone()),
                            );
                            let max_t = sala.cfg.lock().unwrap().max_turnos.unwrap_or(30) as u64;
                            let dispara_turno = reservar_turno_invitado(&sala, admision.as_ref(), max_t)
                                .map(|r| admitir_turno_invitado(&sala, TurnoInvitado { evento: ev.clone(), nota: Some(nota.to_owned()) }, r))
                                .is_ok();
                            if let Some(a) = &app {
                                let _ = a.emit(
                                    "sala_host_evento",
                                    json!({
                                        "tipo": "aporte_invitado",
                                        "sala_id": sala.sala_id,
                                        "seq": ev.seq,
                                        "autor": ses.alias_remoto,
                                        "archivo": meta_arch,
                                        "nota": nota,
                                        "dispara_turno": dispara_turno,
                                    }),
                                );
                            }
                            json!({ "ok": true, "evento": ev, "archivo": meta_arch, "dispara_turno": dispara_turno })
                        }
                    }
                }
            };

            if let Ok(sobre_out) = ses.sellar_json(&resp_plana) {
                let b = serde_json::to_vec(&sobre_out).unwrap_or_default();
                let _ = escribir_respuesta_http(&mut stream, 200, "OK", "application/json", None, &b).await;
            }
        }
        _ => {
            let _ = escribir_respuesta_http(&mut stream, 405, "Method Not Allowed", "application/json", None, b"{\"error\":\"method_not_allowed\"}").await;
        }
    }

    Ok(())
}

const WASM_SALA_PQ: &[u8] = include_bytes!("../../sala-pq-wasm/sala-pq.wasm");
const SRI_WASM_SALA_PQ: &str = include_str!("../../sala-pq-wasm/sala-pq.sri");
const CARGADOR_WASM_SALA_PQ: &str = include_str!("../../sala-pq-wasm/cliente.js");

fn sri_sha384(bytes: &[u8]) -> String {
    format!("sha384-{}", B64.encode(Sha384::digest(bytes)))
}

fn construir_html_web_sala(sala_id: &str) -> String {
    let sri_app = sri_sha384(construir_js_web_sala(sala_id).as_bytes());
    format!(
        r####"<!doctype html>
<html lang="es" data-tema="oscuro">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>indeev-code · Sala Compartida Blindada</title>
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 48 48'%3E%3Crect x='14' y='5' width='31' height='26' rx='5.5' fill='%235a7094' stroke='%23142239' stroke-width='1.6'/%3E%3Crect x='9.5' y='10' width='31' height='26' rx='5.5' fill='%237f95b8' stroke='%23142239' stroke-width='1.6'/%3E%3Crect x='5' y='15' width='31' height='26' rx='5.5' fill='%23dfe7f3' stroke='%23142239' stroke-width='1.6'/%3E%3Cpath d='M11 23L16.2 28L11 33' fill='none' stroke='%23047857' stroke-width='3.4' stroke-linecap='round' stroke-linejoin='round'/%3E%3Cpath d='M20.5 33H29' fill='none' stroke='%230a8aa3' stroke-width='3.4' stroke-linecap='round'/%3E%3C/svg%3E">
<style>
@font-face {{
  font-family: "Outfit Marca";
  src: url("/s/{sala_id}/outfit.woff2") format("woff2");
  font-weight: 500;
  font-display: swap;
}}
:root {{
  color-scheme: dark;
  --bg: #0d0f14;
  --surface: #141821;
  --elevated: #1b2130;
  --soft: rgba(148, 163, 184, .09);
  --line: rgba(226, 232, 240, .09);
  --line-strong: rgba(226, 232, 240, .16);
  --txt: #edf2fb;
  --muted: #94a3b8;
  --accent: #34d399;
  --accent-ink: #062218;
  --accent-bg: rgba(52, 211, 153, .12);
  --accent-ring: rgba(52, 211, 153, .22);
  --guest-bg: rgba(52, 211, 153, .10);
  --guest-line: rgba(52, 211, 153, .26);
  --code-bg: #090b10;
  --err: #fb7185;
  --err-bg: rgba(251, 113, 133, .11);
  --topbar-bg: rgba(13, 15, 20, .84);
  --mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  --sans: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
  --ease: cubic-bezier(0.22, 1, 0.36, 1);
}}
html[data-tema="claro"] {{
  color-scheme: light;
  --bg: #f6f7f9;
  --surface: #ffffff;
  --elevated: #eef1f6;
  --soft: rgba(15, 23, 42, .055);
  --line: rgba(15, 23, 42, .09);
  --line-strong: rgba(15, 23, 42, .18);
  --txt: #0f172a;
  --muted: #475569;
  --accent: #059669;
  --accent-ink: #ffffff;
  --accent-bg: rgba(5, 150, 105, .10);
  --accent-ring: rgba(5, 150, 105, .18);
  --guest-bg: rgba(5, 150, 105, .08);
  --guest-line: rgba(5, 150, 105, .24);
  --code-bg: #f1f5f9;
  --err: #e11d48;
  --err-bg: rgba(225, 29, 72, .08);
  --topbar-bg: rgba(246, 247, 249, .86);
}}
*, *::before, *::after {{ box-sizing: border-box; }}
html, body {{
  margin: 0; padding: 0; width: 100%; max-width: 100%; overflow-x: hidden;
  height: 100vh; height: 100dvh;
  background: var(--bg); color: var(--txt);
  font: 14px/1.56 var(--sans); -webkit-font-smoothing: antialiased;
}}
body {{ display: flex; flex-direction: column; position: relative; }}
.oculto {{ display: none !important; }}

/* Cabecera sticky con marca oficial indeev-code y cero recortes */
.topbar {{
  position: sticky; top: 0; z-index: 30; flex: none; width: 100%;
  background: var(--topbar-bg);
  backdrop-filter: blur(16px) saturate(1.35);
  -webkit-backdrop-filter: blur(16px) saturate(1.35);
  border-bottom: 1px solid var(--line);
  padding: max(10px, env(safe-area-inset-top)) clamp(12px, 3vw, 24px) 10px;
}}
.topbar-inner {{
  max-width: 920px; margin: 0 auto; width: 100%; min-width: 0;
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
}}
.marca {{
  display: inline-flex; align-items: center; gap: 8px; min-width: 0; flex: 0 1 auto;
  color: var(--txt); user-select: none;
}}
.marca-simbolo {{ width: 23px; height: 23px; flex: none; overflow: visible; }}
.marca-nombre {{ height: 17px; width: auto; flex: none; }}
.marca-rombo, .marca-code {{ fill: var(--accent); }}
.marca-code {{ font-family: "Outfit Marca", var(--sans); font-weight: 500; letter-spacing: -2.4px; }}
.marca .losa {{ transform-box: fill-box; transform-origin: center; animation: marca-losa .58s cubic-bezier(.2,.9,.25,1.15) both; }}
.marca .l1 {{ animation-delay: .04s; }} .marca .l2 {{ animation-delay: .15s; }} .marca .l3 {{ animation-delay: .26s; }}
.marca .prompt {{ stroke-dasharray: 1; animation: marca-trazo .42s .52s ease-out both; }}
@keyframes marca-losa {{ from {{ opacity: 0; transform: translate(-4px, 6px) scale(.86); }} to {{ opacity: 1; transform: none; }} }}
@keyframes marca-trazo {{ from {{ stroke-dashoffset: 1; }} to {{ stroke-dashoffset: 0; }} }}
.brand-sep {{ width: 1px; height: 14px; background: var(--line-strong); flex: none; }}
.brand-sub {{ font-size: 12px; font-weight: 550; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}

.topbar-actions {{
  display: flex; align-items: center; gap: 6px; flex: 0 0 auto; min-width: 0;
}}
.pill {{
  display: inline-flex; align-items: center; gap: 5px; height: 28px; padding: 0 9px;
  border-radius: 7px; font: 550 11.5px/1 var(--mono); font-variant-numeric: tabular-nums;
  background: var(--soft); color: var(--muted); border: 1px solid var(--line);
  white-space: nowrap; flex-shrink: 0;
}}
.pill-dot {{
  width: 6px; height: 6px; border-radius: 50%; background: var(--accent);
  box-shadow: 0 0 8px var(--accent);
}}
.pill.pq {{ color: var(--txt); border-color: var(--guest-line); background: var(--accent-bg); }}
.pill.interactivo {{ cursor: pointer; transition: border-color .14s ease, background .14s ease; }}
.pill.interactivo:hover {{ border-color: var(--accent); color: var(--txt); }}
.txt-largo {{ display: inline; }}
.txt-corto {{ display: none; }}

.btn {{
  display: inline-flex; align-items: center; justify-content: center; gap: 6px;
  height: 28px; padding: 0 10px; border-radius: 7px;
  border: 1px solid var(--line); background: var(--surface); color: var(--txt);
  font: 550 12px/1 var(--sans); cursor: pointer; white-space: nowrap; flex-shrink: 0;
  transition: border-color .14s ease, background .14s ease, transform .12s var(--ease);
}}
.btn:hover:not(:disabled) {{ border-color: var(--line-strong); background: var(--elevated); }}
.btn:active:not(:disabled) {{ transform: scale(0.97); }}
.btn:disabled {{ opacity: .42; cursor: not-allowed; }}
.btn svg {{ width: 14px; height: 14px; flex: none; }}
.btn-icon {{ width: 28px; padding: 0; }}

/* Área principal de lectura */
main {{
  flex: 1; min-height: 0; overflow-y: auto; overflow-x: hidden;
  padding: 16px clamp(12px, 3vw, 24px) 8px;
  scroll-behavior: smooth;
}}
.lane {{
  max-width: 820px; width: 100%; margin: 0 auto;
  display: flex; flex-direction: column; gap: 14px;
}}

/* Tarjeta de contexto / misión auto-colapsable */
.rules-card {{
  background: var(--surface); border: 1px solid var(--line); border-radius: 13px;
  padding: 14px 16px; display: flex; flex-direction: column; gap: 11px;
  transition: padding .18s var(--ease);
}}
.rules-head {{
  display: flex; align-items: center; justify-content: space-between; gap: 10px; min-width: 0;
}}
.rules-tit-wrap {{ min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 2px; }}
.rules-head h1 {{
  margin: 0; font: 500 16px/1.25 "Outfit Marca", var(--sans); letter-spacing: -.01em;
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}}
.rules-proy {{ color: var(--muted); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
.rules-head-der {{ display: flex; align-items: center; gap: 6px; flex: none; }}
.rules-body {{ display: flex; flex-direction: column; gap: 10px; }}
.rules-card.plegada {{ padding: 9px 13px; }}
.rules-card.plegada .rules-body,
.rules-card.plegada .rules-proy {{ display: none; }}
.rules-card.plegada .rules-head h1 {{ font-size: 13.5px; }}
.rules-grid {{
  display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 9px;
}}
.rule-box {{
  background: var(--soft); border: 1px solid var(--line); border-radius: 9px; padding: 9px 11px;
}}
.rule-box b {{
  display: block; font-size: 10.8px; color: var(--accent);
  text-transform: uppercase; letter-spacing: .045em; margin-bottom: 3px;
}}
.rule-box p {{ margin: 0; font-size: 12.4px; color: var(--muted); line-height: 1.45; white-space: pre-line; }}
.rules-foot {{ color: var(--muted); font-size: 11.3px; line-height: 1.4; }}

/* Conversación */
.msgs {{ display: flex; flex-direction: column; gap: 14px; padding-bottom: 10px; }}
.msg {{ display: flex; flex-direction: column; gap: 5px; max-width: 100%; min-width: 0; animation: msg-in .18s var(--ease) both; }}
@keyframes msg-in {{ from {{ opacity: 0; transform: translateY(4px); }} to {{ opacity: 1; transform: none; }} }}

.msg.invitado {{
  align-self: flex-end; width: fit-content; max-width: min(82%, 620px);
  background: var(--guest-bg); border: 1px solid var(--guest-line);
  padding: 10px 14px; border-radius: 15px 15px 4px 15px;
}}
.msg.aporte {{
  align-self: flex-end; width: fit-content; max-width: min(86%, 620px);
  background: var(--surface); border: 1px solid var(--guest-line);
  padding: 10px 13px; border-radius: 14px 14px 4px 14px;
}}
.msg.asistente, .msg.host {{
  align-self: stretch; background: var(--surface); border: 1px solid var(--line);
  padding: 13px 16px; border-radius: 13px;
}}
.msg.sistema {{
  align-self: center; background: var(--soft); border: 1px solid var(--line);
  padding: 7px 12px; border-radius: 999px; font-size: 12px; color: var(--muted);
}}
.msg.sistema .msg-meta {{ display: none; }}

.msg-meta {{
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  font: 550 11.5px/1 var(--sans); color: var(--muted); font-variant-numeric: tabular-nums;
}}
.msg-autor {{ display: inline-flex; align-items: center; gap: 6px; color: var(--txt); font-weight: 600; }}
.msg-autor svg {{ width: 15px; height: 15px; flex: none; }}
.msg.invitado .msg-autor {{ color: var(--accent); }}

.msg-body {{
  font-size: 14px; line-height: 1.6; word-break: break-word; overflow-wrap: anywhere;
}}
.msg-body p {{ margin: 0 0 8px; }}
.msg-body p:last-child {{ margin-bottom: 0; }}
.msg-body ul, .msg-body ol {{ margin: 4px 0 8px; padding-left: 20px; }}
.msg-body li {{ margin: 2px 0; }}
.msg-body code {{
  font: 12.3px/1.4 var(--mono); background: var(--soft);
  border: 1px solid var(--line); padding: 1px 5px; border-radius: 5px;
}}
.code-card {{
  margin: 8px 0; border-radius: 9px; border: 1px solid var(--line);
  background: var(--code-bg); overflow: hidden;
}}
.code-head {{
  display: flex; align-items: center; justify-content: space-between;
  padding: 5px 10px; background: var(--soft); border-bottom: 1px solid var(--line);
  font: 550 11px/1 var(--mono); color: var(--muted);
}}
.btn-copy-code {{
  border: 0; background: transparent; color: var(--muted); font: 550 11px/1 var(--sans);
  cursor: pointer; padding: 3px 6px; border-radius: 4px;
}}
.btn-copy-code:hover {{ color: var(--txt); background: var(--soft); }}
.code-card pre {{
  margin: 0; padding: 10px 12px; overflow-x: auto; font: 12.3px/1.5 var(--mono);
}}
.code-card pre code {{ background: none; border: 0; padding: 0; }}

/* Estado en vivo del subagente */
.live-stage {{
  display: inline-flex; align-items: center; gap: 8px; color: var(--muted); font-size: 13.2px;
}}
.live-pulse {{
  width: 8px; height: 8px; border-radius: 50%; background: var(--accent);
  animation: pulse-dot 1.4s ease-in-out infinite;
}}
@keyframes pulse-dot {{
  0%, 100% {{ transform: scale(.88); opacity: .55; }}
  50% {{ transform: scale(1.18); opacity: 1; }}
}}
.stream-cursor::after {{
  content: ""; display: inline-block; width: 6px; height: 14px; margin-left: 3px;
  vertical-align: -2px; border-radius: 2px; background: var(--accent);
  animation: pulse-dot 1s steps(2) infinite;
}}

/* Composer Dock unificado estilo app nativa */
.composer {{
  position: sticky; bottom: 0; z-index: 25; flex: none; width: 100%;
  padding: 8px clamp(12px, 3vw, 24px) max(12px, env(safe-area-inset-bottom));
  background: linear-gradient(to top, var(--bg) 78%, transparent);
}}
.composer-inner {{
  max-width: 820px; width: 100%; margin: 0 auto;
  display: flex; flex-direction: column; gap: 6px;
}}
.composer-dock {{
  display: flex; flex-direction: column; gap: 6px;
  background: var(--surface); border: 1px solid var(--line-strong);
  border-radius: 15px; padding: 7px 8px;
  box-shadow: 0 8px 26px rgba(0, 0, 0, .18);
  transition: border-color .15s ease, box-shadow .15s ease;
}}
.composer-dock:focus-within {{
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-ring), 0 8px 26px rgba(0, 0, 0, .2);
}}
.pending-file {{
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
  padding: 5px 9px; border-radius: 9px; background: var(--soft); border: 1px solid var(--line);
  font-size: 12px;
}}
.pending-file-info {{ display: flex; align-items: center; gap: 7px; min-width: 0; }}
.pending-file-info span {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--mono); font-size: 11.5px; }}
.pending-thumb {{ width: 26px; height: 26px; border-radius: 5px; object-fit: cover; flex: none; }}
.composer-row {{ display: flex; align-items: flex-end; gap: 7px; }}
.dock-btn {{
  width: 34px; height: 34px; border-radius: 10px; border: 1px solid var(--line);
  background: var(--soft); color: var(--txt); display: grid; place-items: center;
  cursor: pointer; flex: none; transition: background .14s ease, border-color .14s ease, transform .12s var(--ease);
}}
.dock-btn:hover:not(:disabled) {{ background: var(--elevated); border-color: var(--line-strong); }}
.dock-btn:active:not(:disabled) {{ transform: scale(0.95); }}
.dock-btn:disabled {{ opacity: .38; cursor: not-allowed; }}
.dock-btn svg {{ width: 16px; height: 16px; }}
.dock-btn.send {{
  background: var(--accent); color: var(--accent-ink); border-color: var(--accent);
}}
.dock-btn.send:hover:not(:disabled) {{ filter: brightness(1.06); }}
textarea {{
  flex: 1; min-width: 0; min-height: 34px; max-height: 156px; resize: none;
  border: 0; background: transparent; color: var(--txt);
  padding: 6px 4px; font: 14px/1.45 var(--sans); outline: none; overflow-y: hidden;
}}
textarea::placeholder {{ color: var(--muted); }}
.status-line {{
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
  padding: 0 4px; font-size: 11.3px; color: var(--muted); min-width: 0;
}}
.status-izq {{ display: inline-flex; align-items: center; gap: 6px; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
.status-der {{ font-family: var(--mono); font-size: 10.8px; white-space: nowrap; flex: none; }}

.err-banner {{
  background: var(--err-bg); border: 1px solid rgba(251, 113, 133, .38);
  color: var(--err); padding: 11px 14px; border-radius: 11px; font-size: 13px;
}}
.drop-overlay {{
  position: fixed; inset: 10px; z-index: 60; border-radius: 16px;
  border: 2px dashed var(--accent); background: rgba(13, 15, 20, .82);
  backdrop-filter: blur(8px); display: grid; place-items: center;
  color: var(--txt); font: 550 15px var(--sans); pointer-events: none;
}}

@media (max-width: 720px) {{
  .txt-largo {{ display: none; }}
  .txt-corto {{ display: inline; }}
  .brand-sep, .brand-sub {{ display: none; }}
  .marca-nombre {{ height: 15px; }}
  .marca-simbolo {{ width: 21px; height: 21px; }}
  .rules-grid {{ grid-template-columns: 1fr; }}
  .msg.invitado, .msg.aporte {{ max-width: 92%; }}
  textarea {{ font-size: 16px; }}
  .status-der {{ display: none; }}
  .status-izq {{ white-space: normal; line-height: 1.35; }}
}}
@media (max-width: 400px) {{
  .topbar-actions {{ gap: 4px; }}
  .pill {{ padding: 0 7px; font-size: 10.8px; }}
  .btn {{ padding: 0 8px; font-size: 11.3px; }}
}}
@media (prefers-reduced-motion: reduce) {{
  .marca .losa, .marca .prompt, .msg, .live-pulse, .stream-cursor::after {{ animation: none; }}
}}
</style>
</head>
<body data-sala="{sala_id}">
<div id="drop-overlay" class="drop-overlay oculto">Suelta el archivo o imagen para cifrarlo y enviarlo al sandbox</div>
<header class="topbar">
  <div class="topbar-inner">
    <div class="marca" title="indeev-code · Sala Compartida Blindada">
      <svg class="marca-simbolo" aria-hidden="true" viewBox="0 0 48 48">
        <rect class="losa l1" x="14" y="5" width="31" height="26" rx="5.5" fill="#5a7094" stroke="#142239" stroke-width="1.6"/>
        <rect class="losa l2" x="9.5" y="10" width="31" height="26" rx="5.5" fill="#7f95b8" stroke="#142239" stroke-width="1.6"/>
        <rect class="losa l3" x="5" y="15" width="31" height="26" rx="5.5" fill="#dfe7f3" stroke="#142239" stroke-width="1.6"/>
        <g fill="none" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round">
          <path class="prompt" d="M11 23L16.2 28L11 33" stroke="#047857" pathLength="1"/>
          <path class="cursor" d="M20.5 33H29" stroke="#0a8aa3"/>
        </g>
      </svg>
      <svg class="marca-nombre" aria-label="indeev-code" viewBox="0 0 455 77"><g transform="translate(8 8) scale(0.08)"><g fill="currentColor"><path d="M61 754L61 274L171 274L171 754Z"/><path d="M594 754L594 477Q594 429 563.5 398Q533 367 485 367Q453 367 428 381Q403 395 389 420Q375 445 375 477L375 754L265 754L265 274L375 274L375 328Q395 304 423 288Q465 264 518 264Q572 264 614 291.5Q656 319 680 362.5Q704 406 704 453L704 754Z"/><path d="M987 764Q922 764 869.5 731Q817 698 786.5 641.5Q756 585 756 515Q756 444 786.5 387.5Q817 331 869.5 297.5Q922 264 987 264Q1042 264 1085 287Q1113 303 1134 327L1134 34L1244 34L1244 754L1134 754L1134 702Q1114 725 1085 740Q1042 764 987 764ZM1005 660Q1046 660 1076.5 641.5Q1107 623 1124 590Q1141 557 1141 514Q1141 471 1124 438Q1107 405 1076.5 386.5Q1046 368 1006 368Q965 368 934.5 386.5Q904 405 886.5 438Q869 471 869 514Q869 557 886.5 590Q904 623 934.5 641.5Q965 660 1005 660Z"/><path d="M1559 764Q1487 764 1429.5 731.5Q1372 699 1338.5 642Q1305 585 1305 514Q1305 443 1338 386.5Q1371 330 1427.5 297Q1484 264 1553 264Q1620 264 1671.5 295Q1723 326 1752.5 380Q1782 434 1782 503Q1782 515 1780.5 527.5Q1779 540 1776 555L1418 555Q1422 574 1431 590Q1449 624 1482 642.5Q1515 661 1558 661Q1595 661 1626.5 648Q1658 635 1680 610L1750 681Q1715 722 1665 743Q1615 764 1559 764ZM1418 465L1674 465Q1669 444 1661 427Q1646 397 1618.5 381Q1591 365 1551 365Q1509 365 1478 383Q1447 401 1430 433Q1422 448 1418 465Z"/><path d="M2063 764Q1991 764 1933.5 731.5Q1876 699 1842.5 642Q1809 585 1809 514Q1809 443 1842 386.5Q1875 330 1931.5 297Q1988 264 2057 264Q2124 264 2175.5 295Q2227 326 2256.5 380Q2286 434 2286 503Q2286 515 2284.5 527.5Q2283 540 2280 555L1922 555Q1926 574 1935 590Q1953 624 1986 642.5Q2019 661 2062 661Q2099 661 2130.5 648Q2162 635 2184 610L2254 681Q2219 722 2169 743Q2119 764 2063 764ZM1922 465L2178 465Q2173 444 2165 427Q2150 397 2122.5 381Q2095 365 2055 365Q2013 365 1982 383Q1951 401 1934 433Q1926 448 1922 465Z"/><path d="M2498 754L2279 274L2401 274L2532 581L2664 274L2781 274L2562 754Z"/></g><path d="M107.101,16.027 Q117,6.128 126.899,16.027 L220.973,110.101 Q230.872,120 220.973,129.899 L126.899,223.973 Q117,233.872 107.101,223.973 L13.027,129.899 Q3.128,120 13.027,110.101Z" class="marca-rombo"/></g><text class="marca-code" x="229" y="68.3" font-size="80">-code</text></svg>
      <span class="brand-sep" aria-hidden="true"></span>
      <span class="brand-sub">Sala Blindada</span>
    </div>
    <div class="topbar-actions">
      <span class="pill pq" id="b-pq" title="Cifrado híbrido post-cuántico ML-KEM-768 (FIPS 203) + X25519 + AES-256-GCM">
        <i class="pill-dot"></i>
        <span id="b-pq-largo" class="txt-largo">Conectando…</span>
        <span id="b-pq-corto" class="txt-corto">PQ</span>
      </span>
      <span class="pill" id="b-turnos" title="Turnos disponibles en este enlace">--</span>
      <button type="button" class="btn oculto" id="btn-abrir-app" title="Vincular esta sala directamente en tu app nativa indeev-code">
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M6 3H3.5A1.5 1.5 0 0 0 2 4.5v8A1.5 1.5 0 0 0 3.5 14h8a1.5 1.5 0 0 0 1.5-1.5V10M9.5 2H14v4.5M14 2 7.5 8.5" stroke-linecap="round" stroke-linejoin="round"/></svg>
        <span class="txt-largo">Abrir en indeev-code</span>
        <span class="txt-corto">App</span>
      </button>
      <button type="button" class="btn btn-icon" id="btn-tema" aria-label="Cambiar tema claro u oscuro" title="Alternar modo claro / oscuro">
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45"><circle cx="8" cy="8" r="3.2"/><path d="M8 1.6v1.6M8 12.8v1.6M1.6 8h1.6M12.8 8h1.6M3.5 3.5l1.1 1.1M11.4 11.4l1.1 1.1M3.5 12.5l1.1-1.1M11.4 4.6l1.1-1.1" stroke-linecap="round"/></svg>
      </button>
    </div>
  </div>
</header>
<main id="main-scroll">
  <div class="lane">
    <div id="err-box" class="err-banner oculto"></div>
    <section id="rules-card" class="rules-card oculto">
      <div class="rules-head">
        <div class="rules-tit-wrap">
          <h1 id="r-titulo">Sala compartida</h1>
          <span id="r-proy" class="rules-proy"></span>
        </div>
        <div class="rules-head-der">
          <button type="button" class="pill interactivo" id="r-sas" title="Haz clic para copiar el código de verificación SAS"></button>
          <button type="button" class="btn" id="btn-toggle-rules" title="Mostrar u ocultar misión y reglas">
            <span id="txt-toggle-rules">Ocultar</span>
          </button>
        </div>
      </div>
      <div class="rules-body" id="rules-body">
        <div class="rules-grid">
          <div class="rule-box"><b>Objetivo</b><p id="r-mision"></p></div>
          <div class="rule-box"><b>Instrucciones</b><p id="r-reglas"></p></div>
          <div class="rule-box"><b>Sandbox aislado</b><p id="r-lim"></p></div>
        </div>
        <span class="rules-foot">Cifrado post-cuántico activo. Verifica el código SAS con el Host o pulsa «Abrir en indeev-code» para vinculación nativa.</span>
      </div>
    </section>
    <section class="msgs" id="msgs" aria-live="polite"></section>
  </div>
</main>
<footer class="composer">
  <div class="composer-inner">
    <div class="composer-dock">
      <div id="pending-box" class="pending-file oculto">
        <div class="pending-file-info">
          <img id="pending-thumb" class="pending-thumb oculto" alt="">
          <span id="pending-name"></span>
        </div>
        <button type="button" class="btn" id="btn-clear-pending">Quitar</button>
      </div>
      <div class="composer-row">
        <input type="file" id="inp-file" class="oculto">
        <button type="button" class="dock-btn" id="btn-file" disabled aria-label="Adjuntar archivo o imagen" title="Adjuntar archivo, foto o pegar con Cmd+V (máx. 5 MB)">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M8 3.2v9.6M3.2 8h9.6" stroke-linecap="round"/></svg>
        </button>
        <textarea id="txt" rows="1" placeholder="Escribe un mensaje o adjunta un archivo…" disabled></textarea>
        <button type="button" class="dock-btn send" id="btn-send" disabled aria-label="Enviar mensaje" title="Enviar (Enter)">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 12.8V3.5M4.2 7.2 8 3.4l3.8 3.8"/></svg>
        </button>
      </div>
    </div>
    <div class="status-line">
      <span class="status-izq" id="st-txt">Iniciando handshake híbrido post-cuántico…</span>
      <span class="status-der">Llave #k= local · Enter envía</span>
    </div>
  </div>
</footer>
<script src="/s/{sala_id}/app.js" integrity="{sri_app}"></script>
</body>
</html>"####
    )
}

fn construir_js_web_sala(sala_id: &str) -> String {
    let sri_wasm = SRI_WASM_SALA_PQ.trim();
    format!(
        r####"{CARGADOR_WASM_SALA_PQ}
{JS_CLIENTE_CRIPTO_PQ}
(() => {{
  const SALA_ID = {sala_id:?};
  const BASE = `/s/${{SALA_ID}}`;
  const $ = (s) => document.querySelector(s);
  const SVG_MINI_MARCA = `<svg viewBox="0 0 48 48" aria-hidden="true"><rect x="14" y="5" width="31" height="26" rx="5.5" fill="#5a7094" stroke="#142239" stroke-width="1.8"/><rect x="9.5" y="10" width="31" height="26" rx="5.5" fill="#7f95b8" stroke="#142239" stroke-width="1.8"/><rect x="5" y="15" width="31" height="26" rx="5.5" fill="#dfe7f3" stroke="#142239" stroke-width="1.8"/><path d="M11 23L16.2 28L11 33" fill="none" stroke="#047857" stroke-width="3.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M20.5 33H29" fill="none" stroke="#0a8aa3" stroke-width="3.6" stroke-linecap="round"/></svg>`;
  let ses = null;
  let ultimoSeq = 0;
  let ocupado = false;
  let ocupadoDesdeMs = 0;
  let ultimoUsados = 0;
  let ultimoMaxT = 30;
  let deepLinkLauncher = null;
  let pollTimer = 0;
  let fallosRedConsecutivos = 0;
  let reglasPlegadasManual = null;
  let archivoPendiente = null;

  try {{
    const tGuardado = localStorage.getItem('indeev_sala_tema');
    if (tGuardado === 'claro' || tGuardado === 'oscuro') {{
      document.documentElement.dataset.tema = tGuardado;
    }}
  }} catch (_) {{}}

  function esc(s) {{
    return String(s || '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
  }}

  function renderInlineSeguro(lineaEscapada) {{
    return lineaEscapada
      .replace(/`([^`\n]+)`/g, '<code>$1</code>')
      .replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
      .replace(/(^|[\s(])\*([^*\n]+)\*(?=[\s).,;:!?]|$)/g, '$1<em>$2</em>');
  }}

  function renderBloqueTexto(txt) {{
    const lineas = String(txt || '').split('\n');
    const html = [];
    let enLista = false;
    let parrafo = [];
    const cerrarParrafo = () => {{
      if (parrafo.length) {{
        html.push(`<p>${{parrafo.join('<br>')}}</p>`);
        parrafo = [];
      }}
    }};
    const cerrarLista = () => {{
      if (enLista) {{ html.push('</ul>'); enLista = false; }}
    }};
    for (const ln of lineas) {{
      const trim = ln.trim();
      if (!trim) {{
        cerrarParrafo();
        cerrarLista();
        continue;
      }}
      const mLi = trim.match(/^(?:[-*]|\d+\.)\s+(.+)$/);
      if (mLi) {{
        cerrarParrafo();
        if (!enLista) {{ html.push('<ul>'); enLista = true; }}
        html.push(`<li>${{renderInlineSeguro(esc(mLi[1]))}}</li>`);
      }} else {{
        cerrarLista();
        parrafo.push(renderInlineSeguro(esc(ln)));
      }}
    }}
    cerrarParrafo();
    cerrarLista();
    return html.join('');
  }}

  function renderTextoSeguro(raw) {{
    const partes = String(raw || '').split(/(```[\s\S]*?```)/g);
    return partes.map((p) => {{
      if (p.startsWith('```') && p.endsWith('```')) {{
        const sinCerca = p.slice(3, -3);
        const salto = sinCerca.indexOf('\n');
        const lang = salto >= 0 ? sinCerca.slice(0, salto).trim().slice(0, 24) : '';
        const inner = salto >= 0 ? sinCerca.slice(salto + 1) : sinCerca;
        return `<div class="code-card"><div class="code-head"><span>${{esc(lang || 'código')}}</span><button type="button" class="btn-copy-code" data-copy-code="1">Copiar</button></div><pre><code>${{esc(inner)}}</code></pre></div>`;
      }}
      return renderBloqueTexto(p);
    }}).join('');
  }}

  function ajustarAlturaInput() {{
    const t = $('#txt');
    if (!t) return;
    t.style.height = 'auto';
    const sh = t.scrollHeight;
    t.style.height = `${{Math.min(156, Math.max(34, sh))}}px`;
    t.style.overflowY = sh > 156 ? 'auto' : 'hidden';
  }}

  function actualizarPlegadoReglas() {{
    const card = $('#rules-card');
    if (!card || card.classList.contains('oculto')) return;
    const hayMensajes = $('#msgs')?.children.length > 0;
    const plegar = reglasPlegadasManual !== null ? reglasPlegadasManual : hayMensajes;
    card.classList.toggle('plegada', plegar);
    const lbl = $('#txt-toggle-rules');
    if (lbl) lbl.textContent = plegar ? 'Misión' : 'Ocultar';
  }}

  function fijarArchivoPendiente(file) {{
    if (!file) {{
      archivoPendiente = null;
      $('#pending-box').classList.add('oculto');
      const th = $('#pending-thumb');
      if (th.dataset.objUrl) {{ URL.revokeObjectURL(th.dataset.objUrl); delete th.dataset.objUrl; }}
      th.classList.add('oculto');
      th.removeAttribute('src');
      return;
    }}
    const esImg = file.type && /^image\/(jpeg|jpg|png|webp|gif)$/i.test(file.type);
    if (file.size > (esImg ? 18 : 5) * 1024 * 1024) {{
      return mostrarError('El archivo supera el límite máximo de 5 MB.');
    }}
    archivoPendiente = file;
    const kb = file.size >= 1024 * 1024
      ? `${{(file.size / (1024 * 1024)).toFixed(1)}} MB`
      : `${{Math.max(1, Math.round(file.size / 1024))}} KB`;
    $('#pending-name').textContent = `${{file.name || 'captura.png'}} (${{kb}})`;
    const th = $('#pending-thumb');
    if (th.dataset.objUrl) URL.revokeObjectURL(th.dataset.objUrl);
    if (esImg) {{
      const u = URL.createObjectURL(file);
      th.dataset.objUrl = u;
      th.src = u;
      th.classList.remove('oculto');
    }} else {{
      th.classList.add('oculto');
    }}
    $('#pending-box').classList.remove('oculto');
  }}

  function pasarAOfflineWeb(msg) {{
    ses = null;
    ocupado = false;
    clearTimeout(pollTimer);
    pintarParcialVivo(null);
    fijarArchivoPendiente(null);
    $('#txt').disabled = true;
    $('#btn-send').disabled = true;
    $('#btn-file').disabled = true;
    mostrarError(msg || 'El host apagó el acceso público de esta sala o se cerró la sesión.');
  }}

  function mostrarError(msg) {{
    const box = $('#err-box');
    box.textContent = msg;
    box.classList.remove('oculto');
    $('#st-txt').textContent = msg;
  }}

  function textoEstadoOcupado() {{
    if (!ocupado) return 'Canal cifrado activo · ML-KEM-768 + X25519 + AES-256-GCM';
    const segs = ocupadoDesdeMs ? Math.floor((Date.now() - ocupadoDesdeMs) / 1000) : 0;
    return segs >= 8
      ? `Procesando en el sandbox aislado (${{segs}}s)…`
      : 'Procesando en el sandbox aislado…';
  }}

  function actualizarContadores(usados, maxT, estOcupado) {{
    const eraOcupado = ocupado;
    ocupado = !!estOcupado;
    if (ocupado && !eraOcupado) ocupadoDesdeMs = Date.now();
    else if (!ocupado) ocupadoDesdeMs = 0;
    ultimoUsados = usados ?? ultimoUsados;
    ultimoMaxT = maxT || ultimoMaxT || 30;
    const rest = Math.max(0, ultimoMaxT - (ultimoUsados || 0));
    const elTurnos = $('#b-turnos');
    elTurnos.innerHTML = `<span class="txt-largo">${{rest}}/${{ultimoMaxT}} turnos</span><span class="txt-corto">${{rest}}/${{ultimoMaxT}}</span>`;
    const bloqueado = !ses || ocupado || rest <= 0;
    $('#txt').disabled = !ses || rest <= 0;
    $('#btn-send').disabled = bloqueado;
    $('#btn-file').disabled = bloqueado;
    $('#st-txt').textContent = rest <= 0
      ? 'Presupuesto de turnos completado para este enlace.'
      : textoEstadoOcupado();
  }}

  setInterval(() => {{
    if (ses && ocupado && ocupadoDesdeMs) {{
      const segs = Math.floor((Date.now() - ocupadoDesdeMs) / 1000);
      if (segs >= 6) {{
        $('#st-txt').textContent = textoEstadoOcupado();
        const tEl = $('#live-elapsed');
        if (tEl) tEl.textContent = `${{segs}}s`;
      }}
    }}
  }}, 1000);

  function agregarEventoDom(ev) {{
    if (ev.seq <= ultimoSeq) return;
    ultimoSeq = ev.seq;
    const d = document.createElement('article');
    const tipo = ev.tipo || 'asistente';
    d.className = `msg ${{tipo}}`;
    d.dataset.seq = String(ev.seq);
    const hora = ev.ts_ms ? new Date(ev.ts_ms).toLocaleTimeString([], {{ hour: '2-digit', minute: '2-digit' }}) : '';
    const esSubagente = tipo === 'asistente';
    const iconoAutor = esSubagente ? SVG_MINI_MARCA : '';
    const autorTxt = esc(ev.autor || (esSubagente ? 'Subagente' : 'Invitado'));
    d.innerHTML = `<div class="msg-meta"><span class="msg-autor">${{iconoAutor}}<span>${{autorTxt}}</span></span><span>${{esc(hora)}}</span></div><div class="msg-body">${{renderTextoSeguro(ev.texto)}}</div>`;
    const parcialEl = $('#msg-parcial-vivo');
    if (parcialEl) $('#msgs').insertBefore(d, parcialEl);
    else $('#msgs').appendChild(d);
    actualizarPlegadoReglas();
    const ms = $('#main-scroll');
    ms.scrollTop = ms.scrollHeight;
  }}

  function pintarParcialVivo(parcial) {{
    let el = $('#msg-parcial-vivo');
    const est = String(parcial?.estado || '');
    if (!parcial || (!parcial.texto && !est.startsWith('pensando'))) {{
      if (el) el.remove();
      return;
    }}
    if (!el) {{
      el = document.createElement('article');
      el.id = 'msg-parcial-vivo';
      el.className = 'msg asistente';
      $('#msgs').appendChild(el);
    }}
    const segs = ocupadoDesdeMs ? Math.floor((Date.now() - ocupadoDesdeMs) / 1000) : 0;
    const segsTxt = segs >= 6 ? `${{segs}}s` : '';
    const etapaTxt = est.startsWith('pensando:') && est.length > 9
      ? est.slice(9)
      : 'Razonando respuesta…';
    const cuerpo = parcial.texto
      ? `<div class="stream-cursor">${{renderTextoSeguro(parcial.texto)}}</div>`
      : `<div class="live-stage"><i class="live-pulse"></i><span>${{esc(etapaTxt)}}</span></div>`;
    el.innerHTML = `<div class="msg-meta"><span class="msg-autor">${{SVG_MINI_MARCA}}<span>Subagente</span></span><span id="live-elapsed">${{esc(segsTxt)}}</span></div><div class="msg-body">${{cuerpo}}</div>`;
    const ms = $('#main-scroll');
    ms.scrollTop = ms.scrollHeight;
  }}

  async function iniciar() {{
    const hash = window.location.hash.replace(/^#/, '');
    const params = new URLSearchParams(hash);
    let pskEfimera = (params.get('k') || '').trim();
    const epochParam = (params.get('e') || '').trim();
    const epochEsperado = epochParam ? Number(epochParam) : null;
    if (!pskEfimera) {{
      return mostrarError('Enlace incompleto: falta el fragmento criptográfico (#k=...). Solicita al host copiar el enlace completo.');
    }}
    try {{ history.replaceState(null, '', window.location.pathname + window.location.search); }} catch (_) {{}}

    const intercambioPq = await cargarMotorPqWasm(`${{BASE}}/sala-pq.wasm`, {sri_wasm:?});
    const reqHello = await IndeevPQ.crearSolicitudHello(SALA_ID, pskEfimera);
    const rHello = await fetch(`${{BASE}}/hello`, {{
      method: 'POST',
      cache: 'no-store',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify(reqHello),
    }});
    if (rHello.status === 403) {{ pskEfimera = ''; throw new Error('Autenticación rechazada: el host rotó el enlace o la llave #k= es inválida.'); }}
    if (!rHello.ok) {{ pskEfimera = ''; throw new Error(mensajeSalaApagada(rHello.status)); }}
    const hello = await rHello.json();

    const baseAbs = `${{window.location.origin}}${{BASE}}`;
    let deepUrl = `indeev://sala?u=${{encodeURIComponent(baseAbs)}}#k=${{pskEfimera}}&e=${{hello.epoch}}`;
    deepLinkLauncher = () => {{ if (deepUrl) window.location.href = deepUrl; }};
    window.addEventListener('pagehide', () => {{ deepUrl = ''; deepLinkLauncher = null; }}, {{ once: true }});

    let hs;
    try {{
      hs = await IndeevPQ.conectarHandshake(intercambioPq, hello, pskEfimera, epochEsperado, 'Invitado Web', 'web');
    }} finally {{
      pskEfimera = '';
    }}

    const rHs = await fetch(`${{BASE}}/handshake`, {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify(hs.solicitud),
    }});
    if (rHs.status === 403) throw new Error('Autenticación rechazada: el host rotó el enlace o revocó el acceso.');
    if (!rHs.ok) throw new Error(`Fallo en handshake PQ (HTTP ${{rHs.status}}).`);
    const respHs = await rHs.json();
    ses = await hs.abrirBienvenida(respHs);

    const bv = ses.bienvenida || {{}};
    $('#b-pq-largo').textContent = 'PQ PFS · ML-KEM-768';
    $('#b-pq-corto').textContent = 'PQ PFS';
    const sasEl = $('#r-sas');
    sasEl.textContent = `SAS ${{ses.sas}}`;
    sasEl.onclick = async () => {{
      try {{
        await navigator.clipboard.writeText(ses.sas);
        sasEl.textContent = `SAS ${{ses.sas}} · Copiado`;
        setTimeout(() => {{ if (ses) sasEl.textContent = `SAS ${{ses.sas}}`; }}, 1600);
      }} catch (_) {{}}
    }};
    $('#r-titulo').textContent = bv.titulo || 'Sala compartida';
    $('#r-proy').textContent = bv.proyecto ? `Proyecto: ${{bv.proyecto}} · Sandbox aislado` : 'Sandbox aislado';
    $('#r-mision').textContent = bv.mision || 'Compartir contexto técnico con el subagente.';
    $('#r-reglas').textContent = bv.reglas || 'Pega fragmentos, esquemas o sube archivos pertinentes.';
    $('#r-lim').textContent = bv.limitaciones || 'Sin acceso a terminal, credenciales ni escritura fuera del sandbox.';
    $('#rules-card').classList.remove('oculto');

    const btnApp = $('#btn-abrir-app');
    btnApp.classList.remove('oculto');
    btnApp.onclick = () => {{ if (deepLinkLauncher) deepLinkLauncher(); }};

    for (const ev of (bv.eventos || [])) agregarEventoDom(ev);
    actualizarPlegadoReglas();
    pintarParcialVivo(bv.parcial_vivo);
    actualizarContadores(bv.turnos_usados, bv.max_turnos, bv.ocupado);
    programarPoll();
  }}

  async function enviarAccionPrincipal() {{
    if (!ses || ocupado) return;
    if (archivoPendiente) {{
      const f = archivoPendiente;
      fijarArchivoPendiente(null);
      return enviarArchivo(f);
    }}
    return enviarTexto();
  }}

  async function enviarTexto() {{
    const t = $('#txt');
    const val = t.value.trim();
    if (!val || !ses || ocupado) return;
    $('#btn-send').disabled = true;
    try {{
      const dec = await ses.enviarSerializado(async () => {{
        const sobre = await ses.sellar({{ texto: val }});
        const r = await fetch(`${{BASE}}/enviar`, {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(sobre),
        }});
        if (!r.ok) throw new Error(`Sala desconectada (HTTP ${{r.status}})`);
        return ses.abrir(await r.json());
      }});
      if (!dec.ok) {{
        actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
        mostrarError(dec.error || 'No se pudo enviar el mensaje');
        return;
      }}
      $('#err-box').classList.add('oculto');
      t.value = '';
      ajustarAlturaInput();
      if (dec.evento) agregarEventoDom(dec.evento);
      actualizarContadores(dec.turnos_usados, dec.max_turnos, true);
      pintarParcialVivo({{ estado: 'pensando:Razonando respuesta…', texto: '' }});
      programarPoll(220);
    }} catch (e) {{
      if (/failed to fetch|networkerror|load failed/i.test(String(e?.message || e))) {{
        return pasarAOfflineWeb('El host apagó el acceso público de esta sala o se perdió la conexión.');
      }}
      actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
      mostrarError(e.message || String(e));
    }}
  }}

  async function optimizarImagenMovil(file) {{
    const esImg = file.type && /^image\/(jpeg|jpg|png|webp)$/i.test(file.type);
    if (!esImg || file.size <= 850 * 1024) {{
      return {{ bytes: new Uint8Array(await file.arrayBuffer()), nombre: file.name || 'imagen.jpg' }};
    }}
    try {{
      const url = URL.createObjectURL(file);
      const img = await new Promise((ok, err) => {{
        const i = new Image();
        i.onload = () => ok(i);
        i.onerror = err;
        i.src = url;
      }});
      URL.revokeObjectURL(url);
      const maxDim = 1600;
      let w = img.naturalWidth || img.width;
      let h = img.naturalHeight || img.height;
      if (!w || !h) throw new Error('dim');
      if (w > maxDim || h > maxDim) {{
        const escFactor = Math.min(maxDim / w, maxDim / h);
        w = Math.max(1, Math.round(w * escFactor));
        h = Math.max(1, Math.round(h * escFactor));
      }}
      const cv = document.createElement('canvas');
      cv.width = w;
      cv.height = h;
      const ctx = cv.getContext('2d');
      ctx.drawImage(img, 0, 0, w, h);
      const blob = await new Promise((ok) => cv.toBlob(ok, 'image/jpeg', 0.86));
      if (!blob || blob.size >= file.size) {{
        return {{ bytes: new Uint8Array(await file.arrayBuffer()), nombre: file.name || 'imagen.jpg' }};
      }}
      const baseNom = String(file.name || 'foto').replace(/\.[a-z0-9]+$/i, '');
      return {{ bytes: new Uint8Array(await blob.arrayBuffer()), nombre: `${{baseNom}}.jpg` }};
    }} catch (_) {{
      return {{ bytes: new Uint8Array(await file.arrayBuffer()), nombre: file.name || 'imagen.jpg' }};
    }}
  }}

  async function enviarArchivo(file) {{
    if (!file || !ses || ocupado) return;
    const esImgCompresible = file.type && /^image\/(jpeg|jpg|png|webp)$/i.test(file.type);
    if (file.size > (esImgCompresible ? 18 : 5) * 1024 * 1024) {{
      return mostrarError('El archivo supera el límite máximo de 5 MB.');
    }}
    const nota = $('#txt').value.trim();
    $('#btn-file').disabled = true;
    $('#btn-send').disabled = true;
    $('#st-txt').textContent = esImgCompresible ? 'Optimizando y cifrando imagen…' : 'Cifrando y enviando archivo…';
    try {{
      const opt = await optimizarImagenMovil(file);
      if (opt.bytes.length > 5 * 1024 * 1024) {{
        actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
        return mostrarError('El archivo supera el límite máximo de 5 MB.');
      }}
      const b64 = IndeevPQ.b64uEnc(opt.bytes);
      const dec = await ses.enviarSerializado(async () => {{
        const sobre = await ses.sellar({{ nombre: opt.nombre, datos_b64: b64, nota }});
        const r = await fetch(`${{BASE}}/aporte`, {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(sobre),
        }});
        if (!r.ok) throw new Error(`Error subiendo archivo (HTTP ${{r.status}})`);
        return ses.abrir(await r.json());
      }});
      if (!dec.ok) {{
        actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
        return mostrarError(dec.error || 'Archivo rechazado');
      }}
      $('#err-box').classList.add('oculto');
      if (nota) {{ $('#txt').value = ''; ajustarAlturaInput(); }}
      if (dec.evento) agregarEventoDom(dec.evento);
      if (dec.dispara_turno !== false) {{
        actualizarContadores(ultimoUsados + 1, ultimoMaxT, true);
        pintarParcialVivo({{ estado: esImgCompresible ? 'pensando:Analizando imagen adjunta…' : 'pensando:Leyendo documento en el sandbox…', texto: '' }});
        programarPoll(220);
      }} else {{
        actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
      }}
    }} catch (e) {{
      if (/failed to fetch|networkerror|load failed/i.test(String(e?.message || e))) {{
        return pasarAOfflineWeb('El host apagó el acceso público de esta sala o se perdió la conexión.');
      }}
      actualizarContadores(ultimoUsados, ultimoMaxT, ocupado);
      mostrarError(e.message || String(e));
    }} finally {{
      $('#inp-file').value = '';
    }}
  }}

  async function pollEventos() {{
    if (!ses) return;
    try {{
      const dec = await ses.enviarSerializado(async () => {{
        if (!ses) return null;
        const sobre = await ses.sellar({{ desde_seq: ultimoSeq }});
        const r = await fetch(`${{BASE}}/eventos`, {{
          method: 'POST',
          headers: {{ 'Content-Type': 'application/json' }},
          body: JSON.stringify(sobre),
        }});
        if (!r.ok) {{
          pasarAOfflineWeb('El host apagó el interruptor público de esta sala (sesión finalizada).');
          return null;
        }}
        return ses.abrir(await r.json());
      }});
      if (!dec) return;
      fallosRedConsecutivos = 0;
      for (const ev of (dec.eventos || [])) agregarEventoDom(ev);
      pintarParcialVivo(dec.parcial_vivo);
      actualizarContadores(dec.turnos_usados, dec.max_turnos, dec.ocupado);
    }} catch (_) {{
      fallosRedConsecutivos++;
      if (fallosRedConsecutivos >= 2) {{
        return pasarAOfflineWeb('El host apagó el acceso público de esta sala o se perdió la conexión.');
      }}
    }}
    programarPoll();
  }}

  function programarPoll(msOverride) {{
    if (!ses) return;
    clearTimeout(pollTimer);
    pollTimer = setTimeout(pollEventos, msOverride || (ocupado ? 320 : 1700));
  }}

  $('#btn-tema').onclick = () => {{
    const actual = document.documentElement.dataset.tema === 'claro' ? 'oscuro' : 'claro';
    document.documentElement.dataset.tema = actual;
    try {{ localStorage.setItem('indeev_sala_tema', actual); }} catch (_) {{}}
  }};
  $('#btn-toggle-rules').onclick = () => {{
    const card = $('#rules-card');
    reglasPlegadasManual = !card.classList.contains('plegada');
    actualizarPlegadoReglas();
  }};
  $('#btn-clear-pending').onclick = () => fijarArchivoPendiente(null);
  $('#btn-send').onclick = enviarAccionPrincipal;
  $('#txt').addEventListener('input', ajustarAlturaInput);
  $('#txt').addEventListener('keydown', (e) => {{
    if (e.key === 'Enter' && !e.shiftKey) {{ e.preventDefault(); enviarAccionPrincipal(); }}
  }});
  $('#txt').addEventListener('paste', (e) => {{
    const items = e.clipboardData?.items || [];
    for (const it of items) {{
      if (it.kind === 'file') {{
        const f = it.getAsFile();
        if (f) {{ e.preventDefault(); fijarArchivoPendiente(f); return; }}
      }}
    }}
  }});
  $('#btn-file').onclick = () => $('#inp-file').click();
  $('#inp-file').onchange = (e) => {{
    const f = e.target.files?.[0];
    if (!f) return;
    if ($('#txt').value.trim()) fijarArchivoPendiente(f);
    else enviarArchivo(f);
  }};

  document.addEventListener('click', async (e) => {{
    const btnCopy = e.target.closest('[data-copy-code]');
    if (!btnCopy) return;
    const code = btnCopy.closest('.code-card')?.querySelector('pre code')?.textContent || '';
    try {{
      await navigator.clipboard.writeText(code);
      btnCopy.textContent = 'Copiado';
      setTimeout(() => {{ btnCopy.textContent = 'Copiar'; }}, 1400);
    }} catch (_) {{}}
  }});

  let dragDepth = 0;
  window.addEventListener('dragenter', (e) => {{
    if (!ses || ocupado || !e.dataTransfer?.types?.includes('Files')) return;
    e.preventDefault();
    dragDepth++;
    $('#drop-overlay').classList.remove('oculto');
  }});
  window.addEventListener('dragover', (e) => {{
    if (!ses || ocupado) return;
    e.preventDefault();
  }});
  window.addEventListener('dragleave', () => {{
    dragDepth = Math.max(0, dragDepth - 1);
    if (!dragDepth) $('#drop-overlay').classList.add('oculto');
  }});
  window.addEventListener('drop', (e) => {{
    e.preventDefault();
    dragDepth = 0;
    $('#drop-overlay').classList.add('oculto');
    const f = e.dataTransfer?.files?.[0];
    if (f && ses && !ocupado) {{
      if ($('#txt').value.trim()) fijarArchivoPendiente(f);
      else enviarArchivo(f);
    }}
  }});

  iniciar().catch((e) => mostrarError(e.message || String(e)));
}})();
"####
    )
}
