import { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  message,
  short,
  time,
  useSession,
  value,
  t,
  enumWords,
} from "@piggybank/web-core";

/* WP-39 routing across two simulated providers: versioned policies (maker proposes, a different approver decides),
   shadow comparison before activation, measured provider health and recorded route decisions. */
type Health = Record<
  string,
  {
    decisions: number;
    settled: number;
    nonExecuted: number;
    rejected: number;
    unknown: number;
    avgAckMs: number | null;
  }
>;
type Policy = {
  version: number;
  document: {
    strategy: string;
    providers: string[];
    fallbackReasons: string[];
    maxAttempts: number;
    promotionMinDecisions: number;
  };
};
type View = {
  head: {
    activeVersion: number;
    shadowVersion: number | null;
    revision: number;
  };
  policies: Policy[];
  changes: {
    id: string;
    version: number;
    mode: string;
    proposedBy: string;
    outcome: string | null;
    decidedBy: string | null;
    createdAt: string;
  }[];
  health: Health;
  shadow: {
    version: number;
    decisions: number;
    agreementRate: number | null;
    baseline: string;
  } | null;
  decisions: {
    paymentId: string;
    attempt: number;
    provider: string;
    policyVersion: number;
    rule: string;
    shadowProvider: string | null;
    decidedAt: string;
  }[];
};
const healthWeighted = {
  strategy: "HEALTH_WEIGHTED",
  providers: ["SYNTHETIC_RAIL", "SYNTHETIC_RAIL_B"],
  fallbackReasons: ["PROVIDER_CAPACITY_NOT_EXECUTED"],
  maxAttempts: 2,
  health: {
    windowMinutes: 60,
    minSamples: 3,
    maxUnknownRate: 0.2,
    maxNonexecutionRate: 0.5,
  },
  feesMinor: { SYNTHETIC_RAIL: 0, SYNTHETIC_RAIL_B: 0 },
  promotionMinDecisions: 3,
};

export function RoutingView() {
  const { client } = useSession();
  const [view, setView] = useState<View | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const load = () =>
    client
      .GET("/api/v1/staff/routing")
      .then(value)
      .then((v) => setView(v as unknown as View))
      .catch((e) => setError(message(e)));
  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client]);
  async function propose(
    body: { document?: object; version?: number; mode: string },
    label: string,
  ) {
    setError("");
    setNotice("");
    try {
      await client
        .POST("/api/v1/staff/routing/changes", {
          body: body as { mode: "ACTIVE" },
        })
        .then(value);
      setNotice(
        t("{change} proposed. A different approver must decide.", {
          change: label,
        }),
      );
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  async function decide(id: string, approve: boolean) {
    setError("");
    setNotice("");
    try {
      await client
        .POST("/api/v1/staff/routing/changes/{id}/decision", {
          params: { path: { id } },
          body: { approve },
        })
        .then(value);
      setNotice(approve ? t("Change applied.") : t("Change rejected."));
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <section aria-labelledby="routing-heading">
      <h1 id="routing-heading">{t("Payment routing")}</h1>
      <p className="muted">
        {t(
          "Two simulated providers for the same rail. A payment moves to another provider only after signed proof that the first did not execute it. Benefit against a real baseline needs production evidence (DEC-03/04/07/11).",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p className="notice" role="status">
          {notice}
        </p>
      )}
      {view && (
        <>
          <p>
            {t("Active policy v{version}", {
              version: view.head.activeVersion,
            })}
            {" · "}
            {view.head.shadowVersion
              ? t("shadow v{version}", { version: view.head.shadowVersion })
              : t("no shadow policy")}{" "}
            · {t("revision {revision}", { revision: view.head.revision })}
          </p>
          <h2>{t("Measured provider health (last hour)")}</h2>
          <div className="table-scroll">
            <table>
              <thead>
                <tr>
                  <th>{t("Provider")}</th>
                  <th>{t("Decisions")}</th>
                  <th>{t("Settled")}</th>
                  <th>{t("Not executed")}</th>
                  <th>{t("Unknown")}</th>
                  <th>{t("Average acknowledgement")}</th>
                </tr>
              </thead>
              <tbody>
                {Object.entries(view.health).map(([p, h]) => (
                  <tr key={p}>
                    <td>{p}</td>
                    <td>{h.decisions}</td>
                    <td>{h.settled}</td>
                    <td>{h.nonExecuted}</td>
                    <td>{h.unknown}</td>
                    <td>{h.avgAckMs === null ? "—" : `${h.avgAckMs} ms`}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {view.shadow && (
            <p>
              {view.shadow.agreementRate !== null
                ? t(
                    "Shadow v{version}: {decisions} decisions compared, {rate}% agree with the active choice.",
                    {
                      version: view.shadow.version,
                      decisions: view.shadow.decisions,
                      rate: Math.round(view.shadow.agreementRate * 100),
                    },
                  )
                : t("Shadow v{version}: {decisions} decisions compared.", {
                    version: view.shadow.version,
                    decisions: view.shadow.decisions,
                  })}{" "}
              {t("Baseline: local simulator only.")}
            </p>
          )}
          <h2>{t("Policy versions")}</h2>
          <ul className="card-list">
            {view.policies.map((p) => (
              <li className="card" key={p.version}>
                <strong>v{p.version}</strong> ·{" "}
                {t(
                  "{strategy} · {providers} · fallback on {reasons} · up to {attempts} attempts",
                  {
                    strategy: enumWords(p.document.strategy),
                    providers: p.document.providers.join(t(" then ")),
                    reasons: p.document.fallbackReasons.length
                      ? p.document.fallbackReasons
                          .map((c) => enumWords(c))
                          .join(", ")
                      : t("nothing"),
                    attempts: p.document.maxAttempts,
                  },
                )}{" "}
                {p.version === view.head.activeVersion && (
                  <Badge tone="good">{t("active")}</Badge>
                )}
                {p.version === view.head.shadowVersion && (
                  <Badge tone="attention">{t("shadow")}</Badge>
                )}
                <div className="actions">
                  {p.version !== view.head.activeVersion && (
                    <>
                      <button
                        className="secondary"
                        onClick={() =>
                          void propose(
                            { version: p.version, mode: "SHADOW" },
                            t("Shadow evaluation of v{version}", {
                              version: p.version,
                            }),
                          )
                        }
                      >
                        {t("Shadow v{version}", { version: p.version })}
                      </button>
                      <button
                        className="secondary"
                        onClick={() =>
                          void propose(
                            { version: p.version, mode: "ACTIVE" },
                            t("Activation of v{version}", {
                              version: p.version,
                            }),
                          )
                        }
                      >
                        {t("Activate v{version}", { version: p.version })}
                      </button>
                    </>
                  )}
                </div>
              </li>
            ))}
          </ul>
          <button
            onClick={() =>
              void propose(
                { document: healthWeighted, mode: "SHADOW" },
                "A health-weighted policy in shadow mode",
              )
            }
          >
            {t("Propose health-weighted policy (shadow)")}
          </button>
          <h2>{t("Changes")}</h2>
          {view.changes.length === 0 ? (
            <p className="muted">{t("No changes yet.")}</p>
          ) : (
            <ul>
              {view.changes.map((c) => (
                <li key={c.id}>
                  {t("v{version} → {mode} · proposed by {person} · {time}", {
                    version: c.version,
                    mode: enumWords(c.mode),
                    person: c.proposedBy,
                    time: time(c.createdAt),
                  })}{" "}
                  ·{" "}
                  {c.outcome ? (
                    t("{outcome} by {person}", {
                      outcome: enumWords(c.outcome),
                      person: c.decidedBy ?? "",
                    })
                  ) : (
                    <>
                      <button onClick={() => void decide(c.id, true)}>
                        {t("Approve change {reference}", {
                          reference: short(c.id),
                        })}
                      </button>{" "}
                      <button
                        className="secondary"
                        onClick={() => void decide(c.id, false)}
                      >
                        {t("Reject change {reference}", {
                          reference: short(c.id),
                        })}
                      </button>
                    </>
                  )}
                </li>
              ))}
            </ul>
          )}
          <h2>{t("Recent route decisions")}</h2>
          {view.decisions.length === 0 ? (
            <p className="muted">{t("No payments routed yet.")}</p>
          ) : (
            <ul>
              {view.decisions.map((d) => (
                <li key={`${d.paymentId}-${d.attempt}`}>
                  {t(
                    "{payment} attempt {attempt} → {provider} (v{version}, {rule})",
                    {
                      payment: short(d.paymentId),
                      attempt: d.attempt,
                      provider: d.provider,
                      version: d.policyVersion,
                      rule: enumWords(d.rule),
                    },
                  )}
                  {d.shadowProvider
                    ? " · " +
                      t("shadow chose {provider}", {
                        provider: d.shadowProvider,
                      })
                    : ""}{" "}
                  · {time(d.decidedAt)}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}
