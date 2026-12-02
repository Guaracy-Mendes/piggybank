// Server-side rendering service (ADR 0003, P4) for one portal, selected by SSR_PORTAL (customer | workforce).
//
// Only the portal's BFF calls it: `POST /render` with `{ session, locale }`, where `session` is the identity the BFF
// resolved (no tokens, no cookies). It returns the complete HTML document: the portal's index.html with the
// server-rendered app markup and the session embedded as `window.__PB_SSR__` for hydration. It listens on loopback.
//
// SSR_MODE=dev (default) loads the TypeScript entry through Vite and returns the untransformed index.html with the
// markup: the portal's own Vite dev server applies its HTML transform (client, React refresh preamble) before sending.
// SSR_MODE=build uses the built client (dist/index.html) and server bundle (dist-ssr/entry-server.js).
import http from "node:http";
import path from "node:path";
import { readFile } from "node:fs/promises";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);
const portal = process.env.SSR_PORTAL;
const directories = {
  customer: "apps/customer-web",
  workforce: "apps/staff-web",
};
if (!directories[portal])
  throw new Error("SSR_PORTAL must be customer or workforce");
const appRoot = path.join(ROOT, directories[portal]);
const port = Number(
  process.env.SSR_PORT ?? (portal === "customer" ? 4310 : 4311),
);
const mode = process.env.SSR_MODE ?? "dev";
const LIMIT = 64 * 1024;

let load;
if (mode === "dev") {
  const { createServer } = await import("vite");
  const vite = await createServer({
    root: appRoot,
    configFile: path.join(appRoot, "vite.config.ts"),
    server: { middlewareMode: true, hmr: false },
    appType: "custom",
    logLevel: "error",
    // Own cache and no client dependency discovery: server rendering needs neither, and sharing the portal dev
    // server's optimizer cache could hand the browser outdated dependency chunks (a page stuck before hydration).
    cacheDir: path.join(appRoot, "node_modules/.vite-ssr"),
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  load = async () => {
    const html = await readFile(path.join(appRoot, "index.html"), "utf8");
    const { render } = await vite.ssrLoadModule("/src/entry-server.tsx");
    return { html, render };
  };
} else {
  const template = await readFile(
    path.join(appRoot, "dist/index.html"),
    "utf8",
  );
  const { render } = await import(
    pathToFileURL(path.join(appRoot, "dist-ssr/entry-server.js")).href
  );
  load = async () => ({ html: template, render });
}

/** JSON safe inside an inline <script>: no "</script>", HTML comments or line separators can break out. */
function inlineJson(value) {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

const LOCALES = new Set(["pt-BR", "en", "es-MX"]);

export async function document(session, locale) {
  const { html, render } = await load();
  const lang = LOCALES.has(locale) ? locale : "pt-BR";
  const markup = render(session, lang);
  if (!html.includes('<div id="root"></div>'))
    throw new Error("index.html has no empty root element");
  return html
    .replace(/<html lang="[^"]*"/, `<html lang="${lang}"`)
    .replace(
      '<div id="root"></div>',
      `<div id="root" data-ssr="1">${markup}</div><script>window.__PB_SSR__=${inlineJson({ ...session, locale: lang })}</script>`,
    );
}

function reply(response, status, body, type = "application/json") {
  response.writeHead(status, {
    "content-type": type,
    "cache-control": "no-store",
    "x-content-type-options": "nosniff",
  });
  response.end(body);
}

const server = http.createServer((request, response) => {
  if (request.method === "GET" && request.url === "/health")
    return reply(response, 200, '{"status":"alive"}');
  if (request.method !== "POST" || request.url !== "/render")
    return reply(response, 404, '{"error":"not found"}');
  let size = 0;
  const chunks = [];
  request.on("data", (chunk) => {
    size += chunk.length;
    if (size > LIMIT) request.destroy();
    else chunks.push(chunk);
  });
  request.on("end", async () => {
    try {
      const { session, locale } = JSON.parse(
        Buffer.concat(chunks).toString("utf8"),
      );
      if (!session || typeof session !== "object" || !("identity" in session))
        return reply(response, 400, '{"error":"session required"}');
      reply(
        response,
        200,
        await document(session, locale),
        "text/html; charset=utf-8",
      );
    } catch (error) {
      console.error(`[ssr-renderer:${portal}]`, error?.message ?? error);
      reply(response, 500, '{"error":"render failed"}');
    }
  });
});

server.listen(port, "127.0.0.1", () =>
  console.log(
    `[ssr-renderer:${portal}] listening on 127.0.0.1:${port} (${mode})`,
  ),
);
for (const signal of ["SIGTERM", "SIGINT"])
  process.on(signal, () => server.close(() => process.exit(0)));
