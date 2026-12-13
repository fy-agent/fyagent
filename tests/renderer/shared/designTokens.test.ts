import fs from "node:fs";
import path from "node:path";
import postcss from "postcss";
import { expect, it } from "vitest";

function cssFiles(directory: string): string[] {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(directory, entry.name);
    return entry.isDirectory()
      ? cssFiles(file)
      : file.endsWith(".css")
        ? [file]
        : [];
  });
}

it("keeps border-radius roles in tokens, including icon and separator exceptions", () => {
  const violations: string[] = [];
  for (const file of cssFiles("src")) {
    const root = postcss.parse(fs.readFileSync(file, "utf8"), { from: file });
    root.walkDecls("border-radius", (declaration) => {
      if (declaration.value === "inherit" || declaration.value === "0") return;
      if (!declaration.value.includes("var(--fy-"))
        violations.push(
          `${file}:${declaration.source?.start?.line}: ${declaration.value}`,
        );
    });
  }
  expect(violations).toEqual([]);
});

it("keeps CSS transition and animation timings in shared motion tokens", () => {
  const violations: string[] = [];
  for (const file of cssFiles("src")) {
    if (file.endsWith("/tokens.css")) continue;
    postcss
      .parse(fs.readFileSync(file, "utf8"), { from: file })
      .walkDecls((declaration) => {
        if (
          /^(transition|animation)(-|$)/.test(declaration.prop) &&
          /\b\d+(?:\.\d+)?m?s\b/.test(declaration.value)
        ) {
          violations.push(`${file}:${declaration.prop}: ${declaration.value}`);
        }
      });
  }
  expect(violations).toEqual([]);
});

it("freezes the #509 solid warm-paper light and deep-graphite dark semantic tokens", () => {
  const tokensSource = fs.readFileSync("src/app/styles/tokens.css", "utf8");
  const root = postcss.parse(tokensSource, { from: "src/app/styles/tokens.css" });

  const collectVars = (selectorMatch: string): Map<string, string> => {
    const vars = new Map<string, string>();
    root.walkRules((rule) => {
      if (rule.parent?.type === "root" && rule.selector.trim() === selectorMatch) {
        rule.walkDecls(/^--fy-/, (decl) => {
          vars.set(decl.prop, decl.value.trim().toLowerCase());
        });
      }
    });
    return vars;
  };

  const light = collectVars(":root");
  const dark = collectVars(':root[data-theme="dark"]');

  expect(light.get("--fy-bg-canvas")).toBe("#f5f5f1");
  expect(light.get("--fy-surface-primary")).toBe("#ffffff");
  expect(light.get("--fy-surface-subtle")).toBe("#faf9f6");
  expect(light.get("--fy-surface-dialog")).toBe("#ffffff");
  expect(light.get("--fy-scrim")).toBe("rgba(20, 22, 21, 0.42)");
  expect(light.get("--fy-border-subtle")).toBe("#dfe4df");
  expect(light.get("--fy-border-control")).toBe("#6e7a73");
  expect(light.get("--fy-text-primary")).toBe("#191d1b");
  expect(light.get("--fy-text-secondary")).toBe("#555f59");
  expect(light.get("--fy-accent")).toBe("#1d56c9");
  expect(light.get("--fy-accent-ink")).toBe("#ffffff");
  expect(light.get("--fy-status-ok")).toBe("#15803d");
  expect(light.get("--fy-status-warn")).toBe("#925000");
  expect(light.get("--fy-status-danger")).toBe("#b42335");

  expect(dark.get("--fy-bg-canvas")).toBe("#141615");
  expect(dark.get("--fy-surface-primary")).toBe("#1d201f");
  expect(dark.get("--fy-surface-subtle")).toBe("#242826");
  expect(dark.get("--fy-surface-dialog")).toBe("#1e2221");
  expect(dark.get("--fy-scrim")).toBe("rgba(0, 0, 0, 0.62)");
  expect(dark.get("--fy-border-subtle")).toBe("#353c38");
  expect(dark.get("--fy-border-control")).toBe("#7b8880");
  expect(dark.get("--fy-text-primary")).toBe("#f1f4f1");
  expect(dark.get("--fy-text-secondary")).toBe("#adb8b1");
  expect(dark.get("--fy-accent")).toBe("#6da6ff");
  expect(dark.get("--fy-accent-ink")).toBe("#0f172a");
  expect(dark.get("--fy-status-ok")).toBe("#4ade80");
  expect(dark.get("--fy-status-warn")).toBe("#f2ba69");
  expect(dark.get("--fy-status-danger")).toBe("#ff8995");

  // Tightened geometry & body scale per #509
  expect(light.get("--fy-font-body")).toBe("14px");
  expect(light.get("--fy-line-body")).toBe("1.55");
  expect(light.get("--fy-radius-checkbox")).toBe("4px");
  expect(light.get("--fy-radius-control")).toBe("6px");
  expect(light.get("--fy-radius-panel")).toBe("10px");
  expect(light.get("--fy-radius-dialog")).toBe("14px");

  // Extension theme slots reserved with non-colliding accents
  const pineLight = collectVars(':root[data-theme-palette="pine"]');
  const pineDark = collectVars(
    ':root[data-theme="dark"][data-theme-palette="pine"]',
  );
  const terraLight = collectVars(':root[data-theme-palette="terracotta"]');
  const terraDark = collectVars(
    ':root[data-theme="dark"][data-theme-palette="terracotta"]',
  );
  expect(pineLight.get("--fy-accent")).toBe("#116b50");
  expect(pineDark.get("--fy-accent")).toBe("#65d6a9");
  expect(terraLight.get("--fy-accent")).toBe("#c2573a");
  expect(terraDark.get("--fy-accent")).toBe("#f08a6c");
});

it("retires blurred glass backdrop-filter across renderer stylesheets", () => {
  const violations: string[] = [];
  const scopedDirs = [
    "src/app/styles",
    "src/shared/ui",
    "src/widgets/app-shell",
    "src/pages",
  ];
  for (const dir of scopedDirs) {
    for (const file of cssFiles(dir)) {
      const root = postcss.parse(fs.readFileSync(file, "utf8"), { from: file });
      root.walkDecls(/^(?:-webkit-)?backdrop-filter$/, (decl) => {
        if (decl.value.trim() !== "none") {
          violations.push(`${file}:${decl.source?.start?.line}: ${decl.prop}: ${decl.value}`);
        }
      });
    }
  }
  expect(violations).toEqual([]);
});

it("defines read-only, disabled, invalid, focus-visible, high-contrast, and reduced-transparency control contracts", () => {
  const controlsCss = fs.readFileSync("src/app/styles/controls.css", "utf8");
  const globalsCss = fs.readFileSync("src/app/styles/globals.css", "utf8");
  const tokensCss = fs.readFileSync("src/app/styles/tokens.css", "utf8");

  expect(controlsCss).toContain("var(--fy-border-control)");
  expect(controlsCss).toContain(":read-only");
  expect(controlsCss).toContain(":disabled");
  expect(controlsCss).toContain('[aria-invalid="true"]');
  expect(controlsCss).toContain("forced-colors: active");
  expect(controlsCss).toContain("prefers-reduced-transparency: reduce");
  expect(globalsCss).toContain(":focus-visible");
  expect(globalsCss).toContain("caret-color");
  expect(tokensCss).toContain("prefers-contrast: more");
});

it("reserves the title-to-description gap in short dialogs without expanding title-only headers", () => {
  const controls = postcss.parse(
    fs.readFileSync("src/app/styles/controls.css", "utf8"),
  );
  const limits = new Map<string, string>();
  controls.walkAtRules("media", (rule) => {
    if (rule.params !== "(max-height: 420px)") return;
    rule.walkRules((heading) => {
      heading.walkDecls("max-height", (decl) => {
        limits.set(heading.selector, decl.value);
      });
    });
  });
  const heading = ".fy-control-dialog-heading";
  const titleOnly = limits.get(heading);
  const described = limits.get(
    heading + ":has(> .fy-control-dialog-description)",
  );
  expect(titleOnly).toBeDefined();
  expect(described).toContain("var(--fy-space-sm)");
  expect(described).toContain(titleOnly);
});
