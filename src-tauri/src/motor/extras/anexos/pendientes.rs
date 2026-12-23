//! Intenciones cifradas previas a la escritura en el diario.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{mpsc, OnceLock};

const DOMINIO: &str = "diario/conciliaciones-c12/v1";

fn directorio() -> PathBuf {
    sistema::soporte().join("conciliaciones-c12-v1")
}

fn ruta(conv: &str, chat: &str, item: &str) -> PathBuf {
    let id = hex::encode(Sha256::digest(
        json!([conv, chat, item]).to_string().as_bytes(),
    ));
    directorio().join(format!("{id}.pendiente"))
}

pub(in crate::motor::extras) fn reservar(conv: &str, filas: &[Value]) -> Result<(), String> {
    for (chat, item) in filas.iter().filter_map(identidad) {
        let destino = ruta(conv, chat, item);
        asegurar_dir_diarios(&directorio())?;
        let claro =
            Zeroizing::new(serde_json::to_vec(&(conv, chat, item)).map_err(|e| e.to_string())?);
        let sobre = MotorAuth::cifrar_con_dek(&*dek()?, DOMINIO, &claro)?;
        sistema::escribir_privado_0600(&destino, &sobre)?;
        let archivo = std::fs::File::open(&destino).map_err(|e| e.to_string())?;
        confirmar_archivo(&archivo, &destino)?;
    }
    Ok(())
}

fn leer(archivo: &Path) -> Result<(String, String, String), String> {
    let sobre = std::fs::read(archivo).map_err(|e| e.to_string())?;
    let claro = Zeroizing::new(MotorAuth::descifrar_con_dek(&*dek()?, DOMINIO, &sobre)?);
    let ids: (String, String, String) =
        serde_json::from_slice(&claro).map_err(|e| e.to_string())?;
    if archivo != ruta(&ids.0, &ids.1, &ids.2) {
        return Err("Recibo C12 fuera de su ubicación".into());
    }
    Ok(ids)
}

pub(super) fn confirmar(p: &Value) {
    if let (Some(conv), Some(chat), Some(item)) = (
        p["convId"].as_str(),
        p["chatId"].as_str(),
        p["itemId"].as_str(),
    ) {
        let _ = std::fs::remove_file(ruta(conv, chat, item));
    }
}

fn recuperar_con(mut enviar: impl FnMut(Vec<Value>) -> Result<(), String>) -> bool {
    let Ok(archivos) = std::fs::read_dir(directorio()) else {
        return false;
    };
    let mut lotes = BTreeMap::<String, Vec<Value>>::new();
    for e in archivos.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_file())
            || !e.path().extension().is_some_and(|v| v == "pendiente")
        {
            continue;
        }
        if let Ok((conv, chat, item)) = leer(&e.path()) {
            lotes
                .entry(conv)
                .or_default()
                .push(json!({"rol":"usuario","chatId":chat,"envioId":item}));
        }
    }
    let mut repetir = false;
    for (conv, lote) in lotes {
        let resultado = (|| {
            let _guard = lock_diarios();
            let ruta = ruta_diario(&conv)?;
            let verificadas = if ruta.try_exists().map_err(|e| e.to_string())? {
                pruebas(&ruta, &conv, &clave_diario(&conv)?, false, Some(&lote))?
            } else {
                Vec::new()
            };

            let presentes: std::collections::HashSet<_> = verificadas
                .iter()
                .filter_map(|p| Some((p["chatId"].as_str()?, p["itemId"].as_str()?)))
                .collect();
            for (chat, item) in lote.iter().filter_map(identidad) {
                if !presentes.contains(&(chat, item)) {
                    let _ = std::fs::remove_file(self::ruta(&conv, chat, item));
                }
            }
            Ok::<_, String>(verificadas)
        })();
        if let Ok(p) = resultado {
            if !p.is_empty() && enviar(p).is_err() {
                repetir = true;
            }
        }
    }
    repetir
}

pub(crate) fn reintentar_conciliaciones() {
    if !directorio().is_dir() && !directorio_retiros().is_dir() {
        return;
    }
    static COLA: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let tx = COLA.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("recibos-diario".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    for espera in [0, 2, 10] {
                        if espera > 0 {
                            let _ = rx.recv_timeout(Duration::from_secs(espera));
                        }
                        if dek().is_err() {
                            break;
                        }
                        reintentar_retiros();
                        if !recuperar_con(notificar) {
                            break;
                        }
                    }
                }
            })
            .ok()?;
        Some(tx)
    });
    if let Some(tx) = tx {
        let _ = tx.try_send(());
    }
}
