//! Nodos deterministas, webhooks locales y túnel para flujos.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Semaphore};

use super::emisor::EmisorEventos;
use super::vigencia_publica::Plazo;
use super::daemon::ahora_ms;
use super::{contenido, extras, sistema};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADERS_COUNT: usize = 64;
const MAX_BODY_BYTES: usize = 256 * 1024;
const MAX_CODE_IO_BYTES: usize = 256 * 1024;

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub fn hmac_sha256_bytes(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let mut hk = Sha256::new();
        hk.update(key);
        let digest = hk.finalize();
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    hex::encode(hmac_sha256_bytes(key, msg))
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let ha = std::hint::black_box(hmac_sha256_bytes(b"indeev-ct-eq-v2", a));
    let hb = std::hint::black_box(hmac_sha256_bytes(b"indeev-ct-eq-v2", b));
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(ha[i] ^ hb[i]);
    }
    let len_diff = std::hint::black_box(a.len() ^ b.len());
    std::hint::black_box(diff == 0 && len_diff == 0)
}

fn sanitizar_slug_wh(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('@')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(48)
        .collect()
}

fn escapar_comilla_sh(s: &str) -> String {
    s.replace('\'', "'\\''")
}

fn normalizar_metodo_http(m: Option<&str>) -> String {
    match m.unwrap_or("POST").trim().to_ascii_uppercase().as_str() {
        "GET" => "GET".into(),
        "PUT" => "PUT".into(),
        "PATCH" => "PATCH".into(),
        "DELETE" => "DELETE".into(),
        _ => "POST".into(),
    }
}

fn generar_secreto_webhook() -> String {
    let mut b = [0u8; 24];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    } else {
        let seed = format!("{}-{:?}", std::process::id(), Instant::now());
        return format!("wh_{}", &sha256_hex(seed.as_bytes())[..48]);
    }
    format!("wh_{}", hex::encode(b))
}

fn clave_llavero_wh(flujo_id: &str) -> String {
    let limpio: String = flujo_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    format!("wh:{limpio}")
}

fn pista_secreto(sec: &str) -> String {
    let n = sec.len();
    if n <= 8 {
        "wh_••••••••".into()
    } else {
        format!("wh_••••••••{}", &sec[n - 4..])
    }
}

fn asegurar_secreto_flujo(flujo_id: &str, rotar: bool) -> Result<String, String> {
    let clave = clave_llavero_wh(flujo_id);
    if !rotar {
        if let Some(s) = extras::secreto_leer(&clave).filter(|s| s.len() >= 16) {
            return Ok(s);
        }
    }
    let nuevo = generar_secreto_webhook();
    extras::secreto_guardar(&clave, &nuevo)?;
    Ok(nuevo)
}

fn copiar_a_pbcopy(texto: &str) -> Result<(), String> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo abrir pbcopy: {e}"))?;
    if let Some(mut sin) = child.stdin.take() {
        sin.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    if st.success() {
        Ok(())
    } else {
        Err("pbcopy falló al copiar al portapapeles".into())
    }
}

fn ip_lan_local() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrigenRed {
    Local,
    Lan,
    Tunel,
}

#[derive(Clone)]
pub struct EndpointFlujo {
    pub vence_ms: Option<u64>,
    pub flujo_id: String,
    pub slug: String,
    pub metodos: Vec<String>,
    pub max_rpm: usize,
    pub max_concurrencia: usize,
    pub timeout_seg: u64,
    pub permitir_lan: bool,
    pub modo_tunel: String,
    pub techo_permiso_http: String,
    pub secreto: String,
    pub semaforo: Arc<Semaphore>,
    pub ventana_rpm: Arc<Mutex<VecDeque<Instant>>>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RespuestaWebhook {
    pub status: u16,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    pub cuerpo: String,
}

#[derive(Serialize, Clone)]
struct EventoWebhookPeticion {
    req_id: u64,
    flujo_id: String,
    slug: String,
    metodo: String,
    ruta: String,
    origen: String,
    auth_modo: String,
    entrada: Value,
}

struct TunelActivo {
    modo: String,
    url_base: String,
    child: Option<tokio::process::Child>,
}

#[derive(Default)]
pub struct MotorFlujosV2 {
    puerto_local: Mutex<u16>,
    puerto_tunel: Mutex<u16>,
    puerto_lan: Mutex<u16>,
    lan_shutdown: Mutex<Option<oneshot::Sender<()>>>,
    endpoints: Mutex<HashMap<String, EndpointFlujo>>,
    por_slug: Mutex<HashMap<String, String>>,
    pendientes: Mutex<HashMap<u64, oneshot::Sender<RespuestaWebhook>>>,
    tunel: Mutex<Option<TunelActivo>>,
    op_lock: tokio::sync::Mutex<()>,
    sig_req: AtomicU64,

    dag: Mutex<Option<Arc<super::dag_tokio::MotorDag>>>,

    auth: Mutex<Option<Arc<super::auth::MotorAuth>>>,

    hay_gui: AtomicBool,
}

#[derive(Deserialize)]
pub struct ConfigPublicarEndpoint {
    #[serde(default)]
    pub plazo: Plazo,
    pub vence_ms: Option<u64>,
    #[serde(default)]
    pub restaurar: bool,
    pub flujo_id: String,
    pub slug: String,
    #[serde(default)]
    pub metodos: Vec<String>,
    pub max_rpm: Option<usize>,
    pub max_concurrencia: Option<usize>,
    pub timeout_seg: Option<u64>,
    pub permitir_lan: Option<bool>,
    pub modo_tunel: Option<String>,
    pub puerto_preferido: Option<u16>,
    #[serde(alias = "techoPermisoHttp")]
    pub techo_permiso_http: Option<String>,
}

pub(crate) fn normalizar_modo_tunel(modo: Option<&str>) -> String {
    match modo {
        Some(explicito @ ("auto" | "cloudflared" | "tailscale" | "local")) => explicito,
        _ => "local",
    }
    .to_owned()
}

pub(crate) fn normalizar_techo_http(techo: Option<&str>) -> String {
    match techo {
        Some("nodo") => "nodo",
        _ => "plan",
    }
    .to_owned()
}

pub(crate) fn opciones_corrida_webhook(
    ep: &EndpointFlujo,
    corrida_id: String,
    origen: String,
    metodo: String,
    sin_ventana: bool,
) -> super::dag_tokio::OpcionesCorrida {
    super::dag_tokio::OpcionesCorrida {
        es_http: true,
        sin_bypass: true,
        forzar_modo_plan: ep.techo_permiso_http != "nodo",
        sin_ventana,
        corrida_id: Some(corrida_id),
        origen: Some(origen),
        metodo: Some(metodo),
        ..Default::default()
    }
}

fn dir_logs_flujos_v2() -> Result<PathBuf, String> {
    let dir = sistema::soporte().join("flujos_v2_logs");
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| format!("No se pudo crear directorio de logs de flujos: {e}"))?;
    }
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    Ok(dir)
}

fn validar_id_flujo_log(flujo_id: &str) -> Result<String, String> {
    let id = flujo_id.trim();
    if id.is_empty()
        || id.len() > 64
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Identificador de flujo inválido".into());
    }
    Ok(id.to_owned())
}

pub const MAX_BYTES_ENTRADA_LOG: usize = 64 * 1024;
const MAX_LOGS_POR_FLUJO: usize = 60;

fn aad_logs(id: &str) -> String {
    format!("flujos_v2_logs:{id}")
}

fn sellar_log(auth: Option<&super::auth::MotorAuth>, aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
    match auth {
        Some(a) => a.cifrar_scratch(aad, plano),
        None => super::auth::cifrar_scratch_si_protegido(aad, plano),
    }
}

fn abrir_log(auth: Option<&super::auth::MotorAuth>, aad: &str, crudo: &[u8]) -> Result<Vec<u8>, String> {
    match auth {
        Some(a) => a.abrir_scratch(aad, crudo),
        None => super::auth::abrir_scratch_si_cifrado(aad, crudo),
    }
}

pub fn guardar_logs_flujo(flujo_id: &str, logs: &[Value]) -> Result<(), String> {
    guardar_logs_flujo_con_auth(flujo_id, logs, None)
}

pub fn guardar_logs_flujo_con_auth(flujo_id: &str, logs: &[Value], auth: Option<&super::auth::MotorAuth>) -> Result<(), String> {
    let id = validar_id_flujo_log(flujo_id)?;
    let dir = dir_logs_flujos_v2()?;
    let ruta = dir.join(format!("{id}.json"));
    let recorte: Vec<Value> = logs
        .iter()
        .take(MAX_LOGS_POR_FLUJO)
        .map(|v| super::dag_tokio::acotar_registro(v, MAX_BYTES_ENTRADA_LOG))
        .collect();
    let texto = serde_json::to_vec(&recorte).map_err(|e| e.to_string())?;
    let bytes = sellar_log(auth, &aad_logs(&id), &texto)?;
    sistema::escribir_privado_0600(&ruta, &bytes)
}

fn leer_logs_archivo(ruta: &Path, id: &str, auth: Option<&super::auth::MotorAuth>) -> Result<Option<Vec<Value>>, String> {
    let crudo = match fs::read(ruta) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Ok(None),
    };
    let plano = match abrir_log(auth, &aad_logs(id), &crudo) {
        Ok(p) => p,
        Err(e) if e.starts_with("AUTH_LOCKED") => return Err(e),
        Err(_) => return Ok(None),
    };
    Ok(serde_json::from_slice::<Vec<Value>>(&plano).ok())
}

pub fn anexar_log_flujo_con_auth(flujo_id: &str, item: &Value, auth: Option<&super::auth::MotorAuth>) -> Result<(), String> {
    let id = validar_id_flujo_log(flujo_id)?;
    let ruta = dir_logs_flujos_v2()?.join(format!("{id}.json"));
    let mut arr = leer_logs_archivo(&ruta, &id, auth)?.unwrap_or_default();
    let rid = item["id"].clone();
    arr.retain(|x| x["id"] != rid);
    arr.insert(0, item.clone());
    guardar_logs_flujo_con_auth(&id, &arr, auth)
}

pub fn limpiar_logs_flujo(flujo_id: &str) -> Result<(), String> {
    let id = validar_id_flujo_log(flujo_id)?;
    let ruta = dir_logs_flujos_v2()?.join(format!("{id}.json"));
    if ruta.exists() {
        let _ = fs::remove_file(&ruta);
    }
    Ok(())
}

pub fn cargar_todos_logs_flujos() -> Result<HashMap<String, Vec<Value>>, String> {
    cargar_todos_logs_flujos_con_auth(None)
}

pub fn cargar_todos_logs_flujos_con_auth(auth: Option<&super::auth::MotorAuth>) -> Result<HashMap<String, Vec<Value>>, String> {
    let dir = dir_logs_flujos_v2()?;
    let mut mapa = HashMap::new();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Ok(mapa);
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(fid) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| validar_id_flujo_log(s).ok())
        else {
            continue;
        };
        let Some(mut arr) = leer_logs_archivo(&path, &fid, auth)? else { continue };
        for it in &mut arr {
            let cid = it["corridaId"].as_str().or_else(|| it["id"].as_str()).unwrap_or("").to_owned();
            if it["enCurso"].as_bool() == Some(true) && !super::dag_tokio::corrida_activa(&cid) {
                it["enCurso"] = json!(false);
                it["ok"] = json!(false);
                if it["error"].is_null() || it["error"].as_str().unwrap_or("").is_empty() {
                    it["error"] = json!("(ejecución interrumpida al reiniciar la aplicación)");
                }
            }
        }
        if arr.len() > MAX_LOGS_POR_FLUJO {
            arr.truncate(MAX_LOGS_POR_FLUJO);
        }
        if !arr.is_empty() {
            mapa.insert(fid, arr);
        }
    }
    Ok(mapa)
}

impl MotorFlujosV2 {
    pub fn fijar_dag(&self, dag: Arc<super::dag_tokio::MotorDag>) {
        *self.dag.lock().unwrap() = Some(dag);
    }

    pub fn dag(&self) -> Option<Arc<super::dag_tokio::MotorDag>> {
        self.dag.lock().unwrap().clone()
    }

    pub fn fijar_auth(&self, auth: Option<Arc<super::auth::MotorAuth>>) {
        *self.auth.lock().unwrap() = auth;
    }

    pub fn fijar_hay_gui(&self, hay: bool) {
        self.hay_gui.store(hay, Ordering::SeqCst);
    }

    pub fn hay_gui(&self) -> bool {
        self.hay_gui.load(Ordering::SeqCst)
    }

    fn boveda_bloqueada(&self) -> bool {
        self.auth.lock().unwrap().clone().or_else(super::auth::global).is_some_and(|a| a.esta_bloqueada())
    }

    pub async fn asegurar_servidor_local(self: &Arc<Self>, app: AppHandle, puerto_preferido: Option<u16>) -> Result<u16, String> {
        self.asegurar_servidor_local_con(EmisorEventos::desde_app(app), puerto_preferido).await
    }

    pub async fn asegurar_servidor_local_con(self: &Arc<Self>, app: EmisorEventos, puerto_preferido: Option<u16>) -> Result<u16, String> {
        {
            let p = *self.puerto_local.lock().unwrap();
            if p > 0 {
                return Ok(p);
            }
        }
        let listener = match puerto_preferido.filter(|&p| p >= 1024) {
            Some(pref) => match TcpListener::bind(("127.0.0.1", pref)).await {
                Ok(l) => l,
                Err(_) => TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| format!("No se pudo abrir puerto local para Webhooks: {e}"))?,
            },
            None => TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("No se pudo abrir puerto local para Webhooks: {e}"))?,
        };
        let puerto = listener.local_addr().map_err(|e| e.to_string())?.port();
        {
            let mut g = self.puerto_local.lock().unwrap();
            if *g > 0 {
                return Ok(*g);
            }
            *g = puerto;
        }
        let yo = self.clone();
        tokio::spawn(async move {
            while let Ok((stream, addr)) = listener.accept().await {
                let yo2 = yo.clone();
                let app2 = app.clone();
                let ip = addr.ip().to_string();
                tokio::spawn(async move {
                    let _ = manejar_conexion_http(yo2, app2, stream, ip, OrigenRed::Local).await;
                });
            }
        });
        Ok(puerto)
    }

    async fn asegurar_servidor_tunel(self: &Arc<Self>, app: EmisorEventos) -> Result<u16, String> {
        {
            let p = *self.puerto_tunel.lock().unwrap();
            if p > 0 {
                return Ok(p);
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("No se pudo abrir puerto dedicado para túnel SSL: {e}"))?;
        let puerto = listener.local_addr().map_err(|e| e.to_string())?.port();
        {
            let mut g = self.puerto_tunel.lock().unwrap();
            if *g > 0 {
                return Ok(*g);
            }
            *g = puerto;
        }
        let yo = self.clone();
        tokio::spawn(async move {
            while let Ok((stream, addr)) = listener.accept().await {
                let yo2 = yo.clone();
                let app2 = app.clone();
                let ip = addr.ip().to_string();
                tokio::spawn(async move {
                    let _ = manejar_conexion_http(yo2, app2, stream, ip, OrigenRed::Tunel).await;
                });
            }
        });
        Ok(puerto)
    }

    async fn sincronizar_listener_lan(self: &Arc<Self>, app: EmisorEventos) {
        let requiere_lan = self.endpoints.lock().unwrap().values().any(|e| e.permitir_lan);
        if !requiere_lan {
            let tx = self.lan_shutdown.lock().unwrap().take();
            if let Some(t) = tx {
                let _ = t.send(());
            }
            *self.puerto_lan.lock().unwrap() = 0;
            return;
        }
        if *self.puerto_lan.lock().unwrap() > 0 {
            return;
        }
        let Ok(listener) = TcpListener::bind("0.0.0.0:0").await else {
            return;
        };
        let puerto = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        if puerto == 0 {
            return;
        }
        let (tx, mut rx) = oneshot::channel::<()>();
        *self.puerto_lan.lock().unwrap() = puerto;
        *self.lan_shutdown.lock().unwrap() = Some(tx);
        let yo = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    acc = listener.accept() => {
                        let Ok((stream, addr)) = acc else { break };
                        let yo2 = yo.clone();
                        let app2 = app.clone();
                        let ip = addr.ip().to_string();
                        tokio::spawn(async move {
                            let _ = manejar_conexion_http(yo2, app2, stream, ip, OrigenRed::Lan).await;
                        });
                    }
                }
            }
        });
    }

    async fn sincronizar_tunel(self: &Arc<Self>, app: EmisorEventos) {
        let modos_pedidos: Vec<String> = self
            .endpoints
            .lock()
            .unwrap()
            .values()
            .map(|e| e.modo_tunel.clone())
            .filter(|m| m != "local")
            .collect();

        if modos_pedidos.is_empty() {
            self.detener_tunel();
            return;
        }

        let quiere_cf = modos_pedidos.iter().any(|m| m == "auto" || m == "cloudflared");
        let quiere_ts = modos_pedidos.iter().any(|m| m == "auto" || m == "tailscale");

        let Ok(puerto_tunel) = self.asegurar_servidor_tunel(app).await else {
            return;
        };

        {
            let mut g = self.tunel.lock().unwrap();
            if let Some(t) = g.as_mut() {
                let sigue_vivo = match t.child.as_mut() {
                    Some(ch) => ch.try_wait().ok().flatten().is_none(),
                    None => true,
                };
                let compatible = (t.modo == "cloudflared" && quiere_cf) || (t.modo == "tailscale" && quiere_ts && !modos_pedidos.iter().any(|m| m == "cloudflared"));
                if sigue_vivo && compatible {
                    return;
                }
            }
        }
        self.detener_tunel();

        if quiere_cf {
            if let Some(bin) = super::salas::buscar_cloudflared() {
                if let Ok((url, child)) = iniciar_cloudflared(&bin, puerto_tunel).await {
                    *self.tunel.lock().unwrap() = Some(TunelActivo {
                        modo: "cloudflared".into(),
                        url_base: url,
                        child: Some(child),
                    });
                    return;
                }
            }
        }

        if quiere_ts {
            if let Some(bin) = sistema::ruta_bin("tailscale") {
                if let Some(url) = detectar_tailscale_url(&bin, puerto_tunel).await {
                    *self.tunel.lock().unwrap() = Some(TunelActivo {
                        modo: "tailscale".into(),
                        url_base: url,
                        child: None,
                    });
                }
            }
        }
    }

    pub fn detener_tunel(&self) {
        if let Some(mut t) = self.tunel.lock().unwrap().take() {
            if let Some(mut ch) = t.child.take() {
                let _ = ch.start_kill();
            }
        }
    }

    pub async fn publicar(self: &Arc<Self>, app: AppHandle, cfg: ConfigPublicarEndpoint) -> Result<Value, String> {
        self.publicar_con(EmisorEventos::desde_app(app), cfg).await
    }

    pub async fn publicar_con(self: &Arc<Self>, app: EmisorEventos, cfg: ConfigPublicarEndpoint) -> Result<Value, String> {
        let _op = self.op_lock.lock().await;
        let flujo_id = cfg.flujo_id.trim().to_owned();
        if flujo_id.is_empty() {
            return Err("Falta flujo_id para publicar el endpoint".into());
        }
        let permitir_lan = cfg.permitir_lan.unwrap_or(false);
        let modo_tunel = normalizar_modo_tunel(cfg.modo_tunel.as_deref());

        let vence_ms = (permitir_lan || modo_tunel != "local")
            .then(|| cfg.plazo.hasta(ahora_ms(), cfg.vence_ms, cfg.restaurar))
            .transpose()?;
        let slug_limpio = sanitizar_slug_wh(&cfg.slug);
        let slug_id = sanitizar_slug_wh(&flujo_id);
        let slug = if !slug_limpio.is_empty() {
            slug_limpio
        } else if !slug_id.is_empty() {
            slug_id
        } else {
            "flujo".into()
        };

        let flujo_id_clon = flujo_id.clone();
        let secreto = tokio::task::spawn_blocking(move || asegurar_secreto_flujo(&flujo_id_clon, false))
            .await
            .map_err(|e| e.to_string())??;

        let _puerto_local = self.asegurar_servidor_local_con(app.clone(), cfg.puerto_preferido).await?;

        let metodos: Vec<String> = if cfg.metodos.is_empty() {
            vec!["POST".into()]
        } else {
            cfg.metodos
                .iter()
                .map(|m| m.trim().to_ascii_uppercase())
                .filter(|m| matches!(m.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE"))
                .collect()
        };
        let metodos = if metodos.is_empty() { vec!["POST".into()] } else { metodos };
        let max_rpm = cfg.max_rpm.unwrap_or(30).clamp(1, 600);
        let max_conc = cfg.max_concurrencia.unwrap_or(4).clamp(1, 16);
        let timeout_seg = cfg.timeout_seg.unwrap_or(180).clamp(5, 900);
        if vence_ms.is_some_and(|fin| ahora_ms() >= fin) {
            return Err("La publicación venció antes de abrir el servicio.".into());
        }
        let semaforo = Arc::new(Semaphore::new(max_conc));

        {
            let mut eps = self.endpoints.lock().unwrap();
            let mut slugs = self.por_slug.lock().unwrap();

            if let Some(dueno) = slugs.get(&slug) {
                if dueno != &flujo_id {
                    return Err(format!("El slug «{slug}» ya está publicado por otro flujo activo."));
                }
            }
            if let Some(prev) = eps.get(&flujo_id) {
                if prev.slug != slug {
                    slugs.remove(&prev.slug);
                }
            }
            slugs.insert(slug.clone(), flujo_id.clone());
            eps.insert(
                flujo_id.clone(),
                EndpointFlujo {
                    flujo_id: flujo_id.clone(),
                    slug: slug.clone(),
                    metodos,
                    max_rpm,
                    max_concurrencia: max_conc,
                    timeout_seg,
                    permitir_lan,
                    modo_tunel,
                    techo_permiso_http: normalizar_techo_http(cfg.techo_permiso_http.as_deref()),
                    secreto,
                    vence_ms,
                    semaforo: semaforo.clone(),
                    ventana_rpm: Arc::new(Mutex::new(VecDeque::new())),
                },
            );
        }

        if let Some(fin) = vence_ms {
            self.programar_apagado(app.clone(), flujo_id.clone(), fin, &semaforo);
        }
        self.sincronizar_listener_lan(app.clone()).await;
        self.sincronizar_tunel(app).await;

        Ok(self.estado_flujo(&flujo_id))
    }

    fn programar_apagado(self: &Arc<Self>, app: EmisorEventos, id: String, fin: u64, instancia: &Arc<Semaphore>) {
        let motor = Arc::downgrade(self);
        let instancia = Arc::downgrade(instancia);
        tokio::spawn(async move {
            while instancia.strong_count() != 0 {
                let espera = fin.saturating_sub(ahora_ms());
                if espera > 0 {
                    tokio::time::sleep(Duration::from_millis(espera.min(30_000))).await;
                    continue;
                }
                let Some(motor) = motor.upgrade() else { return };
                let _op = motor.op_lock.lock().await;
                let misma = motor.endpoints.lock().unwrap().get(&id)
                    .is_some_and(|ep| instancia.ptr_eq(&Arc::downgrade(&ep.semaforo)));
                if misma {
                    motor.retirar_endpoint(&id);
                    let _ = app.emit("flujo_v2_vencido", json!({"flujo_id":id,"vence_ms":fin}));
                    motor.sincronizar_listener_lan(app.clone()).await;
                    motor.sincronizar_tunel(app).await;
                }
                break;
            }
        });
    }

    fn retirar_endpoint(&self, flujo_id: &str) {
        let mut eps = self.endpoints.lock().unwrap();
        let mut slugs = self.por_slug.lock().unwrap();
        if let Some(rem) = eps.remove(flujo_id) {
            slugs.remove(&rem.slug);
        }
    }

    pub async fn detener(self: &Arc<Self>, app: AppHandle, flujo_id: &str, borrar_secreto: bool) -> Value {
        self.detener_con(EmisorEventos::desde_app(app), flujo_id, borrar_secreto).await
    }

    pub async fn detener_con(self: &Arc<Self>, app: EmisorEventos, flujo_id: &str, borrar_secreto: bool) -> Value {
        let _op = self.op_lock.lock().await;
        self.retirar_endpoint(flujo_id);
        if borrar_secreto {
            let clave = clave_llavero_wh(flujo_id);
            let _ = tokio::task::spawn_blocking(move || extras::secreto_borrar(&clave)).await;
        }
        self.sincronizar_listener_lan(app.clone()).await;
        self.sincronizar_tunel(app).await;
        self.estado_general()
    }

    pub async fn rotar_secreto(&self, flujo_id: &str) -> Result<Value, String> {
        let fid = flujo_id.trim().to_owned();
        let fid_clon = fid.clone();
        let nuevo = tokio::task::spawn_blocking(move || asegurar_secreto_flujo(&fid_clon, true))
            .await
            .map_err(|e| e.to_string())??;
        let pista = pista_secreto(&nuevo);
        if let Some(ep) = self.endpoints.lock().unwrap().get_mut(&fid) {
            ep.secreto = nuevo;
        }
        Ok(json!({ "flujo_id": fid, "pista_secreto": pista }))
    }

    pub fn responder_http(&self, req_id: u64, resp: RespuestaWebhook) {
        if let Some(tx) = self.pendientes.lock().unwrap().remove(&req_id) {
            let _ = tx.send(resp);
        }
    }

    pub fn estado_flujo(&self, flujo_id: &str) -> Value {
        let p_local = *self.puerto_local.lock().unwrap();
        let p_lan = *self.puerto_lan.lock().unwrap();
        let ip_lan = ip_lan_local();
        let tunel_info = self
            .tunel
            .lock()
            .unwrap()
            .as_ref()
            .map(|t| (t.modo.clone(), t.url_base.clone()));

        let ep = self.endpoints.lock().unwrap().get(flujo_id).cloned();
        let herramientas = herramientas_disponibles();

        let Some(ep) = ep.filter(|ep| ep.vence_ms.is_none_or(|fin| ahora_ms() < fin)) else {
            let tiene_llave = extras::secreto_hay(&clave_llavero_wh(flujo_id));
            return json!({
                "activo": false,
                "flujo_id": flujo_id,
                "tiene_secreto": tiene_llave,
                "herramientas": herramientas,
            });
        };

        let ruta = format!("/wh/{}", ep.slug);
        let url_local = format!("http://127.0.0.1:{p_local}{ruta}");
        let url_lan = if ep.permitir_lan && p_lan > 0 {
            ip_lan.as_ref().map(|ip| format!("http://{ip}:{p_lan}{ruta}"))
        } else {
            None
        };
        let (nivel_ssl, url_publica) = match tunel_info {
            Some((modo, base)) if ep.modo_tunel != "local" && (ep.modo_tunel == "auto" || ep.modo_tunel == modo) => {
                (modo, Some(format!("{}{}", base.trim_end_matches('/'), ruta)))
            }
            _ => (
                if url_lan.is_some() { "lan".into() } else { "local".into() },
                None,
            ),
        };
        let url_principal = url_publica
            .clone()
            .or_else(|| url_lan.clone())
            .unwrap_or_else(|| url_local.clone());

        json!({
            "activo": true,
            "flujo_id": ep.flujo_id,
            "slug": ep.slug,
            "metodos": ep.metodos,
            "max_rpm": ep.max_rpm,
            "max_concurrencia": ep.max_concurrencia,
            "timeout_seg": ep.timeout_seg,
            "permitir_lan": ep.permitir_lan,
            "modo_tunel": ep.modo_tunel,
            "vence_ms": ep.vence_ms,
            "techo_permiso_http": ep.techo_permiso_http,
            "nivel_ssl": nivel_ssl,
            "url_principal": url_principal,
            "url_publica": url_publica,
            "url_lan": url_lan,
            "url_local": url_local,
            "pista_secreto": pista_secreto(&ep.secreto),
            "herramientas": herramientas,
        })
    }

    pub fn estado_general(&self) -> Value {
        let ids: Vec<String> = self.endpoints.lock().unwrap().keys().cloned().collect();
        let lista: Vec<Value> = ids.iter().map(|id| self.estado_flujo(id)).collect();
        json!({
            "puerto_local": *self.puerto_local.lock().unwrap(),
            "puerto_lan": *self.puerto_lan.lock().unwrap(),
            "endpoints": lista,
            "herramientas": herramientas_disponibles(),
        })
    }

    pub fn copiar_secreto(&self, flujo_id: &str) -> Result<Value, String> {
        let sec = self
            .endpoints
            .lock()
            .unwrap()
            .get(flujo_id)
            .map(|e| e.secreto.clone())
            .or_else(|| extras::secreto_leer(&clave_llavero_wh(flujo_id)))
            .unwrap_or_else(|| asegurar_secreto_flujo(flujo_id, false).unwrap_or_default());
        if sec.is_empty() {
            return Err("No se pudo obtener el secreto del Llavero".into());
        }
        copiar_a_pbcopy(&sec)?;
        Ok(json!({ "copiado": true, "pista_secreto": pista_secreto(&sec) }))
    }

    pub fn copiar_texto(&self, texto: &str) -> Result<Value, String> {
        copiar_a_pbcopy(texto)?;
        Ok(json!({ "copiado": true }))
    }

    pub fn copiar_curl(
        &self,
        flujo_id: &str,
        url: Option<&str>,
        metodo: Option<&str>,
        ejemplo_json: Option<&str>,
        usar_hmac: bool,
    ) -> Result<Value, String> {
        let sec = self
            .endpoints
            .lock()
            .unwrap()
            .get(flujo_id)
            .map(|e| e.secreto.clone())
            .or_else(|| extras::secreto_leer(&clave_llavero_wh(flujo_id)))
            .unwrap_or_else(|| asegurar_secreto_flujo(flujo_id, false).unwrap_or_default());
        if sec.is_empty() {
            return Err("No se pudo obtener el secreto del Llavero".into());
        }
        let est = self.estado_flujo(flujo_id);
        let slug_fb = sanitizar_slug_wh(flujo_id);
        let url_def = format!("http://127.0.0.1:0/wh/{}", if slug_fb.is_empty() { "flujo" } else { &slug_fb });
        let destino_raw = url
            .filter(|u| !u.trim().is_empty())
            .or_else(|| est["url_principal"].as_str())
            .unwrap_or(&url_def);
        let destino = escapar_comilla_sh(destino_raw);
        let sec_sh = escapar_comilla_sh(&sec);
        let met = normalizar_metodo_http(metodo);
        let cuerpo = ejemplo_json.unwrap_or("{\"mensaje\":\"hola\"}");
        let cuerpo_shell = escapar_comilla_sh(cuerpo);

        let cmd = if usar_hmac {
            let sig = hmac_sha256_hex(sec.as_bytes(), cuerpo.as_bytes());
            if met == "GET" {
                format!("curl -sS -X GET '{destino}' \\\n  -H 'X-Hub-Signature-256: sha256={sig}'")
            } else {
                format!(
                    "curl -sS -X {met} '{destino}' \\\n  -H 'Content-Type: application/json' \\\n  -H 'X-Hub-Signature-256: sha256={sig}' \\\n  --data-raw '{cuerpo_shell}'"
                )
            }
        } else if met == "GET" {
            format!("curl -sS -X GET '{destino}' \\\n  -H 'Authorization: Bearer {sec_sh}'")
        } else {
            format!(
                "curl -sS -X {met} '{destino}' \\\n  -H 'Content-Type: application/json' \\\n  -H 'Authorization: Bearer {sec_sh}' \\\n  --data-raw '{cuerpo_shell}'"
            )
        };
        copiar_a_pbcopy(&cmd)?;
        Ok(json!({ "copiado": true, "modo_auth": if usar_hmac { "hmac-sha256" } else { "bearer" } }))
    }

    pub async fn probar_http(
        &self,
        flujo_id: &str,
        metodo: Option<&str>,
        cuerpo: Option<&str>,
        query: Option<&str>,
        usar_hmac: bool,
    ) -> Result<Value, String> {
        let ep = self
            .endpoints
            .lock()
            .unwrap()
            .get(flujo_id)
            .cloned()
            .ok_or("Publica primero el endpoint del flujo antes de enviar una prueba HTTP.")?;
        let puerto = *self.puerto_local.lock().unwrap();
        if puerto == 0 {
            return Err("El servidor local de Webhooks no está activo.".into());
        }
        let met = normalizar_metodo_http(metodo.filter(|m| !m.trim().is_empty()).or_else(|| ep.metodos.first().map(|s| s.as_str())));
        let body_str = if met == "GET" { "" } else { cuerpo.unwrap_or("{}") };
        let q_limpio: String = query
            .unwrap_or("")
            .trim()
            .trim_start_matches('?')
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .collect();
        let ruta = if q_limpio.is_empty() {
            format!("/wh/{}", ep.slug)
        } else {
            format!("/wh/{}?{}", ep.slug, q_limpio)
        };

        let cabecera_auth = if usar_hmac {
            let sig = hmac_sha256_hex(ep.secreto.as_bytes(), body_str.as_bytes());
            format!("X-Hub-Signature-256: sha256={sig}")
        } else {
            format!("Authorization: Bearer {}", ep.secreto)
        };

        let req_raw = format!(
            "{met} {ruta} HTTP/1.1\r\nHost: 127.0.0.1:{puerto}\r\nUser-Agent: indeev-code-tester/2.0\r\nContent-Type: application/json\r\n{cabecera_auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_str}",
            body_str.len()
        );

        let t0 = Instant::now();
        let mut stream = TcpStream::connect(("127.0.0.1", puerto))
            .await
            .map_err(|e| format!("No se pudo conectar al endpoint local: {e}"))?;
        stream.write_all(req_raw.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut resp_bytes = Vec::new();
        tokio::time::timeout(
            Duration::from_secs(ep.timeout_seg + 5),
            stream.take(512 * 1024).read_to_end(&mut resp_bytes),
        )
        .await
        .map_err(|_| "Tiempo de espera agotado al probar el endpoint".to_string())?
        .map_err(|e| e.to_string())?;

        let duracion_ms = t0.elapsed().as_millis() as u64;
        let texto = String::from_utf8_lossy(&resp_bytes);
        let (head, body_out) = texto.split_once("\r\n\r\n").unwrap_or((&texto, ""));
        let mut lineas = head.lines();
        let status_line = lineas.next().unwrap_or("HTTP/1.1 500");
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(500);
        let mut hdrs = serde_json::Map::new();
        for l in lineas {
            if let Some((k, v)) = l.split_once(':') {
                hdrs.insert(k.trim().to_owned(), Value::String(v.trim().to_owned()));
            }
        }
        let body_val = serde_json::from_str::<Value>(body_out).unwrap_or_else(|_| Value::String(body_out.to_owned()));
        Ok(json!({
            "status": status,
            "duracion_ms": duracion_ms,
            "headers": hdrs,
            "body": body_val,
            "body_raw": body_out,
        }))
    }

    pub fn cerrar_todo(&self) {
        self.detener_tunel();
        if let Some(tx) = self.lan_shutdown.lock().unwrap().take() {
            let _ = tx.send(());
        }
        self.endpoints.lock().unwrap().clear();
        self.por_slug.lock().unwrap().clear();
        self.pendientes.lock().unwrap().clear();
    }
}

fn herramientas_disponibles() -> Value {
    json!({
        "cloudflared": sistema::ruta_bin("cloudflared").is_some(),
        "tailscale": sistema::ruta_bin("tailscale").is_some(),
        "python3": sistema::ruta_bin("python3").is_some(),
        "rustc": sistema::ruta_bin("rustc").is_some(),
        "ip_lan": ip_lan_local(),
    })
}

async fn iniciar_cloudflared(bin: &PathBuf, puerto_local: u16) -> Result<(String, tokio::process::Child), String> {
    let bin_v = bin.clone();
    let firma = tokio::task::spawn_blocking(move || super::confinamiento::verificar_firma_cloudflared(&bin_v))
        .await
        .map_err(|e| format!("[FIRMA_CLOUDFLARED_INVALIDA] verificación interrumpida: {e}"))
        .and_then(|r| r);
    if let Err(e) = firma {
        super::bitacora::seguridad(
            "crit",
            "cloudflared",
            "firma_cloudflared_rechazada",
            "flujos_v2",
            "bloqueado",
            json!({ "ruta": bin.to_string_lossy(), "detalle": e }),
        );
        return Err(e);
    }
    let mut child = tokio::process::Command::new(bin)
        .args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{puerto_local}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;

    let stderr = child.stderr.take().ok_or("Sin stderr en cloudflared")?;
    let stdout = child.stdout.take().ok_or("Sin stdout en cloudflared")?;
    let (tx, rx) = oneshot::channel::<String>();
    let tx_arc = Arc::new(Mutex::new(Some(tx)));

    let buscar_url = |linea: &str| -> Option<String> {
        for token in linea.split_whitespace() {
            let t = token.trim_matches(|c: char| c == '"' || c == '\'' || c == '|' || c == ')');
            if t.starts_with("https://") && t.contains(".trycloudflare.com") {
                return Some(t.trim_end_matches('/').to_owned());
            }
        }
        None
    };

    {
        let tx_c = tx_arc.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if let Some(u) = buscar_url(&l) {
                    if let Some(sender) = tx_c.lock().unwrap().take() {
                        let _ = sender.send(u);
                    }
                }
            }
        });
    }
    {
        let tx_c = tx_arc.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if let Some(u) = buscar_url(&l) {
                    if let Some(sender) = tx_c.lock().unwrap().take() {
                        let _ = sender.send(u);
                    }
                }
            }
        });
    }

    match tokio::time::timeout(Duration::from_secs(12), rx).await {
        Ok(Ok(url)) => Ok((url, child)),
        _ => {
            let _ = child.start_kill();
            Err("cloudflared no devolvió URL *.trycloudflare.com a tiempo".into())
        }
    }
}

async fn detectar_tailscale_url(bin: &PathBuf, _puerto_local: u16) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new(bin)
            .args(["status", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    if v["BackendState"].as_str() != Some("Running") {
        return None;
    }
    let dns = v["Self"]["DNSName"].as_str()?.trim_end_matches('.');
    if dns.is_empty() {
        return None;
    }

    let serve_out = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::process::Command::new(bin)
            .args(["serve", "status", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let sv_txt = String::from_utf8_lossy(&serve_out.stdout);
    if sv_txt.contains(&format!(":{_puerto_local}")) {
        Some(format!("https://{dns}"))
    } else {
        None
    }
}

fn decodificar_pct(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&bytes[i + 1..i + 3]), 16) {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parsear_query(q: &str) -> Value {
    let mut map = serde_json::Map::new();
    for par in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = par.split_once('=').unwrap_or((par, ""));
        let kl = decodificar_pct(k);
        if !kl.is_empty() {
            map.insert(kl, Value::String(decodificar_pct(v)));
        }
    }
    Value::Object(map)
}

fn cabecera_es_sensible(k: &str) -> bool {
    matches!(
        k,
        "authorization"
            | "x-webhook-secret"
            | "x-hub-signature-256"
            | "x-hub-signature"
            | "cookie"
            | "set-cookie"
            | "proxy-authorization"
            | "x-api-key"
            | "api-key"
    ) || k.contains("secret")
        || k.contains("token")
        || k.contains("signature")
        || k.contains("cookie")
}

fn sanitizar_linea_cabecera_salida(s: &str) -> String {
    s.chars().filter(|c| *c != '\r' && *c != '\n' && !c.is_control()).take(512).collect()
}

fn razon_http(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        423 => "Locked",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        504 => "Gateway Timeout",
        _ => "Internal Server Error",
    }
}

async fn escribir_respuesta_http(
    stream: &mut TcpStream,
    status: u16,
    headers_extra: &HashMap<String, String>,
    cuerpo: &[u8],
) -> Result<(), std::io::Error> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", razon_http(status));
    let mut tiene_ct = false;
    for (k, v) in headers_extra.iter().take(24) {
        let kl = sanitizar_linea_cabecera_salida(k.trim());
        let low = kl.to_ascii_lowercase();
        if kl.is_empty()
            || kl.contains(':')
            || kl.contains(' ')
            || matches!(low.as_str(), "content-length" | "transfer-encoding" | "connection")
        {
            continue;
        }
        if low == "content-type" {
            tiene_ct = true;
        }
        let vl = sanitizar_linea_cabecera_salida(v.trim());
        head.push_str(&format!("{kl}: {vl}\r\n"));
    }
    if !tiene_ct {
        head.push_str("Content-Type: application/json; charset=utf-8\r\n");
    }
    head.push_str("X-Content-Type-Options: nosniff\r\n");
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", cuerpo.len()));
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(cuerpo).await?;
    stream.flush().await
}

fn autenticar_peticion(secreto: &str, headers: &HashMap<String, String>, body: &[u8]) -> Option<&'static str> {
    if secreto.len() < 12 {
        return None;
    }
    if let Some(auth) = headers.get("authorization") {
        if let Some(tok) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            if ct_eq(tok.trim().as_bytes(), secreto.as_bytes()) {
                return Some("bearer");
            }
        }
    }
    if let Some(xsec) = headers.get("x-webhook-secret") {
        if ct_eq(xsec.trim().as_bytes(), secreto.as_bytes()) {
            return Some("x-webhook-secret");
        }
    }
    if let Some(sig_hdr) = headers.get("x-hub-signature-256") {
        if let Some(hex_recibido) = sig_hdr.trim().strip_prefix("sha256=") {
            let esperado = hmac_sha256_hex(secreto.as_bytes(), body);
            if ct_eq(hex_recibido.to_ascii_lowercase().as_bytes(), esperado.as_bytes()) {
                return Some("hmac-sha256");
            }
        }
    }
    None
}

async fn manejar_conexion_http(
    motor: Arc<MotorFlujosV2>,
    app: EmisorEventos,
    mut stream: TcpStream,
    origen_ip: String,
    origen_red: OrigenRed,
) -> Result<(), String> {
    let vacio = HashMap::new();

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let fin_cabeceras = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("conexión cerrada".to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(pos);
            }
            if buf.len() > MAX_HEADER_BYTES {
                return Err("431".to_string());
            }
        }
    })
    .await
    .map_err(|_| "timeout cabeceras".to_string())?;

    let pos_fin = match fin_cabeceras {
        Ok(p) => p,
        Err(cod) if cod == "431" => {
            let _ = escribir_respuesta_http(&mut stream, 431, &vacio, r#"{"ok":false,"error":"Cabeceras demasiado grandes"}"#.as_bytes()).await;
            return Ok(());
        }
        Err(e) => return Err(e),
    };

    let head_str = String::from_utf8_lossy(&buf[..pos_fin]).into_owned();
    let mut lineas = head_str.split("\r\n");
    let req_line = lineas.next().unwrap_or("");
    let mut partes = req_line.split_whitespace();
    let metodo = partes.next().unwrap_or("").to_ascii_uppercase();
    let target = partes.next().unwrap_or("");

    let mut headers = HashMap::new();
    for (idx, l) in lineas.enumerate() {
        if l.is_empty() {
            continue;
        }
        if idx >= MAX_HEADERS_COUNT {
            let _ = escribir_respuesta_http(&mut stream, 431, &vacio, r#"{"ok":false,"error":"Demasiadas cabeceras"}"#.as_bytes()).await;
            return Ok(());
        }
        let Some((k_raw, v_raw)) = l.split_once(':') else {
            let _ = escribir_respuesta_http(&mut stream, 400, &vacio, r#"{"ok":false,"error":"Cabecera HTTP malformada"}"#.as_bytes()).await;
            return Ok(());
        };
        let kl = k_raw.trim().to_ascii_lowercase();
        let vl = v_raw.trim().to_owned();
        if kl == "transfer-encoding" {
            let _ = escribir_respuesta_http(&mut stream, 501, &vacio, r#"{"ok":false,"error":"Usa Content-Length (Transfer-Encoding no soportado)"}"#.as_bytes()).await;
            return Ok(());
        }
        if matches!(
            kl.as_str(),
            "content-length" | "authorization" | "x-webhook-secret" | "x-hub-signature-256" | "x-hub-signature" | "host"
        ) && headers.contains_key(&kl)
        {
            let _ = escribir_respuesta_http(&mut stream, 400, &vacio, r#"{"ok":false,"error":"Cabecera crítica duplicada en petición HTTP"}"#.as_bytes()).await;
            return Ok(());
        }
        headers.insert(kl, vl);
    }

    let content_len = match headers.get("content-length") {
        None => 0usize,
        Some(v) => {
            if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                let _ = escribir_respuesta_http(&mut stream, 400, &vacio, r#"{"ok":false,"error":"Content-Length inválido"}"#.as_bytes()).await;
                return Ok(());
            }
            match v.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    let _ = escribir_respuesta_http(&mut stream, 400, &vacio, r#"{"ok":false,"error":"Content-Length fuera de rango"}"#.as_bytes()).await;
                    return Ok(());
                }
            }
        }
    };
    if content_len > MAX_BODY_BYTES {
        let _ = escribir_respuesta_http(&mut stream, 413, &vacio, r#"{"ok":false,"error":"Payload excede 256 KB"}"#.as_bytes()).await;
        return Ok(());
    }

    let ya_leidos = &buf[pos_fin + 4..];
    let mut body = Vec::with_capacity(content_len);
    let copiar = ya_leidos.len().min(content_len);
    body.extend_from_slice(&ya_leidos[..copiar]);
    if body.len() < content_len {
        let faltan = content_len - body.len();
        let mut resto = vec![0u8; faltan];
        if tokio::time::timeout(Duration::from_secs(15), stream.read_exact(&mut resto))
            .await
            .is_err()
        {
            let _ = escribir_respuesta_http(&mut stream, 400, &vacio, r#"{"ok":false,"error":"Body incompleto o lento"}"#.as_bytes()).await;
            return Ok(());
        }
        body.extend_from_slice(&resto);
    }

    let (ruta, query_raw) = target.split_once('?').unwrap_or((target, ""));
    if origen_red == OrigenRed::Local && metodo == "GET" && ruta == "/healthz" {
        let _ = escribir_respuesta_http(&mut stream, 200, &vacio, r#"{"ok":true}"#.as_bytes()).await;
        return Ok(());
    }

    let Some(clave_ruta) = ruta.strip_prefix("/wh/").map(|s| s.trim_matches('/')) else {
        let _ = escribir_respuesta_http(&mut stream, 404, &vacio, r#"{"ok":false,"error":"Ruta no encontrada"}"#.as_bytes()).await;
        return Ok(());
    };
    if clave_ruta.is_empty() || clave_ruta.contains('/') {
        let _ = escribir_respuesta_http(&mut stream, 404, &vacio, r#"{"ok":false,"error":"Endpoint inválido"}"#.as_bytes()).await;
        return Ok(());
    }

    let ep = {
        let fid = motor
            .por_slug
            .lock()
            .unwrap()
            .get(&clave_ruta.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| clave_ruta.to_owned());
        motor.endpoints.lock().unwrap().get(&fid).cloned()
    };
    let Some(ep) = ep.filter(|ep| ep.vence_ms.is_none_or(|fin| ahora_ms() < fin)) else {
        let _ = escribir_respuesta_http(&mut stream, 404, &vacio, r#"{"ok":false,"error":"Endpoint no publicado"}"#.as_bytes()).await;
        return Ok(());
    };
    if origen_red == OrigenRed::Lan && !ep.permitir_lan {
        let _ = escribir_respuesta_http(&mut stream, 403, &vacio, r#"{"ok":false,"error":"Acceso LAN deshabilitado para este flujo"}"#.as_bytes()).await;
        return Ok(());
    }
    let es_trafico_proxificado = origen_red == OrigenRed::Tunel
        || headers.keys().any(|k| {
            matches!(
                k.as_str(),
                "cf-connecting-ip" | "cf-ray" | "x-forwarded-for" | "x-forwarded-proto" | "tailscale-user-login"
            )
        });
    if es_trafico_proxificado && ep.modo_tunel == "local" {
        let _ = escribir_respuesta_http(&mut stream, 403, &vacio, r#"{"ok":false,"error":"Este flujo está restringido exclusivamente a tráfico local"}"#.as_bytes()).await;
        return Ok(());
    }
    if origen_red == OrigenRed::Tunel && ep.modo_tunel == "tailscale" {
        let modo_tunel_act = motor.tunel.lock().unwrap().as_ref().map(|t| t.modo.clone()).unwrap_or_default();
        if modo_tunel_act == "cloudflared" {
            let _ = escribir_respuesta_http(&mut stream, 403, &vacio, r#"{"ok":false,"error":"Este flujo no autoriza exposición por túnel público"}"#.as_bytes()).await;
            return Ok(());
        }
    }

    let Some(auth_modo) = autenticar_peticion(&ep.secreto, &headers, &body) else {
        let _ = escribir_respuesta_http(&mut stream, 401, &vacio, r#"{"ok":false,"error":"No autorizado (se requiere Bearer token o X-Hub-Signature-256 válido)"}"#.as_bytes()).await;
        return Ok(());
    };

    if !ep.metodos.iter().any(|m| m == &metodo) {
        let _ = escribir_respuesta_http(&mut stream, 405, &vacio, r#"{"ok":false,"error":"Método HTTP no permitido en este endpoint"}"#.as_bytes()).await;
        return Ok(());
    }

    let excedio_rpm = {
        let mut win = ep.ventana_rpm.lock().unwrap();
        let ahora = Instant::now();
        while win.front().is_some_and(|t| ahora.duration_since(*t) > Duration::from_secs(60)) {
            win.pop_front();
        }
        if win.len() >= ep.max_rpm {
            true
        } else {
            win.push_back(ahora);
            false
        }
    };
    if excedio_rpm {
        let _ = escribir_respuesta_http(&mut stream, 429, &vacio, r#"{"ok":false,"error":"Rate limit excedido para este flujo"}"#.as_bytes()).await;
        return Ok(());
    }

    let Ok(_permiso_conc) = ep.semaforo.clone().try_acquire_owned() else {
        let _ = escribir_respuesta_http(&mut stream, 429, &vacio, r#"{"ok":false,"error":"Máximo de ejecuciones concurrentes alcanzado en este flujo"}"#.as_bytes()).await;
        return Ok(());
    };

    let mut hdrs_seguros = serde_json::Map::new();
    for (k, v) in &headers {
        if cabecera_es_sensible(k) {
            hdrs_seguros.insert(k.clone(), Value::String("[REDACTADO]".into()));
        } else {
            hdrs_seguros.insert(k.clone(), Value::String(v.clone()));
        }
    }
    let body_val = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()))
    };
    let entrada = json!({
        "method": metodo,
        "path": ruta,
        "query": parsear_query(query_raw),
        "headers": hdrs_seguros,
        "body": body_val,
    });

    let def_dag = motor
        .dag()
        .and_then(|d| d.definicion(&ep.flujo_id).filter(super::dag_tokio::es_pipeline_dag).map(|def| (d, def)));
    if let Some((dag, def)) = def_dag {
        if motor.boveda_bloqueada() {
            let _ = escribir_respuesta_http(&mut stream, 423, &vacio, r#"{"ok":false,"error":"Bóveda bloqueada: desbloquea indeev-code para ejecutar este flujo"}"#.as_bytes()).await;
            return Ok(());
        }
        let corrida_id = format!("wh_{}", motor.sig_req.fetch_add(1, Ordering::Relaxed) + 1);
        let opts = opciones_corrida_webhook(&ep, corrida_id.clone(), origen_ip.clone(), metodo.clone(), !motor.hay_gui());
        match tokio::time::timeout(Duration::from_secs(ep.timeout_seg), dag.ejecutar_definicion(def, entrada, opts)).await {
            Ok(Ok(res)) => {
                let st = if (100..=599).contains(&res.status) { res.status } else { 200 };
                let _ = escribir_respuesta_http(&mut stream, st, &res.headers, res.cuerpo.as_bytes()).await;
            }
            Ok(Err(e)) => {
                let cuerpo = json!({ "ok": false, "error": e }).to_string();
                let _ = escribir_respuesta_http(&mut stream, 500, &vacio, cuerpo.as_bytes()).await;
            }
            Err(_) => {
                dag.cancelar_corrida(&corrida_id);
                let _ = escribir_respuesta_http(&mut stream, 504, &vacio, r#"{"ok":false,"error":"El flujo no respondió dentro del tiempo límite configurado"}"#.as_bytes()).await;
            }
        }
        return Ok(());
    }

    let req_id = motor.sig_req.fetch_add(1, Ordering::Relaxed) + 1;
    let (tx, rx) = oneshot::channel();
    motor.pendientes.lock().unwrap().insert(req_id, tx);

    let _ = app.emit(
        "webhook_peticion",
        EventoWebhookPeticion {
            req_id,
            flujo_id: ep.flujo_id.clone(),
            slug: ep.slug.clone(),
            metodo,
            ruta: ruta.to_owned(),
            origen: origen_ip,
            auth_modo: auth_modo.into(),
            entrada,
        },
    );

    match tokio::time::timeout(Duration::from_secs(ep.timeout_seg), rx).await {
        Ok(Ok(resp)) => {
            let st = if (100..=599).contains(&resp.status) { resp.status } else { 200 };
            let _ = escribir_respuesta_http(&mut stream, st, &resp.headers, resp.cuerpo.as_bytes()).await;
        }
        _ => {
            motor.pendientes.lock().unwrap().remove(&req_id);
            let _ = escribir_respuesta_http(
                &mut stream,
                504,
                &vacio,
                r#"{"ok":false,"error":"El flujo no respondió dentro del tiempo límite configurado"}"#.as_bytes(),
            )
            .await;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct ReglaCondicion {
    pub puerto: Option<String>,
    pub ruta: String,
    pub op: String,
    #[serde(default)]
    pub valor: String,
}

#[derive(Deserialize)]
pub struct SpecNodoDeterminista {
    pub tipo: String,
    pub entrada: Value,
    #[serde(default)]
    pub reglas: Vec<ReglaCondicion>,
    pub combinador: Option<String>,
    pub codigo: Option<String>,
    pub timeout_ms: Option<u64>,
}

pub fn extraer_ruta_json<'a>(raiz: &'a Value, ruta: &str) -> Option<&'a Value> {
    let limpia = ruta.trim().trim_start_matches('$').trim_start_matches('.');
    if limpia.is_empty() {
        return Some(raiz);
    }
    let mut act = raiz;
    for seg in limpia.split('.') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        match act {
            Value::Object(map) => {
                act = map.get(seg)?;
            }
            Value::Array(arr) => {
                let idx: usize = seg.parse().ok()?;
                act = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(act)
}

fn valor_a_texto_plano(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

pub fn evaluar_regla(raiz: &Value, r: &ReglaCondicion) -> bool {
    let val = extraer_ruta_json(raiz, &r.ruta);
    let op = r.op.trim().to_ascii_lowercase();
    match op.as_str() {
        "exists" => val.is_some_and(|v| !v.is_null()),
        "not_exists" => val.is_none_or(|v| v.is_null()),
        "empty" => match val {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::Object(o)) => o.is_empty(),
            _ => false,
        },
        "not_empty" => !evaluar_regla(
            raiz,
            &ReglaCondicion {
                puerto: None,
                ruta: r.ruta.clone(),
                op: "empty".into(),
                valor: String::new(),
            },
        ),
        "is_true" => matches!(val, Some(Value::Bool(true))) || valor_a_texto_plano(val).eq_ignore_ascii_case("true"),
        "is_false" => matches!(val, Some(Value::Bool(false))) || valor_a_texto_plano(val).eq_ignore_ascii_case("false"),
        ">" | ">=" | "<" | "<=" => {
            let a = val
                .and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()));
            let b = r.valor.trim().parse::<f64>().ok();
            let (Some(a), Some(b)) = (a, b) else { return false };
            match op.as_str() {
                ">" => a > b,
                ">=" => a >= b,
                "<" => a < b,
                "<=" => a <= b,
                _ => false,
            }
        }
        "==" | "eq" => {
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_i64()), r.valor.trim().parse::<i64>()) {
                return a == b;
            }
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_u64()), r.valor.trim().parse::<u64>()) {
                return a == b;
            }
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_f64()), r.valor.trim().parse::<f64>()) {
                return (a - b).abs() < f64::EPSILON;
            }
            valor_a_texto_plano(val) == r.valor
        }
        "!=" | "neq" => {
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_i64()), r.valor.trim().parse::<i64>()) {
                return a != b;
            }
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_u64()), r.valor.trim().parse::<u64>()) {
                return a != b;
            }
            if let (Some(a), Ok(b)) = (val.and_then(|v| v.as_f64()), r.valor.trim().parse::<f64>()) {
                return (a - b).abs() >= f64::EPSILON;
            }
            valor_a_texto_plano(val) != r.valor
        }
        "contains" => valor_a_texto_plano(val)
            .to_lowercase()
            .contains(&r.valor.to_lowercase()),
        "not_contains" => !valor_a_texto_plano(val)
            .to_lowercase()
            .contains(&r.valor.to_lowercase()),
        "starts_with" => valor_a_texto_plano(val).starts_with(&r.valor),
        "ends_with" => valor_a_texto_plano(val).ends_with(&r.valor),
        _ => false,
    }
}

pub async fn ejecutar_nodo_determinista(spec: SpecNodoDeterminista) -> Result<Value, String> {
    let t0 = Instant::now();
    match spec.tipo.as_str() {
        "condicion_if" => {
            let es_or = spec.combinador.as_deref() == Some("or");
            let cumple = if spec.reglas.is_empty() {
                true
            } else if es_or {
                spec.reglas.iter().any(|r| evaluar_regla(&spec.entrada, r))
            } else {
                spec.reglas.iter().all(|r| evaluar_regla(&spec.entrada, r))
            };
            let dur = t0.elapsed().as_secs_f64() * 1000.0;
            Ok(json!({
                "ok": true,
                "rama": if cumple { "true" } else { "false" },
                "cumple": cumple,
                "salida": spec.entrada,
                "duracion_ms": (dur * 100.0).round() / 100.0,
            }))
        }
        "condicion_switch" => {
            let mut rama = "default".to_owned();
            for r in &spec.reglas {
                if evaluar_regla(&spec.entrada, r) {
                    rama = r
                        .puerto
                        .as_deref()
                        .filter(|p| !p.trim().is_empty())
                        .unwrap_or("caso_1")
                        .trim()
                        .to_owned();
                    break;
                }
            }
            let dur = t0.elapsed().as_secs_f64() * 1000.0;
            Ok(json!({
                "ok": true,
                "rama": rama,
                "salida": spec.entrada,
                "duracion_ms": (dur * 100.0).round() / 100.0,
            }))
        }
        "codigo_python" => ejecutar_codigo_python(&spec.entrada, spec.codigo.as_deref().unwrap_or(""), spec.timeout_ms.unwrap_or(10_000)).await,
        "codigo_rust" => ejecutar_codigo_rust(&spec.entrada, spec.codigo.as_deref().unwrap_or(""), spec.timeout_ms.unwrap_or(10_000)).await,
        otro => Err(format!("Tipo de nodo determinista no soportado: {otro}")),
    }
}

fn path_limpio_ejecucion() -> String {
    sistema::entorno()
        .iter()
        .find(|(k, _)| *k == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".into())
}

static SEQ_TMP_EXEC: AtomicU64 = AtomicU64::new(1);

fn nuevo_dir_temporal_aislado(prefijo: &str) -> Result<PathBuf, String> {
    let seq = SEQ_TMP_EXEC.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir().join(format!(
        "{prefijo}-{}-{seq}-{}",
        std::process::id(),
        &sha256_hex(format!("{seq}-{:?}", Instant::now()).as_bytes())[..10]
    ));
    fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&tmp_dir, fs::Permissions::from_mode(0o700));
    Ok(fs::canonicalize(&tmp_dir).unwrap_or(tmp_dir))
}

const RUTAS_LECTURA_SISTEMA_NODO: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/System/Library",
    "/Library/Frameworks",
    "/Library/Developer",
    "/opt/homebrew",
    "/usr/local",
    "/private/var/select",
    "/private/var/db/dyld",
    "/private/etc/ssl",
];

fn escapar_sbpl_nodo(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

pub(crate) fn construir_perfil_nodo_codigo(dir_tmp: &Path, lecturas_extra: &[PathBuf]) -> String {
    construir_perfil_nodo_codigo_con_cargo(dir_tmp, lecturas_extra, &super::confinamiento::dirs_cargo_home())
}

pub(crate) fn construir_perfil_nodo_codigo_con_cargo(dir_tmp: &Path, lecturas_extra: &[PathBuf], cargo_homes: &[PathBuf]) -> String {
    let tmp = fs::canonicalize(dir_tmp).unwrap_or_else(|_| dir_tmp.to_path_buf());
    let mut p = String::from("(version 1)\n(deny default)\n(deny network*)\n");

    p.push_str("(import \"system.sb\")\n");
    p.push_str("(allow process-exec process-fork)\n");
    p.push_str("(allow signal (target same-sandbox))\n");
    p.push_str("(allow sysctl-read)\n");

    p.push_str("(allow file-read-metadata)\n");
    p.push_str("(allow file-read*\n  (literal \"/\")\n");
    for r in RUTAS_LECTURA_SISTEMA_NODO {
        p.push_str(&format!("  (subpath \"{r}\")\n"));
    }
    p.push_str("  (literal \"/private/etc/localtime\")\n");
    p.push_str("  (literal \"/Library/Preferences/com.apple.dt.Xcode.plist\")");
    for extra in lecturas_extra {
        let canon = fs::canonicalize(extra).unwrap_or_else(|_| extra.clone());
        let filtro = if canon.is_file() { "literal" } else { "subpath" };
        p.push_str(&format!("\n  ({filtro} \"{}\")", escapar_sbpl_nodo(&canon)));
    }
    p.push_str(")\n");
    p.push_str(
        "(allow file-read* file-write*\n  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  (literal \"/dev/random\")\n  (literal \"/dev/urandom\")\n  (literal \"/dev/dtracehelper\"))\n",
    );

    p.push_str(&format!("(allow file-read* file-write* (subpath \"{}\"))\n", escapar_sbpl_nodo(&tmp)));

    p.push_str(&super::confinamiento::regla_deny_credenciales_cargo_para(cargo_homes));

    p.push_str("(deny network*)\n");
    p
}

fn ruta_bajo_home(p: &Path) -> bool {
    let home = fs::canonicalize(sistema::home()).unwrap_or_else(|_| sistema::home());
    p.starts_with(&home) || p.starts_with(sistema::home())
}

fn ruta_cubierta_por_sistema(p: &Path) -> bool {
    RUTAS_LECTURA_SISTEMA_NODO.iter().any(|r| p.starts_with(r))
}

fn prefijo_instalacion_lectura(bin_canon: &Path) -> Option<PathBuf> {
    if ruta_cubierta_por_sistema(bin_canon) {
        return None;
    }
    let prefijo = bin_canon.parent()?.parent()?.to_path_buf();
    let home = fs::canonicalize(sistema::home()).unwrap_or_else(|_| sistema::home());
    if prefijo == home || home.starts_with(&prefijo) || prefijo.as_os_str().len() < 6 {
        return None;
    }
    Some(prefijo)
}

fn resolver_python3_confinable() -> Option<(PathBuf, Vec<PathBuf>)> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(p) = sistema::ruta_bin("python3") {
        cands.push(p);
    }
    for fijo in ["/opt/homebrew/bin/python3", "/usr/local/bin/python3", "/usr/bin/python3"] {
        cands.push(PathBuf::from(fijo));
    }
    for c in cands {
        let Ok(canon) = fs::canonicalize(&c) else { continue };
        let es_python = canon
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("python"));
        if !es_python || !canon.is_file() {
            continue;
        }
        let extra: Vec<PathBuf> = prefijo_instalacion_lectura(&canon).into_iter().collect();
        return Some((c, extra));
    }
    None
}

fn lecturas_y_entorno_toolchain_rust(rustc: &Path) -> (Vec<PathBuf>, Vec<(String, String)>) {
    let mut lect: Vec<PathBuf> = Vec::new();
    let mut env: Vec<(String, String)> = vec![("HOME".into(), sistema::home().to_string_lossy().into_owned())];
    let ent = sistema::entorno();
    let var = |k: &str| ent.iter().find(|(kk, _)| kk.as_str() == k).map(|(_, v)| PathBuf::from(v));
    let canon = fs::canonicalize(rustc).unwrap_or_else(|_| rustc.to_path_buf());
    let cargo_homes = super::confinamiento::dirs_cargo_home();
    if ruta_bajo_home(&canon) || ruta_bajo_home(rustc) {
        let rustup = var("RUSTUP_HOME").unwrap_or_else(|| sistema::home().join(".rustup"));
        let cargo = var("CARGO_HOME").unwrap_or_else(|| sistema::home().join(".cargo"));
        if rustup.is_dir() {
            env.push(("RUSTUP_HOME".into(), rustup.to_string_lossy().into_owned()));
            lect.push(rustup);
        }

        if cargo.is_dir() {
            env.push(("CARGO_HOME".into(), cargo.to_string_lossy().into_owned()));
            let bin = cargo.join("bin");
            if bin.is_dir() {
                lect.push(bin);
            }
        }
    }
    if let Some(pref) = prefijo_instalacion_lectura(&canon) {
        let es_cargo_home = cargo_homes.iter().any(|c| pref == *c || c.starts_with(&pref));
        if !es_cargo_home && !lect.contains(&pref) {
            lect.push(pref);
        }
    }

    let clt = Path::new("/Library/Developer/CommandLineTools");
    let sdk = clt.join("SDKs/MacOSX.sdk");
    if clt.is_dir() && sdk.exists() {
        env.push(("DEVELOPER_DIR".into(), clt.to_string_lossy().into_owned()));
        env.push(("SDKROOT".into(), sdk.to_string_lossy().into_owned()));
    } else if Path::new("/Applications/Xcode.app").is_dir() {
        lect.push(PathBuf::from("/Applications/Xcode.app"));
    }
    (lect, env)
}

fn comando_nodo_confinado(programa: &Path, perfil: &str) -> tokio::process::Command {
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = tokio::process::Command::new("/usr/bin/sandbox-exec");
        c.arg("-p").arg(perfil).arg(programa);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut c = {
        let _ = perfil;
        tokio::process::Command::new(programa)
    };
    #[cfg(unix)]
    c.process_group(0);

    c.kill_on_drop(true);
    c
}

fn matar_grupo_nodo(pgid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pgid {
        let _ = super::confinamiento::killpg_grupo(p, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pgid;
}

async fn leer_pipe_y_cerrar<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    max_bytes: usize,
) -> (Vec<u8>, bool) {
    let Some(mut p) = pipe else {
        return (Vec::new(), false);
    };
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut excedido = false;
    loop {
        match p.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let libre = (max_bytes + 1).saturating_sub(out.len());
                let copiar = n.min(libre);
                out.extend_from_slice(&chunk[..copiar]);
                if out.len() > max_bytes {
                    excedido = true;
                    out.truncate(max_bytes);
                    break;
                }
            }
        }
    }

    drop(p);
    (out, excedido)
}

async fn ejecutar_proceso_acotado(
    mut child: tokio::process::Child,
    stdin_bytes: Vec<u8>,
    lim_ms: u64,
    etiqueta: &str,
) -> Result<(Vec<u8>, Vec<u8>, std::process::ExitStatus), String> {
    let pgid = child.id();
    let sin = child.stdin.take();
    let sout = child.stdout.take();
    let serr = child.stderr.take();

    let tarea_stdin = async move {
        if let Some(mut s) = sin {
            let _ = s.write_all(&stdin_bytes).await;
            drop(s);
        }
    };

    let res = tokio::time::timeout(Duration::from_millis(lim_ms), async {
        let (_, (out_b, out_exc), (err_b, _), st) = tokio::join!(
            tarea_stdin,
            leer_pipe_y_cerrar(sout, MAX_CODE_IO_BYTES),
            leer_pipe_y_cerrar(serr, 64 * 1024),
            child.wait()
        );
        (out_b, out_exc, err_b, st)
    })
    .await;

    match res {
        Ok((out_b, out_exc, err_b, st)) => {
            if out_exc {
                matar_grupo_nodo(pgid);
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_millis(250), child.wait()).await;
                return Err(format!("La salida de {etiqueta} excedió el límite de 256 KB."));
            }

            matar_grupo_nodo(pgid);
            let status = st.map_err(|e| e.to_string())?;
            Ok((out_b, err_b, status))
        }
        Err(_) => {
            matar_grupo_nodo(pgid);
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(250), child.wait()).await;
            super::bitacora::orquestacion(
                "warn",
                "flujos_v2",
                "nodo_codigo_timeout",
                None,
                None,
                Some(lim_ms as i64),
                json!({ "nodo": etiqueta, "grupoProcesosTerminado": pgid.is_some() }),
            );
            Err(format!("{etiqueta} excedió el timeout de ejecución ({lim_ms} ms)."))
        }
    }
}

async fn revision_verificacion(cwd: &str) -> Result<String, String> {
    if !Path::new(cwd).is_absolute() {
        return Err("El verificador requiere la carpeta absoluta de un repositorio.".into());
    }
    let salida = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("/usr/bin/git")
            .current_dir(cwd)
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .kill_on_drop(true)
            .args(["rev-parse", "--verify", "HEAD^{commit}"])
            .output(),
    ).await.map_err(|_| "Git excedió su tiempo al resolver HEAD.")?
        .map_err(|e| format!("No se pudo consultar HEAD: {e}"))?;
    let revision = String::from_utf8_lossy(&salida.stdout).trim().to_owned();
    if !salida.status.success() || !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("La carpeta necesita un repositorio Git con al menos un commit.".into());
    }
    Ok(revision)
}

pub(crate) struct EstadoRevisionVerificacion {
    #[allow(dead_code)]
    raiz: PathBuf,
    pub revision: String,
    arbol: super::git_studio::CambiosSinCommit,
}

pub(crate) async fn estado_revision_verificacion(cwd: &str) -> Result<EstadoRevisionVerificacion, String> {
    if !Path::new(cwd).is_absolute() {
        return Err("El verificador requiere la carpeta absoluta de un repositorio.".into());
    }
    let directorio = cwd.to_owned();
    let (raiz, git) = tokio::task::spawn_blocking(move || {
        let raiz = super::git_studio::raiz_repo(&directorio)?;
        let mut git = std::process::Command::new("/usr/bin/git");

        super::git_studio::endurecer_comando_git_en(&mut git, true, &raiz);
        git.current_dir(&raiz)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_REPLACE_OBJECTS", "1")

            .args(["status", "--porcelain=v2", "--branch", "--no-ahead-behind", "-z",
                "--untracked-files=all", "--ignore-submodules=dirty"]);
        Ok::<_, String>((raiz, git))
    }).await.map_err(|_| "No se pudo resolver la raíz del proyecto.")??;
    let salida = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::from(git).kill_on_drop(true).output(),
    ).await.map_err(|_| "Git excedió su tiempo al consultar el árbol.")?
        .map_err(|_| "No se pudo consultar el árbol del proyecto.")?;
    if !salida.status.success() {
        return Err("Git no pudo consultar los cambios sin commit.".into());
    }
    let (revision, arbol) = super::git_studio::resumir_estado_verificador(&String::from_utf8_lossy(&salida.stdout));
    if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("La carpeta necesita un repositorio Git con al menos un commit.".into());
    }
    Ok(EstadoRevisionVerificacion { raiz, revision, arbol })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BaseGitFc3 {
    pub es_repositorio_git: bool,
    pub raiz_repo: Option<String>,
    pub rama: Option<String>,
    pub head_desacoplado: bool,
    pub head_sha: Option<String>,
    pub limpio: bool,
    pub modificados: usize,
    pub en_stage: usize,
    pub sin_seguimiento: usize,
    pub total_sucios: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detalle: Option<String>,
}

pub(crate) fn inspeccionar_base_git(cwd: &Path) -> BaseGitFc3 {
    let cwd_str = cwd.to_string_lossy().trim().to_owned();
    if cwd_str.is_empty() || !cwd.is_absolute() {
        return BaseGitFc3 {
            detalle: Some("Carpeta del flujo vacía o no absoluta.".into()),
            ..Default::default()
        };
    }
    let raiz = match super::git_studio::raiz_repo(&cwd_str) {
        Ok(r) => r,
        Err(e) => {
            return BaseGitFc3 {
                detalle: Some(e),
                ..Default::default()
            };
        }
    };
    let mut git = Command::new("/usr/bin/git");
    super::git_studio::endurecer_comando_git_en(&mut git, true, &raiz);
    git.current_dir(&raiz)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ]);
    let mut hijo = match git.spawn() {
        Ok(h) => h,
        Err(e) => {
            return BaseGitFc3 {
                es_repositorio_git: true,
                raiz_repo: Some(raiz.to_string_lossy().into_owned()),
                detalle: Some(format!("No se pudo consultar Git: {e}")),
                ..Default::default()
            };
        }
    };
    let mut h_out = hijo.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = s.read_to_end(&mut b);
            b
        })
    });
    let mut h_err = hijo.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = s.read_to_end(&mut b);
            b
        })
    });
    let t0 = Instant::now();
    let ok_status = loop {
        match hijo.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if t0.elapsed() > Duration::from_secs(10) => {
                let _ = hijo.kill();
                let _ = hijo.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(3)),
            Err(_) => break false,
        }
    };
    let out_bytes = h_out.take().and_then(|j| j.join().ok()).unwrap_or_default();
    let err_bytes = h_err.take().and_then(|j| j.join().ok()).unwrap_or_default();
    if !ok_status {
        let msg = String::from_utf8_lossy(&err_bytes).trim().to_owned();
        return BaseGitFc3 {
            es_repositorio_git: true,
            raiz_repo: Some(raiz.to_string_lossy().into_owned()),
            detalle: Some(if msg.is_empty() {
                "Git no pudo consultar el estado del árbol.".into()
            } else {
                msg
            }),
            ..Default::default()
        };
    }
    let raw = String::from_utf8_lossy(&out_bytes);
    let (revision, arbol) = super::git_studio::resumir_estado_verificador(&raw);
    let mut rama = None;
    let mut head_desacoplado = false;
    let mut entradas_rastreadas = 0usize;
    let mut regs = raw.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = regs.next() {
        if let Some(cab) = r.strip_prefix("# ") {
            if let Some(v) = cab.strip_prefix("branch.head ") {
                if v == "(detached)" {
                    head_desacoplado = true;
                } else if !v.trim().is_empty() {
                    rama = Some(v.trim().to_owned());
                }
            }
            continue;
        }
        match r.as_bytes().first() {
            Some(b'1' | b'u') => entradas_rastreadas += 1,
            Some(b'2') => {
                entradas_rastreadas += 1;
                let _ = regs.next();
            }
            _ => {}
        }
    }
    let head_sha = (matches!(revision.len(), 40 | 64)
        && revision.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(revision);
    let modificados = entradas_rastreadas;
    let sin_seguimiento = arbol.sin_seguimiento;
    let total_sucios = modificados + sin_seguimiento;
    BaseGitFc3 {
        es_repositorio_git: true,
        raiz_repo: Some(raiz.to_string_lossy().into_owned()),
        rama,
        head_desacoplado,
        limpio: head_sha.is_some() && total_sucios == 0 && !arbol.sucio,
        head_sha,
        modificados,
        en_stage: arbol.en_stage,
        sin_seguimiento,
        total_sucios,
        detalle: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EstadoVerificacion {
    Aprobado,
    Rechazado,
    Error,
}

impl EstadoVerificacion {
    pub(crate) fn rama(self) -> &'static str {
        match self {
            Self::Aprobado => "aprobado",
            Self::Rechazado => "rechazado",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EjecucionCi {
    estado: EstadoVerificacion,
    comando: &'static str,
    codigo_salida: i32,
    duracion_ms: u64,
    diagnostico: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultadoVerificacion {
    ok: bool,
    revision: String,
    arbol: super::git_studio::CambiosSinCommit,
    vigente_al_responder: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    aviso: Option<String>,
    #[serde(flatten)]
    ejecucion: EjecucionCi,
}

impl ResultadoVerificacion {
    pub(crate) fn estado(&self) -> EstadoVerificacion {
        self.ejecucion.estado
    }
}

pub(crate) async fn resultado_verificacion(
    cwd: &str, estado: EstadoRevisionVerificacion, mut ejecucion: EjecucionCi,
) -> ResultadoVerificacion {
    let vigente_al_responder = revision_verificacion(cwd).await.is_ok_and(|head| head == estado.revision);
    if !vigente_al_responder {
        ejecucion.estado = EstadoVerificacion::Error;
        ejecucion.diagnostico = "El HEAD cambió o ya no se puede resolver. Vuelve a verificar el commit actual.".into();
    }
    let arbol = estado.arbol;
    let aviso = arbol.sucio.then(|| format!(
        "Los cambios sin commit quedaron fuera. Se comprobó sólo el commit indicado (archivos modificados: {}, en stage: {}, sin seguimiento: {}).",
        arbol.modificados, arbol.en_stage, arbol.sin_seguimiento,
    ));
    ResultadoVerificacion {
        ok: ejecucion.estado == EstadoVerificacion::Aprobado,
        revision: estado.revision,
        arbol,
        vigente_al_responder,
        aviso,
        ejecucion,
    }
}

pub(crate) async fn verificar_proyecto(cwd: &str, rapido: bool, timeout_ms: u64) -> Result<ResultadoVerificacion, String> {
    let estado = estado_revision_verificacion(cwd).await?;
    let ejecucion = ejecutar_ci_comprometido(&estado, rapido, timeout_ms).await?;
    Ok(resultado_verificacion(cwd, estado, ejecucion).await)
}

#[cfg(target_os = "macos")]
fn cargo_sin_dependencias(stderr: &str) -> bool {
    let offline = stderr.contains("offline mode (--offline)")
        || stderr.contains("offline mode (via `--offline`)")
        || stderr.contains("--offline was specified");
    let dependencia_de_registro = stderr.lines().any(|linea| {
        linea.starts_with("error: no matching package named ")
            || linea.starts_with("error: failed to download ")
            || linea.starts_with("error: failed to select a version for the requirement ")
    });

    let checkout_git_offline = stderr.lines().any(|linea| linea.starts_with("error: failed to get "))
        && stderr.lines().any(|linea| {
            linea.trim_start().starts_with("can't checkout from ")
                && linea.ends_with("offline mode (--offline)")
        });
    (offline && dependencia_de_registro) || checkout_git_offline
}

#[cfg(target_os = "macos")]
struct VerificacionTemporal(PathBuf, Option<u32>);

#[cfg(target_os = "macos")]
impl Drop for VerificacionTemporal {
    fn drop(&mut self) {
        matar_grupo_nodo(self.1);
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "macos")]
pub(crate) async fn ejecutar_ci_comprometido(
    estado: &EstadoRevisionVerificacion, rapido: bool, timeout_ms: u64,
) -> Result<EjecucionCi, String> {
    let inicio = Instant::now();
    let mut temporal = VerificacionTemporal(nuevo_dir_temporal_aislado("indeev-ci")?, None);
    let tmp = &temporal.0;
    let copia = tmp.join("proyecto");
    fs::create_dir(&copia).map_err(|e| e.to_string())?;
    let tar = tmp.join("fuente.tar");
    let home = tmp.join("home");
    fs::create_dir(&home).map_err(|e| e.to_string())?;

    let mut git = tokio::process::Command::new("/usr/bin/git");

    git.current_dir(&estado.raiz).env_clear().env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_NO_REPLACE_OBJECTS", "1").kill_on_drop(true)
        .args(["archive", "--format=tar", "--output"]).arg(&tar).arg(&estado.revision);
    let exportado = tokio::time::timeout(Duration::from_secs(30), git.output()).await
        .map_err(|_| "Git excedió su tiempo al exportar la revisión.")?
        .map_err(|e| format!("No se pudo exportar el commit: {e}"))?;
    if !exportado.status.success() {
        return Err("Git no pudo exportar la revisión indicada.".into());
    }

    let perfil = construir_perfil_nodo_codigo(tmp, &[]);
    let extraido = tokio::time::timeout(Duration::from_secs(30), comando_nodo_confinado(Path::new("/usr/bin/tar"), &perfil)
        .current_dir(&copia).env_clear().args(["-xf"]).arg(&tar).output()).await
        .map_err(|_| "La extracción de la revisión excedió su tiempo.")?
        .map_err(|e| format!("No se pudo extraer el commit: {e}"))?;
    if !extraido.status.success() {
        return Err("No se pudo extraer la revisión comprometida.".into());
    }
    let script = fs::canonicalize(copia.join("scripts/ci-local.sh"))
        .map_err(|_| "La revisión no contiene scripts/ci-local.sh.")?;
    if !script.starts_with(&copia) || !script.is_file() {
        return Err("El perfil de verificación debe ser un archivo dentro de la revisión.".into());
    }

    let mut lecturas = Vec::new();
    let mut env_rust = Vec::new();
    if let Some(rustc) = sistema::ruta_bin("rustc") {
        (lecturas, env_rust) = lecturas_y_entorno_toolchain_rust(&rustc);
        env_rust.retain(|(k, _)| k != "HOME");
    }

    let cargo = home.join(".cargo");
    fs::create_dir(&cargo).map_err(|e| e.to_string())?;
    if let Some(registro) = super::confinamiento::dirs_cargo_home().into_iter()
        .map(|p| p.join("registry")).find(|p| p.is_dir())
    {
        std::os::unix::fs::symlink(&registro, cargo.join("registry")).map_err(|e| e.to_string())?;
        lecturas.push(registro);
    }
    let perfil = construir_perfil_nodo_codigo(tmp, &lecturas);
    let mut comando = comando_nodo_confinado(Path::new("/bin/zsh"), &perfil);
    comando.arg("-f").arg(&script);
    if rapido {
        comando.arg("--rapido");
    }
    let child = comando.current_dir(&copia)
        .env_clear().envs(env_rust)
        .env("PATH", path_limpio_ejecucion())
        .env("HOME", &home).env("TMPDIR", tmp).env("DARWIN_USER_TEMP_DIR", tmp)
        .env("TMPPREFIX", tmp.join("zsh"))
        .env("CARGO_HOME", &cargo).env("CARGO_TARGET_DIR", tmp.join("target"))
        .env("CARGO_NET_OFFLINE", "true").env("xcrun_nocache", "1")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("No se pudo iniciar el perfil de verificación: {e}"))?;
    temporal.1 = child.id();
    let (stdout, stderr, status) = ejecutar_proceso_acotado(child, vec![], timeout_ms, "Verificar proyecto").await?;
    temporal.1 = None;
    let codigo = status.code().ok_or("El proceso de verificación terminó por una señal.")?;
    let stderr = String::from_utf8_lossy(&stderr);
    let estado = if status.success() {
        EstadoVerificacion::Aprobado
    } else if cargo_sin_dependencias(&stderr) {
        EstadoVerificacion::Error
    } else {
        EstadoVerificacion::Rechazado
    };
    let diagnostico = if status.success() {
        String::new()
    } else {
        let log = format!("{}\n{}", String::from_utf8_lossy(&stdout).trim(), stderr.trim());
        let ultimas: Vec<_> = log.lines().rev().filter(|s| !s.trim().is_empty()).take(24).collect();
        let salida = ultimas.into_iter().rev().collect::<Vec<_>>().join("\n");
        let texto = if estado == EstadoVerificacion::Error {
            format!("Faltan dependencias de Cargo en la caché sin red.\n{salida}")
        } else {
            salida
        };
        contenido::recortar(&super::telemetria::sanitizar_texto(&texto), 4000)
    };
    Ok(EjecucionCi {
        estado,
        comando: if rapido { "scripts/ci-local.sh --rapido" } else { "scripts/ci-local.sh" },
        codigo_salida: codigo,
        duracion_ms: inicio.elapsed().as_millis() as u64,
        diagnostico,
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn ejecutar_ci_comprometido(_: &EstadoRevisionVerificacion, _: bool, _: u64) -> Result<EjecucionCi, String> {
    Err("Verificar proyecto requiere el confinamiento de macOS.".into())
}

async fn ejecutar_codigo_python(entrada: &Value, codigo: &str, timeout_ms: u64) -> Result<Value, String> {
    let (py, lecturas_py) =
        resolver_python3_confinable().ok_or("No se encontró `python3` instalado en este Mac.")?;
    let stdin_bytes = serde_json::to_vec(entrada).map_err(|e| e.to_string())?;
    if stdin_bytes.len() > MAX_CODE_IO_BYTES {
        return Err("La entrada JSON para Python excede 256 KB.".into());
    }
    let tmp_dir = nuevo_dir_temporal_aislado("indeev-py")?;

    let wrapper = format!(
        "import json, sys\n\
         _raw = sys.stdin.read()\n\
         datos = json.loads(_raw) if _raw.strip() else None\n\
         input_data = datos\n\
         resultado = datos\n\
         {codigo}\n\
         sys.stdout.write('\\n__INDEEV_JSON__\\n' + json.dumps(resultado, ensure_ascii=False, default=str))\n"
    );
    let script_path = tmp_dir.join("nodo.py");
    fs::write(&script_path, wrapper).map_err(|e| {
        let _ = fs::remove_dir_all(&tmp_dir);
        e.to_string()
    })?;

    let t0 = Instant::now();
    let perfil = construir_perfil_nodo_codigo(&tmp_dir, &lecturas_py);
    super::bitacora::orquestacion(
        "info",
        "flujos_v2",
        "nodo_python_confinado",
        None,
        None,
        None,
        json!({ "seatbelt": "deny-default", "red": "deny-network", "processGroup": true }),
    );
    let child = comando_nodo_confinado(&py, &perfil)
        .args(["-I", "-B"])
        .arg(&script_path)
        .current_dir(&tmp_dir)
        .env_clear()
        .env("PATH", path_limpio_ejecucion())
        .env("LANG", "en_US.UTF-8")
        .env("PYTHONIOENCODING", "utf-8")
        .env("TMPDIR", &tmp_dir)
        .env("DARWIN_USER_TEMP_DIR", &tmp_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&tmp_dir);
            format!("Error al iniciar python3: {e}")
        })?;

    let lim_ms = timeout_ms.clamp(250, 60_000);
    let res = ejecutar_proceso_acotado(child, stdin_bytes, lim_ms, "Nodo Python").await;
    let _ = fs::remove_dir_all(&tmp_dir);
    let (out_b, err_b, status) = res?;
    let dur = t0.elapsed().as_secs_f64() * 1000.0;
    let out_str = String::from_utf8_lossy(&out_b).into_owned();
    let err_str = contenido::recortar(&String::from_utf8_lossy(&err_b), 8000);

    if !status.success() {
        return Err(format!(
            "Error en nodo Python (código {}): {}",
            status.code().unwrap_or(-1),
            if err_str.trim().is_empty() { out_str.trim() } else { err_str.trim() }
        ));
    }

    let (logs, salida_val) = if let Some((antes, json_part)) = out_str.rsplit_once("\n__INDEEV_JSON__\n") {
        let val = serde_json::from_str::<Value>(json_part.trim())
            .unwrap_or_else(|_| Value::String(json_part.trim().to_owned()));
        (antes.trim().to_owned(), val)
    } else {
        let t = out_str.trim();
        let val = serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::String(t.to_owned()));
        (String::new(), val)
    };

    Ok(json!({
        "ok": true,
        "rama": "out",
        "salida": salida_val,
        "logs": logs,
        "stderr": err_str,
        "duracion_ms": (dur * 100.0).round() / 100.0,
    }))
}

fn version_rustc_cache() -> &'static str {
    static VER: OnceLock<String> = OnceLock::new();
    VER.get_or_init(|| {
        sistema::ruta_bin("rustc")
            .and_then(|b| Command::new(b).arg("--version").output().ok())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_else(|| "rustc".into())
    })
}

fn lock_compilacion_rust() -> &'static tokio::sync::Mutex<()> {
    static LOCK_RS: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK_RS.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn podar_cache_rust(dir_cache: &PathBuf, max_entradas: usize) {
    let Ok(rd) = fs::read_dir(dir_cache) else {
        return;
    };
    let mut bins: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let nom = p.file_name()?.to_str()?;
            if !nom.starts_with("rs_") || !p.is_file() {
                return None;
            }
            let mtime = e.metadata().ok()?.modified().ok()?;
            Some((mtime, p))
        })
        .collect();
    if bins.len() <= max_entradas {
        return;
    }
    bins.sort_by_key(|(t, _)| *t);
    for (_, p) in bins.into_iter().take(16) {
        let _ = fs::remove_file(p);
    }
}

async fn ejecutar_codigo_rust(entrada: &Value, codigo: &str, timeout_ms: u64) -> Result<Value, String> {
    let rustc = sistema::ruta_bin("rustc").ok_or("No se encontró `rustc` instalado en este Mac.")?;
    let stdin_bytes = serde_json::to_vec(entrada).map_err(|e| e.to_string())?;
    if stdin_bytes.len() > MAX_CODE_IO_BYTES {
        return Err("La entrada JSON para Rust excede 256 KB.".into());
    }

    let tiene_main = codigo
        .lines()
        .any(|l| l.split("//").next().unwrap_or("").contains("fn main"));
    let fuente = if tiene_main {
        codigo.to_owned()
    } else {
        format!(
            "use std::io::{{Read, Write}};\n\
             {codigo}\n\
             fn main() {{\n\
                 let mut entrada = String::new();\n\
                 let _ = std::io::stdin().read_to_string(&mut entrada);\n\
                 let salida = transformar(&entrada);\n\
                 let _ = std::io::stdout().write_all(salida.as_bytes());\n\
             }}\n"
        )
    };

    let llave_hash = sha256_hex(format!("{}::v1::{}", version_rustc_cache(), fuente).as_bytes());
    let dir_cache = sistema::soporte().join("code_cache");
    fs::create_dir_all(&dir_cache).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&dir_cache, fs::Permissions::from_mode(0o700));
    let bin_path = dir_cache.join(format!("rs_{}", &llave_hash[..32]));

    let mut cache_hit = bin_path.is_file();
    let mut compilacion_ms = 0u64;

    if !cache_hit {
        let _guard = lock_compilacion_rust().lock().await;
        cache_hit = bin_path.is_file();
        if !cache_hit {
            let tc = Instant::now();

            let dir_build = nuevo_dir_temporal_aislado("indeev-rs-build")?;
            let tmp_src = dir_build.join("nodo.rs");
            let tmp_bin = dir_build.join("nodo.bin");
            fs::write(&tmp_src, &fuente).map_err(|e| {
                let _ = fs::remove_dir_all(&dir_build);
                e.to_string()
            })?;
            let (lecturas_tc, env_tc) = lecturas_y_entorno_toolchain_rust(&rustc);
            let perfil_build = construir_perfil_nodo_codigo(&dir_build, &lecturas_tc);

            let comp = comando_nodo_confinado(&rustc, &perfil_build)
                .args(["-O", "--edition", "2021", "-o"])
                .arg(&tmp_bin)
                .arg(&tmp_src)
                .current_dir(&dir_build)
                .env_clear()
                .env("PATH", path_limpio_ejecucion())
                .env("TMPDIR", &dir_build)
                .env("DARWIN_USER_TEMP_DIR", &dir_build)
                .env("xcrun_nocache", "1")
                .envs(env_tc)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| {
                    let _ = fs::remove_dir_all(&dir_build);
                    format!("No se pudo lanzar rustc: {e}")
                })?;
            let pgid_comp = comp.id();

            let comp_out = tokio::time::timeout(Duration::from_secs(25), comp.wait_with_output()).await;
            if comp_out.is_err() {
                matar_grupo_nodo(pgid_comp);
            }

            let resultado_comp = match comp_out {
                Ok(Ok(o)) if o.status.success() => {
                    let _ = fs::set_permissions(&tmp_bin, fs::Permissions::from_mode(0o700));

                    let movido = fs::rename(&tmp_bin, &bin_path).or_else(|_| {
                        fs::copy(&tmp_bin, &bin_path)
                            .and_then(|_| fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o700)))
                    });
                    match movido {
                        Ok(()) => {
                            compilacion_ms = tc.elapsed().as_millis() as u64;
                            podar_cache_rust(&dir_cache, 64);
                            Ok(())
                        }
                        Err(e) => Err(e.to_string()),
                    }
                }
                Ok(Ok(o)) => {
                    let err_txt = contenido::recortar(&String::from_utf8_lossy(&o.stderr), 6000);
                    Err(format!("Error de compilación en nodo Rust:\n{err_txt}"))
                }
                Ok(Err(e)) => Err(format!("rustc falló: {e}")),
                Err(_) => Err("Compilación del nodo Rust excedió el timeout (25 s).".into()),
            };
            let _ = fs::remove_dir_all(&dir_build);
            resultado_comp?;
        }
    }

    let tmp_run = nuevo_dir_temporal_aislado("indeev-rs-run")?;
    let perfil_run = construir_perfil_nodo_codigo(&tmp_run, std::slice::from_ref(&bin_path));
    super::bitacora::orquestacion(
        "info",
        "flujos_v2",
        "nodo_rust_confinado",
        None,
        None,
        None,
        json!({ "seatbelt": "deny-default", "red": "deny-network", "processGroup": true, "cacheHit": cache_hit }),
    );

    let t_exec = Instant::now();
    let child = comando_nodo_confinado(&bin_path, &perfil_run)
        .current_dir(&tmp_run)
        .env_clear()
        .env("PATH", path_limpio_ejecucion())
        .env("LANG", "en_US.UTF-8")
        .env("TMPDIR", &tmp_run)
        .env("DARWIN_USER_TEMP_DIR", &tmp_run)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&tmp_run);
            format!("No se pudo ejecutar binario Rust cacheado: {e}")
        })?;

    let lim_ms = timeout_ms.clamp(100, 60_000);
    let res = ejecutar_proceso_acotado(child, stdin_bytes, lim_ms, "Nodo Rust").await;
    let _ = fs::remove_dir_all(&tmp_run);
    let (out_b, err_b, status) = res?;
    let dur_ms = t_exec.elapsed().as_secs_f64() * 1000.0;
    let out_str = String::from_utf8_lossy(&out_b).into_owned();
    let err_str = contenido::recortar(&String::from_utf8_lossy(&err_b), 6000);

    if !status.success() {
        return Err(format!(
            "El nodo Rust terminó con código {}: {}",
            status.code().unwrap_or(-1),
            if err_str.trim().is_empty() { out_str.trim() } else { err_str.trim() }
        ));
    }

    let t = out_str.trim();
    let salida_val = if t.is_empty() {
        Value::Null
    } else {
        serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::String(t.to_owned()))
    };

    Ok(json!({
        "ok": true,
        "rama": "out",
        "salida": salida_val,
        "stderr": err_str,
        "cache_hit": cache_hit,
        "compilacion_ms": compilacion_ms,
        "duracion_ms": (dur_ms * 100.0).round() / 100.0,
    }))
}
