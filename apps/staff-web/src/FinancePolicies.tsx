import { useCallback, useEffect, useRef, useState } from "react";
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
  enumCode,
} from "@piggybank/web-core";
import type { Access } from "./App";
import { FinanceBases } from "./FinanceBases";
type Record = Schema["PeriodicPolicyRequest"];
const addDays = (date: string, days: number) => {
  const result = new Date(date + "T00:00:00Z");
  result.setUTCDate(result.getUTCDate() + days);
  return result.toISOString().slice(0, 10);
};
export function FinancePolicies({
  access,
  selected,
  basisId,
}: {
  access: Access;
  selected?: string;
  basisId?: string;
}) {
  const { client } = useSession();
  const generation = useRef(0);
  const selection = useRef(selected);
  selection.current = selected;
  const [items, setItems] = useState<Record[]>([]),
    [detail, setDetail] = useState<Record>();
  const [error, setError] = useState(""),
    [notice, setNotice] = useState(""),
    [busy, setBusy] = useState(false);
  const [reviewed, setReviewed] = useState<string>(),
    [preview, setPreview] = useState<Schema["PeriodicPreview"]>();
  const [kind, setKind] = useState<
    "MONTHLY_FIXED_FEE" | "DAILY_CREDIT_ACCRUAL"
  >("MONTHLY_FIXED_FEE");
  const load = useCallback(async () => {
    const request = ++generation.current;
    try {
      const [records, record] = await Promise.all([
        client.GET("/api/v1/staff/finance/periodic-policies").then(value),
        selected
          ? client
              .GET("/api/v1/staff/finance/periodic-policies/{id}", {
                params: { path: { id: selected } },
              })
              .then(value)
          : Promise.resolve(undefined),
      ]);
      if (request !== generation.current || selection.current !== selected)
        return;
      setItems(records);
      setDetail(record);
      setError("");
    } catch (e) {
      if (request === generation.current && selection.current === selected)
        setError(message(e));
    }
  }, [client, selected]);
  useEffect(() => {
    setDetail(undefined);
    setPreview(undefined);
    setReviewed(undefined);
    void load();
  }, [load]);
  async function propose(form: HTMLFormElement) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const fields = new FormData(form),
        get = (name: string) => String(fields.get(name) ?? "");
      const until = get("until"),
        from = get("from"),
        version = Number(get("version"));
      const calculation: Schema["PeriodicCalculation"] =
        kind === "MONTHLY_FIXED_FEE"
          ? {
              kind,
              amount: {
                minorUnits: get("amount"),
                currency: { code: "TST", scale: 2 },
              },
            }
          : {
              kind,
              annualBasisPoints: Number(get("rate")),
              dayCount: "ACT_365_FIXED",
              basis: "NONNEGATIVE_CLOSING_BOOKED",
              rounding: "HALF_UP_EACH_DAY",
            };
      const material = {
        code: get("code"),
        version,
        label: "SYNTHETIC" as const,
        activation: "PREVIEW_ONLY" as const,
        productVersionId: get("product"),
        effectiveFrom: from,
        effectiveUntil: until,
        calendar: {
          code: get("calendar"),
          version,
          timezone: "UTC" as const,
          coverageFrom: from,
          coverageUntil: addDays(until, 15),
          businessWeekdays: get("weekdays").split(",").map(Number),
          holidays: get("holidays").split(/\s+/).filter(Boolean).sort(),
          cutoff:
            get("cutoff").length === 5 ? get("cutoff") + ":00" : get("cutoff"),
          rollConvention: "FOLLOWING_14_DAYS" as const,
        },
        calculation,
      };
      const reason = get("reason");
      const bytes = new Uint8Array(
        await crypto.subtle.digest(
          "SHA-256",
          new TextEncoder().encode(JSON.stringify({ material, reason })),
        ),
      );
      const scope =
        "pb:periodic-policy:" +
        access.personId +
        ":" +
        Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
      const saved = sessionStorage.getItem(scope);
      const ids: { key: string; policy: string; calendar: string } = saved
        ? JSON.parse(saved)
        : {
            key: crypto.randomUUID(),
            policy: crypto.randomUUID(),
            calendar: crypto.randomUUID(),
          };
      sessionStorage.setItem(scope, JSON.stringify(ids));
      const result = await client
        .POST("/api/v1/staff/finance/periodic-policies", {
          params: { header: { "Idempotency-Key": ids.key } },
          body: {
            policy: {
              ...material,
              id: ids.policy,
              calendar: { ...material.calendar, id: ids.calendar },
            },
            reason,
          },
        })
        .then(value);
      location.hash = "/finance/policies/" + result.id;
      setNotice(
        t(
          "Policy request saved. Independent approval and publication are required for previews.",
        ),
      );
      if (selection.current === result.id) await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  async function act(action: "approval" | "publication") {
    if (!detail) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const options = {
        params: { path: { id: detail.id } },
        body: { detailsDigest: detail.policyDigest },
      };
      const result =
        action === "approval"
          ? await client
              .POST(
                "/api/v1/staff/finance/periodic-policies/{id}/approval",
                options,
              )
              .then(value)
          : await client
              .POST(
                "/api/v1/staff/finance/periodic-policies/{id}/publication",
                options,
              )
              .then(value);
      if (selection.current === result.id) setDetail(result);
      setNotice(
        action === "approval"
          ? t("Independent policy approval recorded.")
          : t("Preview policy published. Customer charges remain disabled."),
      );
      await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  async function calculate(form: HTMLFormElement) {
    if (!detail) return;
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      const fields = new FormData(form),
        basis = String(fields.get("basis") ?? "");
      setPreview(
        await client
          .POST("/api/v1/staff/finance/periodic-policies/{id}/preview", {
            params: { path: { id: detail.id } },
            body: {
              periodStart: String(fields.get("period")),
              evaluatedAt: String(fields.get("clock")),
              closingBooked:
                detail.policy.calculation.kind === "DAILY_CREDIT_ACCRUAL"
                  ? { minorUnits: basis, currency: { code: "TST", scale: 2 } }
                  : null,
            },
          })
          .then(value),
      );
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("PERIODIC ACCOUNTING")}</p>
          <h1>{t("Review the rule before a charge.")}</h1>
          <p>
            {t(
              "Versioned synthetic policies, explicit business calendars and exact calculation previews.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh policies")}
        </button>
      </div>
      <p className="notice">
        {t(
          "Preview only. These policies do not enroll accounts or post fees or interest. Manual previews use operator supplied balances. Native bases capture Core journal evidence.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      <div className="queue-layout">
        <section className="panel">
          <h2>{t("Policy register")}</h2>
          <p>
            {t(
              "Most recent 100 requests. Each publication preserves its original calendar and calculation.",
            )}
          </p>
          {!items.length && (
            <p>{t("No periodic policies have been requested.")}</p>
          )}
          {items.map((r) => (
            <a
              className="case-row"
              key={r.id}
              href={"#/finance/policies/" + r.id}
              aria-current={r.id === selected ? "page" : undefined}
            >
              <div>
                <strong>
                  {t("{code} · Version {version}", {
                    code: r.policy.code,
                    version: r.policy.version,
                  })}
                </strong>
                <Badge>{enumCode(r.state)}</Badge>
              </div>
              <p>
                {r.policy.calculation.kind === "MONTHLY_FIXED_FEE"
                  ? t("Monthly fixed fee")
                  : t("Daily credit accrual")}{" "}
                ·{" "}
                {t("{from} to {until}", {
                  from: r.policy.effectiveFrom,
                  until: r.policy.effectiveUntil,
                })}
              </p>
              <small>
                {short(r.id)} · {time(r.createdAt)}
              </small>
            </a>
          ))}
        </section>
        {detail && detail.id === selected && (
          <section className="panel" aria-label={t("Selected periodic policy")}>
            <h2>{t("Review periodic policy")}</h2>
            <Badge>{enumCode(detail.state)}</Badge>
            <p>{detail.reason}</p>
            <dl className="evidence-details">
              <dt>{t("Rule")}</dt>
              <dd>
                {t("{code} · Version {version} · {activation}", {
                  code: detail.policy.code,
                  version: detail.policy.version,
                  activation: detail.policy.activation,
                })}
              </dd>
              <dt>{t("Product version")}</dt>
              <dd className="mono">{detail.policy.productVersionId}</dd>
              <dt>{t("Effective period")}</dt>
              <dd>
                {t("{from} inclusive to {until} exclusive", {
                  from: detail.policy.effectiveFrom,
                  until: detail.policy.effectiveUntil,
                })}
              </dd>
              <dt>{t("Calculation")}</dt>
              <dd>
                {detail.policy.calculation.kind === "MONTHLY_FIXED_FEE"
                  ? t("{amount} per complete calendar month", {
                      amount: money(detail.policy.calculation.amount),
                    })
                  : t(
                      "{bps} annual basis points · ACT/365 fixed · nonnegative closing booked balance · half up each day",
                      { bps: detail.policy.calculation.annualBasisPoints },
                    )}
              </dd>
              <dt>{t("Calendar snapshot")}</dt>
              <dd>
                {t("{code} · Version {version} · {id}", {
                  code: detail.policy.calendar.code,
                  version: detail.policy.calendar.version,
                  id: detail.policy.calendar.id,
                })}
              </dd>
              <dt>{t("Calendar coverage")}</dt>
              <dd>
                {t("{from} inclusive to {until} exclusive", {
                  from: detail.policy.calendar.coverageFrom,
                  until: detail.policy.calendar.coverageUntil,
                })}
              </dd>
              <dt>{t("Business weekdays")}</dt>
              <dd>
                {detail.policy.calendar.businessWeekdays.join(", ")} · ISO
                Monday = 1
              </dd>
              <dt>{t("Holidays")}</dt>
              <dd>
                {detail.policy.calendar.holidays.join(", ") ||
                  t("None declared")}
              </dd>
              <dt>{t("Due rule")}</dt>
              <dd>
                {t(
                  "{cutoff} UTC on the first business day on or after period end, within 14 days. Equality at cutoff is due.",
                  { cutoff: detail.policy.calendar.cutoff },
                )}
              </dd>
              <dt>{t("Policy digest")}</dt>
              <dd className="mono">{detail.policyDigest}</dd>
              <dt>{t("Canonical maker")}</dt>
              <dd className="mono">{detail.makerPerson}</dd>
              <dt>{t("Canonical checker")}</dt>
              <dd className="mono">{detail.checkerPerson ?? t("Pending")}</dd>
              <dt>{t("Approval expires")}</dt>
              <dd>{time(detail.expiresAt)}</dd>
              <dt>{t("Registration")}</dt>
              <dd>{detail.registrationReason}</dd>
              {detail.publication && (
                <>
                  <dt>{t("Published")}</dt>
                  <dd>{time(detail.publication.publishedAt)}</dd>
                </>
              )}
            </dl>
            {access.capabilities.includes("finance.approve") &&
              detail.makerPerson !== access.personId &&
              ["STAGED", "PENDING", "APPROVED"].includes(detail.state) && (
                <>
                  <label className="revision-review">
                    <input
                      type="checkbox"
                      checked={reviewed === detail.policyDigest}
                      onChange={(e) =>
                        setReviewed(
                          e.target.checked ? detail.policyDigest : undefined,
                        )
                      }
                    />
                    {t("I reviewed this policy, calendar and digest.")}
                  </label>
                  <button
                    disabled={busy || reviewed !== detail.policyDigest}
                    onClick={() => void act("approval")}
                  >
                    {t("Approve preview policy")}
                  </button>
                </>
              )}
            {access.capabilities.includes("finance.recover") &&
              detail.makerPerson === access.personId &&
              detail.state === "APPROVED" && (
                <button disabled={busy} onClick={() => void act("publication")}>
                  {t("Publish preview policy")}
                </button>
              )}
            {detail.publication && (
              <form
                className="configuration-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void calculate(e.currentTarget);
                }}
                key={detail.id}
              >
                <h3 className="wide">{t("Calculate an exact preview")}</h3>
                <label htmlFor="preview-period">{t("Period start")}</label>
                <input
                  id="preview-period"
                  name="period"
                  type="date"
                  defaultValue={detail.policy.effectiveFrom}
                  required
                />
                {detail.policy.calculation.kind === "DAILY_CREDIT_ACCRUAL" && (
                  <>
                    <label htmlFor="preview-basis">
                      {t("Closing booked minor units")}
                    </label>
                    <input
                      id="preview-basis"
                      name="basis"
                      inputMode="numeric"
                      pattern="0|[1-9][0-9]{0,18}"
                      maxLength={19}
                      defaultValue="0"
                      required
                    />
                    <p className="wide">
                      {t(
                        "Operator supplied TST minor units; this is not a captured Core account balance.",
                      )}
                    </p>
                  </>
                )}
                <label htmlFor="preview-clock">{t("Evaluate at UTC")}</label>
                <input
                  id="preview-clock"
                  name="clock"
                  type="text"
                  defaultValue={new Date().toISOString()}
                  required
                />
                <button disabled={busy}>{t("Calculate preview")}</button>
              </form>
            )}
            {preview && preview.policyId === detail.policy.id && (
              <div role="status" className="notice">
                <h3>{t("Calculation preview")}</h3>
                <dl className="evidence-details">
                  <dt>{t("Amount")}</dt>
                  <dd>{money(preview.amount)}</dd>
                  <dt>{t("Exact minor units")}</dt>
                  <dd>{preview.amount.minorUnits}</dd>
                  <dt>{t("Period")}</dt>
                  <dd>
                    {t("{from} inclusive to {until} exclusive", {
                      from: preview.periodStart,
                      until: preview.periodEnd,
                    })}
                  </dd>
                  <dt>{t("Due at (UTC)")}</dt>
                  <dd>{preview.dueAt}</dd>
                  <dt>{t("Evaluated at (UTC)")}</dt>
                  <dd>{preview.evaluatedAt}</dd>
                  <dt>{t("Due at evaluated time")}</dt>
                  <dd>{preview.isDue ? t("Yes") : t("No")}</dd>
                  <dt>{t("Exact fraction")}</dt>
                  <dd>
                    {preview.exactNumerator} / {preview.exactDenominator}
                  </dd>
                  <dt>{t("Basis source")}</dt>
                  <dd>{t("Operator supplied preview only")}</dd>
                  <dt>{t("Policy digest")}</dt>
                  <dd className="mono">{preview.policyDigest}</dd>
                </dl>
              </div>
            )}
          </section>
        )}
      </div>
      {detail?.publication && detail.id === selected && (
        <FinanceBases
          key={detail.id}
          access={access}
          request={detail}
          selected={basisId}
        />
      )}
      {access.capabilities.includes("finance.recover") && (
        <section className="panel">
          <h2>{t("Propose a preview policy")}</h2>
          <p>
            {t(
              "Versions use disjoint effective periods. A later version starts in the future and cannot rewrite an earlier period. Calendars are frozen within each policy.",
            )}
          </p>
          <form
            className="configuration-form"
            onSubmit={(e) => {
              e.preventDefault();
              void propose(e.currentTarget);
            }}
          >
            <label htmlFor="policy-product">{t("Product version ID")}</label>
            <input
              id="policy-product"
              name="product"
              pattern="[a-f0-9-]{36}"
              required
            />
            <label htmlFor="policy-code">{t("Rule code")}</label>
            <input
              id="policy-code"
              name="code"
              pattern="[A-Z][A-Z0-9_]{0,31}"
              maxLength={32}
              required
            />
            <label htmlFor="policy-version">{t("Policy version")}</label>
            <input
              id="policy-version"
              name="version"
              type="number"
              min="1"
              max="2147483647"
              defaultValue="1"
              required
            />
            <label htmlFor="policy-from">{t("Effective from")}</label>
            <input id="policy-from" name="from" type="date" required />
            <label htmlFor="policy-until">
              {t("Effective until, exclusive")}
            </label>
            <input id="policy-until" name="until" type="date" required />
            <label htmlFor="policy-kind">{t("Calculation kind")}</label>
            <select
              id="policy-kind"
              value={kind}
              onChange={(e) => setKind(e.target.value as typeof kind)}
            >
              <option value="MONTHLY_FIXED_FEE">
                {t("Monthly fixed fee")}
              </option>
              <option value="DAILY_CREDIT_ACCRUAL">
                {t("Daily credit accrual")}
              </option>
            </select>
            {kind === "MONTHLY_FIXED_FEE" ? (
              <>
                <label htmlFor="policy-amount">
                  {t("Monthly fee minor units")}
                </label>
                <input
                  id="policy-amount"
                  name="amount"
                  inputMode="numeric"
                  pattern="[1-9][0-9]{0,18}"
                  maxLength={19}
                  required
                />
                <p className="wide">
                  {t("Whole calendar months only; no proration.")}
                </p>
              </>
            ) : (
              <>
                <label htmlFor="policy-rate">{t("Annual basis points")}</label>
                <input
                  id="policy-rate"
                  name="rate"
                  type="number"
                  min="1"
                  max="10000"
                  required
                />
                <p className="wide">
                  {t(
                    "Actual days / fixed 365, nonnegative closing booked basis, half up in minor units each day.",
                  )}
                </p>
              </>
            )}
            <label htmlFor="policy-calendar">{t("Calendar code")}</label>
            <input
              id="policy-calendar"
              name="calendar"
              pattern="[A-Z][A-Z0-9_]{0,31}"
              defaultValue="SYNTHETIC_UTC"
              required
            />
            <label htmlFor="policy-weekdays">
              {t("Business weekdays, comma separated")}
            </label>
            <input
              id="policy-weekdays"
              name="weekdays"
              pattern="[1-7](,[1-7]){0,6}"
              defaultValue="1,2,3,4,5"
              required
            />
            <p className="wide">ISO Monday = 1; ascending and unique.</p>
            <label htmlFor="policy-holidays">
              {t("Holidays, one YYYY-MM-DD per line")}
            </label>
            <textarea
              id="policy-holidays"
              name="holidays"
              rows={3}
              maxLength={4026}
            />
            <label htmlFor="policy-cutoff">{t("Cutoff in UTC")}</label>
            <input
              id="policy-cutoff"
              name="cutoff"
              type="time"
              step="1"
              defaultValue="17:00:00"
              required
            />
            <p className="wide">
              {t(
                "Calendar coverage begins at effective from and ends 15 days after effective until. Period end rolls forward to the first declared business day within 14 days.",
              )}
            </p>
            <label htmlFor="policy-reason">{t("Reason for policy")}</label>
            <textarea
              id="policy-reason"
              name="reason"
              minLength={4}
              maxLength={240}
              required
              rows={3}
            />
            <button disabled={busy}>{t("Save preview policy request")}</button>
          </form>
        </section>
      )}
    </>
  );
}
