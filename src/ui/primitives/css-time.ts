export function cssTimeToMilliseconds(value: string): number {
  const time = value.trim();
  return parseFloat(time) * (time.endsWith("ms") ? 1 : 1000);
}
