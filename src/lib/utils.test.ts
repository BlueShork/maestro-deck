// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

import { describe, it, expect } from "vitest";
import { cn, flowUrl } from "./utils";

describe("flowUrl", () => {
  it("extracts the url header", () => {
    expect(flowUrl("url: https://example.com\n---\n- launchApp")).toBe("https://example.com");
  });
  it("returns undefined when absent", () => {
    expect(flowUrl("appId: com.x\n---\n- launchApp")).toBeUndefined();
  });
});

describe("cn", () => {
  it("joins truthy class names", () => {
    expect(cn("a", "b", "c")).toBe("a b c");
  });

  it("filters falsy values", () => {
    expect(cn("a", false, null, undefined, "", "b")).toBe("a b");
  });

  it("flattens arrays and objects (clsx semantics)", () => {
    expect(cn(["a", "b"], { c: true, d: false })).toBe("a b c");
  });

  it("merges conflicting tailwind utilities — last wins", () => {
    expect(cn("p-2", "p-4")).toBe("p-4");
    expect(cn("text-red-500", "text-blue-500")).toBe("text-blue-500");
  });

  it("preserves non-conflicting tailwind utilities", () => {
    expect(cn("p-2", "m-4")).toBe("p-2 m-4");
  });

  it("returns empty string for no input", () => {
    expect(cn()).toBe("");
  });
});

describe("cn with the app's design tokens", () => {
  it("lets a variant's custom colour replace the base one", () => {
    expect(cn("bg-primary text-primary-foreground", "bg-brand text-brand-foreground")).toBe(
      "bg-brand text-brand-foreground",
    );
    expect(cn("hover:bg-primary/90", "hover:bg-brand/90")).toBe("hover:bg-brand/90");
  });

  it("never treats a font size and a custom text colour as a conflict", () => {
    expect(cn("text-sm", "text-brand-foreground")).toBe("text-sm text-brand-foreground");
    expect(cn("text-muted-foreground", "text-xs")).toBe("text-muted-foreground text-xs");
    expect(cn("text-xs", "text-sm")).toBe("text-sm");
  });

  it("merges custom font families and radii", () => {
    expect(cn("font-sans", "font-display")).toBe("font-display");
    expect(cn("font-mono", "font-medium")).toBe("font-mono font-medium");
    expect(cn("rounded-md", "rounded-lg")).toBe("rounded-lg");
    expect(cn("rounded-md", "rounded-none")).toBe("rounded-none");
  });

  it("keeps variants apart and merges within a variant", () => {
    expect(cn("focus-visible:ring-1", "focus-visible:ring-2")).toBe("focus-visible:ring-2");
    expect(cn("focus-visible:ring-1 focus-visible:ring-ring", "focus-visible:ring-brand")).toBe(
      "focus-visible:ring-1 focus-visible:ring-brand",
    );
    expect(cn("hover:bg-accent", "bg-secondary")).toBe("hover:bg-accent bg-secondary");
    expect(cn("data-[active]:bg-accent", "data-[active]:bg-brand")).toBe("data-[active]:bg-brand");
  });

  it("lets a size override win over the button defaults", () => {
    expect(cn("h-8 px-3 text-sm", "h-7 px-2 text-xs")).toBe("h-7 px-2 text-xs");
    expect(cn("h-8 w-8", "h-6")).toBe("w-8 h-6");
  });

  it("merges arbitrary values with their scale", () => {
    expect(cn("shadow-[0_20px_40px_-16px_rgba(0,0,0,0.6)]", "shadow-none")).toBe("shadow-none");
    expect(cn("w-[320px]", "w-full")).toBe("w-full");
    expect(cn("p-2", "px-[7px]")).toBe("p-2 px-[7px]");
  });
});

describe("cn with Tailwind v4 utilities", () => {
  it("knows outline-hidden and outline-none are the same property", () => {
    expect(cn("focus-visible:outline-hidden", "focus-visible:outline-none")).toBe(
      "focus-visible:outline-none",
    );
    expect(cn("outline-none", "outline-hidden")).toBe("outline-hidden");
  });
});
