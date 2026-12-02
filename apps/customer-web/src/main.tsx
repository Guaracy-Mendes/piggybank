import React from "react";
import { createRoot, hydrateRoot } from "react-dom/client";
import {
  ErrorBoundary,
  I18nProvider,
  SessionProvider,
  browserLocale,
  type Locale,
  type ServerSession,
} from "@piggybank/web-core";
import "./i18n";
import { Root } from "./App";
import "@piggybank/web-core/style.css";
import "./style.css";
import "@piggybank/web-core/official.css";

declare global {
  interface Window {
    __PB_SSR__?: ServerSession & { locale?: Locale };
  }
}

// A page rendered by the BFF and SSR renderer (P4) carries the resolved session and is hydrated; otherwise the SPA
// renders on its own (for example when the renderer is unavailable).
const container = document.getElementById("root")!;
const server = window.__PB_SSR__;
const app = (
  <React.StrictMode>
    <I18nProvider initial={browserLocale(server?.locale)}>
      <ErrorBoundary>
        <SessionProvider
          trust="customer"
          initial={server ? { identity: server.identity } : undefined}
        >
          <Root />
        </SessionProvider>
      </ErrorBoundary>
    </I18nProvider>
  </React.StrictMode>
);
if (server && container.hasChildNodes()) hydrateRoot(container, app);
else createRoot(container).render(app);
