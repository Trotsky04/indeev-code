//! Supervisor de sesiones de Claude Code en modo stream-json.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use super::emisor::EmisorEventos;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};

use super::contenido::{self, Imagen};
use super::sistema;

pub(super) mod sala;
pub(super) use sala::{PLAZO_VENCIDO as SALA_PLAZO_APAGADO, REVOCADO as SALA_PROXY_REVOCADO};

#[derive(Serialize, Clone)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Evento {
    Iniciado { session_id: String, modelo: Option<String>, cwd: Option<String> },
    TextoInicio,
    Texto { delta: String },
    Pensando {
        tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
    },
    Modelo { modelo: String },
    Herramienta { id: String, nombre: String, entrada: Value },
    HerramientaProgreso {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        bytes: Option<usize>,
    },
    ResultadoHerramienta {
        id: String,
        texto: String,
        error: bool,
        detalle: Option<Value>,
        imagenes: Vec<Imagen>,
        imagenes_omitidas: usize,
    },

    Sub { padre: String, ev: Box<Evento> },

    MensajeCompleto { rol: String, texto: String },

    Tarea {
        task_id: String,
        tool_use_id: Option<String>,
        estado: String,
        descripcion: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resumen: Option<String>,
        clase: Option<String>,
        segundo_plano: bool,
    },
    Permiso {
        request_id: String,
        nombre: String,
        entrada: Value,
        descripcion: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        razon: Option<String>,
        interaccion: bool,
        sugerencias: Value,
    },
    PermisoCancelado { request_id: String },
    Comandos { lista: Vec<Value> },

    Plan { pasos: Vec<Value> },

    Titulo { titulo: String },

    Modo { modo: String },

    McpEstado { servidores: Vec<Value> },

    Contexto { usados: u64, ventana: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        fuente: Option<&'static str>,
    },

    Compactando { activo: bool },

    Compactado { antes: Option<u64>, despues: Option<u64>, #[serde(skip_serializing_if="Option::is_none")] latencia_ms: Option<u64> },

    Aviso { texto: String, nivel: String },
    Turno {
        ok: bool,
        texto: Option<String>,
        costo: Option<f64>,
        #[serde(skip_serializing_if="Option::is_none")]
        medicion: Option<super::telemetria::Medicion>,
        duracion_ms: Option<u64>,
        tokens_entrada: Option<u64>,
        tokens_salida: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_read_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_write_tokens: Option<u64>,
        error: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        motivo: Option<&'static str>,
    },
    Reintento { intento: Option<u64>, espera_ms: Option<u64> },

    Leido { uuid: String },
    Terminado { codigo: Option<i32>, detalle: Option<String> },
}

pub(super) fn motivo_cuota(codigo:&str)->Option<&'static str> {
    let c=codigo.to_ascii_lowercase();
    ["usage_limit_exceeded","usagelimitexceeded","quota_exceeded","quotaexceeded","resource_exhausted",
        "rate_limit_error","insufficient_quota","quota_exhausted"].iter().any(|nombre|c.contains(nombre)).then_some("cuota")
}

fn mensaje_limite_claude(texto: &str) -> bool {
    let t = texto.trim().to_ascii_lowercase().replace('’', "'");
    let t = t.strip_prefix("api error: ").unwrap_or(&t);
    let Some(resto) = t.strip_prefix("you've hit your ") else { return false };

    ["weekly limit", "5-hour limit", "session limit", "fable limit",
        "opus limit", "sonnet limit"].iter().any(|v| resto.strip_prefix(v)
            .is_some_and(|s| s.is_empty() || s.starts_with([' ', '·', '.', ';', ':'])))
        || (resto.starts_with("monthly spend limit") &&
            ["weekly", "5-hour", "session", "fable", "opus", "sonnet"].iter()
                .any(|v| resto.contains(&format!("your {v} limit resets"))))
}

#[derive(Default)]
struct LimiteClaude {
    rechazo: bool,
}
impl LimiteClaude {
    fn observar(&mut self, o: &Value) -> bool {
        if o["parent_tool_use_id"].is_string() { return false; }
        match o["type"].as_str() {
            Some("rate_limit_event") => {
                let info = &o["rate_limit_info"];
                self.rechazo = info["status"] == "rejected" &&
                    info["rateLimitType"].as_str().or_else(|| info["rate_limit_type"].as_str())
                        .is_some_and(|t| t=="five_hour" || t=="seven_day" || t.starts_with("seven_day_"));
            }
            Some("assistant") if o["isApiErrorMessage"] == true => {
                self.rechazo |= o["error"] == "rate_limit" && o["quotaLimits"]["status"] == "rejected"
                    && o["quotaLimits"]["rateLimitType"] != "overage";
            }
            Some("assistant") | Some("system") if o["subtype"]=="init" || o["type"]=="assistant" => self.rechazo = false,
            Some("result") => return std::mem::take(&mut self.rechazo),
            _ => {}
        }
        false
    }
}

#[derive(Serialize, Clone)]
pub struct Envio {
    pub hilo: String,
    pub gen: u64,
    pub ev: Evento,
}

impl Envio {
    fn para_claude(&self, trama: &Value) -> Result<Value, serde_json::Error> {
        let mut salida = serde_json::to_value(self)?;
        if let Evento::Turno { ok: false, error: Some(detalle), .. } = &self.ev {
            use super::telemetria::{sanitizar_json, sanitizar_texto};

            let texto_cuota = trama["result"].as_str().map(sanitizar_texto)
                .or_else(|| {
                    let errores: Vec<Value> = trama["errors"].as_array()?.iter()
                        .map(sanitizar_json).collect();
                    Some(format!("{errores:?}"))
                })
                .unwrap_or_else(|| sanitizar_texto(trama["subtype"].as_str().unwrap_or("error")));
            if &texto_cuota != detalle {
                salida["ev"]["error_cuota"] = json!(texto_cuota);
            }
        }
        Ok(salida)
    }
}

struct Hilo {
    gen: u64,
    pid: Option<u32>,
    mcp_cfg: Option<std::path::PathBuf>,
    es_sala_sandbox: bool,
    entrada: mpsc::Sender<String>,
    cortar: Option<oneshot::Sender<()>>,
    salida_sala: Option<watch::Receiver<bool>>,
    session_id: Arc<Mutex<Option<String>>>,
    siempre: Arc<Mutex<HashSet<String>>>,
    pendientes: Arc<Mutex<HashMap<String, SolicitudPermiso>>>,
}

impl Hilo {
    fn apagar_sala(&mut self) -> Option<watch::Receiver<bool>> {
        let salida = self.salida_sala.clone()?;
        if let Some(cortar) = self.cortar.take() {
            let _ = cortar.send(());
        }
        Some(salida)
    }
}

#[derive(Default)]
pub struct Supervisor {
    hilos: Mutex<HashMap<String, Hilo>>,
    gen: AtomicU64,
    ctl: AtomicU64,
}

pub struct Arranque {
    pub cwd: String,
    pub reanudar: Option<String>,
    pub bifurcar: bool,
    pub modelo: Option<String>,
    pub modo: String,

    pub esfuerzo: Option<String>,

    pub rapido: bool,

    pub extra: Vec<String>,

    pub env: Vec<(String, String)>,

    pub mcp_cfg: Option<std::path::PathBuf>,

    pub sala_id_sandbox: Option<String>,
    pub red_sala: Option<RedClaudeSala>,
}

pub struct RedClaudeSala {
    pub raiz: std::path::PathBuf,
    pub proxy: u16,
    pub socket_mcp: std::path::PathBuf,
    pub socket_daemon: std::path::PathBuf,
    pub(crate) plazo_local: Option<Arc<AtomicBool>>,
}

fn ocultar_oauth_sala<'a>(texto: &'a str, token: Option<&str>) -> std::borrow::Cow<'a, str> {
    match token {
        Some(token) if texto.contains(token) => texto.replace(token, "[credencial de sala]").into(),
        _ => texto.into(),
    }
}

fn comando_claude_sala(
    sid: &str, red: &RedClaudeSala, arranque: &Arranque, binario: &std::path::Path,
    args: &[String], token: &str,
) -> Result<Command, String> {
    let perfil = super::salas::perfil_claude_sala(
        sid, &red.raiz, arranque.mcp_cfg.as_deref(), red.proxy, &red.socket_mcp,
    )?;
    let env = super::salas::entorno_claude_sala(&red.raiz, red.proxy, token)?;
    let mut comando = Command::new("/usr/bin/sandbox-exec");
    comando.args(["-p", &perfil]).arg(binario).args(args);
    comando.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    comando.envs(arranque.env.iter().filter(|(k, _)| matches!(k.as_str(), "GESTOR_HILO" | "MCP_TOOL_TIMEOUT"))
        .map(|(k, v)| (k, v)));
    Ok(comando)
}

fn traducir(o: &Value) -> Vec<Evento> {
    if let Some(padre) = o["parent_tool_use_id"].as_str() {
        let mut copia = o.clone();
        copia["parent_tool_use_id"] = Value::Null;
        let mut internos = traducir(&copia);

        if o["type"] == "stream_event" {
            return internos
                .into_iter()
                .filter(|ev| matches!(ev, Evento::TextoInicio | Evento::Texto { .. } | Evento::Pensando { .. } | Evento::Herramienta { .. }))
                .map(|ev| Evento::Sub { padre: padre.to_owned(), ev: Box::new(ev) })
                .collect();
        }

        let rol = match o["type"].as_str() { Some("assistant") => Some("asistente"), Some("user") => Some("usuario"), _ => None };
        if let (Some(rol), Some(bloques)) = (rol, o["message"]["content"].as_array()) {
            let texto: Vec<&str> = bloques.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
            if !texto.is_empty() {
                internos.insert(0, Evento::MensajeCompleto { rol: rol.into(), texto: texto.join("\n\n") });
            }
        } else if let (Some("usuario"), Some(t)) = (rol, o["message"]["content"].as_str()) {
            internos.insert(0, Evento::MensajeCompleto { rol: "usuario".into(), texto: t.to_owned() });
        }
        return internos.into_iter().map(|ev| Evento::Sub { padre: padre.to_owned(), ev: Box::new(ev) }).collect();
    }
    let mut out = Vec::new();
    match o["type"].as_str() {
        Some("system") => match o["subtype"].as_str() {
            Some("init") => {
                out.push(Evento::Iniciado {
                    session_id: o["session_id"].as_str().unwrap_or_default().to_owned(),
                    modelo: o["model"].as_str().map(str::to_owned),
                    cwd: o["cwd"].as_str().map(str::to_owned),
                });
                if let Some(cs) = o["slash_commands"].as_array() {
                    let lista = cs.iter().filter_map(|c| c.as_str()).map(|n| json!({ "name": n })).collect();
                    out.push(Evento::Comandos { lista });
                }
                if let Some(ms) = o["mcp_servers"].as_array() {
                    let servidores: Vec<Value> = ms
                        .iter()
                        .filter_map(|s| {
                            let nom = s["name"].as_str()?;
                            Some(json!({ "nombre": nom, "estado": s["status"].as_str().unwrap_or("connected"), "error": s["error"] }))
                        })
                        .collect();
                    if !servidores.is_empty() {
                        out.push(Evento::McpEstado { servidores });
                    }
                }
                if let Some(pm) = o["permissionMode"].as_str().filter(|s| !s.is_empty()) {
                    out.push(Evento::Modo { modo: pm.to_owned() });
                }
            }
            Some("commands_changed") => {
                if let Some(cs) = o["commands"].as_array() {
                    let lista = cs
                        .iter()
                        .map(|c| json!({ "name": c["name"], "description": c["description"], "argumentHint": c["argumentHint"] }))
                        .collect();
                    out.push(Evento::Comandos { lista });
                }
            }
            Some(st @ ("task_started" | "task_progress" | "task_updated" | "task_notification")) => {
                let estado = match st {
                    "task_started" => "corriendo".to_owned(),
                    "task_progress" => "corriendo".to_owned(),
                    _ => o["status"].as_str().or(o["patch"]["status"].as_str()).unwrap_or("actualizada").to_owned(),
                };
                out.push(Evento::Tarea {
                    task_id: o["task_id"].as_str().unwrap_or_default().to_owned(),
                    tool_use_id: o["tool_use_id"].as_str().map(str::to_owned),
                    estado,
                    descripcion: o["description"].as_str().map(str::to_owned),
                    resumen: o["summary"].as_str().map(str::to_owned),
                    clase: o["subagent_type"].as_str().or(o["task_type"].as_str()).map(str::to_owned),
                    segundo_plano: o["is_background"] == true,
                });
            }
            Some("status") => {
                if let Some(pm) = o["permissionMode"].as_str().filter(|s| !s.is_empty()) {
                    out.push(Evento::Modo { modo: pm.to_owned() });
                }
                if o["status"].as_str() == Some("compacting") {
                    out.push(Evento::Compactando { activo: true });
                } else if o.get("status").is_some_and(Value::is_null) {
                    out.push(Evento::Compactando { activo: false });
                }
            }
            Some("compact_boundary") => {
                let m = &o["compact_metadata"];
                out.push(Evento::Compactado {
                    latencia_ms: m["duration_ms"].as_u64(),
                    antes: m["pre_tokens"].as_u64().or(o["pre_tokens"].as_u64()),
                    despues: m["post_tokens"].as_u64().or(o["post_tokens"].as_u64()),
                });
            }
            Some("permission_denied") => {
                let herr = o["tool_name"].as_str().or(o["tool"].as_str()).unwrap_or("acción");
                let raz = o["reason"].as_str().or(o["decision_reason"].as_str()).unwrap_or("bloqueada por política de permisos");
                out.push(Evento::Aviso { texto: format!("Permiso denegado automáticamente ({herr}): {raz}"), nivel: "aviso".into() });
            }
            Some("session_title_changed") => {
                if let Some(t) = o["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push(Evento::Titulo { titulo: t.to_owned() });
                }
            }
            Some("thinking_tokens") => out.push(Evento::Pensando { tokens: o["estimated_tokens"].as_u64(), delta: None }),
            Some("api_retry") => out.push(Evento::Reintento {
                intento: o["attempt"].as_u64(),
                espera_ms: o["retry_delay_ms"].as_u64(),
            }),
            _ => {}
        },
        Some("stream_event") => {
            if o["parent_tool_use_id"].is_string() {
                return out;
            }
            let ev = &o["event"];
            match ev["type"].as_str() {
                Some("message_start") => {
                    if let Some(m) = ev["message"]["model"].as_str().filter(|m| !m.is_empty() && !m.starts_with('<')) {
                        out.push(Evento::Modelo { modelo: m.to_owned() });
                    }
                }
                Some("content_block_start") => match ev["content_block"]["type"].as_str() {
                    Some("text") => out.push(Evento::TextoInicio),
                    Some("thinking") => out.push(Evento::Pensando { tokens: None, delta: None }),
                    Some("tool_use") => {
                        let id = ev["content_block"]["id"].as_str().unwrap_or_default().to_owned();
                        let nombre = ev["content_block"]["name"].as_str().unwrap_or("?").to_owned();
                        if !id.is_empty() {
                            out.push(Evento::Herramienta {
                                id,
                                nombre,
                                entrada: json!({ "__preparando": true }),
                            });
                        }
                    }
                    _ => {}
                },
                Some("content_block_delta") => match ev["delta"]["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(t) = ev["delta"]["text"].as_str() {
                            out.push(Evento::Texto { delta: t.to_owned() });
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = ev["delta"]["thinking"].as_str().filter(|s| !s.is_empty()) {
                            out.push(Evento::Pensando { tokens: None, delta: Some(t.to_owned()) });
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        Some("assistant") => {
            if let Some(bloques) = o["message"]["content"].as_array() {
                for b in bloques.iter().filter(|b| b["type"] == "tool_use") {
                    out.push(Evento::Herramienta {
                        id: b["id"].as_str().unwrap_or_default().to_owned(),
                        nombre: b["name"].as_str().unwrap_or("?").to_owned(),
                        entrada: b["input"].clone(),
                    });
                }
            }
            if let Some(m) = o["message"]["model"].as_str().filter(|m| !m.is_empty() && !m.starts_with('<')) {
                out.push(Evento::Modelo { modelo: m.to_owned() });
            }
        }
        Some("user") if o["isReplay"] == true => {
            if let Some(u) = o["uuid"].as_str() {
                out.push(Evento::Leido { uuid: u.to_owned() });
            }
        }
        Some("user") => {
            if let Some(bloques) = o["message"]["content"].as_array() {
                let resultados: Vec<&Value> = bloques.iter().filter(|b| b["type"] == "tool_result").collect();
                let unico = resultados.len() == 1;
                for b in resultados {
                    let (imagenes, imagenes_omitidas) = contenido::imagenes_de(&b["content"]);
                    out.push(Evento::ResultadoHerramienta {
                        id: b["tool_use_id"].as_str().unwrap_or_default().to_owned(),
                        texto: contenido::texto_resultado(&b["content"]),
                        error: b["is_error"] == true,

                        detalle: if unico { contenido::detalle_de(&o["tool_use_result"]) } else { None },
                        imagenes,
                        imagenes_omitidas,
                    });
                }
            }
        }
        Some("result") => {
            let ok = o["subtype"] == "success" && o["is_error"] != true;

            let (tok_in, tok_out, cache_read, cache_write) = if let Some(mu) = o["modelUsage"].as_object().filter(|m| !m.is_empty()) {
                let (mut si, mut so, mut cr, mut cw_t) = (0u64, 0u64, 0u64, 0u64);
                for v in mu.values() {
                    let c_crea = v["cacheCreationInputTokens"].as_u64().unwrap_or(0);
                    let c_lee = v["cacheReadInputTokens"].as_u64().unwrap_or(0);
                    let inp = v["inputTokens"].as_u64().unwrap_or(0) + c_crea + c_lee;
                    let out_t = v["outputTokens"].as_u64().unwrap_or(0);
                    si += inp;
                    so += out_t;
                    cr += c_lee;
                    cw_t += c_crea;
                }
                (Some(si), Some(so), Some(cr), Some(cw_t))
            } else {
                let u = &o["usage"];
                let c_crea = u["cache_creation_input_tokens"].as_u64();
                let c_lee = u["cache_read_input_tokens"].as_u64();
                let entrada = [u["input_tokens"].as_u64(), c_crea, c_lee];
                (
                    entrada.iter().any(Option::is_some).then(|| entrada.iter().flatten().sum()),
                    u["output_tokens"].as_u64(),
                    c_lee,
                    c_crea,
                )
            };
            out.push(Evento::Turno {
                ok,
                texto: o["result"].as_str().filter(|_| ok).map(str::to_owned),
                costo: o["total_cost_usd"].as_f64(),
                medicion: None,
                duracion_ms: o["duration_ms"].as_u64(),
                tokens_entrada: tok_in,
                tokens_salida: tok_out,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                motivo: if !ok && o["result"].as_str().is_some_and(mensaje_limite_claude) {
                    Some("cuota")
                } else {
                    (!ok).then(|| motivo_cuota(o["error"].as_str().or_else(||o["subtype"].as_str()).unwrap_or(""))).flatten()
                },
                error: (!ok).then(|| detalle_error_claude(o)),
            });
        }
        Some("control_cancel_request") => {
            if let Some(id) = o["request_id"].as_str() {
                out.push(Evento::PermisoCancelado { request_id: id.to_owned() });
            }
        }
        _ => {}
    }
    out
}

fn detalle_error_claude(trama: &Value) -> String {
    use super::telemetria::{sanitizar_json, sanitizar_texto};
    trama["result"].as_str().filter(|texto| !texto.trim().is_empty()).map(sanitizar_texto)
        .or_else(|| {
            let detalles: Vec<String> = trama["errors"].as_array()?.iter()
                .filter_map(|detalle| match detalle {
                    Value::String(texto) if !texto.trim().is_empty() => Some(sanitizar_texto(texto)),
                    Value::String(_) | Value::Null => None,
                    otro => Some(sanitizar_json(otro).to_string()),
                })
                .collect();
            (!detalles.is_empty()).then(|| detalles.join("\n"))
        })
        .or_else(|| trama["error"].as_str().filter(|texto| !texto.trim().is_empty()).map(sanitizar_texto))
        .unwrap_or_else(|| sanitizar_texto(trama["subtype"].as_str().unwrap_or("error")))
}

fn extraer_ventana_paso_claude(u: &Value) -> Option<u64> {
    if !u.is_object() {
        return None;
    }
    let paso = u["iterations"]
        .as_array()
        .and_then(|arr| arr.last())
        .unwrap_or(u);
    let entrada = paso["input_tokens"].as_u64()?;
    entrada.checked_add(paso["cache_creation_input_tokens"].as_u64().unwrap_or(0))?
        .checked_add(paso["cache_read_input_tokens"].as_u64().unwrap_or(0))?
        .checked_add(paso["output_tokens"].as_u64().unwrap_or(0))
}

fn estimar_ventana_max_claude(modelo: Option<&str>) -> u64 {
    let m = modelo.unwrap_or("").trim().to_ascii_lowercase();
    if m.contains("[1m]")
        || m.contains("-1m")
        || m.contains("fable-5")
        || m.contains("opus-5")
        || m.contains("sonnet-5")
        || m.contains("haiku-5")
        || m.contains("claude-5")
        || m.contains("claude-6")
    {
        1_000_000
    } else {
        200_000
    }
}

fn clave_modelo_base_claude(m: &str) -> String {
    m.trim()
        .to_ascii_lowercase()
        .split('[')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

#[derive(Default, Debug)]
struct EstadoUsoSesionClaude {
    modelo_raiz: Option<String>,
    ventana_conocida: u64,
    capacidad_confirmada: bool,
    ultimo_ctx_raiz_usados: Option<u64>,
    ultimo_costo_acum: f64,
    ultimos_toks_model_usage: Option<(u64, u64, u64, u64)>,
}

impl EstadoUsoSesionClaude {
    fn registrar_modelo_raiz(&mut self, modelo_opt: Option<&str>) {
        if let Some(m) = modelo_opt.map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('<')) {
            let cambio = self.modelo_raiz.as_deref() != Some(m);
            self.modelo_raiz = Some(m.to_owned());
            if self.ventana_conocida == 0 || cambio {
                self.ventana_conocida = estimar_ventana_max_claude(Some(m));
                self.capacidad_confirmada = false;
            }
        }
    }

    fn actualizar_catalogo_modelos(&mut self, modelos: &Value) {
        let Some(arr) = modelos.as_array() else { return };
        let Some(raiz) = self.modelo_raiz.as_deref() else { return };
        let base_raiz = clave_modelo_base_claude(raiz);
        for item in arr {
            let id = item["value"].as_str().or_else(|| item["id"].as_str()).unwrap_or("");
            if id.eq_ignore_ascii_case(raiz) || (!base_raiz.is_empty() && clave_modelo_base_claude(id) == base_raiz) {
                if let Some(cw) = item["contextWindow"].as_u64().filter(|&w| w > 0) {
                    self.ventana_conocida = cw;
                    self.capacidad_confirmada = true;
                    break;
                }
            }
        }
    }

    fn resolver_ventana_desde_model_usage(&self, mu: &serde_json::Map<String, Value>) -> u64 {
        if let Some(raiz) = self.modelo_raiz.as_deref() {
            if let Some(cw) = mu.get(raiz).and_then(|v| v["contextWindow"].as_u64()).filter(|&w| w > 0) {
                return cw;
            }
            let base_raiz = clave_modelo_base_claude(raiz);
            if !base_raiz.is_empty() {
                for (k, v) in mu {
                    if clave_modelo_base_claude(k) == base_raiz {
                        if let Some(cw) = v["contextWindow"].as_u64().filter(|&w| w > 0) {
                            return cw;
                        }
                    }
                }
            }
        }
        mu.values()
            .filter_map(|v| v["contextWindow"].as_u64().filter(|&w| w > 0))
            .max()
            .unwrap_or_else(|| {
                if self.ventana_conocida > 0 {
                    self.ventana_conocida
                } else {
                    estimar_ventana_max_claude(self.modelo_raiz.as_deref())
                }
            })
    }

    fn procesar(&mut self, o: &Value, eventos: Vec<Evento>) -> Vec<Evento> {
        let es_raiz = !o["parent_tool_use_id"].is_string();
        let mut ctx_vivo_emitir: Option<(u64, u64)> = None;

        if es_raiz {
            match o["type"].as_str() {
                Some("system") => match o["subtype"].as_str() {
                    Some("init") => {
                        self.registrar_modelo_raiz(o["model"].as_str());
                    }
                    Some("compact_boundary") => {
                        if let Some(sid) = o["session_id"].as_str() {
                            super::contexto::limpiar_guardia_lecturas_sesion(sid);
                        }
                        let m = &o["compact_metadata"];
                        if let Some(post) = m["post_tokens"].as_u64().or_else(|| o["post_tokens"].as_u64()) {
                            self.ultimo_ctx_raiz_usados = Some(post);
                            if self.ventana_conocida > 0 {
                                ctx_vivo_emitir = Some((post, self.ventana_conocida));
                            }
                        }
                    }
                    _ => {}
                },
                Some("stream_event") => {
                    let ev = &o["event"];
                    if ev["type"].as_str() == Some("message_start") {
                        self.registrar_modelo_raiz(ev["message"]["model"].as_str());
                        if let Some(usados) = extraer_ventana_paso_claude(&ev["message"]["usage"]) {
                            self.ultimo_ctx_raiz_usados = Some(usados);
                            if self.ventana_conocida>0 {
                                ctx_vivo_emitir=Some((usados,self.ventana_conocida));
                            }
                        }
                    }
                }
                Some("assistant") => {
                    self.registrar_modelo_raiz(o["message"]["model"].as_str());
                    if let Some(usados) = extraer_ventana_paso_claude(&o["message"]["usage"]) {
                        self.ultimo_ctx_raiz_usados = Some(usados);
                        let mut vent = if self.ventana_conocida > 0 {
                            self.ventana_conocida
                        } else {
                            estimar_ventana_max_claude(self.modelo_raiz.as_deref())
                        };

                        if usados > vent && vent < 1_000_000 {
                            vent = 1_000_000;
                            self.capacidad_confirmada = false;
                        }
                        self.ventana_conocida = vent;
                        ctx_vivo_emitir = Some((usados, vent));
                    }
                }
                _ => {}
            }
        }

        let tiene_model_usage = o["type"] == "result"
            && o["modelUsage"].as_object().map(|m| !m.is_empty()).unwrap_or(false);
        let ctx_ventana_result = if tiene_model_usage {
            let mu = o["modelUsage"].as_object().unwrap();
            let cw = self.resolver_ventana_desde_model_usage(mu);
            self.capacidad_confirmada = self.modelo_raiz.as_ref().and_then(|id| mu.get(id))
                .and_then(|v| v["contextWindow"].as_u64()) == Some(cw);
            if cw > 0 {
                self.ventana_conocida = cw;
            }
            cw
        } else if o["type"] == "result" {
            if self.ventana_conocida > 0 {
                self.ventana_conocida
            } else {
                estimar_ventana_max_claude(self.modelo_raiz.as_deref())
            }
        } else {
            0
        };

        let mut salida = Vec::with_capacity(eventos.len() + 1);
        for mut ev in eventos {
            if let Evento::Turno {
                ref mut costo,
                ref mut tokens_entrada,
                ref mut tokens_salida,
                ref mut cache_read_tokens,
                ref mut cache_write_tokens,
                ..
            } = ev
            {
                if let Some(ref mut c) = costo {
                    let total = *c;
                    let delta = if total >= self.ultimo_costo_acum {
                        total - self.ultimo_costo_acum
                    } else {
                        total
                    };
                    self.ultimo_costo_acum = total;
                    *c = delta;
                }
                if tiene_model_usage {
                    let si = tokens_entrada.unwrap_or(0);
                    let so = tokens_salida.unwrap_or(0);
                    let cr = cache_read_tokens.unwrap_or(0);
                    let cw = cache_write_tokens.unwrap_or(0);
                    if let Some((psi, pso, pcr, pcw)) = self.ultimos_toks_model_usage {
                        if si >= psi && so >= pso {
                            *tokens_entrada = Some(si - psi);
                            *tokens_salida = Some(so - pso);
                            *cache_read_tokens = Some(cr.saturating_sub(pcr));
                            *cache_write_tokens = Some(cw.saturating_sub(pcw));
                        }
                    }
                    self.ultimos_toks_model_usage = Some((si, so, cr, cw));
                }

                let vivo=self.ultimo_ctx_raiz_usados.take();
                let final_raiz=es_raiz && (o["num_turns"].as_u64()==Some(1) || o["usage"]["iterations"].is_array());
                if let Some(usados)=vivo.or_else(||final_raiz.then(||extraer_ventana_paso_claude(&o["usage"])).flatten()) {
                    if ctx_ventana_result>0 && es_raiz {
                        salida.push(Evento::Contexto { usados, ventana:ctx_ventana_result,
                            fuente: if vivo.is_none(){Some("final")} else if self.capacidad_confirmada {None}else{Some("estimada")} });
                    }
                }
            }
            salida.push(ev);
        }

        if let Some((usados, ventana)) = ctx_vivo_emitir {
            if ventana > 0 {
                salida.push(Evento::Contexto { usados, ventana, fuente: (!self.capacidad_confirmada).then_some("estimada") });
            }
        }

        salida
    }
}

fn vista_json_parcial(head: &str) -> Option<String> {
    const CLAVES: [&str; 10] = [
        "file_path", "notebook_path", "command", "pattern", "description",
        "query", "url", "skill", "Path", "CommandLine",
    ];
    for k in CLAVES {
        let aguja = format!("\"{k}\"");
        let Some(pos) = head.find(&aguja) else { continue };
        let resto = head[pos + aguja.len()..].trim_start();
        let Some(resto) = resto.strip_prefix(':') else { continue };
        let resto = resto.trim_start();
        let Some(resto) = resto.strip_prefix('"') else { continue };
        let mut out = String::new();
        let mut esc = false;
        for c in resto.chars() {
            if esc {
                match c {
                    'n' | 'r' | 't' => out.push(' '),
                    other => out.push(other),
                }
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
            if out.chars().count() >= 120 {
                break;
            }
        }
        let limpio = out.trim();
        if !limpio.is_empty() {
            return Some(limpio.to_owned());
        }
    }
    None
}

#[derive(Default, Clone, Debug, serde::Deserialize)]
pub struct Decision {
    pub permitir: bool,

    pub entrada: Option<Value>,

    pub mensaje: Option<String>,

    pub permisos: Option<Value>,

    pub siempre: Option<String>,
}

enum SolicitudPermiso {
    Herramienta(Value),
    Elicitacion,
}

fn respuesta_permiso(request_id: &str, d: &Decision, original: &Value) -> String {
    let r = if d.permitir {
        let mut r = json!({ "behavior": "allow", "updatedInput": d.entrada.as_ref().unwrap_or(original) });
        if let Some(p) = &d.permisos {
            r["updatedPermissions"] = p.clone();
        }
        r
    } else {
        let m = d.mensaje.as_deref().filter(|m| !m.trim().is_empty())
            .unwrap_or("La persona rechazó esta acción desde indeev-code.");
        json!({ "behavior": "deny", "message": m })
    };
    serializar_respuesta_permiso(request_id, r)
}

fn serializar_respuesta_permiso(request_id: &str, respuesta: Value) -> String {
    json!({ "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": respuesta } })
    .to_string()
}

impl Supervisor {
    pub(crate) fn pid_hilo(&self,hilo:&str)->Option<u32> {self.hilos.lock().unwrap().get(hilo)?.pid}

    pub fn activo(&self, hilo: &str) -> bool {
        self.hilos.lock().unwrap().contains_key(hilo)
    }

    pub fn sesion_abierta(&self, session_id: &str) -> bool {
        self.hilos
            .lock()
            .unwrap()
            .values()
            .any(|h| h.session_id.lock().unwrap().as_deref() == Some(session_id))
    }

    pub fn iniciar(self: &Arc<Self>, app: EmisorEventos, hilo: String, a: Arranque) -> Result<u64, String> {
        self.iniciar_en(app, hilo, a, None, tauri::async_runtime::handle().inner(), false)
    }

    pub(crate) fn iniciar_alojado(
        self: &Arc<Self>, app: EmisorEventos, hilo: String, a: Arranque,
        binario: Option<&std::path::Path>, runtime: &tokio::runtime::Handle,
    ) -> Result<u64, String> {
        self.iniciar_en(app, hilo, a, binario, runtime, true)
    }

    fn iniciar_en(
        self: &Arc<Self>, app: EmisorEventos, hilo: String, a: Arranque,
        binario: Option<&std::path::Path>, runtime: &tokio::runtime::Handle, alojado: bool,
    ) -> Result<u64, String> {
        if self.activo(&hilo) {
            return Err("Este hilo ya tiene una sesión activa".into());
        }
        let plazo_local = a.red_sala.as_ref().and_then(|red| red.plazo_local.clone());
        if plazo_local.as_ref().is_some_and(|vencido| vencido.load(Ordering::Acquire)) {
            return Err(SALA_PLAZO_APAGADO.into());
        }
        let claude = binario.map(std::path::Path::to_path_buf).or_else(sistema::ruta_claude)
            .ok_or("No encontré Claude Code instalado en este Mac.")?;
        if !std::path::Path::new(&a.cwd).is_dir() {
            return Err(format!("La carpeta ya no existe: {}", a.cwd));
        }
        let mut args: Vec<String> = [
            "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
            "--include-partial-messages", "--replay-user-messages", "--allow-dangerously-skip-permissions",
            "--permission-prompt-tool", "stdio", "--permission-mode",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if a.sala_id_sandbox.is_some() {
            args.retain(|s| s != "--allow-dangerously-skip-permissions");
        }
        args.push(a.modo.clone());
        if let Some(m) = a.modelo.as_ref().filter(|m| !m.is_empty()) {
            args.extend(["--model".into(), m.clone()]);
        }
        if let Some(e) = a.esfuerzo.as_ref().filter(|e| ["low", "medium", "high", "xhigh", "max", "auto"].contains(&e.as_str())) {
            args.extend(["--effort".into(), e.clone()]);
        }

        let mut settings_obj = json!({ "fastMode": a.rapido });
        if a.sala_id_sandbox.is_none() {
            if let Ok(exe) = std::env::current_exe() {
                let exe_s = exe.to_string_lossy();
                let cmd_hook = format!("'{}' --hook-pretool", exe_s.replace('\'', "'\\''"));
                settings_obj["hooks"] = json!({
                    "PreToolUse": [{
                        "matcher": "Read",
                        "hooks": [{
                            "type": "command",
                            "command": cmd_hook
                        }]
                    }]
                });
            }
        }
        args.extend(["--settings".into(), settings_obj.to_string(), "--forward-subagent-text".into()]);
        args.extend(a.extra.iter().cloned());
        if let Some(id) = &a.reanudar {
            args.extend(["--resume".into(), id.clone()]);
            if a.bifurcar {
                args.push("--fork-session".into());
            }
        }

        let _contexto = runtime.enter();
        let sala_ws = a.red_sala.as_ref().map(|red| red.raiz.join("workspace"));
        let mut oauth_sala = None;
        let mut vigencia_proxy = None;
        let mut cmd = if let Some(ref sid) = a.sala_id_sandbox {
            let red = a.red_sala.as_ref().ok_or("Falta la red confinada de Claude")?;
            #[cfg(test)]
            let ficticio = binario.is_some().then(|| zeroize::Zeroizing::new("oauth-sintetico-l6".to_owned()));
            #[cfg(not(test))]
            let ficticio: Option<zeroize::Zeroizing<String>> = None;
            let token = ficticio.map_or_else(super::salas::token_claude_sala, Ok)?;
            let c = comando_claude_sala(sid, red, &a, &claude, &args, &token)?;
            vigencia_proxy = Some(super::daemon::vigilar_proxy_sala(&red.socket_daemon, red.proxy)
                .inspect_err(|_| {
                    if let Some(cfg) = &a.mcp_cfg {
                        let _ = std::fs::remove_file(cfg);
                    }
                })?);
            oauth_sala = Some(token);
            c
        } else {
            let mut c = Command::new(&claude);
            c.args(&args).env_clear().envs(sistema::entorno()).envs(a.env.iter().cloned());
            c
        };
        cmd.current_dir(&a.cwd)
            .env("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let arranque = match vigencia_proxy {
            Some(vigencia) => sala::arrancar(&mut cmd, vigencia).map(|(hijo, socket)| (hijo, Some(socket))),
            None => cmd.spawn().map(|hijo| (hijo, None)).map_err(|e| format!("No se pudo arrancar Claude: {e}")),
        };
        let (mut hijo, vigencia_proxy) = arranque.inspect_err(|_| {
            if let Some(ref cfg) = a.mcp_cfg {
                let _ = std::fs::remove_file(cfg);
            }
        })?;

        let pid = hijo.id();
        let mcp_cfg = a.mcp_cfg.clone();
        let mcp_cfg_fin = mcp_cfg.clone();
        let gen = self.gen.fetch_add(1, Ordering::Relaxed) + 1;
        let mut stdin = hijo.stdin.take().unwrap();
        let (tx, mut rx) = mpsc::channel::<String>(64);
        let (cortar_tx, mut cortar_rx) = oneshot::channel::<()>();
        let session_id = Arc::new(Mutex::new(a.reanudar.clone().filter(|_| !a.bifurcar)));
        let siempre = Arc::new(Mutex::new(HashSet::new()));
        let pendientes = Arc::new(Mutex::new(HashMap::new()));

        let _ = tx.try_send(
            json!({
                "type": "control_request",
                "request_id": "gc-init",
                "request": {
                    "subtype": "initialize",
                    "forwardSubagentText": true,
                    "forwardNestedSubagentToolCalls": true,
                    "perTaskStopAffordance": true
                }
            })
            .to_string(),
        );

        runtime.spawn(async move {
            while let Some(linea) = rx.recv().await {
                if stdin.write_all(linea.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });

        let (h2, sid2, siempre2, pend2, tx2) =
            (hilo.clone(), session_id.clone(), siempre.clone(), pendientes.clone(), tx.clone());
        let es_sala_sandbox = sala_ws.is_some();
        let (confirmar_salida, salida_sala) = if vigencia_proxy.is_some() {
            let (tx, rx) = watch::channel(false);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let app2 = app.clone();
        let sup = self.clone();
        self.hilos.lock().unwrap().insert(
            hilo,
            Hilo { gen, pid, mcp_cfg, es_sala_sandbox, entrada: tx, cortar: Some(cortar_tx), salida_sala, session_id, siempre, pendientes },
        );
        runtime.spawn(async move {
            let emitir = |ev: Evento| {
                let _ = app2.emit("hilo", Envio { hilo: h2.clone(), gen, ev });
            };

            let mut herr_parciales: HashMap<u64, (String, usize, usize, String, bool)> = HashMap::new();
            let mut estado_uso = EstadoUsoSesionClaude::default();
            let mut limite = LimiteClaude::default();
            let mut preparar = |l: String| {
                let l = ocultar_oauth_sala(&l, oauth_sala.as_deref().map(String::as_str));
                let Ok(o) = serde_json::from_str::<Value>(&l) else { return None };
                if o["type"] == "control_response" {
                    let resp = &o["response"];
                    if resp["request_id"] == "gc-init" && resp["subtype"] == "success" {
                        let datos = &resp["response"];
                        estado_uso.actualizar_catalogo_modelos(&datos["models"]);
                        if let Some(cs) = datos["commands"].as_array() {
                            let lista = cs
                                .iter()
                                .map(|c| json!({ "name": c["name"], "description": c["description"], "argumentHint": c["argumentHint"] }))
                                .collect();
                            emitir(Evento::Comandos { lista });
                        }
                        let _ = app2.emit(
                            "claude_catalogo",
                            json!({
                                "modelos": datos["models"],
                                "agentes": datos["agents"],
                                "cuenta": datos["account"],
                                "fastModeState": datos["fast_mode_state"],
                            }),
                        );
                    }
                    return None;
                }
                let rechazo = limite.observar(&o);
                if o["type"] == "rate_limit_event" {
                    let _ = app2.emit("claude_cuota_evento", o.clone());
                    return None;
                }

                if o["type"] == "stream_event" && !o["parent_tool_use_id"].is_string() {
                    let ev = &o["event"];
                    match ev["type"].as_str() {
                        Some("content_block_start") if ev["content_block"]["type"] == "tool_use" => {
                            if let (Some(idx), Some(id)) = (ev["index"].as_u64(), ev["content_block"]["id"].as_str()) {
                                if !id.is_empty() {
                                    herr_parciales.insert(idx, (id.to_owned(), 0, 0, String::new(), false));
                                }
                            }
                        }
                        Some("content_block_delta") if ev["delta"]["type"] == "input_json_delta" => {
                            if let (Some(idx), Some(pj)) = (ev["index"].as_u64(), ev["delta"]["partial_json"].as_str()) {
                                if let Some(est) = herr_parciales.get_mut(&idx) {
                                    est.1 += pj.len();
                                    if est.3.len() < 768 {
                                        let libre = 768 - est.3.len();
                                        let corte = pj.char_indices().map(|(i, _)| i).take_while(|&i| i <= libre).last().unwrap_or(pj.len().min(libre));
                                        est.3.push_str(&pj[..corte]);
                                    }
                                    let vista = vista_json_parcial(&est.3);
                                    let nueva_vista = vista.is_some() && !est.4;
                                    if nueva_vista || est.1.saturating_sub(est.2) >= 320 {
                                        est.2 = est.1;
                                        if vista.is_some() {
                                            est.4 = true;
                                        }
                                        emitir(Evento::HerramientaProgreso {
                                            id: est.0.clone(),
                                            delta: vista,
                                            bytes: Some(est.1),
                                        });
                                    }
                                }
                            }
                        }
                        Some("message_stop") => herr_parciales.clear(),
                        _ => {}
                    }
                } else if o["type"] == "assistant" || o["type"] == "result" {
                    herr_parciales.clear();
                }

                if o["type"] == "control_request" && o["request"]["subtype"] != "can_use_tool" {
                    let rid = o["request_id"].as_str().unwrap_or_default().to_owned();
                    let r = &o["request"];
                    match r["subtype"].as_str().unwrap_or("") {
                        "elicitation" => {
                            pend2.lock().unwrap().insert(rid.clone(), SolicitudPermiso::Elicitacion);
                            emitir(Evento::Permiso {
                                request_id: rid,
                                nombre: "Elicitacion".into(),
                                entrada: crate::motor::codex::elicitacion(r, &r["mcp_server_name"]),
                                descripcion: r["title"].as_str().map(str::to_owned),
                                razon: None,
                                interaccion: true,
                                sugerencias: Value::Null,
                            });
                        }

                        "request_user_dialog" => {}
                        otro => {
                            let e = json!({ "type": "control_response", "response": { "subtype": "error", "request_id": rid,
                                             "error": format!("«{otro}» no está soportado por indeev-code") } });
                            return Some(e.to_string());
                        }
                    }
                    return None;
                }
                if o["type"] == "control_request" && o["request"]["subtype"] == "can_use_tool" {
                    let rid = o["request_id"].as_str().unwrap_or_default().to_owned();
                    let r = &o["request"];
                    let nombre = r["tool_name"].as_str().unwrap_or("?").to_owned();
                    let interaccion = r["requires_user_interaction"] == true;
                    let solo_persona = super::daemon::peticion_solo_persona(&nombre, interaccion);
                    if let Some(ws_sb) = sala_ws.as_ref().filter(|_| !solo_persona) {
                        let d = match super::salas::validar_herramienta_sandbox_sala(ws_sb, &nombre, &r["input"]) {
                            Ok(()) => Decision { permitir: true, ..Default::default() },
                            Err(motivo) => Decision {
                                permitir: false,
                                mensaje: Some(motivo),
                                ..Default::default()
                            },
                        };
                        return Some(respuesta_permiso(&rid, &d, &r["input"]));
                    }
                    if !solo_persona && siempre2.lock().unwrap().contains(&nombre) {
                        let d = Decision { permitir: true, ..Default::default() };
                        return Some(respuesta_permiso(&rid, &d, &r["input"]));
                    }
                    pend2.lock().unwrap().insert(rid.clone(), SolicitudPermiso::Herramienta(r["input"].clone()));
                    let razon = r["decision_reason"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| r["blocked_path"].as_str().map(|p| format!("Fuera del workspace: {p}")));
                    emitir(Evento::Permiso {
                        request_id: rid,
                        nombre,
                        entrada: r["input"].clone(),
                        descripcion: r["description"].as_str().map(str::to_owned),
                        razon,
                        interaccion,
                        sugerencias: r["permission_suggestions"].clone(),
                    });
                    return None;
                }
                for mut ev in estado_uso.procesar(&o, traducir(&o)) {
                    if let Evento::Turno { ok: false, motivo, .. } = &mut ev {
                        if rechazo { *motivo = Some("cuota"); }
                    }
                    if let Evento::Iniciado { session_id, .. } = &ev {
                        *sid2.lock().unwrap() = Some(session_id.clone());
                    }
                    if let Evento::PermisoCancelado { request_id } = &ev {
                        pend2.lock().unwrap().remove(request_id);
                    }
                    let envio = Envio { hilo: h2.clone(), gen, ev };
                    if let Ok(payload) = envio.para_claude(&o) {
                        app2.emitir_valor("hilo", payload);
                    }
                }
                None
            };
            let procesar = move |linea| {
                let respuesta = preparar(linea).map(|respuesta| (tx2.clone(), respuesta));
                async move {
                    if let Some((tx, respuesta)) = respuesta {
                        let _ = tx.send(respuesta).await;
                    }
                }
            };
            let limpiar = || {
                if let Some(ref cfg) = mcp_cfg_fin {
                    let _ = std::fs::remove_file(cfg);
                }
                let mut hs = sup.hilos.lock().unwrap();
                if hs.get(&h2).map(|h| h.gen) == Some(gen) {
                    hs.remove(&h2);
                }
            };
            let emitir_salida = |codigo, proxy_revocado, cola_err: String| {
                let detalle = if proxy_revocado {
                    Some(SALA_PROXY_REVOCADO.into())
                } else {
                    let t = cola_err.trim();
                    (codigo != Some(0) && !t.is_empty())
                        .then(|| ocultar_oauth_sala(t, oauth_sala.as_deref().map(String::as_str)).into_owned())
                };
                emitir(Evento::Terminado { codigo, detalle });
            };
            if let Some(vigencia) = vigencia_proxy {
                let vencio = sala::ejecutar(hijo, vigencia, cortar_rx, procesar, |fin| match fin {
                    sala::Fin::Salida(salida, revocado, stderr) => {
                        limpiar();
                        emitir_salida(salida.code(), revocado, stderr);
                    }
                    sala::Fin::PlazoVencido => {
                        if let Some(vencido) = &plazo_local {
                            vencido.store(true, Ordering::Release);
                        }
                        if let Some(h) = sup.hilos.lock().unwrap().get_mut(&h2).filter(|h| h.gen == gen) {
                            h.cortar.take();
                        }
                        let _ = app2.emit("hilo", json!({
                            "hilo": h2, "gen": gen, "ev": {
                                "tipo": "terminado", "codigo": null,
                                "detalle": SALA_PLAZO_APAGADO, "plazo_apagado": true,
                            }
                        }));
                    }
                }).await;
                if vencio {
                    limpiar();
                    if alojado {
                        let _ = app2.emit("claude_sala_salida_confirmada", ());
                    }
                }
                if let Some(confirmar) = confirmar_salida {
                    confirmar.send_replace(true);
                }
            } else {
                let (codigo, stderr) = ejecutar_sin_proxy(hijo, &mut cortar_rx, alojado, procesar).await;
                limpiar();
                emitir_salida(codigo, false, stderr);
            }
        });

        Ok(gen)
    }

    fn canal(&self, hilo: &str) -> Result<mpsc::Sender<String>, String> {
        self.hilos
            .lock()
            .unwrap()
            .get(hilo)
            .filter(|h| h.salida_sala.is_none() || h.cortar.is_some())
            .map(|h| h.entrada.clone())
            .ok_or_else(|| "La sesión de este hilo ya no está activa".into())
    }

    pub async fn enviar(&self, hilo: &str, texto: &str, imagenes: &[Imagen]) -> Result<(), String> {
        self.enviar_con(hilo, texto, imagenes, None, false).await
    }

    pub(super) async fn enviar_consulta(&self, hilo: &str, pid: u32, texto: &str, imagenes: &[Imagen]) -> Result<(), String> {
        let canal = self.hilos.lock().unwrap().get(hilo)
            .filter(|h| h.pid == Some(pid) && !h.es_sala_sandbox && h.cortar.is_some())
            .map(|h| h.entrada.clone()).ok_or("El proceso de Claude cambió")?;
        canal.send(Self::trama_usuario(texto, imagenes, None, false)).await
            .map_err(|_| "La sesión se cerró".into())
    }

    pub async fn enviar_con(&self, hilo: &str, texto: &str, imagenes: &[Imagen], uuid: Option<String>, ahora: bool) -> Result<(), String> {
        let mensaje = Self::trama_usuario(texto, imagenes, uuid, ahora);
        self.canal(hilo)?.send(mensaje).await.map_err(|_| "La sesión se cerró".into())
    }

    pub(super) fn preparar_guia(&self, hilo: &str, texto: &str, imagenes: &[Imagen], uuid: String)
        -> Result<impl FnOnce() -> bool, String>
    {
        let canal = self.canal(hilo)?;
        let mensaje = Self::trama_usuario(texto, imagenes, Some(uuid), true);
        Ok(move || canal.try_send(mensaje).is_ok())
    }

    fn trama_usuario(texto: &str, imagenes: &[Imagen], uuid: Option<String>, ahora: bool) -> String {
        let mut msg = json!({ "type": "user", "message": { "role": "user", "content": contenido::mensaje_usuario(texto, imagenes) }, "parent_tool_use_id": null });
        if let Some(u) = uuid {
            msg["uuid"] = json!(u);
        }
        if ahora {
            msg["priority"] = json!("now");
            msg["origin"] = json!({ "kind": "human" });
        }
        msg.to_string()
    }

    pub async fn segundo_plano(&self, hilo: &str) -> Result<(), String> {
        let n = self.ctl.fetch_add(1, Ordering::Relaxed);
        let msg = json!({ "type": "control_request", "request_id": format!("gc-{n}"), "request": { "subtype": "background_tasks" } });
        self.canal(hilo)?.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".into())
    }

    pub async fn configurar(
        &self,
        hilo: &str,
        modelo: Option<String>,
        esfuerzo: Option<String>,
        modo: Option<String>,
        rapido: Option<bool>,
    ) -> Result<(), String> {
        let es_sala = self
            .hilos
            .lock()
            .unwrap()
            .get(hilo)
            .map(|h| h.es_sala_sandbox)
            .unwrap_or(false);
        let tx = self.canal(hilo)?;
        if !es_sala {
            if let Some(md) = modo.filter(|s| !s.is_empty()) {
                let n = self.ctl.fetch_add(1, Ordering::Relaxed);
                let msg = json!({ "type": "control_request", "request_id": format!("gc-md-{n}"), "request": { "subtype": "set_permission_mode", "mode": md } });
                tx.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".to_string())?;
            }
        }
        if let Some(m) = modelo {
            let n = self.ctl.fetch_add(1, Ordering::Relaxed);
            let val = if m.is_empty() { json!("default") } else { json!(m) };
            let msg = json!({ "type": "control_request", "request_id": format!("gc-mo-{n}"), "request": { "subtype": "set_model", "model": val } });
            tx.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".to_string())?;
        }
        if esfuerzo.is_some() || rapido.is_some() {
            let mut settings = serde_json::Map::new();
            if let Some(e) = esfuerzo {
                settings.insert("effortLevel".into(), if e.is_empty() { json!("auto") } else { json!(e) });
            }
            if let Some(r) = rapido {
                settings.insert("fastMode".into(), json!(r));
            }
            let n = self.ctl.fetch_add(1, Ordering::Relaxed);
            let msg = json!({ "type": "control_request", "request_id": format!("gc-fl-{n}"), "request": { "subtype": "apply_flag_settings", "settings": settings } });
            tx.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".to_string())?;
        }
        Ok(())
    }

    pub async fn detener_tarea(&self, hilo: &str, task_id: &str) -> Result<(), String> {
        let n = self.ctl.fetch_add(1, Ordering::Relaxed);
        let msg = json!({ "type": "control_request", "request_id": format!("gc-st-{n}"), "request": { "subtype": "stop_task", "task_id": task_id } });
        self.canal(hilo)?.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".into())
    }

    pub async fn renombrar_en_vivo(&self, session_id: &str, titulo: &str) {
        let tx = {
            let hs = self.hilos.lock().unwrap();
            hs.values()
                .find(|h| h.session_id.lock().unwrap().as_deref() == Some(session_id))
                .map(|h| h.entrada.clone())
        };
        if let Some(tx) = tx {
            let n = self.ctl.fetch_add(1, Ordering::Relaxed);
            let msg = json!({ "type": "control_request", "request_id": format!("gc-rn-{n}"), "request": { "subtype": "rename_session", "title": titulo } });
            let _ = tx.send(msg.to_string()).await;
        }
    }

    pub async fn responder_permiso(&self, hilo: &str, request_id: &str, d: Decision) -> Result<(), String> {
        let (tx, original) = {
            let hs = self.hilos.lock().unwrap();
            let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
            let original = h
                .pendientes
                .lock()
                .unwrap()
                .remove(request_id)
                .ok_or("Esa solicitud ya no está pendiente")?;
            if let (true, Some(n)) = (d.permitir, d.siempre.clone()) {
                h.siempre.lock().unwrap().insert(n);
            }
            (h.entrada.clone(), original)
        };
        let respuesta = match original {
            SolicitudPermiso::Herramienta(entrada) => respuesta_permiso(request_id, &d, &entrada),
            SolicitudPermiso::Elicitacion => serializar_respuesta_permiso(request_id, crate::motor::codex::respuesta_elicitacion(&d)),
        };
        tx.send(respuesta)
            .await
            .map_err(|_| "La sesión se cerró".into())
    }

    pub async fn enviar_texto(&self, hilo: &str, texto: &str) -> Result<(), String> {
        self.enviar(hilo, texto, &[]).await
    }

    pub async fn interrumpir(&self, hilo: &str) -> Result<(), String> {
        let n = self.ctl.fetch_add(1, Ordering::Relaxed);
        let msg = json!({ "type": "control_request", "request_id": format!("gc-{n}"),
                          "request": { "subtype": "interrupt" } });
        self.canal(hilo)?.send(msg.to_string()).await.map_err(|_| "La sesión se cerró".into())
    }

    pub(super) fn apagar_sala(&self, hilo: &str) -> Option<watch::Receiver<bool>> {
        self.hilos.lock().unwrap().get_mut(hilo)?.apagar_sala()
    }

    pub fn cerrar(&self, hilo: &str) {
        let mut hilos = self.hilos.lock().unwrap();
        if hilos.get_mut(hilo).and_then(Hilo::apagar_sala).is_some() {
            return;
        }
        if let Some(mut h) = hilos.remove(hilo) {
            if let Some(p) = h.pid {
                sistema::matar_grupo_proceso(p, false);
            }
            if let Some(c) = h.cortar.take() {
                let _ = c.send(());
            }
            if let Some(ref cfg) = h.mcp_cfg {
                let _ = std::fs::remove_file(cfg);
            }
        }
    }

    pub fn cerrar_todo(&self) {
        let mut hs: Vec<Hilo> = self.hilos.lock().unwrap().drain().map(|(_, h)| h).collect();
        for h in &mut hs {
            if let Some(c) = h.cortar.take() {
                let _ = c.send(());
            }
            if let Some(p) = h.pid {
                sistema::matar_grupo_proceso(p, true);
            }
            if let Some(ref cfg) = h.mcp_cfg {
                let _ = std::fs::remove_file(cfg);
            }
        }
    }
}

async fn ejecutar_sin_proxy<F: std::future::Future<Output = ()>>(
    mut hijo: tokio::process::Child,
    cortar: &mut oneshot::Receiver<()>,
    alojado: bool,
    mut procesar: impl FnMut(String) -> F,
) -> (Option<i32>, String) {
    let pid = hijo.id();
    let mut lineas = BufReader::new(hijo.stdout.take().unwrap()).lines();
    let mut stderr = hijo.stderr.take().unwrap();
    let cola_err = Arc::new(Mutex::new(String::new()));
    let cola_lector = cola_err.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buf).await {
            sala::guardar_stderr(&mut cola_lector.lock().unwrap(), &buf[..n]);
        }
    });
    let mut salio = false;
    loop {
        tokio::select! {
            _ = hijo.wait(), if alojado && !salio => {
                salio = true;

                if let Some(p) = pid { sistema::matar_grupo_proceso(p, true); }
            }
            _ = &mut *cortar => {
                if let Some(p) = pid { sistema::matar_grupo_proceso(p, false); }
                let _ = hijo.start_kill();
                break;
            }
            l = lineas.next_line() => match l {
                Ok(Some(l)) => procesar(l).await,
                Ok(None) | Err(_) => break,
            }
        }
    }
    let codigo = hijo.wait().await.ok().and_then(|s| s.code());
    if let Some(p) = pid { sistema::matar_grupo_proceso(p, true); }
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let stderr = std::mem::take(&mut *cola_err.lock().unwrap());
    (codigo, stderr)
}
