//! Dictado y transcripción en el equipo.

use super::auth::MotorAuth;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{ipc, AppHandle, Emitter, EventTarget, Manager, Runtime};
use zeroize::{Zeroize, Zeroizing};

pub(crate) mod archivo;
mod audio;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod q5;
pub(crate) mod reuniones;
use reuniones::{Almacen, ReunionActiva};

const MUESTRAS_SEGUNDO: usize = 16_000;
const MAX_PCM: usize = 4 * MUESTRAS_SEGUNDO;
const MAX_TRAMOS_SESION: usize = 4096;
const MAX_TEXTO: usize = 4096;
const PLAZO_CIERRE: Duration = Duration::from_secs(3);
type Resultado<T> = Result<T, ErrorVoz>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ErrorVoz {
    codigo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sesion_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    destino: Option<DestinoCaptura>,
    #[serde(skip_serializing_if = "Option::is_none")]
    estado: Option<EstadoCaptura>,
}

impl ErrorVoz {
    fn nuevo(codigo: &str) -> Self {
        Self {
            codigo: codigo.into(),
            sesion_id: None,
            destino: None,
            estado: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "tipo",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum DestinoCaptura {
    Dictado { chat_id: String },
    Reunion { reunion_id: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum MotorSolicitado {
    Auto,
    Apple,
    Q5,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MotorEfectivo {
    Apple,
    Q5,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disponibilidad {
    NoDisponible,
    IdiomaNoAdmitido,
    ModeloAusente,
    NoIncluido,
    Disponible,
}

impl Disponibilidad {
    fn exigir(self) -> Resultado<()> {
        match self {
            Self::Disponible => Ok(()),
            Self::ModeloAusente => Err(ErrorVoz::nuevo("MODELO_AUSENTE")),
            Self::NoIncluido => Err(ErrorVoz::nuevo("MODELO_NO_INCLUIDO")),
            Self::NoDisponible => Err(ErrorVoz::nuevo("MOTOR_NO_DISPONIBLE")),
            Self::IdiomaNoAdmitido => Err(ErrorVoz::nuevo("IDIOMA_NO_ADMITIDO")),
        }
    }
}

#[derive(Serialize)]
struct Disponibles {
    apple: Disponibilidad,
    q5: Disponibilidad,
}

impl Disponibles {
    fn elegir(&self, motor: MotorSolicitado) -> Resultado<MotorEfectivo> {
        match motor {
            MotorSolicitado::Apple => {
                self.apple.exigir()?;
                Ok(MotorEfectivo::Apple)
            }
            MotorSolicitado::Auto if matches!(self.apple, Disponibilidad::Disponible) => {
                Ok(MotorEfectivo::Apple)
            }
            MotorSolicitado::Auto | MotorSolicitado::Q5 => {
                self.q5.exigir()?;
                Ok(MotorEfectivo::Q5)
            }
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EstadoCaptura {
    Preparando,
    Escuchando,
    Recuperando,
    Cerrando,
    Cerrada,
    Interrumpida,
    SinPermiso,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SesionCaptura {
    sesion_id: String,
    destino: DestinoCaptura,
    motor: MotorEfectivo,
    idioma: String,
    estado: EstadoCaptura,
    seq: u64,
    duracion_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    motivo: Option<String>,
    provisionales: Vec<Tramo>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mencion {
    inicio: u64,
    fin: u64,
    participante: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tramo {
    sesion_id: String,
    destino: DestinoCaptura,
    seq: u64,
    tramo_id: String,
    orden: u64,
    revision: u64,
    #[serde(rename = "final")]
    definitivo: bool,
    texto: String,
    #[serde(default)]
    inicio_ms: Option<u64>,
    #[serde(default)]
    fin_ms: Option<u64>,
    menciones: Vec<Mencion>,
}

impl Drop for Tramo {
    fn drop(&mut self) {
        self.texto.zeroize();
    }
}

#[derive(Serialize)]
#[serde(
    tag = "tipo",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum EventoVoz<'a> {
    Estado {
        sesion_id: &'a str,
        destino: &'a DestinoCaptura,
        seq: u64,
        tramo_id: Option<()>,
        estado: EstadoCaptura,
        #[serde(skip_serializing_if = "Option::is_none")]
        motivo: Option<&'a str>,
        duracion_ms: u64,
        motor: MotorEfectivo,
    },
    Tramo(&'a Tramo),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct RangoMuestras {
    inicio: u64,
    fin: u64,
}

impl RangoMuestras {
    fn ms(muestras: u64) -> u64 {
        muestras / (MUESTRAS_SEGUNDO as u64 / 1000)
    }
}

struct Hipotesis {
    rango: Option<RangoMuestras>,
    clave: u32,
    revision: u32,
    definitiva: bool,
    texto: String,
}

trait Transcriptor: Send {
    fn procesar(&mut self, pcm: &[i16]) -> Resultado<Vec<Hipotesis>>;
    fn pendientes(&mut self) -> Resultado<Vec<Hipotesis>> {
        Ok(vec![])
    }
    fn finalizar(&mut self) -> Resultado<Vec<Hipotesis>>;
    fn cancelar(&mut self);
}

trait Fuente: Send {
    fn disponibilidad(&self, idioma: &str) -> Disponibles;
    fn abrir(
        &self,
        motor: MotorEfectivo,
        idioma: &str,
        control: Arc<ControlEntrada>,
    ) -> Resultado<EntradaAbierta>;
}

#[cfg(not(target_os = "macos"))]
struct FuenteSinAdaptador;
#[cfg(not(target_os = "macos"))]
impl Fuente for FuenteSinAdaptador {
    fn disponibilidad(&self, _: &str) -> Disponibles {
        Disponibles {
            apple: Disponibilidad::NoDisponible,
            q5: Disponibilidad::NoDisponible,
        }
    }
    fn abrir(
        &self,
        _: MotorEfectivo,
        _: &str,
        _: Arc<ControlEntrada>,
    ) -> Resultado<EntradaAbierta> {
        Err(ErrorVoz::nuevo("MOTOR_NO_DISPONIBLE"))
    }
}

#[derive(Default)]
struct ControlEntrada {
    parada: Mutex<ParadaEntrada>,
    limite: Mutex<Option<Instant>>,
    cancelada: AtomicBool,
}

#[derive(Default)]
struct ParadaEntrada {
    pedida: bool,
    detener: Option<Box<dyn FnOnce() + Send>>,
}

impl ControlEntrada {
    fn al_detener(&self, detener: impl FnOnce() + Send + 'static) {
        let mut p = self.parada.lock().unwrap();
        if p.pedida {
            drop(p);
            detener();
        } else {
            p.detener = Some(Box::new(detener));
        }
    }

    fn detener(&self, limite: Instant) {
        {
            let mut plazo = self.limite.lock().unwrap();
            *plazo = Some(plazo.map_or(limite, |actual| actual.min(limite)));
        }
        let detener = {
            let mut p = self.parada.lock().unwrap();
            p.pedida = true;
            p.detener.take()
        };
        if let Some(detener) = detener {
            detener();
        }
    }

    fn parada_pedida(&self) -> bool {
        self.parada.lock().unwrap().pedida
    }

    fn cancelar(&self) {
        self.cancelada.store(true, Ordering::Release);
    }

    fn vencida(&self) -> bool {
        self.cancelada.load(Ordering::Acquire)
            || self
                .limite
                .lock()
                .unwrap()
                .is_some_and(|fin| Instant::now() >= fin)
    }
}

struct EntradaAbierta {
    transcriptor: Box<dyn Transcriptor>,
    micro: Option<Box<dyn audio::Microfono>>,
}

impl Drop for EntradaAbierta {
    fn drop(&mut self) {
        self.transcriptor.cancelar();
    }
}

type Emitir<'a> = &'a dyn Fn(EventoVoz<'_>);

struct Captura {
    foto: SesionCaptura,
    entrada: Option<EntradaAbierta>,
    control_entrada: Arc<ControlEntrada>,
    reunion: Option<ReunionActiva>,
    muestras: u64,
    ultimo_rango_confirmado: RangoMuestras,
    nivel: audio::Nivel,
    claves: HashMap<u32, Option<Tramo>>,
    orden: u64,
    finales: Vec<Tramo>,
}

impl Drop for Captura {
    fn drop(&mut self) {
        self.control_entrada.detener(Instant::now());
        self.control_entrada.cancelar();
    }
}

impl Captura {
    fn estado(&mut self, estado: EstadoCaptura, motivo: Option<&str>, emitir: Emitir<'_>) {
        self.foto.estado = estado;
        self.foto.motivo = motivo.map(str::to_owned);
        self.foto.seq += 1;
        emitir(EventoVoz::Estado {
            sesion_id: &self.foto.sesion_id,
            destino: &self.foto.destino,
            seq: self.foto.seq,
            tramo_id: None,
            estado,
            motivo,
            duracion_ms: self.foto.duracion_ms,
            motor: self.foto.motor,
        });
    }

    fn foto(&self) -> SesionCaptura {
        let mut foto = self.foto.clone();
        foto.provisionales = self.claves.values().flatten().cloned().collect();
        foto.provisionales.sort_by_key(|t| t.orden);
        foto
    }
}

struct DictadoCerrado {
    foto: SesionCaptura,
    finales: Vec<Tramo>,
}
type Trabajo = Box<dyn FnOnce(&mut Controlador) + Send>;
struct SalidaNativa {
    evento: Box<dyn for<'a> Fn(EventoVoz<'a>) + Send>,
    nivel: Box<dyn Fn(&str, f32) + Send>,
}

pub(crate) struct VozApp {
    trabajo: mpsc::Sender<Trabajo>,
    control: Arc<Mutex<Admision>>,
    ciclo: Mutex<()>,
}

#[derive(Default)]
struct Admision {
    epoca: u64,
    barreras: usize,
    saliendo: bool,
    en_cola: usize,
    entrada: Option<Arc<ControlEntrada>>,
}

pub(crate) struct Controlador {
    auth: Arc<MotorAuth>,
    control: Arc<Mutex<Admision>>,
    fuente: Box<dyn Fuente>,
    almacen: Almacen,
    captura: Option<Captura>,
    salida_nativa: Option<SalidaNativa>,
    dictados: VecDeque<DictadoCerrado>,
}

fn id_nuevo() -> Resultado<String> {
    super::cripto_pq::csprng_bytes::<16>()
        .map(hex::encode)
        .map_err(|_| ErrorVoz::nuevo("IDENTIDAD_NO_DISPONIBLE"))
}

fn identificador_valido(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn emisor<R: Runtime>(app: &AppHandle<R>) -> impl Fn(EventoVoz<'_>) + '_ {
    move |ev| {
        let _ = app.emit_to(EventTarget::webview_window("main"), "voz_evento", &ev);
    }
}

impl VozApp {
    fn nueva(
        auth: Arc<MotorAuth>,
        raiz: PathBuf,
        fuente: Box<dyn Fuente>,
        salida_nativa: Option<SalidaNativa>,
    ) -> Arc<Self> {
        let (trabajo, receptor) = mpsc::channel::<Trabajo>();
        let control = Arc::new(Mutex::new(Admision::default()));
        let admision = control.clone();
        std::thread::spawn(move || {
            let mut c = Controlador {
                almacen: Almacen::nuevo(raiz, auth.clone()),
                auth,
                control: admision,
                fuente,
                captura: None,
                salida_nativa,
                dictados: VecDeque::new(),
            };
            loop {
                if let Some(atraso) = c.atraso_micro() {
                    let espera = if atraso >= Duration::from_millis(100) {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(20)
                    };
                    match receptor.recv_timeout(espera) {
                        Ok(tarea) => tarea(&mut c),
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    c.sondear_micro();
                } else if let Ok(tarea) = receptor.recv() {
                    tarea(&mut c);
                } else {
                    break;
                }
            }
        });
        Arc::new(Self {
            trabajo,
            control,
            ciclo: Mutex::new(()),
        })
    }

    pub(crate) fn instalar<R: Runtime>(app: &tauri::App<R>) {
        let auth = app.state::<Arc<MotorAuth>>().inner().clone();
        #[cfg(target_os = "macos")]
        let fuente = Box::new(macos::FuenteMac {
            recursos: app.path().resource_dir().ok(),
        });
        #[cfg(not(target_os = "macos"))]
        let fuente = Box::new(FuenteSinAdaptador);
        let eventos = app.handle().clone();
        let niveles = eventos.clone();
        let salida = SalidaNativa {
            evento: Box::new(move |e| emisor(&eventos)(e)),
            nivel: Box::new(move |id, nivel| {
                let _ = niveles.emit_to(
                    EventTarget::webview_window("main"),
                    "voz_nivel",
                    json!({"sesionId":id,"nivel":nivel}),
                );
            }),
        };
        app.manage(Self::nueva(
            auth,
            super::sistema::soporte().join("reuniones"),
            fuente,
            Some(salida),
        ));
    }

    fn encolar<T: Send + 'static>(
        &self,
        entrada: bool,
        f: impl FnOnce(&mut Controlador) -> Resultado<T> + Send + 'static,
    ) -> Resultado<tokio::sync::oneshot::Receiver<Resultado<T>>> {
        let (responder, respuesta) = tokio::sync::oneshot::channel();
        let control = self.control.clone();
        let mut a = self.control.lock().unwrap();
        if a.saliendo || a.barreras != 0 {
            return Err(ErrorVoz::nuevo("AUTH_LOCKED"));
        }
        if a.en_cola >= 16 {
            return Err(ErrorVoz::nuevo("VOZ_OCUPADA"));
        }
        let epoca = a.epoca;
        let captura = entrada.then(|| a.entrada.clone()).flatten();
        a.en_cola += 1;
        let enviado = self.trabajo.send(Box::new(move |c| {
            {
                let mut a = control.lock().unwrap();
                a.en_cola -= 1;

                let drenable = captura.as_ref().is_some_and(|e| !e.vencida());
                if a.epoca != epoca && !drenable {
                    let _ = responder.send(Err(ErrorVoz::nuevo("AUTH_LOCKED")));
                    return;
                }
            }
            let r = c
                .auth
                .requerir_desbloqueo()
                .map_err(|_| ErrorVoz::nuevo("AUTH_LOCKED"))
                .and_then(|()| f(c))
                .and_then(|valor| {
                    c.auth
                        .requerir_desbloqueo()
                        .map_err(|_| ErrorVoz::nuevo("AUTH_LOCKED"))?;
                    if !entrada && control.lock().unwrap().epoca != epoca {
                        return Err(ErrorVoz::nuevo("AUTH_LOCKED"));
                    }
                    Ok(valor)
                });
            let _ = responder.send(r);
        }));
        if enviado.is_err() {
            a.en_cola -= 1;
            return Err(ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"));
        }
        Ok(respuesta)
    }

    pub(crate) fn barrera<R: Runtime, T>(
        &self,
        app: &AppHandle<R>,
        motivo: &str,
        f: impl FnOnce(bool) -> T,
    ) -> T {
        let _ciclo = self.ciclo.lock().unwrap();
        let salida = matches!(motivo, "conservar_daemon" | "apagar_todo" | "salida");
        let entrada = {
            let mut a = self.control.lock().unwrap();
            if salida && a.saliendo {
                drop(a);
                return f(true);
            }
            a.epoca += 1;
            a.barreras += 2;
            a.saliendo |= salida;
            a.entrada.clone()
        };
        let limite = Instant::now() + PLAZO_CIERRE;
        if let Some(e) = &entrada {
            e.detener(limite);
        }
        let app = app.clone();
        let motivo = motivo.to_owned();
        let (acuse, r) = mpsc::sync_channel(1);
        let control = self.control.clone();

        let enviado = self
            .trabajo
            .send(Box::new(move |c| {
                let _ = c.cerrar(Some(&motivo), limite, &emisor(&app));
                if salida {
                    c.salida_nativa = None;
                }
                control.lock().unwrap().barreras -= 1;
                let _ = acuse.send(());
            }))
            .is_ok();
        if !enviado {
            self.control.lock().unwrap().barreras -= 1;
        }
        let completa = enviado
            && r.recv_timeout(limite.saturating_duration_since(Instant::now()))
                .is_ok();
        if !completa {
            if let Some(e) = entrada {
                e.cancelar();
            }
        }
        let resultado = f(completa);
        self.control.lock().unwrap().barreras -= 1;
        resultado
    }

    pub(crate) fn cerrar_app<R: Runtime>(app: &AppHandle<R>) {
        if let Some(voz) = app.try_state::<Arc<Self>>() {
            voz.barrera(app, "salida", |_| ());
        }
    }
}

impl Controlador {
    fn estado(&mut self, args: Foto) -> Resultado<Value> {
        if let Some(id) = args.sesion_id {
            let desde = args.desde_seq.unwrap_or(0);
            if let Some(c) = self.captura.as_mut().filter(|c| c.foto.sesion_id == id) {
                let foto = c.foto();
                c.finales.retain(|t| t.seq > desde);
                return con_finales(&foto, &c.finales);
            }
            if let Some(c) = self.dictados.iter_mut().find(|c| c.foto.sesion_id == id) {
                c.finales.retain(|t| t.seq > desde);
                return con_finales(&c.foto, &c.finales);
            }
            return Ok(json!({"estado":"libre","provisionales":[],"finales":[]}));
        }
        Ok(self
            .captura
            .as_ref()
            .map(|c| json!(c.foto()))
            .unwrap_or_else(|| json!({"estado":"libre","provisionales":[]})))
    }

    fn reservar(
        &mut self,
        destino: DestinoCaptura,
        motor: MotorSolicitado,
        idioma: String,
        orden: u64,
    ) -> Resultado<()> {
        if let Some(c) = &self.captura {
            return Err(ErrorVoz {
                codigo: "MICRO_OCUPADO".into(),
                sesion_id: Some(c.foto.sesion_id.clone()),
                destino: Some(c.foto.destino.clone()),
                estado: Some(c.foto.estado),
            });
        }
        if matches!(destino, DestinoCaptura::Dictado { .. }) {
            self.dictados.retain(|c| !c.finales.is_empty());
            if self.dictados.len() >= 16 {
                return Err(ErrorVoz::nuevo("VOZ_OCUPADA"));
            }
        }
        let motor = self.fuente.disponibilidad(&idioma).elegir(motor)?;
        let sesion_id = id_nuevo()?;
        let control_entrada = Arc::new(ControlEntrada::default());
        {
            let mut a = self.control.lock().unwrap();
            if a.barreras != 0 || a.saliendo {
                return Err(ErrorVoz::nuevo("AUTH_LOCKED"));
            }
            a.entrada = Some(control_entrada.clone());
        }
        self.captura = Some(Captura {
            foto: SesionCaptura {
                sesion_id,
                destino,
                motor,
                idioma,
                estado: EstadoCaptura::Preparando,
                seq: 0,
                duracion_ms: 0,
                motivo: None,
                provisionales: vec![],
            },
            entrada: None,
            control_entrada,
            reunion: None,
            muestras: 0,
            ultimo_rango_confirmado: RangoMuestras::default(),
            nivel: audio::Nivel::default(),
            claves: HashMap::new(),
            orden,
            finales: vec![],
        });
        Ok(())
    }

    fn abrir(&mut self, emitir: Emitir<'_>) -> Resultado<SesionCaptura> {
        let c = self
            .captura
            .as_mut()
            .ok_or_else(|| ErrorVoz::nuevo("SESION_NO_DISPONIBLE"))?;
        c.estado(EstadoCaptura::Preparando, None, emitir);

        let requiere_micro = self.salida_nativa.is_some();
        let apertura = self
            .fuente
            .abrir(c.foto.motor, &c.foto.idioma, c.control_entrada.clone())
            .and_then(|entrada| {
                let falta_micro = requiere_micro && entrada.micro.is_none();
                c.entrada = Some(entrada);
                if falta_micro {
                    return Err(ErrorVoz::nuevo("DISPOSITIVO_PERDIDO"));
                }
                Ok(())
            });
        match apertura {
            Ok(()) => {
                c.estado(EstadoCaptura::Escuchando, None, emitir);
                Ok(c.foto())
            }
            Err(error) => {
                let estado = if error.codigo == "SIN_PERMISO" {
                    EstadoCaptura::SinPermiso
                } else {
                    EstadoCaptura::Interrumpida
                };
                c.estado(estado, None, emitir);
                if let Some(r) = c.reunion.as_mut() {
                    let _ = r.cerrar(&self.almacen, Some("fuente"), false, false);
                }
                self.liberar_captura();
                Err(error)
            }
        }
    }

    fn liberar_captura(&mut self) -> Option<Captura> {
        self.control.lock().unwrap().entrada = None;
        self.captura.take()
    }

    fn hipotesis(
        &mut self,
        sesion: &str,
        hipotesis: Hipotesis,
        emitir: Emitir<'_>,
    ) -> Resultado<()> {
        let texto = Zeroizing::new(hipotesis.texto);
        let Some(c) = self.captura.as_mut().filter(|c| c.foto.sesion_id == sesion) else {
            return Ok(());
        };
        if c.control_entrada.vencida() {
            return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
        }
        let (tramo_id, orden) = match c.claves.get(&hipotesis.clave) {
            Some(Some(t)) if t.revision < u64::from(hipotesis.revision) => {
                (t.tramo_id.clone(), t.orden)
            }
            Some(_) => return Ok(()),
            None => {
                if c.claves.len() >= MAX_TRAMOS_SESION {
                    return Err(ErrorVoz::nuevo("PRESION_AUDIO"));
                }
                c.orden += 1;
                (id_nuevo()?, c.orden)
            }
        };
        if texto.len() > MAX_TEXTO {
            return Err(ErrorVoz::nuevo("PRESION_AUDIO"));
        }
        let menciones = c
            .reunion
            .as_ref()
            .map(|r| r.anotar(&texto))
            .unwrap_or_default();
        let confirmado = hipotesis.definitiva.then(|| {
            let previo = c.ultimo_rango_confirmado;
            let rango = hipotesis.rango.unwrap_or(RangoMuestras {
                inicio: previo.fin,
                fin: c.muestras,
            });
            let inicio = rango.inicio.min(c.muestras).max(previo.inicio);
            RangoMuestras {
                inicio,
                fin: rango.fin.min(c.muestras).max(inicio),
            }
        });
        let base = c
            .reunion
            .as_ref()
            .map_or(0, ReunionActiva::muestras_anteriores);
        let tramo = Tramo {
            sesion_id: sesion.to_owned(),
            destino: c.foto.destino.clone(),
            seq: c.foto.seq + 1,
            tramo_id,
            orden,
            revision: u64::from(hipotesis.revision),
            definitivo: hipotesis.definitiva,
            texto: texto.to_string(),
            inicio_ms: confirmado.map(|r| RangoMuestras::ms(base + r.inicio)),
            fin_ms: confirmado.map(|r| RangoMuestras::ms(base + r.fin)),
            menciones,
        };
        if let Some(rango) = confirmado {
            if let Some(r) = c.reunion.as_mut() {
                r.confirmar(&self.almacen, &tramo)?;
            }
            c.ultimo_rango_confirmado = rango;
        }
        c.foto.seq = tramo.seq;
        emitir(EventoVoz::Tramo(&tramo));
        if tramo.definitivo {
            c.claves.insert(hipotesis.clave, None);
            if c.reunion.is_none() {
                c.finales.push(tramo);
            }
        } else {
            c.claves.insert(hipotesis.clave, Some(tramo));
        }
        Ok(())
    }

    fn atraso_micro(&self) -> Option<Duration> {
        Some(
            self.captura
                .as_ref()?
                .entrada
                .as_ref()?
                .micro
                .as_ref()?
                .atraso(),
        )
    }

    fn leer_micro(&mut self) -> Resultado<Option<Zeroizing<Vec<i16>>>> {
        self.captura
            .as_mut()
            .and_then(|c| c.entrada.as_mut())
            .and_then(|e| e.micro.as_mut())
            .map(|e| e.leer())
            .transpose()
    }

    fn sondear_micro(&mut self) {
        if self.atraso_micro().is_none() {
            return;
        }
        let Some(salida) = self.salida_nativa.take() else {
            return;
        };
        let emitir = &salida.evento;
        let c = self.captura.as_ref().unwrap();
        let id = c.foto.sesion_id.clone();
        let resultado = self
            .auth
            .requerir_desbloqueo()
            .map_err(|_| ErrorVoz::nuevo("AUTH_LOCKED"))
            .and_then(|()| match self.leer_micro()? {
                Some(pcm) if !pcm.is_empty() => {
                    let c = self.captura.as_mut().unwrap();
                    if !c.control_entrada.parada_pedida() {
                        let atraso = c
                            .entrada
                            .as_ref()
                            .and_then(|e| e.micro.as_ref())
                            .map(|micro| micro.atraso())
                            .unwrap_or_default();
                        match c.foto.estado {
                            EstadoCaptura::Escuchando if atraso >= Duration::from_millis(500) => {
                                c.estado(EstadoCaptura::Recuperando, None, emitir);
                            }
                            EstadoCaptura::Recuperando if atraso < Duration::from_millis(200) => {
                                c.estado(EstadoCaptura::Escuchando, None, emitir);
                            }
                            _ => (),
                        }
                        if let Some(nivel) = c.nivel.medir(&pcm, Instant::now()) {
                            (salida.nivel)(&id, nivel);
                        }
                    }
                    self.procesar_pcm(&id, &pcm, emitir)
                }
                _ => {
                    let e = self.captura.as_mut().unwrap().entrada.as_mut().unwrap();
                    for h in e.transcriptor.pendientes()? {
                        self.hipotesis(&id, h, emitir)?;
                    }
                    Ok(())
                }
            });
        if let Err(e) = resultado {
            if e.codigo == "DISPOSITIVO_PERDIDO" {
                let _ = self.cerrar(Some("dispositivo"), Instant::now() + PLAZO_CIERRE, emitir);
            } else {
                let _ = self.cerrar_con_opcion(
                    Some(motivo_error(&e)),
                    Instant::now(),
                    emitir,
                    false,
                    false,
                );
            }
        }
        self.salida_nativa = Some(salida);
    }

    fn procesar_pcm(&mut self, sesion: &str, datos: &[i16], emitir: Emitir<'_>) -> Resultado<()> {
        let Some(c) = self.captura.as_mut().filter(|c| c.foto.sesion_id == sesion) else {
            return Ok(());
        };
        if c.control_entrada.vencida() {
            return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
        }
        if datos.len() > MAX_PCM {
            return Err(ErrorVoz::nuevo("PRESION_AUDIO"));
        }
        let Some(entrada) = c.entrada.as_mut() else {
            return Ok(());
        };
        if let Some(reunion) = c.reunion.as_mut() {
            reunion.pcm(&self.almacen, sesion, datos)?;
        }
        c.muestras += datos.len() as u64;
        c.foto.duracion_ms = RangoMuestras::ms(
            c.muestras
                + c.reunion
                    .as_ref()
                    .map_or(0, ReunionActiva::muestras_anteriores),
        );
        for h in entrada.transcriptor.procesar(datos)? {
            self.hipotesis(sesion, h, emitir)?;
        }
        Ok(())
    }

    fn cerrar(
        &mut self,
        motivo: Option<&str>,
        limite: Instant,
        emitir: Emitir<'_>,
    ) -> Resultado<Value> {
        self.cerrar_con_opcion(motivo, limite, emitir, false, true)
    }

    fn cerrar_con_opcion(
        &mut self,
        motivo: Option<&str>,
        limite: Instant,
        emitir: Emitir<'_>,
        guardando: bool,
        drenar: bool,
    ) -> Resultado<Value> {
        let Some(c) = self.captura.as_mut() else {
            return Ok(json!({"estado":"libre"}));
        };
        let id = c.foto.sesion_id.clone();
        c.estado(EstadoCaptura::Cerrando, motivo, emitir);
        c.control_entrada.detener(limite);
        let control_entrada = c.control_entrada.clone();
        let mut perdio_pcm = false;
        let resultado: Resultado<()> = (|| {
            if !drenar {
                return Ok(());
            }
            if control_entrada.vencida() {
                return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
            }
            loop {
                match self.leer_micro() {
                    Ok(Some(pcm)) if !pcm.is_empty() => self.procesar_pcm(&id, &pcm, emitir)?,
                    Ok(_) => break,
                    Err(e) if e.codigo == "DISPOSITIVO_PERDIDO" => {
                        perdio_pcm = true;
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
            if let Some(r) = self.captura.as_mut().and_then(|c| c.reunion.as_mut()) {
                r.sellar_audio(&self.almacen, &id)?;
            }
            let finales = self
                .captura
                .as_mut()
                .and_then(|c| c.entrada.as_mut())
                .map(|e| e.transcriptor.finalizar())
                .transpose()?
                .unwrap_or_default();
            for h in finales {
                if control_entrada.vencida() {
                    return Err(ErrorVoz::nuevo("PLAZO_CIERRE"));
                }
                self.hipotesis(&id, h, emitir)?;
            }
            Ok(())
        })();
        let mut c = self.liberar_captura().unwrap();
        drop(c.entrada.take());
        c.claves.clear();
        let causa = resultado
            .as_ref()
            .err()
            .map(motivo_error)
            .or(motivo)
            .or(perdio_pcm.then_some("dispositivo"));
        let (acuse, error) = if let Some(r) = c.reunion.as_mut() {
            let cierre = r.cerrar(
                &self.almacen,
                causa,
                guardando,
                !drenar || resultado.is_err() || perdio_pcm,
            );
            (r.acuse(), cierre.err())
        } else {
            (Value::Null, None)
        };
        let causa = error.as_ref().map(motivo_error).or(causa);
        let estado = if causa.is_some() {
            EstadoCaptura::Interrumpida
        } else {
            EstadoCaptura::Cerrada
        };
        c.estado(estado, causa, emitir);
        let acuse = if c.reunion.is_some() {
            acuse
        } else {
            let acuse = json!({"sesionId":id,"estado":estado,"seq":c.foto.seq});
            self.dictados.push_back(DictadoCerrado {
                foto: c.foto.clone(),
                finales: std::mem::take(&mut c.finales),
            });
            acuse
        };
        resultado.and_then(|()| error.map_or(Ok(acuse), Err))
    }
}

fn motivo_error(e: &ErrorVoz) -> &'static str {
    match e.codigo.as_str() {
        "ESCRITURA" | "REUNION_ILEGIBLE" | "REUNION_NO_ENCONTRADA" => "escritura",
        "SIN_ESPACIO" => "sin_espacio",
        "PRESION_AUDIO" => "presion",
        "DISPOSITIVO_PERDIDO" => "dispositivo",
        "PLAZO_CIERRE" => "plazo",
        _ => "transcriptor",
    }
}

fn con_finales(foto: &SesionCaptura, finales: &[Tramo]) -> Resultado<Value> {
    let mut foto = json!(foto);
    foto["finales"] = json!(finales);
    Ok(foto)
}

pub(crate) struct Peticion<R: Runtime, T> {
    app: AppHandle<R>,
    voz: Arc<VozApp>,
    args: T,
}

impl<'de, R: Runtime, T: DeserializeOwned> ipc::CommandArg<'de, R> for Peticion<R, T> {
    fn from_command(cmd: ipc::CommandItem<'de, R>) -> Result<Self, ipc::InvokeError> {
        let w = cmd.message.webview_ref();
        let local = w.url().is_ok_and(|u| {
            u.scheme() == "tauri" && u.host_str() == Some("localhost") && u.port().is_none()
        });
        if w.label() != "main" || w.window().label() != "main" || !local {
            return Err("VOZ_ORIGEN_NO_AUTORIZADO".into());
        }
        let voz = w
            .try_state::<Arc<VozApp>>()
            .ok_or("VOZ_NO_DISPONIBLE")?
            .inner()
            .clone();
        let ipc::InvokeBody::Json(args) = cmd.message.payload() else {
            return Err("ARGUMENTOS_VOZ_INVALIDOS".into());
        };
        let args =
            T::deserialize(args).map_err(|_| ipc::InvokeError::from("ARGUMENTOS_VOZ_INVALIDOS"))?;
        Ok(Self {
            app: w.app_handle().clone(),
            voz,
            args,
        })
    }
}

impl<R: Runtime, T: Send + 'static> Peticion<R, T> {
    pub(crate) async fn ejecutar<U: Send + 'static>(
        self,
        f: impl FnOnce(&mut Controlador, T, Emitir<'_>) -> Resultado<U> + Send + 'static,
    ) -> Resultado<U> {
        let Self { app, args, voz } = self;
        voz.encolar(false, move |c| f(c, args, &emisor(&app)))?
            .await
            .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))?
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Idioma {
    idioma: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Foto {
    sesion_id: Option<String>,
    desde_seq: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Iniciar {
    destino: DestinoCaptura,
    motor: MotorSolicitado,
    idioma: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Detener {
    sesion_id: String,
}

impl Controlador {
    pub(crate) fn disponibilidad(&mut self, args: Idioma, _: Emitir<'_>) -> Resultado<Value> {
        Ok(json!(self.fuente.disponibilidad(&args.idioma)))
    }
    pub(crate) fn foto(&mut self, args: Foto, _: Emitir<'_>) -> Resultado<Value> {
        self.estado(args)
    }
    pub(crate) fn iniciar_dictado(
        &mut self,
        args: Iniciar,
        emitir: Emitir<'_>,
    ) -> Resultado<Value> {
        if !matches!(&args.destino, DestinoCaptura::Dictado { chat_id } if identificador_valido(chat_id))
        {
            return Err(ErrorVoz::nuevo("DESTINO_VOZ_INVALIDO"));
        }
        self.reservar(args.destino, args.motor, args.idioma, 0)?;
        self.abrir(emitir).map(|s| json!(s))
    }
    pub(crate) fn detener_dictado(
        &mut self,
        args: Detener,
        emitir: Emitir<'_>,
    ) -> Resultado<Value> {
        if self.captura.as_ref().is_some_and(|c| {
            c.foto.sesion_id == args.sesion_id
                && matches!(c.foto.destino, DestinoCaptura::Dictado { .. })
        }) {
            return self.cerrar(None, Instant::now() + PLAZO_CIERRE, emitir);
        }
        let acuse = self
            .dictados
            .iter()
            .find(|c| c.foto.sesion_id == args.sesion_id);
        Ok(acuse
            .map(|c| json!({"sesionId":args.sesion_id,"seq":c.foto.seq,"estado":c.foto.estado}))
            .unwrap_or_else(|| json!({"sesionId":args.sesion_id,"estado":"cerrada"})))
    }
}

#[cfg(all(target_os = "macos", feature = "voz-ensayo"))]
pub fn ensayar_motor(
    recursos: PathBuf,
    motor: &str,
    segundos: u64,
    solo_disponibilidad: bool,
) -> Result<Value, String> {
    let fuente = macos::FuenteMac {
        recursos: Some(recursos),
    };
    let idioma = "es-MX";
    let disponibles = fuente.disponibilidad(idioma);
    if solo_disponibilidad {
        return Ok(json!(disponibles));
    }
    let motor = match motor {
        "apple" => MotorSolicitado::Apple,
        "q5" => MotorSolicitado::Q5,
        _ => return Err("MOTOR_NO_DISPONIBLE".into()),
    };
    let prueba = || -> Resultado<Value> {
        let motor = disponibles.elegir(motor)?;
        let control = Arc::new(ControlEntrada::default());
        let inicio_apertura = Instant::now();
        let mut entrada = fuente.abrir(motor, idioma, control.clone())?;
        let apertura = inicio_apertura.elapsed();
        let micro = entrada.micro.as_mut().unwrap();
        let inicio = Instant::now();
        let limite = inicio + Duration::from_secs(segundos.clamp(1, 30));
        let mut muestras = 0;
        let mut primer_resultado = None;
        let mut finales = 0;
        while Instant::now() < limite {
            let pcm = micro.leer()?;
            muestras += pcm.len();
            let resultados = if pcm.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
                entrada.transcriptor.pendientes()?
            } else {
                entrada.transcriptor.procesar(&pcm)?
            };
            if !resultados.is_empty() && primer_resultado.is_none() {
                primer_resultado = Some(inicio.elapsed().as_millis() as u64);
            }
            finales += resultados
                .iter()
                .filter(|h| h.definitiva && !h.texto.trim().is_empty())
                .count();
        }
        let fin = Instant::now();
        control.detener(fin + PLAZO_CIERRE);
        loop {
            let pcm = micro.leer()?;
            if pcm.is_empty() {
                break;
            }
            muestras += pcm.len();
            finales += entrada
                .transcriptor
                .procesar(&pcm)?
                .iter()
                .filter(|h| h.definitiva && !h.texto.trim().is_empty())
                .count();
        }
        finales += entrada
            .transcriptor
            .finalizar()?
            .iter()
            .filter(|h| h.definitiva && !h.texto.trim().is_empty())
            .count();
        if muestras == 0 || finales == 0 {
            return Err(ErrorVoz::nuevo("ENSAYO_SIN_VOZ_CONFIRMADA"));
        }
        Ok(json!({"motor":motor,"muestras":muestras,"finales":finales,
            "aperturaMs":apertura.as_millis() as u64,
            "primerResultadoMs":primer_resultado,
            "drenajeMs":fin.elapsed().as_millis() as u64}))
    };
    prueba().map_err(|e| e.codigo)
}
