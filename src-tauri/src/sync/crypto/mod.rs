/// Key Derivation Functions (KDF) using scrypt and HKDF for secure key management.
pub mod kdf;

pub use kdf::{derive_file_key, derive_key_hash, derive_raw_key, generate_salt, ZeroizedKey};

use aes_gcm::aead::{array::Array, consts::U12, Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key};

/// Length in bytes of an AES-GCM nonce (96-bit, the standard/recommended
/// size for this mode).
const NONCE_LEN: usize = 12;

/// Errors from the sync crypto pipeline. Every variant carries enough
/// context to log, but deliberately never echoes key material.
#[derive(Debug, thiserror::Error)]
pub enum SyncCryptoError {
    #[error("scrypt key derivation failed: {0}")]
    KeyDerivation(String),
    #[error("hkdf subkey expansion failed: {0}")]
    SubkeyExpansion(String),
    #[error("OS CSPRNG failed while generating random bytes: {0}")]
    Random(String),
    #[error("AES-GCM encryption failed")]
    Encrypt,
    #[error("AES-GCM decryption failed (wrong key, or corrupted/tampered ciphertext)")]
    Decrypt,
    #[error("encrypted chunk is too short to contain a nonce (got {0} bytes, need at least {NONCE_LEN})")]
    ChunkTooShort(usize),
}

/// Encrypts one note chunk with AES-256-GCM under a fresh random nonce.
pub fn encrypt_chunk(
    raw_key: &ZeroizedKey,
    file_id: &str,
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, SyncCryptoError> {
    let file_key = derive_file_key(raw_key, file_id)?;
    let key: Key<Aes256Gcm> = Array::from(*file_key.as_bytes());
    let cipher = Aes256Gcm::new(&key);

    let mut nonce_bytes = [0u8; NONCE_LEN];
    kdf::fill_random(&mut nonce_bytes)?;
    let nonce: Array<u8, U12> = Array::from(nonce_bytes);

    let payload = aes_gcm::aead::Payload {
        msg: plaintext,
        aad,
    };
    let mut ciphertext = cipher
        .encrypt(&nonce, payload)
        .map_err(|_| SyncCryptoError::Encrypt)?;

    let mut wire = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    wire.extend_from_slice(&nonce_bytes);
    wire.append(&mut ciphertext);
    Ok(wire)
}

/// Decrypts a wire-format blob produced by [`encrypt_chunk`], returning the
/// exact original plaintext bytes.
pub fn decrypt_chunk(
    raw_key: &ZeroizedKey,
    file_id: &str,
    wire: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, SyncCryptoError> {
    if wire.len() < NONCE_LEN {
        return Err(SyncCryptoError::ChunkTooShort(wire.len()));
    }
    let (nonce_bytes, ciphertext) = wire.split_at(NONCE_LEN);

    let file_key = derive_file_key(raw_key, file_id)?;
    let key: Key<Aes256Gcm> = Array::from(*file_key.as_bytes());
    let cipher = Aes256Gcm::new(&key);

    let nonce_arr: [u8; NONCE_LEN] = nonce_bytes
        .try_into()
        .expect("slice length already checked against NONCE_LEN above");
    let nonce: Array<u8, U12> = Array::from(nonce_arr);

    let payload = aes_gcm::aead::Payload {
        msg: ciphertext,
        aad,
    };
    cipher
        .decrypt(&nonce, payload)
        .map_err(|_| SyncCryptoError::Decrypt)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_AAD: &[u8] = b"";

    #[test]
    fn round_trip_recovers_exact_plaintext() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("correct horse battery staple", &salt).unwrap();
        let plaintext =
            "# Note title\n\nSome markdown body with unicode: caf\u{e9}, \u{1f600}".as_bytes();
        let file_id = "notes/test.md";

        let wire = encrypt_chunk(&raw_key, file_id, plaintext, EMPTY_AAD).unwrap();
        // Sanity: the wire blob is not just the plaintext with a nonce
        // glued on — it must actually differ from the input.
        assert_ne!(&wire[NONCE_LEN..], plaintext);

        let decrypted = decrypt_chunk(&raw_key, file_id, &wire, EMPTY_AAD).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn round_trip_recovers_exact_plaintext_with_aad() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("correct horse battery staple", &salt).unwrap();
        let plaintext = b"note content here";
        let aad = b"v1||notes/foo.md||0||1||1";
        let file_id = "notes/foo.md";

        let wire = encrypt_chunk(&raw_key, file_id, plaintext, aad).unwrap();
        let decrypted = decrypt_chunk(&raw_key, file_id, &wire, aad).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn wrong_aad_fails_decryption() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let plaintext = b"secret";
        let aad_enc = b"v1||notes/a.md||0||1||1";
        let aad_dec = b"v1||notes/b.md||0||1||1"; // different file_id

        let wire = encrypt_chunk(&raw_key, "notes/a.md", plaintext, aad_enc).unwrap();
        assert!(decrypt_chunk(&raw_key, "notes/a.md", &wire, aad_dec).is_err());
    }

    #[test]
    fn wrong_aad_empty_vs_nonempty_fails() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let plaintext = b"secret";

        let wire = encrypt_chunk(&raw_key, "notes/a.md", plaintext, b"some aad").unwrap();
        // Decrypting with empty AAD should fail.
        assert!(decrypt_chunk(&raw_key, "notes/a.md", &wire, EMPTY_AAD).is_err());
    }

    #[test]
    fn truncated_aad_cannot_be_mistaken_for_empty() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let plaintext = b"secret";

        let wire = encrypt_chunk(&raw_key, "notes/a.md", plaintext, EMPTY_AAD).unwrap();
        // Decrypting with non-empty AAD against an empty-AAD ciphertext
        // should fail.
        assert!(decrypt_chunk(&raw_key, "notes/a.md", &wire, b"extra aad").is_err());
    }

    #[test]
    fn round_trip_handles_empty_plaintext() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let wire = encrypt_chunk(&raw_key, "notes/a.md", b"", EMPTY_AAD).unwrap();
        let decrypted = decrypt_chunk(&raw_key, "notes/a.md", &wire, EMPTY_AAD).unwrap();
        assert_eq!(decrypted, b"");
    }

    #[test]
    fn wrong_key_fails_to_decrypt() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("passphrase-a", &salt).unwrap();
        let other_key = derive_raw_key("passphrase-b", &salt).unwrap();

        let wire =
            encrypt_chunk(&raw_key, "notes/a.md", b"top secret note body", EMPTY_AAD).unwrap();
        assert!(decrypt_chunk(&other_key, "notes/a.md", &wire, EMPTY_AAD).is_err());
    }

    #[test]
    fn tampered_ciphertext_fails_auth() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let mut wire =
            encrypt_chunk(&raw_key, "notes/a.md", b"authenticate me", EMPTY_AAD).unwrap();
        let last = wire.len() - 1;
        wire[last] ^= 0xFF; // flip a bit in the auth tag
        assert!(decrypt_chunk(&raw_key, "notes/a.md", &wire, EMPTY_AAD).is_err());
    }

    #[test]
    fn truncated_chunk_is_rejected_without_panicking() {
        let raw_key = ZeroizedKey::new([0u8; kdf::KEY_LEN]);
        let err = decrypt_chunk(&raw_key, "x.md", &[0u8; 5], EMPTY_AAD).unwrap_err();
        assert!(matches!(err, SyncCryptoError::ChunkTooShort(5)));
    }

    // Regression guard for C2: encrypt_chunk/decrypt_chunk must thread
    // file_id into the per-file subkey. A chunk encrypted under one file
    // must NOT decrypt under another file's id — if the cipher key were
    // still the vault-wide content key (ignoring file_id), this would pass
    // incorrectly.
    #[test]
    fn cross_file_decrypt_fails_under_wrong_file_id() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();
        let plaintext = b"per-file-isolated chunk";

        let wire = encrypt_chunk(&raw_key, "notes/a.md", plaintext, EMPTY_AAD).unwrap();
        // Same key, same aad, same blob — only the file_id differs.
        assert!(decrypt_chunk(&raw_key, "notes/b.md", &wire, EMPTY_AAD).is_err());
    }
}
