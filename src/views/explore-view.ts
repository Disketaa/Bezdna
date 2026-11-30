import { Component } from "../core/component";
import { t } from "../core/i18n";
import { attachRange } from "../core/range";
import { renderTrackTitle } from "../core/track-format";
import {
  player,
  type FeedbackType,
  type RadioMode,
  type RadioQueueSnapshot,
  type RadioTrackItem,
} from "../core/ipc";
import "../components/radial-genre-selector";
import type { RadialGenreSelector } from "../components/radial-genre-selector";
import "../styles/range.css";
import "./explore-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="explore-view">
    <div class="explore-view__hero">
      <radial-genre-selector></radial-genre-selector>
      <div class="explore-view__controls">
        <div class="explore-view__heading">
          <span class="explore-view__mode-label">${t("forYou")}</span>
          <span class="explore-view__status" hidden></span>
        </div>
        <div class="explore-view__depth">
          <div class="explore-view__depth-head">
            <span class="explore-view__depth-label">${t("discoveryDepth")}</span>
            <span class="explore-view__depth-value">50</span>
          </div>
          <div class="range explore-view__depth-range" role="slider" aria-label="${t("discoveryDepth")}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="50" tabindex="0">
            <div class="range__track">
              <div class="range__fill"></div>
            </div>
          </div>
        </div>
        <div class="explore-view__actions">
          <button type="button" class="explore-view__start reveal-outline">${t("startRadio")}</button>
          <button type="button" class="explore-view__deep reveal-outline" data-tooltip="${t("deepHint")}">${t("deepDiscovery")}</button>
        </div>
      </div>
    </div>

    <div class="explore-view__feedback" hidden>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-fb="like">${t("like")}</button>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-fb="dislike">${t("dislike")}</button>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-fb="more_like_this">${t("moreLike")}</button>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-fb="less_like_this">${t("lessLike")}</button>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-seed="track">${t("trackRadio")}</button>
      <button type="button" class="explore-view__fb-btn reveal-outline" data-seed="artist">${t("artistRadio")}</button>
    </div>

    <div class="explore-view__queue"></div>
  </div>
`;

export class ExploreView extends Component {
  private selector: RadialGenreSelector | null = null;
  private modeLabelEl: HTMLSpanElement | null = null;
  private statusEl: HTMLSpanElement | null = null;
  private depthValEl: HTMLSpanElement | null = null;
  private depthRangeEl: HTMLElement | null = null;
  private depthFillEl: HTMLDivElement | null = null;
  private startBtn: HTMLButtonElement | null = null;
  private deepBtn: HTMLButtonElement | null = null;
  private feedbackBar: HTMLDivElement | null = null;
  private queueEl: HTMLDivElement | null = null;

  private depth = 50;
  private snapshot: RadioQueueSnapshot | null = null;
  private loading = false;
  private rendered = false;

  protected override render(): void {
    if (this.rendered) return;
    this.rendered = true;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);

    this.selector = this.querySelector<RadialGenreSelector>("radial-genre-selector");
    this.modeLabelEl = this.querySelector<HTMLSpanElement>(".explore-view__mode-label");
    this.statusEl = this.querySelector<HTMLSpanElement>(".explore-view__status");
    this.depthValEl = this.querySelector<HTMLSpanElement>(".explore-view__depth-value");
    this.depthRangeEl = this.querySelector<HTMLElement>(".explore-view__depth-range");
    this.depthFillEl = this.querySelector<HTMLDivElement>(".explore-view__depth-range .range__fill");
    this.startBtn = this.querySelector<HTMLButtonElement>(".explore-view__start");
    this.deepBtn = this.querySelector<HTMLButtonElement>(".explore-view__deep");
    this.feedbackBar = this.querySelector<HTMLDivElement>(".explore-view__feedback");
    this.queueEl = this.querySelector<HTMLDivElement>(".explore-view__queue");

    this.selector?.addEventListener("seed-select", (e) => {
      const seed = (e as CustomEvent<{ seed: string }>).detail.seed;
      this.updateModeHeading(seed);
    });

    if (this.depthRangeEl) {
      attachRange(this.depthRangeEl, (ratio) => {
        const next = Math.round(ratio * 100);
        this.setDepth(next, true);
      });
      this.depthRangeEl.addEventListener("keydown", (e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
          e.preventDefault();
          this.setDepth(Math.max(0, this.depth - 5), true);
        } else if (e.key === "ArrowRight" || e.key === "ArrowUp") {
          e.preventDefault();
          this.setDepth(Math.min(100, this.depth + 5), true);
        }
      });
    }

    this.startBtn?.addEventListener("click", () => {
      const seed = this.selector?.getSelectedSeed() ?? "for_you";
      const mode: RadioMode =
        seed === "for_you" ? { mode: "for_you" } : { mode: "genre_radio", genre: seed };
      this.dispatchStartRadio(mode);
    });

    this.deepBtn?.addEventListener("click", () => {
      const seed = this.selector?.getSelectedSeed() ?? "for_you";
      const mode: RadioMode = {
        mode: "deep_discovery",
        seed_genre: seed === "for_you" ? null : seed,
      };
      this.dispatchStartRadio(mode);
    });

    this.feedbackBar?.addEventListener("click", (e) => {
      const btn = (e.target as HTMLElement).closest<HTMLButtonElement>("button");
      if (!btn) return;
      const fb = btn.dataset.fb as FeedbackType | undefined;
      if (fb) {
        this.dispatchEvent(
          new CustomEvent("explore-feedback", {
            detail: { eventType: fb },
            bubbles: true,
            composed: true,
          }),
        );
        return;
      }
      const seedKind = btn.dataset.seed;
      if (seedKind === "track" || seedKind === "artist") {
        this.dispatchEvent(
          new CustomEvent("explore-seed-current", {
            detail: { kind: seedKind },
            bubbles: true,
            composed: true,
          }),
        );
      }
    });

    this.setDepth(this.depth, false);
    this.sync();
  }

  setSeedGenre(genre: string): void {
    this.selector?.setSelected(genre, false);
    this.updateModeHeading(genre);
  }

  setDepth(depth: number, persist = false): void {
    this.depth = Math.max(0, Math.min(100, Math.round(depth)));
    if (this.depthValEl) this.depthValEl.textContent = String(this.depth);
    if (this.depthFillEl) {
      this.depthFillEl.style.setProperty("--progress", String(this.depth / 100));
    }
    this.depthRangeEl?.setAttribute("aria-valuenow", String(this.depth));
    if (persist) {
      void player.radioSetDepth(this.depth).catch(() => {});
    }
  }

  setLoading(loading: boolean, message?: string): void {
    this.loading = loading;
    if (this.startBtn) {
      this.startBtn.disabled = loading;
      this.startBtn.textContent = t(loading ? "tuning" : "startRadio");
    }
    if (this.statusEl) {
      const text = message ?? (loading ? t("exploringGraph") : "");
      this.statusEl.textContent = text;
      this.statusEl.hidden = !text;
    }
  }

  setSnapshot(snapshot: RadioQueueSnapshot): void {
    this.snapshot = snapshot;
    this.setDepth(snapshot.discovery_depth, false);
    this.loading = false;
    if (this.startBtn) {
      this.startBtn.disabled = false;
      this.startBtn.textContent = t("startRadio");
    }
    this.sync();
  }

  setCurrentTrackFeedbackVisible(visible: boolean): void {
    if (this.feedbackBar) {
      this.feedbackBar.hidden = !visible;
    }
  }

  private updateModeHeading(seed: string): void {
    if (!this.modeLabelEl) return;
    this.modeLabelEl.textContent = seed === "for_you" ? t("forYou") : t("genreRadio", { name: seed });
  }

  private dispatchStartRadio(mode: RadioMode): void {
    this.dispatchEvent(
      new CustomEvent("radio-start", {
        detail: { mode, depth: this.depth },
        bubbles: true,
        composed: true,
      }),
    );
  }

  private sync(): void {
    if (this.statusEl) {
      const msg = this.snapshot?.status_message ?? (this.loading ? t("exploring") : "");
      this.statusEl.textContent = msg;
      this.statusEl.hidden = !msg;
    }
    if (!this.queueEl) return;
    const items = this.snapshot?.items ?? [];
    const currentIdx = this.snapshot?.current_index ?? -1;

    if (items.length === 0) {
      this.queueEl.replaceChildren();
      return;
    }

    const nodes = items.map((item, idx) => this.buildRow(item, idx, idx === currentIdx));
    this.queueEl.replaceChildren(...nodes);
  }

  private buildRow(item: RadioTrackItem, index: number, active: boolean): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "explore-row reveal-outline";
    btn.classList.toggle("explore-row--active", active);

    const main = document.createElement("div");
    main.className = "explore-row__main";

    const title = document.createElement("span");
    title.className = "explore-row__title";
    renderTrackTitle(title, item.track.title, item.track.artist);

    const artist = document.createElement("span");
    artist.className = "explore-row__artist";
    artist.textContent = item.track.artist;

    main.append(title, artist);

    const reason = document.createElement("span");
    reason.className = "explore-row__reason";
    reason.textContent = item.explanation.summary;

    btn.append(main, reason);
    btn.addEventListener("click", () => {
      this.dispatchEvent(
        new CustomEvent("radio-select-index", {
          detail: { index },
          bubbles: true,
          composed: true,
        }),
      );
    });
    return btn;
  }
}

if (!customElements.get("explore-view")) {
  customElements.define("explore-view", ExploreView);
}
