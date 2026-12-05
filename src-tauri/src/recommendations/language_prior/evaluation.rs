/*! Equal-budget offline replay. CSV labels are historical gate outcomes, not truth. */
use super::*;

mod real;

#[test]
fn historical_signal_coverage() {
    let csv = include_str!("../../../../bench/language-audit-candidates-2026-12-04.csv");
    let mut groups = BTreeMap::<String, (usize, usize, usize, usize, usize)>::new();
    let mut observed_languages = BTreeMap::<String, usize>::new();
    for line in csv.lines().skip(1) {
        let fields: Vec<_> = line.split(';').collect();
        if fields[1].starts_with("Claude Debussy") {
            continue;
        }
        for (field, text) in [("title", fields[5]), ("artist", fields[4])] {
            let letters: Vec<_> = text.chars().filter(|c| c.is_alphabetic()).collect();
            let latin = letters.iter().any(|c| c.is_ascii_alphabetic());
            let cyrillic = letters
                .iter()
                .any(|c| ('\u{0400}'..='\u{052f}').contains(c));
            let script = match (latin, cyrillic) {
                (true, true) => "mixed",
                (true, false) => "latin",
                (false, true) => "cyrillic",
                _ => "other",
            };
            *observed_languages
                .entry(format!("{field}:{script}:{}", fields[10]))
                .or_default() += 1;
            let row = groups.entry(format!("{field}:{script}")).or_default();
            row.0 += 1;
            row.1 += usize::from(letters.len() < 20);
            row.2 += usize::from(text.split_whitespace().count() < 4);
            row.3 += usize::from(text_prior(text).language.is_some());
            row.4 += usize::from(fields[13].starts_with("allow"));
        }
    }
    println!("historical coverage: script => (rows, below_20_letters, below_4_words, detected, compatible_proxy): {groups:?}");
    println!("script versus historical lookup labels (not independently verified): {observed_languages:?}");
}

struct Row {
    id: String,
    artist: String,
    title: String,
    anchor: &'static str,
    compatible: Option<bool>,
    latency_ms: u64,
    catalog: Vec<(String, String, LanguageHint)>,
}

fn replay(name: &str, groups: &[Vec<Row>]) {
    for mode in 0..4 {
        for budget in [3usize, 5, 10] {
            let (mut requests, mut compatible, mut insufficient, mut total, mut displaced) =
                (0, 0, 0, 0, 0);
            let mut first = Vec::new();
            let mut by_anchor = BTreeMap::<&str, (usize, usize)>::new();
            for group in groups {
                let mut scored: Vec<_> = group
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        let catalog: Vec<_> = row
                            .catalog
                            .iter()
                            .map(|(id, title, hint)| CatalogTrack {
                                provider: "fixture",
                                artist_id: "artist",
                                track_id: id,
                                title,
                                hint,
                            })
                            .collect();
                        let mut signals = Vec::new();
                        if mode >= 1 {
                            signals.push(text_prior(&row.title));
                        }
                        if mode >= 2 {
                            signals.push(text_prior(&row.artist));
                        }
                        if mode >= 3 {
                            signals.push(catalog_prior(
                                "fixture", "artist", &row.id, &row.title, &catalog,
                            ));
                        }
                        let prior = combined(&signals);
                        if mode != 0 && prior.language.is_none() {
                            insufficient += 1;
                        }
                        total += 1;
                        let rank = match prior.language.as_deref() {
                            Some(lang) if lang == row.anchor => 1,
                            Some(_) => -1,
                            None => 0,
                        };
                        (i, row, rank)
                    })
                    .collect();
                scored.sort_by_key(|(i, _, rank)| (-rank, *i as i32));
                /* A compatible observation moved behind an originally later,
                non-compatible observation is a proxy, not a measured error. */
                displaced += scored
                    .iter()
                    .enumerate()
                    .filter(|(pos, (original, row, _))| {
                        row.compatible == Some(true)
                            && scored[..*pos]
                                .iter()
                                .any(|(i, r, _)| i > original && r.compatible == Some(false))
                    })
                    .count();
                let mut elapsed = 0;
                let mut first_hit = None;
                for (_, row, _) in scored.iter().take(budget) {
                    requests += 1;
                    elapsed += row.latency_ms;
                    let entry = by_anchor.entry(row.anchor).or_default();
                    entry.0 += 1;
                    if row.compatible == Some(true) {
                        compatible += 1;
                        entry.1 += 1;
                        first_hit.get_or_insert(elapsed);
                    }
                }
                first.push(first_hit);
            }
            println!("sample={name} mode={} budget={budget} compatible={compatible} requests={requests} requests_per_compatible={:?} first_ms={first:?} false_deprioritization_proxy={displaced} insufficient={:?}/{} groups={by_anchor:?}",
                ["baseline", "title", "title_artist", "title_artist_catalog"][mode],
                (compatible > 0).then(|| requests as f64 / compatible as f64),
                (mode != 0).then_some(insufficient), total);
        }
    }
}

#[test]
fn equal_budget_offline_replay() {
    let csv = include_str!("../../../../bench/language-audit-candidates-2026-12-04.csv");
    let mut groups = BTreeMap::<String, Vec<Row>>::new();
    for line in csv.lines().skip(1) {
        let fields: Vec<_> = line.split(';').collect();
        if fields[1].starts_with("Claude Debussy") {
            continue;
        }
        let anchor = if fields[1].starts_with("Billie") {
            "eng"
        } else {
            "rus"
        };
        let compatible = if fields[13].starts_with("allow") {
            Some(true)
        } else if fields[14] == "mismatch" {
            Some(false)
        } else {
            None
        };
        groups
            .entry(format!("{}:{}", fields[0], fields[1]))
            .or_default()
            .push(Row {
                id: fields[2].into(),
                artist: fields[4].into(),
                title: fields[5].into(),
                anchor,
                compatible,
                latency_ms: fields[12].parse().unwrap(),
                catalog: Vec::new(),
            });
    }
    replay(
        "historical_proxy_no_artist_ids",
        &groups.into_values().collect::<Vec<_>>(),
    );

    /* Expanded, deliberately synthetic data: held-out target and separate
    catalog tracks. Results measure mechanics, not real-world effectiveness. */
    let mut synthetic = Vec::new();
    for group in 0..4 {
        let anchor = if group % 2 == 0 { "rus" } else { "eng" };
        let mut rows = Vec::new();
        for i in 0..16 {
            let lang = if (i * 7 + group) % 3 == 0 {
                anchor
            } else if anchor == "rus" {
                "eng"
            } else {
                "rus"
            };
            let title = if i % 4 == 0 {
                "Hello привет"
            } else if lang == "rus" {
                "Когда наступит утро мы увидим снова наше яркое солнце"
            } else {
                "When the morning comes we will see the sun again"
            };
            let id = format!("target-{group}-{i}");
            rows.push(Row {
                id: id.clone(),
                artist: format!("Artist {i}"),
                title: title.into(),
                anchor,
                compatible: Some(lang == anchor),
                latency_ms: 200 + i as u64,
                catalog: (0..3)
                    .map(|j| {
                        (
                            format!("other-{group}-{i}-{j}"),
                            format!("Other song {j}"),
                            LanguageHint::known(lang, 1.0),
                        )
                    })
                    .collect(),
            });
        }
        synthetic.push(rows);
    }
    replay("synthetic_64_not_real_truth", &synthetic);
}
