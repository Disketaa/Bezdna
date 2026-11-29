"""Measure signed Yandex link Range access without persisting the URL."""

import datetime as dt
import json
import logging
import random
import time
from pathlib import Path

import ym_benchmark as base
import ym_extended


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artist", default="Eminem")
    parser.add_argument("--title", default="Lose Yourself")
    parser.add_argument("--output", default="bench/ym_ttl_results.jsonl")
    parser.add_argument("--timeout", type=int, default=45)
    args = parser.parse_args()
    token = base.token_from_environment()
    if not token:
        parser.exit(2, "YM_TOKEN is not configured\n")
    logging.disable(logging.CRITICAL)
    from yandex_music import Client
    from yandex_music.utils.request import Request

    client = Client(token=token, request=Request(timeout=args.timeout))
    try:
        track, match = ym_extended.lookup(client, args.artist, args.title)
        if match is None or track is None:
            raise RuntimeError("track_not_found")
        time.sleep(random.uniform(2.0, 5.0))
        formats = track.get_download_info(timeout=args.timeout)
        usable = [item for item in formats if not item.preview]
        if not usable:
            raise RuntimeError("no_non_preview_format")
        selected = max(usable, key=lambda item: item.bitrate_in_kbps or 0)
        time.sleep(random.uniform(2.0, 5.0))
        url = selected.get_direct_link(timeout=args.timeout)
        origin = time.monotonic()
        origin_utc = dt.datetime.now(dt.timezone.utc)
    except Exception as exc:
        record = {"variant": "yandex_link_ttl", "track": f"{args.artist} - {args.title}",
                  "status": "setup_failed", "error": type(exc).__name__,
                  "timestamp": dt.datetime.now(dt.timezone.utc).isoformat()}
        Path(args.output).parent.mkdir(parents=True, exist_ok=True)
        with open(args.output, "a", encoding="utf-8") as output:
            output.write(json.dumps(record, ensure_ascii=False) + "\n")
        print("TTL probe setup failed; link details suppressed.")
        return

    path = Path(args.output)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8", buffering=1) as output:
        for minute in (1, 5, 30, 60):
            deadline = origin + minute * 60
            time.sleep(max(0, deadline - time.monotonic()))
            result = ym_extended.range_probe(url, args.timeout)
            record = {
                "variant": "yandex_link_ttl",
                "track": f"{args.artist} - {args.title}",
                "status": "range_ok" if result.get("range_supported") else "range_failed",
                "target_minute": minute,
                "elapsed_seconds": round(time.monotonic() - origin, 1),
                "origin_timestamp": origin_utc.isoformat(),
                "observed_timestamp": dt.datetime.now(dt.timezone.utc).isoformat(),
                **result,
            }
            output.write(json.dumps(record, ensure_ascii=False, allow_nan=False) + "\n")
            output.flush()
            print(f"TTL +{minute}m: {record['status']} (HTTP {record.get('http_status')})", flush=True)
    del url


if __name__ == "__main__":
    main()
