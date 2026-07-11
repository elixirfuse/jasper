use hkdf::Hkdf;
use scrypt::Params;
use sha2_hkdf::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::SyncCryptoError;

/// Length in bytes of the raw scrypt-derived key and of each HKDF-expanded
/// subkey (AES-256-GCM requires a 32-byte key).
pub(crate) const KEY_LEN: usize = 32;
/// Length in bytes of the recommended salt for [`derive_raw_key`].
pub(crate) const SALT_LEN: usize = 16;
/// log2(N) for scrypt's CPU/memory cost parameter. `N = 32768`, matching
/// the value observed in Obsidian Sync's key derivation (EH-0024 notes).
const SCRYPT_LOG_N: u8 = 15;
/// scrypt block size parameter `r`.
const SCRYPT_R: u32 = 8;
/// scrypt parallelism parameter `p`.
const SCRYPT_P: u32 = 1;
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

/// A 32-byte key that zeroizes itself on drop, so derived key material
/// doesn't linger in freed heap memory. Used for the raw scrypt key and
/// per-file subkeys.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ZeroizedKey([u8; KEY_LEN]);

impl ZeroizedKey {
    /// Creates a new `ZeroizedKey` wrapping the given raw 32-byte key material.
    pub fn new(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    /// Accesses the underlying key material as a byte slice reference.
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for ZeroizedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizedKey(***)")
    }
}

/// Fills `buf` with OS-CSPRNG bytes, matching the convention already used
/// by [`crate::new_session_token`] for the `jasper-vault://` session token.
pub(super) fn fill_random(buf: &mut [u8]) -> Result<(), SyncCryptoError> {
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
pub fn derive_raw_key(passphrase: &str, salt: &[u8]) -> Result<ZeroizedKey, SyncCryptoError> {
    let params = Params::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P)
        .map_err(|e| SyncCryptoError::KeyDerivation(e.to_string()))?;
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
/// ever seeing it.
pub fn derive_key_hash(
    raw_key: &[u8; KEY_LEN],
) -> Result<Zeroizing<[u8; KEY_LEN]>, SyncCryptoError> {
    let hk = Hkdf::<Sha256>::new(None, raw_key);
    let mut subkey = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(HKDF_INFO_KEYHASH, &mut *subkey)
        .map_err(|e| SyncCryptoError::SubkeyExpansion(e.to_string()))?;
    Ok(subkey)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_passphrase_different_salt_derives_different_keys() {
        let raw1 = derive_raw_key("same-passphrase", &[1u8; SALT_LEN]).unwrap();
        let raw2 = derive_raw_key("same-passphrase", &[2u8; SALT_LEN]).unwrap();
        assert_ne!(raw1.as_bytes(), raw2.as_bytes());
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

    #[test]
    fn zeroized_key_debug_hides_key_material() {
        let key = ZeroizedKey::new([0xAAu8; KEY_LEN]);
        let dbg = format!("{key:?}");
        assert!(!dbg.contains("aa"), "Debug must not leak key bytes");
        assert!(dbg.contains("***"), "Debug should indicate opaque key");
    }
}
