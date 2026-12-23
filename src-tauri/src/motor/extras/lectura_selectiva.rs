//! Paginación del historial sin duplicar el diario.

use super::{
    super::auth::ClaveDiario,
    lectura_sombra::{segmentar, Bloque},
    sistema, Tramo,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    ops::Range,
    os::unix::fs::{FileExt, MetadataExt},
    path::Path,
    sync::{Arc, Mutex},
};

type Huella = [u8; 32];
const CAMBIO: &str = "El diario cambió durante la lectura. Conserva la vista y vuelve a consultar.";
const TITULAR: &str =
    "No se pudo confirmar el propietario del diario. Se conserva la vista anterior.";

const PRESUPUESTO: usize = 4 * 1024 * 1024;
static CACHE: Mutex<VecDeque<Arc<Corte>>> = Mutex::new(VecDeque::new());

#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    archivo: (u64, u64),
    tam: usize,
    modificacion: (i64, i64),
    cambio: (i64, i64),
}

impl Version {
    fn de(m: Metadata) -> Option<Self> {
        if !m.is_file() {
            return None;
        }
        Some(Self {
            archivo: (m.dev(), m.ino()),
            tam: usize::try_from(m.len()).ok()?,
            modificacion: (m.mtime(), m.mtime_nsec()),
            cambio: (m.ctime(), m.ctime_nsec()),
        })
    }
    fn actual(ruta: &Path) -> Option<Self> {
        Self::de(ruta.symlink_metadata().ok()?)
    }
}

#[derive(Clone)]
struct Parte {
    rango: Bloque,
    huella: Huella,
}

struct Corte {
    serie: [u8; 16],
    diario: Huella,
    propietario: Huella,
    identidad: Huella,
    version: Version,
    partes: Vec<Parte>,
}

impl Corte {
    fn filas(&self) -> usize {
        self.partes.last().map_or(0, |p| p.rango.filas.end)
    }
    fn coste(&self) -> usize {
        size_of::<Self>() + self.partes.capacity() * size_of::<Parte>()
    }
    fn obtener(identidad: Huella) -> Option<Arc<Self>> {
        CACHE
            .lock()
            .ok()?
            .iter()
            .find(|c| c.identidad == identidad)
            .cloned()
    }
    fn recordar(self: Arc<Self>) {
        if self.coste() > PRESUPUESTO {
            return;
        }
        let Ok(mut cola) = CACHE.lock() else {
            return;
        };
        cola.retain(|c| c.diario != self.diario);
        let mut coste = self.coste() + cola.iter().map(|c| c.coste()).sum::<usize>();
        while coste > PRESUPUESTO {
            if let Some(c) = cola.pop_front() {
                coste -= c.coste();
            } else {
                break;
            }
        }
        cola.push_back(self);
    }
}

pub(super) fn acreditar(id: &str, chat: &str, consulta: bool) -> Result<bool, String> {
    let diario = identificador_diario(id);
    let propietario = huella(chat.as_bytes());
    let resultado = comprobar_titular(id, chat, consulta);

    if let Ok(mut cola) = CACHE.lock() {
        cola.retain(|c| c.diario != diario || (c.propietario == propietario && resultado.is_ok()));
    }
    resultado
}

fn identificador_diario(id: &str) -> Huella {
    Sha256::new()
        .chain_update(sistema::soporte().as_os_str().as_encoded_bytes())
        .chain_update([0])
        .chain_update(id.as_bytes())
        .finalize()
        .into()
}

fn comprobar_titular(id: &str, chat: &str, consulta: bool) -> Result<bool, String> {
    let datos = sistema::cargar_datos_disco_en(&sistema::soporte());
    let mapa = datos
        .as_ref()
        .and_then(|d| d.otros.get("chatIdsConBorrador"))
        .and_then(Value::as_object);
    let esperado = mapa
        .and_then(|m| m.get(id))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let mut compatible = esperado == Some(chat);
    if esperado.is_some_and(|v| v != chat) {
        return Err(TITULAR.into());
    }
    if mapa.is_some_and(|m| m.iter().any(|(k, v)| k != id && v == chat)) {
        compatible = false;
    }
    let registro = super::conversaciones_verificadas()?;
    let Some(tabla) = registro["convs"].as_object() else {
        return Ok(false);
    };
    let mut confirmado = false;
    let mut padre = None;
    for (k, v) in tabla {
        if k == id {
            if v["id"] != id || v["efimero"] == true {
                compatible = false;
            }
            if let Some(dueno) = v["chatId"].as_str().filter(|s| !s.is_empty()) {
                if dueno != chat {
                    return Err(TITULAR.into());
                }
                confirmado = true;
            }
        } else if v["chatId"] == chat {
            compatible = false;
        }
        for campo in ["ramas", "ramasCerradas"] {
            for r in v[campo].as_array().into_iter().flatten() {
                if r["conv"] != id {
                    if r["chatId"] == chat {
                        compatible = false;
                    }
                    continue;
                }
                if padre.is_some_and(|p| p != k) || v["chatId"] == chat {
                    return Err(TITULAR.into());
                }
                padre = Some(k);
                if let Some(dueno) = r["chatId"].as_str().filter(|s| !s.is_empty()) {
                    if dueno != chat {
                        return Err(TITULAR.into());
                    }
                    confirmado = true;
                } else {
                    compatible = false;
                }
                if !r["tipoSala"].is_null() || v["efimero"] == true {
                    compatible = false;
                }
            }
        }
    }
    if let (Some(padre), Some(v)) = (padre, tabla.get(id)) {
        if v["padreConvId"].as_str().is_some_and(|k| k != padre) {
            return Err(TITULAR.into());
        }
    }

    if consulta
        && datos
            .as_ref()
            .and_then(|d| d.otros.get("chatIdsPorSesionNativa"))
            .and_then(Value::as_object)
            .is_some_and(|m| m.values().any(|sesion| sesion["codex"] == chat))
    {
        compatible = false;
    }
    Ok(confirmado && compatible)
}

fn serie() -> Option<[u8; 16]> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).ok()?;
    Some(id)
}

fn huella(bytes: &[u8]) -> Huella {
    Sha256::digest(bytes).into()
}

fn indexar(
    bytes: &[u8],
    filas: &[Value],
    inicio: usize,
    ordinal: usize,
    clave: &ClaveDiario,
) -> Option<Vec<Parte>> {
    if !bytes.ends_with(b"\n") || filas.is_empty() {
        return None;
    }
    let texto = std::str::from_utf8(bytes).ok()?;
    let (rangos, n) = segmentar(texto).ok()?;
    if n != filas.len()
        || !filas
            .iter()
            .enumerate()
            .all(|(i, v)| v["seq"].as_u64() == Some((ordinal + i + 1) as u64))
    {
        return None;
    }
    if clave.alerta_texto_claro()
        && texto
            .lines()
            .any(|l| !l.trim().is_empty() && !ClaveDiario::es_linea_cifrada(l))
    {
        return None;
    }
    let mut partes = Vec::new();
    partes.try_reserve_exact(rangos.len()).ok()?;
    for r in rangos {
        let huella = huella(&bytes[r.bytes.clone()]);
        partes.push(Parte {
            huella,
            rango: Bloque {
                bytes: inicio + r.bytes.start..inicio + r.bytes.end,
                filas: ordinal + r.filas.start..ordinal + r.filas.end,
            },
        });
    }
    Some(partes)
}

fn leer_rango(archivo: &File, rango: Range<usize>) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(rango.len()).ok()?;
    bytes.resize(rango.len(), 0);
    archivo.read_exact_at(&mut bytes, rango.start as u64).ok()?;
    #[cfg(test)]
    estadisticas(|s| s.bytes += bytes.len());
    Some(bytes)
}

fn verificar(archivo: &File, p: &Parte) -> Option<Vec<u8>> {
    let bytes = leer_rango(archivo, p.rango.bytes.clone())?;
    (huella(&bytes) == p.huella).then_some(bytes)
}

fn descifrar(clave: &ClaveDiario, linea: &str) -> Option<Value> {
    #[cfg(test)]
    estadisticas(|s| s.filas += 1);
    clave.descifrar_linea(linea).ok().flatten()
}

impl Corte {
    fn pagina(
        &self,
        archivo: &File,
        clave: &ClaveDiario,
        desde: Option<usize>,
        max: usize,
    ) -> Option<Tramo> {
        let total = self.filas();
        let primera = desde.map_or_else(
            || total.saturating_sub(max),
            |s| s.saturating_sub(1).min(total),
        );
        let fin = primera.saturating_add(max).min(total);
        let mut filas = Vec::new();
        filas.try_reserve_exact(fin - primera).ok()?;
        let inicio = self
            .partes
            .partition_point(|p| p.rango.filas.end <= primera);
        for p in &self.partes[inicio..] {
            if p.rango.filas.start >= fin {
                break;
            }
            let datos = verificar(archivo, p)?;
            let texto = std::str::from_utf8(&datos).ok()?;
            for (i, l) in texto.lines().filter(|l| !l.trim().is_empty()).enumerate() {
                let pos = p.rango.filas.start + i;
                if pos >= fin {
                    break;
                }
                if pos >= primera {
                    let fila = descifrar(clave, l)?;
                    if fila["seq"].as_u64() != Some((primera + filas.len() + 1) as u64) {
                        return None;
                    }
                    filas.push(fila);
                }
            }
        }
        (filas.len() == fin - primera).then_some(Tramo {
            filas,
            total,
            corte: Some(hex::encode(self.serie)),
            cortada: false,
        })
    }

    fn ampliar(&self, archivo: &File, v: Version, clave: &ClaveDiario) -> Option<Self> {
        if self.version.archivo != v.archivo || self.version.tam >= v.tam {
            return None;
        }

        for p in &self.partes {
            verificar(archivo, p)?;
        }
        let datos = leer_rango(archivo, self.version.tam..v.tam)?;
        let texto = std::str::from_utf8(&datos).ok()?;
        let nuevas = texto
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| descifrar(clave, l))
            .collect::<Option<Vec<_>>>()?;
        let mas = indexar(&datos, &nuevas, self.version.tam, self.filas(), clave)?;
        let mut partes = Vec::new();
        partes
            .try_reserve_exact(self.partes.len() + mas.len())
            .ok()?;
        partes.extend_from_slice(&self.partes);
        partes.extend(mas);
        Some(Self {
            version: v,
            diario: self.diario,
            propietario: self.propietario,
            identidad: self.identidad,
            serie: self.serie,
            partes,
        })
    }
}

pub(super) fn leer(
    ruta: &Path,
    id: &str,
    clave: &ClaveDiario,
    chat: &str,
    desde: Option<usize>,
    max: usize,
    consulta: bool,
) -> Result<Tramo, String> {
    let autorizado = acreditar(id, chat, consulta)?;
    let identidad = Sha256::new()
        .chain_update(ruta.as_os_str().as_encoded_bytes())
        .chain_update([0])
        .chain_update(chat.as_bytes())
        .chain_update([clave.cifra() as u8, clave.alerta_texto_claro() as u8])
        .finalize()
        .into();
    let previo = Corte::obtener(identidad);
    let version = Version::actual(ruta);

    if let (true, Some(anterior), Some(v)) = (autorizado, previo.as_ref(), version) {
        let archivo = File::open(ruta).map_err(|e| e.to_string())?;
        if archivo.metadata().ok().and_then(Version::de) != Some(v) {
            return Err(CAMBIO.into());
        }
        let corte = if anterior.version == v {
            Some(anterior.clone())
        } else {
            anterior.ampliar(&archivo, v, clave).map(Arc::new)
        };
        if let Some(c) = corte {
            if let Some(pagina) = c.pagina(&archivo, clave, desde, max) {
                if !acreditar(id, chat, consulta)?
                    || Version::actual(ruta) != Some(v)
                    || archivo.metadata().ok().and_then(Version::de) != Some(v)
                {
                    return Err(CAMBIO.into());
                }
                if anterior.version != v {
                    c.recordar();
                }
                return Ok(pagina);
            }
        }
    }

    let mut nuevo = None;
    let (filas, cortada) = super::leer_una_vez(ruta, id, clave, true, |bytes, resultado| {
        #[cfg(test)]
        estadisticas(|s| {
            s.completas += 1;
            s.bytes += bytes.map_or(0, <[u8]>::len);
        });
        if let (true, Some(v), Ok(b), Ok((filas, false))) = (autorizado, version, bytes, resultado)
        {
            if v.tam == b.len() {
                nuevo = indexar(b, filas, 0, 0, clave).and_then(|partes| {
                    Some(Arc::new(Corte {
                        serie: serie()?,
                        diario: identificador_diario(id),
                        propietario: huella(chat.as_bytes()),
                        identidad,
                        version: v,
                        partes,
                    }))
                });
            }
        }
    })?;
    if autorizado && (!acreditar(id, chat, consulta)? || Version::actual(ruta) != version) {
        return Err(CAMBIO.into());
    }
    if previo.is_some() && filas.is_empty() {
        return Err(CAMBIO.into());
    }
    let corte = nuevo.filter(|c| c.coste() <= PRESUPUESTO).map(|c| {
        let marca = hex::encode(c.serie);
        c.recordar();
        marca
    });
    Ok(Tramo {
        total: filas.len(),
        corte,
        filas,
        cortada,
    })
}

#[cfg(test)]
#[derive(Default, Clone, Copy, Debug)]
struct Medidas {
    bytes: usize,
    filas: usize,
    completas: usize,
}
#[cfg(test)]
fn estadisticas<T>(f: impl FnOnce(&mut Medidas) -> T) -> T {
    thread_local! {static MEDIDAS:std::cell::RefCell<Medidas>=Default::default();}
    MEDIDAS.with(|m| f(&mut m.borrow_mut()))
}
