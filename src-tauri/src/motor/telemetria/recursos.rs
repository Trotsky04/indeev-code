//! Uso de CPU y memoria de la aplicación y sus procesos.

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;

const MIB: u64 = 1 << 20;
pub(super) const TOPE: u64 = 512 * MIB;
const RESERVA: u64 = 2048 * MIB;
const COLA: u64 = 8 * MIB;
const MAX: u64 = 16 * 1024;

pub(super) fn acotar_cierre(t: &mut RegistroTurnoInput) {
    t.error_resumen = None;
    let mut buf = [0u8; MAX as usize];
    let cabe = |t: &RegistroTurnoInput, buf: &mut [u8]| serde_json::to_writer(buf, t).is_ok();
    if t.medicion.as_ref().is_none_or(|m| m.pasos.len() <= 320) && cabe(t, &mut buf) {
        return;
    }

    let rutas = t
        .archivos_leidos
        .len()
        .saturating_add(t.archivos_editados.len());
    t.archivos_leidos = Vec::new();
    t.archivos_editados = Vec::new();
    t.experimento_flags["rutasOmitidas"] = json!(rutas);
    if let Some(m) = &mut t.medicion {
        m.parcial = true;
        m.omitidas = m
            .omitidas
            .saturating_add(m.pasos.len().saturating_sub(320) as u64);
        m.pasos.truncate(320);
        m.pasos.shrink_to_fit();
    }
    while !cabe(t, &mut buf) {
        if let Some(m) = t.medicion.as_mut().filter(|m| !m.pasos.is_empty()) {
            let n = m.pasos.len();
            m.pasos.truncate(n / 2);
            m.omitidas = m.omitidas.saturating_add((n - n / 2) as u64);
        } else {
            t.experimento_flags = json!({"rutasOmitidas":rutas,"flagsParciales":true});
            break;
        }
    }
}

const TIPOS: [&str; 5] = [
    "turnos",
    "compactaciones",
    "continuidad",
    "mapas",
    "memoria",
];

#[derive(Default, Clone, Copy)]
pub(super) struct Disco {
    base: u64,
    pub(super) wal: u64,
    shm: u64,
    logs: u64,
    libre: Option<u64>,
}
impl Disco {
    pub(super) fn medir(db: &Path) -> Option<Self> {
        fn tam(p: &Path) -> Option<u64> {
            match fs::symlink_metadata(p) {
                Ok(m) if m.is_file() => Some(m.len()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
                _ => None,
            }
        }
        let dir = db.parent()?;
        let mut logs = 0u64;
        for i in 0..5 {
            let suf = if i == 0 {
                String::new()
            } else {
                format!(".{i}")
            };
            logs = logs.saturating_add(tam(&dir.join(format!("logs/indeev-ops.jsonl{suf}")))?);
        }
        let aux = |s: &str| {
            let mut p = db.as_os_str().to_owned();
            p.push(s);
            tam(Path::new(&p))
        };
        Some(Self {
            base: tam(db)?,
            wal: aux("-wal")?,
            shm: aux("-shm")?,
            logs,
            libre: super::super::ffi_daemon::espacio_disponible(dir),
        })
    }
    fn total(self) -> u64 {
        self.base
            .saturating_add(self.wal)
            .saturating_add(self.shm)
            .saturating_add(self.logs)
    }
    fn nivel(self, pendiente: u64) -> u8 {
        self.nivel_con_tope(pendiente, TOPE)
    }
    pub(super) fn nivel_con_tope(self, pendiente: u64, tope: u64) -> u8 {
        let ocupado = self.total().saturating_add(pendiente);
        if ocupado >= tope * 95 / 100
            || self
                .libre
                .is_some_and(|n| n < RESERVA.saturating_add(pendiente))
        {
            3
        } else if ocupado >= tope * 85 / 100 {
            2
        } else if ocupado >= tope * 70 / 100 || self.libre.is_none_or(|n| n < 5 * 1024 * MIB) {
            1
        } else {
            0
        }
    }
    pub(super) fn margen_mantenimiento(self) -> bool {
        self.libre.is_some_and(|libre| {
            libre >= RESERVA.saturating_add(self.wal).saturating_add(16 * MIB)
        })
    }
}

pub(crate) fn admite_operaciones(db: &Path) -> bool {
    Disco::medir(db).is_some_and(|d| d.nivel(MAX * 2) < 3)
}

#[derive(Default)]
struct Estado {
    muestras: VecDeque<(i64, u64)>,
    latencias: VecDeque<u64>,
    hasta: Option<Instant>,
    fallos: u32,
    sanas: u8,
    inicio: Option<Instant>,
    saturada: Option<Instant>,
    por_tipo: [u64; 5],
    bytes_tipo: [u64; 5],
    pendientes: VecDeque<(u64, Instant)>,
    sec: u64,
    bytes: u64,
    pico: u64,
    repetidas: std::collections::HashMap<u64, (Instant, u32)>,
}
#[derive(Default)]
pub(super) struct Monitor {
    estado: Mutex<Estado>,
    pausa: AtomicBool,
    fallidos: AtomicU64,
    confirmacion: AtomicU64,
    omitidos: AtomicU64,
    descartados: AtomicU64,
    degradar: AtomicBool,
    error: AtomicBool,
}

pub(super) enum RechazoReserva {
    Descartada,
    Repetida,
}

impl Estado {
    fn observar(&mut self, d: Disco, ahora: i64) {
        if self.muestras.back().is_none_or(|x| ahora - x.0 >= 60_000) {
            if self.muestras.len() >= 10081 {
                self.muestras.pop_front();
            }
            self.muestras.push_back((ahora, d.total()));
        }
    }
    fn atrasada(&self) -> bool {
        self.saturada.is_some_and(|t| t.elapsed().as_secs() >= 30)
            || self
                .pendientes
                .front()
                .is_some_and(|(_, t)| t.elapsed().as_secs() >= 10)
    }
}

impl Monitor {
    fn estado(&self) -> std::sync::MutexGuard<'_, Estado> {
        self.estado.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn recuperar(&self, n: u64) {
        self.fallidos.fetch_add(n, Ordering::Relaxed);
    }
    pub fn reducido(&self) -> bool {
        self.degradar.load(Ordering::Relaxed)
    }
    pub fn pausa(&self) -> bool {
        self.pausa.load(Ordering::Relaxed)
    }
    pub fn excluir(&self, n: u64) {
        self.descartados.fetch_add(n, Ordering::Relaxed);
    }
    pub(super) fn repeticiones_omitidas(&self) -> u64 {
        self.omitidos.load(Ordering::Relaxed)
    }
    pub(super) fn evaluar_lote(&self, d: Option<Disco>, pendiente: u64, tope: u64) -> bool {
        if self.pausa() {
            return false;
        }
        let mut e = self.estado();
        if e.hasta.is_some_and(|h| h > Instant::now()) {
            return false;
        }
        if let Some(d) = d {
            e.observar(d, ahora_ms());
        }
        let nivel = d.map_or(3, |d| d.nivel_con_tope(pendiente, tope));
        self.degradar.store(nivel >= 2, Ordering::Relaxed);
        if nivel >= 3 {
            e.sanas = 0;
            e.inicio.get_or_insert_with(Instant::now);
            return false;
        }
        if e.inicio.is_some() || e.fallos > 0 {
            if nivel >= 2 {
                e.sanas = 0;
                return false;
            }
            e.sanas = e.sanas.saturating_add(1);
            if e.sanas < 3 {
                e.hasta = Some(Instant::now() + Duration::from_secs(5));
                return false;
            }
        }
        true
    }
    pub fn resultado(&self, ok: bool, n: u64, us: u64) {
        let mut e = self.estado();
        if ok {
            e.hasta = None;
            e.sanas = 0;
            e.fallos = 0;
            e.inicio = None;
            if n > 0 {
                self.confirmacion
                    .store(ahora_ms() as u64, Ordering::Relaxed);
            }
            if e.latencias.len() >= 128 {
                e.latencias.pop_front();
            }
            e.latencias.push_back(us);
        } else {
            self.recuperar(n);
            e.sanas = 0;
            let secs = [5, 15, 60, 300][e.fallos.min(3) as usize];
            e.fallos = e.fallos.saturating_add(1);
            e.hasta = Some(Instant::now() + Duration::from_secs(secs));
        }
        self.error.store(!ok, Ordering::Relaxed);
    }
    pub fn reservar(self: &Arc<Self>, m: &MensajeWorker) -> Result<Reserva, RechazoReserva> {
        if self.pausa() {
            return Err(RechazoReserva::Descartada);
        }

        let mut buf = [0u8; MAX as usize];
        let mut w = std::io::Cursor::new(&mut buf[..]);
        let (tipo, res) = match m {
            MensajeWorker::Turno(v) => (0, serde_json::to_writer(&mut w, v)),
            MensajeWorker::Compactacion(v, _) => (1, serde_json::to_writer(&mut w, v)),
            MensajeWorker::ActualizarPostRelevo(v) => (2, serde_json::to_writer(&mut w, v)),
            MensajeWorker::Repomap(v) => (3, serde_json::to_writer(&mut w, v)),
            MensajeWorker::Memoria(v) => (4, serde_json::to_writer(&mut w, v)),
            _ => return Ok(Reserva::default()),
        };
        res.map_err(|_| RechazoReserva::Descartada)?;
        let bytes = w.position();
        let raw = &buf[..bytes as usize];
        let mut e = self.estado();
        if bytes > MAX
            || e.bytes + bytes > COLA
            || (tipo >= 3
                && (e.atrasada()
                    || e.bytes + bytes > COLA * 7 / 8
                    || e.pendientes.len() >= CAPACIDAD_CANAL * 7 / 8))
        {
            return Err(RechazoReserva::Descartada);
        }
        if tipo >= 3 {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();

            tipo.hash(&mut h);
            raw.splitn(2, |b| *b == b',')
                .nth(1)
                .unwrap_or(raw)
                .hash(&mut h);
            if e.repetidas.len() >= 512 {
                e.repetidas.retain(|_, (t, _)| t.elapsed().as_secs() < 10);
            }
            if e.repetidas.len() < 512 || e.repetidas.contains_key(&h.finish()) {
                let par = e.repetidas.entry(h.finish()).or_insert((Instant::now(), 0));
                if par.0.elapsed().as_secs() >= 10 {
                    *par = (Instant::now(), 0);
                }
                par.1 = par.1.saturating_add(1);
                if par.1 > 100 {
                    self.omitidos.fetch_add(1, Ordering::Relaxed);
                    return Err(RechazoReserva::Repetida);
                }
            }
        }
        e.sec += 1;
        let id = e.sec;
        e.bytes += bytes;
        e.pico = e.pico.max(e.bytes);
        e.por_tipo[tipo] += 1;
        e.bytes_tipo[tipo] += bytes;
        e.pendientes.push_back((id, Instant::now()));
        if e.bytes * 5 >= COLA * 4 || e.pendientes.len() * 5 >= CAPACIDAD_CANAL * 4 {
            e.saturada.get_or_insert_with(Instant::now);
        }
        Ok(Reserva {
            monitor: Some(self.clone()),
            id,
            bytes,
        })
    }
}
#[derive(Default)]
pub(super) struct Reserva {
    monitor: Option<Arc<Monitor>>,
    id: u64,
    pub bytes: u64,
}
impl Drop for Reserva {
    fn drop(&mut self) {
        if let Some(m) = &self.monitor {
            let mut e = m.estado();
            if let Some(i) = e.pendientes.iter().position(|x| x.0 == self.id) {
                e.pendientes.remove(i);
            }
            e.bytes = e.bytes.saturating_sub(self.bytes);
            if e.bytes * 5 < COLA * 4 && e.pendientes.len() * 5 < CAPACIDAD_CANAL * 4 {
                e.saturada = None;
            }
        }
    }
}

impl MotorTelemetria {
    pub(super) fn comprobar_exportacion(&self, dir: &Path, bytes: u64) -> Result<(), String> {
        let libre = super::super::ffi_daemon::espacio_disponible(dir);
        if libre.is_none_or(|l| l < RESERVA.saturating_add(bytes)) {
            return Err("No hay margen suficiente en el volumen para esta operación".into());
        }
        Ok(())
    }
    pub fn recursos(&self, pausar: Option<bool>) -> Value {
        let m = &self.monitor;
        if let Some(v) = pausar {
            m.pausa.store(v, Ordering::Relaxed);
        }
        let disco = Disco::medir(&self.ruta_db);
        let mut e = m.estado();
        let ahora = ahora_ms();
        let (ops, fallos_log) = super::super::bitacora::global()
            .map(|b| b.perdidas(&self.ruta_db))
            .unwrap_or_default();
        let edad = e
            .pendientes
            .front()
            .map_or(0, |x| x.1.elapsed().as_millis() as u64);
        let nivel = disco.map_or(3, |d| d.nivel(e.bytes));
        let operativa = self.operativa.as_ref().map(|s| s.resumen());
        let (estado, motivo) = if self.tx.is_closed() {
            (
                "error",
                "El escritor se detuvo. Reinicia la aplicación para recuperarlo.",
            )
        } else if m.pausa() {
            ("manual", "La captura opcional está en pausa.")
        } else if disco.is_none() {
            ("pausa", "No se pudo medir el espacio de los registros.")
        } else if nivel == 3 {
            (
                "pausa",
                "La captura se detuvo para proteger el espacio libre.",
            )
        } else if m.error.load(Ordering::Relaxed) && e.sanas == 0 {
            (
                "error",
                "Falló la escritura. Se volverá a intentar con la próxima actividad.",
            )
        } else if e.sanas > 0 || e.inicio.is_some() {
            (
                "recuperando",
                "Comprobando el almacenamiento antes de reanudar.",
            )
        } else if e.atrasada() {
            (
                "degradado",
                "La cola tarda en vaciarse. Se priorizan los cierres.",
            )
        } else if nivel == 2 {
            (
                "degradado",
                "Queda poco margen. Se reduce el detalle opcional.",
            )
        } else if nivel == 1 {
            ("aviso", "Revisa el espacio disponible y la retención.")
        } else if ops > 0 || fallos_log > 0 {
            (
                "aviso",
                "Hay registros incompletos en la bitácora de este proceso.",
            )
        } else if self.drops.load(Ordering::Relaxed) > 0
            || m.fallidos.load(Ordering::Relaxed) > 0
            || m.descartados.load(Ordering::Relaxed) > 0
            || m.omitidos.load(Ordering::Relaxed) > 0
        {
            ("aviso", "La sesión contiene intervalos sin medición.")
        } else if operativa.as_ref().is_some_and(|v| v["estado"]=="degradada" || v["estado"]=="sin_fuente"
            || v["descartados"].as_u64().unwrap_or(0)>0 || v["errores"].as_u64().unwrap_or(0)>0) {
            ("aviso", "La cobertura del canal operativo es incompleta.")
        } else if operativa.is_none() && self.escritos.load(Ordering::Relaxed) == 0 && e.pendientes.is_empty() {
            (
                "vacio",
                "La captura está activa. Aquí aparecerá el primer lote de este proceso.",
            )
        } else {
            ("normal", "La captura local está activa.")
        };
        if let Some(d) = disco {
            e.observar(d, ahora);
        }
        let mut tiempos: Vec<_> = e.latencias.iter().copied().collect();
        tiempos.sort_unstable();
        let p = |n: usize| {
            tiempos
                .get((tiempos.len() * n).div_ceil(100).saturating_sub(1))
                .copied()
        };
        let tendencias:Vec<_>=[15,60,1440,10080].into_iter().map(|min|{
        let base=e.muestras.iter().rev().find(|(t,_)|ahora-*t>=min*60_000 && ahora-*t<min*60_000+120_000);
        json!({"minutos":min,"cambioBytes":base.zip(disco).map(|((_,b),d)|d.total() as i64-*b as i64)})
    }).collect();
        let productores: Vec<_> = TIPOS
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"nombre":n,"eventos":e.por_tipo[i],"bytes":e.bytes_tipo[i]}))
            .collect();
        let d=disco.map(|d|json!({"total":d.total(),"base":d.base,"wal":d.wal,"shm":d.shm,"logs":d.logs,"libre":d.libre,
        "porcentaje":100.0*d.total() as f64/TOPE as f64,
        "tramos":([d.base,d.wal,d.shm,d.logs].map(|n| n as f64 / TOPE as f64))}));
        let ult = m.confirmacion.load(Ordering::Relaxed);
        json!({"operativa":operativa, "omisionesBitacora":ops, "fallosJsonl":fallos_log, "estado":estado,"motivo":motivo,"manual":m.pausa(),"muestraMs":ahora,"disco":d,"limite":TOPE,
       "cola":e.pendientes.len(),"capacidad":CAPACIDAD_CANAL,"bytesCola":e.bytes,"maxBytes":COLA,"picoBytes":e.pico,
       "edadMs":edad,"confirmados":self.escritos.load(Ordering::Relaxed),"descartados":self.drops.load(Ordering::Relaxed)+m.descartados.load(Ordering::Relaxed),
       "fallidos":m.fallidos.load(Ordering::Relaxed),"repetidos":m.omitidos.load(Ordering::Relaxed),
       "ultimoMs":(ult>0).then_some(ult),"p50Us":p(50),"p95Us":p(95),"productores":productores,"tendencias":tendencias})
    }
}
