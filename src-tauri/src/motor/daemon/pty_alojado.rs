//! Terminales alojadas en el daemon, recuperables por posición.

use super::{mutex, EmisorEventos, EventoBus, NucleoDaemon};
use crate::motor::pty::{clamp_dimension, OpcionesPty};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) fn es_accion(accion: &str) -> bool {
    matches!(
        accion,
        "pty_abrir"
            | "pty_escribir"
            | "pty_redimensionar"
            | "pty_capturar"
            | "pty_listar"
            | "pty_cerrar"
            | "pty_cerrar_hilo"
            | "mcp_terminal_abrir"
            | "mcp_terminal_enviar"
            | "mcp_terminal_capturar"
            | "mcp_terminal_cerrar"
    )
}

impl NucleoDaemon {
    pub(super) fn accion_pty(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        actor: Option<&str>,
    ) -> Value {
        if !self.daemon_propietario {
            let error = if actor.is_some() {
                "GESTOR_ACCION_NO_IMPLEMENTADA"
            } else {
                "DAEMON_NO_PROPIETARIO"
            };
            return json!({"ok": false, "error": error});
        }
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        {
            let estado = mutex(&self.estado);
            if estado.bloqueado || estado.apagando || self.detener.load(Ordering::Acquire) {
                return json!({"ok": false, "error": "DAEMON_LOCKED"});
            }
        }
        match self.operar_pty(accion, req, actor) {
            Ok(mut r) => {
                r["ok"] = json!(true);
                r
            }
            Err(error) => json!({"ok": false, "error": error}),
        }
    }

    fn operar_pty(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let datos = if actor.is_some() {
            req.get("datos").unwrap_or(req)
        } else {
            req
        };
        let origen = if actor.is_some() || req["origen"] == "mcp" {
            "mcp"
        } else {
            "ui"
        };
        let meta = actor
            .map(|h| {
                self.meta_hilo(h)
                    .ok_or("[Seguridad] El hilo ya no está registrado.")
            })
            .transpose()?;
        let id = datos
            .get("sesion_id")
            .or_else(|| datos.get("sesionId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(m) = &meta {
            if accion != "mcp_terminal_abrir" {
                self.pty.autorizar_sesion_mcp(id, &m.hilo_id, &m.conv_id)?;
            }
        }
        match accion {
            "pty_abrir" => {
                let opciones = serde_json::from_value(req["opciones"].clone())
                    .map_err(|e| format!("Opciones de PTY inválidas: {e}"))?;
                self.abrir_pty(opciones, origen)
            }
            "mcp_terminal_abrir" => {
                let meta = meta.ok_or("[Seguridad] Falta el hilo de la terminal.")?;
                let dimension = |k| {
                    clamp_dimension(
                        datos[k].as_u64().map(|n| n.min(500) as u16),
                        if k == "cols" { 100 } else { 24 },
                    )
                };
                let opciones = OpcionesPty {
                    cwd: datos["cwd"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&meta.cwd)
                        .to_owned(),
                    comando: datos["comando"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    args: datos["args"].as_array().map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    }),
                    cols: Some(dimension("cols")),
                    rows: Some(dimension("rows")),
                    hilo: Some(meta.hilo_id),
                    ..OpcionesPty::default()
                };
                self.abrir_pty(opciones, origen)
            }
            "pty_escribir" => {
                self.pty
                    .escribir(id, datos["datos"].as_str().ok_or("Falta datos")?, origen)
            }
            "mcp_terminal_enviar" => {
                let mut entrada = ["datos", "texto", "entrada"]
                    .iter()
                    .find_map(|&k| datos[k].as_str())
                    .unwrap_or("")
                    .to_owned();
                if datos["enter"] == true {
                    entrada.push('\r');
                }
                if entrada.is_empty() {
                    return Err("Falta el texto a enviar.".into());
                }
                self.pty.escribir(id, &entrada, origen)
            }
            "pty_redimensionar" => {
                let dimension = |k| req[k].as_u64().map(|n| n.min(u64::from(u16::MAX)) as u16);
                self.pty.redimensionar(
                    id,
                    dimension("cols").ok_or("Falta cols")?,
                    dimension("rows").ok_or("Falta rows")?,
                )
            }
            "pty_capturar" | "mcp_terminal_capturar" => {
                let lineas = datos
                    .get("ultimas_lineas")
                    .or_else(|| datos.get("ultimasLineas"))
                    .and_then(Value::as_u64);
                let limpiar = datos
                    .get("limpiar_ansi")
                    .or_else(|| datos.get("limpiarAnsi"))
                    .and_then(Value::as_bool);
                self.pty.capturar_desde(
                    id,
                    datos["desdeSeq"].as_u64(),
                    lineas.map(|n| n.min(5000) as usize),
                    limpiar.unwrap_or(true),
                )
            }
            "pty_listar" => Ok(json!({"sesiones": self.pty.listar()})),
            "pty_cerrar" | "mcp_terminal_cerrar" => self.pty.cerrar(id, origen),
            "pty_cerrar_hilo" => {
                let h = req["hiloId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Falta hiloId")?;
                let cerradas = self.pty.cerrar_de_hilo_salvo_relevo(
                    h,
                    req["conservarTerminales"].as_bool(),
                    "sistema",
                );
                Ok(json!({"cerradas": cerradas}))
            }
            _ => Err("Acción de terminal desconocida".into()),
        }
    }

    fn abrir_pty(
        self: &Arc<Self>,
        mut opciones: OpcionesPty,
        origen: &str,
    ) -> Result<Value, String> {
        opciones.hilo_token = None;
        opciones.origen = Some(origen.to_owned());
        if opciones.puerto_gestor.is_none() {
            let puerto = self.puerto_gestor.load(Ordering::Relaxed);
            opciones.puerto_gestor = (puerto > 0).then_some(puerto);
        }
        let dueno = opciones.hilo.as_deref().and_then(|h| self.meta_hilo(h));
        if origen == "mcp" {
            if dueno.is_none() {
                return Err("[Seguridad] La terminal MCP requiere un hilo registrado.".into());
            }
            let mut aleatorio = Zeroizing::new([0; 32]);
            getrandom::fill(&mut *aleatorio)
                .map_err(|_| "No se pudo emitir la identidad de la terminal.")?;
            let hex: String = aleatorio.iter().map(|b| format!("{b:02x}")).collect();
            opciones.hilo_token = Some(format!("pty-{hex}"));
        }

        let nucleo = Arc::downgrade(self);
        let secuencia = AtomicU64::new(0);
        let emisor = EmisorEventos::desde_fn(move |tipo, payload| {
            let Some(n) = nucleo.upgrade() else {
                return;
            };
            if tipo == "pty_estado" && payload["codigoSalida"].is_number() {
                if let Some(id) = payload["sesionId"].as_str() {
                    n.quitar_proceso(&format!("pty:{id}"));
                }
            }
            let estado = mutex(&n.estado);
            if estado.bloqueado {
                return;
            }

            let _ = n.bus.tx.send(EventoBus {
                canal: super::canal_de_evento(&payload),
                tipo: tipo.to_owned(),
                seq: secuencia.fetch_add(1, Ordering::Relaxed) + 1,
                ts_ms: super::ahora_ms(),
                payload,
            });
        });
        self.pty.abrir_alojada(&emisor, opciones, dueno.as_ref(), |id, pgid| {
            self.registrar_proceso(&format!("pty:{id}"), pgid, "Terminal alojada");
        })
    }
}
