export function formatDisplayVersion(raw: string): string {
  const parts = raw.trim().split(".");
  if (parts.length === 3 && parts[2] === "0") {
    return `${parts[0]}.${parts[1]}`;
  }
  return raw;
}

export const APP_VERSION = formatDisplayVersion(__APP_VERSION__);
