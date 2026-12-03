//! What a decoupled service needs from data it does not own (ADR 0003, P5 later steps).
//!
//! Each facade calls the owner's library directly when this process may hold the owner's role (the co-located `all`
//! deployment and services not yet decoupled), and the owner's internal API otherwise (`internal.rs`). Both paths
//! return the same values, so the routes do not know which one served them. The owner keeps every authorization and
//! invariant: a facade only carries the request.
use anyhow::Result;
use bank_controls::entitlements::{Action, Entitlements, ResourceAuthority};
use bank_core::{Core, accounts::AccountSummary, inquiry::HistoryCursor, products::ProductVersion};
use bank_documents::{Terms, TermsDraft};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::{AccountId, ActorContext, Money, PartyId},
    service::Service,
};
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

/// The ledger (Core): accounts, authority, balances, history, restrictions and product versions.
#[derive(Clone)]
pub enum Ledger {
    Local { core: Core, controls: Entitlements },
    Remote(ServiceClient),
}

impl Ledger {
    /// In process only where this process may hold the ledger's role, and then (never decoupled) controls' too.
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            Ledger::Local {
                core: Core::new(Module::Core.connect().await?),
                controls: Entitlements::new(Module::Controls.connect().await?),
            }
        } else {
            Ledger::Remote(ServiceClient::new()?)
        })
    }

    pub async fn accounts_for(&self, person: PartyId) -> Result<Vec<AccountSummary>> {
        match self {
            Ledger::Local { core, .. } => core.accounts_for(person).await,
            Ledger::Remote(client) => {
                client
                    .get(
                        Service::Ledger,
                        &format!("/internal/v1/ledger/people/{person}/accounts"),
                        None,
                    )
                    .await
            }
        }
    }

    pub async fn authority(&self, account: AccountId, action: Action) -> Result<ResourceAuthority> {
        match self {
            Ledger::Local { core, .. } => core.authority(account, action).await,
            Ledger::Remote(client) => {
                let path = format!(
                    "/internal/v1/ledger/accounts/{account}/authority?action={}",
                    action.code()
                );
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn balance(&self, account: AccountId) -> Result<Value> {
        match self {
            Ledger::Local { core, .. } => Ok(json!(core.balance(account).await?)),
            Ledger::Remote(client) => {
                client
                    .get(
                        Service::Ledger,
                        &format!("/internal/v1/ledger/accounts/{account}/balance"),
                        None,
                    )
                    .await
            }
        }
    }

    pub async fn history(
        &self,
        actor: &ActorContext,
        account: AccountId,
        range: (NaiveDate, NaiveDate),
        limit: i64,
        cursor: Option<HistoryCursor>,
    ) -> Result<Value> {
        match self {
            Ledger::Local { core, controls } => Ok(json!(
                core.history(actor, controls, account, range, limit, cursor)
                    .await?
            )),
            Ledger::Remote(client) => {
                let mut path = format!(
                    "/internal/v1/ledger/accounts/{account}/history?from={}&to={}&limit={limit}",
                    range.0, range.1
                );
                if let Some(c) = cursor {
                    path.push_str(&format!("&snapshotId={}&after={}", c.snapshot_id, c.after));
                }
                client.get(Service::Ledger, &path, Some(actor)).await
            }
        }
    }

    pub async fn restrict(
        &self,
        actor: &ActorContext,
        account: AccountId,
        debit: bool,
        credit: bool,
    ) -> Result<()> {
        match self {
            Ledger::Local { core, controls } => {
                core.restrict(actor, controls, account, debit, credit).await
            }
            Ledger::Remote(client) => {
                let path = format!("/internal/v1/ledger/accounts/{account}/restriction");
                let body = json!({"debitBlocked": debit, "creditBlocked": credit});
                client
                    .post::<Value, _>(Service::Ledger, &path, Some(actor), &body)
                    .await
                    .map(|_| ())
            }
        }
    }

    /// Whether an issuer subject is a known customer, recent contact changes and owned accounts (recovery scoring).
    pub async fn recovery_facts(
        &self,
        issuer: &str,
        subject: &str,
        person: PartyId,
    ) -> Result<Value> {
        match self {
            Ledger::Local { core, .. } => core.recovery_facts(issuer, subject, person).await,
            Ledger::Remote(client) => {
                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("issuer", issuer)
                    .append_pair("subject", subject)
                    .append_pair("person", &person.0.to_string())
                    .finish();
                client
                    .get(
                        Service::Ledger,
                        &format!("/internal/v1/ledger/recovery-facts?{query}"),
                        None,
                    )
                    .await
            }
        }
    }

    /// A published product version.
    pub async fn product(&self, id: Uuid) -> Result<ProductVersion> {
        match self {
            Ledger::Local { core, .. } => core.product(id).await,
            Ledger::Remote(client) => {
                let path = format!("/internal/v1/ledger/product-versions/{id}");
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn publish_product(
        &self,
        actor: &ActorContext,
        proposal: Uuid,
        product: &ProductVersion,
    ) -> Result<()> {
        match self {
            Ledger::Local { core, controls } => {
                core.publish_product(controls, actor, proposal, product)
                    .await
            }
            Ledger::Remote(client) => {
                let path = format!("/internal/v1/ledger/products/{proposal}/publication");
                client
                    .post::<Value, _>(Service::Ledger, &path, Some(actor), product)
                    .await
                    .map(|_| ())
            }
        }
    }
}

/// Payments: what a consented partner may see of the customer's recipients and of payments it drafted.
#[derive(Clone)]
pub enum PaymentsView {
    Local(Arc<bank_payments::Payments>),
    Remote(ServiceClient),
}

/// Labels and identifiers only: receiving references stay inside the bank.
pub fn partner_beneficiaries(list: &[bank_payments::Beneficiary]) -> Value {
    json!({"beneficiaries": list.iter().filter(|b| b.state == "VERIFIED")
        .map(|b| json!({"id": b.id, "label": b.label})).collect::<Vec<_>>()})
}

pub fn partner_payment(p: &bank_payments::PaymentStatus) -> Value {
    json!({"id": p.id, "quoteId": p.quote_id, "state": p.state, "reasonCode": p.reason_code, "total": p.total,
           "payerAccountId": p.details.payer_account_id, "beneficiaryId": p.details.beneficiary_id,
           "customerApprovalRequired": p.state == "DRAFT", "expiresAt": p.expires_at, "updatedAt": p.updated_at})
}

impl PaymentsView {
    pub async fn new(
        service: Service,
        local: impl AsyncFnOnce() -> Result<Arc<bank_payments::Payments>>,
    ) -> Result<Self> {
        Ok(if service.may_use(Module::Payments) {
            PaymentsView::Local(local().await?)
        } else {
            PaymentsView::Remote(ServiceClient::new()?)
        })
    }

    pub async fn partner_beneficiaries(&self, actor: &ActorContext) -> Result<Value> {
        match self {
            PaymentsView::Local(p) => Ok(partner_beneficiaries(&p.beneficiaries(actor).await?)),
            PaymentsView::Remote(client) => {
                client
                    .get(
                        Service::Payments,
                        "/internal/v1/payments/partner/beneficiaries",
                        Some(actor),
                    )
                    .await
            }
        }
    }

    pub async fn quote(
        &self,
        actor: &ActorContext,
        payer: AccountId,
        beneficiary: Uuid,
        amount: Money,
        requested: NaiveDate,
    ) -> Result<Value> {
        match self {
            PaymentsView::Local(p) => Ok(json!(
                p.quote(actor, payer, beneficiary, amount, requested)
                    .await?
            )),
            PaymentsView::Remote(client) => {
                let body = json!({"payerAccountId": payer, "beneficiaryId": beneficiary, "amount": amount,
                                  "requestedDate": requested});
                client
                    .post(
                        Service::Payments,
                        "/internal/v1/payments/partner/quotes",
                        Some(actor),
                        &body,
                    )
                    .await
            }
        }
    }

    /// Idempotent by `request_key`, so a repeated call returns the same draft.
    pub async fn draft(
        &self,
        actor: &ActorContext,
        request_key: Uuid,
        quote: Uuid,
    ) -> Result<Value> {
        match self {
            PaymentsView::Local(p) => Ok(partner_payment(
                &p.create_intent(actor, request_key, quote).await?,
            )),
            PaymentsView::Remote(client) => {
                let body = json!({"requestKey": request_key, "quoteId": quote});
                client
                    .post(
                        Service::Payments,
                        "/internal/v1/payments/partner/payments",
                        Some(actor),
                        &body,
                    )
                    .await
            }
        }
    }

    pub async fn partner_payment(&self, actor: &ActorContext, id: Uuid) -> Result<Value> {
        match self {
            PaymentsView::Local(p) => Ok(partner_payment(&p.partner_detail(actor, id).await?)),
            PaymentsView::Remote(client) => {
                client
                    .get(
                        Service::Payments,
                        &format!("/internal/v1/payments/partner/payments/{id}"),
                        Some(actor),
                    )
                    .await
            }
        }
    }
}

/// Documents: publication of approved product terms.
#[derive(Clone)]
pub enum TermsPublisher {
    Local {
        terms: Terms,
        core: Core,
        controls: Entitlements,
    },
    Remote(ServiceClient),
}

impl TermsPublisher {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(
            if service.may_use(Module::Documents) && service.may_use(Module::Core) {
                TermsPublisher::Local {
                    terms: Terms::new(Module::Documents.connect().await?),
                    core: Core::new(Module::Core.connect().await?),
                    controls: Entitlements::new(Module::Controls.connect().await?),
                }
            } else {
                TermsPublisher::Remote(ServiceClient::new()?)
            },
        )
    }

    pub async fn publish(
        &self,
        actor: &ActorContext,
        proposal: Uuid,
        draft: &TermsDraft,
    ) -> Result<()> {
        match self {
            TermsPublisher::Local {
                terms,
                core,
                controls,
            } => {
                terms
                    .publish(
                        async |id| core.product(id).await,
                        &controls.clone().into(),
                        actor,
                        proposal,
                        draft,
                    )
                    .await
            }
            TermsPublisher::Remote(client) => {
                let path = format!("/internal/v1/documents/terms/{proposal}/publication");
                client
                    .post::<Value, _>(Service::Documents, &path, Some(actor), draft)
                    .await
                    .map(|_| ())
            }
        }
    }
}

/// Operations facts and trace parts from every domain service (P5 step 3): this process's own services in process,
/// the others through their internal APIs (`/internal/v1/<service>/operations/...`).
#[derive(Clone)]
pub struct Operations {
    service: Service,
    client: ServiceClient,
}

impl Operations {
    pub fn new(service: Service) -> Result<Self> {
        Ok(Self {
            service,
            client: ServiceClient::new()?,
        })
    }

    pub async fn facts(&self) -> Result<Value> {
        let mut facts = json!({});
        for owner in Service::DOMAIN {
            let part = if self.service.runs(owner) {
                bank_platform::facts::service_facts(owner).await?
            } else {
                let path = format!("/internal/v1/{}/operations/facts", owner.name());
                self.client.get(owner, &path, None).await?
            };
            bank_platform::facts::merge(&mut facts, part);
        }
        Ok(facts)
    }

    /// `{"<module>": trace part}` for every traced module (controls reads its own).
    pub async fn trace(&self, id: Uuid) -> Result<Value> {
        let mut parts = json!({});
        for owner in Service::DOMAIN {
            if owner == Service::Controls {
                continue;
            }
            let part = if self.service.runs(owner) {
                bank_platform::facts::service_trace(owner, id).await?
            } else {
                let path = format!("/internal/v1/{}/operations/trace/{id}", owner.name());
                self.client.get(owner, &path, None).await?
            };
            bank_platform::facts::merge(&mut parts, part);
        }
        Ok(parts)
    }
}

/// A person's data held by other services, for documents' personal-data export (P5 step 4C): each owner reports its
/// own part (`bank_platform::facts::PERSONAL`), in process where this process runs the owner and through
/// `/internal/v1/<owner>/personal-data` otherwise. Controls answers first: its identity links are part of the
/// subject the other owners are asked about.
#[derive(Clone)]
pub struct PersonalData {
    service: Service,
    client: ServiceClient,
}

impl PersonalData {
    pub fn new(service: Service) -> Result<Self> {
        Ok(Self {
            service,
            client: ServiceClient::new()?,
        })
    }

    async fn part(&self, owner: Service, subject: &Value) -> Result<Value> {
        if self.service.runs(owner) {
            bank_platform::facts::service_personal_data(owner, subject).await
        } else {
            let path = format!("/internal/v1/{}/personal-data", owner.name());
            self.client.post(owner, &path, None, subject).await
        }
    }

    pub async fn compose(&self, person: Uuid) -> Result<Value> {
        let mut parts = self
            .part(Service::Controls, &json!({"personId": person}))
            .await?;
        let subject = json!({"personId": person, "links": parts["links"].clone()});
        for owner in [Service::Ledger, Service::Onboarding, Service::Data] {
            bank_platform::facts::merge(&mut parts, self.part(owner, &subject).await?);
        }
        Ok(parts)
    }
}
