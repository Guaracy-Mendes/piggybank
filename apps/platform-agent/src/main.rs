//! Platform agent (ADR 0003, P7): a small native sidecar that lets unchanged Piggybank processes run in Kubernetes
//! and use the library-tools platform services.
//!
//! `platform-agent run` starts the tasks its environment enables, then writes `AGENT_READY_FILE`:
//!
//! - **Issuer loopback** (`AGENT_FORWARD=127.0.0.1:18280=iam:18280`). Tokens name the public issuer
//!   `http://127.0.0.1:18280/...`, the address a browser uses. Inside a pod that address is the pod itself, so the
//!   agent forwards it to the iam Service and every issuer URL stays identical inside and outside the cluster.
//! - **Secret materialization** (`AGENT_MATERIALIZE=KEY@/projected/dir=/run/materialized/file`). configuration-service
//!   is the system of record for configuration and projects each property into a Kubernetes Secret holding only
//!   ciphertext. The agent opens it with the key-encryption key (`AGENT_KEK_FILE`, `kid:base64` of 32 bytes) and
//!   writes the plaintext to an in-memory volume, re-checking every 15 s, so rotation reaches running pods.
//! - **Discovery registration** (`AGENT_REGISTER=service:port`, `POD_IP`, `POD_NAME`). The pod registers itself with
//!   discovery-service, which publishes a selectorless Service and EndpointSlice; it re-registers every 60 s and
//!   deregisters on SIGTERM.
//!
//! `platform-agent project KEY=FILE...` encrypts each file and stores it in configuration-service (target SECRET).
//! `platform-agent ready` exits 0 once the ready file exists (the sidecar's startup probe).
//!
//! Platform calls use a client-credentials token (`AGENT_TOKEN_URL`, `AGENT_CLIENT_ID`, `AGENT_CLIENT_SECRET_FILE`).
//! Plaintext values, keys and tokens are never logged.
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{path::PathBuf, time::Duration};
use tokio::net::{TcpListener, TcpStream};

const SEALED_PREFIX: &str = "v1";

/// The key-encryption key: `kid:base64` of 32 bytes.
#[derive(Clone)]
struct Kek {
    id: String,
    key: [u8; 32],
}

impl Kek {
    fn parse(text: &str) -> Result<Kek> {
        let (id, encoded) = text
            .trim()
            .split_once(':')
            .context("key-encryption key must be kid:base64")?;
        ensure!(
            !id.is_empty() && !id.contains(':'),
            "invalid key-encryption key id"
        );
        let raw = STANDARD
            .decode(encoded)
            .context("key-encryption key is not base64")?;
        let key: [u8; 32] = raw
            .try_into()
            .map_err(|_| anyhow!("key-encryption key must be 32 bytes"))?;
        Ok(Kek {
            id: id.to_owned(),
            key,
        })
    }
    fn load() -> Result<Kek> {
        let path = env("AGENT_KEK_FILE")?;
        Kek::parse(&std::fs::read_to_string(&path).context("AGENT_KEK_FILE is unreadable")?)
    }
    fn cipher(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &self.key).expect("32-byte key"))
    }
    /// `v1:<nonce>:<ciphertext+tag>`, bound to the property key as associated data.
    fn seal(&self, property: &str, plaintext: &[u8]) -> Result<String> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow!("no randomness"))?;
        let mut buffer = plaintext.to_vec();
        self.cipher()
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(property.as_bytes()),
                &mut buffer,
            )
            .map_err(|_| anyhow!("encryption failed"))?;
        Ok(format!(
            "{SEALED_PREFIX}:{}:{}",
            STANDARD.encode(nonce),
            STANDARD.encode(buffer)
        ))
    }
    fn open(&self, property: &str, sealed: &str) -> Result<Vec<u8>> {
        let mut parts = sealed.trim().split(':');
        let (Some(SEALED_PREFIX), Some(nonce), Some(body), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("unknown ciphertext format");
        };
        let nonce: [u8; NONCE_LEN] = STANDARD
            .decode(nonce)?
            .try_into()
            .map_err(|_| anyhow!("invalid nonce length"))?;
        let mut buffer = STANDARD.decode(body)?;
        let plaintext = self
            .cipher()
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(property.as_bytes()),
                &mut buffer,
            )
            .map_err(|_| anyhow!("ciphertext does not open with this key"))?;
        Ok(plaintext.to_vec())
    }
}

fn env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is required"))
}

fn entries(name: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A client-credentials access token for the platform services.
async fn token(http: &reqwest::Client) -> Result<String> {
    let secret = std::fs::read_to_string(env("AGENT_CLIENT_SECRET_FILE")?)
        .context("client secret unreadable")?;
    let response = http
        .post(env("AGENT_TOKEN_URL")?)
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", env("AGENT_CLIENT_ID")?.as_str()),
            ("client_secret", secret.trim()),
        ])
        .send()
        .await?;
    ensure!(
        response.status().is_success(),
        "token request refused: {}",
        response.status()
    );
    let body: serde_json::Value = response.json().await?;
    body["access_token"]
        .as_str()
        .map(str::to_owned)
        .context("token response has no access_token")
}

// ---- issuer loopback ----

async fn forward(listen: String, target: String) -> Result<()> {
    let listener = TcpListener::bind(&listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    tracing::info!(%listen, %target, "forwarding");
    tokio::spawn(async move {
        loop {
            let Ok((mut inbound, _)) = listener.accept().await else {
                continue;
            };
            let target = target.clone();
            tokio::spawn(async move {
                match TcpStream::connect(&target).await {
                    Ok(mut outbound) => {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                    Err(error) => tracing::warn!(%target, %error, "forward target unreachable"),
                }
            });
        }
    });
    Ok(())
}

// ---- secret materialization ----

struct Materialization {
    property: String,
    source: PathBuf,
    target: PathBuf,
}

impl Materialization {
    fn parse(entry: &str) -> Result<Materialization> {
        let (left, target) = entry
            .split_once('=')
            .context("AGENT_MATERIALIZE entries are KEY@DIR=FILE")?;
        let (property, source) = left
            .split_once('@')
            .context("AGENT_MATERIALIZE entries are KEY@DIR=FILE")?;
        Ok(Materialization {
            property: property.into(),
            source: source.into(),
            target: target.into(),
        })
    }
    /// Opens the projected Secret and writes the plaintext if it changed. Returns whether it was written.
    fn apply(&self, kek: &Kek) -> Result<bool> {
        let key_id = std::fs::read_to_string(self.source.join("encryptionKeyId"))
            .with_context(|| format!("{}: projection not mounted", self.property))?;
        ensure!(
            key_id.trim() == kek.id,
            "{}: sealed with key {}, not {}",
            self.property,
            key_id.trim(),
            kek.id
        );
        // configuration-service stores the caller's ciphertext base64-encoded in the Secret.
        let projected = std::fs::read_to_string(self.source.join("encryptedValue"))?;
        let sealed = String::from_utf8(STANDARD.decode(projected.trim())?)?;
        let plaintext = kek.open(&self.property, &sealed)?;
        if std::fs::read(&self.target).ok().as_deref() == Some(plaintext.as_slice()) {
            return Ok(false);
        }
        let partial = self.target.with_extension("partial");
        std::fs::write(&partial, &plaintext)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&partial, &self.target)?;
        Ok(true)
    }
}

// ---- discovery registration ----

struct Registration {
    service: String,
    port: u16,
    host: String,
    instance: String,
    discovery: String,
}

impl Registration {
    fn from_env() -> Result<Option<Registration>> {
        let Ok(entry) = std::env::var("AGENT_REGISTER") else {
            return Ok(None);
        };
        let (service, port) = entry
            .split_once(':')
            .context("AGENT_REGISTER is service:port")?;
        Ok(Some(Registration {
            service: service.into(),
            port: port.parse().context("AGENT_REGISTER port")?,
            host: env("POD_IP")?,
            instance: env("POD_NAME")?,
            discovery: env("AGENT_DISCOVERY_URL")?.trim_end_matches('/').into(),
        }))
    }
    async fn register(&self, http: &reqwest::Client) -> Result<()> {
        let response = http
            .post(format!("{}/discovery/register", self.discovery))
            .bearer_auth(token(http).await?)
            .json(&serde_json::json!({
                "serviceName": self.service, "instanceId": self.instance, "host": self.host, "port": self.port,
                "healthPath": "/health/live", "metadata": {"registeredBy": "platform-agent"}
            }))
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "registration refused: {}",
            response.status()
        );
        Ok(())
    }
    async fn deregister(&self, http: &reqwest::Client) -> Result<()> {
        let response = http
            .delete(format!(
                "{}/discovery/deregister/{}/{}",
                self.discovery, self.service, self.instance
            ))
            .bearer_auth(token(http).await?)
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "deregistration refused: {}",
            response.status()
        );
        Ok(())
    }
}

async fn retry<T, F, Fut>(what: &str, mut attempt: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut delay = Duration::from_millis(500);
    loop {
        match attempt().await {
            Ok(value) => return value,
            Err(error) => {
                tracing::warn!(%error, "{what} failed; retrying");
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(10));
            }
        }
    }
}

async fn run() -> Result<()> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    for entry in entries("AGENT_FORWARD") {
        let (listen, target) = entry
            .split_once('=')
            .context("AGENT_FORWARD entries are LISTEN=TARGET")?;
        forward(listen.into(), target.into()).await?;
    }
    let materializations = entries("AGENT_MATERIALIZE")
        .iter()
        .map(|e| Materialization::parse(e))
        .collect::<Result<Vec<_>>>()?;
    let kek = if materializations.is_empty() {
        None
    } else {
        Some(Kek::load()?)
    };
    for m in &materializations {
        let kek = kek.clone().expect("loaded");
        retry(&format!("materializing {}", m.property), || {
            let kek = kek.clone();
            async move { m.apply(&kek).map(|_| ()) }
        })
        .await;
        tracing::info!(property = %m.property, "materialized");
    }
    let registration = Registration::from_env()?;
    if let Some(r) = &registration {
        retry("registration", || r.register(&http)).await;
        tracing::info!(service = %r.service, "registered");
    }
    if let Ok(ready) = std::env::var("AGENT_READY_FILE") {
        std::fs::write(&ready, b"ready\n").context("AGENT_READY_FILE is not writable")?;
    }
    let mut refresh = tokio::time::interval(Duration::from_secs(15));
    let mut ticks: u64 = 0;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            _ = refresh.tick() => {
                ticks += 1;
                if let Some(kek) = &kek {
                    for m in &materializations {
                        match m.apply(kek) {
                            Ok(true) => tracing::info!(property = %m.property, "rotated"),
                            Ok(false) => {}
                            Err(error) => tracing::warn!(property = %m.property, %error, "materialization check failed"),
                        }
                    }
                }
                if let (Some(r), true) = (&registration, ticks.is_multiple_of(4))
                    && let Err(error) = r.register(&http).await
                {
                    tracing::warn!(%error, "re-registration failed");
                }
            }
            _ = terminate.recv() => {
                if let Some(r) = &registration {
                    match r.deregister(&http).await {
                        Ok(()) => tracing::info!(service = %r.service, "deregistered"),
                        Err(error) => tracing::warn!(%error, "deregistration failed"),
                    }
                }
                return Ok(());
            }
        }
    }
}

async fn project(arguments: &[String]) -> Result<()> {
    ensure!(
        !arguments.is_empty(),
        "usage: platform-agent project KEY=FILE..."
    );
    let kek = Kek::load()?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let base = env("AGENT_CONFIGURATION_URL")?
        .trim_end_matches('/')
        .to_owned();
    for argument in arguments {
        let (key, file) = argument
            .split_once('=')
            .context("project arguments are KEY=FILE")?;
        let plaintext = std::fs::read(file).with_context(|| format!("{key}: source unreadable"))?;
        let sealed = kek.seal(key, &plaintext)?;
        retry(&format!("projecting {key}"), || {
            let (http, base, sealed, kek) = (&http, &base, &sealed, &kek);
            async move {
                let response = http
                    .post(format!("{base}/config"))
                    .bearer_auth(token(http).await?)
                    .json(&serde_json::json!({
                        "key": key, "encryptedValue": sealed, "encryptionKeyId": kek.id,
                        "storageTarget": "SECRET", "contentType": "text/plain"
                    }))
                    .send()
                    .await?;
                ensure!(
                    response.status().is_success(),
                    "configuration-service refused: {}",
                    response.status()
                );
                Ok(())
            }
        })
        .await;
        println!(
            "{key}: stored in configuration-service and projected as a Secret (ciphertext only)"
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(std::env::var("AGENT_LOG").unwrap_or_else(|_| "info".into()))
        .init();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("run") => run().await,
        Some("project") => project(&arguments[1..]).await,
        Some("ready") => {
            let ready = env("AGENT_READY_FILE")?;
            ensure!(std::path::Path::new(&ready).exists(), "not ready");
            Ok(())
        }
        _ => bail!("usage: platform-agent run | project KEY=FILE... | ready"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kek() -> Kek {
        Kek::parse(&format!("k1:{}", STANDARD.encode([7u8; 32]))).unwrap()
    }

    #[test]
    fn sealed_values_open_only_with_the_same_key_and_property() {
        let sealed = kek().seal("session-keys", b"secret line").unwrap();
        assert!(sealed.starts_with("v1:"));
        assert!(!sealed.contains("secret"));
        assert_eq!(kek().open("session-keys", &sealed).unwrap(), b"secret line");
        assert!(
            kek().open("other-property", &sealed).is_err(),
            "bound to its property"
        );
        let other = Kek::parse(&format!("k2:{}", STANDARD.encode([8u8; 32]))).unwrap();
        assert!(other.open("session-keys", &sealed).is_err());
        assert!(kek().open("session-keys", "v0:AA:BB").is_err());
    }

    #[test]
    fn keys_must_be_well_formed() {
        assert!(Kek::parse("no-separator").is_err());
        assert!(Kek::parse(&format!("k1:{}", STANDARD.encode([1u8; 16]))).is_err());
        assert!(Kek::parse(&format!(":{}", STANDARD.encode([1u8; 32]))).is_err());
    }

    #[test]
    fn materialization_writes_the_projected_plaintext_once() {
        let dir = std::env::temp_dir().join(format!("platform-agent-{}", std::process::id()));
        let source = dir.join("projected");
        std::fs::create_dir_all(&source).unwrap();
        let sealed = kek().seal("session-keys", b"k:abc\n").unwrap();
        std::fs::write(source.join("encryptedValue"), STANDARD.encode(sealed)).unwrap();
        std::fs::write(source.join("encryptionKeyId"), "k1").unwrap();
        let target = dir.join("session-keys");
        let m = Materialization::parse(&format!(
            "session-keys@{}={}",
            source.display(),
            target.display()
        ))
        .unwrap();
        assert!(m.apply(&kek()).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"k:abc\n");
        assert!(
            !m.apply(&kek()).unwrap(),
            "unchanged values are not rewritten"
        );
        std::fs::write(source.join("encryptionKeyId"), "k9").unwrap();
        assert!(m.apply(&kek()).is_err(), "a different key id is refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
