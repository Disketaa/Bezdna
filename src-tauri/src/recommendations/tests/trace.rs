use super::*;

#[test]
fn export_fails_without_blocking_when_queue_is_full() {
    let (sender, _receiver) = sync_channel(1);
    let (reply, _result) = sync_channel(1);
    assert!(sender.try_send(JsonlCommand::Export(reply)).is_ok());
    let exporter = JsonlTraceExport { sender };
    assert_eq!(
        exporter.export().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

fn event(count: u32) -> TraceEvent {
    TraceEvent {
        session_id: SessionId([2; 16]),
        generation_id: GenerationId([1; 16]),
        anchor_revision: 3,
        playback_id: None,
        stage: TraceStage::Candidates,
        outcome: TraceOutcome::Completed,
        input_count: Some(count),
        output_count: Some(1),
        duration_ms: Some(10),
        detail: None,
    }
}

fn limits() -> TraceLimits {
    TraceLimits {
        max_events: 2,
        max_bytes: 4096,
        max_age: Duration::from_secs(10),
    }
}

#[test]
fn evicts_oldest_by_count_and_exports_closed_schema() {
    let mut trace = RecommendationTrace::new(limits());
    assert!(trace.record(event(1)));
    assert!(trace.record(event(2)));
    assert!(trace.record(event(3)));
    let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
    assert_eq!(json["version"], 4);
    let events = json["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event"]["input_count"], 2);
    assert_eq!(events[1]["event"]["stage"], "candidates");
    assert_eq!(events[1].as_object().unwrap().len(), 2);
    assert_eq!(events[1]["event"].as_object().unwrap().len(), 10);
    assert_eq!(events[1]["event"]["anchor_revision"], 3);
}

#[test]
fn evicts_by_serialized_size_and_rejects_oversized_event() {
    let now = Instant::now();
    let size = serde_json::to_vec(&RecordedEvent {
        timestamp_unix_ms: 1,
        event: event(1),
    })
    .unwrap()
    .len();
    let mut trace = RecommendationTrace::new(TraceLimits {
        max_bytes: size,
        ..limits()
    });
    assert!(trace.record_at(event(1), now, 1));
    assert!(trace.record_at(event(2), now, 1));
    assert_eq!(trace.events.len(), 1);
    assert_eq!(trace.events[0].event.event.input_count, Some(2));
    assert!(!trace.record_at(event(100), now, 1));
    assert_eq!(trace.events.len(), 1);
    assert_eq!(trace.bytes, size);
}

#[test]
fn expires_at_boundary_using_monotonic_time() {
    let now = Instant::now();
    let mut trace = RecommendationTrace::new(limits());
    assert!(trace.record_at(event(1), now, u64::MAX));
    trace.prune(now + Duration::from_secs(9));
    assert_eq!(trace.events.len(), 1);
    trace.prune(now + Duration::from_secs(10));
    assert!(trace.events.is_empty());
    assert_eq!(trace.bytes, 0);
}

#[test]
fn zero_limits_disable_retention_and_clear_resets_accounting() {
    for disabled in [
        TraceLimits {
            max_events: 0,
            ..limits()
        },
        TraceLimits {
            max_bytes: 0,
            ..limits()
        },
        TraceLimits {
            max_age: Duration::ZERO,
            ..limits()
        },
    ] {
        assert!(!RecommendationTrace::new(disabled).record(event(1)));
    }
    let mut trace = RecommendationTrace::new(limits());
    assert!(trace.record(event(1)));
    trace.clear();
    assert_eq!(trace.bytes, 0);
    assert!(trace.events.is_empty());
}

#[test]
fn clamps_limits_and_export_prunes_expired_events() {
    let mut trace = RecommendationTrace::new(TraceLimits {
        max_events: usize::MAX,
        max_bytes: usize::MAX,
        max_age: Duration::MAX,
    });
    assert_eq!(trace.limits.max_events, MAX_EVENTS);
    assert_eq!(trace.limits.max_bytes, MAX_BYTES);
    assert_eq!(trace.limits.max_age, MAX_AGE);
    assert!(trace.record(event(1)));
    trace.limits.max_age = Duration::ZERO;
    let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
    assert!(json["events"].as_array().unwrap().is_empty());
}

#[test]
fn exports_typed_details_and_correlation_ids() {
    let mut trace = RecommendationTrace::new(TraceLimits {
        max_events: 8,
        ..limits()
    });
    let playback = PlaybackId::new();
    let details = [
        TraceDetail::Generation {
            seed: SeedContext {
                kind: SeedKind::Track,
                seed_count: 1,
            },
            profile: ProfileSummary {
                track_count: 20,
                artist_count: 5,
                genre_count: 3,
                listening_events: 30,
            },
        },
        TraceDetail::Candidate {
            candidate_ordinal: 4,
            origin: CandidateOrigin::SimilarTracks,
            rank: Some(0),
            score: ScoreBreakdown {
                affinity_milli: 100,
                relevance_milli: 200,
                novelty_milli: 300,
                diversity_milli: 400,
                fatigue_penalty_milli: 50,
                total_milli: 950,
            },
            fatigue: FatigueDetails {
                track_exposures: 1,
                artist_exposures: 2,
                penalty_milli: 50,
                in_cooldown: false,
            },
            discovery: DiscoveryDetails {
                novelty_milli: 300,
                exploration_milli: 100,
                is_discovery: true,
            },
        },
        TraceDetail::Exclusion {
            candidate_ordinal: 4,
            reason: ExclusionReason::Cooldown,
        },
        TraceDetail::QueueMutation {
            operation: QueueOperation::Insert,
            candidate_ordinal: Some(4),
            from_position: None,
            to_position: Some(0),
            queue_len_before: 0,
            queue_len_after: 1,
        },
    ];
    for detail in details {
        let mut item = event(1);
        item.playback_id = Some(playback);
        item.detail = Some(detail);
        assert!(trace.record(item));
    }
    let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
    let events = json["events"].as_array().unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0]["event"]["detail"]["seed"]["kind"], "track");
    assert_eq!(events[1]["event"]["detail"]["score"]["total_milli"], 950);
    assert_eq!(
        events[1]["event"]["detail"]["fatigue"]["artist_exposures"],
        2
    );
    assert_eq!(
        events[1]["event"]["detail"]["discovery"]["is_discovery"],
        true
    );
    assert_eq!(events[2]["event"]["detail"]["reason"], "cooldown");
    assert_eq!(events[3]["event"]["detail"]["operation"], "insert");
    assert_eq!(
        events[0]["event"]["playback_id"],
        events[3]["event"]["playback_id"]
    );
    assert_eq!(
        events[0]["event"]["generation_id"],
        events[3]["event"]["generation_id"]
    );
}

#[test]
fn rejects_sensitive_and_unbounded_metadata() {
    for value in [
        "https://example.test/a",
        "Authorization: Bearer abc",
        "token=abc",
        "x\nCookie: abc",
        &"x".repeat(257),
    ] {
        assert!(safe_text(value).is_none());
    }
    assert_eq!(safe_text("Artist - Track"), Some("Artist - Track".into()));
}

#[test]
fn serialized_trace_does_not_contain_rejected_secret_metadata() {
    let mut trace = RecommendationTrace::new(limits());
    let mut item = event(1);
    item.detail = Some(TraceDetail::SeedData {
        track_id: safe_text("ym:12345"),
        track_label: safe_text("token=private-value"),
        artist_ids: vec![],
        genre: safe_text("Breakcore"),
        genres: vec![],
    });
    assert!(trace.record(item));
    let json = trace.export_json().unwrap();
    assert!(json.contains("ym:12345"));
    assert!(!json.contains("private-value"));
    assert!(!json.contains("token"));
}

#[test]
fn rotation_keeps_only_the_configured_file_count() {
    let directory = std::env::temp_dir().join(format!("bezdna-trace-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("dive-trace.jsonl");

    for generation in 0..7 {
        fs::write(&path, generation.to_string()).unwrap();
        rotate_jsonl_files(&path).unwrap();
    }
    fs::write(&path, "current").unwrap();

    assert_eq!(fs::read_to_string(rotated_path(&path, 1)).unwrap(), "6");
    assert_eq!(fs::read_to_string(rotated_path(&path, 4)).unwrap(), "3");
    assert!(!rotated_path(&path, JSONL_MAX_FILES).exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), "current");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn jsonl_rotation_threshold_is_ten_megabytes() {
    assert!(!jsonl_file_would_exceed_limit(
        JSONL_MAX_FILE_BYTES - 64,
        64
    ));
    assert!(jsonl_file_would_exceed_limit(JSONL_MAX_FILE_BYTES - 63, 64));
}

#[test]
fn asynchronous_writer_emits_one_json_object_per_line() {
    let directory = std::env::temp_dir().join(format!("bezdna-trace-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("dive-trace.jsonl");
    let (sender, receiver) = sync_channel(4);
    let writer_path = path.clone();
    let writer = thread::spawn(move || write_jsonl(writer_path, receiver).unwrap());

    sender
        .send(JsonlCommand::Event(RecordedEvent {
            timestamp_unix_ms: 123,
            event: event(7),
        }))
        .unwrap();
    let (reply, result) = sync_channel(1);
    sender.send(JsonlCommand::Export(reply)).unwrap();
    let exported = result.recv().unwrap().unwrap();
    drop(sender);
    writer.join().unwrap();

    let contents = fs::read_to_string(&path).unwrap();
    assert_eq!(exported, contents);
    assert_eq!(contents.lines().count(), 1);
    let json: serde_json::Value = serde_json::from_str(contents.trim()).unwrap();
    assert_eq!(json["timestamp_unix_ms"], 123);
    assert_eq!(json["event"]["session_id"][0], 2);
    assert_eq!(json["event"]["generation_id"][0], 1);
    fs::remove_dir_all(directory).unwrap();
}
