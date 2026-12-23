//! Transcripción local de un archivo de audio.

use super::reuniones::DestinoReunion;
use super::*;
use std::path::Path;
use std::sync::atomic::AtomicU64;

const MAX_MUESTRAS: u64 = 6 * 3600 * MUESTRAS_SEGUNDO as u64;
const MAX_TRABAJOS: usize = 6;

const ADELANTO_APPLE_MS: u64 = 20_000;
const EXTENSIONES: [&str; 11] = [
    "m4a", "mp3", "wav", "aac", "aiff", "aif", "caf", "flac", "mp4", "m4v", "mov",
];

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TramoArchivo {
    pub(super) inicio_ms: u64,
    pub(super) fin_ms: u64,
    pub(super) texto: String,
}

impl Drop for TramoArchivo {
    fn drop(&mut self) {
        self.texto.zeroize();
    }
}

type Huella = (u64, std::time::SystemTime);

fn huella(ruta: &Path) -> Option<Huella> {
    let m = ruta.metadata().ok()?;
    Some((m.len(), m.modified().ok()?))
}

struct Hecho {
    ruta: PathBuf,
    huella: Option<Huella>,
    muestras: u64,
    tramos: Vec<TramoArchivo>,
}

#[derive(Default)]
pub(crate) struct Transcripciones {
    activo: Mutex<Option<(String, Arc<ControlEntrada>)>>,
    hechos: Mutex<VecDeque<(String, Hecho)>>,

    epoca: AtomicU64,
}

impl Transcripciones {
    pub(crate) fn interrumpir(&self) {
        if let Some((_, control)) = self.activo.lock().unwrap().as_ref() {
            control.cancelar();
        }
        let mut hechos = self.hechos.lock().unwrap();
        self.epoca.fetch_add(1, Ordering::SeqCst);
        hechos.clear();
    }

    fn epoca(&self) -> u64 {
        self.epoca.load(Ordering::SeqCst)
    }

    pub(crate) fn cancelar(&self, trabajo: &str) {
        if let Some((_, control)) = self
            .activo
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(id, _)| id == trabajo)
        {
            control.cancelar();
        }
    }

    pub(crate) fn descartar(&self, trabajo: &str) {
        self.cancelar(trabajo);
        self.hechos.lock().unwrap().retain(|(id, _)| id != trabajo);
    }

    fn retener(&self, trabajo: String, hecho: Hecho, epoca: u64) -> bool {
        let mut hechos = self.hechos.lock().unwrap();
        if self.epoca() != epoca {
            return false;
        }
        hechos.retain(|(id, _)| *id != trabajo);
        hechos.push_back((trabajo, hecho));
        while hechos.len() > MAX_TRABAJOS {
            hechos.pop_front();
        }
        true
    }

    fn tomar(&self, trabajo: &str) -> Option<(Hecho, u64)> {
        let mut hechos = self.hechos.lock().unwrap();
        let i = hechos.iter().position(|(id, _)| id == trabajo)?;
        hechos.remove(i).map(|(_, h)| (h, self.epoca()))
    }
}

struct Turno(Arc<Transcripciones>);
impl Drop for Turno {
    fn drop(&mut self) {
        *self.0.activo.lock().unwrap() = None;
    }
}

fn estado<R: Runtime>(app: &AppHandle<R>) -> Resultado<Arc<Transcripciones>> {
    app.try_state::<Arc<Transcripciones>>()
        .map(|s| s.inner().clone())
        .ok_or_else(|| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))
}

fn archivo_admitido(ruta: &Path) -> Resultado<PathBuf> {
    if !ruta.is_absolute() {
        return Err(ErrorVoz::nuevo("AUDIO_NO_ADMITIDO"));
    }
    let real = ruta
        .canonicalize()
        .map_err(|_| ErrorVoz::nuevo("AUDIO_ILEGIBLE"))?;
    let extension = real
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !EXTENSIONES.contains(&extension.as_str()) {
        return Err(ErrorVoz::nuevo("AUDIO_NO_ADMITIDO"));
    }
    if !real.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Err(ErrorVoz::nuevo("AUDIO_ILEGIBLE"));
    }
    Ok(real)
}

fn dentro_del_ambito(real: &Path, ambito: &Path) -> bool {
    let Ok(ambito) = ambito.canonicalize() else {
        return false;
    };
    let casa = super::super::sistema::home();
    let casa = casa.canonicalize().unwrap_or(casa);
    ambito.components().count() > 2 && ambito != casa && real.starts_with(&ambito)
}

fn recoger(tramos: &mut Vec<TramoArchivo>, hipotesis: Vec<Hipotesis>, muestras: u64) {
    for h in hipotesis {
        let texto = Zeroizing::new(h.texto);
        if !h.definitiva || texto.trim().is_empty() {
            continue;
        }
        let previo = tramos.last().map_or(0, |t| t.fin_ms);
        let (inicio, fin) = h.rango.map_or((previo, RangoMuestras::ms(muestras)), |r| {
            (RangoMuestras::ms(r.inicio), RangoMuestras::ms(r.fin))
        });
        let inicio_ms = inicio.max(previo).min(RangoMuestras::ms(muestras));
        tramos.push(TramoArchivo {
            inicio_ms,
            fin_ms: fin.max(inicio_ms),
            texto: texto.trim().to_owned(),
        });
    }
}

#[cfg(target_os = "macos")]
fn trabajar(
    ruta: &Path,
    recursos: Option<&Path>,
    idioma: &str,
    control: &Arc<ControlEntrada>,
    progreso: &mut dyn FnMut(u64, u64),
) -> Resultado<(Vec<TramoArchivo>, u64, MotorEfectivo)> {
    let mut audio = macos::ArchivoAudio::abrir(ruta)?;
    let total = audio.total();
    if total > MAX_MUESTRAS {
        return Err(ErrorVoz::nuevo("AUDIO_DEMASIADO_LARGO"));
    }
    let (mut transcriptor, motor) =
        macos::transcriptor_de_archivo(recursos, idioma, control.clone())?;
    let mut bloque = Zeroizing::new(vec![0i16; 2 * MUESTRAS_SEGUNDO]);
    let mut tramos = Vec::new();
    let mut muestras = 0u64;
    let resultado = (|| {
        loop {
            if control.vencida() {
                return Err(ErrorVoz::nuevo("TRANSCRIPCION_CANCELADA"));
            }
            let n = audio.leer(&mut bloque)?;
            if n == 0 {
                break;
            }
            muestras += n as u64;
            if muestras > MAX_MUESTRAS {
                return Err(ErrorVoz::nuevo("AUDIO_DEMASIADO_LARGO"));
            }
            recoger(&mut tramos, transcriptor.procesar(&bloque[..n])?, muestras);
            recoger(&mut tramos, transcriptor.pendientes()?, muestras);

            if matches!(motor, MotorEfectivo::Apple) {
                let mut quieto = Instant::now();
                while !control.vencida() && quieto.elapsed() < Duration::from_millis(300) {
                    let al_dia = tramos.last().map_or(0, |t| t.fin_ms);
                    if RangoMuestras::ms(muestras).saturating_sub(al_dia) < ADELANTO_APPLE_MS {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    let antes = tramos.len();
                    recoger(&mut tramos, transcriptor.pendientes()?, muestras);
                    if tramos.len() != antes {
                        quieto = Instant::now();
                    }
                }
            }
            progreso(muestras, total.max(muestras));
        }
        recoger(&mut tramos, transcriptor.finalizar()?, muestras);
        Ok(())
    })();
    transcriptor.cancelar();
    match resultado {
        Ok(()) => Ok((tramos, muestras, motor)),

        Err(_) if control.vencida() => Err(ErrorVoz::nuevo("TRANSCRIPCION_CANCELADA")),
        Err(e) => Err(e),
    }
}

#[cfg(not(target_os = "macos"))]
fn trabajar(
    _: &Path,
    _: Option<&Path>,
    _: &str,
    _: &Arc<ControlEntrada>,
    _: &mut dyn FnMut(u64, u64),
) -> Resultado<(Vec<TramoArchivo>, u64, MotorEfectivo)> {
    Err(ErrorVoz::nuevo("MOTOR_NO_DISPONIBLE"))
}

pub(crate) async fn transcribir<R: Runtime>(
    app: AppHandle<R>,
    trabajo_id: String,
    ruta: PathBuf,
    idioma: Option<String>,
    ambito: Option<PathBuf>,
) -> Resultado<Value> {
    if !identificador_valido(&trabajo_id) {
        return Err(ErrorVoz::nuevo("OPERACION_INVALIDA"));
    }
    let idioma = idioma.unwrap_or_else(|| "es-MX".into());
    let ruta = archivo_admitido(&ruta)?;
    if ambito.is_some_and(|a| !dentro_del_ambito(&ruta, &a)) {
        return Err(ErrorVoz::nuevo("AUDIO_FUERA_DE_AMBITO"));
    }
    let marca = huella(&ruta);
    let trabajos = estado(&app)?;
    let control = Arc::new(ControlEntrada::default());
    let epoca = trabajos.epoca();
    {
        let mut activo = trabajos.activo.lock().unwrap();
        if activo.is_some() {
            return Err(ErrorVoz::nuevo("VOZ_OCUPADA"));
        }
        *activo = Some((trabajo_id.clone(), control.clone()));
    }
    let turno = Turno(trabajos.clone());
    let recursos = app.path().resource_dir().ok();
    let (ventana, id, origen) = (app.clone(), trabajo_id.clone(), ruta.clone());
    let resultado = tauri::async_runtime::spawn_blocking(move || {
        let mut ultimo = Instant::now() - Duration::from_secs(1);
        let mut progreso = |hecho: u64, total: u64| {
            if ultimo.elapsed() < Duration::from_millis(200) && hecho < total {
                return;
            }
            ultimo = Instant::now();
            let _ = ventana.emit_to(
                EventTarget::webview_window("main"),
                "audio_transcripcion_progreso",
                json!({"trabajoId":id,"hechoMs":RangoMuestras::ms(hecho),"totalMs":RangoMuestras::ms(total)}),
            );
        };
        trabajar(&origen, recursos.as_deref(), &idioma, &control, &mut progreso)
    })
    .await
    .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"));
    drop(turno);
    let (tramos, muestras, motor) = resultado??;
    if tramos.is_empty() {
        return Err(ErrorVoz::nuevo("AUDIO_SIN_VOZ"));
    }
    let texto = Zeroizing::new(
        tramos
            .iter()
            .map(|t| t.texto.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let respuesta = json!({
        "trabajoId":trabajo_id,"duracionMs":RangoMuestras::ms(muestras),"motor":motor,
        "tramos":tramos,"texto":texto.as_str(),
    });
    let hecho = Hecho {
        ruta,
        huella: marca,
        muestras,
        tramos,
    };
    if !trabajos.retener(trabajo_id, hecho, epoca) {
        return Err(ErrorVoz::nuevo("TRANSCRIPCION_CANCELADA"));
    }
    Ok(respuesta)
}

pub(crate) async fn guardar<R: Runtime>(
    app: AppHandle<R>,
    trabajo_id: String,
    titulo: String,
    participantes: Vec<String>,
    destino: Option<DestinoReunion>,
) -> Resultado<Value> {
    let trabajos = estado(&app)?;
    let (hecho, epoca) = trabajos
        .tomar(&trabajo_id)
        .ok_or_else(|| ErrorVoz::nuevo("TRANSCRIPCION_NO_DISPONIBLE"))?;
    let auth = app.state::<Arc<MotorAuth>>().inner().clone();
    let raiz = super::super::sistema::soporte().join("reuniones");
    let (resultado, hecho) = tauri::async_runtime::spawn_blocking(move || {
        let almacen = Almacen::nuevo(raiz, auth);
        let r = importar(&almacen, &hecho, titulo, participantes, destino);
        (r, hecho)
    })
    .await
    .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))?;
    if resultado.is_err() {
        trabajos.retener(trabajo_id, hecho, epoca);
    }
    resultado
}

#[cfg(target_os = "macos")]
fn importar(
    almacen: &Almacen,
    hecho: &Hecho,
    titulo: String,
    participantes: Vec<String>,
    destino: Option<DestinoReunion>,
) -> Resultado<Value> {
    let mismo = hecho.huella.is_some() && huella(&hecho.ruta) == hecho.huella;
    let mut audio = mismo
        .then(|| macos::ArchivoAudio::abrir(&hecho.ruta).ok())
        .flatten();
    let mut resto = hecho.muestras;
    almacen.importar(titulo, participantes, destino, &hecho.tramos, |bloque| {
        let tope = bloque.len().min(resto as usize);
        let n = audio.as_mut().map_or(Ok(0), |a| a.leer(&mut bloque[..tope]))?;
        resto -= n as u64;
        Ok(n)
    })
}

#[cfg(not(target_os = "macos"))]
fn importar(
    almacen: &Almacen,
    hecho: &Hecho,
    titulo: String,
    participantes: Vec<String>,
    destino: Option<DestinoReunion>,
) -> Resultado<Value> {
    almacen.importar(titulo, participantes, destino, &hecho.tramos, |_| Ok(0))
}
