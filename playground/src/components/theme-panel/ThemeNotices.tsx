import { useTranslation } from "react-i18next";

import type { ThemeAppearance, ThemeOutcome } from "@mermanjs/web";

type WorkshopNotice = ThemeOutcome["notices"][number] | {
  readonly kind: "appearance_polarity_mismatch";
  readonly appearance: ThemeAppearance;
  readonly family?: string;
};

export function ThemeNotices({ notices }: { notices: readonly WorkshopNotice[] }) {
  const { t } = useTranslation();
  const messages = Array.from(new Set(notices.map((notice) => {
    if (typeof notice === "string") return notice;
    switch (notice.kind) {
      case "low_contrast":
        return t("themeWorkshop.lowContrast", {
          foreground: notice.foreground, background: notice.background,
          ratio: notice.ratio.toFixed(2), minimum: notice.minimum,
        });
      case "contrast_adjusted":
        return t("themeWorkshop.adjusted", { foreground: notice.foreground, color: notice.color });
      case "appearance_polarity_mismatch":
        return t(notice.family ? "themeWorkshop.familyCanvasPolarity" : "themeWorkshop.canvasPolarity", {
          appearance: t(`appearanceMode.${notice.appearance}`), family: notice.family,
        });
    }
  })));
  if (!messages.length) return null;
  return <details className="text-xs text-muted-foreground">
    <summary className="cursor-pointer">{t("themeWorkshop.notices", { count: messages.length })}</summary>
    <ul className="mt-1 list-disc space-y-1 pl-4">
      {messages.map((message) => <li key={message} className="break-words">{message}</li>)}
    </ul>
  </details>;
}
