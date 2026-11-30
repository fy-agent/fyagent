export const DEFAULT_GH_PROXY_PREFIX = "https://gh-proxy.com/";
const invalidMirror =
  "更新镜像必须使用不含凭据、查询参数或片段的公网 HTTPS 前缀";

export function validateCustomMirrorUrl(input: string): string {
  const authority = /^https:\/\/([^/?#]+)/i.exec(input)?.[1];
  if (
    input.length > 2048 ||
    !authority ||
    authority.includes("@") ||
    /[\\?#\p{Cc}\p{White_Space}]/u.test(input) ||
    new TextEncoder().encode(input).length > 2048
  ) {
    throw new Error(invalidMirror);
  }

  let url: URL;
  try {
    url = new URL(input);
  } catch {
    throw new Error(invalidMirror);
  }
  // URL normalizes IPv4 shorthand/hex/octal before hostname inspection.
  const host = url.hostname.replace(/\.+$/, "");
  if (
    !host.includes(".") ||
    host.startsWith("[") ||
    /^\d+\.\d+\.\d+\.\d+$/.test(host) ||
    /\.(?:localhost|internal|local|home\.arpa|lan)$/.test(host)
  ) {
    throw new Error(invalidMirror);
  }
  return `${url.href.replace(/\/+$/, "")}/`;
}

interface DownloadCandidate {
  channel: "ghProxy" | "customMirror" | "githubOfficial";
  url: string;
}

export function buildDownloadCandidateUrls(
  officialUrl: string,
  sourceMode: "auto" | "official" | "custom",
  customMirrorUrl?: string | null,
): DownloadCandidate[] {
  const official: DownloadCandidate = {
    channel: "githubOfficial",
    url: officialUrl,
  };
  switch (sourceMode) {
    case "auto":
      return [
        { channel: "ghProxy", url: DEFAULT_GH_PROXY_PREFIX + officialUrl },
        official,
      ];
    case "official":
      return [official];
    case "custom":
      if (!customMirrorUrl) throw new Error("请先设置自定义镜像地址");
      return [
        {
          channel: "customMirror",
          url: validateCustomMirrorUrl(customMirrorUrl) + officialUrl,
        },
        official,
      ];
  }
}
