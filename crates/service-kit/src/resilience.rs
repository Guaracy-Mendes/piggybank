//! Resilience primitives for outbound calls between services.
//!
//! - [`with_timeout`] bounds a single call.
//! - [`retry_idempotent`] retries only calls the caller marks idempotent (same idempotency key on every attempt), with
//!   capped exponential backoff and full jitter. Non-idempotent calls must not be retried: an unknown outcome is
//!   resolved by inquiry, never by a second submission.
//! - [`CircuitBreaker`] stops calling a failing dependency for a cool-down, then lets one trial call through.
use std::{future::Future, sync::Mutex, time::Duration};
use tokio::time::Instant;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResilienceError<E> {
    #[error("dependency timed out")]
    Timeout,
    #[error("circuit open")]
    CircuitOpen,
    #[error("dependency failed: {0}")]
    Failed(E),
}

pub async fn with_timeout<T, E, F>(limit: Duration, call: F) -> Result<T, ResilienceError<E>>
where
    F: Future<Output = Result<T, E>>,
{
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(ResilienceError::Failed(error)),
        Err(_) => Err(ResilienceError::Timeout),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// Total attempts including the first (at least 1).
    pub attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            attempts: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(2),
        }
    }
}

impl RetryPolicy {
    /// Upper bound of the wait before attempt `n` (n >= 1 is the first retry): base * 2^(n-1), capped.
    pub fn ceiling(&self, retry: u32) -> Duration {
        let factor = 2u32.saturating_pow(retry.saturating_sub(1));
        self.base_delay.saturating_mul(factor).min(self.max_delay)
    }
}

/// Full jitter: a uniform wait in [0, ceiling]. Falls back to the ceiling if randomness is unavailable.
fn jittered(ceiling: Duration) -> Duration {
    let mut bytes = [0u8; 4];
    match getrandom::fill(&mut bytes) {
        Ok(()) => {
            let fraction = u32::from_le_bytes(bytes) as f64 / u32::MAX as f64;
            ceiling.mul_f64(fraction)
        }
        Err(_) => ceiling,
    }
}

/// Retries an idempotent call while `retryable` says the error is transient.
pub async fn retry_idempotent<T, E, F, Fut, R>(
    policy: RetryPolicy,
    mut call: F,
    retryable: R,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    R: Fn(&E) -> bool,
{
    let attempts = policy.attempts.max(1);
    let mut attempt = 1;
    loop {
        match call().await {
            Ok(value) => return Ok(value),
            Err(error) if attempt < attempts && retryable(&error) => {
                tokio::time::sleep(jittered(policy.ceiling(attempt))).await;
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Debug)]
struct Inner {
    failures: u32,
    opened_at: Option<Instant>,
    trial_in_flight: bool,
}

/// Opens after `failure_threshold` consecutive failures; after `reset_after` one trial call is allowed (half-open).
/// A successful trial closes the circuit; a failed trial reopens it for another `reset_after`.
#[derive(Debug)]
pub struct CircuitBreaker {
    failure_threshold: u32,
    reset_after: Duration,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u32, reset_after: Duration) -> Self {
        CircuitBreaker {
            failure_threshold: failure_threshold.max(1),
            reset_after,
            inner: Mutex::new(Inner {
                failures: 0,
                opened_at: None,
                trial_in_flight: false,
            }),
        }
    }

    pub fn state(&self) -> CircuitState {
        let inner = self.inner.lock().expect("circuit lock");
        match inner.opened_at {
            None => CircuitState::Closed,
            Some(at) if at.elapsed() >= self.reset_after => CircuitState::HalfOpen,
            Some(_) => CircuitState::Open,
        }
    }

    fn admit(&self) -> bool {
        let mut inner = self.inner.lock().expect("circuit lock");
        match inner.opened_at {
            None => true,
            Some(at) if at.elapsed() >= self.reset_after && !inner.trial_in_flight => {
                inner.trial_in_flight = true;
                true
            }
            Some(_) => false,
        }
    }

    fn record(&self, success: bool) {
        let mut inner = self.inner.lock().expect("circuit lock");
        inner.trial_in_flight = false;
        if success {
            inner.failures = 0;
            inner.opened_at = None;
        } else {
            inner.failures = inner.failures.saturating_add(1);
            if inner.opened_at.is_some() || inner.failures >= self.failure_threshold {
                inner.opened_at = Some(Instant::now());
            }
        }
    }

    /// Runs `call` unless the circuit is open. Every error counts as a failure; callers map business rejections
    /// (for example 4xx) to `Ok` before calling if those must not trip the circuit.
    pub async fn call<T, E, Fut>(&self, call: Fut) -> Result<T, ResilienceError<E>>
    where
        Fut: Future<Output = Result<T, E>>,
    {
        if !self.admit() {
            return Err(ResilienceError::CircuitOpen);
        }
        let result = call.await;
        self.record(result.is_ok());
        result.map_err(ResilienceError::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test(start_paused = true)]
    async fn timeout_bounds_a_slow_call() {
        let slow = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok::<_, ()>(1)
        };
        assert_eq!(
            with_timeout(Duration::from_secs(1), slow).await,
            Err(ResilienceError::Timeout)
        );
        assert_eq!(
            with_timeout(Duration::from_secs(1), async { Err::<u8, _>("no") }).await,
            Err(ResilienceError::Failed("no"))
        );
    }

    #[test]
    fn backoff_ceiling_doubles_and_caps() {
        let p = RetryPolicy {
            attempts: 6,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(500),
        };
        let ceilings: Vec<_> = (1..=5).map(|n| p.ceiling(n).as_millis()).collect();
        assert_eq!(ceilings, [100, 200, 400, 500, 500]);
        assert!(jittered(Duration::from_millis(100)) <= Duration::from_millis(100));
    }

    #[tokio::test(start_paused = true)]
    async fn retries_only_transient_errors_up_to_the_limit() {
        let calls = AtomicU32::new(0);
        let result: Result<u8, &str> = retry_idempotent(
            RetryPolicy::default(),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("transient")
            },
            |e| *e == "transient",
        )
        .await;
        assert_eq!(result, Err("transient"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        calls.store(0, Ordering::SeqCst);
        let result: Result<u8, &str> = retry_idempotent(
            RetryPolicy::default(),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("rejected")
            },
            |e| *e == "transient",
        )
        .await;
        assert_eq!(result, Err("rejected"));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "permanent errors are not retried"
        );

        calls.store(0, Ordering::SeqCst);
        let result: Result<u8, &str> = retry_idempotent(
            RetryPolicy::default(),
            || async {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err("transient")
                } else {
                    Ok(7)
                }
            },
            |e| *e == "transient",
        )
        .await;
        assert_eq!(result, Ok(7));
    }

    #[tokio::test(start_paused = true)]
    async fn circuit_opens_half_opens_and_closes() {
        let breaker = CircuitBreaker::new(2, Duration::from_secs(30));
        for _ in 0..2 {
            assert_eq!(
                breaker.call(async { Err::<(), _>("down") }).await,
                Err(ResilienceError::Failed("down"))
            );
        }
        assert_eq!(breaker.state(), CircuitState::Open);
        assert_eq!(
            breaker.call(async { Ok::<_, &str>(()) }).await,
            Err(ResilienceError::CircuitOpen),
            "open circuit rejects without calling"
        );

        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(breaker.state(), CircuitState::HalfOpen);
        assert_eq!(
            breaker.call(async { Err::<(), _>("still down") }).await,
            Err(ResilienceError::Failed("still down"))
        );
        assert_eq!(breaker.state(), CircuitState::Open, "failed trial reopens");

        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(breaker.call(async { Ok::<_, &str>(5) }).await, Ok(5));
        assert_eq!(breaker.state(), CircuitState::Closed);
    }
}
