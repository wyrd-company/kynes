import { defineConfig, devices } from "@playwright/test";

// The browser test runs the interface against `examples/dev-service.rs`: the real HTTP interface with keys in memory and a
// development sign-in route, so it needs neither OpenBao nor a sign-in provider. `task test:browser` builds both first.
const port = Number(process.env.KYNES_E2E_PORT ?? 47811);
const baseURL = `http://127.0.0.1:${port}`;

export default defineConfig({
  testDir: "e2e",
  // One worker: the host is shared, and the tests tell one operator's story in order.
  workers: 1,
  fullyParallel: false,
  forbidOnly: !!process.env.CI,
  retries: 0,
  // A test can look at several views, each in two colour schemes at two widths, which takes a while on a busy machine.
  timeout: 60_000,
  reporter: [["list"]],
  outputDir: process.env.KYNES_E2E_OUTPUT ?? "test-results",
  use: {
    baseURL,
    ...devices["Desktop Chrome"],
    colorScheme: "light",
    timezoneId: "America/Los_Angeles",
    locale: "en-US",
    permissions: ["clipboard-read", "clipboard-write"],
    trace: "retain-on-failure",
  },
  webServer: {
    command: `../target/debug/examples/dev-service 127.0.0.1:${port}`,
    url: `${baseURL}/healthz`,
    reuseExistingServer: false,
    timeout: 60_000,
    stdout: "pipe",
    stderr: "pipe",
    gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
  },
});
