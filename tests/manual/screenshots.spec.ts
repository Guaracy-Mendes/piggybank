// Captures the screenshots of the pt-BR user manual (docs/manual/MANUAL.pt-BR.md) against the disposable browser
// fixture. Synthetic data only. Not part of CI: `make manual-screenshots`.
import {
  test,
  expect,
  type Browser,
  type BrowserContext,
  type Page,
} from "@playwright/test";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const offset = Number(process.env.BANK_BROWSER_PORT_OFFSET ?? 0);
const customer = `http://127.0.0.1:${4300 + offset}`,
  staff = `http://127.0.0.1:${4301 + offset}`;
const OUT = resolve("docs/manual/imagens");
const PASSWORD = "Synthetic-Local-123!";
const catalogs = [
  "apps/customer-web/src/locales/pt-BR.json",
  "apps/staff-web/src/locales/pt-BR.json",
  "packages/web-core/src/locales/enums.pt-BR.json",
].map((f) => JSON.parse(readFileSync(resolve(f), "utf8")));
/** The pt-BR label for an English source string; fails loudly so a renamed string is noticed. */
function pt(english: string): string {
  for (const c of catalogs) if (english in c) return c[english];
  throw new Error(`no pt-BR translation for ${JSON.stringify(english)}`);
}

async function settle(page: Page) {
  await page.waitForLoadState("networkidle").catch(() => undefined);
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(400);
}
async function shot(page: Page, file: string, maxHeight = 2400) {
  await settle(page);
  // Grow the viewport to the page (capped) instead of a full-page capture, so sticky 100vh sidebars render whole.
  const viewport = page.viewportSize()!;
  // A sidebar can be taller than short content (the workbench menu), so measure it too.
  const height = await page.evaluate(() =>
    Math.max(
      document.documentElement.scrollHeight,
      window.innerHeight,
      ...Array.from(document.querySelectorAll("nav")).map(
        (n) => n.getBoundingClientRect().top + n.scrollHeight + 120,
      ),
    ),
  );
  await page.setViewportSize({
    width: viewport.width,
    height: Math.ceil(Math.min(height, maxHeight)),
  });
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/${file}.png` });
  // Visible text, kept outside docs/, lets a reviewer scan the captures for untranslated copy.
  mkdirSync("test-results/manual-text", { recursive: true });
  writeFileSync(
    `test-results/manual-text/${file}.txt`,
    await page.evaluate(() => document.body.innerText),
  );
  await page.setViewportSize(viewport);
}
async function context(browser: Browser, mobile = false) {
  const ctx = await browser.newContext(
    mobile
      ? {
          viewport: { width: 390, height: 844 },
          deviceScaleFactor: 2,
          isMobile: true,
          hasTouch: true,
        }
      : {},
  );
  // Cookies ignore ports, so one pb_locale cookie covers both portals.
  await ctx.addCookies([{ name: "pb_locale", value: "pt-BR", url: customer }]);
  return ctx;
}
async function signIn(page: Page, user: string, workforce: boolean) {
  await page.goto(workforce ? staff : customer);
  await page
    .getByRole(workforce ? "link" : "button", {
      name: workforce ? pt("Sign in to operations") : pt("Sign in"),
      exact: !workforce,
    })
    .first()
    .click();
  await page.locator("#username").fill(user);
  await page.locator("#password").fill(PASSWORD);
  await page.locator("#kc-login").click();
  await page.waitForURL((workforce ? staff : customer) + "/**");
  await settle(page);
}
async function send(
  ctx: BrowserContext,
  path: string,
  data?: unknown,
  method = "POST",
  key?: string,
) {
  const csrf = (await ctx.cookies()).find(
    (c) => c.name === "pb_csrf_customer",
  )!.value;
  return ctx.request.fetch(customer + path, {
    method,
    data,
    headers: {
      Origin: customer,
      "X-CSRF-Token": csrf,
      ...(key ? { "Idempotency-Key": key } : {}),
    },
  });
}
/** Opens and activates a synthetic account through the public API (the same path the portal uses). */
async function openAccount(ctx: BrowserContext, label: string) {
  const products = await (
    await ctx.request.get(customer + "/api/v1/products")
  ).json();
  const p = products[0];
  let app = await (
    await send(
      ctx,
      "/api/v1/applications",
      { productVersionId: p.id, marketing: false },
      "POST",
      crypto.randomUUID(),
    )
  ).json();
  const path = "/api/v1/applications/" + app.id;
  await send(
    ctx,
    path + "/profile",
    {
      version: app.version,
      profile: {
        fullName: "Alice Sintética",
        dateOfBirth: "1990-01-01",
        email: label + "@example.invalid",
        residency: "SYNTHETIC",
        consentVersion: "synthetic-consent-v1",
        marketing: false,
      },
    },
    "PUT",
  );
  await send(ctx, path + "/evidence", {
    content: "Evidência sintética de identidade para o manual.",
  });
  const terms = await (
    await ctx.request.get(customer + `/api/v1/products/${p.id}/terms`)
  ).json();
  await send(ctx, path + "/terms", { termsId: terms.id });
  await send(ctx, path + "/submit", undefined, "POST", crypto.randomUUID());
  await expect
    .poll(
      async () => {
        app = await (await ctx.request.get(customer + path)).json();
        return app.state;
      },
      { timeout: 30000 },
    )
    .toBe("ACTIVE");
  return app.accountId as string;
}
function fund(account: string, minor: number) {
  const fixture = JSON.parse(
    readFileSync(resolve(".local/customer-browser-fixture.json"), "utf8"),
  );
  expect(fixture.database).toMatch(/^piggybank_http_test_[a-f0-9]{32}$/);
  execFileSync("podman", [
    "exec",
    "piggybank-postgres-1",
    "psql",
    "-U",
    "dev_admin",
    "-d",
    fixture.database,
    "-v",
    "ON_ERROR_STOP=1",
    "-c",
    `SELECT * FROM core.fund_synthetic('${crypto.randomUUID()}','${account}','4f1a780b-3e31-48ef-a294-000000000003',${minor})`,
  ]);
}
async function authorize(page: Page, user: string, prefix: string) {
  await shot(page, `${prefix}-a-revisar`);
  await page
    .getByRole("link", { name: pt("Confirm identity to authorize →") })
    .click();
  await expect(page.locator("#password")).toBeVisible();
  await shot(page, `${prefix}-b-confirmar-identidade`);
  const username = page.locator("#username");
  if ((await username.isVisible()) && (await username.isEditable()))
    await username.fill(user);
  await page.locator("#password").fill(PASSWORD);
  await page.locator("#kc-login").click();
  await page.waitForURL(customer + "/**");
  await settle(page);
  await shot(page, `${prefix}-c-enviar`);
  await page
    .getByRole("button", {
      name: pt("Submit approved instruction"),
      exact: true,
    })
    .click();
  await expect(
    page.getByRole("heading", { name: pt("Instruction receipt"), exact: true }),
  ).toBeVisible();
  await shot(page, `${prefix}-d-comprovante`);
}

test.describe.configure({ mode: "serial" });

test("manual pt-BR: portal do cliente e central de operações", async ({
  browser,
}) => {
  mkdirSync(OUT, { recursive: true });

  // 1. Acesso: página inicial, login no emissor de identidade.
  const anon = await context(browser);
  const welcome = await anon.newPage();
  await welcome.goto(customer);
  await shot(welcome, "01-cliente-boas-vindas");
  await welcome
    .getByRole("button", { name: pt("Sign in"), exact: true })
    .first()
    .click();
  await expect(welcome.locator("#username")).toBeVisible();
  await shot(welcome, "02-cliente-login");
  await anon.close();

  // 2. Cliente: Alice com uma conta ativa e saldo sintético.
  const ctx = await context(browser);
  const page = await ctx.newPage();
  await signIn(page, "alice", false);
  await page.goto(customer + "/#/home");
  await expect(
    page.getByRole("button", { name: pt("Open an account") }),
  ).toBeVisible();
  await shot(page, "03-cliente-primeiro-acesso");
  await page.getByRole("button", { name: pt("Open an account") }).click();
  await shot(page, "04-cliente-abrir-conta");
  const account = await openAccount(ctx, "alice.manual");
  fund(account, 500000);
  await page.goto(customer + "/#/home");
  await page.reload();
  await expect(
    page.getByRole("heading", { name: /Que bom ver você/ }),
  ).toBeVisible();

  // Cofre, orçamento e corretora: geram dados para as telas seguintes.
  await page.goto(customer + "/#/save/new");
  await page
    .getByLabel(pt("Vault name"), { exact: true })
    .fill("Reserva de emergência");
  await page.getByLabel(pt("Target amount (TST)")).fill("1000.00");
  await shot(page, "11-poupar-novo-cofre");
  await page
    .getByRole("button", { name: pt("Create vault"), exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "✦ Reserva de emergência", exact: true }),
  ).toBeVisible();
  await page.getByLabel(pt("Amount (TST)"), { exact: true }).fill("150.00");
  await page.getByRole("button", { name: pt("Submit vault transfer") }).click();
  await settle(page);
  await shot(page, "12-poupar-cofre");

  await page.goto(customer + "/#/spend");
  await page.getByRole("button", { name: pt("Budgets"), exact: true }).click();
  await page.getByLabel(pt("Monthly limit (TST)")).fill("800.00");
  await page
    .getByRole("button", { name: pt("Save changes"), exact: true })
    .click();
  await settle(page);
  await shot(page, "15-gastar-orcamentos");

  await page.goto(customer + "/#/invest");
  await shot(page, "17-investir-abrir-corretora");
  await page
    .getByRole("checkbox", { name: /Aceito os termos da corretora sintética/ })
    .check();
  await page
    .getByRole("button", { name: pt("Open simulated brokerage") })
    .click();
  await page.getByLabel(pt("Transfer amount (TST)")).fill("1000.00");
  await page.getByRole("button", { name: pt("Continue transfer") }).click();
  await settle(page);
  await page.goto(customer + "/#/invest/trade/AAPL");
  await page.getByLabel(pt("Trade amount (TST)")).fill("250.00");
  await shot(page, "19-investir-ordem");
  await page
    .getByRole("button", { name: pt("Review order"), exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: pt("Review & authorize"), exact: true }),
  ).toBeVisible();
  await authorize(page, "alice", "20-autorizar");

  // Todas as seções do portal do cliente.
  const sections: [string, string][] = [
    ["home", "10-inicio"],
    ["save", "13-poupar"],
    ["save/interest", "13a-poupar-rendimento"],
    ["save/milestones", "13b-poupar-conquistas"],
    ["spend", "14-gastar"],
    ["spend/activity", "16-gastar-atividade"],
    ["invest", "18-investir"],
    ["invest/asset/AAPL", "18a-investir-ativo"],
    ["invest/automate", "18b-investir-automatizar"],
    ["invest/watchlist", "18c-investir-favoritos"],
    ["wallet", "21-carteira"],
    ["accounts", "22-contas"],
    ["payments", "23-pagamentos"],
    ["documents", "24-documentos"],
    ["applications", "25-solicitacoes"],
    ["profile", "27-perfil"],
    ["sharing", "28-compartilhamento"],
    ["preferences", "29-preferencias"],
    ["notifications", "30-notificacoes"],
    ["support", "31-ajuda"],
  ];
  for (const [route, file] of sections) {
    await page.goto(`${customer}/#/${route}`);
    await shot(page, file);
  }
  await ctx.close();

  // Celular.
  const phone = await context(browser, true);
  const mobile = await phone.newPage();
  await signIn(mobile, "alice", false);
  await mobile.goto(customer + "/#/home");
  await shot(mobile, "32-celular-inicio", 1400);
  await mobile.goto(customer + "/#/save");
  await shot(mobile, "33-celular-poupar", 1400);
  await phone.close();

  // 3. Central de operações: tela inicial e as áreas que cada perfil enxerga.
  const staffAnon = await context(browser);
  const front = await staffAnon.newPage();
  await front.goto(staff);
  await shot(front, "40-operacoes-boas-vindas");
  await staffAnon.close();

  const seen = new Set<string>();
  let n = 41;
  for (const user of ["reviewer", "approver", "security"]) {
    const sctx = await context(browser);
    const sp = await sctx.newPage();
    await signIn(sp, user, true);
    await shot(sp, `${n++}-operacoes-inicio-${user}`);
    const links: string[] = await sp
      .getByRole("navigation", { name: pt("Operations navigation") })
      .getByRole("link")
      .evaluateAll((as) => as.map((a) => a.getAttribute("href") ?? ""));
    for (const href of links) {
      if (!href.startsWith("#/") || href === "#/" || seen.has(href)) continue;
      seen.add(href);
      const file = `${n++}-operacoes-${href.slice(2).replace(/[^a-z0-9]+/g, "-")}`;
      await sp.goto(staff + "/" + href);
      await shot(sp, file);
    }
    await sctx.close();
  }
});
