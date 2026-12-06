// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

import { expect, test } from "./support/app";
import { withWorkspace } from "./support/data";

/** Interaction styles the visual snapshots cannot see (static pictures). */
test.describe("interaction styles", () => {
  test("enabled buttons show a pointer, disabled ones do not", async ({ app, page }) => {
    await app.launch(withWorkspace);
    const cursor = (name: string) =>
      page
        .getByRole("button", { name, exact: true })
        .first()
        .evaluate((el) => getComputedStyle(el).cursor);
    expect(await cursor("Run all")).toBe("pointer");
    expect(await cursor("Toggle panels")).toBe("pointer");
    const disabled = page.locator("button:disabled").first();
    if (await disabled.count()) {
      expect(await disabled.evaluate((el) => getComputedStyle(el).cursor)).not.toBe("pointer");
    }
  });

  test("keyboard focus draws a ring and hides the native outline", async ({ app, page }) => {
    await app.launch(withWorkspace);
    const button = page.getByRole("button", { name: "Toggle panels" });
    await expect(button).toHaveClass(/focus-visible:ring/);
    // A key press makes the next focus keyboard-initiated, so :focus-visible
    // applies (WebKit's Tab skips buttons unless the user opts in).
    await page.keyboard.press("Shift");
    await button.focus();
    expect(await button.evaluate((el) => el.matches(":focus-visible"))).toBe(true);
    const style = await button.evaluate((el) => {
      const s = getComputedStyle(el);
      return { shadow: s.boxShadow, outline: s.outlineStyle, outlineColor: s.outlineColor };
    });
    expect(style.shadow).toMatch(/rgb/);
    // Hidden outline: none, or a transparent one kept for forced-colors mode.
    expect(
      style.outline === "none" || /rgba\(0, 0, 0, 0\)|transparent/.test(style.outlineColor),
    ).toBe(true);

    await button.blur();
    await page.mouse.click(5, 5);
    await button.click({ trial: true });
    expect(await button.evaluate((el) => getComputedStyle(el).boxShadow)).not.toMatch(/rgb/);
  });

  test("borders use the theme token, not currentColor", async ({ app, page }) => {
    await app.launch(withWorkspace);
    const colors = await page.evaluate(() => {
      const probe = document.createElement("div");
      probe.className = "border";
      document.body.append(probe);
      const own = getComputedStyle(probe).borderTopColor;
      const text = getComputedStyle(probe).color;
      probe.remove();
      return { own, text };
    });
    expect(colors.own).not.toBe(colors.text);
  });
});
