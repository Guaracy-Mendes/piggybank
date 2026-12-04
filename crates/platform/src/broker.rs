//! RabbitMQ transport for domain events (ADR 0003, contracts/asyncapi/piggybank.asyncapi.yaml).
//!
//! The database outbox, inbox, version checks, dead letters and audited replay stay the source of truth; the broker
//! only carries events. Topology, all names prefixed with the namespace (default `piggybank`):
//! - one durable topic exchange per producing module, `<ns>.<producer>`, routing key = event type;
//! - each producer exchange has an alternate exchange `<ns>.unrouted` (fanout, with a quorum queue), so an event with
//!   no matching consumer binding is kept rather than silently dropped;
//! - one durable quorum queue per consumer, `<ns>.<consumer>`, dead-lettering to `<ns>.dead-letter`;
//! - consumers declare their queues before the relay publishes, so no subscribed event is lost to a missing queue.
//!
//! Publishing waits for the broker's confirm before the outbox row is marked delivered. Consumers use prefetch 1 and
//! retry a failed event in place instead of requeueing it, which keeps per-aggregate order.
use crate::{database::Module, domain::EventEnvelope};
use anyhow::{Result, bail, ensure};
use lapin::{
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, Consumer,
    ExchangeKind,
    options::{
        BasicConsumeOptions, BasicPublishOptions, BasicQosOptions, ConfirmSelectOptions,
        ExchangeDeclareOptions, ExchangeDeleteOptions, QueueBindOptions, QueueDeclareOptions,
        QueueDeleteOptions,
    },
    types::{AMQPValue, FieldTable, LongString, ShortString},
};
use std::sync::Arc;

/// Modules that publish events; each owns one exchange.
pub const PRODUCERS: [Module; 10] = [
    Module::Platform,
    Module::Identity,
    Module::Core,
    Module::Controls,
    Module::Journeys,
    Module::Payments,
    Module::Finance,
    Module::Documents,
    Module::Data,
    Module::Simulator,
];

/// A consumer queue and the (producer, routing-key pattern) pairs bound to it.
#[derive(Clone, Debug)]
pub struct Subscription {
    pub consumer: &'static str,
    pub bindings: Vec<(Module, &'static str)>,
}

pub fn namespace() -> Result<String> {
    let value = std::env::var("BANK_EVENT_NAMESPACE").unwrap_or_else(|_| "piggybank".into());
    validate_name(&value)?;
    Ok(value)
}

pub fn broker_url() -> String {
    std::env::var("RABBITMQ_URL")
        .unwrap_or_else(|_| "amqp://piggybank:synthetic-rabbitmq-only@127.0.0.1:14672/%2f".into())
}

pub(crate) fn validate_name(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 128
            && value.split('.').all(|s| !s.is_empty())
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "Invalid local event namespace"
    );
    Ok(())
}

fn text(value: &str) -> AMQPValue {
    AMQPValue::LongString(LongString::from(value.to_owned()))
}

#[derive(Clone)]
pub struct Broker {
    connection: Arc<Connection>,
    publisher: Channel,
    namespace: String,
}

impl Broker {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_named(url, &namespace()?).await
    }

    /// Connects and declares the consumer topology. Every worker declares it at start, so several processes can
    /// declare the same quorum queue at once, and the broker may refuse one of them while that queue's cluster is
    /// still starting ("home node ... is down or inaccessible"). The refusal closes the channel, so each retry
    /// reconnects; declaration is idempotent.
    pub async fn connect_declared(url: &str, subscriptions: &[Subscription]) -> Result<Self> {
        let mut attempt = 0u64;
        loop {
            let declared = async {
                let broker = Self::connect(url).await?;
                broker.declare(subscriptions).await?;
                anyhow::Ok(broker)
            }
            .await;
            match declared {
                Ok(broker) => return Ok(broker),
                Err(error) if attempt < 5 => {
                    attempt += 1;
                    tracing::warn!(attempt, error = %error, "broker topology declaration failed; retrying");
                    tokio::time::sleep(std::time::Duration::from_millis(300 * attempt)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub async fn connect_named(url: &str, namespace: &str) -> Result<Self> {
        validate_name(namespace)?;
        let connection = Connection::connect(url, ConnectionProperties::default()).await?;
        let publisher = connection.create_channel().await?;
        publisher
            .confirm_select(ConfirmSelectOptions::default())
            .await?;
        Ok(Broker {
            connection: Arc::new(connection),
            publisher,
            namespace: namespace.to_owned(),
        })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    fn exchange(&self, producer: &str) -> String {
        format!("{}.{producer}", self.namespace)
    }

    fn queue(&self, consumer: &str) -> String {
        format!("{}.{consumer}", self.namespace)
    }

    fn unrouted(&self) -> String {
        format!("{}.unrouted", self.namespace)
    }

    fn dead_letter(&self) -> String {
        format!("{}.dead-letter", self.namespace)
    }

    async fn declare_exchange(
        &self,
        name: &str,
        kind: ExchangeKind,
        arguments: FieldTable,
    ) -> Result<()> {
        self.publisher
            .exchange_declare(
                name.into(),
                kind,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                arguments,
            )
            .await?;
        Ok(())
    }

    async fn declare_queue(&self, name: &str, arguments: FieldTable) -> Result<()> {
        self.publisher
            .queue_declare(
                name.into(),
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                arguments,
            )
            .await?;
        Ok(())
    }

    async fn bind(&self, queue: &str, exchange: &str, key: &str) -> Result<()> {
        self.publisher
            .queue_bind(
                queue.into(),
                exchange.into(),
                key.into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;
        Ok(())
    }

    /// Idempotently declares producer exchanges, the unrouted and dead-letter safety nets, and the given consumers'
    /// queues and bindings. Call before relaying so subscribed events always have a queue.
    pub async fn declare(&self, subscriptions: &[Subscription]) -> Result<()> {
        let quorum = || {
            let mut arguments = FieldTable::default();
            arguments.insert(ShortString::from("x-queue-type"), text("quorum"));
            arguments
        };
        self.declare_exchange(
            &self.unrouted(),
            ExchangeKind::Fanout,
            FieldTable::default(),
        )
        .await?;
        self.declare_queue(&self.unrouted(), quorum()).await?;
        self.bind(&self.unrouted(), &self.unrouted(), "").await?;
        self.declare_exchange(
            &self.dead_letter(),
            ExchangeKind::Topic,
            FieldTable::default(),
        )
        .await?;
        self.declare_queue(&self.dead_letter(), quorum()).await?;
        self.bind(&self.dead_letter(), &self.dead_letter(), "#")
            .await?;
        for producer in PRODUCERS {
            let mut arguments = FieldTable::default();
            arguments.insert(
                ShortString::from("alternate-exchange"),
                text(&self.unrouted()),
            );
            self.declare_exchange(
                &self.exchange(producer.name()),
                ExchangeKind::Topic,
                arguments,
            )
            .await?;
        }
        for subscription in subscriptions {
            validate_name(subscription.consumer)?;
            let queue = self.queue(subscription.consumer);
            let mut arguments = quorum();
            arguments.insert(
                ShortString::from("x-dead-letter-exchange"),
                text(&self.dead_letter()),
            );
            // Unlimited redelivery: a transient database failure must never push an event to the dead letters.
            arguments.insert(
                ShortString::from("x-delivery-limit"),
                AMQPValue::LongInt(-1),
            );
            self.declare_queue(&queue, arguments).await?;
            for (producer, key) in &subscription.bindings {
                self.bind(&queue, &self.exchange(producer.name()), key)
                    .await?;
            }
        }
        Ok(())
    }

    /// Publishes one event and waits for the broker's confirm. A negative or missing confirm is an error, so the
    /// caller leaves the outbox row undelivered and retries.
    pub async fn publish(&self, event: &EventEnvelope) -> Result<()> {
        ensure!(
            PRODUCERS.iter().any(|m| m.name() == event.producer),
            "Unknown event producer"
        );
        let body = serde_json::to_vec(event)?;
        let properties = BasicProperties::default()
            .with_content_type(ShortString::from("application/json"))
            .with_delivery_mode(2)
            .with_message_id(ShortString::from(event.event_id.to_string()))
            .with_type(ShortString::from(event.event_type.clone()))
            .with_app_id(ShortString::from(event.producer.clone()));
        let confirmation = self
            .publisher
            .basic_publish(
                self.exchange(&event.producer).into(),
                event.event_type.clone().into(),
                BasicPublishOptions::default(),
                &body,
                properties,
            )
            .await?
            .await?;
        match confirmation {
            Confirmation::Ack(_) => Ok(()),
            Confirmation::Nack(_) => bail!("Broker rejected the event"),
            Confirmation::NotRequested => bail!("Publisher confirms are required"),
        }
    }

    /// Opens a consumer on its own channel with prefetch 1 (ordered, one in flight).
    pub async fn subscribe(&self, subscription: &Subscription) -> Result<Consumer> {
        let channel = self.connection.create_channel().await?;
        channel.basic_qos(1, BasicQosOptions::default()).await?;
        Ok(channel
            .basic_consume(
                self.queue(subscription.consumer).into(),
                subscription.consumer.into(),
                BasicConsumeOptions::default(),
                FieldTable::default(),
            )
            .await?)
    }

    /// Closes the connection; unacknowledged deliveries return to their queues (used to simulate a crash).
    pub async fn close(&self) -> Result<()> {
        self.connection.close(200, "closing".into()).await?;
        Ok(())
    }

    /// True while the connection is open; used by the diagnostic probe.
    pub fn connected(&self) -> bool {
        self.connection.status().connected()
    }

    /// Removes a namespace's queues and exchanges (disposable test namespaces only). Each deletion uses its own
    /// channel because the broker closes a channel on a missing object; missing objects are not an error here.
    pub async fn delete_namespace(&self, subscriptions: &[Subscription]) -> Result<usize> {
        let mut removed = 0;
        let mut queues: Vec<String> = subscriptions
            .iter()
            .map(|s| self.queue(s.consumer))
            .collect();
        queues.extend([self.unrouted(), self.dead_letter()]);
        for queue in queues {
            let channel = self.connection.create_channel().await?;
            if channel
                .queue_delete(queue.into(), QueueDeleteOptions::default())
                .await
                .is_ok()
            {
                removed += 1;
            }
        }
        let mut exchanges: Vec<String> =
            PRODUCERS.iter().map(|p| self.exchange(p.name())).collect();
        exchanges.extend([self.unrouted(), self.dead_letter()]);
        for exchange in exchanges {
            let channel = self.connection.create_channel().await?;
            if channel
                .exchange_delete(exchange.into(), ExchangeDeleteOptions::default())
                .await
                .is_ok()
            {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_validated() {
        assert!(validate_name("piggybank").is_ok());
        assert!(validate_name("bank.http_test_0f").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a..b").is_err());
        assert!(validate_name("a b").is_err());
        assert!(validate_name(&"x".repeat(129)).is_err());
    }

    #[test]
    fn every_module_that_stages_events_has_an_exchange() {
        let names: Vec<_> = PRODUCERS.iter().map(|m| m.name()).collect();
        for module in [
            "platform",
            "identity",
            "core",
            "controls",
            "journeys",
            "payments",
            "finance",
            "documents",
            "data",
            "simulator",
        ] {
            assert!(names.contains(&module), "{module} missing");
        }
    }
}
