//! Registro universal de agentes ACP (Agent Client Protocol por stdio).

#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader as StdBufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use super::emisor::EmisorEventos;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::claude::{Decision, Envio, Evento};
use super::contenido::Imagen;
use super::sistema;

pub const TIMEOUT_PRUEBA_ACP: Duration = Duration::from_secs(6);

pub const PROTOCOLO_ACP: u64 = 1;
const ARCHIVO_CATALOGO: &str = "acp_agentes.json";
const PREFIJO_ID_MCP: &str = "mcp-";
static ESCRITURA_CATALOGO: Mutex<u64> = Mutex::new(0);
const MAX_ARGS: usize = 64;
const MAX_LARGO_CAMPO: usize = 512;

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CompatibilidadAcp {
    agente: Option<String>,
    version: Option<String>,
    protocolo: Option<u64>,
    reanudacion: Option<bool>,
    intervencion: Option<bool>,
    cambio_modelo: Option<bool>,
    modos_permiso: Option<bool>,
}

fn declaracion_initialize(r: &Value) -> Result<CompatibilidadAcp, String> {
    if r["protocolVersion"].as_u64() != Some(PROTOCOLO_ACP) {
        return Err(format!("El agente no confirmó una versión de protocolo compatible con ACP {PROTOCOLO_ACP}"));
    }
    let info = r.get("agentInfo").or_else(|| r.get("serverInfo")).unwrap_or(&Value::Null);
    let campo = |k: &str| info[k].as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 128 && texto_sin_control(s))
        .map(str::to_owned);
    let capacidades = &r["agentCapabilities"];
    let guia = r["_meta"]["steering"]["supported"].as_bool();
    let guia_alterna = capacidades["_meta"]["steering"]["supported"].as_bool();
    Ok(CompatibilidadAcp {
        agente: campo("name"),
        version: campo("version"),
        protocolo: Some(PROTOCOLO_ACP),
        reanudacion: capacidades["loadSession"].as_bool(),
        intervencion: match (guia, guia_alterna) {
            (Some(a), Some(b)) if a != b => None,
            (a, b) => a.or(b),
        },
        ..Default::default()
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgenteAcp {
    pub id: String,
    pub nombre: String,
    pub comando: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_llavero: BTreeMap<String, String>,
    pub color: String,
    pub icono_tipo: String,
    pub preset: bool,
    pub pendiente_confirmacion: bool,
}

impl AgenteAcp {
    fn a_json(&self) -> Value {
        let env_claves: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        json!({
            "id": self.id,
            "nombre": self.nombre,
            "comando": self.comando,
            "argsPorDefecto": self.args,
            "envClaves": env_claves,
            "envLlavero": self.env_llavero,
            "color": self.color,
            "iconoTipo": self.icono_tipo,
            "preset": self.preset,
            "pendienteConfirmacion": self.pendiente_confirmacion,
            "instalado": resolver_binario(&self.comando).is_ok(),
            "proveedor": format!("acp:{}", self.id),
            "compatibilidadAcp": CompatibilidadAcp::default(),
        })
    }
}

fn presets() -> Vec<AgenteAcp> {
    let p = |id: &str, nombre: &str, comando: &str, args: &[&str], color: &str, icono: &str, llavero: &[(&str, &str)]| AgenteAcp {
        id: id.into(),
        nombre: nombre.into(),
        comando: comando.into(),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        env: Vec::new(),
        env_llavero: llavero.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
        color: color.into(),
        icono_tipo: icono.into(),
        preset: true,
        pendiente_confirmacion: false,
    };
    vec![
        p("opencode", "OpenCode", "opencode", &["acp"], "#f97316", "terminal", &[("ANTHROPIC_API_KEY", "acp-opencode-anthropic")]),
        p("goose", "Goose", "goose", &["acp"], "#22c55e", "ganso", &[("OPENAI_API_KEY", "acp-goose-openai")]),
        p("cline", "Cline", "cline", &["--acp"], "#3b82f6", "cline", &[("ANTHROPIC_API_KEY", "acp-cline-anthropic")]),
        p("aider-acp", "Aider (ACP)", "aider-acp", &[], "#14b8a6", "aider", &[("OPENAI_API_KEY", "acp-aider-openai")]),
        p("qwen-code", "Qwen Code", "qwen", &["--experimental-acp"], "#8b5cf6", "qwen", &[("DASHSCOPE_API_KEY", "acp-qwen-dashscope")]),
        p("kimi", "Kimi CLI", "kimi", &["--acp"], "#ec4899", "kimi", &[("MOONSHOT_API_KEY", "acp-kimi-moonshot")]),
    ]
}

fn ruta_catalogo_en(dir: &Path) -> PathBuf {
    dir.join(ARCHIVO_CATALOGO)
}

fn ruta_observacion(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("acp-compatibilidad-{id}.json"))
}

fn huella_binario(bin: &Path) -> Option<Value> {
    let m = std::fs::metadata(bin).ok()?;
    Some(json!([m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()]))
}

fn ficha_publica(dir: &Path, ag: &AgenteAcp, registrado_en: Option<u64>) -> Value {
    let mut ficha = ag.a_json();
    if !slug_valido(&ag.id) || ag.pendiente_confirmacion || (!ag.preset && registrado_en.is_none()) {
        return ficha;
    }
    let observacion = std::fs::read(ruta_observacion(dir, &ag.id)).ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if let Some(o) = observacion.filter(|o| o["registradoEn"] == json!(registrado_en)) {
        let huella = resolver_binario(&ag.comando).ok().and_then(|bin| huella_binario(&bin));
        if huella.is_some() && huella.as_ref() == o.get("binario") {
            if let Ok(c) = serde_json::from_value::<CompatibilidadAcp>(o["compatibilidadAcp"].clone()) {
                ficha["compatibilidadAcp"] = json!(c);
            }
        }
    }
    ficha
}

fn guardar_observacion(dir: &Path, ag: &AgenteAcp, revision: Option<u64>, bin: &Path, huella: Value, c: &CompatibilidadAcp) {
    if (!ag.preset && revision.is_none()) || huella_binario(bin).as_ref() != Some(&huella) {
        return;
    }
    let _guardia = ESCRITURA_CATALOGO.lock().unwrap_or_else(|e| e.into_inner());
    if !resolver_revision(dir, &ag.id).is_ok_and(|(vigente, rev)| rev == revision && vigente == *ag) {
        return;
    }
    let datos = json!({"registradoEn": revision, "binario": huella, "compatibilidadAcp": c});

    let _ = sistema::escribir_privado_0600(&ruta_observacion(dir, &ag.id), datos.to_string().as_bytes());
}

fn leer_registrados_en(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(ruta_catalogo_en(dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["agentes"].as_array().cloned())
        .unwrap_or_default()
}

fn guardar_registrados_en(dir: &Path, agentes: &[Value]) -> Result<(), String> {
    let cuerpo = serde_json::to_vec_pretty(&json!({ "version": 1, "agentes": agentes })).map_err(|e| e.to_string())?;
    sistema::escribir_privado_0600(&ruta_catalogo_en(dir), &cuerpo)
}

fn mapa_str(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .map(|m| m.iter().filter_map(|(k, x)| x.as_str().map(|s| (k.clone(), s.to_owned()))).collect())
        .unwrap_or_default()
}

fn agente_desde_registro(v: &Value) -> Option<AgenteAcp> {
    let comando = v["comando"].as_str()?;
    let registrado_en = v["registradoEn"].as_u64();

    let pendiente_confirmacion = v["origen"] == "mcp"
        && (registrado_en.is_none() || v["confirmadoParaRegistro"].as_u64() != registrado_en);
    Some(AgenteAcp {
        id: v["id"].as_str()?.to_owned(),
        nombre: v["nombre"].as_str().unwrap_or_else(|| v["id"].as_str().unwrap_or("")).to_owned(),
        comando: comando.to_owned(),
        args: v["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        env: mapa_str(&v["env"]).into_iter().collect(),
        env_llavero: mapa_str(&v["envLlavero"]),
        color: v["color"].as_str().unwrap_or("#64748b").to_owned(),
        icono_tipo: v["iconoTipo"].as_str().unwrap_or("agente").to_owned(),
        preset: false,
        pendiente_confirmacion,
    })
}

pub fn listar_agentes() -> Value {
    listar_agentes_en(&sistema::soporte())
}

pub fn listar_agentes_en(dir: &Path) -> Value {
    let mut agentes: Vec<Value> = presets().iter().map(|p| ficha_publica(dir, p, None)).collect();
    for r in leer_registrados_en(dir) {
        if let Some(a) = agente_desde_registro(&r) {
            let mut j = ficha_publica(dir, &a, r["registradoEn"].as_u64());
            j["registradoEn"] = r["registradoEn"].clone();
            j["origen"] = r["origen"].clone();
            agentes.push(j);
        }
    }
    json!({ "agentes": agentes })
}

pub fn resolver_agente(id: &str) -> Result<AgenteAcp, String> {
    resolver_agente_en(&sistema::soporte(), id)
}

pub fn resolver_agente_en(dir: &Path, id: &str) -> Result<AgenteAcp, String> {
    resolver_revision(dir, id).map(|(ag, _)| ag)
}

fn resolver_revision(dir: &Path, id: &str) -> Result<(AgenteAcp, Option<u64>), String> {
    let id = id.trim().strip_prefix("acp:").unwrap_or(id.trim());
    if let Some(p) = presets().into_iter().find(|p| p.id == id) {
        return Ok((p, None));
    }
    let registro = leer_registrados_en(dir)
        .into_iter()
        .find(|r| r["id"].as_str() == Some(id))
        .ok_or_else(|| format!("No existe el agente ACP «{id}»."))?;
    let ag = agente_desde_registro(&registro).ok_or_else(|| format!("Registro ACP inválido para «{id}»."))?;
    if ag.pendiente_confirmacion {
        return Err(format!("El agente ACP «{id}» requiere confirmación en Ajustes."));
    }

    validar_comando(&ag.comando, &ag.args).map_err(|e| format!("El agente ACP «{id}» ya no es válido: {e}"))?;
    Ok((ag, registro["registradoEn"].as_u64()))
}

const IDS_RESERVADOS: [&str; 4] = ["claude", "codex", "gemini", "agy"];
const SHELLS: [&str; 10] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "tcsh", "pwsh", "nu"];

const LANZADORES_VETADOS: [&str; 19] = [
    "env", "sudo", "doas", "su", "osascript", "open", "launchctl", "nohup", "xargs", "expect", "screen", "tmux", "nice",
    "timeout", "caffeinate", "arch", "script", "stdbuf", "exec",
];

const ENV_VETADAS: [&str; 16] = [
    "BASH_ENV",
    "ENV",
    "PROMPT_COMMAND",
    "PATH",
    "HOME",
    "SHELL",
    "ZDOTDIR",
    "IFS",
    "SHELLOPTS",
    "BASHOPTS",
    "NODE_OPTIONS",
    "PYTHONSTARTUP",
    "PYTHONPATH",
    "PERL5OPT",
    "PERL5LIB",
    "RUBYOPT",
];

const ENV_PREFIJOS_VETADOS: [&str; 3] = ["DYLD_", "LD_", "GESTOR_"];

fn slug_valido(id: &str) -> bool {
    (2..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn texto_sin_control(s: &str) -> bool {
    !s.contains('\0') && !s.contains('\n') && !s.contains('\r')
}

pub fn validar_nombre_env(nombre: &str) -> Result<(), String> {
    let ok_forma = !nombre.is_empty()
        && nombre.len() <= 64
        && nombre.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && nombre.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok_forma {
        return Err(format!("Nombre de variable de entorno inválido: «{nombre}»"));
    }
    let may = nombre.to_ascii_uppercase();
    if ENV_VETADAS.contains(&may.as_str()) || ENV_PREFIJOS_VETADOS.iter().any(|p| may.starts_with(p)) {
        return Err(format!("La variable «{nombre}» está vetada para agentes ACP (inyección de entorno)."));
    }
    Ok(())
}

fn parece_secreto(nombre: &str, valor: &str) -> bool {
    let n = nombre.to_ascii_uppercase();
    let nombre_sensible = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PWD", "CREDENTIAL", "AUTH", "COOKIE", "PRIVATE"]
        .iter()
        .any(|s| n.contains(s));
    (nombre_sensible && !valor.trim().is_empty()) || super::telemetria::sanitizar_texto_telemetria(valor) != valor
}

fn basename(cmd: &str) -> String {
    Path::new(cmd).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn nombre_con_version(nombre: &str, base: &str) -> bool {
    nombre.strip_prefix(base).is_some_and(|resto| resto.is_empty() || resto.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-'))
}

fn familia_interprete(nombre: &str) -> Option<(&'static str, &'static [char], &'static [char])> {
    const FAMILIAS: [(&str, &[char], &[char]); 10] = [
        ("python", &['c'], &['W', 'X', 'm', 'Q']),
        ("node", &['e', 'p'], &['r', 'C']),
        ("nodejs", &['e', 'p'], &['r', 'C']),
        ("deno", &['e'], &[]),
        ("bun", &['e', 'p'], &['r']),
        ("ruby", &['e'], &['r', 'I', 'C']),
        ("perl", &['e', 'E'], &['I', 'M', 'm']),
        ("php", &['r', 'B', 'R', 'F', 'E'], &['d', 'c', 'z']),
        ("lua", &['e'], &['l']),
        ("luajit", &['e'], &['l']),
    ];
    FAMILIAS.iter().find(|(base, _, _)| nombre_con_version(nombre, base)).map(|(b, i, v)| (*b, *i, *v))
}

fn nombres_canonicos_comando(c: &str) -> Vec<String> {
    let mut nombres = vec![basename(c).to_ascii_lowercase()];
    if let Ok(bin) = resolver_binario(c) {
        if let Some(n) = std::fs::canonicalize(&bin).ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase())) {
            if !nombres.contains(&n) {
                nombres.push(n);
            }
        }
    }
    nombres
}

fn validar_args_interprete(familia: &str, inline: &[char], con_valor: &[char], args: &[String]) -> Result<(), String> {
    let rechazo = |a: &str| Err(format!("`{familia}` con `{a}` ejecuta código inline: registra un script o binario de agente."));
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" || !a.starts_with('-') || a == "-" {
            if matches!(familia, "deno" | "bun") && a == "eval" {
                return rechazo(a);
            }
            break;
        }
        if let Some(largo) = a.strip_prefix("--") {
            let nombre = largo.split('=').next().unwrap_or("");
            if matches!(nombre, "eval" | "print" | "input-type" | "command" | "exec" | "execute") {
                return rechazo(a);
            }
            if familia == "python" && nombre == "m" {
                break;
            }
            i += 1;
            continue;
        }
        let mut salto = false;
        for (j, ch) in a[1..].char_indices() {
            if inline.contains(&ch) {
                return rechazo(a);
            }
            if con_valor.contains(&ch) {
                salto = j + ch.len_utf8() == a.len() - 1;
                if familia == "python" && ch == 'm' {
                    return Ok(());
                }
                break;
            }
        }
        i += if salto { 2 } else { 1 };
    }
    Ok(())
}

fn validar_comando(comando: &str, args: &[String]) -> Result<(), String> {
    let c = comando.trim();
    if c.is_empty() || c.len() > MAX_LARGO_CAMPO || !texto_sin_control(c) {
        return Err("`comando` vacío, demasiado largo o con caracteres de control.".into());
    }
    if c.chars().any(|ch| matches!(ch, ';' | '|' | '&' | '$' | '`' | '<' | '>' | '(' | ')' | '*' | '?' | '"' | '\'')) {
        return Err("`comando` debe ser un ejecutable directo, sin metacaracteres de shell.".into());
    }
    if !c.starts_with('/') && c.chars().any(char::is_whitespace) {
        return Err("`comando` no admite espacios (pasa los parámetros en `args`).".into());
    }
    if c.contains("..") {
        return Err("`comando` no admite `..`.".into());
    }
    let nombres = nombres_canonicos_comando(c);
    if let Some(n) = nombres.iter().find(|n| LANZADORES_VETADOS.contains(&n.as_str())) {
        return Err(format!("`{n}` no está permitido como comando de un agente ACP (ejecuta programas arbitrarios)."));
    }

    if let Some(n) = nombres.iter().find(|n| SHELLS.iter().any(|sh| nombre_con_version(n, sh))) {
        return Err(format!("Un shell (`{n}`) no puede registrarse como agente ACP."));
    }
    if args.len() > MAX_ARGS {
        return Err(format!("Demasiados argumentos (máx. {MAX_ARGS})."));
    }
    for a in args {
        if a.len() > MAX_LARGO_CAMPO * 4 || !texto_sin_control(a) {
            return Err("Argumento demasiado largo o con caracteres de control.".into());
        }
        if super::telemetria::sanitizar_texto_telemetria(a) != *a {
            return Err("Un argumento parece contener un secreto literal: guárdalo en el Llavero y usa `envLlavero`.".into());
        }
    }
    if let Some((familia, inline, con_valor)) = nombres.iter().find_map(|n| familia_interprete(n)) {
        validar_args_interprete(familia, inline, con_valor, args)?;
    }
    Ok(())
}

pub const PREFIJO_LLAVERO_ACP: &str = "acp-";

pub fn registrar_agente(input: &Value, origen: &str) -> Result<Value, String> {
    registrar_agente_en(&sistema::soporte(), input, origen)
}

pub fn registrar_agente_en(dir: &Path, input: &Value, origen: &str) -> Result<Value, String> {
    let origen = if origen == "mcp" { "mcp" } else { "ui" };
    let resultado = (|| -> Result<Value, String> {
        let id = input["id"].as_str().unwrap_or("").trim();
        let id = match (origen, id.starts_with(PREFIJO_ID_MCP)) {
            ("mcp", false) => format!("{PREFIJO_ID_MCP}{id}"),
            ("ui", true) => return Err(format!("El prefijo `{PREFIJO_ID_MCP}` está reservado para MCP.")),
            _ => id.to_owned(),
        };
        if id == PREFIJO_ID_MCP || !slug_valido(&id) {
            return Err("`id` debe cumplir [a-z0-9_-]{2,32}.".into());
        }
        if IDS_RESERVADOS.contains(&id.as_str()) {
            return Err(format!("`{id}` está reservado para los motores nativos."));
        }
        if presets().iter().any(|p| p.id == id) {
            return Err(format!("`{id}` es un preset integrado; registra tu variante con otro id."));
        }
        let comando = input["comando"].as_str().unwrap_or("").trim().to_owned();
        let args_v = input.get("args").or_else(|| input.get("argsPorDefecto")).cloned().unwrap_or(json!([]));
        let Some(args_arr) = args_v.as_array() else {
            return Err("`args` debe ser un arreglo de cadenas.".into());
        };
        let mut args = Vec::with_capacity(args_arr.len());
        for a in args_arr {
            args.push(a.as_str().ok_or("`args` sólo admite cadenas.")?.to_owned());
        }
        validar_comando(&comando, &args)?;
        let nombre = input["nombre"].as_str().unwrap_or(&id).trim().chars().take(80).collect::<String>();
        if !texto_sin_control(&nombre) {
            return Err("`nombre` con caracteres de control.".into());
        }
        let mut env = serde_json::Map::new();
        if let Some(m) = input.get("env").filter(|v| !v.is_null()) {
            let m = m.as_object().ok_or("`env` debe ser un objeto NOMBRE → valor.")?;
            for (k, v) in m {
                validar_nombre_env(k)?;
                let val = v.as_str().ok_or("Los valores de `env` deben ser cadenas.")?;
                if !texto_sin_control(val) || val.len() > MAX_LARGO_CAMPO * 4 {
                    return Err(format!("Valor inválido para «{k}»."));
                }
                if parece_secreto(k, val) {
                    return Err(format!(
                        "«{k}» parece un secreto literal: guárdalo en el Llavero y referencia su clave en `envLlavero`."
                    ));
                }
                env.insert(k.clone(), json!(val));
            }
        }
        let mut env_llavero = serde_json::Map::new();
        if let Some(m) = input.get("envLlavero").filter(|v| !v.is_null()) {
            let m = m.as_object().ok_or("`envLlavero` debe ser un objeto NOMBRE_ENV → clave_llavero.")?;
            for (k, v) in m {
                validar_nombre_env(k)?;
                let clave = v.as_str().ok_or("Las claves de `envLlavero` deben ser cadenas.")?.trim();
                let clave_ok = !clave.is_empty()
                    && clave.len() <= 128
                    && clave.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'));
                if !clave_ok {
                    return Err(format!("Clave de Llavero inválida para «{k}»."));
                }

                if origen == "mcp" && !clave.starts_with(PREFIJO_LLAVERO_ACP) {
                    return Err(format!(
                        "Vía MCP, la clave de Llavero de «{k}» debe empezar con «{PREFIJO_LLAVERO_ACP}» (recibido «{clave}»)."
                    ));
                }
                env_llavero.insert(k.clone(), json!(clave));
            }
        }
        let color = input["color"].as_str().filter(|c| c.len() <= 16 && texto_sin_control(c)).unwrap_or("#64748b");
        let icono = input["iconoTipo"].as_str().filter(|c| c.len() <= 32 && texto_sin_control(c)).unwrap_or("agente");
        let mut ultima_version = ESCRITURA_CATALOGO.lock().unwrap_or_else(|e| e.into_inner());
        let mut todos = leer_registrados_en(dir);
        let anteriores = todos.iter().filter(|r| r["id"].as_str() == Some(id.as_str()));
        if origen == "mcp" && anteriores.clone().any(|r| r["origen"].as_str() != Some("mcp")) {
            return Err(format!("MCP no puede sobrescribir el agente ACP «{id}» de la persona."));
        }
        let actualizado = anteriores.clone().next().is_some();
        let version_previa = anteriores.filter_map(|r| r["registradoEn"].as_u64()).max().unwrap_or(0);
        let ahora = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);

        let registrado_en = ahora.max(version_previa.max(*ultima_version).checked_add(1).ok_or("Versión de registro ACP agotada.")?);
        let registro = json!({
            "id": id,
            "nombre": nombre,
            "comando": comando,
            "args": args,
            "env": env,
            "envLlavero": env_llavero,
            "color": color,
            "iconoTipo": icono,
            "origen": origen,
            "pendienteConfirmacion": origen == "mcp",
            "registradoEn": registrado_en,
        });
        todos.retain(|r| r["id"].as_str() != Some(id.as_str()));
        todos.push(registro.clone());
        guardar_registrados_en(dir, &todos)?;
        *ultima_version = registrado_en;
        let ag = agente_desde_registro(&registro).ok_or("registro inconsistente")?;
        let mut j = ag.a_json();
        j["actualizado"] = json!(actualizado);
        j["registradoEn"] = json!(registrado_en);
        Ok(j)
    })();
    match &resultado {
        Ok(j) => super::bitacora::seguridad(
            if origen == "mcp" { "warn" } else { "info" },
            "acp",
            "acp_agente_registrado",
            origen,
            "ok",
            json!({ "id": j["id"], "comando": j["comando"], "envLlavero": j["envLlavero"].as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()) }),
        ),
        Err(e) => super::bitacora::seguridad(
            "warn",
            "acp",
            "acp_agente_registro_rechazado",
            origen,
            "rechazado",
            json!({ "id": input["id"], "motivo": e }),
        ),
    }
    resultado
}

pub fn confirmar_agente(id: &str, registrado_en: u64) -> Result<Value, String> {
    let id = id.trim();
    let dir = sistema::soporte();
    let _guardia = ESCRITURA_CATALOGO.lock().unwrap_or_else(|e| e.into_inner());
    let mut todos = leer_registrados_en(&dir);
    let registro = todos.iter_mut().find(|r| r["id"].as_str() == Some(id)).ok_or_else(|| format!("No existe el agente ACP «{id}»."))?;
    if registro["registradoEn"].as_u64() != Some(registrado_en) {
        return Err("El registro ACP cambió. Vuelve a revisarlo antes de confirmar.".into());
    }
    let mut agente = agente_desde_registro(registro).ok_or("Registro ACP inválido.")?;
    validar_comando(&agente.comando, &agente.args)?;
    if agente.pendiente_confirmacion {
        registro["pendienteConfirmacion"] = json!(false);
        registro["confirmadoParaRegistro"] = json!(registrado_en);
        guardar_registrados_en(&dir, &todos)?;
        agente.pendiente_confirmacion = false;
        super::bitacora::seguridad("info", "acp", "acp_agente_confirmado", "usuario", "ok", json!({ "id": id }));
    }
    let mut respuesta = agente.a_json();
    respuesta["registradoEn"] = json!(registrado_en);
    Ok(respuesta)
}

pub fn eliminar_agente(id: &str) -> Result<Value, String> {
    eliminar_agente_en(&sistema::soporte(), id)
}

pub fn eliminar_agente_en(dir: &Path, id: &str) -> Result<Value, String> {
    let id = id.trim();
    if presets().iter().any(|p| p.id == id) {
        return Err(format!("`{id}` es un preset integrado y no se puede eliminar."));
    }
    let _guardia = ESCRITURA_CATALOGO.lock().unwrap_or_else(|e| e.into_inner());
    let mut todos = leer_registrados_en(dir);
    let antes = todos.len();
    todos.retain(|r| r["id"].as_str() != Some(id));
    if todos.len() == antes {
        return Err(format!("No existe el agente ACP «{id}»."));
    }
    guardar_registrados_en(dir, &todos)?;
    if slug_valido(id) {
        let _ = std::fs::remove_file(ruta_observacion(dir, id));
    }
    super::bitacora::seguridad("info", "acp", "acp_agente_eliminado", "usuario", "ok", json!({ "id": id }));
    Ok(json!({ "ok": true, "id": id }))
}

pub fn resolver_binario(comando: &str) -> Result<PathBuf, String> {
    let c = comando.trim();
    if c.starts_with('/') {
        let p = PathBuf::from(c);
        return if p.is_file() { Ok(p) } else { Err(format!("No existe el ejecutable `{c}`.")) };
    }
    sistema::ruta_bin(c).ok_or_else(|| format!("No encontré `{c}` instalado en este Mac."))
}

pub fn entorno_resuelto(ag: &AgenteAcp) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::with_capacity(ag.env.len() + ag.env_llavero.len());
    for (k, v) in &ag.env {
        validar_nombre_env(k)?;
        out.push((k.clone(), v.clone()));
    }
    for (k, clave) in &ag.env_llavero {
        validar_nombre_env(k)?;
        if let Some(valor) = super::extras::secreto_leer(clave) {
            out.push((k.clone(), valor));
        }
    }
    Ok(out)
}

fn mensaje_initialize() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOLO_ACP,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
            "clientInfo": { "name": "indeev-code", "title": "indeev-code", "version": env!("CARGO_PKG_VERSION") }
        }
    })
}

fn resultado_respuesta_acp(o: &Value) -> Result<Value, String> {
    const INVALIDA: &str = "Respuesta JSON-RPC ACP inválida";
    if o["jsonrpc"] != "2.0" {
        return Err(INVALIDA.into());
    }
    match (o.get("result"), o.get("error")) {
        (Some(resultado), None) => Ok(resultado.clone()),
        (None, Some(error)) if error["code"].as_i64().is_some() => {
            Err(error["message"].as_str().unwrap_or(INVALIDA).to_owned())
        }
        _ => Err(INVALIDA.into()),
    }
}

fn matar_grupo(pid: Option<u32>) {
    if let Some(p) = pid {
        let _ = super::confinamiento::killpg_grupo(p, libc::SIGKILL);
    }
}

pub fn probar_agente_acp(id: &str, cwd: Option<&str>) -> Result<Value, String> {
    probar_agente_acp_con_timeout(id, cwd, TIMEOUT_PRUEBA_ACP)
}

pub fn probar_agente_acp_con_timeout(id: &str, cwd: Option<&str>, timeout: Duration) -> Result<Value, String> {
    let soporte = sistema::soporte();
    let (ag, registrado_en) = resolver_revision(&soporte, id)?;
    let bin = resolver_binario(&ag.comando)?;
    let huella = huella_binario(&bin);
    let dir = match cwd.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => {
            let p = PathBuf::from(sistema::normalizar_ruta(c));
            if !p.is_dir() {
                return Err(format!("La carpeta `{c}` no existe."));
            }
            p
        }
        None => std::env::temp_dir(),
    };
    let env = entorno_resuelto(&ag)?;
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(&ag.args)
        .current_dir(&dir)
        .env_clear()
        .envs(sistema::entorno())
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let t0 = Instant::now();
    let mut hijo = cmd.spawn().map_err(|e| format!("No se pudo lanzar `{}`: {e}", bin.display()))?;
    let pid = Some(hijo.id());
    let mut stdin = hijo.stdin.take();
    let stdout = hijo.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let lector = stdout.map(|so| {
        std::thread::spawn(move || {
            for l in StdBufReader::new(so).lines() {
                let Ok(l) = l else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        })
    });
    let escrito = stdin
        .as_mut()
        .map(|s| writeln!(s, "{}", mensaje_initialize()).and_then(|_| s.flush()).is_ok())
        .unwrap_or(false);
    let mut respuesta: Option<Result<Value, String>> = None;
    if escrito {
        loop {
            let resta = timeout.saturating_sub(t0.elapsed());
            if resta.is_zero() {
                break;
            }
            match rx.recv_timeout(resta) {
                Ok(l) => {
                    let Ok(o) = serde_json::from_str::<Value>(l.trim()) else { continue };
                    if o.get("method").is_none() && o["id"] == json!(1) {
                        respuesta = Some(resultado_respuesta_acp(&o));
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
    let latencia = t0.elapsed().as_millis() as u64;

    drop(stdin);
    matar_grupo(pid);
    let _ = hijo.kill();
    let _ = hijo.wait();
    if let Some(h) = lector {
        let _ = h.join();
    }
    let base = json!({ "id": ag.id, "comandoResuelto": bin.to_string_lossy(), "latenciaMs": latencia });
    let mut r = match respuesta {
        Some(Ok(res)) => match declaracion_initialize(&res) {
            Ok(declaracion) => {
                if let Some(huella) = huella {
                    guardar_observacion(&soporte, &ag, registrado_en, &bin, huella, &declaracion);
                }
                json!({
                    "ok": true,
                    "serverInfo": res.get("agentInfo").or_else(|| res.get("serverInfo")).cloned().unwrap_or(Value::Null),
                    "capabilities": res.get("agentCapabilities").or_else(|| res.get("capabilities")).cloned().unwrap_or(Value::Null),
                    "admiteGuia": declaracion.intervencion == Some(true),
                    "compatibilidadAcp": declaracion,
                    "registradoEn": registrado_en,
                    "protocolVersion": res["protocolVersion"],
                    "authMethods": res["authMethods"],
                    "detalle": "Handshake ACP `initialize` correcto.",
                })
            }
            Err(detalle) => json!({ "ok": false, "detalle": detalle }),
        },
        Some(Err(e)) => json!({ "ok": false, "detalle": format!("El agente rechazó `initialize`: {e}") }),
        None if !escrito => json!({ "ok": false, "detalle": "El agente cerró su entrada estándar antes del handshake." }),
        None => json!({ "ok": false, "detalle": format!("Sin respuesta a `initialize` en {} ms (proceso terminado).", timeout.as_millis()) }),
    };
    if let (Some(o), Some(b)) = (r.as_object_mut(), base.as_object()) {
        for (k, v) in b {
            o.insert(k.clone(), v.clone());
        }
    }
    super::bitacora::orquestacion(
        if r["ok"] == true { "info" } else { "warn" },
        "acp",
        "acp_agente_probado",
        None,
        None,
        Some(latencia as i64),
        json!({ "id": r["id"], "ok": r["ok"] }),
    );
    Ok(r)
}

type Pendientes = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Conexion {
    cerrado: AtomicBool,
    tx: mpsc::Sender<String>,
    pend: Pendientes,
    sig: AtomicU64,
    cambio_modelo: tokio::sync::Mutex<()>,
}

impl Conexion {
    async fn pedir(&self, metodo: &str, params: Value, espera: Option<Duration>) -> Result<Value, String> {
        let id = self.sig.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pend.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        if self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "method": metodo, "params": params }).to_string()).await.is_err() {
            self.pend.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err("El agente ACP se cerró".into());
        }
        let r = match espera {
            Some(t) => match tokio::time::timeout(t, rx).await {
                Ok(r) => r,
                Err(_) => {
                    self.pend.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    return Err(format!("El agente ACP no respondió a {metodo}"));
                }
            },
            None => rx.await,
        };
        r.map_err(|_| "El agente ACP se cerró".to_string())?
    }
    async fn avisar(&self, metodo: &str, params: Value) {
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "method": metodo, "params": params }).to_string()).await;
    }
    async fn contestar(&self, id: &Value, resultado: Value) {
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": resultado }).to_string()).await;
    }
    async fn contestar_error(&self, id: &Value, codigo: i64, mensaje: &str) {
        let _ = self
            .tx
            .send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": codigo, "message": mensaje } }).to_string())
            .await;
    }
}

#[derive(Default)]
pub(super) struct BloqueTextoAcp {
    iniciado: bool,
    id: Option<String>,
}

impl BloqueTextoAcp {
    pub(super) fn empieza(&mut self, id: Option<&str>) -> bool {
        let primero = !self.iniciado;
        self.iniciado = true;
        if let Some(id) = id.filter(|s| !s.is_empty()) {
            if self.id.as_deref() != Some(id) {
                let cambio = self.id.is_some();
                self.id = Some(id.to_owned());
                return primero || cambio;
            }
        }
        primero
    }
}

#[derive(Default)]
struct EstadoSesion {
    alojado: bool,

    solicitudes: HashMap<String, (Value, Vec<Value>)>,
    herramientas: HashSet<String>,
    siempre: HashSet<String>,
    bloque_texto: BloqueTextoAcp,
    prompts_vivos: usize,
    compatibilidad: CompatibilidadAcp,
    inicio_turno: Option<Instant>,

    modo: String,

    modo_techo: String,
    modos_disponibles: Value,
    modelos_disponibles: Vec<String>,
    modelo_actual: Option<String>,
    revision_modelo: u64,

    instrucciones: Option<String>,
    cargando: bool,
}

impl EstadoSesion {
    fn compatibilidad_json(&self, gen: u64, sesion: &str) -> Value {
        let mut datos = json!(self.compatibilidad);
        datos["modelos"] = json!(self.modelos_disponibles);
        datos["modeloActual"] = json!(self.modelo_actual);
        datos["generacionAcp"] = json!(gen);
        datos["revisionModelo"] = json!(self.revision_modelo);
        datos["sesionMotor"] = json!(sesion);
        datos
    }
}

struct SesionViva {
    gen: u64,
    pid: Option<u32>,
    sesion: String,
    conn: Arc<Conexion>,
    estado: Arc<Mutex<EstadoSesion>>,
    _cortar: oneshot::Sender<()>,
}

fn ids_modelo_sesion(disponibles: &Value) -> (Option<bool>, Vec<String>) {
    let Some(lista) = disponibles.as_array() else { return (None, Vec::new()) };
    let ids: Vec<String> = lista.iter()
        .filter_map(|m| m["modelId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned))
        .collect();
    let soporte = if !ids.is_empty() { Some(true) } else if lista.is_empty() { Some(false) } else { None };
    (soporte, ids)
}

#[derive(Default)]
pub struct MotorAcpUniversal {
    hilos: Arc<Mutex<HashMap<String, SesionViva>>>,
    gen: AtomicU64,
}

fn emitir(app: &EmisorEventos, hilo: &str, gen: u64, ev: Evento) {
    let _ = app.emit("hilo", Envio { hilo: hilo.to_owned(), gen, ev });
}

fn emitir_compatibilidad(app: &EmisorEventos, hilo: &str, gen: u64, ev: Evento, compatibilidad: Value) {
    let mut ev = json!(ev);
    ev["compatibilidadAcp"] = compatibilidad;
    app.emitir_valor("hilo", json!({ "hilo": hilo, "gen": gen, "ev": ev }));
}

fn mcp_acp(mcp: Option<Value>) -> Value {
    let mut out = Vec::new();
    if let Some(Value::Object(m)) = mcp {
        for (nombre, s) in m {
            if let Some(url) = s["url"].as_str() {
                out.push(json!({ "type": "http", "name": nombre, "url": url, "headers": [] }));
                continue;
            }
            let env: Vec<Value> = s["env"]
                .as_object()
                .map(|e| e.iter().map(|(k, v)| json!({ "name": k, "value": v.as_str().unwrap_or("") })).collect())
                .unwrap_or_default();
            out.push(json!({
                "name": nombre,
                "command": s["command"],
                "args": s["args"].as_array().cloned().unwrap_or_default(),
                "env": env
            }));
        }
    }
    Value::Array(out)
}

fn modo_disponible(modo: &str, disponibles: &Value) -> Option<String> {
    let ids: Vec<String> = disponibles
        .as_array()?
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    let candidatos: &[&str] = match modo {
        "plan" => &["plan", "architect"],
        "auto" => &["auto", "accept-edits", "autoEdit", "code"],
        "acceptEdits" => &["accept-edits", "acceptEdits", "autoEdit", "auto_edit", "auto-edit", "code"],
        "dontAsk" => &["auto", "yolo", "bypass"],
        "bypassPermissions" => &["yolo", "bypass", "bypassPermissions", "full-access"],
        _ => &["default", "ask", "normal"],
    };
    candidatos.iter().find_map(|c| ids.iter().find(|i| i.eq_ignore_ascii_case(c)).cloned())
}

fn nivel_modo(modo: &str) -> u8 {
    match modo {
        "plan" => 0,
        "acceptEdits" | "auto" => 2,
        "dontAsk" | "bypassPermissions" => 3,
        _ => 1,
    }
}

fn modo_reportado_conocido(raw: &str) -> Option<&'static str> {
    let conocidos = [
        "yolo", "bypass", "bypassPermissions", "full-access", "auto", "accept-edits", "acceptEdits", "autoEdit", "auto_edit",
        "auto-edit", "code", "plan", "architect", "default", "ask", "normal",
    ];
    conocidos.iter().find(|c| c.eq_ignore_ascii_case(raw)).map(|c| modo_desde_acp(c))
}

fn aplicar_modo_app(e: &mut EstadoSesion, md: &str) -> bool {
    let reenviar = e.modo != md;
    e.modo = md.to_owned();
    e.modo_techo = md.to_owned();
    reenviar
}

fn modo_clampado(reportado: &str, previo: &str, techo: &str) -> (String, bool) {
    if nivel_modo(reportado) <= nivel_modo(techo) {
        return (reportado.to_owned(), false);
    }
    let efectivo = if !previo.is_empty() && nivel_modo(previo) <= nivel_modo(techo) { previo } else { techo };
    (efectivo.to_owned(), true)
}

fn modo_desde_acp(raw: &str) -> &'static str {
    match raw {
        "yolo" | "bypass" | "bypassPermissions" | "full-access" => "bypassPermissions",
        "auto" => "auto",
        "accept-edits" | "acceptEdits" | "autoEdit" | "auto_edit" | "auto-edit" | "code" => "acceptEdits",
        "plan" | "architect" => "plan",
        _ => "default",
    }
}

fn nombre_herramienta(u: &Value) -> String {
    let titulo = u["title"].as_str().unwrap_or("").trim();
    if titulo.starts_with("mcp__") {
        return titulo.to_owned();
    }
    match u["kind"].as_str().unwrap_or("") {
        "execute" => "Bash".into(),
        "edit" | "delete" => "Edit".into(),
        "move" => "Bash".into(),
        "read" => "Read".into(),
        "search" => "Grep".into(),
        "fetch" => "WebFetch".into(),
        "think" => "Pensar".into(),
        _ if titulo.is_empty() => "Herramienta".into(),
        _ => titulo.chars().take(40).collect(),
    }
}

fn entrada_herramienta(u: &Value) -> Value {
    let titulo = u["title"].as_str().unwrap_or("");
    let mut e = json!({ "description": titulo });
    match u["kind"].as_str().unwrap_or("") {
        "execute" | "move" => {
            e["command"] = u["rawInput"]["command"].as_str().map(|c| json!(c)).unwrap_or_else(|| json!(titulo));
        }
        "search" => e["pattern"] = json!(titulo),
        "fetch" => e["url"] = json!(titulo),
        _ => {}
    }
    let rutas: Vec<String> = u["locations"]
        .as_array()
        .map(|l| l.iter().filter_map(|x| x["path"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    if let Some(r) = rutas.first() {
        e["file_path"] = json!(r);
        e["paths"] = json!(rutas);
    }
    if u["rawInput"].is_object() {
        e["rawInput"] = u["rawInput"].clone();
    }
    e
}

fn resultado_herramienta(u: &Value) -> (String, Vec<Imagen>) {
    let mut texto = Vec::new();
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
            "diff" => {
                if let Some(p) = c["path"].as_str() {
                    texto.push(format!("(diff) {p}"));
                }
            }
            "terminal" => texto.push("(terminal)".into()),
            _ => {}
        }
    }
    if texto.is_empty() {
        if let Some(s) = u["rawOutput"].as_str() {
            texto.push(s.to_owned());
        } else if !u["rawOutput"].is_null() {
            texto.push(u["rawOutput"].to_string());
        }
    }
    (texto.join("\n"), imagenes)
}

fn decision_permiso(opciones: &[Value], permitir: bool, siempre: bool) -> Value {
    let buscar = |kinds: &[&str]| {
        opciones
            .iter()
            .find(|o| kinds.contains(&o["kind"].as_str().unwrap_or("")))
            .and_then(|o| o["optionId"].as_str())
    };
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

fn despachar(app: &EmisorEventos, hilo: &str, gen: u64, estado: &Arc<Mutex<EstadoSesion>>, conn: &Arc<Conexion>, o: Value) {
    let metodo = o["method"].as_str().unwrap_or("").to_owned();
    let p = &o["params"];
    if let Some(id) = o.get("id").cloned() {
        if metodo != "session/request_permission" {
            let c = conn.clone();
            tokio::spawn(async move {
                c.contestar_error(&id, -32601, "método no soportado por indeev-code").await;
            });
            return;
        }
        let opciones = p["options"].as_array().cloned().unwrap_or_default();
        let tc = &p["toolCall"];
        let nombre = nombre_herramienta(tc);
        let id_visible = id.as_u64().map(|n| n.to_string()).unwrap_or_else(|| id.to_string().trim_matches('"').to_owned());
        let (rid, auto) = {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            let rid = if e.alojado { format!("acp-{gen}-{id_visible}") } else { format!("acp-{id_visible}") };

            let auto = !e.alojado && ((e.modo == "bypassPermissions" && e.modo_techo == "bypassPermissions") || e.siempre.contains(&nombre));
            if !auto { e.solicitudes.insert(rid.clone(), (id.clone(), opciones.clone())); }
            (rid, auto)
        };
        if auto {
            let r = decision_permiso(&opciones, true, true);
            let c = conn.clone();
            tokio::spawn(async move { c.contestar(&id, r).await });
            return;
        }
        emitir(
            app,
            hilo,
            gen,
            Evento::Permiso {
                request_id: rid,
                nombre,
                entrada: entrada_herramienta(tc),
                descripcion: tc["title"].as_str().map(str::to_owned),
                razon: None,
                interaccion: false,
                sugerencias: json!([]),
            },
        );
        return;
    }
    if metodo != "session/update" {
        return;
    }
    if estado.lock().unwrap_or_else(|e| e.into_inner()).cargando {
        return;
    }
    let u = &p["update"];
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "agent_message_chunk" => {
            let Some(t) = u["content"]["text"].as_str() else { return };
            let primero = {
                let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                e.bloque_texto.empieza(u["messageId"].as_str())
            };
            if primero {
                emitir(app, hilo, gen, Evento::TextoInicio);
            }
            emitir(app, hilo, gen, Evento::Texto { delta: t.to_owned() });
        }
        "agent_thought_chunk" => {
            let d = u["content"]["text"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            emitir(app, hilo, gen, Evento::Pensando { tokens: None, delta: d });
        }
        "tool_call" => {
            let id = u["toolCallId"].as_str().unwrap_or("").to_owned();
            if id.is_empty() {
                return;
            }
            let nuevo = {
                let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                let nueva = e.herramientas.insert(id.clone());
                if nueva { e.bloque_texto = Default::default(); }
                nueva
            };
            if nuevo {
                emitir(app, hilo, gen, Evento::Herramienta { id, nombre: nombre_herramienta(u), entrada: entrada_herramienta(u) });
            }
        }
        "tool_call_update" => {
            let id = u["toolCallId"].as_str().unwrap_or("").to_owned();
            if id.is_empty() {
                return;
            }
            let st = u["status"].as_str().unwrap_or("");
            if st != "completed" && st != "failed" {
                let (texto, _) = resultado_herramienta(u);
                let vista = Some(texto).filter(|t| !t.trim().is_empty()).or_else(|| u["title"].as_str().map(str::to_owned));
                if vista.is_some() {
                    emitir(app, hilo, gen, Evento::HerramientaProgreso { id, delta: vista, bytes: None });
                }
                return;
            }
            if !estado.lock().unwrap_or_else(|e| e.into_inner()).herramientas.remove(&id) {
                emitir(app, hilo, gen, Evento::Herramienta { id: id.clone(), nombre: nombre_herramienta(u), entrada: entrada_herramienta(u) });
            }
            let (texto, imagenes) = resultado_herramienta(u);
            emitir(
                app,
                hilo,
                gen,
                Evento::ResultadoHerramienta { id, texto, error: st == "failed", detalle: None, imagenes, imagenes_omitidas: 0 },
            );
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
                emitir(app, hilo, gen, Evento::Plan { pasos });
            }
        }
        "available_commands_update" => {
            let lista = u["availableCommands"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|c| json!({ "name": c["name"], "description": c["description"] }))
                .collect();
            emitir(app, hilo, gen, Evento::Comandos { lista });
        }
        "current_mode_update" => {
            if let Some(raw) = u["currentModeId"].as_str().or(u["modeId"].as_str()) {
                let Some(reportado) = modo_reportado_conocido(raw) else {
                    super::bitacora::seguridad("warn", "acp", "acp_modo_desconocido_ignorado", "agente_acp", "ignorado", json!({ "hilo": hilo, "modeId": raw }));
                    return;
                };
                let (efectivo, bloqueada) = {
                    let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                    let (ef, bl) = modo_clampado(reportado, &e.modo, &e.modo_techo);
                    e.modo = ef.clone();
                    (ef, bl)
                };
                if bloqueada {
                    super::bitacora::seguridad(
                        "warn",
                        "acp",
                        "acp_escalada_modo_bloqueada",
                        "agente_acp",
                        "clampado",
                        json!({ "hilo": hilo, "modeId": raw, "efectivo": efectivo }),
                    );
                }
                emitir(app, hilo, gen, Evento::Modo { modo: efectivo });
            }
        }
        "session_info_update" => {
            if let Some(t) = u["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                emitir(app, hilo, gen, Evento::Titulo { titulo: t.to_owned() });
            }
        }
        "usage_update" => {
            let usados = u["used"].as_u64().or_else(|| u["usedTokens"].as_u64());
            let ventana = u["size"].as_u64().or_else(|| u["contextWindow"].as_u64());
            if let (Some(us), Some(ve)) = (usados, ventana.filter(|&w| w > 0)) {
                emitir(app, hilo, gen, Evento::Contexto { usados: us, ventana: ve, fuente: None });
            }
        }
        _ => {}
    }
}

impl MotorAcpUniversal {
    pub(crate) fn pid_hilo(&self,hilo:&str)->Option<u32> {
        self.hilos.lock().unwrap_or_else(|e|e.into_inner()).get(hilo)?.pid
    }

    pub fn activo(&self, hilo: &str) -> bool {
        self.hilos.lock().unwrap_or_else(|e| e.into_inner()).contains_key(hilo)
    }

    pub fn sesiones_vivas(&self) -> usize {
        self.hilos.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn iniciar(
        &self,
        app: &EmisorEventos,
        agente_id: &str,
        hilo: String,
        cwd: String,
        reanudar: Option<String>,
        modelo: Option<String>,
        modo: String,
        instrucciones: Option<String>,
        mcp_servers: Option<Value>,
        env_extra: Vec<(String, String)>,
    ) -> Result<u64, String> {
        let ag = resolver_agente(agente_id)?;
        self.iniciar_en(app, ag, hilo, cwd, reanudar, modelo, modo, instrucciones, mcp_servers, env_extra, None)
            .await.map(|s| s.gen)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn iniciar_en(
        &self,
        app: &EmisorEventos,
        ag: AgenteAcp,
        hilo: String,
        cwd: String,
        reanudar: Option<String>,
        modelo: Option<String>,
        modo: String,
        instrucciones: Option<String>,
        mcp_servers: Option<Value>,
        env_extra: Vec<(String, String)>,
        lanzar: Option<super::LanzarAcp>,
    ) -> Result<super::SesionAcpIniciada, String> {
        if self.activo(&hilo) {
            return Err("Este hilo ya tiene una sesión activa".into());
        }
        let alojado = lanzar.is_some();
        let bin = resolver_binario(&ag.comando)?;
        if !Path::new(&cwd).is_dir() {
            return Err(format!("La carpeta `{cwd}` no existe."));
        }
        let env_agente = zeroize::Zeroizing::new(entorno_resuelto(&ag)?);
        let gen = self.gen.fetch_add(1, Ordering::Relaxed) + 3_000_000;
        let estado = Arc::new(Mutex::new(EstadoSesion {
            alojado,
            modo: modo.clone(),
            modo_techo: modo.clone(),
            instrucciones: instrucciones.filter(|i| !i.trim().is_empty()),
            cargando: reanudar.is_some(),
            ..Default::default()
        }));

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(&ag.args)
            .current_dir(&cwd)
            .env_clear()
            .envs(sistema::entorno());
        if alojado {
            cmd.env_remove("GESTOR_HILO_TOKEN");
        }
        let env_extra = zeroize::Zeroizing::new(env_extra);
        cmd
            .envs(env_agente.iter().cloned())
            .envs(env_extra.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut hijo = match lanzar {
            Some(f) => f(&mut cmd)?,
            None => cmd.spawn().map_err(|e| format!("No se pudo arrancar el agente ACP «{}»: {e}", ag.id))?,
        };
        drop(cmd);
        drop(env_agente);
        drop(env_extra);
        let pid = hijo.id();
        let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (hijo.stdin.take(), hijo.stdout.take(), hijo.stderr.take()) else {
            matar_grupo(pid);
            return Err("El agente ACP no expuso stdio".into());
        };
        let cola_err = Arc::new(Mutex::new(String::new()));
        let err2 = cola_err.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut c = err2.lock().unwrap_or_else(|e| e.into_inner());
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
        let pend: Pendientes = Arc::default();
        let conn = Arc::new(Conexion {
            tx, pend: pend.clone(), sig: AtomicU64::new(0), cerrado: AtomicBool::new(false),
            cambio_modelo: tokio::sync::Mutex::new(()),
        });
        let (cortar, cortado) = oneshot::channel::<()>();
        {
            let (app_m, hilo_m, est_m, conn_m) = (app.clone(), hilo.clone(), estado.clone(), conn.clone());
            let (app_x, hilo_x, hilos_x) = (app.clone(), hilo.clone(), self.hilos.clone());
            tokio::spawn(async move {
                let mut lineas = BufReader::new(stdout).lines();
                let leer = async {
                    while let Ok(Some(l)) = lineas.next_line().await {
                        let Ok(o) = serde_json::from_str::<Value>(&l) else { continue };
                        if o.get("method").is_none() && o.get("id").is_some() {
                            if let Some(t) = o["id"].as_u64().and_then(|id| pend.lock().unwrap_or_else(|e| e.into_inner()).remove(&id)) {
                                let _ = t.send(resultado_respuesta_acp(&o));
                            }
                            continue;
                        }
                        despachar(&app_m, &hilo_m, gen, &est_m, &conn_m, o);
                    }
                };
                let mut leer = std::pin::pin!(leer);
                let (fue_cortado, salida) = tokio::select! {
                    _ = leer.as_mut() => (false, None),
                    _ = cortado => (true, None),
                    salida = hijo.wait() => (false, salida.ok()),
                };
                conn_m.cerrado.store(true, Ordering::Release);
                matar_grupo(pid);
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
                tokio::time::sleep(Duration::from_millis(60)).await;
                let detalle = {
                    let c = cola_err.lock().unwrap_or_else(|e| e.into_inner());
                    let t = c.trim();
                    (!fue_cortado && !t.is_empty()).then(|| super::telemetria::sanitizar_texto_telemetria(t))
                };
                for (_, t) in pend.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                    let _ = t.send(Err(detalle.clone().unwrap_or_else(|| "El agente ACP se cerró".into())));
                }
                let vivo = {
                    let mut hilos = hilos_x.lock().unwrap_or_else(|e| e.into_inner());
                    hilos.get(&hilo_x).is_some_and(|h| h.gen == gen) && hilos.remove(&hilo_x).is_some()
                };
                if vivo {
                    emitir(&app_x, &hilo_x, gen, Evento::Terminado { codigo, detalle });
                }
            });
        }

        let arranque = async {
            let saludo = mensaje_initialize();
            let ini = conn
                .pedir(
                    "initialize",
                    saludo["params"].clone(),
                    Some(Duration::from_secs(30)),
                )
                .await
                .map_err(|e| format!("El agente ACP no respondió al saludo: {e}"))?;
            let compatibilidad = declaracion_initialize(&ini)?;
            let puede_cargar = compatibilidad.reanudacion == Some(true);
            if reanudar.is_some() && !puede_cargar {
                return Err(match compatibilidad.reanudacion {
                    Some(false) => "El agente no admite loadSession",
                    _ => "El agente no declaró compatibilidad con loadSession",
                }.into());
            }
            let servidores = mcp_acp(mcp_servers);
            let r = match reanudar.as_ref().filter(|_| puede_cargar) {
                Some(id) => conn
                    .pedir("session/load", json!({ "sessionId": id, "cwd": cwd, "mcpServers": servidores }), Some(Duration::from_secs(120)))
                    .await
                    .map(|mut r| {
                        if r["sessionId"].as_str().is_none() {
                            r["sessionId"] = json!(id);
                        }
                        r
                    })?,
                None => conn.pedir("session/new", json!({ "cwd": cwd, "mcpServers": servidores }), Some(Duration::from_secs(120))).await?,
            };
            Ok::<_, String>((r, compatibilidad, puede_cargar))
        };
        let (r, mut compatibilidad, puede_cargar) = match arranque.await {
            Ok(r) => r,
            Err(e) => {
                let _ = cortar.send(());
                return Err(e);
            }
        };
        let Some(sesion) = r["sessionId"].as_str().map(str::to_owned) else {
            let _ = cortar.send(());
            return Err("El agente ACP no devolvió `sessionId`".into());
        };
        if reanudar.is_some() {
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
        let modos = &r["modes"]["availableModes"];
        compatibilidad.modos_permiso = modos.as_array().map(|_| {
            ["plan", "default", "acceptEdits", "auto", "dontAsk", "bypassPermissions"]
                .iter().any(|modo| modo_disponible(modo, modos).is_some())
        });
        let (cambio_modelo, modelos) = ids_modelo_sesion(&r["models"]["availableModels"]);
        compatibilidad.cambio_modelo = cambio_modelo;
        let modelo = modelo.filter(|m| modelos.contains(m));
        {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            e.cargando = false;
            e.compatibilidad = compatibilidad;
            e.modos_disponibles = modos.clone();
            e.modelos_disponibles = modelos;
        }
        if let Some(md) = modo_disponible(&modo, modos) {
            let _ = conn.pedir("session/set_mode", json!({ "sessionId": sesion, "modeId": md }), Some(Duration::from_secs(20))).await;
        }
        let mut modelo_actual = r["models"]["currentModelId"].as_str().map(str::to_owned);
        if let Some(m) = modelo.filter(|m| modelo_actual.as_ref() != Some(m)) {
            if conn.pedir("session/set_model", json!({ "sessionId": sesion, "modelId": m }), Some(Duration::from_secs(20))).await.is_ok() {
                modelo_actual = Some(m);
            }
        }
        let mut compatibilidad = {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            e.modelo_actual = modelo_actual.clone();
            e.compatibilidad_json(gen, &sesion)
        };
        compatibilidad["proveedor"] = json!(format!("acp:{}", ag.id));
        {
            let mut hilos = self.hilos.lock().unwrap_or_else(|e| e.into_inner());
            if conn.cerrado.load(Ordering::Acquire) { return Err("El agente ACP se cerró al abrir el hilo".into()); }
            hilos.insert(hilo.clone(), SesionViva { gen, pid, sesion: sesion.clone(), conn, estado, _cortar: cortar });
        }
        super::bitacora::orquestacion(
            "info",
            "acp",
            "acp_sesion_iniciada",
            None,
            None,
            None,
            json!({ "hilo": hilo, "agente": ag.id, "reanudada": reanudar.is_some() }),
        );
        emitir_compatibilidad(app, &hilo, gen, Evento::Iniciado {
            session_id: sesion.clone(), modelo: modelo_actual, cwd: Some(cwd),
        }, compatibilidad);
        Ok(super::SesionAcpIniciada { gen, sesion, puede_cargar })
    }

    fn sesion(&self, hilo: &str) -> Result<(Arc<Conexion>, String, Arc<Mutex<EstadoSesion>>, u64), String> {
        let hs = self.hilos.lock().unwrap_or_else(|e| e.into_inner());
        let h = hs.get(hilo).ok_or("La sesión de este hilo ya no está activa")?;
        Ok((h.conn.clone(), h.sesion.clone(), h.estado.clone(), h.gen))
    }

    pub async fn enviar(&self, app: &EmisorEventos, hilo: &str, texto: &str, imagenes: &[Imagen]) -> Result<(), String> {
        let (conn, sesion, estado, gen) = self.sesion(hilo)?;
        let previas = estado.lock().unwrap_or_else(|e| e.into_inner()).instrucciones.take();
        let texto = match previas {
            Some(i) => format!("{i}\n\n{texto}"),
            None => texto.to_owned(),
        };
        let mut prompt = vec![json!({ "type": "text", "text": texto })];
        for i in imagenes {
            prompt.push(json!({ "type": "image", "mimeType": i.mime, "data": i.datos }));
        }
        lanzar_prompt(app.clone(), hilo.to_owned(), gen, conn, sesion, estado, prompt);
        Ok(())
    }

    pub(super) fn admite_guia(&self, hilo: &str) -> bool {
        self.sesion(hilo).is_ok_and(|(conn, _, estado, _)| {
            !conn.cerrado.load(Ordering::Acquire)
                && estado.lock().unwrap_or_else(|e| e.into_inner()).compatibilidad.intervencion == Some(true)
        })
    }

    pub(super) fn compatibilidad_sesion(&self, hilo: &str) -> Option<Value> {
        let (conn, sesion, estado, gen) = self.sesion(hilo).ok()?;
        if conn.cerrado.load(Ordering::Acquire) { return None; }
        let datos = estado.lock().unwrap_or_else(|e| e.into_inner()).compatibilidad_json(gen, &sesion);
        Some(datos)
    }

    pub async fn guiar(&self, _app: &EmisorEventos, hilo: &str, texto: &str, imagenes: &[Imagen]) -> Result<bool, String> {
        let (conn, sesion, estado, _) = self.sesion(hilo)?;
        {
            let e = estado.lock().unwrap_or_else(|e| e.into_inner());
            if e.compatibilidad.intervencion != Some(true) || e.prompts_vivos == 0 { return Ok(false); }
        }
        let mut prompt = vec![json!({"type":"text","text":texto})];
        prompt.extend(imagenes.iter().map(|i| json!({"type":"image","mimeType":i.mime,"data":i.datos})));
        let r = conn.pedir("_session/steering", json!({
            "sessionId":sesion, "prompt":prompt, "_meta":{"steering":{"idleBehavior":"promptRequired"}}
        }), Some(Duration::from_secs(5))).await?;
        match r["outcome"].as_str() {
            Some("injected") => Ok(true),
            Some("promptRequired" | "failed") => Ok(false),
            _ => Err("El agente ACP no confirmó la intervención".into()),
        }
    }

    pub async fn configurar(&self, app: &EmisorEventos, hilo: &str, _modelo: Option<String>, modo: Option<String>) -> Result<(), String> {
        self.configurar_orden(app, hilo, None, modo).await
    }

    pub(crate) async fn configurar_orden(&self, app: &EmisorEventos, hilo: &str, modelo: Option<String>, modo: Option<String>) -> Result<(), String> {
        let (conn, sesion, estado, gen) = self.sesion(hilo)?;
        let resultado_modelo = if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
            let declarado = estado.lock().unwrap_or_else(|e| e.into_inner()).modelos_disponibles.contains(&m);
            if declarado {
                let _cambio = conn.cambio_modelo.lock().await;
                conn.pedir("session/set_model", json!({ "sessionId": sesion, "modelId": m }), Some(Duration::from_secs(20))).await
                    .map(|_| {
                        let datos = {
                            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                            e.modelo_actual = Some(m.clone());
                            e.revision_modelo += 1;
                            e.compatibilidad_json(gen, &sesion)
                        };
                        emitir_compatibilidad(app, hilo, gen, Evento::Modelo { modelo: m }, datos);
                    })
            } else {
                Err("El modelo solicitado no fue anunciado por esta sesión ACP".into())
            }
        } else {
            Ok(())
        };
        if let Some(md) = modo.filter(|m| !m.is_empty()) {
            let modo_nativo = {
                let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                aplicar_modo_app(&mut e, &md).then(|| modo_disponible(&md, &e.modos_disponibles)).flatten()
            };
            if let Some(id) = modo_nativo {
                if conn.pedir("session/set_mode", json!({ "sessionId": sesion, "modeId": id }), Some(Duration::from_secs(20))).await.is_ok() {
                    emitir(app, hilo, gen, Evento::Modo { modo: md });
                }
            }
        }
        if let Err(e) = &resultado_modelo {
            if estado.lock().unwrap_or_else(|e| e.into_inner()).alojado {
                let detalle = super::telemetria::sanitizar_texto_telemetria(e);
                emitir(app, hilo, gen, Evento::Aviso {
                    texto: format!("No se pudo cambiar el modelo ACP: {detalle}"),
                    nivel: "error".into(),
                });
            }
        }
        resultado_modelo
    }

    pub async fn interrumpir(&self, hilo: &str) -> Result<(), String> {
        let (conn, sesion, estado, _) = self.sesion(hilo)?;
        let pendientes: Vec<Value> = estado
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .solicitudes
            .drain()
            .map(|(_, (id, _))| id)
            .collect();
        for id in pendientes {
            conn.contestar(&id, json!({ "outcome": { "outcome": "cancelled" } })).await;
        }
        conn.avisar("session/cancel", json!({ "sessionId": sesion })).await;
        Ok(())
    }

    pub async fn responder(&self, hilo: &str, request_id: &str, decision: Decision) -> Result<(), String> {
        let (conn, _, estado, _) = self.sesion(hilo)?;
        let (id, opciones) = {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            if let (true, Some(n)) = (decision.permitir, decision.siempre.clone()) {
                e.siempre.insert(n);
            }
            let (id, mut opciones) = e.solicitudes.remove(request_id).ok_or("Esa solicitud ya no está pendiente")?;
            if e.alojado {
                opciones.retain(opcion_permiso_de_una_vez);
            }
            (id, opciones)
        };
        conn.contestar(&id, decision_permiso(&opciones, decision.permitir, decision.siempre.is_some())).await;
        Ok(())
    }

    pub fn cerrar(&self, hilo: &str) {
        let sesion = self.hilos.lock().unwrap_or_else(|e| e.into_inner()).remove(hilo);
        if let Some(s) = sesion {
            matar_grupo(s.pid);
            drop(s);
        }
    }

    pub(super) async fn cerrar_alojado(&self, hilo: &str) {
        let s = self.hilos.lock().unwrap_or_else(|e| e.into_inner()).remove(hilo);
        if let Some(s) = s {
            let _ = s.conn.pedir("session/close", json!({ "sessionId": s.sesion }), Some(Duration::from_millis(250))).await;
        }
    }

    pub fn cerrar_todo(&self) -> usize {
        let todas: Vec<SesionViva> = self.hilos.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, s)| s).collect();
        let n = todas.len();
        for s in todas {
            matar_grupo(s.pid);
        }
        n
    }
}

pub(super) fn opcion_permiso_de_una_vez(opcion: &Value) -> bool {
    matches!(opcion["kind"].as_str(), Some("allow_once" | "reject_once"))
}

fn lanzar_prompt(
    app: EmisorEventos,
    hilo: String,
    gen: u64,
    conn: Arc<Conexion>,
    sesion: String,
    estado: Arc<Mutex<EstadoSesion>>,
    prompt: Vec<Value>,
) {
    {
        let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
        if e.prompts_vivos == 0 {
            e.inicio_turno = Some(Instant::now());

            e.bloque_texto = Default::default();
        }
        e.prompts_vivos += 1;
    }
    tokio::spawn(async move {
        let r = conn.pedir("session/prompt", json!({ "sessionId": sesion, "prompt": prompt }), None).await;
        let ev_final = {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            e.prompts_vivos = e.prompts_vivos.saturating_sub(1);
            if e.prompts_vivos > 0 {
                None
            } else {
                let dur = e.inicio_turno.take().map(|t| t.elapsed().as_millis() as u64);
                let (ti, to) = match &r {
                    Ok(v) => (
                        v["usage"]["inputTokens"].as_u64().or_else(|| v["usage"]["input_tokens"].as_u64()),
                        v["usage"]["outputTokens"].as_u64().or_else(|| v["usage"]["output_tokens"].as_u64()),
                    ),
                    Err(_) => (None, None),
                };
                Some(match r {
                    Ok(v) => {
                        let parada = v["stopReason"].as_str().unwrap_or("end_turn");
                        let ok = matches!(parada, "end_turn" | "max_tokens" | "max_turn_requests");
                        Evento::Turno {
                            ok,
                            texto: None,
                            costo: None,
                            medicion: None,
                            duracion_ms: dur,
                            tokens_entrada: ti,
                            tokens_salida: to,
                            cache_read_tokens: None,
                            cache_write_tokens: None,
                            motivo: (!ok).then(||super::claude::motivo_cuota(parada)).flatten(),
                                error: (!ok).then(|| match parada {
                                "cancelled" => "Detenido".to_owned(),
                                "refusal" => "El agente se negó a responder".to_owned(),
                                otro => otro.to_owned(),
                            }),
                        }
                    }
                    Err(err) => Evento::Turno {
                        ok: false,
                        texto: None,
                        costo: None,
                        medicion: None,
                        duracion_ms: dur,
                        tokens_entrada: None,
                        tokens_salida: None,
                        cache_read_tokens: None,
                        cache_write_tokens: None,
                        motivo: super::claude::motivo_cuota(&err),
                            error: Some(err),
                    },
                })
            }
        };
        if let Some(ev) = ev_final {
            emitir(&app, &hilo, gen, ev);
        }
    });
}
