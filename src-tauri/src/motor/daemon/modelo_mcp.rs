//! Cambio de modelo solicitado por el propio agente.

use super::*;

pub(super) const OPERACION_NO_DISPONIBLE: &str =
    "Operación de modelo no disponible para este chat y solicitud";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ActorModelo {
    pub hilo: String,
    pub chat: String,
    pub conv: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TurnoModelo {
    pub turno: String,
    pub gen: u64,
    pub sesion: String,
    pub instancia: String,
}

#[derive(Debug)]
pub(super) struct SolicitudModelo {
    pub id: String,
    pub modelo: Option<String>,
    pub esfuerzo: Option<String>,
}

impl SolicitudModelo {
    fn leer(datos: &Value) -> Result<Self, String> {
        crate::motor::puente::validar_cambio_modelo(datos)?;
        let campo = |clave: &str| datos[clave].as_str().map(str::trim);
        let modelo = campo("modelo").map(str::to_ascii_lowercase);
        let esfuerzo = campo("esfuerzo")
            .map(str::to_ascii_lowercase)
            .map(|esfuerzo| {
                if esfuerzo == "default" {
                    "auto".into()
                } else {
                    esfuerzo
                }
            });
        if datos.get("flujo").is_some()
            || datos.get("continuar_mensaje").is_some()
            || campo("hilo").is_some_and(|hilo| hilo != "actual")
            || campo("proveedor")
                .is_some_and(|p| !matches!(p.to_ascii_lowercase().as_str(), "codex" | "openai"))
            || (modelo.is_none() && esfuerzo.is_none())
        {
            return Err("operacion_id sólo admite modelo o esfuerzo en el chat Codex propio, sin continuación.".into());
        }
        Ok(Self {
            id: campo("operacion_id")
                .ok_or("Falta operacion_id")?
                .to_owned(),
            modelo,
            esfuerzo,
        })
    }

    pub(super) fn normalizada(&self) -> Value {
        json!({"modelo":self.modelo,"esfuerzo":self.esfuerzo})
    }

    pub(super) fn acuse(&self, actor: &ActorModelo, estado: &str, spec: &Value) -> Value {
        json!({"ok":true,"programadoAlCerrarTurno":true,"hilo":actor.hilo,
            "proveedorActual":"codex","proveedorDestino":"codex",
            "modeloDestino":spec["modelo"].as_str().filter(|m| !m.is_empty()).unwrap_or("auto"),
            "esfuerzoDestino":spec["esfuerzo"].as_str().filter(|e| !e.is_empty()).unwrap_or("auto"),
            "tareaId":self.id,"estado":estado})
    }
}

impl NucleoDaemon {
    pub(super) fn actor_modelo_mcp(&self, token: &str) -> Result<ActorModelo, String> {
        if !self.daemon_propietario || self.esta_bloqueado() {
            return Err("El cambio requiere un daemon propietario desbloqueado".into());
        }
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Se requiere un token de chat válido".into());
        }
        let hilo = self
            .hilo_de_token(token)
            .ok_or("Se requiere un token de chat válido")?;
        let meta = self
            .meta_hilo(&hilo)
            .filter(|m| {
                !m.es_sala
                    && !m.webhook_restringido
                    && !m.forzar_sin_bypass_http
                    && !m.conv_id.is_empty()
                    && !self.es_hilo_dag(&hilo)
            })
            .ok_or(OPERACION_NO_DISPONIBLE)?;
        autorizar_accion_mcp("cambiar_modelo", &Value::Null, Some(&meta), false)?;
        Ok(ActorModelo {
            hilo,
            chat: meta
                .chat_id
                .filter(|id| !id.is_empty())
                .ok_or(OPERACION_NO_DISPONIBLE)?,
            conv: meta.conv_id,
        })
    }

    pub(super) async fn cambiar_modelo_mcp(
        self: &Arc<Self>,
        datos: &Value,
        hilo_declarado: Option<&Value>,
        token: Zeroizing<String>,
    ) -> Result<Value, String> {
        let solicitud = SolicitudModelo::leer(datos)?;
        let actor = {
            let _identidad = mutex(&self.identidades_io);
            let actor = self.actor_modelo_mcp(&token)?;
            if hilo_declarado.is_some_and(|h| h.as_str() != Some(actor.hilo.as_str())) {
                return Err(OPERACION_NO_DISPONIBLE.into());
            }
            actor
        };
        let (acuse, actor, solicitud, token) = {
            let nucleo = self.clone();
            tokio::task::spawn_blocking(move || {
                let acuse = nucleo.modelo_mcp_durable(&token, &actor, &solicitud, None);
                (acuse, actor, solicitud, token)
            })
            .await
            .map_err(|_| "No se pudo consultar la operación de modelo")?
        };
        if let Some(acuse) = acuse? {
            return Ok(acuse);
        }
        self.admitir_modelo_codex(actor, solicitud, token).await
    }
}
