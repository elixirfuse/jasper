//! Encrypted sync engine: client-side E2E crypto pipeline (EH-0009,
//! TODO.md §15, first vertical slice).
//!
//! Scope of THIS module: passphrase -> key derivation (scrypt -> HKDF),
//! AES-256-GCM encrypt/decrypt of a single note chunk, and the HKDF-derived
//! `keyhash` sent to the server during the vault-access handshake (see
//! [`crate::sync::rest`]). Deterministic path/filename encryption
//! (Obsidian's AES-SIV `sivKey` path) and the WebSocket op protocol / 3-way
//! merge are explicit follow-on bites (see the EH-0009 card) and
//! deliberately not implemented here.
//!
//! Design mirrors (does not literally copy — this is a clean-room Rust
//! implementation) the key-derivation and content-encryption shape reverse
//! engineered from Obsidian Sync's `pw` (v2/v3) provider, documented in
//! `reference/feature-map/cards/EH-0024-deep-dive-obsidian-sync-protocol-encryption-delta-reconcilia.md`:
//! `scrypt(passphrase, salt, N=32768, r=8, p=1) -> 32-byte raw key`, then
//! `HKDF-SHA256(raw key) -> AES-256-GCM content key`. Wire format for an
//! encrypted chunk is `[12-byte random nonce] || [AES-256-GCM ciphertext
//! (includes the 16-byte auth tag)]`.
//!
//! Deterministic path/filename encryption (Obsidian's AES-SIV `sivKey`
//! path) is out of scope for this slice — only note *content* chunks and
//! the vault-access `keyhash` are handled here.
//!
//! ## Security notes (2026-07-09 hardening pass)
//!
//! **AAD binding:** [`encrypt_chunk`] and [`decrypt_chunk`] accept an `aad`
//! parameter that binds `vault_id||file_id||chunk_index||chunk_count||version`
//! as GCM authenticated data. Without AAD, a chunk's ciphertext could be
//! reordered within a file, swapped across files, rolled back to an older
//! version, or truncated — and the GCM tag would still verify. With AAD,
//! any such manipulation causes a tag mismatch (decryption fails). The
//! `file_id` argument additionally selects the per-file subkey, so a chunk
//! encrypted under one file can't be decrypted under another.
//!
//! **Per-file subkey derivation:** [`derive_file_key`] derives a per-file
//! AES-256-GCM key via HKDF from the content key + file-id, lowering the
//! birthday bound from ~2³² (single static key + random 96-bit nonce across
//! all files ever encrypted under a vault) to per-file — so a 2³²-file
//! vault over its lifetime is needed to approach the same collision
//! probability.
//!
//! **`keyhash` is a static replayable bearer proof** (Obsidian parity).
//! The server only ever sees `keyhash` (an HKDF-derived opaque value), never
//! the passphrase or raw key. However, `keyhash` is *not* salted per session
//! — it is deterministic from the passphrase+salt pair, so an eavesdropper
//! who captures `keyhash` on the wire can replay it in a later
//! `/vault/access` request and prove key knowledge. This is the same
//! security model Obsidian Sync uses (the keyhash IS the credential); a
//! challenge-response upgrade would require a server-side protocol change.
//! Documented here so future transport work makes an explicit choice.
//!
//! **Key zeroization:** Derived key material is zeroized on drop via the
//! `zeroize` crate, so keys don't linger in freed heap memory. The raw
//! scrypt key (the root of all subkeys) and the per-file subkey both use
//! [`Zeroizing`] wrappers that call `zeroize` on `Drop`.

use aes_gcm::aead::{array::Array, consts::U12, Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key};
use hkdf::Hkdf;
use scrypt::Params;
// hkdf 0.13 needs a `digest` 0.11 hash impl; the crate-level `sha2 = "0.10"`
// dependency (used elsewhere for content hashing) is digest-0.10-based and
// not compatible with `Hkdf<H>`'s bounds. `sha2_hkdf` is the same sha2
// crate at 0.11, declared under a distinct Cargo name purely to resolve
// this version mismatch (see Cargo.toml comment).
use sha2_hkdf::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// log2(N) for scrypt's CPU/memory cost parameter. `N = 32768`, matching
/// the value observed in Obsidian Sync's key derivation (EH-0024 notes).
const SCRYPT_LOG_N: u8 = 15;
/// scrypt block size parameter `r`.
const SCRYPT_R: u32 = 8;
/// scrypt parallelism parameter `p`.
const SCRYPT_P: u32 = 1;
/// Length in bytes of the raw scrypt-derived key and of each HKDF-expanded
/// subkey (AES-256-GCM requires a 32-byte key).
const KEY_LEN: usize = 32;
/// Length in bytes of the recommended salt for [`derive_raw_key`].
const SALT_LEN: usize = 16;
/// Length in bytes of an AES-GCM nonce (96-bit, the standard/recommended
/// size for this mode).
const NONCE_LEN: usize = 12;
/// HKDF `info` string binding the expanded subkey to "note content
/// encryption", so other future subkeys (e.g. a deterministic path key)
/// derived from the same raw key can never collide with this one.
const HKDF_INFO_CONTENT: &[u8] = b"JasperSyncAesGcmContentV1";
/// HKDF `info` string binding the expanded subkey to the "vault access
/// keyhash" sent to the server during the REST handshake (EH-0027 step 4,
/// `wk()`/`kk()`). Distinct from [`HKDF_INFO_CONTENT`] so the raw key's two
/// derived uses (proving vault access vs. encrypting content) can never be
/// confused with — or substituted for — one another.
const HKDF_INFO_KEYHASH: &[u8] = b"JasperSyncKeyHashV1";
/// HKDF `info` prefix for per-file subkey derivation. The actual info string
/// is this prefix || file_id_bytes so the content key can be scoped to a
/// single file, lowering the birthday bound from ~2³² (single key across all
/// files) to per-file.
const HKDF_INFO_FILE_KEY_PREFIX: &[u8] = b"JasperSyncFileKeyV1/";

// ── Key material wrapper with zeroize-on-drop ────────────────────────────

/// A 32-byte key that zeroizes itself on drop, so derived key material
/// doesn't linger in freed heap memory. Used for the raw scrypt key and
/// per-file subkeys.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ZeroizedKey([u8; KEY_LEN]);

impl ZeroizedKey {
    pub fn new(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for ZeroizedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizedKey(***)")
    }
}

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

/// Fills `buf` with OS-CSPRNG bytes, matching the convention already used
/// by [`crate::new_session_token`] for the `jasper-vault://` session token.
fn fill_random(buf: &mut [u8]) -> Result<(), SyncCryptoError> {
    getrandom::getrandom(buf).map_err(|e| SyncCryptoError::Random(e.to_string()))
}

/// Generates a fresh random salt for [`derive_raw_key`]. Callers persist
/// this salt (it is not secret) alongside the account so the same
/// passphrase re-derives the same key on another device.
pub fn generate_salt() -> Result<[u8; SALT_LEN], SyncCryptoError> {
    let mut salt = [0u8; SALT_LEN];
    fill_random(&mut salt)?;
    Ok(salt)
}

/// Derives the 32-byte raw key from a user passphrase and salt via scrypt
/// (`N=32768, r=8, p=1`). This is the slow, memory-hard step — callers
/// should run it off the UI thread.
///
/// Returns a [`ZeroizedKey`] so the raw scrypt key material (the root of all
/// subkeys) is zeroized on drop rather than lingering on a caller's stack,
/// matching the module's zeroize-hygiene guarantee.
///
/// Passphrase-zeroize contract (F13c): `passphrase` is a **borrow** — this fn
/// reads its bytes but cannot scrub the caller's backing storage (a function
/// taking `&str` has no ownership to zeroize). The owner is responsible for
/// wrapping the passphrase in `Zeroizing<String>` / `secrecy::SecretString` and
/// scrubbing it after sign-in. When the sync sign-in caller lands, wire that
/// there — do NOT change this signature to `Zeroizing<String>` before a caller
/// exists (the borrow is correct; the residual is purely at the owning site).
pub fn derive_raw_key(passphrase: &str, salt: &[u8]) -> Result<ZeroizedKey, SyncCryptoError> {
    let params = Params::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P)
        .map_err(|e| SyncCryptoError::KeyDerivation(e.to_string()))?;
    // Derive INTO a Zeroizing buffer so the intermediate stack copy is scrubbed
    // on drop. Moving a plain `[u8; N]` into `ZeroizedKey::new` is a memcpy that
    // leaves the source array un-scrubbed; keeping the buffer inside `Zeroizing`
    // the whole time closes that gap (#13).
    let mut raw_key = Zeroizing::new([0u8; KEY_LEN]);
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut *raw_key)
        .map_err(|e| SyncCryptoError::KeyDerivation(e.to_string()))?;
    Ok(ZeroizedKey::new(*raw_key))
}

/// Expands the raw scrypt key into the dedicated AES-256-GCM content key
/// via HKDF-SHA256, so the raw key itself is never used directly as a
/// cipher key (standard KDF-then-expand hygiene). Returns a [`ZeroizedKey`]
/// that zeroizes the key material on drop.
fn derive_content_key(raw_key: &ZeroizedKey) -> Result<ZeroizedKey, SyncCryptoError> {
    let hk = Hkdf::<Sha256>::new(None, raw_key.as_bytes());
    let mut subkey = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(HKDF_INFO_CONTENT, &mut *subkey)
        .map_err(|e| SyncCryptoError::SubkeyExpansion(e.to_string()))?;
    Ok(ZeroizedKey::new(*subkey))
}

/// Derives a per-file subkey from the content key, scoping encryption to
/// a single file. `file_id` is a stable identifier for the file within
/// this vault (e.g. the vault-relative path). The HKDF info string is
/// `JasperSyncFileKeyV1/` || file_id_bytes, so the derived key is unique
/// per file and never collides with the content key or keyhash.
///
/// Using per-file keys lowers the birthday bound: with a single static
/// content key + random 96-bit nonce across ALL files ever encrypted under
/// a vault, ~2³² encryptions approach a 50% nonce-collision probability.
/// With per-file keys, each file resets the counter, so the bound is
/// per-file rather than vault-global.
pub fn derive_file_key(
    raw_key: &ZeroizedKey,
    file_id: &str,
) -> Result<ZeroizedKey, SyncCryptoError> {
    let content_key = derive_content_key(raw_key)?;
    let hk = Hkdf::<Sha256>::new(None, content_key.as_bytes());
    let mut info = Vec::with_capacity(HKDF_INFO_FILE_KEY_PREFIX.len() + file_id.len());
    info.extend_from_slice(HKDF_INFO_FILE_KEY_PREFIX);
    info.extend_from_slice(file_id.as_bytes());
    let mut subkey = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(&info, &mut *subkey)
        .map_err(|e| SyncCryptoError::SubkeyExpansion(e.to_string()))?;
    Ok(ZeroizedKey::new(*subkey))
}

/// Derives the vault-access `keyhash` sent (never the raw key itself) to the
/// server so it can verify the caller holds the right passphrase without
/// ever seeing it. See [`crate::sync::rest::build_vault_access_request`].
pub fn derive_key_hash(
    raw_key: &[u8; KEY_LEN],
) -> Result<Zeroizing<[u8; KEY_LEN]>, SyncCryptoError> {
    let hk = Hkdf::<Sha256>::new(None, raw_key);
    // The keyhash is a bearer credential (sent to the server to prove passphrase
    // possession), so wrap it so the caller's copy is scrubbed on drop rather
    // than left on the stack — the one derived value that previously had no
    // zeroize wrapper (#13).
    let mut subkey = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(HKDF_INFO_KEYHASH, &mut *subkey)
        .map_err(|e| SyncCryptoError::SubkeyExpansion(e.to_string()))?;
    Ok(subkey)
}

/// Encrypts one note chunk with AES-256-GCM under a fresh random nonce.
///
/// `file_id` is a stable identifier for the file within this vault (e.g. the
/// vault-relative path). A per-file AES-256-GCM subkey is derived from the
/// raw key via [`derive_file_key`] and used as the cipher key, so each file
/// resets the nonce birthday bound rather than sharing one vault-wide key
/// across every encryption (see the module's "Per-file subkey derivation"
/// note).
///
/// `aad` (additional authenticated data) is bound to the GCM tag but not
/// included in the ciphertext — callers must supply the identical `aad` on
/// decryption or the tag verification fails. The convention is to bind
/// `vault_id||file_id||chunk_index||chunk_count||version` so a chunk can't
/// be reordered within a file, swapped across files, rolled back, or
/// truncated without detection. Pass an empty slice for back-compat or when
/// AAD is not needed.
///
/// Returns the wire-format blob: `[12-byte nonce] || [ciphertext+tag]`.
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
    fill_random(&mut nonce_bytes)?;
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
/// exact original plaintext bytes. `file_id` and `aad` must be byte-for-byte
/// identical to the values passed to `encrypt_chunk` — `file_id` selects the
/// same per-file subkey, and any `aad` mismatch causes a tag verification
/// failure (decryption error).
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
    fn same_passphrase_different_salt_derives_different_keys() {
        let raw1 = derive_raw_key("same-passphrase", &[1u8; SALT_LEN]).unwrap();
        let raw2 = derive_raw_key("same-passphrase", &[2u8; SALT_LEN]).unwrap();
        assert_ne!(raw1.as_bytes(), raw2.as_bytes());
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
        let raw_key = ZeroizedKey::new([0u8; KEY_LEN]);
        let err = decrypt_chunk(&raw_key, "x.md", &[0u8; 5], EMPTY_AAD).unwrap_err();
        assert!(matches!(err, SyncCryptoError::ChunkTooShort(5)));
    }

    #[test]
    fn key_hash_differs_from_content_key_and_is_deterministic() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("vault-passphrase", &salt).unwrap();

        let hash1 = derive_key_hash(raw_key.as_bytes()).unwrap();
        let hash2 = derive_key_hash(raw_key.as_bytes()).unwrap();
        assert_eq!(*hash1, *hash2, "keyhash derivation must be deterministic");

        let content_key = derive_content_key(&raw_key).unwrap();
        assert_ne!(
            *hash1,
            *content_key.as_bytes(),
            "keyhash and content key must be distinct subkeys"
        );
    }

    #[test]
    fn per_file_keys_are_different_and_stable() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();

        let k1 = derive_file_key(&raw_key, "notes/a.md").unwrap();
        let k2 = derive_file_key(&raw_key, "notes/b.md").unwrap();
        let k1_again = derive_file_key(&raw_key, "notes/a.md").unwrap();

        // Different files = different keys.
        assert_ne!(k1.as_bytes(), k2.as_bytes());
        // Same file = same key (deterministic).
        assert_eq!(k1.as_bytes(), k1_again.as_bytes());
    }

    #[test]
    fn per_file_key_does_not_collide_with_content_key() {
        let salt = generate_salt().unwrap();
        let raw_key = derive_raw_key("pw", &salt).unwrap();

        let content_key = derive_content_key(&raw_key).unwrap();
        let file_key = derive_file_key(&raw_key, "x.md").unwrap();

        assert_ne!(
            content_key.as_bytes(),
            file_key.as_bytes(),
            "file subkey must not collide with content key"
        );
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

    // Testing that ZeroizedKey actually zeroizes on drop is hard to observe
    // directly in a test (the memory is freed after drop). This test at least
    // confirms the type compiles and the Debug impl hides key material.
    #[test]
    fn zeroized_key_debug_hides_key_material() {
        let key = ZeroizedKey::new([0xAAu8; KEY_LEN]);
        let dbg = format!("{key:?}");
        assert!(!dbg.contains("aa"), "Debug must not leak key bytes");
        assert!(dbg.contains("***"), "Debug should indicate opaque key");
    }
}
