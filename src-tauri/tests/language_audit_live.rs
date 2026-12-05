//! Opt-in, sequential live LRCLIB audit over the existing candidate pools.
//!
//! Run with: cargo test --test language_audit_live -- --ignored --nocapture
//! This intentionally makes one actual lookup per CSV row (including repeated
//! tracks in different pools), so request counts are transparent per anchor.
//! Candidate durations are fetched anonymously from public Yandex track metadata.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bezdna_lib::recommendations::language::{
    LanguageLookup, LanguageRequest, LanguageStatus, LookupFailure, LookupOutcome, LrclibClient,
};

const AUDIT_CSV: &str = "../bench/language-audit-candidates-2026-12-04.csv";
const RUN_BUDGET: Duration = Duration::from_secs(180);
const YANDEX_BUDGET: Duration = Duration::from_secs(45);
const SCENARIOS: [&str; 8] = [
    "NoMatch",
    "AmbiguousMatch",
    "NoLyrics",
    "LowConfidence",
    "TemporaryError",
    "Known",
    "Instrumental",
    "Compatible",
];

#[derive(Clone, Copy)]
enum Baseline {
    Vocal(&'static str),
    InstrumentalAnchor,
}

impl Baseline {
    fn for_anchor(anchor: &str) -> Self {
        if anchor.starts_with("Claude Debussy") {
            Self::InstrumentalAnchor
        } else if anchor.starts_with("Billie Eilish") {
            Self::Vocal("eng")
        } else if anchor.starts_with("ooes") || anchor.starts_with("Иван Дорн") {
            Self::Vocal("rus")
        } else {
            panic!("no fixed audit baseline for anchor {anchor:?}");
        }
    }

    fn policy_label(self) -> &'static str {
        match self {
            Self::Vocal(_) => {
                "known language matching fixed anchor OR instrumental; unknown excluded"
            }
            Self::InstrumentalAnchor => "resolved Known or Instrumental only; Unknown excluded",
        }
    }
}

#[derive(Debug)]
struct Candidate {
    run: String,
    anchor: String,
    provider_id: String,
    artist: String,
    title: String,
}

#[derive(Debug)]
struct YandexTrack {
    id: String,
    title: String,
    duration_ms: u64,
}

struct Counts {
    rows: usize,
    requests: usize,
    known: usize,
    instrumental: usize,
    unknown: usize,
    unresolved: usize,
    failures: usize,
    timed_out: usize,
    duration_missing: usize,
    compatible: usize,
    alternative_requests: usize,
    alternative_http: BTreeMap<String, usize>,
    alternative_identity_verified: usize,
    scenarios: BTreeMap<String, usize>,
    outcome_details: BTreeMap<String, usize>,
}

impl Default for Counts {
    fn default() -> Self {
        Self {
            rows: 0,
            requests: 0,
            known: 0,
            instrumental: 0,
            unknown: 0,
            unresolved: 0,
            failures: 0,
            timed_out: 0,
            duration_missing: 0,
            compatible: 0,
            alternative_requests: 0,
            alternative_http: BTreeMap::new(),
            alternative_identity_verified: 0,
            scenarios: SCENARIOS
                .into_iter()
                .map(|name| (name.to_owned(), 0))
                .collect(),
            outcome_details: BTreeMap::new(),
        }
    }
}

fn load_candidates() -> Vec<Candidate> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(AUDIT_CSV);
    let contents = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read audit CSV {}: {error}", path.display()));
    let mut lines = contents.lines();
    let header: Vec<_> = lines.next().expect("CSV header").split(';').collect();
    let column = |name: &str| {
        header
            .iter()
            .position(|field| *field == name)
            .unwrap_or_else(|| panic!("missing CSV column {name}"))
    };
    let (run_col, anchor_col, id_col, artist_col, title_col) = (
        column("run"),
        column("anchor"),
        column("provider_track_id"),
        column("artist"),
        column("title"),
    );

    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let fields: Vec<_> = line.split(';').collect();
            assert_eq!(
                fields.len(),
                header.len(),
                "malformed semicolon CSV row: {line}"
            );
            Candidate {
                run: fields[run_col].to_owned(),
                anchor: fields[anchor_col].to_owned(),
                provider_id: fields[id_col]
                    .strip_prefix("ym:")
                    .unwrap_or(fields[id_col])
                    .to_owned(),
                artist: fields[artist_col].to_owned(),
                title: fields[title_col].to_owned(),
            }
        })
        .collect()
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn tracks_from_yandex(value: &serde_json::Value) -> Vec<YandexTrack> {
    let result = &value["result"];
    let tracks = result
        .as_array()
        .or_else(|| result["tracks"].as_array())
        .or_else(|| result["items"].as_array());
    tracks
        .into_iter()
        .flatten()
        .filter_map(|track| {
            let id = track["id"]
                .as_i64()
                .map(|id| id.to_string())
                .or_else(|| track["id"].as_str().map(str::to_owned))?;
            Some(YandexTrack {
                id,
                title: track["title"].as_str()?.to_owned(),
                duration_ms: track["durationMs"].as_u64()?,
            })
        })
        .collect()
}

async fn fetch_yandex_durations(
    candidates: &[Candidate],
) -> (BTreeMap<String, YandexTrack>, usize) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .expect("reqwest client");
    let ids: Vec<_> = candidates
        .iter()
        .map(|candidate| candidate.provider_id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut tracks = BTreeMap::new();
    let mut requests = 0;
    let started = Instant::now();

    // Try the public batch endpoint first, then individually fetch only IDs
    // absent from a successful/partial response.
    let batch_url = format!("https://api.music.yandex.net/tracks/{}", ids.join(","));
    requests += 1;
    let remaining = YANDEX_BUDGET.saturating_sub(started.elapsed());
    if let Ok(Ok(response)) = tokio::time::timeout(
        remaining.min(Duration::from_secs(12)),
        client.get(&batch_url).send(),
    )
    .await
    {
        if response.status().is_success() {
            if let Ok(body) = response.json::<serde_json::Value>().await {
                for track in tracks_from_yandex(&body) {
                    if ids.binary_search(&track.id).is_ok() {
                        tracks.insert(track.id.clone(), track);
                    }
                }
            }
        }
    }
    for id in &ids {
        if tracks.contains_key(id) {
            continue;
        }
        let remaining = YANDEX_BUDGET.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        requests += 1;
        let url = format!("https://api.music.yandex.net/tracks/{id}");
        if let Ok(Ok(response)) = tokio::time::timeout(
            remaining.min(Duration::from_secs(5)),
            client.get(url).send(),
        )
        .await
        {
            if response.status().is_success() {
                if let Ok(body) = response.json::<serde_json::Value>().await {
                    for track in tracks_from_yandex(&body) {
                        if track.id == *id {
                            tracks.insert(track.id.clone(), track);
                        }
                    }
                }
            }
        }
    }
    (tracks, requests)
}

fn verified_duration(candidate: &Candidate, tracks: &BTreeMap<String, YandexTrack>) -> Option<u64> {
    let track = tracks.get(&candidate.provider_id)?;
    (normalized(&track.id) == normalized(&candidate.provider_id)
        && normalized(&track.title) == normalized(&candidate.title))
    .then_some(track.duration_ms)
}

async fn exact_alternative_get(artist: &str, title: &str, duration_ms: u64) -> (String, bool) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .expect("reqwest client");
    let duration_secs = duration_ms as f64 / 1000.0;
    match client
        .get("https://lrclib.net/api/get")
        .query(&[("artist_name", artist), ("track_name", title)])
        .query(&[("duration", duration_secs)])
        .send()
        .await
    {
        Err(error) => (format!("request_error:{error}"), false),
        Ok(response) => {
            let status = response.status();
            let status_label = status.as_u16().to_string();
            if !status.is_success() {
                return (status_label, false);
            }
            let Ok(body) = response.json::<serde_json::Value>().await else {
                return (format!("{status_label}:invalid_json"), false);
            };
            let found_artist = body["artistName"].as_str().unwrap_or_default();
            let found_title = body["trackName"].as_str().unwrap_or_default();
            let found_duration = body["duration"]
                .as_f64()
                .map(|seconds| (seconds * 1000.0).round() as u64);
            // Conservative metadata identity check only; no language is inferred
            // and this deliberately does not claim to invoke the private matcher.
            let verified = normalized(found_artist) == normalized(artist)
                && normalized(found_title) == normalized(title)
                && found_duration.is_some_and(|found| found.abs_diff(duration_ms) <= 5_000);
            (
                format!(
                    "{status_label}:identity_{}",
                    if verified { "verified" } else { "unverified" }
                ),
                verified,
            )
        }
    }
}

fn record_typed_scenario(counts: &mut Counts, detail: &str) {
    let normalized = detail.to_ascii_lowercase();
    for scenario in [
        "NoMatch",
        "AmbiguousMatch",
        "NoLyrics",
        "LowConfidence",
        "TemporaryError",
    ] {
        if normalized.contains(&scenario.to_ascii_lowercase()) {
            *counts
                .scenarios
                .get_mut(scenario)
                .expect("zero-filled scenario") += 1;
        }
    }
}

fn add_outcome(counts: &mut Counts, outcome: &LookupOutcome, baseline: Baseline) {
    // Keep typed result names as their Debug representation in the report,
    // rather than inferring NoMatch/AmbiguousMatch from HTTP status or text.
    let detail = format!("{outcome:?}");
    record_typed_scenario(counts, &detail);
    *counts.outcome_details.entry(detail).or_default() += 1;
    match outcome {
        LookupOutcome::Resolved(hint) => {
            match hint.status {
                LanguageStatus::Known => {
                    counts.known += 1;
                    *counts.scenarios.get_mut("Known").unwrap() += 1;
                }
                LanguageStatus::Instrumental => {
                    counts.instrumental += 1;
                    *counts.scenarios.get_mut("Instrumental").unwrap() += 1;
                }
                LanguageStatus::Unknown => counts.unknown += 1,
            }
            let compatible = match baseline {
                Baseline::Vocal(expected) => match hint.status {
                    LanguageStatus::Known => hint.language.as_deref() == Some(expected),
                    LanguageStatus::Instrumental => true,
                    LanguageStatus::Unknown => false,
                },
                Baseline::InstrumentalAnchor => matches!(
                    hint.status,
                    LanguageStatus::Known | LanguageStatus::Instrumental
                ),
            };
            if compatible {
                counts.compatible += 1;
                *counts.scenarios.get_mut("Compatible").unwrap() += 1;
            }
        }
        LookupOutcome::Unresolved(_) => counts.unresolved += 1,
    }
}

fn add_failure(counts: &mut Counts, failure: &LookupFailure) {
    let detail = format!("failure:{failure:?}");
    record_typed_scenario(counts, &detail);
    if matches!(
        failure,
        LookupFailure::RateLimited { .. } | LookupFailure::Timeout | LookupFailure::Temporary
    ) {
        *counts.scenarios.get_mut("TemporaryError").unwrap() += 1;
    }
    *counts.outcome_details.entry(detail).or_default() += 1;
    counts.failures += 1;
}

fn report(label: &str, counts: &Counts, missing_duration_rows: usize, elapsed: Duration) {
    let mut result = serde_json::json!({
        "scope": label,
        "rows": counts.rows,
        "actual_search_requests": counts.requests,
        "actual_alternative_get_requests": counts.alternative_requests,
        "alternative_get_http_and_identity": counts.alternative_http,
        "alternative_get_identity_verified": counts.alternative_identity_verified,
        "unknown_not_compatible": counts.unknown,
        "unresolved": counts.unresolved,
        "failures": counts.failures,
        "timed_out": counts.timed_out,
        "duration_missing": missing_duration_rows,
        "lrclib_requests_per_compatible": if counts.compatible == 0 { None } else { Some((counts.requests + counts.alternative_requests) as f64 / counts.compatible as f64) },
        "elapsed_ms": elapsed.as_millis(),
        "typed_outcomes": counts.outcome_details,
    });
    let fields = result.as_object_mut().expect("JSON report object");
    for (scenario, count) in &counts.scenarios {
        fields.insert(scenario.clone(), serde_json::json!(count));
    }
    println!("{result}");
}

#[tokio::test]
#[ignore = "makes sequential public LRCLIB requests; opt in explicitly"]
async fn live_language_audit_candidate_pools() {
    let candidates = load_candidates();
    let started = Instant::now();
    let (yandex_tracks, yandex_requests) = fetch_yandex_durations(&candidates).await;
    let client = LrclibClient::new();
    let mut by_anchor: BTreeMap<String, Counts> = BTreeMap::new();
    let mut total = Counts::default();
    let mut completed = 0usize;

    for candidate in &candidates {
        let remaining = RUN_BUDGET.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let anchor_key = format!("run {}: {}", candidate.run, candidate.anchor);
        let anchor = by_anchor.entry(anchor_key).or_default();
        let baseline = Baseline::for_anchor(&candidate.anchor);
        anchor.rows += 1;
        total.rows += 1;
        let duration_ms = verified_duration(candidate, &yandex_tracks);
        if duration_ms.is_none() {
            anchor.duration_missing += 1;
            total.duration_missing += 1;
        }
        let request = LanguageRequest::new(&candidate.artist, &candidate.title, duration_ms);
        anchor.requests += 1;
        total.requests += 1;
        match tokio::time::timeout(
            remaining.min(Duration::from_secs(22)),
            client.lookup(&request),
        )
        .await
        {
            Ok(Ok(outcome)) => {
                println!(
                    "{}",
                    serde_json::json!({"scope":"row", "run":candidate.run,
                    "id":candidate.provider_id, "artist":candidate.artist, "title":candidate.title,
                    "duration_ms":duration_ms, "outcome":format!("{outcome:?}")})
                );
                let alternative_remaining = RUN_BUDGET.saturating_sub(started.elapsed());
                if duration_ms.is_some()
                    && is_typed_no_match(&outcome)
                    && !alternative_remaining.is_zero()
                {
                    anchor.alternative_requests += 1;
                    total.alternative_requests += 1;
                    let call = exact_alternative_get(
                        &candidate.artist,
                        &candidate.title,
                        duration_ms.expect("guarded independently verified duration"),
                    );
                    let (result, verified) = match tokio::time::timeout(
                        alternative_remaining.min(Duration::from_secs(12)),
                        call,
                    )
                    .await
                    {
                        Ok(result) => result,
                        Err(_) => ("request_timeout".to_owned(), false),
                    };
                    *anchor.alternative_http.entry(result.clone()).or_default() += 1;
                    *total.alternative_http.entry(result).or_default() += 1;
                    if verified {
                        anchor.alternative_identity_verified += 1;
                        total.alternative_identity_verified += 1;
                    }
                }
                add_outcome(anchor, &outcome, baseline);
                add_outcome(&mut total, &outcome, baseline);
            }
            Ok(Err(failure)) => {
                println!(
                    "{}",
                    serde_json::json!({"scope":"row", "run":candidate.run,
                    "id":candidate.provider_id, "artist":candidate.artist, "title":candidate.title,
                    "duration_ms":duration_ms, "failure":format!("{failure:?}")})
                );
                add_failure(anchor, &failure);
                add_failure(&mut total, &failure);
                if let LookupFailure::RateLimited { retry_after_secs } = failure {
                    let delay = Duration::from_secs(retry_after_secs.unwrap_or(30).max(1));
                    let remaining = RUN_BUDGET.saturating_sub(started.elapsed());
                    tokio::time::sleep(delay.min(remaining)).await;
                }
            }
            Err(_) => {
                println!(
                    "{}",
                    serde_json::json!({"scope":"row", "run":candidate.run,
                    "id":candidate.provider_id, "artist":candidate.artist, "title":candidate.title,
                    "duration_ms":duration_ms, "failure":"request_timeout"})
                );
                anchor.timed_out += 1;
                total.timed_out += 1;
                *anchor
                    .outcome_details
                    .entry("request_timeout".to_owned())
                    .or_default() += 1;
                *total
                    .outcome_details
                    .entry("request_timeout".to_owned())
                    .or_default() += 1;
            }
        }
        completed += 1;
    }

    let elapsed = started.elapsed();
    let missing_duration_rows = total.duration_missing;
    for (anchor, counts) in &by_anchor {
        let baseline =
            Baseline::for_anchor(anchor.split_once(": ").map_or(anchor, |(_, name)| name));
        report(anchor, counts, counts.duration_missing, elapsed);
        println!(
            "{}",
            serde_json::json!({"scope": anchor, "compatibility_policy": baseline.policy_label()})
        );
    }
    report("TOTAL", &total, missing_duration_rows, elapsed);
    println!(
        "{}",
        serde_json::json!({
            "scope": "method",
            "csv_rows": candidates.len(),
            "completed_rows": completed,
            "yandex_metadata_requests": yandex_requests,
            "yandex_unique_candidate_ids": candidates.iter().map(|candidate| &candidate.provider_id).collect::<std::collections::BTreeSet<_>>().len(),
            "independently_verified_duration_rows": completed - missing_duration_rows,
            "duration_validation": "public Yandex ID and normalized title must match CSV",
            "alternative_validation": "HTTP status plus exact normalized artist/title and duration delta <= 5000ms; not production matcher",
            "alternative_language_inferred": false,
            "production_matcher_used_for_alternative": false,
            "per_track_result_reuse": false,
            "requests_are_per_row": true,
            "identity_comparable_only_when_duration_verified": true,
            "exact_fallback_only_for_typed_no_match_with_verified_duration": true,
            "run_budget_seconds": RUN_BUDGET.as_secs(),
            "budget_exhausted": completed < candidates.len(),
        })
    );
}

fn is_typed_no_match(outcome: &LookupOutcome) -> bool {
    matches!(outcome, LookupOutcome::Unresolved(reason) if format!("{reason:?}") == "NoMatch")
}
