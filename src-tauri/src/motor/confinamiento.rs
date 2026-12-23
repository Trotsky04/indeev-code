//! Confinamiento de procesos hijos y verificación de firma de binarios externos.

use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub const TEAM_ID_CLOUDFLARE: &str = "68WVV388M8";

fn requisito_cloudflare() -> String {
    format!("=anchor apple generic and certificate leaf[subject.OU] = \"{TEAM_ID_CLOUDFLARE}\"")
}

pub fn killpg_grupo(pgid: u32, senal: i32) -> Result<(), String> {
    if pgid <= 1 || pgid > i32::MAX as u32 {
        return Err(format!("pgid inválido para killpg: {pgid}"));
    }
    let propio_pid = std::process::id();
    if pgid == propio_pid {
        return Err("killpg rechazado: el pgid coincide con el proceso de indeev-code".into());
    }
    #[cfg(unix)]
    {
        // SAFETY: `getpgrp` no recibe punteros ni puede fallar (POSIX).
        let propio_grupo = unsafe { libc::getpgrp() };
        if propio_grupo > 0 && pgid == propio_grupo as u32 {
            return Err("killpg rechazado: el pgid coincide con el grupo de indeev-code".into());
        }
        // SAFETY: `killpg` sólo recibe enteros validados arriba; no hay memoria compartida ni punteros.
        let rc = unsafe { libc::killpg(pgid as libc::pid_t, senal) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("killpg({pgid}, {senal}) falló: {}", std::io::Error::last_os_error()))
        }
    }
    #[cfg(not(unix))]
    {
        let _ = senal;
        Err("killpg no disponible en esta plataforma".into())
    }
}

pub fn matar_grupo_proceso(pid: Option<u32>) {
    let Some(p) = pid else { return };
    #[cfg(unix)]
    {
        if killpg_grupo(p, libc::SIGTERM).is_ok() {
            std::thread::sleep(Duration::from_millis(150));
        }
        let _ = killpg_grupo(p, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = (p, Duration::from_millis(0));
    }
}

pub(crate) fn parsear_team_id(salida: &str) -> Option<String> {
    salida.lines().find_map(|l| {
        let v = l.trim().strip_prefix("TeamIdentifier=")?.trim();
        (!v.is_empty() && v != "not set").then(|| v.to_owned())
    })
}

fn ejecutar_codesign(args: &[&str], bin: &Path) -> Result<(bool, String), String> {
    let out = Command::new("/usr/bin/codesign")
        .args(args)
        .arg(bin)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .map_err(|e| format!("No se pudo ejecutar /usr/bin/codesign: {e}"))?;
    let mut txt = String::from_utf8_lossy(&out.stderr).into_owned();
    txt.push_str(&String::from_utf8_lossy(&out.stdout));
    Ok((out.status.success(), txt))
}

pub const ARCHIVOS_CREDENCIALES_CARGO: [&str; 4] = ["credentials.toml", "credentials", "config.toml", "config"];

pub fn dirs_cargo_home() -> Vec<std::path::PathBuf> {
    let mut base: Vec<std::path::PathBuf> = Vec::new();
    let env_cargo = std::env::var("CARGO_HOME")
        .ok()
        .or_else(|| super::sistema::entorno().get("CARGO_HOME").cloned())
        .filter(|v| !v.trim().is_empty())
        .map(std::path::PathBuf::from);
    base.extend(env_cargo);
    base.push(super::sistema::home().join(".cargo"));
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    for d in base {
        for v in [Some(d.clone()), std::fs::canonicalize(&d).ok()].into_iter().flatten() {
            if v.is_absolute() && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

fn escapar_sbpl_conf(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn regla_deny_credenciales_cargo_para(dirs: &[std::path::PathBuf]) -> String {
    if dirs.is_empty() {
        return String::new();
    }
    let mut r = String::from("(deny file-read* file-write*");
    for d in dirs {
        for a in ARCHIVOS_CREDENCIALES_CARGO {
            r.push_str(&format!("\n  (literal \"{}\")", escapar_sbpl_conf(&d.join(a))));
        }
    }
    r.push_str(")\n");
    r
}

pub fn regla_deny_credenciales_cargo() -> String {
    regla_deny_credenciales_cargo_para(&dirs_cargo_home())
}

pub(crate) type HuellaArchivo = (u64, i64, u64, i64);

pub(crate) fn huella_archivo(p: &Path) -> Option<HuellaArchivo> {
    let md = std::fs::metadata(p).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((
            md.len(),
            md.mtime().saturating_mul(1_000_000_000).saturating_add(md.mtime_nsec()),
            md.ino(),
            md.ctime().saturating_mul(1_000_000_000).saturating_add(md.ctime_nsec()),
        ))
    }
    #[cfg(not(unix))]
    {
        Some((md.len(), 0, 0, 0))
    }
}

type CacheFirmas = std::collections::HashMap<std::path::PathBuf, (HuellaArchivo, Result<Value, String>)>;

fn cache_firmas() -> &'static std::sync::Mutex<CacheFirmas> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<CacheFirmas>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub fn verificar_firma_cloudflared(bin: &Path) -> Result<Value, String> {
    let real = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    let huella = huella_archivo(&real);
    if let Some(h) = huella {
        let g = cache_firmas().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((h_prev, r)) = g.get(&real) {
            if *h_prev == h {
                return r.clone();
            }
        }
    }
    let r = verificar_firma_cloudflared_fresca(bin);

    if let (Some(h), Some(h_post)) = (huella, huella_archivo(&real)) {
        if h == h_post {
            let mut g = cache_firmas().lock().unwrap_or_else(|e| e.into_inner());
            if g.len() > 32 {
                g.clear();
            }
            g.insert(real, (h, r.clone()));
        }
    }
    r
}

fn verificar_firma_cloudflared_fresca(bin: &Path) -> Result<Value, String> {
    let fallo = |detalle: String| format!("[FIRMA_CLOUDFLARED_INVALIDA] {detalle}");
    let meta = std::fs::symlink_metadata(bin)
        .map_err(|e| fallo(format!("No existe el binario {}: {e}", bin.display())))?;

    let real = if meta.file_type().is_symlink() {
        std::fs::canonicalize(bin).map_err(|e| fallo(format!("Symlink roto {}: {e}", bin.display())))?
    } else {
        bin.to_path_buf()
    };
    if !std::fs::metadata(&real).map(|m| m.is_file()).unwrap_or(false) {
        return Err(fallo(format!("{} no es un archivo regular", real.display())));
    }
    if !cfg!(target_os = "macos") {
        return Err(fallo("La verificación codesign sólo está disponible en macOS".into()));
    }

    let (ok_verify, txt_verify) = ejecutar_codesign(&["--verify", "--deep", "--strict"], &real).map_err(fallo)?;
    if !ok_verify {
        return Err(fallo(format!("codesign --verify --deep --strict rechazó {}: {}", real.display(), txt_verify.trim())));
    }
    let req = requisito_cloudflare();
    let (ok_req, txt_req) = ejecutar_codesign(&["-R", &req, "-v"], &real).map_err(fallo)?;
    if !ok_req {
        return Err(fallo(format!(
            "El binario no satisface el requisito de Cloudflare ({TEAM_ID_CLOUDFLARE}): {}",
            txt_req.trim()
        )));
    }
    let (_, txt_dv) = ejecutar_codesign(&["-dv", "--verbose=4"], &real).map_err(fallo)?;
    let team = parsear_team_id(&txt_dv);
    if team.as_deref() != Some(TEAM_ID_CLOUDFLARE) {
        return Err(fallo(format!(
            "TeamIdentifier inesperado: {} (se exige {TEAM_ID_CLOUDFLARE})",
            team.unwrap_or_else(|| "ausente".into())
        )));
    }
    let autoridad = txt_dv
        .lines()
        .find_map(|l| l.trim().strip_prefix("Authority=").map(str::to_owned))
        .unwrap_or_default();
    Ok(json!({
        "firmaVerificada": true,
        "teamId": TEAM_ID_CLOUDFLARE,
        "detalleFirma": format!("{autoridad} · codesign --verify --deep --strict OK · requisito anchor apple generic + OU={TEAM_ID_CLOUDFLARE} OK"),
        "ruta": real.to_string_lossy(),
    }))
}

pub fn estado_firma_cloudflared(bin: Option<&Path>) -> Value {
    match bin {
        None => json!({ "firmaVerificada": false, "teamId": TEAM_ID_CLOUDFLARE, "detalleFirma": "cloudflared no instalado" }),
        Some(b) => match verificar_firma_cloudflared(b) {
            Ok(v) => v,
            Err(e) => json!({ "firmaVerificada": false, "teamId": TEAM_ID_CLOUDFLARE, "detalleFirma": e }),
        },
    }
}

pub fn estado_firma_cloudflared_cacheado(bin: Option<&Path>) -> Value {
    let Some(b) = bin else { return estado_firma_cloudflared(None) };
    let real = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    if let Some(h) = huella_archivo(&real) {
        let g = cache_firmas().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((h_prev, r)) = g.get(&real) {
            if *h_prev == h {
                return match r {
                    Ok(v) => v.clone(),
                    Err(e) => json!({ "firmaVerificada": false, "teamId": TEAM_ID_CLOUDFLARE, "detalleFirma": e }),
                };
            }
        }
    }
    precalentar_firma_cloudflared(b);
    json!({
        "firmaVerificada": false,
        "teamId": TEAM_ID_CLOUDFLARE,
        "detalleFirma": "Verificación codesign en curso",
        "pendiente": true,
    })
}

pub fn precalentar_firma_cloudflared(bin: &Path) {
    let b = bin.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("indeev-codesign-cloudflared".into())
        .spawn(move || {
            let _ = verificar_firma_cloudflared(&b);
        });
}

pub fn confinamiento_info() -> Value {
    json!({
        "seatbelt": "deny-default",
        "redNodosCodigo": "deny-network",
        "mcpSala": ["mcp__sala__*"],
        "processGroupAislado": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn killpg_rechaza_pgid_invalidos_y_el_propio_grupo() {
        assert!(killpg_grupo(0, 9).is_err());
        assert!(killpg_grupo(1, 9).is_err());
        assert!(killpg_grupo(u32::MAX, 9).is_err());
        assert!(killpg_grupo(std::process::id(), 0).is_err());
        #[cfg(unix)]
        {
            let g = unsafe { libc::getpgrp() } as u32;
            assert!(killpg_grupo(g, 0).is_err());
        }

        assert!(killpg_grupo(999_999, 0).is_err());
        matar_grupo_proceso(None);
    }

    #[cfg(unix)]
    #[test]
    fn killpg_termina_grupo_completo_con_nietos() {
        use std::os::unix::process::CommandExt;
        let mut hijo = Command::new("/bin/sh")
            .args(["-c", "sleep 30 & sleep 30 & wait"])
            .process_group(0)
            .spawn()
            .expect("sh");
        let pid = hijo.id();
        std::thread::sleep(Duration::from_millis(150));
        matar_grupo_proceso(Some(pid));
        let st = hijo.wait().expect("wait");
        assert!(!st.success());

        std::thread::sleep(Duration::from_millis(100));
        assert!(killpg_grupo(pid, 0).is_err(), "no deben quedar nietos vivos en el grupo");
    }

    #[test]
    fn parsea_team_identifier() {
        let s = "Executable=/x/cloudflared\nIdentifier=cloudflared\nAuthority=Developer ID Application: Cloudflare Inc. (68WVV388M8)\nTeamIdentifier=68WVV388M8\n";
        assert_eq!(parsear_team_id(s).as_deref(), Some("68WVV388M8"));
        assert_eq!(parsear_team_id("TeamIdentifier=not set\n"), None);
        assert_eq!(parsear_team_id("Signature=adhoc\n"), None);
        assert_eq!(parsear_team_id("  TeamIdentifier=ABCDE12345  \n").as_deref(), Some("ABCDE12345"));
    }

    #[test]
    fn rechaza_fail_closed_binario_sin_firma_de_cloudflare() {
        let dir = std::env::temp_dir().join(format!("indeev_cf_falso_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let falso = dir.join("cloudflared");
        std::fs::write(&falso, b"#!/bin/sh\necho cloudflared version 9999\n").unwrap();
        let e = verificar_firma_cloudflared(&falso).unwrap_err();
        assert!(e.starts_with("[FIRMA_CLOUDFLARED_INVALIDA]"), "{e}");

        #[cfg(target_os = "macos")]
        {
            assert!(Path::new("/usr/bin/codesign").is_file(), "macOS sin /usr/bin/codesign");
            assert!(Path::new("/bin/ls").is_file());
            let e2 = verificar_firma_cloudflared(Path::new("/bin/ls")).unwrap_err();
            assert!(e2.starts_with("[FIRMA_CLOUDFLARED_INVALIDA]"), "{e2}");
            assert!(e2.contains("68WVV388M8") || e2.to_lowercase().contains("team"), "{e2}");
        }
        assert!(verificar_firma_cloudflared(&dir.join("no-existe")).is_err());
        assert_eq!(estado_firma_cloudflared(Some(&falso))["firmaVerificada"], json!(false));
        assert_eq!(estado_firma_cloudflared(None)["firmaVerificada"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acepta_cloudflared_oficial_si_esta_instalado() {
        #[cfg(target_os = "macos")]
        assert!(Path::new("/usr/bin/codesign").is_file(), "macOS sin /usr/bin/codesign");
        let home = super::super::sistema::home();
        let candidatos = [
            home.join("Library/Application Support/indeev-code/bin/cloudflared"),
            std::path::PathBuf::from("/opt/homebrew/bin/cloudflared"),
            std::path::PathBuf::from("/usr/local/bin/cloudflared"),
        ];
        let instalados: Vec<_> = candidatos.iter().filter(|c| c.is_file()).collect();
        if instalados.is_empty() {
            eprintln!("aviso: cloudflared no instalado; verificación de firma oficial no ejercitada");
            return;
        }
        for cand in instalados {
            let v = verificar_firma_cloudflared(cand).expect("cloudflared oficial debe pasar codesign");
            assert_eq!(v["teamId"], TEAM_ID_CLOUDFLARE);
            assert_eq!(v["firmaVerificada"], true);
        }
    }

    #[test]
    fn info_confinamiento_estable() {
        let v = confinamiento_info();
        assert_eq!(v["seatbelt"], "deny-default");
        assert_eq!(v["redNodosCodigo"], "deny-network");
        assert_eq!(v["mcpSala"][0], "mcp__sala__*");
        assert_eq!(v["processGroupAislado"], true);
    }

    #[test]
    fn cache_de_firma_responde_en_microsegundos_e_invalida_al_modificar() {
        let dir = std::env::temp_dir().join(format!("indeev_cf_cache_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let falso = dir.join("cloudflared");
        std::fs::write(&falso, b"#!/bin/sh\necho falso\n").unwrap();
        let r1 = verificar_firma_cloudflared(&falso);
        assert!(r1.as_ref().unwrap_err().contains("[FIRMA_CLOUDFLARED_INVALIDA]"));
        let t0 = std::time::Instant::now();
        let r2 = verificar_firma_cloudflared(&falso);
        let dt = t0.elapsed();
        assert_eq!(r1, r2);
        assert!(dt < Duration::from_millis(1), "acierto de caché demasiado lento: {dt:?}");

        let h_antes = huella_archivo(&std::fs::canonicalize(&falso).unwrap()).unwrap();
        std::fs::write(&falso, b"#!/bin/sh\necho otro contenido distinto\n").unwrap();
        let h_despues = huella_archivo(&std::fs::canonicalize(&falso).unwrap()).unwrap();
        assert_ne!(h_antes, h_despues);
        assert!(verificar_firma_cloudflared(&falso).is_err());

        let t1 = std::time::Instant::now();
        let e = estado_firma_cloudflared_cacheado(Some(&falso));
        assert!(t1.elapsed() < Duration::from_millis(5));
        assert_eq!(e["firmaVerificada"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn deny_credenciales_cargo_gana_en_kernel_sobre_subpath_permitido() {
        let dir = std::env::temp_dir().join(format!("indeev_cargo_deny_{}_{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&dir);
        let cargo = dir.join("cargo_home");
        std::fs::create_dir_all(cargo.join("bin")).unwrap();
        for a in ARCHIVOS_CREDENCIALES_CARGO {
            std::fs::write(cargo.join(a), b"[registry]\ntoken = \"cio_FALSO_DE_PRUEBA\"\n").unwrap();
        }
        std::fs::write(cargo.join("bin").join("rustc"), b"binario").unwrap();
        let canon = std::fs::canonicalize(&cargo).unwrap();
        let perfil = format!(
            "(version 1)\n(deny default)\n(import \"system.sb\")\n(allow process-exec process-fork)\n(allow file-read-metadata)\n(allow file-read* (subpath \"/usr\") (subpath \"/bin\") (subpath \"/System\") (subpath \"{}\"))\n{}",
            canon.display(),
            regla_deny_credenciales_cargo_para(&[cargo.clone(), canon.clone()])
        );
        let cat = |p: &Path| {
            Command::new("/usr/bin/sandbox-exec")
                .arg("-p")
                .arg(&perfil)
                .arg("/bin/cat")
                .arg(p)
                .output()
                .expect("sandbox-exec")
        };
        let ok = cat(&canon.join("bin").join("rustc"));
        assert!(ok.status.success(), "bin/ debe seguir legible: {}", String::from_utf8_lossy(&ok.stderr));
        assert_eq!(ok.stdout, b"binario");
        for a in ARCHIVOS_CREDENCIALES_CARGO {
            for base in [&cargo, &canon] {
                let o = cat(&base.join(a));
                assert!(!o.status.success(), "{a} debe estar vedado por el kernel");
                assert!(o.stdout.is_empty(), "no debe filtrar contenido de {a}");
                assert!(String::from_utf8_lossy(&o.stderr).contains("Operation not permitted"), "{a}: {}", String::from_utf8_lossy(&o.stderr));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dirs_cargo_home_incluye_home_cargo_y_regla_lista_los_4_archivos() {
        let dirs = dirs_cargo_home();
        assert!(dirs.contains(&super::super::sistema::home().join(".cargo")));
        let r = regla_deny_credenciales_cargo();
        assert!(r.starts_with("(deny file-read* file-write*"));
        for a in ARCHIVOS_CREDENCIALES_CARGO {
            assert!(r.contains(&format!("/.cargo/{a}\")")), "{r}");
        }
        assert_eq!(regla_deny_credenciales_cargo_para(&[]), "");
    }
}
