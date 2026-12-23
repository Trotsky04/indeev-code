//! Retención y limpieza de la telemetría local.

use super::recursos::{Disco, TOPE};
use super::{
    ahora_ms, params, Connection, Duration, Instant, Path, ESPERA_SQLITE, RETENCION_DIAS_DEFAULT,
};

const REINTENTO: Duration = Duration::from_secs(5);
const INTERVALO_PURGA: Duration = Duration::from_secs(86_400);
const FILAS_POR_TABLA: usize = 64;

pub(super) struct Mantenimiento {
    tope: u64,
    intervalo_purga: Duration,
    proxima_purga: Instant,
    proximo_intento: Instant,
}

impl Default for Mantenimiento {
    fn default() -> Self {
        Self::nuevo(TOPE, INTERVALO_PURGA)
    }
}

impl Mantenimiento {
    pub(super) fn nuevo(tope: u64, intervalo_purga: Duration) -> Self {
        let ahora = Instant::now();
        Self {
            tope,
            intervalo_purga,
            proxima_purga: ahora,
            proximo_intento: ahora,
        }
    }

    pub(super) fn tope(&self) -> u64 {
        self.tope
    }

    pub(super) fn atender(&mut self, conn: &mut Connection, ruta: &Path) -> Option<Disco> {
        let disco = Disco::medir(ruta)?;
        let ahora = Instant::now();
        let purga_vencida = ahora >= self.proxima_purga;
        let wal_en_presion = disco.wal > 0 && disco.nivel_con_tope(0, self.tope) >= 2;
        if ahora < self.proximo_intento || (!purga_vencida && !wal_en_presion) {
            return Some(disco);
        }
        self.proximo_intento = ahora + REINTENTO;
        if !disco.margen_mantenimiento() {
            return Some(disco);
        }

        let resultado = (|| -> rusqlite::Result<bool> {
            conn.busy_timeout(Duration::ZERO)?;
            if wal_en_presion {
                let ocupado: i64 =
                    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
                if ocupado != 0 {
                    return Ok(false);
                }
            }
            if purga_vencida {
                return purgar_vencidos(conn);
            }
            Ok(false)
        })();
        let _ = conn.busy_timeout(ESPERA_SQLITE);
        if matches!(resultado, Ok(true)) {
            self.proxima_purga = Instant::now() + self.intervalo_purga;
        }
        Disco::medir(ruta)
    }
}

fn purgar_vencidos(conn: &mut Connection) -> rusqlite::Result<bool> {
    let corte = ahora_ms().saturating_sub(i64::from(RETENCION_DIAS_DEFAULT) * 86_400_000);
    let tx = conn.transaction()?;
    let semana = ahora_ms().saturating_sub(7 * 86_400_000);
    let mut completa = super::operativa::retener(&tx, semana, false)? < 512;
    for tabla in [
        "turnos_metricas",
        "compactacion_eventos",
        "repomap_eventos",
        "memoria_eventos",
        "anomalias_harness",
    ] {
        let filas = tx.execute(
            &format!(
                "DELETE FROM {tabla} WHERE id IN (
                SELECT id FROM {tabla} WHERE ts_ms < ?1 ORDER BY ts_ms LIMIT ?2
            )"
            ),
            params![corte, FILAS_POR_TABLA as i64],
        )?;
        completa &= filas < FILAS_POR_TABLA;
    }
    tx.commit()?;
    Ok(completa)
}
