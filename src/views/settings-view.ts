import { Component } from "../core/component";
import { getLanguage, setLanguage, t } from "../core/i18n";
import {
  player,
  type AudioSettings,
  type RecommendationSettingsSnapshot,
  type YandexAuthStatus,
} from "../core/ipc";
import "./settings-view.css";

const DEFAULT_AUDIO_SETTINGS: AudioSettings = {
  normalization_enabled: true,
  target_lufs: -14,
  normalization_strength: 0.25,
  prevent_clipping: true,
  max_gain_db: 12,
  ceiling_dbtp: -1,
};

const TARGET_PRESETS = [
  { label: t("quiet"), lufs: -19, caption: t("quietLufs") },
  { label: t("balanced"), lufs: -14, caption: t("balancedLufs") },
  { label: t("loud"), lufs: -11, caption: t("loudLufs") },
] as const;

const template = document.createElement("template");
template.innerHTML = `
  <div class="settings-view">
    <h2 class="settings-view__title">${t("language")}</h2>
    <div class="settings-view__section">
      <label class="settings-view__label" for="interface-language">${t("language")}</label>
      <select id="interface-language" class="settings-view__input">
        <option value="ru">${t("russian")}</option>
        <option value="en">${t("english")}</option>
      </select>
    </div>
    <h2 class="settings-view__title">${t("audio")}</h2>

    <div class="settings-view__section">
      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="audio-norm-toggle">${t("normalization")}</label>
          <span class="settings-view__hint">${t("normalizationHint")}</span>
        </div>
        <input id="audio-norm-toggle" class="settings-view__switch" type="checkbox" checked />
      </div>

      <div class="settings-view__field">
        <span class="settings-view__label">${t("target")}</span>
        <div class="settings-view__segmented" role="radiogroup" aria-label="${t("target")}">
          <button type="button" class="settings-view__seg-btn" data-lufs="-19">
            <span>${t("quiet")}</span>
            <span class="settings-view__seg-sub">${t("quietLufs")}</span>
          </button>
          <button type="button" class="settings-view__seg-btn" data-lufs="-14">
            <span>${t("balanced")}</span>
            <span class="settings-view__seg-sub">${t("balancedLufs")}</span>
          </button>
          <button type="button" class="settings-view__seg-btn" data-lufs="-11">
            <span>${t("loud")}</span>
            <span class="settings-view__seg-sub">${t("loudLufs")}</span>
          </button>
        </div>
      </div>

      <div class="settings-view__field">
        <span class="settings-view__label">${t("strength")}</span>
        <div class="settings-view__segmented" role="radiogroup" aria-label="${t("strength")}">
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="1">
            <span>100%</span>
            <span class="settings-view__seg-sub">${t("full")}</span>
          </button>
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="0.5">
            <span>50%</span>
            <span class="settings-view__seg-sub">${t("gentle")}</span>
          </button>
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="0.25">
            <span>25%</span>
            <span class="settings-view__seg-sub">${t("subtle")}</span>
          </button>
        </div>
      </div>

      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="audio-clip-toggle">${t("clipping")}</label>
          <span class="settings-view__hint">${t("clippingHint")}</span>
        </div>
        <input id="audio-clip-toggle" class="settings-view__switch" type="checkbox" checked />
      </div>
    </div>

    <h2 class="settings-view__title">${t("services")}</h2>
    <div class="settings-view__section">
      <span class="settings-view__label">${t("yandexMusic")}</span>
      <span class="settings-view__hint" id="yandex-status" role="status">${t("checking")}</span>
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
      <div class="settings-view__row">
        <button type="button" id="yandex-connect" class="settings-view__save">${t("connect")}</button>
        <button type="button" id="yandex-disconnect" class="settings-view__clear">${t("disconnect")}</button>
      </div>
    </div>

    <h2 class="settings-view__title">${t("discovery")}</h2>

    <div class="settings-view__section">
      <label class="settings-view__label" for="listenbrainz-token">${t("token")}</label>
      <div class="settings-view__row">
        <input id="listenbrainz-token" class="settings-view__input" type="password" autocomplete="off" placeholder="${t("tokenPlaceholder")}" />
        <button type="button" id="listenbrainz-save" class="settings-view__save">${t("save")}</button>
        <button type="button" id="listenbrainz-clear" class="settings-view__clear">${t("clear")}</button>
      </div>
      <span class="settings-view__hint" id="listenbrainz-hint"></span>
    </div>

    <div class="settings-view__section">
      <span class="settings-view__label">${t("profile")}</span>
      <span class="settings-view__stats"></span>
    </div>
  </div>
`;

export class SettingsView extends Component {
  private inputEl: HTMLInputElement | null = null;
  private saveBtn: HTMLButtonElement | null = null;
  private clearBtn: HTMLButtonElement | null = null;
  private hintEl: HTMLSpanElement | null = null;
  private statsEl: HTMLSpanElement | null = null;

  private normToggle: HTMLInputElement | null = null;
  private clipToggle: HTMLInputElement | null = null;
  private targetBtns: HTMLButtonElement[] = [];
  private strengthBtns: HTMLButtonElement[] = [];

  private audioSettings: AudioSettings = { ...DEFAULT_AUDIO_SETTINGS };
  private rendered = false;
  private yandexTimer: ReturnType<typeof setTimeout> | undefined;
  private yandexRequest = 0;

  override connectedCallback(): void {
    super.connectedCallback();
    void this.refreshYandex();
  }

  disconnectedCallback(): void {
    this.yandexRequest++;
    clearTimeout(this.yandexTimer);
  }

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);

    const language = this.querySelector<HTMLSelectElement>("#interface-language");
    if (language) {
      language.value = getLanguage();
      language.addEventListener("change", () => setLanguage(language.value === "en" ? "en" : "ru"));
    }

    this.inputEl = this.querySelector<HTMLInputElement>("#listenbrainz-token");
    this.saveBtn = this.querySelector<HTMLButtonElement>("#listenbrainz-save");
    this.clearBtn = this.querySelector<HTMLButtonElement>("#listenbrainz-clear");
    this.hintEl = this.querySelector<HTMLSpanElement>("#listenbrainz-hint");
    this.statsEl = this.querySelector<HTMLSpanElement>(".settings-view__stats");

    this.normToggle = this.querySelector<HTMLInputElement>("#audio-norm-toggle");
    this.clipToggle = this.querySelector<HTMLInputElement>("#audio-clip-toggle");
    this.targetBtns = Array.from(
      this.querySelectorAll<HTMLButtonElement>(".settings-view__seg-btn[data-lufs]"),
    );
    this.strengthBtns = Array.from(
      this.querySelectorAll<HTMLButtonElement>(".settings-view__strength-btn"),
    );

    this.normToggle?.addEventListener("change", () => {
      this.audioSettings.normalization_enabled = Boolean(this.normToggle?.checked);
      this.renderAudioSettings();
      void this.persistAudioSettings();
    });

    this.clipToggle?.addEventListener("change", () => {
      this.audioSettings.prevent_clipping = Boolean(this.clipToggle?.checked);
      this.renderAudioSettings();
      void this.persistAudioSettings();
    });

    for (const btn of this.targetBtns) {
      btn.addEventListener("click", () => {
        const lufs = Number(btn.dataset.lufs);
        if (!Number.isFinite(lufs)) return;
        this.audioSettings.target_lufs = lufs;
        this.renderAudioSettings();
        void this.persistAudioSettings();
      });
    }

    for (const btn of this.strengthBtns) {
      btn.addEventListener("click", () => {
        const strength = Number(btn.dataset.strength);
        if (!Number.isFinite(strength)) return;
        this.audioSettings.normalization_strength = strength;
        this.renderAudioSettings();
        void this.persistAudioSettings();
      });
    }

    this.saveBtn?.addEventListener("click", () => {
      const value = this.inputEl?.value.trim() ?? "";
      if (!value) return;
      void this.saveToken(value);
    });

    this.clearBtn?.addEventListener("click", () => {
      void this.saveToken(null);
    });

    this.querySelector<HTMLButtonElement>("#yandex-connect")?.addEventListener("click", () => {
      void this.changeYandex(true);
    });
    this.querySelector<HTMLButtonElement>("#yandex-disconnect")?.addEventListener("click", () => {
      void this.changeYandex(false);
    });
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
    const button = this.querySelector<HTMLButtonElement>(connect ? "#yandex-connect" : "#yandex-disconnect");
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
    const connect = this.querySelector<HTMLButtonElement>("#yandex-connect");
    const disconnect = this.querySelector<HTMLButtonElement>("#yandex-disconnect");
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
    if (connect) connect.disabled = status.status === "starting" || status.status === "pending" || status.status === "connected";
    if (disconnect) {
      disconnect.disabled = status.status === "idle";
      disconnect.textContent = t(status.status === "starting" || status.status === "pending" ? "cancelDisconnect" : "disconnect");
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

  private renderAudioSettings(): void {
    const s = this.audioSettings;
    if (this.normToggle) this.normToggle.checked = s.normalization_enabled;
    if (this.clipToggle) this.clipToggle.checked = s.prevent_clipping;

    for (const btn of this.targetBtns) {
      const lufs = Number(btn.dataset.lufs);
      const isActive = Math.abs(lufs - s.target_lufs) < 0.5;
      btn.classList.toggle("is-active", isActive);
      btn.setAttribute("aria-pressed", String(isActive));
      btn.disabled = !s.normalization_enabled;
    }

    for (const btn of this.strengthBtns) {
      const strength = Number(btn.dataset.strength);
      const isActive = Math.abs(strength - s.normalization_strength) < 0.05;
      btn.classList.toggle("is-active", isActive);
      btn.setAttribute("aria-pressed", String(isActive));
      btn.disabled = !s.normalization_enabled;
    }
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
      if (this.inputEl) this.inputEl.value = "";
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
    if (this.statsEl) {
      this.statsEl.textContent = t("stats", { liked: snap.liked_tracks, disliked: snap.disliked_tracks, artists: snap.known_artists, plays: snap.listening_events, days: snap.cooldown_days });
    }
  }
}

export { TARGET_PRESETS };

if (!customElements.get("settings-view")) {
  customElements.define("settings-view", SettingsView);
}
