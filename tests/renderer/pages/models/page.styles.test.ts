import { readFileSync } from "node:fs";
import path from "node:path";

import { describe, expect, it } from "vitest";

const pageCss = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "models", "Page.css"),
  "utf8",
);
const pageSource = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "models", "Page.tsx"),
  "utf8",
);

describe("Models management layout", () => {
  it("leaves room for the focused preview outline at high zoom and clears the sticky save bar on larger screens", () => {
    expect(pageCss).toMatch(
      /\.fy-models-config-panel\s*:is\(\.fy-apply-header h2, \.fy-apply-summary-header h3\)\s*\{[^}]*scroll-margin-top:\s*var\(--fy-space-md\);/,
    );
    expect(pageCss).toMatch(
      /@media \(min-width: 541px\) and \(min-height: 421px\)\s*\{\s*@container fy-detail \(min-width: 501px\)\s*\{[^}]*\.fy-models-commit-heading[^}]*\.fy-apply-header h2[^}]*\.fy-apply-summary-header h3[^}]*scroll-margin-top:\s*96px;/,
    );
  });

  it("keeps the management title above the application catalog", () => {
    const header = pageSource.match(
      /<header className="fy-models-page-heading">\s*<h1>模型管理<\/h1>([\s\S]*?)<\/header>/,
    )?.[1];
    expect(header).toMatch(/compactLayout\s*\?\s*\([\s\S]*?role="menu"/);
    expect(header).toContain('className="fy-models-heading-actions"');
    for (const label of [
      "一键配置主流大模型",
      "全端体检与克隆",
      "导入 / 导出连接",
    ]) {
      expect(header?.split(label)).toHaveLength(3);
    }
    expect(pageSource).toMatch(
      /<\/header>\s*<ConfigPackButton\s+hideTrigger\s+open=\{configPackOpen\}[\s\S]*?originRef=\{configPackOriginRef\}[\s\S]*?<CatalogMasterDetail forceStacked=\{compactLayout\}>/,
    );
    expect(pageSource.match(/<ConfigPackButton\b/g)).toHaveLength(1);
    expect(pageCss).toMatch(
      /\.fy-models-page-heading\s*\{[^}]*flex:\s*0\s+0\s+auto;[^}]*margin-bottom:\s*14px;/s,
    );
    expect(pageCss).toMatch(
      /\.fy-models-page\s*>\s*\.fy-catalog-master-detail\s*\{[^}]*flex:\s*1\s+1\s+auto;[^}]*min-height:\s*0;/s,
    );
  });

  it("keeps the compact form and its feedback in one scroll area on short screens", () => {
    const short = pageCss.match(
      /@media \(max-height: 420px\) \{([\s\S]*?)\n\}/,
    )?.[1];
    expect(short).toMatch(
      /\.fy-models-page\[data-compact-layout="true"\]\s*\{[^}]*overflow-y:\s*auto;/,
    );
    expect(short).toMatch(
      /\.fy-catalog-master-detail\s*\{[^}]*flex:\s*none;[^}]*overflow:\s*visible;/,
    );
    expect(short).toMatch(
      /\.fy-split-group[^}]*\.fy-split-pane[^}]*height:\s*auto !important;[^}]*overflow:\s*visible !important;/,
    );
  });
});
