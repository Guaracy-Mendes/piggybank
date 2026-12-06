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

/* WP-38 audiences and the local journey-partner simulator role: consent-checked builds, pseudonymous exports and
   outcome reports with explicit denominators and late-data flags. */
type Report = {
  id: string;
  status: "COMPLETE" | "INCOMPLETE";
  denominators: {
    candidates: number;
    members: number;
    exported: number;
    withdrawnSinceBuild: number;
  };
  outcomes: {
    creditedAfterBuild: number;
    insightsCreated: number;
    insightsDismissed: number;
    partnerRecommendationsAccepted: number;
  };
  completeness: { code: string }[];
  createdAt: string;
};
type Audience = {
  id: string;
  segment: string;
  segmentVersion: number;
  purpose: string;
  candidates: number;
  members: number;
  excluded: { noMarketingConsent?: number; restricted?: number };
  builtAt: string;
  exports: {
    id: string;
    partner: string;
    exported: number;
    withdrawnExcluded: number;
    deliveries: { delivered: number; withheld: number }[];
  }[];
  reports: Report[];
};
type View = {
  segments: {
    code: string;
    version: number;
    purpose: string;
    definition: string;
  }[];
  partners: { code: string; status: string; description: string }[];
  audiences: Audience[];
  partnerMessages: {
    messageId: string;
    result: string;
    reason: string | null;
    receivedAt: string;
  }[];
};

export function AudiencesView() {
  const { client } = useSession();
  const [view, setView] = useState<View | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const load = () =>
    client
      .GET("/api/v1/staff/audiences")
      .then(value)
      .then((v) => setView(v as unknown as View))
      .catch((e) => setError(message(e)));
  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client]);
  async function act(
    run: () => Promise<{ data?: unknown; response: Response }>,
    done: (v: Record<string, unknown>) => string,
  ) {
    setError("");
    setNotice("");
    try {
      const r = await run();
      if (r.response.status === 403) {
        setNotice(
          t(
            "Request denied and recorded. Check the purpose and the partner's permitted purposes.",
          ),
        );
      } else {
        setNotice(done((await value(r)) as Record<string, unknown>));
      }
      void load();
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <section aria-labelledby="audiences-heading">
      <h1 id="audiences-heading">{t("Audiences & journeys")}</h1>
      <p className="muted">
        {t(
          "Consent is checked for every member at build, export and delivery. Partners get pseudonymous tokens and can only send advice. One local partner simulator; real partners need selection (DEC-05/06/09).",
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
          <h2>{t("Segments")}</h2>
          <ul className="card-list">
            {view.segments.map((s) => (
              <li className="card" key={`${s.code}-${s.version}`}>
                <strong>
                  {s.code} v{s.version}
                </strong>{" "}
                <Badge
                  tone={s.purpose === "MARKETING" ? "attention" : "neutral"}
                >
                  {enumWords(s.purpose)}
                </Badge>
                <p>{s.definition}</p>
                <button
                  onClick={() =>
                    void act(
                      () =>
                        client.POST("/api/v1/staff/audiences", {
                          body: { segment: s.code, version: s.version },
                        }),
                      (v) =>
                        t(
                          "Audience built: {members} of {candidates} candidates are members.",
                          {
                            members: String(v.members),
                            candidates: String(v.candidates),
                          },
                        ),
                    )
                  }
                >
                  {t("Build {code} audience", { code: s.code })}
                </button>
              </li>
            ))}
          </ul>
          <h2>{t("Audiences")}</h2>
          {view.audiences.length === 0 ? (
            <p className="muted">{t("No audiences yet.")}</p>
          ) : (
            <ul className="card-list">
              {view.audiences.map((a) => (
                <li className="card" key={a.id}>
                  <strong>
                    {a.segment} v{a.segmentVersion} · {short(a.id)}
                  </strong>{" "}
                  ·{" "}
                  {t("{purpose} · built {time}", {
                    purpose: enumWords(a.purpose),
                    time: time(a.builtAt),
                  })}
                  <p>
                    {t(
                      "{members} members of {candidates} candidates · {noConsent} without marketing consent · {restricted} restricted",
                      {
                        members: a.members,
                        candidates: a.candidates,
                        noConsent: a.excluded.noMarketingConsent ?? 0,
                        restricted: a.excluded.restricted ?? 0,
                      },
                    )}
                  </p>
                  {a.exports.map((e) => (
                    <p key={e.id}>
                      {t(
                        "Export {reference} to {partner}: {exported} tokens, {withdrawn} withdrawn excluded",
                        {
                          reference: short(e.id),
                          partner: e.partner,
                          exported: e.exported,
                          withdrawn: e.withdrawnExcluded,
                        },
                      )}
                      {e.deliveries.length > 0 &&
                        " · " +
                          t("last delivery {sent} sent, {withheld} withheld", {
                            sent: e.deliveries[e.deliveries.length - 1]
                              .delivered,
                            withheld:
                              e.deliveries[e.deliveries.length - 1].withheld,
                          })}
                    </p>
                  ))}
                  {a.reports.slice(-1).map((r) => (
                    <div key={r.id}>
                      <p>
                        {t("Latest outcome report")}{" "}
                        <Badge
                          tone={r.status === "COMPLETE" ? "good" : "attention"}
                        >
                          {enumWords(r.status)}
                        </Badge>{" "}
                        ·{" "}
                        {t(
                          "{credited} of {members} members credited after build · {withdrawn} withdrew since · {accepted} partner suggestions accepted",
                          {
                            credited: r.outcomes.creditedAfterBuild,
                            members: r.denominators.members,
                            withdrawn: r.denominators.withdrawnSinceBuild,
                            accepted: r.outcomes.partnerRecommendationsAccepted,
                          },
                        )}
                      </p>
                      {r.completeness.length > 0 && (
                        <p>
                          {t("Flags:")}{" "}
                          {r.completeness
                            .map((f) => enumWords(f.code))
                            .join(", ")}
                        </p>
                      )}
                    </div>
                  ))}
                  <div className="actions">
                    {view.partners.map((p) => (
                      <button
                        key={p.code}
                        className="secondary"
                        onClick={() =>
                          void act(
                            () =>
                              client.POST(
                                "/api/v1/staff/audiences/{id}/exports",
                                {
                                  params: { path: { id: a.id } },
                                  body: { partner: p.code as "SIM_JOURNEY" },
                                },
                              ),
                            (v) =>
                              t(
                                "Exported {exported} pseudonymous tokens; {withdrawn} withdrawn members excluded.",
                                {
                                  exported: String(v.exported),
                                  withdrawn: String(v.withdrawnExcluded),
                                },
                              ),
                          )
                        }
                      >
                        {t("Export {reference} to {partner}", {
                          reference: short(a.id),
                          partner: p.code,
                        })}
                      </button>
                    ))}
                    <button
                      className="secondary"
                      onClick={() =>
                        void act(
                          () =>
                            client.POST(
                              "/api/v1/staff/audiences/{id}/outcome-reports",
                              { params: { path: { id: a.id } } },
                            ),
                          (v) =>
                            t("Outcome report recorded ({status}).", {
                              status: enumWords(String(v.status)),
                            }),
                        )
                      }
                    >
                      {t("Report outcomes for {reference}", {
                        reference: short(a.id),
                      })}
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}
          <h2>{t("Partner messages")}</h2>
          {view.partnerMessages.length === 0 ? (
            <p className="muted">{t("No partner messages yet.")}</p>
          ) : (
            <ul>
              {view.partnerMessages.map((m) => (
                <li key={m.messageId}>
                  {m.messageId} · {enumWords(m.result)}
                  {m.reason ? ` · ${enumWords(m.reason)}` : ""} ·{" "}
                  {time(m.receivedAt)}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}
