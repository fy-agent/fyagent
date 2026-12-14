import { readFileSync } from "node:fs";
import path from "node:path";

import { describe, expect, it } from "vitest";

const pageCss = readFileSync(
  path.resolve(process.cwd(), "src", "pages", "auth", "page.css"),
  "utf8",
);

describe("Auth page styles", () => {
  it("disables non-essential animation under reduced motion", () => {
    expect(pageCss).toMatch(
      /@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?animation:\s*none;/,
    );
    expect(pageCss).toMatch(
      /@media\s*\(prefers-reduced-motion:\s*reduce\)[\s\S]*?transition:\s*none;/,
    );
  });

  it("uses one-pane mobile detail navigation without forcing a second column", () => {
    expect(pageCss).toMatch(
      /\.fy-auth-page\[data-mobile-detail="false"\][\s\S]*?display:\s*none;/,
    );
    expect(pageCss).toMatch(
      /\.fy-auth-page\[data-mobile-detail="true"\][\s\S]*?\.fy-auth-mobile-back[\s\S]*?display:\s*inline-flex;/,
    );
  });

  it("lets a short auth page scroll from its header to the last connection action", () => {
    const short =
      pageCss.split("@media (max-height: 420px)")[1]?.split("@media")[0] ?? "";
    expect(short).toMatch(
      /\.fy-split-page\.fy-auth-page\s*\{[^}]*overflow:\s*auto;/,
    );
    expect(short).toMatch(
      /\.fy-auth-view-panel[^{}]*:not\(\[hidden\]\)[^{}]*\{[^}]*flex:\s*none;[^}]*overflow:\s*visible;/,
    );
    expect(short).toMatch(
      /\.fy-auth-master-detail[^{}]*\.fy-split-group[^{}]*\{[^}]*min-height:\s*0\s*!important;/,
    );
    expect(short).toMatch(
      /\.fy-auth-master-detail[^{}]*\.fy-split-pane\s*\{[^}]*overflow:\s*visible\s*!important;/,
    );
  });
});
