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
} from "@piggybank/web-core";
export function CreditInquiry({ originalId }: { originalId?: string }) {
  const { client } = useSession();
  const [items, setItems] = useState<Schema["CreditStatus"][]>([]);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try {
      setItems(await client.GET("/api/v1/staff/payment-credits").then(value));
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  const visible = originalId
    ? items.filter((c) => c.details.originalPaymentId === originalId)
    : items;
  return (
    <section className="panel">
      <div className="panel-title">
        <h2>
          {originalId
            ? t("Linked returns and credit evidence")
            : t("Incoming & returned funds")}
        </h2>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh credit inquiry")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      <p>
        {t(
          "Signed receipt, suspense accounting and customer allocation are separate records. Restricted destinations remain owned by operations.",
        )}
      </p>
      {!visible.length ? (
        <p>{t("No matching credit movements.")}</p>
      ) : (
        visible.map((c) => (
          <article className="case-row" key={c.id}>
            <div>
              <strong>
                {c.details.eventType === "RETURN_SETTLED"
                  ? t("Return")
                  : t("Inbound")}{" "}
                · {short(c.id)} · {money(c.details.amount)}
              </strong>
              <Badge tone={c.state === "CREDITED" ? "good" : "attention"}>
                {c.state.replaceAll("_", " ")}
              </Badge>
            </div>
            <dl className="facts">
              <div>
                <dt>{t("Provider evidence")}</dt>
                <dd>{c.details.evidenceId}</dd>
              </div>
              <div>
                <dt>{t("Destination")}</dt>
                <dd>
                  {c.targetAccountId ?? t("Unmatched receiving reference")}
                </dd>
              </div>
              <div>
                <dt>{t("Original outgoing payment")}</dt>
                <dd>
                  {c.details.originalPaymentId ? (
                    <a href={"#/payments/" + c.details.originalPaymentId}>
                      {c.details.originalPaymentId}
                    </a>
                  ) : (
                    "Incoming transfer"
                  )}
                </dd>
              </div>
              <div>
                <dt>{t("Suspense receipt")}</dt>
                <dd>{c.suspenseBatchId ?? t("Accounting pending")}</dd>
              </div>
              <div>
                <dt>{t("Customer credit receipt")}</dt>
                <dd>{c.allocationBatchId ?? t("No customer credit")}</dd>
              </div>
              <div>
                <dt>{t("Current reason")}</dt>
                <dd>{c.reasonCode.replaceAll("_", " ")}</dd>
              </div>
            </dl>
            <small>
              {t("Business date {date} · Updated {time}", {
                date: c.details.businessDate,
                time: time(c.updatedAt),
              })}
            </small>
          </article>
        ))
      )}
    </section>
  );
}
export function QuarantineInquiry() {
  const { client } = useSession();
  const [items, setItems] = useState<Schema["EvidenceQuarantine"][]>([]);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try {
      setItems(
        (
          await client
            .GET("/api/v1/staff/payment-evidence-quarantine")
            .then(value)
        ).items,
      );
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  return (
    <section className="panel">
      <div className="panel-title">
        <h2>{t("Quarantined provider evidence")}</h2>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh evidence quarantine")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      <p>
        {t(
          "Each investigation reference has an owned payment case. Conflicting evidence cannot replace an accepted financial result.",
        )}
      </p>
      {!items.length ? (
        <p>{t("No quarantined provider evidence.")}</p>
      ) : (
        items.map((q) => (
          <article className="case-row" key={q.id}>
            <strong>
              {t("Investigation {reference}", { reference: short(q.id) })}
            </strong>
            <p>{q.reasonCode.replaceAll("_", " ")}</p>
            <small>
              {t("Related payment {payment} · {time} · Digest {digest}", {
                payment: q.paymentId ?? t("Unmatched"),
                time: time(q.recordedAt),
                digest: q.digest.slice(0, 16),
              })}
            </small>
          </article>
        ))
      )}
    </section>
  );
}
