//! Ejecutable único: ventana, daemon y servidor MCP local según los argumentos.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let p = gestor_lib::motor::puente::servidor_mcp;
    match args.get(1).map(String::as_str) {
        Some("mcp-lanzar") => std::process::exit(gestor_lib::motor::daemon::ejecutar_lanzador_mcp(&args[2..])),
        Some("--daemon") => std::process::exit(gestor_lib::motor::daemon::ejecutar_proceso_daemon()),
        Some("--hook-pretool") => std::process::exit(gestor_lib::motor::contexto::ejecutar_hook_pretool_claude()),
        Some("--mcp-puente") => return p(&args[2..]),
        Some("--mcp-gestor") => return gestor_lib::motor::puente::servidor_gestor(),
        Some("--mcp-ramas") => return gestor_lib::motor::puente::servidor_ramas(&args[2..]),
        Some("--mcp-sala") => return gestor_lib::motor::puente::servidor_sala(&args[2..]),
        Some("--cli") => std::process::exit(gestor_lib::motor::puente::cli(&args[2..])),
        _ => {}
    }

    let nombre = std::path::Path::new(&args[0]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let es_flag_launchservices = args.get(1).is_some_and(|a| a.starts_with("-psn_") || a.starts_with("-NS"));
    if nombre == "gestor" || (args.len() > 1 && !es_flag_launchservices) {
        std::process::exit(gestor_lib::motor::puente::cli(&args[1..]));
    }
    gestor_lib::run()
}
