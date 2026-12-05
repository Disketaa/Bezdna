/*! Offline replay of collected Deezer metadata and production LRCLIB outcomes. */
use super::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[test]
fn real_holdout_replay() {
    let data: Value = serde_json::from_str(include_str!(
        "../../../../../bench/language-real-candidates.json"
    ))
    .unwrap();
    let lookups: Value = serde_json::from_str(include_str!(
        "../../../../../bench/language-real-lookups.json"
    ))
    .unwrap();
    let results: HashMap<u64, &Value> = lookups["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["track_id"].as_u64().unwrap(), r))
        .collect();
    let candidates = data["candidates"].as_array().unwrap();
    let mut training = HashSet::new();
    let mut per_artist = HashMap::<u64, usize>::new();
    /* Frozen global holdout: reserve up to two distinct confirmed tracks per
    artist, before replay. Training tracks are never evaluated in any anchor. */
    for row in candidates {
        let id = row["track_id"].as_u64().unwrap();
        let artist = row["primary_artist_id"].as_u64().unwrap();
        if training.contains(&id) {
            continue;
        }
        if per_artist.get(&artist).copied().unwrap_or(0) >= 2 {
            continue;
        }
        if results
            .get(&id)
            .is_some_and(|r| r["lookup"]["status"] == "known")
        {
            training.insert(id);
            *per_artist.entry(artist).or_default() += 1;
        }
    }
    let mut catalog = Vec::new();
    let mut unique = HashSet::new();
    for row in candidates {
        let id = row["track_id"].as_u64().unwrap();
        if !training.contains(&id) || !unique.insert(id) {
            continue;
        }
        let lookup = &results[&id]["lookup"];
        catalog.push((
            id.to_string(),
            row["primary_artist_id"].as_u64().unwrap().to_string(),
            row["title"].as_str().unwrap().to_owned(),
            LanguageHint::known(
                lookup["language"].as_str().unwrap(),
                lookup["confidence"].as_f64().unwrap(),
            ),
        ));
    }
    let mut groups = BTreeMap::<u64, Vec<(&Value, &Value)>>::new();
    for row in candidates {
        let id = row["track_id"].as_u64().unwrap();
        if training.contains(&id) {
            continue;
        }
        if let Some(result) = results.get(&id) {
            groups
                .entry(row["anchor"]["id"].as_u64().unwrap())
                .or_default()
                .push((row, result));
        }
    }
    println!("real holdout: training_unique={} test_occurrences={} groups={} (labels=production lookup proxy, not independent truth)", training.len(), groups.values().map(Vec::len).sum::<usize>(), groups.len());
    let mut coverage = [0usize; 4];
    let mut script_labels = BTreeMap::<String, usize>::new();
    let mut total = 0;
    for rows in groups.values() {
        for (row, result) in rows {
            total += 1;
            let title = row["title"].as_str().unwrap();
            let artist = row["artist"].as_str().unwrap();
            coverage[0] += usize::from(text_prior(title).language.is_some());
            coverage[1] += usize::from(text_prior(artist).language.is_some());
            let aid = row["primary_artist_id"].as_u64().unwrap().to_string();
            let id = row["track_id"].as_u64().unwrap().to_string();
            let refs: Vec<_> = catalog
                .iter()
                .map(|(id, artist, title, hint)| CatalogTrack {
                    provider: "deezer",
                    artist_id: artist,
                    track_id: id,
                    title,
                    hint,
                })
                .collect();
            coverage[2] += usize::from(
                catalog_prior("deezer", &aid, &id, title, &refs)
                    .language
                    .is_some(),
            );
            let latin = title.chars().any(|c| c.is_ascii_alphabetic());
            let cyrillic = title
                .chars()
                .any(|c| ('\u{0400}'..='\u{052f}').contains(&c));
            let script = match (latin, cyrillic) {
                (true, false) => "latin",
                (false, true) => "cyrillic",
                (true, true) => "mixed",
                _ => "other",
            };
            let lang = result["lookup"]["language"].as_str().unwrap_or("unknown");
            *script_labels.entry(format!("{script}:{lang}")).or_default() += 1;
        }
    }
    println!("real holdout signal coverage title={} artist={} catalog={} / {total}; script_vs_lookup={script_labels:?}", coverage[0], coverage[1], coverage[2]);
    /* Mode 4 is a separate weak script-overlap experiment, not a language
    classification: only promote a script shared with the anchor name. */
    for mode in 0..5 {
        for budget in [3usize, 5, 10] {
            let (mut requests, mut hits, mut missing, mut displaced) = (0, 0, 0, 0);
            let mut first = Vec::new();
            let mut language_groups = BTreeMap::<&str, (usize, usize)>::new();
            for (anchor_id, rows) in &groups {
                let anchor_lang = if [4505880, 4913467, 4394822].contains(anchor_id) {
                    "rus"
                } else {
                    "eng"
                };
                let mut ordered: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .map(|(idx, (row, result))| {
                        let id = row["track_id"].as_u64().unwrap().to_string();
                        let aid = row["primary_artist_id"].as_u64().unwrap().to_string();
                        let title = row["title"].as_str().unwrap();
                        let refs: Vec<_> = catalog
                            .iter()
                            .map(|(id, artist, title, hint)| CatalogTrack {
                                provider: "deezer",
                                artist_id: artist,
                                track_id: id,
                                title,
                                hint,
                            })
                            .collect();
                        let mut signals = Vec::new();
                        if (1..=3).contains(&mode) {
                            signals.push(text_prior(title));
                        }
                        if (2..=3).contains(&mode) {
                            signals.push(text_prior(row["artist"].as_str().unwrap()));
                        }
                        if mode == 3 {
                            signals.push(catalog_prior("deezer", &aid, &id, title, &refs));
                        }
                        let p = combined(&signals);
                        let rank = if mode == 4 {
                            let anchor = row["anchor"]["name"].as_str().unwrap();
                            let script = |text: &str| {
                                let latin = text.chars().any(|c| c.is_ascii_alphabetic());
                                let cyrillic =
                                    text.chars().any(|c| ('\u{0400}'..='\u{052f}').contains(&c));
                                match (latin, cyrillic) {
                                    (true, false) => Some(1),
                                    (false, true) => Some(2),
                                    _ => None,
                                }
                            };
                            let overlap = script(title)
                                .zip(script(anchor))
                                .is_some_and(|(a, b)| a == b);
                            if !overlap {
                                missing += 1;
                            }
                            i32::from(overlap)
                        } else {
                            if mode > 0 && p.language.is_none() {
                                missing += 1;
                            }
                            match p.language.as_deref() {
                                Some(lang) if lang == anchor_lang => 1,
                                Some(_) => -1,
                                None => 0,
                            }
                        };
                        (idx, *row, *result, rank)
                    })
                    .collect();
                ordered.sort_by_key(|(idx, _, _, rank)| (-rank, *idx));
                for (pos, (idx, row, result, rank)) in ordered.iter().enumerate() {
                    if *idx != pos && budget == 3 && mode > 0 {
                        println!("moved mode={mode} anchor={anchor_id} track={} artist={:?} title={:?} from={idx} to={pos} rank={rank} lookup={}", row["track_id"], row["artist"], row["title"], result["lookup"]);
                    }
                    if result["lookup"]["language"].as_str() == Some(anchor_lang)
                        && ordered[..pos].iter().any(|(earlier, _, r, _)| {
                            earlier > idx
                                && r["lookup"]["language"]
                                    .as_str()
                                    .is_some_and(|l| l != anchor_lang)
                        })
                    {
                        displaced += 1;
                    }
                }
                let mut elapsed = 0;
                let mut hit = None;
                for (_, _, result, _) in ordered.iter().take(budget) {
                    requests += 1;
                    elapsed += result["elapsed_ms"].as_u64().unwrap();
                    let group = language_groups.entry(anchor_lang).or_default();
                    group.0 += 1;
                    if result["lookup"]["language"].as_str() == Some(anchor_lang)
                        || result["lookup"]["status"] == "instrumental"
                    {
                        hits += 1;
                        group.1 += 1;
                        hit.get_or_insert(elapsed);
                    }
                }
                first.push((*anchor_id, hit));
            }
            println!("real mode={mode} budget={budget} compatible={hits} requests={requests} requests_per_compatible={:?} first_ms={first:?} false_deprioritization_proxy={displaced} insufficient={missing}/{total} by_anchor_language={language_groups:?}", (hits > 0).then(|| requests as f64 / hits as f64));
        }
    }
}
