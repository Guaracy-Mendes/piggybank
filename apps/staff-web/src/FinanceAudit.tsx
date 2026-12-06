import { useCallback, useEffect, useRef, useState } from "react";
import {
  Alert,
  Badge,
  message,
  short,
  useSession,
  value,
  type Schema,
  t,
  msg,
  enumCode,
} from "@piggybank/web-core";
type Item = Schema["FinanceAuditDelivery"];
const reason: Record<Schema["FinanceAuditAttempt"]["outcome"], string> = {
  NATIVE_RECEIPT_CONFIRMED: msg("Original native receipt confirmed"),
  INVALID_RECORD: msg("Original record needs investigation"),
  NON_CANONICAL_RECORD: msg("Original wire representation needs investigation"),
  AUDIT_IDENTITY_CONFLICT: msg(
    "Original identity conflicts with native evidence",
  ),
  CONFIRMATION_UNAVAILABLE: msg(
    "Native confirmation unavailable; original identity retained",
  ),
  APPEND_UNCONFIRMED: msg(
    "Append outcome unconfirmed; original identity retained",
  ),
};
export function FinanceAudit({ selected }: { selected?: string }) {
  const { client } = useSession();
  const [status, setStatus] = useState<Schema["FinanceAuditStatus"]>(),
    [detail, setDetail] = useState<Item>();
  const [error, setError] = useState("");
  const generation = useRef(0),
    selection = useRef(selected);
  selection.current = selected;
  const load = useCallback(async () => {
    const current = ++generation.current;
    try {
      const [summary, item] = await Promise.all([
        client.GET("/api/v1/staff/finance/audit-delivery").then(value),
        selected
          ? client
              .GET("/api/v1/staff/finance/audit-delivery/{id}", {
                params: { path: { id: selected } },
              })
              .then(value)
          : Promise.resolve(undefined),
      ]);
      if (current !== generation.current || selection.current !== selected)
        return;
      setStatus(summary);
      setDetail(item);
      setError("");
    } catch (e) {
      if (current === generation.current && selection.current === selected) {
        setStatus(undefined);
        setDetail(undefined);
        setError(message(e));
      }
    }
  }, [client, selected]);
  useEffect(() => {
    setDetail(undefined);
    void load();
    const timer = setInterval(() => void load(), 4000);
    return () => {
      clearInterval(timer);
      generation.current++;
    };
  }, [load]);
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("FINANCE AUDIT")}</p>
          <h1>{t("Track every audit handoff.")}</h1>
          <p>
            {t(
              "Original event identities, durable retries and native Controls receipts.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh audit delivery")}
        </button>
      </div>
      <p className="notice">
        {t(
          "Audit delivery records a handoff to Controls. Financial completion still requires the original Core receipt. Failed audit records remain pending; they are never discarded or marked delivered by a status label.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {status && (
        <section className="panel" aria-label={t("Audit delivery summary")}>
          <h2>{t("Delivery observations")}</h2>
          <dl className="evidence-details">
            <dt>{t("Pending events")}</dt>
            <dd data-testid="audit-pending-count">{status.pendingCount}</dd>
            <dt>{t("Native confirmations")}</dt>
            <dd>{status.confirmedCount}</dd>
            <dt>{t("Counts observed at (UTC)")}</dt>
            <dd>{status.asOf}</dd>
            <dt>{t("Last relay scan (UTC)")}</dt>
            <dd>{status.lastScannedAt ?? t("Not yet scanned")}</dd>
            <dt>{t("Durable cursor")}</dt>
            <dd className="mono">{status.cursor}</dd>
          </dl>
          <p>
            {t(
              "Live counts and item reads can observe different commits. Each delivered item independently verifies its native receipt.",
            )}
          </p>
        </section>
      )}
      <div className="queue-layout">
        <section className="panel">
          <h2>{t("Delivery queue")}</h2>
          <p>
            {t(
              "Up to 100 original events, pending first in UUID order. Saved event URLs reopen records outside this window. Recovery visits at most 50 events per pass and wraps to retry earlier identities.",
            )}
          </p>
          {status && !status.items.length && (
            <p>{t("No Finance audit events recorded.")}</p>
          )}
          {status?.items.map((item) => (
            <a
              key={item.id}
              className="case-row"
              href={"#/finance/audit/" + item.id}
              aria-current={item.id === selected ? "page" : undefined}
            >
              <div>
                <strong>
                  {item.action ?? t("Original record unavailable")}
                </strong>
                <Badge tone={item.state === "DELIVERED" ? "good" : "attention"}>
                  {enumCode(item.state)}
                </Badge>
              </div>
              <p>
                {item.receipt
                  ? t("Original native receipt confirmed")
                  : item.lastAttempt
                    ? t(reason[item.lastAttempt.outcome])
                    : t("Awaiting original native confirmation")}
              </p>
              <small>{short(item.id)}</small>
            </a>
          ))}
        </section>
        {detail && detail.id === selected && (
          <section className="panel" aria-label={t("Selected audit event")}>
            <h2>{t("Selected audit event")}</h2>
            <Badge tone={detail.state === "DELIVERED" ? "good" : "attention"}>
              {enumCode(detail.state)}
            </Badge>
            <dl className="evidence-details">
              <dt>{t("Original audit event")}</dt>
              <dd className="mono">{detail.id}</dd>
              <dt>{t("Original resource")}</dt>
              <dd className="mono">{detail.resourceId ?? t("Unavailable")}</dd>
              <dt>{t("Action")}</dt>
              <dd>{detail.action ?? t("Unavailable")}</dd>
              <dt>{t("Original record digest")}</dt>
              <dd className="mono">{detail.sourceDigest}</dd>
              <dt>{t("Delivery acknowledged at (UTC)")}</dt>
              <dd>{detail.deliveredAt ?? t("Not acknowledged")}</dd>
              <dt>{t("Latest attempt")}</dt>
              <dd>
                {detail.lastAttempt
                  ? t(reason[detail.lastAttempt.outcome])
                  : t("No relay attempt retained")}
              </dd>
              <dt>{t("Attempted at (UTC)")}</dt>
              <dd>
                {detail.lastAttempt?.attemptedAt ??
                  t("No relay attempt retained")}
              </dd>
            </dl>
            {detail.receipt ? (
              <div>
                <h3>{t("Native audit receipt")}</h3>
                <dl className="evidence-details">
                  <dt>{t("Original native event")}</dt>
                  <dd className="mono">{detail.receipt.auditId}</dd>
                  <dt>{t("Controls chain digest")}</dt>
                  <dd className="mono">{detail.receipt.controlsDigest}</dd>
                  <dt>{t("Controls sequence")}</dt>
                  <dd>{detail.receipt.controlsSequence}</dd>
                  <dt>{t("Receipt confirmed at (UTC)")}</dt>
                  <dd>{detail.receipt.confirmedAt}</dd>
                  <dt>{t("Receipt origin")}</dt>
                  <dd>
                    {detail.receipt.origin === "LEGACY_VERIFIED"
                      ? t(
                          "Legacy delivery verified against original native evidence",
                        )
                      : t("Native confirmation")}
                  </dd>
                </dl>
              </div>
            ) : (
              <p className="notice">
                {t(
                  "Original native receipt not confirmed. Keep the original identity and worker recovery running. Investigate the retained source rather than replacing or deleting audit evidence.",
                )}
              </p>
            )}
          </section>
        )}
      </div>
    </>
  );
}
