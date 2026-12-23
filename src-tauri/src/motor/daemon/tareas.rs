//! Transiciones durables y reconciliación de tareas.

#![forbid(unsafe_code)]
use super::diario::{clave_retencion, AmbitoRetencion, uuid, Diario, Escritura, Orden, Tarea, SIETE_DIAS};
use super::*;

fn error(e: impl Into<String>) -> Value {
    json!({"ok":false,"error":e.into()})
}
type R<T> = Result<T, String>;
mod auto_cuota;
const PLAZO_TURNO_MS: u64 = 6 * 60 * 60 * 1000;
const VIDA_MENSAJE_MS: u64 = 24 * 60 * 60 * 1000;

pub(super) struct FinConsulta {
    id: String,
    hilo: String,
    turno: String,
    estado: &'static str,
    respuesta: Option<String>,
}

#[derive(Default)]
pub(super) struct Tareas {
    turnos_reconciliados: AtomicBool,
    diario: Mutex<Option<Diario>>,
    pub(super) ciclo_boveda: Mutex<()>,
    pub(super) altas: Mutex<HashMap<String, u64>>,
    hermetico_pendiente: AtomicBool,
    ilegible: AtomicBool,
    compactar_hermetico: Mutex<[Option<Diario>; 2]>,
    receptor: Mutex<Option<(String, u32, u64)>>,
    #[cfg(test)]
    punto: Mutex<Option<String>>,
    #[cfg(test)]
    caido: AtomicBool,
}

impl NucleoDaemon {
    pub(super) fn diario_ilegible(&self) -> bool {
        self.tareas.ilegible.load(Ordering::Acquire)
    }

    pub(super) fn diario(&self) -> Option<Diario> {
        mutex(&self.tareas.diario).clone()
    }

    pub(super) fn abrir_diario(&self, dek: &[u8; 32]) -> R<bool> {
        let diario = match self.diario() {
            Some(d) => d,
            None => Diario::abrir(&carpeta_run_privada(&self.base)?, false)?,
        };
        let dek = Zeroizing::new(*dek);
        let migrar = self.daemon_propietario;
        let legible = match diario.escribir(move |w| {
            w.desbloquear(&dek)?;
            if migrar || CONTINUIDAD {
                w.transaccion(|w| {
                    w.migrar_retenciones_legadas()?;
                    w.conciliar_guias()?;
                    if !migrar { w.comprobar_exportacion()?; }
                    Ok(())
                })?;
            }
            Ok(())
        }) {
            Ok(_) => true,
            Err(e) if e == diario::DIARIO_ILEGIBLE => false,
            Err(e) => return Err(e),
        };
        self.tareas.ilegible.store(!legible, Ordering::Release);
        *mutex(&self.tareas.diario) = Some(diario);
        if !legible {
            self.cancelar_permisos_hermetico();
            self.cancelar_orquestacion_hermetica();
            super::super::bitacora::seguridad(
                "warn",
                "daemon",
                "abrir_diario",
                "daemon",
                "diario_ilegible",
                json!({}),
            );
        }
        Ok(legible)
    }

    pub(super) fn traspasar_diario(&self, dek: &[u8; 32]) -> R<()> {
        let d = self.diario().ok_or("Diario no disponible")?;
        let ultimo = d.leer_carga(|w| w.ultimo_traspaso())?;
        if self.daemon_propietario {
            if !ultimo.as_ref().is_some_and(|(_, dir)| dir == "al_diario") {
                self.cargar_colas(dek)?;
                self.cargar_permisos(dek)?;
                let colas = self.colas_legadas();
                let permisos = self.permisos_legados();
                let n = ultimo.map_or(1, |(n, _)| n + 1);
                self.mutar(move|w| {
                    let mut ids=Vec::new();
                    for (h,mut carga) in colas {
                        let id=format!("traspaso-{n}-{}",carga["itemId"].as_str().ok_or("Mensaje legado sin identidad")?);
                        carga["itemId"]=json!(id);
                        w.cambiar(&id,Tarea::nueva(&id,&h,carga["convId"].as_str().unwrap_or(""),"mensaje"),0,&carga,true)?;
                        ids.push(id);
                    }
                    for (h,carga) in permisos {
                        let identidad=json!([n,{"hiloId":h,"gen":carga["gen"],"requestId":carga["requestId"]}]);
                        let id=hex::encode(Sha256::digest(identidad.to_string().as_bytes()));
                        w.cambiar(&id,Tarea::nueva(&id,&h,"","permiso"),0,&carga,true)?;
                        ids.push(id);
                    }
                    w.traspaso(n,"al_diario",&ids)
                })?;
                if self.fila_punto("migracion_antes_de_borrar") {
                    return Err("DAEMON_CAIDO".into());
                }
            }
            self.restaurar_permisos_diario()?;
            match fs::remove_file(self.archivo_colas()) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            self.borrar_permisos_cifrados();
            diario::sincronizar_dir(&self.run_dir())?;
        } else if let Some((n, dir)) = ultimo.filter(|(_, dir)| dir == "al_diario") {
            let _ = dir;
            d.leer_carga(|w| w.comprobar_exportacion())?;
            self.reconciliar_exportacion(&d)?;
            let (colas, permisos) = d.leer_carga(|w| {
                let mut colas = Vec::new();
                let mut permisos = Vec::new();
                for t in w.vivas()?.into_iter().filter(|t| t.estado == "pendiente") {
                    if t.clase == "mensaje" {
                        colas.push((t.hilo_id.clone(), w.carga(&t)?));
                    }
                    if t.clase == "permiso" {
                        permisos.push(w.carga(&t)?);
                    }
                }
                Ok((colas, permisos))
            })?;
            self.exportar_colas(dek, colas)?;
            self.exportar_permisos(dek, permisos)?;
            if self.fila_punto("reexportacion_antes_de_borrar") {
                return Err("DAEMON_CAIDO".into());
            }
            self.mutar(move |w| {
                let mut ids = Vec::new();
                for t in w.vivas()? {
                    let (estado, motivo) = match (&*t.clase, &*t.estado) {
                        ("mensaje" | "permiso", "pendiente") => ("traspasada", "traspasada"),
                        ("mensaje" | "permiso", "en_curso") => ("fallida", "incierto"),
                        _ => ("cancelada", "traspasada"),
                    };
                    w.paso(&t, estado, motivo, &Value::Null)?;
                    ids.push(t.tarea);
                }
                w.traspaso(n + 1, "al_legado", &ids)
            })?;
        }
        Ok(())
    }

    fn reconciliar_exportacion(&self, d: &Diario) -> R<()> {
        let ordenes = d.leer_carga(|w| w.ordenes_incompletas())?;
        let respuestas: Vec<_> = ordenes
            .into_iter()
            .filter(|o| matches!(o.tipo.as_str(), "enviar" | "responder_permiso"))
            .map(|o| {
                let r = diario::consultar_archivo_receptor(&self.run_dir(), &o)
                    .unwrap_or_else(|_| "sin_historial".into());
                (o, r)
            })
            .collect();
        if respuestas.is_empty() {
            return Ok(());
        }
        self.mutar(move |w| {
            for (o, r) in respuestas {
                let id = if o.tipo == "enviar" {
                    o.valor["itemId"].as_str()
                } else {
                    Some(o.tarea.as_str())
                };
                let Some(id) = id else {
                    continue;
                };
                let Some(t) = w
                    .tarea(id)?
                    .filter(|t| t.estado == "en_curso" && !t.cancelando)
                else {
                    continue;
                };
                match r.as_str() {
                    "ejecutada" => {
                        w.paso(&t, "terminada", "ok", &Value::Null)?;
                        w.fase(&o.id, "ejecutada")?;
                    }
                    "desconocida" => {
                        let mut carga = w.carga(&t)?;
                        if t.clase == "permiso" {
                            carga["estado"] = json!("pendiente");
                            carga["decision"] = Value::Null;
                            carga["por"] = json!("sistema");
                        }
                        w.paso(&t, "pendiente", "ok", &carga)?;
                        w.fase(&o.id, "fallida")?;
                    }
                    _ => {
                        w.paso(&t, "fallida", "incierto", &Value::Null)?;
                        w.fase(&o.id, "fallida")?;
                    }
                }
            }
            Ok(())
        })
    }

    pub(super) fn marca_hermetica(&self) -> PathBuf {
        self.run_dir().join("hermetico.pendiente")
    }

    pub(super) fn hay_cierre_pendiente(&self) -> bool {
        self.tareas.hermetico_pendiente.load(Ordering::Acquire)
            || self.marca_hermetica().try_exists().unwrap_or(true)
    }

    pub(super) fn descartar_llaves_diario(&self) {
        if let Some(d) = self.diario() {
            d.soltar_llaves();
        }
        *mutex(&self.tareas.receptor) = None;
    }

    pub(super) fn cerrar_diario(&self) {
        let run = self.run_dir();
        let existe = [
            "diario.v1.db",
            "salida-app.v1.db",
            "diario.sal",
            "salida-app.sal",
        ]
        .iter()
        .any(|nombre| run.join(nombre).try_exists().unwrap_or(true));
        if existe || self.hay_cierre_pendiente() {
            self.tareas
                .hermetico_pendiente
                .store(true, Ordering::Release);
            self.intentar_cierre_pendiente();
        }
    }

    fn registrar_error_hermetico(accion: &str) {
        super::super::bitacora::seguridad(
            "warn",
            "daemon",
            accion,
            "daemon",
            "reintento_pendiente",
            json!({}),
        );
    }

    fn intentar_cierre_pendiente(&self) {
        if self.completar_hermetico().is_err() {
            Self::registrar_error_hermetico("cierre_hermetico_diario");
        }
    }

    fn completar_hermetico(&self) -> R<()> {
        let run = self.run_dir();
        let marca = self.marca_hermetica();
        let contenido = match fs::read_to_string(&marca) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !self.tareas.hermetico_pendiente.load(Ordering::Acquire) {
                    return Ok(());
                }
                diario::escritura_sincronizada(&marca, b"pendiente")?;
                "pendiente".into()
            }
            Err(e) => return Err(e.to_string()),
        };
        for nombre in ["diario", "salida-app"] {
            for ruta in [
                run.join(format!("{nombre}.sal")),
                run.join(format!(".{nombre}.sal.tmp")),
            ] {
                match fs::remove_file(ruta) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            diario::sincronizar_dir(&run)?;
            if nombre == "diario" && self.fila_punto("entre_sales") {
                return Ok(());
            }
        }
        let epoca = if contenido == "pendiente" {
            let epoca_bandeja = self.bandeja_en_cierre(&run, || Diario::epoca_existente(&run, true))?
                .unwrap_or(0);
            let anterior = Diario::epoca_existente(&run, false)?.max(epoca_bandeja);
            let nueva = anterior.checked_add(1).ok_or("Época del diario agotada")?;
            diario::escritura_sincronizada(&marca, nueva.to_string().as_bytes())?;
            nueva
        } else {
            contenido
                .parse::<u64>()
                .map_err(|_| "Marca hermética inválida")?
        };
        for (i, nombre) in ["diario", "salida-app"].into_iter().enumerate() {
            if !run
                .join(format!("{nombre}.v1.db"))
                .try_exists()
                .map_err(|e| e.to_string())?
            {
                continue;
            }
            if i == 1 {
                if let Some(d) = self.bandeja_en_cierre(&run, || {
                    let d = Diario::abrir_para_borrado(&run, true)?;
                    d.escribir(move |w| w.hermetico(epoca))?;
                    Ok(d)
                })? {
                    mutex(&self.tareas.compactar_hermetico)[i] = Some(d);
                }
            } else {
                let d = self.diario()
                    .map_or_else(|| Diario::abrir_para_borrado(&run, false), Ok)?;
                let cambios = d.escribir(move |w| w.hermetico(epoca))?;
                self.publicar_tareas(&d, cambios);
                mutex(&self.tareas.compactar_hermetico)[i] = Some(d);
            }
        }
        fs::remove_file(marca).map_err(|e| e.to_string())?;
        diario::sincronizar_dir(&run)?;
        self.tareas
            .hermetico_pendiente
            .store(false, Ordering::Release);
        Ok(())
    }

    fn bandeja_en_cierre<T>(&self, run: &Path, operar: impl FnOnce() -> R<T>) -> R<Option<T>> {
        match operar() {
            Ok(valor) => Ok(Some(valor)),
            Err(_) if Diario::bandeja_corrupta(run) => {
                let anterior = mutex(&self.tareas.compactar_hermetico)[1].take();
                if let Some(d) = anterior {
                    d.retirar()?;
                }
                diario::Diario::borrar_archivos(run, "salida-app")?;
                super::super::bitacora::seguridad(
                    "warn", "daemon", "bandeja_hermetica", "daemon", "corrupcion_descartada", json!({}),
                );
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub(super) fn compactacion_hermetica_pendiente(&self) -> bool {
        mutex(&self.tareas.compactar_hermetico)
            .iter()
            .any(Option::is_some)
    }

    pub(super) fn mantenimiento_hermetico(&self) {
        if self.hay_cierre_pendiente() {
            if let Ok(_ciclo) = self.tareas.ciclo_boveda.try_lock() {
                self.intentar_cierre_pendiente();
            }
        }
        let pendientes = std::mem::take(&mut *mutex(&self.tareas.compactar_hermetico));
        for (i, d) in pendientes.into_iter().enumerate() {
            if let Some(d) = d {
                if d.escribir(|w| w.compactar()).is_err() {
                    Self::registrar_error_hermetico("compactar_diario_hermetico");
                    mutex(&self.tareas.compactar_hermetico)[i].get_or_insert(d);
                }
            }
        }
    }

    fn publicar_tareas(&self, d: &Diario, cambios: Vec<Tarea>) {
        if cambios.is_empty() {
            return;
        }
        let instancia = d.instancia().unwrap_or_default();
        for t in cambios {
            let mut ev = if matches!(t.clase.as_str(), "modelo" | "turno" | "mensaje")
            {
                let Ok(resumen) = d.leer_carga(|w| w.resumen_tarea(&t)) else {
                    self.bus.publicar("orquestacion", "tareas_resincronizar", json!({}));
                    return;
                };
                resumen
            } else {
                json!(t)
            };
            ev["instancia"] = json!(instancia);
            self.bus.publicar("orquestacion", "tarea_estado", ev);
        }
    }

    pub(super) fn mutar<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Escritura<'_>) -> R<T> + Send + 'static,
    ) -> R<T> {
        if self.tareas.ilegible.load(Ordering::Acquire) {
            return Err(diario::DIARIO_ILEGIBLE.into());
        }
        let d = self.diario().ok_or("DAEMON_LOCKED")?;
        let r = d.escribir_lote(move |w| w.transaccion(f));
        if r.is_err() && r.as_ref().err().is_some_and(|e| e == "DIARIO_LLENO") {
            if let Ok(e) = d.estado() {
                self.bus
                    .publicar("orquestacion", "diario_presion", e["presion"].clone());
            }
        }
        let (resultado, cambios) = r?;
        self.publicar_tareas(&d, cambios);
        Ok(resultado)
    }

    #[allow(unused_variables)]
    fn fila_punto(&self, punto: &str) -> bool {
        #[cfg(test)]
        if mutex(&self.tareas.punto).as_deref() == Some(punto) {
            self.tareas.caido.store(true, Ordering::SeqCst);
            return true;
        }
        false
    }

    pub(super) fn fila_caido(&self) -> bool {
        #[cfg(test)]
        {
            self.tareas.caido.load(Ordering::SeqCst)
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    pub(super) fn enviar_orden_durable(&self, o: Orden) -> R<()> {
        if self.esta_bloqueado() || self.fila_caido() || self.fila_punto("tras_intencion") {
            return Ok(());
        }
        let _identidad = if let Some(d) = self.diario().filter(|_| matches!(o.tipo.as_str(), "enviar" | "aplicar_modelo")) {
            if d.leer_carga(|w| w.es_operacion_legada(&o.tarea))? {
                let identidad = mutex(&self.identidades_io);
                let ambito = self.ambito_retencion(&o.hilo);
                if d.leer_carga(|w| w.orden_legada_bloqueada(&o, &ambito))? {
                    return Ok(());
                }
                Some(identidad)
            } else { None }
        } else { None };
        let mut valor = o.valor.clone();
        if matches!(o.tipo.as_str(), "cancelar" | "cancelar_forzada") {
            if !self.cancelacion_del_turno_vigente(&o) {
                return Err("La cancelación pertenece a otro turno o conversación".into());
            }
            if let Some(gen) = self.gen_alojado(&o.hilo) {
                let identidad = self.identidad_turno_alojado(&o.hilo, gen);
                if identidad["chatId"].is_string() {
                    valor["soloMotorAlojado"] = json!({"chatId":identidad["chatId"],"gen":gen,
                        "sesionMotor":identidad["sesionMotor"]});
                }
            }
        }
        if let Some(d) = self.diario() {
            if let Ok(e) = d.estado() {
                valor["epocaClave"] = e["epocaClave"].clone();
            }
        }
        valor["instanciaEsperada"] = json!(o.instancia);
        valor["emitidaEn"] = json!(o.emitida);
        if o.tipo == "enviar" && valor["c12"].is_object()
            && (self.gen_alojado(&o.hilo).is_some() || mutex(&self.orquestacion.puerto).is_some()) {
            if let Err(e) = self.expandir_envio(&mut valor) {
                self.confirmar_orden_durable(&json!({"ordenId":o.id,"fase":"ejecutada","ok":false,"error":e}))?;
                return Err(e);
            }

            if valor["preguntaVisible"]["texto"].is_string() && valor["preguntaVisible"]["ts"].is_u64() {
                valor["preguntaVisible"]["itemC12"] = valor["itemId"].clone();
            }
        }
        self.ordenar_motor(valor)?;
        self.fila_punto("tras_efecto");
        Ok(())
    }

    fn cancelacion_del_turno_vigente(&self, o: &Orden) -> bool {
        let Some(meta) = self.meta_tareas(&o.hilo) else { return false; };
        let gen = self.gen_alojado(&o.hilo);
        self.diario().is_some_and(|d| d.leer_carga(|w| {
            let Some(t) = w.tarea(&o.tarea)?.filter(|t| t.clase == "turno" && t.cancelando && !t.finalizada()) else {
                return Ok(false);
            };
            Ok(turno_de_chat(&t, &w.carga(&t)?, &meta, gen))
        }).unwrap_or(false))
    }

    pub(super) fn abrir_turno_alojado(&self, hilo: &str, conv: &str, id: &str, gen: u64) -> R<()> {
        if self.es_hilo_dag(hilo) {
            return Ok(());
        }
        self.abrir_turno_identificado(hilo, conv, id, gen, self.identidad_turno_alojado(hilo, gen))
    }

    fn abrir_turno_identificado(&self, hilo: &str, conv: &str, id: &str, gen: u64, identidad: Value) -> R<()> {
        let (h, c, id) = (hilo.to_owned(), conv.to_owned(), id.to_owned());
        self.mutar(move |w| {
            if let Some(t) = w.viva_en_conversacion(&h, "turno", &c, identidad["chatId"].as_str(), Some(gen))? {
                if t.tarea == id && t.conv_id == c && !t.cancelando { return Ok(()); }
                return Err("El hilo ya tiene un turno activo".into());
            }
            let carga = json!({"gen":gen,"convId":c,"alojamiento":identidad});
            let t = w.cambiar(&id, Tarea::nueva(&id, &h, &c, "turno"), 0, &carga, true)?;
            w.paso(&t, "en_curso", "ok", &carga).map(|_| ())
        })
    }

    fn identidad_turno_alojado(&self, hilo: &str, gen: u64) -> Value {
        mutex(&self.estado).sesiones.get(hilo)
            .filter(|s| s.alojada && s.gen == Some(gen))
            .map_or(Value::Null, |s| self.identidad_de_sesion(s, gen))
    }

    fn identidad_de_sesion(&self, s: &ContenedorSesion, gen: u64) -> Value {
        json!({"instancia":self.instancia_proceso,"gen":gen,"chatId":s.chat_id,
            "sesionMotor":s.sesion_motor,"proveedor":s.meta.proveedor})
    }

    pub(super) fn abrir_continuacion(&self, s: &mut ContenedorSesion, gen: u64) -> R<String> {
        let id = uuid()?;
        self.abrir_turno_identificado(&s.meta.sesion_id, &s.conv_espacio, &id, gen, self.identidad_de_sesion(s, gen))?;
        let mut pregunta = PreguntaTurno::nueva(&id, s.conv_id(), "", &Value::Null, 0);
        pregunta.continuacion = true;
        s.turno.pregunta = Some(pregunta);
        Ok(id)
    }

    pub(super) fn guardar_avance_alojado(&self, cont: &mut ContenedorSesion, gen: u64, tipo: &str, finalizado: bool) {
        let (Some(pregunta), Some(chat)) = (&cont.turno.pregunta, &cont.chat_id) else { return; };
        if self.es_hilo_dag(&cont.meta.sesion_id) || cont.sesion_motor.is_empty() || cont.gen != Some(gen) {
            return;
        }
        if tipo == "texto" && cont.turno.avance_guardado.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
            return;
        }
        cont.turno.avance_guardado = Some(Instant::now());
        let turno = &cont.turno;
        let mut inicio = turno.texto.len().saturating_sub(2048);
        while !turno.texto.is_char_boundary(inicio) { inicio += 1; }
        let desde = turno.herramientas.len().saturating_sub(16);
        let herramientas: Vec<_> = turno.herramientas[desde..].iter().filter_map(|h| {
            let id = h["id"].as_str().filter(|id| id.len() <= 96)?;
            Some(json!({"id":id,"confirmada":h["resultado"].is_object()}))
        }).collect();
        let avance = json!({"texto":&turno.texto[inicio..],"textoTruncado":inicio != 0,
            "acusesTruncados":herramientas.len() != turno.herramientas.len(),"herramientas":herramientas,
            "finalizado":finalizado});
        let respuesta = finalizado || tipo == "herramienta" || !turno.texto.is_empty();
        let (id, conv, chat, sesion, instancia) = (pregunta.turno_id.clone(), cont.conv_espacio.clone(),
            chat.clone(), cont.sesion_motor.clone(), self.instancia_proceso.clone());
        let _ = self.mutar(move |w| {
            let Some(t) = w.tarea(&id)?.filter(|t| t.clase == "turno"
                && (t.estado == "en_curso" || t.estado == "fallida" && t.motivo == "incierto")
                && (t.conv_id == conv || t.conv_id.is_empty())) else { return Ok(()); };
            let mut carga = w.carga(&t)?;
            let identidad = &carga["alojamiento"];
            if identidad["chatId"] != chat || identidad["gen"] != gen || identidad["instancia"] != instancia
                || identidad["sesionMotor"].as_str().is_none_or(|s| !s.is_empty() && s != sesion)
            {
                return Ok(());
            }
            if respuesta && carga["consultaId"].is_string() {
                w.confirmar_contexto_flujo(&t.tarea)?;
            }

            if t.motivo == "incierto" && finalizado { return Ok(()); }
            carga["alojamiento"]["sesionMotor"] = json!(sesion);
            carga["avanceConfirmado"] = avance;
            w.reemplazar_carga(&t, &carga)
        });
    }

    pub(super) fn reconciliar_turnos_de_otro_daemon(&self) -> R<()> {
        if self.tareas.turnos_reconciliados.load(Ordering::Acquire) {
            return Ok(());
        }
        let instancia = self.instancia_proceso.clone();
        let propietarios = mutex(&self.propietarios_hilo).clone();
        let conversaciones: HashMap<_, _> = self.hilos().into_iter().map(|m| (m.hilo_id.clone(), m)).collect();
        let cierres = self.mutar(move |w| {
            let mut cierres = Vec::new();
            let vivas = w.vivas()?;
            for t in vivas.iter().filter(|t| t.clase == "consulta" && t.estado == "en_curso") {
                let mut carga = w.carga(t)?;
                if carga["instanciaArranqueRol"].as_str().is_some_and(|i| i != instancia) {
                    carga["resultado"] = json!({"respuesta":
                        "El daemon se reinició antes de confirmar el resultado de la consulta al rol. Revisa su pestaña y reintenta la consulta."});
                    w.paso(t, "fallida", "reinicio", &carga)?;
                }
            }
            for t in vivas.into_iter().filter(|t| t.clase == "turno" && t.estado == "en_curso") {
                let mut carga = w.carga(&t)?;
                let anterior = carga["alojamiento"]["instancia"].as_str();

                let legado = anterior.is_none()
                    && carga["convId"] == t.conv_id
                    && turno_legado_verificado(w, &t, &carga)?;
                let acuse = match w.ultimo_acuse_envio(&t.tarea)? {
                    Some(acuse) => Some(acuse),
                    None => acuse_del_mensaje_enviado(w, &t, &carga)?,
                };

                if legado && (acuse.as_ref().is_some_and(|a| matches!(a["fase"].as_str(), Some("intencion" | "entregada")))
                    || propietarios.get(&t.hilo_id).is_some_and(|p| p.vive()
                        && conversaciones.get(&t.hilo_id).is_some_and(|meta| turno_de_chat(&t, &carga, meta, Some(p.generacion)))))
                {
                    continue;
                }
                if !legado && anterior.is_none_or(|a| a == instancia) {
                    continue;
                }
                let completado = !t.cancelando && carga["avanceConfirmado"]["finalizado"] == true
                    && carga["consultaId"].is_null();
                if t.cancelando {
                    w.paso(&t, "cancelada", "forzada", &Value::Null)?;
                } else if completado {
                    w.paso(&t, "terminada", "ok", &json!({"chatId":carga["alojamiento"]["chatId"]}))?;
                } else {
                    if w.anterior_al_apagado_explicito(&t)? {
                        carga["autoBloqueadaPorApagado"] = json!(true);
                    }
                    if let Some(acuse) = acuse {
                        if acuse["fase"] == "intencion" && carga["avanceConfirmado"].is_null()
                            && (carga["itemId"].is_string() || carga["continuacionSinDespacho"] == true)
                            && carga["config"].is_null() && carga["consultaId"].is_null()
                            && carga["reintentos"].as_u64().unwrap_or(0) == 0
                        {
                            if let Some(o) = w.orden(acuse["ordenId"].as_str().unwrap_or(""))? {
                                carga["sinDespachoVerificado"] = json!(o.valor["soloMotorAlojado"].is_object());
                            }
                        }
                        carga["acuseEnvio"] = acuse;
                    }
                    w.paso(&t, "fallida", if legado { "incierto" } else { "reinicio" }, &carga)?;
                }
                if let Some(id) = carga["itemId"].as_str() {
                    if let Some(m) = w.tarea(id)?.filter(|m| m.estado == "en_curso") {
                        if t.cancelando {
                            w.paso(&m, "cancelada", "forzada", &Value::Null)?;
                        } else if completado {
                            if let Some(acuse) = w.ultimo_acuse_envio(&t.tarea)?
                                .filter(|a| carga["c12"]["admision"] != 1 || matches!(a["fase"].as_str(), Some("entregada" | "ejecutada"))) {
                                confirmar_mensaje_enviado(w, &t, &carga, acuse["ordenId"].clone())?;
                            } else if carga["c12"]["admision"] == 1 {
                                let pendiente = w.carga(&m)?;
                                w.paso(&m, "en_curso", "incierto", &pendiente)?;
                            } else {
                                w.paso(&m, "terminada", "ok", &Value::Null)?;
                            }
                        } else if carga["sinDespachoVerificado"] != true {
                            let mut pendiente = w.carga(&m)?;
                            pendiente["alojamiento"] = carga["alojamiento"].clone();
                            w.paso(&m, "fallida", "incierto", &pendiente)?;
                        }
                    }
                }
                if completado {
                    let ultima = w.ultimo_acuse_envio(&t.tarea)?;
                    for o in w.ordenes_incompletas()?.into_iter().filter(|o| o.tarea == t.tarea) {
                        let corresponde = o.tipo == "enviar" && o.fase == "entregada"
                            && ultima.as_ref().is_some_and(|a| a["ordenId"] == o.id);
                        w.fase(&o.id, if carga["c12"]["admision"] != 1 || corresponde { "ejecutada" } else { "fallida" })?;
                    }
                } else {
                    w.retirar_intenciones(&t.tarea)?;
                }
                let estado = if t.cancelando { "cancelada" } else { "error" };
                cierres.extend(cerrar_consulta_del_turno(w, &t, &carga, estado, None)?);
            }
            Ok(cierres)
        })?;
        for fin in cierres {
            self.aplicar_fin_consulta(fin);
        }
        self.tareas.turnos_reconciliados.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn recibir_orden_alojada(&self, id: &str) -> bool {
        let id = id.to_owned();
        self.mutar(move |w| {
            if w.orden(&id)?.is_some_and(|o| o.fase == "intencion") {
                w.fase(&id, "entregada")?;
                return Ok(true);
            }
            Ok(false)
        }).unwrap_or(false)
    }

    pub(super) fn fila_mantenimiento(&self, compactar: bool) {
        if self.esta_bloqueado() || self.fila_caido() {
            return;
        }
        let Some(d) = self.diario() else {
            return;
        };
        self.conciliar_cierres();
        self.reconciliar_arranques_consulta();
        self.reconciliar_intenciones_sin_despacho(&d);
        let ahora = ahora_ms();
        let (vivas, ordenes) = match d.leer_carga(|w| Ok((w.vivas()?, w.ordenes_incompletas()?))) {
            Ok(r) => r,
            Err(_) => return,
        };
        let ultimos: HashMap<_, _> = mutex(&self.estado)
            .sesiones
            .iter()
            .map(|(h, s)| (h.clone(), s.meta.actualizado_ms))
            .collect();
        let muertos: HashSet<_> = mutex(&self.propietarios_hilo)
            .iter()
            .filter(|(_, p)| !p.vive())
            .map(|(h, _)| h.clone())
            .collect();

        for t in vivas.iter().filter(|t| t.estado=="reintentable" && t.motivo=="cuota") {
            let caducada=d.leer_carga(|w| {
                let c=w.carga(t)?;
                Ok(c["reservaAuto"]["instante"].as_u64().is_some_and(|inicio|
                    c["alojamiento"]["instancia"]!=self.instancia_proceso || ahora.saturating_sub(inicio)>=300_000))
            });
            if let Ok(true)=caducada {
                let anterior=t.clone();
                let _=self.mutar(move |w| {
                    if w.tarea(&anterior.tarea)?.is_some_and(|t|t.rev==anterior.rev) &&
                        w.carga(&anterior)?["reservaAuto"].is_object() {
                        w.paso(&anterior,"fallida","cuota",&Value::Null)?;
                    }
                    Ok(())
                });
            }
        }
        let vencidas: Vec<_> = vivas
            .into_iter()
            .filter_map(|t| {
                let muerto = muertos.contains(&t.hilo_id)
                    && t.estado == "en_curso"
                    && matches!(t.clase.as_str(), "turno" | "flujo");
                if muerto {
                    return Some((t, "reinicio"));
                }
                if t.cancelando || (t.clase == "mensaje" && t.motivo == "incierto") {
                    return None;
                }
                let actividad = ultimos.get(&t.hilo_id).copied().unwrap_or(0);
                let intervalo = match t.clase.as_str() {
                    "mensaje" => VIDA_MENSAJE_MS,
                    "permiso" | "modelo" => 24 * 60 * 60 * 1000,
                    "rama" => 2 * 60 * 1000,
                    "consulta" => 30 * 60 * 1000,
                    _ => PLAZO_TURNO_MS,
                };
                let referencia = if matches!(t.clase.as_str(), "turno" | "flujo" | "consulta") {
                    t.ts.max(actividad)
                } else {
                    t.ts
                };
                let agota = ahora.saturating_sub(referencia) >= intervalo
                    || t.clase == "consulta" && ahora.saturating_sub(t.ts) >= 6 * 60 * 60 * 1000;
                agota.then_some((t, "vencida"))
            })
            .collect();
        if !vencidas.is_empty() {
            let cierres = self.mutar(move |w| {
                let mut consultas = Vec::new();
                for (t, motivo) in vencidas {
                    if w.tarea(&t.tarea)?.is_some_and(|v| v.rev == t.rev) {
                        if t.clase == "turno" {
                            let carga = w.carga(&t)?;
                            let estado = if t.cancelando { "cancelada" } else { "error" };
                            consultas
                                .extend(cerrar_consulta_del_turno(w, &t, &carga, estado, None)?);
                        }
                        if t.cancelando {
                            w.paso(&t, "cancelada", "forzada", &Value::Null)?;
                        } else {
                            w.paso(
                                &t,
                                if motivo == "reinicio" {
                                    "fallida"
                                } else {
                                    "expirada"
                                },
                                motivo,
                                &Value::Null,
                            )?;
                        }
                        w.retirar_intenciones(&t.tarea)?;
                    }
                }
                Ok(consultas)
            });
            for fin in cierres.unwrap_or_default() {
                self.aplicar_fin_consulta(fin);
            }
        }

        for o in ordenes
            .into_iter()
            .filter(|o| ahora.saturating_sub(o.emitida) >= 4000)
        {
            if matches!(o.tipo.as_str(), "cancelar" | "cancelar_forzada") && !self.cancelacion_del_turno_vigente(&o) {
                continue;
            }
            let cancelacion = matches!(
                o.tipo.as_str(),
                "cancelar" | "cancelar_forzada" | "cancelar_flujo"
            );
            if !cancelacion && o.fase == "entregada" {
                continue;
            }
            if !cancelacion
                && self.receptor_pid().is_none()
                && mutex(&self.orquestacion.puerto).is_none()
            {
                if ahora.saturating_sub(o.emitida) >= 10_000 {
                    let _ = self
                        .estado_orden_durable(&json!({"ordenId":o.id,"estado":"sin_historial"}));
                }
                continue;
            }
            let requiere_forzar = o.tipo == "cancelar"
                && (self.receptor().is_some() || self.gen_alojado(&o.hilo).is_some());
            if requiere_forzar {
                let id = o.id.clone();
                let mut orden = o.valor.clone();
                orden["tipo"] = json!("cancelar_forzada");
                if let Ok(Some(o)) = self.mutar(move |w| {
                    let Some(t) = w
                        .tarea(&o.tarea)?
                        .filter(|t| t.cancelando && !t.finalizada())
                    else {
                        return Ok(None);
                    };
                    let actual = w.orden(&id)?;
                    if actual.is_none_or(|x| !matches!(x.fase.as_str(), "intencion" | "entregada"))
                    {
                        return Ok(None);
                    }
                    w.fase(&id, "fallida")?;
                    w.guardar_orden(&orden, &t, &w.receptor()?).map(Some)
                }) {
                    let _ = self.enviar_orden_durable(o);
                }
            } else {
                let _ = self
                    .ordenar_motor(json!({"tipo":"orden_estado","hilo":o.hilo,"ordenId":o.id,
                    "instanciaEsperada":o.instancia,"emitidaEn":o.emitida}));
            }
        }
        if compactar && !self.tareas.ilegible.load(Ordering::Acquire) {
            let _ = self.recoger_envios(&d);
        }
        if compactar
            || d.estado()
                .is_ok_and(|v| v["registros"].as_u64().unwrap_or(0) >= 5_000)
        {
            let _ = self.tareas_accion("diario_compactar", &Value::Null, None);
        }
    }

    pub(super) fn fila_reconciliar(&self) {
        let Some(d) = self.diario() else {
            return;
        };
        if let Ok(ordenes) = d.leer_carga(|w| w.ordenes_para_conciliar()) {
            for o in ordenes {
                let _ = self
                    .ordenar_motor(json!({"tipo":"orden_estado","hilo":o.hilo,"ordenId":o.id,
                    "instanciaEsperada":o.instancia,"emitidaEn":o.emitida}));
            }
        }
    }

    pub(super) async fn fila_encolar_desde_motor(self: &Arc<Self>, hilo: &str, req: &Value) -> Value {
        self.fila_encolar(json!({
            "hiloId":hilo,"id":req["id"],"c12":req["c12"],"mensaje":req["texto"],"adjuntos":req["adjuntos"],"config":req["config"],
            "preguntaVisible":req["preguntaVisible"],"vinculo":req["vinculo"],"desdeRedactor":req["desdeRedactor"],
        })).await
    }

    pub(super) async fn fila_encolar(self: &Arc<Self>, req: Value) -> Value {
        if !req["vinculo"].is_null() || req["desdeRedactor"] == true {
            let n = self.clone();
            return tokio::task::spawn_blocking(move || n.fila_accion("cola_encolar", &req, None))
                .await.unwrap_or_else(|_| error("Falló la operación de cola"));
        }
        if self.tareas.ilegible.load(Ordering::Acquire) {
            return error(diario::DIARIO_ILEGIBLE);
        }
        let Some(d) = self.diario() else {
            return error("DAEMON_LOCKED");
        };
        let entrada = match self.datos_encolar(&req) {
            Ok(e) => e,
            Err(e) => return error(e),
        };
        let (tarea, carga) = entrada;
        let hilo = tarea.hilo_id.clone();
        let id = tarea.tarea.clone();
        let (h, i) = (hilo.clone(), id.clone());
        let chat = self.clave_detener(&h);
        let retencion = self.ambito_retencion(&h);
        let gen = self.gen_alojado(&h);
        let (evento_chat, evento_conv) = (retencion.chat.clone(), retencion.conv.clone());
        let base = self.base.clone();
        let nuevo = d
            .anotar_lote(move |w| {
                w.transaccion(|w| {
                    contenido_envio::admision::comprobar_anterior(&base, &carga)?;
                    let t = w.cambiar(&i, tarea, 0, &carga, true)?;
                    Ok((t, mensajes_del_chat(w, &retencion)?.len(), w.pausa(&retencion, &chat)?))
                })
            })
            .await;
        match nuevo {
            Ok(((_, pendientes, pausada), cambios)) => {
                self.publicar_tareas(&d, cambios);
                self.bus.publicar(
                    "orquestacion",
                    "cola_estado",
                    json!({"hiloId":hilo,"chatId":evento_chat,"convId":evento_conv,
                        "gen":gen,"pendientes":pendientes,"pausada":pausada}),
                );
                if !pausada
                    && !mutex(&self.estado)
                        .sesiones
                        .get(&hilo)
                        .is_some_and(|s| s.meta.estado == "trabajando")
                {
                    let n = self.clone();
                    tokio::task::spawn_blocking(move || n.fila_avanzar(&hilo))
                        .await
                        .ok();
                }
                json!({"ok":true,"itemId":id,"tareaId":id})
            }
            Err(e) => {
                if e == "DIARIO_LLENO" {
                    if let Ok(v) = d.estado() {
                        self.bus
                            .publicar("orquestacion", "diario_presion", v["presion"].clone());
                    }
                }
                error(e)
            }
        }
    }

    fn datos_encolar(&self, req: &Value) -> R<(Tarea, Value)> {
        if self.esta_bloqueado() {
            return Err("DAEMON_LOCKED".into());
        }
        let hilo = req["hiloId"].as_str().ok_or("Falta hiloId")?.to_owned();
        let meta = self.meta_tareas(&hilo).ok_or("Hilo no registrado")?;
        let conv = meta.conv_id;
        let mensaje = req["mensaje"].as_str().unwrap_or("");
        let adjuntos = req.get("adjuntos").cloned().unwrap_or_else(|| json!([]));
        if req["c12"].is_null() && (!adjuntos.is_array() || mensaje.trim().is_empty() && adjuntos == json!([])) {
            return Err("Mensaje o adjuntos inválidos".into());
        }
        let id = req["id"].as_str().map(str::to_owned).unwrap_or(uuid()?);
        let mut carga = json!({"itemId":id,"mensaje":mensaje,"adjuntos":adjuntos,"convId":conv,"config":req["config"]});
        if req["c12"].is_object() {
            carga = json!({"itemId":id,"c12":req["c12"],"convId":conv,"config":req["config"]});
        }
        if let Some(chat) = meta.chat_id { carga["chatId"] = json!(chat); }
        if let Some(visible) = req.get("preguntaVisible").filter(|v| !v.is_null()) {
            carga["preguntaVisible"] = visible.clone();
        }
        Ok((Tarea::nueva(&id, &hilo, &conv, "mensaje"), carga))
    }

    pub(super) fn fila_conversacion(&self, hilo: &str, anterior: &str, nueva: Option<&str>) {
        if self.diario().is_none() {
            return;
        }
        let (h, a, n) = (
            hilo.to_owned(),
            anterior.to_owned(),
            nueva.map(str::to_owned),
        );
        let meta = self.meta_hilo(hilo);
        let chat = meta.as_ref().and_then(|m| m.chat_id.clone());

        let turno = if a.is_empty() && n.as_deref().is_some_and(|c| !c.is_empty())
            && chat.as_deref().is_some_and(|id| !id.is_empty())
        {
            mutex(&self.estado).sesiones.get(hilo)
                .filter(|s| s.alojada && s.chat_id == chat && Some(&s.conv_espacio) == n.as_ref())
                .and_then(|s| {
                    let p = s.turno.pregunta.as_ref()?;
                    (Some(&p.conv_id) == n.as_ref()).then_some((p.turno_id.clone(), s.gen?, self.instancia_proceso.clone()))
                })
        } else { None };
        let legado_sin_chat = meta.is_some_and(|m| m.chat_id.is_none() && !m.es_nodo_flujo);
        let _ = self.mutar(move |w| {
            if let Some(nueva) = &n {
                if let Some((id, gen, instancia)) = turno {
                    if let Some(mut t) = w.tarea(&id)?.filter(|t| t.hilo_id == h && t.clase == "turno"
                        && t.conv_id.is_empty() && t.estado == "en_curso" && !t.cancelando)
                    {
                        let mut carga = w.carga(&t)?;
                        let origen = &carga["alojamiento"];
                        if carga["gen"] == gen && origen["gen"] == gen && origen["instancia"] == instancia
                            && origen["chatId"].as_str() == chat.as_deref()
                            && w.viva_en_conversacion(&h, "turno", nueva, chat.as_deref(), Some(gen))?.is_none()
                        {
                            if let Some(item) = carga["itemId"].as_str().filter(|_| CONTINUIDAD) {
                                if let Some(mut m) = w.tarea(item)?.filter(|m| m.conv_id.is_empty()
                                    && m.clase == "mensaje" && m.hilo_id == h
                                    && matches!(m.estado.as_str(), "en_curso" | "terminada") && m.motivo == "ok") {
                                    let mut b = w.carga(&m)?;
                                    if b["chatId"].as_str() == chat.as_deref() && b["itemId"] == item
                                        && (m.estado == "en_curso" || b["turnoId"] == id) {
                                        b["convId"] = json!(nueva);
                                        m.conv_id.clone_from(nueva);
                                        w.paso(&m, &m.estado, "ok", &b)?;
                                    }
                                }
                            }
                            t.conv_id.clone_from(nueva);
                            carga["convId"] = json!(nueva);
                            w.paso(&t, "en_curso", "ok", &carga)?;
                        }
                    }
                }
                if CONTINUIDAD && a.is_empty() && chat.is_some() {
                    w.adoptar_relevo(clave_retencion(&h, "", chat.as_deref()),
                        clave_retencion(&h, nueva, chat.as_deref()))?;
                }
                if a.is_empty() && w.fijar_pausa(&clave_retencion(&h, "", chat.as_deref()), false)? {
                    w.fijar_pausa(&clave_retencion(&h, nueva, chat.as_deref()), true)?;
                }
            }
            for mut m in w.pendientes(&h, "mensaje")? {
                if w.es_operacion_legada(&m.tarea)? {
                    continue;
                }
                let mut b = w.carga(&m)?;
                if m.conv_id != a || b["chatId"].as_str().is_some_and(|id| Some(id) != chat.as_deref()) {
                    continue;
                }
                if a.is_empty() && m.conv_id.is_empty() && b["convId"] == "" {
                    if let Some(conv) = n.as_ref().filter(|s| !s.is_empty()) {
                        conservar_posicion(&m, &mut b);
                        b["convId"] = json!(conv);
                        m.conv_id = conv.clone();
                        w.paso(&m, "pendiente", "ok", &b)?;
                        continue;
                    }
                }

                if n.is_none() || legado_sin_chat {
                    w.paso(&m, "cancelada", "traspasada", &Value::Null)?;
                }
            }
            Ok(())
        });
    }

    fn clave_detener(&self, hilo: &str) -> String {
        self.meta_hilo(hilo).and_then(|m| m.chat_id).filter(|id| !id.is_empty())
            .map_or_else(|| format!("hilo:{hilo}"), |id| format!("chat:{id}"))
    }

    pub(super) fn recuperar_retenciones_roles(&self, hilos: &mut [MetaHilo], flujos: &Value) {
        let Some(flujos) = flujos.as_array() else { return };
        let Some(d) = self.diario() else { return };
        if !self.daemon_propietario || self.esta_bloqueado() { return; }
        for i in 0..hilos.len() {
            let h = &hilos[i];
            let Some(chat) = h.chat_id.as_deref().filter(|s| !s.is_empty()) else { continue };
            let Some(rol) = h.rol.as_deref().filter(|s| !s.is_empty()) else { continue };
            if !h.es_nodo_flujo || h.flujo_id.is_empty() || !h.conv_id.is_empty()
                || h.session_id.is_empty() || h.proveedor.is_empty() || h.es_sala
                || h.webhook_restringido || h.forzar_sin_bypass_http || h.principal_id.is_some()
                || h.modo_rama.is_some() || h.rama_indice.is_some()
                || self.gen_alojado(&h.hilo_id).is_some() { continue; }
            if mutex(&self.hilos).values().any(|m| {
                if m.hilo_id == h.hilo_id {
                    !m.conv_id.is_empty() || !m.mismo_rol(h) || m.session_id != h.session_id
                } else {
                    m.chat_id == h.chat_id || m.conv_id == h.session_id
                        || (m.proveedor == h.proveedor && m.session_id == h.session_id)
                }
            }) { continue; }
            if hilos.iter().enumerate().any(|(j, otro)| j != i && (otro.hilo_id == h.hilo_id
                || otro.chat_id == h.chat_id || otro.conv_id == h.session_id
                || (otro.proveedor == h.proveedor && otro.session_id == h.session_id))) { continue; }
            let mut fs = flujos.iter().filter(|f| f["id"] == h.flujo_id);
            let Some(f) = fs.next() else { continue };
            if fs.next().is_some() { continue; }
            let Some(nodos) = f["nodos"].as_array() else { continue };
            let mut roles = nodos.iter().filter(|n| n["rol"] == rol);
            let Some(n) = roles.next() else { continue };
            let previa = &n["sesionInterna"];
            if roles.next().is_some() || n["proveedor"] != h.proveedor || previa["chatId"] != chat
                || previa["proveedor"] != h.proveedor || previa["id"] != h.session_id
                || !(previa["convId"].is_null() || previa["convId"] == "") { continue; }
            let duplicada = flujos.iter().flat_map(|f| f["nodos"].as_array().into_iter().flatten())
                .filter(|n| {
                    let s = &n["sesionInterna"];
                    s["chatId"] == chat || s["convId"] == h.session_id
                        || (s["proveedor"] == h.proveedor && s["id"] == h.session_id)
                }).nth(1).is_some();
            if duplicada { continue; }
            let ambito = AmbitoRetencion { hilo:h.hilo_id.clone(), chat:h.chat_id.clone(),
                conv:h.session_id.clone(), conv_unica:false };
            let coincide = d.leer_carga(|w| {
                if !w.pausa(&ambito, &format!("chat:{chat}"))? { return Ok(false); }
                let mut propia = false;
                for t in w.mensajes_pendientes_en_conversacion(&ambito.conv)? {
                    let c = w.carga(&t)?;
                    if c["chatId"] != chat || c["convId"] != ambito.conv || c["itemId"] != t.tarea
                        || w.tiene_retencion_legada(&t.tarea)? { return Ok(false); }
                    propia = true;
                }
                Ok(propia)
            });
            if coincide == Ok(true) { hilos[i].conv_id = ambito.conv; }
        }
    }

    fn ambito_retencion(&self, hilo: &str) -> AmbitoRetencion {
        let meta = self.meta_tareas(hilo).unwrap_or_default();
        let conv_unica = !meta.conv_id.is_empty() && mutex(&self.hilos).values()
            .all(|m| m.hilo_id == hilo || m.conv_id != meta.conv_id);
        AmbitoRetencion {
            hilo: hilo.to_owned(),
            conv: meta.conv_id,
            chat: meta.chat_id.filter(|id| !id.is_empty()),
            conv_unica,
        }
    }

    fn meta_tareas(&self, hilo: &str) -> Option<MetaHilo> {
        let mut meta = self.meta_hilo(hilo)?;
        if meta.chat_id.is_none() {
            meta.chat_id = mutex(&self.estado).sesiones.get(hilo)
                .filter(|s| s.conv_espacio == meta.conv_id)
                .and_then(|s| s.chat_id.clone());
        }
        Some(meta)
    }

    pub(super) fn fila_pausada(&self, hilo: &str) -> bool {
        let chat = self.clave_detener(hilo);
        let retencion = self.ambito_retencion(hilo);
        self.diario()
            .is_some_and(|d| d.leer_carga(|w| w.pausa(&retencion, &chat)).unwrap_or(false))
    }

    pub(super) fn fila_accion(&self, accion: &str, req: &Value, actor: Option<&str>) -> Value {
        #[cfg(test)]
        if accion == "prueba_detener_en" {
            let Some(punto) = req["punto"].as_str() else {
                return error("Falta punto");
            };
            *mutex(&self.tareas.punto) = Some(punto.to_owned());
            return json!({"ok":true});
        }
        if accion == "diario_descartar_ilegible" {
            return self.descartar_diario_ilegible().unwrap_or_else(error);
        }
        if self.esta_bloqueado() {
            return error("DAEMON_LOCKED");
        }
        self.tareas_accion(accion, req, actor).unwrap_or_else(error)
    }

    fn descartar_diario_ilegible(&self) -> R<Value> {
        let _ciclo = mutex(&self.tareas.ciclo_boveda);
        let estado = mutex(&self.estado);
        let dek = estado.dek.as_deref().filter(|_| !estado.bloqueado && !estado.apagando)
            .map(|dek| Zeroizing::new(**dek)).ok_or("DAEMON_LOCKED")?;
        drop(estado);
        if !self.tareas.ilegible.load(Ordering::Acquire) {
            return Err("El diario no está marcado como ilegible".into());
        }
        let run = self.run_dir();
        let anterior = self.diario().map_or_else(|| Diario::abrir(&run, false), Ok)?;
        let estado = anterior.estado()?;
        let descartadas = estado["tareasVivas"].as_u64().ok_or("Falta el conteo de tareas")?;
        let epoca = estado["epocaClave"].as_u64().and_then(|e| e.checked_add(1)).ok_or("Época del diario agotada")?;
        mutex(&self.tareas.diario).take();
        mutex(&self.tareas.compactar_hermetico)[0].take();
        mutex(&self.tareas.receptor).take();
        anterior.retirar()?;
        Diario::borrar_archivos(&run, "diario")?;

        let nuevo = Diario::abrir(&run, false)?;
        let (_, cambios) = nuevo.escribir(move |w| {
            w.hermetico(epoca)?;
            w.desbloquear(&dek)?;
            w.transaccion(|t| {
                t.traspaso(1, "al_diario", &[])?;
                let id = uuid()?;
                let nota = t.cambiar(&id, Tarea::nueva(&id, "", "", "diario"), 0, &Value::Null, false)?;
                t.paso(&nota, "cancelada", "diario_ilegible", &json!({"descartadas":descartadas}))
            })
        })?;
        *mutex(&self.tareas.diario) = Some(nuevo.clone());
        self.tareas.ilegible.store(false, Ordering::Release);
        self.publicar_tareas(&nuevo, cambios);
        Ok(json!({"ok":true,"descartadas":descartadas}))
    }

    fn tareas_accion(&self, accion: &str, req: &Value, actor: Option<&str>) -> R<Value> {
        let d = self.diario().ok_or("DAEMON_LOCKED")?;
        let ilegible = self.tareas.ilegible.load(Ordering::Acquire);
        if ilegible {
            if accion == "diario_estado" {
                let mut estado = d.estado()?;
                estado["ilegible"] = json!(true);
                return Ok(estado);
            }
            return Err(diario::DIARIO_ILEGIBLE.into());
        }
        match accion {
            "diario_estado" => d.estado(),
            "diario_compactar" => {
                let antes = d.estado()?["presion"].clone();
                d.escribir(|w| w.compactar())?;
                let e = d.estado()?;
                if antes != e["presion"] {
                    self.bus
                        .publicar("orquestacion", "diario_presion", e["presion"].clone());
                }
                Ok(e)
            }
            "tareas_listar" | "tareas_desde" => {
                let _identidades = actor.map(|_| mutex(&self.identidades_io));
                let actor = self.actor_lectura_tarea(req, actor)?;
                let mut foto = if accion == "tareas_listar" {
                    d.foto(None)?
                } else {
                    d.foto(Some((
                        req["instancia"].as_str().unwrap_or(""),
                        req["seq"].as_u64().unwrap_or(0),
                    )))?
                };
                for k in ["tareas", "notas"] {
                    if let Some(v) = foto[k].as_array_mut() {
                        let filtro = req["hiloId"].as_str();
                        if let Some(actor) = &actor {
                            d.leer_carga(|w| {
                                v.retain(|t| t["tarea"].as_str().and_then(|id| w.tarea(id).ok().flatten())
                                    .is_some_and(|actual| self.tarea_visible(w, actor, &actual, filtro).unwrap_or(false)));
                                Ok(())
                            })?;
                        } else {
                            v.retain(|t| filtro.is_none_or(|h| t["hiloId"] == h));
                        }
                    }
                }
                Ok(foto)
            }
            "tarea_detalle" => {
                let _identidades = actor.map(|_| mutex(&self.identidades_io));
                let verificado = self.actor_lectura_tarea(req, actor)?;
                let id = req["tareaId"].as_str().ok_or("Falta tareaId")?;
                d.leer_carga(|w| {
                    let t = w
                        .tarea(id)?
                        .ok_or("Tarea desconocida")?;
                    if let Some(a) = &verificado {
                        if !self.tarea_visible(w, a, &t, None)? { return Err("Tarea desconocida".into()); }
                    }
                    let mut carga = w.carga(&t)?;
                    if actor.is_some_and(|a| {
                        t.clase == "consulta" && a != t.hilo_id
                            || t.clase == "permiso"
                                && (carga["soloPersona"] == true
                                    || self.meta_hilo(a).is_some_and(|m| m.es_sala))
                    }) {
                        return Err("Carga no visible para este hilo".into());
                    }

                    if actor.is_none() && req["acuseRol"].is_object() {
                        let estado = estado_envio_rol(w, &t, &carga, &req["acuseRol"])?;
                        return Ok(json!({"ok":true, "estadoEntrega":estado}));
                    }
                    let resumen = if t.clase == "modelo" {
                        if let Some(c) = carga.as_object_mut() {
                            c.remove("solicitudModeloMcp");
                            if let Some(resultado) = c.remove("resultadoModeloMcp") {
                                c.insert("spec".into(), resultado);
                            }
                        }
                        w.resumen_tarea(&t)?
                    } else {
                        json!(t)
                    };
                    Ok(json!({"ok":true,"tarea":resumen,"carga":carga}))
                })
            }
            #[cfg(test)]
            "prueba_presupuesto" | "prueba_disco_libre" => {
                let r = req.clone();
                let disco = accion == "prueba_disco_libre";
                d.escribir(move |w| {
                    w.configurar_limites(&r, disco);
                    Ok(())
                })?;
                Ok(json!({"ok":true}))
            }
            #[cfg(test)]
            "prueba_retraso_escritor" => {
                d.retrasar(req["ms"].as_u64().unwrap_or(0));
                Ok(json!({"ok":true}))
            }
            "cola_encolar" | "cola_retirar" | "cola_estado" | "cola_pausar" | "cola_reanudar" => {
                self.cola_durable(&d, accion, req, actor)
            }
            "recuperacion_resolver" => self.resolver_recuperacion(req, actor, false),
            "modelo_programar" | "modelo_cancelar" => self.modelo_durable(accion, req),
            "hilo_detener" => self.detener_durable(req),
            "tarea_abrir" => self.abrir_tarea(req),
            "tarea_cerrar" => self.cerrar_tarea(req),
            "flujo_incorporaciones" => d.leer_carga(|w| {
                Ok(
                    json!({"ok":true,"flujos":w.flujos_por_incorporar()?.into_iter()
                .map(|(t,c)|json!({"tarea":t,"carga":c})).collect::<Vec<_>>()}),
                )
            }),
            "flujo_incorporada" => {
                let id = req["tareaId"].as_str().ok_or("Falta tareaId")?.to_owned();
                let rev = req["rev"].as_u64().ok_or("Falta rev")?;
                self.mutar(move |w| w.incorporar(&id, rev))?;
                Ok(json!({"ok":true}))
            }
            "orden_confirmar" => self.confirmar_orden_durable(req),
            "orden_estado_respuesta" => self.estado_orden_durable(req),
            "receptor_registrar" => {
                let instancia = req["instancia"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Falta instancia")?;
                if req["epocaClave"] != d.estado()?["epocaClave"] {
                    return Err("DAEMON_HERMETIC_LOCK".into());
                }
                let i = instancia.to_owned();
                self.mutar(move |w| w.fijar_receptor(&i))?;
                let pid = req["pidReceptor"]
                    .as_u64()
                    .and_then(|p| u32::try_from(p).ok())
                    .ok_or("Proceso receptor no verificado")?;
                let inicio = ffi::inicio_proceso(pid).ok_or("El receptor ya no vive")?;
                *mutex(&self.tareas.receptor) = Some((instancia.into(), pid, inicio));
                self.fila_reconciliar();
                self.despachar_decisiones_durables();
                Ok(json!({"ok":true}))
            }
            _ => Err("Acción desconocida en daemon".into()),
        }
    }

    fn reconciliar_intenciones_sin_despacho(&self, diario: &Diario) {
        for motor in self.motores_alojados() {
            let (Some(hilo), Some(chat), Some(conv)) = (motor["hiloId"].as_str(), motor["chatId"].as_str(),
                motor["convId"].as_str().filter(|s| !s.is_empty())) else { continue; };
            let id = diario.leer_carga(|w| {
                for t in w.turnos_pendientes_de_recuperacion(conv)? {
                    let carga = w.carga(&t)?;
                    if carga["sinDespachoVerificado"] == true && carga["autoBloqueadaPorApagado"] != true
                        && !w.anterior_al_apagado_explicito(&t)? && carga["alojamiento"]["chatId"] == chat
                        && carga["alojamiento"]["sesionMotor"] == motor["sesionMotor"]
                    {
                        return Ok(Some(t.tarea));
                    }
                }
                Ok(None)
            });
            if let Ok(Some(id)) = id {
                let req = json!({"hiloId":hilo,"chatId":chat,"turnoId":id,"decision":"continuar"});
                let _ = self.resolver_recuperacion(&req, None, true);
            }
        }
    }

    fn resolver_recuperacion(&self, req: &Value, actor: Option<&str>, automatico: bool) -> R<Value> {
        let decidir = req["decision"].as_str().filter(|d| matches!(*d, "continuar" | "cancelar"))
            .ok_or("Decisión de recuperación inválida")?.to_owned();
        let id = req["turnoId"].as_str().ok_or("Falta turnoId")?.to_owned();
        let chat = req["chatId"].as_str().ok_or("Falta chatId")?.to_owned();
        let hilo = req["hiloId"].as_str().ok_or("Falta hiloId")?.to_owned();
        let ciclo = mutex(&self.tareas.ciclo_boveda);
        let identidad = mutex(&self.identidades_io);
        if self.esta_bloqueado() {
            return Err("DAEMON_LOCKED".into());
        }
        if actor.is_some_and(|a| a != hilo) {
            return Err("Recuperación no disponible para este chat".into());
        }
        if actor.is_some() {
            self.autorizar_mcp("recuperacion_resolver", req, actor, false)?;
        }
        let meta = self.meta_hilo(&hilo).filter(|m| m.chat_id.as_deref() == Some(chat.as_str())
            && !m.es_sala && !m.conv_id.is_empty()).ok_or("Recuperación no disponible para este chat")?;
        if actor.is_some() && !actor_mismo_chat(req, &meta) {
            return Err("El chat autenticado cambió".into());
        }
        let conv = meta.conv_id;
        let gen = self.gen_alojado(&hilo);
        let alojamiento = gen.map_or(Value::Null, |gen| self.identidad_turno_alojado(&hilo, gen));
        let disponible = mutex(&self.estado).sesiones.get(&hilo).is_some_and(|s|
            s.gen == gen && s.conv_id() == conv && s.estado_alojada() == "activo");
        let clave_pausa = format!("chat:{chat}");
        let retencion = self.ambito_retencion(&hilo);
        let (acuse, orden) = self.mutar(move |w| {
            let t = w.tarea(&id)?.filter(|t| t.clase == "turno" && t.conv_id == conv)
                .ok_or("Recuperación no disponible para este chat")?;
            let pendiente = t.recuperacion_pendiente();

            if !automatico && !pendiente && t.motivo != "recuperacion_resuelta" {
                let retomada = w.decision_de_reserva_retomada(&id)?;
                if retomada["chatId"] == chat {
                    let acuse = &retomada["acuse"];
                    return if acuse["decision"] == decidir { Ok((acuse.clone(), None)) }
                        else { Err("La recuperación ya tiene otra decisión".into()) };
                }
            }
            let carga = w.carga(&t)?;
            let origen = &carga["alojamiento"];
            let sesion = origen["sesionMotor"].as_str().filter(|s| !s.is_empty())
                .ok_or("El turno carece de una sesión verificable")?;
            if origen["chatId"] != chat || !origen["gen"].is_u64() || !origen["instancia"].is_string() {
                return Err("Recuperación no disponible para este chat".into());
            }
            if t.motivo == "recuperacion_resuelta" {
                let acuse = &carga["decisionRecuperacion"];
                return if acuse["decision"] == decidir { Ok((acuse.clone(), None)) }
                    else { Err("La recuperación ya tiene otra decisión".into()) };
            }
            if !pendiente {
                return Err("El turno ya no requiere una decisión".into());
            }
            let sin_despacho = carga["sinDespachoVerificado"] == true;
            if automatico && (!sin_despacho || carga["autoBloqueadaPorApagado"] == true
                || w.anterior_al_apagado_explicito(&t)?) {
                return Err("El despacho anterior requiere una decisión".into());
            }
            let mut acuse = json!({"ok":true,"turnoId":id,"decision":decidir});
            let orden = if decidir == "continuar" {
                if w.final_posterior(&t, &chat)? {
                    return Err("La conversación ya completó un turno posterior".into());
                }
                let gen = gen.filter(|_| disponible && alojamiento["chatId"] == chat
                    && alojamiento["sesionMotor"] == sesion && alojamiento["proveedor"] == origen["proveedor"])
                    .ok_or("RECUPERACION_MOTOR: abre la sesión original para continuar")?;
                if w.pausa(&retencion, &clave_pausa)? || w.tiene_retencion_legada(&t.tarea)?
                    || w.viva_en_conversacion(&hilo, "turno", &conv, Some(&chat), Some(gen))?.is_some()
                {
                    return Err("La cola está pausada o el chat ya tiene un turno".into());
                }
                let nuevo = uuid()?;
                let mut entrada = json!({"convId":conv,"continuacionDe":id,"adjuntos":[],"mensaje":
                    "Retoma el trabajo interrumpido desde el último paso confirmado. Antes de avanzar, verifica los resultados que quedaron inciertos. Si un efecto no se puede confirmar, indícalo y espera una decisión antes de repetirlo."});
                if sin_despacho {
                    let item = carga["itemId"].as_str().map(|id| w.tarea(id)).transpose()?.flatten();
                    if carga["itemId"].is_string() {
                        let m = item.filter(|m| m.clase == "mensaje" && m.conv_id == conv
                            && (m.estado == "en_curso" || m.estado == "fallida" && m.motivo == "incierto")
                            && ahora_ms().saturating_sub(m.ts) < VIDA_MENSAJE_MS)
                            .ok_or("El mensaje original venció o ya no está disponible")?;
                        let mensaje = w.carga(&m)?;
                        if mensaje["alojamiento"]["chatId"].as_str().or(mensaje["chatId"].as_str()) != Some(chat.as_str()) {
                            return Err("El mensaje original pertenece a otro chat".into());
                        }

                        w.paso(&m, "en_curso", "ok", &mensaje)?;
                    }

                    for k in ["c12","contextoC12","tsC12","contextoUnicoC12","origenRelevo"] {
                        if let Some(v) = carga.get(k) { entrada[k] = v.clone(); }
                    }
                    entrada["mensaje"] = carga["mensaje"].clone();
                    entrada["adjuntos"] = carga["adjuntos"].clone();
                    entrada["itemId"] = carga["itemId"].clone();
                    entrada["chatId"] = json!(chat);
                    entrada["traspasoRelevo"] = carga["traspasoRelevo"].clone();
                    if let Some(visible) = carga.get("preguntaVisible") {
                        entrada["preguntaVisible"] = visible.clone();
                    }
                    entrada["continuacionSinDespacho"] = json!(true);
                    if carga["continuacionDe"].is_string() {
                        entrada["continuacionDe"] = carga["continuacionDe"].clone();
                        let reserva = w.retomar_reserva_sin_despacho(&t, &hilo, &entrada)?;
                        acuse["continuacionId"] = json!(id);
                        let orden = preparar_envio(w, reserva, entrada, gen, &w.receptor()?, &alojamiento)?;
                        w.guardar_decision_de_reserva_retomada(&id, &json!({"chatId":chat,"acuse":acuse}))?;
                        return Ok((acuse, Some(orden)));
                    }
                }
                let reservado = w.cambiar(&nuevo, Tarea::nueva(&nuevo, &hilo, &conv, "turno"), 0, &entrada, true)?;
                acuse["continuacionId"] = json!(nuevo);
                Some(preparar_envio(w, reservado, entrada, gen, &w.receptor()?, &alojamiento)?)
            } else {
                None
            };

            if decidir == "cancelar" && t.motivo == "reinicio" && carga["consultaId"].is_string()
                && consulta_sin_recibir(w, &id, &carga, &carga["acuseEnvio"], "fallida")?
            {
                w.liberar_contexto_no_despachado(&id)?;
            }
            if !sin_despacho || decidir == "cancelar" {
                if let Some(m) = carga["itemId"].as_str().map(|id| w.tarea(id)).transpose()?.flatten()
                    .filter(|m| m.clase == "mensaje" && m.conv_id == conv)
                {
                    if sin_despacho && m.estado == "en_curso" {
                        w.paso(&m, "cancelada", "cancelada", &json!({"chatId":chat,"turnoId":id}))?;
                    } else if m.estado == "fallida" && m.motivo == "incierto" {
                        w.paso(&m, "fallida", "recuperacion_resuelta", &Value::Null)?;
                    }
                }
            }
            let recibo = json!({"alojamiento":carga["alojamiento"],"decisionRecuperacion":acuse,"itemId":carga["itemId"]});
            w.paso(&t, "fallida", "recuperacion_resuelta", &recibo)?;
            Ok((acuse, orden))
        })?;
        drop(identidad);
        drop(ciclo);
        if let Some(orden) = orden {
            let _ = self.enviar_orden_durable(orden);
        }
        Ok(acuse)
    }

    pub(super) fn abrir_tarea(&self, req: &Value) -> R<Value> {
        let hilo = req["hiloId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Falta hiloId")?
            .to_owned();
        let clase = req["clase"]
            .as_str()
            .filter(|s| matches!(*s, "flujo" | "consulta" | "rama" | "turno"))
            .ok_or("Clase de tarea inválida")?
            .to_owned();
        let id = req["id"].as_str().map(str::to_owned).unwrap_or(uuid()?);
        let mut carga = req["carga"].clone();
        if clase == "flujo" {
            carga["corridaId"] = json!(id);
        }
        let meta = self.meta_hilo(&hilo);
        if let Some(chat) = meta.as_ref().and_then(|m| m.chat_id.as_ref()).filter(|_| carga.is_object()) {
            carga["chatId"] = json!(chat);
        }
        let chat = meta.as_ref().and_then(|m| m.chat_id.clone());
        let gen = self.gen_alojado(&hilo);
        let conv = meta.map_or_else(
            || {
                if clase == "rama" {
                    carga["convId"].as_str().unwrap_or("").to_owned()
                } else {
                    String::new()
                }
            },
            |meta| meta.conv_id,
        );
        let i = id.clone();
        let t = self.mutar(move |w| {
            let ya = w.tarea(&i)?;
            if matches!(clase.as_str(), "flujo" | "consulta") && carga.is_object() {
                if let Some(turno) = w.viva_en_conversacion(&hilo, "turno", &conv, chat.as_deref(), gen)? {
                    carga["origenTurno"] = json!(turno.tarea);
                }
            }
            let t = w.cambiar(&i, Tarea::nueva(&i, &hilo, &conv, &clase), 0, &carga, true)?;
            if let Some(ya) = ya {
                return Ok(ya);
            }
            w.paso(&t, "en_curso", "ok", &carga)
        })?;
        Ok(json!({"ok":true,"tareaId":id,"rev":t.rev,"estado":t.estado}))
    }

    pub(super) fn ordenar_consulta_durable(&self, mut orden: Value) -> R<()> {
        let id = orden["consultaId"]
            .as_str()
            .ok_or("Falta consultaId")?
            .to_owned();
        let ocupa_turno = orden["tipo"] == "enviar";
        let hilo = orden["hilo"].as_str().unwrap_or("");
        let chat = self.clave_detener(hilo);
        let retencion = self.ambito_retencion(hilo);
        let gen = orden["gen"].as_u64();
        let alojamiento = gen.map_or(Value::Null, |gen| self.identidad_turno_alojado(hilo, gen));
        let o = self.mutar(move |w| {
            let consulta = w
                .tarea(&id)?
                .filter(|t| t.clase == "consulta" && !t.finalizada())
                .ok_or("Consulta no vigente")?;
            let t = if ocupa_turno {
                let contexto = &w.carga(&consulta)?["contextoFlujo"];
                if let Some(relevo) = contexto["traspasoId"].as_str() {
                    if contexto["convId"] != orden["convId"] || (contexto["chatId"].is_string()
                        && contexto["chatId"] != alojamiento["chatId"]) {
                        return Err("El vínculo de la consulta de relevo cambió".into());
                    }
                    let turno = orden["turnoId"].as_str().ok_or("Falta turno de relevo")?;
                    if w.reservar_contexto_flujo(relevo, turno)? {
                        if orden["soloMotorAlojado"].is_null() && alojamiento["chatId"].is_string() {
                            orden["soloMotorAlojado"] = json!({"chatId":alojamiento["chatId"],
                                "gen":gen, "sesionMotor":alojamiento["sesionMotor"]});
                        }
                        let mensaje = orden["mensaje"].as_str().ok_or("Falta mensaje de consulta")?;
                        orden["mensaje"] = json!(format!("[Contexto de relevo del flujo]\n{contexto}\n\n{mensaje}"));
                    }
                }
                let hilo = orden["hilo"].as_str().ok_or("Falta hilo de destino")?;
                let conv = orden["convId"].as_str().unwrap_or("");
                if w.pausa(&retencion, &chat)? || w.viva_en_conversacion(hilo, "turno", conv, alojamiento["chatId"].as_str(), gen)?.is_some() {
                    return Err("TURNO_DESTINO_OCUPADO".into());
                }
                let turno = orden["turnoId"].as_str().ok_or("Falta turnoId")?.to_owned();
                let carga = json!({"consultaId":id,"gen":orden["gen"],"convId":conv,"alojamiento":alojamiento});
                let t = w.cambiar(
                    &turno,
                    Tarea::nueva(&turno, hilo, conv, "turno"),
                    0,
                    &carga,
                    false,
                )?;
                orden["tareaId"] = json!(turno);
                w.paso(&t, "en_curso", "ok", &carga)?
            } else {
                consulta
            };
            w.guardar_orden(&orden, &t, &w.receptor()?)
        })?;
        let id = o.id.clone();
        if ocupa_turno {self.observar_encargo(&o.valor);}
        let r = self.enviar_orden_durable(o);
        if let Err(e) = &r {
            if ocupa_turno {
                let _ = self.resolver_acuse_orden(
                    &json!({"ordenId":id,"fase":"ejecutada","ok":false,"error":e}), true,
                );
            }
        }
        r
    }

    pub(super) fn fila_turno_activo(&self, hilo: &str) -> bool {
        let Some(meta) = self.meta_tareas(hilo) else { return false; };
        let gen = self.gen_alojado(hilo);
        self.diario().is_some_and(|d| {
            d.leer_carga(|w| w.viva_en_conversacion(hilo, "turno", &meta.conv_id, meta.chat_id.as_deref(), gen))
                .is_ok_and(|v| v.is_some())
        })
    }

    pub(super) fn aplicar_fin_consulta(&self, fin: FinConsulta) {
        self.observar_deposito(&fin.id,&fin.hilo,&fin.turno,fin.estado,fin.respuesta.is_some());
        self.fin_consulta_en_memoria(&fin.id, &fin.hilo, &fin.turno, fin.estado, fin.respuesta);
    }

    pub(super) fn cancelar_consulta_durable(&self, id: &str) -> R<()> {
        let id = id.to_owned();
        let fin = self.mutar(move |w| {
            let Some(t) = w.tarea(&id)?.filter(|t| t.clase == "consulta" && !t.finalizada()) else {
                return Ok(None);
            };
            let carga = w.carga(&t)?;
            cancelar_consulta(w, &t, &carga)
        })?;
        if let Some(fin) = fin { self.aplicar_fin_consulta(fin); }
        Ok(())
    }

    pub(super) fn cerrar_tarea(&self, req: &Value) -> R<Value> {
        let id = req["tareaId"].as_str().ok_or("Falta tareaId")?.to_owned();
        let exito = req["ok"] == true;
        let mut resultado = req["resultado"].clone();
        limitar_resultado(&mut resultado);
        let t = self.mutar(move |w| {
            let t = w.tarea(&id)?.ok_or("Tarea desconocida")?;
            if t.finalizada() {
                return Ok(t);
            }
            let mut carga = w.carga(&t)?;
            if t.cancelando {
                for o in w
                    .ordenes_incompletas()?
                    .into_iter()
                    .filter(|o| o.tarea == id)
                {
                    w.fase(&o.id, "ejecutada")?;
                }
                return w.paso(&t, "cancelada", "cancelada", &Value::Null);
            }
            carga["resultado"] = resultado;
            for o in w
                .ordenes_incompletas()?
                .into_iter()
                .filter(|o| o.tarea == id)
            {
                w.fase(&o.id, "ejecutada")?;
            }
            w.paso(
                &t,
                if exito { "terminada" } else { "fallida" },
                if exito { "ok" } else { "error_motor" },
                &carga,
            )
        })?;
        Ok(json!({"ok":true,"tareaId":t.tarea,"rev":t.rev,"estado":t.estado}))
    }

    fn fila_visible(&self, actor: Option<&str>, hilo: &str) -> bool {
        actor.is_none_or(|a| {
            a == hilo
                || self.meta_hilo(a).is_some_and(|m| !m.es_sala)
                    && self
                        .meta_hilo(hilo)
                        .is_some_and(|d| d.principal() == Some(a) && !d.es_sala)
        })
    }

    fn actor_lectura_tarea(&self, req: &Value, actor: Option<&str>) -> R<Option<MetaHilo>> {
        actor.map(|hilo| self.meta_hilo(hilo).filter(|m| {
            req["actorVerificado"].is_object()
                && req["actorVerificado"]["chatId"].as_str() == m.chat_id.as_deref()
                && req["actorVerificado"]["convId"] == m.conv_id
        }).ok_or_else(|| "El chat autenticado cambió".into())).transpose()
    }

    fn tarea_visible(&self, w: &Escritura<'_>, actor: &MetaHilo, tarea: &Tarea, filtro: Option<&str>) -> R<bool> {
        if let Some(recibo) = w.recibo_modelo_mcp(tarea)? {
            let chat = recibo["chatId"].as_str();
            return Ok(self.hilos().into_iter().any(|destino| destino.conv_id == tarea.conv_id
                && destino.chat_id.as_deref() == chat
                && filtro.is_none_or(|h| h == destino.hilo_id)
                && self.fila_visible(Some(&actor.hilo_id), &destino.hilo_id)));
        }
        if let Some((propia, _)) = w.operacion_legada(&tarea.tarea, &self.ambito_retencion(&actor.hilo_id))? {
            if filtro.is_some_and(|h| h != tarea.hilo_id) { return Ok(false); }
            if propia { return Ok(true); }
            for destino in self.hilos().into_iter().filter(|m| m.hilo_id != actor.hilo_id
                && self.fila_visible(Some(&actor.hilo_id), &m.hilo_id))
            {
                if w.operacion_legada(&tarea.tarea, &self.ambito_retencion(&destino.hilo_id))?
                    .is_some_and(|(propia, _)| propia)
                {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if tarea.clase == "mensaje" && matches!(tarea.estado.as_str(), "terminada" | "cancelada") && !tarea.conv_id.is_empty() {
            let recibo = w.carga(tarea)?;
            if let Some(chat) = recibo["chatId"].as_str().filter(|s| !s.is_empty() && recibo["turnoId"].is_string()
                && (recibo["acuseEnvio"]["fase"] == "ejecutada" || tarea.estado == "cancelada"))
            {
                return Ok(self.hilos().into_iter().any(|destino| destino.conv_id == tarea.conv_id
                    && destino.chat_id.as_deref() == Some(chat)
                    && filtro.is_none_or(|h| h == destino.hilo_id)
                    && self.fila_visible(Some(&actor.hilo_id), &destino.hilo_id)));
            }
        }
        if filtro.is_some_and(|h| h != tarea.hilo_id) { return Ok(false); }
        if !self.fila_visible(Some(&actor.hilo_id), &tarea.hilo_id) {
            return Ok(false);
        }
        let Some(destino) = self.meta_tareas(&tarea.hilo_id) else { return Ok(false); };
        if tarea.conv_id != destino.conv_id { return Ok(false); }
        let carga = w.carga(tarea)?;
        Ok(match carga["alojamiento"]["chatId"].as_str().or(carga["chatId"].as_str()) {
            Some(chat) => destino.chat_id.as_deref() == Some(chat),
            None => !tarea.conv_id.is_empty() || !matches!(tarea.clase.as_str(), "turno" | "mensaje"),
        })
    }

    fn cola_durable(&self, d: &Diario, accion: &str, req: &Value, actor: Option<&str>) -> R<Value> {
        let soltar_sin_motor = accion == "cola_reanudar" && !req["relevoId"].is_null() && req["vinculo"].is_null();
        let retirar_relevo = accion == "cola_retirar" && req["tipo"] == "relevo";
        let nueva_pausa = accion == "cola_pausar" && req["tecnica"] == true;
        let guardar_contexto = accion == "cola_pausar" && !req["resguardo"].is_null();
        if !CONTINUIDAD && (retirar_relevo || nueva_pausa || guardar_contexto || !req["relevoId"].is_null()) {
            return Err("Este daemon no admite relevos por chat".into());
        }
        if !cfg!(feature = "entrega-durable") && !req["reciboId"].is_null() {
            return Err("Este daemon no admite recibos de conservación".into());
        }
        let ciclo = if actor.is_some() || soltar_sin_motor || retirar_relevo || nueva_pausa || guardar_contexto
            || matches!(accion, "cola_encolar" | "cola_reanudar") && !req["vinculo"].is_null() {
            let ciclo = mutex(&self.tareas.ciclo_boveda);
            if self.esta_bloqueado() { return Err("DAEMON_LOCKED".into()); }
            self.verificar_vinculo_motor(req)?;
            Some(ciclo)
        } else {
            None
        };
        let hilo = req["hiloId"].as_str().ok_or("Falta hiloId")?.to_owned();
        let identidad = (actor.is_some() || req["c12"]["admision"] == 1 || matches!(accion, "cola_reanudar" | "cola_pausar" | "cola_retirar" | "cola_estado"))
            .then(|| mutex(&self.identidades_io));
        let meta = self.meta_tareas(&hilo).ok_or("Hilo no registrado")?;

        if (soltar_sin_motor || retirar_relevo) && self.tiene_motor_de_entrega(&hilo) {
            return Err("VINCULO_CAMBIADO: confirma el motor actual antes de liberar la cola".into());
        }
        if accion == "cola_reanudar" && !req["vinculo"].is_null() {
            self.verificar_vinculo_motor(req)?;
            if req["vinculo"]["chatId"].as_str() != meta.chat_id.as_deref() {
                return Err("La retención pertenece a otro chat".into());
            }
        }
        if let Some(actor) = actor {
            if actor != hilo || !actor_mismo_chat(req, &meta)
                || req["chatId"].as_str() != meta.chat_id.as_deref() || meta.es_sala
            {
                return Err("Cola no disponible para este chat".into());
            }
            self.autorizar_mcp(accion, req, Some(actor), false)?;
        }
        let chat = self.clave_detener(&hilo);
        let retencion = self.ambito_retencion(&hilo);
        let gen = self.gen_alojado(&hilo);

        let altas = if CONTINUIDAD {
            meta.chat_id.as_ref().and_then(|id| mutex(&self.tareas.altas).get(id).copied()).unwrap_or(0)
        } else { 0 };
        let prefijo = format!("{}.", self.instancia_proceso);
        let corte = format!("{prefijo}{altas}.");
        if !req["autoCuota"].is_null() {
            if accion!="cola_reanudar" || actor.is_some() || !req["relevo"].is_null()
                || !req["relevoId"].is_null() || !self.daemon_propietario {return Err("Relevo no autorizado".into());}
            let r=auto_cuota::relevo::tramitar(self,d,&meta,&retencion,req,gen,chat)?;
            drop(identidad);
            drop(ciclo);
            if req["autoCuota"]["fase"]!="preparar" { self.fila_avanzar(&hilo); }
            return Ok(r);
        }
        if accion == "cola_estado" {
            if let Some(id) = req["reciboId"].as_str() {
                let propietario = meta.chat_id.as_deref().filter(|s| !s.is_empty()).ok_or("Falta chat")?;
                if req["chatId"] != propietario { return Err("El recibo pertenece a otro chat".into()); }
                let dek = self.con_dek(|d| Zeroizing::new(*d)).ok_or("DAEMON_LOCKED")?;
                #[cfg(feature = "entrega-durable")]
                return contenido_envio::admision::recibo(&self.base, &dek, propietario, id);
                #[cfg(not(feature = "entrega-durable"))]
                {
                    let ficha = contenido_envio::admision::recuperar(&self.base, &dek, propietario, id)?;

                    return Ok(json!({"ok":true,"recibo":{"itemId":id,"chatId":propietario,
                        "convId":ficha["convId"],"corte":ficha["corte"],"conservado":true,
                        "adjuntos":ficha["adjuntos"].as_array().map(Vec::len)}}));
                }
            }
            let admite_guia = self.admite_guia_alojada(&hilo)
                && !mutex(&self.estado).sesiones.get(&hilo).is_some_and(|s| s.turno.compactando_desde.is_some()
                    || s.turno.compactacion_manual.is_some());
            let mut estado = d.leer_carga(|w| {
                let mut items = Vec::new();
                for (_, mut carga) in w.entregas_inciertas(&retencion)? {
                    carga["entregaIncierta"] = json!(true);
                    carga["errorEnvio"] = json!("Sin confirmación. Revisa el chat antes de repetir.");
                    items.push(carga);
                }
                for (t, mut carga) in mensajes_del_chat(w, &retencion)? {
                    if w.tiene_retencion_legada(&t.tarea)? {
                        carga["retencionLegada"] = json!(true);
                    }
                    items.push(carga);
                }
                let turno = match w.viva_en_conversacion(&hilo, "turno", &meta.conv_id, meta.chat_id.as_deref(), gen)? {
                    Some(t) if t.estado == "en_curso" && !t.cancelando
                        && w.operacion_legada(&t.tarea, &retencion)?.is_none_or(|(propia, _)| propia) => Some(t),
                    _ => None,
                };
                let relevo = w.relevo(&retencion)?;
                let (resguardo, anterior) = match relevo.as_deref() {
                    Some(id) if actor.is_none() && req["chatId"].as_str() == retencion.chat.as_deref() =>
                        w.resguardo_relevo(&retencion, id)?,
                    _ => (Value::Null, None),
                };
                Ok(json!({"ok":true,"items":items,"pausada":w.pausa(&retencion, &chat)?,
                    "sustituyeRelevo":anterior,
                    "resguardo":resguardo, "ultimoRelevo":w.ultimo_relevo(&retencion)?,
                    "origenRelevo":relevo,
                    "operacionRelevo":relevo.as_ref().map(|id|format!("{prefijo}{id}")),
                    "relevoId":relevo.map(|id|format!("{corte}{id}")),
                    "chatId":retencion.chat,
                    "turnoId":turno.map(|t| t.tarea),"admiteGuia":admite_guia}))
            })?;

            if actor.is_some() {
                if let Some(items) = estado["items"].as_array_mut() {
                    for item in items {
                        self.expandir_envio(item)?;
                    }
                }
            }
            return Ok(estado);
        }
        let relevo_id = if retirar_relevo { &req["itemId"] } else { &req["relevoId"] };

        let relevo_id = relevo_id.as_str().map(|s| {
            let id = if soltar_sin_motor || retirar_relevo {
                s.strip_prefix(&corte)
            } else {
                s.strip_prefix(&prefijo).and_then(|v| v.split_once('.')).map(|(_, id)| id)
            };
            id.map(str::to_owned).ok_or("Actualiza la cola antes de liberar el relevo")
        }).transpose()?;
        if (nueva_pausa || retirar_relevo || relevo_id.is_some())
            && (meta.chat_id.as_deref().is_none_or(str::is_empty)
                || req["chatId"].as_str() != meta.chat_id.as_deref()) {
            return Err("El relevo pertenece a otro chat".into());
        }
        let contexto_validado = |datos: &Value| -> Result<Value, String> {
            if actor.is_some() || meta.es_sala || meta.conv_id.is_empty() || datos["convId"] != meta.conv_id
                || datos["contexto"].as_str().is_none_or(|s| s.is_empty() || s.len() > 128 * 1024)
                || datos["proveedor"].as_str().is_none_or(str::is_empty) {
                return Err("Contexto de relevo inválido".into());
            }
            Ok(json!({"convId":meta.conv_id,"proveedor":datos["proveedor"],"contexto":datos["contexto"]}))
        };
        let resultado = match accion {
            "cola_pausar" if guardar_contexto => {
                let id = relevo_id.ok_or("Falta la operación de relevo")?;
                let copia = contexto_validado(&req["resguardo"])?;
                let origen = id.clone();
                self.mutar(move |w| w.guardar_contexto_relevo(&retencion, &id, &copia))?;
                json!({"ok":true,"pausada":true,"resguardado":true,"origenRelevo":origen})
            }
            "cola_pausar" if nueva_pausa => {
                let anterior = req["sustituyeRelevo"].clone();

                let renovacion = if !req["renovacion"].is_null() {
                    if !anterior.is_string() { return Err("Falta el relevo anterior".into()); }
                    Some(contexto_validado(&req["renovacion"])?)
                } else { None };
                let reservada = renovacion.is_some();
                let id = self.mutar(move |w| {
                    if !anterior.is_null() && !w.contexto_listo(&retencion)?
                        .is_some_and(|(id, _)| anterior == id)
                    {
                        return Err("Este contexto ya se entregó o cambió. Actualiza la cola.".into());
                    }
                    let id = w.iniciar_relevo(&retencion)?;
                    if let Some(mut copia) = renovacion {
                        copia["renovacionDe"] = anterior;
                        w.guardar_contexto_relevo(&retencion, &id, &copia)?;
                    }
                    Ok(id)
                })?;
                json!({"ok":true,"pausada":true,"renovacionGuardada":reservada,"relevoId":format!("{corte}{id}"),
                    "operacionRelevo":format!("{prefijo}{id}"),"chatId":meta.chat_id})
            }
            "cola_retirar" if retirar_relevo => {
                let id = relevo_id.ok_or("Falta la retención de relevo")?;
                let pausada = self.mutar(move |w| {
                    comprobar_cola_sin_motor(w, &retencion)?;
                    if !w.contexto_relevo(&retencion, &id)?.is_null() {
                        return Err("El contexto requiere confirmación desde el chat".into());
                    }
                    w.liberar_relevo(&retencion, &id)?;
                    w.pausa(&retencion, &chat)
                })?;
                json!({"ok":true,"pausada":pausada,"retirada":"relevo"})
            }
            "cola_encolar" => {
                let (t, carga) = self.datos_encolar(req)?;
                let i = t.tarea.clone();
                let desde_redactor = req["desdeRedactor"] == true;
                let anexo = contenido_envio::admision::Preparada::nueva(self, req, &carga)?;
                let durable = anexo.is_some();
                let base = self.base.clone();
                let (t, anterior) = self.mutar(move |w| {
                    if !durable { contenido_envio::admision::comprobar_anterior(&base, &carga)?; }
                    let anterior = w.tarea(&i)?;
                    let t = w.cambiar(&i, t, 0, &carga, true)?;

                    if let Some(p) = anexo { p.publicar(t.seq, anterior.is_none())?; }
                    if desde_redactor && anterior.is_none() { w.detener_cola(&chat, false)?; }
                    Ok((t, anterior))
                })?;
                let id = t.tarea;
                let mut r = json!({"ok":true,"itemId":id,"tareaId":id});
                if durable {
                    r["admision"] = json!({"v":1,"corte":t.seq,"chatId":meta.chat_id,"itemId":id});
                }
                if let Some(previa) = anterior {
                    r["estado"] = json!(previa.estado);
                    return Ok(r);
                }
                r
            }
            "cola_retirar" => {
                let abandono = actor.is_some() || req["abandonarIncierta"] == true;
                let id = req["itemId"].as_str().filter(|id| !id.is_empty()).ok_or("Falta itemId")?.to_owned();
                self.mutar(move |w| {
                    let t = w
                        .tarea(&id)?
                        .filter(|t| t.clase == "mensaje")
                        .ok_or("Mensaje no encontrado")?;
                    let carga = w.carga(&t)?;
                    let incierta = t.estado == "en_curso" && t.motivo == "incierto"
                        && w.entregas_inciertas(&retencion)?.iter().any(|(i, _)| i.tarea == id);
                    if incierta && !abandono {
                        return Err("Entrega sin confirmar. Actualiza la cola antes de descartarla.".into());
                    }
                    if !incierta && !mensaje_de_chat(w, &t, &carga, &retencion)? {
                        return Err("Mensaje no encontrado".into());
                    }
                    if t.estado == "cancelada" && carga["retiradaDeCola"] == true {
                        return Ok(());
                    }
                    if t.estado != "pendiente" && !incierta {
                        return Err("Mensaje no encontrado".into());
                    }
                    let mut acuse = json!({"retiradaDeCola":true,"chatId":meta.chat_id});
                    if incierta {
                        acuse["revisionSinReenvio"] = carga["intentoGuia"].clone();

                        for k in ["traspasoRelevo", "origenRelevo"] {
                            if !carga[k].is_null() { acuse[k] = carga[k].clone(); }
                        }
                    }
                    w.paso(&t, "cancelada", "cancelada", &acuse)?;

                    if !incierta && carga["traspasoRelevo"].is_string() {
                        if let Some((siguiente, mut entrada)) = mensajes_del_chat(w, &retencion)?.into_iter().next() {
                            entrada["traspasoRelevo"] = carga["traspasoRelevo"].clone();
                            if carga["origenRelevo"].is_string() {
                                entrada["origenRelevo"] = carga["origenRelevo"].clone();
                            }
                            w.reemplazar_carga(&siguiente, &entrada)?;
                        }
                    }
                    Ok(())
                })?;
                json!({"ok":true,"itemId":req["itemId"],"estado":"cancelada"})
            }
            "cola_pausar" | "cola_reanudar" => {
                let pausa = accion == "cola_pausar";
                let solo_tecnica = req["soloTecnica"] == true;
                let vinculo_verificado = !req["vinculo"].is_null();
                let relevo = req["relevo"].clone();
                if !relevo.is_null() && (pausa || actor.is_some() || !vinculo_verificado
                    || retencion.chat.is_none() || meta.es_sala || meta.conv_id.is_empty()
                    || relevo["convId"] != meta.conv_id
                    || relevo["contexto"].as_str().is_none_or(|s| s.is_empty() || s.len() > 128 * 1024))
                {
                    return Err("Vínculo de relevo inválido".into());
                }
                let proveedor = vinculo_verificado.then(|| mutex(&self.estado).sesiones.get(&hilo)
                    .map(|s| s.meta.proveedor.clone())).flatten();
                let recibido = req["resguardo"].clone();
                let pausada = self.mutar(move |w| {
                    let solo_relevo = !pausa && relevo_id.is_some();
                    let mut origen = None;
                    if let Some(id) = relevo_id {
                        if pausa || !solo_tecnica { return Err("Sólo se puede liberar el relevo indicado".into()); }
                        if !vinculo_verificado { comprobar_cola_sin_motor(w, &retencion)?; }
                        let guardado = w.contexto_relevo(&retencion, &id)?;
                        if !guardado.is_null() {
                            if recibido != guardado || vinculo_verificado && proveedor.as_deref() != guardado["proveedor"].as_str() {
                                return Err("Actualiza el chat para recuperar el contexto del relevo".into());
                            }
                            if !w.entregas_inciertas(&retencion)?.is_empty() {
                                return Err("Resuelve la entrega anterior antes de continuar el relevo".into());
                            }
                            if !mensajes_del_chat(w, &retencion)?.is_empty() && relevo["contexto"] != guardado["contexto"] {
                                return Err("Falta aplicar el contexto al primer mensaje".into());
                            }

                            w.dejar_contexto_listo(&retencion, &id)?;
                            origen = Some(id.clone());
                        }
                        w.liberar_relevo(&retencion, &id)?;
                    } else if !pausa && w.relevo(&retencion)?.is_some() {
                        return Err("Confirma el relevo de esta conversación".into());
                    }
                    if !pausa && !w.entregas_inciertas(&retencion)?.is_empty() {
                        if !relevo.is_null() {
                            return Err("Hay una entrega sin confirmar. Revisa la cola antes del relevo".into());
                        }
                        return Ok(true);
                    }
                    if !relevo.is_null() {
                        let (primero, carga) = mensajes_del_chat(w, &retencion)?.into_iter().next()
                            .filter(|(t, _)| relevo["itemId"] == t.tarea)
                            .ok_or("Cambió el primer mensaje de la cola durante el relevo")?;

                        if origen.is_none() {
                            w.preparar_traspaso_de_cola(&primero, carga, &relevo["contexto"], None)?;
                        }
                    }
                    if solo_relevo { return w.pausa(&retencion, &chat); }
                    let tecnica = w.fijar_pausa(&retencion.clave(), pausa)?;
                    if !pausa {
                        let legada = w.pausa_legada(&retencion)?;
                        if legada {
                            if retencion.chat.is_some() && !vinculo_verificado {
                                return Err("Confirma el vínculo del chat para reanudar su cola".into());
                            }
                            w.liberar_pausa_legada(&retencion, solo_tecnica, vinculo_verificado)?;
                        }
                        if !tecnica && !legada && !solo_tecnica { w.detener_cola(&chat, false)?; }
                    }
                    w.pausa(&retencion, &chat)
                })?;
                json!({"ok":true,"pausada":pausada})
            }
            _ => return Err("Acción de cola desconocida".into()),
        };
        drop(identidad);
        drop(ciclo);
        if matches!(accion,"cola_pausar"|"cola_reanudar") {
            if let Some(pausa)=resultado["pausada"].as_bool(){self.observar_pausa(&hilo,pausa);}
        }

        if !soltar_sin_motor {
            if accion == "cola_reanudar" { self.avanzar_hilo(&hilo); }
            if matches!(accion, "cola_encolar" | "cola_reanudar") { self.fila_avanzar(&hilo); }
        }

        self.emitir_cola_durable(&hilo, None);
        Ok(resultado)
    }

    pub(super) async fn inyectar_pendientes(self: &Arc<Self>, req: Value) -> R<Value> {
        let hilo = req["hiloId"].as_str().ok_or("Falta hilo")?.to_owned();
        let turno = req["turnoId"].as_str().ok_or("Falta turno")?.to_owned();
        let ids: Vec<String> = serde_json::from_value(req["items"].clone()).map_err(|_| "Lote inválido")?;
        if ids.is_empty() || self.esta_bloqueado() || self.es_hilo_dag(&hilo) {
            return Err("No se puede intervenir en este hilo".into());
        }
        self.verificar_vinculo_motor(&req)?;
        let gen = self.gen_alojado(&hilo).ok_or("Motor no alojado")?;
        self.meta_tareas(&hilo).ok_or("Hilo no registrado")?;
        let n = self.clone();
        let h = hilo.clone();
        let chat = self.clave_detener(&h);
        let retencion = self.ambito_retencion(&h);
        let retencion_lote = retencion.clone();
        let receptor = self.identidad_turno_alojado(&hilo, gen);
        let intento = uuid()?;
        if CONTINUIDAD && (!receptor.is_object() || receptor["chatId"].as_str() != retencion.chat.as_deref()) {
            return Err("Cambió el dueño del turno".into());
        }
        let lote = tokio::task::spawn_blocking(move || n.mutar(move |w| {
            if w.pausa(&retencion_lote, &chat)?
                || w.modelo_vivo(&retencion_lote)?.is_some_and(|m| m.estado != "pendiente")
                || !w.viva_en_conversacion(&h, "turno", &retencion_lote.conv, retencion_lote.chat.as_deref(), Some(gen))?
                    .is_some_and(|t| t.tarea == turno && t.estado == "en_curso" && !t.cancelando)
            {
                return Ok(None);
            }
            let pendientes = mensajes_del_chat(w, &retencion_lote)?;
            if !pendientes.iter().map(|(m, _)| &m.tarea).eq(ids.iter()) {
                return Ok(None);
            }
            let mut lote = Vec::new();
            for (m, mut carga) in pendientes {
                if !CONTINUIDAD {
                    conservar_posicion(&m, &mut carga);
                    lote.push((w.paso(&m, "en_curso", "ok", &carga)?, carga, Value::Null));
                    continue;
                }

                let mut reserva = carga.clone();
                if reserva["chatId"].is_null() {
                    reserva["chatId"] = receptor["chatId"].clone();
                }
                reserva["posicionEnvio"] = json!(carga["posicionEnvio"].as_u64().unwrap_or(m.seq));
                reserva["intentoGuia"] = json!({"id":intento,"turnoId":turno,"receptor":receptor,
                    "indice":lote.len(),"cantidad":ids.len(),"itemId":m.tarea});
                let actual = w.paso(&m, "en_curso", "incierto", &reserva)?;
                conservar_posicion(&m, &mut carga);
                lote.push((actual, carga, reserva["intentoGuia"].clone()));
            }
            Ok(Some(lote))
        })).await.map_err(|_| "Falló la reserva del lote")??;
        let Some(lote) = lote else { return Ok(json!({"ok":true,"nativo":false})); };
        let mut textos = Vec::new();
        let mut visibles = Vec::new();
        let mut imagenes = Vec::new();

        let mut error_lectura = None;
        for (_, original, _) in &lote {
            let mut c = original.clone();
            if let Err(e) = self.expandir_envio(&mut c) { error_lectura = Some(e); break; }
            let texto = c["mensaje"].as_str().unwrap_or_default();
            if !texto.trim().is_empty() { textos.push(texto.to_owned()); }
            visibles.push(c["preguntaVisible"]["texto"].as_str().unwrap_or(texto).to_owned());
            if let Value::Array(a) = c["adjuntos"].take() { imagenes.extend(a); }
        }
        let visible = json!({"texto":visibles.join("\n\n"),"ts":ahora_ms()});
        let texto = textos.join("\n\n");
        let r = if error_lectura.is_some() {
            Value::Null
        } else {
            let mut guia = json!({"hiloId":hilo,"gen":gen,"turnoId":req["turnoId"],
                "vinculo":req["vinculo"],"preguntaVisible":visible});
            guia["texto"] = Value::String(texto);
            guia["imagenes"] = Value::Array(imagenes);
            self.accion_motor("motor_guiar", guia).await
        };
        let aceptado = (!CONTINUIDAD || r["ok"] == true) && r["nativo"] == true;
        let incierto = if CONTINUIDAD {
            error_lectura.is_none() && !aceptado
                && (r["incierto"] == true || r["nativo"] != false || r["ok"] != true)
        } else { r["incierto"] == true || error_lectura.is_some() };
        let n = self.clone();
        let fallo_local = error_lectura.is_some();
        tokio::task::spawn_blocking(move || {
            n.mutar(move |w| {
                for (m, carga, intento) in lote {
                    if !CONTINUIDAD {
                        if aceptado { w.paso(&m, "terminada", "ok", &Value::Null)?; }
                        else { w.paso(&m, "pendiente", "ok", &carga)?; }
                        continue;
                    }

                    if !w.tarea(&m.tarea)?.is_some_and(|t| t.rev == m.rev) { continue; }
                    if aceptado {
                        let recibo = json!({"itemId":m.tarea,"chatId":carga["chatId"],
                            "convId":m.conv_id,"acuseGuia":intento,"c12":carga["c12"]});
                        w.paso(&m, "terminada", "ok", &recibo)?;
                    } else if !incierto {
                        w.paso(&m, "pendiente", "ok", &carga)?;
                    }
                }
                if fallo_local || !CONTINUIDAD && incierto { w.fijar_pausa(&retencion.clave(), true)?; }
                Ok(())
            })?;
            n.emitir_cola_durable(&hilo, None);
            if !aceptado { n.fila_avanzar(&hilo); }
            Ok::<_, String>(())
        }).await.map_err(|_| "Falló la confirmación del lote")??;
        if let Some(e) = error_lectura { return Err(e); }
        if !CONTINUIDAD && incierto { return Err("Sin confirmación del motor. Cola pausada. Revisa el chat antes de reanudar.".into()); }
        if incierto { return Err("Sin confirmación del motor. Revisa la entrega en la cola antes de repetirla.".into()); }
        Ok(json!({"ok":true,"nativo":aceptado,"preguntaVisible":visible}))
    }

    pub(super) fn admite_guia_alojada(&self, hilo: &str) -> bool {
        self.codex_alojado.gen(hilo).is_some() || self.claude_alojado.gen(hilo).is_some()
            || self.acp_alojado.admite_guia(hilo)
    }

    pub(super) fn turno_para_guia(&self, req: &Value, gen: u64) -> R<bool> {
        self.verificar_vinculo_motor(req)?;
        let hilo = req["hiloId"].as_str().unwrap_or_default();
        let g = mutex(&self.estado);
        Ok(!g.bloqueado && req["gen"] == gen && g.sesiones.get(hilo)
            .filter(|s| s.gen == Some(gen) && s.turno.compactando_desde.is_none())
            .and_then(|s| s.turno.pregunta.as_ref())
            .is_some_and(|p| req["turnoId"] == p.turno_id))
    }

    pub(super) fn registrar_guia(&self, req: &Value, gen: u64, imagenes: usize) -> Value {
        let mut g = mutex(&self.estado);
        if let Some(s) = g.sesiones.get_mut(req["hiloId"].as_str().unwrap_or_default())
            .filter(|s| s.gen == Some(gen) && s.turno.pregunta.as_ref().is_some_and(|p| req["turnoId"] == p.turno_id))
        {
            s.turno.registrar_intervencion(MensajeTurno::nuevo(req["texto"].as_str().unwrap_or_default(),
                &req["preguntaVisible"], imagenes));
        }
        json!({"ok":true,"nativo":true})
    }

    pub(super) fn emitir_cola_durable(&self, hilo: &str, entregado: Option<&Value>) {
        if let (Some(d), Some(_)) = (self.diario(), self.meta_tareas(hilo)) {
            let chat = self.clave_detener(hilo);
            let retencion = self.ambito_retencion(hilo);
            if let Ok((pendientes, pausada)) =
                d.leer_carga(|w| Ok((mensajes_del_chat(w, &retencion)?.len(), w.pausa(&retencion, &chat)?)))
            {
                let entregado = entregado.filter(|a| a["chatId"].as_str() == retencion.chat.as_deref()
                    && a["convId"] == retencion.conv);
                let gen = entregado.and_then(|a| a["gen"].as_u64()).or_else(|| self.gen_alojado(hilo));
                self.bus.publicar("orquestacion", "cola_estado", json!({
                    "hiloId":hilo,"chatId":retencion.chat,"convId":retencion.conv,
                    "pendientes":pendientes,"pausada":pausada,
                    "itemId":entregado.map(|a| &a["itemId"]),
                    "gen":gen,"traspasoRelevo":entregado.is_some_and(|a| a["traspasoRelevo"] == true),
                }));
            }
        }
    }

    pub(super) fn modelo_mcp_durable(
        &self,
        token: &str,
        actor: &super::modelo_mcp::ActorModelo,
        solicitud: &super::modelo_mcp::SolicitudModelo,
        alta: Option<(super::modelo_mcp::TurnoModelo, Value)>,
    ) -> R<Option<Value>> {
        use super::modelo_mcp::OPERACION_NO_DISPONIBLE;

        let boveda = mutex(&self.tareas.ciclo_boveda);
        let identidad = mutex(&self.identidades_io);
        if &self.actor_modelo_mcp(token)? != actor {
            return Err(OPERACION_NO_DISPONIBLE.into());
        }
        let diario = self.diario().ok_or("DAEMON_LOCKED")?;
        let buscar = |w: &Escritura<'_>, chat: &str, conv: &str, id: &str, solicitud: &Value| -> R<Option<(String, Value)>> {
            let Some(t) = w.tarea(id)? else { return Ok(None); };
            if t.clase != "modelo" || t.conv_id != conv {
                return Err(OPERACION_NO_DISPONIBLE.into());
            }
            let carga = w.recibo_modelo_mcp(&t)?.ok_or(OPERACION_NO_DISPONIBLE)?;
            if carga["chatId"] != chat || &carga["solicitudModeloMcp"] != solicitud {
                return Err(OPERACION_NO_DISPONIBLE.into());
            }
            Ok(Some((t.estado, carga["spec"].clone())))
        };
        let normalizada = solicitud.normalizada();
        let previa = diario.leer_carga(|w| buscar(w, &actor.chat, &actor.conv, &solicitud.id, &normalizada))?;
        if let Some((estado, spec)) = previa {
            return Ok(Some(solicitud.acuse(actor, &estado, &spec)));
        }
        let Some((turno, spec)) = alta else { return Ok(None); };
        if !self.turno_modelo_codex_vigente(actor, &turno) {
            return Err("El turno Codex confirmado cambió antes del alta".into());
        }
        let ambito = self.ambito_retencion(&actor.hilo);
        if !ambito.conv_unica || ambito.chat.as_deref() != Some(actor.chat.as_str()) {
            return Err(OPERACION_NO_DISPONIBLE.into());
        }
        let id = solicitud.id.clone();
        let carga = json!({"spec":spec,"chatId":actor.chat,"solicitudModeloMcp":normalizada});
        let spec = carga["spec"].clone();
        self.mutar(move |w| {
            let t = w.tarea(&turno.turno)?.filter(|t| t.clase == "turno" && t.estado == "en_curso"
                && !t.cancelando && t.hilo_id == ambito.hilo && t.conv_id == ambito.conv)
                .ok_or("El turno Codex confirmado cambió antes del alta")?;
            let previa = w.carga(&t)?;
            if previa["gen"] != turno.gen || previa["alojamiento"]["gen"] != turno.gen
                || previa["alojamiento"]["proveedor"] != "codex"
                || previa["alojamiento"]["sesionMotor"] != turno.sesion
                || previa["alojamiento"]["instancia"] != turno.instancia
                || previa["alojamiento"]["chatId"].as_str() != ambito.chat.as_deref()
            {
                return Err("El turno Codex confirmado cambió antes del alta".into());
            }
            Self::registrar_modelo_pendiente(w, &ambito, &id, &carga).map_err(|error| {
                if matches!(error.as_str(), "CONFLICTO_ID" | "CONFLICTO_REV") {
                    OPERACION_NO_DISPONIBLE.into()
                } else {
                    error
                }
            })?;

            if w.tarea(&id)?.is_none() {
                return Err(OPERACION_NO_DISPONIBLE.into());
            }
            Ok(())
        })?;
        drop(identidad);
        drop(boveda);
        self.fila_avanzar(&actor.hilo);
        Ok(Some(solicitud.acuse(actor, "pendiente", &spec)))
    }

    fn registrar_modelo_pendiente(w: &mut Escritura<'_>, ambito: &AmbitoRetencion, id: &str, carga: &Value) -> R<()> {
        if let Some(viejo) = w.modelo_vivo(ambito)?.filter(|t| t.estado == "pendiente") {
            w.paso(&viejo, "cancelada", "cancelada", &Value::Null)?;
        }
        w.cambiar(id, Tarea::nueva(id, &ambito.hilo, &ambito.conv, "modelo"), 0, carga, true)?;
        Ok(())
    }

    fn modelo_durable(&self, accion: &str, req: &Value) -> R<Value> {
        let identidad = mutex(&self.identidades_io);
        if accion == "modelo_cancelar" {
            let id = req["tareaId"].as_str().map(str::to_owned);
            let hilo = req["hiloId"].as_str().map(str::to_owned);
            let ambito = hilo.as_deref().map(|hilo| self.ambito_retencion(hilo));
            let destinos = if id.is_some() && ambito.is_none() {
                self.hilos().iter().map(|m| self.ambito_retencion(&m.hilo_id)).collect()
            } else {
                Vec::new()
            };
            let (resultado, h) = self.mutar(move |w| {
                let t = if let Some(id) = id {
                    w.tarea(&id)?
                } else if let Some(ambito) = &ambito {
                    w.modelo_vivo(ambito)?
                } else {
                    None
                };
                let Some(t) = t.filter(|t| t.clase == "modelo") else {
                    return Ok(("desconocida", String::new()));
                };
                let destino = if let Some(ambito) = &ambito {
                    if !w.modelo_de_chat(&t, ambito)? {
                        return Ok(("desconocida", String::new()));
                    }
                    Some(ambito)
                } else if !t.finalizada() && w.es_operacion_legada(&t.tarea)? {
                    let mut propio = None;
                    for ambito in &destinos {
                        if w.modelo_de_chat(&t, ambito)? {
                            propio = Some(ambito);
                            break;
                        }
                    }
                    if propio.is_none() {
                        return Ok(("desconocida", String::new()));
                    }
                    propio
                } else {
                    None
                };
                let h = destino.map_or_else(|| t.hilo_id.clone(), |ambito| ambito.hilo.clone());
                if t.estado != "pendiente" {
                    return Ok(("ya_aplicado", h));
                }
                let carga = w.carga(&t)?;
                let chat = destino.and_then(|ambito| ambito.chat.as_deref()).or(carga["chatId"].as_str());
                w.paso(&t, "cancelada", "cancelada", &Value::Null)?;
                if let Some(turno) = w
                    .viva_en_conversacion(&h, "turno", &t.conv_id, chat, None)?
                    .filter(|t| t.estado == "reintentable")
                {
                    w.paso(&turno, "fallida", "cuota", &Value::Null)?;
                }
                Ok(("cancelada", h))
            })?;
            drop(identidad);
            self.fila_avanzar(&h);
            return Ok(json!({"ok":true,"resultado":resultado,"cancelado":resultado=="cancelada"}));
        }
        let h = req["hiloId"].as_str().ok_or("Falta hiloId")?.to_owned();
        let m = self.meta_hilo(&h).ok_or("Hilo no registrado")?;
        if m.es_sala || m.webhook_restringido || m.forzar_sin_bypass_http {
            return Err("El hilo no permite cambiar de modelo".into());
        }
        let spec = req["spec"].as_object().ok_or("Modelo inválido")?.clone();
        let id = uuid()?;
        let i = id.clone();
        let ambito = self.ambito_retencion(&h);
        let carga = json!({"spec":spec,"chatId":ambito.chat});
        self.mutar(move |w| {
            Self::registrar_modelo_pendiente(w, &ambito, &i, &carga)
        })?;
        drop(identidad);
        self.fila_avanzar(&h);
        Ok(json!({"ok":true,"estado":"pendiente","tareaId":id}))
    }

    pub(super) fn receptor(&self) -> Option<String> {
        mutex(&self.tareas.receptor)
            .as_ref()
            .map(|(i, _, _)| i.clone())
    }

    pub(super) fn receptor_pid(&self) -> Option<(u32, u64)> {
        mutex(&self.tareas.receptor)
            .as_ref()
            .map(|(_, pid, inicio)| (*pid, *inicio))
            .filter(|(pid, inicio)| ffi::inicio_proceso(*pid) == Some(*inicio))
    }

    pub(super) fn fila_avanzar(&self, hilo: &str) {
        if self.esta_bloqueado() || self.fila_caido() {
            return;
        }
        let Some(meta) = self.meta_tareas(hilo) else {
            return;
        };
        let estado = mutex(&self.estado);
        let sesion = estado.sesiones.get(hilo);

        if meta.es_nodo_flujo && sesion.is_some_and(|s| s.alojada && (
            s.conv_espacio != meta.conv_id || s.chat_id != meta.chat_id
            || (!s.sesion_motor.is_empty() && (meta.conv_id.is_empty()
                || !meta.session_id.is_empty() && s.sesion_motor != meta.session_id))))
        {
            return;
        }
        let (gen, ocupado) = sesion
            .filter(|s| s.conv_espacio == meta.conv_id && s.chat_id.as_ref().is_none_or(|id| Some(id) == meta.chat_id.as_ref()))
            .map_or((None, false), |s| {
                (s.gen, s.meta.estado == "trabajando" || s.turno.compactando_desde.is_some()
                    || s.turno.compactacion_manual.is_some())
            });
        drop(estado);

        if meta.es_nodo_flujo && !self.tiene_motor_de_entrega(hilo) {
            return;
        }
        if ocupado || self.turno_orquestado_vivo(hilo) {
            return;
        }
        let h = hilo.to_owned();
        let receptor = self.receptor();
        let chat = self.clave_detener(hilo);
        let retencion = self.ambito_retencion(hilo);
        let alojamiento = self.identidad_turno_alojado(hilo, gen.unwrap_or(1));
        let resultado = self.mutar(move |w| {
            if w.pausa(&retencion, &chat)? {
                return Ok(None);
            }
            let turno = w.viva_en_conversacion(&h, "turno", &meta.conv_id, meta.chat_id.as_deref(), gen)?;
            if turno.as_ref().is_some_and(|t| t.estado != "reintentable") {
                return Ok(None);
            }
            if let Some(t) = &turno {
                let c = w.carga(t)?;
                if c["reservaAuto"].is_object() { return Ok(None); }
                if c["autoModelo"].is_string() && (alojamiento["chatId"] != c["alojamiento"]["chatId"]
                    || alojamiento["proveedor"] != c["alojamiento"]["proveedor"]
                    || alojamiento["instancia"] != c["alojamiento"]["instancia"]
                    || alojamiento["gen"] != c["alojamiento"]["gen"]
                    || w.modelo_vivo(&retencion)?.is_some_and(|m| c["autoModelo"] != m.tarea)) {
                    w.paso(t,"fallida","cuota",&Value::Null)?;
                    return Ok(None);
                }
            }
            let instancia = receptor.map_or_else(|| w.receptor(), Ok)?;
            if let Some(t) = w.modelo_vivo(&retencion)? {
                if t.estado != "pendiente" {
                    return Ok(None);
                }
                let carga = w.carga(&t)?;
                let t = w.reservar_modelo(&t, &retencion)?;
                if let Some(reserva) = &turno {
                    let mut guardada = w.carga(reserva)?;
                    guardada["modeloReservaCuota"] = json!(t.tarea);
                    w.reemplazar_carga(reserva, &guardada)?;
                }
                let mut orden = json!({"tipo":"aplicar_modelo","hilo":h,"gen":gen.unwrap_or(1),
                    "spec":carga["spec"],"tareaId":t.tarea});
                if alojamiento["chatId"].is_string() && w.es_operacion_legada(&t.tarea)? {
                    orden["soloMotorAlojado"] = json!({"chatId":alojamiento["chatId"],"gen":gen,
                        "sesionMotor":alojamiento["sesionMotor"]});
                }
                let o = w.guardar_orden(&orden, &t, &instancia)?;
                return Ok(Some(o));
            }
            if let Some(t) = turno {
                if w.tiene_retencion_legada(&t.tarea)? { return Ok(None); }
                let mut carga = w.carga(&t)?;
                if let Some(spec) = auto_cuota::modelo_confirmado(w, &t, &carga, &retencion)? {
                    let mut config = carga["config"].as_object().cloned().unwrap_or_default();
                    config.extend(spec["spec"].as_object().cloned().unwrap_or_default());
                    carga["config"] = Value::Object(config);
                    return preparar_envio(w, t, carga, gen.unwrap_or(1), &instancia, &alojamiento).map(Some);
                }

                w.paso(&t, "fallida", "cuota", &Value::Null)?;
            }
            if let Some((m, mut carga)) = mensajes_del_chat(w, &retencion)?.into_iter().next() {
                let comando = carga["c12"]["comando"].as_bool().unwrap_or_else(||
                    carga["mensaje"].as_str().is_some_and(contenido_envio::es_comando));
                if let Some((origen, datos)) = w.contexto_listo(&retencion)?.filter(|_| !comando) {
                    if datos["proveedor"] != alojamiento["proveedor"] || datos["convId"] != retencion.conv {
                        return Err("El contexto pertenece a otro proveedor o conversación".into());
                    }
                    w.preparar_traspaso_de_cola(&m, carga, &datos["contexto"], Some(&origen))?;
                    carga = w.carga(&m)?;
                    w.retirar_contexto_listo(&retencion)?;
                }
                conservar_posicion(&m, &mut carga);
                w.paso(&m, "en_curso", "ok", &carga)?;
                if carga["c12"].is_object() && carga["traspasoRelevo"].is_string() {
                    carga["contextoC12"] = carga["traspasoRelevo"].clone();
                    if carga["origenRelevo"].is_string() { carga["contextoUnicoC12"] = json!(true); }
                    carga["tsC12"] = json!(m.ts);
                } else if let Some(contexto) = carga["traspasoRelevo"].as_str() {
                    let mensaje = carga["mensaje"].as_str().unwrap_or_default();
                    let prefijo = format!("{contexto}\n\n---\n\n");
                    let con_contexto = if carga["origenRelevo"].is_string() && mensaje.starts_with(&prefijo) {
                        mensaje.to_owned()
                    } else { format!("{prefijo}{mensaje}") };
                    if carga["preguntaVisible"].is_null() {
                        carga["preguntaVisible"] = json!({"texto":mensaje,"ts":m.ts});
                    }
                    carga["mensaje"] = json!(con_contexto);
                }
                let id = uuid()?;
                let t = w.cambiar(
                    &id,
                    Tarea::nueva(&id, &h, &m.conv_id, "turno"),
                    0,
                    &carga,
                    false,
                )?;
                return preparar_envio(w, t, carga, gen.unwrap_or(1), &instancia, &alojamiento).map(Some);
            }
            Ok(None)
        });
        if let Ok(Some(o)) = resultado {
            let id = o.id.clone();
            let modelo = o.tipo == "aplicar_modelo";
            let _ = self.enviar_orden_durable(o);
            if modelo && self.receptor().is_none() && mutex(&self.orquestacion.puerto).is_some() {
                let sin_reserva = !self.fila_turno_activo(hilo);
                if sin_reserva {
                    let _ = self.confirmar_orden_durable(
                        &json!({"ordenId":id,"fase":"ejecutada","ok":true}),
                    );
                }
            }
        }
    }

    pub(super) fn fila_cierre_turno(
        &self,
        hilo: &str,
        texto: &str,
        error_motor: bool,
        cuota: bool,
        cierre: Arc<CierrePendiente>,
    ) -> R<Option<FinConsulta>> {
        let h = hilo.to_owned();
        let ambito = self.ambito_retencion(hilo);
        cierre.senal_operativa.store(0, Ordering::Relaxed);
        let (conv, chat, gen) = (cierre.conv.clone(), cierre.chat.clone(), cierre.gen);
        let instancia = self.instancia_proceso.clone();
        let respuesta = texto.to_owned();
        let fechas = (cuota && cierre.alojado)
            .then(|| crate::motor::cuota_proto::restablecimientos_en(&self.base, ahora_ms()));
        self.mutar(move |w| {
            let t = if let Some(id) = &cierre.turno {
                w.tarea(id)?
            } else if let Some(id) = cierre.tarea.get() {
                id.as_deref().map(|id| w.tarea(id)).transpose()?.flatten()
            } else {
                let actual = w.viva_en_conversacion(&h, "turno", &conv, chat.as_deref(), Some(gen))?;
                let _ = cierre.tarea.set(actual.as_ref().map(|t| t.tarea.clone()));
                actual
            };
            let Some(t) = t else {
                if cierre.turno.is_some() && w.viva_en_conversacion(&h, "turno", &conv, chat.as_deref(), Some(gen))?.is_some() {
                    return Err("El turno activo no corresponde al cierre".into());
                }
                return Ok(None);
            };
            let tardia = t.estado == "fallida" && t.motivo == "incierto"
                && cierre.alojado && cierre.turno.is_some() && !error_motor && cierre.ev["ok"] == true;
            if t.estado != "en_curso" && !tardia { return Ok(None); }
            let carga = w.carga(&t)?;
            let origen = &carga["alojamiento"];
            if t.clase != "turno" || t.hilo_id != h || (!t.conv_id.is_empty() && t.conv_id != conv
                    && !(conv.is_empty() && cierre.turno.is_some() && chat.is_some()
                        && ambito.chat == chat && ambito.conv == t.conv_id))
                || carga["gen"].as_u64().is_some_and(|g| g != gen)
                || origen["chatId"].as_str().or(carga["chatId"].as_str()).is_some_and(|id| Some(id) != chat.as_deref())
                || origen["gen"].as_u64().is_some_and(|g| g != gen)
                || origen["instancia"].as_str().is_some_and(|i| i != instancia)
                || origen["sesionMotor"].as_str().is_some_and(|s| !s.is_empty() && s != cierre.sesion)
            {
                return Err("El cierre no corresponde al dueño del turno".into());
            }
            if tardia {
                if chat.is_none() || origen["chatId"] != chat.as_deref().unwrap_or_default()
                    || origen["gen"] != gen || origen["instancia"] != instancia
                    || cierre.sesion.is_empty() || !origen["sesionMotor"].is_string()
                {
                    return Err("Respuesta tardía sin identidad confirmada".into());
                }
                if carga["consultaId"].is_string() { w.confirmar_contexto_flujo(&t.tarea)?; }
                if let Some(id) = carga["itemId"].as_str() {
                    if let Some(m) = w.tarea(id)?.filter(|m| m.conv_id == t.conv_id && m.estado == "fallida" && m.motivo == "incierto") {
                        w.paso(&m, "terminada", "ok", &Value::Null)?;
                    }
                }
                w.paso(&t, "terminada", "ok", &json!({"chatId":chat}))?;
                return Ok(None);
            }
            let acuse = w.ultimo_acuse_envio(&t.tarea)?;
            let ultima = acuse.as_ref().and_then(|a| a["ordenId"].as_str());
            let fiable = acuse.as_ref().is_some_and(|a| a["fase"] == "ejecutada"
                || !error_motor && (carga["c12"]["admision"] != 1 || a["fase"] == "entregada"));
            if let Some(acuse) = acuse.as_ref().filter(|_| fiable) {
                confirmar_mensaje_enviado(w, &t, &carga, acuse["ordenId"].clone())?;
            } else if let Some(m) = carga["itemId"].as_str().map(|id| w.tarea(id)).transpose()?.flatten()
                .filter(|m| m.estado == "en_curso")
            {
                if carga["c12"]["admision"] == 1 {
                    let pendiente = w.carga(&m)?;
                    w.paso(&m, "en_curso", "incierto", &pendiente)?;
                } else {
                    w.paso(&m, "terminada", "ok", &Value::Null)?;
                }
            }
            for o in w
                .ordenes_incompletas()?
                .into_iter()
                .filter(|o| o.tarea == t.tarea)
            {
                let corresponde = fiable && ultima == Some(o.id.as_str()) && o.tipo == "enviar";
                w.fase(&o.id, if carga["c12"]["admision"] != 1 || corresponde { "ejecutada" } else { "fallida" })?;
            }
            if t.cancelando {
                w.paso(&t, "cancelada", "cancelada", &Value::Null)?;
                cierre.senal_operativa.store(1, Ordering::Relaxed);
                return cerrar_consulta_del_turno(w, &t, &carga, "cancelada", None);
            }
            if !error_motor {
                w.paso(&t, "terminada", "ok", &json!({"chatId":chat}))?;
                return cerrar_consulta_del_turno(w, &t, &carga, "respondida", Some(&respuesta));
            }
            let motivo = if cuota { "cuota" } else { "error_motor" };
            let puede = cuota
                && (carga["c12"]["admision"] != 1 || fiable)
                && carga["consultaId"].is_null()
                && carga["reintentos"].as_u64().unwrap_or(0) == 0
                && ambito.conv == conv && ambito.chat == chat
                && w.modelo_vivo(&ambito)?
                    .is_some_and(|m| m.estado == "pendiente");
            if cuota && !puede && cierre.alojado && !chat.as_deref().unwrap_or_default().is_empty()
                && carga["consultaId"].is_null() && origen["chatId"].as_str() == chat.as_deref()
            {
                let mut carga = carga.clone();

                let coincide = |id: &str| id == t.conv_id
                    || (t.conv_id.is_empty() && id == cierre.sesion);
                let elegible = fiable && cierre.turno.as_deref()==Some(t.tarea.as_str())
                    && !cierre.sesion.is_empty() && coincide(&conv) && coincide(&ambito.conv)
                    && carga["itemId"].is_string() && carga["c12"]["comando"]!=true
                    && carga["reintentos"].as_u64().unwrap_or_default()==0
                    && cierre.sin_efectos && origen["instancia"]==instancia && origen["gen"]==gen
                    && ambito.chat==chat;
                if elegible {
                    carga["relevoElegible"]=json!(true);
                    carga["alojamiento"]["sesionMotor"]=json!(cierre.sesion);
                }
                let reset = origen["proveedor"].as_str()
                    .and_then(|p| fechas.as_ref()?.get(p)).copied();
                if auto_cuota::registrar(w, &t, &carga, fiable, None, reset, ahora_ms())? {
                    cierre.senal_operativa.store(if elegible {3} else {2}, Ordering::Relaxed);
                }
                return Ok(None);
            }
            let fin = w.paso(
                &t,
                "fallida",
                motivo,
                if puede { &carga } else { &Value::Null },
            )?;
            if puede {
                w.paso(&fin, "reintentable", "cuota", &carga)?;
            }
            cerrar_consulta_del_turno(w, &t, &carga, "error", Some(&respuesta))
        })
    }

    pub(super) fn fila_avanzar_tras_cierre(&self, hilo: &str) {
        self.emitir_cola_durable(hilo, None);
        self.fila_avanzar(hilo);
    }

    fn detener_durable(&self, req: &Value) -> R<Value> {
        let h = req["hiloId"].as_str().ok_or("Falta hiloId")?.to_owned();
        let id = req["objetivo"]["id"]
            .as_str()
            .ok_or("Falta objetivo")?
            .to_owned();
        let rev = req["objetivo"]["rev"].as_u64().ok_or("Falta rev")?;
        let clase = req["objetivo"]["clase"]
            .as_str()
            .filter(|c| matches!(*c, "turno" | "flujo"))
            .ok_or("Objetivo inválido")?
            .to_owned();
        let receptor = self.receptor();
        let chat = self.clave_detener(&h);
        let meta = self.meta_tareas(&h);
        let gen = self.gen_alojado(&h);
        let ambito = self.ambito_retencion(&h);
        let (resultado, ordenes, consultas) = self.mutar(move |w| {
            let t = w
                .tarea(&id)?
                .filter(|t| t.hilo_id == h && t.clase == clase)
                .ok_or("Objetivo desconocido")?;
            if t.finalizada() {
                return Ok(("ya_terminada", Vec::new(), Vec::new()));
            }
            if rev != t.rev {
                return Err("CONFLICTO_REV".into());
            }
            if t.cancelando {
                return Ok(("cancelando", Vec::new(), Vec::new()));
            }
            let carga = w.carga(&t)?;
            if clase == "turno" && (meta.as_ref().is_some_and(|m| !turno_de_chat(&t, &carga, m, gen))
                || w.operacion_legada(&t.tarea, &ambito)?.is_some_and(|(propia, _)| !propia))
            {
                return Err("Objetivo desconocido".into());
            }
            w.detener_cola(&chat, true)?;

            if clase == "turno" {
                if let Some(cid) = carga["consultaId"].as_str() {
                    if let Some(c) = w.tarea(cid)?.filter(|c| c.clase == "consulta" && !c.finalizada()) {
                        let datos = w.carga(&c)?;
                        if let Some(fin) = retirar_relevo_sin_recibir(w, &c, &datos, Some(&id))? {
                            return Ok(("cancelada", Vec::new(), vec![(c.tarea, Some(fin))]));
                        }
                    }
                }
            }
            if t.estado == "reintentable" {
                w.paso(&t, "cancelada", "cancelada", &Value::Null)?;
                return Ok(("cancelada", Vec::new(), Vec::new()));
            }
            let mut nuevo = t.pasar("en_curso", "cancelada");
            nuevo.cancelando = true;
            let t = w.cambiar(&uuid()?, nuevo, t.rev, &carga, false)?;
            let instancia = receptor.map_or_else(|| w.receptor(), Ok)?;
            let tipo = if clase == "flujo" {
                "cancelar_flujo"
            } else {
                "cancelar"
            };
            let o = w.guardar_orden(
                &json!({"tipo":tipo,"hilo":h,"turnoId":id,"tareaId":id,
                "corridaId":carga["corridaId"]}),
                &t,
                &instancia,
            )?;
            let mut ordenes = vec![o];
            let mut consultas = Vec::new();
            for hija in w
                .vivas()?
                .into_iter()
                .filter(|x| matches!(x.clase.as_str(), "flujo" | "consulta") && x.tarea != id)
            {
                let b = w.carga(&hija)?;
                if b["origenTurno"] != id && b["corridaVinculada"] != id {
                    continue;
                }
                if hija.clase == "consulta" {
                    let fin = cancelar_consulta(w, &hija, &b)?;
                    consultas.push((hija.tarea, fin));
                } else if !hija.cancelando && hija.estado == "en_curso" {
                    let mut siguiente = hija.pasar("en_curso", "cancelada");
                    siguiente.cancelando = true;
                    let t = w.cambiar(&uuid()?, siguiente, hija.rev, &b, false)?;
                    ordenes.push(w.guardar_orden(
                        &json!({"tipo":"cancelar_flujo","hilo":hija.hilo_id,
                        "tareaId":hija.tarea,"corridaId":b["corridaId"]}),
                        &t,
                        &instancia,
                    )?);
                }
            }
            Ok(("cancelando", ordenes, consultas))
        })?;
        for (c, fin) in consultas {
            let _ = self.consulta_accion("consulta_cancelar", &json!({"consultaId":c}), None);
            if let Some(fin) = fin { self.aplicar_fin_consulta(fin); }
        }
        if let Some(primera) = ordenes.first() {
            self.emitir_cola_durable(&primera.hilo, None);
            if clase_turno(req) {
                self.denegar_permisos_al_detener(&primera.hilo);
            }
        }
        for o in ordenes {
            let _ = self.enviar_orden_durable(o);
        }

        Ok(json!({"ok":true,"resultado":resultado}))
    }

    fn confirmar_orden_durable(&self, req: &Value) -> R<Value> {
        self.resolver_acuse_orden(req, false)
    }

    fn resolver_acuse_orden(&self, req: &Value, rechazo_local: bool) -> R<Value> {
        let id = req["ordenId"].as_str().ok_or("Falta ordenId")?.to_owned();
        let fase = req["fase"]
            .as_str()
            .filter(|x| matches!(*x, "entregada" | "ejecutada"))
            .ok_or("Fase inválida")?
            .to_owned();
        let ok = req["ok"] == true;
        let ejecutada = fase == "ejecutada";
        let error_motor = req["error"].as_str().map(str::to_owned);
        enum Acuse { Cola(Value), Consulta(String) }
        let (h,permiso,acuse,fin_consulta)=self.mutar(move |w| {
            if w.confirmada(&id)? {return Ok((String::new(),None,None,None));}
            let o=w.orden(&id)?.ok_or("Orden inexistente")?;

            let consulta = o.tipo == "enviar" && o.valor["consultaId"].is_string();
            if consulta && ok && ejecutada {
                w.confirmar_contexto_flujo(&o.tarea)?;
            }
            if o.fase=="ejecutada" || o.fase=="fallida" || fase=="entregada" && o.fase=="entregada" {
                return Ok((if consulta { String::new() } else { o.hilo },None,None,None));
            }
            if consulta && rechazo_local && !ok && o.fase == "intencion" {
                w.liberar_contexto_no_despachado(&o.tarea)?;
            }
            w.fase(&id,if ok {&fase} else {"fallida"})?;
            let Some(t)=w.tarea(&o.tarea)?.filter(|t| !t.finalizada()) else {return Ok((o.hilo,None,None,None));};
            if o.tipo=="responder_permiso" && (ejecutada || !ok) {
                let p=json!({"hiloId":o.hilo,"gen":o.valor["gen"],"requestId":o.valor["requestId"],"fallo":!ok});
                return Ok((o.hilo,Some(p),None,None));
            }
            let mut entregado=None;
            let mut fin_consulta=None;
            match o.tipo.as_str() {
                "enviar" => {
                    if ok && ejecutada && !t.cancelando && o.valor["consultaId"].is_string() {
                        entregado = Some(Acuse::Consulta(t.tarea.clone()));
                    }
                    if ok && ejecutada && o.valor["itemId"].is_string() {
                        let carga = w.carga(&t)?;
                        if let Some(acuse) = confirmar_mensaje_enviado(w, &t, &carga, json!(id))? {
                            entregado = Some(Acuse::Cola(acuse));
                        }
                    } else if !ok {
                        if let Some(m) = o.valor["itemId"].as_str().map(|id| w.tarea(id)).transpose()?.flatten()
                            .filter(|m| m.estado == "en_curso")
                        {
                            if o.valor["c12"].is_object() && !t.cancelando {
                                let mut original = w.carga(&m)?;
                                original["errorEnvio"] = json!(error_motor.as_deref().unwrap_or("Motor sin confirmación")
                                    .chars().take(512).collect::<String>());
                                let ambito = AmbitoRetencion { hilo:m.hilo_id.clone(), conv:m.conv_id.clone(),
                                    chat:original["chatId"].as_str().map(str::to_owned), conv_unica:false };
                                w.fijar_pausa(&ambito.clave(), true)?;
                                w.paso(&m, "pendiente", "ok", &original)?;
                            } else {
                                w.paso(&m, "fallida", "error_motor", &Value::Null)?;
                            }
                        }
                    }
                    if !ok && !t.cancelando {
                        let carga = w.carga(&t)?;
                        w.paso(&t,"fallida","error_motor",&Value::Null)?;
                        fin_consulta = cerrar_consulta_del_turno(w, &t, &carga, "error", error_motor.as_deref())?;
                    }
                }
                "consulta_efimera" if !ok && t.clase == "consulta" => {
                    w.paso(&t, "fallida", "error_motor", &Value::Null)?;
                    fin_consulta = Some(FinConsulta {
                        id: t.tarea.clone(), hilo: o.hilo.clone(), turno: String::new(),
                        estado: "error", respuesta: None,
                    });
                }
                "aplicar_modelo" if ejecutada || !ok => {
                    let carga = w.carga(&t)?;
                    w.paso(&t,if ok {"terminada"} else {"fallida"},if ok {"ok"} else {"error_motor"},
                        if ok { &carga } else { &Value::Null })?;
                    if !ok {
                        if let Some(turno) = w.viva_en_conversacion(&o.hilo, "turno", &t.conv_id,
                            carga["chatId"].as_str(), o.valor["gen"].as_u64())?.filter(|t| t.estado == "reintentable")
                        {
                            w.paso(&turno,"fallida","cuota",&Value::Null)?;
                        }
                    }
                }
                "cancelar"|"cancelar_forzada"|"cancelar_flujo" if ejecutada && ok && t.cancelando => {
                    let carga = w.carga(&t)?;
                    w.paso(&t,"cancelada",if o.tipo=="cancelar_forzada" {"forzada"} else {"cancelada"},&Value::Null)?;
                    if t.clase == "turno" {
                        w.retirar_intenciones(&t.tarea)?;
                        fin_consulta = cerrar_consulta_del_turno(w, &t, &carga, "cancelada", None)?;
                    }
                }
                _ => {}
            }
            Ok((o.hilo,None,entregado,fin_consulta))
        })?;
        if h.is_empty() { return Ok(json!({"ok":true})); }
        let entregado = match acuse {
            Some(Acuse::Consulta(turno)) => {
                self.confirmar_entrega(&h, &turno);
                None
            }
            Some(Acuse::Cola(item)) => Some(item),
            None => None,
        };
        if let Some(fin) = fin_consulta {
            self.aplicar_fin_consulta(fin);
        }
        if let Some(p) = permiso {
            let _ = self.permiso_accion("motor_permiso_entregado", &p, None);
        }
        if !self.fila_punto(if ejecutada {
            "tras_ejecutada"
        } else {
            "tras_entregada"
        }) {
            self.emitir_cola_durable(&h, entregado.as_ref());
            self.fila_avanzar(&h);
        }
        Ok(json!({"ok":true}))
    }

    fn estado_orden_durable(&self, req: &Value) -> R<Value> {
        let id = req["ordenId"].as_str().ok_or("Falta ordenId")?.to_owned();
        let d = self.diario().ok_or("DAEMON_LOCKED")?;
        let o = d.leer_carga(|w| w.orden(&id))?.ok_or("Orden inexistente")?;
        let activa = matches!(o.fase.as_str(), "intencion" | "entregada");
        let consulta = o.tipo == "enviar" && o.valor["consultaId"].is_string();
        if !activa && !consulta { return Ok(json!({"ok":true})); }
        let fiable = req["instancia"] == o.instancia
            && req["desde"]
                .as_u64()
                .is_some_and(|desde| desde <= o.emitida);
        let estado = if fiable {
            req["estado"].as_str().unwrap_or("sin_historial")
        } else {
            "sin_historial"
        }.to_owned();
        if estado == "ejecutada" {
            return self
                .confirmar_orden_durable(&json!({"ordenId":id,"fase":"ejecutada","ok":true}));
        }
        if !activa { return Ok(json!({"ok":true})); }
        let ambito = self.ambito_retencion(&o.hilo);
        if d.leer_carga(|w| w.orden_legada_bloqueada(&o, &ambito))? {
            return Ok(json!({"ok":true}));
        }
        let cancelar = matches!(
            o.tipo.as_str(),
            "cancelar" | "cancelar_forzada" | "cancelar_flujo"
        );
        let vigente = d.leer_carga(|w| {
            let Some(t) = w.tarea(&o.tarea)?.filter(|t| !t.finalizada()) else {
                return Ok(false);
            };
            Ok(match o.tipo.as_str() {
                "enviar" => !t.cancelando && t.estado == "en_curso"
                    && match o.valor["consultaId"].as_str() {
                        Some(id) => w.tarea(id)?.is_some_and(|c| c.clase == "consulta" && !c.finalizada()),
                        None => true,
                    },
                "aplicar_modelo" => w.modelo_vivo(&ambito)?.is_some_and(|m| m.tarea == t.tarea),
                "cancelar" | "cancelar_forzada" | "cancelar_flujo" => t.cancelando,
                _ => false,
            })
        })?;
        let vigente = vigente && ahora_ms().saturating_sub(o.emitida) < SIETE_DIAS;
        if vigente
            && (estado == "desconocida" || estado == "recibida" && o.tipo != "enviar" || cancelar)
        {
            let _ = self.enviar_orden_durable(o);
        } else if !cancelar {
            let fin = self.mutar(move |w| {
                let mut fin = None;
                let Some(actual) = w.orden(&id)?.filter(|orden| matches!(orden.fase.as_str(), "intencion" | "entregada"))
                    else { return Ok(fin); };
                w.fase(&id, "fallida")?;
                let mut carga_turno = Value::Null;
                if let Some(t) = w
                    .tarea(&o.tarea)?
                    .filter(|t| !t.finalizada() && !t.cancelando)
                {
                    if t.clase == "turno" {
                        carga_turno = w.carga(&t)?;

                        if estado == "desconocida" && actual.fase == "intencion" && consulta
                            && actual.valor["soloMotorAlojado"].is_null()
                            && carga_turno["alojamiento"].is_null() && carga_turno["avanceConfirmado"].is_null()
                            && carga_turno["consultaId"] == actual.valor["consultaId"]
                            && w.tarea(actual.valor["consultaId"].as_str().unwrap_or(""))?
                                .is_some_and(|c| c.clase == "consulta" && c.estado == "cancelada")
                        {
                            w.liberar_contexto_no_despachado(&t.tarea)?;
                        }
                        fin = cerrar_consulta_del_turno(w, &t, &carga_turno, "error", None)?;
                        if vigente && carga_turno["alojamiento"].is_object() {
                            carga_turno["acuseEnvio"] = json!({"ordenId":id,"fase":actual.fase,"estado":estado});
                            carga_turno["sinDespachoVerificado"] = json!(false);
                        } else {
                            carga_turno = Value::Null;
                        }
                    }

                    if t.clase == "consulta" && o.tipo == "consulta_efimera" {
                        fin = Some(FinConsulta {
                            id: t.tarea.clone(), hilo: o.hilo.clone(), turno: String::new(),
                            estado: "error", respuesta: None,
                        });
                    }
                    for item in [o.valor["itemId"].as_str(), Some(t.tarea.as_str())]
                        .into_iter()
                        .flatten()
                    {
                        if let Some(actual) = w.tarea(item)?.filter(|m| m.estado == "en_curso") {
                            w.paso(
                                &actual,
                                "fallida",
                                if vigente { "incierto" } else { "rechazada" },
                                if actual.tarea == t.tarea && actual.clase == "turno" { &carga_turno } else { &Value::Null },
                            )?;
                        }
                    }
                }
                Ok(fin)
            })?;
            if let Some(fin) = fin {
                self.aplicar_fin_consulta(fin);
            }
        }
        Ok(json!({"ok":true}))
    }
}

fn cancelar_consulta(w: &mut Escritura<'_>, consulta: &Tarea, carga: &Value) -> R<Option<FinConsulta>> {
    w.paso(consulta, "cancelada", "cancelada", &Value::Null)?;
    w.retirar_intenciones(&consulta.tarea)?;
    retirar_relevo_sin_recibir(w, consulta, carga, None)
}

fn consulta_sin_recibir(
    w: &Escritura<'_>, turno: &str, datos: &Value, acuse: &Value, fase_actual: &str,
) -> R<bool> {
    let Some(id) = acuse["ordenId"].as_str() else { return Ok(false); };
    if acuse["fase"] != "intencion" || !datos["avanceConfirmado"].is_null() { return Ok(false); }
    Ok(w.orden(id)?.is_some_and(|o| o.tipo == "enviar" && o.tarea == turno && o.fase == fase_actual
        && o.valor["soloMotorAlojado"].is_object() && o.valor["turnoId"] == turno
        && o.valor["consultaId"] == datos["consultaId"]))
}

fn retirar_relevo_sin_recibir(
    w: &mut Escritura<'_>, consulta: &Tarea, carga: &Value, objetivo: Option<&str>,
) -> R<Option<FinConsulta>> {
    let Some(relevo) = carga["contextoFlujo"]["traspasoId"].as_str() else { return Ok(None); };
    let Some(id) = w.turno_contexto_pendiente(relevo)? else { return Ok(None); };
    if objetivo.is_some_and(|t| t != id) { return Ok(None); }
    let Some(turno) = w.tarea(&id)?.filter(|t| t.clase == "turno" && t.estado == "en_curso")
        else { return Ok(None); };
    let datos = w.carga(&turno)?;
    if datos["consultaId"] != consulta.tarea { return Ok(None); }
    let Some(acuse) = w.ultimo_acuse_envio(&id)? else { return Ok(None); };
    if !consulta_sin_recibir(w, &id, &datos, &acuse, "intencion")? { return Ok(None); }
    w.retirar_intenciones(&id)?;
    w.paso(&turno, "cancelada", "cancelada", &Value::Null)?;
    w.liberar_contexto_no_despachado(&id)?;
    cerrar_consulta_del_turno(w, &turno, &datos, "cancelada", None)
}

fn cerrar_consulta_del_turno(
    w: &mut Escritura<'_>,
    turno: &Tarea,
    carga: &Value,
    estado: &'static str,
    respuesta: Option<&str>,
) -> R<Option<FinConsulta>> {
    let Some(id) = carga["consultaId"].as_str() else {
        return Ok(None);
    };
    if estado == "respondida" { w.confirmar_contexto_flujo(&turno.tarea)?; }
    let consulta = w.tarea(id)?.filter(|t| t.clase == "consulta");
    let mut fin = FinConsulta {
        id: id.into(),
        hilo: turno.hilo_id.clone(),
        turno: turno.tarea.clone(),
        estado,
        respuesta: respuesta.map(str::to_owned),
    };
    let Some(consulta) = consulta else {
        return Ok(Some(fin));
    };
    if consulta.finalizada() {
        fin.estado = match consulta.estado.as_str() {
            "terminada" => "respondida",
            "cancelada" | "expirada" => "cancelada",
            _ => "error",
        };
        fin.respuesta = w.carga(&consulta)?["resultado"]["respuesta"]
            .as_str()
            .map(str::to_owned);
        return Ok(Some(fin));
    }
    let (estado_tarea, motivo) = match estado {
        "respondida" => ("terminada", "ok"),
        "cancelada" => ("cancelada", "cancelada"),
        _ => ("fallida", "error_motor"),
    };
    let mut datos = w.carga(&consulta)?;
    let mut resultado = json!({"respuesta":respuesta});
    limitar_resultado(&mut resultado);
    datos["resultado"] = resultado;
    w.paso(&consulta, estado_tarea, motivo, &datos)?;
    Ok(Some(fin))
}

fn estado_envio_rol(w: &Escritura<'_>, t: &Tarea, c: &Value, destino: &Value) -> R<&'static str> {
    let Some(chat) = destino["chatId"].as_str().filter(|s| !s.is_empty()) else {
        return Ok("sin_confirmar");
    };
    if t.clase != "mensaje" || destino["itemId"] != t.tarea || c["itemId"] != t.tarea
        || c["chatId"] != chat || c["convId"] != t.conv_id
        || (destino["convId"] != "" && destino["convId"] != t.conv_id)
    {
        return Ok("sin_confirmar");
    }
    match t.estado.as_str() {
        "terminada" if t.motivo == "ok" && c["acuseEnvio"]["fase"] == "ejecutada"
            && c["acuseEnvio"]["ordenId"].as_str().is_some_and(|s| !s.is_empty())
            && c["turnoId"].as_str().is_some_and(|s| !s.is_empty())
            && c["instanciaMotor"].as_str().is_some_and(|s| !s.is_empty())
            && c["proveedor"].is_string() && c["proveedor"] == destino["proveedor"]
            && c["gen"].is_u64() && c["gen"] == destino["gen"] => Ok("ejecutada"),
        "en_curso" => Ok("en_curso"),
        "pendiente" => {
            let ambito = AmbitoRetencion { hilo: t.hilo_id.clone(), chat: Some(chat.to_owned()),
                conv: t.conv_id.clone(), conv_unica: false };
            Ok(if w.pausa(&ambito, &format!("chat:{chat}"))? { "pausada" } else { "pendiente" })
        }
        "cancelada" => Ok("cancelada"),
        "fallida" => Ok("fallida"),
        _ => Ok("sin_confirmar"),
    }
}

fn acuse_del_mensaje_enviado(w: &Escritura<'_>, turno: &Tarea, carga: &Value) -> R<Option<Value>> {
    let Some(id) = carga["itemId"].as_str() else { return Ok(None); };
    let Some(mensaje) = w.tarea(id)?.filter(|m| m.clase == "mensaje"
        && m.estado == "terminada" && m.conv_id == turno.conv_id) else { return Ok(None); };
    let recibo = w.carga(&mensaje)?;
    let motor = &carga["alojamiento"];
    let coincide = motor["chatId"].is_string() && motor["gen"].is_u64() && motor["instancia"].is_string()
        && recibo["chatId"] == motor["chatId"] && recibo["gen"] == motor["gen"]
        && recibo["instanciaMotor"] == motor["instancia"] && recibo["proveedor"] == motor["proveedor"]
        && recibo["turnoId"] == turno.tarea && recibo["acuseEnvio"]["fase"] == "ejecutada"
        && recibo["acuseEnvio"]["ordenId"].is_string();
    Ok(coincide.then(|| recibo["acuseEnvio"].clone()))
}

fn confirmar_mensaje_enviado(
    w: &mut Escritura<'_>,
    turno: &Tarea,
    carga: &Value,
    orden_id: Value,
) -> R<Option<Value>> {
    let Some(id) = carga["itemId"].as_str() else { return Ok(None); };
    let Some(m) = w.tarea(id)?.filter(|m| m.clase == "mensaje" && m.conv_id == turno.conv_id
        && (m.estado == "en_curso" || carga["continuacionSinDespacho"] == true
            && m.estado == "fallida" && m.motivo == "incierto")) else { return Ok(None); };
    let alojamiento = &carga["alojamiento"];
    let chat = alojamiento["chatId"].as_str().or(carga["chatId"].as_str());
    if carga["c12"]["admision"] == 1 {
        let o = w.orden(orden_id.as_str().ok_or("Falta orden")?)?.ok_or("Orden no disponible")?;
        if o.tipo != "enviar" || o.tarea != turno.tarea || o.valor["turnoId"] != turno.tarea
            || o.valor["itemId"] != id || o.valor["c12"] != carga["c12"]
            || (carga["gen"].is_u64() && o.valor["gen"] != carga["gen"])
            || !matches!(o.fase.as_str(), "entregada" | "ejecutada")
            || w.carga(&m)?["chatId"].as_str() != chat
            || !w.ultimo_acuse_envio(&turno.tarea)?.is_some_and(|a| a["ordenId"] == o.id)
        {
            return Err("La recepción no corresponde al envío".into());
        }
    }
    if CONTINUIDAD {
        if let (Some(chat), Some(origen)) = (chat, carga["origenRelevo"].as_str()) {
            w.confirmar_relevo(&m, chat, origen)?;
        }
    }
    let recibo = json!({"itemId":id,"chatId":chat,"convId":turno.conv_id,"turnoId":turno.tarea,
        "gen":alojamiento["gen"],"proveedor":alojamiento["proveedor"],"instanciaMotor":alojamiento["instancia"],
        "traspasoRelevo":carga["traspasoRelevo"].is_string(),
        "acuseEnvio":{"ordenId":orden_id,"fase":"ejecutada"}});
    w.paso(&m, "terminada", "ok", &recibo)?;
    Ok(Some(recibo))
}

fn comprobar_cola_sin_motor(w: &Escritura<'_>, ambito: &AmbitoRetencion) -> R<()> {
    if !mensajes_del_chat(w, ambito)?.is_empty() || !w.entregas_inciertas(ambito)?.is_empty()
        || w.pausa_legada(ambito)? || w.modelo_vivo(ambito)?.is_some() {
        return Err("Hay trabajo pendiente. Confirma el nuevo motor y el contexto antes de reanudar.".into());
    }
    Ok(())
}

fn mensaje_de_chat(w: &Escritura<'_>, t: &Tarea, carga: &Value, ambito: &AmbitoRetencion) -> R<bool> {
    if let Some((propia, _)) = w.operacion_legada(&t.tarea, ambito)? {
        return Ok(propia);
    }
    Ok(t.conv_id == ambito.conv && carga["chatId"].as_str()
        .map_or(t.hilo_id == ambito.hilo, |chat| ambito.chat.as_deref() == Some(chat)))
}

fn conservar_posicion(m: &Tarea, carga: &mut Value) {
    if carga["c12"].is_object() && carga["posicionEnvio"].is_null() {
        carga["posicionEnvio"] = json!(m.seq);
    }
}

fn mensajes_del_chat(w: &Escritura<'_>, ambito: &AmbitoRetencion) -> R<Vec<(Tarea, Value)>> {
    let tareas = if ambito.chat.is_some() { w.mensajes_pendientes_en_conversacion(&ambito.conv)? }
        else { w.pendientes(&ambito.hilo, "mensaje")? };
    let mut mensajes = Vec::new();
    for t in tareas {
        let mut carga = w.carga(&t)?;
        if mensaje_de_chat(w, &t, &carga, ambito)? {
            if carga["convId"] == "" { carga["convId"] = json!(ambito.conv); }
            mensajes.push((t, carga));
        }
    }
    mensajes.sort_by_key(|(m, c)| c["posicionEnvio"].as_u64().unwrap_or(m.seq));
    Ok(mensajes)
}

fn turno_de_chat(t: &Tarea, carga: &Value, meta: &MetaHilo, gen: Option<u64>) -> bool {
    let chat = carga["alojamiento"]["chatId"].as_str().or(carga["chatId"].as_str());
    t.conv_id == meta.conv_id && chat.is_none_or(|c| Some(c) == meta.chat_id.as_deref())
        && gen.zip(carga["gen"].as_u64()).is_none_or(|(actual, anterior)| actual == anterior)
}

fn turno_legado_verificado(w: &Escritura<'_>, t: &Tarea, carga: &Value) -> R<bool> {
    if let Some(id) = carga["itemId"].as_str() {
        return Ok(w.tarea(id)?.is_some_and(|m| m.clase == "mensaje"
            && m.hilo_id == t.hilo_id && m.conv_id == t.conv_id));
    }
    if let Some(id) = carga["consultaId"].as_str() {
        let Some(consulta) = w.tarea(id)?.filter(|c| c.clase == "consulta") else { return Ok(false); };
        return Ok(carga["gen"].is_u64() && w.carga(&consulta)?["destino"] == t.hilo_id);
    }
    Ok(carga["gen"].is_u64() && carga.as_object().is_some_and(|c| c.len() == 2))
}

fn actor_mismo_chat(req: &Value, meta: &MetaHilo) -> bool {
    meta.chat_id.as_ref().is_some_and(|id| req["actorVerificado"]["chatId"] == *id)
        && req["actorVerificado"]["convId"] == meta.conv_id
}

fn preparar_envio(
    w: &mut Escritura<'_>,
    t: Tarea,
    mut carga: Value,
    gen: u64,
    instancia: &str,
    alojamiento: &Value,
) -> R<Orden> {
    if t.estado == "reintentable" && t.motivo == "cuota" {
        carga["reintentos"] = json!(1);
    }
    if alojamiento.is_object() {
        carga["alojamiento"] = alojamiento.clone();
        carga["gen"] = json!(gen);
    }
    let t = w.paso(&t, "en_curso", "ok", &carga)?;
    let mut orden = json!({"tipo":"enviar","hilo":t.hilo_id,"gen":gen,"tareaId":t.tarea,"turnoId":t.tarea,
        "itemId":carga["itemId"],"mensaje":carga["mensaje"],"adjuntos":carga["adjuntos"],"convId":carga["convId"],"config":carga["config"]});
    for k in ["c12","contextoC12","tsC12","contextoUnicoC12","origenRelevo"] {
        if let Some(v) = carga.get(k) { orden[k] = v.clone(); }
    }
    if alojamiento["chatId"].is_string() && alojamiento["sesionMotor"].as_str().is_some_and(|s| !s.is_empty()) {
        orden["soloMotorAlojado"] = json!({"chatId":alojamiento["chatId"],"gen":gen,
            "sesionMotor":alojamiento["sesionMotor"]});
    }
    if let Some(visible) = carga.get("preguntaVisible") {
        orden["preguntaVisible"] = visible.clone();
    }
    w.guardar_orden(&orden, &t, instancia)
}

fn limitar_resultado(r: &mut Value) {
    const LIMITE: usize = 1024 * 1024;
    if r.to_string().len() <= LIMITE {
        return;
    }
    let texto = r["respuesta"]
        .as_str()
        .or_else(|| r["texto"].as_str())
        .unwrap_or("");
    let mut fin = texto.len().min(LIMITE / 2);
    while !texto.is_char_boundary(fin) {
        fin -= 1;
    }
    *r = json!({"respuesta":&texto[..fin],"recortado":true,"referencia":r["corridaId"]});
}

fn clase_turno(req: &Value) -> bool {
    req["objetivo"]["clase"] == "turno"
}
