use super::*;

fn sine_wave(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = ((TAU * freq_hz * i as f32) / sample_rate as f32).sin() * amp;
        out.push(s);
        out.push(s);
    }
    out
}

#[test]
fn separates_bass_and_highs() {
    let sr = 44_100;
    let mut bass_analyzer = PeakAnalyzer::new(sr);
    let bass = sine_wave(70.0, sr, 4096, 0.7);
    for chunk in bass.chunks(512) {
        bass_analyzer.process_interleaved(chunk, 2, sr);
    }
    let bass_bands = unpack_peaks(bass_analyzer.packed());
    assert!(
        bass_bands[0] > bass_bands[3].saturating_mul(2),
        "expected bass > highs for 70 Hz tone, got {:?}",
        bass_bands
    );

    let mut high_analyzer = PeakAnalyzer::new(sr);
    let highs = sine_wave(6000.0, sr, 4096, 0.7);
    for chunk in highs.chunks(512) {
        high_analyzer.process_interleaved(chunk, 2, sr);
    }
    let high_bands = unpack_peaks(high_analyzer.packed());
    assert!(
        high_bands[3] > high_bands[0].saturating_mul(2),
        "expected highs > bass for 6000 Hz tone, got {:?}",
        high_bands
    );
}

#[test]
fn silence_decays_to_zero() {
    let sr = 44_100;
    let mut analyzer = PeakAnalyzer::new(sr);
    let tone = sine_wave(120.0, sr, 2048, 0.8);
    for chunk in tone.chunks(512) {
        analyzer.process_interleaved(chunk, 2, sr);
    }
    assert!(unpack_peaks(analyzer.packed())[0] > 0);

    let silence = vec![0.0f32; 512];
    for _ in 0..200 {
        analyzer.process_interleaved(&silence, 2, sr);
    }
    assert_eq!(unpack_peaks(analyzer.packed()), [0, 0, 0, 0]);
}

#[test]
fn rapid_peaks_decay_faster_than_separated_peaks() {
    let sr = 44_100;
    let pulse = sine_wave(90.0, sr, 512, 0.85);
    let gap_silence = vec![0.0f32; 512];

    // Separated hits (~600ms apart)
    let mut sparse = PeakAnalyzer::new(sr);
    for _ in 0..3 {
        sparse.process_interleaved(&pulse, 2, sr);
        for _ in 0..100 {
            sparse.process_interleaved(&gap_silence, 2, sr);
        }
    }
    sparse.process_interleaved(&pulse, 2, sr);
    for _ in 0..18 {
        sparse.process_interleaved(&gap_silence, 2, sr);
    }
    let sparse_after = unpack_peaks(sparse.packed())[0];

    // Rapid hits (~80ms apart)
    let mut dense = PeakAnalyzer::new(sr);
    for _ in 0..8 {
        dense.process_interleaved(&pulse, 2, sr);
        for _ in 0..12 {
            dense.process_interleaved(&gap_silence, 2, sr);
        }
    }
    dense.process_interleaved(&pulse, 2, sr);
    for _ in 0..18 {
        dense.process_interleaved(&gap_silence, 2, sr);
    }
    let dense_after = unpack_peaks(dense.packed())[0];

    assert!(
        sparse_after > dense_after,
        "expected separated peaks to decay slower ({}) than rapid close peaks ({})",
        sparse_after,
        dense_after
    );
}

#[test]
fn loud_drops_produce_stronger_flashes_than_quiet_passages() {
    let sr = 44_100;
    let mut quiet = PeakAnalyzer::new(sr);
    let quiet_wave = sine_wave(85.0, sr, 4096, 0.05);
    for chunk in quiet_wave.chunks(512) {
        quiet.process_interleaved(chunk, 2, sr);
    }
    let quiet_level = unpack_peaks(quiet.packed())[0];

    let mut loud = PeakAnalyzer::new(sr);
    let loud_wave = sine_wave(85.0, sr, 4096, 0.65);
    for chunk in loud_wave.chunks(512) {
        loud.process_interleaved(chunk, 2, sr);
    }
    let loud_level = unpack_peaks(loud.packed())[0];

    assert!(
        loud_level > quiet_level.saturating_add(40),
        "expected loud drop ({}) to exceed quiet passage ({})",
        loud_level,
        quiet_level
    );
}
