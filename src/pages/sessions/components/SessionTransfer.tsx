import { useRef, useState } from "react";
import { SwapIcon } from "@phosphor-icons/react/dist/csr/Swap";
import { DownloadSimpleIcon } from "@phosphor-icons/react/dist/csr/DownloadSimple";
import { UploadSimpleIcon } from "@phosphor-icons/react/dist/csr/UploadSimple";
import { ClockCounterClockwiseIcon } from "@phosphor-icons/react/dist/csr/ClockCounterClockwise";
import { Button } from "../../../shared/ui/Button";
import { Dialog } from "../../../shared/ui/Dialog";
import { FeatureSearch } from "../../../shared/ui/FeatureSearch";
import { formatPrimaryShortcut } from "../../../shared/platform/shortcuts";
import {
  getSessionStableKey,
  type SessionMeta,
} from "../../../shared/features/session-migration";
import { SessionRows } from "./SessionRows";
import { threadTitle } from "./session-labels";

export function SessionTransfer({
  sessions,
  active,
  onExport,
  onImport,
  onHistory,
  attemptCount,
}: {
  sessions: SessionMeta[];
  active: string | null;
  onExport: (sessions: SessionMeta[], origin: HTMLElement | null) => void;
  onImport: (origin: HTMLElement | null) => void;
  onHistory: () => void;
  attemptCount: number;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [step, setStep] = useState<"menu" | "pick" | null>(null);
  const [keys, setKeys] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const selected =
    step === "pick"
      ? sessions.filter((s) => keys.has(getSessionStableKey(s)))
      : [];
  const toggle = (items: SessionMeta[], checked: boolean) =>
    setKeys((prev) => {
      const next = new Set(prev);
      for (const item of items) {
        const key = getSessionStableKey(item);
        if (checked) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  const q = search.trim().toLowerCase();
  const shown = q
    ? sessions.filter((s) =>
        [threadTitle(s), s.projectDir, s.providerId].some((part) =>
          part?.toLowerCase().includes(q),
        ),
      )
    : sessions;
  return (
    <>
      <Button
        ref={trigger}
        aria-haspopup="dialog"
        onClick={() => setStep("menu")}
      >
        <SwapIcon size={16} />
        会话迁移
      </Button>
      <Dialog
        open={step !== null}
        title={step === "pick" ? "导出会话" : "会话迁移"}
        originRef={trigger}
        onOpenChange={(open) => {
          if (!open) setStep(null);
        }}
        description={
          step === "pick"
            ? "只带走提问和最终回复。项目文件留在本机。"
            : undefined
        }
        actions={
          step === "pick" ? (
            <>
              <Button onClick={() => setStep("menu")}>返回</Button>
              <Button
                className="fy-control-button-primary"
                disabled={selected.length === 0}
                onClick={() => {
                  setStep(null);
                  onExport(selected, trigger.current);
                }}
              >
                预览导出（{selected.length}）
              </Button>
            </>
          ) : undefined
        }
      >
        {step === "pick" ? (
          <>
            <FeatureSearch
              value={search}
              onValueChange={setSearch}
              placeholder="搜索项目或会话"
              ariaLabel="搜索要导出的会话"
            />
            <div className="fy-thread-choices">
              <SessionRows
                sessions={shown}
                searching={Boolean(q)}
                selection={{ keys, toggle }}
              />
              {!shown.length && <p>没有找到相关会话。</p>}
            </div>
          </>
        ) : (
          <div className="fy-thread-transfer">
            <Button
              disabled={!sessions.length}
              onClick={() => {
                setKeys(new Set(active ? [active] : []));
                setSearch("");
                setStep("pick");
              }}
            >
              <DownloadSimpleIcon size={18} />
              导出会话<small>{formatPrimaryShortcut("E")}</small>
            </Button>
            <Button
              onClick={() => {
                setStep(null);
                onImport(trigger.current);
              }}
            >
              <UploadSimpleIcon size={18} />
              导入会话<small>{formatPrimaryShortcut("I")}</small>
            </Button>
            <Button
              onClick={() => {
                setStep(null);
                onHistory();
              }}
            >
              <ClockCounterClockwiseIcon size={18} />
              恢复记录<small>{attemptCount}</small>
            </Button>
          </div>
        )}
      </Dialog>
    </>
  );
}
