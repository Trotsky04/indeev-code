//! Carpetas, datos propios, entorno del shell y detección de sesiones vivas.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

#[derive(Serialize)]
pub struct Carpeta {
    pub nombre: String,
    pub ruta: String,
}

#[derive(Serialize)]
pub struct Listado {
    pub ruta: String,
    pub padre: Option<String>,
    pub carpetas: Vec<Carpeta>,
}

fn carpeta_visible(nombre: &str) -> bool {
    !nombre.starts_with('.')
        && !matches!(Path::new(nombre).extension().and_then(|x| x.to_str()), Some("app" | "bundle"))
}

pub fn crear_carpeta(padre: &str, nombre: &str) -> Result<Carpeta, String> {
    let nombre = nombre.trim();
    if nombre.is_empty() || nombre.contains('/') || nombre.chars().any(char::is_control) || !carpeta_visible(nombre) {
        return Err("Escribe un nombre de carpeta visible, sin barras ni caracteres de control.".into());
    }
    let padre = Path::new(padre);
    if !padre.is_absolute() {
        return Err("Elige una carpeta de destino.".into());
    }
    let ruta = padre.join(nombre);
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(&ruta).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => "Ya existe un archivo o carpeta con ese nombre.".into(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => "La carpeta de destino ya no está disponible.".into(),
        std::io::ErrorKind::PermissionDenied => "No tienes permiso para crear carpetas en ese destino.".into(),
        _ => format!("No se pudo crear la carpeta: {e}"),
    })?;
    Ok(Carpeta { nombre: nombre.into(), ruta: ruta.to_string_lossy().into_owned() })
}

pub fn listar_carpeta(ruta: &str) -> Result<Listado, String> {
    let p = Path::new(ruta);
    let leer = fs::read_dir(p).map_err(|_| format!("La carpeta no existe: {ruta}"))?;
    let mut carpetas: Vec<Carpeta> = leer
        .flatten()
        .filter_map(|e| {
            let nombre = e.file_name().to_string_lossy().into_owned();
            let ruta = e.path();
            let es_dir = fs::metadata(&ruta).map(|m| m.is_dir()).unwrap_or(false);
            (es_dir && carpeta_visible(&nombre))
                .then(|| Carpeta { nombre, ruta: ruta.to_string_lossy().into_owned() })
        })
        .collect();
    carpetas.sort_by_key(|c| c.nombre.to_lowercase());
    Ok(Listado {
        ruta: ruta.to_owned(),
        padre: p.parent().map(|x| x.to_string_lossy().into_owned()),
        carpetas,
    })
}

pub use super::confinamiento::{killpg_grupo, verificar_firma_cloudflared};

pub use super::git_studio::{
    git_studio_commit, git_studio_crear_pr, git_studio_discard, git_studio_estado, git_studio_push, git_studio_stage,
};

#[cfg(test)]
thread_local! {
    static SOPORTE_AISLADO: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn soporte_proceso_test() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("indeev_soporte_proceso_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&d);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
        }
        fs::canonicalize(&d).unwrap_or(d)
    })
    .clone()
}

#[cfg(test)]
pub struct SoporteAislado {
    pub dir: PathBuf,
    previo: Option<PathBuf>,
}

#[cfg(test)]
impl SoporteAislado {
    pub fn nuevo(etiqueta: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "indeev_soporte_{etiqueta}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("crear soporte aislado");
        let dir = fs::canonicalize(&dir).unwrap_or(dir);
        let previo = SOPORTE_AISLADO.with(|s| s.replace(Some(dir.clone())));
        Self { dir, previo }
    }
}

#[cfg(test)]
impl Drop for SoporteAislado {
    fn drop(&mut self) {
        SOPORTE_AISLADO.with(|s| *s.borrow_mut() = self.previo.take());
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn soporte() -> PathBuf {
    #[cfg(test)]
    if let Some(p) = SOPORTE_AISLADO.with(|s| s.borrow().clone()) {
        return p;
    }
    if let Ok(p) = std::env::var("INDEEV_CODE_SOPORTE") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }

    #[cfg(test)]
    {
        return soporte_proceso_test();
    }
    #[allow(unreachable_code)]
    let nueva = home().join("Library/Application Support/indeev-code");
    if !nueva.exists() {
        for candidata in [
            "Library/Application Support/Gestor de Chats v2",
            "Library/Application Support/Gestor de Chats",
            "Library/Application Support/local.gestor-de-chats.v2",
            "Library/Application Support/local.gestor-de-chats",
        ] {
            let vieja = home().join(candidata);
            if vieja.join("datos.json").is_file() {
                if fs::rename(&vieja, &nueva).is_ok() {
                    break;
                }
            }
        }
    }
    nueva
}

#[cfg(test)]
thread_local! {
    static FALLO_PAPELERA_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn simular_fallo_papelera_test(fallar: bool) {
    FALLO_PAPELERA_TEST.with(|c| c.set(fallar));
}

pub fn enviar_a_papelera(ruta: &Path) -> Result<(), String> {
    #[cfg(test)]
    {
        if FALLO_PAPELERA_TEST.with(|c| c.get()) {
            return Err("No se pudo mover a la Papelera (fallo simulado); no se borró nada.".into());
        }
        let dir = soporte().join("papelera_test");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let nombre = ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "sin_nombre".into());
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        return fs::rename(ruta, dir.join(format!("{ts}_{nombre}")))
            .map_err(|e| format!("No se pudo mover a la Papelera: {e}; no se borró nada."));
    }
    #[allow(unreachable_code)]
    trash::delete(ruta).map_err(|e| format!("No se pudo mover a la Papelera: {e}; no se borró nada."))
}

pub fn es_nuevo_usuario() -> bool {
    !soporte().join("datos.json").exists()
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Datos {
    #[serde(default)]
    pub fijadas: Vec<String>,
    #[serde(default)]
    pub modelo: Option<String>,
    #[serde(default)]
    pub modo: Option<String>,
    #[serde(flatten)]
    pub otros: serde_json::Map<String, serde_json::Value>,
}

pub const MODO_BYPASS: &str = "bypassPermissions";
static BYPASS_EXPIRADO_AL_INICIAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static EXPIRACION_BYPASS: std::sync::Once = std::sync::Once::new();

static MODO_EFIMERO_SESION: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static LOCK_DATOS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn bypass_expirado_al_iniciar() -> bool {
    BYPASS_EXPIRADO_AL_INICIAR.load(std::sync::atomic::Ordering::Relaxed)
}

fn es_modo_bypass(d: &Datos) -> bool {
    d.modo.as_deref() == Some(MODO_BYPASS)
        || d.otros.get("modo").and_then(|v| v.as_str()) == Some(MODO_BYPASS)
}

fn es_autonomo_total(d: &Datos) -> bool {
    d.otros.get("nivelControlDelegado").and_then(|v| v.as_str()) == Some("autonomo_total")
}

fn requiere_degradar_bypass(d: &Datos) -> bool {
    es_modo_bypass(d) && !es_autonomo_total(d)
}

fn preparar_datos_para_disco(d: &Datos, modo_previo_disco: Option<String>) -> (Datos, bool) {
    if !requiere_degradar_bypass(d) {
        return (d.clone(), false);
    }
    let mut limpio = d.clone();
    let previo = modo_previo_disco.filter(|m| m != MODO_BYPASS);
    limpio.modo = Some(previo.unwrap_or_else(|| "default".into()));
    degradar_bypass(&mut limpio);
    (limpio, true)
}

fn degradar_bypass(d: &mut Datos) {
    if d.modo.as_deref() == Some(MODO_BYPASS) {
        d.modo = Some("default".into());
    }
    if d.otros.get("modo").and_then(|v| v.as_str()) == Some(MODO_BYPASS) {
        d.otros.insert("modo".into(), serde_json::Value::String("default".into()));
    }
}

pub fn cargar_datos_disco() -> Datos {
    cargar_datos_disco_en(&soporte()).unwrap_or_default()
}

pub(super) fn cargar_datos_disco_en(base: &Path) -> Option<Datos> {
    fs::read_to_string(base.join("datos.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

fn datos_verificados(base: &Path) -> Result<Datos, String> {
    let ruta = base.join("datos.json");
    if !ruta.try_exists().map_err(|e| e.to_string())? {
        return Ok(Datos::default());
    }
    cargar_datos_disco_en(base).ok_or_else(|| "No se pudieron leer las preferencias. Se conserva el archivo original.".into())
}

struct DocumentoBoveda(Value);

impl<'de> Deserialize<'de> for DocumentoBoveda {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{value::SeqAccessDeserializer, Error, MapAccess, SeqAccess, Visitor};

        struct Raiz;
        impl<'de> Visitor<'de> for Raiz {
            type Value = DocumentoBoveda;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("un objeto o arreglo JSON")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut mapa: A) -> Result<Self::Value, A::Error> {
                let mut campos = serde_json::Map::new();
                while let Some((clave, valor)) = mapa.next_entry::<String, Value>()? {
                    if campos.insert(clave, valor).is_some() {
                        return Err(A::Error::custom("clave duplicada en la raíz JSON"));
                    }
                }
                Ok(DocumentoBoveda(Value::Object(campos)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, secuencia: A) -> Result<Self::Value, A::Error> {
                let elementos = Vec::<Value>::deserialize(SeqAccessDeserializer::new(secuencia))?;
                Ok(DocumentoBoveda(Value::Array(elementos)))
            }
        }

        deserializer.deserialize_any(Raiz)
    }
}

pub(super) fn modo_protegido_para_guardar(base: &Path) -> Result<bool, String> {
    const ERROR: &str = "AUTH_LOCKED: Metadatos de bóveda inválidos, incoherentes o inaccesibles.";
    #[derive(Deserialize)]
    struct ModoDeclarado {
        #[serde(rename = "modoAuth", alias = "modo_auth")]
        modo: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct MetaLegada {
        #[serde(rename = "modo_auth")]
        _modo: String,
    }

    let ruta = base.join("boveda_meta.json");
    let meta_ausente = match fs::read(&ruta) {
        Ok(bytes) => {
            let DocumentoBoveda(Value::Object(_)) =
                serde_json::from_slice::<DocumentoBoveda>(&bytes).map_err(|_| ERROR)?
            else {
                return Err(ERROR.into());
            };

            let declaracion: ModoDeclarado = serde_json::from_slice(&bytes).map_err(|_| ERROR)?;
            let valida = match serde_json::from_slice::<super::auth::BovedaMeta>(&bytes) {
                Ok(meta) => meta.version == 1
                    && matches!(meta.politica_sesion.as_str(), "blindado" | "comodo")
                    && matches!(meta.politica_daemon.as_str(), "continuidad_segura" | "cierre_hermetico"),

                Err(_) => serde_json::from_slice::<MetaLegada>(&bytes).is_ok(),
            };
            match (valida, declaracion.modo.as_str()) {
                (true, "protegido") => return Ok(true),
                (true, "silencioso") => false,
                _ => return Err(ERROR.into()),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !ruta.is_symlink() => true,
        Err(_) => return Err(ERROR.into()),
    };

    let identidad = base.join("identidad_auth.json");
    match fs::read(&identidad) {
        Ok(bytes) if !meta_ausente => {
            let ident: Value = serde_json::from_slice(&bytes).map_err(|_| ERROR)?;
            let ident = ident.as_object().ok_or(ERROR)?;
            let tiene = |campo: &str| ident.get(campo).is_some_and(|slot| !slot.is_null());
            if !tiene("slot_silencioso") && (tiene("slot_clave") || tiene("slot_recuperacion")) {
                return Err(ERROR.into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !identidad.is_symlink() => {}
        _ => return Err(ERROR.into()),
    }

    verificar_almacenes_sin_cifrado(base).map_err(|_| ERROR)?;
    Ok(false)
}

fn verificar_almacenes_sin_cifrado(base: &Path) -> std::io::Result<()> {
    use super::auth::{es_sobre_json, ARCHIVOS_REPOSO_JSON, MARCA_SOBRE_JSON};
    use std::io::{BufReader, Error, ErrorKind};

    let protegido = || Error::new(ErrorKind::InvalidData, "Almacén protegido");
    let sello = base.join("reuniones").join(super::voz::reuniones::SELLO);
    match fs::symlink_metadata(sello) {
        Ok(_) => return Err(protegido()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    for nombre in ARCHIVOS_REPOSO_JSON {
        let ruta = base.join(nombre);
        let archivo = match fs::File::open(&ruta) {
            Ok(archivo) => archivo,
            Err(e) if e.kind() == ErrorKind::NotFound && !ruta.is_symlink() => continue,
            Err(e) => return Err(e),
        };
        let DocumentoBoveda(json) = serde_json::from_reader(BufReader::new(archivo))
            .map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        if es_sobre_json(&json) || json.get(MARCA_SOBRE_JSON).is_some_and(|v| !v.is_boolean()) {
            return Err(protegido());
        }
    }
    Ok(())
}

fn escribir_datos_disco(base: &Path, d: &Datos) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(d).map_err(|e| e.to_string())?;
    escribir_privado_0600(&base.join("datos.json"), &bytes)
}

fn expirar_bypass_persistido_una_vez() {
    #[cfg(test)]
    if SOPORTE_AISLADO.with(|s| s.borrow().is_none()) {
        return;
    }
    if EXPIRACION_BYPASS.is_completed() {
        return;
    }
    let _g = LOCK_DATOS.lock().unwrap_or_else(|e| e.into_inner());
    if EXPIRACION_BYPASS.is_completed() {
        return;
    }
    let base = soporte();
    let archivo = cerrojo_estado(&base, "datos.lock");
    let mut d = cargar_datos_disco_en(&base).unwrap_or_default();
    let legado = requiere_degradar_bypass(&d);
    if legado {
        degradar_bypass(&mut d);

        MODO_EFIMERO_SESION.lock().unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(|| "default".into());
    }
    let persistido = archivo.as_ref().is_ok_and(|_| {
        !legado || (modo_protegido_para_guardar(&base).is_ok() && escribir_datos_disco(&base, &d).is_ok())
    });
    if persistido {
        let mut modo = MODO_EFIMERO_SESION.lock().unwrap_or_else(|e| e.into_inner());
        if modo.as_deref() == Some("default") {
            *modo = None;
        }
        EXPIRACION_BYPASS.call_once(|| {});
    }
    if legado && !BYPASS_EXPIRADO_AL_INICIAR.swap(true, std::sync::atomic::Ordering::Relaxed) {
        super::bitacora::seguridad(
            "warn",
            "permisos",
            "bypass_permissions_expirado_al_iniciar",
            "arranque",
            "degradado_a_default",
            serde_json::json!({ "persistido": persistido, "bypassExpiradoAlIniciar": true }),
        );
    }
}

pub fn cargar_datos() -> Datos {
    expirar_bypass_persistido_una_vez();
    preferencias_de_sesion(cargar_datos_disco())
}

pub fn datos_para_inicio() -> Result<Datos, String> {
    expirar_bypass_persistido_una_vez();
    datos_verificados(&soporte()).map(preferencias_de_sesion)
}

fn preferencias_de_sesion(mut d: Datos) -> Datos {
    if requiere_degradar_bypass(&d) {
        degradar_bypass(&mut d);
    }
    if let Some(m) = MODO_EFIMERO_SESION.lock().unwrap_or_else(|e| e.into_inner()).clone()
        .filter(|modo| modo != "default")
    {
        d.modo = Some(m);
    }
    d
}

pub fn guardar_datos(d: &Datos) -> Result<(), String> {
    expirar_bypass_persistido_una_vez();
    let _g = LOCK_DATOS.lock().unwrap_or_else(|e| e.into_inner());
    let base = soporte();
    asegurar_base_estado(&base)?;
    let _archivo = cerrojo_estado(&base, "datos.lock")?;
    modo_protegido_para_guardar(&base)?;
    let previo = datos_verificados(&base)?;

    for k in ["flujos", "pestanas"] {
        if previo.otros.get(k).and_then(Value::as_array).is_some_and(|a| !a.is_empty())
            && !d.otros.get(k).is_some_and(Value::is_array)
        {
            return Err("Faltan flujos o pestañas en la copia de preferencias. Se conservó la anterior.".into());
        }
    }
    let mut d = d.clone();
    if let Some(flujos) = d.otros.get_mut("flujos").and_then(serde_json::Value::as_array_mut) {
        if let Some(anteriores) = previo.otros.get("flujos").and_then(serde_json::Value::as_array) {
            for flujo in flujos.iter_mut().filter(|f| f["id"].is_string()) {
                if let Some(anterior) = anteriores.iter().find(|a| a["id"] == flujo["id"]) {
                    super::cobertura_mcp::conservar_nombre(anterior, flujo, "nombre");
                }
            }
        }
    }
    if requiere_degradar_bypass(&d) {
        *MODO_EFIMERO_SESION.lock().unwrap_or_else(|e| e.into_inner()) = Some(MODO_BYPASS.into());
        let (limpio, _) = preparar_datos_para_disco(&d, previo.modo);
        return escribir_datos_disco(&base, &limpio);
    }

    *MODO_EFIMERO_SESION.lock().unwrap_or_else(|e| e.into_inner()) = None;
    escribir_datos_disco(&base, &d)
}

pub(super) fn asegurar_base_estado(base: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).recursive(true).create(base).map_err(|e| e.to_string())
}

pub(super) fn cerrojo_estado(base: &Path, nombre: &str) -> Result<fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let archivo = fs::OpenOptions::new().write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(libc::O_NOFOLLOW)
        .open(base.join(nombre)).map_err(|e| e.to_string())?;
    archivo.lock().map_err(|e| e.to_string())?;
    Ok(archivo)
}

pub(super) fn aplicar_nombre_flujo_guardado(base: &Path, def: &mut super::dag_tokio::DefinicionFlujo) {
    if let Some(nombre) = cargar_datos_disco_en(base).and_then(|d| {
        let f = d.otros.get("flujos")?.as_array()?.iter().find(|f| f["id"] == def.id)?;
        f["renombradoMs"].as_u64()?;
        f["nombre"].as_str().map(str::to_owned)
    }) {
        def.nombre = nombre;
    }
}

pub(super) fn renombrar_flujo_guardado(
    base: &Path, id: &str, nombre: &str, actor: &super::daemon::MetaHilo,
) -> Result<u64, String> {
    use serde_json::Value;
    let _g = LOCK_DATOS.lock().unwrap_or_else(|e| e.into_inner());
    let _archivo = cerrojo_estado(base, "datos.lock")?;
    let mut datos = cargar_datos_disco_en(base).ok_or("Preferencias no disponibles.")?;
    let ficha = datos.otros.get_mut("flujos").and_then(Value::as_array_mut)
        .and_then(|flujos| flujos.iter_mut().find(|f| f["id"] == id))
        .filter(|f| id == actor.flujo_id || f["cwd"].as_str().is_some_and(|cwd|
            super::cobertura_mcp::mismo_proyecto(cwd, &actor.cwd)))
        .ok_or("Flujo guardado no visible para este chat.")?;
    modo_protegido_para_guardar(base)?;
    let ts = super::cobertura_mcp::cambiar_nombre(ficha, "nombre", nombre);
    escribir_datos_disco(base, &datos)?;
    Ok(ts)
}

pub fn escribir_atomico(destino: &Path, bytes: &[u8]) -> Result<(), String> {
    static SEQ_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if let Some(dir) = destino.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
    }
    let n = SEQ_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nombre = destino.file_name().and_then(|s| s.to_str()).unwrap_or("archivo");
    let tmp = destino.with_file_name(format!(".{nombre}.{}.{n}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("No se pudo escribir {}: {e}", tmp.display()))?;
    if let Err(e) = fs::rename(&tmp, destino) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("No se pudo actualizar {}: {e}", destino.display()));
    }
    Ok(())
}

pub fn escribir_privado_0600(destino: &Path, bytes: &[u8]) -> Result<(), String> {
    publicar_privado_0600(destino, bytes, true).map(|_| ())
}

pub fn crear_privado_0600(destino: &Path, bytes: &[u8]) -> Result<bool, String> {
    publicar_privado_0600(destino, bytes, false)
}

fn publicar_privado_0600(destino: &Path, bytes: &[u8], reemplazar: bool) -> Result<bool, String> {
    static SEQ_PRIV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if let Some(dir) = destino.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
        #[cfg(unix)]
        if dir.file_name().and_then(|n| n.to_str()) == Some("run") {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    let n = SEQ_PRIV.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nombre = destino.file_name().and_then(|s| s.to_str()).unwrap_or("priv");
    let tmp = destino.with_file_name(format!(".{nombre}.{}.{n}.tmp", std::process::id()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("No se pudo crear {}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("No se pudo escribir {}: {e}", tmp.display())
        })?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, bytes).map_err(|e| format!("No se pudo escribir {}: {e}", tmp.display()))?;
    }
    let resultado = if reemplazar {
        fs::rename(&tmp, destino)
    } else {
        fs::hard_link(&tmp, destino)
    };
    let _ = fs::remove_file(&tmp);
    match resultado {
        Ok(()) => Ok(true),
        Err(e) if !reemplazar && e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("No se pudo actualizar {}: {e}", destino.display())),
    }
}

#[cfg(unix)]
pub fn matar_grupo_proceso(pid: u32, forzar: bool) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if pid <= 1 {
        return;
    }
    let sig = if forzar { 9 } else { 15 };
    unsafe {
        let _ = kill(-(pid as i32), sig);
    }
}

#[cfg(not(unix))]
pub fn matar_grupo_proceso(_pid: u32, _forzar: bool) {}

pub fn carpeta_existente(cwd: &str) -> Result<String, String> {
    let normal = normalizar_ruta(cwd);
    let p = Path::new(&normal);
    if p.is_dir() {
        return Ok(normal);
    }
    let raiz = raiz_proyecto(&normal);
    if raiz != normal && Path::new(&raiz).is_dir() {
        return Ok(raiz);
    }
    let h = home();
    for anc in p.ancestors().skip(1) {
        if anc == h || anc.parent() == Some(h.as_path()) || !anc.starts_with(&h) {
            break;
        }
        if anc.is_dir() {
            return Ok(anc.to_string_lossy().into_owned());
        }
    }
    Err(format!("La carpeta del proyecto ya no existe en disco: {normal}"))
}

pub fn entorno() -> &'static HashMap<String, String> {
    static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut env: HashMap<String, String> = std::env::vars().collect();

        let hijo = Command::new("/bin/zsh")
            .args(["-l", "-i", "-c", "printf '\\0__GC_ENV__\\0'; env -0"])
            .env("GESTOR_DE_CHATS", "1")
            .env("CLAUDE_AUTORESUME_DONE", "1")
            .env_remove("TERM_PROGRAM")
            .env_remove("ITERM_SESSION_ID")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let salida = hijo.ok().and_then(|h| {
            let pid = h.id();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(h.wait_with_output());
            });
            match rx.recv_timeout(Duration::from_secs(8)) {
                Ok(r) => r.ok(),
                Err(_) => {
                    let _ = Command::new("/bin/kill").arg(pid.to_string()).status();
                    None
                }
            }
        });
        let mut ok = false;
        if let Some(o) = salida {
            let txt = String::from_utf8_lossy(&o.stdout);
            if let Some((_, resto)) = txt.split_once("\0__GC_ENV__\0") {
                for par in resto.split('\0') {
                    if let Some((k, v)) = par.split_once('=') {
                        env.insert(k.to_owned(), v.to_owned());
                        ok = true;
                    }
                }
            }
        }
        if !ok {
            env.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());
        }

        let h_path = home();
        let mut candidatos_dir: Vec<String> = vec![
            h_path.join(".local/bin").to_string_lossy().into_owned(),
            h_path.join(".antigravity/antigravity/bin").to_string_lossy().into_owned(),
            "/opt/homebrew/bin".into(),
            "/opt/homebrew/sbin".into(),
            "/usr/local/bin".into(),
            h_path.join(".bun/bin").to_string_lossy().into_owned(),
            h_path.join(".volta/bin").to_string_lossy().into_owned(),
            h_path.join(".cargo/bin").to_string_lossy().into_owned(),
        ];
        if let Ok(rd) = fs::read_dir(h_path.join(".nvm/versions/node")) {
            let mut vers: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("bin")).filter(|p| p.is_dir()).collect();
            vers.sort();
            if let Some(ult) = vers.pop() {
                candidatos_dir.push(ult.to_string_lossy().into_owned());
            }
        }
        let path_actual = env.get("PATH").cloned().unwrap_or_default();
        let mut segmentos: Vec<String> = Vec::new();
        for d in candidatos_dir.into_iter().chain(path_actual.split(':').map(str::to_owned)) {
            if !d.is_empty() && !segmentos.contains(&d) {
                segmentos.push(d);
            }
        }
        for base_sys in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            let s = base_sys.to_owned();
            if !segmentos.contains(&s) {
                segmentos.push(s);
            }
        }
        env.insert("PATH".into(), segmentos.join(":"));

        for k in ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "TERM_PROGRAM", "ITERM_SESSION_ID", "TERM_SESSION_ID"] {
            env.remove(k);
        }
        env
    })
}

pub fn clt_instalado() -> bool {
    static CLT_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CLT_OK.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let ok = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let p = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            !p.is_empty() && Path::new(&p).is_dir()
        })
        .unwrap_or(false);
    if ok {
        CLT_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    ok
}

pub fn fijar_vigilia(activa: bool) -> bool {
    static VIGILIA: OnceLock<std::sync::Mutex<Option<std::process::Child>>> = OnceLock::new();
    let mutex = VIGILIA.get_or_init(|| std::sync::Mutex::new(None));
    let Ok(mut guard) = mutex.lock() else { return false };
    if activa {
        if let Some(ref mut hijo) = *guard {
            if matches!(hijo.try_wait(), Ok(None)) {
                return true;
            }
        }
        *guard = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &std::process::id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok();
        guard.is_some()
    } else {
        if let Some(mut hijo) = guard.take() {
            let _ = hijo.kill();
            let _ = hijo.wait();
        }
        false
    }
}

pub fn ruta_claude() -> Option<PathBuf> {
    let h = home();
    let mut candidatos = vec![
        h.join(".local/bin/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
        h.join(".claude/local/claude"),
    ];
    if let Some(path) = entorno().get("PATH") {
        candidatos.extend(path.split(':').map(|d| Path::new(d).join("claude")));
    }
    candidatos.into_iter().find(|p| p.is_file())
}

pub fn chat_vivo(id: &str, archivo: &str) -> Option<String> {
    if let Ok(o) = Command::new("/usr/bin/pgrep").args(["-f", &format!("claude.*{id}")]).output() {
        if o.status.success() && !o.stdout.is_empty() {
            return Some("Hay un proceso de Claude con este chat abierto".into());
        }
    }
    if let Ok(dir) = fs::read_dir(home().join(".claude/live-sessions")) {
        for e in dir.flatten() {
            let Ok(t) = fs::read_to_string(e.path()) else { continue };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { continue };
            if v["session_id"] == id {
                if let Some(pid) = v["pid"].as_i64() {
                    let vivo = Command::new("/bin/kill").args(["-0", &pid.to_string()]).status();
                    if vivo.map(|s| s.success()).unwrap_or(false) {
                        return Some("Este chat está abierto en una pestaña de iTerm".into());
                    }
                }
            }
        }
    }
    let reciente = fs::metadata(archivo)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|d| d < Duration::from_secs(20))
        .unwrap_or(false);
    reciente.then(|| "Este chat se modificó hace unos segundos; puede estar abierto en otro lado".into())
}

pub fn revelar(ruta: &str) -> Result<(), String> {
    let normal = normalizar_ruta(ruta);
    let destino = if Path::new(&normal).exists() {
        normal
    } else {
        carpeta_existente(&normal)?
    };
    Command::new("/usr/bin/open").args(["-R", &destino]).status().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn elegir_carpeta() -> Option<String> {
    let o = Command::new("/usr/bin/osascript")
        .args(["-e", "POSIX path of (choose folder with prompt \"Elige una carpeta\")"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().trim_end_matches('/').to_owned();
    (o.status.success() && !s.is_empty()).then_some(s)
}

pub fn elegir_archivo() -> Option<String> {
    let o = Command::new("/usr/bin/osascript")
        .args(["-e", "POSIX path of (choose file with prompt \"Selecciona el respaldo (.indeev.tar.gz)\")"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    (o.status.success() && !s.is_empty()).then_some(s)
}

pub fn elegir_audio() -> Option<String> {
    let o = Command::new("/usr/bin/osascript")
        .args(["-e", "POSIX path of (choose file with prompt \"Elige un audio para transcribir\" of type {\"public.audio\", \"public.movie\"})"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_owned();
    (o.status.success() && !s.is_empty()).then_some(s)
}

#[derive(Serialize)]
pub struct Sugerencia {
    pub ruta: String,
    pub relativa: String,
    pub carpeta: bool,
}

fn puntaje(consulta: &str, relativa: &str) -> Option<i64> {
    if consulta.is_empty() {
        return Some(-(relativa.len() as i64));
    }
    let r = relativa.to_lowercase();
    let nombre = r.rsplit('/').next().unwrap_or(&r);
    if nombre.contains(consulta) {
        return Some(10_000 - nombre.len() as i64 - r.len() as i64 / 4 + if nombre.starts_with(consulta) { 500 } else { 0 });
    }
    if r.contains(consulta) {
        return Some(5_000 - r.len() as i64);
    }
    let mut it = r.chars().enumerate();
    let (mut total, mut previo) = (0i64, usize::MAX - 1);
    for c in consulta.chars() {
        let (i, _) = it.find(|(_, x)| *x == c)?;
        total += if i == previo + 1 { 8 } else { 1 };
        previo = i;
    }
    Some(total * 10 - r.len() as i64)
}

pub fn listar_archivos(cwd: &str, consulta: &str) -> Vec<Sugerencia> {
    let consulta = consulta.to_lowercase();
    let base = Path::new(cwd);
    let mut candidatos: Vec<(i64, Sugerencia)> = Vec::new();
    let caminante = ignore::WalkBuilder::new(base)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .max_depth(Some(12))
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some("node_modules" | "target" | "dist" | "build" | ".git")))
        .build();
    for (n, e) in caminante.flatten().enumerate() {
        if n > 20_000 {
            break;
        }
        let Ok(rel) = e.path().strip_prefix(base) else { continue };
        let relativa = rel.to_string_lossy().into_owned();
        if relativa.is_empty() {
            continue;
        }
        if let Some(p) = puntaje(&consulta, &relativa) {
            let carpeta = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            candidatos.push((p, Sugerencia { ruta: e.path().to_string_lossy().into_owned(), relativa, carpeta }));
        }
    }
    candidatos.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.relativa.cmp(&b.1.relativa)));
    candidatos.into_iter().take(40).map(|(_, s)| s).collect()
}

#[derive(Serialize)]
pub struct Vista {
    pub ruta: String,
    pub nombre: String,
    pub tipo: &'static str,
    pub mime: Option<String>,
    pub tamano: u64,
    pub datos: Option<String>,
    pub texto: Option<String>,
    pub truncado: bool,
}

const MAX_VISTA_BINARIA: u64 = 30 * 1024 * 1024;
const MAX_VISTA_TEXTO: usize = 1024 * 1024;

fn mime_de(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        _ => return None,
    })
}

pub fn leer_archivo(ruta: &str) -> Result<Vista, String> {
    use base64::Engine;
    let ruta = normalizar_ruta(ruta);
    let p = Path::new(&ruta);
    let meta = fs::metadata(p).map_err(|_| format!("No existe: {ruta}"))?;
    let nombre = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ruta.clone());
    let base = Vista { ruta: ruta.clone(), nombre, tipo: "otro", mime: None, tamano: meta.len(), datos: None, texto: None, truncado: false };
    if meta.is_dir() {
        return Ok(Vista { tipo: "carpeta", ..base });
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();

    let medio = match ext.as_str() {
        "mp3" => Some(("audio", "audio/mpeg")), "m4a" | "aac" => Some(("audio", "audio/mp4")), "wav" => Some(("audio", "audio/wav")),
        "ogg" | "opus" => Some(("audio", "audio/ogg")), "flac" => Some(("audio", "audio/flac")), "aif" | "aiff" => Some(("audio", "audio/aiff")),
        "mp4" | "m4v" => Some(("video", "video/mp4")), "mov" => Some(("video", "video/quicktime")), "webm" => Some(("video", "video/webm")),
        _ => None,
    };
    if let Some((tipo, m)) = medio {
        return Ok(Vista { tipo, mime: Some(m.into()), ..base });
    }
    if let Some(m) = mime_de(&ext) {
        if meta.len() > MAX_VISTA_BINARIA {
            return Ok(Vista { mime: Some(m.into()), ..base });
        }
        let bytes = fs::read(p).map_err(|e| e.to_string())?;
        let tipo = if m == "application/pdf" { "pdf" } else { "imagen" };
        return Ok(Vista { tipo, mime: Some(m.into()), datos: Some(base64::engine::general_purpose::STANDARD.encode(bytes)), ..base });
    }
    let mut f = fs::File::open(p).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(MAX_VISTA_TEXTO.min(meta.len() as usize));
    use std::io::Read;
    (&mut f).take(MAX_VISTA_TEXTO as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.iter().take(8192).any(|b| *b == 0) {
        return Ok(base);
    }
    Ok(Vista {
        tipo: "texto",
        truncado: meta.len() as usize > buf.len(),
        texto: Some(String::from_utf8_lossy(&buf).into_owned()),
        ..base
    })
}

pub fn normalizar_ruta(r: &str) -> String {
    let r = r.trim();
    let r = r.strip_prefix("file://").unwrap_or(r);
    let r = r.split(['#', '?']).next().unwrap_or(r);
    let mut bytes = Vec::with_capacity(r.len());
    let b = r.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&r[i + 1..i + 3], 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(b[i]);
        i += 1;
    }
    let r = String::from_utf8_lossy(&bytes).into_owned();
    match r.strip_prefix("~/") {
        Some(resto) => home().join(resto).to_string_lossy().into_owned(),
        None => r,
    }
}

pub fn quick_look(ruta: &str) -> Result<(), String> {
    let ruta = normalizar_ruta(ruta);
    let mut hijo = Command::new("/usr/bin/qlmanage")
        .args(["-p", &ruta])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = hijo.wait();
    });
    Ok(())
}

pub fn abrir(ruta: &str) -> Result<(), String> {
    let destino = if ruta.starts_with("https://") || ruta.starts_with("http://") { ruta.to_owned() } else { normalizar_ruta(ruta) };
    Command::new("/usr/bin/open").arg(destino).status().map(|_| ()).map_err(|e| e.to_string())
}

#[derive(Serialize, Default)]
pub struct Portapapeles {
    pub rutas: Vec<String>,
    pub png: Option<String>,
}

pub fn portapapeles() -> Portapapeles {
    const JXA: &str = r#"
ObjC.import('AppKit');
function run() {
  var pb = $.NSPasteboard.generalPasteboard, out = { rutas: [], png: null };
  var urls = pb.readObjectsForClassesOptions($([$.NSURL]), $({ NSPasteboardURLReadingFileURLsOnlyKey: true }));
  if (urls && !urls.isNil()) for (var i = 0; i < urls.count; i++) out.rutas.push(ObjC.unwrap(urls.objectAtIndex(i).path));
  if (!out.rutas.length) {
    var d = pb.dataForType('public.png');
    if (!d || d.isNil()) {
      var t = pb.dataForType('public.tiff');
      if (t && !t.isNil()) d = $.NSBitmapImageRep.imageRepWithData(t).representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
    }
    if (d && !d.isNil()) out.png = ObjC.unwrap(d.base64EncodedStringWithOptions(0));
  }
  return JSON.stringify(out);
}"#;
    let Ok(o) = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", JXA]).output() else {
        return Portapapeles::default();
    };
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    Portapapeles {
        rutas: v["rutas"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        png: v["png"].as_str().map(str::to_owned),
    }
}

pub fn ruta_codex_sala() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(motor) = codex_empaquetado() {
        return Some(motor);
    }
    ruta_bin("codex").filter(|b| !b.starts_with(super::clis::dir_codex()))
}

pub fn hay_codex_empaquetado() -> bool {
    #[cfg(target_os = "macos")]
    return codex_empaquetado().is_some();
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(target_os = "macos")]
fn codex_empaquetado() -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let ejecutable = std::env::current_exe().ok()?;
    let macos = ejecutable.parent()?;
    let contents = macos.parent()?;
    if macos.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    let motor = contents.join("Resources/codex/bin/codex");
    let metadatos = fs::metadata(&motor).ok()?;
    (metadatos.is_file() && metadatos.permissions().mode() & 0o111 != 0).then_some(motor)
}

pub fn ruta_bin(nombre: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if nombre == "codex" {
        let empaquetado = codex_empaquetado();
        if let Some(motor) = super::clis::codex_gestionado_vigente(empaquetado.is_some()) {
            return Some(motor);
        }
        if let Some(motor) = empaquetado {
            return Some(motor);
        }
    }

    let h = home();
    let mut candidatos = vec![
        h.join(".local/bin").join(nombre),
        h.join(".antigravity/antigravity/bin").join(nombre),
        PathBuf::from("/opt/homebrew/bin").join(nombre),
        PathBuf::from("/usr/local/bin").join(nombre),
        h.join(".bun/bin").join(nombre),
        h.join(".volta/bin").join(nombre),
        h.join(".cargo/bin").join(nombre),
    ];
    if let Some(path) = entorno().get("PATH") {
        candidatos.extend(path.split(':').map(|d| Path::new(d).join(nombre)));
    }
    let es_shim_clt = matches!(nombre, "git" | "python3" | "cc" | "clang");
    candidatos.into_iter().find(|p| {
        if !p.is_file() {
            return false;
        }
        if es_shim_clt && p.parent() == Some(Path::new("/usr/bin")) && !clt_instalado() {
            return false;
        }
        true
    })
}

fn raiz_desde_archivo_git(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let txt = fs::read_to_string(&dot_git).ok()?;
    let cruda = txt.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let gitdir = if Path::new(cruda).is_absolute() {
        PathBuf::from(cruda)
    } else {
        dir.join(cruda)
    };
    let canon = fs::canonicalize(&gitdir).unwrap_or(gitdir);

    let worktrees_dir = canon.parent()?;
    if worktrees_dir.file_name().and_then(|n| n.to_str()) != Some("worktrees") {
        return None;
    }
    let git_principal = worktrees_dir.parent()?;
    let repo_principal = git_principal.parent()?;
    repo_principal.is_dir().then(|| repo_principal.to_path_buf())
}

pub fn raiz_proyecto(cwd: &str) -> String {
    let h = home();
    let p = Path::new(cwd);
    if !p.starts_with(&h) || p == h {
        return cwd.to_owned();
    }
    let ancestros: Vec<&Path> = p.ancestors().take_while(|a| *a != h && a.starts_with(&h)).collect();
    if let Some(g) = ancestros.iter().find(|a| a.join(".git").exists()) {
        if let Some(principal) = raiz_desde_archivo_git(g) {
            return principal.to_string_lossy().into_owned();
        }
        return g.to_string_lossy().into_owned();
    }
    const MARCAS: [&str; 7] = ["CLAUDE.md", "AGENTS.md", "package.json", "Cargo.toml", "pyproject.toml", "go.mod", "Package.swift"];

    ancestros
        .iter()
        .rev()
        .filter(|a| a.parent() != Some(h.as_path()))
        .find(|a| MARCAS.iter().any(|m| a.join(m).is_file()))
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_else(|| cwd.to_owned())
}

fn dir_worktrees_base() -> PathBuf {
    home().join(".indeev-code/worktrees")
}

fn slug_limpio(s: &str) -> String {
    let mut out = String::new();
    let mut guion = false;
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            guion = false;
        } else if !guion && !out.is_empty() {
            out.push('-');
            guion = true;
        }
        if out.len() >= 38 {
            break;
        }
    }
    let limpio = out.trim_matches('-').to_owned();
    if limpio.is_empty() { "rama".into() } else { limpio }
}

fn correr_git(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let git = ruta_bin("git").ok_or("No encontré Git instalado en este Mac.")?;

    let mut cmd = Command::new(git);

    super::git_studio::endurecer_comando_git_en(&mut cmd, true, cwd);
    let out = cmd
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Error al ejecutar git: {e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

pub fn git_info(cwd: &str) -> Value {
    git_info_interno(cwd, true)
}

pub(super) fn git_info_sin_cambios(cwd: &str) -> Value {
    git_info_interno(cwd, false)
}

fn git_info_interno(cwd: &str, contar_cambios: bool) -> Value {
    let p = Path::new(cwd);
    if cwd.is_empty() || !p.is_dir() {
        return json!({ "esGit": false });
    }
    let Ok((ok, top_out, _)) = correr_git(p, &["rev-parse", "--show-toplevel"]) else {
        return json!({ "esGit": false });
    };
    if !ok {
        return json!({ "esGit": false });
    }
    let top = top_out.trim().to_owned();
    let top_path = Path::new(&top);
    let raiz = raiz_desde_archivo_git(top_path)
        .map(|r| r.to_string_lossy().into_owned())
        .unwrap_or_else(|| top.clone());
    let es_worktree = top_path.join(".git").is_file() || raiz != top;
    let base_wt = dir_worktrees_base();
    let gestionado = top_path.starts_with(&base_wt)
        || fs::canonicalize(top_path)
            .ok()
            .zip(fs::canonicalize(&base_wt).ok())
            .map(|(a, b)| a.starts_with(b))
            .unwrap_or(false);
    let rama = correr_git(top_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .filter(|(ok, _, _)| *ok)
        .map(|(_, s, _)| s.trim().to_owned())
        .unwrap_or_default();
    let cambios = if contar_cambios {
        correr_git(top_path, &["status", "--porcelain=v1", "-uall", "--ignore-submodules=all"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, s, _)| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
    } else {
        0
    };
    json!({
        "esGit": true,
        "cwd": top,
        "raiz": raiz,
        "rama": rama,
        "esWorktree": es_worktree,
        "gestionado": gestionado,
        "cambios": cambios,
    })
}

pub fn worktree_crear(cwd: &str, nombre: Option<&str>) -> Result<Value, String> {
    let info = git_info(cwd);
    if info["esGit"] != true {
        return Err("Esta carpeta no es un repositorio Git; no se puede crear un worktree.".into());
    }
    let top = info["cwd"].as_str().unwrap_or(cwd);
    let raiz = info["raiz"].as_str().unwrap_or(top);
    let top_path = Path::new(top);
    let (tiene_head, _, _) = correr_git(top_path, &["rev-parse", "--verify", "HEAD"])?;
    if !tiene_head {
        return Err("El repositorio aún no tiene su primer commit (HEAD); haz un commit inicial antes de crear un worktree.".into());
    }
    let proy_slug = slug_limpio(
        Path::new(raiz)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("proyecto"),
    );
    let base_slug = slug_limpio(nombre.unwrap_or("aislado"));
    let suf_tiempo = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| format!("{:x}", d.as_secs() & 0xffff))
        .unwrap_or_else(|_| "1".into());
    let dir_proy = dir_worktrees_base().join(&proy_slug);
    fs::create_dir_all(&dir_proy).map_err(|e| format!("No pude preparar la carpeta de worktrees: {e}"))?;

    let mut intento = 0u32;
    let (destino, rama) = loop {
        let slug = if intento == 0 {
            if nombre.is_some() { base_slug.clone() } else { format!("{base_slug}-{suf_tiempo}") }
        } else {
            format!("{base_slug}-{suf_tiempo}-{intento}")
        };
        let cand_dir = dir_proy.join(&slug);
        let cand_rama = format!("indeev/{slug}");
        let rama_existe = correr_git(Path::new(raiz), &["show-ref", "--verify", "--quiet", &format!("refs/heads/{cand_rama}")])
            .map(|(ok, _, _)| ok)
            .unwrap_or(false);
        if !cand_dir.exists() && !rama_existe {
            break (cand_dir, cand_rama);
        }
        intento += 1;
        if intento > 50 {
            return Err("No encontré un nombre libre para el worktree.".into());
        }
    };

    let dst_str = destino.to_string_lossy().into_owned();
    let (ok, _, err) = correr_git(top_path, &["worktree", "add", "-b", &rama, &dst_str, "HEAD"])?;
    if !ok {
        return Err(format!("Git no pudo crear el worktree: {}", err.trim()));
    }
    Ok(git_info(&dst_str))
}

pub fn worktree_eliminar(cwd: &str, forzar: bool) -> Result<(), String> {
    let info = git_info(cwd);
    let top = info["cwd"].as_str().unwrap_or(cwd);
    let top_path = Path::new(top);
    let base = dir_worktrees_base();
    let dentro = top_path.starts_with(&base)
        || fs::canonicalize(top_path)
            .ok()
            .zip(fs::canonicalize(&base).ok())
            .map(|(a, b)| a.starts_with(b))
            .unwrap_or(false);
    if !dentro {
        return Err("Por seguridad sólo se eliminan automáticamente worktrees creados en ~/.indeev-code/worktrees.".into());
    }
    let raiz = info["raiz"].as_str().unwrap_or(top);
    let rama = info["rama"].as_str().unwrap_or("").to_owned();
    let mut args = vec!["worktree", "remove"];
    if forzar {
        args.push("--force");
    }
    args.push(top);
    let (ok, _, err) = correr_git(Path::new(raiz), &args)?;
    if !ok {
        return Err(if err.to_lowercase().contains("modified or untracked") {
            "Este worktree tiene cambios sin confirmar. Confírmalos o elige eliminar descartando cambios.".into()
        } else {
            format!("No se pudo quitar el worktree: {}", err.trim())
        });
    }
    let _ = correr_git(Path::new(raiz), &["worktree", "prune"]);
    if rama.starts_with("indeev/") {
        let flag = if forzar { "-D" } else { "-d" };
        let _ = correr_git(Path::new(raiz), &["branch", flag, &rama]);
    }
    Ok(())
}

pub fn worktree_listar(cwd: &str) -> Result<Vec<Value>, String> {
    let info = git_info(cwd);
    if info["esGit"] != true {
        return Ok(Vec::new());
    }
    let raiz = info["raiz"].as_str().unwrap_or(cwd);
    let (ok, out, _) = correr_git(Path::new(raiz), &["worktree", "list", "--porcelain"])?;
    if !ok {
        return Ok(Vec::new());
    }
    let base = dir_worktrees_base();
    let base_canon = fs::canonicalize(&base).ok();
    let mut lista = Vec::new();
    let mut ruta_act: Option<String> = None;
    let mut rama_act = String::new();
    let volcar = |r: Option<String>, rm: &str, dst: &mut Vec<Value>| {
        if let Some(p) = r {
            let pp = Path::new(&p);
            let gest = pp.starts_with(&base)
                || fs::canonicalize(pp)
                    .ok()
                    .zip(base_canon.as_ref())
                    .map(|(a, b)| a.starts_with(b))
                    .unwrap_or(false);
            dst.push(json!({
                "cwd": p,
                "rama": rm.strip_prefix("refs/heads/").unwrap_or(rm),
                "esPrincipal": p == raiz,
                "gestionado": gest,
            }));
        }
    };
    for l in out.lines() {
        if l.trim().is_empty() {
            volcar(ruta_act.take(), &rama_act, &mut lista);
            rama_act.clear();
        } else if let Some(w) = l.strip_prefix("worktree ") {
            ruta_act = Some(w.trim().to_owned());
        } else if let Some(b) = l.strip_prefix("branch ") {
            rama_act = b.trim().to_owned();
        }
    }
    volcar(ruta_act, &rama_act, &mut lista);
    Ok(lista)
}

pub fn worktree_prechequeo_merge(cwd_wt: &str) -> Result<Value, String> {
    let info = git_info(cwd_wt);
    if info["esGit"] != true || info["esWorktree"] != true {
        return Err("Esta carpeta no es un git worktree aislado.".into());
    }
    let top = info["cwd"].as_str().unwrap_or(cwd_wt);
    let raiz = info["raiz"].as_str().unwrap_or("");
    let rama_wt = info["rama"].as_str().unwrap_or("");
    if raiz.is_empty() || raiz == top {
        return Err("No encontré el repositorio principal de este worktree.".into());
    }
    if rama_wt.is_empty() || rama_wt == "HEAD" {
        return Err("El worktree está en HEAD separada (sin rama con nombre).".into());
    }
    let top_path = Path::new(top);
    let raiz_path = Path::new(raiz);
    let info_raiz = git_info(raiz);
    let rama_base = info_raiz["rama"].as_str().unwrap_or("main").to_owned();
    let cambios_wt = info["cambios"].as_u64().unwrap_or(0);

    let cambios_base = correr_git(raiz_path, &["status", "--porcelain=v1", "-uno", "--ignore-submodules=all"])
        .ok()
        .filter(|(ok, _, _)| *ok)
        .map(|(_, s, _)| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);

    let (mut atras, mut adelante) = (0u64, 0u64);
    if let Ok((true, rl, _)) = correr_git(raiz_path, &["rev-list", "--left-right", "--count", &format!("{rama_base}...{rama_wt}")]) {
        let mut partes = rl.split_whitespace();
        atras = partes.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        adelante = partes.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    }

    let mut conflicto = false;
    let mut archivos_conflicto: Vec<String> = Vec::new();

    if let Ok((ok_mt, out_mt, err_mt)) = correr_git(raiz_path, &["merge-tree", "--write-tree", "--name-only", &rama_base, rama_wt]) {
        let desconocido = err_mt.contains("unknown option") || err_mt.contains("usage:");
        if !desconocido && !ok_mt {
            conflicto = true;
            for l in out_mt.lines().skip(1) {
                let f = l.trim();
                if !f.is_empty() && !f.starts_with("CONFLICT ") && !archivos_conflicto.contains(&f.to_owned()) {
                    archivos_conflicto.push(f.to_owned());
                }
            }
        }
    }

    if cambios_wt > 0 && atras > 0 {
        if let Ok((true, mb, _)) = correr_git(top_path, &["merge-base", &rama_base, "HEAD"]) {
            let mb = mb.trim();
            if !mb.is_empty() {
                let tocados_base: std::collections::HashSet<String> = correr_git(raiz_path, &["diff", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--name-only", &format!("{mb}..{rama_base}")])
                    .ok()
                    .filter(|(ok, _, _)| *ok)
                    .map(|(_, s, _)| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect())
                    .unwrap_or_default();
                if !tocados_base.is_empty() {
                    if let Ok((true, st_wt, _)) = correr_git(top_path, &["status", "--porcelain=v1", "-uall", "--ignore-submodules=all"]) {
                        for l in st_wt.lines() {
                            if l.len() > 3 {
                                let arch = l[3..].trim().trim_matches('"');
                                if tocados_base.contains(arch) && !archivos_conflicto.contains(&arch.to_owned()) {
                                    conflicto = true;
                                    archivos_conflicto.push(arch.to_owned());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(json!({
        "ok": true,
        "ramaWorktree": rama_wt,
        "ramaBase": rama_base,
        "raiz": raiz,
        "cambiosWorktree": cambios_wt,
        "cambiosBase": cambios_base,
        "baseLimpia": cambios_base == 0,
        "adelante": adelante,
        "atras": atras,
        "conflicto": conflicto,
        "archivosConflicto": archivos_conflicto,
    }))
}

pub fn worktree_integrar(cwd_wt: &str, mensaje: Option<&str>) -> Result<Value, String> {
    let info = git_info(cwd_wt);
    if info["esGit"] != true || info["esWorktree"] != true {
        return Err("Esta carpeta no es un git worktree aislado.".into());
    }
    let top = info["cwd"].as_str().unwrap_or(cwd_wt);
    let raiz = info["raiz"].as_str().unwrap_or("");
    let rama = info["rama"].as_str().unwrap_or("");
    if raiz.is_empty() || raiz == top {
        return Err("No encontré el repositorio principal de este worktree.".into());
    }
    if rama.is_empty() || rama == "HEAD" {
        return Err("El worktree está en HEAD separada (sin rama con nombre).".into());
    }
    let top_path = Path::new(top);
    let raiz_path = Path::new(raiz);
    let mut auto_commit = false;
    if info["cambios"].as_u64().unwrap_or(0) > 0 {
        let (ok_add, _, err_add) = correr_git(top_path, &["add", "-A"])?;
        if !ok_add {
            return Err(format!("No se pudieron preparar los cambios del worktree: {}", err_add.trim()));
        }
        let msg = mensaje
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("chore(worktree): cambios de {rama}"));
        let (ok_cm, _, err_cm) = correr_git(top_path, &["commit", "-m", &msg])?;
        if !ok_cm {
            return Err(format!("No se pudo crear el commit en el worktree: {}", err_cm.trim()));
        }
        auto_commit = true;
    }
    let (ok_mg, out_mg, err_mg) = correr_git(raiz_path, &["merge", "--no-edit", rama])?;
    if !ok_mg {
        let _ = correr_git(raiz_path, &["merge", "--abort"]);
        return Err(format!(
            "Conflicto al integrar «{rama}» en el repositorio principal (se revirtió el intento para dejar limpio el repo): {}",
            if err_mg.trim().is_empty() { out_mg.trim() } else { err_mg.trim() }
        ));
    }
    Ok(json!({
        "integrado": true,
        "rama": rama,
        "destino": raiz,
        "autoCommit": auto_commit,
        "salida": out_mg.trim(),
    }))
}

fn contar_lineas_parche(parche: &Value) -> (usize, usize) {
    let (mut mas, mut menos) = (0usize, 0usize);
    if let Some(hunks) = parche.as_array() {
        for h in hunks {
            if let Some(ls) = h["lines"].as_array() {
                for l in ls {
                    if let Some(s) = l.as_str() {
                        if s.starts_with('+') {
                            mas += 1;
                        } else if s.starts_with('-') {
                            menos += 1;
                        }
                    }
                }
            }
        }
    }
    (mas, menos)
}

pub fn git_estado_diff(cwd: &str) -> Result<Value, String> {
    let info = git_info(cwd);
    if info["esGit"] != true {
        return Ok(json!({ "esGit": false, "archivos": [], "totalMas": 0, "totalMenos": 0 }));
    }
    let top = info["cwd"].as_str().unwrap_or(cwd).to_owned();
    let top_path = Path::new(&top);

    let (_, st_out, _) = correr_git(top_path, &["status", "--porcelain=v1", "-uall", "--ignore-submodules=all"])?;

    let (ok_head, diff_head, _) = correr_git(top_path, &["diff", "HEAD", "--no-color", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--unified=3"])?;
    let diff_raw = if ok_head {
        diff_head
    } else {
        let d1 = correr_git(top_path, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--unified=3"]).map(|x| x.1).unwrap_or_default();
        let d2 = correr_git(top_path, &["diff", "--cached", "--no-color", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--unified=3"]).map(|x| x.1).unwrap_or_default();
        format!("{d1}\n{d2}")
    };

    let mut diffs_por_ruta: HashMap<String, (String, bool)> = HashMap::new();
    let mut actual_ruta: Option<String> = None;
    let mut actual_buf = String::new();
    let mut actual_bin = false;
    let guardar_bloque = |r: Option<String>, buf: &str, bin: bool, mapa: &mut HashMap<String, (String, bool)>| {
        if let Some(k) = r {
            mapa.insert(k, (buf.to_owned(), bin));
        }
    };
    for l in diff_raw.lines() {
        if let Some(resto) = l.strip_prefix("diff --git ") {
            guardar_bloque(actual_ruta.take(), &actual_buf, actual_bin, &mut diffs_por_ruta);
            actual_buf.clear();
            actual_bin = false;

            let ruta = resto
                .rsplit_once(" b/")
                .map(|(_, b)| b.trim_matches('"').to_owned())
                .or_else(|| resto.split_whitespace().last().map(|s| s.trim_start_matches("b/").trim_matches('"').to_owned()));
            actual_ruta = ruta;
            continue;
        }
        if l.starts_with("Binary files ") || l.starts_with("GIT binary patch") {
            actual_bin = true;
        }
        if actual_ruta.is_some() {
            actual_buf.push_str(l);
            actual_buf.push('\n');
        }
    }
    guardar_bloque(actual_ruta, &actual_buf, actual_bin, &mut diffs_por_ruta);

    let mut archivos: Vec<Value> = Vec::new();
    let (mut total_mas, mut total_menos) = (0usize, 0usize);
    let mut nuevos_leidos = 0usize;

    for linea in st_out.lines() {
        if linea.len() < 4 {
            continue;
        }
        let xy = &linea[..2];
        let mut rel = linea[3..].trim();
        if let Some((_, destino)) = rel.split_once(" -> ") {
            rel = destino.trim();
        }
        let rel = rel.trim_matches('"').to_owned();
        let x_ch = xy.chars().next().unwrap_or(' ');
        let y_ch = xy.chars().nth(1).unwrap_or(' ');
        let sin_seguimiento = xy == "??";
        let staged = !sin_seguimiento && x_ch != ' ';
        let unstaged = sin_seguimiento || y_ch != ' ';
        let estado = if sin_seguimiento {
            "?"
        } else if x_ch == 'A' || y_ch == 'A' {
            "A"
        } else if x_ch == 'D' || y_ch == 'D' {
            "D"
        } else if x_ch == 'R' || y_ch == 'R' {
            "R"
        } else {
            "M"
        };
        let abs = top_path.join(&rel);
        let (parche, mut mas, mut menos, mut binario) = if let Some((d_txt, es_bin)) = diffs_por_ruta.remove(&rel) {
            let p = if es_bin { Value::Array(vec![]) } else { super::codex::parche(&d_txt, estado == "A") };
            let (m1, m2) = contar_lineas_parche(&p);
            (p, m1, m2, es_bin)
        } else {
            (Value::Array(vec![]), 0, 0, false)
        };

        let mut parche_final = parche;
        if sin_seguimiento && nuevos_leidos < 40 {
            let top_canon = fs::canonicalize(top_path).unwrap_or_else(|_| top_path.to_path_buf());
            match super::git_studio::leer_no_rastreado_seguro(&top_canon, &rel) {
                Some(txt) => {
                    nuevos_leidos += 1;
                    let recortado = super::contenido::recortar(&txt, 24_000);
                    parche_final = super::codex::parche(&recortado, true);
                    let (m1, m2) = contar_lineas_parche(&parche_final);
                    mas = m1;
                    menos = m2;
                }
                None => {
                    if fs::symlink_metadata(&abs).is_ok_and(|m| m.is_file()) {
                        binario = fs::read(&abs).ok().is_some_and(|b| b.iter().take(1024).any(|&x| x == 0));
                    }
                }
            }
        }
        total_mas += mas;
        total_menos += menos;
        archivos.push(json!({
            "ruta": rel,
            "absoluta": abs.to_string_lossy(),
            "estado": estado,
            "staged": staged,
            "unstaged": unstaged,
            "mas": mas,
            "menos": menos,
            "binario": binario,
            "parche": parche_final,
        }));
    }

    Ok(json!({
        "esGit": true,
        "cwd": top,
        "raiz": info["raiz"],
        "rama": info["rama"],
        "esWorktree": info["esWorktree"],
        "gestionado": info["gestionado"],
        "totalMas": total_mas,
        "totalMenos": total_menos,
        "archivos": archivos,
    }))
}

const MAX_RAICES_PREVIEW: usize = 24;
const MAX_PREVIEW_SIN_RANGO: u64 = 64 * 1024 * 1024;
const MAX_PREVIEW_CHUNK_RANGO: u64 = 16 * 1024 * 1024;

mod visor;
pub use visor::{cerrar_visores, fuentes_visor, navegacion_visor, revocar_visor, vista_previa_autorizar};

pub fn es_ruta_sensible_preview(canon: &Path) -> bool {
    const PREFIJOS_SISTEMA: [&str; 5] = [
        "/etc",
        "/private/etc",
        "/var/db",
        "/private/var/db",
        "/System/Volumes/Data/private/etc",
    ];
    for pref in PREFIJOS_SISTEMA {
        if canon.starts_with(pref) {
            return true;
        }
    }

    let dir_soporte = soporte();
    if canon.starts_with(&dir_soporte) {
        return true;
    }
    if let Ok(sop_canon) = fs::canonicalize(&dir_soporte) {
        if canon.starts_with(&sop_canon) {
            return true;
        }
    }

    let texto_lower = canon.to_string_lossy().to_ascii_lowercase();
    if texto_lower.contains("/library/application support/indeev-code")
        || texto_lower.contains("/library/application support/gestor de chats")
        || texto_lower.contains("/library/application support/local.gestor-de-chats")
    {
        return true;
    }

    let mut comps_lower: Vec<String> = Vec::new();
    for c in canon.components() {
        if let std::path::Component::Normal(os) = c {
            let s = os.to_string_lossy().to_ascii_lowercase();
            if matches!(
                s.as_str(),
                ".ssh" | ".aws" | ".gnupg" | ".kube" | ".docker" | ".password-store" | ".git" | "keychains"
            ) {
                return true;
            }
            comps_lower.push(s);
        }
    }

    if let Some(nombre) = comps_lower.last().map(String::as_str) {
        if matches!(
            nombre,
            ".netrc"
                | "_netrc"
                | ".git-credentials"
                | ".npmrc"
                | ".pypirc"
                | ".pgpass"
                | ".my.cnf"
                | ".env"
                | ".claude.json"
                | "settings.local.json"
                | ".credentials.json"
                | "oauth_creds.json"
                | "application_default_credentials.json"
                | "credentials.db"
                | "rclone.conf"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "id_dsa"
        ) {
            return true;
        }
        if nombre.starts_with(".env.") {
            return true;
        }
        if (nombre == "auth.json" || nombre == "config.toml")
            && comps_lower.iter().any(|c| c == ".codex" || c == "codex")
        {
            return true;
        }
        if nombre == "hosts.yml" && comps_lower.iter().any(|c| c == "gh") {
            return true;
        }
        if nombre == "config.yml" && comps_lower.iter().any(|c| c == "glab-cli") {
            return true;
        }
        if let Some(ext) = canon.extension().and_then(|e| e.to_str()) {
            if matches!(
                ext.to_ascii_lowercase().as_str(),
                "pem" | "key" | "p12" | "pfx" | "kdbx"
            ) {
                return true;
            }
        }
    }

    false
}

fn es_carpeta_amplia_preview(dir: &Path) -> bool {
    const AMPLIAS_FIJAS: [&str; 10] = [
        "/",
        "/Users",
        "/Volumes",
        "/tmp",
        "/private",
        "/private/tmp",
        "/var",
        "/private/var",
        "/System",
        "/Library",
    ];
    if AMPLIAS_FIJAS.iter().any(|p| dir == Path::new(p)) {
        return true;
    }
    if dir.parent() == Some(Path::new("/Volumes")) {
        return true;
    }
    let h = home();
    let h_canon = fs::canonicalize(&h).unwrap_or_else(|_| h.clone());
    if dir == h || dir == h_canon {
        return true;
    }
    for sub in [
        "Downloads",
        "Desktop",
        "Documents",
        "Library",
        ".claude",
        ".codex",
        ".gemini",
        ".config",
        ".indeev-code",
        ".local",
        ".cache",
    ] {
        let cand = h.join(sub);
        if dir == cand {
            return true;
        }
        if let Ok(c_canon) = fs::canonicalize(&cand) {
            if dir == c_canon {
                return true;
            }
        }
    }
    false
}

fn codificar_url_preview(id: &str, canon: &Path) -> Result<String, String> {
    let s = canon
        .to_str()
        .ok_or_else(|| "La ruta contiene caracteres UTF-8 no válidos".to_string())?;
    let mut segs: Vec<String> = Vec::new();
    for seg in s.split('/') {
        if seg.is_empty() {
            continue;
        }
        let mut out = String::with_capacity(seg.len());
        for &b in seg.as_bytes() {
            if matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        segs.push(out);
    }
    Ok(format!("preview://localhost/{id}/{}", segs.join("/")))
}

fn decodificar_ruta_uri_preview(uri_path: &str) -> Result<PathBuf, u16> {
    if !uri_path.starts_with('/') {
        return Err(400);
    }
    let bytes_in = uri_path.as_bytes();
    let mut out = Vec::with_capacity(bytes_in.len());
    let mut i = 0;
    while i < bytes_in.len() {
        if bytes_in[i] == b'%' {
            if i + 2 >= bytes_in.len() {
                return Err(400);
            }
            let hex_str = std::str::from_utf8(&bytes_in[i + 1..i + 3]).map_err(|_| 400u16)?;
            let val = u8::from_str_radix(hex_str, 16).map_err(|_| 400u16)?;
            if val == 0 {
                return Err(400);
            }
            out.push(val);
            i += 3;
        } else {
            if bytes_in[i] == 0 {
                return Err(400);
            }
            out.push(bytes_in[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).map_err(|_| 400u16)?;
    Ok(PathBuf::from(s))
}

fn mime_preview_de(p: &Path) -> &'static str {
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "txt" | "log" | "md" | "markdown" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "yaml" | "yml" => "text/yaml; charset=utf-8",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

pub const CSP_PREVIEW: &str = "default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; script-src 'self' preview://localhost 'unsafe-inline' 'unsafe-eval' data: blob:; img-src 'self' preview://localhost data: blob:; media-src 'self' preview://localhost data: blob:; font-src 'self' preview://localhost data:; style-src 'self' preview://localhost 'unsafe-inline'; connect-src 'none'; object-src 'none'; frame-ancestors 'self' tauri://localhost http://tauri.localhost; form-action 'none'";

pub const GUARDIAN_PREVIEW_HTML: &str = "<script data-indeev-preview-guard>(function(){var P=function(u,d){try{if(window.parent&&window.parent!==window){window.parent.postMessage({tipo:'indeev_preview_red_bloqueada',objetivo:String(u||''),directiva:String(d||'connect-src')},'*');}}catch(e){}};document.addEventListener('securitypolicyviolation',function(e){P(e.blockedURI,e.violatedDirective);});var f=window.fetch;if(f){window.fetch=function(i){P(i&&i.url?i.url:i,'connect-src');return f.apply(this,arguments);};}var X=window.XMLHttpRequest;if(X&&X.prototype&&X.prototype.open){var o=X.prototype.open;X.prototype.open=function(m,u){P(u,'connect-src');return o.apply(this,arguments);};}var W=window.WebSocket;if(W){var N=function(u,p){P(u,'connect-src');return p===undefined?new W(u):new W(u,p);};N.prototype=W.prototype;window.WebSocket=N;}if(navigator.sendBeacon){var b=navigator.sendBeacon.bind(navigator);navigator.sendBeacon=function(u,d){P(u,'connect-src');return b(u,d);};}})();</script>";

pub fn cabeceras_seguridad_preview(b: tauri::http::response::Builder) -> tauri::http::response::Builder {
    b.header("Content-Security-Policy", CSP_PREVIEW)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
}

pub fn inyectar_guardian_preview(html: &[u8]) -> Vec<u8> {
    let bajo = html.to_ascii_lowercase();
    let buscar = |aguja: &[u8]| bajo.windows(aguja.len()).position(|w| w == aguja);
    let pos = buscar(b"</head>").or_else(|| {
        buscar(b"<head").and_then(|i| bajo[i..].iter().position(|&c| c == b'>').map(|j| i + j + 1))
    });
    let g = GUARDIAN_PREVIEW_HTML.as_bytes();
    let medidas = include_bytes!("sistema/visor/medidas.html");
    let mut out = Vec::with_capacity(html.len() + g.len() + medidas.len());
    match pos {
        Some(p) => {
            out.extend_from_slice(&html[..p]);
            out.extend_from_slice(g);
            out.extend_from_slice(medidas);
            out.extend_from_slice(&html[p..]);
        }
        None => {
            out.extend_from_slice(g);
            out.extend_from_slice(medidas);
            out.extend_from_slice(html);
        }
    }
    out
}

pub fn info_confinamiento_preview() -> serde_json::Value {
    serde_json::json!({
        "protocolo": "preview://",
        "csp": "connect-src 'none'",
        "cspCompleta": CSP_PREVIEW,
        "redExterna": "bloqueada",
        "aislamientoOrigen": true,
        "guardianInyectado": true,
    })
}

pub fn respuesta_preview_bloqueada() -> tauri::http::Response<Vec<u8>> {
    cabeceras_seguridad_preview(tauri::http::Response::builder().status(403))
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(b"Boveda bloqueada".to_vec())
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn respuesta_preview_estado(status: u16, extra_hdr: Option<(&'static str, String)>) -> tauri::http::Response<Vec<u8>> {
    let mut b = cabeceras_seguridad_preview(tauri::http::Response::builder().status(status))
        .header("Cache-Control", "no-store");
    if let Some((k, v)) = extra_hdr {
        b = b.header(k, v);
    }
    b.body(Vec::new()).unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn parsear_rango_http(hdr: &str, total: u64) -> Option<(u64, u64)> {
    let spec = hdr.trim().strip_prefix("bytes=")?;
    let primero = spec.split(',').next()?.trim();
    let (ini_s, fin_s) = primero.split_once('-')?;
    if total == 0 {
        return None;
    }
    if ini_s.is_empty() {
        let sufijo: u64 = fin_s.parse().ok()?;
        if sufijo == 0 {
            return None;
        }
        let ini = total.saturating_sub(sufijo);
        let fin = (ini + MAX_PREVIEW_CHUNK_RANGO - 1).min(total - 1);
        Some((ini, fin))
    } else {
        let ini: u64 = ini_s.parse().ok()?;
        if ini >= total {
            return None;
        }
        let fin_pedido = if fin_s.is_empty() {
            total - 1
        } else {
            fin_s.parse::<u64>().ok()?.min(total - 1)
        };
        if fin_pedido < ini {
            return None;
        }
        let fin = fin_pedido.min(ini + MAX_PREVIEW_CHUNK_RANGO - 1);
        Some((ini, fin))
    }
}

pub fn servir_peticion_preview(req: tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    let metodo = req.method().as_str();
    let es_get = metodo.eq_ignore_ascii_case("GET");
    let es_head = metodo.eq_ignore_ascii_case("HEAD");
    if !es_get && !es_head {
        return respuesta_preview_estado(405, Some(("Allow", "GET, HEAD".into())));
    }

    let Some((id, ruta)) = req.uri().path().strip_prefix('/').and_then(|p| p.split_once('/')) else {
        return respuesta_preview_estado(403, None);
    };
    let Some(aut) = visor::autorizacion(id) else { return respuesta_preview_estado(403, None); };
    let ruta_cruda = match decodificar_ruta_uri_preview(&format!("/{ruta}")) {
        Ok(p) => p,
        Err(cod) => return respuesta_preview_estado(cod, None),
    };

    let Ok(canon) = fs::canonicalize(&ruta_cruda) else {
        return respuesta_preview_estado(404, None);
    };
    let Ok(meta) = fs::metadata(&canon) else {
        return respuesta_preview_estado(404, None);
    };
    if !meta.is_file() {
        return respuesta_preview_estado(403, None);
    }
    if es_ruta_sensible_preview(&canon) || !aut.permite(&canon) {
        return respuesta_preview_estado(403, None);
    }

    let total = meta.len();
    let mime = mime_preview_de(&canon);

    if let Some(rango_hdr) = req.headers().get("range").and_then(|v| v.to_str().ok()) {
        let Some((ini, fin)) = parsear_rango_http(rango_hdr, total) else {
            return respuesta_preview_estado(416, Some(("Content-Range", format!("bytes */{total}"))));
        };
        let len = fin - ini + 1;
        let cuerpo = if es_head {
            Vec::new()
        } else {
            let Ok(mut f) = fs::File::open(&canon) else {
                return respuesta_preview_estado(404, None);
            };
            if f.seek(SeekFrom::Start(ini)).is_err() {
                return respuesta_preview_estado(500, None);
            }
            let mut buf = Vec::with_capacity(len as usize);
            if (&mut f).take(len).read_to_end(&mut buf).is_err() {
                return respuesta_preview_estado(500, None);
            }
            buf
        };
        return cabeceras_seguridad_preview(tauri::http::Response::builder().status(206))
            .header("Content-Type", mime)
            .header("Accept-Ranges", "bytes")
            .header("Content-Range", format!("bytes {ini}-{fin}/{total}"))
            .header("Content-Length", len.to_string())
            .header("Cache-Control", "no-store")
            .body(cuerpo)
            .unwrap_or_else(|_| respuesta_preview_estado(500, None));
    }

    if total > MAX_PREVIEW_SIN_RANGO {
        return respuesta_preview_estado(413, None);
    }

    let es_html = mime == "text/html; charset=utf-8";
    let cuerpo = if es_head && !es_html {
        Vec::new()
    } else {
        match fs::read(&canon) {
            Ok(b) if es_html => inyectar_guardian_preview(&aut.con_fuentes(&canon, b)),
            Ok(b) => b,
            Err(_) => return respuesta_preview_estado(404, None),
        }
    };
    let largo = if es_head && !es_html { total } else { cuerpo.len() as u64 };
    let mut respuesta = cabeceras_seguridad_preview(tauri::http::Response::builder().status(200));
    if mime.starts_with("font/") {
        respuesta = respuesta.header("Access-Control-Allow-Origin", "null");
    }
    respuesta
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", largo.to_string())
        .header("Cache-Control", "no-store")
        .body(if es_head { Vec::new() } else { cuerpo })
        .unwrap_or_else(|_| respuesta_preview_estado(500, None))
}
