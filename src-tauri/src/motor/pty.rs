//! Terminales PTY integradas con lectura en vivo y límites por sesión.

#![forbid(unsafe_code)]

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use super::emisor::EmisorEventos;

use super::sistema;

pub const MAX_SESIONES_PTY: usize = 16;

pub const MAX_BUFFER_PTY: usize = 512 * 1024;

pub const MAX_ENTRADA_PTY: usize = 64 * 1024;

pub const CAPACIDAD_COLA_ENTRADA: usize = 64;

pub const PRESUPUESTO_ENTRADA_PTY: usize = 256 * 1024;
pub const MSG_TERMINAL_SATURADA: &str = "Terminal saturada: el proceso en primer plano no está consumiendo entrada.";

const VENTANA_COALESCENCIA: Duration = Duration::from_millis(16);

pub const MAX_LOTE_EMISION: usize = 32 * 1024;

pub const UMBRAL_INUNDACION_PTY: usize = 256 * 1024;

const INTERVALO_TRUNCADO: Duration = Duration::from_millis(250);
const COLS_DEFECTO: u16 = 120;
const ROWS_DEFECTO: u16 = 32;

#[derive(Deserialize, Serialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpcionesPty {
    pub cwd: String,
    pub comando: Option<String>,
    pub args: Option<Vec<String>>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub hilo: Option<String>,
    #[serde(skip_serializing)]
    pub hilo_token: Option<String>,
    pub puerto_gestor: Option<u16>,

    pub origen: Option<String>,
}

pub fn clamp_dimension(v: Option<u16>, defecto: u16) -> u16 {
    match v {
        None | Some(0) => defecto,
        Some(x) => x.clamp(2, 500),
    }
}

#[derive(Default)]
pub(crate) struct DecodificadorUtf8 {
    pendiente: Vec<u8>,
}

impl DecodificadorUtf8 {
    pub(crate) fn alimentar(&mut self, bytes: &[u8]) -> String {
        self.pendiente.extend_from_slice(bytes);
        let mut out = String::with_capacity(self.pendiente.len());
        let mut resto: &[u8] = &self.pendiente;
        loop {
            match std::str::from_utf8(resto) {
                Ok(s) => {
                    out.push_str(s);
                    resto = &[];
                    break;
                }
                Err(e) => {
                    let valido = e.valid_up_to();

                    out.push_str(std::str::from_utf8(&resto[..valido]).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            resto = &resto[valido + n..];
                        }
                        None => {
                            resto = &resto[valido..];
                            break;
                        }
                    }
                }
            }
        }
        self.pendiente = resto.to_vec();
        out
    }
}

pub(crate) struct BufferAnillo {
    texto: String,
    max: usize,
    total: u64,
}

impl BufferAnillo {
    pub(crate) fn nuevo(max: usize) -> Self {
        Self { texto: String::new(), max, total: 0 }
    }

    pub(crate) fn anexar(&mut self, s: &str) {
        self.total += s.len() as u64;
        if s.len() >= self.max {
            let mut ini = s.len() - self.max;
            while !s.is_char_boundary(ini) {
                ini += 1;
            }
            self.texto.clear();
            self.texto.push_str(&s[ini..]);
            return;
        }
        self.texto.push_str(s);
        if self.texto.len() > self.max {
            let mut corte = self.texto.len() - self.max;
            while !self.texto.is_char_boundary(corte) {
                corte += 1;
            }
            self.texto.drain(..corte);
        }
    }

    pub(crate) fn texto(&self) -> &str {
        &self.texto
    }

    pub(crate) fn seq_bytes(&self) -> u64 {
        self.total
    }

    pub(crate) fn seq_inicio(&self) -> u64 {
        self.total - self.texto.len() as u64
    }

    pub(crate) fn desde(&self, desde_seq: u64) -> (&str, bool) {
        let ini = self.seq_inicio();
        if desde_seq < ini {
            return (&self.texto, true);
        }
        let mut off = ((desde_seq - ini) as usize).min(self.texto.len());
        while !self.texto.is_char_boundary(off) {
            off += 1;
        }
        (&self.texto[off..], false)
    }

    pub(crate) fn tramo_desde(&self, desde_seq: u64) -> (&str, u64, bool) {
        let (t, truncado) = self.desde(desde_seq);
        (t, self.total - t.len() as u64, truncado)
    }
}

pub fn limpiar_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    let mut cr_pendiente = false;
    while let Some(c) = it.next() {
        match c {
            '\u{1b}' => match it.next() {
                Some('[') => {
                    for x in it.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&x) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(x) = it.next() {
                        if x == '\u{07}' {
                            break;
                        }
                        if x == '\u{1b}' && it.peek() == Some(&'\\') {
                            it.next();
                            break;
                        }
                    }
                }
                Some('P' | 'X' | '^' | '_') => {
                    while let Some(x) = it.next() {
                        if x == '\u{07}' {
                            break;
                        }
                        if x == '\u{1b}' && it.peek() == Some(&'\\') {
                            it.next();
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%' | ' ') => {
                    it.next();
                }
                _ => {}
            },
            '\u{9b}' => {
                for x in it.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&x) {
                        break;
                    }
                }
            }
            '\r' => {
                if it.peek() == Some(&'\n') {
                    continue;
                }
                cr_pendiente = true;
            }
            '\n' => {
                cr_pendiente = false;
                out.push('\n');
            }
            '\u{08}' => {
                if !out.ends_with('\n') {
                    out.pop();
                }
            }
            '\t' => {
                aplicar_cr(&mut out, &mut cr_pendiente);
                out.push('\t');
            }
            x if x.is_control() => {}
            x => {
                aplicar_cr(&mut out, &mut cr_pendiente);
                out.push(x);
            }
        }
    }
    out
}

fn aplicar_cr(out: &mut String, cr_pendiente: &mut bool) {
    if *cr_pendiente {
        let ini_linea = out.rfind('\n').map(|i| i + 1).unwrap_or(0);
        out.truncate(ini_linea);
        *cr_pendiente = false;
    }
}

struct IdentidadMcp {
    conv_id: String,
    huella: [u8; 32],
}

struct Sesion {
    id: String,
    pid: Option<u32>,
    cwd: String,
    comando: String,
    hilo: Option<String>,
    chat_id: Option<String>,
    identidad_mcp: Option<IdentidadMcp>,
    dims: Mutex<(u16, u16)>,
    creado_ms: u64,
    master: Mutex<Box<dyn MasterPty + Send>>,

    entrada: Mutex<Option<mpsc::SyncSender<Vec<u8>>>>,

    pendiente: Arc<AtomicUsize>,

    escritor_vivo: Arc<AtomicBool>,
    hijo: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    buffer: Arc<Mutex<BufferAnillo>>,
    vivo: Arc<AtomicBool>,
    codigo_salida: Arc<Mutex<Option<i64>>>,
}

#[derive(Default)]
pub struct MotorPty {
    sesiones: Mutex<HashMap<String, Arc<Sesion>>>,

    en_vuelo: AtomicUsize,
    sig: AtomicU64,

    auth: Mutex<Option<Arc<super::auth::MotorAuth>>>,
}

fn ahora_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn texto_seguro(s: &str, campo: &str) -> Result<(), String> {
    if s.contains('\0') {
        return Err(format!("{campo} contiene un byte nulo"));
    }
    Ok(())
}

fn resolver_comando(comando: Option<&str>, entorno: &HashMap<String, String>) -> Result<(PathBuf, Vec<String>), String> {
    match comando.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => {
            texto_seguro(c, "comando")?;
            if c.contains('\n') || c.contains('\r') {
                return Err("comando contiene saltos de línea".into());
            }
            if c.contains('/') {
                let p = Path::new(c);
                if !p.is_absolute() {
                    return Err(format!("El comando «{c}» debe ser una ruta absoluta o un binario del PATH"));
                }
                if !p.is_file() {
                    return Err(format!("No existe el ejecutable «{c}»"));
                }
                Ok((p.to_path_buf(), Vec::new()))
            } else {
                let p = sistema::ruta_bin(c).ok_or_else(|| format!("No encontré «{c}» instalado en este Mac"))?;
                Ok((p, Vec::new()))
            }
        }
        None => {
            let shell = entorno
                .get("SHELL")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_file())
                .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
            Ok((shell, vec!["-l".into()]))
        }
    }
}

fn entorno_base() -> HashMap<String, String> {
    #[cfg(test)]
    {
        std::env::vars().collect()
    }
    #[cfg(not(test))]
    {
        sistema::entorno().clone()
    }
}

fn bloqueada(auth: &Option<Arc<super::auth::MotorAuth>>) -> bool {
    auth.as_ref().map(|a| a.esta_bloqueada()).unwrap_or(false)
}

impl MotorPty {
    pub fn fijar_auth(&self, auth: Option<Arc<super::auth::MotorAuth>>) {
        *self.auth.lock().unwrap_or_else(|e| e.into_inner()) = auth;
    }

    fn sesion(&self, sesion_id: &str) -> Result<Arc<Sesion>, String> {
        self.sesiones
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sesion_id)
            .cloned()
            .ok_or_else(|| format!("No existe la sesión de terminal «{sesion_id}»"))
    }

    pub fn abrir(&self, app: &EmisorEventos, opts: OpcionesPty) -> Result<Value, String> {
        self.abrir_alojada(app, opts, None, |_, _| {})
    }

    pub(crate) fn abrir_alojada(
        &self, app: &EmisorEventos, opts: OpcionesPty, dueno: Option<&super::daemon::MetaHilo>,
        registrar: impl FnOnce(&str, u32),
    ) -> Result<Value, String> {
        let chat_id = dueno.and_then(|m| m.chat_id.clone()).filter(|id| !id.is_empty());
        let identidad_mcp = dueno.zip(opts.hilo_token.as_deref()).map(|(meta, token)| IdentidadMcp {
            conv_id: meta.conv_id.clone(),
            huella: Sha256::digest(token).into(),
        });

        let mut cupo = CupoPty::reservar(self)?;
        texto_seguro(&opts.cwd, "cwd")?;
        let cwd_norm = sistema::normalizar_ruta(&opts.cwd);
        let cwd = std::fs::canonicalize(&cwd_norm).map_err(|_| format!("La carpeta «{}» no existe", opts.cwd))?;
        if !cwd.is_dir() {
            return Err(format!("«{}» no es una carpeta", cwd.display()));
        }
        let mut entorno = entorno_base();
        let (programa, mut args) = resolver_comando(opts.comando.as_deref(), &entorno)?;
        if let Some(extra) = &opts.args {
            for a in extra {
                texto_seguro(a, "argumento")?;
            }
            args.extend(extra.iter().cloned());
        }
        let cols = clamp_dimension(opts.cols, COLS_DEFECTO);
        let rows = clamp_dimension(opts.rows, ROWS_DEFECTO);

        let local_bin = sistema::home().join(".local/bin").to_string_lossy().into_owned();
        let path = match entorno.get("PATH") {
            Some(p) if !p.split(':').any(|x| x == local_bin) => format!("{local_bin}:{p}"),
            Some(p) => p.clone(),
            None => format!("{local_bin}:/usr/bin:/bin:/usr/sbin:/sbin"),
        };
        entorno.insert("PATH".into(), path);
        entorno.insert("TERM".into(), "xterm-256color".into());
        entorno.insert("COLORTERM".into(), "truecolor".into());
        for k in ["GESTOR_HILO", "GESTOR_HILO_TOKEN", "GESTOR_PUERTO", "GESTOR_SALA_TOKEN"] {
            entorno.remove(k);
        }
        if let Some(p) = opts.puerto_gestor {
            entorno.insert("GESTOR_PUERTO".into(), p.to_string());
        }
        if let Some(h) = opts.hilo.as_deref().filter(|h| !h.trim().is_empty()) {
            texto_seguro(h, "hilo")?;
            entorno.insert("GESTOR_HILO".into(), h.to_owned());
            if let Some(t) = opts.hilo_token.as_deref().filter(|t| !t.trim().is_empty()) {
                texto_seguro(t, "hilo_token")?;
                entorno.insert("GESTOR_HILO_TOKEN".into(), t.to_owned());
            }
        }

        let _apertura = APERTURA_PTY.lock().unwrap_or_else(|e| e.into_inner());
        let sistema_pty = native_pty_system();
        let par = sistema_pty
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| format!("No se pudo abrir la PTY: {e}"))?;
        let mut cmd = CommandBuilder::new(&programa);
        cmd.args(&args);
        cmd.cwd(&cwd);
        cmd.env_clear();
        for (k, v) in &entorno {
            if !k.is_empty() && !k.contains('=') && !k.contains('\0') && !v.contains('\0') {
                cmd.env(k, v);
            }
        }
        let hijo = par.slave.spawn_command(cmd).map_err(|e| format!("No se pudo lanzar «{}»: {e}", programa.display()))?;

        drop(par.slave);
        let pid = hijo.process_id();
        drop(_apertura);
        let lector = par.master.try_clone_reader().map_err(|e| e.to_string())?;
        let escritor = par.master.take_writer().map_err(|e| e.to_string())?;
        let (tx_entrada, rx_entrada) = mpsc::sync_channel::<Vec<u8>>(CAPACIDAD_COLA_ENTRADA);
        let pendiente = Arc::new(AtomicUsize::new(0));
        let escritor_vivo = Arc::new(AtomicBool::new(true));

        let n = self.sig.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("pty_{}_{n}", ahora_ms());
        let comando_txt = std::iter::once(programa.to_string_lossy().into_owned())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let sesion = Arc::new(Sesion {
            id: id.clone(),
            pid,
            cwd: cwd.to_string_lossy().into_owned(),
            comando: comando_txt.clone(),
            hilo: opts.hilo.clone().filter(|h| !h.trim().is_empty()),
            chat_id,
            identidad_mcp,
            dims: Mutex::new((cols, rows)),
            creado_ms: ahora_ms(),
            master: Mutex::new(par.master),
            entrada: Mutex::new(Some(tx_entrada)),
            pendiente: pendiente.clone(),
            escritor_vivo: escritor_vivo.clone(),
            hijo: Arc::new(Mutex::new(hijo)),
            buffer: Arc::new(Mutex::new(BufferAnillo::nuevo(MAX_BUFFER_PTY))),
            vivo: Arc::new(AtomicBool::new(true)),
            codigo_salida: Arc::new(Mutex::new(None)),
        });
        {
            let mut mapa = self.sesiones.lock().unwrap_or_else(|e| e.into_inner());
            mapa.insert(id.clone(), sesion.clone());
            cupo.confirmar();
        }
        if let Some(pid) = pid {
            registrar(&id, pid);
        }
        lanzar_escritor(&id, escritor, rx_entrada, pendiente, escritor_vivo);
        let auth = self.auth.lock().unwrap_or_else(|e| e.into_inner()).clone();
        lanzar_lector(app.clone(), auth, sesion.clone(), lector);

        let origen = opts.origen.as_deref().unwrap_or("ui");
        auditar(
            "info",
            "pty_abierta",
            if origen == "mcp" { "mcp" } else { "usuario" },
            "abierta",
            json!({
                "sesionId": id,
                "origen": origen,
                "cwd": sesion.cwd,
                "comando": super::telemetria::sanitizar_texto_telemetria(&comando_txt),
                "pid": pid,
                "hilo": sesion.hilo,
            }),
        );
        Ok(json!({
            "sesionId": id,
            "pid": pid,
            "cwd": sesion.cwd,
            "comando": comando_txt,
            "cols": cols,
            "rows": rows,
        }))
    }

    pub(super) fn identidad_mcp(&self, huella: &[u8]) -> Option<(String, String)> {
        self.sesiones.lock().unwrap_or_else(|e| e.into_inner()).values().find_map(|s| {
            let identidad = s.identidad_mcp.as_ref()?;
            let hilo = s.hilo.as_ref()?;
            (s.vivo.load(Ordering::Acquire) && super::flujos_v2::ct_eq(&identidad.huella, huella))
                .then(|| (hilo.clone(), identidad.conv_id.clone()))
        })
    }

    pub(super) fn autorizar_sesion_mcp(&self, id: &str, hilo: &str, conv_id: &str) -> Result<(), String> {
        let s = self.sesion(id)?;
        if s.hilo.as_deref() == Some(hilo) && s.identidad_mcp.as_ref().is_some_and(|i| i.conv_id == conv_id) {
            Ok(())
        } else {
            Err("[Seguridad] Esa terminal no la abrió este chat.".into())
        }
    }

    pub fn escribir(&self, sesion_id: &str, datos: &str, origen: &str) -> Result<Value, String> {
        if datos.len() > MAX_ENTRADA_PTY {
            return Err(format!("Entrada demasiado larga ({} bytes; máx. {MAX_ENTRADA_PTY})", datos.len()));
        }
        let s = self.sesion(sesion_id)?;
        if !s.vivo.load(Ordering::SeqCst) {
            return Err(format!("La terminal «{sesion_id}» ya terminó"));
        }
        if !datos.is_empty() {
            let n = datos.len();

            let mut actual = s.pendiente.load(Ordering::SeqCst);
            let reservado = loop {
                if actual + n > PRESUPUESTO_ENTRADA_PTY {
                    break false;
                }
                match s.pendiente.compare_exchange_weak(actual, actual + n, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => break true,
                    Err(v) => actual = v,
                }
            };
            if !reservado {
                return Err(MSG_TERMINAL_SATURADA.into());
            }
            let envio = {
                let tx = s.entrada.lock().unwrap_or_else(|e| e.into_inner());
                match tx.as_ref() {
                    Some(tx) => tx.try_send(datos.as_bytes().to_vec()),
                    None => Err(mpsc::TrySendError::Disconnected(Vec::new())),
                }
            };
            if let Err(e) = envio {
                s.pendiente.fetch_sub(n, Ordering::SeqCst);
                return Err(match e {
                    mpsc::TrySendError::Full(_) => MSG_TERMINAL_SATURADA.into(),
                    mpsc::TrySendError::Disconnected(_) => format!("La terminal «{sesion_id}» ya no acepta entrada"),
                });
            }
        }
        if origen == "mcp" {
            auditar(
                "info",
                "pty_entrada_mcp",
                "mcp",
                "enviado",
                json!({
                    "sesionId": sesion_id,
                    "actor": "mcp",
                    "bytes": datos.len(),
                    "enter": datos.contains('\r') || datos.contains('\n'),
                }),
            );
        }
        Ok(json!({ "ok": true, "sesionId": sesion_id, "bytes": datos.len() }))
    }

    pub fn redimensionar(&self, sesion_id: &str, cols: u16, rows: u16) -> Result<Value, String> {
        let s = self.sesion(sesion_id)?;
        let cols = clamp_dimension(Some(cols), COLS_DEFECTO);
        let rows = clamp_dimension(Some(rows), ROWS_DEFECTO);
        s.master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| e.to_string())?;
        *s.dims.lock().unwrap_or_else(|e| e.into_inner()) = (cols, rows);
        Ok(json!({ "ok": true, "sesionId": sesion_id, "cols": cols, "rows": rows }))
    }

    pub fn capturar(&self, sesion_id: &str, ultimas_lineas: Option<usize>, limpiar_ansi_salida: bool) -> Result<Value, String> {
        let s = self.sesion(sesion_id)?;
        let (bruto, seq_fin) = {
            let b = s.buffer.lock().unwrap_or_else(|e| e.into_inner());
            (b.texto().to_owned(), b.seq_bytes())
        };
        let texto = if limpiar_ansi_salida { limpiar_ansi(&bruto) } else { bruto };
        let n = ultimas_lineas.unwrap_or(200).clamp(1, 5000);
        let lineas: Vec<&str> = texto.lines().collect();
        let ini = lineas.len().saturating_sub(n);
        let recorte = lineas[ini..].join("\n");
        Ok(json!({
            "sesionId": sesion_id,
            "vivo": s.vivo.load(Ordering::SeqCst),
            "texto": recorte,
            "lineas": lineas.len() - ini,
            "bytes": recorte.len(),
            "codigoSalida": *s.codigo_salida.lock().unwrap_or_else(|e| e.into_inner()),
            "seqFin": seq_fin,
        }))
    }

    pub fn capturar_desde(&self, sesion_id: &str, desde_seq: Option<u64>, ultimas_lineas: Option<usize>, limpiar_ansi_salida: bool) -> Result<Value, String> {
        let Some(desde) = desde_seq else {
            return self.capturar(sesion_id, ultimas_lineas, limpiar_ansi_salida);
        };
        let s = self.sesion(sesion_id)?;
        let (bruto, truncado, seq_inicio, seq_fin) = {
            let b = s.buffer.lock().unwrap_or_else(|e| e.into_inner());
            let (t, ini, trunc) = b.tramo_desde(desde);
            (t.to_owned(), trunc, ini, b.seq_bytes())
        };
        let texto = if limpiar_ansi_salida { limpiar_ansi(&bruto) } else { bruto };
        Ok(json!({
            "sesionId": sesion_id,
            "vivo": s.vivo.load(Ordering::SeqCst),
            "texto": texto,
            "bytes": texto.len(),
            "seqInicio": seq_inicio,
            "seqFin": seq_fin,
            "truncado": truncado,
            "codigoSalida": *s.codigo_salida.lock().unwrap_or_else(|e| e.into_inner()),
        }))
    }

    pub fn cerrar_de_hilo(&self, hilo: &str, actor: &str) -> usize {
        if hilo.trim().is_empty() {
            return 0;
        }
        let ids: Vec<String> = self
            .sesiones
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|s| s.hilo.as_deref() == Some(hilo))
            .map(|s| s.id.clone())
            .collect();
        ids.iter().filter(|id| self.cerrar(id, actor).is_ok()).count()
    }

    pub fn cerrar_de_hilo_salvo_relevo(&self, hilo: &str, conservar_terminales: Option<bool>, actor: &str) -> usize {
        if conservar_terminales.unwrap_or(false) {
            return 0;
        }
        self.cerrar_de_hilo(hilo, actor)
    }

    pub(super) fn listar_de_chat(&self, actor: &super::daemon::MetaHilo) -> Value {
        let mapa = self.sesiones.lock().unwrap_or_else(|e| e.into_inner());
        let Some(chat_id) = actor.chat_id.as_deref().filter(|id| !id.is_empty()) else {
            return json!({"sesiones":[]});
        };
        let mut sesiones: Vec<_> = mapa.values()
            .filter(|s| s.chat_id.as_deref() == Some(chat_id)).collect();
        sesiones.sort_by_key(|s| s.creado_ms);
        json!({"sesiones":sesiones.into_iter().map(|s| {
            let (cols, rows) = *s.dims.lock().unwrap_or_else(|e| e.into_inner());
            json!({"sesionId":s.id,"vivo":s.vivo.load(Ordering::Acquire),
                "cols":cols,"rows":rows,"creadoMs":s.creado_ms})
        }).collect::<Vec<_>>()})
    }

    pub fn listar(&self) -> Value {
        let mapa = self.sesiones.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<&Arc<Sesion>> = mapa.values().collect();
        v.sort_by_key(|s| s.creado_ms);
        Value::Array(
            v.into_iter()
                .map(|s| {
                    let (cols, rows) = *s.dims.lock().unwrap_or_else(|e| e.into_inner());
                    json!({
                        "sesionId": s.id,
                        "pid": s.pid,
                        "cwd": s.cwd,
                        "comando": s.comando,
                        "vivo": s.vivo.load(Ordering::SeqCst),
                        "escritorVivo": s.escritor_vivo.load(Ordering::SeqCst),
                        "entradaPendienteBytes": s.pendiente.load(Ordering::SeqCst),
                        "seqBytes": s.buffer.lock().unwrap_or_else(|e| e.into_inner()).seq_bytes(),
                        "hilo": s.hilo,
                        "cols": cols,
                        "rows": rows,
                        "creadoMs": s.creado_ms,
                    })
                })
                .collect(),
        )
    }

    pub fn cerrar(&self, sesion_id: &str, origen: &str) -> Result<Value, String> {
        let s = self
            .sesiones
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(sesion_id)
            .ok_or_else(|| format!("No existe la sesión de terminal «{sesion_id}»"))?;

        s.entrada.lock().unwrap_or_else(|e| e.into_inner()).take();
        terminar_sesion(&s);
        let actor = match origen {
            "mcp" => "mcp",
            "sistema" => "sistema",
            _ => "usuario",
        };
        auditar(
            "info",
            "pty_cerrada",
            actor,
            "cerrada",
            json!({ "sesionId": sesion_id, "pid": s.pid, "origen": actor }),
        );
        Ok(json!({ "ok": true, "sesionId": sesion_id }))
    }

    pub fn cerrar_todo(&self) -> usize {
        let todas: Vec<String> = self.sesiones.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        todas.iter().filter(|id| self.cerrar(id, "sistema").is_ok()).count()
    }
}

static APERTURA_PTY: Mutex<()> = Mutex::new(());

struct CupoPty<'a> {
    motor: &'a MotorPty,
    vigente: bool,
}

impl<'a> CupoPty<'a> {
    fn reservar(motor: &'a MotorPty) -> Result<Self, String> {
        let mapa = motor.sesiones.lock().unwrap_or_else(|e| e.into_inner());
        if mapa.len() + motor.en_vuelo.load(Ordering::SeqCst) >= MAX_SESIONES_PTY {
            return Err(format!(
                "Límite de {MAX_SESIONES_PTY} terminales simultáneas alcanzado: cierra alguna antes de abrir otra."
            ));
        }
        motor.en_vuelo.fetch_add(1, Ordering::SeqCst);
        drop(mapa);
        Ok(Self { motor, vigente: true })
    }

    fn confirmar(&mut self) {
        if self.vigente {
            self.vigente = false;
            self.motor.en_vuelo.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for CupoPty<'_> {
    fn drop(&mut self) {
        if self.vigente {
            let _mapa = self.motor.sesiones.lock().unwrap_or_else(|e| e.into_inner());
            self.motor.en_vuelo.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn auditar(severidad: &str, accion: &str, actor: &str, resultado: &str, detalle: Value) {
    #[cfg(test)]
    AUDITORIA_PTY_TEST.with(|c| c.borrow_mut().push((accion.to_owned(), actor.to_owned(), detalle.clone())));
    super::bitacora::seguridad(severidad, "pty", accion, actor, resultado, detalle);
}

#[cfg(test)]
thread_local! {
    static AUDITORIA_PTY_TEST: std::cell::RefCell<Vec<(String, String, Value)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn terminar_sesion(s: &Sesion) {
    terminar_sesion_con(s, &mut |pid, senal| {
        let _ = super::confinamiento::killpg_grupo(pid, senal);
    });
}

fn terminar_sesion_con(s: &Sesion, enviar_senal: &mut dyn FnMut(u32, i32)) {
    let mut hijo = s.hijo.lock().unwrap_or_else(|e| e.into_inner());
    let ya_termino = matches!(hijo.try_wait(), Ok(Some(_)));
    if ya_termino {
        s.vivo.store(false, Ordering::SeqCst);
        return;
    }
    if let Some(pid) = s.pid {
        enviar_senal(pid, libc::SIGHUP);
        let limite = Instant::now() + Duration::from_millis(150);
        let mut salio = false;
        while !salio && Instant::now() < limite {
            salio = matches!(hijo.try_wait(), Ok(Some(_)));
            if !salio {
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        enviar_senal(pid, libc::SIGKILL);
    }
    if !matches!(hijo.try_wait(), Ok(Some(_))) {
        let _ = hijo.kill();
        let limite = Instant::now() + Duration::from_millis(500);
        while Instant::now() < limite && !matches!(hijo.try_wait(), Ok(Some(_))) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    s.vivo.store(false, Ordering::SeqCst);
}

fn lanzar_escritor(
    id: &str,
    mut escritor: Box<dyn Write + Send>,
    rx: mpsc::Receiver<Vec<u8>>,
    pendiente: Arc<AtomicUsize>,
    vivo: Arc<AtomicBool>,
) {
    let vivo_fallo = vivo.clone();
    let r = std::thread::Builder::new().name(format!("pty-escritor-{id}")).spawn(move || {
        while let Ok(bloque) = rx.recv() {
            let n = bloque.len();
            let ok = escritor.write_all(&bloque).and_then(|_| escritor.flush()).is_ok();
            pendiente.fetch_sub(n, Ordering::SeqCst);
            if !ok {
                break;
            }
        }
        vivo.store(false, Ordering::SeqCst);
    });
    if r.is_err() {
        vivo_fallo.store(false, Ordering::SeqCst);
    }
}

struct TrozoPty {
    texto: String,
    ini: u64,
    fin: u64,
}

fn recortar_cola(s: &mut String, max: usize) {
    if s.len() > max {
        let mut corte = s.len() - max;
        while !s.is_char_boundary(corte) {
            corte += 1;
        }
        s.drain(..corte);
    }
}

fn lanzar_lector(app: EmisorEventos, auth: Option<Arc<super::auth::MotorAuth>>, s: Arc<Sesion>, mut lector: Box<dyn Read + Send>) {
    let (tx, rx) = mpsc::channel::<TrozoPty>();
    let buffer = s.buffer.clone();
    std::thread::Builder::new()
        .name(format!("pty-lector-{}", s.id))
        .spawn(move || {
            let mut dec = DecodificadorUtf8::default();
            let mut buf = [0u8; 16 * 1024];
            loop {
                match lector.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let txt = dec.alimentar(&buf[..n]);
                        if txt.is_empty() {
                            continue;
                        }
                        let (ini, fin) = {
                            let mut b = buffer.lock().unwrap_or_else(|e| e.into_inner());
                            let ini = b.seq_bytes();
                            b.anexar(&txt);
                            (ini, b.seq_bytes())
                        };
                        if tx.send(TrozoPty { texto: txt, ini, fin }).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        })
        .ok();

    let sesion_id = s.id.clone();
    let hijo = s.hijo.clone();
    let vivo = s.vivo.clone();
    let codigo = s.codigo_salida.clone();
    std::thread::Builder::new()
        .name(format!("pty-emisor-{sesion_id}"))
        .spawn(move || {
            use mpsc::RecvTimeoutError as E;
            let mut seq: u64 = 0;
            let emitir = |datos: &str, ini: u64, fin: u64, truncado: bool, seq: &mut u64| {
                if datos.is_empty() || bloqueada(&auth) {
                    return;
                }
                *seq += 1;
                let mut v = json!({ "sesionId": sesion_id, "datos": datos, "seq": *seq, "seqInicio": ini, "seqFin": fin });
                if truncado {
                    v["truncado"] = json!(true);
                }
                let _ = app.emit("pty_salida", v);
            };

            let emitir_lote = |lote: &str, ini: u64, seq: &mut u64| {
                let mut off = 0usize;
                while off < lote.len() {
                    let mut fin = (off + MAX_LOTE_EMISION).min(lote.len());
                    while !lote.is_char_boundary(fin) {
                        fin -= 1;
                    }
                    emitir(&lote[off..fin], ini + off as u64, ini + fin as u64, false, seq);
                    off = fin;
                }
            };
            let mut rafaga: usize = 0;

            let mut inundacion: Option<(String, u64, Instant)> = None;
            let mut desconectado = false;
            while !desconectado {
                let r = if rafaga > 0 || inundacion.is_some() {
                    rx.recv_timeout(VENTANA_COALESCENCIA)
                } else {
                    rx.recv().map_err(|_| E::Disconnected)
                };
                let t = match r {
                    Ok(t) => t,
                    Err(e) => {
                        if let Some((cola, fin, _)) = inundacion.take() {
                            emitir(&cola, fin - cola.len() as u64, fin, true, &mut seq);
                        }
                        rafaga = 0;
                        desconectado = matches!(e, E::Disconnected);
                        continue;
                    }
                };
                if let Some((cola, fin, ultimo)) = inundacion.as_mut() {
                    cola.push_str(&t.texto);
                    *fin = t.fin;
                    recortar_cola(cola, MAX_LOTE_EMISION);
                    if ultimo.elapsed() >= INTERVALO_TRUNCADO {
                        emitir(cola, *fin - cola.len() as u64, *fin, true, &mut seq);
                        cola.clear();
                        *ultimo = Instant::now();
                    }
                    continue;
                }
                let (mut lote, ini, mut fin) = (t.texto, t.ini, t.fin);
                let limite = Instant::now() + VENTANA_COALESCENCIA;
                while lote.len() < MAX_LOTE_EMISION {
                    let restante = limite.saturating_duration_since(Instant::now());
                    if restante.is_zero() {
                        break;
                    }
                    match rx.recv_timeout(restante) {
                        Ok(mas) => {
                            lote.push_str(&mas.texto);
                            fin = mas.fin;
                        }
                        Err(E::Timeout) => break,
                        Err(E::Disconnected) => {
                            desconectado = true;
                            break;
                        }
                    }
                }
                rafaga += lote.len();
                if rafaga > UMBRAL_INUNDACION_PTY {
                    recortar_cola(&mut lote, MAX_LOTE_EMISION);
                    if desconectado {
                        emitir(&lote, fin - lote.len() as u64, fin, true, &mut seq);
                    } else {
                        inundacion = Some((lote, fin, Instant::now()));
                    }
                } else {
                    emitir_lote(&lote, ini, &mut seq);
                }
            }

            let mut cod: Option<i64> = None;
            let limite = Instant::now() + Duration::from_secs(3);
            while Instant::now() < limite {
                let r = hijo.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
                match r {
                    Ok(Some(st)) => {
                        cod = Some(st.exit_code() as i64);
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
            *codigo.lock().unwrap_or_else(|e| e.into_inner()) = cod;
            vivo.store(false, Ordering::SeqCst);
            let _ = app.emit("pty_estado", json!({ "sesionId": sesion_id, "vivo": false, "codigoSalida": cod }));
        })
        .ok();
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::AtomicUsize;
    use tauri::Listener;

    fn app_mock(auth: Option<Arc<super::super::auth::MotorAuth>>) -> tauri::App<tauri::test::MockRuntime> {
        let mut b = tauri::test::mock_builder();
        if let Some(a) = auth {
            b = b.manage(a);
        }
        b.build(tauri::test::mock_context(tauri::test::noop_assets())).expect("app mock")
    }

    fn em(app: &tauri::App<tauri::test::MockRuntime>) -> EmisorEventos {
        EmisorEventos::desde_app(app.handle().clone())
    }

    fn tmp(etiqueta: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("indeev_pty_{etiqueta}_{}_{}", std::process::id(), ahora_ms()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn opts(cwd: &Path, comando: &str, args: &[&str]) -> OpcionesPty {
        OpcionesPty {
            cwd: cwd.to_string_lossy().into_owned(),
            comando: Some(comando.into()),
            args: Some(args.iter().map(|s| s.to_string()).collect()),
            ..Default::default()
        }
    }

    fn esperar(mut cond: impl FnMut() -> bool, ms: u64) -> bool {
        let limite = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < limite {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        cond()
    }

    fn pid_vivo(pid: u32) -> bool {
        Command::new("/bin/kill").args(["-0", &pid.to_string()]).output().map(|o| o.status.success()).unwrap_or(false)
    }

    #[test]
    fn abre_cat_escribe_captura_y_cierra_matando_el_grupo() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("cat");
        let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).expect("abrir cat");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let pid = r["pid"].as_u64().expect("pid") as u32;
        assert_eq!(r["cwd"], json!(d.to_string_lossy()));
        motor.escribir(&id, "hola\n", "ui").unwrap();
        assert!(
            esperar(|| motor.capturar(&id, None, true).unwrap()["texto"].as_str().unwrap().contains("hola"), 5000),
            "la salida de cat debe contener «hola»"
        );
        let lista = motor.listar();
        assert_eq!(lista.as_array().unwrap().len(), 1);
        assert_eq!(lista[0]["sesionId"], json!(id));
        assert!(pid_vivo(pid));
        motor.cerrar(&id, "usuario").unwrap();
        assert!(esperar(|| !pid_vivo(pid), 3000), "el proceso de la PTY debe morir al cerrar");
        assert!(motor.capturar(&id, None, false).is_err(), "sesión eliminada");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn escribir_no_bloquea_con_proceso_que_no_lee_y_reporta_saturacion() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("sleep");
        let r = motor.abrir(&em(&app), opts(&d, "/bin/sleep", &["30"])).expect("abrir sleep");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let pid = r["pid"].as_u64().expect("pid") as u32;
        let bloque = "x".repeat(MAX_ENTRADA_PTY);
        let mut saturada = false;
        let t_total = Instant::now();
        for i in 0..(PRESUPUESTO_ENTRADA_PTY / MAX_ENTRADA_PTY + 8) {
            let t = Instant::now();
            let res = motor.escribir(&id, &bloque, "mcp");
            let dt = t.elapsed();

            assert!(dt < Duration::from_millis(250), "escribir #{i} tardó {dt:?} (debe retornar sin bloquear)");
            if let Err(e) = res {
                assert_eq!(e, MSG_TERMINAL_SATURADA, "único error admitido");
                saturada = true;
                break;
            }
        }
        assert!(saturada, "64 KB × n sobre un `sleep` que no lee debe saturar el presupuesto acotado");
        assert!(t_total.elapsed() < Duration::from_secs(3));

        let t = Instant::now();
        assert_eq!(motor.escribir(&id, &bloque, "ui").unwrap_err(), MSG_TERMINAL_SATURADA);
        assert!(t.elapsed() < Duration::from_millis(250));
        let s = motor.sesion(&id).unwrap();
        assert!(s.pendiente.load(Ordering::SeqCst) <= PRESUPUESTO_ENTRADA_PTY, "presupuesto respetado");
        assert!(pid_vivo(pid));
        let t = Instant::now();
        motor.cerrar(&id, "mcp").unwrap();
        assert!(t.elapsed() < Duration::from_secs(5), "cerrar no queda colgado por el escritor bloqueado");
        assert!(esperar(|| !pid_vivo(pid), 3000), "el `sleep` debe morir al cerrar");
        assert!(esperar(|| !s.escritor_vivo.load(Ordering::SeqCst), 5000), "el hilo escritor debe terminar tras cerrar");
        assert!(motor.escribir(&id, "z", "ui").is_err(), "sesión eliminada");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn tomar_auditoria() -> Vec<(String, String, Value)> {
        AUDITORIA_PTY_TEST.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }

    #[test]
    fn cerrar_no_envia_senales_al_grupo_si_el_proceso_ya_termino() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("m12");
        let r = motor.abrir(&em(&app), opts(&d, "/usr/bin/true", &[])).expect("abrir true");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        assert!(esperar(|| !motor.capturar(&id, Some(1), false).unwrap()["vivo"].as_bool().unwrap(), 10_000), "true debe terminar");
        let s = motor.sesion(&id).unwrap();
        let mut senales: Vec<(u32, i32)> = Vec::new();
        terminar_sesion_con(&s, &mut |pid, sig| senales.push((pid, sig)));
        assert!(senales.is_empty(), "proceso ya terminado ⇒ 0 señales al grupo, se enviaron {senales:?}");
        motor.cerrar(&id, "usuario").unwrap();

        let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).expect("abrir cat");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let pid = r["pid"].as_u64().unwrap() as u32;
        let s = motor.sesion(&id).unwrap();
        let mut senales: Vec<(u32, i32)> = Vec::new();
        terminar_sesion_con(&s, &mut |p, sig| {
            senales.push((p, sig));
            let _ = super::super::confinamiento::killpg_grupo(p, sig);
        });
        assert_eq!(senales, vec![(pid, libc::SIGHUP), (pid, libc::SIGKILL)], "proceso vivo ⇒ SIGHUP + SIGKILL al grupo");
        assert!(esperar(|| !pid_vivo(pid), 3000));
        motor.cerrar(&id, "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn escribir_mcp_no_registra_el_texto_tecleado_en_la_bitacora() {
        let soporte = sistema::SoporteAislado::nuevo("pty_teclado");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("m13");
        let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).unwrap();
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let _ = tomar_auditoria();
        let secreto = "SuperClaveInteractiva123!\r";
        motor.escribir(&id, secreto, "mcp").unwrap();
        let eventos = tomar_auditoria();
        let entrada = eventos.iter().find(|(a, _, _)| a == "pty_entrada_mcp").expect("evento pty_entrada_mcp auditado");
        assert_eq!(entrada.1, "mcp");
        assert_eq!(entrada.2["bytes"], json!(secreto.len()));
        assert_eq!(entrada.2["enter"], json!(true));
        assert_eq!(entrada.2["sesionId"], json!(id));
        let todo = serde_json::to_string(&eventos.iter().map(|(a, b, c)| json!([a, b, c])).collect::<Vec<_>>()).unwrap();
        assert!(!todo.contains("SuperClave"), "el texto tecleado no se audita: {todo}");

        let dir = soporte.dir.join("bitacora_teclado");
        let b = super::super::bitacora::MotorBitacora::con_rutas(dir.join("telemetria.db"), dir.join("logs"), 1024 * 1024);
        for (accion, actor, detalle) in &eventos {
            b.registrar_seguridad("info", "pty", accion, actor, "ok", detalle);
        }
        let consulta = b.consultar(&super::super::bitacora::FiltroBitacoraInput { limite: Some(500), ..Default::default() }).unwrap();
        let texto = consulta.to_string();
        assert!(texto.contains("pty_entrada_mcp"), "{texto}");
        assert!(!texto.contains("SuperClave"), "secreto en la tabla de auditoría: {texto}");
        let jsonl = std::fs::read_to_string(b.ruta_jsonl()).unwrap_or_default();
        assert!(jsonl.contains("pty_entrada_mcp") && !jsonl.contains("SuperClave"), "secreto en el JSONL");
        motor.cerrar(&id, "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn salida_con_seq_contiguo_y_capturar_desde_rehidrata() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let eventos: Arc<Mutex<Vec<Value>>> = Arc::default();
        let ev = eventos.clone();
        app.listen_any("pty_salida", move |e| {
            if let Ok(v) = serde_json::from_str::<Value>(e.payload()) {
                ev.lock().unwrap().push(v);
            }
        });
        let motor = MotorPty::default();
        let d = tmp("m14seq");
        let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).unwrap();
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let texto_ev = |evs: &[Value]| evs.iter().map(|v| v["datos"].as_str().unwrap_or("").to_owned()).collect::<String>();
        motor.escribir(&id, "marca-uno\n", "ui").unwrap();
        assert!(esperar(|| texto_ev(&eventos.lock().unwrap()).matches("marca-uno").count() >= 2, 5000), "eco + salida de cat");
        std::thread::sleep(Duration::from_millis(100));
        let seq1 = eventos.lock().unwrap().last().unwrap()["seqFin"].as_u64().expect("seqFin en pty_salida");
        assert_eq!(motor.capturar(&id, None, false).unwrap()["seqFin"].as_u64(), Some(seq1), "capturar expone el mismo seqFin");
        motor.escribir(&id, "marca-dos\n", "ui").unwrap();
        assert!(esperar(|| texto_ev(&eventos.lock().unwrap()).matches("marca-dos").count() >= 2, 5000));
        std::thread::sleep(Duration::from_millis(100));
        let c = motor.capturar_desde(&id, Some(seq1), None, true).unwrap();
        let t = c["texto"].as_str().unwrap();
        assert!(t.contains("marca-dos") && !t.contains("marca-uno"), "sólo lo posterior a seq1: {t:?}");
        assert_eq!(c["truncado"], json!(false));
        assert_eq!(c["seqInicio"].as_u64(), Some(seq1));
        assert!(motor.capturar_desde(&id, Some(0), None, true).unwrap()["texto"].as_str().unwrap().contains("marca-uno"));
        assert!(motor.capturar_desde(&id, None, None, true).unwrap()["seqFin"].is_u64(), "sin desde_seq ⇒ capturar");

        let evs = eventos.lock().unwrap().clone();
        let mut previo = 0u64;
        for v in &evs {
            let (ini, fin) = (v["seqInicio"].as_u64().unwrap(), v["seqFin"].as_u64().unwrap());
            assert_eq!(ini, previo, "seq contiguo: {v}");
            assert_eq!((fin - ini) as usize, v["datos"].as_str().unwrap().len());
            assert!(v.get("truncado").is_none());
            previo = fin;
        }

        let mut ring = BufferAnillo::nuevo(10);
        ring.anexar("0123456789abcdefghij0123456789");
        assert_eq!(ring.seq_bytes(), 30);
        assert_eq!(ring.desde(0), ("0123456789", true));
        assert_eq!(ring.desde(25), ("56789", false));
        assert_eq!(ring.desde(99), ("", false));
        motor.cerrar(&id, "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inundacion_de_3_mb_emite_solo_el_tramo_final_truncado() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let eventos: Arc<Mutex<Vec<Value>>> = Arc::default();
        let fin_ev = Arc::new(AtomicBool::new(false));
        {
            let ev = eventos.clone();
            app.listen_any("pty_salida", move |e| {
                if let Ok(v) = serde_json::from_str::<Value>(e.payload()) {
                    ev.lock().unwrap().push(v);
                }
            });
            let f = fin_ev.clone();
            app.listen_any("pty_estado", move |_| f.store(true, Ordering::SeqCst));
        }
        let motor = MotorPty::default();
        let d = tmp("m14flood");
        let total = 3_000_000usize;
        let script = format!("$|=1; print \"x\" x {total}; select(undef,undef,undef,0.4); print \"\\nFIN-RAFAGA\\n\"");
        let r = motor.abrir(&em(&app), opts(&d, "/usr/bin/perl", &["-e", &script])).expect("perl en PTY");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        assert!(esperar(|| fin_ev.load(Ordering::SeqCst), 30_000), "perl debe terminar");
        std::thread::sleep(Duration::from_millis(100));
        let evs = eventos.lock().unwrap().clone();
        let emitidos: usize = evs.iter().map(|v| v["datos"].as_str().unwrap_or("").len()).sum();
        assert!(evs.iter().any(|v| v["truncado"] == json!(true)), "la inundación emite el tramo final truncado");
        assert!(emitidos < total / 3, "IPC acotado: {emitidos} bytes emitidos de {total}");
        assert!(evs.len() < 200, "sin cientos de eventos: {}", evs.len());
        for v in &evs {
            let (ini, fin) = (v["seqInicio"].as_u64().unwrap(), v["seqFin"].as_u64().unwrap());
            let n = v["datos"].as_str().unwrap().len();
            assert!(n <= MAX_LOTE_EMISION && (fin - ini) as usize == n, "{ini}..{fin} vs {n}");
        }
        let ultimo = evs.last().unwrap();
        assert!(ultimo["datos"].as_str().unwrap().contains("FIN-RAFAGA"), "la salida tras la pausa se emite completa");
        let c = motor.capturar(&id, Some(3), false).unwrap();
        assert_eq!(ultimo["seqFin"], c["seqFin"], "la UI puede rehidratar desde el último seqFin");
        assert!(c["seqFin"].as_u64().unwrap() >= total as u64);
        assert!(motor.sesion(&id).unwrap().buffer.lock().unwrap().texto().len() <= MAX_BUFFER_PTY);
        motor.cerrar(&id, "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tope_de_16_sesiones_es_atomico_bajo_concurrencia() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("concurrencia");
        let barrera = std::sync::Barrier::new(40);
        let resultados: Vec<Result<Value, String>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..40)
                .map(|_| {
                    let h = em(&app);
                    let (motor, barrera, d) = (&motor, &barrera, &d);
                    sc.spawn(move || {
                        barrera.wait();
                        motor.abrir(&h, opts(d, "/bin/cat", &[]))
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let ok = resultados.iter().filter(|r| r.is_ok()).count();
        assert_eq!(ok, MAX_SESIONES_PTY, "exactamente 16 abiertas");
        for e in resultados.iter().filter_map(|r| r.as_ref().err()) {
            assert!(e.contains("Límite de 16"), "{e}");
        }
        assert_eq!(motor.listar().as_array().unwrap().len(), MAX_SESIONES_PTY);
        assert_eq!(motor.en_vuelo.load(Ordering::SeqCst), 0, "sin reservas colgadas");
        assert_eq!(motor.cerrar_todo(), MAX_SESIONES_PTY);

        for _ in 0..(MAX_SESIONES_PTY + 4) {
            assert!(motor.abrir(&em(&app), opts(&d.join("no-existe"), "/bin/cat", &[])).is_err());
        }
        assert_eq!(motor.en_vuelo.load(Ordering::SeqCst), 0);
        let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).expect("cupo libre tras fallos");
        motor.cerrar(r["sesionId"].as_str().unwrap(), "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cerrar_de_hilo_cierra_solo_las_terminales_de_ese_chat() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("dehilo");
        let abrir_en = |hilo: &str| {
            let mut o = opts(&d, "/bin/cat", &[]);
            o.hilo = Some(hilo.into());
            motor.abrir(&em(&app), o).unwrap()["pid"].as_u64().unwrap() as u32
        };
        let (a1, a2, b1) = (abrir_en("hilo-A"), abrir_en("hilo-A"), abrir_en("hilo-B"));
        let _ = tomar_auditoria();
        assert_eq!(motor.cerrar_de_hilo("", "sistema"), 0);
        assert_eq!(motor.cerrar_de_hilo("hilo-inexistente", "sistema"), 0);
        assert_eq!(motor.cerrar_de_hilo("hilo-A", "sistema"), 2);
        let cerradas: Vec<_> = tomar_auditoria().into_iter().filter(|(a, _, _)| a == "pty_cerrada").collect();
        assert_eq!(cerradas.len(), 2);
        assert!(cerradas.iter().all(|(_, actor, det)| actor == "sistema" && det["origen"] == "sistema"));
        let lista = motor.listar();
        assert_eq!(lista.as_array().unwrap().len(), 1);
        assert_eq!(lista[0]["hilo"], json!("hilo-B"));
        assert!(esperar(|| !pid_vivo(a1) && !pid_vivo(a2), 3000));
        assert!(pid_vivo(b1));
        assert_eq!(motor.cerrar_todo(), 1);
        assert!(esperar(|| !pid_vivo(b1), 3000));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn relevo_conserva_terminales_del_hilo_y_cierre_normal_las_cierra() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("relevo");
        let abrir_en = |hilo: &str| {
            let mut o = opts(&d, "/bin/cat", &[]);
            o.hilo = Some(hilo.into());
            motor.abrir(&em(&app), o).unwrap()["pid"].as_u64().unwrap() as u32
        };
        let (a1, a2) = (abrir_en("hilo-R"), abrir_en("hilo-R"));
        assert_eq!(motor.cerrar_de_hilo_salvo_relevo("hilo-R", Some(true), "sistema"), 0, "relevo: no cierra");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(motor.listar().as_array().unwrap().len(), 2);
        assert!(pid_vivo(a1) && pid_vivo(a2), "las terminales del relevo siguen vivas");
        assert_eq!(motor.cerrar_de_hilo_salvo_relevo("hilo-R", Some(false), "sistema"), 2, "Some(false) cierra");
        assert!(esperar(|| !pid_vivo(a1) && !pid_vivo(a2), 3000));
        let b = abrir_en("hilo-R");
        assert_eq!(motor.cerrar_de_hilo_salvo_relevo("hilo-R", None, "sistema"), 1, "None cierra");
        assert!(esperar(|| !pid_vivo(b), 3000));
        assert!(motor.listar().as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tramo_desde_es_exacto_en_bytes_crudos_y_reporta_truncado() {
        let mut ring = BufferAnillo::nuevo(64);
        let a = "prompt$ ls\r\n";
        let b = "\x1b[1;32mverde\x1b[0m\r\nlínea\rsobre\n";
        ring.anexar(a);
        let seq = ring.seq_bytes();
        ring.anexar(b);

        assert_eq!(ring.tramo_desde(seq), (b, seq, false));
        assert_eq!(ring.tramo_desde(0), (format!("{a}{b}").as_str(), 0, false));
        assert_eq!(ring.tramo_desde(ring.seq_bytes()), ("", ring.seq_bytes(), false));

        let en_i = seq + b.find('í').unwrap() as u64 + 1;
        let (t, ini, tr) = ring.tramo_desde(en_i);
        assert!(!tr);
        assert_eq!(ini + t.len() as u64, ring.seq_bytes());
        assert!(t.starts_with("nea"));

        let mut chico = BufferAnillo::nuevo(8);
        chico.anexar("0123456789\x1b[0mABCD");
        let inicio = chico.seq_inicio();
        assert!(inicio > 3);
        assert_eq!(chico.tramo_desde(3), ("\x1b[0mABCD", inicio, true));
        assert_eq!(inicio, chico.seq_bytes() - 8);
    }

    #[test]
    fn cerrar_mata_descendientes_del_grupo() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("grupo");
        let marca = format!("31.{}{}", std::process::id(), 3);
        let r = motor.abrir(&em(&app), opts(&d, "/bin/sh", &["-c", &format!("/bin/sleep {marca} & wait")])).unwrap();
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let hay_sleep = || {
            !Command::new("/usr/bin/pgrep").args(["-f", &format!("sleep {marca}")]).output().unwrap().stdout.is_empty()
        };
        assert!(esperar(hay_sleep, 3000), "el nieto sleep debe arrancar");
        motor.cerrar(&id, "usuario").unwrap();
        assert!(esperar(|| !hay_sleep(), 3000), "killpg debe matar al nieto del grupo");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn clamp_dimensiones_cwd_inexistente_y_comandos_invalidos() {
        assert_eq!(clamp_dimension(Some(0), 120), 120);
        assert_eq!(clamp_dimension(Some(1), 120), 2);
        assert_eq!(clamp_dimension(Some(10_000), 120), 500);
        assert_eq!(clamp_dimension(None, 32), 32);
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("clamp");
        let mut o = opts(&d, "/bin/cat", &[]);
        o.cols = Some(0);
        o.rows = Some(10_000);
        let r = motor.abrir(&em(&app), o).expect("dimensiones extremas no causan pánico");
        assert_eq!((r["cols"].as_u64(), r["rows"].as_u64()), (Some(120), Some(500)));
        let id = r["sesionId"].as_str().unwrap().to_owned();
        let rr = motor.redimensionar(&id, 10_000, 1).unwrap();
        assert_eq!((rr["cols"].as_u64(), rr["rows"].as_u64()), (Some(500), Some(2)));
        assert!(motor.redimensionar(&id, 0, 0).is_ok());
        motor.cerrar(&id, "usuario").unwrap();

        let e = motor.abrir(&em(&app), opts(&d.join("no-existe"), "/bin/cat", &[])).unwrap_err();
        assert!(e.contains("no existe"), "{e}");
        assert!(motor.abrir(&em(&app), opts(&d, "/bin/no_existe_pty", &[])).is_err());
        assert!(motor.abrir(&em(&app), opts(&d, "bin/cat", &[])).is_err(), "ruta relativa con / rechazada");
        assert!(motor.abrir(&em(&app), opts(&d, "/bin/cat\nrm", &[])).is_err());
        assert!(motor.abrir(&em(&app), opts(&d, "/bin/cat", &["a\0b"])).is_err());
        assert!(motor.escribir("pty_inexistente", "x", "ui").is_err());
        assert!(motor.listar().as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn limite_de_16_sesiones_y_cerrar_todo() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("limite");
        let mut pids = Vec::new();
        for _ in 0..MAX_SESIONES_PTY {
            let r = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).expect("abrir dentro del límite");
            pids.push(r["pid"].as_u64().unwrap() as u32);
        }
        let e = motor.abrir(&em(&app), opts(&d, "/bin/cat", &[])).unwrap_err();
        assert!(e.contains("Límite de 16"), "{e}");
        assert_eq!(motor.cerrar_todo(), MAX_SESIONES_PTY);
        assert!(motor.listar().as_array().unwrap().is_empty());
        for p in pids {
            assert!(esperar(|| !pid_vivo(p), 3000), "pid {p} debe morir con cerrar_todo");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn decodificador_y_ring_buffer_no_parten_utf8_en_rafagas_grandes() {
        let unidad = "ñ😀a";
        let fuente: String = unidad.repeat(1_600_000 / unidad.len() + 1);
        assert!(fuente.len() > 1_500_000);
        let bytes = fuente.as_bytes();
        let mut dec = DecodificadorUtf8::default();
        let mut ring = BufferAnillo::nuevo(MAX_BUFFER_PTY);
        let mut reconstruido = 0usize;
        for trozo in bytes.chunks(4093) {
            let t = dec.alimentar(trozo);
            assert!(!t.contains('\u{FFFD}'), "ninguna secuencia válida se rompe entre lecturas");
            reconstruido += t.len();
            ring.anexar(&t);
            assert!(ring.texto().len() <= MAX_BUFFER_PTY);
        }
        assert_eq!(reconstruido, bytes.len(), "todos los bytes decodificados");
        assert!(ring.texto().len() <= MAX_BUFFER_PTY && ring.texto().len() > MAX_BUFFER_PTY - 8);
        assert!(fuente.ends_with(ring.texto()), "el ring conserva la cola exacta");

        let mut d2 = DecodificadorUtf8::default();
        assert_eq!(d2.alimentar(&[b'a', 0xff, b'b']), "a\u{FFFD}b");
        assert_eq!(d2.alimentar(&[0xc3]), "", "secuencia incompleta se retiene");
        assert_eq!(d2.alimentar(&[0xb1]), "ñ");

        let mut r2 = BufferAnillo::nuevo(10);
        r2.anexar("ññññññññ");
        assert!(r2.texto().len() <= 10 && r2.texto().chars().all(|c| c == 'ñ'));
    }

    #[test]
    fn rafaga_real_mayor_a_1_5_mb_por_la_pty_queda_acotada() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("rafaga");
        let r = motor
            .abrir(&em(&app), opts(&d, "/usr/bin/perl", &["-CO", "-e", "print \"ñ😀\" x 300000; print \"\\nFIN\\n\""]))
            .expect("perl en PTY");
        let id = r["sesionId"].as_str().unwrap().to_owned();
        assert!(
            esperar(|| !motor.capturar(&id, Some(1), false).unwrap()["vivo"].as_bool().unwrap(), 15_000),
            "perl debe terminar"
        );
        let c = motor.capturar(&id, Some(5000), false).unwrap();
        let texto = c["texto"].as_str().unwrap();
        assert!(texto.contains("FIN"), "la cola llega completa");
        let bruto_len = motor.sesion(&id).unwrap().buffer.lock().unwrap().texto().len();
        assert!(bruto_len <= MAX_BUFFER_PTY, "ring acotado: {bruto_len}");
        assert!(!texto.contains('\u{FFFD}'), "sin UTF-8 partido");
        motor.cerrar(&id, "usuario").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn limpiar_ansi_elimina_csi_osc_dcs_y_aplica_cr() {
        assert_eq!(limpiar_ansi("\u{1b}[1;31mrojo\u{1b}[0m normal"), "rojo normal");
        assert_eq!(limpiar_ansi("\u{1b}]0;titulo\u{07}hola"), "hola");
        assert_eq!(limpiar_ansi("\u{1b}]8;;https://x\u{1b}\\enlace\u{1b}]8;;\u{1b}\\"), "enlace");
        assert_eq!(limpiar_ansi("\u{1b}[2J\u{1b}[H\u{1b}[?25lpantalla\u{1b}[?25h"), "pantalla");
        assert_eq!(limpiar_ansi("\u{1b}Pq#0;1;2\u{1b}\\ok"), "ok");
        assert_eq!(limpiar_ansi("\u{1b}(Bascii\u{1b}7\u{1b}8"), "ascii");
        assert_eq!(limpiar_ansi("linea1\r\nlinea2\r\n"), "linea1\nlinea2\n");
        assert_eq!(limpiar_ansi("progreso 10%\rprogreso 99%\n"), "progreso 99%\n");
        assert_eq!(limpiar_ansi("abc\u{08}d"), "abd");
        assert_eq!(limpiar_ansi("fin\r"), "fin", "un \\r final sin texto posterior no borra la línea");
        assert_eq!(limpiar_ansi("ñandú 😀 \u{1b}[32m✓\u{1b}[0m"), "ñandú 😀 ✓");
    }

    #[test]
    fn eventos_salida_y_estado_y_silencio_con_boveda_bloqueada() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let d = tmp("eventos");

        let app = app_mock(None);
        let salidas = Arc::new(Mutex::new(String::new()));
        let estado = Arc::new(Mutex::new(None::<Value>));
        {
            let s2 = salidas.clone();
            app.listen_any("pty_salida", move |e| {
                if let Ok(v) = serde_json::from_str::<Value>(e.payload()) {
                    s2.lock().unwrap().push_str(v["datos"].as_str().unwrap_or(""));
                }
            });
            let e2 = estado.clone();
            app.listen_any("pty_estado", move |e| {
                *e2.lock().unwrap() = serde_json::from_str::<Value>(e.payload()).ok();
            });
        }
        let motor = MotorPty::default();
        let r = motor.abrir(&em(&app), opts(&d, "/bin/echo", &["hola-evento"])).unwrap();
        let id = r["sesionId"].as_str().unwrap().to_owned();
        assert!(esperar(|| estado.lock().unwrap().is_some(), 5000), "pty_estado emitido al terminar");
        let est = estado.lock().unwrap().clone().unwrap();
        assert_eq!(est["sesionId"], json!(id));
        assert_eq!(est["vivo"], json!(false));
        assert_eq!(est["codigoSalida"], json!(0));
        assert!(salidas.lock().unwrap().contains("hola-evento"));
        motor.cerrar_todo();

        let auth = super::super::auth::para_test_bloqueada_en(d.join("boveda"));
        assert!(auth.esta_bloqueada());
        let app2 = app_mock(Some(auth.clone()));
        let n_salidas = Arc::new(AtomicUsize::new(0));
        let fin = Arc::new(AtomicBool::new(false));
        {
            let n2 = n_salidas.clone();
            app2.listen_any("pty_salida", move |_| {
                n2.fetch_add(1, Ordering::SeqCst);
            });
            let f2 = fin.clone();
            app2.listen_any("pty_estado", move |_| f2.store(true, Ordering::SeqCst));
        }
        let motor2 = MotorPty::default();
        motor2.fijar_auth(Some(auth));
        let r2 = motor2.abrir(&em(&app2), opts(&d, "/bin/echo", &["secreto-bloqueado"])).unwrap();
        let id2 = r2["sesionId"].as_str().unwrap().to_owned();
        assert!(esperar(|| fin.load(Ordering::SeqCst), 5000));
        assert_eq!(n_salidas.load(Ordering::SeqCst), 0, "sin pty_salida con la bóveda bloqueada");
        assert!(motor2.capturar(&id2, None, true).unwrap()["texto"].as_str().unwrap().contains("secreto-bloqueado"));
        motor2.cerrar_todo();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn entorno_inyecta_term_hilo_y_local_bin() {
        let _s = sistema::SoporteAislado::nuevo("pty");
        let app = app_mock(None);
        let motor = MotorPty::default();
        let d = tmp("entorno");
        let mut o = opts(&d, "/usr/bin/env", &[]);
        o.hilo = Some("hilo-pty-1".into());
        o.hilo_token = Some("tok-pty-1".into());
        o.puerto_gestor = Some(4242);
        let r = motor.abrir(&em(&app), o).unwrap();
        let id = r["sesionId"].as_str().unwrap().to_owned();
        assert!(esperar(|| !motor.capturar(&id, Some(1), false).unwrap()["vivo"].as_bool().unwrap(), 5000));
        let t = motor.capturar(&id, Some(5000), true).unwrap()["texto"].as_str().unwrap().to_owned();
        for esperado in [
            "TERM=xterm-256color",
            "COLORTERM=truecolor",
            "GESTOR_HILO=hilo-pty-1",
            "GESTOR_HILO_TOKEN=tok-pty-1",
            "GESTOR_PUERTO=4242",
        ] {
            assert!(t.contains(esperado), "falta {esperado} en el entorno");
        }
        let local_bin = sistema::home().join(".local/bin").to_string_lossy().into_owned();
        assert!(t.lines().any(|l| l.starts_with("PATH=") && l.contains(&local_bin)), "~/.local/bin en PATH");
        motor.cerrar_todo();
        let _ = std::fs::remove_dir_all(&d);
    }
}
