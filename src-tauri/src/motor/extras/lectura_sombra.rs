//! Comparación de lecturas sin efectos sobre el historial.

use super::{super::auth::ClaveDiario, LecturaFisica};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{cell::Cell, io, ops::Range, time::Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Estado {
    Coincide,
    Diferente,
    Ausente,
    Vacio,
    Parcial,
    Degradado,
    Bloqueado,
    Ilegible,
    SinRecursos,
}

#[derive(Clone, Copy)]
pub struct Medicion {
    pub estado: Estado,
    pub bytes: usize,
    pub bytes_utiles: usize,
    pub filas: usize,
    pub bloques: usize,
    pub bytes_indice: usize,
    pub micros: u128,
    version: Option<[u8; 32]>,
}

impl Medicion {
    pub fn mismo_corte(&self, otra: &Self) -> bool {
        self.version.is_some() && self.version == otra.version
    }
}

thread_local! {
    static ACTIVA: Cell<bool> = const { Cell::new(false) };
    static ULTIMA: Cell<Option<Medicion>> = const { Cell::new(None) };
}

pub fn medir<T>(consulta: impl FnOnce() -> T) -> (T, Option<Medicion>) {
    struct Ambito(bool, Option<Medicion>);
    impl Drop for Ambito {
        fn drop(&mut self) {
            ACTIVA.set(self.0);
            ULTIMA.set(self.1);
        }
    }
    let _ambito = Ambito(ACTIVA.replace(true), ULTIMA.take());
    (consulta(), ULTIMA.get())
}

pub(super) fn activa() -> bool {
    ACTIVA.get()
}

pub(super) fn observar(
    id: &str,
    clave: &ClaveDiario,
    bytes: Result<&[u8], &io::Error>,
    resultado: &LecturaFisica,
) {
    let inicio = Instant::now();
    let mut m = Medicion {
        estado: Estado::Ilegible,
        bytes: bytes.map_or(0, |b| b.len()),
        bytes_utiles: 0,
        filas: 0,
        bloques: 0,
        bytes_indice: 0,
        micros: 0,
        version: None,
    };
    m.estado = match (bytes, resultado) {
        (Err(e), _) if e.kind() == io::ErrorKind::NotFound => Estado::Ausente,
        (_, Err(e)) if e.starts_with("AUTH_LOCKED") => Estado::Bloqueado,
        (Ok(b), Ok((filas, parcial))) => match Indice::crear(id, b) {
            Err(estado) => estado,
            Ok(indice) => {
                m.version = Some(indice.version);
                m.bytes_utiles = indice.texto.len();
                m.bloques = indice.bloques.len();
                m.bytes_indice = indice.bloques.capacity() * size_of::<Bloque>();
                m.filas = indice.filas;
                indice.contrastar(clave, filas, *parcial)
            }
        },
        _ => Estado::Ilegible,
    };
    m.micros = inicio.elapsed().as_micros();
    ULTIMA.set(Some(m));
}

const FILAS_POR_BLOQUE: usize = 128;

#[derive(Clone)]
pub(super) struct Bloque {
    pub(super) bytes: Range<usize>,
    pub(super) filas: Range<usize>,
}

pub(super) fn segmentar(texto: &str) -> Result<(Vec<Bloque>, usize), Estado> {
    let mut bloques = Vec::new();
    let (mut pos, mut filas) = (0, 0);
    let (mut inicio, mut primera) = (0, 0);

    for linea in texto.split_inclusive('\n') {
        if !linea.trim().is_empty() {
            if filas - primera == FILAS_POR_BLOQUE {
                bloques.try_reserve(1).map_err(|_| Estado::SinRecursos)?;
                bloques.push(Bloque {
                    bytes: inicio..pos,
                    filas: primera..filas,
                });
                inicio = pos;
                primera = filas;
            }
            filas += 1;
        }
        pos += linea.len();
    }
    if pos > inicio {
        bloques.try_reserve(1).map_err(|_| Estado::SinRecursos)?;
        bloques.push(Bloque {
            bytes: inicio..pos,
            filas: primera..filas,
        });
    }
    Ok((bloques, filas))
}

struct Indice<'a> {
    texto: &'a str,
    version: [u8; 32],
    parcial: bool,
    filas: usize,
    bloques: Vec<Bloque>,
}

impl<'a> Indice<'a> {
    fn crear(id: &str, bytes: &'a [u8]) -> Result<Self, Estado> {
        let (texto, parcial) = match std::str::from_utf8(bytes) {
            Ok(t) => (t, false),
            Err(e) if e.error_len().is_none() => {
                let fin = bytes[..e.valid_up_to()]
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .ok_or(Estado::Ilegible)?;
                (
                    std::str::from_utf8(&bytes[..=fin]).map_err(|_| Estado::Ilegible)?,
                    true,
                )
            }
            Err(_) => return Err(Estado::Ilegible),
        };

        let version = Sha256::new()
            .chain_update(id.len().to_le_bytes())
            .chain_update(id.as_bytes())
            .chain_update(bytes.len().to_le_bytes())
            .chain_update(bytes)
            .finalize()
            .into();
        let (bloques, filas) = segmentar(texto)?;
        Ok(Self {
            texto,
            version,
            parcial,
            filas,
            bloques,
        })
    }

    fn contrastar(&self, clave: &ClaveDiario, actuales: &[Value], parcial: bool) -> Estado {
        if parcial != self.parcial {
            return Estado::Diferente;
        }
        let mut fin = (self.texto.len(), self.filas);

        for b in self.bloques.iter().rev() {
            if (b.bytes.end, b.filas.end) != fin {
                return Estado::Diferente;
            }
            let Some(tramo) = self.texto.get(b.bytes.clone()) else {
                return Estado::Diferente;
            };
            let mut ordinal = b.filas.end;
            for linea in tramo.rsplit('\n').filter(|s| !s.trim().is_empty()) {
                if ordinal <= b.filas.start {
                    return Estado::Diferente;
                }
                ordinal -= 1;
                let Ok(Some(fila)) = clave.descifrar_linea(linea) else {
                    return Estado::Degradado;
                };
                if !fila.is_object()
                    || (clave.alerta_texto_claro() && !ClaveDiario::es_linea_cifrada(linea))
                {
                    return Estado::Degradado;
                }

                if fila
                    .get("seq")
                    .is_some_and(|s| s.as_u64() != Some(ordinal as u64 + 1))
                {
                    return Estado::Degradado;
                }
                if actuales.get(ordinal) != Some(&fila) {
                    return Estado::Diferente;
                }
            }
            if ordinal != b.filas.start {
                return Estado::Diferente;
            }
            fin = (b.bytes.start, b.filas.start);
        }
        if fin != (0, 0) || self.filas != actuales.len() {
            Estado::Diferente
        } else if parcial {
            Estado::Parcial
        } else if self.filas == 0 {
            Estado::Vacio
        } else {
            Estado::Coincide
        }
    }
}
