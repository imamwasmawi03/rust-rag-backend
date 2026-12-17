use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;

use crate::services::error::ServiceError;

/// Prefiks versi ciphertext. Format: `v1:<base64(nonce||ciphertext)>`.
const VERSION_PREFIX: &str = "v1:";
const NONCE_LEN: usize = 12;

/// AAD tetap agar ciphertext tidak bisa dipindah antar-kolom/tenant.
const AAD: &[u8] = b"rag_api:provider_api_key:v1";

fn cipher(key: &[u8]) -> Result<Aes256Gcm, ServiceError> {
    if key.len() != 32 {
        return Err(ServiceError::internal(
            "kunci enkripsi harus 32 byte untuk AES-256-GCM",
        ));
    }
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| ServiceError::internal("gagal inisialisasi cipher AES-256-GCM"))
}

/// Enkripsi rahasia (mis. API key provider) dengan AES-256-GCM.
pub fn encrypt_secret(key: &[u8], plaintext: &str) -> Result<String, ServiceError> {
    let cipher = cipher(key)?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    aes_gcm::aead::OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: AAD,
            },
        )
        .map_err(|_| ServiceError::internal("enkripsi rahasia gagal"))?;

    let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);

    Ok(format!(
        "{VERSION_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(combined)
    ))
}

/// Dekripsi rahasia. Mengembalikan `None` bila format/versi tidak dikenal
/// atau autentikasi gagal (kunci salah / data korup).
pub fn decrypt_secret(key: &[u8], stored: &str) -> Option<String> {
    let encoded = stored.strip_prefix(VERSION_PREFIX)?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    if raw.len() <= NONCE_LEN {
        return None;
    }
    let (nonce_bytes, ciphertext) = raw.split_at(NONCE_LEN);
    let cipher = cipher(key).ok()?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(nonce_bytes),
            Payload {
                msg: ciphertext,
                aad: AAD,
            },
        )
        .ok()?;
    String::from_utf8(plaintext).ok()
}

/// Redaksi rahasia untuk log/pesan error: hanya menunjukkan 4 karakter akhir.
pub fn redact_secret(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 4 {
        return "****".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("****{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_then_decrypt_roundtrip() {
        let key = [7u8; 32];
        let encrypted = encrypt_secret(&key, "sk-test-123456").unwrap();
        assert!(encrypted.starts_with("v1:"));
        assert!(!encrypted.contains("sk-test-123456"));
        assert_ne!(encrypted, encrypt_secret(&key, "sk-test-123456").unwrap());
        assert_eq!(
            decrypt_secret(&key, &encrypted).as_deref(),
            Some("sk-test-123456")
        );
    }

    #[test]
    fn decrypt_with_wrong_key_or_tampered_data_fails() {
        let key = [7u8; 32];
        let other = [8u8; 32];
        let encrypted = encrypt_secret(&key, "secret").unwrap();
        assert!(decrypt_secret(&other, &encrypted).is_none());
        assert!(decrypt_secret(&key, "v2:abc").is_none());
        assert!(decrypt_secret(&key, "v1:not-base64!!").is_none());

        let mut tampered = encrypted.clone();
        tampered.push('A');
        assert!(decrypt_secret(&key, &tampered).is_none());
    }

    #[test]
    fn redact_keeps_only_tail() {
        assert_eq!(redact_secret("sk-abcdef1234"), "****1234");
        assert_eq!(redact_secret("abc"), "****");
    }
}
