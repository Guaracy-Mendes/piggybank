import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  Badge,
  message,
  short,
  time,
  useSession,
  value,
  type Schema,
  t,
} from "@piggybank/web-core";
import type { Access } from "./App";
function tomorrowLocal() {
  const date = new Date(Date.now() + 86400000);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000)
    .toISOString()
    .slice(0, 16);
}
export function RolesView({ access }: { access: Access }) {
  const { client } = useSession();
  const [register, setRegister] = useState<Schema["RoleRegister"]>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [pending, setPending] = useState(false);
  const maker = access.capabilities.includes("roles.manage");
  const checker = access.capabilities.includes("roles.approve");
  const load = useCallback(async () => {
    try {
      setRegister(await client.GET("/api/v1/staff/roles").then(value));
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void load();
  }, [load]);
  async function act(work: () => Promise<unknown>, note: string) {
    setPending(true);
    try {
      await work();
      setNotice(note);
      await load();
    } catch (e) {
      setError(message(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <div className="page-title">
        <div>
          <p className="eyebrow">{t("EXPLICIT AUTHORITY")}</p>
          <h1>{t("Access with a clear purpose.")}</h1>
          <p>
            {t(
              "Review scoped grants, record changes and retain independent approval.",
            )}
          </p>
        </div>
        <button className="secondary" onClick={() => void load()}>
          {t("Refresh access register")}
        </button>
      </div>
      {error && <Alert>{error}</Alert>}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      {maker && (
        <section className="panel">
          <h2>{t("Propose an entitlement")}</h2>
          <form
            className="configuration-form"
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              void act(
                () =>
                  client
                    .POST("/api/v1/staff/roles", {
                      body: {
                        targetPerson: String(f.get("target")),
                        role: String(f.get("role")),
                        scope: String(f.get("scope")) || null,
                        validUntil: new Date(
                          String(f.get("until")),
                        ).toISOString(),
                      },
                    })
                    .then(value),
                t("Role proposal saved for an independent person."),
              );
            }}
          >
            <label>
              {t("Canonical person ID")}
              <input name="target" required pattern="[a-fA-F0-9-]{36}" />
            </label>
            <label>
              {t("Role")}
              <select name="role">
                {[
                  "account_support",
                  "payment_operator",
                  "payment_inquiry",
                  "payment_approver",
                  "case_reviewer",
                  "case_approver",
                  "security_admin",
                  "security_approver",
                  "operations_replay",
                  "product_admin",
                  "product_approver",
                  "finance_adjuster",
                  "finance_approver",
                  "data_steward",
                  "data_approver",
                ].map((r) => (
                  <option key={r}>{r}</option>
                ))}
              </select>
            </label>
            <label>
              {t("Resource scope · optional")}
              <input name="scope" pattern="[a-fA-F0-9-]{36}" />
            </label>
            <label>
              {t("Valid until")}
              <input
                name="until"
                type="datetime-local"
                required
                defaultValue={tomorrowLocal()}
              />
            </label>
            <div className="wide">
              <p>
                {t(
                  "Use an existing canonical identity. Relationships and queue membership remain separate requirements.",
                )}
              </p>
              <button disabled={pending}>{t("Propose role grant")}</button>
            </div>
          </form>
        </section>
      )}
      <section className="panel">
        <h2>{t("Pending and historical proposals")}</h2>
        {register?.proposals.length === 0 && (
          <p>{t("No entitlement proposals have been recorded.")}</p>
        )}
        {register?.proposals.map((p) => (
          <article className="register-row" key={p.id}>
            <div>
              <strong>{p.role}</strong>
              <p>
                {t("Target {target} · Scope {scope} · Maker {maker}", {
                  target: short(p.targetPerson),
                  scope: p.scope ? short(p.scope) : t("Global"),
                  maker: short(p.makerPerson),
                })}
              </p>
              <small>
                {t("{state} · Until {time}", {
                  state: p.state,
                  time: time(p.validUntil),
                })}
              </small>
            </div>
            {checker &&
              p.state === "PENDING" &&
              p.makerPerson !== access.personId && (
                <button
                  disabled={pending}
                  onClick={() =>
                    void act(
                      () =>
                        client
                          .POST("/api/v1/staff/roles/{id}/approval", {
                            params: { path: { id: p.id } },
                          })
                          .then(value),
                      t("Independent role approval recorded."),
                    )
                  }
                >
                  {t("Approve role grant")}
                </button>
              )}
          </article>
        ))}
      </section>
      <section className="panel">
        <h2>{t("Grant register")}</h2>
        <p>
          {t(
            "Showing the most recent 100 grants. Current validity and revocation apply on every server check.",
          )}
        </p>
        {register?.grants.map((g) => (
          <article className="register-row" key={g.id}>
            <div>
              <strong>{g.role}</strong>
              <p>
                {t("Person {person} · {scope}", {
                  person: short(g.personId),
                  scope: g.scope
                    ? t("Scope {reference}", { reference: short(g.scope) })
                    : t("Global scope"),
                })}
              </p>
              <small>{t("Until {time}", { time: time(g.validUntil) })}</small>
            </div>
            {g.revokedAt ? (
              <Badge>{t("Revoked")}</Badge>
            ) : (
              <>
                <Badge tone="good">
                  {new Date(g.validUntil) > new Date()
                    ? t("Current")
                    : t("Expired")}
                </Badge>
                {maker && (
                  <button
                    className="secondary"
                    disabled={pending}
                    onClick={() =>
                      void act(
                        () =>
                          client
                            .POST("/api/v1/staff/roles/{id}/revocation", {
                              params: { path: { id: g.id } },
                            })
                            .then(value),
                        t(
                          "Grant revoked. Current server checks apply immediately.",
                        ),
                      )
                    }
                  >
                    {t("Revoke grant")}
                  </button>
                )}
              </>
            )}
          </article>
        ))}
      </section>
    </>
  );
}
