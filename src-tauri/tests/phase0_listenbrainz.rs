//! Phase 0: Live ListenBrainz + Labs + MusicBrainz + SoundCloud catalog coverage validation.
//!
//! Run with:
//!   cargo test --manifest-path src-tauri/Cargo.toml --test phase0_listenbrainz -- --ignored --nocapture

use std::time::{Duration, Instant};

use music_streamer_lib::config::Config;
use music_streamer_lib::http_pool::HttpPool;
use music_streamer_lib::recommendations::matching::score_track_match;
use music_streamer_lib::sources::soundcloud::SoundCloudSource;
use music_streamer_lib::sources::MusicSource;
use serde_json::Value;

const UA: &str = "MusicStreamer/0.1.0 (https://github.com/music-streamer)";

const PHASE0_GENRES: [&str; 8] = [
    "breakcore",
    "house",
    "ambient",
    "industrial ambient",
    "idm",
    "drum and bass",
    "dark ambient",
    "jungle",
];

#[test]
#[ignore]
fn phase0_validate_listenbrainz_and_soundcloud_coverage() {
    let config = Config::load();
    let proxy = config.proxy();
    let pool = HttpPool::new(proxy.as_deref()).expect("http pool");
    let client = pool.client();
    let sc = SoundCloudSource::from_pool(&pool);

    println!(
        "=== PHASE 0 COVERAGE & PLAYABILITY VALIDATION (proxy={}) ===",
        if proxy.is_some() {
            "configured"
        } else {
            "system/none"
        },
    );

    pool.runtime().block_on(async {
        let mut total_tested = 0usize;
        let mut total_matched = 0usize;
        let mut total_playable = 0usize;

        for genre in PHASE0_GENRES {
            let tag_url = format!(
                "https://api.listenbrainz.org/1/lb-radio/tags?tag={}&pop_begin=15&pop_end=100&count=25",
                urlencoding::encode(genre)
            );
            let t0 = Instant::now();
            let Ok(resp) = client
                .get(&tag_url)
                .header(reqwest::header::USER_AGENT, UA)
                .timeout(Duration::from_secs(15))
                .send()
                .await
            else {
                println!("[GENRE] {genre:<20} | LB request failed");
                continue;
            };
            let items: Vec<Value> = resp.json().await.unwrap_or_default();
            let mbids: Vec<String> = items
                .iter()
                .filter_map(|v| v["recording_mbid"].as_str().map(str::to_string))
                .collect();

            if mbids.is_empty() {
                println!("[GENRE] {genre:<20} | 0 recordings returned");
                continue;
            }

            let meta_url = format!(
                "https://api.listenbrainz.org/1/metadata/recording/?recording_mbids={}&inc=artist+tag+release",
                mbids.join(",")
            );
            let meta_val: Value = match client
                .get(&meta_url)
                .header(reqwest::header::USER_AGENT, UA)
                .timeout(Duration::from_secs(15))
                .send()
                .await
            {
                Ok(r) => r.json().await.unwrap_or(Value::Null),
                Err(_) => Value::Null,
            };

            let mut resolved_meta = Vec::new();
            if let Some(obj) = meta_val.as_object() {
                for mbid in &mbids {
                    if let Some(entry) = obj.get(mbid) {
                        let artist = entry["artist"]["name"].as_str().unwrap_or("").trim();
                        let title = entry["recording"]["name"].as_str().unwrap_or("").trim();
                        let len_ms = entry["recording"]["length"].as_u64();
                        if !artist.is_empty() && !title.is_empty() {
                            resolved_meta.push((artist.to_string(), title.to_string(), len_ms));
                        }
                    }
                }
            }

            let mut genre_tested = 0usize;
            let mut genre_matched = 0usize;
            let mut genre_playable = 0usize;
            let mut samples = Vec::new();

            for (artist, title, len_ms) in resolved_meta.iter().take(12) {
                genre_tested += 1;
                total_tested += 1;
                let query = format!("{artist} {title}");
                if let Ok(sc_results) = sc.search(&query, 10).await {
                    let mut scored: Vec<_> = sc_results
                        .iter()
                        .filter_map(|tr| {
                            score_track_match(artist, title, *len_ms, tr)
                                .filter(|&s| s >= 0.62)
                                .map(|s| (tr, s))
                        })
                        .collect();
                    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
                    if !scored.is_empty() {
                        genre_matched += 1;
                        total_matched += 1;
                        for (tr, conf) in scored.into_iter().take(3) {
                            if sc.resolve(&tr.id).await.is_ok() {
                                genre_playable += 1;
                                total_playable += 1;
                                if samples.len() < 2 {
                                    samples.push(format!("{artist} — {title} ({conf:.2})"));
                                }
                                break;
                            }
                        }
                    }
                }
            }

            println!(
                "[GENRE] {:<20} | lb={:>2} meta={:>2} ({:>4}ms) | matched={:>2}/{} | playable={:>2}/{} | {}",
                genre,
                mbids.len(),
                resolved_meta.len(),
                t0.elapsed().as_millis(),
                genre_matched,
                genre_tested,
                genre_playable,
                genre_tested,
                samples.join(" ; ")
            );
        }

        println!(
            "\n=== PHASE 0 SUMMARY (pop 15..100, top-3 fallback): matched {total_matched}/{total_tested} ({:.1}%), playable {total_playable}/{total_tested} ({:.1}%) ===",
            if total_tested > 0 { total_matched as f64 * 100.0 / total_tested as f64 } else { 0.0 },
            if total_tested > 0 { total_playable as f64 * 100.0 / total_tested as f64 } else { 0.0 }
        );
        assert!(total_playable > 0);
    });
}
