//! Diagnóstico con magnitudes y categorías cerradas.

use super::*;

mod compactaciones;
mod periodos;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Medicion {
    pub primer_texto_ms: Option<u64>,
    pub parcial: bool,
    pub agrupada: bool,
    pub omitidas: u64,

    pub pasos: Vec<[u64; 7]>,
}
impl Medicion {
    pub fn agregar(&mut self, c: [u64; 5], ventana: Option<u64>, inicio: Option<Instant>) {
        if self.pasos.len() >= 320 {
            self.omitidas += 1;
            self.parcial = true;
            return;
        }
        self.pasos.push([
            c[0],
            c[1],
            c[2],
            c[3],
            c[4],
            ventana.unwrap_or(0),
            inicio.map_or(0, |i| i.elapsed().as_millis() as u64),
        ]);
    }
}
pub(super) const DDL:&str="
CREATE TABLE IF NOT EXISTS medicion_turno(
 turno INTEGER PRIMARY KEY REFERENCES turnos_metricas(id) ON DELETE CASCADE,
 ts INTEGER NOT NULL, version TEXT NOT NULL, primer_texto_ms INTEGER, parcial INTEGER, agrupada INTEGER, omitidas INTEGER, pasos INTEGER,
 clase TEXT NOT NULL, herramientas INTEGER, bytes_salida INTEGER, reintentos INTEGER, texto_visible_ms INTEGER, espera_ms INTEGER);
CREATE INDEX IF NOT EXISTS medicion_ts ON medicion_turno(ts);
CREATE TABLE IF NOT EXISTS llamadas_modelo(
 turno INTEGER NOT NULL REFERENCES turnos_metricas(id) ON DELETE CASCADE,
 paso INTEGER NOT NULL, entrada INTEGER, salida INTEGER, lectura INTEGER, escritura INTEGER, razonamiento INTEGER, contexto INTEGER, desde_inicio_ms INTEGER,
 PRIMARY KEY(turno,paso)) WITHOUT ROWID;";
pub(super) fn guardar(
    tx: &Connection,
    id: i64,
    ts: i64,
    t: &RegistroTurnoInput,
) -> rusqlite::Result<()> {
    let m = t.medicion.as_ref();
    let clase = match t.clase.as_str() {
        "principal" | "rama" | "fork" | "rol" => t.clase.as_str(),
        _ => "otro",
    };
    let pasos = m.map(|m| m.pasos.len().min(320) as i64);
    tx.execute(
        "INSERT INTO medicion_turno VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![
            id,
            ts,
            env!("CARGO_PKG_VERSION"),
            m.and_then(|m| m.primer_texto_ms)
                .and_then(|n| i64::try_from(n).ok()),
            m.map(|m| m.parcial || m.pasos.len() > 320),
            m.map(|m| m.agrupada),
            m.map(|m| m.omitidas).and_then(|n| i64::try_from(n).ok()),
            pasos,
            clase,
            t.herramientas.and_then(|n| i64::try_from(n).ok()),
            t.bytes_salida.and_then(|n| i64::try_from(n).ok()),
            t.reintentos.and_then(|n| i64::try_from(n).ok()),
            t.texto_visible_ms.and_then(|n| i64::try_from(n).ok()),
            t.espera_ms.and_then(|n| i64::try_from(n).ok())
        ],
    )?;
    if let Some(m) = m {
        let mut st = tx.prepare_cached(
            "INSERT INTO llamadas_modelo VALUES(?1,?2,?3,?4,?5,?6,?7,NULLIF(?8,0),NULLIF(?9,0))",
        )?;
        for (j, p) in m.pasos.iter().take(320).enumerate() {
            let p = p.map(|v| i64::try_from(v).ok());
            st.execute(params![
                id, j as i64, p[0], p[1], p[2], p[3], p[4], p[5], p[6]
            ])?;
        }
    }
    Ok(())
}
fn periodo(c: &Connection, desde: i64, fin: i64) -> rusqlite::Result<Value> {
    let (grupos, latencia, cobertura) = periodos::turnos(c, desde, fin)?;
    let mut comp=c.query_row("SELECT count(*),count(latencia_ms),count(evento_clave),sum(tokens_antes>0 AND tokens_despues>0),
 avg(CASE WHEN tokens_antes>0 AND tokens_despues>0 THEN ratio_compresion END),sum(archivos_re_leidos_3t),sum(correccion_humana_3t),count(turno_clave)
 FROM compactacion_eventos WHERE ts_ms>=?1 AND ts_ms<?2",[desde,fin],|r|Ok(json!({"eventos":r.get::<_,i64>(0)?,"conDuracion":r.get::<_,i64>(1)?,"conIdentidad":r.get::<_,i64>(2)?,"conContadores":r.get::<_,Option<i64>>(3)?,"fraccionRestante":r.get::<_,Option<f64>>(4)?,"relecturas":r.get::<_,Option<i64>>(5)?,"correccionesPosibles":r.get::<_,Option<i64>>(6)?,"conTurno":r.get::<_,i64>(7)?})))?;
    comp["cobertura"] = compactaciones::resumir(c, desde, fin)?;
    let mem=c.query_row("SELECT count(*),count(latencia_ms),sum(tokens_inyectados),sum(feedback_humano<>0),sum(modo='simulado') FROM memoria_eventos WHERE ts_ms>=?1 AND ts_ms<?2",[desde,fin],|r|Ok(json!({"eventos":r.get::<_,i64>(0)?,"conDuracion":r.get::<_,i64>(1)?,"inyectados":r.get::<_,Option<i64>>(2)?,"etiquetados":r.get::<_,Option<i64>>(3)?,"simulados":r.get::<_,Option<i64>>(4)?})))?;
    let mut a=c.prepare("SELECT codigo,count(*) FROM anomalias_harness WHERE ts_ms>=?1 AND ts_ms<?2 GROUP BY codigo")?;
    let anomalias = a
        .query_map([desde, fin], |r| {
            Ok(json!({"tipo":r.get::<_,String>(0)?,"cantidad":r.get::<_,i64>(1)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(
        json!({"desdeMs":desde,"hastaExclusivoMs":fin,"grupos":grupos,"latencia":latencia,"cobertura":cobertura,"compactaciones":comp,"memoria":mem,"anomalias":anomalias}),
    )
}
impl MotorTelemetria {
    pub fn diagnostico(&self, dias: u32, comparar: bool) -> Result<Value, String> {
        let hasta = ahora_ms() + 1;
        let desde = hasta - i64::from(dias.clamp(1, 365)) * 86400000;
        let c =
            Connection::open_with_flags(&self.ruta_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| "No se pudo leer la telemetría")?;
        let consulta = || -> rusqlite::Result<Value> {
            c.execute_batch("BEGIN")?;
            let actual = periodo(&c, desde, hasta)?;
            let previo = if comparar {
                periodo(&c, desde - (hasta - desde), desde)?
            } else {
                Value::Null
            };
            Ok(json!({"actual":actual,"anterior":previo,"limiteLatencia":periodos::LIMITE_LATENCIA,"limiteGrupos":periodos::LIMITE_GRUPOS}))
        };
        consulta().map_err(|_| "No se pudo completar el diagnóstico local".into())
    }
}
