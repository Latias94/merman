import assert from "node:assert/strict";
import test from "node:test";
import {
  MERMAID_SYNTAX_TOKEN_TYPES,
  projectMermaidSyntaxTokens,
  type MermaidSyntaxCapture,
} from "./syntax-tokens.ts";

test("syntax captures project to sorted non-overlapping UTF-16 Monaco tokens", () => {
  const source = 'flowchart TD\r\n😀A --> B\r\n"x\r\ny"';
  const identifierStart = source.indexOf("😀A");
  const memberStart = source.indexOf("A -->");
  const operatorStart = source.indexOf("-->");
  const stringStart = source.indexOf('"x');
  const tokens = decode(
    projectMermaidSyntaxTokens(source, [
      { capture: "keyword", startIndex: 0, endIndex: 9, patternIndex: 0 },
      {
        capture: "variable",
        startIndex: identifierStart,
        endIndex: identifierStart + 3,
        patternIndex: 1,
      },
      {
        capture: "variable.member",
        startIndex: memberStart,
        endIndex: memberStart + 1,
        patternIndex: 2,
      },
      {
        capture: "operator",
        startIndex: operatorStart,
        endIndex: operatorStart + 3,
        patternIndex: 3,
      },
      {
        capture: "string",
        startIndex: stringStart,
        endIndex: source.length,
        patternIndex: 4,
      },
    ]),
  );

  assert.deepEqual(tokens, [
    [0, 0, 9, "keyword"],
    [1, 0, 2, "variable"],
    [1, 2, 1, "property"],
    [1, 4, 3, "operator"],
    [2, 0, 2, "string"],
    [3, 0, 2, "string"],
  ]);
});

test("higher-priority captures split a broader span without overlap", () => {
  const tokens = decode(
    projectMermaidSyntaxTokens("alpha", [
      { capture: "string", startIndex: 0, endIndex: 5, patternIndex: 0 },
      { capture: "variable.member", startIndex: 1, endIndex: 4, patternIndex: 1 },
    ]),
  );
  assert.deepEqual(tokens, [
    [0, 0, 1, "string"],
    [0, 1, 3, "property"],
    [0, 4, 1, "string"],
  ]);
});

test("sweep-line matches naive overlap resolution across explicit priority tie-breakers", () => {
  const source = "abcdefghijkl\n0123456789\r\n😀uvwxyz";
  const captures: MermaidSyntaxCapture[] = [
    // Equal depth & patternIndex: shorter span wins over broader span.
    { capture: "variable", startIndex: 0, endIndex: 10, patternIndex: 1 },
    { capture: "keyword", startIndex: 2, endIndex: 6, patternIndex: 1 },
    // Equal depth, patternIndex & length: localeCompare tie-breaker ("variable" > "keyword").
    { capture: "keyword", startIndex: 2, endIndex: 6, patternIndex: 2 },
    { capture: "variable", startIndex: 2, endIndex: 6, patternIndex: 2 },
    // Greater dot-depth beats greater patternIndex.
    { capture: "number", startIndex: 3, endIndex: 5, patternIndex: 99 },
    { capture: "variable.member", startIndex: 3, endIndex: 5, patternIndex: 0 },
    // Adjacent same-tokenType spans merge across boundaries.
    { capture: "comment", startIndex: 10, endIndex: 11, patternIndex: 0 },
    { capture: "comment", startIndex: 11, endIndex: 12, patternIndex: 3 },
    // Multi-line capture overlapping line-local spans and CRLF/surrogate pairs.
    { capture: "string", startIndex: 8, endIndex: source.length, patternIndex: 0 },
    { capture: "function.macro", startIndex: 15, endIndex: 19, patternIndex: 0 },
    { capture: "operator", startIndex: 26, endIndex: 29, patternIndex: 5 },
    // Unknown and empty captures are ignored.
    { capture: "nonexistent.capture", startIndex: 0, endIndex: 12, patternIndex: 10 },
    { capture: "keyword", startIndex: 4, endIndex: 4, patternIndex: 10 },
  ];

  assert.deepEqual(
    projectMermaidSyntaxTokens(source, captures),
    naiveProjectMermaidSyntaxTokens(source, captures),
  );
});

test("sweep-line matches naive overlap resolution across randomized overlapping cases", () => {
  const captureNames = [
    "comment",
    "string",
    "number",
    "keyword",
    "operator",
    "namespace",
    "function",
    "variable",
    "property",
    "type",
    "attribute",
    "boolean",
    "constant",
    "punctuation",
    "function.macro",
    "keyword.operator",
    "variable.member",
    "variable.member.deep",
    "unknown.capture",
  ] as const;

  const rng = createSeededRng(0x5eed16e9);
  for (let trial = 0; trial < 200; trial += 1) {
    const lineCount = 1 + rng.nextInt(4);
    const parts: string[] = [];
    for (let line = 0; line < lineCount; line += 1) {
      const lineLength = rng.nextInt(48);
      parts.push("a".repeat(lineLength));
    }
    const separator = trial % 3 === 0 ? "\r\n" : "\n";
    const source = parts.join(separator);
    const captureCount = rng.nextInt(60);
    const captures: MermaidSyntaxCapture[] = [];
    for (let index = 0; index < captureCount; index += 1) {
      const rawA = rng.nextInt(source.length + 1);
      const rawB = rng.nextInt(source.length + 1);
      const startIndex = Math.min(rawA, rawB);
      const endIndex =
        startIndex === rawB && startIndex < source.length && rng.nextInt(4) !== 0
          ? startIndex + 1 + rng.nextInt(Math.min(12, source.length - startIndex))
          : Math.max(rawA, rawB);
      captures.push({
        capture: captureNames[rng.nextInt(captureNames.length)]!,
        startIndex,
        endIndex,
        patternIndex: rng.nextInt(6),
      });
    }

    const actual = projectMermaidSyntaxTokens(source, captures);
    const expected = naiveProjectMermaidSyntaxTokens(source, captures);
    assert.deepEqual(actual, expected, `Mismatch on seeded trial ${trial}`);
  }
});

test("sweep-line projects 20,000 overlapping single-line captures in O(K log K) time", () => {
  const nodeCount = 5_000;
  const segments: string[] = [];
  const captures: MermaidSyntaxCapture[] = [];
  let offset = 0;

  for (let index = 0; index < nodeCount; index += 1) {
    const left = `N${index}`;
    const arrow = "-->";
    const right = `M${index};`;
    const statementStart = offset;
    captures.push({
      capture: "variable",
      startIndex: offset,
      endIndex: offset + left.length,
      patternIndex: 1,
    });
    offset += left.length;
    captures.push({
      capture: "operator",
      startIndex: offset,
      endIndex: offset + arrow.length,
      patternIndex: 2,
    });
    offset += arrow.length;
    captures.push({
      capture: "variable.member",
      startIndex: offset,
      endIndex: offset + right.length - 1,
      patternIndex: 0,
    });
    offset += right.length;
    // Broad overlapping container capture spanning the entire statement.
    captures.push({
      capture: "string",
      startIndex: statementStart,
      endIndex: offset,
      patternIndex: 0,
    });
    segments.push(left, arrow, right);
  }
  const source = segments.join("");
  assert.ok(captures.length === 20_000);
  assert.ok(source.length > 60_000);

  const startedAt = performance.now();
  const packed = projectMermaidSyntaxTokens(source, captures);
  const elapsedMs = performance.now() - startedAt;

  assert.ok(
    elapsedMs < 2_000,
    `Expected O(K log K) projection to complete quickly; took ${elapsedMs.toFixed(1)}ms`,
  );

  const tokens = decode(packed);
  // Each statement emits: variable (N_i), operator (-->), property (M_i), string (;).
  assert.equal(tokens.length, nodeCount * 4);
  let previousEnd = 0;
  for (let index = 0; index < tokens.length; index += 1) {
    const [line, start, length, tokenType] = tokens[index]!;
    assert.equal(line, 0);
    assert.ok(length > 0);
    assert.ok(start >= previousEnd);
    const slot = index % 4;
    assert.equal(
      tokenType,
      slot === 0
        ? "variable"
        : slot === 1
          ? "operator"
          : slot === 2
            ? "property"
            : "string",
    );
    previousEnd = start + length;
  }
  assert.equal(previousEnd, source.length);
});

function createSeededRng(seed: number) {
  let state = seed >>> 0;
  return {
    nextInt(bound: number): number {
      state = (state + 0x6d2b79f5) >>> 0;
      let t = Math.imul(state ^ (state >>> 15), 1 | state);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      const value = ((t ^ (t >>> 14)) >>> 0) / 0x100000000;
      return Math.floor(value * bound);
    },
  };
}

function naiveProjectMermaidSyntaxTokens(
  source: string,
  captures: readonly MermaidSyntaxCapture[],
): Uint32Array {
  const captureMap: Readonly<Record<string, string>> = {
    attribute: "decorator",
    boolean: "enumMember",
    comment: "comment",
    constant: "enumMember",
    function: "function",
    keyword: "keyword",
    namespace: "namespace",
    number: "number",
    operator: "operator",
    property: "property",
    punctuation: "operator",
    string: "string",
    type: "type",
    variable: "variable",
    "function.macro": "macro",
    "keyword.operator": "operator",
    "variable.member": "property",
  };
  const starts = [0];
  for (let index = 0; index < source.length; index += 1) {
    if (source.charCodeAt(index) === 10) starts.push(index + 1);
  }
  const lineFor = (offset: number) => {
    let low = 0;
    let high = starts.length;
    while (low + 1 < high) {
      const mid = Math.floor((low + high) / 2);
      if ((starts[mid] ?? 0) <= offset) low = mid;
      else high = mid;
    }
    return low;
  };
  const typeIndex = (capture: string): number | null => {
    let candidate = capture;
    while (candidate.length > 0) {
      const mapped = captureMap[candidate];
      if (mapped) {
        const index = MERMAID_SYNTAX_TOKEN_TYPES.indexOf(
          mapped as (typeof MERMAID_SYNTAX_TOKEN_TYPES)[number],
        );
        return index < 0 ? null : index;
      }
      const sep = candidate.lastIndexOf(".");
      if (sep < 0) return null;
      candidate = candidate.slice(0, sep);
    }
    return null;
  };

  interface NaiveLineCapture extends MermaidSyntaxCapture {
    readonly end: number;
    readonly line: number;
    readonly start: number;
    readonly tokenType: number;
  }

  const segments: NaiveLineCapture[] = [];
  for (const capture of captures) {
    const tokenType = typeIndex(capture.capture);
    if (tokenType === null) continue;
    const start = Number.isSafeInteger(capture.startIndex)
      ? Math.max(0, Math.min(capture.startIndex, source.length))
      : 0;
    const end = Number.isSafeInteger(capture.endIndex)
      ? Math.max(0, Math.min(capture.endIndex, source.length))
      : 0;
    if (start >= end) continue;
    let current = start;
    while (current < end) {
      const line = lineFor(current);
      const lineStart = starts[line]!;
      const nextLineStart = starts[line + 1];
      let contentEnd =
        nextLineStart === undefined ? source.length : nextLineStart - 1;
      if (contentEnd > lineStart && source.charCodeAt(contentEnd - 1) === 13) {
        contentEnd -= 1;
      }
      const segmentEnd = Math.min(end, contentEnd);
      if (current < segmentEnd) {
        segments.push({
          ...capture,
          end: segmentEnd - lineStart,
          line,
          start: current - lineStart,
          tokenType,
        });
      }
      if (nextLineStart === undefined || nextLineStart <= current) break;
      current = nextLineStart;
    }
  }

  const resolved: NaiveLineCapture[] = [];
  const lines = new Map<number, NaiveLineCapture[]>();
  for (const segment of segments) {
    const line = lines.get(segment.line) ?? [];
    line.push(segment);
    lines.set(segment.line, line);
  }
  const compare = (left: NaiveLineCapture, right: NaiveLineCapture) =>
    left.capture.split(".").length - right.capture.split(".").length ||
    left.patternIndex - right.patternIndex ||
    right.end - right.start - (left.end - left.start) ||
    left.capture.localeCompare(right.capture);
  for (const [line, candidates] of [...lines].sort(([l], [r]) => l - r)) {
    const boundaries = [
      ...new Set(candidates.flatMap(({ start, end }) => [start, end])),
    ].sort((l, r) => l - r);
    for (let index = 0; index + 1 < boundaries.length; index += 1) {
      const start = boundaries[index]!;
      const end = boundaries[index + 1]!;
      if (start >= end) continue;
      const winner = candidates
        .filter((candidate) => candidate.start <= start && candidate.end >= end)
        .sort(compare)
        .at(-1);
      if (!winner) continue;
      const previous = resolved.at(-1);
      if (
        previous &&
        previous.line === line &&
        previous.end === start &&
        previous.tokenType === winner.tokenType
      ) {
        resolved[resolved.length - 1] = { ...previous, end };
      } else {
        resolved.push({ ...winner, line, start, end });
      }
    }
  }

  const packed = new Uint32Array(resolved.length * 5);
  let packedIndex = 0;
  let previousLine = 0;
  let previousStart = 0;
  for (const segment of resolved) {
    const deltaLine = segment.line - previousLine;
    const deltaStart =
      deltaLine === 0 ? segment.start - previousStart : segment.start;
    packed[packedIndex++] = deltaLine;
    packed[packedIndex++] = deltaStart;
    packed[packedIndex++] = segment.end - segment.start;
    packed[packedIndex++] = segment.tokenType;
    packed[packedIndex++] = 0;
    previousLine = segment.line;
    previousStart = segment.start;
  }
  return packed;
}

function decode(data: Uint32Array): [number, number, number, string][] {
  const tokens: [number, number, number, string][] = [];
  let line = 0;
  let start = 0;
  for (let index = 0; index < data.length; index += 5) {
    const deltaLine = data[index] ?? 0;
    line += deltaLine;
    start = deltaLine === 0 ? start + (data[index + 1] ?? 0) : (data[index + 1] ?? 0);
    tokens.push([
      line,
      start,
      data[index + 2] ?? 0,
      MERMAID_SYNTAX_TOKEN_TYPES[data[index + 3] ?? 0] ?? "unknown",
    ]);
  }
  return tokens;
}
