import { defineConfig, devices } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  // One server, one database: tests run in order so they never race each other's data.
  workers: 1,
  fullyParallel: false,
  retries: 0,
  reporter: [["list"]],
  globalSetup: "./global-setup.js",
  use: { baseURL: "http://127.0.0.1:5162", trace: "retain-on-failure", storageState: ".tmp/state.json" },
  webServer: { command: "./serve.sh", url: "http://127.0.0.1:5162/healthz", reuseExistingServer: false, timeout: 60_000 },
  projects: [
    { name: "chromium", use: { ...devices["Pixel 7"] } },
    { name: "firefox", use: { ...devices["Desktop Firefox"], viewport: { width: 390, height: 844 } } },
    // WebKit (Safari) needs Ubuntu system libraries this machine lacks (`sudo npx playwright install-deps`).
    ...(process.env.WEBKIT ? [{ name: "webkit", use: { ...devices["iPhone 14"] } }] : []),
  ],
});
