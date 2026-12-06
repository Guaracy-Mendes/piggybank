import { useState, type ReactNode } from "react";
import {
  Alert,
  message,
  useSession,
  value,
  t as tr,
  msg,
  formattingTag,
  enumCaps,
  enumCode,
} from "@piggybank/web-core";
import { useConsumer } from "./context";
import { Box, Head, Progress, Allocation, categoryName } from "./components";
import {
  amount,
  minor,
  text,
  categories,
  type Activity,
  type Vault,
  decimal,
  percent,
} from "./model";
import { navigate } from "../lib/navigation";
import { encodePaymentCode } from "../lib/paymentCode";
import { QrCode } from "../components/QrCode";
import {
  InterestSummary,
  Milestones,
  MonthlyDelta,
  NetWorthHistory,
  StreakBadge,
} from "./Milestones";
import { Messages } from "./Messages";
import { SavingsInterest } from "./Interest";
import { SpendingTrend } from "./Trend";

export function AccountSelect({ name = "accountId" }: { name?: string }) {
  const c = useConsumer();
  return (
    <label>
      {tr("Bank account")}
      <select name={name} required>
        {c.data.accounts
          .filter((a) => a.state === "ACTIVE")
          .map((a) => (
            <option key={a.id} value={a.id}>
              {tr("•••• {last4} · {amount} available", {
                last4: a.id.slice(-4),
                amount: amount(a.availableMinor),
              })}
            </option>
          ))}
      </select>
    </label>
  );
}
/** Notification categories are server codes ("Investments", "Savings", "Transactions"). */
function notificationCategory(category: string) {
  const names: Record<string, string> = {
    Investments: tr("Investments"),
    Savings: tr("Savings"),
    Transactions: tr("Transactions"),
  };
  return names[category] ?? category;
}
function CommandForm({
  action,
  build,
  children,
  label,
  after,
}: {
  action: string;
  build: (f: FormData) => Record<string, unknown>;
  children: ReactNode;
  label?: string;
  after?: (v: Record<string, unknown>) => void;
}) {
  const c = useConsumer(),
    [error, setError] = useState("");
  return (
    <form
      className="ui-form"
      onSubmit={(e) => {
        e.preventDefault();
        const form = e.currentTarget;
        setError("");
        void Promise.resolve()
          .then(() => build(new FormData(form)))
          .then((input) => c.command(action, input))
          .then((v) => {
            c.notify(tr("Your instruction was saved."));
            after?.(v);
          })
          .catch((e) => setError(message(e)));
      }}
    >
      {children}
      {error && <Alert>{error}</Alert>}
      <button disabled={c.busy}>{label ?? tr("Save changes")}</button>
    </form>
  );
}
export function Home({ name }: { name?: string }) {
  const c = useConsumer(),
    d = c.data,
    w = c.wealth;
  const bank = d.accounts.reduce((n, a) => n + BigInt(a.bookedMinor), 0n),
    saved = d.vaults
      .filter((v) => v.isOwner && v.members === 1)
      .reduce((n, v) => n + BigInt(v.bookedMinor), 0n),
    invest = w.positions.reduce(
      (n, p) => n + BigInt(p.valueMinor),
      BigInt(w.account?.cashMinor ?? "0"),
    ),
    total = bank + saved + invest;
  return (
    <>
      <Head
        title={
          name
            ? tr("Good to see you, {name}.", { name })
            : tr("Good to see you.")
        }
        sub={tr("A clear view of your money and what you’re building.")}
      >
        <StreakBadge p={d.progress} />
        <button className="secondary" onClick={() => void c.refresh()}>
          {tr("Refresh")}
        </button>
        <button
          className="secondary"
          onClick={() =>
            void c
              .command("PREFERENCES", {
                hideBalance: !d.preferences.hideBalance,
              })
              .catch(() => {})
          }
        >
          {d.preferences.hideBalance
            ? tr("Show net worth")
            : tr("Hide net worth")}
        </button>
      </Head>
      <div className="ui-grid">
        <Box className="ui-hero">
          <p className="ui-kicker">{tr("TOTAL PERSONAL NET WORTH")}</p>
          <div className="ui-number">
            {d.preferences.hideBalance ? "••••••" : amount(total)}
          </div>
          <MonthlyDelta p={d.progress} hidden={d.preferences.hideBalance} />
          <p>
            {tr(
              "Banking, personal savings and synthetic investments in one place.",
            )}
          </p>
          <div className="ui-actions">
            <a className="ui-pill" href="#/wallet">
              {tr("Add money ↗")}
            </a>
            <a className="ui-pill" href="#/payments">
              {tr("Send money →")}
            </a>
            <a className="ui-pill" href="#/save/new">
              {tr("Create a vault +")}
            </a>
          </div>
        </Box>
        <Box title={tr("Your allocation")}>
          <Allocation
            label={tr("Net worth")}
            items={[
              { name: tr("Banking"), value: bank },
              { name: tr("Personal vaults"), value: saved },
              { name: tr("Investments"), value: invest },
            ]}
          />
        </Box>
        <Box title={tr("Save for what matters")}>
          <div className="spread">
            <strong>{amount(saved)}</strong>
            <a href="#/save">{tr("All vaults →")}</a>
          </div>
          {d.vaults
            .filter((v) => v.membership === "ACTIVE")
            .slice(0, 3)
            .map((v) => (
              <div className="ui-mini-card" key={v.id}>
                <a href={"#/save/" + v.id}>
                  {v.icon} {v.name}
                </a>
                <p>
                  {tr("{progress} of {target}", {
                    progress: amount(v.bookedMinor),
                    target: amount(v.targetMinor),
                  })}
                </p>
                <Progress value={v.bookedMinor} max={v.targetMinor} />
              </div>
            ))}
          {!d.vaults.length && (
            <p className="ui-caption">
              {tr("Name a goal and start saving toward it.")}
            </p>
          )}
          <p className="ui-caption">
            {tr(
              "Shared pools are shown in Savings; no arbitrary share is included in your personal net worth.",
            )}
          </p>
        </Box>
        <Box title={tr("This month’s spending")}>
          <div className="ui-number">{amount(d.analytics.spentMinor)}</div>
          <p>
            {tr("Income {income} · {from} to {to} (exclusive)", {
              income: amount(d.analytics.incomeMinor),
              from: d.analytics.from,
              to: d.analytics.to,
            })}
          </p>
          <a href="#/spend">{tr("Explore budgets & insights →")}</a>
          <div className="ui-mini-card">
            <strong>{tr("Ready for your next chapter?")}</strong>
            <p>
              {tr(
                "Build an investment portfolio with fractional synthetic shares.",
              )}
            </p>
            <a href="#/invest">{tr("Explore investing →")}</a>
          </div>
        </Box>
        <Box title={tr("Net worth by month")}>
          <NetWorthHistory p={d.progress} hidden={d.preferences.hideBalance} />
        </Box>
        <Box className="ui-wide" title={tr("Recent activity")}>
          <ActivityList items={d.activity.slice(0, 5)} />
          <a href="#/spend/activity">{tr("View all transactions →")}</a>
        </Box>
      </div>
    </>
  );
}
export function Savings({ route }: { route: string }) {
  const c = useConsumer(),
    id = route.split("/")[2],
    v = c.data.vaults.find((v) => v.id === id),
    [error, setError] = useState("");
  if (id === "milestones") return <Milestones />;
  if (id === "interest") return <SavingsInterest />;
  if (id === "new")
    return (
      <>
        <Head
          title={tr("Create a savings vault")}
          sub={tr("A dedicated native balance for a goal that matters.")}
        />
        <Box>
          <VaultEditor />
        </Box>
      </>
    );
  if (v)
    return (
      <>
        <Head
          title={v.icon + " " + v.name}
          sub={tr("{members} active member(s) · {lock} · {withdrawals}", {
            members: v.members,
            lock: v.locked ? tr("Locked") : tr("Unlocked"),
            withdrawals: v.mutual
              ? tr("Unanimous shared withdrawals")
              : tr("Personal withdrawals"),
          })}
        />
        {error && <Alert>{error}</Alert>}
        {v.membership === "INVITED" ? (
          <Box title={tr("Your invitation")}>
            <p>
              {tr(
                "Join this savings pool to contribute and approve shared withdrawals.",
              )}
            </p>
            <button
              disabled={c.busy}
              onClick={() =>
                void c
                  .command("VAULT_JOIN", { id: v.id })
                  .catch((e) => setError(message(e)))
              }
            >
              {tr("Accept invitation")}
            </button>
          </Box>
        ) : (
          <>
            <div className="ui-grid two">
              <Box>
                {c.data.vaultPhotos?.[v.id] && (
                  <img
                    className="ui-vault-photo"
                    src={c.data.vaultPhotos[v.id]}
                    alt={tr("Goal photo for {vault}", { vault: v.name })}
                  />
                )}
                <p className="ui-kicker">{tr("VAULT BALANCE")}</p>
                <div className="ui-number">{amount(v.bookedMinor)}</div>
                <p>
                  {v.targetDate
                    ? tr("{held} reserved · Target {target} by {date}", {
                        held: amount(v.heldMinor),
                        target: amount(v.targetMinor),
                        date: v.targetDate,
                      })
                    : tr("{held} reserved · Target {target}", {
                        held: amount(v.heldMinor),
                        target: amount(v.targetMinor),
                      })}
                </p>
                <Progress value={v.bookedMinor} max={v.targetMinor} />
                <VaultTransfer vault={v} />
              </Box>
              <Box title={tr("Vault settings")}>
                {v.isOwner ? (
                  <>
                    <VaultEditor vault={v} />
                    <VaultPhoto vault={v} />
                    <button
                      className="secondary"
                      onClick={() =>
                        void c
                          .command("VAULT_UPDATE", {
                            id: v.id,
                            locked: !v.locked,
                          })
                          .catch((e) => setError(message(e)))
                      }
                    >
                      {v.locked ? tr("Unlock vault") : tr("Lock vault")}
                    </button>
                    <h3>{tr("Invite a contributor")}</h3>
                    <CommandForm
                      action="VAULT_INVITE"
                      build={(f) => ({
                        id: v.id,
                        receivingReference: text(f, "reference"),
                      })}
                      label={tr("Invite member")}
                    >
                      <label>
                        {tr("Their receiving reference")}
                        <input name="reference" required maxLength={100} />
                      </label>
                      <p className="ui-caption">
                        {tr(
                          "Shared withdrawals require every active member’s approval.",
                        )}
                      </p>
                    </CommandForm>
                  </>
                ) : (
                  <p>
                    {tr(
                      "The owner manages this vault. You can contribute and approve shared withdrawals.",
                    )}
                  </p>
                )}
              </Box>
            </div>
            {(c.data.vaultContributors ?? []).some(
              (x) => x.vaultId === v.id,
            ) && (
              <Box title={tr("Member contributions")}>
                <p className="ui-caption">
                  {tr(
                    "Lifetime attributable posted contributions; withdrawals change the pool balance, not these historical totals.",
                  )}
                </p>
                {c.data.vaultContributors
                  ?.filter((x) => x.vaultId === v.id)
                  .map((x) => (
                    <div className="ui-mini-card" key={x.label}>
                      <div className="spread">
                        <strong>{x.label}</strong>
                        <span>{amount(x.contributedMinor)}</span>
                      </div>
                      <Progress
                        value={x.contributedMinor}
                        max={v.targetMinor}
                        label={x.label + " contribution to vault target"}
                      />
                    </div>
                  ))}
              </Box>
            )}
            <GroupRequests vault={v} />
            <Box title={tr("Vault ledger")}>
              <p className="ui-caption">
                {tr(
                  "Native vault-side contributions and withdrawals from its most recent posted movements. The vault balance includes every native entry.",
                )}
              </p>
              <ActivityList
                items={(c.data.vaultActivity ?? []).filter(
                  (a) => a.vaultId === v.id,
                )}
              />
            </Box>
          </>
        )}
        <a href="#/save">{tr("← Back to Savings")}</a>
      </>
    );
  return (
    <>
      <Head
        title={tr("Savings Hub")}
        sub={tr("Small habits. Meaningful milestones.")}
      >
        <a className="text-link" href="#/save/new">
          {tr("+ New vault")}
        </a>
      </Head>
      <div className="ui-grid">
        <Box className="ui-hero">
          <p className="ui-kicker">{tr("YOUR PERSONAL SAVINGS")}</p>
          <div className="ui-number">
            {amount(
              c.data.vaults
                .filter((v) => v.isOwner && v.members === 1)
                .reduce((n, v) => n + BigInt(v.bookedMinor), 0n),
            )}
          </div>
          <p>
            {tr("Shared balances are listed separately in their pool cards.")}
          </p>
          {c.data.savings?.enrollment?.active ? (
            <p>
              <a className="ui-pill" href="#/save/interest">
                {tr("Earning {apy}% APY →", {
                  apy: c.data.savings.rate.apyPercent,
                })}
              </a>
            </p>
          ) : c.data.savings ? (
            <p>
              <a className="ui-pill" href="#/save/interest">
                {tr("Earn up to {apy}% APY →", {
                  apy: c.data.savings.program.maxApyPercent,
                })}
              </a>
            </p>
          ) : null}
          <a className="ui-pill" href="#/invest/automate">
            {tr("Set up automatic savings →")}
          </a>
        </Box>
        <Box title={tr("Savings achievements")}>
          {c.data.progress && (
            <>
              <p>
                <StreakBadge p={c.data.progress} />
              </p>
              <p>
                {tr(
                  "{unlocked} of {total} badges unlocked · longest streak {days} day(s)",
                  {
                    unlocked: c.data.progress.badges.filter((b) => b.unlocked)
                      .length,
                    total: c.data.progress.badges.length,
                    days: c.data.progress.savings.longestDays,
                  },
                )}
              </p>
            </>
          )}
          <p>
            {tr("{count} goals reached", {
              count: c.data.vaults.filter(
                (v) => BigInt(v.bookedMinor) >= BigInt(v.targetMinor),
              ).length,
            })}
          </p>
          <p>
            {tr("{count} vaults funded", {
              count: c.data.vaults.filter((v) => BigInt(v.bookedMinor) > 0n)
                .length,
            })}
          </p>
          <p>
            {tr("{amount} saved with round-ups", {
              amount: amount(c.data.roundups?.savedMinor ?? "0"),
            })}
          </p>
          <p className="ui-caption">
            {tr("Achievements reflect actual balances and saving receipts.")}
          </p>
          <a href="#/save/milestones">{tr("View streaks & badges →")}</a>
        </Box>
      </div>
      <div className="ui-grid">
        {c.data.vaults.map((v) => (
          <Box key={v.id}>
            <div className="spread">
              <span className="ui-asset-mark">{v.icon}</span>
              <span className="ui-pill">
                {v.membership === "INVITED"
                  ? tr("Invitation")
                  : v.members > 1
                    ? tr("Shared pool")
                    : v.locked
                      ? tr("Locked")
                      : tr("Personal")}
              </span>
            </div>
            <h2>
              <a href={"#/save/" + v.id}>{v.name}</a>
            </h2>
            <div className="ui-number">{amount(v.bookedMinor)}</div>
            <Progress value={v.bookedMinor} max={v.targetMinor} />
            <p className="ui-caption">
              {tr("Goal {target}", { target: amount(v.targetMinor) })}
              {v.targetDate ? " · " + v.targetDate : ""}
            </p>
            {v.isOwner && c.data.savings?.enrollment && (
              <p className="ui-caption">
                {tr("Interest earned {amount}", {
                  amount: amount(c.data.savings.vaultInterest[v.id] ?? "0"),
                })}
                {c.data.savings.enrollment.active
                  ? " · " +
                    tr("{rate} a year", {
                      rate: percent(c.data.savings.rate.totalBps),
                    })
                  : ""}
              </p>
            )}
          </Box>
        ))}
      </div>
      {!c.data.vaults.length && (
        <Box title={tr("Make room for your plans")}>
          <p>
            {tr(
              "Create a vault for travel, a rainy day or your next milestone.",
            )}
          </p>
          <a href="#/save/new">{tr("Create your first vault →")}</a>
        </Box>
      )}
      <Box title={tr("Spare change, bigger possibilities")}>
        <Roundups />
      </Box>
      <Box title={tr("Merchant saving rules")}>
        <SaveRules />
      </Box>
      <Box title={tr("Interest & disclosures")}>
        <InterestSummary p={c.data.progress} />
        <p>
          {tr(
            "Vault interest is credited monthly under the savings interest program you join, from native receipts. Account interest is credited only under an activated account offer with retained consent.",
          )}
        </p>
        <p>
          <a href="#/save/interest">{tr("Interest, boosts & referrals →")}</a>
        </p>
        <a href="#/accounts">
          {tr("Review your account offers & interest receipts →")}
        </a>
      </Box>
    </>
  );
}
function VaultEditor({ vault: v }: { vault?: Vault }) {
  const [target, setTarget] = useState(v ? decimal(v.targetMinor) : ""),
    [date, setDate] = useState(v?.targetDate ?? "");
  let guidance = "";
  try {
    const goal = BigInt(minor(target)),
      balance = BigInt(v?.bookedMinor ?? "0"),
      left = goal > balance ? goal - balance : 0n;
    const today = new Date().toISOString().slice(0, 10),
      days = Math.ceil(
        (Date.parse(date + "T00:00:00Z") - Date.parse(today + "T00:00:00Z")) /
          86400000,
      );
    if (left === 0n)
      guidance = tr("Your current balance already reaches this target.");
    else if (Number.isFinite(days) && days === 0)
      guidance = tr("Save {amount} today to reach this target.", {
        amount: amount(left),
      });
    else if (Number.isFinite(days) && days > 0) {
      const horizon = BigInt(days),
        weekly = (left * 7n + horizon - 1n) / horizon,
        monthly = (left * 30n + horizon - 1n) / horizon;
      guidance = tr(
        "About {weekly} per week or {monthly} per 30-day month to reach this goal.",
        {
          weekly: amount(weekly < left ? weekly : left),
          monthly: amount(monthly < left ? monthly : left),
        },
      );
    }
  } catch {
    /* The submit path reports invalid exact monetary input. */
  }
  return (
    <CommandForm
      action={v ? "VAULT_UPDATE" : "VAULT_CREATE"}
      build={(f) => ({
        ...(v ? { id: v.id } : {}),
        name: text(f, "name"),
        targetMinor: minor(text(f, "target")),
        targetDate: text(f, "date") || null,
        ...(!v ? { icon: text(f, "icon") } : {}),
      })}
      label={v ? tr("Save vault settings") : tr("Create vault")}
      after={(r) => {
        if (!v) navigate("/save/" + r.id);
      }}
    >
      <label>
        {tr("Vault name")}
        <input name="name" defaultValue={v?.name} required maxLength={64} />
      </label>
      <div className="ui-two">
        <label>
          {tr("Target amount (TST)")}
          <input
            name="target"
            inputMode="decimal"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            required
          />
        </label>
        <label>
          {tr("Target date")}
          <input
            name="date"
            type="date"
            value={date}
            onChange={(e) => setDate(e.target.value)}
          />
        </label>
      </div>
      {guidance && (
        <p className="ui-safe-notice" role="status">
          {guidance}
          <br />
          <small>
            {tr(
              "Based on the remaining goal and days to deadline, rounded up; excludes interest and future returns.",
            )}
          </small>
        </p>
      )}
      {!v && (
        <label>
          {tr("Vault icon")}
          <select name="icon">
            {["✦", "☀", "⌂", "✈", "♥", "♧"].map((x) => (
              <option key={x}>{x}</option>
            ))}
          </select>
        </label>
      )}
    </CommandForm>
  );
}
function VaultPhoto({ vault: v }: { vault: Vault }) {
  const c = useConsumer(),
    [error, setError] = useState(""),
    has = Boolean(c.data.vaultPhotos?.[v.id]);
  return (
    <div className="ui-form">
      <label>
        {tr("Goal photo (PNG or JPEG, up to 32 KiB)")}
        <input
          type="file"
          accept="image/png,image/jpeg"
          onChange={(e) => {
            const f = e.target.files?.[0];
            setError("");
            if (!f) return;
            if (
              !["image/png", "image/jpeg"].includes(f.type) ||
              f.size > 32768
            ) {
              setError(tr("Choose a PNG or JPEG of at most 32 KiB."));
              return;
            }
            const reader = new FileReader();
            reader.onload = () =>
              void c
                .command("VAULT_PHOTO", {
                  id: v.id,
                  photo: {
                    mime: f.type,
                    content: String(reader.result).split(",")[1],
                  },
                })
                .then(() => c.notify(tr("Goal photo saved.")))
                .catch((x) => setError(message(x)));
            reader.readAsDataURL(f);
          }}
        />
      </label>
      {has && (
        <button
          className="secondary"
          onClick={() =>
            void c
              .command("VAULT_PHOTO", { id: v.id, photo: null })
              .catch((x) => setError(message(x)))
          }
        >
          {tr("Remove goal photo")}
        </button>
      )}
      {error && <Alert>{error}</Alert>}
    </div>
  );
}
function VaultTransfer({ vault: v }: { vault: Vault }) {
  const c = useConsumer(),
    [direction, setDirection] = useState("VAULT_DEPOSIT");
  return (
    <CommandForm
      action={direction}
      build={(f) => ({
        id: v.id,
        accountId: text(f, "accountId"),
        amountMinor: minor(text(f, "amount")),
      })}
      label={tr("Submit vault transfer")}
    >
      <label>
        {tr("Direction")}
        <select
          value={direction}
          onChange={(e) => setDirection(e.target.value)}
        >
          <option value="VAULT_DEPOSIT">{tr("Add money to vault")}</option>
          <option
            value={
              v.mutual && v.members > 1 ? "GROUP_WITHDRAW" : "VAULT_WITHDRAW"
            }
          >
            {v.mutual && v.members > 1
              ? tr("Withdraw with group approval")
              : tr("Withdraw")}
          </option>
        </select>
      </label>
      <AccountSelect />
      <label>
        {tr("Amount (TST)")}
        <input name="amount" inputMode="decimal" required />
      </label>
      {v.locked && direction !== "VAULT_DEPOSIT" && (
        <p className="ui-caption">
          {tr("Unlock this vault before withdrawing.")}
        </p>
      )}
      {c.busy && <p role="status">{tr("Saving transfer…")}</p>}
    </CommandForm>
  );
}
function GroupRequests({ vault: v }: { vault: Vault }) {
  const c = useConsumer();
  return (
    <Box title={tr("Shared withdrawal approvals")}>
      {c.data.groupWithdrawals
        .filter((w) => w.vaultId === v.id)
        .map((w) => (
          <div className="ui-mini-card" key={w.id}>
            <strong>
              {amount(w.amountMinor)} · {enumCode(w.state)}
            </strong>
            <p>
              {w.approved
                ? tr("You approved this request.")
                : tr("Your approval is pending.")}
            </p>
            {w.state === "PENDING" && (
              <div className="ui-actions">
                {!w.approved && (
                  <button
                    onClick={() =>
                      void c
                        .command("GROUP_APPROVE", { id: w.id })
                        .catch(() => {})
                    }
                  >
                    {tr("Approve shared withdrawal")}
                  </button>
                )}
                {w.isRequester && (
                  <button
                    className="secondary"
                    onClick={() =>
                      void c
                        .command("GROUP_CANCEL", { id: w.id })
                        .catch(() => {})
                    }
                  >
                    {tr("Cancel withdrawal request")}
                  </button>
                )}
              </div>
            )}
          </div>
        ))}
      <p className="ui-caption">
        {tr(
          "A pending request reserves funds; a posted request has a native payout receipt.",
        )}
      </p>
    </Box>
  );
}
function Roundups() {
  const c = useConsumer(),
    r = c.data.roundups,
    [error, setError] = useState("");
  return (
    <form
      className="ui-form"
      onSubmit={(e) => {
        e.preventDefault();
        const f = new FormData(e.currentTarget);
        void Promise.resolve()
          .then(() =>
            c.review("ROUNDUP_SET", {
              cardId: text(f, "card"),
              vaultId: text(f, "vault"),
              multiplier: Number(text(f, "multiplier")),
              weeklyCapMinor: minor(text(f, "cap")),
              enabled: f.has("enabled"),
            }),
          )
          .then((r) => navigate("/invest/review/" + r.id))
          .catch((e) => setError(message(e)));
      }}
    >
      {r?.saved30DaysMinor !== undefined && (
        <div className="ui-mini-card">
          <p className="ui-kicker">{tr("Saved in the last 30 days")}</p>
          <div className="ui-number">{amount(r.saved30DaysMinor)}</div>
          <p className="ui-caption">
            {tr("Lifetime {amount} · {count} posted round-up(s)", {
              amount: amount(r.savedMinor),
              count: r.roundupCount,
            })}
          </p>
        </div>
      )}
      <div className="ui-two">
        <label>
          {tr("Spending card")}
          <select name="card" defaultValue={r?.cardId} required>
            {c.data.cards.map((x) => (
              <option key={x.id} value={x.id}>
                {x.label} •••• {x.lastFour}
              </option>
            ))}
          </select>
        </label>
        <label>
          {tr("Destination vault")}
          <select name="vault" defaultValue={r?.vaultId} required>
            {c.data.vaults
              .filter((v) => v.isOwner)
              .map((v) => (
                <option key={v.id} value={v.id}>
                  {v.name}
                </option>
              ))}
          </select>
        </label>
        <label>
          {tr("Multiplier")}
          <select name="multiplier" defaultValue={r?.multiplier ?? 1}>
            {[1, 2, 3, 5].map((x) => (
              <option key={x} value={x}>
                {x}×
              </option>
            ))}
          </select>
        </label>
        <label>
          {tr("Weekly cap (TST)")}
          <input
            name="cap"
            inputMode="decimal"
            defaultValue={r ? decimal(r.weeklyCapMinor) : "10.00"}
            required
          />
        </label>
      </div>
      <label className="review-checkbox">
        <input
          type="checkbox"
          name="enabled"
          defaultChecked={r?.enabled ?? true}
        />
        {tr("Enable automatic round-ups")}
      </label>
      <p className="ui-caption">
        {tr(
          "Applies to synthetic card purchases. Exact whole amounts save zero. Failed savings do not reverse a completed purchase.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      <button
        disabled={c.busy || !c.data.cards.length || !c.data.vaults.length}
      >
        {tr("Review round-up settings")}
      </button>
    </form>
  );
}

function SaveRules() {
  const c = useConsumer(),
    [error, setError] = useState(""),
    rules = c.data.saveRules ?? [];
  const vault = (id: string) =>
    c.data.vaults.find((v) => v.id === id)?.name ?? "vault";
  return (
    <>
      {rules.map((r) => (
        <div className="ui-mini-card" key={r.id}>
          <strong>
            {r.matchKind === "MERCHANT"
              ? tr("{amount} to {vault} for each purchase at {match}", {
                  amount: amount(r.amountMinor),
                  vault: vault(r.vaultId),
                  match: r.matchValue,
                })
              : tr("{amount} to {vault} for each purchase in {match}", {
                  amount: amount(r.amountMinor),
                  vault: vault(r.vaultId),
                  match: r.matchValue,
                })}
          </strong>
          <p className="ui-caption">
            {tr(
              "Weekly cap {cap} · saved this week {week} · lifetime {lifetime} · {state}",
              {
                cap: amount(r.weeklyCapMinor),
                week: amount(r.savedThisWeekMinor),
                lifetime: amount(r.savedLifetimeMinor),
                state: r.enabled ? tr("active") : tr("disabled"),
              },
            )}
          </p>
          {r.enabled && (
            <button
              className="secondary"
              onClick={() =>
                void c
                  .command("SAVE_RULE_DISABLE", { id: r.id })
                  .catch(() => {})
              }
            >
              {tr("Disable rule")}
            </button>
          )}
        </div>
      ))}
      <form
        className="ui-form"
        onSubmit={(e) => {
          e.preventDefault();
          const f = new FormData(e.currentTarget);
          setError("");
          void Promise.resolve()
            .then(() =>
              c.review("SAVE_RULE_SET", {
                cardId: text(f, "card"),
                vaultId: text(f, "vault"),
                matchKind: text(f, "kind"),
                matchValue: text(f, "match"),
                amountMinor: minor(text(f, "amount")),
                weeklyCapMinor: minor(text(f, "cap")),
              }),
            )
            .then((r) => navigate("/invest/review/" + r.id))
            .catch((e) => setError(message(e)));
        }}
      >
        <div className="ui-two">
          <label>
            {tr("Match")}
            <select name="kind">
              <option value="MERCHANT">{tr("Merchant")}</option>
              <option value="CATEGORY">{tr("Category")}</option>
            </select>
          </label>
          <label>
            {tr("Merchant or category name")}
            <input name="match" maxLength={64} required />
          </label>
          <label>
            {tr("Spending card")}
            <select name="card" required>
              {c.data.cards.map((x) => (
                <option key={x.id} value={x.id}>
                  {x.label} •••• {x.lastFour}
                </option>
              ))}
            </select>
          </label>
          <label>
            {tr("Destination vault")}
            <select name="vault" required>
              {c.data.vaults
                .filter((v) => v.isOwner)
                .map((v) => (
                  <option key={v.id} value={v.id}>
                    {v.name}
                  </option>
                ))}
            </select>
          </label>
          <label>
            {tr("Save per purchase (TST)")}
            <input name="amount" inputMode="decimal" required />
          </label>
          <label>
            {tr("Weekly cap (TST)")}
            <input name="cap" inputMode="decimal" required />
          </label>
        </div>
        <p className="ui-caption">
          {tr(
            "Each matching synthetic card purchase saves the fixed amount once, until the weekly cap. A failed saving never reverses the purchase.",
          )}
        </p>
        {error && <Alert>{error}</Alert>}
        <button
          disabled={c.busy || !c.data.cards.length || !c.data.vaults.length}
        >
          {tr("Review saving rule")}
        </button>
      </form>
    </>
  );
}
function SplitExpense({ movement: a }: { movement: Activity }) {
  const c = useConsumer(),
    existing = (c.data.splits ?? []).find((x) => x.batchId === a.batchId);
  if (existing)
    return (
      <p className="ui-safe-notice" data-testid="split-summary">
        {existing.participants === 1
          ? tr(
              "Split {total} with 1 person · {paid} paid · your share {share}",
              {
                total: amount(existing.totalMinor),
                paid: existing.paid,
                share: amount(existing.selfShareMinor),
              },
            )
          : tr(
              "Split {total} with {count} people · {paid} paid · your share {share}",
              {
                total: amount(existing.totalMinor),
                count: existing.participants,
                paid: existing.paid,
                share: amount(existing.selfShareMinor),
              },
            )}
      </p>
    );
  return (
    <CommandForm
      action="SPLIT_EXPENSE"
      label={tr("Split this expense")}
      build={(f) => ({
        accountId: a.accountId,
        batchId: a.batchId,
        references: text(f, "references")
          .split(/[\s,]+/)
          .filter(Boolean),
        includeSelf: f.has("self"),
        memo: text(f, "memo"),
      })}
    >
      <label>
        {tr("Receiving references (comma separated, up to 9)")}
        <input name="references" list="favorite-references" required />
      </label>
      <FavoriteOptions />
      <label className="review-checkbox">
        <input type="checkbox" name="self" defaultChecked />
        {tr("Include my own share")}
      </label>
      <label>
        {tr("Memo")}
        <input name="memo" maxLength={120} />
      </label>
      <p className="ui-caption">
        {tr(
          "Equal shares in exact minor units. Each person gets a request; a request is not a transfer.",
        )}
      </p>
    </CommandForm>
  );
}
function FavoriteOptions() {
  const c = useConsumer();
  return (
    <datalist id="favorite-references">
      {(c.data.favorites ?? []).map((x) => (
        <option key={x.reference} value={x.reference}>
          {x.label}
        </option>
      ))}
    </datalist>
  );
}
export function Spend({ route }: { route: string }) {
  const c = useConsumer(),
    [filter, setFilter] = useState(""),
    [category, setCategory] = useState("All"),
    [tab, setTab] = useState(
      route.endsWith("activity") ? "activity" : "insights",
    ),
    [selected, setSelected] = useState<Activity>();
  if (selected)
    return (
      <ActivityDetail movement={selected} done={() => setSelected(undefined)} />
    );
  const a = c.data.analytics,
    items = c.data.activity.filter(
      (x) =>
        (category === "All" || x.category === category) &&
        (x.kind + " " + x.note + " " + x.batchId)
          .toLowerCase()
          .includes(filter.toLowerCase()),
    );
  return (
    <>
      <Head
        title={tr("Spending & Insights")}
        sub={tr("Understand your habits. Make space for your priorities.")}
      />
      <div className="ui-tabs">
        {["insights", "budgets", "activity", "bills"].map((t) => (
          <button
            key={t}
            className="secondary"
            aria-pressed={tab === t}
            onClick={() => setTab(t)}
          >
            {
              {
                insights: tr("Insights"),
                budgets: tr("Budgets"),
                activity: tr("Activity"),
                bills: tr("Bills"),
              }[t]
            }
          </button>
        ))}
      </div>
      {tab === "insights" && (
        <>
          <div className="ui-grid">
            <Box className="ui-hero">
              <p className="ui-kicker">{tr("THIS MONTH’S SPENDING")}</p>
              <div className="ui-number">{amount(a.spentMinor)}</div>
              <p>
                {tr(
                  "{from} to {to} (exclusive) · all native bank movements for the period",
                  { from: a.from, to: a.to },
                )}
              </p>
            </Box>
            {c.data.safeToSpend && (
              <Box title={tr("Safe to spend")}>
                <div className="ui-number" data-testid="safe-to-spend">
                  {amount(c.data.safeToSpend.safeToSpendMinor)}
                </div>
                <dl className="ui-stats">
                  <div>
                    <dt>{tr("Available now")}</dt>
                    <dd>{amount(c.data.safeToSpend.availableMinor)}</dd>
                  </div>
                  <div>
                    <dt>{tr("Automations due")}</dt>
                    <dd>{amount(c.data.safeToSpend.automationsDueMinor)}</dd>
                  </div>
                  <div>
                    <dt>{tr("Bills due")}</dt>
                    <dd>{amount(c.data.safeToSpend.billsDueMinor)}</dd>
                  </div>
                </dl>
                <p className="ui-caption">
                  {tr(
                    "Available balance minus your approved automations and bill reminders due by {date}. A simple local rule, not a forecast or advice.",
                    { date: c.data.safeToSpend.through },
                  )}
                </p>
              </Box>
            )}
            <Box title={tr("Income & outgoings")}>
              <dl className="ui-stats">
                <div>
                  <dt>{tr("Income")}</dt>
                  <dd>{amount(a.incomeMinor)}</dd>
                </div>
                <div>
                  <dt>{tr("Spent")}</dt>
                  <dd>{amount(a.spentMinor)}</dd>
                </div>
                <div>
                  <dt>{tr("Net bank movement")}</dt>
                  <dd>
                    {amount(BigInt(a.incomeMinor) - BigInt(a.spentMinor))}
                  </dd>
                </div>
              </dl>
              <p className="ui-caption">
                {tr(
                  "Vault and brokerage transfers are excluded. Native periodic charges remain visible.",
                )}
              </p>
            </Box>
          </div>
          <div className="ui-grid two">
            <Box title={tr("Spending by category")}>
              <Allocation
                label={tr("Spent")}
                items={a.categories.map((x) => ({
                  name: categoryName(x.category),
                  value: BigInt(x.spentMinor),
                }))}
              />
            </Box>
            <Box title={tr("Top merchants")}>
              {a.merchants.map((m) => (
                <div className="ui-click-row" key={m.name}>
                  <span>
                    {m.name}
                    <small className="ui-caption">
                      {" · " + tr("{count} movement(s)", { count: m.visits })}
                    </small>
                  </span>
                  <strong>{amount(m.spentMinor)}</strong>
                </div>
              ))}
              {!a.merchants.length && (
                <p className="ui-caption">
                  {tr("Your spending insights appear after posted purchases.")}
                </p>
              )}
            </Box>
          </div>
          {a.trend && <SpendingTrend trend={a.trend} />}
        </>
      )}
      {tab === "budgets" && (
        <div className="ui-grid two">
          <Box title={tr("Monthly category budgets")}>
            {c.data.budgets.map((b) => {
              const s = a.categories.find((x) => x.category === b.category);
              return (
                <article className="ui-mini-card" key={b.category}>
                  <div className="spread">
                    <strong>{categoryName(b.category)}</strong>
                    <span>
                      {amount(s?.spentMinor ?? "0")} /{" "}
                      {amount(s?.budgetMinor ?? b.limitMinor)}
                    </span>
                  </div>
                  <Progress
                    value={s?.spentMinor ?? "0"}
                    max={s?.budgetMinor ?? b.limitMinor}
                  />
                  <p className="ui-caption">
                    {b.rollover
                      ? tr("Unused prior-month budget rolls into this month.")
                      : tr("Resets monthly.")}{" "}
                    {tr("Alert threshold {percent}%", { percent: b.threshold })}
                  </p>
                </article>
              );
            })}
            {!c.data.budgets.length && (
              <p>{tr("Set your first budget to track a category.")}</p>
            )}
          </Box>
          <Box title={tr("Set or update a budget")}>
            <CommandForm
              action="BUDGET"
              build={(f) => ({
                category: text(f, "category"),
                limitMinor: minor(text(f, "limit")),
                rollover: f.has("rollover"),
                threshold: Number(text(f, "threshold")),
              })}
            >
              <label>
                {tr("Category")}
                <select name="category">
                  {categories.map((x) => (
                    <option key={x} value={x}>
                      {categoryName(x)}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                {tr("Monthly limit (TST)")}
                <input name="limit" inputMode="decimal" required />
              </label>
              <label>
                {tr("Alert threshold (%)")}
                <input
                  name="threshold"
                  type="number"
                  min="1"
                  max="100"
                  defaultValue="80"
                  required
                />
              </label>
              <label className="review-checkbox">
                <input type="checkbox" name="rollover" />
                {tr("Roll over unused previous-month budget")}
              </label>
            </CommandForm>
          </Box>
        </div>
      )}
      {tab === "activity" && (
        <Box title={tr("Transactions")}>
          <div className="ui-two">
            <label>
              {tr("Search transactions")}
              <input
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder={tr("Search note, type or receipt…")}
              />
            </label>
            <label>
              {tr("Filter category")}
              <select
                value={category}
                onChange={(e) => setCategory(e.target.value)}
              >
                {["All", ...categories].map((x) => (
                  <option key={x} value={x}>
                    {x === "All" ? tr("All categories") : categoryName(x)}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <ActivityList items={items} select={setSelected} />
          <p className="ui-caption">
            {tr(
              "Most recent 100 bank movements. See Statements & documents for a bounded complete period.",
            )}
          </p>
        </Box>
      )}
      {tab === "bills" && (
        <div className="ui-grid two">
          <Box title={tr("Upcoming bills & subscriptions")}>
            {c.data.bills.map((b) => (
              <article className="ui-mini-card" key={b.id}>
                <strong>
                  {b.merchant} · {amount(b.amountMinor)}
                </strong>
                <p>
                  {b.nextDate} · {enumCode(b.state)}
                </p>
                {b.state === "ACTIVE" && (
                  <button
                    className="secondary"
                    onClick={() =>
                      void c
                        .command("BILL_CANCEL", { id: b.id })
                        .catch(() => {})
                    }
                  >
                    {tr("Request cancellation")}
                  </button>
                )}
              </article>
            ))}
            <p className="ui-caption">
              {tr(
                "Reminders and cancellation requests are retained locally. Merchant payment and cancellation confirmations require an external provider.",
              )}
            </p>
          </Box>
          <Box title={tr("Track a bill")}>
            <CommandForm
              action="BILL_CREATE"
              build={(f) => ({
                merchant: text(f, "merchant"),
                amountMinor: minor(text(f, "amount")),
                nextDate: text(f, "date"),
              })}
            >
              <label>
                {tr("Merchant")}
                <input name="merchant" maxLength={64} required />
              </label>
              <label>
                {tr("Amount (TST)")}
                <input name="amount" inputMode="decimal" required />
              </label>
              <label>
                {tr("Next due date")}
                <input name="date" type="date" required />
              </label>
            </CommandForm>
          </Box>
        </div>
      )}
    </>
  );
}
function ActivityList({
  items,
  select,
}: {
  items: Activity[];
  select?: (a: Activity) => void;
}) {
  return (
    <>
      {items.map((a) => (
        <div className="ui-click-row" key={a.batchId + a.accountId}>
          <div>
            <strong>{a.note || enumCaps(a.kind)}</strong>
            <small className="ui-caption">
              {a.date} · {categoryName(a.category)} · ••••{" "}
              {a.accountId.slice(-4)}
            </small>
          </div>
          <div>
            <strong className={BigInt(a.deltaMinor) < 0n ? "" : "ui-positive"}>
              {amount(a.deltaMinor)}
            </strong>
            {select && (
              <button
                className="quiet"
                aria-label={tr("View transaction {reference}", {
                  reference: a.batchId,
                })}
                onClick={() => select(a)}
              >
                {tr("Details →")}
              </button>
            )}
          </div>
        </div>
      ))}
      {!items.length && (
        <p className="ui-caption">{tr("No matching posted activity.")}</p>
      )}
    </>
  );
}
function ActivityDetail({
  movement: a,
  done,
}: {
  movement: Activity;
  done: () => void;
}) {
  const c = useConsumer(),
    [error, setError] = useState(""),
    [file, setFile] = useState<{ mime: string; content: string }>();
  return (
    <>
      <Head title={tr("Transaction details")} sub={enumCaps(a.kind)}>
        <button className="secondary" onClick={done}>
          {tr("← Back to transactions")}
        </button>
      </Head>
      <div className="ui-grid two">
        <Box>
          <div className="ui-number">{amount(a.deltaMinor)}</div>
          <dl className="ui-receipt">
            <dt>{tr("Native batch receipt")}</dt>
            <dd>{a.batchId}</dd>
            <dt>{tr("Business date")}</dt>
            <dd>{a.date}</dd>
            <dt>{tr("Account")}</dt>
            <dd>{a.accountId}</dd>
          </dl>
          <p className="ui-caption">
            {tr("Metadata never changes the immutable financial journal.")}
          </p>
          {BigInt(a.deltaMinor) < 0n ? (
            <SplitExpense movement={a} />
          ) : (
            <a href="#/payments">{tr("Request money →")}</a>
          )}
        </Box>
        <Box title={tr("Category, notes & receipt")}>
          <CommandForm
            action="CATEGORY"
            build={(f) => ({
              accountId: a.accountId,
              batchId: a.batchId,
              category: text(f, "category"),
              note: text(f, "note"),
              ...(file ? { receipt: file } : {}),
            })}
          >
            <label>
              {tr("Category")}
              <select name="category" defaultValue={a.category}>
                {categories.map((x) => (
                  <option key={x} value={x}>
                    {categoryName(x)}
                  </option>
                ))}
              </select>
            </label>
            <label>
              {tr("Note")}
              <input name="note" maxLength={240} defaultValue={a.note} />
            </label>
            <label>
              {tr("Attach a receipt (PNG, JPEG or PDF, up to 32 KiB)")}
              <input
                type="file"
                accept="image/png,image/jpeg,application/pdf"
                onChange={(e) => {
                  setError("");
                  setFile(undefined);
                  const f = e.target.files?.[0];
                  if (!f) return;
                  if (
                    f.size > 32768 ||
                    !["image/png", "image/jpeg", "application/pdf"].includes(
                      f.type,
                    )
                  ) {
                    setError(tr("Choose PNG, JPEG or PDF up to 32 KiB."));
                    return;
                  }
                  const reader = new FileReader();
                  reader.onload = () =>
                    setFile({
                      mime: f.type,
                      content: String(reader.result).split(",")[1],
                    });
                  reader.readAsDataURL(f);
                }}
              />
            </label>
            {error && <Alert>{error}</Alert>}
            {a.receipt && (
              <button
                type="button"
                className="secondary"
                onClick={() => {
                  const bytes = Uint8Array.from(atob(a.receipt!.content), (x) =>
                    x.charCodeAt(0),
                  );
                  download(
                    new Blob([bytes], { type: a.receipt!.mime }),
                    "receipt-" +
                      a.batchId +
                      (a.receipt!.mime === "application/pdf"
                        ? ".pdf"
                        : ".image"),
                  );
                }}
              >
                {tr("Download attached receipt")}
              </button>
            )}
          </CommandForm>
        </Box>
      </div>
    </>
  );
}
export function download(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob),
    a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function Wallet() {
  const c = useConsumer(),
    [error, setError] = useState(""),
    [cardId, setCardId] = useState(c.data.cards[0]?.id ?? "");
  const card = c.data.cards.find((x) => x.id === cardId);
  async function review(action: string, input: Record<string, unknown>) {
    try {
      const r = await c.review(action, input);
      navigate("/invest/review/" + r.id);
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <>
      <Head
        title={tr("Cards & Wallet")}
        sub={tr("Your spending controls and connected accounts in one place.")}
      />
      {error && <Alert>{error}</Alert>}
      <p className="ui-safe-notice">
        {tr(
          "Cards and bank links use local simulation. No real PAN, card network authorization or external bank connection is created.",
        )}
      </p>
      <div className="ui-grid two">
        <Box title={tr("Your virtual cards")}>
          <label className="ui-form">
            {tr("Select card")}
            <select value={cardId} onChange={(e) => setCardId(e.target.value)}>
              <option value="">{tr("Choose a card")}</option>
              {c.data.cards.map((x) => (
                <option key={x.id} value={x.id}>
                  {x.label} •••• {x.lastFour}
                </option>
              ))}
            </select>
          </label>
          {card ? (
            <>
              <div className="ui-bank-card">
                <div className="spread">
                  <strong>{tr("piggybank.")}</strong>
                  <span>{card.frozen ? "FROZEN" : "SYNTHETIC"}</span>
                </div>
                <p className="ui-card-chip">▣</p>
                <p className="ui-card-pan">•••• •••• •••• {card.lastFour}</p>
                <div className="spread">
                  <span>{card.label}</span>
                  <span>{tr("VIRTUAL")}</span>
                </div>
              </div>
              <div className="ui-actions">
                <button
                  className="secondary"
                  onClick={() =>
                    void c
                      .command("CARD_UPDATE", {
                        id: card.id,
                        frozen: !card.frozen,
                      })
                      .catch(() => {})
                  }
                >
                  {card.frozen ? tr("Unfreeze card") : tr("Freeze card")}
                </button>
                <button
                  className="secondary"
                  onClick={() => void review("CARD_REVEAL", { id: card.id })}
                >
                  {tr("Reveal synthetic token")}
                </button>
              </div>
              <label className="review-checkbox">
                <input
                  type="checkbox"
                  checked={card.onlineEnabled}
                  onChange={(e) =>
                    void c
                      .command("CARD_UPDATE", {
                        id: card.id,
                        onlineEnabled: e.target.checked,
                      })
                      .catch(() => {})
                  }
                />
                {tr("Online purchases enabled")}
              </label>
              <label className="review-checkbox">
                <input
                  type="checkbox"
                  checked={card.atmEnabled}
                  onChange={(e) =>
                    void c
                      .command("CARD_UPDATE", {
                        id: card.id,
                        atmEnabled: e.target.checked,
                      })
                      .catch(() => {})
                  }
                />
                {tr("ATM preference (no real ATM adapter)")}
              </label>
            </>
          ) : (
            <p>{tr("Create a virtual card for an active bank account.")}</p>
          )}
          <h3>{tr("Create a virtual card")}</h3>
          <CommandForm
            action="CARD_CREATE"
            build={(f) => ({
              accountId: text(f, "accountId"),
              label: text(f, "label"),
            })}
            after={(r) => setCardId(String(r.id))}
            label={tr("Create synthetic card")}
          >
            <AccountSelect />
            <label>
              {tr("Card label")}
              <input name="label" maxLength={64} required />
            </label>
          </CommandForm>
        </Box>
        <Box title={tr("Try a synthetic purchase")}>
          <form
            className="ui-form"
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              void Promise.resolve()
                .then(() =>
                  review("CARD_PURCHASE", {
                    id: cardId,
                    merchant: text(f, "merchant"),
                    category: text(f, "category"),
                    amountMinor: minor(text(f, "amount")),
                  }),
                )
                .catch((e) => setError(message(e)));
            }}
          >
            <label>
              {tr("Merchant")}
              <input name="merchant" maxLength={64} required />
            </label>
            <label>
              {tr("Category")}
              <select name="category">
                {categories.map((x) => (
                  <option key={x} value={x}>
                    {categoryName(x)}
                  </option>
                ))}
              </select>
            </label>
            <label>
              {tr("Purchase amount (TST)")}
              <input name="amount" inputMode="decimal" required />
            </label>
            <p className="ui-caption">
              {tr(
                "Uses the selected card’s native account balance. The issuer approval applies to this one exact purchase.",
              )}
            </p>
            <button disabled={c.busy || !card || card.frozen}>
              {tr("Review synthetic purchase")}
            </button>
          </form>
          <hr />
          <h3>{tr("Automatic savings")}</h3>
          <p>
            {tr(
              "Round spare change into a goal vault after each eligible purchase.",
            )}
          </p>
          <a href="#/save">{tr("Manage round-ups →")}</a>
        </Box>
        <Box title={tr("Connected banks")}>
          {c.data.links.map((l) => (
            <article className="ui-mini-card" key={l.id}>
              <strong>{l.institution}</strong>
              <p>
                {l.label} •••• {l.lastFour} · {enumCode(l.state)}
              </p>
              {l.state !== "REVOKED" && (
                <>
                  <button
                    className="quiet"
                    onClick={() =>
                      void c
                        .command("UNLINK_BANK", { id: l.id })
                        .catch(() => {})
                    }
                  >
                    {tr("Disconnect")}
                  </button>
                  <form
                    className="ui-form"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const f = new FormData(e.currentTarget);
                      void Promise.resolve()
                        .then(() =>
                          review("LINK_DEPOSIT", {
                            id: l.id,
                            accountId: text(f, "accountId"),
                            amountMinor: minor(text(f, "amount")),
                          }),
                        )
                        .catch((e) => setError(message(e)));
                    }}
                  >
                    <AccountSelect />
                    <label>
                      {tr("Add test money (TST)")}
                      <input name="amount" inputMode="decimal" required />
                    </label>
                    <button className="secondary" disabled={c.busy}>
                      {tr("Review test deposit")}
                    </button>
                  </form>
                </>
              )}
            </article>
          ))}
          <p className="ui-caption">
            {tr(
              "The local simulator allows up to TST 1,000 total funding per person across all links. Funding uses a balanced native clearing journal.",
            )}
          </p>
        </Box>
        <Box title={tr("Link a simulated bank")}>
          <CommandForm
            action="LINK_BANK"
            build={(f) => ({
              institution: text(f, "institution"),
              label: text(f, "label"),
              lastFour: text(f, "lastFour"),
            })}
            label={tr("Connect synthetic account")}
          >
            <label>
              {tr("Institution name")}
              <input name="institution" minLength={2} maxLength={64} required />
            </label>
            <label>
              {tr("Account label")}
              <input name="label" maxLength={64} required />
            </label>
            <label>
              {tr("Last four digits")}
              <input
                name="lastFour"
                pattern="[0-9]{4}"
                inputMode="numeric"
                maxLength={4}
                required
              />
            </label>
            <p className="ui-caption">
              {tr(
                "Enter a label and masked digits only. A real bank-link provider has not been connected.",
              )}
            </p>
          </CommandForm>
        </Box>
      </div>
    </>
  );
}
export function Notifications() {
  const c = useConsumer(),
    [filter, setFilter] = useState("All"),
    [unread, setUnread] = useState(false),
    items = c.data.notifications.filter(
      (n) =>
        (filter === "All" || n.category === filter) && (!unread || !n.readAt),
    );
  return (
    <>
      <Head
        title={tr("Notifications")}
        sub={tr("Keep up with your money and your goals.")}
      >
        <button
          className="secondary"
          onClick={() =>
            void c.command("NOTIFICATIONS_READ", {}).catch(() => {})
          }
        >
          {tr("Mark all as read")}
        </button>
      </Head>
      <Box>
        <div className="ui-two">
          <label>
            {tr("Notification category")}
            <select value={filter} onChange={(e) => setFilter(e.target.value)}>
              {[
                msg("All"),
                msg("Transactions"),
                msg("Savings"),
                msg("Investments"),
                msg("Security"),
              ].map((x) => (
                <option key={x} value={x}>
                  {tr(x)}
                </option>
              ))}
            </select>
          </label>
          <label className="review-checkbox">
            <input
              type="checkbox"
              checked={unread}
              onChange={(e) => setUnread(e.target.checked)}
            />
            {tr("Unread only")}
          </label>
        </div>
        {items.map((n) => (
          <article className="ui-click-row" key={n.id}>
            <div>
              <span className="ui-pill">
                {notificationCategory(n.category)}
              </span>
              <h3>{n.title}</h3>
              <p>{n.body}</p>
              <small className="ui-caption">
                {new Date(n.createdAt).toLocaleString(formattingTag())}
              </small>
            </div>
            <div className="ui-actions">
              <a
                href={"#" + n.route}
                onClick={() => {
                  if (!n.readAt)
                    void c
                      .command("NOTIFICATIONS_READ", { id: n.id })
                      .catch(() => {});
                }}
              >
                {tr("Open →")}
              </a>
              {!n.readAt && (
                <button
                  className="quiet"
                  aria-label={tr("Mark {title} as read", { title: n.title })}
                  onClick={() =>
                    void c
                      .command("NOTIFICATIONS_READ", { id: n.id })
                      .catch(() => {})
                  }
                >
                  {tr("Mark read")}
                </button>
              )}
            </div>
          </article>
        ))}
        {!items.length && (
          <p className="ui-caption">{tr("You’re all caught up.")}</p>
        )}
      </Box>
      <Messages />
    </>
  );
}
export function Preferences() {
  const c = useConsumer(),
    { client } = useSession(),
    [error, setError] = useState("");
  async function statement(id: string, format: string) {
    try {
      const d = (await client
        .GET("/api/v1/consumer/statements/{id}", { params: { path: { id } } })
        .then(value)) as {
        items: {
          batchId: string;
          date: string;
          kind: string;
          deltaMinor: string;
        }[];
        accountId: string;
        from: string;
        to: string;
        openingMinor: string;
        closingMinor: string;
        digest: string;
      };
      if (format === "json") {
        download(
          new Blob([JSON.stringify(d, null, 2)], { type: "application/json" }),
          "statement-" + id + ".json",
        );
        return;
      }
      const cell = (s: string) =>
        '"' +
        (/^[=+\-@\t\r]/.test(s) ? "\u0027" : "") +
        s.replaceAll('"', '""') +
        '"';
      const rows = [
        [tr("Account"), d.accountId],
        [tr("From inclusive"), d.from, tr("To exclusive"), d.to],
        [
          tr("Opening minor TST"),
          d.openingMinor,
          tr("Closing minor TST"),
          d.closingMinor,
        ],
        [tr("Source SHA-256"), d.digest],
        [
          tr("Native batch"),
          tr("Business date"),
          tr("Kind"),
          tr("Exact minor TST"),
        ],
        ...d.items.map((x) => [x.batchId, x.date, x.kind, x.deltaMinor]),
      ];
      download(
        new Blob(
          [
            tr("Synthetic TST statement; not a tax form") +
              "\r\n" +
              rows.map((r) => r.map(cell).join(",")).join("\r\n"),
          ],
          { type: "text/csv;charset=utf-8" },
        ),
        "statement-" + id + ".csv",
      );
    } catch (e) {
      setError(message(e));
    }
  }
  return (
    <>
      <Head
        title={tr("Profile & Preferences")}
        sub={tr("Make Piggybank feel like yours.")}
      />
      {error && <Alert>{error}</Alert>}
      <div className="ui-grid two">
        <Box title={tr("Your preferences")}>
          <CommandForm
            action="PREFERENCES"
            build={(f) => ({
              theme: text(f, "theme"),
              hideBalance: f.has("hide"),
              notifications: f.has("notifications"),
              marketing: f.has("marketing"),
            })}
          >
            <label>
              {tr("Appearance")}
              <select
                name="theme"
                defaultValue={c.data.preferences.theme ?? "light"}
              >
                <option value="light">{tr("Light")}</option>
                <option value="dark">{tr("Dark")}</option>
                <option value="system">{tr("Device setting")}</option>
              </select>
            </label>
            <label className="review-checkbox">
              <input
                type="checkbox"
                name="hide"
                defaultChecked={c.data.preferences.hideBalance}
              />
              {tr("Hide net worth on overview")}
            </label>
            <label className="review-checkbox">
              <input
                type="checkbox"
                name="notifications"
                defaultChecked={c.data.preferences.notifications !== false}
              />
              {tr("Financial activity notifications")}
            </label>
            <label className="review-checkbox">
              <input
                type="checkbox"
                name="marketing"
                defaultChecked={c.data.preferences.marketing}
              />
              {tr("Product announcements")}
            </label>
          </CommandForm>
          <p>
            <a href="#/profile">
              {tr("Identity, personal details & security →")}
            </a>
          </p>
          <p>
            <a href="#/support">{tr("Contact support →")}</a>
          </p>
        </Box>
        <Box title={tr("Personalize your goals")}>
          <CommandForm
            action="PREFERENCES"
            build={(f) => ({
              goals: f.getAll("goal").map(String),
              onboardingComplete: true,
            })}
          >
            <p>{tr("What would you like to build?")}</p>
            {(
              [
                ["Emergency fund", tr("Emergency fund")],
                ["Travel", tr("Travel")],
                ["Home", tr("Buying a home")],
                ["Investing", tr("Investing")],
                ["Everyday budgeting", tr("Everyday budgeting")],
              ] as const
            ).map(([g, label]) => (
              <label className="review-checkbox" key={g}>
                <input
                  type="checkbox"
                  name="goal"
                  value={g}
                  defaultChecked={c.data.preferences.goals?.includes(g)}
                />
                {label}
              </label>
            ))}
          </CommandForm>
          <p className="ui-caption">
            {tr(
              "Personalization never moves money or submits investment instructions.",
            )}
          </p>
        </Box>
        <Box title={tr("Custom activity report")}>
          <p>
            <a className="text-link" href="#/documents">
              {tr("Monthly statements & documents →")}
            </a>
          </p>
          <CommandForm
            action="STATEMENT"
            build={(f) => ({
              accountId: text(f, "accountId"),
              from: text(f, "from"),
              to: text(f, "to"),
            })}
            label={tr("Create activity report")}
          >
            <AccountSelect />
            <div className="ui-two">
              <label>
                {tr("From (inclusive)")}
                <input name="from" type="date" required />
              </label>
              <label>
                {tr("To (exclusive)")}
                <input name="to" type="date" required />
              </label>
            </div>
            <p className="ui-caption">
              {tr(
                "Up to 366 days and 1,000 complete native facts. Narrow the period if the bound is exceeded.",
              )}
            </p>
          </CommandForm>
          {c.data.statements.map((s) => (
            <div className="ui-mini-card" key={s.id}>
              <strong>
                {s.from} → {s.to}
              </strong>
              <p className="ui-code">
                {tr("SHA-256 {digest}", { digest: s.digest })}
              </p>
              <div className="ui-actions">
                <button
                  className="secondary"
                  onClick={() => void statement(s.id, "csv")}
                >
                  {tr("Download CSV")}
                </button>
                <button
                  className="quiet"
                  onClick={() => void statement(s.id, "json")}
                >
                  {tr("Native JSON")}
                </button>
                <a href={"/api/v1/consumer/statements/" + s.id + "/pdf"}>
                  {tr("Download PDF")}
                </a>
              </div>
            </div>
          ))}
        </Box>
        <Box title={tr("Developer API access")}>
          <form
            className="ui-form"
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              void c
                .review("TOKEN_CREATE", {
                  label: text(f, "label"),
                  scope: text(f, "scope"),
                })
                .then((r) => navigate("/invest/review/" + r.id))
                .catch((e) => setError(message(e)));
            }}
          >
            <label>
              {tr("Token label")}
              <input name="label" maxLength={64} required />
            </label>
            <label>
              {tr("Read scope")}
              <select name="scope">
                <option>{tr("accounts:read")}</option>
                <option>{tr("transactions:read")}</option>
                <option>{tr("portfolio:read")}</option>
              </select>
            </label>
            <p className="ui-caption">
              {tr(
                "Expires after 30 days. Copy once after issuer authorization. Only a hash is stored.",
              )}
            </p>
            <button disabled={c.busy}>{tr("Review scoped API token")}</button>
          </form>
          {c.data.tokens.map((t) => (
            <article className="ui-mini-card" key={t.id}>
              <strong>
                {t.label} · {t.scope}
              </strong>
              <p>
                {t.revokedAt
                  ? tr("Revoked")
                  : tr("Expires {date}", {
                      date: new Date(t.expiresAt).toLocaleDateString(
                        formattingTag(),
                      ),
                    })}
              </p>
              {!t.revokedAt && (
                <button
                  className="secondary"
                  onClick={() =>
                    void c.command("TOKEN_REVOKE", { id: t.id }).catch(() => {})
                  }
                >
                  {tr("Revoke token")}
                </button>
              )}
            </article>
          ))}
          <p className="ui-code">
            {tr("GET /api/v1/consumer/integrations/accounts:read")}
            <br />
            {tr("Authorization: Bearer pb_test_…")}
          </p>
          <p className="ui-caption">
            {tr(
              "Tokens authorize this read endpoint only. They cannot authorize payments or trade commands.",
            )}
          </p>
        </Box>
      </div>
    </>
  );
}
type SettledPayment = {
  id: string;
  operationId: string | null;
  state: string;
  beneficiaryLabel: string;
  details: { amount: { minorUnits: string }; rail: string };
};
function LinkPayment({
  request,
}: {
  request: { id: string; amountMinor: string };
}) {
  const { client } = useSession(),
    c = useConsumer(),
    [payments, setPayments] = useState<SettledPayment[]>(),
    [error, setError] = useState("");
  if (!payments)
    return (
      <button
        className="secondary"
        onClick={() =>
          void client
            .GET("/api/v1/payments")
            .then(value)
            .then((all) =>
              setPayments(
                (all as unknown as SettledPayment[]).filter(
                  (p) =>
                    p.state === "SETTLED" &&
                    p.details.rail === "INTERNAL" &&
                    p.details.amount.minorUnits === request.amountMinor,
                ),
              ),
            )
            .catch((e) => setError(message(e)))
        }
      >
        {tr("I already paid this")}
      </button>
    );
  return (
    <div>
      {payments.length === 0 && (
        <p className="ui-caption">
          {tr("No settled internal payment of exactly {amount} was found.", {
            amount: amount(request.amountMinor),
          })}
        </p>
      )}
      {payments.map((p) => (
        <button
          key={p.id}
          className="secondary"
          onClick={() =>
            void c
              .command("REQUEST_MARK_PAID", {
                id: request.id,
                paymentId: p.operationId ?? p.id,
              })
              .catch((e) => setError(message(e)))
          }
        >
          {tr("Link payment to {recipient} ({reference})", {
            recipient: p.beneficiaryLabel,
            reference: short8(p.id),
          })}
        </button>
      ))}
      {error && <Alert>{error}</Alert>}
    </div>
  );
}
const short8 = (id: string) => id.slice(-8).toUpperCase();
function Favorites() {
  const c = useConsumer(),
    favorites = c.data.favorites ?? [];
  return (
    <Box title={tr("Favourite people")}>
      {favorites.length === 0 ? (
        <p className="ui-caption">{tr("No favourites yet.")}</p>
      ) : (
        <ul className="ui-chip-list" data-testid="favorites">
          {favorites.map((x) => (
            <li key={x.reference}>
              <strong>{x.label}</strong> <code>{x.reference}</code>{" "}
              <button
                className="secondary"
                onClick={() =>
                  void c
                    .command("FAVORITE_REMOVE", { reference: x.reference })
                    .catch(() => {})
                }
              >
                {tr("Remove {label}", { label: x.label })}
              </button>
            </li>
          ))}
        </ul>
      )}
      <CommandForm
        action="FAVORITE_SET"
        label={tr("Save favourite")}
        build={(f) => ({
          reference: text(f, "reference"),
          label: text(f, "label"),
        })}
      >
        <div className="ui-two">
          <label>
            {tr("Receiving reference")}
            <input name="reference" maxLength={100} required />
          </label>
          <label>
            {tr("Name")}
            <input name="label" maxLength={40} required />
          </label>
        </div>
      </CommandForm>
    </Box>
  );
}
export function MoneyRequests() {
  const c = useConsumer();
  return (
    <>
      <Favorites />
      <Box title={tr("Request or split an expense")}>
        <CommandForm
          action="REQUEST_MONEY"
          build={(f) => ({
            accountId: text(f, "accountId"),
            receivingReference: text(f, "reference"),
            amountMinor: minor(text(f, "amount")),
            memo: text(f, "memo"),
          })}
          label={tr("Send payment request")}
        >
          <AccountSelect />
          <label>
            {tr("Other person’s receiving reference")}
            <input
              name="reference"
              maxLength={100}
              list="favorite-references"
              required
            />
          </label>
          <FavoriteOptions />
          <div className="ui-two">
            <label>
              {tr("Their share (TST)")}
              <input name="amount" inputMode="decimal" required />
            </label>
            <label>
              {tr("Memo")}
              <input name="memo" maxLength={120} />
            </label>
          </div>
        </CommandForm>
        {c.data.requests.map((r) => (
          <article className="ui-mini-card" key={r.id}>
            <strong>
              {r.incoming ? tr("Incoming request") : tr("Your request")} ·{" "}
              {amount(r.amountMinor)}
            </strong>
            <p>
              {r.memo} · {enumCode(r.state)}
              {c.data.requestLinks?.[r.id]?.splitId ? " · part of a split" : ""}
            </p>
            {r.incoming && r.state === "REQUESTED" ? (
              <>
                <p className="ui-code">
                  {tr("Recipient receiving reference:")} {r.reference}
                </p>
                <p className="ui-caption">
                  {tr(
                    "Use Send money with this receiving reference and exact share. Payment requires its own quote and issuer authorization; a request is not a transfer.",
                  )}
                </p>
                <LinkPayment request={r} />
              </>
            ) : (
              !r.incoming &&
              r.state === "REQUESTED" && (
                <>
                  {r.reference && (
                    <details className="ui-qr-share">
                      <summary>{tr("Share this request as a QR code")}</summary>
                      <QrCode
                        payload={encodePaymentCode({
                          reference: r.reference,
                          amountMinor: r.amountMinor,
                          memo: r.memo || undefined,
                        })}
                        label={tr("QR code requesting {amount}", {
                          amount: amount(r.amountMinor),
                        })}
                      />
                      <p className="ui-caption">
                        {tr(
                          "The code carries your receiving reference, the amount and the memo. It cannot move money by itself.",
                        )}
                      </p>
                    </details>
                  )}
                  <button
                    className="secondary"
                    onClick={() =>
                      void c
                        .command("REQUEST_CANCEL", { id: r.id })
                        .catch(() => {})
                    }
                  >
                    {tr("Cancel request")}
                  </button>
                </>
              )
            )}
          </article>
        ))}
      </Box>
    </>
  );
}
