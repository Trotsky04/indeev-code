//! Admisión verificada de los envíos.

use super::*;

#[cfg(feature = "entrega-durable")]
mod ciclo;
#[cfg(feature = "entrega-durable")]
pub(super) use ciclo::recoger_temporales;

fn clave(id: &str) -> String {
    hex::encode(Sha256::digest(id.as_bytes()))
}

fn carpeta(padre: &Path, nombre: &str) -> R<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let ruta = padre.join(nombre);
    match fs::DirBuilder::new().mode(0o700).create(&ruta) {
        Ok(()) => diario::sincronizar_dir(padre)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(io(e)),
    }
    privada(&ruta)?;
    Ok(ruta)
}

fn privada(p: &Path) -> R<()> {
    let m = fs::symlink_metadata(p).map_err(io)?;
    if !m.is_dir() || m.permissions().mode() & 0o077 != 0 {
        return Err(INTEGRIDAD.into());
    }
    Ok(())
}

pub(in crate::motor::daemon) fn comprobar_anterior(base: &Path, carga: &Value) -> R<()> {
    let Some(chat) = carga["chatId"].as_str() else {
        return Ok(());
    };
    let id = carga["itemId"].as_str().ok_or(INTEGRIDAD)?;
    let lote = base
        .join("historial-envios-v1")
        .join(clave(chat))
        .join(clave(id));
    if lote.try_exists().map_err(io)? {
        return Err(INCIERTO.into());
    }
    Ok(())
}

fn etiqueta_lote(chat: &str, id: &str) -> String {
    format!("admision/v1/{}/{}", clave(chat), clave(id))
}

fn cabecera(dir: &Path, dek: &[u8; 32], chat: &str, id: &str) -> R<Value> {
    privada(dir)?;
    let mut f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("operacion.jsonl"))
        .map_err(io)?;
    let m = f.metadata().map_err(io)?;
    if !m.is_file() || m.permissions().mode() & 0o077 != 0 {
        return Err(INTEGRIDAD.into());
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(io)?;
    let linea: String = serde_json::from_slice(&bytes).map_err(|_| INTEGRIDAD)?;
    let sobre = BASE64.decode(linea).map_err(|_| INTEGRIDAD)?;
    let claro = Zeroizing::new(
        MotorAuth::descifrar_con_dek(dek, &etiqueta_lote(chat, id), &sobre)
            .map_err(|_| INTEGRIDAD)?,
    );
    let ficha: Value = serde_json::from_slice(&claro).map_err(|_| INTEGRIDAD)?;
    if ficha["v"] != 1
        || ficha["chatId"] != chat
        || ficha["itemId"] != id
        || ficha["objeto"]["id"] != id
        || ficha["corte"].as_u64().is_none()
    {
        return Err(INTEGRIDAD.into());
    }
    Ok(ficha)
}

pub(in crate::motor::daemon) struct Preparada {
    dek: Zeroizing<[u8; 32]>,
    padre: PathBuf,
    temporal: PathBuf,
    ficha: Value,

    escritor: Option<fs::File>,
}

impl Drop for Preparada {
    fn drop(&mut self) {
        if self.escritor.is_some() {
            let _ = fs::remove_dir_all(&self.temporal);
        }
    }
}

impl Preparada {
    pub(in crate::motor::daemon) fn nueva(
        n: &NucleoDaemon,
        req: &Value,
        carga: &Value,
    ) -> R<Option<Self>> {
        let r = &carga["c12"];
        if r["admision"] != 1 {
            return Ok(None);
        }
        if !cfg!(feature = "entrega-durable") {
            return Err(ANTERIOR.into());
        }
        let chat = carga["chatId"]
            .as_str()
            .filter(|c| !c.is_empty())
            .ok_or(INTEGRIDAD)?;
        let id = carga["itemId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INTEGRIDAD)?;
        let gen = numero(&req["vinculo"], "gen")?;
        if req["vinculo"]["chatId"] != chat || r["id"] != id {
            return Err(INTEGRIDAD.into());
        }
        let dek = n.con_dek(|d| Zeroizing::new(*d)).ok_or("DAEMON_LOCKED")?;
        let raiz = carpeta(&n.base, "historial-envios-v1")?;
        let padre = carpeta(&raiz, &clave(chat))?;
        let nombre = format!(".{}.tmp", diario::uuid()?);
        let destino = padre.join(clave(id));
        let contenido = r["contenido"].as_str().ok_or(INTEGRIDAD)?;
        if destino.try_exists().map_err(io)? {
            let ficha = cabecera(&destino, &dek, chat, id)?;
            if ficha["papelera"] == true {
                return Err(INCIERTO.into());
            }
            if ficha["contenido"] != contenido
                || (ficha["convId"] != "" && ficha["convId"] != carga["convId"])
            {
                return Err("CONFLICTO_ID".into());
            }
            let temporal = padre.join(nombre);
            return Ok(Some(Self {
                dek,
                padre,
                temporal,
                ficha,
                escritor: None,
            }));
        }
        espacio(disponible(&padre), numero(r, "bytes")?)?;
        let temporal = padre.join(nombre);
        let escritor = {
            use std::os::unix::fs::DirBuilderExt;
            let lock = fs::File::open(&padre).map_err(io)?;
            lock.lock().map_err(io)?;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&temporal)
                .map_err(io)?;
            let f = fs::File::open(&temporal).map_err(io)?;
            f.lock().map_err(io)?;
            f
        };
        let mut p = Self {
            dek,
            padre,
            temporal,
            escritor: Some(escritor),
            ficha: json!({"v":1,"chatId":chat,"itemId":id,
            "convId":carga["convId"],"gen":gen,"huella":huella(r)?,"contenido":contenido,"ts":r["ts"]}),
        };
        let mut original = json!({"itemId":id,"c12":r});
        expandir(&n.run_dir(), &p.dek, &mut original)?;
        if original["adjuntos"]
            .as_array()
            .ok_or(INTEGRIDAD)?
            .iter()
            .any(|a| {
                a["datos"]
                    .as_str()
                    .is_none_or(|datos| datos.is_empty() || BASE64.decode(datos).is_err())
            })
        {
            return Err(
                "C12_INTEGRIDAD: falta el contenido del adjunto. Conserva el original.".into(),
            );
        }

        let mut visible = json!({"accion":"cola_encolar","id":id,"hiloId":chat});
        visible["mensaje"] = if original["preguntaVisible"].is_object() {
            original["preguntaVisible"]["texto"].take()
        } else {
            original["mensaje"].take()
        };
        visible["adjuntos"] = original["adjuntos"].take();
        let objeto = guardar(&p.temporal, &p.dek, visible)?["c12"].take();
        leer(&p.temporal, &p.dek, &objeto, false)?;
        p.ficha["objeto"] = objeto;
        Ok(Some(p))
    }

    pub(in crate::motor::daemon) fn publicar(mut self, seq: u64, nueva: bool) -> R<()> {
        self.ficha["corte"] = json!(seq);
        let chat = self.ficha["chatId"].as_str().ok_or(INTEGRIDAD)?;
        let id = self.ficha["itemId"].as_str().ok_or(INTEGRIDAD)?;
        let destino = self.padre.join(clave(id));
        let lock = fs::File::open(&self.padre).map_err(io)?;
        lock.lock().map_err(io)?;
        if destino.try_exists().map_err(io)? {
            let previa = cabecera(&destino, &self.dek, chat, id)?;
            if previa["huella"] != self.ficha["huella"] {
                return Err("CONFLICTO_ID".into());
            }
            if nueva || previa != self.ficha {
                return Err(INCIERTO.into());
            }
            if previa["consolidada"].is_null() {
                leer(&destino, &self.dek, &previa["objeto"], false)?;
            }
            return Ok(());
        }
        if !nueva || self.escritor.is_none() {
            return Err(INCIERTO.into());
        }
        let bytes = Zeroizing::new(serde_json::to_vec(&self.ficha).map_err(|_| INTEGRIDAD)?);
        let sobre = MotorAuth::cifrar_con_dek(&self.dek, &etiqueta_lote(chat, id), &bytes)?;
        let linea = format!("{}\n", json!(BASE64.encode(sobre)));
        diario::escritura_sincronizada(&self.temporal.join("operacion.jsonl"), linea.as_bytes())?;
        espacio(disponible(&self.padre), 0)?;
        fs::rename(&self.temporal, &destino).map_err(io)?;
        lock.sync_all().map_err(io)?;
        if cabecera(&destino, &self.dek, chat, id)? != self.ficha {
            return Err(INTEGRIDAD.into());
        }
        Ok(())
    }
}

pub(in crate::motor::daemon) fn recuperar(
    base: &Path,
    dek: &[u8; 32],
    chat: &str,
    id: &str,
) -> R<Value> {
    let raiz = base.join("historial-envios-v1");
    privada(&raiz)?;
    let padre = raiz.join(clave(chat));
    privada(&padre)?;
    let dir = padre.join(clave(id));
    let mut ficha = cabecera(&dir, dek, chat, id)?;
    if ficha["papelera"] == true {
        return Err(INCIERTO.into());
    }
    if !ficha["consolidada"].is_null() {
        return Err("C12_CONSOLIDADO: consulta el diario de la conversación".into());
    }
    ficha["c12"] = ficha["objeto"].take();
    expandir(&dir, dek, &mut ficha)?;
    Ok(ficha)
}

#[cfg(test)]
thread_local! {
    pub(super) static LIBRE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

fn disponible(dir: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Some(n) = LIBRE.get() {
        return Some(n);
    }
    ffi::espacio_disponible(dir)
}

#[cfg(feature = "entrega-durable")]
pub(in crate::motor::daemon) fn recibo(
    base: &Path,
    dek: &[u8; 32],
    chat: &str,
    id: &str,
) -> R<Value> {
    let raiz = base.join("historial-envios-v1");
    privada(&raiz)?;
    let padre = raiz.join(clave(chat));
    privada(&padre)?;
    let dir = padre.join(clave(id));
    let ficha = cabecera(&dir, dek, chat, id)?;
    if ficha["papelera"] == true {
        return Err(INCIERTO.into());
    }
    if ficha["consolidada"].is_null() {
        leer(&dir, dek, &ficha["objeto"], false)?;
    }
    Ok(json!({"ok":true,"recibo":{"itemId":id,"chatId":chat,
        "convId":ficha["convId"],"corte":ficha["corte"],"conservado":true,
        "adjuntos":numero(&ficha["objeto"],"fotos")?,"consolidado":ficha["consolidada"].is_string()}}))
}
