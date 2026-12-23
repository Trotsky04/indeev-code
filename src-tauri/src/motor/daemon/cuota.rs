//! Consulta de cuota sobre una instantánea verificada.

use super::super::cuota_proto::{Gama, UMBRAL_CUOTA_AGOTADA_PCT};
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IdentidadTurno<'a> {
    pub instancia: &'a str,
    pub hilo: &'a str,
    pub chat: &'a str,
    pub conv: &'a str,
    pub turno: &'a str,
    pub sesion_motor: &'a str,
    pub gen: u64,
    pub rev: u64,
}

impl IdentidadTurno<'_> {
    fn completa(&self) -> bool {
        [
            self.instancia,
            self.hilo,
            self.chat,
            self.conv,
            self.turno,
            self.sesion_motor,
        ]
        .iter()
        .all(|id| !id.trim().is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Esfuerzo {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EstadoReenvio {
    Elegible,
    Incierto,
    Cancelado,
    Consumido,
    ModeloPendiente,
    NoAutorizado,
}

pub(super) enum Cuota {
    Medida(f64),

    SinTelemetria,
    PerfilApiSinTelemetria,
}

pub(super) struct Candidato<'a> {
    pub proveedor: &'a str,
    pub modelo: &'a str,
    pub autorizado: bool,
    pub disponible: bool,
    pub cuota: Option<Cuota>,
    pub gama: Option<Gama>,

    pub esfuerzos: &'a [Esfuerzo],
}

pub(super) struct Instantanea<'a> {
    pub identidad: IdentidadTurno<'a>,
    pub estado_reenvio: EstadoReenvio,
    pub proveedor_actual: &'a str,
    pub gama_actual: Option<Gama>,
    pub esfuerzo_actual: Option<Esfuerzo>,
    pub auto_cuota: bool,
    pub vence_ms: u64,

    pub restablece_ms: Option<u64>,

    pub candidatos: &'a [Candidato<'a>],
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Destino<'a> {
    pub proveedor: &'a str,
    pub modelo: &'a str,
    pub esfuerzo: Esfuerzo,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Pausa {
    HastaRestablecimiento(u64),
    HastaVencimiento(u64),
    VerificarCuota,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MotivoNoReenvio {
    Identidad,
    Estado(EstadoReenvio),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision<'a> {
    Seleccion(Destino<'a>),
    Pausa(Pausa),
    Expirada,
    NoReenviar(MotivoNoReenvio),
}

pub(super) fn decidir<'a>(
    vigente: IdentidadTurno<'_>,
    datos: &Instantanea<'a>,
    ahora_ms: u64,
) -> Decision<'a> {
    if !vigente.completa() || vigente != datos.identidad {
        return Decision::NoReenviar(MotivoNoReenvio::Identidad);
    }
    if datos.estado_reenvio != EstadoReenvio::Elegible {
        return Decision::NoReenviar(MotivoNoReenvio::Estado(datos.estado_reenvio));
    }
    if ahora_ms >= datos.vence_ms {
        return Decision::Expirada;
    }
    if datos.auto_cuota {
        if let Some(destino) = seleccionar(datos) {
            return Decision::Seleccion(destino);
        }
    }
    match datos.restablece_ms {
        Some(hasta) if hasta >= datos.vence_ms => {
            Decision::Pausa(Pausa::HastaVencimiento(datos.vence_ms))
        }
        Some(hasta) if hasta > ahora_ms => Decision::Pausa(Pausa::HastaRestablecimiento(hasta)),
        _ => Decision::Pausa(Pausa::VerificarCuota),
    }
}

fn seleccionar<'a>(datos: &Instantanea<'a>) -> Option<Destino<'a>> {
    let (gama, esfuerzo) = (datos.gama_actual?, datos.esfuerzo_actual?);
    let actual = datos.proveedor_actual.trim();
    if actual.is_empty() {
        return None;
    }
    datos
        .candidatos
        .iter()
        .filter_map(|candidato| alternativa(candidato, actual, gama, esfuerzo))

        .min_by_key(|(puntos, _)| Reverse(*puntos))
        .map(|(_, destino)| destino)
}

fn alternativa<'a>(
    candidato: &Candidato<'a>,
    actual: &str,
    gama: Gama,
    esfuerzo: Esfuerzo,
) -> Option<(u8, Destino<'a>)> {
    if !candidato.autorizado || !candidato.disponible || candidato.gama != Some(gama) {
        return None;
    }
    let proveedor = candidato.proveedor.trim();
    let codigo = proveedor.to_ascii_lowercase();
    let modelo = candidato.modelo.trim();
    if proveedor.is_empty()
        || proveedor.eq_ignore_ascii_case(actual)
        || codigo == "acp"
        || codigo.starts_with("acp:")
        || codigo.starts_with("acp-")
        || ["", "auto", "predeterminado", "default"]
            .iter()
            .any(|id| modelo.eq_ignore_ascii_case(id))
    {
        return None;
    }
    let puntos = match candidato.cuota.as_ref()? {
        Cuota::Medida(uso) if (0.0..UMBRAL_CUOTA_AGOTADA_PCT).contains(uso) => {
            (100.0 - uso).round() as u8 + 4
        }
        Cuota::Medida(_) => return None,
        Cuota::SinTelemetria => 55,
        Cuota::PerfilApiSinTelemetria => 95,
    };
    let piso = match gama {
        Gama::Alta => Esfuerzo::High,
        Gama::Media => Esfuerzo::Medium,
        Gama::Rapida => Esfuerzo::Low,
    };
    let pedido = piso.max(esfuerzo);
    let admisibles = candidato
        .esfuerzos
        .iter()
        .copied()
        .filter(|e| *e >= esfuerzo);
    let esfuerzo = admisibles
        .clone()
        .filter(|e| *e >= pedido)
        .min()
        .or_else(|| admisibles.max())?;
    Some((
        puntos,
        Destino {
            proveedor,
            modelo,
            esfuerzo,
        },
    ))
}
