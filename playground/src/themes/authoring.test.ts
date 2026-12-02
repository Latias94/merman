import assert from "node:assert/strict";
import test from "node:test";

import { resolvedThemeFixture, themeDocumentFixture } from "../lib/theme-appearance.test-fixture.ts";
import { contrastGrade, withAppearance } from "./authoring.ts";

test("withAppearance patches one appearance layer without mutating siblings", () => {
  const updated = withAppearance(themeDocumentFixture, "dark", {
    roles: { "text.muted": "#B0C4D4" },
  });
  assert.deepEqual(updated.appearances?.dark?.roles, { "text.muted": "#B0C4D4" });
  assert.deepEqual(updated.appearances?.light, themeDocumentFixture.appearances?.light);
  assert.equal(themeDocumentFixture.appearances?.dark?.roles, undefined);
});

test("contrastGrade delegates to the Rust resolve-theme grade with notice fallback", () => {
  assert.equal(
    contrastGrade({ ok: true, resolved: resolvedThemeFixture, notices: [], contrast_grade: "AAA" }),
    "AAA",
  );
  assert.equal(
    contrastGrade({ ok: true, resolved: resolvedThemeFixture, notices: [], contrast_grade: "AA" }),
    "AA",
  );
  assert.equal(
    contrastGrade({
      ok: true,
      resolved: resolvedThemeFixture,
      notices: [
        { kind: "low_contrast", foreground: "text.primary", background: "canvas", ratio: 2, minimum: 4.5 },
      ],
      contrast_grade: "warning",
    }),
    "warning",
  );
  // Fallback when talking to an artifact that predates `contrast_grade`.
  assert.equal(
    contrastGrade({ ok: true, resolved: resolvedThemeFixture, notices: [] }),
    "AA",
  );
  assert.equal(
    contrastGrade({
      ok: true,
      resolved: resolvedThemeFixture,
      notices: [
        { kind: "low_contrast", foreground: "text.primary", background: "canvas", ratio: 2, minimum: 4.5 },
      ],
    }),
    "warning",
  );
});
