/*! Opt-in bounded collection: no lyrics are persisted, stop on rate limiting. */
use bezdna_lib::recommendations::language::{
    LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, LrclibClient,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    time::{Duration, Instant},
};

#[tokio::test]
#[ignore = "performs real network requests"]
async fn collect_real_lookup_results() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let input: Value = serde_json::from_slice(
        &fs::read(root.join("bench/language-real-candidates.json")).unwrap(),
    )
    .unwrap();
    let output = root.join("bench/language-real-lookups.json");
    assert!(!output.exists(), "refusing to overwrite previous results");
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let client = LrclibClient::new();
    for row in input["candidates"].as_array().unwrap() {
        let id = row["track_id"].as_u64().unwrap();
        if !seen.insert(id) {
            continue;
        }
        let request = LanguageRequest::new(
            row["artist"].as_str().unwrap(),
            row["title"].as_str().unwrap(),
            Some(row["duration_seconds"].as_u64().unwrap() * 1000),
        );
        let start = Instant::now();
        let result = client.lookup(&request).await;
        let elapsed_ms = start.elapsed().as_millis() as u64;
        let value = match &result {
            Ok(LookupOutcome::Resolved(hint)) => {
                json!({"status":hint.status.as_str(),"language":hint.language,"confidence":hint.confidence})
            }
            Ok(LookupOutcome::Unresolved(reason)) => {
                json!({"status":"unresolved","reason":format!("{reason:?}")})
            }
            Err(error) => json!({"status":"transport_error","reason":format!("{error:?}")}),
        };
        results.push(json!({"track_id":id,"elapsed_ms":elapsed_ms,"lookup":value}));
        fs::write(
            &output,
            serde_json::to_vec_pretty(
                &json!({"source":"production LrclibClient","results":results}),
            )
            .unwrap(),
        )
        .unwrap();
        println!("lookup {}: {}", results.len(), results.last().unwrap());
        if matches!(result, Err(LookupFailure::RateLimited { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("collected {} unique lookups", results.len());
}
