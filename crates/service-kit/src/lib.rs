//! Shared building blocks for Piggybank microservices (ADR 0003).
//!
//! - [`locale`]: `Accept-Language` negotiation for pt-BR (default), en and es-MX.
//! - [`problem`]: RFC 9457 `application/problem+json` responses with localized titles from embedded catalogues.
//! - [`resilience`]: timeouts, bounded retries for idempotent calls and a circuit breaker.
pub mod locale;
pub mod problem;
pub mod resilience;

pub use locale::Locale;
pub use problem::Problem;
