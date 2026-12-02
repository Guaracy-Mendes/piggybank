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
export function Credits({ originalId }: { originalId?: string }) {
  const { client } = useSession();
  const [items, setItems] = useState<Schema["CreditStatus"][]>([]);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try {
      setItems(await client.GET("/api/v1/payment-credits").then(value));
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 4000);
    return () => clearInterval(timer);
  }, [load]);
  const visible = originalId
    ? items.filter((c) => c.details.originalPaymentId === originalId)
    : items;
  return (
    <section className="card payment-card">
      <div className="spread">
        <h2>
          {originalId
            ? t("Linked returned funds")
            : t("Incoming & returned funds")}
        </h2>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh incoming funds")}
        </button>
      </div>
      <p className="muted">
        {t(
          "Funds become available after destination and screening checks. A return preserves the original payment and its fee.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {!visible.length ? (
        <p>{t("No matching incoming or returned funds.")}</p>
      ) : (
        visible.map((c) => (
          <article className="recipient-row" key={c.id}>
            <div>
              <strong>
                {c.details.eventType === "RETURN_SETTLED"
                  ? t("Returned payment")
                  : t("Incoming transfer")}{" "}
                · {money(c.details.amount)}
              </strong>
              <p>
                {t("Reference {reference} · {date} · Updated {time}", {
                  reference: short(c.id),
                  date: c.details.businessDate,
                  time: time(c.updatedAt),
                })}
              </p>
              {c.details.originalPaymentId && (
                <a href={"#/payments/" + c.details.originalPaymentId}>
                  {t("Original payment {reference}", {
                    reference: short(c.details.originalPaymentId),
                  })}
                </a>
              )}
              <p>
                {c.state === "CREDITED"
                  ? t("Credited to your account.")
                  : t("Funds are under review and are not available yet.")}
              </p>
              {c.allocationBatchId && (
                <small>
                  {t("Booking reference {reference}", {
                    reference: short(c.allocationBatchId),
                  })}
                </small>
              )}
            </div>
            <Badge tone={c.state === "CREDITED" ? "good" : "attention"}>
              {c.state === "CREDITED"
                ? t("Available")
                : ["RECEIVED", "CORE_SUSPENSE", "CONTROLS_PENDING"].includes(
                      c.state,
                    )
                  ? t("Checks in progress")
                  : t("With our team")}
            </Badge>
          </article>
        ))
      )}
    </section>
  );
}
