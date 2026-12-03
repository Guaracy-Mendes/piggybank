import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  Badge,
  message,
  money,
  short,
  time,
  useSession,
  value,
  type Schema,
  t as tr,
  enumCaps,
} from "@piggybank/web-core";
import type { Access } from "./App";
const amount = (minor: string) =>
  money({ minorUnits: minor, currency: { code: "TST", scale: 2 } });
export function FinanceCreditReconciliation({
  access,
  reportId,
  selected,
}: {
  access: Access;
  reportId: string;
  selected?: string;
}) {
  const { client } = useSession();
  const [runs, setRuns] = useState<Schema["FinanceCreditReconciliation"][]>([]);
  const [detail, setDetail] =
    useState<Schema["FinanceCreditReconciliationDetail"]>();
  const [page, setPage] = useState<Schema["FinanceCreditReconciliationPage"]>();
  const [fileId, setFileId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const canCreate = access.capabilities.includes("finance.recover");
  const load = useCallback(async () => {
    try {
      setRuns(
        await client
          .GET("/api/v1/staff/finance/credit-reconciliations", {
            params: { query: { reportId } },
          })
          .then(value),
      );
      if (selected) {
        const next = await client
          .GET("/api/v1/staff/finance/credit-reconciliations/{id}", {
            params: { path: { id: selected } },
          })
          .then(value);
        if (next.reconciliation.reportId !== reportId)
          throw new Error(
            tr("The credit reconciliation belongs to another snapshot."),
          );
        setDetail(next);
      } else setDetail(undefined);
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client, reportId, selected]);
  const loadPage = useCallback(
    async (after: number) => {
      if (!selected) return;
      try {
        setPage(
          await client
            .GET("/api/v1/staff/finance/credit-reconciliations/{id}/items", {
              params: { path: { id: selected }, query: { after, limit: 5 } },
            })
            .then(value),
        );
        setError("");
      } catch (e) {
        setError(message(e));
      }
    },
    [client, selected],
  );
  useEffect(() => {
    setDetail(undefined);
    setPage(undefined);
    void load();
    void loadPage(0);
  }, [load, loadPage]);
  async function create(event: React.FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError("");
    const scope = `pb:finance-credit-reconciliation:${reportId}:${fileId}`;
    const key = sessionStorage.getItem(scope) ?? crypto.randomUUID();
    sessionStorage.setItem(scope, key);
    try {
      const saved = await client
        .POST("/api/v1/staff/finance/credit-reconciliations", {
          params: { header: { "Idempotency-Key": key } },
          body: { reportId, fileId },
        })
        .then(value);
      sessionStorage.removeItem(scope);
      location.hash = `/finance/reports/${reportId}/credit-reconciliations/${saved.reconciliation.id}`;
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section
      className="panel"
      aria-label={tr("Incoming and return reconciliation")}
    >
      <div className="panel-title">
        <h2>{tr("Reconcile incoming and returned payments")}</h2>
        <button className="secondary" onClick={() => void load()}>
          {tr("Refresh credit reconciliations")}
        </button>
      </div>
      <p>
        Match the independent credit clearing file, authenticated movement, Core
        suspense and customer allocation, original returned payment and captured
        GL. Funds remaining in suspense keep the result partial. Each return
        checks the lifetime principal cap; the original payment and its bank fee
        remain separate.
      </p>
      {error && <Alert>{error}</Alert>}
      {canCreate && (
        <form onSubmit={(e) => void create(e)}>
          <label htmlFor="credit-reconciliation-file">
            {tr("Published credit settlement file ID")}
          </label>
          <input
            id="credit-reconciliation-file"
            value={fileId}
            onChange={(e) => setFileId(e.target.value.trim())}
            required
            pattern="[a-fA-F0-9-]{36}"
          />
          <button disabled={busy || !/^[a-f0-9-]{36}$/i.test(fileId)}>
            {busy
              ? tr("Capturing credit reconciliation…")
              : tr("Capture credit reconciliation")}
          </button>
        </form>
      )}
      {!runs.length ? (
        <p>
          {tr("No credit reconciliation has been captured for this snapshot.")}
        </p>
      ) : (
        <nav aria-label={tr("Saved credit reconciliations")}>
          {runs.map((run) => (
            <a
              className="case-row"
              key={run.id}
              href={`#/finance/reports/${reportId}/credit-reconciliations/${run.id}`}
              aria-current={selected === run.id ? "page" : undefined}
            >
              <strong>{short(run.id)}</strong>{" "}
              <Badge
                tone={run.completeness === "COMPLETE" ? "good" : "attention"}
              >
                {run.completeness}
              </Badge>
              <p>
                {tr(
                  "{matched} matched · {exceptions} exceptions · {timing} timing · {pending} pending",
                  {
                    matched: run.matchedCount,
                    exceptions: run.exceptionCount,
                    timing: run.timingCount,
                    pending: run.pendingCount,
                  },
                )}
              </p>
              <p>
                {tr("Principal still in suspense: {amount}", {
                  amount: amount(run.coreSuspensePrincipalTotal),
                })}
              </p>
              <small>
                {tr("Credit file {reference} · {time}", {
                  reference: short(run.fileId),
                  time: time(run.createdAt),
                })}
              </small>
            </a>
          ))}
        </nav>
      )}
      {detail && (
        <>
          <h3>
            {tr("Saved credit reconciliation {reference}", {
              reference: short(detail.reconciliation.id),
            })}
          </h3>
          <dl className="evidence-details">
            <dt>{tr("Credit artifact digest")}</dt>
            <dd>{detail.digest}</dd>
            <dt>{tr("Credit scope")}</dt>
            <dd>{detail.reconciliation.scope}</dd>
            <dt>{tr("Parent report as of")}</dt>
            <dd>{time(detail.reconciliation.reportAsOf)}</dd>
            <dt>{tr("Core credit as of")}</dt>
            <dd>{time(detail.reconciliation.coreAsOf)}</dd>
            <dt>{tr("Credit workflow as of")}</dt>
            <dd>{time(detail.reconciliation.paymentsAsOf)}</dd>
            <dt>{tr("Credit file cutoff")}</dt>
            <dd>{time(detail.reconciliation.fileGeneratedAt)}</dd>
            <dt>{tr("Core received principal")}</dt>
            <dd>{amount(detail.reconciliation.corePrincipalTotal)}</dd>
            <dt>{tr("Core allocated principal")}</dt>
            <dd>{amount(detail.reconciliation.coreAllocatedPrincipalTotal)}</dd>
            <dt>{tr("Core principal still in suspense")}</dt>
            <dd>{amount(detail.reconciliation.coreSuspensePrincipalTotal)}</dd>
            <dt>{tr("Matched credit principal")}</dt>
            <dd>{amount(detail.reconciliation.matchedPrincipalTotal)}</dd>
          </dl>
          <h3>{tr("Credit file controls by currency")}</h3>
          {!detail.reconciliation.providerTotals.length ? (
            <p>{tr("The credit file contains no rows.")}</p>
          ) : (
            detail.reconciliation.providerTotals.map((t) => (
              <p key={`${t.currencyCode}:${t.currencyScale}`}>
                {tr(
                  "{currency} (scale {scale}): principal {principal} minor units; provider fees {fees} minor units. Duplicates remain in these controls.",
                  {
                    currency: t.currencyCode,
                    scale: t.currencyScale,
                    principal: t.principal,
                    fees: t.providerFee,
                  },
                )}
              </p>
            ))
          )}
          <h3>{tr("Owned credit differences")}</h3>
          {!detail.issues.length ? (
            <p>
              {tr(
                "No owned credit differences were recorded. Timing work can remain inside its acknowledgment window.",
              )}
            </p>
          ) : (
            detail.issues.map((i) => (
              <p key={i.id}>
                {tr("Row {n}: {code}", {
                  n: i.ordinal,
                  code: enumCaps(i.code),
                })}{" "}
                ·{" "}
                {i.caseId ? (
                  <a href={`#/cases/${i.caseId}`}>
                    {tr("Open credit reconciliation case {reference}", {
                      reference: short(i.caseId),
                    })}
                  </a>
                ) : (
                  tr("Case assignment pending")
                )}
              </p>
            ))
          )}
          <h3>{tr("Frozen credit lineage")}</h3>
          {page?.items.map((item) => (
            <article className="lineage-item" key={item.movementId}>
              <h4>
                {tr("Movement {reference}", {
                  reference: short(item.movementId),
                })}
              </h4>
              <Badge
                tone={item.classification === "MATCHED" ? "good" : "attention"}
              >
                {item.classification}
              </Badge>
              <p>
                {item.kind ?? tr("Unknown movement kind")} · Workflow:{" "}
                {item.paymentState ?? tr("Missing")} · Principal:{" "}
                {item.principal ? money(item.principal) : tr("Unavailable")}
              </p>
              {item.originalPaymentId && (
                <p>
                  {tr("Original payment")}{" "}
                  <a href={`#/payments/${item.originalPaymentId}`}>
                    {short(item.originalPaymentId)}
                  </a>{" "}
                  ·{" "}
                  {tr("Total returned principal across all periods: {amount}", {
                    amount:
                      item.returnedPrincipalTotal == null
                        ? tr("Unavailable")
                        : amount(item.returnedPrincipalTotal),
                  })}
                </p>
              )}
              <p>
                {tr("Customer destination:")}{" "}
                {item.targetAccountId ?? tr("Unmatched receiver")} · Reference:{" "}
                {item.receivingReference ??
                  (item.originalPaymentId
                    ? tr("Return to original payer")
                    : tr("Unavailable"))}
              </p>
              <p>
                {tr("Signed evidence:")} {item.evidenceId ?? tr("Unavailable")}{" "}
                · Digest: {item.evidenceDigest ?? tr("Unavailable")}
              </p>
              <p>
                {tr("Receipt into suspense:")}{" "}
                {item.suspenseBatchId ?? tr("Missing")} · Booked date:{" "}
                {item.suspenseBusinessDate ?? tr("Unavailable")}
              </p>
              <p>
                {tr("Customer allocation:")}{" "}
                {item.allocationBatchId ?? tr("Funds remain in suspense")} ·
                Booked date: {item.allocationBusinessDate ?? tr("Unavailable")}
              </p>
              {item.originalBatchId && (
                <p>
                  {tr("Original settled journal:")} {item.originalBatchId}
                </p>
              )}
              <p>
                {tr("Captured journal batches:")}{" "}
                {item.journalBatchIds.join(", ") || tr("None in this snapshot")}
              </p>
              {item.glExportIds.map((id) => (
                <p key={id}>
                  <a href={`#/finance/${id}`}>
                    {tr("Credit GL export {reference}", {
                      reference: short(id),
                    })}
                  </a>
                </p>
              ))}
              {item.providerRows.map((r, n) => (
                <p key={`${r.lineId}:${n}`}>
                  {tr(
                    "Credit clearing line {line}: {principal} {currency} minor units (scale {scale}); provider fee {fee}; {date}. Evidence {evidence} version {version}.",
                    {
                      line: short(r.lineId),
                      principal: r.principalMinor,
                      currency: r.currencyCode,
                      scale: r.currencyScale,
                      fee: r.providerFeeMinor,
                      date: r.businessDate,
                      evidence: short(r.evidenceId),
                      version: r.providerVersion,
                    },
                  )}
                </p>
              ))}
              {!!item.issueCodes.length && (
                <p>{item.issueCodes.map((c) => enumCaps(c)).join(" · ")}</p>
              )}
            </article>
          ))}
          <div className="recovery-actions">
            <button
              className="secondary"
              disabled={!page?.items.length || page.items[0]?.ordinal === 1}
              onClick={() => void loadPage(0)}
            >
              {tr("First credit lineage page")}
            </button>
            <button
              className="secondary"
              disabled={page?.nextAfter == null}
              onClick={() => void loadPage(page?.nextAfter ?? 0)}
            >
              {tr("Next credit lineage page")}
            </button>
          </div>
        </>
      )}
    </section>
  );
}
