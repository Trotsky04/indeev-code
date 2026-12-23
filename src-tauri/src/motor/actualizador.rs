//! Actualización firmada: descarga en segundo plano, verificación y aplicación con reinicio.

#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const CLAVE_TOKEN: &str = "ota_github_token";

pub const CLAVE_TOKEN_RAPIDA: &str = "cred:ota_github_token";

pub const MANIFIESTO: &str = "latest.json";
const INTERVALO: Duration = Duration::from_secs(30 * 60);
const PRIMERA_BUSQUEDA: Duration = Duration::from_secs(45);

pub fn repo() -> Option<&'static str> {
    option_env!("INDEEV_OTA_REPO").filter(|r| !r.is_empty())
}

pub fn version_actual() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Default)]
struct Estado {
    fase: &'static str,
    version_nueva: Option<String>,
    notas: Option<String>,
    fecha: Option<String>,
    ultimo_chequeo_ms: Option<u64>,
    error: Option<String>,
    descargado: u64,
    total: Option<u64>,

    origen_token: Option<&'static str>,
}

pub struct MotorOta {
    estado: Mutex<Estado>,
    paquete: Mutex<Option<(Update, Vec<u8>)>>,
    ocupado: AtomicBool,
}

impl Default for MotorOta {
    fn default() -> Self {
        Self { estado: Mutex::new(Estado { fase: "inactiva", ..Default::default() }), paquete: Mutex::new(None), ocupado: AtomicBool::new(false) }
    }
}

fn ahora_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn bloquear<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl MotorOta {
    pub fn estado_json(&self) -> Value {
        let e = bloquear(&self.estado);
        json!({
            "fase": e.fase,
            "versionActual": version_actual(),
            "versionNueva": e.version_nueva,
            "notas": e.notas,
            "fecha": e.fecha,
            "ultimoChequeoMs": e.ultimo_chequeo_ms,
            "error": e.error,
            "descargado": e.descargado,
            "total": e.total,
            "origenToken": e.origen_token,
            "repoConfigurado": repo().is_some(),
            "tokenConfigurado": super::extras::secreto_hay(CLAVE_TOKEN) || super::extras::secreto_hay(CLAVE_TOKEN_RAPIDA),
        })
    }

    fn fijar<R: Runtime>(&self, app: &AppHandle<R>, f: impl FnOnce(&mut Estado)) {
        f(&mut bloquear(&self.estado));
        let _ = app.emit("actualizacion", self.estado_json());
    }

    pub async fn buscar<R: Runtime>(&self, app: &AppHandle<R>) -> Value {
        self.buscar_con(app, true).await
    }

    pub async fn consultar<R: Runtime>(&self, app: &AppHandle<R>) -> Value {
        self.buscar_con(app, false).await
    }

    async fn buscar_con<R: Runtime>(&self, app: &AppHandle<R>, descargar: bool) -> Value {
        if bloquear(&self.paquete).is_some() || self.ocupado.swap(true, Ordering::SeqCst) {
            return self.estado_json();
        }
        let r = self.buscar_y_descargar(app, descargar).await;
        if let Err(e) = r {
            self.fijar(app, |s| {
                s.fase = "error";
                s.error = Some(e.clone());
            });
            super::bitacora::seguridad("warn", "ota", "ota_busqueda_fallida", "app", "error", json!({ "error": e }));
        }
        self.ocupado.store(false, Ordering::SeqCst);
        self.estado_json()
    }

    async fn buscar_y_descargar<R: Runtime>(&self, app: &AppHandle<R>, descargar: bool) -> Result<(), String> {
        let Some(repo) = repo() else {
            self.fijar(app, |s| s.fase = "desactivada");
            return Ok(());
        };

        if app.try_state::<std::sync::Arc<super::auth::MotorAuth>>().is_none_or(|a| a.esta_bloqueada()) {
            return Ok(());
        }
        let Some((token, origen)) = token() else {
            self.fijar(app, |s| {
                s.fase = "sin_token";
                s.error = None;
            });
            return Ok(());
        };
        self.fijar(app, |s| {
            s.fase = "buscando";
            s.error = None;
            s.origen_token = Some(origen);
        });
        let release = {
            let (repo, token) = (repo.to_owned(), token.clone());
            tauri::async_runtime::spawn_blocking(move || release_mas_reciente(&repo, &token)).await.map_err(|e| e.to_string())??
        };
        let Some(url) = url_manifiesto(&release) else {
            self.fijar(app, |s| {
                s.fase = "al_dia";
                s.ultimo_chequeo_ms = Some(ahora_ms());
            });
            return Ok(());
        };
        let update = app
            .updater_builder()
            .endpoints(vec![url.parse().map_err(|e| format!("URL de manifiesto inválida: {e}"))?])
            .map_err(|e| e.to_string())?
            .header("Authorization", format!("Bearer {token}"))
            .map_err(|e| e.to_string())?
            .header("Accept", "application/octet-stream")
            .map_err(|e| e.to_string())?
            .header("X-GitHub-Api-Version", "2022-11-28")
            .map_err(|e| e.to_string())?
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| format!("No se pudo leer el manifiesto: {e}"))?;
        let Some(update) = update else {
            self.fijar(app, |s| {
                s.fase = "al_dia";
                s.version_nueva = None;
                s.ultimo_chequeo_ms = Some(ahora_ms());
            });
            return Ok(());
        };

        if !url_paquete_valida(update.download_url.as_str(), repo) {
            return Err("El manifiesto apunta a un paquete fuera de los releases del repositorio; se rechaza.".into());
        }
        let (version, notas, fecha) = (update.version.clone(), update.body.clone(), update.date.map(|d| d.to_string()));
        if !descargar {
            self.fijar(app, |s| {
                s.fase = "disponible";
                s.version_nueva = Some(version.clone());
                s.notas = notas.clone();
                s.fecha = fecha.clone();
                s.ultimo_chequeo_ms = Some(ahora_ms());
            });
            return Ok(());
        }
        self.fijar(app, |s| {
            s.fase = "descargando";
            s.version_nueva = Some(version.clone());
            s.notas = notas.clone();
            s.fecha = fecha.clone();
            s.descargado = 0;
            s.total = None;
            s.ultimo_chequeo_ms = Some(ahora_ms());
        });
        let mut ultimo_aviso = 0u64;
        let bytes = update
            .download(
                |n, total| {
                    let mut e = bloquear(&self.estado);
                    e.descargado += n as u64;
                    e.total = total;

                    if e.descargado - ultimo_aviso >= 1_048_576 {
                        ultimo_aviso = e.descargado;
                        drop(e);
                        let _ = app.emit("actualizacion", self.estado_json());
                    }
                },
                || {},
            )
            .await
            .map_err(|e| format!("La descarga o la verificación de firma falló: {e}"))?;
        *bloquear(&self.paquete) = Some((update, bytes));
        self.fijar(app, |s| s.fase = "lista");
        super::bitacora::seguridad("info", "ota", "ota_lista", "app", "ok", json!({ "version": version }));
        Ok(())
    }

    pub fn instalar<R: Runtime>(&self, app: &AppHandle<R>) -> Result<String, String> {
        let Some((update, bytes)) = bloquear(&self.paquete).take() else {
            return Err("No hay una actualización descargada y verificada.".into());
        };
        let version = update.version.clone();
        self.fijar(app, |s| s.fase = "instalando");
        if let Err(e) = update.install(&bytes) {
            let msg = format!("No se pudo instalar la actualización: {e}");
            *bloquear(&self.paquete) = Some((update, bytes));
            self.fijar(app, |s| {
                s.fase = "lista";
                s.error = Some(msg.clone());
            });
            return Err(msg);
        }
        super::bitacora::seguridad("info", "ota", "ota_instalada", "usuario", "ok", json!({ "de": version_actual(), "a": version }));
        Ok(version)
    }

    pub fn iniciar_ciclo<R: Runtime>(app: AppHandle<R>, motor: std::sync::Arc<MotorOta>) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(PRIMERA_BUSQUEDA).await;
            loop {
                motor.buscar(&app).await;
                tokio::time::sleep(INTERVALO).await;
            }
        });
    }
}

fn token() -> Option<(String, &'static str)> {
    for clave in [CLAVE_TOKEN, CLAVE_TOKEN_RAPIDA] {
        if let Some(t) = super::extras::secreto_leer(clave).map(|t| t.trim().to_owned()).filter(|t| token_valido(t)) {
            return Some((t, "llavero"));
        }
    }

    let gh = gh_confiable()?;
    let o = Command::new(gh)
        .args(["auth", "token"])
        .env_clear()
        .env("HOME", std::env::var_os("HOME")?)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let t = String::from_utf8(o.stdout).ok()?.trim().to_owned();
    token_valido(&t).then_some((t, "gh"))
}

fn gh_confiable() -> Option<&'static str> {
    ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"].into_iter().find(|r| binario_confiable(std::path::Path::new(r)))
}

fn binario_confiable(ruta: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(real) = std::fs::canonicalize(ruta) else { return false };

    let Some(uid) = std::env::var_os("HOME").and_then(|h| std::fs::metadata(h).ok()).map(|m| m.uid()) else { return false };
    let seguro = |m: &std::fs::Metadata| (m.uid() == 0 || m.uid() == uid) && m.mode() & 0o022 == 0;
    let Ok(m) = std::fs::metadata(&real) else { return false };
    if !m.is_file() || !seguro(&m) {
        return false;
    }
    real.parent().and_then(|d| std::fs::metadata(d).ok()).is_some_and(|m| seguro(&m))
}

fn url_paquete_valida(url: &str, repo: &str) -> bool {
    let Ok(u) = tauri::Url::parse(url) else { return false };
    let prefijo = format!("/repos/{repo}/releases/assets/");
    u.scheme() == "https"
        && u.host_str() == Some("api.github.com")
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && u.path().strip_prefix(&prefijo).is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

fn token_valido(t: &str) -> bool {
    !t.is_empty() && t.len() < 512 && t.chars().all(|c| c.is_ascii_graphic())
}

fn release_mas_reciente(repo: &str, token: &str) -> Result<Value, String> {
    if !token_valido(token) {
        return Err("El token de GitHub de la OTA no es válido.".into());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let mut hijo = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "20", "-w", "\n%{http_code}", "-H", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo ejecutar curl: {e}"))?;
    if let Some(mut entrada) = hijo.stdin.take() {
        let cabeceras = format!(
            "Authorization: Bearer {token}\nAccept: application/vnd.github+json\nX-GitHub-Api-Version: 2022-11-28\nUser-Agent: indeev-code-ota\n"
        );
        entrada.write_all(cabeceras.as_bytes()).map_err(|e| e.to_string())?;
    }
    let salida = hijo.wait_with_output().map_err(|e| e.to_string())?;
    let texto = String::from_utf8_lossy(&salida.stdout);
    let (cuerpo, codigo) = texto.rsplit_once('\n').unwrap_or((&texto, ""));
    match codigo.trim() {
        "200" => serde_json::from_str(cuerpo).map_err(|e| format!("Respuesta de GitHub inválida: {e}")),
        "404" => Err("No hay releases publicados, o el token no tiene acceso al repositorio.".into()),
        "401" | "403" => Err("GitHub rechazó el token de la OTA (revisa que tenga lectura del repositorio).".into()),
        "" => Err(format!("Sin conexión con GitHub: {}", String::from_utf8_lossy(&salida.stderr).trim())),
        c => Err(format!("GitHub respondió {c} al buscar actualizaciones.")),
    }
}

pub fn url_manifiesto(release: &Value) -> Option<String> {
    release["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == MANIFIESTO)
        .and_then(|a| a["url"].as_str())
        .filter(|u| u.starts_with("https://api.github.com/"))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binario_escribible_por_otros_no_es_confiable() {
        let d = std::env::temp_dir().join(format!("ota-bin-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let b = d.join("gh");
        std::fs::write(&b, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(binario_confiable(&b));
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!binario_confiable(&b));
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!binario_confiable(&b), "carpeta escribible por otros");
        assert!(!binario_confiable(&d.join("no-existe")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn el_paquete_solo_se_descarga_de_un_asset_del_mismo_repo() {
        let ok = "https://api.github.com/repos/o/r/releases/assets/123";
        assert!(url_paquete_valida(ok, "o/r"));
        for malo in [
            "https://evil.example/repos/o/r/releases/assets/123",
            "http://api.github.com/repos/o/r/releases/assets/123",
            "https://api.github.com/repos/otro/r/releases/assets/123",
            "https://api.github.com/repos/o/r/releases/assets/123/../../x",
            "https://api.github.com/repos/o/r/releases/assets/abc",
            "https://api.github.com:8443/repos/o/r/releases/assets/123",
            "https://u:p@api.github.com/repos/o/r/releases/assets/123",
            "https://api.github.com/repos/o/r/releases/assets/123?x=1",
            "https://api.github.com.evil.example/repos/o/r/releases/assets/123",
        ] {
            assert!(!url_paquete_valida(malo, "o/r"), "{malo}");
        }
    }

    #[test]
    fn manifiesto_solo_por_url_de_api_de_github() {
        let rel = json!({ "assets": [
            { "name": "indeev-code.app.tar.gz", "url": "https://api.github.com/repos/o/r/releases/assets/1" },
            { "name": "latest.json", "url": "https://api.github.com/repos/o/r/releases/assets/2" }
        ]});
        assert_eq!(url_manifiesto(&rel).as_deref(), Some("https://api.github.com/repos/o/r/releases/assets/2"));
        assert_eq!(url_manifiesto(&json!({ "assets": [] })), None);
        let ajeno = json!({ "assets": [{ "name": "latest.json", "url": "https://evil.example/latest.json" }] });
        assert_eq!(url_manifiesto(&ajeno), None, "sólo se acepta la API de GitHub");
    }

    #[test]
    fn token_que_inyecta_cabeceras_se_rechaza() {
        assert!(token_valido("ghx_AbC123"));
        assert!(!token_valido(""));
        assert!(!token_valido("abc\nX-Evil: 1"));
        assert!(!token_valido("abc def"));
        assert!(release_mas_reciente("o/r", "a\nb").unwrap_err().contains("no es válido"));
    }

    #[test]
    fn estado_inicial_sin_paquete_y_sin_secretos() {
        let m = MotorOta::default();
        let e = m.estado_json();
        assert_eq!(e["fase"], "inactiva");
        assert_eq!(e["versionActual"], version_actual());
        assert!(e.get("token").is_none());
    }
}
