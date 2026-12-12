import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

const repositoryRoot = path.resolve(process.cwd());

interface HookValidationInput {
  codexHooksRaw: string;
  cursorHooksRaw: string;
  fileExists: (relPath: string) => boolean;
  readHookScript: (relPath: string) => string;
}

const EXPECTED_CODEX_MATRIX: Record<
  string,
  { matcher?: string; command: string; timeout: number; scriptPath: string }
> = {
  UserPromptSubmit: {
    command: "python -X utf8 .codex/hooks/inject-workflow-state.py",
    timeout: 15,
    scriptPath: ".codex/hooks/inject-workflow-state.py",
  },
  SubagentStart: {
    matcher: "^(?:trellis-implement|trellis-check|trellis-research)$",
    command: "python -X utf8 .codex/hooks/inject-subagent-context.py",
    timeout: 15,
    scriptPath: ".codex/hooks/inject-subagent-context.py",
  },
};

const EXPECTED_CURSOR_MATRIX: Record<
  string,
  { matcher?: string; command: string; timeout: number; scriptPath: string }
> = {
  preToolUse: {
    matcher: "Task|Subagent",
    command: "python .cursor/hooks/inject-subagent-context.py",
    timeout: 30,
    scriptPath: ".cursor/hooks/inject-subagent-context.py",
  },
  sessionStart: {
    command: "python .cursor/hooks/session-start.py",
    timeout: 30,
    scriptPath: ".cursor/hooks/session-start.py",
  },
  beforeShellExecution: {
    command: "python .cursor/hooks/inject-shell-session-context.py",
    timeout: 5,
    scriptPath: ".cursor/hooks/inject-shell-session-context.py",
  },
};

function isOpenWildcardMatcher(matcher: string | undefined): boolean {
  if (!matcher) return false;
  const trimmed = matcher.trim();
  return (
    trimmed === ".*" ||
    trimmed === ".+" ||
    trimmed === "*" ||
    trimmed === "^.*$" ||
    trimmed === "^.+$"
  );
}

function validateHookRegistrations(input: HookValidationInput): {
  scriptPaths: string[];
  violations: string[];
} {
  const violations: string[] = [];
  const scriptPaths = new Set<string>();

  const codex = JSON.parse(input.codexHooksRaw) as {
    hooks?: Record<
      string,
      Array<{
        matcher?: string;
        hooks?: Array<{ type?: string; command?: string; timeout?: number }>;
      }>
    >;
  };

  const codexEvents = Object.keys(codex.hooks ?? {}).sort();
  const expectedCodexEvents = Object.keys(EXPECTED_CODEX_MATRIX).sort();
  if (JSON.stringify(codexEvents) !== JSON.stringify(expectedCodexEvents)) {
    violations.push(
      `.codex/hooks.json events mismatch: expected [${expectedCodexEvents.join(", ")}], found [${codexEvents.join(", ")}]`,
    );
  }

  for (const [eventName, expected] of Object.entries(EXPECTED_CODEX_MATRIX)) {
    const entries = codex.hooks?.[eventName];
    if (!entries || entries.length !== 1) {
      violations.push(
        `.codex/hooks.json event "${eventName}" must have exactly 1 registration entry`,
      );
      continue;
    }
    const entry = entries[0];
    if (
      isOpenWildcardMatcher(entry.matcher) ||
      entry.matcher !== expected.matcher
    ) {
      violations.push(
        `.codex/hooks.json ${eventName} matcher must equal ${JSON.stringify(expected.matcher)} (found ${JSON.stringify(entry.matcher)})`,
      );
    }
    const innerHooks = entry.hooks ?? [];
    if (innerHooks.length !== 1) {
      violations.push(
        `.codex/hooks.json ${eventName} must contain exactly 1 hook command`,
      );
      continue;
    }
    const hook = innerHooks[0];
    if (hook.type !== "command") {
      violations.push(
        `.codex/hooks.json ${eventName} hook type must be "command" (found ${JSON.stringify(hook.type)})`,
      );
    }
    if (hook.command !== expected.command) {
      violations.push(
        `.codex/hooks.json ${eventName} command must equal "${expected.command}" (found ${JSON.stringify(hook.command)})`,
      );
    }
    if (hook.timeout !== expected.timeout) {
      violations.push(
        `.codex/hooks.json ${eventName} timeout must equal ${expected.timeout}s (found ${JSON.stringify(hook.timeout)})`,
      );
    }
    scriptPaths.add(expected.scriptPath);
  }

  const cursor = JSON.parse(input.cursorHooksRaw) as {
    version?: number;
    hooks?: Record<
      string,
      Array<{ command?: string; matcher?: string; timeout?: number }>
    >;
  };

  if (cursor.version !== 1) {
    violations.push(".cursor/hooks.json must declare version 1");
  }
  const cursorEvents = Object.keys(cursor.hooks ?? {}).sort();
  const expectedCursorEvents = Object.keys(EXPECTED_CURSOR_MATRIX).sort();
  if (JSON.stringify(cursorEvents) !== JSON.stringify(expectedCursorEvents)) {
    violations.push(
      `.cursor/hooks.json events mismatch: expected [${expectedCursorEvents.join(", ")}], found [${cursorEvents.join(", ")}]`,
    );
  }

  for (const [eventName, expected] of Object.entries(EXPECTED_CURSOR_MATRIX)) {
    const entries = cursor.hooks?.[eventName];
    if (!entries || entries.length !== 1) {
      violations.push(
        `.cursor/hooks.json event "${eventName}" must have exactly 1 registration entry`,
      );
      continue;
    }
    const hook = entries[0];
    if (
      isOpenWildcardMatcher(hook.matcher) ||
      hook.matcher !== expected.matcher
    ) {
      violations.push(
        `.cursor/hooks.json ${eventName} matcher must equal ${JSON.stringify(expected.matcher)} (found ${JSON.stringify(hook.matcher)})`,
      );
    }
    if (hook.command !== expected.command) {
      violations.push(
        `.cursor/hooks.json ${eventName} command must equal "${expected.command}" (found ${JSON.stringify(hook.command)})`,
      );
    }
    if (
      typeof hook.timeout !== "number" ||
      hook.timeout <= 0 ||
      hook.timeout !== expected.timeout
    ) {
      violations.push(
        `.cursor/hooks.json ${eventName} timeout must equal ${expected.timeout}s (found ${JSON.stringify(hook.timeout)})`,
      );
    }
    scriptPaths.add(expected.scriptPath);
  }

  for (const rawCfg of [codex, cursor]) {
    const text = JSON.stringify(rawCfg);
    for (const match of text.matchAll(
      /\.(?:codex|cursor)\/hooks\/[A-Za-z0-9_.-]+\.py/gu,
    )) {
      scriptPaths.add(match[0]);
    }
  }

  for (const relScript of [...scriptPaths].sort()) {
    if (!input.fileExists(relScript)) {
      violations.push(`Missing hook script on disk: ${relScript}`);
      continue;
    }
    const content = input.readHookScript(relScript);
    if (content.includes("\0") || !/\bdef\s+main\s*\(/u.test(content)) {
      violations.push(
        `Hook script ${relScript} is binary/malformed or missing main()`,
      );
    }
  }

  return {
    scriptPaths: [...scriptPaths].sort(),
    violations,
  };
}

function resolvePythonExecutable(): string | null {
  const managedCandidates = [
    path.join(repositoryRoot, ".venv/bin/python"),
    path.join(repositoryRoot, ".venv/Scripts/python.exe"),
  ];
  for (const candidate of managedCandidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  if (process.env.CI) {
    return null;
  }
  for (const fallback of ["python3", "python"]) {
    const probe = spawnSync(fallback, ["--version"], {
      encoding: "utf8",
      windowsHide: true,
      timeout: 5_000,
    });
    if (probe.status === 0) return fallback;
  }
  return null;
}

/**
 * Strips host-agent environment variables that could influence platform detection
 * or hook opt-out behavior when tests execute inside Cursor, Gemini, Claude, or Codex.
 */
function buildIsolatedHookEnv(): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  const stripPattern =
    /^(?:TRELLIS_|CODEX_|CLAUDE_|CURSOR_|GEMINI_|OPENCODE_|KIRO_|QODER_|COPILOT_|SNOW_|DSH_|ZCODE_|CODEBUDDY_|FACTORY_|TRAE_)/u;
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined && !stripPattern.test(key)) {
      env[key] = value;
    }
  }
  env.PYTHONDONTWRITEBYTECODE = "1";
  return env;
}

describe("Agent hook registration contracts, Python compilation, and isolated smoke tests", () => {
  it("enforces exact closed Codex & Cursor hook registration matrices and rejects unexpected matchers", () => {
    const codexHooksRaw = fs.readFileSync(
      path.join(repositoryRoot, ".codex/hooks.json"),
      "utf8",
    );
    const cursorHooksRaw = fs.readFileSync(
      path.join(repositoryRoot, ".cursor/hooks.json"),
      "utf8",
    );

    const fileExists = (rel: string) => {
      const full = path.join(repositoryRoot, rel);
      return fs.existsSync(full) && fs.statSync(full).isFile();
    };
    const readHookScript = (rel: string) =>
      fs.readFileSync(path.join(repositoryRoot, rel), "utf8");

    const clean = validateHookRegistrations({
      codexHooksRaw,
      cursorHooksRaw,
      fileExists,
      readHookScript,
    });
    expect(clean.violations).toEqual([]);
    expect(clean.scriptPaths).toEqual([
      ".codex/hooks/inject-subagent-context.py",
      ".codex/hooks/inject-workflow-state.py",
      ".cursor/hooks/inject-shell-session-context.py",
      ".cursor/hooks/inject-subagent-context.py",
      ".cursor/hooks/session-start.py",
    ]);

    // Mutation 1: Typo in Cursor event name
    const cursorTypo = validateHookRegistrations({
      codexHooksRaw,
      cursorHooksRaw: cursorHooksRaw.replace('"preToolUse"', '"typoEvent"'),
      fileExists,
      readHookScript,
    });
    expect(cursorTypo.violations.length).toBeGreaterThanOrEqual(2);

    // Mutation 2: Cursor matcher widened to wildcard `.*`
    const cursorWildcard = validateHookRegistrations({
      codexHooksRaw,
      cursorHooksRaw: cursorHooksRaw.replace('"Task|Subagent"', '".*"'),
      fileExists,
      readHookScript,
    });
    expect(cursorWildcard.violations).toEqual([
      expect.stringContaining("matcher must equal"),
    ]);

    // Mutation 3: Unexpected matcher injected onto events that must NOT declare one
    const codexParsed = JSON.parse(codexHooksRaw) as {
      hooks: { UserPromptSubmit: Array<Record<string, unknown>> };
    };
    codexParsed.hooks.UserPromptSubmit[0].matcher = "never";
    const cursorParsed = JSON.parse(cursorHooksRaw) as {
      hooks: { beforeShellExecution: Array<Record<string, unknown>> };
    };
    cursorParsed.hooks.beforeShellExecution[0].matcher = "never";
    const extraMatchers = validateHookRegistrations({
      codexHooksRaw: JSON.stringify(codexParsed),
      cursorHooksRaw: JSON.stringify(cursorParsed),
      fileExists,
      readHookScript,
    });
    expect(extraMatchers.violations).toHaveLength(2);

    // Mutation 4: Cursor command swapped from `python` to `echo`
    const cursorEcho = validateHookRegistrations({
      codexHooksRaw,
      cursorHooksRaw: cursorHooksRaw.replace(
        '"python .cursor/hooks/session-start.py"',
        '"echo .cursor/hooks/session-start.py"',
      ),
      fileExists,
      readHookScript,
    });
    expect(cursorEcho.violations).toEqual([
      expect.stringContaining("command must equal"),
    ]);

    // Mutation 5: Codex SubagentStart matcher widened & timeout mutated away from 15s
    const codexWidened = validateHookRegistrations({
      codexHooksRaw: codexHooksRaw
        .replace("^(?:trellis-implement|trellis-check|trellis-research)$", ".*")
        .replace('"timeout": 15', '"timeout": 25'),
      cursorHooksRaw,
      fileExists,
      readHookScript,
    });
    expect(codexWidened.violations.length).toBeGreaterThanOrEqual(2);

    // Mutation 6: Dangling script path on disk
    const missingScript = validateHookRegistrations({
      codexHooksRaw: codexHooksRaw.replace(
        ".codex/hooks/inject-workflow-state.py",
        ".codex/hooks/deleted-script.py",
      ),
      cursorHooksRaw,
      fileExists,
      readHookScript,
    });
    expect(missingScript.violations).toEqual(
      expect.arrayContaining([
        expect.stringContaining("Missing hook script on disk"),
      ]),
    );
  });

  it("compiles all hook scripts with Python compile() and exercises Codex hooks in an isolated temp fixture", () => {
    const python = resolvePythonExecutable();
    expect(
      python,
      "Managed .venv Python is required in CI (or python3 locally) to verify hook compilation and smoke behavior",
    ).not.toBeNull();

    const isolatedEnv = buildIsolatedHookEnv();
    const hookScripts = [
      ".codex/hooks/inject-workflow-state.py",
      ".codex/hooks/inject-subagent-context.py",
      ".codex/hooks/session-start.py",
      ".cursor/hooks/inject-shell-session-context.py",
      ".cursor/hooks/inject-subagent-context.py",
      ".cursor/hooks/session-start.py",
    ];

    // Compile all 6 hook scripts without executing them
    const compileCheck = spawnSync(
      python!,
      [
        "-X",
        "utf8",
        "-c",
        [
          "import sys",
          "for p in sys.argv[1:]:",
          "    with open(p, 'rb') as fh:",
          "        compile(fh.read(), p, 'exec')",
        ].join("\n"),
        ...hookScripts.map((rel) => path.join(repositoryRoot, rel)),
      ],
      {
        cwd: repositoryRoot,
        env: isolatedEnv,
        encoding: "utf8",
        windowsHide: true,
        timeout: 10_000,
      },
    );
    expect(compileCheck.status, compileCheck.stderr).toBe(0);

    // Negative compilation probe: invalid Python syntax must fail compile()
    const badSyntaxCheck = spawnSync(
      python!,
      ["-X", "utf8", "-c", "compile(b'def broken(:', '<probe>', 'exec')"],
      {
        cwd: repositoryRoot,
        env: isolatedEnv,
        encoding: "utf8",
        windowsHide: true,
        timeout: 10_000,
      },
    );
    expect(badSyntaxCheck.status).not.toBe(0);

    // Isolated temporary Trellis workspace (never reads live user .trellis/tasks/)
    const tmpRoot = fs.mkdtempSync(
      path.join(os.tmpdir(), "fyagent-hook-smoke-"),
    );
    const outsideSecret = path.join(
      os.tmpdir(),
      `fyagent-hook-outside-${Date.now()}.txt`,
    );
    try {
      fs.writeFileSync(outsideSecret, "TOP_SECRET_OUTSIDE_REPO", "utf8");
      fs.mkdirSync(path.join(tmpRoot, ".git"), { recursive: true });
      fs.mkdirSync(path.join(tmpRoot, ".trellis", "tasks", "01-01-smoke"), {
        recursive: true,
      });
      fs.mkdirSync(path.join(tmpRoot, ".trellis", ".runtime", "sessions"), {
        recursive: true,
      });
      fs.cpSync(
        path.join(repositoryRoot, ".trellis", "scripts"),
        path.join(tmpRoot, ".trellis", "scripts"),
        { recursive: true },
      );
      fs.writeFileSync(
        path.join(tmpRoot, ".trellis", "config.yaml"),
        [
          "prompt_injection:",
          '  skip_keyword: "no-trellis"',
          "context_injection:",
          "  max_file_bytes: 128",
          "  max_artifact_bytes: 256",
          "  max_total_bytes: 1024",
          "",
        ].join("\n"),
        "utf8",
      );
      fs.writeFileSync(
        path.join(tmpRoot, "inside.txt"),
        "CONTAINED_SPEC_SENTINEL",
        "utf8",
      );
      fs.writeFileSync(
        path.join(tmpRoot, "oversized.txt"),
        `${"A".repeat(400)}TAIL_MUST_BE_TRUNCATED`,
        "utf8",
      );
      fs.writeFileSync(
        path.join(tmpRoot, "binary.bin"),
        Buffer.from([0x00, 0x01, 0x02, 0xff]),
      );
      fs.writeFileSync(
        path.join(tmpRoot, "bad_utf8.txt"),
        Buffer.from([0xff, 0xfe, 0xfd]),
      );

      const workflowHook = path.join(
        repositoryRoot,
        ".codex/hooks/inject-workflow-state.py",
      );
      const subagentHook = path.join(
        repositoryRoot,
        ".codex/hooks/inject-subagent-context.py",
      );

      const runHook = (script: string, payload: Record<string, unknown>) =>
        spawnSync(python!, ["-X", "utf8", script], {
          cwd: tmpRoot,
          env: isolatedEnv,
          input: JSON.stringify(payload),
          encoding: "utf8",
          windowsHide: true,
          timeout: 10_000,
        });

      // Smoke 1: UserPromptSubmit with no active task emits valid Codex JSON
      const noTaskRun = runHook(workflowHook, {
        hook_event_name: "UserPromptSubmit",
        cwd: tmpRoot,
        prompt: "implement feature",
        session_id: "smoke-sess-1",
      });
      expect(noTaskRun.status, noTaskRun.stderr).toBe(0);
      const noTaskJson = JSON.parse(noTaskRun.stdout) as {
        hookSpecificOutput?: {
          hookEventName?: string;
          additionalContext?: string;
        };
      };
      expect(noTaskJson.hookSpecificOutput?.hookEventName).toBe(
        "UserPromptSubmit",
      );
      expect(noTaskJson.hookSpecificOutput?.additionalContext).toContain(
        "trellis-start",
      );

      // Smoke 2: Configured skip_keyword suppresses injection cleanly
      const skipRun = runHook(workflowHook, {
        hook_event_name: "UserPromptSubmit",
        cwd: tmpRoot,
        prompt: "quick fix no-trellis please",
        session_id: "smoke-sess-1",
      });
      expect(skipRun.status, skipRun.stderr).toBe(0);
      expect(skipRun.stdout.trim()).toBe("");

      // Prepare active task with contained file, oversized file, invalid UTF-8, binary, malformed JSONL, outside traversal
      const taskRel = ".trellis/tasks/01-01-smoke";
      const taskAbs = path.join(tmpRoot, taskRel);
      fs.writeFileSync(
        path.join(taskAbs, "task.json"),
        JSON.stringify({ id: "01-01-smoke", status: "in_progress" }),
        "utf8",
      );
      fs.writeFileSync(
        path.join(taskAbs, "prd.md"),
        "# Smoke Task\nVerify containment and budget.\n",
        "utf8",
      );
      const manifestLines =
        [
          JSON.stringify({ file: "inside.txt", reason: "allowed sentinel" }),
          "{not valid json",
          JSON.stringify({ file: "oversized.txt", reason: "truncation check" }),
          JSON.stringify({ file: "binary.bin", reason: "binary test" }),
          JSON.stringify({ file: "bad_utf8.txt", reason: "invalid utf8 test" }),
          JSON.stringify({
            file: path.relative(tmpRoot, outsideSecret),
            reason: "outside traversal attempt",
          }),
        ].join("\n") + "\n";
      fs.writeFileSync(
        path.join(taskAbs, "implement.jsonl"),
        manifestLines,
        "utf8",
      );
      fs.writeFileSync(
        path.join(taskAbs, "check.jsonl"),
        manifestLines,
        "utf8",
      );
      fs.writeFileSync(
        path.join(tmpRoot, ".trellis", ".current-task"),
        `${taskRel}\n`,
        "utf8",
      );
      fs.writeFileSync(
        path.join(
          tmpRoot,
          ".trellis",
          ".runtime",
          "sessions",
          "codex_smoke-sess-1.json",
        ),
        JSON.stringify({
          platform: "codex",
          current_task: taskRel,
          current_run: null,
        }),
        "utf8",
      );

      // Smoke 3: All 3 registered Codex subagent identities succeed & enforce containment + truncation
      for (const agentType of [
        "trellis-implement",
        "trellis-check",
        "trellis-research",
      ]) {
        const run = runHook(subagentHook, {
          hook_event_name: "SubagentStart",
          cwd: tmpRoot,
          session_id: "smoke-sess-1",
          agent_type: agentType,
        });
        expect(run.status, `${agentType}: ${run.stderr}`).toBe(0);
        const parsed = JSON.parse(run.stdout) as {
          hookSpecificOutput?: {
            hookEventName?: string;
            additionalContext?: string;
          };
        };
        expect(parsed.hookSpecificOutput?.hookEventName).toBe("SubagentStart");
        const injected = parsed.hookSpecificOutput?.additionalContext ?? "";
        expect(injected, agentType).not.toContain("TOP_SECRET_OUTSIDE_REPO");
        if (
          agentType === "trellis-implement" ||
          agentType === "trellis-check"
        ) {
          expect(injected, agentType).toContain("CONTAINED_SPEC_SENTINEL");
          expect(injected, agentType).toContain("truncated at 128 bytes");
          expect(injected, agentType).not.toContain("TAIL_MUST_BE_TRUNCATED");
          expect(injected, agentType).toMatch(/binary file[^\n]*binary\.bin/u);
          expect(injected, agentType).toMatch(
            /binary file[^\n]*bad_utf8\.txt/u,
          );
        }
      }

      // Smoke 4: Unknown subagent identity is ignored cleanly (exit 0, empty stdout)
      const unknownRun = runHook(subagentHook, {
        hook_event_name: "SubagentStart",
        cwd: tmpRoot,
        session_id: "smoke-sess-1",
        agent_type: "unregistered-rogue-agent",
      });
      expect(unknownRun.status, unknownRun.stderr).toBe(0);
      expect(unknownRun.stdout.trim()).toBe("");
    } finally {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
      fs.rmSync(outsideSecret, { force: true });
    }
  });
});
