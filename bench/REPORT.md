# Отчёт бенчмарка аудиопровайдеров

Попыток: 145. Вариантов: 8. Треков: 68.

Полной версией считается только статус `full`: совпадение исполнителя и названия, длительность в пределах ±3 с от внешнего эталона, отсутствие признаков превью и успешное полное декодирование. Нормализованные категории YM: `full`, `equivalent_version`, `unverified`, `failed`.

## Матрица «вариант × трек»

В ячейке перечислены все полученные статусы с количеством попыток; `-` означает отсутствие попыток.

| Вариант | ABBA - Gimme! Gimme! Gimme! | account_subscription | Adele - Rolling in the Deep | Alan Walker - Fade | Aphex Twin - Xtal | Arctic Monkeys - Do I Wanna Know? | AURORA - Runaway | Beyonce - Crazy in Love | Billie Eilish - bad guy | Boards of Canada - Dayvan Cowboy | Bruno Mars - Locked Out of Heaven | Car Seat Headrest - Drunk Drivers/Killer Whales | Coldplay - Viva La Vida | Daft Punk - One More Time | David Bowie - Heroes | Dua Lipa - Levitating | Ed Sheeran - Shape of You | Eminem - Godzilla | Eminem - Lose Yourself | Eminem - Love the Way You Lie | Eminem - Mockingbird | Eminem - Not Afraid | Eminem - Rap God | Eminem - Stan | Eminem - The Real Slim Shady | Eminem - Venom | Eminem - Without Me | Everything But The Girl - Missing (Todd Terry Club Mix) | Gorillaz - Feel Good Inc. | IC3PEAK - Dead but Pretty | Kedr Livanskiy - Ariadna | Khruangbin - Time (You and I) | Lady Gaga - Bad Romance | Linkin Park - Numb | Mac DeMarco - Chamber of Reflection | Massive Attack - Teardrop | Massive Attack - Unfinished Sympathy (Perfecto Mix) | Metallica - Enter Sandman | Michael Jackson - Billie Jean | Mitski - My Love Mine All Mine | Moby - Go (Woodtick Mix) | Molchat Doma - Sudno | New Order - Blue Monday '88 | Nirvana - Come As You Are | Noize MC - Вселенная бесконечна? | Oxxxymiron - Город под подошвой | Phoebe Bridgers - Motion Sickness | Portishead - Roads | Queen - Bohemian Rhapsody | Radiohead - No Surprises | Rick Astley - Never Gonna Give You Up | Rihanna - Umbrella | Scott Holmes - Reach For Success | Shortparis - Страшно | Tame Impala - The Less I Know the Better | Taylor Swift - Anti-Hero | The Avalanches - Frontier Psychiatrist | The Beatles - Come Together | The Cure - A Forest (Tree Mix) | The Prodigy - Breathe | The Weeknd - Blinding Lights | VK audio authorization | YouTube dQw4w9WgXcQ | ДДТ - Что такое осень | Земфира - Искала | Кино - Группа крови | Мумий Тролль - Владивосток 2000 | Сплин - Выхода нет |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A | - | - | - | error: 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | error: 3 | error: 3 | preview: 3 | error: 3 | error: 3 | error: 3 | error: 3 | preview: 3 | preview: 3 | error: 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | error: 3 | - | full: 1 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| vk_audio | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | auth_failed: 1 | - | - | - | - | - | - |
| yandex_account_status | - | no_plus: 1 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| yandex_link_ttl | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | range_failed: 1, range_ok: 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| yandex_music | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | full: 3 | full: 3 | full: 5, error: 1 | full: 3 | full: 3 | full: 3 | full: 5, error: 1 | full: 3 | full: 3 | full: 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| yandex_music_extended | truncated: 1 | - | full: 1 | - | full: 1 | full: 1 | full: 1 | unverified: 1 | full: 1 | full: 1 | full: 1 | other_version: 1 | full: 1 | other_version: 1 | other_version: 1 | full: 1 | full: 1 | - | full: 1 | - | - | - | - | - | - | - | - | not_found: 1 | full: 1 | full: 1 | unverified: 1 | not_found: 1 | truncated: 1 | full: 1 | full: 1 | full: 1 | not_found: 1 | full: 1 | full: 1 | full: 1 | not_found: 1 | unverified: 1 | other_version: 1 | full: 1 | full: 1 | unverified: 1 | full: 1 | full: 1 | other_version: 1 | full: 1 | - | unverified: 1 | - | full: 1 | unverified: 1 | full: 1 | full: 1 | other_version: 1 | unverified: 1 | full: 1 | full: 1 | - | - | unverified: 1 | unverified: 1 | truncated: 1 | unverified: 1 | unverified: 1 |
| yandex_music_range | - | - | - | - | - | - | range_ok: 3 | - | - | - | - | - | - | range_ok: 3 | - | - | - | - | range_ok: 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | range_ok: 3 | - | - |
| youtube_D1_control | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | not_run: 1 | - | - | - | - | - |

## Успех и задержки по вариантам

Success rate — доля попыток со статусом `full`. Задержки — полное время попытки в миллисекундах, включая неудачные.

| Вариант | full / попытки | Success rate | Среднее, мс | Медиана, мс | Топ-3 класса ошибок |
| --- | ---: | ---: | ---: | ---: | --- |
| A | 1/37 | 2.7% | 8727 | 8422 | drm_protected (23), preview (9), track_not_found (3) |
| vk_audio | 0/1 | 0.0% | - | - | password_bruteforce_attempt (1) |
| yandex_music | 34/36 | 94.4% | 3821 | 3860 | reference_not_found (2) |
| yandex_music_extended | 29/53 | 54.7% | 12859 | 16657 | itunes_reference_not_found (11), other_version (6), matching_track_not_found (4) |

## Итог: провайдер × доля full × средняя задержка

Основная таблица использует расширенную 53-трековую YM-панель и реальные попытки остальных провайдеров; контроль, Range-only повторы и прежний дублирующий Eminem-панельный прогон исключены. Среднее — полное время попытки, включая поиск эталона; unverified без эталона завершается раньше и может занижать среднее YM.

| Провайдер | full / попытки | Доля full | Средняя задержка, мс |
| --- | ---: | ---: | ---: |
| SoundCloud | 0/36 | 0.0% | 8674 |
| VK | 0/1 | 0.0% | — |
| YouTube | 0/0 | нет данных | — |
| Яндекс Музыка | 29/53 | 54.7% | 12859 |

## Что сработало, что нет, что нестабильно

- A: сработало редко, нестабильно (1/37).
- vk_audio: не сработало ни разу (0/1).
- yandex_music: сработало, но нестабильно (34/36).
- yandex_music_extended: сработало редко, нестабильно (29/53).

## Рекомендуемый порядок фолбэка

Порядок по наблюдаемому success rate: `Яндекс Музыка`.
Не рекомендованы на этой выборке (full не получен): `SoundCloud`, `VK`.
Порядок отражает только этот прогон и не учитывает стоимость, лимиты и юридические ограничения.

## Контрольные треки и валидность

- `soundcloud_cc` / `A`: full; без ошибки.
- `youtube_dQw4w9WgXcQ` / `youtube_D1_control`: not_run; proxy_missing.
Контрольный набор: НЕВАЛИДЕН/НЕПОЛОН; не прошли или не запускались: `youtube_dQw4w9WgXcQ`.

## Потоковые Range и TTL

Range поддержан: 50/50 проверок; в основной панели проверен у 38/53 треков. TTL готового URL не объявлен; его контроль по интервалам вынесен ниже. Библиотека сообщает лишь 60-секундное окно для получения direct URL после download-info XML; это не TTL готовой ссылки.

## TTL одного прямого URL

| От ссылки, мин | Статус | HTTP | Range | Первый байт, мс |
| ---: | --- | ---: | --- | ---: |
| 1 | range_ok | 206 | True | 406.0 |
| 5 | range_ok | 206 | True | 281.0 |
| 30 | range_ok | 206 | True | 297.0 |
| 60 | range_failed | 401 | False | 250.0 |

Наблюдаемый TTL этой ссылки: не менее 30 мин; первый отказ на отметке 60 мин (HTTP 401); эффективный срок для этой ссылки ограничен интервалом между последним успехом и первым отказом, точная причина 401 отдельно не проверялась. Только один трек/URL; результат нельзя обобщать на весь каталог.


## Не проверено

- Варианты, отсутствующие в данных, не оценивались: `D1`, `D2`, `D3`, `D4`, `E`.
- VK: авторизация не удалась, сервер ответил `password_bruteforce_attempt` (лимит попыток входа); совместимый токен не получен, попытки прекращены. Для повтора нужны пауза и пароль приложения VK ID.
- YouTube: прогон пропущен, так как явный прокси не был задан в окружении.
- Не реализованы метрики YouTube выходного IP и параметра `ip=`; для Yandex время до ссылки и первого байта присутствуют только в расширенном прогоне.
- Совпадение трека определяется по текстовым метаданным, а не по акустическому отпечатку.
- Поля stratum — целевые выборочные когорты; фактические каталоговые лейблы и жанры берутся только из ответа Яндекс Музыки.
- Не проверены: поведение при смене прокси, лимиты аккаунтов, HLS-сценарии VK, RustyPipe.


## Статус аккаунта × доля full

| Статус аккаунта | Источник подписки | full / попытки | Доля full |
| --- | --- | ---: | ---: |
| no_plus | none_or_unknown | 29/53 | 54.7% |
Сравнивался один аккаунт; это не измеряет причинный эффект подписки и не заменяет прогон аккаунта без Плюса.
Расхождение API: у 29/29 full-файлов флаг `available_full_without_permission=false` при account/status `no_plus`. Обход ограничений не выполнялся; причина не установлена.

## Нормализованные метрики YM

| Категория | Попытки | Доля от 53 |
| --- | ---: | ---: |
| `full` | 29 | 54.7% |
| `equivalent_version` | 9 | 17.0% |
| `unverified` | 11 | 20.8% |
| `failed` | 4 | 7.5% |

`equivalent_version` включает версии с отличающейся длительностью/редакцией, а также исходно `truncated`, если фактический файл совпал с внутренним duration_ms каталога YM в пределах ±3 с. `unverified` не означает неудачу: внешнего эталона нет. `failed` — файл не найден/не получен либо не прошёл проверку.

## Флаги доступности по трекам

`preview_duration_ms` берётся из отдельного метаданных lookup; `null` означает, что API флаг не вернул.

| Трек | Статус | available | premium | full без разрешения | API preview | preview ms | version | labels | genre |
| --- | --- | --- | --- | --- | --- | ---: | --- | --- | --- |
| Eminem - Lose Yourself | full | True | True | False | False | 30000 | original | ['Aftermath Entertainment', 'Interscope'] | foreignrap |
| Taylor Swift - Anti-Hero | full | True | True | False | False | 30000 | original | [] | pop |
| The Weeknd - Blinding Lights | full | True | True | False | False | 30000 | original | ['The Weeknd XO'] | rnb |
| Billie Eilish - bad guy | full | True | True | False | False | 30000 | original | ['Darkroom', 'Interscope'] | indie |
| Ed Sheeran - Shape of You | full | True | True | False | False | 30000 | original | ['Asylum Records UK', 'Atlantic Records UK'] | pop |
| Lady Gaga - Bad Romance | truncated | True | True | False | False | 30000 | original | ['Interscope'] | pop |
| Dua Lipa - Levitating | full | True | True | False | False | 30000 | original | ['Dua Lipa', 'Warner Records UK', 'Warner Music UK'] | pop |
| Adele - Rolling in the Deep | full | True | True | False | False | 30000 | original | ['XL'] | pop |
| Bruno Mars - Locked Out of Heaven | full | True | True | False | False | 30000 | original | ['Atlantic Recording Corporation'] | pop |
| Coldplay - Viva La Vida | full | True | True | False | False | 30000 | original | ['Parlophone'] | rock |
| Metallica - Enter Sandman | full | True | True | False | False | 30000 | original | ['Metallica'] | classicmetal |
| Nirvana - Come As You Are | full | True | True | False | False | 30000 | original | [] | rock |
| Queen - Bohemian Rhapsody | other_version | True | True | False | False | 30000 | remaster | ['Universal International', 'Queen'] | rock |
| David Bowie - Heroes | other_version | True | True | False | False | 30000 | remaster | ['Tintoretto Entertainment Company', 'Parlophone', 'JONES'] | rock |
| Daft Punk - One More Time | other_version | True | True | False | False | 30000 | cover | ['Daft life'] | house |
| The Prodigy - Breathe | full | True | True | False | False | 30000 | original | ['XL'] | breakbeatgenre |
| Gorillaz - Feel Good Inc. | full | True | True | False | False | 30000 | original | ['Parlophone'] | rock |
| Linkin Park - Numb | full | True | True | False | False | 30000 | original | ['Warner Music Records'] | numetal |
| Rihanna - Umbrella | unverified | True | True | False | — | 30000 | — | — | — |
| Beyonce - Crazy in Love | unverified | None | None | None | — | None | — | — | — |
| The Beatles - Come Together | other_version | True | True | False | False | 30000 | remaster | ['Apple Corps'] | rock |
| Michael Jackson - Billie Jean | full | True | True | False | False | 30000 | original | ['Terrabyte Studios'] | dance |
| ABBA - Gimme! Gimme! Gimme! | truncated | True | True | False | False | 30000 | remaster | ['DMGE'] | pop |
| Radiohead - No Surprises | full | True | True | False | False | 30000 | original | ['XL'] | alternative |
| Arctic Monkeys - Do I Wanna Know? | full | True | True | False | False | 30000 | original | ['Domino'] | indie |
| AURORA - Runaway | full | True | True | False | False | 30000 | original | [] | pop |
| Mitski - My Love Mine All Mine | full | True | True | False | False | 30000 | original | ['Dead Oceans'] | indie |
| Phoebe Bridgers - Motion Sickness | full | True | True | False | False | 30000 | original | ['Phoebe Bridgers'] | indie |
| Car Seat Headrest - Drunk Drivers/Killer Whales | other_version | True | True | False | False | 30000 | original | ['Matador'] | indie |
| Tame Impala - The Less I Know the Better | unverified | True | True | False | — | 30000 | — | — | — |
| Mac DeMarco - Chamber of Reflection | full | True | True | False | False | 30000 | original | ['Captured Tracks'] | indie |
| Khruangbin - Time (You and I) | not_found | None | None | None | — | None | — | — | — |
| Кино - Группа крови | truncated | True | True | False | False | 30000 | original | ['Наследники В. Цоя & Г. Гурьянова'] | rusrock |
| ДДТ - Что такое осень | unverified | True | True | False | — | 30000 | — | — | — |
| Земфира - Искала | unverified | True | True | False | — | 30000 | — | — | — |
| Мумий Тролль - Владивосток 2000 | unverified | True | True | False | — | 30000 | — | — | — |
| Сплин - Выхода нет | unverified | True | True | False | — | 30000 | — | — | — |
| Noize MC - Вселенная бесконечна? | full | True | True | False | False | 30000 | original | ['Noize MC'] | rusrap |
| Oxxxymiron - Город под подошвой | unverified | True | True | False | — | 30000 | — | — | — |
| Shortparis - Страшно | full | True | True | False | False | 30000 | original | ['Shortparis'] | local-indie |
| IC3PEAK - Dead but Pretty | full | True | True | False | False | 30000 | original | ['IC3PEAK'] | local-indie |
| Molchat Doma - Sudno | unverified | None | None | None | — | None | — | — | — |
| Kedr Livanskiy - Ariadna | unverified | True | True | False | — | 30000 | — | — | — |
| The Avalanches - Frontier Psychiatrist | full | True | True | False | False | 30000 | original | [] | alternative |
| Aphex Twin - Xtal | full | True | True | False | False | 30000 | original | ['R&S'] | idmgenre |
| Boards of Canada - Dayvan Cowboy | full | True | True | False | False | 30000 | original | ['Polydor Ltd. (UK)'] | soundtrack |
| Massive Attack - Teardrop | full | True | True | False | False | 30000 | original | ['Virgin'] | triphopgenre |
| Portishead - Roads | full | True | True | False | False | 30000 | original | ['Island Records'] | triphopgenre |
| Everything But The Girl - Missing (Todd Terry Club Mix) | not_found | None | None | None | — | None | — | — | — |
| Moby - Go (Woodtick Mix) | not_found | None | None | None | — | None | — | — | — |
| The Cure - A Forest (Tree Mix) | unverified | None | None | None | — | None | — | — | — |
| New Order - Blue Monday '88 | other_version | True | True | False | False | 30000 | remix | ['Rhino UK', 'Warner Music UK'] | pop |
| Massive Attack - Unfinished Sympathy (Perfecto Mix) | not_found | None | None | None | — | None | — | — | — |

## Truncated / other_version: флаги и причина

| Трек | Статус | Разница с эталоном, с | Флаги API | Связь с причиной |
| --- | --- | ---: | --- | --- |
| Lady Gaga - Bad Romance | truncated | 32.81 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | нет явного preview-флага; причины API не сообщает |
| Queen - Bohemian Rhapsody | other_version | 1.62 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | да: метаданные указывают на другую версию |
| David Bowie - Heroes | other_version | 0.78 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | да: метаданные указывают на другую версию |
| Daft Punk - One More Time | other_version | 0.03 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | да: метаданные указывают на другую версию |
| The Beatles - Come Together | other_version | 0.76 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | да: метаданные указывают на другую версию |
| ABBA - Gimme! Gimme! Gimme! | truncated | 68.05 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | нет явного preview-флага; причины API не сообщает |
| Car Seat Headrest - Drunk Drivers/Killer Whales | other_version | 4.11 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | длительность/версия отличается, availability-флаги сами по себе не объясняют |
| Кино - Группа крови | truncated | 85.27 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | нет явного preview-флага; причины API не сообщает |
| New Order - Blue Monday '88 | other_version | 0.05 | available=True, available_for_premium_users=True, available_full_without_permission=False, api_preview=False, preview_duration_ms=30000 | длительность/версия отличается, availability-флаги сами по себе не объясняют |

## Фактическая длительность против внутреннего duration_ms

Внутренний duration_ms — длительность записи в каталоге Яндекс Музыки, не внешний эталон. `direction` сравнивает файл с iTunes-эталоном; signed delta = файл − эталон. Для unverified фактический полный файл не получен/не проверен, поэтому длительность не подменяется метаданными.

| Трек | Исходный статус | Нормализовано | Файл, с | Внутреннее, с | Файл − внутреннее, с | Файл vs iTunes | Направление vs iTunes | Размер, байт | Битрейт, бит/с |
| --- | --- | --- | ---: | ---: | ---: | ---: | --- | ---: | ---: |
| Lady Gaga - Bad Romance | truncated | equivalent_version | 261.695 | 261.640 | 0.055 | -32.809 | shorter | 6280672 | 192000 |
| Rihanna - Umbrella | unverified | unverified | — | 276.000 | — | — | not_comparable | — | — |
| Beyonce - Crazy in Love | unverified | unverified | — | — | — | — | not_comparable | — | — |
| ABBA - Gimme! Gimme! Gimme! | truncated | equivalent_version | 341.499 | 341.460 | 0.039 | 68.046 | longer | 8195970 | 192000 |
| Tame Impala - The Less I Know the Better | unverified | unverified | — | 216.320 | — | — | not_comparable | — | — |
| Кино - Группа крови | truncated | equivalent_version | 235.154 | 235.100 | 0.054 | 85.274 | longer | 5643702 | 192000 |
| ДДТ - Что такое осень | unverified | unverified | — | 297.700 | — | — | not_comparable | — | — |
| Земфира - Искала | unverified | unverified | — | 214.000 | — | — | not_comparable | — | — |
| Мумий Тролль - Владивосток 2000 | unverified | unverified | — | 160.570 | — | — | not_comparable | — | — |
| Сплин - Выхода нет | unverified | unverified | — | 227.650 | — | — | not_comparable | — | — |
| Oxxxymiron - Город под подошвой | unverified | unverified | — | 246.500 | — | — | not_comparable | — | — |
| Molchat Doma - Sudno | unverified | unverified | — | — | — | — | not_comparable | — | — |
| Kedr Livanskiy - Ariadna | unverified | unverified | — | 330.410 | — | — | not_comparable | — | — |
| The Cure - A Forest (Tree Mix) | unverified | unverified | — | — | — | — | not_comparable | — | — |
