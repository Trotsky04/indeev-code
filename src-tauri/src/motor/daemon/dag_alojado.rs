//! Ejecución de flujos dentro del daemon.

use super::{ahora_ms, mutex, EmisorEventos, EstadoDaemon, MetaHilo, NucleoDaemon};
use crate::motor::auth::{abrir_sobre_scratch, es_sobre_scratch, sellar_scratch};
use crate::motor::dag_tokio::{
    actualizar_paso, acuse_guardado, corrida_activa, ejecutar_dag, es_pipeline_dag, extraer_pasos_confirmados_reanudacion,
    extraer_salida_agente, guardar_corrida_en, inspeccionar_grafo_flujo, leer_corridas_en,
    normalizar_corrida_persistida, normalizar_entrada, puertos_salientes_nodo, registro_de,
    validar_id_flujo, validar_operacion_id_opcional, CallbackPasoCorrida, ControlCorrida,
    DefinicionFlujo, EjecutorAgentico, FuturoAgentico, MotorDag, OpcionesCorrida,
    PeticionAgentica, AAD_DEFINICIONES, MAX_CORRIDAS_POR_FLUJO,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{oneshot, Notify};
use zeroize::Zeroizing;

fn operacion_pasante(req: &Value, actor: Option<&MetaHilo>) -> Result<Option<[u8; 32]>, String> {
    let op = validar_operacion_id_opcional(req.get("operacion_id").or_else(|| req.get("operacionId")))?;
    let origen = actor.map(|m| match m.chat_id.as_deref().filter(|s| !s.is_empty()) {
        Some(id) => json!(["chat", id]),
        None => json!(["hilo", m.hilo_id, m.conv_id]),
    });
    Ok(op.map(|id| Sha256::digest(json!([origen,id]).to_string().as_bytes()).into()))
}

#[derive(Default)]
pub(super) struct DagAlojado {
    motor: Arc<MotorDag>,
    persistencia: Mutex<()>,
    admision: Mutex<()>,
    ejecutor_pasantes_fijado: Mutex<bool>,
    definiciones_cargadas: Mutex<bool>,
    corridas: Mutex<HashMap<String, Corrida>>,
    hilos: Mutex<HashMap<String, HiloDag>>,
    operaciones_reanudacion: Mutex<HashMap<String, (String, Value)>>,
    corridas_reanudando: Mutex<HashMap<String, String>>,
}

struct Corrida {
    flujo: String,
    viva: Option<Arc<CorridaViva>>,

    respaldo: Option<Value>,
}

struct CorridaViva {
    flujo_id: String,
    corrida_id: String,
    registro: Mutex<Value>,
    chat_mcp: Option<String>,
    control: Arc<ControlCorrida>,
    nodo_liberado: Notify,
    ordenes_cancelacion: Mutex<Option<Vec<String>>>,
}

impl CorridaViva {
    fn registro_actual(&self) -> Value {
        mutex(&self.registro).clone()
    }
}

struct HiloDag {
    correcciones: Vec<Zeroizing<String>>,
    nodo: String,
    intento: u64,
    rol: String,
    meta: MetaHilo,
    corrida: Arc<CorridaViva>,
}

pub(super) fn es_accion(accion: &str) -> bool {
    matches!(
        accion,
        "flujo_v2_sincronizar_definiciones"
            | "flujo_v2_ejecutar_dag"
            | "flujo_v2_reanudar_corrida"
            | "flujo_v2_validar_grafo"
            | "flujo_v2_cancelar_corrida"
            | "flujo_v2_corridas_listar"
            | "flujo_v2_encolar_pasante"
            | "flujo_v2_estado_cola"
    )
}

pub fn catalogo_roles_flujo() -> Value {
    json!({
        "ok": true,
        "roles": [
            {
                "tipo": "orquestador",
                "nombre": "Orquestador",
                "prompt": "Coordinas el trabajo. Divide la tarea, delega con la herramienta consultar a los demás roles (eligiendo modo_ejecucion \"main\" o \"efimero\" según convenga), integra sus respuestas y verifica antes de dar algo por terminado."
            },
            {
                "tipo": "juez",
                "nombre": "Juez",
                "prompt": "Revisas de forma adversarial lo que te envían: busca errores, riesgos, supuestos sin verificar y huecos. Responde con hallazgos concretos, su evidencia y un veredicto claro."
            },
            {
                "tipo": "datos",
                "nombre": "Contexto de datos",
                "prompt": "Eres la fuente de verdad sobre datos, esquemas y bóvedas locales. Responde con evidencia verificada de sólo lectura. No modificas datos sin instrucción explícita."
            },
            {
                "tipo": "plataforma",
                "nombre": "Acceso a la plataforma",
                "prompt": "Tienes acceso a la plataforma, CLIs e infraestructura del equipo. Ejecutas diagnósticos y operaciones con cuidado, explicas el impacto y reportas el resultado."
            },
            {
                "tipo": "investigador",
                "nombre": "Investigador",
                "prompt": "Investigas a fondo en el código y la documentación de tu proyecto y respondes con hallazgos citados (archivo:línea o URL)."
            },
            {
                "tipo": "implementador",
                "nombre": "Implementador",
                "prompt": "Implementas los cambios que te piden, con pruebas, y respondes con un resumen del diff y cómo se verificó."
            },
            {
                "tipo": "personalizado",
                "nombre": "Personalizado",
                "prompt": ""
            }
        ]
    })
}

pub fn es_envio_intento_temporal(datos: &Value) -> bool {
    datos
        .as_object()
        .is_some_and(|o| o.contains_key("corrida_id") || o.contains_key("corridaId") || o.contains_key("intento"))
}

pub fn validar_selector_intento_temporal<'a>(
    datos: &'a Value,
) -> Result<(&'a str, &'a str, &'a str, &'a str, Option<u64>), String> {
    let flujo_id = datos["id"]
        .as_str()
        .or_else(|| datos["flujo_id"].as_str())
        .or_else(|| datos["flujoId"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Falta id del flujo.")?;
    let rol = datos["rol"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Falta rol de destino.")?;
    let mensaje = datos["mensaje"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("Falta mensaje para intervenir en el intento.")?;
    if datos.get("al_vuelo").and_then(Value::as_bool) == Some(false)
        || datos.get("alVuelo").and_then(Value::as_bool) == Some(false)
    {
        return Err("La intervención sobre un intento temporal exige al_vuelo != false.".into());
    }
    let corrida_id = datos
        .get("corrida_id")
        .filter(|v| !v.is_null())
        .or_else(|| datos.get("corridaId").filter(|v| !v.is_null()))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("corrida_id es obligatorio y no puede estar vacío al intervenir un intento temporal.")?;
    validar_id_flujo(corrida_id).map_err(|_| "corrida_id inválido.".to_owned())?;
    let intento = match datos.get("intento") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .filter(|&n| n >= 1)
                .ok_or("intento debe ser un entero >= 1.")?;
            Some(n)
        }
    };
    Ok((flujo_id, rol, mensaje, corrida_id, intento))
}

fn slug_flujo_canonico(def: &DefinicionFlujo) -> String {
    let fuente = def
        .slug
        .as_deref()
        .map(|s| s.trim().trim_start_matches('@'))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if def.nombre.trim().is_empty() { &def.id } else { &def.nombre });
    let mut out = String::new();
    for c in fuente.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let limpio: String = out.trim_matches('-').chars().take(38).collect();
    let limpio = limpio.trim_end_matches('-');
    if limpio.is_empty() {
        def.id.clone()
    } else {
        limpio.to_owned()
    }
}

fn nombre_carpeta(cwd: &str) -> String {
    Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(cwd)
        .to_owned()
}

fn flujo_visible_para_actor(def: &DefinicionFlujo, actor: Option<&MetaHilo>) -> bool {
    match actor {
        Some(m) => {
            def.reutilizable
                || (!m.flujo_id.is_empty() && def.id == m.flujo_id)
                || super::super::cobertura_mcp::mismo_proyecto(&def.cwd, &m.cwd)
        }
        None => true,
    }
}

impl NucleoDaemon {
    pub(super) fn info_hilo_dag(
        &self,
        hilo: &str,
    ) -> Option<(String, Option<String>, String, String, u64)> {
        mutex(&self.dag.hilos).get(hilo).and_then(|hd| {
            let fid = (!hd.corrida.flujo_id.is_empty()).then(|| hd.corrida.flujo_id.clone())?;
            let cid = (!hd.corrida.corrida_id.is_empty()).then(|| hd.corrida.corrida_id.clone());
            Some((fid, cid, hd.nodo.clone(), hd.rol.clone(), hd.intento))
        })
    }

    pub(super) fn mapa_hilos_dag(&self) -> HashMap<String, String> {
        mutex(&self.dag.hilos)
            .iter()
            .filter_map(|(k, v)| {
                (!v.corrida.flujo_id.is_empty()).then(|| (k.clone(), v.corrida.flujo_id.clone()))
            })
            .collect()
    }

    pub(super) fn definiciones_dag_activas(&self) -> Vec<DefinicionFlujo> {
        let _ = self.cargar_definiciones_dag();
        self.dag
            .motor
            .listar_definiciones()
            .into_iter()
            .filter_map(|v| v["id"].as_str().and_then(|id| self.dag.motor.definicion(id)))
            .collect()
    }

    pub(super) fn bytes_estimados_dag(&self, flujo_id: &str) -> u64 {
        let ruta_volcado = self.base.join("run/dag").join(format!("{flujo_id}.jsonl"));
        if ruta_volcado.is_file() {
            return 0;
        }
        let registros: Vec<Value> = mutex(&self.dag.corridas)
            .values()
            .filter(|c| c.flujo == flujo_id)
            .filter_map(|c| {
                c.viva
                    .as_ref()
                    .map(|v| v.registro_actual())
                    .or_else(|| c.respaldo.clone())
            })
            .collect();
        registros
            .iter()
            .map(|r| serde_json::to_vec(r).map(|b| b.len() as u64).unwrap_or(0))
            .sum()
    }

    pub(super) fn instantanea_dag_corte(&self, flujo_id: &str) -> Result<Value, String> {
        let id_limpio = validar_id_flujo(flujo_id)?;
        let mut vivas = Vec::new();
        let mut respaldos = Vec::new();
        let mut vivas_ids = HashSet::new();
        {
            let corridas = mutex(&self.dag.corridas);
            for (cid, c) in corridas.iter().filter(|(_, c)| c.flujo == id_limpio) {
                if let Some(v) = &c.viva {
                    vivas_ids.insert(cid.clone());
                    let reg = v.registro_actual();
                    vivas.push(json!({
                        "corridaId": cid,
                        "ts": reg["ts"],
                        "nodosActivos": v.control.nodos_activos(),
                        "cancelada": v.control.cancelada(),
                    }));
                } else if let Some(resp) = &c.respaldo {
                    respaldos.push(json!({
                        "corridaId": cid,
                        "ts": resp["ts"],
                        "ok": resp["ok"],
                    }));
                }
            }
        }
        vivas.sort_by(|a, b| a["corridaId"].as_str().cmp(&b["corridaId"].as_str()));
        let ruta_hist = self.base.join("run/dag").join(format!("{id_limpio}.jsonl"));
        let mut historicas = if ruta_hist.is_file() {
            leer_corridas_en(&ruta_hist, |bytes| {
                self.con_dek(|dek| abrir_sobre_scratch(dek, &format!("daemon-dag:{id_limpio}"), bytes))
                    .ok_or("DAEMON_LOCKED")?
            })?
            .into_iter()
            .map(|r| {
                let viva = vivas_ids.contains(
                    r["corridaId"]
                        .as_str()
                        .or_else(|| r["id"].as_str())
                        .unwrap_or(""),
                );
                normalizar_corrida_persistida(r, viva)
            })
            .collect()
        } else {
            Vec::new()
        };
        historicas.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64().unwrap_or(0)));
        let total_historicas = historicas.len();
        let ultimo_ts_historico = historicas.first().and_then(|r| r["ts"].as_u64());
        let ultimo_estado_corrida = historicas.first().and_then(|r| {
            r["estado"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    r["ok"].as_bool().map(|ok| {
                        if ok {
                            "terminada".to_owned()
                        } else {
                            "fallida".to_owned()
                        }
                    })
                })
        });
        historicas.truncate(10);
        let pasantes = self.dag.motor.estado_cola(&id_limpio, None);
        if pasantes["ok"] != true {
            return Err("No se puede verificar la cola de pasantes para el traspaso.".into());
        }
        Ok(json!({
            "corridasVivas": vivas,
            "corridasRespaldoEnMemoria": respaldos,
            "totalHistoricasEnDisco": total_historicas,
            "ultimoTsCorridaMs": ultimo_ts_historico,
            "ultimoEstadoCorrida": ultimo_estado_corrida,
            "ultimasHistoricas": historicas,
            "colaPasantes": pasantes,
        }))
    }

    pub(super) fn accion_dag(
        self: &Arc<Self>,
        accion: &str,
        req: &Value,
        rt: tokio::runtime::Handle,
    ) -> Value {
        if !self.daemon_propietario {
            return json!({"ok":false,"error":"DAEMON_NO_PROPIETARIO"});
        }
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        if self.esta_bloqueado() || self.detener.load(super::Ordering::Acquire) {
            return json!({"ok":false,"error":"DAEMON_LOCKED"});
        }
        let r = match accion {
            "flujo_v2_sincronizar_definiciones" => self.sincronizar_dag(req).inspect(|_| {
                self.asegurar_ejecutor_pasantes_daemon();
                self.dag.motor.reanudar_pendientes(&rt);
            }),
            "flujo_v2_ejecutar_dag" => self.admitir_dag(req, rt, None),
            "flujo_v2_reanudar_corrida" => self.reanudar_dag(req, rt, None),
            "flujo_v2_validar_grafo" => self.validar_grafo_dag(req, None),
            "flujo_v2_cancelar_corrida" => req["corridaId"]
                .as_str()
                .ok_or("Falta corridaId".into())
                .map(|id| json!({"ok":true,"cancelada":self.cancelar_dag(id)})),
            "flujo_v2_encolar_pasante" | "flujo_v2_estado_cola" => self.pasantes_gui(accion, req),
            "flujo_v2_corridas_listar" => self.listar_dag(req),
            _ => Err("Acción DAG desconocida".into()),
        };
        r.unwrap_or_else(|error| json!({"ok":false,"error":error}))
    }

    fn pasantes_gui(self: &Arc<Self>, accion: &str, req: &Value) -> Result<Value, String> {
        let id = validar_id_flujo(req["flujoId"].as_str().ok_or("Falta flujoId")?)?;
        if accion == "flujo_v2_estado_cola" {
            return Ok(self.dag.motor.estado_cola(&id, req["rol"].as_str()));
        }
        self.cargar_definiciones_dag()?;
        let def = self.dag.motor.definicion(&id)
            .or_else(|| self.buscar_definicion_flujo_daemon(&id).filter(|d| d.id == id))
            .ok_or("El flujo no está sincronizado con el daemon.")?;
        let rol = req["rol"].as_str().ok_or("Falta rol")?.trim();
        if rol.is_empty() || !def.nodos.iter().any(|n| n.rol == rol || n.id == rol) {
            return Err("El rol no pertenece al flujo.".into());
        }
        let techo = serde_json::from_value(req["techo"].clone()).map_err(|_| "Techo de encargo inválido")?;
        self.dag.motor.asegurar_definicion_memoria(def);
        self.asegurar_ejecutor_pasantes_daemon();
        self.dag.motor.encolar_con_origen(&id, rol, req["mensaje"].as_str().ok_or("Falta mensaje")?, techo, true, operacion_pasante(req, None)?)
    }

    pub(super) async fn esperar_pasantes_gui(&self, req: &Value) -> Result<Value, String> {
        let disponible = || self.daemon_propietario && !self.esta_bloqueado()
            && !self.detener.load(super::Ordering::Acquire);
        if !disponible() {
            return Err("El daemon no está disponible para esperar encargos.".into());
        }
        let id = validar_id_flujo(req["flujoId"].as_str().ok_or("Falta flujoId")?)?;
        let roles = serde_json::from_value(req["roles"].clone()).map_err(|_| "Roles no válidos")?;
        let plazo = req["timeoutMs"].as_u64().unwrap_or(600_000);
        let r = self.dag.motor.esperar_pasantes(&id, roles, plazo).await?;
        if !disponible() {
            return Err("El daemon dejó de estar disponible durante la espera.".into());
        }
        Ok(r)
    }

    fn sincronizar_dag(&self, req: &Value) -> Result<Value, String> {
        let flujos = req["flujos"].as_array().ok_or("Falta flujos")?.clone();
        let mut cargadas = mutex(&self.dag.definiciones_cargadas);
        let r = self
            .dag
            .motor
            .sincronizar_definiciones_con(flujos, |defs| {
                let plano = Zeroizing::new(serde_json::to_vec(defs).map_err(|e| e.to_string())?);
                let bytes = self
                    .con_dek(|dek| sellar_scratch(dek, AAD_DEFINICIONES, &plano))
                    .ok_or("DAEMON_LOCKED")??;
                super::sistema::escribir_privado_0600(
                    &self.base.join("flujos_registrados.json"),
                    &bytes,
                )
            })?;
        *cargadas = true;
        Ok(r)
    }

    fn cargar_definiciones_dag(&self) -> Result<(), String> {
        let mut cargadas = mutex(&self.dag.definiciones_cargadas);
        if !*cargadas {
            match std::fs::read(self.base.join("flujos_registrados.json")) {
                Ok(bytes) => {
                    let plano = Zeroizing::new(if es_sobre_scratch(&bytes) {
                        self.con_dek(|dek| abrir_sobre_scratch(dek, AAD_DEFINICIONES, &bytes))
                            .ok_or("DAEMON_LOCKED")??
                    } else {
                        bytes
                    });
                    let flujos = serde_json::from_slice(&plano).map_err(|e| e.to_string())?;
                    self.dag
                        .motor
                        .sincronizar_definiciones_con(flujos, |_| Ok(()))?;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            *cargadas = true;
        }
        Ok(())
    }

    fn admitir_dag(
        self: &Arc<Self>,
        req: &Value,
        rt: tokio::runtime::Handle,
        actor: Option<&MetaHilo>,
    ) -> Result<Value, String> {
        let mut opts: OpcionesCorrida = if req["opciones"].is_null() {
            OpcionesCorrida::default()
        } else {
            serde_json::from_value(req["opciones"].clone()).map_err(|e| e.to_string())?
        };
        let id = match opts.corrida_id.as_deref() {
            Some(id) => validar_id_flujo(id).map_err(|_| "Identificador de corrida inválido")?,
            None => format!("run_{}", &super::token_nuevo_hex()[..32]),
        };
        let aceptada = |flujo: &str, duplicada| json!({"ok":true,"flujoId":flujo,"corridaId":id,"aceptada":true,"duplicada":duplicada});
        if let Some(corrida) = mutex(&self.dag.corridas).get(&id) {
            return Ok(aceptada(&corrida.flujo, true));
        }
        let mut def: DefinicionFlujo = if !req["flujo"].is_null() {
            serde_json::from_value(req["flujo"].clone())
                .map_err(|e| format!("Definición de flujo inválida: {e}"))?
        } else {
            let flujo = req["flujoId"]
                .as_str()
                .ok_or("Falta flujoId o la definición del flujo")?;
            self.cargar_definiciones_dag()?;
            self.dag
                .motor
                .definicion(flujo.trim())
                .ok_or("Flujo no sincronizado con el daemon")?
        };
        if req["flujo"].is_null() {
            super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut def);
        }
        let chat_mcp = actor.map(|actor| {
            super::super::cobertura_mcp::validar_flujo(&def, actor)?;
            super::super::cobertura_mcp::chat(actor).map(str::to_owned)
        }).transpose()?;
        let flujo = validar_id_flujo(&def.id)?;
        def.id = flujo.clone();
        if self
            .leer_corridas_dag(&flujo)?
            .iter()
            .any(|r| r["corridaId"] == id)
        {
            return Ok(aceptada(&flujo, true));
        }
        opts.corrida_id = Some(id.clone());
        let ts_inicio = ahora_ms();
        self.registrar_apertura_observacion_tokens(ts_inicio);
        let entrada_norm = normalizar_entrada(&def, req["entrada"].clone(), opts.es_http);
        let registro = json!({
            "id": id,
            "corridaId": id,
            "flujoId": flujo,
            "ts": ts_inicio,
            "enCurso": true,
            "activa": true,
            "ok": true,
            "entrada": entrada_norm,
            "reanudadaDe": opts.reanudada_de,
            "pasos": opts.pasos_confirmados,
            "enVuelo": [],
            "salidaFinal": null,
        });
        let viva = Arc::new(CorridaViva {
            flujo_id: flujo.clone(),
            corrida_id: id.clone(),
            registro: Mutex::new(registro.clone()),
            chat_mcp,
            control: Arc::new(ControlCorrida::default()),
            nodo_liberado: Notify::new(),
            ordenes_cancelacion: Mutex::new(Some(Vec::new())),
        });
        mutex(&self.dag.corridas).insert(
            id.clone(),
            Corrida {
                flujo: flujo.clone(),
                viva: Some(viva.clone()),
                respaldo: None,
            },
        );
        if let Err(e) = self.guardar_resultado_dag(&registro) {
            mutex(&self.dag.corridas).remove(&id);
            return Err(e);
        }
        let (n, entrada) = (self.clone(), req["entrada"].clone());
        rt.spawn(async move {
            n.correr_dag(def, entrada, opts, viva).await;
        });
        Ok(aceptada(&flujo, false))
    }

    fn reanudar_dag(
        self: &Arc<Self>,
        req: &Value,
        rt: tokio::runtime::Handle,
        actor: Option<&MetaHilo>,
    ) -> Result<Value, String> {
        let flujo_raw = req["flujo_id"]
            .as_str()
            .or_else(|| req["flujoId"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Falta flujo_id para reanudar la corrida.")?;
        let corrida_origen_id = req["corrida_id"]
            .as_str()
            .or_else(|| req["corridaId"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Falta corrida_id de origen para reanudar.")?;
        validar_id_flujo(corrida_origen_id).map_err(|_| "corrida_id inválido.".to_owned())?;
        let op_id = validar_operacion_id_opcional(
            req.get("operacion_id").or_else(|| req.get("operacionId")),
        )?;

        self.cargar_definiciones_dag()?;
        let mut def = self
            .buscar_definicion_flujo_daemon(flujo_raw)
            .ok_or("Flujo no sincronizado con el daemon.")?;
        super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut def);
        let flujo = validar_id_flujo(&def.id)?;
        def.id = flujo.clone();

        let chat_mcp = actor
            .map(|a| {
                super::super::cobertura_mcp::validar_flujo(&def, a)?;
                super::super::cobertura_mcp::chat(a).map(str::to_owned)
            })
            .transpose()?;

        let _admision = mutex(&self.dag.admision);
        if let Some(acuse) = acuse_guardado(&self.leer_corridas_dag(&flujo)?, corrida_origen_id, op_id.as_deref())? {
            return Ok(acuse);
        }
        let huella = format!("{flujo}|{corrida_origen_id}");
        if let Some(op) = op_id.as_deref() {
            let vistas = mutex(&self.dag.operaciones_reanudacion);
            if let Some((h_prev, recibo_prev)) = vistas.get(op) {
                if h_prev != &huella {
                    return Err(
                        "CONFLICTO_ID: operacion_id ya fue registrado con otra intención de reanudación.".into(),
                    );
                }
                let mut idem = recibo_prev.clone();
                idem["idempotente"] = json!(true);
                return Ok(idem);
            }
        }

        if corrida_activa(corrida_origen_id)
            || mutex(&self.dag.corridas)
                .get(corrida_origen_id)
                .is_some_and(|c| c.viva.is_some())
        {
            return Err(format!(
                "CORRIDA_AUN_EN_CURSO: la corrida «{corrida_origen_id}» sigue en ejecución."
            ));
        }

        {
            let corridas_mem = mutex(&self.dag.corridas);
            let mut reanudando = mutex(&self.dag.corridas_reanudando);
            reanudando.retain(|_, cid| {
                corridas_mem.get(cid).is_some_and(|c| c.viva.is_some()) || corrida_activa(cid)
            });
            if reanudando.contains_key(corrida_origen_id) {
                return Err(format!(
                    "REANUDACION_YA_EN_CURSO: ya existe una reanudación en vuelo para «{corrida_origen_id}»."
                ));
            }
        }

        let listado = self.listar_dag(&json!({ "flujoId": flujo, "corridaId": corrida_origen_id }))?;
        let origen = listado
            .get("corrida")
            .filter(|v| v.is_object())
            .ok_or_else(|| format!("Corrida «{corrida_origen_id}» no encontrada en el flujo «{flujo}»."))?;
        if listado["activa"].as_bool() == Some(true) || origen["enCurso"].as_bool() == Some(true) {
            return Err(format!(
                "CORRIDA_AUN_EN_CURSO: la corrida «{corrida_origen_id}» sigue en ejecución."
            ));
        }
        let cancelada = origen["cancelada"].as_bool() == Some(true);
        let interrumpida = origen["interrumpida"].as_bool() == Some(true);
        if origen["ok"].as_bool() == Some(true) && !cancelada && !interrumpida {
            return Err(format!(
                "CORRIDA_YA_COMPLETADA: la corrida «{corrida_origen_id}» ya concluyó con éxito."
            ));
        }

        let pasos_confirmados = extraer_pasos_confirmados_reanudacion(&def, origen)?;
        let pasos_reutilizados: Vec<String> = pasos_confirmados.iter().map(|p| p.nodo_id.clone()).collect();

        let mut opts = if let Some(a) = actor {
            super::super::cobertura_mcp::opciones_dag(a)
        } else if req["opciones"].is_object() {
            serde_json::from_value(req["opciones"].clone()).map_err(|e| e.to_string())?
        } else {
            OpcionesCorrida {
                origen: Some("pipeline".into()),
                ..Default::default()
            }
        };
        let nueva_id = match opts.corrida_id.as_deref() {
            Some(cid) => validar_id_flujo(cid).map_err(|_| "Identificador de corrida inválido".to_owned())?,
            None => format!("run_{}", &super::token_nuevo_hex()[..32]),
        };
        opts.corrida_id = Some(nueva_id.clone());
        opts.pasos_confirmados = pasos_confirmados;
        opts.reanudada_de = Some(corrida_origen_id.to_owned());

        let entrada = req
            .get("entrada")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| origen.get("entrada").cloned().unwrap_or(Value::Null));
        let entrada_norm = normalizar_entrada(&def, entrada.clone(), opts.es_http);
        let ts_inicio = ahora_ms();
        self.registrar_apertura_observacion_tokens(ts_inicio);
        let acuse = json!({
            "ok": true,
            "aceptada": true,
            "idempotente": false,
            "flujoId": flujo,
            "corridaId": nueva_id,
            "reanudadaDe": corrida_origen_id,
            "pasosReutilizados": pasos_reutilizados,
            "operacionId": op_id,
        });
        let registro = json!({
            "acuseReanudacion": acuse,
            "id": nueva_id,
            "corridaId": nueva_id,
            "flujoId": flujo,
            "ts": ts_inicio,
            "enCurso": true,
            "activa": true,
            "ok": true,
            "entrada": entrada_norm,
            "reanudadaDe": corrida_origen_id,
            "pasosReutilizados": pasos_reutilizados,
            "pasos": opts.pasos_confirmados,
            "enVuelo": [],
            "salidaFinal": null,
        });
        let viva = Arc::new(CorridaViva {
            flujo_id: flujo.clone(),
            corrida_id: nueva_id.clone(),
            registro: Mutex::new(registro.clone()),
            chat_mcp,
            control: Arc::new(ControlCorrida::default()),
            nodo_liberado: Notify::new(),
            ordenes_cancelacion: Mutex::new(Some(Vec::new())),
        });
        {
            let mut corridas_mem = mutex(&self.dag.corridas);
            let mut reanudando = mutex(&self.dag.corridas_reanudando);
            reanudando.retain(|_, cid| {
                corridas_mem.get(cid).is_some_and(|c| c.viva.is_some()) || corrida_activa(cid)
            });
            if reanudando.contains_key(corrida_origen_id) {
                return Err(format!(
                    "REANUDACION_YA_EN_CURSO: ya existe una reanudación en vuelo para «{corrida_origen_id}»."
                ));
            }
            corridas_mem.insert(
                nueva_id.clone(),
                Corrida {
                    flujo: flujo.clone(),
                    viva: Some(viva.clone()),
                    respaldo: None,
                },
            );
            reanudando.insert(corrida_origen_id.to_owned(), nueva_id.clone());
        }
        if let Err(e) = self.guardar_resultado_dag(&registro) {
            mutex(&self.dag.corridas).remove(&nueva_id);
            mutex(&self.dag.corridas_reanudando).remove(corrida_origen_id);
            return Err(e);
        }
        if let Some(op) = op_id {
            mutex(&self.dag.operaciones_reanudacion).insert(op, (huella, acuse.clone()));
        }
        let n = self.clone();
        rt.spawn(async move {
            n.correr_dag(def, entrada, opts, viva).await;
        });
        Ok(acuse)
    }

    pub(super) fn validar_grafo_dag(
        &self,
        datos: &Value,
        actor: Option<&MetaHilo>,
    ) -> Result<Value, String> {
        let def: DefinicionFlujo = if let Some(inline) = datos.get("flujo").filter(|v| !v.is_null()) {
            if let Some(s) = inline.as_str() {
                serde_json::from_str(s).map_err(|e| format!("Definición de flujo JSON inválida: {e}"))?
            } else {
                serde_json::from_value(inline.clone())
                    .map_err(|e| format!("Definición de flujo inválida: {e}"))?
            }
        } else {
            let flujo_raw = datos["flujo_id"]
                .as_str()
                .or_else(|| datos["flujoId"].as_str())
                .or_else(|| datos["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("Indica flujo_id o el objeto JSON flujo a validar.")?;
            self.cargar_definiciones_dag()?;
            let mut encontrada = self
                .buscar_definicion_flujo_daemon(flujo_raw)
                .ok_or("Flujo no sincronizado con el daemon.")?;
            super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut encontrada);
            if !flujo_visible_para_actor(&encontrada, actor) {
                return Err("Flujo no visible para este chat.".into());
            }
            encontrada
        };
        Ok(inspeccionar_grafo_flujo(&def, actor))
    }

    fn vincular_persistencia_dag(self: &Arc<Self>, opts: &mut OpcionesCorrida, viva: &Arc<CorridaViva>) {
        let n_cp = self.clone();
        let viva_cp = viva.clone();
        let cb_previo = opts.al_confirmar_paso.take();

        let serie = Mutex::new(());
        opts.al_confirmar_paso = Some(CallbackPasoCorrida::nuevo(move |nodo, pasos| {
            if let Some(cb) = &cb_previo { cb.invocar(nodo, pasos)?; }
            let _orden = mutex(&serie);
            let mut registro = viva_cp.registro_actual();
            actualizar_paso(&mut registro, nodo, pasos, |snap| n_cp.guardar_resultado_dag(snap))?;
            *mutex(&viva_cp.registro) = registro;
            Ok(())
        }));
    }

    async fn correr_dag(
        self: Arc<Self>,
        def: DefinicionFlujo,
        entrada: Value,
        mut opts: OpcionesCorrida,
        viva: Arc<CorridaViva>,
    ) {
        let ejecutor = Arc::new(EjecutorDag {
            nucleo: self.clone(),
            corrida: viva.clone(),
            cwd: def.cwd.clone(),
        });
        let nucleo = Arc::downgrade(&self);
        let emisor = EmisorEventos::desde_fn(move |tipo, payload| {
            let Some(n) = nucleo.upgrade() else {
                return;
            };
            let estado = mutex(&n.estado);
            if !estado.bloqueado {
                n.bus
                    .publicar(&super::canal_de_evento(&payload), tipo, payload);
            }
        });
        self.vincular_persistencia_dag(&mut opts, &viva);
        let res = ejecutar_dag(&def, entrada, &opts, ejecutor, emisor, viva.control.clone()).await;

        while mutex(&self.dag.hilos)
            .values()
            .any(|h| Arc::ptr_eq(&h.corrida, &viva))
        {
            viva.nodo_liberado.notified().await;
        }
        let _ = tokio::task::spawn_blocking(move || self.finalizar_dag(&viva, res)).await;
    }

    fn finalizar_dag(
        &self,
        viva: &CorridaViva,
        res: Result<crate::motor::dag_tokio::ResultadoCorrida, String>,
    ) {
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        let ordenes = mutex(&viva.ordenes_cancelacion).take().unwrap_or_default();
        let mut resumen = viva.registro_actual();
        resumen["enCurso"] = json!(false);
        resumen["activa"] = json!(false);
        resumen["ok"] = json!(false);
        let mut registro = match res {
            Ok(r) if !viva.control.cancelada() || r.cancelada => {
                registro_de(&r, resumen["ts"].as_u64().unwrap_or(0), false)
            }
            Ok(_) => {
                resumen["cancelada"] = json!(true);
                resumen["error"] = json!("(ejecución interrumpida)");
                resumen.clone()
            }
            Err(e) => {
                resumen["error"] = json!(e);
                resumen.clone()
            }
        };
        registro["enVuelo"] = resumen["enVuelo"].clone();
        registro["acuseReanudacion"] = resumen["acuseReanudacion"].clone();
        let id = viva.corrida_id.clone();
        let respaldo = self.guardar_resultado_dag(&registro).err().map(|_| {
            resumen["ok"] = registro["ok"].clone();
            resumen["cancelada"] = json!(viva.control.cancelada());
            if viva.control.cancelada() {
                resumen["error"] = json!("(ejecución interrumpida)");
            } else {
                resumen["registroIncompleto"] = json!(true);
                if registro["ok"] != true {
                    resumen["error"] = json!("No se pudo guardar el resultado de la corrida");
                }
            }
            resumen
        });
        mutex(&self.estado).ultimo_activo_en = super::Instant::now();
        if let Some(corrida) = mutex(&self.dag.corridas).get_mut(&id) {
            corrida.viva = None;
            corrida.respaldo = respaldo;
        }
        mutex(&self.dag.corridas_reanudando).retain(|_, cid| cid != &id);
        drop(_ciclo);
        for orden in ordenes {
            self.confirmar_cancelacion_dag(&orden);
        }
    }

    fn guardar_resultado_dag(&self, registro: &Value) -> Result<(), String> {
        let _persistencia = mutex(&self.dag.persistencia);
        let flujo = registro["flujoId"].as_str().expect("flujo registrado");
        let lista = self.leer_corridas_dag(flujo)?;
        let ruta = self.ruta_corridas_dag(flujo)?;
        guardar_corrida_en(&ruta, lista, registro, |plano| {
            self.con_dek(|dek| sellar_scratch(dek, &format!("daemon-dag:{flujo}"), plano))
                .ok_or("DAEMON_LOCKED")?
        })
    }

    fn ruta_corridas_dag(&self, flujo: &str) -> Result<PathBuf, String> {
        let raiz = self.run_dir().join("dag");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&raiz)
            .map_err(|e| e.to_string())?;
        Ok(raiz.join(format!("{flujo}.jsonl")))
    }

    fn leer_corridas_dag(&self, flujo: &str) -> Result<Vec<Value>, String> {
        let ruta = self.run_dir().join("dag").join(format!("{flujo}.jsonl"));
        if !ruta.is_file() {
            return Ok(Vec::new());
        }
        leer_corridas_en(&ruta, |bytes| {
            self.con_dek(|dek| abrir_sobre_scratch(dek, &format!("daemon-dag:{flujo}"), bytes))
                .ok_or("DAEMON_LOCKED")?
        })
    }

    fn leer_corridas_locales_compat(&self, flujo: &str) -> Vec<Value> {
        let ruta = self.base.join("corridas_flujos").join(format!("{flujo}.jsonl"));
        if !ruta.is_file() {
            return Vec::new();
        }
        leer_corridas_en(&ruta, |bytes| {
            if es_sobre_scratch(bytes) {
                self.con_dek(|dek| abrir_sobre_scratch(dek, &format!("flujos:corridas:{flujo}"), bytes))
                    .ok_or("DAEMON_LOCKED")?
            } else {
                Ok(bytes.to_vec())
            }
        })
        .unwrap_or_default()
    }

    fn listar_dag(&self, req: &Value) -> Result<Value, String> {
        let flujo = validar_id_flujo(req["flujoId"].as_str().ok_or("Falta flujoId")?)?;
        let mut en_disco = self.leer_corridas_dag(&flujo)?;
        for extra in self.leer_corridas_locales_compat(&flujo) {
            let cid = extra["corridaId"].as_str().or_else(|| extra["id"].as_str()).unwrap_or("");
            if !cid.is_empty()
                && !en_disco
                    .iter()
                    .any(|x| x["corridaId"].as_str().or_else(|| x["id"].as_str()) == Some(cid))
            {
                en_disco.push(extra);
            }
        }
        let corridas = mutex(&self.dag.corridas);
        let mut activas = Vec::new();
        let mut vivas_o_respaldo = HashMap::new();
        for (id, c) in corridas.iter().filter(|(_, c)| c.flujo == flujo) {
            if let Some(viva) = &c.viva {
                activas.push(id.clone());
                vivas_o_respaldo.insert(id.clone(), viva.registro_actual());
            } else if let Some(registro) = &c.respaldo {
                vivas_o_respaldo.insert(id.clone(), registro.clone());
            }
        }
        drop(corridas);

        let mut lista: Vec<Value> = en_disco
            .into_iter()
            .filter_map(|r| {
                let cid = r["corridaId"]
                    .as_str()
                    .or_else(|| r["id"].as_str())
                    .unwrap_or("")
                    .to_owned();
                if vivas_o_respaldo.contains_key(&cid) {
                    None
                } else {
                    Some(normalizar_corrida_persistida(r, corrida_activa(&cid)))
                }
            })
            .collect();
        lista.extend(vivas_o_respaldo.into_values());

        if let Some(id) = req["corridaId"].as_str().filter(|id| !id.is_empty()) {
            let corrida = lista
                .into_iter()
                .find(|r| r["corridaId"].as_str().or_else(|| r["id"].as_str()) == Some(id));
            let es_activa = activas.iter().any(|i| i.as_str() == id) || corrida_activa(id);
            return Ok(json!({"ok":true,"flujoId":flujo,"activa":es_activa,"corrida":corrida}));
        }
        lista.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64().unwrap_or(0)));
        lista.truncate(
            req["limite"]
                .as_u64()
                .unwrap_or(20)
                .clamp(1, MAX_CORRIDAS_POR_FLUJO as u64) as usize,
        );
        let guias: Vec<_> = self.destinos_guia(&flujo).into_iter().map(|(_, d)| d).collect();
        Ok(json!({"ok":true,"flujoId":flujo,"corridas":lista,"activas":activas,"guias":guias}))
    }

    pub(super) fn colas_pasantes_hidratacion(&self) -> Value {
        self.dag.motor.resumen()["colasPasantes"].take()
    }

    pub(super) fn corridas_dag_en_curso(&self) -> Vec<Value> {
        mutex(&self.dag.corridas).values().filter_map(|c| {
            let viva = c.viva.as_ref()?;
            Some(json!({"corridaId":viva.corrida_id,"flujoId":c.flujo,"nodosActivos":viva.control.nodos_activos()}))
        }).collect()
    }

    pub(super) fn dag_en_curso(&self) -> bool {
        mutex(&self.dag.corridas).values().any(|c| c.viva.is_some())
    }

    pub(super) fn cancelar_dag(&self, id: &str) -> bool {
        self.cancelar_dag_de(id, None)
    }

    fn cancelar_dag_de(&self, id: &str, chat: Option<&str>) -> bool {
        let corridas = mutex(&self.dag.corridas);
        let Some(viva) = corridas.get(id).and_then(|c| c.viva.as_ref()) else {
            return false;
        };
        if chat.is_some() && viva.chat_mcp.as_deref() != chat {
            return false;
        }
        viva.control.cancelar();
        true
    }

    pub(super) fn dag_mcp(self: &Arc<Self>, accion: &str, datos: &Value, actor: &MetaHilo) -> Result<Value, String> {
        use super::super::cobertura_mcp::{cadena, chat, opciones_dag};
        if accion == "cancelar_corrida_flujo" {
            let id = cadena(datos, "corrida_id")?;
            return Ok(json!({"ok":true,"cancelada":self.cancelar_dag_de(id, Some(chat(actor)?))}));
        }
        if accion == "reanudar_corrida_flujo" {
            return self.reanudar_dag(datos, tokio::runtime::Handle::current(), Some(actor));
        }
        let id = cadena(datos, "flujo_id")?;
        self.admitir_dag(&json!({"flujoId":id,"entrada":datos["entrada"],"opciones":opciones_dag(actor)}),
            tokio::runtime::Handle::current(), Some(actor))
    }

    pub(super) fn cancelar_dag_por_orden(&self, orden: &Value) -> bool {
        let (Some(id), Some(orden)) = (orden["corridaId"].as_str(), orden["ordenId"].as_str())
        else {
            return false;
        };
        let viva = {
            let corridas = mutex(&self.dag.corridas);
            let Some(c) = corridas.get(id) else {
                return false;
            };
            c.viva.clone()
        };
        if !self.recibir_orden_alojada(orden) {
            return true;
        }
        if let Some(viva) = viva {
            if let Some(ordenes) = mutex(&viva.ordenes_cancelacion).as_mut() {
                ordenes.push(orden.to_owned());
                viva.control.cancelar();
                return true;
            }
        }
        self.confirmar_cancelacion_dag(orden);
        true
    }

    fn confirmar_cancelacion_dag(&self, orden: &str) {
        self.fila_accion(
            "orden_confirmar",
            &json!({"ordenId":orden,"fase":"ejecutada","ok":true}),
            None,
        );
    }

    pub(super) fn cancelar_dags(&self) {
        for c in mutex(&self.dag.corridas)
            .values()
            .filter_map(|c| c.viva.as_ref())
        {
            c.control.cancelar();
        }
    }

    pub(super) fn meta_hilo_dag(&self, hilo: &str) -> Option<MetaHilo> {
        mutex(&self.dag.hilos).get(hilo).map(|h| h.meta.clone())
    }

    fn destinos_guia(&self, flujo: &str) -> Vec<(String, Value)> {
        mutex(&self.dag.hilos).iter().filter(|(_, h)| {
            h.corrida.flujo_id == flujo && !h.corrida.control.cancelada()
        }).map(|(id, h)| (id.clone(), json!({
            "flujoId":flujo, "corridaId":h.corrida.corrida_id,
            "nodoId":h.nodo, "intento":h.intento, "rol":h.rol
        }))).collect()
    }

    pub(super) async fn guiar_dag(self: &Arc<Self>, req: Value) -> Result<Value, String> {
        if self.esta_bloqueado() { return Err("DAEMON_LOCKED".into()); }
        let texto = req["texto"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Falta la indicación")?;
        let flujo = req["flujoId"].as_str().ok_or("Falta flujo")?;
        let (hilo, _) = self.destinos_guia(flujo).into_iter().find(|(_, d)| {
            ["corridaId", "nodoId", "intento", "rol"].iter().all(|k| d[*k] == req[*k])
        }).ok_or("El intento de ese nodo ya no está activo")?;
        let admite = self.admite_guia_alojada(&hilo);
        let turno = {
            let estado = mutex(&self.estado);
            if estado.bloqueado { return Err("DAEMON_LOCKED".into()); }
            let turno = estado.sesiones.get(&hilo).and_then(|s| s.turno.pregunta.as_ref())
                .ok_or("El nodo no tiene un turno activo")?;
            let mut hilos = mutex(&self.dag.hilos);
            let h = hilos.get_mut(&hilo).filter(|h| !h.corrida.control.cancelada())
                .ok_or("El intento ya terminó")?;
            if !admite {
                if !h.meta.proveedor.starts_with("acp:") { return Err("El agente aún no está listo".into()); }
                if h.correcciones.iter().map(|m| m.len() + 2).sum::<usize>() + texto.len() > super::MAX_TRAMA_DAEMON as usize {
                    return Err("Las correcciones exceden el tamaño de mensaje permitido".into());
                }
                h.correcciones.push(Zeroizing::new(texto.to_owned()));
                return Ok(json!({"ok":true,"nativo":false,"encolado":true}));
            }
            turno.turno_id.clone()
        };
        let r = self.accion_motor_interna("motor_guiar", json!({
            "hiloId":hilo, "turnoId":turno, "gen":1, "texto":texto, "imagenes":[],
            "preguntaVisible":{"texto":texto,"ts":ahora_ms()}
        })).await;
        if r["incierto"] == true { return Err("Entrega sin confirmar. Revisa el nodo antes de reenviar.".into()); }
        if r["nativo"] != true { return Err("El nodo no aceptó la intervención en este turno".into()); }
        Ok(json!({"ok":true,"nativo":true}))
    }

    pub(super) fn es_hilo_dag(&self, hilo: &str) -> bool {
        mutex(&self.dag.hilos).contains_key(hilo)
    }

    pub(super) fn motor_interno_permitido(&self, estado: &EstadoDaemon, hilo: &str) -> bool {
        if estado.apagando || self.detener.load(super::Ordering::Acquire) {
            return false;
        }
        let hilos = mutex(&self.dag.hilos);
        match hilos.get(hilo) {
            Some(h) => {
                !h.corrida.control.cancelada()
                    && (!estado.bloqueado
                        || estado.politica_bloqueo == "continuidad_segura" && estado.dek.is_some())
            }
            None => !estado.bloqueado || (estado.politica_bloqueo == "continuidad_segura"
                && estado.dek.is_some() && self.sala_del_hilo(hilo).is_some()),
        }
    }

    pub(super) fn motor_puede_trabajar(&self, hilo: &str) -> bool {
        self.motor_interno_permitido(&mutex(&self.estado), hilo)
    }

    pub(super) fn abrir_cola_pasantes(&self) -> Result<(), String> {
        self.dag.motor.cola.conectar(Arc::new(self.diario().ok_or("Falta diario")?))
    }

    pub(super) fn cerrar_cola_pasantes(&self) {
        self.dag.motor.cola.desconectar();
    }

    fn asegurar_ejecutor_pasantes_daemon(self: &Arc<Self>) {
        let mut fijado = mutex(&self.dag.ejecutor_pasantes_fijado);
        if *fijado {
            return;
        }
        let debil = Arc::downgrade(self);
        self.dag
            .motor
            .fijar_ejecutor_agentico(Arc::new(EjecutorPasanteDaemon { nucleo: debil.clone() }));
        self.dag.motor.fijar_emisor(EmisorEventos::desde_fn(move |tipo, payload| {
            let Some(n) = debil.upgrade() else {
                return;
            };
            if !mutex(&n.estado).bloqueado {
                n.bus.publicar(&super::canal_de_evento(&payload), tipo, payload);
            }
        }));
        *fijado = true;
    }

    fn definiciones_y_extras_daemon(&self) -> Result<(Vec<DefinicionFlujo>, HashMap<String, Value>), String> {
        self.cargar_definiciones_dag()?;
        let mut extras: HashMap<String, Value> = HashMap::new();
        if let Some(disco) = super::sistema::cargar_datos_disco_en(&self.base) {
            if let Some(arr) = disco.otros.get("flujos").and_then(Value::as_array) {
                for item in arr {
                    if let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) {
                        extras.insert(id.to_owned(), item.clone());
                    }
                }
            }
        }
        let mut por_id: HashMap<String, DefinicionFlujo> = self
            .dag
            .motor
            .listar_definiciones()
            .into_iter()
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                let mut d = self.dag.motor.definicion(id)?;
                super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut d);
                Some((d.id.clone(), d))
            })
            .collect();
        for (id, raw) in &extras {
            if !por_id.contains_key(id) && validar_id_flujo(id).is_ok() {
                if let Ok(mut d) = serde_json::from_value::<DefinicionFlujo>(raw.clone()) {
                    super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut d);
                    por_id.insert(d.id.clone(), d);
                }
            }
        }
        let mut lista: Vec<DefinicionFlujo> = por_id.into_values().collect();
        lista.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((lista, extras))
    }

    fn buscar_definicion_flujo_daemon(&self, referencia: &str) -> Option<DefinicionFlujo> {
        let q = referencia.trim().trim_start_matches('@');
        if q.is_empty() {
            return None;
        }
        let q_low = q.to_lowercase();
        let (lista, _) = self.definiciones_y_extras_daemon().ok()?;
        lista
            .iter()
            .find(|d| d.id == q)
            .or_else(|| lista.iter().find(|d| slug_flujo_canonico(d) == q_low))
            .or_else(|| lista.iter().find(|d| d.nombre.trim().to_lowercase() == q_low))
            .cloned()
    }

    fn resumen_flujo_daemon(&self, def: &DefinicionFlujo, extra: Option<&Value>) -> Value {
        let hilos = self.hilos();
        let propietarios = mutex(&self.propietarios_hilo).clone();
        let estados_sesiones: HashMap<String, String> = mutex(&self.estado)
            .sesiones
            .iter()
            .map(|(k, s)| (k.clone(), s.estado_alojada().to_owned()))
            .collect();
        let corridas_activas = mutex(&self.dag.corridas)
            .values()
            .any(|c| c.flujo == def.id && c.viva.is_some());

        let mut algun_nodo_vivo = false;
        let mut nodos_json = Vec::with_capacity(def.nodos.len());
        for n in &def.nodos {
            if !n.es_agentico() {
                nodos_json.push(json!({
                    "id": n.id,
                    "rol": n.rol,
                    "nombre": n.nombre,
                    "tipo": n.tipo,
                    "determinista": true,
                    "puertosSalida": puertos_salientes_nodo(n),
                    "estado": "determinista",
                }));
                continue;
            }
            let clave = n.clave();
            let chat_cfg = n
                .inicio
                .chat
                .as_ref()
                .and_then(|v| v.as_str().or_else(|| v["id"].as_str()))
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let meta = hilos.iter().find(|m| {
                m.flujo_id == def.id
                    && (m.rol.as_deref() == Some(clave)
                        || (chat_cfg.is_some() && m.chat_id == chat_cfg))
            });
            let (estado, vivo_nodo, hilo_id, chat_id) = if let Some(m) = meta {
                let st_aloj = estados_sesiones.get(&m.hilo_id).map(String::as_str);
                let vivo = st_aloj.is_some_and(|s| s != "inactivo" && s != "cerrado")
                    || self.gen_alojado(&m.hilo_id).is_some()
                    || propietarios.get(&m.hilo_id).is_some_and(|p| p.vive());
                if vivo {
                    algun_nodo_vivo = true;
                }
                let estado_txt = if vivo {
                    st_aloj.unwrap_or("activo").to_owned()
                } else {
                    "inactivo".to_owned()
                };
                (estado_txt, vivo, Some(m.hilo_id.clone()), m.chat_id.clone())
            } else {
                ("sin abrir".to_owned(), false, None, chat_cfg)
            };
            let cwd_nodo = n
                .inicio
                .copia
                .as_deref()
                .or(n.inicio.cwd.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or(&def.cwd);
            nodos_json.push(json!({
                "id": n.id,
                "rol": n.rol,
                "nombre": n.nombre,
                "tipo": n.tipo,
                "cwd": cwd_nodo,
                "worktree": n.inicio.worktree == Some(true),
                "proveedor": n.proveedor,
                "modelo": n.inicio.modelo.as_deref().filter(|s| !s.is_empty()).unwrap_or("predeterminado"),
                "esfuerzo": n.inicio.esfuerzo.as_deref().filter(|s| !s.is_empty()).unwrap_or("auto"),
                "hiloId": hilo_id,
                "chatId": chat_id,
                "estado": estado,
                "vivo": vivo_nodo,
            }));
        }

        let estado_trp = self
            .gestionar_traspaso_flujo(&json!({ "flujo_id": def.id, "accion": "estado" }), None)
            .ok();
        let rev_traspaso = estado_trp
            .as_ref()
            .and_then(|v| v["revisionTraspaso"].as_u64())
            .unwrap_or(0);
        let titular = estado_trp
            .as_ref()
            .and_then(|v| v.get("titularActual").cloned())
            .unwrap_or(Value::Null);
        let descripcion = extra
            .and_then(|e| e["descripcion"].as_str())
            .unwrap_or("")
            .to_owned();
        let sin_preguntar = extra
            .and_then(|e| e["sinPreguntar"].as_bool())
            .unwrap_or(false);
        let modo_desp = if def.modo_despertar.as_deref() == Some("persistente") {
            "persistente"
        } else {
            "efimero"
        };

        json!({
            "id": def.id,
            "slug": slug_flujo_canonico(def),
            "nombre": def.nombre,
            "descripcion": descripcion,
            "reutilizable": def.reutilizable,
            "sinPreguntar": sin_preguntar,
            "modoDespertar": modo_desp,
            "cwd": def.cwd,
            "vivo": corridas_activas || algun_nodo_vivo,
            "revisionTraspaso": rev_traspaso,
            "orquestadorAutorizado": titular,
            "pipelineV2": es_pipeline_dag(def),
            "conexiones": def.conexiones,
            "nodos": nodos_json,
        })
    }

    pub(super) fn mcp_flujos_daemon(
        &self,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or("Flujos exige un hilo identificado.")?;
        let (defs, extras) = self.definiciones_y_extras_daemon()?;
        let flujos: Vec<Value> = defs
            .into_iter()
            .filter(|d| flujo_visible_para_actor(d, Some(&meta)))
            .map(|d| self.resumen_flujo_daemon(&d, extras.get(&d.id)))
            .collect();
        Ok(json!({ "ok": true, "flujos": flujos }))
    }

    pub(super) fn mcp_listar_flujos_daemon(
        &self,
        datos: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or("listar_flujos exige un hilo identificado.")?;
        let solo_reutilizables = datos
            .get("solo_reutilizables")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let filtro = datos
            .get("filtro")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .trim_start_matches('@')
            .to_lowercase();
        let (defs, extras) = self.definiciones_y_extras_daemon()?;
        let mut flujos = Vec::new();
        for d in defs {
            if !flujo_visible_para_actor(&d, Some(&meta)) {
                continue;
            }
            if solo_reutilizables && !d.reutilizable {
                continue;
            }
            let slug = slug_flujo_canonico(&d);
            let extra = extras.get(&d.id);
            let descripcion = extra.and_then(|e| e["descripcion"].as_str()).unwrap_or("");
            if !filtro.is_empty() {
                let bolsa = format!("{slug} {} {descripcion} {}", d.nombre, d.cwd).to_lowercase();
                if !bolsa.contains(&filtro) {
                    continue;
                }
            }
            let resumen = self.resumen_flujo_daemon(&d, extra);
            let roles: Vec<Value> = d
                .nodos
                .iter()
                .map(|n| {
                    let cwd_n = n
                        .inicio
                        .copia
                        .as_deref()
                        .or(n.inicio.cwd.as_deref())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&d.cwd);
                    json!({
                        "rol": n.rol,
                        "tipo": n.tipo,
                        "nombre": n.nombre,
                        "cwd": cwd_n,
                    })
                })
                .collect();
            flujos.push(json!({
                "id": d.id,
                "slug": slug,
                "invocacion": format!("@{slug}"),
                "nombre": d.nombre,
                "descripcion": descripcion,
                "reutilizable": d.reutilizable,
                "sinPreguntar": resumen["sinPreguntar"],
                "modoDespertar": resumen["modoDespertar"],
                "cwd": d.cwd,
                "proyecto": nombre_carpeta(&d.cwd),
                "vivo": resumen["vivo"],
                "revisionTraspaso": resumen["revisionTraspaso"],
                "orquestadorAutorizado": resumen["orquestadorAutorizado"],
                "roles": roles,
            }));
        }
        Ok(json!({
            "ok": true,
            "total": flujos.len(),
            "flujos": flujos,
        }))
    }

    pub(super) fn mcp_ver_flujo_daemon(
        &self,
        datos: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or("ver_flujo exige un hilo identificado.")?;
        let id_ref = datos["id"]
            .as_str()
            .or_else(|| datos["flujo_id"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| (!meta.flujo_id.is_empty()).then_some(meta.flujo_id.as_str()))
            .ok_or("Falta id del flujo.")?;
        let (_, extras) = self.definiciones_y_extras_daemon()?;
        let def = self
            .buscar_definicion_flujo_daemon(id_ref)
            .ok_or_else(|| format!("No existe el flujo {id_ref}"))?;
        if !flujo_visible_para_actor(&def, Some(&meta)) {
            return Err("Flujo no visible para este chat.".into());
        }
        let mut r = self.resumen_flujo_daemon(&def, extras.get(&def.id));
        let hilos_flujo: HashSet<String> = self
            .hilos()
            .into_iter()
            .filter(|m| m.flujo_id == def.id)
            .map(|m| m.hilo_id)
            .collect();
        let mut consultas: Vec<Value> = Vec::new();
        let mut vistas: HashSet<String> = HashSet::new();
        if self.diario().is_some() {
            let peticion = json!({
                "actorVerificado": {
                    "chatId": meta.chat_id,
                    "convId": meta.conv_id,
                }
            });
            let foto = self.fila_accion("tareas_listar", &peticion, Some(&meta.hilo_id));
            if let Some(tareas) = foto["tareas"].as_array() {
                for t in tareas {
                    if t["clase"] != "consulta" {
                        continue;
                    }
                    let tid = t["tarea"].as_str().unwrap_or("").to_owned();
                    let pertenece = t["hiloId"]
                        .as_str()
                        .is_some_and(|h| hilos_flujo.contains(h))
                        || t["flujoId"].as_str() == Some(def.id.as_str());
                    if pertenece && !tid.is_empty() && vistas.insert(tid) {
                        consultas.push(t.clone());
                    }
                }
            }
        }
        for c in self.consultas_abiertas() {
            let cid = c["consultaId"].as_str().unwrap_or("").to_owned();
            let del_flujo = c["flujoDestino"].as_str() == Some(def.id.as_str())
                || c["flujoOrigen"].as_str() == Some(def.id.as_str());
            let visible_actor = meta.flujo_id == def.id
                || c["origen"].as_str() == Some(meta.hilo_id.as_str())
                || c["destino"].as_str() == Some(meta.hilo_id.as_str());
            if del_flujo && visible_actor && !cid.is_empty() && vistas.insert(cid) {
                consultas.push(c);
            }
        }
        consultas.sort_by_key(|c| {
            c["seq"]
                .as_u64()
                .or_else(|| c["ts"].as_u64())
                .or_else(|| c["creadaMs"].as_u64())
                .unwrap_or(0)
        });
        if consultas.len() > 20 {
            let inicio = consultas.len() - 20;
            consultas.drain(..inicio);
        }
        r["ok"] = json!(true);
        r["consultas"] = Value::Array(consultas);
        Ok(r)
    }

    pub(super) async fn mcp_pasantes_y_corridas_daemon(
        self: &Arc<Self>,
        accion: &str,
        datos: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or_else(|| format!("[Seguridad] «{accion}» exige un hilo registrado en el núcleo."))?;
        let flujo_raw = datos["flujo_id"]
            .as_str()
            .or_else(|| datos["flujoId"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| (!meta.flujo_id.is_empty()).then_some(meta.flujo_id.as_str()))
            .ok_or("Falta flujo_id.")?;
        self.cargar_definiciones_dag()?;
        let def = self
            .buscar_definicion_flujo_daemon(flujo_raw)
            .ok_or_else(|| format!("Flujo «{flujo_raw}» no encontrado o no sincronizado."))?;
        if !flujo_visible_para_actor(&def, Some(&meta)) {
            return Err("Flujo no visible para este chat.".into());
        }
        let flujo_id = &def.id;

        match accion {
            "corridas_flujo" => {
                let corrida = datos["corrida_id"]
                    .as_str()
                    .or_else(|| datos["corridaId"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let limite = datos.get("limite").and_then(Value::as_u64);
                self.listar_dag(&json!({
                    "flujoId": flujo_id,
                    "corridaId": corrida,
                    "limite": limite,
                }))
            }
            "estado_cola_flujo" => {
                let rol = datos["rol"].as_str().map(str::trim).filter(|s| !s.is_empty());
                Ok(self.dag.motor.estado_cola(&flujo_id, rol))
            }
            "encolar_pasante" => {
                let _ciclo = mutex(&self.tareas.ciclo_boveda);
                if self.esta_bloqueado() || self.detener.load(super::Ordering::Acquire) {
                    return Err("DAEMON_LOCKED".into());
                }
                self.asegurar_ejecutor_pasantes_daemon();
                let techo = super::super::puente::autorizar_encolar_pasante(
                    datos,
                    actor,
                    meta.es_sala,
                    Some(&meta),
                )?;
                let rol = datos["rol"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("Falta rol del pasante.")?;
                let mensaje = datos["mensaje"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("El encargo del pasante está vacío.")?;
                let flujo_id = def.id.clone();
                self.dag.motor.asegurar_definicion_memoria(def);
                let r = self.dag.motor.encolar_con_origen(&flujo_id, rol, mensaje, techo, true, operacion_pasante(datos, Some(&meta))?);
                super::super::bitacora::seguridad(
                    if r.is_ok() { "info" } else { "warn" },
                    "flujos",
                    "encolar_pasante",
                    actor.unwrap_or("mcp"),
                    if r.is_ok() { "ok" } else { "error" },
                    json!({
                        "flujoId": flujo_id,
                        "rol": rol,
                        "sinBypass": techo.sin_bypass,
                        "modoPlan": techo.forzar_modo_plan,
                    }),
                );
                r
            }
            "esperar_pasantes" => {
                self.asegurar_ejecutor_pasantes_daemon();
                let roles = datos.get("roles").and_then(Value::as_array).map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                });
                let timeout_ms = datos
                    .get("timeout_ms")
                    .or_else(|| datos.get("timeoutMs"))
                    .and_then(Value::as_u64)
                    .unwrap_or(600_000);
                let r = self.dag.motor.esperar_pasantes(&flujo_id, roles, timeout_ms).await?;
                if self.esta_bloqueado() || self.detener.load(super::Ordering::Acquire) {
                    return Err("DAEMON_LOCKED".into());
                }
                Ok(r)
            }
            _ => Err(format!("Acción de flujo desconocida: {accion}")),
        }
    }

    pub(super) async fn mcp_consultar_flujo_daemon(
        self: &Arc<Self>,
        datos: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or("La consulta a un flujo experto requiere un hilo identificado.")?;
        let ref_flujo = datos["flujo"]
            .as_str()
            .map(|s| s.trim().trim_start_matches('@'))
            .filter(|s| !s.is_empty())
            .ok_or("Falta el flujo experto")?;
        self.cargar_definiciones_dag()?;
        let mut def = self
            .buscar_definicion_flujo_daemon(ref_flujo)
            .ok_or("Flujo experto no registrado")?;
        super::sistema::aplicar_nombre_flujo_guardado(&self.base, &mut def);
        if !def.reutilizable {
            return Err("El flujo está marcado como privado".into());
        }
        if !meta.flujo_id.is_empty() && def.id == meta.flujo_id {
            return Err("El flujo de origen no puede consultarse a sí mismo".into());
        }
        let pregunta = datos["mensaje"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Falta el mensaje")?;
        let solo_plan = super::modo_efectivo(&meta) == "plan";
        let identidad = json!({
            "id": def.id,
            "slug": slug_flujo_canonico(&def),
            "nombre": def.nombre,
        });

        if !es_pipeline_dag(&def) {
            let estado_trp = self.asegurar_carga_traspasos_lectura(&def.id)?;
            let titular_opt = super::traspaso_flujo::titular_confirmado(&def.id, estado_trp.as_ref())?;
            let mut orq = match titular_opt.as_ref() {
                Some(t) => super::traspaso_flujo::nodo_orquestador_de_titular(&def, t),
                None => def.orquestador().cloned(),
            }.ok_or("No se pudo identificar al titular del flujo")?;
            let persistente =
                datos["modo"].as_str().or(def.modo_despertar.as_deref()) == Some("persistente");
            if persistente && !solo_plan && !meta.forzar_sin_bypass_http {
                let inicio = std::time::Instant::now();
                let mut eventos = self.bus.suscribir();
                let alta = self.consulta_accion(
                    "consulta_crear",
                    &json!({
                        "destino": {
                            "clase": "orquestador_flujo",
                            "flujoId": def.id,
                            "rol": orq.clave(),
                            "revisionTraspaso": titular_opt.as_ref().map_or(0, |t| t.desde_revision),
                            "nodoId": orq.id,
                        },
                        "mensaje": pregunta,
                    }),
                    Some(&meta.hilo_id),
                );
                if alta["ok"] != true {
                    return Err(alta["error"]
                        .as_str()
                        .unwrap_or("FLUJO_ORQUESTADOR_INACTIVO")
                        .to_owned());
                }
                let cid = alta["consultaId"]
                    .as_str()
                    .ok_or("Falta consultaId en consulta persistente")?
                    .to_owned();
                let finalizada = tokio::time::timeout(
                    std::time::Duration::from_secs(12 * 60),
                    async {
                        loop {
                            let est = self.consulta_accion(
                                "consulta_estado",
                                &json!({ "consultaId": cid }),
                                Some(&meta.hilo_id),
                            );
                            let estado_c = est["estado"].as_str().unwrap_or("");
                            if !matches!(estado_c, "enviada" | "en_curso") {
                                break est;
                            }

                            if matches!(eventos.recv().await, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                                break json!({ "ok": false, "error": format!("Bus cerrado. Verifica la consulta {cid} antes de repetirla") });
                            }
                        }
                    },
                )
                .await
                .map_err(|_| format!("Se agotó la espera. Verifica la consulta {cid} antes de repetirla"))?;
                if finalizada["ok"] != true {
                    return Err(finalizada["error"]
                        .as_str()
                        .unwrap_or("Falló la consulta persistente al flujo")
                        .to_owned());
                }
                if finalizada["estado"] != "respondida" {
                    return Err(finalizada["error"]
                        .as_str()
                        .unwrap_or("La consulta persistente al flujo no concluyó con respuesta")
                        .to_owned());
                }
                let texto = finalizada["respuesta"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                return Ok(json!({
                    "ok": true,
                    "flujoId": def.id,
                    "flujo": def.nombre,
                    "flujoMeta": identidad,
                    "texto": texto,
                    "respuesta": texto,
                    "consultaId": cid,
                    "duracionMs": inicio.elapsed().as_millis() as u64,
                    "rolesConsultados": [orq.clave()],
                }));
            }
            if orq.cfg["cwd"].is_null() && !def.cwd.is_empty() {
                if !orq.cfg.is_object() {
                    orq.cfg = json!({});
                }
                orq.cfg["cwd"] = json!(def.cwd);
            }
            def.nodos = vec![orq];
            def.conexiones.clear();
        }

        let corrida_id = format!("run_{}", &super::token_nuevo_hex()[..32]);
        let ts_inicio = ahora_ms();
        self.registrar_apertura_observacion_tokens(ts_inicio);
        let mut opts = OpcionesCorrida {
            corrida_id: Some(corrida_id.clone()),
            sin_bypass: true,
            forzar_modo_plan: solo_plan,
            sin_ventana: true,
            origen: Some("consulta".into()),
            ..Default::default()
        };
        let entrada = json!({ "mensaje": pregunta, "texto": pregunta });
        let viva = Arc::new(CorridaViva {
            flujo_id: def.id.clone(),
            corrida_id: corrida_id.clone(),
            registro: Mutex::new(json!({
                "id": corrida_id,
                "corridaId": corrida_id,
                "flujoId": def.id,
                "ts": ts_inicio,
                "enCurso": true,
                "activa": true,
                "ok": true,
                "origen": "consulta",
                "entrada": entrada,
                "pasos": [],
                "enVuelo": [],
            })),
            chat_mcp: meta.chat_id.clone(),
            control: Arc::new(ControlCorrida::default()),
            nodo_liberado: Notify::new(),
            ordenes_cancelacion: Mutex::new(Some(Vec::new())),
        });
        self.guardar_resultado_dag(&viva.registro_actual())?;
        self.vincular_persistencia_dag(&mut opts, &viva);
        let ejecutor = Arc::new(EjecutorDag {
            nucleo: self.clone(),
            corrida: viva.clone(),
            cwd: def.cwd.clone(),
        });
        let r = ejecutar_dag(
            &def,
            entrada,
            &opts,
            ejecutor,
            EmisorEventos::nulo(),
            viva.control.clone(),
        )
        .await?;
        let mut reg = registro_de(&r, ts_inicio, false);
        reg["enVuelo"] = viva.registro_actual()["enVuelo"].clone();
        self.guardar_resultado_dag(&reg)?;
        if !r.ok {
            return Err(r.error.unwrap_or_else(|| "Falló la consulta al flujo".into()));
        }
        let texto = r.salida_final["texto"]
            .as_str()
            .or_else(|| r.salida_final.as_str())
            .map(str::to_owned)
            .unwrap_or(r.cuerpo);
        Ok(json!({
            "ok": true,
            "flujoId": def.id,
            "flujo": def.nombre,
            "flujoMeta": identidad,
            "texto": texto,
            "respuesta": texto,
            "corridaId": r.corrida_id,
            "duracionMs": r.duracion_ms,
            "rolesConsultados": r.roles_consultados,
        }))
    }

    pub(super) async fn guiar_intento_rol_mcp(
        self: &Arc<Self>,
        datos: &Value,
        actor: Option<&str>,
    ) -> Result<Value, String> {
        let meta = actor
            .and_then(|h| self.meta_hilo(h))
            .ok_or("[Seguridad] Intervenir un intento temporal exige GESTOR_HILO_TOKEN verificado.")?;
        if meta.es_sala || meta.webhook_restringido || meta.forzar_sin_bypass_http {
            return Err("[Seguridad] Este hilo no tiene autorización para intervenir intentos de flujo.".into());
        }
        if super::modo_efectivo(&meta) == "plan" {
            return Err("[Seguridad] «enviar_a_rol» muta estado y está vedada en modo plan.".into());
        }
        let (flujo_raw, rol, mensaje, corrida_id, intento_opt) =
            validar_selector_intento_temporal(datos)?;
        self.cargar_definiciones_dag()?;
        let def = self
            .buscar_definicion_flujo_daemon(flujo_raw)
            .ok_or_else(|| format!("Flujo «{flujo_raw}» no sincronizado con el daemon."))?;
        if !flujo_visible_para_actor(&def, Some(&meta)) {
            return Err("Flujo no visible para este chat.".into());
        }
        if !def.nodos.iter().any(|n| n.rol == rol || n.id == rol) {
            return Err(format!("El rol «{rol}» no existe en el flujo «{}».", def.id));
        }

        let en_corrida: Vec<(String, Value)> = self
            .destinos_guia(&def.id)
            .into_iter()
            .filter(|(_, d)| {
                d["corridaId"].as_str() == Some(corrida_id)
                    && (d["rol"].as_str() == Some(rol) || d["nodoId"].as_str() == Some(rol))
            })
            .collect();

        let destino = if let Some(intento_req) = intento_opt {
            match en_corrida
                .iter()
                .find(|(_, d)| d["intento"].as_u64() == Some(intento_req))
            {
                Some((_, d)) => d.clone(),
                None => {
                    if let Some((_, otro)) = en_corrida.first() {
                        let actual = otro["intento"].as_u64().unwrap_or(0);
                        return Err(format!(
                            "INTENTO_TEMPORAL_EXPIRADO: el intento #{intento_req} del rol «{rol}» en la corrida «{corrida_id}» ya expiró (intento activo: #{actual})."
                        ));
                    }
                    return Err(format!(
                        "INTENTO_TEMPORAL_EXPIRADO: la corrida «{corrida_id}» o el intento #{intento_req} del rol «{rol}» ya no está activo."
                    ));
                }
            }
        } else {
            if en_corrida.is_empty() {
                return Err(format!(
                    "INTENTO_TEMPORAL_EXPIRADO: la corrida «{corrida_id}» no tiene ningún intento activo para el rol «{rol}»."
                ));
            }
            if en_corrida.len() > 1 {
                return Err(format!(
                    "INTENTO_TEMPORAL_AMBIGUO: existen {} nodos activos para «{rol}» en la corrida «{corrida_id}»; especifica intento o nodoId.",
                    en_corrida.len()
                ));
            }
            en_corrida[0].1.clone()
        };

        let peticion = json!({
            "flujoId": def.id,
            "corridaId": corrida_id,
            "nodoId": destino["nodoId"],
            "rol": destino["rol"],
            "intento": destino["intento"],
            "texto": mensaje,
        });
        let mut r = self.guiar_dag(peticion).await.map_err(|e| {
            if e.contains("ya no está activo")
                || e.contains("ya terminó")
                || e.contains("no tiene un turno activo")
            {
                format!("INTENTO_TEMPORAL_EXPIRADO: {e}")
            } else {
                e
            }
        })?;
        r["corridaId"] = json!(corrida_id);
        r["nodoId"] = destino["nodoId"].clone();
        r["rol"] = destino["rol"].clone();
        r["intento"] = destino["intento"].clone();
        Ok(r)
    }
}

struct EjecutorPasanteDaemon {
    nucleo: Weak<NucleoDaemon>,
}

impl EjecutorAgentico for EjecutorPasanteDaemon {
    fn ejecutar<'a>(&'a self, p: PeticionAgentica) -> FuturoAgentico<'a> {
        Box::pin(async move {
            let nucleo = self
                .nucleo
                .upgrade()
                .ok_or_else(|| "El daemon se cerró antes de ejecutar el pasante.".to_owned())?;
            if nucleo.esta_bloqueado() {
                return Err("DAEMON_LOCKED".into());
            }
            let cwd = p.contexto["cwd"].as_str().ok_or("Falta la carpeta del encargo")?.to_owned();
            let cid = p
                .encargo_id
                .clone()
                .unwrap_or_else(|| format!("pas_{}", &super::token_nuevo_hex()[..16]));
            let corrida = Arc::new(CorridaViva {
                flujo_id: p.flujo_id.clone(),
                corrida_id: cid.clone(),
                registro: Mutex::new(json!({
                    "id": cid,
                    "corridaId": cid,
                    "flujoId": p.flujo_id,
                    "enCurso": true,
                })),
                chat_mcp: None,
                control: Arc::new(ControlCorrida::default()),
                nodo_liberado: Notify::new(),
                ordenes_cancelacion: Mutex::new(Some(Vec::new())),
            });
            let ejecutor = EjecutorDag { nucleo, corrida, cwd };
            let crudo = ejecutor.ejecutar(p).await?;
            extraer_salida_agente(crudo)
        })
    }
}

struct EjecutorDag {
    nucleo: Arc<NucleoDaemon>,
    corrida: Arc<CorridaViva>,
    cwd: String,
}

impl EjecutorAgentico for EjecutorDag {
    fn ejecutar<'a>(&'a self, p: PeticionAgentica) -> FuturoAgentico<'a> {
        Box::pin(async move {
            let proveedor = p
                .nodo
                .proveedor
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&p.nodo.tipo);
            let proveedor = if proveedor == "antigravity" {
                "gemini"
            } else {
                proveedor
            };
            if !matches!(proveedor, "claude" | "codex" | "gemini") && !proveedor.starts_with("acp:")
            {
                return Err(format!("Proveedor DAG no compatible: {proveedor}"));
            }
            let intento = p.contexto["intento"].as_u64().unwrap_or(0);
            let identidad = json!([self.corrida.corrida_id, p.nodo.id, intento]);
            let huella: String = Sha256::digest(identidad.to_string())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let hilo = format!("dag-{huella}");
            let turno = format!("{hilo}-turno");
            let inicio = p.nodo.inicio_efectivo(&self.cwd, p.modo).await?;
            let modo = inicio.modo.as_str();
            let cwd = inicio.cwd.as_str();
            let meta = MetaHilo {
                hilo_id: hilo.clone(),
                chat_id: Some(hilo.clone()),
                conv_id: hilo.clone(),
                cwd: cwd.to_owned(),
                proveedor: proveedor.to_owned(),
                modo: modo.into(),
                modo_techo: modo.into(),
                flujo_id: if self.corrida.flujo_id.is_empty() {
                    p.flujo_id.clone()
                } else {
                    self.corrida.flujo_id.clone()
                },
                rol: Some(p.nodo.clave().to_owned()),
                es_nodo_flujo: true,
                ..Default::default()
            };
            let arranque = json!({"hiloId":hilo,"chatId":hilo,"gen":1,"proveedor":proveedor,
                "arranque":p.nodo.arranque_dag(&inicio, proveedor)?});
            let envio = json!({"hiloId":hilo,"chatId":hilo,"convId":hilo,"gen":1,"turnoId":turno,"texto":p.prompt,"adjuntos":[],
                "config":{"modelo":inicio.modelo,"modo":modo,"esfuerzo":inicio.esfuerzo}});
            let (mut tx, rx) = oneshot::channel();
            let n = self.nucleo.clone();
            let corrida = self.corrida.clone();
            mutex(&n.dag.hilos).insert(
                hilo.clone(),
                HiloDag {
                    correcciones: Vec::new(),
                    rol: p.nodo.clave().to_owned(),
                    nodo: p.nodo.id.clone(),
                    intento: intento + 1,
                    meta,
                    corrida: corrida.clone(),
                },
            );
            tokio::spawn(async move {
                let r = n.turno_dag(&hilo, &turno, arranque, envio, &mut tx).await;
                n.accion_motor_interna("motor_cerrar", json!({"hiloId":hilo}))
                    .await;
                mutex(&n.estado).sesiones.remove(&hilo);
                mutex(&n.bus.canales).remove(&format!("hilo:{hilo}"));
                mutex(&n.dag.hilos).remove(&hilo);
                corrida.nodo_liberado.notify_one();
                let _ = tx.send(r);
            });
            rx.await
                .map_err(|_| "Se interrumpió el trabajador del nodo".to_owned())?
        })
    }
}

impl NucleoDaemon {
    async fn turno_dag(
        self: &Arc<Self>,
        hilo: &str,
        turno: &str,
        arranque: Value,
        envio: Value,
        fin: &mut oneshot::Sender<Result<Value, String>>,
    ) -> Result<Value, String> {
        if fin.is_closed() {
            return Err("Nodo cancelado".into());
        }
        let canal = format!("hilo:{hilo}");
        let mut eventos = self.bus.suscribir();
        respuesta_motor(self.accion_motor_interna("motor_iniciar", arranque).await)?;
        if fin.is_closed() {
            return Err("Nodo cancelado".into());
        }
        let enviado = tokio::select! {
            _ = fin.closed() => return Err("Nodo cancelado".into()),
            r = self.accion_motor_interna("motor_enviar", envio) => r,
        };
        respuesta_motor(enviado)?;
        let mut turno = turno.to_owned();
        loop {
            let evento = tokio::select! {
                _ = fin.closed() => return Err("Nodo cancelado".into()),
                r = eventos.recv() => r,
            };
            let releer = match evento {
                Ok(e) if e.canal == canal => vec![e],
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    self.bus.eventos_canal(&canal, 0).0
                }
                Err(_) => return Err("El bus del motor se cerró".into()),
            };
            for e in releer {
                if e.payload["gen"] != 1 {
                    continue;
                }
                if e.tipo == "turno_fin" && e.payload["turno"]["pregunta"]["turnoId"] == turno {
                    if e.payload["ev"]["ok"] != false {
                        let notas = mutex(&self.dag.hilos).get_mut(hilo)
                            .map(|h| std::mem::take(&mut h.correcciones)).unwrap_or_default();
                        if !notas.is_empty() {
                            if fin.is_closed() { return Err("Nodo cancelado".into()); }
                            turno = format!("{hilo}-{}", super::diario::uuid()?);
                            let texto = notas.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n\n");
                            let envio = json!({"hiloId":hilo,"convId":hilo,"gen":1,"turnoId":turno,
                                "texto":texto,"adjuntos":[]});
                            let r = tokio::select! {
                                _ = fin.closed() => return Err("Nodo cancelado".into()),
                                r = self.accion_motor_interna("motor_enviar", envio) => r,
                            };
                            respuesta_motor(r)?;
                            continue;
                        }
                    }
                    return Ok(
                        json!({"texto":e.payload["turno"]["texto"], "esError":e.payload["ev"]["ok"] == false}),
                    );
                }
                if e.tipo == "terminado" {
                    return Err("El motor terminó antes de responder al nodo".into());
                }
            }
        }
    }
}

fn respuesta_motor(r: Value) -> Result<(), String> {
    if r["ok"] == true {
        Ok(())
    } else {
        Err(r["error"]
            .as_str()
            .unwrap_or("El motor rechazó el nodo")
            .to_owned())
    }
}
