#![cfg(target_arch = "wasm32")]

use fips203::ml_kem_768::{EncapsKey, CT_LEN, EK_LEN};
use fips203::traits::{Encaps, SerDes};
use fips203::{CryptoRng, RngCore, RngError};
use std::num::NonZeroU32;
use std::sync::Mutex;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

const X_LEN: usize = 32;
const SS_LEN: usize = 32;

static INTERCAMBIO: Mutex<[u8; EK_LEN + X_LEN]> = Mutex::new([0; EK_LEN + X_LEN]);

#[link(wasm_import_module = "indeev")]
extern "C" {
    fn aleatorio(destino: *mut u8, bytes: usize) -> u32;
}

struct WebCrypto;

impl CryptoRng for WebCrypto {}

impl RngCore for WebCrypto {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = Zeroizing::new([0; 4]);
        self.fill_bytes(&mut *bytes);
        u32::from_le_bytes(*bytes)
    }

    fn next_u64(&mut self) -> u64 {
        let mut bytes = Zeroizing::new([0; 8]);
        self.fill_bytes(&mut *bytes);
        u64::from_le_bytes(*bytes)
    }

    fn fill_bytes(&mut self, destino: &mut [u8]) {
        self.try_fill_bytes(destino).expect("Web Crypto");
    }

    fn try_fill_bytes(&mut self, destino: &mut [u8]) -> Result<(), RngError> {
        let ok = unsafe { aleatorio(destino.as_mut_ptr(), destino.len()) };
        if ok != 1 {
            destino.zeroize();
            return Err(NonZeroU32::new(RngError::CUSTOM_START).unwrap().into());
        }
        Ok(())
    }
}

#[no_mangle]
extern "C" fn buffer_pq() -> *mut u8 {
    INTERCAMBIO.lock().unwrap().as_mut_ptr()
}

#[no_mangle]
extern "C" fn intercambio_pq() -> u32 {
    let mut buffer = INTERCAMBIO.lock().unwrap();
    let ek = buffer[..EK_LEN].try_into().unwrap();
    let x_pk: [u8; X_LEN] = buffer[EK_LEN..].try_into().unwrap();
    buffer.zeroize();

    let Ok(ek) = EncapsKey::try_from_bytes(ek) else {
        return 1;
    };
    let mut rng = WebCrypto;
    let mut escalar = Zeroizing::new([0; X_LEN]);
    if rng.try_fill_bytes(&mut *escalar).is_err() {
        return 3;
    }
    let x_sk = StaticSecret::from(*escalar);
    escalar.zeroize();
    let ss_x = x_sk.diffie_hellman(&PublicKey::from(x_pk));
    if !ss_x.was_contributory() {
        return 2;
    }
    let Ok((ss_kem, ct)) = ek.try_encaps_with_rng(&mut rng) else {
        return 3;
    };
    let ss_kem = Zeroizing::new(ss_kem.into_bytes());
    let (ct_out, resto) = buffer.split_at_mut(CT_LEN);
    let (pk_out, resto) = resto.split_at_mut(X_LEN);
    let (kem_out, resto) = resto.split_at_mut(SS_LEN);
    ct_out.copy_from_slice(&ct.into_bytes());
    pk_out.copy_from_slice(PublicKey::from(&x_sk).as_bytes());
    kem_out.copy_from_slice(&*ss_kem);
    resto[..SS_LEN].copy_from_slice(ss_x.as_bytes());
    0
}
