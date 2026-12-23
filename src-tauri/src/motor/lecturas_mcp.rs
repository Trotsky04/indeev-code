//! Lecturas locales expuestas por MCP.

use super::{auth, chats, daemon::MetaHilo, extras, nuevos, sistema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) const ACCIONES: [&str; 5] = [
    "skills_listar",
    "chats_buscar",
    "proveedores_estado",
    "mcp_servidores_listar",
    "teams_consultar",
];

pub(super) fn autorizar<'a>(
    accion: &str,
    actor: Option<&'a MetaHilo>,
    via_sala: bool,
) -> Result<&'a MetaHilo, String> {
    let actor =
        actor.ok_or_else(|| format!("[Seguridad] «{accion}» exige un chat identificado."))?;
    if via_sala || actor.es_sala {
        return Err(format!(
            "[Seguridad] Un chat de Sala Compartida no puede ejecutar «{accion}»."
        ));
    }
    if actor.forzar_sin_bypass_http || actor.webhook_restringido {
        return Err(format!(
            "[Seguridad] «{accion}» no está disponible para ejecuciones por webhook."
        ));
    }
    Ok(actor)
}

fn texto(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn no_vacio(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn limite(datos: &Value, max: usize) -> usize {
    let max = max as f64;
    datos["limite"]
        .as_f64()
        .filter(|n| n.fract() == 0.0)
        .unwrap_or(max)
        .clamp(1.0, max) as usize
}

pub(super) async fn leer(
    accion: &str,
    datos: &Value,
    actor: &MetaHilo,
    base: PathBuf,
) -> Result<Value, String> {
    if accion == "teams_consultar" {
        let actor = actor.clone();
        let datos = datos.clone();
        return tokio::task::spawn_blocking(move || {
            let prefs = sistema::cargar_datos_disco_en(&base).ok_or("Preferencias no disponibles")?;
            extras::teams::consultar(&prefs, &actor, &datos)
        }).await.map_err(|_| "Falló la consulta de Teams".to_owned())?;
    }
    let cwd = no_vacio(texto(&datos["cwd"]))
        .or_else(|| no_vacio(&actor.cwd))
        .map(str::to_owned);
    let en_flujo = actor.es_nodo_flujo || !actor.flujo_id.is_empty();
    let accion = accion.to_owned();
    let datos = datos.clone();
    tokio::task::spawn_blocking(move || match accion.as_str() {
        "skills_listar" => skills(extras::listar_skills(cwd.as_deref()), &datos),
        "proveedores_estado" => {
            let prefs = sistema::cargar_datos_disco_en(&base);
            let estado = extras::proveedores();
            let cuenta = nuevos::leer_cache_estado_en(&base);
            Ok(proveedores(
                &datos,
                &estado,
                prefs.as_ref(),
                &cuenta["cuentaGemini"],
            ))
        }
        "mcp_servidores_listar" => {
            let prefs = sistema::cargar_datos_disco_en(&base).unwrap_or_default();
            Ok(servidores(&prefs, cwd.as_deref(), en_flujo))
        }
        _ => Err("Lectura de sección desconocida".into()),
    })
    .await
    .map_err(|_| "Falló la lectura de sección".to_owned())?
}

#[derive(Serialize)]
struct SkillGrupo {
    nombre: String,
    tipo: String,
    descripcion: String,
    ambito: String,
    proveedores: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    copias: Vec<Value>,
}

fn skills(todas: Vec<extras::Skill>, datos: &Value) -> Result<Value, String> {
    let ambito = no_vacio(texto(&datos["ambito"]));
    let nombre = texto(&datos["nombre"]).trim().to_lowercase();
    let mut grupos = Vec::<SkillGrupo>::new();
    let mut posiciones = HashMap::new();
    for s in todas
        .into_iter()
        .filter(|s| ambito.is_none_or(|a| a == s.ambito))
    {
        if !nombre.is_empty() && s.nombre.to_lowercase() != nombre {
            continue;
        }
        let posicion = *posiciones
            .entry((s.tipo.clone(), s.nombre.clone()))
            .or_insert_with(|| {
                let i = grupos.len();
                grupos.push(SkillGrupo {
                    nombre: s.nombre,
                    tipo: s.tipo,
                    descripcion: s.descripcion,
                    ambito: s.ambito.clone(),
                    proveedores: Vec::new(),
                    copias: Vec::new(),
                });
                i
            });
        let grupo = &mut grupos[posicion];
        if !grupo.proveedores.contains(&s.proveedor) {
            grupo.proveedores.push(s.proveedor.clone());
        }
        if !nombre.is_empty() {
            grupo.copias.push(
                json!({"proveedor":s.proveedor,"ambito":s.ambito,"ruta":s.ruta,
                "origen":s.origen.as_deref().and_then(no_vacio)}),
            );
        }
    }
    if !nombre.is_empty() {
        if grupos.is_empty() {
            return Err(format!(
                "No hay ninguna skill llamada «{}».",
                texto(&datos["nombre"])
            ));
        }
        return Ok(json!({"skills":grupos}));
    }
    let total = grupos.len();
    grupos.truncate(limite(datos, 200));
    Ok(json!({"total":total,"skills":grupos}))
}

fn proveedores(
    datos: &Value,
    estado: &Value,
    prefs: Option<&sistema::Datos>,
    cuenta_gemini: &Value,
) -> Value {
    let solo = no_vacio(texto(&datos["proveedor"]));
    let mut proveedores = Map::new();
    for (id, preferencia) in [
        ("claude", "provClaude"),
        ("codex", "provCodex"),
        ("gemini", "provGemini"),
    ] {
        let e = &estado[id];
        if solo.is_some_and(|p| p != id) || e.get("instalado").is_none() {
            continue;
        }
        let instalado = e["instalado"] == true;
        let habilitado = prefs.and_then(|p| {
            if p.otros.get(preferencia) == Some(&Value::Bool(false)) {
                Some(false)
            } else if id == "gemini" && (instalado || cuenta_gemini["harness"] == "antigravity") {
                cuenta_gemini
                    .as_object()
                    .map(|_| no_vacio(texto(&cuenta_gemini["tipo"])).is_some())
            } else {
                Some(instalado)
            }
        });
        proveedores.insert(id.into(), json!({
            "instalado": instalado, "autenticado": e["autenticado"] == true,
            "version": no_vacio(texto(&e["version"])),
            "habilitado": habilitado,
            "predeterminado": prefs.map(|p| p.otros.get("proveedor").map_or(id == "claude", |v| v == id)),
        }));
    }
    json!({"proveedores":proveedores})
}

fn dentro(cwd: &str, proyecto: &str) -> bool {
    cwd == proyecto
        || cwd
            .strip_prefix(proyecto)
            .is_some_and(|s| s.starts_with('/'))
}

fn servidores(prefs: &sistema::Datos, cwd: Option<&str>, en_flujo: bool) -> Value {
    let raiz = cwd.map(sistema::raiz_proyecto);
    let servidores: Vec<_> = prefs.otros.get("integraciones").and_then(|i| i["mcp"].as_array())
        .into_iter().flatten().filter_map(|m| {
            let nombre = m["nombre"].as_str()?;
            let proyectos: Vec<_> = m["proyectos"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let acotado = m["alcance"] == "proyectos" || (m["alcance"] != "global" && !proyectos.is_empty());
            let se_monta = cwd.map(|cwd| {
                let aplica = !acotado || proyectos.iter().any(|p| {
                    !p.is_empty() && (raiz.as_deref() == Some(*p) || dentro(cwd, p))
                });
                let pesado = m["spec"]["nativo"] == "teams" || ["blenderwright", "whatsapp", "chrome-devtools", "playwright"]
                    .iter().any(|p| nombre.eq_ignore_ascii_case(p));
                m["enChats"] == true && !m["spec"].is_null() && !nombre.is_empty() && aplica
                    && !(en_flujo && m["enFlujos"] != true && pesado)
            });
            Some(json!({
                "nombre": nombre,
                "transporte": if no_vacio(texto(&m["spec"]["url"])).is_some() { "http" } else { "stdio" },
                "enChats": m["enChats"] != false,
                "alcance": if acotado { "proyectos" } else { "global" },
                "proyectos": if acotado { proyectos } else { vec![] },
                "seMontaAqui": se_monta,
            }))
        }).collect();
    json!({"cwd":cwd,"servidores":servidores})
}

pub(super) struct FuentesChats {
    pub base: PathBuf,
    pub boveda: chats::FuenteDek,
    pub indice: Arc<chats::Indice>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FlujoGuardado {
    nombre: Option<String>,
    nodos: Option<Vec<NodoGuardado>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodoGuardado {
    sesion_interna: Option<SesionInterna>,
    conv_interna: Option<String>,
}

#[derive(Deserialize)]
struct SesionInterna {
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PreferenciasChats {
    sesiones_flujo_ocultas: Vec<String>,
    flujos: Option<Vec<FlujoGuardado>>,
    ocultar_temporales: bool,
    prov_codex: bool,
}

impl Default for PreferenciasChats {
    fn default() -> Self {
        Self {
            sesiones_flujo_ocultas: Vec::new(),
            flujos: None,
            ocultar_temporales: true,
            prov_codex: true,
        }
    }
}

const ERROR_PREFS: &str =
    "No se pudieron leer las preferencias de visibilidad de chats (datos.json).";

fn leer_preferencias_chats(base: &Path) -> Result<Option<PreferenciasChats>, String> {
    let mut archivo = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(base.join("datos.json"))
    {
        Ok(archivo) => archivo,
        Err(e) if e.kind() == ErrorKind::NotFound && perfil_nuevo(base).unwrap_or(false) => {
            return Ok(None);
        }
        Err(_) => return Err(ERROR_PREFS.into()),
    };
    if !archivo.metadata().map_err(|_| ERROR_PREFS)?.is_file() {
        return Err(ERROR_PREFS.into());
    }
    let mut texto = String::new();
    archivo.read_to_string(&mut texto).map_err(|_| ERROR_PREFS)?;
    if !texto.trim_start().starts_with('{') {
        return Err(ERROR_PREFS.into());
    }

    serde_json::from_str::<sistema::Datos>(&texto).map_err(|_| ERROR_PREFS)?;
    serde_json::from_str(&texto)
        .map(Some)
        .map_err(|_| ERROR_PREFS.into())
}

fn perfil_nuevo(base: &Path) -> std::io::Result<bool> {
    if !fs::symlink_metadata(base)?.is_dir() {
        return Ok(false);
    }

    let mut memoria = None;
    let mut telemetria = None;
    for entrada in fs::read_dir(base)? {
        let entrada = entrada?;
        let tipo = entrada.file_type()?;
        let nombre = entrada.file_name();
        let admitida = match nombre.to_str() {
            Some("run") if tipo.is_dir() => run_sin_historial(&entrada.path())?,
            Some("diarios") if tipo.is_dir() => fs::read_dir(entrada.path())?.next().is_none(),
            Some("logs") => tipo.is_dir(),
            Some("datos.lock") => tipo.is_file() && entrada.metadata()?.len() == 0,
            Some("memoria.db") if tipo.is_file() => {
                memoria = Some(entrada.path());
                true
            }
            Some("memoria.db-shm" | "memoria.db-wal") => {
                tipo.is_file() && fs::symlink_metadata(base.join("memoria.db"))?.is_file()
            }
            Some("telemetria.db") if tipo.is_file() => {
                telemetria = Some(entrada.path());
                true
            }
            Some("telemetria.db-shm" | "telemetria.db-wal") => {
                tipo.is_file() && fs::symlink_metadata(base.join("telemetria.db"))?.is_file()
            }
            Some("boveda_meta.json" | "identidad_auth.json" | "control.json"
                | "telemetria-proyecto.sal") => tipo.is_file(),
            _ => false,
        };
        if !admitida {
            return Ok(false);
        }
    }
    let memoria_vacia = memoria.is_none_or(|ruta| {
        base_sql_sin_historial(&ruta, "SELECT NOT EXISTS(SELECT 1 FROM memorias)").unwrap_or(false)
    });
    Ok(memoria_vacia && telemetria.is_none_or(|ruta| telemetria_sin_historial(&ruta).unwrap_or(false)))
}

fn telemetria_sin_historial(ruta: &Path) -> rusqlite::Result<bool> {
    base_sql_sin_historial(
        ruta,
        "SELECT NOT (
            EXISTS(SELECT 1 FROM turnos_metricas)
            OR EXISTS(SELECT 1 FROM compactacion_eventos)
            OR EXISTS(SELECT 1 FROM repomap_eventos)
            OR EXISTS(SELECT 1 FROM memoria_eventos)
            OR EXISTS(SELECT 1 FROM anomalias_harness)
            OR EXISTS(SELECT 1 FROM medicion_turno)
            OR EXISTS(SELECT 1 FROM llamadas_modelo)
            OR EXISTS(SELECT 1 FROM sqlite_sequence WHERE name <> 'audit_seguridad')
        )",
    )
}

fn run_sin_historial(run: &Path) -> std::io::Result<bool> {
    let mut diarios = Vec::new();
    for entrada in fs::read_dir(run)? {
        let entrada = entrada?;
        let tipo = entrada.file_type()?;
        let nombre = entrada.file_name();
        let admitida = match nombre.to_str() {
            Some("daemon.sock") => tipo.is_socket(),
            Some(nombre) if tipo.is_socket() => nombre
                .strip_prefix("sg.")
                .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|c| c.is_ascii_digit())),
            Some("daemon.lock" | "daemon.pid" | "gui.token" | "gestor.json"
                | "hilos-identidad.v1") => tipo.is_file(),
            Some("diario.sal") => {
                tipo.is_file() && fs::symlink_metadata(run.join("diario.v1.db"))?.is_file()
            }
            Some("salida-app.sal") => {
                tipo.is_file() && fs::symlink_metadata(run.join("salida-app.v1.db"))?.is_file()
            }
            Some("diario.v1.db" | "salida-app.v1.db") if tipo.is_file() => {
                diarios.push(entrada.path());
                true
            }
            Some("diario.v1.db-wal" | "diario.v1.db-shm"
                | "salida-app.v1.db-wal" | "salida-app.v1.db-shm") => {
                let db = nombre.to_string_lossy();
                tipo.is_file() && fs::symlink_metadata(run.join(&db[..db.len() - 4]))?.is_file()
            }
            _ => false,
        };
        if !admitida {
            return Ok(false);
        }
    }
    Ok(diarios.iter().all(|ruta| diario_sin_historial(ruta).unwrap_or(false)))
}

fn diario_sin_historial(ruta: &Path) -> rusqlite::Result<bool> {
    base_sql_sin_historial(
        ruta,
        "SELECT NOT (
            EXISTS(SELECT 1 FROM tareas) OR EXISTS(SELECT 1 FROM registros)
            OR EXISTS(SELECT 1 FROM vistos) OR EXISTS(SELECT 1 FROM ordenes)
            OR EXISTS(SELECT 1 FROM incorporadas) OR EXISTS(SELECT 1 FROM confirmadas)
            OR EXISTS(SELECT 1 FROM pausas) OR EXISTS(SELECT 1 FROM pausas_detener)
            OR EXISTS(SELECT 1 FROM retenciones_legadas) OR EXISTS(SELECT 1 FROM salida)
            OR EXISTS(SELECT 1 FROM traspasos
                WHERE numero IS NOT 1 OR direccion IS NOT 'al_diario' OR ids IS NOT '[]')
        ) AND COALESCE((SELECT valor FROM meta WHERE clave='epoca')='1', 0)
          AND COALESCE((SELECT valor FROM meta WHERE clave='seq')='0', 0)",
    )
}

fn base_sql_sin_historial(ruta: &Path, consulta: &str) -> rusqlite::Result<bool> {
    use rusqlite::{Connection, OpenFlags};
    let mut db = Connection::open_with_flags(ruta, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(25))?;
    let lectura = db.transaction()?;
    let vacio: bool = lectura.query_row(consulta, [], |fila| fila.get(0))?;
    if !vacio {
        return Ok(false);
    }
    let integridad: String = lectura.query_row("PRAGMA quick_check(1)", [], |fila| fila.get(0))?;
    Ok(integridad == "ok")
}

impl FuentesChats {
    pub async fn buscar(
        self,
        datos: Value,
        listar_codex: impl Future<Output = Result<Vec<Value>, String>>,
        leer_hilos: impl FnOnce() -> Vec<MetaHilo>,
    ) -> Result<Value, String> {
        let Self { base, boveda, indice } = self;
        let local = tokio::task::spawn_blocking(move || {
            let Some(prefs) = leer_preferencias_chats(&base)? else {
                return Ok::<_, String>(None);
            };
            let convs = leer_conversaciones_con(&base, |nombre, sobre| {
                boveda.con_dek(|dek| auth::MotorAuth::abrir_sobre_json(dek, nombre, sobre))
                    .ok_or("La bóveda no habilitó el almacén de conversaciones")?
            })?;
            if let Some(convs) = &convs {
                validar_conversaciones(convs)?;
            }
            let claude: Vec<_> = indice
                .listar_con_dek(&base, &boveda)
                .into_iter()
                .map(|c| serde_json::to_value(c).expect("Chat serializable"))
                .collect();
            Ok(Some((prefs, convs.unwrap_or(Value::Null), claude)))
        })
        .await
        .map_err(|_| "Falló el índice de chats".to_owned())??;
        let Some((prefs, convs, mut nativos)) = local else {
            if leer_hilos().iter().any(|h| !h.session_id.is_empty()) {
                return Err(ERROR_PREFS.into());
            }
            return Ok(json!({"total":0,"chats":[]}));
        };
        if prefs.prov_codex && sistema::ruta_bin("codex").is_some() {
            if let Ok(lista) = listar_codex.await {
                nativos.extend(lista);
            }
        }
        let hilos = leer_hilos();
        Ok(buscar_chats(&datos, &prefs, &convs, nativos, &hilos))
    }
}

pub(super) fn leer_conversaciones(base: &Path, dek: Option<&[u8; 32]>) -> Result<Value, String> {
    leer_conversaciones_con(base, |nombre, sobre| {
        let dek = dek.ok_or("La bóveda no habilitó el almacén de conversaciones")?;
        auth::MotorAuth::abrir_sobre_json(dek, nombre, sobre)
    })
    .map(|valor| valor.unwrap_or(Value::Null))
}

fn leer_conversaciones_con(
    base: &Path, abrir: impl FnOnce(&str, &Value) -> Result<Vec<u8>, String>,
) -> Result<Option<Value>, String> {
    const NOMBRE: &str = "conversaciones.json";
    let bytes = match std::fs::read(base.join(NOMBRE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("No se pudo leer el almacén de conversaciones".into()),
    };
    let v = serde_json::from_slice(&bytes).map_err(|_| "Almacén de conversaciones inválido")?;
    if !auth::es_sobre_json(&v) {
        return Ok(Some(v));
    }
    let claro = Zeroizing::new(abrir(NOMBRE, &v)?);
    serde_json::from_slice(&claro)
        .map(Some)
        .map_err(|_| "Almacén de conversaciones inválido".into())
}

fn campos_visibilidad_validos(chat: &Value) -> bool {
    ["ocultoFlujo", "ocultoInterno", "efimero", "esRamaFork"]
        .into_iter()
        .all(|campo| chat.get(campo).is_none_or(Value::is_boolean))
        && ["cwd", "titulo", "primero"].into_iter().all(|campo| {
            chat.get(campo).is_none_or(|valor| valor.is_string() || valor.is_null())
        })
        && chat.get("conv").is_none_or(|valor| {
            valor.is_string() || valor.is_boolean() || valor.is_null()
        })
}

fn validar_conversaciones(valor: &Value) -> Result<(), String> {
    const ERROR: &str = "Almacén de conversaciones inválido";
    let raiz = valor.as_object().ok_or(ERROR)?;
    if raiz.is_empty() {
        return Ok(());
    }
    let convs = raiz.get("convs").and_then(Value::as_object).ok_or(ERROR)?;
    let mut ids = HashSet::new();
    for chat in convs.values() {
        let id = no_vacio(texto(&chat["id"])).ok_or(ERROR)?;
        if !ids.insert(id) || !campos_visibilidad_validos(chat) {
            return Err(ERROR.into());
        }

        if let Some(sesiones) = chat.get("sesiones").filter(|s| !s.is_null()) {
            let sesiones = sesiones.as_object().ok_or(ERROR)?;
            if sesiones.values().any(|s| no_vacio(texto(&s["id"])).is_none()) {
                return Err(ERROR.into());
            }
        }
    }
    Ok(())
}

fn es_workspace_sala(cwd: &str) -> bool {
    let cwd = cwd.to_ascii_lowercase();
    let Some((_, sala)) = cwd
        .strip_suffix('/')
        .unwrap_or(&cwd)
        .rsplit_once("/indeev-code/salas/sala_")
    else {
        return false;
    };
    sala.strip_suffix("/workspace")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn es_temporal(cwd: &str) -> bool {
    let cwd = cwd.to_ascii_lowercase();
    let inicio = cwd.strip_prefix("/private").unwrap_or(&cwd);
    ["/tmp", "/var/folders"].iter().any(|p| dentro(inicio, p))
        || [
            "/.indeev-code/tmp",
            "/.indeev-code/onboarding-sandbox",
            "/library/caches",
            "/.cache",
        ]
        .iter()
        .any(|p| cwd.match_indices(p).any(|(i, _)| dentro(&cwd[i..], p)))
}

fn es_titulo_interno(titulo: &str) -> bool {
    let titulo = titulo.to_lowercase();
    titulo.starts_with("[organizador automático de indeev-code]")
        || titulo.starts_with("[subagente interno indeev-code]")
        || titulo.strip_prefix("[consulta de «").is_some_and(|s| {
            s.match_indices("» en el flujo").any(|(i, coincidencia)| {
                i > 0
                    && !s[..i].contains(['\n', '\r', '\u{2028}', '\u{2029}'])
                    && s[i + coincidencia.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
            })
        })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChatListado {
    id: String,
    titulo: String,
    cwd: String,
    proveedor: Option<String>,
    modelo: Option<String>,
    primero: Option<String>,
    ultimo: Option<String>,
    modificado: i64,
    #[serde(rename = "ocultoInterno")]
    oculto_interno: bool,
    efimero: bool,
}

fn buscar_chats(
    datos: &Value,
    prefs: &PreferenciasChats,
    convs: &Value,
    nativos: Vec<Value>,
    hilos: &[MetaHilo],
) -> Value {
    let flujos = prefs.flujos.as_deref().unwrap_or_default();
    let mut ocultos: HashSet<_> = prefs
        .sesiones_flujo_ocultas
        .iter()
        .map(String::as_str)
        .collect();
    for nodo in flujos
        .iter()
        .flat_map(|f| f.nodos.iter().flatten())
    {
        ocultos.extend(
            [
                nodo.sesion_interna.as_ref().and_then(|s| s.id.as_deref()),
                nodo.conv_interna.as_deref(),
            ]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty()),
        );
    }
    for h in hilos.iter().filter(|h| h.es_nodo_flujo) {
        ocultos.extend(
            [h.conv_id.as_str(), h.session_id.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty()),
        );
    }
    let sufijos: Vec<_> = flujos
        .iter()
        .filter_map(|f| f.nombre.as_deref().and_then(no_vacio))
        .map(|nombre| format!(" · {nombre}"))
        .collect();
    let titulo_flujo = |titulo: &str| sufijos.iter().any(|s| titulo.ends_with(s));
    let oculto = |c: &Value| {
        c["ocultoFlujo"] == true
            || ocultos.contains(texto(&c["id"]))
            || no_vacio(texto(&c["conv"])).is_some_and(|id| ocultos.contains(id))
            || titulo_flujo(texto(&c["titulo"]))
            || es_workspace_sala(texto(&c["cwd"]))
    };
    let ocultar_conversacion = |v: &Value| {
        oculto(v)
            || v["ocultoInterno"] == true
            || v["efimero"] == true
            || es_titulo_interno(no_vacio(texto(&v["titulo"])).unwrap_or(texto(&v["primero"])))
    };

    let convs: Vec<_> = convs["convs"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|v| !texto(&v["id"]).is_empty())
        .collect();
    let ids_conv: HashSet<_> = convs.iter().map(|v| texto(&v["id"])).collect();
    let mut sesiones = HashMap::new();
    let mut sesiones_ocultas = HashSet::new();
    for v in &convs {
        let id = texto(&v["id"]);
        let ocultar_vinculos = ocultar_conversacion(v);
        for (proveedor, sesion) in v["sesiones"].as_object().into_iter().flatten() {
            if let Some(nativo) = no_vacio(texto(&sesion["id"])) {
                if ocultar_vinculos {
                    sesiones_ocultas.insert((proveedor.as_str(), nativo));
                }
                sesiones
                    .entry((proveedor.as_str(), nativo))
                    .and_modify(|conv| {
                        if *conv != Some(id) {
                            *conv = None;
                        }
                    })
                    .or_insert(Some(id));
            }
        }
    }
    let conv_de_sesion =
        |proveedor: &str, id: &str| sesiones.get(&(proveedor, id)).copied().flatten();
    let mut miembros: HashMap<&str, Vec<ChatListado>> = HashMap::new();
    let mut chats = Vec::new();
    for nativo in nativos.into_iter().filter(|v| campos_visibilidad_validos(v) && !oculto(v)) {
        if let Ok(c) = serde_json::from_value::<ChatListado>(nativo) {
            let proveedor = c.proveedor.as_deref().unwrap_or("claude");

            if sesiones_ocultas.contains(&(proveedor, c.id.as_str())) {
                continue;
            }
            if let Some(id) =
                conv_de_sesion(proveedor, &c.id).or_else(|| ids_conv.get(c.id.as_str()).copied())
            {
                miembros.entry(id).or_default().push(c);
            } else {
                chats.push(c);
            }
        }
    }
    for v in convs.into_iter().filter(|v| !ocultar_conversacion(v)) {
        let id = texto(&v["id"]);
        let cwd = texto(&v["cwd"]);
        if cwd.is_empty() || (v["esRamaFork"] != true && id.starts_with("rama-")) {
            continue;
        }
        let ms = miembros.get(id).map(Vec::as_slice).unwrap_or_default();
        let primero = ms.first();
        let titulo = no_vacio(texto(&v["titulo"])).or_else(|| primero.map(|m| m.titulo.as_str()));
        let primer_mensaje =
            no_vacio(texto(&v["primero"])).or_else(|| primero.and_then(|m| m.primero.as_deref()));
        if es_titulo_interno(titulo.and_then(no_vacio).or(primer_mensaje).unwrap_or_default()) {
            continue;
        }
        let proveedor = no_vacio(texto(&v["activo"])).unwrap_or("claude");
        let modelo_nativo = ms
            .iter()
            .find(|m| m.proveedor.as_deref().unwrap_or("claude") == proveedor)
            .and_then(|m| m.modelo.as_deref());
        chats.push(ChatListado {
            id: id.into(),
            cwd: cwd.into(),
            proveedor: Some(proveedor.into()),
            titulo: titulo.unwrap_or("Conversación").into(),
            modelo: no_vacio(texto(&v["modelos"][proveedor]))
                .or(modelo_nativo)
                .map(str::to_owned),
            primero: primer_mensaje.map(str::to_owned),
            ultimo: no_vacio(texto(&v["ultimo"]))
                .or_else(|| primero.and_then(|m| m.ultimo.as_deref()))
                .map(str::to_owned),
            modificado: ms
                .iter()
                .map(|m| m.modificado)
                .chain(v["modificado"].as_i64())
                .max()
                .unwrap_or(0),
            oculto_interno: v["ocultoInterno"] == true,
            efimero: v["efimero"] == true,
        });
    }

    let consulta = texto(&datos["consulta"]).trim().to_lowercase();
    let proyecto = texto(&datos["proyecto"]).trim_end_matches('/');
    chats.retain(|c| {
        !c.oculto_interno
            && !c.efimero
            && !titulo_flujo(&c.titulo)
            && !es_titulo_interno(
                no_vacio(&c.titulo)
                    .or(c.primero.as_deref())
                    .unwrap_or_default(),
            )
            && !(prefs.ocultar_temporales && es_temporal(&c.cwd))
            && (proyecto.is_empty() || dentro(&c.cwd, proyecto))
            && (consulta.is_empty()
                || [
                    Some(c.titulo.as_str()),
                    c.primero.as_deref(),
                    c.ultimo.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(&consulta)))
    });
    chats.sort_by_key(|c| std::cmp::Reverse(c.modificado));

    let abiertos: HashSet<_> = hilos
        .iter()
        .flat_map(|h| {
            [
                h.chat_id.as_deref(),
                no_vacio(&h.conv_id),
                conv_de_sesion(&h.proveedor, &h.session_id),
            ]
            .into_iter()
            .flatten()
        })
        .collect();
    let sesiones_abiertas: HashSet<_> = hilos
        .iter()
        .filter(|h| !h.session_id.is_empty())
        .map(|h| (h.proveedor.as_str(), h.session_id.as_str()))
        .collect();
    let home = sistema::home();
    let total = chats.len();
    let chats: Vec<_> = chats.into_iter().take(limite(datos, 50)).map(|c| {
        let raiz = sistema::raiz_proyecto(&c.cwd);
        let proyecto = if Path::new(&raiz) == home { "Inicio" }
            else { raiz.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/") };
        let proveedor = c.proveedor.as_deref().and_then(no_vacio).unwrap_or("claude");
        json!({
            "id": c.id, "titulo": c.titulo, "proyecto": proyecto, "cwd": c.cwd,
            "proveedor": proveedor,
            "modelo": c.modelo.as_deref().and_then(no_vacio),
            "modificado": (c.modificado != 0).then(|| super::cuota_proto::unix_ms_a_iso(c.modificado)),
            "abierto": abiertos.contains(c.id.as_str()) || sesiones_abiertas.contains(&(proveedor, c.id.as_str())),
        })
    }).collect();
    json!({"total":total,"chats":chats})
}
