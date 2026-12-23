//! Detección y actualización de los CLI de proveedor instalados en el equipo.

#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime};

const PRIMERA_REVISION: Duration = Duration::from_secs(90);
const INTERVALO: Duration = Duration::from_secs(6 * 60 * 60);
const LIMITE_VERSION: Duration = Duration::from_secs(30);
const LIMITE_INSTALAR: Duration = Duration::from_secs(10 * 60);

pub struct Cli {
    pub id: &'static str,
    pub nombre: &'static str,
    pub binario: &'static str,

    pub probada: &'static str,

    pub paquete_npm: Option<&'static str>,
}

pub const CODEX_EMPAQUETADO: &str = "0.177.3";

const CODEX_EQUIPO_FIRMA: &str = "2DC432GLL2";

pub const CLIS: [Cli; 4] = [
    Cli { id: "claude", nombre: "Claude Code", binario: "claude", probada: "2.1.354", paquete_npm: Some("@anthropic-ai/claude-code") },
    Cli { id: "codex", nombre: "Codex", binario: "codex", probada: CODEX_EMPAQUETADO, paquete_npm: Some("@openai/codex") },
    Cli { id: "agy", nombre: "Antigravity", binario: "agy", probada: "1.6.1", paquete_npm: None },
    Cli { id: "gemini", nombre: "Gemini CLI", binario: "gemini", probada: "0.74.1", paquete_npm: Some("@google/gemini-cli") },
];

pub fn dir_codex() -> PathBuf {
    super::sistema::soporte().join("motores/codex")
}

pub fn codex_gestionado_vigente(hay_empaquetado: bool) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let base = dir_codex();
    let version = std::fs::read_link(base.join("actual")).ok()?.to_str()?.to_owned();
    clave(&version)?;
    if hay_empaquetado && es_mayor(&version, CODEX_EMPAQUETADO) != Some(true) {
        return None;
    }
    let bin = base.join(&version).join("bin/codex");
    let m = std::fs::metadata(&bin).ok()?;
    (m.is_file() && m.permissions().mode() & 0o111 != 0).then_some(bin)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Metodo {
    ClaudeNativo,

    Npm { npm: PathBuf },

    Propio,

    CodexGestionado,

    Externo,
}

impl Metodo {
    fn etiqueta(&self) -> &'static str {
        match self {
            Metodo::ClaudeNativo => "nativo",
            Metodo::Npm { .. } => "npm",
            Metodo::Propio => "propio",
            Metodo::CodexGestionado => "indeev",
            Metodo::Externo => "externo",
        }
    }
}

pub fn extraer_version(texto: &str) -> Option<String> {
    texto.split(|c: char| !(c.is_ascii_digit() || c == '.')).find_map(|t| {
        let t = t.trim_matches('.');
        let partes: Vec<&str> = t.split('.').collect();
        (partes.len() >= 3 && partes[..3].iter().all(|p| !p.is_empty() && p.len() <= 9)).then(|| partes[..3].join("."))
    })
}

fn clave(v: &str) -> Option<(u64, u64, u64)> {
    let mut p = v.split('.').map(|x| x.parse::<u64>().ok());
    Some((p.next()??, p.next()??, p.next()??))
}

pub fn es_mayor(a: &str, b: &str) -> Option<bool> {
    Some(clave(a)? > clave(b)?)
}

pub fn detectar_metodo(cli: &Cli, real: &Path, home: &Path) -> Metodo {
    let s = real.to_string_lossy();
    if cli.id == "claude" && real.starts_with(home.join(".local/share/claude/versions")) {
        return Metodo::ClaudeNativo;
    }
    if let Some(paquete) = cli.paquete_npm {
        let marca = format!("/lib/node_modules/{paquete}/");
        if let Some(i) = s.find(&marca) {
            let npm = Path::new(&s[..i]).join("bin/npm");
            if npm.is_file() {
                return Metodo::Npm { npm };
            }
        }
    }

    if cli.id == "agy" && (real.starts_with(home.join(".local/bin")) || real.starts_with(home.join(".antigravity"))) {
        return Metodo::Propio;
    }
    Metodo::Externo
}

fn ejecutar(programa: &Path, args: &[&str], extra_path: Option<&Path>, limite: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(programa);
    cmd.args(args).envs(super::sistema::entorno()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    if let Some(dir) = extra_path {
        let path = super::sistema::entorno().get("PATH").cloned().unwrap_or_default();
        cmd.env("PATH", format!("{}:{path}", dir.display()));
    }
    let mut hijo = cmd.spawn().map_err(|e| format!("No se pudo ejecutar {}: {e}", programa.display()))?;
    let pid = hijo.id();
    let matar_grupo = || {
        let _ = Command::new("/bin/kill").args(["-KILL", &format!("-{pid}")]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    let lector = |flujo: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut f) = flujo {
                let _ = f.read_to_string(&mut s);
            }
            let _ = tx.send(s);
        });
        rx
    };
    let rx_out = lector(hijo.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>));
    let rx_err = lector(hijo.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>));
    let inicio = Instant::now();
    let estado = loop {
        if let Some(st) = hijo.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if inicio.elapsed() > limite {
            matar_grupo();
            let _ = hijo.wait();
            return Err(format!("{} no terminó en {} s", programa.display(), limite.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(200));
    };

    let espera = Duration::from_secs(5);
    let salida = rx_out.recv_timeout(espera).unwrap_or_else(|_| {
        matar_grupo();
        String::new()
    });
    let error = rx_err.recv_timeout(espera).unwrap_or_default();
    if estado.success() {
        Ok(salida)
    } else {
        let fin: String = error.trim().chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        Err(if fin.is_empty() { format!("{} terminó con {estado}", programa.display()) } else { fin })
    }
}

fn version_instalada(bin: &Path) -> Option<String> {
    ejecutar(bin, &["--version"], None, LIMITE_VERSION).ok().and_then(|s| extraer_version(&s))
}

fn ultima_npm(paquete: &str) -> Result<String, String> {
    let url = format!("https://registry.npmjs.org/{paquete}/latest");
    let s = ejecutar(Path::new("/usr/bin/curl"), &["-fsSL", "--proto", "=https", "--max-time", "20", &url], None, Duration::from_secs(30))?;
    let v: Value = serde_json::from_str(&s).map_err(|e| format!("Respuesta inválida del registro npm: {e}"))?;
    v["version"].as_str().and_then(extraer_version).ok_or_else(|| "El registro npm no devolvió versión".into())
}

fn instalar(cli: &Cli, metodo: &Metodo, bin: &Path, version: Option<&str>) -> Result<(), String> {
    match (metodo, version) {
        (Metodo::ClaudeNativo, Some(v)) => ejecutar(bin, &["install", v], None, LIMITE_INSTALAR).map(|_| ()),
        (Metodo::Npm { npm }, Some(v)) => {
            let paquete = cli.paquete_npm.ok_or("Sin paquete npm")?;
            let objetivo = format!("{paquete}@{v}");
            ejecutar(npm, &["install", "-g", "--no-fund", "--no-audit", &objetivo], npm.parent(), LIMITE_INSTALAR).map(|_| ())
        }
        (Metodo::Propio, _) => ejecutar(bin, &["update"], None, LIMITE_INSTALAR).map(|_| ()),
        (Metodo::CodexGestionado, Some(v)) => instalar_codex(v),
        _ => Err("Este CLI no se puede actualizar desde indeev".into()),
    }
}

fn plataforma_codex() -> Option<(&'static str, &'static str)> {
    match std::env::consts::ARCH {
        "aarch64" => Some(("darwin-arm64", "aarch64-apple-darwin")),
        "x86_64" => Some(("darwin-x64", "x86_64-apple-darwin")),
        _ => None,
    }
}

fn instalar_codex(v: &str) -> Result<(), String> {
    use base64::Engine;
    use sha2::Digest;
    clave(v).ok_or("Versión de Codex inválida")?;
    let (paquete, triple) = plataforma_codex().ok_or("Arquitectura sin motor Codex")?;
    let curl = Path::new("/usr/bin/curl");
    let meta = ejecutar(curl, &["-fsSL", "--proto", "=https", "--max-time", "30", &format!("https://registry.npmjs.org/@openai/codex/{v}-{paquete}")], None, Duration::from_secs(45))?;
    let meta: Value = serde_json::from_str(&meta).map_err(|e| format!("Respuesta inválida del registro npm: {e}"))?;
    let tarball = meta["dist"]["tarball"].as_str().unwrap_or_default();
    if tarball != format!("https://registry.npmjs.org/@openai/codex/-/codex-{v}-{paquete}.tgz") {
        return Err("El registro npm devolvió un paquete de Codex inesperado".into());
    }
    let integridad = meta["dist"]["integrity"].as_str().and_then(|i| i.strip_prefix("sha512-")).ok_or("Sin integridad sha512 en el registro")?.to_owned();
    let base = dir_codex();
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = base.join(format!(".descarga-{v}"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let limpiar = |r: Result<(), String>| {
        let _ = std::fs::remove_dir_all(&tmp);
        r
    };
    let tgz = tmp.join("codex.tgz");
    let tgz_s = tgz.to_string_lossy().into_owned();
    if let Err(e) = ejecutar(curl, &["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "2", "-o", &tgz_s, tarball], None, LIMITE_INSTALAR) {
        return limpiar(Err(e));
    }
    let bytes = std::fs::read(&tgz).map_err(|e| e.to_string())?;
    let hash = base64::engine::general_purpose::STANDARD.encode(sha2::Sha512::digest(&bytes));
    if hash != integridad {
        return limpiar(Err("Integridad incorrecta del paquete de Codex".into()));
    }
    let tmp_s = tmp.to_string_lossy().into_owned();
    if let Err(e) = ejecutar(Path::new("/usr/bin/tar"), &["-xzf", &tgz_s, "-C", &tmp_s], None, Duration::from_secs(120)) {
        return limpiar(Err(e));
    }
    let motor = tmp.join("package/vendor").join(triple);
    let codex = motor.join("bin/codex");
    let requisito = format!("-R=anchor apple generic and certificate leaf[subject.OU] = \"{CODEX_EQUIPO_FIRMA}\"");
    if let Err(e) = ejecutar(Path::new("/usr/bin/codesign"), &["--verify", "--strict", &requisito, &codex.to_string_lossy()], None, Duration::from_secs(60)) {
        return limpiar(Err(format!("La firma del motor Codex no es de OpenAI: {e}")));
    }
    for aux in ["bin/codex-code-mode-host", "codex-path/rg"] {
        let ruta = motor.join(aux);
        if ruta.exists() {
            if let Err(e) = ejecutar(Path::new("/usr/bin/codesign"), &["--verify", "--strict", &ruta.to_string_lossy()], None, Duration::from_secs(60)) {
                return limpiar(Err(format!("Firma inválida en {aux}: {e}")));
            }
        }
    }
    if version_instalada(&codex).as_deref() != Some(v) {
        return limpiar(Err(format!("El motor Codex descargado no reporta la versión {v}")));
    }
    let destino = base.join(v);
    let _ = std::fs::remove_dir_all(&destino);
    if let Err(e) = std::fs::rename(&motor, &destino) {
        return limpiar(Err(e.to_string()));
    }
    let _ = limpiar(Ok(()));
    let anterior = std::fs::read_link(base.join("actual")).ok();
    reemplazar_atomico(&base.join("actual"), |t| std::os::unix::fs::symlink(v, t))?;
    if let Ok(dir) = std::fs::read_dir(&base) {
        for e in dir.flatten() {
            let n = e.file_name();
            let conservar = n == v || anterior.as_deref().is_some_and(|a| a.as_os_str() == n) || n == "actual" || n.to_string_lossy().starts_with('.');
            if !conservar && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(())
}

fn dir_respaldos() -> PathBuf {
    super::sistema::soporte().join("clis")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Respaldo {
    Enlace { enlace: PathBuf, destino: PathBuf },

    Copia { copia: PathBuf, real: PathBuf },

    Version(String),

    Ausente { enlace: PathBuf },
}

fn respaldar(cli: &Cli, metodo: &Metodo, bin: &Path, previa: Option<&str>) -> Result<Respaldo, String> {
    match metodo {
        Metodo::ClaudeNativo => {
            let destino = std::fs::read_link(bin).map_err(|e| format!("{} no es el enlace del instalador nativo: {e}", bin.display()))?;
            Ok(Respaldo::Enlace { enlace: bin.to_path_buf(), destino })
        }
        Metodo::Npm { .. } => previa.map(|v| Respaldo::Version(v.to_owned())).ok_or_else(|| "Sin versión previa que conservar".into()),
        Metodo::Propio => {
            let real = std::fs::canonicalize(bin).map_err(|e| e.to_string())?;
            let dir = dir_respaldos();
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            }
            let copia = dir.join(format!("{}.respaldo", cli.id));
            std::fs::copy(&real, &copia).map_err(|e| format!("No se pudo respaldar {}: {e}", real.display()))?;
            Ok(Respaldo::Copia { copia, real })
        }
        Metodo::CodexGestionado => {
            let enlace = dir_codex().join("actual");
            Ok(match std::fs::read_link(&enlace) {
                Ok(destino) => Respaldo::Enlace { enlace, destino },
                Err(_) => Respaldo::Ausente { enlace },
            })
        }
        Metodo::Externo => Err("Instalación externa".into()),
    }
}

fn reemplazar_atomico(destino: &Path, crear: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let nombre = destino.file_name().and_then(|n| n.to_str()).unwrap_or("cli");
    let tmp = destino.with_file_name(format!(".{nombre}.indeev-restaura"));
    let _ = std::fs::remove_file(&tmp);
    crear(&tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, destino).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("No se pudo restaurar {}: {e}", destino.display())
    })
}

fn restaurar(cli: &Cli, metodo: &Metodo, bin: &Path, r: &Respaldo) -> Result<(), String> {
    match r {
        Respaldo::Enlace { enlace, destino } => reemplazar_atomico(enlace, |tmp| std::os::unix::fs::symlink(destino, tmp)),
        Respaldo::Copia { copia, real } => reemplazar_atomico(real, |tmp| std::fs::copy(copia, tmp).map(|_| ())),
        Respaldo::Version(v) => instalar(cli, metodo, bin, Some(v)),
        Respaldo::Ausente { enlace } => match std::fs::remove_file(enlace) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
    }
}

#[derive(Clone, Debug, Default)]
pub struct EstadoCli {
    pub fase: &'static str,
    pub instalada: Option<String>,
    pub ultima: Option<String>,
    pub metodo: Option<&'static str>,
    pub error: Option<String>,
    pub ultimo_chequeo_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cambio {
    pub id: &'static str,
    pub nombre: &'static str,
    pub de: Option<String>,
    pub a: String,
}

pub trait Sistema {
    fn version(&self, bin: &Path) -> Option<String>;
    fn ultima(&self, cli: &Cli, metodo: &Metodo) -> Option<String>;
    fn instalar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, version: Option<&str>) -> Result<(), String>;
    fn respaldar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, previa: Option<&str>) -> Result<Respaldo, String>;
    fn restaurar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, r: &Respaldo) -> Result<(), String>;
}

struct SistemaReal;

impl Sistema for SistemaReal {
    fn version(&self, bin: &Path) -> Option<String> {
        if bin.starts_with(dir_codex()) {
            return super::sistema::ruta_bin("codex").and_then(|b| version_instalada(&b));
        }
        version_instalada(bin)
    }
    fn ultima(&self, cli: &Cli, metodo: &Metodo) -> Option<String> {
        match metodo {
            Metodo::ClaudeNativo | Metodo::Npm { .. } | Metodo::CodexGestionado => cli.paquete_npm.and_then(|p| ultima_npm(p).ok()),
            _ => None,
        }
    }
    fn instalar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, version: Option<&str>) -> Result<(), String> {
        instalar(cli, metodo, bin, version)
    }
    fn respaldar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, previa: Option<&str>) -> Result<Respaldo, String> {
        respaldar(cli, metodo, bin, previa)
    }
    fn restaurar(&self, cli: &Cli, metodo: &Metodo, bin: &Path, r: &Respaldo) -> Result<(), String> {
        restaurar(cli, metodo, bin, r)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Desenlace {
    Instalada(String),

    SinCambio(String),

    Recuperada { error: String, rechazar: Option<String> },

    Rota { error: String, rechazar: Option<String> },
}

fn clave_desde(previa: Option<&str>) -> String {
    format!("desde-{}", previa.unwrap_or("?"))
}

fn transaccion(sis: &dyn Sistema, cli: &Cli, metodo: &Metodo, bin: &Path, objetivo: Option<&str>, previa: Option<&str>) -> Desenlace {
    let respaldo = match previa.map(|_| sis.respaldar(cli, metodo, bin, previa)) {
        Some(Ok(r)) => Some(r),
        Some(Err(e)) => return Desenlace::SinCambio(format!("No se pudo preparar la vuelta atrás: {e}")),

        None => None,
    };
    let resultado = sis.instalar(cli, metodo, bin, objetivo);
    let despues = sis.version(bin);
    let correcta = match (objetivo, despues.as_deref(), previa) {
        (Some(o), Some(d), _) => d == o,

        (None, Some(d), Some(p)) => es_mayor(p, d) != Some(true),
        (None, Some(_), None) => true,
        _ => false,
    };
    if resultado.is_ok() && correcta {
        return Desenlace::Instalada(despues.unwrap_or_default());
    }
    let motivo = match &resultado {
        Err(e) => e.clone(),
        Ok(()) => format!("{} no arrancó con la versión {}", cli.nombre, objetivo.or(despues.as_deref()).unwrap_or("nueva")),
    };
    if despues.is_some() && despues.as_deref() == previa {
        return Desenlace::SinCambio(motivo);
    }

    let rechazar = resultado.is_ok().then(|| match (objetivo, metodo) {
        (_, Metodo::Propio) => clave_desde(previa),
        (Some(o), _) => o.to_owned(),
        (None, _) => clave_desde(previa),
    });
    let (Some(r), Some(p)) = (respaldo, previa) else {
        return Desenlace::Rota { error: format!("{motivo}. Reinstala {} manualmente.", cli.nombre), rechazar };
    };
    match sis.restaurar(cli, metodo, bin, &r) {
        Ok(()) if sis.version(bin).as_deref() == Some(p) => Desenlace::Recuperada { error: format!("{motivo}; se mantiene {p}"), rechazar },
        Ok(()) => Desenlace::Rota { error: format!("{motivo}; tras restaurar, {} no arranca. Reinstálalo.", cli.nombre), rechazar },
        Err(e) => Desenlace::Rota { error: format!("{motivo}; no se pudo volver a {p}: {e}. Reinstala {}.", cli.nombre), rechazar },
    }
}

pub fn revisar_cli(
    sis: &dyn Sistema,
    cli: &Cli,
    bin: &Path,
    metodo: &Metodo,
    rechazadas: &mut BTreeSet<String>,
    forzar: bool,
) -> (EstadoCli, Option<Cambio>) {
    let mut est = EstadoCli { metodo: Some(metodo.etiqueta()), ..Default::default() };
    let inicial = sis.version(bin);
    est.instalada = inicial.clone();
    if *metodo == Metodo::Externo {
        est.fase = "externo";
        return (est, None);
    }
    let mut actual = inicial.clone();
    let mut rota = false;
    let mut aplicar = |objetivo: Option<&str>, actual: &mut Option<String>, est: &mut EstadoCli, rech: &mut BTreeSet<String>| -> bool {
        match transaccion(sis, cli, metodo, bin, objetivo, actual.as_deref()) {
            Desenlace::Instalada(v) => {
                *actual = Some(v);
                true
            }
            Desenlace::SinCambio(e) => {
                est.error = Some(e);
                false
            }
            Desenlace::Recuperada { error, rechazar } => {
                rech.extend(rechazar);
                est.error = Some(error);
                false
            }
            Desenlace::Rota { error, rechazar } => {
                rech.extend(rechazar);
                est.error = Some(error);
                *actual = None;
                rota = true;
                false
            }
        }
    };
    let rechazada = |v: &str, rech: &BTreeSet<String>| !forzar && rech.contains(v);

    if *metodo == Metodo::Propio {
        if !rechazada(&clave_desde(actual.as_deref()), rechazadas) {
            aplicar(None, &mut actual, &mut est, rechazadas);
        }
        if est.error.is_none() && actual.as_deref().is_some_and(|a| es_mayor(cli.probada, a) == Some(true)) {
            est.error = Some(format!("Sigue en {} y la versión probada es {}", actual.as_deref().unwrap_or("?"), cli.probada));
        }
    } else {
        let bajo_piso = actual.as_deref().is_none_or(|v| es_mayor(cli.probada, v) == Some(true));
        let piso_ok = !bajo_piso || rechazada(cli.probada, rechazadas) || aplicar(Some(cli.probada), &mut actual, &mut est, rechazadas);

        let ultima = sis.ultima(cli, metodo);
        est.ultima = ultima.clone();
        if let (true, Some(u), Some(a)) = (piso_ok, &ultima, actual.clone()) {
            if es_mayor(u, &a) == Some(true) && !rechazada(u, rechazadas) {
                aplicar(Some(u), &mut actual, &mut est, rechazadas);
            }
        }
    }

    est.instalada = actual.clone();
    est.fase = if rota { "roto" } else if est.error.is_some() { "error" } else { "al_dia" };
    let cambio = match (&actual, &inicial) {
        (Some(a), i) if i.as_deref() != Some(a.as_str()) => Some(Cambio { id: cli.id, nombre: cli.nombre, de: i.clone(), a: a.clone() }),
        _ => None,
    };
    (est, cambio)
}

fn ahora_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn bloquear<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn ruta_rechazadas() -> PathBuf {
    dir_respaldos().join("rechazadas.json")
}

fn cargar_rechazadas() -> BTreeMap<String, BTreeSet<String>> {
    std::fs::read(ruta_rechazadas()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn guardar_rechazadas(r: &BTreeMap<String, BTreeSet<String>>) {
    if let Ok(b) = serde_json::to_vec_pretty(r) {
        let _ = super::sistema::escribir_privado_0600(&ruta_rechazadas(), &b);
    }
}

#[derive(Default)]
pub struct MotorClis {
    estado: Mutex<BTreeMap<&'static str, EstadoCli>>,
    ocupado: AtomicBool,
}

impl MotorClis {
    pub fn estado_json(&self) -> Value {
        let e = bloquear(&self.estado);
        let clis: Vec<Value> = CLIS
            .iter()
            .map(|c| {
                let s = e.get(c.id).cloned().unwrap_or(EstadoCli { fase: "sin_revisar", ..Default::default() });
                json!({
                    "id": c.id, "nombre": c.nombre, "probada": c.probada, "fase": s.fase,
                    "instalada": s.instalada, "ultima": s.ultima, "metodo": s.metodo, "error": s.error,
                    "ultimoChequeoMs": s.ultimo_chequeo_ms,
                })
            })
            .collect();
        json!({ "ocupado": self.ocupado.load(Ordering::SeqCst), "clis": clis })
    }

    pub async fn revisar<R: Runtime>(self: &Arc<Self>, app: &AppHandle<R>, forzar: bool) -> Value {
        if self.ocupado.swap(true, Ordering::SeqCst) {
            return self.estado_json();
        }
        let _ = app.emit("clis", self.estado_json());
        let yo = self.clone();
        let app2 = app.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let mut rechazadas = cargar_rechazadas();
            for cli in &CLIS {
                if cli.id == "codex" {
                    if let Some(vigente) = codex_gestionado_vigente(super::sistema::hay_codex_empaquetado()) {
                        if version_instalada(&vigente).is_none() {
                            let _ = std::fs::remove_file(dir_codex().join("actual"));
                            super::bitacora::seguridad("warn", "clis", "codex_gestionado_retirado", "app", "error", json!({ "ruta": vigente }));
                        }
                    }
                    let bin = dir_codex().join("actual/bin/codex");
                    yo.revisar_uno(&app2, cli, &bin, &Metodo::CodexGestionado, &mut rechazadas, forzar);
                    continue;
                }

                let bin = if cli.id == "claude" { super::sistema::ruta_claude() } else { super::sistema::ruta_bin(cli.binario) };
                let Some(bin) = bin else {
                    bloquear(&yo.estado).insert(cli.id, EstadoCli { fase: "no_instalado", ultimo_chequeo_ms: Some(ahora_ms()), ..Default::default() });
                    continue;
                };
                let real = std::fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone());
                let metodo = detectar_metodo(cli, &real, &super::sistema::home());
                yo.revisar_uno(&app2, cli, &bin, &metodo, &mut rechazadas, forzar);
            }
            guardar_rechazadas(&rechazadas);
        })
        .await;
        self.ocupado.store(false, Ordering::SeqCst);
        let e = self.estado_json();
        let _ = app.emit("clis", e.clone());
        e
    }

    fn revisar_uno<R: Runtime>(&self, app: &AppHandle<R>, cli: &'static Cli, bin: &Path, metodo: &Metodo, rechazadas: &mut BTreeMap<String, BTreeSet<String>>, forzar: bool) {
        bloquear(&self.estado).entry(cli.id).or_default().fase = "revisando";
        let _ = app.emit("clis", self.estado_json());
        let mut r = rechazadas.remove(cli.id).unwrap_or_default();
        let (mut est, cambio) = revisar_cli(&SistemaReal, cli, bin, metodo, &mut r, forzar);
        if !r.is_empty() {
            rechazadas.insert(cli.id.to_owned(), r);
        }
        est.ultimo_chequeo_ms = Some(ahora_ms());
        if let Some(e) = &est.error {
            super::bitacora::seguridad("warn", "clis", "cli_actualizacion_fallida", "app", "error", json!({ "cli": cli.id, "error": e }));
        }
        bloquear(&self.estado).insert(cli.id, est);
        if let Some(c) = cambio {
            super::bitacora::seguridad("info", "clis", "cli_actualizado", "app", "ok", json!({ "cli": c.id, "de": c.de, "a": c.a }));
            let _ = app.emit("clis-actualizado", json!({ "id": c.id, "nombre": c.nombre, "de": c.de, "a": c.a }));
        }
    }

    pub fn iniciar_ciclo<R: Runtime>(app: AppHandle<R>, motor: Arc<MotorClis>) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(PRIMERA_REVISION).await;
            loop {
                motor.revisar(&app, false).await;
                tokio::time::sleep(INTERVALO).await;
            }
        });
    }
}
