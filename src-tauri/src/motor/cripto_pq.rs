//! Cifrado de extremo a extremo para salas: ML-KEM-768 combinado con X25519.

#![forbid(unsafe_code)]

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use base64::Engine;
use fips203::ml_kem_768;
use fips203::traits::{Decaps, Encaps, KeyGen, SerDes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use x25519_dalek::{PublicKey as X25519Public, StaticSecret as X25519Secret};
use zeroize::Zeroizing;

use super::flujos_v2::{ct_eq, hmac_sha256_bytes};

pub const PROTOCOLO_PQ: &str = "indeev-pq-v1";
const DIR_C2S: u8 = 0x01;
const DIR_S2C: u8 = 0x02;
const CHALLENGE_TTL: Duration = Duration::from_secs(90);
const HELLO_SKEW_MAX_MS: u64 = 15 * 60 * 1000;
const HELLO_NONCE_TTL: Duration = Duration::from_secs(16 * 60);
const MAX_EFIMEROS_AUTENTICADOS: usize = 64;
const MAX_NONCES_HELLO: usize = 512;

fn unix_ms_ahora() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn csprng_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|e| format!("CSPRNG del sistema no disponible: {e}"))?;
    Ok(out)
}

pub fn b64url_encode(data: &[u8]) -> String {
    B64URL.encode(data)
}

pub fn b64url_decode(s: &str) -> Result<Vec<u8>, String> {
    B64URL
        .decode(s.trim())
        .or_else(|_| B64.decode(s.trim()))
        .map_err(|_| "Codificación base64 inválida".to_string())
}

pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> Zeroizing<[u8; 32]> {
    let actual_salt = if salt.is_empty() { &[0u8; 32][..] } else { salt };
    Zeroizing::new(hmac_sha256_bytes(actual_salt, ikm))
}

pub fn hkdf_expand(prk: &[u8; 32], info: &[u8], out_len: usize) -> Zeroizing<Vec<u8>> {
    assert!(out_len <= 255 * 32, "HKDF longitud excesiva");
    let bloques = out_len.div_ceil(32);
    let mut okm = Zeroizing::new(Vec::with_capacity(bloques * 32));
    let mut t_prev = Zeroizing::new(Vec::with_capacity(32));
    for i in 1..=bloques {
        let mut msg = Zeroizing::new(Vec::with_capacity(t_prev.len() + info.len() + 1));
        msg.extend_from_slice(&t_prev);
        msg.extend_from_slice(info);
        msg.push(i as u8);
        let t = Zeroizing::new(hmac_sha256_bytes(prk, &msg));
        t_prev.clear();
        t_prev.extend_from_slice(&*t);
        okm.extend_from_slice(&*t);
    }
    okm.truncate(out_len);
    okm
}

pub fn hkdf_sha256_32(salt: &[u8], ikm: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let prk = hkdf_extract(salt, ikm);
    let okm = hkdf_expand(&prk, info, 32);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&okm);
    out
}

fn derivar_llave_hello_gate(sala_id: &str, psk: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    hkdf_sha256_32(sala_id.as_bytes(), psk, b"indeev-pq-v1/hello-gate")
}

fn mensaje_mac_hello(sala_id: &str, ts_ms: u64, cnonce_b64: &str) -> Vec<u8> {
    format!("{PROTOCOLO_PQ}|hello|{sala_id}|{ts_ms}|{}", cnonce_b64.trim()).into_bytes()
}

fn construir_transcript_hash(
    sala_id: &str,
    epoch: u64,
    challenge: &[u8; 32],
    host_ek: &[u8],
    host_xpk: &[u8; 32],
    client_xpk: &[u8; 32],
    kem_ct: &[u8],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(PROTOCOLO_PQ.as_bytes());
    h.update((sala_id.len() as u32).to_be_bytes());
    h.update(sala_id.as_bytes());
    h.update(epoch.to_be_bytes());
    h.update(challenge);
    h.update(host_ek);
    h.update(host_xpk);
    h.update(client_xpk);
    h.update(kem_ct);
    let d = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

fn derivar_material_sesion(
    ss_mlkem: &[u8; 32],
    ss_x25519: &[u8; 32],
    psk: &[u8; 32],
    transcript_hash: &[u8; 32],
) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>, String) {
    let mut ikm = Zeroizing::new([0u8; 96]);
    ikm[0..32].copy_from_slice(ss_mlkem);
    ikm[32..64].copy_from_slice(ss_x25519);
    ikm[64..96].copy_from_slice(psk);

    let prk = hkdf_extract(transcript_hash, &*ikm);
    drop(ikm);

    let c2s_vec = hkdf_expand(&prk, b"indeev-pq-v1/c2s-aes256gcm", 32);
    let s2c_vec = hkdf_expand(&prk, b"indeev-pq-v1/s2c-aes256gcm", 32);
    let sas_vec = hkdf_expand(&prk, b"indeev-pq-v1/sas-fingerprint", 6);

    let mut k_c2s = Zeroizing::new([0u8; 32]);
    let mut k_s2c = Zeroizing::new([0u8; 32]);
    k_c2s.copy_from_slice(&c2s_vec);
    k_s2c.copy_from_slice(&s2c_vec);

    let sas_hex = hex::encode_upper(&*sas_vec);
    let sas = format!("{}-{}-{}", &sas_hex[0..4], &sas_hex[4..8], &sas_hex[8..12]);
    (k_c2s, k_s2c, sas)
}

fn nonce_determinista(dir: u8, seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0] = dir;
    n[4..12].copy_from_slice(&seq.to_be_bytes());
    n
}

fn aad_trama(sala_id: &str, sid: &str, dir: u8, seq: u64) -> Vec<u8> {
    let dir_s = if dir == DIR_C2S { "c2s" } else { "s2c" };
    format!("{PROTOCOLO_PQ}|{sala_id}|{sid}|{dir_s}|{seq}").into_bytes()
}

pub fn aead_sellar(key: &[u8; 32], dir: u8, seq: u64, aad: &[u8], texto_plano: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "Llave AES inválida".to_string())?;
    let n_bytes = nonce_determinista(dir, seq);
    let nonce = Nonce::from(n_bytes);
    cipher
        .encrypt(&nonce, Payload { msg: texto_plano, aad })
        .map_err(|_| "Fallo al cifrar trama AES-256-GCM".to_string())
}

pub fn aead_abrir(key: &[u8; 32], dir: u8, seq: u64, aad: &[u8], cifrado: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "Llave AES inválida".to_string())?;
    let n_bytes = nonce_determinista(dir, seq);
    let nonce = Nonce::from(n_bytes);
    cipher
        .decrypt(&nonce, Payload { msg: cifrado, aad })
        .map_err(|_| "Autenticación criptográfica rechazada (llave incorrecta o trama alterada)".to_string())
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SolicitudHelloPq {
    pub ts_ms: u64,
    pub cnonce_b64: String,
    pub mac_b64: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct HelloPublicoPq {
    pub protocolo: String,
    pub sala_id: String,
    pub epoch: u64,
    pub mlkem768_ek_b64: String,
    pub x25519_pk_b64: String,
    pub challenge_b64: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SolicitudHandshakePq {
    pub challenge_b64: String,
    pub client_x25519_pk_b64: String,
    pub kem_ct_b64: String,
    pub prueba_c2s_b64: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct RespuestaHandshakePq {
    pub sid: String,
    pub bienvenida_s2c_b64: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SobreCifradoPq {
    pub sid: String,
    pub seq: u64,
    pub ct_b64: String,
}

#[derive(Default, Debug)]
struct VentanaAntiReplay64 {
    max_seq: u64,
    bitmap: u64,
}

impl VentanaAntiReplay64 {
    fn prevalidar(&self, seq: u64) -> Result<(), &'static str> {
        if seq == 0 {
            return Err("Trama con secuencia 0 reservada al handshake");
        }
        if seq > self.max_seq {
            return Ok(());
        }
        let diff = self.max_seq - seq;
        if diff >= 64 {
            return Err("Trama expirada fuera de ventana anti-replay (64)");
        }
        if ((self.bitmap >> diff) & 1) == 1 {
            return Err("Trama duplicada bloqueada (anti-replay)");
        }
        Ok(())
    }

    fn registrar_autenticada(&mut self, seq: u64) {
        if seq > self.max_seq {
            let salto = seq - self.max_seq;
            if salto >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << salto) | 1;
            }
            self.max_seq = seq;
        } else {
            let diff = self.max_seq - seq;
            if diff < 64 {
                self.bitmap |= 1u64 << diff;
            }
        }
    }
}

pub struct SesionCifradaPq {
    pub sala_id: String,
    pub sid: String,
    pub sas: String,
    pub es_servidor: bool,
    pub alias_remoto: String,
    pub cliente_tipo: String,
    k_c2s: Zeroizing<[u8; 32]>,
    k_s2c: Zeroizing<[u8; 32]>,
    tx_seq: Mutex<u64>,
    rx_ventana: Mutex<VentanaAntiReplay64>,
    actividad: Mutex<Instant>,
}

impl SesionCifradaPq {
    #[allow(clippy::too_many_arguments)]
    pub fn nueva(
        sala_id: String,
        sid: String,
        sas: String,
        es_servidor: bool,
        alias_remoto: String,
        cliente_tipo: String,
        k_c2s: Zeroizing<[u8; 32]>,
        k_s2c: Zeroizing<[u8; 32]>,
    ) -> Self {
        Self {
            sala_id,
            sid,
            sas,
            es_servidor,
            alias_remoto,
            cliente_tipo,
            k_c2s,
            k_s2c,
            tx_seq: Mutex::new(0),
            rx_ventana: Mutex::new(VentanaAntiReplay64::default()),
            actividad: Mutex::new(Instant::now()),
        }
    }

    pub fn ultima_actividad(&self) -> Instant {
        *self.actividad.lock().unwrap()
    }

    pub fn sellar_json(&self, payload: &serde_json::Value) -> Result<SobreCifradoPq, String> {
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let seq = {
            let mut g = self.tx_seq.lock().unwrap();
            *g = g.checked_add(1).ok_or("Secuencia agotada; reconecta la sesión")?;
            *g
        };
        let (dir, key) = if self.es_servidor {
            (DIR_S2C, &*self.k_s2c)
        } else {
            (DIR_C2S, &*self.k_c2s)
        };
        let aad = aad_trama(&self.sala_id, &self.sid, dir, seq);
        let ct = aead_sellar(key, dir, seq, &aad, &bytes)?;
        *self.actividad.lock().unwrap() = Instant::now();
        Ok(SobreCifradoPq {
            sid: self.sid.clone(),
            seq,
            ct_b64: b64url_encode(&ct),
        })
    }

    pub fn abrir_json(&self, sobre: &SobreCifradoPq) -> Result<serde_json::Value, String> {
        if !ct_eq(sobre.sid.as_bytes(), self.sid.as_bytes()) {
            return Err("ID de sesión inválido".into());
        }
        let ct = b64url_decode(&sobre.ct_b64)?;
        let (dir, key) = if self.es_servidor {
            (DIR_C2S, &*self.k_c2s)
        } else {
            (DIR_S2C, &*self.k_s2c)
        };
        {
            let rx_guard = self.rx_ventana.lock().unwrap();
            rx_guard.prevalidar(sobre.seq)?;
        }
        let aad = aad_trama(&self.sala_id, &self.sid, dir, sobre.seq);
        let pt = Zeroizing::new(aead_abrir(key, dir, sobre.seq, &aad, &ct)?);
        {
            let mut rx_guard = self.rx_ventana.lock().unwrap();
            rx_guard.prevalidar(sobre.seq)?;
            rx_guard.registrar_autenticada(sobre.seq);
        }
        *self.actividad.lock().unwrap() = Instant::now();
        serde_json::from_slice(&pt).map_err(|_| "JSON descifrado malformado".to_string())
    }
}

struct EfimeroHandshakeHost {
    challenge: [u8; 32],
    ek_bytes: [u8; 1184],
    dk: ml_kem_768::DecapsKey,
    x_sk: X25519Secret,
    x_pk: X25519Public,
    creado: Instant,
}

pub struct IdentidadHostPq {
    pub sala_id: String,
    pub epoch: u64,
    psk: Zeroizing<[u8; 32]>,
    k_hello: Zeroizing<[u8; 32]>,
    secreto_challenge: Zeroizing<[u8; 32]>,
    huella_epoch: String,
    nonces_hello: Mutex<HashMap<String, Instant>>,
    efimeros: Mutex<HashMap<String, EfimeroHandshakeHost>>,
}

impl IdentidadHostPq {
    pub fn generar(sala_id: &str, epoch: u64, psk_raw: &[u8; 32]) -> Result<Self, String> {
        let mut psk = Zeroizing::new([0u8; 32]);
        psk.copy_from_slice(psk_raw);
        let k_hello = derivar_llave_hello_gate(sala_id, &psk);
        let secreto_challenge = Zeroizing::new(csprng_bytes::<32>()?);
        let badge_info = format!("indeev-pq-v1/room-badge-id|{epoch}");
        let badge_bytes = hkdf_sha256_32(sala_id.as_bytes(), psk.as_slice(), badge_info.as_bytes());
        let hex_u = hex::encode_upper(&badge_bytes[0..4]);
        let huella_epoch = format!("{}-{}", &hex_u[0..4], &hex_u[4..8]);
        Ok(Self {
            sala_id: sala_id.to_owned(),
            epoch,
            psk,
            k_hello,
            secreto_challenge,
            huella_epoch,
            nonces_hello: Mutex::new(HashMap::new()),
            efimeros: Mutex::new(HashMap::new()),
        })
    }

    pub fn psk_b64url(&self) -> String {
        b64url_encode(&*self.psk)
    }

    pub fn huella_llave_publica(&self) -> String {
        self.huella_epoch.clone()
    }

    fn firmar_challenge(&self) -> Result<[u8; 32], String> {
        let nonce16 = csprng_bytes::<16>()?;
        let ts_ms = unix_ms_ahora().to_be_bytes();
        let mut msg = [0u8; 24];
        msg[0..16].copy_from_slice(&nonce16);
        msg[16..24].copy_from_slice(&ts_ms);
        let tag = hmac_sha256_bytes(self.secreto_challenge.as_slice(), &msg);
        let mut ch = [0u8; 32];
        ch[0..24].copy_from_slice(&msg);
        ch[24..32].copy_from_slice(&tag[0..8]);
        Ok(ch)
    }

    fn verificar_firma_challenge(&self, ch: &[u8; 32]) -> bool {
        let tag = hmac_sha256_bytes(self.secreto_challenge.as_slice(), &ch[0..24]);
        ct_eq(&ch[24..32], &tag[0..8])
    }

    pub fn emitir_hello_autenticado(&self, req: &SolicitudHelloPq) -> Result<HelloPublicoPq, String> {
        let cnonce_trim = req.cnonce_b64.trim();
        let cnonce_bytes = b64url_decode(cnonce_trim)?;
        if !(16..=32).contains(&cnonce_bytes.len()) {
            return Err("Nonce de hello inválido".into());
        }
        let mac_recibido = b64url_decode(&req.mac_b64)?;
        if mac_recibido.len() != 32 {
            return Err("Autenticador MAC de hello inválido".into());
        }
        let ahora_ms = unix_ms_ahora();
        if ahora_ms.abs_diff(req.ts_ms) > HELLO_SKEW_MAX_MS {
            return Err("Marca de tiempo de hello fuera de ventana (verifica el reloj del sistema)".into());
        }

        let msg = mensaje_mac_hello(&self.sala_id, req.ts_ms, cnonce_trim);
        let esperado = hmac_sha256_bytes(self.k_hello.as_slice(), &msg);
        if !ct_eq(&mac_recibido, &esperado) {
            return Err("Autenticación criptográfica de enlace rechazada en /hello".into());
        }

        {
            let mut nonces = self.nonces_hello.lock().unwrap();
            let ahora_inst = Instant::now();
            nonces.retain(|_, ts| ahora_inst.duration_since(*ts) < HELLO_NONCE_TTL);
            if nonces.contains_key(cnonce_trim) {
                return Err("Solicitud /hello duplicada bloqueada (anti-replay)".into());
            }
            if nonces.len() >= MAX_NONCES_HELLO {
                if let Some(viejo) = nonces.iter().min_by_key(|(_, ts)| *ts).map(|(k, _)| k.clone()) {
                    nonces.remove(&viejo);
                }
            }
            nonces.insert(cnonce_trim.to_owned(), ahora_inst);
        }

        let (ek, dk) = ml_kem_768::KG::try_keygen().map_err(|e| format!("ML-KEM-768 keygen falló: {e}"))?;
        let ek_bytes = ek.into_bytes();
        let x_seed = Zeroizing::new(csprng_bytes::<32>()?);
        let x_sk = X25519Secret::from(*x_seed);
        let x_pk = X25519Public::from(&x_sk);
        let x_pk_bytes = *x_pk.as_bytes();

        let ch = self.firmar_challenge()?;
        let ch_b64 = b64url_encode(&ch);
        {
            let mut map = self.efimeros.lock().unwrap();
            let ahora = Instant::now();
            map.retain(|_, ef| ahora.duration_since(ef.creado) < CHALLENGE_TTL);
            if map.len() >= MAX_EFIMEROS_AUTENTICADOS {
                if let Some(vieja) = map
                    .iter()
                    .min_by_key(|(_, ef)| ef.creado)
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&vieja);
                }
            }
            map.insert(
                ch_b64.clone(),
                EfimeroHandshakeHost {
                    challenge: ch,
                    ek_bytes,
                    dk,
                    x_sk,
                    x_pk,
                    creado: ahora,
                },
            );
        }

        Ok(HelloPublicoPq {
            protocolo: PROTOCOLO_PQ.to_owned(),
            sala_id: self.sala_id.clone(),
            epoch: self.epoch,
            mlkem768_ek_b64: b64url_encode(&ek_bytes),
            x25519_pk_b64: b64url_encode(&x_pk_bytes),
            challenge_b64: ch_b64,
        })
    }

    pub fn aceptar_handshake(
        &self,
        req: &SolicitudHandshakePq,
        bienvenida_json: &serde_json::Value,
    ) -> Result<(SesionCifradaPq, RespuestaHandshakePq), String> {
        let ch_trim = req.challenge_b64.trim();
        let ch_raw = b64url_decode(ch_trim)?;
        let ch_arr: [u8; 32] = ch_raw.try_into().map_err(|_| "Challenge con longitud inválida")?;
        if !self.verificar_firma_challenge(&ch_arr) {
            return Err("Challenge inválido o no emitido por esta instancia".into());
        }

        let efimero = {
            let mut map = self.efimeros.lock().unwrap();
            let ef = map
                .remove(ch_trim)
                .ok_or("Challenge expirado o ya utilizado; recarga la conexión")?;
            if ef.creado.elapsed() > CHALLENGE_TTL {
                return Err("Challenge expirado".into());
            }
            ef
        };

        let c_xpk_vec = b64url_decode(&req.client_x25519_pk_b64)?;
        let c_xpk_arr: [u8; 32] = c_xpk_vec
            .try_into()
            .map_err(|_| "Llave pública X25519 del cliente inválida")?;
        let c_xpk = X25519Public::from(c_xpk_arr);

        let kem_ct_vec = b64url_decode(&req.kem_ct_b64)?;
        let kem_ct_arr: [u8; 1088] = kem_ct_vec
            .as_slice()
            .try_into()
            .map_err(|_| "Ciphertext ML-KEM-768 con longitud inválida")?;
        let kem_ct = ml_kem_768::CipherText::try_from_bytes(kem_ct_arr)
            .map_err(|_| "Ciphertext ML-KEM-768 malformado")?;

        let ss_mlkem = Zeroizing::new(
            efimero
                .dk
                .try_decaps(&kem_ct)
                .map_err(|_| "Fallo al decapsular ML-KEM-768")?
                .into_bytes(),
        );
        let ss_x25519 = Zeroizing::new(efimero.x_sk.diffie_hellman(&c_xpk).to_bytes());
        if ss_x25519.iter().all(|&b| b == 0) {
            return Err("Punto X25519 de bajo orden rechazado".into());
        }

        let th = construir_transcript_hash(
            &self.sala_id,
            self.epoch,
            &efimero.challenge,
            &efimero.ek_bytes,
            efimero.x_pk.as_bytes(),
            &c_xpk_arr,
            &kem_ct_arr,
        );
        drop(efimero);

        let (k_c2s, k_s2c, sas) = derivar_material_sesion(&ss_mlkem, &ss_x25519, &self.psk, &th);
        drop(ss_mlkem);
        drop(ss_x25519);

        let prueba_ct = b64url_decode(&req.prueba_c2s_b64)?;
        let aad_hs_c2s = format!("{PROTOCOLO_PQ}|hs-c2s|{}|{ch_trim}", self.sala_id);
        let prueba_pt = Zeroizing::new(aead_abrir(&k_c2s, DIR_C2S, 0, aad_hs_c2s.as_bytes(), &prueba_ct)?);
        let info_cli: serde_json::Value =
            serde_json::from_slice(&prueba_pt).map_err(|_| "Prueba de cliente malformada")?;
        let ch_en_prueba = info_cli["challenge_b64"].as_str().unwrap_or("");
        if !ct_eq(ch_en_prueba.as_bytes(), ch_trim.as_bytes()) {
            return Err("Challenge en prueba criptográfica no coincide".into());
        }

        let alias_remoto = info_cli["alias"]
            .as_str()
            .unwrap_or("Invitado")
            .trim()
            .chars()
            .take(48)
            .collect::<String>();
        let alias_remoto = if alias_remoto.is_empty() { "Invitado".into() } else { alias_remoto };
        let cliente_tipo = info_cli["cliente"]
            .as_str()
            .unwrap_or("web")
            .chars()
            .take(24)
            .collect::<String>();

        let sid_bytes = csprng_bytes::<16>()?;
        let sid = format!("s_{}", hex::encode(sid_bytes));
        let mut payload_bv = bienvenida_json.clone();
        if let Some(obj) = payload_bv.as_object_mut() {
            obj.insert("sas".into(), serde_json::Value::String(sas.clone()));
            obj.insert("sid".into(), serde_json::Value::String(sid.clone()));
        }
        let bv_bytes = Zeroizing::new(serde_json::to_vec(&payload_bv).map_err(|e| e.to_string())?);
        let aad_hs_s2c = format!("{PROTOCOLO_PQ}|hs-s2c|{}|{ch_trim}|{sid}", self.sala_id);
        let bv_ct = aead_sellar(&k_s2c, DIR_S2C, 0, aad_hs_s2c.as_bytes(), &bv_bytes)?;

        let sesion = SesionCifradaPq::nueva(
            self.sala_id.clone(),
            sid.clone(),
            sas,
            true,
            alias_remoto,
            cliente_tipo,
            k_c2s,
            k_s2c,
        );
        let resp = RespuestaHandshakePq {
            sid,
            bienvenida_s2c_b64: b64url_encode(&bv_ct),
        };
        Ok((sesion, resp))
    }
}

pub fn crear_solicitud_hello_cliente(sala_id: &str, psk: &[u8; 32]) -> Result<SolicitudHelloPq, String> {
    let ts_ms = unix_ms_ahora();
    let cnonce = csprng_bytes::<16>()?;
    let cnonce_b64 = b64url_encode(&cnonce);
    let k_hello = derivar_llave_hello_gate(sala_id, psk);
    let msg = mensaje_mac_hello(sala_id, ts_ms, &cnonce_b64);
    let mac = hmac_sha256_bytes(k_hello.as_slice(), &msg);
    Ok(SolicitudHelloPq {
        ts_ms,
        cnonce_b64,
        mac_b64: b64url_encode(&mac),
    })
}

pub struct EstadoClienteHandshakePq {
    sala_id: String,
    challenge_b64: String,
    k_c2s: Zeroizing<[u8; 32]>,
    k_s2c: Zeroizing<[u8; 32]>,
    sas: String,
}

pub fn preparar_handshake_cliente(
    hello: &HelloPublicoPq,
    psk: &[u8; 32],
    expected_epoch: Option<u64>,
    alias: &str,
    cliente: &str,
) -> Result<(SolicitudHandshakePq, EstadoClienteHandshakePq), String> {
    if hello.protocolo != PROTOCOLO_PQ {
        return Err(format!("Protocolo incompatible: {}", hello.protocolo));
    }
    if let Some(ep) = expected_epoch {
        if hello.epoch != ep {
            return Err(format!(
                "Epoch de sala no coincide (esperado {ep}, recibido {}): el enlace fue rotado o alterado",
                hello.epoch
            ));
        }
    }
    let ch_trim = hello.challenge_b64.trim();
    let ch_vec = b64url_decode(ch_trim)?;
    let challenge: [u8; 32] = ch_vec.try_into().map_err(|_| "Challenge inválido en hello")?;

    let ek_vec = b64url_decode(&hello.mlkem768_ek_b64)?;
    let ek_arr: [u8; 1184] = ek_vec
        .as_slice()
        .try_into()
        .map_err(|_| "Llave ML-KEM-768 del host inválida")?;
    let host_ek = ml_kem_768::EncapsKey::try_from_bytes(ek_arr)
        .map_err(|_| "Llave ML-KEM-768 del host fuera de rango FIPS 203")?;

    let host_xpk_vec = b64url_decode(&hello.x25519_pk_b64)?;
    let host_xpk_arr: [u8; 32] = host_xpk_vec
        .try_into()
        .map_err(|_| "Llave X25519 del host inválida")?;
    let host_xpk = X25519Public::from(host_xpk_arr);

    let (ssk, kem_ct) = host_ek
        .try_encaps()
        .map_err(|e| format!("Fallo encapsulando ML-KEM-768: {e}"))?;
    let ss_mlkem = Zeroizing::new(ssk.into_bytes());
    let kem_ct_arr = kem_ct.into_bytes();

    let c_seed = Zeroizing::new(csprng_bytes::<32>()?);
    let c_xsk = X25519Secret::from(*c_seed);
    let c_xpk = X25519Public::from(&c_xsk);
    let c_xpk_arr = c_xpk.to_bytes();
    let ss_x25519 = Zeroizing::new(c_xsk.diffie_hellman(&host_xpk).to_bytes());
    drop(c_xsk);
    if ss_x25519.iter().all(|&b| b == 0) {
        return Err("Punto X25519 del servidor rechazado".into());
    }

    let th = construir_transcript_hash(
        &hello.sala_id,
        hello.epoch,
        &challenge,
        &ek_arr,
        &host_xpk_arr,
        &c_xpk_arr,
        &kem_ct_arr,
    );
    let (k_c2s, k_s2c, sas) = derivar_material_sesion(&ss_mlkem, &ss_x25519, psk, &th);
    drop(ss_mlkem);
    drop(ss_x25519);

    let prueba_json = serde_json::json!({
        "challenge_b64": ch_trim,
        "alias": alias,
        "cliente": cliente,
    });
    let aad_hs_c2s = format!("{PROTOCOLO_PQ}|hs-c2s|{}|{ch_trim}", hello.sala_id);
    let prueba_bytes = Zeroizing::new(serde_json::to_vec(&prueba_json).map_err(|e| e.to_string())?);
    let prueba_ct = aead_sellar(&k_c2s, DIR_C2S, 0, aad_hs_c2s.as_bytes(), &prueba_bytes)?;

    let req = SolicitudHandshakePq {
        challenge_b64: ch_trim.to_owned(),
        client_x25519_pk_b64: b64url_encode(&c_xpk_arr),
        kem_ct_b64: b64url_encode(&kem_ct_arr),
        prueba_c2s_b64: b64url_encode(&prueba_ct),
    };
    let st = EstadoClienteHandshakePq {
        sala_id: hello.sala_id.clone(),
        challenge_b64: ch_trim.to_owned(),
        k_c2s,
        k_s2c,
        sas,
    };
    Ok((req, st))
}

pub fn finalizar_handshake_cliente(
    st: EstadoClienteHandshakePq,
    resp: &RespuestaHandshakePq,
) -> Result<(SesionCifradaPq, serde_json::Value), String> {
    let bv_ct = b64url_decode(&resp.bienvenida_s2c_b64)?;
    let aad_hs_s2c = format!(
        "{PROTOCOLO_PQ}|hs-s2c|{}|{}|{}",
        st.sala_id, st.challenge_b64, resp.sid
    );
    let bv_pt = Zeroizing::new(aead_abrir(&st.k_s2c, DIR_S2C, 0, aad_hs_s2c.as_bytes(), &bv_ct)?);
    let bienvenida: serde_json::Value =
        serde_json::from_slice(&bv_pt).map_err(|_| "Bienvenida descifrada inválida")?;

    let bv_sid = bienvenida["sid"]
        .as_str()
        .ok_or("Bienvenida cifrada sin sid verificable")?;
    let bv_sas = bienvenida["sas"]
        .as_str()
        .ok_or("Bienvenida cifrada sin huella SAS verificable")?;
    if !ct_eq(bv_sid.as_bytes(), resp.sid.as_bytes()) {
        return Err("Inconsistencia criptográfica en sid de bienvenida".into());
    }
    if !ct_eq(bv_sas.as_bytes(), st.sas.as_bytes()) {
        return Err("Huella SAS del servidor no coincide con el transcript local".into());
    }

    let ses = SesionCifradaPq::nueva(
        st.sala_id,
        resp.sid.clone(),
        st.sas,
        false,
        "Host".into(),
        "indeev-code".into(),
        st.k_c2s,
        st.k_s2c,
    );
    Ok((ses, bienvenida))
}

#[derive(Clone, Debug)]
pub struct EnlaceSalaParseado {
    pub url_base_sala: String,
    pub sala_id: String,
    pub psk: Zeroizing<[u8; 32]>,
    pub epoch: Option<u64>,
    pub es_http_loopback: bool,
}

pub(crate) fn ip_es_privada_o_reservada(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || o[0] == 0
        }
        IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00
                || (seg0 & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|v4| ip_es_privada_o_reservada(IpAddr::V4(v4)))
        }
    }
}

pub fn parsear_enlace_sala_con_opciones(
    enlace_raw: &str,
    permitir_http_loopback: bool,
) -> Result<EnlaceSalaParseado, String> {
    let limpio = enlace_raw.trim();
    if limpio.is_empty() {
        return Err("Pega un enlace de sala compartida válido".into());
    }
    if limpio.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err("El enlace contiene caracteres de control o espacios inválidos".into());
    }

    let (antes_hash, frag) = limpio
        .split_once('#')
        .ok_or("Al enlace le falta la llave cifrada (#k=...). Asegúrate de copiar el enlace completo.")?;

    let mut psk_b64: Option<String> = None;
    let mut epoch: Option<u64> = None;
    for par in frag.split('&') {
        if let Some((k, v)) = par.split_once('=') {
            match k.trim() {
                "k" => psk_b64 = Some(v.trim().to_owned()),
                "e" => {
                    let ep = v
                        .trim()
                        .parse::<u64>()
                        .map_err(|_| "Parámetro de epoch (#e=) inválido en el enlace")?;
                    if ep == 0 {
                        return Err("Parámetro de epoch (#e=) inválido".into());
                    }
                    epoch = Some(ep);
                }
                _ => {}
            }
        }
    }
    let psk_str = psk_b64.ok_or("Falta el parámetro criptográfico #k= en el enlace")?;
    let psk_vec = Zeroizing::new(b64url_decode(&psk_str)?);
    if psk_vec.len() != 32 {
        return Err("La llave #k= del enlace no tiene 256 bits válidos".into());
    }
    let mut psk = Zeroizing::new([0u8; 32]);
    psk.copy_from_slice(&psk_vec);

    let url_http = if let Some(rest) = antes_hash.strip_prefix("indeev://sala") {
        let qs = rest.trim_start_matches('/').trim_start_matches('?');
        let mut u_dec: Option<String> = None;
        for par in qs.split('&') {
            if let Some((k, v)) = par.split_once('=') {
                if k == "u" {
                    u_dec = Some(percent_decode_simple(v));
                }
            }
        }
        u_dec.ok_or("Enlace indeev://sala sin parámetro u=")?
    } else {
        antes_hash.to_owned()
    };

    if url_http.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err("URL base de sala malformada".into());
    }
    if url_http.contains('?') || url_http.contains('#') {
        return Err("La URL base de la sala no admite parámetros de query adicionales".into());
    }

    let (es_https, resto_esquema) = if let Some(r) = url_http.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url_http.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("El enlace de sala debe usar https:// (o indeev://sala)".into());
    };

    let sin_barra_final = resto_esquema.trim_end_matches('/');
    let (authority, path) = sin_barra_final
        .split_once('/')
        .ok_or("El enlace no contiene una ruta /s/<sala_id>")?;

    if authority.is_empty() || authority.contains('@') || authority.contains('%') {
        return Err("Credenciales embebidas, zona IPv6 o autoridad inválida bloqueadas por seguridad".into());
    }

    let es_ipv6_corchetes = authority.starts_with('[');
    let (host_str, port_opt): (&str, Option<u16>) = if es_ipv6_corchetes {
        let end_b = authority
            .find(']')
            .ok_or("Dirección IPv6 malformada en enlace")?;
        let h = &authority[1..end_b];
        let rest_p = &authority[end_b + 1..];
        let p = if let Some(ps) = rest_p.strip_prefix(':') {
            Some(ps.parse::<u16>().map_err(|_| "Puerto inválido en enlace")?)
        } else if rest_p.is_empty() {
            None
        } else {
            return Err("Autoridad IPv6 inválida en enlace".into());
        };
        (h, p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps.parse::<u16>().map_err(|_| "Puerto inválido en enlace")?;
        (h, Some(p))
    } else {
        (authority, None)
    };

    let host_low = host_str.trim_end_matches('.').to_ascii_lowercase();
    if host_low.is_empty()
        || host_low == "metadata.google.internal"
        || host_low == "metadata"
        || host_low.ends_with(".internal")
        || host_low.ends_with(".local")
        || host_low.ends_with(".lan")
        || host_low.ends_with(".home")
        || host_low.ends_with(".arpa")
        || host_low.ends_with(".corp")
        || host_low.ends_with(".localdomain")
    {
        return Err("Host interno o de metadatos bloqueado por protección anti-SSRF".into());
    }

    let ip_literal: Option<IpAddr> = if es_ipv6_corchetes {
        let v6 = host_low
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| "Dirección IPv6 literal inválida en enlace")?;
        Some(IpAddr::V6(v6))
    } else if let Ok(v4) = host_low.parse::<std::net::Ipv4Addr>() {
        Some(IpAddr::V4(v4))
    } else {
        if host_low != "localhost" {
            if !host_low
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
            {
                return Err("Caracteres inválidos en el dominio del enlace".into());
            }
            let labels: Vec<&str> = host_low.split('.').collect();
            if labels.len() < 2
                || labels
                    .iter()
                    .any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-'))
            {
                return Err("Dominio inválido en el enlace de sala".into());
            }
            let tld = *labels.last().unwrap();
            if !(2..=24).contains(&tld.len()) || !tld.chars().all(|c| c.is_ascii_lowercase()) {
                return Err("Formato de host o IP no canónica bloqueado por protección anti-SSRF".into());
            }
        }
        None
    };

    let es_loopback_host = host_low == "127.0.0.1" || host_low == "localhost";
    let mut es_http_loopback = false;

    if !es_https {
        if !es_loopback_host {
            return Err("Por seguridad sólo se permiten enlaces https:// (http:// está restringido exclusivamente a 127.0.0.1 en desarrollo local)".into());
        }
        if !permitir_http_loopback {
            return Err("El enlace usa http://127.0.0.1 local: activa la confirmación de loopback local para conectarte.".into());
        }
        let p = port_opt.ok_or("Enlace http:// local requiere puerto explícito (>= 1024)")?;
        if p < 1024 {
            return Err("Puerto privilegiado (< 1024) bloqueado en loopback".into());
        }
        es_http_loopback = true;
    } else {
        if es_loopback_host || host_low.ends_with(".localhost") {
            return Err("Host loopback sobre https:// bloqueado por protección anti-SSRF".into());
        }
        if let Some(ip) = ip_literal {
            if ip_es_privada_o_reservada(ip) {
                return Err("Dirección IP privada, link-local o de metadatos bloqueada por anti-SSRF".into());
            }
        }
        if let Some(p) = port_opt {
            if p != 443 && p < 1024 {
                return Err("Puerto privilegiado no estándar bloqueado".into());
            }
        }
    }

    let sala_id = path
        .strip_prefix("s/")
        .ok_or("La ruta del enlace debe ser exactamente /s/<sala_id>")?;
    if !(6..=64).contains(&sala_id.len())
        || !sala_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Identificador de sala inválido en el enlace".into());
    }

    let scheme = if es_https { "https" } else { "http" };
    let url_normalizada = format!("{scheme}://{authority}/s/{sala_id}");

    Ok(EnlaceSalaParseado {
        url_base_sala: url_normalizada,
        sala_id: sala_id.to_owned(),
        psk,
        epoch,
        es_http_loopback,
    })
}

pub fn parsear_enlace_sala(enlace_raw: &str) -> Result<EnlaceSalaParseado, String> {
    parsear_enlace_sala_con_opciones(enlace_raw, false)
}

fn percent_decode_simple(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hx) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hx, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub const JS_CLIENTE_CRIPTO_PQ: &str = r#"
const IndeevPQ = (() => {
  const PROTOCOLO = 'indeev-pq-v1';

  /* --- Base64URL y comparación en tiempo constante --- */
  function b64uEnc(bytes) {
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
  }
  function b64uDec(str) {
    let s = String(str || '').trim().replace(/-/g, '+').replace(/_/g, '/');
    while (s.length % 4) s += '=';
    const bin = atob(s);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }
  function ctEqStr(a, b) {
    const sa = String(a ?? ''), sb = String(b ?? '');
    const ba = new TextEncoder().encode(sa);
    const bb = new TextEncoder().encode(sb);
    let diff = ba.length ^ bb.length;
    const maxL = Math.max(ba.length, bb.length);
    for (let i = 0; i < maxL; i++) {
      diff |= (ba[i] || 0) ^ (bb[i] || 0);
    }
    return diff === 0;
  }
  function concatBytes(...arrs) {
    const total = arrs.reduce((a, b) => a + b.length, 0);
    const out = new Uint8Array(total);
    let off = 0;
    for (const a of arrs) { out.set(a, off); off += a.length; }
    return out;
  }
  function u32be(n) {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setUint32(0, n >>> 0, false);
    return b;
  }
  function u64be(n) {
    const b = new Uint8Array(8);
    const dv = new DataView(b.buffer);
    const big = BigInt(n);
    dv.setUint32(0, Number((big >> 32n) & 0xffffffffn), false);
    dv.setUint32(4, Number(big & 0xffffffffn), false);
    return b;
  }

  /* --- WebCrypto SHA-256, HKDF-SHA256, HMAC-SHA256 y AES-256-GCM no extraíble --- */
  async function sha256(bytes) {
    return new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  }
  async function hkdfExpand(salt, ikm, infoStr, lenBytes) {
    const keyMat = await crypto.subtle.importKey('raw', ikm, 'HKDF', false, ['deriveBits']);
    const bits = await crypto.subtle.deriveBits(
      { name: 'HKDF', hash: 'SHA-256', salt, info: new TextEncoder().encode(infoStr) },
      keyMat,
      lenBytes * 8
    );
    return new Uint8Array(bits);
  }
  function nonceDet(dirByte, seq) {
    const n = new Uint8Array(12);
    n[0] = dirByte;
    n.set(u64be(seq), 4);
    return n;
  }
  async function aesSealKey(cryptoKey, dirByte, seq, aadStr, plainObj) {
    const pt = new TextEncoder().encode(JSON.stringify(plainObj));
    const ct = await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: nonceDet(dirByte, seq), additionalData: new TextEncoder().encode(aadStr) },
      cryptoKey,
      pt
    );
    return new Uint8Array(ct);
  }
  async function aesOpenKey(cryptoKey, dirByte, seq, aadStr, ctBytes) {
    const pt = await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: nonceDet(dirByte, seq), additionalData: new TextEncoder().encode(aadStr) },
      cryptoKey,
      ctBytes
    );
    return JSON.parse(new TextDecoder().decode(pt));
  }

  /* Compuerta autenticada `/hello` (demuestra posesión de #k= sin revelarlo) */
  async function crearSolicitudHello(salaId, pskB64u) {
    const psk = b64uDec(pskB64u);
    if (psk.length !== 32) throw new Error('Llave #k= inválida (se requieren 256 bits)');
    const kHelloRaw = await hkdfExpand(new TextEncoder().encode(salaId), psk, 'indeev-pq-v1/hello-gate', 32);
    psk.fill(0);
    const hmacKey = await crypto.subtle.importKey(
      'raw',
      kHelloRaw,
      { name: 'HMAC', hash: 'SHA-256' },
      false,
      ['sign']
    );
    kHelloRaw.fill(0);
    const ts_ms = Date.now();
    const cnonce_b64 = b64uEnc(crypto.getRandomValues(new Uint8Array(16)));
    const msg = `${PROTOCOLO}|hello|${salaId}|${ts_ms}|${cnonce_b64}`;
    const sig = new Uint8Array(await crypto.subtle.sign('HMAC', hmacKey, new TextEncoder().encode(msg)));
    return { ts_ms, cnonce_b64, mac_b64: b64uEnc(sig) };
  }

  async function conectarHandshake(intercambioPq, hello, pskB64u, expectedEpoch = null, alias = 'Invitado', cliente = 'web') {
    if (hello.protocolo !== PROTOCOLO) throw new Error('Protocolo incompatible');
    if (expectedEpoch != null && expectedEpoch !== '' && Number(hello.epoch) !== Number(expectedEpoch)) {
      throw new Error(`Epoch de sala no coincide (esperado ${expectedEpoch}, recibido ${hello.epoch})`);
    }
    const chTrim = String(hello.challenge_b64 || '').trim();
    const challenge = b64uDec(chTrim);
    if (challenge.length !== 32) throw new Error('Challenge inválido');
    const hostEk = b64uDec(hello.mlkem768_ek_b64);
    const hostXpk = b64uDec(hello.x25519_pk_b64);

    let cPk, kemCt, ikm;
    const psk = b64uDec(pskB64u);
    try {
      if (psk.length !== 32) throw new Error('Llave #k= inválida (se requieren 256 bits)');
      const material = intercambioPq(hostEk, hostXpk);
      ({ cPk, kemCt } = material);
      try {
        ikm = concatBytes(material.ssMlkem, material.ssX25519, psk);
      } finally {
        material.ssMlkem.fill(0);
        material.ssX25519.fill(0);
      }
    } finally {
      psk.fill(0);
    }

    let kC2sRaw, kS2cRaw, sasBytes, ckC2s, ckS2c;
    try {
      const salaBytes = new TextEncoder().encode(hello.sala_id);
      const transcriptHash = await sha256(concatBytes(
        new TextEncoder().encode(PROTOCOLO),
        u32be(salaBytes.length),
        salaBytes,
        u64be(hello.epoch),
        challenge,
        hostEk,
        hostXpk,
        cPk,
        kemCt
      ));
      kC2sRaw = await hkdfExpand(transcriptHash, ikm, 'indeev-pq-v1/c2s-aes256gcm', 32);
      kS2cRaw = await hkdfExpand(transcriptHash, ikm, 'indeev-pq-v1/s2c-aes256gcm', 32);
      sasBytes = await hkdfExpand(transcriptHash, ikm, 'indeev-pq-v1/sas-fingerprint', 6);
      ckC2s = await crypto.subtle.importKey('raw', kC2sRaw, 'AES-GCM', false, ['encrypt']);
      ckS2c = await crypto.subtle.importKey('raw', kS2cRaw, 'AES-GCM', false, ['decrypt']);
    } finally {
      ikm.fill(0);
      if (kC2sRaw) kC2sRaw.fill(0);
      if (kS2cRaw) kS2cRaw.fill(0);
    }

    const sasHex = Array.from(sasBytes).map((b) => b.toString(16).padStart(2, '0').toUpperCase()).join('');
    sasBytes.fill(0);
    const sas = `${sasHex.slice(0,4)}-${sasHex.slice(4,8)}-${sasHex.slice(8,12)}`;

    const aadHsC2s = `${PROTOCOLO}|hs-c2s|${hello.sala_id}|${chTrim}`;
    const pruebaCt = await aesSealKey(ckC2s, 1, 0, aadHsC2s, {
      challenge_b64: chTrim,
      alias,
      cliente,
    });

    return {
      solicitud: {
        challenge_b64: chTrim,
        client_x25519_pk_b64: b64uEnc(cPk),
        kem_ct_b64: b64uEnc(kemCt),
        prueba_c2s_b64: b64uEnc(pruebaCt),
      },
      abrirBienvenida: async (resp) => {
        if (!resp || !resp.sid || !resp.bienvenida_s2c_b64) throw new Error('Respuesta handshake incompleta');
        const aadHsS2c = `${PROTOCOLO}|hs-s2c|${hello.sala_id}|${chTrim}|${resp.sid}`;
        const bv = await aesOpenKey(ckS2c, 2, 0, aadHsS2c, b64uDec(resp.bienvenida_s2c_b64));
        if (!ctEqStr(bv?.sid, resp.sid)) throw new Error('Inconsistencia criptográfica en sid de bienvenida');
        if (!ctEqStr(bv?.sas, sas)) throw new Error('Huella SAS del servidor no coincide con el transcript local');

        let txSeq = 0;
        let rxMaxSeq = 0n;
        let rxBitmap = 0n;
        const MASK_W64 = (1n << 64n) - 1n;
        let txCola = Promise.resolve();

        return {
          sid: resp.sid,
          sas,
          bienvenida: bv,
          sellar: async (obj) => {
            txSeq += 1;
            const seqActual = txSeq;
            const aad = `${PROTOCOLO}|${hello.sala_id}|${resp.sid}|c2s|${seqActual}`;
            const ct = await aesSealKey(ckC2s, 1, seqActual, aad, obj);
            return { sid: resp.sid, seq: seqActual, ct_b64: b64uEnc(ct) };
          },
          enviarSerializado: (fnAsync) => {
            const p = txCola.then(() => fnAsync());
            txCola = p.catch(() => {});
            return p;
          },
          abrir: async (sobre) => {
            if (!sobre || !ctEqStr(sobre.sid, resp.sid)) throw new Error('Sesión no coincide');
            const seqN = Number(sobre.seq);
            if (!Number.isSafeInteger(seqN) || seqN <= 0) throw new Error('Secuencia inválida');
            const seq = BigInt(seqN);
            if (seq <= rxMaxSeq) {
              const diff = rxMaxSeq - seq;
              if (diff >= 64n) throw new Error('Trama fuera de ventana anti-replay');
              if (((rxBitmap >> diff) & 1n) === 1n) throw new Error('Replay bloqueado');
            }
            const aad = `${PROTOCOLO}|${hello.sala_id}|${resp.sid}|s2c|${seqN}`;
            const obj = await aesOpenKey(ckS2c, 2, seqN, aad, b64uDec(sobre.ct_b64));
            // Re-validar ventana post-await contra carreras concurrentes TOCTOU
            if (seq <= rxMaxSeq) {
              const diff = rxMaxSeq - seq;
              if (diff >= 64n) throw new Error('Trama fuera de ventana anti-replay');
              if (((rxBitmap >> diff) & 1n) === 1n) throw new Error('Replay bloqueado');
            }
            if (seq > rxMaxSeq) {
              const salto = seq - rxMaxSeq;
              rxBitmap = salto >= 64n ? 1n : (((rxBitmap << salto) | 1n) & MASK_W64);
              rxMaxSeq = seq;
            } else {
              const diff = rxMaxSeq - seq;
              rxBitmap |= (1n << diff);
            }
            return obj;
          },
        };
      },
    };
  }

  return {
    b64uEnc,
    b64uDec,
    crearSolicitudHello,
    conectarHandshake,
  };
})();
"#;

#[cfg(test)]
mod pruebas {
    use super::*;
    use serde_json::json;

    #[test]
    fn handshake_hibrido_pq_pfs_por_sesion_antidos_y_ventana_antireplay() {
        let psk = csprng_bytes::<32>().unwrap();
        let host = IdentidadHostPq::generar("sala_demo_01", 2, &psk).unwrap();

        let req_hello_legit = crear_solicitud_hello_cliente("sala_demo_01", &psk).unwrap();
        let hello1 = host.emitir_hello_autenticado(&req_hello_legit).unwrap();

        assert!(host.emitir_hello_autenticado(&req_hello_legit).is_err());

        let mut psk_mala = psk;
        psk_mala[0] ^= 0xaa;
        for _ in 0..100 {
            let req_mala = crear_solicitud_hello_cliente("sala_demo_01", &psk_mala).unwrap();
            assert!(host.emitir_hello_autenticado(&req_mala).is_err());
        }

        let req_hello_2 = crear_solicitud_hello_cliente("sala_demo_01", &psk).unwrap();
        let hello2 = host.emitir_hello_autenticado(&req_hello_2).unwrap();
        assert_ne!(hello1.mlkem768_ek_b64, hello2.mlkem768_ek_b64);
        assert_ne!(hello1.x25519_pk_b64, hello2.x25519_pk_b64);

        assert!(preparar_handshake_cliente(&hello1, &psk, Some(1), "Colega", "indeev-code").is_err());

        let (req, st_cli) =
            preparar_handshake_cliente(&hello1, &psk, Some(2), "Colega", "indeev-code").unwrap();
        let (ses_srv, resp_hs) = host
            .aceptar_handshake(&req, &json!({ "titulo": "Sala Pagos", "max_turnos": 30 }))
            .unwrap();

        let resp_json_plano = serde_json::to_value(&resp_hs).unwrap();
        assert!(resp_json_plano.get("sas").is_none());

        let (ses_cli, bv) = finalizar_handshake_cliente(st_cli, &resp_hs).unwrap();
        assert_eq!(ses_srv.sas, ses_cli.sas);
        assert_eq!(bv["titulo"], "Sala Pagos");
        assert_eq!(bv["sas"], ses_srv.sas);
        assert_eq!(bv["sid"], resp_hs.sid);

        assert!(host.aceptar_handshake(&req, &json!({})).is_err());

        let sobre1 = ses_cli.sellar_json(&json!({ "n": 1 })).unwrap();
        let sobre2 = ses_cli.sellar_json(&json!({ "n": 2 })).unwrap();
        let sobre3 = ses_cli.sellar_json(&json!({ "n": 3 })).unwrap();
        assert_eq!(ses_srv.abrir_json(&sobre2).unwrap()["n"], 2);
        assert_eq!(ses_srv.abrir_json(&sobre1).unwrap()["n"], 1);
        assert_eq!(ses_srv.abrir_json(&sobre3).unwrap()["n"], 3);

        assert!(ses_srv.abrir_json(&sobre1).is_err());
        assert!(ses_srv.abrir_json(&sobre2).is_err());
        assert!(ses_srv.abrir_json(&sobre3).is_err());
    }

    #[test]
    fn vector_acvp_nist_mlkem768_nativo_y_wasm() {
        let caso: serde_json::Value = serde_json::from_str(include_str!(
            "../../sala-pq-wasm/tests/acvp-mlkem768.json"
        ))
        .unwrap();
        let campo = |nombre: &str| hex::decode(caso[nombre].as_str().unwrap()).unwrap();
        let ek = ml_kem_768::EncapsKey::try_from_bytes(campo("ek").try_into().unwrap()).unwrap();
        let (ss, ct) = ek.encaps_from_seed(&campo("m").try_into().unwrap());
        assert_eq!(ct.into_bytes().as_slice(), campo("c"));
        assert_eq!(ss.into_bytes().as_slice(), campo("k"));

        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/sala-pq/probar-wasm.mjs");
        let salida = std::process::Command::new("node").arg(script).output().unwrap();
        assert!(
            salida.status.success(),
            "El módulo WASM versionado falló la prueba dirigida: {}",
            String::from_utf8_lossy(&salida.stderr)
        );
    }

    #[test]
    fn interoperabilidad_e2ee_completa_wasm_y_rust_bidireccional_y_pruebas_negativas() {
        let psk = csprng_bytes::<32>().unwrap();
        let host = IdentidadHostPq::generar("sala_e2ee_full", 4, &psk).unwrap();
        let psk_b64 = host.psk_b64url();

        let req_nativo = crear_solicitud_hello_cliente("sala_e2ee_full", &psk).unwrap();
        let hello_nativo = host.emitir_hello_autenticado(&req_nativo).unwrap();
        let (hs_nativo, estado) =
            preparar_handshake_cliente(&hello_nativo, &psk, Some(4), "Nativo", "indeev-code")
                .unwrap();
        let (host_nativo, bv_nativa) = host.aceptar_handshake(&hs_nativo, &json!({})).unwrap();
        let (cliente_nativo, _) = finalizar_handshake_cliente(estado, &bv_nativa).unwrap();

        let s_hello = format!(
            "{JS_CLIENTE_CRIPTO_PQ}\n\
             (async () => {{\n\
               const r = await IndeevPQ.crearSolicitudHello('sala_e2ee_full', {psk_b64:?});\n\
               console.log(JSON.stringify(r));\n\
             }})().catch(e => {{ console.error(e); process.exit(1); }});"
        );
        let out_h = std::process::Command::new("node").arg("-e").arg(&s_hello).output().unwrap();
        assert!(out_h.status.success(), "{}", String::from_utf8_lossy(&out_h.stderr));
        let req_hello: SolicitudHelloPq = serde_json::from_slice(&out_h.stdout).unwrap();

        let hello = host.emitir_hello_autenticado(&req_hello).unwrap();
        let hello_json = serde_json::to_string(&hello).unwrap();

        let wasm = concat!(env!("CARGO_MANIFEST_DIR"), "/sala-pq-wasm/sala-pq.wasm");
        let sri = include_str!("../../sala-pq-wasm/sala-pq.sri").trim();
        let cargador = include_str!("../../sala-pq-wasm/cliente.js");
        let node_driver = format!(
            r#"{JS_CLIENTE_CRIPTO_PQ}
            {cargador}
            const assert = require('assert');
            const readline = require('readline');
            const rl = readline.createInterface({{ input: process.stdin, terminal: false }});
            const lines = [];
            let waiter = null;
            rl.on('line', (l) => {{ if (waiter) {{ const w = waiter; waiter = null; w(l); }} else lines.push(l); }});
            const nextLine = () => lines.length ? Promise.resolve(lines.shift()) : new Promise((r) => {{ waiter = r; }});

            (async () => {{
              const hello = {hello_json};
              const wasmB64 = require('node:fs').readFileSync({wasm:?}).toString('base64');
              const motor = await cargarMotorPqWasm('data:application/wasm;base64,' + wasmB64, {sri:?});
              // Prueba negativa: epoch distinto debe rechazarse en JS
              let falloEpoch = false;
              try {{ await IndeevPQ.conectarHandshake(motor, hello, {psk_b64:?}, 99, 'Web', 'web'); }} catch (_) {{ falloEpoch = true; }}
              assert.strictEqual(falloEpoch, true, 'Epoch inválido debe fallar');

              const hs = await IndeevPQ.conectarHandshake(motor, hello, {psk_b64:?}, 4, 'ColegaWeb', 'web');
              process.stdout.write(JSON.stringify(hs.solicitud) + '\n');

              const respHs = JSON.parse(await nextLine());
              const ses = await hs.abrirBienvenida(respHs);
              assert.strictEqual(ses.bienvenida.reglas, 'Solo lectura sandbox');

              // JS sella 2 sobres c2s
              const c2s_1 = await ses.sellar({{ msg: 'uno desde JS' }});
              const c2s_2 = await ses.sellar({{ msg: 'dos desde JS' }});
              process.stdout.write(JSON.stringify({{ sas: ses.sas, c2s_1, c2s_2 }}) + '\n');

              // Recibir 2 sobres s2c de Rust y abrirlos FUERA DE ORDEN (seq 2 luego seq 1)
              const s2c = JSON.parse(await nextLine());
              const d2 = await ses.abrir(s2c.s2);
              const d1 = await ses.abrir(s2c.s1);
              assert.strictEqual(d2.resp, 'dos desde Rust');
              assert.strictEqual(d1.resp, 'uno desde Rust');

              // Pruebas negativas en JS:
              // a) Replay de s1
              let falloReplay = false;
              try {{ await ses.abrir(s2c.s1); }} catch (_) {{ falloReplay = true; }}
              assert.strictEqual(falloReplay, true, 'Replay s2c debe fallar');

              // b) Manipulación de sid (AAD mismatch)
              let falloSid = false;
              try {{ await ses.abrir({{ ...s2c.s3, sid: 's_falso' }}); }} catch (_) {{ falloSid = true; }}
              assert.strictEqual(falloSid, true, 'SID alterado debe fallar');

              // c) Manipulación de 1 bit en ct_b64 (AES-GCM tag mismatch)
              const rawCt = IndeevPQ.b64uDec(s2c.s3.ct_b64);
              rawCt[rawCt.length - 1] ^= 0x01;
              let falloTag = false;
              try {{ await ses.abrir({{ ...s2c.s3, ct_b64: IndeevPQ.b64uEnc(rawCt) }}); }} catch (_) {{ falloTag = true; }}
              assert.strictEqual(falloTag, true, 'Tag alterado debe fallar');

              // El s3 auténtico sigue abriendo limpiamente porque los fallos previos no corrompieron la ventana!
              const d3 = await ses.abrir(s2c.s3);
              assert.strictEqual(d3.resp, 'tres desde Rust');

              process.stdout.write(JSON.stringify({{ ok: true }}) + '\n');
              process.exit(0);
            }})().catch((e) => {{ console.error(e); process.exit(1); }});
            "#
        );

        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command, Stdio};

        let mut child = Command::new("node")
            .arg("-e")
            .arg(&node_driver)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn node");
        let mut child_in = child.stdin.take().unwrap();
        let mut child_out = BufReader::new(child.stdout.take().unwrap());

        let mut line1 = String::new();
        child_out.read_line(&mut line1).unwrap();
        let req_js: SolicitudHandshakePq = serde_json::from_str(&line1).unwrap();

        let (ses_srv, resp_hs) = host
            .aceptar_handshake(&req_js, &json!({ "reglas": "Solo lectura sandbox" }))
            .unwrap();
        writeln!(child_in, "{}", serde_json::to_string(&resp_hs).unwrap()).unwrap();
        child_in.flush().unwrap();

        let mut line2 = String::new();
        child_out.read_line(&mut line2).unwrap();
        let l2_val: serde_json::Value = serde_json::from_str(&line2).unwrap();
        assert_eq!(l2_val["sas"].as_str().unwrap(), ses_srv.sas);

        let c2s_1: SobreCifradoPq = serde_json::from_value(l2_val["c2s_1"].clone()).unwrap();
        let c2s_2: SobreCifradoPq = serde_json::from_value(l2_val["c2s_2"].clone()).unwrap();
        assert!(host_nativo.abrir_json(&c2s_1).is_err());
        let sobre_nativo = cliente_nativo.sellar_json(&json!({ "nativo": true })).unwrap();
        assert!(ses_srv.abrir_json(&sobre_nativo).is_err());
        assert_eq!(host_nativo.abrir_json(&sobre_nativo).unwrap()["nativo"], true);

        assert_eq!(ses_srv.abrir_json(&c2s_2).unwrap()["msg"], "dos desde JS");
        assert_eq!(ses_srv.abrir_json(&c2s_1).unwrap()["msg"], "uno desde JS");
        assert!(ses_srv.abrir_json(&c2s_1).is_err());

        let s1 = ses_srv.sellar_json(&json!({ "resp": "uno desde Rust" })).unwrap();
        let s2 = ses_srv.sellar_json(&json!({ "resp": "dos desde Rust" })).unwrap();
        let s3 = ses_srv.sellar_json(&json!({ "resp": "tres desde Rust" })).unwrap();
        writeln!(
            child_in,
            "{}",
            serde_json::to_string(&json!({ "s1": s1, "s2": s2, "s3": s3 })).unwrap()
        )
        .unwrap();
        child_in.flush().unwrap();

        let mut line3 = String::new();
        child_out.read_line(&mut line3).unwrap();
        let fin = child.wait_with_output().unwrap();
        assert!(
            fin.status.success(),
            "Node driver falló: {}",
            String::from_utf8_lossy(&fin.stderr)
        );
        let l3_val: serde_json::Value = serde_json::from_str(&line3).unwrap();
        assert_eq!(l3_val["ok"], true);
    }

    #[test]
    fn parsea_enlaces_y_bloquea_vectores_ssrf() {
        let psk = csprng_bytes::<32>().unwrap();
        let k = b64url_encode(&psk);

        let u_ok = format!("https://demo-xyz.trycloudflare.com/s/sala_abc123#k={k}&e=2");
        let p1 = parsear_enlace_sala(&u_ok).unwrap();
        assert_eq!(p1.sala_id, "sala_abc123");
        assert_eq!(*p1.psk, psk);
        assert_eq!(p1.epoch, Some(2));
        assert!(!p1.es_http_loopback);

        let u_loop = format!("indeev://sala?u=http%3A%2F%2F127.0.0.1%3A9876%2Fs%2Fsala_abc123#k={k}&e=3");
        assert!(parsear_enlace_sala(&u_loop).is_err());
        let p2 = parsear_enlace_sala_con_opciones(&u_loop, true).unwrap();
        assert_eq!(p2.url_base_sala, "http://127.0.0.1:9876/s/sala_abc123");
        assert!(p2.es_http_loopback);
        assert_eq!(p2.epoch, Some(3));

        let vectores_ssrf = [
            format!("http://169.254.169.254/latest/meta-data/s/sala_abc123#k={k}"),
            format!("https://169.254.169.254/s/sala_abc123#k={k}"),
            format!("http://100.100.100.200/s/sala_abc123#k={k}"),
            format!("http://192.168.1.25:8080/s/sala_abc123#k={k}"),
            format!("https://10.0.0.5/s/sala_abc123#k={k}"),
            format!("https://[fd00:ec2::254]/s/sala_abc123#k={k}"),
            format!("https://admin:secret@demo.trycloudflare.com/s/sala_abc123#k={k}"),
            format!("https://demo.trycloudflare.com/api/internal/s/sala_abc123#k={k}"),
            format!("http://127.0.0.1:22/s/sala_abc123#k={k}"),
            format!("https://127.0.0.1:8443/s/sala_abc123#k={k}"),
            format!("https://metadata.google.internal/s/sala_abc123#k={k}"),
            format!("https://2130706433/s/sala_abc123#k={k}"),
            format!("https://0x7f000001/s/sala_abc123#k={k}"),
            format!("https://0177.0.0.1/s/sala_abc123#k={k}"),
            format!("https://127.1/s/sala_abc123#k={k}"),
            format!("https://localhost./s/sala_abc123#k={k}"),
            format!("https://[fe80::1%25en0]/s/sala_abc123#k={k}"),
            format!("https://mi-router.local/s/sala_abc123#k={k}"),
        ];
        for v in &vectores_ssrf {
            assert!(
                parsear_enlace_sala_con_opciones(v, true).is_err(),
                "Debió bloquear vector SSRF: {v}"
            );
        }
    }

    #[test]
    fn hkdf_sha256_vectores_oficiales_rfc5869() {
        fn h(s: &str) -> Vec<u8> {
            hex::decode(s).expect("hex del vector")
        }
        let rango = |a: u8, b: u8| -> Vec<u8> { (a..=b).collect() };
        struct Caso {
            ikm: Vec<u8>,
            salt: Vec<u8>,
            info: Vec<u8>,
            l: usize,
            prk: &'static str,
            okm: &'static str,
        }
        let casos = [
            Caso {
                ikm: vec![0x0b; 22],
                salt: h("000102030405060708090a0b0c"),
                info: h("f0f1f2f3f4f5f6f7f8f9"),
                l: 42,
                prk: "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5",
                okm: "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
            },

            Caso {
                ikm: rango(0x00, 0x4f),
                salt: rango(0x60, 0xaf),
                info: rango(0xb0, 0xff),
                l: 82,
                prk: "06a6b88c5853361a06104c9ceb35b45cef760014904671014a193f40c15fc244",
                okm: "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c59045a99cac7827271cb41c65e590e09da3275600c2f09b8367793a9aca3db71cc30c58179ec3e87c14c01d5c1f3434f1d87",
            },

            Caso {
                ikm: vec![0x0b; 22],
                salt: Vec::new(),
                info: Vec::new(),
                l: 42,
                prk: "19ef24a32c717b167f33a91d6f648bdf96596776afdb6377ac434c1c293ccb04",
                okm: "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8",
            },
        ];
        for (n, c) in casos.iter().enumerate() {
            let prk = hkdf_extract(&c.salt, &c.ikm);
            assert_eq!(hex::encode(&*prk), c.prk, "PRK Test Case {}", n + 1);
            let okm = hkdf_expand(&prk, &c.info, c.l);
            assert_eq!(okm.len(), c.l);
            assert_eq!(hex::encode(&*okm), c.okm, "OKM Test Case {}", n + 1);

            assert_eq!(hex::encode(&*hkdf_sha256_32(&c.salt, &c.ikm, &c.info)), &c.okm[..64], "TC{} prefijo 32", n + 1);
        }
    }
}
