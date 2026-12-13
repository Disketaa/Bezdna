import { t } from "../core/i18n";
import { volumeSliderBehavior } from "../modules/dock";
import type { BezdnaSeekBar } from "../ui/primitives/seek-bar";
import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaTitlebar } from "../modules/titlebar";
import type { BezdnaQueueStrip } from "../ui/components/queue-strip";
import { icons } from "../ui/icons";
import { createDevelopmentControls } from "./titlebar-controls";
import { renderColorGallery } from "./gallery-colors";
import { devT } from "./translations";
import registryText from "../ui/registry.json?raw";
import tokenText from "../design/tokens.css?raw";
import "./gallery.css";
import "./gallery-colors.css";

type Example = {
  name: string;
  variant?: string;
  state?: string;
  properties?: Record<string, string | number | boolean>;
};
type Entry = {
  id: string;
  source: string;
  status: string;
  variants: string[];
  states: string[];
  properties: string[];
  examples: Example[];
};
const modules = { ...import.meta.glob("../ui/**/*.ts"), ...import.meta.glob("../modules/**/*.ts") };
const registry = JSON.parse(registryText) as { components: Entry[] };

export function openGallery(): void {
  const existing = document.querySelector<HTMLDialogElement>("#dev-gallery");
  if (existing) {
    existing.show();
    return;
  }
  const dialog = document.createElement("dialog");
  dialog.id = "dev-gallery";
  dialog.setAttribute("role", "dialog");
  dialog.setAttribute("aria-label", devT("gallery"));
  dialog.innerHTML = `
    <header><strong>${devT("gallery")}</strong><button type="button" data-close>${devT("close")}</button></header>
    <nav aria-label="${devT("gallerySections")}"><button type="button" data-page="components">${devT("galleryComponents")}</button><button type="button" data-page="tokens">${devT("galleryTokens")}</button><button type="button" data-page="colors">${devT("galleryColors")}</button><button type="button" data-page="typography">${devT("galleryTypography")}</button><button type="button" data-page="iconography">${devT("galleryIconography")}</button><button type="button" data-page="geometry">${devT("galleryGeometry")}</button></nav>
    <div class="gallery-controls">
      <label>${devT("galleryViewport")} <select data-preset><option value="360">360</option><option value="390">390</option><option value="768">768</option><option value="1024">1024</option><option value="1440" selected>1440</option><option value="custom">${devT("galleryCustom")}</option></select></label>
      <label>${devT("galleryWidth")} <input data-width type="number" min="1" value="1440"></label>
      <label>${devT("galleryHeight")} <input data-height type="number" min="1" value="900"></label>
      <label>${devT("galleryDensity")} <select data-density><option value="comfortable">${devT("galleryComfortable")}</option><option value="compact">${devT("galleryCompact")}</option></select></label>
    </div>
    <section data-content></section>
    <div class="gallery-viewport"><iframe data-preview aria-label="${devT("gallery")}"></iframe></div>
  `;
  document.body.append(dialog);
  const width = dialog.querySelector<HTMLInputElement>("[data-width]")!;
  const height = dialog.querySelector<HTMLInputElement>("[data-height]")!;
  const preset = dialog.querySelector<HTMLSelectElement>("[data-preset]")!;
  const density = dialog.querySelector<HTMLSelectElement>("[data-density]")!;
  const preview = dialog.querySelector<HTMLIFrameElement>("[data-preview]")!;
  preview.srcdoc =
    '<!doctype html><html><head><link rel="stylesheet" href="/src/dev/gallery-preview.css"></head><body></body></html>';
  const previewReady = new Promise<void>((resolve) =>
    preview.addEventListener("load", () => resolve(), { once: true }),
  );
  const content = dialog.querySelector<HTMLElement>("[data-content]")!;
  const resize = (): void => {
    preview.style.width = `${Math.max(1, Number(width.value) || 1)}px`;
    preview.style.height = `${Math.max(1, Number(height.value) || 1)}px`;
    if (preview.contentDocument?.body) preview.contentDocument.body.dataset.density = density.value;
  };
  preset.addEventListener("change", () => {
    if (preset.value !== "custom") width.value = preset.value;
    resize();
  });
  for (const input of [width, height])
    input.addEventListener("input", () => {
      preset.value = "custom";
      resize();
    });
  density.addEventListener("change", resize);
  const renderEntry = async (entry: Entry): Promise<void> => {
    if (entry.id === "bezdna-icon") {
      entry = {
        ...entry,
        examples: Object.keys(icons).map(
          (name) =>
            entry.examples.find((example) => example.properties?.name === name) ?? {
              name,
              properties: { name },
            },
        ),
      };
    }
    const path = `../${entry.source.replace(/^src\//, "")}`;
    if (!modules[path]) {
      content.textContent = `${devT("galleryMissingSource")}: ${entry.source}`;
      return;
    }
    await previewReady;
    const doc = preview.contentDocument;
    if (!doc) return;
    doc.body.replaceChildren();
    const script = doc.createElement("script");
    script.type = "module";
    script.src = `/${entry.source}`;
    await new Promise<void>((resolve, reject) => {
      script.onload = () => resolve();
      script.onerror = () => reject(new Error(`Unable to load ${entry.source}`));
      doc.head.append(script);
    });
    if (entry.id === "bezdna-button") {
      const iconScript = doc.createElement("script");
      iconScript.type = "module";
      iconScript.src = "/src/ui/primitives/icon.ts";
      await new Promise<void>((resolve, reject) => {
        iconScript.onload = () => resolve();
        iconScript.onerror = () => reject(new Error("Unable to load icon component"));
        doc.head.append(iconScript);
      });
    }
    const api = document.createElement("pre");
    api.textContent = JSON.stringify(entry, null, 2);
    content.querySelector("pre")?.remove();
    content.append(api);
    for (const example of entry.examples) {
      const section = doc.createElement("section");
      const label = doc.createElement("h3");
      label.textContent = example.name;
      const component = doc.createElement(entry.id);
      if (entry.id === "bezdna-queue-strip") {
        const items = [
          {
            id: "1",
            title: example.state === "long-title" ? devT("galleryLongTrack") : "Танцы",
            artist: "ssshhhiiittt!",
            active: false,
            image: "/favicon.png",
          },
          { id: "2", title: "Море", artist: "DAKOOKA", active: false, image: "/favicon.png" },
          {
            id: "3",
            title: "Чувства",
            artist: "TAKETAKE",
            active: example.state === "active",
            image: "/favicon.png",
            disabled: example.state === "unavailable",
          },
        ];
        (component as BezdnaQueueStrip).items = example.state === "empty" ? [] : items;
      }
      if (entry.id === "bezdna-seek-bar" && example.name === "Volume") {
        (component as BezdnaSeekBar).behavior = volumeSliderBehavior;
      }
      if (example.variant) component.setAttribute("variant", example.variant);
      if (example.state) component.setAttribute("data-state", example.state);
      for (const [key, value] of Object.entries(example.properties ?? {})) {
        Object.assign(component, { [key]: value });
        const control = doc.createElement("input");
        control.setAttribute("aria-label", key);
        control.type =
          typeof value === "boolean" ? "checkbox" : typeof value === "number" ? "number" : "text";
        if (typeof value === "boolean") control.checked = value;
        else control.value = String(value);
        control.addEventListener("input", () => {
          const updated =
            typeof value === "boolean"
              ? control.checked
              : typeof value === "number"
                ? control.valueAsNumber
                : control.value;
          Object.assign(component, { [key]: updated });
        });
        section.append(control);
      }
      section.prepend(label);
      const frame = doc.createElement("div");
      frame.className = "gallery-example";
      if (entry.id === "bezdna-divider") frame.classList.add("gallery-example--centered");
      if (entry.id === "bezdna-skeleton") frame.classList.add("gallery-example--skeleton");
      if (entry.id === "bezdna-queue-strip" && example.state === "narrow")
        frame.classList.add("gallery-example--queue-narrow");
      if (entry.id === "bezdna-titlebar") {
        const bar = component as BezdnaTitlebar;
        if (example.state !== "production") {
          const tools = createDevelopmentControls(doc);
          if (example.state && ["hover", "pressed", "focus"].includes(example.state))
            tools.gallery.setAttribute("data-preview", example.state);
          bar.developmentControls = tools.buttons;
        }
      }
      if (entry.id === "bezdna-button") {
        const button = component as BezdnaButton;
        button.size = "compact";
        const logo = doc.createElement("img");
        logo.src = "/favicon.png";
        logo.alt = "";
        logo.width = 16;
        logo.height = 16;
        button.label = "Bezdna";
        const icon = doc.createElement("bezdna-icon");
        Object.assign(icon, {
          name:
            example.variant === "close"
              ? "cross"
              : example.variant === "navigation"
                ? "next"
                : example.variant === "playback"
                  ? example.properties?.pressed
                    ? "pause"
                    : "play"
                  : "components",
          size: example.variant === "playback" || example.variant === "navigation" ? 24 : 16,
        });
        if (example.properties?.danger) {
          button.size = "compact";
          button.rounded = true;
          const text = doc.createElement("bezdna-text");
          text.textContent = t("clearQueueShort");
          Object.assign(icon, {
            name: example.properties?.pressed ? "thick_trash_filled" : "thick_trash",
            size: 16,
          });
          button.content = [text, icon];
        } else {
          button.content =
            example.variant === "icon-text" ? [logo, doc.createTextNode("Bezdna")] : [icon];
        }
        if (example.state) button.setAttribute("data-preview", example.state);
      }
      frame.append(component);
      section.append(frame);
      doc.body.append(section);
    }
    resize();
  };
  const show = (page: string): void => {
    content.replaceChildren();
    preview.contentDocument?.body.replaceChildren();
    if (page === "tokens") {
      const pre = document.createElement("pre");
      pre.textContent = tokenText;
      content.append(pre);
    } else if (page === "colors") {
      renderColorGallery(content);
    } else {
      if (page !== "components") return;
      const list = document.createElement("ul");
      for (const entry of registry.components) {
        const item = document.createElement("li");
        const button = document.createElement("button");
        button.textContent = `${entry.id} (${entry.status})`;
        button.addEventListener("click", () => {
          void renderEntry(entry);
        });
        item.append(button);
        list.append(item);
      }
      content.append(list);
    }
  };
  dialog
    .querySelectorAll<HTMLButtonElement>("[data-page]")
    .forEach((button) =>
      button.addEventListener("click", () => show(button.dataset.page ?? "components")),
    );
  dialog
    .querySelector<HTMLButtonElement>("[data-close]")!
    .addEventListener("click", () => dialog.close());
  resize();
  show("components");
  dialog.show();
}
