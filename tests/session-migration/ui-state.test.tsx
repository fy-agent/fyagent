import { SessionStages } from "@/pages/sessions/components/SessionStages";
import { SessionEvidenceDetails } from "@/pages/sessions/components/SessionEvidenceDetails";
import { ConversationStream } from "@/pages/sessions/components/ConversationStream";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { StatusBanners } from "@/pages/sessions/components/StatusBanners";
import {
  classifyRestoreResults,
  getSessionExtractionCompatibility,
  migratableSessionSchema,
  type RestoreAttempt,
} from "@/shared/features/session-migration";
import { restoreAttemptSample, sessionPackageSample } from "./samples";
import {
  restoreAttemptFeedback,
  canRetryRestoreRequest,
} from "@/pages/sessions/failure-feedback";

function attempt(overrides: Record<string, unknown> = {}): RestoreAttempt {
  return restoreAttemptSample(overrides) as unknown as RestoreAttempt;
}

describe("session migration verification presentation", () => {
  it("uses persisted stage for write truth while leaving an unrecorded failure phase explicit", () => {
    const error = {
      code: "nativeProtocolFailed",
      detail: { reason: "timeout SECRET" },
    };
    const failed = attempt({ stage: "failed", lastError: error });
    expect(restoreAttemptFeedback(failed).phase).toContain("失败阶段未记录");
    expect(restoreAttemptFeedback(failed).writeSummary).toContain(
      "本次未向目标位置写入会话记录",
    );
    expect(restoreAttemptFeedback(failed).nextStep).toContain(
      "所选会话均未写入目标位置时可直接重试",
    );
    expect(
      restoreAttemptFeedback(
        attempt({ stage: "needsReconciliation", lastError: error }),
      ).writeSummary,
    ).toContain("待核对");
    expect(
      restoreAttemptFeedback(
        attempt({ stage: "nativeWritten", lastError: error }),
      ).writeSummary,
    ).toContain("已写入目标会话");
    expect(restoreAttemptFeedback(failed).message).not.toContain("SECRET");
  });

  it("requires the complete selected request for a safe retry, excluding foreign, missing and mixed receipts", () => {
    const first = attempt({
      stage: "failed",
      requestId: "same",
      snapshotId: "first",
    });
    const second = attempt({
      stage: "failed",
      requestId: "same",
      snapshotId: "second",
    });
    const request = {
      requestId: "same",
      snapshotIds: ["first", "second"],
      targetProviderId: "codex",
      requestKind: "defaultImport" as const,
      packagePath: "/tmp/package.json",
      targetWorkspace: "/tmp/original-workspace",
    };
    expect(canRetryRestoreRequest([first, second], request)).toBe(true);
    for (const receipts of [
      [first],
      [first, { ...second, requestId: "other" }],
      [first, { ...second, requestKind: "saveAsNewCopy" as const }],
      [first, { ...second, stage: "nativeWritten" as const }],
      [first, { ...second, stage: "needsReconciliation" as const }],
    ]) {
      expect(canRetryRestoreRequest(receipts, request)).toBe(false);
    }
  });
  it("keeps a user claim orthogonal to the native-written system stage", () => {
    render(
      <StatusBanners
        stage="nativeWritten"
        activeAttempt={attempt({
          stage: "nativeWritten",
          userAttestation: {
            attestedAt: 1_795_478_402_000,
            claimedStage: "nextTurnReplyVerified",
            note: "用户自报已续聊",
          },
        })}
      />,
    );

    expect(
      screen.getByText("已写入目标会话 · 历史待核对", { exact: true }),
    ).toBeInTheDocument();
    expect(screen.queryByText(/标记手动确认续聊/u)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "系统读回核验" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("does not hide a disabled capability warning after user attestation", () => {
    render(
      <StatusBanners
        stage="nativeWritten"
        isCapabilityVerified={false}
        activeAttempt={attempt({
          userAttestation: {
            attestedAt: 1_795_478_402_000,
            claimedStage: "nextTurnReplyVerified",
          },
        })}
      />,
    );

    expect(
      screen.getByText("当前版本的恢复能力尚未验证", { exact: true }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("presents source extraction separately from the target writer and system receipt", () => {
    render(
      <SessionStages
        sourceRead="available"
        extraction="unavailable"
        probe={{
          providerId: "codex",
          installed: true,
          detectedVersion: "0.154.0",
          extractionSupported: false,
          writeSupported: true,
          reasonCode: "extractionRuleUnavailable",
        }}
        attempt={attempt({
          stage: "nativeWritten",
          userAttestation: {
            attestedAt: 1_795_478_402_000,
            claimedStage: "nextTurnReplyVerified",
          },
        })}
      />,
    );
    expect(screen.getByText("原文已读取", { exact: true })).toBeVisible();
    expect(
      screen.getByText("提取不可用；可用原文仍可查看", { exact: true }),
    ).toBeVisible();
    expect(screen.getByText(/本机版本支持写入恢复/u)).toBeVisible();
    expect(
      screen.getByText("已写入目标会话 · 历史待核对", { exact: true }),
    ).toBeVisible();
    expect(screen.getByText("迁移包已校验", { exact: true })).toBeVisible();
    expect(
      screen.getByText("系统已确认写入目标存储", { exact: true }),
    ).toBeVisible();
    expect(
      screen.getByText("目标历史尚未核对通过", { exact: true }),
    ).toBeVisible();
    expect(
      screen.getByText("尚未核对软件能否打开、重启后能否查看历史和继续对话", {
        exact: true,
      }),
    ).toBeVisible();
    expect(
      screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
    ).toBeNull();
  });

  it("omits first-screen attestation banners after readback without a second self-report action", () => {
    render(
      <StatusBanners
        stage="nativeReadbackVerified"
        activeAttempt={attempt({
          stage: "nativeReadbackVerified",
          userAttestation: {
            attestedAt: 1_795_478_402_000,
            claimedStage: "nextTurnReplyVerified",
          },
        })}
      />,
    );
    expect(screen.getByText("已恢复到 Codex", { exact: true })).toBeVisible();
    expect(screen.queryByText(/标记手动确认续聊/u)).toBeNull();
    expect(
      screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: "标记：我已手动续聊" }),
    ).toBeNull();
  });

  it.each(["nativeReadbackVerified", "nextTurnRequestVerified"] as const)(
    "does not promote %s to a real model reply from user attestation",
    (stage) => {
      render(
        <SessionStages
          attempt={attempt({
            stage,
            userAttestation: {
              attestedAt: 1_795_478_402_000,
              claimedStage: "nextTurnReplyVerified",
            },
          })}
        />,
      );
      expect(
        screen.getByText("系统已核验目标本地历史", { exact: true }),
      ).toBeVisible();
      expect(
        screen.queryByText("系统已验证真实模型回复", { exact: true }),
      ).toBeNull();
      expect(
        screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
      ).toBeNull();
    },
  );

  it("omits user-provided notes from StatusBanners while preserving non-empty legacy notes inside collapsed SessionEvidenceDetails", () => {
    const withNote = attempt({
      stage: "nativeReadbackVerified",
      userAttestation: {
        attestedAt: 1_795_478_402_000,
        claimedStage: "nextTurnReplyVerified",
        note: "private user note",
      },
    });
    render(
      <>
        <StatusBanners
          stage="nativeReadbackVerified"
          activeAttempt={withNote}
        />
        <SessionEvidenceDetails attempt={withNote} />
      </>,
    );
    expect(screen.queryByText(/标记手动确认续聊/u)).toBeNull();
    expect(
      screen.getByText("历史备注：private user note", { exact: true }),
    ).not.toBeVisible();
  });

  it("presents unresolved side effects as reconciliation, not safe failure", () => {
    render(
      <StatusBanners
        stage="needsReconciliation"
        activeAttempt={attempt({ stage: "needsReconciliation" })}
      />,
    );

    expect(
      screen.getByText("写入结果待核对", { exact: true }),
    ).toBeInTheDocument();
    expect(screen.getByText(/禁止盲目重试/u)).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /重试/u }),
    ).not.toBeInTheDocument();
  });

  it("distinguishes a genuinely incomplete user turn from indeterminate assistant output", () => {
    const { rerender } = render(
      <StatusBanners hasIncompleteTurn isIndeterminate={false} />,
    );
    expect(
      screen.getByText("包含未完成轮次 · 仅保留用户提示词原文", {
        exact: true,
      }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("无法从现有记录判定最终答复，暂无法导出此会话。", {
        exact: true,
      }),
    ).not.toBeInTheDocument();

    rerender(<StatusBanners hasIncompleteTurn isIndeterminate />);
    expect(
      screen.getByText("无法确定最终答复 · 此来源暂不可导出", { exact: true }),
    ).toBeInTheDocument();
    expect(
      screen.getByText("无法从现有记录判定最终答复，暂无法导出此会话。", {
        exact: true,
      }),
    ).toBeInTheDocument();

    render(
      <ConversationStream
        turns={[
          {
            turnNumber: 1,
            userMessage: { seq: 0, kind: "userText", text: "Q1" },
            isIncomplete: false,
            isIndeterminate: true,
          },
          {
            turnNumber: 2,
            userMessage: { seq: 1, kind: "userText", text: "Q2" },
            isIncomplete: true,
            isIndeterminate: false,
          },
        ]}
        rawMessages={[]}
      />,
    );
    expect(
      screen.getAllByText("本轮未生成完整回复", { exact: true }),
    ).toHaveLength(2);
  });
  it("never presents native readback as a real model reply", () => {
    render(<StatusBanners stage="nativeReadbackVerified" />);
    expect(
      screen.getByText("目标历史核验通过", { exact: true }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("真实模型续聊回复验证通过", { exact: true }),
    ).not.toBeInTheDocument();
  });
  it("keeps written-only and mixed batches pending until every history is verified", () => {
    for (const stages of [
      ["nativeWritten"],
      ["nativeReadbackVerified", "nativeWritten"],
    ]) {
      const result = classifyRestoreResults(
        stages.map((stage) => attempt({ stage })),
      );
      expect(result.isAllCleanSuccess).toBe(false);
      expect(result.bannerTone).toBe("warning");
      expect(result.summaryTitle).toBe("已写入，历史待核对");
    }
    expect(
      classifyRestoreResults([attempt({ stage: "nativeReadbackVerified" })])
        .isAllCleanSuccess,
    ).toBe(true);
    expect(classifyRestoreResults([]).summaryTitle).toBe("暂无导入记录");
    expect(
      classifyRestoreResults([attempt({ stage: "nativeReadbackVerified" })], {
        hasIncompleteSelection: true,
      }),
    ).toMatchObject({
      isAllCleanSuccess: false,
      summaryTitle: "尚未收到完整导入结果",
    });
    expect(
      classifyRestoreResults([attempt({ stage: "failed" })], {
        canRetryBatch: true,
      }).summaryDescription,
    ).toContain("可直接点击「重试同一恢复」重新执行");
    expect(
      classifyRestoreResults([attempt({ stage: "failed" })], {
        canRetryBatch: false,
      }).summaryDescription,
    ).toContain("不要重新提交整个批次");
  });

  it("shows compatibility mode only for unverified Codex CLI versions and hides it for verified versions", () => {
    const buildSession = (
      providerId: string,
      cliVersion?: string,
      verifiedVersions: string[] = ["=0.154.0", "=0.166.0"],
    ) => {
      const raw = structuredClone(sessionPackageSample());
      const session = (raw.sessions as Array<Record<string, unknown>>)[0];
      const origin = session.origin as Record<string, unknown>;
      origin.providerId = providerId;
      if (cliVersion === undefined) {
        delete origin.cliVersion;
      } else {
        origin.cliVersion = cliVersion;
      }
      (session.extraction as Record<string, unknown>).ruleVerifiedVersions =
        verifiedVersions;
      return migratableSessionSchema.parse(session);
    };

    for (const version of [
      "0.154.0",
      "0.166.0",
      "v0.166.0",
      "0.166.0+build.1",
      "v0.166.0+abc123",
    ]) {
      const compat = getSessionExtractionCompatibility(
        buildSession("codex", version),
      );
      expect(compat.mode).toBe("verified");
      expect(compat.badgeText).toBeUndefined();
    }

    const prerelease = getSessionExtractionCompatibility(
      buildSession("codex", "0.166.0-rc.1"),
    );
    expect(prerelease.mode).toBe("tolerant");
    expect(prerelease.badgeText).toBe("兼容模式提取（CLI v0.166.0-rc.1）");

    const newer = getSessionExtractionCompatibility(
      buildSession("codex", "0.180.0"),
    );
    expect(newer.mode).toBe("tolerant");
    expect(newer.badgeText).toBe("兼容模式提取（CLI v0.180.0）");

    const majorOne = getSessionExtractionCompatibility(
      buildSession("codex", "v1.0.0"),
    );
    expect(majorOne.mode).toBe("tolerant");
    expect(majorOne.badgeText).toBe("兼容模式提取（CLI v1.0.0）");

    const absent = getSessionExtractionCompatibility(
      buildSession("codex", undefined),
    );
    expect(absent.mode).toBe("tolerant");
    expect(absent.badgeText).toBe("已按兼容规则提取（未记录版本）");

    expect(
      getSessionExtractionCompatibility(
        buildSession("hermes", undefined, ["=0.20.5"]),
      ).mode,
    ).toBe("verified");
  });
});
