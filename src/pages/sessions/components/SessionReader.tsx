import { useMemo, useState } from "react";
import { UserIcon } from "@phosphor-icons/react/dist/csr/User";
import { FileTextIcon } from "@phosphor-icons/react/dist/csr/FileText";
import { Button } from "../../../shared/ui/Button";
import {
  PROVIDER_LABELS,
  type MigratableSession,
  type SessionMessage,
  type SessionMeta,
} from "../../../shared/features/session-migration";
import type { SessionFailureFeedback } from "../failure-feedback";
import { SessionIcon } from "./SessionRows";
import { projectLabel, threadDate, threadTitle } from "./session-labels";

const timeFormat = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
});
function clock(ts?: number) {
  return ts && Number.isFinite(new Date(ts).getTime())
    ? timeFormat.format(ts)
    : "";
}

// Render local references as inert labels. Never load or open transcript URLs.
const localFileLink =
  /\[([^\]\n[]{1,512})\]\(((?:\/(?!\/)|[A-Za-z]:[\\/])[^)\n]{1,4096})\)/g;
function pathLabel(path: string) {
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
}
function MessageBody({ text }: { text: string }) {
  const parts: React.ReactNode[] = [];
  let start = 0;
  for (const match of text.matchAll(localFileLink)) {
    parts.push(text.slice(start, match.index));
    parts.push(
      <span
        key={match.index}
        title={pathLabel(match[2])}
        className="fy-thread-path"
      >
        {match[1]}
      </span>,
    );
    start = match.index + match[0].length;
  }
  parts.push(text.slice(start));
  return (
    <p>
      {parts.map((part, index) =>
        typeof part === "string"
          ? part
              .split(/(\*\*[^*\n]{1,512}\*\*)/g)
              .map((chunk, i) =>
                i % 2 ? (
                  <strong key={`${index}-${i}`}>{chunk.slice(2, -2)}</strong>
                ) : (
                  chunk
                ),
              )
          : part,
      )}
    </p>
  );
}

export function SessionReader({
  session,
  preview,
  messages,
  loading,
  readError,
  retry,
  children,
}: {
  session: SessionMeta;
  preview: MigratableSession | null;
  messages: SessionMessage[];
  loading: boolean;
  readError: SessionFailureFeedback | null;
  retry: () => void;
  children?: React.ReactNode;
}) {
  const [tab, setTab] = useState<"history" | "files">("history");
  const [limit, setLimit] = useState(80);
  const provider = PROVIDER_LABELS[session.providerId] ?? session.providerId;
  const entries = useMemo(() => {
    if (preview)
      return preview.messages.map((m) => ({
        user: m.kind === "userText",
        text: m.text,
        ts: m.ts,
      }));
    return messages
      .filter(
        (m) =>
          !m.injected &&
          (m.role === "user" || m.role === "assistant") &&
          (m.text ?? m.content).trim(),
      )
      .map((m) => ({
        user: m.role === "user",
        text: m.text ?? m.content,
        ts: m.ts,
      }));
  }, [preview, messages]);
  const files = useMemo(() => {
    const paths = new Set(
      messages.flatMap((m) => m.files ?? []).filter(Boolean),
    );
    for (const { text } of entries) {
      for (const match of text.matchAll(localFileLink)) {
        paths.add(pathLabel(match[2]));
      }
    }
    return [...paths];
  }, [messages, entries]);
  return (
    <section className="fy-thread-reader">
      <div className="fy-thread-meta">
        <SessionIcon id={session.providerId} />
        {provider}
        <span>/</span>
        <span title={session.projectDir ?? undefined}>
          {projectLabel(session.projectDir)}
        </span>
        <time>
          {threadDate(session)} {clock(session.lastActiveAt)}
        </time>
      </div>
      <h2 title={threadTitle(session)}>{threadTitle(session)}</h2>
      <div className="fy-thread-tabs" role="group" aria-label="会话内容">
        <button
          type="button"
          aria-pressed={tab === "history"}
          onClick={() => setTab("history")}
        >
          会话记录
        </button>
        <button
          type="button"
          aria-pressed={tab === "files"}
          onClick={() => setTab("files")}
        >
          本地文件{files.length > 0 && <small>{files.length}</small>}
        </button>
      </div>
      <div className="fy-thread-body" key={tab}>
        {loading ? (
          <p role="status">正在读取会话…</p>
        ) : tab === "files" ? (
          <>
            <p className="fy-thread-note">
              {files.length
                ? "会话记录中的文件路径，迁移时不含文件内容。"
                : "这条会话没有记录文件路径。"}
            </p>
            {files.map((path) => (
              <div className="fy-thread-file" key={path}>
                <FileTextIcon size={18} />
                <span>{path}</span>
              </div>
            ))}
          </>
        ) : (
          <>
            {children}
            {readError && !preview && (
              <div role="alert">
                {readError.message} <Button onClick={retry}>重试</Button>
              </div>
            )}
            {!readError && !entries.length && <p>暂时没有可显示的对话。</p>}
            {entries.slice(0, limit).map((m, i) => (
              <article key={i}>
                <div className="fy-thread-speaker">
                  {m.user ? (
                    <UserIcon size={19} />
                  ) : (
                    <SessionIcon id={session.providerId} />
                  )}
                  <strong>{m.user ? "你" : provider}</strong>
                  <time>{clock(m.ts)}</time>
                </div>
                <MessageBody text={m.text} />
              </article>
            ))}
            {entries.length > limit && (
              <Button onClick={() => setLimit((n) => n + 80)}>
                显示更多消息
              </Button>
            )}
          </>
        )}
      </div>
    </section>
  );
}
