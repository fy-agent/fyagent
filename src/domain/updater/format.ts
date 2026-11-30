import {
  formatTransferBytes,
  formatTransferSpeed,
} from "../codex-desktop/snapshots";

export function formatBytes(bytes: number): string {
  return formatTransferBytes(bytes) ?? "—";
}

export function formatRate(bytesPerSecond: number): string {
  if (bytesPerSecond === 0) return "0 B/s";
  return formatTransferSpeed(bytesPerSecond) ?? "—";
}

export function splitReleaseNotes(notes: string | null): string[] {
  return (notes ?? "")
    .split(/\r\n?|\n/)
    .map((line) =>
      line
        .replace(/\t/g, " ")
        .replace(/[\p{Cc}\p{Bidi_Control}]/gu, "")
        .trim()
        .replace(/^(?:[-*+•]|\d+[.)])\s+/, "")
        .trim(),
    )
    .filter(Boolean);
}
