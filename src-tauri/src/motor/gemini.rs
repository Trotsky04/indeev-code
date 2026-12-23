//! Adaptador de Gemini y Antigravity por ACP.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use super::emisor::EmisorEventos;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use super::claude::{Decision, Envio, Evento};
use super::claude::sala::{ControlSala, ProcesoSala, RegistroSalas};
use super::contenido::Imagen;
use super::sistema;

type Pendientes = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Acp {
    tx: mpsc::Sender<String>,
    pend: Pendientes,
    sig: AtomicU64,
    cerrado: AtomicBool,
    es_sala: bool,
}

impl Acp {
    fn sala_cerrada(&self) -> bool {
        self.es_sala && self.cerrado.load(Ordering::Acquire)
    }

    async fn pedir(&self, metodo: &str, params: Value, espera: Option<Duration>) -> Result<Value, String> {
        let id = self.sig.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut pendientes = self.pend.lock().unwrap();
            if metodo != "session/close" && self.sala_cerrada() {
                return Err("Gemini de sala se cerró".into());
            }
            pendientes.insert(id, tx);
        }
        self.tx
            .send(json!({ "jsonrpc": "2.0", "id": id, "method": metodo, "params": params }).to_string())
            .await
            .map_err(|_| "Gemini se cerró".to_string())?;
        let r = match espera {
            Some(t) => tokio::time::timeout(t, rx).await.map_err(|_| format!("Gemini no respondió a {metodo}"))?,
            None => rx.await,
        };
        r.map_err(|_| "Gemini se cerró".to_string())?
    }
    async fn avisar(&self, metodo: &str, params: Value) {
        if self.sala_cerrada() {
            return;
        }
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "method": metodo, "params": params }).to_string()).await;
    }
    async fn contestar(&self, id: &Value, resultado: Value) {
        if self.sala_cerrada() {
            return;
        }
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": resultado }).to_string()).await;
    }
}

#[derive(Default)]
struct Estado {
    alojado: bool,

    solicitudes: HashMap<String, (Value, Vec<Value>)>,

    elicitaciones: HashSet<String>,
    herramientas: HashSet<String>,
    bloque_texto: super::acp_universal::BloqueTextoAcp,

    prompts_vivos: usize,
    inicio_turno: Option<std::time::Instant>,
    tok_in_acum: u64,
    tok_out_acum: u64,
    tok_cache_read_acum: u64,
    cache_read_incompleto: bool,
    tok_cache_write_acum: u64,
    vio_tok: bool,

    siempre: HashSet<String>,

    cargando: bool,
    modelo: Option<String>,
    esfuerzo: Option<String>,
    modo: String,
    modos_disponibles: Value,

    instrucciones: Option<String>,

    sala_ws: Option<std::path::PathBuf>,
    sala_terminada: bool,
}

struct HiloG {
    gen: u64,
    pid: Option<u32>,
    antigravity: bool,
    sesion: String,
    acp: Arc<Acp>,
    estado: Arc<Mutex<Estado>>,
    cortar: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
pub struct Gemini {
    hilos: Mutex<HashMap<String, HiloG>>,
    salas: RegistroSalas,
    gen: AtomicU64,
}

fn modo_acp(modo: &str) -> &'static str {
    match modo {
        "bypassPermissions" => "yolo",
        "auto" | "dontAsk" => "auto",
        "acceptEdits" => "autoEdit",
        "plan" => "plan",
        _ => "default",
    }
}
fn modo_cli(modo: &str) -> &'static str {
    match modo {
        "bypassPermissions" => "yolo",
        "auto" | "acceptEdits" => "auto_edit",
        "plan" => "plan",
        _ => "default",
    }
}

fn normalizar_nombre_mcp_acp(u: &Value, titulo: &str) -> Option<String> {
    if let Some(m) = u["_meta"]["gemini-cli"]["mcp"].as_object() {
        let srv = m.get("server_name").and_then(Value::as_str).unwrap_or("").trim();
        let tool = m.get("tool_name").and_then(Value::as_str).unwrap_or("").trim();
        if !srv.is_empty() && !tool.is_empty() {
            return Some(format!("mcp__{srv}__{tool}"));
        }
        if !tool.is_empty() {
            if matches!(tool, "listar_aportes" | "leer_aporte" | "consultar_main" | "entregar_hallazgo") {
                return Some(format!("mcp__sala__{tool}"));
            }
            return Some(format!("mcp__{tool}"));
        }
    }

    if matches!(u["kind"].as_str(), Some("edit" | "delete" | "move"))
        || u["rawInput"].get("CommandLine").is_some()
        || u["rawInput"].get("command").is_some()
    {
        return None;
    }
    let t = titulo.trim();
    if t.starts_with("mcp__") {
        return Some(t.to_owned());
    }
    let bajo = t.to_lowercase();
    let crudo = if bajo.starts_with("run mcp tool ") {
        Some(t["run mcp tool ".len()..].trim())
    } else if bajo.starts_with("mcp tool ") {
        Some(t["mcp tool ".len()..].trim())
    } else if bajo.starts_with("mcp(") && t.ends_with(')') {
        Some(t[4..t.len() - 1].trim())
    } else if matches!(
        t,
        "sala/listar_aportes"
            | "sala/leer_aporte"
            | "sala/consultar_main"
            | "sala/entregar_hallazgo"
    ) {
        Some(t)
    } else {
        None
    }?;
    if crudo.is_empty() {
        return None;
    }
    if let Some((srv, tool)) = crudo.split_once('/') {
        let s = srv.trim();
        let tl = tool.trim();
        if !s.is_empty() && !tl.is_empty() {
            return Some(format!("mcp__{s}__{tl}"));
        }
    }
    if matches!(
        crudo,
        "listar_aportes" | "leer_aporte" | "consultar_main" | "entregar_hallazgo"
    ) {
        return Some(format!("mcp__sala__{crudo}"));
    }
    Some(format!("mcp__{crudo}"))
}

fn nombre_herramienta(u: &Value, kind: &str, titulo: &str) -> String {
    let t = titulo.trim();
    let bajo = t.to_lowercase();
    if let Some(mcp_nom) = normalizar_nombre_mcp_acp(u, t) {
        return mcp_nom;
    }
    if bajo == "run update_steps" || bajo == "update_steps" {
        return "update_steps".into();
    }
    if bajo.starts_with("run invoke_subagent") || bajo == "invoke_subagent" {
        return "Agent".into();
    }
    if bajo.starts_with("run ask_question") || bajo == "ask_question" {
        return "AskUserQuestion".into();
    }
    if bajo.contains("generate_image") || bajo.contains("image-generator") {
        return "ImageGen".into();
    }
    match kind {
        "execute" => "Bash",
        "edit" => "Edit",
        "delete" => "Edit",
        "move" => "Bash",
        "read" => "Read",
        "search" => "Grep",
        "fetch" => "WebFetch",
        "think" => "Pensar",
        _ => return if t.is_empty() { "Herramienta".into() } else { t.chars().take(40).collect() },
    }
    .into()
}

fn entrada_herramienta(u: &Value) -> Value {
    let titulo = u["title"].as_str().unwrap_or("");
    let mcp_norm = normalizar_nombre_mcp_acp(u, titulo);
    let mut rutas: Vec<String> = Vec::new();
    if let Some(locs) = u["locations"].as_array() {
        for loc in locs {
            if let Some(p) = loc["path"].as_str().filter(|s| !s.trim().is_empty()) {
                rutas.push(p.to_owned());
            }
        }
    }
    if let Some(conts) = u["content"].as_array() {
        for c in conts {
            if let Some(p) = c["path"].as_str().filter(|s| !s.trim().is_empty()) {
                if !rutas.iter().any(|x| x == p) {
                    rutas.push(p.to_owned());
                }
            }
        }
    }
    let mut e = json!({ "description": titulo });
    if mcp_norm.is_none() {
        match u["kind"].as_str().unwrap_or("") {
            "execute" | "move" => e["command"] = json!(titulo),
            "search" => e["pattern"] = json!(titulo),
            "fetch" => e["url"] = json!(titulo),
            _ => {}
        }
    }
    if let Some(r) = rutas.first() {
        e["file_path"] = json!(r);
    }
    if !rutas.is_empty() {
        e["paths"] = json!(rutas);
    } else if mcp_norm.is_none() && u["_meta"]["gemini-cli"]["mcp"].is_null() && !titulo.starts_with("mcp__") {
        e["__acp_sin_ubicacion"] = json!(true);
    }
    if let Some(m) = u["_meta"]["gemini-cli"]["mcp"].as_object() {
        e["servidor"] = json!(m.get("server_name"));
    } else if let Some(ref nom) = mcp_norm {
        let partes: Vec<&str> = nom.split("__").collect();
        if partes.len() >= 3 && partes[0] == "mcp" {
            e["servidor"] = json!(partes[1]);
        }
    }
    e
}

pub fn parche(viejo: &str, nuevo: &str) -> Value {
    let a: Vec<&str> = viejo.lines().collect();
    let b: Vec<&str> = nuevo.lines().collect();
    let mut i = 0;
    while i < a.len() && i < b.len() && a[i] == b[i] {
        i += 1;
    }
    let mut j = 0;
    while j < a.len() - i && j < b.len() - i && a[a.len() - 1 - j] == b[b.len() - 1 - j] {
        j += 1;
    }
    let ctx = i.saturating_sub(2);
    let mut lineas: Vec<String> = a[ctx..i].iter().map(|l| format!(" {l}")).collect();
    lineas.extend(a[i..a.len() - j].iter().map(|l| format!("-{l}")));
    lineas.extend(b[i..b.len() - j].iter().map(|l| format!("+{l}")));
    lineas.extend(a[a.len() - j..(a.len() - j + j.min(2))].iter().map(|l| format!(" {l}")));
    json!([{ "oldStart": ctx + 1, "newStart": ctx + 1, "lines": lineas }])
}

fn resultado(u: &Value) -> (String, Option<Value>, Vec<Imagen>) {
    let mut texto = Vec::new();
    let mut detalle = None;
    let mut imagenes = Vec::new();
    for c in u["content"].as_array().cloned().unwrap_or_default() {
        match c["type"].as_str().unwrap_or("") {
            "content" => {
                let inner = &c["content"];
                if let Some(t) = inner["text"].as_str() {
                    texto.push(t.to_owned());
                } else if inner["type"] == "image" {
                    if let (Some(mime), Some(datos)) = (inner["mimeType"].as_str(), inner["data"].as_str()) {
                        if imagenes.len() < 8 && super::contenido::mime_imagen_seguro(mime) && super::contenido::base64_seguro(datos) {
                            imagenes.push(Imagen { mime: mime.to_owned(), datos: datos.to_owned() });
                        }
                    }
                }
            }
            "image" => {
                if let (Some(mime), Some(datos)) = (c["mimeType"].as_str(), c["data"].as_str()) {
                    if imagenes.len() < 8 && super::contenido::mime_imagen_seguro(mime) && super::contenido::base64_seguro(datos) {
                        imagenes.push(Imagen { mime: mime.to_owned(), datos: datos.to_owned() });
                    }
                }
            }
            "diff" => {
                texto.push(c["path"].as_str().unwrap_or("").to_owned());
                detalle = Some(json!({ "structuredPatch": parche(c["oldText"].as_str().unwrap_or(""), c["newText"].as_str().unwrap_or("")) }));
            }
            _ => {}
        }
    }
    (super::contenido::recortar(&texto.join("\n"), 20_000), detalle, imagenes)
}

fn mcp_acp(mcp: Option<Value>) -> Value {
    let mut out = Vec::new();
    if let Some(Value::Object(m)) = mcp {
        for (nombre, s) in m {
            if let Some(url) = s["url"].as_str() {
                out.push(json!({ "type": "http", "name": nombre, "url": url, "headers": [], "timeout": 86_400_000 }));
                continue;
            }
            let env: Vec<Value> = s["env"].as_object().map(|e| e.iter().map(|(k, v)| json!({ "name": k, "value": v.as_str().unwrap_or("") })).collect()).unwrap_or_default();
            out.push(json!({ "name": nombre, "command": s["command"], "args": s["args"].as_array().cloned().unwrap_or_default(), "env": env, "timeout": 86_400_000 }));
        }
    }
    Value::Array(out)
}

fn harness() -> Option<(std::path::PathBuf, Vec<&'static str>)> {
    if let Some(a) = sistema::ruta_bin("agy") {
        return Some((a, vec!["acp"]));
    }

    sistema::ruta_bin("gemini").map(|g| (g, vec!["--acp", "--skip-trust"]))
}
pub fn es_antigravity() -> bool {
    sistema::ruta_bin("agy").is_some()
}

fn modo_disponible(modo: &str, disponibles: &Value) -> Option<String> {
    let ids: Vec<String> = disponibles.as_array()?.iter().filter_map(|m| m["id"].as_str().map(str::to_owned)).collect();
    let candidatos: &[&str] = match modo {
        "plan" => &["plan"],
        "auto" => &["auto", "accept-edits", "autoEdit"],
        "acceptEdits" => &["accept-edits", "acceptEdits", "autoEdit", "auto_edit", "auto-edit"],
        "dontAsk" => &["auto", "yolo"],
        "bypassPermissions" => &["yolo", "bypass"],
        _ => &["default", "ask", "normal"],
    };
    candidatos.iter().find_map(|c| ids.iter().find(|i| i.eq_ignore_ascii_case(c)).cloned())
}

fn arrancar<F>(
    cwd: &str,
    extra: &[String],
    env_extra: &[(String, String)],
    arranque_sala: Option<(&str, Arc<ControlSala>)>,
    harness: (std::path::PathBuf, Vec<&'static str>),
    lanzar: Option<super::LanzarAcp>,
    al_mensaje: F,
    al_morir: impl FnOnce(Option<i32>, Option<String>) + Send + 'static,
) -> Result<(Arc<Acp>, oneshot::Sender<()>, Option<u32>), String>
where
    F: Fn(Value) + Send + Sync + 'static,
{
    let sala_id_sandbox = arranque_sala.as_ref().map(|(sid, _)| *sid);
    let reserva = sala_id_sandbox.map(super::salas::ReservaAgenteSala::tomar).transpose()?;
    if arranque_sala.is_some() && lanzar.is_some() {
        return Err("Gemini de sala sólo se ejecuta en la app".into());
    }
    let (bin, base) = harness;
    let mut cmd = if let Some(sid) = sala_id_sandbox {
        let gh = super::salas::preparar_gemini_home_aislado(sid)?;
        let es_agy = base.first().copied() == Some("acp");
        let perfil = if es_agy {
            super::salas::perfil_antigravity_sala(sid, &bin)?
        } else {
            super::salas::construir_perfil_seatbelt_sala(sid, None)?
        };

        let extra_limpio: Vec<&String> = extra.iter().filter(|a| a.as_str() != "--sandbox").collect();
        let mut c = Command::new("/usr/bin/sandbox-exec");
        c.args(["-p", &perfil]).arg(bin).args(base);
        if es_agy {
            let home_canon = std::fs::canonicalize(sistema::home()).unwrap_or_else(|_| sistema::home());
            let gh_canon = std::fs::canonicalize(&gh).unwrap_or_else(|_| gh.clone());
            let rel_gemini = gh_canon
                .strip_prefix(&home_canon)
                .or_else(|_| gh.strip_prefix(sistema::home()))
                .map(|rel| format!("{}/.gemini", rel.to_string_lossy()))
                .unwrap_or_else(|_| ".gemini".to_owned());
            c.arg(format!("--gemini-dir={rel_gemini}"))
                .arg("--app-data-dir=agy_data")
                .arg("--include-default-customizations=false");
        }
        c.args(extra_limpio)
            .env_clear()
            .envs(super::salas::entorno_limpio_sandbox("gemini"));
        if !es_agy {
            c.env("GEMINI_CLI_HOME", &gh);
        }
        c
    } else {
        let mut c = Command::new(bin);
        c.args(base)
            .args(extra)
            .env_clear()
            .envs(sistema::entorno());
        c
    };
    if lanzar.is_some() {
        cmd.env_remove("GESTOR_HILO_TOKEN");
    }
    let pend: Pendientes = Arc::default();
    let despachar_linea = {
        let pend = pend.clone();
        move |linea: String| {
            let Ok(o) = serde_json::from_str::<Value>(&linea) else { return };
            if o.get("method").is_none() && o.get("id").is_some() {
                if let Some(tx) = o["id"].as_u64().and_then(|id| pend.lock().unwrap().remove(&id)) {
                    let r = match o.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("error de Gemini").to_owned()),
                        None => Ok(o["result"].clone()),
                    };
                    let _ = tx.send(r);
                }
            } else {
                al_mensaje(o);
            }
        }
    };
    if let (Some(reserva), Some((_, control))) = (reserva, arranque_sala) {
        cmd.current_dir(cwd)
            .envs(env_extra.iter().filter(|(nombre, _)| nombre == "GESTOR_HILO").cloned());
        let proceso = ProcesoSala::arrancar(&mut cmd, reserva, control)?;
        return Ok(arrancar_acp_sala(proceso, pend, despachar_linea, al_morir));
    }
    cmd.current_dir(cwd)
        .envs(env_extra.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut hijo = match lanzar {
        Some(f) => f(&mut cmd)?,
        None => cmd.spawn().map_err(|e| format!("No se pudo arrancar Gemini: {e}"))?,
    };
    drop(cmd);
    let pid = hijo.id();
    let mut stdin = hijo.stdin.take().unwrap();
    let stdout = hijo.stdout.take().unwrap();
    let mut stderr = hijo.stderr.take().unwrap();
    let cola_err = Arc::new(Mutex::new(String::new()));
    let err2 = cola_err.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut c = err2.lock().unwrap();
            c.push_str(&String::from_utf8_lossy(&buf[..n]));
            if c.len() > 4000 {
                let corte = c.len() - 2500;
                let corte = (corte..c.len()).find(|i| c.is_char_boundary(*i)).unwrap_or(0);
                c.replace_range(..corte, "");
            }
        }
    });
    let (tx, mut rx) = mpsc::channel::<String>(128);
    tokio::spawn(async move {
        while let Some(l) = rx.recv().await {
            if stdin.write_all(l.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let acp = Arc::new(Acp { tx, pend: pend.clone(), sig: AtomicU64::new(0), cerrado: AtomicBool::new(false), es_sala: false });
    let conexion = acp.clone();
    let (cortar, cortado) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut lineas = BufReader::new(stdout).lines();
        let leer = async {
            while let Ok(Some(l)) = lineas.next_line().await {
                despachar_linea(l);
            }
        };
        let mut leer = std::pin::pin!(leer);
        let (fue_cortado, salida) = tokio::select! {
            _ = leer.as_mut() => (false, None),
            _ = cortado => (true, None),
            salida = hijo.wait() => (false, salida.ok()),
        };
        conexion.cerrado.store(true, Ordering::Release);

        if let Some(p) = pid {
            let _ = super::confinamiento::killpg_grupo(p, libc::SIGKILL);
        }
        if salida.is_some() {
            let _ = tokio::time::timeout(Duration::from_millis(250), leer.as_mut()).await;
        }
        let codigo = match salida {
            Some(s) => s.code(),
            None => {
                let _ = hijo.kill().await;
                hijo.wait().await.ok().and_then(|s| s.code())
            }
        };
        tokio::time::sleep(Duration::from_millis(80)).await;
        let detalle = {
            let c = cola_err.lock().unwrap();
            let t = c.trim();
            (!fue_cortado && !t.is_empty()).then(|| t.to_owned())
        };
        for (_, t) in pend.lock().unwrap().drain() {
            let _ = t.send(Err(detalle.clone().unwrap_or_else(|| "Gemini se cerró".into())));
        }
        al_morir(codigo, detalle);
    });
    Ok((acp, cortar, pid))
}

fn arrancar_acp_sala(
    proceso: ProcesoSala,
    pend: Pendientes,
    despachar_linea: impl Fn(String) + Send + 'static,
    al_morir: impl FnOnce(Option<i32>, Option<String>) + Send + 'static,
) -> (Arc<Acp>, oneshot::Sender<()>, Option<u32>) {
    let pid = proceso.pid();
    let (tx, rx) = mpsc::channel(128);
    let (cortar, cortado) = oneshot::channel();
    let acp = Arc::new(Acp { tx, pend: pend.clone(), sig: AtomicU64::new(0), cerrado: AtomicBool::new(false), es_sala: true });
    let conexion = acp.clone();
    tokio::spawn(proceso.vigilar(
        cortado, rx,
        move |linea| {
            despachar_linea(linea);
            std::future::ready(())
        },
        move |codigo, detalle| {
            conexion.cerrado.store(true, Ordering::Release);
            al_morir(codigo, detalle.clone());
            for (_, t) in pend.lock().unwrap().drain() {
                let _ = t.send(Err(detalle.clone().unwrap_or_else(|| "Gemini de sala se cerró".into())));
            }
        },
    ));
    (acp, cortar, Some(pid))
}

const PLAZO_SALUDO_ACP: Duration = Duration::from_secs(60);
const PLAZO_REANUDAR_ACP: Duration = Duration::from_secs(60);
const PLAZO_SESION_ACP: Duration = Duration::from_secs(120);
const PLAZO_AJUSTE_ACP: Duration = Duration::from_secs(20);

pub(super) fn plazo_inicio_acp(reanudar: bool) -> Duration {
    PLAZO_SALUDO_ACP + PLAZO_SESION_ACP + PLAZO_AJUSTE_ACP * 4
        + if reanudar { PLAZO_REANUDAR_ACP } else { Duration::ZERO }
}

async fn saludar(acp: &Acp) -> Result<Value, String> {
    acp.pedir(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
                "elicitation": {}
            },
            "clientInfo": { "name": "indeev-code", "title": "indeev-code", "version": env!("CARGO_PKG_VERSION") }
        }),
        Some(PLAZO_SALUDO_ACP),
    )
    .await
    .map_err(|e| format!("Gemini no respondió al saludo: {e}"))
}

fn separar_modelo_agy(id: &str) -> (String, Option<String>) {
    let s = id.trim();
    if s.starts_with("gemini-pro-orchestrator") {
        return (s.to_owned(), None);
    }
    for suf in ["xhigh", "high", "medium", "low", "max"] {
        if let Some(base) = s.strip_suffix(&format!("-{suf}")) {
            if !base.is_empty() {
                return (base.to_owned(), Some(suf.to_owned()));
            }
        }
    }
    (s.to_owned(), None)
}

async fn aplicar_modelo_esfuerzo_agy(acp: &Acp, sesion: &str, modelo: Option<&str>, esfuerzo: Option<&str>) -> Option<String> {
    let mut aplicado = None;
    let mut esf_impl = None;
    if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
        let (base, esf_de_id) = separar_modelo_agy(m);
        esf_impl = esf_de_id;
        if acp
            .pedir("session/set_config_option", json!({ "sessionId": sesion, "configId": "model", "value": base }), Some(PLAZO_AJUSTE_ACP))
            .await
            .is_ok()
        {
            aplicado = Some(base);
        } else if acp
            .pedir("session/set_model", json!({ "sessionId": sesion, "modelId": m }), Some(PLAZO_AJUSTE_ACP))
            .await
            .is_ok()
        {
            aplicado = Some(m.to_owned());
        }
    }
    let esf_final = esfuerzo.filter(|e| !e.is_empty() && *e != "auto").or(esf_impl.as_deref());
    if let Some(e) = esf_final {
        let _ = acp
            .pedir("session/set_config_option", json!({ "sessionId": sesion, "configId": "thought_level", "value": e }), Some(PLAZO_AJUSTE_ACP))
            .await;
    }
    aplicado
}

fn falta_sesion(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("api key") || e.contains("authentication") || e.contains("auth") || e.contains("login") || e.contains("credential")
}

impl Gemini {
    #[allow(clippy::too_many_arguments)]
    pub async fn iniciar(
        self: &Arc<Self>,
        app: &EmisorEventos,
        hilo: String,
        cwd: String,
        reanudar: Option<String>,
        bifurcar: bool,
        modelo: Option<String>,
        esfuerzo: Option<String>,
        modo: String,
        instrucciones: Option<String>,
        mcp: Option<Value>,
        env_extra: Vec<(String, String)>,
        add_dirs: Vec<String>,
        agente: Option<String>,
        sandbox: bool,
        sala_id_sandbox: Option<String>,
    ) -> Result<u64, String> {
        self.iniciar_en(app, hilo, cwd, reanudar, bifurcar, modelo, esfuerzo, modo, instrucciones,
            mcp, env_extra, add_dirs, agente, sandbox, sala_id_sandbox, None, None).await.map(|s| s.gen)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn iniciar_en(
        self: &Arc<Self>,
        app: &EmisorEventos,
        hilo: String,
        cwd: String,
        reanudar: Option<String>,
        bifurcar: bool,
        modelo: Option<String>,
        esfuerzo: Option<String>,
        modo: String,
        instrucciones: Option<String>,
        mcp: Option<Value>,
        env_extra: Vec<(String, String)>,
        add_dirs: Vec<String>,
        agente: Option<String>,
        sandbox: bool,
        sala_id_sandbox: Option<String>,
        binario_agy: Option<std::path::PathBuf>,
        lanzar: Option<super::LanzarAcp>,
    ) -> Result<super::SesionAcpIniciada, String> {
        if self.hilos.lock().unwrap().contains_key(&hilo) {
            return Err("Este hilo ya tiene una sesión activa".into());
        }
        let control_sala = sala_id_sandbox.as_ref().map(|_| self.salas.registrar());
        let sala_ws = match &sala_id_sandbox {
            Some(sid) => Some(super::salas::dir_workspace_sala(sid)?),
            None => None,
        };
        let cwd = sala_ws.as_ref().map_or(cwd, |ws| ws.to_string_lossy().into_owned());
        let gen = self.gen.fetch_add(1, Ordering::Relaxed) + 2_000_000;
        let elegido = binario_agy.map(|ruta| (ruta, vec!["acp"])).or_else(harness)
            .ok_or("No encontré Antigravity CLI ni Gemini CLI en este Mac. Instálalo desde Ajustes › Proveedores.")?;
        let agy = elegido.1.first().copied() == Some("acp");
        let alojado = lanzar.is_some();
        let instr_limpia = instrucciones.filter(|i| !i.is_empty());
        let estado = Arc::new(Mutex::new(Estado {
            alojado,
            cargando: reanudar.is_some() && !bifurcar,
            modelo: modelo.clone().filter(|m| !m.is_empty()),
            esfuerzo: esfuerzo.clone().filter(|e| !e.is_empty()),
            modo: modo.clone(),

            instrucciones: if agy { None } else { instr_limpia.clone() },
            sala_ws,
            ..Default::default()
        }));
        let mut extra: Vec<String> = Vec::new();
        if agy {
            if modo == "bypassPermissions" {
                extra.push("--dangerously-skip-permissions".into());
            }
            for d in &add_dirs {
                let d = d.trim();
                if !d.is_empty() {
                    extra.extend(["--add-dir".into(), d.to_owned()]);
                }
            }
            if let Some(ag) = agente.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                extra.extend(["--agent".into(), ag]);
            }
            if sandbox {
                extra.push("--sandbox".into());
            }
        } else {
            extra.extend(["--approval-mode".to_string(), modo_cli(&modo).to_string()]);
            if let Some(m) = modelo.as_ref().filter(|m| !m.is_empty() && *m != "auto") {
                extra.extend(["--model".into(), m.clone()]);
            }
            for d in &add_dirs {
                let d = d.trim();
                if !d.is_empty() {
                    extra.extend(["--include-directories".into(), d.to_owned()]);
                }
            }
            if sandbox {
                extra.push("--sandbox".into());
            }
        }

        let celda: Arc<Mutex<Option<Arc<Acp>>>> = Arc::default();
        let (app_m, hilo_m, est_m, celda_m) = (app.clone(), hilo.clone(), estado.clone(), celda.clone());
        let (app_x, hilo_x, yo) = (app.clone(), hilo.clone(), self.clone());
        let est_x = estado.clone();
        let control_fin = control_sala.clone();
        let (acp, cortar, pid) = arrancar(
            &cwd,
            &extra,
            &zeroize::Zeroizing::new(env_extra),
            sala_id_sandbox.as_deref().zip(control_sala.clone()),
            elegido,
            lanzar,
            move |o| {
                if !est_m.lock().unwrap().sala_terminada {
                    despachar(&app_m, &hilo_m, gen, &est_m, &celda_m, o);
                }
            },
            move |codigo, detalle| {
                if yo.terminar_sesion(&hilo_x, gen, &est_x, control_fin.as_deref()) {
                    let _ = app_x.emit("hilo", Envio { hilo: hilo_x, gen, ev: Evento::Terminado { codigo, detalle } });
                }
            },
        )?;
        *celda.lock().unwrap() = Some(acp.clone());
        let saludo = saludar(&acp).await?;
        let puede_cargar = saludo["agentCapabilities"]["loadSession"] == true;
        if alojado && reanudar.is_some() && !bifurcar && !puede_cargar {
            return Err("El agente no admite loadSession".into());
        }
        let servidores = mcp_acp(mcp);
        let meta_sys = if agy {
            instr_limpia.as_ref().map(|s| json!({ "antigravity": { "systemPrompt": { "append": s } } }))
        } else {
            None
        };
        let r = match &reanudar {
            Some(id) => {
                let mut params = json!({ "sessionId": id, "cwd": cwd, "mcpServers": servidores });
                if let Some(m) = &meta_sys {
                    params["_meta"] = m.clone();
                }
                let res = if agy && bifurcar {
                    acp.pedir("session/fork", params, Some(PLAZO_REANUDAR_ACP)).await
                } else if agy {
                    match acp.pedir("session/resume", params.clone(), Some(PLAZO_REANUDAR_ACP)).await {
                        Ok(r) => Ok(r),
                        Err(_) => acp.pedir("session/load", params, Some(PLAZO_SESION_ACP)).await,
                    }
                } else {
                    acp.pedir("session/load", params, Some(PLAZO_SESION_ACP)).await
                };
                res.and_then(|mut r| {
                    if agy && bifurcar {
                        let nueva = r["sessionId"].as_str().filter(|s| !s.trim().is_empty())
                            .ok_or("Antigravity no devolvió una sesión nueva al bifurcar")?;
                        if nueva == id {
                            return Err("Antigravity devolvió la sesión padre al bifurcar".into());
                        }
                    } else if r["sessionId"].as_str().is_none() {
                        r["sessionId"] = json!(id);
                    }
                    Ok(r)
                })
            }
            None => {
                let mut params = json!({ "cwd": cwd, "mcpServers": servidores });
                if let Some(m) = &meta_sys {
                    params["_meta"] = m.clone();
                }
                acp.pedir("session/new", params, Some(PLAZO_SESION_ACP)).await
            }
        }
        .map_err(|e| if falta_sesion(&e) { format!("Google no tiene sesión iniciada. Entra con tu cuenta de Google en Ajustes › Proveedores. ({e})") } else { e })?;
        if reanudar.is_some() && !bifurcar {
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
        {
            let mut e = estado.lock().unwrap();
            e.cargando = false;
            e.modos_disponibles = r["modes"]["availableModes"].clone();
        }
        let sesion = r["sessionId"].as_str().ok_or("El agente de Google no devolvió la sesión")?.to_owned();
        let mut modelo_actual = r["models"]["currentModelId"]
            .as_str()
            .map(|m| separar_modelo_agy(m).0)
            .or_else(|| {
                r["configOptions"]
                    .as_array()?
                    .iter()
                    .find(|c| c["id"] == "model")?["currentValue"]
                    .as_str()
                    .map(str::to_owned)
            });
        if agy {
            let plan = r["_meta"]["antigravity"]["tier"]["name"].as_str().map(str::to_owned);
            let modelos = catalogo_limpio_desde_acp(&r);
            {
                let mut info = AGY_INFO.lock().unwrap();
                if plan.is_some() {
                    info.0 = plan.clone();
                }
                if modelo_actual.is_some() {
                    info.1 = modelo_actual.clone();
                }
            }
            if !modelos.is_empty() || plan.is_some() {
                let _ = app.emit("gemini_catalogo", json!({ "plan": plan, "default": modelo_actual, "modelos": modelos }));
            }
            if let Some(md) = modo_disponible(&modo, &r["modes"]["availableModes"]) {
                let _ = acp.pedir("session/set_mode", json!({ "sessionId": sesion, "modeId": md }), Some(PLAZO_AJUSTE_ACP)).await;
            }
            if let Some(m_ap) = aplicar_modelo_esfuerzo_agy(&acp, &sesion, modelo.as_deref(), esfuerzo.as_deref()).await {
                modelo_actual = Some(m_ap);
            }
        }
        let instalar = || {
            let mut hilos = self.hilos.lock().unwrap();
            if acp.cerrado.load(Ordering::Acquire) || (acp.es_sala && hilos.contains_key(&hilo)) {
                return Err("Gemini se cerró al abrir el hilo".into());
            }
            let es_sala = acp.es_sala;
            hilos.insert(hilo.clone(), HiloG {
                gen, pid, antigravity: agy, sesion: sesion.clone(), acp, estado, cortar: Some(cortar),
            });
            let _orden_sala = es_sala.then_some(hilos);
            let _ = app.emit("hilo", Envio { hilo, gen, ev: Evento::Iniciado { session_id: sesion.clone(), modelo: modelo_actual, cwd: Some(cwd) } });
            Ok(super::SesionAcpIniciada { gen, sesion, puede_cargar })
        };
        match control_sala {
            Some(control) => control.publicar(instalar),
            None => instalar(),
        }
    }

    fn terminar_sesion(&self, hilo: &str, gen: u64, estado: &Mutex<Estado>, control: Option<&ControlSala>) -> bool {
        if control.is_some() {
            estado.lock().unwrap().sala_terminada = true;
        }
        let retirado = {
            let mut hilos = self.hilos.lock().unwrap();
            hilos.get(hilo).is_some_and(|h| h.gen == gen) && hilos.remove(hilo).is_some()
        };
        control.map_or(retirado, ControlSala::publicado)
    }

    pub(crate) fn pid_hilo(&self,hilo:&str)->Option<u32> {
        self.hilos.lock().unwrap_or_else(|e|e.into_inner()).get(hilo)?.pid
    }

    pub fn activo(&self, hilo: &str) -> bool {
        self.hilos.lock().unwrap().contains_key(hilo)
    }

    pub async fn configurar(
        &self,
        app: &EmisorEventos,
        hilo: &str,
        modelo: Option<String>,
        esfuerzo: Option<String>,
        modo: Option<String>,
    ) -> Result<(), String> {
        let (acp, sesion, estado, gen) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            (h.acp.clone(), h.sesion.clone(), h.estado.clone(), h.gen)
        };
        let (cambio_modelo, cambio_esfuerzo, cambio_modo, modos_disp) = {
            let mut e = estado.lock().unwrap();
            let m = modelo.filter(|m| !m.is_empty() && Some(m) != e.modelo.as_ref());
            if let Some(m) = &m {
                e.modelo = Some(m.clone());
            }
            let esf = esfuerzo.filter(|x| !x.is_empty() && Some(x) != e.esfuerzo.as_ref());
            if let Some(esf) = &esf {
                e.esfuerzo = Some(esf.clone());
            }
            let md = if e.sala_ws.is_some() {
                None
            } else {
                modo.filter(|md| !md.is_empty() && *md != e.modo)
            };
            if let Some(md) = &md {
                e.modo = md.clone();
            }
            (m, esf, md, e.modos_disponibles.clone())
        };
        if cambio_modelo.is_some() || cambio_esfuerzo.is_some() {
            if es_antigravity() {
                if let Some(m_ap) = aplicar_modelo_esfuerzo_agy(&acp, &sesion, cambio_modelo.as_deref(), cambio_esfuerzo.as_deref()).await {
                    let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev: Evento::Modelo { modelo: m_ap } });
                }
            } else if let Some(m) = cambio_modelo {
                if acp.pedir("session/set_model", json!({ "sessionId": sesion, "modelId": m }), Some(Duration::from_secs(20))).await.is_ok() {
                    let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev: Evento::Modelo { modelo: m } });
                }
            }
        }
        if let Some(md) = cambio_modo {
            let mode_id = modo_disponible(&md, &modos_disp).unwrap_or_else(|| {
                if es_antigravity() && md == "acceptEdits" {
                    "accept-edits".into()
                } else {
                    modo_acp(&md).into()
                }
            });
            let _ = acp.pedir("session/set_mode", json!({ "sessionId": sesion, "modeId": mode_id }), Some(Duration::from_secs(20))).await;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enviar(self: &Arc<Self>, app: &EmisorEventos, hilo: &str, texto: &str, imagenes: &[Imagen], modelo: Option<String>, esfuerzo: Option<String>, modo: Option<String>) -> Result<(), String> {
        let (acp, sesion, estado, gen, antigravity) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            (h.acp.clone(), h.sesion.clone(), h.estado.clone(), h.gen, h.antigravity)
        };

        let (cambio_modelo, cambio_esfuerzo, cambio_modo, modos_disp, previas) = {
            let mut e = estado.lock().unwrap();
            let m = modelo.filter(|m| !m.is_empty() && Some(m) != e.modelo.as_ref());
            if let Some(m) = &m {
                e.modelo = Some(m.clone());
            }
            let esf = esfuerzo.filter(|x| !x.is_empty() && Some(x) != e.esfuerzo.as_ref());
            if let Some(esf) = &esf {
                e.esfuerzo = Some(esf.clone());
            }
            let md = if e.sala_ws.is_some() {
                None
            } else {
                modo.filter(|md| *md != e.modo)
            };
            if let Some(md) = &md {
                e.modo = md.clone();
            }
            (m, esf, md, e.modos_disponibles.clone(), e.instrucciones.take())
        };
        if cambio_modelo.is_some() || cambio_esfuerzo.is_some() {
            if es_antigravity() {
                if let Some(m_ap) = aplicar_modelo_esfuerzo_agy(&acp, &sesion, cambio_modelo.as_deref(), cambio_esfuerzo.as_deref()).await {
                    let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev: Evento::Modelo { modelo: m_ap } });
                }
            } else if let Some(m) = cambio_modelo {
                if acp.pedir("session/set_model", json!({ "sessionId": sesion, "modelId": m }), Some(Duration::from_secs(20))).await.is_ok() {
                    let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev: Evento::Modelo { modelo: m } });
                }
            }
        }
        if let Some(md) = cambio_modo {
            let mode_id = modo_disponible(&md, &modos_disp).unwrap_or_else(|| {
                if es_antigravity() && md == "acceptEdits" {
                    "accept-edits".into()
                } else {
                    modo_acp(&md).into()
                }
            });
            let _ = acp.pedir("session/set_mode", json!({ "sessionId": sesion, "modeId": mode_id }), Some(Duration::from_secs(20))).await;
        }
        let texto = match previas {
            Some(i) => format!("{i}\n\n{texto}"),
            None => texto.to_owned(),
        };
        let mut prompt = vec![json!({ "type": "text", "text": texto })];
        for i in imagenes {
            prompt.push(json!({ "type": "image", "mimeType": i.mime, "data": i.datos }));
        }
        if !Self::lanzar_prompt(app.clone(), hilo.to_owned(), gen, acp, sesion, estado, prompt, antigravity, false) {
            return Err("Gemini de sala se cerró".into());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lanzar_prompt(
        app: EmisorEventos,
        hilo: String,
        gen: u64,
        acp: Arc<Acp>,
        sesion: String,
        estado: Arc<Mutex<Estado>>,
        prompt: Vec<Value>,
        antigravity: bool,
        requiere_turno: bool,
    ) -> bool {
        {
            let mut e = estado.lock().unwrap();
            if e.sala_terminada {
                return false;
            }
            if e.prompts_vivos == 0 {
                if requiere_turno {
                    return false;
                }
                e.inicio_turno = Some(std::time::Instant::now());
                e.tok_in_acum = 0;
                e.tok_out_acum = 0;
                e.tok_cache_read_acum = 0;
                e.cache_read_incompleto = false;
                e.tok_cache_write_acum = 0;
                e.vio_tok = false;

                e.bloque_texto = Default::default();
            }
            e.prompts_vivos += 1;
        }
        tokio::spawn(async move {
            let r = acp.pedir("session/prompt", json!({ "sessionId": sesion, "prompt": prompt }), None).await;
            let ev_final = {
                let mut e = estado.lock().unwrap();
                let uso = r.as_ref().ok().map(|v| &v["usage"]);
                let lectura_cache = uso.and_then(|u| {
                    u["cachedReadTokens"]
                        .as_u64()
                        .or_else(|| u["cachedContentTokenCount"].as_u64())
                        .or_else(|| u["cachedInputTokens"].as_u64())
                        .or_else(|| u["cache_read_input_tokens"].as_u64())
                });
                e.cache_read_incompleto |= lectura_cache.is_none();
                if let Some(u) = uso {
                    let cr = lectura_cache.unwrap_or(0);
                    let cw = u["cachedWriteTokens"]
                        .as_u64()
                        .or_else(|| u["cacheCreationInputTokens"].as_u64())
                        .or_else(|| u["cache_creation_input_tokens"].as_u64())
                        .unwrap_or(0);
                    if let Some(ti) = u["inputTokens"]
                        .as_u64()
                        .or_else(|| u["promptTokenCount"].as_u64())
                        .or_else(|| u["input_tokens"].as_u64())
                    {
                        e.tok_in_acum += ti.max(cr);
                        e.vio_tok = true;
                    }
                    if let Some(to) = u["outputTokens"]
                        .as_u64()
                        .or_else(|| u["candidatesTokenCount"].as_u64())
                        .or_else(|| u["output_tokens"].as_u64())
                    {
                        e.tok_out_acum += to;
                        e.vio_tok = true;
                    }
                    if cr > 0 {
                        e.tok_cache_read_acum += cr;
                        e.vio_tok = true;
                    }
                    if cw > 0 {
                        e.tok_cache_write_acum += cw;
                    }
                }
                e.prompts_vivos = e.prompts_vivos.saturating_sub(1);
                if e.prompts_vivos > 0 {
                    None
                } else {
                    let dur = e.inicio_turno.take().map(|t| t.elapsed().as_millis() as u64);
                    let ti = e.vio_tok.then_some(e.tok_in_acum);
                    let to = e.vio_tok.then_some(e.tok_out_acum);

                    let cr = (e.tok_cache_read_acum > 0 || (antigravity && !e.cache_read_incompleto))
                        .then_some(e.tok_cache_read_acum);
                    let cw = (e.vio_tok && e.tok_cache_write_acum > 0).then_some(e.tok_cache_write_acum);
                    Some(match r {
                        Ok(r) => {
                            let parada = r["stopReason"].as_str().unwrap_or("end_turn");
                            let ok = parada == "end_turn" || parada == "max_tokens" || parada == "max_turn_requests";
                            Evento::Turno {
                                ok,
                                texto: None,
                                costo: None,
                                medicion: None,
                                duracion_ms: dur,
                                tokens_entrada: ti,
                                tokens_salida: to,
                                cache_read_tokens: cr,
                                cache_write_tokens: cw,
                                motivo: (!ok).then(||super::claude::motivo_cuota(parada)).flatten(),
                                error: (!ok).then(|| {
                                    if parada == "cancelled" {
                                        "Detenido".into()
                                    } else if parada == "refusal" {
                                        "El agente se negó a responder".into()
                                    } else {
                                        parada.to_owned()
                                    }
                                }),
                            }
                        }
                        Err(err) => Evento::Turno {
                            ok: false,
                            texto: None,
                            costo: None,
                            medicion: None,
                            duracion_ms: dur,
                            tokens_entrada: ti,
                            tokens_salida: to,
                            cache_read_tokens: cr,
                            cache_write_tokens: cw,
                            motivo: if err.to_ascii_lowercase().contains("individual quota reached") {
                                Some("cuota")
                            } else { super::claude::motivo_cuota(&err) },
                            error: Some(err),
                        },
                    })
                }
            };
            if let Some(ev) = ev_final {
                let orden_sala = acp.es_sala.then(|| estado.lock().unwrap());
                if orden_sala.as_ref().is_none_or(|estado| !estado.sala_terminada) {
                    let _ = app.emit("hilo", Envio { hilo, gen, ev });
                }
            }
        });
        true
    }

    pub fn guiar(&self, app: &EmisorEventos, hilo: &str, texto: &str, imagenes: &[Imagen]) -> Result<bool, String> {
        let (acp, sesion, estado, gen) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            if !h.antigravity {
                return Ok(false);
            }
            (h.acp.clone(), h.sesion.clone(), h.estado.clone(), h.gen)
        };
        let mut prompt = vec![json!({ "type": "text", "text": texto })];
        for i in imagenes {
            prompt.push(json!({ "type": "image", "mimeType": i.mime, "data": i.datos }));
        }
        Ok(Self::lanzar_prompt(app.clone(), hilo.to_owned(), gen, acp, sesion, estado, prompt, true, true))
    }

    pub async fn responder(&self, hilo: &str, rid: &str, d: Decision) -> Result<(), String> {
        let (acp, estado) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            (h.acp.clone(), h.estado.clone())
        };
        let (id, opciones, es_eli) = {
            let mut e = estado.lock().unwrap();
            if let (true, Some(n)) = (d.permitir, d.siempre.clone()) {
                e.siempre.insert(n);
            }
            let es_eli = e.elicitaciones.remove(rid);
            let (id, mut ops) = e.solicitudes.remove(rid).ok_or("Esa solicitud ya no está pendiente")?;
            if e.alojado {
                ops.retain(super::acp_universal::opcion_permiso_de_una_vez);
            }
            (id, ops, es_eli)
        };
        let payload = if es_eli {
            super::codex::respuesta_elicitacion(&d)
        } else {
            decision(&opciones, d.permitir, d.siempre.is_some())
        };
        acp.contestar(&id, payload).await;
        Ok(())
    }

    pub async fn interrumpir(&self, hilo: &str) -> Result<(), String> {
        let (acp, sesion, estado) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            (h.acp.clone(), h.sesion.clone(), h.estado.clone())
        };

        let pendientes: Vec<Value> = estado.lock().unwrap().solicitudes.drain().map(|(_, (id, _))| id).collect();
        for id in pendientes {
            acp.contestar(&id, json!({ "outcome": { "outcome": "cancelled" } })).await;
        }
        acp.avisar("session/cancel", json!({ "sessionId": sesion })).await;
        Ok(())
    }

    pub fn cerrar(&self, hilo: &str) {
        let retirado = self.hilos.lock().unwrap().remove(hilo);
        if let Some(mut h) = retirado {
            if h.acp.es_sala {
                h.acp.cerrado.store(true, Ordering::Release);
                h.estado.lock().unwrap().sala_terminada = true;
                let cortar = h.cortar.take();
                tauri::async_runtime::spawn(async move {
                    let cierre = h.acp.pedir("session/close", json!({ "sessionId": h.sesion }), None);
                    let _ = tokio::time::timeout(Duration::from_millis(250), cierre).await;
                    drop(cortar);
                });
            } else {
                let (acp, sesion, pid) = (h.acp.clone(), h.sesion.clone(), h.pid);
                tauri::async_runtime::spawn(async move {
                    let _ = acp.pedir("session/close", json!({ "sessionId": sesion }), Some(Duration::from_millis(250))).await;
                    if let Some(p) = pid {
                        sistema::matar_grupo_proceso(p, false);
                    }
                });
            }
        }
    }

    pub(super) fn descartar_alojado(&self, hilo: &str) {
        self.hilos.lock().unwrap().remove(hilo);
    }

    pub(super) async fn cerrar_alojado(&self, hilo: &str) {
        let h = self.hilos.lock().unwrap().remove(hilo);
        if let Some(h) = h {
            let _ = h.acp.pedir("session/close", json!({ "sessionId": h.sesion }), Some(Duration::from_millis(250))).await;
        }
    }

    pub fn cerrar_todo(&self) {
        self.salas.cerrar_todo(|| {
            let hilos: Vec<_> = self.hilos.lock().unwrap().drain().map(|(_, hilo)| hilo).collect();
            for h in hilos {
                if h.acp.es_sala {
                    h.acp.cerrado.store(true, Ordering::Release);
                    h.estado.lock().unwrap().sala_terminada = true;
                } else if let Some(pid) = h.pid {
                    sistema::matar_grupo_proceso(pid, true);
                }
            }
        });
    }
}

fn decision(opciones: &[Value], permitir: bool, siempre: bool) -> Value {
    let buscar = |kinds: &[&str]| opciones.iter().find(|o| kinds.contains(&o["kind"].as_str().unwrap_or(""))).and_then(|o| o["optionId"].as_str());
    let elegida = if !permitir {
        buscar(&["reject_once", "reject_always"])
    } else if siempre {
        buscar(&["allow_always"]).or_else(|| buscar(&["allow_once"]))
    } else {
        buscar(&["allow_once"]).or_else(|| buscar(&["allow_always"]))
    };
    match elegida {
        Some(id) => json!({ "outcome": { "outcome": "selected", "optionId": id } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

fn ocupacion_acp(u:&Value)->Option<Evento>{
    if u["sessionUpdate"]!="usage_update" {return None}
    let usados=u["used"].as_u64().or_else(||u["usedTokens"].as_u64())?;
    let ventana=u["size"].as_u64().or_else(||u["contextWindow"].as_u64()).filter(|w|*w>0)?;
    Some(Evento::Contexto{usados,ventana,fuente:None})
}

fn despachar(app: &EmisorEventos, hilo: &str, gen: u64, estado: &Arc<Mutex<Estado>>, celda: &Arc<Mutex<Option<Arc<Acp>>>>, o: Value) {
    let emitir = |ev: Evento| {
        let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev });
    };
    let metodo = o["method"].as_str().unwrap_or("");
    let p = &o["params"];

    if let Some(id) = o.get("id") {
        let acp = celda.lock().unwrap().clone();
        let Some(acp) = acp else { return };
        let (sala_ws_opt, alojado) = {
            let e = estado.lock().unwrap();
            (e.sala_ws.clone(), e.alojado)
        };
        if metodo == "elicitation/create" || metodo == "mcpServer/elicitation/request" {
            let rid = if alojado { format!("gm-eli-{gen}-{id}") } else { format!("gm-eli-{id}") };
            {
                let mut e = estado.lock().unwrap();
                e.elicitaciones.insert(rid.clone());
                e.solicitudes.insert(rid.clone(), (id.clone(), Vec::new()));
            }
            let srv = if es_antigravity() { json!("Antigravity") } else { json!("Gemini") };
            emitir(Evento::Permiso {
                request_id: rid,
                nombre: "Elicitacion".into(),
                entrada: super::codex::elicitacion(p, &srv),
                descripcion: p["title"].as_str().map(str::to_owned),
                razon: None,
                interaccion: true,
                sugerencias: Value::Null,
            });
            return;
        }
        if metodo != "session/request_permission" {
            let id = id.clone();
            tokio::spawn(async move {
                let _ = acp.tx.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "no soportado por indeev-code" } }).to_string()).await;
            });
            return;
        }
        let opciones = p["options"].as_array().cloned().unwrap_or_default();
        let tc = &p["toolCall"];
        let rid = if alojado { format!("gm-{gen}-{id}") } else { format!("gm-{id}") };
        let titulo = tc["title"].as_str().unwrap_or("").to_owned();
        let nombre = nombre_herramienta(tc, tc["kind"].as_str().unwrap_or(""), &titulo);
        let mut entrada = entrada_herramienta(tc);
        if let (_, Some(d), _) = resultado(tc) {
            entrada["structuredPatch"] = d["structuredPatch"].clone();
        }
        let solo_persona = super::daemon::peticion_solo_persona(&nombre, false);
        if let Some(ws_sb) = sala_ws_opt.filter(|_| !solo_persona) {
            let ok = super::salas::validar_herramienta_sandbox_sala(&ws_sb, &nombre, &entrada).is_ok();
            let r = decision(&opciones, ok, false);
            let id = id.clone();
            tokio::spawn(async move { acp.contestar(&id, r).await });
            return;
        }
        let auto = {
            let mut e = estado.lock().unwrap();
            if !alojado && !solo_persona && e.siempre.contains(&nombre) {
                true
            } else {
                e.solicitudes.insert(rid.clone(), (id.clone(), opciones.clone()));
                false
            }
        };
        if auto {
            let r = decision(&opciones, true, true);
            let id = id.clone();
            tokio::spawn(async move { acp.contestar(&id, r).await });
            return;
        }
        let razon = tc["locations"][0]["path"].as_str().map(|r| format!("Ruta: {r}"));
        emitir(Evento::Permiso { request_id: rid, nombre, entrada, descripcion: Some(titulo), razon, interaccion: false, sugerencias: Value::Null });
        return;
    }
    if metodo != "session/update" {
        return;
    }
    if estado.lock().unwrap().cargando {
        return;
    }
    let u = &p["update"];
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "agent_message_chunk" => {
            let Some(t) = u["content"]["text"].as_str() else { return };
            let primero = {
                let mut e = estado.lock().unwrap();
                e.bloque_texto.empieza(u["messageId"].as_str())
            };
            if primero {
                emitir(Evento::TextoInicio);
            }
            emitir(Evento::Texto { delta: t.to_owned() });
        }
        "agent_thought_chunk" => {
            let d = u["content"]["text"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            emitir(Evento::Pensando { tokens: None, delta: d });
        }
        "tool_call" => {
            let id = u["toolCallId"].as_str().unwrap_or("").to_owned();
            let titulo = u["title"].as_str().unwrap_or("");
            let nom = nombre_herramienta(u, u["kind"].as_str().unwrap_or(""), titulo);

            if nom == "update_steps" {
                return;
            }
            let nuevo = {
                let mut e = estado.lock().unwrap();
                let nueva = e.herramientas.insert(id.clone());
                if nueva { e.bloque_texto = Default::default(); }
                nueva
            };
            if nuevo {
                emitir(Evento::Herramienta { id, nombre: nom, entrada: entrada_herramienta(u) });
            }
        }
        "tool_call_update" => {
            let st = u["status"].as_str().unwrap_or("");
            let id = u["toolCallId"].as_str().unwrap_or("").to_owned();
            let nom = nombre_herramienta(u, u["kind"].as_str().unwrap_or(""), u["title"].as_str().unwrap_or(""));
            if nom == "update_steps" {
                return;
            }
            if st != "completed" && st != "failed" {
                let (texto, _, _) = resultado(u);
                let vista = if !texto.trim().is_empty() {
                    Some(texto)
                } else {
                    u["title"].as_str().filter(|t| !t.trim().is_empty()).map(str::to_owned)
                };
                if !id.is_empty() && vista.is_some() {
                    emitir(Evento::HerramientaProgreso { id, delta: vista, bytes: None });
                }
                return;
            }
            if !estado.lock().unwrap().herramientas.remove(&id) {
                emitir(Evento::Herramienta { id: id.clone(), nombre: nom, entrada: entrada_herramienta(u) });
            }
            let (texto, detalle, imagenes) = resultado(u);
            emitir(Evento::ResultadoHerramienta { id, texto, error: st == "failed", detalle, imagenes, imagenes_omitidas: 0 });
        }
        "plan" => {
            let pasos: Vec<Value> = u["entries"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|e| {
                    let t = e["content"].as_str().or(e["title"].as_str())?.trim().to_owned();
                    if t.is_empty() {
                        return None;
                    }
                    let est = match e["status"].as_str().unwrap_or("pending") {
                        "completed" | "done" => "done",
                        "in_progress" | "inProgress" | "running" => "in_progress",
                        "failed" | "error" => "failed",
                        "skipped" | "cancelled" => "skipped",
                        _ => "pending",
                    };
                    Some(json!({ "titulo": t, "estado": est }))
                })
                .collect();
            if !pasos.is_empty() {
                emitir(Evento::Plan { pasos });
            }
        }
        "session_info_update" => {
            if let Some(t) = u["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                emitir(Evento::Titulo { titulo: t.to_owned() });
            }
        }
        "available_commands_update" => {
            let lista = u["availableCommands"].as_array().cloned().unwrap_or_default().iter().map(|c| json!({ "name": c["name"], "description": c["description"] })).collect();
            emitir(Evento::Comandos { lista });
        }
        "current_mode_update" => {
            if let Some(raw) = u["currentModeId"].as_str().or(u["modeId"].as_str()) {
                let modo = match raw {
                    "yolo" | "bypass" => "bypassPermissions",
                    "auto" => "auto",
                    "accept-edits" | "acceptEdits" | "autoEdit" | "auto_edit" | "auto-edit" => "acceptEdits",
                    "plan" => "plan",
                    _ => "default",
                };
                estado.lock().unwrap().modo = modo.to_owned();
                emitir(Evento::Modo { modo: modo.to_owned() });
            }
        }
        "usage_update" => {
            if let Some(ev)=ocupacion_acp(u) { emitir(ev); }
        }
        _ => {}
    }
}

static AGY_INFO: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));

fn agrupar_modelos_agy(pares: &[(String, String)]) -> Vec<Value> {
    let mut orden: Vec<String> = Vec::new();
    let mut nombres: HashMap<String, String> = HashMap::new();
    let mut esfuerzos: HashMap<String, Vec<String>> = HashMap::new();
    for (id, nombre) in pares {
        let (base, esf) = separar_modelo_agy(id);
        let nom_limpio = if esf.is_some() {
            nombre
                .rfind(" (")
                .map(|i| nombre[..i].trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| nombre.clone())
        } else {
            nombre.clone()
        };
        if !nombres.contains_key(&base) {
            orden.push(base.clone());
            nombres.insert(base.clone(), nom_limpio);
        }
        let lista = esfuerzos.entry(base).or_default();
        if let Some(e) = esf {
            if !lista.contains(&e) {
                lista.push(e);
            }
        }
    }
    const ORDEN_ESF: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
    orden
        .into_iter()
        .map(|id| {
            let mut esfs = esfuerzos.remove(&id).unwrap_or_default();
            esfs.sort_by_key(|e| ORDEN_ESF.iter().position(|x| x == e).unwrap_or(99));
            let mut obj = json!({ "id": id, "nombre": nombres.remove(&id).unwrap_or_default() });
            if !esfs.is_empty() {
                obj["esfuerzos"] = json!(esfs);
            }
            obj
        })
        .collect()
}

fn catalogo_limpio_desde_acp(r: &Value) -> Vec<Value> {
    let pares: Vec<(String, String)> = r["models"]["availableModels"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m["modelId"].as_str()?.trim().to_owned();
                    let nombre = m["name"].as_str().unwrap_or(&id).trim().to_owned();
                    (!id.is_empty()).then_some((id, nombre))
                })
                .collect()
        })
        .unwrap_or_default();
    if !pares.is_empty() {
        return agrupar_modelos_agy(&pares);
    }
    r["configOptions"]
        .as_array()
        .and_then(|arr| arr.iter().find(|c| c["id"] == "model"))
        .and_then(|c| c["options"].as_array())
        .map(|ops| {
            ops.iter()
                .filter_map(|o| {
                    let id = o["value"].as_str()?;
                    Some(json!({ "id": id, "nombre": o["name"].as_str().unwrap_or(id) }))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parsear_modelos_agy(stdout: &str) -> Vec<Value> {
    let pares: Vec<(String, String)> = stdout
        .lines()
        .filter_map(|l| {
            let (id, nombre) = l.split_once('\t')?;
            let (id, nombre) = (id.trim(), nombre.trim());
            (!id.is_empty() && !nombre.is_empty()).then(|| (id.to_owned(), nombre.to_owned()))
        })
        .collect();
    agrupar_modelos_agy(&pares)
}

fn parsear_uso_agy(stdout: &str) -> (Option<String>, Value) {
    if let Ok(j) = serde_json::from_str::<Value>(stdout.trim()) {
        let texto = j["response"].as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let data = j["command"]["data"].clone();
        return (texto, data);
    }
    let t = stdout.trim();
    ((!t.is_empty()).then(|| t.to_owned()), Value::Null)
}

pub fn cuenta() -> Value {
    if let Some(agy) = sistema::ruta_bin("agy") {
        let env = sistema::entorno();
        let (salida_uso, salida_modelos) = std::thread::scope(|s| {
            let h_uso = s.spawn(|| {
                std::process::Command::new(&agy)
                    .args(["usage", "--json"])
                    .env_clear()
                    .envs(env)
                    .stdin(Stdio::null())
                    .output()
            });
            let h_mod = s.spawn(|| {
                std::process::Command::new(&agy)
                    .arg("models")
                    .env_clear()
                    .envs(env)
                    .stdin(Stdio::null())
                    .output()
            });
            (h_uso.join().ok().and_then(Result::ok), h_mod.join().ok().and_then(Result::ok))
        });
        let (ok, out, err) = match salida_uso {
            Some(o) => (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            ),
            None => (false, String::new(), "No se pudo consultar agy usage".into()),
        };
        let combinado = format!("{out}\n{err}");
        let bajo = combinado.to_lowercase();

        if bajo.contains("not eligible") || bajo.contains("verify your account") {
            let url = combinado.split_whitespace().find(|w| w.starts_with("https://accounts.google.com")).map(str::to_owned);
            return json!({ "harness": "antigravity", "tipo": Value::Null, "google": false, "verificar": url.unwrap_or_else(|| "https://antigravity.google".into()) });
        }
        let sin_sesion = !ok || bajo.contains("sign in");
        if sin_sesion {
            return json!({
                "harness": "antigravity",
                "tipo": Value::Null,
                "google": false,
                "cuenta": Value::Null,
                "uso": Value::Null,
                "cuota": Value::Null,
                "modelos": [],
                "plan": Value::Null,
                "default": Value::Null,
            });
        }
        let (uso_txt, cuota_data) = parsear_uso_agy(&out);
        let modelos = salida_modelos
            .filter(|o| o.status.success())
            .map(|o| parsear_modelos_agy(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default();
        let (plan, def_sesion) = AGY_INFO.lock().unwrap().clone();

        let def = def_sesion
            .filter(|d| modelos.is_empty() || modelos.iter().any(|m| m["id"].as_str() == Some(d.as_str())))
            .or_else(|| modelos.first().and_then(|m| m["id"].as_str()).map(str::to_owned));
        return json!({
            "harness": "antigravity",
            "tipo": "oauth-personal",
            "google": true,
            "cuenta": Value::Null,
            "plan": plan,
            "uso": uso_txt,
            "cuota": cuota_data,
            "modelos": modelos,
            "default": def,
        });
    }
    cuenta_gemini_cli()
}

fn cuenta_gemini_cli() -> Value {
    let g = sistema::home().join(".gemini");
    let ajustes: Value = std::fs::read_to_string(g.join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let tipo = ajustes["security"]["auth"]["selectedType"].as_str().or(ajustes["selectedAuthType"].as_str()).map(str::to_owned);
    let cuentas: Value = std::fs::read_to_string(g.join("google_accounts.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let credencial = g.join("oauth_creds.json").is_file();
    json!({
        "tipo": tipo,
        "cuenta": cuentas["active"],
        "google": tipo.as_deref() == Some("oauth-personal") && (credencial || !cuentas["active"].is_null()),
    })
}

pub async fn iniciar_sesion_google() -> Result<Value, String> {
    if let Some(agy) = sistema::ruta_bin("agy") {
        let casa = sistema::home().to_string_lossy().into_owned();
        super::iterm::abrir(&casa, &agy.to_string_lossy(), &["acp".to_string(), "--login".to_string()])?;
        return Ok(json!({ "harness": "antigravity", "pendiente": true }));
    }
    let casa = sistema::home().to_string_lossy().into_owned();
    let elegido = harness().ok_or("No encontré Gemini CLI en este Mac.")?;
    let (acp, cortar, _pid) = arrancar(&casa, &[], &[], None, elegido, None, |_| {}, |_, _| {})?;
    saludar(&acp).await?;
    let r = acp.pedir("authenticate", json!({ "methodId": "oauth-personal" }), Some(Duration::from_secs(600))).await;
    drop(cortar);
    r.map_err(|e| {
        if e.contains("no longer supported") || e.to_lowercase().contains("antigravity") {
            "Google ya no permite usar Gemini CLI con cuentas personales (incluye Google AI Pro y Ultra) desde junio de 2026; su reemplazo es Antigravity CLI. Gemini CLI sigue funcionando con una API key de Gemini de pago o una licencia Code Assist Standard/Enterprise.".to_string()
        } else {
            format!("No se completó el inicio de sesión con Google: {e}")
        }
    })?;
    Ok(cuenta())
}

static LOGIN: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

pub fn agy_login_iniciar() -> Result<String, String> {
    use std::io::Read;
    let agy = sistema::ruta_bin("agy").ok_or("Antigravity CLI no está instalado")?;
    if let Some(mut viejo) = LOGIN.lock().unwrap().take() {
        let _ = viejo.kill();
    }
    let mut hijo = std::process::Command::new(agy)
        .args(["acp", "--login"])
        .env_clear()
        .envs(sistema::entorno())
        .env("NO_BROWSER", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo arrancar el inicio de sesión: {e}"))?;
    let mut out = hijo.stdout.take().unwrap();

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut acum = String::new();
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            acum.push_str(&String::from_utf8_lossy(&buf[..n]));
            if let Some(u) = acum.split_whitespace().find(|w| w.starts_with("https://accounts.google.com")) {
                let _ = tx.send(u.to_owned());
                break;
            }
        }

        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
    });
    let url = rx.recv_timeout(std::time::Duration::from_secs(20)).map_err(|_| {
        let _ = hijo.kill();
        "Antigravity no mostró la página de inicio de sesión".to_string()
    })?;
    *LOGIN.lock().unwrap() = Some(hijo);
    Ok(url)
}

pub fn agy_login_codigo(codigo: &str) -> Result<Value, String> {
    use std::io::Write;
    let mut hijo = LOGIN.lock().unwrap().take().ok_or("No hay un inicio de sesión en curso; vuelve a pulsar «Entrar con Google»")?;
    {
        let si = hijo.stdin.as_mut().ok_or("sin entrada")?;
        si.write_all(codigo.trim().as_bytes()).and_then(|_| si.write_all(b"\n")).map_err(|e| e.to_string())?;
    }
    drop(hijo.stdin.take());

    let fin = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if let Ok(Some(st)) = hijo.try_wait() {
            let mut err = String::new();
            if let Some(mut e) = hijo.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            *AGY_INFO.lock().unwrap() = (None, None);
            let c = cuenta();
            if c["google"] == true || c.get("verificar").is_some() {
                return Ok(c);
            }
            return Err(format!("Google no aceptó el código{}", if st.success() { "" } else { " (¿caducó? pide uno nuevo)" }) + &if err.trim().is_empty() { String::new() } else { format!(": {}", err.trim().chars().take(300).collect::<String>()) });
        }
        if std::time::Instant::now() > fin {
            let _ = hijo.kill();
            return Err("Antigravity no respondió al código".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn ruta_ajustes_agy() -> std::path::PathBuf {
    sistema::home().join(".gemini/antigravity-cli/settings.json")
}

pub fn agy_ajustes_leer() -> Value {
    let ruta = ruta_ajustes_agy();
    let v: Value = std::fs::read_to_string(&ruta)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    json!({
        "disponible": es_antigravity(),
        "enableTerminalSandbox": v["enableTerminalSandbox"].as_bool().unwrap_or(false),
        "allowNonWorkspaceAccess": v["allowNonWorkspaceAccess"].as_bool().unwrap_or(false),
        "useG1Credits": v["useG1Credits"].as_bool().unwrap_or(false),
    })
}

pub fn agy_ajustes_guardar(campos: &Value) -> Result<Value, String> {
    let ruta = ruta_ajustes_agy();
    let mut actual: Value = std::fs::read_to_string(&ruta)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    if !actual.is_object() {
        actual = json!({});
    }
    let obj = actual.as_object_mut().unwrap();
    for k in ["enableTerminalSandbox", "allowNonWorkspaceAccess", "useG1Credits"] {
        if let Some(b) = campos[k].as_bool() {
            obj.insert(k.to_owned(), json!(b));
        }
    }
    if let Some(dir) = ruta.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let txt = serde_json::to_string_pretty(&actual).map_err(|e| e.to_string())?;
    std::fs::write(&ruta, format!("{txt}\n")).map_err(|e| e.to_string())?;
    Ok(agy_ajustes_leer())
}

pub fn agy_remoto(accion: &str) -> Result<Value, String> {
    let sub = match accion {
        "status" | "start" | "stop" => accion,
        _ => return Err("Acción desconocida para Remote Control".into()),
    };
    let agy = sistema::ruta_bin("agy").ok_or("Antigravity CLI no está instalado")?;
    let mut args = vec!["remote-control", sub];
    if sub == "start" {
        args.push("--session");
    }
    let mut hijo = std::process::Command::new(agy)
        .args(&args)
        .env_clear()
        .envs(sistema::entorno())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out_pipe = hijo.stdout.take();
    let mut err_pipe = hijo.stderr.take();
    let t_out = std::thread::spawn(move || {
        use std::io::Read;
        let mut b = Vec::new();
        if let Some(mut r) = out_pipe.take() {
            let _ = r.read_to_end(&mut b);
        }
        b
    });
    let t_err = std::thread::spawn(move || {
        use std::io::Read;
        let mut b = Vec::new();
        if let Some(mut r) = err_pipe.take() {
            let _ = r.read_to_end(&mut b);
        }
        b
    });
    let fin = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(Some(status)) = hijo.try_wait() {
            let stdout_b = t_out.join().unwrap_or_default();
            let stderr_b = t_err.join().unwrap_or_default();
            let stdout = String::from_utf8_lossy(&stdout_b).trim().to_owned();
            let stderr = String::from_utf8_lossy(&stderr_b).trim().to_owned();
            let texto = if !stdout.is_empty() { stdout } else { stderr };
            let bajo = texto.to_lowercase();
            let activo = status.success()
                && (bajo.contains("running") || bajo.contains("started") || bajo.contains("active") || (sub == "start" && !bajo.contains("error")));
            return Ok(json!({
                "ok": status.success(),
                "activo": if sub == "stop" { false } else { activo },
                "detalle": texto,
            }));
        }
        if std::time::Instant::now() > fin {
            let _ = hijo.kill();
            let _ = hijo.wait();
            return Err("Antigravity Remote Control tardó demasiado en responder".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}
