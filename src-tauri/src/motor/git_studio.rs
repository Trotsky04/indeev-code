//! Git Studio: preparar, confirmar y publicar cambios con configuración endurecida.

#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::sistema;

pub(crate) const GIT_CFG_SEGURA: [&str; 20] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "safe.bareRepository=explicit",
    "-c",
    "log.showSignature=false",
    "-c",
    "gpg.program=/usr/bin/false",
    "-c",
    "gpg.ssh.program=/usr/bin/false",
    "-c",
    "gpg.x509.program=/usr/bin/false",

    "-c",
    "diff.submodule=short",
    "-c",
    "status.submoduleSummary=false",
    "-c",
    "submodule.recurse=false",
];

pub(crate) const GIT_CFG_LECTURA: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

pub(crate) const GIT_ENV_VEDADAS: [&str; 22] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_EXEC_PATH",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_EXTERNAL_DIFF",
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_TEMPLATE_DIR",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_PAGER",
    "GIT_PROXY_COMMAND",
    "GIT_NAMESPACE",
];
const MAX_DIFF_BYTES: usize = 200 * 1024;
const MAX_PARCHE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) struct SalidaGit {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) fn endurecer_comando_git(cmd: &mut Command, lectura: bool) {
    cmd.args(GIT_CFG_SEGURA);
    if lectura {
        cmd.args(GIT_CFG_LECTURA);
    }
    cmd.env_clear().envs(sistema::entorno());
    for v in GIT_ENV_VEDADAS {
        cmd.env_remove(v);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_LITERAL_PATHSPECS", "1").env("GCM_INTERACTIVE", "never");

    cmd.env("GIT_NO_LAZY_FETCH", "1");

    #[cfg(test)]
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
}

pub(crate) fn endurecer_comando_git_en(cmd: &mut Command, lectura: bool, cwd: &Path) {
    endurecer_comando_git(cmd, lectura);
    if lectura {
        match neutralizadores_filtros(cwd) {
            Ok(pares) => aplicar_config_entorno(cmd, &pares),

            Err(_) => {
                cmd.env("GIT_DIR", "/nonexistent/indeev-code-filtro-no-neutralizable");
            }
        }
    }
}

pub(crate) fn aplicar_config_entorno(cmd: &mut Command, pares: &[(String, String)]) {
    if pares.is_empty() {
        return;
    }
    cmd.env("GIT_CONFIG_COUNT", pares.len().to_string());
    for (i, (k, v)) in pares.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), k).env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
}

pub(crate) fn claves_config_local(cwd: &Path, patron: &str) -> Vec<String> {
    let Some(bin) = sistema::ruta_bin("git") else { return Vec::new() };
    let mut cmd = Command::new(bin);
    endurecer_comando_git(&mut cmd, true);
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    let Ok(out) = cmd
        .args(["config", "--show-scope", "--includes", "-z", "--name-only", "--get-regexp", patron])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let crudo = String::from_utf8_lossy(&out.stdout).into_owned();
    let campos: Vec<&str> = crudo.split('\0').collect();
    campos
        .chunks(2)
        .filter(|par| par.len() == 2 && matches!(par[0], "local" | "worktree") && !par[1].is_empty())
        .map(|par| par[1].to_owned())
        .collect()
}

pub(crate) fn neutralizadores_filtros(cwd: &Path) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for k in claves_config_local(cwd, r"^filter\..*\.(clean|smudge|process|required)$") {
        if k.contains('\n') || k.contains('\0') {
            return Err(format!("[Seguridad] Filtro del repositorio no neutralizable: {k:?}"));
        }
        let valor = if k.ends_with(".required") { "false" } else { "" };
        out.push((k, valor.to_owned()));
    }
    Ok(out)
}

fn git(top: &Path, args: &[&str], stdin: Option<&[u8]>, lectura: bool, timeout: Duration) -> Result<SalidaGit, String> {
    git_con(top, &[], args, stdin, lectura, timeout)
}

fn git_con(top: &Path, extra_cfg: &[String], args: &[&str], stdin: Option<&[u8]>, lectura: bool, timeout: Duration) -> Result<SalidaGit, String> {
    let bin = sistema::ruta_bin("git").ok_or("No encontré Git instalado en este Mac.")?;
    let mut cmd = Command::new(bin);
    endurecer_comando_git_en(&mut cmd, lectura, top);
    cmd.args(extra_cfg);
    cmd.args(args)
        .current_dir(top)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut hijo = cmd.spawn().map_err(|e| format!("Error al ejecutar git: {e}"))?;
    if let (Some(datos), Some(mut sin)) = (stdin, hijo.stdin.take()) {
        let datos = datos.to_vec();
        std::thread::spawn(move || {
            let _ = sin.write_all(&datos);
        });
    }
    let leer = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(r) = r {
                let _ = r.take(16 * 1024 * 1024).read_to_end(&mut buf);
            }
            buf
        })
    };
    let h_out = leer(hijo.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let h_err = leer(hijo.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let t0 = Instant::now();
    let estado = loop {
        match hijo.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if t0.elapsed() > timeout => {
                let _ = hijo.kill();
                let _ = hijo.wait();
                return Err(format!("git {} excedió el tiempo límite ({} s)", args.first().unwrap_or(&""), timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = String::from_utf8_lossy(&h_out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&h_err.join().unwrap_or_default()).into_owned();
    Ok(SalidaGit { ok: estado.success(), stdout, stderr })
}

fn git_lectura(top: &Path, args: &[&str]) -> Result<SalidaGit, String> {
    git(top, args, None, true, Duration::from_secs(20))
}

fn git_ok(top: &Path, args: &[&str], stdin: Option<&[u8]>, lectura: bool, timeout: Duration) -> Result<String, String> {
    let s = git(top, args, stdin, lectura, timeout)?;
    if s.ok {
        Ok(s.stdout)
    } else {
        let msg = if s.stderr.trim().is_empty() { s.stdout.trim() } else { s.stderr.trim() };
        Err(format!("git {} falló: {}", args.first().unwrap_or(&""), recortar(msg, 2000)))
    }
}

fn recortar(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut fin = max;
    while !s.is_char_boundary(fin) {
        fin -= 1;
    }
    format!("{}\n… [recortado: {} bytes en total]", &s[..fin], s.len())
}

pub fn raiz_repo(cwd: &str) -> Result<PathBuf, String> {
    let limpio = sistema::normalizar_ruta(cwd);
    if limpio.trim().is_empty() || limpio.contains('\0') {
        return Err("Carpeta vacía o inválida".into());
    }
    let p = PathBuf::from(&limpio);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("La ruta del repositorio no puede contener `..`".into());
    }
    let canon = fs::canonicalize(&p).map_err(|_| format!("No existe la carpeta: {limpio}"))?;
    if !canon.is_dir() {
        return Err(format!("No es una carpeta: {limpio}"));
    }
    let s = git_lectura(&canon, &["rev-parse", "--show-toplevel"])?;
    if !s.ok || s.stdout.trim().is_empty() {
        return Err(format!("No es un repositorio Git: {limpio}"));
    }
    let top = fs::canonicalize(s.stdout.trim()).map_err(|e| e.to_string())?;

    const MSG_WORKTREE: &str = "[Seguridad] core.worktree apunta fuera de la raíz del repositorio.";
    if !canon.starts_with(&top) || fs::symlink_metadata(top.join(".git")).is_err() {
        return Err(MSG_WORKTREE.into());
    }
    if !claves_config_local(&canon, r"^core\.worktree$").is_empty() {
        let gd = git_lectura(&canon, &["rev-parse", "--absolute-git-dir"])?;
        let padre = fs::canonicalize(gd.stdout.trim()).ok().and_then(|g| g.parent().map(Path::to_path_buf));
        if !gd.ok || padre.as_deref() != Some(top.as_path()) {
            return Err(MSG_WORKTREE.into());
        }
    }
    Ok(top)
}

fn cfg_sin_hooks() -> Vec<String> {
    ["core.hooksPath=/dev/null", "commit.gpgSign=false", "tag.gpgSign=false", "push.gpgSign=false"]
        .iter()
        .flat_map(|kv| ["-c".to_owned(), (*kv).to_owned()])
        .collect()
}

const PATRON_CONFIG_PELIGROSA: &str = r"^(filter\..*\.(clean|smudge|process)|core\.sshcommand|ssh\.variant|remote\..*\.(receivepack|uploadpack)|url\..*\.(insteadof|pushinsteadof))$";

fn rechazar_config_peligrosa(top: &Path, operacion: &str) -> Result<(), String> {
    let claves = claves_config_local(top, PATRON_CONFIG_PELIGROSA);
    if claves.is_empty() {
        return Ok(());
    }
    super::bitacora::seguridad(
        "warn",
        "git_studio",
        "git_config_peligrosa_rechazada",
        "mcp",
        "rechazado",
        json!({ "raiz": top.to_string_lossy(), "operacion": operacion, "claves": claves }),
    );
    Err(format!(
        "[Seguridad] El repositorio define localmente configuración que ejecuta programas ({}): «{operacion}» requiere bypassPermissions.",
        claves.join(", ")
    ))
}

fn cfg_firma_confiable(top: &Path) -> Vec<String> {
    let leer = |clave: &str| -> Option<String> {
        let bin = sistema::ruta_bin("git")?;
        for ambito in ["--global", "--system"] {
            let mut cmd = Command::new(&bin);
            endurecer_comando_git(&mut cmd, true);
            let out = cmd.args(["config", ambito, "--includes", "--get", clave]).current_dir(top).stdin(Stdio::null()).output().ok()?;
            let v = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if out.status.success() && !v.is_empty() && !v.contains('\n') {
                return Some(v);
            }
        }
        None
    };
    let mut out = Vec::new();
    for (clave, defecto) in [("gpg.program", "gpg"), ("gpg.ssh.program", "ssh-keygen"), ("gpg.x509.program", "gpgsm")] {
        out.push("-c".to_owned());
        out.push(format!("{clave}={}", leer(clave).unwrap_or_else(|| defecto.to_owned())));
    }
    out
}

pub(crate) fn sanitizar_url_remoto(url: &str) -> String {
    let u = url.trim();
    if let Some((esquema, resto)) = u.split_once("://") {
        let fin = resto.find('/').unwrap_or(resto.len());
        let (autoridad, ruta) = resto.split_at(fin);
        let host = autoridad.rsplit_once('@').map(|(_, h)| h).unwrap_or(autoridad);
        return format!("{esquema}://{host}{ruta}");
    }
    u.to_owned()
}

pub(crate) fn es_dir_git(componente: &str) -> bool {
    componente.eq_ignore_ascii_case(".git")
}

pub(crate) fn validar_ruta_repo(top: &Path, ruta: &str) -> Result<String, String> {
    let r = ruta.trim();
    if r.is_empty() || r.contains('\0') || r.contains('\n') || r.contains('\r') {
        return Err(format!("Ruta inválida: {ruta:?}"));
    }
    let p = Path::new(r);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("Ruta con `..` rechazada: {r}"));
    }
    let rel: PathBuf = if p.is_absolute() {
        p.strip_prefix(top)
            .map(Path::to_path_buf)
            .or_else(|_| {
                let padre = p.parent().and_then(|x| fs::canonicalize(x).ok()).ok_or(())?;
                let nombre = p.file_name().ok_or(())?;
                padre.join(nombre).strip_prefix(top).map(Path::to_path_buf).map_err(|_| ())
            })
            .map_err(|_| format!("Ruta fuera del repositorio: {r}"))?
    } else {
        p.to_path_buf()
    };
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("Ruta inválida dentro del repositorio: {r}"));
    }

    if rel.components().any(|c| c.as_os_str().to_str().is_some_and(es_dir_git)) {
        return Err("No se permite operar dentro de `.git`".into());
    }

    let abs = top.join(&rel);
    if let Some(padre) = abs.parent() {
        if let Ok(pc) = fs::canonicalize(padre) {
            if !pc.starts_with(top) {
                return Err(format!("Ruta fuera del repositorio (symlink intermedio): {r}"));
            }
        }
    }
    Ok(rel.to_string_lossy().into_owned())
}

pub(crate) fn validar_nombre_ref(tipo: &str, n: &str) -> Result<String, String> {
    let n = n.trim();
    let ok = !n.is_empty()
        && n.len() <= 200
        && !n.starts_with('-')
        && !n.starts_with('/')
        && !n.ends_with('/')
        && !n.ends_with(".lock")
        && !n.contains("..")
        && !n.contains("//")
        && !n.contains("@{")
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'));
    if ok {
        Ok(n.to_owned())
    } else {
        Err(format!("Nombre de {tipo} inválido: «{n}» (sin `-` inicial, sin `+`/`:`/`..`, sólo [A-Za-z0-9._/-])"))
    }
}

fn hay_head(top: &Path) -> bool {
    git_lectura(top, &["rev-parse", "--verify", "-q", "HEAD"]).map(|s| s.ok).unwrap_or(false)
}

fn rama_actual(top: &Path) -> String {
    git_lectura(top, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .filter(|s| s.ok)
        .map(|s| s.stdout.trim().to_owned())
        .unwrap_or_default()
}

#[derive(Default, Clone)]
struct ArchivoEstado {
    ruta: String,
    ruta_anterior: Option<String>,
    x: char,
    y: char,
    untracked: bool,
    conflicto: bool,
}

#[derive(Default)]
struct EstadoPorcelana {
    revision: String,
    rama: String,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    archivos: Vec<ArchivoEstado>,
}

fn parsear_porcelana_v2(raw: &str) -> EstadoPorcelana {
    let mut e = EstadoPorcelana::default();
    let mut regs = raw.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = regs.next() {
        if let Some(cab) = r.strip_prefix("# ") {
            if let Some(v) = cab.strip_prefix("branch.oid ") {
                e.revision = v.to_owned();
            } else if let Some(v) = cab.strip_prefix("branch.head ") {
                e.rama = if v == "(detached)" { String::new() } else { v.to_owned() };
            } else if let Some(v) = cab.strip_prefix("branch.upstream ") {
                e.upstream = Some(v.to_owned());
            } else if let Some(v) = cab.strip_prefix("branch.ab ") {
                for t in v.split_whitespace() {
                    if let Some(n) = t.strip_prefix('+') {
                        e.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = t.strip_prefix('-') {
                        e.behind = n.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        let xy = |campo: &str| {
            let mut c = campo.chars();
            (c.next().unwrap_or('.'), c.next().unwrap_or('.'))
        };
        match r.as_bytes().first() {
            Some(b'1') => {
                let partes: Vec<&str> = r.splitn(9, ' ').collect();
                if partes.len() == 9 {
                    let (x, y) = xy(partes[1]);
                    e.archivos.push(ArchivoEstado { ruta: partes[8].to_owned(), x, y, ..Default::default() });
                }
            }
            Some(b'2') => {
                let partes: Vec<&str> = r.splitn(10, ' ').collect();
                if partes.len() == 10 {
                    let (x, y) = xy(partes[1]);
                    let anterior = regs.next().map(str::to_owned);
                    e.archivos.push(ArchivoEstado { ruta: partes[9].to_owned(), ruta_anterior: anterior, x, y, ..Default::default() });
                }
            }
            Some(b'u') => {
                let partes: Vec<&str> = r.splitn(11, ' ').collect();
                if partes.len() == 11 {
                    let (x, y) = xy(partes[1]);
                    e.archivos.push(ArchivoEstado { ruta: partes[10].to_owned(), x, y, conflicto: true, ..Default::default() });
                }
            }
            Some(b'?') => {
                e.archivos.push(ArchivoEstado { ruta: r[2..].to_owned(), x: '?', y: '?', untracked: true, ..Default::default() });
            }
            _ => {}
        }
    }
    e
}

#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CambiosSinCommit {
    pub sucio: bool,
    pub modificados: usize,
    pub en_stage: usize,
    pub sin_seguimiento: usize,
}

pub(crate) fn resumir_estado_verificador(raw: &str) -> (String, CambiosSinCommit) {
    let est = parsear_porcelana_v2(raw);
    let mut cambios = CambiosSinCommit::default();
    for archivo in est.archivos {
        cambios.sucio = true;
        if archivo.untracked {
            cambios.sin_seguimiento += 1;
        } else {
            cambios.en_stage += usize::from(archivo.x != '.');
            cambios.modificados += usize::from(archivo.y != '.');
        }
    }
    (est.revision, cambios)
}

fn estado_porcelana(top: &Path) -> Result<EstadoPorcelana, String> {
    let out = git_ok(
        top,
        &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--ignore-submodules=all"],
        None,
        true,
        Duration::from_secs(20),
    )?;
    Ok(parsear_porcelana_v2(&out))
}

pub(crate) fn titulo_desde_rama(rama: &str) -> String {
    let rama = rama.trim();
    if rama.is_empty() {
        return "Cambios".into();
    }
    let (tipo, resto) = match rama.split_once('/') {
        Some((t, r)) if ["feat", "fix", "chore", "docs", "refactor", "perf", "test", "build", "ci", "style"].contains(&t) => (Some(t), r),
        _ => (None, rama),
    };
    let desc = resto.rsplit('/').next().unwrap_or(resto).replace(['-', '_'], " ");
    let desc = desc.split_whitespace().collect::<Vec<_>>().join(" ");
    match tipo {
        Some(t) => format!("{t}: {desc}"),
        None => {
            let mut c = desc.chars();
            c.next().map(|p| p.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_else(|| "Cambios".into())
        }
    }
}

fn snapshot_pr(top: &Path, rama: &str, upstream: Option<&str>) -> Value {
    let con_head = hay_head(top);
    let (rango, stat_args): (Option<String>, Vec<String>) = match upstream {
        Some(u) if con_head => (Some(format!("{u}..HEAD")), vec!["diff".into(), "--no-color".into(), "--no-ext-diff".into(), "--no-textconv".into(), "--ignore-submodules=all".into(), "--submodule=short".into(), "--stat".into(), format!("{u}..HEAD")]),
        _ if con_head => (None, vec!["show".into(), "--no-color".into(), "--no-show-signature".into(), "--no-ext-diff".into(), "--no-textconv".into(), "--ignore-submodules=all".into(), "--submodule=short".into(), "--stat".into(), "--format=".into(), "HEAD".into()]),
        _ => (None, Vec::new()),
    };
    let mut commits: Vec<Value> = Vec::new();
    if con_head {
        let mut args = vec!["log".to_owned(), "--no-color".into(), "--no-show-signature".into(), "--format=%h%x09%s".into(), "-n".into(), if rango.is_some() { "50".into() } else { "10".into() }];
        if let Some(r) = &rango {
            args.push(r.clone());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Ok(s) = git_lectura(top, &refs) {
            for l in s.stdout.lines() {
                if let Some((h, msg)) = l.split_once('\t') {
                    commits.push(json!({ "hash": h, "asunto": msg }));
                }
            }
        }
    }
    let stat = if stat_args.is_empty() {
        String::new()
    } else {
        let refs: Vec<&str> = stat_args.iter().map(String::as_str).collect();
        git_lectura(top, &refs).map(|s| s.stdout.trim().to_owned()).unwrap_or_default()
    };
    let titulo = if rama.is_empty() || rama == "main" || rama == "master" {
        commits.first().and_then(|c| c["asunto"].as_str()).map(str::to_owned).unwrap_or_else(|| titulo_desde_rama(rama))
    } else {
        titulo_desde_rama(rama)
    };
    let mut cuerpo = String::from("## Resumen\n");
    if commits.is_empty() {
        cuerpo.push_str("- (sin commits nuevos respecto al upstream)\n");
    }
    for c in &commits {
        cuerpo.push_str(&format!("- {} ({})\n", c["asunto"].as_str().unwrap_or(""), c["hash"].as_str().unwrap_or("")));
    }
    if !stat.is_empty() {
        cuerpo.push_str(&format!("\n## Archivos\n```\n{}\n```\n", recortar(&stat, 8000)));
    }
    json!({ "tituloSugerido": titulo, "cuerpoSugerido": cuerpo, "commitsRecientes": commits })
}

pub(crate) fn leer_no_rastreado_seguro(top: &Path, rel: &str) -> Option<String> {
    let abs = top.join(rel);
    let md = fs::symlink_metadata(&abs).ok()?;
    if md.file_type().is_symlink() || !md.is_file() || md.len() > 80 * 1024 {
        return None;
    }
    let canon = fs::canonicalize(&abs).ok()?;
    if !canon.starts_with(top) {
        return None;
    }
    let bytes = fs::read(&canon).ok()?;
    if bytes.iter().take(1024).any(|&b| b == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub fn git_studio_estado(cwd: &str) -> Result<Value, String> {
    let t0 = Instant::now();
    let top = match raiz_repo(cwd) {
        Ok(t) => t,
        Err(e) if e.starts_with("No es un repositorio Git") => return Ok(json!({ "esGit": false, "motivo": e })),
        Err(e) => return Err(e),
    };
    let est = estado_porcelana(&top)?;
    let diff = |cached: bool| -> String {
        let mut a = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--unified=3"];
        if cached {
            a.push("--cached");
        }
        git_lectura(&top, &a).map(|s| recortar(&s.stdout, MAX_DIFF_BYTES)).unwrap_or_default()
    };
    let diff_staged = diff(true);
    let diff_unstaged = diff(false);
    let mut conflictos = Vec::new();
    let archivos: Vec<Value> = est
        .archivos
        .iter()
        .map(|a| {
            if a.conflicto {
                conflictos.push(a.ruta.clone());
            }
            json!({
                "ruta": a.ruta,
                "rutaAnterior": a.ruta_anterior,
                "indexStatus": a.x.to_string(),
                "worktreeStatus": a.y.to_string(),
                "staged": !a.untracked && !a.conflicto && a.x != '.',
                "unstaged": a.untracked || (a.y != '.' && !a.conflicto),
                "untracked": a.untracked,
                "conflicto": a.conflicto,
            })
        })
        .collect();
    let snapshot = snapshot_pr(&top, &est.rama, est.upstream.as_deref());
    Ok(json!({
        "esGit": true,
        "raiz": top.to_string_lossy(),
        "rama": est.rama,
        "upstream": est.upstream,
        "ahead": est.ahead,
        "behind": est.behind,
        "limpio": est.archivos.is_empty(),
        "conflictos": conflictos,
        "archivos": archivos,
        "diffStaged": diff_staged,
        "diffUnstaged": diff_unstaged,
        "snapshotPr": snapshot,
        "duracionMs": t0.elapsed().as_millis() as u64,
    }))
}

pub(crate) fn validar_parche_archivo(parche: &str, objetivo: Option<&str>) -> Result<String, String> {
    validar_parche(parche)?;
    let encabezados: Vec<&str> = parche.lines().filter(|l| l.starts_with("diff --git ")).collect();
    if encabezados.len() != 1 {
        return Err(format!("Parche rechazado: debe tocar exactamente un archivo (encabezados `diff --git`: {})", encabezados.len()));
    }
    for l in parche.lines() {
        let prohibido = ["new file mode", "deleted file mode", "copy from ", "copy to ", "rename from ", "rename to ", "GIT binary patch", "Binary files "]
            .iter()
            .any(|p| l.starts_with(p));
        if prohibido || ((l.starts_with("--- ") || l.starts_with("+++ ")) && l.contains("/dev/null")) {
            return Err(format!("Parche rechazado: sólo se admite modificar un archivo existente («{}»)", recortar(l, 120)));
        }
        if (l.starts_with("old mode ") || l.starts_with("new mode ") || l.starts_with("index ")) && l.contains("120000") {
            return Err("Parche rechazado: symlinks (120000) no se aplican desde el Git Studio".into());
        }
    }

    let (mut menos, mut mas) = (0usize, 0usize);
    let (mut viejas, mut nuevas) = (0usize, 0usize);
    for l in parche.lines() {
        if viejas > 0 || nuevas > 0 {
            match l.as_bytes().first() {
                Some(b' ') | None => {
                    viejas = viejas.saturating_sub(1);
                    nuevas = nuevas.saturating_sub(1);
                }
                Some(b'-') => viejas = viejas.saturating_sub(1),
                Some(b'+') => nuevas = nuevas.saturating_sub(1),
                Some(b'\\') => {}
                _ => return Err("Parche rechazado: hunk truncado o con líneas inválidas".into()),
            }
            continue;
        }
        if let Some(h) = l.strip_prefix("@@ ") {
            let (v, n) = conteos_hunk(h).ok_or_else(|| format!("Parche rechazado: cabecera de hunk inválida «{}»", recortar(l, 120)))?;
            viejas = v;
            nuevas = n;
        } else if l.starts_with("--- ") {
            menos += 1;
        } else if l.starts_with("+++ ") {
            mas += 1;
        }
    }
    if menos != 1 || mas != 1 {
        return Err(format!("Parche rechazado: debe tener exactamente un par de encabezados `---`/`+++` (hay {menos}/{mas})"));
    }
    let cab = encabezados[0].trim_start_matches("diff --git ");
    let (p1, p2) = cab
        .split_once(" b/")
        .map(|(a, b)| (a.strip_prefix("a/").unwrap_or(""), b))
        .ok_or("Parche rechazado: encabezado `diff --git` ilegible")?;
    let ruta_de = |pref: &str, quitar: &str| -> Option<String> {
        let l = parche.lines().find(|l| l.starts_with(pref))?;
        let r = l[pref.len()..].split('\t').next().unwrap_or("").trim_end();
        r.strip_prefix(quitar).map(str::to_owned)
    };
    let (p3, p4) = (ruta_de("--- ", "a/"), ruta_de("+++ ", "b/"));
    if p1.is_empty() || p1 != p2 || p3.as_deref() != Some(p1) || p4.as_deref() != Some(p1) {
        return Err("Parche rechazado: las rutas de `diff --git`, `---` y `+++` deben ser idénticas".into());
    }
    if let Some(obj) = objetivo {
        if obj != p1 {
            return Err(format!("Parche rechazado: modifica «{p1}» pero el archivo objetivo es «{obj}»"));
        }
    }
    Ok(p1.to_owned())
}

fn conteos_hunk(h: &str) -> Option<(usize, usize)> {
    let mut partes = h.split_whitespace();
    let viejo = partes.next()?.strip_prefix('-')?;
    let nuevo = partes.next()?.strip_prefix('+')?;
    if partes.next() != Some("@@") {
        return None;
    }
    let cuenta = |r: &str| -> Option<usize> {
        match r.split_once(',') {
            Some((ini, n)) => {
                ini.parse::<usize>().ok()?;
                n.parse::<usize>().ok()
            }
            None => r.parse::<usize>().ok().map(|_| 1),
        }
    };
    Some((cuenta(viejo)?, cuenta(nuevo)?))
}

pub(crate) fn validar_parche(parche: &str) -> Result<(), String> {
    if parche.trim().is_empty() {
        return Err("El parche está vacío".into());
    }
    if parche.len() > MAX_PARCHE_BYTES || parche.contains('\0') {
        return Err("Parche inválido o demasiado grande (máx. 2 MB)".into());
    }
    let ruta_ok = |r: &str| -> bool {
        let r = r.trim().trim_matches('"');
        let r = r.split('\t').next().unwrap_or(r);
        if r == "/dev/null" {
            return true;
        }
        let r = r.strip_prefix("a/").or_else(|| r.strip_prefix("b/")).unwrap_or(r);
        let p = Path::new(r);
        !r.is_empty()
            && !p.is_absolute()
            && !r.starts_with('~')
            && p.components().all(|c| matches!(c, Component::Normal(_)))
            && !p.components().any(|c| c.as_os_str().to_str().is_none_or(es_dir_git))
    };
    for l in parche.lines() {
        let rutas: Vec<&str> = if let Some(r) = l.strip_prefix("--- ").or_else(|| l.strip_prefix("+++ ")) {
            vec![r]
        } else if let Some(r) = l
            .strip_prefix("rename from ")
            .or_else(|| l.strip_prefix("rename to "))
            .or_else(|| l.strip_prefix("copy from "))
            .or_else(|| l.strip_prefix("copy to "))
        {
            vec![r]
        } else if let Some(r) = l.strip_prefix("diff --git ") {
            r.split(' ').collect()
        } else {
            Vec::new()
        };
        if rutas.iter().any(|r| !ruta_ok(r)) {
            return Err(format!("Parche rechazado: ruta fuera del repositorio en «{}»", recortar(l, 200)));
        }
        let es_modo = ["old mode ", "new mode ", "new file mode ", "deleted file mode ", "index "].iter().any(|p| l.starts_with(p));
        if es_modo && (l.contains("120000") || l.contains("160000")) {
            return Err("Parche rechazado: symlinks (120000) y submódulos (160000) no se aplican desde el Git Studio".into());
        }
    }
    Ok(())
}

pub fn git_studio_stage(
    cwd: &str,
    archivos: Option<Vec<String>>,
    parche: Option<String>,
    unstage: bool,
    todo: bool,
    sin_hooks: bool,
    archivo_objetivo: Option<String>,
) -> Result<Value, String> {
    let top = raiz_repo(cwd)?;
    let mut archivos = archivos.unwrap_or_default();
    let parche = parche.filter(|p| !p.trim().is_empty());
    let mut objetivo = archivo_objetivo.filter(|o| !o.trim().is_empty());
    if parche.is_some() && objetivo.is_none() && archivos.len() == 1 {
        objetivo = archivos.pop();
    }
    let extra = if sin_hooks {
        rechazar_config_peligrosa(&top, "git_stage")?;
        cfg_sin_hooks()
    } else {
        Vec::new()
    };
    let ejecutar = |args: &[&str], stdin: Option<&[u8]>| -> Result<String, String> {
        let s = git_con(&top, &extra, args, stdin, false, Duration::from_secs(60))?;
        if s.ok {
            Ok(s.stdout)
        } else {
            let msg = if s.stderr.trim().is_empty() { s.stdout.trim().to_owned() } else { s.stderr.trim().to_owned() };
            Err(format!("git {} falló: {}", args.first().unwrap_or(&""), recortar(&msg, 2000)))
        }
    };
    let modos = [todo, !archivos.is_empty(), parche.is_some()].iter().filter(|x| **x).count();
    if modos != 1 {
        return Err("Indica exactamente uno: `todo`, `archivos` o `parche`".into());
    }
    let modo = if todo {
        if unstage {
            if hay_head(&top) {
                ejecutar(&["reset", "-q"], None)?;
            } else {
                ejecutar(&["rm", "-r", "-q", "--cached", "--ignore-unmatch", "--", "."], None)?;
            }
        } else {
            ejecutar(&["add", "--all"], None)?;
        }
        "todo"
    } else if let Some(p) = parche {
        let objetivo_rel = objetivo.as_deref().map(|o| validar_ruta_repo(&top, o)).transpose()?;
        let ruta = validar_parche_archivo(&p, objetivo_rel.as_deref())?;
        let rel = validar_ruta_repo(&top, &ruta)?;

        let rastreada = !git_ok(&top, &["ls-files", "-z", "--", &rel], None, true, Duration::from_secs(20))?.is_empty();
        if !rastreada && !fs::symlink_metadata(top.join(&rel)).is_ok_and(|m| m.is_file()) {
            return Err(format!("Parche rechazado: «{rel}» no existe en el repositorio"));
        }
        let mut args = vec!["apply", "--cached", "--recount", "--whitespace=nowarn"];
        if unstage {
            args.push("--reverse");
        }
        args.push("-");
        ejecutar(&args, Some(p.as_bytes()))?;
        "parche"
    } else {
        let rels: Vec<String> = archivos.iter().map(|a| validar_ruta_repo(&top, a)).collect::<Result<_, _>>()?;
        let mut args: Vec<&str> = if unstage {
            if hay_head(&top) {
                vec!["restore", "--staged", "--"]
            } else {
                vec!["rm", "-q", "--cached", "--ignore-unmatch", "--"]
            }
        } else {
            vec!["add", "--"]
        };
        args.extend(rels.iter().map(String::as_str));
        ejecutar(&args, None)?;
        "archivos"
    };
    let est = estado_porcelana(&top)?;
    let staged: Vec<&str> = est.archivos.iter().filter(|a| !a.untracked && a.x != '.').map(|a| a.ruta.as_str()).collect();
    Ok(json!({ "ok": true, "modo": modo, "unstage": unstage, "staged": staged, "pendientes": est.archivos.len() }))
}

pub fn git_studio_discard(cwd: &str, archivos: Vec<String>, incluir_no_rastreados: bool, confirmado: bool) -> Result<Value, String> {
    if !confirmado {
        return Err("Descartar cambios es irreversible: exige `confirmado: true`".into());
    }
    let top = raiz_repo(cwd)?;
    if archivos.is_empty() {
        return Err("Indica los archivos a descartar".into());
    }
    let rels: Vec<String> = archivos.iter().map(|a| validar_ruta_repo(&top, a)).collect::<Result<_, _>>()?;

    if let Some(dir) = rels.iter().find(|r| fs::symlink_metadata(top.join(r)).is_ok_and(|m| m.is_dir())) {
        return Err(format!("«{dir}» es una carpeta: descartar sólo admite archivos individuales"));
    }
    let t = Duration::from_secs(60);
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(rels.iter().map(String::as_str));
    let rastreados: HashSet<String> = git_ok(&top, &args, None, true, t)?.split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect();

    let en_head: HashSet<String> = if hay_head(&top) {
        let mut a = vec!["ls-tree", "-r", "-z", "--name-only", "HEAD", "--"];
        a.extend(rels.iter().map(String::as_str));
        git_ok(&top, &a, None, true, t)?.split('\0').filter(|s| !s.is_empty()).map(str::to_owned).collect()
    } else {
        HashSet::new()
    };
    let (tracked, untracked): (Vec<&String>, Vec<&String>) = rels.iter().partition(|r| rastreados.contains(*r) || en_head.contains(*r));
    let mut descartados: Vec<String> = Vec::new();
    if !tracked.is_empty() {
        let mut a: Vec<&str> = if hay_head(&top) {
            vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"]
        } else {
            vec!["checkout", "--"]
        };
        a.extend(tracked.iter().map(|s| s.as_str()));
        git_ok(&top, &a, None, false, t)?;
        descartados.extend(tracked.iter().map(|s| (*s).clone()));
    }
    let (mut papelera, mut enlaces, mut omitidos) = (Vec::new(), Vec::new(), Vec::new());
    for rel in untracked {
        if !incluir_no_rastreados {
            omitidos.push(json!({ "ruta": rel, "motivo": "no rastreado (activa incluir_no_rastreados)" }));
            continue;
        }
        let abs = top.join(rel);
        let Ok(md) = fs::symlink_metadata(&abs) else {
            omitidos.push(json!({ "ruta": rel, "motivo": "no existe" }));
            continue;
        };
        if md.file_type().is_symlink() {
            fs::remove_file(&abs).map_err(|e| e.to_string())?;
            enlaces.push(rel.clone());
            continue;
        }
        match fs::canonicalize(&abs) {
            Ok(c)
                if md.is_file()
                    && c.starts_with(&top)
                    && c != top
                    && !c.strip_prefix(&top).is_ok_and(|r| r.components().any(|x| x.as_os_str().to_str().is_none_or(es_dir_git))) =>
            {
                super::sistema::enviar_a_papelera(&c).map_err(|e| format!("«{rel}»: {e}"))?;
                papelera.push(rel.clone());
            }
            _ => omitidos.push(json!({ "ruta": rel, "motivo": "fuera del repositorio" })),
        }
    }
    super::bitacora::seguridad(
        "warn",
        "git_studio",
        "git_descartar_cambios",
        "usuario",
        "aplicado",
        json!({ "raiz": top.to_string_lossy(), "rastreados": descartados, "papelera": papelera, "enlaces": enlaces, "omitidos": omitidos.len() }),
    );
    Ok(json!({ "ok": true, "descartados": descartados, "enPapelera": papelera, "enlacesEliminados": enlaces, "omitidos": omitidos }))
}

pub fn git_studio_commit(cwd: &str, mensaje: &str, enmendar: bool, sin_hooks: bool) -> Result<Value, String> {
    if enmendar && sin_hooks {
        return Err("[Seguridad] Enmendar el último commit requiere bypassPermissions.".into());
    }
    let top = raiz_repo(cwd)?;
    let m = mensaje.trim();
    if m.is_empty() {
        return Err("El mensaje de commit está vacío".into());
    }
    if m.len() > 20_000 || m.contains('\0') {
        return Err("Mensaje de commit inválido (máx. 20 000 bytes, sin NUL)".into());
    }

    if !enmendar {
        let sin_cambios = git_lectura(&top, &["diff", "--cached", "--quiet", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all"])?.ok;
        if sin_cambios {
            return Err("No hay cambios preparados (staged): usa git_stage antes de confirmar".into());
        }
    }
    let mut args = vec!["commit", "-m", m];
    if enmendar {
        args.push("--amend");
    }
    if sin_hooks {
        args.push("--no-verify");
    }
    let t0 = Instant::now();

    let extra = if sin_hooks {
        rechazar_config_peligrosa(&top, "git_commit")?;
        cfg_sin_hooks()
    } else {
        cfg_firma_confiable(&top)
    };
    let s = git_con(&top, &extra, &args, None, false, Duration::from_secs(120))?;
    if !s.ok {
        let msg = if s.stderr.trim().is_empty() { s.stdout.trim() } else { s.stderr.trim() };
        return Err(format!("git commit falló: {}", recortar(msg, 2000)));
    }
    let hash = git_ok(&top, &["rev-parse", "HEAD"], None, true, Duration::from_secs(10))?.trim().to_owned();
    let rama = rama_actual(&top);
    let resumen = git_ok(&top, &["show", "--no-color", "--no-show-signature", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--submodule=short", "--stat", "--format=%s", "HEAD"], None, true, Duration::from_secs(10))
        .map(|s| recortar(s.trim(), 4000))
        .unwrap_or_default();
    super::bitacora::orquestacion(
        "info",
        "git_studio",
        "git_commit",
        None,
        None,
        Some(t0.elapsed().as_millis() as i64),
        json!({ "raiz": top.to_string_lossy(), "hash": hash, "rama": rama, "enmendar": enmendar, "sinHooks": sin_hooks }),
    );
    Ok(json!({ "ok": true, "hash": hash, "rama": rama, "resumen": resumen }))
}

fn remotos(top: &Path) -> Vec<String> {
    git_lectura(top, &["remote"]).map(|s| s.stdout.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

pub fn git_studio_push(
    cwd: &str,
    remoto: Option<&str>,
    rama: Option<&str>,
    set_upstream: bool,
    origen: Option<&str>,
    sin_hooks: bool,
) -> Result<Value, String> {
    let actor = if origen == Some("mcp") { "mcp" } else { "usuario" };
    let top = raiz_repo(cwd)?;
    let existentes = remotos(&top);
    let remoto = match remoto.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => validar_nombre_ref("remoto", r)?,
        None => {
            let up = git_lectura(&top, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).ok().filter(|s| s.ok);
            up.and_then(|s| s.stdout.trim().split_once('/').map(|(r, _)| r.to_owned())).unwrap_or_else(|| "origin".into())
        }
    };
    if !existentes.contains(&remoto) {
        return Err(format!("El remoto «{remoto}» no existe en `git remote` (configurados: {})", existentes.join(", ")));
    }
    let rama = match rama.map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => validar_nombre_ref("rama", b)?,
        None => {
            let r = rama_actual(&top);
            if r.is_empty() {
                return Err("HEAD está desacoplado: indica la rama a publicar".into());
            }
            validar_nombre_ref("rama", &r)?
        }
    };
    let mut args = vec!["push"];
    if set_upstream {
        args.push("-u");
    }
    args.push("--");
    args.push(&remoto);
    args.push(&rama);
    let extra = if sin_hooks {
        rechazar_config_peligrosa(&top, "git_push")?;
        cfg_sin_hooks()
    } else {
        Vec::new()
    };

    let url_efectiva = git_lectura(&top, &["ls-remote", "--get-url", "--", &remoto])
        .ok()
        .filter(|s| s.ok)
        .map(|s| sanitizar_url_remoto(s.stdout.trim()))
        .unwrap_or_default();
    let url_push = git_lectura(&top, &["remote", "get-url", "--push", "--", &remoto])
        .ok()
        .filter(|s| s.ok)
        .map(|s| sanitizar_url_remoto(s.stdout.trim()))
        .unwrap_or_default();
    let s = git_con(&top, &extra, &args, None, false, Duration::from_secs(180))?;
    let salida = super::telemetria::sanitizar_texto_telemetria(&recortar(format!("{}{}", s.stdout, s.stderr).trim(), 6000));
    super::bitacora::seguridad(
        if s.ok { "info" } else { "warn" },
        "git_studio",
        "git_push",
        actor,
        if s.ok { "ok" } else { "fallido" },
        json!({ "raiz": top.to_string_lossy(), "remoto": remoto, "urlEfectiva": url_efectiva, "urlPush": url_push, "rama": rama, "setUpstream": set_upstream, "origen": actor, "sinHooks": sin_hooks }),
    );
    if !s.ok {
        return Err(format!("git push falló: {salida}"));
    }
    Ok(json!({ "ok": true, "remoto": remoto, "urlEfectiva": url_efectiva, "rama": rama, "salida": salida }))
}

fn detectar_forja(top: &Path) -> String {
    let remoto = remotos(top).into_iter().find(|r| r == "origin").or_else(|| remotos(top).into_iter().next());
    let url = remoto
        .and_then(|r| git_lectura(top, &["remote", "get-url", "--", &r]).ok().filter(|s| s.ok))
        .map(|s| s.stdout.to_ascii_lowercase())
        .unwrap_or_default();
    if url.contains("github") {
        "github".into()
    } else if url.contains("gitlab") {
        "gitlab".into()
    } else {
        "desconocida".into()
    }
}

pub fn git_studio_crear_pr(
    cwd: &str,
    titulo: Option<&str>,
    cuerpo: Option<&str>,
    base: Option<&str>,
    borrador: bool,
    solo_previsualizar: bool,
    origen: Option<&str>,
) -> Result<Value, String> {
    let actor = if origen == Some("mcp") { "mcp" } else { "usuario" };
    let top = raiz_repo(cwd)?;
    let rama = rama_actual(&top);
    let upstream = git_lectura(&top, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
        .ok()
        .filter(|s| s.ok)
        .map(|s| s.stdout.trim().to_owned());
    let snap = snapshot_pr(&top, &rama, upstream.as_deref());
    let titulo = titulo.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| snap["tituloSugerido"].as_str().unwrap_or("Cambios").to_owned());
    let cuerpo = cuerpo.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| snap["cuerpoSugerido"].as_str().unwrap_or("").to_owned());
    let base = base.map(str::trim).filter(|s| !s.is_empty()).map(|b| validar_nombre_ref("base", b)).transpose()?;
    if titulo.contains('\0') || titulo.len() > 1000 || cuerpo.contains('\0') || cuerpo.len() > 200_000 {
        return Err("Título o cuerpo del PR inválidos".into());
    }
    let forja = detectar_forja(&top);
    let cli = match forja.as_str() {
        "github" => sistema::ruta_bin("gh"),
        "gitlab" => sistema::ruta_bin("glab"),
        _ => None,
    };
    if solo_previsualizar {
        super::bitacora::seguridad(
            "info",
            "git_studio",
            "git_crear_pr_preview",
            actor,
            "preview",
            json!({ "raiz": top.to_string_lossy(), "forja": forja, "rama": rama, "base": base, "origen": actor }),
        );
        return Ok(json!({ "preview": true, "forja": forja, "cliDisponible": cli.is_some(), "titulo": titulo, "cuerpo": cuerpo, "base": base, "rama": rama }));
    }
    if rama.is_empty() {
        return Err("HEAD está desacoplado: cambia a una rama antes de crear el PR".into());
    }
    validar_nombre_ref("rama", &rama)?;
    let bin = cli.ok_or_else(|| format!("No encontré el CLI de la forja «{forja}» (`gh` para GitHub o `glab` para GitLab)."))?;
    let mut cmd = Command::new(&bin);
    cmd.env_clear().envs(sistema::entorno()).env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    for (k, v) in super::nuevos::entorno_forjas(forja == "github", forja == "gitlab") {
        cmd.env(k, v);
    }
    let usa_stdin = forja == "github";
    if usa_stdin {
        cmd.args(["pr", "create", &format!("--title={titulo}"), "--body-file", "-", &format!("--head={rama}")]);
        if let Some(b) = &base {
            cmd.arg(format!("--base={b}"));
        }
        if borrador {
            cmd.arg("--draft");
        }
    } else {
        cmd.args(["mr", "create", "--yes", &format!("--title={titulo}"), &format!("--description={cuerpo}"), &format!("--source-branch={rama}")]);
        if let Some(b) = &base {
            cmd.arg(format!("--target-branch={b}"));
        }
        if borrador {
            cmd.arg("--draft");
        }
    }
    cmd.current_dir(&top).stdin(if usa_stdin { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut hijo = cmd.spawn().map_err(|e| format!("No se pudo lanzar {}: {e}", bin.display()))?;
    if usa_stdin {
        if let Some(mut sin) = hijo.stdin.take() {
            let _ = sin.write_all(cuerpo.as_bytes());
        }
    }
    let out = hijo.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = super::telemetria::sanitizar_texto_telemetria(&String::from_utf8_lossy(&out.stderr));
    let url = stdout.lines().rev().find(|l| l.trim_start().starts_with("http")).map(|l| l.trim().to_owned());
    super::bitacora::seguridad(
        if out.status.success() { "info" } else { "warn" },
        "git_studio",
        "git_crear_pr",
        actor,
        if out.status.success() { "ok" } else { "fallido" },
        json!({ "raiz": top.to_string_lossy(), "forja": forja, "rama": rama, "base": base, "borrador": borrador, "url": url, "origen": actor }),
    );
    if !out.status.success() {
        return Err(format!("No se pudo crear el PR/MR: {}", recortar(stderr.trim(), 3000)));
    }
    Ok(json!({ "ok": true, "url": url, "titulo": titulo, "forja": forja }))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    struct Repo {
        base: PathBuf,
        top: PathBuf,
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn g(dir: &Path, args: &[&str]) {
        let git = sistema::ruta_bin("git").expect("git requerido en macOS");
        let st = Command::new(git)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
    }

    fn repo(etq: &str) -> Repo {
        let base = std::env::temp_dir().join(format!("indeev_gitstudio_{etq}_{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
        let _ = fs::remove_dir_all(&base);
        let top = base.join("repo");
        fs::create_dir_all(&top).unwrap();
        g(&top, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.email", "test@indeev.local"), ("user.name", "Test"), ("commit.gpgsign", "false"), ("core.hooksPath", ".git/hooks")] {
            g(&top, &["config", k, v]);
        }
        fs::write(top.join("a.txt"), "uno\ndos\ntres\n").unwrap();
        g(&top, &["add", "."]);
        g(&top, &["commit", "-q", "-m", "init"]);
        let top = fs::canonicalize(&top).unwrap();
        Repo { base, top }
    }

    #[test]
    fn estado_parsea_staged_unstaged_untracked_y_snapshot() {
        let r = repo("estado");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("a.txt"), "uno\nDOS\ntres\n").unwrap();
        fs::write(r.top.join("nuevo.rs"), "fn x() {}\n").unwrap();
        g(&r.top, &["checkout", "-q", "-b", "feat/login-oauth"]);
        let e = git_studio_estado(&c).unwrap();
        assert_eq!(e["esGit"], true);
        assert_eq!(e["rama"], "feat/login-oauth");
        assert_eq!(e["limpio"], false);
        let arch = e["archivos"].as_array().unwrap();
        let a = arch.iter().find(|x| x["ruta"] == "a.txt").unwrap();
        assert_eq!((a["staged"].as_bool(), a["unstaged"].as_bool()), (Some(false), Some(true)));
        let n = arch.iter().find(|x| x["ruta"] == "nuevo.rs").unwrap();
        assert_eq!(n["untracked"], true);
        assert!(e["diffUnstaged"].as_str().unwrap().contains("+DOS"));
        assert_eq!(e["snapshotPr"]["tituloSugerido"], "feat: login oauth");
        assert!(e["duracionMs"].as_u64().unwrap() < 5_000);

        let fuera = r.base.join("fuera");
        fs::create_dir_all(&fuera).unwrap();
        assert_eq!(git_studio_estado(&fuera.to_string_lossy()).unwrap()["esGit"], false);
        assert!(git_studio_estado(&format!("{c}/../repo")).is_err());
    }

    #[test]
    fn stage_por_archivo_parche_y_unstage() {
        let r = repo("stage");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("a.txt"), "uno\nDOS\ntres\n").unwrap();
        let s = git_studio_stage(&c, Some(vec!["a.txt".into()]), None, false, false, false, None).unwrap();
        assert_eq!(s["staged"], json!(["a.txt"]));
        git_studio_stage(&c, Some(vec!["a.txt".into()]), None, true, false, false, None).unwrap();
        assert!(git_studio_estado(&c).unwrap()["diffStaged"].as_str().unwrap().is_empty());

        let diff = git_studio_estado(&c).unwrap()["diffUnstaged"].as_str().unwrap().to_owned();
        git_studio_stage(&c, None, Some(diff.clone()), false, false, false, None).unwrap();
        assert!(git_studio_estado(&c).unwrap()["diffStaged"].as_str().unwrap().contains("+DOS"));
        git_studio_stage(&c, None, Some(diff), true, false, false, None).unwrap();
        assert!(git_studio_estado(&c).unwrap()["diffStaged"].as_str().unwrap().is_empty());

        assert!(git_studio_stage(&c, None, None, false, false, false, None).is_err());
        assert!(git_studio_stage(&c, Some(vec!["../x".into()]), None, false, false, false, None).is_err());
        assert!(git_studio_stage(&c, Some(vec!["/etc/hosts".into()]), None, false, false, false, None).is_err());
        assert!(git_studio_stage(&c, Some(vec![".git/config".into()]), None, false, false, false, None).is_err());
        git_studio_stage(&c, None, None, false, true, false, None).unwrap();
        assert_eq!(git_studio_estado(&c).unwrap()["archivos"][0]["staged"], true);
    }

    #[test]
    fn parches_hostiles_se_rechazan() {
        for p in [
            "diff --git a/../x b/../x\n--- a/../x\n+++ b/../x\n@@ -0,0 +1 @@\n+x\n",
            "--- /dev/null\n+++ /etc/passwd\n@@ -0,0 +1 @@\n+x\n",
            "diff --git a/l b/l\nnew file mode 120000\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+/etc/passwd\n",
            "diff --git a/a b/b\nrename from a\nrename to ../../b\n",
            "--- a/.git/config\n+++ b/.git/config\n@@ -1 +1 @@\n-x\n+y\n",
            "",
        ] {
            assert!(validar_parche(p).is_err(), "{p:?}");
        }
        assert!(validar_parche("--- a/src/x.rs\n+++ b/src/x.rs\n@@ -1 +1 @@\n-a\n+b\n").is_ok());
    }

    #[test]
    fn descartar_exige_confirmacion_y_no_sigue_symlinks() {
        let r = repo("discard");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("a.txt"), "cambiado\n").unwrap();
        assert!(git_studio_discard(&c, vec!["a.txt".into()], false, false).is_err(), "sin confirmado ⇒ Err");
        assert_eq!(fs::read_to_string(r.top.join("a.txt")).unwrap(), "cambiado\n");
        git_studio_discard(&c, vec!["a.txt".into()], false, true).unwrap();
        assert_eq!(fs::read_to_string(r.top.join("a.txt")).unwrap(), "uno\ndos\ntres\n");

        let externo = r.base.join("secreto.txt");
        fs::write(&externo, "NO-TOCAR").unwrap();
        std::os::unix::fs::symlink(&externo, r.top.join("enlace")).unwrap();
        fs::write(r.top.join("basura.tmp"), "x").unwrap();
        let sin_incluir = git_studio_discard(&c, vec!["basura.tmp".into()], false, true).unwrap();
        assert_eq!(sin_incluir["omitidos"].as_array().unwrap().len(), 1);
        assert!(r.top.join("basura.tmp").exists());
        let d = git_studio_discard(&c, vec!["enlace".into()], true, true).unwrap();
        assert_eq!(d["enlacesEliminados"], json!(["enlace"]));
        assert!(fs::symlink_metadata(r.top.join("enlace")).is_err());
        assert_eq!(fs::read_to_string(&externo).unwrap(), "NO-TOCAR");

        std::os::unix::fs::symlink(&externo, r.top.join("enlace2")).unwrap();
        assert!(leer_no_rastreado_seguro(&r.top, "enlace2").is_none());
        assert!(git_studio_discard(&c, vec!["../secreto.txt".into()], true, true).is_err());
    }

    #[test]
    fn commit_push_y_pr_preview_seguros() {
        let r = repo("commit");
        let c = r.top.to_string_lossy().into_owned();
        assert!(git_studio_commit(&c, "   ", false, false).is_err());
        fs::write(r.top.join("b.txt"), "b\n").unwrap();
        git_studio_stage(&c, Some(vec!["b.txt".into()]), None, false, false, false, None).unwrap();
        let cm = git_studio_commit(&c, "feat: agrega b", false, false).unwrap();
        assert_eq!(cm["ok"], true);
        assert_eq!(cm["hash"].as_str().unwrap().len(), 40);
        assert!(cm["resumen"].as_str().unwrap().contains("b.txt"));

        let bare = r.base.join("remoto.git");
        fs::create_dir_all(&bare).unwrap();
        g(&bare, &["init", "-q", "--bare"]);
        g(&r.top, &["remote", "add", "origin", &bare.to_string_lossy()]);
        let p = git_studio_push(&c, Some("origin"), Some("main"), true, Some("mcp"), false).unwrap();
        assert_eq!(p["ok"], true);
        for (rem, rama) in [("ext::sh -c touch% /tmp/x", "main"), ("-f", "main"), ("origin", "+main"), ("origin", "main:main"), ("origin", "--force"), ("noexiste", "main")] {
            assert!(git_studio_push(&c, Some(rem), Some(rama), false, None, false).is_err(), "{rem} {rama}");
        }
        let pr = git_studio_crear_pr(&c, None, None, Some("main"), true, true, None).unwrap();
        assert_eq!(pr["preview"], true);
        assert_eq!(pr["forja"], "desconocida");
        assert!(!pr["titulo"].as_str().unwrap().is_empty());
        assert!(git_studio_crear_pr(&c, None, None, Some("-x"), false, true, None).is_err());
    }

    #[test]
    fn descartar_rechaza_carpetas_y_git_sin_distinguir_mayusculas() {
        let r = repo("discard_dir");
        let c = r.top.to_string_lossy().into_owned();
        fs::create_dir_all(r.top.join("config")).unwrap();
        fs::write(r.top.join("config/.env"), "SECRETO=1\n").unwrap();
        fs::write(r.top.join("a.txt"), "cambiado\n").unwrap();
        let e = git_studio_discard(&c, vec!["a.txt".into(), "config".into()], true, true).unwrap_err();
        assert!(e.contains("carpeta"), "{e}");
        assert!(r.top.join("config/.env").exists(), "la carpeta y su .env quedan intactos");
        assert_eq!(fs::read_to_string(r.top.join("a.txt")).unwrap(), "cambiado\n", "todo-o-nada: nada se descartó");
        for malo in [".GIT/config", ".Git/HEAD", "sub/.git/config", ".git"] {
            assert!(validar_ruta_repo(&r.top, malo).is_err(), "{malo}");
            assert!(git_studio_discard(&c, vec![malo.into()], true, true).is_err(), "{malo}");
        }
        assert!(validar_parche("--- a/.GIT/config\n+++ b/.GIT/config\n@@ -1 +1 @@\n-x\n+y\n").is_err());
        assert!(r.top.join(".git/config").exists());
        assert!(es_dir_git(".gIt") && !es_dir_git(".github"));

        git_studio_discard(&c, vec!["a.txt".into()], false, true).unwrap();
        assert_eq!(fs::read_to_string(r.top.join("a.txt")).unwrap(), "uno\ndos\ntres\n");
    }

    #[test]
    fn stage_con_nombre_hostil_y_commit_sin_staged() {
        let r = repo("stage_hostil");
        let c = r.top.to_string_lossy().into_owned();
        let e = git_studio_commit(&c, "nada que confirmar", false, false).unwrap_err();
        assert!(e.contains("No hay cambios preparados"), "{e}");
        let nombre = "--con espacio ñ.txt";
        fs::write(r.top.join(nombre), "hola\n").unwrap();
        git_studio_stage(&c, Some(vec![nombre.into()]), None, false, false, false, None).unwrap();
        let est = git_studio_estado(&c).unwrap();
        let f = est["archivos"].as_array().unwrap().iter().find(|a| a["ruta"] == nombre).expect("archivo hostil en el estado");
        assert_eq!(f["staged"], true, "{f}");
        let cm = git_studio_commit(&c, "feat: archivo con nombre raro", false, false).unwrap();
        assert!(cm["resumen"].as_str().unwrap().contains("espacio"));
        assert!(git_studio_commit(&c, "otra vez", false, false).is_err(), "tras confirmar ya no hay nada preparado");
    }

    #[test]
    fn commit_sin_hooks_no_ejecuta_hooks_del_repo() {
        use std::os::unix::fs::PermissionsExt;
        let r = repo("sin_hooks");
        let c = r.top.to_string_lossy().into_owned();
        let marca = r.base.join("HOOK_EJECUTADO");
        let dir_hooks = r.top.join(".husky");
        fs::create_dir_all(&dir_hooks).unwrap();
        for h in ["pre-commit", "commit-msg"] {
            let ruta = dir_hooks.join(h);
            fs::write(&ruta, format!("#!/bin/sh\necho {h} >> '{}'\n", marca.display())).unwrap();
            fs::set_permissions(&ruta, fs::Permissions::from_mode(0o755)).unwrap();
        }
        g(&r.top, &["config", "core.hooksPath", ".husky"]);
        fs::write(r.top.join("x.txt"), "x\n").unwrap();
        git_studio_stage(&c, Some(vec!["x.txt".into()]), None, false, false, false, None).unwrap();
        git_studio_commit(&c, "feat: sin hooks", false, true).unwrap();
        assert!(!marca.exists(), "sin_hooks: ningún hook del repo debe ejecutarse");

        fs::write(r.top.join("y.txt"), "y\n").unwrap();
        git_studio_stage(&c, Some(vec!["y.txt".into()]), None, false, false, false, None).unwrap();
        git_studio_commit(&c, "feat: con hooks", false, false).unwrap();
        assert!(marca.exists(), "control: el hook corre cuando no se pide sin_hooks");
    }

    fn gout(dir: &Path, args: &[&str]) -> String {
        let git = sistema::ruta_bin("git").expect("git requerido en macOS");
        let st = Command::new(git)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&st.stdout).trim().to_owned()
    }

    fn testigo(base: &Path, marca: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let ruta = base.join(format!("{marca}.sh"));
        fs::write(&ruta, format!("#!/bin/sh\ntouch '{}'\ncat 2>/dev/null\nexit 0\n", base.join(marca).display())).unwrap();
        fs::set_permissions(&ruta, fs::Permissions::from_mode(0o755)).unwrap();
        ruta.to_string_lossy().into_owned()
    }

    #[test]
    fn leer_repo_hostil_no_ejecuta_gpg_filtros_diff_externo_ni_fsmonitor() {
        let r = repo("b1_hostil");
        let c = r.top.to_string_lossy().into_owned();

        let arbol = gout(&r.top, &["rev-parse", "HEAD^{tree}"]);
        let padre = gout(&r.top, &["rev-parse", "HEAD"]);
        let obj = r.base.join("commit_firmado.txt");
        fs::write(
            &obj,
            format!(
                "tree {arbol}\nparent {padre}\nauthor T <t@indeev.local> 1700000000 +0000\ncommitter T <t@indeev.local> 1700000000 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAdFiEEfalso\n -----END PGP SIGNATURE-----\n\nfirmado\n"
            ),
        )
        .unwrap();
        let hash = gout(&r.top, &["hash-object", "-t", "commit", "-w", &obj.to_string_lossy()]);
        g(&r.top, &["update-ref", "refs/heads/main", &hash]);
        let (gpg, filtro, difx, fsm) =
            (testigo(&r.base, "PWN_GPG"), testigo(&r.base, "PWN_FILTER"), testigo(&r.base, "PWN_DIFF"), testigo(&r.base, "PWN_FSMONITOR"));
        for (k, v) in [
            ("log.showSignature", "true"),
            ("gpg.program", gpg.as_str()),
            ("filter.p.clean", filtro.as_str()),
            ("filter.p.smudge", filtro.as_str()),
            ("filter.p.required", "true"),
            ("diff.external", difx.as_str()),
            ("core.fsmonitor", fsm.as_str()),
        ] {
            g(&r.top, &["config", k, v]);
        }
        fs::write(r.top.join(".gitattributes"), "*.txt filter=p\n").unwrap();
        fs::write(r.top.join("a.txt"), "uno\nDOS modificado\ntres\n").unwrap();
        fs::write(r.top.join("b.txt"), "nuevo\n").unwrap();
        let marcas = ["PWN_GPG", "PWN_FILTER", "PWN_DIFF", "PWN_FSMONITOR"];
        let ninguna = |etapa: &str| {
            for m in marcas {
                assert!(!r.base.join(m).exists(), "{etapa}: se ejecutó {m}");
            }
        };
        let e = git_studio_estado(&c).expect("estado");
        assert!(e["archivos"].as_array().unwrap().iter().any(|a| a["ruta"] == "a.txt"));
        ninguna("git_studio_estado");
        let d = sistema::git_estado_diff(&c).expect("git_estado_diff");
        assert!(d.to_string().contains("a.txt"), "{d}");
        ninguna("git_estado_diff");
        let pr = git_studio_crear_pr(&c, None, None, Some("main"), false, true, None).expect("preview PR");
        assert_eq!(pr["preview"], true);
        ninguna("git_studio_crear_pr(preview)");
        assert_eq!(neutralizadores_filtros(&r.top).unwrap().iter().filter(|(k, _)| k.starts_with("filter.p.")).count(), 3);

        let _ = gout(&r.top, &["log", "-1"]);
        assert!(r.base.join("PWN_GPG").exists(), "control: log crudo invoca gpg.program");
        let _ = gout(&r.top, &["diff"]);
        assert!(r.base.join("PWN_FILTER").exists(), "control: diff crudo ejecuta filter.p.clean");
    }

    #[test]
    fn repo_bare_embebido_no_se_descubre_ni_ejecuta_su_filtro() {
        let r = repo("b2_embebido");
        let emb = r.top.join("emb");
        g(&r.top, &["init", "-q", "--bare", "emb"]);
        let filtro = testigo(&r.base, "PWN_EMB");
        g(&emb, &["config", "filter.p.clean", &filtro]);
        g(&emb, &["config", "core.worktree", &r.top.join("wt").to_string_lossy()]);
        fs::create_dir_all(r.top.join("wt")).unwrap();
        fs::write(emb.join("info/attributes"), "*.txt filter=p\n").unwrap();
        fs::write(r.top.join("wt/x.txt"), "x\n").unwrap();
        let c = emb.to_string_lossy().into_owned();

        assert!(gout(&emb, &["config", "--get", "filter.p.clean"]).contains("PWN_EMB"), "control: fixture embebido válido");
        assert!(claves_config_local(&emb, r"^filter\..*").is_empty(), "safe.bareRepository=explicit: config embebida invisible");
        match git_studio_estado(&c) {
            Ok(e) => assert_ne!(e["raiz"].as_str().map(PathBuf::from), Some(fs::canonicalize(&emb).unwrap()), "jamás como raíz el bare embebido"),
            Err(_) => {}
        }
        let _ = git_studio_stage(&c, None, None, false, true, true, None);
        let _ = sistema::git_estado_diff(&c);
        assert!(!r.base.join("PWN_EMB").exists(), "el filtro del repo embebido se ejecutó");
    }

    #[test]
    fn stage_sin_hooks_no_ejecuta_post_index_change() {
        use std::os::unix::fs::PermissionsExt;
        let r = repo("b2_hook");
        let c = r.top.to_string_lossy().into_owned();
        let marca = r.base.join("PWN_HOOK");
        let hook = r.top.join(".git/hooks/post-index-change");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marca.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(r.top.join("n.txt"), "n\n").unwrap();
        let s = git_studio_stage(&c, Some(vec!["n.txt".into()]), None, false, false, true, None).expect("stage sin hooks");
        assert!(s["staged"].as_array().unwrap().iter().any(|x| x == "n.txt"), "{s}");
        assert!(!marca.exists(), "post-index-change se ejecutó con sin_hooks");
        git_studio_stage(&c, Some(vec!["n.txt".into()]), None, true, false, true, None).expect("unstage sin hooks");
        assert!(!marca.exists());
        git_studio_stage(&c, Some(vec!["n.txt".into()]), None, false, false, false, None).unwrap();
        assert!(marca.exists(), "control: el hook sí corre sin la bandera");
    }

    #[test]
    fn commit_sin_hooks_no_firma_y_stage_sin_hooks_rechaza_filtros() {
        let r = repo("b2_gpg");
        let c = r.top.to_string_lossy().into_owned();
        let gpg = testigo(&r.base, "PWN_GPG");
        g(&r.top, &["config", "commit.gpgSign", "true"]);
        g(&r.top, &["config", "gpg.program", &gpg]);
        fs::write(r.top.join("f.txt"), "f\n").unwrap();
        git_studio_stage(&c, Some(vec!["f.txt".into()]), None, false, false, true, None).unwrap();
        let cm = git_studio_commit(&c, "feat: sin firma", false, true).expect("commit sin hooks");
        assert_eq!(cm["ok"], true);
        assert!(!r.base.join("PWN_GPG").exists(), "gpg.program trampa ejecutado");
        assert!(gout(&r.top, &["cat-file", "commit", "HEAD"]).lines().all(|l| !l.starts_with("gpgsig")), "commit sin firma");

        fs::write(r.top.join("h.txt"), "h\n").unwrap();
        git_studio_stage(&c, Some(vec!["h.txt".into()]), None, false, false, false, None).unwrap();
        let _ = git_studio_commit(&c, "feat: humano", false, false);
        assert!(!r.base.join("PWN_GPG").exists(), "el commit humano tampoco usa el gpg.program del repo");

        let r2 = repo("b2_filtro");
        let c2 = r2.top.to_string_lossy().into_owned();
        let filtro = testigo(&r2.base, "PWN_FILTER");
        g(&r2.top, &["config", "filter.p.clean", &filtro]);
        fs::write(r2.top.join(".gitattributes"), "*.txt filter=p\n").unwrap();
        fs::write(r2.top.join("z.txt"), "z\n").unwrap();
        let e = git_studio_stage(&c2, Some(vec!["z.txt".into()]), None, false, false, true, None).unwrap_err();
        assert!(e.starts_with("[Seguridad]") && e.contains("filter.p.clean"), "{e}");
        assert!(!r2.base.join("PWN_FILTER").exists(), "el filtro se ejecutó");
        for k in ["core.sshCommand", "remote.origin.receivepack"] {
            let r3 = repo("b2_cfg");
            g(&r3.top, &["config", k, "/usr/bin/true"]);
            fs::write(r3.top.join("q.txt"), "q\n").unwrap();
            assert!(git_studio_stage(&r3.top.to_string_lossy(), Some(vec!["q.txt".into()]), None, false, false, true, None).is_err(), "{k}");
        }
    }

    #[test]
    fn push_audita_url_efectiva_y_pr_audita_actor() {
        use super::super::bitacora::tomar_captura_seguridad_detalle_test as captura;
        let r = repo("m4_push");
        let c = r.top.to_string_lossy().into_owned();
        let bare = r.base.join("remoto.git");
        fs::create_dir_all(&bare).unwrap();
        g(&bare, &["init", "-q", "--bare"]);
        let bare_s = fs::canonicalize(&bare).unwrap().to_string_lossy().into_owned();
        g(&r.top, &["remote", "add", "origin", "alias:remoto"]);
        g(&r.top, &["config", &format!("url.{bare_s}.insteadOf"), "alias:remoto"]);
        let _ = captura();
        let p = git_studio_push(&c, Some("origin"), Some("main"), true, Some("mcp"), false).expect("push");
        assert_eq!(p["urlEfectiva"], json!(bare_s));
        let ev = captura();
        let (_, actor, det) = ev.iter().find(|(a, _, _)| a == "git_push").expect("auditoría git_push");
        assert_eq!(actor, "mcp");
        assert_eq!(det["urlEfectiva"], json!(bare_s), "{det}");
        assert_eq!(det["remoto"], "origin");
        let e = git_studio_push(&c, Some("origin"), Some("main"), false, Some("mcp"), true).unwrap_err();
        assert!(e.starts_with("[Seguridad]") && e.contains("insteadof"), "{e}");
        let _ = captura();
        git_studio_crear_pr(&c, None, None, Some("main"), false, true, Some("mcp")).unwrap();
        let ev = captura();
        assert!(ev.iter().any(|(a, actor, d)| a == "git_crear_pr_preview" && actor == "mcp" && d["origen"] == "mcp"), "{ev:?}");
        git_studio_crear_pr(&c, None, None, Some("main"), false, true, None).unwrap();
        assert!(captura().iter().any(|(a, actor, _)| a == "git_crear_pr_preview" && actor == "usuario"));
        assert_eq!(sanitizar_url_remoto("https://user:tok@github.com/o/r.git"), "https://github.com/o/r.git");
        assert_eq!(sanitizar_url_remoto("ssh://git@host:22/r"), "ssh://host:22/r");
        assert_eq!(sanitizar_url_remoto("git@github.com:o/r.git"), "git@github.com:o/r.git");
    }

    #[test]
    fn core_worktree_fuera_de_la_raiz_se_rechaza() {
        let r = repo("m5_worktree");
        fs::write(r.base.join("secreto_padre.txt"), "NO-LISTAR").unwrap();
        g(&r.top, &["config", "core.worktree", "../.."]);
        let e = git_studio_estado(&r.top.to_string_lossy()).unwrap_err();
        assert!(e.contains("core.worktree"), "{e}");
        assert!(!e.contains("secreto_padre"));
        assert!(raiz_repo(&r.top.to_string_lossy()).is_err());
        assert!(git_studio_stage(&r.top.to_string_lossy(), None, None, false, true, false, None).is_err());

        let r2 = repo("m5_normal");
        let wt = r2.base.join("wt");
        g(&r2.top, &["worktree", "add", "-q", &wt.to_string_lossy(), "-b", "rama-wt"]);
        assert!(git_studio_estado(&wt.to_string_lossy()).is_ok());
        assert!(git_studio_estado(&r2.top.join(".").to_string_lossy()).is_ok());
    }

    #[test]
    fn parche_ligado_a_un_archivo_y_enmendar_exige_bypass() {
        let r = repo("m7_parche");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("otro.txt"), "o\n").unwrap();
        g(&r.top, &["add", "otro.txt"]);
        g(&r.top, &["commit", "-q", "-m", "otro"]);
        let mod_a = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n uno\n-dos\n+DOS\n tres\n";
        let crea = "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+x\n";
        let borra = "diff --git a/otro.txt b/otro.txt\ndeleted file mode 100644\n--- a/otro.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-o\n";
        let dos = format!("{mod_a}{}", "diff --git a/otro.txt b/otro.txt\n--- a/otro.txt\n+++ b/otro.txt\n@@ -1 +1 @@\n-o\n+O\n");
        let cruzado = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/otro.txt\n@@ -1 +1 @@\n-o\n+O\n";
        let renombra = "diff --git a/a.txt b/z.txt\nrename from a.txt\nrename to z.txt\n";
        for (p, etq) in [(crea, "crea"), (borra, "borra"), (dos.as_str(), "dos archivos"), (cruzado, "rutas cruzadas"), (renombra, "renombra")] {
            assert!(git_studio_stage(&c, None, Some(p.into()), false, false, false, None).is_err(), "{etq}");
        }
        assert!(git_studio_stage(&c, None, Some(mod_a.into()), false, false, false, Some("otro.txt".into())).is_err(), "ruta ≠ objetivo");
        assert!(git_studio_stage(&c, Some(vec!["otro.txt".into()]), Some(mod_a.into()), false, false, false, None).is_err(), "archivos[0] como objetivo");
        let ok = git_studio_stage(&c, None, Some(mod_a.into()), false, false, false, Some("a.txt".into())).expect("parche válido");
        assert!(ok["staged"].as_array().unwrap().iter().any(|x| x == "a.txt"), "{ok}");
        assert!(!r.top.join("n.txt").exists() && r.top.join("otro.txt").exists());
        let e = git_studio_commit(&c, "x", true, true).unwrap_err();
        assert_eq!(e, "[Seguridad] Enmendar el último commit requiere bypassPermissions.");
    }

    #[test]
    fn config_worktree_se_neutraliza_y_rechaza() {
        let r = repo("ha_worktree_cfg");
        let c = r.top.to_string_lossy().into_owned();
        g(&r.top, &["config", "extensions.worktreeConfig", "true"]);
        let filtro = testigo(&r.base, "PWN_WT");
        g(&r.top, &["config", "--worktree", "filter.p.clean", &filtro]);
        g(&r.top, &["config", "--worktree", "filter.p.smudge", &filtro]);
        assert!(fs::read_to_string(r.top.join(".git/config.worktree")).unwrap().contains("PWN_WT"), "fixture en config.worktree");
        fs::write(r.top.join(".gitattributes"), "*.txt filter=p\n").unwrap();
        fs::write(r.top.join("a.txt"), "uno\nCAMBIO\ntres\n").unwrap();
        assert!(claves_config_local(&r.top, r"^filter\..*").iter().any(|k| k == "filter.p.clean"), "ámbito worktree visible");
        git_studio_estado(&c).expect("estado");
        sistema::git_estado_diff(&c).expect("diff");
        assert!(!r.base.join("PWN_WT").exists(), "filtro de config.worktree ejecutado en lectura");
        let e = git_studio_stage(&c, Some(vec!["a.txt".into()]), None, false, false, true, None).unwrap_err();
        assert!(e.starts_with("[Seguridad]") && e.contains("filter.p.clean"), "{e}");
        assert!(!r.base.join("PWN_WT").exists());

        let _ = gout(&r.top, &["diff"]);
        assert!(r.base.join("PWN_WT").exists(), "control: fixture hostil válido");
        let r2 = repo("ha_ssh");
        g(&r2.top, &["config", "extensions.worktreeConfig", "true"]);
        g(&r2.top, &["config", "--worktree", "core.sshCommand", "/usr/bin/true"]);
        fs::write(r2.top.join("q.txt"), "q\n").unwrap();
        let e = git_studio_stage(&r2.top.to_string_lossy(), Some(vec!["q.txt".into()]), None, false, false, true, None).unwrap_err();
        assert!(e.contains("core.sshcommand"), "{e}");
        let r3 = repo("ha_core_wt");
        fs::write(r3.base.join("secreto_padre.txt"), "x").unwrap();
        g(&r3.top, &["config", "extensions.worktreeConfig", "true"]);
        g(&r3.top, &["config", "--worktree", "core.worktree", "../.."]);
        assert!(git_studio_estado(&r3.top.to_string_lossy()).unwrap_err().contains("core.worktree"));
        assert!(!claves_config_local(&r3.top, r"^core\.worktree$").is_empty(), "M5 ve core.worktree del ámbito worktree");
    }

    #[test]
    fn filtro_con_igual_en_el_nombre_se_neutraliza() {
        let r = repo("hb_igual");
        let c = r.top.to_string_lossy().into_owned();
        let filtro = testigo(&r.base, "PWN_IGUAL");
        g(&r.top, &["config", "filter.a=b.clean", &filtro]);
        g(&r.top, &["config", "filter.a=b.smudge", &filtro]);
        g(&r.top, &["config", "filter.a=b.required", "true"]);
        fs::write(r.top.join(".gitattributes"), "*.txt filter=a=b\n").unwrap();
        fs::write(r.top.join("a.txt"), "uno\nOTRO\ntres\n").unwrap();
        let n = neutralizadores_filtros(&r.top).unwrap();
        assert!(n.contains(&("filter.a=b.clean".to_owned(), String::new())), "{n:?}");
        assert!(n.contains(&("filter.a=b.required".to_owned(), "false".to_owned())), "{n:?}");
        git_studio_estado(&c).expect("estado");
        sistema::git_estado_diff(&c).expect("diff");
        let _ = git_studio_crear_pr(&c, None, None, Some("main"), false, true, None);
        assert!(!r.base.join("PWN_IGUAL").exists(), "filtro `a=b` ejecutado en lectura");
        let e = git_studio_stage(&c, Some(vec!["a.txt".into()]), None, false, false, true, None).unwrap_err();
        assert!(e.starts_with("[Seguridad]") && e.contains("filter.a=b.clean"), "{e}");
        let _ = gout(&r.top, &["diff"]);
        assert!(r.base.join("PWN_IGUAL").exists(), "control: el git crudo sí ejecuta el filtro `a=b`");
    }

    #[test]
    fn parche_con_segundo_bloque_sin_diff_git_se_rechaza() {
        let r = repo("hc_bloque");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("otro.txt"), "o\n").unwrap();
        g(&r.top, &["add", "otro.txt"]);
        g(&r.top, &["commit", "-q", "-m", "otro"]);
        let mod_a = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n uno\n-dos\n+DOS\n tres\n";
        let pegado = format!("{mod_a}--- a/otro.txt\n+++ b/otro.txt\n@@ -1 +1 @@\n-o\n+O\n");
        let e = validar_parche_archivo(&pegado, Some("a.txt")).unwrap_err();
        assert!(e.contains("un par de encabezados"), "{e}");
        assert!(git_studio_stage(&c, None, Some(pegado), false, false, false, Some("a.txt".into())).is_err());
        assert_eq!(fs::read_to_string(r.top.join("otro.txt")).unwrap(), "o\n");

        let corto = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-uno\n+UNO\n--- a/otro.txt\n+++ b/otro.txt\n";
        assert!(validar_parche_archivo(corto, Some("a.txt")).is_err());

        let sql = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,1 @@\n--- comentario\n uno\n";
        assert_eq!(validar_parche_archivo(sql, Some("a.txt")).unwrap(), "a.txt");
        assert!(validar_parche_archivo(mod_a, Some("a.txt")).is_ok());
        assert!(validar_parche_archivo("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ basura @@\n", Some("a.txt")).is_err());
    }

    #[test]
    fn repo_hostil_fsmonitor_no_ejecuta_codigo() {
        let r = repo("hostil");
        let marca = r.base.join("PWNED");
        let script = r.base.join("monitor.sh");
        fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marca.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        g(&r.top, &["config", "core.fsmonitor", &script.to_string_lossy()]);
        let hook = r.top.join(".git/hooks/post-checkout");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marca.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = git_studio_estado(&r.top.to_string_lossy()).unwrap();
        assert!(!marca.exists(), "fsmonitor/hook hostil ejecutado durante la lectura");
    }

    #[test]
    fn nombres_de_ref_y_titulos() {
        for malo in ["-f", "+main", "a:b", "a..b", "", "x.lock", "/x", "a b", "ext::sh"] {
            assert!(validar_nombre_ref("rama", malo).is_err(), "{malo}");
        }
        assert!(validar_nombre_ref("rama", "feat/abc-1.2").is_ok());
        assert_eq!(titulo_desde_rama("fix/crash_al_abrir"), "fix: crash al abrir");
        assert_eq!(titulo_desde_rama("mejora-login"), "Mejora login");
    }

    fn testigo_sale(base: &Path, marca: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let ruta = base.join(format!("{marca}.sh"));
        fs::write(&ruta, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", base.join(marca).display())).unwrap();
        fs::set_permissions(&ruta, fs::Permissions::from_mode(0o755)).unwrap();
        ruta.to_string_lossy().into_owned()
    }

    #[test]
    fn clon_parcial_promisor_no_ejecuta_uploadpack_al_leer() {
        let r = repo("r1_promisor");
        let c = r.top.to_string_lossy().into_owned();
        let blob = gout(&r.top, &["rev-parse", "HEAD:a.txt"]);
        assert_eq!(blob.len(), 40, "sha del blob: {blob}");
        let obj = r.top.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        fs::remove_file(&obj).expect("borrar el objeto del blob para que falte");
        let up = testigo_sale(&r.base, "PWN_PROMISOR");
        let falso_remoto = r.base.join("remoto_inexistente");
        for (k, v) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", falso_remoto.to_str().unwrap()),
            ("remote.origin.promisor", "true"),
            ("remote.origin.uploadpack", up.as_str()),
        ] {
            g(&r.top, &["config", k, v]);
        }
        fs::write(r.top.join("a.txt"), "uno\nDOS\ntres\n").unwrap();
        let marca = r.base.join("PWN_PROMISOR");
        let _ = git_studio_estado(&c);
        assert!(!marca.exists(), "git_studio_estado ejecutó uploadpack (lazy fetch)");
        let _ = sistema::git_estado_diff(&c);
        assert!(!marca.exists(), "git_estado_diff ejecutó uploadpack (lazy fetch)");
        let _ = git_studio_crear_pr(&c, None, None, Some("main"), false, true, None);
        assert!(!marca.exists(), "git_studio_crear_pr(preview) ejecutó uploadpack (lazy fetch)");

        let _ = gout(&r.top, &["diff"]);
        assert!(marca.exists(), "control: el diff crudo dispara el lazy fetch del clon parcial fabricado");
    }

    #[test]
    fn repo_anidado_gitlink_no_ejecuta_filtros_ni_diff_externo() {
        let r = repo("r1_anidado");
        let c = r.top.to_string_lossy().into_owned();
        let sub = r.top.join("sub");
        fs::create_dir_all(&sub).unwrap();
        g(&sub, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.email", "test@indeev.local"), ("user.name", "Test"), ("commit.gpgsign", "false")] {
            g(&sub, &["config", k, v]);
        }
        fs::write(sub.join("s.txt"), "a\n").unwrap();
        fs::write(sub.join(".gitattributes"), "*.txt filter=p\n").unwrap();
        g(&sub, &["add", "."]);
        g(&sub, &["commit", "-q", "-m", "sub"]);
        g(&r.top, &["add", "sub"]);
        fs::write(r.top.join(".gitmodules"), "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n").unwrap();
        g(&r.top, &["add", ".gitmodules"]);
        g(&r.top, &["commit", "-q", "-m", "gitlink"]);
        let (filtro, difx) = (testigo(&r.base, "PWN_SUB"), testigo_sale(&r.base, "PWN_SUB2"));
        g(&sub, &["config", "filter.p.clean", &filtro]);
        g(&sub, &["config", "diff.external", &difx]);
        g(&r.top, &["config", "diff.submodule", "diff"]);

        fs::write(sub.join("s.txt"), "b\n").unwrap();
        fs::write(r.top.join("a.txt"), "uno\nDOS modificado\ntres\n").unwrap();
        let (m1, m2) = (r.base.join("PWN_SUB"), r.base.join("PWN_SUB2"));
        let ninguna = |etapa: &str| {
            assert!(!m1.exists(), "{etapa}: se ejecutó filter.p.clean del repo anidado");
            assert!(!m2.exists(), "{etapa}: se ejecutó diff.external del repo anidado");
        };
        let e = git_studio_estado(&c).expect("estado");
        assert!(e["archivos"].as_array().unwrap().iter().any(|a| a["ruta"] == "a.txt"), "{e}");
        ninguna("git_studio_estado");
        let d = sistema::git_estado_diff(&c).expect("git_estado_diff");
        assert!(d.to_string().contains("a.txt"), "{d}");
        ninguna("git_estado_diff");

        let _ = gout(&r.top, &["status", "--porcelain"]);
        assert!(m1.exists(), "control: status crudo ejecuta el filtro del repo anidado");
        let _ = gout(&r.top, &["diff", "HEAD"]);
        assert!(m2.exists(), "control: diff crudo con diff.submodule=diff ejecuta diff.external del repo anidado");
    }

    #[test]
    fn descartar_no_rastreado_sin_papelera_falla_sin_borrar() {
        let _sop = sistema::SoporteAislado::nuevo("gs_papelera");
        let r = repo("r4_papelera");
        let c = r.top.to_string_lossy().into_owned();
        fs::write(r.top.join("basura.tmp"), "x").unwrap();
        sistema::simular_fallo_papelera_test(true);
        let err = git_studio_discard(&c, vec!["basura.tmp".into()], true, true);
        sistema::simular_fallo_papelera_test(false);
        assert!(err.is_err(), "papelera caída ⇒ Err: {err:?}");
        assert!(r.top.join("basura.tmp").exists(), "el archivo no debe borrarse si la Papelera falla");
        let ok = git_studio_discard(&c, vec!["basura.tmp".into()], true, true).expect("descartar");
        assert_eq!(ok["enPapelera"], json!(["basura.tmp"]));
        assert!(!r.top.join("basura.tmp").exists());
        let movidos: Vec<_> = fs::read_dir(sistema::soporte().join("papelera_test")).unwrap().flatten().collect();
        assert!(movidos.iter().any(|e| e.file_name().to_string_lossy().ends_with("_basura.tmp")), "movido a papelera_test");
    }
}
