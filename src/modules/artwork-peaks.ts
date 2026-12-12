export function updateArtworkPeaks(
  image: HTMLImageElement,
  layers: HTMLCanvasElement[],
  blurMask: HTMLElement,
): void {
  const size = 128;
  const source = image.ownerDocument.createElement("canvas");
  source.width = size;
  source.height = size;
  const context = source.getContext("2d", { willReadFrequently: true });
  if (!context) return;
  const side = Math.min(image.naturalWidth, image.naturalHeight);
  if (!side) return;
  context.drawImage(
    image,
    (image.naturalWidth - side) / 2,
    (image.naturalHeight - side) / 2,
    side,
    side,
    0,
    0,
    size,
    size,
  );
  const pixels = context.getImageData(0, 0, size, size);
  const histogram = new Uint32Array(256);
  const luminance = new Uint8Array(size * size);
  for (let i = 0; i < luminance.length; i += 1) {
    const offset = i * 4;
    const value = Math.round(
      (pixels.data[offset] ?? 0) * 0.2126 +
        (pixels.data[offset + 1] ?? 0) * 0.7152 +
        (pixels.data[offset + 2] ?? 0) * 0.0722,
    );
    luminance[i] = value;
    histogram[value] = (histogram[value] ?? 0) + 1;
  }
  let total = 0;
  let midpoint = 128;
  for (let i = 0; i < histogram.length; i += 1) {
    total += histogram[i] ?? 0;
    if (total >= luminance.length / 2) {
      midpoint = i;
      break;
    }
  }
  for (const [index, layer] of layers.entries()) {
    layer.width = size;
    layer.height = size;
    const output = layer.getContext("2d");
    if (!output) continue;
    const result = output.createImageData(size, size);
    for (let i = 0; i < luminance.length; i += 1) {
      const offset = i * 4;
      const blend = Math.max(0, Math.min(1, ((luminance[i] ?? 0) - midpoint + 28) / 56));
      const mask = index === 0 ? 1 - blend : blend;
      for (let channel = 0; channel < 3; channel += 1) {
        const value = pixels.data[offset + channel] ?? 0;
        result.data[offset + channel] = Math.min(255, value * 1.15 + 45);
      }
      result.data[offset + 3] = Math.round(mask * (pixels.data[offset + 3] ?? 0));
    }
    output.putImageData(result, 0, 0);
    if (index === 0) blurMask.style.maskImage = `url("${layer.toDataURL()}")`;
  }
}
