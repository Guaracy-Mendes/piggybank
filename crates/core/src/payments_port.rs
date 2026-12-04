//! What payments asks of the ledger (P5 step 8C, ADR 0003): account authority, receiving references and receivers,
//! payment products, accounts and delegations, available balance, holds and releases, internal payment execution
//! and receipts, external (rail) reservations, routes, submission and finality, positions for reconciliation,
//! inbound credits, returns and batch postings. In process where this process may hold the ledger's role, otherwise
//! through the ledger's internal API (`/internal/v1/ledger/payments/...`).
//!
//! Core is the sole money authority either way. Execution keeps its independent gate: in process the ledger asks
//! payments' `PaymentPolicy` or `CreditPolicy` when it needs a permit; through the API payments presents the permit
//! with the request (`PresentedPermit`), and the ledger checks it exactly as it checks the policy's answer (bound to
//! the request's digest and unexpired). Before presenting one, the remote path asks for the existing receipt,
//! reservation or allocation, as the ledger does in process, so a replay never needs a current permit.
use crate::{
    Core,
    accounts::{AccountState, AccountSummary},
    credit::{CreditPolicy, CreditRecord, ReturnSummary},
    delegation::DelegatedAccount,
    finality::FinancialFinality,
    payments::{ExecutionPermit, InternalInstruction, PaymentPolicy},
    products::ProductVersion,
    rail::Reservation,
    reconciliation::ExternalPosition,
};
use anyhow::{Result, ensure};
use bank_controls::entitlements::{Action, Entitlements, ResourceAuthority};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    authenticity::SignedDocument,
    database::Module,
    domain::{AccountId, ActorContext, Money, PartyId, fingerprint},
    service::Service,
};
use bank_rails::CreditEvidence;
use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone)]
pub enum PaymentLedger {
    Local { core: Core, controls: Entitlements },
    Remote(ServiceClient),
}

/// The permit payments presented with an execution request.
pub struct PresentedPermit(pub ExecutionPermit);

impl PaymentPolicy for PresentedPermit {
    fn validate<'a>(
        &'a self,
        _: &'a InternalInstruction,
    ) -> BoxFuture<'a, Result<ExecutionPermit>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

impl CreditPolicy for PresentedPermit {
    fn validate<'a>(&'a self, _: &'a CreditEvidence) -> BoxFuture<'a, Result<ExecutionPermit>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hold {
    pub operation_id: Uuid,
    pub account_id: AccountId,
    pub amount: Money,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Posting {
    pub entry_id: Uuid,
    pub account_id: AccountId,
    pub amount: Money,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchRef {
    pub batch_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaybeBatch {
    pub batch_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Permitted<T> {
    pub request: T,
    pub permit: ExecutionPermit,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaybeReservation {
    pub reservation: Option<Reservation>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Submission {
    pub instruction: InternalInstruction,
    pub until: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteRequest {
    pub instruction: InternalInstruction,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonexecution: Option<SignedDocument>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub provider: String,
    pub attempt: i32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaybeFinality {
    pub finality: Option<FinancialFinality>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Finalization {
    pub instruction: InternalInstruction,
    pub packet: SignedDocument,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaybeCredit {
    pub credit: Option<CreditRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Destination {
    pub destination: Option<(AccountId, ActorContext)>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Readiness {
    pub ready: bool,
    pub version: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reference {
    pub reference: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountRef {
    pub account_id: AccountId,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    pub state: String,
}

/// The available balance of the ledger's balance answer (the rest of it is ignored here).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Available {
    available: Money,
}

const BASE: &str = "/internal/v1/ledger/payments";

impl PaymentLedger {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            Self::Local {
                core: Core::new(Module::Core.connect().await?),
                controls: Entitlements::new(Module::Controls.connect().await?),
            }
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    async fn get<T: serde::de::DeserializeOwned>(client: &ServiceClient, path: &str) -> Result<T> {
        client
            .get(Service::Ledger, &format!("{BASE}{path}"), None)
            .await
    }

    async fn post<T: serde::de::DeserializeOwned, B: Serialize>(
        client: &ServiceClient,
        path: &str,
        body: &B,
    ) -> Result<T> {
        client
            .post(Service::Ledger, &format!("{BASE}{path}"), None, body)
            .await
    }

    // ----- accounts and authority -----

    /// Who may act on the account, for controls' decision.
    pub async fn authority(&self, account: AccountId, action: Action) -> Result<ResourceAuthority> {
        match self {
            Self::Local { core, .. } => core.authority(account, action).await,
            Self::Remote(client) => {
                let path = format!(
                    "/internal/v1/ledger/accounts/{account}/authority?action={}",
                    action.code()
                );
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    /// The account's receiving reference, for an actor the ledger lets read it.
    pub async fn receiving_reference(
        &self,
        actor: &ActorContext,
        account: AccountId,
    ) -> Result<String> {
        match self {
            Self::Local { core, controls } => {
                core.receiving_reference(actor, controls, account).await
            }
            Self::Remote(client) => {
                let path = format!("{BASE}/accounts/{account}/receiving-reference");
                let answer: Reference = client.get(Service::Ledger, &path, Some(actor)).await?;
                Ok(answer.reference)
            }
        }
    }

    pub async fn resolve_receiver(&self, reference: &str) -> Result<AccountId> {
        match self {
            Self::Local { core, .. } => core.resolve_receiver(reference).await,
            Self::Remote(client) => {
                let body = Reference {
                    reference: reference.into(),
                };
                let answer: AccountRef = Self::post(client, "/receivers", &body).await?;
                Ok(answer.account_id)
            }
        }
    }

    pub async fn payment_product(&self, account: AccountId) -> Result<ProductVersion> {
        match self {
            Self::Local { core, .. } => core.payment_product(account).await,
            Self::Remote(client) => {
                Self::get(client, &format!("/accounts/{account}/product")).await
            }
        }
    }

    pub async fn accounts_for(&self, person: PartyId) -> Result<Vec<AccountSummary>> {
        match self {
            Self::Local { core, .. } => core.accounts_for(person).await,
            Self::Remote(client) => {
                let path = format!("/internal/v1/ledger/people/{}/accounts", person.0);
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn delegated_accounts(&self, person: PartyId) -> Result<Vec<DelegatedAccount>> {
        match self {
            Self::Local { core, .. } => core.delegated_accounts(person).await,
            Self::Remote(client) => {
                Self::get(client, &format!("/people/{}/delegated-accounts", person.0)).await
            }
        }
    }

    pub async fn account_state(&self, account: AccountId) -> Result<AccountState> {
        match self {
            Self::Local { core, .. } => core.account_state(account).await,
            Self::Remote(client) => Self::get(client, &format!("/accounts/{account}/state")).await,
        }
    }

    /// The account's available balance.
    pub async fn available(&self, account: AccountId) -> Result<Money> {
        match self {
            Self::Local { core, .. } => Ok(core.balance(account).await?.available),
            Self::Remote(client) => {
                let path = format!("/internal/v1/ledger/accounts/{account}/balance");
                let balance: Available = client.get(Service::Ledger, &path, None).await?;
                Ok(balance.available)
            }
        }
    }

    // ----- holds, internal payments and batch postings -----

    pub async fn reserve(&self, operation: Uuid, account: AccountId, amount: Money) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.reserve(operation, account, amount).await,
            Self::Remote(client) => {
                let body = Hold {
                    operation_id: operation,
                    account_id: account,
                    amount,
                };
                Self::post(client, "/holds", &body).await
            }
        }
    }

    pub async fn release(&self, operation: Uuid) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.release(operation).await,
            Self::Remote(client) => {
                Self::post(
                    client,
                    &format!("/holds/{operation}/release"),
                    &serde_json::json!({}),
                )
                .await
            }
        }
    }

    /// The batch that booked this internal instruction, if any.
    pub async fn payment_receipt(&self, instruction: &InternalInstruction) -> Result<Option<Uuid>> {
        match self {
            Self::Local { core, .. } => core.payment_receipt(instruction).await,
            Self::Remote(client) => {
                let answer: MaybeBatch =
                    Self::post(client, "/internal-payments/receipt", instruction).await?;
                Ok(answer.batch_id)
            }
        }
    }

    pub async fn execute_internal_payment<P: PaymentPolicy>(
        &self,
        instruction: &InternalInstruction,
        policy: &P,
    ) -> Result<Uuid> {
        match self {
            Self::Local { core, .. } => core.execute_internal_payment(instruction, policy).await,
            Self::Remote(client) => {
                if let Some(batch) = self.payment_receipt(instruction).await? {
                    return Ok(batch);
                }
                let body = Permitted {
                    request: instruction.clone(),
                    permit: policy.validate(instruction).await?,
                };
                let booked: BatchRef = Self::post(client, "/internal-payments", &body).await?;
                Ok(booked.batch_id)
            }
        }
    }

    pub async fn atm_withdrawal(
        &self,
        authorization: Uuid,
        account: AccountId,
        amount: Money,
    ) -> Result<Uuid> {
        match self {
            Self::Local { core, .. } => core.atm_withdrawal(authorization, account, amount).await,
            Self::Remote(client) => {
                let body = Hold {
                    operation_id: authorization,
                    account_id: account,
                    amount,
                };
                let booked: BatchRef = Self::post(client, "/atm-withdrawals", &body).await?;
                Ok(booked.batch_id)
            }
        }
    }

    pub async fn batch_credit(
        &self,
        entry: Uuid,
        account: AccountId,
        amount: Money,
    ) -> Result<Uuid> {
        match self {
            Self::Local { core, .. } => core.batch_credit(entry, account, amount).await,
            Self::Remote(client) => {
                let body = Posting {
                    entry_id: entry,
                    account_id: account,
                    amount,
                    original_id: None,
                };
                let booked: BatchRef = Self::post(client, "/batch-credits", &body).await?;
                Ok(booked.batch_id)
            }
        }
    }

    pub async fn batch_return(
        &self,
        entry: Uuid,
        account: AccountId,
        amount: Money,
        original: Uuid,
    ) -> Result<Uuid> {
        match self {
            Self::Local { core, .. } => core.batch_return(entry, account, amount, original).await,
            Self::Remote(client) => {
                let body = Posting {
                    entry_id: entry,
                    account_id: account,
                    amount,
                    original_id: Some(original),
                };
                let booked: BatchRef = Self::post(client, "/batch-returns", &body).await?;
                Ok(booked.batch_id)
            }
        }
    }

    // ----- external (rail) payments -----

    pub async fn external_reservation(
        &self,
        instruction: &InternalInstruction,
    ) -> Result<Option<Reservation>> {
        match self {
            Self::Local { core, .. } => core.external_reservation(instruction).await,
            Self::Remote(client) => {
                let answer: MaybeReservation =
                    Self::post(client, "/external/reservation", instruction).await?;
                Ok(answer.reservation)
            }
        }
    }

    pub async fn reserve_external_payment<P: PaymentPolicy>(
        &self,
        instruction: &InternalInstruction,
        policy: &P,
    ) -> Result<Reservation> {
        match self {
            Self::Local { core, .. } => core.reserve_external_payment(instruction, policy).await,
            Self::Remote(client) => {
                if let Some(prior) = self.external_reservation(instruction).await? {
                    ensure!(
                        prior.state != "RELEASED",
                        "Original reservation was released"
                    );
                    return Ok(prior);
                }
                let body = Permitted {
                    request: instruction.clone(),
                    permit: policy.validate(instruction).await?,
                };
                Self::post(client, "/external/reservations", &body).await
            }
        }
    }

    pub async fn release_external_unsubmitted(
        &self,
        instruction: &InternalInstruction,
    ) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.release_external_unsubmitted(instruction).await,
            Self::Remote(client) => Self::post(client, "/external/releases", instruction).await,
        }
    }

    pub async fn mark_external_submitted(
        &self,
        instruction: &InternalInstruction,
        until: DateTime<Utc>,
    ) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.mark_external_submitted(instruction, until).await,
            Self::Remote(client) => {
                let body = Submission {
                    instruction: instruction.clone(),
                    until,
                };
                Self::post(client, "/external/submissions", &body).await
            }
        }
    }

    /// The current route (provider and attempt), re-routing only on the current provider's signed non-execution.
    pub async fn route_external(
        &self,
        instruction: &InternalInstruction,
        provider: &str,
        nonexecution: Option<&SignedDocument>,
    ) -> Result<(String, i32)> {
        match self {
            Self::Local { core, .. } => {
                core.route_external(instruction, provider, nonexecution)
                    .await
            }
            Self::Remote(client) => {
                let body = RouteRequest {
                    instruction: instruction.clone(),
                    provider: provider.into(),
                    nonexecution: nonexecution.cloned(),
                };
                let route: Route = Self::post(client, "/external/routes", &body).await?;
                Ok((route.provider, route.attempt))
            }
        }
    }

    pub async fn external_finality(
        &self,
        instruction: &InternalInstruction,
    ) -> Result<Option<FinancialFinality>> {
        match self {
            Self::Local { core, .. } => core.external_finality(instruction).await,
            Self::Remote(client) => {
                let answer: MaybeFinality =
                    Self::post(client, "/external/finality", instruction).await?;
                Ok(answer.finality)
            }
        }
    }

    pub async fn finalize_external(
        &self,
        instruction: &InternalInstruction,
        packet: &SignedDocument,
    ) -> Result<FinancialFinality> {
        match self {
            Self::Local { core, .. } => core.finalize_external(instruction, packet).await,
            Self::Remote(client) => {
                let body = Finalization {
                    instruction: instruction.clone(),
                    packet: packet.clone(),
                };
                Self::post(client, "/external/finalizations", &body).await
            }
        }
    }

    pub async fn external_positions(&self, after: Uuid) -> Result<Vec<ExternalPosition>> {
        match self {
            Self::Local { core, .. } => core.external_positions(after).await,
            Self::Remote(client) => {
                Self::get(client, &format!("/external/positions?after={after}")).await
            }
        }
    }

    // ----- inbound credits and returns -----

    pub async fn record_rail_credit(&self, packet: &SignedDocument) -> Result<CreditRecord> {
        match self {
            Self::Local { core, .. } => core.record_rail_credit(packet).await,
            Self::Remote(client) => Self::post(client, "/credits", packet).await,
        }
    }

    pub async fn credit_record(&self, id: Uuid) -> Result<Option<CreditRecord>> {
        match self {
            Self::Local { core, .. } => core.credit_record(id).await,
            Self::Remote(client) => {
                let answer: MaybeCredit = Self::get(client, &format!("/credits/{id}")).await?;
                Ok(answer.credit)
            }
        }
    }

    pub async fn credit_destination(
        &self,
        e: &CreditEvidence,
    ) -> Result<Option<(AccountId, ActorContext)>> {
        match self {
            Self::Local { core, .. } => core.credit_destination(e).await,
            Self::Remote(client) => {
                let answer: Destination = Self::post(client, "/credits/destination", e).await?;
                Ok(answer.destination)
            }
        }
    }

    pub async fn credit_target_ready(&self, account: AccountId) -> Result<(bool, i64)> {
        match self {
            Self::Local { core, .. } => core.credit_target_ready(account).await,
            Self::Remote(client) => {
                let answer: Readiness =
                    Self::get(client, &format!("/accounts/{account}/credit-readiness")).await?;
                Ok((answer.ready, answer.version))
            }
        }
    }

    pub async fn allocate_rail_credit<P: CreditPolicy>(
        &self,
        e: &CreditEvidence,
        policy: &P,
    ) -> Result<CreditRecord> {
        match self {
            Self::Local { core, .. } => core.allocate_rail_credit(e, policy).await,
            Self::Remote(client) => {
                if let Some(prior) = self.credit_record(e.movement_id).await? {
                    ensure!(
                        prior.request_digest == fingerprint(e)?,
                        "Credit allocation scope conflict"
                    );
                    if prior.allocation_batch_id.is_some() {
                        return Ok(prior);
                    }
                }
                let body = Permitted {
                    request: e.clone(),
                    permit: policy.validate(e).await?,
                };
                Self::post(client, "/credits/allocations", &body).await
            }
        }
    }

    pub async fn payment_returns(&self, payment: Uuid) -> Result<ReturnSummary> {
        match self {
            Self::Local { core, .. } => core.payment_returns(payment).await,
            Self::Remote(client) => Self::get(client, &format!("/returns/{payment}")).await,
        }
    }

    /// The state of the original payment a return refers to.
    pub async fn return_original_state(&self, payment: Uuid) -> Result<String> {
        match self {
            Self::Local { core, .. } => core.return_original_state(payment).await,
            Self::Remote(client) => {
                let answer: State =
                    Self::get(client, &format!("/returns/{payment}/original-state")).await?;
                Ok(answer.state)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presented_permits_and_holds_round_trip_unchanged() {
        let permit = ExecutionPermit {
            request_digest: "a".repeat(64),
            valid_until: Utc::now(),
        };
        let body = Permitted {
            request: Hold {
                operation_id: Uuid::new_v4(),
                account_id: AccountId::new(),
                amount: Money::new(1250, bank_platform::domain::Currency::synthetic()),
            },
            permit: permit.clone(),
        };
        let back: Permitted<Hold> =
            serde_json::from_value(serde_json::to_value(&body).unwrap()).unwrap();
        assert_eq!(back.permit.request_digest, permit.request_digest);
        assert_eq!(back.permit.valid_until, permit.valid_until);
        assert_eq!(back.request.operation_id, body.request.operation_id);
        // A presented permit is the ledger's policy answer: exactly what payments sent.
        assert_eq!(
            PresentedPermit(back.permit).0.request_digest,
            permit.request_digest
        );
    }
}
