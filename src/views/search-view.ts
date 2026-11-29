import { Component } from "../core/component";
import { listenSearch, player, type Track } from "../core/ipc";
import "../components/search-input";
import type { SearchInput } from "../components/search-input";
import "../components/track-list";
import type { TrackList } from "../components/track-list";
import "./search-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-view reveal-outline">
    <search-input></search-input>
    <div class="search-view__popup" hidden>
      <div class="search-view__results">
        <div class="search-view__status" role="status"></div>
        <track-list></track-list>
      </div>
    </div>
  </div>
`;

export class SearchView extends Component {
  private viewEl: HTMLDivElement | null = null;
  private inputEl: SearchInput | null = null;
  private popupEl: HTMLDivElement | null = null;
  private resultsEl: HTMLDivElement | null = null;
  private list: TrackList | null = null;
  private requestId = 0;
  private rendered = false;
  private open = false;
  private tracks: Track[] = [];
  private sourceTracks: Record<string, Track[]> = {};
  private errors: string[] = [];
  private completed = 0;
  private unlisten: (() => void) | null = null;
  private resizeObserver: ResizeObserver | null = null;

  private onDocumentPointerDown = (event: PointerEvent): void => {
    if (!this.open) return;
    if (!this.contains(event.target as Node)) {
      this.setOpen(false);
    }
  };

  protected override render(): void {
    if (!this.rendered) {
      this.rendered = true;
      const fragment = template.content.cloneNode(true) as DocumentFragment;
      this.appendChild(fragment);
      this.viewEl = this.querySelector<HTMLDivElement>(".search-view");
      this.inputEl = this.querySelector<SearchInput>("search-input");
      this.popupEl = this.querySelector<HTMLDivElement>(".search-view__popup");
      this.resultsEl = this.querySelector<HTMLDivElement>(".search-view__results");
      this.list = this.querySelector<TrackList>("track-list");

      this.addEventListener("search", (event) => {
        const detail = (event as CustomEvent<{ query: string }>).detail;
        void this.runSearch(detail.query);
      });

      this.addEventListener("search-input-changed", () => {
        ++this.requestId;
        this.tracks = [];
        this.list?.setTracks([]);
        this.setOpen(false);
        void player.searchStream("", String(this.requestId)).catch(() => {});
      });

      this.inputEl?.addEventListener("focusin", () => {
        if (!this.open && this.tracks.length > 0 && this.inputEl?.getValue().trim()) {
          this.setOpen(true);
        }
      });

      this.addEventListener("keydown", (event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          this.inputEl?.clear();
          this.inputEl?.blur();
        }
      });

      if (this.resultsEl && typeof ResizeObserver !== "undefined") {
        this.resizeObserver = new ResizeObserver(() => this.syncScrollbarRadius());
        this.resizeObserver.observe(this.resultsEl);
      }
    }
    document.addEventListener("pointerdown", this.onDocumentPointerDown);
  }

  disconnectedCallback(): void {
    document.removeEventListener("pointerdown", this.onDocumentPointerDown);
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    this.unlisten?.();
    this.unlisten = null;
  }

  focusSearch(): void {
    this.inputEl?.focusAndSelect();
    if (this.tracks.length > 0 && this.inputEl?.getValue().trim()) {
      this.setOpen(true);
    }
  }

  getTracks(): Track[] {
    return this.list?.getTracks() ?? [];
  }

  setActiveTrackId(trackId: string | null): void {
    this.list?.setActiveTrackId(trackId);
  }

  markTrackUnavailable(trackId: string, reason: string): void {
    this.list?.markTrackUnavailable(trackId, reason);
  }

  private setOpen(open: boolean): void {
    this.open = open;
    this.viewEl?.classList.toggle("search-view--open", this.open);
    if (this.popupEl) {
      this.popupEl.hidden = !this.open;
      this.syncScrollbarRadius();
    }
  }

  private syncScrollbarRadius(): void {
    if (!this.popupEl || !this.resultsEl || this.popupEl.hidden) {
      this.resultsEl?.classList.remove("search-view__results--scrollable");
      return;
    }
    const hasScrollbar = this.resultsEl.scrollHeight > this.resultsEl.clientHeight;
    this.resultsEl.classList.toggle("search-view__results--scrollable", hasScrollbar);
  }

  private async runSearch(query: string): Promise<void> {
    const requestId = ++this.requestId;
    this.unlisten?.();
    this.unlisten = null;
    if (!query.trim()) {
      this.tracks = [];
      this.list?.setTracks([]);
      this.setOpen(false);
      void player.searchStream("", String(requestId)).catch(() => {});
      return;
    }
    this.sourceTracks = {};
    this.errors = [];
    this.completed = 0;
    this.tracks = [];
    this.list?.setTracks([]);
    this.setStatus("Загрузка...");
    this.setOpen(true);
    try {
      const unlisten = await listenSearch((update) => {
        if (requestId !== this.requestId || update.search_id !== String(requestId)) return;
        this.sourceTracks[update.source] = update.items;
        if (update.error) this.errors.push(update.source === "soundcloud" ? "SoundCloud не ответил" : "Яндекс не ответил");
        this.completed += 1;
        this.tracks = [...(this.sourceTracks.yandex ?? []), ...(this.sourceTracks.soundcloud ?? [])];
        this.list?.setTracks(this.tracks);
        const status = this.errors.join(" · ") || (this.completed < 2 ? "Загрузка..." : this.tracks.length ? "" : "Ничего не найдено");
        this.setStatus(status);
      });
      if (requestId !== this.requestId) { unlisten(); return; }
      this.unlisten = unlisten;
      await player.searchStream(query, String(requestId));
    } catch (error) {
      if (requestId !== this.requestId) return;
      console.error("search failed", error);
      this.tracks = [];
      this.list?.setTracks([]);
      this.setStatus("Поиск недоступен");
    }
  }

  private setStatus(message: string): void {
    const status = this.querySelector<HTMLElement>(".search-view__status");
    if (status) status.textContent = message;
  }
}

if (!customElements.get("search-view")) {
  customElements.define("search-view", SearchView);
}
