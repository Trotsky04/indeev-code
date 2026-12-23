//! Adaptador de Codex por `codex app-server`: un proceso para todos los chats.

mod consumo;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use super::emisor::EmisorEventos;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};

use super::claude::{Decision, Envio, Evento};
use super::claude::sala::{ControlSala, ProcesoSala, RegistroSalas};
use super::contenido::Imagen;
use super::sistema;

type Pendientes = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Conexion {
    tx: mpsc::Sender<String>,
    pend: Pendientes,
    viva: watch::Sender<bool>,
    id_alojado: Option<u64>,
}

fn ocupacion_codex(p: &Value) -> (Option<u64>, Option<u64>) {
    let last = &p["tokenUsage"]["last"];
    let usados = last["totalTokens"].as_u64().or_else(|| {
        let entrada = last["inputTokens"].as_u64().or_else(|| last["input_tokens"].as_u64())?;
        entrada.checked_add(last["outputTokens"].as_u64().or_else(|| last["output_tokens"].as_u64()).unwrap_or(0))
    });
    (usados, p["modelContextWindow"].as_u64().or(p["tokenUsage"]["modelContextWindow"].as_u64()))
}

impl Conexion {
    fn request_id(&self, id: &Value) -> String {
        match self.id_alojado {
            Some(conexion) => format!("cx-{conexion}-{id}"),
            None => format!("cx-{id}"),
        }
    }

    fn cerrar(&self) {
        self.viva.send_replace(false);
        for (_, t) in self.pend.lock().unwrap().drain() {
            let _ = t.send(Err("Codex se cerró".into()));
        }
    }
}

#[derive(Default)]
struct HiloC {
    gen: u64,
    thread: String,
    cwd: String,
    add_dirs: Vec<String>,
    turno: Option<String>,
    rev_turno: u64,

    solicitudes: HashMap<String, (Value, String, Value)>,
    con_texto: HashSet<String>,
    consumo: consumo::Consumo,

    siempre: HashSet<String>,

    con_aislada: Option<ConexionSala>,
    con_compartida: Option<Arc<Conexion>>,
    sala_ws: Option<std::path::PathBuf>,
}

struct ConexionSala {
    con: Arc<Conexion>,
    pid: u32,
    cortar: Option<oneshot::Sender<()>>,
}

impl ConexionSala {
    fn cerrar(&mut self) {
        self.con.cerrar();
        drop(self.cortar.take());
    }
}

pub struct Codex {
    con: tokio::sync::Mutex<Option<Arc<Conexion>>>,
    pid: AtomicU32,
    habilitado_daemon: Option<Mutex<bool>>,
    #[cfg(test)]
    binario: Mutex<Option<PathBuf>>,
    forjas: Mutex<(bool, bool)>,
    hilos: Mutex<HashMap<String, HiloC>>,
    salas: RegistroSalas,

    sub_hilos: Mutex<HashMap<String, (String, String)>>,
    sig: AtomicU64,
    gen: AtomicU64,
}

impl Default for Codex {
    fn default() -> Self {
        Self {
            con: tokio::sync::Mutex::new(None),
            pid: AtomicU32::new(0),
            habilitado_daemon: None,
            #[cfg(test)]
            binario: Mutex::default(),
            forjas: Mutex::new((true, true)),
            hilos: Mutex::new(HashMap::new()),
            salas: RegistroSalas::default(),
            sub_hilos: Mutex::new(HashMap::new()),
            sig: AtomicU64::new(0),
            gen: AtomicU64::new(0),
        }
    }
}

pub fn modo_a_politica(modo: &str) -> (&'static str, &'static str, Option<&'static str>) {
    match modo {
        "bypassPermissions" => ("never", "danger-full-access", None),
        "dontAsk" => ("never", "workspace-write", None),
        "plan" => ("on-request", "read-only", None),
        "auto" => ("on-request", "workspace-write", Some("auto_review")),
        "acceptEdits" => ("on-request", "workspace-write", None),
        _ => ("untrusted", "workspace-write", None),
    }
}

pub fn politica_sandbox_json(sandbox: &str, cwd: &str, add_dirs: &[String]) -> Value {
    match sandbox {
        "danger-full-access" => json!({ "type": "dangerFullAccess" }),
        "read-only" => json!({ "type": "readOnly" }),
        _ => {
            let mut roots: Vec<String> = Vec::new();
            if !cwd.trim().is_empty() {
                roots.push(cwd.to_owned());
            }
            for d in add_dirs {
                let d = d.trim();
                if !d.is_empty() && !roots.iter().any(|r| r == d) {
                    roots.push(d.to_owned());
                }
            }
            json!({ "type": "workspaceWrite", "writableRoots": roots, "networkAccess": true })
        }
    }
}

pub fn elicitacion(p: &Value, servidor: &Value) -> Value {
    json!({
        "servidor": servidor,
        "mensaje": p["message"],
        "modo": p["mode"].as_str().unwrap_or("form"),
        "url": p["url"],
        "esquema": if p["requestedSchema"].is_null() { p["requested_schema"].clone() } else { p["requestedSchema"].clone() },
        "orden": p["property_order"],
    })
}

pub fn respuesta_elicitacion(d: &Decision) -> Value {
    let e = d.entrada.clone().unwrap_or(Value::Null);
    let accion = if d.permitir { "accept" } else if e["accion"] == "cancel" { "cancel" } else { "decline" };
    let mut r = json!({ "action": accion });
    if d.permitir {
        r["content"] = if e["contenido"].is_object() { e["contenido"].clone() } else { json!({}) };
    }
    r
}

pub fn parche(diff: &str, nuevo: bool) -> Value {
    let mut hunks: Vec<Value> = Vec::new();
    let mut actual: Option<(i64, Vec<String>)> = None;
    if nuevo && !diff.contains("@@") {
        let lineas: Vec<String> = diff.lines().map(|l| format!("+{l}")).collect();
        return json!([{ "oldStart": 0, "newStart": 1, "lines": lineas }]);
    }
    for l in diff.lines() {
        if l.starts_with("@@") {
            if let Some((s, ls)) = actual.take() {
                hunks.push(json!({ "oldStart": s, "lines": ls }));
            }
            let s = l
                .split_whitespace()
                .nth(1)
                .and_then(|x| x.trim_start_matches('-').split(',').next()?.parse::<i64>().ok())
                .unwrap_or(1);
            actual = Some((s, Vec::new()));
        } else if l.starts_with("---") || l.starts_with("+++") || l.starts_with("diff ") || l.starts_with("index ") {
            continue;
        } else if let Some((_, ls)) = actual.as_mut() {
            ls.push(l.to_owned());
        }
    }
    if let Some((s, ls)) = actual {
        hunks.push(json!({ "oldStart": s, "lines": ls }));
    }
    Value::Array(hunks)
}

fn leer_imagen_disco_acotada(ruta: &str, sala_ws: Option<&Path>) -> Option<Imagen> {
    let p = Path::new(ruta);
    let sym = std::fs::symlink_metadata(p).ok()?;
    if let Some(ws) = sala_ws {
        if sym.file_type().is_symlink() {
            return None;
        }
        let canon_ws = std::fs::canonicalize(ws).ok()?;
        let canon_p = std::fs::canonicalize(p).ok()?;
        if !canon_p.starts_with(&canon_ws) {
            return None;
        }
    }
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    };
    let bytes = std::fs::read(p).ok()?;
    Some(Imagen { mime: mime.to_owned(), datos: STANDARD.encode(&bytes) })
}

pub fn como_herramienta(it: &Value) -> Option<(String, Value)> {
    Some(match it["type"].as_str()? {
        "commandExecution" => ("Bash".into(), json!({ "command": it["command"], "cwd": it["cwd"] })),
        "fileChange" => {
            let c = &it["changes"][0];
            let nuevo = c["kind"]["type"] == "add";
            let n = it["changes"].as_array().map(|a| a.len()).unwrap_or(0);
            (if nuevo { "Write" } else { "Edit" }.into(), json!({ "file_path": c["path"], "archivos": n }))
        }
        "mcpToolCall" => (
            format!("mcp__{}__{}", it["server"].as_str().unwrap_or("?"), it["tool"].as_str().unwrap_or("?")),
            it["arguments"].clone(),
        ),
        "dynamicToolCall" => (it["tool"].as_str().unwrap_or("Herramienta").into(), it["arguments"].clone()),
        "webSearch" => ("WebSearch".into(), json!({ "query": it["query"] })),
        "imageView" => ("Read".into(), json!({ "file_path": it["path"] })),
        "collabAgentToolCall" => {
            let op = it["tool"].as_str().or(it["operation"].as_str()).unwrap_or("spawnAgent");
            if matches!(op, "spawnAgent" | "spawn_agent" | "") {
                ("Agent".into(), json!({ "description": it["prompt"], "subagent_type": it["model"] }))
            } else {
                let desc = match it["prompt"].as_str().filter(|s| !s.is_empty()) {
                    Some(p) => format!("{op}: {p}"),
                    None => op.to_owned(),
                };
                ("Agente".into(), json!({ "description": desc }))
            }
        }
        "imageGeneration" => (
            "ImageGen".into(),
            json!({ "prompt": it["revisedPrompt"].as_str().or(it["prompt"].as_str()) }),
        ),
        _ => return None,
    })
}

pub fn como_resultado_completo(it: &Value) -> (String, bool, Option<Value>, Vec<Imagen>) {
    como_resultado_completo_con_sandbox(it, None)
}

pub fn como_resultado_completo_con_sandbox(
    it: &Value,
    sala_ws: Option<&Path>,
) -> (String, bool, Option<Value>, Vec<Imagen>) {
    match it["type"].as_str().unwrap_or("") {
        "commandExecution" => {
            let code = it["exitCode"].as_i64();
            (
                super::contenido::recortar(it["aggregatedOutput"].as_str().unwrap_or(""), 20_000),
                code.is_some_and(|c| c != 0) || it["status"] == "failed",
                None,
                Vec::new(),
            )
        }
        "fileChange" => {
            let cambios = it["changes"].as_array().cloned().unwrap_or_default();
            let mut lineas = Vec::new();
            let mut parches = Vec::new();
            for c in &cambios {
                lineas.push(format!("{} {}", c["kind"]["type"].as_str().unwrap_or(""), c["path"].as_str().unwrap_or("")));
                if let Value::Array(h) = parche(c["diff"].as_str().unwrap_or(""), c["kind"]["type"] == "add") {
                    parches.extend(h);
                }
            }
            (lineas.join("\n"), it["status"] == "failed", Some(json!({ "structuredPatch": parches })), Vec::new())
        }
        "mcpToolCall" => {
            if !it["error"].is_null() {
                let msg = it["error"]["message"].as_str().map(str::to_owned).unwrap_or_else(|| it["error"].to_string());
                return (super::contenido::recortar(&msg, 20_000), true, None, Vec::new());
            }
            let mut textos = Vec::new();
            let mut imgs = Vec::new();
            if let Some(arr) = it["result"]["content"].as_array() {
                for b in arr {
                    if let Some(t) = b["text"].as_str() {
                        textos.push(t.to_owned());
                    } else if b["type"] == "image" {
                        let mime = b["mimeType"].as_str().or(b["media_type"].as_str()).unwrap_or("image/png");
                        if super::contenido::mime_imagen_seguro(mime) {
                            if let Some(d) = b["data"].as_str().filter(|s| super::contenido::base64_seguro(s)) {
                                if imgs.len() < 8 {
                                    imgs.push(Imagen { mime: mime.to_owned(), datos: d.to_owned() });
                                }
                            }
                        }
                    }
                }
            }
            let t = if !textos.is_empty() || !imgs.is_empty() {
                textos.join("\n")
            } else if it["result"].is_null() {
                String::new()
            } else {
                it["result"].to_string()
            };
            (super::contenido::recortar(&t, 20_000), it["result"]["isError"] == true, None, imgs)
        }
        "imageGeneration" => {
            let fallo = it["status"] == "failed" || (!it["failure"].is_null() && it["failure"] != "");
            let mut imgs = Vec::new();
            if !fallo {
                if let Some(b64) = it["result"].as_str().filter(|s| super::contenido::base64_seguro(s)) {
                    imgs.push(Imagen { mime: "image/png".into(), datos: b64.to_owned() });
                } else if let Some(p) = it["savedPath"].as_str() {
                    if let Some(im) = leer_imagen_disco_acotada(p, sala_ws) {
                        imgs.push(im);
                    }
                }
            }
            let txt = if fallo {
                it["failure"]["message"]
                    .as_str()
                    .or_else(|| it["failure"].as_str())
                    .unwrap_or("No se pudo generar la imagen")
                    .to_owned()
            } else {
                it["savedPath"].as_str().map(|p| format!("Imagen guardada en {p}")).unwrap_or_default()
            };
            let det = it["savedPath"].as_str().map(|p| json!({ "filePath": p }));
            (txt, fallo, det, imgs)
        }
        "imageView" => {
            let fallo = it["status"] == "failed";
            let mut imgs = Vec::new();
            if !fallo {
                if let Some(p) = it["path"].as_str() {
                    if let Some(im) = leer_imagen_disco_acotada(p, sala_ws) {
                        imgs.push(im);
                    }
                }
            }
            (it["path"].as_str().unwrap_or("").to_owned(), fallo, None, imgs)
        }
        "collabAgentToolCall" => {
            let t = it["result"].as_str().or(it["summary"].as_str()).unwrap_or("").to_owned();
            (super::contenido::recortar(&t, 20_000), it["status"] == "failed", None, Vec::new())
        }
        "webSearch" => (it["results"].to_string(), false, None, Vec::new()),
        _ => (String::new(), it["status"] == "failed", None, Vec::new()),
    }
}

pub fn como_resultado(it: &Value) -> (String, bool, Option<Value>) {
    let (t, e, d, _) = como_resultado_completo(it);
    (t, e, d)
}

fn texto_usuario(it: &Value) -> String {
    it["content"]
        .as_array()
        .map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

fn fechas_de_rollout(
    ruta: &Path, hilo: &str, mut pendientes: HashSet<String>,
) -> Option<HashMap<String, VecDeque<(String, u64)>>> {
    use std::io::BufRead;

    let nombre = ruta.file_name()?.to_str()?;
    if !nombre.starts_with("rollout-") || !nombre.strip_suffix(".jsonl")?.ends_with(hilo) {
        return None;
    }
    if !ruta.metadata().ok()?.is_file() { return None; }
    let lineas = std::io::BufReader::new(std::fs::File::open(ruta).ok()?).lines();
    let mut turno = String::new();
    let mut fechas = HashMap::<_, VecDeque<_>>::new();
    for linea in lineas {
        let Ok(linea) = linea else { break };
        if !linea.contains(r#""event_msg""#) { continue; }
        let Ok(evento) = serde_json::from_str::<Value>(&linea) else { continue };
        let payload = &evento["payload"];
        match payload["type"].as_str() {
            Some("task_started" | "turn_started") => turno = payload["turn_id"].as_str().unwrap_or("").into(),
            Some("task_complete" | "turn_complete") => {
                let id = payload["turn_id"].as_str().unwrap_or(&turno);
                pendientes.remove(id);
                if pendientes.is_empty() { break; }
                turno.clear();
            }
            Some("user_message") => {
                let id = payload["turn_id"].as_str().unwrap_or(&turno);
                if !pendientes.contains(id) { continue; }
                let Some(texto) = payload["message"].as_str() else { continue };
                let Some(utc) = evento["timestamp"].as_str().and_then(|s| s.strip_suffix('Z').or_else(|| s.strip_suffix("+00:00"))) else { continue };
                let Some(segundos_ms) = super::chats::fecha_ms(utc).and_then(|n| u64::try_from(n).ok()) else { continue };
                let ms = utc.split_once('.').map_or(0, |(_, fraccion)| {
                    fraccion.bytes().take(3).zip([100, 10, 1])
                        .filter(|(c, _)| c.is_ascii_digit())
                        .map(|(c, posicion)| u64::from(c - b'0') * posicion).sum()
                });
                fechas.entry(id.to_owned()).or_default().push_back((texto.to_owned(), segundos_ms + ms));
            }
            _ => {}
        }
    }
    Some(fechas)
}

fn ids_receptores_collab(it: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(arr) = it["receiverThreadIds"].as_array() {
        for v in arr {
            if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                ids.push(s.to_owned());
            }
        }
    }
    for k in ["receiverThreadId", "childThreadId"] {
        if let Some(s) = it[k].as_str().filter(|s| !s.is_empty()) {
            if !ids.iter().any(|x| x == s) {
                ids.push(s.to_owned());
            }
        }
    }
    ids
}

impl Codex {
    pub(super) fn alojado() -> Self {
        Self { habilitado_daemon: Some(Mutex::new(false)), ..Self::default() }
    }

    pub(super) fn habilitar_alojado(&self) {
        if let Some(g) = &self.habilitado_daemon {
            *g.lock().unwrap() = true;
        }
    }

    pub(super) fn cerrar_alojado(self: &Arc<Self>) {
        let mut g = self.habilitado_daemon.as_ref().map(|m| m.lock().unwrap());
        if let Some(g) = g.as_deref_mut() {
            *g = false;
        }
        self.cerrar_todo();
    }

    #[cfg(test)]
    pub(super) fn fijar_binario(&self, ruta: PathBuf) {
        *self.binario.lock().unwrap() = Some(ruta);
    }

    pub(super) async fn servidor_alojado(
        self: &Arc<Self>, app: &EmisorEventos, crear: bool,
    ) -> Result<(u32, watch::Receiver<bool>), String> {
        let con = if crear { self.conexion(app).await? } else { self.conexion_compartida_viva().await? };
        let pid = self.pid.load(Ordering::Acquire);
        if pid == 0 || !*con.viva.borrow() {
            return Err("Codex se cerró".into());
        }
        Ok((pid, con.viva.subscribe()))
    }

    async fn conexion_compartida_viva(&self) -> Result<Arc<Conexion>, String> {
        self.con.lock().await.as_ref()
            .filter(|c| self.servidor_vivo() && *c.viva.borrow() && !c.tx.is_closed())
            .cloned().ok_or_else(|| "El servidor de Codex se está recuperando".into())
    }

    pub(super) fn servidor_vivo(&self) -> bool {
        self.pid.load(Ordering::Acquire) != 0
    }

    pub(super) fn thread_alojado(&self, hilo: &str) -> Option<String> {
        self.hilos.lock().unwrap().get(hilo).map(|h| h.thread.clone())
    }

    pub fn configurar_forjas(&self, gh_activo: bool, gl_activo: bool) {
        *self.forjas.lock().unwrap() = (gh_activo, gl_activo);
    }

    async fn conexion(self: &Arc<Self>, app: &EmisorEventos) -> Result<Arc<Conexion>, String> {
        let mut g = self.con.lock().await;
        if let Some(c) = g.as_ref() {
            if *c.viva.borrow() && !c.tx.is_closed() && self.pid.load(Ordering::Acquire) != 0 {
                return Ok(c.clone());
            }
        }
        let alojado = self.habilitado_daemon.is_some();
        let (gh_on, gl_on) = *self.forjas.lock().unwrap();
        #[cfg(test)]
        let binario_prueba = self.binario.lock().unwrap().clone();
        #[cfg(not(test))]
        let binario_prueba: Option<PathBuf> = None;
        let mut cmd = if let Some(bin) = binario_prueba {
            let mut cmd = Command::new(bin);
            cmd.env_clear().env("PATH", "/usr/bin:/bin");
            cmd
        } else {
            tokio::task::spawn_blocking(move || {
                let bin = sistema::ruta_bin("codex").ok_or("No encontré el CLI de Codex en este Mac.")?;
                let mut cmd = Command::new(bin);
                cmd.env_clear().envs(sistema::entorno());
                if alojado {
                    for k in ["GH_TOKEN", "GITHUB_TOKEN", "GITLAB_TOKEN", "GLAB_TOKEN", "GESTOR_HILO", "GESTOR_HILO_TOKEN",
                        "INDEEV_FORJAS_LLAVE", "INDEEV_FORJAS_HILO", "INDEEV_FORJAS_GEN"] {
                        cmd.env_remove(k);
                    }
                } else {
                    cmd.envs(super::nuevos::entorno_forjas(gh_on, gl_on));
                }
                Ok::<_, &str>(cmd)
            }).await.map_err(|_| "Falló la preparación del entorno de Codex")??
        };
        cmd.arg("app-server")
            .current_dir(sistema::home())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let (mut hijo, pid_actual) = {
            let habilitado = self.habilitado_daemon.as_ref().map(|m| m.lock().unwrap());
            if habilitado.as_deref() == Some(&false) {
                return Err("DAEMON_LOCKED".into());
            }
            let hijo = cmd.spawn().map_err(|e| format!("No se pudo arrancar Codex: {e}"))?;
            let pid = hijo.id().unwrap_or(0);
            self.pid.store(pid, Ordering::Release);
            (hijo, pid)
        };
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
                if c.len() > 2400 {
                    let desde = c.char_indices().rev().take(1800).last().map(|(i, _)| i).unwrap_or(0);
                    *c = c[desde..].to_owned();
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
        let pend: Pendientes = Arc::default();
        let id_alojado = alojado.then(|| self.sig.fetch_add(1, Ordering::Relaxed));
        let con = Arc::new(Conexion { tx, pend: pend.clone(), viva: watch::channel(true).0, id_alojado });
        let con_lector = con.clone();
        let yo = self.clone();
        let app2 = app.clone();
        tokio::spawn(async move {
            let mut lineas = BufReader::new(stdout).lines();
            loop {
                let l = tokio::select! {
                    _ = hijo.wait() => break,
                    linea = lineas.next_line() => match linea {
                        Ok(Some(l)) => l,
                        _ => break,
                    },
                };
                let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                let es_respuesta = o.get("method").is_none() && o.get("id").is_some();
                if es_respuesta {
                    if let Some(tx) = o["id"].as_u64().and_then(|id| pend.lock().unwrap().remove(&id)) {
                        let r = if o.get("error").is_some() {
                            Err(o["error"]["message"].as_str().unwrap_or("error de Codex").to_owned())
                        } else {
                            Ok(o["result"].clone())
                        };
                        let _ = tx.send(r);
                    }
                    continue;
                }
                yo.despachar(&app2, &con_lector, &o, None).await;
            }
            if pid_actual > 1 {
                sistema::matar_grupo_proceso(pid_actual, true);
                let _ = yo.pid.compare_exchange(pid_actual, 0, Ordering::SeqCst, Ordering::SeqCst);
            }
            let _ = hijo.kill().await;
            let detalle = {
                let c = cola_err.lock().unwrap();
                let t = c.trim();
                (!t.is_empty()).then(|| t.to_owned())
            };

            let hs: Vec<_> = {
                let mut hilos = yo.hilos.lock().unwrap();
                let mut cerrados = Vec::new();
                hilos.retain(|hilo, h| {
                    let propio = h.con_compartida.as_ref().is_some_and(|c| Arc::ptr_eq(c, &con_lector));
                    if propio { cerrados.push((hilo.clone(), h.gen)); }
                    !propio
                });
                cerrados
            };
            yo.sub_hilos.lock().unwrap().retain(|_, (hilo, _)| !hs.iter().any(|(h, _)| h == hilo));
            con_lector.cerrar();
            for (hilo, gen) in hs {
                let _ = app2.emit("hilo", Envio { hilo, gen, ev: Evento::Terminado { codigo: None, detalle: detalle.clone() } });
            }
        });
        let ini = self
            .pedir_en(
                &con,
                "initialize",
                json!({ "clientInfo": { "name": "indeev-code", "title": "indeev-code", "version": env!("CARGO_PKG_VERSION") } }),
            )
            .await;
        if let Err(e) = ini {
            if pid_actual > 1 && self.pid.compare_exchange(pid_actual, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                sistema::matar_grupo_proceso(pid_actual, true);
            }
            con.cerrar();
            return Err(format!("Codex no respondió al saludo: {e}"));
        }
        con.tx.send(json!({ "method": "initialized" }).to_string()).await
            .map_err(|_| "Codex se cerró al saludar")?;
        *g = Some(con.clone());
        Ok(con)
    }

    async fn iniciar_peticion(&self, con: &Conexion, metodo: &str, params: Value)
        -> Result<(u64, oneshot::Receiver<Result<Value, String>>), String> {
        let id = self.sig.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut pendientes = con.pend.lock().unwrap();
            if !*con.viva.borrow() { return Err("Codex se cerró".into()); }
            pendientes.insert(id, tx);
        }
        if con.tx.send(json!({ "id": id, "method": metodo, "params": params }).to_string()).await.is_err() {
            con.pend.lock().unwrap().remove(&id);
            return Err("Codex se cerró".to_string());
        }
        Ok((id, rx))
    }

    async fn pedir_en(&self, con: &Conexion, metodo: &str, params: Value) -> Result<Value, String> {
        let (id, rx) = self.iniciar_peticion(con, metodo, params).await?;
        let plazo = match (self.habilitado_daemon.is_some(), metodo) {
            (true, "thread/resume") => 8,
            (true, _) | (false, "model/list") => 4,
            (false, _) => 60,
        };
        match tokio::time::timeout(Duration::from_secs(plazo), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("Codex se cerró".into()),
            Err(_) => {
                con.pend.lock().unwrap().remove(&id);
                Err(format!("Codex no respondió a {metodo}"))
            }
        }
    }

    pub async fn pedir(self: &Arc<Self>, app: &EmisorEventos, metodo: &str, params: Value) -> Result<Value, String> {
        let con = if self.habilitado_daemon.is_some() {
            self.conexion_compartida_viva().await?
        } else {
            self.conexion(app).await?
        };
        self.pedir_en(&con, metodo, params).await
    }

    pub async fn catalogo_modelos(self: &Arc<Self>, app: &EmisorEventos) -> Result<Value, String> {
        let conexion = if self.habilitado_daemon.is_some() {
            self.conexion_compartida_viva().await?
        } else {
            self.conexion(app).await?
        };
        let mut parametros = json!({});
        let mut cursores = std::collections::HashSet::new();
        let mut modelos = Vec::new();
        for _ in 0..32 {
            let pagina = self.pedir_en(&conexion, "model/list", parametros).await?;
            let datos = pagina.get("data").or_else(|| pagina.get("models"))
                .and_then(Value::as_array).ok_or("Catálogo Codex inválido")?;
            modelos.extend(datos.iter().cloned());
            let Some(cursor) = pagina.get("nextCursor").and_then(Value::as_str) else {
                return Ok(json!({ "data": modelos }));
            };
            if !cursores.insert(cursor.to_owned()) {
                return Err("Codex repitió un cursor del catálogo".into());
            }
            parametros = json!({ "cursor": cursor });
        }
        Err("El catálogo de Codex excedió el límite de páginas".into())
    }

    async fn conexion_de_hilo(self: &Arc<Self>, app: &EmisorEventos, hilo: &str) -> Result<Arc<Conexion>, String> {
        let efectiva = self
            .hilos
            .lock()
            .unwrap()
            .get(hilo)
            .and_then(|h| h.con_aislada.as_ref().map(|sala| sala.con.clone()).or_else(|| h.con_compartida.clone()));
        if let Some(c) = efectiva {
            return Ok(c);
        }
        if self.habilitado_daemon.is_some() {
            return Err("La conexión del hilo de Codex se cerró".into());
        }
        self.conexion(app).await
    }

    async fn conexion_aislada_sala(
        self: &Arc<Self>,
        app: &EmisorEventos,
        hilo_id: &str,
        sala_id: &str,
        control: Arc<ControlSala>,
        gen: u64,
    ) -> Result<(ConexionSala, PathBuf), String> {
        let reserva = super::salas::ReservaAgenteSala::tomar(sala_id)?;
        let bin = sistema::ruta_codex_sala().ok_or("No encontré el CLI de Codex en este Mac.")?;
        let ws = super::salas::dir_workspace_sala(sala_id)?;
        let codex_home = super::salas::preparar_codex_home_aislado(sala_id)?;
        let perfil = super::salas::construir_perfil_seatbelt_sala(sala_id, None)?;

        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.args(["-p", &perfil])
            .arg(bin)
            .arg("app-server")
            .current_dir(&ws)
            .env_clear()
            .envs(super::salas::entorno_limpio_sandbox("codex"))
            .env("CODEX_HOME", &codex_home);
        let proceso = ProcesoSala::arrancar(&mut cmd, reserva, control.clone())?;
        let sala = self.saludar_sala(app, hilo_id, proceso, control, gen).await?;
        Ok((sala, ws))
    }

    async fn saludar_sala(
        self: &Arc<Self>, app: &EmisorEventos, hilo_id: &str, proceso: ProcesoSala,
        control: Arc<ControlSala>, gen: u64,
    ) -> Result<ConexionSala, String> {
        let pid = proceso.pid();
        let (cortar, cancelado) = oneshot::channel();
        let (tx, rx) = mpsc::channel(128);
        let con = Arc::new(Conexion { tx, pend: Arc::default(), viva: watch::channel(true).0, id_alojado: None });
        let sala = ConexionSala { con: con.clone(), pid, cortar: Some(cortar) };

        let con_lector = con.clone();
        let con_fin = con.clone();
        let yo = self.clone();
        let yo_fin = self.clone();
        let app_lector = app.clone();
        let app_fin = app.clone();
        let hilo_propio = hilo_id.to_owned();
        let hilo_lector = hilo_propio.clone();
        tauri::async_runtime::spawn(proceso.vigilar(
            cancelado,
            rx,
            move |linea| {
                let (yo, app, con, hilo) = (yo.clone(), app_lector.clone(), con_lector.clone(), hilo_lector.clone());
                async move {
                    let Ok(o) = serde_json::from_str::<Value>(&linea) else { return };
                    if o.get("method").is_none() && o.get("id").is_some() {
                        if let Some(tx) = o["id"].as_u64().and_then(|id| con.pend.lock().unwrap().remove(&id)) {
                            let r = if o.get("error").is_some() {
                                Err(o["error"]["message"].as_str().unwrap_or("error de Codex").to_owned())
                            } else {
                                Ok(o["result"].clone())
                            };
                            let _ = tx.send(r);
                        }
                    } else {
                        yo.despachar(&app, &con, &o, Some(&hilo)).await;
                    }
                }
            },
            move |codigo, detalle| {
                con_fin.cerrar();
                {
                    let mut sub_hilos = yo_fin.sub_hilos.lock().unwrap();
                    let mut hilos = yo_fin.hilos.lock().unwrap();
                    let propio = hilos.get(&hilo_propio).and_then(|h| h.con_aislada.as_ref())
                        .is_some_and(|sala| Arc::ptr_eq(&sala.con, &con_fin));
                    if propio {
                        hilos.remove(&hilo_propio);
                        sub_hilos.retain(|_, (padre, _)| padre != &hilo_propio);
                    }
                }
                if control.publicado() {
                    let _ = app_fin.emit("hilo", Envio {
                        hilo: hilo_propio, gen, ev: Evento::Terminado { codigo, detalle },
                    });
                }
            },
        ));
        self.pedir_en(
            &con,
            "initialize",
            json!({ "clientInfo": { "name": "indeev-code", "title": "indeev-code", "version": env!("CARGO_PKG_VERSION") } }),
        )
        .await
        .map_err(|e| format!("Codex sandbox no respondió al saludo: {e}"))?;
        con.tx.send(json!({ "method": "initialized" }).to_string()).await
            .map_err(|_| "Codex sandbox se cerró al saludar")?;
        Ok(sala)
    }

    fn hilo_de_thread(&self, thread: &str) -> Option<(String, u64)> {
        self.hilos.lock().unwrap().iter().find(|(_, h)| h.thread == thread).map(|(k, h)| (k.clone(), h.gen))
    }

    fn sub_de_thread(&self, thread: &str) -> Option<(String, u64, String)> {
        let (padre_hilo, padre_tool) = self.sub_hilos.lock().unwrap().get(thread)?.clone();
        let gen = self.hilos.lock().unwrap().get(&padre_hilo)?.gen;
        Some((padre_hilo, gen, padre_tool))
    }

    async fn despachar(self: &Arc<Self>, app: &EmisorEventos, con_origen: &Arc<Conexion>, o: &Value, hilo_sala: Option<&str>) {
        let metodo = o["method"].as_str().unwrap_or("");
        let p = &o["params"];
        if metodo == "account/rateLimits/updated" {
            let _ = app.emit("codex_cuota", p.clone());
            return;
        }
        let Some(thread) = p["threadId"].as_str().or(p["thread"]["id"].as_str()).or(p["conversationId"].as_str()) else {
            return;
        };
        let (hilo, gen, padre_sub) = if let Some((h, g)) = self.hilo_de_thread(thread) {
            (h, g, None)
        } else if let Some((h, g, tool_id)) = self.sub_de_thread(thread) {
            (h, g, Some(tool_id))
        } else {
            if o.get("id").is_some() {
                let _ = con_origen
                    .tx
                    .send(json!({ "id": o["id"], "error": { "code": -32000, "message": "sin cliente" } }).to_string())
                    .await;
            }
            return;
        };

        if let Some(hilo_sala) = hilo_sala {
            let atribuido = hilo == hilo_sala && self.hilos.lock().unwrap().get(&hilo)
                .and_then(|h| h.con_aislada.as_ref())
                .is_some_and(|sala| Arc::ptr_eq(&sala.con, con_origen));
            if !atribuido {
                return;
            }
        }
        let emitir_raiz = |ev: Evento| {
            let _ = app.emit("hilo", Envio { hilo: hilo.clone(), gen, ev });
        };
        let cierre_compacto = || {
            let ev = self.hilos.lock().unwrap().get_mut(&hilo).filter(|h| h.gen == gen
                && p["turnId"].as_str().is_none_or(|id|h.turno.as_deref()==Some(id)))
                .and_then(|h|h.consumo.compactado());
            if let Some(ev) = ev { emitir_raiz(ev); }
        };
        let emitir = |ev: Evento| {
            let ev = match &padre_sub {
                Some(padre) => Evento::Sub { padre: padre.clone(), ev: Box::new(ev) },
                None => ev,
            };
            let _ = app.emit("hilo", Envio { hilo: hilo.clone(), gen, ev });
        };

        if let Some(id) = o.get("id").filter(|_| !metodo.is_empty()) {
            let rid = con_origen.request_id(id);
            let (nombre, entrada, interaccion) = match metodo {
                "item/commandExecution/requestApproval" | "execCommandApproval" => {
                    let mut entrada = json!({ "command": p["command"], "cwd": p["cwd"], "reason": p["reason"] });
                    if !p["networkApprovalContext"].is_null() || !p["additionalPermissions"].is_null()
                        || !p["proposedNetworkPolicyAmendments"].is_null() || padre_sub.is_some() {
                        entrada["requiereAlcance"] = json!(true);
                    }
                    ("Bash".to_string(), entrada, false)
                }
                "item/fileChange/requestApproval" | "applyPatchApproval" => {
                    ("Edit".to_string(), json!({ "reason": p["reason"], "grantRoot": p["grantRoot"] }), false)
                }
                "item/permissions/requestApproval" => ("Permisos".to_string(), p.clone(), false),
                "item/tool/requestUserInput" => {
                    let qs: Vec<Value> = p["questions"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|q| {
                            json!({
                                "question": q["question"],
                                "header": q["header"],
                                "options": q["options"].as_array().cloned().unwrap_or_default(),
                                "multiSelect": false,
                                "secreto": q["isSecret"] == true
                            })
                        })
                        .collect();
                    ("AskUserQuestion".to_string(), json!({ "questions": qs }), true)
                }

                "mcpServer/elicitation/request" => ("Elicitacion".to_string(), elicitacion(p, &p["serverName"]), true),
                _ => {
                    let _ = con_origen
                        .tx
                        .send(json!({ "id": id, "error": { "code": -32601, "message": "no soportado por indeev-code" } }).to_string())
                        .await;
                    return;
                }
            };
            let solo_persona = super::daemon::peticion_solo_persona(&nombre, interaccion);
            let (es_sala, auto) = {
                let mut hs = self.hilos.lock().unwrap();
                let Some(h) = hs.get_mut(&hilo) else { return };
                h.solicitudes.insert(rid.clone(), (id.clone(), metodo.to_owned(), p.clone()));
                if h.sala_ws.is_some() {
                    (true, false)
                } else {
                    (false, con_origen.id_alojado.is_none() && !solo_persona && nombre != "Permisos" && h.siempre.contains(&nombre))
                }
            };
            if es_sala && !solo_persona {
                let _ = self
                    .responder(
                        &hilo,
                        &rid,
                        Decision {
                            permitir: false,
                            mensaje: Some(
                                "Acción bloqueada por Sandbox duro de Sala Compartida. Usa mcp__sala__listar_aportes y mcp__sala__leer_aporte para leer MISION.md y aportes/*."
                                    .into(),
                            ),
                            ..Default::default()
                        },
                    )
                    .await;
                return;
            }
            if auto {
                let _ = self.responder(&hilo, &rid, Decision { permitir: true, ..Default::default() }).await;
                return;
            }
            let razon = p["reason"].as_str().map(str::to_owned).or_else(|| {
                let net = &p["networkApprovalContext"];
                net["host"].as_str().map(|host| match net["protocol"].as_str() {
                    Some(pr) if !pr.is_empty() => format!("Acceso de red a {host} ({pr})"),
                    _ => format!("Acceso de red a {host}"),
                })
            });
            emitir_raiz(Evento::Permiso {
                request_id: rid,
                nombre,
                entrada,
                descripcion: p["reason"].as_str().map(str::to_owned),
                razon,
                interaccion,
                sugerencias: Value::Null,
            });
            return;
        }

        match metodo {
            "serverRequest/resolved" => {
                let rid = con_origen.request_id(&p["requestId"]);
                let estaba = self.hilos.lock().unwrap().get_mut(&hilo).and_then(|h| h.solicitudes.remove(&rid)).is_some();
                if estaba {
                    emitir_raiz(Evento::PermisoCancelado { request_id: rid });
                }
            }
            "turn/started" => {
                if padre_sub.is_none() {
                    if let Some(h) = self.hilos.lock().unwrap().get_mut(&hilo) {
                        let id = p["turn"]["id"].as_str();
                        if h.turno.as_deref() != id { h.consumo.comenzar(); }
                        h.turno = id.map(str::to_owned);
                        h.rev_turno += 1;
                    }
                }
            }
            "item/agentMessage/delta" => {
                let item = p["itemId"].as_str().unwrap_or("").to_owned();
                let clave = if padre_sub.is_some() { format!("{thread}:{item}") } else { item };
                if padre_sub.is_none() {
                    if let Some(h)=self.hilos.lock().unwrap().get_mut(&hilo).filter(|h|h.gen==gen) {h.consumo.texto();}
                }
                let primero = self.hilos.lock().unwrap().get_mut(&hilo).map(|h| h.con_texto.insert(clave)).unwrap_or(false);
                if primero {
                    emitir(Evento::TextoInicio);
                }
                emitir(Evento::Texto { delta: p["delta"].as_str().unwrap_or("").to_owned() });
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                let d = p["delta"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                emitir(Evento::Pensando { tokens: None, delta: d });
            }
            "item/reasoning/summaryPartAdded" => {
                emitir(Evento::Pensando { tokens: None, delta: Some("\n\n".into()) });
            }
            "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                let id = p["itemId"].as_str().unwrap_or("").to_owned();
                let d = p["delta"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                if !id.is_empty() && d.is_some() {
                    emitir(Evento::HerramientaProgreso { id, delta: d, bytes: None });
                }
            }
            "item/mcpToolCall/progress" => {
                let id = p["itemId"].as_str().unwrap_or("").to_owned();
                let d = p["message"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                if !id.is_empty() && d.is_some() {
                    emitir(Evento::HerramientaProgreso { id, delta: d, bytes: None });
                }
            }
            "item/started" => {
                let it = &p["item"];
                let id = it["id"].as_str().unwrap_or("").to_owned();
                if it["type"] == "contextCompaction" && padre_sub.is_none() {
                    if let Some(h)=self.hilos.lock().unwrap().get_mut(&hilo).filter(|h|h.gen==gen) { h.consumo.iniciar_compactacion(); }
                    emitir_raiz(Evento::Compactando { activo: true });
                } else if it["type"] == "reasoning" {
                    emitir(Evento::Pensando { tokens: None, delta: None });
                } else if let Some((nombre, entrada)) = como_herramienta(it) {
                    if padre_sub.is_none() && nombre == "Agent" {
                        for cid in ids_receptores_collab(it) {
                            self.sub_hilos.lock().unwrap().insert(cid.clone(), (hilo.clone(), id.clone()));
                            emitir_raiz(Evento::Tarea {
                                task_id: cid,
                                tool_use_id: Some(id.clone()),
                                estado: "running".into(),
                                descripcion: it["prompt"].as_str().map(str::to_owned),
                                resumen: None,
                                clase: Some("subagent".into()),
                                segundo_plano: false,
                            });
                        }
                    }
                    emitir(Evento::Herramienta { id, nombre, entrada });
                }
            }
            "item/completed" => {
                let it = &p["item"];
                let id = it["id"].as_str().unwrap_or("").to_owned();
                if it["type"] == "contextCompaction" {
                    if padre_sub.is_none() {
                        cierre_compacto();
                    }
                    return;
                }
                if it["type"] == "agentMessage" {
                    let clave = if padre_sub.is_some() { format!("{thread}:{id}") } else { id.clone() };
                    let ya = self.hilos.lock().unwrap().get(&hilo).map(|h| h.con_texto.contains(&clave)).unwrap_or(true);
                    if !ya {
                        emitir(Evento::TextoInicio);
                        emitir(Evento::Texto { delta: it["text"].as_str().unwrap_or("").to_owned() });
                    }
                } else if let Some((nombre, _)) = como_herramienta(it) {
                    if padre_sub.is_none() && nombre == "Agent" {
                        for cid in ids_receptores_collab(it) {
                            self.sub_hilos.lock().unwrap().insert(cid, (hilo.clone(), id.clone()));
                        }
                    }
                    let sala_ws_hilo = self.hilos.lock().unwrap().get(&hilo).and_then(|h| h.sala_ws.clone());
                    let (texto, error, detalle, imagenes) = como_resultado_completo_con_sandbox(it, sala_ws_hilo.as_deref());
                    emitir(Evento::ResultadoHerramienta { id, texto, error, detalle, imagenes, imagenes_omitidas: 0 });
                }
            }
            "turn/plan/updated" => {
                if padre_sub.is_none() {
                    let pasos: Vec<Value> = p["plan"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|e| {
                            let t = e["step"].as_str().or(e["title"].as_str())?.trim().to_owned();
                            if t.is_empty() {
                                return None;
                            }
                            let est = match e["status"].as_str().unwrap_or("pending") {
                                "completed" | "done" => "done",
                                "inProgress" | "in_progress" | "running" => "in_progress",
                                "failed" | "error" => "failed",
                                "skipped" | "cancelled" => "skipped",
                                _ => "pending",
                            };
                            Some(json!({ "titulo": t, "estado": est }))
                        })
                        .collect();
                    if !pasos.is_empty() {
                        emitir_raiz(Evento::Plan { pasos });
                    }
                }
            }
            "thread/name/updated" => {
                if padre_sub.is_none() {
                    if let Some(t) = p["threadName"].as_str().or(p["name"].as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                        emitir_raiz(Evento::Titulo { titulo: t.to_owned() });
                    }
                }
            }
            "model/rerouted" => {
                if padre_sub.is_none() {
                    if let Some(m) = p["toModel"].as_str().or(p["model"].as_str()).filter(|s| !s.is_empty()) {
                        emitir_raiz(Evento::Modelo { modelo: m.to_owned() });
                    }
                }
            }
            "thread/compacted" => {
                if padre_sub.is_none() {
                    cierre_compacto();
                }
            }
            "thread/tokenUsage/updated" => {
                let last = &p["tokenUsage"]["last"];

                let en_turno = self.hilos.lock().unwrap().get(&hilo).is_some_and(|h| {
                    h.gen == gen && h.turno.as_deref().is_some_and(|id|
                        padre_sub.is_some() || p["turnId"].as_str().is_none_or(|t| t == id))
                });
                if let Some(rt) = last["reasoningOutputTokens"].as_u64().filter(|&n| en_turno && n > 0) {
                    emitir(Evento::Pensando { tokens: Some(rt), delta: None });
                }
                if padre_sub.is_none() {
                    let (usados,ventana) = ocupacion_codex(p);
                    if let Some(h) = self.hilos.lock().unwrap().get_mut(&hilo).filter(|h|h.gen==gen) {
                        if h.turno.is_some() && !en_turno {return;}
                        h.consumo.registrar(&p["tokenUsage"], en_turno, usados);
                    }
                    if let (Some(u), Some(v)) = (usados, ventana.filter(|&w| w > 0)) {
                        emitir_raiz(Evento::Contexto { usados: u, ventana: v, fuente: (!en_turno).then_some("historial") });
                    }
                }
            }
            "turn/completed" => {
                let t = &p["turn"];
                let ok = t["status"] == "completed";
                if let Some(tool_padre) = &padre_sub {
                    self.sub_hilos.lock().unwrap().remove(thread);
                    emitir_raiz(Evento::Tarea {
                        task_id: thread.to_owned(),
                        tool_use_id: Some(tool_padre.clone()),
                        estado: if ok { "completed".into() } else { "failed".into() },
                        descripcion: None,
                        resumen: None,
                        clase: Some("subagent".into()),
                        segundo_plano: false,
                    });
                    return;
                }
                let (tokens, medicion) = {
                    let mut hilos=self.hilos.lock().unwrap();
                    let Some(h)=hilos.get_mut(&hilo).filter(|h|h.gen==gen) else {return};
                    if let (Some(actual),Some(fin))=(h.turno.as_deref(),t["id"].as_str()) {
                        if actual!=fin {return;}
                    }
                    h.turno = None;
                    h.rev_turno += 1;
                    h.con_texto.clear();
                    h.consumo.terminar()
                };
                emitir_raiz(Evento::Turno {
                    ok,
                    texto: None,
                    costo: None,
                    duracion_ms: t["durationMs"].as_u64(),
                    tokens_entrada: tokens.map(|n|n[0]),
                    tokens_salida: tokens.map(|n|n[1]),
                    cache_read_tokens: tokens.map(|n|n[2]),
                    cache_write_tokens: tokens.map(|n|n[3]),
                    medicion: Some(medicion),
                    motivo: (!ok).then(||super::claude::motivo_cuota(&t["error"]["codexErrorInfo"].to_string())).flatten(),
                    error: (!ok).then(|| {
                        t["error"]["message"]
                            .as_str()
                            .unwrap_or(if t["status"] == "interrupted" { "Detenido" } else { "El turno falló" })
                            .to_owned()
                    }),
                });
            }
            "error" => {
                if p["willRetry"] == true {
                    emitir(Evento::Reintento { intento: None, espera_ms: None });
                } else if let Some(msg) = p["error"]["message"].as_str().or(p["message"].as_str()) {
                    emitir_raiz(Evento::Aviso { texto: msg.to_owned(), nivel: "error".into() });
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn iniciar(
        self: &Arc<Self>,
        app: &EmisorEventos,
        hilo: String,
        cwd: String,
        reanudar: Option<String>,
        bifurcar: bool,
        modelo: Option<String>,
        modo: String,
        instrucciones: Option<String>,
        mcp: Option<Value>,
        add_dirs: Vec<String>,
        sala_id_sandbox: Option<String>,
        entorno_shell: Option<Value>,
    ) -> Result<u64, String> {
        if self.hilos.lock().unwrap().contains_key(&hilo) {
            return Err("Este hilo ya tiene una sesión activa".into());
        }
        let es_sala = sala_id_sandbox.is_some();
        let add_dirs = if es_sala { Vec::new() } else { add_dirs };
        let (politica, sandbox, reviewer) = if es_sala {
            ("on-request", "read-only", None)
        } else {
            modo_a_politica(&modo)
        };
        let mut params = json!({ "cwd": cwd, "approvalPolicy": politica, "sandbox": sandbox });
        if let Some(rev) = reviewer {
            params["approvalsReviewer"] = json!(rev);
        }
        if let Some(m) = modelo.filter(|m| !m.is_empty()) {
            params["model"] = json!(m);
        }
        if let Some(i) = instrucciones.filter(|i| !i.is_empty()) {
            params["developerInstructions"] = json!(i);
        }
        let mut cfg = serde_json::Map::new();
        if let Some(mut m) = mcp {
            for spec in m.as_object_mut().into_iter().flat_map(|m| m.values_mut()).filter_map(Value::as_object_mut) {
                spec.entry("tool_timeout_sec").or_insert_with(|| json!(86_400));
            }
            cfg.insert("mcp_servers".into(), m);
        }
        if let Some(entorno) = entorno_shell {
            cfg.insert("allow_login_shell".into(), json!(false));
            cfg.insert("features.shell_snapshot".into(), json!(false));
            cfg.insert("shell_environment_policy.set".into(), entorno);
        }
        if !add_dirs.is_empty() {
            cfg.insert("sandbox_workspace_write".into(), json!({ "writable_roots": add_dirs }));
        }
        if !cfg.is_empty() {
            params["config"] = Value::Object(cfg);
        }
        let arranque_sala = es_sala.then(|| (self.salas.registrar(), self.gen.fetch_add(1, Ordering::Relaxed) + 1_000_000));
        let (con_aislada, sala_ws, con_efectiva) = if let (Some(sid), Some((control, gen))) = (&sala_id_sandbox, &arranque_sala) {
            let (sala, ws) = self.conexion_aislada_sala(app, &hilo, sid, control.clone(), *gen).await?;
            let con = sala.con.clone();
            (Some(sala), Some(ws), con)
        } else if self.habilitado_daemon.is_some() {
            (None, None, self.conexion_compartida_viva().await?)
        } else {
            (None, None, self.conexion(app).await?)
        };
        let cwd = sala_ws.as_ref().map_or(cwd, |ws| ws.to_string_lossy().into_owned());
        if es_sala {
            params["cwd"] = json!(cwd);
        }
        let r = match &reanudar {
            Some(id) => {
                params["threadId"] = json!(id);

                self.pedir_en(&con_efectiva, if bifurcar { "thread/fork" } else { "thread/resume" }, params).await?
            }
            None => self.pedir_en(&con_efectiva, "thread/start", params).await?,
        };
        let thread = r["thread"]["id"].as_str().ok_or("Codex no devolvió el hilo")?.to_owned();
        if bifurcar && reanudar.as_deref() == Some(thread.as_str()) {
            return Err("Codex devolvió el hilo padre al bifurcar".into());
        }
        let gen = arranque_sala.as_ref().map(|(_, gen)| *gen)
            .unwrap_or_else(|| self.gen.fetch_add(1, Ordering::Relaxed) + 1_000_000);
        let instalar = || {
            let mut hilos = self.hilos.lock().unwrap();
            if es_sala && (!*con_efectiva.viva.borrow() || hilos.contains_key(&hilo)) {
                return Err("Codex sandbox se cerró o el hilo ya está activo".into());
            }
            hilos.insert(
                hilo.clone(),
                HiloC {
                    gen,
                    thread: thread.clone(),
                    cwd: cwd.clone(),
                    add_dirs,
                    con_compartida: con_aislada.is_none().then_some(con_efectiva),
                    con_aislada,
                    sala_ws,
                    ..Default::default()
                },
            );
            let _orden_sala = es_sala.then_some(hilos);
            let _ = app.emit(
                "hilo",
                Envio {
                    hilo,
                    gen,
                    ev: Evento::Iniciado { session_id: thread, modelo: r["model"].as_str().map(str::to_owned), cwd: Some(cwd) },
                },
            );
            Ok(gen)
        };
        match arranque_sala {
            Some((control, _)) => control.publicar(instalar),
            None => instalar(),
        }
    }

    pub(crate) fn pid_dedicado(&self,hilo:&str)->Option<u32> {
        self.hilos.lock().unwrap().get(hilo)?.con_aislada.as_ref().map(|sala| sala.pid)
    }

    pub fn activo(&self, hilo: &str) -> bool {
        self.hilos.lock().unwrap().contains_key(hilo)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enviar(
        self: &Arc<Self>,
        app: &EmisorEventos,
        hilo: &str,
        texto: &str,
        imagenes: &[Imagen],
        modelo: Option<String>,
        esfuerzo: Option<String>,
        modo: Option<String>,
        velocidad: Option<String>,
        add_dirs: Option<Vec<String>>,
    ) -> Result<(), String> {
        let (thread, cwd, dirs, con_sala, rev_turno) = {
            let mut hs = self.hilos.lock().unwrap();
            let h = hs.get_mut(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            let sala = h.sala_ws.is_some();
            if !sala {
                if let Some(nuevos) = add_dirs {
                    h.add_dirs = nuevos;
                }
            }
            (h.thread.clone(), h.cwd.clone(), if sala { Vec::new() } else { h.add_dirs.clone() },
                h.con_aislada.as_ref().map(|sala| sala.con.clone()), h.rev_turno)
        };
        let es_sala = con_sala.is_some();
        let mut input = vec![json!({ "type": "text", "text": texto })];
        for i in imagenes {
            input.push(json!({ "type": "image", "url": format!("data:{};base64,{}", i.mime, i.datos) }));
        }
        let mut params = json!({ "threadId": thread, "input": input });
        if let Some(m) = modelo.filter(|m| !m.is_empty()) {
            params["model"] = json!(m);
        }
        if let Some(e) = esfuerzo.filter(|e| !e.is_empty() && e != "auto") {
            params["effort"] = json!(e);
        }

        if let Some(v) = velocidad {
            params["serviceTier"] = if v.is_empty() { json!("default") } else { json!(v) };
        }
        if es_sala {
            params["approvalPolicy"] = json!("untrusted");
            params["sandboxPolicy"] = politica_sandbox_json("read-only", &cwd, &[]);
        } else if let Some(m) = modo {
            let (pol, sb, rev) = modo_a_politica(&m);
            params["approvalPolicy"] = json!(pol);
            params["sandboxPolicy"] = politica_sandbox_json(sb, &cwd, &dirs);
            if let Some(r) = rev {
                params["approvalsReviewer"] = json!(r);
            }
        } else if !dirs.is_empty() {
            params["sandboxPolicy"] = politica_sandbox_json("workspace-write", &cwd, &dirs);
        }
        let con_h = match con_sala {
            Some(con) => con,
            None => self.conexion_de_hilo(app, hilo).await?,
        };
        let r = self.pedir_en(&con_h, "turn/start", params).await?;
        if let Some(h) = self.hilos.lock().unwrap().get_mut(hilo).filter(|h| h.rev_turno == rev_turno) {
            if let Some(id) = r["turn"]["id"].as_str() {
                if h.turno.as_deref()!=Some(id) { h.consumo.comenzar(); }
                h.turno=Some(id.to_owned());
            }
        }
        Ok(())
    }

    pub async fn guiar(self: &Arc<Self>, app: &EmisorEventos, hilo: &str, texto: &str, imagenes: &[Imagen]) -> Result<bool, String> {
        let (thread, turno, con_sala) = self
            .hilos
            .lock()
            .unwrap()
            .get(hilo)
            .map(|h| (h.thread.clone(), h.turno.clone(), h.con_aislada.as_ref().map(|sala| sala.con.clone())))
            .ok_or("La sesión de este hilo ya no está activa")?;
        let Some(turno) = turno else { return Ok(false) };
        let mut input = vec![json!({ "type": "text", "text": texto })];
        for i in imagenes {
            input.push(json!({ "type": "image", "url": format!("data:{};base64,{}", i.mime, i.datos) }));
        }
        let con_h = match con_sala {
            Some(con) => con,
            None => self.conexion_de_hilo(app, hilo).await?,
        };
        self.pedir_en(&con_h, "turn/steer", json!({ "threadId": thread, "expectedTurnId": turno, "input": input }))
            .await
            .map(|_| true)
    }

    pub async fn responder(&self, hilo: &str, rid: &str, d: Decision) -> Result<(), String> {
        let (id, metodo, params, con) = {
            let mut hs = self.hilos.lock().unwrap();
            let h = hs.get_mut(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            if let (true, Some(n)) = (d.permitir, d.siempre.clone()) {
                if n != "Permisos" {
                    h.siempre.insert(n);
                }
            }
            let (id, metodo, params) = h.solicitudes.remove(rid).ok_or("Esa solicitud ya no está pendiente")?;
            let con = h.con_aislada.as_ref().map(|sala| sala.con.clone()).or_else(|| h.con_compartida.clone());
            (id, metodo, params, con.ok_or("Codex no tiene conexión")?)
        };
        let resultado = if metodo == "item/tool/requestUserInput" {
            let e = d.entrada.clone().unwrap_or(Value::Null);
            let mut answers = serde_json::Map::new();
            for q in params["questions"].as_array().cloned().unwrap_or_default() {
                let k = q["question"].as_str().unwrap_or("");
                let lista: Vec<String> = if !d.permitir {
                    vec![]
                } else if let Some(a) = e["respuestas"][k].as_array() {
                    a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
                } else {
                    e["answers"][k].as_str().filter(|r| !r.is_empty()).map(|r| vec![r.to_owned()]).unwrap_or_default()
                };
                answers.insert(q["id"].as_str().unwrap_or("").to_owned(), json!({ "answers": lista }));
            }
            json!({ "answers": answers })
        } else if metodo == "mcpServer/elicitation/request" {
            respuesta_elicitacion(&d)
        } else if metodo == "item/permissions/requestApproval" {
            let mut r = json!({ "permissions": if d.permitir { params["permissions"].clone() } else { json!({}) } });
            if d.permitir && d.siempre.is_some() {
                r["scope"] = json!("session");
            }
            r
        } else {
            let dec = if !d.permitir { "decline" } else if d.siempre.is_some() { "acceptForSession" } else { "accept" };
            let dec = if metodo == "execCommandApproval" || metodo == "applyPatchApproval" {
                match dec {
                    "decline" => "denied",
                    "acceptForSession" => "approved_for_session",
                    _ => "approved",
                }
            } else {
                dec
            };
            json!({ "decision": dec })
        };
        if !*con.viva.borrow() { return Err("Codex se cerró".into()); }
        con.tx.send(json!({ "id": id, "result": resultado }).to_string()).await.map_err(|_| "Codex se cerró".into())
    }

    pub async fn interrumpir(self: &Arc<Self>, app: &EmisorEventos, hilo: &str) -> Result<(), String> {
        let (thread, turno, con_sala) = self
            .hilos
            .lock()
            .unwrap()
            .get(hilo)
            .map(|h| (h.thread.clone(), h.turno.clone(), h.con_aislada.as_ref().map(|sala| sala.con.clone())))
            .ok_or("La sesión de este hilo ya no está activa")?;
        let Some(turno) = turno else { return Ok(()) };
        let con_h = match con_sala {
            Some(con) => con,
            None => self.conexion_de_hilo(app, hilo).await?,
        };
        self.pedir_en(&con_h, "turn/interrupt", json!({ "threadId": thread, "turnId": turno })).await.map(|_| ())
    }

    pub fn cerrar(self: &Arc<Self>, hilo: &str) {
        if let Some(mut h) = self.retirar_hilo(hilo) {
            if let Some(sala) = &mut h.con_aislada {
                sala.cerrar();
            } else {
                let yo = self.clone();
                tauri::async_runtime::spawn(async move { let _ = yo.desuscribir(h).await; });
            }
        }
    }

    fn retirar_hilo(&self, hilo: &str) -> Option<HiloC> {
        self.sub_hilos.lock().unwrap().retain(|_, (h, _)| h != hilo);
        self.hilos.lock().unwrap().remove(hilo)
    }

    pub(super) async fn cerrar_hilo_alojado(&self, hilo: &str) -> Result<(), String> {
        match self.retirar_hilo(hilo) {
            Some(h) => self.desuscribir(h).await,
            None => Ok(()),
        }
    }

    async fn desuscribir(&self, h: HiloC) -> Result<(), String> {
        if let Some(mut sala) = h.con_aislada {
            sala.cerrar();
        } else if let Some(c) = h.con_compartida {
            if let Some(t) = h.turno {
                let _ = self.pedir_en(&c, "turn/interrupt", json!({ "threadId": h.thread, "turnId": t })).await;
            }
            self.pedir_en(&c, "thread/unsubscribe", json!({ "threadId": h.thread })).await?;
        }
        Ok(())
    }

    pub fn cerrar_todo(self: &Arc<Self>) {
        self.salas.cerrar_todo(|| {
            self.sub_hilos.lock().unwrap().clear();
            for (_, mut hilo) in self.hilos.lock().unwrap().drain() {
                if let Some(sala) = &mut hilo.con_aislada {
                    sala.cerrar();
                }
            }
        });
        let p = self.pid.swap(0, Ordering::SeqCst);
        if p > 1 {
            sistema::matar_grupo_proceso(p, true);
        }
    }

    pub async fn reiniciar(self: &Arc<Self>, app: &EmisorEventos) -> Result<Value, String> {
        {
            let mut g = self.con.lock().await;
            *g = None;
        }
        let p = self.pid.swap(0, Ordering::SeqCst);
        if p > 1 {
            sistema::matar_grupo_proceso(p, true);
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        let t0 = std::time::Instant::now();
        let con = self.conexion(app).await?;
        let cuenta = self.pedir_en(&con, "account/read", json!({})).await.ok();
        let latencia_ms = t0.elapsed().as_millis() as u64;
        Ok(json!({
            "ok": true,
            "pid": self.pid.load(Ordering::SeqCst),
            "latenciaMs": latencia_ms,
            "cuenta": cuenta,
        }))
    }

    pub async fn salud(self: &Arc<Self>, app: &EmisorEventos) -> Value {
        if sistema::ruta_bin("codex").is_none() {
            return json!({ "instalado": false, "vivo": false });
        }
        let t0 = std::time::Instant::now();
        match tokio::time::timeout(Duration::from_secs(4), self.pedir(app, "account/read", json!({}))).await {
            Ok(Ok(r)) => json!({
                "instalado": true,
                "vivo": true,
                "pid": self.pid.load(Ordering::SeqCst),
                "latenciaMs": t0.elapsed().as_millis() as u64,
                "autenticado": !r["account"].is_null()
                    || super::extras::secreto_hay("api:openai")
                    || sistema::home().join(".codex/auth.json").is_file(),
            }),
            Ok(Err(e)) => json!({
                "instalado": true,
                "vivo": false,
                "error": e,
            }),
            Err(_) => json!({
                "instalado": true,
                "vivo": false,
                "error": "Tiempo de espera agotado (4 s) consultando codex app-server",
            }),
        }
    }

    pub async fn renombrar(self: &Arc<Self>, app: &EmisorEventos, thread: &str, nombre: &str) -> Result<(), String> {
        self.pedir(app, "thread/name/set", json!({ "threadId": thread, "name": nombre })).await.map(|_| ())
    }

    pub async fn archivar(self: &Arc<Self>, app: &EmisorEventos, thread: &str) -> Result<(), String> {
        self.pedir(app, "thread/archive", json!({ "threadId": thread })).await.map(|_| ())
    }

    pub(crate) async fn solicitar_compactacion_alojada(self: &Arc<Self>, app: &EmisorEventos, hilo: &str)
        -> Result<oneshot::Receiver<Result<Value, String>>, String> {
        let con = self.conexion_de_hilo(app, hilo).await?;
        let thread = self.hilos.lock().unwrap().get(hilo).map(|h| h.thread.clone()).ok_or("Sesión inactiva")?;
        self.iniciar_peticion(&con, "thread/compact/start", json!({"threadId":thread})).await.map(|(_, rx)| rx)
    }

    pub async fn compactar(self: &Arc<Self>, app: &EmisorEventos, hilo: &str) -> Result<(), String> {
        let thread = self.hilos.lock().unwrap().get(hilo).map(|h| h.thread.clone()).ok_or("La sesión de este hilo ya no está activa")?;
        self.pedir(app, "thread/compact/start", json!({ "threadId": thread })).await.map(|_| ())
    }

    pub async fn revisar(self: &Arc<Self>, app: &EmisorEventos, hilo: &str) -> Result<(), String> {
        let thread = self.hilos.lock().unwrap().get(hilo).map(|h| h.thread.clone()).ok_or("La sesión de este hilo ya no está activa")?;
        self.pedir(app, "review/start", json!({ "threadId": thread, "target": { "type": "uncommittedChanges" } }))
            .await
            .map(|_| ())
    }

    pub async fn revertir(self: &Arc<Self>, app: &EmisorEventos, hilo: &str, turnos: u32) -> Result<(), String> {
        let thread = self.hilos.lock().unwrap().get(hilo).map(|h| h.thread.clone()).ok_or("La sesión de este hilo ya no está activa")?;
        self.pedir(app, "thread/revert", json!({ "threadId": thread, "numTurns": turnos.max(1) })).await.map(|_| ())
    }

    pub async fn listar(self: &Arc<Self>, app: &EmisorEventos) -> Result<Vec<Value>, String> {
        let conexion = if self.habilitado_daemon.is_some() {
            self.conexion_compartida_viva().await?
        } else {
            self.conexion(app).await?
        };
        Self::listar_paginas(|params| self.pedir_en(&conexion, "thread/list", params)).await
    }

    async fn listar_paginas<F>(mut pedir: impl FnMut(Value) -> F) -> Result<Vec<Value>, String>
    where F: std::future::Future<Output = Result<Value, String>> {
        let mut lista = Vec::new();
        let mut vistos = HashSet::new();
        let mut cursores = HashSet::new();
        let mut params = json!({"limit": 100, "sortKey": "updated_at"});

        for _ in 0..100 {
            let r = pedir(params.clone()).await?;
            let pagina = r["data"].as_array().ok_or("Índice de Codex incompleto")?;
            lista.extend(pagina.iter()
                .filter(|t| t["ephemeral"] != true && t["parentThreadId"].is_null()
                    && t["id"].as_str().is_some_and(|id| !id.is_empty() && vistos.insert(id.to_owned())))
                .map(|t| {
                    let titulo = t["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| {
                        t["preview"].as_str().unwrap_or("Chat de Codex").lines().next().unwrap_or("").chars().take(80).collect()
                    });
                    json!({
                        "id": t["id"], "archivo": "", "cwd": t["cwd"], "titulo": titulo,
                        "primero": t["preview"], "ultimo": "", "modificado": t["updatedAt"].as_i64().unwrap_or(0) * 1000,
                        "proveedor": "codex", "modelo": t["model"], "esfuerzo": t["reasoningEffort"]
                    })
                }));
            let cursor = match &r["nextCursor"] {
                Value::Null => return Ok(lista),
                Value::String(s) if s.is_empty() => return Ok(lista),
                Value::String(s) => s,
                _ => return Err("Cursor de Codex inválido".into()),
            };
            if !cursores.insert(cursor.to_owned()) { return Err("Codex repitió el cursor de conversaciones".into()); }
            params["cursor"] = json!(cursor);
        }
        Err("El índice de Codex excede el límite de páginas".into())
    }

    pub async fn transcripcion(self: &Arc<Self>, app: &EmisorEventos, thread: &str) -> Result<Vec<Value>, String> {
        let r = self.pedir(app, "thread/read", json!({ "threadId": thread, "includeTurns": true })).await?;
        let mut out = Vec::new();
        let modelo_hilo = r["thread"]["model"].as_str();
        let turnos = r["thread"]["turns"].as_array().map(Vec::as_slice).unwrap_or_default();
        let pendientes: HashSet<_> = turnos.iter().filter(|t| {
            t["items"].as_array().into_iter().flatten().any(|it| {
                it["type"] == "userMessage" && it["startedAtMs"].as_u64().is_none()
            })
        }).filter_map(|t| t["id"].as_str().map(str::to_owned)).collect();
        let mut fechas = match r["thread"]["path"].as_str().filter(|_| !pendientes.is_empty()) {
            Some(ruta) => {
                let (ruta, hilo) = (PathBuf::from(ruta), thread.to_owned());
                tokio::task::spawn_blocking(move || fechas_de_rollout(&ruta, &hilo, pendientes))
                    .await.ok().flatten().unwrap_or_default()
            }
            None => HashMap::new(),
        };
        for t in turnos {
            let modelo_turno = t["model"].as_str().or(modelo_hilo);
            for it in t["items"].as_array().cloned().unwrap_or_default() {
                match it["type"].as_str().unwrap_or("") {
                    "userMessage" => {
                        let texto = texto_usuario(&it);
                        let ts_rollout = t["id"].as_str().and_then(|id| fechas.get_mut(id)).and_then(|f| {
                            let i = f.iter().position(|(original, _)| original == &texto)?;
                            Some(f.remove(i)?.1)
                        });
                        let ts = it["startedAtMs"].as_u64().or(ts_rollout).or_else(|| it["completedAtMs"].as_u64())
                            .or_else(|| t["startedAt"].as_u64().and_then(|s| s.checked_mul(1000)));
                        out.push(json!({ "rol": "usuario", "texto": texto, "ts": ts }));
                    }
                    "agentMessage" => {
                        let cierre = cierre_nativo(t, &it);
                        out.push(json!({ "rol": "asistente", "texto": it["text"], "modelo": modelo_turno,
                            "sesionNativa": thread, "cierreNativoMs": cierre }));
                    }
                    "contextCompaction" => out.push(json!({ "rol": "compactado" })),
                    _ => {
                        if let Some((nombre, entrada)) = como_herramienta(&it) {
                            let (texto, error, detalle, imagenes) = como_resultado_completo(&it);
                            out.push(json!({
                                "rol": "herramienta",
                                "id": it["id"],
                                "nombre": nombre,
                                "entrada": entrada,
                                "resultado": texto,
                                "error": error,
                                "detalle": detalle,
                                "imagenes": imagenes,
                            }));
                        }
                    }
                }
            }
        }

        const MAX: usize = 1500;
        if out.len() > MAX {
            let quitados = out.len() - MAX;
            out.drain(..quitados);
            out.insert(
                0,
                json!({ "rol": "sistema", "texto": format!("Este chat es muy largo: se muestran sus últimos {MAX} elementos ({quitados} anteriores no se cargaron).") }),
            );
        }
        Ok(out)
    }
}

fn cierre_nativo(turno: &Value, item: &Value) -> Option<u64> {
    if turno["status"] != "completed" || item["phase"] == "commentary" {
        return None;
    }

    item["completedAtMs"].as_u64()
        .or_else(|| turno["completedAtMs"].as_u64())
        .or_else(|| turno["completedAt"].as_u64()?.checked_mul(1000)?.checked_add(999))
}
