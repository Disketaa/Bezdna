#!/usr/bin/env python3
"""Quick, sequential Yandex full-download and Range benchmark."""

import datetime as dt
import json
import logging
import math
import os
import random
import re
import shutil
import subprocess
import tempfile
import time
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

import ym_benchmark as base

# The category is a sampling stratum, not a verified rights-holder claim.
TRACKS = [
    ("Eminem", "Lose Yourself", "UMG sample/hip-hop", "original"),
    ("Taylor Swift", "Anti-Hero", "UMG sample/pop", "original"),
    ("The Weeknd", "Blinding Lights", "UMG sample/pop", "original"),
    ("Billie Eilish", "bad guy", "UMG sample/pop", "original"),
    ("Ed Sheeran", "Shape of You", "Warner sample/pop", "original"),
    ("Lady Gaga", "Bad Romance", "UMG sample/pop", "original"),
    ("Dua Lipa", "Levitating", "Warner sample/pop", "original"),
    ("Adele", "Rolling in the Deep", "Sony sample/pop", "original"),
    ("Bruno Mars", "Locked Out of Heaven", "Warner sample/pop", "original"),
    ("Coldplay", "Viva La Vida", "Warner sample/rock-pop", "original"),
    ("Metallica", "Enter Sandman", "major/metal", "original"),
    ("Nirvana", "Come As You Are", "major/alternative", "original"),
    ("Queen", "Bohemian Rhapsody", "major/rock", "original"),
    ("David Bowie", "Heroes", "major/rock", "original"),
    ("Daft Punk", "One More Time", "Sony sample/electronic", "original"),
    ("The Prodigy", "Breathe", "major/electronic", "original"),
    ("Gorillaz", "Feel Good Inc.", "major/alternative", "original"),
    ("Linkin Park", "Numb", "major/rock", "original"),
    ("Rihanna", "Umbrella", "major/pop", "original"),
    ("Beyonce", "Crazy in Love", "Sony sample/pop", "original"),
    ("The Beatles", "Come Together", "major/classic rock", "original"),
    ("Michael Jackson", "Billie Jean", "Sony sample/pop", "original"),
    ("ABBA", "Gimme! Gimme! Gimme!", "major/pop", "original"),
    ("Radiohead", "No Surprises", "major/alternative", "original"),
    ("Arctic Monkeys", "Do I Wanna Know?", "major/indie rock", "original"),
    ("AURORA", "Runaway", "independent/pop", "original"),
    ("Mitski", "My Love Mine All Mine", "independent/indie", "original"),
    ("Phoebe Bridgers", "Motion Sickness", "independent/indie", "original"),
    ("Car Seat Headrest", "Drunk Drivers/Killer Whales", "independent/indie rock", "original"),
    ("Tame Impala", "The Less I Know the Better", "independent/psychedelic", "original"),
    ("Mac DeMarco", "Chamber of Reflection", "independent/indie", "original"),
    ("Khruangbin", "Time (You and I)", "independent/funk", "original"),
    ("Кино", "Группа крови", "Russian rock", "original"),
    ("ДДТ", "Что такое осень", "Russian rock", "original"),
    ("Земфира", "Искала", "Russian rock", "original"),
    ("Мумий Тролль", "Владивосток 2000", "Russian rock", "original"),
    ("Сплин", "Выхода нет", "Russian rock", "original"),
    ("Noize MC", "Вселенная бесконечна?", "Russian hip-hop", "original"),
    ("Oxxxymiron", "Город под подошвой", "Russian hip-hop", "original"),
    ("Shortparis", "Страшно", "Russian independent", "original"),
    ("IC3PEAK", "Dead but Pretty", "Russian independent", "original"),
    ("Molchat Doma", "Sudno", "independent/post-punk", "original"),
    ("Kedr Livanskiy", "Ariadna", "independent/electronic", "original"),
    ("The Avalanches", "Frontier Psychiatrist", "independent/electronic", "original"),
    ("Aphex Twin", "Xtal", "independent/electronic", "original"),
    ("Boards of Canada", "Dayvan Cowboy", "independent/electronic", "original"),
    ("Massive Attack", "Teardrop", "trip-hop", "original"),
    ("Portishead", "Roads", "trip-hop; independent", "original"),
    ("Everything But The Girl", "Missing (Todd Terry Club Mix)", "rare remix", "remix"),
    ("Moby", "Go (Woodtick Mix)", "rare remix", "remix"),
    ("The Cure", "A Forest (Tree Mix)", "rare remix", "remix"),
    ("New Order", "Blue Monday '88", "rare remix", "remix"),
    ("Massive Attack", "Unfinished Sympathy (Perfecto Mix)", "rare remix", "remix"),
]

STABILITY = [("Eminem", "Lose Yourself"), ("Кино", "Группа крови"),
             ("Daft Punk", "One More Time"), ("AURORA", "Runaway")]
BACKOFF = (30, 120, 600)


def token_value():
    token = base.token_from_environment()
    if not token:
        raise RuntimeError("ym_token_missing")
    return token


def range_probe(url, timeout):
    import requests

    start = time.monotonic()
    response = None
    try:
        from yandex_music.utils.request_base import USER_AGENT
        response = requests.get(url, headers={"Range": "bytes=0-1023", "User-Agent": USER_AGENT},
                               timeout=timeout, stream=True)
        first = next(response.iter_content(1024), b"")
        return {
            "http_status": response.status_code,
            "range_supported": response.status_code == 206 and bool(response.headers.get("Content-Range")),
            "content_range": response.headers.get("Content-Range"),
            "first_bytes": len(first),
            "first_byte_ms": round((time.monotonic() - start) * 1000, 1),
        }
    except Exception as exc:
        return {"range_supported": False, "range_error": type(exc).__name__,
                "http_status": getattr(response, "status_code", None),
                "first_byte_ms": round((time.monotonic() - start) * 1000, 1)}
    finally:
        if response is not None:
            response.close()


def link_ttl(url):
    query = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
    now = time.time()
    for key in ("expires", "expire", "expires_at", "exp"):
        values = query.get(key)
        if values:
            try:
                value = float(values[0])
                if value > 10_000_000_000:
                    value /= 1000
                return max(0, round(value - now))
            except (ValueError, OverflowError):
                pass
    return None


def provider_call(function, *args, **kwargs):
    value = function(*args, **kwargs)
    time.sleep(random.uniform(2.0, 5.0))
    return value


def version_tag(title, album_title, expected):
    text = (title + " " + (album_title or "")).casefold()
    if expected == "rare remix" and re.search(r"\b(?:mix|remix)\b", text):
        return "remix"
    tags = ("radio edit", "clean", "explicit", "remix", "remaster", "live", "acoustic",
            "instrumental", "extended", "sped up", "slowed", "nightcore", "cover", "karaoke")
    found = [tag for tag in tags if tag in text]
    return ",".join(found) if found else expected


def classify_exception(exc):
    text = str(exc).lower()
    if "429" in text or "too many" in text or "rate limit" in text:
        return "http_429"
    if "captcha" in text or "challenge" in text:
        return "captcha"
    if "subscription" in text or "premium" in text or "permission" in text or "paid" in text:
        return "subscription_required"
    if "401" in text or "403" in text or "unauthorized" in text or "token" in text:
        return "auth_error"
    return type(exc).__name__


def lookup(client, artist, title):
    search = client.search(artist + " " + title, type_="track")
    items = search.tracks.results if search and search.tracks else []
    an = base.normalized(artist)
    tn = base.normalized(title)
    exact = next((x for x in items if base.normalized(x.title) == tn and
                  any(base.normalized(a.name) == an for a in (x.artists or []))), None)
    if exact:
        return exact, "exact"
    # Permit a suffix/version in the catalog while preserving it in the report.
    partial = next((x for x in items if tn in base.normalized(x.title) and
                    any(an == base.normalized(a.name) for a in (x.artists or []))), None)
    return partial, "version_suffix" if partial else None


def full_attempt(client, artist, title, stratum, expected_version, timeout, reference_cache):
    started = time.monotonic()
    result = {"variant": "yandex_music_extended", "track": f"{artist} - {title}",
              "stratum": stratum, "status": "error", "error": None}
    try:
        ref_duration, ref_quality = reference_cache.get((artist, title), (None, None))
        if (artist, title) not in reference_cache:
            query = urllib.parse.urlencode({"term": artist + " " + title, "entity": "song", "limit": 50})
            req = urllib.request.Request("https://itunes.apple.com/search?" + query,
                                         headers={"User-Agent": "music-benchmark/1.0"})
            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=timeout) as response:
                items = json.load(response).get("results", [])
            candidates = [i for i in items if base.normalized(artist) in base.normalized(i.get("artistName"))]
            chosen = next((i for i in candidates if base.normalized(i.get("trackName")) == base.normalized(title)), None)
            millis = chosen.get("trackTimeMillis") if chosen else None
            ref_duration = millis / 1000 if isinstance(millis, (int, float)) and millis > 0 else None
            ref_quality = "exact" if chosen else None
            reference_cache[(artist, title)] = (ref_duration, ref_quality)
        result["reference_match"] = ref_quality
        result["reference_duration_seconds"] = ref_duration
        if ref_duration is None:
            result.update(status="unverified", error="itunes_reference_not_found")
            return result

        track, match_quality = provider_call(lookup, client, artist, title)
        result["metadata_match"] = match_quality is not None
        result["title_match_quality"] = match_quality
        if not track:
            result.update(status="not_found", error="matching_track_not_found")
            return result
        result["matched_title"] = track.title
        result["matched_artist"] = ", ".join(a.name for a in (track.artists or []))
        album = (track.albums or [None])[0]
        album_title = getattr(album, "title", None)
        result["matched_version"] = version_tag(track.title + " " + str(getattr(album, "version", "") or ""), album_title, expected_version)
        result["catalog_genre"] = getattr(album, "genre", None)
        labels = getattr(album, "labels", None) or []
        result["catalog_labels"] = [getattr(label, "name", label) for label in labels]
        result["available"] = getattr(track, "available", None)
        result["available_for_premium_users"] = getattr(track, "available_for_premium_users", None)
        result["available_full_without_permission"] = getattr(track, "available_full_without_permission", None)
        result["api_preview"] = None
        formats = provider_call(track.get_download_info, timeout=timeout)
        if not formats:
            result.update(status="unavailable", error="no_download_formats")
            return result
        selected = max(formats, key=lambda item: (not item.preview, item.bitrate_in_kbps or 0))
        result["api_preview"] = bool(selected.preview)
        result["bitrate_kbps"] = selected.bitrate_in_kbps
        link_started = time.monotonic()
        url = provider_call(selected.get_direct_link, timeout=timeout)
        result["link_ms"] = round((time.monotonic() - link_started) * 1000, 1)
        result["link_ttl_seconds"] = link_ttl(url)
        result["link_ttl_basis"] = "not_advertised" if result["link_ttl_seconds"] is None else "url_expiry_parameter"
        result["download_info_url_ttl_seconds"] = 60
        result.update(range_probe(url, timeout))
        time.sleep(random.uniform(2.0, 5.0))
        with tempfile.TemporaryDirectory(prefix="ym-full-") as tmp:
            path = Path(tmp) / "audio"
            download_started = time.monotonic()
            selected.download(str(path), timeout=timeout)
            result["download_ms"] = round((time.monotonic() - download_started) * 1000, 1)
            result["bytes"] = path.stat().st_size
            probe = subprocess.run(["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", str(path)],
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=timeout, check=False)
            if probe.returncode:
                result.update(status="error", error="ffprobe_failed")
                return result
            info = json.loads(probe.stdout)
            audio = next(s for s in info.get("streams", []) if s.get("codec_type") == "audio")
            duration = float(audio.get("duration") or info.get("format", {}).get("duration"))
            bitrate = int(audio.get("bit_rate") or info.get("format", {}).get("bit_rate") or result["bytes"] * 8 / duration)
            result.update(duration_seconds=duration, duration_ratio=duration / ref_duration,
                          codec=audio.get("codec_name"), bitrate_bps=bitrate)
            decoded = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", str(path),
                                      "-map", "0:a:0", "-f", "null", "-"],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                     timeout=timeout, check=False)
            if decoded.returncode:
                result.update(status="error", error="decode_failed")
                return result
        diff = abs(duration - ref_duration)
        version_matches = ((expected_version == "original" and result["matched_version"] == "original")
                           or (expected_version == "rare remix" and result["matched_version"] == "remix"))
        if duration <= 40 or selected.preview:
            status = "preview"
        elif diff > 15:
            status = "truncated"
        elif not match_quality:
            status = "unverified"
        elif diff > 3 or not version_matches:
            status = "other_version"
        else:
            status = "full"
        result["status"] = status
        result["error"] = None if status == "full" else status
    except Exception as exc:
        err = classify_exception(exc)
        result.update(status=err if err in {"http_429", "captcha", "auth_error", "subscription_required"} else "error",
                      error=err, error_class=err)
    finally:
        result["latency_ms"] = round((time.monotonic() - started) * 1000, 1)
    return result


def quick_range_attempt(client, artist, title, timeout):
    started = time.monotonic()
    record = {"variant": "yandex_music_range", "track": f"{artist} - {title}", "status": "error"}
    try:
        track, match_quality = provider_call(lookup, client, artist, title)
        if not track:
            record.update(status="not_found", error="matching_track_not_found")
            return record
        formats = provider_call(track.get_download_info, timeout=timeout)
        usable = [fmt for fmt in formats if not fmt.preview]
        if not usable:
            record.update(status="preview", error="no_full_format")
            return record
        selected = max(usable, key=lambda item: item.bitrate_in_kbps or 0)
        url = provider_call(selected.get_direct_link, timeout=timeout)
        record.update(range_probe(url, timeout))
        record["status"] = "range_ok" if record.get("range_supported") else "range_unsupported"
        record["metadata_match"] = match_quality is not None
        record["title_match_quality"] = match_quality
    except Exception as exc:
        err = classify_exception(exc)
        record.update(status=err if err in {"http_429", "captcha", "auth_error", "subscription_required"} else "error",
                      error=err, error_class=err)
    finally:
        record["latency_ms"] = round((time.monotonic() - started) * 1000, 1)
    return record


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", default="bench/extended_results.jsonl")
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("--pause-min", type=float, default=2.0)
    parser.add_argument("--pause-max", type=float, default=5.0)
    parser.add_argument("--no-stability", action="store_true")
    args = parser.parse_args()
    if args.pause_min < 0 or args.pause_max < args.pause_min:
        parser.error("invalid pause interval")
    if not shutil.which("ffmpeg") or not shutil.which("ffprobe"):
        parser.error("ffmpeg and ffprobe must be on PATH")
    token = token_value()
    env = os.environ.copy()
    env.pop("HTTP_PROXY", None)
    env.pop("HTTPS_PROXY", None)
    logging.disable(logging.CRITICAL)
    from yandex_music import Client
    from yandex_music.utils.request import Request
    client = Client(token=token, request=Request(timeout=args.timeout)).init()
    run_id = uuid.uuid4().hex
    cache = {}
    halted = False
    escalations = 0
    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("a", encoding="utf-8", buffering=1) as stream:
        def emit(record):
            record.update(run_id=run_id, timestamp=dt.datetime.now(dt.timezone.utc).isoformat())
            stream.write(json.dumps(record, ensure_ascii=False, allow_nan=False) + "\n")
            stream.flush()
            print(f"{record['variant']} {record['track']} {record['status']}", flush=True)

        for index, (artist, title, stratum, expected) in enumerate(TRACKS):
            if index:
                time.sleep(random.uniform(args.pause_min, args.pause_max))
            if halted:
                emit({"variant": "yandex_music_extended", "track": f"{artist} - {title}",
                      "stratum": stratum, "status": "rate_limited", "error": "provider_halted_after_backoff"})
                continue
            result = full_attempt(client, artist, title, stratum, expected, args.timeout, cache)
            emit(result)
            if result.get("error") in {"http_429", "captcha", "auth_error"}:
                if escalations >= len(BACKOFF):
                    halted = True
                    continue
                time.sleep(BACKOFF[escalations])
                escalations += 1
                if escalations >= len(BACKOFF):
                    halted = True

        if not args.no_stability:
            for artist, title in STABILITY:
                for repeat in range(3):
                    time.sleep(random.uniform(args.pause_min, args.pause_max))
                    if halted:
                        emit({"variant": "yandex_music_range", "track": f"{artist} - {title}",
                              "status": "rate_limited", "error": "provider_halted_after_backoff", "repeat": repeat + 1})
                        continue
                    record = quick_range_attempt(client, artist, title, args.timeout)
                    record["repeat"] = repeat + 1
                    emit(record)
                    if record.get("error") in {"http_429", "captcha", "auth_error"}:
                        if escalations >= len(BACKOFF):
                            halted = True
                        else:
                            time.sleep(BACKOFF[escalations])
                            escalations += 1
                            if escalations >= len(BACKOFF):
                                halted = True


if __name__ == "__main__":
    main()
