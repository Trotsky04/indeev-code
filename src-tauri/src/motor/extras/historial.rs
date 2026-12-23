//! Vista de sólo lectura del historial.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

pub(super) type Suplementos = BTreeMap<u64, Vec<Value>>;

fn ruta_unica(base: &Path, id: &str, codex: bool) -> Option<PathBuf> {
    if id.len() != 36
        || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || base.canonicalize().ok()? != base
    {
        return None;
    }
    let mut dirs = vec![base.to_owned()];
    for nivel in 0..if codex { 3 } else { 1 } {
        let mut sub = Vec::new();
        for dir in dirs {
            for entrada in fs::read_dir(dir).ok()? {
                let e = entrada.ok()?;
                if !e.file_type().ok()?.is_dir() {
                    continue;
                }
                let nombre = e.file_name();
                let s = nombre.to_str()?;
                if !codex
                    || (s.len() == if nivel == 0 { 4 } else { 2 }
                        && s.bytes().all(|b| b.is_ascii_digit()))
                {
                    sub.push(e.path());
                    if sub.len() > 4096 {
                        return None;
                    }
                }
            }
        }
        dirs = sub;
    }
    let mut archivo = None;
    let sufijo = format!("-{id}.jsonl");
    for dir in dirs {
        if codex {
            for entrada in fs::read_dir(dir).ok()? {
                let e = entrada.ok()?;
                let nombre = e.file_name();
                let s = nombre.to_str()?;
                if s.starts_with("rollout-")
                    && s.ends_with(&sufijo)
                    && archivo.replace(e.path()).is_some()
                {
                    return None;
                }
            }
        } else {
            let p = dir.join(format!("{id}.jsonl"));
            if p.try_exists().ok()? && archivo.replace(p).is_some() {
                return None;
            }
        }
    }
    let ruta = archivo?;
    (ruta.canonicalize().ok()? == ruta).then_some(ruta)
}

fn leer(ruta: &Path, mut visitar: impl FnMut(&str) -> Option<()>) -> Option<()> {
    let mut opciones = fs::OpenOptions::new();
    opciones.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opciones.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = opciones.open(ruta).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > 128 * 1024 * 1024 {
        return None;
    }
    let mut lector = BufReader::new(f.take(meta.len()));
    let mut linea = String::new();
    loop {
        linea.clear();
        if (&mut lector)
            .take(12 * 1024 * 1024)
            .read_line(&mut linea)
            .ok()?
            == 0
        {
            break;
        }
        if !linea.ends_with('\n') {
            return None;
        }
        visitar(&linea)?;
    }
    Some(())
}

fn visible(texto: &str) -> bool {
    !texto.trim().is_empty()
        && ![
            "[Contexto:",
            "<branch_context>",
            "<indeev_code_harness>",
            "<environment_context>",
            "<system-reminder>",
        ]
        .iter()
        .any(|prefijo| texto.trim_start().starts_with(prefijo))
}

fn codex(ruta: &Path, id: &str, cwd: &str) -> Option<(Vec<Value>, usize)> {
    let mut cabecera = false;
    let mut turno = None;
    let mut ids = HashSet::new();
    let mut filas = Vec::new();
    let mut cerradas = 0;
    let mut primera = true;
    leer(ruta, |l| {
        if cabecera && !l.contains("\"event_msg\"") {
            return Some(());
        }
        let e: Value = serde_json::from_str(l).ok()?;
        let p = &e["payload"];
        if !cabecera {
            if e["type"] != "session_meta"
                || p["id"] != id
                || p["cwd"] != cwd
                || !p["forked_from_id"].is_null()
            {
                return None;
            }
            cabecera = true;
            return Some(());
        }
        if e["type"] != "event_msg" {
            return Some(());
        }
        match p["type"].as_str()? {
            "turn_started" | "task_started" => {
                filas.truncate(cerradas);
                turno = Some(p["turn_id"].as_str()?.to_owned());
                primera = true;
            }
            "thread_rolled_back" | "thread_rollback" => return None,
            "turn_aborted" => {
                filas.truncate(cerradas);
                turno = None;
            }
            "turn_complete" | "task_complete" => {
                if p["turn_id"] != turno.take()? {
                    return None;
                }
                cerradas = filas.len();
            }
            "item_completed" => {
                let item = &p["item"];
                let usuario = match item["type"].as_str()? {
                    "UserMessage" => true,
                    "AgentMessage"
                        if matches!(
                            item["phase"].as_str(),
                            Some("commentary" | "final_answer")
                        ) =>
                    {
                        false
                    }
                    _ => return Some(()),
                };
                if p["thread_id"] != id || p["turn_id"] != turno.as_deref()? {
                    return None;
                }
                let item_id = item["id"].as_str()?;
                if item_id.is_empty() || !ids.insert(item_id.to_owned()) {
                    return None;
                }
                let ts = p["started_at_ms"]
                    .as_u64()
                    .or_else(|| p["completed_at_ms"].as_u64())?;
                let texto = item["content"]
                    .as_array()?
                    .iter()
                    .filter(|c| matches!(c["type"].as_str(), Some("text" | "Text")))
                    .filter_map(|c| c["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut fila = json!({"rol":if usuario {"usuario"} else {"asistente"},"texto":texto,"ts":ts,
                    "prov":"codex","efimero":true,"recuperadoNativo":item_id});
                if usuario {
                    if !primera {
                        fila["intervencion"] = json!(true);
                    }
                    primera = false;
                }
                filas.push(fila);
            }
            _ => {}
        }
        Some(())
    })?;
    cabecera.then_some((filas, cerradas))
}

fn conciliar(diario: &[Value], filas: &[Value], cerradas: usize) -> Suplementos {
    let mut salida = Suplementos::new();
    let mut usuarios = BTreeMap::<u64, Vec<usize>>::new();
    for (i, m) in filas
        .iter()
        .enumerate()
        .filter(|(_, m)| m["rol"] == "usuario")
    {
        if let Some(ts) = m["ts"].as_u64() {
            usuarios.entry(ts).or_default().push(i);
        }
    }
    let ancla = |m: &Value| -> Option<usize> {
        let ts = m["ts"].as_u64()?;
        let texto = m["texto"].as_str()?.trim();
        if texto.is_empty() {
            return None;
        }
        let mut indices = usuarios
            .range(ts.saturating_sub(30_000)..=ts.saturating_add(30_000))
            .flat_map(|(_, v)| v.iter().copied())
            .filter(|&j| filas[j]["texto"].as_str().map(str::trim) == Some(texto));
        let i = indices.next()?;
        indices.next().is_none().then_some(i)
    };
    let mut visto = 0;
    let mut preguntas = diario
        .iter()
        .enumerate()
        .filter(|(_, m)| m["rol"] == "usuario")
        .peekable();
    while let Some((i, m)) = preguntas.next() {
        let Some(inicio) = ancla(m) else { continue };
        if inicio < visto || inicio >= cerradas {
            continue;
        }
        let (fin_d, fin) = if let Some((j, n)) = preguntas.peek() {
            let Some(k) = ancla(n) else { continue };
            (*j, k)
        } else {
            (diario.len(), cerradas)
        };
        if fin <= inicio + 1 || fin > cerradas {
            continue;
        }
        let Some(seq) = diario[fin_d - 1]["seq"].as_u64() else {
            continue;
        };
        let mut desde = inicio + 1;
        let mut compatible = true;
        for d in &diario[i + 1..fin_d] {
            if d["rol"] == "herramienta" {
                continue;
            }
            if desde >= fin
                || d["rol"] != "asistente"
                || filas[desde]["rol"] != "asistente"
                || d["texto"] != filas[desde]["texto"]
                || d["prov"] != filas[desde]["prov"]
            {
                compatible = false;
                break;
            }
            desde += 1;
        }
        if !compatible
            || desde >= fin
            || filas[desde..fin]
                .iter()
                .any(|v| !visible(v["texto"].as_str().unwrap_or("")))
        {
            continue;
        }
        salida.insert(seq, filas[desde..fin].to_vec());
        visto = fin;
    }
    salida
}

fn continuar_claude(
    ruta: &Path,
    sesion: &str,
    cwd: &str,
    origen: &[Value],
    confirmadas: usize,
) -> Option<(usize, Vec<Value>)> {
    let mut ids = HashSet::new();
    let mut filas = vec![];
    let mut cerradas = 0;
    let mut previo = 0;
    let mut posicion = 0;
    leer(ruta, |l| {
        let e: Value = serde_json::from_str(l).ok()?;
        if !matches!(e["type"].as_str(), Some("user" | "assistant"))
            || e["isMeta"] == true
            || e["isSidechain"] == true
        {
            return Some(());
        }
        if e["sessionId"] != sesion || e["cwd"] != cwd {
            return None;
        }
        let usuario = e["type"] == "user";
        let m = &e["message"];
        let mut texto = match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => a
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return None,
        };
        if texto.trim().is_empty() {
            return Some(());
        }
        let fecha = e["timestamp"].as_str()?;
        let ts = u64::try_from(super::super::chats::fecha_ms(fecha)?).ok()?
            + fecha.get(20..23)?.parse::<u64>().ok()?;
        if filas.is_empty() {
            let i = origen
                .iter()
                .rposition(|v| v["ts"].as_u64().is_some_and(|t| t < ts))?;
            let ultima = &origen[i];
            if i >= confirmadas || ultima["rol"] != "asistente" || !usuario {
                return None;
            }
            posicion = i + 1;
            let (contexto, pregunta) = texto.rsplit_once("\n---\n")?;
            let (antes, bloque) = contexto.rsplit_once("\n\n## Agente (")?;
            let (cabecera, respuesta) = bloque.split_once('\n')?;
            let (nombre, numero) = cabecera.strip_suffix(']')?.rsplit_once(") [#")?;
            if !antes.starts_with("[Contexto: esta conversación empezó con Codex ")
                || !(nombre == "Codex" || nombre.starts_with("Codex - "))
                || numero.parse::<u64>().ok()? == 0
                || respuesta.trim() != ultima["texto"].as_str()?.trim()
                || respuesta.trim().is_empty()
            {
                return None;
            }
            texto = pregunta.trim().to_string();
        }
        if !visible(&texto) {
            return None;
        }
        let id = e["uuid"].as_str()?;
        if !fecha.ends_with('Z') || ts < previo || !ids.insert(id.to_owned()) {
            return None;
        }
        previo = ts;
        if !usuario && m["stop_reason"] == "end_turn" {
            cerradas = filas.len() + 1;
        }
        filas.push(
            json!({"rol":if usuario {"usuario"} else {"asistente"},"texto":texto,"ts":ts,
            "prov":"claude","modelo":m["model"],"efimero":true,"recuperadoNativo":id}),
        );
        Some(())
    })?;
    if let Some(siguiente) = origen.get(posicion) {
        if siguiente["rol"] != "usuario" || siguiente["ts"].as_u64()? <= previo {
            return None;
        }
    }
    filas.truncate(cerradas);
    (cerradas > 0).then_some((posicion, filas))
}

fn unica<'a>(mapa: &'a Value, chat: &str, proveedor: &str) -> Option<&'a str> {
    let mut ids = mapa
        .as_object()?
        .iter()
        .filter(|(_, p)| p[proveedor] == chat);
    let (id, _) = ids.next()?;
    ids.next().is_none().then_some(id)
}

fn suplemento_agy(
    id: &str, chat: Option<&str>, diario: &[Value], convs: &Value,
    leer: impl FnOnce(&str) -> Option<Vec<Value>>,
) -> Option<Suplementos> {
    let c = &convs[id];
    let sesion = c["sesiones"]["gemini"]["id"].as_str()?;
    if c["id"] != id || c["activo"] != "gemini" || c["efimero"] == true
        || chat.is_some_and(|v| c["chatId"].is_string() && c["chatId"] != v)
        || super::sesion_agy_ambigua(convs.as_object()?, id, sesion)
        || c["tramos"].as_array().is_some_and(|ts| ts.iter().any(|t| t["prov"] != "gemini"))
        || diario.first()?["rol"] != "usuario" || diario.last()?["rol"] != "asistente"
    {
        return None;
    }
    let nativas = leer(sesion)?;
    let mut divergente = false;
    for (i, d) in diario.iter().enumerate() {
        let n = nativas.get(i)?;
        if d["seq"] != i + 1 || d["rol"] != n["rol"] || d["prov"].as_str().is_some_and(|p| p != "gemini") {
            return None;
        }
        match d["rol"].as_str()? {
            "usuario" if super::pedido_agy_coincide(d, n, i) && d["intervencion"] != true => {}
            "asistente" if d["texto"].is_string() => divergente |= d["texto"] != n["texto"],
            "herramienta" if d["nombre"].is_string() && d["nombre"] == n["nombre"] && d["entrada"] == n["entrada"] => {
                divergente |= d["id"] != n["id"];
            }
            _ => return None,
        }
    }
    let resto = nativas.get(diario.len()..)?;
    if !divergente || resto.first()?["rol"] != "usuario" { return None; }
    let mut textos = vec![];
    let mut cerrados = 0;
    for (i, m) in resto.iter().enumerate() {
        if m["rol"] == "herramienta" { continue; }
        let texto = m["texto"].as_str()?;
        if !visible(texto) { return None; }
        textos.push(json!({"rol":m["rol"],"texto":texto,"prov":"gemini","modelo":m["modelo"],
            "ts":m["ts"],"efimero":true,"recuperadoNativo":format!("agy:{sesion}:{}", diario.len()+i)}));
        if m["rol"] == "asistente" { cerrados = textos.len(); }
    }
    textos.truncate(cerrados);
    let seq = diario.last()?["seq"].as_u64()?;
    (!textos.is_empty()).then(|| Suplementos::from([(seq, textos)]))
}

pub(super) fn recuperar(id: &str, diario: &[Value], titular: Option<&str>) -> Suplementos {
    if diario.last().is_some_and(|m| m["prov"] == "gemini" && m["rol"] == "asistente") {
        let convs = super::conversaciones_leer();
        if let Some(ms) = suplemento_agy(id, titular, diario, &convs["convs"], |s|
            super::super::nuevos::cargar_chat_antigravity_por_id(s).map(|(_, _, ms)| ms)) {
            return ms;
        }
    }
    if !diario
        .iter()
        .any(|m| m["rol"] == "usuario" && m["ts"].is_u64())
    {
        return Suplementos::new();
    }
    let datos = super::sistema::cargar_datos_disco();
    let Some(chat) = datos
        .otros
        .get("chatIdsConBorrador")
        .and_then(|v| v[id].as_str())
        .filter(|s| !s.is_empty())
    else {
        return Suplementos::new();
    };
    let Some(mapa) = datos.otros.get("chatIdsPorSesionNativa") else {
        return Suplementos::new();
    };
    let Some(nativo) = unica(mapa, chat, "codex") else {
        return Suplementos::new();
    };
    let convs = super::conversaciones_leer();
    verificar(
        &super::home(),
        id,
        diario,
        chat,
        mapa,
        nativo,
        &convs["convs"],
    )
    .unwrap_or_default()
}

fn verificar(
    home: &Path,
    id: &str,
    diario: &[Value],
    chat: &str,
    mapa: &Value,
    nativo: &str,
    convs: &Value,
) -> Option<Suplementos> {
    let tabla = convs.as_object()?;
    let reclamada = |proveedor: &str, sesion: &str| {
        tabla.iter().any(|(k, v)| {
            (k != id && v["sesiones"][proveedor]["id"] == sesion)
                || ["ramas", "ramasCerradas"].iter().any(|&campo| {
                    v[campo].as_array().into_iter().flatten().any(|r| {
                        r["conv"] != id
                            && (r["sessionId"] == sesion
                                || r["sesiones"][proveedor]["id"] == sesion)
                    })
                })
        })
    };
    if reclamada("codex", nativo) {
        return None;
    }
    let ficha = &convs[id];
    if ficha["chatId"]
        .as_str()
        .is_some_and(|v| !v.is_empty() && v != chat)
    {
        return None;
    }
    let mut ramas = tabla
        .values()
        .flat_map(|p| {
            p["ramas"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |r| (p, r))
        })
        .filter(|(_, r)| r["conv"] == id);
    let rama = ramas.next();
    if ramas.next().is_some() {
        return None;
    }
    let cwd = if let Some((padre, r)) = rama {
        if r["chatId"] != chat
            || padre["chatId"] == chat
            || !r["tipoSala"].is_null()
            || r["modo"] == "fork"
            || padre["efimero"] == true
        {
            return None;
        }
        if r["proveedor"] == "codex" && r["sessionId"].is_string() && r["sessionId"] != nativo {
            return None;
        }
        padre["cwd"].as_str()?
    } else {
        if ficha["id"] != id
            || ficha["sesiones"]["codex"]["id"] != nativo
            || ficha["esRamaFork"] == true
            || ficha["efimero"] == true
        {
            return None;
        }
        ficha["cwd"].as_str()?
    };
    if cwd.is_empty() {
        return None;
    }
    let ruta = ruta_unica(&home.join(".codex/sessions"), nativo, true)?;
    let (mut filas, mut cerradas) = codex(&ruta, nativo, cwd)?;
    if let Some((_, r)) = rama {
        if let Some(claude) = unica(mapa, chat, "claude") {
            if (r["proveedor"] == "claude"
                && r["sessionId"].is_string()
                && r["sessionId"] != claude)
                || reclamada("claude", claude)
            {
                return None;
            }
            if let Some((pos, mut resto)) =
                ruta_unica(&home.join(".claude/projects"), claude, false)
                    .and_then(|p| continuar_claude(&p, claude, cwd, &filas, cerradas))
            {
                if pos == filas.len() {
                    resto.last_mut()?["sesionRecuperada"] = json!(claude);
                }
                cerradas += resto.len();
                filas.splice(pos..pos, resto);
            }
        }
    }
    let mut extras = conciliar(diario, &filas, cerradas);

    if rama.is_none()
        && (ficha["activo"] != "codex"
            || ficha["tramos"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v["prov"] != "codex")))
    {
        if let Some(seq) = diario.last().and_then(|m| m["seq"].as_u64()) {
            extras.remove(&seq);
        }
    }
    Some(extras)
}
