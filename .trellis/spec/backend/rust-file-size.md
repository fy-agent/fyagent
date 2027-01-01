# Rust File Size Budget and Splitting Contract

## 1. Scope / Trigger

Read this contract before adding a Rust file, expanding an existing `.rs` file
past **1,000 physical lines**, adding large inline `#[cfg(test)] mod tests`
blocks, or refactoring a legacy oversized `.rs` module.

The executable gate is `tests/architecture/rustFileSizeGuardrail.test.ts`,
which runs inside `mise run test:unit`, `mise run check:frontend`, and
`mise run check`. It complements [Rust Host Modular Boundaries](./modular-boundaries.md).

## 2. Thresholds and Ratchet Rules

| Metric / Case                                           | Limit / Policy                                                                                   |
| ------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| New or unratcheted `.rs` file (entire repo, non-target) | **Hard ceiling: 1,000 physical lines** (recommended production submodule: 300–600 lines)        |
| Legacy ratcheted file (`> 1,000` lines baseline)        | Strictly **no growth** (`actual <= maxLines`); even +1 line fails CI                             |
| Ratcheted file refactored to `<= 1,000` lines or moved  | Must **remove** its entry from `LEGACY_OVERSIZED_RS_FILE_RATCHET` (fails until cleaned up)       |
| Ratcheted file shrunk by `> 200` lines                  | Must **tighten** `maxLines` to the new line count (prevents silent re-inflation after partial split) |

Excluded generated/vendor directories: `target/`, `node_modules/`, `.git/`.

All `.rs` files count toward the 1,000-line ceiling **including inline
`#[cfg(test)]` blocks**, because oversized test sections inside production files
still blow up AI/reviewer context windows and increase accidental edit risk.

## 3. Standard Splitting Pattern

Match the repository's existing Rust 2018+ **facade + sibling submodule
directory** convention (already used by `services/skill.rs` + `services/skill/`,
`services/proxy.rs` + `services/proxy/`, `codex_config.rs` + `codex_config/`):

1. **Keep the facade file path stable** (`foo.rs` stays `foo.rs`; do not rename
   to `foo/mod.rs` purely to split it). This keeps architecture assertions and
   git history crisp.
2. **Separate unit tests cleanly**:
   - Move large `#[cfg(test)] mod tests { ... }` blocks into
     `foo/tests/mod.rs` plus domain-grouped sibling test files (`foo/tests/*.rs`),
     declared in `foo.rs` as `#[cfg(test)] mod tests;`.
   - Preserve every `#[test]` / `#[tokio::test]` name, attribute, and assertion
     verbatim.
3. **Split production code by cohesive responsibility**:
   - Group by domain concept (e.g., `types`, `parse`, `mapping`, `query`,
     `storage`, `recovery`, `lifecycle`, `handlers`), never by arbitrary line
     offsets.
   - Keep `impl Type` blocks across private child submodules when a single type
     has multiple cohesive operation groups.
4. **Preserve minimal visibility**:
   - Newly extracted production submodules MUST be private (`mod sub;`).
   - Use `pub(super)` only for helpers/types shared with sibling/facade code.
   - Never widen a module or item to `pub` or `pub(crate)` just to make a split
     compile.
   - Keep existing `pub` / `pub(crate)` re-exports intact in the facade file.
5. **Keep security & architecture checks covering extracted submodules**:
   - If a test in `tests/architecture/**` inspects source text of the original
     file (for example `nativeSecurityOrdering.test.ts`), extend it to scan the
     extracted sibling submodules as well so moving code never bypasses a
     security regression check.
   - Preserve ratcheted symbol/reference locations referenced by
     `tests/architecture/rustModuleBoundaries.test.ts` and
     `tests/architecture/nativeBoundaryGuardrails.test.ts`.

## 4. Validation & Failure Matrix

| Condition                                             | Required result                                                            |
| ----------------------------------------------------- | -------------------------------------------------------------------------- |
| New `.rs` file exceeds 1,000 lines                    | Gate fails; split into cohesive submodules / `tests/` before merging.      |
| Existing ratcheted file grows by >= 1 line            | Gate fails; extract the added responsibility into a small private submodule. |
| Never raise a `maxLines` cap to silence a failure     | Prohibited; exception requires explicit human architectural review + issue. |
| Splitting converts `mod x;` to `pub mod x;`           | Prohibited; keep private and use `pub(super)` or facade re-exports.        |
| Refactor shrinks a ratcheted file below 1,000 lines   | Remove the entry from `LEGACY_OVERSIZED_RS_FILE_RATCHET`.                  |
| Refactor shrinks a ratcheted file by > 200 lines      | Lower `maxLines` in `LEGACY_OVERSIZED_RS_FILE_RATCHET` to the new count.   |

## 5. Tests Required

```bash
mise run test:unit -- tests/architecture/rustFileSizeGuardrail.test.ts
mise run test:unit -- tests/architecture/rustModuleBoundaries.test.ts tests/architecture/nativeBoundaryGuardrails.test.ts tests/architecture/nativeSecurityOrdering.test.ts
mise run rust:fmt:check
mise run rust:clippy
mise run rust:test
```

## 6. Wrong vs Correct

Wrong:

- Appending 300 more lines of feature or test code to a 4,500-line `.rs` file or
  bumping its `maxLines` entry in `rustFileSizeGuardrail.test.ts`.
- Renaming `foo.rs` to `foo/mod.rs` with `pub mod` sub-files.
- Splitting a file into `part1.rs`, `part2.rs`, `part3.rs`.

Correct:

- Keeping `foo.rs` as a slim facade (`mod parse; mod storage; #[cfg(test)] mod tests;`),
  each cohesive submodule 300–600 lines (and strictly `<= 1,000`), and tightening
  or removing the ratchet entry in the same change.
