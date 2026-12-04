//! Drop only a generated HTTP test namespace's RabbitMQ queues and exchanges after all fixture processes stop.
use bank_platform::broker::{Broker, broker_url};

#[path = "../subscriptions.rs"]
mod subscriptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = bank_platform::config::Config::load(4181)?;
    let suffix = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("HTTP test UUID required"))?;
    anyhow::ensure!(
        suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()),
        "Only generated test namespaces can be removed"
    );
    uuid::Uuid::parse_str(&suffix)?;
    let broker = Broker::connect_named(&broker_url(), &format!("bank.http_test_{suffix}")).await?;
    // Every queue the worker declares (the same list it uses).
    let subscriptions = subscriptions::subscriptions();
    broker.delete_namespace(&subscriptions).await?;
    Ok(())
}
