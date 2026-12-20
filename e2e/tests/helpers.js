import { expect } from "@playwright/test";

/** Collects JS errors, failed asserts and CSP violations; the test fails if there are any. */
export function watchErrors(page) {
  const errors = [];
  page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
  page.on("console", (m) => {
    if (m.type() === "error" && !/Failed to load resource: the server responded with a status of (4|5)\d\d/.test(m.text())) {
      errors.push(`console: ${m.text()}`);
    }
  });
  return {
    errors,
    async none() {
      // CSP violations are also reported as securitypolicyviolation events in the page.
      const csp = await page.evaluate(() => window.__csp ?? []);
      expect([...errors, ...csp]).toEqual([]);
    },
  };
}

export async function trackCsp(page) {
  await page.addInitScript(() => {
    window.__csp = [];
    document.addEventListener("securitypolicyviolation", (e) => window.__csp.push(`csp: ${e.violatedDirective} ${e.blockedURI}`));
  });
}
