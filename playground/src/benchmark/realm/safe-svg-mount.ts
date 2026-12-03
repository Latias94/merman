const SVG_NAMESPACE = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE = "http://www.w3.org/1999/xlink";

const NODE_TYPE_ELEMENT = 1;
const NODE_TYPE_TEXT = 3;
const NODE_TYPE_PROCESSING_INSTRUCTION = 7;
const NODE_TYPE_COMMENT = 8;
const NODE_TYPE_DOCUMENT_TYPE = 10;

const ACTIVE_ELEMENTS = new Set([
  "script",
  "iframe",
  "object",
  "embed",
  "applet",
  "form",
  "link",
  "base",
  "meta",
  "template",
  "noscript",
  "audio",
  "video",
  "canvas",
  "animate",
  "discard",
  "mpath",
  "set",
]);

const SVG_ELEMENTS = new Set([
  "a",
  "circle",
  "clippath",
  "defs",
  "desc",
  "ellipse",
  "feblend",
  "fecolormatrix",
  "fecomponenttransfer",
  "fecomposite",
  "feconvolvematrix",
  "fediffuselighting",
  "fedisplacementmap",
  "fedistantlight",
  "fedropshadow",
  "feflood",
  "fefunca",
  "fefuncb",
  "fefuncg",
  "fefuncr",
  "fegaussianblur",
  "feimage",
  "femerge",
  "femergenode",
  "femorphology",
  "feoffset",
  "fepointlight",
  "fespecularlighting",
  "fespotlight",
  "fetile",
  "feturbulence",
  "filter",
  "foreignobject",
  "g",
  "image",
  "line",
  "lineargradient",
  "marker",
  "mask",
  "metadata",
  "path",
  "pattern",
  "polygon",
  "polyline",
  "radialgradient",
  "rect",
  "stop",
  "style",
  "svg",
  "switch",
  "symbol",
  "text",
  "textpath",
  "title",
  "tspan",
  "use",
  "view",
]);

const FOREIGN_OBJECT_LABEL_ELEMENTS = new Set([
  "a",
  "div",
  "span",
  "p",
  "br",
  "b",
  "strong",
  "i",
  "em",
  "s",
  "u",
  "small",
  "sub",
  "sup",
  "code",
  "pre",
  "ul",
  "ol",
  "li",
]);

const FOREIGN_OBJECT_INTERACTIVE_ATTRIBUTES = new Set([
  "autofocus",
  "contenteditable",
  "draggable",
  "tabindex",
]);

const RAW_URL_ATTRIBUTES = new Set([
  "action",
  "background",
  "cite",
  "data",
  "formaction",
  "href",
  "longdesc",
  "manifest",
  "ping",
  "poster",
  "profile",
  "src",
  "usemap",
]);

const SVG_URL_REFERENCE_ATTRIBUTES = new Set([
  "clip-path",
  "color-profile",
  "cursor",
  "fill",
  "filter",
  "marker",
  "marker-end",
  "marker-mid",
  "marker-start",
  "mask",
  "stroke",
]);

const MERMAID_NAVIGATION_SCHEMES = new Set([
  "callto:",
  "cid:",
  "ftp:",
  "ftps:",
  "http:",
  "https:",
  "mailto:",
  "matrix:",
  "sms:",
  "tel:",
  "xmpp:",
]);

const RASTER_DATA_IMAGE_URL =
  /^data:image\/(png|gif|jpe?g|webp);base64,([a-z0-9+/]*={0,2})$/i;
const CSS_HEX_COLOR = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const URL_SCHEME = /^[a-z][a-z0-9+.-]*:/;

/**
 * Parses benchmark SVG markup in an inert document, enforces element,
 * attribute, URL, and CSS safety invariants before DOM attachment, and
 * mounts the adopted SVG root atomically into the presentation host.
 */
export function mountSafeBenchmarkSvg(
  host: HTMLElement,
  svg: string,
): SVGSVGElement {
  if (typeof svg !== "string" || svg.trim().length === 0) {
    throw new Error("Benchmark engine did not return an SVG root element.");
  }

  const ownerDocument = host.ownerDocument;
  const Parser = ownerDocument?.defaultView?.DOMParser ?? globalThis.DOMParser;
  if (!Parser) {
    throw new Error("Benchmark SVG mounting requires DOMParser support.");
  }

  const parser = new Parser();
  // Match Playground's preview parser order so HTML5 namespace and case fixups
  // inside foreignObject labels stay consistent without using innerHTML.
  const parsedRoot =
    parseSvgRootAsHtml(parser, svg) ?? parseSvgRootAsXml(parser, svg);
  if (!parsedRoot) {
    throw new Error("Benchmark engine did not return an SVG root element.");
  }

  validateSafeBenchmarkSvgElement(parsedRoot);
  hardenAnchorElements(parsedRoot);

  const adopted = ownerDocument.importNode(parsedRoot, true);
  if (
    typeof SVGSVGElement !== "undefined" &&
    !(adopted instanceof SVGSVGElement)
  ) {
    throw new Error("Benchmark engine did not return an SVG root element.");
  }

  host.replaceChildren(adopted);
  return adopted as SVGSVGElement;
}

export function validateSafeBenchmarkSvgElement(root: Element): void {
  if (!isSvgRoot(root)) {
    throw new Error("Benchmark engine did not return an SVG root element.");
  }

  const stack: Array<{
    readonly element: Element;
    readonly inForeignObject: boolean;
    readonly parent: Element | null;
  }> = [{ element: root, inForeignObject: false, parent: null }];

  while (stack.length > 0) {
    const current = stack.pop()!;
    const { element, inForeignObject, parent } = current;
    const tagName = element.localName.toLowerCase();

    assertSafeElement(element, tagName, inForeignObject, parent);
    assertSafeAttributes(
      element,
      tagName,
      inForeignObject || tagName === "foreignobject",
    );

    if (tagName === "style") {
      let cssText = "";
      for (const child of Array.from(element.childNodes)) {
        if (child.nodeType !== NODE_TYPE_TEXT) {
          throw new Error("Benchmark SVG style must contain text only.");
        }
        cssText += child.nodeValue ?? "";
      }
      assertSafeCss(cssText);
      continue;
    }

    const childInForeignObject = inForeignObject || tagName === "foreignobject";
    const children = Array.from(element.childNodes);
    for (let index = children.length - 1; index >= 0; index -= 1) {
      const child = children[index];
      if (!child) continue;
      if (
        child.nodeType === NODE_TYPE_PROCESSING_INSTRUCTION ||
        child.nodeType === NODE_TYPE_DOCUMENT_TYPE
      ) {
        throw new Error("Benchmark SVG contains unsupported declarations.");
      }
      if (child.nodeType === NODE_TYPE_ELEMENT) {
        stack.push({
          element: child as Element,
          inForeignObject: childInForeignObject,
          parent: element,
        });
      }
    }
  }
}

function parseSvgRootAsHtml(parser: DOMParser, svg: string): Element | null {
  const html = parser.parseFromString(svg, "text/html");
  if ((html.head?.childNodes.length ?? 0) !== 0) {
    return null;
  }
  const body = html.body;
  if (!body || body.childElementCount !== 1) {
    return null;
  }
  for (const child of Array.from(body.childNodes)) {
    if (
      child.nodeType === NODE_TYPE_ELEMENT ||
      child.nodeType === NODE_TYPE_COMMENT
    ) {
      continue;
    }
    if (
      child.nodeType === NODE_TYPE_TEXT &&
      /^\s*$/u.test(child.nodeValue ?? "")
    ) {
      continue;
    }
    return null;
  }
  const root = body.firstElementChild;
  return isSvgRoot(root) ? root : null;
}

function parseSvgRootAsXml(parser: DOMParser, svg: string): Element | null {
  const xml = parser.parseFromString(svg, "image/svg+xml");
  if (xml.doctype !== null) {
    return null;
  }
  if (xml.querySelector("parsererror")) {
    return null;
  }
  for (const child of Array.from(xml.childNodes)) {
    if (
      child.nodeType === NODE_TYPE_PROCESSING_INSTRUCTION ||
      child.nodeType === NODE_TYPE_DOCUMENT_TYPE
    ) {
      return null;
    }
  }
  const root = xml.documentElement;
  return isSvgRoot(root) ? root : null;
}

function isSvgRoot(root: Element | null): root is Element {
  return (
    root !== null &&
    root.localName.toLowerCase() === "svg" &&
    root.namespaceURI === SVG_NAMESPACE
  );
}

function assertSafeElement(
  element: Element,
  tagName: string,
  inForeignObject: boolean,
  parent: Element | null,
): void {
  if (ACTIVE_ELEMENTS.has(tagName)) {
    throw new Error("Benchmark SVG contains active embedded content.");
  }
  if (inForeignObject) {
    if (!FOREIGN_OBJECT_LABEL_ELEMENTS.has(tagName)) {
      throw new Error(`Benchmark SVG contains unsupported foreignObject content: <${element.localName}>.`);
    }
    return;
  }
  if (element.namespaceURI !== SVG_NAMESPACE) {
    throw new Error("Benchmark SVG contains an unexpected element namespace.");
  }
  if (SVG_ELEMENTS.has(tagName)) {
    return;
  }
  if (isAllowedStepAnimation(element, tagName, parent)) {
    return;
  }
  throw new Error("Benchmark SVG contains unsupported element content.");
}

const STEP_TRANSFORM_ATTRIBUTES = new Set([
  "attributeName",
  "type",
  "values",
  "dur",
  "begin",
  "fill",
  "keyTimes",
  "calcMode",
  "class",
  "id",
]);

const STEP_MOTION_ATTRIBUTES = new Set([
  "id",
  "path",
  "dur",
  "begin",
  "fill",
  "keyPoints",
  "keyTimes",
  "calcMode",
  "rotate",
  "class",
]);

const STEP_SECONDS = /^(\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?s$/u;
const STEP_ID = /^[a-z][a-z0-9_-]*$/iu;
const STEP_PATH = /^\s*[Mm][MmLlHhVvCcSsQqTtAaZz0-9eE+.,\s-]*$/u;

function isAllowedStepAnimation(
  element: Element,
  tagName: string,
  parent: Element | null,
): boolean {
  if (tagName !== "animatemotion" && tagName !== "animatetransform") {
    return false;
  }
  if (!parent || parent.namespaceURI !== SVG_NAMESPACE) {
    return false;
  }
  if (element.childNodes.length !== 0) {
    return false;
  }
  const parentTag = parent.localName.toLowerCase();
  const parentClass = parent.getAttribute("class")?.trim() ?? "";
  const validParent =
    (parentTag === "circle" && parentClass === "edge-step-dot") ||
    (tagName === "animatetransform" &&
      parentTag === "path" &&
      parentClass === "edge-step-highlight");
  if (!validParent) {
    return false;
  }

  const allowedAttrs =
    tagName === "animatetransform"
      ? STEP_TRANSFORM_ATTRIBUTES
      : STEP_MOTION_ATTRIBUTES;
  const values = new Map<string, string>();
  for (const attribute of Array.from(element.attributes)) {
    if (attribute.name === "xmlns" && attribute.value === SVG_NAMESPACE) {
      continue;
    }
    if (
      attribute.name.includes(":") ||
      !allowedAttrs.has(attribute.name) ||
      values.has(attribute.name)
    ) {
      return false;
    }
    values.set(attribute.name, attribute.value);
  }

  if (values.get("fill") !== "remove") {
    return false;
  }
  const dur = parseStepSeconds(values.get("dur"));
  if (dur === null || dur <= 0) {
    return false;
  }
  const id = values.get("id");
  if (id !== undefined && !STEP_ID.test(id)) {
    return false;
  }

  if (tagName === "animatetransform") {
    const begin = values.get("begin");
    return (
      values.get("attributeName") === "transform" &&
      values.get("type") === "scale" &&
      values.get("values") === "1;1" &&
      typeof begin === "string" &&
      isValidStepTransformBegin(begin)
    );
  }

  const path = values.get("path");
  const begin = values.get("begin");
  return (
    typeof path === "string" &&
    STEP_PATH.test(path) &&
    typeof begin === "string" &&
    isValidStepMotionBegin(begin, id)
  );
}

function parseStepSeconds(value: string | undefined): number | null {
  if (!value || !STEP_SECONDS.test(value)) {
    return null;
  }
  const numeric = Number(value.slice(0, -1));
  return Number.isFinite(numeric) && numeric >= 0 ? numeric : null;
}

function isValidStepTransformBegin(begin: string): boolean {
  if (parseStepSeconds(begin) !== null) {
    return true;
  }
  if (!begin.endsWith(".begin")) {
    return false;
  }
  return STEP_ID.test(begin.slice(0, -".begin".length));
}

function isValidStepMotionBegin(begin: string, id: string | undefined): boolean {
  if (parseStepSeconds(begin) !== null) {
    return true;
  }
  if (!id) {
    return false;
  }
  const parts = begin.split(`;${id}.end+`);
  if (parts.length !== 2) {
    return false;
  }
  return (
    parseStepSeconds(parts[0]) !== null && parseStepSeconds(parts[1]) !== null
  );
}

function assertSafeAttributes(
  element: Element,
  tagName: string,
  inForeignObject: boolean,
): void {
  for (const attribute of Array.from(element.attributes)) {
    const rawName = attribute.name.toLowerCase();
    const attrLocal = (attribute.localName || localPart(rawName)).toLowerCase();
    const rawLocal = localPart(rawName);
    const value = attribute.value;

    if (attrLocal.startsWith("on") || rawLocal.startsWith("on")) {
      throw new Error("Benchmark SVG contains event handler attributes.");
    }
    if (attrLocal === "base" || rawLocal === "base") {
      throw new Error("Benchmark SVG contains base URL attributes.");
    }
    if (attrLocal === "srcset" && value.trim().length > 0) {
      throw new Error("Benchmark SVG contains srcset resource references.");
    }
    if (
      inForeignObject &&
      FOREIGN_OBJECT_INTERACTIVE_ATTRIBUTES.has(attrLocal)
    ) {
      throw new Error(
        "Benchmark SVG contains interactive foreignObject attributes.",
      );
    }
    if (tagName === "a") {
      assertSafeAnchorInteractionAttribute(attrLocal, value);
    }
    if (
      RAW_URL_ATTRIBUTES.has(attrLocal) ||
      RAW_URL_ATTRIBUTES.has(rawLocal)
    ) {
      assertSafeUrlAttribute(value, tagName, rawLocal);
    }
    if (
      SVG_URL_REFERENCE_ATTRIBUTES.has(attrLocal) ||
      SVG_URL_REFERENCE_ATTRIBUTES.has(rawLocal)
    ) {
      assertSafeUrlReferences(value, rawLocal);
    }
    if (attrLocal === "style") {
      assertSafeCss(value);
    }
  }
}

function assertSafeAnchorInteractionAttribute(
  name: string,
  value: string,
): void {
  if (name === "download") {
    throw new Error("Benchmark SVG contains unsupported navigation download attributes.");
  }
  if (name === "ping" || name === "attributionsrc") {
    throw new Error("Benchmark SVG contains unsupported navigation tracking attributes.");
  }
  if (name === "target") {
    const trimmed = value.trim();
    if (value !== trimmed) {
      throw new Error("Benchmark SVG contains malformed navigation target attributes.");
    }
    const target = trimmed.toLowerCase();
    if (
      target !== "" &&
      target !== "_self" &&
      target !== "_blank" &&
      target !== "_parent" &&
      target !== "_top"
    ) {
      throw new Error("Benchmark SVG contains unsupported navigation target attributes.");
    }
  }
  if (
    name === "rel" &&
    value
      .toLowerCase()
      .split(/\s+/u)
      .includes("opener")
  ) {
    throw new Error("Benchmark SVG contains unsafe navigation relationship attributes.");
  }
}

function assertSafeUrlAttribute(
  value: string,
  elementName: string,
  attributeName: string,
): void {
  const compact = removeAsciiWhitespaceAndControl(value).toLowerCase();
  const trimmed = value.trim().toLowerCase();

  if (compact.startsWith("#")) {
    return;
  }
  if (elementName === "a" && attributeName === "href") {
    assertSafeAnchorNavigationUrl(value, compact, trimmed);
    return;
  }
  if (compact.startsWith("data:")) {
    if (
      attributeName !== "href" ||
      (elementName !== "image" && elementName !== "feimage")
    ) {
      throw new Error("Benchmark SVG contains unsafe embedded resource references.");
    }
    if (!RASTER_DATA_IMAGE_URL.test(value)) {
      throw new Error("Benchmark SVG contains malformed embedded raster data URL.");
    }
    return;
  }
  throw new Error("Benchmark SVG contains unsafe URL attributes.");
}

function assertSafeAnchorNavigationUrl(
  rawValue: string,
  compact: string,
  trimmed: string,
): void {
  if (
    rawValue !== rawValue.trim() ||
    compact !== rawValue.toLowerCase() ||
    !trimmed
  ) {
    throw new Error("Benchmark SVG contains unsafe navigation URL attributes.");
  }
  if (trimmed.startsWith("//") || trimmed.includes("\\")) {
    throw new Error("Benchmark SVG contains ambient navigation URL attributes.");
  }
  const schemeMatch = URL_SCHEME.exec(trimmed);
  if (!schemeMatch) {
    return;
  }
  const scheme = schemeMatch[0].toLowerCase();
  if (!MERMAID_NAVIGATION_SCHEMES.has(scheme)) {
    throw new Error("Benchmark SVG contains unsafe navigation URL attributes.");
  }
  if (
    scheme === "http:" ||
    scheme === "https:" ||
    scheme === "ftp:" ||
    scheme === "ftps:"
  ) {
    let parsed: URL;
    try {
      parsed = new URL(trimmed);
    } catch {
      throw new Error("Benchmark SVG contains malformed navigation URL attributes.");
    }
    if (!parsed.hostname) {
      throw new Error("Benchmark SVG contains malformed navigation URL attributes.");
    }
  }
}

function assertSafeUrlReferences(value: string, attributeName: string): void {
  const withoutComments = stripCssComments(value);
  const normalized = decodeCssEscapes(withoutComments);
  const lower = normalized.toLowerCase();

  if (
    containsCssFunction(lower, "image-set") ||
    containsCssFunction(lower, "-webkit-image-set") ||
    containsCssFunction(lower, "expression")
  ) {
    throw new Error("Benchmark SVG contains unsafe CSS functions.");
  }

  let cursor = 0;
  let sawUrl = false;

  while (cursor < lower.length) {
    const urlIndex = lower.indexOf("url", cursor);
    if (urlIndex < 0) break;
    cursor = skipWhitespace(lower, urlIndex + 3);
    if (lower[cursor] !== "(") continue;
    sawUrl = true;
    const valueEnd = lower.indexOf(")", cursor + 1);
    if (valueEnd < 0) {
      throw new Error("Benchmark SVG contains malformed URL references.");
    }
    const target = unquoteCssUrl(normalized.slice(cursor + 1, valueEnd));
    assertSafeCssUrl(target);
    cursor = valueEnd + 1;
  }

  if (sawUrl) return;

  const compact = removeAsciiWhitespaceAndControl(normalized).toLowerCase();
  if (!compact || compact === "none") return;
  if (compact.startsWith("#")) {
    if (
      (attributeName === "fill" || attributeName === "stroke") &&
      !CSS_HEX_COLOR.test(compact)
    ) {
      throw new Error("Benchmark SVG contains malformed hexadecimal paint values.");
    }
    return;
  }
  if (
    compact.startsWith("//") ||
    compact.startsWith("/") ||
    URL_SCHEME.test(compact)
  ) {
    assertSafeCssUrl(normalized);
  }
}

function assertSafeCss(css: string): void {
  const withoutComments = stripCssComments(css);
  const normalized = decodeCssEscapes(withoutComments);
  const lower = normalized.toLowerCase();

  if (lower.includes("@import")) {
    throw new Error("Benchmark SVG contains external CSS resource references.");
  }
  if (lower.includes(":host") || lower.includes("::slotted")) {
    throw new Error("Benchmark SVG contains unsafe shadow CSS selectors.");
  }
  if (
    containsCssFunction(lower, "image-set") ||
    containsCssFunction(lower, "-webkit-image-set") ||
    containsCssFunction(lower, "expression")
  ) {
    throw new Error("Benchmark SVG contains unsafe CSS functions.");
  }
  if (containsViewportEscapingCssDeclaration(lower)) {
    throw new Error("Benchmark SVG contains viewport-escaping CSS.");
  }

  let cursor = 0;
  while (cursor < lower.length) {
    const urlIndex = lower.indexOf("url", cursor);
    if (urlIndex < 0) return;
    cursor = skipWhitespace(lower, urlIndex + 3);
    if (lower[cursor] !== "(") continue;
    const valueEnd = lower.indexOf(")", cursor + 1);
    if (valueEnd < 0) {
      throw new Error("Benchmark SVG contains malformed CSS.");
    }
    const target = unquoteCssUrl(normalized.slice(cursor + 1, valueEnd));
    assertSafeCssUrl(target);
    cursor = valueEnd + 1;
  }
}

function assertSafeCssUrl(value: string): void {
  const compact = removeAsciiWhitespaceAndControl(value).toLowerCase();
  if (compact.startsWith("#")) {
    return;
  }
  throw new Error("Benchmark SVG contains unsafe CSS URL references.");
}

function hardenAnchorElements(root: Element): void {
  for (const anchor of Array.from(root.querySelectorAll("a"))) {
    const href =
      anchor.getAttribute("href") ??
      anchor.getAttributeNS(XLINK_NAMESPACE, "href") ??
      anchor.getAttribute("xlink:href");
    if (!href) continue;

    if (href.trimStart().startsWith("#")) {
      anchor.setAttribute("target", "_self");
      continue;
    }

    anchor.setAttribute("target", "_blank");
    const rel = new Set(
      (anchor.getAttribute("rel") ?? "")
        .split(/\s+/u)
        .filter(Boolean)
        .map((token) => token.toLowerCase()),
    );
    rel.add("noopener");
    rel.add("noreferrer");
    anchor.setAttribute("rel", [...rel].join(" "));
  }
}

function unquoteCssUrl(raw: string): string {
  const trimmed = raw.trim();
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    return trimmed.slice(1, -1);
  }
  return trimmed;
}

function stripCssComments(css: string): string {
  let output = "";
  let cursor = 0;
  let quote: '"' | "'" | null = null;
  let identStart: number | null = null;

  while (cursor < css.length) {
    const char = css[cursor]!;
    if (quote !== null) {
      if (char === "\\") {
        const next = css[cursor + 1];
        if (next === undefined) {
          output += char;
          cursor += 1;
          continue;
        }
        if (next === "\r" && css[cursor + 2] === "\n") {
          output += css.slice(cursor, cursor + 3);
          cursor += 3;
          continue;
        }
        output += css.slice(cursor, cursor + 2);
        cursor += 2;
        continue;
      }
      output += char;
      if (char === quote || char === "\n" || char === "\r" || char === "\f") {
        quote = null;
      }
      cursor += 1;
      continue;
    }

    if (char === "\\") {
      const escapeEnd = scanCssEscapeEnd(css, cursor);
      if (escapeEnd !== null) {
        identStart ??= output.length;
        output += css.slice(cursor, escapeEnd);
        cursor = escapeEnd;
        continue;
      }
      identStart = null;
      output += char;
      cursor += 1;
      continue;
    }

    if (char === '"' || char === "'") {
      identStart = null;
      quote = char;
      output += char;
      cursor += 1;
      continue;
    }

    if (char === "/" && css[cursor + 1] === "*") {
      identStart = null;
      const end = css.indexOf("*/", cursor + 2);
      if (end < 0) {
        throw new Error("Benchmark SVG contains malformed CSS comments.");
      }
      output += " ";
      cursor = end + 2;
      continue;
    }

    if (char === "(") {
      const rawIdent = identStart !== null ? output.slice(identStart) : null;
      identStart = null;
      output += "(";
      cursor += 1;
      if (
        rawIdent !== null &&
        decodeCssEscapes(rawIdent).toLowerCase() === "url"
      ) {
        while (cursor < css.length && isWhitespace(css[cursor] ?? "")) {
          output += css[cursor]!;
          cursor += 1;
        }
        if (
          cursor < css.length &&
          css[cursor] !== '"' &&
          css[cursor] !== "'"
        ) {
          while (cursor < css.length) {
            const urlChar = css[cursor]!;
            if (urlChar === "\\") {
              const escapeEnd = scanCssEscapeEnd(css, cursor);
              if (escapeEnd !== null) {
                output += css.slice(cursor, escapeEnd);
                cursor = escapeEnd;
                continue;
              }
              output += urlChar;
              cursor += 1;
              continue;
            }
            output += urlChar;
            cursor += 1;
            if (urlChar === ")") {
              break;
            }
          }
        }
      }
      continue;
    }

    if (isCssIdentOrNonAsciiChar(char)) {
      identStart ??= output.length;
    } else {
      identStart = null;
    }

    output += char;
    cursor += 1;
  }

  return output;
}

function scanCssEscapeEnd(css: string, start: number): number | null {
  const next = css[start + 1];
  if (
    next === undefined ||
    next === "\n" ||
    next === "\r" ||
    next === "\f"
  ) {
    return null;
  }
  if (isHexDigit(next)) {
    let end = start + 1;
    let digits = 0;
    while (end < css.length && digits < 6 && isHexDigit(css[end] ?? "")) {
      end += 1;
      digits += 1;
    }
    if (css[end] === "\r" && css[end + 1] === "\n") {
      end += 2;
    } else if (isWhitespace(css[end] ?? "")) {
      end += 1;
    }
    return end;
  }
  return start + 2;
}

function isCssIdentOrNonAsciiChar(char: string): boolean {
  return isCssIdentifierChar(char) || char.charCodeAt(0) >= 0x80;
}

function decodeCssEscapes(value: string): string {
  let output = "";
  for (let cursor = 0; cursor < value.length; cursor += 1) {
    const char = value[cursor];
    if (char !== "\\") {
      output += char;
      continue;
    }
    const next = value[cursor + 1];
    if (next === undefined) {
      output += "\ufffd";
      continue;
    }
    if (next === "\n" || next === "\r" || next === "\f") {
      cursor += next === "\r" && value[cursor + 2] === "\n" ? 2 : 1;
      continue;
    }
    let hex = "";
    let hexCursor = cursor + 1;
    while (
      hexCursor < value.length &&
      hex.length < 6 &&
      isHexDigit(value[hexCursor] ?? "")
    ) {
      hex += value[hexCursor];
      hexCursor += 1;
    }
    if (hex.length > 0) {
      const codePoint = Number.parseInt(hex, 16);
      const isInvalidCssCodePoint =
        !Number.isFinite(codePoint) ||
        codePoint === 0 ||
        (codePoint >= 0xd800 && codePoint <= 0xdfff) ||
        codePoint > 0x10ffff;
      output += String.fromCodePoint(
        isInvalidCssCodePoint ? 0xfffd : codePoint,
      );
      if (value[hexCursor] === "\r" && value[hexCursor + 1] === "\n") {
        hexCursor += 2;
      } else if (isWhitespace(value[hexCursor] ?? "")) {
        hexCursor += 1;
      }
      cursor = hexCursor - 1;
      continue;
    }
    output += next;
    cursor += 1;
  }
  return output;
}

function containsCssFunction(css: string, name: string): boolean {
  let cursor = 0;
  while (cursor < css.length) {
    const index = css.indexOf(name, cursor);
    if (index < 0) return false;
    const before = index > 0 ? (css[index - 1] ?? "") : "";
    const afterIndex = index + name.length;
    const after = css[afterIndex] ?? "";
    cursor = afterIndex;
    if (
      !isCssIdentifierChar(before) &&
      !isCssIdentifierChar(after) &&
      css[skipWhitespace(css, afterIndex)] === "("
    ) {
      return true;
    }
  }
  return false;
}

function containsViewportEscapingCssDeclaration(css: string): boolean {
  return cssDeclarationBlocks(css).some((block) => {
    if (/(?:^|[;{\s])position\s*:\s*(?:fixed|sticky)\b/.test(block)) {
      return true;
    }
    return (
      /(?:^|[;{\s])position\s*:\s*absolute\b/.test(block) &&
      /(?:^|[;{\s])(?:inset(?:-(?:block|inline)(?:-(?:start|end))?)?|top|right|bottom|left)\s*:/.test(
        block,
      )
    );
  });
}

function cssDeclarationBlocks(css: string): string[] {
  const blocks: string[] = [];
  let cursor = 0;
  while (cursor < css.length) {
    const open = css.indexOf("{", cursor);
    if (open < 0) break;
    const close = css.indexOf("}", open + 1);
    if (close < 0) {
      blocks.push(css.slice(open + 1));
      break;
    }
    blocks.push(css.slice(open + 1, close));
    cursor = close + 1;
  }
  return blocks.length > 0 ? blocks : [css];
}

function removeAsciiWhitespaceAndControl(value: string): string {
  let output = "";
  for (const char of value) {
    const codePoint = char.codePointAt(0) ?? 0;
    if (codePoint > 0x20) {
      output += char;
    }
  }
  return output;
}

function localPart(name: string): string {
  const separator = name.lastIndexOf(":");
  return separator >= 0 ? name.slice(separator + 1) : name;
}

function skipWhitespace(source: string, cursor: number): number {
  while (cursor < source.length && isWhitespace(source[cursor] ?? "")) {
    cursor += 1;
  }
  return cursor;
}

function isWhitespace(char: string): boolean {
  return (
    char === " " ||
    char === "\n" ||
    char === "\r" ||
    char === "\t" ||
    char === "\f"
  );
}

function isHexDigit(char: string): boolean {
  return (
    (char >= "0" && char <= "9") ||
    (char >= "a" && char <= "f") ||
    (char >= "A" && char <= "F")
  );
}

function isCssIdentifierChar(char: string): boolean {
  return (
    (char >= "a" && char <= "z") ||
    (char >= "A" && char <= "Z") ||
    (char >= "0" && char <= "9") ||
    char === "_" ||
    char === "-"
  );
}
