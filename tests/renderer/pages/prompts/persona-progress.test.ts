import { describe, it, expect } from "vitest";
import {
  recordedFrames,
  writeBranches,
  type WriteRun,
} from "@/pages/prompts/persona-progress";
import type {
  PersonaFileResult,
  PersonaReport,
} from "@/shared/features/persona";

const file = (path: string, documentIds: string[]): PersonaFileResult => ({
  path,
  targets: [path === "a" ? "codex" : "omp"],
  instance: "local",
  status: "ready",
  before: "",
  after: "text",
  documentIds,
  missing: [],
  installPrompt: null,
});
const preview: PersonaReport = {
  scope: "personal",
  revision: "v1",
  token: "token",
  receipt: null,
  files: [file("a", ["1", "2"]), file("b", ["2"])],
};
const titles = new Map([
  ["1", "第一条"],
  ["2", "第二条"],
]);
const run: WriteRun = {
  preview,
  phase: "running",
  started: 0,
  events: [
    { fileIndex: 0, stage: "reading", atMs: 2 },
    { fileIndex: 0, stage: "verified", atMs: 5 },
    { fileIndex: 1, stage: "writing", atMs: 8 },
  ],
};
describe("document-level persona progress", () => {
  it("waits for an unchanged preview target and counts a mixed result per file in replay", () => {
    const pending: WriteRun = {
      ...run,
      preview: {
        ...preview,
        files: [
          file("a", ["2"]),
          { ...file("b", ["2"]), status: "unchanged", before: "text" },
        ],
      },
      events: run.events.slice(0, 2),
    };
    const [row] = writeBranches(pending, titles, 6);
    expect(row.status).toBe("running");
    expect(row.steps.at(-1)?.status).toBe("pending");
    expect(row.verifiedPaths).toEqual(["a"]);

    const frames = recordedFrames(
      {
        ...pending,
        events: [...pending.events, { fileIndex: 1, stage: "failed", atMs: 7 }],
        phase: "finished",
        result: {
          ...pending.preview,
          token: null,
          receipt: "batch",
          files: [
            { ...pending.preview.files[0], status: "written" },
            {
              ...pending.preview.files[1],
              status: "conflict",
              before: "external",
            },
          ],
        },
      },
      titles,
    );
    expect(
      frames.map(({ branches: [b] }) => [b.status, b.verifiedPaths]),
    ).toEqual([
      ["running", []],
      ["running", ["a"]],
      ["failed", ["a"]],
      ["failed", ["a"]],
    ]);
  });

  it("shares a file across documents and waits for every target before completion", () => {
    const rows = writeBranches(run, titles, 12);
    expect(rows.map((r) => [r.title, r.status, r.elapsedMs])).toEqual([
      ["第一条", "verified", 3],
      ["第二条", "running", 10],
    ]);
    const frames = recordedFrames(
      {
        ...run,
        phase: "finished",
        result: {
          ...preview,
          files: preview.files.map((row) => ({ ...row, status: "written" })),
        },
      },
      titles,
    );
    expect(frames.map((f) => f.branches[1].status)).toEqual([
      "running",
      "running",
      "running",
      "verified",
    ]);
  });
  it("replaces green with the authoritative recovery result and treats a lost result as uncertain", () => {
    const ended: WriteRun = { ...run, phase: "finished" };
    expect(writeBranches(ended, titles, 12).map((r) => r.status)).toEqual([
      "uncertain",
      "uncertain",
    ]);
    ended.result = {
      ...preview,
      files: [
        { ...preview.files[0], status: "restored" },
        { ...preview.files[1], status: "unverified" },
      ],
    };
    expect(writeBranches(ended, titles, 12).map((r) => r.status)).toEqual([
      "restored",
      "uncertain",
    ]);
  });
});
