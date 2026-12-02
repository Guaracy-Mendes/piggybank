// Server-side rendering entry (ADR 0003, P4), loaded by the workforce SSR renderer.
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
        <SessionProvider trust="workforce" initial={session}>
          <Root />
        </SessionProvider>
      </ErrorBoundary>
    </React.StrictMode>,
  );
}
