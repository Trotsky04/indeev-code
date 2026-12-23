//! Arranque y relevo del daemon entre versiones.

use super::*;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preparacion {
    hilo_id: String,
    gen: u64,
    pid: u32,
    inicio_proceso: Option<u64>,
}

pub(super) struct BoletoMcp {
    preparacion: String,
    hilo: String,
    gen: u64,
    dueño: Option<(u32,u64)>,
    especificacion: Zeroizing<Vec<u8>>,
    vistos: HashSet<(u32,u64)>,
}

fn comilla_shell(s:&str) -> String { format!("'{}'",s.replace('\'', "'\\''")) }

fn error(e: impl Into<String>) -> Value { json!({"ok":false,"error":e.into()}) }

pub(super) const FORJAS_LLAVE: &str = "INDEEV_FORJAS_LLAVE";
pub(super) const FORJAS_HILO: &str = "INDEEV_FORJAS_HILO";
pub(super) const FORJAS_GEN: &str = "INDEEV_FORJAS_GEN";

pub(super) fn variables_forja(forja: &str) -> &'static [&'static str] {
    match forja {
        "gh" => &["GH_TOKEN", "GITHUB_TOKEN"],
        "glab" => &["GITLAB_TOKEN", "GLAB_TOKEN"],
        _ => &[],
    }
}

impl NucleoDaemon {
    pub(super) fn arranque(&self, accion: &str, req: &Value) -> Value {
        if self.esta_bloqueado() { return error("DAEMON_LOCKED"); }
        let raiz = self.run_dir().join("arranque");
        let r = match accion {
            "preparar_arranque" => self.preparar_arranque(&raiz, req),
            "confirmar_arranque" => self.confirmar_arranque(req),

            "limpiar_arranques" => {
                Self::limpiar_arranques(&raiz, |p| p.inicio_proceso.is_none_or(|t| ffi::inicio_proceso(p.pid) != Some(t)));
                Ok(json!({"ok":true}))
            }
            "liberar_arranque" => {
                let Some(id) = req["preparacionId"].as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) else {
                    return error("preparacionId inválido");
                };
                mutex(&self.boletos_mcp).retain(|_,b|b.preparacion!=id);
                fs::remove_dir_all(raiz.join(id)).map(|_| json!({"ok":true})).map_err(|e| e.to_string())
            }
            _ => return error("Acción de arranque desconocida"),
        };
        r.unwrap_or_else(error)
    }

    fn preparar_arranque(&self, raiz: &Path, req: &Value) -> Result<Value, String> {
        let hilo_id = req["hiloId"].as_str().filter(|h| !h.is_empty()).ok_or("Falta hiloId")?;
        let gen = req["gen"].as_u64().ok_or("Falta gen")?;
        let pid = req["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).filter(|p| *p > 0).ok_or("Falta pid")?;
        let cwd = req["cwd"].as_str().filter(|s| Path::new(s).is_absolute() && Path::new(s).is_dir()).ok_or("cwd inválido")?;
        let prov = req["proveedor"].as_str().filter(|p| matches!(*p,"claude"|"codex"|"gemini") || p.starts_with("acp:")).ok_or("Proveedor inválido")?;
        let acp = prov == "gemini" || prov.starts_with("acp:");
        let sala = req["esSala"] == true || self.meta_hilo(hilo_id).is_some_and(|m| m.es_sala);
        let configuracion = req["configAlojada"].as_str().map(|cifra| {
            use base64::Engine;
            if sala || (!matches!(prov, "claude" | "codex") && !acp) { return Err("Motor no alojado".into()); }
            let cifrada = base64::engine::general_purpose::STANDARD.decode(cifra).map_err(|e| e.to_string())?;
            let dek = self.dek_para_arranque()?;
            let claro = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(
                &dek, &format!("daemon-arranque/entrada/{hilo_id}/{gen}"), &cifrada,
            )?);
            serde_json::from_slice::<Value>(&claro).map_err(|e| e.to_string())
        }).transpose()?;
        let mcp = configuracion.as_ref().unwrap_or(req)["mcpServidores"].as_object()
            .ok_or("mcpServidores debe ser un objeto")?;
        if sala && mcp.keys().any(|k| k != "sala") { return Err("Una Sala sólo admite su servidor MCP aislado".into()); }
        let mut mcp = mcp.clone();
        let id = token_nuevo_hex();
        let mut boletos = serde_json::Map::new();
        let mut canjes = Vec::new();
        let mut mcp_protegido = serde_json::Map::new();
        let cifrar_mcp = (prov == "codex" || acp) && configuracion.is_some();
        let heredado = req["prepararEntorno"] == true;
        let arranque_pid = (!heredado && pid>1).then(|| ffi::inicio_proceso(pid).map(|t|(pid,t))).flatten();
        let ejecutable = std::env::current_exe().map_err(|e|e.to_string())?;
        let socket = self.run_dir().join("daemon.sock");
        for (nombre,spec) in &mut mcp {
            let Some(obj)=spec.as_object_mut() else {return Err("Especificación MCP inválida".into());};
            if let Some(env)=obj.get_mut("env").and_then(Value::as_object_mut) {
                env.remove("GESTOR_HILO_TOKEN");
                if env.get("GESTOR_HILO").is_some_and(|v|v!=hilo_id) {env.remove("GESTOR_HILO");}
            }
            let token_mcp = configuracion.as_ref().filter(|_| cifrar_mcp)
                .and_then(|c| c["hiloToken"].as_str())
                .filter(|_| obj.get("env").and_then(|e| e["GESTOR_HILO"].as_str()) == Some(hilo_id));
            let env=obj.get("env").and_then(Value::as_object);
            let tiene_env=env.is_some_and(|e|e.keys().any(|k|k!="GESTOR_HILO"));
            let cab=obj.get("headers").and_then(Value::as_object).filter(|h|!h.is_empty());
            if obj.contains_key("headersHelper") { return Err("El arranque protegido no acepta un ayudante de cabeceras externo".into()); }
            if !tiene_env && cab.is_none() && token_mcp.is_none() { continue; }
            if cab.is_some() && (sala || self.meta_hilo(hilo_id).is_some_and(|h|h.webhook_restringido || h.forzar_sin_bypass_http)) {
                return Err("Los MCP con credenciales no se preparan para Sala ni webhook".into());
            }
            if cifrar_mcp && cab.is_none() {
                if !obj.get("command").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    return Err("Falta comando MCP".into());
                }
                let mut env = match obj.remove("env") {
                    Some(Value::Object(env)) => env,
                    _ => serde_json::Map::new(),
                };
                if let Some(token) = token_mcp {
                    env.insert("GESTOR_HILO_TOKEN".into(), json!(token));
                }

                let mut lanzamiento = obj.clone();
                lanzamiento.insert("env".into(), Value::Object(env));
                mcp_protegido.insert(nombre.clone(), Value::Object(lanzamiento));
                continue;
            }
            if prov != "claude" {
                return Err(format!("Este proveedor no admite credenciales aisladas del servidor MCP «{nombre}»"));
            }
            let boleto=token_nuevo_hex();
            let cmd_path=ejecutable.to_str().ok_or("Ruta del lanzador inválida")?;
            let sock_path=socket.to_str().ok_or("Ruta del socket inválida")?;
            let carga = if let Some(cab)=cab {
                if tiene_env || !matches!(obj.get("type").and_then(Value::as_str),Some("http"|"sse"))
                    || !cab.values().all(Value::is_string) { return Err("Cabeceras MCP inválidas".into()); }
                let carga=json!({"headers":cab});
                obj.remove("headers");
                obj.insert("headersHelper".into(),json!(format!("{} mcp-lanzar {} {}",comilla_shell(cmd_path),comilla_shell(sock_path),boleto)));
                carga
            } else {
                let comando=obj.get("command").and_then(Value::as_str).filter(|s|!s.is_empty()).ok_or("Falta comando MCP")?;
                let carga=json!({"command":comando,"args":obj.get("args").cloned().unwrap_or_else(||json!([])),"env":env});
                obj.remove("env");
                obj.insert("command".into(),json!(cmd_path));
                obj.insert("args".into(), json!(["mcp-lanzar",sock_path,boleto]));
                carga
            };
            canjes.push((boleto.clone(),BoletoMcp{preparacion:id.clone(),hilo:hilo_id.into(),gen,dueño:arranque_pid,
                especificacion:Zeroizing::new(serde_json::to_vec(&carga).map_err(|e|e.to_string())?),vistos:HashSet::new()}));
            boletos.insert(nombre.clone(),json!(boleto));
        }
        let dir = raiz.join(&id);
        fs::create_dir_all(raiz).map_err(|e| e.to_string())?;
        fs::set_permissions(raiz, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let resultado = (|| {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
            let pid = if configuracion.is_some() { std::process::id() } else { pid };
            let prep = Preparacion { hilo_id: hilo_id.into(), gen, pid, inicio_proceso: ffi::inicio_proceso(pid) };
            let ruta = dir.join("mcp.json");
            let config = Zeroizing::new(json!({"mcpServers":&mcp}).to_string());
            sistema::escribir_privado_0600(&ruta, config.as_bytes())?;
            if cifrar_mcp {
                let mut lanzamiento = mcp;
                lanzamiento.extend(mcp_protegido);
                let claro = Zeroizing::new(serde_json::to_vec(&lanzamiento).map_err(|e| e.to_string())?);
                let dek = self.dek_para_arranque()?;
                let (archivo, etiqueta) = if acp {
                    ("mcp-acp.enc", format!("daemon-arranque/mcp/{id}/{hilo_id}/{gen}/{prov}"))
                } else {
                    ("mcp-codex.enc", format!("daemon-arranque/mcp/{id}/{hilo_id}/{gen}"))
                };
                let cifra = super::super::auth::MotorAuth::cifrar_con_dek(&dek, &etiqueta, &claro)?;
                sistema::escribir_privado_0600(&dir.join(archivo), &cifra)?;
            }
            let meta = serde_json::to_vec(&prep).map_err(|e| e.to_string())?;
            sistema::escribir_privado_0600(&dir.join("propietario.json"), &meta)?;
            if req["prepararEntorno"] == true {
                let _ = sistema::entorno();
                let mut env = Vec::new();
                if !sala && !prov.starts_with("acp:") {
                    env = super::super::nuevos::entorno_forjas(req["github"] == true, req["gitlab"] == true);
                }
                if prov == "claude" && !sala {
                    if let Some(k) = req["credencialRef"].as_str().filter(|s| !s.is_empty()) {
                        let v = super::super::extras::secreto_leer(k).ok_or("Credencial no disponible en el Llavero")?;
                        env.push(("ANTHROPIC_API_KEY".into(), v));
                    }
                }
                if let Some(config) = &configuracion {
                    if let Some(token) = config["hiloToken"].as_str() {
                        env.push(("GESTOR_HILO_TOKEN".into(), token.to_owned()));
                    }
                }
                let plano = Zeroizing::new(serde_json::to_vec(&env).map_err(|e| e.to_string())?);
                env.zeroize();
                let dek = {
                    let g = mutex(&self.estado);
                    g.dek.as_ref().filter(|_| !g.bloqueado).map(|dek| Zeroizing::new(***dek)).ok_or("DAEMON_LOCKED")?
                };
                let cifra = super::super::auth::MotorAuth::cifrar_con_dek(&dek, &format!("daemon-arranque/{id}"), &plano)?;
                sistema::escribir_privado_0600(&dir.join("entorno.enc"), &cifra)?;
            }
            let _ = cwd;
            let mut tabla=mutex(&self.boletos_mcp);
            tabla.retain(|_,b| b.hilo!=hilo_id || b.gen>=gen);
            tabla.extend(canjes);
            Ok(json!({"ok":true,"preparacionId":id,"rutaConfigMcp":ruta,"boletos":boletos}))
        })();
        if resultado.is_err() { let _ = fs::remove_dir_all(dir); }
        resultado
    }

    fn dek_para_arranque(&self) -> Result<Zeroizing<[u8; 32]>, String> {
        let g = mutex(&self.estado);
        if g.bloqueado && g.politica_bloqueo != "continuidad_segura" {
            return Err("DAEMON_LOCKED".into());
        }
        g.dek.as_ref().map(|d| Zeroizing::new(***d)).ok_or("DAEMON_LOCKED".into())
    }

    pub(super) fn configuracion_motor_alojado(
        &self, hilo: &str, gen: u64, id: &str,
    ) -> Result<(PathBuf, Zeroizing<Vec<(String, String)>>), String> {
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("preparacionId inválido".into());
        }
        let dir = self.run_dir().join("arranque").join(id);
        let meta = fs::read(dir.join("propietario.json")).map_err(|e| e.to_string())?;
        let prep: Preparacion = serde_json::from_slice(&meta).map_err(|e| e.to_string())?;
        if prep.hilo_id != hilo || prep.gen != gen { return Err("La preparación pertenece a otro hilo o generación".into()); }
        let ruta = dir.join("mcp.json");
        let sobre = match fs::read(dir.join("entorno.enc")) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((ruta, Zeroizing::new(Vec::new()))),
            Err(e) => return Err(e.to_string()),
        };
        let dek = self.dek_para_arranque()?;
        let claro = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(
            &dek, &format!("daemon-arranque/{id}"), &sobre,
        )?);
        let env = serde_json::from_slice(&claro).map_err(|e| e.to_string())?;
        Ok((ruta, Zeroizing::new(env)))
    }

    pub(super) fn configuracion_mcp_codex(
        &self, ruta: &Path, id: &str, hilo: &str, gen: u64,
    ) -> Result<Option<Value>, String> {
        self.leer_mcp_alojado(ruta, "mcp-codex.enc", &format!("daemon-arranque/mcp/{id}/{hilo}/{gen}"))
    }

    pub(super) fn configuracion_mcp_acp_alojado(
        &self, ruta: &Path, id: &str, hilo: &str, gen: u64, proveedor: &str,
    ) -> Result<Option<Value>, String> {
        self.leer_mcp_alojado(ruta, "mcp-acp.enc", &format!("daemon-arranque/mcp/{id}/{hilo}/{gen}/{proveedor}"))
    }

    fn leer_mcp_alojado(&self, ruta: &Path, archivo: &str, etiqueta: &str) -> Result<Option<Value>, String> {
        let sobre = fs::read(ruta.with_file_name(archivo)).map_err(|e| e.to_string())?;
        let dek = self.dek_para_arranque()?;
        let claro = Zeroizing::new(super::super::auth::MotorAuth::descifrar_con_dek(&dek, etiqueta, &sobre)?);
        let servidores: serde_json::Map<String, Value> = serde_json::from_slice(&claro).map_err(|e| e.to_string())?;
        Ok((!servidores.is_empty()).then(|| Value::Object(servidores)))
    }

    pub(super) fn lanzadores_forjas_codex(
        &self, ruta_config: &Path, habilitadas: &[&str],
    ) -> Result<PathBuf, String> {
        use std::os::unix::fs::DirBuilderExt;
        let directorio = ruta_config.with_file_name("forjas");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&directorio).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = comilla_shell(exe.to_str().ok_or("Ruta del lanzador inválida")?);
        let socket = self.run_dir().join("daemon.sock");
        let socket = comilla_shell(socket.to_str().ok_or("Ruta del socket inválida")?);
        for nombre in habilitadas {
            let destino = directorio.join(nombre);
            let programa = format!("#!/bin/sh\nexec {exe} mcp-lanzar {socket} --forja {nombre} \"$@\"\n");
            sistema::escribir_privado_0600(&destino, programa.as_bytes())?;
            fs::set_permissions(&destino, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        }
        Ok(directorio)
    }

    pub(super) fn vincular_boletos_motor(&self, id: &str, pid: u32) -> Result<(), String> {
        let inicio = ffi::inicio_proceso(pid).ok_or("El CLI no está vivo")?;
        for b in mutex(&self.boletos_mcp).values_mut().filter(|b| b.preparacion == id) {
            b.dueño = Some((pid, inicio));
            b.vistos.clear();
        }
        Ok(())
    }

    fn confirmar_arranque(&self,req:&Value) -> Result<Value,String> {
        let id=req["preparacionId"].as_str().ok_or("Falta preparación")?;
        let pid=req["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).ok_or("PID inválido")?;
        let dueño=ffi::inicio_proceso(pid).filter(|_|pid>1).map(|i|(pid,i)).ok_or("El CLI no está vivo")?;
        for b in mutex(&self.boletos_mcp).values_mut().filter(|b|b.preparacion==id && b.dueño.is_none()) {
            b.dueño=Some(dueño);
        }
        Ok(json!({"ok":true}))
    }

    pub(super) fn canjear_mcp(&self,req:&Value,pid:Option<u32>) -> Value {
        if self.esta_bloqueado() {return error("DAEMON_LOCKED");}
        let Some(pid)=pid else {return error("Proceso del lanzador no verificado");};
        let Some(boleto)=req["boleto"].as_str() else {return error("Boleto inválido");};
        let mut tabla=mutex(&self.boletos_mcp);
        let Some(b)=tabla.get_mut(boleto) else {return error("Boleto inválido");};
        let Some((dueño,inicio))=b.dueño else {return error("ARRANQUE_PENDIENTE");};
        if !ffi::pertenece_al_proceso(pid, dueño, inicio) {
            return error("El lanzador no pertenece al CLI dueño");
        }
        if mutex(&self.propietarios_hilo).get(&b.hilo).is_some_and(|p|p.generacion!=b.gen) {
            return error("La generación dueña cambió");
        }
        let Some(actual)=ffi::inicio_proceso(pid) else {return error("Lanzador no disponible");};
        if !b.vistos.insert((pid,actual)) {return error("El lanzador ya canjeó este boleto");}
        let mut r:Value=match serde_json::from_slice(&b.especificacion) {
            Ok(v)=>v,Err(_)=>return error("Preparación inválida"),
        };
        let hilo=b.hilo.clone();
        drop(tabla);
        if r["headers"].is_object() && self.meta_hilo(&hilo).is_some_and(|m|m.es_sala||m.webhook_restringido||m.forzar_sin_bypass_http) {
            return error("El hilo no puede obtener cabeceras");
        }
        r["ok"]=json!(true);
        r
    }

    pub(super) fn revocar_arranques(&self) {
        mutex(&self.boletos_mcp).clear();
        let _=fs::remove_dir_all(self.run_dir().join("arranque"));
    }

    fn limpiar_arranques(raiz: &Path, eliminar: impl Fn(&Preparacion) -> bool) {
        let Ok(entries) = fs::read_dir(raiz) else { return };
        for entrada in entries.flatten() {
            if !entrada.file_type().is_ok_and(|t| t.is_dir()) { continue; }
            let dir = entrada.path();
            let prep = fs::read(dir.join("propietario.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
            if prep.as_ref().is_some_and(&eliminar) { let _ = fs::remove_dir_all(dir); }
        }
    }

    pub(super) fn liberar_preparacion_propietario(&self, hilo: &str, gen: u64) {
        if self.daemon_propietario {
            mutex(&self.boletos_mcp).retain(|_,b|b.hilo!=hilo||b.gen!=gen);
            Self::limpiar_arranques(&self.run_dir().join("arranque"), |p| p.hilo_id == hilo && p.gen == gen);
        }
    }
}

pub(super) fn ejecutar_lanzador(args:&[String]) -> Result<(),String> {
    use std::os::unix::process::CommandExt;
    if let [socket, selector, forja, argumentos @ ..] = args {
        if selector == "--forja" {
            return ejecutar_lanzador_forja(Path::new(socket), forja, argumentos);
        }
    }
    let (socket, req) = match args {
        [socket, boleto] => (socket, json!({"accion":"mcp_lanzar_canjear","boleto":boleto})),
        _ => return Err("Lanzador MCP inválido".into()),
    };
    let limite=Instant::now()+Duration::from_secs(5);
    let r=loop {
        let r=enviar_comando_socket(Path::new(socket),&req)?;
        if r["error"]=="ARRANQUE_PENDIENTE" && Instant::now()<limite {
            std::thread::sleep(Duration::from_millis(25));
        } else {break r;}
    };
    if r["ok"]!=true {return Err("El daemon denegó las credenciales del servidor MCP".into());}
    if let Some(cab)=r["headers"].as_object() {
        println!("{}",Value::Object(cab.clone()));
        return Ok(());
    }
    let mut cmd=std::process::Command::new(r["command"].as_str().ok_or("Falta comando MCP")?);
    cmd.args(r["args"].as_array().into_iter().flatten().filter_map(Value::as_str));
    cmd.envs(r["env"].as_object().into_iter().flatten().filter_map(|(k,v)|v.as_str().map(|v|(k,v))));
    let e=cmd.exec();
    Err(format!("No se pudo iniciar el servidor MCP: {}",e.kind()))
}

fn ejecutar_lanzador_forja(socket: &Path, forja: &str, argumentos: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let variables = variables_forja(forja);
    if variables.is_empty() { return Err("Forja inválida".into()); }
    let ruta_lanzadores = socket.with_file_name("arranque");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let binario = std::env::split_paths(&path).filter(|p| !p.starts_with(&ruta_lanzadores))
        .map(|p| p.join(forja))
        .find(|p| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
        .ok_or_else(|| format!("No se encontró {forja} instalado"))?;
    let var = |clave| std::env::var(clave).map_err(|_| "El ejecutor no tiene autorización de forja");
    let llave = Zeroizing::new(var(FORJAS_LLAVE)?);
    let gen = var(FORJAS_GEN)?.parse::<u64>().map_err(|_| "Generación del lanzador inválida")?;
    let mut peticion = json!({"accion":"forja_canjear","hiloId":var(FORJAS_HILO)?,"gen":gen,
        "threadId":var("CODEX_THREAD_ID")?,"forja":forja,"llave":&*llave});
    let r = enviar_comando_socket(socket, &peticion);
    if let Some(Value::String(mut llave)) = peticion.as_object_mut().and_then(|p| p.remove("llave")) {
        llave.zeroize();
    }
    let mut r = r?;
    if r["ok"] != true { return Err("El daemon denegó la credencial de forja".into()); }
    let mut cmd = std::process::Command::new(binario);
    cmd.args(argumentos).env_remove(FORJAS_LLAVE).env_remove(FORJAS_HILO).env_remove(FORJAS_GEN);
    for nombre in variables {
        if let Some(Value::String(valor)) = r["env"].as_object_mut().and_then(|e| e.remove(*nombre)) {
            let valor = Zeroizing::new(valor);
            cmd.env(nombre, &*valor);
        }
    }
    Err(format!("No se pudo iniciar {forja}: {}", cmd.exec().kind()))
}
