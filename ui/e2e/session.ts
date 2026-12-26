import { type Browser, type BrowserContext, expect, type Page } from "@playwright/test";

/** A browser of its own for `operator`, signed in, with one tab. */
export async function signedIn(browser: Browser, baseURL: string, operator: string) {
  const context = await browser.newContext({ baseURL });
  const page = await context.newPage();
  await signInAs(page, operator);
  return { context, page };
}

/** Signs `operator` in as the sign-in provider does, which gives the whole browser that session, and waits for the first view. */
export async function signInAs(page: Page, operator: string) {
  await page.goto(`/dev/sign-in?operator=${operator}`);
  await expect(page.getByText(`Signed in as ${operator}`)).toBeVisible();
}

/** Calls the service with the page's session, as another tab of that browser would. */
export async function call(page: Page, method: "GET" | "POST" | "DELETE", path: string, data?: object) {
  const origin = new URL(page.url()).origin;
  const headers: Record<string, string> = { Origin: origin };
  if (method !== "GET") {
    const session = await page.request.get("/api/me");
    expect(session.ok()).toBe(true);
    headers["Kynes-Operator"] = (await session.json()).operator;
  }
  const answer = await page.request.fetch(path, {
    method,
    headers,
    data: method === "GET" ? undefined : (data ?? {}),
  });
  expect(answer.ok(), `${method} ${path}: ${answer.status()}`).toBe(true);
  return answer.status() === 204 ? null : answer.json();
}

/** What the templates of the tests hold unless they say otherwise. */
export const CONTENT = {
  label: "Kynes release",
  "operator-choice": { delegable: true },
  grants: [
    { name: "merge", value: "wyrd-company/kynes", delegable: true },
    { name: "release", value: null, delegable: false },
  ],
  directives: ["Do not merge until CI is green"],
  "lifetime-seconds": 28_800,
  limits: null,
};

/** Creates a template and returns its id. */
export async function createTemplate(page: Page, name: string, change: object = {}, scope = "team"): Promise<string> {
  return (await call(page, "POST", "/api/templates", { scope, name, ...CONTENT, ...change })).id;
}

export const revise = (page: Page, id: string, replaces: number, change: object) =>
  call(page, "POST", `/api/templates/${id}/revisions`, { replaces, ...CONTENT, ...change });

/** Comes back to the tab, which reads again what the view shows. */
export async function comeBack(page: Page) {
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await page.waitForTimeout(300);
}

/** Holds the page's calls that `wanted` picks until the returned function lets them go on. */
export async function hold(
  context: BrowserContext | Page,
  url: RegExp,
  wanted: (method: string) => boolean = () => true,
) {
  let release = () => {};
  const released = new Promise<void>((resolve) => {
    release = resolve;
  });
  await context.route(url, async (route) => {
    if (wanted(route.request().method())) await released;
    // The page may be gone by then.
    await route.continue().catch(() => {});
  });
  return async () => {
    release();
    await context.unroute(url);
  };
}
