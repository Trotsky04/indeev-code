//! Detección de cuota a partir de los mensajes tipados de cada proveedor.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use super::sistema;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ClasificacionCuota {
    pub proveedor: String,
    pub es_cuota: bool,

    pub fuente: String,
    pub motivo_codigo: Option<String>,
    pub motivo_humano: Option<String>,
    pub pct_usado: Option<f64>,
    pub pct_restante: Option<f64>,
    pub reset_unix: Option<i64>,
    pub reset_iso: Option<String>,
    pub espera_segs: Option<u64>,
    pub ventanas: Vec<Value>,
}

const MAX_UNIX: i64 = 253_402_300_799;
const MAX_PROFUNDIDAD: usize = 8;
const MAX_VENTANAS: usize = 16;

fn ahora_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn ahora_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub const HORIZONTE_RESET_SEGS: i64 = 30 * 86_400;

fn reset_dentro_de_horizonte(t: i64, ahora: i64) -> Option<i64> {
    (t > 0 && t <= ahora.saturating_add(HORIZONTE_RESET_SEGS)).then_some(t)
}

pub fn truncar_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut fin = max_bytes;
    while fin > 0 && !s.is_char_boundary(fin) {
        fin -= 1;
    }
    &s[..fin]
}

fn buscar_ascii_ci(pajar: &str, aguja: &str) -> Option<usize> {
    let (h, n) = (pajar.as_bytes(), aguja.as_bytes());
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn dias_desde_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_desde_dias(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn unix_a_iso(t: i64) -> String {
    formato_iso(t.clamp(0, MAX_UNIX), None)
}

pub(super) fn unix_ms_a_iso(ms: i64) -> String {
    formato_iso(ms.div_euclid(1000), Some(ms.rem_euclid(1000)))
}

fn formato_iso(t: i64, milisegundos: Option<i64>) -> String {
    let (dias, seg) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let (y, m, d) = civil_desde_dias(dias);
    let anio = if (0..=9999).contains(&y) { format!("{y:04}") } else { format!("{y:+07}") };
    let fraccion = milisegundos.map_or_else(String::new, |ms| format!(".{ms:03}"));
    format!("{anio}-{m:02}-{d:02}T{:02}:{:02}:{:02}{fraccion}Z", seg / 3600, (seg % 3600) / 60, seg % 60)
}

pub fn iso_a_unix(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 16 || !s.is_ascii() {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse::<i64>().ok() };
    if b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b't' || b[10] == b' ') || b[13] != b':' {
        return None;
    }
    let (y, mo, d, h, mi) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?);
    let mut i = 16;
    let mut seg = 0;
    if b.get(i) == Some(&b':') {
        seg = n(17..19)?;
        i = 19;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    let offset = match b.get(i) {
        None | Some(b'Z') | Some(b'z') => 0,
        Some(c @ (b'+' | b'-')) => {
            let oh = n(i + 1..i + 3)?;
            let om = if b.get(i + 3) == Some(&b':') { n(i + 4..i + 6)? } else { n(i + 3..i + 5).unwrap_or(0) };
            let o = oh * 3600 + om * 60;
            if *c == b'+' { o } else { -o }
        }
        _ => return None,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || seg > 60 {
        return None;
    }
    let t = dias_desde_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + seg - offset;
    (0..=MAX_UNIX).contains(&t).then_some(t)
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches('%').parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

fn tiempo_a_unix(v: &Value) -> Option<i64> {
    tiempo_a_unix_sin_tope(v).and_then(|t| reset_dentro_de_horizonte(t, ahora_unix()))
}

fn tiempo_a_unix_sin_tope(v: &Value) -> Option<i64> {
    let desde_num = |x: f64| -> Option<i64> {
        let s = if x > 1e11 { x / 1000.0 } else { x };
        (s >= 0.0 && s <= MAX_UNIX as f64).then_some(s as i64)
    };
    match v {
        Value::Number(_) => num(v).and_then(desde_num),
        Value::String(s) => match s.trim().parse::<f64>() {
            Ok(x) if x.is_finite() => desde_num(x),
            _ => iso_a_unix(s),
        },
        _ => None,
    }
}

fn primero<'a>(v: &'a Value, claves: &[&str]) -> Option<&'a Value> {
    claves.iter().filter_map(|k| v.get(*k)).find(|x| !x.is_null())
}

fn buscar<'a>(v: &'a Value, claves: &[&str]) -> Option<&'a Value> {
    fn rec<'a>(v: &'a Value, claves: &[&str], prof: usize, visitados: &mut usize) -> Option<&'a Value> {
        *visitados += 1;
        if prof > MAX_PROFUNDIDAD || *visitados > 4096 {
            return None;
        }
        match v {
            Value::Object(m) => {
                if let Some(x) = claves.iter().filter_map(|k| m.get(*k)).find(|x| !x.is_null()) {
                    return Some(x);
                }
                m.values().find_map(|h| rec(h, claves, prof + 1, visitados))
            }
            Value::Array(a) => a.iter().take(64).find_map(|h| rec(h, claves, prof + 1, visitados)),
            _ => None,
        }
    }
    let mut visitados = 0;
    rec(v, claves, 0, &mut visitados)
}

fn texto(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(|s| truncar_utf8(s, 800).chars().take(200).collect())
}

fn pct_clamp(x: f64) -> f64 {
    x.clamp(0.0, 100.0)
}

fn ventana(nombre: &str, pct_usado: Option<f64>, reset: Option<i64>, ventana_min: Option<f64>) -> Value {
    let mut m = Map::new();
    m.insert("nombre".into(), json!(nombre.chars().take(64).collect::<String>()));
    m.insert("pctUsado".into(), json!(pct_usado.map(pct_clamp)));
    m.insert("pctRestante".into(), json!(pct_usado.map(|p| 100.0 - pct_clamp(p))));
    m.insert("resetUnix".into(), json!(reset));
    m.insert("resetIso".into(), json!(reset.map(unix_a_iso)));
    if let Some(w) = ventana_min {
        m.insert("ventanaMin".into(), json!(w));
    }
    Value::Object(m)
}

pub fn validar_proveedor(proveedor: &str) -> Result<String, String> {
    let t = proveedor.trim();
    let p = t.to_ascii_lowercase();
    if matches!(p.as_str(), "claude" | "codex" | "gemini" | "agy") {
        return Ok(p);
    }

    if p.starts_with("acp:") {
        let slug = t.get(4..).unwrap_or("");
        let ok = (2..=32).contains(&slug.len())
            && slug.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-');
        if ok {
            return Ok(format!("acp:{slug}"));
        }
    }
    Err(format!("Proveedor de cuota inválido «{}» (claude, codex, gemini, agy o acp:<slug>)", proveedor.chars().take(48).collect::<String>()))
}

pub fn ventanas_desde_uso_claude(v: &Value) -> Vec<Value> {
    match v {
        Value::Object(m) => {
            let mut out = Vec::new();
            for (k, w) in m.iter() {
                if out.len() >= MAX_VENTANAS {
                    break;
                }
                let Some(u) = w.get("utilization").and_then(num) else { continue };
                let reset = primero(w, &["resets_at", "resetsAt"]).and_then(tiempo_a_unix);
                out.push(ventana(k, Some(u), reset, None));
            }
            out
        }
        Value::String(s) => {
            if let Ok(j @ Value::Object(_)) = serde_json::from_str::<Value>(s) {
                return ventanas_desde_uso_claude(&j);
            }
            let mut out: Vec<Value> = Vec::new();
            let mut titulo = String::from("ventana");
            for linea in s.lines().take(400) {
                let l = linea.trim();
                if l.is_empty() {
                    continue;
                }
                let low = l.to_lowercase();
                if let Some(pct) = pct_en_texto(&low) {
                    if out.len() < MAX_VENTANAS {
                        let mut w = ventana(&titulo, Some(pct), None, None);

                        if let Some(r) = buscar_ascii_ci(l, "reset") {
                            w["resetTexto"] = json!(l.get(r..).unwrap_or("").chars().take(80).collect::<String>());
                        }
                        out.push(w);
                    }
                } else if low.starts_with("reset") {
                    if let Some(w) = out.last_mut() {
                        w["resetTexto"] = json!(l.chars().take(80).collect::<String>());
                    }
                } else if l.chars().any(char::is_alphabetic) && l.len() <= 80 {
                    titulo = l.trim_end_matches(':').to_owned();
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn pct_en_texto(low: &str) -> Option<f64> {
    let i = low.find('%')?;
    if !(low[i..].contains("used") || low[i..].contains("usad") || low[i..].contains("utiliz")) {
        return None;
    }
    let antes = low[..i].trim_end();

    let ini = antes
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.'))
        .map(|(p, c)| p + c.len_utf8())
        .unwrap_or(0);
    antes.get(ini..)?.parse::<f64>().ok().filter(|x| x.is_finite()).map(pct_clamp)
}

fn clasificar_claude(ev: &Value) -> Option<ClasificacionCuota> {
    let mut c = ClasificacionCuota::default();
    let mut detectado = false;
    if ev.get("type").and_then(Value::as_str) == Some("rate_limit_event") {
        detectado = true;
        let info = primero(ev, &["rate_limit_info", "rateLimitInfo"]).unwrap_or(ev);
        let estado = texto(info.get("status")).unwrap_or_default().to_ascii_lowercase();
        c.es_cuota = matches!(estado.as_str(), "rejected" | "blocked" | "exceeded");
        let tipo = texto(primero(info, &["rateLimitType", "rate_limit_type"])).unwrap_or_else(|| "rate_limit".into());
        c.motivo_codigo = Some(format!("claude_{tipo}"));
        c.motivo_humano = Some(format!("Claude · ventana {tipo} · estado {}", if estado.is_empty() { "desconocido" } else { &estado }));
        c.reset_unix = primero(info, &["resetsAt", "resets_at"]).and_then(tiempo_a_unix);
        c.pct_usado = info.get("utilization").and_then(num).map(|u| if u <= 1.0 { u * 100.0 } else { u }).map(pct_clamp);
        if c.es_cuota && c.pct_usado.is_none() {
            c.pct_usado = Some(100.0);
        }
        c.ventanas.push(ventana(&tipo, c.pct_usado, c.reset_unix, None));
    }
    let err = ev.get("error").filter(|e| e.is_object());
    let tipo_err = err
        .and_then(|e| e.get("type").and_then(Value::as_str).or_else(|| e.get("error").and_then(|x| x.get("type")).and_then(Value::as_str)))
        .or_else(|| (ev.get("type").and_then(Value::as_str) == Some("error")).then(|| ev.get("error").and_then(|x| x.get("type")).and_then(Value::as_str)).flatten());
    match tipo_err {
        Some("rate_limit_error") => {
            detectado = true;
            c.es_cuota = true;
            c.motivo_codigo = Some("claude_rate_limit_error".into());
            c.motivo_humano = Some("Claude rechazó la petición por límite de uso (rate_limit_error).".into());
        }
        Some("overloaded_error") => {
            detectado = true;
            c.es_cuota = true;
            c.motivo_codigo = Some("claude_sobrecarga".into());
            c.motivo_humano = Some("Claude está sobrecargado (overloaded_error); reintento temporal recomendado.".into());
        }
        _ => {}
    }
    let estado_http = primero(ev, &["status", "status_code", "statusCode"])
        .or_else(|| err.and_then(|e| primero(e, &["status", "status_code", "statusCode"])))
        .and_then(num)
        .map(|x| x as i64);
    if let Some(s @ (429 | 529)) = estado_http {
        detectado = true;
        c.es_cuota = true;
        if c.motivo_codigo.is_none() {
            c.motivo_codigo = Some(if s == 429 { "claude_http_429".into() } else { "claude_sobrecarga".into() });
            c.motivo_humano = Some(format!("Claude respondió HTTP {s}."));
        }
    }
    if c.reset_unix.is_none() {
        c.reset_unix = primero(ev, &["resets_at", "resetsAt"])
            .or_else(|| err.and_then(|e| primero(e, &["resets_at", "resetsAt"])))
            .and_then(tiempo_a_unix);
    }
    let retry_ms = primero(ev, &["retry_after_ms", "retryAfterMs"])
        .or_else(|| err.and_then(|e| primero(e, &["retry_after_ms", "retryAfterMs"])))
        .and_then(num)
        .map(|ms| (ms / 1000.0).ceil());
    let retry_s = primero(ev, &["retry-after", "retry_after", "retryAfter"])
        .or_else(|| ev.get("headers").and_then(|h| primero(h, &["retry-after", "Retry-After", "retry_after"])))
        .and_then(num);
    if let Some(s) = retry_ms.or(retry_s).filter(|s| *s >= 0.0 && *s < 31_536_000.0) {
        detectado = detectado || c.es_cuota;
        c.espera_segs = Some(s as u64);
    }
    detectado.then_some(c)
}

fn codigo_codex(info: &Value) -> Option<String> {
    match info {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => texto(primero(info, &["type", "kind", "code"])).or_else(|| m.keys().next().cloned()),
        _ => None,
    }
}

fn clasificar_codex(ev: &Value) -> Option<ClasificacionCuota> {
    let mut c = ClasificacionCuota::default();
    let mut detectado = false;
    if let Some(info) = buscar(ev, &["codexErrorInfo", "codex_error_info"]) {
        let cod = codigo_codex(info).unwrap_or_default();
        let norm: String = cod.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        let (codigo, humano) = match norm.as_str() {
            "usagelimitexceeded" => ("codex_limite_uso", "Codex alcanzó el límite de uso del plan."),
            "ratelimitexceeded" => ("codex_rate_limit", "Codex rechazó la petición por límite de tasa."),
            "insufficientcredits" => ("codex_sin_creditos", "Codex no tiene créditos suficientes."),
            _ => ("", ""),
        };
        if !codigo.is_empty() {
            detectado = true;
            c.es_cuota = true;
            c.motivo_codigo = Some(codigo.into());
            c.motivo_humano = Some(humano.into());
        }
    }
    if let Some(rl) = buscar(ev, &["rateLimits", "rate_limits"]).filter(|r| r.is_object()) {
        detectado = true;
        let mut peor: Option<(f64, Option<i64>)> = None;
        for nombre in ["primary", "secondary"] {
            let Some(w) = rl.get(nombre).filter(|w| w.is_object()) else { continue };
            let usado = primero(w, &["usedPercent", "used_percent"]).and_then(num).map(pct_clamp);
            let reset = primero(w, &["resetsAt", "resets_at", "resetAt"]).and_then(tiempo_a_unix).or_else(|| {
                primero(w, &["resetsInSeconds", "resets_in_seconds"])
                    .and_then(num)
                    .filter(|s| *s >= 0.0 && *s <= HORIZONTE_RESET_SEGS as f64)
                    .map(|s| ahora_unix() + s as i64)
            });
            let mins = primero(w, &["windowDurationMins", "window_minutes", "windowMinutes"]).and_then(num);
            c.ventanas.push(ventana(nombre, usado, reset, mins));
            if let Some(u) = usado {
                if peor.is_none_or(|(p, _)| u > p) {
                    peor = Some((u, reset));
                }
            }
        }
        if let Some((u, r)) = peor {
            c.pct_usado = Some(u);
            if c.reset_unix.is_none() {
                c.reset_unix = r;
            }
            if u >= 100.0 {
                c.es_cuota = true;
                c.motivo_codigo.get_or_insert_with(|| "codex_ventana_agotada".into());
                c.motivo_humano.get_or_insert_with(|| "Codex agotó una ventana de uso (100 %).".into());
            }
        }
        if let Some(cr) = rl.get("credits").filter(|x| x.is_object()) {
            let sin = cr.get("hasCredits").or_else(|| cr.get("has_credits")).and_then(Value::as_bool) == Some(false)
                && cr.get("unlimited").and_then(Value::as_bool) != Some(true);
            c.ventanas.push(json!({ "nombre": "credits", "hasCredits": !sin, "balance": cr.get("balance").cloned().unwrap_or(Value::Null) }));

        }
    }
    detectado.then_some(c)
}

fn clasificar_acp(ev: &Value) -> Option<ClasificacionCuota> {
    let mut c = ClasificacionCuota::default();
    let mut detectado = false;
    let err = ev.get("error").filter(|e| e.is_object());
    let codigo = err.and_then(|e| e.get("code")).and_then(num).map(|x| x as i64);
    if let Some(cd @ (429 | -32029)) = codigo {
        detectado = true;
        c.es_cuota = true;
        c.motivo_codigo = Some(format!("acp_{}", if cd == 429 { "429".to_string() } else { "32029".to_string() }));
        c.motivo_humano = Some(
            texto(err.and_then(|e| e.get("message")))
                .map(|m| format!("Agente ACP sin cuota ({cd}): {m}"))
                .unwrap_or_else(|| format!("Agente ACP sin cuota ({cd}).")),
        );
    }
    let quota = buscar(ev, &["quotaInfo", "quota_info"]);
    let buckets = quota
        .and_then(|q| q.get("buckets"))
        .or_else(|| buscar(ev, &["buckets"]))
        .and_then(Value::as_array);
    if let Some(bs) = buckets {
        detectado = true;
        let mut min_rest: Option<(f64, Option<i64>)> = None;
        for (i, b) in bs.iter().take(MAX_VENTANAS).enumerate() {
            if !b.is_object() {
                continue;
            }
            let frac = primero(b, &["remainingFraction", "remaining_fraction"]).and_then(num);
            let rest = frac.map(|f| pct_clamp(if f <= 1.0 { f * 100.0 } else { f }));
            let reset = primero(b, &["resetTime", "reset_time", "resetsAt"]).and_then(tiempo_a_unix);
            let nombre = texto(primero(b, &["window", "name", "nombre", "modelId"])).unwrap_or_else(|| format!("bucket{i}"));
            c.ventanas.push(ventana(&nombre, rest.map(|r| 100.0 - r), reset, None));
            if let Some(r) = rest {
                if min_rest.is_none_or(|(m, _)| r < m) {
                    min_rest = Some((r, reset));
                }
            }
        }
        if let Some((r, reset)) = min_rest {
            c.pct_usado = Some(100.0 - r);
            if c.reset_unix.is_none() {
                c.reset_unix = reset;
            }
            if r <= 0.0 {
                c.es_cuota = true;
                c.motivo_codigo.get_or_insert_with(|| "acp_bucket_agotado".into());
                c.motivo_humano.get_or_insert_with(|| "Agente ACP: un bucket de cuota se agotó.".into());
            }
        }
    }
    if c.reset_unix.is_none() {
        c.reset_unix = quota.and_then(|q| primero(q, &["resetTime", "reset_time"])).and_then(tiempo_a_unix);
    }
    detectado.then_some(c)
}

const FRASES_CUOTA: &[(&str, &str)] = &[
    ("usage limit", "limite_uso"),
    ("rate limit", "rate_limit"),
    ("rate_limit", "rate_limit"),
    ("ratelimit", "rate_limit"),
    ("quota exceeded", "cuota_excedida"),
    ("exceeded your current quota", "cuota_excedida"),
    ("resource_exhausted", "cuota_excedida"),
    ("resource exhausted", "cuota_excedida"),
    ("too many requests", "rate_limit"),
    ("insufficient credits", "sin_creditos"),
    ("out of credits", "sin_creditos"),
    ("hit your limit", "limite_uso"),
    ("limit reached", "limite_uso"),
    ("límite de uso", "limite_uso"),
    ("limite de uso", "limite_uso"),
    ("límite de tasa", "rate_limit"),
    ("overloaded_error", "sobrecarga"),
    ("cuota agotada", "cuota_excedida"),
    ("cuota excedida", "cuota_excedida"),
];

fn codigo_http_cuota(low: &str) -> Option<&'static str> {
    const PREFIJOS: &[&str] = &["status code", "status_code", "statuscode", "status", "error code", "error", "http/1.1", "http/1.0", "http/2", "http/3"];
    let b = low.as_bytes();
    for (cod, etiqueta, sufijo) in [("429", "http_429", "too many requests"), ("529", "http_529", "overloaded")] {
        for (i, _) in low.match_indices(cod) {
            let aislado = (i == 0 || !b[i - 1].is_ascii_digit()) && b.get(i + 3).is_none_or(|c| !c.is_ascii_digit());
            if !aislado {
                continue;
            }
            let antes = low[..i].trim_end_matches(|c: char| c.is_ascii_whitespace() || matches!(c, ':' | '=' | '"' | '\'' | '(' | '['));

            let con_prefijo = PREFIJOS
                .iter()
                .any(|p| antes.strip_suffix(p).is_some_and(|resto| resto.chars().last().is_none_or(|c| !c.is_alphanumeric())));
            let despues = low[i + 3..].trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, ':' | '-' | '(' | '"' | '\''));
            if con_prefijo || despues.starts_with(sufijo) {
                return Some(etiqueta);
            }
        }
    }
    None
}

fn espera_en_texto(low: &str) -> Option<u64> {
    for marca in ["try again in ", "retry in ", "retry after ", "again in ", "inténtalo de nuevo en ", "intenta de nuevo en ", "reintenta en ", "en "] {
        let mut desde = 0;
        while let Some(rel) = low[desde..].find(marca) {
            let ini = desde + rel + marca.len();
            desde = ini;
            let resto = &low[ini..];
            let fin_num = resto.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(resto.len());
            let Ok(n) = resto[..fin_num].parse::<f64>() else { continue };
            if !n.is_finite() || n < 0.0 {
                continue;
            }
            let unidad = resto[fin_num..].trim_start();
            let mult = if unidad.starts_with("s") {
                1.0
            } else if unidad.starts_with("m") {
                60.0
            } else if unidad.starts_with("h") {
                3600.0
            } else if unidad.starts_with("d") {
                86_400.0
            } else {
                continue;
            };
            let s = n * mult;
            if s < 31_536_000.0 {
                return Some(s as u64);
            }
        }
    }
    None
}

fn clasificar_texto(t: &str) -> Option<ClasificacionCuota> {
    let t: String = t.chars().take(16_384).collect();
    let low = t.to_lowercase();
    let codigo = FRASES_CUOTA
        .iter()
        .find(|(f, _)| low.contains(f))
        .map(|(_, c)| *c)
        .or_else(|| codigo_http_cuota(&low))?;
    let mut c = ClasificacionCuota { es_cuota: true, motivo_codigo: Some(format!("texto_{codigo}")), ..Default::default() };
    let frase = t.lines().find(|l| {
        let l = l.to_lowercase();
        FRASES_CUOTA.iter().any(|(f, _)| l.contains(f)) || codigo_http_cuota(&l).is_some()
    });
    c.motivo_humano = frase.map(|f| f.trim().chars().take(200).collect());
    c.espera_segs = espera_en_texto(&low);
    c.pct_usado = pct_en_texto(&low);
    if let Some(r) = buscar_ascii_ci(&t, "resets").or_else(|| buscar_ascii_ci(&t, "reset at")).or_else(|| buscar_ascii_ci(&t, "se restablece")) {
        let fr: String = t.get(r..).unwrap_or("").chars().take(60).collect();
        c.ventanas.push(json!({ "nombre": "texto", "resetTexto": fr.lines().next().unwrap_or("").trim() }));
    }
    Some(c)
}

fn familia(proveedor: &str) -> u8 {
    match proveedor {
        "claude" => 0,
        "codex" => 1,
        _ => 2,
    }
}

fn completar(mut c: ClasificacionCuota) -> ClasificacionCuota {
    if c.pct_restante.is_none() {
        c.pct_restante = c.pct_usado.map(|u| 100.0 - pct_clamp(u));
    }
    c.reset_iso = c.reset_unix.map(unix_a_iso);
    let ahora = ahora_unix();
    if let Some(r) = c.reset_unix.filter(|r| *r > ahora) {
        c.espera_segs = Some(c.espera_segs.map_or((r - ahora) as u64, |e| e.max((r - ahora) as u64)));
    }
    c
}

pub fn clasificar_cuota_protocolo(proveedor: &str, evento_json: Option<&Value>, texto_fallback: Option<&str>) -> ClasificacionCuota {
    let prov = proveedor.trim().to_ascii_lowercase().chars().take(48).collect::<String>();
    let parsers: [fn(&Value) -> Option<ClasificacionCuota>; 3] = [clasificar_claude, clasificar_codex, clasificar_acp];
    let f = familia(&prov) as usize;
    let orden = [f, (f + 1) % 3, (f + 2) % 3];
    let tipado = evento_json.and_then(|ev| orden.iter().find_map(|i| parsers[*i](ev)));
    let mut c = match tipado {
        Some(mut c) => {
            c.fuente = "protocolo".into();
            c
        }
        None => {
            let txt = texto_fallback.map(str::to_owned).or_else(|| evento_json.and_then(Value::as_str).map(str::to_owned));
            match txt.as_deref().and_then(clasificar_texto) {
                Some(mut c) => {
                    c.fuente = "regex".into();
                    c
                }
                None => ClasificacionCuota { fuente: "ninguna".into(), ..Default::default() },
            }
        }
    };
    c.proveedor = prov;
    completar(c)
}

type MapaCuotas = BTreeMap<String, Value>;

fn cache() -> &'static Mutex<Option<(PathBuf, MapaCuotas)>> {
    static C: Mutex<Option<(PathBuf, MapaCuotas)>> = Mutex::new(None);
    &C
}

pub fn ruta_cuotas() -> PathBuf {
    sistema::soporte().join("cuotas_proto.json")
}

pub(crate) fn leer_mapa(ruta: &Path) -> MapaCuotas {
    std::fs::read(ruta)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("proveedores").and_then(Value::as_object).cloned())
        .map(|o| o.into_iter().filter(|(k, v)| validar_proveedor(k).is_ok() && v.is_object()).collect())
        .unwrap_or_default()
}

pub(crate) fn restablecimientos_en(base: &Path, ahora: u64) -> BTreeMap<String, u64> {
    leer_mapa(&base.join("cuotas_proto.json"))
        .into_iter()
        .filter_map(|(prov, e)| {
            if e["proveedor"].as_str()? != prov {
                return None;
            }
            Some((prov, restablecimiento(&e, ahora)?))
        })
        .collect()
}

pub(crate) fn uso_modelo_en(e: &Value, prov: &str, modelo: &str, ahora: u64) -> Option<f64> {
    if e["proveedor"]!=prov || e["disponible"]==false || e["ordinario"]==false
        || ahora.checked_sub(e["actualizadoMs"].as_u64()?)? >= 300_000
        || e["plan"].as_str().is_some_and(|s|s.eq_ignore_ascii_case("api")) {return None;}
    let mut peor = None::<f64>;
    let mut compartida=false;
    for w in e["ventanas"].as_array()? {
        let n=w["nombre"].as_str()?.to_lowercase();
        if w["hasCredits"].is_boolean(){continue;}
        if prov=="claude" {
            if let Some(f)=["fable","opus","sonnet","haiku"].into_iter().find(|f|n.contains(f)) {
                if !modelo.contains(f){continue;}
            } else if n.contains("extra") || n.contains("overage"){continue;}
            else { compartida=true; }
        } else if prov=="gemini" {
            if !n.contains("gemini"){continue;}
            compartida=true;
        } else {
            if let Some(l)=w["limite"].as_str().filter(|s|!s.is_empty() && *s!="codex") {
                if l!=modelo && w["modelo"]!=modelo {continue;}
            }else{ compartida=true; }
        }
        if w["resetUnix"].as_u64().is_some_and(|r|r<=ahora/1000){return None;}
        let uso=w["pctUsado"].as_f64()?;
        if !(0.0..=100.0).contains(&uso){return None;}
        peor=Some(peor.unwrap_or(0.0).max(uso));
    }
    if compartida {peor} else {None}
}

fn restablecimiento(e: &Value, ahora: u64) -> Option<u64> {
    if ahora.checked_sub(e["actualizadoMs"].as_u64()?)? >= 300_000 || e["esCuota"] != true {
        return None;
    }
    let fecha = |v: &Value| {
        let t = reset_dentro_de_horizonte(v.as_i64()?, (ahora / 1000) as i64)?;
        (t as u64).checked_mul(1000)
    };

    let mut hasta = None;
    for v in e["ventanas"].as_array()? {
        if v["hasCredits"] == false {
            return None;
        }
        if v["pctUsado"].as_f64().is_some_and(|p| p >= 100.0) {
            hasta = Some(fecha(&v["resetUnix"])?.max(hasta.unwrap_or(0)));
        }
    }
    if !e["resetUnix"].is_null() {
        hasta = Some(fecha(&e["resetUnix"])?.max(hasta.unwrap_or(0)));
    }
    hasta.filter(|t| *t > ahora)
}

#[cfg(test)]
#[test]
fn cuota_descarta_fotos_ambiguas_o_caducas() {
    let mut e = json!({"actualizadoMs":1000,"esCuota":true,"ventanas":[],"resetUnix":600});
    assert_eq!(restablecimiento(&e, 1100), Some(600_000));
    for ms in [999,301_000,600_000] {
        assert_eq!(restablecimiento(&e, ms), None);
    }
    for ventana in [json!({"pctUsado":100}), json!({"hasCredits":false}),
        json!({"pctUsado":100,"resetUnix":9999999999_u64})] {
        e["ventanas"] = json!([ventana]);
        assert_eq!(restablecimiento(&e, 1100), None);
    }
    e["ventanas"] = json!([{"pctUsado":100,"resetUnix":1}]);
    e["resetUnix"] = Value::Null;
    assert_eq!(restablecimiento(&e, 1100), None);
}

fn cargar_en(ruta: &Path) -> MapaCuotas {
    let g = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, m)) = g.as_ref() {
        if p == ruta {
            return m.clone();
        }
    }
    drop(g);
    let m = leer_mapa(ruta);
    *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((ruta.to_path_buf(), m.clone()));
    m
}

fn guardar_en(ruta: &Path, m: &MapaCuotas) -> Result<(), String> {
    let cuerpo = json!({ "version": 1, "proveedores": m });
    let bytes = serde_json::to_vec_pretty(&cuerpo).map_err(|e| e.to_string())?;
    sistema::escribir_privado_0600(ruta, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(ruta, std::fs::Permissions::from_mode(0o600));
    }
    *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((ruta.to_path_buf(), m.clone()));
    Ok(())
}

fn normalizar_ventanas(v: Option<&Value>) -> Vec<Value> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|w| w.is_object())
                .take(MAX_VENTANAS)
                .map(|w| {
                    let nombre = texto(primero(w, &["nombre", "name", "window"])).unwrap_or_else(|| "ventana".into());
                    let usado = primero(w, &["pctUsado", "pct_usado", "usedPercent", "utilization"]).and_then(num);
                    let reset = primero(w, &["resetUnix", "reset_unix", "resetsAt", "resets_at", "resetIso"]).and_then(tiempo_a_unix);
                    let mins = primero(w, &["ventanaMin", "windowDurationMins"]).and_then(num);
                    let mut out = ventana(&nombre, usado, reset, mins);
                    for k in ["limite","modelo"] {
                        if let Some(id)=texto(w.get(k)){out[k]=json!(id);}
                    }
                    if let Some(t) = texto(w.get("resetTexto")) {
                        out["resetTexto"] = json!(t);
                    }
                    out
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn actualizar_snapshot_cuota_en(ruta: &Path, proveedor: &str, snapshot: &Value) -> Result<Value, String> {
    let prov = validar_proveedor(proveedor)?;
    if !snapshot.is_object() {
        return Err("El snapshot de cuota debe ser un objeto JSON".into());
    }
    let es_directo = snapshot.get("ventanas").is_some_and(Value::is_array)
        || ((snapshot.get("plan").is_some() || snapshot.get("disponible").is_some())
            && snapshot.get("type").is_none()
            && snapshot.get("error").is_none());
    let entrada = if es_directo {
        let ventanas = normalizar_ventanas(snapshot.get("ventanas"));
        let agotada = ventanas.iter().any(|w| w["pctUsado"].as_f64().is_some_and(|u| u >= 100.0));
        let es_cuota = primero(snapshot, &["bloqueadoPorCuota", "esCuota"]).and_then(Value::as_bool).unwrap_or(agotada);
        let reset = primero(snapshot, &["resetUnix", "reset_unix"]).and_then(tiempo_a_unix);
        json!({
            "proveedor": prov,
            "disponible": snapshot.get("disponible").and_then(Value::as_bool),
            "plan": texto(snapshot.get("plan")),
            "ordinario":snapshot["ordinario"].as_bool(),
            "ventanas": ventanas,
            "esCuota": es_cuota,
            "resetUnix": reset,
            "fuente": texto(snapshot.get("fuente")).unwrap_or_else(|| "snapshot".into()),
            "motivoCodigo": texto(snapshot.get("motivoCodigo")),
            "actualizadoMs": ahora_ms(),
        })
    } else {
        let c = clasificar_cuota_protocolo(&prov, Some(snapshot), None);
        if c.fuente == "ninguna" {
            return Err("El evento no contiene información de cuota reconocible".into());
        }
        json!({
            "proveedor": prov,
            "disponible": Value::Null,
            "plan": Value::Null,
            "ventanas": c.ventanas,
            "esCuota": c.es_cuota,
            "resetUnix": c.reset_unix,
            "pctUsado": c.pct_usado,
            "fuente": c.fuente,
            "motivoCodigo": c.motivo_codigo,
            "actualizadoMs": ahora_ms(),
        })
    };
    let mut m = cargar_en(ruta);
    m.insert(prov.clone(), entrada);
    if m.len() > 64 {
        let mut v: Vec<(String, u64)> = m.iter().map(|(k, x)| (k.clone(), x["actualizadoMs"].as_u64().unwrap_or(0))).collect();
        v.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
        let quedan: std::collections::HashSet<String> = v.into_iter().take(64).map(|(k, _)| k).collect();
        m.retain(|k, _| quedan.contains(k) || matches!(k.as_str(), "claude" | "codex" | "gemini"));
    }
    guardar_en(ruta, &m)?;
    Ok(consolidar_uno(&prov, m.get(&prov), true, ahora_unix()))
}

pub fn actualizar_snapshot_cuota(proveedor: &str, snapshot: &Value) -> Result<Value, String> {
    actualizar_snapshot_cuota_en(&ruta_cuotas(), proveedor, snapshot)
}

fn consolidar_uno(prov: &str, entrada: Option<&Value>, instalado: bool, ahora: i64) -> Value {
    let vacia = json!({});
    let e = entrada.unwrap_or(&vacia);
    let ventanas: Vec<Value> = e["ventanas"].as_array().cloned().unwrap_or_default();
    let mut rest: Vec<f64> = ventanas.iter().filter_map(|w| w["pctRestante"].as_f64()).collect();
    if let Some(u) = e["pctUsado"].as_f64() {
        rest.push(100.0 - pct_clamp(u));
    }
    let pct_min = rest.into_iter().fold(None::<f64>, |a, x| Some(a.map_or(x, |m| m.min(x))));

    let en_horizonte = |r: Option<i64>| r.and_then(|r| reset_dentro_de_horizonte(r, ahora));
    let mut resets: Vec<i64> = ventanas.iter().filter_map(|w| en_horizonte(w["resetUnix"].as_i64())).collect();
    if let Some(r) = en_horizonte(e["resetUnix"].as_i64()) {
        resets.push(r);
    }
    let reset_prox = resets.iter().copied().filter(|r| *r > ahora).min();
    let es_cuota = e["esCuota"].as_bool().unwrap_or(false);
    let reset_global = en_horizonte(e["resetUnix"].as_i64());
    let agotada_vigente = ventanas
        .iter()
        .any(|w| w["pctUsado"].as_f64().is_some_and(|u| u >= 100.0) && en_horizonte(w["resetUnix"].as_i64()).is_none_or(|r| r > ahora));

    let reciente = e["actualizadoMs"].as_u64().is_some_and(|t| (ahora_ms().saturating_sub(t)) < 300_000);

    let parcial = match prov {
        "claude" => ventanas.iter().any(|w|w["pctUsado"].as_f64().is_some_and(|u|u>=100.0))
            && ventanas.iter().all(|w| w["pctUsado"].as_f64().is_none_or(|u|u<100.0)
                || ["opus","sonnet","fable","haiku"].iter().any(|m|w["nombre"].as_str().unwrap_or("").to_lowercase().contains(m))),
        "codex" => ventanas.iter().any(|w|w["limite"].as_str().is_some_and(|l|l!="codex"))
            && ventanas.iter().all(|w| w["pctUsado"].as_f64().is_none_or(|u|u<100.0)
                || w["limite"].as_str().is_some_and(|l|l!="codex")),
        "gemini" => ["Gemini","Claude/GPT"].iter().any(|g| {
            let mut v=ventanas.iter().filter(|w|w["nombre"].as_str().is_some_and(|n|n.starts_with(g))).peekable();
            v.peek().is_some() && v.all(|w|w["pctUsado"].as_f64().is_some_and(|p|p<100.0))
        }),
        _=>false,
    };
    let bloqueado = e["ordinario"]==false || (!parcial && (agotada_vigente
        || (es_cuota
            && match reset_global.or(reset_prox) {
                Some(r) => r > ahora,
                None => reciente,
            })));
    let disponible = e["disponible"].as_bool().unwrap_or(instalado);
    json!({
        "proveedor": prov,
        "disponible": disponible,
        "plan": e.get("plan").cloned().unwrap_or(Value::Null),
        "ventanas": ventanas,
        "pctRestanteMin": pct_min,
        "resetUnixProximo": reset_prox,
        "resetIsoProximo": reset_prox.map(unix_a_iso),
        "bloqueadoPorCuota": bloqueado,
        "fuente": e["fuente"].as_str().unwrap_or("ninguna"),
        "actualizadoMs": e.get("actualizadoMs").cloned().unwrap_or(Value::Null),
    })
}

pub fn estado_cuotas_consolidado_en(ruta: &Path, instalado: &dyn Fn(&str) -> bool) -> Value {
    let m = cargar_en(ruta);
    let ahora = ahora_unix();
    let mut provs: Vec<String> = vec!["claude".into(), "codex".into(), "gemini".into()];
    let extra: Vec<String> = m.keys().filter(|k| !provs.contains(k)).cloned().collect();
    provs.extend(extra);
    let filas: Vec<Value> = provs.iter().map(|p| consolidar_uno(p, m.get(p), instalado(p), ahora)).collect();

    let candidato = filas
        .iter()
        .filter(|f| f["disponible"] == json!(true) && f["bloqueadoPorCuota"] == json!(false))
        .max_by(|a, b| {
            let pa = a["pctRestanteMin"].as_f64().unwrap_or(50.0);
            let pb = b["pctRestanteMin"].as_f64().unwrap_or(50.0);
            pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
        });
    let recomendacion = match candidato {
        Some(f) => json!({
            "proveedorRecomendado": f["proveedor"],
            "motivo": match f["pctRestanteMin"].as_f64() {
                Some(p) => format!("Mayor cuota restante disponible ({p:.0} %) sin bloqueo vigente; se conserva el modelo y la gama elegidos."),
                None => "Disponible sin bloqueo de cuota conocido; se conserva el modelo y la gama elegidos.".into(),
            },
            "sinAutoDowngrade": true,
        }),
        None => {
            let prox = filas.iter().filter_map(|f| f["resetUnixProximo"].as_i64()).min();
            json!({
                "proveedorRecomendado": Value::Null,
                "motivo": match prox {
                    Some(r) => format!("Todos los proveedores disponibles están bloqueados por cuota; próximo reset {}.", unix_a_iso(r)),
                    None => "No hay proveedores disponibles sin bloqueo de cuota.".into(),
                },
                "sinAutoDowngrade": true,
            })
        }
    };
    json!({ "proveedores": filas, "recomendacionRuta": recomendacion, "actualizadoMs": ahora_ms() })
}

fn instalado_real(p: &str) -> bool {
    match p {
        "claude" => sistema::ruta_claude().is_some(),
        "codex" => sistema::ruta_bin("codex").is_some(),
        "gemini" | "agy" => sistema::ruta_bin("agy").is_some() || sistema::ruta_bin("gemini").is_some(),
        _ => true,
    }
}

pub fn estado_cuotas_consolidado(refrescar: bool) -> Value {
    if refrescar {
        if let Ok(t) = super::extras::uso_claude() {
            let ventanas = ventanas_desde_uso_claude(&Value::String(t));
            if !ventanas.is_empty() {
                let _ = actualizar_snapshot_cuota("claude", &json!({ "ventanas": ventanas, "fuente": "uso_claude" }));
            }
        }
    }
    estado_cuotas_consolidado_en(&ruta_cuotas(), &instalado_real)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gama {
    Alta,
    Media,
    Rapida,
}

fn contiene_token(m: &str, token: &str) -> bool {
    m.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == token)
}

pub fn gama_de_modelo(modelo: &str, _esfuerzo: Option<&str>) -> Gama {
    let m = modelo.trim().to_ascii_lowercase();

    if ["haiku", "flash", "spark"].iter().any(|t| m.contains(t)) || ["mini", "nano", "lite"].iter().any(|t| contiene_token(&m, t)) {
        return Gama::Rapida;
    }
    if ["opus", "fable", "ultra", "gemini-4-carbon"].iter().any(|t| m.contains(t))
        || ["pro", "max", "o3", "o1"].iter().any(|t| contiene_token(&m, t))
        || es_gpt_alta(&m)
    {
        return Gama::Alta;
    }
    Gama::Media
}

fn es_gpt_alta(m: &str) -> bool {
    m.strip_prefix("gpt-")
        .and_then(|r| r.chars().next())
        .and_then(|c| c.to_digit(10))
        .is_some_and(|d| d >= 5)
}

fn nivel_esfuerzo(e: Option<&str>) -> Option<u8> {
    match e.map(|x| x.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("auto") | Some("medium") => Some(2),
        Some("low") | Some("minimal") => Some(1),
        Some("high") => Some(3),
        Some("xhigh") => Some(4),
        Some("max") => Some(5),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CandidatoFailover {
    pub proveedor: String,
    pub modelos: Vec<String>,
    pub esfuerzos: Vec<String>,
    pub cuota_usada_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SolicitudFailoverCuota {
    pub proveedor_actual: String,
    pub modelo_actual: String,
    pub esfuerzo_actual: Option<String>,
    pub candidatos: Vec<CandidatoFailover>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DestinoFailoverCuota {
    pub proveedor: String,
    pub modelo: String,
    pub esfuerzo: String,
    pub gama: Gama,
}

pub const UMBRAL_CUOTA_AGOTADA_PCT: f64 = 98.0;

pub fn elegir_failover_sin_downgrade(s: &SolicitudFailoverCuota) -> Option<DestinoFailoverCuota> {
    let gama = gama_de_modelo(&s.modelo_actual, s.esfuerzo_actual.as_deref());
    let minimo = nivel_esfuerzo(s.esfuerzo_actual.as_deref())?;
    let actual = s.proveedor_actual.trim().to_ascii_lowercase();
    let mut mejor: Option<(f64, DestinoFailoverCuota)> = None;
    for c in &s.candidatos {
        let prov = c.proveedor.trim().to_ascii_lowercase();
        if prov.is_empty() || prov == actual || prov == "acp" || prov.starts_with("acp:") || prov.starts_with("acp-") {
            continue;
        }
        if !c.cuota_usada_pct.is_finite() || c.cuota_usada_pct >= UMBRAL_CUOTA_AGOTADA_PCT {
            continue;
        }
        let Some(modelo) = c.modelos.iter().find(|m| !m.trim().is_empty() && gama_de_modelo(m, None) == gama) else {
            continue;
        };
        let Some((_, esfuerzo)) = c
            .esfuerzos
            .iter()
            .filter_map(|e| nivel_esfuerzo(Some(e)).filter(|n| *n >= minimo && !e.trim().is_empty() && e.trim() != "auto").map(|n| (n, e)))
            .min_by_key(|(n, _)| *n)
        else {
            continue;
        };
        let destino = DestinoFailoverCuota { proveedor: c.proveedor.trim().to_owned(), modelo: modelo.trim().to_owned(), esfuerzo: esfuerzo.trim().to_ascii_lowercase(), gama };
        if mejor.as_ref().is_none_or(|(pct, _)| c.cuota_usada_pct < *pct) {
            mejor = Some((c.cuota_usada_pct, destino));
        }
    }
    mejor.map(|(_, d)| d)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn dir_tmp(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "indeev_cuota_{nombre}_{}_{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn conversion_iso_conocida() {
        assert_eq!(unix_a_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_a_iso(1_767_225_600), "2026-01-01T00:00:00Z");
        assert_eq!(unix_a_iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso_a_unix("2026-01-01T00:00:00Z"), Some(1_767_225_600));
        assert_eq!(iso_a_unix("2026-01-01T01:30:00+01:30"), Some(1_767_225_600));
        assert_eq!(iso_a_unix("2026-01-01T00:00:00.123Z"), Some(1_767_225_600));
        assert_eq!(iso_a_unix("no-es-fecha"), None);
        assert_eq!(iso_a_unix("2026-13-01T00:00:00Z"), None);
        assert_eq!(unix_a_iso(i64::MAX), "9999-12-31T23:59:59Z");
    }

    #[test]
    fn claude_rate_limit_event_y_errores() {
        let reset = ahora_unix() + 3600;
        let ev = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": reset, "rateLimitType": "five_hour", "utilization": 1.0 } });
        let c = clasificar_cuota_protocolo("claude", Some(&ev), None);
        assert!(c.es_cuota);
        assert_eq!(c.fuente, "protocolo");
        assert_eq!(c.motivo_codigo.as_deref(), Some("claude_five_hour"));
        assert_eq!(c.pct_usado, Some(100.0));
        assert_eq!(c.pct_restante, Some(0.0));
        assert_eq!(c.reset_unix, Some(reset));
        assert!(c.espera_segs.is_some_and(|s| (3590..=3600).contains(&s)));
        assert_eq!(c.reset_iso, Some(unix_a_iso(reset)));

        let permitido = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "allowed_warning", "utilization": 0.8 } });
        let c = clasificar_cuota_protocolo("claude", Some(&permitido), None);
        assert!(!c.es_cuota);
        assert_eq!(c.fuente, "protocolo");
        assert_eq!(c.pct_usado, Some(80.0));

        let err = json!({ "type": "error", "error": { "type": "rate_limit_error", "message": "x" }, "retry_after_ms": 12_500 });
        let c = clasificar_cuota_protocolo("claude", Some(&err), None);
        assert!(c.es_cuota);
        assert_eq!(c.motivo_codigo.as_deref(), Some("claude_rate_limit_error"));
        assert_eq!(c.espera_segs, Some(13));

        let anidado = json!({ "error": { "error": { "type": "overloaded_error" } }, "status": 529 });
        let c = clasificar_cuota_protocolo("claude", Some(&anidado), None);
        assert!(c.es_cuota);
        assert_eq!(c.motivo_codigo.as_deref(), Some("claude_sobrecarga"));

        let http = json!({ "status_code": 429, "headers": { "retry-after": "30" } });
        let c = clasificar_cuota_protocolo("claude", Some(&http), None);
        assert!(c.es_cuota && c.espera_segs == Some(30));
    }

    #[test]
    fn ventanas_de_uso_claude_objeto_y_texto() {
        let obj = json!({ "five_hour": { "utilization": 23.0, "resets_at": "2026-01-01T00:00:00Z" }, "seven_day": { "utilization": 45.5, "resets_at": null }, "extra": 3 });
        let v = ventanas_desde_uso_claude(&obj);
        assert_eq!(v.len(), 2);
        let five = v.iter().find(|w| w["nombre"] == "five_hour").unwrap();
        assert_eq!(five["pctUsado"], json!(23.0));
        assert_eq!(five["resetUnix"], json!(1_767_225_600));
        let texto = "Current session\n  ███▌ 23% used\n  Resets 3pm (America/Mexico_City)\n\nCurrent week (all models)\n  45% used\n  Resets Dec 12";
        let v = ventanas_desde_uso_claude(&Value::String(texto.into()));
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0]["nombre"], "Current session");
        assert_eq!(v[0]["pctUsado"], json!(23.0));
        assert!(v[0]["resetTexto"].as_str().unwrap().starts_with("Resets 3pm"));
        assert_eq!(v[1]["pctRestante"], json!(55.0));
        assert!(ventanas_desde_uso_claude(&json!([1, 2])).is_empty());
    }

    #[test]
    fn cuota_distingue_familia_grupo_y_ventana() {
        let ahora=ahora_ms();
        let c=json!({"proveedor":"claude","actualizadoMs":ahora,"esCuota":true,
            "ventanas":[{"nombre":"Semana","pctUsado":56},{"nombre":"Fable","pctUsado":100}]});
        assert_eq!(uso_modelo_en(&c,"claude","claude-opus-5-5",ahora),Some(56.0));
        assert_eq!(uso_modelo_en(&c,"claude","claude-fable-5-2",ahora),Some(100.0));
        assert_eq!(consolidar_uno("claude",Some(&c),true,ahora_unix())["bloqueadoPorCuota"],false);
        assert_eq!(uso_modelo_en(&c,"claude","claude-opus-5-5",ahora+300_000),None);
        let g=json!({"proveedor":"gemini","actualizadoMs":ahora,
            "ventanas":[{"nombre":"Gemini · semana","pctUsado":46},{"nombre":"Gemini · 5 h","pctUsado":12},
                        {"nombre":"Claude/GPT · 5 h","pctUsado":100}]});
        assert_eq!(uso_modelo_en(&g,"gemini","gemini-4-carbon",ahora),Some(46.0));
        assert_eq!(gama_de_modelo("gemini-4-carbon",None),Gama::Alta);
        let codex=json!({"proveedor":"codex","actualizadoMs":ahora,"ventanas":[
            {"nombre":"Semana","pctUsado":16,"limite":"codex"},{"nombre":"5 h","pctUsado":100,"limite":"otro"}]});
        assert_eq!(uso_modelo_en(&codex,"codex","gpt-6.3-astra",ahora),Some(16.0));
    }

    #[test]
    fn codex_error_info_y_rate_limits() {
        let ev = json!({ "method": "error", "params": { "error": { "message": "limit", "codexErrorInfo": "UsageLimitExceeded" } } });
        let c = clasificar_cuota_protocolo("codex", Some(&ev), None);
        assert!(c.es_cuota);
        assert_eq!(c.motivo_codigo.as_deref(), Some("codex_limite_uso"));
        let obj = json!({ "error": { "codexErrorInfo": { "insufficientCredits": {} } } });
        assert_eq!(clasificar_cuota_protocolo("codex", Some(&obj), None).motivo_codigo.as_deref(), Some("codex_sin_creditos"));
        let reset = ahora_unix() + 600;
        let rl = json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": {
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": reset },
            "secondary": { "usedPercent": 40.0, "windowDurationMins": 10080, "resetsAt": reset + 9999 },
            "credits": { "hasCredits": true, "unlimited": false }
        } } });
        let c = clasificar_cuota_protocolo("codex", Some(&rl), None);
        assert!(c.es_cuota);
        assert_eq!(c.motivo_codigo.as_deref(), Some("codex_ventana_agotada"));
        assert_eq!(c.pct_usado, Some(100.0));
        assert_eq!(c.reset_unix, Some(reset));
        assert_eq!(c.ventanas.len(), 3);
        let sano = json!({ "rateLimits": { "primary": { "usedPercent": 12.0, "windowDurationMins":10080 }, "credits":{"hasCredits":false,"unlimited":false} } });
        let c = clasificar_cuota_protocolo("codex", Some(&sano), None);
        assert!(!c.es_cuota && c.fuente == "protocolo" && c.pct_restante == Some(88.0));
        let otro = json!({ "codexErrorInfo": "ContextWindowExceeded" });
        assert_eq!(clasificar_cuota_protocolo("codex", Some(&otro), None).fuente, "ninguna");
    }

    #[test]
    fn acp_jsonrpc_429_y_buckets() {
        let ev = json!({ "jsonrpc": "2.0", "id": 4, "error": { "code": -32029, "message": "Quota exceeded", "data": { "quotaInfo": { "buckets": [
            { "window": "daily", "remainingFraction": 0.0, "resetTime": "2026-01-01T00:00:00Z" },
            { "window": "minute", "remaining_fraction": 0.5, "reset_time": 1_767_225_660 }
        ] } } } });
        let c = clasificar_cuota_protocolo("acp:opencode", Some(&ev), None);
        assert!(c.es_cuota);
        assert_eq!(c.fuente, "protocolo");
        assert_eq!(c.motivo_codigo.as_deref(), Some("acp_32029"));
        assert_eq!(c.pct_usado, Some(100.0));
        assert_eq!(c.reset_unix, Some(1_767_225_600));
        assert_eq!(c.ventanas.len(), 2);
        let http = json!({ "error": { "code": 429 } });
        assert!(clasificar_cuota_protocolo("gemini", Some(&http), None).es_cuota);
        let info = json!({ "method": "session/update", "params": { "quotaInfo": { "buckets": [{ "remainingFraction": 0.75 }] } } });
        let c = clasificar_cuota_protocolo("agy", Some(&info), None);
        assert!(!c.es_cuota && c.pct_restante == Some(75.0));
    }

    #[test]
    fn fallback_regex_solo_sin_estructura_y_ninguna() {
        let c = clasificar_cuota_protocolo("claude", None, Some("Claude AI usage limit reached. Try again in 5 minutes."));
        assert!(c.es_cuota);
        assert_eq!(c.fuente, "regex");
        assert_eq!(c.espera_segs, Some(300));
        let c = clasificar_cuota_protocolo("codex", Some(&json!({ "msg": "hola" })), Some("Error 429: Too Many Requests"));
        assert_eq!(c.fuente, "regex");
        assert!(c.es_cuota);
        let c = clasificar_cuota_protocolo("gemini", None, Some("Has alcanzado tu límite de uso, inténtalo de nuevo en 2 horas"));
        assert!(c.es_cuota && c.espera_segs == Some(7200));

        let ev = json!({ "rateLimits": { "primary": { "usedPercent": 10 } } });
        let c = clasificar_cuota_protocolo("codex", Some(&ev), Some("rate limit"));
        assert_eq!(c.fuente, "protocolo");
        assert!(!c.es_cuota);
        let c = clasificar_cuota_protocolo("claude", None, Some("El puerto 14290 respondió bien; todo ok."));
        assert_eq!(c.fuente, "ninguna");
        assert!(!c.es_cuota);
        let c = clasificar_cuota_protocolo("claude", None, None);
        assert_eq!(c.fuente, "ninguna");
        assert_eq!(c.proveedor, "claude");
    }

    #[test]
    fn json_hostil_nunca_entra_en_panico() {
        let mut profundo = json!({ "fin": 1 });
        for _ in 0..200 {
            profundo = json!({ "x": profundo, "arr": [profundo.clone()] });
            if profundo.to_string().len() > 200_000 {
                break;
            }
        }
        let hostiles = vec![
            json!(null),
            json!([1, "a", null, { "error": [] }]),
            json!({ "type": 5, "error": "texto", "status": "abc" }),
            json!({ "type": "rate_limit_event", "rate_limit_info": [] }),
            json!({ "type": "rate_limit_event", "rate_limit_info": { "resetsAt": 1e308, "utilization": "NaN" } }),
            json!({ "rateLimits": { "primary": { "usedPercent": 1e308, "resetsAt": -5 } } }),
            json!({ "error": { "code": 1e300, "data": { "quotaInfo": { "buckets": "no" } } } }),
            json!({ "codexErrorInfo": [1, 2, 3] }),
            json!({ "retry_after_ms": -1, "status": 429 }),
            json!({ "resets_at": "9999999999999999999999", "status": 429 }),
            profundo,
        ];
        for h in &hostiles {
            for p in ["claude", "codex", "gemini", "acp:x1", "desconocido"] {
                let c = clasificar_cuota_protocolo(p, Some(h), Some("\u{0}\u{ffff}%%% 9999999999999999999999 % used"));
                if let Some(r) = c.reset_unix {
                    assert!((0..=MAX_UNIX).contains(&r));
                }
                assert!(c.pct_usado.is_none_or(|p| (0.0..=100.0).contains(&p)));
            }
        }
    }

    #[test]
    fn texto_sin_contexto_de_error_no_es_cuota() {
        for inocente in [
            "En el RFC el código HTTP 429 significa Too Many...",
            "429 archivos procesados",
            "Procesé 529 filas sin errores.",
            "Se generaron 429 pruebas y 529 fixtures en total.",
            "El substatus 429 de la tabla es sólo un identificador.",
            "Ver la sección 4.29 y la línea 429 del log.",
        ] {
            let c = clasificar_cuota_protocolo("claude", None, Some(inocente));
            assert!(!c.es_cuota, "falso positivo de cuota: {inocente:?} → {:?}", c.motivo_codigo);
            assert_eq!(c.fuente, "ninguna", "{inocente:?}");
        }
        for (real, codigo) in [
            ("Error 429: Too Many Requests", "texto_rate_limit"),
            ("HTTP/1.1 429 Too Many Requests", "texto_rate_limit"),
            ("upstream respondió status: 429", "texto_http_429"),
            ("{\"status_code\": 429, \"detail\": \"slow down\"}", "texto_http_429"),
            ("429 Too Many Requests", "texto_rate_limit"),
            ("HTTP/1.1 429", "texto_http_429"),
            ("error code: 429", "texto_http_429"),
            ("status=529", "texto_http_529"),
            ("API Error: 529 overloaded", "texto_http_529"),
            ("{\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}", "texto_sobrecarga"),
            ("rate_limit_error: slow down", "texto_rate_limit"),
            ("You exceeded your current quota", "texto_cuota_excedida"),
        ] {
            let c = clasificar_cuota_protocolo("codex", None, Some(real));
            assert!(c.es_cuota, "debe clasificar: {real:?}");
            assert_eq!(c.motivo_codigo.as_deref(), Some(codigo), "{real:?}");
        }
    }

    #[test]
    fn texto_multibyte_en_todas_las_fronteras_no_entra_en_panico() {
        let v = ventanas_desde_uso_claude(&Value::String("😀23% used".into()));
        assert_eq!(v[0]["pctUsado"], json!(23.0));
        let v = ventanas_desde_uso_claude(&Value::String("İİİİ 40% used · Resets 3pm".into()));
        assert_eq!(v[0]["pctUsado"], json!(40.0));
        assert!(v[0]["resetTexto"].as_str().unwrap().starts_with("Resets 3pm"), "{v:?}");
        let c = clasificar_cuota_protocolo("claude", None, Some("😀50% used · rate limit · İİ resets at 5pm"));
        assert!(c.es_cuota && c.pct_usado == Some(50.0));
        assert!(c.ventanas[0]["resetTexto"].as_str().unwrap().starts_with("resets at 5pm"), "{:?}", c.ventanas);
        for relleno in 236..304 {
            for (pieza, sufijo) in [("😀", "23% used Resets 3pm"), ("İ", "% used reset"), ("🧪é", "99% usado rate limit resets"), ("中", " try again in 5 minutes 429 too many requests")] {
                let mut t = "x".repeat(relleno);
                t.push_str(pieza);
                t.push_str(sufijo);
                t.push_str(&pieza.repeat(3));
                let _ = ventanas_desde_uso_claude(&Value::String(t.clone()));
                let c = clasificar_cuota_protocolo("gemini", None, Some(&t));
                assert!(c.pct_usado.is_none_or(|p| (0.0..=100.0).contains(&p)));
                let _ = clasificar_cuota_protocolo("codex", Some(&json!({ "error": { "message": t } })), Some(&t));
            }
        }
    }

    #[test]
    fn truncar_utf8_corta_en_frontera_de_caracter() {
        let base: String = "a😀b🧪ñ中é".repeat(60);
        for max in 0..base.len() + 3 {
            let t = truncar_utf8(&base, max);
            assert!(t.len() <= max, "max {max}");
            assert!(base.starts_with(t));

            if t.len() < base.len() {
                let sig = base[t.len()..].chars().next().unwrap().len_utf8();
                assert!(t.len() + sig > max, "max {max}: cortó de más");
            }
        }
        for desfase in 250..290 {
            let s = format!("{}{}", "x".repeat(desfase), "😀".repeat(10));
            for max in [253, 254, 255, 256, 257, 258, 278, 279, 280, 281, 282, 283] {
                assert!(s.is_char_boundary(truncar_utf8(&s, max).len()));
            }
        }
        assert_eq!(truncar_utf8("hola", 10), "hola");
        assert_eq!(truncar_utf8("😀", 3), "");
    }

    #[test]
    fn reset_lejano_o_invalido_se_descarta() {
        let _aislado = super::super::sistema::SoporteAislado::nuevo("cuota_reset");
        let ahora = ahora_unix();
        let tope = ahora + HORIZONTE_RESET_SEGS;
        let lejano = "9999-12-31T23:59:59Z";
        let acp = json!({ "error": { "code": -32029, "data": { "quotaInfo": { "buckets": [{ "window": "daily", "remainingFraction": 0.0, "resetTime": lejano }] } } } });
        let c = clasificar_cuota_protocolo("acp:opencode", Some(&acp), None);
        assert!(c.es_cuota);
        assert!(c.reset_unix.is_none_or(|r| r <= tope), "reset {:?}", c.reset_unix);
        assert!(c.espera_segs.is_none_or(|s| s as i64 <= HORIZONTE_RESET_SEGS), "espera {:?}", c.espera_segs);
        assert!(c.ventanas[0]["resetUnix"].is_null());
        for malo in [json!(lejano), json!("9999-01-01T00:00:00+00:00"), json!(0), json!(-5), json!("0"), json!(ahora + HORIZONTE_RESET_SEGS + 60), json!((ahora + 400 * 86_400) * 1000)] {
            let ev = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": malo } });
            let c = clasificar_cuota_protocolo("claude", Some(&ev), None);
            assert_eq!(c.reset_unix, None, "{malo}");
        }

        let ev = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": MAX_UNIX } });
        assert!(clasificar_cuota_protocolo("claude", Some(&ev), None).reset_unix.is_none_or(|r| r <= tope));
        let cerca = ahora + 3600;
        let ev = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": cerca } });
        assert_eq!(clasificar_cuota_protocolo("claude", Some(&ev), None).reset_unix, Some(cerca), "un reset razonable se conserva");
        let rl = json!({ "rateLimits": { "primary": { "usedPercent": 100, "resetsInSeconds": 400 * 86_400 } } });
        assert_eq!(clasificar_cuota_protocolo("codex", Some(&rl), None).reset_unix, None);

        let d = dir_tmp("reset_lejano");
        let ruta = d.join("cuotas_proto.json");
        let r = actualizar_snapshot_cuota_en(
            &ruta,
            "codex",
            &json!({ "esCuota": true, "resetUnix": lejano, "ventanas": [{ "nombre": "w", "pctUsado": 100, "resetUnix": lejano }] }),
        )
        .unwrap();
        assert!(r["resetUnixProximo"].as_i64().is_none_or(|x| x <= tope), "{r}");
        let e = estado_cuotas_consolidado_en(&ruta, &|_| true);
        assert!(!e.to_string().contains("9999-12-31"), "ningún reset del año 9999 en el estado: {e}");

        let ruta2 = d.join("cuotas_antigua.json");
        std::fs::write(
            &ruta2,
            serde_json::to_vec(&json!({ "version": 1, "proveedores": { "gemini": { "esCuota": true, "resetUnix": MAX_UNIX, "actualizadoMs": 1,
                "ventanas": [{ "nombre": "daily", "pctUsado": 100.0, "pctRestante": 0.0, "resetUnix": MAX_UNIX }] } } }))
            .unwrap(),
        )
        .unwrap();
        let e = estado_cuotas_consolidado_en(&ruta2, &|_| true);
        let g = e["proveedores"].as_array().unwrap().iter().find(|f| f["proveedor"] == "gemini").unwrap().clone();
        assert!(g["resetUnixProximo"].is_null(), "{g}");
        assert!(!e.to_string().contains("9999-12-31"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn verificar_recomendacion_sin_downgrade(e: &Value) {
        let rec = &e["recomendacionRuta"];
        assert_eq!(rec["sinAutoDowngrade"], json!(true), "{rec}");
        let claves: Vec<&String> = rec.as_object().expect("recomendación objeto").keys().collect();
        for k in &claves {
            assert!(matches!(k.as_str(), "proveedorRecomendado" | "motivo" | "sinAutoDowngrade"), "clave inesperada en la recomendación: {k}");
        }
        let texto = e.to_string().to_lowercase();
        for prohibido in ["\"modelo", "\"model\"", "modelosugerido", "\"gama", "\"esfuerzo", "\"haiku\"", "\"mini\"", "\"baja\"", "\"low\""] {
            assert!(!texto.contains(prohibido), "la recomendación/estado no debe proponer cambios de modelo ({prohibido}): {e}");
        }
        let filas = e["proveedores"].as_array().unwrap();
        let candidatos: Vec<&Value> = filas.iter().filter(|f| f["disponible"] == json!(true) && f["bloqueadoPorCuota"] == json!(false)).collect();
        match rec["proveedorRecomendado"].as_str() {
            Some(p) => {
                let f = filas.iter().find(|f| f["proveedor"] == p).expect("recomendado existe");
                assert_eq!(f["disponible"], json!(true), "{p}");
                assert_eq!(f["bloqueadoPorCuota"], json!(false), "{p}");
                let pct = |f: &Value| f["pctRestanteMin"].as_f64().unwrap_or(50.0);
                assert!(candidatos.iter().all(|c| pct(c) <= pct(f)), "{p} no es el de mayor cuota restante: {e}");
            }
            None => assert!(candidatos.is_empty(), "había candidatos y no se recomendó ninguno: {e}"),
        }
    }

    #[test]
    fn recomendacion_multi_proveedor_nunca_rebaja_modelo() {
        let _aislado = super::super::sistema::SoporteAislado::nuevo("cuota_consolidada");
        let d = dir_tmp("m11");
        let reset = ahora_unix() + 1800;
        let mut casos = 0;
        for (i, usos) in [[10.0, 70.0, 40.0], [100.0, 100.0, 100.0], [0.0, 0.0, 0.0], [95.0, 20.0, 100.0], [100.0, 5.0, 60.0]].iter().enumerate() {
            for instalados in [["claude", "codex", "gemini"].as_slice(), ["claude"].as_slice(), ["codex", "gemini"].as_slice(), [].as_slice()] {
                let ruta = d.join(format!("c_{i}_{}.json", instalados.len()));
                for (p, u) in ["claude", "codex", "gemini"].iter().zip(usos) {
                    actualizar_snapshot_cuota_en(
                        &ruta,
                        p,
                        &json!({ "plan": "pro", "modelo": "haiku", "modeloSugerido": "mini", "gama": "baja", "esfuerzo": "low",
                            "ventanas": [{ "nombre": "w", "pctUsado": u, "resetUnix": reset }] }),
                    )
                    .unwrap();
                }
                let e = estado_cuotas_consolidado_en(&ruta, &|p: &str| instalados.contains(&p));
                verificar_recomendacion_sin_downgrade(&e);
                casos += 1;
            }
        }
        assert_eq!(casos, 20);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn validacion_de_proveedor() {
        for ok in ["claude", "CODEX", "gemini", "agy", "acp:opencode", "acp:qwen-code", "acp:a_1"] {
            assert!(validar_proveedor(ok).is_ok(), "{ok}");
        }
        for mal in ["", "openai", "acp:", "acp:x", "acp:../etc", "acp:Mayus", &format!("acp:{}", "a".repeat(33))] {
            assert!(validar_proveedor(mal).is_err(), "{mal}");
        }
    }

    #[test]
    fn cache_0600_consolidado_y_recomendacion_sin_downgrade() {
        use std::os::unix::fs::PermissionsExt;
        let _aislado = super::super::sistema::SoporteAislado::nuevo("cuota_proto");
        let d = dir_tmp("cache");
        let ruta = d.join("cuotas_proto.json");
        let todos = |_: &str| true;
        let reset = ahora_unix() + 1800;

        let ev_claude = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": reset, "rateLimitType": "five_hour" } });
        let r = actualizar_snapshot_cuota_en(&ruta, "claude", &ev_claude).unwrap();
        assert_eq!(r["bloqueadoPorCuota"], json!(true));
        actualizar_snapshot_cuota_en(&ruta, "codex", &json!({ "plan": "pro", "ventanas": [{ "nombre": "primary", "pctUsado": 70, "resetUnix": reset }] })).unwrap();
        actualizar_snapshot_cuota_en(&ruta, "gemini", &json!({ "ventanas": [{ "nombre": "daily", "pctUsado": 40 }] })).unwrap();
        actualizar_snapshot_cuota_en(&ruta, "acp:opencode", &json!({ "disponible": false, "ventanas": [] })).unwrap();
        assert_eq!(std::fs::metadata(&ruta).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(actualizar_snapshot_cuota_en(&ruta, "openai", &json!({})).is_err());
        assert!(actualizar_snapshot_cuota_en(&ruta, "claude", &json!([1])).is_err());
        assert!(actualizar_snapshot_cuota_en(&ruta, "claude", &json!({ "type": "nada" })).is_err());

        *cache().lock().unwrap() = None;
        let e = estado_cuotas_consolidado_en(&ruta, &todos);
        let filas = e["proveedores"].as_array().unwrap();
        assert_eq!(filas.len(), 4);
        let fila = |p: &str| filas.iter().find(|f| f["proveedor"] == p).unwrap().clone();
        assert_eq!(fila("claude")["bloqueadoPorCuota"], json!(true));
        assert_eq!(fila("claude")["resetUnixProximo"], json!(reset));
        assert_eq!(fila("codex")["pctRestanteMin"], json!(30.0));
        assert_eq!(fila("codex")["plan"], json!("pro"));
        assert_eq!(fila("gemini")["pctRestanteMin"], json!(60.0));
        assert_eq!(fila("acp:opencode")["disponible"], json!(false));
        assert_eq!(e["recomendacionRuta"]["proveedorRecomendado"], json!("gemini"));
        verificar_recomendacion_sin_downgrade(&e);
        assert!(e["recomendacionRuta"]["motivo"].as_str().unwrap().contains("modelo"));

        for p in ["codex", "gemini"] {
            actualizar_snapshot_cuota_en(&ruta, p, &json!({ "ventanas": [{ "nombre": "w", "pctUsado": 100, "resetUnix": reset }] })).unwrap();
        }
        let e = estado_cuotas_consolidado_en(&ruta, &todos);
        assert_eq!(e["recomendacionRuta"]["proveedorRecomendado"], Value::Null);
        assert!(e["recomendacionRuta"]["motivo"].as_str().unwrap().contains(&unix_a_iso(reset)));

        actualizar_snapshot_cuota_en(&ruta, "codex", &json!({ "esCuota": true, "resetUnix": 1_000, "ventanas": [] })).unwrap();
        let e = estado_cuotas_consolidado_en(&ruta, &todos);
        let codex = e["proveedores"].as_array().unwrap().iter().find(|f| f["proveedor"] == "codex").unwrap().clone();
        assert_eq!(codex["bloqueadoPorCuota"], json!(false));
        assert_eq!(e["recomendacionRuta"]["proveedorRecomendado"], json!("codex"));

        let e = estado_cuotas_consolidado_en(&ruta, &|p: &str| p != "codex");
        assert_ne!(e["recomendacionRuta"]["proveedorRecomendado"], json!("codex"));

        assert!(ruta_cuotas().starts_with(&_aislado.dir));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod pruebas_failover {
    use super::*;

    fn cand(p: &str, modelos: &[&str], esfuerzos: &[&str], pct: f64) -> CandidatoFailover {
        CandidatoFailover {
            proveedor: p.into(),
            modelos: modelos.iter().map(|s| s.to_string()).collect(),
            esfuerzos: esfuerzos.iter().map(|s| s.to_string()).collect(),
            cuota_usada_pct: pct,
        }
    }

    fn sol(p: &str, m: &str, e: Option<&str>, c: Vec<CandidatoFailover>) -> SolicitudFailoverCuota {
        SolicitudFailoverCuota { proveedor_actual: p.into(), modelo_actual: m.into(), esfuerzo_actual: e.map(Into::into), candidatos: c }
    }

    #[test]
    fn gama_se_define_por_el_nombre_del_modelo() {
        for alta in ["claude-opus-5-5", "opus-5", "claude-fable-5-2", "gpt-5.1-codex", "gpt-6-astra", "gemini-2.5-pro", "gemini-pro-orchestrator", "o3"] {
            assert_eq!(gama_de_modelo(alta, None), Gama::Alta, "{alta}");
        }
        for media in ["sonnet-5", "claude-sonnet-5-5", "gemini-4-neon", "gpt-4.1", "gemini-cli"] {
            assert_eq!(gama_de_modelo(media, None), Gama::Media, "{media}");
        }
        for rapida in ["haiku-5", "claude-haiku-4-5", "gpt-5.1-codex-mini", "gemini-2.5-flash", "gpt-5-nano", "gemini-flash-lite"] {
            assert_eq!(gama_de_modelo(rapida, None), Gama::Rapida, "{rapida}");
        }
        assert_eq!(gama_de_modelo("claude-opus-5-5", Some("low")), Gama::Alta, "el esfuerzo no cambia la gama");
    }

    #[test]
    fn failover_jamas_rebaja_gama_ni_esfuerzo_ni_elige_acp_ni_agotados() {
        let s = sol("claude", "claude-opus-5-5", Some("high"), vec![
            cand("acp:kimi", &["kimi-pro"], &["high", "max"], 1.0),
            cand("codex", &["gpt-5.1-codex-mini", "gpt-6-astra"], &["low", "medium", "high", "xhigh"], 60.0),
            cand("gemini", &["gemini-2.5-pro"], &["high"], 40.0),
            cand("claude", &["claude-opus-5-5"], &["high"], 0.0),
        ]);
        let d = elegir_failover_sin_downgrade(&s).expect("hay destino válido");
        assert_eq!(d, DestinoFailoverCuota { proveedor: "gemini".into(), modelo: "gemini-2.5-pro".into(), esfuerzo: "high".into(), gama: Gama::Alta });

        let mut s2 = s.clone();
        s2.candidatos[2].cuota_usada_pct = 98.0;
        let d2 = elegir_failover_sin_downgrade(&s2).unwrap();
        assert_eq!((d2.proveedor.as_str(), d2.modelo.as_str(), d2.esfuerzo.as_str()), ("codex", "gpt-6-astra", "high"));

        let s3 = sol("claude", "claude-opus-5-5", Some("xhigh"), s.candidatos.clone());
        let d3 = elegir_failover_sin_downgrade(&s3).unwrap();
        assert_eq!((d3.proveedor.as_str(), d3.esfuerzo.as_str()), ("codex", "xhigh"));

        assert_eq!(elegir_failover_sin_downgrade(&sol("claude", "claude-opus-5-5", Some("max"), s.candidatos.clone())), None);

        let s4 = sol("claude", "claude-opus-5-5", Some("medium"), vec![cand("codex", &["gpt-5.1-codex-mini"], &["medium", "high"], 5.0), cand("gemini", &["gemini-2.5-flash"], &["high"], 1.0)]);
        assert_eq!(elegir_failover_sin_downgrade(&s4), None);

        let s5 = sol("claude", "haiku-5", None, vec![cand("codex", &["gpt-6-astra", "gpt-5.1-codex-mini"], &["medium"], 10.0)]);
        let d5 = elegir_failover_sin_downgrade(&s5).unwrap();
        assert_eq!((d5.modelo.as_str(), d5.gama, d5.esfuerzo.as_str()), ("gpt-5.1-codex-mini", Gama::Rapida, "medium"));

        assert_eq!(elegir_failover_sin_downgrade(&sol("claude", "opus-5", Some("ultra"), s.candidatos.clone())), None);
        assert_eq!(elegir_failover_sin_downgrade(&sol("claude", "opus-5", Some("high"), vec![cand("gemini", &["gemini-2.5-pro"], &["high"], f64::NAN)])), None);

        assert_eq!(elegir_failover_sin_downgrade(&sol("claude", "opus-5", Some("high"), vec![])), None);
    }

    #[test]
    fn solicitud_failover_deserializa_camel_case() {
        let s: SolicitudFailoverCuota = serde_json::from_value(serde_json::json!({
            "proveedorActual": "codex", "modeloActual": "gpt-6-astra", "esfuerzoActual": "high",
            "candidatos": [{ "proveedor": "claude", "modelos": ["claude-opus-5-5"], "esfuerzos": ["high"], "cuotaUsadaPct": 12.5 }]
        })).unwrap();
        let d = elegir_failover_sin_downgrade(&s).unwrap();
        assert_eq!(serde_json::to_value(&d).unwrap(), serde_json::json!({ "proveedor": "claude", "modelo": "claude-opus-5-5", "esfuerzo": "high", "gama": "alta" }));
    }
}
