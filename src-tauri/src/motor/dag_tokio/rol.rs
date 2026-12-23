//! Opciones de cada rol de un flujo.

use super::{ModoSeguridad, NodoDag};
use crate::motor::sistema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfiguracionRol {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modelo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub esfuerzo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<bool>,
    #[serde(rename = "_wtCwd", skip_serializing_if = "Option::is_none")]
    pub copia: Option<String>,
    #[serde(rename = "_wtRama", skip_serializing_if = "Option::is_none")]
    pub rama: Option<String>,
    #[serde(rename = "_techoBypass", skip_serializing_if = "Option::is_none")]
    pub techo_bypass: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct InicioRol {
    pub cwd: String,
    pub modelo: Option<String>,
    pub esfuerzo: Option<String>,
    pub modo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
}

impl ConfiguracionRol {
    pub fn resolver(&self, base: &str, techo: ModoSeguridad) -> Result<InicioRol, String> {
        let opcion = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
        let origen = self
            .cwd
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(base);
        let cwd = if self.worktree == Some(true) {
            let ruta = self.copia.as_deref().ok_or(
                "El rol requiere una copia aislada. Despliega el rol antes de ejecutar el flujo.",
            )?;
            let diagnostico = verificar_copia(origen, ruta, self.rama.as_deref());
            if !diagnostico.coincide {
                return Err(diagnostico.to_string());
            }
            ruta
        } else {
            origen
        };
        if !cwd.is_empty() && (!Path::new(cwd).is_absolute() || !Path::new(cwd).is_dir()) {
            return Err("La carpeta del rol no está disponible".into());
        }
        let pedido = self
            .modo
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        let modo = match pedido {
            _ if techo.modo_plan => "plan",
            "bypassPermissions" if self.techo_bypass == Some(false) => "default",
            "bypassPermissions" if techo.sin_bypass => "acceptEdits",
            "plan" | "default" | "acceptEdits" | "auto" | "dontAsk" | "bypassPermissions" => pedido,
            _ => return Err("Modo del rol desconocido".into()),
        };
        Ok(InicioRol {
            cwd: cwd.to_owned(),
            modelo: opcion(&self.modelo),
            esfuerzo: opcion(&self.esfuerzo),
            modo: modo.into(),
            sandbox: self.sandbox,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum MotivoCopia {
    RepositorioBaseNoDisponible,
    CopiaNoDisponible,
    CopiaNoAislada,
    OtroRepositorio,
    RamaDistinta,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct DiagnosticoCopia {
    coincide: bool,
    repo_coincide: bool,
    rama_esperada: Option<String>,
    rama_real: Option<String>,
    motivo: Option<MotivoCopia>,
}

impl fmt::Display for DiagnosticoCopia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.motivo {
            Some(MotivoCopia::RepositorioBaseNoDisponible) => {
                f.write_str("El repositorio base del rol no está disponible.")
            }
            Some(MotivoCopia::CopiaNoDisponible) => {
                f.write_str("La carpeta de la copia aislada del rol no está disponible.")
            }
            Some(MotivoCopia::CopiaNoAislada) => {
                f.write_str("La carpeta del rol no es una copia aislada gestionada.")
            }
            Some(MotivoCopia::OtroRepositorio) => {
                f.write_str("La copia aislada del rol pertenece a otro repositorio.")
            }
            Some(MotivoCopia::RamaDistinta) => write!(
                f,
                "La copia aislada del rol esperaba la rama «{}» y tiene «{}».",
                self.rama_esperada.as_deref().unwrap_or("sin registrar"),
                self.rama_real.as_deref().unwrap_or("no disponible")
            ),
            None => f.write_str("La copia aislada corresponde al rol."),
        }
    }
}

#[derive(Default)]
struct EstadoGitCopia {
    cwd: Option<PathBuf>,
    raiz: Option<PathBuf>,
    rama: Option<String>,
    worktree_gestionado: bool,
}

impl EstadoGitCopia {
    fn leer(cwd: &str) -> Self {
        let info = sistema::git_info_sin_cambios(cwd);
        if info["esGit"] != true {
            return Self::default();
        }
        let ruta = |campo: &str| info[campo].as_str().and_then(canonizar);
        Self {
            cwd: ruta("cwd"),
            raiz: ruta("raiz"),
            rama: info["rama"]
                .as_str()
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
            worktree_gestionado: info["esWorktree"] == true && info["gestionado"] == true,
        }
    }
}

fn canonizar(ruta: &str) -> Option<PathBuf> {
    if ruta.is_empty() {
        return None;
    }
    Path::new(ruta).canonicalize().ok()
}

fn diagnosticar_copia(
    origen: &EstadoGitCopia,
    info: &EstadoGitCopia,
    copia: Option<&Path>,
    rama: Option<&str>,
) -> DiagnosticoCopia {
    let rama = rama.filter(|r| !r.is_empty());
    let repo_coincide = origen.raiz.is_some() && origen.raiz == info.raiz;
    let motivo = if origen.cwd.is_none() || origen.raiz.is_none() {
        Some(MotivoCopia::RepositorioBaseNoDisponible)
    } else if copia.is_none() {
        Some(MotivoCopia::CopiaNoDisponible)
    } else if !info.worktree_gestionado
        || copia != info.cwd.as_deref()
        || copia == origen.cwd.as_deref()
    {
        Some(MotivoCopia::CopiaNoAislada)
    } else if !repo_coincide {
        Some(MotivoCopia::OtroRepositorio)
    } else if rama.is_some_and(|r| Some(r) != info.rama.as_deref()) {
        Some(MotivoCopia::RamaDistinta)
    } else {
        None
    };
    DiagnosticoCopia {
        coincide: motivo.is_none(),
        repo_coincide,
        rama_esperada: rama.map(str::to_owned),
        rama_real: info.rama.clone(),
        motivo,
    }
}

fn verificar_copia(base: &str, copia: &str, rama: Option<&str>) -> DiagnosticoCopia {
    let origen = EstadoGitCopia::leer(base);
    let info = EstadoGitCopia::leer(copia);
    diagnosticar_copia(&origen, &info, canonizar(copia).as_deref(), rama)
}

impl NodoDag {
    pub fn con_base(mut self, base: &str) -> Self {
        if self
            .inicio
            .cwd
            .as_deref()
            .or(self.cfg["cwd"].as_str())
            .is_none_or(|d| d.trim().is_empty())
        {
            self.inicio.cwd = Some(base.to_owned());
        }
        self
    }

    pub fn configuracion(&self) -> Result<ConfiguracionRol, String> {
        let mut c = self.inicio.clone();
        if self.cfg.is_object() {
            let anterior: ConfiguracionRol = serde_json::from_value(self.cfg.clone())
                .map_err(|e| format!("Configuración del rol inválida: {e}"))?;
            c.modelo = c.modelo.or(anterior.modelo);
            c.esfuerzo = c.esfuerzo.or(anterior.esfuerzo);
            c.cwd = c.cwd.or(anterior.cwd);
            c.modo = c.modo.or(anterior.modo);
            c.worktree = c.worktree.or(anterior.worktree);
            c.copia = c.copia.or(anterior.copia);
            c.rama = c.rama.or(anterior.rama);
            c.sandbox = c.sandbox.or(anterior.sandbox);
            if anterior.techo_bypass == Some(false) {
                c.techo_bypass = Some(false);
            }
        }
        Ok(c)
    }

    pub async fn inicio_despertar(
        &self,
        base: &str,
        techo: ModoSeguridad,
    ) -> Result<InicioRol, String> {
        let mut nodo = self.clone();
        if nodo
            .inicio
            .chat
            .as_ref()
            .and_then(|v| v["id"].as_str())
            .is_some_and(|id| !id.trim().is_empty())
        {
            nodo.inicio.worktree = Some(false);
        }
        nodo.inicio_efectivo(base, techo).await
    }

    pub async fn inicio_efectivo(
        &self,
        base: &str,
        techo: ModoSeguridad,
    ) -> Result<InicioRol, String> {
        let c = self.configuracion()?;
        let base = base.to_owned();
        tokio::task::spawn_blocking(move || c.resolver(&base, techo))
            .await
            .map_err(|_| "No se pudo resolver la carpeta del rol")?
    }

    pub fn instrucciones_efimeras(&self) -> String {
        let rol: String = self
            .clave()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .take(80)
            .collect();
        format!("Eres el rol {} del flujo, en una ejecución efímera sin historial. Resuelve el encargo del turno y devuelve el resultado al flujo.", rol)
    }

    pub fn arranque_dag(&self, inicio: &InicioRol, proveedor: &str) -> Result<Value, String> {
        if inicio.sandbox == Some(true) && !(proveedor == "gemini" || proveedor.starts_with("acp:"))
        {
            return Err("El motor solicitado no admite el sandbox de este nodo".into());
        }
        let mut a = json!(inicio);
        let instrucciones = self.instrucciones_efimeras();
        if proveedor == "claude" {
            a["extra"] = json!(["--append-system-prompt", instrucciones]);
        } else {
            a["instrucciones"] = json!(instrucciones);
        }
        Ok(a)
    }
}
