// Browser check for the local kind deployment (ADR 0003, P7). Runs against the cluster's loopback NodePorts after
// `make kind-up`: sign-in through iam-service and Keycloak, the server-rendered portal documents, an account opened
// across the onboarding, ledger and controls services (activated by their workers through RabbitMQ), and a staff
// sign-in on the workforce channel.
import {
  test,
  expect,
  type Browser,
  type BrowserContext,
} from "@playwright/test";

const customer = "http://127.0.0.1:4300",
  staff = "http://127.0.0.1:4301";

async function login(browser: Browser, user: string, workforce = false) {
  const context = await browser.newContext();
  const page = await context.newPage();
  await page.goto(workforce ? staff : customer);
  await page
    .getByRole(workforce ? "link" : "button", {
      name: workforce ? /Sign in to operations/ : /Sign in/,
    })
    .click();
  await page.locator("#username").fill(user);
  await page.locator("#password").fill("Synthetic-Local-123!");
  await page.locator("#kc-login").click();
  await page.waitForURL((workforce ? staff : customer) + "/**");
  return { context, page };
}

async function send(
  context: BrowserContext,
  path: string,
  data?: unknown,
  method = "POST",
  key?: string,
) {
  const csrf = (await context.cookies()).find(
    (c) => c.name === "pb_csrf_customer",
  )!.value;
  return context.request.fetch(customer + path, {
    method,
    data,
    headers: {
      Origin: customer,
      "X-CSRF-Token": csrf,
      ...(key ? { "Idempotency-Key": key } : {}),
    },
  });
}

test("customer signs in, gets a server-rendered portal and opens an account", async ({
  browser,
}) => {
  const { context, page } = await login(browser, "alice");
  const me = await context.request.get(customer + "/auth/customer/me");
  expect(me.status()).toBe(200);
  expect(me.headers()["x-bff"]).toBe("customer");

  // The portal root is rendered by the customer BFF's pod-local SSR renderer, with the session for hydration.
  const document = await context.request.get(customer + "/", {
    headers: { Accept: "text/html", "Accept-Language": "en" },
  });
  expect(document.status()).toBe(200);
  const html = await document.text();
  expect(html).toContain('data-ssr="1"');
  expect(html).toContain("window.__PB_SSR__");
  expect(html).toContain('<html lang="en"');

  const products = await (
    await context.request.get(customer + "/api/v1/products")
  ).json();
  const product = products[0];
  const created = await send(
    context,
    "/api/v1/applications",
    { productVersionId: product.id, marketing: false },
    "POST",
    crypto.randomUUID(),
  );
  expect(created.status()).toBe(201);
  let application = await created.json();
  const path = "/api/v1/applications/" + application.id;
  expect(
    (
      await send(
        context,
        path + "/profile",
        {
          version: application.version,
          profile: {
            fullName: "Synthetic Kind",
            dateOfBirth: "1990-01-01",
            email: "kind@example.invalid",
            residency: "SYNTHETIC",
            consentVersion: "synthetic-consent-v1",
            marketing: false,
          },
        },
        "PUT",
      )
    ).status(),
  ).toBe(200);
  expect(
    (
      await send(context, path + "/evidence", {
        content: "Synthetic kind identity evidence.",
      })
    ).status(),
  ).toBe(200);
  const terms = await (
    await context.request.get(customer + `/api/v1/products/${product.id}/terms`)
  ).json();
  expect(
    (await send(context, path + "/terms", { termsId: terms.id })).status(),
  ).toBe(200);
  expect(
    (
      await send(
        context,
        path + "/submit",
        undefined,
        "POST",
        crypto.randomUUID(),
      )
    ).status(),
  ).toBe(202);
  await expect
    .poll(
      async () => {
        application = await (await context.request.get(customer + path)).json();
        return application.state;
      },
      { timeout: 60_000 },
    )
    .toBe("ACTIVE");
  expect(application.accountId).toBeTruthy();

  await page.reload();
  await expect(page.locator("#root")).not.toBeEmpty();
  await context.close();
});

test("the portal root follows the browser language and defaults to pt-BR", async ({
  request,
}) => {
  const spanish = await request.get(customer + "/", {
    headers: { Accept: "text/html", "Accept-Language": "es-MX" },
  });
  expect(await spanish.text()).toContain('<html lang="es-MX"');
  const fallback = await request.get(staff + "/", {
    headers: { Accept: "text/html", "Accept-Language": "de" },
  });
  expect(await fallback.text()).toContain('<html lang="pt-BR"');
});

test("staff sign in on the workforce channel only", async ({ browser }) => {
  const { context } = await login(browser, "reviewer", true);
  const me = await context.request.get(staff + "/auth/workforce/me");
  expect(me.status()).toBe(200);
  expect(me.headers()["x-bff"]).toBe("workforce");
  // The staff portal refuses customer routes before they reach the gateway.
  expect((await context.request.get(staff + "/api/v1/products")).status()).toBe(
    403,
  );
  await context.close();
});
