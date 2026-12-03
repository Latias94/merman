export const MERMAID_SYNTAX_TOKEN_TYPES = Object.freeze([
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
  "macro",
  "decorator",
  "enumMember",
] as const);

export const MERMAID_SYNTAX_TOKEN_LEGEND = Object.freeze({
  tokenTypes: MERMAID_SYNTAX_TOKEN_TYPES,
  tokenModifiers: Object.freeze([] as string[]),
});

export interface MermaidSyntaxCapture {
  readonly capture: string;
  readonly endIndex: number;
  readonly patternIndex: number;
  readonly startIndex: number;
}

interface LineCapture {
  readonly capture: string;
  readonly depth: number;
  readonly end: number;
  readonly length: number;
  readonly line: number;
  readonly patternIndex: number;
  readonly start: number;
  readonly tokenType: number;
}

interface IndexedLineCapture extends LineCapture {
  readonly order: number;
}

interface ResolvedSegment {
  end: number;
  readonly line: number;
  readonly start: number;
  readonly tokenType: number;
}

const CAPTURE_TOKEN_TYPE: Readonly<Record<string, string>> = Object.freeze({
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
});

export function projectMermaidSyntaxTokens(
  source: string,
  captures: readonly MermaidSyntaxCapture[],
): Uint32Array {
  const lines = lineStarts(source);
  const segments: LineCapture[] = [];
  for (const capture of captures) {
    appendSplitCapture(source, lines, capture, segments);
  }
  const resolved = resolveOverlaps(segments);
  const packed = new Uint32Array(resolved.length * 5);
  let packedIndex = 0;
  let previousLine = 0;
  let previousStart = 0;

  for (const segment of resolved) {
    const deltaLine = segment.line - previousLine;
    const deltaStart = deltaLine === 0 ? segment.start - previousStart : segment.start;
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

function appendSplitCapture(
  source: string,
  lines: readonly number[],
  capture: MermaidSyntaxCapture,
  segments: LineCapture[],
): void {
  const tokenType = tokenTypeIndex(capture.capture);
  if (tokenType === null) return;
  const start = boundedOffset(capture.startIndex, source.length);
  const end = boundedOffset(capture.endIndex, source.length);
  if (start >= end) return;

  const depth = countCaptureDepth(capture.capture);
  let current = start;
  while (current < end) {
    const line = lineForOffset(lines, current);
    const lineStart = lines[line];
    const nextLineStart = lines[line + 1];
    let contentEnd = nextLineStart === undefined ? source.length : nextLineStart - 1;
    if (contentEnd > lineStart && source.charCodeAt(contentEnd - 1) === 13) {
      contentEnd -= 1;
    }
    const segmentEnd = Math.min(end, contentEnd);
    if (current < segmentEnd) {
      const segStart = current - lineStart;
      const segEnd = segmentEnd - lineStart;
      segments.push({
        capture: capture.capture,
        depth,
        end: segEnd,
        length: segEnd - segStart,
        line,
        patternIndex: capture.patternIndex,
        start: segStart,
        tokenType,
      });
    }
    if (nextLineStart === undefined || nextLineStart <= current) break;
    current = nextLineStart;
  }
}

function resolveOverlaps(segments: readonly LineCapture[]): ResolvedSegment[] {
  const resolved: ResolvedSegment[] = [];
  const lines = new Map<number, IndexedLineCapture[]>();
  for (const segment of segments) {
    if (segment.start >= segment.end) continue;
    let lineCandidates = lines.get(segment.line);
    if (!lineCandidates) {
      lineCandidates = [];
      lines.set(segment.line, lineCandidates);
    }
    lineCandidates.push({
      ...segment,
      order: lineCandidates.length,
    });
  }

  const sortedLines = [...lines.keys()].sort((left, right) => left - right);
  for (const line of sortedLines) {
    const candidates = lines.get(line)!;
    if (candidates.length === 1) {
      const only = candidates[0]!;
      pushResolvedSegment(resolved, line, only.start, only.end, only.tokenType);
      continue;
    }

    const endpoints = new Uint32Array(candidates.length * 2);
    for (let index = 0; index < candidates.length; index += 1) {
      const candidate = candidates[index]!;
      endpoints[index * 2] = candidate.start;
      endpoints[index * 2 + 1] = candidate.end;
    }
    endpoints.sort();

    let uniqueCount = 0;
    for (let index = 0; index < endpoints.length; index += 1) {
      const position = endpoints[index]!;
      if (uniqueCount === 0 || endpoints[uniqueCount - 1] !== position) {
        endpoints[uniqueCount++] = position;
      }
    }

    candidates.sort((left, right) => left.start - right.start);

    const activeHeap: IndexedLineCapture[] = [];
    let startCursor = 0;
    for (let index = 0; index + 1 < uniqueCount; index += 1) {
      const start = endpoints[index]!;
      const end = endpoints[index + 1]!;
      if (start >= end) continue;
      while (
        startCursor < candidates.length &&
        candidates[startCursor]!.start <= start
      ) {
        heapPush(activeHeap, candidates[startCursor]!);
        startCursor += 1;
      }
      while (activeHeap.length > 0 && activeHeap[0]!.end <= start) {
        heapPop(activeHeap);
      }
      const winner = activeHeap[0];
      if (!winner) continue;
      pushResolvedSegment(resolved, line, start, end, winner.tokenType);
    }
  }
  return resolved;
}

function pushResolvedSegment(
  resolved: ResolvedSegment[],
  line: number,
  start: number,
  end: number,
  tokenType: number,
): void {
  const previous = resolved.at(-1);
  if (
    previous &&
    previous.line === line &&
    previous.end === start &&
    previous.tokenType === tokenType
  ) {
    previous.end = end;
  } else {
    resolved.push({ line, start, end, tokenType });
  }
}

function compareCandidatePriority(
  left: IndexedLineCapture,
  right: IndexedLineCapture,
): number {
  return (
    left.depth - right.depth ||
    left.patternIndex - right.patternIndex ||
    right.length - left.length ||
    (left.capture === right.capture
      ? 0
      : left.capture.localeCompare(right.capture)) ||
    left.order - right.order
  );
}

function heapPush(
  heap: IndexedLineCapture[],
  item: IndexedLineCapture,
): void {
  heap.push(item);
  let child = heap.length - 1;
  while (child > 0) {
    const parent = (child - 1) >>> 1;
    if (compareCandidatePriority(heap[child]!, heap[parent]!) <= 0) break;
    const swap = heap[parent]!;
    heap[parent] = heap[child]!;
    heap[child] = swap;
    child = parent;
  }
}

function heapPop(heap: IndexedLineCapture[]): void {
  const last = heap.pop();
  if (heap.length === 0 || last === undefined) return;
  heap[0] = last;
  let parent = 0;
  const length = heap.length;
  while (true) {
    const left = parent * 2 + 1;
    if (left >= length) break;
    const right = left + 1;
    let best = left;
    if (
      right < length &&
      compareCandidatePriority(heap[right]!, heap[left]!) > 0
    ) {
      best = right;
    }
    if (compareCandidatePriority(heap[best]!, heap[parent]!) <= 0) break;
    const swap = heap[parent]!;
    heap[parent] = heap[best]!;
    heap[best] = swap;
    parent = best;
  }
}

function countCaptureDepth(capture: string): number {
  let depth = 1;
  for (let index = 0; index < capture.length; index += 1) {
    if (capture.charCodeAt(index) === 46) depth += 1;
  }
  return depth;
}

function tokenTypeIndex(capture: string): number | null {
  let candidate = capture;
  while (candidate.length > 0) {
    const tokenType = CAPTURE_TOKEN_TYPE[candidate];
    if (tokenType) {
      const index = MERMAID_SYNTAX_TOKEN_TYPES.indexOf(
        tokenType as (typeof MERMAID_SYNTAX_TOKEN_TYPES)[number],
      );
      return index < 0 ? null : index;
    }
    const separator = candidate.lastIndexOf(".");
    if (separator < 0) return null;
    candidate = candidate.slice(0, separator);
  }
  return null;
}

function lineStarts(source: string): number[] {
  const starts = [0];
  for (let index = 0; index < source.length; index += 1) {
    if (source.charCodeAt(index) === 10) starts.push(index + 1);
  }
  return starts;
}

function lineForOffset(lines: readonly number[], offset: number): number {
  let low = 0;
  let high = lines.length;
  while (low + 1 < high) {
    const middle = Math.floor((low + high) / 2);
    if ((lines[middle] ?? 0) <= offset) low = middle;
    else high = middle;
  }
  return low;
}

function boundedOffset(value: number, length: number): number {
  if (!Number.isSafeInteger(value)) return 0;
  return Math.max(0, Math.min(value, length));
}
