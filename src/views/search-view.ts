import { Component } from "../core/component";
import { player, type Track } from "../core/ipc";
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

      this.inputEl?.addEventListener("focusin", () => {
        if (!this.open && this.tracks.length > 0 && this.inputEl?.getValue().trim()) {
          this.setOpen(true);
        }
      });

      this.addEventListener("keydown", (event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          if (this.open) {
            this.setOpen(false);
          } else {
            this.inputEl?.clear();
          }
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
    this.open = open && this.tracks.length > 0;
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
    console.log("[search] query", query);
    if (!query.trim()) {
      this.tracks = [];
      this.list?.setTracks([]);
      this.setOpen(false);
      return;
    }
    try {
      const tracks = await player.search(query, 20);
      console.log("[search] results", tracks.length);
      if (requestId !== this.requestId) return;
      this.tracks = tracks;
      this.list?.setTracks(tracks);
      this.setOpen(tracks.length > 0);
    } catch (error) {
      console.error("search failed", error);
      if (requestId !== this.requestId) return;
      this.tracks = [];
      this.list?.setTracks([]);
      this.setOpen(false);
    }
  }
}

if (!customElements.get("search-view")) {
  customElements.define("search-view", SearchView);
}
