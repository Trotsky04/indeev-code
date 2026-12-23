//! Sesiones de Codex alojadas en el daemon.

#![forbid(unsafe_code)]

use super::*;
use super::arranque::{variables_forja, FORJAS_GEN, FORJAS_HILO, FORJAS_LLAVE};
use super::modelo_mcp::{ActorModelo, SolicitudModelo, TurnoModelo};
use crate::motor::{codex::Codex, contenido::Imagen, validar_modelo_proveedor};
use tokio::sync::watch;

pub(super) struct CodicesAlojados {
    codex: Arc<Codex>,
    hilos: Mutex<HashMap<String, Arc<HiloCodex>>>,
    orden: tokio::sync::Mutex<()>,
    epoca: AtomicU64,
    vigilancia: ConfigWatchdog,
}

#[derive(Deserialize)]
#[serde(default)]
struct ArranqueCodex {
    cwd: String,
    reanudar: Option<String>,
    bifurcar: bool,
    modelo: Option<String>,
    modo: String,
    instrucciones: Option<String>,
    add_dirs: Vec<String>,
}
impl Default for ArranqueCodex {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            reanudar: None,
            bifurcar: false,
            modelo: None,
            modo: "default".into(),
            instrucciones: None,
            add_dirs: Vec::new(),
        }
    }
}

struct HiloCodex {
    gen: u64,
    conv: Mutex<String>,
    thread: Mutex<Option<String>>,
    opciones: ArranqueCodex,
    spec: Mutex<Value>,
    modelo_turno_confirmado: Mutex<Option<ModeloTurnoConfirmado>>,
    preparacion: Option<String>,
    forjas: Mutex<Option<ForjasCodex>>,
    nucleo: std::sync::Weak<NucleoDaemon>,
    runtime: tokio::runtime::Handle,
}

#[derive(Clone)]
struct ModeloTurnoConfirmado {
    turno: String,
    modelo: Option<String>,
    esfuerzo: Option<String>,
}

struct ForjasCodex {
    llave: Zeroizing<String>,
    env: Zeroizing<Vec<(String, String)>>,
    pid: u32,
    inicio: u64,
}

struct ReservaCodex<'a> {
    nucleo: &'a NucleoDaemon,
    hilo: &'a str,
    sesion: &'a HiloCodex,
    confirmada: bool,
}

impl Drop for ReservaCodex<'_> {
    fn drop(&mut self) {
        if !self.confirmada {
            self.nucleo.retirar_codex(self.hilo, self.sesion, false);
        }
    }
}

fn error(e: impl Into<String>) -> Value {
    json!({"ok":false,"error":e.into()})
}

impl CodicesAlojados {
    pub(super) fn nuevo(vigilancia: ConfigWatchdog) -> Self {
        Self {
            codex: Arc::new(Codex::alojado()),
            hilos: Mutex::default(),
            orden: tokio::sync::Mutex::const_new(()),
            epoca: AtomicU64::new(0),
            vigilancia,
        }
    }

    fn hilo(&self, hilo: &str) -> Option<Arc<HiloCodex>> {
        mutex(&self.hilos).get(hilo).cloned()
    }

    pub(super) fn gen(&self, hilo: &str) -> Option<u64> {
        self.hilo(hilo).map(|s| s.gen)
    }

    pub(super) fn hilos(&self) -> Vec<Value> {
        mutex(&self.hilos)
            .iter()
            .filter(|(_, s)| mutex(&s.thread).is_some())
            .map(|(hilo, s)| json!({"hiloId":hilo,"gen":s.gen,"proveedor":"codex"}))
            .collect()
    }

    #[cfg(test)]
    pub(super) fn fijar_binario(&self, req: &Value) -> Value {
        let Some(ruta) = req["ruta"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
        else {
            return error("Se requiere un binario de prueba");
        };
        self.codex.fijar_binario(ruta);
        json!({"ok":true})
    }
}

impl NucleoDaemon {
    pub(super) fn turno_modelo_codex_vigente(&self, actor: &ActorModelo, turno: &TurnoModelo) -> bool {
        turno.instancia == self.instancia_proceso
            && self.codex_alojado.gen(&actor.hilo) == Some(turno.gen)
            && self.codex_alojado.codex.servidor_vivo()
            && mutex(&self.estado).sesiones.get(&actor.hilo).is_some_and(|s| {
                s.alojada && s.meta.proveedor == "codex" && s.gen == Some(turno.gen)
                    && s.chat_id.as_deref() == Some(actor.chat.as_str())
                    && s.conv_espacio == actor.conv && s.sesion_motor == turno.sesion
                    && s.turno.compactando_desde.is_none() && s.turno.compactacion_manual.is_none()
                    && s.turno.pregunta.as_ref().is_some_and(|p| {
                        p.turno_id == turno.turno && p.conv_id == actor.conv
                    })
            })
    }

    pub(super) async fn admitir_modelo_codex(
        self: &Arc<Self>,
        actor: ActorModelo,
        solicitud: SolicitudModelo,
        token: Zeroizing<String>,
    ) -> Result<Value, String> {
        let alojamiento = &self.codex_alojado;
        let (s, turno, modelo_actual, epoca) = {
            let _orden = alojamiento.orden.lock().await;
            let _identidad = mutex(&self.identidades_io);
            if self.actor_modelo_mcp(&token)? != actor {
                return Err("El chat autenticado cambió".into());
            }
            let s = alojamiento.hilo(&actor.hilo).ok_or("El chat no tiene un motor Codex alojado")?;
            let modelo = mutex(&s.modelo_turno_confirmado).clone()
                .ok_or("El chat no tiene un turno Codex confirmado")?;
            let turno = TurnoModelo {
                turno: modelo.turno.clone(),
                gen: s.gen,
                sesion: mutex(&s.thread).clone().filter(|id| !id.is_empty())
                    .ok_or("Codex no confirmó la sesión del chat")?,
                instancia: self.instancia_proceso.clone(),
            };
            if !self.turno_modelo_codex_vigente(&actor, &turno) {
                return Err("El turno Codex confirmado cambió".into());
            }
            (s, turno, modelo, alojamiento.epoca.load(Ordering::Acquire))
        };

        let catalogo = alojamiento.codex.catalogo_modelos(&self.emisor_codex()).await
            .map_err(|_| "No se pudo verificar el catálogo Codex alojado");
        let n = self.clone();

        tokio::spawn(async move {
            let _orden = n.codex_alojado.orden.lock().await;
            let nucleo = n.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(acuse) = nucleo.modelo_mcp_durable(&token, &actor, &solicitud, None)? {
                    return Ok(acuse);
                }
                if nucleo.codex_alojado.epoca.load(Ordering::Acquire) != epoca
                    || !nucleo.codex_alojado.hilo(&actor.hilo).is_some_and(|actual| Arc::ptr_eq(&s, &actual))
                    || !nucleo.turno_modelo_codex_vigente(&actor, &turno)
                {
                    return Err("El motor o el turno Codex cambió durante la consulta del catálogo".into());
                }
                let spec = modelo_en_catalogo(&catalogo?, &solicitud, &modelo_actual)?;
                nucleo.modelo_mcp_durable(&token, &actor, &solicitud, Some((turno, spec)))?
                    .ok_or_else(|| "No se confirmó el alta del modelo".into())
            }).await.map_err(|_| "No se confirmó el alta del modelo")?
        }).await.map_err(|_| "No se confirmó el alta del modelo")?
    }

    pub(super) fn gen_alojado(&self, hilo: &str) -> Option<u64> {
        self.claude_alojado
            .gen(hilo)
            .or_else(|| self.codex_alojado.gen(hilo))
            .or_else(|| self.acp_alojado.gen(hilo))
    }

    pub(super) fn registros_motores_alojados(&self) -> Vec<Value> {
        let mut motores = self.claude_alojado.hilos();
        for m in &mut motores {
            m["proveedor"] = json!("claude");
        }
        motores.extend(self.codex_alojado.hilos());
        motores.extend(self.acp_alojado.hilos());
        motores
    }

    pub(super) fn motores_alojados(&self) -> Vec<Value> {
        let mut motores = self.registros_motores_alojados();
        Self::anotar_identidad_motores(&mut motores, &mutex(&self.estado));
        motores
    }

    pub(super) fn anotar_identidad_motores(motores: &mut Vec<Value>, estado: &super::EstadoDaemon) {
        motores.retain_mut(|motor| {
            let Some(sesion) = motor["hiloId"].as_str().and_then(|h| estado.sesiones.get(h))
                .filter(|c| c.gen == motor["gen"].as_u64()) else { return false; };
            motor["convId"] = json!(sesion.conv_id());
            motor["sesionMotor"] = json!(sesion.sesion_motor);
            if let Some(id) = &sesion.chat_id {
                motor["chatId"] = json!(id);
            }
            true
        });
    }

    pub(super) async fn accion_motor(self: &Arc<Self>, accion: &str, mut req: Value) -> Value {
        if !self.daemon_propietario {
            if accion == "motor_enviar" && !req["vinculo"].is_null() {
                return error("VINCULO_CAMBIADO: no hay un motor alojado");
            }
            return error("DAEMON_NO_PROPIETARIO");
        }
        if self.esta_bloqueado() {
            return error("DAEMON_LOCKED");
        }
        if self.es_hilo_dag(req["hiloId"].as_str().unwrap_or("")) {
            return error("El hilo pertenece a una corrida DAG");
        }
        let destino = if accion == "motor_enviar" && !req["vinculo"].is_null() {
            let gen = match self.verificar_vinculo_motor(&req) {
                Ok(Some(gen)) => gen,
                Ok(None) => unreachable!("vínculo presente"),
                Err(e) => return error(e),
            };
            if !req["gen"].is_null() && req["gen"].as_u64() != Some(gen) {
                return error("VINCULO_CAMBIADO: la generación del envío no coincide con el vínculo");
            }
            req["gen"] = json!(gen);
            Some(json!({"hiloId":req["hiloId"], "vinculo":req["vinculo"]}))
        } else {
            None
        };
        let resultado = self.accion_motor_interna(accion, req).await;
        if resultado["ok"] != true {
            if let Some(destino) = destino {
                if let Err(e) = self.verificar_vinculo_motor(&destino) {
                    return error(e);
                }
            }
        }
        resultado
    }

    pub(super) async fn accion_motor_interna(self: &Arc<Self>, accion: &str, req: Value) -> Value {
        let hilo = req["hiloId"].as_str().unwrap_or("");
        if accion == "motor_iniciar" {
            let proveedor = req["proveedor"].as_str().unwrap_or("");
            if let Err(e) = validar_modelo_proveedor(
                proveedor,
                req["arranque"]["modelo"].as_str().unwrap_or(""),
            ) {
                return error(e);
            }
            if proveedor == "codex" {
                return self.iniciar_codex(&req).await.unwrap_or_else(error);
            }
            if proveedor == "gemini" || proveedor.starts_with("acp:") {
                return self.iniciar_acp_alojado(&req, proveedor).await;
            }
        } else if accion != "motor_detener" && self.codex_alojado.gen(hilo).is_some() {
            return self
                .accion_codex(accion, &req, hilo)
                .await
                .unwrap_or_else(error);
        }
        if accion != "motor_detener" && self.acp_alojado.gen(hilo).is_some() {
            return self.accion_acp_alojado(accion, &req, hilo).await;
        }
        self.accion_claude(accion, req).await
    }

    pub(super) async fn listar_chats_codex(self: &Arc<Self>) -> Result<Vec<Value>, String> {
        struct CatalogoTemporal<'a>(&'a Arc<Codex>);
        impl Drop for CatalogoTemporal<'_> {
            fn drop(&mut self) {
                self.0.cerrar_alojado();
            }
        }

        let alojamiento = &self.codex_alojado;
        let _orden = alojamiento.orden.lock().await;
        let temporal = {
            let _boveda = mutex(&self.tareas.ciclo_boveda);
            if self.esta_bloqueado() {
                return Err("DAEMON_LOCKED".into());
            }
            mutex(&alojamiento.hilos).is_empty().then(|| {
                alojamiento.codex.habilitar_alojado();
                CatalogoTemporal(&alojamiento.codex)
            })
        };
        let emisor = self.emisor_codex();
        if temporal.is_some() {
            alojamiento.codex.servidor_alojado(&emisor, true).await?;
        }
        alojamiento.codex.listar(&emisor).await
    }

    fn emisor_codex(self: &Arc<Self>) -> EmisorEventos {
        let n = Arc::downgrade(self);
        EmisorEventos::desde_fn(move |tipo, mut p| {
            let Some(n) = n.upgrade() else { return };
            if tipo == "hilo" {
                let Some(hilo) = p["hilo"].as_str() else {
                    return;
                };
                let Some(gen) = n.codex_alojado.gen(hilo) else {
                    return;
                };

                if p["ev"]["tipo"] == "terminado" {
                    return;
                }
                p["gen"] = json!(gen);
                p["alojado"] = json!(true);
            }
            n.emisor().emitir_valor(tipo, p);
        })
    }

    async fn iniciar_codex(self: &Arc<Self>, req: &Value) -> Result<Value, String> {
        let hilo = req["hiloId"]
            .as_str()
            .filter(|h| !h.trim().is_empty())
            .ok_or("Falta hiloId")?;
        let gen = req["gen"]
            .as_u64()
            .filter(|g| *g > 0)
            .ok_or("Falta generación")?;
        let meta = self.meta_hilo(hilo).ok_or("Hilo no registrado")?;
        if meta.es_sala {
            return Err("MOTOR_NO_ALOJADO".into());
        }
        let opciones: ArranqueCodex =
            serde_json::from_value(req["arranque"].clone()).map_err(|e| e.to_string())?;
        let s = Arc::new(HiloCodex {
            gen,
            conv: Mutex::new(meta.conv_id.clone()),
            thread: Mutex::default(),
            opciones,
            spec: Mutex::new(Value::Null),
            modelo_turno_confirmado: Mutex::new(None),
            preparacion: req["preparacionId"].as_str().map(str::to_owned),
            forjas: Mutex::default(),
            nucleo: Arc::downgrade(self),
            runtime: tokio::runtime::Handle::current(),
        });
        let alojamiento = &self.codex_alojado;
        let _orden = alojamiento.orden.lock().await;
        let primero = {
            let _boveda = mutex(&self.tareas.ciclo_boveda);
            if !self.motor_puede_trabajar(hilo) {
                return Err("DAEMON_LOCKED".into());
            }
            if alojamiento.gen(hilo).is_some() {
                return Err("Este hilo ya tiene una sesión activa".into());
            }
            let primero = mutex(&alojamiento.hilos).is_empty();
            if !primero && !alojamiento.codex.servidor_vivo() {
                return Err("El servidor de Codex se está recuperando".into());
            }
            self.reservar_arranque_alojado(hilo, "codex", gen, &s.opciones.cwd,
                meta.conv_id, req.get("chatId"))?;
            mutex(&alojamiento.hilos).insert(hilo.to_owned(), s.clone());
            if primero {
                alojamiento.codex.habilitar_alojado();
            }
            primero
        };
        let mut reserva = ReservaCodex {
            nucleo: self,
            hilo,
            sesion: &s,
            confirmada: false,
        };
        let emisor = self.emisor_codex();
        let modo = self.modo_alojado(hilo, &mutex(&s.conv), &s.opciones.modo)?;
        self.registrar_token_codex(hilo, &s)?;
        let (pid, viva) = alojamiento.codex.servidor_alojado(&emisor, primero).await?;
        self.abrir_thread_codex(hilo, &s, &emisor, pid, modo, false)
            .await?;
        let _boveda = mutex(&self.tareas.ciclo_boveda);
        if self.gen_alojado(hilo) != Some(gen) {
            return Err("DAEMON_LOCKED".into());
        }
        if primero {
            self.registrar_proceso("codex:compartido", pid, "Codex alojado");
            let epoca = alojamiento.epoca.load(Ordering::Acquire);
            tokio::spawn(Self::vigilar_codex(Arc::downgrade(self), epoca, viva));
        }
        reserva.confirmada = true;
        Ok(json!({"ok":true,"pid":pid,"gen":gen}))
    }

    fn registrar_token_codex(&self, hilo: &str, s: &HiloCodex) -> Result<(), String> {
        if let Some(id) = &s.preparacion {
            let (_, env) = self.configuracion_motor_alojado(hilo, s.gen, id)?;
            if let Some((_, token)) = env.iter().find(|(k, _)| k == "GESTOR_HILO_TOKEN") {
                let mut req = json!({"reemplazar":false,"tokens":[{"hiloId":hilo,"token":token}]});
                let r = self.registrar_tokens_hilo(&req, Some(std::process::id()));
                if let Some(Value::String(mut token)) = req["tokens"][0]
                    .as_object_mut()
                    .and_then(|m| m.remove("token"))
                {
                    token.zeroize();
                }
                r?;
            }
        }
        Ok(())
    }

    async fn abrir_thread_codex(
        &self,
        hilo: &str,
        s: &HiloCodex,
        emisor: &EmisorEventos,
        pid: u32,
        modo: String,
        recuperar: bool,
    ) -> Result<(), String> {
        let o = &s.opciones;
        let reanudar = if recuperar {
            mutex(&s.thread).clone()
        } else {
            o.reanudar.clone()
        };
        let bifurcar = !recuperar && o.bifurcar;

        if !bifurcar && reanudar.as_ref().is_some_and(|id| {
            mutex(&self.codex_alojado.hilos).iter().any(|(h, otro)| {
                h != hilo && mutex(&otro.thread).as_ref() == Some(id)
            })
        }) {
            return Err("El thread de Codex ya pertenece a otro hilo alojado".into());
        }
        let mut forjas = None;
        let mut entorno_shell = None;
        let mcp = if let Some(id) = &s.preparacion {
            let (ruta, mut env) = self.configuracion_motor_alojado(hilo, s.gen, id)?;
            let mcp = self.configuracion_mcp_codex(&ruta, id, hilo, s.gen)?;
            let habilitadas: Vec<_> = ["gh", "glab"].into_iter().filter(|f| {
                env.iter().any(|(k, v)| !v.is_empty() && variables_forja(f).contains(&k.as_str()))
            }).collect();
            if !habilitadas.is_empty() {
                env.retain_mut(|(k, v)| {
                    let es_forja = habilitadas.iter().any(|f| variables_forja(f).contains(&k.as_str()));
                    if !es_forja { v.zeroize(); }
                    es_forja
                });
                let dir = self.lanzadores_forjas_codex(&ruta, &habilitadas)?;
                let path = sistema::entorno().get("PATH").map_or("", String::as_str);
                let path = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(path)))
                    .map_err(|_| "PATH inválido para las forjas de Codex")?;
                let llave = Zeroizing::new(token_nuevo_hex());
                entorno_shell = Some(json!({
                    "PATH":path.to_str().ok_or("PATH no válido")?,
                    (FORJAS_LLAVE):&*llave,(FORJAS_HILO):hilo,(FORJAS_GEN):s.gen.to_string()
                }));
                let inicio = ffi::inicio_proceso(pid).ok_or("El CLI no está vivo")?;
                forjas = Some(ForjasCodex { llave, env, pid, inicio });
            }
            mcp
        } else {
            None
        };
        let codex = &self.codex_alojado.codex;
        codex
            .iniciar(
                emisor,
                hilo.into(),
                o.cwd.clone(),
                reanudar,
                bifurcar,
                o.modelo.clone(),
                modo,
                o.instrucciones.clone(),
                mcp,
                o.add_dirs.clone(),
                None,
                entorno_shell,
            )
            .await?;
        let thread = codex
            .thread_alojado(hilo)
            .ok_or("Codex se cerró al abrir el hilo")?;
        {
            let g = mutex(&self.codex_alojado.hilos);
            if !g
                .get(hilo)
                .is_some_and(|actual| std::ptr::eq(actual.as_ref(), s))
            {
                return Err("El hilo se cerró".into());
            }
            *mutex(&s.thread) = Some(thread.clone());
            *mutex(&s.forjas) = forjas;
        }
        if let Some(cont) = mutex(&self.estado)
            .sesiones
            .get_mut(hilo)
            .filter(|c| c.gen == Some(s.gen))
        {
            cont.meta.pid_hijo = Some(pid);
            cont.sesion_motor = thread;
        }
        self.observar_alta(hilo,s.gen,pid);
        Ok(())
    }

    pub(super) fn canjear_forja_codex(&self, req: &Value, pid: Option<u32>) -> Value {
        if !self.daemon_propietario || self.esta_bloqueado() {
            return error("La forja requiere el daemon propietario desbloqueado");
        }
        let autorizado = || {
            let pid = pid?;
            let hilo = req["hiloId"].as_str()?;
            let s = self.codex_alojado.hilo(hilo)?;
            let thread = req["threadId"].as_str()?;
            if req["gen"].as_u64() != Some(s.gen) || mutex(&s.thread).as_deref() != Some(thread) {
                return None;
            }
            let dueño = mutex(&self.propietarios_hilo).get(hilo).cloned()?;
            if dueño.motor != "codex" || dueño.generacion != s.gen || dueño.pid != std::process::id() {
                return None;
            }
            let aux = mutex(&s.forjas);
            let forjas = aux.as_ref()?;
            let llave = req["llave"].as_str()?;
            if !crate::motor::flujos_v2::ct_eq(llave.as_bytes(), forjas.llave.as_bytes())
                || !ffi::pertenece_al_proceso(pid, forjas.pid, forjas.inicio)
                || self.esta_bloqueado()
            {
                return None;
            }
            let variables = variables_forja(req["forja"].as_str()?);
            let env: serde_json::Map<_, _> = forjas.env.iter()
                .filter(|(k, _)| variables.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            (!env.is_empty()).then(|| json!({"ok":true,"env":env}))
        };
        autorizado().unwrap_or_else(|| error("El ejecutor no tiene autorización de forja"))
    }

    fn retirar_codex(&self, hilo: &str, s: &HiloCodex, emitir: bool) {
        mutex(&s.forjas).take();
        let quitar = {
            let mut hilos = mutex(&self.codex_alojado.hilos);
            if !hilos
                .get(hilo)
                .is_some_and(|actual| std::ptr::eq(actual.as_ref(), s))
            {
                return;
            }
            hilos.remove(hilo);
            if hilos.is_empty() {
                self.codex_alojado.epoca.fetch_add(1, Ordering::AcqRel);
                self.codex_alojado.codex.cerrar_alojado();
                true
            } else {
                false
            }
        };
        if quitar {
            self.quitar_proceso("codex:compartido");
        }
        self.liberar_hilo(
            hilo,
            Some(s.gen),
            Some(u64::from(std::process::id())),
            false,
            None,
        );
        if emitir {
            self.publicar_evento_motor_con_origen(
                hilo,
                s.gen,
                &token_nuevo_hex(),
                &json!({"tipo":"terminado"}),
                true,
            );
        } else if let Some(cont) = mutex(&self.estado)
            .sesiones
            .get_mut(hilo)
            .filter(|c| c.gen == Some(s.gen))
        {
            cont.meta.pid_hijo = None;
            cont.meta.estado = "terminado".into();
        }
    }

    pub(super) fn cerrar_codices_alojados(&self) {
        let hilos = {
            let mut hilos = mutex(&self.codex_alojado.hilos);
            self.codex_alojado.epoca.fetch_add(1, Ordering::AcqRel);
            self.codex_alojado.codex.cerrar_alojado();
            std::mem::take(&mut *hilos)
        };
        self.quitar_proceso("codex:compartido");
        for (hilo, s) in hilos {
            self.liberar_hilo(
                &hilo,
                Some(s.gen),
                Some(u64::from(std::process::id())),
                false,
                None,
            );
            if let Some(cont) = mutex(&self.estado)
                .sesiones
                .get_mut(&hilo)
                .filter(|c| c.gen == Some(s.gen))
            {
                cont.meta.pid_hijo = None;
                cont.turno = TurnoMotor::default();
            }
        }
    }

    pub(super) fn conversacion_codex(&self, hilo: &str, anterior: &str, nueva: Option<&str>) {
        let Some(s) = self.codex_alojado.hilo(hilo) else {
            return;
        };
        let mut conv = mutex(&s.conv);
        if *conv != anterior {
            return;
        }
        if anterior.is_empty() {
            if let Some(nueva) = nueva {
                *conv = nueva.into();
                return;
            }
        }
        drop(conv);
        let (n, h, sesion) = (s.nucleo.clone(), hilo.to_owned(), s.clone());
        s.runtime.spawn(async move {
            let Some(n) = n.upgrade() else { return };
            let _orden = n.codex_alojado.orden.lock().await;
            if n.codex_alojado
                .hilo(&h)
                .is_some_and(|s| Arc::ptr_eq(&s, &sesion))
            {
                let _ = n.cerrar_hilo_codex(&h, &sesion).await;
            }
        });
    }

    async fn vigilar_codex(
        nucleo: std::sync::Weak<Self>,
        epoca: u64,
        mut viva: watch::Receiver<bool>,
    ) {
        let mut intento = 0;
        let mut inicio = Instant::now();
        while viva.wait_for(|v| !*v).await.is_ok() {
            let Some(n) = nucleo.upgrade() else { return };
            if inicio.elapsed() >= n.codex_alojado.vigilancia.ventana_estable {
                intento = 0;
            }
            let Some((nueva, num)) = n.recuperar_codex(epoca, intento).await else {
                return;
            };
            viva = nueva;
            intento = num;
            inicio = Instant::now();
        }
    }

    async fn recuperar_codex(
        self: &Arc<Self>,
        epoca: u64,
        anterior: u32,
    ) -> Option<(watch::Receiver<bool>, u32)> {
        let a = &self.codex_alojado;
        let vigente =
            || a.epoca.load(Ordering::Acquire) == epoca && self.puede_relanzar_motor_alojado();
        {
            let _orden = a.orden.lock().await;
            if !vigente() {
                return None;
            }
            self.quitar_proceso("codex:compartido");
            let hilos = mutex(&a.hilos).clone();
            for (hilo, s) in &hilos {
                if let Some(cont) = mutex(&self.estado)
                    .sesiones
                    .get_mut(hilo)
                    .filter(|c| c.gen == Some(s.gen))
                {
                    cont.meta.pid_hijo = None;
                }
                if self.turno_codex_abierto(hilo, s.gen) || self.compactacion_codex(hilo, s.gen).is_some() {
                    self.publicar_evento_motor_con_origen(
                        hilo,
                        s.gen,
                        &token_nuevo_hex(),
                        &json!({"tipo":"turno","ok":false}),
                        true,
                    );
                } else {
                    self.cancelar_permisos_del_turno(hilo, s.gen);
                }
            }
        }
        let emisor = self.emisor_codex();
        let max = a.vigilancia.max_reintentos.min(3);
        for intento in (anterior + 1)..=max {
            if !vigente() {
                return None;
            }
            let espera = backoff_ms(&a.vigilancia, intento);
            for hilo in mutex(&a.hilos).keys() {
                self.aviso_codex(hilo, "relanzando", intento, espera);
            }
            tokio::time::sleep(Duration::from_millis(espera)).await;
            let _orden = a.orden.lock().await;
            if !vigente() {
                return None;
            }
            let Ok((pid, viva)) = a.codex.servidor_alojado(&emisor, true).await else {
                continue;
            };
            let hilos = mutex(&a.hilos).clone();
            let mut fallidos = Vec::new();
            for (hilo, s) in hilos {
                if !vigente() {
                    return None;
                }
                let modo = self.modo_alojado(&hilo, &mutex(&s.conv), &s.opciones.modo);
                let r = match modo {
                    Ok(modo) => {
                        self.abrir_thread_codex(&hilo, &s, &emisor, pid, modo, true)
                            .await
                    }
                    Err(e) => Err(e),
                };
                if r.is_err() {
                    fallidos.push((hilo, s));
                }
            }
            let _boveda = mutex(&self.tareas.ciclo_boveda);
            if !vigente() {
                return None;
            }
            if !*viva.borrow() {
                continue;
            }
            for (hilo, s) in fallidos {
                self.aviso_codex(&hilo, "fallido_reanudar", intento, 0);
                self.retirar_codex(&hilo, &s, true);
            }
            if !vigente() {
                return None;
            }
            self.registrar_proceso("codex:compartido", pid, "Codex alojado");
            for hilo in mutex(&a.hilos).keys() {
                self.aviso_codex(hilo, "recuperado", intento, 0);
            }
            return Some((viva, intento));
        }
        let _orden = a.orden.lock().await;
        if vigente() {
            let hilos = mutex(&a.hilos).clone();
            for (hilo, s) in hilos {
                self.aviso_codex(&hilo, "agotado", max, 0);
                self.retirar_codex(&hilo, &s, true);
            }
        }
        None
    }

    fn aviso_codex(&self, hilo: &str, evento: &str, intento: u32, espera: u64) {
        self.publicar_aviso_motor(hilo, json!({
            "sesionId":hilo,"proveedor":"codex","evento":evento,"intento":intento,"backoffMs":espera,"ts":ahora_ms(),
        }));
    }
}

impl NucleoDaemon {
    fn verificar_codex(&self, hilo: &str, s: &HiloCodex) -> Result<String, String> {
        if !self.motor_puede_trabajar(hilo) {
            return Err("DAEMON_LOCKED".into());
        }
        if self.codex_alojado.gen(hilo) != Some(s.gen) || !self.codex_alojado.codex.activo(hilo) {
            return Err("Codex no tiene un proceso listo".into());
        }
        let conv = mutex(&s.conv).clone();
        self.modo_alojado(hilo, &conv, &s.opciones.modo)?;
        Ok(conv)
    }

    async fn accion_codex(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        hilo: &str,
    ) -> Result<Value, String> {
        if accion == "motor_enviar" && req["encolar"] == true {
            return Ok(self.fila_encolar_desde_motor(hilo, req).await);
        }
        let _orden = self.codex_alojado.orden.lock().await;
        let Some(s) = self.codex_alojado.hilo(hilo) else {
            return if accion == "motor_cerrar" {
                Ok(json!({"ok":true}))
            } else {
                Err("MOTOR_NO_ALOJADO".into())
            };
        };
        match accion {
            "motor_cerrar" => {
                self.cerrar_hilo_codex(hilo, &s).await?;
            }
            "motor_turno_actual" => {
                let estado = mutex(&self.estado);
                let pregunta = estado
                    .sesiones
                    .get(hilo)
                    .filter(|c| c.gen == Some(s.gen))
                    .and_then(|c| c.turno.pregunta.as_ref());
                return Ok(
                    json!({"ok":true,"turno":pregunta.map(|p| json!({"turnoId":p.turno_id,"convId":p.conv_id}))}),
                );
            }
            "motor_enviar" => {
                self.verificar_vinculo_motor(req)?;
                if self.compactacion_codex(hilo, s.gen).is_some() {
                    return Err("Codex está compactando el contexto".into());
                }
                validar_modelo_proveedor("codex", req["config"]["modelo"].as_str().unwrap_or(""))?;
                let conv = self.verificar_codex(hilo, &s)?;
                if req["gen"].as_u64() != Some(s.gen)
                    || req["convId"].as_str().is_some_and(|c| c != conv)
                {
                    return Err("La generación o la conversación del motor cambió".into());
                }
                let turno = req["turnoId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or("Falta turnoId")?;
                let texto = req["texto"].as_str().ok_or("Falta texto")?;
                if !self.turno_codex_abierto(hilo, s.gen) {
                    let (n, h, t, gen) = (self.clone(), hilo.to_owned(), turno.to_owned(), s.gen);
                    tokio::task::spawn_blocking(move || n.abrir_turno_alojado(&h, &conv, &t, gen))
                        .await
                        .map_err(|_| "Falló el alta del turno")??;
                }
                self.enviar_codex(
                    hilo,
                    &s,
                    turno,
                    texto,
                    texto.into(),
                    &req["adjuntos"],
                    &req["config"],
                    &req["preguntaVisible"],
                )
                .await?;
            }
            "motor_accion" => {
                let conv = self.verificar_codex(hilo, &s)?;
                let codex = &self.codex_alojado.codex;
                let emisor = self.emisor_codex();
                match req["operacion"].as_str() {
                    Some("compactar") => {
                        let id = diario::uuid()?;
                        let (n, h, t, gen) = (self.clone(), hilo.to_owned(), id.clone(), s.gen);
                        tokio::task::spawn_blocking(move || n.abrir_turno_alojado(&h, &conv, &t, gen))
                            .await.map_err(|_| "Falló la reserva de compactación")??;
                        self.publicar_evento_motor_con_origen(hilo, gen, &token_nuevo_hex(),
                            &json!({"tipo":"compactando","activo":true,"compactacionManual":id}), true);
                        let acuse = match codex.solicitar_compactacion_alojada(&emisor, hilo).await {
                            Ok(rx) => rx,
                            Err(e) => {
                                self.rechazar_compactacion(hilo, gen, &id, false);
                                return Err(e);
                            }
                        };

                        drop(_orden);
                        let (debil, h) = (Arc::downgrade(self), hilo.to_owned());
                        let mut respuesta = tokio::spawn(async move {
                            if let Ok(Err(e)) = acuse.await {
                                if let Some(n) = debil.upgrade() {
                                    if n.codex_alojado.codex.activo(&h) {
                                        n.rechazar_compactacion(&h, gen, &id, true);
                                    }
                                }
                                return Err(e);
                            }
                            Ok(())
                        });
                        if let Ok(Ok(r)) = tokio::time::timeout(Duration::from_secs(4), &mut respuesta).await {
                            r?;
                        }
                    }
                    Some("revisar") => codex.revisar(&emisor, hilo).await?,
                    Some("revertir") => {
                        let turnos = req["turnos"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
                        codex.revertir(&emisor, hilo, turnos).await?;
                    }
                    _ => return Err("Acción de Codex desconocida".into()),
                }
            }
            "motor_detener_tarea" => {
                return Err("Codex no admite detener un subagente por separado".into())
            }
            "motor_guiar" => {
                self.verificar_codex(hilo, &s)?;
                if !self.turno_para_guia(req, s.gen)? {
                    return Ok(json!({"ok":true,"nativo":false}));
                }
                let texto = req["texto"].as_str().ok_or("Falta texto")?;
                let imagenes: Vec<Imagen> = serde_json::from_value(req["imagenes"].clone()).map_err(|e| e.to_string())?;
                match self.codex_alojado.codex.guiar(&self.emisor_codex(), hilo, texto, &imagenes).await {
                    Ok(true) => return Ok(self.registrar_guia(req, s.gen, imagenes.len())),
                    Ok(false) => return Ok(json!({"ok":true,"nativo":false})),
                    Err(_) => return Ok(json!({"ok":false,"incierto":true})),
                }
            }
            "motor_segundo_plano" => {
                return Err("Codex no admite esta orden de segundo plano".into())
            }
            _ => return Err("Acción de Codex desconocida".into()),
        }
        Ok(json!({"ok":true}))
    }

    fn rechazar_compactacion(&self, hilo: &str, gen: u64, id: &str, avisar: bool) {
        let mut ev = json!({"tipo":"turno","ok":false,"compactacionManual":id});
        if avisar { ev["error"] = json!("Codex rechazó la compactación"); }
        self.publicar_evento_motor_con_origen(hilo, gen, &token_nuevo_hex(), &ev, true);
    }

    fn compactacion_codex(&self, hilo: &str, gen: u64) -> Option<String> {
        mutex(&self.estado).sesiones.get(hilo).filter(|c| c.gen == Some(gen))
            .and_then(|c| c.turno.compactacion_manual.clone())
    }

    fn turno_codex_abierto(&self, hilo: &str, gen: u64) -> bool {
        mutex(&self.estado)
            .sesiones
            .get(hilo)
            .is_some_and(|c| c.gen == Some(gen) && c.turno.pregunta.is_some())
    }

    pub(super) async fn liberar_roles_codex_inactivos(self: &Arc<Self>) {
        let candidatos = {
            let hilos = mutex(&self.hilos);
            let estado = mutex(&self.estado);
            if estado.bloqueado || estado.apagando { return; }
            estado.sesiones.iter().filter_map(|(id, s)| {
                let meta = hilos.get(id)?;
                rol_codex_en_reposo(meta, s).then(|| (id.clone(), s.gen, s.meta.ultimo_seq, meta.chat_id.clone()))
            }).collect::<Vec<_>>()
        };
        for (id, gen, seq, chat) in candidatos {
            let Some(s) = self.codex_alojado.hilo(&id) else { continue };
            if Some(s.gen) != gen { continue; }
            let n = self.clone();
            let h = id.clone();
            let Ok(true) = tokio::task::spawn_blocking(move || {
                let q = n.fila_accion("cola_estado", &json!({"hiloId":h}), None);
                q["ok"] == true && q["pausada"] == false && q["turnoId"].is_null()
                    && q["items"].as_array().is_some_and(Vec::is_empty)
                    && !n.permisos_vivos().iter().any(|p| p["hiloId"] == h)
            }).await else { continue };

            let Ok(_orden) = self.codex_alojado.orden.try_lock() else { return };
            if self.codex_alojado.gen(&id) != gen || self.consulta_pendiente_del_rol(&id) { continue; }
            let vigente = {
                let hilos = mutex(&self.hilos);
                let estado = mutex(&self.estado);
                !estado.bloqueado && !estado.apagando && hilos.get(&id).is_some_and(|m|
                    m.chat_id == chat && estado.sesiones.get(&id).is_some_and(|c|
                        c.gen == gen && c.meta.ultimo_seq == seq && rol_codex_en_reposo(m, c)))
            };
            if vigente { let _ = self.cerrar_hilo_codex(&id, &s).await; }
        }
    }

    async fn cerrar_hilo_codex(&self, hilo: &str, s: &HiloCodex) -> Result<(), String> {
        mutex(&s.forjas).take();
        let cerrado = self.codex_alojado.codex.cerrar_hilo_alojado(hilo).await;
        self.retirar_codex(hilo, s, true);
        cerrado
    }

    #[allow(clippy::too_many_arguments)]
    async fn enviar_codex(
        self: &Arc<Self>,
        hilo: &str,
        s: &HiloCodex,
        turno: &str,
        pregunta: &str,
        mut texto: String,
        adjuntos: &Value,
        config: &Value,
        visible: &Value,
    ) -> Result<(), String> {
        let conv = self.verificar_codex(hilo, s)?;
        let spec = mutex(&s.spec).clone();
        let opcion = |k: &str| {
            config[k]
                .as_str()
                .or_else(|| spec[k].as_str())
                .map(str::to_owned)
        };
        let modo = self.modo_alojado(
            hilo,
            &conv,
            &opcion("modo").unwrap_or_else(|| s.opciones.modo.clone()),
        )?;
        let modelo = opcion("modelo");
        validar_modelo_proveedor("codex", modelo.as_deref().unwrap_or(""))?;
        let mut imagenes = Vec::new();
        for item in adjuntos.as_array().into_iter().flatten() {
            if let Ok(imagen) = serde_json::from_value::<Imagen>(item.clone()) {
                imagenes.push(imagen);
            } else if let Some(ruta) = item["ruta"].as_str() {
                texto.push_str(&format!("\n[Adjunto] {ruta}"));
            }
        }
        let nueva = {
            let mut estado = self.estado_para_envio(hilo)?;
            if !self.motor_interno_permitido(&estado, hilo) {
                return Err("DAEMON_LOCKED".into());
            }
            let cont = estado
                .sesiones
                .get_mut(hilo)
                .filter(|c| c.gen == Some(s.gen))
                .ok_or("La generación del motor cambió")?;
            let nueva = cont.turno.pregunta.is_none();
            if nueva {
                cont.turno.pregunta = Some(PreguntaTurno::nueva(turno, cont.conv_id(), pregunta, visible, imagenes.len()));
            }
            nueva
        };
        if nueva {
            self.bus.publicar(
                "orquestacion",
                "turno_motor",
                json!({"hiloId":hilo,"turnoId":turno,"convId":conv}),
            );
        }
        let dirs = config["add_dirs"].as_array().map(|dirs| {
            dirs.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        });
        let esfuerzo = opcion("esfuerzo");
        let modelo_confirmado = modelo.clone().filter(|m| !m.is_empty());
        let r = self
            .codex_alojado
            .codex
            .enviar(
                &self.emisor_codex(),
                hilo,
                &texto,
                &imagenes,
                modelo,
                esfuerzo.clone(),
                Some(modo),
                opcion("velocidad"),
                dirs,
            )
            .await;
        if r.is_ok() && nueva {
            self.turno_aceptado(hilo, s.gen, turno);
            *mutex(&s.modelo_turno_confirmado) = Some(ModeloTurnoConfirmado {
                turno: turno.to_owned(),
                modelo: modelo_confirmado,
                esfuerzo: esfuerzo.filter(|e| !e.is_empty() && e != "auto"),
            });
        }
        if r.is_err() && nueva {
            self.publicar_evento_motor_con_origen(
                hilo,
                s.gen,
                &token_nuevo_hex(),
                &json!({"tipo":"turno","ok":false}),
                true,
            );
        }
        r
    }

    pub(super) fn enviar_orden_codex(&self, orden: &Value) -> Option<Result<(), String>> {
        let hilo = orden["hilo"].as_str()?;
        let s = self.codex_alojado.hilo(hilo)?;
        if !matches!(
            orden["tipo"].as_str(),
            Some(
                "enviar"
                    | "responder_permiso"
                    | "cancelar"
                    | "cancelar_forzada"
                    | "aplicar_modelo"
                    | "orden_estado"
            )
        ) {
            return None;
        }
        let (n, h, o, sesion) = (s.nucleo.clone(), hilo.to_owned(), orden.clone(), s.clone());
        s.runtime.spawn(async move {
            if let Some(n) = n.upgrade() {
                n.atender_orden_codex(&h, &sesion, o).await;
            }
        });
        Some(Ok(()))
    }

    async fn atender_orden_codex(self: &Arc<Self>, hilo: &str, s: &HiloCodex, orden: Value) {
        let _orden = self.codex_alojado.orden.lock().await;
        self.atender_orden_alojada(&orden, self.ejecutar_orden_codex(hilo, s, orden["tipo"].as_str().unwrap_or(""), &orden)).await;
    }

    pub(super) async fn atender_orden_alojada(
        self: &Arc<Self>, orden: &Value, ejecutar: impl std::future::Future<Output = Result<(), String>>,
    ) {
        let Some(id) = orden["ordenId"].as_str() else {
            return;
        };
        let tipo = orden["tipo"].as_str().unwrap_or("");
        let n = self.clone();
        if tipo == "orden_estado" {
            let req = json!({"ordenId":id,"estado":"sin_historial"});
            let _ = tokio::task::spawn_blocking(move || {
                n.fila_accion("orden_estado_respuesta", &req, None)
            })
            .await;
            return;
        }
        let id_orden = id.to_owned();
        if !tokio::task::spawn_blocking(move || n.recibir_orden_alojada(&id_orden))
            .await
            .is_ok_and(|r| r)
        {
            return;
        }
        let resultado = ejecutar.await;
        if tipo == "cancelar" && resultado.is_ok() {
            return;
        }
        let n = self.clone();
        let confirmacion =
            json!({"ordenId":id,"fase":"ejecutada","ok":resultado.is_ok(),"error":resultado.err()});
        let _ = tokio::task::spawn_blocking(move || {
            n.fila_accion("orden_confirmar", &confirmacion, None)
        })
        .await;
    }

    async fn ejecutar_orden_codex(
        self: &Arc<Self>,
        hilo: &str,
        s: &HiloCodex,
        tipo: &str,
        orden: &Value,
    ) -> Result<(), String> {
        if tipo == "cancelar_forzada" {
            return self.cerrar_hilo_codex(hilo, s).await;
        }

        if tipo == "responder_permiso" {
            if self.codex_alojado.gen(hilo) != Some(s.gen) || !self.puede_relanzar_motor_alojado() {
                return Err("El motor ya no está disponible".into());
            }
            let id = orden["requestId"].as_str().ok_or("Falta requestId")?;
            let decision =
                serde_json::from_value(orden["decision"].clone()).map_err(|e| e.to_string())?;
            return self.codex_alojado.codex.responder(hilo, id, decision).await;
        }
        let conv = self.verificar_codex(hilo, s)?;
        match tipo {
            "enviar" => {
                if orden["convId"] != conv {
                    return Err("La conversación del hilo cambió".into());
                }
                let turno = orden["turnoId"].as_str().ok_or("Falta turnoId")?;
                let texto = orden["mensaje"].as_str().unwrap_or("");
                let config = self.configurar_envio_con_modelo_mcp(hilo, &conv, turno, orden).await?;
                self.enviar_codex(
                    hilo,
                    s,
                    turno,
                    texto,
                    texto.into(),
                    &orden["adjuntos"],
                    &config,
                    &orden["preguntaVisible"],
                )
                .await
            }
            "cancelar" => {
                self.codex_alojado
                    .codex
                    .interrumpir(&self.emisor_codex(), hilo)
                    .await
            }
            "aplicar_modelo" => {
                let spec = &orden["spec"];
                if spec["proveedor"]
                    .as_str()
                    .is_some_and(|p| !p.is_empty() && p != "codex")
                {
                    return Err("Cambiar de proveedor requiere un relevo de sesión".into());
                }
                validar_modelo_proveedor("codex", spec["modelo"].as_str().unwrap_or(""))?;
                *mutex(&s.spec) = spec.clone();
                Ok(())
            }
            _ => Err("Orden desconocida".into()),
        }
    }

    async fn configurar_envio_con_modelo_mcp(&self, hilo: &str, conv: &str, turno: &str, orden: &Value) -> Result<Value, String> {
        let mut config = orden["config"].clone();
        if !config["modelo"].is_string() && !config["esfuerzo"].is_string() {
            return Ok(config);
        }
        let (Some(diario), Some(chat), Some(item)) = (
            self.diario(),
            orden["soloMotorAlojado"]["chatId"].as_str(),
            orden["itemId"].as_str(),
        ) else {
            return Ok(config);
        };
        let (hilo, conv, chat, item) = (hilo.to_owned(), conv.to_owned(), chat.to_owned(), item.to_owned());
        let turno = turno.to_owned();
        let modelo = tokio::task::spawn_blocking(move || {
            diario.leer_carga(|w| w.modelo_mcp_para_envio(&hilo, &conv, &chat, &item, &turno))
        }).await.map_err(|_| "No se pudo resolver el modelo del envío")??;
        if let Some(modelo) = modelo {
            config["modelo"] = modelo["modelo"].clone();
            config["esfuerzo"] = modelo["esfuerzo"].clone();
        }
        Ok(config)
    }
}

fn modelo_en_catalogo(
    catalogo: &Value,
    solicitud: &SolicitudModelo,
    actual: &ModeloTurnoConfirmado,
) -> Result<Value, String> {
    let modelo = solicitud.modelo.as_deref().or(actual.modelo.as_deref())
        .ok_or("El modelo del turno no está confirmado. Indica el ID exacto del modelo.")?;
    let entradas = catalogo["data"].as_array().ok_or("Catálogo Codex inválido")?;
    let mut coinciden = entradas.iter().filter_map(|entrada| {
        let id = entrada["model"].as_str().filter(|id| !id.is_empty())
            .or_else(|| entrada["id"].as_str().filter(|id| !id.is_empty()))?;
        (entrada["hidden"] != true && id.eq_ignore_ascii_case(modelo)).then_some((id, entrada))
    });
    let (id, entrada) = coinciden.next().ok_or("El modelo no está disponible en el catálogo Codex")?;
    if coinciden.next().is_some() {
        return Err("El ID del modelo es ambiguo en el catálogo Codex".into());
    }
    validar_modelo_proveedor("codex", id)?;
    let esfuerzo = solicitud.esfuerzo.as_deref().or(actual.esfuerzo.as_deref());
    let esfuerzo = match esfuerzo {
        Some("auto" | "default") if entrada["defaultReasoningEffort"].as_str().is_some_and(|e| !e.is_empty()) => "",
        Some(e) if entrada["supportedReasoningEfforts"].as_array().is_some_and(|lista|
            lista.iter().any(|opcion| opcion["reasoningEffort"].as_str() == Some(e))) => e,
        Some(_) => return Err("El esfuerzo no está disponible para el modelo Codex".into()),
        None => "",
    };
    Ok(json!({"proveedor":"codex","modelo":id,"esfuerzo":esfuerzo}))
}

fn rol_codex_en_reposo(m: &MetaHilo, s: &ContenedorSesion) -> bool {
    m.es_nodo_flujo && !m.es_sala && !m.flujo_id.is_empty()
        && m.rol.as_deref().is_some_and(|r| !r.is_empty() && r != "orquestador")
        && s.alojada && s.meta.proveedor == "codex" && s.meta.estado == "activo"
        && m.chat_id.is_some() && s.chat_id == m.chat_id && !s.sesion_motor.is_empty()
        && s.sesion_motor == m.session_id && s.conv_id() == m.conv_id
        && s.turno.pregunta.is_none() && s.turno.compactando_desde.is_none()
        && s.turno.compactacion_manual.is_none()
        && s.fin_rol.is_some_and(|fin| fin.elapsed() >= Duration::from_secs(300))
}
