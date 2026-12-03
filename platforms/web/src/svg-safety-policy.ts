const ACTIVE_SVG_ELEMENTS = new Set([
  "script",
  "iframe",
  "object",
  "embed",
  "applet",
  "form",
  "link",
  "audio",
  "video",
  "canvas",
  "animate",
  "animatemotion",
  "animatetransform",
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

const SVG_HTML_INTEGRATION_POINTS = new Set(["desc", "foreignobject", "title"]);
const SVG_TAG_NAME = /^[A-Za-z][A-Za-z0-9_.-]*(?::[A-Za-z][A-Za-z0-9_.-]*)?$/u;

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

const MAX_EMBEDDED_IMAGE_BYTES = 16 * 1024 * 1024;
const MAX_TOTAL_EMBEDDED_IMAGE_BYTES = 32 * 1024 * 1024;
const MAX_EMBEDDED_IMAGE_ENCODED_BYTES = 24 * 1024 * 1024;
const MAX_TOTAL_EMBEDDED_IMAGE_ENCODED_BYTES = 44 * 1024 * 1024;
const MAX_EMBEDDED_IMAGE_PIXELS = 16 * 1024 * 1024;
const MAX_TOTAL_EMBEDDED_IMAGE_PIXELS = 32 * 1024 * 1024;
const MAX_SAFE_SVG_SOURCE_CODE_UNITS = 64 * 1024 * 1024;
const MAX_SAFE_SVG_SOURCE_UTF8_BYTES = 64 * 1024 * 1024;
const MAX_SAFE_SVG_ATTRIBUTE_CODE_UNITS = 25 * 1024 * 1024;
const MAX_CSS_SELECTOR_REGISTRATIONS = 16_384;
const PNG_ANIMATION_CHUNKS = new Set(["acTL", "fcTL", "fdAT"]);
const PNG_STATIC_CHUNKS = new Set([
  "IHDR",
  "PLTE",
  "IDAT",
  "IEND",
  "tRNS",
  "cHRM",
  "gAMA",
  "iCCP",
  "sBIT",
  "sRGB",
  "cICP",
  "mDCV",
  "iTXt",
  "tEXt",
  "zTXt",
  "bKGD",
  "hIST",
  "pHYs",
  "sPLT",
  "eXIf",
  "tIME",
]);
const PNG_COMPRESSED_METADATA_CHUNKS = new Set(["iCCP", "zTXt"]);
const RASTER_DATA_IMAGE_URL = /^data:image\/(png|gif|jpe?g|webp);base64,([a-z0-9+/]*={0,2})$/i;
const CSS_HEX_COLOR = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const URL_SCHEME = /^[a-z][a-z0-9+.-]*:/;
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
const FORBIDDEN_CSS_RESOURCE_FUNCTIONS = new Set([
  "image-set",
  "-webkit-image-set",
  "image",
  "src",
  "cross-fade",
  "-webkit-cross-fade",
  "element",
  "-moz-element",
]);
const ALLOWED_STATIC_POSITION_KEYWORDS = new Set([
  "static",
  "relative",
  "initial",
  "inherit",
  "unset",
  "revert",
  "revert-layer",
]);
const VIEWPORT_OFFSET_CSS_PROPERTIES = new Set([
  "inset",
  "inset-area",
  "inset-block",
  "inset-block-start",
  "inset-block-end",
  "inset-inline",
  "inset-inline-start",
  "inset-inline-end",
  "position-area",
  "top",
  "right",
  "bottom",
  "left",
]);
const CSS_RULE_GROUPS = new Set(["container", "layer", "media", "scope", "starting-style", "supports"]);
const CSS_ABSOLUTE = 1;
const CSS_OFFSET = 2;
const CSS_POSITION_INHERITANCE = 4;
const CSS_ABSOLUTE_WITH_OFFSET = CSS_ABSOLUTE | CSS_OFFSET;
const MAX_COMMENT_BRIDGED_KEYWORD_LENGTH = 24;

interface SvgTag {
  kind: "start" | "end";
  name: string;
  attributes: SvgAttribute[];
  end: number;
  selfClosing: boolean;
}

interface SvgAttribute {
  name: string;
  value: string;
}

interface StepElement {
  readonly tag: SvgTag;
  readonly parent: StepElement | undefined;
  readonly root: StepElement | undefined;
  readonly forbiddenStepContainer: boolean;
  readonly children: StepElement[];
  namespace: string;
  previous?: StepElement;
  lastChild?: StepElement;
}

function assertStepAnimations(
  elements: readonly StepElement[],
  ids: ReadonlyMap<string, number>,
  error: (message: string) => Error,
): void {
  const allowed = new Set<StepElement>();
  const fail = () => error("SVG with an invalid Step animation contract.");
  const require = (condition: boolean): void => { if (!condition) throw fail(); };
  const attrs = (node: StepElement, names: readonly string[]): Map<string, string> => {
    require(node.namespace === "http://www.w3.org/2000/svg" && !node.tag.name.includes(":"));
    const values = new Map<string, string>();
    for (const attribute of node.tag.attributes) {
      if (attribute.name === "xmlns" && attribute.value === "http://www.w3.org/2000/svg") continue;
      require(names.includes(attribute.name) && !values.has(attribute.name));
      values.set(attribute.name, decodeXmlEntities(attribute.value));
    }
    return values;
  };
  const get = (values: ReadonlyMap<string, string>, name: string): string => {
    const value = values.get(name);
    if (value === undefined) throw fail();
    return value;
  };
  const number = (value: string): number => {
    require(/^(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(value));
    const result = Number(value);
    require(Number.isFinite(result) && result >= 0);
    return result;
  };
  const seconds = (value: string): number => {
    require(value.endsWith("s"));
    return number(value.slice(0, -1));
  };
  const transform = (node: StepElement, motion: string, duration: string): void => {
    const values = attrs(node, ["attributeName", "type", "values", "dur", "begin", "fill"]);
    require(node.tag.name === "animateTransform" && node.children.length === 0 &&
      get(values, "attributeName") === "transform" && get(values, "type") === "scale" &&
      get(values, "values") === "1;1" && get(values, "dur") === duration &&
      get(values, "begin") === `${motion}.begin` && get(values, "fill") === "remove");
  };
  let commonTiming: readonly [number, number] | undefined;
  for (const dot of elements) {
    if (!dot.tag.attributes.some((attribute) => attribute.name === "class" && decodeXmlEntities(attribute.value) === "edge-step-dot")) continue;
    const dotAttrs = attrs(dot, ["class", "r", "aria-hidden", "transform", "data-step", "fill", "stroke"]);
    require(dot.tag.name === "circle" && get(dotAttrs, "r") === "4" && get(dotAttrs, "aria-hidden") === "true");
    const parent = dot.parent;
    require(parent?.tag.name === "g" && parent.namespace === "http://www.w3.org/2000/svg" &&
      (parent.tag.attributes.find((attribute) => attribute.name === "class")?.value.split(/\s+/).includes("edgePaths") ?? false));
    require(!dot.forbiddenStepContainer);
    const highlight = dot.previous;
    if (!highlight) throw fail();
    const highlightAttrs = attrs(highlight, ["class", "aria-hidden", "d", "fill", "stroke", "stroke-width", "stroke-linecap", "stroke-opacity", "pointer-events", "transform", "data-step"]);
    require(highlight.tag.name === "path" && get(highlightAttrs, "class") === "edge-step-highlight" &&
      get(highlightAttrs, "aria-hidden") === "true" && get(highlightAttrs, "fill") === "none" &&
      get(highlightAttrs, "stroke-width") === "4" && get(highlightAttrs, "stroke-linecap") === "round" &&
      get(highlightAttrs, "stroke-opacity") === "0.6" && get(highlightAttrs, "pointer-events") === "none");
    const edge = highlight.previous;
    require(edge?.tag.name === "path" && edge.namespace === "http://www.w3.org/2000/svg" &&
      edge.tag.attributes.some((attribute) => attribute.name === "data-edge" && attribute.value === "true") &&
      edge.tag.attributes.some((attribute) => attribute.name === "id" && attribute.value !== ""));
    const step = number(get(dotAttrs, "data-step"));
    require(step > 0 && Number.isInteger(step) && get(highlightAttrs, "data-step") === get(dotAttrs, "data-step"));
    require(dot.children.length === 2 && highlight.children.length === 1);
    const motion = dot.children[0];
    const dotTransform = dot.children[1];
    const highlightTransform = highlight.children[0];
    if (!motion || !dotTransform || !highlightTransform) throw fail();
    const motionAttrs = attrs(motion, ["id", "path", "dur", "begin", "fill"]);
    const motionId = get(motionAttrs, "id");
    require(motion.tag.name === "animateMotion" && motion.children.length === 0 &&
      /^[a-z][a-z0-9_-]*$/i.test(motionId) && ids.get(motionId) === 1 && get(motionAttrs, "fill") === "remove");
    const idStart = motionId.lastIndexOf("-") + 1;
    const prefix = motionId.slice(0, idStart);
    const edgeId = decodeXmlEntities(edge?.tag.attributes.find((attribute) => attribute.name === "id")?.value ?? "");
    require(edgeId.startsWith(prefix));
    const originalEdgeId = edgeId.slice(prefix.length);
    const encoded = Array.from(`${originalEdgeId}-step`, (character) => /^[a-z0-9]$/i.test(character) ? character : `_${character.codePointAt(0)?.toString(16)}_`).join("");
    require(motionId === `${prefix}step_${encoded}`);
    const rootId = dot.root?.tag.attributes.find((attribute) => attribute.name === "id")?.value;
    require(rootId !== undefined && edgeId.startsWith(`${decodeXmlEntities(rootId ?? "")}-`));
    require(ids.get(edgeId) === 1 && ids.get(decodeXmlEntities(rootId ?? "")) === 1);
    const durationText = get(motionAttrs, "dur");
    const duration = seconds(durationText);
    require(duration > 0);
    const timing = get(motionAttrs, "begin").split(`;${motionId}.end+`);
    require(timing.length === 2);
    const begin = seconds(timing[0] ?? "");
    const gap = seconds(timing[1] ?? "");
    const count = gap / duration + 1;
    const countTolerance = 4 * Number.EPSILON * count;
    require(begin === (step - 1) * duration && Number.isFinite(count) && Number.isFinite(gap + duration) &&
      gap >= begin && Math.abs(count - Math.round(count)) <= countTolerance);
    if (commonTiming) require(commonTiming[0] === duration && commonTiming[1] === gap);
    commonTiming = [duration, gap];
    const path = get(motionAttrs, "path");
    const parked = get(dotAttrs, "transform");
    require(get(highlightAttrs, "d") === path && get(highlightAttrs, "transform") === parked);
    require(isFiniteStepPath(path, parked));
    if (dotAttrs.has("fill")) require(get(dotAttrs, "stroke") === "none" && get(dotAttrs, "fill") === get(highlightAttrs, "stroke"));
    else require(!dotAttrs.has("stroke") && get(highlightAttrs, "stroke") === "currentColor");
    transform(dotTransform, motionId, durationText);
    transform(highlightTransform, motionId, durationText);
    for (const node of [dot, highlight, motion, dotTransform, highlightTransform]) allowed.add(node);
  }
  for (const node of elements) require(allowed.has(node));
}

function isFiniteStepPath(path: string, parked: string): boolean {
  const token = /[MmLlHhVvCcSsQqTtAaZz]|[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?/g;
  const arities: Readonly<Record<string, number>> = { m: 2, l: 2, h: 1, v: 1, c: 6, s: 4, q: 4, t: 2, a: 7, z: 0 };
  let cursor = 0;
  let command = "";
  let count = 0;
  let start: number[] = [];
  for (const match of path.matchAll(token)) {
    const separator = path.slice(cursor, match.index);
    if (!/^\s*(?:,\s*)?$/.test(separator)) return false;
    const value = match[0];
    cursor = match.index + value.length;
    if (/^[a-z]$/i.test(value)) {
      if (separator.includes(",")) return false;
      const arity = arities[command];
      if (command && (arity === undefined || (arity > 0 && (count === 0 || count % arity !== 0)))) return false;
      if (!command && value.toLowerCase() !== "m") return false;
      command = value.toLowerCase();
      count = 0;
    } else {
      if (count === 0 && separator.includes(",")) return false;
      const arity = arities[command];
      const numeric = Number(value);
      if (!arity || !Number.isFinite(numeric)) return false;
      if (start.length < 2) start.push(numeric);
      if (command === "a" && ((count % 7 < 2 && numeric < 0) || ((count % 7 === 3 || count % 7 === 4) && numeric !== 0 && numeric !== 1))) return false;
      count += 1;
    }
  }
  const arity = arities[command];
  if (start.length !== 2 || !/^\s*$/.test(path.slice(cursor)) || arity === undefined || (arity > 0 && (count === 0 || count % arity !== 0))) return false;
  if (parked === "scale(0)") return true;
  const translation = /^translate\(([^,]+),([^,)]+)\) scale\(0\)$/.exec(parked);
  const numeric = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;
  return translation !== null && numeric.test(translation[1] ?? "") && numeric.test(translation[2] ?? "") && Number(translation[1]) === start[0] && Number(translation[2]) === start[1];
}

interface SvgSafetyPolicy {
  readonly anchorNavigation: "fragment-only" | "mermaid-compatible";
}

export interface SvgSafetyInspection {
  readonly hasFragmentReferences: boolean;
}

const SELF_CONTAINED_SVG_POLICY: SvgSafetyPolicy = Object.freeze({
  anchorNavigation: "fragment-only",
});

const NAVIGABLE_SVG_POLICY: SvgSafetyPolicy = Object.freeze({
  anchorNavigation: "mermaid-compatible",
});

export function assertSelfContainedSvgWithMessagePrefix(
  svg: string,
  messagePrefix: string,
): SvgSafetyInspection {
  const scanner = new SvgSafetyScanner(svg, messagePrefix, SELF_CONTAINED_SVG_POLICY);
  return scanner.assertSafe();
}

export function assertNavigableSvgWithMessagePrefix(
  svg: string,
  messagePrefix: string,
): SvgSafetyInspection {
  const scanner = new SvgSafetyScanner(svg, messagePrefix, NAVIGABLE_SVG_POLICY);
  return scanner.assertSafe();
}

class SvgSafetyScanner {
  private cursor = 0;
  private sawRoot = false;
  private rootDepth = 0;
  private rootClosedAt: number | null = null;
  private foreignObjectDepth = 0;
  private canSkipCdata = false;
  private enteredHtmlIntegration = false;
  private embeddedImageEncodedBytes = 0;
  private embeddedImageBytes = 0;
  private embeddedImagePixels = 0;
  private hasFragmentReferences = false;
  private viewportCss = 0;
  private cssSelectorRegistrations = 0;
  private sawXmlId = false;
  private readonly absoluteSelectors = new CssPositionSelectors();
  private readonly offsetSelectors = new CssPositionSelectors();
  private readonly inlinePositions: { tag: SvgTag; css: number }[] = [];
  private readonly elementStack: string[] = [];
  private readonly stepElements: StepElement[] = [];
  private readonly stepStack: StepElement[] = [];
  private readonly svgIds = new Map<string, number>();
  private readonly inspectSteps: boolean;

  constructor(
    private readonly source: string,
    private readonly messagePrefix: string,
    private readonly policy: SvgSafetyPolicy,
  ) {
    this.inspectSteps = source.includes("edge-step-");
  }

  assertSafe(): SvgSafetyInspection {
    if (
      this.source.length > MAX_SAFE_SVG_SOURCE_CODE_UNITS ||
      !utf8LengthAtMost(this.source, MAX_SAFE_SVG_SOURCE_UTF8_BYTES)
    ) {
      throw this.error("SVG output exceeds the source byte limit.");
    }
    while (this.cursor < this.source.length) {
      const tag = this.nextTag();
      if (!tag) {
        break;
      }
      if (this.rootClosedAt !== null) {
        throw this.error("malformed SVG output.");
      }
      const tagName = tag.name.toLowerCase();
      const elementName = localName(tagName);
      if (tag.kind === "end") {
        if (!this.sawRoot || this.elementStack.length === 0) {
          throw this.error("malformed SVG output.");
        }
        if (this.elementStack.pop() !== tagName) {
          throw this.error("malformed SVG output.");
        }
        this.stepStack.pop();
        if (elementName === "foreignobject" && this.foreignObjectDepth > 0) {
          this.foreignObjectDepth -= 1;
        }
        this.rootDepth = this.elementStack.length;
        if (this.rootDepth === 0) {
          this.rootClosedAt = tag.end;
        }
        continue;
      }

      const parentName = this.elementStack[this.elementStack.length - 1];
      const inForeignObject = this.foreignObjectDepth > 0;
      if (!this.sawRoot) {
        this.sawRoot = true;
        if (elementName !== "svg") {
          throw this.error("non-SVG output.");
        }
        this.canSkipCdata = tagName === "svg";
      }
      if (
        inForeignObject ||
        SVG_HTML_INTEGRATION_POINTS.has(localName(parentName ?? "")) ||
        (tag.selfClosing && SVG_HTML_INTEGRATION_POINTS.has(elementName))
      ) {
        // HTML can keep label elements open beyond the scanner's matching end tags.
        this.enteredHtmlIntegration = true;
        this.canSkipCdata = false;
      }
      if (!tag.selfClosing) {
        this.elementStack.push(tagName);
        this.rootDepth = this.elementStack.length;
      } else if (this.rootDepth === 0) {
        this.rootClosedAt = tag.end;
      }
      this.assertSafeElementName(elementName, inForeignObject);
      const inlinePosition = this.assertSafeAttributes(
        elementName,
        tag.attributes,
        inForeignObject || elementName === "foreignobject",
      );
      if (inlinePosition !== 0) {
        this.viewportCss |= inlinePosition;
        this.inlinePositions.push({ tag, css: inlinePosition });
      }
      if (this.inspectSteps) {
        const parent = this.stepStack[this.stepStack.length - 1];
        const fact: StepElement = {
          tag,
          parent,
          root: parent?.root ?? parent,
          forbiddenStepContainer: (parent?.forbiddenStepContainer ?? false) ||
            (parent !== undefined && (elementName === "svg" || elementName === "foreignobject")),
          children: [],
          namespace: parent?.namespace ?? "http://www.w3.org/2000/svg",
        };
        for (const attribute of tag.attributes) {
          if (attribute.name === "xmlns") fact.namespace = decodeXmlEntities(attribute.value);
          if (attribute.name === "id") {
            const id = decodeXmlEntities(attribute.value);
            this.svgIds.set(id, (this.svgIds.get(id) ?? 0) + 1);
          }
        }
        const stepClass = tag.attributes.find((attribute) => attribute.name === "class")?.value;
        if (parent) {
          if (stepClass === "edge-step-dot" || stepClass === "edge-step-highlight") fact.previous = parent.lastChild;
          const parentClass = parent.tag.attributes.find((attribute) => attribute.name === "class")?.value;
          if (parentClass === "edge-step-dot" || parentClass === "edge-step-highlight" || parent.tag.name === "animateMotion" || parent.tag.name === "animateTransform") parent.children.push(fact);
          parent.lastChild = fact;
        }
        if (stepClass === "edge-step-dot" || stepClass === "edge-step-highlight" || elementName === "animatemotion" || elementName === "animatetransform") this.stepElements.push(fact);
        if (!tag.selfClosing) this.stepStack.push(fact);
      }

      if (elementName === "foreignobject" && !tag.selfClosing) {
        this.foreignObjectDepth += 1;
      }

      if (elementName === "style") {
        if (tag.selfClosing) {
          if (
            !this.canSkipCdata &&
            !(tag.name.includes(":") && !this.enteredHtmlIntegration)
          ) {
            // Outside direct SVG foreign content (HTML integration points or after
            // self-closing HTML descendants), HTML5 ignores `/` on `<style/>` and
            // enters RAWTEXT mode, executing following markup as unvalidated CSS.
            // Namespace-prefixed `<s:style/>` before any HTML integration point is
            // produced by XMLSerializer for empty XML `<s:style></s:style>` elements
            // and never enters HTML5 RAWTEXT mode.
            throw this.error("SVG style must contain text only.");
          }
        } else {
          const styleEnd = this.source.indexOf("<", tag.end);
          if (styleEnd < 0) {
            throw this.error("malformed SVG output.");
          }
          // Qualified names must match as written. Unprefixed HTML names ignore ASCII case.
          const closingPrefix = `</${tag.name}`;
          const matchesClosingPrefix = tag.name.includes(":")
            ? this.source.startsWith(closingPrefix, styleEnd)
            : matchesAsciiCaseInsensitive(this.source, styleEnd, closingPrefix.toLowerCase());
          if (
            !matchesClosingPrefix ||
            this.source[skipWhitespace(this.source, styleEnd + closingPrefix.length)] !== ">"
          ) {
            throw this.error("SVG style must contain text only.");
          }
          this.assertSafeCss(this.source.slice(tag.end, styleEnd), "style-element");
          this.cursor = styleEnd;
        }
      }
    }

    if (!this.sawRoot) {
      throw this.error("non-SVG output.");
    }
    if (this.rootClosedAt === null || this.rootDepth !== 0 || this.elementStack.length !== 0) {
      throw this.error("malformed SVG output.");
    }
    this.assertOnlyIgnorableRootTail(this.rootClosedAt);
    if (this.foreignObjectDepth !== 0) {
      throw this.error("malformed SVG output.");
    }
    this.assertSafeViewportCss();
    assertStepAnimations(this.stepElements, this.svgIds, (message) => this.error(message));
    return Object.freeze({ hasFragmentReferences: this.hasFragmentReferences });
  }

  private nextTag(): SvgTag | null {
    while (true) {
      const start = this.source.indexOf("<", this.cursor);
      const container = this.stepStack[this.stepStack.length - 1];
      const containerClass = container?.tag.attributes.find((attribute) => attribute.name === "class")?.value;
      const inStep = container && (container.tag.name === "animateMotion" || container.tag.name === "animateTransform" || containerClass === "edge-step-dot" || containerClass === "edge-step-highlight");
      if (inStep &&
        !isOnlyWhitespace(this.source.slice(this.cursor, start < 0 ? this.source.length : start))) {
        throw this.error("SVG with an invalid Step animation contract.");
      }
      if (start < 0) {
        this.cursor = this.source.length;
        return null;
      }
      if (!this.sawRoot && !isOnlyWhitespace(this.source.slice(this.cursor, start))) {
        throw this.error("non-SVG output.");
      }

      if (this.source.startsWith("<!--", start)) {
        this.cursor = this.consumeComment(start);
        continue;
      }
      if (this.source.startsWith("<?", start)) {
        throw this.error("SVG with unsupported processing instructions.");
      }
      if (this.source.startsWith("<![CDATA[", start)) {
        if (inStep) throw this.error("SVG with an invalid Step animation contract.");
        if (!this.canSkipCdata || this.rootDepth === 0) {
          throw this.error("SVG with CDATA outside unambiguous SVG content.");
        }
        const end = this.source.indexOf("]]>", start + 9);
        if (end < 0) throw this.error("malformed SVG output.");
        this.cursor = end + 3;
        continue;
      }
      if (this.source.startsWith("<!", start)) {
        throw this.error("SVG with unsupported declarations.");
      }

      const tag = this.parseTag(start);
      this.cursor = tag.end;
      return tag;
    }
  }

  private parseTag(start: number): SvgTag {
    let cursor = start + 1;
    let kind: SvgTag["kind"] = "start";
    if (this.source[cursor] === "/") {
      kind = "end";
      cursor += 1;
    }

    const nameStart = cursor;
    while (cursor < this.source.length && !isNameTerminator(this.source[cursor] ?? "")) {
      cursor += 1;
    }
    const name = this.source.slice(nameStart, cursor);
    // Admit names that both the HTML tokenizer and XML qualified-name grammar recognize.
    if (!SVG_TAG_NAME.test(name)) {
      throw this.error("malformed SVG output.");
    }

    const attributes: SvgAttribute[] = [];
    while (cursor < this.source.length) {
      cursor = skipWhitespace(this.source, cursor);
      const char = this.source[cursor];
      if (char === ">") {
        return { kind, name, attributes, end: cursor + 1, selfClosing: false };
      }
      if (char === "/" && this.source[cursor + 1] === ">") {
        return { kind, name, attributes, end: cursor + 2, selfClosing: true };
      }
      if (kind === "end") {
        throw this.error("malformed SVG output.");
      }

      const attributeStart = cursor;
      while (
        cursor < this.source.length &&
        !isAttributeNameTerminator(this.source[cursor] ?? "")
      ) {
        cursor += 1;
      }
      const attributeName = this.source.slice(attributeStart, cursor);
      if (!attributeName) {
        throw this.error("malformed SVG output.");
      }

      cursor = skipWhitespace(this.source, cursor);
      let value = "";
      if (this.source[cursor] === "=") {
        cursor += 1;
        cursor = skipWhitespace(this.source, cursor);
        const quote = this.source[cursor];
        if (quote === '"' || quote === "'") {
          const valueStart = cursor + 1;
          const valueEnd = this.source.indexOf(quote, valueStart);
          if (valueEnd < 0) {
            throw this.error("malformed SVG output.");
          }
          value = this.source.slice(valueStart, valueEnd);
          cursor = valueEnd + 1;
        } else {
          const valueStart = cursor;
          while (
            cursor < this.source.length &&
            !isUnquotedValueTerminator(this.source[cursor] ?? "")
          ) {
            cursor += 1;
          }
          value = this.source.slice(valueStart, cursor);
        }
      }
      attributes.push({ name: attributeName, value });
    }

    throw this.error("malformed SVG output.");
  }

  private assertSafeElementName(name: string, inForeignObject: boolean): void {
    if (ACTIVE_SVG_ELEMENTS.has(name) && !(this.inspectSteps && !inForeignObject && (name === "animatemotion" || name === "animatetransform"))) {
      throw this.error("SVG with active embedded content.");
    }
    if (inForeignObject) {
      if (!FOREIGN_OBJECT_LABEL_ELEMENTS.has(name)) {
        throw this.error("SVG with unsupported foreignObject content.");
      }
      return;
    }
    if (!SVG_ELEMENTS.has(name) && name !== "animatemotion" && name !== "animatetransform") {
      throw this.error("SVG with unsupported element content.");
    }
  }

  private assertSafeAttributes(
    elementName: string,
    attributes: SvgAttribute[],
    inForeignObject: boolean,
  ): number {
    let inlinePosition = 0;
    for (const attribute of attributes) {
      if (attribute.value.length > MAX_SAFE_SVG_ATTRIBUTE_CODE_UNITS) {
        throw this.error("SVG attribute exceeds the raw value limit.");
      }
      const name = attribute.name.toLowerCase();
      this.sawXmlId ||= name === "xml:id";
      const nameWithoutNamespace = localName(name);
      const value = decodeXmlEntities(attribute.value);
      if (nameWithoutNamespace.startsWith("on")) {
        throw this.error("SVG with event handler attributes.");
      }
      if (elementName === "a") {
        this.assertSafeAnchorInteractionAttribute(nameWithoutNamespace, value);
      }
      if (nameWithoutNamespace === "base") {
        throw this.error("SVG with base URL attributes.");
      }
      if (nameWithoutNamespace === "srcset") {
        this.assertSafeSrcset(value);
      }
      if (RAW_URL_ATTRIBUTES.has(nameWithoutNamespace)) {
        this.assertSafeUrl(attribute.value, "attribute", elementName, nameWithoutNamespace);
      }
      if (SVG_URL_REFERENCE_ATTRIBUTES.has(nameWithoutNamespace)) {
        this.assertSafeUrlReferences(value, nameWithoutNamespace);
      }
      if (nameWithoutNamespace === "style") {
        inlinePosition |= this.assertSafeCss(value, "style-attribute");
      }
      if (
        inForeignObject &&
        FOREIGN_OBJECT_INTERACTIVE_ATTRIBUTES.has(nameWithoutNamespace)
      ) {
        throw this.error("SVG with interactive foreignObject attributes.");
      }
    }
    return inlinePosition;
  }

  private assertSafeAnchorInteractionAttribute(name: string, value: string): void {
    if (name === "download") {
      throw this.error("SVG with unsupported navigation download attributes.");
    }
    if (name === "ping" || name === "attributionsrc") {
      throw this.error("SVG with unsupported navigation tracking attributes.");
    }
    if (name === "target") {
      const trimmedTarget = value.trim();
      if (value !== trimmedTarget) {
        throw this.error("SVG with malformed navigation target attributes.");
      }
      const target = trimmedTarget.toLowerCase();
      const allowedTarget =
        target === "" ||
        (this.policy.anchorNavigation === "mermaid-compatible" &&
          (target === "_self" ||
            target === "_blank" ||
            target === "_parent" ||
            target === "_top"));
      if (!allowedTarget) {
        throw this.error("SVG with unsupported navigation target attributes.");
      }
    }
    if (
      name === "rel" &&
      value
        .toLowerCase()
        .split(/\s+/u)
        .includes("opener")
    ) {
      throw this.error("SVG with unsafe navigation relationship attributes.");
    }
  }

  private assertSafeUrl(
    value: string,
    source: "attribute" | "css",
    elementName?: string,
    attributeName?: string,
  ): void {
    const normalized = source === "attribute" ? decodeXmlEntities(value) : value;
    const decoded = normalized;
    const compact = removeAsciiWhitespaceAndControl(normalized).toLowerCase();
    const trimmed = normalized.trim().toLowerCase();
    if (compact.startsWith("#")) {
      this.hasFragmentReferences = true;
      return;
    }
    if (
      source === "attribute" &&
      elementName === "a" &&
      attributeName === "href" &&
      this.policy.anchorNavigation === "mermaid-compatible"
    ) {
      this.assertSafeAnchorNavigationUrl(value, decoded, normalized, compact, trimmed);
      return;
    }
    if (compact.startsWith("data:")) {
      if (
        source !== "attribute" ||
        attributeName !== "href" ||
        (elementName !== "image" && elementName !== "feimage")
      ) {
        throw this.error("SVG with unsafe embedded resource references.");
      }
      this.assertSafeEmbeddedRasterDataUrl(normalized);
      return;
    }
    if (containsCharacterReference(normalized)) {
      throw this.error(
        source === "css"
          ? "SVG with unsafe CSS character references."
          : "SVG with unsafe URL character references.",
      );
    }
    if (
      trimmed.startsWith("http://") ||
      trimmed.startsWith("https://") ||
      trimmed.startsWith("//") ||
      !URL_SCHEME.test(compact)
    ) {
      throw this.error(
        source === "css"
          ? "SVG with external CSS resource references."
          : "SVG with external resource references.",
      );
    }
    throw this.error(
      source === "css"
        ? "SVG with unsafe CSS URL references."
        : "SVG with unsafe URL attributes.",
    );
  }

  private assertSafeAnchorNavigationUrl(
    rawValue: string,
    decodedValue: string,
    normalized: string,
    compact: string,
    trimmed: string,
  ): void {
    // Navigation URLs are intentionally stricter than ordinary URL parsing:
    // whitespace, CSS escapes, and character references must not be able to
    // disguise the scheme or turn a relative URL into an ambient navigation.
    if (
      decodedValue !== normalized ||
      containsCharacterReference(rawValue.replace(/&(?:amp|AMP);/g, "")) ||
      normalized !== normalized.trim() ||
      compact !== normalized.toLowerCase()
    ) {
      throw this.error("SVG with unsafe navigation URL attributes.");
    }
    if (!trimmed) {
      throw this.error("SVG with malformed navigation URL attributes.");
    }
    if (trimmed.startsWith("//") || trimmed.includes("\\")) {
      throw this.error("SVG with ambient navigation URL attributes.");
    }

    const schemeMatch = URL_SCHEME.exec(trimmed);
    if (!schemeMatch) {
      return;
    }

    const scheme = schemeMatch[0].toLowerCase();
    if (!MERMAID_NAVIGATION_SCHEMES.has(scheme)) {
      throw this.error("SVG with unsafe navigation URL attributes.");
    }

    if (scheme !== "http:" && scheme !== "https:" && scheme !== "ftp:" && scheme !== "ftps:") {
      return;
    }

    let parsed: URL;
    try {
      parsed = new URL(trimmed);
    } catch {
      throw this.error("SVG with malformed navigation URL attributes.");
    }
    if (!parsed.hostname) {
      throw this.error("SVG with malformed navigation URL attributes.");
    }
  }

  private assertSafeEmbeddedRasterDataUrl(value: string): void {
    const parsed = parseRasterDataUrl(value);
    if (!parsed) {
      throw this.error("SVG with malformed embedded raster data URL.");
    }
    if (parsed.encodedBytes > MAX_EMBEDDED_IMAGE_ENCODED_BYTES) {
      throw this.error("SVG embedded raster exceeds the per-image encoded byte limit.");
    }
    if (
      parsed.encodedBytes >
      MAX_TOTAL_EMBEDDED_IMAGE_ENCODED_BYTES - this.embeddedImageEncodedBytes
    ) {
      throw this.error("SVG embedded rasters exceed the aggregate encoded byte limit.");
    }
    if (parsed.decodedBytes > MAX_EMBEDDED_IMAGE_BYTES) {
      throw this.error("SVG embedded raster exceeds the per-image byte limit.");
    }
    if (parsed.decodedBytes > MAX_TOTAL_EMBEDDED_IMAGE_BYTES - this.embeddedImageBytes) {
      throw this.error("SVG embedded rasters exceed the aggregate byte limit.");
    }

    const bytes = decodeBase64(parsed.payload, parsed.decodedBytes);
    if (!bytes) {
      throw this.error("SVG with malformed embedded raster data URL.");
    }
    const inspected = inspectRasterImage(bytes);
    if (!inspected) {
      throw this.error("SVG with malformed embedded raster image.");
    }
    if (inspected.format !== parsed.declaredFormat) {
      throw this.error("SVG embedded raster MIME type does not match its file format.");
    }
    if (inspected.animated) {
      throw this.error("SVG with animated or multi-frame embedded raster image.");
    }
    if (
      inspected.width > Math.floor(MAX_EMBEDDED_IMAGE_PIXELS / inspected.height)
    ) {
      throw this.error("SVG embedded raster exceeds the per-image pixel limit.");
    }
    const pixels = inspected.width * inspected.height;
    if (pixels > MAX_TOTAL_EMBEDDED_IMAGE_PIXELS - this.embeddedImagePixels) {
      throw this.error("SVG embedded rasters exceed the aggregate pixel limit.");
    }

    this.embeddedImageEncodedBytes += parsed.encodedBytes;
    this.embeddedImageBytes += parsed.decodedBytes;
    this.embeddedImagePixels += pixels;
  }

  private assertSafeSrcset(value: string): void {
    if (value.trim().length === 0) {
      return;
    }
    throw this.error("SVG with srcset resource references.");
  }

  private assertSafeCss(
    css: string,
    sourceKind: "style-element" | "style-attribute",
  ): number {
    if (sourceKind === "style-element") {
      const decoded = decodeXmlEntities(css);
      this.assertSafeCssStream(decoded, "style-element", true);
      if (decoded !== css) {
        // HTML parses <style> as raw text while XML decodes character references.
        // Inspect the raw text too so entities cannot hide live CSS inside a
        // synthesized string or comment under XML while executing under HTML.
        this.assertSafeCssStream(css, "style-element", false);
      }
      return 0;
    }
    return this.assertSafeCssStream(css, "style-attribute", true);
  }

  private assertSafeCssStream(
    rawSource: string,
    mode: "style-element" | "style-attribute",
    checkCharacterReferences: boolean,
  ): number {
    const onMalformed = (): never => {
      throw this.error("malformed SVG CSS.");
    };
    const onBadUrl = (prefix: string): never => {
      const compact = removeAsciiWhitespaceAndControl(prefix).toLowerCase();
      if (URL_SCHEME.test(compact)) {
        this.assertSafeUrl(prefix, "css");
      }
      return onMalformed();
    };
    const source = preprocessCssInput(rawSource);
    const tokenized = tokenizeCss(source, onMalformed, onBadUrl);

    if (checkCharacterReferences) {
      this.assertNoCssCharacterReferences(source, tokenized);
    }

    this.inspectCssTokenHazards(source, tokenized.tokens, onMalformed);
    return this.inspectCssBlocksAndDeclarations(tokenized.tokens, mode, onMalformed);
  }

  private assertNoCssCharacterReferences(
    source: string,
    tokenized: TokenizedCss,
  ): void {
    // Scan the entire decoded CSS string — including comment bodies — so HTML5
    // entities such as `&ast;` cannot break out of CSS comments at parse time.
    if (containsCharacterReference(source)) {
      throw this.error("SVG with unsafe CSS character references.");
    }
    for (const value of tokenized.escapedValues) {
      if (containsCharacterReference(value)) {
        throw this.error("SVG with unsafe CSS character references.");
      }
    }
  }

  private inspectCssTokenHazards(
    source: string,
    tokens: readonly CssToken[],
    onMalformed: () => never,
  ): void {
    for (let index = 0; index < tokens.length; index += 1) {
      const token = tokens[index];
      if (!token) continue;

      if (token.type === "at-keyword") {
        const single = toAsciiLowerCase(token.value);
        const bridged = readCommentBridgedIdent(tokens, index).name;
        if (single === "import" || bridged === "import") {
          throw this.error("SVG with external CSS resource references.");
        }
        continue;
      }

      if (token.type === "other" && token.value === "@" && tokens[index + 1]?.type === "comment") {
        const next = tokens[index + 2];
        if (next && next.type === "ident") {
          const bridged = readCommentBridgedIdent(tokens, index + 2).name;
          if (bridged === "import") {
            throw this.error("SVG with external CSS resource references.");
          }
        }
        continue;
      }

      if (token.type === "colon") {
        this.assertNoShadowScopingAtColon(tokens, index);
        continue;
      }

      if (token.type === "url") {
        this.assertSafeUrl(token.value, "css");
        continue;
      }

      if (token.type === "function") {
        const name = toAsciiLowerCase(token.value);
        if (name === "url") {
          this.inspectQuotedUrlFunction(tokens, index, onMalformed);
        } else if (FORBIDDEN_CSS_RESOURCE_FUNCTIONS.has(name)) {
          throw this.error("SVG with external CSS resource references.");
        }
        continue;
      }

      if (token.type === "ident" && tokens[index + 1]?.type === "comment") {
        const bridged = readCommentBridgedIdent(tokens, index);
        if (bridged.isCall) {
          if (bridged.name === "url") {
            this.inspectCommentBridgedUrlCall(source, tokens, bridged.openIndex, onMalformed);
          } else if (FORBIDDEN_CSS_RESOURCE_FUNCTIONS.has(bridged.name)) {
            throw this.error("SVG with external CSS resource references.");
          }
        }
      }
    }
  }

  private assertNoShadowScopingAtColon(tokens: readonly CssToken[], colonIndex: number): void {
    let cursor = colonIndex + 1;
    if (tokens[cursor]?.type === "comment") {
      cursor += 1;
    }
    const afterFirst = tokens[cursor];
    if (!afterFirst) return;

    if (afterFirst.type === "ident" || afterFirst.type === "function") {
      const single = toAsciiLowerCase(afterFirst.value);
      const bridged = readCommentBridgedIdent(tokens, cursor).name;
      if (
        single === "host" ||
        single === "host-context" ||
        single === "slotted" ||
        bridged === "host" ||
        bridged === "host-context" ||
        bridged === "slotted"
      ) {
        throw this.error("SVG with unsafe shadow CSS selectors.");
      }
      return;
    }

    if (afterFirst.type === "colon") {
      let secondCursor = cursor + 1;
      if (tokens[secondCursor]?.type === "comment") {
        secondCursor += 1;
      }
      const afterSecond = tokens[secondCursor];
      if (afterSecond && (afterSecond.type === "ident" || afterSecond.type === "function")) {
        const single = toAsciiLowerCase(afterSecond.value);
        const bridged = readCommentBridgedIdent(tokens, secondCursor).name;
        if (single === "slotted" || bridged === "slotted") {
          throw this.error("SVG with unsafe shadow CSS selectors.");
        }
      }
    }
  }

  private inspectQuotedUrlFunction(
    tokens: readonly CssToken[],
    openIndex: number,
    onMalformed: () => never,
  ): void {
    const argIndex = skipCssTrivia(tokens, openIndex + 1);
    const arg = tokens[argIndex];
    if (!arg || arg.type !== "string") {
      onMalformed();
    }
    this.assertSafeUrl(arg.value, "css");
    const closeIndex = skipCssTrivia(tokens, argIndex + 1);
    if (tokens[closeIndex]?.type !== "rparen") {
      onMalformed();
    }
  }

  private inspectCommentBridgedUrlCall(
    source: string,
    tokens: readonly CssToken[],
    openIndex: number,
    onMalformed: () => never,
  ): void {
    const openToken = tokens[openIndex];
    if (!openToken || (openToken.type !== "function" && openToken.type !== "lparen")) {
      onMalformed();
    }
    let depth = 1;
    let closeIndex = -1;
    let sawNestedParen = false;
    let nonTriviaCount = 0;
    let singleString: string | null = null;
    for (let cursor = openIndex + 1; cursor < tokens.length; cursor += 1) {
      const current = tokens[cursor];
      if (!current) break;
      if (current.type === "function" || current.type === "lparen") {
        depth += 1;
        sawNestedParen = true;
      } else if (current.type === "rparen") {
        depth -= 1;
        if (depth === 0) {
          closeIndex = cursor;
          break;
        }
      } else if (current.type !== "whitespace" && current.type !== "comment") {
        nonTriviaCount += 1;
        if (nonTriviaCount === 1 && current.type === "string" && depth === 1) {
          singleString = current.value;
        } else {
          singleString = null;
        }
      }
    }
    if (closeIndex < 0) {
      onMalformed();
    }
    const closeToken = tokens[closeIndex];
    if (!closeToken || closeToken.type !== "rparen") {
      onMalformed();
    }
    if (singleString !== null && nonTriviaCount === 1) {
      this.assertSafeUrl(singleString, "css");
      return;
    }
    const rawArg = source.slice(openToken.rawEnd, closeToken.rawStart).trim();
    this.assertSafeUrl(rawArg, "css");
    if (sawNestedParen) {
      onMalformed();
    }
  }

  private inspectCssBlocksAndDeclarations(
    tokens: readonly CssToken[],
    mode: "style-element" | "style-attribute",
    onMalformed: () => never,
  ): number {
    const rootFrame: CssBlockFrame = {
      kind: "root",
      canContainDeclarations: mode === "style-attribute",
      ownerStatementFrame: null,
      selector: [],
      canResolveSelectors: true,
      stmtTokens: [],
      position: 0,
    };
    const stack: CssBlockFrame[] = [rootFrame];
    const positioningRules = new Map<readonly CssToken[], number>();
    let inlinePosition = 0;
    const finishStatement = (frame: CssBlockFrame): void => {
      if (frame.canContainDeclarations && frame.stmtTokens.length > 0) {
        frame.position |= this.inspectCssDeclaration(frame.stmtTokens);
        if ((frame.position & CSS_ABSOLUTE_WITH_OFFSET) === CSS_ABSOLUTE_WITH_OFFSET) {
          throw this.error("SVG with viewport-escaping CSS.");
        }
      }
      frame.stmtTokens.length = 0;
    };
    const finishFrame = (frame: CssBlockFrame): void => {
      finishStatement(frame);
      if (mode === "style-attribute") inlinePosition |= frame.position;
      else if (frame.position !== 0) {
        const previous = positioningRules.get(frame.selector) ?? 0;
        positioningRules.set(frame.selector, previous | frame.position);
      }
    };

    for (let index = 0; index < tokens.length; index += 1) {
      const token = tokens[index];
      if (!token) continue;
      const frame = stack[stack.length - 1];
      if (!frame) {
        onMalformed();
      }

      if (token.type === "lbrace") {
        const prelude = frame.stmtTokens;
        frame.stmtTokens = [];
        const first = prelude[skipCssTrivia(prelude, 0)];
        const groupsRules = first?.type === "at-keyword" && CSS_RULE_GROUPS.has(toAsciiLowerCase(first.value));
        // Keyframes and descriptor blocks can affect elements independently of their prelude.
        const canResolveSelectors = frame.canResolveSelectors &&
          (frame.kind === "root" || frame.kind === "brace") &&
          (first?.type !== "at-keyword" || groupsRules);
        stack.push({
          kind: "brace",
          canContainDeclarations: true,
          ownerStatementFrame: null,
          selector: canResolveSelectors && !groupsRules
            ? prelude
            : canResolveSelectors ? frame.selector : rootFrame.selector,
          canResolveSelectors,
          stmtTokens: [],
          position: 0,
        });
        continue;
      }

      if (token.type === "rbrace") {
        if (frame.kind !== "brace") {
          onMalformed();
        }
        finishFrame(frame);
        stack.pop();
        continue;
      }

      const statementOwner = frame.kind === "root" || frame.kind === "brace" ? frame : frame.ownerStatementFrame;
      if (token.type === "function" || token.type === "lparen" || token.type === "lbracket") {
        statementOwner?.stmtTokens.push(token);
        stack.push({
          kind: token.type === "lbracket" ? "bracket" : "paren",
          canContainDeclarations: false,
          ownerStatementFrame: statementOwner,
          selector: [],
          canResolveSelectors: false,
          stmtTokens: [],
          position: 0,
        });
        continue;
      }

      if (token.type === "rparen" || token.type === "rbracket") {
        if (frame.kind !== (token.type === "rparen" ? "paren" : "bracket")) {
          onMalformed();
        }
        statementOwner?.stmtTokens.push(token);
        stack.pop();
        continue;
      }

      if (token.type === "semicolon" && statementOwner === frame) finishStatement(frame);
      else statementOwner?.stmtTokens.push(token);
    }

    // Inspect any pending declarations on open frames before failing closed on
    // unclosed delimiters so viewport-escaping declarations still report specifically.
    for (let index = stack.length - 1; index >= 0; index -= 1) {
      const frame = stack[index];
      if (frame?.canContainDeclarations) finishFrame(frame);
    }
    for (const [selector, position] of positioningRules) {
      this.recordViewportCssRule(position, selector);
    }

    if (stack.length !== 1) {
      onMalformed();
    }
    return inlinePosition;
  }

  private recordViewportCssRule(css: number, selector: readonly CssToken[]): void {
    this.viewportCss |= css;
    if ((css & CSS_ABSOLUTE_WITH_OFFSET) === CSS_ABSOLUTE_WITH_OFFSET) {
      throw this.error("SVG with viewport-escaping CSS.");
    }
    const positioned = (css & CSS_ABSOLUTE) !== 0;
    if (!positioned && (css & CSS_OFFSET) === 0) return;
    const own = positioned ? this.absoluteSelectors : this.offsetSelectors;
    const other = positioned ? this.offsetSelectors : this.absoluteSelectors;
    for (const subject of cssSelectorSubjects(selector)) {
      this.cssSelectorRegistrations += 1;
      if (this.cssSelectorRegistrations > MAX_CSS_SELECTOR_REGISTRATIONS) {
        throw this.error("SVG exceeds the CSS selector registration limit.");
      }
      if (other.overlaps(subject)) throw this.error("SVG with viewport-escaping CSS.");
      own.add(subject);
    }
  }

  private assertSafeViewportCss(): void {
    if ((this.viewportCss & CSS_ABSOLUTE_WITH_OFFSET) !== CSS_ABSOLUTE_WITH_OFFSET) return;
    if (this.sawXmlId || (this.viewportCss & CSS_POSITION_INHERITANCE) !== 0) {
      throw this.error("SVG with viewport-escaping CSS.");
    }
    for (const { tag, css } of this.inlinePositions) {
      if ((css & CSS_ABSOLUTE_WITH_OFFSET) === CSS_ABSOLUTE_WITH_OFFSET ||
          ((css & CSS_ABSOLUTE) !== 0 && this.offsetSelectors.matches(tag)) ||
          ((css & CSS_OFFSET) !== 0 && this.absoluteSelectors.matches(tag))) {
        throw this.error("SVG with viewport-escaping CSS.");
      }
    }
  }

  private inspectCssDeclaration(tokens: readonly CssToken[]): number {
    const startIndex = skipCssTrivia(tokens, 0);
    const first = tokens[startIndex];
    if (!first || first.type !== "ident") {
      return 0;
    }

    const propBridge = readCommentBridgedIdent(tokens, startIndex);
    const propName = propBridge.name;
    // Custom properties (`--*`) must not be confused with standard layout properties.
    if (propName.startsWith("--")) {
      return 0;
    }

    const colonIndex = skipCssTrivia(tokens, propBridge.endIndex + 1);
    if (tokens[colonIndex]?.type !== "colon") {
      return 0;
    }

    const valueStart = skipCssTrivia(tokens, colonIndex + 1);
    if (valueStart >= tokens.length) {
      return 0;
    }

    if (propName === "position") {
      // Enforce a strict safe-keyword allowlist for `position` so custom functions
      // (`@function --p()`), vendor keywords (`-webkit-sticky`), deferred value
      // functions (`var()`, `env()`, `attr()`, `if()`, `first-valid()`, `toggle()`),
      // and extra value tokens fail closed.
      const valueToken = tokens[valueStart];
      if (!valueToken || valueToken.type !== "ident") {
        throw this.error("SVG with viewport-escaping CSS.");
      }
      const valueBridge = readCommentBridgedIdent(tokens, valueStart);
      const singleValue = toAsciiLowerCase(valueToken.value);
      if (valueBridge.isCall || singleValue !== valueBridge.name) {
        throw this.error("SVG with viewport-escaping CSS.");
      }
      if (singleValue !== "absolute" && !ALLOWED_STATIC_POSITION_KEYWORDS.has(singleValue)) {
        throw this.error("SVG with viewport-escaping CSS.");
      }
      let tail = skipCssTrivia(tokens, valueBridge.endIndex + 1);
      if (tail < tokens.length) {
        const bang = tokens[tail];
        if (!bang || bang.type !== "other" || bang.value !== "!") {
          throw this.error("SVG with viewport-escaping CSS.");
        }
        tail = skipCssTrivia(tokens, tail + 1);
        const important = tokens[tail];
        if (!important || important.type !== "ident") {
          throw this.error("SVG with viewport-escaping CSS.");
        }
        const importantBridge = readCommentBridgedIdent(tokens, tail);
        if (
          importantBridge.isCall ||
          toAsciiLowerCase(important.value) !== "important" ||
          importantBridge.name !== "important"
        ) {
          throw this.error("SVG with viewport-escaping CSS.");
        }
        tail = skipCssTrivia(tokens, importantBridge.endIndex + 1);
        if (tail < tokens.length) {
          throw this.error("SVG with viewport-escaping CSS.");
        }
      }
      if (singleValue === "absolute") return CSS_ABSOLUTE;
      if (singleValue === "inherit") return CSS_POSITION_INHERITANCE;
    }
    if (VIEWPORT_OFFSET_CSS_PROPERTIES.has(propName)) return CSS_OFFSET;
    // `all` can make position inherit across different elements.
    return propName === "all" ? CSS_POSITION_INHERITANCE : 0;
  }

  private assertSafeUrlReferences(value: string, attributeName: string): void {
    const onMalformed = (): never => {
      throw this.error("malformed SVG URL references.");
    };
    const onBadUrl = (prefix: string): never => {
      const compact = removeAsciiWhitespaceAndControl(prefix).toLowerCase();
      if (URL_SCHEME.test(compact)) {
        this.assertSafeUrl(prefix, "css");
      }
      return onMalformed();
    };
    const source = preprocessCssInput(value);
    const tokenized = tokenizeCss(source, onMalformed, onBadUrl);
    this.assertNoCssCharacterReferences(source, tokenized);
    const tokens = tokenized.tokens;

    assertBalancedCssDelimiters(tokens, onMalformed);

    let sawUrlReference = false;
    for (let index = 0; index < tokens.length; index += 1) {
      const token = tokens[index];
      if (!token) continue;

      if (token.type === "url") {
        sawUrlReference = true;
        this.assertSafeUrl(token.value, "css");
        continue;
      }

      if (token.type === "function") {
        const name = toAsciiLowerCase(token.value);
        if (name === "url") {
          sawUrlReference = true;
          this.inspectQuotedUrlFunction(tokens, index, onMalformed);
        } else if (FORBIDDEN_CSS_RESOURCE_FUNCTIONS.has(name)) {
          throw this.error("SVG with external CSS resource references.");
        }
        continue;
      }

      if (token.type === "ident" && tokens[index + 1]?.type === "comment") {
        const bridged = readCommentBridgedIdent(tokens, index);
        if (bridged.isCall) {
          if (bridged.name === "url") {
            sawUrlReference = true;
            this.inspectCommentBridgedUrlCall(source, tokens, bridged.openIndex, onMalformed);
          } else if (FORBIDDEN_CSS_RESOURCE_FUNCTIONS.has(bridged.name)) {
            throw this.error("SVG with external CSS resource references.");
          }
        }
      }
    }

    if (sawUrlReference) {
      return;
    }

    const reconstructed = reconstructNonCommentCssText(tokens);
    const compact = removeAsciiWhitespaceAndControl(reconstructed).toLowerCase();
    if (!compact || compact === "none") {
      return;
    }
    if (compact.startsWith("#")) {
      if (attributeName === "fill" || attributeName === "stroke") {
        if (!CSS_HEX_COLOR.test(compact)) {
          throw this.error("SVG with malformed hexadecimal paint values.");
        }
        return;
      }
      this.hasFragmentReferences = true;
      return;
    }
    if (compact.startsWith("//") || compact.startsWith("/") || URL_SCHEME.test(compact)) {
      this.assertSafeUrl(reconstructed, "css");
    }
  }

  private assertOnlyIgnorableRootTail(start: number): void {
    let cursor = start;
    while (cursor < this.source.length) {
      cursor = skipWhitespace(this.source, cursor);
      if (cursor >= this.source.length) {
        return;
      }
      if (this.source.startsWith("<!--", cursor)) {
        cursor = this.consumeComment(cursor);
        continue;
      }
      throw this.error("malformed SVG output.");
    }
  }

  private consumeComment(start: number): number {
    const body = start + 4;
    // Admit the comment grammar shared by XML and HTML before skipping its contents.
    const end = this.source.indexOf("--", body);
    if (
      this.source[body] === ">" ||
      this.source.startsWith("->", body) ||
      end < 0 || this.source[end + 2] !== ">"
    ) {
      throw this.error("SVG with malformed comments.");
    }
    return end + 3;
  }

  private error(suffix: string): Error {
    return new Error(`${this.messagePrefix} ${suffix}`);
  }
}

type RasterFormat = "png" | "gif" | "jpeg" | "webp";

interface ParsedRasterDataUrl {
  declaredFormat: RasterFormat;
  payload: string;
  encodedBytes: number;
  decodedBytes: number;
}

interface RasterImageInspection {
  format: RasterFormat;
  width: number;
  height: number;
  animated: boolean;
}

function parseRasterDataUrl(value: string): ParsedRasterDataUrl | null {
  const match = RASTER_DATA_IMAGE_URL.exec(value);
  if (!match) {
    return null;
  }
  const mime = match[1]?.toLowerCase();
  const payload = match[2];
  if (!mime || !payload || payload.length % 4 !== 0) {
    return null;
  }
  const firstPadding = payload.indexOf("=");
  if (firstPadding >= 0 && firstPadding < payload.length - 2) {
    return null;
  }
  const padding = payload.endsWith("==") ? 2 : payload.endsWith("=") ? 1 : 0;
  const decodedBytes = (payload.length / 4) * 3 - padding;
  if (!Number.isSafeInteger(decodedBytes) || decodedBytes <= 0) {
    return null;
  }
  return {
    declaredFormat: mime === "jpg" ? "jpeg" : (mime as RasterFormat),
    payload,
    encodedBytes: payload.length,
    decodedBytes,
  };
}

function decodeBase64(payload: string, decodedBytes: number): Uint8Array | null {
  const output = new Uint8Array(decodedBytes);
  let outputCursor = 0;

  for (let cursor = 0; cursor < payload.length; cursor += 4) {
    const a = base64Value(payload[cursor] ?? "");
    const b = base64Value(payload[cursor + 1] ?? "");
    const cChar = payload[cursor + 2] ?? "";
    const dChar = payload[cursor + 3] ?? "";
    const isLast = cursor + 4 === payload.length;
    if (a < 0 || b < 0) {
      return null;
    }

    output[outputCursor] = (a << 2) | (b >> 4);
    outputCursor += 1;
    if (cChar === "=") {
      if (!isLast || dChar !== "=" || (b & 0x0f) !== 0) {
        return null;
      }
      continue;
    }

    const c = base64Value(cChar);
    if (c < 0 || outputCursor >= decodedBytes) {
      return null;
    }
    output[outputCursor] = ((b & 0x0f) << 4) | (c >> 2);
    outputCursor += 1;
    if (dChar === "=") {
      if (!isLast || (c & 0x03) !== 0) {
        return null;
      }
      continue;
    }

    const d = base64Value(dChar);
    if (d < 0 || outputCursor >= decodedBytes) {
      return null;
    }
    output[outputCursor] = ((c & 0x03) << 6) | d;
    outputCursor += 1;
  }

  return outputCursor === decodedBytes ? output : null;
}

function base64Value(char: string): number {
  const code = char.charCodeAt(0);
  if (code >= 65 && code <= 90) {
    return code - 65;
  }
  if (code >= 97 && code <= 122) {
    return code - 97 + 26;
  }
  if (code >= 48 && code <= 57) {
    return code - 48 + 52;
  }
  if (char === "+") {
    return 62;
  }
  if (char === "/") {
    return 63;
  }
  return -1;
}

function inspectRasterImage(bytes: Uint8Array): RasterImageInspection | null {
  if (hasBytes(bytes, 0, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) {
    return inspectPng(bytes);
  }
  if (asciiAt(bytes, 0, "GIF87a") || asciiAt(bytes, 0, "GIF89a")) {
    return inspectGif(bytes);
  }
  if (hasBytes(bytes, 0, [0xff, 0xd8])) {
    return inspectJpeg(bytes);
  }
  if (asciiAt(bytes, 0, "RIFF") && asciiAt(bytes, 8, "WEBP")) {
    return inspectWebp(bytes);
  }
  return null;
}

function inspectPng(bytes: Uint8Array): RasterImageInspection | null {
  let cursor = 8;
  let width = 0;
  let height = 0;
  let sawHeader = false;
  let sawPalette = false;
  let sawImageData = false;
  let imageDataEnded = false;
  let sawEnd = false;
  let animated = false;

  while (cursor < bytes.length) {
    if (bytes.length - cursor < 12) {
      return null;
    }
    const length = readU32Be(bytes, cursor);
    const type = asciiSlice(bytes, cursor + 4, 4);
    if (length === null || type === null || length > bytes.length - cursor - 12) {
      return null;
    }
    if (!PNG_STATIC_CHUNKS.has(type) && !PNG_ANIMATION_CHUNKS.has(type)) {
      return null;
    }
    const dataStart = cursor + 8;
    const next = dataStart + length + 4;

    if (!sawHeader) {
      if (type !== "IHDR" || length !== 13) {
        return null;
      }
      const parsedWidth = readU32Be(bytes, dataStart);
      const parsedHeight = readU32Be(bytes, dataStart + 4);
      if (
        parsedWidth === null ||
        parsedHeight === null ||
        parsedWidth === 0 ||
        parsedHeight === 0 ||
        !validPngHeader(bytes.subarray(dataStart, dataStart + length))
      ) {
        return null;
      }
      width = parsedWidth;
      height = parsedHeight;
      sawHeader = true;
    } else if (type === "IHDR") {
      return null;
    }

    if (PNG_ANIMATION_CHUNKS.has(type)) {
      animated = true;
    }
    if (PNG_COMPRESSED_METADATA_CHUNKS.has(type)) {
      return null;
    }
    if (type === "iTXt") {
      const compressed = inspectPngInternationalTextCompression(bytes, dataStart, length);
      if (compressed === null || compressed) {
        return null;
      }
    }
    if (type === "PLTE") {
      if (sawPalette || sawImageData || length === 0 || length % 3 !== 0 || length > 768) {
        return null;
      }
      sawPalette = true;
    } else if (type === "IDAT") {
      if (imageDataEnded) {
        return null;
      }
      sawImageData = true;
    } else if (type === "IEND") {
      if (length !== 0 || next !== bytes.length) {
        return null;
      }
      sawEnd = true;
      cursor = next;
      break;
    } else if (sawImageData) {
      imageDataEnded = true;
    }
    cursor = next;
  }

  return sawHeader && sawImageData && sawEnd && cursor === bytes.length
    ? { format: "png", width, height, animated }
    : null;
}

function validPngHeader(header: Uint8Array): boolean {
  const bitDepth = header[8];
  const colorType = header[9];
  const allowedDepths =
    colorType === 0
      ? [1, 2, 4, 8, 16]
      : colorType === 2
        ? [8, 16]
        : colorType === 3
          ? [1, 2, 4, 8]
          : colorType === 4 || colorType === 6
            ? [8, 16]
            : [];
  return (
    bitDepth !== undefined &&
    allowedDepths.includes(bitDepth) &&
    header[10] === 0 &&
    header[11] === 0 &&
    (header[12] === 0 || header[12] === 1)
  );
}

function inspectPngInternationalTextCompression(
  bytes: Uint8Array,
  start: number,
  length: number,
): boolean | null {
  const end = start + length;
  const keywordEnd = findByte(bytes, start, end, 0);
  if (keywordEnd === null || keywordEnd === start || keywordEnd - start > 79) {
    return null;
  }
  const compressionFlag = bytes[keywordEnd + 1];
  const compressionMethod = bytes[keywordEnd + 2];
  if (
    (compressionFlag !== 0 && compressionFlag !== 1) ||
    compressionMethod !== 0
  ) {
    return null;
  }
  const languageEnd = findByte(bytes, keywordEnd + 3, end, 0);
  if (languageEnd === null) {
    return null;
  }
  const translatedKeywordEnd = findByte(bytes, languageEnd + 1, end, 0);
  if (translatedKeywordEnd === null) {
    return null;
  }
  return compressionFlag === 1;
}

function findByte(
  bytes: Uint8Array,
  start: number,
  end: number,
  expected: number,
): number | null {
  for (let index = start; index < end; index += 1) {
    if (bytes[index] === expected) {
      return index;
    }
  }
  return null;
}

function inspectGif(bytes: Uint8Array): RasterImageInspection | null {
  if (bytes.length < 14) {
    return null;
  }
  const width = readU16Le(bytes, 6);
  const height = readU16Le(bytes, 8);
  const packed = bytes[10];
  if (width === null || height === null || packed === undefined || width === 0 || height === 0) {
    return null;
  }

  let cursor = 13;
  const hasGlobalColorTable = (packed & 0x80) !== 0;
  if (hasGlobalColorTable) {
    const colorTableBytes = 3 * 2 ** ((packed & 0x07) + 1);
    if (colorTableBytes > bytes.length - cursor) {
      return null;
    }
    cursor += colorTableBytes;
  }

  let imageDescriptors = 0;
  let animationSignaled = false;
  let pendingGraphicControl = false;
  let sawTrailer = false;
  while (cursor < bytes.length) {
    const block = bytes[cursor];
    cursor += 1;
    if (block === 0x3b) {
      sawTrailer = cursor === bytes.length;
      break;
    }
    if (block === 0x21) {
      const label = bytes[cursor];
      if (label === undefined) {
        return null;
      }
      cursor += 1;
      if (label === 0xf9) {
        const control = bytes[cursor + 1];
        if (
          pendingGraphicControl ||
          bytes[cursor] !== 4 ||
          control === undefined ||
          (control & 0xe0) !== 0 ||
          ((control >> 2) & 0x07) > 3 ||
          (control & 0x02) !== 0 ||
          bytes[cursor + 5] !== 0
        ) {
          return null;
        }
        pendingGraphicControl = true;
        cursor += 6;
        continue;
      }
      if (label === 0xfe) {
        const next = skipGifSubBlocks(bytes, cursor);
        if (next === null) {
          return null;
        }
        cursor = next;
        continue;
      }
      if (label !== 0xff || bytes[cursor] !== 11) {
        return null;
      }
      const application = asciiSlice(bytes, cursor + 1, 11);
      const next = skipGifSubBlocks(bytes, cursor);
      if (
        next === null ||
        (application !== "NETSCAPE2.0" && application !== "ANIMEXTS1.0")
      ) {
        return null;
      }
      animationSignaled = true;
      cursor = next;
      continue;
    }
    if (block !== 0x2c || bytes.length - cursor < 9) {
      return null;
    }

    imageDescriptors += 1;
    const imageLeft = readU16Le(bytes, cursor);
    const imageTop = readU16Le(bytes, cursor + 2);
    const imageWidth = readU16Le(bytes, cursor + 4);
    const imageHeight = readU16Le(bytes, cursor + 6);
    const imagePacked = bytes[cursor + 8];
    if (
      imageLeft === null ||
      imageTop === null ||
      imageWidth === null ||
      imageHeight === null ||
      imagePacked === undefined ||
      (imagePacked & 0x18) !== 0 ||
      imageWidth === 0 ||
      imageHeight === 0 ||
      imageLeft + imageWidth > width ||
      imageTop + imageHeight > height
    ) {
      return null;
    }
    cursor += 9;
    const hasLocalColorTable = (imagePacked & 0x80) !== 0;
    if (hasLocalColorTable) {
      const colorTableBytes = 3 * 2 ** ((imagePacked & 0x07) + 1);
      if (colorTableBytes > bytes.length - cursor) {
        return null;
      }
      cursor += colorTableBytes;
    }
    const minimumCodeSize = bytes[cursor];
    if (
      (!hasGlobalColorTable && !hasLocalColorTable) ||
      minimumCodeSize === undefined ||
      minimumCodeSize < 2 ||
      minimumCodeSize > 8
    ) {
      return null;
    }
    cursor += 1;
    const next = skipGifSubBlocks(bytes, cursor);
    if (next === null) {
      return null;
    }
    cursor = next;
    pendingGraphicControl = false;
  }

  return sawTrailer && imageDescriptors > 0 && !pendingGraphicControl
    ? {
        format: "gif",
        width,
        height,
        animated: animationSignaled || imageDescriptors > 1,
      }
    : null;
}

function skipGifSubBlocks(bytes: Uint8Array, start: number): number | null {
  let cursor = start;
  while (cursor < bytes.length) {
    const length = bytes[cursor];
    if (length === undefined) {
      return null;
    }
    cursor += 1;
    if (length === 0) {
      return cursor;
    }
    if (length > bytes.length - cursor) {
      return null;
    }
    cursor += length;
  }
  return null;
}

function inspectJpeg(bytes: Uint8Array): RasterImageInspection | null {
  let cursor = 2;
  let width = 0;
  let height = 0;
  let sawFrame = false;
  let sawScan = false;

  while (cursor < bytes.length) {
    if (bytes[cursor] !== 0xff) {
      return null;
    }
    const markerStart = cursor;
    while (bytes[cursor] === 0xff) {
      cursor += 1;
    }
    const marker = bytes[cursor];
    if (marker === undefined || marker === 0x00 || marker === 0xff) {
      return null;
    }
    cursor += 1;
    if (marker === 0xd9) {
      return sawFrame && sawScan && height > 0 && cursor === bytes.length
        ? { format: "jpeg", width, height, animated: false }
        : null;
    }
    if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      continue;
    }

    const segmentLength = readU16Be(bytes, cursor);
    if (segmentLength === null || segmentLength < 2 || segmentLength > bytes.length - cursor) {
      return null;
    }
    const segmentStart = cursor + 2;
    const segmentEnd = cursor + segmentLength;
    if (isJpegStartOfFrame(marker)) {
      if (sawFrame || segmentLength < 8) {
        return null;
      }
      const parsedHeight = readU16Be(bytes, segmentStart + 1);
      const parsedWidth = readU16Be(bytes, segmentStart + 3);
      if (
        parsedWidth === null ||
        parsedHeight === null ||
        parsedWidth === 0
      ) {
        return null;
      }
      width = parsedWidth;
      height = parsedHeight;
      sawFrame = true;
    } else if (marker === 0xdc) {
      const definedHeight = readU16Be(bytes, segmentStart);
      if (
        segmentLength !== 4 ||
        !sawFrame ||
        !sawScan ||
        height !== 0 ||
        definedHeight === null ||
        definedHeight === 0
      ) {
        return null;
      }
      height = definedHeight;
    }
    cursor = segmentEnd;
    if (marker !== 0xda) {
      continue;
    }

    sawScan = true;
    while (cursor < bytes.length) {
      const markerPrefix = bytes.indexOf(0xff, cursor);
      if (markerPrefix < 0 || markerPrefix + 1 >= bytes.length) {
        return null;
      }
      const next = bytes[markerPrefix + 1];
      if (next === 0x00 || (next !== undefined && next >= 0xd0 && next <= 0xd7)) {
        cursor = markerPrefix + 2;
        continue;
      }
      cursor = markerPrefix;
      break;
    }
    if (cursor === markerStart) {
      return null;
    }
  }
  return null;
}

function isJpegStartOfFrame(marker: number): boolean {
  return (
    marker >= 0xc0 &&
    marker <= 0xcf &&
    marker !== 0xc4 &&
    marker !== 0xc8 &&
    marker !== 0xcc
  );
}

function inspectWebp(bytes: Uint8Array): RasterImageInspection | null {
  if (bytes.length < 20) {
    return null;
  }
  const riffLength = readU32Le(bytes, 4);
  if (riffLength === null || riffLength + 8 !== bytes.length) {
    return null;
  }

  let cursor = 12;
  let width = 0;
  let height = 0;
  let sawDimensions = false;
  let sawExtendedHeader = false;
  let sawImageData = false;
  let sawAlpha = false;
  let animated = false;
  while (cursor < bytes.length) {
    if (bytes.length - cursor < 8) {
      return null;
    }
    const chunkType = asciiSlice(bytes, cursor, 4);
    const chunkLength = readU32Le(bytes, cursor + 4);
    if (chunkType === null || chunkLength === null || chunkLength > bytes.length - cursor - 8) {
      return null;
    }
    const dataStart = cursor + 8;
    const paddedLength = chunkLength + (chunkLength & 1);
    if (paddedLength > bytes.length - dataStart) {
      return null;
    }
    if ((chunkLength & 1) !== 0 && bytes[dataStart + chunkLength] !== 0) {
      return null;
    }
    if (
      cursor === 12 &&
      chunkType !== "VP8X" &&
      chunkType !== "VP8 " &&
      chunkType !== "VP8L"
    ) {
      return null;
    }
    if (cursor > 12 && !sawExtendedHeader) {
      return null;
    }

    if (chunkType === "VP8X") {
      if (cursor !== 12 || sawDimensions || chunkLength !== 10) {
        return null;
      }
      const flags = bytes[dataStart];
      const parsedWidth = readU24Le(bytes, dataStart + 4);
      const parsedHeight = readU24Le(bytes, dataStart + 7);
      if (
        flags === undefined ||
        (flags & 0xc1) !== 0 ||
        bytes[dataStart + 1] !== 0 ||
        bytes[dataStart + 2] !== 0 ||
        bytes[dataStart + 3] !== 0 ||
        parsedWidth === null ||
        parsedHeight === null ||
        (parsedWidth + 1) * (parsedHeight + 1) > 0xffffffff
      ) {
        return null;
      }
      width = parsedWidth + 1;
      height = parsedHeight + 1;
      animated = (flags & 0x02) !== 0;
      sawDimensions = true;
      sawExtendedHeader = true;
    } else if (chunkType === "VP8 ") {
      if (chunkLength < 10 || sawImageData) {
        return null;
      }
      const frameTag = bytes[dataStart];
      if (
        frameTag === undefined ||
        (frameTag & 0x01) !== 0 ||
        !hasBytes(bytes, dataStart + 3, [0x9d, 0x01, 0x2a])
      ) {
        return null;
      }
      const parsedWidth = readU16Le(bytes, dataStart + 6);
      const parsedHeight = readU16Le(bytes, dataStart + 8);
      if (parsedWidth === null || parsedHeight === null) {
        return null;
      }
      const frameWidth = parsedWidth & 0x3fff;
      const frameHeight = parsedHeight & 0x3fff;
      if (frameWidth === 0 || frameHeight === 0) {
        return null;
      }
      if (sawExtendedHeader) {
        if (frameWidth !== width || frameHeight !== height) {
          return null;
        }
      } else if (!sawDimensions) {
        width = frameWidth;
        height = frameHeight;
        sawDimensions = true;
      }
      sawImageData = true;
    } else if (chunkType === "VP8L") {
      if (chunkLength < 5 || sawImageData || sawAlpha || bytes[dataStart] !== 0x2f) {
        return null;
      }
      const b1 = bytes[dataStart + 1];
      const b2 = bytes[dataStart + 2];
      const b3 = bytes[dataStart + 3];
      const b4 = bytes[dataStart + 4];
      if (
        b1 === undefined ||
        b2 === undefined ||
        b3 === undefined ||
        b4 === undefined ||
        (b4 & 0xe0) !== 0
      ) {
        return null;
      }
      const frameWidth = 1 + b1 + ((b2 & 0x3f) << 8);
      const frameHeight = 1 + (b2 >> 6) + (b3 << 2) + ((b4 & 0x0f) << 10);
      if (sawExtendedHeader) {
        if (frameWidth !== width || frameHeight !== height) {
          return null;
        }
      } else if (!sawDimensions) {
        width = frameWidth;
        height = frameHeight;
        sawDimensions = true;
      }
      sawImageData = true;
    } else if (chunkType === "ANIM" || chunkType === "ANMF") {
      animated = true;
    } else if (chunkType === "ALPH") {
      if (!sawExtendedHeader || sawAlpha || sawImageData || chunkLength === 0) {
        return null;
      }
      sawAlpha = true;
    } else if (
      chunkType !== "ICCP" &&
      chunkType !== "EXIF" &&
      chunkType !== "XMP "
    ) {
      return null;
    }

    cursor = dataStart + paddedLength;
  }

  return cursor === bytes.length && sawDimensions && (sawImageData || animated)
    ? { format: "webp", width, height, animated }
    : null;
}

function readU16Be(bytes: Uint8Array, offset: number): number | null {
  const a = bytes[offset];
  const b = bytes[offset + 1];
  return a === undefined || b === undefined ? null : a * 0x100 + b;
}

function readU16Le(bytes: Uint8Array, offset: number): number | null {
  const a = bytes[offset];
  const b = bytes[offset + 1];
  return a === undefined || b === undefined ? null : a + b * 0x100;
}

function readU24Le(bytes: Uint8Array, offset: number): number | null {
  const a = bytes[offset];
  const b = bytes[offset + 1];
  const c = bytes[offset + 2];
  return a === undefined || b === undefined || c === undefined
    ? null
    : a + b * 0x100 + c * 0x10000;
}

function readU32Be(bytes: Uint8Array, offset: number): number | null {
  const a = bytes[offset];
  const b = bytes[offset + 1];
  const c = bytes[offset + 2];
  const d = bytes[offset + 3];
  return a === undefined || b === undefined || c === undefined || d === undefined
    ? null
    : a * 0x1000000 + b * 0x10000 + c * 0x100 + d;
}

function readU32Le(bytes: Uint8Array, offset: number): number | null {
  const a = bytes[offset];
  const b = bytes[offset + 1];
  const c = bytes[offset + 2];
  const d = bytes[offset + 3];
  return a === undefined || b === undefined || c === undefined || d === undefined
    ? null
    : a + b * 0x100 + c * 0x10000 + d * 0x1000000;
}

function hasBytes(bytes: Uint8Array, offset: number, expected: readonly number[]): boolean {
  return expected.every((value, index) => bytes[offset + index] === value);
}

function asciiAt(bytes: Uint8Array, offset: number, expected: string): boolean {
  return asciiSlice(bytes, offset, expected.length) === expected;
}

function asciiSlice(bytes: Uint8Array, offset: number, length: number): string | null {
  if (offset < 0 || length < 0 || length > bytes.length - offset) {
    return null;
  }
  let value = "";
  for (let index = 0; index < length; index += 1) {
    const byte = bytes[offset + index];
    if (byte === undefined || byte > 0x7f) {
      return null;
    }
    value += String.fromCharCode(byte);
  }
  return value;
}

type CssToken =
  | { readonly type: "whitespace" }
  | { readonly type: "comment" }
  | {
      readonly type: "ident";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | {
      readonly type: "function";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | {
      readonly type: "at-keyword";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | {
      readonly type: "hash";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | {
      readonly type: "string";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | {
      readonly type: "url";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    }
  | { readonly type: "colon"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "semicolon"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "comma"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "lbrace"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "rbrace"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "lparen"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "rparen"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "lbracket"; readonly rawStart: number; readonly rawEnd: number }
  | { readonly type: "rbracket"; readonly rawStart: number; readonly rawEnd: number }
  | {
      readonly type: "other";
      readonly value: string;
      readonly rawStart: number;
      readonly rawEnd: number;
    };

interface TokenizedCss {
  readonly tokens: CssToken[];
  readonly escapedValues: string[];
}

interface CssBlockFrame {
  readonly kind: "root" | "brace" | "paren" | "bracket";
  readonly canContainDeclarations: boolean;
  readonly ownerStatementFrame: CssBlockFrame | null;
  readonly selector: readonly CssToken[];
  readonly canResolveSelectors: boolean;
  stmtTokens: CssToken[];
  position: number;
}

interface CssSelectorSubject {
  readonly tag: string;
  readonly id: string;
  readonly className: string;
}

const ANY_CSS_SUBJECT: CssSelectorSubject = { tag: "", id: "", className: "" };

// Extract necessary conditions from the rightmost compound of each selector branch.
function* cssSelectorSubjects(tokens: readonly CssToken[]): Iterable<CssSelectorSubject> {
  let subject = ANY_CSS_SUBJECT;
  let hasAtom = false;
  let whitespace = false;
  let unknown = false;
  let ignoredDepth = 0;
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (!token || token.type === "comment") continue;
    const opens = token.type === "function" || token.type === "lparen" || token.type === "lbracket";
    if (ignoredDepth > 0) {
      if (opens) ignoredDepth += 1;
      if (token.type === "rparen" || token.type === "rbracket") ignoredDepth -= 1;
      continue;
    }
    if (token.type === "whitespace") {
      whitespace = true;
      continue;
    }
    if (token.type === "comma" || (token.type === "other" && [">", "+", "~"].includes(token.value))) {
      if (token.type === "comma") {
        yield hasAtom && !unknown ? subject : ANY_CSS_SUBJECT;
        unknown = false;
      }
      subject = ANY_CSS_SUBJECT;
      hasAtom = false;
      whitespace = false;
      continue;
    }
    if (whitespace) {
      subject = ANY_CSS_SUBJECT;
      hasAtom = false;
      whitespace = false;
    }
    if (token.type === "ident" && !hasAtom) {
      subject = { ...subject, tag: toAsciiLowerCase(token.value) };
    } else if (token.type === "hash") {
      subject = { ...subject, id: toAsciiLowerCase(token.value) };
    } else if (token.type === "other" && token.value === ".") {
      const name = tokens[index + 1];
      if (name?.type === "ident") {
        subject = { ...subject, className: toAsciiLowerCase(name.value) };
        index += 1;
      } else {
        unknown = true;
      }
    } else if (token.type === "colon") {
      const name = tokens[index + 1];
      if (name?.type === "ident" || name?.type === "function") {
        ignoredDepth = name.type === "function" ? 1 : 0;
        index += 1;
      } else {
        unknown = true;
      }
    } else if (token.type === "lbracket") {
      ignoredDepth = 1;
    } else if (token.type !== "other" || token.value !== "*" || hasAtom) {
      unknown = true;
      if (opens) ignoredDepth = 1;
    }
    hasAtom = true;
  }
  yield hasAtom && !unknown && ignoredDepth === 0 ? subject : ANY_CSS_SUBJECT;
}

class CssPositionSelectors {
  private readonly byId = new Map<string, Map<string, Set<string>>>();
  private readonly tags = new Set<string>();

  add({ tag, id, className }: CssSelectorSubject): void {
    let tags = this.byId.get(id);
    if (!tags) this.byId.set(id, tags = new Map());
    let classes = tags.get(tag);
    if (!classes) tags.set(tag, classes = new Set());
    classes.add(className);
    this.tags.add(tag);
  }

  overlaps({ tag, id }: CssSelectorSubject): boolean {
    // Different classes can coexist on one element, including outside an inline SVG.
    const sharesTag = (tags: ReadonlyMap<string, unknown> | ReadonlySet<string> | undefined) =>
      !!tags && (tag === "" ? tags.size > 0 : tags.has("") || tags.has(tag));
    return id === ""
      ? sharesTag(this.tags)
      : sharesTag(this.byId.get("")) || sharesTag(this.byId.get(id));
  }

  matches(element: SvgTag): boolean {
    if (this.tags.size === 0) return false;
    let id = "";
    const classes: string[] = [];
    for (const attribute of element.attributes) {
      const name = toAsciiLowerCase(attribute.name);
      if (name !== "id" && name !== "class") continue;
      if (attribute.value.includes("&") || attribute.value.includes("\0")) return true;
      const value = toAsciiLowerCase(attribute.value);
      if (name === "id") {
        if (id !== "" || /[\t\n\r]/.test(value)) return true;
        id = value;
      } else {
        for (const className of value.split(/[ \t\n\f\r]+/)) classes.push(className);
      }
    }
    const tag = toAsciiLowerCase(element.name);
    const names = tag.includes(":") ? ["", localName(tag), tag] : ["", tag];
    for (const tags of [this.byId.get(""), this.byId.get(id)]) {
      for (const name of names) {
        const allowed = tags?.get(name);
        if (allowed && (allowed.has("") || classes.some((value) => allowed.has(value)))) return true;
      }
    }
    return false;
  }
}

interface CommentBridgedIdent {
  readonly name: string;
  readonly endIndex: number;
  readonly isCall: boolean;
  readonly openIndex: number;
}

function preprocessCssInput(css: string): string {
  let needsNormalization = false;
  for (let index = 0; index < css.length; index += 1) {
    const code = css.charCodeAt(index);
    if (code === 0x00 || code === 0x0c || code === 0x0d) {
      needsNormalization = true;
      break;
    }
  }
  if (!needsNormalization) {
    return css;
  }
  let output = "";
  let chunkStart = 0;
  for (let index = 0; index < css.length; index += 1) {
    const code = css.charCodeAt(index);
    if (code === 0x0d) {
      output += css.slice(chunkStart, index) + "\n";
      if (css.charCodeAt(index + 1) === 0x0a) {
        index += 1;
      }
      chunkStart = index + 1;
    } else if (code === 0x0c) {
      output += css.slice(chunkStart, index) + "\n";
      chunkStart = index + 1;
    } else if (code === 0x00) {
      output += css.slice(chunkStart, index) + "\uFFFD";
      chunkStart = index + 1;
    }
  }
  if (chunkStart < css.length) {
    output += css.slice(chunkStart);
  }
  return output;
}

function tokenizeCss(
  source: string,
  onMalformed: () => never,
  onBadUrl: (prefix: string) => never,
): TokenizedCss {
  const tokens: CssToken[] = [];
  const escapedValues: string[] = [];
  let cursor = 0;

  while (cursor < source.length) {
    const code = source.charCodeAt(cursor);

    // CSS comments (CSS Syntax Level 3 §4.3.2), handled lexically before escapes.
    if (code === 0x2f && source.charCodeAt(cursor + 1) === 0x2a) {
      const commentEnd = source.indexOf("*/", cursor + 2);
      if (commentEnd < 0) {
        onMalformed();
      }
      cursor = commentEnd + 2;
      // Coalesce immediately adjacent comments (`/*a*//*b*/`) into one comment token.
      if (tokens[tokens.length - 1]?.type !== "comment") {
        tokens.push({ type: "comment" });
      }
      continue;
    }

    // Whitespace (CSS Syntax Level 3 §4.3.1).
    if (isCssWhitespaceCode(code)) {
      cursor += 1;
      while (cursor < source.length && isCssWhitespaceCode(source.charCodeAt(cursor))) {
        cursor += 1;
      }
      tokens.push({ type: "whitespace" });
      continue;
    }

    // String tokens `"..."` / `'...'` (CSS Syntax Level 3 §4.3.5).
    if (code === 0x22 || code === 0x27) {
      const tokenStart = cursor;
      const parsed = consumeCssString(source, cursor, onMalformed);
      if (parsed.hasEscapes) {
        escapedValues.push(parsed.value);
      }
      tokens.push({
        type: "string",
        value: parsed.value,
        rawStart: tokenStart,
        rawEnd: parsed.next,
      });
      cursor = parsed.next;
      continue;
    }

    // Hash token `#<ident>` (CSS Syntax Level 3 §4.3.1).
    if (code === 0x23) {
      const tokenStart = cursor;
      const nextIndex = cursor + 1;
      if (
        nextIndex < source.length &&
        (isCssIdentCode(source.charCodeAt(nextIndex)) ||
          startsWithValidCssEscape(source, nextIndex))
      ) {
        const parsed = consumeCssIdentSequence(source, nextIndex, onMalformed);
        if (parsed.hasEscapes) {
          escapedValues.push(parsed.value);
        }
        tokens.push({
          type: "hash",
          value: parsed.value,
          rawStart: tokenStart,
          rawEnd: parsed.next,
        });
        cursor = parsed.next;
      } else {
        cursor += 1;
        tokens.push({ type: "other", value: "#", rawStart: tokenStart, rawEnd: cursor });
      }
      continue;
    }

    // At-keyword token `@<ident>` (CSS Syntax Level 3 §4.3.1).
    if (code === 0x40) {
      const tokenStart = cursor;
      if (wouldStartCssIdent(source, cursor + 1)) {
        const parsed = consumeCssIdentSequence(source, cursor + 1, onMalformed);
        if (parsed.hasEscapes) {
          escapedValues.push(parsed.value);
        }
        tokens.push({
          type: "at-keyword",
          value: parsed.value,
          rawStart: tokenStart,
          rawEnd: parsed.next,
        });
        cursor = parsed.next;
      } else {
        cursor += 1;
        tokens.push({ type: "other", value: "@", rawStart: tokenStart, rawEnd: cursor });
      }
      continue;
    }

    // Single-character structural punctuation.
    if (code === 0x3a) {
      tokens.push({ type: "colon", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x3b) {
      tokens.push({ type: "semicolon", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x2c) {
      tokens.push({ type: "comma", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x7b) {
      tokens.push({ type: "lbrace", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x7d) {
      tokens.push({ type: "rbrace", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x28) {
      tokens.push({ type: "lparen", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x29) {
      tokens.push({ type: "rparen", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x5b) {
      tokens.push({ type: "lbracket", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }
    if (code === 0x5d) {
      tokens.push({ type: "rbracket", rawStart: cursor, rawEnd: cursor + 1 });
      cursor += 1;
      continue;
    }

    // CDC token `-->` before `-` numeric/ident checks (CSS Syntax Level 3 §4.3.1).
    if (code === 0x2d && source.startsWith("-->", cursor)) {
      tokens.push({ type: "other", value: "-->", rawStart: cursor, rawEnd: cursor + 3 });
      cursor += 3;
      continue;
    }

    // Numeric / percentage / dimension tokens (CSS Syntax Level 3 §4.3.3).
    if (wouldStartCssNumber(source, cursor)) {
      const tokenStart = cursor;
      cursor = consumeCssNumber(source, cursor);
      let value = source.slice(tokenStart, cursor);
      if (wouldStartCssIdent(source, cursor)) {
        const unit = consumeCssIdentSequence(source, cursor, onMalformed);
        if (unit.hasEscapes) {
          escapedValues.push(unit.value);
        }
        value += unit.value;
        cursor = unit.next;
      } else if (cursor < source.length && source.charCodeAt(cursor) === 0x25) {
        value += "%";
        cursor += 1;
      }
      tokens.push({ type: "other", value, rawStart: tokenStart, rawEnd: cursor });
      continue;
    }

    // Ident-like tokens: `<ident-token>`, `<function-token>`, `<url-token>` (§4.3.4 / §4.3.6).
    if (wouldStartCssIdent(source, cursor)) {
      const tokenStart = cursor;
      const ident = consumeCssIdentSequence(source, cursor, onMalformed);
      if (ident.hasEscapes) {
        escapedValues.push(ident.value);
      }
      cursor = ident.next;
      if (cursor < source.length && source.charCodeAt(cursor) === 0x28) {
        cursor += 1;
        if (toAsciiLowerCase(ident.value) === "url") {
          let peek = cursor;
          while (peek < source.length && isCssWhitespaceCode(source.charCodeAt(peek))) {
            peek += 1;
          }
          const nextCode = peek < source.length ? source.charCodeAt(peek) : -1;
          if (nextCode === 0x22 || nextCode === 0x27) {
            tokens.push({
              type: "function",
              value: ident.value,
              rawStart: tokenStart,
              rawEnd: cursor,
            });
          } else {
            const url = consumeCssUnquotedUrl(source, peek, onMalformed, onBadUrl);
            if (url.hasEscapes) {
              escapedValues.push(url.value);
            }
            tokens.push({
              type: "url",
              value: url.value,
              rawStart: tokenStart,
              rawEnd: url.next,
            });
            cursor = url.next;
          }
        } else {
          tokens.push({
            type: "function",
            value: ident.value,
            rawStart: tokenStart,
            rawEnd: cursor,
          });
        }
      } else {
        tokens.push({
          type: "ident",
          value: ident.value,
          rawStart: tokenStart,
          rawEnd: cursor,
        });
      }
      continue;
    }

    // Stray invalid backslash (followed by newline or EOF) is a CSS parse error; fail closed.
    if (code === 0x5c) {
      onMalformed();
    }

    tokens.push({
      type: "other",
      value: source[cursor] ?? "",
      rawStart: cursor,
      rawEnd: cursor + 1,
    });
    cursor += 1;
  }

  return { tokens, escapedValues };
}

function consumeCssEscape(
  source: string,
  backslashIndex: number,
  onMalformed: () => never,
): { value: string; next: number } {
  let cursor = backslashIndex + 1;
  if (cursor >= source.length || source.charCodeAt(cursor) === 0x0a) {
    onMalformed();
  }
  if (isCssHexCode(source.charCodeAt(cursor))) {
    const hexStart = cursor;
    let hexValue = 0;
    while (
      cursor < source.length &&
      cursor - hexStart < 6 &&
      isCssHexCode(source.charCodeAt(cursor))
    ) {
      const code = source.charCodeAt(cursor);
      hexValue =
        hexValue * 16 +
        (code <= 0x39 ? code - 0x30 : code <= 0x46 ? code - 0x37 : code - 0x57);
      cursor += 1;
    }
    if (cursor < source.length && isCssWhitespaceCode(source.charCodeAt(cursor))) {
      cursor += 1;
    }
    const decoded =
      hexValue === 0 ||
      hexValue > 0x10ffff ||
      (hexValue >= 0xd800 && hexValue <= 0xdfff)
        ? "\uFFFD"
        : String.fromCodePoint(hexValue);
    return { value: decoded, next: cursor };
  }
  const code = source.charCodeAt(cursor);
  if (code >= 0xd800 && code <= 0xdbff && cursor + 1 < source.length) {
    const low = source.charCodeAt(cursor + 1);
    if (low >= 0xdc00 && low <= 0xdfff) {
      return { value: source.slice(cursor, cursor + 2), next: cursor + 2 };
    }
  }
  return { value: source[cursor] ?? "", next: cursor + 1 };
}

function consumeCssIdentSequence(
  source: string,
  start: number,
  onMalformed: () => never,
): { value: string; next: number; hasEscapes: boolean } {
  let cursor = start;
  let value = "";
  let chunkStart = start;
  let hasEscapes = false;
  while (cursor < source.length) {
    const code = source.charCodeAt(cursor);
    if (isCssIdentCode(code)) {
      cursor += 1;
      continue;
    }
    if (code === 0x5c) {
      if (!startsWithValidCssEscape(source, cursor)) {
        onMalformed();
      }
      hasEscapes = true;
      value += source.slice(chunkStart, cursor);
      const escaped = consumeCssEscape(source, cursor, onMalformed);
      value += escaped.value;
      cursor = escaped.next;
      chunkStart = cursor;
      continue;
    }
    break;
  }
  if (!hasEscapes) {
    return { value: source.slice(start, cursor), next: cursor, hasEscapes: false };
  }
  if (chunkStart < cursor) {
    value += source.slice(chunkStart, cursor);
  }
  return { value, next: cursor, hasEscapes: true };
}

function consumeCssString(
  source: string,
  start: number,
  onMalformed: () => never,
): { value: string; next: number; hasEscapes: boolean } {
  const quote = source.charCodeAt(start);
  let cursor = start + 1;
  let value = "";
  let chunkStart = cursor;
  let hasEscapes = false;
  while (cursor < source.length) {
    const code = source.charCodeAt(cursor);
    if (code === quote) {
      const finalValue = hasEscapes
        ? value + source.slice(chunkStart, cursor)
        : source.slice(start + 1, cursor);
      return { value: finalValue, next: cursor + 1, hasEscapes };
    }
    if (code === 0x0a) {
      onMalformed();
    }
    if (code === 0x5c) {
      if (cursor + 1 >= source.length) {
        onMalformed();
      }
      hasEscapes = true;
      value += source.slice(chunkStart, cursor);
      if (source.charCodeAt(cursor + 1) === 0x0a) {
        cursor += 2;
      } else {
        const escaped = consumeCssEscape(source, cursor, onMalformed);
        value += escaped.value;
        cursor = escaped.next;
      }
      chunkStart = cursor;
      continue;
    }
    cursor += 1;
  }
  onMalformed();
}

function consumeCssUnquotedUrl(
  source: string,
  contentStart: number,
  onMalformed: () => never,
  onBadUrl: (prefix: string) => never,
): { value: string; next: number; hasEscapes: boolean } {
  let cursor = contentStart;
  let value = "";
  let chunkStart = cursor;
  let hasEscapes = false;
  const currentPrefix = (end: number): string =>
    hasEscapes ? value + source.slice(chunkStart, end) : source.slice(contentStart, end);

  while (cursor < source.length) {
    const code = source.charCodeAt(cursor);
    if (code === 0x29) {
      return { value: currentPrefix(cursor), next: cursor + 1, hasEscapes };
    }
    if (isCssWhitespaceCode(code)) {
      const valueEnd = cursor;
      while (cursor < source.length && isCssWhitespaceCode(source.charCodeAt(cursor))) {
        cursor += 1;
      }
      if (cursor < source.length && source.charCodeAt(cursor) === 0x29) {
        return { value: currentPrefix(valueEnd), next: cursor + 1, hasEscapes };
      }
      onBadUrl(currentPrefix(valueEnd));
    }
    if (
      code === 0x22 ||
      code === 0x27 ||
      code === 0x28 ||
      isCssNonPrintableCode(code)
    ) {
      onBadUrl(currentPrefix(cursor));
    }
    if (code === 0x5c) {
      if (!startsWithValidCssEscape(source, cursor)) {
        onBadUrl(currentPrefix(cursor));
      }
      hasEscapes = true;
      value += source.slice(chunkStart, cursor);
      const escaped = consumeCssEscape(source, cursor, onMalformed);
      value += escaped.value;
      cursor = escaped.next;
      chunkStart = cursor;
      continue;
    }
    cursor += 1;
  }
  onMalformed();
}

function consumeCssNumber(source: string, start: number): number {
  let cursor = start;
  const first = source.charCodeAt(cursor);
  if (first === 0x2b || first === 0x2d) {
    cursor += 1;
  }
  while (cursor < source.length && isCssDigitCode(source.charCodeAt(cursor))) {
    cursor += 1;
  }
  if (
    cursor + 1 < source.length &&
    source.charCodeAt(cursor) === 0x2e &&
    isCssDigitCode(source.charCodeAt(cursor + 1))
  ) {
    cursor += 2;
    while (cursor < source.length && isCssDigitCode(source.charCodeAt(cursor))) {
      cursor += 1;
    }
  }
  if (cursor < source.length) {
    const exp = source.charCodeAt(cursor);
    if (exp === 0x45 || exp === 0x65) {
      let expCursor = cursor + 1;
      if (
        expCursor < source.length &&
        (source.charCodeAt(expCursor) === 0x2b || source.charCodeAt(expCursor) === 0x2d)
      ) {
        expCursor += 1;
      }
      if (expCursor < source.length && isCssDigitCode(source.charCodeAt(expCursor))) {
        cursor = expCursor + 1;
        while (cursor < source.length && isCssDigitCode(source.charCodeAt(cursor))) {
          cursor += 1;
        }
      }
    }
  }
  return cursor;
}

function skipCssTrivia(tokens: readonly CssToken[], start: number): number {
  let cursor = start;
  while (cursor < tokens.length) {
    const type = tokens[cursor]?.type;
    if (type !== "whitespace" && type !== "comment") {
      break;
    }
    cursor += 1;
  }
  return cursor;
}

function readCommentBridgedIdent(
  tokens: readonly CssToken[],
  startIndex: number,
): CommentBridgedIdent {
  const first = tokens[startIndex];
  if (
    !first ||
    (first.type !== "ident" && first.type !== "at-keyword" && first.type !== "function")
  ) {
    return { name: "", endIndex: startIndex, isCall: false, openIndex: -1 };
  }
  let name = toAsciiLowerCase(first.value);
  if (first.type === "function") {
    return { name, endIndex: startIndex, isCall: true, openIndex: startIndex };
  }
  let endIndex = startIndex;
  let cursor = startIndex;
  while (cursor + 2 < tokens.length && name.length <= MAX_COMMENT_BRIDGED_KEYWORD_LENGTH) {
    if (tokens[cursor + 1]?.type !== "comment") {
      break;
    }
    const next = tokens[cursor + 2];
    if (!next) {
      break;
    }
    if (next.type === "ident") {
      name += toAsciiLowerCase(next.value);
      cursor += 2;
      endIndex = cursor;
      continue;
    }
    if (next.type === "function" && first.type === "ident") {
      name += toAsciiLowerCase(next.value);
      return { name, endIndex: cursor + 2, isCall: true, openIndex: cursor + 2 };
    }
    if (next.type === "lparen" && first.type === "ident") {
      return { name, endIndex: cursor + 2, isCall: true, openIndex: cursor + 2 };
    }
    break;
  }
  return { name, endIndex, isCall: false, openIndex: -1 };
}

function assertBalancedCssDelimiters(
  tokens: readonly CssToken[],
  onMalformed: () => never,
): void {
  const stack: Array<"brace" | "paren" | "bracket"> = [];
  for (const token of tokens) {
    if (token.type === "lbrace") {
      stack.push("brace");
    } else if (token.type === "rbrace") {
      if (stack.pop() !== "brace") onMalformed();
    } else if (token.type === "function" || token.type === "lparen") {
      stack.push("paren");
    } else if (token.type === "rparen") {
      if (stack.pop() !== "paren") onMalformed();
    } else if (token.type === "lbracket") {
      stack.push("bracket");
    } else if (token.type === "rbracket") {
      if (stack.pop() !== "bracket") onMalformed();
    }
  }
  if (stack.length !== 0) {
    onMalformed();
  }
}

function reconstructNonCommentCssText(tokens: readonly CssToken[]): string {
  let output = "";
  for (const token of tokens) {
    switch (token.type) {
      case "whitespace":
      case "comment":
        break;
      case "ident":
      case "string":
      case "other":
        output += token.value;
        break;
      case "function":
        output += `${token.value}(`;
        break;
      case "at-keyword":
        output += `@${token.value}`;
        break;
      case "hash":
        output += `#${token.value}`;
        break;
      case "url":
        output += `url(${token.value})`;
        break;
      case "colon":
        output += ":";
        break;
      case "semicolon":
        output += ";";
        break;
      case "comma":
        output += ",";
        break;
      case "lbrace":
        output += "{";
        break;
      case "rbrace":
        output += "}";
        break;
      case "lparen":
        output += "(";
        break;
      case "rparen":
        output += ")";
        break;
      case "lbracket":
        output += "[";
        break;
      case "rbracket":
        output += "]";
        break;
    }
  }
  return output;
}

function toAsciiLowerCase(value: string): string {
  let output = "";
  let chunkStart = 0;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code >= 0x41 && code <= 0x5a) {
      output += value.slice(chunkStart, index) + String.fromCharCode(code + 0x20);
      chunkStart = index + 1;
    }
  }
  if (chunkStart === 0) {
    return value;
  }
  return output + value.slice(chunkStart);
}

function isCssWhitespaceCode(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a;
}

function isCssNonPrintableCode(code: number): boolean {
  return (
    code <= 0x08 ||
    code === 0x0b ||
    (code >= 0x0e && code <= 0x1f) ||
    code === 0x7f
  );
}

function isCssIdentStartCode(code: number): boolean {
  return (
    (code >= 0x41 && code <= 0x5a) ||
    (code >= 0x61 && code <= 0x7a) ||
    code === 0x5f ||
    code >= 0x80
  );
}

function isCssIdentCode(code: number): boolean {
  return (
    isCssIdentStartCode(code) ||
    (code >= 0x30 && code <= 0x39) ||
    code === 0x2d
  );
}

function isCssHexCode(code: number): boolean {
  return (
    (code >= 0x30 && code <= 0x39) ||
    (code >= 0x41 && code <= 0x46) ||
    (code >= 0x61 && code <= 0x66)
  );
}

function isCssDigitCode(code: number): boolean {
  return code >= 0x30 && code <= 0x39;
}

function startsWithValidCssEscape(source: string, index: number): boolean {
  return (
    index + 1 < source.length &&
    source.charCodeAt(index) === 0x5c &&
    source.charCodeAt(index + 1) !== 0x0a
  );
}

function wouldStartCssIdent(source: string, index: number): boolean {
  if (index >= source.length) {
    return false;
  }
  const first = source.charCodeAt(index);
  if (first === 0x2d) {
    if (index + 1 >= source.length) {
      return false;
    }
    const second = source.charCodeAt(index + 1);
    return (
      isCssIdentStartCode(second) ||
      second === 0x2d ||
      startsWithValidCssEscape(source, index + 1)
    );
  }
  if (isCssIdentStartCode(first)) {
    return true;
  }
  if (first === 0x5c) {
    return startsWithValidCssEscape(source, index);
  }
  return false;
}

function wouldStartCssNumber(source: string, index: number): boolean {
  if (index >= source.length) {
    return false;
  }
  const first = source.charCodeAt(index);
  if (isCssDigitCode(first)) {
    return true;
  }
  if (first === 0x2b || first === 0x2d) {
    if (index + 1 >= source.length) {
      return false;
    }
    const second = source.charCodeAt(index + 1);
    if (isCssDigitCode(second)) {
      return true;
    }
    if (second === 0x2e) {
      return index + 2 < source.length && isCssDigitCode(source.charCodeAt(index + 2));
    }
    return false;
  }
  if (first === 0x2e) {
    return index + 1 < source.length && isCssDigitCode(source.charCodeAt(index + 1));
  }
  return false;
}

function decodeXmlEntities(value: string): string {
  let output = "";
  let cursor = 0;

  while (cursor < value.length) {
    const ampersand = value.indexOf("&", cursor);
    if (ampersand < 0) {
      output += value.slice(cursor);
      break;
    }

    output += value.slice(cursor, ampersand);
    const next = value[ampersand + 1] ?? "";
    if (next === "#") {
      const parsed = decodeNumericCharacterReference(value, ampersand);
      if (parsed) {
        output += parsed.value;
        cursor = parsed.end;
        continue;
      }
    }

    const parsed = decodeNamedCharacterReference(value, ampersand);
    if (parsed) {
      output += parsed.value;
      cursor = parsed.end;
      continue;
    }

    output += "&";
    cursor = ampersand + 1;
  }

  return output;
}

function decodeNumericCharacterReference(
  value: string,
  ampersand: number,
): { value: string; end: number } | null {
  let cursor = ampersand + 2;
  let radix = 10;
  if (value[cursor]?.toLowerCase() === "x") {
    radix = 16;
    cursor += 1;
  }

  const digitsStart = cursor;
  while (
    cursor < value.length &&
    (radix === 16 ? isHexDigit(value[cursor] ?? "") : isAsciiDigit(value[cursor] ?? ""))
  ) {
    cursor += 1;
  }

  if (cursor === digitsStart) {
    return null;
  }

  const body = value.slice(digitsStart, cursor);
  const end = value[cursor] === ";" ? cursor + 1 : cursor;
  return {
    value: codePointToString(Number.parseInt(body, radix), value.slice(ampersand, end)),
    end,
  };
}

const NAMED_CHARACTER_REFERENCES = new Map<string, string>([
  ["amp", "&"],
  ["AMP", "&"],
  ["lt", "<"],
  ["LT", "<"],
  ["gt", ">"],
  ["GT", ">"],
  ["quot", '"'],
  ["QUOT", '"'],
  ["apos", "'"],
  ["colon", ":"],
  ["sol", "/"],
  ["lpar", "("],
  ["rpar", ")"],
  ["NewLine", "\n"],
  ["Tab", "\t"],
]);

function decodeNamedCharacterReference(
  value: string,
  ampersand: number,
): { value: string; end: number } | null {
  let cursor = ampersand + 1;
  while (cursor < value.length && isAsciiAlphanumeric(value[cursor] ?? "")) {
    cursor += 1;
  }
  if (value[cursor] !== ";") {
    return null;
  }

  const replacement = NAMED_CHARACTER_REFERENCES.get(
    value.slice(ampersand + 1, cursor),
  );
  if (replacement === undefined) {
    return null;
  }

  return { value: replacement, end: cursor + 1 };
}

function containsCharacterReference(value: string): boolean {
  return /&(?:#x[0-9a-f]+|#\d+|[a-z][a-z0-9]+);?/i.test(value);
}

function codePointToString(codePoint: number, fallback: string): string {
  if (
    !Number.isFinite(codePoint) ||
    codePoint === 0 ||
    codePoint > 0x10ffff ||
    (codePoint >= 0xd800 && codePoint <= 0xdfff)
  ) {
    return "\uFFFD";
  }
  try {
    return String.fromCodePoint(codePoint);
  } catch {
    return fallback;
  }
}

function isAsciiDigit(value: string): boolean {
  return value >= "0" && value <= "9";
}

function isAsciiAlphanumeric(value: string): boolean {
  return (
    (value >= "0" && value <= "9") ||
    (value >= "A" && value <= "Z") ||
    (value >= "a" && value <= "z")
  );
}

function removeAsciiWhitespaceAndControl(value: string): string {
  let output = "";
  for (const char of value) {
    const codePoint = char.codePointAt(0) ?? 0;
    if (codePoint === 0) {
      output += "\uFFFD";
    } else if (codePoint > 0x20) {
      output += char;
    }
  }
  return output;
}

function utf8LengthAtMost(value: string, limit: number): boolean {
  let bytes = 0;
  for (let index = 0; index < value.length; index += 1) {
    const codeUnit = value.charCodeAt(index);
    if (codeUnit <= 0x7f) {
      bytes += 1;
    } else if (codeUnit <= 0x7ff) {
      bytes += 2;
    } else if (codeUnit >= 0xd800 && codeUnit <= 0xdbff) {
      const next = value.charCodeAt(index + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
    if (bytes > limit) {
      return false;
    }
  }
  return true;
}

function localName(name: string): string {
  const separator = name.lastIndexOf(":");
  return separator >= 0 ? name.slice(separator + 1) : name;
}

function matchesAsciiCaseInsensitive(
  source: string,
  start: number,
  lowerAscii: string,
): boolean {
  if (start + lowerAscii.length > source.length) {
    return false;
  }
  for (let offset = 0; offset < lowerAscii.length; offset += 1) {
    const code = source.charCodeAt(start + offset);
    const normalized = code >= 0x41 && code <= 0x5a ? code + 0x20 : code;
    if (normalized !== lowerAscii.charCodeAt(offset)) {
      return false;
    }
  }
  return true;
}

function skipWhitespace(source: string, cursor: number): number {
  while (cursor < source.length && isWhitespace(source[cursor] ?? "")) {
    cursor += 1;
  }
  return cursor;
}

function isWhitespace(char: string): boolean {
  return char === " " || char === "\n" || char === "\r" || char === "\t" || char === "\f";
}

function isOnlyWhitespace(value: string): boolean {
  for (const char of value) {
    if (!isWhitespace(char)) {
      return false;
    }
  }
  return true;
}

function isHexDigit(char: string): boolean {
  return (
    (char >= "0" && char <= "9") ||
    (char >= "a" && char <= "f") ||
    (char >= "A" && char <= "F")
  );
}

function isNameTerminator(char: string): boolean {
  return isWhitespace(char) || char === ">" || char === "/";
}

function isAttributeNameTerminator(char: string): boolean {
  return isWhitespace(char) || char === "=" || char === ">" || char === "/";
}

function isUnquotedValueTerminator(char: string): boolean {
  return isWhitespace(char) || char === ">";
}
