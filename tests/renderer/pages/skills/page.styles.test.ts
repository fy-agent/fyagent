import { readFileSync } from "node:fs";
import path from "node:path";

import { describe, expect, it } from "vitest";

const pageCss = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "skills", "page.css"),
  "utf8",
);
const pageSource = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "skills", "Page.tsx"),
  "utf8",
);

describe("Skills discovery page scroll", () => {
  it("uses bounded shared workspace tabs instead of a discovery-only overflow override", () => {
    expect(pageSource.match(/layout="workspace"/g)).toHaveLength(2);
    expect(pageCss).not.toContain("fy-skills-page-discovery");
  });
});

describe("Skills management layout", () => {
  it("scrolls the header and empty panel together when actions wrap", () => {
    expect(pageCss).toMatch(
      /\.fy-skills-page:has\(\s*> \.fy-feature-tab-panel > \.fy-control-empty\s*\)\s*\{[^}]*overflow-y:\s*auto;/,
    );
    expect(pageCss).toMatch(
      /\.fy-skills-page\s*> \.fy-feature-tab-panel\[data-layout="workspace"\]:has\(\s*> \.fy-control-empty\s*\)\s*\{[^}]*min-height:\s*max-content;[^}]*overflow:\s*visible;/,
    );
  });

  it("lets the installed list keep its stacked height below notices in short windows", () => {
    const compact = pageCss
      .match(/@media \(max-height: 600px\) \{([\s\S]*?)\n\}/)?.[1]
      ?.replace(/\s+/g, " ");
    expect(compact).toContain(
      '.fy-skills-page:has( > .fy-feature-tab-panel > .fy-feature-workspace > .fy-split-panes[data-stacked="true"] ) { overflow-y: auto;',
    );
    expect(compact).toContain(
      '.fy-feature-tab-panel[data-layout="workspace"]:has(',
    );
    expect(compact).toContain(".fy-feature-workspace:has(");
    expect(compact).toContain(
      '.fy-feature-workspace > .fy-split-panes[data-stacked="true"] { flex: 1 0 auto; overflow: visible;',
    );
    expect(compact).not.toMatch(
      /!important|display:\s*none|overflow:\s*hidden|fy-matrix|fy-feature-discovery/,
    );
  });

  it("keeps the title above tabs/actions and balances the desktop three panes", () => {
    expect(pageSource).toMatch(
      /<header className="fy-feature-header">\s*<h1 className="fy-skills-page-title">Skills 管理<\/h1>\s*<FeatureTabs[\s\S]*?<div className="fy-feature-actions">/,
    );
    expect(pageCss).toMatch(
      /\.fy-skills-page\s*>\s*\.fy-feature-header\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)\s*auto;/s,
    );
    expect(pageSource).toMatch(/<SplitPanes\s+\{\.\.\.DETAIL_PANE_SIZING\}/);
    expect(pageSource).toContain("<BulkAssignmentDialog");
    expect(pageSource).not.toContain("<BulkAssignmentPanel");
    expect(pageSource).toMatch(
      /<header className="fy-feature-header">[\s\S]*?onClick=\{\(\) => setBulkOpen\(true\)\}[\s\S]*?批量分配[\s\S]*?<\/header>/,
    );
    expect(pageCss).not.toContain("--fy-split-pane-");
  });
});
