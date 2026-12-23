//! Importación de sesiones, forjas de código y convenciones que recibe cada agente.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::extras;
use super::sistema::{self, home, soporte};

fn mtime_ms(p: &Path) -> i64 {
    fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn fnv1a(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn ejecutar_rapido(bin: &Path, args: &[&str], cwd: Option<&Path>, env_extra: &[(String, String)], segs: u64) -> Option<(bool, String)> {
    use std::io::Read;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(cwd.unwrap_or(&home()))
        .env_clear()
        .envs(sistema::entorno())
        .envs(env_extra.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut h = cmd.spawn().ok()?;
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
    let fin = Instant::now() + Duration::from_secs(segs);
    let status = loop {
        match h.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < fin => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = h.kill();
                let _ = h.wait();
                return None;
            }
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    let out = String::from_utf8_lossy(&stdout).trim().to_owned();
    let err = String::from_utf8_lossy(&stderr).trim().to_owned();
    let combinado = if out.is_empty() { err } else if err.is_empty() { out } else { format!("{out}\n{err}") };
    Some((status.success(), combinado))
}

pub(crate) const MARCA_INI: &str = "<!-- indeev-code:adaptacion:inicio -->";
pub(crate) const MARCA_FIN: &str = "<!-- indeev-code:adaptacion:fin -->";

pub use super::skills_nativas::{
    contenido_skill_gestor, mcp_permitido_en_proyecto, registrar_skill_nativa, validar_skill_nativa, vincular_skill_proyecto,
    InputSkillNativa,
};

#[derive(Clone, Debug)]
pub struct SkillCanonica {
    pub slug: String,
    pub nombre: String,
    pub descripcion: String,
    pub extras_fm: Vec<String>,
    pub cuerpo: String,
}

pub fn parsear_skill_canonica(slug_def: &str, texto: &str) -> SkillCanonica {
    let mut sin_adaptacion = texto.replace("\r\n", "\n");
    if let Some(i) = sin_adaptacion.find(MARCA_INI) {
        if let Some(j) = sin_adaptacion[i..].find(MARCA_FIN) {
            let fin = i + j + MARCA_FIN.len();
            sin_adaptacion.replace_range(i..fin, "");
        } else {
            sin_adaptacion.truncate(i);
        }
    }
    let (n_fm, d_fm) = extras::frontmatter(&sin_adaptacion);
    let mut extras_fm = Vec::new();
    let recorte = sin_adaptacion.trim_start();
    let mut cuerpo = recorte;
    if let Some(resto_ini) = recorte.strip_prefix("---\n") {
        let mut offset = 0usize;
        let mut en_desc_bloque = false;
        for l in resto_ini.split('\n') {
            let sig = (offset + l.len() + 1).min(resto_ini.len());
            if l.trim() == "---" {
                cuerpo = &resto_ini[sig..];
                break;
            }
            offset = sig;
            if en_desc_bloque {
                if l.starts_with(' ') || l.starts_with('\t') || l.trim().is_empty() {
                    continue;
                }
                en_desc_bloque = false;
            }
            if l.starts_with("name:") {
                continue;
            }
            if l.starts_with("description:") {
                en_desc_bloque = true;
                continue;
            }

            if !(l.trim().is_empty() && extras_fm.is_empty()) {
                extras_fm.push(l.to_owned());
            }
        }
        while extras_fm.last().is_some_and(|l| l.trim().is_empty()) {
            extras_fm.pop();
        }
    }
    let slug_base = slug_normalizado(slug_def);
    let slug = if !slug_base.is_empty() {
        slug_base
    } else {
        slug_normalizado(n_fm.as_deref().unwrap_or(slug_def))
    };
    let mut desc = d_fm.unwrap_or_default().trim().to_owned();
    for prefijo in ["Activate this skill when ", "Activa esta skill cuando ", "Use when ", "Usar cuando "] {
        if let Some(resto) = desc.strip_prefix(prefijo) {
            if !resto.trim().is_empty() && desc.contains(" [indeev-sync]") {
                desc = resto.replace(" [indeev-sync]", "").trim().to_owned();
            }
        }
    }
    if desc.is_empty() {
        desc = cuerpo
            .lines()
            .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .unwrap_or("Skill compartida del proyecto")
            .trim()
            .chars()
            .take(180)
            .collect();
    }
    SkillCanonica {
        nombre: n_fm.unwrap_or_else(|| slug.clone()),
        slug,
        descripcion: desc,
        extras_fm,
        cuerpo: cuerpo.trim().to_owned(),
    }
}

pub fn slug_normalizado(s: &str) -> String {
    let mut out = String::new();
    let mut guion = false;
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
            guion = false;
        } else if !guion && !out.is_empty() {
            out.push('-');
            guion = true;
        }
    }

    out.truncate(64);
    out.trim_matches(['-', '_']).to_owned()
}

fn huella_canonica(sk: &SkillCanonica) -> String {
    fnv1a(&format!("{}|{}|{}|{}", sk.nombre.trim(), sk.descripcion.trim(), sk.cuerpo.trim(), sk.extras_fm.join("\n")))
}

fn huella_contenido(sk: &SkillCanonica) -> String {
    fnv1a(&format!("{}|{}", sk.descripcion.trim(), sk.cuerpo.trim()))
}

pub fn tropicalizar_skill(prov: &str, sk: &SkillCanonica) -> String {
    let desc = extras::escalar_yaml_doble(sk.descripcion.replace('\n', " ").trim());
    let mut frontmatter = format!("---\nname: {}\ndescription: {desc}\n", sk.slug);
    for ex in &sk.extras_fm {
        frontmatter.push_str(ex);
        frontmatter.push('\n');
    }
    frontmatter.push_str("---");
    let slug = &sk.slug;
    let guia = match prov {
        "claude" => format!(
            "{MARCA_INI}\n\
             ## Adaptación de harness · Claude Code (`indeev-code`)\n\
             - **Invocación:** `/{slug}` o activación automática según `description`.\n\
             - **Copias equivalentes:** Codex (`.agents/skills/{slug}`) y Antigravity (`.gemini/skills/{slug}`). Cada una funciona sola en su CLI; `indeev-code` las iguala al abrirse.\n\
             {MARCA_FIN}"
        ),
        "codex" => format!(
            "{MARCA_INI}\n\
             ## Adaptación de harness · OpenAI Codex (`indeev-code`)\n\
             - **Invocación:** `${slug}` o activación automática según `description`.\n\
             - **Equivalencia de herramientas:** `Read`/`Grep`/`Bash` son tus herramientas de lectura y `shell`; `Edit`/`Write` es `apply_patch`; `Agent`/`Task` es tu delegación nativa.\n\
             - **Copias equivalentes:** Claude (`.claude/skills/{slug}`) y Antigravity (`.gemini/skills/{slug}`). Cada una funciona sola en su CLI; `indeev-code` las iguala al abrirse.\n\
             {MARCA_FIN}"
        ),
        _ => format!(
            "{MARCA_INI}\n\
             ## Adaptación de harness · Antigravity / Gemini (`indeev-code`)\n\
             - **Equivalencia de herramientas:** `Read` es `read_file`; `Edit`/`Write` son `edit_file`/`write_file`; `Bash` es `run_command`; `Agent`/`Task` es `invoke_subagent`; `AskUserQuestion` es `ask_question`.\n\
             - **Copias equivalentes:** Claude (`.claude/skills/{slug}`) y Codex (`.agents/skills/{slug}`). Cada una funciona sola en su CLI; `indeev-code` las iguala al abrirse.\n\
             {MARCA_FIN}"
        ),
    };
    format!("{frontmatter}\n\n{}\n\n{guia}\n", sk.cuerpo.trim())
}

pub(crate) fn dir_skills_prov(base: &Path, prov: &str) -> PathBuf {
    match prov {
        "claude" => base.join(".claude/skills"),
        "codex" => base.join(".agents/skills"),
        _ => base.join(".gemini/skills"),
    }
}

fn misma_ruta_canonica(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn copiar_complementos(origen: &Path, destino: &Path) {
    if misma_ruta_canonica(origen, destino) || es_symlink_ruta(destino) || es_symlink_ruta(origen) {
        return;
    }
    let Ok(rd) = fs::read_dir(origen) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        let nombre = e.file_name();
        if nombre == "SKILL.md" || nombre.to_string_lossy().starts_with('.') {
            continue;
        }
        let dst = destino.join(&nombre);
        if es_symlink_ruta(&dst) {
            continue;
        }
        if ft.is_dir() {
            let _ = fs::create_dir_all(&dst);
            copiar_complementos(&p, &dst);
        } else if ft.is_file() {
            if misma_ruta_canonica(&p, &dst) {
                continue;
            }
            let copiar = match (fs::metadata(&p), fs::metadata(&dst)) {
                (Ok(ma), Ok(mb)) => mtime_ms(&p) > mtime_ms(&dst) || ma.len() != mb.len(),
                (Ok(_), Err(_)) => true,
                _ => false,
            };
            if copiar {
                let _ = fs::copy(&p, &dst);
            }
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct EstadoSyncSkills {
    huellas: HashMap<String, String>,
}

fn ruta_sync_skills() -> PathBuf {
    soporte().join("skills_sync.json")
}

fn es_symlink_ruta(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn ruta_registro_skills() -> PathBuf {
    soporte().join("skills_registry.json")
}

#[derive(Serialize, Deserialize, Default, PartialEq, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct HuellaSkill {
    mtime_ns: u128,
    tamano: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
struct RegistroSkills {
    version: u32,
    skills: BTreeMap<String, HuellaSkill>,
}

fn recalcular_registro(bases: &[PathBuf], previo: &RegistroSkills) -> RegistroSkills {
    use sha2::{Digest, Sha256};
    let mut nuevo = RegistroSkills { version: 1, skills: BTreeMap::new() };
    for base in bases {
        for p in ["claude", "codex", "gemini"] {
            let Ok(rd) = fs::read_dir(dir_skills_prov(base, p)) else { continue };
            for e in rd.flatten() {
                let arch = e.path().join("SKILL.md");
                if es_symlink_ruta(&e.path()) || es_symlink_ruta(&arch) {
                    continue;
                }
                let Ok(md) = fs::metadata(&arch) else { continue };
                if !md.is_file() {
                    continue;
                }
                let mtime_ns = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                let clave = arch.to_string_lossy().into_owned();
                let sha256 = match previo.skills.get(&clave) {
                    Some(h) if h.mtime_ns == mtime_ns && h.tamano == md.len() => h.sha256.clone(),
                    _ => fs::read(&arch).map(|b| hex::encode(Sha256::digest(&b))).unwrap_or_default(),
                };
                nuevo.skills.insert(clave, HuellaSkill { mtime_ns, tamano: md.len(), sha256 });
            }
        }
    }
    nuevo
}

fn respaldar_copia_perdedora(dir: &Path, base: &str, slug: &str, prov: &str, texto: &str) -> bool {
    let ms = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let destino = dir.join(format!("{}-{slug}.{prov}.{ms}.md", fnv1a(base)));
    if sistema::escribir_privado_0600(&destino, texto.as_bytes()).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    true
}

fn sincronizar_en_base_con(base: &Path, estado: &mut EstadoSyncSkills, dir_respaldo: Option<&Path>) -> (usize, usize) {
    let provs = ["claude", "codex", "gemini"];

    let mut slugs = BTreeMap::<String, Vec<(String, PathBuf, i64, SkillCanonica)>>::new();

    for p in provs {
        let mut dirs = vec![dir_skills_prov(base, p)];
        if p == "codex" {
            dirs.push(base.join(".codex/skills"));
        }
        for d in dirs {
            let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let dir_sk = e.path();
                let archivo = dir_sk.join("SKILL.md");

                if es_symlink_ruta(&dir_sk) || es_symlink_ruta(&archivo) {
                    continue;
                }
                let Ok(texto) = fs::read_to_string(&archivo) else { continue };
                let slug_dir = slug_normalizado(&e.file_name().to_string_lossy());
                if slug_dir.is_empty() {
                    continue;
                }
                let sk = parsear_skill_canonica(&slug_dir, &texto);
                let mt = mtime_ms(&archivo);
                let entrada = slugs.entry(slug_dir.clone()).or_default();

                if let Some(pos) = entrada.iter().position(|(pr, _, _, _)| pr == p) {
                    if mt > entrada[pos].2 {
                        entrada[pos] = (p.to_owned(), dir_sk, mt, sk);
                    }
                } else {
                    entrada.push((p.to_owned(), dir_sk, mt, sk));
                }
            }
        }
    }

    if base == home() {
        let oc_skills = base.join(".config/opencode/skills");
        if let Ok(rd) = fs::read_dir(&oc_skills) {
            for e in rd.flatten() {
                let p = e.path();
                let (arch, raw_slug, dir_origen) = if p.is_dir() {
                    (p.join("SKILL.md"), e.file_name().to_string_lossy().into_owned(), p.clone())
                } else if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();

                    (p.clone(), stem, p.clone())
                } else {
                    continue;
                };
                let slug_dir = slug_normalizado(&raw_slug);
                if slug_dir.is_empty() || slugs.contains_key(&slug_dir) {
                    continue;
                }
                if let Ok(texto) = fs::read_to_string(&arch) {
                    let sk = parsear_skill_canonica(&slug_dir, &texto);
                    slugs.entry(slug_dir).or_default().push(("opencode".to_owned(), dir_origen, mtime_ms(&arch), sk));
                }
            }
        }
        let internas_cursor = ["create-rule", "create-skill", "create-subagent", "migrate-to-skills", "shell", "update-cursor-settings"];
        let cur_skills = base.join(".cursor/skills-cursor");
        if let Ok(rd) = fs::read_dir(&cur_skills) {
            for e in rd.flatten() {
                let dir_sk = e.path();
                let slug_dir = slug_normalizado(&e.file_name().to_string_lossy());
                if slug_dir.is_empty() || internas_cursor.contains(&slug_dir.as_str()) || slugs.contains_key(&slug_dir) {
                    continue;
                }
                let arch = dir_sk.join("SKILL.md");
                if let Ok(texto) = fs::read_to_string(&arch) {
                    let sk = parsear_skill_canonica(&slug_dir, &texto);
                    slugs.entry(slug_dir).or_default().push(("cursor".to_owned(), dir_sk, mtime_ms(&arch), sk));
                }
            }
        }
    }

    let (mut creadas, mut actualizadas) = (0usize, 0usize);
    let base_str = base.to_string_lossy().into_owned();

    for (slug, encontradas) in slugs {
        if encontradas.is_empty() {
            continue;
        }
        let clave = format!("{base_str}|{slug}");
        let previa = estado.huellas.get(&clave).cloned();

        let ganadora = encontradas
            .iter()
            .filter(|(_, _, _, sk)| Some(huella_canonica(sk)) != previa)
            .max_by_key(|(_, _, mt, _)| *mt)
            .or_else(|| encontradas.iter().max_by_key(|(_, _, mt, _)| *mt))
            .unwrap();

        let dir_ganador = ganadora.1.clone();
        let mut canonica = ganadora.3.clone();
        canonica.slug = slug.clone();

        if canonica.extras_fm.is_empty() {
            if let Some((_, _, _, sk_cl)) = encontradas.iter().find(|(p, _, _, _)| p == "claude") {
                canonica.extras_fm = sk_cl.extras_fm.clone();
            }
        }
        let nueva_huella = huella_canonica(&canonica);

        if let Some(dir) = dir_respaldo {
            let mut respaldo_fallido = false;
            for (prov, dir_sk, _, sk) in &encontradas {
                let distinta = huella_contenido(sk) != huella_contenido(&canonica) || (!sk.extras_fm.is_empty() && sk.extras_fm != canonica.extras_fm);
                let editada = Some(huella_canonica(sk)) != previa && distinta;
                if editada && dir_sk != &dir_ganador && ["claude", "codex", "gemini"].contains(&prov.as_str()) {
                    if let Ok(texto) = fs::read_to_string(dir_sk.join("SKILL.md")) {
                        respaldo_fallido |= !respaldar_copia_perdedora(dir, &base_str, &slug, prov, &texto);
                    }
                }
            }
            if respaldo_fallido {
                continue;
            }
        }

        let mut raices_vistas: Vec<PathBuf> = Vec::new();
        for p in provs {
            let raiz_prov = dir_skills_prov(base, p);
            let dir_dst = raiz_prov.join(&slug);

            if let Ok(can_raiz) = fs::canonicalize(&raiz_prov) {
                if raices_vistas.contains(&can_raiz) {
                    continue;
                }
                raices_vistas.push(can_raiz);
            }

            if es_symlink_ruta(&dir_dst) {
                continue;
            }
            let arch_dst = dir_dst.join("SKILL.md");
            if es_symlink_ruta(&arch_dst) {
                continue;
            }
            let esperado = tropicalizar_skill(p, &canonica);
            let actual = fs::read_to_string(&arch_dst).ok();
            let existia = actual.is_some();
            if actual.as_deref() != Some(esperado.as_str()) {
                if fs::create_dir_all(&dir_dst).is_ok() && fs::write(&arch_dst, &esperado).is_ok() {
                    if existia {
                        actualizadas += 1;
                    } else {
                        creadas += 1;
                    }
                }
            }
            if !misma_ruta_canonica(&dir_dst, &dir_ganador) && dir_dst.is_dir() {
                copiar_complementos(&dir_ganador, &dir_dst);
            }
        }
        estado.huellas.insert(clave, nueva_huella);
    }
    (creadas, actualizadas)
}

pub fn sincronizar_skills(cwd: Option<&str>) -> Result<Value, String> {
    sincronizar_skills_en(&home(), cwd, &ruta_sync_skills(), &ruta_registro_skills(), false)
}

pub(crate) fn sincronizar_skills_en(h: &Path, cwd: Option<&str>, ruta_est: &Path, ruta_reg: &Path, permitir_temp: bool) -> Result<Value, String> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _g = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());

    let mut estado: EstadoSyncSkills = fs::read_to_string(ruta_est)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let registro_previo: RegistroSkills = fs::read_to_string(ruta_reg).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();

    let h = h.to_path_buf();
    let dir_respaldo = ruta_est.with_file_name("skills_respaldo");
    let (mut c_tot, mut a_tot) = sincronizar_en_base_con(&h, &mut estado, Some(&dir_respaldo));
    let mut bases = vec![h.clone()];

    let mut proy_sinc = None;
    if let Some(c) = cwd.filter(|c| !c.trim().is_empty()) {
        let raiz = PathBuf::from(sistema::raiz_proyecto(c));
        let es_temp = !permitir_temp && (raiz.starts_with("/tmp") || raiz.starts_with("/private/tmp") || raiz.starts_with("/var/folders"));
        if raiz.is_dir() && raiz != h && !es_temp {
            let tiene_skills = [".claude/skills", ".agents/skills", ".codex/skills", ".gemini/skills"]
                .iter()
                .any(|sub| raiz.join(sub).is_dir());
            if tiene_skills {
                let (c, a) = sincronizar_en_base_con(&raiz, &mut estado, Some(&dir_respaldo));
                c_tot += c;
                a_tot += a;
                proy_sinc = Some(raiz.to_string_lossy().into_owned());
                bases.push(raiz);
            }
        }
    }

    if c_tot > 0 || a_tot > 0 || !ruta_est.exists() {
        if let Ok(bytes) = serde_json::to_vec_pretty(&estado) {
            let _ = sistema::escribir_privado_0600(ruta_est, &bytes);
        }
    }

    let mut registro = recalcular_registro(&bases, &registro_previo);

    for (k, v) in &registro_previo.skills {
        if !bases.iter().any(|b| k.starts_with(&*b.to_string_lossy())) {
            registro.skills.insert(k.clone(), v.clone());
        }
    }
    let registro_escrito = registro != registro_previo || !ruta_reg.exists();
    if registro_escrito {
        if let Ok(bytes) = serde_json::to_vec_pretty(&registro) {
            let _ = sistema::escribir_privado_0600(ruta_reg, &bytes);
        }
    }

    Ok(json!({
        "creadas": c_tot,
        "actualizadas": a_tot,
        "proyecto": proy_sinc,
        "registroActualizado": registro_escrito,
        "skillsRegistradas": registro.skills.len(),
    }))
}

pub fn skills_registro_estado() -> Value {
    let reg: RegistroSkills = fs::read_to_string(ruta_registro_skills()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    json!({
        "ruta": ruta_registro_skills().to_string_lossy(),
        "total": reg.skills.len(),
        "skills": reg.skills.iter().map(|(k, v)| json!({ "ruta": k, "mtimeNs": v.mtime_ns.to_string(), "tamano": v.tamano, "sha256": v.sha256 })).collect::<Vec<_>>(),
        "modoGestorSkill": super::skills_nativas::modo_gestor_skill(),
    })
}

pub fn guardar_skill_universal(
    nombre: &str,
    descripcion: &str,
    cuerpo: &str,
    proveedores: &[String],
    cwd: Option<&str>,
) -> Result<Vec<String>, String> {
    let slug = slug_normalizado(nombre);
    if slug.is_empty() {
        return Err("El nombre sólo puede tener letras, números y guiones.".into());
    }
    if descripcion.trim().is_empty() {
        return Err("La descripción es obligatoria: indica cuándo debe activarse la skill.".into());
    }
    let base = match cwd.filter(|c| !c.trim().is_empty()) {
        Some(c) => PathBuf::from(sistema::raiz_proyecto(c)),
        None => home(),
    };
    let hechos = guardar_skill_universal_en(&base, &slug, descripcion, cuerpo, proveedores)?;
    let _ = sincronizar_skills(cwd);
    Ok(hechos)
}

fn guardar_skill_universal_en(base: &Path, slug: &str, descripcion: &str, cuerpo: &str, proveedores: &[String]) -> Result<Vec<String>, String> {
    let slug = slug.to_owned();
    let sk = parsear_skill_canonica(
        &slug,
        &format!("---\nname: {slug}\ndescription: {}\n---\n\n{}", extras::escalar_yaml_doble(&descripcion.replace('\n', " ")), cuerpo),
    );
    let destinos: Vec<&str> = if proveedores.is_empty() {
        vec!["claude", "codex", "gemini"]
    } else {
        let mut v = Vec::new();
        for p in ["claude", "codex", "gemini"] {
            if proveedores.iter().any(|x| x == p) || proveedores.len() >= 2 {
                v.push(p);
            }
        }

        if v.len() < 3 {
            vec!["claude", "codex", "gemini"]
        } else {
            v
        }
    };
    let dir_con_complementos = ["claude", "codex", "gemini"]
        .iter()
        .map(|p| dir_skills_prov(base, p).join(&slug))
        .find(|d| !es_symlink_ruta(d) && d.is_dir());
    let mut hechos = Vec::new();
    let mut raices_vistas: Vec<PathBuf> = Vec::new();
    for p in destinos {
        let raiz_prov = dir_skills_prov(base, p);
        if let Ok(can_raiz) = fs::canonicalize(&raiz_prov) {
            if raices_vistas.contains(&can_raiz) {
                continue;
            }
            raices_vistas.push(can_raiz);
        }
        let arch = super::skills_nativas::escribir_skill_seguro(base, &raiz_prov, &slug, &tropicalizar_skill(p, &sk))?;
        if let (Some(orig), Some(dir)) = (dir_con_complementos.as_ref(), arch.parent()) {
            copiar_complementos(orig, dir);
        }
        hechos.push(arch.to_string_lossy().into_owned());
    }
    Ok(hechos)
}

pub fn listar_agentes_custom() -> Vec<Value> {
    listar_agentes_disponibles(None)
}

pub fn listar_agentes_disponibles(cwd: Option<&str>) -> Vec<Value> {
    let h = home();
    let mut out = Vec::new();
    let mut vistos = HashSet::new();
    let mut escanear = |base: &Path, ambito: &str| {
        for (prov, rel) in [
            ("claude", ".claude/agents"),
            ("codex", ".agents/agents"),
            ("codex", ".codex/agents"),
            ("gemini", ".gemini/agents"),
        ] {
            let dir = base.join(rel);
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("md") {
                    continue;
                }
                let slug = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if !vistos.insert((ambito.to_owned(), slug.clone())) {
                    continue;
                }
                let txt = fs::read_to_string(&p).unwrap_or_default();
                let (n, d) = extras::frontmatter(&txt);
                out.push(json!({
                    "slug": slug,
                    "nombre": n.unwrap_or_else(|| slug.clone()),
                    "descripcion": d.unwrap_or_default(),
                    "proveedor": prov,
                    "ambito": ambito,
                    "ruta": p.to_string_lossy(),
                }));
            }
        }
    };
    if let Some(c) = cwd.map(Path::new).filter(|p| p.is_dir() && *p != h.as_path()) {
        escanear(c, "proyecto");
    }
    escanear(&h, "global");
    out
}

pub fn sincronizar_agentes_custom() -> usize {
    let h = home();
    let dirs = [h.join(".claude/agents"), h.join(".agents/agents"), h.join(".gemini/agents")];
    let mut mapa = BTreeMap::<String, (i64, String)>::new();
    for d in [h.join(".claude/agents"), h.join(".agents/agents"), h.join(".codex/agents"), h.join(".gemini/agents")] {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            let Ok(txt) = fs::read_to_string(&p) else { continue };
            let nombre = e.file_name().to_string_lossy().into_owned();
            let mt = mtime_ms(&p);
            if mapa.get(&nombre).map(|(m, _)| mt > *m).unwrap_or(true) {
                mapa.insert(nombre, (mt, txt));
            }
        }
    }
    let mut copiados = 0usize;
    for (archivo, (_, txt)) in mapa {
        for dst_dir in &dirs {
            let dst = dst_dir.join(&archivo);
            if fs::read_to_string(&dst).ok().as_deref() != Some(txt.as_str()) {
                if fs::create_dir_all(dst_dir).is_ok() && fs::write(&dst, &txt).is_ok() {
                    copiados += 1;
                }
            }
        }
    }
    copiados
}

pub fn detectar_mcps_todos() -> Vec<Value> {
    let h = home();
    let mut vistos = HashSet::new();
    let mut out = Vec::new();

    for (prov, ruta) in [
        ("claude", h.join(".claude.json")),
        ("gemini", h.join(".gemini/config/mcp_config.json")),
        ("gemini", h.join(".gemini/settings.json")),
        ("cursor", h.join(".cursor/mcp.json")),
        ("cursor", h.join(".cursor/mcp.json.backup")),
        ("vscode", h.join("Library/Application Support/Code/User/mcp.json")),
        ("herdr", h.join(".herdr/mcp.json")),
        ("herdr", h.join(".config/herdr/mcp.json")),
        ("herdr", h.join("Library/Application Support/herdr/mcp.json")),
    ] {
        let Ok(t) = fs::read_to_string(&ruta) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
        let mapa_srv = v["mcpServers"].as_object().or_else(|| v["servers"].as_object());
        if let Some(m) = mapa_srv {
            for (n, s) in m {
                if n == "gestor" || n == "flujo" || n == "ramas" || !vistos.insert(n.clone()) {
                    continue;
                }
                let url = s["url"].as_str().or_else(|| s["serverUrl"].as_str());
                let env_keys: Vec<String> = s["env"]
                    .as_object()
                    .map(|e| e.keys().cloned().collect())
                    .unwrap_or_default();
                let header_keys: Vec<String> = s["headers"]
                    .as_object()
                    .map(|h| h.keys().cloned().collect())
                    .unwrap_or_default();
                out.push(json!({
                    "nombre": n,
                    "proveedor": prov,
                    "command": s["command"],
                    "args": s["args"],
                    "url": url,
                    "envKeys": env_keys,
                    "headerKeys": header_keys,
                }));
            }
        }
    }

    if let Ok(oc_txt) = fs::read_to_string(h.join(".config/opencode/opencode.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&oc_txt) {
            if let Some(m) = v["mcp"].as_object() {
                for (n, s) in m {
                    if s["enabled"].as_bool() == Some(false) || n == "gestor" || n == "flujo" || n == "ramas" || !vistos.insert(n.clone()) {
                        continue;
                    }
                    let (cmd_val, args_val) = if let Some(arr) = s["command"].as_array() {
                        let primero = arr.first().and_then(Value::as_str).map(|x| json!(x)).unwrap_or(Value::Null);
                        let resto: Vec<Value> = arr.iter().skip(1).cloned().collect();
                        (primero, json!(resto))
                    } else {
                        (s["command"].clone(), s["args"].clone())
                    };
                    let env_keys: Vec<String> = s["environment"]
                        .as_object()
                        .or_else(|| s["env"].as_object())
                        .map(|e| e.keys().cloned().collect())
                        .unwrap_or_default();
                    out.push(json!({
                        "nombre": n,
                        "proveedor": "opencode",
                        "command": cmd_val,
                        "args": args_val,
                        "url": s["url"],
                        "envKeys": env_keys,
                    }));
                }
            }
        }
    }

    if let Ok(toml_txt) = fs::read_to_string(h.join(".codex/config.toml")) {
        let mut actual: Option<String> = None;
        let mut cmd: Option<String> = None;
        let mut args: Vec<String> = Vec::new();
        let mut volcar = |nom: Option<String>, c: Option<String>, a: Vec<String>| {
            if let (Some(n), Some(command)) = (nom, c) {
                if n != "gestor" && n != "flujo" && vistos.insert(n.clone()) {
                    out.push(json!({ "nombre": n, "proveedor": "codex", "command": command, "args": a }));
                }
            }
        };
        for l in toml_txt.lines() {
            let l = l.trim();
            if l.starts_with('[') && l.ends_with(']') {
                volcar(actual.take(), cmd.take(), std::mem::take(&mut args));
                let sec = &l[1..l.len() - 1];
                if let Some(n) = sec.strip_prefix("mcp_servers.") {
                    actual = Some(n.trim_matches('"').to_owned());
                }
                continue;
            }
            if actual.is_some() {
                if let Some(v) = l.strip_prefix("command") {
                    cmd = Some(v.trim_start_matches([' ', '=']).trim_matches('"').trim_matches('\'').to_owned());
                } else if let Some(v) = l.strip_prefix("args") {
                    let dentro = v.trim_start_matches([' ', '=']).trim_start_matches('[').trim_end_matches(']');
                    args = dentro
                        .split(',')
                        .map(|x| x.trim().trim_matches('"').trim_matches('\'').to_owned())
                        .filter(|x| !x.is_empty())
                        .collect();
                }
            }
        }
        volcar(actual, cmd, args);
    }
    out
}

pub(super) fn limpiar_pedido_agy(crudo: &str) -> String {
    let mut s = crudo.trim();
    if let Some(i) = s.find("<USER_REQUEST>") {
        s = &s[i + "<USER_REQUEST>".len()..];
    }
    if let Some(j) = s.find("</USER_REQUEST>") {
        s = &s[..j];
    }
    let mut limpio = s.trim().to_owned();

    while let Some(i) = limpio.find("<indeev_code_harness>") {
        if let Some(rel_fin) = limpio[i..].find("</indeev_code_harness>") {
            let fin = i + rel_fin + "</indeev_code_harness>".len();
            let mut nuevo = String::with_capacity(limpio.len());
            nuevo.push_str(limpio[..i].trim_end());
            let cola = limpio[fin..].trim_start();
            if !nuevo.is_empty() && !cola.is_empty() {
                nuevo.push_str("\n\n");
            }
            nuevo.push_str(cola);
            limpio = nuevo;
        } else {
            break;
        }
    }

    for (abre, cierra) in [
        ("<ADDITIONAL_METADATA>", "</ADDITIONAL_METADATA>"),
        ("<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>"),
        ("<SYSTEM_MESSAGE>", "</SYSTEM_MESSAGE>"),
        ("<CONTEXT_SUMMARY>", "</CONTEXT_SUMMARY>"),
    ] {
        while let Some(i) = limpio.find(abre) {
            if let Some(rel_fin) = limpio[i..].find(cierra) {
                let fin = i + rel_fin + cierra.len();
                let antes = limpio[..i].trim_end();
                let despues = limpio[fin..].trim_start();
                limpio = match (antes.is_empty(), despues.is_empty()) {
                    (true, _) => despues.to_owned(),
                    (_, true) => antes.to_owned(),
                    _ => format!("{antes}\n\n{despues}"),
                };
            } else {
                break;
            }
        }
    }

    let trim_l = limpio.trim_start();
    if trim_l.starts_with("[Coordinación de ramas") {
        let mut lineas = trim_l.lines().peekable();
        let _ = lineas.next();
        while let Some(l) = lineas.peek() {
            let lt = l.trim();
            if lt.starts_with("- ") || lt.is_empty() {
                let _ = lineas.next();
            } else {
                break;
            }
        }
        limpio = lineas.collect::<Vec<_>>().join("\n");
    }

    let s2 = limpio.trim();

    if s2.starts_with("[Contexto:") {
        if let Some(pos) = s2.rfind("\n---\n") {
            let cola = s2[pos + 5..].trim();
            if !cola.is_empty() {
                return cola.to_owned();
            }
        }
    }
    s2.to_owned()
}

fn extraer_cwd_agy(lineas: &[Value]) -> Option<String> {
    for o in lineas {
        let s = o.to_string();
        for clave in ["Active Workspaces:\\n- ", "Command Working Directory: "] {
            if let Some(i) = s.find(clave) {
                let resto = &s[i + clave.len()..];
                let fin = resto.find(['\\', '"', '\n']).unwrap_or(resto.len());
                let ruta = resto[..fin].trim();
                if ruta.starts_with('/') && Path::new(ruta).exists() {
                    return Some(ruta.to_owned());
                }
            }
        }

        if let Some(args) = o.get("tool_call").and_then(|t| t.get("args")) {
            for k in ["Path", "Cwd"] {
                if let Some(p) = args.get(k).and_then(Value::as_str) {
                    if p.starts_with('/') && !p.contains("/.gemini/") && !p.starts_with("/tmp") && !p.starts_with("/private/tmp") {
                        let base = Path::new(p).parent().unwrap_or_else(|| Path::new(p));
                        if base.exists() {
                            return Some(sistema::raiz_proyecto(&base.to_string_lossy()));
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn es_ruta_temporal(ruta: &str) -> bool {
    let r = ruta.trim();
    r.is_empty()
        || r.starts_with("/tmp")
        || r.starts_with("/private/tmp")
        || r.starts_with("/var/folders")
        || r.starts_with("/private/var/folders")
        || r.contains("/.indeev-code/tmp")
        || r.contains("/.indeev-code/onboarding-sandbox")
        || r.contains("/Library/Caches/")
        || r.contains("/.cache/")
}

fn decodificar_file_uri(uri: &str) -> Option<String> {
    let raw = uri.trim().strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(raw.len());
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    bytes.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(b[i]);
        i += 1;
    }
    String::from_utf8(bytes).ok()
}

pub fn escanear_chats_opencode() -> Vec<(String, Value, Vec<Value>)> {
    let db = home().join(".local/share/opencode/opencode.db");
    let sqlite = Path::new("/usr/bin/sqlite3");
    if !db.is_file() || !sqlite.is_file() {
        return Vec::new();
    }
    let db_str = db.to_string_lossy().into_owned();
    let q_ses = "SELECT id, directory, title, time_created, time_updated, model FROM session WHERE parent_id IS NULL AND time_archived IS NULL ORDER BY time_updated DESC LIMIT 120;";
    let Some((true, ses_json)) = ejecutar_rapido(sqlite, &["-readonly", "-json", &db_str, q_ses], None, &[], 6) else {
        return Vec::new();
    };
    let Ok(sesiones) = serde_json::from_str::<Vec<Value>>(&ses_json) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for s in sesiones {
        let Some(sid) = s["id"].as_str().filter(|x| !x.is_empty()) else { continue };
        if !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            continue;
        }
        let dir = s["directory"].as_str().unwrap_or("").trim();
        if dir.is_empty() || es_ruta_temporal(dir) || !Path::new(dir).is_dir() {
            continue;
        }
        let q_parts = format!(
            "SELECT m.id as mid, m.data as mdata, p.data as pdata, m.time_created as ts \
             FROM message m LEFT JOIN part p ON p.message_id = m.id \
             WHERE m.session_id = '{sid}' ORDER BY m.time_created ASC, p.time_created ASC LIMIT 800;"
        );
        let Some((true, parts_txt)) = ejecutar_rapido(sqlite, &["-readonly", "-json", &db_str, &q_parts], None, &[], 5) else {
            continue;
        };
        let Ok(filas) = serde_json::from_str::<Vec<Value>>(&parts_txt) else { continue };
        if filas.is_empty() {
            continue;
        }
        let mut diario = Vec::new();
        let mut actual_mid = String::new();
        let mut rol_actual = String::new();
        let mut acum_txt = String::new();
        let mut ts_actual = s["time_updated"].as_i64().unwrap_or(0);
        let mut prov_msg = "claude".to_owned();
        let mut mod_msg: Option<String> = None;

        let volcar_msg = |diario: &mut Vec<Value>, rol: &str, txt: &mut String, prov: &str, modelo: &Option<String>, ts: i64| {
            let t = txt.trim();
            if t.is_empty() {
                txt.clear();
                return;
            }
            if rol == "user" {
                diario.push(json!({ "rol": "usuario", "texto": t, "ts": ts }));
            } else if rol == "assistant" {
                diario.push(json!({ "rol": "asistente", "prov": prov, "modelo": modelo, "texto": t, "ts": ts }));
            }
            txt.clear();
        };

        for f in filas {
            let mid = f["mid"].as_str().unwrap_or("");
            if mid != actual_mid {
                volcar_msg(&mut diario, &rol_actual, &mut acum_txt, &prov_msg, &mod_msg, ts_actual);
                actual_mid = mid.to_owned();
                let md: Value = f["mdata"].as_str().and_then(|x| serde_json::from_str(x).ok()).unwrap_or(Value::Null);
                rol_actual = md["role"].as_str().unwrap_or("").to_owned();
                ts_actual = f["ts"].as_i64().unwrap_or(ts_actual);
                let pid = md["providerID"].as_str().or_else(|| md["model"]["providerID"].as_str()).unwrap_or("");
                prov_msg = if pid.contains("openai") || pid.contains("codex") {
                    "codex".into()
                } else if pid.contains("google") || pid.contains("gemini") {
                    "gemini".into()
                } else {
                    "claude".into()
                };
                mod_msg = md["modelID"]
                    .as_str()
                    .or_else(|| md["model"]["modelID"].as_str())
                    .map(str::to_owned);
            }
            if let Some(pd_str) = f["pdata"].as_str() {
                if let Ok(pd) = serde_json::from_str::<Value>(pd_str) {
                    match pd["type"].as_str().unwrap_or("") {
                        "text" => {
                            if let Some(t) = pd["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                if !acum_txt.is_empty() {
                                    acum_txt.push_str("\n\n");
                                }
                                acum_txt.push_str(t.trim());
                            }
                        }
                        "tool" | "tool-invocation" => {
                            let nom = pd["tool"].as_str().or_else(|| pd["toolName"].as_str()).unwrap_or("tool");
                            diario.push(json!({
                                "rol": "herramienta",
                                "prov": prov_msg,
                                "nombre": nom,
                                "entrada": pd.get("state").and_then(|st| st.get("input")).cloned().unwrap_or_else(|| json!({})),
                                "resultado": "",
                                "error": false,
                                "ts": ts_actual,
                            }));
                        }
                        _ => {}
                    }
                }
            }
        }
        volcar_msg(&mut diario, &rol_actual, &mut acum_txt, &prov_msg, &mod_msg, ts_actual);
        if diario.is_empty() {
            continue;
        }
        let tit = s["title"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| {
                diario
                    .iter()
                    .find(|m| m["rol"] == "usuario")
                    .and_then(|m| m["texto"].as_str())
                    .map(|t| t.lines().next().unwrap_or("Sesión OpenCode").chars().take(85).collect())
            })
            .unwrap_or_else(|| "Sesión OpenCode".into());
        let id_conv = format!("oc-{sid}");
        let creado = s["time_created"].as_i64().unwrap_or(ts_actual);
        let modif = s["time_updated"].as_i64().unwrap_or(creado);
        let meta = json!({
            "id": id_conv,
            "cwd": dir,
            "titulo": tit,
            "activo": prov_msg,
            "origenHarness": "opencode",
            "creado": creado,
            "modificado": modif,
            "sesiones": {},
            "tramos": [{ "prov": prov_msg, "ts": modif }],
            "modelos": mod_msg.as_ref().map(|m| json!({ &prov_msg: m })).unwrap_or_else(|| json!({})),
        });
        out.push((id_conv, meta, diario));
    }
    out
}

pub fn escanear_chats_vscode() -> Vec<(String, Value, Vec<Value>)> {
    let ws_root = home().join("Library/Application Support/Code/User/workspaceStorage");
    let Ok(rd) = fs::read_dir(&ws_root) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let ws_dir = e.path();
        let Ok(wj_txt) = fs::read_to_string(ws_dir.join("workspace.json")) else { continue };
        let Ok(wj) = serde_json::from_str::<Value>(&wj_txt) else { continue };
        let Some(uri) = wj["folder"].as_str() else { continue };
        let Some(cwd) = decodificar_file_uri(uri) else { continue };
        if es_ruta_temporal(&cwd) || !Path::new(&cwd).is_dir() {
            continue;
        }
        let cs_dir = ws_dir.join("chatSessions");
        let Ok(cs_rd) = fs::read_dir(&cs_dir) else { continue };
        for cf in cs_rd.flatten() {
            let p = cf.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let Ok(txt) = fs::read_to_string(&p) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&txt) else { continue };
            let Some(reqs) = v["requests"].as_array().filter(|a| !a.is_empty()) else { continue };
            let sid = v["sessionId"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_default();
            if sid.is_empty() {
                continue;
            }
            let mut diario = Vec::new();
            let creado = v["creationDate"].as_i64().unwrap_or_else(|| mtime_ms(&p));
            let mut modif = v["lastMessageDate"].as_i64().unwrap_or(creado);
            for r in reqs {
                let ts = r["timestamp"].as_i64().unwrap_or(modif);
                if ts > modif {
                    modif = ts;
                }
                let u_txt = r["message"]["text"].as_str().unwrap_or("").trim();
                if !u_txt.is_empty() {
                    diario.push(json!({ "rol": "usuario", "texto": u_txt, "ts": ts }));
                }
                if let Some(arr) = r["response"].as_array() {
                    let mut partes = Vec::new();
                    for item in arr {
                        if let Some(val) = item["value"].as_str() {
                            if !val.trim().is_empty() {
                                partes.push(val.trim());
                            }
                        } else if let Some(val) = item["content"]["value"].as_str() {
                            if !val.trim().is_empty() {
                                partes.push(val.trim());
                            }
                        }
                    }
                    let resp_txt = partes.join("\n\n");
                    if !resp_txt.is_empty() {
                        diario.push(json!({ "rol": "asistente", "prov": "codex", "texto": resp_txt, "ts": ts }));
                    }
                }
            }
            if diario.is_empty() {
                continue;
            }
            let tit = v["customTitle"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    diario
                        .iter()
                        .find(|m| m["rol"] == "usuario")
                        .and_then(|m| m["texto"].as_str())
                        .map(|t| t.lines().next().unwrap_or("Chat VS Code").chars().take(85).collect())
                })
                .unwrap_or_else(|| "Chat VS Code".into());
            let id_conv = format!("vsc-{sid}");
            let meta = json!({
                "id": id_conv,
                "cwd": cwd,
                "titulo": tit,
                "activo": "codex",
                "origenHarness": "vscode",
                "creado": creado,
                "modificado": modif,
                "sesiones": {},
                "tramos": [{ "prov": "codex", "ts": modif }],
                "modelos": {},
            });
            out.push((id_conv, meta, diario));
        }
    }
    out
}

pub fn escanear_ecosistema_externo(raiz_hint: Option<&str>) -> Value {
    let h = home();
    let mut cursor_proyectos = Vec::new();
    let mut cursor_chats = 0usize;
    if let Ok(rd) = fs::read_dir(h.join(".cursor/projects")) {
        for e in rd.flatten() {
            let nom = e.file_name().to_string_lossy().into_owned();
            if nom.starts_with("var-folders-") || nom.starts_with("tmp-") || nom.starts_with("private-tmp") {
                continue;
            }
            let candidato = format!("/{}", nom.replace('-', "/"));
            if Path::new(&candidato).is_dir() {
                cursor_proyectos.push(candidato);
            } else if nom.starts_with("Users-") {
                cursor_proyectos.push(nom);
            }
            if let Ok(tr) = fs::read_dir(e.path().join("agent-transcripts")) {
                cursor_chats += tr.flatten().count();
            }
        }
    }
    let cursor_planes = fs::read_dir(h.join(".cursor/plans")).map(|r| r.flatten().count()).unwrap_or(0);
    let cursor_instalado = h.join(".cursor").is_dir() || Path::new("/Applications/Cursor.app").exists();

    let rutas_herdr = [
        h.join(".herdr"),
        h.join(".config/herdr"),
        h.join("Library/Application Support/herdr"),
        h.join("Library/Application Support/Herdr"),
        h.join("Library/Application Support/dev.herdr.app"),
    ];
    let herdr_instalado = rutas_herdr.iter().any(|p| p.exists()) || Path::new("/Applications/Herdr.app").exists();
    let herdr_sesiones: usize = rutas_herdr.iter().filter(|p| p.is_dir()).map(|p| contar_jsonl_recursivo(p)).sum();

    let mut lovable_proyectos = Vec::new();
    let mut bases_busqueda = vec![h.join("Documents"), h.join("Documents/proyectos")];
    if let Some(rh) = raiz_hint.filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(sistema::normalizar_ruta(rh));
        if p.is_dir() && !bases_busqueda.contains(&p) {
            bases_busqueda.push(p);
        }
    }
    for b in bases_busqueda {
        let Ok(rd) = fs::read_dir(&b) else { continue };
        for e in rd.flatten().take(120) {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let es_lovable = p.join(".lovable").exists()
                || fs::read_to_string(p.join("package.json"))
                    .map(|t| t.contains("lovable-tagger") || t.contains("\"lovable\""))
                    .unwrap_or(false);
            if es_lovable {
                let rp = p.to_string_lossy().into_owned();
                if !lovable_proyectos.contains(&rp) {
                    lovable_proyectos.push(rp);
                }
            }
        }
    }
    let lovable_instalado = h.join(".lovable").exists() || h.join(".config/lovable").exists() || !lovable_proyectos.is_empty();

    json!({
        "cursor": {
            "detectado": cursor_instalado,
            "proyectos": cursor_proyectos.len(),
            "chats": cursor_chats,
            "planes": cursor_planes,
        },
        "herdr": {
            "detectado": herdr_instalado,
            "sesiones": herdr_sesiones,
        },
        "lovable": {
            "detectado": lovable_instalado,
            "proyectos": lovable_proyectos,
        },
    })
}

#[cfg(target_os = "macos")]
mod mac_ae {
    use std::ffi::c_void;

    #[repr(C)]
    struct AEDesc {
        descriptor_type: u32,
        data_handle: *mut c_void,
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AECreateDesc(type_code: u32, data_ptr: *const c_void, data_size: isize, result: *mut AEDesc) -> i16;
        fn AEDisposeDesc(the_ae_desc: *mut AEDesc) -> i16;
        fn AEDeterminePermissionToAutomateTarget(
            target: *const AEDesc,
            the_ae_event_class: u32,
            the_ae_event_id: u32,
            ask_user_if_needed: u8,
        ) -> i32;
    }

    pub fn estado_automatizacion_bundle(bundle_id: &str, solicitar: bool) -> i32 {
        unsafe {
            let type_bundle_id = u32::from_be_bytes(*b"bund");
            let type_wildcard = u32::from_be_bytes(*b"****");
            let mut desc = AEDesc {
                descriptor_type: 0,
                data_handle: std::ptr::null_mut(),
            };
            let bytes = bundle_id.as_bytes();
            let cr = AECreateDesc(
                type_bundle_id,
                bytes.as_ptr() as *const c_void,
                bytes.len() as isize,
                &mut desc,
            );
            if cr != 0 {
                return cr as i32;
            }
            let st = AEDeterminePermissionToAutomateTarget(
                &desc,
                type_wildcard,
                type_wildcard,
                if solicitar { 1 } else { 0 },
            );
            let _ = AEDisposeDesc(&mut desc);
            st
        }
    }

    pub fn verificar_o_solicitar_bundle(bundle_id: &str, solicitar: bool) -> i32 {
        if !solicitar {
            return estado_automatizacion_bundle(bundle_id, false);
        }
        let mut st = estado_automatizacion_bundle(bundle_id, false);
        if st == -600 {
            let _ = std::process::Command::new("/usr/bin/open")
                .args(["-g", "-j", "-b", bundle_id])
                .status();
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(120));
                st = estado_automatizacion_bundle(bundle_id, false);
                if st != -600 {
                    break;
                }
            }
        }
        if st == 0 || st == -1743 {
            return st;
        }
        st = estado_automatizacion_bundle(bundle_id, true);
        if st == -1744 {
            let expr = format!("tell application id \"{bundle_id}\" to get name");
            if let Ok(out) = std::process::Command::new("/usr/bin/osascript")
                .args(["-e", &expr])
                .output()
            {
                if out.status.success() {
                    return 0;
                }
                let err = String::from_utf8_lossy(&out.stderr);
                if err.contains("-1743") || err.contains("Not authorized") {
                    return -1743;
                }
            }
            st = estado_automatizacion_bundle(bundle_id, false);
        }
        st
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct CachePermisosMac {
    firma: String,
    carpetas_verificadas: bool,
    doc_ok: bool,
    esc_ok: bool,
    des_ok: bool,
    gestion_apps_verificada: bool,
    gestion_apps_ok: bool,
    gestion_apps_denegada: bool,
    llavero_verificado: bool,
    llavero_ok: bool,
    auto_finder_ok: bool,
    auto_terminal_ok: bool,
    auto_iterm_ok: bool,
}

fn ruta_cache_permisos_mac() -> PathBuf {
    sistema::soporte().join("permisos_mac.json")
}

fn leer_cache_permisos_mac(firma_actual: &str) -> CachePermisosMac {
    let p = ruta_cache_permisos_mac();
    let Ok(raw) = fs::read_to_string(p) else {
        return CachePermisosMac {
            firma: firma_actual.to_owned(),
            ..Default::default()
        };
    };
    let Ok(c) = serde_json::from_str::<CachePermisosMac>(&raw) else {
        return CachePermisosMac {
            firma: firma_actual.to_owned(),
            ..Default::default()
        };
    };
    if c.firma != firma_actual {
        return CachePermisosMac {
            firma: firma_actual.to_owned(),
            ..Default::default()
        };
    }
    c
}

fn guardar_cache_permisos_mac(c: &CachePermisosMac) {
    if let Ok(bytes) = serde_json::to_vec_pretty(c) {
        let _ = sistema::escribir_privado_0600(&ruta_cache_permisos_mac(), &bytes);
    }
}

fn firma_identidad_binario() -> (String, bool, String) {
    static FIRMA_CACHE: std::sync::OnceLock<(String, bool, String)> = std::sync::OnceLock::new();
    FIRMA_CACHE
        .get_or_init(|| {
            let Ok(exe) = std::env::current_exe() else {
                return ("desconocida".into(), false, "Sin ejecutable".into());
            };
            let Ok(out) = std::process::Command::new("/usr/bin/codesign")
                .args(["-dvvv", "-r-"])
                .arg(&exe)
                .output()
            else {
                return ("desconocida".into(), false, "codesign no disponible".into());
            };
            let combinado = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let autoridad = combinado
                .lines()
                .find_map(|l| l.strip_prefix("Authority="))
                .unwrap_or("")
                .trim()
                .to_owned();
            if let Some(pos) = combinado.find("certificate leaf = H\"") {
                let resto = &combinado[pos + "certificate leaf = H\"".len()..];
                if let Some(end) = resto.find('"') {
                    let hash = &resto[..end];
                    let det = if autoridad.is_empty() {
                        format!("Certificado ({})", &hash[..hash.len().min(12)])
                    } else {
                        format!("{autoridad} ({})", &hash[..hash.len().min(12)])
                    };
                    return (format!("cert:{hash}"), true, det);
                }
            }
            if let Some(pos) = combinado.find("CDHash=") {
                let resto = &combinado[pos + "CDHash=".len()..];
                let hash = resto.lines().next().unwrap_or("").trim();
                if !hash.is_empty() {
                    return (
                        format!("adhoc:{hash}"),
                        false,
                        format!("Ad-hoc temporal ({})", &hash[..hash.len().min(12)]),
                    );
                }
            }
            ("adhoc:local".into(), false, "Firma local".into())
        })
        .clone()
}

pub fn permisos_abrir_ajustes(seccion: &str) -> Result<(), String> {
    let url = match seccion.trim() {
        "microfono" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        "carpetas" => "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders",
        "gestion_apps" => "x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles",
        "automatizacion" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation",
        "notificaciones" => "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
        "segundo_plano" => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        "biometria" => "x-apple.systempreferences:com.apple.Touch-ID-Settings.extension",
        _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
    };
    std::process::Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn permisos_sistema_verificar(solicitar: bool) -> Value {
    permisos_sistema_verificar_ext(solicitar, None)
}

pub fn permisos_sistema_verificar_ext(solicitar: bool, solo: Option<&str>) -> Value {
    let h = home();

    let plist_efimero = h.join("Library/LaunchAgents/com.indeev.code.oneshot-restart.plist");
    if plist_efimero.exists() {
        let _ = fs::remove_file(&plist_efimero);
    }

    let (firma_id, firma_estable, firma_detalle) = firma_identidad_binario();
    let mut cache = leer_cache_permisos_mac(&firma_id);
    let mut cache_cambio = false;
    let pedir = |clave: &str| -> bool {
        solicitar && solo.map(|s| s.is_empty() || s == "todos" || s == clave).unwrap_or(true)
    };

    let evaluar_carpeta = |sub: &str, ya_verif: bool, prev_ok: bool, pedir_ahora: bool| -> (Value, bool, &'static str) {
        let p = h.join(sub);
        if !p.exists() {
            return (json!({ "existe": false, "acceso": true, "estado": "authorized", "ruta": p.to_string_lossy() }), true, "authorized");
        }
        if pedir_ahora || (ya_verif && prev_ok) {
            match fs::read_dir(&p) {
                Ok(mut rd) => {
                    let _ = rd.next();
                    (json!({ "existe": true, "acceso": true, "estado": "authorized", "ruta": p.to_string_lossy() }), true, "authorized")
                }
                Err(_) => (json!({ "existe": true, "acceso": false, "estado": "denied", "ruta": p.to_string_lossy() }), false, "denied"),
            }
        } else if ya_verif && !prev_ok {
            (json!({ "existe": true, "acceso": false, "estado": "denied", "ruta": p.to_string_lossy() }), false, "denied")
        } else {
            (json!({ "existe": true, "acceso": false, "estado": "not_determined", "ruta": p.to_string_lossy() }), false, "not_determined")
        }
    };

    let pedir_carp = pedir("carpetas");
    let (documentos, doc_ok, est_doc) = evaluar_carpeta("Documents", cache.carpetas_verificadas, cache.doc_ok, pedir_carp);
    let (escritorio, esc_ok, est_esc) = evaluar_carpeta("Desktop", cache.carpetas_verificadas, cache.esc_ok, pedir_carp);
    let (descargas, des_ok, est_des) = evaluar_carpeta("Downloads", cache.carpetas_verificadas, cache.des_ok, pedir_carp);
    if pedir_carp || cache.carpetas_verificadas {
        if !cache.carpetas_verificadas || cache.doc_ok != doc_ok || cache.esc_ok != esc_ok || cache.des_ok != des_ok {
            cache.carpetas_verificadas = true;
            cache.doc_ok = doc_ok;
            cache.esc_ok = esc_ok;
            cache.des_ok = des_ok;
            cache_cambio = true;
        }
    }
    let carpetas_ok = doc_ok && esc_ok && des_ok;
    let carpetas_denegadas = [est_doc, est_esc, est_des].contains(&"denied");
    let carpetas_estado = if carpetas_ok {
        "authorized"
    } else if carpetas_denegadas {
        "denied"
    } else {
        "not_determined"
    };

    let app_bundle_res = Path::new("/Applications/indeev-code.app/Contents/Resources");
    let corre_en_bundle = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
        .unwrap_or(false);
    let pedir_apps = pedir("gestion_apps");
    let (gestion_apps_ok, gestion_apps_estado) = if !app_bundle_res.is_dir() || !corre_en_bundle {
        (true, "authorized")
    } else if pedir_apps {
        let probe = app_bundle_res.join(".indeev_perm_probe");
        match fs::write(&probe, b"ok") {
            Ok(()) => {
                let _ = fs::remove_file(&probe);
                cache.gestion_apps_verificada = true;
                cache.gestion_apps_ok = true;
                cache.gestion_apps_denegada = false;
                cache_cambio = true;
                (true, "authorized")
            }
            Err(_) => {
                cache.gestion_apps_verificada = true;
                cache.gestion_apps_ok = false;
                cache.gestion_apps_denegada = true;
                cache_cambio = true;
                (false, "denied")
            }
        }
    } else if cache.gestion_apps_verificada {
        if cache.gestion_apps_ok {
            (true, "authorized")
        } else if cache.gestion_apps_denegada {
            (false, "denied")
        } else {
            (false, "not_determined")
        }
    } else {
        (false, "not_determined")
    };

    let pedir_auto = pedir("automatizacion");
    let info_term = super::iterm::detectar();
    let term_activa = info_term["predeterminada"]
        .as_str()
        .unwrap_or("terminal")
        .to_owned();
    let iterm_instalado = Path::new("/Applications/iTerm.app").exists()
        || h.join("Applications/iTerm.app").exists();
    let requiere_iterm_ae = term_activa == "iterm" && iterm_instalado;
    let requiere_terminal_ae = term_activa == "terminal";
    let (auto_titulo, auto_desc) = if requiere_iterm_ae {
        (
            "Automatización (Finder e iTerm2)".to_owned(),
            "Controlar Finder, iTerm2 y selectores nativos sin interrupciones.".to_owned(),
        )
    } else if requiere_terminal_ae {
        (
            "Automatización (Finder y Terminal)".to_owned(),
            "Controlar Finder, Terminal y selectores nativos sin interrupciones.".to_owned(),
        )
    } else {
        (
            "Automatización (Finder)".to_owned(),
            format!("Controlar Finder y selectores nativos sin interrupciones (terminal activa: {term_activa})."),
        )
    };
    #[cfg(target_os = "macos")]
    let (auto_ok, auto_estado, auto_det) = {
        if !corre_en_bundle {
            (true, "authorized", json!({ "finder": 0, "terminal_activa": term_activa }))
        } else {
            let st_finder = mac_ae::verificar_o_solicitar_bundle("com.apple.Finder", pedir_auto);
            let st_term = if requiere_terminal_ae {
                mac_ae::verificar_o_solicitar_bundle("com.apple.Terminal", pedir_auto)
            } else {
                0
            };
            let st_iterm = if requiere_iterm_ae {
                mac_ae::verificar_o_solicitar_bundle("com.googlecode.iterm2", pedir_auto)
            } else {
                0
            };

            let finder_ok = st_finder == 0 || (st_finder == -600 && cache.auto_finder_ok);
            let term_ok = !requiere_terminal_ae || st_term == 0 || (st_term == -600 && cache.auto_terminal_ok);
            let iterm_ok = !requiere_iterm_ae || st_iterm == 0 || (st_iterm == -600 && cache.auto_iterm_ok);

            if st_finder == 0 && !cache.auto_finder_ok {
                cache.auto_finder_ok = true;
                cache_cambio = true;
            }
            if requiere_terminal_ae && st_term == 0 && !cache.auto_terminal_ok {
                cache.auto_terminal_ok = true;
                cache_cambio = true;
            }
            if requiere_iterm_ae && st_iterm == 0 && !cache.auto_iterm_ok {
                cache.auto_iterm_ok = true;
                cache_cambio = true;
            }

            let algun_denegado = st_finder == -1743
                || (requiere_terminal_ae && st_term == -1743)
                || (requiere_iterm_ae && st_iterm == -1743);
            let ok_total = finder_ok && term_ok && iterm_ok && !algun_denegado;
            let est = if ok_total {
                "authorized"
            } else if algun_denegado {
                "denied"
            } else {
                "not_determined"
            };
            (
                ok_total,
                est,
                json!({
                    "terminal_activa": term_activa,
                    "finder": st_finder,
                    "terminal": if requiere_terminal_ae { Value::from(st_term) } else { Value::Null },
                    "iterm": if requiere_iterm_ae { Value::from(st_iterm) } else { Value::Null },
                }),
            )
        }
    };
    #[cfg(not(target_os = "macos"))]
    let (auto_ok, auto_estado, auto_det) = (true, "authorized", json!({}));

    let notif = super::notificaciones::estado(pedir("notificaciones"));
    let notif_ok = notif["concedido"].as_bool().unwrap_or(false) || !corre_en_bundle;
    let notif_estado = if notif_ok {
        "authorized"
    } else {
        notif["estado"].as_str().unwrap_or("not_determined")
    };

    let pedir_bg = pedir("segundo_plano");
    let daemon_vivo = if pedir_bg {
        let _ = super::daemon::asegurar_daemon_activo();
        super::daemon::ruta_socket_daemon().exists() || !corre_en_bundle
    } else {
        super::daemon::ruta_socket_daemon().exists() || !corre_en_bundle
    };
    let llavero_ok = if pedir_bg {
        let ok_w = extras::secreto_guardar("sistema:permiso_canario", "ok").is_ok();
        let _ = extras::secreto_borrar("sistema:permiso_canario");
        cache.llavero_verificado = true;
        cache.llavero_ok = ok_w;
        cache_cambio = true;
        ok_w
    } else if cache.llavero_verificado {
        cache.llavero_ok
    } else if !corre_en_bundle {
        true
    } else {
        false
    };
    let segundo_plano_ok = daemon_vivo && llavero_ok;
    let segundo_plano_estado = if segundo_plano_ok {
        "authorized"
    } else if cache.llavero_verificado && !cache.llavero_ok {
        "denied"
    } else {
        "not_determined"
    };

    let red_local = std::net::TcpListener::bind("127.0.0.1:0").is_ok();
    let red_internet = if solicitar {
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([1, 1, 1, 1], 443)),
            Duration::from_millis(1200),
        )
        .is_ok()
    } else {
        true
    };
    let bio = super::auth::biometria_disponible();
    let red_bio_ok = red_local;

    if cache_cambio {
        guardar_cache_permisos_mac(&cache);
    }

    let items = vec![
        json!({
            "id": "carpetas",
            "titulo": "Carpetas de proyectos",
            "descripcion": "Acceso a Documentos, Escritorio y Descargas para leer repositorios, editar código e importar respaldos.",
            "concedido": carpetas_ok,
            "estado": carpetas_estado,
            "critico": true,
            "seccion_ajustes": "carpetas",
        }),
        json!({
            "id": "gestion_apps",
            "titulo": "Gestión de aplicaciones",
            "descripcion": "Permite actualizar indeev-code en /Applications e instalar utilidades sin bloqueos del sistema.",
            "concedido": gestion_apps_ok,
            "estado": gestion_apps_estado,
            "critico": true,
            "seccion_ajustes": "gestion_apps",
        }),
        json!({
            "id": "automatizacion",
            "titulo": auto_titulo,
            "descripcion": auto_desc,
            "concedido": auto_ok,
            "estado": auto_estado,
            "critico": true,
            "seccion_ajustes": "automatizacion",
        }),
        json!({
            "id": "notificaciones",
            "titulo": "Notificaciones nativas",
            "descripcion": "Avisos con banner y sonido cuando un agente o flujo termina o espera tu autorización.",
            "concedido": notif_ok,
            "estado": notif_estado,
            "critico": true,
            "seccion_ajustes": "notificaciones",
        }),
        json!({
            "id": "segundo_plano",
            "titulo": "Segundo plano y Llavero",
            "descripcion": "Mantiene vivo el motor indeev-coded al cerrar la ventana y custodia tokens cifrados en Keychain.",
            "concedido": segundo_plano_ok,
            "estado": segundo_plano_estado,
            "critico": true,
            "seccion_ajustes": "segundo_plano",
        }),
        json!({
            "id": "red_y_biometria",
            "titulo": "Puente local MCP y Touch ID",
            "descripcion": format!("Canal loopback 127.0.0.1 activo · {}.", if bio.touch_id_disponible { "Sensor Touch ID listo" } else { "Biometría opcional" }),
            "concedido": red_bio_ok,
            "estado": if red_bio_ok { "authorized" } else { "denied" },
            "critico": false,
            "seccion_ajustes": "biometria",
        }),
    ];

    let mut faltantes: Vec<String> = Vec::new();
    let mut denegados: Vec<String> = Vec::new();
    let mut total_concedidos = 0usize;
    for it in &items {
        let id = it["id"].as_str().unwrap_or("");
        if it["concedido"].as_bool().unwrap_or(false) {
            total_concedidos += 1;
        } else {
            faltantes.push(id.to_owned());
            if it["estado"].as_str() == Some("denied") {
                denegados.push(id.to_owned());
            }
        }
    }

    json!({
        "firma": {
            "id": firma_id,
            "estable": firma_estable,
            "detalle": firma_detalle,
        },
        "todos_listos": faltantes.is_empty(),
        "total_requeridos": items.len(),
        "total_concedidos": total_concedidos,
        "faltantes": faltantes,
        "denegados": denegados,
        "items": items,
        "carpetas": {
            "documentos": documentos,
            "escritorio": escritorio,
            "descargas": descargas,
            "ok": carpetas_ok,
            "estado": carpetas_estado,
        },
        "gestion_apps": {
            "ok": gestion_apps_ok,
            "estado": gestion_apps_estado,
        },
        "automatizacion": {
            "ok": auto_ok,
            "estado": auto_estado,
            "detalle": auto_det,
        },
        "notificaciones": notif,
        "segundo_plano": {
            "ok": segundo_plano_ok,
            "daemon_vivo": daemon_vivo,
            "llavero_ok": llavero_ok,
            "estado": segundo_plano_estado,
        },
        "red": {
            "local": red_local,
            "internet": red_internet,
            "ok": red_local,
        },
        "llavero": { "ok": llavero_ok },
        "biometria": {
            "disponible": bio.touch_id_disponible,
            "detalle": bio.detalle,
        },
    })
}

pub fn inventario_espacio_trabajo(raiz_hint: Option<&str>) -> Value {
    let h = home();
    let mut mapa: BTreeMap<String, (usize, i64, HashSet<String>)> = BTreeMap::new();
    let registrar = |m: &mut BTreeMap<String, (usize, i64, HashSet<String>)>, cwd: &str, mt: i64, fuente: &str| {
        if es_ruta_temporal(cwd) || !Path::new(cwd).is_dir() {
            return;
        }
        let raiz = sistema::raiz_proyecto(cwd);
        if es_ruta_temporal(&raiz) || raiz == h.to_string_lossy() {
            return;
        }
        let ent = m.entry(raiz).or_insert_with(|| (0, 0, HashSet::new()));
        ent.0 += 1;
        if mt > ent.1 {
            ent.1 = mt;
        }
        ent.2.insert(fuente.to_owned());
    };

    let convs = extras::conversaciones_leer();
    if let Some(obj) = convs["convs"].as_object() {
        for (_, c) in obj {
            if let Some(cwd) = c["cwd"].as_str() {
                let mt = c["modificado"].as_i64().unwrap_or(0);
                let fh = c["origenHarness"].as_str().or_else(|| c["activo"].as_str()).unwrap_or("indeev");
                registrar(&mut mapa, cwd, mt, fh);
            }
        }
    }
    for (_, meta, _) in escanear_chats_opencode() {
        if let Some(cwd) = meta["cwd"].as_str() {
            registrar(&mut mapa, cwd, meta["modificado"].as_i64().unwrap_or(0), "opencode");
        }
    }
    for (_, meta, _) in escanear_chats_vscode() {
        if let Some(cwd) = meta["cwd"].as_str() {
            registrar(&mut mapa, cwd, meta["modificado"].as_i64().unwrap_or(0), "vscode");
        }
    }
    let mut bases = vec![h.join("Documents"), h.join("Documents/proyectos")];
    if let Some(rh) = raiz_hint.filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(sistema::normalizar_ruta(rh));
        if p.is_dir() && !bases.contains(&p) {
            bases.push(p);
        }
    }
    for b in bases {
        let Ok(rd) = fs::read_dir(&b) else { continue };
        for e in rd.flatten().take(80) {
            let p = e.path();
            if p.is_dir() && (p.join(".git").exists() || p.join("package.json").exists() || p.join("Cargo.toml").exists()) {
                let s = p.to_string_lossy().into_owned();
                if !es_ruta_temporal(&s) {
                    let ent = mapa.entry(s.clone()).or_insert_with(|| (0, mtime_ms(&p), HashSet::new()));
                    ent.2.insert("disco".into());
                }
            }
        }
    }

    let mut proyectos: Vec<Value> = mapa
        .into_iter()
        .map(|(ruta, (chats, ultimo, fuentes))| {
            let p = Path::new(&ruta);
            let mut stack = Vec::new();
            if p.join("Cargo.toml").exists() || p.join("src-tauri/Cargo.toml").exists() {
                stack.push("Rust");
            }
            if p.join("src-tauri").is_dir() {
                stack.push("Tauri");
            }
            if p.join("package.json").exists() {
                stack.push("Node/TS");
                if fs::read_to_string(p.join("package.json")).map(|t| t.contains("lovable")).unwrap_or(false) {
                    stack.push("Lovable");
                }
            }
            if p.join("pyproject.toml").exists() || p.join("requirements.txt").exists() {
                stack.push("Python");
            }
            if p.join(".git").exists() {
                stack.push("Git");
            }
            let nombre = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ruta.clone());
            let mut f_vec: Vec<String> = fuentes.into_iter().collect();
            f_vec.sort();
            json!({
                "nombre": nombre,
                "ruta": ruta,
                "conversaciones": chats,
                "ultimaActividadMs": ultimo,
                "stack": stack,
                "fuentes": f_vec,
            })
        })
        .collect();
    proyectos.sort_by(|a, b| {
        let ca = a["conversaciones"].as_u64().unwrap_or(0);
        let cb = b["conversaciones"].as_u64().unwrap_or(0);
        cb.cmp(&ca).then_with(|| {
            b["ultimaActividadMs"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["ultimaActividadMs"].as_i64().unwrap_or(0))
        })
    });
    proyectos.truncate(35);
    json!({
        "home": h.to_string_lossy(),
        "totalProyectos": proyectos.len(),
        "proyectos": proyectos,
    })
}

fn desempacar_valor_agy(v: &Value) -> Value {
    match v {
        Value::String(s) => {
            let st = s.trim();
            if st.len() >= 2
                && ((st.starts_with('"') && st.ends_with('"'))
                    || (st.starts_with('{') && st.ends_with('}'))
                    || (st.starts_with('[') && st.ends_with(']')))
            {
                if let Ok(parsed) = serde_json::from_str::<Value>(st) {
                    return parsed;
                }
            }
            Value::String(s.clone())
        }
        Value::Array(arr) => Value::Array(arr.iter().map(desempacar_valor_agy).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                out.insert(k.clone(), desempacar_valor_agy(val));
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }
}

fn limpiar_salida_generic_agy(raw: &str) -> (String, bool) {
    let mut lineas = raw.lines().peekable();
    while let Some(l) = lineas.peek() {
        if l.starts_with("Created At: ") || l.starts_with("Completed At: ") {
            let _ = lineas.next();
        } else {
            break;
        }
    }
    let cuerpo = lineas.collect::<Vec<_>>().join("\n");
    let trim = cuerpo.trim();
    let es_error = (trim.contains("Command exited with code ") && !trim.contains("Command exited with code 0"))
        || trim.starts_with("Error:")
        || trim.starts_with("Failed");
    let salida = if trim.chars().count() > 4000 {
        let mut s: String = trim.chars().take(4000).collect();
        s.push_str("\n…(recortado)");
        s
    } else {
        trim.to_owned()
    };
    (salida, es_error)
}

fn parsear_lineas_antigravity(crudos: &[Value], mt_defecto: i64) -> Option<(String, Option<String>, Vec<Value>)> {
    let es_usuario = crudos.iter().any(|o| o["type"] == "USER_INPUT" && o["source"] == "USER_EXPLICIT");
    if !es_usuario {
        return None;
    }
    let mut diario: Vec<Value> = Vec::new();
    let mut cola_herr: std::collections::VecDeque<Option<usize>> = std::collections::VecDeque::new();
    let mut titulo = None::<String>;
    let mut modelo = None::<String>;

    for o in crudos {
        match o["type"].as_str().unwrap_or("") {
            "USER_INPUT" => {
                cola_herr.clear();
                let raw = o["content"].as_str().unwrap_or("");
                if let Some(i) = raw.find("changed setting `Model Selection`") {
                    if let Some(to) = raw[i..].find(" to ") {
                        let r = &raw[i + to + 4..];
                        let punto = r.find('.').unwrap_or(r.len());
                        modelo = Some(r[..punto].trim().to_owned());
                    }
                }
                let limpio = limpiar_pedido_agy(raw);
                if !limpio.is_empty() {
                    if titulo.is_none() {
                        let primera = limpio
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .unwrap_or("Chat");
                        titulo = Some(primera.chars().take(90).collect());
                    }
                    diario.push(json!({ "rol": "usuario", "texto": limpio, "ts": mt_defecto }));
                }
            }
            "MODEL_RESPONSE" | "PLANNER_RESPONSE" => {
                if let Some(m_raw) = o["model"].as_str().filter(|s| !s.is_empty()) {
                    if modelo.is_none() {
                        modelo = Some(m_raw.to_owned());
                    }
                }
                let t = o["content"]
                    .as_str()
                    .or_else(|| o["response"].as_str())
                    .or_else(|| o["text"].as_str())
                    .unwrap_or("")
                    .trim();
                if !t.is_empty() {
                    diario.push(json!({
                        "rol": "asistente",
                        "prov": "gemini",
                        "modelo": modelo,
                        "texto": t,
                        "ts": mt_defecto
                    }));
                }
                if let Some(tcs) = o["tool_calls"].as_array() {
                    for (k, tc) in tcs.iter().enumerate() {
                        let nom = tc["name"]
                            .as_str()
                            .or_else(|| tc["tool_name"].as_str())
                            .unwrap_or("Herramienta");

                        if matches!(nom, "update_steps" | "TodoWrite" | "todo_write") {
                            cola_herr.push_back(None);
                            continue;
                        }
                        let id_tc = tc["id"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("agy-{}-{}", o["step_index"].as_u64().unwrap_or(0), k));
                        let args = tc.get("args").map(desempacar_valor_agy).unwrap_or_else(|| json!({}));
                        let idx = diario.len();
                        diario.push(json!({
                            "rol": "herramienta",
                            "prov": "gemini",
                            "modelo": modelo,
                            "id": id_tc,
                            "nombre": nom,
                            "entrada": args,
                            "resultado": "",
                            "error": false,
                            "ts": mt_defecto
                        }));
                        cola_herr.push_back(Some(idx));
                    }
                }
            }
            "GENERIC" => {
                if let Some(slot) = cola_herr.pop_front() {
                    if let Some(idx) = slot {
                        let raw = o["content"].as_str().unwrap_or("");
                        let (salida, es_err) = limpiar_salida_generic_agy(raw);
                        if let Some(item) = diario.get_mut(idx).and_then(|v| v.as_object_mut()) {
                            item.insert("resultado".into(), json!(salida));
                            item.insert("error".into(), json!(es_err));
                        }
                    }
                }
            }
            "TOOL_CALL" => {
                let tc = &o["tool_call"];
                let nom = tc["name"].as_str().or_else(|| o["name"].as_str()).unwrap_or("Herramienta");
                if !matches!(nom, "update_steps" | "TodoWrite" | "todo_write") {
                    let args = tc.get("args").map(desempacar_valor_agy).unwrap_or_else(|| json!({}));
                    diario.push(json!({
                        "rol": "herramienta",
                        "prov": "gemini",
                        "nombre": nom,
                        "entrada": args,
                        "resultado": "",
                        "error": false,
                        "ts": mt_defecto
                    }));
                }
            }
            _ => {}
        }
    }
    let tit = titulo?;
    if diario.is_empty() {
        return None;
    }
    Some((tit, modelo, diario))
}

pub(super) fn cargar_chat_antigravity_por_id(id: &str) -> Option<(String, Value, Vec<Value>)> {
    if !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') || id.len() < 16 {
        return None;
    }
    let tr = home()
        .join(".gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs/transcript.jsonl");
    leer_chat_antigravity(id, &tr)
}

fn leer_chat_antigravity(id: &str, tr: &Path) -> Option<(String, Value, Vec<Value>)> {
    let bytes = fs::read(tr).ok()?;
    let mut crudos = Vec::new();
    let mut cerrado = 0;
    let mut parcial = false;
    for linea in bytes.split(|&b| b == b'\n').filter(|l| !l.iter().all(u8::is_ascii_whitespace)) {
        let Ok(o) = serde_json::from_slice::<Value>(linea) else { parcial = true; break };
        let Some(tipo) = o["type"].as_str() else { parcial = true; break };
        if matches!(tipo, "MODEL_RESPONSE" | "PLANNER_RESPONSE")
            && o["tool_calls"].as_array().is_none_or(Vec::is_empty)
            && ["content","response","text"].iter().any(|k| o[*k].as_str().is_some_and(|s| !s.trim().is_empty())) {
            cerrado = crudos.len() + 1;
        }
        crudos.push(o);
    }
    if parcial { crudos.truncate(cerrado); }
    let mt = mtime_ms(tr);
    let (tit, modelo, diario) = parsear_lineas_antigravity(&crudos, mt)?;
    let cwd = extraer_cwd_agy(&crudos).unwrap_or_else(|| home().to_string_lossy().into_owned());
    if es_ruta_temporal(&cwd) {
        return None;
    }
    let primero = diario
        .iter()
        .find(|m| m["rol"] == "usuario")
        .and_then(|m| m["texto"].as_str())
        .map(|s| s.chars().take(240).collect::<String>())
        .unwrap_or_default();
    let ultimo = diario
        .iter()
        .rev()
        .find(|m| m["rol"] == "usuario")
        .and_then(|m| m["texto"].as_str())
        .map(|s| s.chars().take(240).collect::<String>())
        .unwrap_or_default();
    let mut meta = json!({
        "id": id,
        "cwd": cwd,
        "titulo": tit,
        "primero": primero,
        "ultimo": ultimo,
        "activo": "gemini",
        "creado": mt,
        "modificado": mt,
        "sesiones": { "gemini": { "id": id, "hastaSeq": diario.len() } },
        "tramos": [{ "prov": "gemini", "ts": mt }],
        "modelos": modelo.map(|m| json!({ "gemini": m })).unwrap_or_else(|| json!({})),
    });
    if parcial { meta["transcripcionParcial"] = json!(true); }
    Some((id.to_owned(), meta, diario))
}

pub fn escanear_chats_antigravity() -> Vec<(String, Value, Vec<Value>)> {
    let brain = home().join(".gemini/antigravity-cli/brain");
    let Ok(rd) = fs::read_dir(&brain) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if let Some(item) = cargar_chat_antigravity_por_id(&id) {
            out.push(item);
        }
    }
    out
}

pub fn sincronizar_diario_antigravity(conv_id: &str, agy_id: &str) -> Result<Value, String> {
    let Some((_, meta_agy, diario_agy)) = cargar_chat_antigravity_por_id(agy_id) else {
        return Ok(json!({ "sincronizado": false, "razon": "sin_transcripcion" }));
    };
    extras::conciliar_antigravity(conv_id, agy_id, &meta_agy, &diario_agy)
}

fn contar_jsonl_recursivo(dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            n += contar_jsonl_recursivo(&p);
        } else if p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
            n += 1;
        }
    }
    n
}

pub fn barrido_importacion(filtro_prov: Option<&str>) -> Value {
    let h = home();
    let incluye = |p: &str| filtro_prov.map(|f| f == p).unwrap_or(true);

    let chats_claude = if incluye("claude") { contar_jsonl_recursivo(&h.join(".claude/projects")) } else { 0 };
    let chats_codex = if incluye("codex") { contar_jsonl_recursivo(&h.join(".codex/sessions")) } else { 0 };

    let convs_actuales = extras::conversaciones_leer();
    let agy_escaneados = if incluye("gemini") { escanear_chats_antigravity() } else { Vec::new() };
    let agy_nuevos: Vec<Value> = agy_escaneados
        .iter()
        .filter(|(id, _, _)| convs_actuales["convs"].get(id).is_none())
        .map(|(id, m, d)| json!({ "id": id, "titulo": m["titulo"], "cwd": m["cwd"], "mensajes": d.len(), "modificado": m["modificado"] }))
        .collect();

    let oc_escaneados = if filtro_prov.is_none() || incluye("opencode") { escanear_chats_opencode() } else { Vec::new() };
    let oc_nuevos = oc_escaneados.iter().filter(|(id, _, _)| convs_actuales["convs"].get(id).is_none()).count();
    let vsc_escaneados = if filtro_prov.is_none() || incluye("vscode") { escanear_chats_vscode() } else { Vec::new() };
    let vsc_nuevos = vsc_escaneados.iter().filter(|(id, _, _)| convs_actuales["convs"].get(id).is_none()).count();
    let ecosistema = if filtro_prov.is_none() { escanear_ecosistema_externo(None) } else { json!({}) };
    let skills_opencode = fs::read_dir(h.join(".config/opencode/skills")).map(|r| r.flatten().count()).unwrap_or(0);

    let todas_skills = extras::listar_skills(None);
    let skills_por_prov = |p: &str| todas_skills.iter().filter(|s| s.proveedor == p && s.ambito == "global" && s.tipo == "skill").count();
    let slugs_globales: HashSet<String> = todas_skills
        .iter()
        .filter(|s| s.ambito == "global" && s.tipo == "skill" && incluye(&s.proveedor))
        .map(|s| slug_normalizado(&s.nombre))
        .collect();
    let skills_sin_sincronizar = slugs_globales
        .iter()
        .filter(|sl| {
            ["claude", "codex", "gemini"]
                .iter()
                .any(|p| !dir_skills_prov(&h, p).join(sl).join("SKILL.md").exists())
        })
        .count();

    let agentes = listar_agentes_custom()
        .into_iter()
        .filter(|a| a["proveedor"].as_str().map(incluye).unwrap_or(false))
        .collect::<Vec<_>>();
    let mcps = detectar_mcps_todos()
        .into_iter()
        .filter(|m| m["proveedor"].as_str().map(incluye).unwrap_or(false))
        .collect::<Vec<_>>();

    json!({
        "chats": {
            "claude": chats_claude,
            "codex": chats_codex,
            "antigravity_total": agy_escaneados.len(),
            "antigravity_nuevos": agy_nuevos,
            "opencode_total": oc_escaneados.len(),
            "opencode_nuevos": oc_nuevos,
            "vscode_total": vsc_escaneados.len(),
            "vscode_nuevos": vsc_nuevos,
        },
        "ecosistema": {
            "opencode": {
                "detectado": h.join(".local/share/opencode/opencode.db").is_file() || h.join(".config/opencode").is_dir(),
                "sesiones": oc_escaneados.len(),
                "nuevas": oc_nuevos,
                "skills": skills_opencode,
            },
            "vscode": {
                "detectado": h.join("Library/Application Support/Code").is_dir() || h.join(".vscode").is_dir(),
                "sesiones": vsc_escaneados.len(),
                "nuevas": vsc_nuevos,
            },
            "cursor": ecosistema["cursor"],
            "herdr": ecosistema["herdr"],
            "lovable": ecosistema["lovable"],
        },
        "skills": {
            "claude": if incluye("claude") { skills_por_prov("claude") } else { 0 },
            "codex": if incluye("codex") { skills_por_prov("codex") } else { 0 },
            "gemini": if incluye("gemini") { skills_por_prov("gemini") } else { 0 },
            "total_unicas": slugs_globales.len(),
            "por_tropicalizar": skills_sin_sincronizar,
        },
        "agentes": agentes,
        "mcps": mcps,
        "herramientas": {
            "gestor_cli": h.join(".local/bin/gestor").exists(),
            "git": sistema::ruta_bin("git").is_some(),
            "gh": sistema::ruta_bin("gh").is_some(),
            "glab": sistema::ruta_bin("glab").is_some(),
        },
        "respaldos_indeev": respaldos_detectar(),
    })
}

fn ahora_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn inferir_home_en_json(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            if let Some(rest) = s.strip_prefix("/Users/") {
                let u: String = rest.chars().take_while(|c| *c != '/').collect();
                if !u.is_empty() {
                    return Some(format!("/Users/{u}"));
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(inferir_home_en_json),
        Value::Object(map) => {
            for (k, val) in map {
                if let Some(rest) = k.strip_prefix("/Users/") {
                    let u: String = rest.chars().take_while(|c| *c != '/').collect();
                    if !u.is_empty() {
                        return Some(format!("/Users/{u}"));
                    }
                }
                if let Some(h) = inferir_home_en_json(val) {
                    return Some(h);
                }
            }
            None
        }
        _ => None,
    }
}

fn remapear_cadena_home(s: &str, home_origen: &str, home_actual: &str) -> String {
    if home_origen.is_empty() || home_origen == home_actual {
        return s.to_owned();
    }
    if s == home_origen {
        return home_actual.to_owned();
    }
    let pref = format!("{}/", home_origen.trim_end_matches('/'));
    if let Some(resto) = s.strip_prefix(&pref) {
        return format!("{}/{resto}", home_actual.trim_end_matches('/'));
    }
    s.to_owned()
}

fn remapear_rutas_json(v: &mut Value, home_origen: &str, home_actual: &str) {
    if home_origen.is_empty() || home_origen == home_actual {
        return;
    }
    match v {
        Value::String(s) => {
            *s = remapear_cadena_home(s, home_origen, home_actual);
        }
        Value::Array(arr) => {
            for item in arr {
                remapear_rutas_json(item, home_origen, home_actual);
            }
        }
        Value::Object(map) => {
            let mut nuevo = serde_json::Map::with_capacity(map.len());
            let entradas: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (k, mut val) in entradas {
                let k2 = remapear_cadena_home(&k, home_origen, home_actual);
                remapear_rutas_json(&mut val, home_origen, home_actual);
                nuevo.insert(k2, val);
            }
            *map = nuevo;
        }
        _ => {}
    }
}

fn copiar_arbol(src: &Path, dst: &Path) -> usize {
    if misma_ruta_canonica(src, dst) {
        return 0;
    }
    let mut n = 0usize;
    let Ok(rd) = fs::read_dir(src) else { return 0 };
    let _ = fs::create_dir_all(dst);
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        let nombre = e.file_name();
        let nom_s = nombre.to_string_lossy();
        if nom_s.starts_with('.') {
            continue;
        }
        let d = dst.join(&nombre);
        if ft.is_dir() {
            n += copiar_arbol(&p, &d);
        } else if ft.is_file() && !misma_ruta_canonica(&p, &d) && fs::copy(&p, &d).is_ok() {
            n += 1;
        }
    }
    n
}

fn resolver_raiz_respaldo(ruta: &Path) -> Result<(PathBuf, Option<PathBuf>, bool), String> {
    if !ruta.exists() {
        return Err(format!("No existe la ruta: {}", ruta.display()));
    }
    if ruta.is_file() {
        let tmp = home().join(format!(
            ".indeev-code/tmp-inspeccion-{}-{}",
            std::process::id(),
            ahora_ms()
        ));
        fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let st = Command::new("/usr/bin/tar")
            .args(["-xzf", &ruta.to_string_lossy(), "-C", &tmp.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("No se pudo abrir el archivo de respaldo: {e}"))?;
        if !st.success() {
            let _ = fs::remove_dir_all(&tmp);
            return Err("El archivo no es un respaldo válido (.indeev.tar.gz).".into());
        }
        let sop = if tmp.join("soporte/datos.json").is_file() {
            tmp.join("soporte")
        } else if tmp.join("datos.json").is_file() {
            tmp.clone()
        } else {
            let _ = fs::remove_dir_all(&tmp);
            return Err("El respaldo no contiene `datos.json` de indeev-code.".into());
        };
        return Ok((sop, Some(tmp), true));
    }

    if ruta.join("datos.json").is_file() {
        return Ok((ruta.to_path_buf(), None, false));
    }
    if ruta.join("soporte/datos.json").is_file() {
        return Ok((ruta.join("soporte"), Some(ruta.to_path_buf()), false));
    }
    Err("Esa carpeta no contiene una instalación de indeev-code (`datos.json`).".into())
}

pub fn endurecer_permisos_respaldos_en(dir_indeev: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fn fijar(p: &Path, modo: u32) {
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(modo));
    }
    fn recorrer(dir: &Path, profundidad: usize) {
        if profundidad > 16 {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(md) = fs::symlink_metadata(&p) else { continue };
            let ft = md.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                fijar(&p, 0o700);
                recorrer(&p, profundidad + 1);
            } else if ft.is_file() {
                fijar(&p, 0o600);
            }
        }
    }
    if !dir_indeev.is_dir() {
        return;
    }
    fijar(dir_indeev, 0o700);
    let respaldos = dir_indeev.join("respaldos");
    if fs::symlink_metadata(&respaldos).map(|m| m.is_dir()).unwrap_or(false) {
        fijar(&respaldos, 0o700);
        recorrer(&respaldos, 0);
    }
    if let Ok(rd) = fs::read_dir(dir_indeev) {
        for e in rd.flatten() {
            let es_stage = e.file_name().to_string_lossy().starts_with("tmp-export-");
            let es_dir = fs::symlink_metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false);
            if es_stage && es_dir {
                fijar(&e.path(), 0o700);
                recorrer(&e.path(), 0);
            }
        }
    }
}

fn crear_dir_privado(p: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
        .map_err(|e| e.to_string())?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
}

fn fijar_archivo_privado(p: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())
}

pub fn respaldo_exportar(destino: Option<&str>) -> Result<Value, String> {
    respaldo_exportar_con_raices(&home(), &sistema::soporte(), destino)
}

pub fn respaldo_exportar_con_raices(home_dir: &Path, soporte_dir: &Path, destino: Option<&str>) -> Result<Value, String> {
    let h = home_dir.to_path_buf();
    let sop = soporte_dir.to_path_buf();
    let ts = ahora_ms() / 1000;
    let dir_indeev = h.join(".indeev-code");
    let dir_respaldos = dir_indeev.join("respaldos");
    crear_dir_privado(&dir_respaldos)?;
    crear_dir_privado(&dir_indeev)?;
    endurecer_permisos_respaldos_en(&dir_indeev);

    let salida = match destino.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => {
            let p = PathBuf::from(sistema::normalizar_ruta(r));
            if p.is_dir() {
                p.join(format!("indeev-code-respaldo-{ts}.indeev.tar.gz"))
            } else if p.to_string_lossy().ends_with(".tar.gz") || p.to_string_lossy().ends_with(".tgz") {
                p
            } else {
                PathBuf::from(format!("{}.indeev.tar.gz", p.display()))
            }
        }
        None => {
            let dl = h.join("Downloads");
            let base = if dl.is_dir() { dl } else { dir_respaldos.clone() };
            base.join(format!("indeev-code-respaldo-{ts}.indeev.tar.gz"))
        }
    };
    if let Some(parent) = salida.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let stage = dir_indeev.join(format!("tmp-export-{}-{ts}", std::process::id()));
    let stage_sop = stage.join("soporte");
    crear_dir_privado(&stage)?;
    crear_dir_privado(&stage_sop)?;

    let mut datos_val: Value = fs::read_to_string(sop.join("datos.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = datos_val.as_object_mut() {
        obj.remove("reanudar");
        if let Some(mcps) = obj
            .get_mut("integraciones")
            .and_then(|i| i.get_mut("mcp"))
            .and_then(Value::as_array_mut)
        {
            for m in mcps {
                if let Some(spec) = m.get_mut("spec").and_then(Value::as_object_mut) {
                    spec.remove("env");
                    spec.remove("headers");
                }
            }
        }
    }
    let flujos_n = datos_val["flujos"].as_array().map(|a| a.len()).unwrap_or(0);
    let favs_n = datos_val["favCarpetas"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or_else(|| datos_val["fijadas"].as_array().map(|a| a.len()).unwrap_or(0));
    fs::write(
        stage_sop.join("datos.json"),
        serde_json::to_vec_pretty(&datos_val).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;

    let convs_val = extras::conversaciones_leer();
    let convs_n = convs_val["convs"].as_object().map(|m| m.len()).unwrap_or(0);
    fs::write(
        stage_sop.join("conversaciones.json"),
        serde_json::to_vec_pretty(&convs_val).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    if sop.join("skills_sync.json").is_file() {
        let _ = fs::copy(sop.join("skills_sync.json"), stage_sop.join("skills_sync.json"));
    }

    let diarios_n = if sop.join("diarios").is_dir() {
        extras::exportar_diarios_claro(&sop.join("diarios"), &stage_sop.join("diarios"))?
    } else {
        0
    };

    let mut skills_n = 0usize;
    let sk_src = h.join(".claude/skills");
    if sk_src.is_dir() {
        let sk_dst = stage.join("skills");
        if let Ok(rd) = fs::read_dir(&sk_src) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && p.join("SKILL.md").is_file() {
                    let slug = e.file_name();
                    copiar_arbol(&p, &sk_dst.join(slug));
                    skills_n += 1;
                }
            }
        }
    }

    let manifest = json!({
        "formato": 1,
        "app": "indeev-code",
        "version": env!("CARGO_PKG_VERSION"),
        "creadoEn": ts,
        "homeOrigen": h.to_string_lossy(),
        "conteos": {
            "flujos": flujos_n,
            "favoritos": favs_n,
            "conversaciones": convs_n,
            "diarios": diarios_n,
            "skills": skills_n,
        }
    });
    fs::write(
        stage.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;

    let reafirmar_salida = |p: &Path| -> Result<(), String> {
        match fijar_archivo_privado(p) {
            Err(e) if p.starts_with(&dir_indeev) => Err(e),
            _ => Ok(()),
        }
    };
    let precreada = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&salida)
            .map_err(|e| e.to_string())
            .and_then(|_| reafirmar_salida(&salida))
    };
    if let Err(e) = precreada {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }

    let st = Command::new("/usr/bin/tar")
        .args(["-czf", &salida.to_string_lossy(), "-C", &stage.to_string_lossy(), "."])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string());
    let _ = fs::remove_dir_all(&stage);
    let st = st?;
    if !st.success() {
        let _ = fs::remove_file(&salida);
        return Err("No se pudo empaquetar el respaldo (.indeev.tar.gz).".into());
    }
    reafirmar_salida(&salida)?;

    let espejo = dir_respaldos.join("ultimo.indeev.tar.gz");
    if salida != espejo && fs::copy(&salida, &espejo).is_ok() {
        fijar_archivo_privado(&espejo)?;
    }
    endurecer_permisos_respaldos_en(&dir_indeev);
    let bytes = fs::metadata(&salida).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "ok": true,
        "ruta": salida.to_string_lossy(),
        "bytes": bytes,
        "conteos": manifest["conteos"],
    }))
}

pub fn respaldo_inspeccionar(ruta: &str) -> Result<Value, String> {
    let p = PathBuf::from(sistema::normalizar_ruta(ruta));
    let (sop, raiz_extra, es_temporal) = resolver_raiz_respaldo(&p)?;
    let res = (|| -> Result<Value, String> {
        let datos: Value = fs::read_to_string(sop.join("datos.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .ok_or("No se pudo leer `datos.json` del respaldo.")?;
        let convs: Value = fs::read_to_string(sop.join("conversaciones.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        let manifest: Value = raiz_extra
            .as_ref()
            .and_then(|r| fs::read_to_string(r.join("manifest.json")).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));

        let flujos_arr = datos["flujos"].as_array();
        let flujos_n = flujos_arr.map(|a| a.len()).unwrap_or(0);
        let nombres_flujos: Vec<String> = flujos_arr
            .map(|a| {
                a.iter()
                    .filter_map(|f| f["nombre"].as_str().map(str::to_owned))
                    .take(6)
                    .collect()
            })
            .unwrap_or_default();
        let favs_n = datos["favCarpetas"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or_else(|| datos["fijadas"].as_array().map(|a| a.len()).unwrap_or(0));
        let colores_n = datos["coloresProyecto"].as_object().map(|m| m.len()).unwrap_or(0);
        let convs_n = convs["convs"].as_object().map(|m| m.len()).unwrap_or(0);
        let diarios_n = fs::read_dir(sop.join("diarios"))
            .map(|rd| rd.flatten().filter(|e| e.path().is_file()).count())
            .unwrap_or(0);
        let skills_n = raiz_extra
            .as_ref()
            .and_then(|r| fs::read_dir(r.join("skills")).ok())
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).count())
            .unwrap_or(0);
        let home_origen = manifest["homeOrigen"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| inferir_home_en_json(&datos))
            .or_else(|| inferir_home_en_json(&convs))
            .unwrap_or_default();

        Ok(json!({
            "valido": true,
            "ruta": p.to_string_lossy(),
            "tipo": if p.is_file() { "archivo" } else { "carpeta" },
            "homeOrigen": home_origen,
            "creadoEn": manifest["creadoEn"],
            "skin": datos["skin"],
            "proveedor": datos["proveedor"],
            "nivelControlDelegado": datos["nivelControlDelegado"],
            "conteos": {
                "flujos": flujos_n,
                "nombresFlujos": nombres_flujos,
                "favoritos": favs_n,
                "coloresProyecto": colores_n,
                "conversaciones": convs_n,
                "diarios": diarios_n,
                "skills": skills_n,
            }
        }))
    })();
    if es_temporal {
        if let Some(tmp) = raiz_extra {
            let _ = fs::remove_dir_all(tmp);
        }
    }
    res
}

pub fn respaldo_previo_a_restaurar_en(home_dir: &Path, soporte_dir: &Path) -> Result<PathBuf, String> {
    let prev = home_dir.join(".indeev-code/respaldos/previo-a-restaurar.indeev.tar.gz");
    respaldo_exportar_con_raices(home_dir, soporte_dir, Some(&prev.to_string_lossy()))?;
    fijar_archivo_privado(&prev)?;
    endurecer_permisos_respaldos_en(&home_dir.join(".indeev-code"));
    Ok(prev)
}

pub fn respaldo_restaurar(ruta: &str, reemplazar: bool) -> Result<Value, String> {
    let p = PathBuf::from(sistema::normalizar_ruta(ruta));
    let sop_actual = sistema::soporte();
    if p == sop_actual {
        return Err("La ruta seleccionada ya es la instalación activa de indeev-code.".into());
    }

    endurecer_permisos_respaldos_en(&home().join(".indeev-code"));

    if sop_actual.join("datos.json").is_file() {
        let _ = respaldo_previo_a_restaurar_en(&home(), &sop_actual);
    }

    let (sop_in, raiz_extra, es_temporal) = resolver_raiz_respaldo(&p)?;
    let res = (|| -> Result<Value, String> {
        let h_actual = home().to_string_lossy().into_owned();
        let mut datos_in: Value = fs::read_to_string(sop_in.join("datos.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .ok_or("No se pudo leer `datos.json` de la instalación origen.")?;
        let mut convs_in: Value = fs::read_to_string(sop_in.join("conversaciones.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({ "convs": {} }));
        let manifest: Value = raiz_extra
            .as_ref()
            .and_then(|r| fs::read_to_string(r.join("manifest.json")).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));

        let home_origen = manifest["homeOrigen"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| inferir_home_en_json(&datos_in))
            .or_else(|| inferir_home_en_json(&convs_in))
            .unwrap_or_default();
        let home_remapeado = !home_origen.is_empty() && home_origen != h_actual;
        if home_remapeado {
            remapear_rutas_json(&mut datos_in, &home_origen, &h_actual);
            remapear_rutas_json(&mut convs_in, &home_origen, &h_actual);
        }
        if let Some(obj) = datos_in.as_object_mut() {
            obj.remove("reanudar");
        }

        let mcps_locales_previos: HashSet<String> = fs::read_to_string(sop_actual.join("datos.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|d| {
                d["integraciones"]["mcp"].as_array().map(|arr| {
                    arr.iter()
                        .filter(|m| m["enChats"].as_bool() == Some(true))
                        .filter_map(|m| m["nombre"].as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default();
        if let Some(mcps_in) = datos_in
            .get_mut("integraciones")
            .and_then(|i| i.get_mut("mcp"))
            .and_then(Value::as_array_mut)
        {
            for m in mcps_in {
                let nom = m["nombre"].as_str().unwrap_or("");
                if !mcps_locales_previos.contains(nom) {
                    if let Some(mo) = m.as_object_mut() {
                        mo.insert("enChats".into(), json!(false));
                    }
                }
            }
        }

        let mut datos_fin: Value = if reemplazar {
            datos_in.clone()
        } else {
            fs::read_to_string(sop_actual.join("datos.json"))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({}))
        };
        let mut flujos_rest = 0usize;
        let mut favs_rest = 0usize;
        if reemplazar {
            flujos_rest = datos_fin["flujos"].as_array().map(|a| a.len()).unwrap_or(0);
            favs_rest = datos_fin["favCarpetas"].as_array().map(|a| a.len()).unwrap_or(0);
        } else if let (Some(dst), Some(src)) = (datos_fin.as_object_mut(), datos_in.as_object()) {
            if let Some(fl_in) = src.get("flujos").and_then(|v| v.as_array()) {
                let mut lista = dst
                    .get("flujos")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                for f in fl_in {
                    let fid = f["id"].as_str().unwrap_or("");
                    if !fid.is_empty() {
                        if let Some(pos) = lista.iter().position(|x| x["id"].as_str() == Some(fid)) {
                            lista[pos] = f.clone();
                        } else {
                            lista.push(f.clone());
                        }
                        flujos_rest += 1;
                    }
                }
                dst.insert("flujos".into(), Value::Array(lista));
            }

            for llave_lista in ["favCarpetas", "fijadas"] {
                if let Some(arr_in) = src.get(llave_lista).and_then(|v| v.as_array()) {
                    let mut lista = dst
                        .get(llave_lista)
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for it in arr_in {
                        if !lista.contains(it) {
                            lista.push(it.clone());
                            if llave_lista == "favCarpetas" {
                                favs_rest += 1;
                            }
                        }
                    }
                    dst.insert(llave_lista.into(), Value::Array(lista));
                }
            }

            for llave_mapa in ["coloresProyecto", "integraciones"] {
                if let Some(m_in) = src.get(llave_mapa).and_then(|v| v.as_object()) {
                    let mut m_dst = dst
                        .get(llave_mapa)
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    for (k, v) in m_in {
                        m_dst.insert(k.clone(), v.clone());
                    }
                    dst.insert(llave_mapa.into(), Value::Object(m_dst));
                }
            }

            for (k, v) in src {
                if matches!(
                    k.as_str(),
                    "flujos" | "favCarpetas" | "fijadas" | "coloresProyecto" | "integraciones" | "reanudar"
                ) {
                    continue;
                }
                dst.insert(k.clone(), v.clone());
            }
        }
        let bytes_datos = serde_json::to_vec_pretty(&datos_fin).map_err(|e| e.to_string())?;
        sistema::escribir_atomico(&sop_actual.join("datos.json"), &bytes_datos)?;

        let mut convs_fin = if reemplazar {
            json!({ "convs": {} })
        } else {
            extras::conversaciones_leer()
        };
        if !convs_fin["convs"].is_object() {
            convs_fin = json!({ "convs": {} });
        }
        let mut convs_rest = 0usize;
        if let Some(m_in) = convs_in["convs"].as_object() {
            if let Some(m_dst) = convs_fin["convs"].as_object_mut() {
                for (cid, meta) in m_in {
                    m_dst.insert(cid.clone(), meta.clone());
                    convs_rest += 1;
                }
            }
        }
        extras::conversaciones_guardar(&convs_fin)?;
        let diarios_rest = if sop_in.join("diarios").is_dir() {
            if reemplazar {
                copiar_arbol(&sop_in.join("diarios"), &sop_actual.join("diarios"))
            } else {
                let mut n_cop = 0usize;
                let dst_dir = sop_actual.join("diarios");
                let _ = fs::create_dir_all(&dst_dir);
                if let Ok(rd) = fs::read_dir(sop_in.join("diarios")) {
                    for e in rd.flatten() {
                        let p_src = e.path();
                        if !p_src.is_file() {
                            continue;
                        }
                        let p_dst = dst_dir.join(e.file_name());
                        let len_src = fs::metadata(&p_src).map(|m| m.len()).unwrap_or(0);
                        let len_dst = fs::metadata(&p_dst).map(|m| m.len()).unwrap_or(0);
                        if !p_dst.exists() || len_src > len_dst {
                            if fs::copy(&p_src, &p_dst).is_ok() {
                                n_cop += 1;
                            }
                        }
                    }
                }
                n_cop
            }
        } else {
            0
        };

        if let Some(a) = super::auth::global() {
            if a.estado_ui().modo_auth == "protegido" {
                let _ = extras::compactar_diarios_en_disco(&a);
            } else {
                a.asegurar_permisos_reposo();
            }
        }

        let convs_post = extras::conversaciones_leer();
        if let Some(m_post) = convs_post["convs"].as_object() {
            for (cid, meta) in m_post {
                if let Some(agy_id) = meta["sesiones"]["gemini"]["id"].as_str() {
                    let _ = sincronizar_diario_antigravity(cid, agy_id);
                }
            }
        }

        let mut skills_rest = 0usize;
        if let Some(ref rx) = raiz_extra {
            let sk_in = rx.join("skills");
            if sk_in.is_dir() {
                let sk_dst = home().join(".claude/skills");
                let _ = fs::create_dir_all(&sk_dst);
                if let Ok(rd) = fs::read_dir(&sk_in) {
                    for e in rd.flatten() {
                        let p = e.path();
                        let dst_s = sk_dst.join(e.file_name());
                        if p.is_dir() && (!dst_s.exists() || reemplazar) {
                            copiar_arbol(&p, &dst_s);
                            skills_rest += 1;
                        }
                    }
                }
            }
        }
        let _ = sincronizar_skills(None);

        Ok(json!({
            "ok": true,
            "flujosRestaurados": flujos_rest,
            "favoritosRestaurados": favs_rest,
            "conversacionesRestauradas": convs_rest,
            "diariosRestaurados": diarios_rest,
            "skillsRestauradas": skills_rest,
            "homeRemapeado": home_remapeado,
            "homeOrigen": home_origen,
        }))
    })();

    if es_temporal {
        if let Some(tmp) = raiz_extra {
            let _ = fs::remove_dir_all(tmp);
        }
    }
    res
}

pub fn respaldos_detectar() -> Vec<Value> {
    let h = home();
    let sop_actual = sistema::soporte();
    let mut candidatos: Vec<(PathBuf, String)> = Vec::new();

    for (dir, etq) in [
        (h.join(".indeev-code/respaldos"), "Respaldo local"),
        (h.join("Downloads"), "Descargas"),
        (h.join("Documents"), "Documentos"),
    ] {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                let nom = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                if p.is_file() && nom.ends_with(".indeev.tar.gz") && nom != "previo-a-restaurar.indeev.tar.gz" {
                    candidatos.push((p, format!("{etq} · {nom}")));
                }
            }
        }
    }

    for leg in [
        "Library/Application Support/Gestor de Chats v2",
        "Library/Application Support/Gestor de Chats",
    ] {
        let p = h.join(leg);
        if p != sop_actual && p.join("datos.json").is_file() {
            candidatos.push((p, format!("Instalación previa · {}", leg.rsplit('/').next().unwrap_or(leg))));
        }
    }

    if let Ok(vols) = fs::read_dir("/Volumes") {
        for v in vols.flatten() {
            let vp = v.path();
            if let Ok(us) = fs::read_dir(vp.join("Users")) {
                for u in us.flatten() {
                    let cand = u.path().join("Library/Application Support/indeev-code");
                    if cand != sop_actual && cand.join("datos.json").is_file() {
                        let nom_vol = v.file_name().to_string_lossy().into_owned();
                        let nom_u = u.file_name().to_string_lossy().into_owned();
                        candidatos.push((cand, format!("Disco {nom_vol} ({nom_u})")));
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut vistos = HashSet::new();
    for (p, etiqueta) in candidatos {
        let clave = p.to_string_lossy().into_owned();
        if !vistos.insert(clave.clone()) {
            continue;
        }

        if p.is_file() {
            if let Ok(meta) = fs::metadata(&p) {
                let ts = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                out.push(json!({
                    "ruta": clave,
                    "etiqueta": etiqueta,
                    "tipo": "archivo",
                    "creadoEn": ts,
                    "bytes": meta.len(),
                    "conteos": Value::Null,
                }));
            }
        } else if let Ok(info) = respaldo_inspeccionar(&clave) {
            out.push(json!({
                "ruta": clave,
                "etiqueta": etiqueta,
                "tipo": info["tipo"],
                "creadoEn": info["creadoEn"],
                "conteos": info["conteos"],
            }));
        }
        if out.len() >= 6 {
            break;
        }
    }
    out
}

pub fn importar_seleccion(opciones: &Value) -> Result<Value, String> {
    let mut chats_imp = 0usize;
    let imp_agy = opciones["importarChatsAntigravity"].as_bool().unwrap_or(false);
    let imp_oc = opciones["importarOpenCode"].as_bool().unwrap_or(false);
    let imp_vsc = opciones["importarVSCode"].as_bool().unwrap_or(false);
    if imp_agy || imp_oc || imp_vsc {
        let mut lotes = Vec::new();
        if imp_agy {
            lotes.extend(escanear_chats_antigravity());
        }
        if imp_oc {
            lotes.extend(escanear_chats_opencode());
        }
        if imp_vsc {
            lotes.extend(escanear_chats_vscode());
        }
        let (altas, ids_reconciliar) = extras::importar_historiales(lotes, opciones["soloNuevas"] == true)?;
        chats_imp = altas;
        for (cid, aid) in ids_reconciliar {
            let _ = sincronizar_diario_antigravity(&cid, &aid);
        }
    }

    let mut sk_res = json!({ "creadas": 0, "actualizadas": 0 });
    if opciones["sincronizarSkills"].as_bool().unwrap_or(false) {
        sk_res = sincronizar_skills(opciones["cwd"].as_str())?;
    }

    let ag_res = if opciones["sincronizarAgentes"].as_bool().unwrap_or(false) {
        sincronizar_agentes_custom()
    } else {
        0
    };

    let mut gestor_inst = Vec::new();
    if opciones["instalarGestor"].as_bool().unwrap_or(false) {
        gestor_inst = super::puente::instalar(&["claude".into(), "codex".into(), "gemini".into()]).unwrap_or_default();
    }

    Ok(json!({
        "chatsImportados": chats_imp,
        "skills": sk_res,
        "agentesSincronizados": ag_res,
        "gestor": gestor_inst,
    }))
}

fn cache_forjas() -> &'static Mutex<Option<(Instant, Value)>> {
    static C: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

pub fn invalidar_cache_forjas() {
    *cache_forjas().lock().unwrap() = None;
}

fn extraer_usuario_cli(salida: &str) -> Option<String> {
    for marcador in [" account ", " as "] {
        if let Some(i) = salida.find(marcador) {
            let r = salida[i + marcador.len()..].trim();
            let u: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.').collect();
            if !u.is_empty() {
                return Some(u);
            }
        }
    }
    None
}

fn args_git_seguros<'a>(sub: &[&'a str]) -> Vec<&'a str> {
    let mut v: Vec<&str> = super::git_studio::GIT_CFG_SEGURA.iter().chain(super::git_studio::GIT_CFG_LECTURA.iter()).copied().collect();
    v.extend_from_slice(sub);
    v
}

fn env_git_seguro() -> Vec<(String, String)> {
    let mut v = vec![("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()), ("GIT_NO_LAZY_FETCH".to_string(), "1".to_string())];
    if cfg!(test) {
        v.push(("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()));
        v.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    }
    v
}

pub fn detectar_remoto_git(cwd: &str) -> Value {
    let p = Path::new(cwd);
    if cwd.is_empty() || !p.is_dir() {
        return Value::Null;
    }
    let Some(git) = sistema::ruta_bin("git") else { return Value::Null };
    let url = ejecutar_rapido(&git, &args_git_seguros(&["remote", "get-url", "origin"]), Some(p), &env_git_seguro(), 3)
        .filter(|(ok, _)| *ok)
        .map(|(_, s)| s.lines().next().unwrap_or("").trim().to_owned())
        .unwrap_or_default();
    if url.is_empty() {
        return Value::Null;
    }
    let rama = ejecutar_rapido(&git, &args_git_seguros(&["rev-parse", "--abbrev-ref", "HEAD"]), Some(p), &env_git_seguro(), 3)
        .filter(|(ok, _)| *ok)
        .map(|(_, s)| s.lines().next().unwrap_or("").trim().to_owned())
        .unwrap_or_default();

    let (host, ruta) = if let Some(r) = url.strip_prefix("git@") {
        let (h, path) = r.split_once(':').unwrap_or(("", ""));
        (h.to_owned(), path.trim_end_matches(".git").trim_matches('/').to_owned())
    } else if let Some(r) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).or_else(|| url.strip_prefix("ssh://git@")) {
        let (h, path) = r.split_once('/').unwrap_or((r, ""));
        (h.to_owned(), path.trim_end_matches(".git").trim_matches('/').to_owned())
    } else {
        (String::new(), String::new())
    };
    let h_low = host.to_lowercase();
    let forja = if h_low.contains("github") {
        Some("github")
    } else if h_low.contains("gitlab") {
        Some("gitlab")
    } else {
        None
    };
    json!({ "url": url, "host": host, "repo": ruta, "rama": rama, "forja": forja })
}

pub fn forjas_estado(cwd: Option<&str>, forzar: bool) -> Value {
    let base = {
        let g = cache_forjas().lock().unwrap();
        if !forzar {
            g.as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(45)).map(|(_, v)| v.clone())
        } else {
            None
        }
    };
    let mut res = match base {
        Some(v) => v,
        None => {
            let (gh_bin, gl_bin) = (sistema::ruta_bin("gh"), sistema::ruta_bin("glab"));
            let (tok_gh, tok_gl) = (extras::secreto_hay("int:github"), extras::secreto_hay("int:gitlab"));
            let mut gh_info = Value::Null;
            let mut gl_info = Value::Null;
            std::thread::scope(|s| {
                let h1 = s.spawn(|| {
                    let cli_instalado = gh_bin.is_some();
                    let env_gh = entorno_forjas(true, false);
                    let (mut aut, mut cuenta) = (false, None);
                    if let Some(b) = &gh_bin {
                        if let Some((ok, txt)) = ejecutar_rapido(b, &["auth", "status"], None, &env_gh, 5) {
                            aut = ok || txt.contains("Logged in to");
                            cuenta = extraer_usuario_cli(&txt);
                        }
                    }
                    if !aut && tok_gh {
                        if let Ok(r) = extras::http("https://api.github.com", "/user", "GET", None, Some("int:github"), None, None) {
                            if r["estado"].as_u64() == Some(200) {
                                aut = true;
                                cuenta = r["datos"]["login"].as_str().map(str::to_owned);
                            }
                        }
                    }
                    json!({ "cli": cli_instalado, "autenticado": aut, "cuenta": cuenta, "tokenLlavero": tok_gh })
                });
                let h2 = s.spawn(|| {
                    let cli_instalado = gl_bin.is_some();
                    let env_gl = entorno_forjas(false, true);
                    let (mut aut, mut cuenta) = (false, None);
                    if let Some(b) = &gl_bin {
                        if let Some((ok, txt)) = ejecutar_rapido(b, &["auth", "status"], None, &env_gl, 5) {
                            aut = ok || txt.contains("Logged in to");
                            cuenta = extraer_usuario_cli(&txt);
                        }
                    }
                    if !aut && tok_gl {
                        if let Ok(r) = extras::http("https://gitlab.com", "/api/v4/user", "GET", None, Some("int:gitlab"), Some("PRIVATE-TOKEN"), None) {
                            if r["estado"].as_u64() == Some(200) {
                                aut = true;
                                cuenta = r["datos"]["username"].as_str().map(str::to_owned);
                            }
                        }
                    }
                    json!({ "cli": cli_instalado, "autenticado": aut, "cuenta": cuenta, "tokenLlavero": tok_gl })
                });
                gh_info = h1.join().unwrap_or(Value::Null);
                gl_info = h2.join().unwrap_or(Value::Null);
            });
            let v = json!({ "github": gh_info, "gitlab": gl_info });
            *cache_forjas().lock().unwrap() = Some((Instant::now(), v.clone()));
            v
        }
    };
    if let Some(c) = cwd.filter(|c| !c.is_empty()) {
        res["remoto"] = detectar_remoto_git(c);
    }
    res
}

pub fn entorno_forjas(gh_activo: bool, gl_activo: bool) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if gh_activo {
        if let Some(t) = extras::secreto_leer("int:github").filter(|s| !s.trim().is_empty()) {
            env.push(("GH_TOKEN".into(), t.clone()));
            env.push(("GITHUB_TOKEN".into(), t));
        }
    }
    if gl_activo {
        if let Some(t) = extras::secreto_leer("int:gitlab").filter(|s| !s.trim().is_empty()) {
            env.push(("GITLAB_TOKEN".into(), t.clone()));
            env.push(("GLAB_TOKEN".into(), t));
        }
    }
    env
}

pub fn forja_login_terminal(forja: &str, host: Option<&str>, terminal: Option<&str>) -> Result<String, String> {
    let (bin_nom, mut args) = match forja {
        "github" => ("gh", vec!["auth".to_string(), "login".to_string()]),
        "gitlab" => ("glab", vec!["auth".to_string(), "login".to_string()]),
        _ => return Err("Forja desconocida".into()),
    };
    let bin = sistema::ruta_bin(bin_nom).ok_or_else(|| format!("No encontré `{bin_nom}` instalado. Instálalo con `brew install {bin_nom}` o guarda un token en el llavero."))?;
    if let Some(h) = host.filter(|h| !h.trim().is_empty() && *h != "github.com" && *h != "gitlab.com" && *h != "https://github.com" && *h != "https://gitlab.com") {
        let limpio = h.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
        args.extend(["--hostname".into(), limpio.into()]);
    }
    invalidar_cache_forjas();
    super::iterm::abrir_en(terminal, &home().to_string_lossy(), &bin.to_string_lossy(), &args)
}

pub fn forja_consultar(forja: &str, cwd: &str, que: &str, base_url: Option<&str>) -> Result<Value, String> {
    let p = Path::new(cwd);
    if !p.is_dir() {
        return Err("Elige un chat o carpeta con repositorio Git".into());
    }
    let rem = detectar_remoto_git(cwd);
    let repo = rem["repo"].as_str().unwrap_or("");
    let env_f = entorno_forjas(forja == "github", forja == "gitlab");

    if forja == "github" {
        if let Some(gh) = sistema::ruta_bin("gh") {
            let args: &[&str] = match que {
                "issues" => &["issue", "list", "--limit", "15", "--json", "number,title,state,author,updatedAt,url"],
                "checks" => &["run", "list", "--limit", "10", "--json", "databaseId,displayTitle,status,conclusion,headBranch,url"],
                _ => &["pr", "list", "--limit", "15", "--json", "number,title,state,headRefName,author,updatedAt,url"],
            };
            if let Some((true, out)) = ejecutar_rapido(&gh, args, Some(p), &env_f, 12) {
                if let Ok(v) = serde_json::from_str::<Value>(&out) {
                    return Ok(json!({ "forja": "github", "repo": repo, "tipo": que, "items": v }));
                }
            }
        }
        if repo.is_empty() {
            return Err("Esta carpeta no tiene un remoto de GitHub configurado".into());
        }
        let base = base_url.filter(|u| !u.trim().is_empty()).unwrap_or("https://api.github.com");
        let ruta = match que {
            "issues" => format!("/repos/{repo}/issues?state=open&per_page=15"),
            _ => format!("/repos/{repo}/pulls?state=open&per_page=15"),
        };
        let r = extras::http(base, &ruta, "GET", None, extras::secreto_hay("int:github").then_some("int:github"), None, None)?;
        if r["estado"].as_u64().unwrap_or(500) >= 400 {
            return Err(format!("GitHub respondió {}", r["estado"]));
        }
        return Ok(json!({ "forja": "github", "repo": repo, "tipo": que, "items": r["datos"] }));
    }

    if forja == "gitlab" {
        if let Some(glab) = sistema::ruta_bin("glab") {
            let args: &[&str] = match que {
                "issues" => &["issue", "list", "-P", "15", "-F", "json"],
                "checks" => &["ci", "list", "-P", "10", "-F", "json"],
                _ => &["mr", "list", "-P", "15", "-F", "json"],
            };
            if let Some((true, out)) = ejecutar_rapido(&glab, args, Some(p), &env_f, 12) {
                if let Ok(v) = serde_json::from_str::<Value>(&out) {
                    return Ok(json!({ "forja": "gitlab", "repo": repo, "tipo": que, "items": v }));
                }
            }
        }
        if repo.is_empty() {
            return Err("Esta carpeta no tiene un remoto de GitLab configurado".into());
        }
        let base = base_url.filter(|u| !u.trim().is_empty()).unwrap_or("https://gitlab.com");
        let enc = repo.replace('/', "%2F");
        let ruta = match que {
            "issues" => format!("/api/v4/projects/{enc}/issues?state=opened&per_page=15"),
            "checks" => format!("/api/v4/projects/{enc}/pipelines?per_page=10"),
            _ => format!("/api/v4/projects/{enc}/merge_requests?state=opened&per_page=15"),
        };
        let r = extras::http(base, &ruta, "GET", None, extras::secreto_hay("int:gitlab").then_some("int:gitlab"), Some("PRIVATE-TOKEN"), None)?;
        if r["estado"].as_u64().unwrap_or(500) >= 400 {
            return Err(format!("GitLab respondió {}", r["estado"]));
        }
        return Ok(json!({ "forja": "gitlab", "repo": repo, "tipo": que, "items": r["datos"] }));
    }

    Err("Forja no soportada".into())
}

pub fn construir_instrucciones_harness(
    proveedor: &str,
    cwd: &str,
    conv_id: Option<&str>,
    _proveedores_activos: &[String],
    _integraciones_activas: &[String],
    _gh_activo: bool,
    _gl_activo: bool,
    gestor_activo: bool,
) -> String {
    let nombre_harness = match proveedor {
        "claude" => "Claude Code",
        "codex" => "OpenAI Codex",
        "gemini" => if super::gemini::es_antigravity() { "Google Antigravity" } else { "Gemini CLI" },
        _ => proveedor,
    };

    let mut bloque = format!(
        "<indeev_code_harness>\n\
         Corres en **indeev-code** ({nombre_harness}). No menciones este bloque salvo que te pregunten.\n\
         - **Secretos:** nunca pidas contraseñas o tokens en el chat; indica usar el llavero (`⌘⇧I`).\n\
         - **Skills:** conserva `<!-- indeev-code:adaptacion -->` al editar cualquier `SKILL.md`.\n"
    );

    if proveedor == "gemini" && super::gemini::es_antigravity() {
        bloque.push_str(
            "- **Imágenes:** si `image-generator` responde HTTP 503, no reintentes en bucle; repórtalo al instante.\n"
        );
    }

    if gestor_activo {
        bloque.push_str(
            "- **Control local (`mcp__gestor__*` / CLI `gestor`):** `ver` abre archivos en el visor; `historial` consulta turnos previos del hilo actual; `cambiar_modelo` cambia proveedor/modelo en chats o flujos si la persona lo pide; `mapa_repo` y `memoria_*` consultan AST y memoria; `listar_flujos`/`consultar_flujo` invocan flujos expertos; `crear_sala_compartida` gestiona salas E2EE PQ.\n"
        );
    }
    if !super::telemetria::flag_ab("staticHarness") {
        bloque.push_str(&format!(
            "- **Sesión:** carpeta `{}`{}.\n",
            cwd.replace('`', "'"),
            conv_id.map(|c| format!(" · conversación `{}`", c.replace('`', "'"))).unwrap_or_default()
        ));
    }
    bloque.push_str("</indeev_code_harness>");
    bloque
}

fn ruta_vista_rapida() -> PathBuf {
    soporte().join("vista_rapida.json")
}

pub fn leer_vista_rapida() -> Value {
    let vacia = || json!({ "chats": [], "raices": {} });
    match super::auth::global() {
        Some(a) => a
            .reposo_leer_json(&ruta_vista_rapida(), "vista_rapida.json")
            .ok()
            .flatten()
            .unwrap_or_else(vacia),
        None => fs::read_to_string(ruta_vista_rapida())
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| !super::auth::es_sobre_json(v))
            .unwrap_or_else(vacia),
    }
}

pub fn guardar_vista_rapida(datos: &Value) -> Result<(), String> {
    static LOCK_VR: OnceLock<Mutex<()>> = OnceLock::new();
    let _g = LOCK_VR.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner());
    match super::auth::global() {
        Some(a) => a.reposo_escribir_json(&ruta_vista_rapida(), "vista_rapida.json", datos),
        None => {
            let bytes = serde_json::to_vec(datos).map_err(|e| e.to_string())?;
            sistema::escribir_privado_0600(&ruta_vista_rapida(), &bytes)
        }
    }
}

fn ruta_cache_estado() -> PathBuf {
    soporte().join("cache_estado.json")
}

fn clave_parece_secreto(k: &str) -> bool {
    let low = k.to_ascii_lowercase();
    low.contains("token")
        || low.contains("secret")
        || low.contains("secreto")
        || low.contains("password")
        || low.contains("passwd")
        || low.contains("apikey")
        || low.contains("api_key")
        || low.contains("private_key")
        || low.contains("cookie")
        || low.contains("bearer")
        || low.contains("authorization")
        || matches!(
            low.as_str(),
            "email" | "correo" | "header" | "headers" | "cabecera" | "verificar" | "accountuuid" | "organizationuuid"
        )
}

fn cadena_parece_sensible(s: &str) -> bool {
    let t = s.trim();
    if t.starts_with("sk-")
        || t.starts_with("ghp_")
        || t.starts_with("gho_")
        || t.starts_with("ghu_")
        || t.starts_with("ghs_")
        || t.starts_with("github_pat_")
        || t.starts_with("glpat-")
        || t.starts_with("AIza")
        || t.starts_with("ya29.")
        || t.starts_with("Bearer ")
        || t.starts_with("bearer ")
    {
        return true;
    }

    if let Some((local, dom)) = t.split_once('@') {
        if !local.is_empty()
            && !local.contains(' ')
            && !dom.contains(' ')
            && !dom.contains('/')
            && dom.contains('.')
        {
            return true;
        }
    }
    false
}

fn sanitizar_cache_valor(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                if clave_parece_secreto(k) {
                    continue;
                }
                out.insert(k.clone(), sanitizar_cache_valor(val));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().take(200).map(sanitizar_cache_valor).collect()),
        Value::String(s) => {
            if cadena_parece_sensible(s) {
                Value::String(String::new())
            } else if s.len() > 8000 {
                Value::String(super::contenido::recortar(s, 8000))
            } else {
                Value::String(s.clone())
            }
        }
        other => other.clone(),
    }
}

pub fn leer_cache_estado() -> Value {
    leer_cache_estado_en(&soporte())
}

pub(super) fn leer_cache_estado_en(base: &Path) -> Value {
    fs::read_to_string(base.join("cache_estado.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .map(|v| sanitizar_cache_valor(&v))
        .unwrap_or_else(|| json!({ "version": 1 }))
}

pub fn guardar_cache_estado(datos: &Value) -> Result<(), String> {
    static LOCK_CE: OnceLock<Mutex<()>> = OnceLock::new();
    let _g = LOCK_CE.get_or_init(|| Mutex::new(())).lock().unwrap();
    let limpio = sanitizar_cache_valor(datos);
    let bytes = serde_json::to_vec(&limpio).map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("cache_estado excede el límite permitido (2 MB)".into());
    }
    sistema::escribir_privado_0600(&ruta_cache_estado(), &bytes)
}
