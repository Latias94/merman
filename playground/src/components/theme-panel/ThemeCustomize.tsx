import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { withAppearance } from "@/src/themes/authoring";
import type { ResolvedThemeV2, ThemeCatalog, ThemeDocumentV2 } from "@mermanjs/web";
import { colorInputValue, effectiveSeed, withBasePreset, withBodyFamily, withThemeColor, workshopTextures } from "./authoring";

export function ThemeCustomize({ catalog, document, base, resolved, onChange }: {
  readonly catalog: ThemeCatalog;
  readonly document: ThemeDocumentV2;
  readonly base?: ThemeDocumentV2;
  readonly resolved: ResolvedThemeV2;
  onChange(document: ThemeDocumentV2): void;
}) {
  const { t } = useTranslation();
  const { appearance, roles, typography, form, canvas } = resolved;
  const layer = document.appearances?.[appearance];
  const seed = effectiveSeed(document, base, appearance);
  const accent = seed.accent ?? roles["status.info"];
  const elevation = layer?.elevation ?? document.form?.elevation ?? base?.appearances?.[appearance]?.elevation ?? base?.form?.elevation ?? "flat";
  const texture = canvas.textures.length === 1 ? canvas.textures[0].kind : canvas.textures.length ? "custom" : "none";
  const textures = workshopTextures(accent);
  const textureChoices = (Object.keys(textures) as (keyof typeof textures)[])
    .map((value) => [value, t(`themeWorkshop.textures.${value}`)] as const);
  const fontChoices = (["sans", "serif", "mono"] as const)
    .map((value) => [value, t(`themeWorkshop.fonts.${value}`)] as const);

  return <div className="grid gap-3" data-testid="theme-customize">
    <ControlGroup title={t("themeWorkshop.groups.base")}>
      <Choice label={t("themeWorkshop.base")} value={document.extends ?? ""}
        choices={[["", t("themeWorkshop.standalone")], ...catalog.presets.map((preset) => [preset.id, preset.name] as const)]}
        onChange={(value) => {
          const preset = catalog.presets.find(({ id }) => id === value);
          if (preset) onChange(withBasePreset(document, preset));
        }} />
      <div className="grid grid-cols-3 gap-2">
        {([["accent", accent], ["canvas", roles.canvas], ["surface", roles["surface.node"]]] as const).map(([key, paint]) => {
          const color = typeof paint === "string" ? paint : paint.stops[0]?.color;
          return <label key={key} className="grid gap-1.5 text-xs">
            {t(`themeWorkshop.colors.${key}`)}
            <input type="color" className="h-8 w-full cursor-pointer rounded border bg-background p-0.5"
              value={colorInputValue(color)} onChange={(event) => onChange(withThemeColor(document, base, appearance, key, event.target.value))} />
          </label>;
        })}
      </div>
    </ControlGroup>
    <ControlGroup title={t("themeWorkshop.groups.typography")}>
      <Choice label={t("themeWorkshop.font")} value={typography.body_family} choices={fontChoices}
        onChange={(value) => onChange(withBodyFamily(document, value))} />
      <Choice label={t("themeWorkshop.headingFont")} value={typography.title_family} choices={fontChoices}
        onChange={(value) => onChange({ ...document, typography: { ...document.typography, title_family: value } })} />
      <Slider label={t("themeWorkshop.fontSize")} value={typography.base_size_px} min={10} max={24}
        onChange={(value) => onChange({ ...document, typography: { ...document.typography, base_size_px: value } })} />
    </ControlGroup>
    <ControlGroup title={t("themeWorkshop.groups.form")}>
      {([
        ["density", form.density, ["compact", "balanced", "airy"]],
        ["edge_style", form.edge_style, ["curved", "orthogonal", "straight", "sketch"]],
        ["marker_style", form.marker_style, ["stealth", "filled", "open", "classic"]],
      ] as const).map(([key, value, options]) => <Choice key={key} label={t(`themeWorkshop.form.${key}`)} value={value}
        choices={options.map((entry) => [entry, t(`themeWorkshop.values.${entry}`)])}
        onChange={(next) => onChange({ ...document, form: { ...document.form, [key]: next } })} />)}
      <Slider label={t("themeWorkshop.radius")} value={form.radius} min={0} max={24}
        onChange={(value) => onChange({ ...document, form: { ...document.form, radius: value } })} />
      <Choice label={t("themeWorkshop.shadow")} value={typeof elevation === "string" ? elevation : "custom"}
        choices={(["flat", "soft", "crisp"] as const).map((value) => [value, t(`themeWorkshop.values.${value}`)])}
        onChange={(value) => onChange(withAppearance(document, appearance, { elevation: value }))} />
    </ControlGroup>
    <ControlGroup title={t("themeWorkshop.groups.texture")}>
      <Choice label={t("themeWorkshop.pattern")} value={texture}
        choices={textureChoices}
        onChange={(value) => onChange(withAppearance(document, appearance, { canvas: { ...layer?.canvas, textures: textures[value] } }))} />
    </ControlGroup>
  </div>;
}

function ControlGroup({ title, children }: { title: string; children: ReactNode }) {
  return <fieldset className="min-w-0 space-y-3 rounded-lg border bg-card/50 px-3 pb-3 pt-1">
    <legend className="px-1 text-xs font-semibold">{title}</legend>
    {children}
  </fieldset>;
}

function Choice<Value extends string>({ label, value, choices, onChange }: {
  label: string; value: string; choices: readonly (readonly [Value, string])[]; onChange(value: Value): void;
}) {
  const { t } = useTranslation();
  return <label className="grid gap-1.5 text-xs">
    {label}
    <select value={value} className="h-8 w-full min-w-0 rounded-md border bg-background px-2 text-xs"
      onChange={(event) => {
        const choice = choices.find(([key]) => key === event.target.value);
        if (choice) onChange(choice[0]);
      }}>
      {!choices.some(([key]) => key === value) && <option value={value} disabled>{t("themeWorkshop.customValue")}</option>}
      {choices.map(([key, name]) => <option key={key} value={key} disabled={key === ""}>{name}</option>)}
    </select>
  </label>;
}

function Slider({ label, value, min, max, onChange }: {
  label: string; value: number; min: number; max: number; onChange(value: number): void;
}) {
  return <label className="grid grid-cols-[1fr_auto] gap-1.5 text-xs">
    <span>{label}</span><span className="tabular-nums text-muted-foreground" aria-hidden="true">{value} px</span>
    <input type="range" min={min} max={max} step={1} value={value} aria-valuetext={`${value} px`}
      className="col-span-2 w-full accent-primary" onChange={(event) => onChange(event.target.valueAsNumber)} />
  </label>;
}
