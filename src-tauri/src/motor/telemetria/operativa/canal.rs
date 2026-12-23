//! Entrega confirmada de los eventos operativos.

use super::*;
use crate::motor::{
    daemon,
    telemetria::{mantenimiento::Mantenimiento, recursos::Monitor, ESPERA_SQLITE},
};
use rusqlite::Connection;
use std::{
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::Duration,
};

#[derive(Default)]
pub(in crate::motor::telemetria) struct Salud {
    muestra: Mutex<Value>,
    errores: AtomicU64,
    pub(in crate::motor::telemetria) vaciada: std::sync::atomic::AtomicBool,
}
impl Salud {
    pub(in crate::motor::telemetria) fn resumen(&self) -> Value {
        let mut v = self.muestra.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if v.is_null() {
            v = json!({"estado":"sin_fuente"})
        }
        let errores = self.errores.load(Ordering::Relaxed);
        if errores > v["errores"].as_u64().unwrap_or_default() {
            v["estado"] = json!("degradada");
            v["errores"] = json!(errores);
        }
        v
    }
}
pub(in crate::motor::telemetria) struct Canal {
    pedir: SyncSender<Peticion>,
    respuesta: Receiver<Option<Lote>>,
    esperando: bool,
    salud: Arc<Salud>,
    cursor: Option<Peticion>,
    proxima: Instant,
    latido: Instant,
    estado: &'static str,
    bytes: i64,
    cotas: i64,
}
impl Canal {
    pub(in crate::motor::telemetria) fn nuevo(db: &Path, salud: Arc<Salud>) -> Option<Self> {
        if !habilitada() || db != sistema::soporte().join("telemetria.db") {
            return None;
        }
        let (pedir, orden) = sync_channel::<Peticion>(1);
        let (salida, respuesta) = sync_channel(1);
        let ruta = daemon::ruta_socket_daemon();

        thread::Builder::new()
            .name("indeev-telemetria-ipc".into())
            .spawn(move || {
                while let Ok(p) = orden.recv() {
                    let req = json!({"accion":"telemetria_operativa_v1","cursor":p});
                    let lote = daemon::enviar_comando_privilegiado(&ruta, &req)
                        .ok()
                        .filter(|v| v["ok"] == true)
                        .and_then(|mut v| serde_json::from_value::<Lote>(v["lote"].take()).ok())
                        .filter(|l| l.epoca == p.epoca && l.hechos.len() <= LOTE_MAX_EVENTOS);
                    if salida.send(lote).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            pedir,
            respuesta,
            esperando: false,
            salud,
            cursor: None,
            proxima: Instant::now(),
            latido: Instant::now(),
            estado: "",
            bytes: 0,
            cotas: 0,
        })
    }
    fn fallo(&mut self) {
        self.salud.errores.fetch_add(1, Ordering::Relaxed);
        if let Some(p) = self.cursor.as_mut() {
            if !matches!(p.incidente, Some((_, Causa::Disco))) {
                p.incidente = aleatorio().map(|id| (id, Causa::Disco))
            }
        }
        self.proxima = Instant::now() + Duration::from_millis(250);
        self.estado = "degradada";
    }
    pub(in crate::motor::telemetria) fn atender(
        &mut self,
        c: &mut Connection,
        sal: &SalProyecto,
        m: &Monitor,
        mant: &mut Mantenimiento,
        db: &Path,
    ) {
        if Instant::now() < self.proxima {
            return;
        }
        if !self.esperando {
            if self.cursor.is_none() {
                if !super::super::recursos::admite_operaciones(db) {
                    self.fallo();
                    return;
                }
                let _ = c.busy_timeout(Duration::ZERO);
                let inicio = almacen::migrar(c);
                let _ = c.busy_timeout(ESPERA_SQLITE);
                let Ok(cursor) = inicio else {
                    self.fallo();
                    return;
                };
                self.cursor = Some(cursor);
            }
            let p = self.cursor.as_mut().unwrap();
            if self.salud.vaciada.swap(false, Ordering::AcqRel) {
                if let Ok(nuevo) = almacen::cursor(c) {
                    *p = nuevo;
                    self.bytes = 0;
                    self.estado = "";
                } else {
                    self.salud.vaciada.store(true, Ordering::Release);
                    self.fallo();
                    return;
                }
            }
            p.pausa = m.pausa();
            if self.pedir.try_send(*p).is_err() {
                self.fallo();
                return;
            }
            self.esperando = true;
            return;
        }
        let Ok(lote) = self.respuesta.try_recv() else {
            return;
        };
        self.esperando = false;
        let p = self.cursor.as_mut().unwrap();
        let pausa = m.pausa();
        self.proxima = Instant::now() + Duration::from_millis(100);
        if p.pausa != pausa {
            return;
        }
        let estado = if lote.is_none() {
            "sin_fuente"
        } else if pausa {
            "pausada"
        } else if p.incidente.is_some() {
            "degradada"
        } else {
            "activa"
        };
        let n = lote.as_ref().map_or(0, |l| l.hechos.len());
        if n == LOTE_MAX_EVENTOS {
            self.proxima = Instant::now()
        }
        let cambio = lote.as_ref().is_some_and(|l| Some(l.instancia) != p.productor);
        if let Some(l) = &lote {
            let mut muestra = self.salud.muestra.lock().unwrap_or_else(|e| e.into_inner());
            if muestra.is_object() {
                muestra["observada"] = json!(l.observada);
                muestra["descartados"] = json!(l.descartados);
                if cambio {
                    muestra["confirmada"] = json!(0);
                }
            }
        }
        if n == 0 && !cambio && estado == self.estado && (lote.is_none() || Instant::now() < self.latido) {
            return;
        }

        if lote.is_none() && p.productor.is_some() && p.incidente.is_none() {
            p.incidente = aleatorio().map(|id| (id, Causa::Desconexion));
        }
        let disco = mant.atender(c, db);
        let margen = 1024 * 1024 + 32768 * n as u64;
        if disco.is_none_or(|d| d.nivel_con_tope(margen, mant.tope()) >= 3)
            || (!pausa && n > 0 && !m.evaluar_lote(disco, margen, mant.tope()))
        {
            self.fallo();
            return;
        }
        let _ = c.busy_timeout(Duration::ZERO);
        let r = (|| -> rusqlite::Result<()> {
            if let Some(l) = lote {
                if cambio && p.productor.is_some() {
                    self.salud.errores.store(0, Ordering::Relaxed)
                }
                let errores = self.salud.errores.load(Ordering::Relaxed);

                if self.bytes == 0
                    || self.cotas >= 1024 * 1024
                    || self.bytes + self.cotas >= almacen::PRESUPUESTO - 1024 * 1024
                {
                    self.bytes = almacen::espacio(c)?;
                    self.cotas = 0;
                }
                let exceso = self.bytes + self.cotas >= almacen::PRESUPUESTO - 1024 * 1024;
                let (nuevo, conflictos) = almacen::escribir(c, sal, &l, estado, errores, exceso)?;
                self.cotas += n as i64 * 2048;
                if exceso {
                    self.bytes = 0
                }
                let pendiente = p.incidente.filter(|(id, _)| Some(*id) != l.aviso);
                *p = nuevo;
                p.incidente = pendiente;
                if conflictos > 0 {
                    self.salud.errores.fetch_add(conflictos, Ordering::Relaxed);
                    p.incidente = aleatorio().map(|id| (id, Causa::Incompleto));
                }
            } else {
                c.execute(
                    "UPDATE tel_estado_v1 SET estado='sin_fuente',muestra_ms=?",
                    [ahora_ms()],
                )?;
            }
            let v=c.query_row("SELECT estado,seq_observada,seq_confirmada,descartados,errores FROM tel_estado_v1",[],|r|Ok(json!({
                "estado":r.get::<_,String>(0)?,"observada":r.get::<_,i64>(1)?,"confirmada":r.get::<_,i64>(2)?,
                "descartados":r.get::<_,i64>(3)?,"errores":r.get::<_,i64>(4)?,"bytes":self.bytes
            })))?;
            *self.salud.muestra.lock().unwrap_or_else(|e| e.into_inner()) = v;
            Ok(())
        })();
        let _ = c.busy_timeout(ESPERA_SQLITE);
        if r.is_err() {
            self.fallo()
        } else {
            self.estado = estado;
            self.latido = Instant::now() + Duration::from_millis(14700);
        }
    }
    pub(in crate::motor::telemetria) fn apagar(&self, c: &Connection) {
        let _ = c.busy_timeout(Duration::ZERO);
        let _ = c.execute(
            "UPDATE tel_estado_v1 SET estado='apagada',muestra_ms=?",
            [ahora_ms()],
        );
    }
}
