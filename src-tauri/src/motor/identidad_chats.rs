//! Identidad estable de cada conversación.

use super::sistema::Datos;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn identidad(partes: &[&str]) -> String {
    let bytes = serde_json::to_vec(partes).expect("lista de cadenas");
    format!("chat-v1-{}", hex::encode(Sha256::digest(bytes)))
}

pub(crate) fn sesion_del_rol(d: &Datos, flujo: &str, nodo: &str) -> Option<(String, String, String)> {
    let mut filas = d.otros.get("flujos")?.as_array()?.iter()
        .filter(|f| f["id"] == flujo)
        .filter_map(|f| f["nodos"].as_array())
        .flatten()
        .filter(|n| n["id"] == nodo);
    let n = filas.next()?;
    if filas.next().is_some() { return None; }
    let s = &n["sesionInterna"];
    let proveedor = s["proveedor"].as_str()?;
    let id = s["id"].as_str().unwrap_or("");
    let chat = match s["chatId"].as_str().filter(|c| !c.is_empty()) {
        Some(c) => c.to_owned(),
        None if !id.is_empty() => identidad(&["rol", flujo, n["rol"].as_str()?, proveedor, id]),
        None => return None,
    };
    super::daemon::validar_chat_id(&chat).ok()?;
    Some((chat, proveedor.to_owned(), id.to_owned()))
}

pub fn completar(d: &mut Datos, conversaciones: &Value) {
    let prefs = &mut d.otros;
    for f in prefs
        .get_mut("flujos")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(flujo) = f["id"].as_str().map(str::to_owned) else {
            continue;
        };
        for n in f
            .get_mut("nodos")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let s = &n["sesionInterna"];
            if s["chatId"].as_str().is_some_and(|id| !id.is_empty()) {
                continue;
            }
            let (Some(rol), Some(id)) = (n["rol"].as_str(), s["id"].as_str()) else {
                continue;
            };
            if id.is_empty() || rol.is_empty() {
                continue;
            }
            let clave = identidad(&[
                "rol",
                &flujo,
                rol,
                s["proveedor"].as_str().unwrap_or(""),
                id,
            ]);
            n["sesionInterna"]["chatId"] = json!(clave);
        }
    }
    let Some(convs) = conversaciones["convs"].as_object() else {
        return;
    };
    let mut ids = prefs
        .get("chatIdsConBorrador")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let nativos = prefs.get("chatIdsPorSesionNativa").unwrap_or(&Value::Null);
    let mut abiertas = std::collections::HashMap::new();
    for p in prefs
        .get("pestanas")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !p["forkPendiente"].is_null()
            || !p["motorSinIdentidad"].is_null()
            || p["nuevoSinSesion"] == true
        {
            continue;
        }
        if let (Some(id), Some(chat)) = (
            p["conv"].as_str().or_else(|| p["id"].as_str()),
            p["chatId"].as_str(),
        ) {
            abiertas
                .entry(id)
                .and_modify(|v| *v = None)
                .or_insert(Some(chat));
        }
    }
    for c in convs.values() {
        let Some(id) = c["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        if ids.contains_key(id) {
            continue;
        }
        let mut candidatos = std::collections::HashSet::new();

        #[cfg(feature = "entrega-durable")]
        if c["esRamaFork"] == true {
            if let Some(padre) = c["padreConvId"].as_str().filter(|p| *p != id) {
                if let Some(ramas) = convs.get(padre).and_then(|p| p["ramas"].as_array()) {
                    for ficha in ramas.iter().filter(|r| r["conv"] == id && r["modo"] == "fork") {
                        if let Some(chat) = ficha["chatId"].as_str().filter(|s| !s.is_empty()) {
                            candidatos.insert(chat.to_owned());
                        }
                    }
                }
            }
        }
        if let Some(sesiones) = c["sesiones"].as_object() {
            for (prov, s) in sesiones {
                if let Some(sid) = s["id"].as_str() {
                    for v in [
                        nativos[sid][prov.as_str()].as_str(),
                        ids.get(sid).and_then(Value::as_str),
                        abiertas.get(sid).copied().flatten(),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        candidatos.insert(v.to_owned());
                    }
                }
            }
        }
        let chat = abiertas
            .get(id)
            .copied()
            .flatten()
            .map(str::to_owned)
            .or_else(|| (candidatos.len() == 1).then(|| candidatos.into_iter().next().unwrap()))
            .unwrap_or_else(|| identidad(&["conv", id]));
        ids.insert(id.into(), json!(chat));
    }
    if !ids.is_empty() {
        prefs.insert("chatIdsConBorrador".into(), Value::Object(ids));
    }
}
