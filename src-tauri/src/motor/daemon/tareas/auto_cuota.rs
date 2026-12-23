//! Continuidad automática cuando un proveedor agota su cuota.

use super::*;
pub(super) mod relevo;
use crate::motor::daemon::cuota::{
    decidir, Decision, EstadoReenvio, IdentidadTurno, Instantanea, Pausa,
};

pub(super) fn modelo_confirmado(
    w: &Escritura<'_>, turno: &Tarea, carga: &Value, ambito: &AmbitoRetencion,
) -> R<Option<Value>> {
    let modelo = match carga.get("modeloReservaCuota") {
        Some(id) => w.tarea(id.as_str().ok_or("Identidad de reserva inválida")?)?,
        None => w.ultimo_modelo_aplicado(&ambito.hilo, &ambito.conv)?,
    };
    let Some(m) = modelo.filter(|m| m.clase == "modelo" && m.estado == "terminada" && m.motivo == "ok"
        && m.seq > turno.seq && m.conv_id == turno.conv_id && m.hilo_id == turno.hilo_id)
    else { return Ok(None); };
    let confirmada = w.carga(&m)?;
    if confirmada["chatId"].as_str() != ambito.chat.as_deref()
        || !confirmada["spec"].is_object() || !w.modelo_de_chat(&m, ambito)? {
        return Ok(None);
    }
    Ok(Some(confirmada))
}

pub(super) fn registrar(
    w: &mut Escritura<'_>,
    t: &Tarea,
    carga: &Value,
    verificado: bool,
    catalogo: Option<&Instantanea<'_>>,
    restablece_ms: Option<u64>,
    ahora: u64,
) -> R<bool> {
    let origen = &carga["alojamiento"];
    let id = IdentidadTurno {
        instancia: origen["instancia"].as_str().unwrap_or_default(),
        hilo: &t.hilo_id,
        chat: origen["chatId"].as_str().unwrap_or_default(),

        conv: if t.conv_id.is_empty() && carga["relevoElegible"] == true {
            origen["sesionMotor"].as_str().unwrap_or_default()
        } else { &t.conv_id },
        turno: &t.tarea,
        sesion_motor: origen["sesionMotor"].as_str().unwrap_or_default(),
        gen: origen["gen"].as_u64().unwrap_or_default(),
        rev: t.rev,
    };
    let proveedor = origen["proveedor"].as_str().unwrap_or_default();
    let sin_catalogo = Instantanea {
        identidad: id,
        estado_reenvio: EstadoReenvio::Elegible,
        proveedor_actual: proveedor,
        gama_actual: None,
        esfuerzo_actual: None,
        auto_cuota: false,
        vence_ms: t.ts.saturating_add(super::PLAZO_TURNO_MS),
        restablece_ms,
        candidatos: &[],
    };
    let datos = catalogo.unwrap_or(&sin_catalogo);
    let estado = if !verificado
        || t.cancelando
        || !carga["consultaId"].is_null()
        || carga["reintentos"].as_u64().unwrap_or(0) != 0
        || proveedor.is_empty()
        || datos.proveedor_actual != proveedor
    {
        json!({"estado":"revisar"})
    } else {
        match decidir(id, datos, ahora) {
            Decision::Seleccion(d) => json!({"estado":"seleccion", "proveedor":d.proveedor,
                "modelo":d.modelo, "esfuerzo":format!("{:?}", d.esfuerzo).to_ascii_lowercase()}),
            Decision::Pausa(Pausa::HastaRestablecimiento(ms)) => {
                json!({"estado":"pausa","hastaMs":ms})
            }
            Decision::Pausa(Pausa::HastaVencimiento(ms)) => json!({"estado":"vence","hastaMs":ms}),
            Decision::Pausa(Pausa::VerificarCuota) => json!({"estado":"pausa"}),
            Decision::Expirada => json!({"estado":"expirada"}),
            Decision::NoReenviar(_) => json!({"estado":"revisar"}),
        }
    };

    let mut recibo = json!({"chatId":id.chat,"gen":id.gen,"cuota":estado,
        "proveedor":proveedor,"revOrigen":id.rev,"instancia":id.instancia});

    if verificado && carga["relevoElegible"]==true {
        for k in ["alojamiento","itemId","config","c12","mensaje","adjuntos","convId","preguntaVisible",
            "contextoC12","tsC12","contextoUnicoC12","relevoElegible"] {
            if let Some(v)=carga.get(k){recibo[k]=v.clone();}
        }
    }
    w.paso(t, "fallida", "cuota", &recibo)?;
    Ok(matches!(estado["estado"].as_str(), Some("pausa" | "vence")))
}
