import { Component } from "../core/component";
import "./playback-dock.css";

export class PlaybackDock extends Component {}

if (!customElements.get("playback-dock")) {
  customElements.define("playback-dock", PlaybackDock);
}
