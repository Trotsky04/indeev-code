//! Duración máxima de una publicación.

use chrono::{DateTime, Months, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Plazo {
    #[default]
    #[serde(rename = "1h")]
    Hora,
    #[serde(rename = "6h")]
    SeisHoras,
    #[serde(rename = "12h")]
    DoceHoras,
    #[serde(rename = "24h")]
    Dia,
    #[serde(rename = "1sem")]
    Semana,
    #[serde(rename = "1mes")]
    Mes,
    #[serde(rename = "6meses")]
    Semestre,
    #[serde(rename = "1a")]
    Anio,
}

impl Plazo {
    pub fn vencimiento(self, inicio: u64) -> Result<u64, String> {
        let horas = match self {
            Self::Hora => 1,
            Self::SeisHoras => 6,
            Self::DoceHoras => 12,
            Self::Dia => 24,
            Self::Semana => 168,
            Self::Mes | Self::Semestre | Self::Anio => {
                let meses = match self {
                    Self::Mes => 1,
                    Self::Semestre => 6,
                    _ => 12,
                };

                return i64::try_from(inicio)
                    .ok()
                    .and_then(DateTime::<Utc>::from_timestamp_millis)
                    .and_then(|t| t.checked_add_months(Months::new(meses)))
                    .and_then(|t| t.timestamp_millis().try_into().ok())
                    .ok_or_else(|| "La fecha de publicación no es válida.".into());
            }
        };
        inicio
            .checked_add(horas * 3_600_000)
            .ok_or_else(|| "La fecha de publicación no es válida.".into())
    }

    pub fn hasta(self, ahora: u64, guardado: Option<u64>, restaurar: bool) -> Result<u64, String> {
        let limite = self.vencimiento(ahora)?;
        match guardado {
            Some(v) if ahora < v && v <= limite => Ok(v),
            None if !restaurar => Ok(limite),
            _ => {
                Err("La publicación venció o no tiene un plazo válido. Vuelve a publicarla.".into())
            }
        }
    }
}
