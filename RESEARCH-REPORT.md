# MusicStreamer — YouTube Resolver Research & SoundCloud Migration Report

**Date:** 2026-11-26
**Scope:** Research alternative YouTube resolvers, then migrate to SoundCloud as primary source.
**Constraint honored:** No changes to audio engine/UI architecture beyond the integration seam; yt-dlp + bgutil preserved; no mandatory Google account; no paid APIs; credentials redacted in all logs.

---

## 1. Executive Summary

- **YouTube is not viable** under the current network. The configured proxy IP (`45.142.29.106`) is flagged: 5 of 6 test videos return `LOGIN_REQUIRED` ("Sign in to confirm you're not a bot"). Cookies and PO Token do not help — the block is **IP-based at the InnerTube API layer**.
- **RustyPipe** (the most promising Rust resolver, with wreq browser-TLS fingerprinting) was built and benchmarked against the same proxy. It produced the **identical result** to yt-dlp: control video OK, 5/6 `ip-ban`. No improvement.
- **SoundCloud (anonymous `api-v2`)** resolves and plays **full-length audio through the same proxy, with no account, cookies, or PO token**. Verified 20/20 resolved tracks are full-length (stream duration == metadata, ratio 1.00).
- **SoundCloud is now the primary source**, implemented natively in Rust, reusing the existing audio engine. YouTube remains available as an optional secondary source.

---

## 2. Resolver Comparison

| Project | Language | Audio stack | InnerTube client | PO Token / JS | Auth required | Differs from yt-dlp? | Integrable? |
|---|---|---|---|---|---|---|---|
| **MusicStreamer (current)** | Rust+Tauri | rodio+Symphonia+libopus | yt-dlp `mweb` | bgutil + Deno EJS | no (cookies optional) | baseline | — |
| **getcapsule/desktop** | Rust+Tauri | rodio+Symphonia+CPAL | **RustyPipe** | rustypipe-botguard | no | yes (RustyPipe) | **yes (identical stack)** |
| **featherplay** | Rust+Slint | Symphonia+rodio | yt-dlp + QuickJS-NG | embedded | no | marginal | yes |
| **limusic** | Rust+Tauri | rodio | custom InnerTube crate | hidden webview | no | yes | partial |
| **sonolith** | Tauri | web audio | youtubei.js (JS) | JS | no | yes | no (JS) |
| **rustypipe** | Rust | (lib) | **wreq** (TLS fingerprint) + rquickjs | optional botguard | optional | yes | yes |
| **Metrolist** | Kotlin/Compose | ExoPlayer | NewPipe | — | no | n/a | no |

**Key finding:** getcapsule/desktop uses the *exact* MusicStreamer stack (RustyPipe + rodio + Symphonia + Tauri 2) and adds SoundCloud — the reference implementation for this migration.

---

## 3. Empirical Results

### 3.1 yt-dlp baseline (6 IDs, configured proxy)
| ID | Result |
|---|---|
| dQw4w9WgXcQ (control) | OK (format 18, URL locked to proxy IP) |
| RP72NomyxpE, kJQP7kiw5Fk, JGwWNGJdvx8, fJ9rUzIMcZQ, hT_nvWreIhg | **FAIL — "Sign in to confirm you're not a bot"** |

Testing `android`/`ios`/`tv` clients (which need **no** PO token) still failed → block is IP-based, not client/token based.

### 3.2 RustyPipe prototype (wreq 5.3 TLS fingerprinting, built from git)
| ID | Result |
|---|---|
| dQw4w9WgXcQ | OK (itag 251, opus) |
| other 5 | **`content unavailable (ip-ban)`** — identical to yt-dlp |

RustyPipe's `player_client_order()` = `[Ios, Tv]` (no PO token) — same InnerTube surface yt-dlp uses. wreq fingerprinting does not bypass an IP ban.

### 3.3 Network characterization
- Configured proxy `45.142.29.106` → **flagged** (reaches YouTube API, but bot-blocked).
- System/VPN exit `185.170.54.0` → **cannot complete TLS to YouTube at all**.
- No clean-IP escape hatch available without a new proxy (out of scope).

### 3.4 SoundCloud verification (same proxy, anonymous)
- **Batch (24 tracks, 6 genres):** 20 `FULL_OK`, 0 denied, 0 preview, 4 encrypted-only.
- **Full-length verification (duration match):** 20/20 `FULL_VERIFIED`, ratio 1.00, 0 mismatch.
- **End-to-end Rust decode** (`SoundCloudSource` + `HlsReader` + `SymphoniaSource`):

| Track ID | Bytes | Decode |
|---|---|---|
| 2420834343 | 2,169,634 | DECODE_OK |
| 1734704808 | 6,816,963 | DECODE_OK |
| 2422546110 | 2,452,562 | DECODE_OK |
| 2282688071 | 2,303,497 | DECODE_OK |
| 2385456615 | 3,466,609 | DECODE_OK |
| 393033165 (encrypted) | — | graceful `RESOLVE_ERROR` (no panic) |

---

## 4. Root Cause of the `encrypted/adaptive-only` Error

The failing track's transcoding metadata showed **only** `cbc-encrypted-hls` / `ctr-encrypted-hls` protocols (DRM). Correctly rejected.

The *unencrypted* tracks use **fMP4 HLS**: `#EXT-X-MAP:URI="init.mp4"` + `#EXTINF` + `.m4s` segments. The initial `HlsReader` skipped `#EXT-X-MAP`, so the fMP4 init segment was never prepended → Symphonia could not demux. **Fix:** parse `#EXT-X-MAP` and prepend the init segment; eagerly probe segment sizes so `byte_len()` is known (required for fMP4 seeking).

---

## 5. Implementation (native Rust, engine reused)

| File | Change |
|---|---|
| `src-tauri/src/sources/soundcloud.rs` | **New.** Anonymous `client_id` discovery (cached, 30-min TTL, auto-refresh on 401/403), `search`, `resolve`. Prefers progressive MP3/AAC, falls back to unencrypted HLS. Filters `SNIP` previews, `BLOCKED`, private, and encrypted/adaptive-only. Validates CDN hosts (`.sndcdn.com`, `playback.media-streaming.soundcloud.cloud`). |
| `src-tauri/src/audio/hls_reader.rs` | **New.** `Read + Seek + MediaSource` over an unencrypted VOD playlist. Parses `#EXT-X-MAP` (fMP4 init), `#EXT-X-KEY:METHOD=NONE` only, rejects master/byte-range. Eager size probe → seekable. |
| `src-tauri/src/audio/mod.rs` | Engine picks `HlsReader` vs `HttpRangeReader` by URL shape. **No rewrite** — same `SymphoniaSource` pipeline. |
| `src-tauri/src/audio/symphonia_source.rs` | `try_new` now accepts `Box<dyn MediaSource>` (was `HttpRangeReader`). |
| `src-tauri/src/sources/mod.rs` | Added `SourceKind` enum + `soundcloud` module. `MusicSource` trait unchanged. |
| `src-tauri/src/config.rs` | `[sources] primary = "soundcloud" \| "youtube"` (default soundcloud). |
| `src-tauri/src/lib.rs` | Builds `Box<dyn MusicSource>` from config. YouTube + pot preserved as secondary. |
| `src/main.ts` | `.catch` on `playTrack` → no unhandled IPC rejection; surfaces error on transport. |
| `src-tauri/Cargo.toml` | Added `scraper`, `url`, `urlencoding`; reqwest `json`/`gzip`/`brotli`. |
| `config.example.toml` | Documented `primary`. |

**Dependencies added:** `scraper`, `url`, `urlencoding` (pure Rust, no sidecar). **No Python/Deno/Node required for the resolver.**

---

## 6. Requirements Coverage

- ✅ HLS streaming with segment buffering (`HlsReader`, look-ahead via lazy fetch + eager size probe).
- ✅ MP3 + AAC (fMP4) via existing Symphonia engine.
- ✅ Track duration + seeking (`byte_len()` known; `Seek` maps offset→segment).
- ✅ Filters unavailable tracks, previews (`SNIP`), encrypted (`cbc/ctr`), blocked.
- ✅ Automatic stream URL refresh (resolve per play; client_id auto-refresh).
- ✅ No mandatory account (anonymous `client_id`).
- ✅ YouTube preserved as optional secondary (`primary = "youtube"`).
- ✅ Reuses existing UI + audio architecture.
- ✅ Official-style API access (`api-v2` public web surface, same as getcapsule).
- ✅ No unnecessary sidecars; unrelated modules untouched.

---

## 7. Recommendation

**Adopt SoundCloud as the primary source** (done). It is the only source that reliably delivers full-length audio under the current network without accounts, cookies, PO tokens, or paid proxies. The door is open for additional `MusicSource` implementations (the trait is the only contract).

**YouTube** should remain a secondary option for users on a clean IP; it cannot be fixed from the app side under an IP ban.

**Future:** combine Last.fm/ListenBrainz recommendations with SoundCloud playback (the catalog is strong for niche electronic music).