import assert from "node:assert/strict";
import test from "node:test";

import type { ThemeDocumentV2 } from "@mermanjs/web";

import {
  colorInputValue, compatibleAppearancePreference, effectiveSeed, usesClassicDiagramFont, withBasePreset, withBodyFamily,
  withThemeColor, workshopTextures,
} from "../components/theme-panel/authoring.ts";
import { resolvedThemeFixture, themeCatalogFixture, themeDocumentFixture } from "../lib/theme-appearance.test-fixture.ts";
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

test("only a classic theme shows the classic diagram font control", () => {
  const classic = { themePresetId: null, themeDocumentJson: null };
  assert.equal(usesClassicDiagramFont(classic), true);
  assert.equal(usesClassicDiagramFont({ ...classic, themePresetId: "studio" }), false);
  assert.equal(usesClassicDiagramFont({ ...classic, themeDocumentJson: '{"schema_version":2}' }), false);
});

test("dark color edits use compiler seed precedence and leave light unchanged", () => {
  const base = {
    ...themeDocumentFixture,
    seed: { ink: "#111111", accent: "#222222" },
  };
  const document = {
    schema_version: 2,
    extends: "studio",
    seed: { accent: "#888888" },
    appearances: {
      light: { seed: { accent: "#003377" } },
      dark: { seed: { surface: "#222244" } },
    },
  } satisfies ThemeDocumentV2;
  assert.deepEqual(effectiveSeed(document, base, "dark"), {
    ...base.appearances?.dark?.seed, accent: "#888888", surface: "#222244",
  });

  const updated = withThemeColor(document, base, "dark", "accent", "#66AAEE");
  assert.equal(effectiveSeed(updated, base, "dark").accent, "#66AAEE");
  assert.equal(updated.appearances?.dark?.seed?.surface, "#222244");
  assert.deepEqual(effectiveSeed(updated, base, "light"), effectiveSeed(document, base, "light"));
  assert.equal(updated.seed, document.seed);
});

test("editing a color with an inherited role override writes an appearance-specific role", () => {
  const base = { ...themeDocumentFixture, roles: { "surface.node": "#DDDDDD" } };
  const document = { schema_version: 2, extends: "studio", roles: { canvas: "#151515" } } satisfies ThemeDocumentV2;
  const canvas = withThemeColor(document, base, "dark", "canvas", "#202020");
  const surface = withThemeColor(canvas, base, "dark", "surface", "#303030");
  assert.deepEqual(surface.appearances?.dark?.roles, { canvas: "#202020", "surface.node": "#303030" });
  assert.equal(surface.appearances?.dark?.seed, undefined);
  assert.equal(surface.appearances?.light, undefined);
  assert.equal(surface.roles?.canvas, "#151515");
});

test("switching to a light-only preset prunes the dark layer and its default", () => {
  const catalog = themeCatalogFixture();
  const edited = { ...themeDocumentFixture, extends: "studio", default_appearance: "dark" } as const;
  const single = withBasePreset(edited, catalog.presets[1]);
  assert.equal(single.extends, "paper-cut");
  assert.equal(single.default_appearance, undefined);
  assert.deepEqual(single.appearances, { light: edited.appearances?.light });
  assert.equal(edited.appearances?.dark, themeDocumentFixture.appearances?.dark);
  assert.equal(compatibleAppearancePreference("dark", catalog.presets[1].appearances), "default");
  assert.equal(compatibleAppearancePreference("light", catalog.presets[1].appearances), "light");
  assert.equal(compatibleAppearancePreference("follow", catalog.presets[1].appearances), "follow");

  const darkOnly = { schema_version: 2, appearances: { dark: edited.appearances?.dark } } as const;
  assert.equal(withBasePreset(darkOnly, catalog.presets[1]).appearances, undefined);
});

test("choosing a body family preserves the title family and fallback stacks", () => {
  const typography = { body_family: "sans", title_family: "mono", sans: ["Inter", "sans-serif"] } as const;
  const document = { schema_version: 2, extends: "studio", typography } as const;
  assert.deepEqual(withBodyFamily(document, "serif").typography, { ...typography, body_family: "serif" });
  assert.deepEqual(withBodyFamily({ schema_version: 2, extends: "studio" }, "serif").typography, { body_family: "serif" });
});

test("color and texture controls accept authorable theme forms", () => {
  assert.equal(colorInputValue("#35a7"), "#3355aa");
  assert.equal(colorInputValue("#112233BB"), "#112233");
  const textures = workshopTextures("#35a");
  assert.deepEqual(textures.scanlines, [{ kind: "scanlines", step_px: 4 }]);
  assert.deepEqual(textures.radial_wash, [{ kind: "radial_wash", color: "#35a" }]);
});
