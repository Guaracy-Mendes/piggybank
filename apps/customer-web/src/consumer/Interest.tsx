import { formattingTag, t as tr } from "@piggybank/web-core";
import { useState } from "react";
import { useConsumer } from "./context";
import { Box, Head, Progress } from "./components";
import {
  amount,
  percent,
  type RateComponent,
  type Savings,
  type SavingsWeek,
} from "./model";

/* UI-14 local template: savings interest under user-approved synthetic rules (schema 80). Every figure is read from
   native Core receipts; this page only explains them. */
const monthName = (month: string) =>
  new Date(month.slice(0, 7) + "-01T00:00:00Z").toLocaleString(
    formattingTag(),
    {
      month: "long",
      year: "numeric",
      timeZone: "UTC",
    },
  );
const fmt = (day: string) =>
  new Date(day + "T00:00:00Z").toLocaleDateString(formattingTag(), {
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });

function Component({ c, s }: { c: RateComponent; s: Savings }) {
  if (c.code === "BASE")
    return (
      <li>
        <strong>{tr("Base rate {rate}", { rate: percent(c.bps) })}</strong>
        <span className="ui-caption"> {tr("· on your own vaults")}</span>
      </li>
    );
  if (c.code === "SAVING_STREAK")
    return (
      <li data-applied={c.applied}>
        <strong>
          {tr("Saving streak +{rate}", { rate: percent(c.bps) })}{" "}
          {c.applied ? "✓" : "—"}
        </strong>
        <span className="ui-caption">
          {" "}
          ·{" "}
          {c.applied
            ? tr("you saved in every week of {month}", {
                month: monthName(c.basisMonth!),
              })
            : tr("not earned: {month} had a week without saving", {
                month: monthName(c.basisMonth!),
              })}
        </span>
      </li>
    );
  const open = !c.firstMonth
    ? tr("starts after your first account opens")
    : c.applied
      ? tr("applies through {month}", { month: monthName(c.lastMonth!) })
      : s.rate.month < c.firstMonth
        ? tr("starts {month}, your first full month", {
            month: monthName(c.firstMonth),
          })
        : tr("ended {month}", { month: monthName(c.lastMonth!) });
  return (
    <li data-applied={c.applied}>
      <strong>
        {tr("New customer +{rate}", { rate: percent(c.bps) })}{" "}
        {c.applied ? "✓" : "—"}
      </strong>
      <span className="ui-caption"> · {open}</span>
    </li>
  );
}

function Weeks({ weeks }: { weeks: SavingsWeek[] }) {
  const label: Record<SavingsWeek["state"], string> = {
    SAVED: tr("saved"),
    MISSED: tr("missed"),
    OPEN: tr("this week"),
    UPCOMING: tr("upcoming"),
  };
  return (
    <ol className="ui-weeks" aria-label={tr("Saving weeks this month")}>
      {weeks.map((w) => (
        <li key={w.from} data-state={w.state}>
          <span>
            {fmt(w.from)}–{fmt(w.to)}
          </span>
          <strong>{label[w.state]}</strong>
        </li>
      ))}
    </ol>
  );
}

function Join({ s }: { s: Savings }) {
  const c = useConsumer(),
    [agreed, setAgreed] = useState(false);
  return (
    <Box className="ui-hero" title={s.program.title}>
      <p className="ui-kicker">{tr("SYNTHETIC EVALUATION")}</p>
      <div className="ui-number">{s.program.baseApyPercent}% APY</div>
      <p>
        {tr(
          "Your vaults earn {base} a year, up to {max} ({maxApy}% APY) with boosts.",
          {
            base: percent(s.program.baseRateBps),
            max: percent(s.program.maxRateBps),
            maxApy: s.program.maxApyPercent,
          },
        )}
      </p>
      <ul className="ui-terms">
        {s.program.terms.map((t) => (
          <li key={t}>{t}</li>
        ))}
      </ul>
      {s.enrollment && !s.enrollment.active ? (
        <p>
          {tr(
            "You left the program on {date}. Interest accrued through the day before and is credited after each month closes.",
            { date: s.enrollment.leftOn },
          )}
        </p>
      ) : s.canJoin ? (
        <form
          className="ui-form"
          onSubmit={(e) => {
            e.preventDefault();
            void c
              .command("SAVINGS_JOIN", {
                digest: s.program.digest,
                accepted: true,
              })
              .then(() =>
                c.notify(tr("You joined. Your vaults now earn interest.")),
              )
              .catch(() => {});
          }}
        >
          <label className="ui-checkbox">
            <input
              type="checkbox"
              checked={agreed}
              onChange={(e) => setAgreed(e.target.checked)}
            />
            I agree to these synthetic savings interest terms (version{" "}
            {s.program.version})
          </label>
          <button type="submit" disabled={!agreed || c.busy}>
            {tr("Join and start earning")}
          </button>
        </form>
      ) : (
        <p>
          {tr("Open an account first.")}{" "}
          <a href="#/catalog">{tr("See accounts →")}</a>
        </p>
      )}
    </Box>
  );
}

function Rate({ s }: { s: Savings }) {
  const r = s.rate,
    mtd = s.monthToDate;
  return (
    <Box className="ui-hero">
      <p className="ui-kicker">
        {tr("YOUR RATE IN {month}", {
          month: monthName(r.month).toUpperCase(),
        })}
      </p>
      <div className="ui-number">{r.apyPercent}% APY</div>
      <p>
        {tr("{rate} a year on your vaults, credited monthly.", {
          rate: percent(r.totalBps),
        })}
      </p>
      <ul className="ui-rate-parts" aria-label={tr("Rate breakdown")}>
        {r.components.map((x) => (
          <Component key={x.code} c={x} s={s} />
        ))}
      </ul>
      {r.uncappedBps > r.capBps && (
        <p className="ui-caption">
          {tr("Boosts are capped at {cap} in total.", {
            cap: percent(r.capBps),
          })}
        </p>
      )}
      {mtd && (
        <p>
          {tr("Accrued so far this month:")}{" "}
          <strong>{amount(mtd.totalMinor)}</strong>{" "}
          <span className="ui-caption">
            {tr("(estimate through {day}; credited after {month} closes)", {
              day: mtd.to < mtd.from ? tr("today") : mtd.to,
              month: monthName(r.month),
            })}
          </span>
        </p>
      )}
      <p className="ui-caption">
        {tr(
          "Interest applies to at most {cap} across your own vaults, oldest vault first.",
          { cap: amount(s.program.balanceCapMinor) },
        )}
      </p>
    </Box>
  );
}

function Challenge({ s }: { s: Savings }) {
  const c = useConsumer(),
    own = c.data.vaults.filter((v) => v.isOwner),
    ch = s.challenge,
    p = s.program.challenge;
  const name = (id: string) =>
    c.data.vaults.find((v) => v.id === id)?.name ?? tr("your vault");
  return (
    <Box title={tr("One-off challenge")}>
      <p>
        {tr(
          "Save {target} into one vault within {days} days and receive a {bonus} bonus in that vault.",
          {
            target: amount(p.targetMinor),
            days: p.days,
            bonus: amount(p.bonusMinor),
          },
        )}
      </p>
      {!ch ? (
        own.length ? (
          <form
            className="ui-form"
            onSubmit={(e) => {
              e.preventDefault();
              const vaultId = String(
                new FormData(e.currentTarget).get("vaultId"),
              );
              void c
                .command("SAVINGS_CHALLENGE", { vaultId })
                .then(() =>
                  c.notify(tr("Challenge started. You have 30 days.")),
                )
                .catch(() => {});
            }}
          >
            <label>
              {tr("Challenge vault")}
              <select name="vaultId">
                {own.map((v) => (
                  <option key={v.id} value={v.id}>
                    {v.name}
                  </option>
                ))}
              </select>
            </label>
            <button type="submit" disabled={c.busy}>
              {tr("Start challenge")}
            </button>
            <p className="ui-caption">
              {tr("You can take this challenge once.")}
            </p>
          </form>
        ) : (
          <a href="#/save/new">{tr("Create a vault to start →")}</a>
        )
      ) : (
        <>
          <p>
            <strong>{name(ch.vaultId)}</strong> ·{" "}
            {tr("{progress} of {target}", {
              progress: amount(ch.progressMinor),
              target: amount(ch.targetMinor),
            })}{" "}
            ·{" "}
            {ch.state === "ACTIVE"
              ? tr("ends {date}", { date: ch.endsOn })
              : ch.state === "COMPLETED"
                ? tr("completed {date}; {bonus} bonus added", {
                    date: ch.completedOn,
                    bonus: amount(ch.bonusMinor),
                  })
                : tr("ended {date} without reaching the target", {
                    date: ch.endsOn,
                  })}
          </p>
          <Progress
            value={ch.progressMinor}
            max={ch.targetMinor}
            label={tr("Challenge progress")}
          />
        </>
      )}
    </Box>
  );
}

function Referral({ s }: { s: Savings }) {
  const c = useConsumer(),
    r = s.referral,
    p = s.program.referral;
  const outcome: Record<string, string> = {
    PAID: tr("you received {bonus}", { bonus: amount(p.bonusMinor) }),
    ANNUAL_LIMIT: tr("no bonus for you: annual limit reached"),
    NO_ACTIVE_ACCOUNT: tr("no bonus for you: no active account"),
  };
  return (
    <Box title={tr("Refer a friend")}>
      <p>
        {tr(
          "When someone uses your code within {claimDays} days of opening their first account and keeps at least {fund} in their accounts for {holdDays} days, you each receive {bonus}.",
          {
            claimDays: p.claimWithinDays,
            fund: amount(p.fundMinor),
            holdDays: p.holdDays,
            bonus: amount(p.bonusMinor),
          },
        )}
      </p>
      {r.code ? (
        <>
          <p className="ui-kicker">{tr("YOUR CODE")}</p>
          <p className="ui-referral-code" data-testid="referral-code">
            {r.code}
          </p>
          <p className="ui-caption">
            {tr("{paid} of {max} paid referrals this year.", {
              paid: r.paidThisYear,
              max: r.maxPaidPerYear,
            })}
          </p>
        </>
      ) : (
        <p className="ui-caption">
          {tr("Join the program to get a referral code.")}
        </p>
      )}
      {r.referrals.length > 0 && (
        <ul aria-label={tr("Your referrals")}>
          {r.referrals.map((x) => (
            <li key={x.id}>
              {tr("Code used {date}", { date: x.claimedOn })} ·{" "}
              {x.state === "PENDING"
                ? tr("waiting for the 30-day balance")
                : x.state === "EXPIRED"
                  ? tr("expired")
                  : tr("qualified {date}; {outcome}", {
                      date: x.qualifiedOn ?? "",
                      outcome: outcome[x.yourBonus ?? ""] ?? "",
                    })}
            </li>
          ))}
        </ul>
      )}
      {r.claimed ? (
        <p>
          {tr("You used a referral code on {date}.", {
            date: r.claimed.claimedOn,
          })}{" "}
          {r.claimed.state === "PAID"
            ? tr("Your {bonus} bonus was paid on {date}.", {
                bonus: amount(p.bonusMinor),
                date: r.claimed.qualifiedOn ?? "",
              })
            : r.claimed.state === "EXPIRED"
              ? tr("It expired.")
              : r.claimed.holdUntil
                ? tr("Keep at least {fund} in your accounts through {date}.", {
                    fund: amount(p.fundMinor),
                    date: r.claimed.holdUntil,
                  })
                : tr(
                    "Open your first account and keep the minimum balance for 30 days.",
                  )}
        </p>
      ) : (
        r.canClaim && (
          <form
            className="ui-form"
            onSubmit={(e) => {
              e.preventDefault();
              const code = String(new FormData(e.currentTarget).get("code"));
              void c
                .command("REFERRAL_CLAIM", { code })
                .then(() => c.notify(tr("Referral code saved.")))
                .catch(() => {});
            }}
          >
            <label>
              {tr("Were you referred? Enter the code")}
              <input
                name="code"
                placeholder={tr("PB1A2B3C4D")}
                required
                maxLength={12}
              />
            </label>
            <button type="submit" disabled={c.busy}>
              {tr("Use referral code")}
            </button>
            {r.claimUntil && (
              <p className="ui-caption">
                {tr("Codes can be entered until {date}.", {
                  date: r.claimUntil,
                })}
              </p>
            )}
          </form>
        )
      )}
    </Box>
  );
}

function Leave() {
  const c = useConsumer(),
    [sure, setSure] = useState(false);
  return (
    <details className="ui-leave">
      <summary>{tr("Leave the savings interest program")}</summary>
      <p>
        {tr(
          "Interest accrues until the day before you leave and is credited after the month closes. Leaving is final for this program version.",
        )}
      </p>
      <label className="ui-checkbox">
        <input
          type="checkbox"
          checked={sure}
          onChange={(e) => setSure(e.target.checked)}
        />
        {tr("I understand that leaving is final")}
      </label>
      <button
        className="secondary"
        disabled={!sure || c.busy}
        onClick={() =>
          void c
            .command("SAVINGS_LEAVE", { confirm: true })
            .then(() => c.notify(tr("You left the savings interest program.")))
            .catch(() => {})
        }
      >
        {tr("Leave program")}
      </button>
    </details>
  );
}

export function SavingsInterest() {
  const c = useConsumer(),
    s = c.data.savings;
  const head = (
    <Head
      title={tr("Interest & boosts")}
      sub={tr("Your vaults earn interest under approved synthetic rules.")}
    >
      <a className="text-link" href="#/save">
        {tr("← Savings")}
      </a>
    </Head>
  );
  if (!s)
    return (
      <>
        {head}
        <Box>
          <p>
            {tr(
              "Savings interest becomes available after you open an account.",
            )}
          </p>
        </Box>
      </>
    );
  const active = !!s.enrollment?.active;
  return (
    <>
      {head}
      <div className="ui-grid">
        {active ? <Rate s={s} /> : <Join s={s} />}
        {active && (
          <Box title={tr("Next month's streak boost")}>
            <p>
              {tr(
                "Save into any vault in every week below to earn +{rate} next month.",
                {
                  rate: percent(
                    s.rate.components.find((x) => x.code === "SAVING_STREAK")
                      ?.bps ?? 0,
                  ),
                },
              )}
            </p>
            <Weeks weeks={s.streakWeeks} />
          </Box>
        )}
      </div>
      {s.enrollment && (
        <Box title={tr("Interest by month")}>
          <p className="ui-kicker">{tr("LIFETIME SAVINGS INTEREST")}</p>
          <div className="ui-number">{amount(s.lifetimeInterestMinor)}</div>
          {s.months.length ? (
            <div className="ui-table-scroll">
              <table>
                <caption className="ui-caption">
                  {tr(
                    "Each month is finalized once after it closes and credited into your vaults.",
                  )}
                </caption>
                <thead>
                  <tr>
                    <th scope="col">{tr("Month")}</th>
                    <th scope="col">{tr("Rate")}</th>
                    <th scope="col">{tr("Interest")}</th>
                  </tr>
                </thead>
                <tbody>
                  {s.months.map((m) => (
                    <tr key={m.month}>
                      <td>{monthName(m.month)}</td>
                      <td>
                        {tr("{rate} ({apy}% APY)", {
                          rate: percent(m.rateBps),
                          apy: m.apyPercent,
                        })}
                      </td>
                      <td>{amount(m.totalMinor)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <p className="ui-caption">
              {tr("Your first month is credited after {month} closes.", {
                month: monthName(s.rate.month),
              })}
            </p>
          )}
        </Box>
      )}
      <div className="ui-grid">
        {active && <Challenge s={s} />}
        <Referral s={s} />
      </div>
      {active && <Leave />}
      <p className="ui-caption">{s.program.decision}</p>
    </>
  );
}
