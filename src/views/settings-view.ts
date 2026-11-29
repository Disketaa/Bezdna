import { Component } from "../core/component";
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
  { label: "Quiet", lufs: -19, caption: "-19 LUFS" },
  { label: "Balanced", lufs: -14, caption: "-14 LUFS" },
  { label: "Loud", lufs: -11, caption: "-11 LUFS" },
] as const;

const template = document.createElement("template");
template.innerHTML = `
  <div class="settings-view">
    <h2 class="settings-view__title">Audio</h2>

    <div class="settings-view__section">
      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="audio-norm-toggle">Loudness Normalization</label>
          <span class="settings-view__hint">Consistent perceived volume across tracks using ITU-R BS.1770.</span>
        </div>
        <input id="audio-norm-toggle" class="settings-view__switch" type="checkbox" checked />
      </div>

      <div class="settings-view__field">
        <span class="settings-view__label">Loudness Target</span>
        <div class="settings-view__segmented" role="radiogroup" aria-label="Loudness Target">
          <button type="button" class="settings-view__seg-btn" data-lufs="-19">
            <span>Quiet</span>
            <span class="settings-view__seg-sub">-19 LUFS</span>
          </button>
          <button type="button" class="settings-view__seg-btn" data-lufs="-14">
            <span>Balanced</span>
            <span class="settings-view__seg-sub">-14 LUFS</span>
          </button>
          <button type="button" class="settings-view__seg-btn" data-lufs="-11">
            <span>Loud</span>
            <span class="settings-view__seg-sub">-11 LUFS</span>
          </button>
        </div>
      </div>

      <div class="settings-view__field">
        <span class="settings-view__label">Normalization Strength</span>
        <div class="settings-view__segmented" role="radiogroup" aria-label="Normalization Strength">
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="1">
            <span>100%</span>
            <span class="settings-view__seg-sub">Full</span>
          </button>
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="0.5">
            <span>50%</span>
            <span class="settings-view__seg-sub">Gentle</span>
          </button>
          <button type="button" class="settings-view__seg-btn settings-view__strength-btn" data-strength="0.25">
            <span>25%</span>
            <span class="settings-view__seg-sub">Subtle</span>
          </button>
        </div>
      </div>

      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="audio-clip-toggle">Prevent Clipping</label>
          <span class="settings-view__hint">Caps gain using measured true-peak headroom without compression.</span>
        </div>
        <input id="audio-clip-toggle" class="settings-view__switch" type="checkbox" checked />
      </div>
    </div>

    <h2 class="settings-view__title">Optimization</h2>
    <div class="settings-view__section">
      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="ui-lowfx-toggle">Reduced background effects</label>
          <span class="settings-view__hint">Caps the ambient background to ~30 fps and half resolution. Saves CPU/GPU.</span>
        </div>
        <input id="ui-lowfx-toggle" class="settings-view__switch" type="checkbox" />
      </div>
      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="ui-reduce-motion-toggle">Reduce animations</label>
          <span class="settings-view__hint">Minimises transitions and decorative animations across the interface.</span>
        </div>
        <input id="ui-reduce-motion-toggle" class="settings-view__switch" type="checkbox" />
      </div>
    </div>

    <h2 class="settings-view__title">Music Services</h2>
    <div class="settings-view__section">
      <span class="settings-view__label">Yandex Music</span>
      <span class="settings-view__hint" id="yandex-status" role="status">Checking connection...</span>
      <div id="yandex-code" class="settings-view__field" hidden>
        <div class="settings-view__yandex-instruction">
          <span class="settings-view__hint">Open this address and enter the code:</span>
          <a id="yandex-url" class="settings-view__yandex-link" href="#"></a>
        </div>
        <div class="settings-view__yandex-code-row">
          <input id="yandex-user-code" class="settings-view__yandex-code" type="text" readonly aria-label="Yandex verification code" />
          <button type="button" id="yandex-copy-code" class="settings-view__clear">Copy</button>
        </div>
        <span id="yandex-action-hint" class="settings-view__hint" role="status"></span>
      </div>
      <div class="settings-view__row">
        <button type="button" id="yandex-connect" class="settings-view__save">Connect</button>
        <button type="button" id="yandex-disconnect" class="settings-view__clear">Disconnect</button>
      </div>
    </div>

    <h2 class="settings-view__title">Discovery Settings</h2>

    <div class="settings-view__section">
      <label class="settings-view__label" for="listenbrainz-token">ListenBrainz User Token (Optional)</label>
      <div class="settings-view__row">
        <input id="listenbrainz-token" class="settings-view__input" type="password" autocomplete="off" placeholder="Optional ListenBrainz token" />
        <button type="button" id="listenbrainz-save" class="settings-view__save">Save</button>
        <button type="button" id="listenbrainz-clear" class="settings-view__clear">Clear</button>
      </div>
      <span class="settings-view__hint" id="listenbrainz-hint"></span>
    </div>

    <div class="settings-view__section">
      <span class="settings-view__label">Local Taste Profile</span>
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
        if (hint) hint.textContent = "Could not open the browser. Open the address manually.";
      });
    });
    this.querySelector<HTMLButtonElement>("#yandex-copy-code")?.addEventListener("click", () => {
      void this.copyYandexCode();
    });

    this.renderAudioSettings();

    const lowFx = this.querySelector<HTMLInputElement>("#ui-lowfx-toggle");
    if (lowFx) {
      lowFx.checked = localStorage.getItem("ui-lowfx") === "1";
      lowFx.addEventListener("change", () => {
        if (lowFx.checked) localStorage.setItem("ui-lowfx", "1");
        else localStorage.removeItem("ui-lowfx");
        window.dispatchEvent(new Event("ui-lowfx-changed"));
      });
    }

    if (!document.getElementById("ui-reduce-motion-style")) {
      const style = document.createElement("style");
      style.id = "ui-reduce-motion-style";
      style.textContent =
        ".reduce-motion *, .reduce-motion *::before, .reduce-motion *::after{animation-duration:.001ms!important;transition-duration:.001ms!important}";
      document.head.appendChild(style);
    }

    const reduceMotion = this.querySelector<HTMLInputElement>("#ui-reduce-motion-toggle");
    if (reduceMotion) {
      reduceMotion.checked = localStorage.getItem("ui-reduce-motion") === "1";
      document.documentElement.classList.toggle("reduce-motion", reduceMotion.checked);
      reduceMotion.addEventListener("change", () => {
        if (reduceMotion.checked) localStorage.setItem("ui-reduce-motion", "1");
        else localStorage.removeItem("ui-reduce-motion");
        document.documentElement.classList.toggle("reduce-motion", reduceMotion.checked);
      });
    }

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
    this.showYandex({ status: "error", message: "Could not access Yandex Music authorization or secure storage.", verification_url: null, user_code: null });
  }

  private async copyYandexCode(): Promise<void> {
    const input = this.querySelector<HTMLInputElement>("#yandex-user-code");
    const hint = this.querySelector<HTMLElement>("#yandex-action-hint");
    if (!input?.value) return;
    try {
      await navigator.clipboard.writeText(input.value);
      if (hint) hint.textContent = "Code copied.";
    } catch {
      input.focus();
      input.select();
      if (hint) hint.textContent = "Copy unavailable. The code is selected for manual copying.";
    }
  }

  private showYandex(status: YandexAuthStatus): void {
    const message = this.querySelector<HTMLElement>("#yandex-status");
    const code = this.querySelector<HTMLElement>("#yandex-code");
    const link = this.querySelector<HTMLAnchorElement>("#yandex-url");
    const userCode = this.querySelector<HTMLInputElement>("#yandex-user-code");
    const connect = this.querySelector<HTMLButtonElement>("#yandex-connect");
    const disconnect = this.querySelector<HTMLButtonElement>("#yandex-disconnect");
    if (message) message.textContent = status.message;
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
      disconnect.textContent = status.status === "starting" || status.status === "pending" ? "Cancel and disconnect" : "Disconnect";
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
      if (this.hintEl) this.hintEl.textContent = `Save failed: ${String(err)}`;
    }
  }

  private applySnapshot(snap: RecommendationSettingsSnapshot): void {
    if (this.hintEl) {
      this.hintEl.textContent = snap.has_optional_token
        ? `Optional token active (${snap.token_hint ?? "configured"}). Stored locally; never logged.`
        : "Not required — core ListenBrainz discovery works without an account. Optional token enables prompt LB Radio and metadata lookup.";
    }
    if (this.statsEl) {
      this.statsEl.textContent = `${snap.liked_tracks} liked · ${snap.disliked_tracks} disliked · ${snap.known_artists} artists · ${snap.listening_events} plays · ${snap.cooldown_days}d cooldown`;
    }
  }
}

export { TARGET_PRESETS };

if (!customElements.get("settings-view")) {
  customElements.define("settings-view", SettingsView);
}
