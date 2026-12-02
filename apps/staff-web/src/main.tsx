import React from "react";
import { createRoot, hydrateRoot } from "react-dom/client";
import {
  ErrorBoundary,
  SessionProvider,
  type ServerSession,
} from "@piggybank/web-core";
import { Root } from "./App";
import "@piggybank/web-core/style.css";
import "./style.css";
import "@piggybank/web-core/official.css";

declare global {
  interface Window {
    __PB_SSR__?: ServerSession;
  }
}

// A page rendered by the BFF and SSR renderer (P4) is hydrated; otherwise the SPA renders on its own.
const container = document.getElementById("root")!;
const server = window.__PB_SSR__;
const app = (
  <React.StrictMode>
    <ErrorBoundary>
      <SessionProvider trust="workforce" initial={server}>
        <Root />
      </SessionProvider>
    </ErrorBoundary>
  </React.StrictMode>
);
if (server && container.hasChildNodes()) hydrateRoot(container, app);
else createRoot(container).render(app);
