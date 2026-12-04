//! The outflow histories and warehouse watermark finance's liquidity forecasting needs (P5 step 7A, ADR 0003). Data
//! computes them from its warehouse in one snapshot (`data.liquidity_facts`); finance asks in process where it may hold
//! data's role, otherwise through `POST /internal/v1/data/liquidity-facts`.
//!
//! A request is `{"businessDate", "days", "kinds", "factCut"?}`. The answer is `{"observedAt", "histories": [...],
//! "watermark": {"checkedAt", "highWater"}}`, one history per request, in order.
use anyhow::{Result, ensure};
use bank_identity::internal::ServiceClient;
use bank_platform::{database::Module, service::Service};
use serde_json::{Value, json};
use sqlx::PgPool;

#[derive(Clone)]
pub enum LiquidityFacts {
    Local(PgPool),
    Remote(ServiceClient),
}

impl LiquidityFacts {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Data) {
            Self::Local(Module::Data.connect().await?)
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    pub async fn facts(&self, requests: &Value) -> Result<Value> {
        let facts: Value = match self {
            Self::Local(pool) => {
                sqlx::query_scalar("SELECT data.liquidity_facts($1)")
                    .bind(requests)
                    .fetch_one(pool)
                    .await?
            }
            Self::Remote(client) => {
                client
                    .post(
                        Service::Data,
                        "/internal/v1/data/liquidity-facts",
                        None,
                        &json!({"requests": requests}),
                    )
                    .await?
            }
        };
        ensure!(
            facts["histories"].as_array().map(Vec::len) == requests.as_array().map(Vec::len),
            "Liquidity facts do not answer every request"
        );
        Ok(facts)
    }
}
