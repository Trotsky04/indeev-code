//! Contenido cifrado de los envíos entre la ventana y el daemon.

use super::*;
use crate::motor::auth::MotorAuth;
use std::io::Read;
pub(super) mod admision;

const BLOQUE: usize = 256 * 1024;
const INTEGRIDAD: &str = "C12_INTEGRIDAD: contenido incompleto o alterado. Conserva el original.";
const ESPACIO: &str = "C12_ESPACIO: espacio insuficiente para guardar el mensaje y mantener la reserva.";
const TRANSPORTE: &str = "C12_TRANSPORTE: no se pudo preparar el envío local. Conserva el original.";
const INCIERTO: &str = "C12_INCIERTO: falta el acuse del daemon. Comprueba la operación antes de repetir.";
const ANTERIOR: &str =
    "C12_INCOMPATIBLE: el daemon no admite este transporte. Conserva el mensaje hasta actualizar.";
type R<T> = Result<T, String>;

fn io(e: std::io::Error) -> String {
    if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) {
        ESPACIO
    } else {
        TRANSPORTE
    }
    .into()
}

fn directorio(run: &Path) -> R<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = run.join("envios-v1");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => fs::File::open(run).and_then(|f| f.sync_all()).map_err(io)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(io(e)),
    }
    let meta = fs::symlink_metadata(&dir).map_err(io)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(TRANSPORTE.into());
    }
    Ok(dir)
}

fn origen(c: &Value) -> String {
    let campos = json!([
        c["id"],
        c["hiloId"],
        c["vinculo"],
        c["operacion"],
        c["desdeRedactor"],
        c["config"],
        c["encolar"],
        c["tsVisible"],
        c["turnoId"],
        c["gen"]
    ]);
    hex::encode(Sha256::digest(campos.to_string()))
}

fn numero(r: &Value, campo: &str) -> R<u64> {
    r[campo].as_u64().ok_or_else(|| INTEGRIDAD.into())
}

fn huella(r: &Value) -> R<&str> {
    r["sha"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| INTEGRIDAD.into())
}

fn espacio(libre: Option<u64>, bytes: u64) -> R<()> {
    if libre.is_none_or(|n| n.saturating_sub(bytes) < 512 * 1024 * 1024 + 8192) {
        return Err(ESPACIO.into());
    }
    Ok(())
}

fn etiqueta(sha: &str, campo: usize, largo: u64, bloque: usize) -> String {
    format!("envio-v1/{sha}/{campo}/{largo}/{bloque}")
}

pub(super) fn es_comando(texto: &str) -> bool {
    texto.trim_start().strip_prefix('/').and_then(|r| r.split(char::is_whitespace).next())
        .is_some_and(|s| !s.is_empty() && !s.contains('/'))
}

fn guardar(run: &Path, dek: &[u8; 32], mut c: Value) -> R<Value> {
    let dir = directorio(run)?;
    let (texto, adjuntos) = match c["accion"].as_str() {
        Some("cola_encolar") => ("mensaje", "adjuntos"),
        Some("motor_enviar") if c["encolar"] == true => ("texto", "adjuntos"),
        Some("motor_guiar") => ("texto", "imagenes"),
        _ => return Err(TRANSPORTE.into()),
    };
    if c["id"].is_null() {
        c["id"] = json!(diario::uuid()?);
    }
    let obj = c.as_object_mut().ok_or(TRANSPORTE)?;
    let mensaje = obj.remove(texto).ok_or(TRANSPORTE)?;
    let imagenes = obj.remove(adjuntos).unwrap_or_else(|| json!([]));
    let visible = obj.remove("preguntaVisible").unwrap_or_default();
    let fotos = imagenes.as_array().ok_or(INTEGRIDAD)?;
    let texto = mensaje.as_str().ok_or(INTEGRIDAD)?;
    if texto.trim().is_empty() && fotos.is_empty() {
        return Err("El mensaje está vacío".into());
    }
    let comando = super::CONTINUIDAD && es_comando(texto);
    let mut campos = vec![texto];
    if !visible.is_null() {
        campos.push(visible["texto"].as_str().ok_or(INTEGRIDAD)?);
        c["tsVisible"] = json!(numero(&visible, "ts")?);
    }
    for foto in fotos {
        if let (Some(mime), Some(datos)) =
            (foto["mime"].as_str().filter(|s| !s.is_empty()), foto["datos"].as_str())
        {
            campos.push(mime);
            campos.push(datos);
        } else if let Some(ruta) = foto["ruta"].as_str() {
            campos.push("");
            campos.push(ruta);
        } else {
            return Err(INTEGRIDAD.into());
        }
    }
    c["operacion"] = c["accion"].take();
    c["accion"] = json!("c12_v1");
    let clave = origen(&c);
    let mut hash = Sha256::new_with_prefix(&clave);
    let mut bytes = 0u64;
    for s in &campos {
        let n = s.len() as u64;
        hash.update(n.to_le_bytes());
        hash.update(s.as_bytes());
        bytes = bytes.saturating_add(8 + n + 36 * n.div_ceil(BLOQUE as u64));
    }
    let sha = hex::encode(hash.finalize());
    let tmp = dir.join(format!("{}.tmp", diario::uuid()?));
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(io)?;
    let mut publicar = || -> R<()> {
        let lock = fs::File::open(&dir).map_err(io)?;
        lock.lock().map_err(io)?;
        espacio(ffi::espacio_disponible(&dir), bytes)?;
        for (i, s) in campos.iter().enumerate() {
            let n = s.len() as u64;
            f.write_all(&n.to_le_bytes()).map_err(io)?;
            for (j, parte) in s.as_bytes().chunks(BLOQUE).enumerate() {
                let sobre = MotorAuth::cifrar_con_dek(dek, &etiqueta(&sha, i, n, j), parte)?;
                f.write_all(&sobre).map_err(io)?;
            }
        }
        f.sync_all().map_err(io)?;
        fs::rename(&tmp, dir.join(format!("{sha}.bin"))).map_err(io)?;
        lock.sync_all().map_err(io)
    };
    if let Err(e) = publicar() {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    c["c12"] =
        json!({"sha":sha,"origen":clave,"bytes":bytes,"fotos":fotos.len(),"ts":c["tsVisible"],"id":c["id"]});
    if comando { c["c12"]["comando"] = json!(true); }
    Ok(c)
}

fn leer(run: &Path, dek: &[u8; 32], r: &Value, materializar: bool) -> R<Vec<String>> {
    leer_con_huella(run,dek,r,materializar,None)
}

fn leer_con_huella(run: &Path, dek: &[u8;32], r: &Value, materializar: bool, mut contenido: Option<&mut Sha256>) -> R<Vec<String>> {
    let sha = huella(r)?;
    let mut hash = Sha256::new_with_prefix(r["origen"].as_str().ok_or(INTEGRIDAD)?);
    let path = directorio(run)?.join(format!("{sha}.bin"));
    let mut f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| INTEGRIDAD)?;
    let meta = f.metadata().map_err(io)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() != numero(r, "bytes")? {
        return Err(INTEGRIDAD.into());
    }
    let n = numero(r, "fotos")?
        .checked_mul(2)
        .and_then(|v| v.checked_add(if r["ts"].is_null() { 1 } else { 2 }))
        .ok_or(INTEGRIDAD)?;
    let mut campos = Vec::new();
    let mut sobre = vec![0; BLOQUE + 36];
    for i in 0..n as usize {
        let mut largo = [0; 8];
        f.read_exact(&mut largo).map_err(|_| INTEGRIDAD)?;
        hash.update(largo);
        if let Some(h) = &mut contenido { h.update(largo); }
        let len = u64::from_le_bytes(largo);
        let mut campo = Vec::new();
        if len > meta.len() {
            return Err(INTEGRIDAD.into());
        }
        for (j, inicio) in (0..len).step_by(BLOQUE).enumerate() {
            let b = &mut sobre[..(len - inicio).min(BLOQUE as u64) as usize + 36];
            f.read_exact(b).map_err(|_| INTEGRIDAD)?;
            let claro = Zeroizing::new(
                MotorAuth::descifrar_con_dek(dek, &etiqueta(sha, i, len, j), b).map_err(|_| INTEGRIDAD)?,
            );
            hash.update(&*claro);
            if let Some(h) = &mut contenido { h.update(&*claro); }
            if materializar {
                campo.try_reserve(claro.len()).map_err(|_| TRANSPORTE)?;
                campo.extend_from_slice(&claro);
            }
        }
        if materializar {
            campos.push(String::from_utf8(campo).map_err(|_| INTEGRIDAD)?);
        }
    }
    if f.read(&mut [0]).map_err(io)? != 0 || hex::encode(hash.finalize()) != sha {
        return Err(INTEGRIDAD.into());
    }
    Ok(campos)
}

pub(super) fn expandir(run: &Path, dek: &[u8; 32], c: &mut Value) -> R<()> {
    let Some(r) = c.as_object_mut().and_then(|o| o.remove("c12")) else {
        return Ok(());
    };
    let guia = c["operacion"] == "motor_guiar";
    if r["id"] != c[if guia { "id" } else { "itemId" }] {
        return Err(INTEGRIDAD.into());
    }
    let mut campos = leer(run, dek, &r, true)?.into_iter();
    let mut texto = campos.next().ok_or(INTEGRIDAD)?;
    if !r["ts"].is_null() {
        c["preguntaVisible"] = json!({"texto":campos.next().ok_or(INTEGRIDAD)?,"ts":r["ts"]});
    }
    if let Some(contexto) = c["contextoC12"].as_str() {
        let prefijo = format!("{contexto}\n\n---\n\n");
        let completo = if c["contextoUnicoC12"] == true && texto.starts_with(&prefijo) {
            texto.clone()
        } else { format!("{prefijo}{texto}") };
        if c["preguntaVisible"].is_null() {
            c["preguntaVisible"] = json!({"texto":texto,"ts":c["tsC12"]});
        }
        texto = completo;
    }
    let mut fotos = Vec::new();
    while let Some(mime) = campos.next() {
        let mut foto = json!({});
        let datos = Value::String(campos.next().ok_or(INTEGRIDAD)?);
        if mime.is_empty() {
            foto["ruta"] = datos;
        } else {
            foto["mime"] = Value::String(mime);
            foto["datos"] = datos;
        }
        fotos.push(foto);
    }
    c[if guia { "texto" } else { "mensaje" }] = Value::String(texto);
    c[if guia { "imagenes" } else { "adjuntos" }] = Value::Array(fotos);
    Ok(())
}

fn clave_gui() -> R<Zeroizing<[u8; 32]>> {
    crate::motor::auth::global()
        .and_then(|a| a.dek_copia())
        .ok_or_else(|| "DAEMON_LOCKED".into())
}

fn respuesta(r: R<Value>) -> R<Value> {
    let v = r.map_err(|_| INCIERTO)?;
    if v["incierto"] == true {
        return Err(INCIERTO.into());
    }
    match v["error"].as_str() {
        Some(e) if e.starts_with("Acción desconocida en daemon") => Err(ANTERIOR.into()),
        Some(e) if e.contains("Plazo") => Err(INCIERTO.into()),
        Some("DIARIO_LLENO") => Err("C12_ESPACIO: el diario no puede admitir otra operación.".into()),
        _ => Ok(v),
    }
}

pub(crate) fn enviar(c: Value) -> R<Value> {
    enviar_en(&ruta_socket_daemon(), &*clave_gui()?, c)
}

fn enviar_en(sock: &Path, dek: &[u8; 32], c: Value) -> R<Value> {
    enviar_version(sock, dek, c, cfg!(feature = "entrega-durable"))
}

fn enviar_version(sock: &Path, dek: &[u8; 32], c: Value, habilitar: bool) -> R<Value> {
    let run = sock.parent().ok_or(TRANSPORTE)?;
    let mut control = guardar(run, dek, c)?;

    let durable = habilitar && control["vinculo"]["chatId"].is_string()
        && matches!(control["operacion"].as_str(), Some("cola_encolar" | "motor_enviar"));
    if durable { control["accion"] = json!("c12_v2"); }
    control["guiToken"] = json!(leer_gui_token_en(&run.join("gui.token")).ok_or(TRANSPORTE)?);
    if serde_json::to_vec(&control).map_err(|_| TRANSPORTE)?.len() >= MAX_TRAMA_DAEMON as usize {
        return Err(TRANSPORTE.into());
    }

    let r = respuesta(enviar_comando_socket(sock, &control))?;
    let a = &r["admision"];
    if durable && r["ok"] != false && (r["ok"] != true || a["v"] != 1
        || a["corte"].as_u64().is_none_or(|s| s == 0) || a["chatId"] != control["vinculo"]["chatId"]
        || a["itemId"] != control["id"] || r["itemId"] != control["id"]) {
        return Err(INCIERTO.into());
    }
    Ok(r)
}

pub(super) fn recibir_gui(run: &Path, respuesta: &mut Value, campo: &str) -> R<()> {
    if let Some(items) = respuesta[campo].as_array_mut() {
        for item in items.iter_mut().filter(|x| x["c12"].is_object()) {
            if let Err(e) = clave_gui().and_then(|dek| expandir(run, &dek, item)) {
                if campo != "ordenes" {
                    return Err(e);
                }

                item["errorContenido"] = Value::String(e);
            }
        }
    }
    Ok(())
}

impl NucleoDaemon {
    pub(super) fn recoger_envios(&self, diario: &diario::Diario) -> R<()> {
        #[cfg(feature = "entrega-durable")]
        if !self.esta_bloqueado() {
            admision::recoger_temporales(&self.base)?;
        }
        if !self.run_dir().join("envios-v1").is_dir() || self.esta_bloqueado() {
            return Ok(());
        }
        let dir = directorio(&self.run_dir())?;
        let lock = fs::File::open(&dir).map_err(io)?;
        if !ffi::flock_exclusivo_no_bloqueante(&lock)? {
            return Ok(());
        }
        let vivos = diario.leer_carga(|w| w.envios_referenciados())?;
        for e in fs::read_dir(&dir).map_err(io)? {
            let e = e.map_err(io)?;
            let nombre = e.file_name();
            let Some(s) = nombre.to_str() else {
                continue;
            };
            let propio = s
                .strip_suffix(".bin")
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) && !vivos.contains(h))
                || s.strip_suffix(".tmp")
                    .is_some_and(|h| h.len() == 36 && h.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
            if propio
                && e.file_type().map_err(io)?.is_file()
                && e.metadata()
                    .and_then(|m| m.modified())
                    .map_err(io)?
                    .elapsed()
                    .is_ok_and(|t| t >= Duration::from_millis(diario::SIETE_DIAS))
            {
                fs::remove_file(e.path()).map_err(io)?;
            }
        }
        Ok(())
    }

    pub(super) fn expandir_envio(&self, c: &mut Value) -> R<()> {
        if c["c12"].is_null() {
            return Ok(());
        }
        let dek = self.con_dek(|d| Zeroizing::new(*d)).ok_or("DAEMON_LOCKED")?;
        expandir(&self.run_dir(), &dek, c)
    }

    pub(super) async fn admitir_envio(self: &Arc<Self>, mut c: Value) -> R<Value> {
        if self.esta_bloqueado() || self.diario().is_none() {
            return Err("DAEMON_LOCKED".into());
        }
        if !self.daemon_propietario {
            return Err(ANTERIOR.into());
        }
        #[cfg(feature = "entrega-durable")]
        if c["accion"] == "c12_v2" && c["operacion"] == "conciliar_diario" {
            let n = self.clone();
            return tokio::task::spawn_blocking(move || n.conciliar_anexo(&c))
                .await.map_err(|_| TRANSPORTE)?;
        }
        let n = self.clone();
        let c = tokio::task::spawn_blocking(move || -> R<Value> {
            let r = &c["c12"];
            if ["texto", "mensaje", "adjuntos", "imagenes", "preguntaVisible"]
                .iter()
                .any(|k| !c[*k].is_null())
                || !c["id"].is_string()
                || r["id"] != c["id"]
                || r["origen"] != origen(&c)
                || r["ts"] != c["tsVisible"]
                || !c["hiloId"].is_string()
            {
                return Err(INTEGRIDAD.into());
            }
            let dek = n.con_dek(|d| Zeroizing::new(*d)).ok_or("DAEMON_LOCKED")?;
            if !r["admision"].is_null() { return Err(INTEGRIDAD.into()); }
            if c["accion"] == "c12_v2" {
                if !matches!(c["operacion"].as_str(), Some("cola_encolar" | "motor_enviar"))
                    || c["vinculo"]["chatId"].as_str().is_none_or(str::is_empty)
                    || !c["vinculo"]["gen"].is_u64() {
                    return Err(INTEGRIDAD.into());
                }

                let mut contenido = Sha256::new_with_prefix(json!([
                    "admision/v1", c["id"], c["vinculo"]["chatId"], c["config"], r["fotos"], !r["ts"].is_null()
                ]).to_string());
                leer_con_huella(&n.run_dir(), &dek, r, false, Some(&mut contenido))?;
                c["c12"]["contenido"] = json!(hex::encode(contenido.finalize()));
                c["c12"]["admision"] = json!(1);
            } else if c["operacion"] == "motor_guiar" {
                expandir(&n.run_dir(), &dek, &mut c)?;
            } else {
                leer(&n.run_dir(), &dek, r, false)?;
            }
            Ok(c)
        })
        .await
        .map_err(|_| TRANSPORTE)??;
        match c["operacion"].as_str() {
            Some("motor_enviar") if c["encolar"] == true => Ok(self.accion_motor("motor_enviar", c).await),
            Some("motor_guiar") => Ok(self.accion_motor("motor_guiar", c).await),
            Some("cola_encolar") => Ok(self.fila_encolar(c).await),
            _ => Err(INTEGRIDAD.into()),
        }
    }
}
