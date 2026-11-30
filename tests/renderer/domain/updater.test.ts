import { describe, expect, it } from "vitest";
import {
  buildDownloadCandidateUrls,
  compareSemver,
  DEFAULT_GH_PROXY_PREFIX,
  formatBytes,
  formatRate,
  isNewerVersion,
  selectUpdateAsset,
  splitReleaseNotes,
  validateCustomMirrorUrl,
} from "@/domain/updater";

function manifest(version = "1.2.3") {
  const assets = [
    ["macos", "universal", "macOS.dmg"],
    ["windows", "arm64", "Windows-arm64-setup.exe"],
    ["windows", "x64", "Windows-x64-setup.exe"],
  ].map(([platform, architecture, suffix]) => {
    const name = `FyAgent-${version}-${suffix}`;
    return {
      name,
      platform,
      architecture,
      sizeBytes: 3,
      sha256: "a".repeat(64),
      url: `https://github.com/fy-agent/fyagent/releases/download/v${version}/${encodeURIComponent(name)}`,
    };
  });
  return {
    schema: "fyagent-download-manifest/v3",
    product: "FyAgent",
    version,
    tag: `v${version}`,
    publishedAt: "2026-11-30",
    assets,
  };
}

describe("strict SemVer precedence", () => {
  it("orders prereleases per SemVer and ignores build metadata", () => {
    const chain = [
      "alpha",
      "alpha.1",
      "alpha.beta",
      "beta",
      "beta.2",
      "beta.11",
      "rc.1",
    ]
      .map((id) => `1.0.0-${id}`)
      .concat("1.0.0");
    for (let i = 1; i < chain.length; i++) {
      expect(compareSemver(chain[i - 1], chain[i])).toBe(-1);
      expect(isNewerVersion(chain[i], chain[i - 1])).toBe(true);
    }
    expect(compareSemver("1.0.0-rc.2+a", "1.0.0-rc.2+b.001")).toBe(0);
    expect(compareSemver("1.9007199254740993.0", "1.9007199254740992.0")).toBe(
      1,
    );
    expect(isNewerVersion("1.0.9", "1.0.10")).toBe(false);
  });

  it("rejects leading and trailing control characters", () => {
    for (let code = 0; code <= 0x9f; code++) {
      if (code >= 0x20 && code < 0x7f) continue;
      const control = String.fromCharCode(code);
      expect(() => compareSemver(control + "1.0.0", "1.0.0")).toThrow();
      expect(() => compareSemver("1.0.0" + control, "1.0.0")).toThrow();
    }
  });

  it.each([
    "v1.2.3",
    "1.02.3",
    "1.2",
    "1.2.3-",
    "1.2.3-01",
    "1.2.3-a..b",
    "1.2.3+",
    " 1.2.3",
    "1.2.3\n",
    "1.2.3+中文",
  ])("rejects %j", (v) => {
    expect(() => compareSemver(v, "1.2.3")).toThrow();
    expect(() => isNewerVersion("1.2.3", v)).toThrow();
  });
});

describe("v3 release asset selection", () => {
  it("matches the exact supported target and encoded release filename", () => {
    const release = manifest("1.2.3+build.01");
    for (const asset of release.assets) {
      expect(
        selectUpdateAsset(release, asset.platform, asset.architecture),
      ).toEqual(asset);
    }
    expect(() => selectUpdateAsset(release, "macos", "arm64")).toThrow(
      "未包含",
    );
    release.assets.push(release.assets[1]);
    expect(() => selectUpdateAsset(release, "windows", "arm64")).toThrow(
      "重复",
    );
  });
  it.each([
    { schema: "v2" },
    { product: "other" },
    { version: "18446744073709551616.0.0", tag: "v18446744073709551616.0.0" },
    { version: "x", tag: "vx" },
    { tag: "other" },
    { assets: null },
    { publishedAt: undefined },
  ])("rejects invalid headers %o", (invalid) => {
    expect(() =>
      selectUpdateAsset({ ...manifest(), ...invalid }, "windows", "x64"),
    ).toThrow();
  });
  it.each([
    { platform: "unsupported" },
    { architecture: "arm64" },
    { sizeBytes: 0 },
    { sizeBytes: 1.5 },
    { sha256: "F".repeat(64) },
    { name: "../setup.exe" },
    { url: "https://example.com/file" },
  ])("checks even a non-selected asset %o", (invalid) => {
    const release = manifest();
    Object.assign(release.assets[0], invalid);
    expect(() => selectUpdateAsset(release, "windows", "x64")).toThrow();
  });
});

describe("installer source order and custom mirror admission", () => {
  it("uses the selected mirror first and always ends with the official asset", () => {
    const url = manifest().assets[0].url;
    expect(DEFAULT_GH_PROXY_PREFIX).toBe("https://gh-proxy.com/");
    const official = { channel: "githubOfficial", url };
    expect(buildDownloadCandidateUrls(url, "auto")).toEqual([
      { channel: "ghProxy", url: DEFAULT_GH_PROXY_PREFIX + url },
      official,
    ]);
    expect(
      buildDownloadCandidateUrls(
        url,
        "custom",
        "HTTPS://Mirror.Example:443/proxy///",
      ),
    ).toEqual([
      { channel: "customMirror", url: "https://mirror.example/proxy/" + url },
      official,
    ]);
    expect(buildDownloadCandidateUrls(url, "official")).toEqual([official]);
    expect(() => buildDownloadCandidateUrls(url, "custom")).toThrow();
  });
  it.each([
    "http://mirror.example",
    "javascript:alert(1)",
    "data:text/plain,X",
    "file:///tmp",
    "https://localhost",
    "https://a.localhost.",
    "https://a.internal",
    "https://a.local",
    "https://a.home.arpa",
    "https://a.lan",
    "https://127.1",
    "https://8.8.8.8",
    "https://[::1]",
    "https://0x7f000001",
    "https://[2001:db8::1]",
    "https://u:p@mirror.example",
    "https://@mirror.example",
    "https://mirror.example?",
    "https://mirror.example/#",
    "https:////mirror.example",
    "https://mirror.example/\u0085",
    "https://mirror.example/a\\b",
    "https://mirror.example/".concat("中".repeat(700)),
  ])("rejects %j", (input) => {
    expect(() => validateCustomMirrorUrl(input)).toThrow("公网 HTTPS");
  });
  it("preserves HTTPS ports and a normalized path prefix", () => {
    expect(
      validateCustomMirrorUrl("https://MIRROR.example:8443/a/../prefix"),
    ).toBe("https://mirror.example:8443/prefix/");
  });
});

it("formats transfers consistently and keeps remote note lines as inert strings", () => {
  expect(formatBytes(0)).toBe("0 B");
  expect(formatBytes(68.4 * 1024 ** 2)).toBe("68.4 MB");
  expect(formatRate(8.6 * 1024 ** 2)).toBe("8.6 MB/s");
  expect(formatRate(0)).toBe("0 B/s");
  expect(
    splitReleaseNotes(" - 新功能\r\n\n1. <img src=x>\u202e\u0001\n*  修复问题"),
  ).toEqual(["新功能", "<img src=x>", "修复问题"]);
  expect(splitReleaseNotes(null)).toEqual([]);
});
