import { parseSemver } from "./semver";

interface UpdateAsset {
  name: string;
  platform: string;
  architecture: string;
  sizeBytes: number;
  sha256: string;
  url: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function installerSuffix(platform: unknown, architecture: unknown): string {
  if (platform === "macos" && architecture === "universal") return "macOS.dmg";
  if (
    platform === "windows" &&
    (architecture === "arm64" || architecture === "x64")
  ) {
    return `Windows-${architecture}-setup.exe`;
  }
  throw new Error("发布清单包含未知架构");
}

function readAsset(value: unknown, version: string): UpdateAsset {
  if (
    !isRecord(value) ||
    typeof value.platform !== "string" ||
    typeof value.architecture !== "string"
  ) {
    throw new Error("安装包平台或架构无效");
  }
  const { platform, architecture, sizeBytes, sha256, url } = value;
  const name = `FyAgent-${version}-${installerSuffix(platform, architecture)}`;
  const releaseDir = `https://github.com/fy-agent/fyagent/releases/download/v${version}/`;
  if (
    value.name !== name ||
    typeof sizeBytes !== "number" ||
    !Number.isSafeInteger(sizeBytes) ||
    sizeBytes <= 0 ||
    typeof sha256 !== "string" ||
    !/^[0-9a-f]{64}$/.test(sha256) ||
    (url !== releaseDir + name && url !== releaseDir + encodeURIComponent(name))
  ) {
    throw new Error("安装包名称、发布地址、大小或 SHA-256 无效");
  }
  return { name, platform, architecture, sizeBytes, sha256, url };
}

export function selectUpdateAsset(
  manifest: unknown,
  platform: string,
  architecture: string,
): UpdateAsset {
  if (
    !isRecord(manifest) ||
    manifest.schema !== "fyagent-download-manifest/v3" ||
    manifest.product !== "FyAgent" ||
    typeof manifest.version !== "string" ||
    manifest.tag !== `v${manifest.version}` ||
    typeof manifest.publishedAt !== "string" ||
    !Array.isArray(manifest.assets)
  ) {
    throw new Error("发布清单格式、产品或版本标识无效");
  }
  // Rust semver stores major, minor and patch in u64 fields.
  const { core } = parseSemver(manifest.version);
  if (
    core.some(
      (part) =>
        part.length > 20 ||
        (part.length === 20 && part > "18446744073709551615"),
    )
  ) {
    throw new Error("发布版本号无效");
  }
  let selected: UpdateAsset | undefined;
  for (const entry of manifest.assets) {
    const asset = readAsset(entry, manifest.version);
    if (asset.platform === platform && asset.architecture === architecture) {
      if (selected) throw new Error("发布清单包含重复的平台安装包");
      selected = asset;
    }
  }
  if (!selected) throw new Error("此发布未包含当前平台的安装包");
  return selected;
}
