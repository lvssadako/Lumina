//! The TLS settings shared by the WebSocket and HTTPS code.

use std::sync::Arc;

use rustls::crypto::CryptoProvider;

// `rustls` deprecates its `ring` provider only because it has no post-quantum
// key exchange. Lumina still picks it over `aws-lc-rs` so that building needs
// no CMake or NASM on Windows; the connection is a normal, secure TLS 1.3 or 1.2
// one either way. Revisit when the build toolchain allows `aws-lc-rs`.
#[allow(deprecated, reason = "chosen on purpose, see the comment above")]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
