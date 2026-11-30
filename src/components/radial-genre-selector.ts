import { Component } from "../core/component";
import { t } from "../core/i18n";
import "./radial-genre-selector.css";

interface RadialSeedOption {
  id: string;
  label: string;
  kind: "genre" | "for_you" | "deep";
}

const GENRE_SEEDS: readonly RadialSeedOption[] = [
  { id: "Breakcore", label: "Breakcore", kind: "genre" },
  { id: "IDM", label: "IDM", kind: "genre" },
  { id: "Ambient", label: "Ambient", kind: "genre" },
  { id: "Industrial Ambient", label: "Industrial", kind: "genre" },
  { id: "Dark Ambient", label: "Dark Amb", kind: "genre" },
  { id: "Drum and Bass", label: "DnB", kind: "genre" },
  { id: "Jungle", label: "Jungle", kind: "genre" },
  { id: "House", label: "House", kind: "genre" },
];

export class RadialGenreSelector extends Component {
  private selectedId = "for_you";
  private buttons = new Map<string, HTMLButtonElement>();
  private centerBtn: HTMLButtonElement | null = null;

  protected override render(): void {
    if (this.buttons.size > 0) return;

    const ring = document.createElement("div");
    ring.className = "radial-selector";

    const orbit = document.createElement("div");
    orbit.className = "radial-selector__orbit";

    const center = document.createElement("button");
    center.type = "button";
    center.className = "radial-selector__center";
    center.textContent = t("forYou");
    center.addEventListener("click", () => {
      this.setSelected("for_you", true);
    });
    this.centerBtn = center;

    GENRE_SEEDS.forEach((seed, index) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "radial-selector__node";
      btn.textContent = seed.label;
      btn.dataset.tooltip = seed.id;
      const angleDeg = (index * 360) / GENRE_SEEDS.length - 90;
      btn.style.setProperty("--angle", `${angleDeg}deg`);
      btn.addEventListener("click", () => {
        this.setSelected(seed.id, true);
      });
      this.buttons.set(seed.id, btn);
      orbit.appendChild(btn);
    });

    ring.append(orbit, center);
    this.appendChild(ring);
    this.sync();
  }

  getSelectedSeed(): string {
    return this.selectedId;
  }

  setSelected(seedId: string, emit = false): void {
    this.selectedId = seedId;
    this.sync();
    if (emit) {
      this.dispatchEvent(
        new CustomEvent("seed-select", {
          detail: { seed: seedId },
          bubbles: true,
          composed: true,
        }),
      );
    }
  }

  private sync(): void {
    const isForYou = this.selectedId === "for_you";
    this.centerBtn?.classList.toggle("radial-selector__center--active", isForYou);
    for (const [id, btn] of this.buttons) {
      btn.classList.toggle("radial-selector__node--active", id === this.selectedId);
    }
  }
}

if (!customElements.get("radial-genre-selector")) {
  customElements.define("radial-genre-selector", RadialGenreSelector);
}
