//! Sumidero de eventos común a la ventana y al daemon.

#![forbid(unsafe_code)]

use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};

type Sumidero = Arc<dyn Fn(&str, Value) + Send + Sync>;

#[derive(Clone)]
pub struct EmisorEventos {
    sumidero: Sumidero,
}

impl std::fmt::Debug for EmisorEventos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EmisorEventos")
    }
}

impl EmisorEventos {
    pub fn desde_app<R: Runtime>(app: AppHandle<R>) -> Self {
        Self::desde_fn(move |evento, payload| {
            let _ = app.emit(evento, payload);
        })
    }

    pub fn desde_fn(f: impl Fn(&str, Value) + Send + Sync + 'static) -> Self {
        Self { sumidero: Arc::new(f) }
    }

    pub fn nulo() -> Self {
        Self::desde_fn(|_, _| {})
    }

    pub fn emit<S: Serialize>(&self, evento: &str, payload: S) -> Result<(), String> {
        let v = serde_json::to_value(payload).map_err(|e| e.to_string())?;
        (self.sumidero)(evento, v);
        Ok(())
    }

    pub fn emitir_valor(&self, evento: &str, payload: Value) {
        (self.sumidero)(evento, payload);
    }

    pub fn con_espejo(&self, otro: EmisorEventos) -> Self {
        let a = self.sumidero.clone();
        let b = otro.sumidero;
        Self::desde_fn(move |evento, payload| {
            a(evento, payload.clone());
            b(evento, payload);
        })
    }
}
