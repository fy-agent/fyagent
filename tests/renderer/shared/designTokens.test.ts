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
