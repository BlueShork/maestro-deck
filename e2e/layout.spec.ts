// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

import type { Page } from "@playwright/test";
import { expect, test } from "./support/app";
import { withWorkspace } from "./support/data";

const consolePanel = (page: Page) => page.locator("#main-bottom");

/** The horizontal hairline above the console. */
async function consoleSeparator(page: Page) {
  const separators = page.getByRole("separator");
  const count = await separators.count();
  for (let i = 0; i < count; i++) {
    const box = await separators.nth(i).boundingBox();
    if (box && box.width > box.height) return separators.nth(i);
  }
  throw new Error("no horizontal separator");
}

async function height(page: Page) {
  return (await consolePanel(page).boundingBox())!.height;
}

async function dragConsoleBy(page: Page, dy: number) {
  const box = (await (await consoleSeparator(page)).boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + dy / 2);
  await page.mouse.move(x, y + dy);
  await page.mouse.up();
}

test.describe("panel layout", () => {
  test("a resized console keeps its height after a reload", async ({ app, page }) => {
    await app.launch(withWorkspace);
    const initial = await height(page);
    await dragConsoleBy(page, -200);
    await expect.poll(() => height(page)).toBeGreaterThan(initial + 150);
    const resized = await height(page);
    await expect
      .poll(() =>
        page.evaluate(() =>
          localStorage.getItem(
            "react-resizable-panels:maestro-deck.layout.main.v2:main-top:main-bottom",
          ),
        ),
      )
      .not.toBeNull();

    await page.reload();
    await page.locator("#splash").waitFor({ state: "detached" });
    await expect.poll(() => height(page)).toBeCloseTo(resized, -1);
  });

  test("hiding and showing a side panel restores the dragged sizes", async ({ app, page }) => {
    await app.launch(withWorkspace);
    const workspace = page.locator("#workspace");
    const before = (await workspace.boundingBox())!.width;
    const sep = page.getByRole("separator").first();
    const box = (await sep.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + 60, box.y + box.height / 2);
    await page.mouse.move(box.x + 120, box.y + box.height / 2);
    await page.mouse.up();
    await expect
      .poll(async () => (await workspace.boundingBox())!.width)
      .toBeGreaterThan(before + 80);
    const dragged = (await workspace.boundingBox())!.width;

    const toggleInspector = async () => {
      await page.getByRole("button", { name: "Toggle panels" }).click();
      await page.getByRole("menuitem", { name: "Inspector" }).click();
      await page.keyboard.press("Escape");
    };
    await toggleInspector();
    await expect(page.locator("#inspector")).toHaveCount(0);
    await toggleInspector();
    await expect(page.locator("#inspector")).toBeVisible();
    await expect.poll(async () => (await workspace.boundingBox())!.width).toBeCloseTo(dragged, -1);
  });
});
