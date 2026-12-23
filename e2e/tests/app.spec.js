import { test, expect } from "@playwright/test";
import { watchErrors, trackCsp } from "./helpers.js";

const PAGES = ["/", "/week", "/history", "/cards", "/lists", "/lists/3", "/team", "/settings", "/check"];

test.beforeEach(async ({ page }) => { await trackCsp(page); });

test.describe("every page", () => {
  for (const path of PAGES) {
    test(`${path} renders with no JS errors, no CSP violations, no sideways scroll`, async ({ page }) => {
      const w = watchErrors(page);
      const res = await page.goto(path);
      expect(res.status()).toBe(200);
      expect(res.headers()["content-security-policy"]).toContain("script-src 'self'");
      await page.waitForLoadState("networkidle");
      const overflow = await page.evaluate(() => document.scrollingElement.scrollWidth - innerWidth);
      expect(overflow).toBeLessThanOrEqual(1);
      await w.none();
    });
  }
});

test("checking a routine changes that card in place and nothing else moves", async ({ page }) => {
  const w = watchErrors(page);
  await page.goto("/");
  const check = page.locator("button[data-check]").first();
  test.skip(await check.count() === 0, "nothing due in the imported data");
  const card = check.locator("xpath=ancestor::li[1]");
  const id = await card.getAttribute("id");
  const before = await page.locator("main#today li[id^=card-]").evaluateAll((els) => els.map((e) => e.id));
  const summaryBefore = await page.locator("#today-summary").innerText();
  const [req] = await Promise.all([page.waitForRequest((r) => r.url().endsWith("/check")), check.click()]);
  expect(req.headers()["x-csrf-token"]).toBeTruthy();
  await expect(page.locator(`#${id} [data-done]`)).toBeVisible();
  const after = await page.locator("main#today li[id^=card-]").evaluateAll((els) => els.map((e) => e.id));
  expect(after).toEqual(before); // same cards, same order: nothing jumped
  await expect(page.locator("#today-summary")).not.toHaveText(summaryBefore);
  // Undo puts it back.
  await page.locator(`#${id} button[aria-label^="Undo"]`).click();
  await expect(page.locator(`#${id} button[data-check]`)).toBeVisible();
  await w.none();
});

test("fast habit taps all count, in one request", async ({ page }) => {
  const w = watchErrors(page);
  await page.goto("/");
  // A habit with room for three more taps today.
  const id = await page.locator("button[data-habit]:not([disabled])").evaluateAll((els) =>
    els.find((b) => !b.dataset.cap || Number(b.dataset.cap) - Number(b.dataset.count) >= 3)?.dataset.habit);
  test.skip(!id, "no habit with room for three taps in the data");
  const tap = page.locator(`button[data-habit="${id}"]`);
  const start = Number(await tap.getAttribute("data-count"));
  const posts = [];
  page.on("request", (r) => { if (r.method() === "POST" && r.url().endsWith(`/cards/${id}/check`)) posts.push(r.postData()); });
  const answered = page.waitForResponse((r) => r.url().endsWith(`/cards/${id}/check`));
  for (let i = 0; i < 3; i++) await tap.click({ delay: 10 });
  await expect(page.locator(`#card-${id} [data-habit-count]`)).toHaveText(String(start + 3));
  await answered;
  await expect(page.locator(`#card-${id} button[data-habit]`)).toHaveAttribute("data-count", String(start + 3));
  expect(posts).toEqual(["times=3"]);
  // Put the data back for the other browser.
  for (let i = 0; i < 3; i++) {
    await Promise.all([
      page.waitForResponse((r) => r.url().endsWith(`/cards/${id}/undo`)),
      page.locator(`#card-${id} button[aria-label^="Take one back"]`).click(),
    ]);
  }
  await w.none();
});

test("archive asks in Hantera's own dialog, and Cancel keeps the card", async ({ page }) => {
  const w = watchErrors(page);
  let native = false;
  page.on("dialog", (d) => { native = true; d.dismiss(); });
  await page.goto("/cards");
  const first = page.locator("form[action$='/archive?back=/cards']").first();
  const action = await first.getAttribute("action");
  await first.locator("button").click();
  await expect(page.locator("dialog#confirm")).toBeVisible();
  await page.locator("[data-confirm-no]").click();
  await expect(page.locator("dialog#confirm")).toBeHidden();
  await expect(page.locator(`form[action='${action}']`)).toHaveCount(1);
  expect(native).toBe(false);
  await w.none();
});

test("a list item can be added, got, and taken off again", async ({ page }) => {
  const w = watchErrors(page);
  await page.goto("/lists/3");
  const name = `e2e ${test.info().project.name} ${Date.now() % 100000}`;
  await page.fill("[data-add-item] input[name=title]", `2 ${name}`);
  await page.keyboard.press("Enter");
  const row = page.locator("#items li", { hasText: name });
  await expect(row).toBeVisible();
  await expect(row).toContainText("×2");
  await expect(page.locator("[data-add-item] input[name=title]")).toHaveValue("");
  await row.locator(".state-btn").click();
  await expect(page.locator("#items li", { hasText: name }).locator(".state-btn")).toHaveAttribute("data-state", "got");
  await page.locator("#items li", { hasText: name }).locator("button").first().click();
  await expect(page.locator("#item-sheet")).toBeVisible();
  await page.locator("#item-sheet form[data-confirm] button").click();
  await page.locator("[data-confirm-yes]").click();
  await expect(page.locator("#items li", { hasText: name })).toHaveCount(0);
  await w.none();
});

test("offline: a banner says so, and a failed check explains itself", async ({ page, context }) => {
  await page.goto("/");
  await context.setOffline(true);
  await expect(page.locator("#net")).toBeVisible();
  const check = page.locator("button[data-check]").first();
  if (await check.count()) {
    await check.click();
    await expect(page.locator("#toast")).toContainText(/connection|reach/i);
  }
  await context.setOffline(false);
  await expect(page.locator("#net")).toBeHidden();
});

test("writes without the CSRF token, or from another site, are refused", async ({ page, request }) => {
  await page.goto("/");
  const state = await page.context().storageState();
  const cookie = state.cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  const noToken = await request.post("/cards/sort", { headers: { cookie }, form: { kind: "routine", mode: "custom" } });
  expect(noToken.status()).toBe(403);
  const token = await page.locator('meta[name="csrf-token"]').getAttribute("content");
  const crossSite = await request.post("/cards/sort", {
    headers: { cookie, origin: "https://evil.example", "x-csrf-token": token },
    form: { kind: "routine", mode: "custom" },
  });
  expect(crossSite.status()).toBe(403);
});

test("the service worker installs and the offline page is cached", async ({ page, browserName }) => {
  await page.goto("/");
  const ok = await page.evaluate(async () => {
    const reg = await navigator.serviceWorker.ready;
    const keys = await caches.keys();
    const hit = await caches.match("/offline");
    return Boolean(reg.active) && keys.some((k) => k.startsWith("hantera-static-")) && Boolean(hit);
  });
  expect(ok).toBe(true);
});

test("the card sheet asks how often and says back what will happen", async ({ page }) => {
  const w = watchErrors(page);
  await page.goto("/");
  await page.locator("[data-open-sheet]").first().click();
  const sheet = page.locator("dialog#new-card");
  await expect(sheet).toBeVisible();
  const sentence = sheet.locator("p.plan span[hx-post]");
  await sheet.getByPlaceholder("What needs doing?").fill("Meds");
  // Certain days: Thursday and Sunday, at five.
  await sheet.getByText("Certain days", { exact: true }).click();
  for (const day of ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]) {
    const box = sheet.getByLabel(day, { exact: true });
    if (await box.isChecked()) await box.locator("xpath=..").click();
  }
  await sheet.getByLabel("Thursday", { exact: true }).locator("xpath=..").click();
  await sheet.getByLabel("Sunday", { exact: true }).locator("xpath=..").click();
  await sheet.getByText("At a set time", { exact: true }).click();
  await sheet.getByLabel("Time", { exact: true }).fill("17:00");
  await expect(sentence).toHaveText("Thursdays and Sundays · reminder at 17:00");
  // Morning/Afternoon/Evening step aside for a set time.
  await expect(sheet.getByText("Morning", { exact: true })).toBeHidden();
  // Just count it: no schedule, no When.
  await sheet.getByText("Just count it", { exact: true }).click();
  await expect(sheet.getByText("When", { exact: true })).toBeHidden();
  await expect(sentence).toHaveText("Counted whenever it happens · never reminds you");
  // Every few days, from the last time.
  await sheet.getByText("Every few days", { exact: true }).click();
  await expect(sheet.getByText("Count from the last time")).toBeVisible();
  await expect(sentence).toContainText("after the last time");
  // Once: the quick date chips count, and a time shows up only with a date.
  await sheet.getByText("Once", { exact: true }).click();
  await expect(sheet.getByText("At a set time", { exact: true })).toBeHidden();
  await sheet.getByText("Tomorrow", { exact: true }).click();
  // (The test server's clock is pinned, so the browser's tomorrow shows as a date.)
  await expect(sentence).toHaveText(/^Once, by .+ · reminder at 17:00$/);
  await expect(sheet.getByText("At a set time", { exact: true })).toBeVisible();
  await w.none();
});
