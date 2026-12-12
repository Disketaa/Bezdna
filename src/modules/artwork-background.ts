const corners = ["left top", "right top", "left bottom", "right bottom"];

function dominantColors(data: Uint8ClampedArray, size: number) {
  const half = size / 2;
  return corners.map((_, corner) => {
    const left = (corner % 2) * half;
    const top = Math.floor(corner / 2) * half;
    const buckets = new Map<number, { weight: number; r: number; g: number; b: number }>();
    let dominant: { weight: number; r: number; g: number; b: number } | undefined;
    for (let y = top; y < top + half; y += 1) {
      for (let x = left; x < left + half; x += 1) {
        const offset = (y * size + x) * 4;
        const r = data[offset] ?? 0;
        const g = data[offset + 1] ?? 0;
        const b = data[offset + 2] ?? 0;
        const weight = data[offset + 3] ?? 0;
        if (!weight) continue;
        const key = ((r >> 5) << 6) | ((g >> 5) << 3) | (b >> 5);
        const bucket = buckets.get(key) ?? { weight: 0, r: 0, g: 0, b: 0 };
        bucket.weight += weight;
        bucket.r += r * weight;
        bucket.g += g * weight;
        bucket.b += b * weight;
        buckets.set(key, bucket);
        if (!dominant || bucket.weight > dominant.weight) dominant = bucket;
      }
    }

    if (!dominant) return { color: "transparent", chroma: 0 };
    const { r, g, b, weight } = dominant;
    const peak = Math.max(r, g, b);
    if (peak / weight <= 28) return { color: "transparent", chroma: 0 };
    return {
      color: `rgb(${Math.round(r / weight)} ${Math.round(g / weight)} ${Math.round(b / weight)})`,
      chroma: (peak - Math.min(r, g, b)) / weight,
    };
  });
}

export function mountArtworkBackground(main: HTMLElement) {
  const layer = main.ownerDocument.createElement("div");
  layer.className = "artwork-background";
  layer.setAttribute("aria-hidden", "true");
  let current = main.ownerDocument.createElement("div");
  let incoming = main.ownerDocument.createElement("div");
  incoming.hidden = true;
  layer.append(current, incoming);
  main.prepend(layer);

  let animation: Animation | undefined;
  let target = "none";
  let displayed = "none";
  let disposed = false;
  let intensity = -1;
  let lastBass = -1;

  const update = (): void => {
    if (animation || displayed === target) return;
    const next = target;
    if (next !== "none") layer.setAttribute("data-colored", "");
    incoming.style.backgroundImage = next;
    layer.append(incoming);
    incoming.hidden = false;
    incoming.setAttribute("data-entering", "");
    animation = incoming.getAnimations()[0];
    const finish = (): void => {
      if (disposed) return;
      current.hidden = true;
      incoming.removeAttribute("data-entering");
      [current, incoming] = [incoming, current];
      displayed = next;
      if (displayed === "none" && target === "none") {
        layer.removeAttribute("data-colored");
      }
      animation = undefined;
      update();
    };
    if (animation) void animation.finished.then(finish, finish);
    else finish();
  };

  return {
    setPlaying(playing: boolean): void {
      layer.toggleAttribute("data-playing", playing);
    },
    setIntensity(value: number, bass: number): void {
      if (intensity !== value) {
        intensity = value;
        layer.style.opacity = String(0.68 + 0.32 * value);
      }
      if (lastBass !== bass) {
        lastBass = bass;
        layer.style.setProperty("--artwork-bass", String(bass));
      }
    },
    setArtwork(data?: Uint8ClampedArray, size = 0): void {
      const colors = data ? dominantColors(data, size) : [];
      const tint = colors.reduce((best, sample) => (sample.chroma > best.chroma ? sample : best), {
        color: "",
        chroma: 0,
      });
      if (colors.some(({ color }) => color !== "transparent")) {
        const gradients = colors.map(({ color, chroma }, index) => {
          if (color === "transparent") return "none";
          // Keep pale details from washing out the hue of the artwork.
          const tintShare = tint.chroma >= 24 ? Math.max(0, 68 - chroma) : 0;
          const hue = tintShare
            ? `color-mix(in oklab, ${tint.color} ${tintShare}%, ${color})`
            : color;
          const shaded = `color-mix(in oklab, ${hue}, var(--color-text-inverse) var(--alpha-16))`;
          const light = `color-mix(in srgb, ${shaded} calc(var(--alpha-16) + var(--alpha-24)), transparent)`;
          return `radial-gradient(ellipse at ${corners[index]}, ${light}, transparent 78%)`;
        });
        if (tint.color) {
          const centerLight = `color-mix(in srgb, ${tint.color} calc(2 * var(--alpha-24)), transparent)`;
          gradients.push(`radial-gradient(ellipse at 50% 43%, ${centerLight}, transparent 68%)`);
        }
        target = gradients.join(", ");
      } else {
        target = "none";
      }
      update();
    },
    dispose(): void {
      disposed = true;
      animation?.cancel();
      layer.remove();
    },
  };
}
