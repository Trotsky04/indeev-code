//! Bóveda local: llave maestra con Argon2id y AES-256-GCM, Touch ID, dispositivos y recuperación.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use fips203::ml_kem_768;
use fips203::traits::{Decaps, Encaps, KeyGen, SerDes};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

use super::cripto_pq::{b64url_decode, b64url_encode, csprng_bytes, hkdf_sha256_32};
use super::flujos_v2::{ct_eq, hmac_sha256_bytes};
use super::sistema;

const SERVICIO_KEYCHAIN_SILENCIOSO: &str = "com.indeev.code.auth.silencioso.v1";
const SERVICIO_KEYCHAIN_HW90D: &str = "com.indeev.code.auth.hw90d.v1";
const DURACION_90_DIAS_SEGS: u64 = 90 * 24 * 3600;
const TOLERANCIA_RETROCESO_RELOJ_SEGS: u64 = 300;
const VENTANA_STEPUP_SEGS: u64 = 60;

#[cfg(not(test))]
const ARGON2_M_COST_KIB: u32 = 65_536;
#[cfg(test)]
const ARGON2_M_COST_KIB: u32 = 8_192;
const ARGON2_T_COST: u32 = 3;
const ARGON2_P_COST: u32 = 4;

const ALFABETO_KIT_B32: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub const MOTIVO_INTEGRIDAD_CORRUPTA: &str = "integridad_boveda_corrupta";

pub const ALGORITMO_REPOSO: &str = "AES-256-GCM (DEK 256-bit)";
const SAL_DEK_REPOSO: &[u8] = b"indeev-dek-reposo-v1";
const INFO_DEK_CONVERSACIONES: &[u8] = b"indeev.dek.conversaciones.v1";
const INFO_DEK_VISTA_RAPIDA: &[u8] = b"indeev.dek.vista_rapida.v1";
const INFO_DEK_DIARIOS: &[u8] = b"indeev.dek.diarios.v1";
const INFO_DEK_COLAS_MENSAJES: &[u8] = b"indeev.dek.colas_mensajes.v1";

pub const ARCHIVOS_REPOSO_JSON: [&str; 3] = ["conversaciones.json", "vista_rapida.json", "colas_mensajes.json"];

pub const MARCA_SOBRE_JSON: &str = "__indeev_enc_v1";

pub const MARCA_LINEA_DIARIO: &str = "__enc_v1";

fn ahora_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct DekProtegida {
    bytes: Box<[u8; 32]>,
    mlocked: bool,
}

impl DekProtegida {
    fn nueva(raw: [u8; 32]) -> Self {
        let mut bytes = Box::new(raw);
        let mlocked = bloquear_pagina_ram(bytes.as_mut_ptr(), 32);
        Self { bytes, mlocked }
    }

    fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }
}

impl Drop for DekProtegida {
    fn drop(&mut self) {
        self.bytes.zeroize();
        if self.mlocked {
            desbloquear_pagina_ram(self.bytes.as_mut_ptr(), 32);
        }
    }
}

#[cfg(unix)]
fn bloquear_pagina_ram(ptr: *mut u8, len: usize) -> bool {
    // SAFETY: `ptr` apunta a un `[u8; 32]` válido en el heap propiedad exclusiva de `DekProtegida`.
    unsafe { libc::mlock(ptr as *const libc::c_void, len) == 0 }
}

#[cfg(not(unix))]
fn bloquear_pagina_ram(_ptr: *mut u8, _len: usize) -> bool {
    false
}

#[cfg(unix)]
fn desbloquear_pagina_ram(ptr: *mut u8, len: usize) {
    // SAFETY: `ptr` fue previamente pasado a `mlock` con la misma longitud `len`.
    unsafe {
        let _ = libc::munlock(ptr as *const libc::c_void, len);
    }
}

#[cfg(not(unix))]
fn desbloquear_pagina_ram(_ptr: *mut u8, _len: usize) {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacidadBiometrica {
    pub touch_id_disponible: bool,
    pub autenticacion_dispositivo_disponible: bool,
    pub detalle: String,
}

#[cfg(target_os = "macos")]
mod mac_bio {
    use super::CapacidadBiometrica;
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2_foundation::NSString;
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    const LA_POLICY_BIOMETRICS: isize = 1;
    const LA_POLICY_DEVICE_OWNER: isize = 2;

    pub fn detectar_capacidad() -> CapacidadBiometrica {
        objc2::rc::autoreleasepool(|_| unsafe {
            let Some(cls) = AnyClass::get(c"LAContext") else {
                return CapacidadBiometrica {
                    touch_id_disponible: false,
                    autenticacion_dispositivo_disponible: false,
                    detalle: "LocalAuthentication no disponible".into(),
                };
            };
            let ctx: *mut AnyObject = msg_send![cls, new];
            if ctx.is_null() {
                return CapacidadBiometrica {
                    touch_id_disponible: false,
                    autenticacion_dispositivo_disponible: false,
                    detalle: "No se pudo instanciar LAContext".into(),
                };
            }
            let mut err_bio: *mut AnyObject = std::ptr::null_mut();
            let bio_ok: Bool = msg_send![
                ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: &mut err_bio
            ];
            let mut err_dev: *mut AnyObject = std::ptr::null_mut();
            let dev_ok: Bool = msg_send![
                ctx,
                canEvaluatePolicy: LA_POLICY_DEVICE_OWNER,
                error: &mut err_dev
            ];
            let detalle = if bio_ok.as_bool() {
                "Touch ID activo y listo".to_owned()
            } else if !err_bio.is_null() {
                let desc: *const NSString = msg_send![err_bio, localizedDescription];
                if !desc.is_null() {
                    (*desc).to_string()
                } else {
                    "Touch ID no configurado en este Mac".to_owned()
                }
            } else {
                "Touch ID no disponible".to_owned()
            };
            let _: () = msg_send![ctx, invalidate];
            let _: () = msg_send![ctx, release];
            CapacidadBiometrica {
                touch_id_disponible: bio_ok.as_bool(),
                autenticacion_dispositivo_disponible: dev_ok.as_bool(),
                detalle,
            }
        })
    }

    pub fn autenticar_usuario_macos(motivo: &str, permitir_fallback_sistema: bool) -> Result<(), String> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let Some(cls) = AnyClass::get(c"LAContext") else {
                return Err("Touch ID no disponible en este sistema".into());
            };
            let ctx: *mut AnyObject = msg_send![cls, new];
            if ctx.is_null() {
                return Err("No se pudo inicializar el motor biométrico de macOS".into());
            }

            let mut err_check: *mut AnyObject = std::ptr::null_mut();
            let bio_ok: Bool = msg_send![
                ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: &mut err_check
            ];
            let policy = if bio_ok.as_bool() {
                LA_POLICY_BIOMETRICS
            } else if permitir_fallback_sistema {
                let mut err_dev: *mut AnyObject = std::ptr::null_mut();
                let dev_ok: Bool = msg_send![
                    ctx,
                    canEvaluatePolicy: LA_POLICY_DEVICE_OWNER,
                    error: &mut err_dev
                ];
                if !dev_ok.as_bool() {
                    let _: () = msg_send![ctx, invalidate];
                    let _: () = msg_send![ctx, release];
                    return Err("Touch ID no está disponible o la tapa del Mac está cerrada. Usa tu contraseña maestra.".into());
                }
                LA_POLICY_DEVICE_OWNER
            } else {
                let _: () = msg_send![ctx, invalidate];
                let _: () = msg_send![ctx, release];
                return Err("Touch ID no está disponible en este momento. Ingresa tu contraseña maestra.".into());
            };

            let reason = NSString::from_str(motivo);
            let (tx, rx) = mpsc::channel::<Result<(), String>>();
            let tx_m = Mutex::new(Some(tx));
            let bloque = RcBlock::new(move |granted: Bool, err: *mut AnyObject| {
                let res = if granted.as_bool() {
                    Ok(())
                } else if !err.is_null() {
                    let desc: *const NSString = msg_send![err, localizedDescription];
                    if !desc.is_null() {
                        Err((*desc).to_string())
                    } else {
                        Err("Autenticación biométrica cancelada".into())
                    }
                } else {
                    Err("Autenticación biométrica no autorizada".into())
                };
                if let Ok(mut g) = tx_m.lock() {
                    if let Some(s) = g.take() {
                        let _ = s.send(res);
                    }
                }
            });

            let _: () = msg_send![
                ctx,
                evaluatePolicy: policy,
                localizedReason: &*reason,
                reply: &*bloque
            ];

            let resultado = match rx.recv_timeout(Duration::from_secs(65)) {
                Ok(r) => r,
                Err(_) => Err("Tiempo de espera agotado para Touch ID".into()),
            };
            let _: () = msg_send![ctx, invalidate];
            let _: () = msg_send![ctx, release];
            resultado
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod mac_bio {
    use super::CapacidadBiometrica;
    pub fn detectar_capacidad() -> CapacidadBiometrica {
        CapacidadBiometrica {
            touch_id_disponible: false,
            autenticacion_dispositivo_disponible: false,
            detalle: "Solo disponible en macOS".into(),
        }
    }
    pub fn autenticar_usuario_macos(_motivo: &str, _fallback: bool) -> Result<(), String> {
        Err("Biometría nativa solo disponible en macOS".into())
    }
}

pub fn biometria_disponible() -> CapacidadBiometrica {
    mac_bio::detectar_capacidad()
}

fn leer_io_platform_uuid_sistema() -> String {
    if let Ok(out) = Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            for linea in txt.lines() {
                if linea.contains("IOPlatformUUID") {
                    if let Some((_, rhs)) = linea.split_once('=') {
                        let val = rhs.trim().trim_matches('"').trim();
                        if val.len() >= 16 {
                            return val.to_owned();
                        }
                    }
                }
            }
        }
    }
    "MACOS-FALLBACK-LOCAL-HW".into()
}

fn huella_hardware_hex(hw_uuid: &str) -> String {
    let h = Sha256::digest(format!("indeev-hw-v1|{hw_uuid}").as_bytes());
    hex::encode(h)
}

trait ProveedorSecretosDispositivo: Send + Sync {
    fn guardar(&self, servicio: &str, cuenta: &str, valor_hex: &str) -> Result<(), String>;
    fn leer(&self, servicio: &str, cuenta: &str) -> Option<String>;
    fn borrar(&self, servicio: &str, cuenta: &str);
}

struct KeychainMacProveedor;

impl ProveedorSecretosDispositivo for KeychainMacProveedor {
    fn guardar(&self, servicio: &str, cuenta: &str, valor_hex: &str) -> Result<(), String> {
        keychain_guardar_por_stdin(servicio, cuenta, valor_hex.as_bytes())
    }

    fn leer(&self, servicio: &str, cuenta: &str) -> Option<String> {
        let out = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-a", cuenta, "-s", servicio, "-w"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then_some(s)
    }

    fn borrar(&self, servicio: &str, cuenta: &str) {
        let _ = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-a", cuenta, "-s", servicio])
            .output();
    }
}

pub(crate) fn escapar_arg_security(arg: &str) -> Result<String, String> {
    if arg.chars().any(|c| c.is_control()) {
        return Err("Argumento de Llavero con caracteres de control".into());
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Ok(out)
}

pub(crate) const MAX_VALOR_LLAVERO: usize = 1800;
pub(crate) const MAX_LINEA_SECURITY: usize = 4000;

pub(crate) fn validar_longitud_llavero(valor_bytes: usize, linea_bytes: usize) -> Result<(), String> {
    if valor_bytes > MAX_VALOR_LLAVERO {
        return Err(format!(
            "El secreto mide {valor_bytes} bytes y el Llavero vía `security -i` admite como máximo {MAX_VALOR_LLAVERO}; no se guardó (evita truncado silencioso)."
        ));
    }
    if linea_bytes >= MAX_LINEA_SECURITY {
        return Err(format!(
            "La orden para el Llavero mide {linea_bytes} bytes (límite {MAX_LINEA_SECURITY}); no se guardó (evita truncado silencioso)."
        ));
    }
    Ok(())
}

pub(crate) fn linea_security_add_generic(servicio: &str, cuenta: &str, secreto: &[u8]) -> Result<Zeroizing<String>, String> {
    validar_longitud_llavero(secreto.len(), 0)?;
    let mut hex_s = Zeroizing::new(String::with_capacity(secreto.len() * 2));
    for b in secreto {
        use std::fmt::Write as _;
        let _ = write!(hex_s, "{b:02x}");
    }
    let linea = Zeroizing::new(format!(
        "add-generic-password -U -a {} -s {} -X {}\n",
        escapar_arg_security(cuenta)?,
        escapar_arg_security(servicio)?,
        hex_s.as_str()
    ));
    validar_longitud_llavero(secreto.len(), linea.len())?;
    Ok(linea)
}

pub(crate) fn keychain_guardar_por_stdin(servicio: &str, cuenta: &str, secreto: &[u8]) -> Result<(), String> {
    let linea = linea_security_add_generic(servicio, cuenta, secreto)?;
    let mut hijo = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo acceder al Llavero de macOS: {e}"))?;
    {
        let Some(mut si) = hijo.stdin.take() else {
            let _ = hijo.kill();
            return Err("No se pudo abrir stdin de /usr/bin/security".into());
        };
        let escrito = si.write_all(linea.as_bytes());
        drop(si);
        drop(linea);
        escrito.map_err(|e| format!("No se pudo escribir en el Llavero: {e}"))?;
    }
    let out = hijo
        .wait_with_output()
        .map_err(|e| format!("Llavero de macOS sin respuesta: {e}"))?;
    let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();

    if out.status.success() && !err.to_ascii_lowercase().contains("error") && !err.contains("security:") {
        Ok(())
    } else {
        Err(if err.is_empty() {
            "El Llavero de macOS rechazó guardar la llave de dispositivo".into()
        } else {
            format!("El Llavero de macOS rechazó guardar la llave de dispositivo: {err}")
        })
    }
}

fn derivar_kek_argon2id(clave: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(ARGON2_M_COST_KIB, ARGON2_T_COST, ARGON2_P_COST, Some(32))
        .map_err(|e| format!("Parámetros Argon2id inválidos: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(clave.as_bytes(), salt, &mut *out)
        .map_err(|e| format!("Error derivando llave Argon2id: {e}"))?;
    Ok(out)
}

fn aead_envolver(kek: &[u8; 32], aad: &[u8], claro: &[u8]) -> Result<(String, String), String> {
    let nonce_bytes = csprng_bytes::<12>()?;
    let cipher = Aes256Gcm::new_from_slice(kek).map_err(|_| "Llave AEAD inválida".to_string())?;
    let nonce = Nonce::from(nonce_bytes);
    let ct = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: claro,
                aad,
            },
        )
        .map_err(|_| "Fallo al cifrar sobre AEAD".to_string())?;
    Ok((b64url_encode(&nonce_bytes), b64url_encode(&ct)))
}

fn aead_abrir_32(
    kek: &[u8; 32],
    aad: &[u8],
    nonce_b64: &str,
    ct_b64: &str,
) -> Result<Zeroizing<[u8; 32]>, String> {
    let nonce_vec = b64url_decode(nonce_b64)?;
    let nonce_arr: [u8; 12] = nonce_vec
        .as_slice()
        .try_into()
        .map_err(|_| "Nonce AEAD corrupto".to_string())?;
    let nonce = Nonce::from(nonce_arr);
    let ct = b64url_decode(ct_b64)?;
    let cipher = Aes256Gcm::new_from_slice(kek).map_err(|_| "Llave AEAD inválida".to_string())?;
    let claro = Zeroizing::new(
        cipher
            .decrypt(
                &nonce,
                Payload { msg: &ct, aad },
            )
            .map_err(|_| "Credencial incorrecta o ranura no válida".to_string())?,
    );
    if claro.len() != 32 {
        return Err("Longitud de DEK inválida".into());
    }
    let mut dek = Zeroizing::new([0u8; 32]);
    dek.copy_from_slice(&claro);
    Ok(dek)
}

fn pdf_kit_recuperacion(codigo: &str) -> Result<Zeroizing<String>, String> {
    use std::fmt::Write as _;

    let (_, matriz) = super::qr::matriz_qr(codigo)?;
    let mut pagina = Zeroizing::new(String::from(
        "BT /F1 22 Tf 48 735 Td (Kit de recuperacion de indeev-code) Tj\n\
         /F1 12 Tf 0 -32 Td (Guarda este documento en un lugar seguro.) Tj\n\
         0 -19 Td (Este codigo permite recuperar el acceso a tu boveda.) Tj\n",
    ));
    let _ = writeln!(pagina, "/F1 10 Tf 0 -30 Td <{}> Tj", Zeroizing::new(hex::encode(codigo)).as_str());
    pagina.push_str("ET\n");
    for (fila, pixeles) in matriz.iter().enumerate() {
        for (col, oscuro) in pixeles.iter().enumerate() {
            if *oscuro {
                let _ = writeln!(pagina, "{} {} 4 4 re", 64 + col * 4, 540 - fila * 4);
            }
        }
    }
    pagina.push_str("f\n");
    let flujo = Zeroizing::new(format!("<< /Length {} >>\nstream\n{}endstream", pagina.len(), pagina.as_str()));
    let objetos = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        flujo.as_str(),
    ];
    let mut pdf = Zeroizing::new(String::from("%PDF-1.4\n"));
    let mut offsets = Vec::with_capacity(objetos.len());
    for (indice, objeto) in objetos.iter().enumerate() {
        offsets.push(pdf.len());
        let _ = writeln!(pdf, "{} 0 obj\n{objeto}\nendobj", indice + 1);
    }
    let xref = pdf.len();
    let cantidad = offsets.len() + 1;
    let _ = writeln!(pdf, "xref\n0 {cantidad}\n0000000000 65535 f ");
    for offset in offsets {
        let _ = writeln!(pdf, "{offset:010} 00000 n ");
    }
    let _ = writeln!(pdf, "trailer\n<< /Size {cantidad} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF");
    Ok(pdf)
}

fn codificar_kit_recuperacion(secreto_32: &[u8; 32]) -> String {
    let chk = Sha256::digest(secreto_32);
    let mut buf = [0u8; 35];
    buf[..32].copy_from_slice(secreto_32);
    buf[32] = chk[0];
    buf[33] = chk[1];
    buf[34] = chk[2] & 0xF8;

    let mut chars = String::with_capacity(55);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in &buf {
        acc = (acc << 8) | (b as u32);
        bits += 8;
        while bits >= 5 && chars.len() < 55 {
            bits -= 5;
            let idx = ((acc >> bits) & 0x1F) as usize;
            chars.push(ALFABETO_KIT_B32[idx] as char);
        }
    }

    let mut formateado = String::from("INDV");
    for chunk in chars.as_bytes().chunks(5) {
        formateado.push('-');
        formateado.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    }
    formateado
}

fn decodificar_kit_recuperacion(codigo: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let limpio: String = codigo
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let cuerpo = limpio.strip_prefix("INDV").unwrap_or(&limpio);
    if cuerpo.len() != 55 {
        return Err("El código del Kit de Recuperación está incompleto (debe contener 11 bloques de 5 caracteres tras INDV-)".into());
    }

    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut out = Zeroizing::new(Vec::with_capacity(35));

    for ch in cuerpo.chars() {
        let ch_norm = match ch {
            '0' | 'O' => 'Q',
            other => other,
        };
        let Some(pos) = ALFABETO_KIT_B32.iter().position(|&b| b == ch_norm as u8) else {
            return Err(format!("Carácter inválido `{ch}` en el Kit de Recuperación"));
        };
        acc = (acc << 5) | (pos as u32);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    if out.len() < 34 {
        return Err("Longitud interna del Kit de Recuperación inválida".into());
    }

    let mut secreto = Zeroizing::new([0u8; 32]);
    secreto.copy_from_slice(&out[..32]);
    let chk = Sha256::digest(&*secreto);
    if out[32] != chk[0] || out[33] != chk[1] || ((acc & 0x07) as u8) != (chk[2] >> 5) {
        return Err("El código del Kit de Recuperación tiene un error de escritura (checksum inválido). Verifica cada bloque.".into());
    }
    Ok(secreto)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfilPublicoMeta {
    pub nombre: String,
    pub skin: String,
}

impl Default for PerfilPublicoMeta {
    fn default() -> Self {
        Self {
            nombre: "Espacio local".into(),
            skin: "prettycode".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BovedaMeta {
    pub version: u32,
    pub modo_auth: String,
    pub politica_sesion: String,
    pub politica_daemon: String,
    pub auto_bloqueo_min: u32,
    pub touch_id_activo: bool,
    pub kit_verificado: bool,
    pub nivel1_migrado: bool,
    pub migracion_ofrecida: bool,
    pub perfil_publico: PerfilPublicoMeta,
    pub creado_unix: u64,
    pub actualizado_unix: u64,
}

impl Default for BovedaMeta {
    fn default() -> Self {
        let ts = ahora_unix();
        Self {
            version: 1,
            modo_auth: "silencioso".into(),
            politica_sesion: "blindado".into(),
            politica_daemon: "continuidad_segura".into(),
            auto_bloqueo_min: 0,
            touch_id_activo: false,
            kit_verificado: false,
            nivel1_migrado: false,
            migracion_ofrecida: false,
            perfil_publico: PerfilPublicoMeta::default(),
            creado_unix: ts,
            actualizado_unix: ts,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RanuraSilenciosa {
    cuenta_kc: String,
    nonce_b64: String,
    dek_cifrada_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RanuraClave {
    salt_b64: String,
    nonce_b64: String,
    dek_cifrada_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TicketHardware90d {
    emitido_unix: u64,
    expira_unix: u64,
    last_seen_unix: u64,
    hw_hash_hex: String,
    mac_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RanuraHardware90d {
    cuenta_kc: String,
    kem_ct_b64: String,
    dk_nonce_b64: String,
    dk_cifrada_b64: String,
    dek_nonce_b64: String,
    dek_cifrada_b64: String,
    ticket: TicketHardware90d,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RanuraRecuperacion {
    nonce_b64: String,
    dek_cifrada_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct IdentidadAuthDisco {
    version: u32,
    slot_silencioso: Option<RanuraSilenciosa>,
    slot_clave: Option<RanuraClave>,
    slot_hw90d: Option<RanuraHardware90d>,
    slot_recuperacion: Option<RanuraRecuperacion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EstadoAuthUi {
    pub inicializada: bool,
    pub bloqueada: bool,
    pub modo_auth: String,
    pub politica_sesion: String,
    pub politica_daemon: String,
    pub auto_bloqueo_min: u32,
    pub touch_id_activo: bool,
    pub touch_id_disponible: bool,
    pub biometria_detalle: String,
    pub ticket_90d_vigente: bool,
    pub ticket_dias_restantes: u64,
    pub kit_verificado: bool,
    pub nivel1_migrado: bool,
    pub migracion_ofrecida: bool,
    pub stepup_activo: bool,
    pub espera_backoff_segs: u64,
    pub perfil_publico: PerfilPublicoMeta,

    pub motivo_bloqueo: Option<String>,

    pub cifrado_reposo: Option<CifradoReposoUi>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CifradoReposoUi {
    pub activo: bool,
    pub algoritmo: String,
    pub conversaciones_cifrado: bool,
    pub vista_rapida_cifrada: bool,
    pub diarios_totales: usize,
    pub diarios_cifrados: usize,
    pub permisos0600_verificados: bool,
    pub bytes_diarios_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultadoActivacionBoveda {
    pub estado: EstadoAuthUi,
    pub kit_recuperacion: String,
    pub creado_en_iso: String,
}

struct EstadoRuntimeAuth {
    dek: Option<DekProtegida>,
    stepup_hasta: Option<Instant>,
    intentos_fallidos: u32,
    backoff_hasta: Option<Instant>,
}

pub struct MotorAuth {
    dir_base: PathBuf,
    kc: Box<dyn ProveedorSecretosDispositivo>,
    hw_uuid_override: Mutex<Option<String>>,
    reloj_override_unix: Mutex<Option<u64>>,
    runtime: Mutex<EstadoRuntimeAuth>,
    op_lock: Mutex<()>,

    integridad_auditada: Mutex<Option<String>>,

    cache_meta: Mutex<Option<(HuellasMeta, Result<BovedaMeta, String>)>>,

    autenticador_os: Mutex<AutenticadorOs>,
}

pub(crate) type AutenticadorOs = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

fn autenticador_os_real() -> AutenticadorOs {
    Arc::new(|motivo: &str| mac_bio::autenticar_usuario_macos(motivo, true))
}

type HuellasMeta = [Option<super::confinamiento::HuellaArchivo>; 6];

impl MotorAuth {
    pub fn nuevo() -> Arc<Self> {
        let dir = sistema::soporte();
        let _ = fs::create_dir_all(&dir);
        let motor = Arc::new(Self {
            dir_base: dir,
            kc: Box::new(KeychainMacProveedor),
            hw_uuid_override: Mutex::new(None),
            reloj_override_unix: Mutex::new(None),
            runtime: Mutex::new(EstadoRuntimeAuth {
                dek: None,
                stepup_hasta: None,
                intentos_fallidos: 0,
                backoff_hasta: None,
            }),
            op_lock: Mutex::new(()),
            integridad_auditada: Mutex::new(None),
            cache_meta: Mutex::new(None),
            autenticador_os: Mutex::new(autenticador_os_real()),
        });
        let _ = motor.asegurar_inicializacion_arranque();
        motor.asegurar_permisos_reposo();
        motor
    }

    #[cfg(test)]
    fn para_test(dir_base: PathBuf, kc: Box<dyn ProveedorSecretosDispositivo>) -> Arc<Self> {
        let _ = fs::create_dir_all(&dir_base);
        let motor = Arc::new(Self {
            dir_base,
            kc,
            hw_uuid_override: Mutex::new(Some("TEST-HW-UUID-MAC-0001".into())),
            reloj_override_unix: Mutex::new(None),
            runtime: Mutex::new(EstadoRuntimeAuth {
                dek: None,
                stepup_hasta: None,
                intentos_fallidos: 0,
                backoff_hasta: None,
            }),
            op_lock: Mutex::new(()),
            integridad_auditada: Mutex::new(None),
            cache_meta: Mutex::new(None),

            autenticador_os: Mutex::new(Arc::new(|_: &str| Ok(()))),
        });
        let _ = motor.asegurar_inicializacion_arranque();
        motor
    }

    fn ahora(&self) -> u64 {
        self.reloj_override_unix
            .lock()
            .unwrap()
            .unwrap_or_else(ahora_unix)
    }

    fn hw_uuid(&self) -> String {
        self.hw_uuid_override
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(leer_io_platform_uuid_sistema)
    }

    fn ruta_meta(&self) -> PathBuf {
        self.dir_base.join("boveda_meta.json")
    }

    fn ruta_identidad(&self) -> PathBuf {
        self.dir_base.join("identidad_auth.json")
    }

    pub(super) fn bloqueo_daemon(&self) -> Result<(String, Option<std::time::Duration>), String> {
        let meta = self.verificar_meta()?;
        let plazo = (meta.modo_auth == "protegido" && meta.auto_bloqueo_min > 0)
            .then(|| std::time::Duration::from_secs(u64::from(meta.auto_bloqueo_min.min(720)) * 60));
        Ok((meta.politica_daemon, plazo))
    }

    fn leer_meta(&self) -> BovedaMeta {
        self.verificar_meta().unwrap_or_else(|_| BovedaMeta {
            modo_auth: "protegido".into(),
            ..BovedaMeta::default()
        })
    }

    fn verificar_meta(&self) -> Result<BovedaMeta, String> {
        let h = self.huellas_meta();

        if h[0].is_some() {
            let g = self.cache_meta.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((h_prev, r)) = g.as_ref() {
                if *h_prev == h {
                    return r.clone();
                }
            }
        }
        let r = self.verificar_meta_sin_cache();
        if h[0].is_some() && self.huellas_meta() == h {
            *self.cache_meta.lock().unwrap_or_else(|e| e.into_inner()) = Some((h, r.clone()));
        }
        r
    }

    fn huellas_meta(&self) -> HuellasMeta {
        use super::confinamiento::huella_archivo;
        [
            huella_archivo(&self.ruta_meta()),
            huella_archivo(&self.ruta_identidad()),
            huella_archivo(&self.dir_base.join("conversaciones.json")),
            huella_archivo(&self.dir_base.join("vista_rapida.json")),

            huella_archivo(&self.dir_base.join("diarios")),
            huella_archivo(&self.dir_base.join("reuniones").join(super::voz::reuniones::SELLO)),
        ]
    }

    fn verificar_meta_sin_cache(&self) -> Result<BovedaMeta, String> {
        let ident_raw = match fs::read(self.ruta_identidad()) {
            Ok(b) => Some(
                serde_json::from_slice::<IdentidadAuthDisco>(&b)
                    .map_err(|e| format!("identidad_auth.json ilegible o adulterado ({e})"))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("identidad_auth.json inaccesible ({e})")),
        };
        let ident_protegida = ident_raw
            .as_ref()
            .is_some_and(|i| i.slot_silencioso.is_none() && (i.slot_clave.is_some() || i.slot_recuperacion.is_some()));
        let bytes = match fs::read(self.ruta_meta()) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if ident_protegida || self.hay_sobres_reposo() {
                    return Err("boveda_meta.json desapareció pero existen artefactos de modo protegido".into());
                }
                return Ok(self.meta_por_defecto_arranque());
            }
            Err(e) => return Err(format!("boveda_meta.json inaccesible ({e})")),
        };
        let meta: BovedaMeta = serde_json::from_slice(&bytes)
            .map_err(|e| format!("boveda_meta.json truncado o JSON inválido ({e})"))?;
        if meta.version != 1 {
            return Err(format!("versión de boveda_meta.json desconocida ({})", meta.version));
        }
        if !matches!(meta.modo_auth.as_str(), "silencioso" | "protegido")
            || !matches!(meta.politica_sesion.as_str(), "blindado" | "comodo")
            || !matches!(meta.politica_daemon.as_str(), "continuidad_segura" | "cierre_hermetico")
        {
            return Err("campos de integridad de boveda_meta.json fuera de dominio".into());
        }
        if meta.modo_auth == "silencioso" && ident_protegida {
            return Err("boveda_meta.json declara modo silencioso pero la identidad está protegida (degradación adulterada)".into());
        }

        if meta.modo_auth == "silencioso" && self.hay_sobres_reposo() {
            return Err("boveda_meta.json declara modo silencioso pero existen datos cifrados en reposo (degradación adulterada)".into());
        }
        if ident_raw.is_none() && self.hay_sobres_reposo() {
            return Err("existen datos cifrados en reposo pero falta identidad_auth.json".into());
        }
        Ok(meta)
    }

    fn meta_o_bloqueo(&self) -> Result<BovedaMeta, String> {
        self.verificar_meta().map_err(|det| {
            self.auditar_integridad(&det);
            format!(
                "AUTH_LOCKED: {MOTIVO_INTEGRIDAD_CORRUPTA} — {det}. La bóveda queda bloqueada (fail-closed): desbloquea con tu Contraseña Maestra para repararla o restablécela."
            )
        })
    }

    fn auditar_integridad(&self, detalle: &str) {
        let mut g = self.integridad_auditada.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_deref() == Some(detalle) {
            return;
        }
        *g = Some(detalle.to_owned());
        drop(g);
        super::bitacora::seguridad(
            "crit",
            "boveda",
            MOTIVO_INTEGRIDAD_CORRUPTA,
            "auth",
            "bloqueada_fail_closed",
            json!({ "detalle": detalle }),
        );
    }

    fn estado_corrupto(&self) -> EstadoAuthUi {
        let m = BovedaMeta::default();
        EstadoAuthUi {
            inicializada: self.ruta_identidad().exists(),
            bloqueada: true,
            modo_auth: "protegido".into(),
            politica_sesion: m.politica_sesion,
            politica_daemon: m.politica_daemon,
            auto_bloqueo_min: 0,
            touch_id_activo: false,
            touch_id_disponible: false,
            biometria_detalle: String::new(),
            ticket_90d_vigente: false,
            ticket_dias_restantes: 0,
            kit_verificado: false,
            nivel1_migrado: false,
            migracion_ofrecida: false,
            stepup_activo: false,
            espera_backoff_segs: 0,
            perfil_publico: m.perfil_publico,
            motivo_bloqueo: Some(MOTIVO_INTEGRIDAD_CORRUPTA.into()),
            cifrado_reposo: None,
        }
    }

    fn meta_por_defecto_arranque(&self) -> BovedaMeta {
        let mut m = BovedaMeta::default();
        let datos = sistema::cargar_datos_disco();
        if let Some(nom) = datos
            .otros
            .get("perfil")
            .and_then(|p| p.get("nombre"))
            .and_then(|n| n.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            m.perfil_publico.nombre = nom.trim().to_owned();
        }
        if let Some(sk) = datos
            .otros
            .get("skin")
            .and_then(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            m.perfil_publico.skin = sk.trim().to_owned();
        }
        m
    }

    fn guardar_meta(&self, meta: &BovedaMeta) -> Result<(), String> {
        let mut m = meta.clone();
        m.actualizado_unix = self.ahora();
        let bytes = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
        sistema::escribir_privado_0600(&self.ruta_meta(), &bytes)
    }

    fn leer_identidad(&self) -> Option<IdentidadAuthDisco> {
        fs::read_to_string(self.ruta_identidad())
            .ok()
            .and_then(|s| serde_json::from_str::<IdentidadAuthDisco>(&s).ok())
    }

    fn guardar_identidad(&self, id: &IdentidadAuthDisco) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(id).map_err(|e| e.to_string())?;
        sistema::escribir_privado_0600(&self.ruta_identidad(), &bytes)
    }

    fn construir_ranura_silenciosa(&self, dek: &[u8; 32]) -> Result<RanuraSilenciosa, String> {
        let secreto_kc = csprng_bytes::<32>()?;
        let cuenta = "default_silencioso";
        self.kc
            .guardar(SERVICIO_KEYCHAIN_SILENCIOSO, cuenta, &hex::encode(secreto_kc))?;
        let hw = self.hw_uuid();
        let mut ikm = Zeroizing::new(Vec::with_capacity(64));
        ikm.extend_from_slice(&secreto_kc);
        ikm.extend_from_slice(hw.as_bytes());
        let kek = hkdf_sha256_32(b"indeev-auth-v1", &ikm, b"slot-silencioso");
        let (nonce_b64, dek_cifrada_b64) =
            aead_envolver(&kek, b"indeev-auth-v1/slot-silencioso", dek)?;
        Ok(RanuraSilenciosa {
            cuenta_kc: cuenta.into(),
            nonce_b64,
            dek_cifrada_b64,
        })
    }

    fn abrir_ranura_silenciosa(&self, slot: &RanuraSilenciosa) -> Result<Zeroizing<[u8; 32]>, String> {
        let hex_kc = self
            .kc
            .leer(SERVICIO_KEYCHAIN_SILENCIOSO, &slot.cuenta_kc)
            .ok_or("No se encontró la llave local silenciosa en el Llavero de macOS")?;
        let raw_kc = Zeroizing::new(
            hex::decode(hex_kc.trim()).map_err(|_| "Llave de Llavero corrupta".to_string())?,
        );
        let hw = self.hw_uuid();
        let mut ikm = Zeroizing::new(Vec::with_capacity(raw_kc.len() + hw.len()));
        ikm.extend_from_slice(&raw_kc);
        ikm.extend_from_slice(hw.as_bytes());
        let kek = hkdf_sha256_32(b"indeev-auth-v1", &ikm, b"slot-silencioso");
        aead_abrir_32(
            &kek,
            b"indeev-auth-v1/slot-silencioso",
            &slot.nonce_b64,
            &slot.dek_cifrada_b64,
        )
    }

    fn construir_ranura_clave(clave: &str, dek: &[u8; 32]) -> Result<RanuraClave, String> {
        if clave.chars().count() < 8 {
            return Err("La contraseña maestra debe tener al menos 8 caracteres".into());
        }
        let salt = csprng_bytes::<16>()?;
        let kek = derivar_kek_argon2id(clave, &salt)?;
        let (nonce_b64, dek_cifrada_b64) =
            aead_envolver(&kek, b"indeev-auth-v1/slot-clave", dek)?;
        Ok(RanuraClave {
            salt_b64: b64url_encode(&salt),
            nonce_b64,
            dek_cifrada_b64,
        })
    }

    fn abrir_ranura_clave(clave: &str, slot: &RanuraClave) -> Result<Zeroizing<[u8; 32]>, String> {
        let salt = b64url_decode(&slot.salt_b64)?;
        let kek = derivar_kek_argon2id(clave, &salt)?;
        aead_abrir_32(
            &kek,
            b"indeev-auth-v1/slot-clave",
            &slot.nonce_b64,
            &slot.dek_cifrada_b64,
        )
    }

    fn mac_ticket_hw90d(
        kek_hw: &[u8; 32],
        emitido_unix: u64,
        expira_unix: u64,
        last_seen_unix: u64,
        hw_hash_hex: &str,
    ) -> String {
        let msg = format!(
            "indeev-hw90d-v1|{emitido_unix}|{expira_unix}|{last_seen_unix}|{hw_hash_hex}"
        );
        hex::encode(hmac_sha256_bytes(kek_hw, msg.as_bytes()))
    }

    fn construir_ranura_hw90d(&self, dek: &[u8; 32]) -> Result<RanuraHardware90d, String> {
        let (ek, dk) = ml_kem_768::KG::try_keygen()
            .map_err(|_| "Fallo generando par ML-KEM-768 de dispositivo".to_string())?;
        let (ss_pq, kem_ct) = ek
            .try_encaps()
            .map_err(|_| "Fallo encapsulando ML-KEM-768 de dispositivo".to_string())?;

        let secreto_kc = csprng_bytes::<32>()?;
        let cuenta = "hw90d_device_v1";
        self.kc
            .guardar(SERVICIO_KEYCHAIN_HW90D, cuenta, &hex::encode(secreto_kc))?;

        let hw_hash = huella_hardware_hex(&self.hw_uuid());
        let mut ikm_dk = Zeroizing::new(Vec::with_capacity(96));
        ikm_dk.extend_from_slice(&secreto_kc);
        ikm_dk.extend_from_slice(hw_hash.as_bytes());
        let kek_dk = hkdf_sha256_32(b"indeev-auth-v1", &ikm_dk, b"hw90d-wrap-dk");

        let dk_bytes = Zeroizing::new(dk.into_bytes());
        let (dk_nonce_b64, dk_cifrada_b64) =
            aead_envolver(&kek_dk, b"indeev-auth-v1/hw90d-dk", &*dk_bytes)?;

        let ss_bytes = Zeroizing::new(ss_pq.into_bytes());
        let mut ikm_dek = Zeroizing::new(Vec::with_capacity(96));
        ikm_dek.extend_from_slice(&*ss_bytes);
        ikm_dek.extend_from_slice(hw_hash.as_bytes());
        let kek_hw = hkdf_sha256_32(b"indeev-auth-v1", &ikm_dek, b"slot-hw90d");

        let (dek_nonce_b64, dek_cifrada_b64) =
            aead_envolver(&kek_hw, b"indeev-auth-v1/slot-hw90d", dek)?;

        let ahora = self.ahora();
        let expira = ahora + DURACION_90_DIAS_SEGS;
        let mac_hex = Self::mac_ticket_hw90d(&kek_hw, ahora, expira, ahora, &hw_hash);

        Ok(RanuraHardware90d {
            cuenta_kc: cuenta.into(),
            kem_ct_b64: b64url_encode(&kem_ct.into_bytes()),
            dk_nonce_b64,
            dk_cifrada_b64,
            dek_nonce_b64,
            dek_cifrada_b64,
            ticket: TicketHardware90d {
                emitido_unix: ahora,
                expira_unix: expira,
                last_seen_unix: ahora,
                hw_hash_hex: hw_hash,
                mac_hex,
            },
        })
    }

    fn abrir_y_validar_ranura_hw90d(
        &self,
        slot: &mut RanuraHardware90d,
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        let ahora = self.ahora();
        let hw_hash_actual = huella_hardware_hex(&self.hw_uuid());

        if !ct_eq(slot.ticket.hw_hash_hex.as_bytes(), hw_hash_actual.as_bytes()) {
            return Err("Esta bóveda fue copiada o restaurada en otro Mac distinto. Ingresa tu Contraseña Maestra o Kit de Recuperación para autorizar este equipo.".into());
        }
        if ahora + TOLERANCIA_RETROCESO_RELOJ_SEGS < slot.ticket.last_seen_unix {
            return Err("Se detectó un retroceso anómalo en el reloj del sistema. Por seguridad, ingresa tu Contraseña Maestra.".into());
        }
        if ahora > slot.ticket.expira_unix {
            return Err("Tu sesión de hardware de 90 días expiró. Ingresa tu Contraseña Maestra una vez para renovarla otros 90 días.".into());
        }

        let hex_kc = self
            .kc
            .leer(SERVICIO_KEYCHAIN_HW90D, &slot.cuenta_kc)
            .ok_or("No se encontró el vínculo de hardware en el Llavero de este Mac. Ingresa tu Contraseña Maestra.")?;
        let raw_kc = Zeroizing::new(
            hex::decode(hex_kc.trim()).map_err(|_| "Vínculo de Llavero inválido".to_string())?,
        );

        let mut ikm_dk = Zeroizing::new(Vec::with_capacity(96));
        ikm_dk.extend_from_slice(&raw_kc);
        ikm_dk.extend_from_slice(hw_hash_actual.as_bytes());
        let kek_dk = hkdf_sha256_32(b"indeev-auth-v1", &ikm_dk, b"hw90d-wrap-dk");

        let dk_nonce_vec = b64url_decode(&slot.dk_nonce_b64)?;
        let dk_nonce_arr: [u8; 12] = dk_nonce_vec
            .as_slice()
            .try_into()
            .map_err(|_| "Nonce PQ de dispositivo corrupto".to_string())?;
        let dk_nonce = Nonce::from(dk_nonce_arr);
        let dk_ct = b64url_decode(&slot.dk_cifrada_b64)?;
        let cipher_dk =
            Aes256Gcm::new_from_slice(&*kek_dk).map_err(|_| "Llave AEAD inválida".to_string())?;
        let dk_raw = Zeroizing::new(
            cipher_dk
                .decrypt(
                    &dk_nonce,
                    Payload {
                        msg: &dk_ct,
                        aad: b"indeev-auth-v1/hw90d-dk",
                    },
                )
                .map_err(|_| "No se pudo verificar la llave privada post-cuántica del dispositivo".to_string())?,
        );
        let dk_arr: [u8; ml_kem_768::DK_LEN] = dk_raw
            .as_slice()
            .try_into()
            .map_err(|_| "Longitud DK ML-KEM-768 inválida".to_string())?;
        let dk = ml_kem_768::DecapsKey::try_from_bytes(dk_arr)
            .map_err(|_| "DK ML-KEM-768 corrupta".to_string())?;

        let ct_vec = b64url_decode(&slot.kem_ct_b64)?;
        let ct_arr: [u8; ml_kem_768::CT_LEN] = ct_vec
            .as_slice()
            .try_into()
            .map_err(|_| "Ciphertext ML-KEM-768 inválido".to_string())?;
        let kem_ct = ml_kem_768::CipherText::try_from_bytes(ct_arr)
            .map_err(|_| "Ciphertext ML-KEM-768 corrupto".to_string())?;
        let ss_pq = dk
            .try_decaps(&kem_ct)
            .map_err(|_| "Decapsulación ML-KEM-768 fallida".to_string())?;
        let ss_bytes = Zeroizing::new(ss_pq.into_bytes());

        let mut ikm_dek = Zeroizing::new(Vec::with_capacity(96));
        ikm_dek.extend_from_slice(&*ss_bytes);
        ikm_dek.extend_from_slice(hw_hash_actual.as_bytes());
        let kek_hw = hkdf_sha256_32(b"indeev-auth-v1", &ikm_dek, b"slot-hw90d");

        let mac_esperado = Self::mac_ticket_hw90d(
            &kek_hw,
            slot.ticket.emitido_unix,
            slot.ticket.expira_unix,
            slot.ticket.last_seen_unix,
            &slot.ticket.hw_hash_hex,
        );
        if !ct_eq(slot.ticket.mac_hex.as_bytes(), mac_esperado.as_bytes()) {
            return Err("Firma criptográfica del ticket de 90 días inválida. Ingresa tu Contraseña Maestra.".into());
        }

        let dek = aead_abrir_32(
            &kek_hw,
            b"indeev-auth-v1/slot-hw90d",
            &slot.dek_nonce_b64,
            &slot.dek_cifrada_b64,
        )?;

        let nuevo_seen = ahora.max(slot.ticket.last_seen_unix);
        slot.ticket.last_seen_unix = nuevo_seen;
        slot.ticket.mac_hex = Self::mac_ticket_hw90d(
            &kek_hw,
            slot.ticket.emitido_unix,
            slot.ticket.expira_unix,
            nuevo_seen,
            &slot.ticket.hw_hash_hex,
        );
        Ok(dek)
    }

    fn construir_ranura_recuperacion(dek: &[u8; 32]) -> Result<(RanuraRecuperacion, String), String> {
        let secreto_kit = Zeroizing::new(csprng_bytes::<32>()?);
        let codigo_legible = codificar_kit_recuperacion(&secreto_kit);
        let kek = hkdf_sha256_32(b"indeev-auth-v1", &*secreto_kit, b"slot-recuperacion");
        let (nonce_b64, dek_cifrada_b64) =
            aead_envolver(&kek, b"indeev-auth-v1/slot-recuperacion", dek)?;
        Ok((
            RanuraRecuperacion {
                nonce_b64,
                dek_cifrada_b64,
            },
            codigo_legible,
        ))
    }

    fn abrir_ranura_recuperacion(
        codigo: &str,
        slot: &RanuraRecuperacion,
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        let secreto_kit = decodificar_kit_recuperacion(codigo)?;
        let kek = hkdf_sha256_32(b"indeev-auth-v1", &*secreto_kit, b"slot-recuperacion");
        aead_abrir_32(
            &kek,
            b"indeev-auth-v1/slot-recuperacion",
            &slot.nonce_b64,
            &slot.dek_cifrada_b64,
        )
    }

    pub fn asegurar_inicializacion_arranque(&self) -> Result<EstadoAuthUi, String> {
        let _g = self.op_lock.lock().unwrap();

        let meta = match self.verificar_meta() {
            Ok(m) => m,
            Err(det) => {
                self.auditar_integridad(&det);
                return Ok(self.estado_corrupto());
            }
        };
        if let Some(mut ident) = self.leer_identidad() {
            if meta.modo_auth == "silencioso" {
                if let Some(ref slot_s) = ident.slot_silencioso {
                    if let Ok(dek) = self.abrir_ranura_silenciosa(slot_s) {
                        self.instalar_dek_runtime(*dek, false);
                    }
                }
            } else if meta.politica_sesion == "comodo" {
                if let Some(ref mut slot_hw) = ident.slot_hw90d {
                    if let Ok(dek) = self.abrir_y_validar_ranura_hw90d(slot_hw) {
                        let _ = self.guardar_identidad(&ident);
                        self.instalar_dek_runtime(*dek, false);
                    }
                }
            }
            return Ok(self.estado_interno(&meta, Some(&ident)));
        }

        let dek = Zeroizing::new(csprng_bytes::<32>()?);
        let slot_s = self.construir_ranura_silenciosa(&dek)?;
        let ident = IdentidadAuthDisco {
            version: 1,
            slot_silencioso: Some(slot_s),
            slot_clave: None,
            slot_hw90d: None,
            slot_recuperacion: None,
        };
        let meta_nueva = BovedaMeta {
            modo_auth: "silencioso".into(),
            ..meta
        };
        self.guardar_identidad(&ident)?;
        self.guardar_meta(&meta_nueva)?;
        self.instalar_dek_runtime(*dek, false);
        Ok(self.estado_interno(&meta_nueva, Some(&ident)))
    }

    fn instalar_dek_runtime(&self, raw: [u8; 32], activar_stepup: bool) {
        let mut rt = self.runtime.lock().unwrap();
        rt.dek = Some(DekProtegida::nueva(raw));
        rt.intentos_fallidos = 0;
        rt.backoff_hasta = None;
        if activar_stepup {
            rt.stepup_hasta = Some(Instant::now() + Duration::from_secs(VENTANA_STEPUP_SEGS));
        }
    }

    fn verificar_backoff(&self) -> Result<(), String> {
        let rt = self.runtime.lock().unwrap();
        if let Some(hasta) = rt.backoff_hasta {
            let ahora = Instant::now();
            if hasta > ahora {
                let segs = (hasta - ahora).as_secs().max(1);
                return Err(format!(
                    "Demasiados intentos fallidos. Espera {segs} s antes de volver a intentar."
                ));
            }
        }
        Ok(())
    }

    fn registrar_fallo_intento(&self) {
        let mut rt = self.runtime.lock().unwrap();
        rt.intentos_fallidos = rt.intentos_fallidos.saturating_add(1);
        super::bitacora::seguridad(
            if rt.intentos_fallidos >= 3 { "error" } else { "warn" },
            "boveda",
            "desbloqueo_fallido",
            "usuario",
            "rechazado",
            json!({ "intentosConsecutivos": rt.intentos_fallidos }),
        );
        if rt.intentos_fallidos >= 3 {
            let exp = (rt.intentos_fallidos - 3).min(5);
            let segs = 1u64 << exp;
            rt.backoff_hasta = Some(Instant::now() + Duration::from_secs(segs));
        }
    }

    pub fn estado_ui(&self) -> EstadoAuthUi {
        let meta = match self.verificar_meta() {
            Ok(m) => m,
            Err(det) => {
                self.auditar_integridad(&det);
                return self.estado_corrupto();
            }
        };
        let ident = self.leer_identidad();
        self.estado_interno(&meta, ident.as_ref())
    }

    pub fn estado_ui_completo(&self) -> EstadoAuthUi {
        let mut e = self.estado_ui();
        e.cifrado_reposo = Some(self.inspeccionar_cifrado_reposo());
        e
    }

    fn estado_interno(&self, meta: &BovedaMeta, ident: Option<&IdentidadAuthDisco>) -> EstadoAuthUi {
        let bio = mac_bio::detectar_capacidad();
        let rt = self.runtime.lock().unwrap();
        let bloqueada = meta.modo_auth == "protegido" && rt.dek.is_none();
        let stepup_activo = rt
            .stepup_hasta
            .is_some_and(|h| h > Instant::now())
            && !bloqueada;
        let espera_backoff_segs = rt
            .backoff_hasta
            .and_then(|h| {
                let now = Instant::now();
                (h > now).then(|| (h - now).as_secs().max(1))
            })
            .unwrap_or(0);
        drop(rt);

        let ahora = self.ahora();
        let hw_hash_act = huella_hardware_hex(&self.hw_uuid());
        let (ticket_vigente, dias_restantes) = ident
            .and_then(|i| i.slot_hw90d.as_ref())
            .map(|s| {
                let mismo_hw = ct_eq(s.ticket.hw_hash_hex.as_bytes(), hw_hash_act.as_bytes());
                let reloj_ok = ahora + TOLERANCIA_RETROCESO_RELOJ_SEGS >= s.ticket.last_seen_unix;
                let no_exp = ahora <= s.ticket.expira_unix;
                if mismo_hw && reloj_ok && no_exp {
                    (true, (s.ticket.expira_unix - ahora) / 86_400)
                } else {
                    (false, 0)
                }
            })
            .unwrap_or((false, 0));

        EstadoAuthUi {
            inicializada: ident.is_some(),
            bloqueada,
            modo_auth: meta.modo_auth.clone(),
            politica_sesion: meta.politica_sesion.clone(),
            politica_daemon: meta.politica_daemon.clone(),
            auto_bloqueo_min: meta.auto_bloqueo_min,
            touch_id_activo: meta.touch_id_activo,
            touch_id_disponible: bio.touch_id_disponible || bio.autenticacion_dispositivo_disponible,
            biometria_detalle: bio.detalle,
            ticket_90d_vigente: ticket_vigente,
            ticket_dias_restantes: dias_restantes,
            kit_verificado: meta.kit_verificado,
            nivel1_migrado: meta.nivel1_migrado,
            migracion_ofrecida: meta.migracion_ofrecida,
            stepup_activo,
            espera_backoff_segs,
            perfil_publico: meta.perfil_publico.clone(),
            motivo_bloqueo: None,
            cifrado_reposo: None,
        }
    }

    pub fn esta_bloqueada(&self) -> bool {
        let Ok(meta) = self.meta_o_bloqueo() else {
            return true;
        };
        if meta.modo_auth != "protegido" {
            return false;
        }
        self.runtime.lock().unwrap().dek.is_none()
    }

    pub fn requerir_desbloqueo(&self) -> Result<(), String> {
        let meta = self.meta_o_bloqueo()?;
        if meta.modo_auth != "protegido" {
            return Ok(());
        }
        let rt = self.runtime.lock().unwrap();
        if rt.dek.is_some() {
            Ok(())
        } else {
            Err("AUTH_LOCKED: La bóveda de indeev-code está bloqueada. Desbloquéala con Touch ID o tu Contraseña Maestra.".into())
        }
    }

    pub fn requerir_desbloqueo_o_continuidad(&self) -> Result<(), String> {
        let meta = self.meta_o_bloqueo()?;
        if meta.modo_auth != "protegido" {
            return Ok(());
        }
        if self.runtime.lock().unwrap().dek.is_some() {
            return Ok(());
        }
        if meta.politica_daemon == "continuidad_segura" {
            Ok(())
        } else {
            Err("AUTH_LOCKED: Cierre Hermético activo.".into())
        }
    }

    pub fn requerir_stepup(&self) -> Result<(), String> {
        let meta = self.meta_o_bloqueo()?;
        if meta.modo_auth != "protegido" {
            return Ok(());
        }
        let rt = self.runtime.lock().unwrap();
        if rt.dek.is_none() {
            return Err("AUTH_LOCKED: La bóveda está bloqueada.".into());
        }
        if rt.stepup_hasta.is_some_and(|h| h > Instant::now()) {
            Ok(())
        } else {
            Err("AUTH_STEPUP_REQUIRED: Confirma tu identidad (Touch ID o contraseña) para completar esta operación sensible.".into())
        }
    }

    pub fn activar_proteccion_completa(
        &self,
        clave_maestra: &str,
        activar_touch_id: bool,
        politica_sesion: Option<&str>,
        politica_daemon: Option<&str>,
    ) -> Result<ResultadoActivacionBoveda, String> {
        let ya_protegida = self.verificar_meta().map(|m| m.modo_auth == "protegido").unwrap_or(true)
            || self.leer_identidad().is_some_and(|i| i.slot_clave.is_some() || i.slot_recuperacion.is_some());
        if ya_protegida {
            self.requerir_stepup()?;
        }
        let _g = self.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut meta = self.leer_meta();
        let ident_prev = self.leer_identidad();

        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            if let Some(ref d) = rt.dek {
                let mut cp = Zeroizing::new([0u8; 32]);
                cp.copy_from_slice(d.as_bytes());
                cp
            } else {
                drop(rt);
                if let Some(slot_s) = ident_prev.as_ref().and_then(|i| i.slot_silencioso.as_ref()) {
                    self.abrir_ranura_silenciosa(slot_s)?
                } else if meta.modo_auth == "protegido" {
                    return Err("Desbloquea primero la bóveda actual antes de reconfigurarla".into());
                } else {
                    Zeroizing::new(csprng_bytes::<32>()?)
                }
            }
        };

        let slot_clave = Self::construir_ranura_clave(clave_maestra, &dek)?;
        let slot_hw = self.construir_ranura_hw90d(&dek).ok();
        let (slot_rec, codigo_kit) = Self::construir_ranura_recuperacion(&dek)?;

        if let Some(slot_s) = ident_prev.and_then(|i| i.slot_silencioso) {
            self.kc.borrar(SERVICIO_KEYCHAIN_SILENCIOSO, &slot_s.cuenta_kc);
        }

        let ident_nueva = IdentidadAuthDisco {
            version: 1,
            slot_silencioso: None,
            slot_clave: Some(slot_clave),
            slot_hw90d: slot_hw,
            slot_recuperacion: Some(slot_rec),
        };

        meta.modo_auth = "protegido".into();
        meta.touch_id_activo = activar_touch_id && ident_nueva.slot_hw90d.is_some();
        meta.kit_verificado = false;
        meta.migracion_ofrecida = true;
        if let Some(ps) = politica_sesion.filter(|s| matches!(*s, "blindado" | "comodo")) {
            meta.politica_sesion = ps.to_owned();
        }
        if let Some(pd) =
            politica_daemon.filter(|s| matches!(*s, "continuidad_segura" | "cierre_hermetico"))
        {
            meta.politica_daemon = pd.to_owned();
        }

        self.guardar_identidad(&ident_nueva)?;
        self.guardar_meta(&meta)?;
        self.instalar_dek_runtime(*dek, true);

        let _ = self.migrar_respaldo_nivel1_con_dek(&dek, &mut meta);

        Ok(ResultadoActivacionBoveda {
            estado: self.estado_interno(&meta, Some(&ident_nueva)),
            kit_recuperacion: codigo_kit,
            creado_en_iso: format!("{}", self.ahora()),
        })
    }

    pub fn bloquear_ahora(&self) -> EstadoAuthUi {
        super::bitacora::seguridad("info", "boveda", "boveda_bloqueada", "sesion", "dek_retirada_de_ram", json!({}));
        {
            let mut rt = self.runtime.lock().unwrap();
            let meta = self.leer_meta();
            if meta.modo_auth == "protegido" {
                rt.dek = None;
                rt.stepup_hasta = None;
            }
        }
        self.estado_ui()
    }

    pub fn desbloquear_con_clave(&self, clave: &str) -> Result<EstadoAuthUi, String> {
        let _g = self.op_lock.lock().unwrap();
        self.verificar_backoff()?;
        let meta = self.leer_meta();
        let mut ident = self
            .leer_identidad()
            .ok_or("La bóveda aún no está inicializada")?;
        let slot_c = ident
            .slot_clave
            .as_ref()
            .ok_or("Esta bóveda no tiene contraseña maestra configurada")?;

        let dek = match Self::abrir_ranura_clave(clave, slot_c) {
            Ok(d) => d,
            Err(e) => {
                self.registrar_fallo_intento();
                return Err(e);
            }
        };

        if let Ok(nuevo_hw) = self.construir_ranura_hw90d(&dek) {
            ident.slot_hw90d = Some(nuevo_hw);
            let _ = self.guardar_identidad(&ident);
        }

        self.instalar_dek_runtime(*dek, true);

        let meta = match self.verificar_meta() {
            Ok(m) => m,
            Err(det) => {
                let reparada = BovedaMeta {
                    modo_auth: "protegido".into(),
                    touch_id_activo: ident.slot_hw90d.is_some(),
                    nivel1_migrado: self.dir_base.join("boveda_respaldo_n1.enc").is_file(),
                    migracion_ofrecida: true,
                    ..meta
                };
                self.guardar_meta(&reparada)?;
                *self.integridad_auditada.lock().unwrap_or_else(|e| e.into_inner()) = None;
                super::bitacora::seguridad(
                    "warn",
                    "boveda",
                    "boveda_meta_reparada",
                    "contrasena_maestra",
                    "reparada_modo_protegido",
                    json!({ "detalleOriginal": det }),
                );
                reparada
            }
        };
        Ok(self.estado_interno(&meta, Some(&ident)))
    }

    pub fn desbloquear_con_biometria(&self, motivo: Option<&str>) -> Result<EstadoAuthUi, String> {
        self.desbloquear_con_biometria_interno(motivo, true)
    }

    fn desbloquear_con_biometria_interno(
        &self,
        motivo: Option<&str>,
        exigir_prompt_os: bool,
    ) -> Result<EstadoAuthUi, String> {
        {
            let _g = self.op_lock.lock().unwrap();
            self.verificar_backoff()?;
            let meta = self.leer_meta();
            if exigir_prompt_os && !meta.touch_id_activo {
                return Err("El desbloqueo con Touch ID está desactivado en Ajustes › Seguridad. Ingresa tu Contraseña Maestra.".into());
            }
            let ident = self
                .leer_identidad()
                .ok_or("La bóveda aún no está inicializada")?;
            let mut copia_hw = ident
                .slot_hw90d
                .clone()
                .ok_or("No hay sesión hardware de 90 días activa en este Mac. Ingresa tu Contraseña Maestra una vez para activarla.")?;
            let _dek_pre = self.abrir_y_validar_ranura_hw90d(&mut copia_hw)?;
        }

        if exigir_prompt_os {
            let msg = motivo.unwrap_or("Desbloquear tu bóveda local en indeev-code");
            mac_bio::autenticar_usuario_macos(msg, true)?;
        }

        let _g = self.op_lock.lock().unwrap();
        let meta = self.leer_meta();
        let mut ident = self
            .leer_identidad()
            .ok_or("La bóveda aún no está inicializada")?;
        if self.runtime.lock().unwrap().dek.is_some() {
            self.runtime.lock().unwrap().stepup_hasta =
                Some(Instant::now() + Duration::from_secs(VENTANA_STEPUP_SEGS));
            return Ok(self.estado_interno(&meta, Some(&ident)));
        }
        let slot_hw = ident
            .slot_hw90d
            .as_mut()
            .ok_or("No hay sesión hardware de 90 días activa en este Mac.")?;
        let dek = self.abrir_y_validar_ranura_hw90d(slot_hw)?;
        let _ = self.guardar_identidad(&ident);
        self.instalar_dek_runtime(*dek, true);
        Ok(self.estado_interno(&meta, Some(&ident)))
    }

    pub fn cambiar_clave_con_sesion_abierta(&self, nueva_clave: &str) -> Result<EstadoAuthUi, String> {
        let _g = self.op_lock.lock().unwrap();
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            let Some(ref d) = rt.dek else {
                return Err("Desbloquea primero la bóveda (p. ej. con Touch ID) para cambiar la contraseña maestra".into());
            };
            if rt.stepup_hasta.is_none_or(|h| h <= Instant::now()) {
                return Err("AUTH_STEPUP_REQUIRED: Confirma tu identidad con Touch ID o contraseña actual antes de cambiar la clave.".into());
            }
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };

        let mut ident = self
            .leer_identidad()
            .ok_or("Bóveda no encontrada")?;
        ident.slot_clave = Some(Self::construir_ranura_clave(nueva_clave, &dek)?);
        if let Ok(nuevo_hw) = self.construir_ranura_hw90d(&dek) {
            ident.slot_hw90d = Some(nuevo_hw);
        }
        self.guardar_identidad(&ident)?;
        let meta = self.leer_meta();
        Ok(self.estado_interno(&meta, Some(&ident)))
    }

    pub fn verificar_kit_simulacro(&self, codigo_kit: &str) -> Result<Value, String> {
        let _g = self.op_lock.lock().unwrap();
        let ident = self
            .leer_identidad()
            .ok_or("Bóveda no inicializada")?;
        let slot_r = ident
            .slot_recuperacion
            .as_ref()
            .ok_or("Esta bóveda aún no tiene un Kit de Recuperación emitido")?;

        let _dek = Self::abrir_ranura_recuperacion(codigo_kit, slot_r)?;
        let mut meta = self.leer_meta();
        meta.kit_verificado = true;
        self.guardar_meta(&meta)?;
        Ok(json!({
            "ok": true,
            "kitVerificado": true,
            "mensaje": "Kit de Recuperación verificado criptográficamente al 100 %."
        }))
    }

    pub fn guardar_kit_pdf(&self, codigo_kit: &str) -> Result<bool, String> {
        let secreto = decodificar_kit_recuperacion(codigo_kit.trim())?;
        let codigo = Zeroizing::new(codificar_kit_recuperacion(&secreto));
        let elegir = Command::new("/usr/bin/osascript")
            .args(["-e", "try\nreturn POSIX path of (choose file name with prompt \"Guardar Kit de Recuperación\" default name \"indeev-code-kit.pdf\")\non error number -128\nreturn \"\"\nend try"])
            .output()
            .map_err(|e| format!("No se pudo abrir el diálogo de guardado: {e}"))?;
        if !elegir.status.success() {
            return Err("No se pudo elegir dónde guardar el PDF.".into());
        }
        let ruta = String::from_utf8(elegir.stdout).map_err(|_| "La ruta elegida no es válida.")?;
        let ruta = ruta.trim_end_matches('\n');
        if ruta.is_empty() {
            return Ok(false);
        }
        let _g = self.op_lock.lock().unwrap();
        self.requerir_desbloqueo()?;
        let ident = self.leer_identidad().ok_or("Bóveda no inicializada")?;
        let ranura = ident.slot_recuperacion.as_ref().ok_or("No hay un Kit de Recuperación vigente.")?;
        let _dek = Self::abrir_ranura_recuperacion(&codigo, ranura)?;
        let pdf = pdf_kit_recuperacion(&codigo)?;
        super::sistema::escribir_privado_0600(Path::new(ruta), pdf.as_bytes())?;
        Ok(true)
    }

    pub fn recuperar_con_kit(
        &self,
        codigo_kit: &str,
        nueva_clave: &str,
    ) -> Result<ResultadoActivacionBoveda, String> {
        let _g = self.op_lock.lock().unwrap();
        self.verificar_backoff()?;
        let mut ident = self
            .leer_identidad()
            .ok_or("Bóveda no inicializada")?;
        let slot_r = ident
            .slot_recuperacion
            .as_ref()
            .ok_or("No existe ranura de recuperación en esta bóveda")?;

        let dek = match Self::abrir_ranura_recuperacion(codigo_kit, slot_r) {
            Ok(d) => d,
            Err(e) => {
                self.registrar_fallo_intento();
                return Err(e);
            }
        };

        ident.slot_clave = Some(Self::construir_ranura_clave(nueva_clave, &dek)?);
        if let Ok(hw) = self.construir_ranura_hw90d(&dek) {
            ident.slot_hw90d = Some(hw);
        }
        let (nuevo_slot_r, nuevo_kit) = Self::construir_ranura_recuperacion(&dek)?;
        ident.slot_recuperacion = Some(nuevo_slot_r);

        let mut meta = self.leer_meta();
        meta.modo_auth = "protegido".into();
        meta.kit_verificado = false;
        self.guardar_identidad(&ident)?;
        self.guardar_meta(&meta)?;
        self.instalar_dek_runtime(*dek, true);

        Ok(ResultadoActivacionBoveda {
            estado: self.estado_interno(&meta, Some(&ident)),
            kit_recuperacion: nuevo_kit,
            creado_en_iso: format!("{}", self.ahora()),
        })
    }

    pub fn rotar_kit_recuperacion(&self) -> Result<String, String> {
        let _g = self.op_lock.lock().unwrap();
        self.requerir_stepup()?;
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            let Some(ref d) = rt.dek else {
                return Err("Bóveda bloqueada".into());
            };
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };
        let mut ident = self.leer_identidad().ok_or("Bóveda no inicializada")?;
        let (nuevo_slot_r, codigo) = Self::construir_ranura_recuperacion(&dek)?;
        ident.slot_recuperacion = Some(nuevo_slot_r);
        self.guardar_identidad(&ident)?;
        let mut meta = self.leer_meta();
        meta.kit_verificado = false;
        self.guardar_meta(&meta)?;
        Ok(codigo)
    }

    pub fn elevar_stepup(
        &self,
        metodo: &str,
        clave: Option<&str>,
        motivo: Option<&str>,
    ) -> Result<EstadoAuthUi, String> {
        match metodo {
            "clave" => {
                let c = clave.ok_or("Ingresa tu contraseña maestra")?;
                self.desbloquear_con_clave(c)
            }
            _ => self.desbloquear_con_biometria(
                Some(motivo.unwrap_or("Confirmar operación sensible en indeev-code")),
            ),
        }
    }

    pub fn actualizar_preferencias_seguridad(
        &self,
        politica_sesion: Option<&str>,
        politica_daemon: Option<&str>,
        auto_bloqueo_min: Option<u32>,
        touch_id_activo: Option<bool>,
        migracion_ofrecida: Option<bool>,
        perfil_nombre: Option<&str>,
        perfil_skin: Option<&str>,
    ) -> Result<EstadoAuthUi, String> {
        let _g = self.op_lock.lock().unwrap();
        let mut meta = self.leer_meta();
        if meta.modo_auth == "protegido" {
            let rt = self.runtime.lock().unwrap();
            if rt.dek.is_none() {
                return Err("AUTH_LOCKED: Desbloquea la bóveda antes de modificar preferencias de seguridad.".into());
            }
        }
        if let Some(ps) = politica_sesion.filter(|s| matches!(*s, "blindado" | "comodo")) {
            meta.politica_sesion = ps.to_owned();
        }
        if let Some(pd) =
            politica_daemon.filter(|s| matches!(*s, "continuidad_segura" | "cierre_hermetico"))
        {
            meta.politica_daemon = pd.to_owned();
        }
        if let Some(ab) = auto_bloqueo_min {
            meta.auto_bloqueo_min = ab.min(720);
        }
        if let Some(ti) = touch_id_activo {
            meta.touch_id_activo = ti;
        }
        if let Some(mo) = migracion_ofrecida {
            meta.migracion_ofrecida = mo;
        }
        if let Some(nom) = perfil_nombre.filter(|s| !s.trim().is_empty()) {
            meta.perfil_publico.nombre = nom.trim().to_owned();
        }
        if let Some(sk) = perfil_skin.filter(|s| !s.trim().is_empty()) {
            meta.perfil_publico.skin = sk.trim().to_owned();
        }
        self.guardar_meta(&meta)?;
        let ident = self.leer_identidad();
        Ok(self.estado_interno(&meta, ident.as_ref()))
    }

    pub(super) fn reuniones_modo_protegido(&self) -> Result<bool, String> {
        self.meta_o_bloqueo().map(|m| m.modo_auth == "protegido")
    }

    pub fn cifrar_bytes_nivel1(&self, etiqueta: &str, claro: &[u8]) -> Result<Vec<u8>, String> {
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            let Some(ref d) = rt.dek else {
                return Err("AUTH_LOCKED: Bóveda bloqueada".into());
            };
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };
        Self::cifrar_con_dek(&dek, etiqueta, claro)
    }

    pub fn descifrar_bytes_nivel1(&self, etiqueta: &str, sobre: &[u8]) -> Result<Vec<u8>, String> {
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            let Some(ref d) = rt.dek else {
                return Err("AUTH_LOCKED: Bóveda bloqueada".into());
            };
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };
        Self::descifrar_con_dek(&dek, etiqueta, sobre)
    }

    pub(super) fn cifrar_con_dek(dek: &[u8; 32], etiqueta: &str, claro: &[u8]) -> Result<Vec<u8>, String> {
        let info = format!("indeev-nivel1/{etiqueta}");
        let subkey = hkdf_sha256_32(b"indeev-nivel1-v1", dek, info.as_bytes());
        let nonce_bytes = csprng_bytes::<12>()?;
        let nonce = Nonce::from(nonce_bytes);
        let cipher =
            Aes256Gcm::new_from_slice(&*subkey).map_err(|_| "Llave Nivel 1 inválida".to_string())?;
        let ct = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: claro,
                    aad: info.as_bytes(),
                },
            )
            .map_err(|_| "Error cifrando archivo Nivel 1".to_string())?;
        let mut out = Vec::with_capacity(8 + 12 + ct.len());
        out.extend_from_slice(b"INDENC01");
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub(super) fn descifrar_con_dek(dek: &[u8; 32], etiqueta: &str, sobre: &[u8]) -> Result<Vec<u8>, String> {
        if sobre.len() < 20 || &sobre[..8] != b"INDENC01" {
            return Err("Formato de sobre Nivel 1 inválido".into());
        }
        let info = format!("indeev-nivel1/{etiqueta}");
        let subkey = hkdf_sha256_32(b"indeev-nivel1-v1", dek, info.as_bytes());
        let nonce_arr: [u8; 12] = sobre[8..20]
            .try_into()
            .map_err(|_| "Nonce Nivel 1 corrupto".to_string())?;
        let nonce = Nonce::from(nonce_arr);
        let ct = &sobre[20..];
        let cipher =
            Aes256Gcm::new_from_slice(&*subkey).map_err(|_| "Llave Nivel 1 inválida".to_string())?;
        cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: ct,
                    aad: info.as_bytes(),
                },
            )
            .map_err(|_| "Autenticación AEAD Nivel 1 fallida".to_string())
    }

    fn migrar_respaldo_nivel1_con_dek(
        &self,
        dek: &[u8; 32],
        meta: &mut BovedaMeta,
    ) -> Result<Value, String> {
        super::voz::reuniones::migrar(&self.dir_base.join("reuniones"), dek)
            .map_err(|_| "REUNIONES_MIGRACION_PENDIENTE".to_owned())?;
        let mut paquete = serde_json::Map::new();
        for nombre in ARCHIVOS_REPOSO_JSON {
            let p = self.dir_base.join(nombre);
            if p.is_file() {
                if let Ok(txt) = fs::read_to_string(&p) {
                    let claro = serde_json::from_str::<Value>(&txt)
                        .ok()
                        .filter(es_sobre_json)
                        .and_then(|sobre| Self::abrir_sobre_json(dek, nombre, &sobre).ok())
                        .and_then(|b| String::from_utf8(b).ok())
                        .unwrap_or(txt);
                    paquete.insert(nombre.to_owned(), Value::String(claro));
                }
            }
        }
        let claro = serde_json::to_vec(&Value::Object(paquete)).map_err(|e| e.to_string())?;
        let cifrado = Self::cifrar_con_dek(dek, "boveda_respaldo_n1", &claro)?;

        let verificado = Self::descifrar_con_dek(dek, "boveda_respaldo_n1", &cifrado)?;
        if verificado != claro {
            return Err("Verificación de integridad Nivel 1 fallida".into());
        }
        let destino = self.dir_base.join("boveda_respaldo_n1.enc");
        sistema::escribir_privado_0600(&destino, &cifrado)?;
        meta.nivel1_migrado = true;
        self.guardar_meta(meta)?;
        Ok(json!({
            "ok": true,
            "bytesCifrados": cifrado.len(),
            "archivo": destino.to_string_lossy(),
        }))
    }

    pub fn migrar_boveda_nivel1(&self) -> Result<Value, String> {
        let _g = self.op_lock.lock().unwrap();
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap();
            let Some(ref d) = rt.dek else {
                return Err("AUTH_LOCKED: Desbloquea la bóveda antes de migrar".into());
            };
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };
        let mut meta = self.leer_meta();
        self.migrar_respaldo_nivel1_con_dek(&dek, &mut meta)
    }

    pub(crate) fn reset_requiere_autenticacion_os(&self) -> bool {
        self.verificar_meta().map(|m| m.modo_auth == "protegido").unwrap_or(true)
            || self.leer_identidad().is_some_and(|i| i.slot_clave.is_some() || i.slot_recuperacion.is_some())
            || self.hay_sobres_reposo()
            || dir_contiene_lineas_cifradas(&self.dir_base.join("diarios"))
    }

    pub fn restablecer_boveda_local(&self, confirmacion: &str) -> Result<Value, String> {
        if confirmacion.trim() != "RESTABLECER" {
            return Err("Escribe exactamente RESTABLECER para confirmar el archivado y reinicio de la bóveda local.".into());
        }

        let archivar_protegidos = self.reset_requiere_autenticacion_os();
        if archivar_protegidos {
            let autenticar = self.autenticador_os.lock().unwrap_or_else(|e| e.into_inner()).clone();
            autenticar("Confirmar restablecimiento y archivado de la bóveda local de indeev-code")
                .inspect_err(|e| {
                    super::bitacora::seguridad(
                        "warn",
                        "boveda",
                        "restablecimiento_rechazado",
                        "usuario",
                        "autenticacion_os_fallida",
                        json!({ "detalle": e }),
                    );
                })?;
            super::bitacora::seguridad(
                "info",
                "boveda",
                "restablecimiento_autenticado_os",
                "usuario",
                "autorizado",
                json!({}),
            );
        }
        let ts = self.ahora();
        let dir_archivo = self.dir_base.join(format!("boveda-bloqueada-{ts}"));
        {
            let _g = self.op_lock.lock().unwrap();
            fs::create_dir_all(&dir_archivo).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            let _ = fs::set_permissions(&dir_archivo, fs::Permissions::from_mode(0o700));

            let reuniones = self.dir_base.join("reuniones");
            if archivar_protegidos && reuniones.is_dir() {
                fs::rename(&reuniones, dir_archivo.join("reuniones"))
                    .map_err(|_| "No se pudo archivar el almacén de reuniones".to_owned())?;
            }

            for nombre in [
                "identidad_auth.json",
                "boveda_meta.json",
                "boveda_respaldo_n1.enc",
            ] {
                let orig = self.dir_base.join(nombre);
                if orig.exists() {
                    let _ = fs::rename(&orig, dir_archivo.join(nombre));
                }
            }

            for nombre in ARCHIVOS_REPOSO_JSON {
                let orig = self.dir_base.join(nombre);
                if archivo_es_sobre_json(&orig) {
                    let _ = fs::rename(&orig, dir_archivo.join(nombre));
                }
            }
            let dir_diarios = self.dir_base.join("diarios");
            if dir_contiene_lineas_cifradas(&dir_diarios) {
                let _ = fs::rename(&dir_diarios, dir_archivo.join("diarios"));
            }

            endurecer_arbol_privado(&dir_archivo);
            self.kc
                .borrar(SERVICIO_KEYCHAIN_SILENCIOSO, "default_silencioso");
            self.kc.borrar(SERVICIO_KEYCHAIN_HW90D, "hw90d_device_v1");
            {
                let mut rt = self.runtime.lock().unwrap();
                rt.dek = None;
                rt.stepup_hasta = None;
                rt.intentos_fallidos = 0;
                rt.backoff_hasta = None;
            }
        }
        let estado = self.asegurar_inicializacion_arranque()?;
        super::bitacora::seguridad(
            "crit",
            "boveda",
            "boveda_restablecida",
            "usuario",
            "archivada_y_reinicializada",
            json!({ "archivadoEn": dir_archivo.to_string_lossy() }),
        );
        Ok(json!({
            "ok": true,
            "archivadoEn": dir_archivo.to_string_lossy(),
            "estado": estado,
        }))
    }
}

pub fn es_sobre_json(v: &Value) -> bool {
    v.get(MARCA_SOBRE_JSON).and_then(Value::as_bool) == Some(true)
}

fn archivo_es_sobre_json(ruta: &Path) -> bool {
    use std::io::Read as _;
    let Ok(mut f) = fs::File::open(ruta) else { return false };
    let mut cab = [0u8; 96];
    let n = f.read(&mut cab).unwrap_or(0);
    String::from_utf8_lossy(&cab[..n]).contains(MARCA_SOBRE_JSON)
}

fn primera_linea_cifrada(ruta: &Path) -> bool {
    use std::io::{BufRead as _, BufReader};
    let Ok(f) = fs::File::open(ruta) else { return false };
    BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .find(|l| !l.trim().is_empty())
        .is_some_and(|l| l.trim_start().starts_with(&format!("{{\"{MARCA_LINEA_DIARIO}\"")))
}

fn endurecer_arbol_privado(dir: &Path) {
    fn recorrer(dir: &Path, profundidad: usize) {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        if profundidad > 16 {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(md) = fs::symlink_metadata(&p) else { continue };
            if md.file_type().is_dir() {
                recorrer(&p, profundidad + 1);
            } else if md.file_type().is_file() {
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
            }
        }
    }
    if fs::symlink_metadata(dir).map(|m| m.is_dir()).unwrap_or(false) {
        recorrer(dir, 0);
    }
}

fn dir_contiene_lineas_cifradas(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "jsonl") && primera_linea_cifrada(&e.path()))
        })
        .unwrap_or(false)
}

fn info_dominio_archivo(nombre: &str) -> Result<&'static [u8], String> {
    match nombre {
        "conversaciones.json" => Ok(INFO_DEK_CONVERSACIONES),
        "vista_rapida.json" => Ok(INFO_DEK_VISTA_RAPIDA),
        "colas_mensajes.json" => Ok(INFO_DEK_COLAS_MENSAJES),
        _ => Err(format!("Archivo sin dominio de cifrado en reposo: {nombre}")),
    }
}

fn cifrador_dominio(dek: &[u8; 32], info: &[u8]) -> Result<Aes256Gcm, String> {
    let sub = hkdf_sha256_32(SAL_DEK_REPOSO, dek, info);
    Aes256Gcm::new_from_slice(&*sub).map_err(|_| "Subllave de reposo inválida".to_string())
}

#[cfg(unix)]
fn fijar_modo(p: &Path, modo: u32) {
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(modo));
}
#[cfg(not(unix))]
fn fijar_modo(_p: &Path, _modo: u32) {}

#[cfg(unix)]
fn modo_es(p: &Path, modo: u32) -> bool {
    fs::metadata(p).map(|m| m.permissions().mode() & 0o777 == modo).unwrap_or(false)
}
#[cfg(not(unix))]
fn modo_es(_p: &Path, _modo: u32) -> bool {
    true
}

pub struct ClaveDiario {
    cipher: Option<Aes256Gcm>,
    aad: Vec<u8>,
    cifrar: bool,

    alertar_texto_claro: bool,
}

impl std::fmt::Debug for ClaveDiario {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaveDiario").field("cifrar", &self.cifrar).field("llave", &self.cipher.is_some()).finish()
    }
}

impl ClaveDiario {
    pub fn texto_claro(conv_id: &str) -> Self {
        Self { cipher: None, aad: format!("diario:{conv_id}").into_bytes(), cifrar: false, alertar_texto_claro: false }
    }

    pub fn cifra(&self) -> bool {
        self.cifrar
    }

    pub fn alerta_texto_claro(&self) -> bool {
        self.alertar_texto_claro
    }

    pub fn es_linea_cifrada(linea: &str) -> bool {
        serde_json::from_str::<Value>(linea.trim())
            .ok()
            .is_some_and(|v| v.get(MARCA_LINEA_DIARIO).is_some())
    }

    pub fn cifrar_linea(&self, linea_json: &str) -> Result<String, String> {
        if !self.cifrar {
            return Ok(linea_json.to_owned());
        }
        let cipher = self.cipher.as_ref().ok_or("AUTH_LOCKED: Bóveda bloqueada")?;
        let nonce_b = csprng_bytes::<12>()?;
        let ct = cipher
            .encrypt(&Nonce::from(nonce_b), Payload { msg: linea_json.as_bytes(), aad: &self.aad })
            .map_err(|_| "Error cifrando línea de diario".to_string())?;
        Ok(format!(
            "{{\"{MARCA_LINEA_DIARIO}\":\"{}.{}\"}}",
            b64url_encode(&nonce_b),
            b64url_encode(&ct)
        ))
    }

    pub fn descifrar_linea(&self, linea: &str) -> Result<Option<Value>, String> {
        let t = linea.trim();
        if t.is_empty() {
            return Ok(None);
        }
        let Ok(v) = serde_json::from_str::<Value>(t) else { return Ok(None) };
        let Some(enc) = v.get(MARCA_LINEA_DIARIO).and_then(Value::as_str) else {
            return Ok(Some(v));
        };
        let cipher = self.cipher.as_ref().ok_or("AUTH_LOCKED: diario cifrado y bóveda bloqueada")?;
        let (n_b64, c_b64) = enc.split_once('.').ok_or("Línea de diario cifrada malformada")?;
        let nonce_v = b64url_decode(n_b64)?;
        let nonce: [u8; 12] = nonce_v.as_slice().try_into().map_err(|_| "Nonce de diario inválido".to_string())?;
        let ct = b64url_decode(c_b64)?;
        let claro = cipher
            .decrypt(&Nonce::from(nonce), Payload { msg: &ct, aad: &self.aad })
            .map_err(|_| "Autenticación AEAD de línea de diario fallida (adulterada)".to_string())?;
        serde_json::from_slice(&claro).map(Some).map_err(|e| format!("Línea de diario descifrada inválida: {e}"))
    }
}

impl MotorAuth {
    pub(crate) fn entregar_dek_daemon(&self, sock: &Path) -> Result<Value, String> {
        let dek = self.dek_copia().ok_or("AUTH_LOCKED: no hay DEK para entregar al daemon")?;
        super::daemon::desbloquear_daemon_con_dek(sock, &dek)
    }

    pub(super) fn dek_copia(&self) -> Option<Zeroizing<[u8; 32]>> {
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.dek.as_ref().map(|d| {
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        })
    }

    pub(super) fn con_dek<R>(&self, f: impl FnOnce(&[u8; 32]) -> R) -> Option<R> {
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.dek.as_ref().map(|dek| f(dek.as_bytes()))
    }

    fn politica_reposo(&self) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        let meta = self.meta_o_bloqueo()?;
        if meta.modo_auth != "protegido" {
            return Ok(None);
        }
        self.dek_copia()
            .map(Some)
            .ok_or_else(|| "AUTH_LOCKED: La bóveda está bloqueada; los datos en reposo permanecen cifrados.".into())
    }

    fn hay_sobres_reposo(&self) -> bool {
        ARCHIVOS_REPOSO_JSON.iter().any(|n| archivo_es_sobre_json(&self.dir_base.join(n)))
            || dir_contiene_lineas_cifradas(&self.dir_base.join("diarios"))
            || self.dir_base.join("reuniones").join(super::voz::reuniones::SELLO).is_file()
    }

    pub(super) fn sellar_sobre_json(dek: &[u8; 32], nombre: &str, claro: &[u8]) -> Result<Value, String> {
        let cipher = cifrador_dominio(dek, info_dominio_archivo(nombre)?)?;
        let nonce_b = csprng_bytes::<12>()?;
        let ct = cipher
            .encrypt(&Nonce::from(nonce_b), Payload { msg: claro, aad: nombre.as_bytes() })
            .map_err(|_| format!("Error cifrando {nombre}"))?;
        Ok(json!({
            MARCA_SOBRE_JSON: true,
            "alg": "AES-256-GCM",
            "nonce": b64url_encode(&nonce_b),
            "ct": b64url_encode(&ct),
        }))
    }

    pub(super) fn abrir_sobre_json(dek: &[u8; 32], nombre: &str, sobre: &Value) -> Result<Vec<u8>, String> {
        if sobre["alg"].as_str() != Some("AES-256-GCM") {
            return Err(format!("Algoritmo de sobre no soportado en {nombre}"));
        }
        let cipher = cifrador_dominio(dek, info_dominio_archivo(nombre)?)?;
        let nonce_v = b64url_decode(sobre["nonce"].as_str().unwrap_or(""))?;
        let nonce: [u8; 12] = nonce_v.as_slice().try_into().map_err(|_| format!("Nonce inválido en {nombre}"))?;
        let ct = b64url_decode(sobre["ct"].as_str().unwrap_or(""))?;
        cipher
            .decrypt(&Nonce::from(nonce), Payload { msg: &ct, aad: nombre.as_bytes() })
            .map_err(|_| format!("Autenticación AEAD de {nombre} fallida (adulterado o DEK distinta)"))
    }

    pub fn reposo_leer_json(&self, ruta: &Path, nombre: &str) -> Result<Option<Value>, String> {
        self.reposo_leer_json_interno(ruta, nombre, false)
    }

    fn reposo_leer_json_interno(&self, ruta: &Path, nombre: &str, migracion_explicita: bool) -> Result<Option<Value>, String> {
        let bytes = match fs::read(ruta) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("No se pudo leer {nombre}: {e}")),
        };

        let v: Value = serde_json::from_slice(&bytes).map_err(|e| {
            let det = format!("{nombre} inválido: {e}");
            if !bytes.is_empty() {
                self.resguardar_forense_evento(ruta, nombre, &bytes, &det, "json_reposo_invalido");
            }
            det
        })?;
        if es_sobre_json(&v) {
            self.meta_o_bloqueo()?;
            let dek = self.dek_copia().ok_or("AUTH_LOCKED: Bóveda bloqueada")?;
            let claro = Zeroizing::new(Self::abrir_sobre_json(&dek, nombre, &v).inspect_err(|e| {
                self.resguardar_forense(ruta, nombre, &bytes, e);
            })?);
            return serde_json::from_slice(&claro).map(Some).map_err(|e| format!("{nombre} descifrado inválido: {e}"));
        }
        if let Some(dek) = self.politica_reposo()? {
            if !migracion_explicita && self.verificar_meta().is_ok_and(|m| m.nivel1_migrado) {
                super::bitacora::seguridad(
                    "warn",
                    "reposo",
                    "texto_claro_inesperado_en_modo_protegido",
                    "auth",
                    "recifrado",
                    json!({ "archivo": nombre, "bytes": bytes.len() }),
                );
            }
            let sobre = Self::sellar_sobre_json(&dek, nombre, &bytes)?;
            let out = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
            sistema::escribir_privado_0600(ruta, &out)?;
        }
        Ok(Some(v))
    }

    fn resguardar_forense(&self, ruta: &Path, nombre: &str, bytes: &[u8], error: &str) -> Option<PathBuf> {
        self.resguardar_forense_evento(ruta, nombre, bytes, error, "sobre_aead_invalido")
    }

    fn resguardar_forense_evento(&self, ruta: &Path, nombre: &str, bytes: &[u8], error: &str, evento: &str) -> Option<PathBuf> {
        let dir = ruta.parent()?;
        let prefijo = format!("{nombre}.corrupt-");
        let ya_existe = fs::read_dir(dir).ok()?.flatten().find(|e| {
            e.file_name().to_string_lossy().starts_with(&prefijo)
                && fs::read(e.path()).map(|b| b == bytes).unwrap_or(false)
        });
        let (destino, nuevo) = match ya_existe {
            Some(e) => (e.path(), false),
            None => {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let d = dir.join(format!("{prefijo}{ts}.bak"));
                sistema::escribir_privado_0600(&d, bytes).ok()?;
                (d, true)
            }
        };
        super::bitacora::seguridad(
            "crit",
            "reposo",
            evento,
            "auth",
            if nuevo { "resguardo_forense_creado" } else { "resguardo_forense_existente" },
            json!({ "archivo": nombre, "error": error, "resguardo": destino.to_string_lossy() }),
        );
        Some(destino)
    }

    fn resguardar_si_sobre_invalido(&self, ruta: &Path, nombre: &str) {
        let Ok(bytes) = fs::read(ruta) else { return };
        let v = match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => v,
            Err(e) => {
                if !bytes.is_empty() {
                    self.resguardar_forense_evento(ruta, nombre, &bytes, &format!("{nombre} inválido: {e}"), "json_reposo_invalido");
                }
                return;
            }
        };
        let Some(dek) = self.dek_copia() else { return };
        if es_sobre_json(&v) {
            if let Err(e) = Self::abrir_sobre_json(&dek, nombre, &v) {
                self.resguardar_forense(ruta, nombre, &bytes, &e);
            }
        }
    }

    pub fn reposo_escribir_json(&self, ruta: &Path, nombre: &str, valor: &Value) -> Result<(), String> {
        let claro = Zeroizing::new(serde_json::to_vec(valor).map_err(|e| e.to_string())?);
        self.resguardar_si_sobre_invalido(ruta, nombre);
        match self.politica_reposo()? {
            Some(dek) => {
                let sobre = Self::sellar_sobre_json(&dek, nombre, &claro)?;
                let out = serde_json::to_vec(&sobre).map_err(|e| e.to_string())?;
                sistema::escribir_privado_0600(ruta, &out)
            }
            None => sistema::escribir_privado_0600(ruta, &claro),
        }
    }

    pub fn clave_diario(&self, conv_id: &str) -> Result<ClaveDiario, String> {
        let meta = self.meta_o_bloqueo()?;
        let dek = self.dek_copia();
        let protegido = meta.modo_auth == "protegido";
        if protegido && dek.is_none() {
            return Err("AUTH_LOCKED: diarios cifrados; desbloquea la bóveda".into());
        }
        let cipher = match dek {
            Some(d) => Some(cifrador_dominio(&d, INFO_DEK_DIARIOS)?),
            None => None,
        };
        Ok(ClaveDiario {
            cipher,
            aad: format!("diario:{conv_id}").into_bytes(),
            cifrar: protegido,
            alertar_texto_claro: protegido && meta.nivel1_migrado,
        })
    }

    pub fn asegurar_permisos_reposo(&self) {
        fijar_modo(&self.dir_base, 0o700);
        for n in ["conversaciones.json", "vista_rapida.json", "colas_mensajes.json", "boveda_meta.json", "identidad_auth.json"] {
            let p = self.dir_base.join(n);
            if p.exists() {
                fijar_modo(&p, 0o600);
            }
        }
        let d = self.dir_base.join("diarios");
        if d.is_dir() {
            fijar_modo(&d, 0o700);
            if let Ok(rd) = fs::read_dir(&d) {
                for e in rd.flatten() {
                    if e.path().extension().is_some_and(|x| x == "jsonl") {
                        fijar_modo(&e.path(), 0o600);
                    }
                }
            }
        }
    }

    pub fn cifrar_archivos_reposo_existentes(&self) -> Result<Value, String> {
        let mut hechos = Vec::new();
        for n in ARCHIVOS_REPOSO_JSON {
            let p = self.dir_base.join(n);
            if p.is_file() && self.reposo_leer_json_interno(&p, n, true)?.is_some() {
                hechos.push(n);
            }
        }
        self.asegurar_permisos_reposo();
        Ok(json!({ "archivos": hechos }))
    }

    pub fn inspeccionar_cifrado_reposo(&self) -> CifradoReposoUi {
        let activo = self.verificar_meta().map(|m| m.modo_auth == "protegido").unwrap_or(true);
        let conv = self.dir_base.join("conversaciones.json");
        let vr = self.dir_base.join("vista_rapida.json");
        let dir_d = self.dir_base.join("diarios");
        let mut perms_ok = modo_es(&self.dir_base, 0o700);
        for p in [&conv, &vr] {
            if p.exists() {
                perms_ok &= modo_es(p, 0o600);
            }
        }
        let (mut tot, mut cif, mut bytes) = (0usize, 0usize, 0u64);
        if dir_d.is_dir() {
            perms_ok &= modo_es(&dir_d, 0o700);
            if let Ok(rd) = fs::read_dir(&dir_d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.extension().is_none_or(|x| x != "jsonl") {
                        continue;
                    }
                    tot += 1;
                    bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    perms_ok &= modo_es(&p, 0o600);
                    if primera_linea_cifrada(&p) {
                        cif += 1;
                    }
                }
            }
        }
        CifradoReposoUi {
            activo,
            algoritmo: ALGORITMO_REPOSO.into(),
            conversaciones_cifrado: archivo_es_sobre_json(&conv),
            vista_rapida_cifrada: archivo_es_sobre_json(&vr),
            diarios_totales: tot,
            diarios_cifrados: cif,
            permisos0600_verificados: perms_ok,
            bytes_diarios_total: bytes,
        }
    }

    pub fn dir_base(&self) -> &Path {
        &self.dir_base
    }
}

#[cfg(test)]
#[derive(Default)]
struct KeychainMemoria {
    mapa: Mutex<std::collections::HashMap<(String, String), String>>,
}

#[cfg(test)]
impl ProveedorSecretosDispositivo for KeychainMemoria {
    fn guardar(&self, servicio: &str, cuenta: &str, valor_hex: &str) -> Result<(), String> {
        self.mapa.lock().unwrap().insert((servicio.to_owned(), cuenta.to_owned()), valor_hex.to_owned());
        Ok(())
    }
    fn leer(&self, servicio: &str, cuenta: &str) -> Option<String> {
        self.mapa.lock().unwrap().get(&(servicio.to_owned(), cuenta.to_owned())).cloned()
    }
    fn borrar(&self, servicio: &str, cuenta: &str) {
        self.mapa.lock().unwrap().remove(&(servicio.to_owned(), cuenta.to_owned()));
    }
}

#[cfg(test)]
pub(crate) fn para_test_bloqueada_en(dir: PathBuf) -> Arc<MotorAuth> {
    let a = MotorAuth::para_test(dir, Box::<KeychainMemoria>::default());
    a.activar_proteccion_completa("ClaveTestPuente#1!", false, Some("blindado"), Some("cierre_hermetico"))
        .expect("activar protección de prueba");
    a.bloquear_ahora();
    a
}

static AUTH_GLOBAL: OnceLock<Arc<MotorAuth>> = OnceLock::new();

pub fn instalar_global(a: Arc<MotorAuth>) -> Arc<MotorAuth> {
    AUTH_GLOBAL.get_or_init(|| a).clone()
}

pub fn global() -> Option<Arc<MotorAuth>> {
    AUTH_GLOBAL.get().cloned()
}

const MAGIA_SCRATCH: &[u8; 8] = b"INDSCR01";
const SAL_DEK_SCRATCH: &[u8] = b"indeev-scratch-v1";
const INFO_DEK_SCRATCH: &[u8] = b"indeev.dek.scratch.v1";

#[cfg(test)]
thread_local! {
    static AUTH_SCRATCH_TEST: std::cell::RefCell<Option<Arc<MotorAuth>>> = const { std::cell::RefCell::new(None) };
}

fn auth_scratch() -> Option<Arc<MotorAuth>> {
    #[cfg(test)]
    {
        if let Some(a) = AUTH_SCRATCH_TEST.with(|c| c.borrow().clone()) {
            return Some(a);
        }
    }
    global()
}

pub fn es_sobre_scratch(crudo: &[u8]) -> bool {
    crudo.len() >= MAGIA_SCRATCH.len() + 12 + 16 && &crudo[..MAGIA_SCRATCH.len()] == MAGIA_SCRATCH
}

fn aad_scratch(aad: &str) -> Vec<u8> {
    format!("indeev-scratch/v1/{aad}").into_bytes()
}

pub(super) fn sellar_scratch(dek: &[u8; 32], aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
    let subkey = hkdf_sha256_32(SAL_DEK_SCRATCH, dek, INFO_DEK_SCRATCH);
    let nonce_bytes = csprng_bytes::<12>()?;
    let cipher = Aes256Gcm::new_from_slice(&*subkey).map_err(|_| "Llave scratch inválida".to_string())?;
    let aad_b = aad_scratch(aad);
    let ct = cipher
        .encrypt(&Nonce::from(nonce_bytes), Payload { msg: plano, aad: &aad_b })
        .map_err(|_| "Error cifrando artefacto de scratch".to_string())?;
    let mut out = Vec::with_capacity(MAGIA_SCRATCH.len() + 12 + ct.len());
    out.extend_from_slice(MAGIA_SCRATCH);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub(super) fn abrir_sobre_scratch(dek: &[u8; 32], aad: &str, sobre: &[u8]) -> Result<Vec<u8>, String> {
    if !es_sobre_scratch(sobre) {
        return Err("Formato de sobre scratch inválido".into());
    }
    let ini = MAGIA_SCRATCH.len();
    let nonce_arr: [u8; 12] = sobre[ini..ini + 12].try_into().map_err(|_| "Nonce scratch corrupto".to_string())?;
    let subkey = hkdf_sha256_32(SAL_DEK_SCRATCH, dek, INFO_DEK_SCRATCH);
    let cipher = Aes256Gcm::new_from_slice(&*subkey).map_err(|_| "Llave scratch inválida".to_string())?;
    let aad_b = aad_scratch(aad);
    cipher
        .decrypt(&Nonce::from(nonce_arr), Payload { msg: &sobre[ini + 12..], aad: &aad_b })
        .map_err(|_| "SCRATCH_AEAD: autenticación AEAD fallida (sobre adulterado o de otro contexto)".to_string())
}

impl MotorAuth {
    fn dek_scratch_protegida(&self) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        let meta = self.verificar_meta()?;
        if meta.modo_auth != "protegido" {
            return Ok(None);
        }
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ref d) = rt.dek else {
            return Err("AUTH_LOCKED: Bóveda bloqueada".into());
        };
        let mut cp = Zeroizing::new([0u8; 32]);
        cp.copy_from_slice(d.as_bytes());
        Ok(Some(cp))
    }

    pub fn cifrar_scratch(&self, aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
        match self.dek_scratch_protegida()? {
            Some(dek) => sellar_scratch(&dek, aad, plano),
            None => Ok(plano.to_vec()),
        }
    }

    pub fn abrir_scratch(&self, aad: &str, crudo: &[u8]) -> Result<Vec<u8>, String> {
        if !es_sobre_scratch(crudo) {
            return Ok(crudo.to_vec());
        }
        self.verificar_meta()?;
        let dek: Zeroizing<[u8; 32]> = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ref d) = rt.dek else {
                return Err("AUTH_LOCKED: Bóveda bloqueada".into());
            };
            let mut cp = Zeroizing::new([0u8; 32]);
            cp.copy_from_slice(d.as_bytes());
            cp
        };
        abrir_sobre_scratch(&dek, aad, crudo)
    }
}

pub fn cifrar_scratch_si_protegido(aad: &str, plano: &[u8]) -> Result<Vec<u8>, String> {
    match auth_scratch() {
        Some(a) => a.cifrar_scratch(aad, plano),
        None => Ok(plano.to_vec()),
    }
}

pub fn abrir_scratch_si_cifrado(aad: &str, crudo: &[u8]) -> Result<Vec<u8>, String> {
    if !es_sobre_scratch(crudo) {
        return Ok(crudo.to_vec());
    }
    match auth_scratch() {
        Some(a) => a.abrir_scratch(aad, crudo),
        None => Err("AUTH_LOCKED: sobre cifrado sin motor de autenticación disponible".into()),
    }
}

pub struct Desbloqueada(());

impl Desbloqueada {
    pub(crate) fn verificar(auth: &MotorAuth) -> Result<Self, String> {
        auth.requerir_desbloqueo().map(|_| Self(()))
    }
}

pub struct DesbloqueadaContinuidad(());

fn auth_desde_ipc<R: tauri::Runtime>(cmd: &tauri::ipc::CommandItem<'_, R>) -> Result<Arc<MotorAuth>, tauri::ipc::InvokeError> {
    use tauri::Manager as _;
    cmd.message
        .webview_ref()
        .try_state::<Arc<MotorAuth>>()
        .map(|s| s.inner().clone())
        .ok_or_else(|| tauri::ipc::InvokeError::from("AUTH_GUARD: motor de autenticación no disponible (fail-closed)"))
}

impl<'de, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R> for Desbloqueada {
    fn from_command(cmd: tauri::ipc::CommandItem<'de, R>) -> Result<Self, tauri::ipc::InvokeError> {
        let auth = auth_desde_ipc(&cmd)?;
        Self::verificar(&auth).map_err(tauri::ipc::InvokeError::from)
    }
}

impl<'de, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R> for DesbloqueadaContinuidad {
    fn from_command(cmd: tauri::ipc::CommandItem<'de, R>) -> Result<Self, tauri::ipc::InvokeError> {
        let auth = auth_desde_ipc(&cmd)?;
        auth.requerir_desbloqueo_o_continuidad()
            .map(|_| DesbloqueadaContinuidad(()))
            .map_err(tauri::ipc::InvokeError::from)
    }
}
