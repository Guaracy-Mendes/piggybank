import { defineConfig } from "@playwright/test";
// Captures the screenshots of the pt-BR user manual (docs/manual). Not part of CI: run `make manual-screenshots`.
const offset = Number(process.env.BANK_BROWSER_PORT_OFFSET ?? 0);
export default defineConfig({
  testDir: "./tests/manual",
  workers: 1,
  timeout: 600_000,
  use: {
    actionTimeout: 15_000,
    baseURL: `http://127.0.0.1:${4300 + offset}`,
    browserName: "chromium",
    locale: "pt-BR",
    timezoneId: "America/Sao_Paulo",
    viewport: { width: 1440, height: 900 },
    trace: "off",
    screenshot: "off",
    video: "off",
    // --lang localises Chromium's own controls (date pickers, file inputs) as a pt-BR browser would.
    launchOptions: {
      args: ["--lang=pt-BR"],
      ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
        ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH }
        : {}),
    },
  },
  webServer: {
    command: "python3 tests/browser-customer/server.py",
    url: `http://127.0.0.1:${4180 + offset}/health/ready`,
    reuseExistingServer: false,
    timeout: 120_000,
    gracefulShutdown: { signal: "SIGTERM", timeout: 20_000 },
  },
});
