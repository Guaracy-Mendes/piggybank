//! Separately approved enrollment terms and explicit consent; Core owns activation and money.
use crate::Terms;
use crate::facts;
use anyhow::{Result, ensure};
use bank_controls::{
    authority::{Authority, FinanceAccess},
    entitlements::Action,
    governance::ChangeKind,
};
use bank_core::{accruals::PeriodicPolicy, documents_port::DocumentsLedger};
use bank_platform::domain::{AccountId, ActorContext, PartyId, TrustContext, fingerprint};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug)]
pub struct OfferInputError;
impl std::fmt::Display for OfferInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Exact offer material and explicit enrollment choice required")
    }
}
impl std::error::Error for OfferInputError {}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfferMaterial {
    pub format_version: u8,
    pub source: String,
    pub id: Uuid,
    pub kind: String,
    pub product_version_id: Uuid,
    pub policy: PeriodicPolicy,
    pub policy_digest: String,
    pub title: String,
    pub text: String,
}
impl OfferMaterial {
    pub fn validate(&self) -> Result<()> {
        self.policy.validate()?;
        ensure!(
            self.format_version == 1
                && self.source == "DOCUMENTS_PERIODIC_ENROLLMENT_TERMS_V1"
                && self.kind == "SYNTHETIC_PERIODIC_ENROLLMENT_OFFER"
                && !self.id.is_nil()
                && self.product_version_id == self.policy.product_version_id
                && fingerprint(&self.policy)? == self.policy_digest
                && !self.title.is_empty()
                && !self.text.is_empty()
                && self.text.len() <= 32768,
            "Offer material integrity conflict"
        );
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishedOffer {
    pub material: OfferMaterial,
    pub digest: String,
    pub published_at: String,
    pub publication_digest: String,
}
impl PublishedOffer {
    pub fn validate(&self) -> Result<()> {
        self.material.validate()?;
        let _: DateTime<Utc> = self.published_at.parse()?;
        ensure!(
            fingerprint(&self.material)? == self.digest && self.publication_digest.len() == 64,
            "Published offer integrity conflict"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfferInput {
    pub policy_id: Uuid,
    pub reason: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferRequest {
    pub id: Uuid,
    pub material: OfferMaterial,
    pub digest: String,
    pub reason: String,
    pub maker_person: Uuid,
    pub checker_person: Option<Uuid>,
    pub state: String,
    pub expires_at: DateTime<Utc>,
    pub publication: Option<PublishedOffer>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollmentInput {
    pub offer_digest: String,
    pub accepted: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WithdrawalInput {
    pub consent_digest: String,
    pub withdraw: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollmentConsent {
    pub format_version: u8,
    pub source: String,
    pub kind: String,
    pub id: Uuid,
    pub account_id: Uuid,
    pub offer: PublishedOffer,
    pub accepted_at: String,
    pub earliest_period_start: NaiveDate,
    pub attribution_digest: String,
    pub statement: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollmentWithdrawal {
    pub format_version: u8,
    pub source: String,
    pub kind: String,
    pub id: Uuid,
    pub consent_id: Uuid,
    pub consent_digest: String,
    pub withdrawn_at: String,
    pub attribution_digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnrollmentView {
    pub consent: EnrollmentConsent,
    pub consent_digest: String,
    pub withdrawal: Option<EnrollmentWithdrawal>,
    pub withdrawal_digest: Option<String>,
    pub status: String,
    pub financial_activation: String,
    pub activation: Option<serde_json::Value>,
}
impl EnrollmentView {
    pub fn validate(&self) -> Result<()> {
        let c = &self.consent;
        c.offer.validate()?;
        let at: DateTime<Utc> = c.accepted_at.parse()?;
        let policy = &c.offer.material.policy;
        let first = match policy.calculation {
            bank_core::accruals::Calculation::MonthlyFixedFee { .. } => {
                use chrono::Datelike;
                at.date_naive()
                    .with_day(1)
                    .unwrap()
                    .checked_add_months(chrono::Months::new(1))
                    .ok_or(OfferInputError)?
            }
            _ => at.date_naive().succ_opt().ok_or(OfferInputError)?,
        }
        .max(policy.effective_from);
        ensure!(
            c.format_version == 1
                && c.source == "DOCUMENTS_PERIODIC_ENROLLMENT_CONSENT_V1"
                && c.kind == "PERIODIC_ENROLLMENT_CONSENT"
                && !c.id.is_nil()
                && !c.account_id.is_nil()
                && fingerprint(c)? == self.consent_digest
                && c.earliest_period_start == first
                && first < policy.effective_until
                && c.attribution_digest.len() == 64
                && ["DISABLED", "ENABLED", "PAUSED"].contains(&self.financial_activation.as_str()),
            "Enrollment receipt integrity conflict"
        );
        match &self.activation {
            None => ensure!(
                self.financial_activation == "DISABLED"
                    && ["PENDING_ACTIVATION", "WITHDRAWN"].contains(&self.status.as_str()),
                "Missing activation proof"
            ),
            Some(raw) => {
                let a: bank_core::accruals::execution::ActivationReceipt =
                    serde_json::from_value(raw.clone())?;
                ensure!(
                    fingerprint(&a.activation)? == a.digest
                        && a.activation["consentId"] == serde_json::json!(c.id)
                        && a.activation["consentDigest"] == self.consent_digest
                        && a.activation["accountId"] == serde_json::json!(c.account_id)
                        && a.activation["policyDigest"] == c.offer.material.policy_digest
                        && a.activation["policy"] == serde_json::to_value(policy)?
                        && self.withdrawal.is_none()
                        && if a.stopped {
                            self.status == "PAUSED" && self.financial_activation == "PAUSED"
                        } else {
                            self.status == "ACTIVE" && self.financial_activation == "ENABLED"
                        },
                    "Activation receipt scope conflict"
                );
            }
        }
        match (&self.withdrawal, &self.withdrawal_digest) {
            (None, None) => ensure!(
                ["PENDING_ACTIVATION", "ACTIVE", "PAUSED"].contains(&self.status.as_str()),
                "Pending state conflict"
            ),
            (Some(w), Some(digest)) => {
                let _: DateTime<Utc> = w.withdrawn_at.parse()?;
                ensure!(
                    self.status == "WITHDRAWN"
                        && w.format_version == 1
                        && w.source == "DOCUMENTS_PERIODIC_ENROLLMENT_WITHDRAWAL_V1"
                        && w.kind == "PERIODIC_ENROLLMENT_WITHDRAWN"
                        && w.consent_id == c.id
                        && w.consent_digest == self.consent_digest
                        && fingerprint(w)? == *digest
                        && w.attribution_digest.len() == 64,
                    "Withdrawal integrity conflict"
                );
            }
            _ => anyhow::bail!("Incomplete withdrawal evidence"),
        }
        Ok(())
    }
}
fn decode_offer(raw: Option<serde_json::Value>) -> Result<PublishedOffer> {
    let raw = raw.ok_or(sqlx::Error::RowNotFound)?;
    let result: PublishedOffer = serde_json::from_value(raw.clone())?;
    result.validate()?;
    ensure!(
        fingerprint(&raw)? == fingerprint(&result)?,
        "Offer serialization conflict"
    );
    Ok(result)
}
fn decode_enrollment(raw: Option<serde_json::Value>) -> Result<EnrollmentView> {
    let raw = raw.ok_or(sqlx::Error::RowNotFound)?;
    let result: EnrollmentView = serde_json::from_value(raw.clone())?;
    result.validate()?;
    ensure!(
        fingerprint(&raw)? == fingerprint(&result)?,
        "Enrollment serialization conflict"
    );
    Ok(result)
}
/// The customer's person and the ledger's facts of an account the customer may read and owns (P5 step 9D). Anything
/// else reads as not found.
pub(crate) async fn customer_account(
    ledger: &DocumentsLedger,
    controls: &Authority,
    actor: &ActorContext,
    account: AccountId,
) -> Result<(PartyId, serde_json::Value)> {
    if actor.trust != TrustContext::Customer {
        return Err(sqlx::Error::RowNotFound.into());
    }
    let authority = ledger.authority(account, Action::ReadAccount).await?;
    if !controls
        .authorize(actor, Action::ReadAccount, Some(&authority), account.0)
        .await?
    {
        return Err(sqlx::Error::RowNotFound.into());
    }
    let person = controls.person(actor).await?;
    let facts = ledger.account(account).await?;
    if !facts::owns(&facts, person.0) || facts["productVersionId"].as_str().is_none() {
        return Err(sqlx::Error::RowNotFound.into());
    }
    Ok((person, facts))
}
fn product(facts: &serde_json::Value) -> Result<Uuid> {
    Ok(Uuid::parse_str(
        facts["productVersionId"]
            .as_str()
            .ok_or(sqlx::Error::RowNotFound)?,
    )?)
}
impl Terms {
    async fn offer_staff(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        write: bool,
    ) -> Result<()> {
        let access = if write {
            FinanceAccess::Write
        } else {
            FinanceAccess::Read
        };
        ensure!(
            controls.finance_access(actor, access).await?,
            "Current Finance authority required"
        );
        Ok(())
    }
    pub async fn stage_periodic_offer(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        key: Uuid,
        input: &OfferInput,
    ) -> Result<OfferRequest> {
        self.offer_staff(controls, actor, true).await?;
        ensure!(
            !key.is_nil()
                && !input.policy_id.is_nil()
                && (4..=240).contains(&input.reason.chars().count())
                && input.reason.trim() == input.reason
                && !input.reason.chars().any(char::is_control),
            OfferInputError
        );
        let person = controls.person(actor).await?;
        // A new request renders the ledger's current policy; a replay returns the original request.
        let replay: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM documents.periodic_offer_requests WHERE issuer=$1 AND subject=$2 AND client_id=$3 AND request_key=$4)")
            .bind(&actor.issuer).bind(&actor.subject).bind(&actor.client_id).bind(key).fetch_one(&self.pool).await?;
        let policy = if replay {
            None
        } else {
            Some(
                ledger
                    .policy(input.policy_id)
                    .await?
                    .ok_or(sqlx::Error::RowNotFound)?,
            )
        };
        let mut tx = self.pool.begin().await?;
        if let Some(policy) = &policy {
            facts::policy(&mut tx, policy).await?;
        }
        facts::people(&mut tx, controls, &[person.0]).await?;
        let id: Uuid = sqlx::query_scalar("SELECT documents.stage_periodic_offer($1,$2,$3,$4,$5)")
            .bind(input.policy_id)
            .bind(key)
            .bind(&input.reason)
            .bind(serde_json::to_value(actor)?)
            .bind(person.0)
            .fetch_one(&mut *tx)
            .await?;
        let material: serde_json::Value = sqlx::query_scalar(
            "SELECT material FROM documents.periodic_offer_requests WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        serde_json::from_value::<OfferMaterial>(material)?.validate()?;
        tx.commit().await?;
        self.periodic_offer_request(controls, actor, id).await
    }
    pub async fn periodic_offer_request(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        id: Uuid,
    ) -> Result<OfferRequest> {
        self.offer_staff(controls, actor, false).await?;
        let row = sqlx::query("SELECT * FROM documents.periodic_offer_requests WHERE id=$1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        let material: OfferMaterial = serde_json::from_value(row.get("material"))?;
        material.validate()?;
        let digest: String = row.get("digest");
        let maker: Uuid = row.get("maker_person");
        let expires: DateTime<Utc> = row.get("expires_at");
        ensure!(
            material.id == id
                && material.policy.id == row.get::<Uuid, _>("policy_id")
                && fingerprint(&material)? == digest,
            "Offer request integrity conflict"
        );
        let control = controls
            .change_record(id, ChangeKind::PeriodicOffer)
            .await?;
        if let Some(c) = &control {
            ensure!(
                c.resource_id == id
                    && c.digest == digest
                    && c.maker_person == maker
                    && c.expires_at == expires,
                "Offer approval scope conflict"
            );
        }
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT documents.published_periodic_offer($1)")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        let publication = raw.map(|v| decode_offer(Some(v))).transpose()?;
        let state = if publication.is_some() {
            "PUBLISHED".into()
        } else if expires <= Utc::now() {
            "EXPIRED".into()
        } else {
            control
                .as_ref()
                .map(|c| c.state.clone())
                .unwrap_or("STAGED".into())
        };
        Ok(OfferRequest {
            id,
            material,
            digest,
            reason: row.get("reason"),
            maker_person: maker,
            checker_person: control.and_then(|c| c.checker_person),
            state,
            expires_at: expires,
            publication,
        })
    }
    pub async fn periodic_offer_requests(
        &self,
        controls: &Authority,
        actor: &ActorContext,
    ) -> Result<Vec<OfferRequest>> {
        self.offer_staff(controls, actor, false).await?;
        let ids:Vec<Uuid>=sqlx::query_scalar("SELECT id FROM documents.periodic_offer_requests ORDER BY created_at DESC,id LIMIT 100").fetch_all(&self.pool).await?;
        let mut out = vec![];
        for id in ids {
            out.push(self.periodic_offer_request(controls, actor, id).await?);
        }
        Ok(out)
    }
    pub async fn approve_periodic_offer(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        id: Uuid,
        digest: &str,
    ) -> Result<OfferRequest> {
        ensure!(
            controls
                .finance_access(actor, FinanceAccess::Approve)
                .await?,
            "Current Finance checker required"
        );
        let request = self.periodic_offer_request(controls, actor, id).await?;
        ensure!(
            request.digest == digest
                && ["STAGED", "PENDING", "APPROVED"].contains(&request.state.as_str()),
            "Exact current offer required"
        );
        let original: serde_json::Value = sqlx::query_scalar(
            "SELECT actor_context FROM documents.periodic_offer_requests WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        let original: ActorContext = serde_json::from_value(original)?;
        self.offer_staff(controls, &original, true).await?;
        ensure!(
            controls.person(&original).await?.0 == request.maker_person,
            "Original canonical maker required"
        );
        controls
            .propose_change_id(
                &original,
                id,
                ChangeKind::PeriodicOffer,
                id,
                &request.material,
                request.expires_at,
            )
            .await?;
        controls.approve_change(actor, id).await?;
        self.periodic_offer_request(controls, actor, id).await
    }
    pub async fn publish_periodic_offer(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        id: Uuid,
        digest: &str,
    ) -> Result<OfferRequest> {
        self.offer_staff(controls, actor, true).await?;
        let request = self.periodic_offer_request(controls, actor, id).await?;
        let person = controls.person(actor).await?;
        ensure!(
            person.0 == request.maker_person && request.digest == digest,
            "Original exact maker publication required"
        );
        let published: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM documents.periodic_offers WHERE id=$1)",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        // A new publication re-renders the ledger's current policy; a replay returns the original publication.
        let policy = if published {
            None
        } else {
            Some(
                ledger
                    .policy(request.material.policy.id)
                    .await?
                    .ok_or(sqlx::Error::RowNotFound)?,
            )
        };
        let mut tx = self.pool.begin().await?;
        if let Some(policy) = &policy {
            facts::policy(&mut tx, policy).await?;
        }
        let checker = Self::report_approval(&mut tx, controls, id, person.0).await?;
        sqlx::query("SELECT documents.publish_periodic_offer($1,$2,$3)")
            .bind(id)
            .bind(serde_json::to_value(actor)?)
            .bind(person.0)
            .execute(&mut *tx)
            .await?;
        if !published {
            // The publication may have waited for its lock after the facts were reported: controls answers again, and
            // an approval or standing lost meanwhile still prevents it.
            let now = Self::report_approval(&mut tx, controls, id, person.0).await?;
            let current: bool = sqlx::query_scalar("SELECT documents.approved_change_fact($1,$2,$1,$3,$4,$5) AND documents.finance_standing($4,false,true) AND documents.finance_standing($5,true,true)")
                .bind(id).bind(ChangeKind::PeriodicOffer.code()).bind(&request.digest).bind(person.0).bind(checker)
                .fetch_one(&mut *tx).await?;
            ensure!(
                current && now == checker,
                "Offer approval or Finance standing lost during publication"
            );
        }
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT documents.published_periodic_offer($1)")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        decode_offer(raw)?;
        tx.commit().await?;
        self.periodic_offer_request(controls, actor, id).await
    }
    /// Reports controls' record of the offer approval and the maker's and checker's standing; returns the checker.
    async fn report_approval(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        controls: &Authority,
        id: Uuid,
        maker: Uuid,
    ) -> Result<Option<Uuid>> {
        let change = controls
            .change_record(id, ChangeKind::PeriodicOffer)
            .await?;
        let checker = change.as_ref().and_then(|c| c.checker_person);
        facts::json(
            tx,
            "bank.documents_approval",
            &serde_json::json!({"kind": ChangeKind::PeriodicOffer.code(), "change": change}),
        )
        .await?;
        let mut people = vec![maker];
        people.extend(checker);
        facts::people(tx, controls, &people).await?;
        Ok(checker)
    }
    pub async fn customer_periodic_offer(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        account: AccountId,
        id: Uuid,
    ) -> Result<PublishedOffer> {
        let (_, account_facts) = customer_account(ledger, controls, actor, account).await?;
        let product = product(&account_facts)?;
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT documents.published_periodic_offer($1)")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        let result = decode_offer(raw)?;
        if result.material.product_version_id != product {
            return Err(sqlx::Error::RowNotFound.into());
        }
        Ok(result)
    }
    pub async fn customer_periodic_offers(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        account: AccountId,
    ) -> Result<Vec<PublishedOffer>> {
        let (_, account_facts) = customer_account(ledger, controls, actor, account).await?;
        let product = product(&account_facts)?;
        let ids:Vec<Uuid>=sqlx::query_scalar("SELECT id FROM documents.periodic_offers WHERE product_version_id=$1 AND (material->'policy'->>'effectiveUntil')::date>$2 ORDER BY policy_id,id LIMIT 101").bind(product).bind(Utc::now().date_naive()).fetch_all(&self.pool).await?;
        ensure!(ids.len() <= 100, OfferInputError);
        let mut out = vec![];
        for id in ids {
            let raw: Option<serde_json::Value> =
                sqlx::query_scalar("SELECT documents.published_periodic_offer($1)")
                    .bind(id)
                    .fetch_one(&self.pool)
                    .await?;
            out.push(decode_offer(raw)?);
        }
        Ok(out)
    }
    /// The consent recorded for this account and offer, if any, and the ledger's activation answer for it. Commands
    /// read it under the account and offer's request lock, so a consent recorded concurrently is seen here too.
    async fn activations(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        ledger: &DocumentsLedger,
        account: AccountId,
        offer: Uuid,
    ) -> Result<(Option<Uuid>, serde_json::Value)> {
        let consent: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM documents.periodic_enrollment_consents WHERE account_id=$1 AND offer_id=$2",
        )
        .bind(account.0)
        .bind(offer)
        .fetch_optional(&mut **tx)
        .await?;
        let mut answers = serde_json::Map::new();
        if let Some(id) = consent {
            answers.insert(
                id.to_string(),
                ledger.activation(id).await?["activation"].clone(),
            );
        }
        Ok((consent, serde_json::Value::Object(answers)))
    }
    pub async fn periodic_enrollment(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        account: AccountId,
        offer: Uuid,
    ) -> Result<EnrollmentView> {
        let (person, _) = customer_account(ledger, controls, actor, account).await?;
        let mut tx = self.pool.begin().await?;
        // One snapshot for the consent lookup and the view, so a consent recorded meanwhile is in neither.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let (_, activations) = Self::activations(&mut tx, ledger, account, offer).await?;
        facts::json(&mut tx, "bank.periodic_activations", &activations).await?;
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT documents.periodic_enrollment($1,$2,$3)")
                .bind(account.0)
                .bind(offer)
                .bind(person.0)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        decode_enrollment(raw)
    }
    pub async fn request_periodic_enrollment(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        scope: (AccountId, Uuid, Uuid),
        input: &EnrollmentInput,
    ) -> Result<EnrollmentView> {
        self.periodic_enrollment_command(
            ledger,
            controls,
            actor,
            scope,
            ("ENROLL", &input.offer_digest, input.accepted),
        )
        .await
    }
    pub async fn withdraw_periodic_enrollment(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        scope: (AccountId, Uuid, Uuid),
        input: &WithdrawalInput,
    ) -> Result<EnrollmentView> {
        self.periodic_enrollment_command(
            ledger,
            controls,
            actor,
            scope,
            ("WITHDRAW", &input.consent_digest, input.withdraw),
        )
        .await
    }
    /// A periodic enrollment consent's facts for the ledger (P5 step 9C): the consent, its published offer and any
    /// withdrawal, after documents' integrity checks; `None` when there is no such consent.
    pub async fn periodic_consent_facts(&self, id: Uuid) -> Result<Option<serde_json::Value>> {
        Ok(
            sqlx::query_scalar("SELECT documents.periodic_consent_facts($1)")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    async fn periodic_enrollment_command(
        &self,
        ledger: &DocumentsLedger,
        controls: &Authority,
        actor: &ActorContext,
        scope: (AccountId, Uuid, Uuid),
        action: (&str, &str, bool),
    ) -> Result<EnrollmentView> {
        let (account, offer, key) = scope;
        let (kind, digest, explicit) = action;
        ensure!(
            actor.trust == TrustContext::Customer
                && !key.is_nil()
                && explicit
                && digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            OfferInputError
        );
        let (person, account_facts) = customer_account(ledger, controls, actor, account).await?;
        let mut cleared = None;
        if kind == "WITHDRAW" {
            // P5 step 9C: the ledger blocks the consent's activation (refused once activated) before documents
            // records the withdrawal, so activation and withdrawal stay ordered at the ledger. Before the request
            // lock: the ledger serializes the block under the same account and offer.
            let mine: Option<Uuid> = sqlx::query_scalar("SELECT id FROM documents.periodic_enrollment_consents WHERE account_id=$1 AND offer_id=$2 AND person_id=$3 AND digest=$4")
                .bind(account.0).bind(offer).bind(person.0).bind(digest).fetch_optional(&self.pool).await?;
            if let Some(consent) = mine
                && let Some(consent_facts) = self.periodic_consent_facts(consent).await?
            {
                ledger.block(consent, &consent_facts).await?;
                cleared = Some(consent);
            }
        }
        let mut tx = self.pool.begin().await?;
        // The request lock documents.request_periodic_enrollment takes for this account and offer (re-entrant).
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::uuid,$2::uuid)::text,204))")
            .bind(account.0)
            .bind(offer)
            .execute(&mut *tx)
            .await?;
        let (consent, activations) = Self::activations(&mut tx, ledger, account, offer).await?;
        // A new consent renders the ledger's current policy; an existing one keeps its original offer.
        let policy = if kind == "ENROLL" && consent.is_none() {
            let id: Option<Uuid> =
                sqlx::query_scalar("SELECT policy_id FROM documents.periodic_offers WHERE id=$1")
                    .bind(offer)
                    .fetch_optional(&mut *tx)
                    .await?;
            match id {
                Some(id) => Some(ledger.policy(id).await?.ok_or(sqlx::Error::RowNotFound)?),
                None => None,
            }
        } else {
            None
        };
        if let Some(policy) = &policy {
            facts::policy(&mut tx, policy).await?;
        }
        facts::json(&mut tx, "bank.periodic_account", &account_facts).await?;
        facts::json(&mut tx, "bank.periodic_activations", &activations).await?;
        if let Some(consent) = cleared {
            facts::set(&mut tx, "bank.withdrawal_clearance", &consent.to_string()).await?;
        }
        let raw: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT documents.request_periodic_enrollment($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(account.0)
        .bind(offer)
        .bind(key)
        .bind(serde_json::to_value(actor)?)
        .bind(person.0)
        .bind(kind)
        .bind(digest)
        .bind(explicit)
        .fetch_one(&mut *tx)
        .await?;
        let result = decode_enrollment(raw)?;
        ensure!(
            result.consent.account_id == account.0 && result.consent.offer.material.id == offer,
            "Original enrollment scope required"
        );
        Self::still_owner(&mut tx, ledger, account, person).await?;
        tx.commit().await?;
        Ok(result)
    }
    /// After a request statement held its locks: the ledger answers the account's owners again, and an ownership
    /// lost meanwhile still prevents the command.
    pub(crate) async fn still_owner(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        ledger: &DocumentsLedger,
        account: AccountId,
        person: PartyId,
    ) -> Result<()> {
        let now = ledger.account(account).await?;
        facts::json(tx, "bank.periodic_account", &now).await?;
        let owner: bool = sqlx::query_scalar("SELECT documents.periodic_owner($1,$2)")
            .bind(account.0)
            .bind(person.0)
            .fetch_one(&mut **tx)
            .await?;
        ensure!(owner, "Current account owner required");
        Ok(())
    }
}
