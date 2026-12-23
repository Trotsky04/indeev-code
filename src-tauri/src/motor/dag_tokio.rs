//! Ejecutor de flujos: grafo topológico en Tokio con cola de trabajadores.

#![forbid(unsafe_code)]

mod cola;
pub(super) use cola::RegistroPasantes;
mod rol;
pub use rol::ConfiguracionRol;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{watch, Notify, Semaphore};
use tokio::task::JoinSet;

use super::auth::MotorAuth;
use super::emisor::EmisorEventos;
use super::flujos_v2::{ejecutar_nodo_determinista, extraer_ruta_json, ReglaCondicion, SpecNodoDeterminista};
use super::sistema;

pub const MAX_PASOS_DAG: usize = 128;

pub const MAX_ROLES_FLUJO: usize = 12;

pub const MAX_CORRIDAS_POR_FLUJO: usize = 50;

pub const MAX_PENDIENTES_POR_ROL: usize = 100;

pub const CONCURRENCIA_DEFECTO: usize = 8;
const MAX_REINTENTOS: u64 = 5;
const MAX_HECHOS_POR_ROL: usize = 100;
pub(super) const AAD_DEFINICIONES: &str = "flujos:registrados";
const EVENTO_CORRIDA: &str = "flujo_v2_corrida_evento";
const EVENTO_COLA: &str = "flujo_cola_actualizada";
const TIPOS_DETERMINISTAS: [&str; 7] = ["input_webhook", "condicion_if", "condicion_switch", "codigo_python", "codigo_rust", "output_respuesta", "verificar_proyecto"];

fn ahora_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn id_unico(prefijo: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("{prefijo}_{}_{}", ahora_ms(), SEQ.fetch_add(1, Ordering::Relaxed))
}

fn id_flexible<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        otro => otro.to_string(),
    })
}

fn puerto_flexible<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = match Value::deserialize(d)? {
        Value::String(s) => s,
        _ => String::new(),
    };
    Ok(if s.trim().is_empty() { "out".into() } else { s.trim().to_owned() })
}

fn puerto_out() -> String {
    "out".into()
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct NodoDag {
    #[serde(deserialize_with = "id_flexible")]
    pub id: String,
    #[serde(default)]
    pub tipo: String,
    #[serde(default)]
    pub rol: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub proveedor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(flatten)]
    pub inicio: ConfiguracionRol,
    #[serde(default)]
    pub cfg: Value,
}

impl NodoDag {
    pub fn clave(&self) -> &str {
        if self.rol.trim().is_empty() {
            &self.id
        } else {
            &self.rol
        }
    }

    pub fn es_agentico(&self) -> bool {
        !TIPOS_DETERMINISTAS.contains(&self.tipo.as_str())
    }

    fn requiere_acuse(&self) -> bool {
        self.es_agentico() || self.es_codigo() || self.tipo == "verificar_proyecto"
    }

    fn es_codigo(&self) -> bool {
        matches!(self.tipo.as_str(), "codigo_python" | "codigo_rust")
    }

    fn cfg_u64(&self, k: &str) -> Option<u64> {
        self.cfg.get(k).and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)).or_else(|| v.as_str()?.trim().parse().ok()))
    }

    fn timeout_ms(&self) -> u64 {
        let defecto = match self.tipo.as_str() {
            "codigo_python" => 10_000,
            "codigo_rust" => 5_000,
            "verificar_proyecto" => 15 * 60_000,
            "condicion_if" | "condicion_switch" | "input_webhook" | "output_respuesta" => 5_000,
            _ => 12 * 60_000,
        };
        self.cfg_u64("timeoutMs").or_else(|| self.cfg_u64("timeout_ms")).filter(|&t| t > 0).unwrap_or(defecto).clamp(50, 60 * 60_000)
    }

    fn reintentos(&self) -> u64 {
        self.cfg_u64("reintentos").unwrap_or(0).min(MAX_REINTENTOS)
    }

    fn backoff_ms(&self) -> u64 {
        self.cfg_u64("backoffMs").or_else(|| self.cfg_u64("backoff_ms")).unwrap_or(250).clamp(1, 30_000)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ConexionDag {
    #[serde(deserialize_with = "id_flexible")]
    pub de: String,
    #[serde(default = "puerto_out", deserialize_with = "puerto_flexible")]
    pub puerto: String,
    #[serde(deserialize_with = "id_flexible")]
    pub a: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct DefinicionFlujo {
    #[serde(deserialize_with = "id_flexible")]
    pub id: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default = "reutilizable_por_defecto")]
    pub reutilizable: bool,
    #[serde(default, rename = "modoDespertar")]
    pub modo_despertar: Option<String>,
    #[serde(default)]
    pub nodos: Vec<NodoDag>,
    #[serde(default)]
    pub conexiones: Vec<ConexionDag>,
}

fn reutilizable_por_defecto() -> bool { true }

pub fn es_pipeline_dag(def: &DefinicionFlujo) -> bool {
    !def.conexiones.is_empty() || def.nodos.iter().any(|n| !n.es_agentico())
}

impl DefinicionFlujo {
    pub(crate) fn orquestador(&self) -> Option<&NodoDag> {
        self.nodos.iter().find(|n| n.tipo == "orquestador")
            .or_else(|| self.nodos.iter().find(|n| n.rol == "orquestador"))
            .or_else(|| self.nodos.iter().find(|n| n.es_agentico()))
    }
}

fn slug_simple(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

pub(super) fn validar_id_flujo(flujo_id: &str) -> Result<String, String> {
    let id = flujo_id.trim();
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Identificador de flujo inválido".into());
    }
    Ok(id.to_owned())
}

#[derive(Debug, Clone)]
pub struct AristaPlan {
    pub de: usize,
    pub puerto: String,
    pub a: usize,
}

#[derive(Debug, Clone)]
pub struct PlanDag {
    pub nodos: Vec<NodoDag>,
    pub aristas: Vec<AristaPlan>,
    pub entrantes: Vec<Vec<usize>>,
    pub salientes: Vec<Vec<usize>>,

    pub entradas: Vec<usize>,

    pub activos: Vec<bool>,
    pub orden_topologico: Vec<usize>,
    pub advertencias: Vec<String>,
}

pub fn validar_dag(def: &DefinicionFlujo) -> Result<PlanDag, String> {
    if def.nodos.is_empty() {
        return Err("El flujo no tiene nodos configurados.".into());
    }
    if def.nodos.len() > MAX_PASOS_DAG {
        return Err(format!("El flujo excede el tope de seguridad de {MAX_PASOS_DAG} nodos ejecutables."));
    }
    let mut indice: HashMap<&str, usize> = HashMap::new();
    for (i, n) in def.nodos.iter().enumerate() {
        if n.id.trim().is_empty() {
            return Err(format!("El nodo #{} no tiene id.", i + 1));
        }
        if indice.insert(n.id.as_str(), i).is_some() {
            return Err(format!("Id de nodo duplicado: «{}».", n.id));
        }
    }
    let n = def.nodos.len();
    let mut advertencias = Vec::new();
    let mut aristas: Vec<AristaPlan> = Vec::new();
    let mut vistas: HashSet<(usize, String, usize)> = HashSet::new();
    for c in &def.conexiones {
        let (Some(&de), Some(&a)) = (indice.get(c.de.as_str()), indice.get(c.a.as_str())) else {
            advertencias.push(format!("Conexión ignorada: referencia un nodo inexistente ({} → {}).", c.de, c.a));
            continue;
        };
        if de == a {
            return Err(format!("Ciclo detectado: el nodo «{}» se conecta consigo mismo.", def.nodos[de].nombre_o_id()));
        }
        if vistas.insert((de, c.puerto.clone(), a)) {
            aristas.push(AristaPlan { de, puerto: c.puerto.clone(), a });
        }
    }
    let mut entrantes = vec![Vec::new(); n];
    let mut salientes = vec![Vec::new(); n];
    for (k, e) in aristas.iter().enumerate() {
        salientes[e.de].push(k);
        entrantes[e.a].push(k);
    }

    let mut grado: Vec<usize> = entrantes.iter().map(Vec::len).collect();
    let mut cola: VecDeque<usize> = (0..n).filter(|&i| grado[i] == 0).collect();
    let mut orden = Vec::with_capacity(n);
    while let Some(i) = cola.pop_front() {
        orden.push(i);
        for &k in &salientes[i] {
            let d = aristas[k].a;
            grado[d] -= 1;
            if grado[d] == 0 {
                cola.push_back(d);
            }
        }
    }
    if orden.len() < n {
        let en_ciclo: Vec<String> = (0..n).filter(|&i| grado[i] > 0).map(|i| def.nodos[i].nombre_o_id()).collect();
        return Err(format!("Ciclo detectado en el flujo entre: {}.", en_ciclo.join(", ")));
    }

    let mut comp = vec![usize::MAX; n];
    let mut ncomp = 0;
    for s in 0..n {
        if comp[s] != usize::MAX {
            continue;
        }
        let mut pila = vec![s];
        comp[s] = ncomp;
        while let Some(i) = pila.pop() {
            for &k in entrantes[i].iter().chain(salientes[i].iter()) {
                let otro = if aristas[k].de == i { aristas[k].a } else { aristas[k].de };
                if comp[otro] == usize::MAX {
                    comp[otro] = ncomp;
                    pila.push(otro);
                }
            }
        }
        ncomp += 1;
    }
    let tiene_aristas = |i: usize| !entrantes[i].is_empty() || !salientes[i].is_empty();
    let raices: Vec<usize> = (0..n).filter(|&i| entrantes[i].is_empty()).collect();
    let principal = raices
        .iter()
        .copied()
        .find(|&i| def.nodos[i].tipo == "input_webhook" && tiene_aristas(i))
        .or_else(|| raices.iter().copied().find(|&i| tiene_aristas(i)))
        .or_else(|| raices.iter().copied().find(|&i| def.nodos[i].tipo == "input_webhook"))
        .or_else(|| raices.first().copied())
        .ok_or("El flujo no tiene nodo de entrada.")?;
    let comp_principal = comp[principal];
    let mut activos = vec![false; n];
    let mut desconectados = Vec::new();
    for i in 0..n {
        if comp[i] == comp_principal {
            activos[i] = true;
        } else if tiene_aristas(i) {
            desconectados.push(def.nodos[i].nombre_o_id());
        } else {
            advertencias.push(format!("Nodo aislado ignorado: «{}».", def.nodos[i].nombre_o_id()));
        }
    }
    if !desconectados.is_empty() {
        return Err(format!(
            "Subgrafo desconectado: los nodos {} no son alcanzables desde la entrada del flujo.",
            desconectados.join(", ")
        ));
    }
    let entradas: Vec<usize> = raices.into_iter().filter(|&i| activos[i]).collect();
    let orden_topologico = orden.into_iter().filter(|&i| activos[i]).collect();
    Ok(PlanDag { nodos: def.nodos.clone(), aristas, entrantes, salientes, entradas, activos, orden_topologico, advertencias })
}

impl PlanDag {
    fn indice_de(&self, nodo_id: &str) -> Option<usize> {
        self.nodos.iter().position(|n| n.id == nodo_id)
    }
}

fn es_nodo_terminal_salida(tipo: &str) -> bool {
    matches!(tipo, "output_respuesta" | "respuesta_http" | "resultado")
}

fn es_nodo_codigo_o_comando(tipo: &str) -> bool {
    matches!(tipo, "codigo_python" | "codigo_rust" | "codigo" | "script" | "bash")
}

pub fn puertos_salientes_nodo(nodo: &NodoDag) -> Vec<String> {
    match nodo.tipo.as_str() {
        t if es_nodo_terminal_salida(t) => Vec::new(),
        "verificar_proyecto" => vec!["aprobado".into(), "rechazado".into(), "error".into()],
        "condicion_if" | "if" => vec!["true".into(), "false".into(), "error".into()],
        "condicion_switch" | "switch" => {
            let mut puertos = Vec::new();
            for r in reglas_de(&nodo.cfg) {
                let p = r
                    .puerto
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("caso_1")
                    .to_owned();
                if !puertos.contains(&p) {
                    puertos.push(p);
                }
            }
            for base in ["default", "error"] {
                if !puertos.iter().any(|p| p == base) {
                    puertos.push(base.to_owned());
                }
            }
            puertos
        }
        _ => vec!["out".into(), "default".into(), "ok".into(), "error".into()],
    }
}

pub fn inspeccionar_grafo_flujo(
    def: &DefinicionFlujo,
    actor: Option<&super::daemon::MetaHilo>,
) -> Value {
    let mut errores: Vec<String> = Vec::new();
    let mut errores_por_nodo: Vec<Value> = Vec::new();
    let mut advertencias: Vec<String> = Vec::new();
    let mut puertos_por_nodo = Map::new();

    if def.nodos.is_empty() {
        errores.push("El flujo no tiene nodos configurados.".into());
    }
    if def.nodos.len() > MAX_PASOS_DAG {
        errores.push(format!(
            "El flujo excede el tope de seguridad de {MAX_PASOS_DAG} nodos ejecutables ({}).",
            def.nodos.len()
        ));
    }

    let mut roles_agenticos = 0usize;
    let mut nodos_codigo = 0usize;
    let mut indice: HashMap<&str, usize> = HashMap::new();
    let actor_sin_bypass = actor.is_some_and(|m| {
        m.es_sala
            || m.webhook_restringido
            || m.forzar_sin_bypass_http
            || super::daemon::modo_efectivo(m) != "bypassPermissions"
    });

    for (i, n) in def.nodos.iter().enumerate() {
        let etiqueta_id = if n.id.trim().is_empty() {
            format!("#{}", i + 1)
        } else {
            n.id.clone()
        };
        if n.id.trim().is_empty() {
            let det = format!("El nodo #{} no tiene id.", i + 1);
            errores.push(det.clone());
            errores_por_nodo.push(json!({
                "nodoId": etiqueta_id,
                "codigo": "id_vacio",
                "detalle": det,
            }));
        } else if indice.insert(n.id.as_str(), i).is_some() {
            let det = format!("Id de nodo duplicado: «{}».", n.id);
            errores.push(det.clone());
            errores_por_nodo.push(json!({
                "nodoId": n.id,
                "codigo": "id_duplicado",
                "detalle": det,
            }));
        }

        let puertos = puertos_salientes_nodo(n);
        puertos_por_nodo.insert(etiqueta_id.clone(), json!(puertos));

        if n.es_agentico() {
            roles_agenticos += 1;
            if roles_agenticos > MAX_ROLES_FLUJO {
                let det = format!(
                    "El nodo «{}» excede el límite de {MAX_ROLES_FLUJO} roles agénticos permanentes.",
                    n.nombre_o_id()
                );
                errores_por_nodo.push(json!({
                    "nodoId": etiqueta_id,
                    "codigo": "max_roles_excedido",
                    "detalle": det,
                }));
            }
        }
        if es_nodo_codigo_o_comando(&n.tipo) {
            nodos_codigo += 1;
            if actor_sin_bypass {
                let det = format!(
                    "El nodo de código/comando «{}» requiere techo efectivo bypassPermissions.",
                    n.nombre_o_id()
                );
                errores.push(det.clone());
                errores_por_nodo.push(json!({
                    "nodoId": etiqueta_id,
                    "codigo": "techo_codigo_insuficiente",
                    "detalle": det,
                }));
            }
        }
    }

    if roles_agenticos > MAX_ROLES_FLUJO {
        errores.push(format!(
            "El flujo excede el tope de {MAX_ROLES_FLUJO} roles agénticos permanentes ({roles_agenticos})."
        ));
    }

    let n = def.nodos.len();
    let mut aristas: Vec<AristaPlan> = Vec::new();
    let mut vistas: HashSet<(usize, String, usize)> = HashSet::new();
    for c in &def.conexiones {
        let de_opt = indice.get(c.de.as_str()).copied();
        let a_opt = indice.get(c.a.as_str()).copied();
        match (de_opt, a_opt) {
            (None, _) => {
                let det = format!("La conexión referencia un nodo origen inexistente («{}» -> «{}»).", c.de, c.a);
                errores.push(det.clone());
                errores_por_nodo.push(json!({
                    "nodoId": c.de,
                    "codigo": "nodo_origen_inexistente",
                    "detalle": det,
                }));
                continue;
            }
            (Some(de), None) => {
                let det = format!("La conexión desde «{}» apunta a un nodo destino inexistente («{}»).", def.nodos[de].id, c.a);
                errores.push(det.clone());
                errores_por_nodo.push(json!({
                    "nodoId": def.nodos[de].id,
                    "codigo": "nodo_destino_inexistente",
                    "detalle": det,
                }));
                continue;
            }
            (Some(de), Some(a)) => {
                if de == a {
                    let det = format!("Ciclo detectado: el nodo «{}» se conecta consigo mismo.", def.nodos[de].nombre_o_id());
                    errores.push(det.clone());
                    errores_por_nodo.push(json!({
                        "nodoId": def.nodos[de].id,
                        "codigo": "ciclo_autonodo",
                        "detalle": det,
                    }));
                }
                let permitidos = puertos_salientes_nodo(&def.nodos[de]);
                if es_nodo_terminal_salida(&def.nodos[de].tipo) {
                    let det = format!(
                        "El nodo de salida final «{}» ({}) no admite conexiones salientes (puerto «{}» hacia «{}»).",
                        def.nodos[de].nombre_o_id(),
                        def.nodos[de].tipo,
                        c.puerto,
                        def.nodos[a].id
                    );
                    errores.push(det.clone());
                    errores_por_nodo.push(json!({
                        "nodoId": def.nodos[de].id,
                        "codigo": "puerto_invalido",
                        "detalle": det,
                    }));
                } else if !permitidos.iter().any(|p| p == &c.puerto) {
                    let det = format!(
                        "El nodo «{}» ({}) no admite el puerto saliente «{}» (válidos: {}).",
                        def.nodos[de].nombre_o_id(),
                        def.nodos[de].tipo,
                        c.puerto,
                        permitidos.join(", ")
                    );
                    errores.push(det.clone());
                    errores_por_nodo.push(json!({
                        "nodoId": def.nodos[de].id,
                        "codigo": "puerto_invalido",
                        "detalle": det,
                    }));
                }
                if de != a && vistas.insert((de, c.puerto.clone(), a)) {
                    aristas.push(AristaPlan { de, puerto: c.puerto.clone(), a });
                }
            }
        }
    }

    let mut nodos_activos = 0usize;
    let mut orden_ids: Vec<String> = Vec::new();
    if n > 0 && indice.len() == n {
        let mut entrantes = vec![Vec::new(); n];
        let mut salientes = vec![Vec::new(); n];
        for (k, e) in aristas.iter().enumerate() {
            salientes[e.de].push(k);
            entrantes[e.a].push(k);
        }
        let mut grado: Vec<usize> = entrantes.iter().map(Vec::len).collect();
        let mut cola: VecDeque<usize> = (0..n).filter(|&i| grado[i] == 0).collect();
        let mut orden = Vec::with_capacity(n);
        while let Some(i) = cola.pop_front() {
            orden.push(i);
            for &k in &salientes[i] {
                let d = aristas[k].a;
                grado[d] -= 1;
                if grado[d] == 0 {
                    cola.push_back(d);
                }
            }
        }
        if orden.len() < n {
            let mut nombres_ciclo = Vec::new();
            for i in (0..n).filter(|&i| grado[i] > 0) {
                nombres_ciclo.push(def.nodos[i].nombre_o_id());
                errores_por_nodo.push(json!({
                    "nodoId": def.nodos[i].id,
                    "codigo": "ciclo_grafo",
                    "detalle": format!("El nodo «{}» forma parte de un ciclo dirigido.", def.nodos[i].nombre_o_id()),
                }));
            }
            errores.push(format!("Ciclo detectado en el flujo entre: {}.", nombres_ciclo.join(", ")));
        } else {
            let mut comp = vec![usize::MAX; n];
            let mut ncomp = 0;
            for s in 0..n {
                if comp[s] != usize::MAX {
                    continue;
                }
                let mut pila = vec![s];
                comp[s] = ncomp;
                while let Some(i) = pila.pop() {
                    for &k in entrantes[i].iter().chain(salientes[i].iter()) {
                        let otro = if aristas[k].de == i { aristas[k].a } else { aristas[k].de };
                        if comp[otro] == usize::MAX {
                            comp[otro] = ncomp;
                            pila.push(otro);
                        }
                    }
                }
                ncomp += 1;
            }
            let tiene_aristas = |i: usize| !entrantes[i].is_empty() || !salientes[i].is_empty();
            let raices: Vec<usize> = (0..n).filter(|&i| entrantes[i].is_empty()).collect();
            if let Some(principal) = raices
                .iter()
                .copied()
                .find(|&i| def.nodos[i].tipo == "input_webhook" && tiene_aristas(i))
                .or_else(|| raices.iter().copied().find(|&i| tiene_aristas(i)))
                .or_else(|| raices.iter().copied().find(|&i| def.nodos[i].tipo == "input_webhook"))
                .or_else(|| raices.first().copied())
            {
                let comp_principal = comp[principal];
                let mut activos = vec![false; n];
                let mut desconectados = Vec::new();
                for i in 0..n {
                    if comp[i] == comp_principal {
                        activos[i] = true;
                        nodos_activos += 1;
                    } else if tiene_aristas(i) {
                        desconectados.push(def.nodos[i].nombre_o_id());
                        errores_por_nodo.push(json!({
                            "nodoId": def.nodos[i].id,
                            "codigo": "subgrafo_desconectado",
                            "detalle": format!("El nodo «{}» pertenece a un subgrafo no alcanzable desde la entrada.", def.nodos[i].nombre_o_id()),
                        }));
                    } else {
                        advertencias.push(format!("Nodo aislado ignorado: «{}».", def.nodos[i].nombre_o_id()));
                    }
                }
                if !desconectados.is_empty() {
                    errores.push(format!(
                        "Subgrafo desconectado: los nodos {} no son alcanzables desde la entrada del flujo.",
                        desconectados.join(", ")
                    ));
                }
                orden_ids = orden
                    .into_iter()
                    .filter(|&i| activos[i])
                    .map(|i| def.nodos[i].id.clone())
                    .collect();
            } else {
                errores.push("El flujo no tiene nodo de entrada.".into());
            }
        }
    }

    json!({
        "ok": true,
        "valido": errores.is_empty(),
        "flujoId": def.id,
        "errores": errores,
        "erroresPorNodo": errores_por_nodo,
        "puertosPorNodo": puertos_por_nodo,
        "advertencias": advertencias,
        "estadisticas": {
            "totalNodos": def.nodos.len(),
            "totalConexiones": def.conexiones.len(),
            "nodosActivos": nodos_activos,
            "rolesAgenticos": roles_agenticos,
            "nodosCodigo": nodos_codigo,
            "maxRolesFlujo": MAX_ROLES_FLUJO,
            "maxPasosDag": MAX_PASOS_DAG,
            "pipelineDag": es_pipeline_dag(def),
            "ordenTopologico": orden_ids,
        }
    })
}

impl NodoDag {
    fn nombre_o_id(&self) -> String {
        if self.nombre.trim().is_empty() {
            self.id.clone()
        } else {
            self.nombre.clone()
        }
    }
}

pub fn neutralizar_slash(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut previo_espacio = true;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        out.push(c);
        if c == '/' && previo_espacio && it.peek().is_some_and(|n| !n.is_whitespace() && *n != '/') {
            out.push('\u{2060}');
        }
        previo_espacio = c.is_whitespace();
    }
    out
}

fn leer_ruta(raiz: &Value, ruta: &str) -> Option<Value> {
    let r = ruta.trim().trim_start_matches('.');
    if r.split('.').any(|s| matches!(s.trim(), "__proto__" | "constructor" | "prototype")) {
        return None;
    }
    extraer_ruta_json(raiz, r).cloned()
}

fn evaluar_expresion(expr: &str, ctx: &Value) -> (Option<Value>, bool) {
    let mut partes = expr.splitn(2, '|');
    let ruta = partes.next().unwrap_or("").trim();
    let json_filtro = partes.next().is_some_and(|f| f.trim().eq_ignore_ascii_case("json"));
    let r = ruta.strip_prefix('$').unwrap_or(ruta);
    let raiz_ruta = |raiz: &str| -> Option<&str> {
        if r == raiz {
            Some("")
        } else {
            r.strip_prefix(raiz).and_then(|x| x.strip_prefix('.'))
        }
    };
    let val = if let Some(sub) = raiz_ruta("input") {
        leer_ruta(&ctx["input"], sub)
    } else if let Some(sub) = raiz_ruta("prev") {
        leer_ruta(&ctx["prev"], sub)
    } else if let Some(sub) = raiz_ruta("nodes") {
        leer_ruta(&ctx["nodes"], sub)
    } else if let Some(sub) = raiz_ruta("branches") {
        leer_ruta(&ctx["branches"], sub)
    } else {
        leer_ruta(&ctx["prev"], r).or_else(|| leer_ruta(&ctx["input"], r))
    };
    (val, json_filtro)
}

fn valor_a_texto(v: Option<Value>, json_filtro: bool) -> String {
    if json_filtro {
        return v.unwrap_or(Value::Null).to_string();
    }
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s,
        Some(o @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string_pretty(&o).unwrap_or_default(),
        Some(o) => o.to_string(),
    }
}

pub fn interpolar(plantilla: &str, ctx: &Value, neutralizar: bool) -> (String, bool) {
    let mut out = String::with_capacity(plantilla.len());
    let mut resto = plantilla;
    let mut tokens = false;
    while let Some(ini) = resto.find("{{") {
        let Some(fin_rel) = resto[ini + 2..].find("}}") else { break };
        out.push_str(&resto[..ini]);
        let expr = &resto[ini + 2..ini + 2 + fin_rel];
        let (v, jf) = evaluar_expresion(expr, ctx);
        let txt = valor_a_texto(v, jf);
        out.push_str(&if neutralizar { neutralizar_slash(&txt) } else { txt });
        tokens = true;
        resto = &resto[ini + 2 + fin_rel + 2..];
    }
    out.push_str(resto);
    if neutralizar && tokens {
        out = neutralizar_slash(&out);
    }
    (out, tokens)
}

fn serializar_para_prompt(v: &Value, max: usize) -> String {
    let t = match v {
        Value::String(s) => s.clone(),
        otro => serde_json::to_string_pretty(otro).unwrap_or_default(),
    };
    let mut t = neutralizar_slash(&t);
    if t.len() > max {
        let mut corte = max;
        while !t.is_char_boundary(corte) {
            corte -= 1;
        }
        t.truncate(corte);
        t.push_str("\n…(truncado)");
    }
    t
}

pub fn construir_prompt(nodo: &NodoDag, ctx: &Value, nombre_flujo: &str) -> String {
    let (texto, tokens) = interpolar(nodo.prompt.as_deref().unwrap_or(""), ctx, true);
    if tokens {
        return texto;
    }
    let previo = if texto.is_empty() { String::new() } else { format!("{texto}\n\n") };
    format!(
        "{previo}[Entrada recibida del paso anterior en el pipeline «{nombre_flujo}»]\n```json\n{}\n```",
        serializar_para_prompt(&ctx["prev"], 16_000)
    )
}

pub fn extraer_salida_agente(v: Value) -> Result<Value, String> {
    let Value::String(t) = v else { return Ok(v) };
    let t = t.trim().to_owned();
    let fallos = [
        "[Error",
        "(el turno falló",
        "(el chat consultado",
        "(la sesión del chat consultado",
        "(consulta interrumpida",
        "(tiempo de espera agotado",
        "(espera de cuota cancelada",
        "(ejecución interrumpida",
    ];
    if fallos.iter().any(|p| t.starts_with(p)) {
        return Err(t);
    }
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        if let Ok(j) = serde_json::from_str::<Value>(&t) {
            return Ok(j);
        }
    }
    if let Some(ini) = t.find("```json") {
        if let Some(fin) = t[ini + 7..].find("```") {
            if let Ok(j) = serde_json::from_str::<Value>(t[ini + 7..ini + 7 + fin].trim()) {
                return Ok(j);
            }
        }
    }
    Ok(json!({ "ok": true, "texto": t }))
}

pub fn normalizar_entrada(def: &DefinicionFlujo, entrada: Value, es_http: bool) -> Value {
    if es_http && entrada.is_object() {
        return entrada;
    }
    let body = match entrada {
        Value::String(s) => {
            let t = s.trim();
            if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
                serde_json::from_str(t).unwrap_or_else(|_| json!({ "mensaje": s, "texto": s }))
            } else {
                json!({ "mensaje": s, "texto": s })
            }
        }
        Value::Null => json!({ "mensaje": "" }),
        otro => otro,
    };
    let slug = def.slug.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| slug_simple(&def.nombre));
    let mut base = Map::new();
    base.insert("method".into(), json!("CHAT"));
    base.insert("path".into(), json!(format!("/flujo/{slug}")));
    base.insert("query".into(), json!({}));
    base.insert("headers".into(), json!({}));
    base.insert("body".into(), body.clone());
    match body {
        Value::Object(m) => {
            for (k, v) in m {
                base.insert(k, v);
            }
        }
        otro => {
            base.insert("valor".into(), otro);
        }
    }
    Value::Object(base)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModoSeguridad {
    pub sin_bypass: bool,
    pub modo_plan: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeticionAgentica {
    pub flujo_id: String,
    pub corrida_id: Option<String>,
    pub encargo_id: Option<String>,
    pub nodo: NodoDag,
    pub prompt: String,
    pub contexto: Value,
    pub modo: ModoSeguridad,

    pub origen: String,
}

pub type FuturoAgentico<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;

pub trait EjecutorAgentico: Send + Sync {
    fn ejecutar<'a>(&'a self, peticion: PeticionAgentica) -> FuturoAgentico<'a>;
}

pub struct EjecutorAgenticoAusente;

impl EjecutorAgentico for EjecutorAgenticoAusente {
    fn ejecutar<'a>(&'a self, _p: PeticionAgentica) -> FuturoAgentico<'a> {
        Box::pin(async { Err("El nodo agéntico requiere la app abierta".to_string()) })
    }
}

#[derive(Clone)]
pub struct CallbackPasoCorrida(Arc<dyn Fn(&str, Option<&[PasoCorrida]>) -> Result<(), String> + Send + Sync>);

impl CallbackPasoCorrida {
    pub fn nuevo(f: impl Fn(&str, Option<&[PasoCorrida]>) -> Result<(), String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn invocar(&self, nodo: &str, pasos: Option<&[PasoCorrida]>) -> Result<(), String> {
        (self.0)(nodo, pasos)
    }
}

pub(super) fn actualizar_paso(
    actual: &mut Value, nodo: &str, pasos: Option<&[PasoCorrida]>,
    guardar: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<(), String> {
    let mut snap = actual.clone();
    let pendientes = snap["enVuelo"].as_array_mut().ok_or("Falta el registro de intentos")?;
    if let Some(pasos) = pasos {
        pendientes.retain(|id| id != nodo);
        snap["pasos"] = json!(pasos);
    } else {
        pendientes.push(json!(nodo));
    }
    guardar(&snap)?;
    *actual = snap;
    Ok(())
}

pub(super) fn acuse_guardado(lista: &[Value], origen: &str, op: Option<&str>) -> Result<Option<Value>, String> {
    for r in lista.iter().rev() {
        let acuse = &r["acuseReanudacion"];
        if !acuse.is_object() { continue; }
        if op.is_some() && acuse["operacionId"].as_str() == op {
            if acuse["reanudadaDe"] != origen { return Err("CONFLICTO_ID: otra corrida de origen".into()); }
            let mut previo = acuse.clone();
            previo["idempotente"] = json!(true);
            return Ok(Some(previo));
        }
    }
    Ok(None)
}

impl std::fmt::Debug for CallbackPasoCorrida {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CallbackPasoCorrida(..)")
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OpcionesCorrida {
    #[serde(alias = "es_http")]
    pub es_http: bool,
    #[serde(alias = "sin_bypass")]
    pub sin_bypass: bool,
    #[serde(alias = "forzar_modo_plan")]
    pub forzar_modo_plan: bool,
    #[serde(alias = "max_concurrencia")]
    pub max_concurrencia: Option<usize>,
    #[serde(alias = "sin_ventana")]
    pub sin_ventana: bool,
    #[serde(alias = "corrida_id")]
    pub corrida_id: Option<String>,
    pub origen: Option<String>,
    pub metodo: Option<String>,

    #[serde(default, alias = "pasos_confirmados")]
    pub pasos_confirmados: Vec<PasoCorrida>,

    #[serde(default, alias = "reanudada_de")]
    pub reanudada_de: Option<String>,

    #[serde(skip)]
    pub al_confirmar_paso: Option<CallbackPasoCorrida>,
    #[serde(skip)]
    pub acuse_reanudacion: Option<Value>,
}

impl OpcionesCorrida {
    pub fn modo_seguridad(&self) -> ModoSeguridad {
        ModoSeguridad { sin_bypass: self.es_http || self.sin_bypass, modo_plan: self.forzar_modo_plan }
    }
}

#[derive(Default)]
pub struct ControlCorrida {
    pub(super) chat_mcp: Option<String>,
    cancelada: AtomicBool,
    aviso: Notify,

    nodos_activos: Mutex<Vec<String>>,
}

impl ControlCorrida {
    pub fn cancelar(&self) {
        self.cancelada.store(true, Ordering::SeqCst);
        self.aviso.notify_one();
    }

    pub fn cancelada(&self) -> bool {
        self.cancelada.load(Ordering::SeqCst)
    }

    pub fn nodos_activos(&self) -> Vec<String> {
        self.nodos_activos.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn marcar_activo(&self, nodo_id: &str, activo: bool) {
        let mut g = self.nodos_activos.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|n| n != nodo_id);
        if activo {
            g.push(nodo_id.to_owned());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PasoCorrida {
    pub nodo_id: String,
    pub rol: String,
    pub nombre: String,
    pub tipo: String,
    pub rama: String,
    pub duracion_ms: u64,
    pub ok: bool,
    pub intentos: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub salida: Option<Value>,

    #[serde(default)]
    pub entrada: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoCorrida {
    pub corrida_id: String,
    pub flujo_id: String,
    pub ok: bool,
    pub error: Option<String>,
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub cuerpo: String,
    pub salida_final: Value,
    pub pasos: Vec<PasoCorrida>,
    pub omitidos: Vec<String>,
    pub roles_consultados: Vec<String>,
    pub duracion_ms: u64,
    pub sin_ventana: bool,
    pub sin_bypass: bool,
    pub modo_plan: bool,
    pub es_http: bool,
    pub cancelada: bool,
    pub advertencias: Vec<String>,
    pub entrada: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reanudada_de: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pasos_reutilizados: Vec<String>,
}

struct SalidaNodo {
    salida: Value,
    rama: String,
    logs: Option<String>,
    http: Option<(u16, HashMap<String, String>, String)>,
}

type Verificaciones = tokio::sync::Mutex<HashMap<
    (String, String, bool, u64),
    Arc<tokio::sync::OnceCell<super::flujos_v2::EjecucionCi>>,
>>;

#[derive(Clone)]
struct EntornoNodo {
    flujo_id: String,
    nombre_flujo: String,
    corrida_id: String,
    cwd: String,
    verificaciones: Arc<Verificaciones>,
    modo: ModoSeguridad,
    es_http: bool,
    sin_ventana: bool,
    ejecutor: Arc<dyn EjecutorAgentico>,
    emisor: EmisorEventos,
}

impl EntornoNodo {
    fn evento(&self, tipo: &str, extra: Value) {
        let mut v = json!({
            "tipo": tipo,
            "flujoId": self.flujo_id,
            "corridaId": self.corrida_id,
            "sinVentana": self.sin_ventana,
            "ts": ahora_ms(),
        });
        if let (Some(m), Value::Object(e)) = (v.as_object_mut(), extra) {
            m.extend(e);
        }
        self.emisor.emitir_valor(EVENTO_CORRIDA, v);
    }
}

fn reglas_de(cfg: &Value) -> Vec<ReglaCondicion> {
    cfg.get("reglas").cloned().and_then(|r| serde_json::from_value(r).ok()).unwrap_or_default()
}

fn respuesta_http(nodo: &NodoDag, ctx: &Value) -> (Value, (u16, HashMap<String, String>, String)) {
    let cfg = &nodo.cfg;
    let status = cfg.get("status").and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())).unwrap_or(200).clamp(100, 599) as u16;
    let mut headers = HashMap::from([("Content-Type".to_owned(), "application/json; charset=utf-8".to_owned())]);
    if let Some(h) = cfg.get("headersJson").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(h) {
            headers = m.into_iter().map(|(k, v)| (k, v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))).collect();
        }
    }
    let plantilla = cfg.get("plantilla").and_then(Value::as_str).unwrap_or("");
    if cfg.get("modoCuerpo").and_then(Value::as_str) == Some("plantilla") && !plantilla.trim().is_empty() {
        let (texto, _) = interpolar(plantilla, ctx, false);
        let salida = serde_json::from_str(&texto).unwrap_or_else(|_| Value::String(texto.clone()));
        return (salida, (status, headers, texto));
    }
    let salida = ctx["prev"].clone();
    let cuerpo = match &salida {
        Value::String(s) => s.clone(),
        Value::Null => json!({ "ok": true }).to_string(),
        otro => otro.to_string(),
    };
    (salida, (status, headers, cuerpo))
}

async fn ejecutar_nodo_una_vez(nodo: &NodoDag, ctx: &Value, entorno: &EntornoNodo, intento: u64) -> Result<SalidaNodo, String> {
    match nodo.tipo.as_str() {
        "input_webhook" => Ok(SalidaNodo { salida: ctx["input"].clone(), rama: "out".into(), logs: None, http: None }),
        "output_respuesta" => {
            let (salida, http) = respuesta_http(nodo, ctx);
            Ok(SalidaNodo { salida, rama: "out".into(), logs: None, http: Some(http) })
        }
        "verificar_proyecto" => {
            if entorno.modo.modo_plan || entorno.es_http || entorno.modo.sin_bypass {
                return Err("[Seguridad] Verificar proyecto requiere una corrida local con ejecución autorizada.".into());
            }
            let cwd = nodo.cfg["cwd"].as_str().filter(|p| !p.trim().is_empty()).unwrap_or(&entorno.cwd);
            let rapido = nodo.cfg["rapido"].as_bool().unwrap_or(false);
            use super::flujos_v2::{ejecutar_ci_comprometido, estado_revision_verificacion, resultado_verificacion};
            let estado = estado_revision_verificacion(cwd).await?;
            let timeout_ms = nodo.timeout_ms();
            let celda = entorno.verificaciones.lock().await
                .entry((cwd.to_owned(), estado.revision.clone(), rapido, timeout_ms))
                .or_default().clone();
            let ejecucion = celda.get_or_try_init(|| ejecutar_ci_comprometido(&estado, rapido, timeout_ms)).await?;

            let resultado = resultado_verificacion(cwd, estado, ejecucion.clone()).await;
            Ok(SalidaNodo {
                rama: resultado.estado().rama().into(),
                salida: serde_json::to_value(resultado).map_err(|e| e.to_string())?,
                logs: None,
                http: None,
            })
        }
        "condicion_if" | "condicion_switch" | "codigo_python" | "codigo_rust" => {
            if nodo.es_codigo() && entorno.modo.modo_plan {
                return Err("[Seguridad] Un chat en modo sólo lectura (plan) no puede disparar nodos de código nativo.".into());
            }
            let spec = SpecNodoDeterminista {
                tipo: nodo.tipo.clone(),
                entrada: ctx["prev"].clone(),
                reglas: reglas_de(&nodo.cfg),
                combinador: nodo.cfg.get("combinador").and_then(Value::as_str).map(str::to_owned),
                codigo: nodo.cfg.get("codigo").and_then(Value::as_str).map(str::to_owned),
                timeout_ms: Some(nodo.timeout_ms()),
            };
            let r = ejecutar_nodo_determinista(spec).await?;
            if r.get("ok").and_then(Value::as_bool) == Some(false) {
                return Err(r.get("error").and_then(Value::as_str).unwrap_or("El nodo devolvió ok=false").to_owned());
            }
            let rama = r.get("rama").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("out").to_owned();
            let salida = r.get("salida").cloned().unwrap_or_else(|| ctx["prev"].clone());
            let logs = r.get("logs").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            Ok(SalidaNodo { salida, rama, logs, http: None })
        }
        _ => {
            let prompt = construir_prompt(nodo, ctx, &entorno.nombre_flujo);
            let peticion = PeticionAgentica {
                flujo_id: entorno.flujo_id.clone(),
                corrida_id: Some(entorno.corrida_id.clone()),
                encargo_id: None,
                nodo: nodo.clone().con_base(&entorno.cwd),
                prompt,
                contexto: json!({
                    "input": ctx["input"],
                    "prev": ctx["prev"],
                    "branches": ctx["branches"],
                    "nodes": ctx["nodes"],
                    "intento": intento,
                }),
                modo: entorno.modo,
                origen: if entorno.es_http { "webhook".into() } else { "pipeline".into() },
            };
            let salida = extraer_salida_agente(entorno.ejecutor.ejecutar(peticion).await?)?;
            Ok(SalidaNodo { salida, rama: "out".into(), logs: None, http: None })
        }
    }
}

fn limite_externo(nodo: &NodoDag) -> Duration {
    let t = nodo.timeout_ms();
    let gracia = match nodo.tipo.as_str() {
        "codigo_python" => 2_000,
        "codigo_rust" => 120_000,
        "verificar_proyecto" => 70_000,
        _ => 0,
    };
    Duration::from_millis(t + gracia)
}

async fn ejecutar_nodo_con_politica(nodo: &NodoDag, ctx: &Value, entorno: &EntornoNodo) -> (Result<SalidaNodo, String>, u64, bool) {
    let reintentos = nodo.reintentos();
    let base = nodo.backoff_ms();
    let mut ultimo = String::new();
    for intento in 0..=reintentos {
        if intento > 0 {
            let espera = base.saturating_mul(1u64 << (intento - 1).min(16)).min(60_000);
            entorno.evento(
                "nodo_reintento",
                json!({ "nodoId": nodo.id, "rol": nodo.clave(), "intento": intento + 1, "backoffMs": espera, "error": ultimo }),
            );
            tokio::time::sleep(Duration::from_millis(espera)).await;
        }
        match tokio::time::timeout(limite_externo(nodo), ejecutar_nodo_una_vez(nodo, ctx, entorno, intento)).await {
            Ok(Ok(s)) => return (Ok(s), intento + 1, false),
            Ok(Err(e)) => ultimo = e,
            Err(_) => {
                ultimo = format!("El nodo «{}» excedió su timeout de {} ms.", nodo.nombre_o_id(), nodo.timeout_ms());
                if nodo.requiere_acuse() {
                    return (Err(ultimo), intento + 1, true);
                }
            }
        }
    }
    (Err(ultimo), reintentos + 1, false)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EstadoArista {
    Pendiente,
    Viva,
    Muerta,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EstadoNodo {
    Pendiente,
    EnCurso,
    Hecho,
    Muerto,
}

struct Tablero<'a> {
    plan: &'a PlanDag,
    aristas: Vec<EstadoArista>,
    nodos: Vec<EstadoNodo>,
}

impl Tablero<'_> {
    fn resolver(&mut self, idx: usize, rama: Option<&str>) -> (Vec<usize>, Vec<usize>) {
        let mut listos = Vec::new();
        let mut omitidos = Vec::new();
        let mut pendientes_revisar: VecDeque<usize> = VecDeque::new();
        for &k in &self.plan.salientes[idx] {
            let viva = rama.is_some_and(|r| self.plan.aristas[k].puerto == r);
            self.aristas[k] = if viva { EstadoArista::Viva } else { EstadoArista::Muerta };
            pendientes_revisar.push_back(self.plan.aristas[k].a);
        }
        while let Some(d) = pendientes_revisar.pop_front() {
            if self.nodos[d] != EstadoNodo::Pendiente || !self.plan.activos[d] {
                continue;
            }
            let ent = &self.plan.entrantes[d];
            if ent.iter().any(|&k| self.aristas[k] == EstadoArista::Pendiente) {
                continue;
            }
            if ent.iter().any(|&k| self.aristas[k] == EstadoArista::Viva) {
                self.nodos[d] = EstadoNodo::EnCurso;
                listos.push(d);
            } else {
                self.nodos[d] = EstadoNodo::Muerto;
                omitidos.push(d);
                for &k in &self.plan.salientes[d] {
                    self.aristas[k] = EstadoArista::Muerta;
                    pendientes_revisar.push_back(self.plan.aristas[k].a);
                }
            }
        }
        (listos, omitidos)
    }
}

pub fn preparar_pasos_confirmados_para_plan(
    plan: &PlanDag,
    pasos_previos: &[PasoCorrida],
) -> Result<Vec<(usize, PasoCorrida)>, String> {
    let mut por_idx: HashMap<usize, PasoCorrida> = HashMap::new();
    for p in pasos_previos {
        if p.intentos == 0 || p.salida.is_none() {
            if p.ok && p.intentos > 0 {
                return Err(format!(
                    "CORRIDA_TRUNCADA_SIN_SALIDAS: el paso confirmado «{}» carece de salida persistida (registro truncado).",
                    p.nodo_id
                ));
            }
            if p.ok {
                return Err(format!(
                    "GRAFO_INCOMPATIBLE_PARA_REANUDAR: el paso «{}» carece de intentos o salida confirmada.",
                    p.nodo_id
                ));
            }
            continue;
        }
        let Some(idx) = plan.indice_de(&p.nodo_id).filter(|&i| plan.activos[i]) else {
            return Err(format!(
                "GRAFO_INCOMPATIBLE_PARA_REANUDAR: el nodo «{}» registrado en la corrida ya no existe o quedó fuera del grafo activo.",
                p.nodo_id
            ));
        };
        let rama = if p.rama.trim().is_empty() { "out" } else { p.rama.trim() };
        let tiene_arista_rama = plan.salientes[idx].iter().any(|&k| plan.aristas[k].puerto == rama);
        if !p.ok && !tiene_arista_rama {
            continue;
        }
        let nodo_actual = &plan.nodos[idx];
        let rama_compatible = if es_nodo_terminal_salida(&nodo_actual.tipo) {
            plan.salientes[idx].is_empty() && matches!(rama, "out" | "default" | "ok")
        } else {
            puertos_salientes_nodo(nodo_actual).iter().any(|x| x == rama)
        };
        if !rama_compatible {
            return Err(format!(
                "GRAFO_INCOMPATIBLE_PARA_REANUDAR: la rama confirmada «{rama}» no es reconciliable con el nodo «{}» ({}).",
                nodo_actual.id, nodo_actual.tipo
            ));
        }
        let mut normalizado = p.clone();
        normalizado.rama = rama.to_owned();
        por_idx.insert(idx, normalizado);
    }

    if por_idx.is_empty() {
        return Ok(Vec::new());
    }

    let mut sim = Tablero {
        plan,
        aristas: vec![EstadoArista::Pendiente; plan.aristas.len()],
        nodos: vec![EstadoNodo::Pendiente; plan.nodos.len()],
    };
    let mut ordenados = Vec::with_capacity(por_idx.len());
    for &idx in &plan.orden_topologico {
        let Some(paso) = por_idx.remove(&idx) else {
            continue;
        };
        let alcanzable = if plan.entrantes[idx].is_empty() {
            plan.entradas.contains(&idx) && sim.nodos[idx] == EstadoNodo::Pendiente
        } else {
            sim.nodos[idx] == EstadoNodo::EnCurso
        };
        if !alcanzable {
            return Err(format!(
                "GRAFO_INCOMPATIBLE_PARA_REANUDAR: las dependencias entrantes del paso confirmado «{}» cambiaron respecto al grafo actual.",
                plan.nodos[idx].id
            ));
        }
        sim.nodos[idx] = EstadoNodo::Hecho;
        let _ = sim.resolver(idx, Some(&paso.rama));
        ordenados.push((idx, paso));
    }
    if !por_idx.is_empty() {
        return Err(
            "GRAFO_INCOMPATIBLE_PARA_REANUDAR: existen pasos confirmados fuera del orden topológico activo.".into(),
        );
    }
    Ok(ordenados)
}

pub fn extraer_pasos_confirmados_reanudacion(
    def: &DefinicionFlujo,
    registro_origen: &Value,
) -> Result<Vec<PasoCorrida>, String> {
    let plan = validar_dag(def)?;
    let registro_truncado = registro_origen["truncado"].as_bool() == Some(true);
    let pasos_val = registro_origen
        .get("pasos")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if registro_truncado
        || pasos_val.iter().any(|p| {
            p["salidaTruncada"].as_bool() == Some(true)
                || (p["ok"].as_bool() == Some(true)
                    && p["intentos"].as_u64().unwrap_or(0) >= 1
                    && p.get("salida").is_none_or(Value::is_null))
        })
    {
        return Err(
            "CORRIDA_TRUNCADA_SIN_SALIDAS: el registro de la corrida superó 64 KiB y truncó las salidas de sus pasos; no es seguro reanudar sin salidas confirmadas."
                .into(),
        );
    }
    if registro_origen["enVuelo"].as_array().is_some_and(|ids| !ids.is_empty()) {
        return Err("EFECTO_INCIERTO: hay nodos sin acuse. Concilia sus efectos antes de reanudar.".into());
    }
    let pasos_raw: Vec<PasoCorrida> = serde_json::from_value(Value::Array(pasos_val))
        .map_err(|_| "No se pudo verificar el historial de pasos")?;
    let confirmados = preparar_pasos_confirmados_para_plan(&plan, &pasos_raw)?;
    if !registro_origen["enVuelo"].is_array()
        && (registro_origen["interrumpida"] == true || registro_origen["cancelada"] == true)
        && plan.nodos.iter().any(|n| n.requiere_acuse() && !confirmados.iter().any(|(_, p)| p.nodo_id == n.id))
    {
        return Err("EFECTO_INCIERTO: la corrida anterior carece de un registro de intentos. Revisa los nodos pendientes.".into());
    }
    if confirmados.is_empty() {
        return Err("SIN_PASOS_CONFIRMADOS: la corrida seleccionada no tiene pasos confirmados reutilizables.".into());
    }
    Ok(confirmados.into_iter().map(|(_, p)| p).collect())
}

pub fn validar_operacion_id_opcional(raw: Option<&Value>) -> Result<Option<String>, String> {
    let Some(v) = raw.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let s = v
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("operacion_id inválido: se espera un UUID canónico en minúsculas.")?;
    let norm = s.to_ascii_lowercase();
    let valido = norm.len() == 36
        && norm != "00000000-0000-0000-0000-000000000000"
        && norm.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        });
    if !valido {
        return Err("operacion_id inválido: se espera un UUID canónico.".into());
    }
    Ok(Some(norm))
}

pub fn normalizar_corrida_persistida(mut c: Value, esta_viva: bool) -> Value {
    if c["enCurso"].as_bool() == Some(true) && !esta_viva {
        c["enCurso"] = json!(false);
        c["activa"] = json!(false);
        c["ok"] = json!(false);
        c["interrumpida"] = json!(true);
        if c.get("error").and_then(Value::as_str).is_none_or(str::is_empty) {
            c["error"] = json!("(ejecución interrumpida antes de concluir)");
        }
    }
    c
}

pub async fn ejecutar_dag(
    def: &DefinicionFlujo,
    entrada: Value,
    opts: &OpcionesCorrida,
    ejecutor: Arc<dyn EjecutorAgentico>,
    emisor: EmisorEventos,
    control: Arc<ControlCorrida>,
) -> Result<ResultadoCorrida, String> {
    let plan = validar_dag(def)?;
    let modo = opts.modo_seguridad();
    if modo.modo_plan {
        if let Some(n) = plan.nodos.iter().enumerate().find(|(i, n)| plan.activos[*i] && n.es_codigo()).map(|(_, n)| n) {
            return Err(format!(
                "[Seguridad] Un chat en modo sólo lectura (plan) no puede disparar el nodo de código «{}».",
                n.nombre_o_id()
            ));
        }
    }
    let prehidratados = if opts.pasos_confirmados.is_empty() {
        Vec::new()
    } else {
        preparar_pasos_confirmados_para_plan(&plan, &opts.pasos_confirmados)?
    };
    let t0 = Instant::now();
    let corrida_id = opts.corrida_id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| id_unico("run"));
    let entrada_norm = normalizar_entrada(def, entrada, opts.es_http);
    let entorno = EntornoNodo {
        flujo_id: def.id.clone(),
        nombre_flujo: def.nombre.clone(),
        corrida_id: corrida_id.clone(),
        cwd: def.cwd.clone(),
        verificaciones: Arc::default(),
        modo,
        es_http: opts.es_http,
        sin_ventana: opts.sin_ventana,
        ejecutor,
        emisor,
    };
    entorno.evento(
        "corrida_inicio",
        json!({
            "nodos": plan.orden_topologico.len(),
            "sinBypass": modo.sin_bypass,
            "modoPlan": modo.modo_plan,
            "esHttp": opts.es_http,
            "reanudadaDe": opts.reanudada_de,
        }),
    );
    let sem = Arc::new(Semaphore::new(opts.max_concurrencia.unwrap_or(CONCURRENCIA_DEFECTO).clamp(1, 64)));
    let mut tablero = Tablero { plan: &plan, aristas: vec![EstadoArista::Pendiente; plan.aristas.len()], nodos: vec![EstadoNodo::Pendiente; plan.nodos.len()] };
    let mut salidas: Vec<Option<Value>> = vec![None; plan.nodos.len()];
    let mut nodes_ctx = Map::new();
    let mut pasos: Vec<PasoCorrida> = Vec::new();
    let mut pasos_reutilizados: Vec<String> = Vec::new();
    let mut omitidos: Vec<String> = Vec::new();
    let mut roles = Vec::new();
    let mut http: Option<(u16, HashMap<String, String>, String)> = None;
    let mut ultima_salida = entrada_norm.clone();
    let mut error: Option<String> = None;
    let mut ejecutados = 0usize;
    let mut js: JoinSet<(usize, Result<SalidaNodo, String>, u64, u64, bool)> = JoinSet::new();
    let mut entradas_nodo: Vec<Value> = vec![Value::Null; plan.nodos.len()];

    let lanzar = |idx: usize, salidas: &Vec<Option<Value>>, nodes_ctx: &Map<String, Value>, tablero: &Tablero, js: &mut JoinSet<_>| {
        let nodo = plan.nodos[idx].clone();
        let mut branches = Map::new();
        let mut ultimo_vivo = None;
        for &k in &plan.entrantes[idx] {
            if tablero.aristas[k] == EstadoArista::Viva {
                let src = plan.aristas[k].de;
                let v = salidas[src].clone().unwrap_or(Value::Null);
                branches.insert(plan.nodos[src].clave().to_owned(), v.clone());
                ultimo_vivo = Some(v);
            }
        }
        let prev = match (branches.len(), ultimo_vivo) {
            (0, _) => entrada_norm.clone(),
            (1, Some(v)) => v,
            _ => Value::Object(branches.clone()),
        };
        let ctx = json!({ "input": entrada_norm, "prev": prev, "branches": branches, "nodes": nodes_ctx });
        let entrada_nodo = prev.clone();
        let sem = sem.clone();
        let entorno = entorno.clone();
        let checkpoint = opts.al_confirmar_paso.clone();
        js.spawn(async move {
            let Ok(_permiso) = sem.acquire_owned().await else {
                return (idx, Err("Semáforo de concurrencia cerrado".to_string()), 0, 0, false);
            };
            if nodo.requiere_acuse() {
                if let Some(cb) = checkpoint {
                    if let Err(e) = cb.invocar(&nodo.id, None) {
                        return (idx, Err(format!("No se pudo registrar el intento: {e}")), 0, 0, true);
                    }
                }
            }
            entorno.evento("nodo_inicio", json!({ "nodoId": nodo.id, "rol": nodo.clave(), "tipoNodo": nodo.tipo }));
            let t = Instant::now();
            let (r, intentos, incierto) = ejecutar_nodo_con_politica(&nodo, &ctx, &entorno).await;
            (idx, r, intentos, t.elapsed().as_millis() as u64, incierto)
        });
        entrada_nodo
    };

    if prehidratados.is_empty() {
        for &i in &plan.entradas {
            tablero.nodos[i] = EstadoNodo::EnCurso;
            ejecutados += 1;
            entradas_nodo[i] = lanzar(i, &salidas, &nodes_ctx, &tablero, &mut js);
            control.marcar_activo(&plan.nodos[i].id, true);
        }
    } else {
        let confirmados_idx: HashSet<usize> = prehidratados.iter().map(|(i, _)| *i).collect();
        for (idx, paso) in prehidratados {
            let nodo = &plan.nodos[idx];
            if nodo.es_agentico() {
                roles.push(nodo.clave().to_owned());
            }
            let salida = paso.salida.clone().unwrap_or(Value::Null);
            if nodo.tipo == "output_respuesta" && paso.ok {
                let (_, h) = respuesta_http(
                    nodo,
                    &json!({ "input": entrada_norm, "prev": salida, "branches": {}, "nodes": nodes_ctx }),
                );
                http = Some(h);
            }
            nodes_ctx.insert(nodo.clave().to_owned(), salida.clone());
            if nodo.clave() != nodo.id {
                nodes_ctx.insert(nodo.id.clone(), salida.clone());
            }
            salidas[idx] = Some(salida.clone());
            entradas_nodo[idx] = paso.entrada.clone();
            ultima_salida = salida;
            tablero.nodos[idx] = EstadoNodo::Hecho;
            ejecutados += 1;
            pasos_reutilizados.push(nodo.id.clone());
            entorno.evento(
                "nodo_confirmado_reutilizado",
                json!({
                    "nodoId": nodo.id,
                    "rol": nodo.clave(),
                    "rama": paso.rama,
                    "intentos": paso.intentos,
                }),
            );
            pasos.push(paso.clone());
            let (_listos, muertos) = tablero.resolver(idx, Some(&paso.rama));
            for m in muertos {
                if !confirmados_idx.contains(&m) {
                    omitidos.push(plan.nodos[m].id.clone());
                    entorno.evento("nodo_omitido", json!({ "nodoId": plan.nodos[m].id, "rol": plan.nodos[m].clave() }));
                }
            }
        }
        for &i in &plan.orden_topologico {
            if confirmados_idx.contains(&i) {
                continue;
            }
            let listo_frontera = if plan.entradas.contains(&i) && tablero.nodos[i] == EstadoNodo::Pendiente {
                tablero.nodos[i] = EstadoNodo::EnCurso;
                true
            } else {
                tablero.nodos[i] == EstadoNodo::EnCurso
            };
            if listo_frontera {
                ejecutados += 1;
                if ejecutados > MAX_PASOS_DAG {
                    error = Some(format!("Se alcanzó el límite de seguridad del pipeline ({MAX_PASOS_DAG} pasos)."));
                    break;
                }
                entradas_nodo[i] = lanzar(i, &salidas, &nodes_ctx, &tablero, &mut js);
                control.marcar_activo(&plan.nodos[i].id, true);
            }
        }
    }

    let mut cancelada = false;
    while !js.is_empty() {
        if control.cancelada() {
            cancelada = true;
            break;
        }
        let siguiente = tokio::select! {
            r = js.join_next() => r,
            _ = control.aviso.notified() => continue,
        };
        let Some(r) = siguiente else { break };
        let (idx, res, intentos, dur, incierto) = match r {
            Ok(x) => x,
            Err(e) => {
                error = Some(format!("Tarea de nodo abortada: {e}"));
                break;
            }
        };
        let nodo = &plan.nodos[idx];
        control.marcar_activo(&nodo.id, false);
        if nodo.es_agentico() {
            roles.push(nodo.clave().to_owned());
        }
        let tiene_puerto_error = plan.salientes[idx].iter().any(|&k| plan.aristas[k].puerto == "error");
        let (salida, rama, ok, err_txt, logs) = match res {
            Ok(s) => {
                if let Some(h) = s.http {
                    http = Some(h);
                }
                if nodo.tipo == "verificar_proyecto" && s.rama != "aprobado" {
                    let motivo = if s.rama == "error" {
                        s.salida["diagnostico"].as_str().and_then(|texto| texto.lines().next())
                            .unwrap_or("La verificación no pudo completarse.").to_owned()
                    } else {
                        "La verificación del proyecto falló.".to_owned()
                    };
                    if !plan.salientes[idx].iter().any(|&k| plan.aristas[k].puerto == s.rama) {
                        error = Some(motivo.clone());
                    }
                    (s.salida, s.rama, false, Some(motivo), s.logs)
                } else {
                    (s.salida, s.rama, true, None, s.logs)
                }
            }
            Err(e) if tiene_puerto_error => (json!({ "ok": false, "error": e }), "error".to_owned(), false, Some(e), None),
            Err(e) => {
                entorno.evento("nodo_error", json!({ "nodoId": nodo.id, "rol": nodo.clave(), "error": e, "intentos": intentos }));
                pasos.push(PasoCorrida {
                    nodo_id: nodo.id.clone(),
                    rol: nodo.rol.clone(),
                    nombre: nodo.nombre.clone(),
                    tipo: nodo.tipo.clone(),
                    rama: "error".into(),
                    duracion_ms: dur,
                    ok: false,
                    intentos,
                    error: Some(e.clone()),
                    logs: None,
                    salida: None,
                    entrada: entradas_nodo[idx].clone(),
                });

                if intentos > 0 && !incierto {
                    if let Some(cb) = &opts.al_confirmar_paso {
                        cb.invocar(&nodo.id, Some(&pasos))?;
                    }
                }
                tablero.nodos[idx] = EstadoNodo::Hecho;
                error = Some(e);
                break;
            }
        };
        if !ok {
            entorno.evento("nodo_error", json!({ "nodoId": nodo.id, "rol": nodo.clave(), "error": err_txt, "intentos": intentos, "desviadoA": rama }));
        }
        let mut fin = json!({ "nodoId": nodo.id, "rol": nodo.clave(), "rama": rama, "duracionMs": dur, "ok": ok, "intentos": intentos });
        if nodo.tipo == "verificar_proyecto" && salida["revision"].is_string() {
            fin["verificacion"] = json!({ "revision": salida["revision"], "aviso": salida["aviso"] });
        }
        entorno.evento("nodo_fin", fin);
        pasos.push(PasoCorrida {
            nodo_id: nodo.id.clone(),
            rol: nodo.rol.clone(),
            nombre: nodo.nombre.clone(),
            tipo: nodo.tipo.clone(),
            rama: rama.clone(),
            duracion_ms: dur,
            ok,
            intentos,
            error: err_txt,
            logs,
            salida: Some(salida.clone()),
            entrada: entradas_nodo[idx].clone(),
        });
        if let Some(cb) = &opts.al_confirmar_paso {
            if !incierto {
                if let Err(e) = cb.invocar(&nodo.id, Some(&pasos)) {
                    error = Some(e);
                    break;
                }
            }
        }
        nodes_ctx.insert(nodo.clave().to_owned(), salida.clone());
        if nodo.clave() != nodo.id {
            nodes_ctx.insert(nodo.id.clone(), salida.clone());
        }
        salidas[idx] = Some(salida.clone());
        ultima_salida = salida;
        tablero.nodos[idx] = EstadoNodo::Hecho;
        let (listos, muertos) = tablero.resolver(idx, Some(&rama));
        for m in muertos {
            omitidos.push(plan.nodos[m].id.clone());
            entorno.evento("nodo_omitido", json!({ "nodoId": plan.nodos[m].id, "rol": plan.nodos[m].clave() }));
        }
        for l in listos {
            ejecutados += 1;
            if ejecutados > MAX_PASOS_DAG {
                error = Some(format!("Se alcanzó el límite de seguridad del pipeline ({MAX_PASOS_DAG} pasos)."));
                break;
            }
            entradas_nodo[l] = lanzar(l, &salidas, &nodes_ctx, &tablero, &mut js);
            control.marcar_activo(&plan.nodos[l].id, true);
        }
        if error.is_some() {
            break;
        }
    }
    if cancelada || error.is_some() {
        js.abort_all();
        while js.join_next().await.is_some() {}
    }
    if cancelada {
        error = Some("(ejecución interrumpida)".into());
    }
    let ok = error.is_none();
    let salida_final = ultima_salida;
    let (status, headers, cuerpo) = match http {
        Some((st, h, c)) if ok => (st, h, c),
        _ if ok => (
            200,
            HashMap::from([("Content-Type".to_owned(), "application/json; charset=utf-8".to_owned())]),
            match &salida_final {
                Value::String(s) => s.clone(),
                otro => otro.to_string(),
            },
        ),
        _ => (
            500,
            HashMap::from([("Content-Type".to_owned(), "application/json; charset=utf-8".to_owned())]),
            json!({ "ok": false, "error": error }).to_string(),
        ),
    };
    let duracion_ms = t0.elapsed().as_millis() as u64;
    entorno.evento("corrida_fin", json!({ "ok": ok, "error": error, "duracionMs": duracion_ms, "status": status, "cancelada": cancelada }));
    Ok(ResultadoCorrida {
        corrida_id,
        flujo_id: def.id.clone(),
        ok,
        error,
        status,
        headers,
        cuerpo,
        salida_final,
        pasos,
        omitidos,
        roles_consultados: roles,
        duracion_ms,
        sin_ventana: opts.sin_ventana,
        sin_bypass: modo.sin_bypass,
        modo_plan: modo.modo_plan,
        es_http: opts.es_http,
        cancelada,
        advertencias: plan.advertencias.clone(),
        entrada: entrada_norm,
        reanudada_de: opts.reanudada_de.clone(),
        pasos_reutilizados,
    })
}

fn sellar(auth: Option<&MotorAuth>, aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
    match auth {
        Some(a) => a.cifrar_scratch(aad, plano),
        None => super::auth::cifrar_scratch_si_protegido(aad, plano),
    }
}

fn abrir(auth: Option<&MotorAuth>, aad: &str, crudo: &[u8]) -> Result<Vec<u8>, String> {
    match auth {
        Some(a) => a.abrir_scratch(aad, crudo),
        None => super::auth::abrir_scratch_si_cifrado(aad, crudo),
    }
}

fn ruta_definiciones() -> PathBuf {
    sistema::soporte().join("flujos_registrados.json")
}

fn dir_corridas() -> Result<PathBuf, String> {
    let d = sistema::soporte().join("corridas_flujos");
    fs::create_dir_all(&d).map_err(|e| format!("No se pudo crear corridas_flujos/: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
    }
    Ok(d)
}

fn aad_corridas(flujo_id: &str) -> String {
    format!("flujos:corridas:{flujo_id}")
}

pub fn guardar_definiciones(defs: &[DefinicionFlujo], auth: Option<&MotorAuth>) -> Result<(), String> {
    let plano = serde_json::to_vec(defs).map_err(|e| e.to_string())?;
    let bytes = sellar(auth, AAD_DEFINICIONES, &plano)?;
    sistema::escribir_privado_0600(&ruta_definiciones(), &bytes)
}

pub fn leer_definiciones(auth: Option<&MotorAuth>) -> Result<Vec<DefinicionFlujo>, String> {
    let crudo = match fs::read(ruta_definiciones()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("No se pudo leer flujos_registrados.json: {e}")),
    };
    let plano = abrir(auth, AAD_DEFINICIONES, &crudo)?;
    serde_json::from_slice(&plano).map_err(|e| format!("flujos_registrados.json inválido: {e}"))
}

pub fn acotar_registro(v: &Value, max: usize) -> Value {
    let largo = serde_json::to_vec(v).map(|b| b.len()).unwrap_or(0);
    if largo <= max {
        return v.clone();
    }
    let mut r = Map::new();
    if let Value::Object(m) = v {
        for k in [
            "id", "corridaId", "flujoId", "ts", "origen", "metodo", "status", "duracionMs", "ok", "enCurso",
            "error", "sinVentana", "sinBypass", "esHttp", "cancelada", "interrumpida", "reanudadaDe", "pasosReutilizados", "enVuelo", "acuseReanudacion",
        ] {
            if let Some(x) = m.get(k) {
                let x = match x {
                    Value::String(s) if s.len() > 2048 => Value::String(format!("{}…(truncado)", &s[..s.char_indices().take_while(|(i, _)| *i < 2048).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0)])),
                    otro => otro.clone(),
                };
                r.insert(k.into(), x);
            }
        }
        if let Some(Value::Array(p)) = m.get("pasos") {
            let resumen: Vec<Value> = p
                .iter()
                .take(MAX_PASOS_DAG)
                .map(|x| json!({
                    "nodoId": x["nodoId"], "rol": x["rol"], "nombre": x["nombre"], "tipo": x["tipo"],
                    "rama": x["rama"], "duracionMs": x["duracionMs"], "ok": x["ok"], "intentos": x["intentos"],
                    "salidaTruncada": !x["salida"].is_null(),
                }))
                .collect();
            r.insert("pasos".into(), Value::Array(resumen));
        }
    }
    r.insert("truncado".into(), json!(true));
    r.insert("bytesOriginales".into(), json!(largo));
    r.insert("entrada".into(), json!(format!("[truncado: registro de {largo} bytes]")));
    r.insert("salida".into(), json!(format!("[truncado: registro de {largo} bytes]")));
    Value::Object(r)
}

const MAX_BYTES_REGISTRO: usize = 64 * 1024;

fn leer_corridas_archivo(auth: Option<&MotorAuth>, flujo_id: &str) -> Result<Vec<Value>, String> {
    let id = validar_id_flujo(flujo_id)?;
    let ruta = dir_corridas()?.join(format!("{id}.jsonl"));
    leer_corridas_en(&ruta, |crudo| abrir(auth, &aad_corridas(&id), crudo))
}

pub(super) fn leer_corridas_en(
    ruta: &std::path::Path,
    abrir: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
) -> Result<Vec<Value>, String> {
    let crudo = match fs::read(ruta) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("No se pudieron leer las corridas: {e}")),
    };
    let plano = zeroize::Zeroizing::new(abrir(&crudo)?);
    Ok(String::from_utf8_lossy(&plano).lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect())
}

fn guardar_corrida_archivo(auth: Option<&MotorAuth>, flujo_id: &str, registro: &Value) -> Result<(), String> {
    let id = validar_id_flujo(flujo_id)?;
    let lista = leer_corridas_archivo(auth, &id).unwrap_or_default();
    guardar_corrida_en(&dir_corridas()?.join(format!("{id}.jsonl")), lista, registro, |plano| sellar(auth, &aad_corridas(&id), plano))
}

pub(super) fn guardar_corrida_en(
    ruta: &std::path::Path,
    mut lista: Vec<Value>,
    registro: &Value,
    sellar: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let rid = registro["id"].as_str().unwrap_or("").to_owned();
    lista.retain(|x| x["id"].as_str() != Some(rid.as_str()));
    lista.push(acotar_registro(registro, MAX_BYTES_REGISTRO));
    if lista.len() > MAX_CORRIDAS_POR_FLUJO {
        let sobra = lista.len() - MAX_CORRIDAS_POR_FLUJO;
        lista.drain(..sobra);
    }
    let mut jsonl = zeroize::Zeroizing::new(String::new());
    for x in &lista {
        jsonl.push_str(&x.to_string());
        jsonl.push('\n');
    }
    let bytes = sellar(jsonl.as_bytes())?;
    sistema::escribir_privado_0600(ruta, &bytes)
}

pub fn registro_de(res: &ResultadoCorrida, ts: u64, en_curso: bool) -> Value {
    json!({
        "id": res.corrida_id,
        "corridaId": res.corrida_id,
        "flujoId": res.flujo_id,
        "ts": ts,
        "inicioMs": ts,
        "origen": if res.es_http { "webhook" } else { "pipeline" },
        "status": res.status,
        "duracionMs": res.duracion_ms,
        "ok": res.ok,
        "enCurso": en_curso,
        "error": res.error,
        "entrada": res.entrada,
        "salida": res.salida_final,
        "salidaFinal": res.salida_final,
        "pasos": res.pasos,
        "omitidos": res.omitidos,
        "sinVentana": res.sin_ventana,
        "sinBypass": res.sin_bypass,
        "modoPlan": res.modo_plan,
        "esHttp": res.es_http,
        "cancelada": res.cancelada,
        "reanudadaDe": res.reanudada_de,
        "pasosReutilizados": res.pasos_reutilizados,
    })
}

fn activas_global() -> &'static Mutex<HashSet<String>> {
    static A: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

pub fn corrida_activa(corrida_id: &str) -> bool {
    !corrida_id.is_empty() && activas_global().lock().unwrap_or_else(|e| e.into_inner()).contains(corrida_id)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TechoEncargo {
    #[serde(alias = "sin_bypass")]
    pub sin_bypass: bool,
    #[serde(alias = "forzar_modo_plan")]
    pub forzar_modo_plan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncargoPasante {
    #[serde(skip)]
    pub(super) sello: Option<[u8; 32]>,
    #[serde(skip)]
    pub(super) operacion: Option<[u8; 32]>,
    pub id: String,
    pub flujo_id: String,
    pub rol: String,
    pub mensaje: String,
    pub techo: TechoEncargo,
    pub estado: String,
    pub hallazgo: Option<Value>,
    pub error: Option<String>,
    pub encolado_ms: u64,
    pub inicio_ms: Option<u64>,
    pub fin_ms: Option<u64>,
}

#[derive(Default)]
struct ColaRol {
    generacion: Arc<()>,
    error_cola: Option<String>,
    pendientes: VecDeque<EncargoPasante>,
    en_curso: Option<EncargoPasante>,
    hechos: VecDeque<EncargoPasante>,
    worker_vivo: bool,
}

pub struct ColaPasantesFlujo {
    no_disponible: AtomicBool,
    registro: Mutex<Option<Arc<dyn RegistroPasantes>>>,
    colas: Mutex<HashMap<(String, String), ColaRol>>,
    version: watch::Sender<u64>,
}

impl Default for ColaPasantesFlujo {
    fn default() -> Self {
        Self { no_disponible: AtomicBool::new(false), registro: Mutex::new(None), colas: Mutex::new(HashMap::new()), version: watch::channel(0).0 }
    }
}

impl ColaPasantesFlujo {
    fn tocar(&self) {
        self.version.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn estado_rol(rol: &str, c: &ColaRol) -> Value {
        json!({
            "rol": rol,
            "pendientes": c.pendientes.len(),
            "enCurso": c.en_curso.as_ref().map(|e| json!({ "id": e.id, "mensaje": e.mensaje, "inicioMs": e.inicio_ms })),
            "hechos": c.hechos.len(),
            "ultimos": c.hechos.iter().rev().take(5).cloned().collect::<Vec<_>>(),
            "workerVivo": c.worker_vivo,
            "errorCola": c.error_cola,
            "inciertos": c.hechos.iter().filter(|e| e.estado == "incierto").map(|e| &e.id).collect::<Vec<_>>(),
        })
    }

    pub fn estado(&self, flujo_id: &str, rol: Option<&str>) -> Value {
        if self.no_disponible.load(Ordering::Acquire) {
            return json!({"ok":false,"error":"Cola de pasantes sin verificar. Conserva el diario antes de continuar."});
        }
        let g = self.colas.lock().unwrap_or_else(|e| e.into_inner());
        let mut roles: Vec<Value> = g
            .iter()
            .filter(|((f, r), _)| f == flujo_id && rol.is_none_or(|x| x == r))
            .map(|((_, r), c)| Self::estado_rol(r, c))
            .collect();
        roles.sort_by(|a, b| a["rol"].as_str().cmp(&b["rol"].as_str()));
        let pend: u64 = roles.iter().map(|r| r["pendientes"].as_u64().unwrap_or(0)).sum();
        let curso = roles.iter().filter(|r| !r["enCurso"].is_null()).count();
        json!({ "ok": true, "flujoId": flujo_id, "roles": roles, "totalPendientes": pend, "enCurso": curso })
    }

    fn evaluar(&self, flujo_id: &str, roles: Option<&[String]>) -> (bool, Vec<EncargoPasante>, u64, usize) {
        let g = self.colas.lock().unwrap_or_else(|e| e.into_inner());
        let mut listo = true;
        let mut hechos = Vec::new();
        let (mut pend, mut curso) = (0u64, 0usize);
        for ((f, r), c) in g.iter() {
            if f != flujo_id || roles.is_some_and(|rs| !rs.iter().any(|x| x == r)) {
                continue;
            }
            pend += c.pendientes.len() as u64;
            curso += usize::from(c.en_curso.is_some());
            if !c.pendientes.is_empty() || c.en_curso.is_some() {
                listo = false;
            }
            hechos.extend(c.hechos.iter().cloned());
        }
        hechos.sort_by_key(|e| e.fin_ms.unwrap_or(0));
        (listo, hechos, pend, curso)
    }
}

pub struct MotorDag {
    defs: Mutex<HashMap<String, DefinicionFlujo>>,
    activas: Mutex<HashMap<String, (String, Arc<ControlCorrida>)>>,
    operaciones_reanudacion: Mutex<HashMap<String, (String, Value)>>,
    corridas_reanudando: Mutex<HashMap<String, String>>,
    admision: Mutex<()>,
    persistencia: Mutex<()>,
    ejecutor: Mutex<Arc<dyn EjecutorAgentico>>,
    emisor: Mutex<EmisorEventos>,
    auth: Mutex<Option<Arc<MotorAuth>>>,
    pub cola: ColaPasantesFlujo,
}

impl Default for MotorDag {
    fn default() -> Self {
        Self {
            defs: Mutex::new(HashMap::new()),
            activas: Mutex::new(HashMap::new()),
            operaciones_reanudacion: Mutex::new(HashMap::new()),
            corridas_reanudando: Mutex::new(HashMap::new()),
            admision: Mutex::new(()),
            persistencia: Mutex::new(()),
            ejecutor: Mutex::new(Arc::new(EjecutorAgenticoAusente)),
            emisor: Mutex::new(EmisorEventos::nulo()),
            auth: Mutex::new(None),
            cola: ColaPasantesFlujo::default(),
        }
    }
}

impl MotorDag {
    pub fn fijar_ejecutor_agentico(&self, e: Arc<dyn EjecutorAgentico>) {
        *self.ejecutor.lock().unwrap_or_else(|e| e.into_inner()) = e;
    }

    pub fn fijar_emisor(&self, e: EmisorEventos) {
        *self.emisor.lock().unwrap_or_else(|e| e.into_inner()) = e;
    }

    pub fn fijar_auth(&self, a: Option<Arc<MotorAuth>>) {
        *self.auth.lock().unwrap_or_else(|e| e.into_inner()) = a;
    }

    fn auth_actual(&self) -> Option<Arc<MotorAuth>> {
        self.auth.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn ejecutor_actual(&self) -> Arc<dyn EjecutorAgentico> {
        self.ejecutor.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn emisor_actual(&self) -> EmisorEventos {
        self.emisor.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn sincronizar_definiciones(&self, flujos: Vec<Value>, auth: Option<&MotorAuth>) -> Result<Value, String> {
        let propio = self.auth_actual();
        self.sincronizar_definiciones_con(flujos, |defs| guardar_definiciones(defs, auth.or(propio.as_deref())))
    }

    pub(crate) fn sincronizar_definiciones_con(
        &self,
        flujos: Vec<Value>,
        guardar: impl FnOnce(&[DefinicionFlujo]) -> Result<(), String>,
    ) -> Result<Value, String> {
        let mut defs = Vec::new();
        let mut rechazados = Vec::new();
        for f in flujos {
            match serde_json::from_value::<DefinicionFlujo>(f) {
                Ok(d) if validar_id_flujo(&d.id).is_ok() => defs.push(d),
                Ok(d) => rechazados.push(json!({ "id": d.id, "motivo": "id inválido" })),
                Err(e) => rechazados.push(json!({ "motivo": e.to_string() })),
            }
        }
        let _g = self.persistencia.lock().unwrap_or_else(|e| e.into_inner());
        guardar(&defs)?;
        let total = defs.len();
        let pipelines = defs.iter().filter(|d| es_pipeline_dag(d)).count();
        *self.defs.lock().unwrap_or_else(|e| e.into_inner()) = defs.into_iter().map(|d| (d.id.clone(), d)).collect();
        Ok(json!({ "ok": true, "flujos": total, "pipelinesDag": pipelines, "rechazados": rechazados }))
    }

    pub fn cargar_definiciones(&self) -> Result<usize, String> {
        let a = self.auth_actual();
        let defs = leer_definiciones(a.as_deref())?;
        let n = defs.len();
        *self.defs.lock().unwrap_or_else(|e| e.into_inner()) = defs.into_iter().map(|d| (d.id.clone(), d)).collect();
        Ok(n)
    }

    pub fn definicion(&self, flujo_id: &str) -> Option<DefinicionFlujo> {
        self.defs.lock().unwrap_or_else(|e| e.into_inner()).get(flujo_id).cloned()
    }

    pub(super) fn asegurar_definicion_memoria(&self, def: DefinicionFlujo) {
        let mut g = self.defs.lock().unwrap_or_else(|e| e.into_inner());
        g.entry(def.id.clone()).or_insert(def);
    }

    pub fn por_slug(&self, slug: &str) -> Option<DefinicionFlujo> {
        let s = slug_simple(slug);
        self.defs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .find(|d| d.slug.as_deref().map(slug_simple).as_deref() == Some(s.as_str()) || slug_simple(&d.nombre) == s || d.id == slug)
            .cloned()
    }

    pub fn listar_definiciones(&self) -> Vec<Value> {
        let g = self.defs.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<Value> = g
            .values()
            .map(|d| json!({ "id": d.id, "nombre": d.nombre, "slug": d.slug, "nodos": d.nodos.len(), "pipelineDag": es_pipeline_dag(d) }))
            .collect();
        v.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        v
    }

    pub fn corridas_activas(&self) -> Vec<String> {
        let mut v: Vec<String> = self.activas.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        v.sort();
        v
    }

    pub fn corridas_en_curso(&self) -> Vec<Value> {
        self.activas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, (f, c))| json!({ "corridaId": id, "flujoId": f, "nodosActivos": c.nodos_activos() }))
            .collect()
    }

    pub fn cancelar_corrida(&self, corrida_id: &str) -> bool {
        self.cancelar_corrida_de(corrida_id, None)
    }

    pub(super) fn cancelar_corrida_de(&self, corrida_id: &str, chat: Option<&str>) -> bool {
        match self.activas.lock().unwrap_or_else(|e| e.into_inner()).get(corrida_id) {
            Some((_, c)) if chat.is_none() || c.chat_mcp.as_deref() == chat => {
                c.cancelar();
                true
            }
            _ => false,
        }
    }

    pub async fn ejecutar(self: &Arc<Self>, flujo_id: &str, entrada: Value, opts: OpcionesCorrida) -> Result<ResultadoCorrida, String> {
        let def = self.definicion(flujo_id).ok_or_else(|| format!("Flujo «{flujo_id}» no sincronizado con el núcleo."))?;
        self.ejecutar_definicion(def, entrada, opts).await
    }

    pub async fn ejecutar_definicion(self: &Arc<Self>, def: DefinicionFlujo, entrada: Value, opts: OpcionesCorrida) -> Result<ResultadoCorrida, String> {
        let (id, opts, control) = self.registrar_corrida(&def, opts, None);
        self.ejecutar_registrada(def, entrada, id, opts, control).await
    }

    pub(super) fn admitir_mcp(self: &Arc<Self>, def: DefinicionFlujo, entrada: Value, opts: OpcionesCorrida, chat: String) -> Value {
        let flujo = def.id.clone();
        let (id, opts, control) = self.registrar_corrida(&def, opts, Some(chat));
        let acuse = json!({"ok":true,"aceptada":true,"flujoId":flujo,"corridaId":id});
        let motor = self.clone();
        tokio::spawn(async move {
            let _ = motor.ejecutar_registrada(def, entrada, id, opts, control).await;
        });
        acuse
    }

    fn registrar_corrida(&self, def: &DefinicionFlujo, mut opts: OpcionesCorrida, chat: Option<String>)
        -> (String, OpcionesCorrida, Arc<ControlCorrida>)
    {
        let corrida_id = opts.corrida_id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| id_unico("run"));
        opts.corrida_id = Some(corrida_id.clone());
        let control = Arc::new(ControlCorrida { chat_mcp: chat, ..Default::default() });
        self.activas.lock().unwrap_or_else(|e| e.into_inner()).insert(corrida_id.clone(), (def.id.clone(), control.clone()));
        activas_global().lock().unwrap_or_else(|e| e.into_inner()).insert(corrida_id.clone());
        (corrida_id, opts, control)
    }

    fn registro_inicial(def: &DefinicionFlujo, entrada: &Value, corrida_id: &str, opts: &OpcionesCorrida, ts: u64) -> Value {
        json!({
            "id": corrida_id, "corridaId": corrida_id, "flujoId": def.id, "ts": ts, "enCurso": true, "ok": true,
            "origen": if opts.es_http { "webhook" } else { "pipeline" }, "sinVentana": opts.sin_ventana,
            "sinBypass": opts.modo_seguridad().sin_bypass, "esHttp": opts.es_http,
            "entrada": normalizar_entrada(def, entrada.clone(), opts.es_http),
            "reanudadaDe": opts.reanudada_de, "pasos": opts.pasos_confirmados, "enVuelo": [],
            "acuseReanudacion": opts.acuse_reanudacion,
        })
    }

    fn retirar_corrida(&self, id: &str) {
        self.activas.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        activas_global().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        self.corridas_reanudando.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, cid| cid != id);
    }

    async fn ejecutar_registrada(self: &Arc<Self>, def: DefinicionFlujo, entrada: Value, corrida_id: String,
        mut opts: OpcionesCorrida, control: Arc<ControlCorrida>,
    ) -> Result<ResultadoCorrida, String> {
        let ts = ahora_ms();
        let auth = self.auth_actual();
        let inicial = Self::registro_inicial(&def, &entrada, &corrida_id, &opts, ts);
        let estado = Arc::new(Mutex::new(inicial.clone()));
        if validar_id_flujo(&def.id).is_ok() {
            if opts.acuse_reanudacion.is_none() {
                let _g = self.persistencia.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(e) = guardar_corrida_archivo(auth.as_deref(), &def.id, &inicial) {
                    self.retirar_corrida(&corrida_id);
                    return Err(e);
                }
            }
            let cb_previo = opts.al_confirmar_paso.take();
            let motor_cp = self.clone();
            let flujo_cp = def.id.clone();
            let base_cp = estado.clone();
            opts.al_confirmar_paso = Some(CallbackPasoCorrida::nuevo(move |nodo, pasos| {
                if let Some(cb) = &cb_previo { cb.invocar(nodo, pasos)?; }
                let auth_cp = motor_cp.auth_actual();
                let mut actual = base_cp.lock().unwrap_or_else(|e| e.into_inner());
                actualizar_paso(&mut actual, nodo, pasos, |snap| {
                    let _g = motor_cp.persistencia.lock().unwrap_or_else(|e| e.into_inner());
                    guardar_corrida_archivo(auth_cp.as_deref(), &flujo_cp, &snap)
                })
            }));
        }
        let res = ejecutar_dag(&def, entrada, &opts, self.ejecutor_actual(), self.emisor_actual(), control).await;
        let ultimo = estado.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut registro = match &res {
            Ok(r) => registro_de(r, ts, false),
            Err(e) => {
                let mut x = ultimo.clone();
                x["enCurso"] = json!(false);
                x["ok"] = json!(false);
                x["error"] = json!(e);
                x
            }
        };
        registro["enVuelo"] = ultimo["enVuelo"].clone();
        registro["acuseReanudacion"] = ultimo["acuseReanudacion"].clone();
        self.retirar_corrida(&corrida_id);
        if validar_id_flujo(&def.id).is_ok() {
            let _g = self.persistencia.lock().unwrap_or_else(|e| e.into_inner());
            guardar_corrida_archivo(auth.as_deref(), &def.id, &registro)?;
            if opts.sin_ventana {
                let _ = super::flujos_v2::anexar_log_flujo_con_auth(&def.id, &registro, auth.as_deref());
            }
        }
        res
    }

    pub fn reanudar_corrida(
        self: &Arc<Self>,
        flujo_id: &str,
        corrida_origen_id: &str,
        operacion_id: Option<&Value>,
        entrada_override: Option<Value>,
        mut opts: OpcionesCorrida,
        chat: Option<String>,
    ) -> Result<Value, String> {
        let flujo_id = flujo_id.trim();
        let corrida_origen_id = corrida_origen_id.trim();
        if flujo_id.is_empty() || corrida_origen_id.is_empty() {
            return Err("Faltan flujo_id y corrida_id para reanudar.".into());
        }
        let _admision = self.admision.lock().unwrap_or_else(|e| e.into_inner());
        let op_id = validar_operacion_id_opcional(operacion_id)?;
        let huella = format!("{flujo_id}|{corrida_origen_id}");
        if let Some(op) = op_id.as_deref() {
            let g = self.operaciones_reanudacion.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((h_prev, recibo_prev)) = g.get(op) {
                if h_prev != &huella {
                    return Err("CONFLICTO_ID: operacion_id ya fue registrado con otra intención de reanudación.".into());
                }
                let mut idem = recibo_prev.clone();
                idem["idempotente"] = json!(true);
                return Ok(idem);
            }
        }
        if corrida_activa(corrida_origen_id)
            || self.activas.lock().unwrap_or_else(|e| e.into_inner()).contains_key(corrida_origen_id)
        {
            return Err(format!("CORRIDA_AUN_EN_CURSO: la corrida «{corrida_origen_id}» sigue en ejecución."));
        }
        {
            let mut reanudando = self.corridas_reanudando.lock().unwrap_or_else(|e| e.into_inner());
            reanudando.retain(|_, cid| corrida_activa(cid));
            if reanudando.contains_key(corrida_origen_id) {
                return Err(format!(
                    "REANUDACION_YA_EN_CURSO: ya existe una reanudación en vuelo para «{corrida_origen_id}»."
                ));
            }
        }
        let def = self
            .definicion(flujo_id)
            .or_else(|| self.por_slug(flujo_id))
            .ok_or_else(|| format!("Flujo «{flujo_id}» no sincronizado con el núcleo."))?;
        let anteriores = leer_corridas_archivo(self.auth_actual().as_deref(), &def.id)?;
        if let Some(acuse) = acuse_guardado(&anteriores, corrida_origen_id, op_id.as_deref())? {
            return Ok(acuse);
        }
        let estado_origen = self.corridas_listar(&def.id, Some(corrida_origen_id), None)?;
        let origen = &estado_origen["corrida"];
        if estado_origen["activa"].as_bool() == Some(true) || origen["enCurso"].as_bool() == Some(true) {
            return Err(format!("CORRIDA_AUN_EN_CURSO: la corrida «{corrida_origen_id}» sigue en ejecución."));
        }
        let cancelada = origen["cancelada"].as_bool() == Some(true);
        let interrumpida = origen["interrumpida"].as_bool() == Some(true);
        if origen["ok"].as_bool() == Some(true) && !cancelada && !interrumpida {
            return Err(format!("CORRIDA_YA_COMPLETADA: la corrida «{corrida_origen_id}» ya terminó con éxito."));
        }
        let pasos_confirmados = extraer_pasos_confirmados_reanudacion(&def, origen)?;
        let pasos_reutilizados: Vec<String> = pasos_confirmados.iter().map(|p| p.nodo_id.clone()).collect();
        let entrada = entrada_override
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| origen.get("entrada").cloned().unwrap_or(Value::Null));
        opts.pasos_confirmados = pasos_confirmados;
        opts.reanudada_de = Some(corrida_origen_id.to_owned());

        let (nueva_id, mut opts_reg, control) = self.registrar_corrida(&def, opts, chat);
        {
            let mut reanudando = self.corridas_reanudando.lock().unwrap_or_else(|e| e.into_inner());
            if reanudando.contains_key(corrida_origen_id) {
                self.activas.lock().unwrap_or_else(|e| e.into_inner()).remove(&nueva_id);
                activas_global().lock().unwrap_or_else(|e| e.into_inner()).remove(&nueva_id);
                return Err(format!(
                    "REANUDACION_YA_EN_CURSO: ya existe una reanudación en vuelo para «{corrida_origen_id}»."
                ));
            }
            reanudando.insert(corrida_origen_id.to_owned(), nueva_id.clone());
        }
        let acuse = json!({
            "ok": true,
            "aceptada": true,
            "idempotente": false,
            "flujoId": def.id,
            "corridaId": nueva_id,
            "reanudadaDe": corrida_origen_id,
            "pasosReutilizados": pasos_reutilizados,
            "operacionId": op_id,
        });
        opts_reg.acuse_reanudacion = Some(acuse.clone());
        let inicial = Self::registro_inicial(&def, &entrada, &nueva_id, &opts_reg, ahora_ms());
        {
            let _g = self.persistencia.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = guardar_corrida_archivo(self.auth_actual().as_deref(), &def.id, &inicial) {
                self.retirar_corrida(&nueva_id);
                return Err(e);
            }
        }
        if let Some(op) = op_id {
            self.operaciones_reanudacion
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op, (huella, acuse.clone()));
        }
        let motor = self.clone();
        tokio::spawn(async move {
            let _ = motor.ejecutar_registrada(def, entrada, nueva_id, opts_reg, control).await;
        });
        Ok(acuse)
    }

    pub fn corridas_listar(&self, flujo_id: &str, corrida_id: Option<&str>, limite: Option<usize>) -> Result<Value, String> {
        let auth = self.auth_actual();
        let lista = {
            let _g = self.persistencia.lock().unwrap_or_else(|e| e.into_inner());
            leer_corridas_archivo(auth.as_deref(), flujo_id)?
        };
        if let Some(cid) = corrida_id.filter(|s| !s.is_empty()) {
            let viva = corrida_activa(cid);
            let c = lista
                .into_iter()
                .find(|x| x["id"].as_str() == Some(cid))
                .map(|x| normalizar_corrida_persistida(x, viva))
                .ok_or_else(|| format!("Corrida «{cid}» no encontrada."))?;
            return Ok(json!({ "ok": true, "flujoId": flujo_id, "corrida": c, "activa": viva }));
        }
        let lim = limite.unwrap_or(20).clamp(1, MAX_CORRIDAS_POR_FLUJO);
        let corridas: Vec<Value> = lista
            .into_iter()
            .rev()
            .take(lim)
            .map(|x| {
                let viva = x["id"].as_str().is_some_and(corrida_activa);
                normalizar_corrida_persistida(x, viva)
            })
            .collect();
        let activas: Vec<String> = self
            .activas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, (f, _))| f == flujo_id)
            .map(|(id, _)| id.clone())
            .collect();
        Ok(json!({ "ok": true, "flujoId": flujo_id, "corridas": corridas, "activas": activas }))
    }

    fn nodo_para_rol(&self, flujo_id: &str, rol: &str) -> NodoDag {
        self.definicion(flujo_id)
            .and_then(|d| d.nodos.into_iter().find(|n| n.rol == rol || n.id == rol).map(|n| n.con_base(&d.cwd)))
            .unwrap_or_else(|| NodoDag { id: rol.to_owned(), tipo: "pasante".into(), rol: rol.to_owned(), nombre: rol.to_owned(), ..Default::default() })
    }

    fn emitir_cola(&self, flujo_id: &str, rol: &str, encargo_id: &str, estado: &str) {
        let resumen = self.cola.estado(flujo_id, Some(rol));
        let r = &resumen["roles"][0];
        self.emisor_actual().emitir_valor(
            EVENTO_COLA,
            json!({
                "flujoId": flujo_id, "rol": rol, "encargoId": encargo_id, "estado": estado,
                "pendientes": r["pendientes"], "enCurso": !r["enCurso"].is_null(), "ts": ahora_ms(),
            }),
        );
    }

    pub fn encolar_pasante(self: &Arc<Self>, flujo_id: &str, rol: &str, mensaje: &str, techo: TechoEncargo) -> Result<Value, String> {
        self.encolar_con_origen(flujo_id, rol, mensaje, techo, false, None)
    }

    pub(super) fn encolar_con_origen(self: &Arc<Self>, flujo_id: &str, rol: &str, mensaje: &str, techo: TechoEncargo,
        duradero: bool, operacion: Option<[u8;32]>) -> Result<Value, String> {
        let (flujo_id, rol) = (flujo_id.trim().to_owned(), rol.trim().to_owned());
        if flujo_id.is_empty() || rol.is_empty() {
            return Err("Faltan flujo_id y rol del pasante.".into());
        }
        if mensaje.trim().is_empty() {
            return Err("El encargo del pasante está vacío.".into());
        }
        self.admitir_encargo(EncargoPasante {
            id: id_unico("enc"), flujo_id, rol, mensaje: mensaje.to_owned(), techo,
            estado: "pendiente".into(), hallazgo: None, error: None,
            encolado_ms: ahora_ms(), inicio_ms: None, fin_ms: None, sello: None, operacion,
        }, duradero)
    }

    async fn worker_rol(self: Arc<Self>, flujo_id: String, rol: String, generacion: Arc<()>) {
        let clave = (flujo_id.clone(), rol.clone());
        loop {
            let Some((encargo, nodo, cwd)) = self.reservar_encargo(&clave, &generacion) else {
                self.cola.tocar();
                return;
            };
            self.cola.tocar();
            self.emitir_cola(&flujo_id, &rol, &encargo.id, "en_curso");
            let peticion = PeticionAgentica {
                flujo_id: flujo_id.clone(),
                corrida_id: None,
                encargo_id: Some(encargo.id.clone()),
                nodo,
                prompt: neutralizar_slash(&encargo.mensaje),
                contexto: json!({ "flujoId": flujo_id, "rol": rol, "encargoId": encargo.id, "cwd": cwd }),

                modo: ModoSeguridad { sin_bypass: encargo.techo.sin_bypass, modo_plan: encargo.techo.forzar_modo_plan },
                origen: "pasante".into(),
            };
            let ejecutor = self.ejecutor_actual();
            let r = ejecutor.ejecutar(peticion).await.and_then(extraer_salida_agente);
            let mut hecho = encargo;
            hecho.fin_ms = Some(ahora_ms());
            match r {
                Ok(v) => {
                    hecho.estado = "hecho".into();
                    hecho.hallazgo = Some(v);
                }
                Err(e) => {
                    hecho.estado = "error".into();
                    hecho.error = Some(e);
                }
            }
            let id = hecho.id.clone();
            let Some(estado) = self.finalizar_encargo(&clave, hecho) else { return; };
            self.cola.tocar();
            self.emitir_cola(&flujo_id, &rol, &id, &estado);
        }
    }

    pub fn estado_cola(&self, flujo_id: &str, rol: Option<&str>) -> Value {
        self.cola.estado(flujo_id, rol)
    }

    pub async fn esperar_pasantes(&self, flujo_id: &str, roles: Option<Vec<String>>, timeout_ms: u64) -> Result<Value, String> {
        let mut rx = self.cola.version.subscribe();
        let limite = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.clamp(1, 24 * 3_600_000));
        loop {
            rx.borrow_and_update();
            if self.cola.no_disponible.load(Ordering::Acquire) {
                return Err("Cola de pasantes sin verificar".into());
            }
            let (listo, hechos, pend, curso) = self.cola.evaluar(flujo_id, roles.as_deref());
            if listo {
                return Ok(json!({ "ok": true, "completo": true, "timeout": false, "flujoId": flujo_id, "hallazgos": hechos }));
            }
            if tokio::time::Instant::now() >= limite {
                return Ok(json!({
                    "ok": false, "completo": false, "timeout": true, "flujoId": flujo_id,
                    "pendientes": pend, "enCurso": curso, "hallazgos": hechos,
                }));
            }

            tokio::select! {
                r = rx.changed() => {
                    if r.is_err() {
                        return Err("La cola de pasantes se cerró".into());
                    }
                }
                _ = tokio::time::sleep_until(limite) => {}
            }
        }
    }

    pub fn resumen(&self) -> Value {
        let colas: Vec<Value> = {
            let g = self.cola.colas.lock().unwrap_or_else(|e| e.into_inner());
            g.iter()
                .filter(|(_, c)| !c.pendientes.is_empty() || c.en_curso.is_some())
                .map(|((f, r), c)| json!({ "flujoId": f, "rol": r, "pendientes": c.pendientes.len(), "enCurso": c.en_curso.is_some() }))
                .collect()
        };
        json!({ "flujosEnCurso": self.corridas_en_curso(), "colasPasantes": colas })
    }
}
