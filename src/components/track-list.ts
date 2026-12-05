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
  private leaveHandlers = new WeakMap<TrackRow, (event: AnimationEvent) => void>();

  protected override render(): void {
    if (this.rows) return;
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.rows = this.querySelector<HTMLDivElement>(".track-list__rows");
    this.setTracks(this.tracks);
  }

  setTracks(tracks: Track[]): void {
    this.tracks = tracks;
    if (!this.rows) return;
    this.updateRows(tracks);
  }

  private updateRows(tracks: Track[]): void {
    if (!this.rows) return;
    const rows = this.rows;
    const existing = new Map<string, TrackRow[]>();
    for (const child of Array.from(rows.children)) {
      const row = child as TrackRow;
      if (!row.track) continue;
      const group = existing.get(row.track.id) ?? [];
      group.push(row);
      existing.set(row.track.id, group);
    }
    const animate =
      this.hasAttribute("animated") &&
      !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let position: ChildNode | null = rows.firstChild;
    for (const track of tracks) {
      let row = existing.get(track.id)?.shift();
      if (row) {
        const leaveHandler = this.leaveHandlers.get(row);
        if (leaveHandler) {
          row.removeEventListener("animationend", leaveHandler);
          this.leaveHandlers.delete(row);
        }
        row.classList.remove("track-list__row--leaving");
        row.removeAttribute("aria-hidden");
        row.inert = false;
        row.setTrack(track);
      } else {
        row = document.createElement("track-row") as TrackRow;
        row.setTrack(track);
        if (animate) {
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
    for (const group of existing.values()) {
      for (const row of group) {
        if (!animate) {
          row.remove();
          continue;
        }
        if (row.classList.contains("track-list__row--leaving")) continue;
        row.classList.remove("track-list__row--entering");
        row.classList.add("track-list__row--leaving");
        row.setAttribute("aria-hidden", "true");
        row.inert = true;
        const onAnimationEnd = (event: AnimationEvent): void => {
          if (event.target !== row || event.animationName !== "search-track-leave") return;
          row.removeEventListener("animationend", onAnimationEnd);
          this.leaveHandlers.delete(row);
          if (row.classList.contains("track-list__row--leaving")) row.remove();
        };
        this.leaveHandlers.set(row, onAnimationEnd);
        row.addEventListener("animationend", onAnimationEnd);
      }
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
    if (this.activeId === trackId) return;
    const previousId = this.activeId;
    this.activeId = trackId;
    if (!this.rows) return;
    for (const child of Array.from(this.rows.children)) {
      const row = child as TrackRow;
      if (row.track && (row.track.id === previousId || row.track.id === trackId)) {
        row.toggleAttribute("active", row.track.id === trackId);
      }
    }
  }

  markTrackUnavailable(trackId: string, reason: string): void {
    if (!this.tracks.some((track) => track.id === trackId)) return;
    for (let i = 0; i < this.tracks.length; i++) {
      const track = this.tracks[i];
      if (track?.id === trackId) {
        this.tracks[i] = { ...track, playable: false, unavailable_reason: reason };
      }
    }
    if (!this.rows) return;
    for (const child of Array.from(this.rows.children)) {
      const row = child as TrackRow;
      if (row.track?.id === trackId) {
        row.setTrack({ ...row.track, playable: false, unavailable_reason: reason });
      }
    }
  }
}

if (!customElements.get("track-list")) {
  customElements.define("track-list", TrackList);
}
