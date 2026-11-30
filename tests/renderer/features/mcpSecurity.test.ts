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

  it.each([
    "sk-proj-secret123",
    "%73k-proj-secret123",
    "redirect%3Ftoken%3Dprivate-value",
    "ghp_canary=other-private-value",
  ])(
    "redacts the entire query entry for a credential-bearing key: %s",
    (entry) => {
      expect(
        redactMcpUrl(`https://mcp.example/sse?lang=zh&${entry}&page=1`),
      ).toBe("https://mcp.example/sse?lang=zh&••••••&page=1");
    },
  );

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

    // Boundary: 5x outer-encoded (4 inner decode rounds after URLSearchParams) must still be inspected and masked
    let fiveTimesEncoded =
      "https://inner.example.com/sse?sig=boundary_5_canary";
    for (let i = 0; i < 5; i += 1) {
      fiveTimesEncoded = encodeURIComponent(fiveTimesEncoded);
    }
    const boundaryRedacted = redactMcpUrl(
      `https://a.example.com/mcp?next=${fiveTimesEncoded}&page=2`,
    );
    expect(boundaryRedacted).not.toContain("boundary_5_canary");
    expect(boundaryRedacted).toContain("next=••••••");
    expect(boundaryRedacted).toContain("page=2");

    // Excessive unencoded redirect chains (>4 nested hops, both absolute and relative-path) fail closed
    const deepPlainChain =
      "https://a.example.com/mcp?next=https://h1.test/r?to=https://h2.test/r?to=https://h3.test/r?to=https://h4.test/r?to=https://h5.test/r?view=1&page=2";
    const redactedDeepPlain = redactMcpUrl(deepPlainChain);
    expect(redactedDeepPlain).toContain("next=••••••");
    expect(redactedDeepPlain).toContain("page=2");

    const deepRelativeChain =
      "https://a.example.com/mcp?next=/h1?to=/h2?to=/h3?to=/h4?to=/h5?view=1&page=2";
    const redactedDeepRelative = redactMcpUrl(deepRelativeChain);
    expect(redactedDeepRelative).toContain("next=••••••");
    expect(redactedDeepRelative).toContain("page=2");

    // 4-hop vs 5-hop ending in a pure relative path (no trailing query) — consistent across query and fragment
    const fourHopPurePath =
      "https://a.example.com/mcp?next=/h1?to=/h2?to=/h3?to=/h4&page=2";
    expect(redactMcpUrl(fourHopPurePath)).not.toContain("next=••••••");
    expect(redactMcpUrl(fourHopPurePath)).toContain("page=2");

    const fiveHopPurePath =
      "https://a.example.com/mcp?next=/h1?to=/h2?to=/h3?to=/h4?to=/h5&page=2";
    expect(redactMcpUrl(fiveHopPurePath)).toContain("next=••••••");
    expect(redactMcpUrl(fiveHopPurePath)).toContain("page=2");

    const fourHopFragment =
      "https://a.example.com/mcp#next=/h1?to=/h2?to=/h3?to=/h4?view=1&section=tools";
    expect(redactMcpUrl(fourHopFragment)).toBe(fourHopFragment);

    const fiveHopFragment =
      "https://a.example.com/mcp#next=/h1?to=/h2?to=/h3?to=/h4?to=/h5&section=tools";
    expect(redactMcpUrl(fiveHopFragment)).toBe(
      "https://a.example.com/mcp#next=••••••&section=tools",
    );

    // Standalone bare key=value list inside a query value (no ? or #) still redacts sensitive keys
    const bareKvList =
      "https://a.example.com/mcp?extra=foo%3D1%26sig%3Dbare_list_canary&page=2";
    const redactedBareKv = redactMcpUrl(bareKvList);
    expect(redactedBareKv).not.toContain("bare_list_canary");
    expect(redactedBareKv).toContain("extra=••••••");
    expect(redactedBareKv).toContain("page=2");

    // Mixed-encoded fragment: encoded signed route segment (with or without base64 '=' padding) and LHS credentials are masked while public sibling survives
    const mixedEncodedFragment =
      "https://a.example.com/mcp#%2Froute%3Fsig%3Dmixed_frag_canary&section=tools";
    const redactedMixedFrag = redactMcpUrl(mixedEncodedFragment);
    expect(redactedMixedFrag).not.toContain("mixed_frag_canary");
    expect(redactedMixedFrag).toBe(
      "https://a.example.com/mcp#••••••&section=tools",
    );

    const paddedMixedEncodedFragment =
      "https://a.example.com/mcp#%2Froute%3Fsig%3Dpadded_sig_canary==&section=tools";
    const redactedPaddedFrag = redactMcpUrl(paddedMixedEncodedFragment);
    expect(redactedPaddedFrag).not.toContain("padded_sig_canary");
    expect(redactedPaddedFrag).toBe(
      "https://a.example.com/mcp#••••••&section=tools",
    );

    const lhsCredentialFragment =
      "https://a.example.com/mcp#sk-lhs_cred_canary_99=1&section=tools";
    const redactedLhsCred = redactMcpUrl(lhsCredentialFragment);
    expect(redactedLhsCred).not.toContain("sk-lhs_cred_canary_99");
    expect(redactedLhsCred).toBe(
      "https://a.example.com/mcp#••••••&section=tools",
    );

    // Sibling public URLs in a fragment must be counted independently and never over-redacted
    const fiveSiblingFragment =
      "https://a.example.com/mcp#d1=https://docs1.test&d2=https://docs2.test&d3=https://docs3.test&d4=https://docs4.test&d5=https://docs5.test";
    expect(redactMcpUrl(fiveSiblingFragment)).toBe(fiveSiblingFragment);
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
