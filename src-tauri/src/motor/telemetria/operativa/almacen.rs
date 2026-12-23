//! Almacenamiento de los eventos operativos.

use super::*;
use rusqlite::{params, Connection, Result, Transaction};
pub(super) const PRESUPUESTO: i64 = 64 * 1024 * 1024;
const SEMANA: i64 = 7 * 86_400_000;

pub(super) fn migrar(c: &mut Connection) -> Result<Peticion> {
    let tx = c.transaction()?;
    let mut ddl=format!("CREATE TABLE IF NOT EXISTS tel_evento_v1 (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        instancia BLOB NOT NULL, seq INTEGER NOT NULL CHECK(seq>0), evento_ref BLOB NOT NULL,
        origen_ms INTEGER NOT NULL CHECK(origen_ms>0), mono_ms INTEGER NOT NULL CHECK(mono_ms>=0),
        en_lote_ms INTEGER NOT NULL CHECK(en_lote_ms>0),
        proveedor TEXT NOT NULL CHECK(proveedor IN {}), modelo_ref BLOB, clase TEXT NOT NULL CHECK(clase IN {}),
        chat_ref BLOB, conversacion_ref BLOB, hilo_ref BLOB, generacion INTEGER CHECK(generacion>=0),
        turno_clave TEXT CHECK(length(turno_clave)=70 AND substr(turno_clave,1,6)='turno-' AND
            substr(turno_clave,7) NOT GLOB '*[^0-9a-f]*'),
        operacion_ref BLOB, padre_ref BLOB, destino_ref BLOB, flujo_ref BLOB, revision INTEGER CHECK(revision>=0),
        tipo TEXT NOT NULL CHECK(tipo IN {}), calidad TEXT NOT NULL CHECK(calidad IN {}),
        causa TEXT CHECK(causa IN {}), usados INTEGER CHECK(usados>=0), capacidad INTEGER CHECK(capacidad>0),
        paso INTEGER CHECK(paso>=0), antes INTEGER CHECK(antes>=0), despues INTEGER CHECK(despues>=0),
        duracion_ms INTEGER CHECK(duracion_ms>=0), familia TEXT CHECK(familia IN {}),
        bytes_resultado INTEGER CHECK(bytes_resultado>=0), pid INTEGER CHECK(pid>1),
        inicio_proceso_us INTEGER CHECK(inicio_proceso_us>0), compartido INTEGER CHECK(compartido IN (0,1)),
        perdidos INTEGER CHECK(perdidos>0), UNIQUE(instancia,seq), UNIQUE(instancia,evento_ref),",
        Proveedor::lista(),Clase::lista(),Tipo::lista(),Calidad::lista(),Causa::lista(),Familia::lista());
    for campo in [
        "instancia",
        "evento_ref",
        "modelo_ref",
        "chat_ref",
        "conversacion_ref",
        "hilo_ref",
        "operacion_ref",
        "padre_ref",
        "destino_ref",
        "flujo_ref",
    ] {
        ddl.push_str(&format!("CHECK(length({campo})=16),"));
    }
    ddl.push_str("CHECK(tipo='brecha' OR (chat_ref NOT NULL AND hilo_ref NOT NULL AND generacion NOT NULL)),
        CHECK(turno_clave NOT NULL OR tipo NOT IN ('turno_inicio','turno_fin','contexto','compactacion_inicio',
            'compactacion_fin','herramienta_inicio','herramienta_avance','herramienta_fin')),
        CHECK(operacion_ref NOT NULL OR tipo IN ('turno_inicio','turno_fin','contexto','brecha','proceso_alta','proceso_baja')),
        CHECK(tipo NOT IN ('entrega','acuse') OR (destino_ref NOT NULL AND revision NOT NULL)),
        CHECK(causa NOT NULL OR tipo NOT IN ('turno_fin','tarea_fin','herramienta_fin','espera_inicio','brecha')),
        CHECK(tipo<>'contexto' OR calidad NOT IN ('directa','estimada') OR (usados NOT NULL AND capacidad NOT NULL)),
        CHECK(tipo<>'contexto' OR calidad<>'indisponible' OR (usados IS NULL AND capacidad IS NULL)),
        CHECK(familia NOT NULL OR tipo NOT IN ('herramienta_inicio','herramienta_avance','herramienta_fin')),
        CHECK(CASE WHEN tipo IN ('proceso_alta','proceso_baja') THEN pid NOT NULL AND inicio_proceso_us NOT NULL
            ELSE pid IS NULL AND inicio_proceso_us IS NULL AND compartido IS NULL END),
        CHECK(perdidos IS NULL OR tipo='brecha')) STRICT;
        CREATE INDEX IF NOT EXISTS idx_tel_lote_v1 ON tel_evento_v1(en_lote_ms,id);
        CREATE INDEX IF NOT EXISTS idx_tel_turno_v1 ON tel_evento_v1(turno_clave,id) WHERE turno_clave NOT NULL;
        CREATE TABLE IF NOT EXISTS tel_estado_v1 (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), epoca BLOB NOT NULL CHECK(length(epoca)=16),
            instancia BLOB NOT NULL CHECK(length(instancia)=16),
            estado TEXT NOT NULL CHECK(estado IN ('apagada','sin_fuente','activa','pausada','degradada')),
            muestra_ms INTEGER NOT NULL CHECK(muestra_ms>0), seq_observada INTEGER NOT NULL CHECK(seq_observada>=0),
            seq_confirmada INTEGER NOT NULL CHECK(seq_confirmada>=0 AND seq_confirmada<=seq_observada),
            purgado_hasta_id INTEGER NOT NULL CHECK(purgado_hasta_id>=0),
            descartados INTEGER NOT NULL CHECK(descartados>=0), errores INTEGER NOT NULL CHECK(errores>=0)) STRICT;");
    tx.execute_batch(&ddl)?;
    tx.execute(
        "INSERT OR IGNORE INTO tel_estado_v1 VALUES(1,randomblob(16),zeroblob(16),'sin_fuente',?,0,0,0,0,0)",
        [ahora_ms()],
    )?;
    let mut p = cursor(&tx)?;
    if p.productor.is_some() {
        p.incidente = aleatorio().map(|id| (id, Causa::Desconexion));
    }
    tx.commit()?;
    Ok(p)
}

pub(super) fn cursor(c: &Connection) -> Result<Peticion> {
    c.query_row(
        "SELECT epoca,instancia,seq_confirmada FROM tel_estado_v1 WHERE singleton=1",
        [],
        |r| {
            let id: Ref = r.get(1)?;
            Ok(Peticion {
                epoca: r.get(0)?,
                productor: (id != [0; 16]).then_some(id),
                hasta: r.get::<_, i64>(2)? as u64,
                ..Default::default()
            })
        },
    )
}
pub(in crate::motor::telemetria) fn vaciar(tx: &Transaction) -> Result<()> {
    if tx.table_exists(None, "tel_estado_v1")? {
        tx.execute("DELETE FROM tel_evento_v1", [])?;
        tx.execute("UPDATE tel_estado_v1 SET epoca=randomblob(16), estado='apagada', muestra_ms=?, purgado_hasta_id=0",[ahora_ms()])?;
    }
    Ok(())
}
pub(in crate::motor::telemetria) fn retener(tx: &Transaction, corte: i64, exceso: bool) -> Result<usize> {
    if !tx.table_exists(None, "tel_estado_v1")? {
        return Ok(0);
    }

    let mut q = tx.prepare_cached("SELECT id,en_lote_ms FROM tel_evento_v1 ORDER BY id LIMIT 512")?;
    let mut filas = q.query([])?;
    let mut limite = 0i64;
    while let Some(r) = filas.next()? {
        if !exceso && r.get::<_, i64>(1)? >= corte {
            break;
        }
        limite = r.get(0)?;
    }
    drop(filas);
    if limite == 0 {
        return Ok(0);
    }
    let n = tx.execute("DELETE FROM tel_evento_v1 WHERE id<=?", [limite])?;
    tx.execute(
        "UPDATE tel_estado_v1 SET purgado_hasta_id=max(purgado_hasta_id,?)",
        [limite],
    )?;
    Ok(n)
}
pub(super) fn espacio(c: &Connection) -> Result<i64> {
    c.query_row(
        "SELECT coalesce(sum(pgsize),0) FROM dbstat WHERE aggregate=1 AND
        name IN (SELECT name FROM sqlite_schema WHERE tbl_name IN ('tel_evento_v1','tel_estado_v1'))",
        [],
        |r| r.get(0),
    )
}

const COLUMNAS:&str="instancia,seq,evento_ref,origen_ms,mono_ms,proveedor,modelo_ref,clase,chat_ref,conversacion_ref,hilo_ref,generacion,turno_clave,operacion_ref,padre_ref,destino_ref,flujo_ref,revision,tipo,calidad,causa,usados,capacidad,paso,antes,despues,duracion_ms,familia,bytes_resultado,pid,inicio_proceso_us,compartido,perdidos";
fn insertar(tx: &Transaction, l: &Lote, marca: i64, previo: u64, sal: &SalProyecto) -> Result<(u64, u64)> {
    let vars = vec!["?"; COLUMNAS.split(',').count()].join(",");
    let mut alta = tx.prepare_cached(&format!(
        "INSERT INTO tel_evento_v1({COLUMNAS},en_lote_ms) VALUES({vars},?34) ON CONFLICT DO NOTHING"
    ))?;
    let mut comparar=tx.prepare_cached(&format!("SELECT EXISTS(SELECT {vars} EXCEPT SELECT {COLUMNAS} FROM tel_evento_v1 WHERE instancia=?1 AND seq=?2)"))?;
    let mut maximo = previo;
    let mut fallos = 0;

    let key = zeroize::Zeroizing::new(hmac_sha256_bytes(&*sal.0, &l.epoca));
    let alias = |id: Ref| -> Ref { hmac_sha256_bytes(&*key, &id)[..16].try_into().unwrap() };
    for h in &l.hechos {
        let t = h.titular.as_ref();
        let d = &h.datos;
        if h.seq == 0 || h.seq > l.observada || !h.valido() {
            fallos += 1;
            continue;
        }
        let valores = params![
            l.instancia,
            h.seq as i64,
            h.referencia,
            h.origen,
            h.mono as i64,
            t.map_or(Proveedor::Sistema, |t| t.proveedor).texto(),
            t.and_then(|t| t.modelo).map(alias),
            t.map_or(Clase::Sistema, |t| t.clase).texto(),
            t.map(|t| alias(t.chat)),
            t.and_then(|t| t.conversacion).map(alias),
            t.map(|t| alias(t.hilo)),
            t.map(|t| t.generacion as i64),
            t.and_then(|t| t.turno.as_deref()),
            d.operacion.map(alias),
            d.padre.map(alias),
            d.destino.map(alias),
            t.and_then(|t| t.flujo).map(alias),
            t.and_then(|t| t.revision).map(|v| v as i64),
            h.tipo.texto(),
            h.calidad.texto(),
            d.causa.map(Causa::texto),
            d.usados.map(|v| v as i64),
            d.capacidad.map(|v| v as i64),
            d.paso.map(|v| v as i64),
            d.antes.map(|v| v as i64),
            d.despues.map(|v| v as i64),
            d.duracion.map(|v| v as i64),
            d.familia.map(Familia::texto),
            d.bytes.map(|v| v as i64),
            d.pid,
            d.inicio.map(|v| v as i64),
            d.compartido,
            d.perdidos.map(|v| v as i64),
            marca
        ];

        if h.seq <= previo || alta.execute(valores)? == 0 {
            if comparar.query_row(&valores[..33], |r| r.get::<_, bool>(0))? {
                fallos += 1;
            }
        } else {
            maximo = maximo.max(h.seq);
        }
    }
    Ok((maximo, fallos))
}

impl Hecho {
    fn valido(&self) -> bool {
        use Tipo::*;
        let d = &self.datos;
        if [
            d.usados,
            d.capacidad,
            d.paso,
            d.antes,
            d.despues,
            d.duracion,
            d.bytes,
            d.inicio,
            d.perdidos,
            self.titular.as_ref().map(|t| t.generacion),
            self.titular.as_ref().and_then(|t| t.revision),
        ]
        .into_iter()
        .flatten()
        .any(|v| v > i64::MAX as u64)
        {
            return false;
        }
        if d.capacidad == Some(0)
            || d.perdidos == Some(0)
            || d.inicio == Some(0)
            || d.pid.is_some_and(|n| n <= 1)
        {
            return false;
        }
        if self.tipo == Brecha {
            return self.titular.is_none() && self.calidad == Calidad::Parcial && self.datos.causa.is_some();
        }
        let Some(t) = &self.titular else { return false };
        if t.clase == Clase::Sistema || (t.flujo.is_none() && t.revision.is_some_and(|r| r != 0)) {
            return false;
        }
        if let Some(k) = &t.turno {
            if k.len() != 70
                || !k.starts_with("turno-")
                || !k.as_bytes()[6..]
                    .iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            {
                return false;
            }
        }
        if matches!(
            self.tipo,
            Inicio | Fin | Contexto | Compactando | Compactado | Herramienta | Avance | Resultado
        ) && t.turno.is_none()
        {
            return false;
        }
        if !matches!(self.tipo, Inicio | Fin | Contexto | Alta | Baja) && d.operacion.is_none() {
            return false;
        }
        if matches!(self.tipo, Fin | Resultado | Termino | Espera) && d.causa.is_none() {
            return false;
        }
        if matches!(self.tipo, Herramienta | Avance | Resultado) != d.familia.is_some() {
            return false;
        }
        if !matches!(self.tipo, Alta | Baja)
            && (d.pid.is_some() || d.inicio.is_some() || d.compartido.is_some())
        {
            return false;
        }
        if !matches!(self.tipo, Contexto) && (d.usados.is_some() || d.capacidad.is_some() || d.paso.is_some())
        {
            return false;
        }
        if !matches!(self.tipo, Entrega | Acuse) && d.destino.is_some() {
            return false;
        }
        if d.perdidos.is_some() {
            return false;
        }
        match self.tipo {
            Entrega | Acuse => d.padre.is_some() && d.destino.is_some() && t.revision.is_some(),
            Tarea | Termino => d.padre.is_some() && (t.clase == Clase::Nativo || t.revision.is_some()),
            Contexto if self.calidad == Calidad::Indisponible => {
                d.causa.is_some() && d.usados.is_none() && d.capacidad.is_none()
            }
            Contexto => d.usados.is_some() && d.capacidad.is_some(),
            Alta | Baja => d.pid.is_some() && d.inicio.is_some(),
            _ => true,
        }
    }
}

pub(super) fn escribir(
    c: &mut Connection,
    sal: &SalProyecto,
    l: &Lote,
    estado: &str,
    errores: u64,
    exceso: bool,
) -> Result<(Peticion, u64)> {
    let tx = c.transaction()?;
    let p = cursor(&tx)?;
    if p.epoca != l.epoca {
        return Ok((p, 0));
    }
    let misma = p.productor == Some(l.instancia);
    let marca = ahora_ms();
    let (hasta, fallos) = insertar(&tx, l, marca, if misma { p.hasta } else { 0 }, sal)?;
    retener(&tx, marca - SEMANA, exceso)?;
    tx.execute(
        "UPDATE tel_estado_v1 SET instancia=?1, estado=?2,muestra_ms=?3,
        seq_observada=max(iif(?4,seq_observada,0),?5),seq_confirmada=?6,
        descartados=max(iif(?4,descartados,0),?7),errores=max(iif(?4,errores,0),?8)+?9 WHERE singleton=1",
        params![
            l.instancia,
            if fallos > 0 { "degradada" } else { estado },
            marca,
            misma,
            l.observada as i64,
            hasta as i64,
            l.descartados as i64,
            l.errores.max(errores) as i64,
            fallos as i64
        ],
    )?;
    tx.commit()?;
    Ok((
        Peticion {
            productor: Some(l.instancia),
            hasta: l.hechos.last().map_or(hasta, |h| hasta.max(h.seq)),
            ..p
        },
        fallos,
    ))
}
