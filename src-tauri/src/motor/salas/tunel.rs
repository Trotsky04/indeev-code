//! Túnel de una sala, publicado sólo cuando responde.

use super::{
    ahora_ms, apagar_recursos_red_sala, construir_js_web_sala, ip_es_privada_o_reservada,
    sri_sha384, EmisorEventos, MotorSalas, SalaHostViva,
};
use serde_json::json;
use std::{
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::sleep,
};

pub(super) struct Verificacion {
    pub fase: &'static str,

    _cancelar: tokio::sync::oneshot::Sender<()>,
    fin: Arc<u64>,
}

pub(super) fn notificar(app: Option<&EmisorEventos>, id: &str, fase: &'static str) {
    if let Some(app) = app {
        let _ = app.emit(
            "sala_host_evento",
            json!({
                "tipo": "verificando_enlace", "sala_id": id, "fase": fase
            }),
        );
    }
}

pub(super) fn iniciar(
    motor: &Arc<MotorSalas>,
    sala: &Arc<SalaHostViva>,
    fin: Arc<u64>,
    app: Option<EmisorEventos>,
    bin: PathBuf,
    puerto: u16,
) {
    let (tx, cancelada) = tokio::sync::oneshot::channel();
    *sala.verificacion.lock().unwrap() = Some(Verificacion {
        fase: "conexion",
        _cancelar: tx,
        fin: fin.clone(),
    });
    let debil = Arc::downgrade(motor);
    let sala = sala.clone();
    tokio::spawn(async move {
        let mostrar = |fase| {
            let mut guard = sala.verificacion.lock().unwrap();
            let Some(v) = guard.as_mut() else { return };
            if !Arc::ptr_eq(&v.fin, &fin) || v.fase == fase {
                return;
            }
            v.fase = fase;
            drop(guard);
            notificar(app.as_ref(), &sala.sala_id, fase);
        };
        let resultado = tokio::select! {
            biased;
            _ = cancelada => return,
            r = abrir(&bin, puerto, &sala.sala_id, mostrar) => r,
        };
        let Some(motor) = debil.upgrade() else { return };
        let _op = motor.operaciones.bloquear(&sala.sala_id).await;
        let publico = {
            let admision = sala.admision.lock().unwrap();
            if !sala
                .vencimiento
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &fin))
            {
                return;
            }
            let vigente =
                ahora_ms() < *fin && !admision.as_ref().is_some_and(|c| !*c.vigente.borrow());
            match resultado {
                Ok((url, child)) if vigente => {
                    *sala.tunel_child.lock().unwrap() = Some(child);
                    *sala.url_web_base.lock().unwrap() = format!("{url}/s/{}", sala.sala_id);
                    *sala.nivel_ssl.lock().unwrap() = "cloudflared+pq".into();
                    sala.verificacion.lock().unwrap().take();
                    sala.ultimo_uso_ms.store(ahora_ms(), Ordering::SeqCst);
                    sala.publico.store(true, Ordering::Release);
                    true
                }
                otro => {
                    drop(admision);
                    apagar_recursos_red_sala(&sala);
                    *sala.aviso_tunel.lock().unwrap() = Some(
                        otro.err()
                            .unwrap_or("Publicación cancelada o vencida.")
                            .into(),
                    );
                    false
                }
            }
        };
        if let Some(app) = app {
            let _ = app.emit(
                "sala_host_evento",
                json!({
                    "tipo": "publicacion_resuelta", "sala_id": sala.sala_id, "publico": publico
                }),
            );
        }
    });
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Fallo {
    Registro,
    Limite,
    Dns,
    Direccion,
    Transitorio,
    Https,
}

impl Fallo {
    fn aviso(self) -> &'static str {
        match self {
            Self::Registro => "Cloudflare no confirmó el túnel. Reintenta la publicación.",
            Self::Limite => "Cloudflare limitó las solicitudes. Reintenta más tarde.",
            Self::Dns | Self::Transitorio => "El enlace aún no está disponible.",
            Self::Direccion => {
                "El dominio no apunta a una dirección pública. Se canceló la publicación."
            }
            Self::Https => "El enlace HTTPS no devolvió la sala. Reintenta la publicación.",
        }
    }
}

async fn abrir(
    bin: &Path,
    puerto: u16,
    id: &str,
    fase: impl Fn(&'static str),
) -> Result<(String, Child), &'static str> {
    let integridad = sri_sha384(construir_js_web_sala(id).as_bytes());
    let marca = format!(r#"<script src="/s/{id}/app.js" integrity="{integridad}">"#);
    candidato(bin, puerto, id, &marca, fase)
        .await
        .map_err(Fallo::aviso)
}

async fn esperar<F, P>(
    mut probar: impl FnMut() -> F,
    mut pausa: impl FnMut(Duration) -> P,
) -> Result<(), Fallo>
where
    F: Future<Output = Result<(), Fallo>>,
    P: Future<Output = ()>,
{
    let mut segundos = 1;
    loop {
        match probar().await {
            Err(Fallo::Dns | Fallo::Transitorio) => {
                pausa(Duration::from_secs(segundos)).await;
                segundos = (segundos * 2).min(5);
            }
            resultado => return resultado,
        }
    }
}

fn dominio(url: &str) -> Option<&str> {
    let host = url.strip_prefix("https://")?;
    let slug = host.strip_suffix(".trycloudflare.com")?;
    (!slug.is_empty()
        && slug.len() <= 63
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    .then_some(host)
}

async fn candidato(
    bin: &Path,
    puerto: u16,
    id: &str,
    marca: &str,
    fase: impl Fn(&'static str),
) -> Result<(String, Child), Fallo> {
    fase("conexion");
    let mut child = Command::new(bin)
        .args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{puerto}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Fallo::Registro)?;
    let stderr = child.stderr.take().ok_or(Fallo::Registro)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut tx = Some(tx);
        let mut url = None;
        let mut registrado = false;
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.is_none() {
                continue;
            }
            if line.contains("429 Too Many Requests") || line.contains("status_code=\"429\"") {
                if let Some(t) = tx.take() {
                    let _ = t.send(Err(Fallo::Limite));
                }
                continue;
            }
            if let Some(cand) = line
                .split(|c: char| c.is_whitespace() || c == '"' || c == '|')
                .find(|s| dominio(s).is_some())
            {
                url = Some(cand.to_owned());
            }
            registrado |= line.contains("Registered tunnel connection");
            if registrado {
                if let Some(u) = url.take() {
                    if let Some(t) = tx.take() {
                        let _ = t.send(Ok(u));
                    }
                }
            }
        }
    });

    let url = rx.await.map_err(|_| Fallo::Registro)??;
    let host = dominio(&url).ok_or(Fallo::Registro)?;
    fase("dns");
    tokio::select! {
        _ = child.wait() => return Err(Fallo::Registro),
        resultado = esperar(|| comprobar(host, id, marca, &fase), sleep) => resultado?,
    }
    if child.try_wait().ok() != Some(None) {
        return Err(Fallo::Registro);
    }
    Ok((url, child))
}

async fn comprobar(
    host: &str,
    id: &str,
    marca: &str,
    fase: &impl Fn(&'static str),
) -> Result<(), Fallo> {
    let addrs: Vec<_> = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|_| {
            fase("dns");
            Fallo::Dns
        })?
        .collect();
    let ip = addrs.first().ok_or(Fallo::Dns)?.ip();
    if addrs.iter().any(|a| ip_es_privada_o_reservada(a.ip())) {
        return Err(Fallo::Direccion);
    }
    fase("https");
    let direccion = if ip.is_ipv6() {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };

    let out = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "-s",
            "--noproxy",
            "*",
            "--proto",
            "=https",
            "--max-time",
            "15",
            "--max-filesize",
            "131072",
            "--resolve",
            &format!("{host}:443:{direccion}"),
            "-w",
            "\n%{response_code}",
            "--",
            &format!("https://{host}/s/{id}"),
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| Fallo::Https)?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(7 | 18 | 28 | 52 | 55 | 56) => Fallo::Transitorio,
            _ => Fallo::Https,
        });
    }
    validar_respuesta(&out.stdout, marca)
}

fn validar_respuesta(bytes: &[u8], marca: &str) -> Result<(), Fallo> {
    match std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.rsplit_once('\n'))
    {
        Some((html, "200")) if html.contains(marca) => Ok(()),
        Some((_, "429")) => Err(Fallo::Limite),
        Some((_, code)) if code == "408" || (code.len() == 3 && code.starts_with('5')) => {
            Err(Fallo::Transitorio)
        }
        _ => Err(Fallo::Https),
    }
}
