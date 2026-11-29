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
    if (this.hasAttribute("animated")) {
      this.updateAnimatedRows(tracks);
      return;
    }
    this.rows.replaceChildren();
    for (const track of tracks) {
      const row = document.createElement("track-row") as TrackRow;
      row.setTrack(track);
      row.toggleAttribute("active", track.id === this.activeId);
      this.rows.appendChild(row);
    }
  }

  private updateAnimatedRows(tracks: Track[]): void {
    if (!this.rows) return;
    const rows = this.rows;
    const existing = new Map<string, TrackRow>();
    for (const child of Array.from(rows.children)) {
      const row = child as TrackRow;
      if (row.track) existing.set(row.track.id, row);
    }
    const wanted = new Set(tracks.map((track) => track.id));
    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    for (const [id, row] of existing) {
      if (wanted.has(id) || row.classList.contains("track-list__row--leaving")) continue;
      if (reducedMotion) {
        row.remove();
        continue;
      }
      row.classList.remove("track-list__row--entering");
      row.classList.add("track-list__row--leaving");
      row.setAttribute("aria-hidden", "true");
      row.inert = true;
      row.addEventListener("animationend", (event) => {
        if (event.target !== row || event.animationName !== "search-track-leave") return;
        if (row.classList.contains("track-list__row--leaving")) row.remove();
      });
    }
    let position: ChildNode | null = rows.firstChild;
    for (const track of tracks) {
      let row = existing.get(track.id);
      if (row) {
        row.classList.remove("track-list__row--leaving");
        row.removeAttribute("aria-hidden");
        row.inert = false;
        row.setTrack(track);
      } else {
        row = document.createElement("track-row") as TrackRow;
        row.setTrack(track);
        if (!reducedMotion) {
          row.classList.add("track-list__row--entering");
          const enteringRow = row;
          row.addEventListener("animationend", (event) => {
            if (event.target === enteringRow && event.animationName === "search-track-enter") {
              enteringRow.classList.remove("track-list__row--entering");
            }
          });
        }
      }
      row.toggleAttribute("active", track.id === this.activeId);
      if (row !== position) rows.insertBefore(row, position);
      position = row.nextSibling;
    }
  }

  getTracks(): Track[] {
    return this.tracks;
  }

  clearImmediately(): void {
    this.tracks = [];
    this.rows?.replaceChildren();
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
