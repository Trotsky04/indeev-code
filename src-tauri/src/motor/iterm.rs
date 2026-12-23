//! Apertura en la terminal preferida del sistema.

use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const SCRIPT_ITERM: &str = r#"
function run(argv) {
  var cmd = argv[0];
  var it = Application('com.googlecode.iterm2');
  function enPrompt(s, segs) {
    for (var i = 0; i < segs / 0.15; i++) {
      try { if (s.isAtShellPrompt()) return true; } catch (e) { delay(1.2); return true; }
      delay(0.15);
    }
    return false;
  }
  function nueva() {
    var w = null;
    try { w = it.currentWindow(); w.id(); } catch (e) { w = null; }
    if (!w) { try { w = it.windows.length > 0 ? it.windows[0] : null; } catch (e) { w = null; } }
    if (w) return w.createTabWithDefaultProfile().currentSession();
    return it.createWindowWithDefaultProfile().currentSession();
  }
  var corria = it.running();
  it.activate();
  var s = null;
  if (!corria) {
    for (var i = 0; i < 40; i++) { try { if (it.windows.length > 0) break; } catch (e) {} delay(0.15); }
    delay(1.5);
    try {
      if (it.windows.length === 1 && it.windows[0].tabs.length === 1) {
        var s0 = it.windows[0].currentSession();
        if (enPrompt(s0, 3)) s = s0;
      }
    } catch (e) {}
  }
  for (var n = 0; !s && n < 2; n++) { var c = nueva(); if (enPrompt(c, 8)) s = c; }
  if (!s) throw new Error('iTerm2 no llegó al prompt en la pestaña nueva');
  s.write({ text: cmd });
  return 'ok';
}
"#;

const SCRIPT_TERMINAL_MAC: &str = r#"
function run(argv) {
  var cmd = argv[0];
  var term = Application('com.apple.Terminal');
  term.activate();
  term.doScript(cmd);
  return 'ok';
}
"#;

struct DefTerminal {
    id: &'static str,
    nombre: &'static str,
    rutas: &'static [&'static str],
}

const CATALOGO: &[DefTerminal] = &[
    DefTerminal {
        id: "terminal",
        nombre: "Terminal (macOS)",
        rutas: &["/System/Applications/Utilities/Terminal.app", "/Applications/Utilities/Terminal.app"],
    },
    DefTerminal {
        id: "iterm",
        nombre: "iTerm2",
        rutas: &["/Applications/iTerm.app", "~/Applications/iTerm.app"],
    },
    DefTerminal {
        id: "ghostty",
        nombre: "Ghostty",
        rutas: &["/Applications/Ghostty.app", "~/Applications/Ghostty.app"],
    },
    DefTerminal {
        id: "warp",
        nombre: "Warp",
        rutas: &["/Applications/Warp.app", "~/Applications/Warp.app"],
    },
    DefTerminal {
        id: "kitty",
        nombre: "Kitty",
        rutas: &["/Applications/kitty.app", "~/Applications/kitty.app"],
    },
    DefTerminal {
        id: "wezterm",
        nombre: "WezTerm",
        rutas: &["/Applications/WezTerm.app", "~/Applications/WezTerm.app"],
    },
    DefTerminal {
        id: "alacritty",
        nombre: "Alacritty",
        rutas: &["/Applications/Alacritty.app", "~/Applications/Alacritty.app"],
    },
    DefTerminal {
        id: "cmux",
        nombre: "cmux",
        rutas: &["/Applications/cmux.app", "~/Applications/cmux.app"],
    },
    DefTerminal {
        id: "hyper",
        nombre: "Hyper",
        rutas: &["/Applications/Hyper.app", "~/Applications/Hyper.app"],
    },
    DefTerminal {
        id: "tabby",
        nombre: "Tabby",
        rutas: &["/Applications/Tabby.app", "~/Applications/Tabby.app"],
    },
    DefTerminal {
        id: "rio",
        nombre: "Rio",
        rutas: &["/Applications/rio.app", "~/Applications/rio.app"],
    },
];

fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn resolver_ruta_app(def: &DefTerminal) -> Option<PathBuf> {
    let h = crate::motor::sistema::home();
    for r in def.rutas {
        let p = if let Some(rest) = r.strip_prefix("~/") {
            h.join(rest)
        } else {
            PathBuf::from(r)
        };
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn terminales_instaladas() -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    for d in CATALOGO {
        if let Some(p) = resolver_ruta_app(d) {
            out.push((d.id.to_owned(), d.nombre.to_owned(), p));
        }
    }
    out
}

pub fn detectar() -> Value {
    let inst = terminales_instaladas();
    let guardada = crate::motor::sistema::cargar_datos()
        .otros
        .get("terminalPreferida")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .unwrap_or_default();

    let predeterminada = if !guardada.is_empty() && inst.iter().any(|(id, _, _)| id == &guardada) {
        guardada
    } else {
        inst.iter()
            .find(|(id, _, _)| id != "terminal")
            .or_else(|| inst.first())
            .map(|(id, _, _)| id.clone())
            .unwrap_or_else(|| "terminal".into())
    };

    let lista: Vec<Value> = inst
        .into_iter()
        .map(|(id, nombre, ruta)| {
            json!({
                "id": id,
                "nombre": nombre,
                "ruta": ruta.to_string_lossy(),
            })
        })
        .collect();

    json!({
        "instaladas": lista,
        "predeterminada": predeterminada,
    })
}

pub fn instalado() -> bool {
    !terminales_instaladas().is_empty()
}

fn construir_comando_shell(cwd: &str, prog: &str, args: &[String]) -> String {
    let mut cmd = format!("cd -- {} && clear", shq(cwd));
    if !prog.trim().is_empty() {
        cmd.push_str(&format!(" && {}", shq(prog)));
        for a in args {
            cmd.push(' ');
            cmd.push_str(&shq(a));
        }
    }
    cmd
}

fn abrir_mediante_script_command(app_ruta: &Path, nom_term: &str, cmd: &str) -> Result<(), String> {
    let dir = crate::motor::sistema::home().join(".indeev-code/tmp-term");
    let _ = fs::create_dir_all(&dir);

    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                if SystemTime::now().duration_since(m).map(|d| d.as_secs() > 600).unwrap_or(false) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let script = dir.join(format!("lanzar-{}-{ts}.command", std::process::id()));
    let cuerpo = format!(
        "#!/bin/zsh -l\nrm -f -- {}\n{cmd}\nexec /bin/zsh -l\n",
        shq(&script.to_string_lossy())
    );
    fs::write(&script, cuerpo).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&script, fs::Permissions::from_mode(0o700));
    let st = Command::new("/usr/bin/open")
        .args(["-a", &app_ruta.to_string_lossy(), &script.to_string_lossy()])
        .status()
        .map_err(|e| format!("No se pudo lanzar {nom_term}: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("No se pudo abrir el comando en {nom_term}."))
    }
}

pub fn abrir_en(terminal_id: Option<&str>, cwd: &str, prog: &str, args: &[String]) -> Result<String, String> {
    let inst = terminales_instaladas();
    if inst.is_empty() {
        return Err("No se detectó ninguna aplicación de terminal instalada en macOS.".into());
    }
    let preferida = terminal_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            crate::motor::sistema::cargar_datos()
                .otros
                .get("terminalPreferida")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_default();

    let (id_elegida, nom_elegida, ruta_app) = inst
        .iter()
        .find(|(id, _, _)| id == &preferida)
        .or_else(|| inst.iter().find(|(id, _, _)| id != "terminal"))
        .or_else(|| inst.first())
        .cloned()
        .unwrap();

    let cmd = construir_comando_shell(cwd, prog, args);

    let res = match id_elegida.as_str() {
        "iterm" => {
            let o = Command::new("/usr/bin/osascript")
                .args(["-l", "JavaScript", "-e", SCRIPT_ITERM, &cmd])
                .output()
                .map_err(|e| e.to_string())?;
            if o.status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&o.stderr);
                Err(if err.contains("-1743") || err.contains("Not authorized") {
                    "macOS requiere permiso de Automatización para controlar iTerm2 (Ajustes del Sistema › Privacidad y seguridad › Automatización).".into()
                } else {
                    format!("No se pudo abrir en iTerm2: {}", err.trim())
                })
            }
        }
        "terminal" => {
            let o = Command::new("/usr/bin/osascript")
                .args(["-l", "JavaScript", "-e", SCRIPT_TERMINAL_MAC, &cmd])
                .output()
                .map_err(|e| e.to_string())?;
            if o.status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&o.stderr);
                Err(if err.contains("-1743") || err.contains("Not authorized") {
                    "macOS requiere permiso de Automatización para controlar Terminal (Ajustes del Sistema › Privacidad y seguridad › Automatización).".into()
                } else {
                    format!("No se pudo abrir en Terminal: {}", err.trim())
                })
            }
        }
        "kitty" => {
            let shell_cmd = format!("{cmd}; exec /bin/zsh -l");
            Command::new("/usr/bin/open")
                .args([
                    "-na",
                    &ruta_app.to_string_lossy(),
                    "--args",
                    "--directory",
                    cwd,
                    "/bin/zsh",
                    "-lic",
                    &shell_cmd,
                ])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| if s.success() { Ok(()) } else { Err("Kitty no pudo abrir la sesión.".into()) })
        }
        "alacritty" => {
            let shell_cmd = format!("{cmd}; exec /bin/zsh -l");
            Command::new("/usr/bin/open")
                .args([
                    "-na",
                    &ruta_app.to_string_lossy(),
                    "--args",
                    "--working-directory",
                    cwd,
                    "-e",
                    "/bin/zsh",
                    "-lic",
                    &shell_cmd,
                ])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| if s.success() { Ok(()) } else { Err("Alacritty no pudo abrir la sesión.".into()) })
        }
        "wezterm" => {
            let shell_cmd = format!("{cmd}; exec /bin/zsh -l");
            Command::new("/usr/bin/open")
                .args([
                    "-na",
                    &ruta_app.to_string_lossy(),
                    "--args",
                    "start",
                    "--cwd",
                    cwd,
                    "--",
                    "/bin/zsh",
                    "-lic",
                    &shell_cmd,
                ])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| if s.success() { Ok(()) } else { Err("WezTerm no pudo abrir la sesión.".into()) })
        }
        "ghostty" => {
            if prog.trim().is_empty() {
                Command::new("/usr/bin/open")
                    .args(["-a", &ruta_app.to_string_lossy(), cwd])
                    .status()
                    .map_err(|e| e.to_string())
                    .and_then(|s| if s.success() { Ok(()) } else { Err("Ghostty no pudo abrir la carpeta.".into()) })
            } else {
                let shell_cmd = format!("{cmd}; exec /bin/zsh -l");
                let wd_arg = format!("--working-directory={cwd}");
                Command::new("/usr/bin/open")
                    .args([
                        "-na",
                        &ruta_app.to_string_lossy(),
                        "--args",
                        &wd_arg,
                        "-e",
                        "/bin/zsh",
                        "-lic",
                        &shell_cmd,
                    ])
                    .status()
                    .map_err(|e| e.to_string())
                    .and_then(|s| if s.success() { Ok(()) } else { abrir_mediante_script_command(&ruta_app, &nom_elegida, &cmd) })
            }
        }
        _ => {
            if prog.trim().is_empty() {
                Command::new("/usr/bin/open")
                    .args(["-a", &ruta_app.to_string_lossy(), cwd])
                    .status()
                    .map_err(|e| e.to_string())
                    .and_then(|s| if s.success() { Ok(()) } else { Err(format!("{nom_elegida} no pudo abrir la carpeta.")) })
            } else {
                abrir_mediante_script_command(&ruta_app, &nom_elegida, &cmd)
            }
        }
    };

    res.map(|_| nom_elegida)
}

pub fn abrir(cwd: &str, prog: &str, args: &[String]) -> Result<(), String> {
    abrir_en(None, cwd, prog, args).map(|_| ())
}
