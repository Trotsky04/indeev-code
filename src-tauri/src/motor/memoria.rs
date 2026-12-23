//! Memoria local en tres capas con búsqueda híbrida.

#![forbid(unsafe_code)]

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::sistema;
use super::telemetria::{sanitizar_texto_telemetria, MotorTelemetria, RegistroMemoriaInput};

const DIM_VECTOR: usize = 256;
const MAX_CORE_MARKDOWN_BYTES: usize = 1536;

fn ahora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn normalizar_proyecto_clave(proyecto: &str) -> String {
    let t = proyecto.trim();
    if t.is_empty() || t == "*" {
        return "*".into();
    }
    let norm = sistema::normalizar_ruta(t);
    fs::canonicalize(&norm)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(norm)
}

fn hash_archivo_corto(ruta: &Path) -> Option<String> {
    let meta = fs::metadata(ruta).ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(ruta).ok()?;
    let digest = Sha256::digest(&bytes);
    Some(hex::encode(&digest[..8]))
}

fn head_git_actual(cwd: &str) -> Option<String> {
    if cwd.is_empty() || cwd == "*" {
        return None;
    }
    let p = Path::new(cwd);
    if !p.exists() {
        return None;
    }
    let mut cmd = Command::new(super::sistema::ruta_bin("git")?);

    super::git_studio::endurecer_comando_git_en(&mut cmd, true, p);
    let out = cmd
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(p)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

fn fnv1a_64(bytes: &[u8], seed: u64) -> u64 {
    let mut h = 0xcbf29ce484222325_u64 ^ seed;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn tokenizar_semantica(texto: &str) -> Vec<String> {
    let mut palabras = Vec::new();
    let mut actual = String::new();
    let mut prev_lower = false;

    for ch in texto.chars() {
        if ch.is_alphanumeric() {
            if ch.is_uppercase() && prev_lower && actual.len() >= 2 {
                palabras.push(actual.to_lowercase());
                actual.clear();
            }
            prev_lower = ch.is_lowercase();
            for c_low in ch.to_lowercase() {
                let plegado = match c_low {
                    'á' | 'à' | 'ä' | 'â' => 'a',
                    'é' | 'è' | 'ë' | 'ê' => 'e',
                    'í' | 'ì' | 'ï' | 'î' => 'i',
                    'ó' | 'ò' | 'ö' | 'ô' => 'o',
                    'ú' | 'ù' | 'ü' | 'û' => 'u',
                    other => other,
                };
                actual.push(plegado);
            }
        } else {
            prev_lower = false;
            if actual.len() >= 2 {
                palabras.push(std::mem::take(&mut actual));
            } else {
                actual.clear();
            }
        }
    }
    if actual.len() >= 2 {
        palabras.push(actual);
    }
    palabras
}

fn calcular_embedding_local(texto: &str) -> [f32; DIM_VECTOR] {
    let mut vec_f = [0.0_f32; DIM_VECTOR];
    let tokens = tokenizar_semantica(texto);
    if tokens.is_empty() {
        return vec_f;
    }

    let mut acumular = |rasgo: &[u8], peso: f32| {
        let h1 = fnv1a_64(rasgo, 0x9e3779b97f4a7c15);
        let idx = (h1 as usize) % DIM_VECTOR;
        let signo = if (h1 >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
        vec_f[idx] += signo * peso;
    };

    for (pos, tok) in tokens.iter().enumerate() {
        acumular(tok.as_bytes(), 1.8);

        if tok.len() >= 5 {
            let raiz: String = tok.chars().take(5).collect();
            acumular(raiz.as_bytes(), 1.15);
        }

        let chars: Vec<char> = tok.chars().collect();
        if chars.len() >= 3 {
            for win in chars.windows(3).take(16) {
                let mut buf = [0u8; 16];
                let mut len = 0;
                for &c in win {
                    len += c.encode_utf8(&mut buf[len..]).len();
                }
                acumular(&buf[..len], 0.55);
            }
        }

        if pos + 1 < tokens.len() {
            let bigrama = format!("{}_{}", tok, tokens[pos + 1]);
            acumular(bigrama.as_bytes(), 1.35);
        }
    }

    let norma = vec_f.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norma > 1e-6 {
        for v in &mut vec_f {
            *v /= norma;
        }
    }
    vec_f
}

fn embedding_a_bytes(v: &[f32; DIM_VECTOR]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DIM_VECTOR * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn bytes_a_embedding(b: &[u8]) -> Option<[f32; DIM_VECTOR]> {
    if b.len() != DIM_VECTOR * 4 {
        return None;
    }
    let mut out = [0.0_f32; DIM_VECTOR];
    for (i, chunk) in b.chunks_exact(4).enumerate() {
        out[i] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    Some(out)
}

fn coseno_embeddings(a: &[f32; DIM_VECTOR], b: &[f32; DIM_VECTOR]) -> f64 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    (dot as f64).clamp(0.0, 1.0)
}

const DDL_MEMORIA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 2500;

CREATE TABLE IF NOT EXISTS memorias (
    id                 TEXT PRIMARY KEY,
    proyecto           TEXT NOT NULL,
    capa               TEXT NOT NULL DEFAULT 'decision',
    titulo             TEXT NOT NULL,
    contenido          TEXT NOT NULL,
    tags_json          TEXT NOT NULL DEFAULT '[]',
    archivos_json      TEXT NOT NULL DEFAULT '[]',
    commit_hash        TEXT,
    conv_id            TEXT,
    reemplaza_a        TEXT,
    reemplazada_por    TEXT,
    obsoleta           INTEGER NOT NULL DEFAULT 0,
    motivo_obsoleta    TEXT,
    feedback_humano    INTEGER NOT NULL DEFAULT 0,
    usos               INTEGER NOT NULL DEFAULT 0,
    creado_ms          INTEGER NOT NULL,
    actualizado_ms     INTEGER NOT NULL,
    embedding          BLOB NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_memorias_proy_obs ON memorias(proyecto, obsoleta, actualizado_ms DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS memorias_fts USING fts5(
    mem_id UNINDEXED,
    titulo,
    contenido,
    tags,
    tokenize = 'unicode61 remove_diacritics 2'
);
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VinculoArchivoMemoria {
    pub ruta: String,
    pub hash_corto: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct GuardarMemoriaInput {
    pub id: Option<String>,
    pub proyecto: String,
    pub capa: Option<String>,
    pub titulo: String,
    pub contenido: String,
    pub tags: Vec<String>,
    pub archivos_vinculados: Vec<String>,
    pub conv_id: Option<String>,
    pub reemplaza_a: Option<String>,
    pub sincronizar_core_md: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BuscarMemoriaInput {
    pub proyecto: String,
    pub consulta: String,
    pub limite: Option<usize>,
    pub incluir_obsoletas: Option<bool>,
    pub peso_bm25: Option<f64>,
    pub peso_vector: Option<f64>,
    pub decay_dias: Option<f64>,
    pub modo_telemetria: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntradaMemoria {
    pub id: String,
    pub proyecto: String,
    pub capa: String,
    pub titulo: String,
    pub contenido: String,
    pub tags: Vec<String>,
    pub archivos_vinculados: Vec<VinculoArchivoMemoria>,
    pub commit_hash: Option<String>,
    pub conv_id: Option<String>,
    pub reemplaza_a: Option<String>,
    pub reemplazada_por: Option<String>,
    pub obsoleta: bool,
    pub motivo_obsoleta: Option<String>,
    pub feedback_humano: i64,
    pub usos: i64,
    pub creado_ms: i64,
    pub actualizado_ms: i64,
    pub score_bm25: f64,
    pub score_vector: f64,
    pub score_final: f64,
    pub archivos_alterados: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoBusquedaMemoria {
    pub proyecto: String,
    pub consulta: String,
    pub latencia_ms: u64,
    pub total_activas_proyecto: usize,
    pub resultados: Vec<EntradaMemoria>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoPushMemoria {
    pub inyectar: bool,
    pub bloque_usuario: String,
    pub tokens_estimados: usize,
    pub latencia_ms: Option<u64>,
    pub candidatos_telemetria: Value,
    pub memorias_usadas: Vec<EntradaMemoria>,
    pub huella_bloque: Option<String>,
}

fn candidatos_telemetria(resultados: &[EntradaMemoria], seleccionadas: &[EntradaMemoria], ahora: i64) -> Value {
    let datos = Value::Array(resultados.iter().take(8).map(|m| json!({
        "id": m.id,
        "bm25": m.score_bm25,
        "vec": m.score_vector,
        "rrf": m.score_final,
        "edad_dias": (ahora - m.actualizado_ms).max(0) as f64 / 86_400_000.0,
        "tokens": formato_memoria_push(m).len().div_ceil(4),
        "obsoleta": m.obsoleta || m.archivos_alterados,
        "inyectada": seleccionadas.iter().any(|s| s.id == m.id),
    })).collect());
    super::telemetria::candidatos_metrica(&datos)
}

fn formato_memoria_push(m: &EntradaMemoria) -> String {
    format!("- **[{} · {}]** {}: {}\n", m.capa, m.id, m.titulo, m.contenido.replace('\n', " "))
}

pub struct MotorMemoria {
    ruta_db: PathBuf,
    lock_escr: Mutex<()>,
}

impl MotorMemoria {
    pub fn nuevo() -> Arc<Self> {
        let dir = sistema::soporte();
        let _ = fs::create_dir_all(&dir);
        Self::con_ruta(dir.join("memoria.db"))
    }

    pub fn con_ruta(ruta_db: PathBuf) -> Arc<Self> {
        let motor = Arc::new(Self {
            ruta_db,
            lock_escr: Mutex::new(()),
        });
        if let Ok(conn) = motor.abrir_conn() {
            let _ = conn.execute_batch(DDL_MEMORIA);
        }
        motor
    }

    fn abrir_conn(&self) -> Result<Connection, String> {
        if let Some(parent) = self.ruta_db.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(&self.ruta_db)
            .map_err(|e| format!("No se pudo abrir memoria.db: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&self.ruta_db, fs::Permissions::from_mode(0o600));
        conn.execute_batch(DDL_MEMORIA)
            .map_err(|e| format!("Error migrando esquema memoria.db: {e}"))?;
        Ok(conn)
    }

    pub fn guardar(&self, input: GuardarMemoriaInput) -> Result<EntradaMemoria, String> {
        let _g = self.lock_escr.lock().unwrap();
        let titulo_limpio = sanitizar_texto_telemetria(input.titulo.trim());
        let contenido_limpio = sanitizar_texto_telemetria(input.contenido.trim());
        if titulo_limpio.is_empty() || contenido_limpio.is_empty() {
            return Err("El título y el contenido de la memoria son obligatorios".into());
        }

        let proyecto = normalizar_proyecto_clave(&input.proyecto);
        let capa = match input.capa.as_deref().unwrap_or("decision") {
            c @ ("core" | "decision" | "arquitectura" | "bugfix" | "preferencia" | "episodio") => {
                c.to_owned()
            }
            _ => "decision".to_owned(),
        };

        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| s.starts_with("mem_") && s.len() >= 12)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let rnd = super::cripto_pq::csprng_bytes::<8>().unwrap_or([0x42; 8]);
                format!("mem_{}", hex::encode(rnd))
            });

        let tags_limpias: Vec<String> = input
            .tags
            .into_iter()
            .map(|t| sanitizar_texto_telemetria(t.trim()))
            .filter(|t| !t.is_empty())
            .take(12)
            .collect();
        let tags_json = serde_json::to_string(&tags_limpias).unwrap_or_else(|_| "[]".into());

        let mut vinculos: Vec<VinculoArchivoMemoria> = Vec::new();
        for r in input.archivos_vinculados.into_iter().take(16) {
            let r_trim = r.trim();
            if r_trim.is_empty() {
                continue;
            }
            let (ruta_rel, hash_corto) = if proyecto != "*" {
                let base = Path::new(&proyecto);
                let pb = if Path::new(r_trim).is_absolute() {
                    PathBuf::from(r_trim)
                } else {
                    base.join(r_trim)
                };
                let rel = pb
                    .strip_prefix(base)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| r_trim.to_owned());
                (rel, hash_archivo_corto(&pb))
            } else {
                (r_trim.to_owned(), None)
            };
            vinculos.push(VinculoArchivoMemoria {
                ruta: ruta_rel,
                hash_corto,
            });
        }
        let archivos_json = serde_json::to_string(&vinculos).unwrap_or_else(|_| "[]".into());

        let commit_hash = head_git_actual(&proyecto);
        let texto_emb = format!("{} {} {}", titulo_limpio, contenido_limpio, tags_limpias.join(" "));
        let emb = calcular_embedding_local(&texto_emb);
        let emb_bytes = embedding_a_bytes(&emb);
        let ts = ahora_ms();

        let mut conn = self.abrir_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let reemplaza_id = input
            .reemplaza_a
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != id)
            .map(str::to_owned);

        if let Some(ref id_viejo) = reemplaza_id {
            tx.execute(
                "UPDATE memorias
                 SET obsoleta = 1,
                     reemplazada_por = ?1,
                     motivo_obsoleta = ?2,
                     actualizado_ms = ?3
                 WHERE id = ?4",
                params![
                    id,
                    format!("Reemplazada por decisión más reciente ({id})"),
                    ts,
                    id_viejo
                ],
            )
            .map_err(|e| e.to_string())?;
        }

        let id_mismo_titulo: Option<String> = tx
            .query_row(
                "SELECT id FROM memorias
                 WHERE proyecto = ?1 AND capa = ?2 AND lower(titulo) = lower(?3)
                   AND obsoleta = 0 AND id != ?4
                 ORDER BY actualizado_ms DESC LIMIT 1",
                params![proyecto, capa, titulo_limpio, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let reemplaza_efectivo = reemplaza_id.or(id_mismo_titulo.clone());
        if let Some(ref id_dup) = id_mismo_titulo {
            tx.execute(
                "UPDATE memorias
                 SET obsoleta = 1,
                     reemplazada_por = ?1,
                     motivo_obsoleta = ?2,
                     actualizado_ms = ?3
                 WHERE id = ?4",
                params![
                    id,
                    format!("Actualizada por versión más reciente ({id})"),
                    ts,
                    id_dup
                ],
            )
            .map_err(|e| e.to_string())?;
        }

        tx.execute(
            "INSERT INTO memorias (
                id, proyecto, capa, titulo, contenido, tags_json, archivos_json,
                commit_hash, conv_id, reemplaza_a, obsoleta, motivo_obsoleta,
                creado_ms, actualizado_ms, embedding
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, NULL, ?11, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                capa = excluded.capa,
                titulo = excluded.titulo,
                contenido = excluded.contenido,
                tags_json = excluded.tags_json,
                archivos_json = excluded.archivos_json,
                commit_hash = excluded.commit_hash,
                reemplaza_a = COALESCE(excluded.reemplaza_a, memorias.reemplaza_a),
                obsoleta = 0,
                motivo_obsoleta = NULL,
                actualizado_ms = excluded.actualizado_ms,
                embedding = excluded.embedding",
            params![
                id,
                proyecto,
                capa,
                titulo_limpio,
                contenido_limpio,
                tags_json,
                archivos_json,
                commit_hash,
                input.conv_id,
                reemplaza_efectivo,
                ts,
                emb_bytes
            ],
        )
        .map_err(|e| format!("Error guardando memoria: {e}"))?;

        tx.execute("DELETE FROM memorias_fts WHERE mem_id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO memorias_fts (mem_id, titulo, contenido, tags) VALUES (?1, ?2, ?3, ?4)",
            params![id, titulo_limpio, contenido_limpio, tags_limpias.join(" ")],
        )
        .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;

        if capa == "core" || input.sincronizar_core_md == Some(true) {
            let _ = self.sincronizar_core_markdown_disco(&proyecto);
        }

        Ok(EntradaMemoria {
            id,
            proyecto,
            capa,
            titulo: titulo_limpio,
            contenido: contenido_limpio,
            tags: tags_limpias,
            archivos_vinculados: vinculos,
            commit_hash,
            conv_id: input.conv_id,
            reemplaza_a: reemplaza_efectivo,
            reemplazada_por: None,
            obsoleta: false,
            motivo_obsoleta: None,
            feedback_humano: 0,
            usos: 0,
            creado_ms: ts,
            actualizado_ms: ts,
            score_bm25: 1.0,
            score_vector: 1.0,
            score_final: 1.0,
            archivos_alterados: false,
        })
    }

    pub fn buscar(
        &self,
        req: BuscarMemoriaInput,
        telemetria: Option<&MotorTelemetria>,
    ) -> Result<ResultadoBusquedaMemoria, String> {
        let t0 = Instant::now();
        let proyecto = normalizar_proyecto_clave(&req.proyecto);
        let limite = req.limite.unwrap_or(8).clamp(1, 50);
        let incluir_obs = req.incluir_obsoletas.unwrap_or(false);
        let peso_bm25 = req.peso_bm25.unwrap_or(0.45).clamp(0.0, 1.0);
        let peso_vec = req.peso_vector.unwrap_or(0.55).clamp(0.0, 1.0);
        let decay_dias = req.decay_dias.unwrap_or(45.0).max(3.0);

        let conn = self.abrir_conn()?;

        let total_activas: usize = conn
            .query_row(
                "SELECT COUNT(*) FROM memorias WHERE (proyecto = ?1 OR proyecto = '*') AND obsoleta = 0",
                params![proyecto],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize;

        let consulta_limpia = req.consulta.trim();

        let mut bm25_ranks: HashMap<String, (usize, f64)> = HashMap::new();
        let terminos = tokenizar_semantica(consulta_limpia);
        if !terminos.is_empty() {
            let fts_query = terminos
                .iter()
                .take(10)
                .map(|t| format!("\"{}\"*", t.replace('"', "")))
                .collect::<Vec<_>>()
                .join(" OR ");
            if let Ok(mut stmt) = conn.prepare(
                "SELECT mem_id, bm25(memorias_fts, 0.0, 2.2, 1.0, 1.4) AS bscore
                 FROM memorias_fts
                 WHERE memorias_fts MATCH ?1
                 ORDER BY bscore ASC
                 LIMIT 60",
            ) {
                if let Ok(rows) = stmt.query_map(params![fts_query], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
                }) {
                    let lista: Vec<(String, f64)> = rows.flatten().collect();

                    let max_mag = lista
                        .iter()
                        .map(|(_, s)| (-*s).max(0.0))
                        .fold(0.0_f64, f64::max)
                        .max(1e-6);
                    for (rank_idx, (mid, raw_s)) in lista.into_iter().enumerate() {
                        let norm = ((-raw_s).max(0.0) / max_mag).clamp(0.0, 1.0);
                        bm25_ranks.insert(mid, (rank_idx + 1, norm));
                    }
                }
            }
        }

        let emb_q = calcular_embedding_local(consulta_limpia);
        let mut stmt = conn
            .prepare(
                "SELECT id, proyecto, capa, titulo, contenido, tags_json, archivos_json,
                        commit_hash, conv_id, reemplaza_a, reemplazada_por, obsoleta,
                        motivo_obsoleta, feedback_humano, usos, creado_ms, actualizado_ms, embedding
                 FROM memorias
                 WHERE (proyecto = ?1 OR proyecto = '*')
                   AND (?2 = 1 OR obsoleta = 0)
                 ORDER BY actualizado_ms DESC
                 LIMIT 400",
            )
            .map_err(|e| e.to_string())?;

        let ahora = ahora_ms();
        let mut candidatos: Vec<(EntradaMemoria, Option<usize>, f64)> = Vec::new();
        let mut ids_auto_obsoletas: Vec<(String, String)> = Vec::new();

        let filas = stmt
            .query_map(params![proyecto, if incluir_obs { 1 } else { 0 }], |row| {
                let tags_s: String = row.get(5)?;
                let arch_s: String = row.get(6)?;
                let emb_b: Vec<u8> = row.get(17)?;
                Ok((
                    EntradaMemoria {
                        id: row.get(0)?,
                        proyecto: row.get(1)?,
                        capa: row.get(2)?,
                        titulo: row.get(3)?,
                        contenido: row.get(4)?,
                        tags: serde_json::from_str(&tags_s).unwrap_or_default(),
                        archivos_vinculados: serde_json::from_str(&arch_s).unwrap_or_default(),
                        commit_hash: row.get(7)?,
                        conv_id: row.get(8)?,
                        reemplaza_a: row.get(9)?,
                        reemplazada_por: row.get(10)?,
                        obsoleta: row.get::<_, i64>(11)? != 0,
                        motivo_obsoleta: row.get(12)?,
                        feedback_humano: row.get(13)?,
                        usos: row.get(14)?,
                        creado_ms: row.get(15)?,
                        actualizado_ms: row.get(16)?,
                        score_bm25: 0.0,
                        score_vector: 0.0,
                        score_final: 0.0,
                        archivos_alterados: false,
                    },
                    emb_b,
                ))
            })
            .map_err(|e| e.to_string())?;

        for item in filas.flatten() {
            let (mut mem, emb_b) = item;
            if !incluir_obs && mem.feedback_humano < 0 {
                continue;
            }

            if !mem.obsoleta && mem.proyecto != "*" && !mem.archivos_vinculados.is_empty() {
                let base = Path::new(&mem.proyecto);
                if base.exists() {
                    let mut eliminados = 0usize;
                    let mut alterados = 0usize;
                    for vinc in &mem.archivos_vinculados {
                        let pb = base.join(&vinc.ruta);
                        if !pb.exists() {
                            eliminados += 1;
                        } else if let Some(ref h_prev) = vinc.hash_corto {
                            if let Some(h_act) = hash_archivo_corto(&pb) {
                                if &h_act != h_prev {
                                    alterados += 1;
                                }
                            }
                        }
                    }
                    if eliminados == mem.archivos_vinculados.len() {
                        let motivo = "Archivos vinculados eliminados del repositorio".to_owned();
                        ids_auto_obsoletas.push((mem.id.clone(), motivo.clone()));
                        mem.obsoleta = true;
                        mem.motivo_obsoleta = Some(motivo);
                        if !incluir_obs {
                            continue;
                        }
                    } else if alterados > 0 || eliminados > 0 {
                        mem.archivos_alterados = true;
                    }
                }
            }

            let sim_vec = if terminos.is_empty() {
                0.5
            } else {
                bytes_a_embedding(&emb_b)
                    .map(|e| coseno_embeddings(&emb_q, &e))
                    .unwrap_or(0.0)
            };
            let (rank_bm, s_bm) = bm25_ranks
                .get(&mem.id)
                .map(|&(rk, sc)| (Some(rk), sc))
                .unwrap_or((None, 0.0));

            mem.score_bm25 = (s_bm * 1000.0).round() / 1000.0;
            mem.score_vector = (sim_vec * 1000.0).round() / 1000.0;
            candidatos.push((mem, rank_bm, sim_vec));
        }
        drop(stmt);

        if !ids_auto_obsoletas.is_empty() {
            if let Ok( _g ) = self.lock_escr.try_lock() {
                for (mid, mot) in &ids_auto_obsoletas {
                    let _ = conn.execute(
                        "UPDATE memorias SET obsoleta = 1, motivo_obsoleta = ?1, actualizado_ms = ?2 WHERE id = ?3",
                        params![mot, ahora, mid],
                    );
                }
            }
        }

        candidatos.sort_by(|a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let suma_pesos = (peso_bm25 + peso_vec).max(1e-6);
        let wb = peso_bm25 / suma_pesos;
        let wv = peso_vec / suma_pesos;

        let mut resultados: Vec<EntradaMemoria> = candidatos
            .into_iter()
            .enumerate()
            .map(|(idx_vec, (mut mem, rank_bm, sim_vec))| {
                let r_vec = (idx_vec + 1) as f64;
                let rrf_vec = 1.0 / (25.0 + r_vec);
                let rrf_bm = rank_bm.map(|r| 1.0 / (25.0 + r as f64)).unwrap_or(0.0);

                let rrf_norm = ((wb * rrf_bm + wv * rrf_vec) * 26.0).clamp(0.0, 1.0);
                let directo = (wb * mem.score_bm25 + wv * sim_vec).clamp(0.0, 1.0);
                let base_score = if terminos.is_empty() {
                    0.85
                } else {
                    0.35 * rrf_norm + 0.65 * directo
                };

                let edad_dias = ((ahora - mem.actualizado_ms).max(0) as f64) / 86_400_000.0;

                let tau = if matches!(mem.capa.as_str(), "core" | "arquitectura") {
                    decay_dias * 3.0
                } else {
                    decay_dias
                };
                let factor_decay = (-edad_dias / tau).exp().clamp(0.35, 1.0);
                let factor_vigencia = if mem.obsoleta {
                    0.25
                } else if mem.archivos_alterados {
                    0.72
                } else {
                    1.0
                };
                let factor_fb = if mem.feedback_humano > 0 { 1.12 } else { 1.0 };

                mem.score_final =
                    ((base_score * factor_decay * factor_vigencia * factor_fb).clamp(0.0, 1.0) * 1000.0)
                        .round()
                        / 1000.0;
                mem
            })
            .collect();

        resultados.sort_by(|a, b| {
            b.score_final
                .partial_cmp(&a.score_final)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.actualizado_ms.cmp(&a.actualizado_ms))
        });
        resultados.truncate(limite);

        let latencia_ms = t0.elapsed().as_millis() as u64;

        if let Some(tel) = telemetria {
            tel.registrar_memoria(RegistroMemoriaInput {
                ts_ms: Some(ahora),
                proyecto: proyecto.clone(),
                modo: "pull".into(),
                latencia_ms: Some(latencia_ms as i64),
                candidatos: candidatos_telemetria(&resultados, &[], ahora),
                ..Default::default()
            });
        }

        Ok(ResultadoBusquedaMemoria {
            proyecto,
            consulta: sanitizar_texto_telemetria(consulta_limpia),
            latencia_ms,
            total_activas_proyecto: total_activas,
            resultados,
        })
    }

    pub fn timeline(
        &self,
        proyecto: &str,
        limite: Option<usize>,
        incluir_obsoletas: bool,
    ) -> Result<Value, String> {
        let proy = normalizar_proyecto_clave(proyecto);
        let lim = limite.unwrap_or(40).clamp(1, 200);
        let conn = self.abrir_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, proyecto, capa, titulo, contenido, tags_json, archivos_json,
                        commit_hash, conv_id, reemplaza_a, reemplazada_por, obsoleta,
                        motivo_obsoleta, feedback_humano, usos, creado_ms, actualizado_ms
                 FROM memorias
                 WHERE (?1 = '*' OR proyecto = ?1 OR proyecto = '*')
                   AND (?2 = 1 OR obsoleta = 0)
                 ORDER BY actualizado_ms DESC
                 LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;

        let items: Vec<EntradaMemoria> = stmt
            .query_map(
                params![proy, if incluir_obsoletas { 1 } else { 0 }, lim as i64],
                |row| {
                    let tags_s: String = row.get(5)?;
                    let arch_s: String = row.get(6)?;
                    Ok(EntradaMemoria {
                        id: row.get(0)?,
                        proyecto: row.get(1)?,
                        capa: row.get(2)?,
                        titulo: row.get(3)?,
                        contenido: row.get(4)?,
                        tags: serde_json::from_str(&tags_s).unwrap_or_default(),
                        archivos_vinculados: serde_json::from_str(&arch_s).unwrap_or_default(),
                        commit_hash: row.get(7)?,
                        conv_id: row.get(8)?,
                        reemplaza_a: row.get(9)?,
                        reemplazada_por: row.get(10)?,
                        obsoleta: row.get::<_, i64>(11)? != 0,
                        motivo_obsoleta: row.get(12)?,
                        feedback_humano: row.get(13)?,
                        usos: row.get(14)?,
                        creado_ms: row.get(15)?,
                        actualizado_ms: row.get(16)?,
                        score_bm25: 0.0,
                        score_vector: 0.0,
                        score_final: 1.0,
                        archivos_alterados: false,
                    })
                },
            )
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        let core_md = self.leer_estado_core_markdown(&proy);
        Ok(json!({
            "proyecto": proy,
            "total": items.len(),
            "coreMarkdown": core_md,
            "memorias": items,
        }))
    }

    pub fn calificar_o_cambiar_estado(
        &self,
        id: &str,
        feedback: Option<i64>,
        obsoleta: Option<bool>,
        eliminar: bool,
    ) -> Result<Value, String> {
        let _g = self.lock_escr.lock().unwrap();
        let conn = self.abrir_conn()?;
        if eliminar {
            conn.execute("DELETE FROM memorias WHERE id = ?1", params![id])
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM memorias_fts WHERE mem_id = ?1", params![id])
                .map_err(|e| e.to_string())?;
            return Ok(json!({ "ok": true, "eliminada": id }));
        }
        let ts = ahora_ms();
        if let Some(fb) = feedback {
            conn.execute(
                "UPDATE memorias SET feedback_humano = ?1, obsoleta = CASE WHEN ?1 = -2 THEN 1 ELSE obsoleta END, actualizado_ms = ?2 WHERE id = ?3",
                params![fb.clamp(-2, 1), ts, id],
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(obs) = obsoleta {
            conn.execute(
                "UPDATE memorias SET obsoleta = ?1, motivo_obsoleta = CASE WHEN ?1 = 1 THEN COALESCE(motivo_obsoleta, 'Marcada manualmente como obsoleta') ELSE NULL END, actualizado_ms = ?2 WHERE id = ?3",
                params![if obs { 1 } else { 0 }, ts, id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(json!({ "ok": true, "id": id }))
    }

    pub fn preparar_push_turno(
        &self,
        proyecto: &str,
        prompt_usuario: &str,
        umbral_push: f64,
        max_tokens: usize,
        peso_bm25: Option<f64>,
        peso_vector: Option<f64>,
        decay_dias: Option<f64>,
        telemetria: &MotorTelemetria,
        turno_clave: Option<String>,
        huellas_vistas: &[String],
    ) -> Result<ResultadoPushMemoria, String> {
        let inicio = Instant::now();
        let mut resultado = self.calcular_push(
            proyecto, prompt_usuario, umbral_push, max_tokens, peso_bm25, peso_vector, decay_dias,
        );
        let mut registro = RegistroMemoriaInput {
            proyecto: normalizar_proyecto_clave(proyecto),
            turno_clave,
            modo: "push".into(),
            ..Default::default()
        };
        match &mut resultado {
            Ok(push) => {
                if push.huella_bloque.as_ref().is_some_and(|h| huellas_vistas.contains(h)) {
                    push.inyectar = false;
                    push.bloque_usuario.clear();
                    push.tokens_estimados = 0;
                    if let Some(candidatos) = push.candidatos_telemetria.as_array_mut() {
                        for candidato in candidatos {
                            candidato["inyectada"] = json!(false);
                        }
                    }
                }
                registro.latencia_ms = push.latencia_ms.and_then(|ms| i64::try_from(ms).ok());
                registro.tokens_inyectados = push.tokens_estimados as i64;
                registro.candidatos = push.candidatos_telemetria.clone();
            }
            Err(_) => {
                registro.modo = "push_error".into();
                registro.latencia_ms = i64::try_from(inicio.elapsed().as_millis()).ok();
            }
        }
        telemetria.registrar_memoria(registro);
        resultado
    }

    fn calcular_push(
        &self,
        proyecto: &str,
        prompt_usuario: &str,
        umbral_push: f64,
        max_tokens: usize,
        peso_bm25: Option<f64>,
        peso_vector: Option<f64>,
        decay_dias: Option<f64>,
    ) -> Result<ResultadoPushMemoria, String> {
        let t0 = Instant::now();
        let q = prompt_usuario.trim();
        if q.len() < 4 || q.starts_with('/') {
            return Ok(ResultadoPushMemoria {
                inyectar: false,
                bloque_usuario: String::new(),
                tokens_estimados: 0,
                latencia_ms: None,
                candidatos_telemetria: json!([]),
                memorias_usadas: Vec::new(),
                huella_bloque: None,
            });
        }

        let res = self.buscar(
            BuscarMemoriaInput {
                proyecto: proyecto.to_owned(),
                consulta: q.to_owned(),
                limite: Some(8),
                incluir_obsoletas: Some(false),
                peso_bm25,
                peso_vector,
                decay_dias,
                modo_telemetria: None,
            },
            None,
        )?;

        let umbral = umbral_push.clamp(0.25, 0.99);
        let max_tok = max_tokens.clamp(120, 2400);
        let max_bytes = max_tok * 4;

        let mut seleccionadas = Vec::new();
        let mut cuerpo = String::new();
        for m in &res.resultados {
            if m.obsoleta || m.archivos_alterados || m.score_final < umbral {
                continue;
            }
            let linea = formato_memoria_push(m);
            if cuerpo.len() + linea.len() > max_bytes && !seleccionadas.is_empty() {
                break;
            }
            if cuerpo.len() + linea.len() <= max_bytes {
                cuerpo.push_str(&linea);
                seleccionadas.push(m.clone());
            }
            if seleccionadas.len() >= 4 {
                break;
            }
        }

        let bloque_usuario = if seleccionadas.is_empty() {
            String::new()
        } else {
            format!(
                "[Memoria verificada del proyecto (inyectada en turno de usuario sin alterar Prompt Cache):]\n{}\n",
                cuerpo.trim_end()
            )
        };
        let tokens_est = bloque_usuario.len().div_ceil(4);
        let latencia_ms = t0.elapsed().as_millis() as u64;

        if !seleccionadas.is_empty() {
            if let Ok(conn) = self.abrir_conn() {
                for m in &seleccionadas {
                    let _ = conn.execute(
                        "UPDATE memorias SET usos = usos + 1 WHERE id = ?1",
                        params![m.id],
                    );
                }
            }
        }

        let huella_bloque = (!seleccionadas.is_empty()).then(|| {
            let prefijo: Vec<_> = bloque_usuario.encode_utf16().take(140).flat_map(u16::to_le_bytes).collect();
            hex::encode(Sha256::digest(prefijo))
        });
        Ok(ResultadoPushMemoria {
            inyectar: !seleccionadas.is_empty(),
            bloque_usuario,
            tokens_estimados: tokens_est,
            latencia_ms: Some(latencia_ms),
            candidatos_telemetria: candidatos_telemetria(&res.resultados, &seleccionadas, ahora_ms()),
            memorias_usadas: seleccionadas,
            huella_bloque,
        })
    }

    pub fn leer_estado_core_markdown(&self, proyecto: &str) -> Value {
        if proyecto.is_empty() || proyecto == "*" {
            return json!({ "disponible": false });
        }
        let base = Path::new(proyecto);
        if !base.exists() {
            return json!({ "disponible": false });
        }
        let ruta_indeev = base.join(".indeev/memory.md");
        let contenido_indeev = fs::read_to_string(&ruta_indeev).ok();
        let tiene_claude = base.join("CLAUDE.md").is_file();
        let tiene_agents = base.join("AGENTS.md").is_file();

        json!({
            "disponible": true,
            "rutaIndeev": ruta_indeev.to_string_lossy(),
            "existeIndeev": contenido_indeev.is_some(),
            "bytesIndeev": contenido_indeev.as_ref().map(|s| s.len()).unwrap_or(0),
            "contenidoIndeev": contenido_indeev.unwrap_or_default(),
            "tieneClaudeMd": tiene_claude,
            "tieneAgentsMd": tiene_agents,
        })
    }

    pub fn sincronizar_core_markdown_disco(&self, proyecto: &str) -> Result<Value, String> {
        let proy = normalizar_proyecto_clave(proyecto);
        if proy == "*" {
            return Err("Indica la carpeta de un proyecto para sincronizar `.indeev/memory.md`".into());
        }
        let base = Path::new(&proy);
        if !base.is_dir() {
            return Err("La carpeta del proyecto no existe".into());
        }
        let conn = self.abrir_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT titulo, contenido FROM memorias
                 WHERE proyecto = ?1 AND capa = 'core' AND obsoleta = 0
                 ORDER BY actualizado_ms DESC LIMIT 20",
            )
            .map_err(|e| e.to_string())?;
        let items: Vec<(String, String)> = stmt
            .query_map(params![proy], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();

        let mut md = String::from("# Memoria Core del Proyecto (indeev-code)\n\n");
        if items.is_empty() {
            md.push_str("_(Sin invariantes core registradas aún)_\n");
        } else {
            for (tit, cont) in items {
                let linea = format!("- **{}**: {}\n", tit, cont.replace('\n', " "));
                if md.len() + linea.len() > MAX_CORE_MARKDOWN_BYTES {
                    break;
                }
                md.push_str(&linea);
            }
        }

        let dir_indeev = base.join(".indeev");
        if let Ok(meta_dir) = fs::symlink_metadata(&dir_indeev) {
            if meta_dir.file_type().is_symlink() {
                return Err("Se rechazó sincronizar .indeev/memory.md porque .indeev es un enlace simbólico".into());
            }
        }
        fs::create_dir_all(&dir_indeev).map_err(|e| e.to_string())?;
        let ruta_md = dir_indeev.join("memory.md");
        if let Ok(meta_md) = fs::symlink_metadata(&ruta_md) {
            if meta_md.file_type().is_symlink() {
                return Err("Se rechazó escribir .indeev/memory.md porque apunta a un enlace simbólico".into());
            }
        }
        fs::write(&ruta_md, md.as_bytes()).map_err(|e| e.to_string())?;
        Ok(json!({
            "ok": true,
            "ruta": ruta_md.to_string_lossy(),
            "bytes": md.len(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memoria_contradiccion_temporal_y_scrubber_de_secretos() {
        let tmp = std::env::temp_dir().join(format!("indeev_mem_test_{}", ahora_ms()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let db = tmp.join("memoria_test.db");
        let proy = tmp.to_string_lossy().into_owned();

        let motor = MotorMemoria::con_ruta(db);
        let telemetria = MotorTelemetria::con_ruta(tmp.join("telemetria_test.db"));

        let tok_falso = concat!("ghp", "_1234567890abcdefghijABCDEF");
        let mem_a = motor
            .guardar(GuardarMemoriaInput {
                proyecto: proy.clone(),
                capa: Some("arquitectura".into()),
                titulo: "Estrategia de sesion".into(),
                contenido: format!("Usamos libreria AlphaAuth con llave {tok_falso} en el backend."),
                tags: vec!["auth".into(), "backend".into()],
                ..Default::default()
            })
            .expect("guardar A");

        assert!(
            !mem_a.contenido.contains(tok_falso),
            "el Secret Scrubber debe redactar tokens antes de persistir en memoria.db"
        );
        assert!(mem_a.contenido.contains("[REDACTED_FORGE_TOKEN]"));

        let mem_b = motor
            .guardar(GuardarMemoriaInput {
                proyecto: proy.clone(),
                capa: Some("arquitectura".into()),
                titulo: "Estrategia de sesion v2".into(),
                contenido: "Migramos de AlphaAuth a BetaVault post-cuantico con ranuras locales.".into(),
                tags: vec!["auth".into(), "pq".into()],
                reemplaza_a: Some(mem_a.id.clone()),
                ..Default::default()
            })
            .expect("guardar B");

        let busq = motor
            .buscar(
                BuscarMemoriaInput {
                    proyecto: proy.clone(),
                    consulta: "estrategia sesion auth backend".into(),
                    limite: Some(10),
                    incluir_obsoletas: Some(false),
                    ..Default::default()
                },
                Some(&telemetria),
            )
            .expect("buscar activas");
        telemetria.flush_bloqueante();
        let trazas = telemetria.trazas(Some("memoria"), None, None).unwrap();
        let pull = &trazas["trazas"][0];
        assert_eq!(pull["modo"], "pull");
        assert!(pull["latenciaMs"].is_u64());
        assert!(!pull.to_string().contains(&mem_b.titulo));

        assert_eq!(busq.resultados.len(), 1);
        assert_eq!(busq.resultados[0].id, mem_b.id);
        assert!(
            !busq.resultados.iter().any(|m| m.id == mem_a.id),
            "la memoria obsoleta A jamás debe devolverse como vigente"
        );

        let push = motor
            .preparar_push_turno(
                &proy,
                "Necesito revisar la estrategia de sesion auth pq con BetaVault",
                0.35,
                600,
                None,
                None,
                None,
                &telemetria,
                None,
                &[],
            )
            .expect("push ok");
        assert!(push.inyectar);
        assert!(push.bloque_usuario.contains(&mem_b.id));
        assert!(!push.bloque_usuario.contains(&mem_a.id));
        assert!(push.latencia_ms.is_some());
        assert_eq!(push.candidatos_telemetria[0]["inyectada"], true);
        assert!(!push.candidatos_telemetria.to_string().contains(&mem_b.titulo));

        telemetria.flush_bloqueante();
        let trazas = telemetria.trazas(Some("memoria"), None, None).unwrap();
        let registros = trazas["trazas"].as_array().unwrap();
        assert_eq!(registros.len(), 2, "una búsqueda Pull y un solo evento Push");
        let push_mcp = registros.iter().find(|r| r["modo"] == "push").unwrap();
        assert!(push_mcp["turnoClave"].is_null());
        assert_eq!(push_mcp["tokensInyectados"], push.tokens_estimados);

        let repetido = motor.preparar_push_turno(
            &proy, "Necesito revisar la estrategia de sesion auth pq con BetaVault",
            0.35, 600, None, None, None, &telemetria,
            Some("turno-ui".into()), &[push.huella_bloque.unwrap()],
        ).unwrap();
        assert!(!repetido.inyectar);
        telemetria.flush_bloqueante();
        let trazas = telemetria.trazas(Some("memoria"), None, None).unwrap();
        let registros = trazas["trazas"].as_array().unwrap();
        assert_eq!(registros.len(), 3, "la solicitud UI genera un solo evento");
        let push_ui = registros.iter().find(|r| r["turnoClave"].is_string()).unwrap();
        assert_eq!(push_ui["tokensInyectados"], 0);
        assert_eq!(push_ui["candidatos"][0]["inyectada"], false);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn memoria_invalida_automaticamente_hecho_si_archivo_vinculado_desaparece() {
        let tmp = std::env::temp_dir().join(format!("indeev_mem_drift_{}", ahora_ms()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let archivo = tmp.join("modulo_viejo.rs");
        fs::write(&archivo, "pub fn legado() {}\n").unwrap();

        let motor = MotorMemoria::con_ruta(tmp.join("memoria_drift.db"));
        let proy = tmp.to_string_lossy().into_owned();

        let m = motor
            .guardar(GuardarMemoriaInput {
                proyecto: proy.clone(),
                capa: Some("bugfix".into()),
                titulo: "Workaround modulo viejo".into(),
                contenido: "Mantener llamada legado() en modulo_viejo.rs".into(),
                archivos_vinculados: vec!["modulo_viejo.rs".into()],
                ..Default::default()
            })
            .unwrap();

        fs::remove_file(&archivo).unwrap();

        let busq = motor
            .buscar(
                BuscarMemoriaInput {
                    proyecto: proy,
                    consulta: "legado modulo_viejo".into(),
                    incluir_obsoletas: Some(false),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(
            !busq.resultados.iter().any(|x| x.id == m.id),
            "memoria cuyo archivo vinculado desapareció debe invalidarse sola"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
