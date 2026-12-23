//! Índice de los diarios auxiliares de cada rol.

use super::*;
use sha2::{Digest, Sha256};
use std::fs;

fn huella(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn directorio(flujo: &str) -> Result<PathBuf, String> {
    if flujo.trim().is_empty() {
        return Err("Falta la identidad del flujo".into());
    }
    let raiz = sistema::soporte().join("respaldos-rol-v1");
    let dir = raiz.join(huella(flujo.as_bytes()));
    for d in [&raiz, &dir] {
        if !d.try_exists().map_err(|e| e.to_string())? {
            asegurar_dir_diarios(d)?;
            confirmar_archivo(&fs::File::open(d).map_err(|e| e.to_string())?, d)?;
        }
        if !fs::symlink_metadata(d).map_err(|e| e.to_string())?.is_dir() {
            return Err("Directorio de respaldos inválido".into());
        }
    }
    Ok(dir)
}

fn marca(ruta: &Path, contenido: &[u8]) -> Result<(), String> {
    if !ruta.try_exists().map_err(|e| e.to_string())? {
        sistema::escribir_privado_0600(ruta, contenido)?;
        confirmar_archivo(&fs::File::open(ruta).map_err(|e| e.to_string())?, ruta)?;
    }
    if !fs::symlink_metadata(ruta)
        .map_err(|e| e.to_string())?
        .is_file()
        || fs::read(ruta).map_err(|e| e.to_string())? != contenido
    {
        return Err("El índice de respaldos requiere revisión".into());
    }
    Ok(())
}

pub(crate) fn respaldos_al_inicio(datos: &sistema::Datos) -> &'static str {
    static PRIMER_INICIO: std::sync::Once = std::sync::Once::new();
    let mut estado = "activo";
    PRIMER_INICIO.call_once(|| {
        estado = match reabrir_vigentes(datos) {
            Ok(true) => "recuperado",
            Ok(false) => "activo",
            Err(_) => "pendiente",
        };
    });
    estado
}

fn reabrir_vigentes(datos: &sistema::Datos) -> std::io::Result<bool> {
    let _guard = lock_diarios();
    let raiz = sistema::soporte().join("respaldos-rol-v1");
    if !raiz.try_exists()? {
        return Ok(false);
    }
    if !fs::symlink_metadata(&raiz)?.is_dir() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut recuperado = false;
    for flujo in datos
        .otros
        .get("flujos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = flujo["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let dir = raiz.join(huella(id.as_bytes()));
        if !dir.try_exists()? {
            continue;
        }
        if !fs::symlink_metadata(&dir)?.is_dir() {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let marca = dir.join("retirado");
        if !marca.try_exists()? {
            continue;
        }
        if !fs::symlink_metadata(&marca)?.is_file() || fs::read(&marca)? != b"1" {
            return Err(std::io::ErrorKind::InvalidData.into());
        }

        fs::remove_file(marca)?;
        fs::File::open(dir)?.sync_all()?;
        recuperado = true;
    }
    Ok(recuperado)
}

pub(super) fn registrar(flujo: &str, id: &str) -> Result<(), String> {
    let dir = directorio(flujo)?;
    if dir
        .join("retirado")
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("El flujo ya se retiró".into());
    }
    let firma = huella(format!("{flujo}\0{id}").as_bytes());
    marca(&dir.join(id), firma.as_bytes())
}

pub(crate) fn retirar_respaldos_flujo(flujo: &str) -> Result<(), String> {
    let mut cache = lock_diarios();
    let dir = directorio(flujo)?;
    let mut diarios = vec![];
    for entrada in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let entrada = entrada.map_err(|e| e.to_string())?;
        let nombre = entrada.file_name();
        let id = nombre.to_str().ok_or("Nombre de respaldo inválido")?;
        if id == "retirado" {
            continue;
        }
        if !id
            .strip_prefix("respaldo-rol-")
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            || !entrada.file_type().map_err(|e| e.to_string())?.is_file()
            || fs::read(entrada.path()).map_err(|e| e.to_string())?
                != huella(format!("{flujo}\0{id}").as_bytes()).as_bytes()
        {
            return Err("No se pudo comprobar el dueño del respaldo".into());
        }
        let ruta = ruta_diario(id)?;
        if ruta.try_exists().map_err(|e| e.to_string())?
            && !fs::symlink_metadata(&ruta)
                .map_err(|e| e.to_string())?
                .is_file()
        {
            return Err("El respaldo no es un archivo ordinario".into());
        }
        diarios.push((id.to_string(), ruta, entrada.path()));
    }

    for (id, ruta, _) in &diarios {
        if ruta.try_exists().map_err(|e| e.to_string())? {
            sistema::enviar_a_papelera(ruta)?;
        }
        cache.remove(id);
    }

    marca(&dir.join("retirado"), b"1")?;
    for (_, _, archivo) in diarios {
        fs::remove_file(archivo).map_err(|e| e.to_string())?;
    }
    Ok(())
}
