import { useState, useCallback, useEffect } from "react";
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
  t,
  msg,
  LanguageSwitcher,
} from "@piggybank/web-core";
import type { Application, Product, Account, Cases } from "./types";
import {
  navigate,
  useRoute,
  stableKey,
  doneKey,
  validRoute,
} from "./lib/navigation";
import { StateBadge, PageTitle } from "./lib/display";
import { Wordmark, Welcome, ProductCard } from "./components/Catalog";
import { ApplicationList, ApplicationView } from "./components/Applications";
import { BalanceCard, AccountsView } from "./components/Accounts";
import { ProfileView } from "./components/Profile";
import { PaymentsView } from "./components/Payments";
import { SupportView } from "./components/Support";
import { SharingView } from "./components/Sharing";
import { BatchTransfers } from "./components/BatchTransfers";
import { ConsumerProvider, useConsumer } from "./consumer/context";
import { Investments } from "./consumer/Investments";
import {
  Home,
  Savings,
  Spend,
  Wallet,
  Preferences,
  Notifications,
  MoneyRequests,
} from "./consumer/Personal";
import { UIIcon } from "./consumer/components";
import { DocumentsPage } from "./consumer/Documents";

export function Root() {
  const session = useSession();
  const hydrated = useHydrated();
  useEffect(() => {
    if (session.identity) {
      const saved = sessionStorage.getItem("pb:return");
      if (saved) {
        sessionStorage.removeItem("pb:return");
        if (
          (!window.location.hash || window.location.hash === "#/home") &&
          validRoute(saved)
        )
          navigate(saved);
      }
    }
  }, [session.identity]);
  if (session.loading)
    return (
      <div className="center">
        <Wordmark />
        <Busy label={t("Opening your secure session…")} />
      </div>
    );
  if (session.problem)
    return (
      <div className="center">
        <Wordmark />
        <Alert>{session.problem}</Alert>
        <button onClick={() => void session.refresh()}>{t("Try again")}</button>
      </div>
    );
  // Server-rendered pages (P4) show the route-independent signed-in shell until hydration completes; the routed
  // workspace (hash routes and data) mounts right after, so server markup and the first client render match.
  if (session.identity && !hydrated) return <SignedInShell />;
  return session.identity ? (
    <Bank
      key={session.identity.actor.issuer + session.identity.actor.subject}
    />
  ) : (
    <Welcome />
  );
}

export function SignedInShell() {
  return (
    <div className="center" data-testid="signed-in-shell">
      <Wordmark />
      <p>{t("Your secure session is open.")}</p>
      <Busy label={t("Loading your workspace…")} />
    </div>
  );
}

export function Bank() {
  return (
    <ConsumerProvider>
      <BankWorkspace />
    </ConsumerProvider>
  );
}
function BankWorkspace() {
  const { refresh: refreshConsumer } = useConsumer();
  const { client, logout } = useSession();
  const current = useRoute();
  const [products, setProducts] = useState<Product[]>([]);
  const [applications, setApplications] = useState<Application[]>([]);
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [cases, setCases] = useState<Cases>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [creating, setCreating] = useState(false);
  const [notice, setNotice] = useState("");
  useEffect(() => {
    setNotice("");
  }, [current]);
  const refresh = useCallback(async () => {
    try {
      const [p, a, b, c] = await Promise.all([
        client.GET("/api/v1/products").then(value),
        client.GET("/api/v1/applications").then(value),
        client.GET("/api/v1/accounts").then(value),
        client.GET("/api/v1/cases").then(value),
      ]);
      setProducts(p);
      setApplications(a);
      setAccounts(b);
      setCases(c.items);
      await refreshConsumer();
      setError("");
    } catch (e) {
      setError(message(e));
    } finally {
      setLoading(false);
    }
  }, [client, refreshConsumer]);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  const apply = async (product: Product) => {
    setCreating(true);
    setError("");
    const scope = `pb:create:${product.id}`;
    try {
      const app = await value(
        await client.POST("/api/v1/applications", {
          params: { header: { "Idempotency-Key": stableKey(scope) } },
          body: {
            productVersionId: product.id,
            marketing: false,
            attribution: null,
          },
        }),
      );
      doneKey(scope);
      navigate("/applications/" + app.id);
      await refresh();
    } catch (e) {
      setError(message(e));
    } finally {
      setCreating(false);
    }
  };
  const section = current.split("/")[1] || "home";
  const selected = current.split("/")[2];
  const open = applications.filter(
    (a) => !["ACTIVE", "DECLINED", "EXPIRED"].includes(a.state),
  );
  const name = applications
    .find((a) => a.profile)
    ?.profile?.fullName.split(" ")[0];
  const nav = [
    ["home", msg("Overview"), "home"],
    ["save", msg("Savings & vaults"), "accounts"],
    ["spend", msg("Spending & insights"), "applications"],
    ["invest", msg("Investments"), "arrow"],
    ["wallet", msg("Cards & wallet"), "accounts"],
    ["accounts", msg("Accounts"), "accounts"],
    ["payments", msg("Payments"), "arrow"],
    ["documents", msg("Statements & documents"), "applications"],
    ["applications", msg("Applications"), "applications"],
    ["profile", msg("Profile & security"), "profile"],
    ["sharing", msg("Connected apps & sharing"), "shield"],
    ["preferences", msg("Preferences & API"), "profile"],
    ["notifications", msg("Notifications"), "support"],
    ["support", msg("Help & support"), "support"],
  ] as const;
  return (
    <div className="shell">
      <a
        className="skip"
        href="#main"
        onClick={(e) => {
          e.preventDefault();
          document.getElementById("main")?.focus();
        }}
      >
        {t("Skip to main content")}
      </a>
      <aside className="sidebar" aria-label={t("Personal banking menu")}>
        <Wordmark />
        <div className="workspace-label">{t("PERSONAL SPACE")}</div>
        <nav aria-label={t("Main navigation")}>
          {nav.map(([id, label, icon]) => (
            <a
              key={id}
              className={`nav-item ${section === id ? "active" : ""}`}
              aria-current={section === id ? "page" : undefined}
              href={"#/" + id}
            >
              <Icon name={icon} />
              <span>{t(label)}</span>
              {id === "applications" && open.length > 0 ? (
                <span className="nav-count">{open.length}</span>
              ) : null}
            </a>
          ))}
        </nav>
        <div className="sidebar-bottom">
          <div className="sidebar-help">
            <span className="help-orbit">
              <Icon name="support" />
            </span>
            <strong>{t("A little help?")}</strong>
            <p>{t("Your saved requests are always here.")}</p>
            <a href="#/support">
              {t("Visit support")} <span aria-hidden="true">↗</span>
            </a>
          </div>
          <div className="sidebar-note">
            <span className="status-dot" /> {t("Synthetic demonstration")}
          </div>
        </div>
      </aside>
      <div className="main-wrap">
        <header className="topbar">
          <div className="breadcrumb">
            {t("Personal banking")} <span>/</span>{" "}
            <strong>
              {t(
                nav.find(
                  (n) =>
                    n[0] === (section === "connected" ? "sharing" : section),
                )?.[1] ?? msg("Overview"),
              )}
            </strong>
          </div>
          <div className="row">
            <a href="#/notifications" aria-label={t("Notifications")}>
              <UIIcon kind="bell" />
            </a>
            <LanguageSwitcher />
            <Badge>{t("Synthetic demo")}</Badge>
            <span className="avatar" aria-hidden="true">
              {name?.[0] ?? "P"}
            </span>
            <button
              className="quiet"
              aria-label={t("Sign out")}
              onClick={() => void logout().catch((e) => setError(message(e)))}
            >
              <Icon name="logout" />
            </button>
          </div>
        </header>
        <main id="main" tabIndex={-1} className="content">
          {error ? (
            <Alert>
              {error}{" "}
              <button className="quiet" onClick={() => void refresh()}>
                {t("Refresh")}
              </button>
            </Alert>
          ) : null}
          {notice ? (
            <div className="toast" role="status">
              {notice}
            </div>
          ) : null}
          {loading ? (
            <Busy />
          ) : section === "save" ? (
            <Savings key={current} route={current} />
          ) : section === "spend" ? (
            <Spend key={current} route={current} />
          ) : section === "invest" ? (
            <Investments key={current} route={current} />
          ) : section === "wallet" ? (
            <Wallet />
          ) : section === "preferences" ? (
            <Preferences />
          ) : section === "notifications" ? (
            <Notifications />
          ) : section === "documents" ? (
            <DocumentsPage />
          ) : section === "applications" && selected ? (
            <ApplicationView
              key={selected}
              id={selected}
              products={products}
              changed={refresh}
            />
          ) : section === "accounts" ? (
            <AccountsView
              key={selected ?? "all"}
              accounts={accounts}
              selected={selected}
              offerId={
                current.split("/")[3] === "offers"
                  ? current.split("/")[4]
                  : undefined
              }
              disclosureId={
                current.split("/")[3] === "periodic"
                  ? current.split("/")[4]
                  : undefined
              }
              refresh={refresh}
              notify={setNotice}
            />
          ) : section === "payments" ? (
            <>
              <PaymentsView accounts={accounts} selected={selected} />
              {selected ? null : <BatchTransfers accounts={accounts} />}
              <MoneyRequests />
            </>
          ) : section === "sharing" || section === "connected" ? (
            <SharingView
              accounts={accounts}
              consentId={section === "connected" ? selected : undefined}
            />
          ) : section === "profile" ? (
            <ProfileView hasAccount={accounts.length > 0} />
          ) : section === "support" ? (
            <SupportView cases={cases} changed={refresh} />
          ) : section === "applications" ? (
            <>
              <PageTitle
                eyebrow={t("Pick up where you left off")}
                title={t("Your applications")}
                description={t(
                  "Your progress is saved to your account, so you can continue across sessions.",
                )}
              />
              <ApplicationList applications={applications} />
              <section className="section-space">
                <h2>{t("Make room for something new")}</h2>
                <div className="product-grid">
                  {products.map((product) => (
                    <ProductCard
                      key={product.id}
                      product={product}
                      busy={creating}
                      onApply={() => void apply(product)}
                    />
                  ))}
                </div>
              </section>
            </>
          ) : accounts.length ? (
            <Home name={name} />
          ) : (
            <>
              <div className="page-heading spread">
                <div>
                  <span className="eyebrow">
                    {t("Your everyday, in one place")}
                  </span>
                  <h1>
                    {name
                      ? t("Hello, {name}.", { name })
                      : t("Welcome to your space.")}
                  </h1>
                  <p className="muted">
                    {t("A little clarity for the things that matter.")}
                  </p>
                </div>
                <button className="secondary" onClick={() => void refresh()}>
                  {t("Refresh overview")}
                </button>
              </div>
              <div className="overview-grid">
                <section>
                  {accounts.length ? (
                    <>
                      <BalanceCard
                        account={
                          accounts.find((a) => a.state === "ACTIVE") ??
                          accounts[0]
                        }
                      />
                      <div className="quick-actions">
                        <button
                          className="secondary"
                          onClick={() =>
                            navigate("/accounts/" + accounts[0].id)
                          }
                        >
                          <Icon name="accounts" /> {t("View account")}
                        </button>
                        <button
                          className="secondary"
                          onClick={() => navigate("/support")}
                        >
                          <Icon name="support" /> {t("Get help")}
                        </button>
                        <a
                          href="/auth/customer/security"
                          className="quick-link"
                        >
                          <Icon name="shield" /> {t("Security settings")}
                        </a>
                      </div>
                    </>
                  ) : (
                    <div className="intro-card">
                      <span className="eyebrow">{t("A fresh start")}</span>
                      <h2>
                        {t("Make a little room")}
                        <br />
                        {t("for your everyday.")}
                      </h2>
                      <p>
                        {t(
                          "Your first account begins with a saved application.",
                        )}
                      </p>
                      <button
                        onClick={() => products[0] && void apply(products[0])}
                        disabled={creating || !products.length}
                      >
                        {t("Open an account")} <Icon name="arrow" />
                      </button>
                      <span className="intro-decoration" aria-hidden="true">
                        p
                      </span>
                    </div>
                  )}
                  <div className="section-space">
                    <div className="section-title">
                      <h2>
                        {open.length
                          ? t("Continue your journey")
                          : t("Your accounts")}
                      </h2>
                      <a
                        className="text-link"
                        href={open.length ? "#/applications" : "#/accounts"}
                      >
                        {t("View all")} <span aria-hidden="true">↗</span>
                      </a>
                    </div>
                    {open.length ? (
                      <ApplicationList applications={open.slice(0, 3)} />
                    ) : accounts.length ? (
                      <div className="card account-mini-list">
                        {accounts.map((account) => (
                          <button
                            className="account-mini"
                            key={account.id}
                            onClick={() => navigate("/accounts/" + account.id)}
                          >
                            <span className="account-mini-icon">
                              <Icon name="accounts" />
                            </span>
                            <span>
                              <strong>{t("Everyday account")}</strong>
                              <small className="reference">
                                •••• {short(account.id)}
                              </small>
                            </span>
                            <Badge
                              tone={account.debitBlocked ? "attention" : "good"}
                            >
                              {account.state === "CLOSED"
                                ? t("Closed")
                                : account.debitBlocked
                                  ? t("Outgoing frozen")
                                  : t("Active")}
                            </Badge>
                            <Icon name="arrow" />
                          </button>
                        ))}
                      </div>
                    ) : (
                      <div className="card">
                        <p className="muted">
                          {t(
                            "Your accounts will appear here after your application is approved.",
                          )}
                        </p>
                        <a className="text-link" href="#/applications">
                          {t("Explore the account")}
                        </a>
                      </div>
                    )}
                  </div>
                </section>
                <aside
                  className="right-column"
                  aria-label={t("Banking guidance")}
                >
                  <div className="card calm-card">
                    <span className="feature-icon">
                      <Icon name="shield" />
                    </span>
                    <h2>
                      {t("A clear path.")}
                      <br /> {t("At every step.")}
                    </h2>
                    <p>
                      {t(
                        "Your application, account and support requests keep their references when you sign out or come back later.",
                      )}
                    </p>
                    <div className="divider" />
                    <a className="text-link" href="#/applications">
                      {t("View saved progress")}{" "}
                      <span aria-hidden="true">↗</span>
                    </a>
                  </div>
                  <div className="card small-tip">
                    <span className="eyebrow">{t("Good to know")}</span>
                    <h3>{t("Available means ready.")}</h3>
                    <p>
                      {t(
                        "Your available balance accounts for active holds. Posted and held amounts are shown separately.",
                      )}
                    </p>
                  </div>
                </aside>
              </div>
            </>
          )}
        </main>
        <nav className="ui-mobile-nav" aria-label={t("Mobile navigation")}>
          {[
            ["home", msg("Home"), "home"],
            ["save", msg("Save"), "save"],
            ["spend", msg("Spend"), "spend"],
            ["invest", msg("Invest"), "invest"],
            ["preferences", msg("Profile"), "profile"],
          ].map(([id, label, icon]) => (
            <a
              key={id}
              href={"#/" + id}
              aria-current={section === id ? "page" : undefined}
            >
              <UIIcon kind={icon} />
              {t(label)}
            </a>
          ))}
        </nav>
        <footer className="app-footer">
          <span>{t("A little more clarity. Every day.")}</span>
          <span>{t("TST · Synthetic demonstration · No monetary value")}</span>
        </footer>
      </div>
    </div>
  );
}
