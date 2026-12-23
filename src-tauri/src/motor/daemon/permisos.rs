//! Ciclo de permisos de los motores alojados.

use super::*;

const DOMINIO: &str = "daemon-permisos-v1";
const VIGENCIA_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
struct Clave {
    hilo_id: String,
    gen: u64,
    request_id: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Solicitud {
    #[serde(flatten)]
    clave: Clave,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    instancia_alojada: Option<String>,
    herramienta: String,

    #[serde(skip)]
    alcance: Option<Arc<Alcance>>,
    #[serde(default)]
    entrada: Value,
    #[serde(default)]
    descripcion: String,
    #[serde(default)]
    razon: Value,
    #[serde(default)]
    interaccion: bool,
    #[serde(default)]
    sugerencias: Value,
    #[serde(default)]
    es_sala: bool,
    #[serde(default)]
    solo_persona: bool,
    #[serde(default)]
    estado: String,
    #[serde(default)]
    por: String,
    #[serde(default)]
    expira_en: u64,
    #[serde(default)]
    decision: Value,
    #[serde(default)]
    entregada: bool,
    #[serde(default)]
    finalizada_en: Option<u64>,
}

#[derive(Default)]
pub(super) struct Solicitudes(Mutex<HashMap<Clave, Solicitud>>);

#[derive(Clone, PartialEq, Eq)]
struct Alcance {
    hilo: String,
    gen: u64,
    chat: String,
    conv: String,
    proveedor: String,
    cwd: String,
    modo: String,
    principal: Option<String>,
}

impl Alcance {
    fn de(m: &MetaHilo, gen: u64) -> Option<Self> {
        let modo = modo_efectivo(m);
        if m.es_sala || m.es_nodo_flujo || m.forzar_sin_bypass_http || m.webhook_restringido
            || modo == "plan" || m.cwd.is_empty() || m.conv_id.is_empty()
            || !matches!(m.proveedor.as_str(), "codex" | "claude" | "gemini")
        { return None; }
        Some(Self {
            hilo: m.hilo_id.clone(), gen, chat: m.chat_id.clone().filter(|v| !v.is_empty())?,
            conv: m.conv_id.clone(), proveedor: m.proveedor.clone(), cwd: m.cwd.clone(),
            modo, principal: m.principal_id.clone(),
        })
    }
}

#[derive(Default)]
pub(super) struct ReglasSesion(Mutex<HashMap<String, Regla>>);

struct Regla {
    alcance: Arc<Alcance>,
    sin_preguntar: bool,
    herramientas: HashSet<String>,
}

impl Regla {
    fn nueva(alcance: Alcance, sin_preguntar: bool) -> Self {
        Self { alcance: Arc::new(alcance), sin_preguntar, herramientas: HashSet::new() }
    }

    fn permite(&self, p: &Solicitud) -> bool {
        p.clave.hilo_id == self.alcance.hilo && p.clave.gen == self.alcance.gen
            && p.alcance.as_ref().is_some_and(|a| Arc::ptr_eq(a, &self.alcance)) && p.ordinaria()
            && (self.sin_preguntar || self.herramientas.contains(&p.herramienta))
    }
}

impl Solicitud {
    fn ordinaria(&self) -> bool {
        let Some(a) = &self.alcance else { return false };
        if self.solo_persona || self.interaccion || self.es_sala
            || self.entrada.get("requiereAlcance") == Some(&Value::Bool(true))
            || self.entrada["grantRoot"].is_string()
            || self.entrada["cwd"].as_str().is_some_and(|dir| !dir.is_empty() && dir != a.cwd)
        { return false; }
        match self.herramienta.as_str() {
            "Bash" => match &self.entrada["command"] {
                Value::String(s) => !s.trim().is_empty(),
                Value::Array(v) => !v.is_empty() && v.iter().all(Value::is_string),
                _ => false,
            },
            "Edit" | "Write" | "Read" | "Glob" | "Grep" => true,
            _ => false,
        }
    }

    fn podable(&self, ahora: u64) -> bool {
        let fin = self.finalizada_en.unwrap_or(self.expira_en);
        ahora.saturating_sub(fin) >= VIGENCIA_MS
    }

    fn estado(&self) -> Value {
        json!({"ok": true, "hiloId": self.clave.hilo_id, "gen": self.clave.gen,
            "requestId": self.clave.request_id, "estado": self.estado, "por": self.por, "entregada": self.entregada })
    }

    fn vista(&self) -> Value {
        let mut v = self.estado();
        v["herramienta"] = json!(self.herramienta);
        v["entrada"] = self.entrada.clone();
        v["descripcion"] = json!(self.descripcion);
        v["soloPersona"] = json!(self.solo_persona);
        v["razon"] = self.razon.clone();
        v["interaccion"] = json!(self.interaccion);
        v["sugerencias"] = self.sugerencias.clone();
        v
    }

    fn borrar_carga(&mut self) {
        self.alcance = None;
        self.entrada = Value::Null;
        self.descripcion.clear();
        self.razon = Value::Null;
        self.sugerencias = Value::Null;
        self.decision = Value::Null;
    }
}

fn error(e: impl Into<String>) -> Value {
    json!({"ok": false, "error": e.into()})
}

impl NucleoDaemon {
    pub(super) fn olvidar_reglas(&self, hilo: &str) {
        mutex(&self.permisos.reglas_sesion.0).remove(hilo);
    }

    pub(super) fn cambiar_regla_de_modo(&self, m: &MetaHilo, por_persona: bool) {
        let alcance = self.gen_alojado(&m.hilo_id).and_then(|gen| Alcance::de(m, gen));
        let mut reglas = mutex(&self.permisos.reglas_sesion.0);
        reglas.remove(&m.hilo_id);
        if let Some(a) = alcance.filter(|a| por_persona && a.modo == "bypassPermissions" && m.modo_techo == a.modo) {
            reglas.insert(m.hilo_id.clone(), Regla::nueva(a, true));
        }
    }

    pub(super) fn permiso_buscar_gen(&self, hilo: &str, id: &str) -> Option<u64> {
        let tabla = mutex(&self.permisos.solicitudes.0);
        let mut p = tabla.values().filter(|p| p.clave.hilo_id == hilo && p.clave.request_id == id && p.estado == "pendiente");
        let gen = p.next()?.clave.gen;
        p.next().is_none().then_some(gen)
    }
    fn carpeta_permisos(&self) -> PathBuf {
        self.run_dir().join("permisos.v2")
    }

    fn ruta_permiso(&self, clave: &Clave) -> Result<PathBuf, String> {
        let digest = Sha256::digest(serde_json::to_vec(clave).map_err(|e| e.to_string())?);
        let nombre: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Ok(self.carpeta_permisos().join(format!("{nombre}.enc")))
    }

    pub(super) fn cargar_permisos(&self, dek: &[u8; 32]) -> Result<(), String> {
        if !mutex(&self.permisos.solicitudes.0).is_empty() { return Ok(()); }
        let ahora = ahora_ms();
        let mut registros = HashMap::new();
        match fs::read_dir(self.carpeta_permisos()) {
            Ok(entradas) => {
                for entrada in entradas {
                    let ruta = entrada.map_err(|e| e.to_string())?.path();
                    if ruta.extension().and_then(|s| s.to_str()) != Some("enc") { continue; }
                    let b = fs::read(&ruta).map_err(|e| e.to_string())?;
                    let plano = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(dek, DOMINIO, &b)?);
                    let p: Solicitud = serde_json::from_slice(&plano).map_err(|e| e.to_string())?;
                    if self.ruta_permiso(&p.clave)? != ruta { return Err("Identidad del permiso cifrado inválida".into()); }
                    registros.insert(p.clave.clone(), p);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        let legado = self.run_dir().join("permisos.v1.enc");
        match fs::read(&legado) {
            Ok(b) => {
                let plano = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(dek, DOMINIO, &b)?);
                let anteriores: Vec<Solicitud> = serde_json::from_slice(&plano).map_err(|e| e.to_string())?;
                for p in anteriores {
                    if !p.podable(ahora) && !registros.contains_key(&p.clave) {
                        if self.diario().is_none(){self.guardar_permiso_legacy(dek,&p)?;}
                        registros.insert(p.clave.clone(), p);
                    }
                }
                if self.diario().is_none(){fs::remove_file(legado).map_err(|e|e.to_string())?;}
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        *mutex(&self.permisos.solicitudes.0) = registros;
        Ok(())
    }

    fn guardar_permiso_legacy(&self, dek: &[u8; 32], p: &Solicitud) -> Result<(), String> {
        let dir = self.carpeta_permisos();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        let plano = Zeroizing::new(serde_json::to_vec(p).map_err(|e| e.to_string())?);
        let cifrado = super::super::auth::MotorAuth::cifrar_con_dek(dek, DOMINIO, &plano)?;
        sistema::escribir_privado_0600(&self.ruta_permiso(&p.clave)?, &cifrado)
    }

    pub(super) fn permisos_legados(&self) -> Vec<(String,Value)> {
        mutex(&self.permisos.solicitudes.0).values().filter(|p|p.estado=="pendiente" && p.expira_en>ahora_ms())
            .map(|p|(p.clave.hilo_id.clone(),json!(p))).collect()
    }

    pub(super) fn restaurar_permisos_diario(&self) -> Result<(),String> {
        if self.diario().is_none() { return Ok(()); }
        let instancia = self.instancia_proceso.clone();
        let registros = self.mutar(move |w| {
            let mut registros=HashMap::new();
            for t in w.vivas()?.into_iter().filter(|t|t.clase=="permiso") {
                let p:Solicitud=serde_json::from_value(w.carga(&t)?).map_err(|e|e.to_string())?;
                if p.estado == "pendiente" && p.instancia_alojada.as_ref().is_some_and(|id| id != &instancia) {
                    w.paso(&t, "cancelada", "cancelada", &Value::Null)?;
                    continue;
                }
                registros.insert(p.clave.clone(),p);
            }
            Ok(registros)
        })?;
        *mutex(&self.permisos.solicitudes.0)=registros;
        Ok(())
    }

    pub(super) fn exportar_permisos(&self,dek:&[u8;32],filas:Vec<Value>) -> Result<(),String> {
        for v in filas {
            let p:Solicitud=serde_json::from_value(v).map_err(|e|e.to_string())?;
            self.guardar_permiso_legacy(dek,&p)?;
        }
        Ok(())
    }

    fn guardar_permiso(&self,dek:&[u8;32],p:&Solicitud,evento:Option<&str>) -> Result<(),String> {
        if self.diario().is_none() {return self.guardar_permiso_legacy(dek,p);}
        let previo=p.clone();
        let conv=self.meta_hilo(&p.clave.hilo_id).map(|m|m.conv_id).unwrap_or_default();
        let evento=evento.map(str::to_owned);
        let receptor = if self.gen_alojado(&p.clave.hilo_id).is_some() {
            Some(self.instancia_proceso.clone())
        } else { self.receptor() };
        let orden=self.mutar(move|w| {
            use super::diario::{Tarea,uuid};
            let n=w.ultimo_traspaso()?.map_or(0,|(n,_)|n);
            let identidad=json!([n,previo.clave]);
            let id=hex::encode(Sha256::digest(identidad.to_string().as_bytes()));
            let carga=json!(previo);
            let existente=w.tarea(&id)?;
            let mut t=match existente {
                Some(v)=>v,
                None=>w.cambiar(evento.as_deref().unwrap_or(&id),Tarea::nueva(&id,&previo.clave.hilo_id,&conv,"permiso"),
                    0,&carga,true)?,
            };
            if t.finalizada() {return Ok(None);}
            if previo.estado=="cancelado" {
                w.paso(&t,"cancelada","cancelada",&Value::Null)?;
            } else if previo.estado=="pendiente" && t.estado=="en_curso" {
                w.paso(&t,"pendiente","ok",&carga)?;
            } else if matches!(previo.estado.as_str(),"aprobado"|"denegado") {
                if t.estado=="pendiente" {t=w.paso(&t,"en_curso","ok",&carga)?;}
                if previo.entregada {
                    w.paso(&t,"terminada",if previo.estado=="denegado" {"rechazada"} else {"ok"},&Value::Null)?;
                } else if let Some(instancia)=receptor {
                    if w.tiene_orden_permiso(&id)? {return Ok(None);}

                    let mut decision = previo.decision.clone();
                    if previo.instancia_alojada.is_some() && matches!(previo.herramienta.as_str(), "Bash" | "Edit" | "Write" | "Read" | "Glob" | "Grep") {
                        if let Some(obj) = decision.as_object_mut() { obj.remove("siempre"); }
                    }
                    let o=w.guardar_orden(&json!({"tipo":"responder_permiso","hilo":previo.clave.hilo_id,"gen":previo.clave.gen,
                        "requestId":previo.clave.request_id,"decision":decision,"nonce":uuid()?}),&t,&instancia)?;
                    return Ok(Some(o));
                }
            }
            Ok(None)
        })?;
        if let Some(o)=orden {let _=self.enviar_orden_durable(o);}
        Ok(())
    }

    pub(super) fn cancelar_permisos_hermetico(&self) {
        mutex(&self.permisos.reglas_sesion.0).clear();
        let mut tabla = mutex(&self.permisos.solicitudes.0);
        for p in tabla.values_mut() {
            if p.estado == "pendiente" || !p.entregada {
                p.estado = "cancelado".into();
                p.por = "sistema".into();
            }
            p.borrar_carga();
            p.entregada = true;
            p.finalizada_en.get_or_insert_with(ahora_ms);
        }
    }

    pub(super) fn borrar_permisos_cifrados(&self) {
        let _ = fs::remove_dir_all(self.carpeta_permisos());
        let _ = fs::remove_file(self.run_dir().join("permisos.v1.enc"));
    }

    pub(super) fn podar_permisos(&self, ahora: u64) {
        let _io = mutex(&self.permisos_io);
        let viejos: Vec<_> = mutex(&self.permisos.solicitudes.0).values()
            .filter(|p| p.podable(ahora)).map(|p| p.clave.clone()).collect();
        for clave in viejos {
            let Ok(ruta) = self.ruta_permiso(&clave) else { continue };
            match fs::remove_file(ruta) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => continue,
            }
            mutex(&self.permisos.solicitudes.0).remove(&clave);
        }
    }

    pub(super) fn permisos_vivos(&self) -> Vec<Value> {
        let g = mutex(&self.estado);
        if g.bloqueado { return Vec::new(); }
        mutex(&self.permisos.solicitudes.0).values().filter(|p| p.estado == "pendiente" && p.expira_en > ahora_ms()).map(Solicitud::vista).collect()
    }

    pub(super) fn despachar_decisiones_durables(&self) {
        let Some(dek)=self.con_dek(|d|Zeroizing::new(*d)) else {return;};
        let _io=mutex(&self.permisos_io);
        let pendientes:Vec<_>=mutex(&self.permisos.solicitudes.0).values()
            .filter(|p|!p.entregada && matches!(p.estado.as_str(),"aprobado"|"denegado")).cloned().collect();
        for p in pendientes {let _=self.guardar_permiso(&dek,&p,None);}
    }

    pub(super) fn denegar_permisos_al_detener(&self,hilo:&str) {
        let pendientes:Vec<_>=mutex(&self.permisos.solicitudes.0).values()
            .filter(|p|p.clave.hilo_id==hilo && p.estado=="pendiente").map(|p|p.clave.clone()).collect();
        for p in pendientes {
            let _=self.permiso_accion("permiso_resolver",&json!({"hiloId":p.hilo_id,"gen":p.gen,"requestId":p.request_id,
                "decision":"denegar","respuestaMotor":{"mensaje":"El turno se está deteniendo"}}),None);
        }
    }

    pub(super) fn cancelar_permisos_del_turno(&self, hilo: &str, gen: u64) {
        let pendientes: Vec<_> = mutex(&self.permisos.solicitudes.0).values()
            .filter(|p| p.clave.hilo_id == hilo && p.clave.gen == gen && !p.entregada)
            .map(|p| p.clave.clone()).collect();
        for clave in pendientes {
            let _ = self.permiso_accion("permiso_cancelar", &json!(clave), None);
        }
    }

    pub(super) fn permiso_accion(&self, accion: &str, req: &Value, actor: Option<&str>) -> Value {
        let lectura = matches!(accion, "permiso_estado" | "permisos_listar" | "mcp_permisos_pendientes" | "motor_permisos_decididos");
        let _io = (!lectura).then(|| mutex(&self.permisos_io));
        let (bloqueado, continuidad, hermetico, dek) = {
            let mut g = mutex(&self.estado);
            g.evaluar_zeroize_por_inactividad(self.actividad_en_continuidad());
            (g.bloqueado, g.politica_bloqueo == "continuidad_segura" && g.dek.is_some(), g.politica_bloqueo == "cierre_hermetico",
                if lectura { None } else { g.dek.as_ref().map(|dek| Zeroizing::new(***dek)) })
        };
        if bloqueado && hermetico && accion == "permiso_solicitar" {
            return error("DAEMON_HERMETIC_LOCK");
        }
        if bloqueado && !(matches!(accion, "permiso_estado" | "permiso_cancelar") || accion == "permiso_solicitar" && continuidad) {
            return error("DAEMON_LOCKED");
        }
        let ahora = ahora_ms();
        if accion == "permisos_listar" || accion == "mcp_permisos_pendientes" {
            let hilos = mutex(&self.hilos).clone();
            let tabla = mutex(&self.permisos.solicitudes.0);
            let mcp = accion == "mcp_permisos_pendientes";
            let permisos: Vec<_> = tabla.values().filter(|p| p.estado=="pendiente" && p.expira_en > ahora
                && (!mcp || (!p.solo_persona && !p.es_sala && hilos.get(&p.clave.hilo_id).is_some_and(|m| !m.es_sala)))
                && req["hilo"].as_str().is_none_or(|h| h.is_empty() || h == p.clave.hilo_id)
                && req["flujo"].as_str().is_none_or(|f| f.is_empty() || hilos.get(&p.clave.hilo_id).is_some_and(|m| m.flujo_id == f)))
                .map(|p| {
                    let m = hilos.get(&p.clave.hilo_id);
                    let mut vista = if mcp { json!({"hilo":p.clave.hilo_id,"request_id":p.clave.request_id,"nombre":p.herramienta,
                        "descripcion":p.descripcion,"flujo":m.map(|m|&m.flujo_id),"rol":m.and_then(|m|m.rol.as_deref()),
                        "proveedor":m.map(|m|&m.proveedor)}) } else { p.vista() };
                    vista["modo"] = json!(m.map(modo_efectivo));
                    vista["titulo"] = json!(m.map(|m| &m.titulo));
                    vista
                }).collect();
            return json!({"ok":true,"total":permisos.len(),"permisos":permisos});
        }
        if accion == "motor_permisos_decididos" {
            if self.receptor().is_some(){return json!({"ok":true,"decisiones":[]});}
            let tabla = mutex(&self.permisos.solicitudes.0);
            return json!({"ok":true,"decisiones":tabla.values().filter(|p| !p.entregada && matches!(p.estado.as_str(), "aprobado" | "denegado")
                && self.gen_alojado(&p.clave.hilo_id).is_none())
                .map(|p| {let mut v=p.estado(); v["decision"]=p.decision.clone(); v}).collect::<Vec<_>>()});
        }
        let clave: Clave = match serde_json::from_value(req.clone()) {
            Ok(c) => c,
            Err(_) => return error("Se requieren hiloId, gen y requestId"),
        };
        if clave.hilo_id.is_empty() || clave.request_id.is_empty() {
            return error("Se requieren hiloId, gen y requestId");
        }
        let previo = mutex(&self.permisos.solicitudes.0).get(&clave).cloned();
        let meta = self.meta_hilo(&clave.hilo_id);
        let mut recordar = None;
        let mut nuevo = match accion {
            "permiso_solicitar" => {
                if let Some(p) = previo { return p.estado(); }
                let Ok(mut p) = serde_json::from_value::<Solicitud>(req.clone()) else {
                    return error("Solicitud de permiso inválida");
                };
                p.instancia_alojada = (self.gen_alojado(&clave.hilo_id) == Some(clave.gen))
                    .then(|| self.instancia_proceso.clone());
                if p.instancia_alojada.is_some() {
                    let actual = meta.as_ref().and_then(|m| Alcance::de(m, clave.gen));
                    let mut reglas = mutex(&self.permisos.reglas_sesion.0);
                    if let Some(a) = actual {
                        let r = reglas.entry(clave.hilo_id.clone()).or_insert_with(|| Regla::nueva(a.clone(), false));
                        if *r.alcance != a { *r = Regla::nueva(a, false); }
                        p.alcance = Some(r.alcance.clone());
                    } else {
                        reglas.remove(&clave.hilo_id);
                    }
                }
                p.solo_persona = peticion_solo_persona(&p.herramienta, p.interaccion);
                p.es_sala = meta.as_ref().is_some_and(|m| m.es_sala);
                p.expira_en = ahora.saturating_add(VIGENCIA_MS);
                p.entregada = false;
                p.finalizada_en = None;
                p.por = "sistema".into();
                p.decision = Value::Null;
                if bloqueado || p.solo_persona {
                    p.estado = "pendiente".into();
                } else if let Some(Err(e)) = meta.as_ref().filter(|m| m.es_sala)
                    .map(|m| super::super::salas::validar_herramienta_sandbox_sala(Path::new(&m.cwd), &p.herramienta, &p.entrada)) {
                    p.estado = "denegado".into();
                    p.por = "politica".into();
                    p.decision = json!({"permitir":false,"mensaje":e});
                } else if mutex(&self.permisos.reglas_sesion.0).get(&clave.hilo_id).is_some_and(|r| r.permite(&p)) {
                    p.estado = "aprobado".into();
                    p.por = "sesion".into();
                    p.decision = json!({"permitir":true});
                } else if meta.as_ref().is_some_and(|m| decidir_auto_aprobacion(m, &p.herramienta)) {
                    p.estado = "aprobado".into();
                    p.por = "politica".into();
                    p.decision = json!({"permitir":true});
                } else {
                    p.estado = "pendiente".into();
                }
                p
            }
            _ => {
                let Some(mut p) = previo else { return error("Permiso no encontrado"); };
                if p.estado == "pendiente" && p.expira_en <= ahora {
                    p.estado = "expirado".into();
                    p.entrada = Value::Null;
                    if accion != "permiso_estado" { return error("El permiso expiró"); }
                    return p.estado();
                }
                if accion == "permiso_estado" { return p.estado(); }
                if accion == "motor_permiso_entregado" && matches!(p.estado.as_str(), "aprobado" | "denegado") {
                    if req["fallo"] != true && !p.entregada && p.estado == "aprobado" && p.por == "persona"
                        && p.decision["siempre"].as_str() == Some(p.herramienta.as_str()) && p.ordinaria()
                        && self.gen_alojado(&clave.hilo_id) == Some(clave.gen)
                        && p.alcance.as_deref() == meta.as_ref().and_then(|m| Alcance::de(m, clave.gen)).as_ref()
                    {
                        recordar = p.alcance.clone();
                    }
                    p.decision = Value::Null;
                    if req["fallo"] == true {
                        if p.es_sala && p.estado == "denegado" && p.por == "politica" {
                            p.estado = "cancelado".into();
                            p.entregada = true;
                            p.borrar_carga();
                        } else {
                            p.estado = "pendiente".into();
                            p.entregada = false;
                        }
                        p.por = "sistema".into();
                    } else {
                        p.entregada = true;
                        p.borrar_carga();
                    }
                } else {
                    let puede_cancelar = accion == "permiso_cancelar" && !p.entregada
                        && matches!(p.estado.as_str(), "aprobado" | "denegado");
                    if p.estado != "pendiente" && !puede_cancelar { return error("El permiso ya no está pendiente"); }
                    match accion {
                        "permiso_resolver" | "mcp_responder_permiso" => {
                            let permitir = if accion == "mcp_responder_permiso" {
                                if p.es_sala || meta.as_ref().is_some_and(|m| m.es_sala) { return error("Los permisos de una Sala no se responden por MCP"); }
                                if meta.is_none() { return error("Hilo de destino desconocido"); }
                                if p.solo_persona { return error("Solicitud reservada a la persona"); }
                                let Some(permitir) = req["permitir"].as_bool() else { return error("Falta permitir"); };
                                if permitir && (actor.is_none() || actor == Some(clave.hilo_id.as_str())
                                    || meta.as_ref().is_none_or(|m| modo_efectivo(m) == "plan" || m.es_sala || m.webhook_restringido || m.forzar_sin_bypass_http)) {
                                    return error("Aprobación MCP no autorizada para el hilo destino");
                                }
                                permitir
                            } else {
                                match req["decision"].as_str() {
                                    Some("permitir") => true,
                                    Some("denegar") => false,
                                    _ => return error("Decisión de permiso inválida"),
                                }
                            };
                            if permitir && !interaccion_personal_nativa(&p.herramienta)
                                && (p.es_sala || meta.as_ref().is_some_and(|m| m.es_sala)) {
                                let Some(m) = meta.as_ref().filter(|m| m.es_sala) else { return error("Sandbox de Sala no disponible"); };
                                let entrada = req["respuestaMotor"].get("entrada").filter(|v| !v.is_null()).unwrap_or(&p.entrada);
                                if let Err(e) = super::super::salas::validar_herramienta_sandbox_sala(Path::new(&m.cwd), &p.herramienta, entrada) {
                                    return error(e);
                                }
                            }
                            p.estado = if permitir { "aprobado" } else { "denegado" }.into();
                            p.por = if accion == "mcp_responder_permiso" { "agente" } else { "persona" }.into();
                            p.decision = req["respuestaMotor"].as_object().filter(|_| actor.is_none())
                                .map(|o| Value::Object(o.clone())).unwrap_or_else(|| json!({}));
                            p.decision["permitir"] = json!(permitir);
                            if accion == "mcp_responder_permiso" && !permitir && req["mensaje"].is_string() {
                                p.decision["mensaje"] = req["mensaje"].clone();
                            }
                        }
                        "permiso_cancelar" => {
                            p.estado = "cancelado".into();
                            p.por = "sistema".into();
                            p.entregada = true;
                            p.borrar_carga();
                        }
                        _ => return error("Acción de permiso desconocida"),
                    }
                }
                p
            }
        };
        nuevo.finalizada_en = (nuevo.estado != "pendiente").then_some(ahora);
        if let Some(dek) = &dek {
            if let Err(e) = self.guardar_permiso(dek, &nuevo, req["eventoId"].as_str()) { return error(e); }
        } else if accion != "permiso_cancelar" {
            return error("DAEMON_LOCKED: no hay DEK para persistir el permiso");
        }
        if let Some(alcance) = recordar {
            let mut reglas = mutex(&self.permisos.reglas_sesion.0);

            if let Some(r) = reglas.get_mut(&clave.hilo_id).filter(|r| Arc::ptr_eq(&r.alcance, &alcance)) {
                r.herramientas.insert(nuevo.herramienta.clone());
            }
        }
        mutex(&self.permisos.solicitudes.0).insert(clave, nuevo.clone());
        if dek.is_some() {
            self.observar_permiso(&nuevo.clave.hilo_id,nuevo.clave.gen,&nuevo.clave.request_id,
                nuevo.interaccion,nuevo.estado=="pendiente",nuevo.estado=="cancelado");
        }
        let tipo = if nuevo.estado == "pendiente" { "permiso_pendiente" } else { "permiso_estado" };
        let mut v = nuevo.estado();
        if matches!(nuevo.estado.as_str(), "aprobado" | "denegado") && !nuevo.entregada {
            return v;
        }
        let seq = self.bus.publicar("permisos", tipo, v.clone());
        v["seq"] = json!(seq);
        v
    }
}
