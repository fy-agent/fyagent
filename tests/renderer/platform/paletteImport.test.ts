import { afterEach, describe, expect, it, vi } from "vitest";

import {
  PALETTE_IMPORT_MODELS,
  PALETTE_IMPORT_TTL_MS,
  PaletteImportPortError,
  isPaletteImportPreviewCurrent,
} from "@/shared/features/palette-import";
import { createBrowserPaletteImportPort } from "@/shared/platform/browser/paletteImport";
import { createPaletteImportPort } from "@/shared/platform/tauri/feature-ports/paletteImport";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const TICKET_A = "aaaaaaaa-1111-4111-8111-111111111111";
const TICKET_B = "bbbbbbbb-2222-4222-8222-222222222222";
const ORDER_A = "cccccccc-3333-4333-8333-333333333333";
const ORDER_B = "dddddddd-4444-4444-8444-444444444444";

function validPreview(overrides: Record<string, unknown> = {}) {
  return {
    ticket: TICKET_A,
    orderId: ORDER_A,
    expiresAt: Date.now() + 30_000,
    disposition: "create",
    model: "gpt-5.4",
    ...overrides,
  };
}

afterEach(() => {
  vi.useRealTimers();
  vi.resetAllMocks();
});

describe("Tauri paletteImport port protocol and strict zod boundaries", () => {
  it("invokes all four commands with exact minimal payloads and no project parameter", async () => {
    const port = createPaletteImportPort();
    expect(port.isSupported).toBe(true);

    const preview = validPreview({
      disposition: "reuse",
      model: "gpt-5.3-codex",
    });
    invoke
      .mockResolvedValueOnce(TICKET_A)
      .mockResolvedValueOnce(preview)
      .mockResolvedValueOnce({ orderId: ORDER_A, status: "saved" })
      .mockResolvedValueOnce(null);

    await expect(port.begin()).resolves.toBe(TICKET_A);
    await expect(port.preview(TICKET_A)).resolves.toEqual(preview);
    await expect(
      port.apply({ ticket: TICKET_A, orderId: ORDER_A }),
    ).resolves.toEqual({ orderId: ORDER_A, status: "saved" });
    await expect(port.cancel(TICKET_A)).resolves.toBeNull();

    expect(invoke.mock.calls).toEqual([
      ["begin_palette_import"],
      ["preview_palette_import", { ticket: TICKET_A }],
      ["apply_palette_import", { ticket: TICKET_A, orderId: ORDER_A }],
      ["cancel_palette_import", { ticket: TICKET_A }],
    ]);
  });

  it("accepts every closed model, disposition, and apply status", async () => {
    const port = createPaletteImportPort();

    for (const model of PALETTE_IMPORT_MODELS) {
      const payload = validPreview({ model });
      invoke.mockResolvedValueOnce(payload);
      await expect(port.preview(TICKET_A)).resolves.toEqual(payload);
    }

    for (const disposition of ["create", "reuse", "unchanged"] as const) {
      const payload = validPreview({ disposition });
      invoke.mockResolvedValueOnce(payload);
      await expect(port.preview(TICKET_A)).resolves.toEqual(payload);
    }

    for (const status of ["saved", "rejected", "review"] as const) {
      const payload = { orderId: ORDER_A, status };
      invoke.mockResolvedValueOnce(payload);
      await expect(
        port.apply({ ticket: TICKET_A, orderId: ORDER_A }),
      ).resolves.toEqual(payload);
    }
  });

  it("blocks invalid inputs before calling invoke", async () => {
    const port = createPaletteImportPort();

    for (const badTicket of [
      "",
      "not-a-uuid",
      "00000000-0000-0000-0000-000000000000",
      TICKET_A.toUpperCase(),
      `${TICKET_A} `,
    ]) {
      await expect(port.preview(badTicket)).rejects.toMatchObject({
        code: "invalid_input",
      });
      await expect(port.cancel(badTicket)).rejects.toMatchObject({
        code: "invalid_input",
      });
      await expect(
        port.apply({ ticket: badTicket, orderId: ORDER_A }),
      ).rejects.toMatchObject({ code: "invalid_input" });
    }

    await expect(
      port.apply({
        ticket: TICKET_A,
        orderId: "00000000-0000-0000-0000-000000000000",
      }),
    ).rejects.toMatchObject({ code: "invalid_input" });

    await expect(
      port.apply({
        ticket: TICKET_A,
        orderId: ORDER_A,
        projectId: "proj-1",
      } as unknown as { ticket: string; orderId: string }),
    ).rejects.toMatchObject({ code: "invalid_input" });

    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects malformed, mismatched, extra-key, unknown-enum, or expired responses", async () => {
    const port = createPaletteImportPort();

    for (const badBegin of [
      null,
      123,
      "",
      "invalid",
      "00000000-0000-0000-0000-000000000000",
      TICKET_A.toUpperCase(),
      { ticket: TICKET_A },
    ]) {
      invoke.mockResolvedValueOnce(badBegin);
      await expect(port.begin()).rejects.toMatchObject({
        code: "invalid_result",
      });
    }

    for (const badPreview of [
      null,
      validPreview({ ticket: TICKET_B }),
      validPreview({ orderId: "00000000-0000-0000-0000-000000000000" }),
      validPreview({ disposition: "overwrite" }),
      validPreview({ model: "gpt-4" }),
      validPreview({ model: "gpt-5.6" }),
      validPreview({ model: "claude-sonnet-4" }),
      validPreview({ expiresAt: 0 }),
      validPreview({ expiresAt: -10 }),
      validPreview({ expiresAt: Date.now() + 1000.5 }),
      validPreview({ apiKey: "sk-proj-leaked" }),
      validPreview({ baseUrl: "https://evil.example/v1" }),
      validPreview({ extra: true }),
    ]) {
      invoke.mockResolvedValueOnce(badPreview);
      await expect(port.preview(TICKET_A)).rejects.toMatchObject({
        code: "invalid_result",
      });
    }

    // Keep the one-millisecond boundary stable across asynchronous IPC.
    vi.useFakeTimers({ toFake: ["Date"] });
    for (const expiredPreview of [
      validPreview({ expiresAt: Date.now() - 1 }),
      validPreview({ expiresAt: Date.now() + PALETTE_IMPORT_TTL_MS + 1 }),
    ]) {
      invoke.mockResolvedValueOnce(expiredPreview);
      await expect(port.preview(TICKET_A)).rejects.toMatchObject({
        code: "expired",
      });
    }

    invoke.mockResolvedValueOnce({ ok: true });
    await expect(port.cancel(TICKET_A)).rejects.toMatchObject({
      code: "invalid_result",
    });

    for (const badApply of [
      null,
      { orderId: ORDER_B, status: "saved" },
      { orderId: ORDER_A, status: "unknown" },
      { orderId: ORDER_A, status: "saved", apiKey: "sk-proj-leaked" },
      { orderId: ORDER_A, status: "saved", detail: "raw backend string" },
    ]) {
      invoke.mockResolvedValueOnce(badApply);
      await expect(
        port.apply({ ticket: TICKET_A, orderId: ORDER_A }),
      ).rejects.toMatchObject({ code: "invalid_result" });
    }
  });

  it("never retains native error messages or causes and maps apply IPC errors to disconnected", async () => {
    const port = createPaletteImportPort();
    const secretErr = new Error("native failure sk-proj-topsecret-1234567890");

    invoke.mockRejectedValueOnce(secretErr);
    let caught: unknown;
    try {
      await port.begin();
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(PaletteImportPortError);
    expect((caught as PaletteImportPortError).code).toBe("rejected");
    expect((caught as Error).message).not.toContain("topsecret");
    expect((caught as Error & { cause?: unknown }).cause).toBeUndefined();

    invoke.mockRejectedValueOnce("raw backend reason sk-proj-leaked-999");
    try {
      await port.preview(TICKET_A);
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(PaletteImportPortError);
    expect((caught as PaletteImportPortError).code).toBe("rejected");
    expect((caught as Error).message).not.toContain("leaked");
    expect((caught as Error & { cause?: unknown }).cause).toBeUndefined();

    invoke.mockRejectedValueOnce(new Error("ipc channel closed unexpectedly"));
    try {
      await port.apply({ ticket: TICKET_A, orderId: ORDER_A });
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(PaletteImportPortError);
    expect((caught as PaletteImportPortError).code).toBe("disconnected");
    expect((caught as Error).message).not.toContain("ipc channel");
    expect((caught as Error & { cause?: unknown }).cause).toBeUndefined();

    invoke.mockRejectedValueOnce(new Error("cancel backend raw detail"));
    try {
      await port.cancel(TICKET_A);
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(PaletteImportPortError);
    expect((caught as PaletteImportPortError).code).toBe("unavailable");
    expect((caught as Error).message).not.toContain("cancel backend");
    expect((caught as Error & { cause?: unknown }).cause).toBeUndefined();
  });

  it("enforces the 60s short-lived preview window helper", () => {
    const now = 1_700_000_000_000;
    const base = {
      ticket: TICKET_A,
      orderId: ORDER_A,
      disposition: "create" as const,
      model: "gpt-5" as const,
    };
    expect(
      isPaletteImportPreviewCurrent({ ...base, expiresAt: now + 1 }, now),
    ).toBe(true);
    expect(
      isPaletteImportPreviewCurrent(
        { ...base, expiresAt: now + PALETTE_IMPORT_TTL_MS },
        now,
      ),
    ).toBe(true);
    expect(
      isPaletteImportPreviewCurrent({ ...base, expiresAt: now }, now),
    ).toBe(false);
    expect(
      isPaletteImportPreviewCurrent(
        { ...base, expiresAt: now + PALETTE_IMPORT_TTL_MS + 1 },
        now,
      ),
    ).toBe(false);
  });

  it("marks browser paletteImport port as unsupported and rejects without invoking Tauri", async () => {
    const browserPort = createBrowserPaletteImportPort();
    expect(browserPort.isSupported).toBe(false);

    await expect(browserPort.begin()).rejects.toMatchObject({
      code: "unavailable",
    });
    await expect(browserPort.preview(TICKET_A)).rejects.toMatchObject({
      code: "unavailable",
    });
    await expect(browserPort.cancel(TICKET_A)).rejects.toMatchObject({
      code: "unavailable",
    });
    await expect(
      browserPort.apply({ ticket: TICKET_A, orderId: ORDER_A }),
    ).rejects.toMatchObject({ code: "unavailable" });
    expect(invoke).not.toHaveBeenCalled();
  });
});
