import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const root = "src-tauri/src/services/delivery_contract";
const source = (path: string) => readFileSync(path, "utf8");

describe("workbench delivery boundary", () => {
  it("has one native adapter protocol and no renderer-selected transport", () => {
    const code = source(root + "/mod.rs");
    expect(code.match(/pub trait DeliveryAdapter\b/gu)).toHaveLength(1);
    for (const stage of ["inspect", "prepare", "deliver", "query_receipt"]) {
      expect(code).toMatch(new RegExp(`fn ${stage}\\b`, "u"));
    }
    expect(code).not.toMatch(
      /#\[tauri::command|rusqlite|std::process|std::net/u,
    );
    expect(source("src-tauri/src/database/dao/delivery.rs")).toContain(
      "TransactionBehavior::Immediate",
    );
  });

  it("keeps authority and unreviewed captures out of transferable context", () => {
    const model = source(root + "/graph.rs");
    const entries = model.match(/pub enum ContextItem\s*\{([^}]*)\}/u)?.[1];
    expect(entries).toBeDefined();
    expect(entries).not.toMatch(
      /Credential|Capability|Capture|String|Value|Path/u,
    );
    expect(entries).toContain("Memory");
    expect(model).toMatch(/pub struct ContextManifest\b/u);
  });
});
