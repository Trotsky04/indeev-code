//! Índice de conversaciones de Claude Code leyendo sólo cabeza y cola de cada archivo.

use super::{auth::MotorAuth, sistema};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;
use zeroize::Zeroizing;

const CABEZA: u64 = 96 * 1024;
const COLA: u64 = 384 * 1024;
const TRANSCRIPCION_MAX: u64 = 24 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Chat {
    pub id: String,
    pub archivo: String,
    pub cwd: String,
    pub titulo: String,
    pub primero: Option<String>,
    pub ultimo: Option<String>,
    pub creado: Option<i64>,
    pub modificado: i64,
    pub tamano: u64,

    pub modelo: Option<String>,
}

pub fn proyectos() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".claude/projects")
}

#[derive(Default)]
pub struct Indice {
    cache: Mutex<CacheIndice>,
    #[cfg(test)]
    pub(super) antes_de_guardar: Option<Box<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct CacheIndice {
    entradas: HashMap<PathBuf, (i64, u64, Option<Chat>)>,
    carga_intentada: bool,
    sucio: bool,
}

const ARCHIVO_INDICE: &str = "indice_claude.json";
const DOMINIO_INDICE: &str = "indice-claude-v1";

pub(super) enum FuenteDek {
    Gui(Arc<MotorAuth>),
    Daemon(Arc<super::daemon::NucleoDaemon>),
    SinDek,
}

impl FuenteDek {
    pub(super) fn con_dek<R>(&self, f: impl FnOnce(&[u8; 32]) -> R) -> Option<R> {
        match self {
            Self::Gui(auth) => auth.con_dek(f),
            Self::Daemon(daemon) => daemon.con_dek(f),
            Self::SinDek => None,
        }
    }
}

impl CacheIndice {
    fn cargar(&mut self, base: &Path, fuente: &FuenteDek) {
        if self.carga_intentada {
            return;
        }
        let bytes = fs::read(base.join(ARCHIVO_INDICE));
        let Some(plano) = fuente.con_dek(|dek| {
            MotorAuth::descifrar_con_dek(dek, DOMINIO_INDICE, &bytes.ok()?).ok().map(Zeroizing::new)
        }) else { return };
        self.carga_intentada = true;
        let entradas = plano.and_then(|p| serde_json::from_slice::<Vec<(PathBuf, i64, u64, Option<Chat>)>>(&p).ok());
        if let Some(entradas) = entradas {
            for (ruta, mt, tam, chat) in entradas {
                self.entradas.entry(ruta).or_insert((mt, tam, chat));
            }
        } else {
            self.sucio = true;
        }
    }

    fn guardar(&self, base: &Path, fuente: &FuenteDek) -> Result<(), String> {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let entradas: Vec<_> = self.entradas.iter()
            .map(|(ruta, (mt, tam, chat))| (ruta.to_string_lossy(), mt, tam, chat))
            .collect();
        let plano = Zeroizing::new(serde_json::to_vec(&entradas).map_err(|e| e.to_string())?);

        fuente.con_dek(|dek| {
            let sobre = MotorAuth::cifrar_con_dek(dek, DOMINIO_INDICE, &plano)?;
            sistema::asegurar_base_estado(base)?;
            #[cfg(unix)]
            fs::set_permissions(base, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
            sistema::escribir_privado_0600(&base.join(ARCHIVO_INDICE), &sobre)
        }).ok_or("La bóveda no habilitó el índice de Claude")?
    }
}

impl Indice {
    pub fn cargar() -> Self {
        let indice = Self::default();
        if let Some(auth) = super::auth::global() {
            indice.cache.lock().unwrap().cargar(&sistema::soporte(), &FuenteDek::Gui(auth));
        }
        indice
    }
}

fn leer_trozo(ruta: &Path, desde_final: bool, n: u64) -> String {
    let Ok(mut f) = File::open(ruta) else { return String::new() };
    let tam = f.metadata().map(|m| m.len()).unwrap_or(0);
    let inicio = if desde_final { tam.saturating_sub(n) } else { 0 };
    if f.seek(SeekFrom::Start(inicio)).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity(n.min(tam) as usize);
    let _ = f.take(n).read_to_end(&mut buf);

    String::from_utf8_lossy(&buf).into_owned()
}

fn lineas(txt: &str) -> impl Iterator<Item = Value> + '_ {
    txt.lines()
        .filter(|l| l.starts_with('{'))
        .filter_map(|l| serde_json::from_str(l).ok())
}

pub fn texto_usuario(o: &Value) -> Option<String> {
    if o["type"] != "user" || o["isMeta"] == true || o["isSidechain"] == true {
        return None;
    }
    if let Some(k) = o["origin"]["kind"].as_str() {
        if k != "human" {
            return None;
        }
    }
    let c = &o["message"]["content"];
    let t = match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .find(|b| b["type"] == "text" && b["text"].is_string())
            .and_then(|b| b["text"].as_str())
            .map(str::to_owned)?,
        _ => return None,
    };
    let t = t.trim();
    if t.is_empty() || t.starts_with('<') {
        return None;
    }
    Some(t.to_owned())
}

pub fn texto_asistente(o: &Value) -> Option<String> {
    if o["type"] != "assistant" || o["isSidechain"] == true {
        return None;
    }
    let partes: Vec<&str> = match &o["message"]["content"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect(),
        _ => vec![],
    };
    let t = partes.join("\n\n");
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

fn mtime_ms(m: &fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn truncar_resumen(s: String) -> String {
    if s.chars().count() <= 600 {
        s
    } else {
        s.chars().take(600).collect()
    }
}

fn analizar(ruta: &Path, carpeta: &str, tam: u64, modificado: i64) -> Option<Chat> {
    let id = ruta.file_stem()?.to_string_lossy().into_owned();
    let cabeza_txt = leer_trozo(ruta, false, CABEZA);
    let cola_txt = if tam > CABEZA { leer_trozo(ruta, true, COLA) } else { String::new() };

    let (mut cwd, mut primero, mut ultimo, mut creado) = (None::<String>, None, None, None);
    let (mut propio, mut ia) = (None::<String>, None::<String>);
    let mut modelo = None::<String>;
    let mut aplicar = |o: &Value, es_cabeza: bool| {
        if cwd.is_none() {
            if let Some(c) = o["cwd"].as_str() {
                cwd = Some(c.to_owned());
            }
        }
        if es_cabeza {
            if creado.is_none() {
                creado = o["timestamp"].as_str().and_then(fecha_ms);
            }
            if primero.is_none() {
                primero = texto_usuario(o).map(truncar_resumen);
            }
        }
        match o["type"].as_str() {
            Some("custom-title") => propio = o["customTitle"].as_str().map(str::to_owned).or(propio.take()),
            Some("ai-title") => ia = o["aiTitle"].as_str().map(str::to_owned).or(ia.take()),
            Some("last-prompt") => ultimo = o["lastPrompt"].as_str().map(|s| truncar_resumen(s.to_owned())).or(ultimo.take()),
            Some("assistant") => {
                if let Some(m) = o["message"]["model"].as_str().filter(|m| m.starts_with("claude")) {
                    modelo = Some(m.to_owned());
                }
            }
            _ => {}
        }
    };
    for o in lineas(&cabeza_txt) {
        aplicar(&o, true);
    }
    for o in lineas(&cola_txt) {
        aplicar(&o, false);
    }
    let titulo = propio
        .or(ia)
        .or_else(|| primero.as_ref().map(|p| p.lines().next().unwrap_or("").chars().take(90).collect()))?;
    Some(Chat {
        id,
        archivo: ruta.to_string_lossy().into_owned(),

        cwd: cwd.unwrap_or_else(|| carpeta.replace('-', "/")),
        titulo,
        primero,
        ultimo,
        creado,
        modificado,
        tamano: tam,
        modelo,
    })
}

pub(super) fn fecha_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, mi, se) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);

    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let dias = era * 146097 + doe - 719468;
    Some(((dias * 86400) + h * 3600 + mi * 60 + se) * 1000)
}

impl Indice {
    pub fn listar(&self) -> Vec<Chat> {
        let fuente = super::auth::global().map_or(FuenteDek::SinDek, FuenteDek::Gui);
        self.listar_con_dek(&sistema::soporte(), &fuente)
    }

    pub(super) fn listar_con_dek(&self, base: &Path, fuente: &FuenteDek) -> Vec<Chat> {
        self.listar_en(&proyectos(), base, fuente)
    }

    pub(super) fn listar_en(&self, raiz: &Path, base: &Path, fuente: &FuenteDek) -> Vec<Chat> {
        let mut cache = self.cache.lock().unwrap();
        cache.cargar(base, fuente);
        let carpetas = match fs::read_dir(raiz) {
            Ok(carpetas) => Some(carpetas),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Vec::new(),
        };
        let mut archivos_disco = Vec::new();
        for c in carpetas.into_iter().flatten().flatten() {
            if !c.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let nombre = c.file_name().to_string_lossy().into_owned();
            let Ok(archivos) = fs::read_dir(c.path()) else { continue };
            for a in archivos.flatten() {
                let ruta = a.path();
                if ruta.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let Ok(meta) = a.metadata() else { continue };
                archivos_disco.push((ruta, nombre.clone(), mtime_ms(&meta), meta.len()));
            }
        }

        let mut out = Vec::with_capacity(archivos_disco.len());
        let mut faltan = Vec::new();
        let mut vistos = HashSet::with_capacity(archivos_disco.len());
        for (ruta, nombre, mt, tam) in archivos_disco {
            vistos.insert(ruta.clone());
            match cache.entradas.get(&ruta) {
                Some((m, t, i)) if *m == mt && *t == tam => {
                    if let Some(ch) = i {
                        out.push(ch.clone());
                    }
                }
                _ => faltan.push((ruta, nombre, tam, mt)),
            }
        }

        if !faltan.is_empty() {
            cache.sucio = true;
            let n_hilos = faltan.len().min(8).max(1);
            let tam_lote = (faltan.len() + n_hilos - 1) / n_hilos;
            let mut nuevos = Vec::with_capacity(faltan.len());
            std::thread::scope(|s| {
                let mut handles = Vec::new();
                for lote in faltan.chunks(tam_lote) {
                    handles.push(s.spawn(move || {
                        lote.iter()
                            .map(|(ruta, nombre, tam, mt)| {
                                let ch = analizar(ruta, nombre, *tam, *mt);
                                (ruta.clone(), *mt, *tam, ch)
                            })
                            .collect::<Vec<_>>()
                    }));
                }
                for h in handles {
                    if let Ok(res) = h.join() {
                        nuevos.extend(res);
                    }
                }
            });
            for (ruta, mt, tam, ch) in nuevos {
                if let Some(c) = &ch {
                    out.push(c.clone());
                }
                cache.entradas.insert(ruta, (mt, tam, ch));
            }
        }

        let antes = cache.entradas.len();
        cache.entradas.retain(|k, _| vistos.contains(k));
        cache.sucio |= cache.entradas.len() != antes;
        #[cfg(test)]
        if cache.sucio {
            if let Some(barrera) = &self.antes_de_guardar {
                barrera();
            }
        }
        if cache.sucio && cache.guardar(base, fuente).is_ok() {
            cache.sucio = false;
        }
        out.sort_by(|a, b| b.modificado.cmp(&a.modificado));
        out
    }

    pub fn olvidar(&self, archivo: &str) {
        let mut cache = self.cache.lock().unwrap();
        if cache.entradas.remove(Path::new(archivo)).is_some() {
            cache.sucio = true;
        }
    }
}

const MAX_IMAGENES_HISTORIAL: usize = 60;

fn resolver_ruta_transcripcion_claude(archivo_o_id: &str) -> Result<PathBuf, String> {
    let limpio = archivo_o_id.trim();
    if limpio.is_empty() {
        return Err("Falta el identificador o ruta del chat".into());
    }
    let directo = Path::new(limpio);
    if directo.is_file() {
        return Ok(directo.to_path_buf());
    }
    let id = limpio.strip_suffix(".jsonl").unwrap_or(limpio);
    if id.len() < 8
        || id.len() > 128
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("No se pudo leer el chat: ruta inválida ({limpio})"));
    }
    let base = super::sistema::home().join(".claude/projects");
    let sufijo = format!("{id}.jsonl");
    if let Ok(rd) = fs::read_dir(&base) {
        for entry in rd.flatten() {
            let cand = entry.path().join(&sufijo);
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    Err(format!("No se encontró la sesión de Claude «{id}» en disco"))
}

fn cierre_utc_ms(s: &str) -> Option<i64> {
    let utc = s.strip_suffix('Z')?;
    let fraccion = utc.get(19..)?;
    let ms = if fraccion.is_empty() {
        999
    } else {
        let digitos = fraccion.strip_prefix('.')?;
        if digitos.is_empty() || !digitos.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digitos.bytes().chain(std::iter::repeat(b'9')).take(3)
            .fold(0i64, |n, b| n * 10 + i64::from(b - b'0'))
    };
    fecha_ms(utc)?.checked_add(ms)
}

fn parsear_items_claude(txt: &str, incluir_sidechain: bool) -> (Vec<Value>, HashMap<String, usize>) {
    use super::contenido::{detalle_de, imagenes_de, texto_resultado};
    use serde_json::json;
    let mut items: Vec<Value> = Vec::new();
    let mut indice_herr: HashMap<String, usize> = HashMap::new();

    for o in lineas(txt) {
        if !incluir_sidechain && o["isSidechain"] == true {
            continue;
        }
        let ts = o["timestamp"].clone();
        match o["type"].as_str() {
            Some("user") => {
                let c = &o["message"]["content"];

                if let Some(a) = c.as_array() {
                    let resultados: Vec<&Value> = a.iter().filter(|b| b["type"] == "tool_result").collect();
                    if !resultados.is_empty() {
                        let unico = resultados.len() == 1;
                        for b in resultados {
                            let id = b["tool_use_id"].as_str().unwrap_or_default();
                            if let Some(&i) = indice_herr.get(id) {
                                let (imgs, omit) = imagenes_de(&b["content"]);
                                let it = &mut items[i];
                                it["resultado"] = json!(texto_resultado(&b["content"]));
                                it["error"] = json!(b["is_error"] == true);
                                it["imagenes"] = json!(imgs);
                                it["imagenes_omitidas"] = json!(omit);
                                if unico {
                                    if let Some(d) = detalle_de(&o["toolUseResult"]) {
                                        it["detalle"] = d;
                                    }
                                }
                            }
                        }
                        continue;
                    }
                }

                let texto = texto_usuario(&o);
                let (imgs, omit) = if o["isMeta"] == true { (vec![], 0) } else { imagenes_de(c) };
                let humano = o["origin"]["kind"].as_str().map(|k| k == "human").unwrap_or(true);
                if (humano || incluir_sidechain) && (texto.is_some() || !imgs.is_empty()) && o["isMeta"] != true {
                    items.push(json!({ "rol": "usuario", "texto": texto.unwrap_or_default(),
                                       "imagenes": imgs, "imagenes_omitidas": omit, "ts": ts }));
                }
            }
            Some("assistant") => {
                let modelo = o["message"]["model"]
                    .as_str()
                    .filter(|m| !m.is_empty() && !m.starts_with('<'));
                let Some(bloques) = o["message"]["content"].as_array() else { continue };
                for b in bloques {
                    match b["type"].as_str() {
                        Some("text") => {
                            let t = b["text"].as_str().unwrap_or("").trim();
                            if t.is_empty() {
                                continue;
                            }
                            match items.last_mut() {
                                Some(m) if m["rol"] == "asistente" && (modelo.is_none() || m["modelo"].is_null() || m["modelo"].as_str() == modelo) => {
                                    let previo = m["texto"].as_str().unwrap_or("").to_owned();
                                    m["texto"] = json!(format!("{previo}\n\n{t}"));
                                    if m["modelo"].is_null() {
                                        if let Some(md) = modelo {
                                            m["modelo"] = json!(md);
                                        }
                                    }
                                }
                                _ => items.push(json!({ "rol": "asistente", "texto": t, "modelo": modelo, "ts": ts })),
                            }

                            if let Some(m) = items.last_mut() {
                                m["sesionNativa"] = o["sessionId"].clone();
                                let fin = ts.as_str().filter(|_| o["message"]["stop_reason"] == "end_turn")
                                    .and_then(cierre_utc_ms);
                                m["cierreNativoMs"] = json!(fin);
                            }
                        }
                        Some("tool_use") => {
                            let id = b["id"].as_str().unwrap_or_default().to_owned();
                            indice_herr.insert(id.clone(), items.len());
                            items.push(json!({ "rol": "herramienta", "id": id, "nombre": b["name"],
                                               "entrada": b["input"], "resultado": null, "error": false, "ts": ts }));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    (items, indice_herr)
}

fn hidratar_subagentes_claude(ruta_chat: &Path, items: &mut Vec<Value>) {
    use serde_json::json;
    let dir_sub = ruta_chat.with_extension("").join("subagents");
    let Ok(rd) = fs::read_dir(&dir_sub) else { return };

    let mut metas: Vec<(u128, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("agent-") && n.ends_with(".meta.json"))
        })
        .map(|p| {
            let mtime = fs::metadata(&p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            (mtime, p)
        })
        .collect();
    metas.sort_by_key(|(mt, _)| *mt);

    for (_, meta_path) in metas {
        let Ok(meta_txt) = fs::read_to_string(&meta_path) else { continue };
        let Ok(meta) = serde_json::from_str::<Value>(&meta_txt) else { continue };
        let stem = meta_path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".meta.json"))
            .unwrap_or("");
        if stem.is_empty() {
            continue;
        }
        let tool_use_id = meta["toolUseId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(stem)
            .to_owned();
        let descripcion = meta["description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Subagente")
            .to_owned();
        let clase = meta["agentType"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| meta["model"].as_str())
            .unwrap_or("general-purpose")
            .to_owned();
        let modelo = meta["pickedEffortModel"]
            .as_str()
            .or_else(|| meta["model"].as_str())
            .unwrap_or("")
            .to_owned();
        let estado = if meta["finished"].as_bool() == Some(false) {
            "completed"
        } else {
            "completed"
        };

        let jsonl_path = dir_sub.join(format!("{stem}.jsonl"));
        let mut sub_msgs: Vec<Value> = Vec::new();
        let mut pasos = 0usize;
        let mut subpasos: Vec<Value> = Vec::new();
        if let Ok(md_sub) = fs::metadata(&jsonl_path) {
            let txt_sub = leer_trozo(&jsonl_path, true, (512 * 1024).min(md_sub.len().max(1)));
            let (mut parsed, _) = parsear_items_claude(&txt_sub, true);
            for it in &mut parsed {
                if it["rol"] == "herramienta" {
                    pasos += 1;
                    if subpasos.len() < 40 {
                        subpasos.push(json!({
                            "nombre": it["nombre"],
                            "entrada": it["entrada"],
                        }));
                    }
                    if let Some(res_s) = it["resultado"].as_str() {
                        if res_s.len() > 8000 {
                            let mut end = 8000;
                            while !res_s.is_char_boundary(end) {
                                end -= 1;
                            }
                            it["resultado"] = json!(format!("{}\n…(recortado)", &res_s[..end]));
                        }
                    }
                }
            }
            if parsed.len() > 120 {
                let n = parsed.len();
                parsed = parsed.split_off(n - 120);
            }
            sub_msgs = parsed;
        }

        let sub_payload = json!({
            "id": tool_use_id,
            "agentId": stem.strip_prefix("agent-").unwrap_or(stem),
            "descripcion": descripcion,
            "clase": clase,
            "modelo": modelo,
            "estado": estado,
            "pasos": pasos,
            "mensajes": sub_msgs,
        });

        if let Some(parent_it) = items
            .iter_mut()
            .find(|it| it["rol"] == "herramienta" && it["id"].as_str() == Some(tool_use_id.as_str()))
        {
            parent_it["subagente"] = sub_payload;
            if !subpasos.is_empty() {
                parent_it["subpasos_crudos"] = json!(subpasos);
            }
        } else {
            items.push(json!({
                "rol": "subagente_hidratado",
                "efimero": true,
                "id": tool_use_id,
                "subagente": sub_payload,
            }));
        }
    }
}

pub fn transcripcion(archivo: &str) -> Result<Vec<Value>, String> {
    use serde_json::json;
    let ruta = resolver_ruta_transcripcion_claude(archivo)?;
    let tam = fs::metadata(&ruta).map_err(|e| format!("No se pudo leer el chat: {e}"))?.len();
    let txt = leer_trozo(&ruta, true, TRANSCRIPCION_MAX.min(tam.max(1)));
    let (mut items, _) = parsear_items_claude(&txt, false);
    let n = items.len();
    let mut items = if n > 600 { items.split_off(n - 600) } else { items };

    let mut restantes = MAX_IMAGENES_HISTORIAL;
    for it in items.iter_mut().rev() {
        if let Some(a) = it.get_mut("imagenes").and_then(Value::as_array_mut) {
            if a.len() > restantes {
                let quitadas = a.len() - restantes;
                a.truncate(restantes);
                let previas = it["imagenes_omitidas"].as_u64().unwrap_or(0);
                it["imagenes_omitidas"] = json!(previas + quitadas as u64);
            }
            restantes -= it["imagenes"].as_array().map(|a| a.len()).unwrap_or(0);
        }
    }
    hidratar_subagentes_claude(&ruta, &mut items);
    Ok(items)
}

pub(crate) fn registrar_conv_flujo(meta:&super::daemon::MetaHilo)->Result<(),String> {
    use serde_json::json;
    let ahora=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_millis() as u64;
    let titulo=if meta.titulo.is_empty() {"Flujo experto"} else {&meta.titulo};
    super::extras::conversaciones_agregar(&json!({"id":meta.conv_id,"cwd":meta.cwd,"titulo":titulo,
        "sesiones":{},"tramos":[],"modelos":{},"activo":meta.proveedor,"creado":ahora,"modificado":ahora}))
}

pub(crate) fn incorporar_flujo(conv:&str,id:&str,resultado:&Value)->Result<(),String> {
    use serde_json::json;
    let texto=resultado["respuesta"].as_str().or_else(||resultado["texto"].as_str()).unwrap_or("");
    let nombre=resultado["flujo"]["nombre"].as_str().unwrap_or("Flujo experto");
    let mensaje=json!({"tipo":"resultado_flujo","rol":"asistente","texto":format!("**[{nombre}]**\n\n{texto}"),"tareaId":id});
    super::extras::diario_agregar_con_identidad(conv,&[mensaje],Some(("tareaId",id)))?;
    let registro=json!({"tareaId":id,"texto":texto});
    super::extras::diario_agregar_con_identidad(&format!("{conv}-contexto-flujos"),&[registro],Some(("tareaId",id)))?;
    Ok(())
}

pub(crate) fn contexto_flujos(conv:&str)->Result<Vec<(String,String)>,String> {
    let datos=super::extras::diario_leer(&format!("{conv}-contexto-flujos"),256)?;
    let consumidos:std::collections::HashSet<_>=datos.iter().filter_map(|v|v["consumido"].as_str()).collect();
    Ok(datos.iter().filter_map(|v| {
        let id=v["tareaId"].as_str()?;
        let texto=v["texto"].as_str()?;
        (!consumidos.contains(id)).then(||(id.to_owned(),super::contenido::recortar(texto,12_000)))
    }).collect())
}

pub(crate) fn confirmar_contexto_flujos(conv:&str,ids:Vec<String>)->Result<(),String> {
    for id in ids {
        let registro=serde_json::json!({"consumido":id});
        super::extras::diario_agregar_con_identidad(&format!("{conv}-contexto-flujos"),&[registro],Some(("consumido",&id)))?;
    }
    Ok(())
}

pub fn renombrar(archivo: &str, id: &str, nombre: &str) -> Result<(), String> {
    let nombre = nombre.trim();
    if nombre.is_empty() {
        return Err("El nombre está vacío".into());
    }
    let linea = serde_json::json!({ "type": "custom-title", "customTitle": nombre, "sessionId": id });
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(archivo)
        .map_err(|e| format!("No se pudo abrir el chat: {e}"))?;
    writeln!(f, "\n{linea}").map_err(|e| e.to_string())
}

fn buscar_sesiones_codex_por_id(dir: &Path, sid: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let sufijo = format!("{sid}.jsonl");
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            buscar_sesiones_codex_por_id(&p, sid, out);
        } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&sufijo)) {
            out.push(p);
        }
    }
}

pub fn a_papelera(archivo: &str) -> Result<(), String> {
    if let Some(sid) = archivo.strip_prefix("id:") {
        let sid = sid.trim();
        if sid.len() < 8 || !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Ok(());
        }
        let mut objetivos = Vec::new();
        if let Ok(carpetas) = fs::read_dir(proyectos()) {
            for c in carpetas.flatten() {
                let cand = c.path().join(format!("{sid}.jsonl"));
                if cand.is_file() {
                    let hermana = cand.with_extension("");
                    objetivos.push(cand);
                    if hermana.is_dir() {
                        objetivos.push(hermana);
                    }
                }
            }
        }
        let codex_dir = super::sistema::home().join(".codex/sessions");
        if codex_dir.is_dir() {
            buscar_sesiones_codex_por_id(&codex_dir, sid, &mut objetivos);
        }
        if !objetivos.is_empty() {
            trash::delete_all(&objetivos).map_err(|e| format!("No se pudo mover a la papelera: {e}"))?;
        }
        return Ok(());
    }
    let ruta = Path::new(archivo);
    if !ruta.exists() {
        return Ok(());
    }
    let mut objetivos = vec![ruta.to_path_buf()];
    let hermana = ruta.with_extension("");
    if hermana.is_dir() {
        objetivos.push(hermana);
    }
    trash::delete_all(&objetivos).map_err(|e| format!("No se pudo mover a la papelera: {e}"))
}
