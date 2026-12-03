import assert from "node:assert/strict";
import test from "node:test";

import {
  mountSafeBenchmarkSvg,
  validateSafeBenchmarkSvgElement,
} from "./safe-svg-mount.ts";

const SVG_NS = "http://www.w3.org/2000/svg";
const HTML_NS = "http://www.w3.org/1999/xhtml";
const XLINK_NS = "http://www.w3.org/1999/xlink";

test("mountSafeBenchmarkSvg parses, validates, hardens anchors, and adopts valid SVGs without innerHTML", () => {
  const validSvgs = [
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><style>/* Mermaid theme */ rect { fill: url(#grad-1); }</style><defs><linearGradient id="grad-1"><stop offset="0%" stop-color="#112233"/></linearGradient></defs><rect width="100" height="40" fill="#aabbcc"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 50"><g class="label"><foreignObject width="120" height="50"><div xmlns="http://www.w3.org/1999/xhtml"><span class="nodeLabel"><p>Line 1<br>Line 2 <b>bold</b></p></span></div></foreignObject></g></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="https://example.test/docs"><text>Docs</text></a><a href="#node-a"><text>Local</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/png;base64,iVBORw0KGgo=" width="10" height="10"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><g class="edgePaths"><path id="g-e1" data-edge="true" d="M0 0 L10 10"/><path class="edge-step-highlight" d="M0 0 L10 10"><animateTransform attributeName="transform" type="scale" values="1;1" dur="1s" begin="g-step_e1.begin" fill="remove"/></path><circle class="edge-step-dot" r="4"><animateMotion id="g-step_e1" path="M0 0 L10 10" dur="1s" begin="0s;g-step_e1.end+1s" fill="remove"/><animateTransform attributeName="transform" type="scale" values="1;1" dur="1s" begin="g-step_e1.begin" fill="remove"/></circle></g></svg>',
  ];

  for (const svg of validSvgs) {
    const { host, mounted, innerHtmlWrites } = createFakeMountHost();
    const root = mountSafeBenchmarkSvg(host, svg);
    assert.equal(innerHtmlWrites(), 0);
    assert.equal(mounted.length, 1);
    assert.equal(mounted[0], root);
    assert.equal((root as unknown as FakeElement).localName, "svg");
  }

  const { host } = createFakeMountHost();
  const root = mountSafeBenchmarkSvg(
    host,
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="https://example.test/docs" rel="author"><text>Ext</text></a><a href="#local"><text>Local</text></a></svg>',
  ) as unknown as FakeElement;
  const anchors = root.querySelectorAll("a");
  assert.equal(anchors.length, 2);
  assert.equal(anchors[0]?.getAttribute("target"), "_blank");
  assert.equal(anchors[0]?.getAttribute("rel"), "author noopener noreferrer");
  assert.equal(anchors[1]?.getAttribute("target"), "_self");
});

test("mountSafeBenchmarkSvg supports XML-prefixed SVG roots via image/svg+xml fallback", () => {
  const { host, mounted } = createFakeMountHost();
  const svg =
    '<svg:svg xmlns:svg="http://www.w3.org/2000/svg"><svg:rect width="10" height="10"/></svg:svg>';
  const root = mountSafeBenchmarkSvg(host, svg);
  assert.equal(mounted.length, 1);
  assert.equal(mounted[0], root);
});

test("mountSafeBenchmarkSvg admits HTML lists and reports unsupported label tags", () => {
  const { host, mounted } = createFakeMountHost();
  const label = (content: string) =>
    `<svg xmlns="${SVG_NS}"><foreignObject><div xmlns="${HTML_NS}">${content}</div></foreignObject></svg>`;
  const root = mountSafeBenchmarkSvg(
    host,
    label('<ul class="items"><li>First<ol><li>Nested</li></ol></li></ul>'),
  ) as unknown as FakeElement;
  assert.equal(root.querySelectorAll("li").length, 2);
  assert.throws(
    () => mountSafeBenchmarkSvg(host, label("<section>Unsupported</section>")),
    /unsupported foreignObject content: <section>/,
  );
  assert.throws(
    () => mountSafeBenchmarkSvg(host, label('<ul><li tabindex="0">Interactive</li></ul>')),
    /interactive foreignObject attributes/,
  );
  assert.equal(mounted.length, 1);
  assert.equal(mounted[0], root);
});

test("mountSafeBenchmarkSvg rejects active elements, handlers, unsafe URLs, and unsafe CSS before touching host", () => {
  const rejectedSvgs = [
    "<div>not svg</div>",
    '<script>alert(1)</script><svg xmlns="http://www.w3.org/2000/svg"></svg>',
    '<img src="x" onerror="alert(1)"/><svg xmlns="http://www.w3.org/2000/svg"></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><rect OnClick="alert(1)"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><script>alert(1)</script></foreignObject></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><iframe src="https://evil.test"></iframe></foreignObject></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><div onclick="alert(1)">x</div></foreignObject></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><div contenteditable="true">x</div></foreignObject></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="javascript:alert(1)"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="java\tscript:alert(1)"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a xlink:href="javascript:alert(1)"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="//evil.test/phish"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="https://example.test" download="a.exe"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><a href="https://example.test" rel="opener"><text>x</text></a></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><image href="https://evil.test/track.png"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/svg+xml;base64,PHN2Zz4="/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><use href="https://evil.test/sprite.svg#a"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>@import url("https://evil.test/a.css");</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>\\40 import "https://evil.test/a.css";</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>@layer \\/\\*;\n@import "/same-origin.css";</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>/* unclosed comment</style></svg>',
    `<svg xmlns="http://www.w3.org/2000/svg"><g style='content:"/*";position:fixed;inset:0;background:url("/probe")'></g></svg>`,
    `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='url("#/*"), url("/probe"), url("#*/")'/></svg>`,
    '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url("\\0#x"); }</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url("\\110000#x"); }</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url("\\d800#x"); }</style></svg>',
    `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='url("\\0#x")'/></svg>`,
    `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='url("\\110000#x")'/></svg>`,
    `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='image-set("/probe" 1x)'/></svg>`,
    `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='-webkit-image-set("/probe" 1x)'/></svg>`,
    '<svg xmlns="http://www.w3.org/2000/svg"><style>.a{fill:red}.b{position:fixed;inset:0</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url(https://evil.test/x.png); }</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { position: fixed; }</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><style>:host { display: block; }</style></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><g style="background: url(javascript:alert(1))"></g></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><rect fill="url(https://evil.test/g.svg#a)"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><set attributeName="href" to="javascript:alert(1)"/></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><g><animateMotion path="M0 0 L1 1"/></g></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><circle class="edge-step-dot" r="4"><animateTransform attributeName="href" type="scale" values="1;1" dur="1s" begin="0s" fill="remove"/></circle></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><circle class="edge-step-dot" r="4"><animateTransform attributeName="transform" type="scale" values="1;1" dur="1s" begin="0s" fill="remove" repeatCount="indefinite"/></circle></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><circle class="edge-step-dot" r="4"><animateTransform attributeName="transform" type="scale" values="1;1" dur="1s" begin="0s" fill="remove" xlink:href="#victim"/></circle></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><circle class="edge-step-dot" r="4"><animateMotion id="g-step_e1" path="M0 0 L10 10" dur="1s" begin="0s" fill="remove" repeatCount="indefinite"/></circle></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><circle class="edge-step-dot" r="4"><animateMotion id="g-step_e1" path="M0 0 L10 10" dur="1s" begin="0s" fill="remove" href="#victim"/></circle></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg"><path class="edge-step-highlight" d="M0 0 L10 10"><animateTransform attributeName="transform" type="rotate" values="0;360" dur="1s" begin="0s" fill="remove"/></path></svg>',
    '<svg xmlns="http://www.w3.org/2000/svg" xml:base="https://evil.test/"></svg>',
  ];

  for (const svg of rejectedSvgs) {
    const { host, mounted, innerHtmlWrites } = createFakeMountHost();
    assert.throws(
      () => mountSafeBenchmarkSvg(host, svg),
      `Expected unsafe SVG to be rejected: ${svg}`,
    );
    assert.equal(mounted.length, 0, `Host was mutated for unsafe SVG: ${svg}`);
    assert.equal(innerHtmlWrites(), 0);
  }
});

test("mountSafeBenchmarkSvg catches CSS parser-differential counterexamples on their exact security checks", () => {
  const cases: ReadonlyArray<readonly [string, RegExp]> = [
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>@layer \\/\\*;\n@import "/same-origin.css";</style></svg>',
      /external CSS resource references/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { fill: red; } /* unclosed</style></svg>',
      /malformed CSS comments/i,
    ],
    [
      `<svg xmlns="http://www.w3.org/2000/svg"><g style='content:"/*";position:fixed;inset:0;background:url("/probe")'></g></svg>`,
      /viewport-escaping CSS/i,
    ],
    [
      `<svg xmlns="http://www.w3.org/2000/svg"><g style='content:"/*";background:url("/probe")'></g></svg>`,
      /unsafe CSS URL references/i,
    ],
    [
      `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='url("#/*"), url("/probe"), url("#*/")'/></svg>`,
      /unsafe CSS URL references/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url("\\0#x"); }</style></svg>',
      /unsafe CSS URL references/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { background: url("\\110000#x"); }</style></svg>',
      /unsafe CSS URL references/i,
    ],
    [
      `<svg xmlns="http://www.w3.org/2000/svg"><rect mask='image-set("/probe" 1x)'/></svg>`,
      /unsafe CSS functions/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>.a{fill:red}.b{position:fixed;inset:0</style></svg>',
      /viewport-escaping CSS/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { fill: url(#a/*); position: fixed; inset: 0; background: url("/probe"); --x: */); }</style><rect width="10" height="10"/></svg>',
      /viewport-escaping CSS/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { fill: url(#a/*); background: url("/probe"); --x: */); }</style><rect width="10" height="10"/></svg>',
      /unsafe CSS URL references/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { fill: \\75rl(#a/*); position: fixed; inset: 0; background: url("/probe"); --x: */); }</style><rect width="10" height="10"/></svg>',
      /viewport-escaping CSS/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><style>rect { fill: \\75 rl(#a/*); background: url("/probe"); --x: */); }</style><rect width="10" height="10"/></svg>',
      /unsafe CSS URL references/i,
    ],
    [
      '<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10" mask="url(#a/*), url(/probe), url(#*/)"/></svg>',
      /unsafe CSS URL references/i,
    ],
  ];

  for (const [svg, expectedError] of cases) {
    const { host, mounted } = createFakeMountHost();
    assert.throws(() => mountSafeBenchmarkSvg(host, svg), expectedError);
    assert.equal(mounted.length, 0);
  }
});

test("validateSafeBenchmarkSvgElement rejects non-text children in style and processing instructions", () => {
  const styleWithElement = new FakeElement("svg", SVG_NS);
  const style = new FakeElement("style", SVG_NS);
  style.appendChild(new FakeElement("script", SVG_NS));
  styleWithElement.appendChild(style);
  assert.throws(() =>
    validateSafeBenchmarkSvgElement(styleWithElement as unknown as Element),
  );

  const svgWithPi = new FakeElement("svg", SVG_NS);
  svgWithPi.appendChild(new FakeNode(7, "xml-stylesheet"));
  assert.throws(() =>
    validateSafeBenchmarkSvgElement(svgWithPi as unknown as Element),
  );
});

class FakeNode {
  readonly childNodes: FakeNode[] = [];
  readonly nodeType: number;
  readonly nodeValue: string | null;

  constructor(nodeType: number, nodeValue: string | null = null) {
    this.nodeType = nodeType;
    this.nodeValue = nodeValue;
  }

  appendChild(node: FakeNode): void {
    this.childNodes.push(node);
  }
}

class FakeAttribute {
  readonly localName: string;
  readonly name: string;
  readonly namespaceURI: string | null;
  value: string;

  constructor(name: string, value: string, namespaceURI: string | null = null) {
    this.name = name;
    const colon = name.indexOf(":");
    this.localName = colon >= 0 ? name.slice(colon + 1) : name;
    this.namespaceURI = namespaceURI;
    this.value = value;
  }
}

class FakeElement extends FakeNode {
  readonly attributes: FakeAttribute[] = [];
  readonly localName: string;
  readonly namespaceURI: string | null;

  constructor(tagName: string, namespaceURI: string | null) {
    super(1, null);
    const colon = tagName.indexOf(":");
    this.localName = colon >= 0 ? tagName.slice(colon + 1) : tagName;
    this.namespaceURI = namespaceURI;
  }

  get childElementCount(): number {
    return this.childNodes.filter((node) => node.nodeType === 1).length;
  }

  get firstElementChild(): FakeElement | null {
    return (
      (this.childNodes.find((node) => node.nodeType === 1) as
        | FakeElement
        | undefined) ?? null
    );
  }

  get textContent(): string {
    return this.childNodes
      .map((child) =>
        child instanceof FakeElement
          ? child.textContent
          : (child.nodeValue ?? ""),
      )
      .join("");
  }

  setAttribute(name: string, value: string): void {
    const lower = name.toLowerCase();
    const ns = lower.startsWith("xlink:") ? XLINK_NS : null;
    const existing = this.attributes.find(
      (attribute) => attribute.name.toLowerCase() === lower,
    );
    if (existing) {
      existing.value = value;
    } else {
      this.attributes.push(new FakeAttribute(name, value, ns));
    }
  }

  getAttribute(name: string): string | null {
    const lower = name.toLowerCase();
    return (
      this.attributes.find((attribute) => attribute.name.toLowerCase() === lower)
        ?.value ?? null
    );
  }

  getAttributeNS(namespace: string | null, localName: string): string | null {
    const lower = localName.toLowerCase();
    return (
      this.attributes.find(
        (attribute) =>
          attribute.namespaceURI === namespace &&
          attribute.localName.toLowerCase() === lower,
      )?.value ?? null
    );
  }

  querySelector(selector: string): FakeElement | null {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  querySelectorAll(selector: string): FakeElement[] {
    const target = selector.toLowerCase();
    const found: FakeElement[] = [];
    const visit = (node: FakeElement) => {
      for (const child of node.childNodes) {
        if (child instanceof FakeElement) {
          if (child.localName.toLowerCase() === target) found.push(child);
          visit(child);
        }
      }
    };
    visit(this);
    return found;
  }

  cloneDeep(): FakeElement {
    const copy = new FakeElement(this.localName, this.namespaceURI);
    for (const attribute of this.attributes) {
      copy.attributes.push(
        new FakeAttribute(
          attribute.name,
          attribute.value,
          attribute.namespaceURI,
        ),
      );
    }
    for (const child of this.childNodes) {
      if (child instanceof FakeElement) copy.appendChild(child.cloneDeep());
      else copy.appendChild(new FakeNode(child.nodeType, child.nodeValue));
    }
    return copy;
  }
}

class MiniDomParser {
  parseFromString(markup: string, mimeType: string) {
    const isXml = mimeType === "image/svg+xml";
    const head = new FakeElement("head", HTML_NS);
    const body = new FakeElement("body", HTML_NS);
    const rootContainer = isXml ? new FakeElement("#document", null) : body;
    const stack: FakeElement[] = [rootContainer];
    const voidHtml = new Set(["br", "img", "hr", "meta", "link", "input"]);
    let cursor = 0;
    let parseError = false;

    while (cursor < markup.length) {
      const lt = markup.indexOf("<", cursor);
      if (lt < 0) {
        const text = markup.slice(cursor);
        if (text) stack[stack.length - 1]!.appendChild(new FakeNode(3, text));
        break;
      }
      if (lt > cursor) {
        stack[stack.length - 1]!.appendChild(
          new FakeNode(3, markup.slice(cursor, lt)),
        );
      }
      if (markup.startsWith("<!--", lt)) {
        const close = markup.indexOf("-->", lt + 4);
        if (close < 0) {
          parseError = true;
          break;
        }
        stack[stack.length - 1]!.appendChild(
          new FakeNode(8, markup.slice(lt + 4, close)),
        );
        cursor = close + 3;
        continue;
      }
      const gt = markup.indexOf(">", lt + 1);
      if (gt < 0) {
        parseError = true;
        break;
      }
      const rawTag = markup.slice(lt + 1, gt).trim();
      cursor = gt + 1;
      if (rawTag.startsWith("/")) {
        const closingName = rawTag.slice(1).trim().toLowerCase();
        const closingLocal = closingName.includes(":")
          ? closingName.slice(closingName.indexOf(":") + 1)
          : closingName;
        if (
          stack.length > 1 &&
          stack[stack.length - 1]!.localName.toLowerCase() === closingLocal
        ) {
          stack.pop();
        } else if (isXml) {
          parseError = true;
          break;
        }
        continue;
      }

      const selfClosing = rawTag.endsWith("/");
      const tagBody = selfClosing ? rawTag.slice(0, -1).trim() : rawTag;
      const spaceIdx = tagBody.search(/\s/u);
      const rawName = spaceIdx < 0 ? tagBody : tagBody.slice(0, spaceIdx);
      const attrSource = spaceIdx < 0 ? "" : tagBody.slice(spaceIdx + 1);
      const parent = stack[stack.length - 1]!;
      const rawLower = rawName.toLowerCase();

      let namespace: string | null;
      if (isXml) {
        namespace = rawLower.startsWith("svg:") || rawLower === "svg" ? SVG_NS : parent.namespaceURI;
      } else if (rawLower === "svg") {
        namespace = SVG_NS;
      } else if (rawLower.includes(":")) {
        namespace = HTML_NS;
      } else if (parent.localName.toLowerCase() === "foreignobject") {
        namespace = HTML_NS;
      } else {
        namespace = parent.namespaceURI === SVG_NS ? SVG_NS : HTML_NS;
      }

      const element = new FakeElement(rawName, namespace);
      const attrRegex = /([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/gu;
      for (const match of attrSource.matchAll(attrRegex)) {
        const attrName = match[1];
        if (!attrName) continue;
        const attrValue = match[2] ?? match[3] ?? match[4] ?? "";
        element.setAttribute(attrName, attrValue);
      }

      if (
        !isXml &&
        parent === body &&
        body.childElementCount === 0 &&
        (rawLower === "script" || rawLower === "style" || rawLower === "link" || rawLower === "base" || rawLower === "meta")
      ) {
        head.appendChild(element);
      } else {
        parent.appendChild(element);
      }

      const isVoid = !isXml && namespace === HTML_NS && voidHtml.has(rawLower);
      if (!selfClosing && !isVoid) {
        stack.push(element);
      }
    }

    if (isXml) {
      const documentElement =
        parseError || stack.length !== 1
          ? new FakeElement("parsererror", HTML_NS)
          : rootContainer.firstElementChild;
      return {
        doctype: null,
        childNodes: rootContainer.childNodes,
        documentElement,
        querySelector(selector: string) {
          if (
            selector === "parsererror" &&
            documentElement?.localName === "parsererror"
          ) {
            return documentElement;
          }
          return documentElement?.querySelector(selector) ?? null;
        },
      };
    }

    return { head, body };
  }
}

function createFakeMountHost() {
  const mounted: unknown[] = [];
  let innerHtmlWriteCount = 0;
  const ownerDocument = {
    defaultView: { DOMParser: MiniDomParser },
    importNode(node: FakeElement) {
      return node.cloneDeep();
    },
  };
  const host = {
    ownerDocument,
    replaceChildren(...nodes: unknown[]) {
      mounted.length = 0;
      mounted.push(...nodes);
    },
    get innerHTML() {
      return "";
    },
    set innerHTML(_value: string) {
      innerHtmlWriteCount += 1;
      throw new Error("innerHTML must not be used for benchmark SVG mounting.");
    },
  };
  return {
    host: host as unknown as HTMLElement,
    mounted,
    innerHtmlWrites: () => innerHtmlWriteCount,
  };
}
