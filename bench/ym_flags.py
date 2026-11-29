"""Fetch only track availability flags, sequentially and with throttling."""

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
    parser.add_argument("--output", default="bench/ym_flags.jsonl")
    parser.add_argument("--timeout", type=int, default=60)
    args = parser.parse_args()
    token = base.token_from_environment()
    if not token:
        parser.exit(2, "YM_TOKEN is not configured\n")
    logging.disable(logging.CRITICAL)
    from yandex_music import Client
    from yandex_music.utils.request import Request
    client = Client(token=token, request=Request(timeout=args.timeout))
    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    pauses = (30, 120, 600)
    escalations = 0
    halted = False
    with output.open("a", encoding="utf-8", buffering=1) as stream:
        for index, (artist, title, stratum, expected_version) in enumerate(ym_extended.TRACKS):
            if index:
                time.sleep(random.uniform(2.0, 5.0))
            record = {"variant": "yandex_track_flags", "track": f"{artist} - {title}",
                      "stratum": stratum, "expected_version": expected_version,
                      "status": "metadata_only"}
            if halted:
                record.update(status="rate_limited", error_class="provider_halted_after_backoff")
            else:
                try:
                    track, quality = ym_extended.lookup(client, artist, title)
                    record["metadata_match"] = quality is not None
                    record["title_match_quality"] = quality
                    if track:
                        record.update(
                            api_available=getattr(track, "available", None),
                            available_for_premium_users=getattr(track, "available_for_premium_users", None),
                            available_full_without_permission=getattr(track, "available_full_without_permission", None),
                            preview_duration_ms=getattr(track, "preview_duration_ms", None),
                            track_duration_ms=getattr(track, "duration_ms", None),
                        )
                    else:
                        record.update(api_available=None, available_for_premium_users=None,
                                      available_full_without_permission=None, preview_duration_ms=None,
                                      track_duration_ms=None)
                except Exception as exc:
                    kind = ym_extended.classify_exception(exc)
                    record.update(status=kind if kind in {"http_429", "captcha", "auth_error"} else "metadata_error",
                                  error_class=kind)
                    if kind in {"http_429", "captcha", "auth_error"}:
                        if escalations >= len(pauses):
                            halted = True
                        else:
                            time.sleep(pauses[escalations])
                            escalations += 1
                            if escalations >= len(pauses):
                                halted = True
            record["timestamp"] = dt.datetime.now(dt.timezone.utc).isoformat()
            stream.write(json.dumps(record, ensure_ascii=False, allow_nan=False) + "\n")
            stream.flush()
            print(f"flags {record['track']} {record['status']}", flush=True)


if __name__ == "__main__":
    main()
