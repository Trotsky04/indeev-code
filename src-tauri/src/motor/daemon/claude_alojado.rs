//! Sesiones de Claude Code alojadas en el daemon.

#![forbid(unsafe_code)]

use super::*;
use crate::motor::{
    claude::{Arranque, RedClaudeSala, Supervisor},
    contenido::Imagen,
};

const PLAZO_TURNO_SALA: Duration = Duration::from_secs(15);
pub(super) const ERROR_PLAZO_TURNO_SALA: &str = "Plazo agotado esperando que termine el turno previo de la sala";

pub(super) struct ClaudesAlojados {
    supervisor: Arc<Supervisor>,
    hilos: Mutex<HashMap<String, Arc<ClaudeAlojado>>>,
    vigilancia: ConfigWatchdog,
    #[cfg(test)]
    binario: Mutex<Option<PathBuf>>,
}

#[derive(Deserialize)]
#[serde(default)]
struct OpcionesClaude {
    cwd: String,
    reanudar: Option<String>,
    bifurcar: bool,
    modelo: Option<String>,
    modo: String,
    esfuerzo: Option<String>,
    rapido: bool,
    extra: Vec<String>,
}

impl Default for OpcionesClaude {
    fn default() -> Self {
        Self {
            cwd: String::new(),
            reanudar: None,
            bifurcar: false,
            modelo: None,
            modo: "default".into(),
            esfuerzo: None,
            rapido: false,
            extra: Vec::new(),
        }
    }
}

struct ClaudeAlojado {
    gen: u64,
    opciones: OpcionesClaude,
    preparacion: Option<String>,
    sala: Option<Arc<super::salas_alojadas::SalaAtada>>,
    nucleo: std::sync::Weak<NucleoDaemon>,
    runtime: tokio::runtime::Handle,
    orden: tokio::sync::Mutex<()>,
    ciclo: Mutex<CicloClaude>,
}

#[derive(Default)]
struct CicloClaude {
    conv: String,
    pid: Option<u32>,
    sesion: Option<String>,
    inicio: Option<Instant>,
    intento: u32,
    saludo: bool,
    primer_envio: bool,
    sesion_confirmada: bool,
    turno: Option<(String, String)>,

    puede_continuar: bool,
    deteniendo: bool,
    cerrando_sala: bool,
    cerrado: bool,
}

impl CicloClaude {
    fn admite_primera_consulta(&self, opciones: &OpcionesClaude) -> bool {
        self.saludo && !self.primer_envio && self.sesion.is_none() && self.turno.is_none()
            && opciones.reanudar.is_none() && !opciones.bifurcar && self.intento == 0
            && self.pid.is_some() && !self.cerrado && !self.deteniendo
    }
}

impl ClaudesAlojados {
    pub(super) fn proceso_consulta(&self, hilo: &str, gen: u64, nativa: &str, conv: &str) -> Option<u32> {
        let s = self.hilo(hilo).filter(|s| s.gen == gen && s.sala.is_none())?;
        let c = s.ciclo.try_lock().ok()?;
        let pid = c.pid?;
        if c.cerrado || c.conv != conv || self.supervisor.pid_hilo(hilo) != Some(pid) {
            return None;
        }
        if nativa.is_empty() {
            c.admite_primera_consulta(&s.opciones).then_some(pid)
        } else {
            (c.sesion_confirmada && c.sesion.as_deref() == Some(nativa)).then_some(pid)
        }
    }

    pub(super) fn nuevo(vigilancia: ConfigWatchdog) -> Self {
        Self {
            supervisor: Arc::default(),
            hilos: Mutex::default(),
            vigilancia,
            #[cfg(test)]
            binario: Mutex::default(),
        }
    }

    pub(super) fn gen(&self, hilo: &str) -> Option<u64> {
        self.hilo(hilo).map(|s| s.gen)
    }

    pub(super) fn hilos(&self) -> Vec<Value> {
        mutex(&self.hilos).iter().map(|(hilo, s)| json!({"hiloId":hilo,"gen":s.gen})).collect()
    }

    pub(super) fn resumen(&self) -> Vec<Value> {
        let hilos = mutex(&self.hilos).clone();
        hilos
            .iter()
            .map(|(hilo, s)| {
                let c = mutex(&s.ciclo);
                json!({"sesionId":hilo,"proveedor":"claude","pid":c.pid,
                "estado":if c.pid.is_some() { "vivo" } else { "reintentando" },
                "relanzamientos":c.intento})
            })
            .collect()
    }

    fn hilo(&self, hilo: &str) -> Option<Arc<ClaudeAlojado>> {
        mutex(&self.hilos).get(hilo).cloned()
    }

    #[cfg(test)]
    pub(super) fn fijar_binario(&self, req: &Value) -> Value {
        let Some(ruta) =
            req["ruta"].as_str().map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file())
        else {
            return error("Se requiere un binario de prueba");
        };
        *mutex(&self.binario) = Some(ruta);
        json!({"ok":true})
    }

    fn lanzar(
        &self,
        hilo: &str,
        arranque: Arranque,
        emisor: EmisorEventos,
        runtime: &tokio::runtime::Handle,
    ) -> Result<u32, String> {
        #[cfg(test)]
        let binario = mutex(&self.binario).clone();
        #[cfg(not(test))]
        let binario: Option<PathBuf> = None;
        self.supervisor.iniciar_alojado(
            emisor,
            hilo.to_owned(),
            arranque,
            binario.as_deref(),
            runtime,
        )?;
        self.supervisor.pid_hilo(hilo).ok_or("Claude salió durante el arranque".into())
    }
}

fn error(e: impl Into<String>) -> Value {
    json!({"ok":false,"error":e.into()})
}

const PLAZO_CONFIRMACION_SALA: Duration = Duration::from_secs(6);
const ERROR_CONFIRMACION_SALA: &str = "No se confirmó a tiempo el cierre de Claude de sala";

async fn esperar_salida_sala(salida: Option<tokio::sync::watch::Receiver<bool>>) -> Result<(), String> {
    if let Some(mut salida) = salida {
        salida.wait_for(|salio| *salio).await.map_err(|_| ERROR_CONFIRMACION_SALA)?;
    }
    Ok(())
}

async fn confirmar_cierre_sala(
    salida: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(), String> {
    tokio::time::timeout(PLAZO_CONFIRMACION_SALA, esperar_salida_sala(salida))
        .await.map_err(|_| ERROR_CONFIRMACION_SALA.to_owned())?
}

impl NucleoDaemon {
    pub(super) async fn iniciar_claude_sala(self: &Arc<Self>, sala: Arc<super::salas_alojadas::SalaAtada>) -> Result<(), String> {
        let req = json!({"hiloId":sala.hilo,"gen":sala.gen,"proveedor":"claude",
            "arranque":{"cwd":sala.raiz.join("workspace"),"modo":"default","modelo":sala.modelo}});
        let n = self.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || n.iniciar_claude(&req, runtime, Some(sala)).map(|_| ()))
            .await.map_err(|e| e.to_string())?
    }

    pub(super) async fn cerrar_claude_sala(
        self: &Arc<Self>, sala: Arc<super::salas_alojadas::SalaAtada>,
    ) -> Result<(), String> {
        let n = self.clone();

        let cierre = tokio::spawn(async move {
            let _arranque = sala.arranque.lock().await;
            let s = sala.clone();
            let nucleo = n.clone();
            let salida = tokio::task::spawn_blocking(move || {
                let _ciclo = mutex(&nucleo.tareas.ciclo_boveda);
                let sesion = nucleo.claude_alojado.hilo(&s.hilo)
                    .filter(|sesion| sesion.gen == s.gen && sesion.sala.is_some())?;
                nucleo.cerrar_claude(&s.hilo, &sesion)
            }).await.map_err(|_| ERROR_CONFIRMACION_SALA.to_owned())?;
            confirmar_cierre_sala(salida).await?;
            n.retirar_atadura_apagada(&sala);
            Ok(())
        });
        tokio::time::timeout(PLAZO_CONFIRMACION_SALA, cierre)
            .await.map_err(|_| ERROR_CONFIRMACION_SALA)?
            .map_err(|_| ERROR_CONFIRMACION_SALA.to_owned())?
    }

    pub(super) async fn enviar_claude_sala(
        &self, sala: &super::salas_alojadas::SalaAtada, turno: &str, mensaje: &str, adjuntos: &[Imagen],
    ) -> Result<u64, String> {
        let hilo = &sala.hilo;
        let s = self.claude_alojado.hilo(hilo).filter(|s| s.gen == sala.gen).ok_or("Motor de sala no disponible")?;
        let mut eventos = self.bus.suscribir();
        let canal = format!("hilo:{hilo}");
        let _orden = tokio::time::timeout(PLAZO_TURNO_SALA, async {
            loop {
                {
                    let orden = s.orden.lock().await;
                    self.verificar_claude(hilo, &s)?;
                    if mutex(&s.ciclo).turno.is_none() {
                        return Ok::<_, String>(orden);
                    }
                }
                match eventos.recv().await {
                    Ok(e) if e.canal == canal && e.tipo == "terminado" => return Err("El motor de sala terminó".into()),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Err("El bus de la sala se cerró".into()),
                    _ => {}
                }
            }
        }).await.map_err(|_| ERROR_PLAZO_TURNO_SALA)??;
        let desde = mutex(&self.estado).sesiones.get(hilo).map_or(0, |c| c.meta.ultimo_seq);
        self.enviar_claude(hilo, &s, turno, mensaje, mensaje, adjuntos, &Value::Null, &Value::Null).await?;
        Ok(desde)
    }

    pub(super) async fn accion_claude(self: &Arc<Self>, accion: &str, req: Value) -> Value {
        if !self.daemon_propietario {
            return error("DAEMON_NO_PROPIETARIO");
        }
        let r = match accion {
            "motor_iniciar" => {
                let n = self.clone();
                let runtime = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || n.iniciar_claude(&req, runtime, None))
                    .await
                    .unwrap_or_else(|_| Err("Falló el arranque de Claude".into()))
            }
            "motor_detener" => {
                let n = self.clone();
                return tokio::task::spawn_blocking(move || {
                    n.fila_accion("hilo_detener", &req, None)
                })
                .await
                .unwrap_or_else(|_| error("Falló la orden de detener"));
            }
            _ => self.accion_claude_en_hilo(accion, &req).await,
        };
        r.unwrap_or_else(error)
    }

    async fn accion_claude_en_hilo(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
    ) -> Result<Value, String> {
        let hilo = req["hiloId"].as_str().filter(|h| !h.is_empty()).ok_or("Falta hiloId")?;
        let Some(sesion) = self.claude_alojado.hilo(hilo) else {
            return match accion {
                "motor_cerrar" => Ok(json!({"ok":true})),
                "motor_turno_actual" => Ok(json!({"ok":true,"turno":null})),
                _ => Err("MOTOR_NO_ALOJADO".into()),
            };
        };
        if accion == "motor_enviar" && req["encolar"] == true {
            return Ok(self.fila_encolar_desde_motor(hilo, req).await);
        }
        let _orden = sesion.orden.lock().await;
        if accion != "motor_cerrar" && !self.motor_puede_trabajar(hilo) {
            return Err("DAEMON_LOCKED".into());
        }
        match accion {
            "motor_cerrar" => {
                let n = self.clone();
                let (hilo, sesion) = (hilo.to_owned(), sesion.clone());
                let salida = tokio::task::spawn_blocking(move || n.cerrar_claude(&hilo, &sesion))
                    .await
                    .map_err(|_| "Falló el cierre de Claude")?;
                confirmar_cierre_sala(salida).await?;
            }
            "motor_detener_tarea" => {
                let id = req["taskId"].as_str().filter(|id| !id.trim().is_empty()).ok_or("Falta taskId")?;
                self.verificar_claude(hilo, &sesion)?;
                self.claude_alojado.supervisor.detener_tarea(hilo, id).await?;
            }
            "motor_guiar" => {
                self.verificar_claude(hilo, &sesion)?;
                let texto = req["texto"].as_str().ok_or("Falta texto")?;
                let imagenes: Vec<Imagen> = serde_json::from_value(req["imagenes"].clone()).map_err(|e| e.to_string())?;
                let confirmar = self.claude_alojado.supervisor.preparar_guia(hilo, texto, &imagenes, diario::uuid()?)?;

                let ciclo = mutex(&sesion.ciclo);
                if !self.turno_para_guia(req, sesion.gen)? || ciclo.cerrado || ciclo.deteniendo
                    || !ciclo.turno.as_ref().is_some_and(|(id, _)| req["turnoId"] == *id) || !confirmar()
                {
                    return Ok(json!({"ok":true,"nativo":false}));
                }
                return Ok(self.registrar_guia(req, sesion.gen, imagenes.len()));
            }
            "motor_segundo_plano" => {
                self.verificar_claude(hilo, &sesion)?;
                self.claude_alojado.supervisor.segundo_plano(hilo).await?;
            }
            "motor_enviar" => {
                self.verificar_vinculo_motor(req)?;
                if req["gen"].as_u64() != Some(sesion.gen) {
                    return Err("La generación del motor cambió".into());
                }
                let turno =
                    req["turnoId"].as_str().filter(|id| !id.is_empty()).ok_or("Falta turnoId")?;
                let texto = req["texto"].as_str().ok_or("Falta texto")?;
                let adjuntos: Vec<Imagen> =
                    serde_json::from_value(req["adjuntos"].clone()).map_err(|e| e.to_string())?;
                let conv = self.verificar_claude(hilo, &sesion)?;
                let modo = self.modo_alojado(hilo, &conv, &sesion.opciones.modo)?;
                self.claude_alojado
                    .supervisor
                    .configurar(hilo, None, None, Some(modo), None)
                    .await?;
                let (n, h, t, gen) = (self.clone(), hilo.to_owned(), turno.to_owned(), sesion.gen);
                tokio::task::spawn_blocking(move || n.abrir_turno_alojado(&h, &conv, &t, gen))
                    .await
                    .map_err(|_| "Falló el alta del turno")??;
                if let Err(e) = self.enviar_claude(hilo, &sesion, turno, texto, texto, &adjuntos, &req["preguntaVisible"], &Value::Null).await {
                    self.finalizar_claude_turno_fallido(hilo, sesion.gen);
                    return Err(e);
                }
            }
            "motor_turno_actual" => {
                let ciclo = mutex(&sesion.ciclo);
                let turno =
                    ciclo.turno.as_ref().map(|(id, conv)| json!({"turnoId":id,"convId":conv}));
                return Ok(json!({"ok":true,"turno":turno}));
            }
            _ => return Err("Acción de Claude desconocida".into()),
        }
        Ok(json!({"ok":true}))
    }

    fn iniciar_claude(
        self: &Arc<Self>,
        req: &Value,
        runtime: tokio::runtime::Handle,
        sala: Option<Arc<super::salas_alojadas::SalaAtada>>,
    ) -> Result<Value, String> {
        let _boveda = mutex(&self.tareas.ciclo_boveda);
        if req["proveedor"] != "claude" {
            return Err("MOTOR_NO_ALOJADO".into());
        }
        let hilo = req["hiloId"].as_str().filter(|h| !h.trim().is_empty()).ok_or("Falta hiloId")?;
        if !self.motor_puede_trabajar(hilo) {
            return Err("DAEMON_LOCKED".into());
        }
        let gen = req["gen"].as_u64().filter(|g| *g > 0).ok_or("Falta generación")?;
        let meta = self.meta_hilo(hilo).ok_or("Hilo no registrado")?;
        if meta.es_sala != sala.is_some() || sala.as_ref().is_some_and(|s| !self.sala_atada_vigente(s)) {
            return Err("MOTOR_NO_ALOJADO".into());
        }
        let opciones: OpcionesClaude =
            serde_json::from_value(req["arranque"].clone()).map_err(|e| e.to_string())?;
        if !["default", "acceptEdits", "auto", "plan", "dontAsk", "bypassPermissions"]
            .contains(&opciones.modo.as_str())
        {
            return Err("Modo Claude inválido".into());
        }
        let sesion = Arc::new(ClaudeAlojado {
            gen,
            opciones,
            runtime,
            nucleo: Arc::downgrade(self),
            preparacion: req["preparacionId"].as_str().map(str::to_owned),
            sala,
            orden: tokio::sync::Mutex::new(()),
            ciclo: Mutex::new(CicloClaude { conv: meta.conv_id, ..Default::default() }),
        });
        let mut ciclo = mutex(&sesion.ciclo);
        if self.claude_alojado.gen(hilo).is_some() {
            return Err("Este hilo ya tiene una sesión activa".into());
        }
        self.reservar_arranque_alojado(hilo, "claude", gen, &sesion.opciones.cwd,
            ciclo.conv.clone(), req.get("chatId"))?;
        mutex(&self.claude_alojado.hilos).insert(hilo.to_owned(), sesion.clone());
        let r = self.lanzar_claude(hilo, &sesion, &mut ciclo);
        if r.is_err() {
            self.retirar_claude(hilo, &sesion, &mut ciclo, false);
        }
        r.map(|pid| json!({"ok":true,"pid":pid,"gen":gen}))
    }

    fn lanzar_claude(
        self: &Arc<Self>,
        hilo: &str,
        sesion: &Arc<ClaudeAlojado>,
        ciclo: &mut CicloClaude,
    ) -> Result<u32, String> {
        let opciones = &sesion.opciones;
        let modo = self.modo_alojado(hilo, &ciclo.conv, &opciones.modo)?;
        let mut extra = opciones.extra.clone();
        let mut env = Zeroizing::new(Vec::new());
        let mut mcp_cfg = None;
        let mut red_sala = None;
        if let Some(s) = &sesion.sala {
            if *s.plazo_apagado.borrow() || !self.sala_atada_vigente(s) || !self.motor_puede_trabajar(hilo) {
                return Err("Publicación de sala cancelada".into());
            }
            let proxy = *self.puerto_proxy_sala.borrow();
            if proxy == 0 {
                return Err("Proxy de sala no disponible".into());
            }
            let socket_mcp = self.run_dir().join("daemon.sock");
            let ruta = self.config_mcp_sala(s, &socket_mcp)?;
            extra.extend([
                "--mcp-config".into(), ruta.to_string_lossy().into_owned(), "--strict-mcp-config".into(),
                "--setting-sources".into(), String::new(), "--disallowedTools".into(),
                "Bash,Edit,Write,MultiEdit,NotebookEdit,NotebookRead,Read,Glob,Grep,LS,Task,Agent,WebFetch,WebSearch,TodoWrite,Skill,SlashCommand".into(),
                "--allowedTools".into(),
                "mcp__sala__listar_aportes,mcp__sala__leer_aporte,mcp__sala__consultar_main,mcp__sala__entregar_hallazgo".into(),
                "--append-system-prompt".into(), s.instrucciones.clone(),
            ]);
            red_sala = Some(RedClaudeSala {
                raiz: s.raiz.clone(), proxy, socket_mcp: socket_mcp.clone(), socket_daemon: socket_mcp, plazo_local: None,
            });
            mcp_cfg = Some(ruta);
        }
        if let Some(id) = &sesion.preparacion {
            let (config, preparado) = self.configuracion_motor_alojado(hilo, sesion.gen, id)?;
            extra.extend([
                "--mcp-config".into(),
                config.to_str().ok_or("Ruta MCP inválida")?.into(),
            ]);
            env = preparado;
        }
        if let Some((_, token)) = env.iter().find(|(k, _)| k == "GESTOR_HILO_TOKEN") {
            let mut req = json!({"reemplazar":false,"tokens":[{"hiloId":hilo,"token":token}]});
            let r = self.registrar_tokens_hilo(&req, Some(std::process::id()));
            if let Some(Value::String(mut token)) =
                req["tokens"][0].as_object_mut().and_then(|m| m.remove("token"))
            {
                token.zeroize();
            }
            r?;
        }
        env.extend([
            ("GESTOR_HILO".into(), hilo.into()),
            ("MCP_TOOL_TIMEOUT".into(), "86400000".into()),
        ]);
        let (reanudar, bifurcar) = if ciclo.intento == 0 {
            (opciones.reanudar.clone(), opciones.bifurcar)
        } else {
            (ciclo.sesion.clone().or_else(|| opciones.reanudar.clone()), false)
        };
        let arranque = Arranque {
            cwd: opciones.cwd.clone(),
            reanudar,
            bifurcar,
            modelo: opciones.modelo.clone(),
            modo,
            esfuerzo: opciones.esfuerzo.clone(),
            rapido: opciones.rapido,
            extra,
            env: std::mem::take(&mut *env),
            mcp_cfg: mcp_cfg.clone(),
            sala_id_sandbox: sesion.sala.as_ref().map(|s| s.id.clone()),
            red_sala,
        };
        let (n, s, h) = (Arc::downgrade(self), Arc::downgrade(sesion), hilo.to_owned());
        ciclo.saludo = false;
        ciclo.sesion_confirmada = false;
        let intento = ciclo.intento;
        let emisor = EmisorEventos::desde_fn(move |tipo, payload| {
            if let (Some(n), Some(s)) = (n.upgrade(), s.upgrade()) {
                match tipo {
                    "claude_catalogo" => {
                        {
                            let mut c = mutex(&s.ciclo);
                            if c.intento == intento && c.pid.is_some() && !c.cerrado {
                                c.saludo = true;
                            }
                        }

                        n.emisor().emitir_valor("claude_catalogo", payload);
                    }
                    "hilo" => n.evento_claude(&h, &s, payload),
                    "claude_sala_salida_confirmada" => n.salida_claude_sala_confirmada(&h, &s),
                    _ => {}
                }
            }
        });
        let pid = self.claude_alojado.lanzar(hilo, arranque, emisor, &sesion.runtime).inspect_err(|_| {
            if let Some(ruta) = mcp_cfg { let _ = std::fs::remove_file(ruta); }
        })?;
        ciclo.pid = Some(pid);
        ciclo.inicio = Some(Instant::now());
        self.registrar_proceso(&format!("claude:{hilo}"), pid, "Claude alojado");
        if let Some(id) = &sesion.preparacion {
            self.vincular_boletos_motor(id, pid)?;
        }
        let mut g = mutex(&self.estado);
        let cont = g
            .sesiones
            .entry(hilo.to_owned())
            .or_insert_with(|| ContenedorSesion::nueva(hilo, "claude", &opciones.cwd));
        if cont.gen != Some(sesion.gen) {
            cont.sesion_motor.clear();
        }
        cont.gen = Some(sesion.gen);
        cont.alojada = true;
        cont.conv_espacio.clone_from(&ciclo.conv);
        cont.turno = TurnoMotor::default();
        cont.meta.pid_hijo = Some(pid);
        cont.meta.proveedor = "claude".into();
        cont.meta.cwd = opciones.cwd.clone();
        cont.meta.estado = "activo".into();
        drop(g);
        self.observar_alta(hilo,sesion.gen,pid);
        Ok(pid)
    }

    fn continuacion_claude(
        &self, hilo: &str, sesion: &ClaudeAlojado, ciclo: &mut CicloClaude,
    ) -> Option<String> {
        if sesion.sala.is_some() || self.es_hilo_dag(hilo) || ciclo.deteniendo
            || ciclo.turno.is_some() || ciclo.pid.is_none() || self.claude_alojado.gen(hilo) != Some(sesion.gen)
        {
            return None;
        }
        let nativa = ciclo.sesion.as_deref().filter(|id| !id.is_empty())?;
        let meta = self.meta_hilo(hilo)?;
        let mut g = mutex(&self.estado);
        if g.apagando || g.bloqueado && g.politica_bloqueo != "continuidad_segura" {
            return None;
        }
        let s = g.sesiones.get_mut(hilo)?;
        if !s.alojada || s.gen != Some(sesion.gen) || s.meta.pid_hijo != ciclo.pid
            || s.meta.proveedor != "claude" || s.sesion_motor != nativa || meta.conv_id != ciclo.conv
            || s.conv_espacio != ciclo.conv || meta.chat_id.is_some() && meta.chat_id != s.chat_id
            || s.turno.pregunta.is_some() || s.turno.compactacion_manual.is_some()
        {
            return None;
        }
        let id = self.abrir_continuacion(s, sesion.gen).ok()?;
        ciclo.turno = Some((id.clone(), ciclo.conv.clone()));
        Some(id)
    }

    fn evento_claude(
        self: &Arc<Self>,
        hilo: &str,
        sesion: &Arc<ClaudeAlojado>,
        mut payload: Value,
    ) {
        let mut ciclo = mutex(&sesion.ciclo);
        if ciclo.cerrado {
            return;
        }
        let tipo = payload["ev"]["tipo"].as_str().unwrap_or("");
        if let Some(sala) = &sesion.sala {
            if *sala.plazo_apagado.borrow() {
                return;
            }
            if tipo == "terminado" && payload["ev"]["plazo_apagado"] == true {
                ciclo.turno = None;
                sala.plazo_apagado.send_replace(true);
                payload["gen"] = json!(sesion.gen);
                payload["alojado"] = json!(true);
                self.emisor().emitir_valor("hilo", payload);
                return;
            }
        }

        let mut continuacion = None;
        if tipo == "iniciado" {
            let nativa = payload["ev"]["session_id"].as_str();
            ciclo.puede_continuar &= ciclo.sesion.as_deref() == nativa;
            ciclo.sesion = nativa.map(str::to_owned);
            ciclo.sesion_confirmada = nativa.is_some_and(|id| !id.is_empty());
        } else if tipo == "turno" {
            ciclo.puede_continuar = ciclo.turno.is_some() && !ciclo.deteniendo;
            ciclo.turno = None;
            ciclo.deteniendo = false;
        } else if tipo == "terminado" {
            ciclo.puede_continuar = false;
            ciclo.pid = None;
            ciclo.turno = None;
            self.quitar_proceso(&format!("claude:{hilo}"));
        } else if ciclo.puede_continuar && (matches!(tipo, "pensando" | "texto_inicio" | "herramienta")
            || tipo == "texto" && payload["ev"]["delta"].as_str().is_some_and(|t| !t.is_empty()))
        {
            ciclo.puede_continuar = false;
            continuacion = self.continuacion_claude(hilo, sesion, &mut ciclo);
        }
        let termino = tipo == "terminado";
        let proxy_revocado = payload["ev"]["detalle"] == crate::motor::claude::SALA_PROXY_REVOCADO;
        payload["gen"] = json!(sesion.gen);
        payload["alojado"] = json!(true);
        self.emisor().emitir_valor("hilo", payload);
        if let Some(id) = continuacion {
            self.bus.publicar("orquestacion", "turno_motor",
                json!({"hiloId":hilo,"turnoId":id,"convId":ciclo.conv,"gen":sesion.gen}));
            self.emitir_cola_durable(hilo, None);
        }
        if !termino {
            return;
        }
        if ciclo.deteniendo || ciclo.cerrando_sala || !self.puede_relanzar_motor_alojado()
            || (sesion.sala.is_some()
                && (*self.puerto_proxy_sala.borrow() == 0
                    || proxy_revocado))
        {
            self.retirar_claude(hilo, sesion, &mut ciclo, false);
            return;
        }
        if ciclo
            .inicio
            .is_some_and(|i| i.elapsed() >= self.claude_alojado.vigilancia.ventana_estable)
        {
            ciclo.intento = 0;
        }
        self.aviso_claude(hilo, "caida_detectada", ciclo.intento, 0);
        let (n, s, h) = (Arc::downgrade(self), Arc::downgrade(sesion), hilo.to_owned());
        sesion.runtime.spawn(async move {
            if let (Some(n), Some(s)) = (n.upgrade(), s.upgrade()) {
                n.relanzar_claude(h, s).await;
            }
        });
    }

    fn salida_claude_sala_confirmada(&self, hilo: &str, sesion: &ClaudeAlojado) {
        let mut ciclo = mutex(&sesion.ciclo);
        if !ciclo.cerrado && sesion.sala.as_ref().is_some_and(|sala| *sala.plazo_apagado.borrow()) {
            ciclo.pid = None;
            self.retirar_claude(hilo, sesion, &mut ciclo, false);
        }
    }

    async fn relanzar_claude(self: &Arc<Self>, hilo: String, sesion: Arc<ClaudeAlojado>) {
        loop {
            let (intento, espera) = {
                let mut ciclo = mutex(&sesion.ciclo);
                if ciclo.cerrado {
                    return;
                }
                let vigilancia = &self.claude_alojado.vigilancia;
                if !self.puede_relanzar_motor_alojado() || ciclo.intento >= vigilancia.max_reintentos {
                    self.aviso_claude(&hilo, "agotado", ciclo.intento, 0);
                    self.retirar_claude(&hilo, &sesion, &mut ciclo, false);
                    return;
                }
                ciclo.intento += 1;
                (ciclo.intento, backoff_ms(vigilancia, ciclo.intento))
            };
            self.aviso_claude(&hilo, "reintentando", intento, espera);
            tokio::time::sleep(Duration::from_millis(espera)).await;
            let (n, s, h) = (self.clone(), sesion.clone(), hilo.clone());
            let recuperado = tokio::task::spawn_blocking(move || {
                let _boveda = mutex(&n.tareas.ciclo_boveda);
                let mut ciclo = mutex(&s.ciclo);
                if ciclo.cerrado {
                    return true;
                }
                if !n.puede_relanzar_motor_alojado() {
                    n.retirar_claude(&h, &s, &mut ciclo, false);
                    return true;
                }
                if n.lanzar_claude(&h, &s, &mut ciclo).is_ok() {
                    n.aviso_claude(&h, "recuperado", intento, espera);
                    true
                } else if ciclo.pid.is_some() {
                    n.retirar_claude(&h, &s, &mut ciclo, false);
                    n.aviso_claude(&h, "agotado", intento, 0);
                    true
                } else {
                    false
                }
            })
            .await
            .unwrap_or(true);
            if recuperado {
                return;
            }
        }
    }

    pub(super) fn puede_relanzar_motor_alojado(&self) -> bool {
        let g = mutex(&self.estado);
        !self.detener.load(Ordering::Acquire)
            && !g.apagando
            && (!g.bloqueado || g.politica_bloqueo == "continuidad_segura" && g.dek.is_some())
    }

    fn aviso_claude(&self, hilo: &str, evento: &str, intento: u32, espera: u64) {
        self.publicar_aviso_motor(hilo, json!({
            "sesionId":hilo,"proveedor":"claude","evento":evento,"intento":intento,"backoffMs":espera,"ts":ahora_ms()
        }));
    }

    fn retirar_claude(
        &self,
        hilo: &str,
        s: &ClaudeAlojado,
        ciclo: &mut CicloClaude,
        emitir_cierre: bool,
    ) {
        ciclo.cerrado = true;
        let pgid = ciclo.pid.take();
        self.claude_alojado.supervisor.cerrar(hilo);
        if let Some(p) = pgid {
            sistema::matar_grupo_proceso(p, true);
        }
        self.quitar_proceso(&format!("claude:{hilo}"));
        self.liberar_hilo(hilo, Some(s.gen), Some(u64::from(std::process::id())), false, None);
        if emitir_cierre && !s.sala.as_ref().is_some_and(|sala| *sala.plazo_apagado.borrow()) {
            self.publicar_evento_motor_con_origen(
                hilo,
                s.gen,
                &token_nuevo_hex(),
                &json!({"tipo":"terminado"}),
                true,
            );
        }
        mutex(&self.claude_alojado.hilos).remove(hilo);
        if pgid.is_none() {
            if let Some(sala) = &s.sala {
                self.retirar_atadura_apagada(sala);
            }
        }
    }

    fn cerrar_claude(
        &self, hilo: &str, s: &ClaudeAlojado,
    ) -> Option<tokio::sync::watch::Receiver<bool>> {
        let mut ciclo = mutex(&s.ciclo);
        if ciclo.cerrado {
            return None;
        }
        if let Some(salida) = self.claude_alojado.supervisor.apagar_sala(hilo) {
            ciclo.cerrando_sala = true;
            return Some(salida);
        }
        self.retirar_claude(hilo, s, &mut ciclo, true);
        None
    }

    pub(super) fn cerrar_claudes_alojados(&self, emitir_cierre: bool) {
        let hilos = mutex(&self.claude_alojado.hilos).clone();
        for (hilo, sesion) in hilos {
            let mut ciclo = mutex(&sesion.ciclo);
            if !ciclo.cerrado {
                self.retirar_claude(&hilo, &sesion, &mut ciclo, emitir_cierre);
            }
        }
    }

    pub(super) fn conversacion_claude(&self, hilo: &str, anterior: &str, nueva: Option<&str>) {
        let Some(s) = self.claude_alojado.hilo(hilo) else {
            return;
        };
        let mut c = mutex(&s.ciclo);
        if c.cerrado || c.conv != anterior {
            return;
        }
        if anterior.is_empty() {
            if let Some(conv) = nueva {
                c.conv = conv.to_owned();
                return;
            }
        }
        self.retirar_claude(hilo, &s, &mut c, true);
    }

    pub(super) fn modo_alojado(&self, hilo: &str, conv: &str, solicitado: &str) -> Result<String, String> {
        let m = self
            .meta_hilo(hilo)
            .filter(|m| m.conv_id == conv)
            .ok_or("La conversación del hilo cambió")?;
        if m.es_sala {
            return self.sala_del_hilo(hilo).filter(|s| self.sala_atada_vigente(s))
                .map(|_| "default".into()).ok_or("Atadura de sala inválida".into());
        }
        if m.forzar_sin_bypass_http || m.webhook_restringido {
            return Ok("plan".into());
        }
        let efectivo = modo_efectivo(&m);
        if !m.modo.is_empty() && nivel_modo(&efectivo) < nivel_modo(solicitado) {
            return Ok(efectivo);
        }
        if !m.modo_techo.is_empty() && nivel_modo(&m.modo_techo) < nivel_modo(solicitado) {
            return Ok(m.modo_techo);
        }
        Ok(solicitado.into())
    }

    fn verificar_claude(&self, hilo: &str, sesion: &ClaudeAlojado) -> Result<String, String> {
        if !self.motor_puede_trabajar(hilo) {
            return Err("DAEMON_LOCKED".into());
        }
        let ciclo = mutex(&sesion.ciclo);
        if ciclo.cerrado || ciclo.cerrando_sala || ciclo.pid.is_none()
            || sesion.sala.as_ref().is_some_and(|sala| *sala.plazo_apagado.borrow())
        {
            return Err("Claude no tiene un proceso listo".into());
        }
        if !self.meta_hilo(hilo).is_some_and(|m| m.conv_id == ciclo.conv && m.es_sala == sesion.sala.is_some())
            || sesion.sala.as_ref().is_some_and(|s| !self.sala_atada_vigente(s)) {
            return Err("La conversación del hilo cambió".into());
        }
        Ok(ciclo.conv.clone())
    }

    async fn enviar_claude(
        &self,
        hilo: &str,
        sesion: &ClaudeAlojado,
        turno: &str,
        pregunta: &str,
        texto: &str,
        adjuntos: &[Imagen],
        visible: &Value,
        vinculo: &Value,
    ) -> Result<(), String> {
        let conv = self.verificar_claude(hilo, sesion)?;
        let (registrada, pid_consulta) = {
            let mut ciclo = mutex(&sesion.ciclo);
            if ciclo.cerrado || ciclo.pid.is_none() || ciclo.conv != conv {
                return Err("El turno de Claude ya no está disponible".into());
            }
            if sesion.sala.is_some() && ciclo.turno.as_ref().is_some_and(|(id, _)| id != turno) {
                return Err("TURNO_DESTINO_OCUPADO".into());
            }
            let pid_consulta = if vinculo["pidClaude"].is_number() {
                let pid = ciclo.pid.ok_or("El proceso de Claude terminó")?;
                let meta = self.meta_hilo(hilo).ok_or("Rol de Claude no registrado")?;
                let nativa = vinculo["sesionMotor"].as_str().ok_or("Falta la sesión de Claude")?;
                let preparada = if nativa.is_empty() {
                    ciclo.admite_primera_consulta(&sesion.opciones)
                } else {
                    ciclo.sesion_confirmada && ciclo.sesion.as_deref() == Some(nativa)
                };
                if !preparada || vinculo["gen"] != sesion.gen || vinculo["pidClaude"] != pid
                    || !meta.proveedor.is_empty() && meta.proveedor != "claude"
                    || !meta.es_nodo_flujo || meta.es_sala || modo_efectivo(&meta) == "plan"
                    || meta.conv_id != conv || vinculo["chatId"].as_str() != meta.chat_id.as_deref()
                    || vinculo["flujoId"] != meta.flujo_id || vinculo["rol"].as_str() != meta.rol.as_deref()
                    || !meta.session_id.is_empty() && meta.session_id != nativa
                {
                    return Err("Cambió la identidad del rol de Claude".into());
                }
                Some(pid)
            } else { None };
            let mut estado = self.estado_para_envio(hilo)?;
            if !self.motor_interno_permitido(&estado, hilo) {
                return Err("DAEMON_LOCKED".into());
            }
            let cont = estado.sesiones.get_mut(hilo).filter(|c| c.gen == Some(sesion.gen))
                .ok_or("La generación del motor cambió")?;
            if pid_consulta.is_some() && (vinculo["chatId"].as_str() != cont.chat_id.as_deref()
                || vinculo["sesionMotor"] != cont.sesion_motor || cont.conv_id() != conv)
            {
                return Err("Cambió el vínculo de Claude".into());
            }

            let nueva = cont.turno.pregunta.as_ref().is_none_or(|p| p.turno_id != turno);
            if nueva {
                cont.turno.pregunta = Some(PreguntaTurno::nueva(turno, cont.conv_id(), pregunta, visible, adjuntos.len()));
            }
            ciclo.puede_continuar = false;
            ciclo.primer_envio = true;
            ciclo.turno = Some((turno.into(), conv.clone()));
            (nueva, pid_consulta)
        };
        self.bus.publicar(
            "orquestacion",
            "turno_motor",
            json!({"hiloId":hilo,"turnoId":turno,"convId":conv}),
        );
        let supervisor = &self.claude_alojado.supervisor;
        let resultado = match pid_consulta {
            Some(pid) => supervisor.enviar_consulta(hilo, pid, texto, adjuntos).await,
            None => supervisor.enviar(hilo, texto, adjuntos).await,
        };
        if resultado.is_ok() && registrada { self.turno_aceptado(hilo, sesion.gen, turno); }
        if resultado.is_err() && registrada {
            let mut estado = mutex(&self.estado);
            if let Some(cont) = estado.sesiones.get_mut(hilo).filter(|c| c.gen == Some(sesion.gen)) {
                if cont.turno.pregunta.as_ref().is_some_and(|p| p.turno_id == turno) {
                    cont.turno.pregunta = None;
                }
            }
        }
        resultado
    }

    fn finalizar_claude_turno_fallido(&self, hilo: &str, gen: u64) {
        self.publicar_evento_motor_con_origen(
            hilo,
            gen,
            &token_nuevo_hex(),
            &json!({"tipo":"turno","ok":false}),
            true,
        );
    }

    pub(super) fn enviar_orden_claude(&self, orden: &Value) -> Option<Result<(), String>> {
        let hilo = orden["hilo"].as_str()?;
        let sesion = self.claude_alojado.hilo(hilo)?;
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
        let (n, h, o, s) = (sesion.nucleo.clone(), hilo.to_owned(), orden.clone(), sesion.clone());
        sesion.runtime.spawn(async move {
            if let Some(n) = n.upgrade() {
                n.atender_orden_claude(&h, &s, o).await;
            }
        });
        Some(Ok(()))
    }

    async fn atender_orden_claude(
        self: &Arc<Self>,
        hilo: &str,
        sesion: &ClaudeAlojado,
        orden: Value,
    ) {
        let _orden = sesion.orden.lock().await;
        let Some(id) = orden["ordenId"].as_str() else {
            return;
        };
        let tipo = orden["tipo"].as_str().unwrap_or("");
        if tipo == "orden_estado" {
            let n = self.clone();
            let req = json!({"ordenId":id,"estado":"sin_historial"});
            let _ = tokio::task::spawn_blocking(move || {
                n.fila_accion("orden_estado_respuesta", &req, None)
            })
            .await;
            return;
        }
        let (n, id_orden) = (self.clone(), id.to_owned());
        if !tokio::task::spawn_blocking(move || n.recibir_orden_alojada(&id_orden))
            .await
            .is_ok_and(|r| r)
        {
            return;
        }
        let resultado = self.ejecutar_orden_claude(hilo, sesion, tipo, &orden).await;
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

    async fn ejecutar_orden_claude(
        self: &Arc<Self>,
        hilo: &str,
        sesion: &ClaudeAlojado,
        tipo: &str,
        orden: &Value,
    ) -> Result<(), String> {
        if tipo == "cancelar_forzada" {
            return confirmar_cierre_sala(self.cerrar_claude(hilo, sesion)).await;
        }
        let conv = self.verificar_claude(hilo, sesion)?;
        let supervisor = &self.claude_alojado.supervisor;
        match tipo {
            "enviar" => {
                if orden["convId"] != conv {
                    return Err("La conversación del hilo cambió".into());
                }
                let modo = self.modo_alojado(
                    hilo,
                    &conv,
                    orden["config"]["modo"].as_str().unwrap_or(&sesion.opciones.modo),
                )?;
                supervisor.configurar(hilo, None, None, Some(modo), None).await?;
                let pregunta = orden["mensaje"].as_str().unwrap_or("");
                let mut texto = pregunta.to_owned();
                let mut adjuntos = Vec::new();
                for item in orden["adjuntos"].as_array().into_iter().flatten() {
                    if let Ok(imagen) = serde_json::from_value(item.clone()) {
                        adjuntos.push(imagen);
                    } else if let Some(ruta) = item["ruta"].as_str() {
                        texto.push_str(&format!("\n[Adjunto] {ruta}"));
                    }
                }
                let turno = orden["turnoId"].as_str().ok_or("Falta turnoId")?;
                self.enviar_claude(hilo, sesion, turno, pregunta, &texto, &adjuntos, &orden["preguntaVisible"], &orden["soloMotorAlojado"]).await
            }
            "cancelar" => {
                mutex(&sesion.ciclo).deteniendo = true;
                supervisor.interrumpir(hilo).await
            }
            "responder_permiso" => {
                let id = orden["requestId"].as_str().ok_or("Falta requestId")?;
                let decision =
                    serde_json::from_value(orden["decision"].clone()).map_err(|e| e.to_string())?;
                supervisor.responder_permiso(hilo, id, decision).await
            }
            "aplicar_modelo" => {
                let spec = &orden["spec"];
                if spec["proveedor"].as_str().is_some_and(|p| !p.is_empty() && p != "claude") {
                    return Err("Cambiar de proveedor requiere un relevo de sesión".into());
                }
                let modo =
                    spec["modo"].as_str().map(|m| self.modo_alojado(hilo, &conv, m)).transpose()?;
                supervisor
                    .configurar(
                        hilo,
                        spec["modelo"].as_str().map(str::to_owned),
                        spec["esfuerzo"].as_str().map(str::to_owned),
                        modo,
                        spec["rapido"].as_bool(),
                    )
                    .await
            }
            _ => Err("Orden desconocida".into()),
        }
    }
}
