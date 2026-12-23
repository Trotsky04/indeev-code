//! Supervisión del proceso y de la red de un agente dentro de una sala.

use std::future::Future;
use std::io::{self, Read};
use std::os::unix::net::UnixStream as SocketLocal;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{self, Instant};

use crate::motor::sistema::matar_grupo_proceso;
use crate::motor::salas::ReservaAgenteSala;

const GRACIA: Duration = Duration::from_millis(300);
const PLAZO_APAGADO: Duration = Duration::from_secs(5);
const PLAZO_DRENAJE: Duration = Duration::from_millis(150);
pub(in crate::motor) const REVOCADO: &str =
    "El proxy de la sala se revocó y el subagente se detuvo.";

pub(in crate::motor) const PLAZO_VENCIDO: &str =
    "Venció el plazo de apagado de Claude de sala. La limpieza sigue en segundo plano.";

pub(in crate::motor) enum Fin {
    Salida(ExitStatus, bool, String),
    PlazoVencido,
}

impl Fin {
    pub(in crate::motor) fn resultado_local(self) -> (Option<i32>, Option<String>) {
        match self {
            Self::Salida(salida, _, stderr) => {
                let detalle = stderr.trim();
                (salida.code(), (!detalle.is_empty()).then(|| detalle.to_owned()))
            }
            Self::PlazoVencido => (
                None,
                Some("Venció el plazo de apagado del agente de sala. La limpieza sigue en segundo plano.".into()),
            ),
        }
    }
}

pub(in crate::motor) fn arrancar(
    cmd: &mut Command,
    mut vigencia: SocketLocal,
) -> Result<(Child, UnixStream), String> {
    match vigencia.read(&mut [0; 1]) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
        _ => return Err("La autorización del proxy de sala se revocó".into()),
    }
    let vigencia = UnixStream::from_std(vigencia).map_err(|e| e.to_string())?;
    let hijo = cmd
        .spawn()
        .map_err(|e| format!("No se pudo arrancar Claude: {e}"))?;
    Ok((hijo, vigencia))
}

enum Lectura {
    Stdout(String),
    Stderr(Vec<u8>),
}

pub(in crate::motor) fn guardar_stderr(cola: &mut String, bytes: &[u8]) {
    cola.push_str(&String::from_utf8_lossy(bytes));
    if cola.len() > 8000 {
        let corte = cola.ceil_char_boundary(cola.len() - 4000);
        cola.drain(..corte);
    }
}

#[derive(Default)]
pub(in crate::motor) struct RegistroSalas(Mutex<Vec<Weak<ControlSala>>>);

impl RegistroSalas {
    pub(in crate::motor) fn registrar(&self) -> Arc<ControlSala> {
        let control = Arc::new(ControlSala::default());
        let mut arranques = self.0.lock().unwrap();
        arranques.retain(|anterior| anterior.strong_count() > 0);
        arranques.push(Arc::downgrade(&control));
        control
    }

    pub(in crate::motor) fn cerrar_todo<T>(&self, retirar: impl FnOnce() -> T) -> T {
        let arranques = self.0.lock().unwrap();
        for control in arranques.iter().filter_map(Weak::upgrade) {
            let mut estado = control.estado.lock().unwrap();
            estado.cancelado = true;
            if let Some(pid) = estado.pid {
                matar_grupo_proceso(pid, true);
            }
        }
        retirar()
    }
}

#[derive(Default)]
struct EstadoSala {
    pid: Option<u32>,
    cancelado: bool,
    publicado: bool,
}

#[derive(Default)]
pub(in crate::motor) struct ControlSala {
    estado: Mutex<EstadoSala>,
    #[cfg(test)]
    retener_grupo: std::sync::atomic::AtomicBool,
}

impl ControlSala {
    pub(in crate::motor) fn publicar<T>(&self, instalar: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let mut estado = self.estado.lock().unwrap();
        if estado.cancelado || estado.pid.is_none() || estado.publicado {
            return Err("El arranque del agente de sala se canceló".into());
        }
        let resultado = instalar()?;
        estado.publicado = true;
        Ok(resultado)
    }

    pub(in crate::motor) fn publicado(&self) -> bool {
        self.estado.lock().unwrap().publicado
    }
}

struct Grupo(u32, Option<Arc<ControlSala>>);

impl Grupo {
    fn matar(&self) {
        if let Some(control) = &self.1 {
            let estado = control.estado.lock().unwrap();
            if let Some(pid) = estado.pid {
                matar_grupo_proceso(pid, true);
            }
        } else {
            matar_grupo_proceso(self.0, true);
        }
    }

    fn existe(&self) -> bool {
        let resultado = unsafe { libc::kill(-(self.0 as i32), 0) };
        resultado == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    fn confirmar_ausencia(&self) -> bool {
        let mut estado = self.1.as_ref().map(|control| control.estado.lock().unwrap());
        if self.existe() {
            return false;
        }
        if let Some(estado) = &mut estado {
            estado.pid = None;
        }
        #[cfg(test)]
        if self.1.as_ref().is_some_and(|control| control.retener_grupo.load(std::sync::atomic::Ordering::Acquire)) {
            return false;
        }
        true
    }
}

impl Drop for Grupo {
    fn drop(&mut self) {
        if self.0 > 1 {
            self.matar();
        }
    }
}

struct CierreLocal<F: FnOnce(Option<i32>, Option<String>)>(Option<F>);

impl<F: FnOnce(Option<i32>, Option<String>)> Drop for CierreLocal<F> {
    fn drop(&mut self) {
        if let Some(finalizar) = self.0.take() {
            finalizar(None, Some("Se interrumpió la vigilancia del agente de sala.".into()));
        }
    }
}

pub(in crate::motor) struct ProcesoSala {
    hijo: Child,
    grupo: Grupo,
    reserva: ReservaAgenteSala,
}

impl ProcesoSala {
    pub(in crate::motor) fn arrancar(
        cmd: &mut Command, mut reserva: ReservaAgenteSala, control: Arc<ControlSala>,
    ) -> Result<Self, String> {
        let mut estado = control.estado.lock().unwrap();
        if estado.cancelado {
            return Err("El arranque del agente de sala se canceló".into());
        }

        let hijo = cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("No se pudo arrancar el agente de sala: {e}"))?;
        let pid = hijo.id().expect("El hijo de sala aún no se ha recogido");
        estado.pid = Some(pid);
        drop(estado);
        let grupo = Grupo(pid, Some(control));
        reserva.arrancado();
        Ok(Self { hijo, grupo, reserva })
    }

    pub(in crate::motor) fn pid(&self) -> u32 {
        self.grupo.0
    }

    pub(in crate::motor) fn vigilar<F: Future<Output = ()>>(
        self,
        cortar: oneshot::Receiver<()>,
        ordenes: mpsc::Receiver<String>,
        procesar: impl FnMut(String) -> F,
        finalizar: impl FnOnce(Option<i32>, Option<String>),
    ) -> impl Future<Output = ()> {
        let mut cierre = CierreLocal(Some(finalizar));
        async move {
            self.vigilar_con_sondeo(cortar, ordenes, procesar, |fin| {
                if let Some(finalizar) = cierre.0.take() {
                    let (codigo, detalle) = fin.resultado_local();
                    finalizar(codigo, detalle);
                }
            }, Child::try_wait).await;
            drop(cierre);
        }
    }

    async fn vigilar_con_sondeo<F: Future<Output = ()>>(
        self,
        cortar: oneshot::Receiver<()>,
        mut ordenes: mpsc::Receiver<String>,
        procesar: impl FnMut(String) -> F,
        finalizar: impl FnOnce(Fin),
        sondear: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
    ) {
        let Self { mut hijo, grupo, reserva } = self;
        let mut entrada = hijo.stdin.take().expect("El agente de sala usa un pipe para stdin");
        let mut escritor = JoinSet::new();
        escritor.spawn(async move {
            while let Some(linea) = ordenes.recv().await {
                if entrada.write_all(linea.as_bytes()).await.is_err()
                    || entrada.write_all(b"\n").await.is_err()
                    || entrada.flush().await.is_err()
                {
                    break;
                }
            }
        });
        ejecutar_supervisado(hijo, grupo, None, cortar, procesar, |fin| {
            escritor.abort_all();
            finalizar(fin);
        }, sondear).await;
        reserva.salida_confirmada();
    }
}

pub(in crate::motor) async fn ejecutar<F: Future<Output = ()>>(
    hijo: Child,
    vigencia: UnixStream,
    cortar: oneshot::Receiver<()>,
    procesar: impl FnMut(String) -> F,
    finalizar: impl FnOnce(Fin),
) -> bool {
    ejecutar_con_sondeo(hijo, vigencia, cortar, procesar, finalizar, Child::try_wait).await
}

async fn ejecutar_con_sondeo<F: Future<Output = ()>>(
    hijo: Child,
    vigencia: UnixStream,
    cortar: oneshot::Receiver<()>,
    procesar: impl FnMut(String) -> F,
    finalizar: impl FnOnce(Fin),
    sondear: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
) -> bool {
    let grupo = Grupo(hijo.id().expect("Claude aún no se ha recogido"), None);
    ejecutar_supervisado(hijo, grupo, Some(vigencia), cortar, procesar, finalizar, sondear).await
}

async fn esperar_revocacion(vigencia: &mut Option<UnixStream>, aviso: &mut [u8; 1]) {
    match vigencia {
        Some(socket) => { let _ = socket.read(aviso).await; }
        None => std::future::pending().await,
    }
}

async fn ejecutar_supervisado<F: Future<Output = ()>>(
    mut hijo: Child,
    mut grupo: Grupo,
    mut vigencia: Option<UnixStream>,
    mut cortar: oneshot::Receiver<()>,
    mut procesar: impl FnMut(String) -> F,
    finalizar: impl FnOnce(Fin),
    mut sondear: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
) -> bool {
    let mut finalizar = Some(finalizar);
    let stdout = hijo.stdout.take().expect("El agente de sala usa un pipe para stdout");
    let mut stderr = hijo.stderr.take().expect("El agente de sala usa un pipe para stderr");
    let mut lectores = JoinSet::new();
    let (tx, mut rx) = mpsc::channel(64);
    let (eof, mut stdout_cerrado) = oneshot::channel();
    let salida = tx.clone();
    lectores.spawn(async move {
        let mut lineas = BufReader::new(stdout).lines();
        while let Ok(Some(linea)) = lineas.next_line().await {
            if salida.send(Lectura::Stdout(linea)).await.is_err() {
                break;
            }
        }
        let _ = eof.send(());
    });
    lectores.spawn(async move {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buf).await {
            if tx.send(Lectura::Stderr(buf[..n].to_vec())).await.is_err() {
                break;
            }
        }
    });

    let mut cola_err = String::new();
    let mut drenado = false;
    let mut revocado = false;
    let mut aviso = [0; 1];
    let salida = {
        let drenar = async {
            while let Some(lectura) = rx.recv().await {
                match lectura {
                    Lectura::Stdout(linea) => procesar(linea).await,
                    Lectura::Stderr(bytes) => guardar_stderr(&mut cola_err, &bytes),
                }
            }
        };
        tokio::pin!(drenar);

        let gracia = time::sleep(GRACIA);
        tokio::pin!(gracia);
        let mut inicio_apagado = None;
        let mut eof = false;
        let mut cancelado = false;
        let mut salida = loop {
            tokio::select! {
                biased;
                _ = esperar_revocacion(&mut vigencia, &mut aviso) => {
                    revocado = true;
                    break None;
                }
                salida = hijo.wait() => break salida.ok(),
                _ = &mut cortar, if !cancelado => {
                    cancelado = true;
                    matar_grupo_proceso(grupo.0, false);
                    if inicio_apagado.is_none() {
                        let inicio = *inicio_apagado.insert(Instant::now());
                        gracia.as_mut().reset(inicio + GRACIA);
                    }
                }
                _ = &mut stdout_cerrado, if !eof => {
                    eof = true;
                    if inicio_apagado.is_none() {
                        let inicio = *inicio_apagado.insert(Instant::now());
                        gracia.as_mut().reset(inicio + GRACIA);
                    }
                }
                _ = &mut gracia, if inicio_apagado.is_some() => break None,
                _ = &mut drenar, if !drenado => drenado = true,
            }
        };

        grupo.matar();
        let mut limite = inicio_apagado.unwrap_or_else(Instant::now) + PLAZO_APAGADO;
        let mut sondeo = time::interval(Duration::from_millis(10));
        sondeo.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        while salida.is_none() || !grupo.confirmar_ausencia() {
            tokio::select! {
                biased;
                _ = time::sleep_until(limite) => {
                    if let Some(cerrar_turno) = finalizar.take() {
                        cerrar_turno(Fin::PlazoVencido);
                        lectores.abort_all();
                    }
                    grupo.matar();
                    limite = Instant::now() + PLAZO_APAGADO;
                }
                _ = esperar_revocacion(&mut vigencia, &mut aviso), if !revocado => revocado = true,
                _ = sondeo.tick() => {
                    if salida.is_none() {
                        salida = sondear(&mut hijo).ok().flatten();
                    }
                }
                _ = &mut drenar, if !drenado && !revocado && finalizar.is_some() => drenado = true,
            }
        }
        grupo.0 = 0;
        drop(vigencia);
        if !drenado && !revocado && finalizar.is_some() {
            let _ = time::timeout(PLAZO_DRENAJE, &mut drenar).await;
        }
        salida.expect("la salida ya fue confirmada")
    };
    lectores.abort_all();
    if let Some(cerrar_turno) = finalizar {
        cerrar_turno(Fin::Salida(salida, revocado, cola_err));
        false
    } else {
        true
    }
}
