//! Cobertura de compactaciones de contexto.

use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FILAS: &str = "
    SELECT e.proveedor_origen, e.proveedor_destino, e.tipo,
           NULLIF(e.evento_clave, '') IS NOT NULL,
           NULLIF(e.turno_clave, '') IS NOT NULL,
           e.tokens_antes, e.tokens_despues, e.latencia_ms, t.ok
    FROM compactacion_eventos e
    LEFT JOIN turnos_metricas t ON e.tipo = 'nativo'
        AND t.turno_clave = NULLIF(e.turno_clave, '')
        AND t.conv_id = e.conv_id AND e.conv_id <> ''
        AND t.proyecto = e.proyecto AND e.proyecto NOT IN ('', '*')
        AND t.proveedor = e.proveedor_origen
        AND e.proveedor_origen = e.proveedor_destino AND e.proveedor_origen <> ''
    WHERE e.ts_ms >= ?1 AND e.ts_ms < ?2";

fn proveedor(valor: &str) -> &'static str {
    match valor {
        "claude" => "claude",
        "codex" => "codex",
        "gemini" => "gemini",

        _ if valor.strip_prefix("acp:").is_some_and(|id| !id.is_empty()) => "acp",
        _ => "otro",
    }
}

fn tipo(valor: &str) -> &'static str {
    match valor {
        "nativo" => "nativa",
        "cross_provider" | "relevo_hibrido" | "relevo_instantaneo" | "destilar_ancla" => "relevo",
        _ => "otro",
    }
}

#[derive(Default)]
struct Cobertura {
    eventos: u64,
    con_clave_evento: u64,
    con_clave_turno: u64,
    con_antes: u64,
    con_despues: u64,
    con_estimacion_despues: u64,
    con_contadores: u64,
    suma_fracciones: f64,
    con_duracion: u64,
    suma_duracion_ms: f64,
    con_turno_ok: u64,
    con_turno_no_ok: u64,
}

pub(super) fn resumir(c: &Connection, desde: i64, fin: i64) -> rusqlite::Result<Value> {
    let mut grupos = BTreeMap::<_, Cobertura>::new();
    let mut sentencia = c.prepare(FILAS)?;
    let mut filas = sentencia.query([desde, fin])?;
    while let Some(fila) = filas.next()? {
        let origen = fila.get::<_, String>(0)?;
        let destino = fila.get::<_, String>(1)?;
        let tipo_persistido = fila.get::<_, String>(2)?;
        let clase = tipo(&tipo_persistido);

        let origen = if tipo_persistido == "cross_provider" && origen == destino {
            "desconocido"
        } else {
            proveedor(&origen)
        };
        let cobertura = grupos
            .entry((origen, proveedor(&destino), clase))
            .or_default();
        cobertura.eventos += 1;
        cobertura.con_clave_evento += u64::from(fila.get::<_, bool>(3)?);
        cobertura.con_clave_turno += u64::from(fila.get::<_, bool>(4)?);
        let antes = fila.get::<_, i64>(5)?;
        let despues = fila.get::<_, i64>(6)?;
        match clase {
            "nativa" => {
                cobertura.con_antes += u64::from(antes > 0);
                cobertura.con_despues += u64::from(despues > 0);
                if antes > 0 && despues > 0 {
                    cobertura.con_contadores += 1;
                    cobertura.suma_fracciones += despues as f64 / antes as f64;
                }
            }

            "relevo" => cobertura.con_estimacion_despues += u64::from(despues > 0),
            _ => {}
        }
        if let Some(ms) = fila.get::<_, Option<i64>>(7)?.filter(|&ms| ms >= 0) {
            cobertura.con_duracion += 1;
            cobertura.suma_duracion_ms += ms as f64;
        }
        match fila.get::<_, Option<i64>>(8)? {
            Some(1) => cobertura.con_turno_ok += 1,
            Some(0) => cobertura.con_turno_no_ok += 1,
            _ => {}
        }
    }

    let por_proveedor: Vec<_> = grupos
        .into_iter()
        .map(|((origen, destino, clase), g)| {
            let vinculo_turno = (clase == "nativa").then(|| {
                json!({
                    "eventosConTurnoOk": g.con_turno_ok,
                    "eventosConTurnoNoOk": g.con_turno_no_ok,
                    "eventosSinCierreVinculado": g.eventos - g.con_turno_ok - g.con_turno_no_ok,
                })
            });
            json!({
                "proveedorOrigen": origen,
                "proveedorDestino": destino,
                "tipo": clase,
                "eventos": g.eventos,
                "conClaveEvento": g.con_clave_evento,
                "conClaveTurno": g.con_clave_turno,
                "conAntes": g.con_antes,
                "conDespues": g.con_despues,
                "conEstimacionDespues": g.con_estimacion_despues,
                "sinDatoPosterior": g.eventos - g.con_despues - g.con_estimacion_despues,
                "conContadores": g.con_contadores,
                "fraccionRestante": (g.con_contadores > 0)
                    .then(|| g.suma_fracciones / g.con_contadores as f64),
                "conDuracion": g.con_duracion,
                "duracionMediaMs": (g.con_duracion > 0)
                    .then(|| g.suma_duracion_ms / g.con_duracion as f64),
                "vinculoTurno": vinculo_turno,
            })
        })
        .collect();

    Ok(json!({
        "porProveedor": por_proveedor,
        "metricasDesconocidas": {
            "solicitudes": null,
            "inicios": null,
            "erroresCompactacion": null,
            "estadoIncierto": null,
            "interrupcionesTurno": null,
            "generacionesContexto": null,
            "relecturas": null,
            "mantenimientoDiario": null,
            "correlacionConRegistroNativo": null,
        },
    }))
}
