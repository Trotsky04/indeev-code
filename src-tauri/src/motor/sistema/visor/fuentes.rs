//! Fuentes opcionales del visor, sin dar red a la página.

use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use regex::Regex;
use sha2::{Digest, Sha256};

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)<link\s+[^<>]*?\bhref\s*=\s*["'](https://fonts\.googleapis\.com/css2\?[^"'<>]+)["'][^<>]*>"#
).unwrap()
});
const MAX_CSS: usize = 8 * 1024 * 1024;

fn normalizar(link: &str) -> Option<String> {
    let url = link.replace("&amp;", "&");
    let query = url.strip_prefix("https://fonts.googleapis.com/css2?")?;
    if query.len() > 2048 || !query.starts_with("family=") {
        return None;
    }
    for par in query.split('&') {
        if let Some(v) = par.strip_prefix("family=") {
            if v.is_empty()
                || !v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+:;,._@-".contains(&b))
            {
                return None;
            }
        } else if !matches!(
            par,
            "display=swap"
                | "display=block"
                | "display=fallback"
                | "display=optional"
                | "display=auto"
        ) {
            return None;
        }
    }
    Some(url)
}

pub(super) fn enlaces(html: &str) -> Vec<String> {
    let mut urls = Vec::new();
    for m in LINK.captures_iter(html) {
        if let Some(url) = normalizar(&m[1]) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls
}

fn cache(url: &str) -> PathBuf {
    soporte()
        .join("visor-fuentes")
        .join(format!("{}.css", hex::encode(Sha256::digest(url))))
}

pub(super) fn aplicar(bytes: Vec<u8>, urls: &[String]) -> Vec<u8> {
    let Ok(texto) = std::str::from_utf8(&bytes) else {
        return bytes;
    };

    static PRECONEXION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<link\s+[^<>]*\bhref\s*=\s*["']https://fonts\.(?:googleapis|gstatic)\.com/?["'][^<>]*>"#).unwrap()
    });
    let texto = PRECONEXION.replace_all(texto, "");
    let mut total = 0;
    LINK.replace_all(&texto, |m: &regex::Captures<'_>| {
        let Some(url) = normalizar(&m[1]).filter(|u| urls.contains(u)) else {
            return m[0].to_owned();
        };
        let css = fs::read_to_string(cache(&url)).ok();
        if let Some(css) = css.filter(|s| !s.contains('<') && total + s.len() <= MAX_CSS) {
            total += css.len();
            format!("<style>{css}</style>")
        } else {
            String::new()
        }
    })
    .into_owned()
    .into_bytes()
}

fn obtener(url: &str, limite: usize) -> Result<Vec<u8>, String> {
    let salida = Command::new("/usr/bin/curl").args([
        "-q","--silent","--fail","--proto","=https","--max-time","10","--max-filesize",&limite.to_string(),
        "--user-agent","Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Version/18.0 Safari/605.1.15",
        "--url",url
    ]).stdin(std::process::Stdio::null()).output().map_err(|_|"No se pudo solicitar la fuente")?;
    if !salida.status.success() || salida.stdout.len() > limite {
        return Err("No se pudo descargar la fuente. Comprueba la conexión y el tamaño.".into());
    }
    Ok(salida.stdout)
}

fn convertir(
    css: &str,
    mut descargar: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    static CARA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@font-face\s*\{([^{}]+)\}").unwrap());
    static ARCHIVO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^url\((https://fonts\.gstatic\.com/s/[a-zA-Z0-9_/-]+\.woff2)\)\s*format\(['"]woff2['"]\)$"#).unwrap()
    });
    let mut salida = String::new();
    let mut datos = HashMap::new();
    for cara in CARA.captures_iter(css) {
        let mut reglas = String::new();
        let mut remoto = None;
        for par in cara[1].split(';') {
            let Some((k, v)) = par.split_once(':') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            if k == "src" {
                remoto = ARCHIVO.captures(v).map(|c| c[1].to_owned());
            } else if matches!(
                k,
                "font-family" | "font-weight" | "font-display" | "font-style" | "unicode-range"
            ) && v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" '-_+,?".contains(&b))
            {
                reglas.push_str(&format!("{k}:{v};"));
            }
        }
        let Some(url) = remoto else { continue };
        if !reglas.contains("font-family:") {
            continue;
        }
        if !datos.contains_key(&url) {
            let bytes = descargar(&url)?;
            if !bytes.starts_with(b"wOF2") {
                return Err("El archivo recibido no es WOFF2".into());
            }
            datos.insert(url.clone(), STANDARD.encode(bytes));
        }
        salida.push_str(&format!(
            "@font-face{{{reglas}src:url(data:font/woff2;base64,{}) format('woff2')}}",
            datos[&url]
        ));
        if salida.len() > MAX_CSS {
            return Err("Las fuentes superan el espacio de la vista".into());
        }
    }
    if salida.is_empty() {
        return Err("La respuesta no incluía fuentes WOFF2 compatibles".into());
    }
    Ok(salida)
}

pub(super) fn estado(v: &Vista, guardar: bool) -> Result<Value, String> {
    let mut pendientes = Vec::new();
    let inicio = std::time::Instant::now();
    let vigente = || {
        if inicio.elapsed() > Duration::from_secs(50) || autorizacion(&v.id).is_none() {
            Err("Se canceló la descarga de fuentes".to_string())
        } else {
            Ok(())
        }
    };
    for url in &v.fuentes {
        let archivo = cache(url);
        if archivo.is_file() {
            continue;
        }
        if !guardar {
            pendientes.push(url);
            continue;
        }
        vigente()?;
        let css =
            String::from_utf8(obtener(url, 256 * 1024)?).map_err(|_| "Hoja de fuentes inválida")?;
        let local = convertir(&css, |u| {
            vigente()?;
            obtener(u, 2 * 1024 * 1024)
        })?;
        vigente()?;
        static ESCRITURA: Mutex<()> = Mutex::new(());
        let _guard = ESCRITURA.lock().map_err(|_| "Caché no disponible")?;
        let directorio = archivo.parent().ok_or("Caché no disponible")?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(directorio)
            .map_err(|_| "No se pudo crear la caché")?;
        let ocupado: u64 = fs::read_dir(directorio)
            .map_err(|_| "No se pudo medir la caché")?
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum();
        if ocupado + local.len() as u64 > 32 * 1024 * 1024 {
            return Err("Caché de fuentes llena".into());
        }
        escribir_privado_0600(&archivo, local.as_bytes())?;
    }
    Ok(json!({"pendientes":pendientes}))
}
