/** UTF-16 source boundaries; locating frontmatter does not parse its YAML. */
export interface MermaidFrontmatter {
  indent: string;
  bodyStart: number;
  bodyEnd: number;
  end: number;
}

const whitespace = /\s/;
const isLineBreak = (char: string | undefined): boolean => char === "\n" || char === "\r";

const lineBreakEnd = (source: string, position: number): number => {
  const char = source[position];
  if (char === "\r") return position + (source[position + 1] === "\n" ? 2 : 1);
  if (char === "\n" && source[position - 1] !== "\r") return position + 1;
  return -1;
};

/**
 * Match Mermaid 12.1.0's greedy opening and lazy closing fences, with CRLF as one break.
 * Source: packages/mermaid/src/diagram-api/regexes.ts at
 * 21f72f07ea22c0af48a3149c550654e80d8e40cb. The public API does not expose this locator.
 */
export function locateMermaidFrontmatter(source: string): MermaidFrontmatter | undefined {
  let cursor = 0;
  while (cursor < source.length && whitespace.test(source[cursor]) && !isLineBreak(source[cursor])) {
    cursor++;
  }
  const indent = source.slice(0, cursor);
  if (!source.startsWith("---", cursor)) return undefined;

  const afterOpeningFence = cursor + 3;
  let firstOpeningEnd = -1;
  let openingWhitespaceEnd = afterOpeningFence;
  while (openingWhitespaceEnd < source.length && whitespace.test(source[openingWhitespaceEnd])) {
    if (firstOpeningEnd === -1) firstOpeningEnd = lineBreakEnd(source, openingWhitespaceEnd);
    openingWhitespaceEnd++;
  }
  if (firstOpeningEnd === -1) return undefined;

  const closingFence = `${indent}---`;
  const closingEnd = (position: number): number => {
    const fenceStart = lineBreakEnd(source, position);
    if (fenceStart === -1 || !source.startsWith(closingFence, fenceStart)) return -1;
    let end = -1;
    for (let cursor = fenceStart + closingFence.length; cursor < source.length && whitespace.test(source[cursor]); cursor++) {
      const breakEnd = lineBreakEnd(source, cursor);
      if (breakEnd !== -1) end = breakEnd;
    }
    return end;
  };

  // Fence suffixes are disjoint whitespace runs, so these passes cannot backtrack quadratically.
  let lastClosingFence = -1;
  for (let position = firstOpeningEnd; position < source.length; position++) {
    if (closingEnd(position) !== -1) lastClosingFence = position;
  }
  if (lastClosingFence === -1) return undefined;

  // Choose the longest opening that still leaves a closing fence, without retaining an index array.
  let bodyStart = firstOpeningEnd;
  const openingLimit = Math.min(openingWhitespaceEnd, lastClosingFence);
  for (let position = firstOpeningEnd; position < openingLimit; position++) {
    const breakEnd = lineBreakEnd(source, position);
    if (breakEnd !== -1 && breakEnd <= lastClosingFence) bodyStart = breakEnd;
  }
  for (let bodyEnd = bodyStart; bodyEnd <= lastClosingFence; bodyEnd++) {
    const end = closingEnd(bodyEnd);
    if (end !== -1) return { indent, bodyStart, bodyEnd, end };
  }
  return undefined;
}
