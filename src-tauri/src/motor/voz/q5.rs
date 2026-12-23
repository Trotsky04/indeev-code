//! Motor Whisper local.

use super::*;
use std::path::Path;

const MODELO: &str = "modelos/ggml-large-v3-turbo-q5_0.bin";
const TAMANO: u64 = 574_041_195;

pub(super) fn recurso(raiz: &Path) -> Option<PathBuf> {
    let ruta = raiz.join(MODELO);
    ruta.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == TAMANO)
        .then_some(ruta)
}

pub(super) fn disponibilidad(raiz: &Path) -> Disponibilidad {
    if recurso(raiz).is_none() {
        Disponibilidad::NoIncluido
    } else if cfg!(feature = "voz-q5") {
        Disponibilidad::Disponible
    } else {
        Disponibilidad::NoDisponible
    }
}

#[cfg(feature = "voz-q5")]
mod ventanas {
    use super::*;

    const VENTANA: usize = 6 * MUESTRAS_SEGUNDO;
    const PASO: usize = 4 * MUESTRAS_SEGUNDO;
    const PREVIA: usize = 2 * MUESTRAS_SEGUNDO;
    const CONTEXTO: usize = VENTANA - PASO;

    pub(super) struct Palabra {
        pub inicio: usize,
        pub fin: usize,
        pub texto: String,
    }

    impl Drop for Palabra {
        fn drop(&mut self) {
            self.texto.zeroize();
        }
    }

    pub(super) trait Reconocer: Send {
        fn reconocer(&mut self, pcm: &[i16]) -> Resultado<Vec<Palabra>>;
    }

    pub(super) struct Ventanas<R> {
        reconocedor: R,
        pcm: Zeroizing<Vec<i16>>,
        inicio: usize,
        confirmado: usize,
        ultima_previa: usize,
        clave: u32,
        revision: u32,
        parcial: bool,
    }

    impl<R: Reconocer> Ventanas<R> {
        pub(super) fn nuevo(reconocedor: R) -> Self {
            Self {
                reconocedor,
                pcm: Zeroizing::new(Vec::with_capacity(VENTANA)),
                inicio: 0,
                confirmado: 0,
                ultima_previa: 0,
                clave: 1,
                revision: 0,
                parcial: false,
            }
        }

        fn tramo(&mut self, texto: String, rango_final: Option<RangoMuestras>) -> Hipotesis {
            let definitivo = rango_final.is_some();
            self.revision += 1;
            let h = Hipotesis {
                rango: rango_final,
                clave: self.clave,
                revision: self.revision,
                definitiva: definitivo,
                texto,
            };
            self.parcial = !definitivo;
            if definitivo {
                self.clave += 1;
                self.revision = 0;
            }
            h
        }

        fn analizar(&mut self, hasta: Option<usize>) -> Resultado<Vec<Hipotesis>> {
            let palabras = self.reconocedor.reconocer(&self.pcm)?;
            let mut finalizado = String::new();
            let mut rango: Option<RangoMuestras> = None;
            let mut parcial = String::new();
            for palabra in palabras {
                let inicio = self.inicio + palabra.inicio.min(self.pcm.len());
                let fin = self.inicio
                    + palabra
                        .fin
                        .min(self.pcm.len())
                        .max(palabra.inicio.min(self.pcm.len()));
                let centro = inicio + (fin - inicio) / 2;
                if centro < self.confirmado {
                    continue;
                }
                if hasta.is_some_and(|limite| centro < limite) {
                    finalizado.push_str(&palabra.texto);
                    let inicio = inicio as u64;
                    let fin = fin as u64;
                    rango =
                        Some(
                            rango.map_or(RangoMuestras { inicio, fin }, |actual| RangoMuestras {
                                inicio: actual.inicio.min(inicio),
                                fin: actual.fin.max(fin),
                            }),
                        );
                } else {
                    parcial.push_str(&palabra.texto);
                }
            }
            let mut salida = Vec::new();
            if let Some(limite) = hasta {
                self.confirmado = limite;
                if !finalizado.trim().is_empty() {
                    salida.push(self.tramo(finalizado, rango));
                }
            }
            if !parcial.trim().is_empty() || (hasta.is_none() && self.parcial) {
                salida.push(self.tramo(parcial, None));
            }
            Ok(salida)
        }
    }

    impl<R: Reconocer> Transcriptor for Ventanas<R> {
        fn procesar(&mut self, mut entrada: &[i16]) -> Resultado<Vec<Hipotesis>> {
            let mut salida = Vec::new();
            while !entrada.is_empty() {
                let n = entrada.len().min(VENTANA - self.pcm.len());
                self.pcm.extend_from_slice(&entrada[..n]);
                entrada = &entrada[n..];
                let fin = self.inicio + self.pcm.len();
                if self.pcm.len() == VENTANA {
                    salida.extend(self.analizar(Some(self.inicio + PASO + CONTEXTO / 2))?);
                    self.pcm.copy_within(PASO.., 0);
                    self.pcm[CONTEXTO..].zeroize();
                    self.pcm.truncate(CONTEXTO);
                    self.inicio += PASO;
                    self.ultima_previa = fin;
                } else if fin - self.ultima_previa >= PREVIA {
                    salida.extend(self.analizar(None)?);
                    self.ultima_previa = fin;
                }
            }
            Ok(salida)
        }

        fn finalizar(&mut self) -> Resultado<Vec<Hipotesis>> {
            let fin = self.inicio + self.pcm.len();
            let resultado = if fin > self.confirmado {
                self.analizar(Some(fin))
            } else {
                Ok(vec![])
            };
            self.cancelar();
            resultado
        }

        fn cancelar(&mut self) {
            self.pcm.zeroize();
        }
    }

}

#[cfg(feature = "voz-q5")]
mod whisper {
    use super::{
        ventanas::{Palabra, Reconocer, Ventanas},
        *,
    };
    use whisper_rs::{
        FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    };

    struct Whisper {
        estado: WhisperState,
        idioma: String,
        control: Arc<ControlEntrada>,
        fin_del_texto: i32,
    }

    impl Reconocer for Whisper {
        fn reconocer(&mut self, pcm: &[i16]) -> Resultado<Vec<Palabra>> {
            if self.control.vencida() {
                return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
            }
            let audio = Zeroizing::new(
                pcm.iter()
                    .map(|&x| f32::from(x) / 32768.)
                    .collect::<Vec<_>>(),
            );
            let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            p.set_language(Some(&self.idioma));
            p.set_no_context(true);
            p.set_token_timestamps(true);
            p.set_print_special(false);
            p.set_print_progress(false);
            p.set_print_realtime(false);
            p.set_print_timestamps(false);
            p.set_n_threads(4);
            let control = &self.control;
            // SAFETY: full() is synchronous; self.control lives for the entire
            // inference and whisper never retains an abort callback after full().
            unsafe {
                p.set_abort_callback(Some(vencida));
                p.set_abort_callback_user_data(Arc::as_ptr(control).cast_mut().cast());
            }
            self.estado.full(p, &audio).map_err(|_| {
                ErrorVoz::nuevo(if control.vencida() {
                    "PLAZO_CIERRE"
                } else {
                    "TRANSCRIPTOR"
                })
            })?;
            let mut salida = Vec::new();
            for seg in self.estado.as_iter() {
                let mut palabra = Zeroizing::new(Vec::new());
                let mut inicio = 0;
                let mut fin = 0;
                for i in 0..seg.n_tokens() {
                    let Some(t) = seg.get_token(i) else {
                        continue;
                    };
                    let d = t.token_data();
                    if d.id >= self.fin_del_texto {
                        continue;
                    }
                    let Ok(bytes) = t.to_bytes() else {
                        continue;
                    };
                    if bytes.starts_with(b" ") && !palabra.is_empty() {
                        agregar(&mut salida, inicio, fin, &mut palabra);
                    }
                    let comienzo = if d.t0 >= 0 {
                        d.t0
                    } else {
                        seg.start_timestamp()
                    };
                    let termino = if d.t1 >= 0 { d.t1 } else { seg.end_timestamp() };
                    if palabra.is_empty() {
                        inicio = comienzo;
                    }
                    fin = termino.max(inicio);
                    palabra.extend_from_slice(bytes);
                }
                agregar(&mut salida, inicio, fin, &mut palabra);
            }
            Ok(salida)
        }
    }

    unsafe extern "C" fn vencida(ptr: *mut std::ffi::c_void) -> bool {
        // SAFETY: registered only with a live Arc<ControlEntrada> in reconocer().
        unsafe { (&*ptr.cast::<ControlEntrada>()).vencida() }
    }

    fn agregar(salida: &mut Vec<Palabra>, inicio: i64, fin: i64, palabra: &mut Vec<u8>) {
        if !palabra.is_empty() {
            salida.push(Palabra {
                inicio: (inicio.max(0) as usize).saturating_mul(160),
                fin: (fin.max(inicio).max(0) as usize).saturating_mul(160),
                texto: String::from_utf8_lossy(palabra).into_owned(),
            });
            palabra.zeroize();
        }
    }

    pub(in crate::motor::voz) fn abrir(
        raiz: &Path,
        idioma: &str,
        control: Arc<ControlEntrada>,
    ) -> Resultado<Box<dyn Transcriptor>> {
        let ruta = recurso(raiz).ok_or_else(|| ErrorVoz::nuevo("MODELO_NO_INCLUIDO"))?;
        let idioma = idioma
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if whisper_rs::get_lang_id(&idioma).is_none() {
            return Err(ErrorVoz::nuevo("IDIOMA_NO_ADMITIDO"));
        }

        whisper_rs::install_logging_hooks();
        let mut parametros = WhisperContextParameters::default();
        parametros.use_gpu(true);
        let contexto = WhisperContext::new_with_params(
            ruta.to_str()
                .ok_or_else(|| ErrorVoz::nuevo("MODELO_NO_INCLUIDO"))?,
            parametros,
        )
        .map_err(|_| ErrorVoz::nuevo("MODELO_ILEGIBLE"))?;
        let fin_del_texto = contexto.token_eot();
        let estado = contexto
            .create_state()
            .map_err(|_| ErrorVoz::nuevo("TRANSCRIPTOR"))?;
        Ok(Box::new(Ventanas::nuevo(Whisper {
            estado,
            idioma,
            control,
            fin_del_texto,
        })))
    }
}

#[cfg(feature = "voz-q5")]
pub(super) use whisper::abrir;

#[cfg(not(feature = "voz-q5"))]
pub(super) fn abrir(_: &Path, _: &str, _: Arc<ControlEntrada>) -> Resultado<Box<dyn Transcriptor>> {
    Err(ErrorVoz::nuevo("MOTOR_NO_DISPONIBLE"))
}
