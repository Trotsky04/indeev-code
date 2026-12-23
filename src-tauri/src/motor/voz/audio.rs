//! Preparación y escritura del audio capturado.

use super::*;
use std::f64;

pub(super) trait Microfono: Send {
    fn leer(&mut self) -> Resultado<Zeroizing<Vec<i16>>>;
    fn atraso(&self) -> Duration;
}

pub(super) struct Remuestreo {
    ancho: u32,
    ocupado: u32,
    suma: f64,
}

impl Remuestreo {
    pub(super) fn nuevo(frecuencia_origen: u32) -> Resultado<Self> {
        if !(8_000..=192_000).contains(&frecuencia_origen) {
            return Err(ErrorVoz::nuevo("DISPOSITIVO_PERDIDO"));
        }
        Ok(Self {
            ancho: frecuencia_origen,
            ocupado: 0,
            suma: 0.0,
        })
    }

    pub(super) fn convertir(&mut self, datos: &[f32], salida: &mut Vec<i16>) {
        for x in datos {
            let x = if x.is_finite() {
                f64::from(x.clamp(-1.0, 1.0))
            } else {
                0.0
            };
            let mut restante = MUESTRAS_SEGUNDO as u32;
            while restante > 0 {
                let n = restante.min(self.ancho - self.ocupado);
                self.suma += x * f64::from(n);
                self.ocupado += n;
                restante -= n;
                if self.ocupado == self.ancho {
                    let pcm = (self.suma * 32768.0 / f64::from(self.ancho)).round();
                    salida.push(pcm.clamp(i16::MIN.into(), i16::MAX.into()) as i16);
                    self.ocupado = 0;
                    self.suma = 0.0;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Nivel {
    ultimo: Option<Instant>,
    rms: f32,
}

impl Nivel {
    pub(super) fn medir(&mut self, pcm: &[i16], ahora: Instant) -> Option<f32> {
        if pcm.is_empty() {
            return None;
        }
        let energia = pcm
            .iter()
            .map(|v| (f64::from(*v) / 32768.0).powi(2))
            .sum::<f64>();
        let rms = (energia / pcm.len() as f64).sqrt() as f32;
        let peso = 1.0 - (-(pcm.len() as f32) / (MUESTRAS_SEGUNDO as f32 * 0.12)).exp();
        self.rms += (rms - self.rms) * peso;
        if self.ultimo.is_some_and(|previo| {
            ahora.saturating_duration_since(previo) < Duration::from_nanos(33_333_334)
        }) {
            return None;
        }
        self.ultimo = Some(ahora);
        Some(self.rms.clamp(0.0, 1.0))
    }
}
