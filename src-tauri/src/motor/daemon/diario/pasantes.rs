//! Cola persistente de trabajadores en paralelo.

use super::*;
use crate::motor::dag_tokio::{EncargoPasante, RegistroPasantes};

fn aad(id: &str, fase: &str) -> String {
    format!("pasantes:v1:{id}:{fase}")
}

impl Escritura<'_> {
    fn guardar_pasante(&self, e: &EncargoPasante, retirar: Option<String>) -> R<()> {
        let carga = self
            .sellar(&aad(&e.id, &e.estado), &json!([e, e.sello, e.operacion]))?
            .ok_or("Encargo sin carga")?;
        let ts = ahora_ms() as i64;
        let n = match e.estado.as_str() {
            "pendiente" => {
                let bytes = carga.len() as u64;
                if self.bytes_db.saturating_add(bytes) > self.limites.bytes
                    || self.limites.disco.is_some_and(|b| b < 512 * MIB + bytes)
                {
                    return Err("DIARIO_LLENO".into());
                }
                self.t.execute(
                    "INSERT INTO pasantes(id,fase,ts,carga) VALUES(?,?,?,?)",
                    params![e.id, e.estado, ts, carga],
                )
            }
            "en_curso" | "hecho" | "error" | "incierto" => {
                let anterior = if e.estado == "en_curso" {
                    "pendiente"
                } else {
                    "en_curso"
                };
                self.t.execute(
                    "UPDATE pasantes SET fase=?,ts=?,carga=? WHERE id=? AND fase=?",
                    params![e.estado, ts, carga, e.id, anterior],
                )
            }
            _ => return Err("Fase de pasante desconocida".into()),
        }
        .map_err(err)?;
        if n != 1 {
            return Err("Transición de pasante obsoleta".into());
        }
        if let Some(id) = retirar {
            self.t
                .execute(
                    "DELETE FROM pasantes WHERE id=? AND fase IN ('hecho','error','incierto')",
                    [id],
                )
                .map_err(err)?;
        }
        Ok(())
    }

    fn recuperar_pasantes(&self) -> R<Vec<EncargoPasante>> {
        self.t
            .execute(
                "DELETE FROM pasantes WHERE fase IN ('hecho','error','incierto') AND ts<?",
                [ahora_ms().saturating_sub(SIETE_DIAS) as i64],
            )
            .map_err(err)?;
        let epoca = numero(self.t, "epoca")?;
        let mut encargos = Vec::new();
        {
            let mut stmt = self
                .t
                .prepare("SELECT id,fase,carga FROM pasantes ORDER BY secuencia")
                .map_err(err)?;
            let mut filas = stmt.query([]).map_err(err)?;
            while let Some(fila) = filas.next().map_err(err)? {
                let id: String = fila.get(0).map_err(err)?;
                let fase: String = fila.get(1).map_err(err)?;
                let valor = self.abrir_carga(&aad(&id, &fase), epoca, fila.get(2).map_err(err)?)?;
                let (mut e, sello, operacion): (EncargoPasante, [u8; 32], Option<[u8; 32]>) =
                    serde_json::from_value(valor).map_err(err)?;
                if e.id != id || e.estado != fase {
                    return Err(DIARIO_ILEGIBLE.into());
                }
                e.sello = Some(sello);
                e.operacion = operacion;
                encargos.push(e);
            }
        }
        for e in encargos.iter_mut().filter(|e| e.estado == "en_curso") {
            e.estado = "incierto".into();
            e.error = Some("Se interrumpió el daemon después de reservar el encargo. Verifica el resultado antes de repetir.".into());
            e.fin_ms = Some(ahora_ms());
            self.guardar_pasante(e, None)?;
        }
        Ok(encargos)
    }
}

impl RegistroPasantes for Diario {
    fn recuperar(&self) -> R<Vec<EncargoPasante>> {
        self.escribir(|w| w.transaccion(|t| t.recuperar_pasantes()).map(|x| x.0))
    }

    fn guardar(&self, encargo: &EncargoPasante, retirar: Option<String>) -> R<()> {
        let e = encargo.clone();
        let escribir = move |w: &mut Escritor| {
            w.transaccion(|t| t.guardar_pasante(&e, retirar))
                .map(|_| ())
        };

        if tokio::runtime::Handle::try_current()
            .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread)
        {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            self.tx
                .try_send(Trabajo::Directo(Box::new(move |w| {
                    let _ = tx.send(escribir(w));
                })))
                .map_err(err)?;
            return rx.recv().map_err(err)?;
        }
        self.escribir(escribir)
    }
}
