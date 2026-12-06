// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

import React from "react";
import ReactDOM from "react-dom/client";
import { HashRouter } from "react-router-dom";
import App from "./App";
import { migrateLegacyPanelLayouts } from "./lib/panelLayout";
// Landing typefaces, bundled locally (offline app): Inter for text, Inter
// Tight for display headings, Space Mono for uppercase labels and code.
import "@fontsource-variable/inter";
import "@fontsource/inter-tight/400.css";
import "@fontsource/inter-tight/500.css";
import "@fontsource/inter-tight/600.css";
import "@fontsource/space-mono/400.css";
import "@fontsource/space-mono/700.css";
import "./styles/globals.css";

// Native context menu = "Inspect Element" entrypoint in WKWebView. Block it
// globally; our own InspectActionMenu (DeviceView) calls preventDefault
// upstream so it still wins on the device canvas in inspect mode.
window.addEventListener("contextmenu", (e) => {
  if (!e.defaultPrevented) e.preventDefault();
});

// Block the dev-tools keyboard shortcuts in production. In dev builds the
// Tauri CLI keeps devtools available regardless of these handlers.
window.addEventListener("keydown", (e) => {
  const key = e.key.toLowerCase();
  if (e.key === "F12") {
    e.preventDefault();
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.altKey && (key === "i" || key === "j")) {
    e.preventDefault();
  }
});

// react-resizable-panels v4 reads saved layouts under new keys; move the v2
// ones before the first render reads them.
migrateLegacyPanelLayouts(localStorage);

const SPLASH_MIN_MS = 970;
const mountedAt = performance.now();

function hideSplash() {
  const el = document.getElementById("splash");
  if (!el) return;
  const waited = performance.now() - mountedAt;
  const remaining = Math.max(0, SPLASH_MIN_MS - waited);
  setTimeout(() => {
    el.classList.add("fade-out");
    el.addEventListener("transitionend", () => el.remove(), { once: true });
  }, remaining);
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <HashRouter>
      <App />
    </HashRouter>
  </React.StrictMode>,
);

// React schedules the first commit on the next microtask; wait for the paint
// that follows before fading the splash.
requestAnimationFrame(() => requestAnimationFrame(hideSplash));
