// Server-side rendering entry (ADR 0003, P4), loaded by the customer SSR renderer. It renders exactly what the
// browser's first render produces for the same session, so main.tsx can hydrate it.
import React from "react";
import { renderToString } from "react-dom/server";
import {
  ErrorBoundary,
  I18nProvider,
  SessionProvider,
  type Locale,
  type ServerSession,
} from "@piggybank/web-core";
import "./i18n";
import { Root } from "./App";

// renderToString is synchronous, so the module locale the provider sets cannot leak between concurrent requests.
export function render(session: ServerSession, locale: Locale): string {
  return renderToString(
    <React.StrictMode>
      <I18nProvider initial={locale}>
        <ErrorBoundary>
          <SessionProvider trust="customer" initial={session}>
            <Root />
          </SessionProvider>
        </ErrorBoundary>
      </I18nProvider>
    </React.StrictMode>,
  );
}
