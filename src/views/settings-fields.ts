import { t } from "../core/i18n";
import type { AudioSettings } from "../core/ipc";
import { chevronUp } from "../components/chevron";
import type { AppearanceSettings } from "../core/appearance-settings";

type TextKey = Parameters<typeof t>[0];
type BooleanAudioKey = {
  [K in keyof AudioSettings]: AudioSettings[K] extends boolean ? K : never;
}[keyof AudioSettings];
type NumberAudioKey = {
  [K in keyof AudioSettings]: AudioSettings[K] extends number ? K : never;
}[keyof AudioSettings];
type DivePresetKey =
  "language_affinity_preset" | "popularity_preset" | "genre_affinity_preset" | "discovery_preset";

interface Option<T> {
  value: T;
  label: TextKey;
}

type SegmentedOption = { value: number; caption?: TextKey; tooltip?: string } & (
  { label: TextKey; literal?: false } | { label: string; literal: true }
);

type Field =
  | { type: "language"; id: string; label: TextKey; options: Option<string>[] }
  | { type: "dive-toggle"; id: string; label: TextKey; hint: TextKey }
  | { type: "dive-experimental-toggle"; id: string; label: TextKey; hint: TextKey }
  | {
      type: "dive-preset";
      id: string;
      label: TextKey;
      key: DivePresetKey;
      options: Option<string>[];
    }
  | {
      type: "toggle";
      id: string;
      label: TextKey;
      hint: TextKey;
      key: BooleanAudioKey;
      enabledBy?: BooleanAudioKey;
    }
  | {
      type: "appearance-toggle";
      id: string;
      label: TextKey;
      hint: TextKey;
      key: keyof AppearanceSettings;
      enabledBy?: keyof AppearanceSettings;
    }
  | {
      type: "segmented";
      label: TextKey;
      hint?: TextKey;
      key: NumberAudioKey;
      tolerance: number;
      enabledBy?: BooleanAudioKey;
      options: SegmentedOption[];
    };

type SettingsIcon = "language" | "appearance" | "audio" | "services";

export const settingsSections: { title: TextKey; icon: SettingsIcon; fields: Field[] }[] = [
  {
    title: "general",
    icon: "language",
    fields: [
      { type: "dive-toggle", id: "general-dive", label: "dive", hint: "diveSettingsHint" },
      {
        type: "dive-experimental-toggle",
        id: "dive-russian-rotor",
        label: "diveRussianRotor",
        hint: "diveRussianRotorWarning",
      },
      {
        type: "dive-preset",
        id: "dive-language-affinity",
        label: "diveLanguageAffinity",
        key: "language_affinity_preset",
        options: [
          { value: "flexible", label: "diveFlexible" },
          { value: "balanced", label: "balanced" },
          { value: "source_language", label: "diveSourceLanguage" },
        ],
      },
      {
        type: "dive-preset",
        id: "dive-popularity",
        label: "divePopularity",
        key: "popularity_preset",
        options: [
          { value: "niche", label: "diveNiche" },
          { value: "balanced", label: "balanced" },
          { value: "popular", label: "divePopular" },
        ],
      },
      {
        type: "dive-preset",
        id: "dive-genre-affinity",
        label: "diveGenreAffinity",
        key: "genre_affinity_preset",
        options: [
          { value: "broad", label: "diveBroad" },
          { value: "balanced", label: "balanced" },
          { value: "strict", label: "diveStrict" },
        ],
      },
      {
        type: "dive-preset",
        id: "dive-discovery",
        label: "diveDiscovery",
        key: "discovery_preset",
        options: [
          { value: "familiar", label: "diveFamiliar" },
          { value: "balanced", label: "balanced" },
          { value: "exploratory", label: "diveExploratory" },
        ],
      },
      {
        type: "language",
        id: "interface-language",
        label: "language",
        options: [
          { value: "ru", label: "russian" },
          { value: "en", label: "english" },
        ],
      },
    ],
  },
  {
    title: "appearance",
    icon: "appearance",
    fields: [
      {
        type: "appearance-toggle",
        id: "appearance-design",
        label: "design",
        hint: "designHint",
        key: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-adaptive-color",
        label: "adaptiveColor",
        hint: "adaptiveColorHint",
        key: "adaptiveColor",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-background-gradient",
        label: "backgroundGradient",
        hint: "backgroundGradientHint",
        key: "backgroundGradient",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-blur",
        label: "blur",
        hint: "blurHint",
        key: "blur",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-flashlight",
        label: "flashlight",
        hint: "flashlightHint",
        key: "flashlight",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-glint",
        label: "glint",
        hint: "glintHint",
        key: "glint",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-tooltips",
        label: "tooltips",
        hint: "tooltipsHint",
        key: "tooltips",
        enabledBy: "design",
      },
      {
        type: "appearance-toggle",
        id: "appearance-animation",
        label: "animation",
        hint: "animationHint",
        key: "animations",
      },
      {
        type: "appearance-toggle",
        id: "appearance-cover-flash",
        label: "coverFlash",
        hint: "coverFlashHint",
        key: "coverFlash",
        enabledBy: "animations",
      },
      {
        type: "appearance-toggle",
        id: "appearance-background-flash",
        label: "backgroundFlash",
        hint: "backgroundFlashHint",
        key: "backgroundFlash",
        enabledBy: "animations",
      },
      {
        type: "appearance-toggle",
        id: "appearance-vinyl-spin",
        label: "vinylSpin",
        hint: "vinylSpinHint",
        key: "vinylSpin",
        enabledBy: "animations",
      },
      {
        type: "appearance-toggle",
        id: "appearance-pause-spectrum",
        label: "pauseSpectrum",
        hint: "pauseSpectrumHint",
        key: "pauseSpectrum",
        enabledBy: "animations",
      },
    ],
  },
  {
    title: "audio",
    icon: "audio",
    fields: [
      {
        type: "toggle",
        id: "audio-norm-toggle",
        label: "normalization",
        hint: "normalizationHint",
        key: "normalization_enabled",
      },
      {
        type: "segmented",
        label: "target",
        hint: "targetHint",
        key: "target_lufs",
        tolerance: 0.5,
        enabledBy: "normalization_enabled",
        options: [
          { value: -19, label: "quiet", tooltip: "-19 LUFS" },
          { value: -14, label: "balanced", tooltip: "-14 LUFS" },
          { value: -11, label: "loud", tooltip: "-11 LUFS" },
        ],
      },
      {
        type: "segmented",
        label: "strength",
        hint: "strengthHint",
        key: "normalization_strength",
        tolerance: 0.05,
        enabledBy: "normalization_enabled",
        options: [
          { value: 1, label: "full", tooltip: "100%" },
          { value: 0.5, label: "gentle", tooltip: "50%" },
          { value: 0.25, label: "subtle", tooltip: "25%" },
        ],
      },
      {
        type: "toggle",
        id: "audio-clip-toggle",
        label: "clipping",
        hint: "clippingHint",
        key: "prevent_clipping",
        enabledBy: "normalization_enabled",
      },
    ],
  },
];

export function renderConfirmationControl(label: string, confirmLabel: string): string {
  return `<span class="settings-view__language-value settings-view__confirmation-value"><span class="confirmation-label">${label}</span><span class="confirmation-prompt" aria-hidden="true">${confirmLabel}</span></span>`;
}

function renderSettingsHeading(title: TextKey, icon: SettingsIcon): string {
  return `<h2 class="settings-view__title"><button type="button" class="settings-view__section-toggle" aria-expanded="true" aria-controls="settings-section-${icon}" data-tooltip="${t("collapseSection")}" data-tooltip-persist><span class="settings-view__title-icon settings-view__title-icon--${icon}" aria-hidden="true"></span><span>${t(title)}</span>${chevronUp("settings-view__chevron")}</button></h2>`;
}

export function renderSettingsRow(options: {
  tag: "button" | "label";
  className?: string;
  attributes: string;
  title: string;
  hint: string;
  control: string;
}): string {
  return `<${options.tag} class="settings-view__toggle-row ${options.tag === "button" ? "settings-view__language" : ""} ${options.className ?? ""}" ${options.attributes}>
    <span class="settings-view__toggle-copy">
      <span class="settings-view__label marquee-viewport settings-view__marquee" data-text="${options.title}"><span>${options.title}</span></span>
      ${options.hint}
    </span>
    ${options.control}
  </${options.tag}>`;
}

export function renderSettingsFields(): string {
  return settingsSections
    .map(
      (section) => `
    <div class="settings-view__section" data-section="${section.icon}" data-search-keys="${section.title}">
      ${renderSettingsHeading(section.title, section.icon)}
      <div class="settings-view__section-body" id="settings-section-${section.icon}"><div class="settings-view__section-content">
      ${section.fields
        .map((field) => {
          if (field.type === "language")
            return renderSettingsRow({
              tag: "button",
              className: "settings-view__entry",
              attributes: `type="button" id="${field.id}" data-search-keys="${field.label} ${field.options.map((option) => option.label).join(" ")}"`,
              title: t(field.label),
              hint: '<span class="settings-view__hint marquee-viewport settings-view__marquee"><span class="settings-view__language-current"></span></span>',
              control: `<span class="settings-view__language-value">${t("switchLanguage")}</span>`,
            });
          if (
            field.type === "toggle" ||
            field.type === "appearance-toggle" ||
            field.type === "dive-toggle" ||
            field.type === "dive-experimental-toggle"
          )
            return renderSettingsRow({
              tag: "label",
              className: "settings-view__entry",
              attributes: `data-enabled-by="${"enabledBy" in field ? (field.enabledBy ?? "") : ""}" data-search-keys="${field.label} ${field.hint}" data-tooltip="${t("enable")}" data-tooltip-persist data-tooltip-anchor=".settings-view__switch-control"`,
              title: t(field.label),
              hint: `<span class="settings-view__hint marquee-viewport settings-view__marquee"><span>${t(field.hint)}</span></span>`,
              control: `<span class="settings-view__switch-control"><input id="${field.id}" class="settings-view__switch" type="checkbox" ${field.type === "dive-toggle" || field.type === "dive-experimental-toggle" ? "disabled" : `data-${field.type === "toggle" ? "audio" : "appearance"}-key="${field.key}"`} />${field.type === "appearance-toggle" && section.fields.some((item) => "enabledBy" in item && item.enabledBy === field.key) ? chevronUp("settings-view__switch-chevron") : '<span class="settings-view__disc" aria-hidden="true"></span>'}</span>`,
            });
          if (field.type === "dive-preset")
            return renderSettingsRow({
              tag: "button",
              className: "settings-view__entry",
              attributes: `type="button" id="${field.id}" data-enabled-by="general-dive" data-dive-key="${field.key}" data-search-keys="${field.label} ${field.options.map((option) => option.label).join(" ")}" disabled`,
              title: t(field.label),
              hint: "",
              control: `<span class="settings-view__language-value settings-view__dive-current"><span class="settings-view__dive-current-text">${field.key === "language_affinity_preset" ? t("diveSourceLanguage") : t("balanced")}</span></span>`,
            });
          return `
          <div class="settings-view__field settings-view__entry" data-enabled-by="${field.enabledBy ?? ""}" data-search-keys="${field.label} ${field.hint ?? ""} ${field.options.flatMap((option) => [option.literal ? "" : option.label, option.caption ?? ""]).join(" ")}">
            <div class="settings-view__toggle-copy">
              <span class="settings-view__label marquee-viewport settings-view__marquee"><span>${t(field.label)}</span></span>
              ${field.hint ? `<span class="settings-view__hint marquee-viewport settings-view__marquee"><span>${t(field.hint)}</span></span>` : ""}
            </div>
            <div class="settings-view__segmented" role="group" aria-label="${t(field.label)}">
              ${field.options
                .map(
                  (option) => `
                <button type="button" class="settings-view__seg-btn surface-button" data-audio-key="${field.key}" data-value="${option.value}" ${option.tooltip ? `data-tooltip="${option.tooltip}"` : ""}>
                  <span>${option.literal ? option.label : t(option.label)}</span>
                  ${option.caption ? `<span class="settings-view__seg-sub">${t(option.caption)}</span>` : ""}
                </button>`,
                )
                .join("")}
            </div>
          </div>`;
        })
        .join("")}
      </div></div>
    </div>`,
    )
    .join("");
}
