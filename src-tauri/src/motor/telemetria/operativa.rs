//! Eventos operativos del daemon.

use super::{ahora_ms, clave_turno, sistema, SalProyecto, LOTE_MAX_EVENTOS};
use crate::motor::flujos_v2::hmac_sha256_bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Instant,
};
mod almacen;
mod canal;
pub(super) use almacen::{retener, vaciar};
pub(super) use canal::{Canal, Salud};
pub(crate) type Ref = [u8; 16];
const MAX: usize = 2048;

pub(crate) fn habilitada() -> bool {
    std::env::var_os("INDEEV_TELEMETRIA_OPERATIVA_V1").as_deref() == Some("1".as_ref())
}

macro_rules! catalogo {
    ($nombre:ident, $($valor:ident => $etiqueta:literal),+) => {
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
        pub(crate) enum $nombre { $(#[serde(rename=$etiqueta)] $valor),+ }
        impl $nombre {
            fn texto(self)-> &'static str {match self { $(Self::$valor=>$etiqueta),+ }}
            fn lista() -> String { format!("('{}')", [$($etiqueta),+].join("','")) }
        }
    };
}
catalogo!(Proveedor,Codex=>"codex", Claude=>"claude", Gemini=>"gemini", Acp=>"acp", Otro=>"otro", Sistema=>"sistema");
catalogo!(Clase,Principal=>"principal", Rama=>"rama", Fork=>"fork", Rol=>"rol", Nativo=>"nativo", Sistema=>"sistema", Otra=>"otra");
catalogo!(Tipo,Inicio=>"turno_inicio", Fin=>"turno_fin", Contexto=>"contexto",
    Compactando=>"compactacion_inicio", Compactado=>"compactacion_fin",
    Herramienta=>"herramienta_inicio", Avance=>"herramienta_avance", Resultado=>"herramienta_fin",
    Tarea=>"tarea_inicio", Termino=>"tarea_fin", Entrega=>"entrega", Acuse=>"acuse",
    Espera=>"espera_inicio", Salida=>"espera_fin", Pausa=>"pausa", Reanudacion=>"reanudacion",
    Cancelacion=>"cancelacion", Alta=>"proceso_alta", Baja=>"proceso_baja", Brecha=>"brecha");
catalogo!(Calidad,Directa=>"directa", Estimada=>"estimada", Parcial=>"parcial", Indisponible=>"indisponible");
catalogo!(Causa,Ok=>"ok", Error=>"error", Cancelada=>"cancelada", Desconocida=>"desconocida",
    Permiso=>"permiso", Usuario=>"usuario", Cuota=>"cuota", Dependencia=>"dependencia",
    Herramienta=>"herramienta", Proveedor=>"proveedor", Red=>"red", Temporizador=>"temporizador",
    Cola=>"cola", Disco=>"disco", Reinicio=>"reinicio", Desconexion=>"desconexion", Identidad=>"identidad",
    NoSoportado=>"no_soportado", Incompleto=>"incompleto", Pausa=>"pausa", Rotacion=>"rotacion", Reloj=>"reloj", Otra=>"otra");
catalogo!(Familia,Lectura=>"lectura", Busqueda=>"busqueda", Edicion=>"edicion", Shell=>"shell",
    Prueba=>"prueba", Mcp=>"mcp", Delegacion=>"delegacion", Red=>"red", Otra=>"otra");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Titular {
    pub proveedor: Proveedor,
    pub clase: Clase,
    pub chat: Ref,
    pub hilo: Ref,
    pub generacion: u64,
    pub conversacion: Option<Ref>,
    pub modelo: Option<Ref>,
    pub flujo: Option<Ref>,
    pub revision: Option<u64>,
    pub turno: Option<String>,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Datos {
    pub operacion: Option<Ref>,
    pub padre: Option<Ref>,
    pub destino: Option<Ref>,
    pub causa: Option<Causa>,
    pub usados: Option<u64>,
    pub capacidad: Option<u64>,
    pub paso: Option<u64>,
    pub antes: Option<u64>,
    pub despues: Option<u64>,
    pub duracion: Option<u64>,
    pub familia: Option<Familia>,
    pub bytes: Option<u64>,
    pub pid: Option<u32>,
    pub inicio: Option<u64>,
    pub compartido: Option<bool>,
    pub perdidos: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hecho {
    seq: u64,
    referencia: Ref,
    origen: i64,
    mono: u64,
    tipo: Tipo,
    calidad: Calidad,
    titular: Option<Titular>,
    datos: Datos,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lote {
    instancia: Ref,
    epoca: Ref,
    aviso: Option<Ref>,
    observada: u64,
    descartados: u64,
    errores: u64,
    hechos: Vec<Hecho>,
}
#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Peticion {
    epoca: Ref,
    productor: Option<Ref>,
    hasta: u64,
    pausa: bool,
    incidente: Option<(Ref, Causa)>,
}
#[derive(Default)]
struct Anillo {
    epoca: Option<Ref>,
    ultima_lectura: Option<Instant>,
    cola: VecDeque<Hecho>,
    pausa: bool,
    ultimo_incidente: Option<Ref>,
    falta_cola: u64,
    falta_pausa: u64,
    errores: u64,
    descartados: u64,
}
pub(crate) struct Productor {
    sal: SalProyecto,
    inicio: Instant,
    instancia: Ref,
    secuencia: AtomicU64,
    operaciones: AtomicU64,
    contencion: AtomicU64,
    anillo: Mutex<Anillo>,
}
fn aleatorio() -> Option<Ref> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).ok()?;
    Some(id)
}
impl Productor {
    pub(crate) fn nuevo(base: &Path) -> Option<Self> {
        if !habilitada() || base != sistema::soporte() {
            return None;
        }
        Some(Self {
            sal: SalProyecto::cargar(&base.join("telemetria.db")).ok()?,
            inicio: Instant::now(),
            instancia: aleatorio()?,
            secuencia: 0.into(),
            operaciones: 0.into(),
            contencion: 0.into(),
            anillo: Mutex::new(Anillo::default()),
        })
    }
    pub(crate) fn alias(&self, dominio: &str, partes: &[&[u8]]) -> Ref {
        let mut material = Vec::new();
        for valor in std::iter::once(dominio.as_bytes()).chain(partes.iter().copied()) {
            material.extend_from_slice(&(valor.len() as u64).to_be_bytes());
            material.extend_from_slice(valor);
        }
        hmac_sha256_bytes(&*self.sal.0, &material)[..16]
            .try_into()
            .unwrap()
    }
    pub(crate) fn operacion_local(&self, dominio: &str, id: &Ref) -> Ref {
        self.alias(
            dominio,
            &[
                id,
                &self.instancia,
                &self.operaciones.fetch_add(1, Ordering::Relaxed).to_be_bytes(),
            ],
        )
    }
    pub(crate) fn turno(&self, id: &str) -> Option<String> {
        clave_turno(Some(id))
    }
    fn agregar(&self, a: &mut Anillo, titular: Option<Titular>, tipo: Tipo, calidad: Calidad, datos: Datos) {
        let seq = self.secuencia.fetch_add(1, Ordering::Relaxed) + 1;
        if a.pausa || a.cola.len() >= MAX {
            a.descartados += 1;
            if a.pausa {
                a.falta_pausa += 1
            } else {
                a.falta_cola += 1
            }
            return;
        }
        a.cola.push_back(Hecho {
            seq,
            origen: ahora_ms(),
            mono: self.inicio.elapsed().as_millis() as u64,
            referencia: self.alias("evento", &[&self.instancia, &seq.to_be_bytes()]),
            tipo,
            calidad,
            titular,
            datos,
        });
    }
    pub(crate) fn emitir(&self, t: &Titular, tipo: Tipo, mut calidad: Calidad, datos: Datos) {
        if calidad != Calidad::Indisponible
            && (t.conversacion.is_none() || t.flujo.is_some() && t.revision.is_none())
        {
            calidad = Calidad::Parcial;
        }
        self.intentar(Some(t.clone()), tipo, calidad, datos);
    }
    pub(crate) fn brecha(&self, causa: Causa) {
        self.intentar(
            None,
            Tipo::Brecha,
            Calidad::Parcial,
            Datos {
                causa: Some(causa),
                ..Default::default()
            },
        )
    }
    fn intentar(&self, t: Option<Titular>, tipo: Tipo, calidad: Calidad, datos: Datos) {
        if let Ok(mut a) = self.anillo.try_lock() {
            self.agregar(&mut a, t, tipo, calidad, datos)
        } else {
            self.secuencia.fetch_add(1, Ordering::Relaxed);
            self.contencion.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn extraer(&self, p: Peticion) -> Lote {
        let mut a = self.anillo.lock().unwrap_or_else(|e| e.into_inner());
        let mut avisos = vec![];
        if a.epoca.replace(p.epoca).is_some_and(|prev| prev != p.epoca) {
            let n = a.cola.len() as u64;
            a.cola.clear();
            a.descartados += n;
            a.falta_cola = 0;
            a.falta_pausa = 0;
            avisos.push((Causa::Rotacion, (n > 0).then_some(n)));
        } else if p.productor == Some(self.instancia) {
            while a.cola.front().is_some_and(|h| h.seq <= p.hasta) {
                a.cola.pop_front();
            }
        } else if p.productor.is_some() && a.ultimo_incidente.is_none() {
            avisos.push((Causa::Reinicio, None));
            a.ultimo_incidente = p.productor;
        }
        if a.ultima_lectura
            .replace(Instant::now())
            .is_some_and(|t| t.elapsed().as_secs() >= 2)
            && p.incidente.is_none()
            && p.productor == Some(self.instancia)
            && !a.cola.is_empty()
        {
            avisos.push((Causa::Desconexion, None));
        }
        let n = self.contencion.swap(0, Ordering::Relaxed);
        a.descartados += n;
        a.falta_cola += n;
        if p.pausa {
            let n = a.cola.len() as u64;
            a.descartados += n;
            a.falta_pausa += n;
            a.cola.clear();
        }
        a.pausa = p.pausa;
        if !a.pausa && a.cola.len() + 4 <= MAX {
            if let Some((id, c)) = p.incidente.filter(|(id, _)| Some(*id) != a.ultimo_incidente) {
                a.ultimo_incidente = Some(id);
                if c == Causa::Disco {
                    a.errores += 1
                }
                avisos.push((c, None));
            }
            if a.falta_cola > 0 {
                avisos.push((Causa::Cola, Some(std::mem::take(&mut a.falta_cola))))
            }
            if a.falta_pausa > 0 {
                avisos.push((Causa::Pausa, Some(std::mem::take(&mut a.falta_pausa))))
            }
        }
        for (causa, perdidos) in avisos {
            self.agregar(
                &mut a,
                None,
                Tipo::Brecha,
                Calidad::Parcial,
                Datos {
                    causa: Some(causa),
                    perdidos,
                    ..Default::default()
                },
            );
        }
        Lote {
            instancia: self.instancia,
            epoca: p.epoca,
            aviso: a.ultimo_incidente,
            observada: self.secuencia.load(Ordering::Relaxed),
            descartados: a.descartados,
            errores: a.errores,
            hechos: a.cola.iter().take(LOTE_MAX_EVENTOS).cloned().collect(),
        }
    }
    pub(crate) fn atender(&self, req: &Value) -> Value {
        match serde_json::from_value(req["cursor"].clone()) {
            Ok(p) => json!({"ok":true,"lote":self.extraer(p)}),
            Err(_) => json!({"ok":false}),
        }
    }
}
