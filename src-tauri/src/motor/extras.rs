//! Skills, proveedores instalados, llavero, bóveda de secretos e integraciones HTTP.

use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::sistema::{self, home};

mod historial;
pub mod teams;
#[cfg(feature = "entrega-durable")]
mod anexos;
#[cfg(feature = "entrega-durable")]
mod respaldos_rol;
#[cfg(feature = "entrega-durable")]
pub(crate) use respaldos_rol::{respaldos_al_inicio, retirar_respaldos_flujo};
#[cfg(feature = "entrega-durable")]
pub(crate) use anexos::{pendientes::reintentar_conciliaciones, reintentar_visibles};
#[cfg(any(test, feature = "lectura-sombra"))]
pub mod lectura_sombra;
#[cfg(all(unix, any(test, feature = "lectura-selectiva")))]
mod lectura_selectiva;

const SERVICIO: &str = "local.gestor-de-chats";

#[derive(Serialize, Clone, Debug)]
pub struct Skill {
    pub proveedor: String,
    pub ambito: String,
    pub tipo: String,
    pub nombre: String,
    pub descripcion: String,
    pub ruta: String,
    pub origen: Option<String>,
}

pub(crate) fn escalar_yaml_doble(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn decodificar_escalar_yaml(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let dentro = &v[1..v.len() - 1];
        let mut out = String::with_capacity(dentro.len());
        let mut it = dentro.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            let mut barras = 1usize;
            while it.peek() == Some(&'\\') {
                it.next();
                barras += 1;
            }
            if it.peek() == Some(&'"') {
                it.next();
                out.push('"');
            } else {
                out.extend(std::iter::repeat_n('\\', barras.div_ceil(2)));
            }
        }
        return out;
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_owned()
}

pub(crate) fn escalar_sin_cerrar(v: &str) -> bool {
    let v = v.trim();
    match v.chars().next() {
        Some(q @ ('"' | '\'')) => v.len() < 2 || !v.ends_with(q),
        _ => false,
    }
}

pub fn frontmatter(texto: &str) -> (Option<String>, Option<String>) {
    let mut lineas = texto.lines();
    if lineas.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let (mut nombre, mut desc) = (None, None);
    let mut bloque: Option<String> = None;
    let mut comilla_abierta = false;
    for l in lineas {
        if l.trim() == "---" {
            break;
        }
        if let Some(b) = bloque.as_mut() {
            if l.trim().is_empty() {
                continue;
            }
            if l.starts_with(' ') || l.starts_with('\t') {
                if !b.is_empty() {
                    b.push(' ');
                }
                b.push_str(l.trim());
                continue;
            }
            let b = bloque.take().unwrap_or_default();
            desc = Some(if comilla_abierta { decodificar_escalar_yaml(&b) } else { b });
            comilla_abierta = false;
        }
        let limpiar = decodificar_escalar_yaml;
        if let Some(v) = l.strip_prefix("name:") {
            nombre = Some(limpiar(v));
        } else if let Some(v) = l.strip_prefix("description:") {
            let v = v.trim();
            if v.is_empty() || v.starts_with('>') || v.starts_with('|') {
                bloque = Some(String::new());
            } else if escalar_sin_cerrar(v) {
                bloque = Some(v.to_owned());
                comilla_abierta = true;
            } else {
                desc = Some(limpiar(v));
            }
        }
    }
    if let Some(b) = bloque {
        desc = Some(if comilla_abierta { decodificar_escalar_yaml(&b) } else { b });
    }
    (nombre, desc)
}

fn skills_en(dir: &Path, proveedor: &str, ambito: &str, origen: Option<&str>, out: &mut Vec<Skill>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let f = e.path().join("SKILL.md");
        let Ok(t) = std::fs::read_to_string(&f) else { continue };
        let (n, d) = frontmatter(&t);
        out.push(Skill {
            proveedor: proveedor.into(),
            ambito: ambito.into(),
            tipo: "skill".into(),
            nombre: n.unwrap_or_else(|| e.file_name().to_string_lossy().into_owned()),
            descripcion: d.unwrap_or_default(),
            ruta: f.to_string_lossy().into_owned(),
            origen: origen.map(str::to_owned),
        });
    }
}

fn comandos_en(dir: &Path, proveedor: &str, ambito: &str, ext: &str, out: &mut Vec<Skill>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some(ext) {
            continue;
        }
        let t = std::fs::read_to_string(&p).unwrap_or_default();
        let desc = if ext == "toml" {
            t.lines().find_map(|l| l.trim().strip_prefix("description").map(|v| v.trim_start_matches([' ', '=']).trim_matches('"').to_owned()))
        } else {
            frontmatter(&t).1.or_else(|| t.lines().find(|l| !l.trim().is_empty() && !l.starts_with("---")).map(|l| l.trim_start_matches('#').trim().to_owned()))
        };
        out.push(Skill {
            proveedor: proveedor.into(),
            ambito: ambito.into(),
            tipo: "comando".into(),
            nombre: format!("/{}", p.file_stem().unwrap_or_default().to_string_lossy()),
            descripcion: desc.unwrap_or_default(),
            ruta: p.to_string_lossy().into_owned(),
            origen: None,
        });
    }
}

pub fn listar_skills(cwd: Option<&str>) -> Vec<Skill> {
    let h = home();
    let mut v = Vec::new();
    skills_en(&h.join(".claude/skills"), "claude", "global", None, &mut v);
    comandos_en(&h.join(".claude/commands"), "claude", "global", "md", &mut v);

    if let Ok(mk) = std::fs::read_dir(h.join(".claude/plugins/cache")) {
        for m in mk.flatten() {
            for p in std::fs::read_dir(m.path()).into_iter().flatten().flatten() {
                let mut versiones: Vec<PathBuf> = std::fs::read_dir(p.path()).into_iter().flatten().flatten().map(|e| e.path()).filter(|x| x.is_dir()).collect();
                versiones.sort();
                if let Some(ult) = versiones.last() {
                    let n = p.file_name().to_string_lossy().into_owned();
                    skills_en(&ult.join("skills"), "claude", "plugin", Some(&n), &mut v);
                }
            }
        }
    }
    skills_en(&h.join(".codex/skills"), "codex", "global", None, &mut v);
    skills_en(&h.join(".agents/skills"), "codex", "global", None, &mut v);
    comandos_en(&h.join(".codex/prompts"), "codex", "global", "md", &mut v);
    skills_en(&h.join(".gemini/skills"), "gemini", "global", None, &mut v);
    skills_en(&h.join(".gemini/config/skills"), "gemini", "global", None, &mut v);
    comandos_en(&h.join(".gemini/commands"), "gemini", "global", "toml", &mut v);
    if let Some(c) = cwd.map(Path::new).filter(|c| c.is_dir() && *c != h.as_path()) {
        skills_en(&c.join(".claude/skills"), "claude", "proyecto", None, &mut v);
        comandos_en(&c.join(".claude/commands"), "claude", "proyecto", "md", &mut v);
        skills_en(&c.join(".agents/skills"), "codex", "proyecto", None, &mut v);
        skills_en(&c.join(".codex/skills"), "codex", "proyecto", None, &mut v);
        skills_en(&c.join(".gemini/skills"), "gemini", "proyecto", None, &mut v);
        comandos_en(&c.join(".gemini/commands"), "gemini", "proyecto", "toml", &mut v);
    }

    let mut vistos = std::collections::HashSet::new();
    v.retain(|s| vistos.insert((s.proveedor.clone(), s.ambito.clone(), s.nombre.clone())));
    v
}

pub fn crear_skill(nombre: &str, descripcion: &str, cuerpo: &str, proveedores: &[String], cwd: Option<&str>) -> Result<Vec<String>, String> {
    if nombre.is_empty() || !nombre.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err("El nombre sólo puede tener minúsculas, números y guiones.".into());
    }
    if descripcion.trim().is_empty() {
        return Err("La descripción es obligatoria: es lo que usa el modelo para decidir cuándo usarla.".into());
    }
    let base = match cwd {
        Some(c) => PathBuf::from(c),
        None => home(),
    };
    let desc = descripcion.replace('\n', " ").replace('"', "\\\"");
    let texto = format!("---\nname: {nombre}\ndescription: \"{desc}\"\n---\n\n{}\n", cuerpo.trim());
    let mut hechos = Vec::new();
    for p in proveedores {
        let dir = match p.as_str() {
            "claude" => base.join(".claude/skills"),
            "codex" => base.join(".agents/skills"),
            "gemini" => base.join(".gemini/skills"),
            _ => continue,
        }
        .join(nombre);
        let f = dir.join("SKILL.md");
        if f.exists() {
            return Err(format!("Ya existe {}", f.display()));
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&f, &texto).map_err(|e| e.to_string())?;
        hechos.push(f.to_string_lossy().into_owned());
    }
    Ok(hechos)
}

fn salida(bin: &Path, args: &[&str], segundos: u64) -> Option<String> {
    use std::io::Read;
    let mut h = Command::new(bin)
        .args(args)
        .current_dir(home())
        .env_clear()
        .envs(sistema::entorno())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut out_pipe = h.stdout.take();
    let mut err_pipe = h.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(mut r) = out_pipe.take() {
            let _ = r.read_to_end(&mut b);
        }
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(mut r) = err_pipe.take() {
            let _ = r.read_to_end(&mut b);
        }
        b
    });
    let fin = std::time::Instant::now() + Duration::from_secs(segundos);
    loop {
        match h.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < fin => std::thread::sleep(Duration::from_millis(80)),
            _ => {
                let _ = h.kill();
                let _ = h.wait();
                return None;
            }
        }
    }
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    let mut t = String::from_utf8_lossy(&stdout).into_owned();
    if t.trim().is_empty() {
        t = String::from_utf8_lossy(&stderr).into_owned();
    }
    Some(t.trim().to_owned())
}

fn claude_autenticado(env: &std::collections::HashMap<String, String>) -> bool {
    if env.get("ANTHROPIC_API_KEY").is_some_and(|s| !s.trim().is_empty()) || secreto_hay("api:anthropic") {
        return true;
    }
    let h = home();
    if h.join(".claude/.credentials.json").is_file() {
        return true;
    }
    if Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", "Claude Code-credentials"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return true;
    }
    std::fs::read_to_string(h.join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| {
            v.get("oauthAccount").is_some_and(|o| !o.is_null())
                || v.get("primaryApiKey").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
        })
}

fn codex_autenticado(env: &std::collections::HashMap<String, String>) -> bool {
    env.get("OPENAI_API_KEY").is_some_and(|s| !s.trim().is_empty())
        || secreto_hay("api:openai")
        || home().join(".codex/auth.json").is_file()
}

fn gemini_autenticado(env: &std::collections::HashMap<String, String>) -> bool {
    let h = home();
    env.get("GEMINI_API_KEY")
        .or_else(|| env.get("GOOGLE_API_KEY"))
        .is_some_and(|s| !s.trim().is_empty())
        || secreto_hay("api:gemini")
        || h.join(".gemini/oauth_creds.json").is_file()
        || h.join(".gemini/google_accounts.json").is_file()
        || h.join(".gemini/antigravity-cli").is_dir()
        || h.join(".antigravity").is_dir()
}

pub fn proveedores() -> Value {
    let mut out = serde_json::Map::new();
    let env = sistema::entorno();
    let aut_claude = claude_autenticado(&env);
    let aut_codex = codex_autenticado(&env);
    let aut_gemini = gemini_autenticado(&env);
    let bins = [
        ("claude", sistema::ruta_claude(), aut_claude),
        ("codex", sistema::ruta_bin("codex"), aut_codex),
        ("gemini", sistema::ruta_bin("agy").or_else(|| sistema::ruta_bin("gemini")), aut_gemini),
    ];
    let mut resultados = Vec::new();
    std::thread::scope(|s| {
        let mut hs = Vec::new();
        for (id, bin, aut) in bins {
            hs.push(s.spawn(move || {
                let version = bin.as_ref().and_then(|b| salida(b, &["--version"], 5));
                (
                    id,
                    json!({
                        "instalado": bin.is_some(),
                        "autenticado": aut,
                        "ruta": bin.map(|b| b.to_string_lossy().into_owned()),
                        "version": version,
                    }),
                )
            }));
        }
        for h in hs {
            if let Ok(r) = h.join() {
                resultados.push(r);
            }
        }
    });
    for (id, val) in resultados {
        out.insert(id.into(), val);
    }
    out.insert("entorno".into(), json!({
        "ANTHROPIC_API_KEY": env.contains_key("ANTHROPIC_API_KEY"),
        "OPENAI_API_KEY": env.contains_key("OPENAI_API_KEY"),
        "GEMINI_API_KEY": env.contains_key("GEMINI_API_KEY") || env.contains_key("GOOGLE_API_KEY"),
    }));
    out.insert("herramientasMac".into(), json!({
        "clt": sistema::clt_instalado(),
        "git": sistema::ruta_bin("git").is_some(),
        "node": sistema::ruta_bin("node").is_some(),
        "npm": sistema::ruta_bin("npm").is_some(),
        "brew": sistema::ruta_bin("brew").is_some(),
        "ollama": sistema::ruta_bin("ollama").is_some(),
        "gh": sistema::ruta_bin("gh").is_some(),
        "glab": sistema::ruta_bin("glab").is_some(),
        "indeev": sistema::ruta_bin("indeev").is_some(),
    }));
    Value::Object(out)
}

pub fn uso_claude() -> Result<String, String> {
    let bin = sistema::ruta_claude().ok_or("Claude Code no está instalado")?;
    let t = salida(&bin, &["-p", "/usage", "--output-format", "json", "--no-session-persistence"], 45).ok_or("Claude no respondió a /usage")?;
    let v: Value = serde_json::from_str(t.lines().last().unwrap_or("")).map_err(|_| t.clone())?;
    Ok(v["result"].as_str().unwrap_or("").to_owned())
}

fn limpiar_clave_llavero(clave: &str) -> String {
    clave
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.' | '/'))
        .take(160)
        .collect()
}

fn linea_secreto_llavero(cuenta: &str, valor: &str) -> Result<zeroize::Zeroizing<String>, String> {
    super::auth::validar_longitud_llavero(valor.len(), 0)?;
    let mut hex = zeroize::Zeroizing::new(String::with_capacity(valor.len() * 2));
    for b in valor.as_bytes() {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    let linea = zeroize::Zeroizing::new(format!("add-generic-password -s {SERVICIO} -a \"{cuenta}\" -X {} -U\n", hex.as_str()));
    super::auth::validar_longitud_llavero(valor.len(), linea.len())?;
    Ok(linea)
}

pub fn secreto_guardar(clave: &str, valor: &str) -> Result<(), String> {
    let cuenta = limpiar_clave_llavero(clave);
    if cuenta.is_empty() {
        return Err("Clave de llavero vacía.".into());
    }

    let linea = linea_secreto_llavero(&cuenta, valor)?;
    let mut hijo = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo invocar /usr/bin/security: {e}"))?;
    if let Some(mut si) = hijo.stdin.take() {
        let r = si.write_all(linea.as_bytes());
        drop(si);
        r.map_err(|e| e.to_string())?;
    }
    let o = hijo.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_owned();
        Err(if err.is_empty() { "No se pudo guardar en el llavero de macOS.".into() } else { err })
    }
}

pub fn secreto_leer(clave: &str) -> Option<String> {
    let cuenta = limpiar_clave_llavero(clave);
    if cuenta.is_empty() {
        return None;
    }
    let o = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", SERVICIO, "-a", &cuenta, "-w"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    let mut s = String::from_utf8(o.stdout).ok()?;
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    Some(s)
}

pub fn secreto_hay(clave: &str) -> bool {
    let cuenta = limpiar_clave_llavero(clave);
    if cuenta.is_empty() {
        return false;
    }
    Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", SERVICIO, "-a", &cuenta])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn secreto_borrar(clave: &str) -> Result<(), String> {
    let cuenta = limpiar_clave_llavero(clave);
    if cuenta.is_empty() {
        return Ok(());
    }
    let o = Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", SERVICIO, "-a", &cuenta])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_owned())
    }
}

pub fn como_leer(clave: &str) -> String {
    let limpia = limpiar_clave_llavero(clave);
    format!("security find-generic-password -s {SERVICIO} -a '{limpia}' -w")
}

pub fn url_base_permitida(base: &str) -> bool {
    let (resto, solo_local) = if let Some(r) = base.strip_prefix("https://") {
        (r, false)
    } else if let Some(r) = base.strip_prefix("http://") {
        (r, true)
    } else {
        return false;
    };
    if base.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let fin = resto.find(['/', '?', '#']).unwrap_or(resto.len());
    let autoridad = &resto[..fin];
    if autoridad.is_empty() || autoridad.contains('@') || autoridad.contains('\\') || autoridad.contains('%') {
        return false;
    }
    let (host, puerto) = match autoridad.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, Some(p)),
        Some(_) => return false,
        None => (autoridad, None),
    };
    let puerto_ok = puerto.is_none_or(|p| {
        !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| (1..=65_535).contains(&n))
    });
    let host_ok = if solo_local {
        matches!(host, "localhost" | "127.0.0.1")
    } else {
        !host.is_empty() && !host.starts_with('.') && !host.starts_with('-') && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    };
    host_ok && puerto_ok
}

pub fn http(base: &str, ruta: &str, metodo: &str, cuerpo: Option<&Value>, secreto: Option<&str>, cabecera: Option<&str>, tipo: Option<&str>) -> Result<Value, String> {
    if !url_base_permitida(base) {
        return Err("La URL debe ser https (o localhost).".into());
    }
    if metodo.is_empty() || !metodo.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err("Método HTTP inválido.".into());
    }
    if [base, ruta, cabecera.unwrap_or("")].iter().any(|s| s.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))) {
        return Err("Parámetros HTTP con caracteres de control inválidos.".into());
    }
    let esc = |x: &str| x.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t");
    let url_limpia = format!("{}/{}", base.trim_end_matches('/'), ruta.trim_start_matches('/'))
        .replace('\\', "%5C")
        .replace('"', "%22");
    let metodo_limpio = metodo.to_ascii_uppercase();
    let mut conf = format!("url = \"{}\"\nrequest = \"{}\"\nsilent\nshow-error\nmax-time = 30\nwrite-out = \"\\n%{{http_code}}\"\n", esc(&url_limpia), metodo_limpio);
    if let Some(clave) = secreto {
        let token = secreto_leer(clave);
        let token_raw = token.ok_or("Falta el token: guárdalo en los ajustes de la integración.")?;
        let token = token_raw.trim();
        if token.is_empty() || token.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
            return Err("El token de la integración contiene caracteres inválidos.".into());
        }
        let h = match cabecera.filter(|c| !c.is_empty()) {
            Some(c) => format!("{c}: {token}"),
            None => format!("Authorization: Bearer {token}"),
        };
        conf.push_str(&format!("header = \"{}\"\n", esc(&h)));
    }
    if let Some(b) = cuerpo {
        let (ct, txt) = match (tipo, b) {
            (Some(t), Value::String(x)) => (t.to_owned(), x.clone()),
            _ => ("application/json".to_owned(), b.to_string()),
        };
        conf.push_str(&format!("header = \"Content-Type: {}\"\n", esc(&ct)));
        conf.push_str(&format!("data-binary = \"{}\"\n", esc(&txt)));
    }
    let mut h = Command::new("/usr/bin/curl").args(["-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    h.stdin.take().unwrap().write_all(conf.as_bytes()).map_err(|e| e.to_string())?;
    let o = h.wait_with_output().map_err(|e| e.to_string())?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    if !o.status.success() {
        return Err(format!("No se pudo conectar: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let (cuerpo, codigo) = t.rsplit_once('\n').unwrap_or(("", &t));
    let codigo: u16 = codigo.trim().parse().unwrap_or(0);
    let datos = serde_json::from_str::<Value>(cuerpo).unwrap_or_else(|_| Value::String(super::contenido::recortar(cuerpo, 200_000)));
    Ok(json!({ "estado": codigo, "datos": datos }))
}

pub fn importar_cabecera(ruta: &str, clave: &str) -> Result<(), String> {
    let r = sistema::normalizar_ruta(ruta);
    let p = Path::new(&r);
    if !p.starts_with(home()) {
        return Err("Sólo archivos de tu carpeta personal".into());
    }
    let t = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
    let token = t.lines().find_map(|l| {
        let l = l.trim();
        let v = l.strip_prefix("Authorization:").or_else(|| l.strip_prefix("authorization:")).unwrap_or(l).trim();
        let v = v.strip_prefix("Bearer ").unwrap_or(v).trim();
        (!v.is_empty()).then(|| v.to_owned())
    });
    secreto_guardar(clave, &token.ok_or("El archivo no tiene un token")?)
}

pub fn mcp_detectar() -> Value {
    let t = std::fs::read_to_string(home().join(".claude.json")).unwrap_or_default();
    let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
    let mut out = Vec::new();
    if let Some(m) = v["mcpServers"].as_object() {
        for (n, s) in m {
            out.push(json!({
                "nombre": n, "command": s["command"], "args": s["args"], "url": s["url"], "tipo": s["type"],
                "env": s["env"].as_object().map(|e| e.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()
            }));
        }
    }
    Value::Array(out)
}

pub fn mcp_spec(spec: &Value) -> Result<Value, String> {
    if spec["nativo"] == "teams" {
        return teams::servidor(spec["escritura"] == true);
    }
    if let Some(origen) = spec["origen"].as_str().filter(|s| !s.is_empty()) {
        let t = std::fs::read_to_string(home().join(".claude.json")).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
        let s = v["mcpServers"][origen].clone();
        if s.is_null() {
            return Err(format!("No encontré el servidor MCP «{origen}» en ~/.claude.json"));
        }
        return Ok(s);
    }
    Ok(spec.clone())
}

pub fn mcp_llamar(spec: &Value, herramienta: Option<&str>, argumentos: &Value) -> Result<Value, String> {
    use std::io::{BufRead, BufReader};
    let s = mcp_spec(spec)?;
    let cmd = s["command"].as_str().ok_or("El servidor MCP no tiene comando (los remotos por URL aún no se soportan aquí)")?;
    let args: Vec<String> = s["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let mut c = Command::new(sistema::normalizar_ruta(cmd));
    c.args(&args).current_dir(home()).env_clear().envs(sistema::entorno());
    if let Some(e) = s["env"].as_object() {
        for (k, v) in e {
            if let Some(v) = v.as_str() {
                c.env(k, v);
            }
        }
    }
    let mut h = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("No arrancó el servidor MCP: {e}"))?;
    let mut entrada = h.stdin.take().unwrap();
    let salida = h.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for l in BufReader::new(salida).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let esperar = |id: u64, seg: u64| -> Result<Value, String> {
        let fin = std::time::Instant::now() + Duration::from_secs(seg);
        loop {
            let resta = fin.saturating_duration_since(std::time::Instant::now());
            let v = rx.recv_timeout(resta).map_err(|_| "El servidor MCP no respondió a tiempo".to_string())?;
            if v["id"].as_u64() == Some(id) {
                if !v["error"].is_null() {
                    return Err(v["error"]["message"].as_str().unwrap_or("error MCP").to_owned());
                }
                return Ok(v["result"].clone());
            }
        }
    };
    let mut enviar = |v: Value| writeln!(entrada, "{v}").map_err(|e| e.to_string());
    enviar(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "indeev-code", "version": env!("CARGO_PKG_VERSION") } } }))?;
    let r = esperar(1, 30).and_then(|_| {
        enviar(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        match herramienta {
            None => {
                enviar(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))?;
                esperar(2, 30)
            }
            Some(t) => {
                enviar(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": t, "arguments": argumentos } }))?;
                let mut resultado = esperar(2, 120)?;
                if spec["nativo"] == "teams" && t == "auth_status" {
                    teams::orientar_inicio(&mut resultado);
                }
                Ok(resultado)
            }
        }
    });
    let _ = h.kill();
    let _ = h.wait();
    r
}

#[derive(serde::Deserialize)]
pub struct Doc {
    pub id: String,
    pub texto: String,

    pub version: String,
}

fn embed(url: &str, modelo: &str, textos: &[String]) -> Result<Vec<Vec<f32>>, String> {
    let cuerpo = json!({ "model": modelo, "input": textos, "truncate": true }).to_string();
    let mut h = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "120", "-H", "Content-Type: application/json", "--data-binary", "@-", &format!("{}/api/embed", url.trim_end_matches('/'))])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    h.stdin.take().unwrap().write_all(cuerpo.as_bytes()).map_err(|e| e.to_string())?;
    let o = h.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err("Ollama no responde: ¿está abierto?".into());
    }
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| "Respuesta inválida de Ollama".to_string())?;
    if let Some(e) = v["error"].as_str() {
        return Err(format!("Ollama: {e}"));
    }
    Ok(v["embeddings"]
        .as_array()
        .ok_or("Ollama no devolvió vectores")?
        .iter()
        .map(|e| e.as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()).unwrap_or_default())
        .collect())
}

fn coseno(a: &[f32], b: &[f32]) -> f32 {
    let (mut d, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        d += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 { 0.0 } else { d / (na.sqrt() * nb.sqrt()) }
}

pub fn buscar_semantico(consulta: &str, docs: Vec<Doc>, modelo: &str, url: &str) -> Result<Vec<(String, f32)>, String> {
    static LOCK_VEC: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let ruta = sistema::soporte().join("vectores.json");
    let mut cache: Value = {
        let _g = LOCK_VEC.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        std::fs::read_to_string(&ruta).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
    };
    if cache["modelo"].as_str() != Some(modelo) {
        cache = json!({ "modelo": modelo, "items": {} });
    }
    let faltan: Vec<&Doc> = docs.iter().filter(|d| cache["items"][&d.id]["v"].as_str() != Some(d.version.as_str())).collect();
    for lote in faltan.chunks(48) {
        let textos: Vec<String> = lote.iter().map(|d| super::contenido::recortar(&d.texto, 2000)).collect();
        let vs = embed(url, modelo, &textos)?;
        for (d, v) in lote.iter().zip(vs) {
            cache["items"][&d.id] = json!({ "v": d.version, "e": v });
        }
    }
    if !faltan.is_empty() {
        let _g = LOCK_VEC.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        if let Ok(bytes) = serde_json::to_vec(&cache) {
            let _ = sistema::escribir_atomico(&ruta, &bytes);
        }
    }
    let q = embed(url, modelo, &[consulta.to_owned()])?.pop().unwrap_or_default();
    let mut r: Vec<(String, f32)> = docs
        .iter()
        .filter_map(|d| {
            let e: Vec<f32> = cache["items"][&d.id]["e"].as_array()?.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
            Some((d.id.clone(), coseno(&q, &e)))
        })
        .collect();
    r.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Ok(r)
}

pub fn apps_para(ruta: &str) -> Vec<String> {
    let ext = Path::new(ruta).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut c: Vec<&str> = vec!["Visual Studio Code", "Cursor", "Zed", "Sublime Text", "Xcode", "TextEdit", "BBEdit", "Nova"];
    match ext.as_str() {
        "html" | "htm" | "svg" => c.splice(0..0, ["Safari", "Google Chrome", "Arc", "Firefox", "Brave Browser"]).for_each(drop),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "pdf" => c = vec!["Preview", "Pixelmator Pro", "Affinity Photo 2", "Adobe Photoshop 2025", "Figma", "Safari"],
        "mp4" | "mov" | "m4v" | "webm" | "mp3" | "m4a" | "wav" => c = vec!["QuickTime Player", "IINA", "VLC", "Music", "Final Cut Pro"],
        "md" | "markdown" => c.splice(0..0, ["Typora", "Obsidian", "MarkText"]).for_each(drop),
        _ => {}
    }
    let dirs = [PathBuf::from("/Applications"), PathBuf::from("/System/Applications"), home().join("Applications"), PathBuf::from("/Applications/Utilities")];
    c.into_iter().filter(|a| dirs.iter().any(|d| d.join(format!("{a}.app")).exists())).map(str::to_owned).collect()
}

pub fn abrir_con(ruta: &str, app: &str) -> Result<(), String> {
    let r = sistema::normalizar_ruta(ruta);
    let st = Command::new("/usr/bin/open").args(["-a", app, &r]).status().map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err(format!("No se pudo abrir con {app}")) }
}

static LOCK_VAULT_IDX: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

fn ruta_vault_indice() -> PathBuf {
    sistema::soporte().join("vault_indice.json")
}

fn vault_indice_leer() -> serde_json::Map<String, Value> {
    std::fs::read_to_string(ruta_vault_indice())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("items").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

fn vault_indice_registrar(nombre: &str, campos: &Value, longitud: usize) {
    let _g = LOCK_VAULT_IDX.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
    let mut items = vault_indice_leer();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    items.insert(
        nombre.to_owned(),
        json!({
            "nombre": nombre,
            "tipo": campos["tipo"].as_str().unwrap_or("secreto"),
            "entorno": campos["entorno"].as_str().unwrap_or("local"),
            "nota": campos["nota"].as_str().unwrap_or(""),
            "longitud": longitud,
            "destino": "llavero_nativo",
            "actualizado": ts,
        }),
    );
    if let Ok(bytes) = serde_json::to_vec_pretty(&json!({ "items": items })) {
        let _ = sistema::escribir_atomico(&ruta_vault_indice(), &bytes);
    }
}

fn vault_indice_ficha(nombre: &str) -> Option<Value> {
    let _g = LOCK_VAULT_IDX.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
    vault_indice_leer().remove(nombre)
}

fn vault_indice_eliminar(nombre: &str) {
    let _g = LOCK_VAULT_IDX.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
    let mut items = vault_indice_leer();
    if items.remove(nombre).is_some() {
        if let Ok(bytes) = serde_json::to_vec_pretty(&json!({ "items": items })) {
            let _ = sistema::escribir_atomico(&ruta_vault_indice(), &bytes);
        }
    }
}

pub fn secreto_capturado(campos: Value) -> Result<Value, String> {
    let nombre = limpiar_clave_llavero(campos["nombre"].as_str().unwrap_or("").trim());
    let valor = campos["valor"].as_str().unwrap_or("").to_owned();
    if nombre.is_empty() || valor.is_empty() {
        return Err("Faltan el nombre o el valor".into());
    }
    let lon = valor.chars().count();
    secreto_guardar(&format!("vault:{nombre}"), &valor)?;
    vault_indice_registrar(&nombre, &campos, lon);
    Ok(json!({
        "guardado": true,
        "nombre": nombre,
        "destino": "Vault nativo (Llavero de macOS · indeev-code)",
        "longitud": lon,
        "tipo": campos["tipo"],
        "entorno": campos["entorno"],
    }))
}

pub fn secretos_nombres() -> Vec<String> {
    let mut nombres: Vec<String> = {
        let _g = LOCK_VAULT_IDX.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
        vault_indice_leer().keys().cloned().collect()
    };
    nombres.sort();
    nombres.dedup();
    nombres
}

pub fn vault_operar(accion: &str, nombre: Option<&str>) -> Result<Value, String> {
    let exigir = || nombre.map(str::trim).filter(|s| !s.is_empty()).ok_or("Falta el nombre del secreto");
    match accion {
        "estado" | "listar" => {
            let nombres = secretos_nombres();
            Ok(json!({
                "disponible": true,
                "inicializado": true,
                "motor": "llavero_nativo",
                "total": nombres.len(),
                "secretos": nombres,
                "nombres": nombres,
            }))
        }
        "info" => {
            let nom = exigir()?;
            if let Some(ficha) = vault_indice_ficha(nom) {
                return Ok(json!({ "nombre": nom, "ficha": ficha }));
            }
            if secreto_hay(&format!("vault:{nom}")) || secreto_hay(&format!("cred:{nom}")) {
                return Ok(json!({
                    "nombre": nom,
                    "ficha": { "nombre": nom, "destino": "Llavero de macOS (indeev-code)" }
                }));
            }
            Err("No encontré metadatos para ese secreto.".into())
        }
        "copiar" => {
            let nom = exigir()?;
            let val = secreto_leer(&format!("vault:{nom}"))
                .or_else(|| secreto_leer(&format!("cred:{nom}")))
                .ok_or("No encontré ese secreto en el Llavero")?;
            let mut pb = Command::new("/usr/bin/pbcopy")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            if let Some(mut si) = pb.stdin.take() {
                si.write_all(val.as_bytes()).map_err(|e| e.to_string())?;
            }
            let _ = pb.wait();
            Ok(json!({ "copiado": true, "nombre": nom, "longitud": val.chars().count() }))
        }
        "init" => {
            let _g = LOCK_VAULT_IDX.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap();
            if !ruta_vault_indice().is_file() {
                let _ = sistema::escribir_atomico(&ruta_vault_indice(), br#"{"items":{}}"#);
            }
            Ok(json!({ "ok": true }))
        }
        "borrar" => {
            let nom = exigir()?;
            let _ = secreto_borrar(&format!("vault:{nom}"));
            let _ = secreto_borrar(&format!("cred:{nom}"));
            vault_indice_eliminar(nom);
            Ok(json!({ "borrado": true, "nombre": nom }))
        }
        _ => Err(format!("Acción de vault desconocida: {accion}")),
    }
}

fn ruta_conversaciones() -> std::path::PathBuf {
    sistema::soporte().join("conversaciones.json")
}

fn asegurar_dir_diarios(d: &Path) -> Result<(), String> {
    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn ruta_diario(id: &str) -> Result<std::path::PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Identificador de conversación inválido".into());
    }
    let d = sistema::soporte().join("diarios");
    asegurar_dir_diarios(&d)?;
    Ok(d.join(format!("{id}.jsonl")))
}

fn clave_diario(id: &str) -> Result<super::auth::ClaveDiario, String> {
    match super::auth::global() {
        Some(a) => a.clave_diario(id),
        None => Ok(super::auth::ClaveDiario::texto_claro(id)),
    }
}

pub fn conversaciones_leer() -> Value {
    conversaciones_verificadas().unwrap_or_else(|_| json!({}))
}

pub fn conversaciones_verificadas() -> Result<Value, String> {
    let ruta = ruta_conversaciones();
    let datos = match super::auth::global() {
        Some(a) => a.reposo_leer_json(&ruta, "conversaciones.json")?,
        None => match std::fs::read(&ruta) {
            Ok(bytes) => Some(serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string())?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        },
    }.unwrap_or_else(|| json!({}));
    if !datos.is_object() || super::auth::es_sobre_json(&datos) || datos.get("convs").is_some_and(|c| !c.is_object()) {
        return Err("No se pudo verificar el registro de conversaciones".into());
    }
    Ok(datos)
}

static LOCK_CONV: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

fn lock_conversaciones()->std::sync::MutexGuard<'static,()> {
    LOCK_CONV.get_or_init(||std::sync::Mutex::new(())).lock().unwrap_or_else(|e|e.into_inner())
}

pub fn conversaciones_guardar(datos: &Value) -> Result<(), String> {
    let _g=lock_conversaciones();
    let base = sistema::soporte();
    sistema::asegurar_base_estado(&base)?;
    let _archivo = sistema::cerrojo_estado(&base, "conversaciones.lock")?;
    let previas = conversaciones_verificadas()?;
    let mut datos = datos.clone();
    if let Some(convs) = datos.get_mut("convs").and_then(Value::as_object_mut) {
        for (id, conv) in convs.iter_mut().filter(|(_, c)| c.is_object()) {
            let previa = &previas["convs"][id.as_str()];
            super::cobertura_mcp::conservar_nombre(previa, conv, "titulo");
            if previa["esRamaFork"] == true && previa["renombradoMs"].is_u64()
                && previa["renombradoMs"] == conv["renombradoMs"]
            {
                conv["titulo"] = previa["titulo"].clone();
            }
        }
        let nombres: Vec<_> = convs.iter().filter_map(|(id, conv)| {
            if conv["esRamaFork"] != true || !conv["renombradoMs"].is_u64() { return None; }
            Some((id.clone(), conv["padreConvId"].as_str()?.to_owned(), conv["titulo"].as_str()?.to_owned()))
        }).collect();
        for (id, padre, nombre) in nombres {
            sincronizar_nombre_rama(convs, &padre, &id, &nombre);
        }
    }
    conversaciones_escribir(&datos)
}

pub(super) fn importar_historiales(
    lotes: Vec<(String, Value, Vec<Value>)>,
    solo_nuevas: bool,
) -> Result<(usize, Vec<(String, String)>), String> {
    let _g = lock_conversaciones();
    let base = sistema::soporte();
    sistema::asegurar_base_estado(&base)?;
    let _archivo = sistema::cerrojo_estado(&base, "conversaciones.lock")?;
    let mut datos = conversaciones_verificadas()?;
    if datos.get("convs").is_none() {
        datos["convs"] = json!({});
    }
    let convs = datos["convs"].as_object_mut().ok_or("Registro de conversaciones inválido")?;
    let nativas: std::collections::HashSet<String> = convs.values()
        .filter_map(|c| c["sesiones"]["gemini"]["id"].as_str().map(str::to_owned))
        .collect();
    let mut altas = 0;
    let mut pendientes = Vec::new();
    for (id, meta, diario) in lotes {
        if let Some(actual) = convs.get(&id) {
            if !solo_nuevas && meta["activo"] == "gemini" {
                let nativa = actual["sesiones"]["gemini"]["id"].as_str().unwrap_or(&id).to_owned();
                pendientes.push((id, nativa));
            }
            continue;
        }
        if nativas.contains(&id) || ruta_diario(&id)?.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        diario_agregar_lote(&id, &diario, None, false, true)?;
        convs.insert(id, meta);
        altas += 1;
    }
    if altas > 0 {
        conversaciones_escribir(&datos)?;
    }
    Ok((altas, pendientes))
}

pub(super) fn conversaciones_renombrar(
    base: &std::path::Path, id: &str, nombre: &str, claves: super::cobertura_mcp::Claves<'_>,
) -> Result<u64, String> {
    let _g = lock_conversaciones();
    let _archivo = sistema::cerrojo_estado(base, "conversaciones.lock")?;
    let mut datos = claves.leer_conversaciones(base)?;
    let convs = datos.get_mut("convs").and_then(Value::as_object_mut)
        .ok_or("Conversación guardada no encontrada.")?;
    let ficha = convs.get_mut(id).filter(|v| v.is_object())
        .ok_or("Conversación guardada no encontrada.")?;
    let ts = super::cobertura_mcp::cambiar_nombre(ficha, "titulo", nombre);
    if ficha["esRamaFork"] == true {
        if let Some(padre) = ficha["padreConvId"].as_str().map(str::to_owned) {
            sincronizar_nombre_rama(convs, &padre, id, nombre);
        }
    }
    claves.escribir_conversaciones(base, &datos)?;
    Ok(ts)
}

fn sincronizar_nombre_rama(convs: &mut serde_json::Map<String, Value>, padre: &str, id: &str, nombre: &str) {
    let Some(ficha) = convs.get_mut(padre) else { return };
    for clave in ["ramas", "ramasCerradas"] {
        if let Some(ramas) = ficha.get_mut(clave).and_then(Value::as_array_mut) {
            for rama in ramas.iter_mut().filter(|r| r["conv"] == id) {
                rama["nombre"] = json!(nombre);
            }
        }
    }
}

pub(super) fn conversaciones_agregar(conv:&Value)->Result<(),String> {
    let id=conv["id"].as_str().ok_or("Falta identidad de conversación")?;
    let _g=lock_conversaciones();
    let base = sistema::soporte();
    sistema::asegurar_base_estado(&base)?;
    let _archivo = sistema::cerrojo_estado(&base, "conversaciones.lock")?;
    let mut datos=conversaciones_verificadas()?;
    if !datos["convs"].is_object(){datos["convs"]=json!({});}
    if datos["convs"][id].is_null(){datos["convs"][id]=conv.clone();conversaciones_escribir(&datos)?;}
    Ok(())
}

fn conversaciones_escribir(datos:&Value)->Result<(),String> {
    let ruta = ruta_conversaciones();
    match super::auth::global() {
        Some(a) => a.reposo_escribir_json(&ruta, "conversaciones.json", datos),
        None => {
            let bytes = serde_json::to_vec_pretty(datos).map_err(|e| e.to_string())?;
            sistema::escribir_privado_0600(&ruta, &bytes)
        }
    }
}

static LOCK_DIARIO: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> = std::sync::OnceLock::new();

fn lock_diarios() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, u64>> {
    LOCK_DIARIO
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn leer_lineas_diario(ruta: &Path, id: &str, clave: &super::auth::ClaveDiario) -> Result<Vec<Value>, String> {
    leer_diario_verificado(ruta, id, clave, false).map(|(filas, _)| filas)
}

const AVISO_COLA: &str = "La última fila del diario quedó cortada en UTF-8. Sólo se muestran las filas completas. No se puede guardar hasta recuperar el archivo.";

fn leer_diario_verificado(
    ruta: &Path, id: &str, clave: &super::auth::ClaveDiario, permitir_prefijo: bool,
) -> Result<(Vec<Value>, bool), String> {
    leer_una_vez(ruta, id, clave, permitir_prefijo, |_, _| {})
}

type LecturaFisica = Result<(Vec<Value>, bool), String>;

fn leer_para_vista(ruta: &Path, id: &str, clave: &super::auth::ClaveDiario) -> LecturaFisica {
    #[cfg(any(test, feature = "lectura-sombra"))]
    if !id.ends_with("-contexto-flujos") && lectura_sombra::activa() {
        return leer_una_vez(ruta, id, clave, true, |bytes, resultado| {
            lectura_sombra::observar(id, clave, bytes, resultado);
        });
    }
    leer_diario_verificado(ruta, id, clave, true)
}

fn leer_una_vez(
    ruta: &Path, id: &str, clave: &super::auth::ClaveDiario, permitir_prefijo: bool,
    observar: impl FnOnce(Result<&[u8], &std::io::Error>, &LecturaFisica),
) -> LecturaFisica {
    let lectura = std::fs::read(ruta);
    let resultado = match &lectura {
        Ok(bytes) => decodificar_diario(ruta, id, clave, permitir_prefijo, bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), false)),
        Err(e) => Err(e.to_string()),
    };
    observar(lectura.as_deref(), &resultado);
    resultado
}

fn decodificar_diario(
    ruta: &Path, id: &str, clave: &super::auth::ClaveDiario, permitir_prefijo: bool, bytes: &[u8],
) -> LecturaFisica {
    let (t, cortada) = match std::str::from_utf8(bytes) {
        Ok(t) => (t, false),
        Err(e) if permitir_prefijo && e.error_len().is_none() => {
            let prefijo = &bytes[..e.valid_up_to()];
            let fin = prefijo.iter().rposition(|&b| b == b'\n').ok_or(AVISO_COLA)?;
            (std::str::from_utf8(&prefijo[..=fin]).map_err(|e| e.to_string())?, true)
        }
        Err(e) => return Err(e.to_string()),
    };
    let mut out = Vec::new();
    let mut adulteradas = 0usize;
    let mut en_claro = 0usize;
    for l in t.lines() {
        match clave.descifrar_linea(l) {
            Ok(Some(v)) => {
                if clave.alerta_texto_claro() && !super::auth::ClaveDiario::es_linea_cifrada(l) {
                    en_claro += 1;
                }
                out.push(v)
            }
            Ok(None) => {}
            Err(e) if e.starts_with("AUTH_LOCKED") => return Err(e),
            Err(_) => adulteradas += 1,
        }
    }
    if en_claro > 0 {
        super::bitacora::seguridad(
            "warn",
            "reposo",
            "texto_claro_inesperado_en_diario_protegido",
            "extras",
            "leido",
            json!({ "convId": id, "lineas": en_claro }),
        );
    }
    if adulteradas > 0 {
        let resguardo = resguardar_diario_forense(ruta, bytes);
        super::bitacora::seguridad(
            "crit",
            "reposo",
            "diario_lineas_adulteradas",
            "extras",
            "descartadas",
            json!({
                "convId": id,
                "lineas": adulteradas,
                "resguardo": resguardo.as_ref().map(|p| p.to_string_lossy().into_owned()),
            }),
        );
    }
    if cortada && out.is_empty() { return Err(AVISO_COLA.into()); }
    Ok((out, cortada))
}

fn resguardar_diario_forense(ruta: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let dir = ruta.parent()?;
    let stem = ruta.file_stem()?.to_string_lossy().into_owned();
    let prefijo = format!("{stem}.corrupt-");
    if let Some(e) = std::fs::read_dir(dir).ok()?.flatten().find(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.starts_with(&prefijo) && n.ends_with(".jsonl.bak") && std::fs::read(e.path()).map(|b| b == bytes).unwrap_or(false)
    }) {
        return Some(e.path());
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let destino = dir.join(format!("{prefijo}{ts}.jsonl.bak"));
    sistema::escribir_privado_0600(&destino, bytes).ok()?;
    Some(destino)
}

fn resguardar_diario_si_adulterado(ruta: &Path, id: &str, clave: &super::auth::ClaveDiario) -> Result<(), String> {
    let t = match std::fs::read_to_string(ruta) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let mut adulteradas = 0usize;
    for l in t.lines() {
        match clave.descifrar_linea(l) {
            Err(e) if e.starts_with("AUTH_LOCKED") => return Err(e),
            Err(_) => adulteradas += 1,
            Ok(_) => {}
        }
    }
    if adulteradas > 0 {
        let resguardo = resguardar_diario_forense(ruta, t.as_bytes());
        super::bitacora::seguridad(
            "crit",
            "reposo",
            "diario_adulterado_antes_de_reemplazar",
            "extras",
            if resguardo.is_some() { "resguardo_forense" } else { "resguardo_fallido" },
            json!({
                "convId": id,
                "lineas": adulteradas,
                "resguardo": resguardo.as_ref().map(|p| p.to_string_lossy().into_owned()),
            }),
        );
        if resguardo.is_none() {
            return Err("No se pudo resguardar el diario adulterado; no se sobrescribe para conservar evidencia".into());
        }
    }
    Ok(())
}

fn leer_ultimo_seq_disco(ruta: &Path, clave: &super::auth::ClaveDiario) -> u64 {
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(ruta) else { return 0 };
    let tam = f.metadata().map(|m| m.len()).unwrap_or(0);
    if tam == 0 {
        return 0;
    }
    let cola_bytes = tam.min(64 * 1024);
    if f.seek(SeekFrom::End(-(cola_bytes as i64))).is_ok() {
        let mut buf = Vec::with_capacity(cola_bytes as usize);
        if f.read_to_end(&mut buf).is_ok() {
            let txt = String::from_utf8_lossy(&buf);
            if let Some(seq) = txt
                .lines()
                .rev()
                .find_map(|l| clave.descifrar_linea(l).ok().flatten()?.get("seq")?.as_u64())
            {
                return seq;
            }
        }
    }
    let _ = f.seek(SeekFrom::Start(0));
    BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.trim().is_empty())
        .count() as u64
}

fn abrir_diario_append(ruta: &Path) -> Result<std::fs::File, String> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(ruta).map_err(|e| e.to_string())
}

pub fn diario_agregar(id: &str, lineas: &[Value]) -> Result<Value, String> {
    diario_agregar_con_identidad(id,lineas,None)
}

pub(super) fn diario_agregar_con_identidad(id:&str,lineas:&[Value],identidad:Option<(&str,&str)>)->Result<Value,String> {
    anexar_diario(id, lineas, identidad, None, false, false, None)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RespaldoRol {
    flujo: String,
    rol: String,
    chat_id: String,
    cwd: String,
    proveedor: String,
}

impl RespaldoRol {
    pub(crate) fn clave(&self, sesion: &str) -> Result<String, String> {
        use sha2::{Digest, Sha256};
        let identidad = [self.flujo.as_str(), &self.rol, &self.chat_id, &self.cwd, &self.proveedor, sesion];
        if !cfg!(feature = "entrega-durable") || identidad.iter().any(|s| s.trim().is_empty()) {
            return Err("Falta identidad del respaldo de rol".into());
        }
        let bytes = serde_json::to_vec(&identidad).map_err(|e| e.to_string())?;
        Ok(format!("respaldo-rol-{}", hex::encode(Sha256::digest(bytes))))
    }

    pub(crate) fn agregar(&self, sesion: &str, lineas: &[Value], lote: Option<&str>, reintento: bool) -> Result<Value, String> {
        let id = self.clave(sesion)?;
        if lote.is_none() || lineas.iter().any(|f| f.get("chatId").is_some() && f["chatId"] != self.chat_id) {
            return Err("El lote del rol no pertenece a este chat".into());
        }
        validar_lote_diario(lineas, lote, reintento)?;
        anexar_diario(&id, lineas, None, lote, reintento, false, Some(&self.flujo))
    }
}

fn validar_lote_diario(lineas: &[Value], lote: Option<&str>, reintento: bool) -> Result<(), String> {
    if lote.is_some_and(|s| s.len() != 36 || !s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        || (reintento && lote.is_none()) || (lote.is_some() && lineas.is_empty())
        || lineas.iter().any(|l| !l.is_object() || l.get("loteDiario").is_some() || l.get("cantidadLote").is_some() || l.get("recuperadoNativo").is_some())
    {
        return Err("Lote de diario inválido".into());
    }
    Ok(())
}

pub fn diario_agregar_lote(id: &str, lineas: &[Value], lote: Option<&str>, reintento: bool, inicial: bool) -> Result<Value, String> {
    validar_lote_diario(lineas, lote, reintento)?;
    let resultado = anexar_diario(id, lineas, None, lote, reintento, inicial, None)?;
    #[cfg(feature = "entrega-durable")]
    if lote.is_some() && lineas.iter().any(|l| l["envioId"].is_string()) {
        if diario_conciliar_anexos(id, Some(lineas)).is_err() {
            #[cfg(not(test))]
            reintentar_conciliaciones();
        }
    }
    Ok(resultado)
}

#[cfg(feature = "entrega-durable")]
pub(crate) fn diario_conciliar_anexos(id: &str, lote: Option<&[Value]>) -> Result<(), String> {
    let pruebas = {
        let _guard = lock_diarios();
        anexos::pruebas(&ruta_diario(id)?, id, &clave_diario(id)?, false, lote)?
    };
    anexos::notificar(pruebas)
}

fn confirmar_archivo(f: &std::fs::File, ruta: &Path) -> Result<(), String> {
    f.sync_all().map_err(|e| e.to_string())?;
    if let Some(dir) = ruta.parent() {
        std::fs::File::open(dir).and_then(|d| d.sync_all()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn anexar_diario(id: &str, lineas: &[Value], identidad: Option<(&str, &str)>, lote: Option<&str>, reintento: bool, inicial: bool, _flujo: Option<&str>) -> Result<Value, String> {
    let mut cache_seq = lock_diarios();
    anexar_bajo_cerrojo(&mut cache_seq, id, lineas, identidad, lote, reintento, inicial, _flujo)
}

fn anexar_bajo_cerrojo(cache_seq: &mut std::collections::HashMap<String, u64>, id: &str, lineas: &[Value], identidad: Option<(&str, &str)>, lote: Option<&str>, reintento: bool, inicial: bool, _flujo: Option<&str>) -> Result<Value, String> {
    #[cfg(feature = "entrega-durable")]
    if let Some(flujo) = _flujo {
        respaldos_rol::registrar(flujo, id)?;
    }
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;
    if let Some((campo,valor))=identidad {
        if leer_lineas_diario(&ruta,id,&clave)?.iter().any(|l|l[campo]==valor) {
            return Ok(json!({"duplicado":true}));
        }
    }

    if let Some(token) = lote.filter(|_| reintento) {
        let previas = leer_lineas_diario(&ruta, id, &clave)?;
        if let Some(i) = previas.iter().position(|l| l["loteDiario"] == token) {
            let desde = previas[i]["seq"].as_u64().ok_or("Secuencia ausente")?;

            let cantidad = previas[i].get("cantidadLote");
            if cantidad.is_some_and(|v| v.as_u64() != Some(lineas.len() as u64)) {
                return Err("Cambió la longitud del lote de diario".into());
            }
            for (n, original) in lineas.iter().enumerate() {
                let mut esperada = original.clone();
                esperada["seq"] = json!(desde + n as u64);
                if n == 0 {
                    esperada["loteDiario"] = json!(token);
                    if let Some(v) = cantidad { esperada["cantidadLote"] = v.clone(); }
                }
                #[cfg(feature = "entrega-durable")]
                if esperada.get("adjuntosC12").is_some() {
                    let mut guardada = previas.get(i+n).ok_or("Lote incompleto")?.clone();
                    anexos::abrir(id,&mut guardada)?;
                    anexos::abrir(id,&mut esperada)?;
                    if guardada != esperada { return Err("Cambió el lote".into()); }
                    continue;
                }
                if previas.get(i + n) != Some(&esperada) {
                    return Err("No se pudo confirmar el lote completo del diario".into());
                }
            }
            confirmar_archivo(&abrir_diario_append(&ruta)?, &ruta)?;
            let total = previas.last().and_then(|v| v["seq"].as_u64()).ok_or("Final de diario inválido")?;
            cache_seq.insert(id.to_owned(), total);
            return Ok(json!({ "total": total, "desde": desde }));
        }
    }
    #[cfg(feature = "entrega-durable")]
    if lote.is_some() { anexos::comprobar_ids(&ruta,id,&clave,lineas)?; }
    if inicial && ruta.try_exists().map_err(|e|e.to_string())? && ruta.metadata().map_err(|e| e.to_string())?.len() > 0 {
        return Err("Ya existe un diario. Se conservó el historial anterior.".into());
    }
    let mut f = abrir_diario_append(&ruta)?;
    let inicial = f.metadata().map_err(|e| e.to_string())?.len();
    let mut buf = String::new();
    let mut seq = if inicial == 0 {
        0
    } else {
        use std::io::{Read, Seek, SeekFrom};
        let mut ultimo = [0];
        f.seek(SeekFrom::End(-1)).and_then(|_| f.read_exact(&mut ultimo)).map_err(|e| e.to_string())?;
        if ultimo[0] != b'\n' {
            cache_seq.remove(id);
            let validas = leer_lineas_diario(&ruta, id, &clave)?;
            buf.push('\n');
            validas.last().and_then(|v| v["seq"].as_u64()).unwrap_or(validas.len() as u64)
        } else {
            cache_seq.get(id).copied().unwrap_or_else(|| leer_ultimo_seq_disco(&ruta, &clave))
        }
    };
    let desde = seq + 1;
    for l in lineas {
        seq += 1;
        let mut obj = l.clone();
        #[cfg(feature = "entrega-durable")]
        anexos::sellar(id, &mut obj)?;
        if let Some(token) = lote.filter(|_| seq == desde) {
            obj["loteDiario"] = json!(token);
            obj["cantidadLote"] = json!(lineas.len());
        }
        if let Some(m) = obj.as_object_mut() {
            m.insert("seq".into(), json!(seq));
        }
        buf.push_str(&clave.cifrar_linea(&obj.to_string())?);
        buf.push('\n');
    }
    #[cfg(feature = "entrega-durable")]
    if _flujo.is_none() && lote.is_some() {
        anexos::pendientes::reservar(id, lineas)?;
    }
    if let Err(e) = f.write_all(buf.as_bytes()) {
        cache_seq.remove(id);

        f.set_len(inicial).map_err(|fallo| fallo.to_string())?;
        return Err(e.to_string());
    }
    cache_seq.insert(id.to_owned(), seq);
    if identidad.is_some() || lote.is_some() {
        confirmar_archivo(&f, &ruta)?;
    }
    Ok(json!({ "total": seq, "desde": desde }))
}

pub(crate) fn completar_diario(id: &str, lineas: &[Value], tras: u64) -> Result<Value, String> {
    validar_lote_diario(lineas, None, false)?;
    if tras == 0 || lineas.is_empty() || lineas.iter().any(|m|
        ["chatId", "envioId", "adjuntosC12", "seq"].iter().any(|k| m.get(*k).is_some())) {
        return Err("Complemento histórico inválido".into());
    }
    let mut cache = lock_diarios();
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;
    let mut total = 0;
    for linea in std::fs::read_to_string(&ruta).map_err(|e| e.to_string())?.lines() {
        let fila = clave.descifrar_linea(linea)?.ok_or("Fila incompleta en el diario")?;
        total += 1;
        if fila["seq"] != total || (clave.alerta_texto_claro() && !super::auth::ClaveDiario::es_linea_cifrada(linea)) {
            return Err("Diario incompleto".into());
        }
    }
    if total != tras { return Err("El diario cambió durante la lectura".into()); }
    cache.insert(id.to_owned(), total);
    let r = anexar_bajo_cerrojo(&mut cache, id, lineas, None, None, false, false, None)?;
    confirmar_archivo(&std::fs::File::open(&ruta).map_err(|e| e.to_string())?, &ruta)?;
    Ok(r)
}

fn sesion_agy_ambigua(convs: &serde_json::Map<String, Value>, id: &str, sesion: &str) -> bool {
    sesion.is_empty() || convs.iter().any(|(otro, c)|
        (otro != id && (otro == sesion || c["sesiones"]["gemini"]["id"] == sesion))
        || ["ramas","ramasCerradas"].iter().any(|campo| c[*campo].as_array().into_iter().flatten().any(|r|
            r["conv"] != id && (r["sessionId"] == sesion || r["sesiones"]["gemini"]["id"] == sesion))))
}

fn pedido_agy_coincide(fila: &Value, n: &Value, cursor: usize) -> bool {
    fila["texto"].as_str().is_some_and(|texto| n["texto"] == texto
        || (cursor == 0 && texto.trim_start().starts_with("<indeev_code_harness>")
            && texto.contains("</indeev_code_harness>") && n["texto"] == super::nuevos::limpiar_pedido_agy(texto)))
}

pub(super) fn conciliar_antigravity(
    id: &str, sesion: &str, meta: &Value, nativas: &[Value],
) -> Result<Value, String> {
    let _g = lock_conversaciones();
    let base = sistema::soporte();
    sistema::asegurar_base_estado(&base)?;
    let _archivo = sistema::cerrojo_estado(&base, "conversaciones.lock")?;
    let mut datos = conversaciones_verificadas()?;
    let sin_cambio = |razon: &str| json!({"sincronizado":false,"razon":razon});
    let Some(convs) = datos["convs"].as_object_mut() else { return Ok(sin_cambio("sin_ficha")); };
    if sesion_agy_ambigua(convs, id, sesion) {
        return Ok(sin_cambio("sesion_ambigua"));
    }
    let Some(c) = convs.get_mut(id) else { return Ok(sin_cambio("sin_ficha")); };
    if c["id"] != id || c["sesiones"]["gemini"]["id"] != sesion ||
        c["activo"].as_str().is_some_and(|p| p != "gemini") {
        return Ok(sin_cambio("otra_sesion"));
    }

    let mut cache = lock_diarios();
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;

    let texto = match std::fs::read_to_string(&ruta) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let mut total = 0u64;
    let mut cursor = 0;
    let mut coincide = true;
    let mut mixto = c["tramos"].as_array().is_some_and(|ts|
        ts.iter().any(|t| t["prov"].as_str().is_some_and(|p| p != "gemini")));
    for linea in texto.lines() {
        let fila = clave.descifrar_linea(linea)?.ok_or("Fila incompleta en el diario")?;
        total += 1;
        if fila["seq"] != total || (clave.alerta_texto_claro() && !super::auth::ClaveDiario::es_linea_cifrada(linea)) {
            return Ok(sin_cambio("diario_incompleto"));
        }
        if fila["efimero"] == true || fila["rol"] == "sistema" { continue; }
        if fila["prov"].as_str().is_some_and(|p| p != "gemini") {
            mixto = true;
            cursor = 0;
            coincide = true;
            continue;
        }
        coincide &= nativas.get(cursor).is_some_and(|n| n["rol"] == fila["rol"] &&
            match fila["rol"].as_str() {
                Some("usuario") => pedido_agy_coincide(&fila, n, cursor),
                Some("asistente") => fila["texto"].is_string() && fila["texto"] == n["texto"],
                Some("herramienta") => fila["id"].as_str().is_some_and(|v| !v.is_empty()) && fila["id"] == n["id"],
                _ => false,
            });
        cursor += 1;
    }
    if !coincide || (mixto && (cursor == 0 || c["activo"] != "gemini")) || cursor > nativas.len() {
        return Ok(sin_cambio("historial_divergente"));
    }
    let nuevas = &nativas[cursor..];

    if c["sesiones"]["gemini"]["hastaSeq"].as_u64().unwrap_or(0) > total + nuevas.len() as u64 {
        return Ok(sin_cambio("transcripcion_incompleta"));
    }
    if !nuevas.is_empty() {
        cache.insert(id.to_owned(), total);
        let r = anexar_bajo_cerrojo(&mut cache, id, nuevas, None, None, false, false, None)?;
        total = r["total"].as_u64().ok_or("Falta el acuse del diario")?;
        confirmar_archivo(&std::fs::File::open(&ruta).map_err(|e| e.to_string())?, &ruta)?;
    }
    drop(cache);
    let mut guardar = false;
    for campo in ["titulo", "primero"] {
        let v = c[campo].as_str().unwrap_or("");
        if (v.is_empty() || v.contains("<indeev_code_harness>") || (campo == "titulo" && v == "Chat nuevo"))
            && meta[campo].as_str().is_some_and(|s| !s.is_empty()) {
            c[campo] = meta[campo].clone();
            guardar = true;
        }
    }
    let vinculo = &mut c["sesiones"]["gemini"];
    if !nuevas.is_empty() || vinculo["hastaSeq"].as_u64().unwrap_or(0) < total {
        vinculo["hastaSeq"] = json!(total);
        if meta["ultimo"].as_str().is_some_and(|s| !s.is_empty()) { c["ultimo"] = meta["ultimo"].clone(); }
        if meta["modificado"].as_i64() > c["modificado"].as_i64() { c["modificado"] = meta["modificado"].clone(); }
        guardar = true;
    }
    let resultado = json!({"sincronizado": !nuevas.is_empty(), "total": total, "titulo": c["titulo"],
        "transcripcionParcial":meta["transcripcionParcial"] == true});
    if guardar { conversaciones_escribir(&datos)?; }
    Ok(resultado)
}

pub fn diario_reemplazar(id: &str, lineas: &[Value]) -> Result<Value, String> {
    let mut cache_seq = lock_diarios();
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;
    resguardar_diario_si_adulterado(&ruta, id, &clave)?;
    #[cfg(feature = "entrega-durable")]
    anexos::conservar(&ruta,id,&clave,lineas)?;
    let mut buf = String::new();
    let mut seq = 0u64;
    for l in lineas {
        seq += 1;
        let mut obj = l.clone();
        #[cfg(feature = "entrega-durable")]
        anexos::sellar(id, &mut obj)?;
        if let Some(m) = obj.as_object_mut() {
            m.insert("seq".into(), json!(seq));
        }
        buf.push_str(&clave.cifrar_linea(&obj.to_string())?);
        buf.push('\n');
    }
    sistema::escribir_privado_0600(&ruta, buf.as_bytes())?;
    cache_seq.insert(id.to_owned(), seq);
    Ok(json!({ "total": seq, "desde": 1 }))
}

fn numerar_si_falta(v: Vec<Value>) -> Vec<Value> {
    v.into_iter()
        .enumerate()
        .map(|(i, mut o)| {
            if o.get("seq").is_none() {
                if let Some(m) = o.as_object_mut() {
                    m.insert("seq".into(), json!(i + 1));
                }
            }
            o
        })
        .collect()
}

fn rescatar_transcripcion_antigravity(id: &str) -> Vec<Value> {
    if id.is_empty()
        || id.len() > 128
        || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Vec::new();
    }
    let logs_dir = sistema::home()
        .join(".gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs");
    let ruta = {
        let full = logs_dir.join("transcript_full.jsonl");
        if full.is_file() {
            full
        } else {
            let comp = logs_dir.join("transcript.jsonl");
            if comp.is_file() {
                comp
            } else {
                return Vec::new();
            }
        }
    };
    let Ok(md) = std::fs::metadata(&ruta) else { return Vec::new() };
    let max_bytes: u64 = 6 * 1024 * 1024;
    let raw = if md.len() <= max_bytes {
        std::fs::read_to_string(&ruta).unwrap_or_default()
    } else {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut f) = std::fs::File::open(&ruta) else { return Vec::new() };
        let _ = f.seek(SeekFrom::End(-(max_bytes as i64)));
        let mut buf = Vec::new();
        let _ = f.read_to_end(&mut buf);
        let s = String::from_utf8_lossy(&buf).into_owned();
        s.split_once('\n').map(|(_, rest)| rest.to_owned()).unwrap_or(s)
    };

    let mut items: Vec<Value> = Vec::new();
    let mut pendientes_herr: std::collections::VecDeque<usize> = std::collections::VecDeque::new();

    for linea in raw.lines() {
        let l = linea.trim();
        if l.is_empty() {
            continue;
        }
        let Ok(o) = serde_json::from_str::<Value>(l) else { continue };
        let src = o["source"].as_str().unwrap_or("");
        let tipo = o["type"].as_str().unwrap_or("");
        let ts = o["created_at"].clone();
        match (src, tipo) {
            ("USER_EXPLICIT", "USER_INPUT") => {
                pendientes_herr.clear();
                let crudo = o["content"].as_str().unwrap_or("");
                let extraido = if let Some(i0) = crudo.find("<USER_REQUEST>") {
                    let resto = &crudo[i0 + "<USER_REQUEST>".len()..];
                    resto
                        .find("</USER_REQUEST>")
                        .map(|i1| &resto[..i1])
                        .unwrap_or(resto)
                } else {
                    crudo
                }
                .trim();
                if !extraido.is_empty() {
                    items.push(json!({
                        "rol": "usuario",
                        "texto": extraido,
                        "prov": "gemini",
                        "ts": ts,
                    }));
                }
            }
            ("MODEL", "PLANNER_RESPONSE") => {
                let step = o["step_index"].as_u64().unwrap_or(items.len() as u64);
                let modelo = o["model"].as_str().filter(|m| !m.is_empty());
                if let Some(tcs) = o["tool_calls"].as_array() {
                    for (idx, tc) in tcs.iter().enumerate() {
                        let nombre = tc["name"].as_str().unwrap_or("tool");
                        let idx_it = items.len();
                        items.push(json!({
                            "rol": "herramienta",
                            "id": format!("agy_{step}_{idx}"),
                            "nombre": nombre,
                            "entrada": tc["args"],
                            "resultado": "",
                            "error": false,
                            "prov": "gemini",
                            "ts": ts,
                        }));
                        pendientes_herr.push_back(idx_it);
                    }
                }
                let txt = o["content"].as_str().unwrap_or("").trim();
                if !txt.is_empty() {
                    items.push(json!({
                        "rol": "asistente",
                        "texto": txt,
                        "prov": "gemini",
                        "modelo": modelo,
                        "ts": ts,
                    }));
                }
            }
            ("MODEL", "GENERIC") => {
                if let Some(idx_it) = pendientes_herr.pop_front() {
                    let res = o["content"].as_str().unwrap_or("");
                    let rec = if res.len() > 16_000 {
                        let mut end = 16_000;
                        while !res.is_char_boundary(end) {
                            end -= 1;
                        }
                        format!("{}\n…(recortado)", &res[..end])
                    } else {
                        res.to_owned()
                    };
                    items[idx_it]["resultado"] = json!(rec);
                }
            }
            _ => {}
        }
    }
    items
}

pub fn diario_leer(id: &str, max: usize) -> Result<Vec<Value>, String> {
    ultimas_del_diario(id, max, |ruta, id, clave| {
        leer_diario_verificado(ruta, id, clave, !id.ends_with("-contexto-flujos"))
    })
}

fn ultimas_del_diario(
    id: &str, max: usize,
    leer: impl FnOnce(&Path, &str, &super::auth::ClaveDiario) -> LecturaFisica,
) -> Result<Vec<Value>, String> {
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;

    let (leidas, cortada) = leer(&ruta, id, &clave)?;
    Ok(ultimas(id, max, leidas.len(), leidas, cortada))
}

fn ultimas(id: &str, max: usize, total: usize, mut leidas: Vec<Value>, cortada: bool) -> Vec<Value> {
    if leidas.is_empty() && total == 0 {
        leidas = rescatar_transcripcion_antigravity(id);
    }
    let v = numerar_si_falta(leidas);
    let n = total.max(v.len());
    let salto = v.len().saturating_sub(max);
    let mut out: Vec<Value> = v.into_iter().skip(salto).collect();
    if n > max {
        out.insert(0, json!({ "rol": "sistema", "efimero": true, "texto": format!("Conversación larga: se cargaron sus últimos {max} mensajes de {n}.") }));
    }
    if cortada {
        out.push(json!({"rol":"sistema","efimero":true,"mal":true,"colaIncompleta":true,"texto":AVISO_COLA}));
    }
    out
}

struct Tramo {
    corte: Option<String>,
    filas: Vec<Value>,
    total: usize,
    cortada: bool,
}

fn leer_tramo(id: &str, chat: Option<&str>, desde: Option<usize>, max: usize, consulta: bool) -> Result<Tramo, String> {
    let ruta = ruta_diario(id)?;
    let clave = clave_diario(id)?;
    #[cfg(all(unix, any(test, feature = "lectura-selectiva")))]
    if let Some(chat) = chat.filter(|c| !c.is_empty() && !id.ends_with("-contexto-flujos")) {
        if !lectura_sombra::activa() {
            return lectura_selectiva::leer(&ruta, id, &clave, chat, desde, max, consulta);
        }
    }
    #[cfg(not(all(unix, any(test, feature = "lectura-selectiva"))))]
    let _ = (chat, desde, max, consulta);
    let (filas, cortada) = leer_para_vista(&ruta, id, &clave)?;
    Ok(Tramo { total: filas.len(), filas, cortada, corte: None })
}

pub fn diario_visible(id: &str, max: usize) -> Result<Vec<Value>, String> {
    diario_visible_para(id, max, None)
}

pub fn diario_visible_para(id: &str, max: usize, chat: Option<&str>) -> Result<Vec<Value>, String> {
    let mut corte = None;
    let mut diario = if id.ends_with("-contexto-flujos") {
        diario_leer(id, max)?
    } else {
        let t = leer_tramo(id, chat, None, max, false)?;
        if t.total > max {
            corte = t.corte.map(|marca| (marca, t.total - max));
        }
        ultimas(id, max, t.total, t.filas, t.cortada)
    };
    if diario.last().is_some_and(|m| m["colaIncompleta"] == true && m["efimero"] == true) {
        return Ok(diario);
    }
    let mut extras = historial::recuperar(id, &diario, chat);
    if extras.is_empty() {
        if let Some((marca, anteriores)) = corte {
            if confirmar_lectura(id, chat, true)? {
                diario[0]["corteLectura"] = json!(marca);
                diario[0]["anteriores"] = json!(anteriores);
            }
        }
        return Ok(diario);
    }
    confirmar_lectura(id, chat, false)?;
    let mut salida = Vec::with_capacity(diario.len());
    for m in diario {
        let otras = m["seq"].as_u64().and_then(|s| extras.remove(&s));
        salida.push(m);
        if let Some(ms) = otras { salida.extend(ms); }
    }
    Ok(salida)
}

fn confirmar_lectura(id: &str, chat: Option<&str>, consulta: bool) -> Result<bool, String> {
    #[cfg(all(unix, any(test, feature = "lectura-selectiva")))]
    if let Some(chat) = chat.filter(|c| !c.is_empty()) {
        return lectura_selectiva::acreditar(id, chat, consulta);
    }
    let _ = (id, chat, consulta);
    Ok(false)
}

pub fn diario_consultar(id: &str, desde: Option<usize>, limite: usize, buscar: Option<&str>) -> Result<Value, String> {
    diario_consultar_para(id, desde, limite, buscar, None, None)
}

pub fn diario_consultar_para(id: &str, desde: Option<usize>, limite: usize, buscar: Option<&str>, chat: Option<&str>, solicitado: Option<&str>) -> Result<Value, String> {
    let q = buscar.unwrap_or("").trim().to_lowercase();
    let lim = limite.clamp(1, 200);
    if !q.is_empty() { confirmar_lectura(id, chat, true)?; }
    let Tramo { filas, total, cortada, corte } = leer_tramo(id, chat.filter(|_| q.is_empty()), desde, lim + 1, true)?;
    if solicitado.is_some_and(|s| s != "nuevo" && Some(s) != corte.as_deref()) {
        return Err("Cambió el historial. Vuelve a consultar desde un corte nuevo.".into());
    }
    let todas = numerar_si_falta(filas);
    let mut extras = if cortada { Default::default() } else { historial::recuperar(id, &todas, chat) };
    let confirmado = confirmar_lectura(id, chat, true)?;
    if corte.is_some() && (!extras.is_empty() || !confirmado) {
        return Err("Cambió la información de la conversación. Vuelve a consultar.".into());
    }
    let filtradas: Vec<Value> = todas
        .into_iter()
        .map(|mut o| {
            if let Some(mut ms) = o["seq"].as_u64().and_then(|s| extras.remove(&s)) {
                ms.retain(|m| q.is_empty() || m["texto"].as_str().is_some_and(|s| s.to_lowercase().contains(&q)));
                if !ms.is_empty() { o["recuperadosDespues"] = Value::Array(ms); }
            }
            o
        })
        .filter(|o| {
            let s = o["seq"].as_u64().unwrap_or(0) as usize;
            if let Some(d) = desde {
                if s < d {
                    return false;
                }
            }
            if !q.is_empty() {
                let txt = format!(
                    "{} {} {}",
                    o["texto"].as_str().unwrap_or(""),
                    o["nombre"].as_str().unwrap_or(""),
                    o["resultado"].as_str().unwrap_or("")
                )
                .to_lowercase();
                if !txt.contains(&q) && !o["recuperadosDespues"].is_array() {
                    return false;
                }
            }
            true
        })
        .collect();
    let hay_mas = filtradas.len() > lim;
    let pagina: Vec<Value> = if desde.is_some() || !q.is_empty() {
        filtradas.into_iter().take(lim).collect()
    } else {
        let n = filtradas.len();
        filtradas.into_iter().skip(n.saturating_sub(lim)).collect()
    };
    let siguiente = if hay_mas {
        pagina.last().and_then(|o| o["seq"].as_u64()).map(|s| s + 1)
    } else {
        None
    };
    let mut respuesta = json!({ "id": id, "total": total, "devueltos": pagina.len(), "siguienteDesde": siguiente, "mensajes": pagina });
    if solicitado.is_some() {
        if let Some(marca) = corte { respuesta["corte"] = json!(marca); }
    }
    if cortada {
        respuesta["colaIncompleta"] = json!(true);
        respuesta["aviso"] = json!(AVISO_COLA);
    }
    Ok(respuesta)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumenCompactacionDiarios {
    pub diarios_procesados: usize,
    pub diarios_cifrados_aead: usize,
    pub diarios_con_error: usize,
    pub lineas_antes: usize,
    pub lineas_despues: usize,
    pub bytes_antes: u64,
    pub bytes_despues: u64,
    pub bytes_ahorrados: u64,
}

fn deduplicar_entradas(entradas: Vec<Value>) -> Vec<Value> {
    use std::collections::HashMap;
    let mut ultimo_por_seq: HashMap<u64, usize> = HashMap::new();
    for (i, v) in entradas.iter().enumerate() {
        if let Some(s) = v.get("seq").and_then(Value::as_u64) {
            ultimo_por_seq.insert(s, i);
        }
    }
    let sin_seq = |v: &Value| -> String {
        let mut c = v.clone();
        if let Some(m) = c.as_object_mut() {
            m.remove("seq");
        }
        c.to_string()
    };
    let mut out: Vec<Value> = Vec::with_capacity(entradas.len());
    let mut previo: Option<String> = None;
    for (i, v) in entradas.into_iter().enumerate() {
        if let Some(s) = v.get("seq").and_then(Value::as_u64) {
            if ultimo_por_seq.get(&s) != Some(&i) {
                continue;
            }
        }
        let firma = sin_seq(&v);
        if previo.as_deref() == Some(firma.as_str()) {
            continue;
        }
        previo = Some(firma);
        out.push(v);
    }
    out
}

fn compactar_un_diario(
    ruta: &Path,
    clave: &super::auth::ClaveDiario,
    res: &mut ResumenCompactacionDiarios,
) -> Result<(), String> {
    let original = std::fs::read_to_string(ruta).map_err(|e| e.to_string())?;
    let bytes_antes = original.len() as u64;
    let mut entradas = Vec::new();
    let mut lineas_antes = 0usize;
    for l in original.lines() {
        if l.trim().is_empty() {
            continue;
        }
        lineas_antes += 1;

        if let Some(v) = clave.descifrar_linea(l)? {
            entradas.push(v);
        }
    }
    let finales = deduplicar_entradas(entradas);
    let mut buf = String::with_capacity(original.len());
    for e in &finales {
        let linea = e.to_string();
        buf.push_str(&clave.cifrar_linea(&linea)?);
        buf.push('\n');
    }
    sistema::escribir_privado_0600(ruta, buf.as_bytes())?;
    res.diarios_procesados += 1;
    if clave.cifra() {
        res.diarios_cifrados_aead += 1;
    }
    res.lineas_antes += lineas_antes;
    res.lineas_despues += finales.len();
    res.bytes_antes += bytes_antes;
    res.bytes_despues += buf.len() as u64;
    Ok(())
}

pub fn compactar_diarios_en_dir(dir: &Path, auth: &super::auth::MotorAuth) -> Result<ResumenCompactacionDiarios, String> {
    let mut cache = lock_diarios();
    let mut res = ResumenCompactacionDiarios::default();
    if !dir.is_dir() {
        return Ok(res);
    }
    asegurar_dir_diarios(dir)?;
    let mut rutas: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl") && p.is_file())
        .collect();
    rutas.sort();
    for ruta in rutas {
        let Some(id) = ruta.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue };
        let clave = auth.clave_diario(&id)?;
        if let Err(e) = compactar_un_diario(&ruta, &clave, &mut res) {
            if e.starts_with("AUTH_LOCKED") {
                return Err(e);
            }
            res.diarios_con_error += 1;
            super::bitacora::seguridad("error", "reposo", "compactacion_diario_rechazada", "extras", "sin_cambios", json!({ "convId": id, "error": e }));
        }
        cache.remove(&id);
    }
    res.bytes_ahorrados = res.bytes_antes.saturating_sub(res.bytes_despues);
    super::bitacora::orquestacion(
        "info",
        "reposo",
        "diarios_compactados",
        None,
        None,
        None,
        serde_json::to_value(&res).unwrap_or_default(),
    );
    Ok(res)
}

pub fn compactar_diarios_en_disco(auth: &super::auth::MotorAuth) -> Result<ResumenCompactacionDiarios, String> {
    compactar_diarios_en_dir(&auth.dir_base().join("diarios"), auth)
}

pub fn exportar_diarios_claro(origen: &Path, destino: &Path) -> Result<usize, String> {
    let _g = lock_diarios();
    asegurar_dir_diarios(destino)?;
    let mut n = 0usize;
    let Ok(rd) = std::fs::read_dir(origen) else { return Ok(0) };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue };
        let clave = clave_diario(&id)?;
        let lineas = leer_lineas_diario(&p, &id, &clave)?;
        let mut buf = String::new();
        for v in lineas {
            buf.push_str(&v.to_string());
            buf.push('\n');
        }
        sistema::escribir_privado_0600(&destino.join(format!("{id}.jsonl")), buf.as_bytes())?;
        n += 1;
    }
    Ok(n)
}

#[cfg(feature = "entrega-durable")]
pub(crate) fn comprobar_retiro(id: &str, conservar: Option<&str>) -> Result<(), String> {
    let _cache = lock_diarios();
    let ruta = ruta_diario(id)?;
    if ruta.try_exists().map_err(|e| e.to_string())? {
        anexos::para_retiro(&ruta, id, conservar)?;
    } else if conservar.is_some() {
        return Err("El diario ya no está disponible.".into());
    }
    Ok(())
}

pub fn diario_papelera_confirmada(id: &str, conservar: Option<&str>) -> Result<(), String> {
    let mut cache = lock_diarios();
    let ruta = ruta_diario(id)?;
    if !ruta.try_exists().map_err(|e| e.to_string())? {
        if conservar.is_some() { return Err("El diario ya no está disponible.".into()); }
        cache.remove(id);
        return Ok(());
    }
    #[cfg(not(feature = "entrega-durable"))]
    if conservar.is_some() { return Err("Resguardo no disponible en esta versión.".into()); }
    #[cfg(feature = "entrega-durable")]
    let pruebas = anexos::para_retiro(&ruta, id, conservar)?;
    #[cfg(feature = "entrega-durable")]
    let retiro = anexos::preparar_retiro(&pruebas)?;
    if let Err(e) = sistema::enviar_a_papelera(&ruta) {
        #[cfg(feature = "entrega-durable")]
        if let Some(p) = retiro { let _ = std::fs::remove_file(p); }
        return Err(e);
    }
    cache.remove(id);
    drop(cache);
    #[cfg(feature = "entrega-durable")]
    if let Some(p) = retiro {
        if anexos::notificar(pruebas).is_ok() { let _ = std::fs::remove_file(p); }
    }
    Ok(())
}

pub fn diarios_ramas_de_conv(conv_id: &str) -> Vec<Value> {
    let limpio: String = conv_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if limpio.is_empty() {
        return Vec::new();
    }
    let pref24: String = limpio.chars().take(24).collect();
    let pref8: String = limpio.chars().take(8).collect();
    let patron_largo = format!("rama-{pref24}-");

    let permitir_pref8 = !limpio.starts_with("conv-") && pref8.len() == 8;
    let patron_corto = format!("rama-{pref8}-");

    let dir = sistema::soporte().join("diarios");
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(id_conv) = fname.strip_suffix(".jsonl") else { continue };
        let resto = if let Some(r) = id_conv.strip_prefix(&patron_largo) {
            r
        } else if permitir_pref8 {
            let Some(r) = id_conv.strip_prefix(&patron_corto) else { continue };
            r
        } else {
            continue;
        };
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let indice = resto
            .split('-')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1);
        let total_lineas = std::fs::File::open(&p)
            .ok()
            .map(|f| {
                use std::io::{BufRead, BufReader};
                BufReader::new(f).lines().count()
            })
            .unwrap_or(0);
        let lineas = diario_leer(id_conv, 20).unwrap_or_default();
        if lineas.is_empty() {
            continue;
        }
        let prov = lineas
            .iter()
            .rev()
            .find_map(|l| l["prov"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "claude".into());
        let modelo = lineas
            .iter()
            .rev()
            .find_map(|l| l["modelo"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let primer_txt = lineas
            .iter()
            .find_map(|l| l["texto"].as_str())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(56)
            .collect::<String>();
        out.push(json!({
            "conv": id_conv,
            "indice": indice,
            "titulo": primer_txt,
            "resumen": primer_txt,
            "mensajes": total_lineas.max(lineas.len()),
            "proveedor": prov,
            "modelo": modelo,
            "modificado_ms": mtime_ms,
            "bytes": meta.len(),
        }));
    }
    out.sort_by(|a, b| {
        b["modificado_ms"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["modificado_ms"].as_u64().unwrap_or(0))
    });
    out
}

pub const ARCHIVO_COLAS_MENSAJES: &str = "colas_mensajes.json";

pub const MAX_BYTES_COLAS_MENSAJES: usize = 2 * 1024 * 1024;

fn validar_colas_mensajes(colas: &Value) -> Result<(), String> {
    if !(colas.is_object() || colas.is_array()) {
        return Err("Las colas de mensajes deben ser un objeto o un arreglo JSON.".into());
    }
    let n = serde_json::to_vec(colas).map_err(|e| e.to_string())?.len();
    if n > MAX_BYTES_COLAS_MENSAJES {
        return Err(format!("Colas de mensajes demasiado grandes ({n} bytes > {MAX_BYTES_COLAS_MENSAJES})."));
    }
    Ok(())
}

pub fn colas_mensajes_leer(auth: &super::auth::MotorAuth) -> Result<Value, String> {
    if auth.esta_bloqueada() {
        return Err("AUTH_LOCKED: La bóveda está bloqueada; las colas de mensajes permanecen cifradas.".into());
    }
    let ruta = auth.dir_base().join(ARCHIVO_COLAS_MENSAJES);
    match auth.reposo_leer_json(&ruta, ARCHIVO_COLAS_MENSAJES)? {
        Some(v) if v.is_object() || v.is_array() => Ok(v),
        Some(_) => Err("colas_mensajes.json con forma inválida (se esperaba objeto o arreglo).".into()),
        None => Ok(json!({})),
    }
}

pub fn colas_mensajes_guardar(auth: &super::auth::MotorAuth, colas: &Value) -> Result<(), String> {
    if auth.esta_bloqueada() {
        return Err("AUTH_LOCKED: La bóveda está bloqueada; no se guardan colas de mensajes.".into());
    }
    validar_colas_mensajes(colas)?;
    let ruta = auth.dir_base().join(ARCHIVO_COLAS_MENSAJES);
    auth.reposo_escribir_json(&ruta, ARCHIVO_COLAS_MENSAJES, colas)
}
