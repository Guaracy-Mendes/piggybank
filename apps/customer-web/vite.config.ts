import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
const apiTarget = process.env.BANK_API_PROXY_TARGET ?? "http://127.0.0.1:4180";
const apiUrl = new URL(apiTarget);
if (
  apiUrl.protocol !== "http:" ||
  apiUrl.hostname !== "127.0.0.1" ||
  apiUrl.pathname !== "/" ||
  apiUrl.username ||
  apiUrl.password ||
  apiUrl.search ||
  apiUrl.hash
)
  throw new Error("The local portal requires a loopback API target.");
export default defineConfig({
  plugins: [
    react(),
    {
      // Server-side rendering (ADR 0003, P4): a navigation to the portal root gets its first HTML from the
      // customer BFF (/ssr/customer), which resolves the session and asks the SSR renderer. Only the cookie and
      // language reach the BFF. Any failure falls through to Vite's client-rendered index.html.
      name: "server-rendered-document",
      configureServer(server) {
        server.middlewares.use(async (request, response, next) => {
          const path = (request.url ?? "/").split("?")[0];
          if (
            request.method !== "GET" ||
            (path !== "/" && path !== "/index.html") ||
            !(request.headers.accept ?? "").includes("text/html")
          )
            return next();
          try {
            const upstream = await fetch(`${apiTarget}/ssr/customer`, {
              headers: {
                cookie: request.headers.cookie ?? "",
                "accept-language": request.headers["accept-language"] ?? "",
              },
              redirect: "manual",
              signal: AbortSignal.timeout(5000),
            });
            if (!upstream.ok) return next();
            response.statusCode = 200;
            response.setHeader("content-type", "text/html; charset=utf-8");
            response.setHeader("cache-control", "no-store");
            response.setHeader(
              "content-language",
              upstream.headers.get("content-language") ?? "pt-BR",
            );
            // The dev server adds its own client and React refresh preamble to the server-rendered document.
            response.end(
              await server.transformIndexHtml(
                request.url ?? "/",
                await upstream.text(),
              ),
            );
          } catch {
            next();
          }
        });
      },
    },
    {
      name: "customer-trust-boundary",
      configureServer(server) {
        server.middlewares.use((request, response, next) => {
          const parsed = new URL(request.url ?? "/", "http://channel.invalid");
          const path = parsed.pathname;
          if (
            parsed.origin !== "http://channel.invalid" ||
            ((path.startsWith("/api") || path.startsWith("/auth")) &&
              path.includes("%"))
          ) {
            response.statusCode = 403;
            response.end("Use the canonical path for this channel.");
            return;
          }
          if (
            path.startsWith("/api/v1/staff") ||
            path.startsWith("/api/v1/providers") ||
            /^\/auth\/(workforce|service)/.test(path)
          ) {
            response.statusCode = 403;
            response.end("This channel requires a different trust context.");
            return;
          }
          next();
        });
      },
    },
  ],
  server: {
    host: "127.0.0.1",
    port: Number(process.env.BANK_CUSTOMER_WEB_PORT ?? 4300),
    strictPort: true,
    proxy: {
      "/api": apiTarget,
      "/auth/customer": apiTarget,
    },
  },
  build: { sourcemap: false },
});
