//! Núcleo de la ventana: anillo de eventos rehidratable, registro de hilos y permisos pendientes.

#![forbid(unsafe_code)]

use crate::motor::daemon::{decidir_auto_aprobacion, BusEventos, MetaHilo};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

pub const CAPACIDAD_ANILLO_GUI: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub enum Interceptacion {
    Normal,

    Pendiente,

    AutoAprobar { hilo: String, request_id: String, nombre: String },
    AutoDenegar { hilo: String, request_id: String, mensaje: String },
}

#[derive(Debug, Clone)]
pub(crate) struct PermisoPendienteGui {
    hilo: String,
    pub(crate) gen: Value,
    nombre: String,
    entrada: Value,
    ev: Value,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnoMotor {
    pub(crate) turno_id: String,
    pub(crate) conv_id: String,
}

#[derive(Default)]
struct MotoresAlojados {
    epoca: u64,
    hilos: BTreeMap<String, (u64, String)>,
}

pub struct NucleoGui {
    pub bus: Arc<BusEventos>,
    hilos: Mutex<HashMap<String, MetaHilo>>,

    turnos_motor: Mutex<HashMap<String, TurnoMotor>>,
    turnos_locales: Mutex<BTreeSet<String>>,
    motores_alojados: Mutex<MotoresAlojados>,
    pendientes: Mutex<HashMap<String, PermisoPendienteGui>>,
    modo_salida: Mutex<Option<String>>,

    vistos: Mutex<BTreeSet<String>>,
}

fn guardia<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl NucleoGui {
    pub fn nuevo() -> Arc<Self> {
        Arc::new(Self {
            bus: BusEventos::nuevo(CAPACIDAD_ANILLO_GUI),
            hilos: Mutex::new(HashMap::new()),
            turnos_motor: Mutex::new(HashMap::new()),
            turnos_locales: Mutex::default(),
            motores_alojados: Mutex::default(),
            pendientes: Mutex::new(HashMap::new()),
            modo_salida: Mutex::new(None),
            vistos: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn sincronizar(&self, estado: &Value) -> Result<usize, String> {
        self.sincronizar_hilos(estado).map(|hilos| hilos.len())
    }

    pub(crate) fn sincronizar_hilos(&self, estado: &Value) -> Result<Vec<MetaHilo>, String> {
        let lista: Vec<MetaHilo> = match estado.get("hilos") {
            Some(v) if v.is_array() => serde_json::from_value(v.clone()).map_err(|e| format!("hilos inválidos: {e}"))?,
            Some(_) => return Err("`hilos` debe ser un arreglo".into()),
            None if estado.get("chats").is_some() => return Err("Se esperaba `hilos` en el estado del espacio".into()),
            None => Vec::new(),
        };
        let delegado = estado["preferencias"]["nivelControlDelegado"].as_str().unwrap_or_default();
        let presentes: BTreeSet<&str> = lista.iter().map(|m| m.hilo_id.as_str()).filter(|id| !id.trim().is_empty()).collect();
        let mut g = guardia(&self.hilos);
        if estado["reemplazar"].as_bool() == Some(true) {
            g.retain(|id, m| presentes.contains(id.as_str()) || m.creado_por_rust);
        }
        if let Some(ids) = estado.get("eliminar").and_then(Value::as_array) {
            for id in ids.iter().filter_map(Value::as_str) {
                if !presentes.contains(id) {
                    g.remove(id);
                }
            }
        }
        let mut normalizados = Vec::with_capacity(lista.len());
        for mut m in lista.into_iter().filter(|m| !m.hilo_id.trim().is_empty()) {
            if m.nivel_control_delegado.is_empty() {
                m.nivel_control_delegado = delegado.to_owned();
            }
            if let Some(prev) = g.get(&m.hilo_id) {
                if m.modo_rama.is_none() && (prev.conv_id.is_empty() || m.conv_id.is_empty() || prev.conv_id == m.conv_id) {
                    m.modo_rama = prev.modo_rama.clone();
                }
                m.completar_vinculo(prev);
                if !prev.modo_techo.is_empty() && (m.modo_techo.is_empty() || nivel(&m.modo_techo) > nivel(&prev.modo_techo)) {
                    m.modo_techo = prev.modo_techo.clone();
                }
            }
            g.insert(m.hilo_id.clone(), m.clone());
            normalizados.push(m);
        }
        guardia(&self.turnos_motor)
            .retain(|hilo, turno| g.get(hilo).is_some_and(|m| m.conv_id == turno.conv_id));
        Ok(normalizados)
    }

    pub fn fijar_techo_por_persona(&self, hilo: &str, modo: &str) -> Result<MetaHilo, String> {
        crate::motor::daemon::validar_modo_techo(modo)?;
        let mut hilos = guardia(&self.hilos);
        let meta = hilos.get_mut(hilo).ok_or_else(|| format!("Hilo desconocido «{hilo}»"))?;
        meta.modo = modo.to_owned();
        meta.modo_techo = modo.to_owned();
        Ok(meta.clone())
    }

    pub fn meta(&self, hilo: &str) -> Option<MetaHilo> {
        guardia(&self.hilos).get(hilo).cloned()
    }

    pub(crate) fn registrar_turno_motor(
        &self, hilo: &str, turno_id: &str, conv_id: &str,
    ) -> Result<TurnoMotor, String> {
        let hilos = guardia(&self.hilos);
        if hilos.get(hilo).is_none_or(|m| m.conv_id != conv_id) {
            return Err("La conversación del hilo cambió".into());
        }
        let turno = TurnoMotor { turno_id: turno_id.into(), conv_id: conv_id.into() };
        guardia(&self.turnos_motor).insert(hilo.into(), turno.clone());
        Ok(turno)
    }

    pub(crate) fn turno_motor(&self, hilo: &str) -> Option<TurnoMotor> {
        guardia(&self.turnos_motor).get(hilo).cloned()
    }

    pub(crate) fn quitar_turno_motor(&self, hilo: &str) {
        guardia(&self.turnos_motor).remove(hilo);
    }

    pub(crate) fn epoca_motores_alojados(&self) -> u64 {
        guardia(&self.motores_alojados).epoca
    }

    pub(crate) fn sincronizar_motores_alojados(&self, epoca: u64, lista: &Value) {
        let Some(lista) = lista.as_array() else { return; };
        let mut estado = guardia(&self.motores_alojados);
        if estado.epoca == epoca {
            estado.hilos = lista.iter().filter_map(|m| {
                let proveedor = m["proveedor"].as_str().unwrap_or("claude");
                Some((m["hiloId"].as_str()?.to_owned(), (m["gen"].as_u64()?, proveedor.to_owned())))
            }).collect();
        }
    }

    pub(crate) fn marcar_motor_alojado(&self, hilo: &str, motor: Option<(u64, &str)>) {
        let mut estado = guardia(&self.motores_alojados);
        estado.epoca += 1;
        if let Some((gen, proveedor)) = motor {
            estado.hilos.insert(hilo.to_owned(), (gen, proveedor.into()));
        } else {
            estado.hilos.remove(hilo);
        }
    }

    pub(crate) fn motores_alojados(&self) -> BTreeMap<String, (u64, String)> {
        guardia(&self.motores_alojados).hilos.clone()
    }

    pub(crate) fn proveedor_alojado(&self, hilo: &str) -> Option<String> {
        guardia(&self.motores_alojados).hilos.get(hilo).map(|(_, p)| p.clone())
    }

    pub(crate) fn motor_alojado(&self, hilo: &str) -> bool {
        guardia(&self.motores_alojados).hilos.contains_key(hilo)
    }

    pub(crate) fn claude_alojado(&self, hilo: &str) -> bool {
        guardia(&self.motores_alojados).hilos.get(hilo).is_some_and(|(_, p)| p == "claude")
    }

    pub fn hilos(&self) -> Vec<MetaHilo> {
        let mut v: Vec<MetaHilo> = guardia(&self.hilos).values().cloned().collect();
        v.sort_by(|a, b| a.hilo_id.cmp(&b.hilo_id));
        v
    }

    pub(crate) fn reservar_rama(&self, principal: &str, identificador: String, conv: String,
        proveedor: &str, nombre: &str, modo_rama: &str, permisos: Option<&str>) -> Result<MetaHilo,String> {
        let mut hilos = guardia(&self.hilos);
        let origen = hilos.get(principal).ok_or("Hilo principal desconocido")?;
        if origen.principal().is_some() || origen.es_sala { return Err("Sólo el hilo principal puede crear ramas".into()); }

        if origen.webhook_restringido || origen.forzar_sin_bypass_http {
            return Err("Una corrida HTTP no puede crear ramas".into());
        }
        crate::motor::daemon::autorizar_accion_mcp("rama_crear", &Value::Null, Some(origen), false)?;
        let efectivo = crate::motor::daemon::modo_efectivo(origen);
        let modo = permisos.unwrap_or(&efectivo);
        crate::motor::daemon::validar_modo_techo(modo)?;
        if modo != efectivo && nivel(modo) >= nivel(&efectivo) {
            return Err("La rama excede los permisos del principal".into());
        }
        if hilos.contains_key(&identificador) { return Err("El identificador de rama ya está ocupado".into()); }
        let indice = hilos.values().filter(|m| m.principal() == Some(principal))
            .filter_map(|m| m.rama_indice).max().unwrap_or(0) + 1;
        let m = MetaHilo { hilo_id:identificador, chat_id:Some(format!("chat-{conv}")), conv_id:conv, proveedor:proveedor.into(), cwd:origen.cwd.clone(),
            modo:modo.into(), modo_techo:modo.into(), principal_id:Some(principal.into()), rama_indice:Some(indice),
            creado_por_rust:true,
            modo_rama:Some(modo_rama.into()),
            rama_nombre:Some(if nombre.trim().is_empty() { format!("Rama {indice}") } else { nombre.trim().chars().take(100).collect() }),
            ..Default::default() };
        hilos.insert(m.hilo_id.clone(), m.clone());
        Ok(m)
    }

    pub fn interceptar_hilo(&self, payload: &mut Value) -> Interceptacion {
        let hilo = payload.get("hilo").and_then(Value::as_str).unwrap_or("").to_owned();
        if hilo.is_empty() {
            return Interceptacion::Normal;
        }
        guardia(&self.vistos).insert(hilo.clone());
        let tipo = payload["ev"]["tipo"].as_str().unwrap_or("").to_owned();
        let request_id = payload["ev"]["request_id"].as_str().unwrap_or("").to_owned();
        match tipo.as_str() {
            "permiso" if !request_id.is_empty() => {
                let nombre = payload["ev"]["nombre"].as_str().unwrap_or("").to_owned();
                let solo_persona = crate::motor::daemon::peticion_solo_persona(
                    &nombre, payload["ev"]["interaccion"] == true);
                if solo_persona {
                    payload["ev"]["soloPersona"] = json!(true);
                }
                if let Some(m) = self.meta(&hilo).filter(|m| m.es_sala && !solo_persona) {
                    if let Err(mensaje) = crate::motor::salas::validar_herramienta_sandbox_sala(
                        std::path::Path::new(&m.cwd), &nombre, &payload["ev"]["entrada"]) {
                        return Interceptacion::AutoDenegar { hilo, request_id, mensaje };
                    }
                }
                let auto = !solo_persona && self.meta(&hilo).is_some_and(|m| decidir_auto_aprobacion(&m, &nombre));
                if auto {
                    return Interceptacion::AutoAprobar { hilo, request_id, nombre };
                }
                guardia(&self.pendientes)
                    .insert(request_id, PermisoPendienteGui { hilo:hilo.clone(), gen:payload["gen"].clone(), nombre,
                        entrada:payload["ev"]["entrada"].clone(), ev:payload["ev"].clone() });
                self.numerar(&hilo, payload);
                Interceptacion::Pendiente
            }
            "permiso_cancelado" => {
                guardia(&self.pendientes).remove(&request_id);
                self.numerar(&hilo, payload);
                Interceptacion::Normal
            }
            "turno" | "terminado" => {
                guardia(&self.pendientes).retain(|_, p| p.hilo != hilo);
                self.numerar(&hilo, payload);
                Interceptacion::Normal
            }
            _ => {
                self.numerar(&hilo, payload);
                Interceptacion::Normal
            }
        }
    }

    pub(crate) fn numerar(&self, hilo: &str, payload: &mut Value) {
        match payload["ev"]["tipo"].as_str() {
            Some("turno" | "terminado") => self.marcar_turno_local(hilo, false),
            Some("pensando" | "texto_inicio" | "texto" | "herramienta" | "permiso") => {
                self.marcar_turno_local(hilo, true);
            }
            _ => {}
        }
        let cuerpo = json!({ "gen": payload.get("gen").cloned().unwrap_or(Value::Null), "ev": payload.get("ev").cloned().unwrap_or(Value::Null) });
        let seq = self.bus.publicar(&format!("hilo:{hilo}"), "hilo", cuerpo);
        payload["seq"] = json!(seq);
    }

    pub(crate) fn marcar_turno_local(&self, hilo: &str, abierto: bool) {
        let mut turnos = guardia(&self.turnos_locales);
        if abierto {
            turnos.insert(hilo.to_owned());
        } else {
            turnos.remove(hilo);
        }
    }

    pub(crate) fn turno_local_abierto(&self, hilo: &str) -> bool {
        guardia(&self.turnos_locales).contains(hilo)
    }

    pub fn quitar_pendiente(&self, request_id: &str) -> bool {
        guardia(&self.pendientes).remove(request_id).is_some()
    }

    pub(crate) fn permisos_mcp(&self, datos: &Value) -> Value {
        let hilos = guardia(&self.hilos);
        let pendientes = guardia(&self.pendientes);
        let permisos: Vec<_> = pendientes.iter().filter_map(|(id,p)| {
            let m = hilos.get(&p.hilo)?;
            if m.es_sala || p.ev["soloPersona"] == true
                || datos["hilo"].as_str().is_some_and(|h| !h.is_empty() && h != p.hilo)
                || datos["flujo"].as_str().is_some_and(|f| !f.is_empty() && f != m.flujo_id) { return None; }
            Some(json!({"hilo":p.hilo,"proveedor":m.proveedor,"modo":m.modo,"flujo":m.flujo_id,"rol":m.rol,
                "request_id":id,"nombre":p.nombre,"descripcion":p.ev["descripcion"]}))
        }).collect();
        json!({"ok":true,"total":permisos.len(),"permisos":permisos})
    }

    pub(crate) fn tomar_permiso_mcp(&self, hilo: &str, id: &str, actor: Option<&str>, permitir: bool) -> Result<PermisoPendienteGui,String> {
        let meta = self.meta(hilo).ok_or("Hilo de destino desconocido")?;
        if meta.es_sala { return Err("Los permisos de una Sala no se responden por MCP".into()); }
        let mut pendientes = guardia(&self.pendientes);
        let p = pendientes.get(id).filter(|p| p.hilo == hilo).ok_or("No hay un permiso pendiente con ese request_id")?;
        if p.ev["soloPersona"] == true { return Err("Solicitud reservada a la persona".into()); }
        if permitir && (actor.is_none() || actor == Some(hilo) || meta.webhook_restringido
            || meta.forzar_sin_bypass_http || crate::motor::daemon::modo_efectivo(&meta) == "plan") {
            return Err("Aprobación MCP no autorizada para el hilo destino".into());
        }
        pendientes.remove(id).ok_or_else(|| "El permiso ya no está pendiente".into())
    }

    pub(crate) fn reponer_permiso(&self, id: &str, p: PermisoPendienteGui) {
        guardia(&self.pendientes).entry(id.into()).or_insert(p);
    }

    pub(crate) fn verificar_permiso_sala(&self, hilo: &str, id: &str, entrada: Option<&Value>) -> Result<(),String> {
        let Some(m) = self.meta(hilo).filter(|m| m.es_sala) else { return Ok(()); };
        let pendientes = guardia(&self.pendientes);
        let p = pendientes.get(id).filter(|p| p.hilo == hilo).ok_or("Permiso de Sala desconocido")?;
        if crate::motor::daemon::interaccion_personal_nativa(&p.nombre) { return Ok(()); }
        crate::motor::salas::validar_herramienta_sandbox_sala(std::path::Path::new(&m.cwd), &p.nombre, entrada.unwrap_or(&p.entrada))
    }

    pub fn pendientes_json(&self) -> Vec<Value> {
        let mut v: Vec<(String, PermisoPendienteGui)> = guardia(&self.pendientes).iter().map(|(k, p)| (k.clone(), p.clone())).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v.into_iter().map(|(rid, p)| json!({ "sesionId": p.hilo, "request_id": rid, "nombre": p.nombre, "entrada": p.entrada })).collect()
    }

    pub fn eventos_perdidos(&self, desde: &HashMap<String, u64>) -> (Vec<Value>, Vec<String>) {
        let normal: HashMap<String, u64> =
            desde.iter().map(|(k, v)| (if k.contains(':') { k.clone() } else { format!("hilo:{k}") }, *v)).collect();
        let d = self.bus.drenar(&normal);
        let eventos = d
            .eventos
            .into_iter()
            .filter_map(|e| {
                let sid = e.canal.strip_prefix("hilo:")?.to_owned();
                Some(json!({ "sesionId": sid, "seq": e.seq, "tipo": "hilo", "payload": e.payload }))
            })
            .collect();
        let mut truncados: Vec<String> =
            d.truncado.into_iter().filter(|(_, t)| *t).filter_map(|(c, _)| c.strip_prefix("hilo:").map(str::to_owned)).collect();
        truncados.sort();
        (eventos, truncados)
    }

    pub fn sesiones_json(&self) -> Vec<Value> {
        self.hilos()
            .into_iter()
            .map(|m| {
                json!({
                    "sesionId": m.hilo_id,
                    "conv": m.conv_id,
                    "idProveedor": m.proveedor,
                    "proveedor": m.proveedor,
                    "flujo": m.flujo_id,
                    "modo": m.modo,
                })
            })
            .collect()
    }

    pub fn candidatos_sesion(&self) -> Vec<String> {
        let mut set = guardia(&self.vistos).clone();
        set.extend(guardia(&self.hilos).keys().cloned());
        set.into_iter().collect()
    }

    pub fn fijar_modo_salida(&self, modo: &str) {
        *guardia(&self.modo_salida) = Some(modo.to_owned());
    }

    pub fn modo_salida(&self) -> Option<String> {
        guardia(&self.modo_salida).clone()
    }
}

fn nivel(modo: &str) -> u8 {
    match modo {
        "plan" => 0,
        "default" | "" => 1,
        "acceptEdits" | "auto" | "dontAsk" => 2,
        "bypassPermissions" => 3,
        _ => 1,
    }
}

pub fn terminales_json(lista_pty: &Value) -> Vec<Value> {
    lista_pty
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| {
                    let titulo = t.get("titulo").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| t["comando"].as_str()).unwrap_or("Terminal");
                    json!({ "sesionId": t["sesionId"], "titulo": titulo, "cwd": t["cwd"], "cols": t["cols"], "rows": t["rows"], "vivo": t["vivo"], "hilo": t["hilo"] })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn validar_modo_salida(modo: &str) -> Result<&'static str, String> {
    match modo {
        "conservar_daemon" => Ok("conservar_daemon"),
        "apagar_todo" => Ok("apagar_todo"),
        otro => Err(format!("Modo de salida desconocido: «{otro}» (usa conservar_daemon o apagar_todo)")),
    }
}

pub fn mcp_temporal_huerfano(nombre: &str, pid_vivo: impl Fn(u32) -> bool) -> bool {
    let Some(base) = nombre.strip_prefix("mcp-").and_then(|n| n.strip_suffix(".json")) else {
        return false;
    };
    let mut partes = base.rsplitn(3, '-');
    let (Some(n), Some(pid), Some(_slug)) = (partes.next(), partes.next(), partes.next()) else {
        return false;
    };
    if n.parse::<u64>().is_err() {
        return false;
    }
    match pid.parse::<u32>() {
        Ok(p) if p > 0 => !pid_vivo(p),
        _ => false,
    }
}
