import { Component } from "../core/component";
import { getLanguage, setLanguage, t } from "../core/i18n";
import { syncScrollFade } from "../core/scroll-fade";
import { animateHeightFrom, animatePositionFrom, animateRiseIn } from "../core/page-transition";
import {
  player,
  type AudioSettings,
  type DiveConfig,
  type RecommendationSettingsSnapshot,
  type YandexAuthStatus,
} from "../core/ipc";
import "./settings-view.css";
import "../styles/scroll-fade.css";
import "../styles/glint.css";
import "../styles/confirmation.css";
import "../styles/surface-button.css";
import {
  renderConfirmationControl,
  renderSettingsFields,
  renderSettingsRow,
  settingsSections,
} from "./settings-fields";
import { matchesSettingsSearch } from "./settings-search";
import { getAppearanceSettings, saveAppearanceSettings } from "../core/appearance-settings";
import { createConfirmation } from "../core/confirmation";
import { attachMarquee } from "../core/marquee";
import "../styles/author-list.css";
import { chevronUp } from "../components/chevron";
import { openListenBrainzModal } from "../components/listenbrainz-modal";
import { openYandexModal } from "../components/yandex-modal";

const DEFAULT_AUDIO_SETTINGS: AudioSettings = {
  normalization_enabled: true,
  target_lufs: -14,
  normalization_strength: 0.25,
  prevent_clipping: true,
  max_gain_db: 12,
  ceiling_dbtp: -1,
};

const COLLAPSED_SECTIONS_KEY = "bezdna:settings-collapsed-sections";
const template = document.createElement("template");
template.innerHTML = `
  <div class="settings-view reveal-outline">
    ${renderSettingsFields()}

      <div class="settings-view__services-group">
      ${renderSettingsRow({ tag: "button", className: "settings-view__services-toggle", attributes: `type="button" aria-expanded="true" aria-controls="settings-main-services" data-tooltip="${t("collapseSection")}" data-tooltip-persist data-tooltip-anchor=".settings-view__switch-chevron"`, title: t("services"), hint: `<span class="settings-view__hint marquee-viewport settings-view__marquee"><span>${t("servicesHint")}</span></span>`, control: chevronUp("settings-view__switch-chevron") })}
      <div class="settings-view__section-body" id="settings-main-services"><div class="settings-view__section-content">
      <div class="settings-view__field settings-view__entry" data-enabled-by="main-services" data-search-keys="services yandexMusic">
      ${renderSettingsRow({ tag: "button", className: "settings-view__service", attributes: 'type="button" id="yandex-action" disabled', title: t("yandexMusic"), hint: `<span class="settings-view__hint marquee-viewport settings-view__marquee" role="status"><span id="yandex-status">${t("checking")}</span></span>`, control: renderConfirmationControl(t("connect"), t("confirmDisconnect")) })}
      </div>
      <div class="settings-view__field settings-view__entry" data-enabled-by="main-services" data-search-keys="services token tokenOptional">
        ${renderSettingsRow({ tag: "button", className: "settings-view__service", attributes: 'type="button" id="listenbrainz-action" disabled', title: "Listen Brainz", hint: `<span class="settings-view__hint marquee-viewport settings-view__marquee" role="status"><span id="listenbrainz-hint">${t("checking")}</span></span>`, control: renderConfirmationControl(t("connect"), t("confirmDisconnect")) })}
      </div>
      <div class="settings-view__field settings-view__entry" data-enabled-by="main-services" data-search-keys="services data profile dataDescription delete clear">
        ${renderSettingsRow({ tag: "button", className: "settings-view__action", attributes: 'type="button" id="data-clear-action" disabled', title: t("profile"), hint: `<span class="settings-view__hint settings-view__hint--stacked" role="status"><span class="marquee-viewport settings-view__marquee"><span>${t("dataDescription")}</span></span><span class="marquee-viewport settings-view__marquee"><span id="data-stats-hint">${t("loading")}</span></span></span>`, control: renderConfirmationControl(t("delete"), t("confirmDelete")) })}
      </div>
      </div></div></div>
    <div class="settings-view__empty" role="status" hidden>${t("noSettingsFound")}</div>
  </div>
`;

export class SettingsView extends Component {
  private hintEl: HTMLSpanElement | null = null;

  private audioSettings: AudioSettings = { ...DEFAULT_AUDIO_SETTINGS };
  private diveEnabled = false;
  private diveStateAvailable = false;
  private russianRotor = false;
  private russianRotorAvailable = false;
  private russianRotorPending = false;
  private russianRotorRevision = 0;
  private popularityPreset: DiveConfig["popularity_preset"] = "balanced";
  private popularityAvailable = false;
  private genreAffinityPreset: DiveConfig["genre_affinity_preset"] = "balanced";
  private discoveryPreset: DiveConfig["discovery_preset"] = "balanced";
  private genreAffinityAvailable = false;
  private discoveryAvailable = false;
  private languageAffinityPreset: DiveConfig["language_affinity_preset"] = "source_language";
  private languageAffinityAvailable = false;
  private appearanceSettings = getAppearanceSettings();
  private rendered = false;
  private yandexRequest = 0;
  private yandexConnected = false;
  private listenBrainzConnected = false;
  private confirmationResets: Array<() => void> = [];
  private scrollObserver: ResizeObserver | null = null;
  private sectionSetters = new Map<string, (expanded: boolean) => void>();
  private collapsedSections: string[] = ["appearance", "audio"];
  private lastSearchQuery: string | null = null;
  private servicesGroupExpanded = true;
  private setServicesExpanded: ((expanded: boolean) => void) | null = null;
  private marquees: ReturnType<typeof attachMarquee>[] = [];

  override connectedCallback(): void {
    super.connectedCallback();
    this.classList.add("scroll-container", "scroll-container--inset");
    for (const viewport of this.querySelectorAll<HTMLElement>(".settings-view__marquee")) {
      const content = viewport.firstElementChild;
      if (content instanceof HTMLElement) this.marquees.push(attachMarquee(viewport, content));
    }
    this.addEventListener("scroll", this.syncScrollFade, { passive: true });
    this.scrollObserver = new ResizeObserver(this.syncScrollFade);
    this.scrollObserver.observe(this);
    const content = this.querySelector<HTMLElement>(".settings-view");
    if (content) this.scrollObserver.observe(content);
    this.syncScrollFade();
    void this.refreshYandex();
  }

  disconnectedCallback(): void {
    this.yandexRequest++;
    this.confirmationResets.forEach((reset) => reset());
    this.marquees.forEach((marquee) => marquee.stop());
    this.marquees = [];
    this.removeEventListener("scroll", this.syncScrollFade);
    this.scrollObserver?.disconnect();
    this.scrollObserver = null;
  }

  private syncScrollFade = (): void => syncScrollFade(this);

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    const servicesGroup = this.querySelector<HTMLElement>(".settings-view__services-group");
    if (servicesGroup)
      this.querySelector<HTMLElement>(
        '[data-section="language"] .settings-view__section-content',
      )?.append(servicesGroup);

    try {
      const raw = localStorage.getItem(COLLAPSED_SECTIONS_KEY);
      if (raw !== null) {
        const saved: unknown = JSON.parse(raw);
        if (Array.isArray(saved))
          this.collapsedSections = saved.filter(
            (value): value is string => typeof value === "string",
          );
      }
    } catch {
      // Storage may be unavailable or contain invalid data.
    }
    const servicesToggle = this.querySelector<HTMLButtonElement>(".settings-view__services-toggle");
    const servicesBody = this.querySelector<HTMLElement>("#settings-main-services");
    const setServicesExpanded = (expanded: boolean): void => {
      servicesGroup?.classList.toggle("settings-view__section--collapsed", !expanded);
      servicesToggle?.setAttribute("aria-expanded", String(expanded));
      if (servicesToggle)
        servicesToggle.dataset.tooltip = t(expanded ? "collapseSection" : "expandSection");
      if (servicesBody) servicesBody.inert = !expanded;
    };
    this.setServicesExpanded = setServicesExpanded;
    this.servicesGroupExpanded = !this.collapsedSections.includes("main-services");
    setServicesExpanded(this.servicesGroupExpanded);
    servicesToggle?.addEventListener("click", () => {
      if (!servicesBody) return;
      const previousHeight = servicesBody.getBoundingClientRect().height;
      servicesBody.getAnimations().forEach((animation) => animation.cancel());
      this.servicesGroupExpanded = servicesToggle.getAttribute("aria-expanded") !== "true";
      setServicesExpanded(this.servicesGroupExpanded);
      const animation = animateHeightFrom(servicesBody, previousHeight);
      if (this.servicesGroupExpanded && servicesGroup) {
        this.scrollExpandedIntoView(
          servicesGroup,
          servicesGroup,
          animation,
          () => servicesToggle.getAttribute("aria-expanded") === "true",
        );
      }
      this.collapsedSections = this.collapsedSections.filter((value) => value !== "main-services");
      if (!this.servicesGroupExpanded) this.collapsedSections.push("main-services");
      try {
        localStorage.setItem(COLLAPSED_SECTIONS_KEY, JSON.stringify(this.collapsedSections));
      } catch {
        // Keep the current state when storage is unavailable.
      }
    });
    for (const section of this.querySelectorAll<HTMLElement>(
      ".settings-view__section[data-section]",
    )) {
      const id = section.dataset.section;
      const button = section.querySelector<HTMLButtonElement>(".settings-view__section-toggle");
      const body = section.querySelector<HTMLElement>(".settings-view__section-body");
      if (!id || !button || !body) continue;
      let animation: Animation | null = null;
      const setExpanded = (expanded: boolean): void => {
        section.classList.toggle("settings-view__section--collapsed", !expanded);
        button.setAttribute("aria-expanded", String(expanded));
        button.dataset.tooltip = t(expanded ? "collapseSection" : "expandSection");
        body.inert = !expanded;
      };
      this.sectionSetters.set(id, setExpanded);
      setExpanded(!this.collapsedSections.includes(id));
      button.addEventListener("click", () => {
        const previousHeight = body.getBoundingClientRect().height;
        animation?.cancel();
        const expanded = button.getAttribute("aria-expanded") !== "true";
        setExpanded(expanded);
        animation = animateHeightFrom(body, previousHeight);
        if (expanded) {
          this.scrollExpandedIntoView(
            section,
            section,
            animation,
            () => button.getAttribute("aria-expanded") === "true",
          );
        }
        this.collapsedSections = this.collapsedSections.filter((value) => value !== id);
        if (!expanded) this.collapsedSections.push(id);
        try {
          localStorage.setItem(COLLAPSED_SECTIONS_KEY, JSON.stringify(this.collapsedSections));
        } catch {
          // Keep the current state when storage is unavailable.
        }
      });
    }

    const language = this.querySelector<HTMLButtonElement>("#interface-language");
    if (language) {
      const field = settingsSections
        .flatMap((section) => section.fields)
        .find((item) => item.type === "language");
      const value = language.querySelector<HTMLElement>(".settings-view__language-current");
      const current = getLanguage();
      const option = field?.options.find((item) => item.value === current);
      if (value && option) value.textContent = t(option.label);
      language.addEventListener("click", () => setLanguage(current === "en" ? "ru" : "en"));
    }

    this.hintEl = this.querySelector<HTMLSpanElement>("#listenbrainz-hint");

    for (const section of settingsSections) {
      for (const field of section.fields) {
        if (field.type === "dive-toggle") {
          const input = this.querySelector<HTMLInputElement>(`#${field.id}`);
          input?.addEventListener("change", () => {
            input.classList.add("settings-view__switch--animated");
            this.setDiveState(input.checked, false);
            this.dispatchEvent(
              new CustomEvent("dive-changed", {
                detail: { enabled: input.checked },
                bubbles: true,
              }),
            );
          });
        } else if (field.type === "dive-experimental-toggle") {
          const input = this.querySelector<HTMLInputElement>(`#${field.id}`);
          input?.addEventListener("change", () => {
            if (this.russianRotorPending || !this.russianRotorAvailable) {
              this.renderDiveSettings();
              return;
            }
            const enabled = input.checked;
            this.russianRotorPending = true;
            this.russianRotorRevision++;
            this.renderDiveSettings();
            void player
              .setExperimentalRussianRotor(enabled)
              .then((config) => {
                this.russianRotor = config.experimental_russian_rotor;
              })
              .catch((error) => {
                console.error("Failed to save experimental Russian rotor setting:", error);
              })
              .finally(() => {
                this.russianRotorPending = false;
                this.russianRotorRevision++;
                this.renderDiveSettings();
              });
          });
        } else if (field.type === "dive-preset" && field.key === "popularity_preset") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(
            `button[data-dive-key="${field.key}"]`,
          )) {
            button.addEventListener("click", () => {
              const current = field.options.findIndex(
                (option) => option.value === this.popularityPreset,
              );
              const preset = field.options[(current + 1) % field.options.length]?.value;
              if (preset !== "niche" && preset !== "balanced" && preset !== "popular") return;
              this.popularityAvailable = false;
              this.renderDiveSettings();
              void player
                .setDivePopularityPreset(preset)
                .then((config) => {
                  this.popularityPreset = config.popularity_preset;
                })
                .catch(() => {
                  // Keep the last confirmed value when saving fails.
                })
                .finally(() => {
                  this.popularityAvailable = true;
                  this.renderDiveSettings();
                });
            });
          }
        } else if (field.type === "dive-preset" && field.key === "language_affinity_preset") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(
            `button[data-dive-key="${field.key}"]`,
          )) {
            button.addEventListener("click", () => {
              const current = field.options.findIndex(
                (option) => option.value === this.languageAffinityPreset,
              );
              const preset = field.options[(current + 1) % field.options.length]?.value;
              if (preset !== "flexible" && preset !== "balanced" && preset !== "source_language")
                return;
              this.languageAffinityAvailable = false;
              this.renderDiveSettings();
              void player
                .setDiveLanguageAffinityPreset(preset)
                .then((config) => {
                  this.languageAffinityPreset = config.language_affinity_preset;
                })
                .catch(() => {})
                .finally(() => {
                  this.languageAffinityAvailable = true;
                  this.renderDiveSettings();
                });
            });
          }
        } else if (
          field.type === "dive-preset" &&
          (field.key === "genre_affinity_preset" || field.key === "discovery_preset")
        ) {
          for (const button of this.querySelectorAll<HTMLButtonElement>(
            `button[data-dive-key="${field.key}"]`,
          )) {
            button.addEventListener("click", () => {
              if (field.key === "genre_affinity_preset") {
                const current = field.options.findIndex(
                  (option) => option.value === this.genreAffinityPreset,
                );
                const preset = field.options[(current + 1) % field.options.length]?.value;
                if (preset !== "broad" && preset !== "balanced" && preset !== "strict") return;
                this.genreAffinityAvailable = false;
                this.renderDiveSettings();
                void player
                  .setDiveGenreAffinityPreset(preset)
                  .then((config) => {
                    this.genreAffinityPreset = config.genre_affinity_preset;
                  })
                  .catch(() => {})
                  .finally(() => {
                    this.genreAffinityAvailable = true;
                    this.renderDiveSettings();
                  });
              } else {
                const current = field.options.findIndex(
                  (option) => option.value === this.discoveryPreset,
                );
                const preset = field.options[(current + 1) % field.options.length]?.value;
                if (preset !== "familiar" && preset !== "balanced" && preset !== "exploratory")
                  return;
                this.discoveryAvailable = false;
                this.renderDiveSettings();
                void player
                  .setDiveDiscoveryPreset(preset)
                  .then((config) => {
                    this.discoveryPreset = config.discovery_preset;
                  })
                  .catch(() => {})
                  .finally(() => {
                    this.discoveryAvailable = true;
                    this.renderDiveSettings();
                  });
              }
            });
          }
        } else if (field.type === "toggle") {
          const input = this.querySelector<HTMLInputElement>(`[data-audio-key="${field.key}"]`);
          input?.addEventListener("change", () => {
            input.classList.add("settings-view__switch--animated");
            this.audioSettings[field.key] = input.checked;
            const animation = this.renderAudioSettings(true);
            if (input.checked) {
              const row = input.closest<HTMLElement>(".settings-view__entry");
              const children = Array.from(
                this.querySelectorAll<HTMLElement>(
                  `[data-enabled-by="${field.key}"]:not([hidden])`,
                ),
              );
              const last = children.at(-1);
              if (row && last)
                this.scrollExpandedIntoView(row, last, animation, () => input.checked);
            }
            void this.persistAudioSettings();
          });
        } else if (field.type === "appearance-toggle") {
          const input = this.querySelector<HTMLInputElement>(
            `[data-appearance-key="${field.key}"]`,
          );
          if (input) {
            this.renderToggle(input, this.appearanceSettings[field.key]);
            input.addEventListener("change", () => {
              input.classList.add("settings-view__switch--animated");
              this.appearanceSettings[field.key] = input.checked;
              this.renderToggle(input, input.checked);
              const animation = this.searchSettings(this.lastSearchQuery ?? "", true, true);
              if (input.checked && (field.key === "animations" || field.key === "design")) {
                const row = input.closest<HTMLElement>(".settings-view__entry");
                const children = Array.from(
                  this.querySelectorAll<HTMLElement>(
                    `[data-enabled-by="${field.key}"]:not([hidden])`,
                  ),
                );
                const last = children.at(-1);
                if (row && last)
                  this.scrollExpandedIntoView(row, last, animation, () => input.checked);
              }
              saveAppearanceSettings(this.appearanceSettings);
              this.dispatchEvent(
                new CustomEvent("appearance-changed", {
                  detail: { ...this.appearanceSettings },
                  bubbles: true,
                }),
              );
            });
          }
        } else if (field.type === "segmented") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(
            `button[data-audio-key="${field.key}"]`,
          )) {
            button.addEventListener("click", () => {
              const value = Number(button.dataset.value);
              if (!Number.isFinite(value)) return;
              this.audioSettings[field.key] = value;
              this.renderAudioSettings();
              void this.persistAudioSettings();
            });
          }
        }
      }
    }

    this.bindConfirmationAction(
      "yandex-action",
      t("yandexMusic"),
      t("confirmDisconnect"),
      (confirm) => {
        if (!this.yandexConnected) {
          openYandexModal((status) => this.showYandex(status));
        } else if (confirm()) {
          void this.disconnectYandex();
        }
      },
    );
    this.bindConfirmationAction(
      "listenbrainz-action",
      "Listen Brainz",
      t("confirmDisconnect"),
      (confirm) => {
        if (!this.listenBrainzConnected) {
          openListenBrainzModal((token) => this.saveToken(token));
        } else if (confirm()) {
          void this.saveToken(null);
        }
      },
    );
    this.bindConfirmationAction(
      "data-clear-action",
      t("profile"),
      t("confirmDelete"),
      (confirm) => {
        if (confirm()) {
          void this.clearCollectedData();
        }
      },
    );

    this.renderAudioSettings();

    void this.refresh();
  }

  private async disconnectYandex(): Promise<void> {
    const request = ++this.yandexRequest;
    const button = this.querySelector<HTMLButtonElement>("#yandex-action");
    if (button) button.disabled = true;
    try {
      const status = await player.yandexAuthDisconnect();
      if (request !== this.yandexRequest) return;
      this.showYandex(status);
    } catch {
      if (request === this.yandexRequest) this.showYandexError();
    }
  }

  private async refreshYandex(): Promise<void> {
    const request = ++this.yandexRequest;
    try {
      const status = await player.yandexAuthStatus();
      if (request === this.yandexRequest && this.isConnected) this.showYandex(status);
    } catch {
      if (request === this.yandexRequest && this.isConnected) this.showYandexError();
    }
  }

  private showYandexError(): void {
    this.showYandex({
      status: "error",
      message: t("authError"),
      verification_url: null,
      user_code: null,
    });
  }

  private showYandex(status: YandexAuthStatus): void {
    const message = this.querySelector<HTMLElement>("#yandex-status");
    const action = this.querySelector<HTMLButtonElement>("#yandex-action");
    if (message) {
      const labels = {
        idle: "authIdle",
        starting: "authStarting",
        pending: "authPending",
        connected: "authConnected",
      } as const;
      message.textContent = status.status === "error" ? status.message : t(labels[status.status]);
    }
    this.yandexConnected = status.status === "connected";
    if (action) {
      action.disabled = false;
      action.classList.toggle("is-connected", this.yandexConnected);
      action
        .querySelector(".settings-view__label")
        ?.classList.toggle("glint-text", this.yandexConnected);
      const label = t(this.yandexConnected ? "disconnect" : "connect");
      const value = action.querySelector<HTMLElement>(".confirmation-label");
      action.dataset.actionLabel = label;
      if (!action.classList.contains("is-confirming")) {
        if (value) value.textContent = label;
        action.setAttribute("aria-label", `${t("yandexMusic")}: ${label}`);
      }
    }
  }

  async refresh(): Promise<void> {
    const rotorRevision = this.russianRotorRevision;
    void player
      .getDiveConfig()
      .then((config) => {
        if (rotorRevision === this.russianRotorRevision && !this.russianRotorPending) {
          this.russianRotor = config.experimental_russian_rotor;
          this.russianRotorAvailable = true;
        }
        this.popularityPreset = config.popularity_preset;
        this.genreAffinityPreset = config.genre_affinity_preset;
        this.discoveryPreset = config.discovery_preset;
        this.languageAffinityPreset = config.language_affinity_preset;
        this.popularityAvailable = true;
        this.genreAffinityAvailable = true;
        this.discoveryAvailable = true;
        this.languageAffinityAvailable = true;
        this.renderDiveSettings();
      })
      .catch(() => {
        if (rotorRevision === this.russianRotorRevision && !this.russianRotorPending) {
          this.russianRotorAvailable = false;
        }
        this.popularityAvailable = false;
        this.genreAffinityAvailable = false;
        this.discoveryAvailable = false;
        this.languageAffinityAvailable = false;
        this.renderDiveSettings();
      });
    try {
      const [recSnap, audioSnap] = await Promise.all([
        player.getRecommendationSettings(),
        player.getAudioSettings(),
      ]);
      this.applySnapshot(recSnap);
      this.audioSettings = audioSnap;
      this.renderAudioSettings();
    } catch {
      // Ignore if Tauri backend unavailable in standalone browser preview
    }
  }

  private renderAudioSettings(animate = false): Animation | null {
    for (const section of settingsSections) {
      for (const field of section.fields) {
        if (field.type === "toggle") {
          const input = this.querySelector<HTMLInputElement>(`[data-audio-key="${field.key}"]`);
          if (input) this.renderToggle(input, this.audioSettings[field.key]);
        } else if (field.type === "segmented") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(
            `button[data-audio-key="${field.key}"]`,
          )) {
            const active =
              Math.abs(Number(button.dataset.value) - this.audioSettings[field.key]) <
              field.tolerance;
            button.classList.toggle("is-active", active);
            button.setAttribute("aria-pressed", String(active));
            button.disabled = field.enabledBy ? !this.audioSettings[field.enabledBy] : false;
          }
        }
      }
    }
    return this.searchSettings(this.lastSearchQuery ?? "", true, animate);
  }

  private renderToggle(input: HTMLInputElement, checked: boolean): void {
    input.checked = checked;
    const control = input.closest<HTMLElement>(".settings-view__toggle-row");
    if (control) {
      const expandable = Boolean(control.querySelector(".settings-view__switch-chevron"));
      control.dataset.tooltip = t(
        expandable
          ? checked
            ? "collapseSection"
            : "expandSection"
          : checked
            ? "disable"
            : "enable",
      );
      control
        .querySelector(".settings-view__label")
        ?.classList.toggle("glint-text", checked && !expandable && input.id !== "general-dive");
    }
  }

  setDiveState(enabled: boolean, available = true): void {
    this.diveEnabled = enabled;
    this.diveStateAvailable = available;
    const input = this.querySelector<HTMLInputElement>("#general-dive");
    if (!input) return;
    this.renderToggle(input, enabled);
    input.disabled = !available;
    this.renderDiveSettings();
    this.searchSettings(this.lastSearchQuery ?? "", true, true);
  }

  private renderDiveSettings(): void {
    const rotor = this.querySelector<HTMLInputElement>("#dive-russian-rotor");
    if (rotor) {
      this.renderToggle(rotor, this.russianRotor);
      rotor.disabled = !this.russianRotorAvailable || this.russianRotorPending;
    }
    for (const [key, preset, available] of [
      ["genre_affinity_preset", this.genreAffinityPreset, this.genreAffinityAvailable],
      ["discovery_preset", this.discoveryPreset, this.discoveryAvailable],
      ["language_affinity_preset", this.languageAffinityPreset, this.languageAffinityAvailable],
    ] as const) {
      const field = settingsSections
        .flatMap((section) => section.fields)
        .find((item) => item.type === "dive-preset" && item.key === key);
      if (field?.type !== "dive-preset") continue;
      const option = field.options.find((item) => item.value === preset);
      for (const button of this.querySelectorAll<HTMLButtonElement>(
        `button[data-dive-key="${key}"]`,
      )) {
        const value = button.querySelector<HTMLElement>(".settings-view__dive-current-text");
        if (value && option) value.textContent = t(option.label);
        if (option) button.setAttribute("aria-label", `${t(field.label)}: ${t(option.label)}`);
        button.disabled = !this.diveEnabled || !this.diveStateAvailable || !available;
      }
    }
    const field = settingsSections
      .flatMap((section) => section.fields)
      .find((item) => item.type === "dive-preset" && item.key === "popularity_preset");
    if (field?.type !== "dive-preset") return;
    for (const button of this.querySelectorAll<HTMLButtonElement>(
      'button[data-dive-key="popularity_preset"]',
    )) {
      const option = field.options.find((item) => item.value === this.popularityPreset);
      const value = button.querySelector<HTMLElement>(".settings-view__dive-current-text");
      if (value && option) value.textContent = t(option.label);
      if (option) button.setAttribute("aria-label", `${t(field.label)}: ${t(option.label)}`);
      button.disabled = !this.diveEnabled || !this.diveStateAvailable || !this.popularityAvailable;
    }
  }

  private scrollExpandedIntoView(
    start: HTMLElement,
    end: HTMLElement,
    animation: Animation | null,
    isExpanded: () => boolean,
  ): void {
    const scroll = (): void => {
      if (
        !isExpanded() ||
        this.hidden ||
        !start.getClientRects().length ||
        !end.getClientRects().length
      )
        return;
      const viewport = this.getBoundingClientRect();
      const first = start.getBoundingClientRect();
      const last = end.getBoundingClientRect();
      const offset =
        last.bottom - first.top > this.clientHeight
          ? first.top - viewport.top
          : Math.max(0, last.bottom - viewport.bottom);
      if (Math.abs(offset) > 1) {
        this.scrollBy({
          top: offset,
          behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches
            ? "instant"
            : "smooth",
        });
      }
    };
    if (animation) animation.addEventListener("finish", scroll, { once: true });
    else scroll();
  }

  searchSettings(query: string, force = false, animate = true): Animation | null {
    if (!force && query === this.lastSearchQuery) return null;
    this.lastSearchQuery = query;
    const container = this.querySelector<HTMLElement>(".settings-view");
    const elements = Array.from(
      this.querySelectorAll<HTMLElement>(
        ".settings-view__section-toggle, .settings-view__entry, .settings-view__empty",
      ),
    );
    const positions = new Map<HTMLElement, number>();
    for (const element of elements) {
      if (element.getClientRects().length)
        positions.set(element, element.getBoundingClientRect().top);
      element.getAnimations().forEach((animation) => animation.cancel());
    }
    const previousHeight = container?.getBoundingClientRect().height ?? 0;
    container?.getAnimations().forEach((animation) => animation.cancel());
    const searching = Boolean(query.trim());
    let hasResults = false;
    for (const section of this.querySelectorAll<HTMLElement>(
      ".settings-view__section[data-section]",
    )) {
      const id = section.dataset.section;
      const sectionMatch =
        searching && matchesSettingsSearch(query, section.dataset.searchKeys ?? "");
      let hasMatches = false;
      for (const entry of section.querySelectorAll<HTMLElement>(
        ".settings-view__entry[data-search-keys]",
      )) {
        const dependency = entry.dataset.enabledBy;
        const enabled =
          !dependency ||
          dependency === "main-services" ||
          (dependency === "general-dive" && this.diveEnabled) ||
          Boolean(
            dependency in this.appearanceSettings
              ? this.appearanceSettings[dependency as keyof typeof this.appearanceSettings]
              : this.audioSettings[dependency as keyof AudioSettings],
          );
        const matches =
          enabled &&
          (!searching ||
            sectionMatch ||
            matchesSettingsSearch(
              query,
              `${section.dataset.searchKeys ?? ""} ${entry.dataset.searchKeys ?? ""}`,
            ));
        entry.hidden = !matches;
        if (matches) hasMatches = true;
      }
      const servicesGroup = section.querySelector<HTMLElement>(".settings-view__services-group");
      if (servicesGroup) {
        const servicesMatch = Boolean(
          servicesGroup.querySelector(".settings-view__entry:not([hidden])"),
        );
        servicesGroup.hidden = !servicesMatch;
        this.setServicesExpanded?.(searching ? servicesMatch : this.servicesGroupExpanded);
      }
      section.hidden = !hasMatches;
      if (hasMatches) hasResults = true;
      if (id)
        this.sectionSetters.get(id)?.(
          searching ? hasMatches : !this.collapsedSections.includes(id),
        );
    }
    const empty = this.querySelector<HTMLElement>(".settings-view__empty");
    if (empty) empty.hidden = hasResults;
    let animation: Animation | null = null;
    if (animate && container && container.isConnected && !this.hidden) {
      animation = animateHeightFrom(container, previousHeight);
      if (animation) {
        container.style.overflow = "hidden";
        const clearOverflow = (): void => {
          container.style.overflow = "";
        };
        animation.addEventListener("finish", clearOverflow, { once: true });
        animation.addEventListener("cancel", clearOverflow, { once: true });
      }
    }
    for (const element of animate && !this.hidden ? elements : []) {
      if (!element.getClientRects().length) continue;
      const previousTop = positions.get(element);
      if (previousTop === undefined) animateRiseIn(element);
      else animatePositionFrom(element, previousTop);
    }
    this.syncScrollFade();
    return animation;
  }

  private async persistAudioSettings(): Promise<void> {
    try {
      const saved = await player.setAudioSettings(this.audioSettings);
      this.audioSettings = saved;
    } catch {
      // Ignore if Tauri backend unavailable in standalone browser preview
    }
  }

  private async saveToken(token: string | null): Promise<boolean> {
    try {
      const snap = await player.setListenBrainzToken(token);
      this.applySnapshot(snap);
      this.dispatchEvent(
        new CustomEvent("settings-updated", { detail: snap, bubbles: true, composed: true }),
      );
      return true;
    } catch (err) {
      if (token === null && this.hintEl)
        this.hintEl.textContent = `${t("saveError")}: ${String(err)}`;
      return false;
    }
  }

  private applySnapshot(snap: RecommendationSettingsSnapshot): void {
    this.listenBrainzConnected = snap.has_optional_token;
    if (this.hintEl) {
      this.hintEl.textContent = snap.has_optional_token
        ? t("tokenActive", { hint: snap.token_hint ?? t("configured") })
        : t("tokenOptional");
    }
    const action = this.querySelector<HTMLButtonElement>("#listenbrainz-action");
    if (action) {
      action.disabled = false;
      action.classList.toggle("is-connected", snap.has_optional_token);
      action
        .querySelector(".settings-view__label")
        ?.classList.toggle("glint-text", snap.has_optional_token);
      const label = t(snap.has_optional_token ? "disconnect" : "connect");
      const value = action.querySelector<HTMLElement>(".confirmation-label");
      action.dataset.actionLabel = label;
      if (!action.classList.contains("is-confirming")) {
        if (value) value.textContent = label;
        action.setAttribute("aria-label", `${t("listenBrainz")}: ${label}`);
      }
    }
    const clearAction = this.querySelector<HTMLButtonElement>("#data-clear-action");
    if (clearAction) {
      const hasData =
        snap.liked_tracks + snap.disliked_tracks + snap.known_artists + snap.listening_events > 0;
      clearAction.disabled = !hasData;
      clearAction.querySelector(".settings-view__label")?.classList.toggle("glint-text", hasData);
      const label = t("delete");
      clearAction.dataset.actionLabel = label;
      if (!clearAction.classList.contains("is-confirming")) {
        clearAction.setAttribute("aria-label", `${t("profile")}: ${label}`);
      }
    }
    const dataHint = this.querySelector<HTMLElement>("#data-stats-hint");
    if (dataHint) {
      dataHint.textContent = t("stats", {
        liked: snap.liked_tracks,
        disliked: snap.disliked_tracks,
        artists: snap.known_artists,
        plays: snap.listening_events,
        days: snap.cooldown_days,
      });
    }
  }

  private bindConfirmationAction(
    id: string,
    prefix: string,
    confirmLabel: string,
    onClick: (confirm: () => boolean) => void,
  ): void {
    const action = this.querySelector<HTMLButtonElement>(`#${id}`);
    if (!action) return;
    const confirmation = createConfirmation((confirming) => {
      action.classList.toggle("is-confirming", confirming);
      const label = confirming ? confirmLabel : (action.dataset.actionLabel ?? "");
      action.setAttribute("aria-label", `${prefix}: ${label}`);
    });
    this.confirmationResets.push(confirmation.reset);
    action.addEventListener("blur", confirmation.reset);
    action.addEventListener("click", () => onClick(confirmation.confirm));
  }

  private async clearCollectedData(): Promise<void> {
    const clearAction = this.querySelector<HTMLButtonElement>("#data-clear-action");
    if (clearAction) clearAction.disabled = true;
    try {
      const snap = await player.clearRecommendationData();
      this.applySnapshot(snap);
      this.dispatchEvent(
        new CustomEvent("settings-updated", { detail: snap, bubbles: true, composed: true }),
      );
    } catch {
      if (clearAction) clearAction.disabled = false;
    }
  }
}

if (!customElements.get("settings-view")) {
  customElements.define("settings-view", SettingsView);
}
