//! Cobertura de turnos por ventana de tiempo.

use super::*;

pub(super) const LIMITE_LATENCIA: i64 = 50_000;
pub(super) const LIMITE_GRUPOS: i64 = 200;

const METRICAS_LATENCIA: [&str; 4] = ["turno", "primerTextoMotor", "primerTextoUI", "permisos"];

const SQL_GRUPOS: &str = "
 SELECT t.proveedor, t.modelo, COALESCE(m.version,'anterior') AS version,
        COALESCE(m.clase,'desconocida') AS clase,
        count(*) AS turnos, sum(t.ok), sum(t.tokens_in), sum(t.cache_read_tokens),
        sum(t.tokens_out), sum(t.tok_efectivos), sum(m.pasos), sum(m.omitidas),
        sum(m.parcial), sum(m.agrupada), sum(m.herramientas), sum(m.bytes_salida),
        sum(m.reintentos), sum(t.num_errores_tool), count(t.turno_clave),
        sum(t.duracion_ms), count(m.pasos),
        sum(CASE WHEN json_valid(t.experimento_flags)
                 THEN coalesce(json_extract(t.experimento_flags,'$.rutasOmitidas'),0) END),
        count(*) OVER () AS total_grupos,
        sum(count(*)) OVER () AS total_turnos,
        sum(count(t.duracion_ms)) OVER () AS con_duracion,
        sum(count(m.primer_texto_ms)) OVER () AS con_primer_texto,
        sum(count(m.texto_visible_ms)) OVER () AS con_texto_visible,
        sum(count(m.espera_ms)) OVER () AS con_espera,
        sum(count(m.turno)) OVER () AS con_medicion,
        sum(count(m.pasos)) OVER () AS con_detalle
 FROM turnos_metricas t LEFT JOIN medicion_turno m ON t.id=m.turno
 WHERE t.ts_ms>=?1 AND t.ts_ms<?2
 GROUP BY 1,2,3,4
 ORDER BY turnos DESC, t.proveedor, t.modelo, version, clase
 LIMIT ?3";

const SQL_LATENCIA: &str = "
 SELECT t.duracion_ms, m.primer_texto_ms, m.texto_visible_ms, m.espera_ms
 FROM turnos_metricas t LEFT JOIN medicion_turno m ON t.id=m.turno
 WHERE t.ts_ms>=?1 AND t.ts_ms<?2
 ORDER BY t.ts_ms DESC, t.id ASC LIMIT ?3";

#[derive(Default)]
struct Grupos {
    filas: Vec<Value>,
    total_grupos: i64,
    total_turnos: i64,
    turnos_incluidos: i64,
    con_medicion: i64,
    con_detalle: i64,
    observaciones: [i64; 4],
}

fn grupos(c: &Connection, desde: i64, fin: i64) -> rusqlite::Result<Grupos> {
    let mut st = c.prepare_cached(SQL_GRUPOS)?;
    let mut rs = st.query([desde, fin, LIMITE_GRUPOS])?;
    let mut grupos = Grupos::default();
    let campos = [
        "turnos",
        "correctos",
        "entrada",
        "lectura",
        "salida",
        "efectivos",
        "pasos",
        "omitidos",
        "parciales",
        "agrupados",
        "herramientas",
        "bytesSalida",
        "reintentos",
        "errores",
        "vinculados",
        "duracionMs",
        "conDetalle",
        "rutasOmitidas",
    ];
    while let Some(r) = rs.next()? {
        if grupos.filas.is_empty() {
            grupos.total_grupos = r.get("total_grupos")?;
            grupos.total_turnos = r.get("total_turnos")?;
            grupos.con_medicion = r.get("con_medicion")?;
            grupos.con_detalle = r.get("con_detalle")?;
            grupos.observaciones = [
                r.get("con_duracion")?,
                r.get("con_primer_texto")?,
                r.get("con_texto_visible")?,
                r.get("con_espera")?,
            ];
        }
        grupos.turnos_incluidos += r.get::<_, i64>(4)?;
        let mut fila = json!({
            "proveedor": r.get::<_, String>(0)?,
            "modelo": r.get::<_, String>(1)?,
            "version": r.get::<_, String>(2)?,
            "clase": r.get::<_, String>(3)?,
        });
        for (j, campo) in campos.into_iter().enumerate() {
            fila[campo] = if campo == "efectivos" {
                json!(r.get::<_, f64>(j + 4)?)
            } else {
                json!(r.get::<_, Option<i64>>(j + 4)?)
            };
        }
        grupos.filas.push(fila);
    }
    Ok(grupos)
}

fn latencias(
    c: &Connection,
    desde: i64,
    fin: i64,
    grupos: &Grupos,
) -> rusqlite::Result<(Value, i64)> {
    let mut st = c.prepare_cached(SQL_LATENCIA)?;
    let mut rs = st.query([desde, fin, LIMITE_LATENCIA])?;
    let mut tiempos: [Vec<i64>; 4] = Default::default();
    let mut turnos_incluidos = 0;
    while let Some(r) = rs.next()? {
        turnos_incluidos += 1;
        for (i, valores) in tiempos.iter_mut().enumerate() {
            if let Some(ms) = r.get::<_, Option<i64>>(i)? {
                valores.push(ms);
            }
        }
    }
    let mut latencia = json!({});
    for ((nombre, mut valores), disponibles) in METRICAS_LATENCIA
        .into_iter()
        .zip(tiempos)
        .zip(grupos.observaciones)
    {
        valores.sort_unstable();
        let n = valores.len();
        latencia[nombre] = json!({
            "n": n,
            "p50Ms": valores.get(n.div_ceil(2).saturating_sub(1)),
            "p95Ms": valores.get((n * 95).div_ceil(100).saturating_sub(1)),
            "disponibles": disponibles,
            "sinObservacion": grupos.total_turnos - disponibles,
            "omitidasPorLimite": disponibles - n as i64,
        });
    }
    Ok((latencia, turnos_incluidos))
}

pub(super) fn turnos(
    c: &Connection,
    desde: i64,
    fin: i64,
) -> rusqlite::Result<(Vec<Value>, Value, Value)> {
    let grupos = grupos(c, desde, fin)?;
    let (latencia, turnos_latencia) = latencias(c, desde, fin, &grupos)?;
    let grupos_incluidos = grupos.filas.len() as i64;
    let cobertura = json!({
        "turnos": grupos.total_turnos,
        "conMedicion": grupos.con_medicion,
        "conDetalle": grupos.con_detalle,
        "latencia": {
            "limite": LIMITE_LATENCIA,
            "turnosIncluidos": turnos_latencia,
            "turnosOmitidos": grupos.total_turnos - turnos_latencia,
        },
        "grupos": {
            "limite": LIMITE_GRUPOS,
            "total": grupos.total_grupos,
            "incluidos": grupos_incluidos,
            "omitidos": grupos.total_grupos - grupos_incluidos,
            "turnosIncluidos": grupos.turnos_incluidos,
            "turnosOmitidos": grupos.total_turnos - grupos.turnos_incluidos,
        },
    });
    Ok((grupos.filas, latencia, cobertura))
}
