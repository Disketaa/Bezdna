#!/usr/bin/env python3
"""Build results.csv and REPORT.md from benchmark JSONL attempts.

Each non-empty line is one attempt with non-empty string fields ``variant``,
``track`` and ``status``. Only ``full`` counts as a full-version success.
Optional fields: ``latency_ms`` (non-negative finite number or null),
``error`` (string or null) and any extra metrics, which are preserved in CSV.
"""

import argparse
import csv
import json
import math
import re
import statistics
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

STATUS_ORDER = (
    "full", "other_version", "preview", "truncated", "blocked",
    "auth_required", "subscription_required", "timeout", "error",
    "not_found", "unavailable",
)


def read_results(paths):
    results = []
    for path in paths:
        with path.open(encoding="utf-8-sig") as source:
            for line_number, line in enumerate(source, 1):
                if not line.strip():
                    continue
                try:
                    item = json.loads(line)
                    if not isinstance(item, dict):
                        raise ValueError("expected an object")
                    for field in ("variant", "track", "status"):
                        if not isinstance(item.get(field), str) or not item[field].strip():
                            raise ValueError(f"{field} must be a non-empty string")
                    latency = item.get("latency_ms")
                    if latency is not None and (
                        isinstance(latency, bool)
                        or not isinstance(latency, (int, float))
                        or not math.isfinite(latency)
                        or latency < 0
                    ):
                        raise ValueError("latency_ms must be a non-negative finite number or null")
                    if item.get("error") is not None and not isinstance(item["error"], str):
                        raise ValueError("error must be a string or null")
                    detail = str(item.get("error_detail") or "").lower()
                    if not item.get("error_class"):
                        if "drm protected" in detail:
                            item["error_class"] = "drm_protected"
                        elif "timed out" in detail or "remote end closed" in detail or "tls" in detail:
                            item["error_class"] = "network_error"
                        elif "http error 404" in detail:
                            item["error_class"] = "track_not_found"
                except (ValueError, OverflowError) as exc:
                    raise ValueError(f"{path}:{line_number}: {exc}") from exc
                results.append(item)
    return results


def cell(value):
    return str(value).replace("\\", "\\\\").replace("|", "\\|").replace("\r", " ").replace("\n", " ")


def status_label(statuses):
    ordered = [s for s in STATUS_ORDER if s in statuses]
    ordered += sorted(s for s in statuses if s not in STATUS_ORDER)
    return ", ".join(f"{s}: {statuses[s]}" for s in ordered)


def provider_for(variant):
    if variant.startswith("yandex_music"):
        return "Яндекс Музыка"
    if variant == "A":
        return "SoundCloud"
    if variant.startswith("D") or variant.startswith("youtube_"):
        return "YouTube"
    if variant.startswith("vk_"):
        return "VK"
    return variant


def normalize_track_name(name):
    normalized = unicodedata.normalize("NFKC", str(name or "")).casefold()
    return " ".join(re.findall(r"[^\W_]+", normalized, flags=re.UNICODE))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", type=Path)
    parser.add_argument("--output-dir", type=Path, default=Path("."))
    parser.add_argument("--write-merged", type=Path, help="Also write all attempts to this JSONL file")
    args = parser.parse_args()
    try:
        results = read_results(args.inputs)
        ttl_by_minute = {}
        retained = []
        for row in results:
            if row.get("variant") == "yandex_link_ttl":
                minute = row.get("target_minute")
                previous = ttl_by_minute.get(minute)
                if previous is None or str(row.get("observed_timestamp", "")) > str(previous.get("observed_timestamp", "")):
                    ttl_by_minute[minute] = row
            else:
                retained.append(row)
        results = retained + [ttl_by_minute[k] for k in sorted(ttl_by_minute) if k is not None]
        account_rows = [r for r in results if r.get("variant") == "yandex_account_status"]
        account = account_rows[-1] if account_rows else {}
        flags = {r["track"]: r for r in results if r.get("variant") == "yandex_track_flags"}
        for result in results:
            result["track_normalized"] = normalize_track_name(result["track"])
            if result.get("variant") in {"yandex_music", "yandex_music_extended", "yandex_music_range"}:
                result["account_status"] = account.get("status", "unknown")
                result["subscription_source"] = account.get("subscription_source", "unknown")
                flag = flags.get(result["track"])
                if flag:
                    result["available"] = flag.get("api_available")
                    result["available_for_premium_users"] = flag.get("available_for_premium_users")
                    result["available_full_without_permission"] = flag.get("available_full_without_permission")
                    result["preview_duration_ms"] = flag.get("preview_duration_ms")
                    result["track_duration_ms"] = flag.get("track_duration_ms")
                    result["flags_lookup_status"] = flag.get("status")
            if result.get("variant") == "yandex_music_extended":
                internal_ms = result.get("track_duration_ms")
                actual = result.get("duration_seconds")
                reference = result.get("reference_duration_seconds")
                internal = internal_ms / 1000 if isinstance(internal_ms, (int, float)) else None
                result["internal_duration_seconds"] = internal
                result["actual_minus_internal_seconds"] = round(actual - internal, 3) if actual is not None and internal is not None else None
                result["actual_minus_reference_seconds"] = round(actual - reference, 3) if actual is not None and reference is not None else None
                result["direction_vs_reference"] = (
                    "shorter" if actual < reference else "longer" if actual > reference else "equal"
                ) if actual is not None and reference is not None else "not_comparable"
                internal_matches = actual is not None and internal is not None and abs(actual - internal) <= 3
                result["matches_internal_duration"] = internal_matches if actual is not None and internal is not None else None
                if result["status"] == "full":
                    result["normalized_category"] = "full"
                elif result["status"] == "unverified":
                    result["normalized_category"] = "unverified"
                elif result["status"] == "other_version" or (result["status"] == "truncated" and internal_matches):
                    result["normalized_category"] = "equivalent_version"
                else:
                    result["normalized_category"] = "failed"
        results = [r for r in results if r.get("variant") != "yandex_track_flags"]
        output = args.output_dir
        csv_path = output / "results.csv"
        report_path = output / "REPORT.md"
        if args.write_merged is not None:
            args.write_merged.parent.mkdir(parents=True, exist_ok=True)
            with args.write_merged.open("w", encoding="utf-8") as merged:
                for result in results:
                    merged.write(json.dumps(result, ensure_ascii=False) + "\n")
        output.mkdir(parents=True, exist_ok=True)
        grouped = defaultdict(list)
        track_display = {}
        for result in results:
            key = result["track_normalized"]
            track_display.setdefault(key, result["track"])
            grouped[result["variant"], key].append(result)
        variants = sorted({r["variant"] for r in results})
        tracks = sorted(track_display)

        fields = sorted({key for result in results for key in result}) or ["variant", "track", "status"]
        with csv_path.open("w", encoding="utf-8", newline="") as target:
            writer = csv.DictWriter(target, fieldnames=fields)
            writer.writeheader()
            for result in results:
                writer.writerow({key: json.dumps(value, ensure_ascii=False) if isinstance(value, (dict, list)) else value
                                 for key, value in result.items()})

        lines = ["# Отчёт бенчмарка аудиопровайдеров", "",
                 f"Попыток: {len(results)}. Вариантов: {len(variants)}. Треков: {len(tracks)}.",
                 "", "Полной версией считается только статус `full`: совпадение исполнителя и названия, "
                 "длительность в пределах ±3 с от внешнего эталона, отсутствие признаков превью и успешное полное декодирование. "
                 "Нормализованные категории YM: `full`, `equivalent_version`, `unverified`, `failed`.", ""]

        lines += ["## Матрица «вариант × трек»", "",
                  "В ячейке перечислены все полученные статусы с количеством попыток; `-` означает отсутствие попыток.", ""]
        if tracks and variants:
            lines += ["| Вариант | " + " | ".join(cell(track_display[t]) for t in tracks) + " |",
                      "| --- | " + " | ".join("---" for _ in tracks) + " |"]
            for variant in variants:
                values = []
                for track in tracks:
                    attempts = grouped[variant, track]
                    values.append(cell(status_label(Counter(r["status"] for r in attempts))) if attempts else "-")
                lines.append("| " + cell(variant) + " | " + " | ".join(values) + " |")
        else:
            lines.append("Нет данных.")

        lines += ["", "## Успех и задержки по вариантам", "",
                  "Success rate — доля попыток со статусом `full`. Задержки — полное время попытки в миллисекундах, включая неудачные.", "",
                  "| Вариант | full / попытки | Success rate | Среднее, мс | Медиана, мс | Топ-3 класса ошибок |",
                  "| --- | ---: | ---: | ---: | ---: | --- |"]
        summary_variants = [v for v in variants if v not in {"yandex_account_status", "yandex_music_range", "youtube_D1_control", "yandex_link_ttl"}]
        for variant in summary_variants:
            attempts = [r for r in results if r["variant"] == variant]
            full = sum(r["status"] == "full" for r in attempts)
            latencies = [r["latency_ms"] for r in attempts if r.get("latency_ms") is not None]
            errors = Counter(r.get("error_class") or r.get("error") or r["status"]
                             for r in attempts if r["status"] != "full")
            top = ", ".join(f"{cell(name)} ({count})" for name, count in errors.most_common(3)) or "-"
            mean = f"{statistics.mean(latencies):.0f}" if latencies else "-"
            median = f"{statistics.median(latencies):.0f}" if latencies else "-"
            lines.append(f"| {cell(variant)} | {full}/{len(attempts)} | {full / len(attempts):.1%} | {mean} | {median} | {top} |")

        provider_rows = [r for r in results if r["variant"] not in {"yandex_music", "yandex_music_range", "yandex_account_status", "yandex_link_ttl"}
                         and r["status"] not in {"not_run", "metadata_only"} and not r.get("is_control")]
        providers = sorted({provider_for(r["variant"]) for r in results
                            if r["variant"] not in {"yandex_account_status", "yandex_link_ttl"}})
        lines += ["", "## Итог: провайдер × доля full × средняя задержка", "",
                  "Основная таблица использует расширенную 53-трековую YM-панель и реальные попытки остальных провайдеров; контроль, Range-only повторы и прежний дублирующий Eminem-панельный прогон исключены. Среднее — полное время попытки, включая поиск эталона; unverified без эталона завершается раньше и может занижать среднее YM.", "",
                  "| Провайдер | full / попытки | Доля full | Средняя задержка, мс |", "| --- | ---: | ---: | ---: |"]
        provider_rates = {}
        for provider in providers:
            attempts = [r for r in provider_rows if provider_for(r["variant"]) == provider]
            full = sum(r["status"] == "full" for r in attempts)
            latencies = [r["latency_ms"] for r in attempts if isinstance(r.get("latency_ms"), (int, float))]
            provider_rates[provider] = (full / len(attempts)) if attempts else None
            share = f"{full / len(attempts):.1%}" if attempts else "нет данных"
            mean = f"{statistics.mean(latencies):.0f}" if latencies else "—"
            lines.append(f"| {cell(provider)} | {full}/{len(attempts)} | {share} | {mean} |")

        lines += ["", "## Что сработало, что нет, что нестабильно", ""]
        for variant in summary_variants:
            attempts = [r for r in results if r["variant"] == variant]
            full = sum(r["status"] == "full" for r in attempts)
            rate = full / len(attempts)
            if rate == 1:
                verdict = "сработало стабильно"
            elif rate >= 0.6:
                verdict = "сработало, но нестабильно"
            elif full:
                verdict = "сработало редко, нестабильно"
            else:
                verdict = "не сработало ни разу"
            lines.append(f"- {cell(variant)}: {verdict} ({full}/{len(attempts)}).")

        lines += ["", "## Рекомендуемый порядок фолбэка", ""]
        ranked = sorted(((rate, provider) for provider, rate in provider_rates.items() if rate is not None and rate > 0), reverse=True)
        if any(rate and rate > 0 for rate, _ in ranked):
            lines.append("Порядок по наблюдаемому success rate: " + " → ".join(f"`{cell(provider)}`" for _, provider in ranked) + ".")
            zero = sorted(provider for provider, rate in provider_rates.items() if rate == 0)
            if zero:
                lines.append("Не рекомендованы на этой выборке (full не получен): " + ", ".join(f"`{cell(x)}`" for x in zero) + ".")
            lines.append("Порядок отражает только этот прогон и не учитывает стоимость, лимиты и юридические ограничения.")
        else:
            lines.append("Ни один вариант не дал полной версии, поэтому порядок фолбэка по данным не определяется.")

        controls = [r for r in results if r.get("is_control") or r.get("control_id")]
        lines += ["", "## Контрольные треки и валидность", ""]
        if controls:
            for control in controls:
                lines.append(f"- `{cell(control.get('control_id', control['track']))}` / `{cell(control['variant'])}`: "
                             f"{cell(control['status'])}; {cell(control.get('error') or 'без ошибки')}.")
            required_controls = {"soundcloud_cc", "youtube_dQw4w9WgXcQ"}
            passed = {r.get("control_id") for r in controls if r["status"] == "full"}
            missing = sorted(required_controls - passed)
            lines.append("Контрольный набор: " + ("валиден." if not missing else
                         "НЕВАЛИДЕН/НЕПОЛОН; не прошли или не запускались: " + ", ".join(f"`{x}`" for x in missing) + "."))
        else:
            lines.append("Контрольные треки не запускались; прогон невалиден до успешного прохождения SoundCloud CC и YouTube dQw4w9WgXcQ.")

        range_rows = [r for r in results if "range_supported" in r and r.get("variant") != "yandex_link_ttl"]
        if range_rows:
            yes = sum(r.get("range_supported") is True for r in range_rows)
            ttls = [r["link_ttl_seconds"] for r in results if isinstance(r.get("link_ttl_seconds"), (int, float))]
            panel_count = len([r for r in results if r.get("variant") == "yandex_music_extended"])
            panel_range = len([r for r in range_rows if r.get("variant") == "yandex_music_extended"])
            lines += ["", "## Потоковые Range и TTL", "",
                      f"Range поддержан: {yes}/{len(range_rows)} проверок; в основной панели проверен у {panel_range}/{panel_count} треков. "
                      f"Измеренный TTL URL: {len(ttls)}/{len(results)} записей; "
                      f"средний известный TTL: {statistics.mean(ttls):.0f} с." if ttls else
                      f"Range поддержан: {yes}/{len(range_rows)} проверок; в основной панели проверен у {panel_range}/{panel_count} треков. TTL готового URL не объявлен; его контроль по интервалам вынесен ниже. "
                      "Библиотека сообщает лишь 60-секундное окно для получения direct URL после download-info XML; это не TTL готовой ссылки."]

        ttl_rows = sorted((r for r in results if r.get("variant") == "yandex_link_ttl"),
                          key=lambda r: r.get("target_minute", 0))
        lines += ["", "## TTL одного прямого URL", ""]
        if ttl_rows:
            lines += ["| От ссылки, мин | Статус | HTTP | Range | Первый байт, мс |", "| ---: | --- | ---: | --- | ---: |"]
            for row in ttl_rows:
                lines.append(f"| {row.get('target_minute')} | {cell(row.get('status'))} | {row.get('http_status', '—')} | "
                             f"{row.get('range_supported', '—')} | {row.get('first_byte_ms', '—')} |")
            successes = [r["target_minute"] for r in ttl_rows if r.get("range_supported") is True]
            first_failure = next((r["target_minute"] for r in ttl_rows if r.get("range_supported") is False), None)
            ttl_claim = f"не менее {max(successes)} мин" if successes else "не подтверждён"
            if first_failure is not None:
                failed_row = next(r for r in ttl_rows if r.get("target_minute") == first_failure and r.get("range_supported") is False)
                ttl_claim += f"; первый отказ на отметке {first_failure} мин (HTTP {failed_row.get('http_status')})"
                if successes:
                    ttl_claim += "; эффективный срок для этой ссылки ограничен интервалом между последним успехом и первым отказом, точная причина 401 отдельно не проверялась"
            lines += ["", f"Наблюдаемый TTL этой ссылки: {ttl_claim}. Только один трек/URL; результат нельзя обобщать на весь каталог.", ""]
        else:
            lines.append("Измерение запущено отдельно; точки +1/+5/+30/+60 мин ещё не собраны.")

        lines += ["", "## Не проверено", "",
                  "- Варианты, отсутствующие в данных, не оценивались: " +
                  (", ".join(f"`{cell(v)}`" for v in ("D1", "D2", "D3", "D4", "E") if v not in variants) or "нет") + ".",
                  "- VK: авторизация не удалась, сервер ответил `password_bruteforce_attempt` (лимит попыток входа); "
                  "совместимый токен не получен, попытки прекращены. Для повтора нужны пауза и пароль приложения VK ID.",
                  "- YouTube: прогон пропущен, так как явный прокси не был задан в окружении.",
                  "- Не реализованы метрики YouTube выходного IP и параметра `ip=`; для Yandex время до ссылки и первого байта присутствуют только в расширенном прогоне.",
                  "- Совпадение трека определяется по текстовым метаданным, а не по акустическому отпечатку.",
                  "- Поля stratum — целевые выборочные когорты; фактические каталоговые лейблы и жанры берутся только из ответа Яндекс Музыки.",
                  "- Не проверены: поведение при смене прокси, лимиты аккаунтов, HLS-сценарии VK, RustyPipe.", ""]

        ym_attempts = [r for r in results if r.get("variant") == "yandex_music_extended"]
        if account_rows:
            full = sum(r["status"] == "full" for r in ym_attempts)
            contradictions = sum(r["status"] == "full" and r.get("available_full_without_permission") is False
                                for r in ym_attempts)
            lines += ["", "## Статус аккаунта × доля full", "",
                      "| Статус аккаунта | Источник подписки | full / попытки | Доля full |",
                      "| --- | --- | ---: | ---: |",
                      f"| {cell(account.get('status', 'unknown'))} | {cell(account.get('subscription_source', 'unknown'))} | "
                      f"{full}/{len(ym_attempts)} | {full / len(ym_attempts):.1%} |" if ym_attempts else
                      "| неизвестен | неизвестен | 0/0 | нет данных |",
                      "Сравнивался один аккаунт; это не измеряет причинный эффект подписки и не заменяет прогон аккаунта без Плюса.",
                      f"Расхождение API: у {contradictions}/{full} full-файлов флаг `available_full_without_permission=false` при account/status `{cell(account.get('status', 'unknown'))}`. Обход ограничений не выполнялся; причина не установлена.", ""]
        else:
            lines += ["", "## Статус аккаунта × доля full", "",
                      "Статус аккаунта пока не получен; влияние подписки сравнить нельзя.", ""]

        buckets = Counter(r.get("normalized_category") for r in ym_attempts if r.get("normalized_category"))
        lines += ["## Нормализованные метрики YM", "",
                  "| Категория | Попытки | Доля от 53 |",
                  "| --- | ---: | ---: |"]
        for bucket in ("full", "equivalent_version", "unverified", "failed"):
            count = buckets[bucket]
            share = f"{count / len(ym_attempts):.1%}" if ym_attempts else "нет данных"
            lines.append(f"| `{bucket}` | {count} | {share} |")
        lines += ["", "`equivalent_version` включает версии с отличающейся длительностью/редакцией, а также исходно `truncated`, если фактический файл совпал с внутренним duration_ms каталога YM в пределах ±3 с. `unverified` не означает неудачу: внешнего эталона нет. `failed` — файл не найден/не получен либо не прошёл проверку.", ""]

        lines += ["## Флаги доступности по трекам", "",
                  "`preview_duration_ms` берётся из отдельного метаданных lookup; `null` означает, что API флаг не вернул.", "",
                  "| Трек | Статус | available | premium | full без разрешения | API preview | preview ms | version | labels | genre |",
                  "| --- | --- | --- | --- | --- | --- | ---: | --- | --- | --- |"]
        for row in ym_attempts:
            lines.append("| " + " | ".join(cell(row.get(key, "—")) for key in (
                "track", "status", "available", "available_for_premium_users",
                "available_full_without_permission", "api_preview", "preview_duration_ms", "matched_version",
                "catalog_labels", "catalog_genre")) + " |")

        flagged = [r for r in ym_attempts if r["status"] in {"truncated", "other_version"}]
        lines += ["", "## Truncated / other_version: флаги и причина", "",
                  "| Трек | Статус | Разница с эталоном, с | Флаги API | Связь с причиной |",
                  "| --- | --- | ---: | --- | --- |"]
        for row in flagged:
            expected = "rare remix" if "rare remix" in row.get("stratum", "") else "original"
            flags_text = ", ".join(f"{key}={row.get(key)}" for key in (
                "available", "available_for_premium_users", "available_full_without_permission",
                "api_preview", "preview_duration_ms"))
            mismatch_version = row.get("matched_version") not in {expected, "original" if expected == "original" else "remix"}
            preview_cue = row.get("api_preview") is True or (
                isinstance(row.get("preview_duration_ms"), (int, float)) and
                isinstance(row.get("duration_seconds"), (int, float)) and
                abs(row["preview_duration_ms"] / 1000 - row["duration_seconds"]) <= 3)
            if row["status"] == "other_version" and mismatch_version:
                relation = "да: метаданные указывают на другую версию"
            elif row["status"] == "truncated" and preview_cue:
                relation = "возможно: preview-флаг/длина превью совпадает"
            elif row["status"] == "truncated":
                relation = "нет явного preview-флага; причины API не сообщает"
            else:
                relation = "длительность/версия отличается, availability-флаги сами по себе не объясняют"
            difference = abs(row.get("duration_seconds", 0) - row.get("reference_duration_seconds", 0))
            lines.append(f"| {cell(row['track'])} | {cell(row['status'])} | {difference:.2f} | {cell(flags_text)} | {cell(relation)} |")
        lines.append("")

        duration_review = [r for r in ym_attempts if r["status"] in {"unverified", "truncated"}]
        lines += ["## Фактическая длительность против внутреннего duration_ms", "",
                  "Внутренний duration_ms — длительность записи в каталоге Яндекс Музыки, не внешний эталон. `direction` сравнивает файл с iTunes-эталоном; signed delta = файл − эталон. Для unverified фактический полный файл не получен/не проверен, поэтому длительность не подменяется метаданными.", "",
                  "| Трек | Исходный статус | Нормализовано | Файл, с | Внутреннее, с | Файл − внутреннее, с | Файл vs iTunes | Направление vs iTunes | Размер, байт | Битрейт, бит/с |",
                  "| --- | --- | --- | ---: | ---: | ---: | ---: | --- | ---: | ---: |"]
        for row in duration_review:
            display = lambda value, precision=3: f"{value:.{precision}f}" if isinstance(value, (int, float)) else "—"
            delta_ref = row.get("actual_minus_reference_seconds")
            lines.append("| " + " | ".join((
                cell(row["track"]), cell(row["status"]), cell(row.get("normalized_category", "failed")),
                display(row.get("duration_seconds")), display(row.get("internal_duration_seconds")),
                display(row.get("actual_minus_internal_seconds")), display(delta_ref),
                cell(row.get("direction_vs_reference", "not_comparable")),
                str(row.get("bytes", "—")), str(row.get("bitrate_bps", "—")))) + " |")
        lines.append("")
        report_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    except (OSError, ValueError) as exc:
        parser.exit(1, f"error: {exc}\n")


if __name__ == "__main__":
    main()
