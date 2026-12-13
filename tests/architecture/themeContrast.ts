import fs from "node:fs";
import path from "node:path";
import postcss, { type AtRule, type Declaration, type Rule } from "postcss";

export type Mode = "light" | "dark" | "light-hc" | "dark-hc";
export type Category =
  | "missing-token"
  | "polarity"
  | "non-opaque"
  | "a11y-mode"
  | "decorative-border"
  | "low-text"
  | "low-border"
  | "low-focus"
  | "accent-status"
  | "brand-svg";
export type Rgba = { r: number; g: number; b: number; a: number };
export type Sheet = { path: string; content: string };
export type GateInput = {
  tokensCss: string;
  stylesheets: readonly Sheet[];
  brandSvgs?: readonly Sheet[];
};
export type Violation = {
  category: Category;
  mode: Mode | "all";
  target: string;
  file: string;
  message: string;
};
export type AuditReport = {
  passed: boolean;
  checkedPairs: number;
  violations: Violation[];
};

const fy = (k: string) => (k.startsWith("--") ? k : `--fy-${k}`);
const words = (s: string) => s.trim().split(/\s+/);
const clamp = (v: number, lo: number, hi: number) =>
  Math.min(hi, Math.max(lo, v));
const MODES: readonly Mode[] = ["light", "dark", "light-hc", "dark-hc"];
const BASE = ["light", "dark"] as const;

const REQUIRED = words(
  "bg-canvas surface-primary surface-subtle surface-dialog scrim " +
    "border-subtle border-control text-primary text-secondary " +
    "accent accent-ink status-ok status-warn status-danger",
).map(fy);
const S4 = words("bg-canvas surface-primary surface-subtle surface-dialog");
const S_ALL = [
  ...S4,
  ...words(
    "surface-inset surface-hover surface-input surface-popup dialog-surface " +
      "selected selected-bg status-ok-bg warning-soft danger-surface " +
      "danger-soft code-surface code-header",
  ),
];
const GROUPS: Record<string, readonly string[]> = {
  "@S": S4,
  "@P": ["surface-primary", "surface-subtle"],
  "@T": [...S4, "surface-inset", "surface-hover", "selected-bg"],
};
const DECORATIVE = new Set(words("border-subtle border divider").map(fy));

// Table: "[hc:]fg(|fallback) -> bgTokens | minRatio | category"
const TOKEN_RULES = [
  "text-primary -> @T selected | 4.5 | low-text",
  "text-secondary -> @T | 4.5 | low-text",
  "text-tertiary -> @P surface-inset surface-hover | 4.5 | low-text",
  "text-disabled -> @P | 4.5 | low-text",
  "accent-ink -> accent accent-hover | 4.5 | low-text",
  "accent-text -> @P selected-bg selected | 4.5 | low-text",
  "status-ok -> @S status-ok-bg | 4.5 | low-text",
  "status-warn -> @S warning-soft | 4.5 | low-text",
  "status-danger -> @S danger-surface danger-soft | 4.5 | low-text",
  "code-text -> code-surface code-header | 4.5 | low-text",
  "code-muted -> code-surface code-header | 4.5 | low-text",
  "border-control -> @S surface-inset surface-hover | 3 | low-border",
  "accent -> @S | 3 | low-border",
  "selected-border -> @P selected-bg | 3 | low-border",
  "status-danger -> @S | 3 | low-border",
  "switch-thumb-off -> switch-track-off | 3 | low-border",
  "switch-thumb-on -> switch-track-on | 3 | low-border",
  "hc:border-subtle -> @S | 3 | low-border",
  "focus-ring|focus|accent -> @S | 3 | low-focus",
];

const NAMED: Record<string, Rgba> = {
  transparent: { r: 0, g: 0, b: 0, a: 0 },
  black: { r: 0, g: 0, b: 0, a: 1 },
  white: { r: 255, g: 255, b: 255, a: 1 },
};
const MEDIA_PATTERNS = [
  ["hc", /prefers-contrast\s*:\s*more/],
  ["rt", /prefers-reduced-transparency\s*:\s*reduce/],
  ["forced", /forced-colors\s*:\s*active/],
] as const;
const SYS_RE =
  /\b(?:Canvas|CanvasText|ButtonText|ButtonFace|Highlight|Field)\b/i;
const CTRL_RE =
  /^(?:button|input|select|textarea)(?=$|[:.[])|\.(?:fy-control-(?:button(?:-primary|-danger|-ghost)?|input|select|textarea|checkbox|switch|secret-toggle|dialog-close)|fy-feature-(?:search-clear|tab|target-option)|fy-icon-button|fy-glass-button|fy-provider-chip|fy-radio-card|fy-session-item-card|fy-undo-toast-close|fy-first-use-(?:choice|quick-goal)|fy-preset-batch-card|fy-agent-(?:target-option|source-link-card)|fy-models-(?:probe-filter|chip-remove)|fy-prompts-(?:app-pill|target-chip)|fy-catalog-list-item|fy-matrix-draft-remove)(?=$|[:.[])|:(?:disabled|focus-visible)\b|\[aria-(?:disabled|invalid|pressed|selected|checked)=/;
const CORE_RE =
  /^\.fy-(?:control-(?:button|input|select|textarea|checkbox|switch|notice|field-error)|feature-tab|dialog-target-material|toast)\b/;
const DLG_RE =
  /\.fy-(?:control-dialog(?:-header|-actions)?|dialog-target-material|frosted-surface|popover|tooltip|toast|undo-toast)(?=$|[:.[\s>+~])/;
const COLOR_PROPS = new Set(
  words(
    "color background background-color border border-color " +
      "border-top-color border-right-color border-bottom-color " +
      "border-left-color outline outline-color fill stroke",
  ),
);
const VAR_RE = /var\(\s*(--[\w-]+)\s*(?:,\s*((?:[^()]|\([^()]*\))*))?\)/g;
const MODE_DST: Record<string, readonly Mode[]> = {
  "none:L": MODES,
  "none:D": ["dark", "dark-hc"],
  "hc:L": ["light-hc", "dark-hc"],
  "hc:D": ["dark-hc"],
};
const CORE_CSS = words(
  "tokens globals motion shell controls features appearance",
).map((n) => `src/app/styles/${n}.css`);

const pct = (s: string, scale: number) =>
  s.endsWith("%") ? (Number(s.slice(0, -1)) / 100) * scale : Number(s);
const cleanVal = (s: string) => s.trim().replace(/\s*!important$/i, "");
const isBg = (p: string) => p === "background" || p === "background-color";
const isBorder = (p: string) => p === "border" || p === "border-color";
const isRing = (v: string) =>
  /\binset\b/i.test(v) && /\b0\s+0\s+0\s+\d/.test(v);
const loc = (f: string, d: Declaration) =>
  d.source?.start?.line ? `${f}:${d.source.start.line}` : f;

export function parseCssColor(raw: string): Rgba | null {
  const s = cleanVal(raw).toLowerCase();
  if (!s) return null;
  if (s in NAMED) return NAMED[s];
  const hex = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.exec(s)?.[1];
  if (hex) {
    const f = hex.length <= 4 ? [...hex].map((c) => c + c).join("") : hex;
    const h = (i: number) => parseInt(f.slice(i, i + 2), 16);
    return { r: h(0), g: h(2), b: h(4), a: f.length === 8 ? h(6) / 255 : 1 };
  }
  const rgb = /^rgba?\(([^)]+)\)$/.exec(s);
  if (rgb) {
    const [head, sa] = rgb[1].split("/");
    const p = head.includes(",") ? head.split(",") : words(head);
    const a = pct((sa ?? p[3] ?? "1").trim(), 1);
    if (p.length < 3 || p.length > 4 || !Number.isFinite(a)) return null;
    const c = p.slice(0, 3).map((t) => clamp(pct(t.trim(), 255), 0, 255));
    if (c.some(Number.isNaN)) return null;
    return { r: c[0], g: c[1], b: c[2], a: clamp(a, 0, 1) };
  }
  const mix = /^color-mix\(\s*in\s+srgb\s*,([\s\S]+)\)$/.exec(s);
  if (!mix) return null;
  const stops = mix[1].split(/,(?![^(]*\))/).map((seg) => {
    const m = /(\d+(?:\.\d+)?)%/.exec(seg);
    const c = parseCssColor(seg.replace(/\d+(?:\.\d+)?%/, ""));
    return c
      ? ([c, m ? clamp(Number(m[1]), 0, 100) : undefined] as const)
      : null;
  });
  if (stops.length !== 2 || !stops[0] || !stops[1]) return null;
  const [[c1, w1], [c2, w2]] = [stops[0], stops[1]];
  const p1 = w1 ?? (w2 !== undefined ? 100 - w2 : 50);
  const p2 = w2 ?? 100 - p1;
  const sum = p1 + p2;
  const pmA = sum > 0 ? (c1.a * p1 + c2.a * p2) / sum : 0;
  if (pmA <= 0) return NAMED.transparent;
  const ch = (k: "r" | "g" | "b") =>
    (c1[k] * c1.a * p1 + c2[k] * c2.a * p2) / (sum * pmA);
  const a = clamp(pmA * Math.min(1, sum / 100), 0, 1);
  return { r: ch("r"), g: ch("g"), b: ch("b"), a };
}

export function compositeOver(fg: Rgba, bg: Rgba): Rgba {
  const a = fg.a + bg.a * (1 - fg.a);
  if (a <= 0) return NAMED.transparent;
  const k = (f: number, b: number) => (f * fg.a + b * bg.a * (1 - fg.a)) / a;
  return { r: k(fg.r, bg.r), g: k(fg.g, bg.g), b: k(fg.b, bg.b), a };
}

export function relativeLuminance({ r, g, b }: Rgba): number {
  const lin = (v: number) =>
    v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4;
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

export function contrastRatio(a: Rgba, b: Rgba): number {
  const [l1, l2] = [relativeLuminance(a), relativeLuminance(b)];
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function rgbToHsl({ r, g, b }: Rgba) {
  const [rn, gn, bn] = [r / 255, g / 255, b / 255];
  const [max, min] = [Math.max(rn, gn, bn), Math.min(rn, gn, bn)];
  const [l, d] = [(max + min) / 2, max - min];
  if (d === 0) return { h: 0, s: 0 };
  const h =
    max === rn
      ? (((gn - bn) / d) % 6) * 60
      : max === gn
        ? ((bn - rn) / d + 2) * 60
        : ((rn - gn) / d + 4) * 60;
  return { h: (h + 360) % 360, s: d / (1 - Math.abs(2 * l - 1)) };
}

export function circularHueDistanceDeg(a: number, b: number): number {
  const d = Math.abs((((a - b) % 360) + 360) % 360);
  return Math.min(d, 360 - d);
}

export function resolveTokenColor(
  expr: string,
  tokens: ReadonlyMap<string, string>,
  local?: ReadonlyMap<string, string>,
) {
  const refs: string[] = [];
  const missing: string[] = [];
  let res = cleanVal(expr);
  for (let i = 0; i < 10 && res.includes("var("); i += 1) {
    const next = res.replace(VAR_RE, (...args) => {
      const name = String(args[1]);
      const fb = args[2] as string | undefined;
      refs.push(name);
      const val = local?.get(name) ?? tokens.get(name);
      if (val !== undefined) return val;
      if (fb !== undefined) return fb.trim();
      if (name.startsWith("--fy-")) missing.push(name);
      return "";
    });
    if (next === res) break;
    res = next;
  }
  const direct = parseCssColor(res);
  if (direct || /gradient\(/i.test(res))
    return { color: direct, refs, missing };
  const parts = res.split(/\s+(?![^(]*\))/).reverse();
  return {
    color: parts.map(parseCssColor).find(Boolean) ?? null,
    refs,
    missing,
  };
}

const getC = (m: ReadonlyMap<string, string>, k: string) => {
  const v = m.get(fy(k));
  return v ? resolveTokenColor(v, m).color : null;
};
const fade = (c: Rgba, bg: Rgba, op: number) =>
  op < 1 ? compositeOver({ ...c, a: op }, bg) : c;

function mediaKind(rule: Rule): "none" | "hc" | "rt" | "forced" | "skip" {
  for (let p = rule.parent; p && p.type !== "root"; p = p.parent) {
    if (p.type !== "atrule") continue;
    const at = p as AtRule;
    if (at.name.toLowerCase() !== "media") return "skip";
    const s = at.params.toLowerCase();
    return MEDIA_PATTERNS.find(([, re]) => re.test(s))?.[0] ?? "skip";
  }
  return "none";
}

export function parseThemeTokens(
  css: string,
): Record<Mode, Map<string, string>> {
  const out: Record<Mode, Map<string, string>> = {
    light: new Map(),
    dark: new Map(),
    "light-hc": new Map(),
    "dark-hc": new Map(),
  };
  const rank = new Map<string, number>();
  let ord = 0;
  postcss.parse(css).walkRules((rule) => {
    const media = mediaKind(rule);
    if (media !== "none" && media !== "hc") return;
    for (const raw of rule.selectors) {
      const sel = raw.trim().replace(/\s+/g, "").replace(/'/g, '"');
      const side =
        sel === ":root" ? "L" : sel === ':root[data-theme="dark"]' ? "D" : "";
      if (!side) continue;
      const spec = side === "D" ? 2 : 1;
      rule.walkDecls(/^--/, (d) => {
        ord += 1;
        const score = spec * 1e6 + ord;
        for (const m of MODE_DST[`${media}:${side}`]) {
          const k = `${m}:${d.prop}`;
          if (score >= (rank.get(k) ?? 0)) {
            rank.set(k, score);
            out[m].set(d.prop, d.value.trim());
          }
        }
      });
    }
  });
  return out;
}

type State = {
  maps: Record<Mode, Map<string, string>>;
  violations: Violation[];
  pairs: number;
  file: string;
  darkInvert: boolean;
  darkPlate: Rgba | null;
  focus: { val: string; file: string; local: Map<string, string> } | null;
  a11y: { hc: boolean; forced: boolean; sys: boolean; rt: boolean };
};

function fail(
  st: State,
  category: Category,
  mode: Mode | "all",
  target: string,
  message: string,
) {
  st.violations.push({ category, mode, target, file: st.file, message });
}

function check(
  st: State,
  cat: Category,
  mode: Mode,
  target: string,
  fg: Rgba,
  bg: Rgba,
  min: number,
) {
  st.pairs += 1;
  const r = contrastRatio(compositeOver(fg, bg), bg);
  if (r < min) fail(st, cat, mode, target, `${r.toFixed(4)}<${min}`);
}

function auditTokens(st: State) {
  for (const mode of BASE) {
    const m = st.maps[mode];
    for (const t of REQUIRED) {
      if (!getC(m, t)) fail(st, "missing-token", mode, t, `Missing ${t}`);
    }
    const [cv, pr, sc, ac, ok] = words(
      "bg-canvas surface-primary scrim accent status-ok",
    ).map((k) => getC(m, k));
    if (cv && pr) {
      const okPol =
        mode === "light"
          ? relativeLuminance(cv) > 0.5 && relativeLuminance(pr) > 0.5
          : relativeLuminance(cv) < 0.15 && relativeLuminance(pr) < 0.15;
      if (!okPol) fail(st, "polarity", mode, "--fy-bg-canvas", `Bad ${mode}`);
    }
    if (sc && (sc.a < 0.2 || sc.a > 0.85)) {
      fail(st, "non-opaque", mode, "--fy-scrim", `a=${sc.a.toFixed(2)}`);
    }
    if (ac && ok) {
      const okH = rgbToHsl(ok);
      const d = circularHueDistanceDeg(rgbToHsl(ac).h, okH.h);
      st.pairs += 1;
      const bad = okH.h < 95 || okH.h > 165 || okH.s < 0.25 || d < 45;
      if (bad)
        fail(st, "accent-status", mode, "--fy-accent", `Δ=${d.toFixed(1)}°`);
    }
  }
  for (const mode of MODES) {
    const m = st.maps[mode];
    for (const k of S_ALL) {
      const c = getC(m, k);
      if (c && c.a < 1 - 1e-6)
        fail(st, "non-opaque", mode, fy(k), `a=${c.a.toFixed(3)}`);
    }
    for (const row of TOKEN_RULES) {
      const [spec, minStr, cat] = row.split(" | ");
      const [fgRaw, bgRaw] = spec.split(" -> ");
      if (fgRaw.startsWith("hc:") && !mode.endsWith("-hc")) continue;
      const fgK = fgRaw
        .replace(/^hc:/, "")
        .split("|")
        .find((k) => m.has(fy(k)));
      const fg = fgK ? getC(m, fgK) : null;
      if (!fgK || !fg) continue;
      const min = Number(minStr);
      for (const bgK of words(bgRaw).flatMap((k) => GROUPS[k] ?? [k])) {
        const bg = getC(m, bgK);
        if (bg && bg.a >= 1 - 1e-6) {
          check(
            st,
            cat as Category,
            mode,
            `${fy(fgK)}/${fy(bgK)}`,
            fg,
            bg,
            min,
          );
        }
      }
    }
  }
}

function auditRule(rule: Rule, sheetPath: string, st: State) {
  const media = mediaKind(rule);
  if (media === "skip") return;
  const local = new Map<string, string>();
  const decls: Declaration[] = [];
  rule.walkDecls((d) => {
    if (!d.prop.startsWith("--")) {
      decls.push(d);
      return;
    }
    const v = d.value.trim();
    local.set(d.prop, v);
    const badBlur =
      media === "rt" &&
      /^--fy-(?:modal|surface)-blur$/.test(d.prop) &&
      !/^0(?:px)?$/i.test(v);
    if (badBlur) {
      st.file = loc(sheetPath, d);
      fail(st, "non-opaque", "all", d.prop, `blur=${v}`);
    }
  });
  const sels = rule.selectors.map((s) => s.trim().replace(/\s+/g, " "));
  const isTmp = sels.every((s) => /leaving|dialog-source-material/.test(s));
  const isOvl = sels.every((s) => /overlay|scrim/i.test(s));
  const isCtrl = sels.some((s) =>
    CTRL_RE.test(s.split(/[\s>+~]+(?![^[]*])/).at(-1) ?? ""),
  );
  const isDlg = sels.some((s) => DLG_RE.test(s));
  const isDarkSvg =
    sels.some((s) => s.includes('data-theme="dark"')) &&
    sels.some((s) =>
      /brand|monochrome|provider-mark|assignment-icon|chip-icon/i.test(s),
    );

  let rColor: [string, string] | undefined;
  let rBg: string | undefined;
  let rBorder: [string, string] | undefined;
  let rOp = 1;

  for (const d of decls) {
    const prop = d.prop.toLowerCase();
    const val = d.value.trim();
    const sel = rule.selector;
    st.file = loc(sheetPath, d);
    if (isDarkSvg && prop === "filter" && /invert\(/i.test(val))
      st.darkInvert = true;
    if (isDarkSvg && isBg(prop)) {
      const c = resolveTokenColor(val, st.maps.dark, local).color;
      if (c && c.a >= 1 - 1e-6) st.darkPlate = c;
    }
    const isFocus =
      media === "none" &&
      sels.includes(":focus-visible") &&
      /^outline(-color)?$/.test(prop);
    if (isFocus) st.focus = { val, file: st.file, local };
    if (prop === "color") rColor = [val, st.file];
    if (isBg(prop)) rBg = val;
    if (isBorder(prop)) {
      rBorder = /^(?:0|none)$/i.test(val) ? undefined : [val, st.file];
    }
    if (prop === "box-shadow" && isRing(val)) rBorder = [val, st.file];
    if (prop === "opacity" && Number.isFinite(Number(val))) rOp = Number(val);
    if (/^(?:-webkit-)?backdrop-filter$/.test(prop)) {
      if (cleanVal(val).toLowerCase() !== "none")
        fail(st, "non-opaque", "all", sel, `${prop}: ${val}`);
      continue;
    }
    if (media === "forced" || isTmp) continue;
    if (COLOR_PROPS.has(prop)) {
      for (const miss of resolveTokenColor(val, st.maps.light, local).missing) {
        fail(
          st,
          "missing-token",
          "all",
          `${sel}(${prop})`,
          `Undeclared ${miss}`,
        );
      }
      if (isBg(prop) && !isOvl) {
        for (const mode of BASE) {
          const c = resolveTokenColor(val, st.maps[mode], local).color;
          if (c && c.a > 0 && c.a < 1 - 1e-6) {
            fail(st, "non-opaque", mode, sel, `a=${c.a.toFixed(3)}`);
            break;
          }
        }
      }
    }
    const edge = isBorder(prop) || (prop === "box-shadow" && isRing(val));
    if (isCtrl && media === "none" && edge && !/^(?:0|none)$/i.test(val)) {
      const bad = resolveTokenColor(val, st.maps.light, local).refs.find((r) =>
        DECORATIVE.has(r),
      );
      if (bad) fail(st, "decorative-border", "all", sel, `Uses ${bad}`);
    }
    if (prop === "opacity" && (isCtrl || isDlg) && !isOvl && rOp < 1 - 1e-6) {
      fail(st, "non-opaque", "all", sel, `opacity=${val}`);
    }
  }

  const isCore =
    media === "none" &&
    sels.some(
      (s) => CORE_RE.test(s) && !s.includes(" ") && !s.includes("::after"),
    );
  if (!isCore || (!rColor && !rBorder)) return;
  for (const mode of BASE) {
    const m = st.maps[mode];
    const pBg = getC(m, "surface-primary");
    if (!pBg) continue;
    const rawBg = rBg ? resolveTokenColor(rBg, m, local).color : null;
    const lBg = rawBg && rawBg.a > 0 ? compositeOver(rawBg, pBg) : pBg;
    const eBg = fade(lBg, pBg, rOp);
    if (rColor && !sels.every((s) => s.startsWith(".fy-control-checkbox"))) {
      const fg = resolveTokenColor(rColor[0], m, local).color;
      st.file = rColor[1];
      if (fg)
        check(
          st,
          "low-text",
          mode,
          rule.selector,
          fade(compositeOver(fg, lBg), pBg, rOp),
          eBg,
          4.5,
        );
    }
    if (rBorder) {
      const b = resolveTokenColor(rBorder[0], m, local).color;
      if (b && b.a > 0) {
        st.pairs += 1;
        st.file = rBorder[1];
        const r = Math.max(
          contrastRatio(fade(compositeOver(b, pBg), pBg, rOp), pBg),
          contrastRatio(eBg, pBg),
        );
        if (r < 3)
          fail(st, "low-border", mode, rule.selector, `${r.toFixed(4)}<3`);
      }
    }
  }
}

function auditSvgs(svgs: readonly Sheet[], st: State) {
  for (const svg of svgs) {
    const body = svg.content.replace(
      /<(?:mask|clipPath)\b[\s\S]*?<\/(?:mask|clipPath)>/gi,
      "",
    );
    const usesCur = /\b(?:fill|stroke)\s*=\s*["']currentColor["']/i.test(body);
    const cols = [
      ...body.matchAll(/\b(?:fill|stroke|stop-color)\s*=\s*["']([^"']+)["']/gi),
    ]
      .map((m) => parseCssColor(m[1]))
      .filter((c): c is Rgba => c !== null && c.a > 0);
    if (
      !usesCur &&
      !(cols.length > 0 && cols.every((c) => rgbToHsl(c).s <= 0.15))
    )
      continue;
    st.file = svg.path;
    for (const mode of BASE) {
      const surface = getC(st.maps[mode], "surface-primary");
      if (!surface) continue;
      const bg = mode === "dark" && st.darkPlate ? st.darkPlate : surface;
      const inv = mode === "dark" && st.darkInvert && !st.darkPlate;
      const inks = [
        ...cols.map((c) =>
          inv ? { r: 255 - c.r, g: 255 - c.g, b: 255 - c.b, a: c.a } : c,
        ),
        ...(usesCur ? [inv ? NAMED.white : NAMED.black] : []),
      ];
      const best = Math.max(
        ...inks.map((c) => contrastRatio(compositeOver(c, bg), bg)),
      );
      st.pairs += 1;
      if (best < 3)
        fail(st, "brand-svg", mode, svg.path, `${best.toFixed(4)}<3`);
    }
  }
}

export function evaluateContrastGate(input: GateInput): AuditReport {
  const tf =
    input.stylesheets.find((s) => s.path.endsWith("tokens.css"))?.path ??
    "tokens.css";
  const st: State = {
    maps: parseThemeTokens(input.tokensCss),
    violations: [],
    pairs: 0,
    file: tf,
    darkInvert: false,
    darkPlate: null,
    focus: null,
    a11y: { hc: false, forced: false, sys: false, rt: false },
  };
  auditTokens(st);
  for (const sheet of input.stylesheets) {
    const root = postcss.parse(sheet.content, { from: sheet.path });
    root.walkAtRules("media", (at) => {
      const k = MEDIA_PATTERNS.find(([, re]) =>
        re.test(at.params.toLowerCase()),
      )?.[0];
      if (k) st.a11y[k] = true;
      if (k === "forced")
        at.walkDecls((d) => {
          if (SYS_RE.test(d.value)) st.a11y.sys = true;
        });
    });
    root.walkRules((rule) => auditRule(rule, sheet.path, st));
  }
  st.file = tf;
  for (const [ok, name] of [
    [st.a11y.hc, "prefers-contrast: more"],
    [st.a11y.forced && st.a11y.sys, "forced-colors: active"],
    [st.a11y.rt, "prefers-reduced-transparency: reduce"],
  ] as const) {
    if (!ok) fail(st, "a11y-mode", "all", name, `Missing ${name}`);
  }
  for (const mode of BASE) {
    st.file = st.focus?.file ?? tf;
    if (!st.focus || /^(?:none|0)$/i.test(st.focus.val)) {
      fail(st, "low-focus", mode, ":focus-visible", "Missing outline");
      continue;
    }
    const fc = resolveTokenColor(
      st.focus.val,
      st.maps[mode],
      st.focus.local,
    ).color;
    for (const k of S4) {
      const bg = getC(st.maps[mode], k);
      if (fc && bg)
        check(st, "low-focus", mode, `:focus-visible/${fy(k)}`, fc, bg, 3);
    }
  }
  auditSvgs(input.brandSvgs ?? [], st);
  return {
    passed: st.violations.length === 0 && st.pairs > 0,
    checkedPairs: st.pairs,
    violations: st.violations,
  };
}

export function assertContrastGate(input: GateInput): AuditReport {
  const r = evaluateContrastGate(input);
  if (!r.passed) {
    const lines = r.violations
      .slice(0, 80)
      .map(
        (v, i) =>
          `  ${i + 1}. [${v.category}] [${v.mode}] ${v.target} (${v.file}): ${v.message}`,
      )
      .join("\n");
    throw new Error(
      `AC-B1 contrast gate failed (${r.violations.length}/${r.checkedPairs}):\n${lines}`,
    );
  }
  return r;
}

function listFiles(root: string, dir: string, ext: string): string[] {
  const abs = path.join(root, dir);
  if (!fs.existsSync(abs)) return [];
  return (fs.readdirSync(abs, { recursive: true }) as string[])
    .filter((f) => f.toLowerCase().endsWith(ext))
    .map((f) => path.join(dir, f).split(path.sep).join("/"))
    .sort((a, b) => a.localeCompare(b, "en"));
}

export function loadRepositoryContrastInput(root = process.cwd()): GateInput {
  const read = (p: string): Sheet => ({
    path: p,
    content: fs.readFileSync(path.join(root, p), "utf8"),
  });
  const css = listFiles(root, "src", ".css").filter(
    (p) => p !== "src/app/styles/index.css",
  );
  const ordered = [
    ...CORE_CSS.filter((p) => css.includes(p)),
    ...css.filter((p) => !CORE_CSS.includes(p)),
  ];
  const svgs = listFiles(root, "src/shared/assets", ".svg");
  if (fs.existsSync(path.join(root, "assets/fyagent-y-gate.svg")))
    svgs.push("assets/fyagent-y-gate.svg");
  return {
    tokensCss: fs.readFileSync(
      path.join(root, "src/app/styles/tokens.css"),
      "utf8",
    ),
    stylesheets: ordered.map(read),
    brandSvgs: svgs.map(read),
  };
}

export const assertRepositoryContrastGate = (root?: string): AuditReport =>
  assertContrastGate(loadRepositoryContrastInput(root));
