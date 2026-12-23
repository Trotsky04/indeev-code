//! Admisión y reserva de trabajadores con confirmación previa.

use super::*;
use sha2::{Digest, Sha256};

pub(in crate::motor) trait RegistroPasantes: Send + Sync {
    fn recuperar(&self) -> Result<Vec<EncargoPasante>, String>;
    fn guardar(&self, encargo: &EncargoPasante, retirar: Option<String>) -> Result<(), String>;
}

impl ColaPasantesFlujo {
    pub(in crate::motor) fn conectar(
        &self,
        diario: Arc<dyn RegistroPasantes>,
    ) -> Result<(), String> {
        let mut registro = self.registro.lock().unwrap_or_else(|e| e.into_inner());
        if registro.is_some() {
            return Ok(());
        }
        self.no_disponible.store(true, Ordering::Release);
        let mut colas = HashMap::new();
        for e in diario.recuperar()? {
            let c: &mut ColaRol = colas
                .entry((e.flujo_id.clone(), e.rol.clone()))
                .or_default();
            if e.estado == "pendiente" {
                c.pendientes.push_back(e);
            } else {
                c.hechos.push_back(e);
                if c.hechos.len() > MAX_HECHOS_POR_ROL {
                    c.hechos.pop_front();
                }
            }
        }
        *self.colas.lock().unwrap_or_else(|e| e.into_inner()) = colas;
        *registro = Some(diario);
        self.no_disponible.store(false, Ordering::Release);
        self.tocar();
        Ok(())
    }

    pub(in crate::motor) fn desconectar(&self) {
        let mut registro = self.registro.lock().unwrap_or_else(|e| e.into_inner());
        self.no_disponible.store(true, Ordering::Release);
        *registro = None;
        self.colas.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.tocar();
    }
}

impl MotorDag {
    fn destino_encargo(
        &self,
        flujo: &str,
        rol: &str,
    ) -> Result<(NodoDag, String, [u8; 32]), String> {
        let d = self.definicion(flujo).ok_or("Flujo sin sincronizar")?;
        let mut candidatos = d.nodos.into_iter().filter(|n| n.rol == rol || n.id == rol);
        let nodo = candidatos
            .next()
            .ok_or("El rol ya no pertenece al flujo")?
            .con_base(&d.cwd);
        if candidatos.next().is_some() {
            return Err("Destino de pasante ambiguo".into());
        }
        let bytes = serde_json::to_vec(&(&d.cwd, &nodo)).map_err(|e| e.to_string())?;
        Ok((nodo, d.cwd, Sha256::digest(bytes).into()))
    }

    pub(in crate::motor) fn reanudar_pendientes(self: &Arc<Self>, rt: &tokio::runtime::Handle) {
        let mut g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
        for ((flujo, rol), c) in g.iter_mut() {
            if !c.worker_vivo && !c.pendientes.is_empty() && c.en_curso.is_none() {
                c.worker_vivo = true;
                rt.spawn(
                    self.clone()
                        .worker_rol(flujo.clone(), rol.clone(), c.generacion.clone()),
                );
            }
        }
    }

    pub(super) fn admitir_encargo(
        self: &Arc<Self>,
        mut e: EncargoPasante,
        duradero: bool,
    ) -> Result<Value, String> {
        let registro = self.cola.registro.lock().unwrap_or_else(|e| e.into_inner());
        let clave = (e.flujo_id.clone(), e.rol.clone());
        if duradero && registro.is_none() {
            return Err("El diario de pasantes no está disponible".into());
        }
        if registro.is_some() {
            e.sello = Some(self.destino_encargo(&e.flujo_id, &e.rol)?.2);
        }
        {
            let g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(op) = e.operacion {
                let existente = g
                    .values()
                    .flat_map(|c| {
                        c.pendientes
                            .iter()
                            .chain(c.en_curso.iter())
                            .chain(c.hechos.iter())
                    })
                    .find(|x| x.operacion == Some(op));
                if let Some(x) = existente {
                    if x.flujo_id != e.flujo_id
                        || x.rol != e.rol
                        || x.mensaje != e.mensaje
                        || x.techo != e.techo
                        || x.sello != e.sello
                    {
                        return Err("CONFLICTO_ID: el encargo, destino o techo no coincide".into());
                    }
                    return Ok(
                        json!({"ok":true,"repetida":true,"encargoId":x.id,"flujoId":x.flujo_id,
                        "rol":x.rol,"estado":x.estado}),
                    );
                }
            }
            if g.get(&clave)
                .is_some_and(|c| c.pendientes.len() >= MAX_PENDIENTES_POR_ROL)
            {
                return Err(format!("La cola del pasante «{}» alcanzó el tope de {MAX_PENDIENTES_POR_ROL} encargos pendientes.", e.rol));
            }
        }
        if let Some(r) = registro.as_ref() {
            r.guardar(&e, None)?;
        }
        let id = e.id.clone();
        let (worker, posicion, pendientes) = {
            let mut g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
            let c = g.entry(clave.clone()).or_default();
            c.pendientes.push_back(e);
            let worker = (!c.worker_vivo).then(|| c.generacion.clone());
            c.worker_vivo = true;
            (
                worker,
                c.pendientes.len() + usize::from(c.en_curso.is_some()),
                c.pendientes.len(),
            )
        };
        drop(registro);
        let (flujo_id, rol) = clave;
        self.cola.tocar();
        self.emitir_cola(&flujo_id, &rol, &id, "encolado");
        if let Some(generacion) = worker {
            tokio::spawn(
                self.clone()
                    .worker_rol(flujo_id.clone(), rol.clone(), generacion),
            );
        }
        Ok(
            json!({ "ok": true, "encargoId": id, "flujoId": flujo_id, "rol": rol, "posicion": posicion, "pendientes": pendientes }),
        )
    }

    pub(super) fn reservar_encargo(
        &self,
        clave: &(String, String),
        generacion: &Arc<()>,
    ) -> Option<(EncargoPasante, NodoDag, String)> {
        let registro = self.cola.registro.lock().unwrap_or_else(|e| e.into_inner());
        let mut e = {
            let mut g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
            let c = g.get_mut(clave)?;
            if !Arc::ptr_eq(&c.generacion, generacion) {
                return None;
            }
            let Some(e) = c.pendientes.front() else {
                c.worker_vivo = false;
                return None;
            };
            e.clone()
        };
        let reserva = (|| -> Result<_, String> {
            e.estado = "en_curso".into();
            e.inicio_ms = Some(ahora_ms());
            if let Some(r) = registro.as_ref() {
                let (nodo, cwd, sello) = self.destino_encargo(&clave.0, &clave.1)?;
                if e.sello != Some(sello) {
                    return Err("Cambió el proyecto o la definición del pasante. Se conserva el encargo sin enviarlo.".into());
                }
                r.guardar(&e, None)?;
                Ok((nodo, cwd))
            } else {
                Ok((self.nodo_para_rol(&clave.0, &clave.1), String::new()))
            }
        })();
        let mut g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.get_mut(clave)?;
        match reserva {
            Ok((nodo, cwd)) => {
                c.error_cola = None;
                c.pendientes.pop_front();
                c.en_curso = Some(e.clone());
                Some((e, nodo, cwd))
            }
            Err(err) => {
                c.worker_vivo = false;
                c.error_cola = Some(err);
                None
            }
        }
    }

    pub(super) fn finalizar_encargo(
        &self,
        clave: &(String, String),
        mut hecho: EncargoPasante,
    ) -> Option<String> {
        let registro = self.cola.registro.lock().unwrap_or_else(|e| e.into_inner());
        let retirar = {
            let g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
            let c = g.get(clave)?;
            if c.en_curso.as_ref()?.id != hecho.id {
                return None;
            }
            (c.hechos.len() >= MAX_HECHOS_POR_ROL).then(|| c.hechos[0].id.clone())
        };
        if let Some(r) = registro.as_ref() {
            if r.guardar(&hecho, retirar).is_err() {
                hecho.estado = "incierto".into();
                hecho.error = Some(
                    "No se pudo confirmar el resultado en el diario. Verifica antes de repetir."
                        .into(),
                );
            }
        }
        let estado = hecho.estado.clone();
        let mut g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.get_mut(clave)?;
        c.en_curso = None;
        c.hechos.push_back(hecho);
        if c.hechos.len() > MAX_HECHOS_POR_ROL {
            c.hechos.pop_front();
        }
        Some(estado)
    }
}
