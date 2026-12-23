//! Módulos del núcleo.

pub mod chats;
pub mod claude;
pub mod contenido;
pub mod iterm;
pub mod sistema;
pub mod identidad_chats;
pub mod codex;
pub mod extras;
pub mod puente;
pub mod gemini;
pub mod nuevos;
pub mod notificaciones;
pub mod flujos_v2;
pub mod vigencia_publica;
pub mod cripto_pq;
pub mod salas;
pub mod telemetria;
pub mod contexto;
pub mod repomap;
pub mod memoria;
pub mod auth;
pub mod daemon;
pub mod bitacora;
pub mod qr;
pub mod confinamiento;
pub mod git_studio;
pub mod pty;
pub mod cuota_proto;
pub mod acp_universal;
pub mod skills_nativas;
pub mod emisor;
pub mod dag_tokio;
pub mod ffi_daemon;
pub mod ejecutor_agentico;
pub mod actualizador;
pub mod clis;
pub mod adjuntos;
pub(crate) mod voz;
pub(crate) mod minuta;
mod lecturas_mcp;
pub(crate) mod cobertura_mcp;

pub(crate) fn validar_modelo_proveedor(proveedor: &str, modelo: &str) -> Result<(), String> {
    let modelo = modelo.trim().to_ascii_lowercase();
    let familia = if modelo.starts_with("claude-") {
        Some("claude")
    } else if modelo.starts_with("gemini-") {
        Some("gemini")
    } else if ["gpt-", "codex-", "o1-", "o3-", "o4-"].iter().any(|p| modelo.starts_with(p))
        || matches!(modelo.as_str(), "codex" | "o1" | "o3" | "o4")
    {
        Some("codex")
    } else {
        None
    };
    if matches!(proveedor, "claude" | "codex") && familia.is_some_and(|f| f != proveedor) {
        return Err("MODELO_NO_CORRESPONDE".into());
    }
    Ok(())
}

pub(super) type LanzarAcp = Box<dyn FnOnce(&mut tokio::process::Command) -> Result<tokio::process::Child, String> + Send>;

pub(super) struct SesionAcpIniciada {
    pub gen: u64,
    pub sesion: String,
    pub puede_cargar: bool,
}
