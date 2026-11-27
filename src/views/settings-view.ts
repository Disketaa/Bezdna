import { Component } from "../core/component";
import {
  player,
  type AudioSettings,
  type RecommendationSettingsSnapshot,
} from "../core/ipc";
import "./settings-view.css";

const DEFAULT_AUDIO_SETTINGS: AudioSettings = {
  normalization_enabled: true,
  target_lufs: -14,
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

      <div class="settings-view__toggle-row">
        <div class="settings-view__toggle-copy">
          <label class="settings-view__label" for="audio-clip-toggle">Prevent Clipping</label>
          <span class="settings-view__hint">Oversampled lookahead true-peak limiter protects against distortion.</span>
        </div>
        <input id="audio-clip-toggle" class="settings-view__switch" type="checkbox" checked />
      </div>

      <details class="settings-view__advanced">
        <summary class="settings-view__advanced-summary">Advanced Gain &amp; Limiter</summary>
        <div class="settings-view__advanced-body">
          <div class="settings-view__slider-row">
            <div class="settings-view__slider-head">
              <label class="settings-view__label" for="audio-max-gain">Maximum Positive Gain</label>
              <span class="settings-view__value" id="audio-max-gain-val">+12.0 dB</span>
            </div>
            <input id="audio-max-gain" class="settings-view__range" type="range" min="0" max="18" step="0.5" value="12" />
          </div>
          <div class="settings-view__slider-row">
            <div class="settings-view__slider-head">
              <label class="settings-view__label" for="audio-ceiling">True Peak Ceiling</label>
              <span class="settings-view__value" id="audio-ceiling-val">-1.0 dBTP</span>
            </div>
            <input id="audio-ceiling" class="settings-view__range" type="range" min="-3" max="0" step="0.1" value="-1" />
          </div>
        </div>
      </details>
    </div>

    <h2 class="settings-view__title">Discovery Settings</h2>

    <div class="settings-view__section">
      <label class="settings-view__label" for="listenbrainz-token">ListenBrainz User Token (Optional)</label>
      <div class="settings-view__row">
        <input id="listenbrainz-token" class="settings-view__input" type="password" autocomplete="off" placeholder="Optional ListenBrainz token" />
        <button type="button" class="settings-view__save">Save</button>
        <button type="button" class="settings-view__clear">Clear</button>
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
  private maxGainInput: HTMLInputElement | null = null;
  private maxGainVal: HTMLSpanElement | null = null;
  private ceilingInput: HTMLInputElement | null = null;
  private ceilingVal: HTMLSpanElement | null = null;

  private audioSettings: AudioSettings = { ...DEFAULT_AUDIO_SETTINGS };
  private rendered = false;

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);

    this.inputEl = this.querySelector<HTMLInputElement>("#listenbrainz-token");
    this.saveBtn = this.querySelector<HTMLButtonElement>(".settings-view__save");
    this.clearBtn = this.querySelector<HTMLButtonElement>(".settings-view__clear");
    this.hintEl = this.querySelector<HTMLSpanElement>("#listenbrainz-hint");
    this.statsEl = this.querySelector<HTMLSpanElement>(".settings-view__stats");

    this.normToggle = this.querySelector<HTMLInputElement>("#audio-norm-toggle");
    this.clipToggle = this.querySelector<HTMLInputElement>("#audio-clip-toggle");
    this.targetBtns = Array.from(
      this.querySelectorAll<HTMLButtonElement>(".settings-view__seg-btn"),
    );
    this.maxGainInput = this.querySelector<HTMLInputElement>("#audio-max-gain");
    this.maxGainVal = this.querySelector<HTMLSpanElement>("#audio-max-gain-val");
    this.ceilingInput = this.querySelector<HTMLInputElement>("#audio-ceiling");
    this.ceilingVal = this.querySelector<HTMLSpanElement>("#audio-ceiling-val");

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

    this.maxGainInput?.addEventListener("input", () => {
      const val = Number(this.maxGainInput?.value);
      if (!Number.isFinite(val)) return;
      this.audioSettings.max_gain_db = val;
      this.renderAudioSettings();
      void this.persistAudioSettings();
    });

    this.ceilingInput?.addEventListener("input", () => {
      const val = Number(this.ceilingInput?.value);
      if (!Number.isFinite(val)) return;
      this.audioSettings.ceiling_dbtp = val;
      this.renderAudioSettings();
      void this.persistAudioSettings();
    });

    this.saveBtn?.addEventListener("click", () => {
      const value = this.inputEl?.value.trim() ?? "";
      if (!value) return;
      void this.saveToken(value);
    });

    this.clearBtn?.addEventListener("click", () => {
      void this.saveToken(null);
    });

    this.renderAudioSettings();
    void this.refresh();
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

    if (this.maxGainInput) {
      this.maxGainInput.value = String(s.max_gain_db);
      this.maxGainInput.disabled = !s.normalization_enabled;
    }
    if (this.maxGainVal) {
      this.maxGainVal.textContent = `+${s.max_gain_db.toFixed(1)} dB`;
    }
    if (this.ceilingInput) {
      this.ceilingInput.value = String(s.ceiling_dbtp);
      this.ceilingInput.disabled = !s.prevent_clipping;
    }
    if (this.ceilingVal) {
      this.ceilingVal.textContent = `${s.ceiling_dbtp.toFixed(1)} dBTP`;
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
