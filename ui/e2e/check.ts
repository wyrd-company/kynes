import AxeBuilder from "@axe-core/playwright";
import { expect, type Locator, type Page } from "@playwright/test";

const SIZES = [
  { name: "desktop", width: 1280, height: 800 },
  { name: "phone", width: 390, height: 844 },
] as const;

/**
 * Checks the view on screen in both colour schemes and at a desktop and a phone width: axe finds no WCAG 2.2 A or AA violation
 * in any of them. With KYNES_SCREENSHOTS set to a folder, it also saves a full-page screenshot of each.
 */
export async function checkView(page: Page, name: string, mask: Locator[] = []) {
  const folder = process.env.KYNES_SCREENSHOTS;
  const original = page.viewportSize();
  // A success goes by itself after a few seconds, and until then it covers part of the view.
  await expect(page.locator('[data-sonner-toast][data-type="success"]')).toHaveCount(0, { timeout: 10_000 });
  for (const size of SIZES) {
    await page.setViewportSize({ width: size.width, height: size.height });
    for (const scheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
      // Let transitions and toasts settle, so axe and the screenshot see the view at rest.
      await page.waitForTimeout(250);
      const results = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
        // Sonner's toaster region is outside the view being checked.
        .exclude("[data-sonner-toaster]")
        .analyze();
      const violations = results.violations.map((violation) => ({
        id: violation.id,
        help: violation.help,
        nodes: violation.nodes.map((node) => node.target.join(" ")),
      }));
      expect(violations, `${name}, ${size.name}, ${scheme}`).toEqual([]);
      if (folder)
        await page.screenshot({
          path: `${folder}/${name}-${size.name}-${scheme}.png`,
          fullPage: true,
          mask,
          maskColor: "#535a6e",
        });
    }
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  if (original) await page.setViewportSize(original);
}

/** The marks in a part of the page that say `text`, such as `U+0020`. Styles draw what they say, so it is not in the page's own text. */
export const marks = (part: Page | Locator, text: string) => part.locator(`[data-mark="${text}"]`);
