use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN},
    digest, hkdf,
    rand::{SecureRandom, SystemRandom},
};

pub const HKDF_INFO_OIDC_TX: &[u8] = b"reminders-oidc-tx-cookie-v1";
pub const HKDF_INFO_SESSION: &[u8] = b"reminders-session-cookie-v1";
pub const HKDF_INFO_API_KEY: &[u8] = b"reminders-user-api-key-v1";
const HKDF_SALT: &[u8] = b"reminders-hkdf-salt-v1";

struct KeyLen(usize);

impl hkdf::KeyType for KeyLen {
    fn len(&self) -> usize {
        self.0
    }
}

fn derive_aead_key(secret: &str, info: &[u8]) -> Result<LessSafeKey, String> {
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, HKDF_SALT);
    let prk = salt.extract(secret.as_bytes());
    let info_slice = [info];
    let okm = prk
        .expand(&info_slice, KeyLen(CHACHA20_POLY1305.key_len()))
        .map_err(|_| "HKDF expansion failed".to_string())?;
    let mut key_bytes = vec![0u8; CHACHA20_POLY1305.key_len()];
    okm.fill(&mut key_bytes)
        .map_err(|_| "HKDF key fill failed".to_string())?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key_bytes)
        .map_err(|_| "Failed to construct AEAD key".to_string())?;
    Ok(LessSafeKey::new(unbound))
}

pub fn encrypt(secret: &str, info: &[u8], aad: &[u8], plaintext: &[u8]) -> Result<String, String> {
    let key = derive_aead_key(secret, info)?;
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| "CSPRNG failure".to_string())?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);

    let mut in_out = plaintext.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(aad), &mut in_out)
        .map_err(|_| "AEAD encryption failed".to_string())?;

    let mut combined = Vec::with_capacity(NONCE_LEN + in_out.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&in_out);
    Ok(URL_SAFE_NO_PAD.encode(combined))
}

pub fn decrypt(secret: &str, info: &[u8], aad: &[u8], token: &str) -> Result<Vec<u8>, String> {
    let key = derive_aead_key(secret, info)?;
    let mut combined = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| "Invalid base64url encoding".to_string())?;
    if combined.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() {
        return Err("Ciphertext too short".to_string());
    }
    let nonce_bytes: [u8; NONCE_LEN] = combined[..NONCE_LEN]
        .try_into()
        .map_err(|_| "Invalid nonce length".to_string())?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let ciphertext = &mut combined[NONCE_LEN..];
    let plaintext = key
        .open_in_place(nonce, Aad::from(aad), ciphertext)
        .map_err(|_| "AEAD decryption failed".to_string())?;
    Ok(plaintext.to_vec())
}

pub fn random_base64url(num_bytes: usize) -> Result<String, String> {
    let rng = SystemRandom::new();
    let mut bytes = vec![0u8; num_bytes];
    rng.fill(&mut bytes)
        .map_err(|_| "CSPRNG failure".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn generate_api_key() -> Result<String, String> {
    let random = random_base64url(32)?;
    Ok(format!("rem_{}", random))
}

pub fn sha256_hex(input: &str) -> String {
    let hash = digest::digest(&digest::SHA256, input.as_bytes());
    let mut out = String::with_capacity(hash.as_ref().len() * 2);
    for b in hash.as_ref() {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

pub fn pkce_s256_challenge(verifier: &str) -> String {
    let hash = digest::digest(&digest::SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip_and_aad_binding() {
        let secret = "0123456789abcdef0123456789abcdef";
        let ct = encrypt(secret, HKDF_INFO_API_KEY, b"alice", b"rem_secret123").unwrap();
        let pt = decrypt(secret, HKDF_INFO_API_KEY, b"alice", &ct).unwrap();
        assert_eq!(pt, b"rem_secret123");

        // Wrong AAD fails
        assert!(decrypt(secret, HKDF_INFO_API_KEY, b"bob", &ct).is_err());
        // Wrong HKDF info fails
        assert!(decrypt(secret, HKDF_INFO_SESSION, b"alice", &ct).is_err());
        // Wrong secret fails
        assert!(decrypt(
            "fedcba9876543210fedcba9876543210",
            HKDF_INFO_API_KEY,
            b"alice",
            &ct
        )
        .is_err());
    }

    #[test]
    fn test_generate_api_key_format_and_hash() {
        let k1 = generate_api_key().unwrap();
        let k2 = generate_api_key().unwrap();
        assert!(k1.starts_with("rem_"));
        assert_ne!(k1, k2);
        let h = sha256_hex(&k1);
        assert_eq!(h.len(), 64);
        assert!(h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }
}
