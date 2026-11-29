//! Phase 4 streaming performance benchmark across 10+ real SoundCloud tracks.
//!
//! Run with:
//!   cargo test --manifest-path src-tauri/Cargo.toml --test perf_bench -- --ignored --nocapture

use std::time::{Duration, Instant};

use music_streamer_lib::audio::hls_reader::HlsSession;
use music_streamer_lib::audio::{is_hls_url, start_decoder_session};
use music_streamer_lib::config::Config;
use music_streamer_lib::http_pool::HttpPool;
use music_streamer_lib::sources::soundcloud::SoundCloudSource;
use music_streamer_lib::sources::{MusicSource, Track};

#[test]
#[ignore]
fn diagnose_zombie_apocalypse() {
    use music_streamer_lib::audio::ring_buffer::RingOutputSource;
    use rodio::Source;

    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,wry=off")
        .try_init();
    let config = Config::load();
    let pool = HttpPool::new(config.proxy().as_deref()).expect("http pool");
    let source = music_streamer_lib::sources::yandex::YandexSource::new().expect("yandex source");
    let tracks = pool
        .runtime()
        .block_on(source.search("Серега Пират Зомби Апокалипсис", 10))
        .expect("search");
    for track in &tracks {
        println!(
            "Candidate: {} - {} ({} ms)",
            track.artist, track.title, track.duration_ms
        );
    }
    let track = tracks
        .iter()
        .find(|t| {
            let text = format!("{} {}", t.artist, t.title)
                .to_lowercase()
                .replace('ё', "е");
            text.contains("зомби") && text.contains("апокалип")
        })
        .expect("matching track");
    println!("Selected: {} - {}", track.artist, track.title);
    let info = pool
        .runtime()
        .block_on(source.resolve(&track.id))
        .expect("resolve");
    let hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);
    let (mut session, _) =
        start_decoder_session(pool.clone(), info.url, hls, None, track.duration_ms)
            .expect("decoder session");
    let mut output = RingOutputSource::new(std::sync::Arc::clone(&session.ring));
    let rate = output.sample_rate().get() as usize * output.channels().get() as usize;
    let start = Instant::now();
    let mut consumed = 0usize;
    let max_samples = rate * 30;
    while consumed < max_samples {
        let target = ((start.elapsed().as_secs_f64() * rate as f64) as usize).min(max_samples);
        while consumed < target {
            if output.next().is_none() {
                println!("EOF after {:.2}s", consumed as f64 / rate as f64);
                break;
            }
            consumed += 1;
        }
        if consumed < target {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!(
        "RESULT samples={} seconds={:.2} underruns={}",
        consumed,
        consumed as f64 / rate as f64,
        session.ring.underruns()
    );
    session.stop();
}

#[test]
#[ignore]
fn optimized_10_tracks_validation() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,music_streamer_lib=info")
        .with_target(false)
        .try_init();

    let config = Config::load();
    let proxy = config.proxy();
    println!(
        "=== OPTIMIZED VALIDATION (proxy={}) ===",
        if proxy.is_some() {
            "configured"
        } else {
            "none"
        }
    );

    let pool = HttpPool::new(proxy.as_deref()).expect("http pool");
    let source = SoundCloudSource::from_pool(&pool);

    let queries = [
        "breakcore",
        "ambient",
        "synthwave",
        "drum and bass",
        "jazz instrumental",
        "lo-fi beats",
        "techno",
        "rock",
        "classical piano",
        "house",
        "electronic",
        "indie",
    ];

    let mut candidates: Vec<(String, Track)> = Vec::new();
    pool.runtime().block_on(async {
        for q in queries {
            if let Ok(list) = source.search(q, 5).await {
                for t in list {
                    if t.duration_ms >= 30_000 && !candidates.iter().any(|(_, c)| c.id == t.id) {
                        candidates.push((q.to_string(), t));
                        if candidates.iter().filter(|(g, _)| g == q).count() >= 2 {
                            break;
                        }
                    }
                }
            }
        }
    });

    println!("Found {} candidate tracks across genres", candidates.len());

    let mut cold_times = Vec::new();
    let mut warm_times = Vec::new();
    let mut switch_times = Vec::new();
    let mut total_underruns = 0u64;
    let mut tested = 0usize;
    let mut resolved_tracks: Vec<(String, Track, String, bool)> = Vec::new();

    for (genre, track) in candidates {
        if tested >= 10 {
            break;
        }
        // Cold resolve (invalidate meta/stream cache to force true cold resolve on first pass?
        // Actually search already populated meta_cache like real app; test both cold URL resolve and playback!)
        let t_all = Instant::now();
        let t_res = Instant::now();
        let info = pool.runtime().block_on(source.resolve(&track.id));
        let resolve_ms = t_res.elapsed().as_millis();
        let Ok(info) = info else {
            continue;
        };

        let hls = info.mime == "audio/mpegurl" || is_hls_url(&info.url);
        let t_dec = Instant::now();
        let res =
            start_decoder_session(pool.clone(), info.url.clone(), hls, None, track.duration_ms);
        let Ok((mut session, _dur)) = res else {
            println!(
                "[SKIP] {} ({}) start failed: {:?}",
                genre,
                track.id,
                res.err()
            );
            continue;
        };
        let dec_start_ms = t_dec.elapsed().as_millis();
        let cold_ms = t_all.elapsed().as_millis();

        // Simulate playback + check ring underruns while background segments buffer.
        std::thread::sleep(Duration::from_millis(500));
        let ring = music_streamer_lib::audio::ring_buffer::RingOutputSource::new(
            std::sync::Arc::clone(&session.ring),
        );
        let mut src = ring;
        for _ in 0..88_200 {
            if src.next().is_none() {
                break;
            }
        }
        let underruns = session.ring.underruns();
        total_underruns += underruns;
        session.stop();

        cold_times.push(cold_ms);
        tested += 1;
        resolved_tracks.push((genre.clone(), track.clone(), info.url.clone(), hls));

        println!(
            "#{:<2} [{:<17}] {} ({:>4}s) hls={:<5} | resolve={:>4}ms session={:>4}ms | COLD={:>4}ms | underruns={}",
            tested,
            genre,
            track.id,
            track.duration_ms / 1000,
            hls,
            resolve_ms,
            dec_start_ms,
            cold_ms,
            underruns
        );
    }

    // Measure warm resolve + prefetched next-track switch latency on up to 3 pairs.
    for pair in resolved_tracks.windows(2).take(3) {
        let (_, next_track, _, _) = &pair[1];
        // Warm resolve (cache hit)
        let t_warm = Instant::now();
        let warm_info = pool
            .runtime()
            .block_on(source.resolve(&next_track.id))
            .unwrap();
        let warm_res_ms = t_warm.elapsed().as_millis();

        let hls = warm_info.mime == "audio/mpegurl" || is_hls_url(&warm_info.url);
        let prefetched = if hls {
            let s = HlsSession::open(pool.clone(), warm_info.url.clone(), true).unwrap();
            s.wait_for_startup().unwrap();
            Some(s)
        } else {
            None
        };

        let t_sw = Instant::now();
        let info = pool
            .runtime()
            .block_on(source.resolve(&next_track.id))
            .unwrap();
        let (mut sess, _) = start_decoder_session(
            pool.clone(),
            info.url,
            hls,
            prefetched,
            next_track.duration_ms,
        )
        .unwrap();
        let sw_ms = t_sw.elapsed().as_millis();
        sess.stop();

        warm_times.push(warm_res_ms);
        switch_times.push(sw_ms);
        println!(
            "[PREFETCH SWITCH] {} | warm_resolve={}ms | switch_to_audible={}ms",
            next_track.id, warm_res_ms, sw_ms
        );
    }

    if !cold_times.is_empty() {
        let avg = cold_times.iter().sum::<u128>() / cold_times.len() as u128;
        let min = *cold_times.iter().min().unwrap();
        let max = *cold_times.iter().max().unwrap();
        println!(
            "=== COLD SUMMARY ({} tracks): avg={}ms min={}ms max={}ms total_underruns={} ===",
            cold_times.len(),
            avg,
            min,
            max,
            total_underruns
        );
    }
    if !switch_times.is_empty() {
        let avg_sw = switch_times.iter().sum::<u128>() / switch_times.len() as u128;
        println!(
            "=== PREFETCH SWITCH SUMMARY ({} switches): avg={}ms ===",
            switch_times.len(),
            avg_sw
        );
    }
}
