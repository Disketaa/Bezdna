import { Component } from "../core/component";
import { player, type Track } from "../core/ipc";
import "../components/search-input";
import "../components/track-list";
import type { TrackList } from "../components/track-list";
import "./search-view.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="search-view">
    <search-input></search-input>
    <div class="search-view__results">
      <track-list></track-list>
    </div>
  </div>
`;

export class SearchView extends Component {
  private list: TrackList | null = null;
  private requestId = 0;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.list = this.querySelector<TrackList>("track-list");
    this.addEventListener("search", (event) => {
      const detail = (event as CustomEvent<{ query: string }>).detail;
      void this.runSearch(detail.query);
    });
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

  private async runSearch(query: string): Promise<void> {
    const requestId = ++this.requestId;
    console.log("[search] query", query);
    if (!query.trim()) {
      this.list?.setTracks([]);
      return;
    }
    try {
      const tracks = await player.search(query, 20);
      console.log("[search] results", tracks.length);
      if (requestId !== this.requestId) return;
      this.list?.setTracks(tracks);
    } catch (error) {
      console.error("search failed", error);
      if (requestId !== this.requestId) return;
      this.list?.setTracks([]);
    }
  }
}

if (!customElements.get("search-view")) {
  customElements.define("search-view", SearchView);
}