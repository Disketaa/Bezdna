#!/usr/bin/env python3
"""Sequential Yandex Music benchmark. Run with --help for options."""

import argparse
import datetime as dt
import json
import logging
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
import unicodedata
import urllib.parse
import urllib.request
import uuid
from pathlib import Path


TRACKS = (
    "Lose Yourself", "Stan", "Without Me", "The Real Slim Shady",
    "Mockingbird", "Not Afraid", "Love the Way You Lie", "Rap God",
    "Godzilla", "Venom",
)


def normalized(text):
    text = unicodedata.normalize("NFKC", text or "").casefold()
    return " ".join(re.findall(r"[^\W_]+", text))


def token_from_environment():
    token = os.environ.get("YM_TOKEN")
    if not token and os.name == "nt":
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
                token, _ = winreg.QueryValueEx(key, "YM_TOKEN")
        except OSError:
            pass
    return token if isinstance(token, str) and token.strip() else None


def reference(title, timeout):
    query = urllib.parse.urlencode({"term": "Eminem " + title, "entity": "song", "limit": 50})
    request = urllib.request.Request("https://itunes.apple.com/search?" + query,
                                     headers={"User-Agent": "music-benchmark/1.0"})
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=timeout) as response:
        data = json.load(response)
    items = data.get("results", [])
    for item in items:
        if normalized(item.get("artistName")) == "eminem" and normalized(item.get("trackName")) == normalized(title):
            duration = item.get("trackTimeMillis")
            if isinstance(duration, (int, float)) and math.isfinite(duration) and duration > 0:
                return duration / 1000, "exact"
    for item in items:
        if normalized(item.get("artistName")) == "eminem":
            duration = item.get("trackTimeMillis")
            if isinstance(duration, (int, float)) and math.isfinite(duration) and duration > 0:
                return duration / 1000, "artist_only"
    return None, None


def run_tool(command, timeout):
    return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, timeout=timeout, check=False)


def measure(title, path, timeout):
    from yandex_music import Client
    from yandex_music.utils.request import Request

    result = {"status": "error", "error": None}
    start = time.monotonic()
    reference_duration, reference_quality = reference(title, timeout)
    result["reference_ms"] = round((time.monotonic() - start) * 1000)
    result["reference_match"] = reference_quality
    if reference_duration is None:
        result["error"] = "reference_not_found"
        return result
    result["reference_duration_seconds"] = reference_duration

    client = Client(token=os.environ["YM_TOKEN"], request=Request(timeout=timeout)).init()
    start = time.monotonic()
    search = client.search("Eminem " + title, type_="track")
    result["search_ms"] = round((time.monotonic() - start) * 1000)
    candidates = search.tracks.results if search and search.tracks else []
    track = next((item for item in candidates
                  if normalized(item.title) == normalized(title)
                  and any(normalized(artist.name) == "eminem" for artist in item.artists)), None)
    if track is None:
        result.update(status="not_found", error="matching_track_not_found")
        return result
    result["artist_match"] = True
    result["title_match"] = True
    for field in ("available", "available_for_premium_users", "available_full_without_permission"):
        value = getattr(track, field, None)
        result[field] = value if isinstance(value, bool) else None
    if track.available is False:
        result.update(status="unavailable", error="track_unavailable")
        return result

    start = time.monotonic()
    formats = track.get_download_info(timeout=timeout)
    if not formats:
        result.update(status="unavailable", error="no_download_formats")
        return result
    # Prefer full streams; a preview is used only when it is all the API provides.
    selected = max(formats, key=lambda item: (not item.preview, item.bitrate_in_kbps or 0))
    result["api_preview"] = bool(selected.preview)
    result["bitrate_kbps"] = selected.bitrate_in_kbps
    selected.download(str(path), timeout=timeout)
    result["download_ms"] = round((time.monotonic() - start) * 1000)
    result["bytes"] = path.stat().st_size

    start = time.monotonic()
    probe = run_tool(["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", str(path)], timeout)
    result["ffprobe_ms"] = round((time.monotonic() - start) * 1000)
    if probe.returncode:
        result["error"] = "ffprobe_failed"
        return result
    try:
        info = json.loads(probe.stdout)
        audio = next(s for s in info.get("streams", []) if s.get("codec_type") == "audio")
        duration = float(audio.get("duration") or info.get("format", {}).get("duration"))
        if not math.isfinite(duration) or duration <= 0:
            raise ValueError
    except (ValueError, TypeError, StopIteration, json.JSONDecodeError):
        result["error"] = "invalid_ffprobe_output"
        return result
    result["duration_seconds"] = duration
    result["codec"] = audio.get("codec_name")
    result["duration_ratio"] = duration / reference_duration
    start = time.monotonic()
    decode = run_tool(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", str(path),
                       "-map", "0:a:0", "-f", "null", "-"], timeout)
    result["decode_ms"] = round((time.monotonic() - start) * 1000)
    if decode.returncode:
        result["error"] = "decode_failed"
        return result
    difference = abs(duration - reference_duration)
    if duration <= 40 or selected.preview:
        result["status"] = "preview"
    elif difference <= 3:
        result["status"] = "full"
    elif difference <= 15:
        result["status"] = "other_version"
    else:
        result["status"] = "truncated"
    if result["status"] != "full":
        result["error"] = result["status"]
    return result


def worker(title, path, timeout):
    logging.disable(logging.CRITICAL)
    start = time.monotonic()
    try:
        result = measure(title, path, timeout)
    except subprocess.TimeoutExpired:
        result = {"status": "error", "error": "operation_timeout"}
    except Exception as exc:
        # Exception messages can contain credentials or signed URLs.
        result = {"status": "error", "error": "operation_failed", "error_type": type(exc).__name__}
    result["latency_ms"] = round((time.monotonic() - start) * 1000)
    print(json.dumps(result, allow_nan=False), flush=True)


def attempt(title, timeout, env):
    start = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="ym-bench-") as directory:
        command = [sys.executable, str(Path(__file__).resolve()), "--worker", title,
                   str(Path(directory) / "audio"), str(timeout)]
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL, env=env,
                                   start_new_session=(os.name != "nt"))
        try:
            output, _ = process.communicate(timeout=timeout)
            result = json.loads(output) if process.returncode == 0 else None
            if not isinstance(result, dict):
                raise ValueError
            return result
        except subprocess.TimeoutExpired:
            if os.name == "nt":
                try:
                    subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10, check=False)
                except (OSError, subprocess.TimeoutExpired):
                    pass
                process.kill()
            else:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            process.communicate(timeout=10)
            error = "attempt_timeout"
        except (ValueError, json.JSONDecodeError):
            error = "worker_failed"
        return {"status": "error", "error": error, "latency_ms": round((time.monotonic() - start) * 1000)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, help="Append attempt records to this JSONL file")
    parser.add_argument("--timeout", type=int, default=180, help="Total timeout per attempt in seconds (default: 180)")
    parser.add_argument("--start-index", type=int, default=0, choices=range(30), help="Resume at zero-based attempt index")
    parser.add_argument("--run-id", help="Reuse a run ID when resuming")
    parser.add_argument("--tracks", nargs="+", choices=TRACKS, help="Restrict to specific tracks")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    token = token_from_environment()
    if not token:
        parser.error("YM_TOKEN is missing from process and Windows user environment")
    if not all(shutil.which(tool) for tool in ("ffmpeg", "ffprobe")):
        parser.error("ffmpeg and ffprobe must be on PATH")
    try:
        import yandex_music  # noqa: F401
    except ImportError:
        parser.error("install yandex-music in this Python environment")
    env = os.environ.copy()
    for key in list(env):
        if key.lower() in {"http_proxy", "https_proxy", "all_proxy", "no_proxy"}:
            del env[key]
    env["YM_TOKEN"] = token
    run_id = args.run_id or uuid.uuid4().hex
    titles = args.tracks or list(TRACKS)
    total = len(titles) * 3
    with open(args.output, "a", encoding="utf-8", buffering=1) as output:
        for index in range(total):
            if index:
                time.sleep(random.uniform(30, 60))
            title = titles[index % len(titles)]
            result = attempt(title, args.timeout, env)
            result.update(variant="yandex_music", track="Eminem - " + title,
                          attempt=index // len(titles) + 1, run_id=run_id,
                          timestamp=dt.datetime.now(dt.timezone.utc).isoformat())
            output.write(json.dumps(result, ensure_ascii=False, allow_nan=False) + "\n")
            output.flush()
            print(f"attempt={index + 1}/{total} track={title} status={result['status']}", flush=True)


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--worker":
        worker(sys.argv[2], Path(sys.argv[3]), int(sys.argv[4]))
    else:
        main()
