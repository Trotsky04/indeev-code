//! Salida HTTPS controlada para los agentes de una sala.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

const MAX_CONEXIONES: usize = 16;
const MAX_CABECERA: usize = 8192;
const PLAZO_INICIO: Duration = Duration::from_secs(5);
const PLAZO_TUNEL: Duration = Duration::from_secs(900);
const MAX_CLIENT_HELLO: usize = 65536;

#[derive(Clone, Copy)]
pub(super) enum Proveedor {
    Claude,
}

impl Proveedor {
    fn dominios(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["api.anthropic.com"],
        }
    }
}

pub(super) async fn abrir(
    proveedor: Proveedor,
    publicado: watch::Sender<u16>,
) -> io::Result<JoinHandle<()>> {
    abrir_con_reservas(proveedor, publicado, reservar_otras_interfaces).await
}

async fn abrir_con_reservas(
    proveedor: Proveedor,
    publicado: watch::Sender<u16>,
    mut reservar: impl FnMut(u16, &mut HashMap<Ipv4Addr, TcpSocket>) -> io::Result<()> + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let comodin = TcpSocket::new_v4()?;
    comodin.bind((Ipv4Addr::UNSPECIFIED, 0).into())?;
    let puerto = comodin.local_addr()?.port();
    let escucha = TcpSocket::new_v4()?;
    escucha.set_reuseaddr(true)?;
    escucha.bind((Ipv4Addr::LOCALHOST, puerto).into())?;
    let escucha = escucha.listen(128)?;
    let mut reservas = HashMap::new();
    reservar(puerto, &mut reservas)?;
    publicado.send_replace(puerto);
    let tarea = tokio::spawn(async move {
        let _comodin = comodin;
        let mut conexiones = JoinSet::new();
        let mut revisar_red = tokio::time::interval(Duration::from_secs(1));
        let mut revocado = false;
        loop {
            tokio::select! {
                _ = revisar_red.tick(), if !revocado => {
                    if reservar(puerto, &mut reservas).is_err() {
                        revocado = true;
                        publicado.send_replace(0);
                        conexiones.abort_all();
                    }
                }
                _ = conexiones.join_next(), if !conexiones.is_empty() => {}
                conexion = escucha.accept() => {
                    let Ok((cliente, _)) = conexion else { break };
                    if !revocado && conexiones.len() < MAX_CONEXIONES {
                        conexiones.spawn(atender(cliente, proveedor, conectar));
                    }
                }
            }
        }
        publicado.send_replace(0);
    });
    Ok(tarea)
}

fn reservar_otras_interfaces(
    puerto: u16,
    reservas: &mut HashMap<Ipv4Addr, TcpSocket>,
) -> io::Result<()> {
    let direcciones = crate::motor::ffi_daemon::direcciones_ipv4_locales()?;
    reservas.retain(|ip, _| direcciones.contains(ip));
    for ip in direcciones {
        if ip == Ipv4Addr::LOCALHOST || ip.is_unspecified() {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entrada) = reservas.entry(ip) {
            let socket = TcpSocket::new_v4()?;
            socket.set_reuseaddr(true)?;
            socket.bind((ip, puerto).into())?;
            entrada.insert(socket);
        }
    }
    Ok(())
}

async fn conectar(host: &'static str) -> io::Result<TcpStream> {
    for addr in tokio::net::lookup_host((host, 443)).await? {
        if !crate::motor::cripto_pq::ip_es_privada_o_reservada(addr.ip()) {
            if let Ok(s) = TcpStream::connect(addr).await {
                return Ok(s);
            }
        }
    }
    Err(io::ErrorKind::ConnectionRefused.into())
}

async fn atender<F, C>(cliente: TcpStream, proveedor: Proveedor, conectar: C) -> io::Result<()>
where
    F: Future<Output = io::Result<TcpStream>>,
    C: FnOnce(&'static str) -> F,
{
    let mut cliente = BufReader::new(cliente);
    let limite = tokio::time::Instant::now() + PLAZO_INICIO;
    let mut cabecera = Vec::new();
    let completa = tokio::time::timeout_at(limite, async {
        while cabecera.len() < MAX_CABECERA {
            cabecera.push(cliente.read_u8().await?);
            if cabecera.ends_with(b"\r\n\r\n") {
                return Ok::<_, io::Error>(true);
            }
        }
        Ok(false)
    })
    .await??;
    let host = completa.then(|| autorizar(&cabecera, proveedor)).flatten();
    let Some(host) = host else {
        return tokio::time::timeout_at(
            limite,
            cliente.write_all(
                b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            ),
        )
        .await?;
    };
    let Ok(Ok(mut destino)) = tokio::time::timeout_at(limite, conectar(host)).await else {
        return tokio::time::timeout(
            PLAZO_INICIO,
            cliente.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            ),
        )
        .await?;
    };
    tokio::time::timeout_at(
        limite,
        cliente.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n"),
    )
    .await??;

    let saludo = tokio::time::timeout(PLAZO_INICIO, saludo_tls(&mut cliente, host)).await??;
    tokio::time::timeout(PLAZO_INICIO, destino.write_all(&saludo)).await??;
    tokio::time::timeout(
        PLAZO_TUNEL,
        tokio::io::copy_bidirectional(&mut cliente, &mut destino),
    )
    .await??;
    Ok(())
}

fn autorizar(bytes: &[u8], proveedor: Proveedor) -> Option<&'static str> {
    let mut lineas = std::str::from_utf8(bytes)
        .ok()?
        .strip_suffix("\r\n\r\n")?
        .split("\r\n");
    let mut peticion = lineas.next()?.split(' ');
    if peticion.next()? != "CONNECT" {
        return None;
    }
    let autoridad = peticion.next()?;
    if !matches!(peticion.next()?, "HTTP/1.1" | "HTTP/1.0") || peticion.next().is_some() {
        return None;
    }
    let host = autoridad.strip_suffix(":443")?;
    let host = proveedor
        .dominios()
        .iter()
        .copied()
        .find(|h| h.eq_ignore_ascii_case(host))?;
    let mut vio_host = false;
    for linea in lineas {
        let (nombre, valor) = linea.split_once(':')?;
        if nombre.is_empty()
            || !nombre
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !valor
                .bytes()
                .all(|b| b == b'\t' || (b' '..=b'~').contains(&b))
            || nombre.eq_ignore_ascii_case("transfer-encoding")
            || nombre.eq_ignore_ascii_case("content-length")
        {
            return None;
        }
        if nombre.eq_ignore_ascii_case("host") {
            if vio_host || !valor.trim().eq_ignore_ascii_case(autoridad) {
                return None;
            }
            vio_host = true;
        }
    }
    Some(host)
}

async fn saludo_tls(cliente: &mut BufReader<TcpStream>, host: &str) -> io::Result<Vec<u8>> {
    let invalido = || io::Error::new(io::ErrorKind::InvalidData, "ClientHello de sala inválido");
    let mut crudo = Vec::new();
    let mut mensaje = Vec::new();
    while crudo.len() < MAX_CLIENT_HELLO {
        let mut cabecera = [0u8; 5];
        cliente.read_exact(&mut cabecera).await?;
        let largo = usize::from(u16::from_be_bytes([cabecera[3], cabecera[4]]));
        if cabecera[0] != 22
            || cabecera[1] != 3
            || largo == 0
            || largo > 16384
            || crudo.len() + cabecera.len() + largo > MAX_CLIENT_HELLO
        {
            break;
        }
        crudo.extend_from_slice(&cabecera);
        let inicio = crudo.len();
        crudo.resize(inicio + largo, 0);
        cliente.read_exact(&mut crudo[inicio..]).await?;
        mensaje.extend_from_slice(&crudo[inicio..]);
        if mensaje.len() >= 4 {
            let fin = 4
                + usize::from(mensaje[1]) * 65536
                + usize::from(mensaje[2]) * 256
                + usize::from(mensaje[3]);
            if mensaje[0] != 1 || fin > MAX_CLIENT_HELLO {
                break;
            }
            if mensaje.len() >= fin {
                return nombre_tls(&mensaje[4..fin])
                    .filter(|nombre| nombre.eq_ignore_ascii_case(host.as_bytes()))
                    .map(|_| crudo)
                    .ok_or_else(invalido);
            }
        }
    }
    Err(invalido())
}

fn tomar<'a>(entrada: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (valor, resto) = entrada.split_at_checked(n)?;
    *entrada = resto;
    Some(valor)
}

fn vector_tls<'a>(entrada: &mut &'a [u8], prefijo: usize) -> Option<&'a [u8]> {
    let largo = tomar(entrada, prefijo)?
        .iter()
        .fold(0usize, |n, b| n * 256 + usize::from(*b));
    tomar(entrada, largo)
}

fn nombre_tls(mut saludo: &[u8]) -> Option<&[u8]> {
    tomar(&mut saludo, 34)?;
    vector_tls(&mut saludo, 1)?;
    vector_tls(&mut saludo, 2)?;
    vector_tls(&mut saludo, 1)?;
    let mut extensiones = vector_tls(&mut saludo, 2)?;
    let mut nombre = None;
    while !extensiones.is_empty() {
        let tipo = tomar(&mut extensiones, 2)?;
        let mut dato = vector_tls(&mut extensiones, 2)?;
        if tipo == [0, 0] {
            let mut nombres = vector_tls(&mut dato, 2)?;
            if nombre.is_some() || !dato.is_empty() || tomar(&mut nombres, 1)? != [0] {
                return None;
            }
            nombre = Some(vector_tls(&mut nombres, 2)?);
            if !nombres.is_empty() {
                return None;
            }
        }
    }
    nombre.filter(|_| saludo.is_empty())
}
