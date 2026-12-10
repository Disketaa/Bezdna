import type { t } from "./i18n";
import type { AudioSettings } from "./ipc";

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
      type: "segmented";
      label: TextKey;
      hint?: TextKey;
      key: NumberAudioKey;
      tolerance: number;
      enabledBy?: BooleanAudioKey;
      options: SegmentedOption[];
    };

export const settingsSections: { title: TextKey; fields: Field[] }[] = [
  {
    title: "general",
    fields: [
      { type: "dive-toggle", id: "general-dive", label: "dive", hint: "diveSettingsHint" },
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
    title: "audio",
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
