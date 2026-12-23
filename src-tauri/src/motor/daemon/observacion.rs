//! Observación de eventos en el momento en que se aceptan.

use super::tel::{Calidad, Causa, Clase, Datos, Productor, Proveedor, Ref, Tipo, Titular};
use super::{mutex, ContenedorSesion, MetaHilo, NucleoDaemon};
use serde_json::Value;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Turno {
    titular: Option<Titular>,
    inicio: Option<Instant>,
    contexto: Option<(u64, u64)>,
    herramientas: HashMap<Ref, Uso>,
    pub(super) cancelada: bool,
    pub(super) cuota: bool,
    episodio: u64,
    corte: Option<Ref>,
    sin_identidad: bool,
}
fn titular(
    p: &Productor,
    c: &ContenedorSesion,
    m: Option<&MetaHilo>,
    hilo: &str,
    gen: u64,
) -> Option<Titular> {
    let chat = c
        .chat_id
        .as_deref()
        .or_else(|| m?.chat_id.as_deref())
        .filter(|s| !s.is_empty())?;
    if c.gen != Some(gen)
        || m.is_some_and(|m| m.hilo_id != hilo || m.chat_id.as_deref().is_some_and(|id| id != chat))
    {
        return None;
    }
    let clase = match m {
        Some(m) if m.es_nodo_flujo => Clase::Rol,
        Some(m) if m.modo_rama.as_deref() == Some("fork") => Clase::Fork,
        Some(m) if m.principal_id.is_some() || m.rama_indice.is_some() => Clase::Rama,
        Some(_) => Clase::Principal,
        None => Clase::Otra,
    };
    let proveedor = match c.meta.proveedor.as_str() {
        "codex" => Proveedor::Codex,
        "claude" => Proveedor::Claude,
        "gemini" | "antigravity" => Proveedor::Gemini,
        s if s.starts_with("acp") => Proveedor::Acp,
        _ => Proveedor::Otro,
    };
    Some(Titular {
        clase,
        proveedor,
        chat: p.alias("chat", &[chat.as_bytes()]),
        hilo: p.alias("hilo", &[hilo.as_bytes()]),
        generacion: gen,
        conversacion: conversacion(p, c),
        modelo: c.modelo_operativo.filter(|(g, _)| *g == gen).map(|(_, id)| id),
        turno: None,
        flujo: m
            .filter(|m| !m.flujo_id.is_empty())
            .map(|m| p.alias("flujo", &[m.flujo_id.as_bytes()])),
        revision: None,
    })
}
fn conversacion(p: &Productor, c: &ContenedorSesion) -> Option<Ref> {
    let id = c
        .turno
        .pregunta
        .as_ref()
        .map(|q| q.conv_id.as_str())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| c.conv_id());
    (!id.is_empty() && !c.meta.cwd.is_empty())
        .then(|| p.alias("conversacion", &[c.meta.cwd.as_bytes(), id.as_bytes()]))
}

impl NucleoDaemon {
    pub(super) fn turno_aceptado(&self, hilo: &str, gen: u64, id: &str) {
        let Some(p) = &self.operativa else { return };
        let meta = self.meta_hilo(hilo);
        let mut estado = mutex(&self.estado);
        if let Some(c) = estado
            .sesiones
            .get_mut(hilo)
            .filter(|c| c.gen == Some(gen) && c.turno.pregunta.as_ref().is_some_and(|q| q.turno_id == id))
        {
            aceptado(self, p, c, meta.as_ref(), hilo, gen, "aceptado", &Value::Null);
        }
    }
}

pub(super) fn aceptado(
    n: &NucleoDaemon,
    p: &Productor,
    c: &mut ContenedorSesion,
    m: Option<&MetaHilo>,
    hilo: &str,
    gen: u64,
    tipo: &str,
    ev: &Value,
) {
    if matches!(tipo, "texto" | "pensando" | "aceptado") && c.turno.observacion.inicio.is_some() {
        return;
    }
    if ev["fuente"] == "historial" {
        return;
    }
    if matches!(tipo, "iniciado" | "modelo") {
        if let Some(id) = ev["modelo"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "auto" && s.len() <= 1024)
        {
            c.modelo_operativo = Some((gen, p.alias("modelo", &[id.as_bytes()])));
        }
    }
    if let Some(prev) = &c.turno.observacion.titular {
        if prev.generacion != gen
            || m.and_then(|m| m.chat_id.as_deref())
                .is_some_and(|chat| p.alias("chat", &[chat.as_bytes()]) != prev.chat)
            || c.chat_id
                .as_deref()
                .or_else(|| m?.chat_id.as_deref())
                .is_none_or(|chat| p.alias("chat", &[chat.as_bytes()]) != prev.chat)
        {
            if !c.turno.observacion.sin_identidad {
                p.brecha(Causa::Identidad);
                c.turno.observacion.sin_identidad = true;
            }
            return;
        }
    }
    let fin = matches!(tipo, "turno" | "terminado");
    if !fin
        && !matches!(
            tipo,
            "aceptado"
                | "contexto"
                | "compactando"
                | "compactado"
                | "modelo"
                | "iniciado"
                | "texto"
                | "pensando"
                | "herramienta"
                | "resultado_herramienta"
                | "herramienta_progreso"
                | "tarea"
        )
    {
        return;
    }
    if tipo == "tarea" {
        if let Some(mut t) = titular(p, c, m, hilo, gen) {
            t.turno = c.turno.pregunta.as_ref().and_then(|q| p.turno(&q.turno_id));
            t.revision = m.and_then(|m| n.revision_observada(&m.flujo_id));
            n.con_seguimiento(|p, s| s.nativo(p, &t, ev));
        } else {
            p.brecha(Causa::Identidad)
        }
        return;
    }
    if c.turno.observacion.titular.is_none() {
        let id = c
            .turno
            .pregunta
            .as_ref()
            .map(|q| q.turno_id.as_str())
            .or(c.turno.compactacion_manual.as_deref())
            .or_else(|| ev["compactacionManual"].as_str());
        let clave = id.and_then(|id| p.turno(id)).or_else(|| {
            if c.alojada {
                return None;
            }
            let k = ev["claveOperativa"].as_str()?;
            (k.len() == 70
                && k.starts_with("turno-")
                && k[6..]
                    .bytes()
                    .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase()))
            .then(|| k.to_owned())
        });
        if clave.is_none() && matches!(tipo, "terminado" | "modelo" | "iniciado" | "texto" | "pensando") {
            return;
        }
        let Some((mut t, id)) = titular(p, c, m, hilo, gen).zip(clave) else {
            if !c.turno.observacion.sin_identidad {
                p.brecha(Causa::Identidad);
                c.turno.observacion.sin_identidad = true;
            }
            return;
        };
        t.turno = Some(id);
        t.revision = m.and_then(|m| n.revision_observada(&m.flujo_id));
        c.turno.observacion.titular = Some(t);
    }
    let conv = if fin { conversacion(p, c) } else { None };
    let tr = &mut c.turno.observacion;
    let t = tr.titular.as_mut().unwrap();
    if let Some((_, id)) = c.modelo_operativo.filter(|(g, _)| *g == gen) {
        t.modelo = Some(id)
    }
    if matches!(tipo, "modelo" | "iniciado") {
        return;
    }
    if tipo == "compactando" && ev["activo"] != true {
        return;
    }
    if tr.inicio.is_none() && !fin {
        tr.inicio = Some(Instant::now());
        p.emitir(
            t,
            Tipo::Inicio,
            if tipo == "aceptado" {
                Calidad::Directa
            } else {
                Calidad::Parcial
            },
            Datos::default(),
        );
    }
    match tipo {
        "herramienta" | "herramienta_progreso" | "resultado_herramienta" => {
            herramienta(p, t, &mut tr.herramientas, tipo, ev)
        }
        "contexto" => {
            if let Some((u, v)) = ev["usados"]
                .as_u64()
                .zip(ev["ventana"].as_u64().filter(|v| *v > 0))
            {
                if tr.contexto != Some((u, v)) {
                    tr.contexto = Some((u, v));
                    let q = if ev["fuente"] == "final" {
                        Calidad::Parcial
                    } else if ev["fuente"] == "estimada" {
                        Calidad::Estimada
                    } else {
                        Calidad::Directa
                    };
                    p.emitir(
                        t,
                        Tipo::Contexto,
                        q,
                        Datos {
                            usados: Some(u),
                            capacidad: Some(v),
                            paso: ev["paso"].as_u64(),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        "compactado" | "compactando" => {
            let inicio = tipo == "compactando";
            if inicio && (ev["activo"] != true || tr.corte.is_some()) {
                return;
            }
            let iniciado = tr.corte.is_some();
            let op = tr.corte.take().unwrap_or_else(|| {
                tr.episodio += 1;
                p.alias(
                    "compactacion",
                    &[
                        &t.chat,
                        &t.hilo,
                        &gen.to_be_bytes(),
                        t.turno.as_ref().unwrap().as_bytes(),
                        &tr.episodio.to_be_bytes(),
                    ],
                )
            });
            if inicio {
                tr.corte = Some(op);
            }
            p.emitir(
                t,
                if inicio {
                    Tipo::Compactando
                } else {
                    Tipo::Compactado
                },
                if inicio || iniciado {
                    Calidad::Directa
                } else {
                    Calidad::Parcial
                },
                Datos {
                    operacion: Some(op),
                    antes: ev["antes"].as_u64(),
                    despues: ev["despues"].as_u64(),
                    duracion: ev["latencia_ms"].as_u64(),
                    ..Default::default()
                },
            );
        }
        "turno" | "terminado" => {
            if t.conversacion.is_none() {
                t.conversacion = conv;
            }
            if tr.contexto.is_none() {
                p.emitir(
                    t,
                    Tipo::Contexto,
                    Calidad::Indisponible,
                    Datos {
                        causa: Some(Causa::NoSoportado),
                        ..Default::default()
                    },
                );
            }
            if tr.cancelada || tr.cuota || ev["cancelado"] == true || ev["motivo"] == "cancelado" {
                let op = p.alias("control", &[&t.chat, t.turno.as_ref().unwrap().as_bytes()]);
                let causa = if tr.cuota { Causa::Cuota } else { Causa::Cancelada };
                p.emitir(
                    t,
                    if tr.cuota { Tipo::Espera } else { Tipo::Cancelacion },
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        causa: Some(causa),
                        ..Default::default()
                    },
                );
            }
            let causa = if tr.cancelada {
                Causa::Cancelada
            } else if ev["motivo"] == "cuota" {
                Causa::Cuota
            } else if ev["cancelado"] == true || ev["motivo"] == "cancelado" {
                Causa::Cancelada
            } else if ev["ok"] == true {
                Causa::Ok
            } else if ev["ok"] == false {
                Causa::Error
            } else {
                Causa::Desconocida
            };
            let duracion = ev["duracion_ms"]
                .as_u64()
                .or_else(|| tr.inicio.map(|i| i.elapsed().as_millis() as u64));
            p.emitir(
                t,
                Tipo::Fin,
                if tr.inicio.is_none() || causa == Causa::Desconocida {
                    Calidad::Parcial
                } else {
                    Calidad::Directa
                },
                Datos {
                    causa: Some(causa),
                    duracion,
                    ..Default::default()
                },
            );
            *tr = Turno::default();
        }
        _ => {}
    }
}

use super::tel::Familia;
use std::collections::HashMap;

fn familia(nombre: &str) -> Familia {
    if nombre.len() > 128 {
        return Familia::Otra;
    }
    match nombre.to_ascii_lowercase().as_str() {
        "read" | "read_file" | "view_file" | "list_dir" => Familia::Lectura,
        "grep" | "glob" | "grep_search" | "search" | "find_by_name" => Familia::Busqueda,
        "write" | "edit" | "multiedit" | "apply_patch" | "write_to_file" | "replace_file_content" => {
            Familia::Edicion
        }
        "bash" | "shell" | "exec_command" | "run_command" | "commandexecution" => Familia::Shell,
        "test" | "run_tests" => Familia::Prueba,
        "agent" | "task" | "spawn_agent" | "wait_agent" => Familia::Delegacion,
        "webfetch" | "websearch" | "web_search" | "fetch" => Familia::Red,
        n if n.starts_with("mcp__") || n == "mcp" => Familia::Mcp,
        _ => Familia::Otra,
    }
}

struct Uso {
    familia: Familia,
    desde: Instant,
    ultimo: Option<Instant>,
    bytes: Option<u64>,
    finalizado: bool,
}

fn herramienta(p: &Productor, t: &Titular, usos: &mut HashMap<Ref, Uso>, tipo: &str, ev: &Value) {
    let Some(id) = ev["id"].as_str().filter(|id| !id.is_empty()) else {
        return p.brecha(Causa::Identidad);
    };
    let op = p.alias(
        "herramienta",
        &[
            &t.chat,
            &t.hilo,
            t.turno.as_deref().unwrap_or_default().as_bytes(),
            id.as_bytes(),
        ],
    );
    let mut datos = Datos {
        operacion: Some(op),
        ..Default::default()
    };
    match tipo {
        "herramienta" => {
            if usos.contains_key(&op) {
                return;
            }
            if usos.len() >= 1024 {
                return p.brecha(Causa::Cola);
            }
            let familia = familia(ev["nombre"].as_str().unwrap_or(""));
            usos.insert(
                op,
                Uso {
                    familia,
                    desde: Instant::now(),
                    ultimo: None,
                    bytes: None,
                    finalizado: false,
                },
            );
            datos.familia = Some(familia);
            p.emitir(t, Tipo::Herramienta, Calidad::Directa, datos);
        }
        "herramienta_progreso" => {
            let Some(uso) = usos.get_mut(&op).filter(|a| !a.finalizado) else {
                return;
            };
            let bytes = ev["bytes"].as_u64();
            let novedad =
                ev["delta"].as_str().is_some_and(|v| !v.is_empty()) || bytes.is_some() && bytes != uso.bytes;
            uso.bytes = bytes.or(uso.bytes);
            if !novedad || uso.ultimo.is_some_and(|u| u.elapsed().as_secs() == 0) {
                return;
            }
            uso.ultimo = Some(Instant::now());
            datos.familia = Some(uso.familia);
            p.emitir(t, Tipo::Avance, Calidad::Directa, datos);
        }
        _ => {
            let calidad = if let Some(uso) = usos.get_mut(&op) {
                if uso.finalizado {
                    return;
                }
                uso.finalizado = true;
                datos.duracion = Some(uso.desde.elapsed().as_millis() as u64);
                datos.familia = Some(uso.familia);
                Calidad::Directa
            } else {
                datos.familia = Some(Familia::Otra);
                Calidad::Parcial
            };
            datos.causa = Some(match ev["error"].as_bool() {
                Some(true) => Causa::Error,
                Some(false) => Causa::Ok,
                None => Causa::Desconocida,
            });
            if ev["imagenes"].as_array().is_none_or(Vec::is_empty)
                && ev["imagenes_omitidas"].as_u64().unwrap_or(0) == 0
            {
                datos.bytes = ev["texto"].as_str().map(|v| v.len() as u64);
            }
            p.emitir(t, Tipo::Resultado, calidad, datos);
        }
    }
}

#[derive(Default)]
pub(super) struct Seguimiento {
    procesos: HashMap<Ref, (Titular, u32, u64)>,
    nativos: HashMap<Ref, (Titular, Ref, Instant)>,
    consultas: HashMap<Ref, Consulta>,
    pausas: HashMap<Ref, (Titular, Ref)>,
    permisos: HashMap<Ref, (Titular, Causa, Instant)>,
}

struct Consulta {
    origen: Ref,
    hilo_destino: Ref,
    chat_destino: Ref,
    revision: u64,
    flujo: Option<Ref>,
    ejecutor: Option<Titular>,
}

impl Seguimiento {
    fn nativo(&mut self, p: &Productor, t: &Titular, ev: &Value) {
        let Some(id) = ev["task_id"].as_str().filter(|id| !id.is_empty()) else {
            return p.brecha(Causa::Identidad);
        };
        let op = p.alias(
            "tarea",
            &[&t.chat, &t.hilo, &t.generacion.to_be_bytes(), id.as_bytes()],
        );
        let causa = match ev["estado"].as_str().unwrap_or_default() {
            "corriendo" | "running" | "started" => {
                if self.nativos.contains_key(&op) {
                    return;
                }
                let Some(padre) = ev["tool_use_id"].as_str().filter(|id| !id.is_empty()) else {
                    return p.brecha(Causa::Identidad);
                };
                if self.nativos.len() >= 1024 {
                    return p.brecha(Causa::Cola);
                }
                let padre = p.alias(
                    "herramienta",
                    &[
                        &t.chat,
                        &t.hilo,
                        t.turno.as_deref().unwrap_or_default().as_bytes(),
                        padre.as_bytes(),
                    ],
                );
                let hijo = Titular {
                    clase: Clase::Nativo,
                    modelo: None,
                    ..t.clone()
                };
                self.nativos.insert(op, (hijo.clone(), padre, Instant::now()));
                p.emitir(
                    &hijo,
                    Tipo::Tarea,
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        padre: Some(padre),
                        ..Default::default()
                    },
                );
                return;
            }
            "completed" | "done" | "success" => Causa::Ok,
            "failed" | "error" => Causa::Error,
            "cancelled" | "canceled" | "stopped" => Causa::Cancelada,
            _ => return,
        };
        let Some((hijo, padre, desde)) = self.nativos.remove(&op) else {
            return;
        };
        p.emitir(
            &hijo,
            Tipo::Termino,
            Calidad::Directa,
            Datos {
                operacion: Some(op),
                padre: Some(padre),
                causa: Some(causa),
                duracion: Some(desde.elapsed().as_millis() as u64),
                ..Default::default()
            },
        );
    }

    fn proceso(&mut self, p: &Productor, hilo: Ref, gen: u64, nuevo: Option<(Titular, u32, u64)>) {
        if let Some(actual) = self.procesos.get(&hilo) {
            if Some(actual) == nuevo.as_ref() || (nuevo.is_none() && actual.0.generacion != gen) {
                return;
            }
        } else if nuevo.is_none() {
            return;
        }
        let emitir = |v: &(Titular, u32, u64), tipo, compartido| {
            p.emitir(
                &v.0,
                tipo,
                Calidad::Directa,
                Datos {
                    pid: Some(v.1),
                    inicio: Some(v.2),
                    compartido: Some(compartido),
                    ..Default::default()
                },
            )
        };
        if let Some(v) = self.procesos.remove(&hilo) {
            let mut otros = self.procesos.values().filter(|e| e.1 == v.1 && e.2 == v.2);
            let otro = otros.next();
            emitir(&v, Tipo::Baja, otro.is_some());
            if let Some(unico) = otro.filter(|_| otros.next().is_none()) {
                emitir(unico, Tipo::Baja, true);
                emitir(unico, Tipo::Alta, false);
            }
        }
        if let Some(v) = nuevo {
            let mut otros = self.procesos.values().filter(|e| e.1 == v.1 && e.2 == v.2);
            let otro = otros.next();
            if let Some(unico) = otro.filter(|_| otros.next().is_none()) {
                emitir(unico, Tipo::Baja, false);
                emitir(unico, Tipo::Alta, true);
            }
            emitir(&v, Tipo::Alta, otro.is_some());
            self.procesos.insert(hilo, v);
        }
    }
}

impl NucleoDaemon {
    fn con_seguimiento(&self, f: impl FnOnce(&Productor, &mut Seguimiento)) {
        let Some(p) = &self.operativa else { return };
        match self.seguimiento.try_lock() {
            Ok(mut s) => f(p, &mut s),
            Err(_) => p.brecha(Causa::Cola),
        }
    }
    fn titular_operativo(&self, p: &Productor, h: &str, gen: Option<u64>) -> Option<Titular> {
        let meta = self.meta_hilo(h);
        let g = mutex(&self.estado);
        let c = g.sesiones.get(h)?;
        let mut t = titular(p, c, meta.as_ref(), h, gen.or(c.gen)?)?;
        if let Some(actual) = &c.turno.observacion.titular {
            if actual.chat != t.chat || actual.generacion != t.generacion {
                return None;
            }
            t = actual.clone();
        }
        t.revision = meta.as_ref().and_then(|m| self.revision_observada(&m.flujo_id));
        Some(t)
    }
    pub(super) fn observar_alta(&self, h: &str, gen: u64, pid: u32) {
        let Some(p) = &self.operativa else { return };
        #[cfg(target_os = "macos")]
        if let Some(inicio) = super::ffi::inicio_proceso(pid).filter(|i| *i > 0 && pid > 1) {
            if let Some(mut t) = self.titular_operativo(p, h, Some(gen)) {
                t.turno = None;
                self.con_seguimiento(|p, s| s.proceso(p, t.hilo, gen, Some((t, pid, inicio))));
                return;
            }
        }
        p.brecha(Causa::Identidad)
    }
    pub(super) fn observar_baja(&self, h: &str, gen: u64) {
        self.con_seguimiento(|p, s| s.proceso(p, p.alias("hilo", &[h.as_bytes()]), gen, None));
    }
    pub(super) fn observar_permiso(
        &self,
        h: &str,
        gen: u64,
        id: &str,
        usuario: bool,
        pendiente: bool,
        cancelado: bool,
    ) {
        let Some(p) = &self.operativa else { return };
        let op = p.alias("permiso", &[h.as_bytes(), &gen.to_be_bytes(), id.as_bytes()]);
        let t = if pendiente {
            self.titular_operativo(p, h, Some(gen))
        } else {
            None
        };
        self.con_seguimiento(|p, s| {
            if pendiente {
                let Some(t) = t else {
                    return p.brecha(Causa::Identidad);
                };
                if s.permisos.len() >= 1024 {
                    return p.brecha(Causa::Cola);
                }
                if s.permisos.contains_key(&op) {
                    return;
                }
                let causa = if usuario { Causa::Usuario } else { Causa::Permiso };
                p.emitir(
                    &t,
                    Tipo::Espera,
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        causa: Some(causa),
                        ..Default::default()
                    },
                );
                s.permisos.insert(op, (t, causa, Instant::now()));
            } else if let Some((t, causa, inicio)) = s.permisos.remove(&op) {
                let d = Datos {
                    operacion: Some(op),
                    causa: Some(causa),
                    duracion: Some(inicio.elapsed().as_millis() as u64),
                    ..Default::default()
                };
                p.emitir(&t, Tipo::Salida, Calidad::Directa, d);
                if cancelado {
                    p.emitir(
                        &t,
                        Tipo::Cancelacion,
                        Calidad::Directa,
                        Datos {
                            operacion: Some(op),
                            causa: Some(Causa::Cancelada),
                            ..Default::default()
                        },
                    )
                }
            }
        });
    }
    pub(super) fn observar_pausa(&self, h: &str, pausa: bool) {
        let Some(p) = &self.operativa else { return };
        let Some(t) = self.titular_operativo(p, h, None) else {
            return p.brecha(Causa::Identidad);
        };
        self.con_seguimiento(|p, s| {
            if pausa {
                if s.pausas.contains_key(&t.chat) {
                    return;
                }
                if s.pausas.len() >= 1024 {
                    return p.brecha(Causa::Cola);
                }
                let op = p.operacion_local("pausa", &t.chat);
                p.emitir(
                    &t,
                    Tipo::Pausa,
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        causa: Some(Causa::Cola),
                        ..Default::default()
                    },
                );
                s.pausas.insert(t.chat, (t, op));
            } else if let Some((anterior, op)) = s.pausas.remove(&t.chat) {
                p.emitir(
                    &anterior,
                    Tipo::Reanudacion,
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        causa: Some(Causa::Cola),
                        ..Default::default()
                    },
                );
            }
        });
    }
}

impl NucleoDaemon {
    pub(super) fn observar_consulta(&self, id: &str, origen: &MetaHilo, destino: &MetaHilo) {
        self.con_seguimiento(|p, s| {
            let Some((a, b)) = origen
                .chat_id
                .as_ref()
                .zip(destino.chat_id.as_ref())
                .filter(|(a, b)| !a.is_empty() && !b.is_empty())
            else {
                return p.brecha(Causa::Identidad);
            };
            let flujo = if !origen.flujo_id.is_empty() {
                &origen.flujo_id
            } else {
                &destino.flujo_id
            };
            let revision = if flujo.is_empty() {
                0
            } else if let Some(r) = self.revision_observada(flujo) {
                r
            } else {
                return p.brecha(Causa::Identidad);
            };
            if s.consultas.len() >= 1024 {
                return p.brecha(Causa::Cola);
            }
            s.consultas
                .entry(p.alias("consulta", &[id.as_bytes()]))
                .or_insert(Consulta {
                    origen: p.alias("chat", &[a.as_bytes()]),
                    hilo_destino: p.alias("hilo", &[destino.hilo_id.as_bytes()]),
                    chat_destino: p.alias("chat", &[b.as_bytes()]),
                    revision,
                    flujo: (!flujo.is_empty()).then(|| p.alias("flujo", &[flujo.as_bytes()])),
                    ejecutor: None,
                });
        });
    }
    pub(super) fn observar_encargo(&self, orden: &Value) {
        let Some(p) = &self.operativa else { return };
        let (Some(h), Some(gen), Some(id), Some(turno)) = (
            orden["hilo"].as_str(),
            orden["gen"].as_u64(),
            orden["consultaId"].as_str(),
            orden["turnoId"].as_str(),
        ) else {
            return;
        };
        let Some(mut t) = self.titular_operativo(p, h, Some(gen)) else {
            return p.brecha(Causa::Identidad);
        };
        let clave = p.alias("consulta", &[id.as_bytes()]);
        self.con_seguimiento(|p, s| {
            let Some(c) = s.consultas.get_mut(&clave) else {
                return;
            };
            if c.hilo_destino != t.hilo || c.chat_destino != t.chat || c.ejecutor.is_some() {
                return p.brecha(Causa::Identidad);
            }
            t.flujo = c.flujo;
            t.revision = Some(c.revision);
            t.turno = p.turno(turno);
            let tarea = p.alias("encargo", &[&clave, turno.as_bytes()]);
            p.emitir(
                &t,
                Tipo::Tarea,
                Calidad::Directa,
                Datos {
                    operacion: Some(tarea),
                    padre: Some(clave),
                    ..Default::default()
                },
            );
            c.ejecutor = Some(t);
        });
    }
    pub(super) fn observar_deposito(&self, id: &str, h: &str, turno: &str, estado: &str, deposito: bool) {
        self.con_seguimiento(|p, s| {
            let clave = p.alias("consulta", &[id.as_bytes()]);
            let Some(c) = s.consultas.remove(&clave) else {
                return;
            };
            let Some(t) = c
                .ejecutor
                .filter(|t| t.hilo == p.alias("hilo", &[h.as_bytes()]) && t.turno == p.turno(turno))
            else {
                return p.brecha(Causa::Identidad);
            };
            let tarea = p.alias("encargo", &[&clave, turno.as_bytes()]);
            let causa = match estado {
                "respondida" => Causa::Ok,
                "cancelada" => Causa::Cancelada,
                _ => Causa::Error,
            };
            p.emitir(
                &t,
                Tipo::Termino,
                Calidad::Directa,
                Datos {
                    operacion: Some(tarea),
                    padre: Some(clave),
                    causa: Some(causa),
                    ..Default::default()
                },
            );
            if deposito && causa == Causa::Ok {
                let op = p.alias("deposito", &[&clave, &c.origen, &c.revision.to_be_bytes()]);
                p.emitir(
                    &t,
                    Tipo::Entrega,
                    Calidad::Directa,
                    Datos {
                        operacion: Some(op),
                        padre: Some(tarea),
                        destino: Some(c.origen),
                        ..Default::default()
                    },
                );
            }
        });
    }
}

#[derive(Default)]
pub(super) struct Legado(HashMap<String, (u64, Option<String>)>);
impl Legado {
    pub(super) fn vincular(&mut self, h: &str, id: Option<&str>) {
        if let Some((_, clave)) = self.0.get_mut(h) {
            *clave = super::super::telemetria::clave_turno(id);
        }
    }
    pub(super) fn clave(&mut self, h: &str, gen: u64, tipo: &str) -> Option<String> {
        if tipo == "iniciado" {
            if self.0.len() < 1024 || self.0.contains_key(h) {
                let actual = self.0.entry(h.to_owned()).or_insert((gen, None));
                if actual.0 != gen {
                    *actual = (gen, None)
                }
            }
            return None;
        }
        let (_, id) = self.0.get_mut(h).filter(|(g, _)| *g == gen)?;
        if tipo == "terminado" {
            return self.0.remove(h)?.1;
        }
        if tipo == "turno" {
            id.take()
        } else {
            id.clone()
        }
    }
}
