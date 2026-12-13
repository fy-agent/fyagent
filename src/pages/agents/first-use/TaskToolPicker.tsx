import { useEffect, useState } from "react";
import { Checkbox, InlineNotice } from "../../../shared/ui/primitives";
import "./task-tool-picker.css";

export interface TaskToolOption {
  id: string;
  serverId: string;
  toolName: string;
  estimatedTokens: number;
  expiresAt: number;
  selected: boolean;
  schema: string | null;
}

const MAX_SELECTED_TOOLS = 32;
const MAX_SCHEMA_UTF8_BYTES = 8192;
const MAX_TIMEOUT_MS = 0x7fffffff;
const MAX_SAFE_DATE_MS = 8_640_000_000_000_000;

const utf8Encoder = new TextEncoder();
const expiryFormatter = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

function isValidTimestamp(expiresAt: number): boolean {
  return (
    Number.isSafeInteger(expiresAt) &&
    expiresAt > 0 &&
    expiresAt <= MAX_SAFE_DATE_MS
  );
}

function isToolExpired(expiresAt: number, now: number): boolean {
  return !isValidTimestamp(expiresAt) || expiresAt <= now;
}

function isValidSelectedSchema(schema: string | null): schema is string {
  if (typeof schema !== "string" || schema.length === 0) return false;
  return utf8Encoder.encode(schema).byteLength <= MAX_SCHEMA_UTF8_BYTES;
}

function formatExpiry(expiresAt: number): {
  text: string;
  iso: string | undefined;
} {
  if (!isValidTimestamp(expiresAt)) {
    return { text: "未知时间", iso: undefined };
  }
  const date = new Date(expiresAt);
  return {
    text: expiryFormatter.format(date),
    iso: date.toISOString(),
  };
}

export function TaskToolPicker({
  tools,
  onChange,
  disabled = false,
}: {
  tools: readonly TaskToolOption[];
  onChange: (ids: string[]) => void;
  disabled?: boolean;
}) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (tools.length === 0) return;
    const current = Date.now();
    let nextExpiry: number | null = null;
    for (const tool of tools) {
      if (!isValidTimestamp(tool.expiresAt)) continue;
      if (tool.expiresAt > now) {
        if (nextExpiry === null || tool.expiresAt < nextExpiry) {
          nextExpiry = tool.expiresAt;
        }
      }
    }
    if (nextExpiry === null) return;
    const delay = Math.min(MAX_TIMEOUT_MS, Math.max(0, nextExpiry - current));
    const timer = window.setTimeout(() => {
      setNow(Date.now());
    }, delay);
    return () => {
      window.clearTimeout(timer);
    };
  }, [tools, now]);

  if (tools.length === 0) return null;

  const selectedIds: string[] = [];
  const seenSelected = new Set<string>();
  let hasSelectedExpired = false;
  let hasAnyExpired = false;
  let hasInvalidSelectedSchema = false;

  for (const tool of tools) {
    const expired = isToolExpired(tool.expiresAt, now);
    if (expired) {
      hasAnyExpired = true;
    }
    if (tool.selected) {
      if (!seenSelected.has(tool.id)) {
        seenSelected.add(tool.id);
        selectedIds.push(tool.id);
      }
      if (expired) {
        hasSelectedExpired = true;
      }
      if (!isValidSelectedSchema(tool.schema)) {
        hasInvalidSelectedSchema = true;
      }
    }
  }

  const atLimit = selectedIds.length >= MAX_SELECTED_TOOLS;
  const overLimit = selectedIds.length > MAX_SELECTED_TOOLS;

  return (
    <fieldset className="fy-task-tool-picker">
      <legend>本次附带的 MCP 工具说明</legend>
      <p className="fy-task-tool-picker-note">
        所选工具说明仅随这一次请求发送给当前模型，默认不附带，不会授权执行。
      </p>
      {hasSelectedExpired ? (
        <InlineNotice tone="warning">
          所选工具说明已过期，当前不能继续发送；请取消勾选过期项或重新检查。
        </InlineNotice>
      ) : hasAnyExpired ? (
        <InlineNotice tone="warning">
          部分工具说明已过期，当前不能继续勾选；如需使用请重新检查。
        </InlineNotice>
      ) : null}
      {hasInvalidSelectedSchema ? (
        <InlineNotice tone="warning">
          工具说明内容异常，暂无法复核实际发送文本；请取消勾选或重新检查。
        </InlineNotice>
      ) : null}
      {overLimit ? (
        <InlineNotice tone="warning">
          单次最多附带 32 项工具说明，请取消多余项后再继续。
        </InlineNotice>
      ) : atLimit ? (
        <p className="fy-task-tool-picker-note" role="status">
          已选 32 / 32 项（单次最多附带 32
          项工具说明）；如需更换请先取消已选项。
        </p>
      ) : null}
      <div className="fy-task-tool-list">
        {tools.map((tool) => {
          const expired = isToolExpired(tool.expiresAt, now);
          const expiry = formatExpiry(tool.expiresAt);
          const checkboxDisabled =
            disabled || (!tool.selected && (expired || atLimit));
          const schemaText =
            tool.selected && isValidSelectedSchema(tool.schema)
              ? tool.schema
              : null;

          return (
            <div
              key={tool.id}
              className="fy-task-tool-item"
              data-selected={tool.selected ? "true" : "false"}
              data-expired={expired ? "true" : "false"}
            >
              <label className="fy-task-tool-label">
                <Checkbox
                  checked={tool.selected}
                  disabled={checkboxDisabled}
                  onCheckedChange={(include) => {
                    if (disabled) return;
                    if (!include) {
                      onChange(selectedIds.filter((id) => id !== tool.id));
                      return;
                    }
                    const liveNow = Date.now();
                    if (isToolExpired(tool.expiresAt, liveNow)) {
                      setNow(liveNow);
                      return;
                    }
                    if (
                      selectedIds.length >= MAX_SELECTED_TOOLS ||
                      seenSelected.has(tool.id)
                    ) {
                      return;
                    }
                    onChange([...selectedIds, tool.id]);
                  }}
                />
                <span className="fy-task-tool-summary">
                  <span className="fy-task-tool-title">
                    {tool.serverId} · {tool.toolName}
                  </span>
                  <span className="fy-task-tool-meta">
                    {" · "}约 {tool.estimatedTokens} 个 Token{" · "}
                    {expired ? (
                      <>
                        已过期
                        {expiry.iso ? (
                          <>
                            （<time dateTime={expiry.iso}>{expiry.text}</time>）
                          </>
                        ) : null}
                      </>
                    ) : (
                      <>
                        有效期至{" "}
                        {expiry.iso ? (
                          <time dateTime={expiry.iso}>{expiry.text}</time>
                        ) : (
                          expiry.text
                        )}
                      </>
                    )}
                  </span>
                </span>
              </label>
              {schemaText !== null ? (
                <details className="fy-task-tool-schema">
                  <summary
                    tabIndex={0}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        const details = event.currentTarget.parentElement;
                        if (details instanceof HTMLDetailsElement) {
                          details.open = !details.open;
                        }
                      }
                    }}
                  >
                    查看实际发送的说明（{tool.serverId} · {tool.toolName}）
                  </summary>
                  <pre className="fy-task-tool-schema-text">{schemaText}</pre>
                </details>
              ) : null}
            </div>
          );
        })}
      </div>
    </fieldset>
  );
}
