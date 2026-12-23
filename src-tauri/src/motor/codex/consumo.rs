//! Contabilidad de consumo de Codex sin contar dos veces los totales reenviados.

use super::super::telemetria::Medicion;
use serde_json::Value;
use std::time::Instant;

type Cuenta = [u64; 5];
fn cuenta(v: &Value) -> Option<Cuenta> {
    let n = |a: &str, b: &str| v[a].as_u64().or_else(|| v[b].as_u64());
    let cr = n("cachedInputTokens", "cached_input_tokens").unwrap_or_default();
    let cw = n("cacheWriteInputTokens", "cache_write_input_tokens").unwrap_or_default();
    Some([
        n("inputTokens", "input_tokens")?.max(cr.saturating_add(cw)),
        n("outputTokens", "output_tokens")?,
        cr,
        cw,
        n("reasoningOutputTokens", "reasoning_output_tokens").unwrap_or_default(),
    ])
}
#[derive(Default)]
pub(super) struct Consumo {
    total: Option<Cuenta>,
    suma: Option<Cuenta>,
    medicion: Medicion,
    inicio: Option<Instant>,
    ventana: Option<u64>,
    compactando: Option<(Instant, Option<u64>)>,
    fin_compacto: bool,
}
impl Consumo {
    pub fn comenzar(&mut self) {
        self.suma = None;
        self.medicion = Medicion::default();
        self.inicio = Some(Instant::now());
        self.fin_compacto = false;
        self.compactando = None;
    }
    pub fn texto(&mut self) {
        if let Some(i) = self.inicio {
            self.medicion
                .primer_texto_ms
                .get_or_insert(i.elapsed().as_millis() as u64);
        }
    }
    pub fn registrar(&mut self, u: &Value, activo: bool, ventana: Option<u64>) {
        if let Some(n) = ventana {
            self.ventana = Some(n);
        }
        let ult = cuenta(&u["last"]);
        let acum = cuenta(&u["total"]);
        let anterior = self.total;
        self.total = acum;
        if !activo {
            return;
        }
        let paso = match (anterior, acum) {
            (Some(a), Some(b)) if a == b => return,
            (Some(a), Some(b)) if (0..5).all(|i| b[i] >= a[i]) => {
                let delta = std::array::from_fn(|i| b[i] - a[i]);
                if Some(delta) != ult {
                    self.medicion.agrupada = true;
                }
                delta
            }
            _ => {
                if anterior.is_some() || acum != ult || acum.is_none() {
                    self.medicion.parcial = true;
                }
                let Some(p) = ult else { return };
                p
            }
        };
        if paso[0] == 0 && paso[1] == 0 {
            return;
        }
        let suma = self.suma.get_or_insert([0; 5]);
        for i in 0..5 {
            suma[i] = suma[i].saturating_add(paso[i]);
        }
        self.medicion.agregar(paso, self.ventana, self.inicio);
    }
    pub fn terminar(&mut self) -> (Option<Cuenta>, Medicion) {
        self.inicio = None;
        self.compactando = None;
        (self.suma.take(), std::mem::take(&mut self.medicion))
    }
    pub fn iniciar_compactacion(&mut self) {
        self.fin_compacto = false;
        self.compactando
            .get_or_insert((Instant::now(), self.ventana));
    }
    pub fn compactado(&mut self) -> Option<super::Evento> {
        if self.fin_compacto {
            return None;
        }
        self.fin_compacto = true;
        let (antes, latencia_ms) = self
            .compactando
            .take()
            .map(|(t, n)| (n, Some(t.elapsed().as_millis() as u64)))
            .unwrap_or_default();
        let despues = self.ventana.filter(|v| antes.is_some_and(|a| a > *v));
        Some(super::Evento::Compactado {
            antes,
            despues,
            latencia_ms,
        })
    }
}
