"""Write a redacted Yandex Music subscription/account-status record."""

import datetime as dt
import json
import logging
import random
import time
from pathlib import Path

import ym_benchmark as base


def classify_source(status):
    subscription = getattr(status, "subscription", None)
    family = list(getattr(subscription, "family_auto_renewable", None) or [])
    operators = list(getattr(subscription, "operator", None) or [])
    if family:
        return "family_subscription"
    if operators:
        return "mobile_operator"
    vendors = [str(getattr(item, "vendor", "")).casefold()
               for item in (getattr(subscription, "auto_renewable", None) or [])]
    if any("apple" in value or "itunes" in value for value in vendors):
        return "apple"
    if any("google" in value for value in vendors):
        return "google"
    if any("yandex" in value for value in vendors):
        return "yandex_direct"
    return "active_source_unspecified" if getattr(getattr(status, "plus", None), "has_plus", False) else "none_or_unknown"


def main():
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", default="bench/account_status.jsonl")
    args = parser.parse_args()
    token = base.token_from_environment()
    if not token:
        parser.exit(2, "YM_TOKEN is not configured\n")
    logging.disable(logging.CRITICAL)
    from yandex_music import Client
    from yandex_music.utils.request import Request
    try:
        time.sleep(random.uniform(2.0, 5.0))
        status = Client(token=token, request=Request(timeout=30)).account_status(timeout=30)
        plus = getattr(getattr(status, "plus", None), "has_plus", None) if status else None
        sub = getattr(status, "subscription", None) if status else None
        auto = list(getattr(sub, "auto_renewable", None) or [])
        family = list(getattr(sub, "family_auto_renewable", None) or [])
        operators = list(getattr(sub, "operator", None) or [])
        record = {
            "variant": "yandex_account_status",
            "track": "account_subscription",
            "status": "plus_active" if plus is True else ("no_plus" if plus is False else "unknown"),
            "account_plus_active": plus,
            "subscription_source": classify_source(status) if status else "unknown",
            "auto_renewable": bool(auto),
            "family_subscription": bool(family),
            "mobile_operator_subscription": bool(operators),
            "timestamp": dt.datetime.now(dt.timezone.utc).isoformat(),
            "error": None,
        }
    except Exception as exc:
        record = {"variant": "yandex_account_status", "track": "account_subscription",
                  "status": "error", "error": type(exc).__name__}
    Path(args.output).parent.mkdir(parents=True, exist_ok=True)
    with open(args.output, "a", encoding="utf-8") as target:
        target.write(json.dumps(record, ensure_ascii=False) + "\n")
    print(f"Yandex account status: {record['status']}; source={record.get('subscription_source', 'unknown')}")


if __name__ == "__main__":
    main()
