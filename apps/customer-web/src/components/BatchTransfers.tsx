import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  message,
  short,
  useSession,
  value,
  t,
  msg,
  formatMinor,
} from "@piggybank/web-core";
import type { Account } from "../types";
import { doneKey, stableKey } from "../lib/navigation";

/* WP-36 next-day transfers on the synthetic batch rail (SIM_BATCH). Approval uses the same identity confirmation as
   every payment; money is held when you confirm and leaves when the batch settles on the settlement date. */
type Recipient = {
  id: string;
  label: string;
  routingNumber: string;
  accountLast4: string;
};
type Entry = {
  id: string;
  recipientLabel: string;
  amountMinor: string;
  state: string;
  approvalUrl: string | null;
  settlementDate: string | null;
  reasonCode: string | null;
};
const tst = (minor: string) => `TST ${formatMinor(BigInt(minor))}`;
const stateLabels: Record<string, string> = {
  DRAFT: msg("Needs your approval"),
  QUEUED: msg("Waiting for the next batch"),
  SUBMITTED: msg("Sent to the rail"),
  SETTLED: msg("Settled"),
  RETURNED: msg("Returned to your account"),
  REJECTED: msg("Rejected by the rail; money released"),
  CANCELLED: msg("Cancelled"),
};
export function BatchTransfers({ accounts }: { accounts: Account[] }) {
  const { client } = useSession();
  const [recipients, setRecipients] = useState<Recipient[]>([]);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [label, setLabel] = useState("");
  const [routing, setRouting] = useState("");
  const [number, setNumber] = useState("");
  const [account, setAccount] = useState("");
  const [recipient, setRecipient] = useState("");
  const [amount, setAmount] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const load = useCallback(async () => {
    try {
      const [r, e] = await Promise.all([
        client.GET("/api/v1/batch/recipients").then(value),
        client.GET("/api/v1/batch/payments").then(value),
      ]);
      setRecipients(r as unknown as Recipient[]);
      setEntries(e as unknown as Entry[]);
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  const active = accounts.filter((a) => a.state === "ACTIVE");
  async function addRecipient() {
    const scope = "pb:batch-recipient:" + routing + number;
    try {
      await client
        .POST("/api/v1/batch/recipients", {
          params: { header: { "Idempotency-Key": stableKey(scope) } },
          body: { label, routingNumber: routing, accountNumber: number },
        })
        .then(value);
      doneKey(scope);
      setNotice(t("Recipient saved."));
      setLabel("");
      setRouting("");
      setNumber("");
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  async function create() {
    const scope = "pb:batch-entry:" + account + recipient + amount;
    try {
      await client
        .POST("/api/v1/batch/payments", {
          params: { header: { "Idempotency-Key": stableKey(scope) } },
          body: {
            accountId: account,
            recipientId: recipient,
            amountMinor: Math.round(Number(amount) * 100),
          },
        })
        .then(value);
      doneKey(scope);
      setNotice(
        t(
          "Transfer prepared. Approve it to hold the money for the next batch.",
        ),
      );
      setAmount("");
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  function approve(entry: Entry) {
    if (
      !entry.approvalUrl ||
      !/^\/auth\/customer\/step-up\/[a-f0-9-]{36}$/.test(entry.approvalUrl)
    )
      return;
    sessionStorage.setItem("pb:return", "/payments");
    window.location.assign(entry.approvalUrl);
  }
  async function act(entry: Entry, action: "confirmation" | "cancellation") {
    try {
      await client
        .POST(`/api/v1/batch/payments/{id}/${action}`, {
          params: { path: { id: entry.id } },
        })
        .then(value);
      setNotice(
        action === "confirmation"
          ? t("Approved. The money is held for the next batch.")
          : t("Transfer cancelled."),
      );
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <section className="section-space" aria-labelledby="batch-heading">
      <h2 id="batch-heading">{t("Next-day transfers")}</h2>
      <p className="muted">
        {t(
          "Send to an account at another bank on the synthetic batch rail. Approved before 16:00 UTC on a business day, it settles the next business day. You can cancel until the batch is sent.",
        )}
      </p>
      {error ? <Alert>{error}</Alert> : null}
      {notice ? <p role="status">{notice}</p> : null}
      <form
        className="card"
        onSubmit={(e) => {
          e.preventDefault();
          void addRecipient();
        }}
      >
        <h3>{t("Add a recipient")}</h3>
        <label>
          {t("Recipient name")}
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            maxLength={80}
            required
          />
        </label>
        <label>
          {t("Routing number")}
          <input
            value={routing}
            onChange={(e) => setRouting(e.target.value)}
            inputMode="numeric"
            pattern="[0-9]{9}"
            required
          />
        </label>
        <label>
          {t("Account number")}
          <input
            value={number}
            onChange={(e) => setNumber(e.target.value)}
            inputMode="numeric"
            pattern="[0-9]{4,17}"
            required
          />
        </label>
        <button className="secondary">{t("Save recipient")}</button>
      </form>
      {recipients.length && active.length ? (
        <form
          className="card"
          onSubmit={(e) => {
            e.preventDefault();
            void create();
          }}
        >
          <h3>{t("Prepare a transfer")}</h3>
          <label>
            {t("From account")}
            <select
              value={account}
              onChange={(e) => setAccount(e.target.value)}
              required
            >
              <option value="">{t("Choose an account")}</option>
              {active.map((a) => (
                <option key={a.id} value={a.id}>
                  {t("Account {reference}", { reference: short(a.id) })}
                </option>
              ))}
            </select>
          </label>
          <label>
            {t("To recipient")}
            <select
              value={recipient}
              onChange={(e) => setRecipient(e.target.value)}
              required
            >
              <option value="">{t("Choose a recipient")}</option>
              {recipients.map((r) => (
                <option key={r.id} value={r.id}>
                  {t("{label} · account ending {last4}", {
                    label: r.label,
                    last4: r.accountLast4,
                  })}
                </option>
              ))}
            </select>
          </label>
          <label>
            {t("Amount (TST)")}
            <input
              value={amount}
              onChange={(e) => setAmount(e.target.value)}
              inputMode="decimal"
              pattern="[0-9]{1,6}(\.[0-9]{1,2})?"
              required
            />
          </label>
          <button>{t("Prepare transfer")}</button>
        </form>
      ) : null}
      {entries.length ? (
        <ul className="card-list" aria-label={t("Next-day transfers")}>
          {entries.map((e) => (
            <li className="card" key={e.id}>
              <p>
                <strong>{e.recipientLabel}</strong> · {tst(e.amountMinor)} ·{" "}
                {t(stateLabels[e.state] ?? e.state)}
                {e.settlementDate && ["QUEUED", "SUBMITTED"].includes(e.state)
                  ? " · " + t("settles {date}", { date: e.settlementDate })
                  : ""}
                {e.reasonCode
                  ? " · " + t("reason {code}", { code: e.reasonCode })
                  : ""}
              </p>
              <div className="row">
                {e.state === "DRAFT" ? (
                  <>
                    <button onClick={() => approve(e)}>
                      {t("Confirm identity to approve")}
                    </button>
                    <button
                      className="secondary"
                      onClick={() => void act(e, "confirmation")}
                    >
                      {t("Complete approval")}
                    </button>
                  </>
                ) : null}
                {["DRAFT", "QUEUED"].includes(e.state) ? (
                  <button
                    className="secondary"
                    onClick={() => void act(e, "cancellation")}
                  >
                    {t("Cancel transfer")}
                  </button>
                ) : null}
              </div>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}
