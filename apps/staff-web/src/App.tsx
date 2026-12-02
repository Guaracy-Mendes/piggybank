import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Busy,
  Icon,
  message,
  short,
  useHydrated,
  useSession,
  value,
  type Schema,
} from "@piggybank/web-core";
import { RailsView } from "./Rails";
import { PaymentsView } from "./Payments";
import { CasesView } from "./Cases";
import { ConfigurationView } from "./Configuration";
import { RolesView } from "./Roles";
import { FinanceView } from "./Finance";
import { FinanceAudit } from "./FinanceAudit";
import { FinancePeriodic } from "./FinancePeriodic";
import { FinancePolicies } from "./FinancePolicies";
import { FinanceCorrections } from "./FinanceCorrections";
import { RecordsView } from "./Records";
import { OperationsView } from "./Operations";
import { SecurityView } from "./Security";
import { PartnersView } from "./Partners";
import { AssistedView } from "./Assisted";
import { AnalyticsView } from "./Analytics";
import { AtmView } from "./Atm";
import { AudiencesView } from "./Audiences";
import { BatchView } from "./Batch";
import { LiquidityView } from "./Liquidity";
import { OutcomesView } from "./Outcomes";
import { RoutingView } from "./Routing";
export type Access = Schema["StaffAccess"];
export function Root() {
  const { identity, loading, problem, refresh } = useSession();
  const hydrated = useHydrated();
  if (loading)
    return (
      <main className="center">
        <Busy label="Opening workforce session…" />
      </main>
    );
  if (problem)
    return (
      <main className="center">
        <Alert>{problem}</Alert>
        <button onClick={() => void refresh()}>Retry session</button>
      </main>
    );
  // Server-rendered pages (P4) show the route-independent signed-in shell until hydration completes.
  if (identity && !hydrated)
    return (
      <main className="center" data-testid="signed-in-shell">
        <Busy label="Opening your workbench…" />
      </main>
    );
  if (!identity)
    return (
      <main className="staff-welcome">
        <div className="wordmark">
          p<span>piggybank</span>
          <small>OPERATIONS</small>
        </div>
        <Badge>Workforce access</Badge>
        <h1>
          Clear decisions.
          <br />
          Accountable actions.
        </h1>
        <p>
          Review the evidence, preserve the context and keep every decision
          traceable.
        </p>
        <a className="sign-in" href="/auth/workforce/login">
          Sign in to operations <Icon name="arrow" />
        </a>
        <footer>Synthetic local environment · TST has no monetary value</footer>
      </main>
    );
  return <Workbench key={identity.actor.issuer + identity.actor.subject} />;
}
function Workbench() {
  const { client, logout } = useSession();
  const [access, setAccess] = useState<Access>();
  const [route, setRoute] = useState(location.hash.slice(1) || "/cases");
  const [error, setError] = useState("");
  const refresh = useCallback(async () => {
    try {
      setAccess(await client.GET("/api/v1/staff/me").then(value));
      setError("");
    } catch (e) {
      setError(message(e));
    }
  }, [client]);
  useEffect(() => {
    void refresh();
    const change = () => {
      setRoute(location.hash.slice(1) || "/cases");
      document
        .querySelector<HTMLElement>("main")
        ?.focus({ preventScroll: true });
    };
    window.addEventListener("hashchange", change);
    return () => window.removeEventListener("hashchange", change);
  }, [refresh]);
  const can = (prefix: string) =>
    access?.capabilities.some((c) => c.startsWith(prefix));
  return (
    <div className="workbench">
      <a
        className="skip-link"
        href="#main"
        onClick={(e) => {
          e.preventDefault();
          document.getElementById("main")?.focus();
        }}
      >
        Skip to main content
      </a>
      <aside className="staff-sidebar">
        <a className="wordmark" href="#/cases">
          p
          <span>
            piggybank<small>OPERATIONS</small>
          </span>
        </a>
        <p className="eyebrow">WORKSPACE</p>
        <nav aria-label="Operations navigation">
          {[
            ["/cases", "Review queues", "applications", can("case.")],
            [
              "/configuration",
              "Products & pricing",
              "accounts",
              can("product."),
            ],
            ["/roles", "Access register", "shield", can("roles.")],
            ["/rails", "Rail controls", "accounts", can("rail.")],
            [
              "/finance/periodic",
              "Periodic finance",
              "accounts",
              can("finance.inquire"),
            ],
            ["/finance", "Finance & GL", "accounts", can("finance.inquire")],
            [
              "/finance/audit",
              "Audit delivery",
              "shield",
              can("finance.inquire"),
            ],
            [
              "/finance/corrections",
              "Financial corrections",
              "accounts",
              can("finance.inquire"),
            ],
            [
              "/finance/policies",
              "Periodic policies",
              "accounts",
              can("finance.inquire"),
            ],
            [
              "/payments",
              "Payment inquiry",
              "accounts",
              can("payment.inquire"),
            ],
            ["/records", "Records & retention", "shield", can("records.")],
            [
              "/operations",
              "Operations monitor",
              "shield",
              can("operations.view"),
            ],
            ["/assisted", "Assisted service", "support", true],
            ["/atm", "ATM channel", "accounts", can("payment.inquire")],
            ["/batch", "Batch rail", "accounts", can("payment.inquire")],
            [
              "/routing",
              "Payment routing",
              "accounts",
              can("rail.manage") ||
                can("rail.approve") ||
                can("payment.inquire"),
            ],
            [
              "/liquidity",
              "Liquidity forecast",
              "accounts",
              can("finance.inquire"),
            ],
            [
              "/outcomes",
              "Outcome KPIs",
              "shield",
              can("data.steward") || can("finance.inquire"),
            ],
            [
              "/analytics",
              "Governed warehouse",
              "shield",
              can("data.steward") || can("finance.inquire"),
            ],
            [
              "/audiences",
              "Audiences & journeys",
              "support",
              can("data.steward"),
            ],
            ["/partners", "Partners & consent", "shield", true],
          ]
            .filter((n) => n[3])
            .map(([url, label, icon]) => (
              <a
                key={String(url)}
                aria-current={
                  route.startsWith(String(url)) &&
                  !(
                    url === "/finance" &&
                    (route.startsWith("/finance/periodic") ||
                      route.startsWith("/finance/policies") ||
                      route.startsWith("/finance/corrections") ||
                      route.startsWith("/finance/audit"))
                  )
                    ? "page"
                    : undefined
                }
                href={"#" + url}
              >
                <Icon name={icon as "accounts"} />
                {label}
              </a>
            ))}
        </nav>
        <div className="sidebar-note">
          <Icon name="shield" />
          <strong>Every action has a source.</strong>
          <p>
            Use current evidence and an independent approver for controlled
            decisions.
          </p>
        </div>
        <span className="synthetic">SYNTHETIC · LOCAL</span>
      </aside>
      <div className="staff-content">
        <header>
          <span>
            Operations <span aria-hidden="true">/</span>{" "}
            <strong>
              {route.startsWith("/configuration")
                ? "Products & pricing"
                : route === "/roles"
                  ? "Access register"
                  : route.startsWith("/rails")
                    ? "Rail controls"
                    : route.startsWith("/finance")
                      ? "Finance & GL"
                      : route.startsWith("/payments")
                        ? "Payment inquiry"
                        : route.startsWith("/records")
                          ? "Records & retention"
                          : route.startsWith("/operations")
                            ? "Operations monitor"
                            : route.startsWith("/security")
                              ? "Security"
                              : route.startsWith("/partners")
                                ? "Partners & consent"
                                : route.startsWith("/assisted")
                                  ? "Assisted service"
                                  : route.startsWith("/atm")
                                    ? "ATM channel"
                                    : route.startsWith("/batch")
                                      ? "Batch rail"
                                      : route.startsWith("/analytics")
                                        ? "Governed warehouse"
                                        : route.startsWith("/audiences")
                                          ? "Audiences & journeys"
                                          : route.startsWith("/routing")
                                            ? "Payment routing"
                                            : route.startsWith("/liquidity")
                                              ? "Liquidity forecast"
                                              : route.startsWith("/outcomes")
                                                ? "Outcome KPIs"
                                                : "Review queues"}
            </strong>
          </span>
          <div>
            <Badge>Workforce</Badge>
            <button
              className="secondary"
              onClick={() => void logout().catch((e) => setError(message(e)))}
            >
              Sign out
            </button>
          </div>
        </header>
        <main id="main" tabIndex={-1}>
          {error && <Alert>{error}</Alert>}
          {!access ? (
            <Busy />
          ) : (
            <>
              {route.startsWith("/outcomes") ? (
                <OutcomesView />
              ) : route.startsWith("/liquidity") ? (
                <LiquidityView />
              ) : route.startsWith("/routing") ? (
                <RoutingView />
              ) : route.startsWith("/audiences") ? (
                <AudiencesView />
              ) : route.startsWith("/analytics") ? (
                <AnalyticsView />
              ) : route.startsWith("/batch") ? (
                <BatchView />
              ) : route.startsWith("/atm") ? (
                <AtmView />
              ) : route.startsWith("/assisted") ? (
                <AssistedView />
              ) : route.startsWith("/partners") ? (
                <PartnersView />
              ) : route.startsWith("/security") ? (
                <SecurityView />
              ) : route.startsWith("/operations") ? (
                <OperationsView access={access} />
              ) : route.startsWith("/records") ? (
                <RecordsView
                  key={route}
                  access={access}
                  accountId={
                    /^\/records\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[2]
                      : undefined
                  }
                />
              ) : route.startsWith("/configuration") ? (
                <ConfigurationView access={access} />
              ) : route === "/rails" ? (
                <RailsView access={access} />
              ) : route.startsWith("/finance/audit") ? (
                <FinanceAudit
                  selected={
                    /^\/finance\/audit\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[3]
                      : undefined
                  }
                />
              ) : route.startsWith("/finance/corrections") ? (
                <FinanceCorrections
                  access={access}
                  selected={
                    /^\/finance\/corrections\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[3]
                      : undefined
                  }
                />
              ) : route.startsWith("/finance/periodic") ? (
                <FinancePeriodic
                  key={route}
                  access={access}
                  kind={route.split("/")[3]}
                  selected={route.split("/")[4]}
                />
              ) : route.startsWith("/finance/policies") ? (
                <FinancePolicies
                  access={access}
                  selected={
                    /^\/finance\/policies\/[a-f0-9-]{36}(?:\/bases\/[a-f0-9-]{36})?$/.test(
                      route,
                    )
                      ? route.split("/")[3]
                      : undefined
                  }
                  basisId={
                    /^\/finance\/policies\/[a-f0-9-]{36}\/bases\/[a-f0-9-]{36}$/.test(
                      route,
                    )
                      ? route.split("/")[5]
                      : undefined
                  }
                />
              ) : route.startsWith("/finance") ? (
                <FinanceView
                  access={access}
                  reportId={
                    /^\/finance\/reports\/[a-f0-9-]{36}(?:\/(?:reconciliations|credit-reconciliations|groups)\/[a-f0-9-]{36})?$/.test(
                      route,
                    )
                      ? route.split("/")[3]
                      : undefined
                  }
                  reconciliationId={
                    /^\/finance\/reports\/[a-f0-9-]{36}\/reconciliations\/[a-f0-9-]{36}$/.test(
                      route,
                    )
                      ? route.split("/")[5]
                      : undefined
                  }
                  creditReconciliationId={
                    /^\/finance\/reports\/[a-f0-9-]{36}\/credit-reconciliations\/[a-f0-9-]{36}$/.test(
                      route,
                    )
                      ? route.split("/")[5]
                      : undefined
                  }
                  groupId={
                    /^\/finance\/reports\/[a-f0-9-]{36}\/groups\/[a-f0-9-]{36}$/.test(
                      route,
                    )
                      ? route.split("/")[5]
                      : undefined
                  }
                  selected={
                    /^\/finance\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[2]
                      : undefined
                  }
                />
              ) : route.startsWith("/payments") ? (
                <PaymentsView
                  access={access}
                  selected={
                    /^\/payments\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[2]
                      : undefined
                  }
                />
              ) : route === "/roles" ? (
                <RolesView access={access} />
              ) : (
                <CasesView
                  access={access}
                  selected={
                    /^\/cases\/[a-f0-9-]{36}$/.test(route)
                      ? route.split("/")[2]
                      : undefined
                  }
                />
              )}
            </>
          )}
        </main>
        <footer>
          Current server authority applies to every action.
          <span>{access ? "Person " + short(access.personId) : ""}</span>
        </footer>
      </div>
    </div>
  );
}
