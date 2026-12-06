// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

/**
 * The resizable groups of the main layout, each with its panels in display
 * order. A group saves one layout per set of visible panels.
 */
export const PANEL_GROUPS = {
  outer: { id: "maestro-deck.layout.outer", panels: ["workspace", "inspector", "main", "chat"] },
  main: { id: "maestro-deck.layout.main.v2", panels: ["main-top", "main-bottom"] },
  top: { id: "maestro-deck.layout.top", panels: ["device", "editor"] },
} as const;

type Group = (typeof PANEL_GROUPS)[keyof typeof PANEL_GROUPS];
type PanelOf<G extends Group> = G["panels"][number];

/** The visible panels of `group`, in display order. */
export function visiblePanels<G extends Group>(
  group: G,
  visible: Partial<Record<PanelOf<G>, boolean>>,
): string[] {
  return group.panels.filter((id) => visible[id as PanelOf<G>] === true);
}

const KEY_PREFIX = "react-resizable-panels:";

/** Where react-resizable-panels v4 keeps a group's layout for these panels. */
export function layoutKey(groupId: string, panelIds: readonly string[]): string {
  return [KEY_PREFIX + groupId, ...panelIds].join(":");
}

type Storage = Pick<globalThis.Storage, "getItem" | "setItem" | "removeItem">;

/**
 * Move layouts saved by react-resizable-panels v2 to the v4 format, once.
 *
 * v2 stored every layout of a group under `react-resizable-panels:<id>`,
 * keyed by the panel ids *sorted alphabetically*, with sizes in panel
 * *order*. v4's own fallback pairs the two lists index by index, which swaps
 * sizes whenever both orders differ (console and editor would trade
 * heights), so it must never see the old key: it is removed once read.
 * Layouts already saved by v4 win over migrated ones.
 */
export function migrateLegacyPanelLayouts(storage: Storage): void {
  for (const group of Object.values(PANEL_GROUPS)) {
    const legacyKey = KEY_PREFIX + group.id;
    let raw: string | null;
    try {
      raw = storage.getItem(legacyKey);
    } catch {
      return; // storage unavailable: nothing to migrate
    }
    if (raw === null) continue;
    try {
      const saved = JSON.parse(raw) as Record<string, { layout?: unknown }> | null;
      for (const [sortedIds, entry] of Object.entries(saved ?? {})) {
        const ids = sortedIds.split(",");
        const order: readonly string[] = group.panels;
        const sizes = entry?.layout;
        if (
          !ids.every((id) => order.includes(id)) ||
          new Set(ids).size !== ids.length ||
          !Array.isArray(sizes) ||
          sizes.length !== ids.length ||
          !sizes.every((n) => typeof n === "number" && Number.isFinite(n) && n >= 0)
        ) {
          continue;
        }
        const displayIds = order.filter((id) => ids.includes(id));
        const key = layoutKey(group.id, displayIds);
        if (storage.getItem(key) !== null) continue;
        const layout = Object.fromEntries(displayIds.map((id, i) => [id, sizes[i] as number]));
        storage.setItem(key, JSON.stringify(layout));
      }
    } catch {
      // Corrupt legacy entry: dropping it falls back to the default layout.
    }
    try {
      storage.removeItem(legacyKey);
    } catch {
      // ignore
    }
  }
}
