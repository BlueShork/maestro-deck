// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

import { describe, expect, it } from "vitest";
import { PANEL_GROUPS, layoutKey, migrateLegacyPanelLayouts, visiblePanels } from "./panelLayout";

function memoryStorage(seed: Record<string, string> = {}) {
  const map = new Map(Object.entries(seed));
  return {
    map,
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    removeItem: (k: string) => void map.delete(k),
  };
}

const v2 = (entries: Record<string, number[]>) =>
  JSON.stringify(
    Object.fromEntries(
      Object.entries(entries).map(([k, layout]) => [k, { expandToSizes: {}, layout }]),
    ),
  );

const read = (s: ReturnType<typeof memoryStorage>, key: string) =>
  JSON.parse(s.getItem(key) ?? "null") as Record<string, number> | null;

describe("visiblePanels", () => {
  it("keeps display order whatever the visibility map order", () => {
    expect(visiblePanels(PANEL_GROUPS.outer, { chat: true, main: true, workspace: true })).toEqual([
      "workspace",
      "main",
      "chat",
    ]);
    expect(visiblePanels(PANEL_GROUPS.top, { device: false, editor: true })).toEqual(["editor"]);
  });
});

describe("migrateLegacyPanelLayouts", () => {
  it("maps v2 sizes by panel order, not by the sorted key", () => {
    // v2 key is sorted ("main-bottom" < "main-top"), sizes follow display order.
    const s = memoryStorage({
      "react-resizable-panels:maestro-deck.layout.main.v2": v2({
        "main-bottom,main-top": [70, 30],
      }),
    });
    migrateLegacyPanelLayouts(s);
    expect(read(s, layoutKey(PANEL_GROUPS.main.id, ["main-top", "main-bottom"]))).toEqual({
      "main-top": 70,
      "main-bottom": 30,
    });
  });

  it("migrates every visibility combination of the outer group", () => {
    const s = memoryStorage({
      "react-resizable-panels:maestro-deck.layout.outer": v2({
        "chat,inspector,main,workspace": [12, 20, 40, 28],
        "main,workspace": [25, 75],
        main: [100],
      }),
    });
    migrateLegacyPanelLayouts(s);
    const id = PANEL_GROUPS.outer.id;
    expect(read(s, layoutKey(id, ["workspace", "inspector", "main", "chat"]))).toEqual({
      workspace: 12,
      inspector: 20,
      main: 40,
      chat: 28,
    });
    expect(read(s, layoutKey(id, ["workspace", "main"]))).toEqual({ workspace: 25, main: 75 });
    expect(read(s, layoutKey(id, ["main"]))).toEqual({ main: 100 });
  });

  it("removes the legacy key so v4's own fallback never reads it", () => {
    const legacy = "react-resizable-panels:maestro-deck.layout.top";
    const s = memoryStorage({ [legacy]: v2({ "device,editor": [60, 40] }) });
    migrateLegacyPanelLayouts(s);
    expect(s.getItem(legacy)).toBeNull();
    migrateLegacyPanelLayouts(s); // idempotent
    expect(read(s, layoutKey(PANEL_GROUPS.top.id, ["device", "editor"]))).toEqual({
      device: 60,
      editor: 40,
    });
  });

  it("never overwrites a layout v4 already saved", () => {
    const key = layoutKey(PANEL_GROUPS.top.id, ["device", "editor"]);
    const s = memoryStorage({
      "react-resizable-panels:maestro-deck.layout.top": v2({ "device,editor": [60, 40] }),
      [key]: JSON.stringify({ device: 35, editor: 65 }),
    });
    migrateLegacyPanelLayouts(s);
    expect(read(s, key)).toEqual({ device: 35, editor: 65 });
  });

  it("skips entries it cannot trust and drops corrupt JSON", () => {
    const s = memoryStorage({
      "react-resizable-panels:maestro-deck.layout.outer": v2({
        "main,unknown": [50, 50], // panel that no longer exists
        "main,workspace": [50], // length mismatch
        "chat,main": [-1, 50], // negative size
      }),
      "react-resizable-panels:maestro-deck.layout.top": "{not json",
    });
    migrateLegacyPanelLayouts(s);
    expect([...s.map.keys()]).toEqual([]);
  });

  it("leaves unrelated keys alone and survives unavailable storage", () => {
    const s = memoryStorage({ "maestro-deck.panels": "{}" });
    migrateLegacyPanelLayouts(s);
    expect(s.getItem("maestro-deck.panels")).toBe("{}");
    const throwing = {
      getItem: () => {
        throw new Error("SecurityError");
      },
      setItem: () => {},
      removeItem: () => {},
    };
    expect(() => migrateLegacyPanelLayouts(throwing)).not.toThrow();
  });
});
