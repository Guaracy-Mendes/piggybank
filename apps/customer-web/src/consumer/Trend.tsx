import { formattingTag, t } from "@piggybank/web-core";
import { useState } from "react";
import { Allocation, Box, categoryName, colors } from "./components";
import { amount, type TrendMerchant, type TrendMonth } from "./model";

// UI-18: six months of native spending with month and category drilldown. One series, so no legend: the title
// names it. Bars use the validated --chart-bar token (light #127d55 on white, dark #38a676 on the dark surface).
const W = 600,
  H = 220,
  TOP = 26,
  BOTTOM = 190,
  LEFT = 56,
  BAR = 24;

const monthName = (m: string, style: "short" | "long" = "short") =>
  new Date(m + "T00:00:00Z").toLocaleString(formattingTag(), {
    month: style,
    ...(style === "long" ? { year: "numeric" } : {}),
    timeZone: "UTC",
  });

function spentIn(month: TrendMonth, category: string): bigint {
  if (category === "All") return BigInt(month.spentMinor);
  const c = month.categories.find((x) => x.category === category);
  return c ? BigInt(c.spentMinor) : 0n;
}

/** Clean axis maximum in whole TST: 1, 2 or 5 times a power of ten, so three ticks read as round numbers. */
function niceMax(maxMinor: bigint): number {
  const major = Math.max(1, Math.ceil(Number(maxMinor) / 100));
  const power = 10 ** Math.floor(Math.log10(major));
  for (const step of [1, 2, 5, 10])
    if (step * power >= major) return step * power;
  return 10 * power;
}

const tick = (n: number) =>
  n >= 10000 ? `${n / 1000}K` : n.toLocaleString(formattingTag());

function merchantsFor(month: TrendMonth, category: string): TrendMerchant[] {
  const rows =
    category === "All"
      ? month.categories.flatMap((c) => c.merchants ?? [])
      : (month.categories.find((c) => c.category === category)?.merchants ??
        []);
  const merged = new Map<string, TrendMerchant>();
  for (const m of rows) {
    const old = merged.get(m.name);
    merged.set(
      m.name,
      old
        ? {
            name: m.name,
            spentMinor: (
              BigInt(old.spentMinor) + BigInt(m.spentMinor)
            ).toString(),
            visits: old.visits + m.visits,
          }
        : m,
    );
  }
  return [...merged.values()]
    .sort((a, b) =>
      BigInt(b.spentMinor) > BigInt(a.spentMinor)
        ? 1
        : BigInt(b.spentMinor) < BigInt(a.spentMinor)
          ? -1
          : a.name.localeCompare(b.name),
    )
    .slice(0, 8);
}

export function SpendingTrend({ trend }: { trend: TrendMonth[] }) {
  const [category, setCategory] = useState("All"),
    [selected, setSelected] = useState(trend.length - 1),
    [hover, setHover] = useState<number>();
  const categories = [
    ...new Set(trend.flatMap((m) => m.categories.map((c) => c.category))),
  ].sort();
  // Colour follows the category, never its rank in one month: the five largest six-month categories keep fixed
  // slots, everything else folds into "Other" (slot 6), so no hue is ever cycled.
  const total = (c: string) => trend.reduce((n, m) => n + spentIn(m, c), 0n);
  const order = [...categories].sort((a, b) =>
    total(b) > total(a) ? 1 : total(b) < total(a) ? -1 : a.localeCompare(b),
  );
  const named = order.slice(0, 5);
  const values = trend.map((m) => spentIn(m, category)),
    max = values.reduce((a, b) => (a > b ? a : b), 0n),
    top = niceMax(max),
    y = (minor: bigint) =>
      BOTTOM - ((BOTTOM - TOP) * Number(minor)) / (top * 100),
    slot = (W - LEFT) / trend.length,
    month = trend[selected],
    shown = hover ?? selected;
  if (!trend.length) return null;
  const change = (i: number) => (i === 0 ? null : values[i] - values[i - 1]);
  const empty = max === 0n;
  return (
    <section className="ui-card ui-trend" aria-labelledby="trend-title">
      <div className="spread ui-trend-head">
        <div>
          <h2 id="trend-title">{t("Spending over 6 months")}</h2>
          <p className="ui-caption">
            {t(
              "{category} · native bank movements per UTC month; select a month for its breakdown",
              { category: category === "All" ? t("All categories") : category },
            )}
          </p>
        </div>
        <label className="ui-trend-filter">
          {t("Category")}
          <select
            value={category}
            onChange={(e) => setCategory(e.target.value)}
          >
            <option value="All">{t("All categories")}</option>
            {categories.map((c) => (
              <option key={c} value={c}>
                {categoryName(c)}
              </option>
            ))}
          </select>
        </label>
      </div>
      {empty ? (
        <p className="ui-caption" data-testid="trend-empty">
          {category === "All"
            ? t("Your six-month trend appears after posted purchases.")
            : t(
                "Your six-month trend appears after posted purchases in {category}.",
                { category },
              )}
        </p>
      ) : (
        <div className="ui-trend-plot">
          <svg
            className="ui-trend-chart"
            viewBox={`0 0 ${W} ${H}`}
            role="group"
            aria-label={t("Monthly spending, {category}", {
              category: category === "All" ? t("all categories") : category,
            })}
            onPointerLeave={() => setHover(undefined)}
          >
            {[0, 0.5, 1].map((f) => {
              const value = top * f,
                at = BOTTOM - (BOTTOM - TOP) * f;
              return (
                <g key={f} className="ui-trend-grid">
                  <path d={`M${LEFT} ${at}H${W}`} />
                  <text x={LEFT - 8} y={at + 4} textAnchor="end">
                    {tick(value)}
                  </text>
                </g>
              );
            })}
            {trend.map((m, i) => {
              const x = LEFT + slot * i + slot / 2,
                top_ = y(values[i]),
                height = BOTTOM - top_,
                r = Math.min(4, height);
              const path =
                height <= 0
                  ? ""
                  : `M${x - BAR / 2} ${BOTTOM}V${top_ + r}Q${x - BAR / 2} ${top_} ${x - BAR / 2 + r} ${top_}H${x + BAR / 2 - r}Q${x + BAR / 2} ${top_} ${x + BAR / 2} ${top_ + r}V${BOTTOM}Z`;
              return (
                <g
                  key={m.month}
                  className={
                    "ui-trend-bar" +
                    (i === selected ? " selected" : "") +
                    (i === hover ? " hover" : "")
                  }
                  role="button"
                  tabIndex={0}
                  aria-pressed={i === selected}
                  aria-label={t("{month}: {amount} spent", {
                    month: monthName(m.month, "long"),
                    amount: amount(values[i]),
                  })}
                  onClick={() => setSelected(i)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      setSelected(i);
                    }
                    if (e.key === "ArrowLeft" && i > 0)
                      (
                        e.currentTarget.previousElementSibling as SVGGElement
                      )?.focus();
                    if (e.key === "ArrowRight" && i < trend.length - 1)
                      (
                        e.currentTarget.nextElementSibling as SVGGElement
                      )?.focus();
                  }}
                  onPointerEnter={() => setHover(i)}
                  onFocus={() => setHover(i)}
                  onBlur={() => setHover(undefined)}
                >
                  <rect
                    className="ui-trend-hit"
                    x={LEFT + slot * i}
                    y={TOP - 20}
                    width={slot}
                    height={BOTTOM - TOP + 44}
                  />
                  {path && <path className="ui-trend-mark" d={path} />}
                  {i === selected && values[i] > 0n && (
                    <text
                      className="ui-trend-value"
                      x={x}
                      y={top_ - 8}
                      textAnchor="middle"
                    >
                      {amount(values[i])}
                    </text>
                  )}
                  <text
                    className="ui-trend-month"
                    x={x}
                    y={BOTTOM + 20}
                    textAnchor="middle"
                  >
                    {monthName(m.month)}
                  </text>
                </g>
              );
            })}
            <path className="ui-trend-axis" d={`M${LEFT} ${BOTTOM}H${W}`} />
          </svg>
          <p className="ui-trend-readout" role="status" aria-live="polite">
            <strong>{amount(values[shown])}</strong>{" "}
            <span>
              {monthName(trend[shown].month, "long")}
              {change(shown) !== null &&
                " · " +
                  t("{change} vs {month}", {
                    change:
                      (change(shown)! >= 0n ? "+" : "") +
                      amount(change(shown)!),
                    month: monthName(trend[shown - 1].month),
                  })}
            </span>
          </p>
        </div>
      )}
      <details className="ui-trend-table">
        <summary>{t("Show as table")}</summary>
        <div className="ui-table-scroll">
          <table className="ui-table">
            <caption className="visually-hidden">
              {t("Monthly spending and income")}
            </caption>
            <thead>
              <tr>
                <th scope="col">{t("Month")}</th>
                <th scope="col">
                  {category === "All"
                    ? t("Spent")
                    : t("Spent · {category}", { category })}
                </th>
                <th scope="col">{t("Income")}</th>
              </tr>
            </thead>
            <tbody>
              {trend.map((m, i) => (
                <tr key={m.month}>
                  <th scope="row">{monthName(m.month, "long")}</th>
                  <td>{amount(values[i])}</td>
                  <td>{amount(m.incomeMinor)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
      <MonthBreakdown
        month={month}
        category={category}
        choose={setCategory}
        named={named}
      />
    </section>
  );
}

function MonthBreakdown({
  month,
  category,
  choose,
  named,
}: {
  month: TrendMonth;
  category: string;
  choose: (c: string) => void;
  named: string[];
}) {
  const merchants = merchantsFor(month, category);
  const other = month.categories
    .filter((c) => !named.includes(c.category))
    .reduce((n, c) => n + BigInt(c.spentMinor), 0n);
  const slices = [
    ...named.flatMap((name, i) => {
      const c = month.categories.find((x) => x.category === name);
      return c ? [{ name, value: BigInt(c.spentMinor), color: colors[i] }] : [];
    }),
    ...(other > 0n
      ? [{ name: t("Other"), value: other, color: colors[5] }]
      : []),
  ];
  return (
    <div
      className="ui-grid two ui-trend-breakdown"
      data-testid="trend-breakdown"
    >
      <Box
        title={t("{month} by category", {
          month: monthName(month.month, "long"),
        })}
      >
        {month.categories.length ? (
          <>
            <Allocation label={t("Spent")} items={slices} />
            <div
              className="ui-trend-chips"
              role="group"
              aria-label={t("Show one category")}
            >
              {month.categories.map((c) => (
                <button
                  key={c.category}
                  className="secondary"
                  aria-pressed={category === c.category}
                  onClick={() =>
                    choose(category === c.category ? "All" : c.category)
                  }
                >
                  {categoryName(c.category)}
                </button>
              ))}
            </div>
          </>
        ) : (
          <p className="ui-caption">{t("No spending in this month.")}</p>
        )}
      </Box>
      <Box
        title={
          category === "All"
            ? t("Top merchants")
            : t("Top merchants · {category}", { category })
        }
      >
        {merchants.map((m) => (
          <div className="ui-click-row" key={m.name}>
            <span>
              {m.name}
              <small className="ui-caption">
                {" · " + t("{count} movement(s)", { count: m.visits })}
              </small>
            </span>
            <strong>{amount(m.spentMinor)}</strong>
          </div>
        ))}
        {!merchants.length && (
          <p className="ui-caption">
            {t("No merchant spending in this selection.")}
          </p>
        )}
        <p className="ui-caption">
          {t("Income {income} · spent {spent} in {month}", {
            income: amount(month.incomeMinor),
            spent: amount(month.spentMinor),
            month: monthName(month.month, "long"),
          })}
        </p>
      </Box>
    </div>
  );
}
