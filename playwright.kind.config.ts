import { defineConfig } from "@playwright/test";
// Browser check for the local kind deployment (ADR 0003, P7). No webServer: the cluster serves the loopback ports.
export default defineConfig({
  testDir: "./tests/browser-kind",
  workers: 1,
  timeout: 120_000,
  use: {
    actionTimeout: 15_000,
    browserName: "chromium",
    locale: "en-US",
    trace: "off",
    screenshot: "off",
    video: "off",
    launchOptions: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
      ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH }
      : {},
  },
});
