import { Component } from "../core/component";
import { player, type RecommendationSettingsSnapshot } from "../core/ipc";
import "./settings-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="settings-view">
    <h2 class="settings-view__title">Discovery Settings</h2>

    <div class="settings-view__section">
      <label class="settings-view__label" for="listenbrainz-token">ListenBrainz User Token (Optional)</label>
      <div class="settings-view__row">
        <input id="listenbrainz-token" class="settings-view__input" type="password" autocomplete="off" placeholder="Optional ListenBrainz token" />
        <button type="button" class="settings-view__save">Save</button>
        <button type="button" class="settings-view__clear">Clear</button>
      </div>
      <span class="settings-view__hint"></span>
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
  private rendered = false;

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);

    this.inputEl = this.querySelector<HTMLInputElement>("#listenbrainz-token");
    this.saveBtn = this.querySelector<HTMLButtonElement>(".settings-view__save");
    this.clearBtn = this.querySelector<HTMLButtonElement>(".settings-view__clear");
    this.hintEl = this.querySelector<HTMLSpanElement>(".settings-view__hint");
    this.statsEl = this.querySelector<HTMLSpanElement>(".settings-view__stats");

    this.saveBtn?.addEventListener("click", () => {
      const value = this.inputEl?.value.trim() ?? "";
      if (!value) return;
      void this.saveToken(value);
    });

    this.clearBtn?.addEventListener("click", () => {
      void this.saveToken(null);
    });

    void this.refresh();
  }

  async refresh(): Promise<void> {
    try {
      const snap = await player.getRecommendationSettings();
      this.applySnapshot(snap);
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

if (!customElements.get("settings-view")) {
  customElements.define("settings-view", SettingsView);
}
