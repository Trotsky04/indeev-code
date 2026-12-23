//! Anexos cifrados de cada conversación.

use super::*;
pub(super) mod pendientes;
use crate::motor::{auth::MotorAuth, daemon};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use zeroize::Zeroizing;

fn identidad(f: &Value) -> Option<(&str, &str)> {
    if f["rol"] != "usuario" {
        return None;
    }
    Some((
        f["chatId"].as_str().filter(|s| !s.is_empty())?,
        f["envioId"].as_str().filter(|s| !s.is_empty())?,
    ))
}

fn etiqueta(conv: &str, fila: &Value) -> Result<String, String> {
    let (chat, id) = identidad(fila).ok_or("Falta la identidad de los adjuntos")?;
    Ok(json!(["diario/adjuntos-c12/v1", conv, chat, id]).to_string())
}

#[cfg(test)]
thread_local! {
    static CLAVE_SINTETICA: std::cell::Cell<Option<[u8;32]>> = const { std::cell::Cell::new(None) };
}

fn dek() -> Result<Zeroizing<[u8; 32]>, String> {
    #[cfg(test)]
    if let Some(k) = CLAVE_SINTETICA.get() {
        return Ok(Zeroizing::new(k));
    }
    crate::motor::auth::global()
        .and_then(|a| a.dek_copia())
        .ok_or_else(|| "AUTH_LOCKED".into())
}

pub(super) fn sellar(conv: &str, f: &mut Value) -> Result<(), String> {
    if f.get("adjuntosC12").is_none() {
        return Ok(());
    }
    if f["adjuntosC12"].is_string() {
        abrir(conv, f)?;
        return Ok(());
    }
    let datos = f["adjuntosC12"]
        .as_array()
        .ok_or("Adjuntos C12 inválidos")?;
    if datos.is_empty() {
        return Err("Omite adjuntosC12 si no hay imágenes".into());
    }
    let claro = Zeroizing::new(serde_json::to_vec(datos).map_err(|e| e.to_string())?);
    let sobre = MotorAuth::cifrar_con_dek(&*dek()?, &etiqueta(conv, f)?, &claro)?;
    f["adjuntosC12"] = json!(BASE64.encode(sobre));
    Ok(())
}

pub(super) fn abrir(conv: &str, f: &mut Value) -> Result<(), String> {
    let Some(s) = f["adjuntosC12"].as_str() else {
        return Ok(());
    };
    let sobre = BASE64.decode(s).map_err(|_| "Sobre C12 inválido")?;
    let claro = Zeroizing::new(MotorAuth::descifrar_con_dek(
        &*dek()?,
        &etiqueta(conv, f)?,
        &sobre,
    )?);
    let fotos: Vec<Value> = serde_json::from_slice(&claro).map_err(|_| "Adjuntos C12 inválidos")?;
    f["adjuntosC12"] = Value::Array(fotos);
    Ok(())
}

pub(super) fn comprobar_ids(
    ruta: &Path,
    conv: &str,
    clave: &crate::motor::auth::ClaveDiario,
    lineas: &[Value],
) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    for id in lineas.iter().filter_map(identidad) {
        if !ids.insert(id) {
            return Err("Operación de historial repetida".into());
        }
    }
    if !ids.is_empty()
        && leer_lineas_diario(ruta, conv, clave)?
            .iter()
            .filter_map(identidad)
            .any(|id| ids.contains(&id))
    {
        return Err("Operación ya guardada en otro lote del diario".into());
    }
    Ok(())
}

pub(super) fn conservar(
    ruta: &Path,
    conv: &str,
    clave: &crate::motor::auth::ClaveDiario,
    lineas: &[Value],
) -> Result<(), String> {
    let mut nuevas = std::collections::HashMap::new();
    for fila in lineas {
        if let Some(k) = identidad(fila) {
            if nuevas.insert(k, fila).is_some() {
                return Err("Operación de historial repetida".into());
            }
        }
    }
    for mut previa in leer_lineas_diario(ruta, conv, clave)? {
        let Some(k) = identidad(&previa) else {
            continue;
        };
        let mut nueva = (*nuevas
            .get(&k)
            .ok_or("El reemplazo perdería una operación pendiente")?)
        .clone();
        abrir(conv, &mut previa)?;
        abrir(conv, &mut nueva)?;
        if previa["texto"] != nueva["texto"] || previa["adjuntosC12"] != nueva["adjuntosC12"] {
            return Err("El reemplazo cambiaría el contenido de una operación pendiente".into());
        }
    }
    Ok(())
}

fn prueba(conv: &str, mut f: Value, papelera: bool) -> Option<Value> {
    if f.get("adjuntosC12").is_some() && !f["adjuntosC12"].is_string() {
        return None;
    }
    abrir(conv, &mut f).ok()?;
    let (chat, id) = identidad(&f)?;
    let adjuntos = match f.get("adjuntosC12") {
        Some(v) => v.as_array()?.as_slice(),
        None => &[],
    };
    if let Some(n) = f.get("imagenes_omitidas") {
        if n.as_u64()? != adjuntos.len() as u64 {
            return None;
        }
    }
    let firma = daemon::NucleoDaemon::huella_visible_lote(f["texto"].as_str()?, adjuntos).ok()?;
    Some(
        json!({"accion":"c12_v2","operacion":"conciliar_diario","convId":conv,
        "chatId":chat,"itemId":id,"visible":firma,"papelera":papelera}),
    )
}

pub(super) fn pruebas(
    ruta: &Path,
    conv: &str,
    clave: &crate::motor::auth::ClaveDiario,
    papelera: bool,
    lote: Option<&[Value]>,
) -> Result<Vec<Value>, String> {
    use std::io::BufRead;
    let buscadas: Option<std::collections::HashSet<_>> =
        lote.map(|v| v.iter().filter_map(identidad).collect());
    if buscadas.as_ref().is_some_and(|ids| ids.is_empty()) {
        return Ok(vec![]);
    }
    let archivo = std::fs::File::open(ruta).map_err(|e| e.to_string())?;
    confirmar_archivo(&archivo, ruta)?;
    let mut pruebas = vec![];
    let mut vistos = std::collections::HashSet::new();
    let mut lector = std::io::BufReader::new(archivo);
    let mut l = String::new();
    loop {
        l.clear();
        if lector.read_line(&mut l).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData { "Fila ilegible".into() } else { e.to_string() }
        })? == 0 {
            break;
        }
        if !l.ends_with('\n') {
            return Err("Fila incompleta".into());
        }
        if clave.cifra() && !crate::motor::auth::ClaveDiario::es_linea_cifrada(&l) {
            return Err("Fila sin cifrar".into());
        }
        let f = clave.descifrar_linea(&l).map_err(|e| {
            if e.starts_with("AUTH_LOCKED") { e } else { "Fila ilegible".into() }
        })?.ok_or("Fila ilegible")?;
        let Some((chat, id)) = identidad(&f) else {
            continue;
        };
        if buscadas
            .as_ref()
            .is_some_and(|ids| !ids.contains(&(chat, id)))
        {
            continue;
        }
        if !vistos.insert((chat.to_owned(), id.to_owned())) {
            return Err("Operación ambigua".into());
        }
        pruebas.push(prueba(conv, f, papelera).ok_or("Fila C12 sin prueba íntegra")?);
    }
    Ok(pruebas)
}

pub(super) fn para_retiro(ruta: &Path, id: &str, conservar: Option<&str>) -> Result<Vec<Value>, String> {
    use sha2::{Digest, Sha256};
    let clave = clave_diario(id)?;
    match pruebas(ruta, id, &clave, true, None) {
        Ok(filas) if conservar.is_none() => return Ok(filas),
        Ok(_) => return Err("El diario cambió. Vuelve a revisar el chat.".into()),
        Err(e) if matches!(e.as_str(), "Fila incompleta" | "Fila sin cifrar" | "Fila ilegible"
            | "Operación ambigua" | "Fila C12 sin prueba íntegra") => (),
        Err(e) => return Err(e),
    }
    let _ = dek()?;
    let bytes = Zeroizing::new(std::fs::read(ruta).map_err(|e| e.to_string())?);
    let huella = hex::encode(Sha256::new().chain_update(id.as_bytes()).chain_update([0])
        .chain_update(&*bytes).finalize());
    let Some(autorizada) = conservar else {
        return Err(format!("DIARIO_NO_VERIFICABLE:{huella}"));
    };
    if autorizada != huella {
        return Err("El diario cambió. Vuelve a revisar el chat.".into());
    }
    let copia = ruta.with_extension(format!("resguardo-{huella}.jsonl.bak"));

    sistema::crear_privado_0600(&copia, &bytes)?;
    let meta = std::fs::symlink_metadata(&copia).map_err(|e| e.to_string())?;
    if !meta.is_file() || std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o077 != 0 {
        return Err("El resguardo previo requiere revisión.".into());
    }
    let f = std::fs::File::open(&copia).map_err(|e| e.to_string())?;
    confirmar_archivo(&f, &copia)?;
    if std::fs::read(&copia).map_err(|e| e.to_string())? != *bytes
        || std::fs::read(ruta).map_err(|e| e.to_string())? != *bytes {
        return Err("No se pudo comprobar el resguardo del diario.".into());
    }
    Ok(vec![])
}

pub(super) fn notificar(pruebas: Vec<Value>) -> Result<(), String> {
    let mut pendiente = false;
    for p in pruebas {
        let r = daemon::enviar_comando_privilegiado(&daemon::ruta_socket_daemon(), &p)?;
        if r["ok"] == true {
            pendientes::confirmar(&p);
        } else {
            pendiente = true;
        }
    }
    if pendiente {
        return Err("Hay anexos pendientes de conciliación".into());
    }
    Ok(())
}

fn directorio_retiros() -> std::path::PathBuf {
    sistema::soporte().join("retiros-c12-v1")
}

const ETIQUETA_RETIRO: &str = "diario/retiros-c12/v1";

pub(super) fn preparar_retiro(pruebas: &[Value]) -> Result<Option<std::path::PathBuf>, String> {
    if pruebas.is_empty() {
        return Ok(None);
    }
    use sha2::{Digest, Sha256};
    let dir = directorio_retiros();
    asegurar_dir_diarios(&dir)?;
    let claro = Zeroizing::new(serde_json::to_vec(pruebas).map_err(|e| e.to_string())?);
    let bytes = MotorAuth::cifrar_con_dek(&*dek()?, ETIQUETA_RETIRO, &claro)?;
    let ruta = dir.join(format!("{}.pendiente", hex::encode(Sha256::digest(&bytes))));
    sistema::escribir_privado_0600(&ruta, &bytes)?;
    let f = std::fs::File::open(&ruta).map_err(|e| e.to_string())?;
    confirmar_archivo(&f, &ruta)?;
    Ok(Some(ruta))
}

fn completar_retiro(
    ruta: &Path,
    enviar: impl FnOnce(Vec<Value>) -> Result<(), String>,
) -> Result<(), String> {
    let pruebas = {
        let _guard = lock_diarios();
        let bytes = std::fs::read(ruta).map_err(|e| e.to_string())?;
        let claro = Zeroizing::new(MotorAuth::descifrar_con_dek(
            &*dek()?,
            ETIQUETA_RETIRO,
            &bytes,
        )?);
        let pruebas: Vec<Value> = serde_json::from_slice(&claro).map_err(|e| e.to_string())?;
        let id = pruebas
            .first()
            .and_then(|p| p["convId"].as_str())
            .ok_or("Retiro vacío")?;
        if pruebas.iter().any(|p| {
            p["convId"] != id
                || p["papelera"] != true
                || p["accion"] != "c12_v2"
                || p["operacion"] != "conciliar_diario"
        }) {
            return Err("Retiro inconsistente".into());
        }

        if ruta_diario(id)?.try_exists().map_err(|e| e.to_string())? {
            return std::fs::remove_file(ruta).map_err(|e| e.to_string());
        }
        pruebas
    };
    enviar(pruebas)?;
    std::fs::remove_file(ruta).map_err(|e| e.to_string())
}

pub(crate) fn reintentar_retiros() {
    let Ok(archivos) = std::fs::read_dir(directorio_retiros()) else {
        return;
    };
    for e in archivos.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file())
            && e.path().extension().is_some_and(|v| v == "pendiente")
        {
            let _ = completar_retiro(&e.path(), notificar);
        }
    }
}

pub(crate) fn reintentar_visibles(id: &str, filas: &[Value]) {
    use sha2::{Digest, Sha256};
    let raiz = sistema::soporte().join("historial-envios-v1");
    let pendientes: Vec<Value> = filas
        .iter()
        .filter_map(|f| {
            let (chat, envio) = identidad(f)?;
            let dir = raiz
                .join(hex::encode(Sha256::digest(chat.as_bytes())))
                .join(hex::encode(Sha256::digest(envio.as_bytes())))
                .join("envios-v1");
            dir.is_dir()
                .then(|| json!({"rol":"usuario","chatId":chat,"envioId":envio}))
        })
        .collect();
    if pendientes.is_empty() {
        return;
    }

    use std::sync::{mpsc, OnceLock};
    type Trabajo = (String, Vec<Value>);
    static COLA: OnceLock<Option<mpsc::SyncSender<Trabajo>>> = OnceLock::new();
    let cola = COLA.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Trabajo>(16);
        std::thread::Builder::new()
            .name("conciliar-diario".into())
            .spawn(move || {
                for (conv, lote) in rx {
                    if dek().is_ok() {
                        let _ = diario_conciliar_anexos(&conv, Some(&lote));
                    }
                }
            })
            .ok()?;
        Some(tx)
    });
    if let Some(tx) = cola {
        let _ = tx.try_send((id.to_owned(), pendientes));
    }
}
