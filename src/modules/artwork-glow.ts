const SAMPLE_SIZE = 32;
const EDGE_DEPTH = 3;
const SEGMENTS_PER_EDGE = 1;
const GLOW_SIZE = 256;
// Match the canvas overhang in layout.css so each light starts at the artwork edge.
const ARTWORK_INSET = GLOW_SIZE / 6;

export function attachArtworkGlow(
  image: HTMLImageElement,
  glow: HTMLCanvasElement,
  onSample: (data: Uint8ClampedArray, size: number, pixels: ImageData) => void,
  isCurrent: () => boolean,
): void {
  const source = image.ownerDocument.createElement("canvas");
  const sourceSize = 128;
  source.width = sourceSize;
  source.height = sourceSize;
  const sourceContext = source.getContext("2d", { willReadFrequently: true });
  const sampler = image.ownerDocument.createElement("canvas");
  sampler.width = SAMPLE_SIZE;
  sampler.height = SAMPLE_SIZE;
  const sampleContext = sampler.getContext("2d", { willReadFrequently: true });
  glow.width = GLOW_SIZE;
  glow.height = GLOW_SIZE;
  const glowContext = glow.getContext("2d");
  if (!sampleContext || !sourceContext) return;

  image.addEventListener("load", () => {
    if (!glow.isConnected || !isCurrent()) return;
    glowContext?.clearRect(0, 0, GLOW_SIZE, GLOW_SIZE);
    const side = Math.min(image.naturalWidth, image.naturalHeight);
    if (!side) return;

    // Sample the same center crop as the visible square artwork.
    sourceContext.clearRect(0, 0, sourceSize, sourceSize);
    sourceContext.drawImage(
      image,
      (image.naturalWidth - side) / 2,
      (image.naturalHeight - side) / 2,
      side,
      side,
      0,
      0,
      sourceSize,
      sourceSize,
    );
    sampleContext.clearRect(0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    sampleContext.drawImage(source, 0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    const { data } = sampleContext.getImageData(0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    onSample(data, SAMPLE_SIZE, sourceContext.getImageData(0, 0, sourceSize, sourceSize));
    if (!glowContext) return;
    const light = new Float32Array(GLOW_SIZE * GLOW_SIZE * 4);
    const paintEdge = (
      left: number,
      top: number,
      right: number,
      bottom: number,
      x: number,
      y: number,
    ): void => {
      let red = 0;
      let green = 0;
      let blue = 0;
      for (let row = top; row < bottom; row += 1) {
        for (let column = left; column < right; column += 1) {
          const offset = (row * SAMPLE_SIZE + column) * 4;
          const alpha = (data[offset + 3] ?? 0) / 255;
          red += (data[offset] ?? 0) * alpha;
          green += (data[offset + 1] ?? 0) * alpha;
          blue += (data[offset + 2] ?? 0) * alpha;
        }
      }

      const samples = (right - left) * (bottom - top);
      const peak = Math.max(red, green, blue) / samples;
      if (peak <= 28) return;
      // Lift the hue of dim colors while letting the light fall to zero near black.
      const strength = 0.2 * Math.sqrt((peak - 28) / (255 - 28));
      const gain = Math.max(1, 150 / peak) / samples;
      const radius = ARTWORK_INSET * 2.4;
      for (
        let py = Math.max(0, Math.floor(y - radius));
        py < Math.min(GLOW_SIZE, y + radius);
        py += 1
      ) {
        for (
          let px = Math.max(0, Math.floor(x - radius));
          px < Math.min(GLOW_SIZE, x + radius);
          px += 1
        ) {
          const distance = Math.hypot(px - x, py - y) / radius;
          if (distance >= 1) continue;
          const weight = strength * (1 - distance) ** 2;
          const offset = (py * GLOW_SIZE + px) * 4;
          light[offset] = (light[offset] ?? 0) + red * gain * weight;
          light[offset + 1] = (light[offset + 1] ?? 0) + green * gain * weight;
          light[offset + 2] = (light[offset + 2] ?? 0) + blue * gain * weight;
          light[offset + 3] = (light[offset + 3] ?? 0) + weight;
        }
      }
    };

    const start = ARTWORK_INSET;
    const end = GLOW_SIZE - ARTWORK_INSET;
    const farEdge = SAMPLE_SIZE - EDGE_DEPTH;
    for (let segment = 0; segment < SEGMENTS_PER_EDGE; segment += 1) {
      const from = Math.round((segment * SAMPLE_SIZE) / SEGMENTS_PER_EDGE);
      const to = Math.round(((segment + 1) * SAMPLE_SIZE) / SEGMENTS_PER_EDGE);
      const center = start + ((from + to) / (2 * SAMPLE_SIZE)) * (end - start);
      paintEdge(from, 0, to, EDGE_DEPTH, center, start);
      paintEdge(farEdge, from, SAMPLE_SIZE, to, end, center);
      paintEdge(from, farEdge, to, SAMPLE_SIZE, center, end);
      paintEdge(0, from, EDGE_DEPTH, to, start, center);
    }
    const pixels = glowContext.createImageData(GLOW_SIZE, GLOW_SIZE);
    for (let i = 0; i < GLOW_SIZE * GLOW_SIZE; i += 1) {
      const offset = i * 4;
      const x = i % GLOW_SIZE;
      const y = Math.floor(i / GLOW_SIZE);
      const edgeDistance = Math.min(x, y, GLOW_SIZE - 1 - x, GLOW_SIZE - 1 - y);
      const fade = Math.min(1, edgeDistance / ARTWORK_INSET);
      const alpha = (light[offset + 3] ?? 0) * fade * fade * (3 - 2 * fade);
      if (!alpha) continue;
      const weight = light[offset + 3] ?? 1;
      pixels.data[offset] = (light[offset] ?? 0) / weight;
      pixels.data[offset + 1] = (light[offset + 1] ?? 0) / weight;
      pixels.data[offset + 2] = (light[offset + 2] ?? 0) / weight;
      const noise = (((i * 1103515245 + 12345) >>> 16) % 256) / 256 - 0.5;
      pixels.data[offset + 3] = Math.max(0, Math.min(255, alpha * 255 + noise));
    }
    glowContext.putImageData(pixels, 0, 0);
  });
}
