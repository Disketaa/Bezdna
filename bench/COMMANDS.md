# Команды бенчмарка

Запускать из корня проекта в PowerShell. Нужны Python 3.10+, `ffmpeg`, `ffprobe`; проект Rust не затрагивается. Аудио временное и удаляется после проверки. В переменных/логах не печатать токены, cookies или URL потоков.

## Окружение и авторизация

```powershell
python -m venv bench/.venv
.\bench\.venv\Scripts\python.exe -m pip install yt-dlp yandex-music vkpymusic
.\bench\.venv\Scripts\python.exe bench\ym_login.py
```

Яндекс-токен хранится только в пользовательской переменной `YM_TOKEN`. Для проверки текущего аккаунта без вывода личных данных:

```powershell
.\bench\.venv\Scripts\python.exe bench\ym_account_status.py --output bench\account_status.jsonl
```

`vk_login.py` обращается к VK через стороннюю библиотеку. В этом прогоне вход завершился `password_bruteforce_attempt`; повторно вход не запускать до снятия ограничения.

## Прогоны

```powershell
.\bench\.venv\Scripts\python.exe bench\ym_benchmark.py --output bench\ym_baseline.jsonl
.\bench\.venv\Scripts\python.exe bench\ym_extended.py --output bench\extended_results.jsonl
.\bench\.venv\Scripts\python.exe bench\ym_flags.py --output bench\ym_flags.jsonl
.\bench\.venv\Scripts\python.exe bench\ym_ttl_probe.py --output bench\ym_ttl_results.jsonl
.\bench\.venv\Scripts\python.exe bench\audio_benchmark.py --variants A --sc-proxy-from-config "$env:APPDATA\MusicStreamer\MusicStreamer\config\config.toml" --output bench\sc_results.jsonl
.\bench\.venv\Scripts\python.exe bench\audio_benchmark.py --control-only soundcloud --sc-proxy-from-config "$env:APPDATA\MusicStreamer\MusicStreamer\config\config.toml" --output bench\sc_control_itunes_results.jsonl
```

Расширенная YM-панель: 53 трека, одна полная загрузка на трек, затем 4 трека × 3 проверки Range. Паузы 2–5 секунд. `ym_flags.py` отдельно перечитывает метафлаги по 53 трекам с такими же паузами. Account status не пишет ID/email/платёжных данных.

`ym_ttl_probe.py` держит URL только в памяти процесса и выполняет Range на той же ссылке через 1/5/30/60 минут. Процесс должен оставаться запущенным час; в JSONL попадают только HTTP-код, Range, время и размер первых байт.

YouTube здесь намеренно пропущен: нет заданного `PROXY_YT`. Не запускать D1–D4 без явного прокси. Для VK не запускать авторизацию повторно после rate-limit.

## Сборка отчёта с нуля

```powershell
.\bench\.venv\Scripts\python.exe bench\generate_report.py bench\ym_baseline.jsonl bench\sc_results.jsonl bench\sc_control_itunes_results.jsonl bench\environment_results.jsonl bench\extended_results.jsonl bench\ym_flags.jsonl bench\account_status.jsonl bench\ym_ttl_results.jsonl --output-dir bench --write-merged bench\results.jsonl
```

В завершённом прогоне `bench/results.jsonl` уже является объединённым итогом. Для повторной генерации после него используйте:

```powershell
.\bench\.venv\Scripts\python.exe bench\generate_report.py bench\results.jsonl bench\ym_flags.jsonl bench\ym_ttl_results.jsonl --output-dir bench --write-merged bench\results.jsonl
```

Генератор создаёт `bench/results.csv` и `bench/REPORT.md`; контроль YouTube остаётся `not_run`, пока отсутствует явный прокси.
