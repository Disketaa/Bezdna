import { Component } from "../core/component";
import { getLanguage, setLanguage, t } from "../core/i18n";
import { syncScrollFade } from "../core/scroll-fade";
import { animateHeightFrom, animatePositionFrom, animateRiseIn } from "../core/page-transition";
import {
  player,
  type AudioSettings,
  type RecommendationSettingsSnapshot,
  type YandexAuthStatus,
} from "../core/ipc";
import "./settings-view.css";
import "../styles/scroll-fade.css";
import "../styles/glint.css";
import "../styles/confirmation.css";
import "../styles/surface-button.css";
import { renderSettingsFields, renderSettingsHeading, settingsSections } from "./settings-fields";
import { matchesSettingsSearch } from "./settings-search";
import { getAppearanceSettings, saveAppearanceSettings } from "../core/appearance-settings";
import { createConfirmation } from "../core/confirmation";
import { chevronUp } from "../components/chevron";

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

    <div class="settings-view__section" data-section="services" data-search-keys="services">
      ${renderSettingsHeading("services", "services")}
      <div class="settings-view__section-body" id="settings-section-services"><div class="settings-view__section-content">
      <div class="settings-view__services-group">
      <button type="button" class="settings-view__toggle-row settings-view__language settings-view__services-toggle" aria-expanded="true" aria-controls="settings-main-services" data-tooltip="${t("collapseSection")}" data-tooltip-persist data-tooltip-anchor=".settings-view__switch-chevron">
        <span class="settings-view__label">${t("services")}</span>
        ${chevronUp("settings-view__switch-chevron")}
      </button>
      <div class="settings-view__section-body" id="settings-main-services"><div class="settings-view__section-content">
      <div class="settings-view__field settings-view__entry" data-enabled-by="main-services" data-search-keys="services yandexMusic">
      <button type="button" id="yandex-action" class="settings-view__toggle-row settings-view__language settings-view__service" disabled>
        <span class="settings-view__toggle-copy">
          <span class="settings-view__label" data-text="${t("yandexMusic")}">${t("yandexMusic")}</span>
          <span class="settings-view__hint" id="yandex-status" role="status">${t("checking")}</span>
        </span>
        <span class="settings-view__language-value settings-view__confirmation-value"><span class="confirmation-label">${t("connect")}</span><span class="confirmation-prompt" aria-hidden="true">${t("confirmDisconnect")}</span></span>
      </button>
      <div id="yandex-code" class="settings-view__field" hidden>
        <div class="settings-view__yandex-instruction">
          <span class="settings-view__hint">${t("enterCode")}</span>
          <a id="yandex-url" class="settings-view__yandex-link" href="#"></a>
        </div>
        <div class="settings-view__yandex-code-row">
          <input id="yandex-user-code" class="settings-view__yandex-code" type="text" readonly aria-label="${t("verificationCode")}" />
          <button type="button" id="yandex-copy-code" class="settings-view__clear">${t("copy")}</button>
        </div>
        <span id="yandex-action-hint" class="settings-view__hint" role="status"></span>
      </div>
      </div>
      <div class="settings-view__field settings-view__entry" data-enabled-by="main-services" data-search-keys="services token tokenOptional">
        <button type="button" id="listenbrainz-action" class="settings-view__toggle-row settings-view__language settings-view__service" disabled>
          <span class="settings-view__toggle-copy">
            <span class="settings-view__label" data-text="Listen Brainz">Listen Brainz</span>
            <span class="settings-view__hint" id="listenbrainz-hint" role="status">${t("checking")}</span>
          </span>
          <span class="settings-view__language-value settings-view__confirmation-value"><span class="confirmation-label">${t("connect")}</span><span class="confirmation-prompt" aria-hidden="true">${t("confirmDisconnect")}</span></span>
        </button>
      </div>
      </div></div></div>
      <div class="settings-view__field settings-view__entry" data-search-keys="profile">
        <span class="settings-view__label">${t("profile")}</span>
        <span class="settings-view__stats"></span>
      </div>
      </div></div>
    </div>
    <div class="settings-view__empty" role="status" hidden>${t("noSettingsFound")}</div>
  </div>
`;

export class SettingsView extends Component {
  private hintEl: HTMLSpanElement | null = null;
  private statsEl: HTMLSpanElement | null = null;

  private audioSettings: AudioSettings = { ...DEFAULT_AUDIO_SETTINGS };
  private appearanceSettings = getAppearanceSettings();
  private rendered = false;
  private yandexTimer: ReturnType<typeof setTimeout> | undefined;
  private yandexRequest = 0;
  private yandexCanDisconnect = false;
  private yandexConnected = false;
  private confirmationResets: Array<() => void> = [];
  private scrollObserver: ResizeObserver | null = null;
  private sectionSetters = new Map<string, (expanded: boolean) => void>();
  private collapsedSections: string[] = [];
  private lastSearchQuery: string | null = null;
  private servicesGroupExpanded = true;
  private setServicesExpanded: ((expanded: boolean) => void) | null = null;

  override connectedCallback(): void {
    super.connectedCallback();
    this.classList.add("scroll-container", "scroll-container--inset");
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
    clearTimeout(this.yandexTimer);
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
    if (servicesGroup) this.querySelector<HTMLElement>('[data-section="language"] .settings-view__section-content')?.append(servicesGroup);

    try {
      const saved: unknown = JSON.parse(localStorage.getItem(COLLAPSED_SECTIONS_KEY) ?? "[]");
      if (Array.isArray(saved)) this.collapsedSections = saved.filter((value): value is string => typeof value === "string");
    } catch {
      // Storage may be unavailable or contain invalid data.
    }
    const servicesToggle = this.querySelector<HTMLButtonElement>(".settings-view__services-toggle");
    const servicesBody = this.querySelector<HTMLElement>("#settings-main-services");
    const setServicesExpanded = (expanded: boolean): void => {
      servicesGroup?.classList.toggle("settings-view__section--collapsed", !expanded);
      servicesToggle?.setAttribute("aria-expanded", String(expanded));
      if (servicesToggle) servicesToggle.dataset.tooltip = t(expanded ? "collapseSection" : "expandSection");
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
      animateHeightFrom(servicesBody, previousHeight);
      this.collapsedSections = this.collapsedSections.filter((value) => value !== "main-services");
      if (!this.servicesGroupExpanded) this.collapsedSections.push("main-services");
      try {
        localStorage.setItem(COLLAPSED_SECTIONS_KEY, JSON.stringify(this.collapsedSections));
      } catch {
        // Keep the current state when storage is unavailable.
      }
    });
    for (const section of this.querySelectorAll<HTMLElement>(".settings-view__section[data-section]")) {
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
          const scrollIntoView = (): void => {
            if (button.getAttribute("aria-expanded") !== "true" || section.hidden || this.hidden) return;
            const viewport = this.getBoundingClientRect();
            const bounds = section.getBoundingClientRect();
            const offset = bounds.height > this.clientHeight
              ? bounds.top - viewport.top
              : Math.max(0, bounds.bottom - viewport.bottom);
            if (Math.abs(offset) > 1) {
              this.scrollBy({
                top: offset,
                behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
              });
            }
          };
          if (animation) animation.addEventListener("finish", scrollIntoView, { once: true });
          else scrollIntoView();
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
      const field = settingsSections.flatMap((section) => section.fields).find((item) => item.type === "language");
      const value = language.querySelector<HTMLElement>(".settings-view__language-current");
      const current = getLanguage();
      const option = field?.options.find((item) => item.value === current);
      if (value && option) value.textContent = t(option.label);
      language.addEventListener("click", () => setLanguage(current === "en" ? "ru" : "en"));
    }

    this.hintEl = this.querySelector<HTMLSpanElement>("#listenbrainz-hint");
    this.statsEl = this.querySelector<HTMLSpanElement>(".settings-view__stats");

    for (const section of settingsSections) {
      for (const field of section.fields) {
        if (field.type === "toggle") {
          const input = this.querySelector<HTMLInputElement>(`[data-audio-key="${field.key}"]`);
          input?.addEventListener("change", () => {
            input.classList.add("settings-view__switch--animated");
            this.audioSettings[field.key] = input.checked;
            this.renderAudioSettings(true);
            void this.persistAudioSettings();
          });
        } else if (field.type === "appearance-toggle") {
          const input = this.querySelector<HTMLInputElement>(`[data-appearance-key="${field.key}"]`);
          if (input) {
            this.renderToggle(input, this.appearanceSettings[field.key]);
            input.addEventListener("change", () => {
              input.classList.add("settings-view__switch--animated");
              this.appearanceSettings[field.key] = input.checked;
              this.renderToggle(input, input.checked);
              this.searchSettings(this.lastSearchQuery ?? "", true, true);
              saveAppearanceSettings(this.appearanceSettings);
              this.dispatchEvent(new CustomEvent("appearance-changed", { detail: { ...this.appearanceSettings }, bubbles: true }));
            });
          }
        } else if (field.type === "segmented") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(`button[data-audio-key="${field.key}"]`)) {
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

    for (const id of ["listenbrainz-action", "yandex-action"]) {
      const action = this.querySelector<HTMLButtonElement>(`#${id}`);
      if (!action) continue;
      const confirmation = createConfirmation((confirming) => {
        action.classList.toggle("is-confirming", confirming);
        const label = confirming ? t("confirmDisconnect") : action.dataset.actionLabel ?? t("disconnect");
        action.setAttribute("aria-label", `${id === "yandex-action" ? t("yandexMusic") : "Listen Brainz"}: ${label}`);
      });
      this.confirmationResets.push(confirmation.reset);
      action.addEventListener("blur", confirmation.reset);
      action.addEventListener("click", () => {
        if (id === "yandex-action") {
          if (!this.yandexConnected || confirmation.confirm()) void this.changeYandex(!this.yandexCanDisconnect);
        } else if (confirmation.confirm()) {
          void this.saveToken(null);
        }
      });
    }
    this.querySelector<HTMLAnchorElement>("#yandex-url")?.addEventListener("click", (event) => {
      event.preventDefault();
      void player.yandexAuthOpenBrowser().catch(() => {
        const hint = this.querySelector<HTMLElement>("#yandex-action-hint");
        if (hint) hint.textContent = t("browserError");
      });
    });
    this.querySelector<HTMLButtonElement>("#yandex-copy-code")?.addEventListener("click", () => {
      void this.copyYandexCode();
    });

    this.renderAudioSettings();

    void this.refresh();
  }

  private async changeYandex(connect: boolean): Promise<void> {
    clearTimeout(this.yandexTimer);
    const request = ++this.yandexRequest;
    const button = this.querySelector<HTMLButtonElement>("#yandex-action");
    if (button) button.disabled = true;
    try {
      const status = await (connect ? player.yandexAuthStart() : player.yandexAuthDisconnect());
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
    this.showYandex({ status: "error", message: t("authError"), verification_url: null, user_code: null });
  }

  private async copyYandexCode(): Promise<void> {
    const input = this.querySelector<HTMLInputElement>("#yandex-user-code");
    const hint = this.querySelector<HTMLElement>("#yandex-action-hint");
    if (!input?.value) return;
    try {
      await navigator.clipboard.writeText(input.value);
      if (hint) hint.textContent = t("copied");
    } catch {
      input.focus();
      input.select();
      if (hint) hint.textContent = t("copyError");
    }
  }

  private showYandex(status: YandexAuthStatus): void {
    const message = this.querySelector<HTMLElement>("#yandex-status");
    const code = this.querySelector<HTMLElement>("#yandex-code");
    const link = this.querySelector<HTMLAnchorElement>("#yandex-url");
    const userCode = this.querySelector<HTMLInputElement>("#yandex-user-code");
    const action = this.querySelector<HTMLButtonElement>("#yandex-action");
    if (message) {
      const labels = { idle: "authIdle", starting: "authStarting", pending: "authPending", connected: "authConnected" } as const;
      message.textContent = status.status === "error" ? status.message : t(labels[status.status]);
    }
    if (code) code.hidden = status.status !== "pending";
    if (link) {
      link.textContent = status.verification_url ?? "";
      link.href = status.verification_url ?? "#";
    }
    if (userCode && userCode.value !== (status.user_code ?? "")) {
      userCode.value = status.user_code ?? "";
      const hint = this.querySelector<HTMLElement>("#yandex-action-hint");
      if (hint) hint.textContent = "";
    }
    this.yandexConnected = status.status === "connected";
    this.yandexCanDisconnect = status.status === "starting" || status.status === "pending" || this.yandexConnected;
    if (action) {
      action.disabled = false;
      action.classList.toggle("is-connected", status.status === "connected");
      action.querySelector(".settings-view__label")?.classList.toggle("glint-text", status.status === "connected");
      const label = status.status === "starting" || status.status === "pending"
        ? t("cancelDisconnect")
        : t(this.yandexCanDisconnect ? "disconnect" : "connect");
      const value = action.querySelector<HTMLElement>(".confirmation-label");
      action.dataset.actionLabel = label;
      if (!action.classList.contains("is-confirming")) {
        if (value) value.textContent = label;
        action.setAttribute("aria-label", `${t("yandexMusic")}: ${label}`);
      }
    }
    clearTimeout(this.yandexTimer);
    if (status.status === "starting" || status.status === "pending") {
      this.yandexTimer = setTimeout(() => void this.refreshYandex(), 1500);
    }
  }

  async refresh(): Promise<void> {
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

  private renderAudioSettings(animate = false): void {
    for (const section of settingsSections) {
      for (const field of section.fields) {
        if (field.type === "toggle") {
          const input = this.querySelector<HTMLInputElement>(`[data-audio-key="${field.key}"]`);
          if (input) this.renderToggle(input, this.audioSettings[field.key]);
        } else if (field.type === "segmented") {
          for (const button of this.querySelectorAll<HTMLButtonElement>(`button[data-audio-key="${field.key}"]`)) {
            const active = Math.abs(Number(button.dataset.value) - this.audioSettings[field.key]) < field.tolerance;
            button.classList.toggle("is-active", active);
            button.setAttribute("aria-pressed", String(active));
            button.disabled = field.enabledBy ? !this.audioSettings[field.enabledBy] : false;
          }
        }
      }
    }
    this.searchSettings(this.lastSearchQuery ?? "", true, animate);
  }

  private renderToggle(input: HTMLInputElement, checked: boolean): void {
    input.checked = checked;
    const control = input.closest<HTMLElement>(".settings-view__toggle-row");
    if (control) {
      const expandable = Boolean(control.querySelector(".settings-view__switch-chevron"));
      control.dataset.tooltip = t(expandable ? (checked ? "collapseSection" : "expandSection") : (checked ? "disable" : "enable"));
      control.querySelector(".settings-view__label")?.classList.toggle("glint-text", checked && !expandable);
    }
  }

  searchSettings(query: string, force = false, animate = true): void {
    if (!force && query === this.lastSearchQuery) return;
    this.lastSearchQuery = query;
    const container = this.querySelector<HTMLElement>(".settings-view");
    const elements = Array.from(this.querySelectorAll<HTMLElement>(".settings-view__section-toggle, .settings-view__entry, .settings-view__empty"));
    const positions = new Map<HTMLElement, number>();
    for (const element of elements) {
      if (element.getClientRects().length) positions.set(element, element.getBoundingClientRect().top);
      element.getAnimations().forEach((animation) => animation.cancel());
    }
    const previousHeight = container?.getBoundingClientRect().height ?? 0;
    container?.getAnimations().forEach((animation) => animation.cancel());
    const searching = Boolean(query.trim());
    let hasResults = false;
    for (const section of this.querySelectorAll<HTMLElement>(".settings-view__section[data-section]")) {
      const id = section.dataset.section;
      const sectionMatch = searching && matchesSettingsSearch(query, section.dataset.searchKeys ?? "");
      let hasMatches = false;
      for (const entry of section.querySelectorAll<HTMLElement>(".settings-view__entry[data-search-keys]")) {
        const dependency = entry.dataset.enabledBy;
        const enabled = !dependency || dependency === "main-services" || Boolean(
          dependency in this.appearanceSettings
            ? this.appearanceSettings[dependency as keyof typeof this.appearanceSettings]
            : this.audioSettings[dependency as keyof AudioSettings],
        );
        const matches = enabled && (!searching || sectionMatch || matchesSettingsSearch(query, `${section.dataset.searchKeys ?? ""} ${entry.dataset.searchKeys ?? ""}`));
        entry.hidden = !matches;
        if (matches) hasMatches = true;
      }
      const servicesGroup = section.querySelector<HTMLElement>(".settings-view__services-group");
      if (servicesGroup) {
        const servicesMatch = Boolean(servicesGroup.querySelector(".settings-view__entry:not([hidden])"));
        servicesGroup.hidden = !servicesMatch;
        this.setServicesExpanded?.(searching ? servicesMatch : this.servicesGroupExpanded);
      }
      section.hidden = !hasMatches;
      if (hasMatches) hasResults = true;
      if (id) this.sectionSetters.get(id)?.(searching ? hasMatches : !this.collapsedSections.includes(id));
    }
    const empty = this.querySelector<HTMLElement>(".settings-view__empty");
    if (empty) empty.hidden = hasResults;
    if (animate && container && container.isConnected && !this.hidden) {
      const animation = animateHeightFrom(container, previousHeight);
      if (animation) {
        container.style.overflow = "hidden";
        const clearOverflow = (): void => { container.style.overflow = ""; };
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
  }

  private async persistAudioSettings(): Promise<void> {
    try {
      const saved = await player.setAudioSettings(this.audioSettings);
      this.audioSettings = saved;
    } catch {
      // Ignore if Tauri backend unavailable in standalone browser preview
    }
  }

  private async saveToken(token: string | null): Promise<void> {
    try {
      const snap = await player.setListenBrainzToken(token);
      this.applySnapshot(snap);
      this.dispatchEvent(
        new CustomEvent("settings-updated", {
          detail: snap,
          bubbles: true,
          composed: true,
        }),
      );
    } catch (err) {
      if (this.hintEl) this.hintEl.textContent = `${t("saveError")}: ${String(err)}`;
    }
  }

  private applySnapshot(snap: RecommendationSettingsSnapshot): void {
    if (this.hintEl) {
      this.hintEl.textContent = snap.has_optional_token
        ? t("tokenActive", { hint: snap.token_hint ?? t("configured") })
        : t("tokenOptional");
    }
    const action = this.querySelector<HTMLButtonElement>("#listenbrainz-action");
    if (action) {
      action.disabled = !snap.has_optional_token;
      action.classList.toggle("is-connected", snap.has_optional_token);
      action.querySelector(".settings-view__label")?.classList.toggle("glint-text", snap.has_optional_token);
      const label = t(snap.has_optional_token ? "disconnect" : "connect");
      const value = action.querySelector<HTMLElement>(".confirmation-label");
      action.dataset.actionLabel = label;
      if (!action.classList.contains("is-confirming")) {
        if (value) value.textContent = label;
        action.setAttribute("aria-label", `Listen Brainz: ${label}`);
      }
    }
    if (this.statsEl) {
      this.statsEl.textContent = t("stats", { liked: snap.liked_tracks, disliked: snap.disliked_tracks, artists: snap.known_artists, plays: snap.listening_events, days: snap.cooldown_days });
    }
  }
}

if (!customElements.get("settings-view")) {
  customElements.define("settings-view", SettingsView);
}
