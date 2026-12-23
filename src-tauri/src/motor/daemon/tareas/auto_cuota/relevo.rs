//! Preparación del relevo hacia otro proveedor.

use super::*;
use crate::motor::cuota_proto::{gama_de_modelo, uso_modelo_en};
use crate::motor::daemon::cuota::{Candidato, Cuota, Esfuerzo};

const CAMBIO: &str = "La reserva de cuota no corresponde al turno actual";

fn esfuerzo(e: &str) -> Option<Esfuerzo> {
    match e {
        "minimal" => Some(Esfuerzo::Minimal),
        "low" => Some(Esfuerzo::Low),
        "medium" | "" | "auto" => Some(Esfuerzo::Medium),
        "high" => Some(Esfuerzo::High),
        "xhigh" => Some(Esfuerzo::Xhigh),
        "max" => Some(Esfuerzo::Max),
        "ultra" => Some(Esfuerzo::Ultra),
        _ => None,
    }
}

fn admitido(p: &str, m: &str) -> bool {
    !m.is_empty()
        && m.len() <= 120
        && m.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        && match p {
            "claude" => m.starts_with("claude-"),
            "codex" => m.starts_with("gpt-") && !m.contains("reserve"),
            "gemini" => m.starts_with("gemini-4-"),
            _ => false,
        }
}

fn elegir(
    base: &std::path::Path,
    peticion: &Value,
    origen: &Value,
    turno: &Tarea,
    ahora: u64,
) -> Option<Value> {
    let p = origen["proveedor"].as_str()?;
    let actual = peticion["modelo"].as_str()?;
    if !matches!(p, "codex" | "gemini" | "claude")
        || matches!(actual, "" | "auto" | "predeterminado")
        || peticion["activo"] != true
    {
        return None;
    }
    let actual_esfuerzo = esfuerzo(peticion["esfuerzo"].as_str()?)?;
    let ofertas = peticion["catalogo"].as_array()?;
    let mapa = crate::motor::cuota_proto::leer_mapa(&base.join("cuotas_proto.json"));
    let modelos: Vec<_> = ofertas
        .iter()
        .take(128)
        .filter_map(|o| {
            let proveedor = o["proveedor"].as_str()?;
            let modelo = o["modelo"].as_str()?;
            if !admitido(proveedor, modelo) || p == proveedor {
                return None;
            }
            let uso = uso_modelo_en(mapa.get(proveedor)?, proveedor, modelo, ahora)?;
            let niveles: Vec<_> = o["esfuerzos"]
                .as_array()?
                .iter()
                .filter_map(|e| esfuerzo(e.as_str()?))
                .collect();
            Some((proveedor, modelo, uso, niveles))
        })
        .collect();
    let candidatos: Vec<_> = modelos
        .iter()
        .map(|(prov, m, u, niveles)| Candidato {
            proveedor: prov,
            modelo: m,
            autorizado: true,
            disponible: true,
            cuota: Some(Cuota::Medida(*u)),
            gama: Some(gama_de_modelo(m, None)),
            esfuerzos: niveles,
        })
        .collect();
    let identidad = IdentidadTurno {
        instancia: origen["instancia"].as_str()?,
        hilo: &turno.hilo_id,
        chat: origen["chatId"].as_str()?,
        conv: &turno.conv_id,
        turno: &turno.tarea,
        sesion_motor: origen["sesionMotor"].as_str()?,
        gen: origen["gen"].as_u64()?,
        rev: turno.rev,
    };
    let datos = Instantanea {
        identidad,
        estado_reenvio: EstadoReenvio::Elegible,
        proveedor_actual: p,
        gama_actual: Some(gama_de_modelo(actual, None)),
        esfuerzo_actual: Some(actual_esfuerzo),
        auto_cuota: true,
        vence_ms: turno.ts.saturating_add(super::super::PLAZO_TURNO_MS),
        restablece_ms: None,
        candidatos: &candidatos,
    };
    let Decision::Seleccion(d) = decidir(identidad, &datos, ahora) else {
        return None;
    };
    Some(
        json!({"proveedor":d.proveedor,"modelo":d.modelo,"esfuerzo":format!("{:?}",d.esfuerzo).to_ascii_lowercase()}),
    )
}

pub(in crate::motor::daemon::tareas) fn tramitar(
    nucleo: &NucleoDaemon,
    d: &Diario,
    meta: &MetaHilo,
    ambito: &AmbitoRetencion,
    req: &Value,
    gen: Option<u64>,
    chat: String,
) -> R<Value> {
    let q = &req["autoCuota"];
    let id = q["turnoId"].as_str().ok_or(CAMBIO)?.to_owned();
    let fase = q["fase"].as_str().ok_or(CAMBIO)?;
    if meta.es_sala
        || meta.webhook_restringido
        || meta.forzar_sin_bypass_http
        || nucleo.es_hilo_dag(&ambito.hilo)
        || meta.conv_id.is_empty()
        || meta.conv_id != q["convId"]
        || meta.chat_id.is_none()
        || meta.chat_id.as_deref() != req["chatId"].as_str()
    {
        return Err(CAMBIO.into());
    }
    let ambito = ambito.clone();
    let (mut t, carga) = d.leer_carga(|w| {
        let t = w.tarea(&id)?.ok_or(CAMBIO)?;
        let carga = w.carga(&t)?;
        Ok((t, carga))
    })?;
    let origen = &carga["alojamiento"];

    let adoptar = t.conv_id.is_empty();
    if adoptar {
        if fase != "preparar"
            || origen["sesionMotor"] != ambito.conv
            || meta.session_id != ambito.conv
        {
            return Err(CAMBIO.into());
        }
        t.conv_id.clone_from(&ambito.conv);
    }
    if t.clase != "turno"
        || t.hilo_id != ambito.hilo
        || t.conv_id != ambito.conv
        || t.cancelando
        || t.motivo != "cuota"
        || origen["chatId"] != req["chatId"]
        || origen["instancia"] != nucleo.instancia_proceso
        || !carga["consultaId"].is_null()
        || carga["reintentos"].as_u64().unwrap_or_default() != 0
        || carga["relevoElegible"] != true
    {
        return Err(CAMBIO.into());
    }
    let rev = t.rev;
    if fase == "abandonar" {
        if t.estado != "reintentable"
            || carga["reservaAuto"]["id"] != q["reserva"]
            || !q["reserva"].is_string()
        {
            return Err(CAMBIO.into());
        }
        return nucleo.mutar(move |w| {
            w.paso(&t, "fallida", "cuota", &Value::Null)?;
            Ok(json!({"ok":true}))
        });
    }
    let gen = gen.ok_or(CAMBIO)?;
    let motor = nucleo.identidad_turno_alojado(&ambito.hilo, gen);
    if req["vinculo"]["gen"] != gen
        || motor["chatId"] != origen["chatId"]
        || motor["proveedor"] != meta.proveedor
        || meta.modo != q["modo"]
        || carga["config"]["modo"]
            .as_str()
            .is_some_and(|m| m != meta.modo)
        || nucleo.receptor().is_none()
    {
        return Err(CAMBIO.into());
    }
    let ahora = ahora_ms();
    let modo = meta.modo.clone();
    let reserva = if fase == "preparar" {
        if t.estado != "fallida"
            || origen["gen"] != gen
            || origen["proveedor"] != motor["proveedor"]
            || origen["sesionMotor"] != motor["sesionMotor"]
            || ahora.saturating_sub(t.ts) > PLAZO_TURNO_MS
            || carga["config"]["modelo"]
                .as_str()
                .is_some_and(|v| !v.is_empty() && v != "auto" && v != q["modelo"])
            || carga["config"]["esfuerzo"]
                .as_str()
                .is_some_and(|v| !v.is_empty() && v != q["esfuerzo"])
        {
            return Err(CAMBIO.into());
        }
        let Some(spec) = elegir(&nucleo.base, q, origen, &t, ahora) else {
            return Ok(json!({"ok":true,"disponible":false}));
        };
        Some(json!({"id":uuid()?,"spec":spec,"modo":modo,"instante":ahora}))
    } else if fase == "confirmar" {
        let r = &carga["reservaAuto"];
        if t.estado != "reintentable"
            || !q["reserva"].is_string()
            || q["reserva"] != r["id"]
            || r["modo"] != modo
            || r["spec"]["proveedor"] != motor["proveedor"]
            || motor["proveedor"] == origen["proveedor"]
            || q["modelo"] != r["spec"]["modelo"]
            || q["esfuerzo"] != r["spec"]["esfuerzo"]
            || r["instante"]
                .as_u64()
                .is_none_or(|inicio| ahora.saturating_sub(inicio) >= 300_000)
            || q["contexto"].as_str().is_none_or(|s| s.len() > 128 * 1024)
            || q["activo"] != true
        {
            return Err(CAMBIO.into());
        }
        None
    } else {
        return Err(CAMBIO.into());
    };
    let contexto = q["contexto"].clone();
    let mut carga = carga;
    nucleo.mutar(move |w| {
        if w.tarea(&id)?.is_none_or(|a| a.rev != rev)
            || w.pausa(&ambito, &chat)?
            || w.modelo_vivo(&ambito)?.is_some()
            || w.turno_posterior(&t)?
            || !w.entregas_inciertas(&ambito)?.is_empty()
            || !w
                .ultimo_acuse_envio(&id)?
                .is_some_and(|a| a["fase"] == "ejecutada")
        {
            return Err(CAMBIO.into());
        }
        if let Some(reserva) = reserva {
            if adoptar {
                let previa = w.tarea(&id)?.ok_or(CAMBIO)?;
                if !previa.conv_id.is_empty() || w.turno_posterior(&previa)? {
                    return Err(CAMBIO.into());
                }
                let item = carga["itemId"].as_str().ok_or(CAMBIO)?;
                let mut mensaje = w.tarea(item)?.ok_or(CAMBIO)?;
                let mut recibo = w.carga(&mensaje)?;
                if mensaje.hilo_id != t.hilo_id
                    || mensaje.clase != "mensaje"
                    || mensaje.estado != "terminada"
                    || mensaje.motivo != "ok"
                    || !mensaje.conv_id.is_empty()
                    || recibo["chatId"] != carga["chatId"]
                    || recibo["turnoId"] != id
                    || recibo["itemId"] != item
                    || recibo["gen"] != gen
                    || recibo["instanciaMotor"] != carga["instancia"]
                    || recibo["proveedor"] != carga["proveedor"]
                {
                    return Err(CAMBIO.into());
                }
                mensaje.conv_id.clone_from(&t.conv_id);
                recibo["convId"] = json!(t.conv_id);
                w.paso(&mensaje, "terminada", "ok", &recibo)?;
                carga["convId"] = json!(t.conv_id);
            }
            carga["reservaAuto"] = reserva.clone();

            carga["gen"] = Value::Null;
            w.paso(&t, "reintentable", "cuota", &carga)?;
            return Ok(
                json!({"ok":true,"disponible":true,"reserva":reserva["id"],"spec":reserva["spec"]}),
            );
        }
        let spec = carga["reservaAuto"]["spec"].clone();
        carga["reservaAuto"] = Value::Null;
        carga["relevoElegible"] = json!(false);
        carga["gen"] = json!(gen);
        carga["alojamiento"] = motor;
        let mut config = carga["config"].as_object().cloned().unwrap_or_default();
        config.insert("modo".into(), json!(modo));
        config.insert("modelo".into(), spec["modelo"].clone());
        config.insert("esfuerzo".into(), spec["esfuerzo"].clone());
        carga["config"] = Value::Object(config);
        if let Some(c) = contexto.as_str().filter(|c| !c.is_empty()) {
            if carga["c12"].is_object() {
                carga["contextoC12"] = json!(c);
                carga["contextoUnicoC12"] = json!(true);
            } else {
                carga["mensaje"] = json!(format!(
                    "{c}\n\n---\n\n{}",
                    carga["mensaje"].as_str().ok_or(CAMBIO)?
                ));
            }
        }
        let modelo = uuid()?;
        carga["autoModelo"] = json!(modelo);
        w.reemplazar_carga(&t, &carga)?;
        NucleoDaemon::registrar_modelo_pendiente(
            w,
            &ambito,
            &modelo,
            &json!({"spec":spec,"chatId":ambito.chat}),
        )?;
        Ok(json!({"ok":true,"reservado":true}))
    })
}
