import { readFileSync } from "node:fs";
import path from "node:path";
import { parse } from "postcss";
import { expect, it } from "vitest";

it("lets the workbench inbox scroll with the page when the header consumes the available height", () => {
  const css = parse(
    readFileSync(path.resolve("src/pages/memory/page.css"), "utf8"),
  );
  const owners: string[] = [];
  const released: string[] = [];
  css.walkAtRules("media", (media) => {
    const limit = /max-height:\s*(\d+)px/.exec(media.params);
    if (!limit || Number(limit[1]) < 250) return;
    media.walkRules((rule) => {
      rule.walkDecls("overflow-y", (decl) => {
        if (decl.value === "auto") owners.push(...rule.selectors);
      });
      rule.walkDecls("overflow", (decl) => {
        if (decl.value === "visible") released.push(...rule.selectors);
      });
    });
  });

  expect(owners).toContainEqual(
    expect.stringMatching(
      /^\.fy-memory-page:has\(.*\.fy-workbench-memory\s*\)/s,
    ),
  );
  expect(released).toContainEqual(
    expect.stringMatching(
      /\.fy-feature-tab-panel.*:has\(.*\.fy-workbench-memory\s*\)/s,
    ),
  );
  expect(released).toContain(".fy-memory-page .fy-workbench-memory");
});
