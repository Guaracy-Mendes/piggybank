import { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  message,
  money,
  short,
  time,
  useSession,
  value,
  t,
  enumWords,
} from "@piggybank/web-core";

/* WP-40 liquidity forecasting and controlled finance automation. Forecasts use only fresh signed liquidity evidence as
   confirmed funds; a breach restricts new external submissions and opens an owned Finance case. Automated prefunding
   needs a Finance maker and a different approver, and Core books it once within approved limits. */
type Output = {
  status: string;
  outcome: string;
  flags: string[];
  confirmedAvailableMinor: string | null;
  expectedOutflowMinor: string;
  highOutflowMinor: string;
  projectedLowMinor: string | null;
  minBufferMinor: string;
  prefundingMinor: string | null;
  daysWithData: number;
  backtest: {
    days: number;
    observedDays: number;
    modelMaeMinor: string;
    naiveMaeMinor: string;
    bandCoverage: string;
  } | null;
};
type Forecast = {
  id: string;
  policyVersion: number;
  status: string;
  outcome: string;
  output: Output;
  automatic: boolean;
  requestedBy: string;
  createdAt: string;
  escalation: { kind: string; caseId: string; reused: boolean } | null;
  restrictionId: string | null;
  action: { id: string; amountMinor: string; state: string } | null;
  reproductions: { matched: boolean; at: string }[];
};
type PolicyDocument = {
  model: { lookbackDays: number; k: number; minHistoryDays: number };
  limits: {
    minBufferMinor: string;
    maxActionMinor: string;
    maxDailyActionMinor: string;
    maxForecastAgeSeconds: number;
  };
  automation: {
    proposePrefunding: boolean;
    targetBufferMinor: string;
    scheduleMinutes: number;
  };
};
type View = {
  activeVersion: number;
  restricted: boolean;
  policies: {
    version: number;
    document: PolicyDocument;
    proposedBy: string | null;
    outcome: string | null;
    decidedBy: string | null;
  }[];
  forecasts: Forecast[];
  restrictions: {
    id: string;
    actions: string[];
    caseId: string;
    createdAt: string;
    active: boolean;
    lifts: {
      id: string;
      proposedBy: string;
      outcome: string | null;
      decidedBy: string | null;
    }[];
  }[];
  actions: {
    id: string;
    amountMinor: string;
    state: string;
    confirmedBy: string | null;
    decidedBy: string | null;
    batchId: string | null;
    createdAt: string;
  }[];
  outcomes: {
    forecastId: string;
    businessDate: string;
    expectedOutflowMinor: string;
    actualOutflowMinor: string;
    withinBand: boolean;
  }[];
};
const tst = (minor: string | null) =>
  minor === null
    ? t("not confirmed")
    : money({ minorUnits: minor, currency: { code: "TST", scale: 2 } });
const tone = (outcome: string) =>
  outcome === "WITHIN_LIMITS" ? "good" : "attention";

export function LiquidityView() {
  const { client } = useSession();
  const [view, setView] = useState<View | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [buffer, setBuffer] = useState("");
  const load = () =>
    client
      .GET("/api/v1/staff/liquidity/forecasts")
      .then(value)
      .then((v) => setView(v as unknown as View))
      .catch((e) => setError(message(e)));
  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client]);
  async function act(run: () => Promise<unknown>, done: string) {
    setError("");
    setNotice("");
    try {
      await run();
      setNotice(done);
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  const id = (x: string) => ({ params: { path: { id: x } } });
  const latest = view?.forecasts[0];
  const active = view?.policies.find((p) => p.version === view.activeVersion);
  return (
    <section aria-labelledby="liquidity-heading">
      <h1 id="liquidity-heading">{t("Liquidity forecast")}</h1>
      <p className="muted">
        {t(
          "Confirmed funds come only from fresh signed liquidity evidence. History is the governed warehouse at a recorded cut, so every forecast can be reproduced. Real treasury feeds and limits need DEC-03/06/07/12.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p className="notice" role="status">
          {notice}
        </p>
      )}
      <button
        onClick={() =>
          void act(
            () => client.POST("/api/v1/staff/liquidity/forecasts").then(value),
            t("Forecast recorded."),
          )
        }
      >
        {t("Run forecast now")}
      </button>
      {view && (
        <>
          {view.restricted ? (
            <p className="notice" role="status" data-testid="restriction">
              <Badge tone="attention">{t("Restricted")}</Badge>{" "}
              {t(
                "New external payment submissions are paused by a liquidity breach.",
              )}
            </p>
          ) : (
            <p data-testid="restriction">
              <Badge tone="good">{t("Open")}</Badge>{" "}
              {t("External payment submissions are not restricted.")}
            </p>
          )}
          {latest && (
            <article className="card" data-testid="latest-forecast">
              <h2>{t("Latest forecast")}</h2>
              <p>
                <Badge tone={tone(latest.outcome)}>
                  {enumWords(latest.outcome)}
                </Badge>{" "}
                <Badge>{enumWords(latest.status)}</Badge> ·{" "}
                {t("policy v{version} · {trigger} · {time}", {
                  version: latest.policyVersion,
                  trigger: latest.automatic
                    ? t("scheduled")
                    : t("by {person}", { person: latest.requestedBy }),
                  time: time(latest.createdAt),
                })}
              </p>
              <dl className="facts">
                <dt>{t("Confirmed available")}</dt>
                <dd data-testid="confirmed-available">
                  {tst(latest.output.confirmedAvailableMinor)}
                </dd>
                <dt>{t("Expected outflow (high band)")}</dt>
                <dd>
                  {tst(latest.output.expectedOutflowMinor)} (
                  {tst(latest.output.highOutflowMinor)})
                </dd>
                <dt>{t("Projected low against buffer")}</dt>
                <dd data-testid="projected-low">
                  {t("{low} against {buffer}", {
                    low: tst(latest.output.projectedLowMinor),
                    buffer: tst(latest.output.minBufferMinor),
                  })}
                </dd>
                <dt>{t("History")}</dt>
                <dd>
                  {t("{days} days with data", {
                    days: latest.output.daysWithData,
                  })}
                </dd>
                {latest.output.backtest && (
                  <>
                    <dt>{t("Backtest against actual outflow")}</dt>
                    <dd>
                      {t(
                        "{days} days ({observed} observed): model error {model}, previous-day baseline {naive} minor units; band coverage {coverage}%. Local synthetic history only.",
                        {
                          days: latest.output.backtest.days,
                          observed: latest.output.backtest.observedDays,
                          model: latest.output.backtest.modelMaeMinor,
                          naive: latest.output.backtest.naiveMaeMinor,
                          coverage: Math.round(
                            Number(latest.output.backtest.bandCoverage) * 100,
                          ),
                        },
                      )}
                    </dd>
                  </>
                )}
              </dl>
              {latest.output.flags.length > 0 && (
                <p data-testid="forecast-flags">
                  {t("Flags: {flags}", {
                    flags: latest.output.flags
                      .map((c) => enumWords(c))
                      .join(", "),
                  })}
                </p>
              )}
              {latest.escalation && (
                <p>
                  {latest.escalation.reused
                    ? t(
                        "Escalated as {kind} to Finance case {reference} (open case reused).",
                        {
                          kind: enumWords(latest.escalation.kind),
                          reference: short(latest.escalation.caseId),
                        },
                      )
                    : t("Escalated as {kind} to Finance case {reference}.", {
                        kind: enumWords(latest.escalation.kind),
                        reference: short(latest.escalation.caseId),
                      })}
                </p>
              )}
            </article>
          )}
          <h2>{t("Restrictions")}</h2>
          {view.restrictions.length === 0 ? (
            <p className="muted">{t("No restrictions.")}</p>
          ) : (
            <ul>
              {view.restrictions.map((r) => (
                <li key={r.id}>
                  {t("{actions} · case {reference} · {time}", {
                    actions: r.actions.map((c) => enumWords(c)).join(", "),
                    reference: short(r.caseId),
                    time: time(r.createdAt),
                  })}{" "}
                  ·{" "}
                  {r.active ? (
                    <Badge tone="attention">{t("active")}</Badge>
                  ) : (
                    <Badge tone="good">{t("lifted")}</Badge>
                  )}
                  {r.lifts.map((l) => (
                    <span key={l.id}>
                      {" "}
                      ·{" "}
                      {t("lift proposed by {person}", { person: l.proposedBy })}
                      {l.outcome ? (
                        ", " +
                        t("{outcome} by {person}", {
                          outcome: enumWords(l.outcome),
                          person: l.decidedBy ?? "",
                        })
                      ) : (
                        <>
                          {" "}
                          <button
                            onClick={() =>
                              void act(
                                () =>
                                  client
                                    .POST(
                                      "/api/v1/staff/liquidity/lifts/{id}/decision",
                                      { ...id(l.id), body: { approve: true } },
                                    )
                                    .then(value),
                                t("Restriction lifted."),
                              )
                            }
                          >
                            {t("Approve lift {reference}", {
                              reference: short(l.id),
                            })}
                          </button>{" "}
                          <button
                            className="secondary"
                            onClick={() =>
                              void act(
                                () =>
                                  client
                                    .POST(
                                      "/api/v1/staff/liquidity/lifts/{id}/decision",
                                      { ...id(l.id), body: { approve: false } },
                                    )
                                    .then(value),
                                t("Lift rejected."),
                              )
                            }
                          >
                            {t("Reject lift {reference}", {
                              reference: short(l.id),
                            })}
                          </button>
                        </>
                      )}
                    </span>
                  ))}
                  {r.active && !r.lifts.some((l) => !l.outcome) && (
                    <>
                      {" "}
                      <button
                        className="secondary"
                        onClick={() =>
                          void act(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/liquidity/restrictions/{id}/lifts",
                                  id(r.id),
                                )
                                .then(value),
                            t(
                              "Lift proposed. A different approver must decide on a current within-limits forecast.",
                            ),
                          )
                        }
                      >
                        {t("Propose lift")}
                      </button>
                    </>
                  )}
                </li>
              ))}
            </ul>
          )}
          <h2>{t("Automated actions")}</h2>
          {view.actions.length === 0 ? (
            <p className="muted">{t("No automated actions proposed.")}</p>
          ) : (
            <ul>
              {view.actions.map((a) => (
                <li key={a.id} data-testid={`action-${a.state.toLowerCase()}`}>
                  {t("Settlement prefunding {amount} · {state}", {
                    amount: tst(a.amountMinor),
                    state: enumWords(a.state),
                  })}
                  {a.confirmedBy
                    ? " · " +
                      t("confirmed by {person}", { person: a.confirmedBy })
                    : ""}
                  {a.decidedBy
                    ? " · " + t("decided by {person}", { person: a.decidedBy })
                    : ""}
                  {a.batchId
                    ? " · " +
                      t("Core batch {reference}", {
                        reference: short(a.batchId),
                      })
                    : ""}{" "}
                  {a.state === "PROPOSED" && (
                    <button
                      onClick={() =>
                        void act(
                          () =>
                            client
                              .POST(
                                "/api/v1/staff/liquidity/actions/{id}/confirmation",
                                id(a.id),
                              )
                              .then(value),
                          t(
                            "Action confirmed. A different approver must decide.",
                          ),
                        )
                      }
                    >
                      {t("Confirm action {reference}", {
                        reference: short(a.id),
                      })}
                    </button>
                  )}
                  {a.state === "CONFIRMED" && (
                    <>
                      <button
                        onClick={() =>
                          void act(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/liquidity/actions/{id}/decision",
                                  { ...id(a.id), body: { approve: true } },
                                )
                                .then(value),
                            t("Action approved and booked by Core."),
                          )
                        }
                      >
                        {t("Approve action {reference}", {
                          reference: short(a.id),
                        })}
                      </button>{" "}
                      <button
                        className="secondary"
                        onClick={() =>
                          void act(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/liquidity/actions/{id}/decision",
                                  { ...id(a.id), body: { approve: false } },
                                )
                                .then(value),
                            t("Action rejected."),
                          )
                        }
                      >
                        {t("Reject action {reference}", {
                          reference: short(a.id),
                        })}
                      </button>
                    </>
                  )}
                  {a.state === "APPROVED" && (
                    <button
                      onClick={() =>
                        void act(
                          () =>
                            client
                              .POST(
                                "/api/v1/staff/liquidity/actions/{id}/execution",
                                id(a.id),
                              )
                              .then(value),
                          t("Booking completed."),
                        )
                      }
                    >
                      {t("Retry booking {reference}", {
                        reference: short(a.id),
                      })}
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
          <h2>{t("Policy versions")}</h2>
          <ul className="card-list">
            {view.policies.map((p) => (
              <li className="card" key={p.version}>
                <strong>v{p.version}</strong> ·{" "}
                {t(
                  "buffer {buffer} · per action up to {perAction} · daily up to {daily} · {schedule}",
                  {
                    buffer: tst(p.document.limits.minBufferMinor),
                    perAction: tst(p.document.limits.maxActionMinor),
                    daily: tst(p.document.limits.maxDailyActionMinor),
                    schedule: p.document.automation.scheduleMinutes
                      ? t("scheduled every {minutes} min", {
                          minutes: p.document.automation.scheduleMinutes,
                        })
                      : t("on request only"),
                  },
                )}{" "}
                {p.version === view.activeVersion && (
                  <Badge tone="good">{t("active")}</Badge>
                )}
                {p.proposedBy && (
                  <span>
                    {" "}
                    · {t("proposed by {person}", { person: p.proposedBy })}
                    {p.outcome ? (
                      ", " +
                      t("{outcome} by {person}", {
                        outcome: enumWords(p.outcome),
                        person: p.decidedBy ?? "",
                      })
                    ) : (
                      <>
                        {" "}
                        <button
                          onClick={() =>
                            void act(
                              () =>
                                client
                                  .POST(
                                    "/api/v1/staff/liquidity/policies/{version}/decision",
                                    {
                                      params: { path: { version: p.version } },
                                      body: { approve: true },
                                    },
                                  )
                                  .then(value),
                              t("Policy v{version} applied.", {
                                version: p.version,
                              }),
                            )
                          }
                        >
                          {t("Approve policy v{version}", {
                            version: p.version,
                          })}
                        </button>{" "}
                        <button
                          className="secondary"
                          onClick={() =>
                            void act(
                              () =>
                                client
                                  .POST(
                                    "/api/v1/staff/liquidity/policies/{version}/decision",
                                    {
                                      params: { path: { version: p.version } },
                                      body: { approve: false },
                                    },
                                  )
                                  .then(value),
                              t("Policy v{version} rejected.", {
                                version: p.version,
                              }),
                            )
                          }
                        >
                          {t("Reject policy v{version}", {
                            version: p.version,
                          })}
                        </button>
                      </>
                    )}
                  </span>
                )}
              </li>
            ))}
          </ul>
          {active && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                const minor = Math.round(Number(buffer) * 100);
                if (!Number.isFinite(minor) || minor < 0) {
                  setError(t("Enter a buffer in TST."));
                  return;
                }
                const document = structuredClone(active.document);
                document.limits.minBufferMinor = String(minor);
                if (Number(document.automation.targetBufferMinor) < minor)
                  document.automation.targetBufferMinor = String(minor);
                void act(
                  () =>
                    client
                      .POST("/api/v1/staff/liquidity/policies", {
                        body: { document },
                      })
                      .then(value),
                  t(
                    "Policy version proposed. A different approver must apply it.",
                  ),
                );
              }}
            >
              <label>
                {t("New minimum buffer (TST)")}
                <input
                  inputMode="decimal"
                  value={buffer}
                  onChange={(e) => setBuffer(e.target.value)}
                />
              </label>
              <button className="secondary">
                {t("Propose policy version")}
              </button>
            </form>
          )}
          <h2>{t("Recent forecasts")}</h2>
          <div className="table-scroll">
            <table>
              <thead>
                <tr>
                  <th>{t("Recorded")}</th>
                  <th>{t("Outcome")}</th>
                  <th>{t("Status")}</th>
                  <th>{t("Projected low")}</th>
                  <th>{t("Reproduction")}</th>
                </tr>
              </thead>
              <tbody>
                {view.forecasts.map((f) => (
                  <tr key={f.id}>
                    <td>{time(f.createdAt)}</td>
                    <td>{enumWords(f.outcome)}</td>
                    <td>{enumWords(f.status)}</td>
                    <td>{tst(f.output.projectedLowMinor)}</td>
                    <td>
                      {f.reproductions.length > 0 &&
                        (f.reproductions[f.reproductions.length - 1].matched
                          ? "matched · "
                          : "mismatch · ")}
                      <button
                        className="secondary"
                        onClick={() =>
                          void act(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/liquidity/forecasts/{id}/reproduction",
                                  id(f.id),
                                )
                                .then(value),
                            t("Reproduction recorded."),
                          )
                        }
                      >
                        {t("Reproduce {reference}", { reference: short(f.id) })}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <h2>{t("Forecasts against actual outflow")}</h2>
          {view.outcomes.length === 0 ? (
            <p className="muted">
              {t("No completed business days since the first forecast yet.")}
            </p>
          ) : (
            <ul>
              {view.outcomes.map((o) => (
                <li key={o.forecastId}>
                  {t("{date}: expected {expected}, actual {actual} · {band}", {
                    date: o.businessDate,
                    expected: tst(o.expectedOutflowMinor),
                    actual: tst(o.actualOutflowMinor),
                    band: o.withinBand ? t("within band") : t("outside band"),
                  })}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}
