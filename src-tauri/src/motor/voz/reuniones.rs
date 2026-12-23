//! Reuniones cifradas: audio, tramos y participantes.

use super::*;
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIA: &[u8] = b"INDENC01";
pub(in crate::motor) const SELLO: &str = "v1-protegido";
const MAX_UNIDAD: usize = 128 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DestinoReunion {
    MisNotas,
    Proyecto { ruta: PathBuf },
}
#[derive(Clone, Serialize, Deserialize)]
struct Proyecto {
    canonica: PathBuf,
    dispositivo: u64,
    inodo: u64,
}

impl Proyecto {
    fn identificar(ruta: &Path) -> Resultado<Self> {
        if !ruta.is_absolute() {
            return Err(ErrorVoz::nuevo("PROYECTO_NO_DISPONIBLE"));
        }
        let no_disponible = |_| ErrorVoz::nuevo("PROYECTO_NO_DISPONIBLE");
        let canonica = fs::canonicalize(ruta).map_err(no_disponible)?;
        let meta = fs::metadata(&canonica).map_err(no_disponible)?;
        if !meta.is_dir() {
            return Err(ErrorVoz::nuevo("PROYECTO_NO_DISPONIBLE"));
        }
        Ok(Self {
            canonica,
            dispositivo: meta.dev(),
            inodo: meta.ino(),
        })
    }
    fn coincide(&self, ruta: &Path) -> bool {
        Self::identificar(ruta).is_ok_and(|actual| {
            actual.canonica == self.canonica
                && actual.dispositivo == self.dispositivo
                && actual.inodo == self.inodo
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EstadoReunion {
    Borrador,
    Grabando,
    Pausada,
    Interrumpida,
    Guardada,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Inicio {
    operacion: String,
    motor: MotorSolicitado,
    idioma: String,
    sesion: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Renombrado {
    operacion: String,
    titulo_sha256: [u8; 32],
    revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Ficha {
    reunion: String,
    titulo: String,
    creada: u64,
    actualizada: u64,
    destino: DestinoReunion,
    proyecto: Option<Proyecto>,
    participantes: Vec<String>,
    estado: EstadoReunion,
    muestras: u64,
    fragmentos: u64,
    parcial: bool,
    revision: u64,
    motivo: Option<String>,
    inicio: Option<Inicio>,
    #[serde(default)]
    renombrado: Option<Renombrado>,
}

impl Drop for Ficha {
    fn drop(&mut self) {
        self.titulo.zeroize();
        self.participantes.zeroize();
    }
}

impl Ficha {
    fn proyecto_disponible(&self) -> Option<bool> {
        match &self.destino {
            DestinoReunion::MisNotas => None,
            DestinoReunion::Proyecto { ruta } => {
                Some(self.proyecto.as_ref().is_some_and(|p| p.coincide(ruta)))
            }
        }
    }

    fn coincide_destino(&self, destino: &DestinoReunion) -> bool {
        match destino {
            DestinoReunion::MisNotas => self.destino == *destino,
            DestinoReunion::Proyecto { ruta } => {
                self.proyecto_disponible() == Some(true)
                    && self.proyecto.as_ref().is_some_and(|p| p.coincide(ruta))
            }
        }
    }

    fn resumen(&self) -> Value {
        let mut v = json!({
            "reunionId":self.reunion,"titulo":self.titulo,"creadaMs":self.creada,
            "actualizadaMs":self.actualizada,"destino":self.destino,"estado":self.estado,
        });
        if let Some(disponible) = self.proyecto_disponible() {
            v["proyectoDisponible"] = json!(disponible);
        }
        v
    }

    fn detalle(&self) -> Value {
        let mut ficha = self.resumen();
        let duracion = self.muestras * 1000 / MUESTRAS_SEGUNDO as u64;
        let audio = if self.parcial {
            "parcial"
        } else if self.estado == EstadoReunion::Grabando {
            "en_curso"
        } else if self.fragmentos > 0 {
            "completo"
        } else {
            "sin_audio"
        };
        ficha["duracionMs"] = json!(duracion);
        ficha["participantes"] = json!(self.participantes);
        ficha["audio"] = json!({"estado":audio,"fragmentos":self.fragmentos,"duracionMs":duracion});
        ficha["minuta"] = json!({"estado":"pendiente"});
        ficha["revision"] = json!(self.revision);
        if let Some(motivo) = &self.motivo {
            ficha["motivo"] = json!(motivo);
        }
        ficha
    }

    fn actualizar(&mut self, estado: EstadoReunion, motivo: Option<&str>) {
        self.estado = estado;
        self.actualizada = ahora_ms();
        self.revision += 1;
        self.motivo = motivo.map(str::to_owned);
    }

    fn acuse(&self) -> Value {
        json!({"reunionId":self.reunion,"estado":self.estado,"revision":self.revision})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Crear {
    titulo: String,
    participantes: Vec<String>,
    destino: Option<DestinoReunion>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Renombrar {
    reunion_id: String,
    operacion_id: Option<String>,
    titulo: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AcuseRenombrar {
    reunion_id: String,
    titulo: String,
    revision: u64,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    actualizada_ms: u64,
    reunion_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Listar {
    buscar: Option<String>,
    destino: Option<DestinoReunion>,
    cursor: Option<Cursor>,
    limite: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Participantes {
    buscar: Option<String>,
    limite: Option<usize>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReunionId {
    reunion_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Tramos {
    reunion_id: String,
    desde: u64,
    limite: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LeerAudio {
    reunion_id: String,
    indice: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AudioPicos {
    reunion_id: String,
    columnas: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HuecoAudio {
    desde_ms: u64,
    hasta_ms: u64,
}

struct PicoAudio {
    columnas: Vec<u8>,
    huecos: Vec<HuecoAudio>,
    total: u64,
    hasta: u64,
    exceso_huecos: bool,
}

impl PicoAudio {
    fn nuevo(columnas: u64, total: u64) -> Self {
        Self {
            columnas: vec![0; columnas.clamp(1, 2048) as usize],
            huecos: vec![],
            total,
            hasta: 0,
            exceso_huecos: false,
        }
    }

    fn ms(muestras: u64) -> u64 {
        muestras / (MUESTRAS_SEGUNDO as u64 / 1000)
    }

    fn hueco_hasta(&mut self, fin: u64) {
        const MAX_INTERVALOS: usize = 8192;
        if fin > self.hasta {
            let desde_ms = Self::ms(self.hasta);
            let hasta_ms = fin.div_ceil(MUESTRAS_SEGUNDO as u64 / 1000);
            if let Some(h) = self.huecos.last_mut().filter(|h| h.hasta_ms >= desde_ms) {
                h.hasta_ms = hasta_ms;
            } else if self.huecos.len() < MAX_INTERVALOS {
                self.huecos.push(HuecoAudio { desde_ms, hasta_ms });
            } else {
                self.exceso_huecos = true;
            }
        }
        self.hasta = self.hasta.max(fin);
    }

    fn agregar(&mut self, inicio: u64, pcm: &[u8]) {
        let fin = inicio.saturating_add(pcm.len() as u64 / 2);
        if inicio < self.hasta || fin > self.total {
            return;
        }
        self.hueco_hasta(inicio);
        let n = self.columnas.len() as u128;
        for (i, par) in pcm.chunks_exact(2).enumerate() {
            let dato = i16::from_le_bytes([par[0], par[1]]).unsigned_abs() as u32;
            let columna = (u128::from(inicio + i as u64) * n / u128::from(self.total)) as usize;
            let pico = ((dato * 255 + 16_384) / 32_768) as u8;
            self.columnas[columna] = self.columnas[columna].max(pico);
        }
        self.hasta = fin;
    }

    fn concluir(mut self) -> Resultado<Value> {
        self.hueco_hasta(self.total);
        if self.exceso_huecos {
            return Err(ErrorVoz::nuevo("LIMITE_HUECOS"));
        }
        Ok(json!({"picos":self.columnas,"duracionMs":Self::ms(self.total),"huecos":self.huecos}))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reanudar {
    reunion_id: String,
    operacion_id: String,
    motor: MotorSolicitado,
    idioma: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Pausar {
    reunion_id: String,
    sesion_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Guardar {
    reunion_id: String,
    operacion_id: String,
}

#[derive(Clone)]
pub(super) struct Almacen {
    raiz: PathBuf,
    auth: AuthAlmacen,
}

#[derive(Clone)]
enum AuthAlmacen {
    App(Arc<MotorAuth>),
    Daemon { dek: Option<Arc<Zeroizing<[u8; 32]>>>, protegido: bool },
}

impl AuthAlmacen {
    fn cifrar_bytes_nivel1(&self, etiqueta: &str, datos: &[u8]) -> std::result::Result<Vec<u8>, String> {
        match self {
            Self::App(a) => a.cifrar_bytes_nivel1(etiqueta, datos),
            Self::Daemon { dek, .. } => MotorAuth::cifrar_con_dek(dek.as_deref().ok_or("DAEMON_LOCKED")?, etiqueta, datos),
        }
    }

    fn descifrar_bytes_nivel1(&self, etiqueta: &str, datos: &[u8]) -> std::result::Result<Vec<u8>, String> {
        match self {
            Self::App(a) => a.descifrar_bytes_nivel1(etiqueta, datos),
            Self::Daemon { dek, .. } => MotorAuth::descifrar_con_dek(dek.as_deref().ok_or("DAEMON_LOCKED")?, etiqueta, datos),
        }
    }
}
pub(super) struct ReunionActiva {
    ficha: Ficha,
    cola: Zeroizing<Vec<i16>>,
    muestras_previas: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fragmento {
    reunion_id: String,
    indice: u64,
    sesion_id: String,
    inicio_muestra: u64,
    muestras: u64,
    formato: String,
}

fn ahora_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn io_error(e: io::Error) -> ErrorVoz {
    match (e.kind(), e.raw_os_error()) {
        (_, Some(libc::ENOSPC)) => ErrorVoz::nuevo("SIN_ESPACIO"),
        (io::ErrorKind::NotFound, _) => ErrorVoz::nuevo("REUNION_NO_ENCONTRADA"),
        _ => ErrorVoz::nuevo("ESCRITURA"),
    }
}
fn ilegible() -> ErrorVoz {
    ErrorVoz::nuevo("REUNION_ILEGIBLE")
}

fn dir_privado(dir: &Path) -> Resultado<()> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => sincronizar(dir.parent().ok_or_else(ilegible)?),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => exigir_dir(dir),
        Err(e) => Err(io_error(e)),
    }
}
fn exigir_dir(dir: &Path) -> Resultado<()> {
    let m = fs::symlink_metadata(dir).map_err(io_error)?;
    if m.is_dir() && m.permissions().mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(ilegible())
    }
}
fn sincronizar(dir: &Path) -> Resultado<()> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(io_error)
}
fn escribir(ruta: &Path, datos: &[u8]) -> Resultado<()> {
    let dir = ruta.parent().ok_or_else(ilegible)?;
    exigir_dir(dir)?;
    if fs::metadata(dir).map_err(io_error)?.permissions().mode() & 0o200 == 0 {
        return Err(ErrorVoz::nuevo("ESCRITURA"));
    }
    let tmp = dir.join(format!(".{}.tmp", id_nuevo()?));
    let mut archivo = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(io_error)?;
    let r = (|| {
        archivo.write_all(datos).map_err(io_error)?;
        archivo.sync_all().map_err(io_error)?;
        fs::rename(&tmp, ruta).map_err(io_error)?;
        sincronizar(dir)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn leer(ruta: &Path) -> Resultado<Zeroizing<Vec<u8>>> {
    let archivo = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(ruta)
        .map_err(io_error)?;
    let meta = archivo.metadata().map_err(io_error)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > MAX_UNIDAD as u64 {
        return Err(ilegible());
    }
    let mut salida = Zeroizing::new(Vec::new());
    archivo
        .take(MAX_UNIDAD as u64 + 1)
        .read_to_end(&mut salida)
        .map_err(io_error)?;
    if salida.len() > MAX_UNIDAD {
        return Err(ilegible());
    }
    Ok(salida)
}

fn etiqueta(id: &str, unidad: &str) -> String {
    format!("voz/reuniones/v1/{id}/{unidad}")
}
fn unidad(clase: char, indice: u64) -> String {
    format!("{clase}-{indice:020}")
}
fn indice_unidad(nombre: &str, clase: char) -> Option<u64> {
    let (c, n) = nombre.split_once('-')?;
    if !c.starts_with(clase) || c.len() != 1 || n.len() != 20 {
        return None;
    }
    n.parse().ok()
}

pub(in crate::motor) fn renombrar_mcp(
    base: &Path, id: &str, nombre: &str, cwd: &str, claves: crate::motor::cobertura_mcp::Claves<'_>,
) -> std::result::Result<Value, String> {
    use crate::motor::cobertura_mcp::Claves;
    let auth = match claves {
        Claves::App(a) => AuthAlmacen::App(Arc::clone(a)),
        Claves::Daemon { dek, protegido } => AuthAlmacen::Daemon {
            dek: dek.map(|d| Arc::new(Zeroizing::new(*d))), protegido,
        },
    };
    let almacen = Almacen { raiz: base.join("reuniones"), auth };
    let no_visible = "Reunión guardada no visible para este chat.";
    let _lock = almacen.cerrojo_ficha(id).map_err(|_| no_visible)?;
    let mut ficha = almacen.cargar_ficha(id).map_err(|_| no_visible)?;
    if ficha.estado != EstadoReunion::Guardada || !Path::new(cwd).is_absolute()
        || !ficha.coincide_destino(&DestinoReunion::Proyecto { ruta: PathBuf::from(cwd) })
    {
        return Err(no_visible.into());
    }
    let (acuse, _) = almacen.renombrar_ficha(&mut ficha, Renombrar {
        reunion_id: id.into(), operacion_id: None, titulo: nombre.into(),
    }).map_err(|e| e.codigo)?;
    serde_json::to_value(acuse).map_err(|e| e.to_string())
}

impl Almacen {
    fn cerrojo_ficha(&self, id: &str) -> Resultado<File> {
        crate::motor::sistema::cerrojo_estado(&self.ruta(id)?, ".ficha.lock")
            .map_err(|_| ErrorVoz::nuevo("ESCRITURA"))
    }

    fn renombrar_ficha(&self, ficha: &mut Ficha, args: Renombrar) -> Resultado<(AcuseRenombrar, bool)> {
        use sha2::{Digest, Sha256};
        let Renombrar {
            reunion_id,
            operacion_id,
            titulo,
        } = args;
        let titulo = Zeroizing::new(titulo);
        if titulo.trim().is_empty() || titulo.len() > 1024 {
            return Err(ErrorVoz::nuevo("FICHA_INVALIDA"));
        }
        let operacion = match operacion_id {
            Some(id) if identificador_valido(&id) => id,
            Some(_) => return Err(ErrorVoz::nuevo("OPERACION_INVALIDA")),

            None => id_nuevo()?,
        };
        let huella: [u8; 32] = Sha256::digest(titulo.as_bytes()).into();
        let previo = match &ficha.renombrado {
            Some(actual) if actual.operacion == operacion => Some(actual.clone()),
            _ => match self.abrir_json::<Renombrado>(&reunion_id, &unidad_renombrado(&operacion))
            {
                Ok(anterior) => Some(anterior),
                Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => None,
                Err(e) => return Err(e),
            },
        };
        if let Some(previo) = previo {
            if previo.operacion != operacion || previo.titulo_sha256 != huella {
                return Err(ErrorVoz::nuevo("CONFLICTO_ID"));
            }
            return Ok((
                AcuseRenombrar {
                    reunion_id,
                    titulo: titulo.to_string(),
                    revision: previo.revision,
                },
                false,
            ));
        }

        if let Some(anterior) = &ficha.renombrado {
            self.grabar_json(
                &reunion_id,
                &unidad_renombrado(&anterior.operacion),
                anterior,
            )?;
        }
        ficha.titulo.zeroize();
        ficha.titulo = titulo.to_string();
        ficha.actualizada = ahora_ms();
        ficha.revision += 1;
        ficha.renombrado = Some(Renombrado {
            operacion,
            titulo_sha256: huella,
            revision: ficha.revision,
        });
        self.guardar_ficha(&ficha)?;
        let revision = ficha.revision;
        Ok((
            AcuseRenombrar {
                reunion_id,
                titulo: titulo.to_string(),
                revision,
            },
            true,
        ))
    }

    pub(super) fn nuevo(raiz: PathBuf, auth: Arc<MotorAuth>) -> Self {
        Self { raiz, auth: AuthAlmacen::App(auth) }
    }

    fn protegido(&self) -> Resultado<bool> {
        match &self.auth {
            AuthAlmacen::App(auth) => auth.reuniones_modo_protegido()
                .map_err(|_| ErrorVoz::nuevo("AUTH_LOCKED")),
            AuthAlmacen::Daemon { protegido, .. } => Ok(*protegido),
        }
    }

    fn raiz(&self, crear: bool) -> Resultado<()> {
        if crear {
            dir_privado(&self.raiz)?;
        } else {
            exigir_dir(&self.raiz)?;
        }
        if self.protegido()? {
            let ruta = self.raiz.join(SELLO);
            match leer(&ruta) {
                Ok(datos) => self
                    .auth
                    .descifrar_bytes_nivel1(&etiqueta("_", SELLO), &datos)
                    .map(|_| ())
                    .map_err(|_| ilegible())?,
                Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => {
                    let mut vacio = true;
                    for entrada in self.raiz.read_dir().map_err(io_error)? {
                        let nombre = entrada.map_err(io_error)?.file_name();
                        if !nombre
                            .to_str()
                            .is_some_and(|s| s.starts_with('.') && s.ends_with(".tmp"))
                        {
                            vacio = false;
                            break;
                        }
                    }
                    if !vacio {
                        return Err(ErrorVoz::nuevo("REUNIONES_MIGRACION_PENDIENTE"));
                    }
                    if crear {
                        let sello = self
                            .auth
                            .cifrar_bytes_nivel1(&etiqueta("_", SELLO), b"v1")
                            .map_err(|_| ilegible())?;
                        escribir(&ruta, &sello)?;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn ruta(&self, id: &str) -> Resultado<PathBuf> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ErrorVoz::nuevo("REUNION_NO_ENCONTRADA"));
        }
        let dir = self.raiz.join(id);
        exigir_dir(&dir)?;
        Ok(dir)
    }

    fn grabar_bytes(&self, id: &str, nombre: &str, datos: &[u8]) -> Resultado<()> {
        if datos.len() > MAX_UNIDAD - 64 {
            return Err(ErrorVoz::nuevo("LIMITE_REUNION"));
        }
        let dir = self.ruta(id)?;
        let cifrado;
        let datos = if self.protegido()? {
            cifrado = self
                .auth
                .cifrar_bytes_nivel1(&etiqueta(id, nombre), datos)
                .map_err(|_| ilegible())?;
            &cifrado
        } else {
            datos
        };
        escribir(&dir.join(nombre), datos)
    }

    fn abrir_bytes(&self, id: &str, nombre: &str) -> Resultado<Zeroizing<Vec<u8>>> {
        let bruto = leer(&self.ruta(id)?.join(nombre))?;
        if bruto.starts_with(MAGIA) {
            return self
                .auth
                .descifrar_bytes_nivel1(&etiqueta(id, nombre), &bruto)
                .map(Zeroizing::new)
                .map_err(|_| ilegible());
        }
        if self.protegido()? {
            return Err(ilegible());
        }
        Ok(bruto)
    }

    fn grabar_json(&self, id: &str, nombre: &str, valor: &impl Serialize) -> Resultado<()> {
        let datos = Zeroizing::new(serde_json::to_vec(valor).map_err(|_| ilegible())?);
        self.grabar_bytes(id, nombre, &datos)
    }

    fn abrir_json<T: DeserializeOwned>(&self, id: &str, nombre: &str) -> Resultado<T> {
        let datos = self.abrir_bytes(id, nombre)?;
        serde_json::from_slice(&datos).map_err(|_| ilegible())
    }

    fn eliminar(&self, id: &str) -> Resultado<()> {
        self.raiz(false)?;
        let dir = self.ruta(id)?;
        let retirada = self.raiz.join(format!(".{}.tmp", id_nuevo()?));
        fs::rename(&dir, &retirada).map_err(io_error)?;
        sincronizar(&self.raiz)?;

        let _ = fs::remove_dir_all(&retirada);
        self.barrer_retiradas();
        Ok(())
    }

    fn barrer_retiradas(&self) {
        let Ok(entradas) = self.raiz.read_dir() else { return };
        for entrada in entradas.flatten() {
            let nombre = entrada.file_name();
            let oculto = nombre
                .to_str()
                .is_some_and(|s| s.starts_with('.') && s.ends_with(".tmp"));
            if oculto && entrada.file_type().is_ok_and(|t| t.is_dir()) {
                let _ = fs::remove_dir_all(entrada.path());
            }
        }
    }

    fn guardar_ficha(&self, ficha: &Ficha) -> Resultado<()> {
        self.grabar_json(&ficha.reunion, "ficha", ficha)
    }

    fn cargar_ficha(&self, id: &str) -> Resultado<Ficha> {
        self.raiz(false)?;
        let ficha: Ficha = self.abrir_json(id, "ficha")?;
        if ficha.reunion != id {
            return Err(ilegible());
        }
        Ok(ficha)
    }

    fn descubrir(&self, mut recibir: impl FnMut(Ficha) -> Resultado<()>) -> Resultado<()> {
        if let Err(e) = self.raiz(false) {
            if e.codigo == "REUNION_NO_ENCONTRADA" {
                return Ok(());
            }
            return Err(e);
        }
        for entrada in self.raiz.read_dir().map_err(io_error)? {
            let entrada = entrada.map_err(io_error)?;
            if !entrada.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let id = entrada.file_name();
            let Some(id) = id.to_str() else { continue };
            match self.cargar_ficha(id) {
                Ok(ficha) => recibir(ficha)?,
                Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn unidades(&self, id: &str, clase: char, mut recibir: impl FnMut(u64)) -> Resultado<()> {
        for entrada in self.ruta(id)?.read_dir().map_err(io_error)? {
            let nombre = entrada.map_err(io_error)?.file_name();
            if let Some(i) = nombre.to_str().and_then(|n| indice_unidad(n, clase)) {
                recibir(i);
            }
        }
        Ok(())
    }

    fn ultimo_orden(&self, id: &str) -> Resultado<u64> {
        let mut orden = 0;
        self.unidades(id, 't', |i| orden = orden.max(i))?;
        Ok(orden)
    }

    fn confirmar(&self, id: &str, tramo: &Tramo) -> Resultado<()> {
        self.grabar_json(id, &unidad('t', tramo.orden), tramo)
    }

    fn tramos(&self, args: Tramos, revision: u64) -> Resultado<Value> {
        let limite = args.limite.clamp(1, 100);
        let mut pagina = BTreeSet::new();
        self.unidades(&args.reunion_id, 't', |i| {
            if i > args.desde {
                pagina.insert(i);
                if pagina.len() > limite + 1 {
                    pagina.pop_last();
                }
            }
        })?;
        let hay_mas = pagina.len() > limite;
        let mut tramos = Vec::new();
        for i in pagina.into_iter().take(limite) {
            let t: Tramo = self.abrir_json(&args.reunion_id, &unidad('t', i))?;
            if !t.definitivo
                || t.orden != i
                || t.destino
                    != (DestinoCaptura::Reunion {
                        reunion_id: args.reunion_id.clone(),
                    })
            {
                return Err(ilegible());
            }
            tramos.push(t);
        }
        Ok(json!({"tramos":tramos,"revision":revision,"hayMas":hay_mas}))
    }

    fn grabar_audio(&self, ficha: &mut Ficha, sesion: &str, pcm: &[i16]) -> Resultado<()> {
        let meta = Fragmento {
            reunion_id: ficha.reunion.clone(),
            indice: ficha.fragmentos,
            sesion_id: sesion.to_owned(),
            inicio_muestra: ficha.muestras,
            muestras: pcm.len() as u64,
            formato: "pcm_s16le_16000_mono".into(),
        };
        let cabecera = serde_json::to_vec(&meta).map_err(|_| ilegible())?;
        let mut datos = Zeroizing::new(Vec::with_capacity(4 + cabecera.len() + pcm.len() * 2));
        datos.extend_from_slice(&(cabecera.len() as u32).to_le_bytes());
        datos.extend_from_slice(&cabecera);
        for muestra in pcm {
            datos.extend_from_slice(&muestra.to_le_bytes());
        }
        self.grabar_bytes(&ficha.reunion, &unidad('a', meta.indice), &datos)?;
        ficha.fragmentos += 1;
        ficha.muestras += meta.muestras;
        Ok(())
    }

    fn abrir_audio(&self, id: &str, indice: u64) -> Resultado<(Fragmento, Vec<u8>)> {
        let datos = self
            .abrir_bytes(id, &unidad('a', indice))
            .map_err(|_| ErrorVoz::nuevo("AUDIO_INCOMPLETO"))?;
        let invalido = || ErrorVoz::nuevo("AUDIO_INCOMPLETO");
        let n = datos
            .get(..4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(invalido)? as usize;
        let cabecera = datos.get(4..4 + n).ok_or_else(invalido)?;
        let meta: Fragmento = serde_json::from_slice(cabecera).map_err(|_| invalido())?;
        let pcm = &datos[4 + n..];
        if meta.reunion_id != id
            || meta.indice != indice
            || meta.muestras == 0
            || meta.muestras > MUESTRAS_SEGUNDO as u64
            || pcm.len() != meta.muestras as usize * 2
            || meta.formato != "pcm_s16le_16000_mono"
            || !identificador_valido(&meta.sesion_id)
        {
            return Err(invalido());
        }
        Ok((meta, pcm.to_vec()))
    }

    fn recuperada(&self, mut ficha: Ficha) -> Ficha {
        if ficha.estado != EstadoReunion::Grabando {
            return ficha;
        }
        ficha.parcial = true;
        let mut max = 0;
        if self
            .unidades(&ficha.reunion, 'a', |i| max = max.max(i.saturating_add(1)))
            .is_ok()
        {
            while ficha.fragmentos < max {
                let Ok((meta, pcm)) = self.abrir_audio(&ficha.reunion, ficha.fragmentos) else {
                    break;
                };
                let _pcm = Zeroizing::new(pcm);
                if meta.inicio_muestra != ficha.muestras {
                    break;
                }
                ficha.fragmentos += 1;
                ficha.muestras += meta.muestras;
            }
        }
        ficha.actualizar(EstadoReunion::Interrumpida, Some("corte"));
        let _ = self.guardar_ficha(&ficha);
        ficha
    }
}

pub(in crate::motor) fn migrar(raiz: &Path, dek: &[u8; 32]) -> Resultado<()> {
    match exigir_dir(raiz) {
        Ok(()) => (),
        Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => return Ok(()),
        Err(e) => return Err(e),
    }
    if raiz.join(SELLO).is_file() {
        let sello = leer(&raiz.join(SELLO))?;
        let _ = MotorAuth::descifrar_con_dek(dek, &etiqueta("_", SELLO), &sello)
            .map_err(|_| ilegible())?;
        return Ok(());
    }
    for entrada in raiz.read_dir().map_err(io_error)? {
        let entrada = entrada.map_err(io_error)?;
        if !entrada.file_type().map_err(io_error)?.is_dir() {
            continue;
        }
        let dir = entrada.path();
        exigir_dir(&dir)?;
        let id = entrada.file_name();
        let id = id.to_str().ok_or_else(ilegible)?;
        for unidad in dir.read_dir().map_err(io_error)? {
            let unidad = unidad.map_err(io_error)?;
            let nombre = unidad.file_name();
            let nombre = nombre.to_str().ok_or_else(ilegible)?;
            if nombre.starts_with('.') {
                if nombre.ends_with(".tmp") {
                    fs::remove_file(unidad.path()).map_err(io_error)?;
                }
                continue;
            }
            let datos = leer(&unidad.path())?;
            let etiqueta = etiqueta(id, nombre);
            if datos.starts_with(MAGIA) {
                let _claro = Zeroizing::new(
                    MotorAuth::descifrar_con_dek(dek, &etiqueta, &datos).map_err(|_| ilegible())?,
                );
            } else {
                let cifrado =
                    MotorAuth::cifrar_con_dek(dek, &etiqueta, &datos).map_err(|_| ilegible())?;
                escribir(&unidad.path(), &cifrado)?;
            }
        }
    }
    let sello =
        MotorAuth::cifrar_con_dek(dek, &etiqueta("_", SELLO), b"v1").map_err(|_| ilegible())?;
    escribir(&raiz.join(SELLO), &sello)
}

impl ReunionActiva {
    pub(super) fn muestras_anteriores(&self) -> u64 {
        self.muestras_previas
    }
    pub(super) fn acuse(&self) -> Value {
        self.ficha.acuse()
    }

    pub(super) fn pcm(&mut self, almacen: &Almacen, sesion: &str, datos: &[i16]) -> Resultado<()> {
        let mut resto = datos;
        while !resto.is_empty() {
            let n = resto.len().min(MUESTRAS_SEGUNDO - self.cola.len());
            self.cola.extend_from_slice(&resto[..n]);
            resto = &resto[n..];
            if self.cola.len() == MUESTRAS_SEGUNDO {
                self.sellar_audio(almacen, sesion)?;
            }
        }
        Ok(())
    }
    pub(super) fn sellar_audio(&mut self, almacen: &Almacen, sesion: &str) -> Resultado<()> {
        if !self.cola.is_empty() {
            almacen.grabar_audio(&mut self.ficha, sesion, &self.cola)?;
            self.cola.zeroize();
        }
        Ok(())
    }
    pub(super) fn anotar(&self, texto: &str) -> Vec<Mencion> {
        menciones(texto, &self.ficha.participantes)
    }
    pub(super) fn confirmar(&mut self, almacen: &Almacen, tramo: &Tramo) -> Resultado<()> {
        almacen.confirmar(&self.ficha.reunion, tramo)?;
        self.ficha.revision += 1;
        Ok(())
    }
    pub(super) fn cerrar(
        &mut self,
        almacen: &Almacen,
        motivo: Option<&str>,
        guardando: bool,
        parcial: bool,
    ) -> Resultado<()> {
        let estado = if motivo.is_some() {
            EstadoReunion::Interrumpida
        } else if guardando {
            EstadoReunion::Guardada
        } else {
            EstadoReunion::Pausada
        };
        self.ficha.parcial |= parcial;
        self.ficha.actualizar(estado, motivo);
        almacen.guardar_ficha(&self.ficha)
    }
}

impl<R: Runtime> Peticion<R, AudioPicos> {
    pub(crate) async fn picos(self) -> Resultado<Value> {
        let Self { args, voz, .. } = self;
        let epoca = voz.control.lock().unwrap().epoca;
        let id = args.reunion_id;
        let (almacen, auth, id, fragmentos, muestras) = voz
            .encolar(false, move |c| {
                let (fragmentos, muestras) =
                    c.con_ficha(&id, |f| Ok((f.fragmentos, f.muestras)))?;
                Ok((c.almacen.clone(), c.auth.clone(), id, fragmentos, muestras))
            })?
            .await
            .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))??;

        tokio::task::spawn_blocking(move || {
            let vigente = || {
                if voz.control.lock().unwrap().epoca != epoca {
                    return Err(ErrorVoz::nuevo("AUTH_LOCKED"));
                }
                auth.requerir_desbloqueo()
                    .map_err(|_| ErrorVoz::nuevo("AUTH_LOCKED"))
            };
            let salida = almacen.picos(&id, args.columnas, fragmentos, muestras, vigente)?;
            Ok(salida)
        })
        .await
        .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))?
    }
}

impl Almacen {
    fn picos(
        &self,
        id: &str,
        columnas: u64,
        fragmentos: u64,
        muestras: u64,
        vigente: impl Fn() -> Resultado<()>,
    ) -> Resultado<Value> {
        let mut picos = PicoAudio::nuevo(columnas, muestras);
        for i in 0..fragmentos {
            vigente()?;
            if let Ok((meta, pcm)) = self.abrir_audio(id, i) {
                picos.agregar(meta.inicio_muestra, &Zeroizing::new(pcm));
            }
        }
        let salida = picos.concluir()?;
        vigente()?;
        Ok(salida)
    }
}

impl Controlador {
    fn activa(&self, id: &str) -> Option<&ReunionActiva> {
        self.captura
            .as_ref()?
            .reunion
            .as_ref()
            .filter(|r| r.ficha.reunion == id)
    }

    fn con_ficha<T>(&self, id: &str, f: impl FnOnce(&Ficha) -> Resultado<T>) -> Resultado<T> {
        if let Some(r) = self.activa(id) {
            return f(&r.ficha);
        }
        let ficha = self.almacen.recuperada(self.almacen.cargar_ficha(id)?);
        f(&ficha)
    }

    pub(crate) fn reunion_crear(&mut self, args: Crear, _: Emitir<'_>) -> Resultado<Value> {
        ficha_valida(&args.titulo, &args.participantes)?;
        let destino = args.destino.unwrap_or(DestinoReunion::MisNotas);
        let proyecto = match &destino {
            DestinoReunion::MisNotas => None,
            DestinoReunion::Proyecto { ruta } => Some(Proyecto::identificar(ruta)?),
        };
        let ahora = ahora_ms();
        let ficha = Ficha {
            reunion: id_nuevo()?,
            titulo: args.titulo,
            creada: ahora,
            actualizada: ahora,
            destino,
            proyecto,
            participantes: args.participantes,
            estado: EstadoReunion::Borrador,
            muestras: 0,
            fragmentos: 0,
            parcial: false,
            revision: 1,
            motivo: None,
            inicio: None,
            renombrado: None,
        };
        self.almacen.raiz(true)?;
        dir_privado(&self.almacen.raiz.join(&ficha.reunion))?;
        self.almacen.guardar_ficha(&ficha)?;
        Ok(ficha.detalle())
    }

    fn reunion_renombrar(&mut self, args: Renombrar) -> Resultado<(AcuseRenombrar, bool)> {
        let _lock = self.almacen.cerrojo_ficha(&args.reunion_id)?;
        let mut ficha = match self.activa(&args.reunion_id) {
            Some(activa) => activa.ficha.clone(),
            None => self.almacen.recuperada(self.almacen.cargar_ficha(&args.reunion_id)?),
        };
        let (acuse, cambio) = self.almacen.renombrar_ficha(&mut ficha, args)?;
        if cambio {
            if let Some(activa) = self.captura.as_mut().and_then(|c| c.reunion.as_mut())
                .filter(|a| a.ficha.reunion == ficha.reunion)
            {
                activa.ficha = ficha;
            }
        }
        Ok((acuse, cambio))
    }

    pub(crate) fn reunion_listar(&mut self, args: Listar, _: Emitir<'_>) -> Resultado<Value> {
        let limite = args.limite.unwrap_or(30).clamp(1, 100);
        let buscar = args.buscar.unwrap_or_default().to_lowercase();
        let mut pagina = std::collections::BTreeMap::new();
        self.almacen.descubrir(|mut ficha| {
            let ficha = if let Some(r) = self.activa(&ficha.reunion) {
                &r.ficha
            } else {
                if ficha.estado == EstadoReunion::Grabando {
                    ficha.estado = EstadoReunion::Interrumpida;
                }
                &ficha
            };
            let cursor = Cursor {
                actualizada_ms: ficha.actualizada,
                reunion_id: ficha.reunion.clone(),
            };
            if args.cursor.as_ref().is_some_and(|c| cursor >= *c)
                || !ficha.titulo.to_lowercase().contains(&buscar)
                || args
                    .destino
                    .as_ref()
                    .is_some_and(|d| !ficha.coincide_destino(d))
            {
                return Ok(());
            }
            pagina.insert(cursor, ficha.resumen());
            if pagina.len() > limite + 1 {
                pagina.pop_first();
            }
            Ok(())
        })?;
        let mas = pagina.len() > limite;
        let mut cursor = None;
        let items: Vec<_> = pagina
            .into_iter()
            .rev()
            .take(limite)
            .map(|(c, f)| {
                cursor = Some(c);
                f
            })
            .collect();
        Ok(if mas {
            json!({"items":items,"cursor":cursor})
        } else {
            json!({"items":items})
        })
    }

    pub(crate) fn reunion_eliminar(&mut self, args: ReunionId, _: Emitir<'_>) -> Resultado<Value> {
        let id = args.reunion_id;
        if self.activa(&id).is_some() {
            return Err(ErrorVoz::nuevo("REUNION_EN_CURSO"));
        }
        match self.almacen.eliminar(&id) {
            Ok(()) => {}
            Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => {}
            Err(e) => return Err(e),
        }
        Ok(json!({"reunionId":id,"eliminada":true}))
    }

    pub(crate) fn reunion_detalle(&mut self, args: ReunionId, _: Emitir<'_>) -> Resultado<Value> {
        self.con_ficha(&args.reunion_id, |f| Ok(f.detalle()))
    }

    pub(crate) fn reunion_participantes(
        &mut self,
        args: Participantes,
        _: Emitir<'_>,
    ) -> Resultado<Value> {
        let buscar = args.buscar.unwrap_or_default().to_lowercase();
        let mut nombres = HashMap::<String, (String, u64)>::new();
        self.almacen.descubrir(|f| {
            let mut vistos = HashSet::new();
            for nombre in &f.participantes {
                let clave = nombre.to_lowercase();
                if clave.contains(&buscar) && vistos.insert(clave.clone()) {
                    let entrada = nombres.entry(clave).or_insert_with(|| (nombre.clone(), 0));
                    if nombre < &entrada.0 {
                        entrada.0 = nombre.clone();
                    }
                    entrada.1 += 1;
                }
            }
            Ok(())
        })?;
        let mut items: Vec<_> = nombres.into_iter().collect();
        items.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then_with(|| a.0.cmp(&b.0)));
        let items: Vec<_> = items
            .into_iter()
            .take(args.limite.unwrap_or(20).min(100))
            .map(|(_, (nombre, frecuencia))| json!({"nombre":nombre,"frecuencia":frecuencia}))
            .collect();
        Ok(json!({"items":items}))
    }

    pub(crate) fn reunion_tramos(&mut self, args: Tramos, _: Emitir<'_>) -> Resultado<Value> {
        let revision = self.con_ficha(&args.reunion_id, |f| Ok(f.revision))?;
        self.almacen.tramos(args, revision)
    }

    pub(crate) fn reunion_audio_leer(
        &mut self,
        args: LeerAudio,
        _: Emitir<'_>,
    ) -> Resultado<Vec<u8>> {
        let n = self.con_ficha(&args.reunion_id, |f| Ok(f.fragmentos))?;
        if args.indice >= n {
            return Err(ErrorVoz::nuevo("AUDIO_INCOMPLETO"));
        }
        self.almacen
            .abrir_audio(&args.reunion_id, args.indice)
            .map(|(_, pcm)| pcm)
    }

    pub(crate) fn reunion_reanudar(
        &mut self,
        args: Reanudar,
        emitir: Emitir<'_>,
    ) -> Resultado<Value> {
        if !identificador_valido(&args.operacion_id) {
            return Err(ErrorVoz::nuevo("OPERACION_INVALIDA"));
        }
        let unidad_op = unidad_inicio(&args.operacion_id);
        let mut ficha = self.almacen.cargar_ficha(&args.reunion_id)?;
        let historica: Option<Inicio> = if ficha
            .inicio
            .as_ref()
            .is_some_and(|i| i.operacion == args.operacion_id)
        {
            ficha.inicio.clone()
        } else {
            match self.almacen.abrir_json(&args.reunion_id, &unidad_op) {
                Ok(i) => Some(i),
                Err(e) if e.codigo == "REUNION_NO_ENCONTRADA" => None,
                Err(e) => return Err(e),
            }
        };
        if let Some(i) = historica {
            if (i.motor, i.idioma.as_str()) != (args.motor, args.idioma.as_str()) {
                return Err(ErrorVoz::nuevo("CONFLICTO_ID"));
            }
            return self
                .captura
                .as_ref()
                .filter(|c| c.foto.sesion_id == i.sesion)
                .map(|c| json!(c.foto()))
                .ok_or_else(|| ErrorVoz::nuevo("OPERACION_SUPERADA"));
        }
        if self.activa(&args.reunion_id).is_some() {
            let c = self.captura.as_ref().unwrap();
            let i = Inicio {
                operacion: args.operacion_id,
                motor: args.motor,
                idioma: args.idioma,
                sesion: c.foto.sesion_id.clone(),
            };
            self.almacen.grabar_json(&args.reunion_id, &unidad_op, &i)?;
            return Ok(json!(c.foto()));
        }
        ficha = self.almacen.recuperada(ficha);
        if ficha.estado == EstadoReunion::Guardada {
            return Err(ErrorVoz::nuevo("REUNION_GUARDADA"));
        }
        let orden = self.almacen.ultimo_orden(&args.reunion_id)?;
        self.reservar(
            DestinoCaptura::Reunion {
                reunion_id: args.reunion_id,
            },
            args.motor,
            args.idioma.clone(),
            orden,
        )?;
        let c = self.captura.as_mut().unwrap();
        let guardar = (|| {
            if let Some(anterior) = &ficha.inicio {
                self.almacen.grabar_json(
                    &ficha.reunion,
                    &unidad_inicio(&anterior.operacion),
                    anterior,
                )?;
            }
            ficha.inicio = Some(Inicio {
                operacion: args.operacion_id,
                motor: args.motor,
                idioma: args.idioma,
                sesion: c.foto.sesion_id.clone(),
            });
            ficha.actualizar(EstadoReunion::Grabando, None);
            self.almacen.guardar_ficha(&ficha)
        })();
        if let Err(e) = guardar {
            self.liberar_captura();
            return Err(e);
        }
        c.foto.duracion_ms = ficha.muestras * 1000 / MUESTRAS_SEGUNDO as u64;
        c.reunion = Some(ReunionActiva {
            muestras_previas: ficha.muestras,
            ficha,
            cola: Zeroizing::new(Vec::with_capacity(MUESTRAS_SEGUNDO)),
        });
        self.abrir(emitir).map(|s| json!(s))
    }

    pub(crate) fn reunion_pausar(&mut self, args: Pausar, emitir: Emitir<'_>) -> Resultado<Value> {
        if self.activa(&args.reunion_id).is_some() {
            if self.captura.as_ref().unwrap().foto.sesion_id != args.sesion_id {
                return Err(ErrorVoz::nuevo("SESION_SUPERADA"));
            }
            self.cerrar_con_opcion(None, Instant::now() + PLAZO_CIERRE, emitir, false, true)?;
        }
        self.con_ficha(&args.reunion_id, |f| Ok(f.detalle()))
    }

    pub(crate) fn reunion_guardar(
        &mut self,
        args: Guardar,
        emitir: Emitir<'_>,
    ) -> Resultado<Value> {
        if !identificador_valido(&args.operacion_id) {
            return Err(ErrorVoz::nuevo("OPERACION_INVALIDA"));
        }
        if self.activa(&args.reunion_id).is_some() {
            return self.cerrar_con_opcion(None, Instant::now() + PLAZO_CIERRE, emitir, true, true);
        }
        let mut ficha = self
            .almacen
            .recuperada(self.almacen.cargar_ficha(&args.reunion_id)?);
        if ficha.estado != EstadoReunion::Guardada {
            ficha.actualizar(EstadoReunion::Guardada, None);
            self.almacen.guardar_ficha(&ficha)?;
        }
        Ok(ficha.acuse())
    }
}

impl<R: Runtime> Peticion<R, Renombrar> {
    pub(crate) async fn renombrar(self) -> Resultado<AcuseRenombrar> {
        let Self { app, voz, args } = self;
        voz.encolar(false, move |c| {
            let (acuse, cambio) = c.reunion_renombrar(args)?;
            if cambio {
                let _ = app.emit_to(
                    EventTarget::webview_window("main"),
                    "reunion_cambio",
                    json!({"reunionId":acuse.reunion_id,"revision":acuse.revision}),
                );
            }
            Ok(acuse)
        })?
        .await
        .map_err(|_| ErrorVoz::nuevo("VOZ_NO_DISPONIBLE"))?
    }
}

fn ficha_valida(titulo: &str, participantes: &[String]) -> Resultado<()> {
    if titulo.trim().is_empty()
        || titulo.len() > 1024
        || participantes.len() > 128
        || participantes
            .iter()
            .any(|n| n.trim().is_empty() || n.len() > 256)
    {
        return Err(ErrorVoz::nuevo("FICHA_INVALIDA"));
    }
    Ok(())
}

impl Almacen {
    pub(super) fn importar(
        &self,
        titulo: String,
        participantes: Vec<String>,
        destino: Option<DestinoReunion>,
        tramos: &[archivo::TramoArchivo],
        mut leer: impl FnMut(&mut [i16]) -> Resultado<usize>,
    ) -> Resultado<Value> {
        ficha_valida(&titulo, &participantes)?;
        if tramos.len() > MAX_TRAMOS_SESION * 4 || tramos.iter().any(|t| t.texto.len() > MAX_TEXTO)
        {
            return Err(ErrorVoz::nuevo("LIMITE_REUNION"));
        }
        let destino = destino.unwrap_or(DestinoReunion::MisNotas);
        let proyecto = match &destino {
            DestinoReunion::MisNotas => None,
            DestinoReunion::Proyecto { ruta } => Some(Proyecto::identificar(ruta)?),
        };
        let ahora = ahora_ms();
        let mut ficha = Ficha {
            reunion: id_nuevo()?,
            titulo,
            creada: ahora,
            actualizada: ahora,
            destino,
            proyecto,
            participantes,
            estado: EstadoReunion::Borrador,
            muestras: 0,
            fragmentos: 0,
            parcial: false,
            revision: 1,
            motivo: None,
            inicio: None,
            renombrado: None,
        };
        self.raiz(true)?;
        let dir = self.raiz.join(&ficha.reunion);
        dir_privado(&dir)?;
        let sesion = id_nuevo()?;
        let escrito = (|| {
            self.guardar_ficha(&ficha)?;

            let mut bloque = Zeroizing::new(vec![0i16; MUESTRAS_SEGUNDO]);
            loop {
                let mut lleno = 0;
                while lleno < bloque.len() {
                    match leer(&mut bloque[lleno..]) {
                        Ok(0) => break,
                        Ok(n) => lleno += n,
                        Err(_) => {
                            ficha.parcial = true;
                            break;
                        }
                    }
                }
                if lleno > 0 {
                    self.grabar_audio(&mut ficha, &sesion, &bloque[..lleno])?;
                }
                if lleno < bloque.len() {
                    break;
                }
            }
            for (i, t) in tramos.iter().enumerate() {
                let orden = i as u64 + 1;
                self.confirmar(
                    &ficha.reunion,
                    &Tramo {
                        sesion_id: sesion.clone(),
                        destino: DestinoCaptura::Reunion {
                            reunion_id: ficha.reunion.clone(),
                        },
                        seq: orden,
                        tramo_id: id_nuevo()?,
                        orden,
                        revision: 1,
                        definitivo: true,
                        texto: t.texto.clone(),
                        inicio_ms: Some(t.inicio_ms),
                        fin_ms: Some(t.fin_ms),
                        menciones: menciones(&t.texto, &ficha.participantes),
                    },
                )?;
                ficha.revision += 1;
            }
            ficha.actualizar(EstadoReunion::Guardada, None);
            self.guardar_ficha(&ficha)
        })();
        if let Err(e) = escrito {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(ficha.detalle())
    }
}

fn unidad_renombrado(operacion: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("r-{}", hex::encode(Sha256::digest(operacion)))
}

fn unidad_inicio(operacion: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("o-{}", hex::encode(Sha256::digest(operacion)))
}

fn menciones(texto: &str, participantes: &[String]) -> Vec<Mencion> {
    let palabra = |c: char| c.is_alphanumeric() || c == '_';
    let nombres: Vec<_> = participantes
        .iter()
        .map(|n| (n.chars().count(), n.to_lowercase()))
        .collect();
    let mut offsets: Vec<_> = texto.char_indices().collect();
    offsets.push((texto.len(), '\0'));
    let mut utf16 = Vec::with_capacity(offsets.len());
    let mut pos = 0;
    for (_, c) in &offsets {
        utf16.push(pos);
        pos += c.len_utf16() as u64;
    }
    let mut salida = Vec::new();
    let mut i = 0;
    while i + 1 < offsets.len() {
        if i > 0 && palabra(offsets[i - 1].1) {
            i += 1;
            continue;
        }
        let mejor = nombres
            .iter()
            .enumerate()
            .filter_map(|(p, (longitud, nombre))| {
                let fin = i + longitud;
                let &(b, c) = offsets.get(fin)?;
                if palabra(c) || texto[offsets[i].0..b].to_lowercase() != *nombre {
                    return None;
                }
                Some((fin, std::cmp::Reverse(p)))
            })
            .max();
        if let Some((fin, std::cmp::Reverse(p))) = mejor {
            salida.push(Mencion {
                inicio: utf16[i],
                fin: utf16[fin],
                participante: p as u64,
            });
            i = fin;
        } else {
            i += 1;
        }
    }
    salida
}
