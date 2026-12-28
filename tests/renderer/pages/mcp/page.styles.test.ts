import { readFileSync } from "node:fs";
import path from "node:path";

import { describe, expect, it } from "vitest";

const featuresCss = readFileSync(
  path.resolve(process.cwd(), "src", "app", "styles", "features.css"),
  "utf8",
);
const pageCss = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "mcp", "page.css"),
  "utf8",
);
const skillsCss = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "skills", "page.css"),
  "utf8",
);
const pageSource = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "mcp", "Page.tsx"),
  "utf8",
);

describe("MCP management layout", () => {
  it("keeps the title above tabs/actions and balances the desktop three panes", () => {
    expect(pageSource).toMatch(
      /<header className="fy-feature-header">\s*<h1 className="fy-mcp-page-title">MCP 管理<\/h1>\s*<FeatureTabs[\s\S]*?<div className="fy-feature-actions">/,
    );
    expect(pageCss).toMatch(
      /\.fy-mcp-page\s*>\s*\.fy-feature-header\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)\s*auto;/s,
    );
    expect(pageSource).toMatch(/<SplitPanes\s+\{\.\.\.DETAIL_PANE_SIZING\}/);
    expect(pageSource).toContain("<BulkAssignmentDialog");
    expect(pageSource).not.toContain("<BulkAssignmentPanel");
    expect(pageSource).toMatch(
      /<header className="fy-feature-header">[\s\S]*?onClick=\{\(\) => setBulkOpen\(true\)\}[\s\S]*?批量分配[\s\S]*?<\/header>/,
    );
    expect(pageCss).not.toContain("--fy-split-pane-");
  });

  it("keeps the installed toolbar single-row and height-aligned across detail and matrix modes", () => {
    expect(featuresCss).toMatch(
      /\.fy-feature-toolbar\.fy-installed-toolbar\s*\{[^}]*flex-wrap:\s*nowrap;[^}]*align-items:\s*center;[^}]*min-height:\s*38px;/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-toolbar\.fy-installed-toolbar\s*>\s*\.fy-feature-search\s*\{[^}]*flex:\s*1\s+1\s+0;[^}]*min-width:\s*0;/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-toolbar\.fy-installed-toolbar\s+\.fy-control-input\s*\{[^}]*height:\s*38px;[^}]*min-height:\s*38px;/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-view-mode-switch\s*\{[^}]*min-height:\s*38px;/s,
    );
    expect(pageCss).toMatch(
      /@media\s*\(max-width:\s*1024px\)\s*\{[\s\S]*?\.fy-mcp-page\s+\.fy-feature-toolbar\.fy-installed-toolbar\s*\{[^}]*flex-wrap:\s*nowrap;[^}]*min-height:\s*38px;/s,
    );
    expect(pageCss).toMatch(
      /@media\s*\(max-width:\s*560px\)\s*\{[\s\S]*?\.fy-mcp-page\s+\.fy-feature-toolbar\.fy-installed-toolbar\s*\{[^}]*min-height:\s*34px;[\s\S]*?\.fy-mcp-page\s+\.fy-feature-toolbar\.fy-installed-toolbar\s+\.fy-control-input\s*\{[^}]*height:\s*34px;[\s\S]*?\.fy-mcp-page\s+\.fy-feature-toolbar\.fy-installed-toolbar\s+\.fy-view-mode-switch\s*\{[^}]*min-height:\s*34px;/s,
    );
    expect(skillsCss).toMatch(
      /\.fy-skills-page\s+\.fy-feature-toolbar:not\(\.fy-installed-toolbar\)\s*\{[^}]*align-items:\s*flex-start;/s,
    );
  });

  it("uses compact single-item detail layout and removes stray trailing hr from assignment rail", () => {
    expect(pageSource).toMatch(/servers\.length\s*===\s*1\s*&&\s*selected/);
    expect(pageSource).not.toMatch(
      /fy-feature-assign-scroll[\s\S]*?<hr\s*\/>[\s\S]*?<\/section>/,
    );
    expect(pageCss).toMatch(
      /\.fy-mcp-single-detail\s*\{[^}]*display:\s*flex;[^}]*flex:\s*1\s+1\s+auto;/s,
    );
  });
});
