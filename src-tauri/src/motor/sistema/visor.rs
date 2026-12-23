//! Autorización por apertura del visor de archivos.

use super::*;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

mod fuentes;

static VISTAS: Mutex<VecDeque<Arc<Vista>>> = Mutex::new(VecDeque::new());

pub(super) struct Vista {
    id: String,
    entrada: PathBuf,
    carpeta: Option<PathBuf>,
    vecinos: HashSet<PathBuf>,
    fuentes: Vec<String>,
}

impl Vista {
    pub(super) fn permite(&self, ruta: &Path) -> bool {
        ruta == self.entrada
            || self
                .carpeta
                .as_ref()
                .is_some_and(|dir| ruta.starts_with(dir))
            || self.vecinos.contains(ruta)
    }

    pub(super) fn con_fuentes(&self, ruta: &Path, bytes: Vec<u8>) -> Vec<u8> {
        if ruta != self.entrada || self.fuentes.is_empty() {
            return bytes;
        }
        fuentes::aplicar(bytes, &self.fuentes)
    }
}

pub(super) fn autorizacion(id: &str) -> Option<Arc<Vista>> {
    VISTAS.lock().ok()?.iter().find(|v| v.id == id).cloned()
}

pub fn navegacion_visor(etiqueta: &str, url: &str) -> bool {
    let Some(id) = etiqueta.strip_prefix("visor-") else {
        return false;
    };
    let Some(v) = autorizacion(id) else {
        return false;
    };
    let entrada = url.split('#').next().unwrap_or_default();
    codificar_url_preview(id, &v.entrada).is_ok_and(|esperada| entrada == esperada)
}

pub fn revocar_visor(url: &str) {
    if let Some(id) = id_visor(url) {
        if let Ok(mut vistas) = VISTAS.lock() {
            vistas.retain(|v| v.id != id);
        }
    }
}

pub fn cerrar_visores() {
    if let Ok(mut vistas) = VISTAS.lock() {
        vistas.clear();
    }
}

fn id_visor(url: &str) -> Option<&str> {
    Some(url.strip_prefix("preview://localhost/")?.split_once('/')?.0)
}

pub fn fuentes_visor(url: &str, guardar: bool) -> Result<Value, String> {
    let vista = id_visor(url)
        .and_then(autorizacion)
        .ok_or("La vista ya se cerró")?;
    fuentes::estado(&vista, guardar)
}

fn recursos_vecinos(dir: &Path, documento: &str) -> HashSet<PathBuf> {
    let mut recursos = HashSet::new();
    if !documento.contains("../") {
        return recursos;
    }
    let Ok((true, top, _)) = correr_git(dir, &["rev-parse", "--show-toplevel"]) else {
        return recursos;
    };
    let Ok(raiz) = fs::canonicalize(top.trim_end()) else {
        return recursos;
    };
    if !dir.starts_with(&raiz) || es_carpeta_amplia_preview(&raiz) || raiz == dir {
        return recursos;
    }
    static LOCAL: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"['"(\s=](\.\./[^"'()<>?#\r\n]+)"#).unwrap());

    static PLANTILLA: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(.+/)\$\{\w+\.(\w+)\}$").unwrap());
    static CAMPO: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(\w+)\s*:\s*['"]([^'"/\\<>?#\r\n]+\.\w+)['"]"#).unwrap()
    });
    let mut carpetas = HashMap::new();
    let mut incluir = |nombre: &str| {
        let Ok(rel) = decodificar_ruta_uri_preview(&format!("/{nombre}")) else {
            return;
        };
        let Some(literal) = rel.strip_prefix("/").ok() else {
            return;
        };

        let mut base = dir;
        let mut resto = literal;
        while let Ok(r) = resto.strip_prefix("..") {
            if base == raiz {
                break;
            }
            base = base.parent().unwrap_or(&raiz);
            resto = r;
        }
        if resto.components().any(|c| {
            !matches!(c, std::path::Component::Normal(_))
                || c.as_os_str().to_string_lossy().starts_with('.')
        }) {
            return;
        }
        let ruta = base.join(resto);
        let mime = mime_preview_de(&ruta);
        if !matches!(
            mime.split('/').next(),
            Some("image" | "audio" | "video" | "font")
        ) && !mime.starts_with("text/css")
        {
            return;
        }
        if let Ok(canon) = fs::canonicalize(&ruta) {
            if canon == ruta
                && !canon.starts_with(dir)
                && canon.starts_with(&raiz)
                && !es_ruta_sensible_preview(&canon)
                && canon.is_file()
            {
                recursos.insert(canon);
            }
        }
    };
    for m in LOCAL.captures_iter(documento) {
        let nombre = m.get(1).unwrap().as_str().trim_end();
        if let Some(t) = PLANTILLA.captures(nombre) {
            let base = t.get(1).unwrap().as_str();
            let previa = carpetas.entry(t.get(2).unwrap().as_str()).or_insert(base);
            if *previa != base {
                *previa = "";
            }
        } else {
            incluir(nombre);
        }
    }
    if !carpetas.is_empty() {
        for m in CAMPO.captures_iter(documento) {
            if let Some(dir) = carpetas.get(&m[1]).filter(|d| !d.is_empty()) {
                incluir(&format!("{dir}{}", &m[2]));
            }
        }
    }
    recursos
}

pub fn vista_previa_autorizar(ruta: &str) -> Result<String, String> {
    let norm = normalizar_ruta(ruta);
    let entrada = fs::canonicalize(&norm).map_err(|_| format!("No existe: {norm}"))?;
    let meta = fs::metadata(&entrada).map_err(|_| format!("No se pudo leer: {norm}"))?;
    if !meta.is_file() || !mime_preview_de(&entrada).starts_with("text/html") {
        return Err("Se requiere un archivo HTML".into());
    }
    if es_ruta_sensible_preview(&entrada) {
        return Err(
            "Por seguridad, este archivo está protegido y no puede abrirse en el visor HTML".into(),
        );
    }
    if meta.len() > MAX_PREVIEW_SIN_RANGO {
        return Err("El archivo supera el tamaño admitido por el visor HTML".into());
    }
    let carpeta = entrada
        .parent()
        .filter(|d| !es_carpeta_amplia_preview(d))
        .map(Path::to_owned);
    let bytes = fs::read(&entrada).map_err(|_| "No se pudo leer el HTML")?;
    let html = String::from_utf8_lossy(&bytes);
    let vecinos = carpeta
        .as_ref()
        .map(|d| recursos_vecinos(d, &html))
        .unwrap_or_default();
    let fuentes = fuentes::enlaces(&html);
    let mut clave = [0u8; 16];
    getrandom::fill(&mut clave).map_err(|_| "No se pudo preparar la vista")?;
    let id = hex::encode(clave);
    let url = codificar_url_preview(&id, &entrada)?;
    let mut vistas = VISTAS.lock().map_err(|_| "Visor no disponible")?;
    if vistas.len() >= MAX_RAICES_PREVIEW {
        vistas.pop_front();
    }
    vistas.push_back(Arc::new(Vista {
        id,
        entrada,
        carpeta,
        vecinos,
        fuentes,
    }));
    Ok(url)
}
