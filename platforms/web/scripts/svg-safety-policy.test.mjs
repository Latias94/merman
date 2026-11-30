import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import ts from "typescript";

import {
  assertGeneratedSvgSafetyPolicyCurrent,
  canonicalSvgSafetyPolicyPath,
} from "../../../scripts/svg-safety-policy.mjs";

const policySource = await readFile(canonicalSvgSafetyPolicyPath, "utf8");
const policyModule = ts.transpileModule(policySource, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
}).outputText;
const { assertSelfContainedSvgWithMessagePrefix, assertNavigableSvgWithMessagePrefix } =
  await import(`data:text/javascript;base64,${Buffer.from(policyModule).toString("base64")}`);
const validators = [assertSelfContainedSvgWithMessagePrefix, assertNavigableSvgWithMessagePrefix];

test("VS Code SVG safety policy is generated from the Web canonical policy", async () => {
  await assertGeneratedSvgSafetyPolicyCurrent();
});

test("SVG admission accepts shared comments and refuses divergent comment boundaries", () => {
  for (const validate of validators) {
    assert.doesNotThrow(() =>
      validate("<!-- generated > label --><svg><!-- note - ok --><text>label</text></svg><!---->", "test"),
    );
    for (const comment of ["<!--> note -->", "<!---> note -->", "<!--note--!> tail -->"]) {
      for (const svg of [`${comment}<svg/>`, `<svg>${comment}</svg>`, `<svg/>${comment}`]) {
        assert.throws(() => validate(svg, "test"), /malformed comments/);
      }
    }
  }
});

test("SVG admission refuses processing instructions and confines CDATA to SVG content", () => {
  for (const validate of validators) {
    for (const svg of ["<?note preview?><svg/>", "<svg><?note preview?></svg>", "<svg/><?note preview?>"]) {
      assert.throws(() => validate(svg, "test"), /processing instructions/);
    }

    const cdata = "<![CDATA[A < B & C > D]]>";
    assert.doesNotThrow(() => validate(`<svg><desc>${cdata}</desc><text>${cdata}</text></svg>`, "test"));
    for (const svg of [
      `${cdata}<svg/>`,
      `<s:svg xmlns:s="http://www.w3.org/2000/svg">${cdata}</s:svg>`,
      `<svg><foreignObject><div xmlns="http://www.w3.org/1999/xhtml">${cdata}</div></foreignObject></svg>`,
      `<svg><desc><a>${cdata}</a></desc></svg>`,
      `<svg><foreignObject><div/></foreignObject><text>${cdata}</text></svg>`,
    ]) {
      assert.throws(() => validate(svg, "test"), /CDATA outside/);
    }
  }
});

test("SVG admission pairs qualified style tags and still accepts HTML case fixups", () => {
  const svg = '<svg xmlns:s="http://www.w3.org/2000/svg" xmlns:t="http://www.w3.org/2000/svg">';
  for (const validate of validators) {
    assert.doesNotThrow(() => validate(`${svg}<s:style>text{fill:red}</s:style ></svg>`, "test"));
    assert.doesNotThrow(() => validate("<SVG><style>text{fill:red}</StYlE></SVG>", "test"));
    for (const close of ["</style>", "</t:style>", "</s:stylex>"]) {
      assert.throws(() => validate(`${svg}<s:style>text{fill:red}${close}</svg>`, "test"), /style must contain text only/);
    }
    assert.throws(() => validate(`${svg}<s:g></g></svg>`, "test"), /malformed SVG output/);
  }
});

test("SVG admission checks the full tag name before the element allowlist", () => {
  for (const validate of validators) {
    const namespaced = '<s-v1:svg xmlns:s-v1="http://www.w3.org/2000/svg">';
    assert.doesNotThrow(() => validate(`${namespaced}<s-v1:g/></s-v1:svg>`, "test"));
    for (const name of ["1:g", "_prefix:g", "s:x:g", "s!:g"]) {
      assert.throws(() => validate(`<svg><${name}/></svg>`, "test"), /malformed SVG output/);
    }
  }
});
