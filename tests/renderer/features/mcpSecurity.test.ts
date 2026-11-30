import { describe, expect, it } from "vitest";

import {
  mcpRecipeIdentity,
  mcpUrlSearchToken,
  redactMcpArgs,
  redactMcpUrl,
} from "@/shared/features/mcpSecurity";

describe("MCP secret redaction", () => {
  it("masks sensitive URL query values but keeps the public origin and path", () => {
    expect(redactMcpUrl("https://mcp.amap.com/mcp?key=amap-query-secret")).toBe(
      "https://mcp.amap.com/mcp?key=••••••",
    );
    expect(
      mcpUrlSearchToken("https://mcp.amap.com/mcp?key=amap-query-secret"),
    ).toBe("https://mcp.amap.com/mcp");
    expect(
      redactMcpUrl(
        "https://mcp.lexiang-app.com/mcp?company_from=acme&access_token=lexiang-secret",
      ),
    ).toBe(
      "https://mcp.lexiang-app.com/mcp?company_from=acme&access_token=••••••",
    );
    expect(redactMcpUrl("https://example.com/mcp?secretKey=cloud-secret")).toBe(
      "https://example.com/mcp?secretKey=••••••",
    );
  });

  it("masks private signature parameters including namespaced variants", () => {
    for (const name of [
      "sig",
      "signature",
      "hmac",
      "sas",
      "X-Amz-Signature",
      "signatureValue",
    ]) {
      expect(
        redactMcpUrl(
          `https://mcp.example.com/sse?${name}=opaque_signed_canary_9911`,
        ),
      ).toBe(`https://mcp.example.com/sse?${name}=••••••`);
    }
  });

  it("masks credential formats in decoded path segments and ordinary query values", () => {
    for (const value of [
      "%73k-path",
      "%67hp_path",
      "eyJcanary",
      "Bearer%20canary",
    ]) {
      expect(
        redactMcpUrl(
          `https://mcp.example.com/a/${value}/sse?page=2&q=${value}`,
        ),
      ).toBe("https://mcp.example.com/a/••••••/sse?page=2&q=••••••");
    }
  });

  it("masks sensitive command arguments after known flags", () => {
    expect(
      redactMcpArgs(["mcp", "-a", "cli_app", "-s", "feishu-app-secret"]),
    ).toEqual(["mcp", "-a", "cli_app", "-s", "••••••"]);
    expect(redactMcpArgs(["--token=github-pat"])).toEqual(["--token=••••••"]);
  });

  it("treats Windows cmd npx and Unix npx as the same recipe", () => {
    expect(
      mcpRecipeIdentity({
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@playwright/mcp@latest"],
      }),
    ).toBe(
      mcpRecipeIdentity({
        type: "stdio",
        command: "npx",
        args: ["-y", "@playwright/mcp@latest"],
      }),
    );
  });
});
