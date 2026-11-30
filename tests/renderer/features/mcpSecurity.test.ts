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

  it("masks nested signed URLs embedded inside ordinary query parameters or fragments", () => {
    const nested =
      "https://proxy.example.com/mcp?next=https%3A%2F%2Finner.example.com%2Fsse%3Fsig%3Dopaque_signed_canary_9911#redirect=https://inner.example.com/sse?hmac=hmac_canary_22";
    const redacted = redactMcpUrl(nested);
    expect(redacted).not.toContain("opaque_signed_canary_9911");
    expect(redacted).not.toContain("hmac_canary_22");
    expect(redacted).toContain("next=••••••");

    const multiHop =
      "https://a.example.com/mcp?next=https%3A%2F%2Fb.example.com%2Fjump%3Fto%3Dhttps%253A%252F%252Fc.example.com%252Fsse%253Fsig%253Dmulti_hop_canary_77&page=2";
    const redactedMulti = redactMcpUrl(multiHop);
    expect(redactedMulti).not.toContain("multi_hop_canary_77");
    expect(redactedMulti).toContain("next=••••••");
    expect(redactedMulti).toContain("page=2");

    const unencodedHop =
      "https://a.example.com/mcp?next=https://b.example.com/jump?to=https://c.example.com/sse?sig=plain_hop_canary_88";
    const redactedPlainHop = redactMcpUrl(unencodedHop);
    expect(redactedPlainHop).not.toContain("plain_hop_canary_88");
    expect(redactedPlainHop).toContain("next=••••••");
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
