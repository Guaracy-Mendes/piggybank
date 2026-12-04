//! WP-40 approved settlement prefunding. Finance proposes, confirms and approves the action; this command books it once
//! by its execution id after `core.execute_liquidity_action` re-checks the exact details, the independent people, the
//! recent approval and the approved per-action and daily limits. A replay returns the original batch.
//!
//! P5 step 9B: the approval, its people and the policy limits are finance's; finance presents them with the booking
//! (`bank.liquidity_approval`), and the ledger asks controls for both people's current Finance standing.
use crate::{Core, corrections::CorrectionCommands};
use anyhow::Result;
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

impl CorrectionCommands {
    pub async fn execute_liquidity_action(
        &self,
        controls: &bank_controls::authority::Authority,
        details: &Value,
        digest: &str,
        maker: Uuid,
        checker: Uuid,
        approval: &Value,
    ) -> Result<(Uuid, bool)> {
        let execution: Uuid = details["executionId"]
            .as_str()
            .unwrap_or_default()
            .parse()?;
        let mut tx = self.pool.begin().await?;
        crate::approval_facts::set(&mut tx, "bank.liquidity_approval", approval).await?;
        crate::approval_facts::people(&mut tx, controls, &[maker, checker]).await?;
        let row = sqlx::query("SELECT * FROM core.execute_liquidity_action($1,$2,$3,$4)")
            .bind(details)
            .bind(digest)
            .bind(maker)
            .bind(checker)
            .fetch_one(&mut *tx)
            .await?;
        let batch: Uuid = row.get("batch_id");
        let created: bool = row.get("created");
        if created {
            // Both people must still be current now that the booking holds the liquidity lock.
            crate::approval_facts::still(
                &mut tx,
                controls,
                None,
                &[maker, checker],
                sqlx::query_scalar(
                    "SELECT core.finance_standing($1,false,false) AND core.finance_standing($2,true,false)",
                )
                .bind(maker)
                .bind(checker),
                "Current Finance maker and approver required",
            )
            .await?;
            Core::new(self.pool.clone())
                .posted(&mut tx, batch, execution)
                .await?;
        }
        tx.commit().await?;
        Ok((batch, created))
    }
}
