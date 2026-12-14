import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ByokBackupPanel } from "@/pages/models/ByokBackupPanel";
import {
  formatUsdMicros,
  parseBackupOverview,
  parseUsdToMicros,
  validateBillingTextField,
  type BackupAttempt,
  type BackupOverview,
  type BackupPolicy,
  type BackupSource,
  type BillingIdentity,
  type ByokBackupPort,
} from "@/shared/features/byok-backup";

const FIXED_NOW_MS = new Date(2026, 5, 10, 12, 0, 0, 0).getTime();
const DAY_MS = 24 * 60 * 60 * 1000;

const SOURCE_PRIMARY: BackupSource = {
  id: "src-primary-opaque-01",
  name: "Acme Enterprise US-East Primary",
  origin: "https://api.acme-us.example.com",
  model: "gpt-5.4",
  revision: "rev-p-001",
};

const SOURCE_BACKUP_SAME_MODEL: BackupSource = {
  id: "src-backup-opaque-02",
  name: "Personal Fallback EU-West",
  origin: "https://backup.acme-us.example.com",
  model: "gpt-5.4",
  revision: "rev-b-002",
};

const SOURCE_BACKUP_DIFF_MODEL: BackupSource = {
  id: "src-backup-opaque-03",
  name: "Other Model Backup",
  origin: "https://other.acme-us.example.com",
  model: "gpt-4.1",
  revision: "rev-b-003",
};

const SAMPLE_BILLING: BillingIdentity = {
  kind: "enterprise",
  orgId: "org_acme_01",
  billingEntity: "Acme Corp",
  region: "us-east",
  complianceDomain: "acme-prod-us",
};

function makePolicy(overrides: Partial<BackupPolicy> = {}): BackupPolicy {
  return {
    primary: {
      id: SOURCE_PRIMARY.id,
      revision: SOURCE_PRIMARY.revision,
      billing: { ...SAMPLE_BILLING },
      fixedUsdMicros: 15_000,
    },
    backup: {
      id: SOURCE_BACKUP_SAME_MODEL.id,
      revision: SOURCE_BACKUP_SAME_MODEL.revision,
      billing: { ...SAMPLE_BILLING },
      fixedUsdMicros: 20_000,
    },
    capUsdMicros: 5_000_000,
    expiresAtMs: FIXED_NOW_MS + 7 * DAY_MS,
    scope: "codex_plain_text",
    confirmed: true,
    ...overrides,
  };
}

function makeAttempt(overrides: Partial<BackupAttempt> = {}): BackupAttempt {
  return {
    id: "att-001",
    version: "v-policy-1",
    atMs: FIXED_NOW_MS - 60_000,
    primaryId: SOURCE_PRIMARY.id,
    backupId: SOURCE_BACKUP_SAME_MODEL.id,
    reservedUsdMicros: 20_000,
    outcome: "received",
    ...overrides,
  };
}

function makeOverview(overrides: Partial<BackupOverview> = {}): BackupOverview {
  return {
    version: "v1",
    policy: null,
    usedUsdMicros: 0,
    sources: [SOURCE_PRIMARY, SOURCE_BACKUP_SAME_MODEL],
    activeId: SOURCE_PRIMARY.id,
    eligible: false,
    attempts: [],
    ...overrides,
  };
}

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function expandPanel(user: ReturnType<typeof userEvent.setup>) {
  const toggle = screen.getByRole("button", { name: /备用 API Key 容灾/ });
  await user.click(toggle);
}

async function fillValidForm(
  user: ReturnType<typeof userEvent.setup>,
  options: {
    backupId?: string;
    primaryKind?: string;
    backupKind?: string;
    primaryOrg?: string;
    backupOrg?: string;
    primaryEntity?: string;
    backupEntity?: string;
    primaryRegion?: string;
    backupRegion?: string;
    primaryDomain?: string;
    backupDomain?: string;
    primaryUsd?: string;
    backupUsd?: string;
    capUsd?: string;
    expiresInput?: string;
    checkConsent?: boolean;
  } = {},
) {
  const {
    backupId = SOURCE_BACKUP_SAME_MODEL.id,
    primaryKind = "enterprise",
    backupKind = "enterprise",
    primaryOrg = "org_acme_01",
    backupOrg = "org_acme_01",
    primaryEntity = "Acme Corp",
    backupEntity = "Acme Corp",
    primaryRegion = "us-east",
    backupRegion = "us-east",
    primaryDomain = "acme-prod-us",
    backupDomain = "acme-prod-us",
    primaryUsd = "0.015",
    backupUsd = "0.02",
    capUsd = "5",
    expiresInput = "2026-06-17T12:00",
    checkConsent = true,
  } = options;

  await user.selectOptions(
    screen.getByLabelText("主来源主体类型"),
    primaryKind,
  );
  await user.type(screen.getByLabelText("主来源组织标识"), primaryOrg);
  await user.type(screen.getByLabelText("主来源付款主体"), primaryEntity);
  await user.type(screen.getByLabelText("主来源地区"), primaryRegion);
  await user.type(screen.getByLabelText("主来源合规域"), primaryDomain);
  await user.type(
    screen.getByLabelText("主来源固定单次报价（美元）"),
    primaryUsd,
  );

  await user.selectOptions(screen.getByLabelText("备用来源"), backupId);
  await user.selectOptions(
    screen.getByLabelText("备用来源主体类型"),
    backupKind,
  );
  await user.type(screen.getByLabelText("备用来源组织标识"), backupOrg);
  await user.type(screen.getByLabelText("备用来源付款主体"), backupEntity);
  await user.type(screen.getByLabelText("备用来源地区"), backupRegion);
  await user.type(screen.getByLabelText("备用来源合规域"), backupDomain);
  await user.type(
    screen.getByLabelText("备用来源固定单次报价（美元）"),
    backupUsd,
  );

  await user.type(screen.getByLabelText("授权总额上限（美元）"), capUsd);
  await user.type(screen.getByLabelText("授权有效期至"), expiresInput);

  if (checkConsent) {
    await user.click(
      screen.getByRole("checkbox", { name: /我已依据服务商合同核对/ }),
    );
  }
}

describe("byok-backup pure contract helpers", () => {
  it("parses exact USD decimals up to 6 places within (0, 10000] into integer micros", () => {
    expect(parseUsdToMicros("0.000001", "单价")).toEqual({
      ok: true,
      micros: 1,
    });
    expect(parseUsdToMicros("0.29", "单价")).toEqual({
      ok: true,
      micros: 290_000,
    });
    expect(parseUsdToMicros("19.99", "单价")).toEqual({
      ok: true,
      micros: 19_990_000,
    });
    expect(parseUsdToMicros("10000", "总额")).toEqual({
      ok: true,
      micros: 10_000_000_000,
    });
    expect(parseUsdToMicros("10000.000000", "总额")).toEqual({
      ok: true,
      micros: 10_000_000_000,
    });

    for (const invalid of [
      "",
      "   ",
      "0",
      "0.000000",
      "-0.01",
      "+1",
      "0.0000001",
      "10000.000001",
      "99999999999",
      "1e2",
      "1,000",
      ".5",
      "5.",
      "abc",
    ]) {
      expect(parseUsdToMicros(invalid, "金额").ok, invalid).toBe(false);
    }

    expect(formatUsdMicros(0)).toBe("$0.00");
    expect(formatUsdMicros(1)).toBe("$0.000001");
    expect(formatUsdMicros(15_000)).toBe("$0.015");
    expect(formatUsdMicros(5_000_000)).toBe("$5.00");
    expect(formatUsdMicros(10_000_000_000)).toBe("$10000.00");
  });

  it("validates billing fields for trim non-empty, 1-80 length, and zero control characters", () => {
    expect(validateBillingTextField("  acme-org  ", "组织标识")).toEqual({
      ok: true,
      value: "acme-org",
    });
    expect(validateBillingTextField("a".repeat(80), "组织标识")).toEqual({
      ok: true,
      value: "a".repeat(80),
    });

    expect(validateBillingTextField("   ", "组织标识").ok).toBe(false);
    expect(validateBillingTextField("a".repeat(81), "组织标识").ok).toBe(false);
    expect(validateBillingTextField("org\n1", "组织标识").ok).toBe(false);
    expect(validateBillingTextField("\torg1", "组织标识").ok).toBe(false);
    expect(validateBillingTextField("org\u00001", "组织标识").ok).toBe(false);
    expect(validateBillingTextField("org\u007f1", "组织标识").ok).toBe(false);
    expect(validateBillingTextField("org\u00851", "组织标识").ok).toBe(false);
  });

  it("rejects malformed BackupOverview payloads fail-closed", () => {
    expect(parseBackupOverview(null)).toBeNull();
    expect(parseBackupOverview([])).toBeNull();
    expect(
      parseBackupOverview({
        ...makeOverview(),
        usedUsdMicros: -1,
      }),
    ).toBeNull();
    expect(
      parseBackupOverview({
        ...makeOverview(),
        attempts: [{ ...makeAttempt(), outcome: "invented" }],
      }),
    ).toBeNull();
    expect(
      parseBackupOverview({
        ...makeOverview(),
        sources: [{ ...SOURCE_PRIMARY, revision: "" }],
      }),
    ).toBeNull();
    expect(parseBackupOverview(makeOverview())).not.toBeNull();
  });
});

describe("ByokBackupPanel (#512)", () => {
  beforeEach(() => {
    vi.spyOn(Date, "now").mockReturnValue(FIXED_NOW_MS);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("stays collapsed by default and only calls port.read when expanded", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);

    const toggle = screen.getByRole("button", { name: /备用 API Key 容灾/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(read).not.toHaveBeenCalled();

    await user.click(toggle);

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(1);
    });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(
      screen.getByText(
        /仅 Codex 代理纯文本、无工具和附件、非流式、每次最多一条备用/,
      ),
    ).toBeInTheDocument();
    expect(screen.getByText(/429 限流（零例外）/)).toBeInTheDocument();

    // Collapse and re-expand without wiping state or issuing unsolicited reads
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    await user.click(toggle);
    expect(read).toHaveBeenCalledTimes(1);

    // Explicit refresh button triggers a fresh read
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
  });

  it("blocks setup when activeId is null or not in verified sources", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview({ activeId: null }));
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(
        screen.getByText(/本机当前未接管可用的 Codex 自备 API 来源/),
      ).toBeInTheDocument();
    });
    expect(
      screen.queryByRole("button", { name: "保存并启用备用授权" }),
    ).not.toBeInTheDocument();
    expect(update).not.toHaveBeenCalled();
  });

  it("never infers billing fields from source names, collects no credentials, and blocks cross-model or mismatched billing", async () => {
    const user = userEvent.setup();
    const read = vi.fn<ByokBackupPort["read"]>().mockResolvedValue(
      makeOverview({
        sources: [
          SOURCE_PRIMARY,
          SOURCE_BACKUP_SAME_MODEL,
          SOURCE_BACKUP_DIFF_MODEL,
        ],
      }),
    );
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    // Billing fields start empty, never inferred from "Acme Enterprise US-East Primary"
    expect(screen.getByLabelText("主来源主体类型")).toHaveValue("");
    expect(screen.getByLabelText("主来源组织标识")).toHaveValue("");
    expect(screen.getByLabelText("主来源付款主体")).toHaveValue("");
    expect(screen.getByLabelText("主来源地区")).toHaveValue("");
    expect(screen.getByLabelText("主来源合规域")).toHaveValue("");
    expect(screen.getByLabelText("备用来源主体类型")).toHaveValue("");
    expect(screen.getByLabelText("备用来源组织标识")).toHaveValue("");

    // No password/secret/API-key credential inputs exist
    const panel = screen.getByTestId("byok-backup-panel");
    expect(panel.querySelector('input[type="password"]')).toBeNull();
    expect(
      screen.queryByRole("textbox", { name: /API Key|密钥|凭据|Token/i }),
    ).toBeNull();

    // Selecting different-model backup shows model mismatch error and disables Save
    await fillValidForm(user, {
      backupId: SOURCE_BACKUP_DIFF_MODEL.id,
    });
    expect(
      screen.getByText(/备用来源的模型必须与主来源完全一致/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();

    // Switch to same-model backup, then mismatch kind (enterprise -> personal)
    await user.selectOptions(
      screen.getByLabelText("备用来源"),
      SOURCE_BACKUP_SAME_MODEL.id,
    );
    await user.selectOptions(
      screen.getByLabelText("备用来源主体类型"),
      "personal",
    );
    expect(
      screen.getByText(/账号类型必须一致，禁止跨主体/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();

    // Fix kind, mismatch complianceDomain
    await user.selectOptions(
      screen.getByLabelText("备用来源主体类型"),
      "enterprise",
    );
    const backupDomainInput = screen.getByLabelText("备用来源合规域");
    await user.clear(backupDomainInput);
    await user.type(backupDomainInput, "other-domain");
    expect(
      screen.getByText(/主来源与备用来源的合规域必须一致/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();
    expect(update).not.toHaveBeenCalled();
  });

  it("enforces USD decimal/bound limits, 30-day future expiry, and resets consent on parameter change", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user, {
      primaryUsd: "0.01",
      backupUsd: "0.025",
      capUsd: "10",
      expiresInput: "2026-06-17T12:00",
      checkConsent: true,
    });

    const saveButton = screen.getByRole("button", {
      name: "保存并启用备用授权",
    });
    const consentCheckbox = screen.getByRole("checkbox", {
      name: /我已依据服务商合同核对/,
    });
    expect(consentCheckbox).toBeChecked();
    expect(saveButton).toBeEnabled();
    expect(
      screen.getByText(/备用来源单次高于主来源 \+\$0\.015/),
    ).toBeInTheDocument();

    // Editing cap invalidates consent automatically
    const capInput = screen.getByLabelText("授权总额上限（美元）");
    await user.clear(capInput);
    await user.type(capInput, "10000.000001");
    expect(consentCheckbox).not.toBeChecked();
    expect(screen.getByText(/不能超过 10000 美元/)).toBeInTheDocument();
    expect(saveButton).toBeDisabled();

    // 7 decimals rejected
    await user.clear(capInput);
    await user.type(capInput, "1.1234567");
    expect(screen.getByText(/最多支持 6 位小数/)).toBeInTheDocument();
    expect(saveButton).toBeDisabled();

    // Restore valid cap, test >30 days expiry rejected
    await user.clear(capInput);
    await user.type(capInput, "10");
    const expiryInput = screen.getByLabelText("授权有效期至");
    await user.clear(expiryInput);
    await user.type(expiryInput, "2026-07-10T12:01");
    expect(screen.getByText(/不能超过未来 30 天/)).toBeInTheDocument();
    expect(saveButton).toBeDisabled();

    // Past expiry rejected
    await user.clear(expiryInput);
    await user.type(expiryInput, "2026-06-10T11:59");
    expect(screen.getByText(/必须晚于当前时间/)).toBeInTheDocument();
    expect(saveButton).toBeDisabled();
    expect(update).not.toHaveBeenCalled();
  });

  it("submits exact BackupPolicy payload, trims billing fields, and performs mandatory readback before showing success", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({ version: "v10" });
    const expectedExpiresMs = new Date(2026, 5, 17, 12, 0, 0, 0).getTime();
    const savedPolicy: BackupPolicy = {
      primary: {
        id: SOURCE_PRIMARY.id,
        revision: SOURCE_PRIMARY.revision,
        billing: { ...SAMPLE_BILLING },
        fixedUsdMicros: 15_000,
      },
      backup: {
        id: SOURCE_BACKUP_SAME_MODEL.id,
        revision: SOURCE_BACKUP_SAME_MODEL.revision,
        billing: { ...SAMPLE_BILLING },
        fixedUsdMicros: 20_000,
      },
      capUsdMicros: 5_000_000,
      expiresAtMs: expectedExpiresMs,
      scope: "codex_plain_text",
      confirmed: true,
    };
    const afterSave = makeOverview({
      version: "v11",
      policy: savedPolicy,
      eligible: true,
      usedUsdMicros: 0,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(afterSave);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockResolvedValueOnce(afterSave);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user, {
      primaryOrg: "  org_acme_01  ",
      backupOrg: "org_acme_01 ",
      primaryEntity: " Acme Corp ",
      backupEntity: "Acme Corp",
      primaryRegion: " us-east",
      backupRegion: "us-east ",
      primaryDomain: "acme-prod-us ",
      backupDomain: " acme-prod-us",
      primaryUsd: "0.015",
      backupUsd: "0.02",
      capUsd: "5",
      expiresInput: "2026-06-17T12:00",
      checkConsent: true,
    });

    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(update).toHaveBeenCalledWith({
      expectedVersion: "v10",
      policy: savedPolicy,
    });
    expect(screen.getByText(/已启用备用 API Key 容灾授权/)).toBeInTheDocument();
    // Already authorized: setup form is locked until revoked
    expect(
      screen.queryByRole("button", { name: "保存并启用备用授权" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "撤销备用授权" })).toBeEnabled();
  });

  it("checks version via read without auto-rewriting when update fails, and never leaks raw error text", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({ version: "v1" });
    const concurrentPolicy = makePolicy();
    const changedOnServer = makeOverview({
      version: "v2",
      policy: concurrentPolicy,
      eligible: true,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(changedOnServer);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockRejectedValueOnce(new Error("sk-live-secret-999: IPC timeout"));

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user);
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    // Must never auto-retry update
    expect(update).toHaveBeenCalledTimes(1);
    // Must never leak raw error message
    expect(screen.queryByText(/sk-live-secret-999/)).not.toBeInTheDocument();
    expect(screen.queryByText(/IPC timeout/)).not.toBeInTheDocument();
    // Explains version changed without rewriting and displays latest server state
    expect(screen.getByText(/配置版本已更新/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "撤销备用授权" })).toBeEnabled();
  });

  it("locks writes when post-update readback fails until user explicitly checks current state", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({
      version: "v5",
      policy: makePolicy(),
      eligible: true,
    });
    const postRevoke = makeOverview({
      version: "v6",
      policy: null,
      eligible: false,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockRejectedValueOnce(new Error("raw-db-locked"))
      .mockResolvedValueOnce(postRevoke);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockResolvedValueOnce(postRevoke);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "撤销备用授权" }),
      ).toBeEnabled();
    });

    await user.click(screen.getByRole("button", { name: "撤销备用授权" }));

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByText(/raw-db-locked/)).not.toBeInTheDocument();
    expect(screen.getByText(/状态待核查/)).toBeInTheDocument();
    // Revoke button must stay disabled while unverified (forbid blind overwrite)
    expect(screen.getByRole("button", { name: "撤销备用授权" })).toBeDisabled();

    // Clicking "检查当前状态" reads verified state and unlocks UI
    await user.click(screen.getByRole("button", { name: "检查当前状态" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(screen.getByText("未启用")).toBeInTheDocument();
  });

  it("prevents concurrent duplicate update requests while an operation is in flight", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({
      version: "v3",
      policy: makePolicy(),
      eligible: true,
    });
    const afterRevoke = makeOverview({ version: "v4", policy: null });
    const deferredUpdate = createDeferred<BackupOverview>();

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(afterRevoke);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockReturnValueOnce(deferredUpdate.promise);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "撤销备用授权" }),
      ).toBeEnabled();
    });

    const revokeButton = screen.getByRole("button", { name: "撤销备用授权" });
    await user.click(revokeButton);
    await user.click(revokeButton);

    expect(update).toHaveBeenCalledTimes(1);
    expect(revokeButton).toBeDisabled();

    deferredUpdate.resolve(afterRevoke);
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(screen.getByText(/已撤销备用 API Key 容灾授权/)).toBeInTheDocument();
  });

  it("allows independent revocation even when sources no longer exist, uses new post-revoke version, and retains redacted attempts", async () => {
    const user = userEvent.setup();
    const retainedAttempts: BackupAttempt[] = [
      makeAttempt({
        id: "a1",
        version: "v7",
        primaryId: "deleted-primary-id",
        backupId: "deleted-backup-id",
        reservedUsdMicros: 20_000,
        outcome: "received",
      }),
      makeAttempt({
        id: "a2",
        version: "v7",
        primaryId: "deleted-primary-id",
        backupId: "deleted-backup-id",
        reservedUsdMicros: 20_000,
        outcome: "not_sent",
      }),
      makeAttempt({
        id: "a3",
        version: "v7",
        primaryId: "deleted-primary-id",
        backupId: "deleted-backup-id",
        reservedUsdMicros: 20_000,
        outcome: "rejected",
      }),
      makeAttempt({
        id: "a4",
        version: "v7",
        primaryId: "deleted-primary-id",
        backupId: "deleted-backup-id",
        reservedUsdMicros: 20_000,
        outcome: "unknown",
      }),
    ];

    const orphanedOverview = makeOverview({
      version: "v7",
      policy: makePolicy(),
      usedUsdMicros: 80_000,
      sources: [],
      activeId: null,
      eligible: false,
      attempts: retainedAttempts,
    });
    const postRevokeOverview = makeOverview({
      version: "v8",
      policy: null,
      usedUsdMicros: 0,
      sources: [SOURCE_PRIMARY, SOURCE_BACKUP_SAME_MODEL],
      activeId: SOURCE_PRIMARY.id,
      eligible: false,
      attempts: retainedAttempts,
    });
    const reauthorizedPolicy = makePolicy();
    const reauthorizedOverview = makeOverview({
      version: "v9",
      policy: reauthorizedPolicy,
      eligible: true,
      attempts: retainedAttempts,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(orphanedOverview)
      .mockResolvedValueOnce(postRevokeOverview)
      .mockResolvedValueOnce(reauthorizedOverview);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockResolvedValueOnce(postRevokeOverview)
      .mockResolvedValueOnce(reauthorizedOverview);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(screen.getByText(/已授权 · 当前未生效/)).toBeInTheDocument();
    });

    // All 4 retained attempt outcomes are rendered cleanly even with missing sources
    const attemptsRegion = screen.getByRole("region", {
      name: "近期脱敏切换记录",
    });
    expect(within(attemptsRegion).getByText("已收到响应")).toBeInTheDocument();
    expect(
      within(attemptsRegion).getByText("未发送（已中止）"),
    ).toBeInTheDocument();
    expect(within(attemptsRegion).getByText("已拒绝切换")).toBeInTheDocument();
    expect(
      within(attemptsRegion).getByText("结果未知（已停止）"),
    ).toBeInTheDocument();
    expect(within(attemptsRegion).getAllByText(/授权版本 v7/)).toHaveLength(4);

    // Revocation works even when sources is empty and activeId is null
    const revokeButton = screen.getByRole("button", { name: "撤销备用授权" });
    expect(revokeButton).toBeEnabled();
    await user.click(revokeButton);

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenNthCalledWith(1, {
      expectedVersion: "v7",
      policy: null,
    });

    // Retained attempts stay visible after revocation
    expect(
      within(
        screen.getByRole("region", { name: "近期脱敏切换记录" }),
      ).getAllByText(/授权版本 v7/),
    ).toHaveLength(4);

    // Setting up a new authorization uses the new post-revoke version "v8"
    await fillValidForm(user);
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    expect(update).toHaveBeenNthCalledWith(2, {
      expectedVersion: "v8",
      policy: reauthorizedPolicy,
    });
  });

  it("supports keyboard-only expand and toggle interaction", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);

    await user.tab();
    const toggle = screen.getByRole("button", { name: /备用 API Key 容灾/ });
    expect(toggle).toHaveFocus();

    await user.keyboard("{Enter}");
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(1);
    });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
  });

  it("fails closed on malformed overview returned by port.read", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue({ invalid: true } as unknown as BackupOverview);
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(
        screen.getByText(/读取到的备用容灾状态格式异常/),
      ).toBeInTheDocument();
    });
    expect(
      screen.queryByRole("button", { name: "保存并启用备用授权" }),
    ).not.toBeInTheDocument();
    expect(update).not.toHaveBeenCalled();
  });

  it("handles initial read failure with static safe copy and recovers via retry", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockRejectedValueOnce(new Error("internal-secret-stack-trace"))
      .mockResolvedValueOnce(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(screen.getByText(/暂时无法读取备用容灾状态/)).toBeInTheDocument();
    });
    expect(
      screen.queryByText(/internal-secret-stack-trace/),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("blocks setup when activeId is not present in verified sources", async () => {
    const user = userEvent.setup();
    const read = vi.fn<ByokBackupPort["read"]>().mockResolvedValue(
      makeOverview({
        activeId: "unverified-external-source",
        sources: [SOURCE_PRIMARY, SOURCE_BACKUP_SAME_MODEL],
      }),
    );
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);

    await waitFor(() => {
      expect(
        screen.getByText(/当前接管的来源不在已核实的原生自备 API 列表中/),
      ).toBeInTheDocument();
    });
    expect(
      screen.queryByRole("button", { name: "保存并启用备用授权" }),
    ).not.toBeInTheDocument();
    expect(update).not.toHaveBeenCalled();
  });

  it("rejects control characters and over-80-char billing inputs in UI", async () => {
    const user = userEvent.setup();
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user);
    const orgInput = screen.getByLabelText("主来源组织标识");
    fireEvent.change(orgInput, { target: { value: "org\u0007bad" } });
    expect(
      screen.getByText(/主来源组织标识不能包含控制字符/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();

    fireEvent.change(orgInput, { target: { value: "a".repeat(81) } });
    expect(
      screen.getByText(/主来源组织标识不能超过 80 个字符/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();
    expect(update).not.toHaveBeenCalled();
  });

  it("re-validates expiry against live Date.now on submit and blocks expired draft", async () => {
    const user = userEvent.setup();
    let now = FIXED_NOW_MS;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValue(makeOverview());
    const update = vi.fn<ByokBackupPort["update"]>();

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user, {
      expiresInput: "2026-06-10T12:05",
      checkConsent: true,
    });
    const saveButton = screen.getByRole("button", {
      name: "保存并启用备用授权",
    });
    expect(saveButton).toBeEnabled();

    // Advance clock past the chosen expiry before clicking Save
    now = new Date(2026, 5, 10, 12, 10, 0, 0).getTime();
    await user.click(saveButton);

    expect(update).not.toHaveBeenCalled();
    expect(screen.getByText(/授权有效期必须晚于当前时间/)).toBeInTheDocument();
  });

  it("supports initial null version save and quick 30-day preset button", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({ version: null });
    const expectedPresetMs = new Date(
      Math.floor((FIXED_NOW_MS + 30 * DAY_MS - 10 * 60 * 1000) / 60_000) *
        60_000,
    ).getTime();
    const expectedPolicy = makePolicy({ expiresAtMs: expectedPresetMs });
    const afterSave = makeOverview({
      version: "v1",
      policy: expectedPolicy,
      eligible: true,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(afterSave);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockResolvedValueOnce(afterSave);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user, {
      expiresInput: "2026-06-11T12:00",
      checkConsent: false,
    });
    await user.click(screen.getByRole("button", { name: "30 天内" }));
    await user.click(
      screen.getByRole("checkbox", { name: /我已依据服务商合同核对/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenCalledWith({
      expectedVersion: null,
      policy: expectedPolicy,
    });
    expect(screen.getByText(/已启用备用 API Key 容灾授权/)).toBeInTheDocument();
  });

  it("warns without claiming success when post-save readback disagrees with submitted policy", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({ version: "v1" });
    const optimistic = makeOverview({
      version: "v2",
      policy: makePolicy(),
      eligible: true,
    });
    const staleReadback = makeOverview({
      version: "v1",
      policy: null,
      eligible: false,
    });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(staleReadback);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockResolvedValueOnce(optimistic);

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user);
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByText(/已启用备用 API Key 容灾授权/),
    ).not.toBeInTheDocument();
    expect(
      screen.getByText(/提交后重新检查发现当前生效配置与本次填写不一致/),
    ).toBeInTheDocument();
  });

  it("reports unchanged state without retrying when update fails and read returns same version, and locks when both fail", async () => {
    const user = userEvent.setup();
    const initial = makeOverview({ version: "v4" });

    const read = vi
      .fn<ByokBackupPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(initial)
      .mockRejectedValueOnce(new Error("raw-storage-fault"))
      .mockResolvedValueOnce(initial);
    const update = vi
      .fn<ByokBackupPort["update"]>()
      .mockRejectedValueOnce(new Error("raw-reject-1"))
      .mockRejectedValueOnce(new Error("raw-reject-2"));

    render(<ByokBackupPanel port={{ read, update }} />);
    await expandPanel(user);
    await waitFor(() => {
      expect(screen.getByLabelText("主来源组织标识")).toBeInTheDocument();
    });

    await fillValidForm(user);
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/raw-reject-1/)).not.toBeInTheDocument();
    expect(
      screen.getByText(/本次操作未生效，当前版本与配置未变化/),
    ).toBeInTheDocument();
    // Consent resets after failed attempt so user must explicitly re-confirm
    const consent = screen.getByRole("checkbox", {
      name: /我已依据服务商合同核对/,
    });
    expect(consent).not.toBeChecked();

    // Re-confirm and trigger second failure where follow-up read ALSO fails
    await user.click(consent);
    await user.click(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    expect(update).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(/raw-storage-fault/)).not.toBeInTheDocument();
    expect(screen.getByText(/状态待核查/)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存并启用备用授权" }),
    ).toBeDisabled();

    // Recover via explicit state check
    await user.click(screen.getByRole("button", { name: "检查当前状态" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(4);
    });
    expect(screen.getByText("未启用")).toBeInTheDocument();
  });
});
