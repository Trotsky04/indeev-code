//! Registro, vínculo y validación de skills para cada CLI.

#![forbid(unsafe_code)]

use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::nuevos::{parsear_skill_canonica, slug_normalizado, tropicalizar_skill, MARCA_FIN, MARCA_INI};
use super::sistema;

const PROVEEDORES: [&str; 3] = ["claude", "codex", "gemini"];
pub const MAX_SKILL_BYTES: usize = 256 * 1024;

pub const MAX_GESTOR_SLIM_BYTES: usize = 1638;

pub const SKILL_GESTOR_SLIM: &str = "---\nname: gestor-de-chats\ndescription: \"Controla indeev-code desde el chat (mcp__gestor__* o CLI gestor).\"\n---\n\nPerfil slim; referencia completa: `gestor ayuda`.\n- Chats: `estado`, `abrir_chat`, `historial`, `ver`.\n- Flujos: `listar_flujos`, `consultar_flujo`, `crear_flujo`.\n- Contexto: `leer_rango`, `indice_traspaso`, `mapa_repo`, `memoria_*`.\n- Git: `git_estado|stage|commit|push|crear_pr` (sin force).\n- `terminal_*` exige bypassPermissions.\n- `cuotas_estado`, `agentes_acp_*`, `*_skill*`.\nConfirma lo irreversible; secretos sólo en el llavero (⌘⇧I).\n";

fn dir_skills(base: &Path, prov: &str) -> PathBuf {
    match prov {
        "claude" => base.join(".claude/skills"),
        "codex" => base.join(".agents/skills"),
        _ => base.join(".gemini/skills"),
    }
}

pub const MARCADOR_VINCULADA: &str = ".indeev-vinculada.json";

fn escribir_marcador_vinculada(dir: &Path, slug: &str, fuente: &Path) -> Result<(), String> {
    if es_symlink(dir) {
        return Err(format!("Rechazado: {} es un symlink", dir.display()));
    }
    let ruta = dir.join(MARCADOR_VINCULADA);
    if es_symlink(&ruta) {
        return Err(format!("Rechazado: {} es un symlink", ruta.display()));
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let cuerpo = json!({ "origen": "indeev-code", "nombre": slug, "fuente": fuente.to_string_lossy(), "vinculadaMs": ms });
    sistema::escribir_privado_0600(&ruta, cuerpo.to_string().as_bytes())
}

fn tiene_marcador_vinculada(dir: &Path) -> bool {
    let ruta = dir.join(MARCADOR_VINCULADA);
    let Ok(md) = fs::symlink_metadata(&ruta) else { return false };
    if md.file_type().is_symlink() || !md.is_file() || md.len() > 64 * 1024 {
        return false;
    }
    fs::read_to_string(&ruta)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["origen"] == "indeev-code")
}

fn enviar_skill_a_papelera(dir: &Path, raiz_verificada: &Path) -> Result<&'static str, String> {
    let canon = fs::canonicalize(dir).map_err(|e| e.to_string())?;
    let canon_raiz = fs::canonicalize(raiz_verificada).map_err(|e| e.to_string())?;
    if !canon.starts_with(&canon_raiz) || canon == canon_raiz {
        return Err(format!("Rechazado: {} sale de {}", canon.display(), canon_raiz.display()));
    }
    #[cfg(not(test))]
    {
        if trash::delete(&canon).is_ok() {
            return Ok("papelera");
        }
    }
    fs::remove_dir_all(&canon).map_err(|e| e.to_string())?;
    Ok("eliminada")
}

fn rel_skills(prov: &str) -> &'static str {
    match prov {
        "claude" => ".claude/skills",
        "codex" => ".agents/skills",
        _ => ".gemini/skills",
    }
}

fn es_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

pub fn slug_skill_seguro(nombre: &str) -> Result<String, String> {
    let s = slug_normalizado(nombre);
    if s.is_empty() || s.len() > 64 || s.contains("..") {
        return Err("Nombre de skill inválido (letras, números, `-`/`_`, máx. 64 caracteres)".into());
    }
    Ok(s)
}

pub(crate) fn raiz_skills_segura(base: &Path, raiz: &Path, crear: bool) -> Result<Option<PathBuf>, String> {
    let canon_base = fs::canonicalize(base).map_err(|_| format!("No existe la carpeta base {}", base.display()))?;
    let rel = raiz.strip_prefix(base).map_err(|_| format!("{} no cuelga de {}", raiz.display(), base.display()))?;
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        if !matches!(comp, std::path::Component::Normal(_)) {
            return Err(format!("Ruta de skills inválida: {}", raiz.display()));
        }
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                let destino = fs::canonicalize(&cur).map_err(|_| format!("Rechazado: {} es un symlink roto", cur.display()))?;
                if !destino.starts_with(&canon_base) || !destino.is_dir() {
                    return Err(format!(
                        "Rechazado: {} es un symlink que sale de {} (→ {})",
                        cur.display(),
                        canon_base.display(),
                        destino.display()
                    ));
                }
            }
            Ok(m) if !m.is_dir() => return Err(format!("Rechazado: {} no es una carpeta", cur.display())),
            Ok(_) => {}
            Err(_) if crear => {}
            Err(_) => return Ok(None),
        }
    }
    if crear {
        fs::create_dir_all(raiz).map_err(|e| e.to_string())?;
    }
    let canon_raiz = fs::canonicalize(raiz).map_err(|e| e.to_string())?;
    if !canon_raiz.starts_with(&canon_base) || canon_raiz == canon_base {
        return Err(format!("Rechazado: la carpeta de skills {} sale de {}", canon_raiz.display(), canon_base.display()));
    }
    Ok(Some(raiz.to_path_buf()))
}

pub(crate) fn escribir_skill_seguro(base: &Path, raiz_prov: &Path, slug: &str, contenido: &str) -> Result<PathBuf, String> {
    raiz_skills_segura(base, raiz_prov, true)?;
    let dir = raiz_prov.join(slug);
    if es_symlink(&dir) {
        return Err(format!("Rechazado: {} es un symlink (no se escribe a través de enlaces)", dir.display()));
    }
    let arch = dir.join("SKILL.md");
    if es_symlink(&arch) {
        return Err(format!("Rechazado: {} es un symlink", arch.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    sistema::escribir_privado_0600(&arch, contenido.as_bytes())?;
    Ok(arch)
}

fn leer_skill_seguro(arch: &Path) -> Result<String, String> {
    if let Some(dir) = arch.parent() {
        if es_symlink(dir) {
            return Err(format!("Rechazado: {} es un symlink", dir.display()));
        }
    }
    let md = fs::symlink_metadata(arch).map_err(|_| format!("No existe {}", arch.display()))?;
    if md.file_type().is_symlink() || !md.is_file() {
        return Err(format!("Rechazado: {} no es un archivo regular", arch.display()));
    }
    if md.len() as usize > MAX_SKILL_BYTES {
        return Err(format!("SKILL.md excede {} KB", MAX_SKILL_BYTES / 1024));
    }
    fs::read_to_string(arch).map_err(|e| e.to_string())
}

fn tokens_estimados(s: &str) -> usize {
    s.len().div_ceil(4)
}

fn tokens_frontmatter(nombre: &str, descripcion: &str) -> usize {
    tokens_estimados(&format!("name: {nombre}\ndescription: {descripcion}"))
}

pub fn ruta_info_exclude(cwd: &Path) -> Result<PathBuf, String> {
    let git = sistema::ruta_bin("git").ok_or("No encontré Git instalado")?;
    let mut cmd = Command::new(git);
    super::git_studio::endurecer_comando_git(&mut cmd, true);
    let out = cmd
        .args(["rev-parse", "--git-path", "info/exclude"])
        .current_dir(cwd)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("La carpeta no es un repositorio Git".into());
    }
    let rel = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if rel.is_empty() || rel.contains('\n') {
        return Err("Ruta de exclusión Git inválida".into());
    }
    let p = PathBuf::from(&rel);
    Ok(if p.is_absolute() { p } else { cwd.join(p) })
}

pub fn actualizar_exclude_git(cwd: &Path, slug: &str, proveedores: &[&str], quitar: bool) -> Result<Option<PathBuf>, String> {
    let slug = slug_skill_seguro(slug)?;
    let ruta = match ruta_info_exclude(cwd) {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };
    if es_symlink(&ruta) {
        return Err(format!("Rechazado: {} es un symlink", ruta.display()));
    }
    let lineas_nuevas: Vec<String> = proveedores.iter().map(|p| format!("{}/{slug}/", rel_skills(p))).collect();
    if lineas_nuevas.iter().any(|l| l.contains('\n') || l.contains('\r') || l.starts_with('!') || l.starts_with('#')) {
        return Err("Línea de exclusión inválida".into());
    }

    let actual = match fs::symlink_metadata(&ruta) {
        Ok(_) => fs::read_to_string(&ruta).map_err(|e| format!("No se pudo leer {} ({e}); no se modifica", ruta.display()))?,
        Err(_) => String::new(),
    };
    let mut lineas: Vec<String> = actual.lines().map(str::to_owned).collect();
    let antes = lineas.clone();
    if quitar {
        lineas.retain(|l| !lineas_nuevas.contains(&l.trim().to_owned()));
    } else {
        for l in &lineas_nuevas {
            if !lineas.iter().any(|x| x.trim() == l) {
                lineas.push(l.clone());
            }
        }
    }
    if lineas != antes {
        if let Some(d) = ruta.parent() {
            if es_symlink(d) {
                return Err(format!("Rechazado: {} es un symlink", d.display()));
            }
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut txt = lineas.join("\n");
        txt.push('\n');
        sistema::escribir_atomico(&ruta, txt.as_bytes())?;
    }
    Ok(Some(ruta))
}

fn proveedores_validos(p: &[String]) -> Vec<&'static str> {
    if p.is_empty() {
        return PROVEEDORES.to_vec();
    }
    PROVEEDORES.iter().copied().filter(|x| p.iter().any(|y| y == x)).collect()
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct InputSkillNativa {
    pub ambito: String,
    pub cwd: Option<String>,
    pub nombre: String,
    pub descripcion: String,
    pub cuerpo: String,
    pub proveedores: Vec<String>,
    #[serde(alias = "excluir_git")]
    pub excluir_git: bool,
}

pub(crate) fn mismo_inodo(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(m1), Ok(m2)) => m1.dev() == m2.dev() && m1.ino() == m2.ino(),
        _ => false,
    }
}

pub(crate) fn vetar_raiz_proyecto(canon: &Path, home_base: &Path) -> Result<(), String> {
    let canon_de = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let coincide = |r: &Path| canon_de(r) == *canon || r == canon || mismo_inodo(r, canon);
    let homes = [home_base.to_path_buf(), sistema::home()];
    if homes.iter().any(|h| coincide(h)) {
        return Err("No se puede registrar una skill de ámbito «proyecto» sobre la carpeta personal ($HOME); usa ámbito «global».".into());
    }
    let sistema_raices = [PathBuf::from("/"), PathBuf::from("/Users"), PathBuf::from("/tmp"), PathBuf::from("/private/tmp"), std::env::temp_dir()];
    if sistema_raices.iter().any(|r| coincide(r)) {
        return Err(format!(
            "No se puede usar {} como proyecto para una skill de ámbito «proyecto»; elige la carpeta real del proyecto.",
            canon.display()
        ));
    }
    if coincide(&sistema::soporte()) {
        return Err("No se puede usar la carpeta de soporte de indeev-code como proyecto de una skill.".into());
    }
    Ok(())
}

fn ancestro_existente(p: &Path, tope: &Path) -> Option<PathBuf> {
    p.ancestors().take_while(|a| a.starts_with(tope)).find(|a| fs::symlink_metadata(a).is_ok()).map(Path::to_path_buf)
}

fn vetar_skills_globales(base: &Path, home_base: &Path) -> Result<(), String> {
    let homes = [home_base.to_path_buf(), sistema::home()];
    for p in PROVEEDORES {
        let Some(local) = ancestro_existente(&dir_skills(base, p), base) else { continue };
        for h in &homes {
            if mismo_inodo(&local, h) || mismo_inodo(&local, &dir_skills(h, p)) {
                return Err(format!(
                    "Rechazado: la carpeta de skills de proyecto {} es la carpeta global de skills o la carpeta personal; usa ámbito «global».",
                    local.display()
                ));
            }
        }
    }
    Ok(())
}

fn raices_redirigidas_por_git(raiz: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let dot = raiz.join(".git");
    let Ok(md) = fs::symlink_metadata(&dot) else { return out };
    let gitdir = if md.is_file() {
        let Ok(txt) = fs::read_to_string(&dot) else { return out };
        let Some(cruda) = txt.lines().find_map(|l| l.strip_prefix("gitdir:")).map(str::trim) else { return out };
        let g = if Path::new(cruda).is_absolute() { PathBuf::from(cruda) } else { raiz.join(cruda) };
        if let Some(padre) = g.parent() {
            out.push(padre.to_path_buf());
        }
        g
    } else {
        dot.clone()
    };

    if let Ok(c) = fs::read_to_string(gitdir.join("commondir")) {
        let c = c.trim();
        let comun = if Path::new(c).is_absolute() { PathBuf::from(c) } else { gitdir.join(c) };
        if let Some(padre) = fs::canonicalize(&comun).ok().and_then(|x| x.parent().map(Path::to_path_buf)) {
            out.push(padre);
        }
    }
    if let Some(gitb) = sistema::ruta_bin("git") {
        for cfg in [gitdir.join("config"), gitdir.join("config.worktree")] {
            if !cfg.is_file() {
                continue;
            }
            let o = Command::new(&gitb)
                .args(["config", "--file"])
                .arg(&cfg)
                .args(["--get", "core.worktree"])
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .output();
            if let Ok(o) = o {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_owned();
                if o.status.success() && !v.is_empty() {
                    out.push(if Path::new(&v).is_absolute() { PathBuf::from(v) } else { gitdir.join(v) });
                }
            }
        }
    }
    out
}

fn base_de(ambito: &str, cwd: Option<&str>, home_base: &Path) -> Result<PathBuf, String> {
    match ambito {
        "global" => Ok(home_base.to_path_buf()),
        "proyecto" | "" => {
            let c = cwd.filter(|c| !c.trim().is_empty()).ok_or("Ámbito proyecto requiere `cwd`")?;
            let raiz = PathBuf::from(sistema::raiz_proyecto(&sistema::normalizar_ruta(c)));
            let canon = fs::canonicalize(&raiz).map_err(|_| format!("No existe la carpeta del proyecto: {}", raiz.display()))?;
            if !canon.is_dir() {
                return Err("El `cwd` del proyecto no es una carpeta".into());
            }
            vetar_raiz_proyecto(&canon, home_base)?;

            for alt in raices_redirigidas_por_git(&canon) {
                if fs::metadata(&alt).is_ok() {
                    vetar_raiz_proyecto(&alt, home_base)
                        .map_err(|e| format!("El `.git` de {} redirige la raíz del repositorio a una carpeta vetada: {e}", canon.display()))?;
                }
            }
            vetar_skills_globales(&canon, home_base)?;
            Ok(canon)
        }
        otro => Err(format!("Ámbito inválido «{otro}» (proyecto | global)")),
    }
}

pub fn registrar_skill_nativa(input: InputSkillNativa) -> Result<Value, String> {
    registrar_skill_nativa_en(&sistema::home(), input)
}

pub fn registrar_skill_nativa_en(home_base: &Path, input: InputSkillNativa) -> Result<Value, String> {
    let slug = slug_skill_seguro(&input.nombre)?;
    let desc = input.descripcion.replace(['\n', '\r'], " ").trim().to_owned();
    if desc.is_empty() {
        return Err("La descripción es obligatoria: indica cuándo debe activarse la skill.".into());
    }
    if desc.len() > 1024 || input.cuerpo.len() > MAX_SKILL_BYTES || input.cuerpo.contains('\0') {
        return Err("Descripción (máx. 1024) o cuerpo (máx. 256 KB) inválidos".into());
    }
    let ambito = if input.ambito.is_empty() { "proyecto" } else { input.ambito.as_str() };
    let base = base_de(ambito, input.cwd.as_deref(), home_base)?;
    let provs = proveedores_validos(&input.proveedores);
    if provs.is_empty() {
        return Err("Proveedores inválidos (claude | codex | gemini)".into());
    }
    let sk = parsear_skill_canonica(&slug, &format!("---\nname: {slug}\ndescription: {}\n---\n\n{}", super::extras::escalar_yaml_doble(&desc), input.cuerpo));
    let mut rutas = Vec::new();
    let mut vistas: Vec<PathBuf> = Vec::new();
    for p in &provs {
        let raiz = dir_skills(&base, p);
        if let Ok(c) = fs::canonicalize(&raiz) {
            if vistas.contains(&c) {
                continue;
            }
            vistas.push(c);
        }
        let arch = escribir_skill_seguro(&base, &raiz, &slug, &tropicalizar_skill(p, &sk))?;
        rutas.push(arch.to_string_lossy().into_owned());
    }
    let exclude = if input.excluir_git && ambito != "global" { actualizar_exclude_git(&base, &slug, &provs, false)? } else { None };
    Ok(json!({
        "ok": true,
        "slug": slug,
        "ambito": ambito,
        "base": base.to_string_lossy(),
        "rutasEscritas": rutas,
        "tokensFrontmatterEstimados": tokens_frontmatter(&slug, &desc),
        "tokensCuerpoEstimados": tokens_estimados(&sk.cuerpo),
        "excluidoGit": exclude.is_some(),
        "excludeRuta": exclude.map(|p| p.to_string_lossy().into_owned()),
    }))
}

pub fn vincular_skill_proyecto(nombre: &str, cwd: &str, proveedores: &[String], excluir_git: bool, desvincular: bool) -> Result<Value, String> {
    vincular_skill_proyecto_en(&sistema::home(), nombre, cwd, proveedores, excluir_git, desvincular)
}

pub fn vincular_skill_proyecto_en(
    home_base: &Path,
    nombre: &str,
    cwd: &str,
    proveedores: &[String],
    excluir_git: bool,
    desvincular: bool,
) -> Result<Value, String> {
    let slug = slug_skill_seguro(nombre)?;
    let base = base_de("proyecto", Some(cwd), home_base)?;
    if fs::canonicalize(home_base).is_ok_and(|h| h == base) {
        return Err("El proyecto no puede ser la carpeta personal".into());
    }
    let provs = proveedores_validos(proveedores);
    if desvincular {
        let mut objetivos: Vec<(PathBuf, PathBuf)> = Vec::new();
        for p in &provs {
            let Some(raiz) = raiz_skills_segura(&base, &dir_skills(&base, p), false)? else { continue };
            let dir = raiz.join(&slug);
            let Ok(m) = fs::symlink_metadata(&dir) else { continue };
            if m.file_type().is_symlink() || !m.is_dir() || !tiene_marcador_vinculada(&dir) {
                return Err(format!(
                    "La skill «{slug}» no fue vinculada por indeev-code; elimínala manualmente si deseas borrarla del repositorio."
                ));
            }
            objetivos.push((dir, raiz));
        }
        let mut quitadas = Vec::new();
        let mut destino = Vec::new();
        for (dir, raiz) in objetivos {
            if fs::symlink_metadata(&dir).is_err() {
                continue;
            }
            destino.push(enviar_skill_a_papelera(&dir, &raiz)?);
            quitadas.push(dir.to_string_lossy().into_owned());
        }
        let _ = actualizar_exclude_git(&base, &slug, &provs, true);
        return Ok(json!({ "ok": true, "slug": slug, "desvinculada": true, "rutasEliminadas": quitadas, "destino": destino }));
    }

    let (texto, origen) = PROVEEDORES
        .iter()
        .chain(std::iter::once(&"codex-legacy"))
        .find_map(|p| {
            let arch = if *p == "codex-legacy" { home_base.join(".codex/skills").join(&slug).join("SKILL.md") } else { dir_skills(home_base, p).join(&slug).join("SKILL.md") };
            leer_skill_seguro(&arch).ok().map(|t| (t, arch))
        })
        .ok_or_else(|| format!("No encontré la skill global «{slug}» (o es un symlink)"))?;
    let sk = parsear_skill_canonica(&slug, &texto);

    for p in &provs {
        let dir = dir_skills(&base, p).join(&slug);
        if fs::symlink_metadata(&dir).is_ok() && (es_symlink(&dir) || !tiene_marcador_vinculada(&dir)) {
            return Err(format!(
                "Ya existe una skill propia del repositorio en «{}» sin marca de vinculación; no se sobrescribirá.",
                dir.display()
            ));
        }
    }
    let mut rutas = Vec::new();
    for p in &provs {
        let arch = escribir_skill_seguro(&base, &dir_skills(&base, p), &slug, &tropicalizar_skill(p, &sk))?;
        if let Some(dir) = arch.parent() {
            escribir_marcador_vinculada(dir, &slug, &origen)?;
        }
        rutas.push(arch.to_string_lossy().into_owned());
    }
    let exclude = if excluir_git { actualizar_exclude_git(&base, &slug, &provs, false)? } else { None };
    Ok(json!({
        "ok": true,
        "slug": slug,
        "origen": origen.to_string_lossy(),
        "rutasEscritas": rutas,
        "excluidoGit": exclude.is_some(),
        "tokensFrontmatterEstimados": tokens_frontmatter(&slug, &sk.descripcion),
    }))
}

pub fn validar_skill_nativa(ruta_o_nombre: &str, cwd: Option<&str>) -> Result<Value, String> {
    validar_skill_nativa_en(&sistema::home(), ruta_o_nombre, cwd)
}

pub fn validar_skill_nativa_en(home_base: &Path, ruta_o_nombre: &str, cwd: Option<&str>) -> Result<Value, String> {
    let entrada = sistema::normalizar_ruta(ruta_o_nombre.trim());
    let p = PathBuf::from(&entrada);
    let arch = if p.is_absolute() {
        if p.file_name().is_some_and(|n| n == "SKILL.md") {
            p
        } else {
            p.join("SKILL.md")
        }
    } else {
        let slug = slug_skill_seguro(&entrada)?;
        let mut candidatas: Vec<PathBuf> = Vec::new();
        if let Some(c) = cwd.filter(|c| !c.trim().is_empty()) {
            if let Ok(b) = base_de("proyecto", Some(c), home_base) {
                candidatas.extend(PROVEEDORES.iter().map(|pr| dir_skills(&b, pr).join(&slug).join("SKILL.md")));
            }
        }
        candidatas.extend(PROVEEDORES.iter().map(|pr| dir_skills(home_base, pr).join(&slug).join("SKILL.md")));
        candidatas.into_iter().find(|a| fs::symlink_metadata(a).is_ok()).ok_or_else(|| format!("No encontré la skill «{slug}»"))?
    };
    let texto = leer_skill_seguro(&arch)?;
    let (nombre_fm, desc_fm) = super::extras::frontmatter(&texto);
    let mut errores: Vec<String> = Vec::new();
    let mut advertencias: Vec<String> = Vec::new();
    if !texto.trim_start().starts_with("---") {
        errores.push("Falta el frontmatter YAML (`---`)".into());
    }
    let nombre = nombre_fm.clone().unwrap_or_default();
    let descripcion = desc_fm.clone().unwrap_or_default();
    if nombre.trim().is_empty() {
        errores.push("Falta `name` en el frontmatter".into());
    } else if let Some(dir) = arch.parent().and_then(|d| d.file_name()) {
        if slug_normalizado(&dir.to_string_lossy()) != slug_normalizado(&nombre) {
            advertencias.push(format!("`name` ({nombre}) no coincide con la carpeta ({})", dir.to_string_lossy()));
        }
    }
    if descripcion.trim().is_empty() {
        errores.push("Falta `description` en el frontmatter".into());
    } else if descripcion.len() > 1024 {
        errores.push("`description` excede 1024 caracteres".into());
    }
    let (ini, fin) = (texto.find(MARCA_INI), texto.find(MARCA_FIN));
    let bloque = match (ini, fin) {
        (Some(i), Some(f)) if i < f && texto.matches(MARCA_INI).count() == 1 && texto.matches(MARCA_FIN).count() == 1 => "integro",
        (None, None) => "ausente",
        _ => {
            errores.push("Bloque `<!-- indeev-code:adaptacion -->` roto (marcas desbalanceadas o desordenadas)".into());
            "roto"
        }
    };
    let secretos = super::telemetria::sanitizar_texto_telemetria(&texto) != texto;
    if secretos {
        errores.push("Posibles secretos en claro detectados por el Secret Scrubber".into());
    }
    let sk = parsear_skill_canonica(&nombre, &texto);
    let tokens_fm = tokens_frontmatter(&nombre, &descripcion);
    if tokens_fm > 300 {
        advertencias.push(format!("Frontmatter extenso (~{tokens_fm} tokens en el catálogo de cada turno)"));
    }
    Ok(json!({
        "valido": errores.is_empty(),
        "ruta": arch.to_string_lossy(),
        "nombre": nombre,
        "descripcion": descripcion,
        "bytes": texto.len(),
        "tokensFrontmatter": tokens_fm,
        "tokensCuerpo": tokens_estimados(&sk.cuerpo),
        "bloqueAdaptacion": bloque,
        "secretosDetectados": secretos,
        "errores": errores,
        "advertencias": advertencias,
    }))
}

pub fn contenido_skill_gestor(completa: &str) -> &str {
    if modo_gestor_skill() == "completo" {
        completa
    } else {
        SKILL_GESTOR_SLIM
    }
}

pub fn modo_gestor_skill() -> String {
    sistema::cargar_datos()
        .otros
        .get("modoGestorSkill")
        .and_then(Value::as_str)
        .filter(|m| matches!(*m, "slim" | "completo"))
        .unwrap_or("slim")
        .to_owned()
}

pub fn mcp_permitido_en_proyecto(spec: &Value, cwd: &str) -> bool {
    let lista = spec.get("proyectosPermitidos").and_then(Value::as_array);
    if lista.is_some_and(|a| a.iter().filter_map(Value::as_str).all(|s| s.trim().is_empty())) {
        return false;
    }
    let mut permitidos: Vec<String> = lista
        .map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    if let Some(c) = spec.get("cwd").and_then(Value::as_str).filter(|c| !c.trim().is_empty()) {
        permitidos.push(c.to_owned());
    }
    if permitidos.is_empty() {
        return true;
    }
    let canon = |s: &str| fs::canonicalize(sistema::normalizar_ruta(s)).unwrap_or_else(|_| PathBuf::from(sistema::normalizar_ruta(s)));
    let actual = canon(cwd);
    permitidos.iter().any(|p| actual.starts_with(canon(p)))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(etq: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!(
            "indeev_skills_{etq}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        fs::create_dir_all(&d).unwrap();
        Tmp(fs::canonicalize(&d).unwrap())
    }
    fn git(dir: &Path, args: &[&str]) {
        let g = sistema::ruta_bin("git").expect("git requerido en macOS");
        let st = Command::new(g)
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
    }

    #[test]
    fn registrar_vincular_validar_y_exclude_idempotente_con_worktree() {
        let _s = sistema::SoporteAislado::nuevo("skills_nativas");
        let t = tmp("reg");
        let home = t.0.join("home");
        let repo = t.0.join("repo");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@indeev.local"]);
        git(&repo, &["config", "user.name", "T"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("a"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "i"]);
        let input = InputSkillNativa {
            ambito: "proyecto".into(),
            cwd: Some(repo.to_string_lossy().into()),
            nombre: "Revisión de Código".into(),
            descripcion: "Usar al revisar diffs".into(),
            cuerpo: "# Pasos\n1. Lee el diff.\n".into(),
            proveedores: vec![],
            excluir_git: true,
        };

        for _ in 0..3 {
            let r = registrar_skill_nativa_en(&home, input.clone()).unwrap();
            assert_eq!(r["slug"], "revisi-n-de-c-digo");
            assert_eq!(r["rutasEscritas"].as_array().unwrap().len(), 3);
            assert!(r["tokensFrontmatterEstimados"].as_u64().unwrap() > 0);
        }
        let excl = fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
        for rel in [".claude/skills/revisi-n-de-c-digo/", ".agents/skills/revisi-n-de-c-digo/", ".gemini/skills/revisi-n-de-c-digo/"] {
            assert_eq!(excl.lines().filter(|l| l.trim() == rel).count(), 1, "{rel} una sola vez");
        }
        let arch = repo.join(".claude/skills/revisi-n-de-c-digo/SKILL.md");
        assert_eq!(fs::metadata(&arch).unwrap().permissions().mode() & 0o777, 0o600);
        let txt = fs::read_to_string(&arch).unwrap();
        assert!(txt.contains(MARCA_INI) && txt.contains(MARCA_FIN), "conserva el bloque de adaptación");
        let v = validar_skill_nativa_en(&home, &arch.to_string_lossy(), None).unwrap();
        assert_eq!(v["valido"], true, "{v}");
        assert_eq!(v["bloqueAdaptacion"], "integro");

        let wt = t.0.join("wt");
        git(&repo, &["worktree", "add", "-q", &wt.to_string_lossy(), "-b", "rama-wt"]);
        let r = registrar_skill_nativa_en(&home, InputSkillNativa { cwd: Some(wt.to_string_lossy().into()), ..input.clone() }).unwrap();
        assert_eq!(r["excluidoGit"], true);
        let excl2 = fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
        assert_eq!(excl2.lines().filter(|l| l.trim() == ".claude/skills/revisi-n-de-c-digo/").count(), 1);

        registrar_skill_nativa_en(&home, InputSkillNativa { ambito: "global".into(), cwd: None, nombre: "global-x".into(), ..input.clone() }).unwrap();
        let vi = vincular_skill_proyecto_en(&home, "global-x", &repo.to_string_lossy(), &[], true, false).unwrap();
        assert_eq!(vi["rutasEscritas"].as_array().unwrap().len(), 3);
        assert!(repo.join(".gemini/skills/global-x/SKILL.md").is_file());
        vincular_skill_proyecto_en(&home, "global-x", &repo.to_string_lossy(), &[], true, true).unwrap();
        assert!(!repo.join(".gemini/skills/global-x").exists());
        assert!(!fs::read_to_string(repo.join(".git/info/exclude")).unwrap().contains("global-x"));
    }

    #[test]
    fn symlinks_slug_largo_secretos_y_bloque_roto_se_rechazan() {
        let _s = sistema::SoporteAislado::nuevo("skills_alcance");
        let t = tmp("h4");
        let home = t.0.join("home");
        let proy = t.0.join("proy");
        let ajeno = t.0.join("ajeno");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(proy.join(".claude/skills")).unwrap();
        fs::create_dir_all(&ajeno).unwrap();

        std::os::unix::fs::symlink(&ajeno, proy.join(".claude/skills/trampa")).unwrap();
        let input = InputSkillNativa { ambito: "proyecto".into(), cwd: Some(proy.to_string_lossy().into()), nombre: "trampa".into(), descripcion: "d".into(), cuerpo: "c".into(), proveedores: vec!["claude".into()], excluir_git: false };
        assert!(registrar_skill_nativa_en(&home, input).is_err());
        assert!(!ajeno.join("SKILL.md").exists(), "nada escrito en el destino del symlink");

        fs::write(ajeno.join("secreto.md"), "---\nname: x\ndescription: y\n---\n").unwrap();
        fs::create_dir_all(proy.join(".claude/skills/leer")).unwrap();
        std::os::unix::fs::symlink(ajeno.join("secreto.md"), proy.join(".claude/skills/leer/SKILL.md")).unwrap();
        assert!(validar_skill_nativa_en(&home, &proy.join(".claude/skills/leer/SKILL.md").to_string_lossy(), None).is_err());

        assert_eq!(slug_skill_seguro(&"a".repeat(65)).unwrap().len(), 64, "slug truncado a 64");
        assert!(slug_skill_seguro("../..").is_err());
        assert!(slug_skill_seguro(&"a".repeat(64)).is_ok());
        assert!(slug_normalizado(&"b".repeat(200)).len() <= 64, "slug_normalizado acota a 64");

        let d = proy.join(".claude/skills/mala");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("SKILL.md"), format!("---\nname: mala\ndescription: d\n---\napi_key=sk-ant-{}\n{MARCA_INI}\nsin fin\n", "x".repeat(40))).unwrap();
        let v = validar_skill_nativa_en(&home, &d.to_string_lossy(), None).unwrap();
        assert_eq!(v["valido"], false);
        assert_eq!(v["secretosDetectados"], true);
        assert_eq!(v["bloqueAdaptacion"], "roto");
    }

    #[test]
    fn raiz_de_skills_symlink_fuera_del_proyecto_se_rechaza() {
        let _s = sistema::SoporteAislado::nuevo("skills_vinculo");
        let t = tmp("r3");
        let home = t.0.join("home");
        let ajeno = t.0.join("ajeno");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(ajeno.join("victima")).unwrap();
        fs::write(ajeno.join("victima/SKILL.md"), "NO-TOCAR").unwrap();
        let input = |proy: &Path, nombre: &str| InputSkillNativa {
            ambito: "proyecto".into(),
            cwd: Some(proy.to_string_lossy().into()),
            nombre: nombre.into(),
            descripcion: "d".into(),
            cuerpo: "c".into(),
            proveedores: vec!["claude".into()],
            excluir_git: false,
        };

        let p1 = t.0.join("p1");
        fs::create_dir_all(p1.join(".claude")).unwrap();
        std::os::unix::fs::symlink(&ajeno, p1.join(".claude/skills")).unwrap();
        let e = registrar_skill_nativa_en(&home, input(&p1, "nueva")).unwrap_err();
        assert!(e.contains("sale de"), "{e}");
        assert!(!ajeno.join("nueva").exists(), "nada escrito fuera del proyecto");

        assert!(vincular_skill_proyecto_en(&home, "victima", &p1.to_string_lossy(), &["claude".into()], false, true).is_err());
        assert_eq!(fs::read_to_string(ajeno.join("victima/SKILL.md")).unwrap(), "NO-TOCAR");

        let p2 = t.0.join("p2");
        fs::create_dir_all(&p2).unwrap();
        std::os::unix::fs::symlink(&ajeno, p2.join(".claude")).unwrap();
        assert!(registrar_skill_nativa_en(&home, input(&p2, "otra")).is_err());
        assert!(!ajeno.join("skills").exists());
        assert!(raiz_skills_segura(&p2, &p2.join(".claude/skills"), false).is_err());

        let p3 = t.0.join("p3");
        fs::create_dir_all(p3.join(".claude/skills")).unwrap();
        fs::create_dir_all(p3.join(".agents")).unwrap();
        std::os::unix::fs::symlink(p3.join(".claude/skills"), p3.join(".agents/skills")).unwrap();
        let r = registrar_skill_nativa_en(&home, InputSkillNativa { proveedores: vec!["claude".into(), "codex".into()], ..input(&p3, "alias") }).unwrap();
        assert_eq!(r["rutasEscritas"].as_array().unwrap().len(), 1, "misma raíz canónica ⇒ una sola escritura: {r}");
        assert!(p3.join(".claude/skills/alias/SKILL.md").is_file());

        let p4 = t.0.join("p4");
        fs::create_dir_all(&p4).unwrap();
        assert_eq!(raiz_skills_segura(&p4, &p4.join(".gemini/skills"), false).unwrap(), None);
    }

    #[test]
    fn vincular_no_sobrescribe_skill_propia_sin_marcador() {
        let _s = sistema::SoporteAislado::nuevo("skills_hd");
        let t = tmp("hd");
        let home = t.0.join("home");
        let proy = t.0.join("proy");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(proy.join(".claude/skills/mi-skill")).unwrap();
        let propia = proy.join(".claude/skills/mi-skill/SKILL.md");
        fs::write(&propia, "---\nname: mi-skill\ndescription: propia del repo\n---\nNO-TOCAR\n").unwrap();
        let input = InputSkillNativa {
            ambito: "global".into(),
            cwd: None,
            nombre: "mi-skill".into(),
            descripcion: "global".into(),
            cuerpo: "cuerpo global".into(),
            proveedores: vec![],
            excluir_git: false,
        };
        registrar_skill_nativa_en(&home, input.clone()).unwrap();
        let ps = proy.to_string_lossy().into_owned();
        let e = vincular_skill_proyecto_en(&home, "mi-skill", &ps, &[], false, false).unwrap_err();
        assert!(e.contains("sin marca de vinculación"), "{e}");
        assert!(fs::read_to_string(&propia).unwrap().contains("NO-TOCAR"), "SKILL.md propio intacto");
        assert!(!proy.join(".claude/skills/mi-skill").join(MARCADOR_VINCULADA).exists(), "sin marcador creado");
        assert!(!proy.join(".gemini/skills/mi-skill").exists(), "todo-o-nada: ningún otro proveedor escrito");
        assert!(vincular_skill_proyecto_en(&home, "mi-skill", &ps, &[], false, true).is_err());
        assert!(propia.exists(), "desvincular tampoco la toca");

        registrar_skill_nativa_en(&home, InputSkillNativa { nombre: "otra".into(), ..input }).unwrap();
        vincular_skill_proyecto_en(&home, "otra", &ps, &[], false, false).unwrap();
        vincular_skill_proyecto_en(&home, "otra", &ps, &[], false, false).expect("re-vincular idempotente");
        assert!(proy.join(".claude/skills/otra").join(MARCADOR_VINCULADA).is_file());
    }

    #[test]
    fn gestor_slim_mide_menos_de_1638_bytes_en_cada_proveedor() {
        assert!(SKILL_GESTOR_SLIM.len() <= MAX_GESTOR_SLIM_BYTES, "slim canónico {} B", SKILL_GESTOR_SLIM.len());
        let sk = parsear_skill_canonica("gestor-de-chats", SKILL_GESTOR_SLIM);
        for p in PROVEEDORES {
            let t = tropicalizar_skill(p, &sk);
            assert!(t.len() <= MAX_GESTOR_SLIM_BYTES, "{p}: {} B", t.len());
            assert!(t.contains("gestor ayuda") && t.contains(MARCA_INI));
        }
    }

    #[test]
    fn alcance_mcp_por_proyecto() {
        let t = tmp("mcp");
        let a = t.0.join("a");
        let b = t.0.join("b");
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(&b).unwrap();
        let spec = json!({ "command": "x", "proyectosPermitidos": [a.to_string_lossy()] });
        assert!(mcp_permitido_en_proyecto(&spec, &a.join("sub").to_string_lossy()));
        assert!(!mcp_permitido_en_proyecto(&spec, &b.to_string_lossy()));
        assert!(mcp_permitido_en_proyecto(&json!({ "command": "x" }), &b.to_string_lossy()));
    }

    #[test]
    fn mcp_lista_vacia_explicita_no_permite_ningun_proyecto() {
        let t = tmp("mcp_vacia");
        let a = t.0.join("a");
        fs::create_dir_all(&a).unwrap();
        let c = a.to_string_lossy().into_owned();
        assert!(!mcp_permitido_en_proyecto(&json!({ "command": "x", "proyectosPermitidos": [] }), &c));
        assert!(!mcp_permitido_en_proyecto(&json!({ "command": "x", "proyectosPermitidos": [""] }), &c));
        assert!(!mcp_permitido_en_proyecto(&json!({ "command": "x", "proyectosPermitidos": [], "cwd": c }), &c), "vacía explícita manda");
        assert!(mcp_permitido_en_proyecto(&json!({ "command": "x", "proyectosPermitidos": null }), &c));
        assert!(mcp_permitido_en_proyecto(&json!({ "command": "x" }), &c));
    }

    #[test]
    fn exclude_ilegible_no_se_sobrescribe() {
        let t = tmp("excl_ilegible");
        let repo = t.0.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let excl = repo.join(".git/info/exclude");
        fs::create_dir_all(excl.parent().unwrap()).unwrap();
        let binario: Vec<u8> = vec![0xff, 0xfe, 0x00, b'x', 0xc3, 0x28, b'\n'];
        fs::write(&excl, &binario).unwrap();
        assert!(actualizar_exclude_git(&repo, "mi-skill", &["claude"], false).is_err(), "no UTF-8 ⇒ Err");
        assert_eq!(fs::read(&excl).unwrap(), binario, "contenido binario intacto");

        fs::write(&excl, b"# mio\n").unwrap();
        fs::set_permissions(&excl, fs::Permissions::from_mode(0o000)).unwrap();
        let es_root = fs::read(&excl).is_ok();
        let r = actualizar_exclude_git(&repo, "mi-skill", &["claude"], false);
        fs::set_permissions(&excl, fs::Permissions::from_mode(0o644)).unwrap();
        if !es_root {
            assert!(r.is_err(), "0000 ⇒ Err");
        }
        assert_eq!(fs::read(&excl).unwrap(), b"# mio\n".to_vec(), "contenido intacto");

        actualizar_exclude_git(&repo, "mi-skill", &["claude"], false).unwrap();
        assert!(fs::read_to_string(&excl).unwrap().contains(".claude/skills/mi-skill/"));
    }

    #[test]
    fn registrar_skill_proyecto_sobre_home_se_rechaza() {
        let _s = sistema::SoporteAislado::nuevo("skills_b3");
        let t = tmp("b3");
        let home = t.0.join("home");
        fs::create_dir_all(home.join("subcarpeta_sin_git")).unwrap();
        fs::write(home.join("CLAUDE.md"), "# marcador").unwrap();
        let input = |cwd: &Path| InputSkillNativa {
            ambito: "proyecto".into(),
            cwd: Some(cwd.to_string_lossy().into()),
            nombre: "intrusa".into(),
            descripcion: "d".into(),
            cuerpo: "c".into(),
            proveedores: vec![],
            excluir_git: false,
        };
        let e = registrar_skill_nativa_en(&home, input(&home)).unwrap_err();
        assert!(e.contains("carpeta personal") && e.contains("global"), "{e}");
        assert!(!home.join(".claude/skills").exists(), "nada escrito en <home>/.claude/skills");

        let rodeo = PathBuf::from(format!("{}/./", home.display()));
        assert!(registrar_skill_nativa_en(&home, input(&rodeo)).is_err());

        let _ = registrar_skill_nativa_en(&home, input(&home.join("subcarpeta_sin_git")));
        assert!(!home.join(".claude/skills").exists(), "una subcarpeta nunca escribe en el home");

        for raiz in ["/", "/tmp", "/private/tmp"] {
            let e = registrar_skill_nativa_en(&home, input(Path::new(raiz))).unwrap_err();
            assert!(e.contains("proyecto"), "{raiz}: {e}");
        }

        assert!(vincular_skill_proyecto_en(&home, "intrusa", &home.to_string_lossy(), &[], false, false).is_err());
        assert!(vincular_skill_proyecto_en(&home, "intrusa", "/tmp", &[], false, true).is_err());

        assert!(registrar_skill_nativa_en(&home, InputSkillNativa { ambito: "global".into(), cwd: None, ..input(&home) }).is_ok());
    }

    #[test]
    fn desvincular_respeta_skills_propias_y_usa_marcador() {
        let _s = sistema::SoporteAislado::nuevo("skills_validacion");
        let t = tmp("m3");
        let home = t.0.join("home");
        let proy = t.0.join("proy");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(proy.join(".claude/skills/propia")).unwrap();
        fs::write(proy.join(".claude/skills/propia/SKILL.md"), "---\nname: propia\ndescription: mía\n---\n").unwrap();

        let e = vincular_skill_proyecto_en(&home, "propia", &proy.to_string_lossy(), &["claude".into()], false, true).unwrap_err();
        assert!(e.contains("no fue vinculada por indeev-code"), "{e}");
        assert_eq!(fs::read_to_string(proy.join(".claude/skills/propia/SKILL.md")).unwrap(), "---\nname: propia\ndescription: mía\n---\n");

        let ajeno = t.0.join("marcador_ajeno.json");
        fs::write(&ajeno, r#"{"origen":"indeev-code"}"#).unwrap();
        std::os::unix::fs::symlink(&ajeno, proy.join(".claude/skills/propia").join(MARCADOR_VINCULADA)).unwrap();
        assert!(vincular_skill_proyecto_en(&home, "propia", &proy.to_string_lossy(), &["claude".into()], false, true).is_err());
        fs::remove_file(proy.join(".claude/skills/propia").join(MARCADOR_VINCULADA)).unwrap();
        fs::write(proy.join(".claude/skills/propia").join(MARCADOR_VINCULADA), r#"{"origen":"otro"}"#).unwrap();
        assert!(vincular_skill_proyecto_en(&home, "propia", &proy.to_string_lossy(), &["claude".into()], false, true).is_err());
        assert!(proy.join(".claude/skills/propia/SKILL.md").is_file());

        registrar_skill_nativa_en(&home, InputSkillNativa { ambito: "global".into(), cwd: None, nombre: "compartida".into(), descripcion: "d".into(), cuerpo: "c".into(), proveedores: vec![], excluir_git: false }).unwrap();
        vincular_skill_proyecto_en(&home, "compartida", &proy.to_string_lossy(), &[], false, false).unwrap();
        for rel in [".claude/skills", ".agents/skills", ".gemini/skills"] {
            let m = proy.join(rel).join("compartida").join(MARCADOR_VINCULADA);
            let md = fs::symlink_metadata(&m).unwrap_or_else(|_| panic!("falta marcador en {rel}"));
            assert_eq!(md.permissions().mode() & 0o777, 0o600);
            let v: Value = serde_json::from_str(&fs::read_to_string(&m).unwrap()).unwrap();
            assert_eq!(v["origen"], "indeev-code");
            assert_eq!(v["nombre"], "compartida");
        }
        let r = vincular_skill_proyecto_en(&home, "compartida", &proy.to_string_lossy(), &[], false, true).unwrap();
        assert_eq!(r["rutasEliminadas"].as_array().unwrap().len(), 3, "{r}");
        for rel in [".claude/skills", ".agents/skills", ".gemini/skills"] {
            assert!(!proy.join(rel).join("compartida").exists(), "{rel}");
        }
        assert!(home.join(".claude/skills/compartida/SKILL.md").is_file(), "la fuente global no se toca");
        assert!(proy.join(".claude/skills/propia/SKILL.md").is_file(), "la propia sigue intacta");
    }

    #[test]
    fn alias_del_home_por_inodo_o_git_se_rechazan() {
        let _s = sistema::SoporteAislado::nuevo("skills_registro");
        let t = tmp("r2");
        let home = t.0.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("CLAUDE.md"), "# marcador").unwrap();
        let input = |cwd: &str| InputSkillNativa {
            ambito: "proyecto".into(),
            cwd: Some(cwd.into()),
            nombre: "intrusa".into(),
            descripcion: "d".into(),
            cuerpo: "c".into(),
            proveedores: vec![],
            excluir_git: false,
        };
        registrar_skill_nativa_en(&home, InputSkillNativa { ambito: "global".into(), cwd: None, nombre: "global-r2".into(), ..input("") }).unwrap();
        let rechaza = |cwd: &str, etq: &str| {
            let e = registrar_skill_nativa_en(&home, input(cwd)).unwrap_err();
            assert!(e.contains("carpeta personal") || e.contains("vetada"), "{etq}: {e}");
            assert!(vincular_skill_proyecto_en(&home, "global-r2", cwd, &[], false, false).is_err(), "{etq}: vincular");
            assert!(!home.join(".claude/skills/intrusa").exists() && !home.join(".gemini/skills/intrusa").exists(), "{etq}: nada escrito");
        };

        assert!(Path::new("/.nofollow").is_dir(), "macOS debe exponer /.nofollow");
        let a1 = format!("/.nofollow{}", home.display());
        assert!(Path::new(&a1).is_dir(), "alias /.nofollow resoluble");
        assert_ne!(fs::canonicalize(&a1).unwrap(), home, "canonicalize NO unifica el alias (el veto por ruta no bastaba)");
        rechaza(&a1, "nofollow");

        let a2 = format!("/System/Volumes/Data{}", home.display());
        assert!(mismo_inodo(Path::new(&a2), &home), "alias de volumen comparte dev:ino");
        assert_ne!(fs::canonicalize(&a2).unwrap(), home);
        rechaza(&a2, "volumen");

        fs::create_dir_all(home.join(".git/worktrees/x")).unwrap();
        fs::write(home.join(".git/worktrees/x/commondir"), "../..\n").unwrap();
        let sub = t.0.join("proy/sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".git"), format!("gitdir: {}\n", home.join(".git/worktrees/x").display())).unwrap();
        rechaza(&sub.to_string_lossy(), "gitdir");

        let p2 = t.0.join("proy2");
        fs::create_dir_all(&p2).unwrap();
        git(&p2, &["init", "-q"]);
        git(&p2, &["config", "core.worktree", &home.to_string_lossy()]);
        rechaza(&p2.to_string_lossy(), "core.worktree");
        assert!(!home.join(".claude/skills/intrusa").exists());

        let ok = t.0.join("legitimo");
        fs::create_dir_all(&ok).unwrap();
        registrar_skill_nativa_en(&home, input(&ok.to_string_lossy())).expect("proyecto legítimo");
        assert!(ok.join(".claude/skills/intrusa/SKILL.md").is_file());
    }
}
