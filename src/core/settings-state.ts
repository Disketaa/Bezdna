import { setLanguage, type Language } from "./i18n";
import { settingsSections } from "./settings-fields";
import { matchesSettingsSearch } from "./settings-search";
import {
  player,
  type AudioSettings,
  type DiveConfig,
  type RecommendationSettingsSnapshot,
  type YandexAuthStatus,
} from "./ipc";

const DEFAULT_AUDIO_SETTINGS: AudioSettings = {
  normalization_enabled: true,
  target_lufs: -14,
  normalization_strength: 0.25,
  prevent_clipping: true,
  max_gain_db: 12,
  ceiling_dbtp: -1,
};

export class SettingsState extends EventTarget {
  hidden = true;
  diveEnabled = false;
  diveAvailable = false;
  diveConfig: DiveConfig | null = null;
  audioSettings: AudioSettings = { ...DEFAULT_AUDIO_SETTINGS };
  recommendation: RecommendationSettingsSnapshot | null = null;
  yandexStatus: YandexAuthStatus | null = null;
  searchQuery = "";
  private readonly pendingPresets = new Set<keyof DiveConfig>();
  private yandexRequest = 0;
  private yandexPollTimer: ReturnType<typeof setTimeout> | null = null;

  async refresh(): Promise<void> {
    const config = player
      .getDiveConfig()
      .then((value) => {
        this.diveConfig = value;
      })
      .catch(() => {});
    const settings = Promise.all([player.getRecommendationSettings(), player.getAudioSettings()])
      .then(([recommendation, audio]) => {
        this.recommendation = recommendation;
        this.audioSettings = audio;
      })
      .catch(() => {});
    await Promise.all([config, settings, this.refreshYandex()]);
    this.dispatchEvent(new Event("settings-refreshed"));
  }

  setDiveState(enabled: boolean, available = true): void {
    this.diveEnabled = enabled;
    this.diveAvailable = available;
  }

  requestDive(enabled: boolean): void {
    this.setDiveState(enabled, false);
    this.dispatchEvent(new CustomEvent("dive-changed", { detail: { enabled } }));
  }

  setLanguage(language: Language): void {
    setLanguage(language);
  }

  async setAudio(settings: AudioSettings): Promise<void> {
    this.audioSettings = settings;
    try {
      this.audioSettings = await player.setAudioSettings(settings);
    } catch {
      /* Retain the current session value. */
    }
  }

  async setPreset<
    K extends
      | "popularity_preset"
      | "genre_affinity_preset"
      | "discovery_preset"
      | "language_affinity_preset",
  >(key: K, value: DiveConfig[K]): Promise<boolean> {
    if (this.pendingPresets.has(key)) return false;
    this.pendingPresets.add(key);
    try {
      const config =
        key === "popularity_preset"
          ? await player.setDivePopularityPreset(value as DiveConfig["popularity_preset"])
          : key === "genre_affinity_preset"
            ? await player.setDiveGenreAffinityPreset(value as DiveConfig["genre_affinity_preset"])
            : key === "discovery_preset"
              ? await player.setDiveDiscoveryPreset(value as DiveConfig["discovery_preset"])
              : await player.setDiveLanguageAffinityPreset(
                  value as DiveConfig["language_affinity_preset"],
                );
      this.diveConfig = config;
      return true;
    } catch {
      return false;
    } finally {
      this.pendingPresets.delete(key);
    }
  }

  isPresetPending(key: keyof DiveConfig): boolean {
    return this.pendingPresets.has(key);
  }

  async setExperimentalRussianRotor(enabled: boolean): Promise<void> {
    this.diveConfig = await player.setExperimentalRussianRotor(enabled);
  }

  async setToken(token: string | null): Promise<boolean> {
    try {
      this.recommendation = await player.setListenBrainzToken(token);
      this.dispatchEvent(new CustomEvent("settings-updated", { detail: this.recommendation }));
      return true;
    } catch {
      return false;
    }
  }

  async connectListenBrainz(token: string): Promise<boolean> {
    const trimmed = token.trim();
    if (!trimmed) return false;
    try {
      if (!(await player.listenBrainzValidateToken(trimmed))) return false;
      return await this.setToken(trimmed);
    } catch {
      return false;
    }
  }

  async openListenBrainzPage(page: "register" | "settings"): Promise<void> {
    await player.listenBrainzOpenPage(page);
  }

  async clearCollectedData(): Promise<void> {
    this.recommendation = await player.clearRecommendationData();
    this.dispatchEvent(new CustomEvent("settings-updated", { detail: this.recommendation }));
  }

  async refreshYandex(): Promise<void> {
    const request = ++this.yandexRequest;
    try {
      const status = await player.yandexAuthStatus();
      if (request === this.yandexRequest) this.yandexStatus = status;
    } catch {
      /* Keep the last known status. */
    }
  }

  async disconnectYandex(): Promise<void> {
    const request = ++this.yandexRequest;
    if (this.yandexPollTimer) clearTimeout(this.yandexPollTimer);
    this.yandexPollTimer = null;
    const status = await player.yandexAuthDisconnect();
    if (request === this.yandexRequest) this.yandexStatus = status;
  }

  async startYandex(): Promise<void> {
    const request = ++this.yandexRequest;
    const status = await player.yandexAuthStart();
    if (request === this.yandexRequest) this.applyYandexStatus(status, request);
  }

  private applyYandexStatus(status: YandexAuthStatus, request: number): void {
    this.yandexStatus = status;
    this.dispatchEvent(new Event("yandex-status"));
    if (this.yandexPollTimer) clearTimeout(this.yandexPollTimer);
    this.yandexPollTimer = null;
    if (status.status === "starting" || status.status === "pending") {
      this.yandexPollTimer = setTimeout(() => {
        void player
          .yandexAuthStatus()
          .then((next) => {
            if (request === this.yandexRequest) this.applyYandexStatus(next, request);
          })
          .catch(() => {
            if (request === this.yandexRequest) this.dispatchEvent(new Event("yandex-error"));
          });
      }, 1500);
    }
  }

  dispose(): void {
    this.yandexRequest += 1;
    if (this.yandexPollTimer) clearTimeout(this.yandexPollTimer);
    this.yandexPollTimer = null;
  }

  async openYandexBrowser(): Promise<void> {
    await player.yandexAuthOpenBrowser();
  }

  searchSettings(query: string): void {
    this.searchQuery = query;
  }

  get matchingSections(): typeof settingsSections {
    return settingsSections
      .map((section) => ({
        ...section,
        fields: section.fields.filter((field) =>
          matchesSettingsSearch(
            this.searchQuery,
            `${section.title} ${field.label} ${"hint" in field ? field.hint : ""}`,
          ),
        ),
      }))
      .filter((section) => section.fields.length > 0);
  }
  focusSearch(): void {
    this.dispatchEvent(new Event("focus-settings-search"));
  }
}
