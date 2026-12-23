//! Bandeja cifrada de salida y registro de recepción.

#![forbid(unsafe_code)]

use super::diario::Diario;
use super::*;
use crate::motor::auth::MotorAuth;

pub(crate) struct SalidaApp {
    auth: Arc<MotorAuth>,
    run: PathBuf,
    diario: Mutex<CacheBandeja>,
    apertura: Mutex<()>,
}

#[derive(Default)]
struct CacheBandeja {
    abierto: Option<(Diario, u64)>,
    generacion: u64,
}

impl SalidaApp {
    pub(crate) fn nueva(auth: Arc<MotorAuth>) -> Self {
        Self {
            auth,
            run: sistema::soporte().join("run"),
            diario: Mutex::new(CacheBandeja::default()),
            apertura: Mutex::new(()),
        }
    }

    fn abierto(&self) -> Result<Diario, String> {
        self.preparar(None)
    }

    fn preparar(&self, epoca: Option<u64>) -> Result<Diario, String> {
        let marca = self.run.join("hermetico.pendiente");
        if marca.try_exists().map_err(|e| e.to_string())? {
            self.olvida_claves();
            return Err("DAEMON_HERMETIC_LOCK".into());
        }
        let _apertura = mutex(&self.apertura);
        let (actual, generacion) = {
            let cache = mutex(&self.diario);
            (cache.abierto.clone(), cache.generacion)
        };
        if marca.try_exists().map_err(|e| e.to_string())? {
            return Err("DAEMON_HERMETIC_LOCK".into());
        }
        if let Some((d, vigente)) = &actual {
            if epoca.is_none_or(|e| e == *vigente) && self.run.join("salida-app.sal").is_file() {
                return Ok(d.clone());
            }
        }
        let dek = self.auth.dek_copia().ok_or("DAEMON_LOCKED")?;
        carpeta_run_privada(self.run.parent().ok_or("Falta soporte")?)?;
        let d = match actual {
            Some((d, _)) => d,
            None => Diario::abrir(&self.run, true)?,
        };
        let vigente = d.escribir(move |w| {
            if let Some(e) = epoca {
                w.epoca_salida(e)?;
            }
            w.desbloquear(&dek)
        })?;
        let pendiente = marca.try_exists().unwrap_or(true);
        let mut cache = mutex(&self.diario);
        if pendiente || cache.generacion != generacion {
            drop(cache);
            d.soltar_llaves();
            return Err("DAEMON_HERMETIC_LOCK".into());
        }
        cache.abierto = Some((d.clone(), vigente));
        Ok(d)
    }

    pub(crate) fn olvida_claves(&self) {
        let anterior = {
            let mut cache = mutex(&self.diario);
            cache.generacion = cache.generacion.wrapping_add(1);
            cache.abierto.take()
        };
        if let Some((d, _)) = anterior {
            d.soltar_llaves();
        }
    }

    pub(crate) async fn registrar(&self, epoca: u64) -> Result<String, String> {
        if self.auth.esta_bloqueada() {
            return Err("DAEMON_LOCKED".into());
        }
        self.preparar(Some(epoca))?.instancia()
    }

    pub(crate) async fn recibir(&self, id: &str) -> Result<Option<String>, String> {
        let d = self.abierto()?;
        let id = id.to_owned();
        d.anotar(move |w| {
            w.transaccion(|t| {
                let fase = t.fase_receptor(&id)?;
                if fase.is_none() {
                    t.recibir(&id)?;
                }
                Ok(fase)
            })
            .map(|(fase, _)| fase)
        })
        .await
    }

    pub(crate) async fn confirmar(&self, id: &str, ok: bool) -> Result<(), String> {
        let d = self.abierto()?;
        let id = id.to_owned();
        d.anotar(move |w| w.transaccion(|t| t.confirmar_receptor(&id, ok)).map(|_| ()))
            .await
    }

    pub(crate) fn estado(&self, o: &Value) -> Result<Value, String> {
        let d = self.abierto()?;
        d.leer_carga(|t| {
            t.estado_receptor(
                o["ordenId"].as_str().ok_or("Falta ordenId")?,
                o["instanciaEsperada"].as_str().unwrap_or(""),
                o["emitidaEn"].as_u64().unwrap_or(0),
            )
        })
    }

    pub(super) fn encolar(&self, evento: Value) -> Result<(), String> {
        if evento["eventoId"].as_str().is_none() {
            return Err("Falta eventoId".into());
        }
        let d = self.abierto()?;
        d.escribir_lote(move |w| {
            w.transaccion(|t| t.encolar_salida(evento["eventoId"].as_str().unwrap(), &evento))
                .map(|_| ())
        })
    }

    pub(super) fn reenviar(&self, socket: &Path, denegar: &dyn Fn(String, String)) -> bool {
        if !self.run.join("salida-app.sal").exists() {
            return true;
        }
        let Ok(d) = self.abierto() else {
            return false;
        };
        loop {
            let Ok(pendientes) = d.leer_carga(|t| t.leer_salida()) else {
                return false;
            };
            if pendientes.is_empty() {
                return true;
            }
            for (id, ev) in pendientes {
                if !ev.is_null() && !EventosMotorGui::entregar_evento(socket, &ev) {
                    let lleno = enviar_comando_privilegiado(socket, &ev)
                        .is_ok_and(|r| r["error"] == "DIARIO_LLENO");
                    if !lleno {
                        return false;
                    }
                    if ev["ev"]["tipo"] == "permiso" {
                        if let (Some(h), Some(r)) =
                            (ev["hilo"].as_str(), ev["ev"]["request_id"].as_str())
                        {
                            denegar(h.into(), r.into());
                        }
                    }
                }
                if d.escribir_lote(move |w| w.transaccion(|t| t.retirar_salida(&id)).map(|_| ()))
                    .is_err()
                {
                    return false;
                }
            }
        }
    }
}
