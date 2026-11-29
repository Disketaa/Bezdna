#!/usr/bin/env python3
"""SoundCloud and YouTube benchmark. Results are appended as JSONL."""
import argparse
import datetime as dt
import importlib.metadata
import json
import math
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

TRACKS = [("Eminem", title) for title in (
    "Lose Yourself", "Without Me", "The Real Slim Shady", "Stan", "Not Afraid",
    "Love The Way You Lie", "Mockingbird", "Rap God", "Godzilla", "Venom")]
TRACKS += [("Scott Holmes", "Reach For Success"), ("Rick Astley", "Never Gonna Give You Up")]
YT_CONTROL = "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
SC_CONTROL = "https://soundcloud.com/scottholmesmusic/reach-for-success-free-creative-commons-license-at-scottholmesmusiccom"
SC_CONTROL_DURATION = 116.5  # iTunes exact trackId 1864356205
VARIANTS = ("A", "D1", "D2", "D3", "D4")
VERSION_WORDS = re.compile(r"\b(remix|cover|karaoke|instrumental|sped|slowed|nightcore|live|8d|bass boosted|radio edit|clean|acoustic)\b", re.I)


def normalized(text):
    return re.sub(r"[^a-z0-9]+", " ", (text or "").lower()).strip()


def matches(artist, title, data):
    """Conservative text match, not acoustic fingerprinting."""
    text = normalized(" ".join(str(data.get(k) or "") for k in ("title", "track", "artist", "uploader", "channel")))
    return (re.search(r"\b" + re.escape(normalized(artist)) + r"\b", text) is not None
            and re.search(r"\b" + re.escape(normalized(title)) + r"\b", text) is not None)


def classify(duration, reference, matched, version, decode_ok, bitrate):
    if not decode_ok or not math.isfinite(duration) or duration <= 0 or not bitrate or bitrate < 16000:
        return "error"
    if duration <= 40:
        return "preview"
    if not matched or not reference or not math.isfinite(reference) or reference <= 0:
        return "error"
    difference = abs(duration - reference)
    if difference > 15:
        return "truncated"
    if version or difference > 3:
        return "other_version"
    return "full"


def clean_env(proxy=None):
    env = os.environ.copy()
    for key in list(env):
        if key.lower() in {"http_proxy", "https_proxy", "all_proxy", "no_proxy", "proxy_yt", "yt_cookies"}:
            del env[key]
    if proxy:
        env.update(http_proxy=proxy, https_proxy=proxy, all_proxy=proxy, no_proxy="localhost,127.0.0.1,::1")
    return env


def run_process(args, timeout, env, capture_diagnostics=False):
    kwargs = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE if capture_diagnostics else subprocess.DEVNULL, "env": env}
    if os.name == "nt":
        kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
    else:
        kwargs["start_new_session"] = True
    process = subprocess.Popen(args, **kwargs)
    try:
        output, diagnostic = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        if os.name == "nt":
            try:
                subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, timeout=15, check=False)
            except (OSError, subprocess.TimeoutExpired):
                process.kill()
        else:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        process.communicate()
        raise TimeoutError("process_timeout") from None
    return process.returncode, output, diagnostic


def reference(artist, title, timeout):
    if (artist, title) == TRACKS[-2]:
        return {"duration_seconds": SC_CONTROL_DURATION, "track_id": 1864356205, "match": "itunes_exact"}
    params = urllib.parse.urlencode({"term": artist + " " + title, "entity": "song", "limit": 25})
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    request = urllib.request.Request("https://itunes.apple.com/search?" + params, headers={"User-Agent": "audio-benchmark/1.0"})
    with opener.open(request, timeout=timeout) as response:
        items = json.load(response).get("results", [])
    for item in items:
        if normalized(item.get("artistName")) == normalized(artist) and normalized(item.get("trackName")) == normalized(title):
            duration = item.get("trackTimeMillis")
            if isinstance(duration, (int, float)) and duration > 0:
                return {"duration_seconds": duration / 1000, "track_id": item.get("trackId"), "match": "exact"}
    for item in items:
        if normalized(item.get("artistName")) == normalized(artist):
            duration = item.get("trackTimeMillis")
            if isinstance(duration, (int, float)) and duration > 0:
                return {"duration_seconds": duration / 1000, "track_id": item.get("trackId"), "match": "artist_only"}
    return None


def bgutil_available(timeout):
    try:
        importlib.metadata.version("bgutil-ytdlp-pot-provider")
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open("http://127.0.0.1:4416/ping", timeout=min(timeout, 5)) as response:
            data = json.load(response)
        return isinstance(data, dict) and bool(data.get("version"))
    except Exception:
        return False


def sanitize(text, limit=200):
    text = re.sub(r"(?i)\b(?:https?|socks5h?|socks4a?)://\S+", "<url>", text or "")
    text = re.sub(r"(?i)(token|key|sig|signature|password|passwd)=[^\s&]+", r"\1=<redacted>", text)
    text = re.sub(r"\s+", " ", text).strip()
    return text[:limit]


def classify_download_error(code, diagnostic):
    text = (diagnostic or b"").decode("utf-8", errors="replace").lower()
    if "drm protected" in text:
        return "drm_protected"
    if "http error 404" in text or "not found" in text:
        return "track_not_found"
    if "unable to download webpage" in text or "eof occurred" in text or "timed out" in text \
            or "proxyerror" in text or "getaddrinfo" in text or "connection" in text:
        return "network_error"
    if "no results" in text or "does not exist" in text:
        return "no_results"
    if "sign in" in text or "login" in text or "cookies" in text:
        return "auth_required"
    if "private" in text or "premium" in text or "subscriber" in text:
        return "subscription_required"
    return "download_failed"


def first_error_line(diagnostic):
    for line in (diagnostic or b"").decode("utf-8", errors="replace").splitlines():
        if "ERROR:" in line:
            return sanitize(line.split("ERROR:", 1)[1])
    return None


def read_app_proxy(path):
    """Read sources.proxy from the app config without printing or storing it."""
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError:
        return ""
    match = re.search(r'(?im)^\s*proxy\s*=\s*"(.+?)"', text)
    return match.group(1).strip() if match else ""


def measure(artist, title, variant, proxy, cookies, timeout, tools, ref, bgutil, sc_proxy=""):
    result = {"variant": variant, "track": artist + " - " + title, "status": "error", "latency_ms": None, "error": None}
    if (artist, title) in (TRACKS[-2], TRACKS[-1]):
        result["is_control"] = True
        result["control_id"] = "soundcloud_cc" if (artist, title) == TRACKS[-2] else "youtube_dQw4w9WgXcQ"
    if variant == "A":
        result["proxy_mode"] = "app_config" if sc_proxy else "direct"
    if variant == "D4" and (not cookies or not Path(cookies).is_file()):
        result["error"] = "cookies_missing"
        return result
    if variant in ("D3", "D4") and not bgutil:
        result["error"] = "bgutil_plugin_or_http_server_unavailable"
        return result
    if not ref:
        result["error"] = "itunes_reference_not_found"
        return result
    start = time.monotonic()
    try:
        with tempfile.TemporaryDirectory(prefix="audio-bench-") as tmp:
            search = ("scsearch1:" if variant == "A" else "ytsearch1:") + artist + " " + title
            if (artist, title) == TRACKS[-2] and variant == "A":
                search = SC_CONTROL
            if (artist, title) == TRACKS[-1] and variant != "A":
                search = YT_CONTROL
            template = '{"id":%(id)j,"title":%(title)j,"track":%(track)j,"artist":%(artist)j,"uploader":%(uploader)j,"channel":%(channel)j,"availability":%(availability)j}'
            cmd = [sys.executable, "-m", "yt_dlp", "--ignore-config", "--no-playlist", "--no-cache-dir",
                   "--no-progress", "--no-warnings", "--socket-timeout", "15", "--retries", "0",
                   "--fragment-retries", "0", "--output-na-placeholder", "null",
                   "--print", "after_move:" + template, "-f", "bestaudio/best",
                    "-o", str(Path(tmp) / "audio.%(ext)s"), "--proxy", (sc_proxy if variant == "A" else proxy)]
            if variant in ("A", "D1", "D2"):
                cmd += ["--no-plugin-dirs"]
            if variant == "D2":
                cmd += ["--extractor-args", "youtube:player_client=android_vr"]
            elif variant in ("D3", "D4"):
                cmd += ["--extractor-args", "youtube:player_client=mweb", "--verbose"]
            if variant == "D4":
                cmd += ["--cookies", cookies]
            cmd += ["--", search]
            code, output, diagnostic = run_process(cmd, timeout, clean_env((sc_proxy if variant == "A" else proxy) or None), True)
            if code:
                error_class = classify_download_error(code, diagnostic)
                result.update(error=error_class, error_class=error_class,
                              error_detail=first_error_line(diagnostic), exit_code=code)
                return result
            if variant in ("D3", "D4") and not re.search(rb"\[pot:bgutil:http\].*Generating a .* PO Token", diagnostic or b""):
                result["error"] = "bgutil_token_generation_not_confirmed"
                return result
            try:
                metadata = json.loads(output)
            except (ValueError, UnicodeDecodeError):
                result["error"] = "invalid_metadata"
                return result
            matched = matches(artist, title, metadata)
            version = bool(VERSION_WORDS.search(" ".join(str(metadata.get(k) or "") for k in ("title", "track"))))
            availability = metadata.get("availability")
            if availability not in ("public", "unlisted", "private", "premium_only", "subscriber_only", "needs_auth"):
                availability = None
            result.update(matched=matched, reference_seconds=ref["duration_seconds"], reference_track_id=ref["track_id"], reference_match=ref.get("match"), availability=availability)
            if re.fullmatch(r"[A-Za-z0-9_-]{1,100}", str(metadata.get("id") or "")):
                result["media_id"] = metadata["id"]
            files = [p for p in Path(tmp).iterdir() if p.is_file() and not p.name.endswith((".part", ".ytdl"))]
            if len(files) != 1 or files[0].stat().st_size == 0:
                result["error"] = "missing_or_ambiguous_file"
                return result
            path = files[0]
            size = path.stat().st_size
            code, probe, _ = run_process([tools["ffprobe"], "-v", "error", "-show_streams", "-show_format", "-of", "json", str(path)], timeout, clean_env())
            if code:
                result["error"] = "ffprobe_failed"
                return result
            try:
                info = json.loads(probe)
                audio = next(s for s in info.get("streams", []) if s.get("codec_type") == "audio")
                duration = float(audio.get("duration") or info.get("format", {}).get("duration"))
                if not math.isfinite(duration) or duration <= 0:
                    raise ValueError()
                bitrate = int(audio.get("bit_rate") or info.get("format", {}).get("bit_rate") or size * 8 / duration)
            except (ValueError, TypeError, StopIteration, KeyError, OverflowError):
                result["error"] = "invalid_ffprobe_output"
                return result
            result.update(bytes=size, duration_seconds=duration, bitrate=bitrate, codec=audio.get("codec_name"), duration_ratio=duration / ref["duration_seconds"])
            code, _, _ = run_process([tools["ffmpeg"], "-nostdin", "-v", "error", "-xerror", "-i", str(path), "-map", "0:a:0", "-f", "null", "-"], timeout, clean_env())
            result["status"] = classify(duration, ref["duration_seconds"], matched, version, code == 0, bitrate)
            if result["status"] == "error":
                result["error"] = "decode_failed" if code else "identity_or_audio_validation_failed"
            return result
    except TimeoutError:
        result.update(status="timeout", error="process_timeout")
        return result
    except (OSError, ValueError):
        result["error"] = "processing_failed"
        return result
    finally:
        result["latency_ms"] = round((time.monotonic() - start) * 1000, 1)


def main():
    parser = argparse.ArgumentParser(description="Benchmark 10 Eminem tracks and two controls, three passes.")
    parser.add_argument("--output", default="bench/results.jsonl")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--variants", nargs="+", choices=VARIANTS, default=list(VARIANTS))
    parser.add_argument("--sc-proxy", default="", help="Proxy for variant A; never logged")
    parser.add_argument("--sc-proxy-from-config", type=Path, help="Read variant A proxy from app config.toml")
    parser.add_argument("--control-only", choices=("soundcloud", "youtube"), help="Run one control only")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    proxy = os.environ.get("PROXY_YT", "")
    try:
        parts = urllib.parse.urlsplit(proxy)
        valid_proxy = parts.scheme.lower() in {"http", "https", "socks5", "socks5h", "socks4", "socks4a"} and parts.hostname
    except ValueError:
        valid_proxy = False
    selected_variants = ["A"] if args.control_only == "soundcloud" else (["D1"] if args.control_only == "youtube" else args.variants)
    if any(variant != "A" for variant in selected_variants) and not valid_proxy:
        parser.error("PROXY_YT must be an explicit HTTP(S) or SOCKS proxy URL")
    tools = {name: shutil.which(name) for name in ("ffprobe", "ffmpeg")}
    if not all(tools.values()):
        parser.error("ffprobe and ffmpeg must be available on PATH")
    try:
        importlib.metadata.version("yt-dlp")
    except importlib.metadata.PackageNotFoundError:
        parser.error("install yt-dlp in this Python environment")
    cookies = os.environ.get("YT_COOKIES")
    sc_proxy = args.sc_proxy or (read_app_proxy(args.sc_proxy_from_config) if args.sc_proxy_from_config else "")
    run_id = uuid.uuid4().hex
    with open(args.output, "a", encoding="utf-8", buffering=1) as out:
        passes = 1 if args.control_only else 3
        selected_tracks = [TRACKS[-2]] if args.control_only == "soundcloud" else ([TRACKS[-1]] if args.control_only == "youtube" else TRACKS)
        for iteration in range(1, passes + 1):
            for artist, title in selected_tracks:
                try:
                    ref = reference(artist, title, args.timeout)
                except Exception:
                    ref = None
                bgutil = bgutil_available(args.timeout)
                for variant in selected_variants:
                    result = measure(artist, title, variant, proxy, cookies, args.timeout, tools, ref, bgutil, sc_proxy)
                    result.update(run_id=run_id, run=iteration, timestamp=dt.datetime.now(dt.timezone.utc).isoformat())
                    out.write(json.dumps(result, ensure_ascii=False, allow_nan=False) + "\n")
                    out.flush()
                    print(f"pass={iteration} variant={variant} status={result['status']}", flush=True)
                    time.sleep(1)
            if iteration < passes:
                time.sleep(random.uniform(30, 60))
    return 0


if __name__ == "__main__":
    sys.exit(main())
