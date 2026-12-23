//! Conexión con Microsoft Teams mediante MCP.

use crate::motor::{daemon::MetaHilo, iterm, nuevos, sistema};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

const PAQUETE: &str = "@floriscornel/teams-mcp@1.0.1";
const LANZADOR: &str = "/usr/bin/env";

pub(crate) const LECTURAS: &[&str] = &[
    "auth_status",
    "get_current_user",
    "search_users",
    "get_user",
    "list_teams",
    "list_channels",
    "get_channel_messages",
    "get_channel_message_replies",
    "list_team_members",
    "search_users_for_mentions",
    "list_chats",
    "get_chat_messages",
    "search_messages",
    "get_my_mentions",
];

fn entrada(prefs: &sistema::Datos, actor: &MetaHilo) -> Option<Value> {
    if actor.chat_id.as_deref().is_none_or(str::is_empty)
        || actor.es_sala
        || actor.forzar_sin_bypass_http
        || actor.webhook_restringido
        || !Path::new(&actor.cwd).is_absolute()
    {
        return None;
    }
    let lista = prefs.otros.get("integraciones")?["mcp"].as_array()?;
    let mut entradas = lista.iter().filter(|m| m["nombre"] == "teams");
    let m = entradas.next()?;
    if entradas.next().is_some()
        || m["spec"]["nativo"] != "teams"
        || m["enChats"] != true
        || ((actor.es_nodo_flujo || !actor.flujo_id.is_empty()) && m["enFlujos"] != true)
    {
        return None;
    }
    let mut spec = json!({"nativo":"teams","enFlujos":m["enFlujos"] == true,
        "escritura":m["spec"]["escritura"] == true && crate::motor::daemon::modo_efectivo(actor) != "plan"});
    if m["alcance"] != "global" {
        if m["alcance"] != "proyectos" || !m["proyectos"].is_array() {
            return None;
        }
        spec["proyectosPermitidos"] = m["proyectos"].clone();
    }
    nuevos::mcp_permitido_en_proyecto(&spec, &actor.cwd).then_some(spec)
}

pub fn para_arranque_mcp(actor: &MetaHilo) -> Option<serde_json::Map<String, Value>> {
    let prefs = sistema::cargar_datos_disco_en(&sistema::soporte())?;
    Some(serde_json::Map::from_iter([(
        "teams".into(),
        entrada(&prefs, actor)?,
    )]))
}

pub(crate) fn consultar(
    prefs: &sistema::Datos,
    actor: &MetaHilo,
    datos: &Value,
) -> Result<Value, String> {
    if entrada(prefs, actor).is_none() {
        return Err("Teams no está habilitado para este chat y proyecto.".into());
    }
    let herramienta = datos["herramienta"]
        .as_str()
        .filter(|t| LECTURAS.contains(t))
        .ok_or("Se requiere una herramienta de lectura de Teams.")?;
    let vacio = json!({});
    let argumentos = datos.get("argumentos").unwrap_or(&vacio);
    if !argumentos.is_object()
        || datos.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !matches!(k.as_str(), "argumentos" | "herramienta"))
        })
    {
        return Err("Indica sólo la herramienta y un objeto de argumentos.".into());
    }
    super::mcp_llamar(&json!({"nativo":"teams"}), Some(herramienta), argumentos)
}

fn argumentos(perfil: &Path, npx: &Path, escritura: bool) -> Result<Vec<String>, String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(perfil)
        .map_err(|e| format!("No se pudo preparar el perfil de Teams: {e}"))?;
    let meta = fs::symlink_metadata(perfil).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err("El perfil de Teams debe ser una carpeta privada (0700).".into());
    }
    let bin = npx
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or("Ruta de npx inválida")?;

    let mut args = vec![
        "-i".into(),
        format!("HOME={}", perfil.display()),
        format!("PATH={}:/usr/bin:/bin", bin.display()),
        "/bin/sh".into(),
        "-c".into(),
        r#"umask 077; cd "$HOME" && exec "$@""#.into(),
        "teams".into(),
        npx.to_string_lossy().into_owned(),
        "-y".into(),
        "--ignore-scripts".into(),
        "--prefer-offline".into(),
        PAQUETE.into(),
    ];
    if !escritura {
        args.push("--read-only".into());
    }
    Ok(args)
}

fn preparar(escritura: bool) -> Result<Vec<String>, String> {
    let npx = sistema::ruta_bin("npx").ok_or("Instala Node.js con npm y npx para usar Teams.")?;
    argumentos(&sistema::soporte().join("teams-mcp"), &npx, escritura)
}

pub(super) fn servidor(escritura: bool) -> Result<Value, String> {
    Ok(json!({"command": LANZADOR, "args": preparar(escritura)?}))
}

pub fn sesion_terminal(
    cerrar: bool,
    escritura: bool,
    terminal: Option<&str>,
) -> Result<String, String> {
    let mut args = preparar(escritura)?;
    args.push(if cerrar { "logout" } else { "authenticate" }.into());
    iterm::abrir_en(
        terminal,
        &sistema::home().to_string_lossy(),
        LANZADOR,
        &args,
    )
}

pub(super) fn orientar_inicio(resultado: &mut Value) {
    if resultado["content"][0]["text"]
        .as_str()
        .is_some_and(|s| s.contains("Not authenticated."))
    {
        resultado["content"][0]["text"] = json!(
            "No se pudo verificar la sesión. Usa «Iniciar sesión» en Ajustes › Integraciones y MCP › Microsoft Teams y vuelve a probar."
        );
    }
}
