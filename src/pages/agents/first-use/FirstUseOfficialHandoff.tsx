import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";

import { getAgentBrand } from "../../../shared/assets/agents";
import { resolveAgentSourceLinks } from "../../../shared/features/agents";
import { ExternalLinkButton } from "../../../shared/features/controls/ExternalLinkButton";
import { AGENT_DISPLAY_ORDER } from "../../../shared/features/directory";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
} from "../../../shared/features/types";
import { Button } from "../../../shared/ui/Button";
import { BrandIconFrame } from "../../../shared/ui/catalog";
import { InlineNotice } from "../../../shared/ui/primitives";
import { FIRST_USE_OFFICIAL_CLI_COMMANDS } from "../firstUseRecommendations";

export interface FirstUseOfficialHandoffProps {
  entries: readonly AgentCatalogEntry[];
  awaitingReturn: boolean;
  isProbing: boolean;
  disabled: boolean;
  onHandoffTriggered: () => void;
  onRescan: () => void;
}

type KeyboardOrigin = {
  agentId: AgentCatalogId;
  button: HTMLButtonElement;
  top: number;
};

function keyboardOrigin(
  event: MouseEvent<HTMLButtonElement>,
  agentId: AgentCatalogId,
): KeyboardOrigin | null {
  return event.detail === 0 && event.currentTarget === document.activeElement
    ? {
        agentId,
        button: event.currentTarget,
        top: event.currentTarget.getBoundingClientRect().top,
      }
    : null;
}

function orderedHandoffEntries(
  entries: readonly AgentCatalogEntry[],
): AgentCatalogEntry[] {
  const rank = new Map<AgentCatalogId, number>(
    AGENT_DISPLAY_ORDER.map((id, index) => [id, index]),
  );
  return [...entries].sort(
    (a, b) =>
      (rank.get(a.id) ?? Number.MAX_SAFE_INTEGER) -
      (rank.get(b.id) ?? Number.MAX_SAFE_INTEGER),
  );
}

/**
 * #467 Official Download & CLI Command Handoff surface for first-use (#510 AC-5D).
 * Uses exclusively native catalog officialLinks (never a second URL table) and
 * verified copyable CLI commands, never invoking privileged third-party installers.
 */
export function FirstUseOfficialHandoff({
  entries,
  awaitingReturn,
  isProbing,
  disabled,
  onHandoffTriggered,
  onRescan,
}: FirstUseOfficialHandoffProps) {
  const [copiedAgentId, setCopiedAgentId] = useState<AgentCatalogId | null>(
    null,
  );
  const [copyError, setCopyError] = useState<string | null>(null);
  const ordered = orderedHandoffEntries(entries);
  const linkOrigin = useRef<KeyboardOrigin | null>(null);
  const [resultOrigin, setResultOrigin] = useState<KeyboardOrigin | null>(null);
  useLayoutEffect(() => {
    // Reveal only this action's result, never follow a user who has moved on.
    if (
      !resultOrigin ||
      resultOrigin.button !== document.activeElement ||
      Math.abs(
        resultOrigin.button.getBoundingClientRect().top - resultOrigin.top,
      ) > 1
    )
      return;
    resultOrigin.button
      .closest("article")
      ?.querySelector<HTMLElement>('[role="status"], [role="alert"]')
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [resultOrigin]);
  // Leaving the guide or starting a newer scan retires pending handoffs.
  const session = useMemo(
    () => (disabled || isProbing ? null : Symbol()),
    [disabled, isProbing],
  );
  const current = useRef<symbol | null>(null);
  const copying = useRef<symbol | null>(null);
  useLayoutEffect(() => {
    current.current = session;
    return () => {
      current.current = null;
      linkOrigin.current = null;
    };
  }, [session]);
  const isCurrent = () => session !== null && current.current === session;

  useEffect(() => {
    if (!copiedAgentId) return;
    const timer = window.setTimeout(() => setCopiedAgentId(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedAgentId]);

  const handleCopyCommand = async (
    agentId: AgentCatalogId,
    displayName: string,
    command: string,
    origin: KeyboardOrigin | null,
  ) => {
    if (!isCurrent() || copying.current === session) return;
    copying.current = session;
    setCopyError(null);
    try {
      if (!navigator.clipboard?.writeText) {
        throw new Error("clipboard_unavailable");
      }
      await navigator.clipboard.writeText(command);
      if (!isCurrent()) return;
      setResultOrigin(origin);
      setCopiedAgentId(agentId);
      onHandoffTriggered();
    } catch {
      if (!isCurrent()) return;
      setResultOrigin(origin);
      setCopyError(
        `暂时无法自动复制 ${displayName} 的安装命令，请手动选中命令文本复制。`,
      );
    } finally {
      if (copying.current === session) copying.current = null;
    }
  };

  const feedback = copyError ? (
    <InlineNotice tone="error">{copyError}</InlineNotice>
  ) : awaitingReturn ? (
    <InlineNotice tone="info">
      已完成官方引导跳转或复制命令。完成安装后切回 FyAgent
      会自动复扫；安装完成不代表模型已就绪，届时会继续引导接通账号或模型，且保留你的草稿原文。
    </InlineNotice>
  ) : null;

  return (
    <section className="fy-first-use-handoff" aria-label="官方获取与安装引导">
      <div className="fy-first-use-handoff-header">
        <div>
          <h2>通过官方渠道获取 AI 软件</h2>
          <p>
            仅提供官方下载入口与可复制命令，不自动执行提权安装；安装完成后切回应用会自动复扫本机状态。
          </p>
        </div>
        <Button disabled={disabled || isProbing} onClick={onRescan}>
          {isProbing ? "正在复扫…" : "立即复扫本机状态"}
        </Button>
      </div>

      {!resultOrigin && feedback}

      <div className="fy-first-use-handoff-list">
        {ordered.map((entry) => {
          const sourceLinks = resolveAgentSourceLinks(entry.officialLinks);
          const primaryLink =
            sourceLinks.find((link) => link.category === "download") ??
            sourceLinks.find((link) => link.category === "homepage") ??
            sourceLinks[0] ??
            null;
          const cliCommand = FIRST_USE_OFFICIAL_CLI_COMMANDS[entry.id];
          const copied = copiedAgentId === entry.id;

          return (
            <article
              key={entry.id}
              className="fy-first-use-handoff-card"
              data-agent-id={entry.id}
            >
              <div className="fy-first-use-handoff-card-top">
                <BrandIconFrame asset={getAgentBrand(entry.id)} size="detail" />
                <div className="fy-first-use-handoff-meta">
                  <h3>{entry.displayName}</h3>
                  <p>{entry.description}</p>
                </div>
              </div>

              <div className="fy-first-use-handoff-actions">
                {primaryLink ? (
                  <span>
                    <ExternalLinkButton
                      url={primaryLink.url}
                      keepKeyboardFocus
                      onClickCapture={(event) => {
                        if (
                          event.currentTarget.getAttribute("aria-busy") ===
                          "true"
                        )
                          return;
                        linkOrigin.current = keyboardOrigin(event, entry.id);
                      }}
                      onOpened={() => {
                        if (!isCurrent()) return;
                        setResultOrigin(linkOrigin.current);
                        setCopyError(null);
                        onHandoffTriggered();
                      }}
                      disabled={disabled || isProbing}
                      className="fy-first-use-handoff-link"
                    >
                      {primaryLink.label}
                    </ExternalLinkButton>
                  </span>
                ) : null}

                {cliCommand ? (
                  <div className="fy-first-use-cli-box">
                    <code className="fy-first-use-cli-code">
                      {cliCommand.command}
                    </code>
                    <Button
                      disabled={disabled || isProbing}
                      aria-label={`复制 ${entry.displayName} 官方安装命令`}
                      onClick={(event) =>
                        void handleCopyCommand(
                          entry.id,
                          entry.displayName,
                          cliCommand.command,
                          keyboardOrigin(event, entry.id),
                        )
                      }
                    >
                      {copied ? "已复制命令" : "复制命令"}
                    </Button>
                    <span className="fy-first-use-cli-note">
                      {cliCommand.prerequisite}
                    </span>
                  </div>
                ) : null}
              </div>
              {resultOrigin?.agentId === entry.id && feedback}
            </article>
          );
        })}
      </div>
    </section>
  );
}
