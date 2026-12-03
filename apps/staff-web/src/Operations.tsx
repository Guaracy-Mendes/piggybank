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
  msg,
} from "@piggybank/web-core";

/* WP-26 operations monitor. Counts, alerts and repairs are native records; this page never writes balances. */
type Access = { capabilities: string[] };
type Snapshot = {
  id: string;
  asOf: string;
  digest: string;
  counts: {
    payments: {
      intentsByState: Record<string, number>;
      submissionsAwaitingOutcome: number;
      openRecoveryRequests: number;
      openReconciliationBreaks: number;
    };
    controls: { pendingChecks: number; overdueChecks: number };
    cases: {
      openByQueue: Record<string, number>;
      overdue: number;
      escalated: number;
    };
    integrations: {
      outbox: Record<string, { undelivered: number }>;
      deadLetters: Record<string, number>;
    };
    monitoring: { openAlerts: number };
    dataQuality: { openAlerts: number };
    notifications: Record<string, number>;
  };
  overdueCases: {
    id: string;
    kind: string;
    queue: string;
    nextAction: string;
    deadline: string;
  }[];
};
type Quality = {
  freshness: {
    status: "CURRENT" | "WITHIN_OBJECTIVE" | "STALE";
    lagSeconds: number;
    objectiveSeconds: number;
  };
  alerts: {
    id: string;
    checkCode: string;
    subject: string;
    state: "OPEN" | "CLEARED";
    nextAction: string;
    observation: { batchId?: string };
    caseId: string;
    caseState: string;
    firstDetectedAt: string;
    acknowledgedAt: string | null;
  }[];
};
type MonitoringAlert = {
  id: string;
  ruleCode: string;
  description: string;
  accountId: string;
  windowStart: string;
  windowEnd: string;
  evidence: { count: number; totalMinor: string };
  caseId: string;
  caseState: string;
  disposition: {
    disposition: string;
    rationale: string;
    makerPerson: string;
    checkerPerson: string | null;
  } | null;
};
type Notifications = {
  channels: { channel: string; available: boolean }[];
  counts: Record<string, number>;
  recent: {
    id: string;
    template: string;
    channel: string;
    recipient: string;
    state: string;
    attempts: number;
    lastError: string | null;
  }[];
};
type Paging = {
  ackSeconds: number;
  roster: { personId: string; tier: string; you: boolean }[];
  pages: {
    id: string;
    sourceKind: string;
    caseId: string | null;
    severity: string;
    summary: string;
    openedAt: string;
    deliveredAt: string | null;
    escalatedAt: string | null;
    acknowledgedAt: string | null;
    pagedYou: boolean;
    deliverySeconds: number | null;
  }[];
};
const sum = (o: Record<string, number>) =>
  Object.values(o).reduce((a, b) => a + b, 0);
const tst = (minor: string) => {
  const n = BigInt(minor);
  return (
    (n / 100n).toString() +
    "." +
    (n % 100n).toString().padStart(2, "0") +
    " TST"
  );
};

const traceKinds = {
  journal: msg("journal"),
  events: msg("events"),
  cases: msg("cases"),
  monitoring: msg("monitoring"),
  notifications: msg("notifications"),
};
export function OperationsView({ access }: { access: Access }) {
  const { client } = useSession(),
    can = (c: string) => access.capabilities.includes(c),
    [snapshot, setSnapshot] = useState<Snapshot>(),
    [quality, setQuality] = useState<Quality>(),
    [alerts, setAlerts] = useState<MonitoringAlert[]>(),
    [notes, setNotes] = useState<Notifications>(),
    [trace, setTrace] = useState<Record<string, unknown>>(),
    [paging, setPaging] = useState<Paging>(),
    [error, setError] = useState(""),
    [notice, setNotice] = useState(""),
    [busy, setBusy] = useState(false);
  const load = useCallback(async () => {
    // Each section loads independently: a role without one view still sees the others.
    const failures: string[] = [];
    await Promise.all([
      client
        .GET("/api/v1/staff/data-quality")
        .then(value)
        .then((q) => setQuality(q as unknown as Quality))
        .catch((e) => failures.push(message(e))),
      can("case.review") || can("case.approve")
        ? client
            .GET("/api/v1/staff/monitoring/alerts")
            .then(value)
            .then((m) =>
              setAlerts((m as { alerts?: MonitoringAlert[] }).alerts ?? []),
            )
            .catch((e) => failures.push(message(e)))
        : Promise.resolve(),
      client
        .GET("/api/v1/staff/pages")
        .then(value)
        .then((p) => setPaging(p as unknown as Paging))
        .catch((e) => failures.push(message(e))),
      client
        .GET("/api/v1/staff/notifications")
        .then(value)
        .then((n) => setNotes(n as unknown as Notifications))
        .catch((e) => failures.push(message(e))),
    ]);
    setError(failures[0] ?? "");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  async function act(run: () => Promise<string | void>) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const done = await run();
      if (done) setNotice(done);
      await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  const record = () =>
    act(async () => {
      setSnapshot(
        (await client
          .GET("/api/v1/staff/operations-report")
          .then(value)) as unknown as Snapshot,
      );
      return t("Operations snapshot recorded.");
    });
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("OPERATIONS")}</p>
          <h1>{t("Monitor backlogs, alerts and data quality.")}</h1>
          <p>
            {t(
              "Native counts at one snapshot, owned alerts with next actions, and safe customer messages.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void record()}>
          {t("Record operations snapshot")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p className="notice" role="status">
          {notice}
        </p>
      )}
      {paging && (
        <section className="panel" aria-label={t("On-call pages")}>
          <h2>{t("On-call pages")}</h2>
          <p>
            {t(
              "On call: {roster}. Unacknowledged pages escalate to the secondary after {minutes} minutes.",
              {
                roster:
                  paging.roster
                    .map(
                      (r) =>
                        enumWords(r.tier) +
                        " " +
                        short(r.personId) +
                        (r.you ? " " + t("(you)") : ""),
                    )
                    .join(" · ") || t("nobody"),
                minutes: Math.round(paging.ackSeconds / 60),
              },
            )}
          </p>
          {!paging.pages.length && <p>{t("No pages.")}</p>}
          {paging.pages.map((p) => (
            <article className="case-row" key={p.id}>
              <div>
                <strong>{p.summary}</strong>
                <Badge
                  tone={
                    p.acknowledgedAt
                      ? "neutral"
                      : p.severity === "CRITICAL"
                        ? "danger"
                        : "attention"
                  }
                >
                  {p.acknowledgedAt
                    ? t("Acknowledged")
                    : p.escalatedAt
                      ? t("Escalated")
                      : enumWords(p.severity)}
                </Badge>
              </div>
              <p>
                {enumWords(p.sourceKind)} ·{" "}
                {p.deliverySeconds === null
                  ? t("delivered not yet")
                  : t("delivered {seconds}s after detection", {
                      seconds: p.deliverySeconds,
                    })}
                {p.caseId ? (
                  <>
                    {" "}
                    · {t("case")}{" "}
                    <a href={"#/cases/" + p.caseId}>{short(p.caseId)}</a>
                  </>
                ) : null}
              </p>
              {!p.acknowledgedAt && p.pagedYou && (
                <button
                  disabled={busy}
                  onClick={() =>
                    void act(async () => {
                      await client
                        .POST("/api/v1/staff/pages/{id}/acknowledgement", {
                          params: { path: { id: p.id } },
                        })
                        .then(value);
                      return t("Page acknowledged.");
                    })
                  }
                >
                  {t("Acknowledge page")}
                </button>
              )}
            </article>
          ))}
        </section>
      )}
      {snapshot && (
        <section className="panel" aria-label={t("Operations snapshot")}>
          <h2>
            {t("Snapshot {time} UTC", {
              time: snapshot.asOf.slice(0, 19).replace("T", " "),
            })}
          </h2>
          <dl className="evidence-details">
            <dt>{t("Payments awaiting controls or provider")}</dt>
            <dd>
              {t("{intents} intents · {submissions} submissions", {
                intents: sum(snapshot.counts.payments.intentsByState),
                submissions:
                  snapshot.counts.payments.submissionsAwaitingOutcome,
              })}
            </dd>
            <dt>{t("Reconciliation breaks / recovery requests")}</dt>
            <dd>
              {snapshot.counts.payments.openReconciliationBreaks} /{" "}
              {snapshot.counts.payments.openRecoveryRequests}
            </dd>
            <dt>{t("Pending / overdue control checks")}</dt>
            <dd>
              {snapshot.counts.controls.pendingChecks} /{" "}
              {snapshot.counts.controls.overdueChecks}
            </dd>
            <dt>{t("Open cases (overdue · escalated)")}</dt>
            <dd>
              {sum(snapshot.counts.cases.openByQueue)} (
              {snapshot.counts.cases.overdue} ·{" "}
              {snapshot.counts.cases.escalated})
            </dd>
            <dt>{t("Undelivered events / quarantined events")}</dt>
            <dd>
              {Object.values(snapshot.counts.integrations.outbox).reduce(
                (a, b) => a + b.undelivered,
                0,
              )}{" "}
              / {sum(snapshot.counts.integrations.deadLetters)}
            </dd>
            <dt>{t("Open monitoring / data-quality alerts")}</dt>
            <dd>
              {snapshot.counts.monitoring.openAlerts} /{" "}
              {snapshot.counts.dataQuality.openAlerts}
            </dd>
            <dt>{t("Snapshot digest")}</dt>
            <dd className="mono">{snapshot.digest}</dd>
          </dl>
          {snapshot.overdueCases.length > 0 && (
            <>
              <h3>{t("Overdue cases")}</h3>
              {snapshot.overdueCases.map((c) => (
                <a className="case-row" key={c.id} href={"#/cases/" + c.id}>
                  <div>
                    <strong>
                      {enumCode(c.kind)} · {c.queue}
                    </strong>
                    <Badge tone="attention">{enumWords(c.nextAction)}</Badge>
                  </div>
                  <small>
                    {t("Due {time}", { time: c.deadline.slice(0, 16) })}
                  </small>
                </a>
              ))}
            </>
          )}
        </section>
      )}
      {quality && (
        <section className="panel" aria-label={t("Data quality")}>
          <h2>{t("Data quality")}</h2>
          <p>
            {t("Transaction projection:")}{" "}
            <Badge
              tone={quality.freshness.status === "STALE" ? "danger" : "good"}
            >
              {enumWords(quality.freshness.status)}
            </Badge>{" "}
            {t(
              "lag {lag} s (objective {objective} s). Spending decisions always use Core, never this projection.",
              {
                lag: quality.freshness.lagSeconds,
                objective: quality.freshness.objectiveSeconds,
              },
            )}
          </p>
          {!quality.alerts.length && <p>{t("No data-quality alerts.")}</p>}
          {quality.alerts.map((a) => (
            <article className="case-row" key={a.id}>
              <div>
                <strong>{enumWords(a.checkCode)}</strong>
                <Badge tone={a.state === "OPEN" ? "attention" : "neutral"}>
                  {a.state === "OPEN"
                    ? t("Open")
                    : a.acknowledgedAt
                      ? t("Closed")
                      : t("Cleared")}
                </Badge>
              </div>
              <p>
                {t("{subject} · next: {action}", {
                  subject: a.subject.length > 40 ? short(a.subject) : a.subject,
                  action: enumWords(a.nextAction),
                })}{" "}
                · {t("case")}{" "}
                <a href={"#/cases/" + a.caseId}>{short(a.caseId)}</a> (
                {enumWords(a.caseState)})
              </p>
              <div className="actions">
                {a.state === "OPEN" &&
                  a.checkCode === "MISSING_FINANCIAL_EVENT" &&
                  can("data.steward") &&
                  a.observation.batchId && (
                    <button
                      className="secondary"
                      disabled={busy}
                      onClick={() =>
                        void act(async () => {
                          const r = (await client
                            .POST("/api/v1/staff/data-quality/repairs", {
                              body: { batchId: a.observation.batchId! },
                            })
                            .then(value)) as unknown as {
                            rowsInserted: number;
                          };
                          return t(
                            "Projection repaired: {rows} read-model rows. No balance was written.",
                            { rows: r.rowsInserted },
                          );
                        })
                      }
                    >
                      {t("Repair projection")}
                    </button>
                  )}
                {a.state === "CLEARED" &&
                  !a.acknowledgedAt &&
                  can("data.steward") && (
                    <form
                      className="inline-form"
                      onSubmit={(e) => {
                        e.preventDefault();
                        const note = String(
                          new FormData(e.currentTarget).get("note"),
                        );
                        void act(async () => {
                          await client
                            .POST(
                              "/api/v1/staff/data-quality/alerts/{id}/acknowledgement",
                              {
                                params: { path: { id: a.id } },
                                body: { note },
                              },
                            )
                            .then(value);
                          return t("Alert acknowledged and case closed.");
                        });
                      }}
                    >
                      <label>
                        {t("Resolution note")}
                        <input
                          name="note"
                          required
                          minLength={3}
                          maxLength={500}
                        />
                      </label>
                      <button className="secondary" disabled={busy}>
                        {t("Acknowledge")}
                      </button>
                    </form>
                  )}
              </div>
            </article>
          ))}
        </section>
      )}
      {alerts && (
        <section className="panel" aria-label={t("Transaction monitoring")}>
          <h2>{t("Transaction monitoring")}</h2>
          {can("case.review") && (
            <form
              className="inline-form"
              onSubmit={(e) => {
                e.preventDefault();
                const f = new FormData(e.currentTarget);
                const from = new Date(String(f.get("from"))).toISOString(),
                  to = new Date(String(f.get("to"))).toISOString();
                void act(async () => {
                  const r = (await client
                    .POST("/api/v1/staff/monitoring/scans", {
                      body: { from, to },
                    })
                    .then(value)) as unknown as {
                    evaluated: number;
                    created: number;
                    existing: number;
                  };
                  return t(
                    "Retrospective scan evaluated {evaluated} facts: {created} new and {existing} existing alerts.",
                    {
                      evaluated: r.evaluated,
                      created: r.created,
                      existing: r.existing,
                    },
                  );
                });
              }}
            >
              <label>
                {t("Scan from")}
                <input name="from" type="datetime-local" required />
              </label>
              <label>
                {t("Scan to")}
                <input name="to" type="datetime-local" required />
              </label>
              <button className="secondary" disabled={busy}>
                {t("Run retrospective scan")}
              </button>
            </form>
          )}
          {!alerts.length && <p>{t("No monitoring alerts.")}</p>}
          {alerts.map((a) => (
            <article className="case-row" key={a.id}>
              <div>
                <strong>{enumWords(a.ruleCode)}</strong>
                <Badge
                  tone={a.caseState === "CLOSED" ? "neutral" : "attention"}
                >
                  {a.caseState === "CLOSED"
                    ? enumWords(a.disposition?.disposition ?? "closed")
                    : a.disposition
                      ? t("Awaiting approval")
                      : t("Open")}
                </Badge>
              </div>
              <p>
                {a.description}{" "}
                {t(
                  "Account {reference} · {count} facts · {total} · {from} → {to}",
                  {
                    reference: short(a.accountId),
                    count: a.evidence.count,
                    total: tst(a.evidence.totalMinor),
                    from: a.windowStart.slice(0, 16),
                    to: a.windowEnd.slice(0, 16),
                  },
                )}
              </p>
              {a.disposition && (
                <p>
                  {t("Rationale: {rationale}", {
                    rationale: a.disposition.rationale,
                  })}
                </p>
              )}
              {!a.disposition && can("case.review") && (
                <form
                  className="inline-form"
                  onSubmit={(e) => {
                    e.preventDefault();
                    const f = new FormData(e.currentTarget);
                    void act(async () => {
                      await client
                        .POST(
                          "/api/v1/staff/monitoring/alerts/{id}/disposition",
                          {
                            params: { path: { id: a.id } },
                            body: {
                              disposition: String(f.get("disposition")) as
                                "NO_FURTHER_ACTION" | "REFER_FINANCIAL_CRIME",
                              rationale: String(f.get("rationale")),
                            },
                          },
                        )
                        .then(value);
                      return t(
                        "Disposition proposed for independent approval.",
                      );
                    });
                  }}
                >
                  <label>
                    {t("Disposition")}
                    <select name="disposition">
                      <option value="NO_FURTHER_ACTION">
                        {t("No further action")}
                      </option>
                      <option value="REFER_FINANCIAL_CRIME">
                        {t("Refer to financial crime")}
                      </option>
                    </select>
                  </label>
                  <label>
                    {t("Rationale")}
                    <input
                      name="rationale"
                      required
                      minLength={3}
                      maxLength={1000}
                    />
                  </label>
                  <button disabled={busy}>{t("Propose disposition")}</button>
                </form>
              )}
              {a.disposition &&
                !a.disposition.checkerPerson &&
                can("case.approve") && (
                  <button
                    disabled={busy}
                    onClick={() =>
                      void act(async () => {
                        await client
                          .POST(
                            "/api/v1/staff/monitoring/alerts/{id}/approval",
                            {
                              params: { path: { id: a.id } },
                            },
                          )
                          .then(value);
                        return t("Disposition approved; case closed.");
                      })
                    }
                  >
                    {t("Approve disposition")}
                  </button>
                )}
            </article>
          ))}
        </section>
      )}
      {notes && (
        <section className="panel" aria-label={t("Customer messages")}>
          <h2>{t("Customer messages")}</h2>
          <p>
            {t(
              "Synthetic capture only. Delivered {delivered} · pending {pending} · failed {failed} · suppressed by preference {suppressed}.",
              {
                delivered: notes.counts.DELIVERED ?? 0,
                pending: notes.counts.PENDING ?? 0,
                failed: notes.counts.FAILED ?? 0,
                suppressed: notes.counts.SUPPRESSED ?? 0,
              },
            )}
          </p>
          {notes.channels.map((c) => (
            <form
              key={c.channel}
              className="inline-form"
              onSubmit={(e) => {
                e.preventDefault();
                const reason = String(
                  new FormData(e.currentTarget).get("reason"),
                );
                void act(async () => {
                  await client
                    .POST("/api/v1/staff/notifications/channels", {
                      body: {
                        channel: c.channel as "SYNTHETIC_EMAIL" | "IN_APP",
                        available: !c.available,
                        reason,
                      },
                    })
                    .then(value);
                  return c.available
                    ? t("{channel} marked unavailable.", {
                        channel: enumWords(c.channel),
                      })
                    : t("{channel} marked available.", {
                        channel: enumWords(c.channel),
                      });
                });
              }}
            >
              <span>
                <strong>{enumWords(c.channel)}</strong>{" "}
                <Badge tone={c.available ? "good" : "danger"}>
                  {c.available ? t("Available") : t("Unavailable")}
                </Badge>
              </span>
              {can("events.replay") && (
                <>
                  <label>
                    {t("Reason for {channel}", {
                      channel: enumWords(c.channel),
                    })}
                    <input
                      name="reason"
                      required
                      minLength={3}
                      maxLength={500}
                    />
                  </label>
                  <button className="secondary" disabled={busy}>
                    {c.available ? t("Mark unavailable") : t("Mark available")}
                  </button>
                </>
              )}
            </form>
          ))}
          <div className="table-scroll">
            <table className="data-table">
              <caption className="visually-hidden">
                {t("Recent customer messages")}
              </caption>
              <thead>
                <tr>
                  <th scope="col">{t("Template")}</th>
                  <th scope="col">{t("Channel")}</th>
                  <th scope="col">{t("State")}</th>
                  <th scope="col">{t("Attempts")}</th>
                </tr>
              </thead>
              <tbody>
                {notes.recent.map((n) => (
                  <tr key={n.id}>
                    <td>{enumWords(n.template)}</td>
                    <td>
                      {enumWords(n.channel)} <small>{n.recipient}</small>
                    </td>
                    <td>
                      {enumCode(n.state)}
                      {n.lastError ? " · " + enumWords(n.lastError) : ""}
                    </td>
                    <td>{n.attempts}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}
      <section className="panel" aria-label={t("Operation trace")}>
        <h2>{t("Trace an operation")}</h2>
        <form
          className="inline-form"
          onSubmit={(e) => {
            e.preventDefault();
            const id = String(new FormData(e.currentTarget).get("id") || "")
              .trim()
              .toLowerCase();
            if (!/^[a-f0-9-]{36}$/.test(id)) {
              setError(t("Enter a full identifier."));
              return;
            }
            void act(async () => {
              setTrace(
                (await client
                  .GET("/api/v1/staff/traces/{id}", {
                    params: { path: { id } },
                  })
                  .then(value)) as unknown as Record<string, unknown>,
              );
            });
          }}
        >
          <label>
            {t("Operation, batch, payment, account or case identifier")}
            <input name="id" required pattern="[a-fA-F0-9-]{36}" />
          </label>
          <button disabled={busy}>{t("Trace")}</button>
        </form>
        {trace && (
          <ul className="plain-list" aria-label={t("Trace result")}>
            {(
              [
                "journal",
                "events",
                "cases",
                "monitoring",
                "notifications",
              ] as const
            ).map((k) => (
              <li key={k}>
                {t("{kind}: {count} linked records", {
                  kind: t(traceKinds[k]),
                  count: Array.isArray(trace[k])
                    ? (trace[k] as unknown[]).length
                    : 0,
                })}
              </li>
            ))}
            <li>
              {t("payment: {found}", {
                found: trace.payment
                  ? t("linked payment instruction found")
                  : t("none"),
              })}
            </li>
          </ul>
        )}
      </section>
    </>
  );
}
