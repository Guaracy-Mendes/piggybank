import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  Badge,
  message,
  short,
  useSession,
  value,
  t,
  enumWords,
  enumCode,
} from "@piggybank/web-core";

/* WP-28 security workspace: staff-assisted recovery with independent approval, access recertification and the
   findings register. Every decision is attributable; PostgreSQL rechecks roles and independence. */
type Recovery = {
  id: string;
  kind: string;
  channel: string;
  state: string;
  createdAt: string;
  personId: string;
  reason: string;
  verification: string;
  risk: { level: string; signals: string[] };
  requestedBy: string;
  decidedBy: string | null;
  decisionReason: string | null;
};
type Item = {
  grantId: string;
  personId: string;
  role: string;
  validUntil: string;
  decision: string | null;
  reason: string | null;
  self: boolean;
};
type Review = {
  id: string;
  openedAt: string;
  closedAt: string | null;
  items: Item[];
} | null;
type Finding = {
  id: string;
  reference: string;
  title: string;
  severity: string;
  area: string;
  description: string;
  status: string;
  disposition: string | null;
  reportedBy: string;
  disposedBy: string | null;
};

export function SecurityView() {
  const { client } = useSession();
  const [recoveries, setRecoveries] = useState<Recovery[]>();
  const [review, setReview] = useState<Review>();
  const [findings, setFindings] = useState<{
    releaseBlocking: number;
    findings: Finding[];
  }>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const load = useCallback(async () => {
    const get = async (path: string) => {
      const r = await fetch(path, { credentials: "same-origin" });
      return r.ok ? r.json() : undefined;
    };
    setRecoveries(await get("/api/v1/staff/security/recoveries"));
    const rv = await get("/api/v1/staff/security/access-review");
    setReview(rv ? rv.review : undefined);
    setFindings(await get("/api/v1/staff/security/findings"));
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  async function act(run: () => Promise<string>) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      setNotice(await run());
      await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  const post = (path: string, body?: unknown, key = false) =>
    // Paths are typed in the generated contract; bodies are validated server-side.
    (
      client.POST as unknown as (
        p: string,
        o: unknown,
      ) => Promise<{ data?: unknown; response: Response }>
    )(path, {
      ...(body === undefined ? {} : { body }),
      params: key ? { header: { "Idempotency-Key": crypto.randomUUID() } } : {},
    }).then((r) => value(r as never)) as Promise<Record<string, unknown>>;
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("SECURITY")}</p>
          <h1>{t("Recovery, access reviews and findings.")}</h1>
          <p>
            {t(
              "Ownership verification, independent decisions and attributable evidence.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh security")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p className="notice" role="status">
          {notice}
        </p>
      )}
      {recoveries && (
        <section className="panel" aria-label={t("Account recovery")}>
          <h2>{t("Account recovery")}</h2>
          <form
            className="stack-form"
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              void act(async () => {
                const r = await post(
                  "/api/v1/staff/security/recoveries",
                  {
                    personId: String(f.get("person")).trim(),
                    kind: String(f.get("kind")),
                    verification: String(f.get("verification")),
                    reason: String(f.get("reason")),
                  },
                  true,
                );
                return r.state === "PENDING_APPROVAL"
                  ? t("Recovery needs independent security approval.")
                  : t("Recovery executed: every session was revoked.");
              });
            }}
          >
            <label>
              {t("Customer person identifier")}
              <input name="person" required pattern="[a-fA-F0-9-]{36}" />
            </label>
            <label>
              {t("Recovery")}
              <select name="kind" defaultValue="LOST_DEVICE">
                <option value="LOST_DEVICE">
                  {t("Lost device: sign out every session")}
                </option>
                <option value="CREDENTIAL_RESET">
                  {t("Credential reset: new password at next sign-in")}
                </option>
              </select>
            </label>
            <label>
              {t("Ownership verification")}
              <select name="verification" defaultValue="VERIFIED_CONTACT">
                <option value="VERIFIED_CONTACT">
                  {t("Verified contact confirmed")}
                </option>
                <option value="VERIFIED_EVIDENCE_REVIEW">
                  {t("Evidence reviewed")}
                </option>
              </select>
            </label>
            <label>
              {t("Recovery reason")}
              <input name="reason" required minLength={3} maxLength={500} />
            </label>
            <button disabled={busy}>{t("Request recovery")}</button>
          </form>
          {recoveries.map((r) => (
            <article className="case-row" key={r.id}>
              <div>
                <strong>
                  {t("{kind} · person {person}", {
                    kind: enumWords(r.kind),
                    person: short(r.personId),
                  })}
                </strong>
                <Badge
                  tone={
                    r.state === "EXECUTED"
                      ? "good"
                      : r.state === "REJECTED"
                        ? "neutral"
                        : "attention"
                  }
                >
                  {enumWords(r.state)}
                </Badge>
                {r.risk.level === "HIGH" && (
                  <Badge tone="danger">{t("High risk")}</Badge>
                )}
              </div>
              <p>
                {r.reason} · {enumWords(r.verification)} ·{" "}
                {r.channel === "CUSTOMER_SELF"
                  ? t("customer self-service")
                  : t("staff-assisted")}
                {r.risk.signals.length
                  ? " · " +
                    t("signals: {signals}", {
                      signals: r.risk.signals
                        .map((c) => enumWords(c))
                        .join(", "),
                    })
                  : ""}
              </p>
              {r.decisionReason && (
                <small>
                  {t("Decision:")} {r.decisionReason}
                </small>
              )}
              {r.state === "PENDING_APPROVAL" && (
                <form
                  className="inline-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    const f = new FormData(e.currentTarget);
                    const approve =
                      (e.nativeEvent as SubmitEvent).submitter?.getAttribute(
                        "value",
                      ) === "approve";
                    void act(async () => {
                      const d = await post(
                        `/api/v1/staff/security/recoveries/${r.id}/decision`,
                        { approve, reason: String(f.get("reason")) },
                      );
                      return d.state === "EXECUTED"
                        ? t("Approved and executed.")
                        : t("Recovery {state}.", {
                            state: enumWords(String(d.state)),
                          });
                    });
                  }}
                >
                  <label>
                    {t("Decision reason")}
                    <input
                      name="reason"
                      required
                      minLength={3}
                      maxLength={500}
                    />
                  </label>
                  <button name="decision" value="approve" disabled={busy}>
                    {t("Approve recovery")}
                  </button>
                  <button
                    className="secondary"
                    name="decision"
                    value="reject"
                    disabled={busy}
                  >
                    {t("Reject recovery")}
                  </button>
                </form>
              )}
            </article>
          ))}
        </section>
      )}
      {review !== undefined && (
        <section className="panel" aria-label={t("Access recertification")}>
          <h2>{t("Access recertification")}</h2>
          {!review || review.closedAt ? (
            <button
              disabled={busy}
              onClick={() =>
                void act(
                  async () => (
                    await post("/api/v1/staff/security/access-review"),
                    t("Access review opened.")
                  ),
                )
              }
            >
              {t("Open access review")}
            </button>
          ) : null}
          {review && (
            <>
              <p>
                {t("Review opened {time}", {
                  time: review.openedAt.slice(0, 16),
                })}
                {" · "}
                {review.closedAt
                  ? t("closed {time}", { time: review.closedAt.slice(0, 16) })
                  : t("in progress")}
              </p>
              <div className="table-scroll">
                <table className="data-table">
                  <caption className="visually-hidden">
                    {t("Role grants under review")}
                  </caption>
                  <thead>
                    <tr>
                      <th scope="col">{t("Role")}</th>
                      <th scope="col">{t("Person")}</th>
                      <th scope="col">{t("Decision")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {review.items.map((i) => (
                      <tr key={i.grantId}>
                        <td>{enumWords(i.role)}</td>
                        <td>
                          {short(i.personId)}
                          {i.self ? " (you)" : ""}
                        </td>
                        <td>
                          {i.decision ? (
                            <>
                              {enumWords(i.decision)} <small>{i.reason}</small>
                            </>
                          ) : i.self ? (
                            "Another reviewer must decide"
                          ) : (
                            <span className="inline-form">
                              <button
                                className="secondary"
                                disabled={busy}
                                aria-label={t("Keep {role} for {person}", {
                                  role: enumWords(i.role),
                                  person: short(i.personId),
                                })}
                                onClick={() =>
                                  void act(
                                    async () => (
                                      await post(
                                        `/api/v1/staff/security/access-review/${review.id}/items`,
                                        {
                                          grantId: i.grantId,
                                          decision: "KEEP",
                                          reason:
                                            "Still required for current duties",
                                        },
                                      ),
                                      t("Access kept.")
                                    ),
                                  )
                                }
                              >
                                {t("Keep")}
                              </button>
                              <button
                                className="secondary"
                                disabled={busy}
                                aria-label={t("Revoke {role} for {person}", {
                                  role: enumWords(i.role),
                                  person: short(i.personId),
                                })}
                                onClick={() =>
                                  void act(
                                    async () => (
                                      await post(
                                        `/api/v1/staff/security/access-review/${review.id}/items`,
                                        {
                                          grantId: i.grantId,
                                          decision: "REVOKE",
                                          reason: "No longer required",
                                        },
                                      ),
                                      t("Access revoked.")
                                    ),
                                  )
                                }
                              >
                                {t("Revoke")}
                              </button>
                            </span>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          )}
        </section>
      )}
      {findings && (
        <section className="panel" aria-label={t("Security findings")}>
          <h2>{t("Security findings")}</h2>
          <p>
            {t("Release-blocking open findings:")}{" "}
            <strong>{findings.releaseBlocking}</strong>.{" "}
            {t(
              "High and critical findings must be resolved; only lower severities may be accepted.",
            )}
          </p>
          <form
            className="stack-form"
            onSubmit={(e) => {
              e.preventDefault();
              const form = e.currentTarget;
              const f = new FormData(form);
              void act(async () => {
                await post("/api/v1/staff/security/findings", {
                  reference: String(f.get("reference")),
                  title: String(f.get("title")),
                  severity: String(f.get("severity")),
                  area: String(f.get("area")),
                  description: String(f.get("description")),
                });
                form.reset();
                return t("Finding recorded.");
              });
            }}
          >
            <label>
              {t("Reference (SF-000)")}
              <input name="reference" required pattern="SF-[0-9]{3,6}" />
            </label>
            <label>
              {t("Finding title")}
              <input name="title" required minLength={3} maxLength={200} />
            </label>
            <label>
              {t("Severity")}
              <select name="severity" defaultValue="MEDIUM">
                {["LOW", "MEDIUM", "HIGH", "CRITICAL"].map((x) => (
                  <option key={x} value={x}>
                    {enumWords(x)}
                  </option>
                ))}
              </select>
            </label>
            <label>
              {t("Area")}
              <input name="area" required minLength={2} maxLength={80} />
            </label>
            <label>
              {t("Description")}
              <input
                name="description"
                required
                minLength={3}
                maxLength={2000}
              />
            </label>
            <button disabled={busy}>{t("Record finding")}</button>
          </form>
          {findings.findings.map((x) => (
            <article className="case-row" key={x.id}>
              <div>
                <strong>
                  {x.reference} · {x.title}
                </strong>
                <Badge
                  tone={
                    x.status === "OPEN"
                      ? ["HIGH", "CRITICAL"].includes(x.severity)
                        ? "danger"
                        : "attention"
                      : "good"
                  }
                >
                  {enumWords(x.severity)} · {enumWords(x.status)}
                </Badge>
              </div>
              <p>
                {x.area} · {x.description}
              </p>
              {x.disposition && (
                <small>
                  {t("Disposition:")} {enumCode(x.disposition)}
                </small>
              )}
              {x.status === "OPEN" && (
                <form
                  className="inline-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    const f = new FormData(e.currentTarget);
                    void act(async () => {
                      await post(
                        `/api/v1/staff/security/findings/${x.id}/disposition`,
                        {
                          status: String(f.get("status")),
                          disposition: String(f.get("disposition")),
                          evidenceRef:
                            String(f.get("evidence") || "") || undefined,
                        },
                      );
                      return t("Finding disposed.");
                    });
                  }}
                >
                  <label>
                    {t("Outcome for {reference}", { reference: x.reference })}
                    <select name="status" defaultValue="RESOLVED">
                      <option value="RESOLVED">{t("Resolved")}</option>
                      {!["HIGH", "CRITICAL"].includes(x.severity) && (
                        <option value="ACCEPTED_RISK">
                          {t("Accepted risk")}
                        </option>
                      )}
                    </select>
                  </label>
                  <label>
                    {t("Disposition for {reference}", {
                      reference: x.reference,
                    })}
                    <input
                      name="disposition"
                      required
                      minLength={3}
                      maxLength={2000}
                    />
                  </label>
                  <label>
                    {t("Evidence reference for {reference}", {
                      reference: x.reference,
                    })}
                    <input name="evidence" maxLength={200} />
                  </label>
                  <button className="secondary" disabled={busy}>
                    {t("Record disposition")}
                  </button>
                </form>
              )}
            </article>
          ))}
        </section>
      )}
    </>
  );
}
