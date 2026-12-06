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
  t,
  enumCaps,
  enumCode,
} from "@piggybank/web-core";
import type { Access } from "./App";
import { FinanceCreditReconciliation } from "./FinanceCreditReconciliation";
import { FinanceReconciliation } from "./FinanceReconciliation";
import { FinanceGroups } from "./FinanceGroups";
import { FinanceRevisions } from "./FinanceRevisions";
const amount = (minor: string | null | undefined) =>
  minor == null
    ? t("Unavailable")
    : money({ minorUnits: minor, currency: { code: "TST", scale: 2 } });
export function FinanceReports({
  access,
  selected,
  reconciliationId,
  creditReconciliationId,
  groupId,
}: {
  access: Access;
  selected?: string;
  reconciliationId?: string;
  creditReconciliationId?: string;
  groupId?: string;
}) {
  const { client } = useSession();
  const [reports, setReports] = useState<Schema["FinanceReport"][]>([]),
    [liquidity, setLiquidity] = useState<Schema["LiquiditySnapshot"]>();
  const [detail, setDetail] = useState<Schema["FinanceReportDetail"]>(),
    [page, setPage] = useState<Schema["FinanceReportPage"]>();
  const [error, setError] = useState(""),
    [busy, setBusy] = useState(false);
  const [fromDate, setFromDate] = useState(
    new Date().toISOString().slice(0, 10),
  );
  const [toDate, setToDate] = useState(
    new Date(Date.now() + 86400000).toISOString().slice(0, 10),
  );
  const [now, setNow] = useState(Date.now());
  const load = useCallback(async () => {
    try {
      const [list, cash] = await Promise.all([
        client.GET("/api/v1/staff/finance/reports").then(value),
        client.GET("/api/v1/staff/finance/liquidity").then(value),
      ]);
      setReports(list);
      setLiquidity(cash);
      if (selected) {
        setDetail(
          await client
            .GET("/api/v1/staff/finance/reports/{id}", {
              params: { path: { id: selected } },
            })
            .then(value),
        );
      } else {
        setDetail(undefined);
        setPage(undefined);
      }
      setError("");
    } catch (e) {
      setError(message(e));
      setLiquidity(undefined);
    }
  }, [client, selected]);
  const loadPage = useCallback(
    async (after: number) => {
      if (!selected) return;
      try {
        setPage(
          await client
            .GET("/api/v1/staff/finance/reports/{id}/items", {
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
    const timer = setInterval(() => void load(), 4000);
    return () => clearInterval(timer);
  }, [load, loadPage]);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  async function create() {
    setBusy(true);
    setError("");
    try {
      const body = { fromDate, toDate };
      const digest = await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(JSON.stringify(body)),
      );
      const scope =
        "pb:finance-report:" +
        Array.from(new Uint8Array(digest), (b) =>
          b.toString(16).padStart(2, "0"),
        ).join("");
      const key = sessionStorage.getItem(scope) ?? crypto.randomUUID();
      sessionStorage.setItem(scope, key);
      const saved = await client
        .POST("/api/v1/staff/finance/reports", {
          params: { header: { "Idempotency-Key": key } },
          body,
        })
        .then(value);
      sessionStorage.removeItem(scope);
      location.hash = "/finance/reports/" + saved.report.id;
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  const fresh =
    liquidity?.status === "FRESH" &&
    liquidity.validUntil != null &&
    Date.parse(liquidity.validUntil) > now &&
    now - Date.parse(liquidity.coreAsOf) <= 5000;
  const state =
    liquidity?.status === "FRESH" && !fresh
      ? "STALE"
      : (liquidity?.status ?? "UNAVAILABLE");
  return (
    <>
      {error && <Alert>{error}</Alert>}
      <section className="panel">
        <div className="panel-title">
          <h2>{t("Liquidity evidence")}</h2>
          <Badge tone={fresh ? "good" : "attention"}>{enumCode(state)}</Badge>
        </div>
        <p>
          {t(
            "Independent synthetic clearing evidence. Available liquidity conservatively subtracts all Core outgoing commitments from provider available cash; expected funds remain separate.",
          )}
        </p>
        <dl className="evidence-details">
          <dt>{t("Available liquidity")}</dt>
          <dd data-testid="liquidity-available">
            {amount(fresh ? liquidity?.available : null)}
          </dd>
          <dt>{t("Core reserved principal")}</dt>
          <dd>{amount(liquidity?.coreReservedPrincipal)}</dd>
          <dt>{t("Core submitted principal")}</dt>
          <dd>{amount(liquidity?.coreSubmittedPrincipal)}</dd>
          <dt>{t("Provider reserved")}</dt>
          <dd>{amount(fresh ? liquidity?.providerReserved : null)}</dd>
          <dt>{t("Externally settled balance")}</dt>
          <dd>{amount(fresh ? liquidity?.externallySettled : null)}</dd>
          <dt>{t("Expected incoming")}</dt>
          <dd>{amount(fresh ? liquidity?.expectedIncoming : null)}</dd>
          <dt>{t("Expected outgoing")}</dt>
          <dd>{amount(fresh ? liquidity?.expectedOutgoing : null)}</dd>
          <dt>{t("Core observation")}</dt>
          <dd>{liquidity ? time(liquidity.coreAsOf) : t("Unavailable")}</dd>
          <dt>{t("Provider observation")}</dt>
          <dd>
            {liquidity?.providerAsOf
              ? time(liquidity.providerAsOf)
              : t("Missing")}
          </dd>
          <dt>{t("Provider valid until")}</dt>
          <dd>
            {liquidity?.validUntil ? time(liquidity.validUntil) : t("Missing")}
          </dd>
        </dl>
        {!fresh && (
          <p role="status">
            {t(
              "Current provider cash values are unavailable. Core balances are not a substitute for independent liquidity evidence.",
            )}
          </p>
        )}
      </section>
      <section className="panel">
        <div className="panel-title">
          <h2>{t("Finance report snapshots")}</h2>
          <button className="secondary" onClick={() => void load()}>
            {t("Refresh reports and liquidity")}
          </button>
        </div>
        <p>
          {t(
            "UTC half-open periods, at most 1,000 Core batches. Each saved snapshot keeps its original source membership and evidence; create a new snapshot to observe later bookings.",
          )}
        </p>
        {access.capabilities.includes("finance.recover") && (
          <form
            className="configuration-form"
            onSubmit={(e) => {
              e.preventDefault();
              void create();
            }}
          >
            <label>
              {t("Report from date · inclusive")}
              <input
                type="date"
                value={fromDate}
                onChange={(e) => setFromDate(e.target.value)}
                required
              />
            </label>
            <label>
              {t("Report to date · exclusive")}
              <input
                type="date"
                value={toDate}
                onChange={(e) => setToDate(e.target.value)}
                required
              />
            </label>
            <button disabled={busy || fromDate >= toDate}>
              {busy ? t("Saving snapshot…") : t("Save Finance snapshot")}
            </button>
          </form>
        )}
        {!reports.length ? (
          <p>{t("No report snapshots saved.")}</p>
        ) : (
          reports.map((r) => (
            <a
              className="case-row"
              href={"#/finance/reports/" + r.id}
              key={r.id}
            >
              <div>
                <strong>
                  {t("Snapshot {reference}", { reference: short(r.id) })}
                </strong>
                <Badge
                  tone={r.completeness === "COMPLETE" ? "good" : "attention"}
                >
                  {r.completeness}
                </Badge>
              </div>
              <p>
                {t(
                  "{from} to {to} · {matched} of {sources} GL sources matched",
                  {
                    from: r.range.fromDate,
                    to: r.range.toDate,
                    matched: r.matchedCount,
                    sources: r.sourceCount,
                  },
                )}
              </p>
              <small>
                {t("Saved {time} · Debit {amount}", {
                  time: time(r.createdAt),
                  amount: amount(r.coreDebitTotal),
                })}
              </small>
            </a>
          ))
        )}
      </section>
      {detail && (
        <section className="panel">
          <div className="panel-title">
            <h2>
              {t("Saved snapshot {reference}", {
                reference: short(detail.report.id),
              })}
            </h2>
            <Badge
              tone={
                detail.report.completeness === "COMPLETE" ? "good" : "attention"
              }
            >
              {detail.report.completeness}
            </Badge>
          </div>
          <p>
            {t(
              "This immutable artifact describes the observations captured at the times below. Current liquidity appears separately above.",
            )}
          </p>
          <dl className="evidence-details">
            <dt>{t("Snapshot digest")}</dt>
            <dd>{detail.digest}</dd>
            <dt>{t("Core as of")}</dt>
            <dd>{time(detail.report.coreAsOf)}</dd>
            <dt>{t("Finance as of")}</dt>
            <dd>{time(detail.report.financeAsOf)}</dd>
            <dt>{t("Core debit control")}</dt>
            <dd>{amount(detail.report.coreDebitTotal)}</dd>
            <dt>{t("Core credit control")}</dt>
            <dd>{amount(detail.report.coreCreditTotal)}</dd>
            <dt>{t("Matched GL debit")}</dt>
            <dd>{amount(detail.report.confirmedGlDebitTotal)}</dd>
            <dt>{t("Matched GL credit")}</dt>
            <dd>{amount(detail.report.confirmedGlCreditTotal)}</dd>
            <dt>{t("GL completeness")}</dt>
            <dd>{detail.report.glCompleteness}</dd>
            <dt>{t("Liquidity at capture")}</dt>
            <dd>{enumCode(detail.report.liquidity.status)}</dd>
            <dt>{t("Captured evidence now")}</dt>
            <dd>{detail.currentLiquidityStatus}</dd>
            <dt>{t("Source controls")}</dt>
            <dd>
              {t(
                "{matched} matched · {missing} missing · {pending} pending · {conflicting} conflicting",
                {
                  matched: detail.report.matchedCount,
                  missing: detail.report.missingCount,
                  pending: detail.report.pendingCount,
                  conflicting: detail.report.conflictingCount,
                },
              )}
            </dd>
          </dl>
          {!!detail.report.reasonCodes.length && (
            <p>
              {detail.report.reasonCodes.map((c) => enumCaps(c)).join(" · ")}
            </p>
          )}
          {!!detail.issues.length && (
            <>
              <h3>{t("Owned snapshot exceptions")}</h3>
              {detail.issues.map((i) => (
                <article className="case-row" key={i.id}>
                  <strong>{enumCaps(i.code)}</strong>
                  <p>
                    {i.ordinal == null
                      ? t("Observed in the whole snapshot")
                      : t("Observed in source {n}", { n: i.ordinal })}
                  </p>
                  {i.caseId ? (
                    <a href={"#/cases/" + i.caseId}>
                      {t("Review Finance case {reference}", {
                        reference: short(i.caseId),
                      })}
                    </a>
                  ) : (
                    <span>{t("Case assignment pending")}</span>
                  )}
                </article>
              ))}
            </>
          )}
          <h3>{t("Frozen source lineage")}</h3>
          {!!detail.revisions.length && (
            <>
              <h3>{t("Published report lineage")}</h3>
              {detail.revisions.map((r) => (
                <article className="case-row" key={r.proposalId}>
                  <strong>
                    {t("Approved revision {reference}", {
                      reference: short(r.proposalId),
                    })}
                  </strong>
                  <p>{r.reason}</p>
                  <p>
                    <a href={"#/finance/reports/" + r.originalReportId}>
                      {t("Original snapshot {reference}", {
                        reference: short(r.originalReportId),
                      })}
                    </a>
                    {" → "}
                    <a href={"#/finance/reports/" + r.replacementReportId}>
                      {t("Replacement snapshot {reference}", {
                        reference: short(r.replacementReportId),
                      })}
                    </a>
                  </p>
                  <small>
                    {t("Published {time} · Independent checker {person}", {
                      time: time(r.publishedAt),
                      person: short(r.checkerPerson),
                    })}
                  </small>
                </article>
              ))}
            </>
          )}
          {page?.items.map((item) => (
            <article className="case-row" key={item.ordinal}>
              <div>
                <strong>
                  {t("Source {n} · {reference}", {
                    n: item.ordinal,
                    reference: short(item.source.journal.id),
                  })}
                </strong>
                <Badge
                  tone={
                    item.classification === "MATCHED" ? "good" : "attention"
                  }
                >
                  {enumCaps(item.classification)}
                </Badge>
              </div>
              <p>
                {t("Core batch {batch} · {date}", {
                  batch: item.source.journal.id,
                  date: item.source.journal.businessDate,
                })}
              </p>
              <small>
                {t("Source digest {digest}", { digest: item.sourceDigest })}
              </small>
              {item.exportId && (
                <p>
                  <a href={"#/finance/" + item.exportId}>
                    {t("Inspect current export {reference}", {
                      reference: short(item.exportId),
                    })}
                  </a>
                </p>
              )}
              {item.source.journal.entries.map((e) => (
                <p key={e.accountId}>
                  {t("Account {reference} · {amount}", {
                    reference: short(e.accountId),
                    amount: money(e.amount),
                  })}
                </p>
              ))}
              {item.receipt && (
                <p>
                  {t("Captured GL receipt {reference}", {
                    reference: item.receipt.providerJournalReference,
                  })}
                </p>
              )}
            </article>
          ))}
          {page && (
            <div className="recovery-actions">
              <button
                className="secondary"
                disabled={page.items[0]?.ordinal === 1 || !page.items.length}
                onClick={() => void loadPage(0)}
              >
                {t("First lineage page")}
              </button>
              <button
                className="secondary"
                disabled={page.nextAfter == null}
                onClick={() => void loadPage(page.nextAfter ?? 0)}
              >
                {t("Next lineage page")}
              </button>
            </div>
          )}
        </section>
      )}
      {selected && (
        <>
          <FinanceReconciliation
            access={access}
            reportId={selected}
            selected={reconciliationId}
          />
          <FinanceCreditReconciliation
            access={access}
            reportId={selected}
            selected={creditReconciliationId}
          />
          <FinanceGroups
            access={access}
            reportId={selected}
            selected={groupId}
          />
        </>
      )}
      <FinanceRevisions access={access} reports={reports} onPublished={load} />
    </>
  );
}
