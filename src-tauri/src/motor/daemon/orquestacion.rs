//! Orden de turnos y cierre de tareas.

use super::*;

pub(super) type PuertoMotor = Arc<dyn Fn(Value) -> Result<(), String> + Send + Sync>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Consulta {
    #[serde(default)]
    efimera: bool,
    consulta_id: String,
    origen: String,
    destino: String,
    pregunta: String,
    flujo_origen: String,
    flujo_destino: String,
    estado: String,
    respuesta: Option<String>,
    profundidad: u8,
    #[serde(default)]
    creada_en: u64,
    terminada_en: Option<u64>,
}

impl Consulta {
    fn terminar(&mut self, estado: &str) {
        self.estado = estado.into();
        self.terminada_en = Some(ahora_ms());
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mensaje {
    item_id: String,
    mensaje: String,
    adjuntos: Value,
    consulta_id: Option<String>,
    #[serde(default)]
    conv_id: String,
    #[serde(default)]
    vinculo_preparado: Option<Value>,
}

pub(super) struct Entrega {
    id: String,
    gen: u64,
    chat_id: Option<String>,
    mensaje: Mensaje,
    confirmada: bool,
}

impl Entrega {
    fn acuse(&self) -> Value {
        json!({"itemId":self.mensaje.item_id,"chatId":self.chat_id,
            "convId":self.mensaje.conv_id,"gen":self.gen})
    }
}

struct ArranqueConsulta {
    proveedor: String,
    gen: Option<u64>,
    registrada: bool,
    hilo: String,
    conv: String,
    chat: String,
    sesion: String,
    flujo: String,
    rol: Option<String>,
    limite: Instant,
    arranque_confirmado: bool,
}

impl ArranqueConsulta {
    fn conversacion(&self) -> &str {
        if !self.conv.is_empty() {
            &self.conv
        } else if !self.sesion.is_empty() {
            &self.sesion
        } else {
            &self.chat
        }
    }
}

#[derive(Default)]
pub(super) struct EstadoOrquestacion {
    consultas: HashMap<String, Consulta>,
    colas: HashMap<String, VecDeque<Mensaje>>,
    colas_pausadas: HashSet<String>,
    en_curso: HashMap<String, Entrega>,
    directos: HashMap<String, String>,
    modelos: HashMap<String, Value>,
    aplicando: HashMap<String, String>,
    arranques_consulta: HashMap<String, ArranqueConsulta>,
}

#[derive(Default)]
pub(super) struct Orquestacion {
    estado: Mutex<EstadoOrquestacion>,
    pub(super) puerto: Mutex<Option<PuertoMotor>>,
    ordenes: Mutex<VecDeque<Value>>,
    ultima_poda: AtomicU64,
}

fn error(e: impl Into<String>) -> Value { json!({"ok":false,"error":e.into()}) }

const MAX_ACTIVOS_FLUJO: usize = 6;
const CUPO_FLUJO: &str = "El flujo ya tiene seis agentes trabajando. Espera a que termine uno antes de asignar otro.";

fn hay_cupo_flujo(
    flujo: &str,
    hilos: &HashMap<String, MetaHilo>,
    estado: &EstadoDaemon,
    orq: &EstadoOrquestacion,
) -> bool {
    if flujo.is_empty() { return true; }
    let activos = estado.sesiones.iter().filter(|(id, s)| {
        (s.turno.pregunta.is_some() || s.turno.compactando_desde.is_some())
            && hilos.get(*id).is_some_and(|h| h.es_nodo_flujo && h.flujo_id == flujo)
    }).count();
    let consultas = orq.consultas.values().filter(|c| {
        c.efimera && c.flujo_destino == flujo && c.estado == "en_curso"
    }).count();
    activos + consultas < MAX_ACTIVOS_FLUJO
}

impl NucleoDaemon {
    pub(super) fn estado_para_envio(&self, hilo: &str) -> Result<std::sync::MutexGuard<'_, EstadoDaemon>, String> {
        let hilos = mutex(&self.hilos);
        let estado = mutex(&self.estado);
        if estado.sesiones.get(hilo).is_some_and(|s| s.turno.cierre.is_some()) {
            return Err("Cierre de turno pendiente de confirmar".into());
        }
        if let Some(m) = hilos.get(hilo).filter(|h| h.es_nodo_flujo && !h.flujo_id.is_empty()) {
            let ya_ocupado = estado.sesiones.get(hilo).is_some_and(|s| s.turno.pregunta.is_some());
            if !ya_ocupado && !hay_cupo_flujo(&m.flujo_id, &hilos, &estado, &mutex(&self.orquestacion.estado)) {
                return Err(CUPO_FLUJO.into());
            }
        }
        Ok(estado)
    }

    pub(super) fn consulta_pendiente_del_rol(&self, hilo: &str) -> bool {
        let g = mutex(&self.orquestacion.estado);
        g.consultas.values().any(|c| (c.origen == hilo || c.destino == hilo)
            && matches!(c.estado.as_str(), "enviada" | "en_curso"))
    }
}

impl NucleoDaemon {
    pub(super) fn podar_consultas(&self, ahora: u64) {
        const RETENCION_MS: u64 = 24 * 60 * 60 * 1000;
        self.orquestacion.ultima_poda.store(ahora,Ordering::Relaxed);
        mutex(&self.orquestacion.estado).consultas.retain(|_, c| {
            c.terminada_en.is_none_or(|fin| ahora.saturating_sub(fin) < RETENCION_MS)
        });
    }

    pub(super) fn consultas_abiertas(&self) -> Vec<Value> {
        if self.esta_bloqueado() { return Vec::new(); }
        mutex(&self.orquestacion.estado).consultas.values()
            .filter(|c| matches!(c.estado.as_str(), "enviada" | "en_curso"))
            .map(|c| json!(c)).collect()
    }

    pub(super) fn invalidar_cola(&self, hilo: &str) {
        let mut g = mutex(&self.orquestacion.estado);
        g.colas.remove(hilo);
        g.colas_pausadas.remove(hilo);
        g.en_curso.remove(hilo);
        g.directos.remove(hilo);
        g.modelos.remove(hilo);
        g.aplicando.remove(hilo);
        for c in g.consultas.values_mut().filter(|c| (c.origen == hilo || c.destino == hilo)
            && matches!(c.estado.as_str(), "enviada" | "en_curso")) {
            c.terminar("cancelada");
            self.evento_consulta(c);
        }
    }

    pub(super) fn adoptar_conversacion_cola(&self, hilo: &str, conv: &str) {
        let mut g = mutex(&self.orquestacion.estado);
        for m in g.colas.get_mut(hilo).into_iter().flatten() {
            if m.conv_id.is_empty() { m.conv_id = conv.to_owned(); }
        }
        if let Some(e) = g.en_curso.get_mut(hilo).filter(|e| e.mensaje.conv_id.is_empty()) {
            e.mensaje.conv_id = conv.to_owned();
            let mut ordenes = mutex(&self.orquestacion.ordenes);
            for o in ordenes.iter_mut().filter(|o| o["hilo"] == hilo && o["turnoId"] == e.id && o["convId"] == "") {
                o["convId"] = json!(conv);
            }
        }
    }

    pub(super) fn validar_colas_registradas(&self, hilos: &HashMap<String, MetaHilo>, reemplazar: bool) {
        let mut g = mutex(&self.orquestacion.estado);
        g.colas.retain(|id, cola| {
            let Some(meta) = hilos.get(id) else { return !reemplazar; };
            if !meta.conv_id.is_empty() { cola.retain(|m| m.conv_id == meta.conv_id); }
            !cola.is_empty()
        });
    }
    pub fn registrar_puerto_motor(&self, puerto: PuertoMotor) {
        *mutex(&self.orquestacion.puerto) = Some(puerto);
    }

    pub(super) fn tiene_motor_de_entrega(&self, hilo: &str) -> bool {
        self.gen_alojado(hilo).is_some()
            || mutex(&self.propietarios_hilo).get(hilo).is_some_and(|p| p.vive())
            || mutex(&self.orquestacion.puerto).is_some()
    }

    pub(super) fn ordenar_motor(&self, mut orden: Value) -> Result<(), String> {
        if self.diario().is_some() && orden["ordenId"].is_null() && orden["consultaId"].is_string() {
            return self.ordenar_consulta_durable(orden);
        }
        let solo_alojado = !orden["soloMotorAlojado"].is_null();
        if solo_alojado {
            self.verificar_vinculo_motor(&json!({"hiloId":orden["hilo"],"vinculo":orden["soloMotorAlojado"]}))?;
        } else {
            let puerto = mutex(&self.orquestacion.puerto).clone();
            if let Some(puerto) = puerto { return puerto(orden); }
        }
        if orden["tipo"] == "cancelar_flujo" && self.cancelar_dag_por_orden(&orden) {
            return Ok(());
        }
        if let Some(r) = self.enviar_orden_claude(&orden) { return r; }
        if let Some(r) = self.enviar_orden_codex(&orden) { return r; }
        if let Some(r) = self.enviar_orden_acp(&orden) { return r; }
        if solo_alojado { return Err("MOTOR_NO_ALOJADO".into()); }
        let hilo = orden["hilo"].as_str().ok_or("Falta hilo de destino")?;
        let dueño=mutex(&self.propietarios_hilo).get(hilo).cloned().filter(|p|p.vive());
        if let Some(dueño)=dueño {
            orden["pid"]=json!(dueño.pid);
            orden["inicioProceso"]=json!(dueño.inicio_proceso);
            orden["propietarioGen"]=json!(dueño.generacion);
        } else if matches!(orden["tipo"].as_str(),Some("cancelar_flujo"|"orden_estado"|"consulta_efimera")) {
            let (pid,inicio)=self.receptor_pid().ok_or("El receptor del motor no está disponible")?;
            orden["pid"]=json!(pid);
            orden["inicioProceso"]=json!(inicio);
        } else {
            return Err("El hilo destino no tiene un motor vivo".into());
        }
        let mut ordenes = mutex(&self.orquestacion.ordenes);
        if ordenes.len() >= 256 { return Err("El puerto del motor está ocupado".into()); }
        ordenes.push_back(orden);
        Ok(())
    }

    pub(super) fn ordenes_compatibles(&self, pid: Option<u32>, acepta_lote: bool) -> Value {
        let Some(pid) = pid else { return error("Proceso de motor no verificado"); };

        let requiere_diario = {
            let estado = mutex(&self.estado);
            if estado.bloqueado {
                return json!({"ok":false,"error":"DAEMON_LOCKED","instanciaDaemon":self.instancia_proceso});
            }
            estado.dek.is_none()
        };
        let epoca=self.diario().and_then(|d|d.estado().ok()).map(|x|x["epocaClave"].clone());
        let registrado=self.receptor().is_some();
        let inicio = ffi::inicio_proceso(pid);
        let mut ordenes = mutex(&self.orquestacion.ordenes);
        if !acepta_lote && ordenes.iter().any(|o| o["pid"] == pid && o["c12"].is_object()) {
            return error("C12_INCOMPATIBLE: actualiza el receptor de órdenes");
        }
        let mut salida = Vec::new();
        ordenes.retain(|o| {
            if o["pid"].as_u64() == Some(u64::from(pid)) {
                if o["epocaClave"].is_u64() && !registrado { return true; }
                if o["inicioProceso"].as_u64() == inicio && inicio.is_some() { salida.push(o.clone()); }
                false
            } else {
                true
            }
        });
        drop(ordenes);
        json!({"ok":true,"ordenes":salida,"epocaClave":epoca,"registrarReceptor":epoca.is_some()&&!registrado,
            "requiereSincronizarDiario":requiere_diario,
            "instanciaDaemon":self.instancia_proceso,"claudeAlojados":self.claude_alojado.hilos(),
            "motoresAlojados":self.motores_alojados()})
    }

    fn destino_consulta(&self, origen: &MetaHilo, req: &Value, titular: Option<&super::traspaso_flujo::TitularEncargo>) -> Result<MetaHilo, String> {
        match req["destino"]["clase"].as_str() {
            Some("principal") => {
                let id = origen.principal().ok_or("El hilo no tiene principal")?;
                self.meta_hilo(id).ok_or("Principal no registrado".into())
            }
            Some("rama") => {
                self.destino_rama(origen, req["destino"]["referencia"].as_str().unwrap_or(""))
            }
            Some("rol") => {
                let rol = req["destino"]["rol"].as_str().filter(|s| !s.is_empty()).ok_or("Falta rol de destino")?;
                if origen.flujo_id.is_empty() { return self.destino_rama(origen, rol); }
                let hilos = mutex(&self.hilos);
                let mut encontrados = hilos.values().filter(|m| m.flujo_id == origen.flujo_id && m.rol.as_deref() == Some(rol));
                let m = encontrados.next().ok_or("Rol no registrado en el flujo")?;
                if encontrados.next().is_some() { return Err("Rol ambiguo en el flujo".into()); }
                Ok(m.clone())
            }
            Some("orquestador_flujo") => {
                let flujo = req["destino"]["flujoId"].as_str().filter(|f| !f.is_empty()).ok_or("Falta flujo experto")?;
                let rol = req["destino"]["rol"].as_str().ok_or("Falta el rol orquestador")?;
                if origen.flujo_id == flujo { return Err("Una consulta experta no puede volver a su flujo de origen".into()); }
                let hilos = self.hilos();
                let propietarios = mutex(&self.propietarios_hilo).clone();
                let mut aptos = hilos.into_iter().filter(|m| m.flujo_id == flujo && m.rol.as_deref() == Some(rol)
                    && !m.es_sala && m.principal().is_none() && m.rama_indice.is_none()
                    && titular.is_none_or(|t| m.es_nodo_flujo
                        && t.chat_id.as_ref().is_none_or(|chat| m.chat_id.as_ref() == Some(chat))
                        && (t.conv_id.is_empty() || m.conv_id == t.conv_id))
                    && propietarios.get(&m.hilo_id).is_some_and(|p| p.vive()));
                let principal = aptos.next().ok_or("FLUJO_ORQUESTADOR_INACTIVO")?;
                if aptos.next().is_some() { return Err("Hay más de un orquestador para este destino".into()); }
                Ok(principal)
            }
            Some("sala_host") => {
                let sala = super::super::salas::validar_sala_id(req["destino"]["salaId"].as_str().unwrap_or(""))?;
                let ruta = self.base.join("salas").join(sala).join("workspace");
                let id = req["destino"]["hiloId"].as_str().unwrap_or("");
                self.meta_hilo(id).filter(|m| m.es_sala && m.principal() == Some(origen.hilo_id.as_str())
                    && !origen.es_sala && origen.principal().is_none() && Path::new(&m.cwd) == ruta)
                    .ok_or_else(|| "La Sala Host no pertenece al hilo principal".into())
            }
            _ => Err("Destino de consulta inválido".into()),
        }
    }

    fn destino_rama(&self, origen: &MetaHilo, referencia: &str) -> Result<MetaHilo,String> {
        if referencia.is_empty() { return Err("Falta la referencia de rama".into()); }
        let principal = origen.principal().unwrap_or(&origen.hilo_id);
        if matches!(referencia.to_lowercase().as_str(), "main" | "principal" | "padre") {
            return self.meta_hilo(principal).ok_or("Principal no registrado".into());
        }
        let indice = referencia.trim_start_matches('#').parse::<u64>().ok();
        let hilos = mutex(&self.hilos);
        let referencia_min = referencia.to_lowercase();
        let mut candidatos = hilos.values().filter(|m| m.principal() == Some(principal)
            && ((indice.is_some() && m.rama_indice == indice)
                || m.hilo_id == referencia || m.conv_id == referencia
                || m.rama_nombre.as_ref().is_some_and(|n| n.to_lowercase() == referencia_min)));
        let destino = candidatos.next().ok_or("Rama no registrada en este principal")?;
        if candidatos.next().is_some() { return Err("Referencia de rama ambigua".into()); }
        Ok(destino.clone())
    }

    fn evento_consulta(&self, c: &Consulta) {
        self.bus.publicar("orquestacion", "consulta_estado", json!(c));
    }

    pub(super) fn consulta_accion(&self, accion: &str, req: &Value, actor: Option<&str>) -> Value {
        if self.esta_bloqueado() { return error("DAEMON_LOCKED"); }
        if accion == "consulta_arranque_rol_estado" {
            let id = req["consultaId"].as_str().unwrap_or("");
            let hilo = req["hiloId"].as_str().unwrap_or("");
            let vivo = self.tiene_motor_de_entrega(hilo);
            let g = mutex(&self.orquestacion.estado);
            let Some(a) = g.arranques_consulta.get(id) else {
                return json!({"ok":true,"estado":"resuelto"});
            };
            if !a.registrada || a.hilo != hilo || req["chatId"] != a.chat || req["convId"] != a.conv
                || req["flujoId"] != a.flujo || req["rol"].as_str() != a.rol.as_deref() || req["proveedor"] != a.proveedor {
                return error("La consulta pertenece a otro rol o conversación");
            }
            return json!({"ok":true,"estado":if a.limite <= Instant::now() { "resuelto" }
                else if vivo { "alojado" } else { "iniciar" }});
        }
        if accion == "consulta_arranque_rol_resultado" {
            return self.resultado_arranque_consulta(req, false);
        }
        if accion == "consulta_crear" || accion == "mcp_consulta" {
            let Some(origen) = actor.and_then(|h| self.meta_hilo(h)) else { return error("Origen de consulta no verificado"); };
            let experta = req["destino"]["clase"] == "orquestador_flujo";
            let directiva = req["destino"]["clase"] == "sala_host";
            if (experta || directiva) && accion != "consulta_crear" { return error("Destino reservado a la app"); }
            let corte = experta.then(|| mutex(&self.traspaso_flujo.io));
            let relevo = if experta {
                match self.relevo_para_consulta(&req["destino"]) {
                    Ok(r) => r,
                    Err(e) => return error(e),
                }
            } else { None };
            let destino = match self.destino_consulta(&origen, req, relevo.as_ref().map(|r| &r.destino)) { Ok(d) => d, Err(e) => return error(e) };
            let Some(texto) = req["mensaje"].as_str().filter(|m| !m.trim().is_empty()) else { return error("Falta el mensaje"); };
            let plan = modo_efectivo(&origen) == "plan" || modo_efectivo(&destino) == "plan";
            let efimera = req["modoEjecucion"] == "efimero" || plan;

            let persistente = !efimera && self.diario().is_some();
            let sin_motor = persistente && !self.tiene_motor_de_entrega(&destino.hilo_id);

            let rol_persistente = persistente && destino.es_nodo_flujo && !destino.es_sala;
            let gen = rol_persistente.then(|| self.gen_alojado(&destino.hilo_id)).flatten();
            let en_preparacion = gen.is_some_and(|generacion| {
                let identificada = mutex(&self.estado).sesiones.get(&destino.hilo_id).is_some_and(|s|
                    s.gen == Some(generacion) && !s.sesion_motor.is_empty()
                    && s.chat_id == destino.chat_id && s.conv_id() == destino.conv_id
                    && (destino.session_id.is_empty() || s.sesion_motor == destino.session_id)
                    && (destino.proveedor.is_empty() || s.meta.proveedor == destino.proveedor));

                !identificada || mutex(&self.orquestacion.estado).arranques_consulta.values()
                    .any(|a| a.hilo == destino.hilo_id)
            });
            let arranque = if rol_persistente && (sin_motor || en_preparacion) {
                let Some(chat) = destino.chat_id.as_ref().filter(|chat| !chat.is_empty() && !destino.flujo_id.is_empty()
                    && destino.rol.as_ref().is_some_and(|r| !r.is_empty())) else {
                    return json!({"ok":false,"codigo":"DESTINO_INACTIVO",
                        "error":"El rol carece de un chat identificable. Abre su pestaña y reintenta la consulta."});
                };
                if (sin_motor || destino.conv_id.is_empty()) && self.receptor_pid().is_none() {
                    return json!({"ok":false,"codigo":"DESTINO_INACTIVO",
                        "error":"La ventana que prepara el rol no está disponible. Abre el flujo y reintenta la consulta."});
                }
                Some(ArranqueConsulta { proveedor: destino.proveedor.clone(), gen,
                    registrada: false, hilo: destino.hilo_id.clone(), conv: destino.conv_id.clone(),
                    chat: chat.clone(), sesion: destino.session_id.clone(), flujo: destino.flujo_id.clone(),
                    rol: destino.rol.clone(), limite: Instant::now() + Duration::from_secs(45),
                    arranque_confirmado: false })
            } else { None };
            if sin_motor && arranque.is_none() && !destino.session_id.is_empty() {
                return json!({"ok":false,"codigo":"DESTINO_INACTIVO",
                    "error":"La sesión de destino está inactiva. No se envió la consulta."});
            }
            let reserva = (efimera && !destino.flujo_id.is_empty()).then(|| {
                let h = mutex(&self.hilos);
                let e = mutex(&self.estado);
                (h, e)
            });
            let mut g = mutex(&self.orquestacion.estado);
            if let Some((h, e)) = &reserva {
                if !hay_cupo_flujo(&destino.flujo_id, h, e, &g) { return error(CUPO_FLUJO); }
            }
            let mut por_ver = vec![destino.hilo_id.as_str()];
            let mut visitados = HashSet::new();
            while let Some(hilo) = por_ver.pop() {
                if hilo == origen.hilo_id { return error("La consulta formaría un ciclo"); }
                if visitados.insert(hilo) {
                    por_ver.extend(g.consultas.values().filter(|c| c.origen == hilo && matches!(c.estado.as_str(),"enviada"|"en_curso"))
                        .map(|c| c.destino.as_str()));
                }
            }

            let reservada = g.en_curso.get(&origen.hilo_id).and_then(|e| e.mensaje.consulta_id.as_ref());
            let profundidad = g.consultas.values().filter(|c| c.destino == origen.hilo_id
                && (c.estado == "en_curso" || (c.estado == "enviada" && reservada == Some(&c.consulta_id))))
                .map(|c| c.profundidad).max().unwrap_or(0).saturating_add(1);
            let mut profundidad = profundidad;
            if experta && !origen.flujo_id.is_empty() {
                let activas = || g.consultas.values().filter(|c| c.flujo_origen != c.flujo_destino
                    && matches!(c.estado.as_str(),"enviada"|"en_curso"));
                let mut por_ver = vec![destino.flujo_id.as_str()];
                let mut visitados = HashSet::new();
                while let Some(flujo) = por_ver.pop() {
                    if flujo == origen.flujo_id { return error("La consulta formaría un ciclo entre flujos expertos"); }
                    if visitados.insert(flujo) {
                        por_ver.extend(activas().filter(|c| c.flujo_origen == flujo).map(|c| c.flujo_destino.as_str()));
                    }
                }
                let anidada = activas().filter(|c| c.flujo_destino == origen.flujo_id)
                    .map(|c| c.profundidad).max().unwrap_or(0).saturating_add(1);
                profundidad = profundidad.max(anidada);
            }
            if profundidad > if experta { 2 } else { 8 } { return error("Se alcanzó el límite de profundidad de consultas"); }
            let cid = token_nuevo_hex();
            if efimera && destino.es_sala { return error("Una Sala sólo se puede consultar en su motor confinado"); }
            let c = Consulta { efimera, consulta_id:cid.clone(), origen:origen.hilo_id.clone(), destino:destino.hilo_id.clone(), pregunta:texto.to_owned(),
                flujo_origen:origen.flujo_id.clone(), flujo_destino:destino.flujo_id.clone(),
                estado:if efimera { "en_curso" } else { "enviada" }.into(), respuesta:None, profundidad, creada_en:ahora_ms(), terminada_en:None };
            g.consultas.insert(cid.clone(), c.clone());
            let verificar = arranque.is_some();
            let preparar = arranque.as_ref().filter(|a| sin_motor || a.conv.is_empty()).map(|a| json!({"consultaId":cid,"hiloId":a.hilo,"proveedor":a.proveedor,"verificarMotor":true,
                "convId":a.conv,"chatId":a.chat,"sesionMotor":a.sesion,"flujoId":destino.flujo_id,"rol":destino.rol}));
            if let Some(mut a) = arranque {
                if a.proveedor == "gemini" && a.gen.is_some() {
                    if let Some(anterior) = g.arranques_consulta.values().find(|b|
                        b.hilo == a.hilo && b.chat == a.chat && b.gen == a.gen && b.proveedor == a.proveedor)
                    {
                        a.limite = anterior.limite;
                    }
                }
                g.arranques_consulta.insert(cid.clone(), a);
            }
            if !efimera {
                let texto_motor = if directiva {
                    format!("[DIRECTIVA INTERNA PRIVADA DEL HILO PRINCIPAL. No reveles la orden al invitado. Responde como subagente de la Sala.]\n\n{texto}")
                } else { texto.to_owned() };
                let mensaje = Mensaje { item_id:cid.clone(), mensaje:texto_motor, adjuntos:json!([]),
                    consulta_id:Some(cid.clone()), conv_id:destino.conv_id.clone(), vinculo_preparado:None };
                g.colas.entry(destino.hilo_id.clone()).or_default().push_back(mensaje);
            }
            drop(g);
            drop(reserva);
            drop(corte);
            if self.diario().is_some() {
                let mut carga=json!(c);
                if destino.es_nodo_flujo && !destino.es_sala {
                    carga["destinoConsulta"] = json!({"rol":destino.rol,"proveedor":destino.proveedor});
                }
                if let Some(r) = relevo.filter(|r| !efimera && r.tipo == "corte") {
                    carga["contextoFlujo"] = json!({
                        "traspasoId":r.traspaso_id, "revision":r.revision_nueva,
                        "chatId":destino.chat_id, "convId":destino.conv_id,
                        "objetivo":r.objetivo, "decisiones":r.paquete["decisiones"],
                        "pendientesOrdenados":r.paquete["pendientesOrdenados"],
                    });
                }
                if accion=="consulta_crear" {carga["corridaVinculada"]=req["corridaVinculada"].clone();}
                if verificar { carga["instanciaArranqueRol"] = json!(self.instancia_proceso); }
                if let Err(e)=self.abrir_tarea(&json!({"id":cid,"hiloId":c.origen,"clase":"consulta","carga":carga})) {
                    let mut g=mutex(&self.orquestacion.estado);
                    g.consultas.remove(&cid);
                    g.arranques_consulta.remove(&cid);
                    for cola in g.colas.values_mut(){cola.retain(|m|m.consulta_id.as_deref()!=Some(&cid));}
                    return error(e);
                }
            }
            if !efimera && self.diario().is_some() { self.observar_consulta(&cid,&origen,&destino); }
            self.evento_consulta(&c);
            if efimera {
                let o = json!({"tipo":"consulta_efimera","hilo":destino.hilo_id,"consultaId":cid,
                    "proveedor":destino.proveedor,"cwd":destino.cwd,"flujoId":destino.flujo_id,"rol":destino.rol,
                    "mensaje":texto,"forzarModoPlan":plan,"sinBypass":true});
                if let Err(e) = self.ordenar_motor(o) {
                    self.completar_efimera(&json!({"consultaId":cid,"hiloId":destino.hilo_id,"error":e}));
                }
            } else if verificar {
                let mut g = mutex(&self.orquestacion.estado);
                let Some(a) = g.arranques_consulta.get_mut(&cid) else {
                    drop(g);
                    if let Err(e) = self.cancelar_consulta_durable(&cid) { return error(e); }
                    return json!({"ok":true,"consultaId":cid,"estado":"cancelada"});
                };
                a.registrada = true;
                let req = json!({"consultaId":cid,"chatId":a.chat,"convId":a.conv});
                drop(g);
                if let Some(preparar) = preparar {
                    self.bus.publicar("orquestacion", "consulta_arrancar_rol", preparar);
                } else {
                    self.resultado_arranque_consulta(&req, true);
                }
            } else {
                self.avanzar_hilo(&destino.hilo_id);
            }
            if accion == "mcp_consulta" && mutex(&self.orquestacion.estado).consultas.get(&cid)
                .is_some_and(|c| c.estado == "error") {
                return json!({"ok":false,"consultaId":cid,"estado":"error","error":"El motor de destino rechazó la consulta."});
            }
            return json!({"ok":true,"consultaId":cid,"estado":"enviada"});
        }
        let id = req["consultaId"].as_str().unwrap_or("");
        let mut g = mutex(&self.orquestacion.estado);
        let Some(c) = g.consultas.get_mut(id).filter(|c| actor.is_none_or(|h| c.origen == h)) else {
            drop(g);
            if let Some(d)=self.diario() {
                return d.leer_carga(|w| {
                    let ahora=ahora_ms().max(self.orquestacion.ultima_poda.load(Ordering::Relaxed));
                    let t=w.tarea(id)?.filter(|t|t.clase=="consulta" && actor.is_none_or(|a|a==t.hilo_id)
                        && (!t.finalizada() || ahora.saturating_sub(t.ts)<24*60*60*1000)).ok_or("Consulta no encontrada")?;
                    let c=w.carga(&t)?;
                    Ok(json!({"ok":true,"consultaId":id,"estado":match t.estado.as_str() {
                        "terminada"=>"respondida","fallida"=>"error","cancelada"|"expirada"=>"cancelada",_=>"en_curso"
                    },"pregunta":c["pregunta"],"respuesta":c["resultado"]["respuesta"]}))
                }).unwrap_or_else(error);
            }
            return error("Consulta no encontrada");
        };
        if accion == "consulta_cancelar" {
            if !matches!(c.estado.as_str(),"enviada"|"en_curso") { return error("La consulta ya terminó"); }
            c.terminar("cancelada");
            self.evento_consulta(c);
            g.arranques_consulta.remove(id);
            for cola in g.colas.values_mut() { cola.retain(|m| m.consulta_id.as_deref() != Some(id)); }
            drop(g);
            if self.diario().is_some() {let _=self.cancelar_consulta_durable(id);}
            return json!({"ok":true,"estado":"cancelada"});
        }
        json!({"ok":true,"consultaId":id,"estado":c.estado,"pregunta":c.pregunta,"respuesta":c.respuesta})
    }

    pub(super) fn ampliar_arranque_consulta_acp(&self, hilo: &str, req: &Value, gen: u64, plazo: Duration) {
        let ahora = Instant::now();
        for a in mutex(&self.orquestacion.estado).arranques_consulta.values_mut() {
            if a.hilo == hilo && a.proveedor == "gemini" && req["chatId"] == a.chat
                && a.gen.is_none_or(|g| g == gen) && a.limite > ahora {
                a.gen = Some(gen);
                a.limite = ahora + plazo + PLAZO_PETICION;
            }
        }
    }

    fn resultado_arranque_consulta(&self, req: &Value, reconciliando: bool) -> Value {
        let id = req["consultaId"].as_str().unwrap_or("");
        let hilo = mutex(&self.orquestacion.estado).arranques_consulta.get(id).map(|a| a.hilo.clone());
        let Some(hilo) = hilo.as_deref() else { return json!({"ok":true,"yaResuelto":true}); };
        let meta = self.meta_hilo(hilo);
        let motores = (reconciliando || req["ok"] == true).then(|| self.motores_alojados()).unwrap_or_default();
        let gen_claude = self.claude_alojado.gen(hilo);
        let pid_claude = gen_claude.and_then(|gen| {
            let m = motores.iter().find(|m| m["hiloId"] == hilo && m["gen"] == gen)?;
            self.claude_alojado.proceso_consulta(hilo, gen, m["sesionMotor"].as_str()?, m["convId"].as_str()?)
        });
        let mut g = mutex(&self.orquestacion.estado);

        let primera = !g.en_curso.contains_key(hilo) && g.colas.get(hilo)
            .and_then(|q| q.front()).and_then(|m| m.consulta_id.as_deref()) == Some(id);
        let siguiente = g.colas.get(hilo).and_then(|q| q.iter()
            .filter_map(|m| m.consulta_id.as_deref())
            .find(|cid| g.arranques_consulta.contains_key(*cid))) == Some(id);
        let Some(a) = g.arranques_consulta.get_mut(id) else { return json!({"ok":true,"yaResuelto":true}); };
        if a.hilo != hilo || req["hiloId"].as_str().is_some_and(|h| h != hilo) || req["chatId"] != a.chat || req["convId"] != a.conv {
            return error("El arranque pertenece a otro chat");
        }
        if !a.registrada { return json!({"ok":true,"pendiente":true}); }
        let mismo_rol = meta.as_ref().is_some_and(|m| m.es_nodo_flujo && !m.es_sala
            && m.chat_id.as_deref() == Some(a.chat.as_str()) && m.flujo_id == a.flujo && m.rol == a.rol
            && (a.proveedor.is_empty() || m.proveedor == a.proveedor)
            && modo_efectivo(m) != "plan");
        let candidato = meta.as_ref().filter(|m| mismo_rol && m.conv_id == a.conversacion()).and_then(|_| {
            motores.iter().find(|m| m["hiloId"] == hilo && m["chatId"] == a.chat && m["convId"] == a.conversacion())
        });
        if a.gen.is_none() { a.gen = candidato.and_then(|m| m["gen"].as_u64()); }
        let sesion_distinta = candidato.is_some_and(|m| m["gen"].as_u64() != a.gen
            || !a.proveedor.is_empty() && m["proveedor"] != a.proveedor
            || m["sesionMotor"].as_str().is_some_and(|s| !s.is_empty()
                && ((!a.sesion.is_empty() && s != a.sesion)
                    || meta.as_ref().is_some_and(|r| !r.session_id.is_empty() && s != r.session_id))));
        let motor = candidato.filter(|_| siguiente).filter(|m| {
            let identificada = m["sesionMotor"].as_str().is_some_and(|s| !s.is_empty());
            if gen_claude.is_none() { return identificada && a.proveedor != "claude"; }
            pid_claude.is_some() && (a.proveedor.is_empty() || a.proveedor == "claude")
                && (identificada || primera && a.sesion.is_empty()
                && meta.as_ref().is_some_and(|r| r.session_id.is_empty()))
        });
        let vencido = a.limite <= Instant::now();
        if reconciliando && !vencido && !sesion_distinta && motor.is_none() {
            return json!({"ok":true,"pendiente":true});
        }
        if req["ok"] == true && mismo_rol && !vencido && !sesion_distinta && motor.is_none() {
            a.arranque_confirmado = true;
            return json!({"ok":true,"pendiente":true});
        }
        if let Some(motor) = motor.filter(|_| !sesion_distinta && !vencido) {
            let conv = a.conversacion().to_owned();
            let mut vinculo = json!({"chatId":motor["chatId"],"gen":motor["gen"],"sesionMotor":motor["sesionMotor"]});
            if let Some(pid) = pid_claude {
                vinculo["pidClaude"] = json!(pid);
                vinculo["flujoId"] = json!(a.flujo);
                vinculo["rol"] = json!(a.rol);
            }
            if let Some(m) = g.colas.get_mut(hilo).and_then(|cola| cola.iter_mut()
                .find(|m| m.consulta_id.as_deref() == Some(id))) {
                m.conv_id = conv;
                m.vinculo_preparado = Some(vinculo);
            }
            g.arranques_consulta.remove(id);
            drop(g);
            self.avanzar_hilo(hilo);
        } else {
            drop(g);
            let motivo = req["error"].as_str().unwrap_or(if vencido { "Se agotó la espera del arranque del rol" }
                else { "El motor del rol no confirmó la sesión original" });
            self.fallar_arranque_consulta(id, motivo);
        }
        json!({"ok":true})
    }

    fn fallar_arranque_consulta(&self, id: &str, motivo: &str) {
        let mut g = mutex(&self.orquestacion.estado);
        let Some(a) = g.arranques_consulta.remove(id) else { return; };
        if let Some(cola) = g.colas.get_mut(&a.hilo) {
            cola.retain(|m| m.consulta_id.as_deref() != Some(id));
        }
        let Some(c) = g.consultas.get_mut(id).filter(|c| c.estado == "enviada") else { return; };
        c.terminar("error");
        let causa: String = super::super::telemetria::sanitizar_texto_telemetria(motivo).chars()
            .map(|c| if c.is_control() { ' ' } else { c }).take(500).collect();
        c.respuesta = Some(format!("{causa}. Revisa la pestaña o la copia del rol y reintenta la consulta."));
        let fin = c.clone();
        drop(g);

        let _ = self.cerrar_tarea(&json!({"tareaId":id, "ok":false,
            "resultado":{"respuesta":fin.respuesta,"error":causa}}));
        self.evento_consulta(&fin);
    }

    pub(super) fn reconciliar_arranques_consulta(&self) {
        let pendientes: Vec<_> = mutex(&self.orquestacion.estado).arranques_consulta.iter()
            .map(|(id, a)| json!({"consultaId":id,"chatId":a.chat,"convId":a.conv,"ok":a.arranque_confirmado})).collect();
        for req in pendientes {
            self.resultado_arranque_consulta(&req, true);
        }
    }

    pub(super) fn completar_efimera(&self, req: &Value) -> Value {
        if self.esta_bloqueado() { return error("DAEMON_LOCKED"); }
        let mut g = mutex(&self.orquestacion.estado);
        let Some(c) = g.consultas.get_mut(req["consultaId"].as_str().unwrap_or(""))
            .filter(|c| req["hiloId"] == c.destino && c.estado == "en_curso") else { return error("Consulta no disponible"); };
        c.terminar(if req["error"].is_string() { "error" } else { "respondida" });
        c.respuesta = req["respuesta"].as_str().or_else(|| req["error"].as_str()).map(str::to_owned);
        let fin=c.clone();
        drop(g);
        self.persistir_respuesta_consulta(&fin);
        self.evento_consulta(&fin);
        json!({"ok":true})
    }

    fn persistir_respuesta_consulta(&self,c:&Consulta) {
        if self.diario().is_some() {
            let _=self.cerrar_tarea(&json!({"tareaId":c.consulta_id,"ok":c.estado=="respondida",
                "resultado":{"respuesta":c.respuesta}}));
        }
    }

    pub(super) fn archivo_colas(&self) -> PathBuf {
        self.run_dir().join("colas.v1.enc")
    }

    pub(super) fn cargar_colas(&self, dek: &[u8; 32]) -> Result<(), String> {
        let mut g = mutex(&self.orquestacion.estado);
        if !g.colas.is_empty() { return Ok(()); }
        let bytes = match fs::read(self.archivo_colas()) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        let plano = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(dek, "daemon-colas-v1", &bytes)?);
        g.colas = serde_json::from_slice(&plano).map_err(|e| e.to_string())?;
        g.colas.retain(|_, cola| {
            cola.retain(|m| !m.conv_id.is_empty());
            !cola.is_empty()
        });
        Ok(())
    }

    pub(super) fn colas_legadas(&self) -> Vec<(String,Value)> {
        mutex(&self.orquestacion.estado).colas.iter().flat_map(|(h,cola)|cola.iter().map(|m|(h.clone(),json!(m)))).collect()
    }

    pub(super) fn exportar_colas(&self,dek:&[u8;32],registros:Vec<(String,Value)>) -> Result<(),String> {
        let mut colas:HashMap<String,Vec<Mensaje>>=HashMap::new();
        for (h,carga) in registros {
            colas.entry(h).or_default().push(serde_json::from_value(carga).map_err(|e|e.to_string())?);
        }
        let plano=Zeroizing::new(serde_json::to_vec(&colas).map_err(|e|e.to_string())?);
        let cifra=super::super::auth::MotorAuth::cifrar_con_dek(dek,"daemon-colas-v1",&plano)?;
        diario::escritura_sincronizada(&self.archivo_colas(),&cifra)
    }

    pub(super) fn guardar_colas(&self) -> Result<(), String> {
        if self.diario().is_some() { return Ok(()); }
        let estado = mutex(&self.estado);
        let dek = estado.dek.as_ref().filter(|_| !estado.bloqueado).ok_or("DAEMON_LOCKED")?;
        if self.diario().is_some() { return Ok(()); }
        let g = mutex(&self.orquestacion.estado);
        self.guardar_colas_con(dek, &g)
    }

    fn guardar_colas_con(&self, dek: &[u8; 32], g: &EstadoOrquestacion) -> Result<(), String> {
        let mut persistentes: HashMap<_, Vec<_>> = g.colas.iter().filter_map(|(h, cola)| {
            let local: Vec<_> = cola.iter().filter(|m| m.consulta_id.is_none() && !m.conv_id.is_empty()).collect();
            (!local.is_empty()).then_some((h, local))
        }).collect();
        for (hilo, e) in &g.en_curso {
            if !e.confirmada && e.mensaje.consulta_id.is_none() && !e.mensaje.conv_id.is_empty() {
                persistentes.entry(hilo).or_default().insert(0, &e.mensaje);
            }
        }
        let plano = Zeroizing::new(serde_json::to_vec(&persistentes).map_err(|e| e.to_string())?);
        let cifra = super::super::auth::MotorAuth::cifrar_con_dek(dek, "daemon-colas-v1", &plano)?;
        sistema::escribir_privado_0600(&self.archivo_colas(), &cifra)
    }

    pub(super) fn cancelar_orquestacion_hermetica(&self) {
        *mutex(&self.orquestacion.estado) = EstadoOrquestacion::default();
        mutex(&self.orquestacion.ordenes).clear();
    }

    fn emitir_cola(&self, hilo: &str, entregado: Option<Value>) {
        let meta = self.meta_hilo(hilo);
        let chat = meta.as_ref().and_then(|m| m.chat_id.as_deref());
        let conv = meta.as_ref().map(|m| m.conv_id.as_str()).unwrap_or_default();
        let gen = mutex(&self.estado).sesiones.get(hilo).and_then(|s| s.gen);
        let entregado = entregado.filter(|a| a["chatId"].as_str() == chat && a["convId"] == conv);
        let g = mutex(&self.orquestacion.estado);
        let items = g.colas.get(hilo).into_iter().flatten().filter(|m| m.consulta_id.is_none()).count();
        self.bus.publicar("orquestacion", "cola_estado", json!({"hiloId":hilo,"chatId":chat,"convId":conv,
            "gen":entregado.as_ref().and_then(|a| a["gen"].as_u64()).or(gen),
            "pendientes":items,"itemId":entregado.as_ref().map(|a| &a["itemId"]),
            "pausada":g.colas_pausadas.contains(hilo)}));
    }

    pub(super) fn turno_orquestado_vivo(&self,hilo:&str)->bool {
        let g=mutex(&self.orquestacion.estado);
        g.directos.contains_key(hilo)||g.en_curso.contains_key(hilo)
    }

    pub(super) fn turno_directo(&self, req: &Value) -> Value {
        let Some(hilo) = req["hiloId"].as_str().filter(|s| !s.is_empty()) else { return error("Falta hiloId"); };
        let estado = mutex(&self.estado);
        if estado.bloqueado { return error("DAEMON_LOCKED"); }
        let mut g = mutex(&self.orquestacion.estado);
        if let Some(id) = req["abortar"].as_str() {
            if g.directos.get(hilo).map(String::as_str) == Some(id) {
                g.directos.remove(hilo);
            }
            drop(g);
            drop(estado);
            self.avanzar_hilo(hilo);
            return json!({"ok":true});
        }
        if g.aplicando.contains_key(hilo) { return error("El motor está aplicando un cambio de modelo"); }
        if g.directos.contains_key(hilo) || g.en_curso.contains_key(hilo)
            || estado.sesiones.get(hilo).is_some_and(|s| s.meta.estado == "trabajando") {
            return json!({"ok":true});
        }
        let id = token_nuevo_hex();
        g.directos.insert(hilo.into(), id.clone());
        json!({"ok":true,"turnoId":id})
    }

    pub(super) fn cola_accion(&self, accion: &str, req: &Value) -> Value {
        if self.diario().is_some() {return self.fila_accion(accion,req,None);}
        let Some(hilo) = req["hiloId"].as_str().filter(|s| !s.is_empty()) else { return error("Falta hiloId"); };
        let hilos = mutex(&self.hilos);
        let Some(meta) = hilos.get(hilo) else { return error("Hilo no registrado"); };
        let estado = mutex(&self.estado);
        if estado.bloqueado { return error("DAEMON_LOCKED"); }

        if self.diario().is_some() {
            drop(estado);
            drop(hilos);
            return self.fila_accion(accion, req, None);
        }
        let mut g = mutex(&self.orquestacion.estado);
        if accion == "cola_estado" {
            let items: Vec<_> = g.colas.get(hilo).into_iter().flatten()
                .filter(|m| m.consulta_id.is_none() && m.conv_id == meta.conv_id).collect();
            return json!({"ok":true,"items":items,"pausada":g.colas_pausadas.contains(hilo)});
        }
        if matches!(accion, "cola_pausar" | "cola_reanudar") {
            let pausada = accion == "cola_pausar";
            let cambio = if pausada {
                g.colas_pausadas.insert(hilo.to_owned())
            } else {
                g.colas_pausadas.remove(hilo)
            };
            drop(g);
            drop(estado);
            drop(hilos);
            if cambio { self.emitir_cola(hilo, None); }
            if !pausada { self.avanzar_hilo(hilo); }
            return json!({"ok":true,"pausada":pausada});
        }
        let Some(dek) = estado.dek.as_ref() else { return error("DAEMON_LOCKED: falta la DEK"); };
        let anterior = g.colas.get(hilo).cloned().unwrap_or_default();
        let mut id = None;
        match accion {
            "cola_encolar" => {
                let adjuntos = req.get("adjuntos").cloned().unwrap_or_else(|| json!([]));
                let mensaje = req["mensaje"].as_str().unwrap_or("");
                if !adjuntos.is_array() || (mensaje.trim().is_empty() && adjuntos.as_array().is_some_and(Vec::is_empty)) {
                    return error("Mensaje o adjuntos inválidos");
                }
                let item_id = token_nuevo_hex();
                id = Some(item_id.clone());
                g.colas.entry(hilo.into()).or_default().push_back(Mensaje { item_id, mensaje:mensaje.to_owned(),
                    adjuntos, consulta_id:None, conv_id:meta.conv_id.clone(), vinculo_preparado:None });
            }
            "cola_retirar" => {
                let Some(cola) = g.colas.get_mut(hilo) else { return error("Mensaje no encontrado"); };
                let Some(i) = cola.iter().position(|m| m.consulta_id.is_none() && m.conv_id == meta.conv_id && req["itemId"] == m.item_id) else { return error("Mensaje no encontrado"); };
                cola.remove(i);
            }
            _ => return error("Acción de cola desconocida"),
        }
        if let Err(e) = self.guardar_colas_con(dek, &g) {
            g.colas.insert(hilo.into(), anterior);
            return error(e);
        }
        drop(g);
        drop(estado);
        drop(hilos);
        self.emitir_cola(hilo, None);
        if id.is_some() { self.avanzar_hilo(hilo); }
        json!({"ok":true,"itemId":id})
    }

    pub(super) fn modelo_accion(&self, accion: &str, req: &Value) -> Value {
        let Some(hilo) = req["hiloId"].as_str().filter(|s| !s.is_empty()) else { return error("Falta hiloId"); };
        let Some(meta) = self.meta_hilo(hilo) else { return error("Hilo no registrado"); };
        if self.esta_bloqueado() { return error("DAEMON_LOCKED"); }
        if accion == "modelo_cancelar" {
            let removido = mutex(&self.orquestacion.estado).modelos.remove(hilo).is_some();
            self.bus.publicar("orquestacion","modelo_pendiente",json!({"hiloId":hilo,"cancelado":true}));
            self.avanzar_hilo(hilo);
            return json!({"ok":true,"cancelado":removido});
        }
        if !req["spec"].is_object() { return error("Modelo inválido"); }
        if meta.es_sala || meta.webhook_restringido || meta.forzar_sin_bypass_http { return error("El hilo no permite cambiar de modelo"); }
        mutex(&self.orquestacion.estado).modelos.insert(hilo.into(),req["spec"].clone());
        self.bus.publicar("orquestacion","modelo_pendiente",json!({"hiloId":hilo,"spec":req["spec"]}));
        self.avanzar_hilo(hilo);
        let g = mutex(&self.orquestacion.estado);
        let pendiente = g.modelos.contains_key(hilo) || g.aplicando.contains_key(hilo);
        json!({"ok":true,"estado":if pendiente {"pendiente"} else {"aplicado"}})
    }

    pub(super) fn confirmar_modelo(&self, req: &Value) -> Value {
        if self.esta_bloqueado() { return error("DAEMON_LOCKED"); }
        let (Some(hilo), Some(id)) = (req["hiloId"].as_str(), req["ordenId"].as_str()) else {
            return error("Falta la identidad de la orden de modelo");
        };
        let mut g = mutex(&self.orquestacion.estado);
        if g.aplicando.get(hilo).map(String::as_str) != Some(id) {
            return error("La orden de modelo ya no está vigente");
        }
        g.aplicando.remove(hilo);
        if let Some(e) = req["error"].as_str() {
            g.modelos.entry(hilo.into()).or_insert_with(|| req["spec"].clone());
            self.bus.publicar("orquestacion","modelo_pendiente",json!({"hiloId":hilo,"spec":req["spec"],"error":e}));
        } else {
            self.bus.publicar("orquestacion","modelo_aplicado",json!({"hiloId":hilo,"spec":req["spec"]}));
            drop(g);
            self.avanzar_hilo(hilo);
        }
        json!({"ok":true})
    }

    pub(super) fn avanzar_hilo(&self, hilo: &str) {
        if self.fila_pausada(hilo) || self.fila_turno_activo(hilo) {return;}
        let Some(meta) = self.meta_hilo(hilo) else { return; };
        let (gen, ocupado) = {
            let g = mutex(&self.estado);
            if g.bloqueado { return; }
            g.sesiones.get(hilo).map_or((1,false), |s| (s.gen.unwrap_or(1), s.meta.estado == "trabajando"))
        };
        if ocupado { return; }
        let mut g = mutex(&self.orquestacion.estado);
        if g.colas_pausadas.contains(hilo) || g.en_curso.contains_key(hilo)
            || g.directos.contains_key(hilo) || g.aplicando.contains_key(hilo) { return; }
        if let Some(spec) = g.modelos.remove(hilo) {
            let id = token_nuevo_hex();
            g.aplicando.insert(hilo.into(), id.clone());
            drop(g);
            let local = mutex(&self.orquestacion.puerto).is_some();
            let r = self.ordenar_motor(json!({"tipo":"aplicar_modelo","hilo":hilo,"gen":gen,"spec":spec,"ordenId":id}));
            if !local && r.is_ok() { return; }
            g = mutex(&self.orquestacion.estado);
            g.aplicando.remove(hilo);
            if let Err(e) = r {
                g.modelos.entry(hilo.into()).or_insert_with(|| spec.clone());
                self.bus.publicar("orquestacion","modelo_pendiente",json!({"hiloId":hilo,"spec":spec,"error":e}));
                return;
            }
            self.bus.publicar("orquestacion","modelo_aplicado",json!({"hiloId":hilo,"spec":spec}));
            if g.colas_pausadas.contains(hilo) { return; }
        }
        let pos = g.colas.get(hilo).and_then(|cola| cola.iter().position(|m| m.conv_id == meta.conv_id
            && m.vinculo_preparado.as_ref().is_none_or(|v| v["chatId"].as_str() == meta.chat_id.as_deref())
            && m.consulta_id.as_ref().is_none_or(|id| !g.arranques_consulta.contains_key(id))));
        let Some(m) = pos.and_then(|pos| g.colas.get_mut(hilo)?.remove(pos)) else { return; };
        let id = token_nuevo_hex();
        let orden = json!({"tipo":"enviar","hilo":hilo,"gen":gen,"turnoId":id,"mensaje":m.mensaje,"adjuntos":m.adjuntos,"convId":m.conv_id,
            "consultaId":m.consulta_id,"soloMotorAlojado":m.vinculo_preparado});

        g.en_curso.insert(hilo.into(), Entrega{
            id:id.clone(),gen,chat_id:meta.chat_id,mensaje:m,confirmada:false,
        });
        drop(g);
        let local = mutex(&self.orquestacion.puerto).is_some();
        if let Err(e) = self.ordenar_motor(orden) {
            self.error_entrega(hilo, &id, e);
        } else if local {
            self.confirmar_entrega(hilo, &id);
        }
    }

    fn aceptar_consulta(&self, g: &mut EstadoOrquestacion, hilo: &str, id: &str, gen: Option<u64>) -> bool {
        let Some(e) = g.en_curso.get_mut(hilo).filter(|e| e.id == id && gen.is_none_or(|g| g == e.gen)) else { return false; };
        let Some(cid) = &e.mensaje.consulta_id else { return false; };
        if !e.confirmada {
            e.confirmada = true;
            if let Some(c) = g.consultas.get_mut(cid).filter(|c| c.estado == "enviada") {
                c.estado = "en_curso".into();
                self.evento_consulta(c);
            }
        }
        true
    }

    pub(super) fn consulta_con_respuesta(&self, hilo: &str, gen: u64, id: &str) {
        self.aceptar_consulta(&mut mutex(&self.orquestacion.estado), hilo, id, Some(gen));
    }

    pub(super) fn confirmar_entrega(&self, hilo: &str, id: &str) {
        let mut g = mutex(&self.orquestacion.estado);
        if self.aceptar_consulta(&mut g, hilo, id, None) { return; }
        let Some(e) = g.en_curso.get_mut(hilo).filter(|e| e.id == id && !e.confirmada) else { return; };
        e.confirmada = true;
        let item = e.acuse();
        drop(g);
        let _ = self.guardar_colas();
        self.emitir_cola(hilo, Some(item));
    }

    pub(super) fn error_entrega(&self, hilo: &str, id: &str, e: String) {
        let mut g = mutex(&self.orquestacion.estado);
        if g.en_curso.get(hilo).is_none_or(|c| c.id != id) { return; }
        let m = g.en_curso.remove(hilo).unwrap().mensaje;
        if e == "TURNO_DESTINO_OCUPADO" {
            if let Some(c) = m.consulta_id.as_ref().and_then(|id| g.consultas.get_mut(id)) {
                if c.estado != "cancelada" {
                    c.estado = "enviada".into();
                    self.evento_consulta(c);
                    g.colas.entry(hilo.into()).or_default().push_front(m);
                }
            }
            return;
        }
        if let Some(c) = m.consulta_id.as_ref().and_then(|id| g.consultas.get_mut(id)) {
            if c.estado != "cancelada" {
                c.terminar("error");
                c.respuesta = Some(e);
                self.evento_consulta(c);
            }
        } else {
            g.colas.entry(hilo.into()).or_default().push_front(m);
        }
        drop(g);
        let _ = self.guardar_colas();
        self.emitir_cola(hilo, None);
    }

    pub(super) fn fin_consulta_en_memoria(&self, id: &str, hilo: &str, turno: &str, estado: &str, respuesta: Option<String>) {
        let mut g = mutex(&self.orquestacion.estado);
        if !turno.is_empty() && g.en_curso.get(hilo).is_some_and(|e| e.id == turno) {
            g.en_curso.remove(hilo);
        }
        if let Some(c) = g.consultas.get_mut(id).filter(|c| matches!(c.estado.as_str(), "enviada" | "en_curso")) {
            c.terminar(estado);
            c.respuesta = respuesta;
            self.evento_consulta(c);
        }
    }

    pub(super) fn destino_cierre(&self, hilo: &str, gen: u64) -> (Option<String>, Option<String>) {
        let g = mutex(&self.orquestacion.estado);
        (g.directos.get(hilo).cloned(),
            g.en_curso.get(hilo).filter(|e| e.gen == gen).map(|e| e.id.clone()))
    }

    pub(super) fn proyectar_cierre_orquestado(&self, hilo: &str,
        (directo, entrega): (Option<String>, Option<String>), texto: &str, error_motor: bool) {
        let durable = self.diario().is_some();
        let mut g = mutex(&self.orquestacion.estado);
        if directo.as_ref() == g.directos.get(hilo) { g.directos.remove(hilo); }
        let mut entregado = None;
        let mut fin_consulta=None;
        if g.en_curso.get(hilo).is_some_and(|e| Some(&e.id) == entrega.as_ref()) {
            let e = g.en_curso.remove(hilo).unwrap();
            if let Some(c) = e.mensaje.consulta_id.as_ref().and_then(|id| g.consultas.get_mut(id)) {
                if c.estado != "cancelada" {
                    c.terminar(if error_motor { "error" } else { "respondida" });
                    c.respuesta = Some(texto.to_owned());
                    fin_consulta=Some(c.clone());
                }
            } else if !e.confirmada {
                if error_motor {
                    g.colas.entry(hilo.into()).or_default().push_front(e.mensaje);
                } else {
                    entregado = Some(e.acuse());
                }
            }
        }
        drop(g);
        if let Some(c)=fin_consulta {
            self.persistir_respuesta_consulta(&c);
            self.evento_consulta(&c);
        }
        if let Some(item) = entregado {
            let _ = self.guardar_colas();
            self.emitir_cola(hilo, Some(item));
        }
        if !error_motor { self.avanzar_hilo(hilo); }
        if durable { self.fila_avanzar_tras_cierre(hilo); }
    }
}
