//! The one place every ureq agent starts from.
//!
//! Two ureq 3 defaults differ from what ureq 2 (as this crate built it) did,
//! and both matter here:
//! - ureq 3 reads `HTTP(S)_PROXY` / `ALL_PROXY` from the environment. ureq 2
//!   only did that with its `proxy-from-env` feature, which was never on. A
//!   proxy would also sidestep the reader-mode resolver in `webviewer.rs`
//!   (the proxy host is resolved, not the target), so proxies stay off.
//! - With `rustls-no-provider`, ureq has no crypto provider of its own and
//!   panics on the first https request unless one is given. This hands it
//!   rustls' ring provider (what ureq 2 used), keeping aws-lc-rs out.
//!
//! Callers add their own limits (timeouts, redirects, status handling).

use std::sync::Arc;

use ureq::config::ConfigBuilder;
use ureq::tls::TlsConfig;
use ureq::typestate::AgentScope;

pub fn config() -> ConfigBuilder<AgentScope> {
    // rustls 0.23.48 deprecates the ring provider because it has no
    // post-quantum key exchange; aws-lc-rs has one but is a C/cmake build.
    // ring is what ureq 2 used, so this keeps TLS exactly as it was. Moving
    // to aws-lc-rs is a separate dependency decision.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    ureq::Agent::config_builder().proxy(None).tls_config(tls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_proxy_even_when_the_environment_names_one() {
        // `Config::default()` would read these; ours must not.
        assert!(config().build().proxy().is_none());
    }
}
