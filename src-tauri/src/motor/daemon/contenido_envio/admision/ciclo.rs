//! Retiro de cuerpos ya confirmados en el diario.

use super::*;

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            14 => c == b'4',
            19 => matches!(c, b'8' | b'9' | b'a' | b'b'),
            _ => c.is_ascii_hexdigit() && !c.is_ascii_uppercase(),
        })
}

fn descartable(dir: &Path) -> R<bool> {
    for e in fs::read_dir(dir).map_err(io)? {
        let e = e.map_err(io)?;
        let tipo = e.file_type().map_err(io)?;
        if tipo.is_file()
            && (e.file_name() == "operacion.jsonl" || e.file_name() == ".operacion.jsonl.tmp")
        {
            continue;
        }
        if !tipo.is_dir() || e.file_name() != "envios-v1" {
            return Ok(false);
        }
        privada(&e.path())?;
        for parte in fs::read_dir(e.path()).map_err(io)? {
            let parte = parte.map_err(io)?;
            if !parte.file_type().map_err(io)?.is_file()
                || !parte.file_name().to_str().is_some_and(|s| {
                    s.strip_suffix(".bin").is_some_and(hash)
                        || s.strip_suffix(".tmp").is_some_and(uuid)
                })
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(in crate::motor::daemon::contenido_envio) fn recoger_temporales(base: &Path) -> R<()> {
    let raiz = base.join("historial-envios-v1");
    if !raiz.try_exists().map_err(io)? {
        return Ok(());
    }
    privada(&raiz)?;
    for entrada in fs::read_dir(raiz).map_err(io)? {
        let entrada = entrada.map_err(io)?;
        if !entrada.file_type().map_err(io)?.is_dir()
            || !entrada.file_name().to_str().is_some_and(hash)
        {
            continue;
        }
        let padre = entrada.path();
        if privada(&padre).is_err() {
            continue;
        }
        let lock = fs::File::open(&padre).map_err(io)?;
        if !ffi::flock_exclusivo_no_bloqueante(&lock)? {
            continue;
        }
        for e in fs::read_dir(&padre).map_err(io)? {
            let e = e.map_err(io)?;
            if !e
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix('.')?.strip_suffix(".tmp"))
                .is_some_and(uuid)
                || !e.file_type().map_err(io)?.is_dir()
                || privada(&e.path()).is_err()
            {
                continue;
            }

            let Ok(f) = fs::File::open(e.path()) else {
                continue;
            };
            if ffi::flock_exclusivo_no_bloqueante(&f)? && descartable(&e.path()).unwrap_or(false) {
                fs::remove_dir_all(e.path()).map_err(io)?;
                lock.sync_all().map_err(io)?;
            }
        }
    }
    Ok(())
}

fn campo<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| INTEGRIDAD.into())
}

impl NucleoDaemon {
    pub(crate) fn huella_visible_lote(texto: &str, adjuntos: &[Value]) -> R<String> {
        let mut h = Sha256::new_with_prefix(b"diario-c12/v1");
        let mut agregar = |s: &str| {
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        };
        agregar(texto);
        for a in adjuntos {
            agregar(campo(a, "mime")?);
            agregar(campo(a, "datos")?);
        }
        Ok(hex::encode(h.finalize()))
    }
}
fn ruta(base: &Path, chat: &str, id: &str) -> R<PathBuf> {
    let raiz = base.join("historial-envios-v1");
    privada(&raiz)?;
    let padre = raiz.join(clave(chat));
    privada(&padre)?;
    Ok(padre.join(clave(id)))
}

impl NucleoDaemon {
    pub(in crate::motor::daemon) fn conciliar_anexo(&self, req: &Value) -> R<Value> {
        if self.esta_bloqueado() || !self.daemon_propietario {
            return Err("DAEMON_LOCKED".into());
        }
        let dek = self
            .con_dek(|d| Zeroizing::new(*d))
            .ok_or("DAEMON_LOCKED")?;
        let chat = campo(req, "chatId")?;
        let id = campo(req, "itemId")?;
        let conv = campo(req, "convId")?;
        let firma = campo(req, "visible")?;
        let dir = ruta(&self.base, chat, id)?;
        let lock = fs::File::open(dir.parent().ok_or(INTEGRIDAD)?).map_err(io)?;
        lock.lock().map_err(io)?;
        let mut ficha = cabecera(&dir, &dek, chat, id)?;
        let borrar = req["papelera"] == true;
        if !ficha["retiradaSinEntrega"].is_null() {
            if ficha["papelera"] != true || ficha["convId"] != conv || ficha["retiradaSinEntrega"] != firma {
                return Err(INTEGRIDAD.into());
            }
            if !borrar {
                return Ok(json!({"ok":true,"conservado":true}));
            }
        } else if ficha["consolidada"].is_null() {
            if ficha["convId"] != conv && ficha["convId"] != "" {
                return Err(INTEGRIDAD.into());
            }

            let adoptada = ficha["convId"] == "" && {
                let hilos = self.hilos();
                let mut duenos = hilos
                    .iter()
                    .filter(|h| h.conv_id == conv || h.chat_id.as_deref() == Some(chat));
                duenos.next().is_some_and(|h| {
                    h.chat_id.as_deref() == Some(chat)
                        && h.conv_id == conv
                        && !h.es_nodo_flujo
                        && !h.es_sala
                }) && duenos.next().is_none()
            };
            let conservar = self.diario().ok_or("DAEMON_LOCKED")?.leer_carga(|w| {
                let t = w.tarea(id)?.ok_or(INCIERTO)?;
                let c = w.carga(&t)?;

                if t.clase == "mensaje" && t.tarea == id && t.estado == "cancelada"
                    && c["retiradaDeCola"] == true && c["chatId"] == chat
                    && (t.conv_id == conv || adoptada && t.conv_id.is_empty())
                {
                    return Ok(true);
                }
                if t.clase != "mensaje"
                    || !(t.conv_id == conv && c["convId"] == conv
                        || adoptada && t.conv_id.is_empty() && c["convId"] == "")
                    || c["chatId"] != chat
                    || c["itemId"] != id
                {
                    return Err(INCIERTO.into());
                }
                if !t.finalizada() { return Err(INCIERTO.into()); }
                Ok(t.estado != "terminada" || t.motivo != "ok"
                    || !(c["acuseEnvio"]["fase"] == "ejecutada"
                        && campo(&c["acuseEnvio"], "ordenId").is_ok()
                        || c["acuseGuia"]["itemId"] == id
                            && campo(&c["acuseGuia"], "id").is_ok()
                            && c["c12"]["sha"] == ficha["huella"]))
            })?;
            if conservar && !borrar {
                return Ok(json!({"ok":true,"conservado":true}));
            }
            let original = recuperar(&self.base, &dek, chat, id)?;
            if Self::huella_visible_lote(
                original["mensaje"].as_str().ok_or(INTEGRIDAD)?,
                original["adjuntos"].as_array().ok_or(INTEGRIDAD)?,
            )? != firma
            {
                return Err(INTEGRIDAD.into());
            }
            ficha["convId"] = json!(conv);

            let marca = if conservar { "retiradaSinEntrega" } else { "consolidada" };
            ficha[marca] = json!(firma);
        } else if ficha["convId"] != conv || ficha["consolidada"] != firma {
            return Err(INTEGRIDAD.into());
        }
        if borrar {
            ficha["papelera"] = json!(true);
        }

        if cabecera(&dir, &dek, chat, id)? != ficha {
            let claro = Zeroizing::new(serde_json::to_vec(&ficha).map_err(|_| INTEGRIDAD)?);
            let sobre = MotorAuth::cifrar_con_dek(&dek, &etiqueta_lote(chat, id), &claro)?;
            let linea = format!("{}\n", json!(BASE64.encode(sobre)));
            espacio(disponible(&dir), linea.len() as u64)?;
            diario::escritura_sincronizada(&dir.join("operacion.jsonl"), linea.as_bytes())?;
            if cabecera(&dir, &dek, chat, id)? != ficha {
                return Err(INTEGRIDAD.into());
            }
        }
        diario::sincronizar_dir(&dir)?;
        let objetos = dir.join("envios-v1");
        if objetos.try_exists().map_err(io)? {
            privada(&objetos)?;
            let cuerpo = objetos.join(format!("{}.bin", huella(&ficha["objeto"])?));
            match fs::remove_file(cuerpo) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(io(e)),
            }
            fs::remove_dir(objetos).map_err(io)?;
            diario::sincronizar_dir(&dir)?;
        }
        Ok(json!({"ok":true}))
    }
}
