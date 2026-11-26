import vinylUrl from "../assets/vynil.svg?url";
import { Component } from "../core/component";
import "./album-cover.css";

const template = document.createElement("template");
template.innerHTML = `
  <div class="album-cover">
    <img class="album-cover__vinyl" alt="" aria-hidden="true" />
    <div class="album-cover__art"></div>
  </div>
`;

export class AlbumCover extends Component {
  static observedAttributes = ["src", "alt", "playing"];

  private art: HTMLDivElement | null = null;
  private vinyl: HTMLImageElement | null = null;
  private spin: Animation | null = null;

  protected override render(): void {
    const fragment = template.content.cloneNode(true) as DocumentFragment;
    this.appendChild(fragment);
    this.art = this.querySelector<HTMLDivElement>(".album-cover__art");
    this.vinyl = this.querySelector<HTMLImageElement>(".album-cover__vinyl");
    if (this.vinyl) {
      this.vinyl.src = vinylUrl;
      this.spin = this.vinyl.animate(
        [{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }],
        { duration: 4000, iterations: Infinity, easing: "linear" },
      );
      this.spin.pause();
    }
    this.applySource();
    this.applyPlaying();
  }

  protected attributeChangedCallback(): void {
    this.applySource();
    this.applyPlaying();
  }

  private applyPlaying(): void {
    const playing = this.getAttribute("playing") === "true";
    if (!this.spin) return;
    if (playing) {
      this.spin.playbackRate = 1;
      this.spin.play();
    } else {
      this.spin.updatePlaybackRate(0);
    }
  }

  private applySource(): void {
    if (!this.art) return;
    const src = this.getAttribute("src");
    if (src) {
      this.art.style.backgroundImage = `url("${src}")`;
      this.art.setAttribute("role", "img");
      this.art.setAttribute("aria-label", this.getAttribute("alt") ?? "");
    } else {
      this.art.style.backgroundImage = "";
      this.art.removeAttribute("role");
      this.art.removeAttribute("aria-label");
    }
  }
}

if (!customElements.get("album-cover")) {
  customElements.define("album-cover", AlbumCover);
}