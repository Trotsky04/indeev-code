//! Ejecución de un solo disparo de un agente para los nodos de un flujo.

#![forbid(unsafe_code)]

use super::dag_tokio::{EjecutorAgentico, FuturoAgentico, PeticionAgentica};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Default)]
pub struct EjecutorAgenticoCli {
    pub binarios: HashMap<String, PathBuf>,
}

pub fn modo_efectivo_nodo(pedido: &str, sin_bypass: bool, modo_plan: bool) -> &'static str {
    if modo_plan {
        return "plan";
    }
    match pedido {
        "bypassPermissions" if !sin_bypass => "bypassPermissions",
        "bypassPermissions" | "acceptEdits" | "auto" => "acceptEdits",
        "plan" => "plan",
        _ => "default",
    }
}

pub fn argumentos_cli(proveedor: &str, prompt: &str, modelo: Option<&str>, modo: &str) -> Result<(Vec<String>, bool), String> {
    let mut a: Vec<String> = Vec::new();
    match proveedor {
        "claude" => {
            a.extend(["-p".into(), "--output-format".into(), "json".into(), "--permission-mode".into(), modo.into()]);
            if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
                a.extend(["--model".into(), m.into()]);
            }
            Ok((a, true))
        }
        "codex" => {
            let sandbox = match modo {
                "plan" | "default" => "read-only",
                "bypassPermissions" => "danger-full-access",
                _ => "workspace-write",
            };
            a.extend(["exec".into(), "--skip-git-repo-check".into(), "--sandbox".into(), sandbox.into()]);
            if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
                a.extend(["--model".into(), m.into()]);
            }
            a.push(prompt.into());
            Ok((a, false))
        }
        "gemini" => {
            if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
                a.extend(["-m".into(), m.into()]);
            }
            if modo == "bypassPermissions" {
                a.push("--yolo".into());
            }
            a.extend(["-p".into(), prompt.into()]);
            Ok((a, false))
        }

        "antigravity" => {
            a.extend(["-p".into(), prompt.into(), "--output-format".into(), "json".into()]);
            match modo {
                "bypassPermissions" => a.push("--dangerously-skip-permissions".into()),
                "acceptEdits" => a.extend(["--mode".into(), "accept-edits".into()]),
                _ => a.extend(["--mode".into(), "plan".into()]),
            }
            if let Some(m) = modelo.filter(|m| !m.is_empty() && *m != "auto") {
                a.extend(["--model".into(), m.into()]);
            }
            Ok((a, false))
        }
        otro => Err(format!("El nodo agéntico «{otro}» no puede ejecutarse sin ventana (sólo claude, codex o gemini)")),
    }
}

fn texto_de_salida(proveedor: &str, stdout: &str) -> Value {
    if proveedor == "claude" {
        if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
            let texto = v.get("result").and_then(Value::as_str).unwrap_or_default().to_owned();
            return json!({ "texto": texto, "proveedor": proveedor, "esError": v.get("is_error").and_then(Value::as_bool).unwrap_or(false) });
        }
    }
    if proveedor == "antigravity" {
        if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
            let texto = v.get("response").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
            let ok = v.get("status").and_then(Value::as_str) == Some("SUCCESS");
            return json!({ "texto": texto, "proveedor": "gemini", "harness": "antigravity", "esError": !ok });
        }
    }
    json!({ "texto": stdout.trim(), "proveedor": proveedor })
}

impl EjecutorAgentico for EjecutorAgenticoCli {
    fn ejecutar<'a>(&'a self, p: PeticionAgentica) -> FuturoAgentico<'a> {
        Box::pin(async move {
            let mut proveedor = p.nodo.proveedor.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| p.nodo.tipo.clone());

            if proveedor == "gemini" && !self.binarios.contains_key("gemini") {
                if self.binarios.contains_key("antigravity") || super::sistema::ruta_bin("agy").is_some() {
                    proveedor = "antigravity".into();
                }
            }
            let inicio = p.nodo.inicio_efectivo("", p.modo).await?;
            if inicio.sandbox == Some(true) {
                return Err("Este ejecutor CLI no admite el sandbox solicitado por el rol".into());
            }
            let modo = modo_efectivo_nodo(&inicio.modo, p.modo.sin_bypass, p.modo.modo_plan);
            let texto = if p.origen == "pasante" || p.origen == "consulta" && p.corrida_id.is_none() {
                p.nodo.prompt.as_deref().filter(|t| !t.is_empty())
                    .map(|t| format!("{t}\n\n{}", p.prompt)).unwrap_or(p.prompt)
            } else { p.prompt };
            let (mut args, por_stdin) = argumentos_cli(&proveedor, &texto, inicio.modelo.as_deref(), modo)?;
            if proveedor == "claude" {
                args.extend(["--append-system-prompt".into(), p.nodo.instrucciones_efimeras()]);
            }
            if let Some(e) = inicio.esfuerzo.as_deref().filter(|e| matches!(*e, "low"|"medium"|"high"|"xhigh"|"max"|"auto"|"minimal")) {
                if proveedor == "claude" && e != "minimal" {
                    args.extend(["--effort".into(), e.to_owned()]);
                } else if proveedor == "codex" && !matches!(e, "auto"|"max") {
                    let i = args.len()-1;
                    args.splice(i..i, ["-c".into(), format!("model_reasoning_effort={e:?}")]);
                }
            }
            let bin = self
                .binarios
                .get(&proveedor)
                .cloned()
                .or_else(|| super::sistema::ruta_bin(if proveedor == "antigravity" { "agy" } else { &proveedor }))
                .ok_or_else(|| format!("No se encontró el CLI «{proveedor}» en el PATH"))?;
            let mut cmd = tokio::process::Command::new(bin);
            cmd.args(&args)
                .env_clear()
                .envs(super::sistema::entorno())
                .stdin(if por_stdin { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .process_group(0);
            if !inicio.cwd.is_empty() {
                cmd.current_dir(&inicio.cwd);
            }
            let mut hijo = cmd.spawn().map_err(|e| format!("No se pudo lanzar {proveedor}: {e}"))?;
            if por_stdin {
                if let Some(mut si) = hijo.stdin.take() {
                    si.write_all(texto.as_bytes()).await.map_err(|e| e.to_string())?;
                }
            }
            let mut out = String::new();
            let mut err = String::new();
            if let Some(mut so) = hijo.stdout.take() {
                so.read_to_string(&mut out).await.map_err(|e| e.to_string())?;
            }
            if let Some(mut se) = hijo.stderr.take() {
                let _ = se.read_to_string(&mut err).await;
            }
            let estado = hijo.wait().await.map_err(|e| e.to_string())?;
            if !estado.success() {
                let det: String = err.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
                return Err(format!("{proveedor} terminó con {estado}: {det}"));
            }
            Ok(texto_de_salida(&proveedor, &out))
        })
    }
}
