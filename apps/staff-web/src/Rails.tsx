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
import type { Access } from "./App";
export function RailsView({ access }: { access: Access }) {
  const { client } = useSession();
  const [data, setData] = useState<Schema["RailConfiguration"]>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const can = (s: string) => access.capabilities.includes(s);
  const load = useCallback(async () => {
    try {
      setData(await client.GET("/api/v1/staff/rails").then(value));
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  function run(action: () => Promise<unknown>, success: string) {
    setBusy(true);
    setError("");
    void action()
      .then(() => {
        setNotice(success);
        return load();
      })
      .catch((e) => setError(message(e)))
      .finally(() => setBusy(false));
  }
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("SUBMISSION AUTHORITY")}</p>
          <h1>{t("Control new rail submissions.")}</h1>
          <p>
            {t(
              "Pausing new instructions preserves inquiries and recovery for existing payments.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh rail controls")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      {data && (
        <>
          <section className="panel">
            <div className="panel-title">
              <h2>{t("Simulated external rail")}</h2>
              <Badge tone={data.snapshot.paused ? "attention" : "good"}>
                {data.snapshot.paused
                  ? t("New submissions paused")
                  : t("New submissions enabled")}
              </Badge>
            </div>
            <p>
              {t(
                "Synthetic TST only · UTC calendar, available every day. Revision {revision}.",
                { revision: data.snapshot.revision },
              )}
            </p>
            {data.snapshot.policy && (
              <dl className="facts">
                <div>
                  <dt>{t("Effective policy")}</dt>
                  <dd>
                    {t("Version {version} · {reference}", {
                      version: data.snapshot.policy.version,
                      reference: short(data.snapshot.policy.id),
                    })}
                  </dd>
                </div>
                <div>
                  <dt>{t("Per payment limit")}</dt>
                  <dd>{money(data.snapshot.policy.paymentLimit)}</dd>
                </div>
                <div>
                  <dt>{t("Validity")}</dt>
                  <dd>
                    {t("{from} to {until} (exclusive)", {
                      from: data.snapshot.policy.effectiveFrom,
                      until: data.snapshot.policy.effectiveUntil,
                    })}
                  </dd>
                </div>
              </dl>
            )}
            {can("rail.manage") &&
              (data.snapshot.paused ? (
                <button
                  disabled={busy}
                  onClick={() =>
                    run(
                      () =>
                        client
                          .POST("/api/v1/staff/rails/resume-proposal")
                          .then(value),
                      t(
                        "Resume proposal saved. An independent approver must approve before application.",
                      ),
                    )
                  }
                >
                  {t("Propose resume")}
                </button>
              ) : (
                <button
                  disabled={busy}
                  onClick={() =>
                    run(
                      () =>
                        client.POST("/api/v1/staff/rails/pause").then(value),
                      t("New submissions paused. Existing inquiries continue."),
                    )
                  }
                >
                  {t("Pause new submissions")}
                </button>
              ))}
          </section>
          {can("rail.manage") && (
            <section className="panel">
              <h2>{t("Propose a policy version")}</h2>
              <p>
                {t(
                  "A change requires independent approval and application. An emergency pause stays in effect when a policy is published.",
                )}
              </p>
              <form
                className="field-grid"
                onSubmit={(e) => {
                  e.preventDefault();
                  const f = new FormData(e.currentTarget);
                  const body: Schema["RailPolicy"] = {
                    id: crypto.randomUUID(),
                    rail: "SIMULATED",
                    version: Number(f.get("version")),
                    label: "SYNTHETIC",
                    enabled: f.get("enabled") === "on",
                    effectiveFrom: String(f.get("from")),
                    effectiveUntil: String(f.get("until")),
                    paymentLimit: {
                      minorUnits: String(f.get("limit")),
                      currency: { code: "TST", scale: 2 },
                    },
                    calendar: "SYNTHETIC_UTC_24X7",
                  };
                  run(
                    () =>
                      client.POST("/api/v1/staff/rails", { body }).then(value),
                    t("Policy proposal saved for independent approval."),
                  );
                }}
              >
                <label>
                  {t("Version")}
                  <input
                    name="version"
                    type="number"
                    min="1"
                    required
                    defaultValue={(data.snapshot.policy?.version ?? 0) + 1}
                  />
                </label>
                <label>
                  {t("Per payment limit · TST minor units")}
                  <input
                    name="limit"
                    inputMode="numeric"
                    pattern="[1-9][0-9]{0,18}"
                    required
                    defaultValue={
                      data.snapshot.policy?.paymentLimit.minorUnits ?? "1000000"
                    }
                  />
                </label>
                <label>
                  {t("Effective from · UTC")}
                  <input
                    name="from"
                    type="date"
                    required
                    defaultValue={new Date().toISOString().slice(0, 10)}
                  />
                </label>
                <label>
                  {t("Effective until · exclusive")}
                  <input
                    name="until"
                    type="date"
                    required
                    defaultValue="2030-01-01"
                  />
                </label>
                <label>
                  <input name="enabled" type="checkbox" defaultChecked />{" "}
                  {t("Enable this policy")}
                </label>
                <button disabled={busy}>{t("Propose rail policy")}</button>
              </form>
            </section>
          )}
          <section className="panel">
            <h2>{t("Changes awaiting action and application receipts")}</h2>
            {data.changes.map((c) => (
              <article className="case-row" key={c.proposalId}>
                <div>
                  <strong>
                    {c.kind === "RESUME"
                      ? t("Resume submissions")
                      : t("Publish policy")}{" "}
                    · {short(c.proposalId)}
                  </strong>
                  <Badge>
                    {c.actedAt
                      ? t("Applied")
                      : t("Awaiting approval or application")}
                  </Badge>
                </div>
                <p>
                  {t("Maker {maker} · {time}", {
                    maker: short(c.makerPerson),
                    time: time(c.createdAt),
                  })}
                </p>
                {c.kind === "POLICY" ? (
                  <p>
                    {t(
                      "Limit {limit} · Version {version} · {from} to {until}",
                      {
                        limit: money(c.details.paymentLimit as Schema["Money"]),
                        version: String(c.details.version),
                        from: String(c.details.effectiveFrom),
                        until: String(c.details.effectiveUntil),
                      },
                    )}{" "}
                    · {c.details.enabled ? t("Enabled") : t("Disabled")}
                  </p>
                ) : (
                  <p>
                    {t("Resume approval bound to revision {revision}.", {
                      revision: String(c.details.revision),
                    })}
                  </p>
                )}
                {!c.actedAt && (
                  <div className="actions">
                    {can("rail.approve") && (
                      <button
                        disabled={busy}
                        onClick={() =>
                          run(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/rails/changes/{id}/approval",
                                  { params: { path: { id: c.proposalId } } },
                                )
                                .then(value),
                            t("Independent approval recorded."),
                          )
                        }
                      >
                        {t("Approve rail change")}
                      </button>
                    )}
                    {can("rail.manage") && (
                      <button
                        disabled={busy}
                        onClick={() =>
                          run(
                            () =>
                              client
                                .POST(
                                  "/api/v1/staff/rails/changes/{id}/application",
                                  { params: { path: { id: c.proposalId } } },
                                )
                                .then(value),
                            t("Approved rail change applied."),
                          )
                        }
                      >
                        {t("Apply approved change")}
                      </button>
                    )}
                  </div>
                )}
              </article>
            ))}
          </section>
        </>
      )}
    </>
  );
}
