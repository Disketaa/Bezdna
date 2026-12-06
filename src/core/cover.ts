import { getCoverAccentHex } from "./averagecolor";
import { player, type Track } from "./ipc";

const MAX_BYTES_CACHE = 48;
const MAX_URL_CACHE = 64;

const coverBytesCache = new Map<string, ArrayBuffer>();
const pendingBytesCache = new Map<string, Promise<ArrayBuffer>>();
const coverUrlCache = new Map<string, string>();
const pendingUrlCache = new Map<string, Promise<string | null>>();
const avatarUrlCache = new Map<string, string>();
const pendingAvatarUrlCache = new Map<string, Promise<string | null>>();
const accentHexCache = new Map<string, string>();
const pendingAccentCache = new Map<string, Promise<string | null>>();

function sniffImageMime(head: Uint8Array): string {
  if (head[0] === 0xff && head[1] === 0xd8) return "image/jpeg";
  if (head[0] === 0x89 && head[1] === 0x50 && head[2] === 0x4e && head[3] === 0x47) {
    return "image/png";
  }
  if (head[0] === 0x52 && head[1] === 0x49 && head[2] === 0x46 && head[3] === 0x46) {
    return "image/webp";
  }
  if (head[0] === 0x47 && head[1] === 0x49 && head[2] === 0x46) return "image/gif";
  return "";
}

export function coverUrlForTrack(
  track: Track,
  quality: "thumbnail" | "large" = "thumbnail",
): string {
  const coverUrl = track.thumbnail_url ?? "";
  if (!coverUrl) return "";
  if (quality === "large") {
    try {
      const url = new URL(coverUrl);
      if (
        (url.hostname === "music-avatars.music.yandex.net" ||
          url.hostname === "avatars.yandex.net") &&
        url.pathname.endsWith("/200x200")
      ) {
        url.pathname = url.pathname.replace(/\/200x200$/, "/1000x1000");
        return url.toString();
      }
    } catch {
      return coverUrl;
    }
  }
  return coverUrl.includes("-large.") ? coverUrl.replace("-large.", "-t500x500.") : coverUrl;
}

export function avatarUrlForTrack(track: Track): string {
  const avatarUrl = track.avatar_url ?? "";
  if (!avatarUrl) return "";
  return avatarUrl.includes("-large.") ? avatarUrl.replace("-large.", "-t50x50.") : avatarUrl;
}

export function createObjectUrlFromBytes(bytes: ArrayBuffer): string {
  const type = sniffImageMime(new Uint8Array(bytes));
  return URL.createObjectURL(type ? new Blob([bytes], { type }) : new Blob([bytes]));
}

export async function fetchImageObjectUrl(
  primaryUrl: string,
  fallbackUrl?: string,
): Promise<string> {
  const bytes = await player.fetchImage(primaryUrl).catch((err) => {
    if (fallbackUrl && fallbackUrl !== primaryUrl) {
      return player.fetchImage(fallbackUrl);
    }
    throw err;
  });
  return createObjectUrlFromBytes(bytes);
}

export async function fetchCoverBytes(
  track: Track,
  quality: "thumbnail" | "large" = "thumbnail",
): Promise<ArrayBuffer> {
  const primary = coverUrlForTrack(track, quality);
  const cacheKey = `${track.id}:${quality}:${primary}`;
  const cached = coverBytesCache.get(cacheKey);
  if (cached) return cached;

  const inflight = pendingBytesCache.get(cacheKey);
  if (inflight) return inflight;

  const fallback = track.thumbnail_url ?? "";
  if (!primary) throw new Error("no cover");

  const promise = player
    .fetchImage(primary)
    .catch((err) => {
      if (fallback && fallback !== primary) {
        return player.fetchImage(fallback);
      }
      throw err;
    })
    .then((bytes) => {
      if (coverBytesCache.size >= MAX_BYTES_CACHE) {
        const oldest = coverBytesCache.keys().next().value;
        if (oldest) coverBytesCache.delete(oldest);
      }
      coverBytesCache.set(cacheKey, bytes);
      return bytes;
    })
    .finally(() => {
      pendingBytesCache.delete(cacheKey);
    });

  pendingBytesCache.set(cacheKey, promise);
  return promise;
}

/**
 * Returns a cached object URL for a track's album cover, suitable for card backgrounds.
 */
export async function getCachedCoverUrl(track: Track): Promise<string | null> {
  if (!track.thumbnail_url) return null;

  const cached = coverUrlCache.get(track.id);
  if (cached) return cached;

  const inflight = pendingUrlCache.get(track.id);
  if (inflight) return inflight;

  const promise = fetchCoverBytes(track)
    .then((bytes) => setCachedObjectUrl(coverUrlCache, track.id, createObjectUrlFromBytes(bytes)))
    .catch(() => null)
    .finally(() => {
      pendingUrlCache.delete(track.id);
    });

  pendingUrlCache.set(track.id, promise);
  return promise;
}

/**
 * Returns a cached object URL for a track's author avatar.
 */
export async function getCachedAvatarUrl(track: Track): Promise<string | null> {
  const primary = avatarUrlForTrack(track);
  const key = primary || (track.artist_id ? `yandex:${track.artist_id}` : "");
  if (!key) return null;

  const cached = avatarUrlCache.get(key);
  if (cached) return cached;

  const inflight = pendingAvatarUrlCache.get(key);
  if (inflight) return inflight;

  const image = primary
    ? fetchImageObjectUrl(primary, track.avatar_url)
    : player
        .searchArtistAvatar(track.artist_id!)
        .then((url) => (url ? fetchImageObjectUrl(url) : null));
  const promise = image
    .then((objectUrl) => (objectUrl ? setCachedObjectUrl(avatarUrlCache, key, objectUrl) : null))
    .catch(() => null)
    .finally(() => {
      pendingAvatarUrlCache.delete(key);
    });

  pendingAvatarUrlCache.set(key, promise);
  return promise;
}

function setBoundedCache<V>(cache: Map<string, V>, key: string, value: V, maxSize: number): V {
  if (cache.size >= maxSize) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey !== undefined) {
      cache.delete(oldestKey);
    }
  }
  cache.set(key, value);
  return value;
}

export function rememberTrackAccentHex(trackId: string, accentHex: string): void {
  setBoundedCache(accentHexCache, trackId, accentHex, MAX_URL_CACHE);
}

/**
 * Returns a cached accent hex color derived from a track's album cover.
 */
export async function getCachedAccentHex(track: Track): Promise<string | null> {
  if (!track.thumbnail_url) return null;

  const cached = accentHexCache.get(track.id);
  if (cached) return cached;

  const inflight = pendingAccentCache.get(track.id);
  if (inflight) return inflight;

  const promise = getCachedCoverUrl(track)
    .then((url) => (url ? getCoverAccentHex(url) : null))
    .then((hex) => (hex ? setBoundedCache(accentHexCache, track.id, hex, MAX_URL_CACHE) : null))
    .catch(() => null)
    .finally(() => {
      pendingAccentCache.delete(track.id);
    });

  pendingAccentCache.set(track.id, promise);
  return promise;
}

function setCachedObjectUrl(cache: Map<string, string>, key: string, objectUrl: string): string {
  if (cache.size >= MAX_URL_CACHE) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey) {
      const oldestUrl = cache.get(oldestKey);
      cache.delete(oldestKey);
      if (oldestUrl?.startsWith("blob:")) {
        URL.revokeObjectURL(oldestUrl);
      }
    }
  }
  cache.set(key, objectUrl);
  return objectUrl;
}
