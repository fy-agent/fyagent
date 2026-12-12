const RAW_STRING_STICKY = /(?:[bc])?r(#*)"/uy;
const CHAR_LITERAL_STICKY =
  /b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'/uy;
const IDENT_STICKY = /(?:r#)?[A-Za-z_][A-Za-z0-9_]*/uy;

const SEMICOLON_ONLY_DECL_KEYWORDS = new Set(["use", "static", "type", "let"]);

const BLOCK_OR_SEMICOLON_DECL_KEYWORDS = new Set([
  "fn",
  "mod",
  "struct",
  "enum",
  "union",
  "trait",
  "impl",
  "extern",
  "for",
  "while",
  "loop",
  "match",
]);

const ITEM_QUALIFIER_KEYWORDS = new Set(["default", "unsafe", "async"]);

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < input.length; index += 1) {
    const ch = input[index];
    if (ch === "(") depth += 1;
    else if (ch === ")") depth -= 1;
    else if (ch === "," && depth === 0) {
      parts.push(input.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(input.slice(start));
  return parts;
}

/**
 * Replaces every non-newline UTF-16 code unit with a space (NO `/u` flag!),
 * preserving exact JS string indices even when comments/strings contain
 * non-BMP characters (surrogate pairs).
 */
function blankNonNewlinesExactUtf16(slice: string): string {
  return slice.replace(/[^\n]/g, " ");
}

function stripRustCommentsOnly(input: string): string {
  const out: string[] = [];
  let cursor = 0;
  while (cursor < input.length) {
    if (input.startsWith("//", cursor) || input.startsWith("/*", cursor)) {
      const end = skipRustToken(input, cursor);
      out.push(blankNonNewlinesExactUtf16(input.slice(cursor, end)));
      cursor = end;
    } else {
      out.push(input[cursor]);
      cursor += 1;
    }
  }
  return out.join("");
}

function matchRawStringAt(
  source: string,
  position: number,
): RegExpExecArray | null {
  RAW_STRING_STICKY.lastIndex = position;
  return RAW_STRING_STICKY.exec(source);
}

function matchCharLiteralAt(
  source: string,
  position: number,
): RegExpExecArray | null {
  CHAR_LITERAL_STICKY.lastIndex = position;
  return CHAR_LITERAL_STICKY.exec(source);
}

function matchIdentAt(source: string, position: number): string | null {
  IDENT_STICKY.lastIndex = position;
  const match = IDENT_STICKY.exec(source);
  return match ? match[0] : null;
}

export function skipRustToken(source: string, position: number): number {
  const length = source.length;
  if (position >= length) return length;

  const ch = source[position];

  if (ch === "/" && source[position + 1] === "/") {
    const newline = source.indexOf("\n", position + 2);
    return newline === -1 ? length : newline + 1;
  }

  if (ch === "/" && source[position + 1] === "*") {
    let depth = 1;
    let cursor = position + 2;
    while (cursor < length && depth > 0) {
      if (source[cursor] === "/" && source[cursor + 1] === "*") {
        depth += 1;
        cursor += 2;
      } else if (source[cursor] === "*" && source[cursor + 1] === "/") {
        depth -= 1;
        cursor += 2;
      } else {
        cursor += 1;
      }
    }
    if (depth > 0) {
      throw new Error(`Unterminated Rust block comment at offset ${position}`);
    }
    return cursor;
  }

  if (ch === "r" || ch === "b" || ch === "c") {
    const rawMatch = matchRawStringAt(source, position);
    if (rawMatch) {
      const closing = `"${rawMatch[1]}`;
      const endIndex = source.indexOf(closing, position + rawMatch[0].length);
      if (endIndex === -1) {
        throw new Error(`Unterminated Rust raw string at offset ${position}`);
      }
      return endIndex + closing.length;
    }
  }

  if (
    ch === '"' ||
    ((ch === "b" || ch === "c") && source[position + 1] === '"')
  ) {
    let cursor = position + (ch === '"' ? 1 : 2);
    while (cursor < length) {
      if (source[cursor] === "\\") {
        cursor += 2;
      } else if (source[cursor] === '"') {
        return cursor + 1;
      } else {
        cursor += 1;
      }
    }
    throw new Error(`Unterminated Rust string literal at offset ${position}`);
  }

  if (ch === "'" || (ch === "b" && source[position + 1] === "'")) {
    const charMatch = matchCharLiteralAt(source, position);
    return charMatch ? position + charMatch[0].length : position + 1;
  }

  return position + 1;
}

function isTokenStartChar(ch: string): boolean {
  return (
    ch === "/" ||
    ch === '"' ||
    ch === "'" ||
    ch === "r" ||
    ch === "b" ||
    ch === "c"
  );
}

export function skipRustWhitespaceAndComments(
  source: string,
  position: number,
): number {
  let cursor = position;
  while (cursor < source.length) {
    const ch = source[cursor];
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      cursor += 1;
    } else if (
      ch === "/" &&
      (source[cursor + 1] === "/" || source[cursor + 1] === "*")
    ) {
      cursor = skipRustToken(source, cursor);
    } else {
      break;
    }
  }
  return cursor;
}

export function skipBalancedRustDelimiter(
  source: string,
  position: number,
  openChar: string,
  closeChar: string,
): number {
  if (source[position] !== openChar) {
    throw new Error(
      `Expected "${openChar}" at offset ${position}, found "${source[position] ?? "EOF"}"`,
    );
  }
  let depth = 1;
  let cursor = position + 1;
  while (cursor < source.length && depth > 0) {
    const ch = source[cursor];
    if (ch === openChar) {
      depth += 1;
      cursor += 1;
    } else if (ch === closeChar) {
      depth -= 1;
      cursor += 1;
    } else if (isTokenStartChar(ch)) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  if (depth > 0) {
    throw new Error(
      `Unbalanced Rust delimiter "${openChar}...${closeChar}" starting at offset ${position}`,
    );
  }
  return cursor;
}

function isTestOnlyAttributeCore(
  rawAttribute: string,
  prefix: "#[" | "#![",
): boolean {
  const withoutComments = stripRustCommentsOnly(rawAttribute);
  const compact = withoutComments.replace(/\s+/gu, "");
  if (!compact.startsWith(prefix) || !compact.endsWith("]")) {
    return false;
  }
  const inner = compact.slice(prefix.length, -1);
  if (
    prefix === "#[" &&
    (inner === "test" ||
      inner === "tokio::test" ||
      (inner.startsWith("tokio::test(") && inner.endsWith(")")))
  ) {
    return true;
  }
  if (!inner.startsWith("cfg(") || !inner.endsWith(")")) {
    return false;
  }
  const cfgBody = inner.slice(4, -1);
  if (cfgBody === "test") {
    return true;
  }
  if (cfgBody.startsWith("all(") && cfgBody.endsWith(")")) {
    const clauses = splitTopLevelCommas(cfgBody.slice(4, -1));
    return clauses.includes("test");
  }
  return false;
}

export function isRustTestOnlyAttribute(rawAttribute: string): boolean {
  return isTestOnlyAttributeCore(rawAttribute, "#[");
}

export function isRustInnerTestOnlyAttribute(rawAttribute: string): boolean {
  return isTestOnlyAttributeCore(rawAttribute, "#![");
}

type AnnotatedConstructKind =
  | "if-chain"
  | "semicolon-only"
  | "block-or-semicolon"
  | "macro-rules"
  | "member-or-entry";

function classifyAnnotatedConstruct(
  source: string,
  position: number,
): AnnotatedConstructKind {
  let cursor = skipRustWhitespaceAndComments(source, position);
  if (cursor >= source.length) return "member-or-entry";
  if (source[cursor] === "{") return "block-or-semicolon";

  const readKeyword = (): string | null => {
    cursor = skipRustWhitespaceAndComments(source, cursor);
    const word = matchIdentAt(source, cursor);
    if (!word) return null;
    cursor += word.length;
    return word;
  };

  let word = readKeyword();
  if (!word) return "member-or-entry";

  if (word === "pub") {
    cursor = skipRustWhitespaceAndComments(source, cursor);
    if (source[cursor] === "(") {
      cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
    }
    word = readKeyword();
    if (!word) return "member-or-entry";
  }

  while (word && ITEM_QUALIFIER_KEYWORDS.has(word)) {
    word = readKeyword();
  }
  if (!word) return "member-or-entry";

  if (word === "const") {
    const saved = cursor;
    const nextWord = readKeyword();
    if (nextWord === "fn" || nextWord === "unsafe" || nextWord === "extern") {
      return "block-or-semicolon";
    }
    cursor = saved;
    return "semicolon-only";
  }

  if (word === "if") return "if-chain";

  if (word === "macro_rules") {
    cursor = skipRustWhitespaceAndComments(source, cursor);
    if (source[cursor] === "!") return "macro-rules";
  }

  if (SEMICOLON_ONLY_DECL_KEYWORDS.has(word)) {
    return "semicolon-only";
  }

  if (BLOCK_OR_SEMICOLON_DECL_KEYWORDS.has(word)) {
    return "block-or-semicolon";
  }

  return "member-or-entry";
}

function skipIfChain(source: string, position: number): number {
  let cursor = position;
  const skipConditionAndBlock = (): number => {
    while (cursor < source.length) {
      const ch = source[cursor];
      if (ch === "{") {
        return skipBalancedRustDelimiter(source, cursor, "{", "}");
      }
      if (ch === "(") {
        cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
      } else if (ch === "[") {
        cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
      } else if (isTokenStartChar(ch)) {
        cursor = skipRustToken(source, cursor);
      } else {
        cursor += 1;
      }
    }
    throw new Error(
      `Unterminated Rust if-block starting at offset ${position}`,
    );
  };

  cursor = skipConditionAndBlock();
  while (cursor < source.length) {
    const lookahead = skipRustWhitespaceAndComments(source, cursor);
    const word = matchIdentAt(source, lookahead);
    if (word !== "else") break;
    cursor = skipRustWhitespaceAndComments(source, lookahead + word.length);
    const nextWord = matchIdentAt(source, cursor);
    if (nextWord === "if") {
      cursor += nextWord.length;
      cursor = skipConditionAndBlock();
    } else if (source[cursor] === "{") {
      cursor = skipBalancedRustDelimiter(source, cursor, "{", "}");
      break;
    } else {
      break;
    }
  }
  const after = skipRustWhitespaceAndComments(source, cursor);
  if (source[after] === ";") {
    return after + 1;
  }
  return cursor;
}

function skipMacroRulesItem(source: string, position: number): number {
  let cursor = position;
  while (cursor < source.length) {
    const ch = source[cursor];
    if (ch === "{") {
      return skipBalancedRustDelimiter(source, cursor, "{", "}");
    }
    if (ch === "(") {
      cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
      const after = skipRustWhitespaceAndComments(source, cursor);
      return source[after] === ";" ? after + 1 : cursor;
    }
    if (ch === "[") {
      cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
      const after = skipRustWhitespaceAndComments(source, cursor);
      return source[after] === ";" ? after + 1 : cursor;
    }
    if (isTokenStartChar(ch)) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  throw new Error(
    `Unterminated macro_rules! item starting at offset ${position}`,
  );
}

/**
 * Skips a non-declaration annotated entry: struct field (`field: Arc<Mutex<T>>,`),
 * struct literal field (`field: expr,`), enum variant (`V { a: i32 },`),
 * match arm (`T { x } if x < 0 => expr,` or `Pat => { ... }`), or list item.
 *
 * Key structural invariants:
 * - Comparison `<` inside a match `if` guard never opens generic `angleDepth`.
 * - Pattern destructuring `{ x }` followed by `=>` or `if` never terminates early.
 * - Crossing `=>` resets `angleDepth` to 0 so unclosed comparisons before `=>`
 *   cannot poison the arm body.
 * - Unmatched outer closing delimiters (`}`, `]`, `)`) ALWAYS protect enclosing
 *   structure boundaries without being consumed.
 */
function skipMemberOrEntry(source: string, position: number): number {
  let cursor = position;
  let angleDepth = 0;
  let sawArrow = false;
  let sawColonOrAssign = false;
  let inMatchGuard = false;

  while (cursor < source.length) {
    const ch = source[cursor];
    const next = source[cursor + 1];

    if (ch === "=" && next === ">") {
      sawArrow = true;
      inMatchGuard = false;
      angleDepth = 0;
      cursor += 2;
      continue;
    }
    if (ch === "-" && next === ">") {
      cursor += 2;
      continue;
    }
    if (
      (ch === "<" && (next === "=" || next === "<")) ||
      (angleDepth === 0 && ch === ">" && (next === "=" || next === ">")) ||
      (ch === "=" && next === "=") ||
      (ch === "!" && next === "=") ||
      (ch === ":" && next === ":")
    ) {
      cursor += 2;
      continue;
    }

    // Track `if` match guard before `=>` so `x if x < 0 => ()` never treats `<` as generic.
    if (!sawArrow && !sawColonOrAssign && ch === "i" && next === "f") {
      const prevCh = cursor > 0 ? source[cursor - 1] : " ";
      const afterCh = source[cursor + 2] ?? " ";
      if (!/[A-Za-z0-9_]/u.test(prevCh) && !/[A-Za-z0-9_]/u.test(afterCh)) {
        inMatchGuard = true;
        angleDepth = 0;
        cursor += 2;
        continue;
      }
    }

    // Only treat `<` as opening a generic argument list when NOT in a match guard
    // and preceded by a type/path boundary (identifier, `::`, or `>`), never `x < 0` with space before `<`.
    if (ch === "<") {
      const prevCh = cursor > 0 ? source[cursor - 1] : "";
      const looksGeneric =
        !inMatchGuard &&
        (/[A-Za-z0-9_>]/u.test(prevCh) ||
          (cursor >= 2 && source.slice(cursor - 2, cursor) === "::"));
      if (looksGeneric) {
        angleDepth += 1;
      }
      cursor += 1;
      continue;
    }
    if (ch === ">" && angleDepth > 0) {
      angleDepth -= 1;
      cursor += 1;
      continue;
    }
    if ((ch === ":" || ch === "=") && angleDepth === 0) {
      sawColonOrAssign = true;
      cursor += 1;
      continue;
    }

    if (ch === "(") {
      cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
      continue;
    }
    if (ch === "[") {
      cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
      continue;
    }
    if (ch === "{") {
      cursor = skipBalancedRustDelimiter(source, cursor, "{", "}");
      const after = skipRustWhitespaceAndComments(source, cursor);
      // Pattern destructuring `T { x } => expr,` or `T { x } if guard => expr,`
      if (
        !sawArrow &&
        (source.startsWith("=>", after) ||
          matchIdentAt(source, after) === "if" ||
          source[after] === "|")
      ) {
        continue;
      }
      // Match arm block (`Pat => { ... }`) or struct-like enum variant (`Variant { ... }`)
      if (angleDepth === 0 && (sawArrow || !sawColonOrAssign)) {
        if (source[after] === ",") {
          return after + 1;
        }
        return cursor;
      }
      continue;
    }

    // Outer closing delimiters ALWAYS stop here without consuming the delimiter.
    if (ch === "}" || ch === "]" || ch === ")") {
      return cursor;
    }

    if (angleDepth === 0 && (ch === "," || ch === ";")) {
      return cursor + 1;
    }

    if (isTokenStartChar(ch)) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  return cursor;
}

function skipRustAnnotatedItem(source: string, position: number): number {
  let cursor = position;
  while (cursor < source.length) {
    cursor = skipRustWhitespaceAndComments(source, cursor);
    if (source.startsWith("#[", cursor)) {
      cursor = skipBalancedRustDelimiter(source, cursor + 1, "[", "]");
    } else {
      break;
    }
  }

  const kind = classifyAnnotatedConstruct(source, cursor);
  if (kind === "if-chain") {
    return skipIfChain(source, cursor);
  }
  if (kind === "macro-rules") {
    return skipMacroRulesItem(source, cursor);
  }
  if (kind === "member-or-entry") {
    return skipMemberOrEntry(source, cursor);
  }

  if (kind === "semicolon-only") {
    // Semicolon-terminated items (`const`, `static`, `let`, `type`, `use`) terminate at the
    // first top-level `;`; comparison `<` in initializers (e.g. `const SMALL: bool = 1 < 2;`)
    // must never open generic angle depth.
    while (cursor < source.length) {
      const ch = source[cursor];
      if (ch === ";") {
        return cursor + 1;
      }
      if (ch === "{") {
        cursor = skipBalancedRustDelimiter(source, cursor, "{", "}");
      } else if (ch === "(") {
        cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
      } else if (ch === "[") {
        cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
      } else if (isTokenStartChar(ch)) {
        cursor = skipRustToken(source, cursor);
      } else {
        cursor += 1;
      }
    }
    throw new Error(
      `Unterminated Rust annotated item (${kind}) starting at offset ${position}`,
    );
  }

  let angleDepth = 0;
  let inInitializerExpr = false;
  while (cursor < source.length) {
    const ch = source[cursor];
    const next = source[cursor + 1];

    if ((ch === "-" || ch === "=") && next === ">") {
      cursor += 2;
      continue;
    }
    if (
      (ch === "<" && (next === "=" || next === "<")) ||
      (angleDepth === 0 && ch === ">" && (next === "=" || next === ">")) ||
      (ch === "=" && next === "=") ||
      (ch === "!" && next === "=")
    ) {
      cursor += 2;
      continue;
    }
    if (ch === "=" && angleDepth === 0) {
      inInitializerExpr = true;
      cursor += 1;
      continue;
    }
    if (!inInitializerExpr && ch === "<") {
      const prevCh = cursor > 0 ? source[cursor - 1] : "";
      if (
        /[A-Za-z0-9_>]/u.test(prevCh) ||
        (cursor >= 2 && source.slice(cursor - 2, cursor) === "::")
      ) {
        angleDepth += 1;
      }
      cursor += 1;
      continue;
    }
    if (ch === ">" && angleDepth > 0) {
      angleDepth -= 1;
      cursor += 1;
      continue;
    }
    if (ch === ";" && angleDepth === 0) {
      return cursor + 1;
    }
    if (ch === "{") {
      const blockEnd = skipBalancedRustDelimiter(source, cursor, "{", "}");
      // Skip const-generic `{ ... }` blocks inside `<...>` in signatures like `fn f() -> A<{1+1}> { ... }`
      if (kind === "block-or-semicolon" && angleDepth === 0) {
        return blockEnd;
      }
      cursor = blockEnd;
      continue;
    }
    if (ch === "(") {
      cursor = skipBalancedRustDelimiter(source, cursor, "(", ")");
    } else if (ch === "[") {
      cursor = skipBalancedRustDelimiter(source, cursor, "[", "]");
    } else if (isTokenStartChar(ch)) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }

  throw new Error(
    `Unterminated Rust annotated item (${kind}) starting at offset ${position}`,
  );
}

function findEnclosingBlockEnd(source: string, startPosition: number): number {
  let depth = 0;
  let cursor = startPosition;
  while (cursor < source.length) {
    const ch = source[cursor];
    if (ch === "{") {
      depth += 1;
      cursor += 1;
    } else if (ch === "}") {
      if (depth === 0) {
        return cursor;
      }
      depth -= 1;
      cursor += 1;
    } else if (isTokenStartChar(ch)) {
      cursor = skipRustToken(source, cursor);
    } else {
      cursor += 1;
    }
  }
  return source.length;
}

function preserveNewlines(slice: string): string {
  const newlineCount = slice.split("\n").length - 1;
  return "\n".repeat(newlineCount);
}

/**
 * Lexical + structural Rust extractor that strips ONLY test-only constructs:
 * - Outer attributes: `#[test]`, `#[tokio::test]`, `#[tokio::test(...)]`,
 *   `#[cfg(test)]`, `#[cfg(all(..., test, ...))]` (handling items, statements,
 *   if-chains, struct fields, enum variants, match arms/guards, and list entries).
 * - Inner attributes: `#![cfg(test)]`, `#![cfg(all(..., test, ...))]`
 *   (stripping to the end of the enclosing module block or file).
 * Preserves `#[cfg(any(..., test))]`, `#[cfg(not(test))]`, original line numbers,
 * and 100% of production code appearing after early test items.
 */
export function stripRustTestItems(source: string): string {
  const chunks: string[] = [];
  let cursor = 0;

  while (cursor < source.length) {
    if (source.startsWith("#![", cursor)) {
      const attrEnd = skipBalancedRustDelimiter(source, cursor + 2, "[", "]");
      const attrText = source.slice(cursor, attrEnd);
      if (isRustInnerTestOnlyAttribute(attrText)) {
        const blockEnd = findEnclosingBlockEnd(source, attrEnd);
        chunks.push(preserveNewlines(source.slice(cursor, blockEnd)));
        cursor = blockEnd;
        continue;
      }
      chunks.push(attrText);
      cursor = attrEnd;
      continue;
    }

    if (source.startsWith("#[", cursor)) {
      const attrEnd = skipBalancedRustDelimiter(source, cursor + 1, "[", "]");
      const attrText = source.slice(cursor, attrEnd);
      if (isRustTestOnlyAttribute(attrText)) {
        const itemEnd = skipRustAnnotatedItem(source, attrEnd);
        chunks.push(preserveNewlines(source.slice(cursor, itemEnd)));
        cursor = itemEnd;
        continue;
      }
      chunks.push(attrText);
      cursor = attrEnd;
      continue;
    }

    const ch = source[cursor];
    if (isTokenStartChar(ch)) {
      const next = skipRustToken(source, cursor);
      chunks.push(source.slice(cursor, next));
      cursor = next;
    } else {
      chunks.push(ch);
      cursor += 1;
    }
  }

  return chunks.join("");
}

/**
 * Replaces comments and string/char literal bodies with spaces (preserving newlines
 * AND exact UTF-16 code-unit offsets) using sticky regexes in O(N) time.
 */
export function maskRustCommentsAndStrings(source: string): string {
  const out: string[] = [];
  let cursor = 0;

  while (cursor < source.length) {
    const ch = source[cursor];
    const isCommentOrString =
      (ch === "/" &&
        (source[cursor + 1] === "/" || source[cursor + 1] === "*")) ||
      ch === '"' ||
      ((ch === "b" || ch === "c") && source[cursor + 1] === '"') ||
      ((ch === "r" || ch === "b" || ch === "c") &&
        matchRawStringAt(source, cursor) !== null) ||
      ((ch === "'" || (ch === "b" && source[cursor + 1] === "'")) &&
        matchCharLiteralAt(source, cursor) !== null);

    if (isCommentOrString) {
      const end = skipRustToken(source, cursor);
      out.push(blankNonNewlinesExactUtf16(source.slice(cursor, end)));
      cursor = end;
    } else {
      out.push(ch);
      cursor += 1;
    }
  }

  return out.join("");
}

/**
 * Stack-based delimiter validator verifying exact nesting of `{}`, `()`, `[]`.
 */
export function validateRustDelimiterStack(masked: string): string | null {
  const stack: string[] = [];
  const pairs: Record<string, string> = { "{": "}", "(": ")", "[": "]" };
  const closers = new Set(["}", ")", "]"]);

  for (let i = 0; i < masked.length; i += 1) {
    const ch = masked[i];
    if (pairs[ch]) {
      stack.push(pairs[ch]);
    } else if (closers.has(ch)) {
      const expected = stack.pop();
      if (expected !== ch) {
        const line = masked.slice(0, i).split("\n").length;
        return `mismatched "${ch}" (expected "${expected ?? "none"}") at line ${line}`;
      }
    }
  }
  if (stack.length > 0) {
    return `unclosed delimiter(s) expecting ${stack.reverse().join("")}`;
  }
  return null;
}

export interface RustFunctionSpan {
  readonly name: string;
  readonly headerStart: number;
  readonly bodyStart: number;
  readonly bodyEnd: number;
}

/**
 * Collects exact `{ ... }` body spans for every `fn` definition with a body
 * (skipping trait/extern `;` signatures AND const-generic `{ ... }` expressions
 * inside `<...>` in signatures like `fn f() -> A<{1+1}> { ... }`).
 */
export function collectRustFunctionSpans(
  maskedSource: string,
): RustFunctionSpan[] {
  const spans: RustFunctionSpan[] = [];
  const fnRegex = /\bfn\s+((?:r#)?[A-Za-z_][A-Za-z0-9_]*)\b/gu;

  for (const match of maskedSource.matchAll(fnRegex)) {
    const name = match[1];
    const headerStart = match.index ?? 0;
    let cursor = headerStart + match[0].length;
    let angleDepth = 0;

    while (cursor < maskedSource.length) {
      const ch = maskedSource[cursor];
      const next = maskedSource[cursor + 1];

      if ((ch === "-" || ch === "=") && next === ">") {
        cursor += 2;
        continue;
      }
      if (ch === "<" && next !== "=" && next !== "<") {
        angleDepth += 1;
        cursor += 1;
        continue;
      }
      if (ch === ">" && angleDepth > 0) {
        angleDepth -= 1;
        cursor += 1;
        continue;
      }
      if (ch === ";" && angleDepth === 0) {
        break;
      }
      if (ch === "{") {
        const bodyEnd = skipBalancedRustDelimiter(
          maskedSource,
          cursor,
          "{",
          "}",
        );
        if (angleDepth === 0) {
          spans.push({
            name,
            headerStart,
            bodyStart: cursor,
            bodyEnd,
          });
          break;
        }
        cursor = bodyEnd;
        continue;
      }
      if (ch === "(") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "(", ")");
      } else if (ch === "[") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "[", "]");
      } else {
        cursor += 1;
      }
    }
  }

  return spans;
}

export function enclosingRustFunctionName(
  maskedSource: string,
  offset: number,
  precomputedSpans?: readonly RustFunctionSpan[],
): string {
  const spans = precomputedSpans ?? collectRustFunctionSpans(maskedSource);
  let best: RustFunctionSpan | null = null;
  for (const span of spans) {
    if (span.bodyStart <= offset && offset < span.bodyEnd) {
      if (
        !best ||
        span.bodyEnd - span.bodyStart < best.bodyEnd - best.bodyStart
      ) {
        best = span;
      }
    }
  }
  return best?.name ?? "<module>";
}

/**
 * Strips all outer Rust attributes `#[...]` from a masked snippet using balanced
 * bracket scanning (safe even if attributes contain nested delimiters).
 */
export function stripRustOuterAttributes(maskedSnippet: string): string {
  const out: string[] = [];
  let cursor = 0;
  while (cursor < maskedSnippet.length) {
    if (maskedSnippet.startsWith("#[", cursor)) {
      const end = skipBalancedRustDelimiter(
        maskedSnippet,
        cursor + 1,
        "[",
        "]",
      );
      out.push(preserveNewlines(maskedSnippet.slice(cursor, end)));
      cursor = end;
    } else {
      out.push(maskedSnippet[cursor]);
      cursor += 1;
    }
  }
  return out.join("");
}

export interface FlattenedRustUseBinding {
  readonly path: string;
  readonly localName: string;
  readonly offset: number;
}

/**
 * Parses nested Rust `use ...;` trees in masked source into flat
 * `{ path, localName, offset }` entries, handling `self`, `as`, and nested `{}`.
 */
export function parseRustUseBindings(
  maskedSource: string,
): FlattenedRustUseBinding[] {
  const bindings: FlattenedRustUseBinding[] = [];
  const useRe = /\buse\s+/gu;

  const expandTree = (prefix: string, tree: string, offset: number): void => {
    const trimmed = tree.trim();
    if (!trimmed) return;

    // Split top-level comma items inside `{ ... }` if wrapped
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      const inner = trimmed.slice(1, -1);
      let depth = 0;
      let start = 0;
      for (let i = 0; i <= inner.length; i += 1) {
        const ch = inner[i];
        if (ch === "{") depth += 1;
        else if (ch === "}") depth -= 1;
        else if ((ch === "," || i === inner.length) && depth === 0) {
          expandTree(prefix, inner.slice(start, i), offset);
          start = i + 1;
        }
      }
      return;
    }

    // Check if there is a top-level `{` for nested group: `std::{fs as disk, path::Path}`
    let braceIndex = -1;
    for (let i = 0; i < trimmed.length; i += 1) {
      if (trimmed[i] === "{") {
        braceIndex = i;
        break;
      }
    }
    if (braceIndex !== -1) {
      const head = trimmed
        .slice(0, braceIndex)
        .replace(/\s+/gu, "")
        .replace(/::$/u, "");
      const combinedPrefix = prefix
        ? head
          ? `${prefix}::${head}`
          : prefix
        : head;
      expandTree(combinedPrefix, trimmed.slice(braceIndex), offset);
      return;
    }

    // Leaf binding: `path [as alias]`
    const aliasMatch = /^(.+?)\s+as\s+((?:r#)?[A-Za-z_][A-Za-z0-9_]*)$/u.exec(
      trimmed,
    );
    const rawLeaf = (aliasMatch ? aliasMatch[1] : trimmed).replace(/\s+/gu, "");
    const fullPath =
      rawLeaf === "self" ? prefix : prefix ? `${prefix}::${rawLeaf}` : rawLeaf;
    const defaultLocal = fullPath.split("::").at(-1) ?? "";
    const localName = aliasMatch ? aliasMatch[2] : defaultLocal;
    if (fullPath && localName && localName !== "*") {
      bindings.push({
        path: fullPath.replace(/^::/u, ""),
        localName,
        offset,
      });
    }
  };

  for (const match of maskedSource.matchAll(useRe)) {
    const start = (match.index ?? 0) + match[0].length;
    let cursor = start;
    while (cursor < maskedSource.length) {
      const ch = maskedSource[cursor];
      if (ch === ";") {
        const body = maskedSource.slice(start, cursor);
        expandTree("", body, match.index ?? 0);
        break;
      }
      if (ch === "{") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "{", "}");
      } else {
        cursor += 1;
      }
    }
  }

  return bindings;
}

/**
 * Checks whether `maskedSource` starting at `cursor` has an optional balanced
 * turbofish `::<...>` followed by `(`. Handles nested generics like `::<_, Vec<u8>>(`.
 */
export function hasRustCallParensAfterOptionalTurbofish(
  maskedSource: string,
  startCursor: number,
): boolean {
  let cursor = skipRustWhitespaceAndComments(maskedSource, startCursor);
  if (maskedSource.startsWith("::", cursor)) {
    cursor = skipRustWhitespaceAndComments(maskedSource, cursor + 2);
    if (maskedSource[cursor] !== "<") return false;
    let depth = 1;
    cursor += 1;
    while (cursor < maskedSource.length && depth > 0) {
      const ch = maskedSource[cursor];
      if (ch === "<") depth += 1;
      else if (ch === ">") depth -= 1;
      else if (ch === "(") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "(", ")");
        continue;
      } else if (ch === "[") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "[", "]");
        continue;
      } else if (ch === "{") {
        cursor = skipBalancedRustDelimiter(maskedSource, cursor, "{", "}");
        continue;
      }
      cursor += 1;
    }
    if (depth !== 0) return false;
    cursor = skipRustWhitespaceAndComments(maskedSource, cursor);
  }
  return maskedSource[cursor] === "(";
}
