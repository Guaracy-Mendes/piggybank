// Server-side rendering entry (ADR 0003, P4), loaded by the customer SSR renderer. It renders exactly what the
// browser's first render produces for the same session, so main.tsx can hydrate it.
import React from "react";
import { renderToString } from "react-dom/server";
import {
  ErrorBoundary,
  SessionProvider,
  type ServerSession,
} from "@piggybank/web-core";
import { Root } from "./App";

export function render(session: ServerSession): string {
  return renderToString(
    <React.StrictMode>
      <ErrorBoundary>
        <SessionProvider trust="customer" initial={session}>
          <Root />
        </SessionProvider>
      </ErrorBoundary>
    </React.StrictMode>,
  );
}
