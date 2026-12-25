import type { SessionMeta } from "../../../shared/features/session-migration";
export function projectLabel(path?: string | null) {
  return (
    path?.trim().split(/[\\/]/).filter(Boolean).at(-1) ||
    path?.trim() ||
    "未关联项目"
  );
}

export function threadTitle(s: SessionMeta) {
  const raw = s.title?.trim() || s.summary?.trim() || "未命名会话";
  return (
    raw
      .replace(/\[([^\]\n]+)\]\([^)]+\)/g, "$1")
      .replace(/\*\*([^*\n]+)\*\*/g, "$1")
      .split(/\\?\r?\n|\\{2,}/, 1)[0]
      .trim() || raw
  );
}

export function threadDate(s: SessionMeta) {
  const date = s.lastActiveAt ?? s.createdAt;
  if (date === undefined) return "";
  const d = new Date(date);
  if (!Number.isFinite(d.getTime())) return "";
  const year =
    d.getFullYear() === new Date().getFullYear() ? "" : `${d.getFullYear()}年`;
  return `${year}${d.getMonth() + 1}月${d.getDate()}日`;
}
