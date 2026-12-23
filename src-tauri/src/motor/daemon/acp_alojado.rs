//! Agentes ACP alojados en el daemon.

#![forbid(unsafe_code)]

use super::*;
use crate::motor::{
    acp_universal::{AgenteAcp, MotorAcpUniversal},
    contenido::Imagen,
    gemini::Gemini,
};

pub(super) struct AcpAlojados {
    gemini: Arc<Gemini>,
    universal: MotorAcpUniversal,
    hilos: Mutex<HashMap<String, Arc<SesionAcp>>>,
    vigilancia: ConfigWatchdog,
    #[cfg(test)]
    binario_gemini: Mutex<Option<PathBuf>>,
    #[cfg(test)]
    agentes_prueba: Mutex<HashMap<String, PathBuf>>,
}

#[derive(Deserialize)]
#[serde(default)]
struct OpcionesAcp {
    cwd: String,
    reanudar: Option<String>,
    bifurcar: bool,
    modelo: Option<String>,
    esfuerzo: Option<String>,
    modo: String,
    instrucciones: Option<String>,
    add_dirs: Vec<String>,
    agente: Option<String>,
    sandbox: bool,
}

impl Default for OpcionesAcp {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            reanudar: None,
            bifurcar: false,
            modelo: None,
            esfuerzo: None,
            modo: "default".into(),
            instrucciones: None,
            add_dirs: Vec::new(),
            agente: None,
            sandbox: false,
        }
    }
}

struct SesionAcp {
    gen: u64,
    proveedor: String,
    opciones: OpcionesAcp,
    preparacion: Option<String>,
    nucleo: std::sync::Weak<NucleoDaemon>,
    runtime: tokio::runtime::Handle,
    orden: tokio::sync::Mutex<()>,
    ciclo: Mutex<CicloAcp>,
}

#[derive(Default)]
struct CicloAcp {
    conv: String,
    lanzamiento: u64,
    pid: Option<(u32, u64)>,
    reanudable: Option<bool>,
    sesion: Option<String>,
    inicio: Option<Instant>,
    intento: u32,
    recuperando: bool,
    cerrado: bool,
}

struct ReservaAcp<'a> {
    nucleo: &'a NucleoDaemon,
    hilo: &'a str,
    sesion: &'a SesionAcp,
    confirmada: bool,
}

impl Drop for ReservaAcp<'_> {
    fn drop(&mut self) {
        if !self.confirmada {
            self.nucleo
                .retirar_acp_alojado(self.hilo, self.sesion, false);
        }
    }
}

fn error(e: impl Into<String>) -> Value {
    json!({"ok":false,"error":e.into()})
}

impl AcpAlojados {
    pub(super) fn nuevo(vigilancia: ConfigWatchdog) -> Self {
        Self {
            gemini: Arc::default(),
            universal: MotorAcpUniversal::default(),
            hilos: Mutex::default(),
            vigilancia,
            #[cfg(test)]
            binario_gemini: Mutex::default(),
            #[cfg(test)]
            agentes_prueba: Mutex::default(),
        }
    }

    fn hilo(&self, hilo: &str) -> Option<Arc<SesionAcp>> {
        mutex(&self.hilos).get(hilo).cloned()
    }

    pub(super) fn admite_guia(&self, hilo: &str) -> bool {
        self.hilo(hilo).is_some_and(|s| s.proveedor == "gemini" || self.universal.admite_guia(hilo))
    }

    pub(super) fn gen(&self, hilo: &str) -> Option<u64> {
        self.hilo(hilo).map(|s| s.gen)
    }

    pub(super) fn hilos(&self) -> Vec<Value> {
        mutex(&self.hilos)
            .iter()
            .map(|(hilo, s)| {
                let mut datos = json!({"hiloId":hilo,"gen":s.gen,"proveedor":s.proveedor});
                if s.proveedor.starts_with("acp:") {
                    datos["compatibilidadAcp"] = json!(self.universal.compatibilidad_sesion(hilo));
                }
                datos
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn fijar_binario(&self, req: &Value, gemini: bool) -> Value {
        let Some(ruta) = req["ruta"]
            .as_str()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
        else {
            return error("Se requiere un binario de prueba");
        };
        if gemini {
            *mutex(&self.binario_gemini) = Some(ruta);
        } else {
            let Some(id) = req["id"].as_str().filter(|s| !s.is_empty()) else {
                return error("Falta el id del agente");
            };
            mutex(&self.agentes_prueba).insert(id.to_owned(), ruta);
        }
        json!({"ok":true})
    }

    fn binario_gemini(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            mutex(&self.binario_gemini).clone()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    fn agente(&self, base: &Path, id: &str) -> Result<AgenteAcp, String> {
        #[cfg(test)]
        if let Some(ruta) = mutex(&self.agentes_prueba).get(id).cloned() {
            return Ok(AgenteAcp {
                id: id.into(),
                nombre: id.into(),
                comando: ruta.to_string_lossy().into_owned(),
                args: Vec::new(),
                env: Vec::new(),
                env_llavero: Default::default(),
                color: String::new(),
                icono_tipo: String::new(),
                preset: false,
                pendiente_confirmacion: false,
            });
        }
        super::super::acp_universal::resolver_agente_en(base, id)
    }
}

impl NucleoDaemon {
    pub(super) async fn iniciar_acp_alojado(
        self: &Arc<Self>,
        req: &Value,
        proveedor: &str,
    ) -> Value {
        self.iniciar_acp(req, proveedor).await.unwrap_or_else(error)
    }

    async fn iniciar_acp(self: &Arc<Self>, req: &Value, proveedor: &str) -> Result<Value, String> {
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
        let opciones: OpcionesAcp =
            serde_json::from_value(req["arranque"].clone()).map_err(|e| e.to_string())?;
        if opciones.bifurcar && proveedor.starts_with("acp:") {
            return Err("El agente ACP universal no admite bifurcar".into());
        }
        if !Path::new(&opciones.cwd).is_absolute() || !Path::new(&opciones.cwd).is_dir() {
            return Err("La carpeta del hilo no existe".into());
        }
        if ![
            "default",
            "acceptEdits",
            "auto",
            "plan",
            "dontAsk",
            "bypassPermissions",
        ]
        .contains(&opciones.modo.as_str())
        {
            return Err("Modo ACP inválido".into());
        }
        let s = Arc::new(SesionAcp {
            gen,
            proveedor: proveedor.into(),
            opciones,
            preparacion: req["preparacionId"].as_str().map(str::to_owned),
            nucleo: Arc::downgrade(self),
            runtime: tokio::runtime::Handle::current(),
            orden: tokio::sync::Mutex::new(()),
            ciclo: Mutex::new(CicloAcp {
                conv: meta.conv_id.clone(),
                ..Default::default()
            }),
        });
        let _orden = s.orden.lock().await;
        {
            let _boveda = mutex(&self.tareas.ciclo_boveda);
            if !self.motor_puede_trabajar(hilo) {
                return Err("DAEMON_LOCKED".into());
            }
            if self.acp_alojado.gen(hilo).is_some() {
                return Err("un hilo = un motor: la sesión sigue activa".into());
            }
            self.reservar_arranque_alojado(hilo, proveedor, gen, &s.opciones.cwd,
                meta.conv_id, req.get("chatId"))?;
            mutex(&self.acp_alojado.hilos).insert(hilo.into(), s.clone());
        }
        let mut reserva = ReservaAcp {
            nucleo: self,
            hilo,
            sesion: &s,
            confirmada: false,
        };
        if let Some(plazo) = super::plazo_motor_gemini(req) {
            self.ampliar_arranque_consulta_acp(hilo, req, gen, plazo);
        }
        let pid = self.lanzar_acp(hilo, &s, false).await?;
        reserva.confirmada = true;
        Ok(json!({"ok":true,"pid":pid,"gen":gen}))
    }

    async fn lanzar_acp(
        self: &Arc<Self>,
        hilo: &str,
        s: &Arc<SesionAcp>,
        recuperar: bool,
    ) -> Result<u32, String> {
        let (lanzamiento, conv, sesion) = {
            let mut c = mutex(&s.ciclo);
            if c.cerrado {
                return Err("MOTOR_NO_ALOJADO".into());
            }
            c.lanzamiento += 1;
            if recuperar {
                if let Some(cont) = mutex(&self.estado)
                    .sesiones
                    .get_mut(hilo)
                    .filter(|c| c.gen == Some(s.gen))
                {
                    cont.turno = TurnoMotor::default();
                }
            }
            (c.lanzamiento, c.conv.clone(), c.sesion.clone())
        };
        let o = &s.opciones;
        let modo = self.modo_alojado(hilo, &conv, &o.modo)?;
        let mut env = Zeroizing::new(vec![("GESTOR_HILO".to_string(), hilo.to_owned())]);
        let mcp = if let Some(id) = &s.preparacion {
            let (ruta, preparado) = self.configuracion_motor_alojado(hilo, s.gen, id)?;
            let token = preparado.iter().find(|(k, _)| k == "GESTOR_HILO_TOKEN");
            if let Some((_, token)) = token {
                if !recuperar {
                    let mut req =
                        json!({"reemplazar":false,"tokens":[{"hiloId":hilo,"token":token}]});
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
            env.extend(
                preparado
                    .iter()
                    .filter(|(k, _)| s.proveedor == "gemini" || k == "GESTOR_HILO_TOKEN")
                    .cloned(),
            );
            self.configuracion_mcp_acp_alojado(&ruta, id, hilo, s.gen, &s.proveedor)?
        } else {
            None
        };
        let emisor = self.emisor_acp(hilo, s, lanzamiento);
        let (n, h, s_arranque) = (self.clone(), hilo.to_owned(), s.clone());
        let lanzar = Box::new(move |cmd: &mut tokio::process::Command| {
            let _boveda = mutex(&n.tareas.ciclo_boveda);
            if (!recuperar && !n.motor_puede_trabajar(&h)) || !n.puede_relanzar_motor_alojado() {
                return Err("DAEMON_LOCKED".into());
            }
            let mut c = mutex(&s_arranque.ciclo);
            if c.cerrado || c.lanzamiento != lanzamiento {
                return Err("MOTOR_NO_ALOJADO".into());
            }
            let mut hijo = cmd
                .spawn()
                .map_err(|e| format!("No se pudo arrancar el agente ACP: {e}"))?;
            let identidad = hijo
                .id()
                .and_then(|pid| ffi::inicio_proceso(pid).map(|inicio| (pid, inicio)));
            let Some((pid, inicio)) = identidad else {
                if let Some(pid) = hijo.id() {
                    let _ = super::super::confinamiento::killpg_grupo(pid, libc::SIGKILL);
                }
                let _ = hijo.start_kill();
                return Err("No se pudo identificar el proceso ACP".into());
            };
            c.pid = Some((pid, inicio));
            n.registrar_proceso(&s_arranque.id_proceso(&h), pid, "Agente ACP alojado");
            Ok(hijo)
        });
        let reanudar = if recuperar {
            sesion
        } else {
            o.reanudar.clone()
        };
        let resultado = if s.proveedor == "gemini" {
            self.acp_alojado
                .gemini
                .iniciar_en(
                    &emisor,
                    hilo.into(),
                    o.cwd.clone(),
                    reanudar,
                    !recuperar && o.bifurcar,
                    o.modelo.clone(),
                    o.esfuerzo.clone(),
                    modo,
                    o.instrucciones.clone(),
                    mcp,
                    std::mem::take(&mut *env),
                    o.add_dirs.clone(),
                    o.agente.clone(),
                    o.sandbox,
                    None,
                    self.acp_alojado.binario_gemini(),
                    Some(lanzar),
                )
                .await
        } else {
            let id = s
                .proveedor
                .strip_prefix("acp:")
                .ok_or("Proveedor ACP desconocido")?;
            let agente = self.acp_alojado.agente(&self.base, id)?;
            self.acp_alojado
                .universal
                .iniciar_en(
                    &emisor,
                    agente,
                    hilo.into(),
                    o.cwd.clone(),
                    reanudar,
                    o.modelo.clone(),
                    modo,
                    o.instrucciones.clone(),
                    mcp,
                    std::mem::take(&mut *env),
                    Some(lanzar),
                )
                .await
        }?;
        let mut c = mutex(&s.ciclo);
        let (pid, _) = c
            .pid
            .filter(|_| !c.cerrado && c.lanzamiento == lanzamiento)
            .ok_or("El agente ACP se cerró")?;
        c.sesion = Some(resultado.sesion.clone());
        c.reanudable = Some(resultado.puede_cargar);
        c.inicio = Some(Instant::now());
        if let Some(cont) = mutex(&self.estado)
            .sesiones
            .get_mut(hilo)
            .filter(|c| c.gen == Some(s.gen))
        {
            cont.meta.pid_hijo = Some(pid);
            cont.sesion_motor = resultado.sesion;
        }
        self.observar_alta(hilo,s.gen,pid);
        Ok(pid)
    }

    fn emisor_acp(
        self: &Arc<Self>,
        hilo: &str,
        s: &Arc<SesionAcp>,
        lanzamiento: u64,
    ) -> EmisorEventos {
        let (n, h, agente) = (Arc::downgrade(self), hilo.to_owned(), Arc::downgrade(s));
        EmisorEventos::desde_fn(move |tipo, p| {
            if let (Some(n), Some(s)) = (n.upgrade(), agente.upgrade()) {
                n.evento_acp(&h, &s, lanzamiento, tipo, p);
            }
        })
    }

    fn evento_acp(
        self: &Arc<Self>,
        hilo: &str,
        s: &Arc<SesionAcp>,
        lanzamiento: u64,
        tipo: &str,
        mut p: Value,
    ) {
        let mut c = mutex(&s.ciclo);
        if c.cerrado || c.lanzamiento != lanzamiento || c.pid.is_none() {
            return;
        }
        if tipo != "hilo" {
            self.emisor().emitir_valor(tipo, p);
            return;
        }
        let termino = p["ev"]["tipo"] == "terminado";
        p["gen"] = json!(s.gen);
        p["alojado"] = json!(true);
        self.emisor().emitir_valor(tipo, p);
        if !termino {
            return;
        }
        c.pid = None;
        c.lanzamiento += 1;
        if c.inicio
            .take()
            .is_some_and(|i| i.elapsed() >= self.acp_alojado.vigilancia.ventana_estable)
        {
            c.intento = 0;
        }
        self.quitar_proceso(&s.id_proceso(hilo));
        if c.recuperando {
            return;
        }
        c.recuperando = true;
        if c.reanudable == Some(true) {
            self.aviso_acp(hilo, s, "caida_detectada", c.intento, 0, None);
        }
        drop(c);
        let (n, h, s) = (self.clone(), hilo.to_owned(), s.clone());
        tokio::spawn(async move {
            n.recuperar_acp(&h, &s).await;
        });
    }

    async fn recuperar_acp(self: &Arc<Self>, hilo: &str, s: &Arc<SesionAcp>) {
        let carga = mutex(&s.ciclo).reanudable == Some(true);
        let vigilancia = &self.acp_alojado.vigilancia;
        let detalle = if carga {
            "fallido_crash_loop"
        } else {
            "El agente no admite loadSession"
        };
        let mut fallos = 0;
        if carga {
            loop {
                let intento = {
                    let mut c = mutex(&s.ciclo);
                    if c.cerrado {
                        return;
                    }
                    if c.intento >= vigilancia.max_reintentos
                        || !self.puede_relanzar_motor_alojado()
                    {
                        break;
                    }
                    c.intento += 1;
                    c.intento
                };
                fallos = intento;
                let espera = backoff_ms(vigilancia, intento);
                self.aviso_acp(hilo, s, "reintentando", intento, espera, None);
                tokio::time::sleep(Duration::from_millis(espera)).await;
                let _orden = s.orden.lock().await;
                if mutex(&s.ciclo).cerrado {
                    return;
                }
                if !self.puede_relanzar_motor_alojado() {
                    break;
                }
                if self.lanzar_acp(hilo, s, true).await.is_ok() {
                    let mut c = mutex(&s.ciclo);
                    if c.pid.is_some() && !c.cerrado {
                        c.recuperando = false;
                        self.aviso_acp(hilo, s, "recuperado", intento, espera, None);
                        return;
                    }
                }
                self.matar_acp(hilo, s);
            }
        }
        let _orden = s.orden.lock().await;
        if mutex(&s.ciclo).cerrado {
            return;
        }
        if self.puede_relanzar_motor_alojado() {
            self.aviso_acp(hilo, s, "agotado", fallos, 0, Some(detalle));
        }
        self.retirar_acp_alojado(hilo, s, false);
    }

    fn aviso_acp(
        &self,
        hilo: &str,
        s: &SesionAcp,
        evento: &str,
        intento: u32,
        espera: u64,
        detalle: Option<&str>,
    ) {
        self.publicar_aviso_motor(
            hilo,
            json!({
                "sesionId":hilo,"proveedor":s.proveedor,"evento":evento,"intento":intento,
                "backoffMs":espera,"ts":ahora_ms(),"detalle":detalle,
            }),
        );
    }

    fn matar_acp(&self, hilo: &str, s: &SesionAcp) {
        let pid = mutex(&s.ciclo).pid.take();
        if s.proveedor == "gemini" {
            self.acp_alojado.gemini.descartar_alojado(hilo);
        } else {
            self.acp_alojado.universal.cerrar(hilo);
        }
        if let Some((pid, _)) =
            pid.filter(|(pid, inicio)| ffi::inicio_proceso(*pid) == Some(*inicio))
        {
            let _ = super::super::confinamiento::killpg_grupo(pid, libc::SIGKILL);
        }
        self.quitar_proceso(&s.id_proceso(hilo));
    }

    fn retirar_acp_alojado(&self, hilo: &str, s: &SesionAcp, emitir: bool) {
        {
            let mut c = mutex(&s.ciclo);
            if c.cerrado {
                return;
            }
            c.cerrado = true;
        }
        self.matar_acp(hilo, s);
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
            cont.turno = TurnoMotor::default();
        }
        mutex(&self.acp_alojado.hilos).remove(hilo);
    }

    pub(super) fn cerrar_acp_alojados(&self) {
        let hilos = mutex(&self.acp_alojado.hilos).clone();
        for (hilo, s) in hilos {
            self.retirar_acp_alojado(&hilo, &s, false);
        }
    }

    pub(super) fn conversacion_acp(&self, hilo: &str, anterior: &str, nueva: Option<&str>) {
        let Some(s) = self.acp_alojado.hilo(hilo) else {
            return;
        };
        let mut c = mutex(&s.ciclo);
        if c.cerrado || c.conv != anterior {
            return;
        }
        if anterior.is_empty() {
            if let Some(nueva) = nueva {
                c.conv = nueva.into();
                return;
            }
        }
        drop(c);
        self.retirar_acp_alojado(hilo, &s, true);
    }
}

impl SesionAcp {
    fn id_proceso(&self, hilo: &str) -> String {
        format!("{}:{hilo}:{}", self.proveedor, self.gen)
    }
}

impl NucleoDaemon {
    pub(super) async fn accion_acp_alojado(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        hilo: &str,
    ) -> Value {
        self.accion_acp(accion, req, hilo)
            .await
            .unwrap_or_else(error)
    }

    async fn accion_acp(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        hilo: &str,
    ) -> Result<Value, String> {
        let Some(s) = self.acp_alojado.hilo(hilo) else {
            return Err("MOTOR_NO_ALOJADO".into());
        };
        if accion == "motor_enviar" && req["encolar"] == true {
            self.verificar_acp(hilo, &s)?;
            return Ok(self.fila_encolar_desde_motor(hilo, req).await);
        }
        let _orden = s.orden.lock().await;
        if accion == "motor_cerrar" {
            self.cerrar_hilo_acp(hilo, &s).await;
            return Ok(json!({"ok":true}));
        }
        let conv = self.verificar_acp(hilo, &s)?;
        match accion {
            "motor_guiar" => {
                if !req["turnoId"].is_null() && !self.turno_para_guia(req, s.gen)? {
                    return Ok(json!({"ok":true,"nativo":false}));
                }
                let texto = req["texto"].as_str().ok_or("Falta texto")?;
                let imagenes: Option<Vec<Imagen>> =
                    serde_json::from_value(req["imagenes"].clone()).map_err(|e| e.to_string())?;
                if s.proveedor != "gemini" {
                    if req["turnoId"].is_null() { return Ok(json!({"ok":true,"nativo":false})); }
                    let lanzamiento = mutex(&s.ciclo).lanzamiento;
                    let emisor = self.emisor_acp(hilo, &s, lanzamiento);
                    let imagenes = imagenes.as_deref().unwrap_or_default();
                    return match self.acp_alojado.universal.guiar(&emisor, hilo, texto, imagenes).await {
                        Ok(true) => Ok(self.registrar_guia(req, s.gen, imagenes.len())),
                        Ok(false) => Ok(json!({"ok":true,"nativo":false})),
                        Err(_) => Ok(json!({"ok":false,"incierto":true})),
                    };
                }

                let ciclo = mutex(&s.ciclo);
                if ciclo.cerrado || ciclo.pid.is_none() {
                    return Err("El agente ACP no tiene un proceso listo".into());
                }
                let mut estado = mutex(&self.estado);
                if estado.bloqueado {
                    return Err("DAEMON_LOCKED".into());
                }
                let Some(cont) = estado
                    .sesiones
                    .get_mut(hilo)
                    .filter(|c| c.gen == Some(s.gen) && c.turno.pregunta.is_some())
                else {
                    return Ok(json!({"ok":true,"nativo":false}));
                };
                let imagenes = imagenes.as_deref().unwrap_or_default();
                let nativo = self.acp_alojado.gemini.guiar(
                    &self.emisor_acp(hilo, &s, ciclo.lanzamiento),
                    hilo,
                    texto,
                    imagenes,
                )?;
                if nativo {
                    cont.turno.registrar_intervencion(MensajeTurno::nuevo(
                        texto,
                        &req["preguntaVisible"],
                        imagenes.len(),
                    ));
                }
                Ok(json!({"ok":true,"nativo":nativo}))
            }
            "motor_turno_actual" => {
                let g = mutex(&self.estado);
                let pregunta = g
                    .sesiones
                    .get(hilo)
                    .filter(|c| c.gen == Some(s.gen))
                    .and_then(|c| c.turno.pregunta.as_ref());
                Ok(
                    json!({"ok":true,"turno":pregunta.map(|p| json!({"turnoId":p.turno_id,"convId":p.conv_id}))}),
                )
            }
            "motor_enviar" => {
                self.verificar_vinculo_motor(req)?;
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
                let (n, h, c, t, gen) = (
                    self.clone(),
                    hilo.to_owned(),
                    conv.clone(),
                    turno.to_owned(),
                    s.gen,
                );
                tokio::task::spawn_blocking(move || n.abrir_turno_alojado(&h, &c, &t, gen))
                    .await
                    .map_err(|_| "Falló el alta del turno")??;
                self.enviar_acp(
                    hilo,
                    &s,
                    turno,
                    texto,
                    &req["adjuntos"],
                    &req["config"],
                    &req["preguntaVisible"],
                )
                .await?;
                Ok(json!({"ok":true}))
            }
            _ => Err("Acción ACP no disponible".into()),
        }
    }

    fn verificar_acp(&self, hilo: &str, s: &SesionAcp) -> Result<String, String> {
        if !self.motor_puede_trabajar(hilo) {
            return Err("DAEMON_LOCKED".into());
        }
        let c = mutex(&s.ciclo);
        if c.cerrado || c.pid.is_none() || c.inicio.is_none() {
            return Err("El agente ACP no tiene un proceso listo".into());
        }
        self.modo_alojado(hilo, &c.conv, &s.opciones.modo)?;
        Ok(c.conv.clone())
    }

    async fn cerrar_hilo_acp(&self, hilo: &str, s: &SesionAcp) {
        if mutex(&s.ciclo).cerrado {
            return;
        }
        if s.proveedor == "gemini" {
            self.acp_alojado.gemini.cerrar_alojado(hilo).await;
        } else {
            self.acp_alojado.universal.cerrar_alojado(hilo).await;
        }
        self.retirar_acp_alojado(hilo, s, true);
    }

    async fn enviar_acp(
        self: &Arc<Self>,
        hilo: &str,
        s: &Arc<SesionAcp>,
        turno: &str,
        pregunta: &str,
        adjuntos: &Value,
        config: &Value,
        visible: &Value,
    ) -> Result<(), String> {
        let conv = self.verificar_acp(hilo, s)?;
        let modo = self.modo_alojado(
            hilo,
            &conv,
            config["modo"].as_str().unwrap_or(&s.opciones.modo),
        )?;
        let mut texto = pregunta.to_owned();
        let mut imagenes = Vec::new();
        for item in adjuntos.as_array().into_iter().flatten() {
            if let Ok(imagen) = serde_json::from_value::<Imagen>(item.clone()) {
                imagenes.push(imagen);
            } else if let Some(ruta) = item["ruta"].as_str() {
                texto.push_str(&format!("\n[Adjunto] {ruta}"));
            }
        }
        let lanzamiento = {
            let c = mutex(&s.ciclo);
            if c.cerrado || c.pid.is_none() {
                return Err("El agente ACP se cerró".into());
            }
            let mut estado = self.estado_para_envio(hilo)?;
            if !self.motor_interno_permitido(&estado, hilo) {
                return Err("DAEMON_LOCKED".into());
            }
            let cont = estado
                .sesiones
                .get_mut(hilo)
                .filter(|c| c.gen == Some(s.gen))
                .ok_or("La generación del motor cambió")?;
            cont.turno.pregunta = Some(PreguntaTurno::nueva(
                turno,
                cont.conv_id(),
                pregunta,
                visible,
                imagenes.len(),
            ));
            c.lanzamiento
        };
        self.bus.publicar(
            "orquestacion",
            "turno_motor",
            json!({"hiloId":hilo,"turnoId":turno,"convId":conv}),
        );
        let emisor = self.emisor_acp(hilo, s, lanzamiento);
        let modelo = config["modelo"].as_str().map(str::to_owned);

        if s.proveedor == "gemini" && texto.trim() == "/compact" && imagenes.is_empty() {
            self.publicar_evento_motor_con_origen(hilo, s.gen, &token_nuevo_hex(),
                &json!({"tipo":"compactando","activo":true}), true);
        }
        let r = if s.proveedor == "gemini" {
            let esfuerzo = config["esfuerzo"].as_str().map(str::to_owned);
            self.acp_alojado
                .gemini
                .enviar(
                    &emisor,
                    hilo,
                    &texto,
                    &imagenes,
                    modelo,
                    esfuerzo,
                    Some(modo),
                )
                .await
        } else {
            match self
                .acp_alojado
                .universal
                .configurar(&emisor, hilo, modelo, Some(modo))
                .await
            {
                Ok(()) => {
                    self.acp_alojado
                        .universal
                        .enviar(&emisor, hilo, &texto, &imagenes)
                        .await
                }
                Err(e) => Err(e),
            }
        };
        if r.is_ok() { self.turno_aceptado(hilo, s.gen, turno); }
        if r.is_err() {
            self.evento_acp(
                hilo,
                s,
                lanzamiento,
                "hilo",
                json!({"ev":{"tipo":"turno","ok":false}}),
            );
        }
        r
    }

    pub(super) fn enviar_orden_acp(&self, orden: &Value) -> Option<Result<(), String>> {
        let hilo = orden["hilo"].as_str()?;
        let s = self.acp_alojado.hilo(hilo)?;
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
                let _orden = sesion.orden.lock().await;
                n.atender_orden_alojada(&o, n.ejecutar_orden_acp(&h, &sesion, &o))
                    .await;
            }
        });
        Some(Ok(()))
    }

    async fn ejecutar_orden_acp(
        self: &Arc<Self>,
        hilo: &str,
        s: &Arc<SesionAcp>,
        orden: &Value,
    ) -> Result<(), String> {
        let tipo = orden["tipo"].as_str().unwrap_or("");
        if tipo == "cancelar_forzada" {
            self.cerrar_hilo_acp(hilo, s).await;
            return Ok(());
        }
        if tipo == "responder_permiso" {
            if self.acp_alojado.gen(hilo) != Some(s.gen) || !self.puede_relanzar_motor_alojado() {
                return Err("El motor no está disponible".into());
            }
            let id = orden["requestId"].as_str().ok_or("Falta requestId")?;
            let mut d: super::super::claude::Decision =
                serde_json::from_value(orden["decision"].clone()).map_err(|e| e.to_string())?;

            d.siempre = None;
            return if s.proveedor == "gemini" {
                self.acp_alojado.gemini.responder(hilo, id, d).await
            } else {
                self.acp_alojado.universal.responder(hilo, id, d).await
            };
        }
        let conv = self.verificar_acp(hilo, s)?;
        match tipo {
            "enviar" => {
                if orden["convId"] != conv {
                    return Err("La conversación del hilo cambió".into());
                }
                let turno = orden["turnoId"].as_str().ok_or("Falta turnoId")?;
                self.enviar_acp(
                    hilo,
                    s,
                    turno,
                    orden["mensaje"].as_str().unwrap_or(""),
                    &orden["adjuntos"],
                    &orden["config"],
                    &orden["preguntaVisible"],
                )
                .await
            }
            "cancelar" => {
                if s.proveedor == "gemini" {
                    self.acp_alojado.gemini.interrumpir(hilo).await
                } else {
                    self.acp_alojado.universal.interrumpir(hilo).await
                }
            }
            "aplicar_modelo" => {
                let spec = &orden["spec"];
                if spec["proveedor"]
                    .as_str()
                    .is_some_and(|p| !p.is_empty() && p != s.proveedor)
                {
                    return Err("Cambiar de proveedor requiere un relevo de sesión".into());
                }
                let lanzamiento = mutex(&s.ciclo).lanzamiento;
                let emisor = self.emisor_acp(hilo, s, lanzamiento);
                let modo = spec["modo"]
                    .as_str()
                    .map(|m| self.modo_alojado(hilo, &conv, m))
                    .transpose()?;
                let modelo = spec["modelo"].as_str().map(str::to_owned);
                if s.proveedor == "gemini" {
                    self.acp_alojado
                        .gemini
                        .configurar(
                            &emisor,
                            hilo,
                            modelo,
                            spec["esfuerzo"].as_str().map(str::to_owned),
                            modo,
                        )
                        .await
                } else {
                    self.acp_alojado
                        .universal
                        .configurar_orden(&emisor, hilo, modelo, modo)
                        .await
                }
            }
            _ => Err("Orden ACP desconocida".into()),
        }
    }
}
