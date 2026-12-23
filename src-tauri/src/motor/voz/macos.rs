//! Frontera con los analizadores de voz de macOS.

use super::{
    audio::{Microfono, Remuestreo},
    q5, *,
};
use std::ffi::{c_char, c_void, CString};
use std::ptr::NonNull;

extern "C" {
    fn voz_micro_permiso() -> *mut c_void;
    fn voz_micro_permiso_estado(p: *mut c_void) -> i32;
    fn voz_micro_permiso_soltar(p: *mut c_void);
    fn voz_micro_abrir(frecuencia: *mut i32) -> *mut c_void;
    fn voz_micro_cantidad(p: *mut c_void) -> i32;
    fn voz_micro_leer(p: *mut c_void, dst: *mut f32, capacidad: i32) -> i32;
    fn voz_micro_detener(p: *mut c_void);
    fn voz_micro_soltar(p: *mut c_void);
    fn voz_apple_disponibilidad(idioma: *const c_char) -> i32;
    fn voz_apple_abrir(idioma: *const c_char) -> *mut c_void;
    fn voz_apple_pcm(p: *mut c_void, pcm: *const i16, cantidad: i32) -> i32;
    fn voz_apple_finalizar(p: *mut c_void);
    fn voz_apple_resultado(p: *mut c_void, dst: *mut u8, capacidad: i32, meta: *mut i64) -> i32;
    fn voz_apple_soltar(p: *mut c_void);
    fn voz_archivo_abrir(ruta: *const c_char, total: *mut i64) -> *mut c_void;
    fn voz_archivo_leer(p: *mut c_void, dst: *mut i16, capacidad: i32) -> i32;
    fn voz_archivo_soltar(p: *mut c_void);
}

pub(super) struct ArchivoAudio {
    nativo: NonNull<c_void>,
    total: u64,
}

// SAFETY: el decodificador pertenece a un único hilo de trabajo y no comparte estado.
unsafe impl Send for ArchivoAudio {}

impl ArchivoAudio {
    pub(super) fn abrir(ruta: &std::path::Path) -> Resultado<Self> {
        use std::os::unix::ffi::OsStrExt;
        let ilegible = || ErrorVoz::nuevo("AUDIO_ILEGIBLE");
        let ruta = CString::new(ruta.as_os_str().as_bytes()).map_err(|_| ilegible())?;
        let mut total = 0i64;
        // SAFETY: la ruta termina en NUL y Swift la copia; `total` vive durante la llamada.
        let nativo = NonNull::new(unsafe { voz_archivo_abrir(ruta.as_ptr(), &mut total) })
            .ok_or_else(ilegible)?;
        Ok(Self {
            nativo,
            total: total.max(0) as u64,
        })
    }

    pub(super) fn total(&self) -> u64 {
        self.total
    }

    pub(super) fn leer(&mut self, dst: &mut [i16]) -> Resultado<usize> {
        let capacidad = dst.len().min(i32::MAX as usize) as i32;
        // SAFETY: `dst` admite `capacidad` muestras y Swift no conserva el puntero.
        let n = unsafe { voz_archivo_leer(self.nativo.as_ptr(), dst.as_mut_ptr(), capacidad) };
        usize::try_from(n)
            .ok()
            .filter(|n| *n <= dst.len())
            .ok_or_else(|| ErrorVoz::nuevo("AUDIO_ILEGIBLE"))
    }
}

impl Drop for ArchivoAudio {
    fn drop(&mut self) {
        // SAFETY: la referencia retenida por `abrir` se suelta una sola vez.
        unsafe { voz_archivo_soltar(self.nativo.as_ptr()) }
    }
}

pub(super) fn transcriptor_de_archivo(
    recursos: Option<&std::path::Path>,
    idioma: &str,
    control: Arc<ControlEntrada>,
) -> Resultado<(Box<dyn Transcriptor>, MotorEfectivo)> {
    if let Some(raiz) =
        recursos.filter(|r| matches!(q5::disponibilidad(r), Disponibilidad::Disponible))
    {
        return Ok((q5::abrir(raiz, idioma, control)?, MotorEfectivo::Q5));
    }
    disponibilidad_apple(idioma).exigir()?;
    Ok((Apple::abrir(idioma, control)?, MotorEfectivo::Apple))
}

pub(super) struct FuenteMac {
    pub recursos: Option<PathBuf>,
}

impl Fuente for FuenteMac {
    fn disponibilidad(&self, idioma: &str) -> Disponibles {
        Disponibles {
            apple: disponibilidad_apple(idioma),
            q5: self
                .recursos
                .as_deref()
                .map_or(Disponibilidad::NoIncluido, q5::disponibilidad),
        }
    }

    fn abrir(
        &self,
        motor: MotorEfectivo,
        idioma: &str,
        control: Arc<ControlEntrada>,
    ) -> Resultado<EntradaAbierta> {
        let transcriptor = match motor {
            MotorEfectivo::Apple => Apple::abrir(idioma, control.clone())?,
            MotorEfectivo::Q5 => q5::abrir(
                self.recursos
                    .as_deref()
                    .ok_or_else(|| ErrorVoz::nuevo("MODELO_NO_INCLUIDO"))?,
                idioma,
                control.clone(),
            )?,
        };
        if control.parada_pedida() {
            return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
        }
        Permiso::pedir()?.esperar(&control)?;
        let micro = CapturaMac::abrir()?;
        let nativo = micro.nativo.clone();
        control.al_detener(move || nativo.detener());
        Ok(EntradaAbierta {
            transcriptor,
            micro: Some(Box::new(micro)),
        })
    }
}

fn idioma_ffi(idioma: &str) -> Option<CString> {
    (idioma.len() <= 64
        && !idioma.is_empty()
        && idioma
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| CString::new(idioma).ok())
    .flatten()
}

fn disponibilidad_apple(idioma: &str) -> Disponibilidad {
    let Some(idioma) = idioma_ffi(idioma) else {
        return Disponibilidad::IdiomaNoAdmitido;
    };
    // SAFETY: idioma is C-terminated and Swift copies it synchronously.
    match unsafe { voz_apple_disponibilidad(idioma.as_ptr()) } {
        1 => Disponibilidad::Disponible,
        2 => Disponibilidad::IdiomaNoAdmitido,
        3 => Disponibilidad::ModeloAusente,
        _ => Disponibilidad::NoDisponible,
    }
}

struct Permiso(NonNull<c_void>);
impl Permiso {
    fn pedir() -> Resultado<Self> {
        // SAFETY: returns the owned reference of an asynchronous permission request.
        NonNull::new(unsafe { voz_micro_permiso() })
            .map(Self)
            .ok_or_else(|| ErrorVoz::nuevo("SIN_PERMISO"))
    }
    fn esperar(&self, control: &ControlEntrada) -> Resultado<()> {
        let limite = Instant::now() + Duration::from_secs(60);
        while Instant::now() < limite && !control.parada_pedida() {
            // SAFETY: the retained request is valid until Drop.
            match unsafe { voz_micro_permiso_estado(self.0.as_ptr()) } {
                1 => return Ok(()),
                -1 => return Err(ErrorVoz::nuevo("SIN_PERMISO")),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        Err(ErrorVoz::nuevo("PERMISO_NO_CONFIRMADO"))
    }
}
impl Drop for Permiso {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns one retained Swift reference.
        unsafe { voz_micro_permiso_soltar(self.0.as_ptr()) }
    }
}

struct MicroNativo(NonNull<c_void>);
// SAFETY: Swift serializes reads/stop/input with locks. The Arc keeps the
// reference live until both the Rust reader and the stop callback release it.
unsafe impl Send for MicroNativo {}
unsafe impl Sync for MicroNativo {}

impl MicroNativo {
    fn detener(&self) {
        // SAFETY: Swift's stop operation is idempotent and synchronized.
        unsafe { voz_micro_detener(self.0.as_ptr()) }
    }
}
impl Drop for MicroNativo {
    fn drop(&mut self) {
        // SAFETY: this is the last Rust owner of the Swift object.
        unsafe { voz_micro_soltar(self.0.as_ptr()) }
    }
}

struct CapturaMac {
    nativo: Arc<MicroNativo>,
    convertir: Remuestreo,
    lote: Zeroizing<Vec<f32>>,
    frecuencia: u32,
    ultimo_pcm: Instant,
}
impl CapturaMac {
    fn abrir() -> Resultado<Self> {
        let mut frecuencia = 0;
        // SAFETY: frecuencia points to writable storage for the duration of the call.
        let p = unsafe { voz_micro_abrir(&mut frecuencia) };
        let nativo = Arc::new(MicroNativo(
            NonNull::new(p).ok_or_else(|| ErrorVoz::nuevo("DISPOSITIVO_PERDIDO"))?,
        ));
        Ok(Self {
            nativo,
            convertir: Remuestreo::nuevo(frecuencia as u32)?,
            frecuencia: frecuencia as u32,
            ultimo_pcm: Instant::now(),
            lote: Zeroizing::new(vec![0.0; 4096]),
        })
    }
}
impl Microfono for CapturaMac {
    fn atraso(&self) -> Duration {
        // SAFETY: the Arc retains the synchronized native producer.
        let cantidad = unsafe { voz_micro_cantidad(self.nativo.0.as_ptr()) }.max(0) as u64;
        Duration::from_millis(1000 * cantidad / u64::from(self.frecuencia))
    }

    fn leer(&mut self) -> Resultado<Zeroizing<Vec<i16>>> {
        // SAFETY: the native method writes at most lote.len() floats.
        let n = unsafe {
            voz_micro_leer(
                self.nativo.0.as_ptr(),
                self.lote.as_mut_ptr(),
                self.lote.len() as i32,
            )
        };
        match n {
            -2 => Err(ErrorVoz::nuevo("PRESION_AUDIO")),
            -1 => Err(ErrorVoz::nuevo("DISPOSITIVO_PERDIDO")),
            n if n >= 0 && n as usize <= self.lote.len() => {
                if n > 0 {
                    self.ultimo_pcm = Instant::now();
                } else if self.ultimo_pcm.elapsed() > Duration::from_secs(3) {
                    return Err(ErrorVoz::nuevo("DISPOSITIVO_PERDIDO"));
                }
                let mut salida = Zeroizing::new(Vec::new());
                self.convertir
                    .convertir(&self.lote[..n as usize], &mut salida);
                self.lote[..n as usize].zeroize();
                Ok(salida)
            }
            _ => Err(ErrorVoz::nuevo("DISPOSITIVO_PERDIDO")),
        }
    }
}

struct Apple {
    nativo: Option<NonNull<c_void>>,
    control: Arc<ControlEntrada>,
    reloj: RangosApple,
}

// SAFETY: the pointer is uniquely retained, only used by the controller thread;
// Swift's own task only touches the synchronized result queue.
unsafe impl Send for Apple {}

#[derive(Default)]
struct RangosApple {
    confirmado: i64,
    clave: u32,
    revision: u32,
}

impl RangosApple {
    fn registrar(
        &mut self,
        inicio: i64,
        fin: i64,
        definitivo: bool,
        texto: String,
    ) -> Option<Hipotesis> {
        if fin <= self.confirmado || inicio < 0 || fin <= inicio {
            return None;
        }
        self.revision += 1;
        let h = Hipotesis {
            rango: Some(RangoMuestras {
                inicio: inicio as u64,
                fin: fin as u64,
            }),
            clave: self.clave,
            revision: self.revision,
            definitiva: definitivo,
            texto,
        };
        if definitivo {
            self.confirmado = fin;
            self.clave += 1;
            self.revision = 0;
        }
        Some(h)
    }
}

impl Apple {
    fn abrir(idioma: &str, control: Arc<ControlEntrada>) -> Resultado<Box<dyn Transcriptor>> {
        let idioma = idioma_ffi(idioma).ok_or_else(|| ErrorVoz::nuevo("IDIOMA_NO_ADMITIDO"))?;
        // SAFETY: the buffer is a live NUL-terminated string; Swift copies it.
        let nativo = NonNull::new(unsafe { voz_apple_abrir(idioma.as_ptr()) })
            .ok_or_else(|| ErrorVoz::nuevo("MOTOR_NO_DISPONIBLE"))?;
        Ok(Box::new(Self {
            nativo: Some(nativo),
            control,
            reloj: RangosApple::default(),
        }))
    }

    fn recibir(&mut self) -> Resultado<(Vec<Hipotesis>, bool)> {
        let p = self.nativo.ok_or_else(|| ErrorVoz::nuevo("TRANSCRIPTOR"))?;
        let mut texto = Zeroizing::new([0u8; MAX_TEXTO]);
        let mut fuera = Vec::new();
        for _ in 0..64 {
            let mut meta = [0i64; 4];
            // SAFETY: result writes at most texto.len() bytes and exactly four metadata entries.
            match unsafe {
                voz_apple_resultado(
                    p.as_ptr(),
                    texto.as_mut_ptr(),
                    texto.len() as i32,
                    meta.as_mut_ptr(),
                )
            } {
                0 => return Ok((fuera, false)),
                -3 => return Ok((fuera, true)),
                1 => {
                    let bytes = texto
                        .get(..meta[3] as usize)
                        .ok_or_else(|| ErrorVoz::nuevo("TRANSCRIPTOR"))?;
                    let copia = String::from_utf8_lossy(bytes).into_owned();
                    if let Some(h) = self.reloj.registrar(meta[0], meta[1], meta[2] == 1, copia) {
                        fuera.push(h);
                    }
                }
                -2 => return Err(ErrorVoz::nuevo("PRESION_AUDIO")),
                _ => return Err(ErrorVoz::nuevo("TRANSCRIPTOR")),
            }
        }
        Ok((fuera, false))
    }
}
impl Transcriptor for Apple {
    fn procesar(&mut self, pcm: &[i16]) -> Resultado<Vec<Hipotesis>> {
        let p = self.nativo.ok_or_else(|| ErrorVoz::nuevo("TRANSCRIPTOR"))?;
        // SAFETY: pcm is normalized input, bounded by MAX_PCM, and is copied synchronously.
        if !pcm.is_empty()
            && unsafe { voz_apple_pcm(p.as_ptr(), pcm.as_ptr(), pcm.len() as i32) } != 1
        {
            return Err(ErrorVoz::nuevo("PRESION_AUDIO"));
        }
        self.pendientes()
    }
    fn pendientes(&mut self) -> Resultado<Vec<Hipotesis>> {
        self.recibir().map(|(h, _)| h)
    }
    fn finalizar(&mut self) -> Resultado<Vec<Hipotesis>> {
        let p = self.nativo.ok_or_else(|| ErrorVoz::nuevo("TRANSCRIPTOR"))?;
        // SAFETY: the retained analyzer is valid and this is its only terminal input.
        unsafe { voz_apple_finalizar(p.as_ptr()) };
        let mut salida = Vec::new();
        while !self.control.vencida() {
            let (h, fin) = self.recibir()?;
            salida.extend(h);
            if fin {
                return Ok(salida);
            }
            if salida.len() > 128 {
                return Err(ErrorVoz::nuevo("PRESION_AUDIO"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(ErrorVoz::nuevo("PLAZO_CIERRE"))
    }
    fn cancelar(&mut self) {
        if let Some(p) = self.nativo.take() {
            // SAFETY: release the uniquely retained reference, which cancels Swift tasks.
            unsafe { voz_apple_soltar(p.as_ptr()) };
        }
    }
}
impl Drop for Apple {
    fn drop(&mut self) {
        self.cancelar();
    }
}
