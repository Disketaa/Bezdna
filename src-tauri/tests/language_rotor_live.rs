//! Opt in with `cargo test --test language_rotor_live -- --ignored --nocapture`.
//! Creating sessions may change the account's last wave. No settings or feedback
//! are sent, and neither credentials nor lyrics are written or printed.
use bezdna_lib::recommendations::language::{
    LanguageLookup, LanguageRequest, LanguageStatus, LookupFailure, LookupOutcome, LrclibClient,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

const API: &str = "https://api.music.yandex.net";
const QUEUE_REQUESTS: usize = 4;
const SAMPLE: usize = 25;
const MAX_LOOKUPS: usize = 160;

fn numeric_id(value: &Value) -> Option<String> {
    let id = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

async fn request(
    client: &reqwest::Client,
    token: &str,
    path: &str,
    body: Option<Value>,
    query: Option<&[(&str, &str)]>,
) -> Result<Value, String> {
    let mut req = if let Some(body) = body {
        client.post(format!("{API}{path}")).json(&body)
    } else {
        client.get(format!("{API}{path}"))
    };
    if let Some(query) = query {
        req = req.query(query);
    }
    let response = req
        .header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"))
        .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "timeout"
            } else {
                "network error"
            }
            .to_owned()
        })?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let value: Value = response
        .json()
        .await
        .map_err(|_| "invalid JSON".to_owned())?;
    value
        .get("result")
        .cloned()
        .ok_or_else(|| "missing result".to_owned())
}

#[derive(Clone)]
struct Candidate {
    id: String,
    artist: String,
    title: String,
    duration: Option<u64>,
    artists: Vec<String>,
    genre: Option<String>,
}

#[derive(Default)]
struct Run {
    session: Option<String>,
    candidates: Vec<Candidate>,
    seen: HashSet<String>,
    raw: usize,
    ineligible: usize,
    requests: usize,
    latency_ms: u128,
    stopped: bool,
}

fn collect(result: &Value, run: &mut Run) {
    for item in result["sequence"].as_array().into_iter().flatten() {
        run.raw += 1;
        let track = &item["track"];
        let id = numeric_id(&track["id"]);
        let title = track["title"].as_str().unwrap_or("").trim();
        let artist = track["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["name"].as_str())
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let artists: Vec<_> = track["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| numeric_id(&a["id"]))
            .collect();
        if track["available"].as_bool() != Some(true)
            || id.is_none()
            || title.is_empty()
            || artist.is_empty()
        {
            run.ineligible += 1;
            continue;
        }
        let id = id.unwrap();
        if run.seen.insert(id.clone()) {
            let genre = track["genre"]
                .as_str()
                .or_else(|| {
                    track["albums"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find_map(|a| a["genre"].as_str())
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            run.candidates.push(Candidate {
                id,
                artist,
                title: title.to_owned(),
                duration: track["durationMs"].as_u64(),
                artists,
                genre,
            });
        }
    }
}

fn accepted(result: &Value) -> String {
    // Print only seed strings, never arbitrary server response fields.
    match result["acceptedSeeds"].as_array() {
        Some(seeds) => format!(
            "{:?}",
            seeds
                .iter()
                .map(|seed| {
                    let safe = |s: &str| {
                        s.len() <= 100
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b":-_".contains(&b))
                    };
                    match seed {
                        Value::String(s) if safe(s) => s.clone(),
                        Value::Object(object) => format!(
                            "object:{:?}",
                            object
                                .iter()
                                .filter_map(|(k, v)| {
                                    if !["type", "id", "value", "seed", "name"]
                                        .contains(&k.as_str())
                                    {
                                        return None;
                                    }
                                    let value = v
                                        .as_str()
                                        .filter(|s| safe(s))
                                        .map(str::to_owned)
                                        .or_else(|| numeric_id(v))
                                        .unwrap_or_else(|| "<non-scalar>".to_owned());
                                    Some((k, value))
                                })
                                .collect::<BTreeMap<_, _>>()
                        ),
                        _ => "<unsupported>".to_owned(),
                    }
                })
                .collect::<Vec<_>>()
        ),
        None => "missing_or_non_array".to_owned(),
    }
}

fn category(status: &str, anchor_language: &str) -> &'static str {
    match status.strip_prefix("known:") {
        Some("unknown") => "unresolved",
        Some(language) if language == anchor_language => "compatible",
        Some(_) => "mismatch",
        None if status == "instrumental" => "instrumental",
        None => "unresolved",
    }
}

#[test]
fn non_russian_is_not_english_evidence() {
    assert_eq!(category("known:eng", "eng"), "compatible");
    assert_eq!(category("known:fra", "eng"), "mismatch");
    assert_eq!(category("known:rus", "rus"), "compatible");
    assert_eq!(category("unresolved:NoMatch", "rus"), "unresolved");
}

#[tokio::test]
#[ignore = "live requests create Rotor sessions and may change last wave"]
async fn rotor_language_feasibility() {
    let token = keyring::Entry::new("bezdna", "yandex-music")
        .and_then(|e| e.get_password())
        .expect("Yandex token unavailable in keyring");
    assert!(!token.trim().is_empty(), "Yandex token is empty");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Yandex-Music-API")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
        .expect("HTTP client unavailable");
    let lrclib = LrclibClient::new();
    println!("WARNING last wave may change; incognito is not proven. No settings or feedback. Budget per variant: 1 session + {QUEUE_REQUESTS} continuations; LRCLIB maximum {MAX_LOOKUPS}, 1 second between lookups. Accepted seeds alone do not establish isolation or effect.");
    let search = request(
        &client,
        &token,
        "/search",
        None,
        Some(&[
            ("text", "The Beatles Yesterday"),
            ("type", "track"),
            ("page", "0"),
        ]),
    )
    .await;
    let english = match search {
        Ok(v) => v["tracks"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| {
                t["title"]
                    .as_str()
                    .map(|s| s.eq_ignore_ascii_case("Yesterday"))
                    == Some(true)
                    && t["artists"].as_array().into_iter().flatten().any(|a| {
                        a["name"]
                            .as_str()
                            .map(|s| s.eq_ignore_ascii_case("The Beatles"))
                            == Some(true)
                    })
            })
            .and_then(|t| numeric_id(&t["id"])),
        Err(e) => {
            println!("english_search_failure={e}");
            if e == "HTTP 429" {
                return;
            }
            None
        }
    };
    println!(
        "english_anchor_search_id={}",
        english.as_deref().unwrap_or("unresolved")
    );
    let mut pairs = vec![
        ("track_85676627", "track:85676627".to_owned(), "russian"),
        ("track_24769676", "track:24769676".to_owned(), "russian"),
    ];
    if let Some(id) = english {
        pairs.push(("english_anchor", format!("track:{id}"), "not-russian"));
    }
    pairs.push(("artist_9617142", "artist:9617142".to_owned(), "russian"));
    let mut cache = HashMap::<String, String>::new();
    let mut lookups = 0usize;
    let mut rate_limited = false;
    for (name, seed, language) in pairs {
        let mut runs = [Run::default(), Run::default()];
        // Create both sessions before continuing either, then alternate continuations.
        for (i, run) in runs.iter_mut().enumerate() {
            let label = if i == 0 { "baseline" } else { "constrained" };
            let mut seeds = vec![seed.clone()];
            if i == 1 {
                seeds.push(format!("settingLanguage:{language}"));
            }
            let start = Instant::now();
            run.requests += 1;
            let result = request(
                &client,
                &token,
                "/rotor/session/new",
                Some(json!({"seeds": seeds, "includeWaveModel": true, "incognito": true})),
                None,
            )
            .await;
            run.latency_ms += start.elapsed().as_millis();
            match result {
                Ok(v) => {
                    println!(
                        "{name} {label} create requested={seeds:?} acceptedSeeds={}",
                        accepted(&v)
                    );
                    run.session = v["radioSessionId"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                        })
                        .map(str::to_owned);
                    collect(&v, run);
                    if run.session.is_none() {
                        println!("{name} {label} invalid_session_id");
                        run.stopped = true;
                    }
                }
                Err(e) => {
                    println!("{name} {label} create_error={e}");
                    run.stopped = true;
                    if e == "HTTP 429" {
                        rate_limited = true;
                        break;
                    }
                }
            }
        }
        if !rate_limited {
            for round in 1..=QUEUE_REQUESTS {
                for (i, run) in runs.iter_mut().enumerate() {
                    if run.stopped {
                        continue;
                    }
                    let label = if i == 0 { "baseline" } else { "constrained" };
                    let queue: Vec<_> = run.candidates.iter().map(|c| c.id.clone()).collect();
                    let path = format!("/rotor/session/{}/tracks", run.session.as_deref().unwrap());
                    let start = Instant::now();
                    run.requests += 1;
                    let result =
                        request(&client, &token, &path, Some(json!({"queue": queue})), None).await;
                    run.latency_ms += start.elapsed().as_millis();
                    match result {
                        Ok(v) => {
                            let before = run.candidates.len();
                            let terminated = v["unknownSession"].as_bool() == Some(true)
                                || v["terminated"].as_bool() == Some(true);
                            collect(&v, run);
                            println!("{name} {label} continuation={round} acceptedSeeds={} raw={} new_eligible_unique={} terminated_or_unknown={terminated}", accepted(&v), v["sequence"].as_array().map_or(0, Vec::len), run.candidates.len() - before);
                            if terminated {
                                run.stopped = true;
                            }
                        }
                        Err(e) => {
                            println!("{name} {label} continuation={round} error={e}");
                            run.stopped = true;
                            if e == "HTTP 429" {
                                rate_limited = true;
                                break;
                            }
                        }
                    }
                }
                if rate_limited {
                    break;
                }
            }
        }
        for (i, run) in runs.iter().enumerate() {
            let label = if i == 0 { "baseline" } else { "constrained" };
            let artist_ids: HashSet<_> = run
                .candidates
                .iter()
                .flat_map(|c| c.artists.iter())
                .collect();
            let missing_artist_ids = run
                .candidates
                .iter()
                .filter(|c| c.artists.is_empty())
                .count();
            let mut genres = BTreeMap::<String, usize>::new();
            for c in &run.candidates {
                *genres
                    .entry(c.genre.clone().unwrap_or_else(|| "unknown".to_owned()))
                    .or_default() += 1;
            }
            println!("{name} {label} retrieval_http_count={} retrieval_latency_ms={} raw={} ineligible={} eligible_unique={} artist_id_diversity={} missing_artist_ids={} genres={genres:?} genre_relevance=unassessed_no_seed_genre_reference", run.requests, run.latency_ms, run.raw, run.ineligible, run.candidates.len(), artist_ids.len(), missing_artist_ids);
            let mut counts = BTreeMap::<String, usize>::new();
            for candidate in run.candidates.iter().take(SAMPLE) {
                let status = if let Some(v) = cache.get(&candidate.id) {
                    v.clone()
                } else if lookups >= MAX_LOOKUPS || rate_limited {
                    "unresolved:budget_or_rate_limit".to_owned()
                } else {
                    lookups += 1;
                    let result = lrclib
                        .lookup(&LanguageRequest::new(
                            &candidate.artist,
                            &candidate.title,
                            candidate.duration,
                        ))
                        .await;
                    let v = match result {
                        Ok(LookupOutcome::Resolved(h))
                            if h.status == LanguageStatus::Instrumental =>
                        {
                            "instrumental".to_owned()
                        }
                        Ok(LookupOutcome::Resolved(h)) if h.status == LanguageStatus::Known => {
                            format!("known:{}", h.language.as_deref().unwrap_or("unknown"))
                        }
                        Ok(LookupOutcome::Resolved(_)) => "unresolved:unknown".to_owned(),
                        Ok(LookupOutcome::Unresolved(r)) => format!("unresolved:{r:?}"),
                        Err(e) => {
                            if matches!(e, LookupFailure::RateLimited { .. }) {
                                rate_limited = true;
                            }
                            format!("unresolved:error:{e:?}")
                        }
                    };
                    cache.insert(candidate.id.clone(), v.clone());
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    v
                };
                let category = category(&status, if language == "russian" { "rus" } else { "eng" });
                *counts.entry(category.to_owned()).or_default() += 1;
                println!("{name} {label} candidate id={} artist={:?} title={:?} artist_ids={:?} genre={} lrclib={} category={category}", candidate.id, candidate.artist, candidate.title, candidate.artists, candidate.genre.as_deref().unwrap_or("unknown"), status);
            }
            println!("{name} {label} lrclib_sample_counts={counts:?}");
        }
        if rate_limited {
            break;
        }
    }
    println!("lrclib_lookup_attempts={lookups} rate_limited={rate_limited}; classifications are LRCLIB-derived, not independently verified; continuation behavior is observational, not proof of isolation.");
}
