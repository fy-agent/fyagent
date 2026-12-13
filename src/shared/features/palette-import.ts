import * as z from "zod/mini";

export const PALETTE_IMPORT_TTL_MS = 60_000 as const;

export const PALETTE_IMPORT_RECEIPT_LIMIT = 10 as const;

const MAX_PALETTE_IMPORT_UNIX_SECONDS = 253_402_300_799; // 9999-12-31T23:59:59Z

export const PALETTE_IMPORT_CANONICAL_HOST = "api.openai.com/v1" as const;

export const PALETTE_IMPORT_DISPOSITIONS = [
  "create",
  "reuse",
  "unchanged",
] as const;
export type PaletteImportDisposition =
  (typeof PALETTE_IMPORT_DISPOSITIONS)[number];

export const PALETTE_IMPORT_MODELS = [
  "gpt-5",
  "gpt-5-mini",
  "gpt-5.1",
  "gpt-5.2",
  "gpt-5.3-codex",
  "gpt-5.4",
  "gpt-5.5",
  "gpt-4.1",
  "gpt-4o",
] as const;
export type PaletteImportModel = (typeof PALETTE_IMPORT_MODELS)[number];

export const PALETTE_IMPORT_APPLY_STATUSES = [
  "saved",
  "rejected",
  "review",
] as const;
export type PaletteImportApplyStatus =
  (typeof PALETTE_IMPORT_APPLY_STATUSES)[number];

export const PALETTE_IMPORT_ERROR_CODES = [
  "unavailable",
  "invalid_input",
  "rejected",
  "expired",
  "invalid_result",
  "disconnected",
] as const;
export type PaletteImportErrorCode =
  (typeof PALETTE_IMPORT_ERROR_CODES)[number];

const NIL_UUID = "00000000-0000-0000-0000-000000000000";
const LOWERCASE_UUID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export const paletteImportUuidSchema = z.string().check(
  z.regex(LOWERCASE_UUID_RE),
  z.refine((value) => value !== NIL_UUID),
);

export const paletteImportTicketRequestSchema = z.strictObject({
  ticket: paletteImportUuidSchema,
});

export const paletteImportPreviewSchema = z.strictObject({
  ticket: paletteImportUuidSchema,
  orderId: paletteImportUuidSchema,
  expiresAt: z.int().check(z.positive()),
  disposition: z.enum(PALETTE_IMPORT_DISPOSITIONS),
  model: z.enum(PALETTE_IMPORT_MODELS),
});

export const paletteImportCancelResultSchema = z.null();

export const paletteImportApplyRequestSchema = z.strictObject({
  ticket: paletteImportUuidSchema,
  orderId: paletteImportUuidSchema,
});

export const paletteImportApplyResultSchema = z.strictObject({
  orderId: paletteImportUuidSchema,
  status: z.enum(PALETTE_IMPORT_APPLY_STATUSES),
});

export const paletteImportReceiptSchema = z.strictObject({
  orderId: paletteImportUuidSchema,
  createdAt: z.int().check(
    z.positive(),
    z.refine((value) => value <= MAX_PALETTE_IMPORT_UNIX_SECONDS),
  ),
  status: z.enum(PALETTE_IMPORT_APPLY_STATUSES),
});

export type PaletteImportTicketRequest = z.infer<
  typeof paletteImportTicketRequestSchema
>;
export type PaletteImportPreview = z.infer<typeof paletteImportPreviewSchema>;
export type PaletteImportApplyRequest = z.infer<
  typeof paletteImportApplyRequestSchema
>;
export type PaletteImportApplyResult = z.infer<
  typeof paletteImportApplyResultSchema
>;
export type PaletteImportReceipt = z.infer<typeof paletteImportReceiptSchema>;

export interface PaletteImportPort {
  readonly isSupported: boolean;
  begin(): Promise<string>;
  preview(ticket: string): Promise<PaletteImportPreview>;
  cancel(ticket: string): Promise<null>;
  apply(request: PaletteImportApplyRequest): Promise<PaletteImportApplyResult>;
  getReceipts(): Promise<PaletteImportReceipt[]>;
}

export class PaletteImportPortError extends Error {
  readonly code: PaletteImportErrorCode;

  constructor(code: PaletteImportErrorCode) {
    // Never retain native exception messages or causes.
    super(code);
    this.name = "PaletteImportPortError";
    this.code = code;
  }
}

export function isPlainPaletteImportRecord(
  value: unknown,
): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

export function isPaletteImportPreviewCurrent(
  preview: Pick<PaletteImportPreview, "expiresAt">,
  nowMs = Date.now(),
): boolean {
  const remaining = preview.expiresAt - nowMs;
  return remaining > 0 && remaining <= PALETTE_IMPORT_TTL_MS;
}

export function parsePaletteImportTicket(value: unknown): string | null {
  const parsed = paletteImportUuidSchema.safeParse(value);
  return parsed.success ? parsed.data : null;
}

export type PaletteImportPreviewParseOutcome =
  | { readonly ok: true; readonly value: PaletteImportPreview }
  | { readonly ok: false; readonly error: "invalid_result" | "expired" };

export function parsePaletteImportPreview(
  value: unknown,
  expectedTicket: string,
  nowMs = Date.now(),
): PaletteImportPreviewParseOutcome {
  if (!isPlainPaletteImportRecord(value)) {
    return { ok: false, error: "invalid_result" };
  }
  const parsed = paletteImportPreviewSchema.safeParse(value);
  if (!parsed.success || parsed.data.ticket !== expectedTicket) {
    return { ok: false, error: "invalid_result" };
  }
  if (!isPaletteImportPreviewCurrent(parsed.data, nowMs)) {
    return { ok: false, error: "expired" };
  }
  return { ok: true, value: parsed.data };
}

export function parsePaletteImportApplyResult(
  value: unknown,
  expectedOrderId: string,
): PaletteImportApplyResult | null {
  if (!isPlainPaletteImportRecord(value)) {
    return null;
  }
  const parsed = paletteImportApplyResultSchema.safeParse(value);
  if (!parsed.success || parsed.data.orderId !== expectedOrderId) {
    return null;
  }
  return parsed.data;
}

export function parsePaletteImportReceipts(
  value: unknown,
): PaletteImportReceipt[] | null {
  if (!Array.isArray(value) || value.length > PALETTE_IMPORT_RECEIPT_LIMIT) {
    return null;
  }
  const receipts: PaletteImportReceipt[] = [];
  const seenOrderIds = new Set<string>();
  for (let i = 0; i < value.length; i += 1) {
    if (!(i in value)) {
      return null;
    }
    const item: unknown = value[i];
    if (!isPlainPaletteImportRecord(item)) {
      return null;
    }
    const parsed = paletteImportReceiptSchema.safeParse(item);
    if (!parsed.success || seenOrderIds.has(parsed.data.orderId)) {
      return null;
    }
    seenOrderIds.add(parsed.data.orderId);
    receipts.push(parsed.data);
  }
  return receipts;
}

export function classifyPaletteImportError(
  error: unknown,
  fallback: PaletteImportErrorCode,
): PaletteImportErrorCode {
  if (error instanceof PaletteImportPortError) {
    return error.code;
  }
  return fallback;
}
