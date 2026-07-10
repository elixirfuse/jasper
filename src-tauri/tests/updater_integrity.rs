// EH-0010 bite 4 (TODO.md §17): proves a tampered update package is
// rejected by minisign signature verification before it could ever reach
// `Update::install`.
//
// `tauri_plugin_updater::updater::Update::download` (called internally by
// `download_and_install`, which `commands/updater.rs::install_update` calls)
// runs a private `verify_signature(data, signature, pub_key)` helper that:
//   1. base64-decodes `pub_key` to a UTF-8 string (the minisign public-key
//      file's plain-text contents — this is the format stored in
//      `tauri.conf.json`'s `plugins.updater.pubkey`), then
//      `minisign_verify::PublicKey::decode`s that string.
//   2. base64-decodes `signature` the same way (the format the release
//      JSON's per-target `signature` field uses), then
//      `minisign_verify::Signature::decode`s it.
//   3. calls `PublicKey::verify(data, &signature, true)` and returns `Err`
//      (never the bytes) on any failure.
//
// `verify_signature` itself and `UpdaterBuilder::new` are private to the
// plugin crate, so this test exercises the identical public primitives
// (`minisign_verify::{PublicKey, Signature}` + `base64`, both already
// resolved in Cargo.lock as transitive deps of tauri-plugin-updater — see
// the dev-dependency comment in Cargo.toml) against a throwaway keypair,
// reproducing the plugin's exact double-base64 wrapping so the test proves
// the same wire format our tauri.conf.json config and release JSON use.
//
// The public key, signature, and "test"/"Test" messages below are
// minisign-verify's own published test vectors (see its crate source,
// `src/lib.rs`'s `#[cfg(test)] mod tests`) — a throwaway, publicly-known
// test-only keypair, not any real signing secret (satisfies this board's
// invariant 2: no real signing key is generated or committed).

use base64::Engine;
use minisign_verify::{PublicKey, Signature};

const PUBLIC_KEY_TEXT: &str = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

const SIGNATURE_TEXT: &str = "untrusted comment: signature from minisign secret key\nRWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\ntrusted comment: timestamp:1555779966\tfile:test\nQtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";

/// Reproduces `tauri_plugin_updater::updater::verify_signature` exactly:
/// both `pub_key` and `release_signature` arrive base64-encoded over the
/// wire (that's the format `tauri.conf.json` and the release JSON use);
/// decoding that base64 yields the minisign key/signature file's plain-text
/// contents, which `minisign_verify` then decodes a second time.
fn verify_like_updater_plugin(data: &[u8], release_signature_b64: &str, pub_key_b64: &str) -> bool {
    let engine = base64::engine::general_purpose::STANDARD;
    let decode_to_string = |b64: &str| -> Option<String> {
        let bytes = engine.decode(b64).ok()?;
        String::from_utf8(bytes).ok()
    };

    let Some(pub_key_text) = decode_to_string(pub_key_b64) else {
        return false;
    };
    let Some(sig_text) = decode_to_string(release_signature_b64) else {
        return false;
    };

    let Ok(public_key) = PublicKey::decode(&pub_key_text) else {
        return false;
    };
    let Ok(signature) = Signature::decode(&sig_text) else {
        return false;
    };

    public_key.verify(data, &signature, true).is_ok()
}

fn wire_pubkey() -> String {
    base64::engine::general_purpose::STANDARD.encode(PUBLIC_KEY_TEXT)
}

fn wire_signature() -> String {
    base64::engine::general_purpose::STANDARD.encode(SIGNATURE_TEXT)
}

#[test]
fn genuine_package_verifies() {
    // Positive control: proves the harness itself is wired correctly (a
    // bug that always returns `false` would make the rejection tests below
    // vacuously true).
    assert!(verify_like_updater_plugin(
        b"test",
        &wire_signature(),
        &wire_pubkey()
    ));
}

#[test]
fn tampered_package_bytes_are_rejected() {
    // Same signature, but the downloaded package bytes differ from what was
    // signed (as if the artifact were swapped or corrupted in transit).
    assert!(!verify_like_updater_plugin(
        b"Test",
        &wire_signature(),
        &wire_pubkey()
    ));
}

#[test]
fn wrong_public_key_is_rejected() {
    // Genuine bytes and a well-formed signature, but verified against a
    // public key that doesn't match the signer (as if an attacker swapped
    // `tauri.conf.json`'s pubkey or the release endpoint were spoofed with
    // a different keypair's signature). Derived by flipping one byte of the
    // real test key's 32-byte Ed25519 key material — keeps the minisign
    // encoding well-formed while guaranteeing it's a different key, rather
    // than hand-typing a second base64 blob that might not even decode.
    let engine = base64::engine::general_purpose::STANDARD;
    let mut raw = engine
        .decode("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
        .expect("valid base64");
    assert_eq!(
        raw.len(),
        42,
        "signature_algorithm(2) + key_id(8) + key(32)"
    );
    let last = raw.len() - 1;
    raw[last] ^= 0xff; // flip the last byte of the 32-byte public key
    let other_pubkey_b64 = engine.encode(format!(
        "untrusted comment: mutated test key\n{}",
        engine.encode(&raw)
    ));

    assert!(!verify_like_updater_plugin(
        b"test",
        &wire_signature(),
        &other_pubkey_b64
    ));
}

#[test]
fn corrupted_signature_bytes_are_rejected() {
    // Flip a character in the signature's base64 payload line (as if the
    // signature field were truncated/corrupted by a MITM or a flaky CDN).
    let corrupted = SIGNATURE_TEXT.replacen(
        "RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=",
        "RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwB=",
        1,
    );
    let corrupted_b64 = base64::engine::general_purpose::STANDARD.encode(corrupted);

    assert!(!verify_like_updater_plugin(
        b"test",
        &corrupted_b64,
        &wire_pubkey()
    ));
}
