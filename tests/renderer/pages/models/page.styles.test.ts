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

  it("presents model and account actions together and only shows editing tools for a selected app", () => {
    const overview = readFileSync(
      path.resolve(
        process.cwd(),
        "src",
        "pages",
        "models",
        "ModelsOverview.tsx",
      ),
      "utf8",
    );
    expect(overview).toMatch(
      /<h1>软件使用的模型<\/h1>[\s\S]*一键配置主流大模型[\s\S]*<h2>账号<\/h2>[\s\S]*添加账号/,
    );
    expect(pageSource).toMatch(
      /!parseExplicitModelTarget\(rawTarget\)[\s\S]*<ModelsOverview[\s\S]*返回模型与账号/,
    );
    for (const label of ["全端体检与克隆", "导入 / 导出连接", "加密凭据仓"]) {
      expect(overview + pageSource).not.toContain(label);
    }
    expect(pageCss).toMatch(
      /@media \(max-width: 655px\)\s*\{\s*\.fy-model-line\s*\{[^}]*grid-template-columns:\s*1fr auto;/,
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
