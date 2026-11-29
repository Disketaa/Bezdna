//! Opt-in local-only diagnostic. Set OFFLINE_AUDIO_FILES to an OS path-list of
//! temporary audio files and run this ignored test with --nocapture.
use std::{
    env,
    fs::File,
    io::ErrorKind,
    process::{Command, Stdio},
    time::Instant,
};

use symphonia::core::{
    audio::SampleBuffer,
    codecs::DecoderOptions,
    errors::Error,
    formats::{FormatOptions, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
    units::Time,
};
use symphonia::default::{get_codecs, get_probe};

#[test]
#[ignore = "requires local audio files and ffmpeg"]
fn offline_decode() {
    let paths = env::var_os("OFFLINE_AUDIO_FILES").expect("set OFFLINE_AUDIO_FILES");
    let paths: Vec<_> = env::split_paths(&paths).collect();
    assert!(!paths.is_empty());
    for (index, path) in paths.iter().enumerate() {
        let started = Instant::now();
        let input = File::open(path).expect("cannot open input");
        let stream = MediaSourceStream::new(Box::new(input), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            hint.with_extension(ext);
        }
        let mut format = get_probe()
            .format(
                &hint,
                stream,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .expect("probe failed")
            .format;
        let track = format.default_track().expect("no default audio track");
        let id = track.id;
        let params = track.codec_params.clone();
        let duration = params.time_base.zip(params.n_frames).map(|(tb, n)| {
            let t = tb.calc_time(n);
            t.seconds as f64 + t.frac
        });
        let mut decoder = get_codecs()
            .make(&params, &DecoderOptions::default())
            .expect("decoder unavailable");
        let mut frames = 0u64;
        let mut seconds = 0.0;
        let mut errors = 0u64;
        let mut eof = false;
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => {
                    eof = true;
                    break;
                }
                Err(e) => {
                    eprintln!("track={} packet_error={:?}", index + 1, e);
                    errors += 1;
                    break;
                }
            };
            if packet.track_id() != id {
                continue;
            }
            match decoder.decode(&packet) {
                Ok(audio) => {
                    let spec = *audio.spec();
                    let mut samples = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
                    samples.copy_interleaved_ref(audio);
                    let n = samples.samples().len() / spec.channels.count();
                    frames += n as u64;
                    seconds += n as f64 / spec.rate as f64;
                    std::hint::black_box(samples.samples());
                }
                Err(e) => {
                    eprintln!("track={} decode_error={:?}", index + 1, e);
                    errors += 1;
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f64();
        println!("track={} codec={:?} sample_rate={:?} channels={:?} metadata_duration_s={:?} decoded_frames={} decoded_s={:.3} symphonia_wall_s={:.3} symphonia_rtf={:.5} errors={} unexpected_eof={}", index + 1, params.codec, params.sample_rate, params.channels, duration, frames, seconds, elapsed, elapsed / seconds.max(f64::MIN_POSITIVE), errors, eof);
        if let Some(duration) = duration {
            for fraction in [0.1, 0.5, 0.9] {
                let target = duration * fraction;
                let t = Instant::now();
                match format.seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time: Time::from(target),
                        track_id: Some(id),
                    },
                ) {
                    Ok(result) => {
                        decoder.reset();
                        let decoded = format
                            .next_packet()
                            .ok()
                            .and_then(|p| decoder.decode(&p).ok())
                            .is_some();
                        println!("track={} seek_target_s={:.3} required_ts={} actual_ts={} decoded_first_packet={} wall_ms={:.3}", index + 1, target, result.required_ts, result.actual_ts, decoded, t.elapsed().as_secs_f64() * 1000.0);
                    }
                    Err(e) => println!(
                        "track={} seek_target_s={:.3} error={:?}",
                        index + 1,
                        target,
                        e
                    ),
                }
            }
        } else {
            println!("track={} seek_skipped=no_metadata_duration", index + 1);
        }
        let started = Instant::now();
        let output = Command::new("ffmpeg")
            .arg("-nostdin")
            .arg("-hide_banner")
            .arg("-v")
            .arg("error")
            .arg("-i")
            .arg(path)
            .args(["-map", "0:a:0", "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("ffmpeg unavailable");
        let elapsed = started.elapsed().as_secs_f64();
        println!(
            "track={} ffmpeg_exit={:?} ffmpeg_wall_s={:.3} ffmpeg_rtf={:.5} ffmpeg_stderr_bytes={}",
            index + 1,
            output.status.code(),
            elapsed,
            elapsed / seconds.max(f64::MIN_POSITIVE),
            output.stderr.len()
        );
    }
}
