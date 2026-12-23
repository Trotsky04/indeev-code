//! Mapa del repositorio con tree-sitter, caché incremental y PageRank.

#![forbid(unsafe_code)]

use ignore::WalkBuilder;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tree_sitter::{Language, Node, Parser};

use super::sistema;
use super::telemetria::{MotorTelemetria, RegistroRepomapInput};

const MAX_BYTES_ARCHIVO: u64 = 512 * 1024;
const MAX_ARCHIVOS_REPO: usize = 4_000;
const MAX_DEFS_POR_ARCHIVO: usize = 64;
const MAX_REFS_POR_ARCHIVO: usize = 160;
const PAGERANK_ITERACIONES: usize = 10;
const PAGERANK_DAMPING: f64 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LenguajeRepo {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Sql,
}

impl LenguajeRepo {
    fn desde_ruta(p: &Path) -> Option<Self> {
        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some(Self::Rust),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "py" => Some(Self::Python),
            "sql" => Some(Self::Sql),
            _ => None,
        }
    }

    fn language_ts(self) -> Option<Language> {
        match self {
            Self::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Self::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
            Self::Tsx => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
            Self::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
            Self::Python => Some(tree_sitter_python::LANGUAGE.into()),
            Self::Sql => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinicionSimbolo {
    pub nombre: String,
    pub firma: String,
    pub linea: usize,
    pub clase: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SolicitudMapaRepo {
    pub cwd: String,
    pub enfoque: Option<String>,
    pub archivos_foco: Vec<String>,
    pub archivos_sesion: Vec<String>,
    pub max_tokens: Option<usize>,

    #[serde(alias = "auto_turno1")]
    pub auto_turno1: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivoRanqueadoMapa {
    pub ruta: String,
    pub score: f64,
    pub modificado_git: bool,
    pub en_foco: bool,
    pub simbolos: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoMapaRepo {
    pub cwd: String,
    pub latencia_ms: u64,
    pub archivos_totales: usize,
    pub archivos_cache_hit: usize,
    pub archivos_parseados: usize,
    pub archivos_en_mapa: usize,
    pub tokens_mapa: usize,
    pub max_tokens: usize,
    pub ranking_top: Vec<ArchivoRanqueadoMapa>,
    pub markdown: String,

    #[serde(default)]
    pub omitido_por_flag: bool,
}

pub fn mapa_omitido_por_flag(cwd: &str, max_tokens: Option<usize>) -> ResultadoMapaRepo {
    ResultadoMapaRepo {
        cwd: cwd.to_owned(),
        latencia_ms: 0,
        archivos_totales: 0,
        archivos_cache_hit: 0,
        archivos_parseados: 0,
        archivos_en_mapa: 0,
        tokens_mapa: 0,
        max_tokens: max_tokens.unwrap_or(0),
        ranking_top: Vec::new(),
        markdown: String::new(),
        omitido_por_flag: true,
    }
}

#[derive(Debug, Clone)]
struct EntradaArchivoAst {
    ruta_rel: String,
    definiciones: Vec<DefinicionSimbolo>,
    referencias: Vec<String>,
}

fn ahora_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn mtime_ns_str(meta: &fs::Metadata) -> String {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().to_string())
        .unwrap_or_else(|| "0".into())
}

fn abrir_cache_db() -> Result<Connection, String> {
    let dir = sistema::soporte();
    let _ = fs::create_dir_all(&dir);
    let db_path = dir.join("repomap_cache.db");
    let conn = Connection::open(&db_path).map_err(|e| format!("Error abriendo caché RepoMap: {e}"))?;
    #[cfg(unix)]
    let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 1500;
         CREATE TABLE IF NOT EXISTS ast_archivos (
             ruta_abs      TEXT PRIMARY KEY,
             mtime_ns      TEXT NOT NULL,
             tamano        INTEGER NOT NULL,
             defs_json     TEXT NOT NULL,
             refs_json     TEXT NOT NULL,
             actualizado_s INTEGER NOT NULL
         );",
    )
    .map_err(|e| format!("Error inicializando esquema RepoMap: {e}"))?;
    Ok(conn)
}

fn es_identificador_util(s: &str) -> bool {
    if s.len() < 3 || s.len() > 64 {
        return false;
    }
    if !s
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        return false;
    }
    !matches!(
        s,
        "self"
            | "Self"
            | "super"
            | "crate"
            | "this"
            | "true"
            | "false"
            | "null"
            | "None"
            | "Some"
            | "Ok"
            | "Err"
            | "String"
            | "Vec"
            | "Option"
            | "Result"
            | "Arc"
            | "Mutex"
            | "Box"
            | "HashMap"
            | "HashSet"
            | "Value"
            | "Promise"
            | "Array"
            | "Object"
            | "Number"
            | "Boolean"
            | "console"
            | "window"
            | "document"
            | "return"
            | "async"
            | "await"
            | "const"
            | "function"
            | "default"
            | "from"
            | "into"
            | "clone"
            | "unwrap"
    )
}

fn limpiar_primera_linea_firma(src: &str, start_byte: usize, end_byte: usize) -> String {
    let slice = src.get(start_byte..end_byte.min(src.len())).unwrap_or("");
    let primera = slice.lines().next().unwrap_or("").trim();
    let sin_cuerpo = primera
        .split('{')
        .next()
        .unwrap_or(primera)
        .trim_end_matches(|c: char| c.is_whitespace() || c == ';')
        .trim();
    let mut out: String = sin_cuerpo.chars().take(112).collect();
    if sin_cuerpo.chars().count() > 112 {
        out.push('…');
    }
    out
}

fn texto_nodo<'a>(nodo: Node<'_>, src: &'a str) -> &'a str {
    src.get(nodo.start_byte()..nodo.end_byte()).unwrap_or("").trim()
}

fn extraer_con_treesitter(
    lang: LenguajeRepo,
    src: &str,
) -> (Vec<DefinicionSimbolo>, Vec<String>) {
    let Some(ts_lang) = lang.language_ts() else {
        return (Vec::new(), Vec::new());
    };
    let mut parser = Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return (Vec::new(), Vec::new());
    }
    let Some(tree) = parser.parse(src, None) else {
        return (Vec::new(), Vec::new());
    };

    let mut defs: Vec<DefinicionSimbolo> = Vec::new();
    let mut defs_nombres: HashSet<String> = HashSet::new();
    let mut refs_set: HashSet<String> = HashSet::new();
    let mut refs: Vec<String> = Vec::new();

    let mut pila: Vec<Node<'_>> = vec![tree.root_node()];
    while let Some(nodo) = pila.pop() {
        let kind = nodo.kind();

        if defs.len() < MAX_DEFS_POR_ARCHIVO {
            let def_detectada: Option<(String, &'static str)> = match lang {
                LenguajeRepo::Rust => match kind {
                    "function_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "fn")),
                    "struct_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "struct")),
                    "enum_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "enum")),
                    "trait_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "trait")),
                    "type_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "type")),
                    "const_item" | "static_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "const")),
                    "mod_item" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "mod")),
                    _ => None,
                },
                LenguajeRepo::TypeScript | LenguajeRepo::Tsx | LenguajeRepo::JavaScript => {
                    match kind {
                        "function_declaration" | "generator_function_declaration" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "fn")),
                        "class_declaration" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "class")),
                        "interface_declaration" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "interface")),
                        "type_alias_declaration" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "type")),
                        "enum_declaration" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "enum")),
                        "method_definition" => nodo
                            .child_by_field_name("name")
                            .map(|n| (texto_nodo(n, src).to_owned(), "method")),
                        "variable_declarator" => {
                            let es_top = nodo
                                .parent()
                                .and_then(|p| p.parent())
                                .is_some_and(|gp| matches!(gp.kind(), "program" | "export_statement"));
                            if es_top {
                                nodo.child_by_field_name("name")
                                    .map(|n| (texto_nodo(n, src).to_owned(), "const"))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
                LenguajeRepo::Python => match kind {
                    "function_definition" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "def")),
                    "class_definition" => nodo
                        .child_by_field_name("name")
                        .map(|n| (texto_nodo(n, src).to_owned(), "class")),
                    _ => None,
                },
                LenguajeRepo::Sql => None,
            };

            if let Some((nombre, clase)) = def_detectada {
                if es_identificador_util(&nombre) && defs_nombres.insert(nombre.clone()) {
                    let firma = limpiar_primera_linea_firma(src, nodo.start_byte(), nodo.end_byte());
                    let linea = nodo.start_position().row + 1;
                    defs.push(DefinicionSimbolo {
                        nombre,
                        firma,
                        linea,
                        clase: clase.to_owned(),
                    });
                }
            }
        }

        if refs.len() < MAX_REFS_POR_ARCHIVO
            && matches!(
                kind,
                "identifier" | "type_identifier" | "field_identifier" | "property_identifier"
            )
        {
            let ident = texto_nodo(nodo, src);
            if es_identificador_util(ident)
                && !defs_nombres.contains(ident)
                && refs_set.insert(ident.to_owned())
            {
                refs.push(ident.to_owned());
            }
        }

        let total_hijos = nodo.child_count();
        for idx in (0..total_hijos).rev() {
            if let Some(hijo) = nodo.child(idx) {
                pila.push(hijo);
            }
        }
    }

    refs.retain(|r| !defs_nombres.contains(r));
    (defs, refs)
}

fn extraer_sql_determinista(src: &str) -> (Vec<DefinicionSimbolo>, Vec<String>) {
    let mut defs = Vec::new();
    let mut defs_set = HashSet::new();
    let mut refs_set = HashSet::new();
    let mut refs = Vec::new();

    for (idx, linea) in src.lines().enumerate() {
        let trim = linea.trim();
        if trim.is_empty() || trim.starts_with("--") {
            continue;
        }
        let tokens: Vec<&str> = trim
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
            .filter(|s| !s.is_empty())
            .collect();
        let upper: Vec<String> = tokens.iter().map(|t| t.to_ascii_uppercase()).collect();
        if upper.first().map(String::as_str) == Some("CREATE") && defs.len() < MAX_DEFS_POR_ARCHIVO {
            let mut pos = 1usize;
            while pos < upper.len()
                && matches!(
                    upper[pos].as_str(),
                    "OR" | "REPLACE" | "TEMP" | "TEMPORARY" | "UNIQUE" | "MATERIALIZED" | "VIRTUAL"
                )
            {
                pos += 1;
            }
            if let Some(objeto) = upper.get(pos).cloned() {
                if matches!(
                    objeto.as_str(),
                    "TABLE" | "VIEW" | "FUNCTION" | "PROCEDURE" | "INDEX" | "TRIGGER" | "TYPE"
                ) {
                    pos += 1;
                    if upper.get(pos..pos + 3)
                        == Some(&["IF".to_owned(), "NOT".to_owned(), "EXISTS".to_owned()])
                    {
                        pos += 3;
                    }
                    if let Some(raw_nom) = tokens.get(pos) {
                        let limpio = raw_nom.rsplit('.').next().unwrap_or(raw_nom);
                        if es_identificador_util(limpio) && defs_set.insert(limpio.to_owned()) {
                            let firma: String = trim.chars().take(110).collect();
                            defs.push(DefinicionSimbolo {
                                nombre: limpio.to_owned(),
                                firma,
                                linea: idx + 1,
                                clase: objeto.to_ascii_lowercase(),
                            });
                        }
                    }
                }
            }
        }
        for tok in tokens {
            let base = tok.rsplit('.').next().unwrap_or(tok);
            let up = base.to_ascii_uppercase();
            if refs.len() < MAX_REFS_POR_ARCHIVO
                && es_identificador_util(base)
                && !matches!(
                    up.as_str(),
                    "CREATE"
                        | "TABLE"
                        | "SELECT"
                        | "FROM"
                        | "WHERE"
                        | "INSERT"
                        | "INTO"
                        | "UPDATE"
                        | "DELETE"
                        | "PRIMARY"
                        | "KEY"
                        | "INTEGER"
                        | "TEXT"
                        | "REAL"
                        | "NOT"
                        | "NULL"
                        | "DEFAULT"
                        | "REFERENCES"
                        | "CASCADE"
                        | "INDEX"
                        | "EXISTS"
                        | "WITH"
                        | "RETURN"
                        | "BEGIN"
                        | "END"
                )
                && !defs_set.contains(base)
                && refs_set.insert(base.to_owned())
            {
                refs.push(base.to_owned());
            }
        }
    }
    (defs, refs)
}

fn extraer_ast_archivo(lang: LenguajeRepo, src: &str) -> (Vec<DefinicionSimbolo>, Vec<String>) {
    match lang {
        LenguajeRepo::Sql => extraer_sql_determinista(src),
        _ => extraer_con_treesitter(lang, src),
    }
}

pub fn firmas_rapidas_archivos(cwd: &Path, rutas_rel: &[String], max_firmas: usize) -> Vec<String> {
    let Ok(cwd_canon) = fs::canonicalize(cwd) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rel in rutas_rel {
        if out.len() >= max_firmas {
            break;
        }
        let cand = cwd_canon.join(rel);
        let Ok(canon) = fs::canonicalize(&cand) else {
            continue;
        };
        if !canon.starts_with(&cwd_canon) {
            continue;
        }
        let Some(lang) = LenguajeRepo::desde_ruta(&canon) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&canon) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_BYTES_ARCHIVO {
            continue;
        }
        let Ok(src) = fs::read_to_string(&canon) else {
            continue;
        };
        let (defs, _) = extraer_ast_archivo(lang, &src);
        for d in defs.into_iter().take(4) {
            out.push(format!("{rel}:L{} {}", d.linea, d.firma));
            if out.len() >= max_firmas {
                break;
            }
        }
    }
    out
}

fn archivos_modificados_git(cwd: &Path) -> HashSet<String> {
    let mut set = HashSet::new();

    let Some(bin) = super::sistema::ruta_bin("git") else { return set };
    let mut cmd = Command::new(bin);

    super::git_studio::endurecer_comando_git_en(&mut cmd, true, cwd);
    let Ok(out) = cmd
        .args(["status", "--porcelain=v1", "-unormal", "--ignore-submodules=all"])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
    else {
        return set;
    };
    if !out.status.success() {
        return set;
    }
    for linea in String::from_utf8_lossy(&out.stdout).lines() {
        if linea.len() >= 4 {
            let r = linea[3..].trim();
            let limpio = r
                .rsplit_once(" -> ")
                .map(|(_, nuevo)| nuevo)
                .unwrap_or(r)
                .trim_matches('"');
            if !limpio.is_empty() {
                set.insert(limpio.to_owned());
            }
        }
    }
    set
}

fn normalizar_relativa_foco(cwd_canon: &Path, cwd_raw: &str, r: &str) -> String {
    let t = r.trim();
    if t.is_empty() {
        return String::new();
    }
    let p = Path::new(t);
    if p.is_absolute() {
        if let Ok(c) = fs::canonicalize(p) {
            if let Ok(rel) = c.strip_prefix(cwd_canon) {
                return rel.to_string_lossy().into_owned();
            }
        }
        if let Ok(rel) = p.strip_prefix(cwd_raw) {
            return rel.to_string_lossy().into_owned();
        }
    }
    t.trim_start_matches("./").to_owned()
}

pub fn generar_mapa_repo(
    req: SolicitudMapaRepo,
    telemetria: Option<&MotorTelemetria>,
) -> Result<ResultadoMapaRepo, String> {
    let t0 = Instant::now();
    let cwd_norm = sistema::carpeta_existente(&req.cwd)?;
    let cwd_canon = fs::canonicalize(&cwd_norm).map_err(|e| format!("Ruta inválida: {e}"))?;
    let max_tokens = req.max_tokens.unwrap_or(1500).clamp(250, 6000);

    let mut conn = abrir_cache_db()?;

    let prefijo_like = format!("{}%", cwd_canon.to_string_lossy());
    let mut cache_map: HashMap<String, (String, u64, String, String)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT ruta_abs, mtime_ns, tamano, defs_json, refs_json
                 FROM ast_archivos
                 WHERE ruta_abs LIKE ?1",
            )
            .map_err(|e| e.to_string())?;
        let filas = stmt
            .query_map(params![prefijo_like], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for f in filas.flatten() {
            cache_map.insert(f.0, (f.1, f.2, f.3, f.4));
        }
    }

    let walker = WalkBuilder::new(&cwd_canon)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .follow_links(false)
        .max_depth(Some(14))
        .build();

    let mut entradas: Vec<EntradaArchivoAst> = Vec::new();
    let mut nuevos_cache: Vec<(String, String, u64, String, String)> = Vec::new();
    let mut cache_hits = 0usize;
    let mut parseados = 0usize;

    for item in walker.flatten() {
        if entradas.len() >= MAX_ARCHIVOS_REPO {
            break;
        }
        let path = item.path();
        let Some(lang) = LenguajeRepo::desde_ruta(path) else {
            continue;
        };
        let Ok(meta) = item.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BYTES_ARCHIVO {
            continue;
        }

        let Ok(canon) = fs::canonicalize(path) else {
            continue;
        };
        if !canon.starts_with(&cwd_canon) {
            continue;
        }
        let Ok(rel_path) = canon.strip_prefix(&cwd_canon) else {
            continue;
        };
        let ruta_rel = rel_path.to_string_lossy().into_owned();
        if ruta_rel.starts_with("node_modules/")
            || ruta_rel.starts_with("target/")
            || ruta_rel.starts_with("dist/")
            || ruta_rel.starts_with("build/")
            || ruta_rel.contains(".min.")
        {
            continue;
        }

        let clave_abs = canon.to_string_lossy().into_owned();
        let mtime = mtime_ns_str(&meta);
        let tam = meta.len();

        if let Some((m_prev, t_prev, defs_j, refs_j)) = cache_map.get(&clave_abs) {
            if *m_prev == mtime && *t_prev == tam {
                let definiciones: Vec<DefinicionSimbolo> =
                    serde_json::from_str(defs_j).unwrap_or_default();
                let referencias: Vec<String> = serde_json::from_str(refs_j).unwrap_or_default();
                cache_hits += 1;
                entradas.push(EntradaArchivoAst {
                    ruta_rel,
                    definiciones,
                    referencias,
                });
                continue;
            }
        }

        let Ok(bytes) = fs::read(&canon) else {
            continue;
        };
        if bytes.iter().take(4096).any(|&b| b == 0) {
            continue;
        }
        let Ok(src) = String::from_utf8(bytes) else {
            continue;
        };

        let (definiciones, referencias) = extraer_ast_archivo(lang, &src);
        let defs_j = serde_json::to_string(&definiciones).unwrap_or_else(|_| "[]".into());
        let refs_j = serde_json::to_string(&referencias).unwrap_or_else(|_| "[]".into());
        nuevos_cache.push((clave_abs, mtime, tam, defs_j, refs_j));
        parseados += 1;

        entradas.push(EntradaArchivoAst {
            ruta_rel,
            definiciones,
            referencias,
        });
    }

    if !nuevos_cache.is_empty() {
        if let Ok(tx) = conn.transaction() {
            let ts = ahora_s();
            if let Ok(mut stmt) = tx.prepare(
                "INSERT INTO ast_archivos (ruta_abs, mtime_ns, tamano, defs_json, refs_json, actualizado_s)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(ruta_abs) DO UPDATE SET
                   mtime_ns = excluded.mtime_ns,
                   tamano = excluded.tamano,
                   defs_json = excluded.defs_json,
                   refs_json = excluded.refs_json,
                   actualizado_s = excluded.actualizado_s",
            ) {
                for (r_abs, mt, tm, dj, rj) in &nuevos_cache {
                    let _ = stmt.execute(params![r_abs, mt, *tm as i64, dj, rj, ts]);
                }
            }
            let _ = tx.commit();
        }
    }

    let n = entradas.len();
    if n == 0 {
        return Ok(ResultadoMapaRepo {
            cwd: cwd_norm,
            latencia_ms: t0.elapsed().as_millis() as u64,
            archivos_totales: 0,
            archivos_cache_hit: 0,
            archivos_parseados: 0,
            archivos_en_mapa: 0,
            tokens_mapa: 0,
            max_tokens,
            ranking_top: Vec::new(),
            markdown: "_(No se encontraron archivos de código fuente indexables en este proyecto)_".into(),
            omitido_por_flag: false,
        });
    }

    let mut defs_global: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, e) in entradas.iter().enumerate() {
        for d in &e.definiciones {
            defs_global.entry(d.nombre.as_str()).or_default().push(idx);
        }
    }

    let mut salientes: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n];
    for (i, e) in entradas.iter().enumerate() {
        for r in &e.referencias {
            let Some(destinos) = defs_global.get(r.as_str()) else {
                continue;
            };

            if destinos.is_empty() || destinos.len() > 24 {
                continue;
            }
            let peso = 1.0 / (destinos.len() as f64);
            for &j in destinos {
                if i != j {
                    *salientes[i].entry(j).or_insert(0.0) += peso;
                    *salientes[j].entry(i).or_insert(0.0) += peso * 0.35;
                }
            }
        }
    }

    let git_mods = archivos_modificados_git(&cwd_canon);
    let foco_set: HashSet<String> = req
        .archivos_foco
        .iter()
        .map(|r| normalizar_relativa_foco(&cwd_canon, &cwd_norm, r))
        .filter(|s| !s.is_empty())
        .collect();
    let sesion_set: HashSet<String> = req
        .archivos_sesion
        .iter()
        .map(|r| normalizar_relativa_foco(&cwd_canon, &cwd_norm, r))
        .filter(|s| !s.is_empty())
        .collect();
    let terminos_enfoque: Vec<String> = req
        .enfoque
        .as_deref()
        .unwrap_or("")
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| t.len() >= 2)
        .collect();

    let mut p = vec![1.0_f64; n];
    for (i, e) in entradas.iter().enumerate() {
        if git_mods.contains(&e.ruta_rel) {
            p[i] *= 4.0;
        }
        if foco_set.contains(&e.ruta_rel) {
            p[i] *= 3.5;
        }
        if sesion_set.contains(&e.ruta_rel) {
            p[i] *= 2.0;
        }
        if !terminos_enfoque.is_empty() {
            let ruta_l = e.ruta_rel.to_ascii_lowercase();
            let mut hits = 0usize;
            for term in &terminos_enfoque {
                if ruta_l.contains(term)
                    || e.definiciones
                        .iter()
                        .any(|d| d.nombre.to_ascii_lowercase().contains(term))
                {
                    hits += 1;
                }
            }
            if hits > 0 {
                p[i] *= 1.0 + (hits as f64) * 1.6;
            }
        }
        if !e.definiciones.is_empty() {
            p[i] *= 1.15;
        }
    }
    let suma_p: f64 = p.iter().sum::<f64>().max(1e-9);
    for v in &mut p {
        *v /= suma_p;
    }

    let mut rank = p.clone();
    let sumas_salientes: Vec<f64> = salientes
        .iter()
        .map(|m| m.values().sum::<f64>())
        .collect();

    for _ in 0..PAGERANK_ITERACIONES {
        let mut sig = vec![0.0_f64; n];
        let mut masa_colgante = 0.0_f64;
        for i in 0..n {
            let s = sumas_salientes[i];
            if s <= 1e-12 {
                masa_colgante += rank[i];
            } else {
                let factor = PAGERANK_DAMPING * rank[i] / s;
                for (&j, &w) in &salientes[i] {
                    sig[j] += factor * w;
                }
            }
        }
        for j in 0..n {
            sig[j] += (1.0 - PAGERANK_DAMPING) * p[j] + PAGERANK_DAMPING * masa_colgante * p[j];
        }
        rank = sig;
    }

    let mut orden: Vec<usize> = (0..n).collect();
    orden.sort_by(|&a, &b| {
        rank[b]
            .partial_cmp(&rank[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| entradas[a].ruta_rel.cmp(&entradas[b].ruta_rel))
    });

    let presupuesto_bytes = max_tokens * 4;
    let mut md = String::with_capacity(presupuesto_bytes.min(32_768));
    let nombre_proy = Path::new(&cwd_norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&cwd_norm);
    md.push_str(&format!(
        "# Mapa Arquitectónico AST (`{}` · {} archivos indexados)\n",
        nombre_proy,
        n
    ));
    if let Some(ref enf) = req.enfoque.as_ref().filter(|s| !s.trim().is_empty()) {
        md.push_str(&format!("_Enfoque:_ `{}`\n", enf.trim()));
    }
    md.push('\n');

    let mut archivos_en_mapa = 0usize;
    let mut ranking_top = Vec::new();

    for &idx in &orden {
        let e = &entradas[idx];
        let es_git = git_mods.contains(&e.ruta_rel);
        let es_foco = foco_set.contains(&e.ruta_rel);
        if ranking_top.len() < 20 {
            ranking_top.push(ArchivoRanqueadoMapa {
                ruta: e.ruta_rel.clone(),
                score: (rank[idx] * 10_000.0).round() / 10_000.0,
                modificado_git: es_git,
                en_foco: es_foco,
                simbolos: e.definiciones.len(),
            });
        }

        if e.definiciones.is_empty() && !es_git && !es_foco {
            continue;
        }

        let mut bloque = String::new();
        let mut etiquetas = Vec::new();
        if es_git {
            etiquetas.push("git-mod");
        }
        if es_foco {
            etiquetas.push("foco");
        }
        let sufijo = if etiquetas.is_empty() {
            String::new()
        } else {
            format!(" [{}]", etiquetas.join(", "))
        };
        bloque.push_str(&format!("## `{}`{}\n", e.ruta_rel, sufijo));
        let max_defs_bloque = if es_foco || es_git { 14 } else { 8 };
        for d in e.definiciones.iter().take(max_defs_bloque) {
            bloque.push_str(&format!("  L{:<4} {}\n", d.linea, d.firma));
        }
        if e.definiciones.len() > max_defs_bloque {
            bloque.push_str(&format!(
                "  … (+{} símbolos más)\n",
                e.definiciones.len() - max_defs_bloque
            ));
        }

        if md.len() + bloque.len() > presupuesto_bytes && archivos_en_mapa > 0 {
            break;
        }
        md.push_str(&bloque);
        archivos_en_mapa += 1;
    }

    let tokens_mapa = md.len().div_ceil(4);
    let latencia_ms = t0.elapsed().as_millis() as u64;

    if let Some(tel) = telemetria {
        tel.registrar_repomap(RegistroRepomapInput {
            ts_ms: None,
            turno_id: None,
            proyecto: cwd_norm.clone(),
            latencia_ast_ms: latencia_ms as i64,
            archivos_totales: n as i64,
            archivos_en_mapa: archivos_en_mapa as i64,
            tokens_mapa: tokens_mapa as i64,
            archivos_editados: git_mods.len() as i64,
            edit_hits_en_mapa: ranking_top.iter().filter(|a| a.modificado_git).count() as i64,
            reads_en_turno: 0,
        });
    }

    Ok(ResultadoMapaRepo {
        cwd: cwd_norm,
        latencia_ms,
        archivos_totales: n,
        archivos_cache_hit: cache_hits,
        archivos_parseados: parseados,
        archivos_en_mapa,
        tokens_mapa,
        max_tokens,
        ranking_top,
        markdown: md,
        omitido_por_flag: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repomap_treesitter_extrae_simbolos_respeta_gitignore_y_pagerank() {
        let tmp = std::env::temp_dir().join(format!("indeev_repomap_test_{}", ahora_s()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::create_dir_all(tmp.join("ignorado")).unwrap();

        fs::write(tmp.join(".gitignore"), "ignorado/\n").unwrap();
        fs::write(
            tmp.join("ignorado/secreto.rs"),
            "pub fn funcion_ignorada_por_gitignore() {}\n",
        )
        .unwrap();

        fs::write(
            tmp.join("src/nucleo.rs"),
            "pub struct MotorCentral {\n    pub activo: bool,\n}\n\npub fn ejecutar_nucleo(x: i32) -> i32 {\n    x + 1\n}\n",
        )
        .unwrap();

        fs::write(
            tmp.join("src/api.ts"),
            "export interface RespuestaApi { ok: boolean; }\nexport function invocarApi(): RespuestaApi {\n  const m = ejecutar_nucleo(1);\n  return { ok: !!m };\n}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("src/cliente.py"),
            "class ClienteLocal:\n    def correr(self):\n        return ejecutar_nucleo(42)\n",
        )
        .unwrap();

        let res = generar_mapa_repo(
            SolicitudMapaRepo {
                cwd: tmp.to_string_lossy().into_owned(),
                enfoque: Some("nucleo".into()),
                archivos_foco: Vec::new(),
                archivos_sesion: Vec::new(),
                max_tokens: Some(1200),
                auto_turno1: None,
            },
            None,
        )
        .expect("generar_mapa_repo ok");

        assert_eq!(res.archivos_totales, 3, "debe indexar 3 archivos y excluir ignorado/");
        assert!(!res.markdown.contains("funcion_ignorada_por_gitignore"));
        assert!(res.markdown.contains("MotorCentral"));
        assert!(res.markdown.contains("ejecutar_nucleo"));
        assert!(res.markdown.contains("invocarApi"));
        assert!(res.markdown.contains("ClienteLocal"));
        assert_eq!(
            res.ranking_top.first().map(|a| a.ruta.as_str()),
            Some("src/nucleo.rs"),
            "src/nucleo.rs debe liderar el PageRank por referencias entrantes + enfoque"
        );
        assert!(res.tokens_mapa <= 1200);

        let res2 = generar_mapa_repo(
            SolicitudMapaRepo {
                cwd: tmp.to_string_lossy().into_owned(),
                enfoque: None,
                archivos_foco: Vec::new(),
                archivos_sesion: Vec::new(),
                max_tokens: Some(1200),
                auto_turno1: None,
            },
            None,
        )
        .expect("segunda corrida ok");
        assert_eq!(res2.archivos_cache_hit, 3);
        assert_eq!(res2.archivos_parseados, 0);

        let _ = fs::remove_dir_all(&tmp);
    }
}
