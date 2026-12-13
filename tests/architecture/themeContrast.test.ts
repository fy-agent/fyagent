import { describe, expect, it } from "vitest";

import {
  assertContrastGate,
  assertRepositoryContrastGate,
  circularHueDistanceDeg,
  compositeOver,
  contrastRatio,
  evaluateContrastGate,
  loadRepositoryContrastInput,
  parseCssColor,
  parseThemeTokens,
  relativeLuminance,
  resolveTokenColor,
  type Category,
  type GateInput,
} from "./themeContrast";

const TOKENS = `
:root {
  --fy-bg-canvas: #f5f5f1; --fy-surface-primary: #ffffff; --fy-surface-subtle: #faf9f6;
  --fy-surface-dialog: #ffffff; --fy-scrim: rgba(20, 22, 21, 0.42);
  --fy-border-subtle: #dfe4df; --fy-border-control: #6e7a73;
  --fy-text-primary: #191d1b; --fy-text-secondary: #555f59;
  --fy-accent: #1d56c9; --fy-accent-ink: #ffffff; --fy-focus: var(--fy-accent);
  --fy-status-ok: #15803d; --fy-status-warn: #925000; --fy-status-danger: #b42335;
  --fy-brand-badge-surface: transparent;
}
:root[data-theme="dark"] {
  --fy-bg-canvas: #141615; --fy-surface-primary: #1d201f; --fy-surface-subtle: #242826;
  --fy-surface-dialog: #1e2221; --fy-scrim: rgba(0, 0, 0, 0.62);
  --fy-border-subtle: #353c38; --fy-border-control: #7b8880;
  --fy-text-primary: #f1f4f1; --fy-text-secondary: #adb8b1;
  --fy-accent: #6da6ff; --fy-accent-ink: #0f172a;
  --fy-status-ok: #4ade80; --fy-status-warn: #f2ba69; --fy-status-danger: #ff8995;
  --fy-brand-badge-surface: #f1f4f1;
}
@media (prefers-contrast: more) {
  :root, :root[data-theme="dark"] { --fy-border-subtle: var(--fy-border-control); }
}
@media (prefers-reduced-transparency: reduce) {
  :root { --fy-scrim: rgba(20, 22, 21, 0.72); --fy-modal-blur: 0px; --fy-surface-blur: 0px; }
  :root[data-theme="dark"] { --fy-scrim: rgba(0, 0, 0, 0.82); }
}`;

const STYLES = `
:focus-visible { outline: 2px solid var(--fy-focus); }
.fy-control-button { border: 1px solid var(--fy-border-control); color: var(--fy-text-primary); background: var(--fy-surface-primary); }
.fy-control-button-primary { border-color: var(--fy-accent); color: var(--fy-accent-ink); background: var(--fy-accent); }
.fy-control-button-primary:disabled { border-color: var(--fy-border-control); color: var(--fy-text-secondary); background: var(--fy-surface-subtle); }
.fy-control-input { border: 1px solid var(--fy-border-control); color: var(--fy-text-primary); background: var(--fy-surface-primary); }
.fy-control-input[aria-invalid="true"] { border-color: var(--fy-status-danger); }
.fy-control-switch { border: 0; background: var(--fy-surface-subtle); box-shadow: inset 0 0 0 1px var(--fy-border-control); }
.fy-feature-tab[aria-selected="true"] { color: var(--fy-text-primary); background: var(--fy-surface-primary); }
.fy-toast { border: 1px solid var(--fy-border-control); color: var(--fy-text-primary); background: var(--fy-surface-dialog); backdrop-filter: none; }
:root[data-theme="dark"] .fy-catalog-brand-frame { background: var(--fy-brand-badge-surface); }
@media (forced-colors: active) {
  .fy-frosted-surface { background: Canvas; backdrop-filter: none; }
  .fy-control-dialog { border: 2px solid CanvasText; }
  .fy-control-button { border-color: ButtonText; }
}`;

const SVG =
  '<svg fill="currentColor" viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>';

const fixture = (tokensCss = TOKENS, styles = STYLES): GateInput => ({
  tokensCss,
  stylesheets: [
    { path: "src/app/styles/tokens.css", content: tokensCss },
    { path: "src/app/styles/controls.css", content: styles },
  ],
  brandSvgs: [{ path: "src/shared/assets/agents/codex.svg", content: SVG }],
});

describe("WCAG math & color resolution", () => {
  it("computes unrounded cutoffs, compositing, color-mix, and hue delta", () => {
    const white = parseCssColor("#ffffff");
    const black = parseCssColor("#000000");
    const nearText = parseCssColor("#767776");
    const nearBorder = parseCssColor("#959594");
    expect(white && black && nearText && nearBorder).toBeTruthy();
    if (!white || !black || !nearText || !nearBorder) return;

    expect(relativeLuminance(black)).toBe(0);
    expect(relativeLuminance(white)).toBe(1);
    expect(contrastRatio(white, black)).toBe(21);
    expect(contrastRatio(white, nearText)).toBeLessThan(4.5);
    expect(contrastRatio(white, nearText).toFixed(2)).toBe("4.50");
    expect(contrastRatio(white, nearBorder)).toBeLessThan(3);
    expect(contrastRatio(white, nearBorder).toFixed(2)).toBe("3.00");
    expect(
      parseCssColor("color-mix(in srgb, #15803d 14%, transparent)")?.a,
    ).toBeCloseTo(0.14, 4);
    expect(compositeOver({ r: 20, g: 22, b: 21, a: 0.42 }, white).a).toBe(1);
    expect(circularHueDistanceDeg(350, 15)).toBe(25);
  });
});

describe("AC-B1 contrast gate — compliant & non-hardcoded palettes", () => {
  it("passes compliant dual-theme, high-contrast, reduced-transparency, and forced-colors fixtures", () => {
    const r = assertContrastGate(fixture());
    expect(r.passed).toBe(true);
    expect(r.violations).toEqual([]);
    expect(r.checkedPairs).toBeGreaterThan(50);
  });

  it("passes an alternative valid palette without hardcoding reference hex values", () => {
    const alt = TOKENS.replace("#f5f5f1", "#f0f3f7")
      .replace("#ffffff", "#fcfdff")
      .replace("#6e7a73", "#647080")
      .replace("#1d56c9", "#1b4fd8")
      .replace("#141615", "#0f1217")
      .replace("#1d201f", "#171b22")
      .replace("#7b8880", "#7d8999");
    expect(assertContrastGate(fixture(alt)).passed).toBe(true);
  });
});

describe("AC-B1 contrast gate — forged bad samples (red tests)", () => {
  const tok = (a: string, b: string) => () => fixture(TOKENS.replace(a, b));
  const addCss = (extra: string) => () =>
    fixture(TOKENS, `${STYLES}\n${extra}`);
  const subCss = (a: string | RegExp, b: string) => () =>
    fixture(TOKENS, STYLES.replace(a, b));

  const cases: readonly [string, () => GateInput, readonly Category[]][] = [
    ["light text 4.496:1 (< 4.5)", tok("#555f59", "#767776"), ["low-text"]],
    ["dark text < 4.5", tok("#adb8b1", "#68706b"), ["low-text"]],
    ["border 2.998:1 (< 3.0)", tok("#6e7a73", "#959594"), ["low-border"]],
    [
      "flipped light theme polarity",
      tok("--fy-bg-canvas: #f5f5f1;", "--fy-bg-canvas: #141615;"),
      ["polarity"],
    ],
    [
      "suppressed :focus-visible",
      addCss(":focus-visible { outline: none; }"),
      ["low-focus"],
    ],
    [
      "dark prefers-contrast: more shadowed by specificity",
      tok(':root, :root[data-theme="dark"]', ":root"),
      ["low-border"],
    ],
    [
      "missing forced-colors & reduced-transparency",
      () =>
        fixture(
          TOKENS.split("@media (prefers-reduced-transparency:")[0],
          STYLES.split("@media (forced-colors:")[0],
        ),
      ["a11y-mode"],
    ],
    [
      "decorative --fy-border-subtle direct & aliased on controls",
      addCss(
        ".fy-control-input { border: 1px solid var(--fy-border-subtle); }\n" +
          ".fy-icon-button { --fy-edge: var(--fy-border-subtle); border-color: var(--fy-edge); }",
      ),
      ["decorative-border", "low-border"],
    ],
    [
      "non-opaque dialog, backdrop-filter blur & color-mix transparent",
      () =>
        fixture(
          TOKENS.replace(
            "--fy-surface-dialog: #ffffff;",
            "--fy-surface-dialog: rgba(255,255,255,0.74);",
          ),
          `${STYLES}\n.fy-toast { backdrop-filter: blur(12px); }\n` +
            ".fy-pill { background: color-mix(in srgb, var(--fy-status-ok) 14%, transparent); }",
        ),
      ["non-opaque"],
    ],
    [
      "whole-element opacity < 1 degrading disabled button contrast",
      subCss(
        /\.fy-control-button-primary:disabled[^\n]+/,
        ".fy-control-button-primary:disabled { color: var(--fy-accent-ink); border-color: var(--fy-accent); background: var(--fy-accent); opacity: 0.55; }",
      ),
      ["non-opaque", "low-text", "low-border"],
    ],
    [
      "missing token & undeclared var(--fy-control)",
      () =>
        fixture(
          TOKENS.replace("--fy-border-control: #6e7a73;", ""),
          `${STYLES}\n.fy-card { background: var(--fy-control); }`,
        ),
      ["missing-token"],
    ],
    [
      "conflated accent and status-ok hue",
      tok("#15803d", "#1e5f74"),
      ["accent-status"],
    ],
    [
      "unadapted monochrome SVG in dark mode",
      subCss(/:root\[data-theme="dark"\] \.fy-catalog-brand-frame[^\n]+/, ""),
      ["brand-svg"],
    ],
  ];

  it.each(cases)("rejects %s", (label, makeInput, expected) => {
    const input = makeInput();
    const r = evaluateContrastGate(input);
    expect(r.passed).toBe(false);
    expect(() => assertContrastGate(input)).toThrow(
      /AC-B1 contrast gate failed/,
    );
    const cats = new Set(r.violations.map((v) => v.category));
    for (const c of expected) {
      expect(cats.has(c), `${label}: missing "${c}"`).toBe(true);
    }
  });
});

describe("live repository AC-B1 contrast gate (src/)", () => {
  it("parses live light & dark base tokens in src/app/styles/tokens.css with valid contrast", () => {
    const maps = parseThemeTokens(loadRepositoryContrastInput().tokensCss);
    for (const mode of ["light", "dark"] as const) {
      const m = maps[mode];
      const get = (k: string) => resolveTokenColor(m.get(k) ?? "", m).color;
      const [bg, text, sub, border, accent, ink] = [
        "--fy-surface-primary",
        "--fy-text-primary",
        "--fy-text-secondary",
        "--fy-border-control",
        "--fy-accent",
        "--fy-accent-ink",
      ].map(get);
      expect(bg && text && sub && border && accent && ink).toBeTruthy();
      if (!bg || !text || !sub || !border || !accent || !ink) continue;
      expect(contrastRatio(text, bg)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(sub, bg)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(ink, accent)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(border, bg)).toBeGreaterThanOrEqual(3);
    }
  });

  it("enforces full AC-B1 contrast, opacity, high-contrast, and decorative-border gate on actual src/", () => {
    const r = assertRepositoryContrastGate();
    expect(r.passed).toBe(true);
    expect(r.violations).toEqual([]);
  });
});
