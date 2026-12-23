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

describe("Skills page discovery removal", () => {
  it("removes discovery tabs, discovery panels, and discovery-specific styles", () => {
    expect(pageSource).not.toContain("SkillDiscovery");
    expect(pageSource).not.toContain("FeatureTabs");
    expect(pageSource).not.toContain("FeatureTabPanel");
    expect(pageCss).not.toContain("fy-skills-page-discovery");
    expect(pageCss).not.toContain("fy-feature-discovery-scroll");
    expect(pageCss).not.toContain("fy-discovery-");
    expect(pageCss).toMatch(
      /\.fy-skills-page\s*>\s*\.fy-feature-workspace\s*\{[^}]*flex:\s*1 1 0;[^}]*overflow:\s*hidden;/,
    );
  });
});

describe("Skills management layout", () => {
  it("scrolls the header and empty panel together when actions wrap", () => {
    expect(pageCss).toMatch(
      /\.fy-skills-page:has\(\s*> \.fy-control-empty\s*\)\s*\{[^}]*overflow-y:\s*auto;/,
    );
    expect(pageCss).toMatch(
      /\.fy-skills-page\s*>\s*\.fy-control-empty\s*\{[^}]*flex:\s*1 0 auto;[^}]*min-height:\s*max-content;/,
    );
  });

  it("lets the installed list keep its stacked height below notices in short windows", () => {
    const compact = pageCss
      .match(/@media \(max-height: 600px\) \{([\s\S]*?)\n\}/)?.[1]
      ?.replace(/\s+/g, " ");
    expect(compact).toContain(
      '.fy-skills-page:has( > .fy-feature-workspace > .fy-split-panes[data-stacked="true"] ) { overflow-y: auto;',
    );
    expect(compact).toContain(
      '.fy-skills-page > .fy-feature-workspace:has(> .fy-split-panes[data-stacked="true"])',
    );
    expect(compact).toContain(
      '.fy-skills-page > .fy-feature-workspace > .fy-split-panes[data-stacked="true"] { flex: 1 0 auto; overflow: visible;',
    );
    expect(compact).not.toMatch(
      /!important|display:\s*none|overflow:\s*hidden|fy-matrix|fy-feature-discovery/,
    );
  });

  it("keeps the title with header actions and balances the desktop three panes", () => {
    expect(pageSource).toMatch(
      /<header className="fy-feature-header">\s*<h1 className="fy-skills-page-title">Skills 管理<\/h1>\s*<div className="fy-feature-actions">/,
    );
    expect(pageCss).toMatch(
      /\.fy-skills-page\s*>\s*\.fy-feature-header\s*\{[^}]*display:\s*flex;[^}]*flex-wrap:\s*wrap;/s,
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
