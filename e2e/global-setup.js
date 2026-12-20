// Sets a known password on the throwaway copy (via the real one-time reset link) and signs in once.
import { chromium } from "@playwright/test";
import { readFileSync } from "node:fs";

export const PASSWORD = "tram 28 to Graça, e2e";

export default async function () {
  const browser = await chromium.launch();
  const page = await browser.newPage({ baseURL: "http://127.0.0.1:5162" });
  const link = readFileSync(".tmp/link1.txt", "utf8").trim();
  await page.goto(new URL(link).pathname);
  await page.fill("input[name=password]", PASSWORD);
  await page.fill("input[name=confirm]", PASSWORD);
  await page.click("button:has-text('Save')");
  await page.waitForURL(/\/login\?done=reset/);
  await page.fill("input[name=email]", readFileSync(".tmp/email1.txt", "utf8").trim());
  await page.fill("input[name=password]", PASSWORD);
  await page.click("button:has-text('Sign in')");
  await page.waitForURL((u) => u.pathname === "/");
  await page.context().storageState({ path: ".tmp/state.json" });
  await browser.close();
}
