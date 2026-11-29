//! Live diagnostic: cargo test --manifest-path src-tauri/Cargo.toml --test streaming_diagnostic -- --ignored --nocapture
//!
//! YandexSource may make multiple internal requests per public call; their timing
//! cannot be controlled here without changing the production implementation.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use music_streamer_lib::config::Config;
use music_streamer_lib::http_pool::HttpPool;
use music_streamer_lib::sources::{yandex::YandexSource, MusicSource};
use serde_json::{json, Value};

const CHUNK: u64 = 1024 * 1024;
const MAX_SIZE: u64 = 100 * 1024 * 1024;

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn record(file: &mut File, mut value: Value) {
    value["timestamp_unix_ms"] = json!(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis());
    serde_json::to_writer(&mut *file, &value).expect("write diagnostic record");
    writeln!(file).expect("finish diagnostic record");
    file.flush().expect("flush diagnostic record");
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn yandex_streaming_diagnostic() {
    let results = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bench/results/results.jsonl");
    fs::create_dir_all(results.parent().unwrap()).expect("create results directory");
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(results)
        .expect("open diagnostic results");
    let source = YandexSource::new().expect("initialize source");
    let config = Config::load();
    let proxy = config.proxy();
    let pool = HttpPool::new(proxy.as_deref()).expect("initialize HTTP pool");
    let mut failures = 0;

    pool.runtime().block_on(async {
        for title in ["Lose Yourself", "Rap God", "Not Afraid"] {
            let started = Instant::now();
            // A limit of one prevents pagination in the usual successful case.
            let result = source.search(&format!("Eminem {title}"), 1).await;
            let elapsed = started.elapsed().as_millis();
            let track = match result {
                Ok(tracks) => tracks.into_iter().find(|track| {
                    track.title.eq_ignore_ascii_case(title)
                        && track.artist.split(',').any(|artist| artist.trim().eq_ignore_ascii_case("Eminem"))
                }),
                Err(_) => {
                    record(&mut log, json!({"track":title,"stage":"search","status":"error","duration_ms":elapsed}));
                    failures += 1;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }
            };
            record(&mut log, json!({"track":title,"stage":"search","status":if track.is_some() {"matched"} else {"no_exact_match"},"duration_ms":elapsed}));
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(track) = track else { failures += 1; continue };
            let started = Instant::now();
            let stream = source.resolve(&track.id).await;
            let elapsed = started.elapsed().as_millis();
            record(&mut log, json!({"track":title,"stage":"resolve","status":if stream.is_ok() {"ok"} else {"error"},"duration_ms":elapsed}));
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Ok(stream) = stream else { failures += 1; continue };

            let temp_path = std::env::temp_dir().join(format!("music-streamer-diagnostic-{}.tmp", uuid::Uuid::new_v4()));
            let mut output = match OpenOptions::new().write(true).create_new(true).open(&temp_path) {
                Ok(file) => file,
                Err(_) => {
                    record(&mut log, json!({"track":title,"stage":"download","status":"temp_file_error"}));
                    failures += 1;
                    continue;
                }
            };
            let temp = TemporaryFile(temp_path);
            let mut offset = 0u64;
            let mut complete = false;
            while offset < MAX_SIZE {
                let started = Instant::now();
                let end = offset + CHUNK - 1;
                let response = pool.client_for_url(&stream.url).get(&stream.url)
                    .header(reqwest::header::RANGE, format!("bytes={offset}-{end}"))
                    .send().await;
                let Ok(response) = response else {
                    record(&mut log, json!({"track":title,"stage":"chunk","status":"request_error","offset":offset,"duration_ms":started.elapsed().as_millis()}));
                    break;
                };
                let status = response.status().as_u16();
                let range = response.headers().get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("bytes "))
                    .and_then(|v| v.split_once('/'))
                    .and_then(|(range, total)| {
                        let (start, end) = range.split_once('-')?;
                        Some((start.parse::<u64>().ok()?, end.parse::<u64>().ok()?, total.parse::<u64>().ok()?))
                    });
                let valid = range.filter(|&(start, last, total)| status == 206 && start == offset && last >= start && last <= end && last < total && total <= MAX_SIZE);
                let Some((_, last, total)) = valid else {
                    record(&mut log, json!({"track":title,"stage":"chunk","status":"invalid_range","http_status":status,"offset":offset,"duration_ms":started.elapsed().as_millis()}));
                    break;
                };
                let mut response = response;
                let mut size = 0u64;
                let mut body_ok = true;
                loop {
                    match response.chunk().await {
                        Ok(Some(bytes)) if size + bytes.len() as u64 <= last - offset + 1 => {
                            size += bytes.len() as u64;
                            if output.write_all(&bytes).is_err() { body_ok = false; break; }
                        }
                        Ok(None) => break,
                        _ => { body_ok = false; break; }
                    }
                }
                body_ok &= size == last - offset + 1;
                record(&mut log, json!({"track":title,"stage":"chunk","status":if body_ok {"ok"} else {"body_error"},"http_status":status,"offset":offset,"size_bytes":size,"total_bytes":total,"duration_ms":started.elapsed().as_millis()}));
                if !body_ok { break; }
                offset += size;
                if offset == total { complete = true; break; }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            drop(output);
            let removed = fs::remove_file(&temp.0).is_ok();
            record(&mut log, json!({"track":title,"stage":"download","status":if complete {"ok"} else {"error"},"size_bytes":offset,"temp_removed":removed}));
            if !complete { failures += 1; }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
    assert_eq!(
        failures, 0,
        "diagnostic failed for {failures} track(s); see results.jsonl"
    );
}

// This is a network/constant-bitrate model, not audio-device playback. A single
// demand-paced trace is replayed against different initial buffer thresholds.
#[test]
#[ignore = "live real-time diagnostic; takes approximately the duration of three tracks"]
fn yandex_realtime_diagnostic() {
    let results = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bench/results/results.jsonl");
    fs::create_dir_all(results.parent().unwrap()).expect("create results directory");
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(results)
        .expect("open results");
    let source = YandexSource::new().expect("initialize source");
    let config = Config::load();
    let proxy = config.proxy();
    let pool = HttpPool::new(proxy.as_deref()).expect("initialize HTTP pool");
    let mut failures = 0;
    let run = uuid::Uuid::new_v4().to_string();
    pool.runtime().block_on(async {
        for title in ["Lose Yourself", "Rap God", "Not Afraid"] {
            let search_start = Instant::now();
            let search = source.search(&format!("Eminem {title}"), 1).await;
            record(&mut log, json!({"run":run,"track":title,"stage":"realtime_search","status":if search.is_ok() {"ok"} else {"error"},"duration_ms":search_start.elapsed().as_millis()}));
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(track) = search.ok().and_then(|tracks| tracks.into_iter().find(|t| t.title.eq_ignore_ascii_case(title) && t.artist.split(',').any(|a| a.trim().eq_ignore_ascii_case("Eminem")) && t.duration_ms > 0)) else {
                record(&mut log, json!({"run":run,"track":title,"stage":"realtime","status":"no_match"})); failures += 1; continue;
            };
            let started = Instant::now();
            let stream = source.resolve(&track.id).await;
            record(&mut log, json!({"run":run,"track":title,"stage":"realtime_resolve","status":if stream.is_ok() {"ok"} else {"error"},"duration_ms":started.elapsed().as_millis()}));
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Ok(stream) = stream else { failures += 1; continue; };
            let Ok(url) = url::Url::parse(&stream.url) else { failures += 1; continue; };
            let Some(host) = url.host_str() else { failures += 1; continue; };
            // Only the fixed endpoint is safe; all subsequent path components are signed.
            let path_kind = if url.path().starts_with("/get-mp3/") { "/get-mp3/[redacted]" } else { "[redacted]" };
            let started = Instant::now();
            let dns = tokio::net::lookup_host((host, 443)).await;
            let dns_ms = started.elapsed().as_millis();
            let started = Instant::now();
            let tcp_ok = match dns.ok().and_then(|mut addresses| addresses.next()) {
                Some(address) => matches!(tokio::time::timeout(Duration::from_secs(10), tokio::net::TcpStream::connect(address)).await, Ok(Ok(_))),
                None => false,
            };
            record(&mut log, json!({"run":run,"track":title,"stage":"endpoint","host":host,"path":path_kind,"dns_ms":dns_ms,"tcp_ms":started.elapsed().as_millis(),"tcp_ok":tcp_ok,"tls_ms":null,"note":"direct DNS/TCP; TLS timing unavailable; path redacted"}));
            let started = Instant::now();
            let probe = pool.client_for_url(&stream.url).get(&stream.url).header(reqwest::header::RANGE,"bytes=0-0").send().await;
            let ttfb = started.elapsed().as_millis();
            let total = probe.ok().and_then(|response| {
                if response.status().as_u16() != 206 { return None; }
                response.headers().get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?.split_once('/')?.1.parse::<u64>().ok()
            });
            record(&mut log, json!({"run":run,"track":title,"stage":"probe","ttfb_ms":ttfb,"total_bytes":total,"route":"HttpPool client_for_url; Yandex uses no_proxy"}));
            let Some(total) = total.filter(|&n| n > 0 && n <= MAX_SIZE) else { failures += 1; continue; };
            let seconds = track.duration_ms as f64 / 1000.0;
            let rate = total as f64 / seconds;
            let origin = Instant::now();
            let mut offset = 0u64;
            let mut arrivals: Vec<(f64, f64)> = Vec::new();
            while offset < total {
                // Approximate the application's 4 s PCM ring plus one compressed chunk.
                let demand = (offset as f64 / rate - 4.0).max(0.0);
                let elapsed = origin.elapsed().as_secs_f64();
                if demand > elapsed { tokio::time::sleep(Duration::from_secs_f64(demand - elapsed)).await; }
                let end = (offset + 512 * 1024 - 1).min(total - 1);
                let started = Instant::now();
                let response = pool.client_for_url(&stream.url).get(&stream.url).header(reqwest::header::RANGE, format!("bytes={offset}-{end}")).send().await;
                let first_byte_ms = started.elapsed().as_millis();
                let Ok(mut response) = response else {
                    record(&mut log, json!({"run":run,"track":title,"stage":"realtime_chunk","status":"request_error","offset":offset})); break;
                };
                let status = response.status().as_u16();
                let expected_range = format!("bytes {offset}-{end}/{total}");
                let range_ok = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()) == Some(expected_range.as_str());
                let mut size = 0u64;
                let mut ok = status == 206 && range_ok;
                while ok {
                    match response.chunk().await {
                        Ok(Some(bytes)) => { size += bytes.len() as u64; if size > end - offset + 1 { ok = false; } }
                        Ok(None) => break,
                        Err(_) => { ok = false; }
                    }
                }
                ok &= size == end - offset + 1;
                record(&mut log, json!({"run":run,"track":title,"stage":"realtime_chunk","status":if ok {"ok"} else {"error"},"http_status":status,"offset":offset,"size_bytes":size,"ttfb_ms":first_byte_ms,"duration_ms":started.elapsed().as_millis(),"elapsed_ms":origin.elapsed().as_millis()}));
                if !ok { break; }
                offset += size;
                arrivals.push((origin.elapsed().as_secs_f64(), offset as f64 / rate));
            }
            if offset != total { failures += 1; continue; }
            for initial in [0.5_f64, 1.0, 2.0, 5.0, 10.0] {
                let Some(start_index) = arrivals.iter().position(|&(_, available)| available >= initial.min(seconds)) else { continue; };
                let start = arrivals[start_index].0;
                let mut available = arrivals[start_index].1;
                let mut playback = 0.0_f64;
                let mut last = start;
                let mut stall = 0.0_f64;
                let mut episodes = 0;
                for &(time, next_available) in &arrivals[start_index + 1..] {
                    let gap = time - last;
                    let playable = (available - playback).max(0.0);
                    if gap > playable { stall += gap - playable; episodes += 1; }
                    playback += gap.min(playable);
                    available = next_available;
                    last = time;
                }
                record(&mut log, json!({"run":run,"track":title,"stage":"realtime_estimate","initial_seconds":initial,"startup_wait_ms":(start*1000.0) as u64,"stall_ms":(stall*1000.0) as u64,"stall_episodes":episodes,"track_duration_metadata_ms":track.duration_ms,"elapsed_download_ms":origin.elapsed().as_millis(),"model":"same 4s-demand trace; proportional bytes to metadata duration; no decoding or audio device"}));
            }
            record(&mut log, json!({"run":run,"track":title,"stage":"realtime","status":"ok","size_bytes":offset}));
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
    assert_eq!(
        failures, 0,
        "realtime diagnostic failed for {failures} track(s)"
    );
}
