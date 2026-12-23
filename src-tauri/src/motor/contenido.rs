//! Contenido enriquecido común al streaming y al historial.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MAX_IMAGEN_B64: usize = 12 * 1024 * 1024;
const MAX_CADENA: usize = 200_000;
const MAX_LINEAS_PARCHE: usize = 3000;
pub const MAX_TEXTO_RESULTADO: usize = 20_000;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Imagen {
    pub mime: String,
    pub datos: String,
}

pub fn recortar(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_owned();
    }
    let mut corte = n;
    while !s.is_char_boundary(corte) {
        corte -= 1;
    }
    format!("{}\n… (recortado)", &s[..corte])
}

pub fn mime_imagen_seguro(m: &str) -> bool {
    m.starts_with("image/")
        && m.len() > 6
        && m.len() <= 64
        && m[6..].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
}

pub fn base64_seguro(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= MAX_IMAGEN_B64
        && d.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_' | b'\n' | b'\r'))
}

pub fn imagenes_de(c: &Value) -> (Vec<Imagen>, usize) {
    let mut out = Vec::new();
    let mut omitidas = 0;
    if let Some(a) = c.as_array() {
        for b in a.iter().filter(|b| b["type"] == "image") {
            let src = &b["source"];
            match (src["data"].as_str(), src["media_type"].as_str()) {
                (Some(d), Some(m)) if mime_imagen_seguro(m) && base64_seguro(d) => {
                    out.push(Imagen { mime: m.to_owned(), datos: d.to_owned() })
                }
                _ => omitidas += 1,
            }
        }
    }
    (out, omitidas)
}

pub fn texto_resultado(c: &Value) -> String {
    let t = match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().map(str::to_owned),
                Some("tool_reference") => b["tool_name"].as_str().map(|n| format!("→ {n}")),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    recortar(&t, MAX_TEXTO_RESULTADO)
}

pub fn detalle_de(tur: &Value) -> Option<Value> {
    if !tur.is_object() {
        return None;
    }
    fn limpiar(v: &Value, prof: usize) -> Value {
        match v {
            Value::String(s) => Value::String(recortar(s, MAX_CADENA)),
            Value::Array(a) => Value::Array(a.iter().take(MAX_LINEAS_PARCHE).map(|x| limpiar(x, prof + 1)).collect()),
            Value::Object(o) if prof < 6 => {
                let mut m = Map::new();
                for (k, x) in o {
                    if matches!(k.as_str(), "base64" | "originalFile" | "contentNotInModelContext") {
                        continue;
                    }
                    m.insert(k.clone(), limpiar(x, prof + 1));
                }
                Value::Object(m)
            }
            Value::Object(_) => Value::Null,
            otro => otro.clone(),
        }
    }
    Some(limpiar(tur, 0))
}

pub fn mensaje_usuario(texto: &str, imagenes: &[Imagen]) -> Value {
    if imagenes.is_empty() {
        return Value::String(texto.to_owned());
    }
    let mut partes: Vec<Value> = imagenes
        .iter()
        .map(|i| serde_json::json!({ "type": "image", "source": { "type": "base64", "media_type": i.mime, "data": i.datos } }))
        .collect();
    if !texto.trim().is_empty() {
        partes.push(serde_json::json!({ "type": "text", "text": texto }));
    }
    Value::Array(partes)
}
