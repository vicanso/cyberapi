//! G7: AES-256-GCM encryption for server-side monitor credentials using the
//! operator's `--monitor-key-file` 32-byte master key.

use aes_gcm::aead::{Aead as _, KeyInit as _};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use cyberapi_store::StoreError;

const PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;

/// Parses a 32-byte master key from raw bytes, 64 hex chars, or base64.
pub fn parse_monitor_key(bytes: &[u8]) -> Result<[u8; 32], String> {
    if bytes.len() == 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(bytes);
        return Ok(key);
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "monitor key file must be 32 raw bytes, 64 hex chars, or 32-byte base64".to_string())?
        .trim();
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut key = [0u8; 32];
        for (idx, chunk) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let pair = std::str::from_utf8(chunk).map_err(|_| "invalid hex in monitor key".to_string())?;
            key[idx] = u8::from_str_radix(pair, 16).map_err(|_| "invalid hex in monitor key".to_string())?;
        }
        return Ok(key);
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(text)
            && decoded.len() == 32
        {
            let mut key = [0u8; 32];
            key.copy_from_slice(&decoded);
            return Ok(key);
        }
    }
    Err("monitor key file must decode to exactly 32 bytes (raw, 64-char hex, or base64)".into())
}

/// Encrypts one credential secret using AES-256-GCM; fails loudly rather than
/// falling back to plaintext if RNG or encryption fails.
pub(crate) fn encrypt_secret(key: &[u8; 32], plaintext: &str) -> Result<String, StoreError> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|err| StoreError::backend(format!("RNG failed: {err}")))?;
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|err| StoreError::backend(format!("AES-GCM encryption failed: {err}")))?;
    let mut combined = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);
    Ok(format!("{PREFIX}{}", STANDARD.encode(combined)))
}

/// Decrypts an `enc:v1:` credential ciphertext using `key`.
pub(crate) fn decrypt_secret(key: &[u8; 32], stored: &str) -> Option<String> {
    let encoded = stored.strip_prefix(PREFIX)?;
    let bytes = STANDARD.decode(encoded.trim()).ok()?;
    if bytes.len() <= NONCE_LEN {
        return None;
    }
    let (nonce_bytes, ciphertext) = bytes.split_at(NONCE_LEN);
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Nonce::try_from(nonce_bytes).ok()?;
    let plaintext = cipher.decrypt(&nonce, ciphertext).ok()?;
    String::from_utf8(plaintext).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raw_hex_and_base64_32_byte_keys() {
        let raw = [0x42u8; 32];
        assert_eq!(parse_monitor_key(&raw).expect("raw"), raw);
        let hex = "42".repeat(32);
        assert_eq!(parse_monitor_key(format!("  {hex}\n").as_bytes()).expect("hex"), raw);
        let b64 = STANDARD.encode(raw);
        assert_eq!(parse_monitor_key(format!("{b64}\n").as_bytes()).expect("b64"), raw);
        assert!(parse_monitor_key(b"too-short").is_err());
    }

    #[test]
    fn round_trips_secret_ciphertext_without_leaking_plaintext() {
        let key = [0xABu8; 32];
        let enc = encrypt_secret(&key, "my-api-secret").expect("encrypt");
        assert!(enc.starts_with(PREFIX));
        assert!(!enc.contains("my-api-secret"));
        assert_eq!(decrypt_secret(&key, &enc).as_deref(), Some("my-api-secret"));
        assert_eq!(decrypt_secret(&[0xCDu8; 32], &enc), None);
        assert_eq!(decrypt_secret(&key, "not-encrypted"), None);
    }
}
