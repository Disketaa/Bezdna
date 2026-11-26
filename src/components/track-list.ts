import { Component } from "../core/component";
import type { Track } from "../core/ipc";
import "./track-row";
import "./track-list.css";

import type { TrackRow } from "./track-row";

const template = document.createElement("template");
template.innerHTML = `
  <div class="track-list__rows"></div>
`;

export class TrackList extends Component {
  private rows: HTMLDivElement | null = null;
  private tracks: Track[] = [];
  private activeId: string | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.rows = this.querySelector<HTMLDivElement>(".track-list__rows");
  }

  setTracks(tracks: Track[]): void {
    this.tracks = tracks;
    if (!this.rows) return;
    this.rows.replaceChildren();
    for (const track of tracks) {
      const row = document.createElement("track-row") as TrackRow;
      row.setTrack(track);
      row.toggleAttribute("active", track.id === this.activeId);
      this.rows.appendChild(row);
    }
  }

  getTracks(): Track[] {
    return this.tracks;
  }

  setActiveTrackId(trackId: string | null): void {
    this.activeId = trackId;
    if (!this.rows) return;
    for (const child of Array.from(this.rows.children)) {
      const row = child as TrackRow;
      row.toggleAttribute("active", row.track?.id === trackId);
    }
  }

  markTrackUnavailable(trackId: string, reason: string): void {
    const idx = this.tracks.findIndex((t) => t.id === trackId);
    const existing = this.tracks[idx];
    if (!existing) return;
    const updated: Track = {
      ...existing,
      playable: false,
      unavailable_reason: reason,
    };
    this.tracks[idx] = updated;
    if (!this.rows) return;
    for (const child of Array.from(this.rows.children)) {
      const row = child as TrackRow;
      if (row.track?.id === trackId) {
        row.setTrack(updated);
      }
    }
  }
}

if (!customElements.get("track-list")) {
  customElements.define("track-list", TrackList);
}