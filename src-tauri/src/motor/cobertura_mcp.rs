//! Operaciones MCP compartidas por el puente local y el daemon.

use super::{
    auth::MotorAuth,
    daemon::{self, MetaHilo},
    dag_tokio::{self, DefinicionFlujo, OpcionesCorrida},
    sistema,
};
use serde_json::{json, Map, Value};
use std::path::Path;
use zeroize::Zeroizing;

pub(super) const ACCIONES: &[&str] = &[
    "ejecutar_flujo_dag",
    "cancelar_corrida_flujo",
    "renombrar",
    "terminal_listar",
    "telemetria_anomalias",
    "telemetria_trazas",
    "preferencias",
];

pub(super) const CLAVES_PREFERENCIAS: &[&str] = &[
    "skin",
    "escala",
    "anchoChat",
    "translucidez",
    "ocultarTemporales",
];

pub(super) fn cadena<'a>(datos: &'a Value, clave: &str) -> Result<&'a str, String> {
    datos[clave]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("Falta {clave}."))
}

pub(super) fn chat(actor: &MetaHilo) -> Result<&str, String> {
    actor
        .chat_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or("Falta identidad estable del chat.".into())
}

pub(super) fn autorizar(
    accion: &str,
    datos: &Value,
    actor: Option<&MetaHilo>,
    sala: bool,
) -> Result<(), String> {
    if sala {
        return Err(format!(
            "[Seguridad] «{accion}» está vedada a las Salas compartidas."
        ));
    }
    daemon::autorizar_accion_mcp(accion, datos, actor, false)
}

pub(super) fn opciones_dag(actor: &MetaHilo) -> OpcionesCorrida {
    let techo = super::puente::techo_de_actor(actor);
    OpcionesCorrida {
        sin_bypass: techo.sin_bypass,
        forzar_modo_plan: techo.forzar_modo_plan,
        sin_ventana: true,
        origen: Some("pipeline".into()),
        ..Default::default()
    }
}

pub(super) fn mismo_proyecto(a: &str, b: &str) -> bool {
    if !Path::new(a).is_absolute() || !Path::new(b).is_absolute() {
        return false;
    }
    std::fs::canonicalize(a)
        .ok()
        .zip(std::fs::canonicalize(b).ok())
        .is_some_and(|(a, b)| a == b)
}

pub(super) fn validar_flujo(def: &DefinicionFlujo, actor: &MetaHilo) -> Result<(), String> {
    if !def.reutilizable && def.id != actor.flujo_id && !mismo_proyecto(&def.cwd, &actor.cwd) {
        return Err("Flujo no visible para este chat.".into());
    }
    dag_tokio::validar_dag(def)?;
    Ok(())
}

pub(super) fn preferencia(base: &Path, datos: &Value) -> Result<Value, String> {
    if datos.get("fijar").is_some() {
        return Err("preferencias admite sólo lectura.".into());
    }
    let solicitadas = match datos.get("leer") {
        Some(v) => {
            let claves = v
                .as_array()
                .ok_or("leer debe contener una lista de claves.")?;
            if claves.len() > CLAVES_PREFERENCIAS.len() {
                return Err("Demasiadas claves de preferencias.".into());
            }
            claves
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|k| CLAVES_PREFERENCIAS.contains(k))
                        .ok_or("Clave de preferencia no disponible.")
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        None => CLAVES_PREFERENCIAS.to_vec(),
    };
    let d = sistema::cargar_datos_disco_en(base).unwrap_or_default();
    let mut salida = Map::new();
    for clave in solicitadas {
        let v = d.otros.get(clave).unwrap_or(&Value::Null);
        let seguro = match clave {
            "skin" => v
                .as_str()
                .filter(|s| {
                    [
                        "prettycode",
                        "grafito",
                        "salvia",
                        "bruma",
                        "tinta",
                        "ambar",
                        "fosforo",
                        "medianoche",
                        "aurora",
                        "papel",
                        "arena",
                        "sistema",
                    ]
                    .contains(s)
                })
                .map_or(json!("prettycode"), |s| json!(s)),
            "anchoChat" => v
                .as_str()
                .filter(|s| ["amplio", "normal", "completo"].contains(s))
                .map_or(json!("amplio"), |s| json!(s)),
            "escala" => json!(v.as_f64().unwrap_or(1.0).clamp(0.75, 1.6)),
            "translucidez" => json!(v.as_f64().unwrap_or(0.6).clamp(0.0, 1.0)),
            "ocultarTemporales" => json!(v.as_bool().unwrap_or(true)),
            _ => continue,
        };
        salida.insert(clave.into(), seguro);
    }
    Ok(json!({"preferencias":salida}))
}

pub(super) fn renombrar(
    base: &Path,
    datos: &Value,
    actor: &MetaHilo,
    claves: Claves<'_>,
) -> Result<Value, String> {
    let id = cadena(datos, "id")?;
    let nombre = cadena(datos, "nombre")?;
    if nombre.chars().count() > 160 || nombre.chars().any(char::is_control) {
        return Err("Nombre inválido: máximo 160 caracteres y sin caracteres de control.".into());
    }
    let nombre = nombre.trim();
    let tipo = cadena(datos, "tipo")?;
    let cambio = match tipo {
        "chat" => {
            if actor.conv_id.is_empty()
                || (id != actor.conv_id && Some(id) != actor.chat_id.as_deref())
            {
                return Err("El chat no corresponde a la identidad del token.".into());
            }
            super::extras::conversaciones_renombrar(base, &actor.conv_id, nombre, claves)?
        }
        "flujo" => sistema::renombrar_flujo_guardado(base, id, nombre, actor)?,
        "reunion" => {
            claves.confirmar_modo_guardado(base)?;
            return super::voz::reuniones::renombrar_mcp(base, id, nombre, &actor.cwd, claves)
        }
        _ => return Err("tipo debe ser chat, flujo o reunion.".into()),
    };
    let id_registro = if tipo == "chat" { &actor.conv_id } else { id };
    Ok(json!({"ok":true,"tipo":tipo,"id":id_registro,"nombre":nombre,"renombradoMs":cambio}))
}

pub(super) enum Claves<'a> {
    App(&'a std::sync::Arc<MotorAuth>),
    Daemon {
        dek: Option<&'a [u8; 32]>,
        protegido: bool,
    },
}

impl Claves<'_> {
    fn confirmar_modo_guardado(&self, base: &Path) -> Result<(), String> {
        let modo = sistema::modo_protegido_para_guardar(base)?;
        if let Self::Daemon { protegido, .. } = self {
            if modo != *protegido {
                return Err("Cambió el modo de la bóveda mientras se guardaba. Vuelve a intentarlo.".into());
            }
        }
        Ok(())
    }

    pub(super) fn leer_conversaciones(&self, base: &Path) -> Result<Value, String> {
        match self {
            Self::App(auth) => {
                self.confirmar_modo_guardado(base)?;
                Ok(auth
                    .reposo_leer_json(&base.join("conversaciones.json"), "conversaciones.json")?
                    .unwrap_or_default())
            }
            Self::Daemon { dek, protegido } => {
                let dek = if *protegido { *dek } else { None };
                super::lecturas_mcp::leer_conversaciones(base, dek)
            }
        }
    }

    pub(super) fn escribir_conversaciones(&self, base: &Path, datos: &Value) -> Result<(), String> {
        let ruta = base.join("conversaciones.json");

        self.confirmar_modo_guardado(base)?;
        match self {
            Self::App(auth) => auth.reposo_escribir_json(&ruta, "conversaciones.json", datos),
            Self::Daemon { dek, protegido } => {
                let claro = Zeroizing::new(serde_json::to_vec(datos).map_err(|e| e.to_string())?);
                if *protegido {
                    let sobre = MotorAuth::sellar_sobre_json(
                        dek.ok_or("DAEMON_LOCKED")?,
                        "conversaciones.json",
                        &claro,
                    )?;
                    let bytes = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
                    sistema::escribir_privado_0600(&ruta, &bytes)
                } else {
                    sistema::escribir_privado_0600(&ruta, &claro)
                }
            }
        }
    }
}

pub(super) fn cambiar_nombre(ficha: &mut Value, campo: &str, nombre: &str) -> u64 {
    let ts = daemon::ahora_ms().max(
        ficha["renombradoMs"]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(1),
    );
    ficha[campo] = json!(nombre);
    ficha["modificado"] = json!(ts);
    ficha["renombradoMs"] = json!(ts);
    ts
}

pub(super) fn conservar_nombre(previa: &Value, actual: &mut Value, campo: &str) {
    if let Some(ts) = previa["renombradoMs"]
        .as_u64()
        .filter(|ts| *ts > actual["renombradoMs"].as_u64().unwrap_or(0))
    {
        actual[campo] = previa[campo].clone();
        actual["renombradoMs"] = json!(ts);
    }
}
