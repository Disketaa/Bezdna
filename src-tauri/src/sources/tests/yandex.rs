use super::*;
use serde_json::json;

#[tokio::test]
async fn recovery_budget_bounds_wire_requests() {
    use crate::recommendations::candidates::budget::with_provider_call_budget;
    use crate::recommendations::providers::{
        yandex::YandexRecommendationProvider, RegisteredProvider,
    };
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let server_requests = requests.clone();
    let server_stop = stop.clone();
    let server = std::thread::spawn(move || {
        while !server_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut data = [0; 8192];
                    let n = stream.read(&mut data).unwrap();
                    let request = String::from_utf8_lossy(&data[..n]).into_owned();
                    let is_post = request.starts_with("POST ");
                    server_requests.lock().unwrap().push(request);
                    let (status, body) = if is_post {
                        ("503 Service Unavailable", "{}")
                    } else {
                        (
                            "200 OK",
                            r#"{"result":{"tracks":{"results":[{"id":"1","title":"Track","available":true}],"pager":{"total":100,"perPage":1}}}}"#,
                        )
                    };
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("mock server: {error}"),
            }
        }
    });

    let mut source = YandexSource::new().unwrap();
    source.test_endpoint = Some(endpoint);
    let adapter = Arc::new(YandexRecommendationProvider::new(Arc::new(source)));
    let registered = RegisteredProvider {
        id: "yandex",
        enabled: true,
        catalog: adapter.clone(),
        recommendations: adapter.clone(),
        resolver: adapter,
    };
    // Two search pages consume two slots; the third page is denied before send.
    let (provider, pagination_budget) =
        with_provider_call_budget(registered.clone(), 2, Arc::new(AtomicBool::new(false)));
    assert!(provider.catalog.search_tracks("test", 10).await.is_err());
    assert_eq!(pagination_budget.count(), 2);
    assert_eq!(requests.lock().unwrap().len(), 2);
    // A failed POST still consumes a slot, and exhaustion prevents another request.
    let (provider, budget) =
        with_provider_call_budget(registered, 1, Arc::new(AtomicBool::new(false)));
    assert!(provider
        .recommendations
        .russian_track_radio("1", 1)
        .await
        .is_err());
    assert_eq!(budget.count(), 1);
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert!(provider
        .recommendations
        .russian_track_radio("1", 1)
        .await
        .is_err());
    assert_eq!(requests.lock().unwrap().len(), 3);
    {
        let requests = requests.lock().unwrap();
        assert!(requests[0].starts_with("GET /search?"));
        assert!(requests[0].contains("page=0"));
        assert!(requests[1].contains("page=1"));
        assert!(requests[2].starts_with("POST /rotor/session/new "));
    }

    stop.store(true, Ordering::Release);
    server.join().unwrap();
}

#[test]
fn rotor_payload_and_ids_are_constrained() {
    let (body, seeds) = rotor_seed_payload(RotorSeed::Track("ym:123")).unwrap();
    assert_eq!(
        body,
        json!({"seeds":["track:123", "settingLanguage:russian"], "includeWaveModel":true, "incognito":true})
    );
    assert_eq!(seeds[0], "track:123");
    assert_eq!(
        rotor_seed_payload(RotorSeed::Artist("42")).unwrap().1[0],
        "artist:42"
    );
    for id in ["", "ym:", "12/3", " 123", "123?x"] {
        assert!(rotor_seed_payload(RotorSeed::Track(id)).is_err());
    }
    for id in ["", ".", "..", "a/b", "a%2fb", "a?b", "a#b", "a b", "a\\b"] {
        assert!(!valid_rotor_session_id(id));
    }
    assert!(valid_rotor_session_id("abc-123_X"));
}

#[test]
fn rotor_page_requires_acknowledgement_and_preserves_response() {
    let seeds = vec!["track:123".to_owned(), "settingLanguage:russian".to_owned()];
    let response = json!({"result":{"radioSessionId":"session-1", "acceptedSeeds":["track:123", "settingLanguage:russian", {"other":true}], "sequence":[{"track":{"id":1,"title":"Song","available":true}}, {"track":{"id":2,"title":"Unavailable","available":false}}]}});
    let page = parse_rotor_page(&response, None, Some(&seeds)).unwrap();
    assert_eq!(page.session_id, "session-1");
    assert_eq!(
        page.accepted_seeds.unwrap(),
        response["result"]["acceptedSeeds"]
            .as_array()
            .unwrap()
            .clone()
    );
    assert_eq!(page.raw_count, 2);
    assert_eq!(page.tracks.len(), 1);
    assert!(!page.terminated);
    let mut actual_shape = response.clone();
    actual_shape["result"]["acceptedSeeds"] = json!([
        {"type":"settingLanguage", "value":"russian"},
        {"type":"track", "value":"123"}
    ]);
    assert!(parse_rotor_page(&actual_shape, None, Some(&seeds)).is_ok());
    actual_shape["result"]["acceptedSeeds"] = json!([
        {"type":"artist", "value":"42"},
        {"type":"settingLanguage", "value":"russian"}
    ]);
    let artist_seeds = vec!["artist:42".to_owned(), "settingLanguage:russian".to_owned()];
    assert!(parse_rotor_page(&actual_shape, None, Some(&artist_seeds)).is_ok());
    for accepted in [
        json!([]),
        json!(["track:123"]),
        json!([{"seed":"track:123"}, "settingLanguage:russian"]),
        json!([{"type":"track", "value":"123"}, {"type":"settingLanguage", "value":"not-russian"}]),
        Value::Null,
    ] {
        let mut bad = response.clone();
        bad["result"]["acceptedSeeds"] = accepted;
        assert!(parse_rotor_page(&bad, None, Some(&seeds)).is_err());
    }
    let ended = parse_rotor_page(
        &json!({"result":{"unknownSession":true}}),
        Some("abc"),
        None,
    )
    .unwrap();
    assert!(ended.terminated);
    assert_eq!(ended.raw_count, 0);
    assert!(ended.accepted_seeds.is_none());
    assert!(parse_rotor_page(
        &json!({"result":{"radioSessionId":"other", "sequence":[]}}),
        Some("abc"),
        None
    )
    .is_err());
    assert!(parse_rotor_page(
        &json!({"result":{"radioSessionId":"../bad", "sequence":[]}}),
        None,
        None
    )
    .is_err());
}

#[test]
fn preserves_structured_artist_credits() {
    let track = parse_track(&json!({
        "id": 1, "title": "Song", "available": true,
        "artists": [
            {"id": 42, "name": "Earth, Wind & Fire"},
            {"id": "99", "name": "Guest"},
            {"name": "No ID"},
            {"id": 100, "name": "  "}
        ]
    }))
    .unwrap();
    assert_eq!(track.artist_id.as_deref(), Some("42"));
    assert_eq!(
        track.artist_credits,
        vec![
            ArtistCredit {
                name: "Earth, Wind & Fire".into(),
                id: Some("42".into())
            },
            ArtistCredit {
                name: "Guest".into(),
                id: Some("99".into())
            },
            ArtistCredit {
                name: "No ID".into(),
                id: None
            },
        ]
    );
    let serialized = serde_json::to_value(&track).unwrap();
    let restored: Track = serde_json::from_value(serialized).unwrap();
    assert_eq!(restored.artist_credits, track.artist_credits);
    let identity =
        crate::recommendations::models::TrackIdentity::from_source_track(&track, "yandex");
    assert_eq!(identity.artists.len(), 3);
    assert_eq!(identity.artists[0].name, "Earth, Wind & Fire");
    assert_eq!(identity.artists[1].id.0, "bzd:artist:yandex:99");
    assert!(identity.artists[2].external_refs.is_empty());
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn live_recent_artist_tracks() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let source = YandexSource::new().unwrap();
        let result = source.search_catalog("noize mc", 20).await.unwrap();
        let Some(SearchItem::Artist(artist)) = result.best else {
            panic!("artist not found")
        };
        let tracks = source.artist_recent_tracks(&artist.id).await.unwrap();
        assert!(!tracks.is_empty(), "no recent tracks returned");
        eprintln!(
            "{}: {} tracks; first: {}",
            artist.name,
            tracks.len(),
            tracks[0].title
        );
    });
}

#[test]
fn parses_real_search_fixtures() {
    for (fixture, intent) in [
        (
            include_str!("../../../tests/fixtures/yandex-eminem.json"),
            "artist",
        ),
        (
            include_str!("../../../tests/fixtures/yandex-stan.json"),
            "track",
        ),
        (
            include_str!("../../../tests/fixtures/yandex-kino-cyrillic.json"),
            "artist",
        ),
        (
            include_str!("../../../tests/fixtures/yandex-queen.json"),
            "artist",
        ),
    ] {
        let data: Value = serde_json::from_str(fixture).unwrap();
        let result = parse_search(&data, "");
        assert_eq!(result.intent, intent);
        assert!(result.best.is_some());
        assert!(!result.tracks.is_empty());
        assert!(!result.artists.is_empty());
        assert!(!result.albums.is_empty());
    }
}

#[test]
fn normalizes_and_swaps_keyboard_layout() {
    assert_eq!(normalize_query("  ＥＭＩＮＥＭ\tЁж  "), "eminem еж");
    assert_eq!(swap_layout("уьштуь"), "eminem");
    assert_eq!(swap_layout("eminem"), "уьштуь");
}

#[test]
fn exact_artist_takes_priority_over_other_best() {
    let data = json!({"result": {"best": {"type":"track", "result": {"id":1,"title":"Name","available":true}}, "artists":{"results":[{"id":2,"name":"Три дня дождя"}]}, "tracks":{"results":[]}, "albums":{"results":[]}}});
    let result = parse_search(&data, "ТРИ ДНЯ ДОЖДЯ");
    assert_eq!(result.intent, "artist");
    assert!(matches!(result.best, Some(SearchItem::Artist(_))));
    let real: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/yandex-tri-dnya-dozhdya.json"
    ))
    .unwrap();
    let result = parse_search(&real, "три дня дождя");
    assert_eq!(result.intent, "artist");
    assert!(
        matches!(result.best, Some(SearchItem::Artist(artist)) if normalize_query(&artist.name) == "три дня дождя")
    );
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn live_search_checklist() {
    let soundcloud = crate::sources::soundcloud::SoundCloudSource::new().unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let yandex = std::sync::Arc::new(YandexSource::new().unwrap());
        for query in [
            "eminem",
            "эминем",
            "stan",
            "eminem stan",
            "уьштуь",
            "кино",
            "kino",
            "queen",
            "dua lipa",
            "emenim",
            "asdfgh",
        ] {
            let started = std::time::Instant::now();
            let ym_source = yandex.clone();
            let ym = tokio::spawn(async move {
                let result = tokio::time::timeout(
                    Duration::from_secs(3),
                    ym_source.search_catalog(query, 20),
                )
                .await;
                (started.elapsed().as_millis(), result)
            });
            let sc =
                tokio::time::timeout(Duration::from_secs(4), soundcloud.search(query, 20)).await;
            let (first_ms, ym) = ym.await.unwrap();
            match ym {
                Ok(Ok(ym)) => {
                    let best = match &ym.best {
                        Some(SearchItem::Artist(artist)) => artist.name.as_str(),
                        Some(SearchItem::Track(track)) => track.title.as_str(),
                        Some(SearchItem::Album(album)) => album.title.as_str(),
                        None => "-",
                    };
                    let sc_count = match sc {
                        Ok(Ok(tracks)) => tracks.len().to_string(),
                        _ => "error".into(),
                    };
                    eprintln!(
                        "{query} | {} | {} | {} | {} | {} | {} | {} | {best}",
                        ym.intent,
                        ym.tracks.len(),
                        ym.artists.len(),
                        ym.albums.len(),
                        sc_count,
                        first_ms,
                        started.elapsed().as_millis()
                    );
                }
                _ => eprintln!(
                    "{query} | yandex error | full_ms={}",
                    started.elapsed().as_millis()
                ),
            }
        }
    });
}

#[test]
#[ignore = "requires Yandex Music credentials in the OS credential store and network access"]
fn live_search_all_shapes() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let source = YandexSource::new().unwrap();
        for query in ["eminem", "stan", "кино", "queen", "три дня дождя"] {
            let started = std::time::Instant::now();
            let response = source
                .api_get(
                    "/search",
                    &[("text", query), ("type", "all"), ("page", "0")],
                )
                .await;
            let response = match response {
                Ok(value) => value,
                Err(err) => {
                    eprintln!("{query}: {err}");
                    continue;
                }
            };
            let result = &response["result"];
            let count = |kind: &str| result[kind]["results"].as_array().map_or(0, Vec::len);
            eprintln!(
                "{query}: best={}, tracks={}, artists={}, albums={}, elapsed_ms={}",
                result["best"]["type"].as_str().unwrap_or("none"),
                count("tracks"),
                count("artists"),
                count("albums"),
                started.elapsed().as_millis()
            );
            fn catalog_fields(value: &Value) -> Value {
                match value {
                    Value::Object(map) => Value::Object(
                        map.iter()
                            .filter(|(key, _)| {
                                matches!(
                                    key.as_str(),
                                    "result"
                                        | "best"
                                        | "type"
                                        | "tracks"
                                        | "artists"
                                        | "albums"
                                        | "results"
                                        | "id"
                                        | "title"
                                        | "name"
                                        | "available"
                                        | "durationMs"
                                        | "coverUri"
                                        | "year"
                                )
                            })
                            .map(|(key, value)| (key.clone(), catalog_fields(value)))
                            .collect(),
                    ),
                    Value::Array(values) => {
                        Value::Array(values.iter().map(catalog_fields).collect())
                    }
                    other => other.clone(),
                }
            }
            let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
            std::fs::create_dir_all(&directory).unwrap();
            let filename = match query {
                "кино" => "kino-cyrillic",
                "три дня дождя" => "tri-dnya-dozhdya",
                other => other,
            };
            std::fs::write(
                directory.join(format!("yandex-{filename}.json")),
                serde_json::to_vec_pretty(&catalog_fields(&response)).unwrap(),
            )
            .unwrap();
        }
    });
}

#[test]
fn parses_track_release_year_when_available() {
    let track = parse_track(&json!({"id":123,"title":"Song","available":true,
        "albums":[{"year":2021}]}))
    .unwrap();
    assert_eq!(track.release_year, Some(2021));
    let missing = parse_track(&json!({"id":123,"title":"Song","available":true})).unwrap();
    assert_eq!(missing.release_year, None);
}

#[test]
fn parses_available_track_and_stable_id() {
    let track = parse_track(&json!({"id":"123", "title":"Song", "artists":[{"id":42,"name":"Artist"}], "available":true, "durationMs":1234})).unwrap();
    assert_eq!(track.id, "ym:123");
    assert_eq!(track.artist, "Artist");
    assert_eq!(track.artist_id.as_deref(), Some("42"));
    assert!(track.avatar_url.is_none());
    assert_eq!(track.duration_ms, 1234);
    assert!(parse_track(&json!({"id":"123", "title":"Song", "available":false})).is_none());
    assert!(track_id("ym:123/other").is_none());
    assert!(track_id("sc:123").is_none());
}

#[test]
fn parses_yandex_track_and_album_genres() {
    let album_genre = parse_track(&json!({"id":123,"title":"Song","available":true,
        "albums":[{"genre":"rock"}]}))
    .unwrap();
    assert_eq!(album_genre.genres, ["rock"]);
    assert_eq!(album_genre.genre_source.as_deref(), Some("yandex"));
    assert_eq!(
        album_genre.genre_source_level,
        Some(GenreSourceLevel::Album)
    );
    let track_genre = parse_track(&json!({"id":123,"title":"Song","available":true,
        "genre":"hip-hop", "albums":[{"genre":"rock"}]}))
    .unwrap();
    assert_eq!(track_genre.genres, ["hip-hop"]);
    assert_eq!(
        track_genre.genre_source_level,
        Some(GenreSourceLevel::Track)
    );
    let identity =
        crate::recommendations::models::TrackIdentity::from_source_track(&album_genre, "yandex");
    assert_eq!(identity.genre_source_level, Some(GenreSourceLevel::Album));
    let missing = parse_track(&json!({"id":123,"title":"Song","available":true})).unwrap();
    assert!(missing.genres.is_empty());
    assert_eq!(missing.genre_source.as_deref(), Some("unknown"));
    assert_eq!(missing.genre_source_level, None);
    let blank = parse_track(&json!({"id":123,"title":"Song","available":true,
        "genre":" ", "albums":[{"genre":"rock"}]}))
    .unwrap();
    assert!(blank.genres.is_empty());
    assert_eq!(blank.genre_source_level, None);
}

#[test]
#[ignore = "requires Yandex Music credentials and network access"]
fn live_search_album_genre() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let source = YandexSource::new().unwrap();
        let response = source
            .api_get(
                "/search",
                &[("text", "queen"), ("type", "track"), ("page", "0")],
            )
            .await
            .unwrap();
        let tracks = response["result"]["tracks"]["results"].as_array().unwrap();
        let with_genre = tracks
            .iter()
            .filter_map(parse_track)
            .filter(|track| !track.genres.is_empty())
            .count();
        eprintln!("tracks with Yandex genre: {with_genre}/{}", tracks.len());
        assert!(with_genre > 0, "no genres returned by Yandex");
    });
}

#[test]
fn parses_artist_avatar_from_brief_info_cover() {
    let artist = json!({"cover":{"uri":"avatars.yandex.net/get-artist/%%"}});
    assert_eq!(
        parse_artist_avatar_url(&artist).as_deref(),
        Some("https://avatars.yandex.net/get-artist/200x200")
    );
    assert!(parse_artist_avatar_url(&json!({"cover":{"uri":"example.org/image"}})).is_none());
}

#[test]
fn yandex_cover_is_allowed_by_image_fetcher() {
    let track = parse_track(&json!({"id":"123", "title":"Song", "available":true,
        "coverUri":"music-avatars.music.yandex.net/get-music-content/cover/%%"}))
    .unwrap();
    let url = Url::parse(track.thumbnail_url.as_deref().unwrap()).unwrap();
    assert!(crate::commands::is_allowed_image_host(
        url.host_str().unwrap()
    ));
}

#[test]
#[ignore = "requires a Yandex Music account connected in the OS credential store and network access"]
fn live_search_resolve_and_range() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let source = YandexSource::new().unwrap();
        let tracks = source.search("Eminem Lose Yourself", 5).await.unwrap();
        assert!(!tracks.is_empty(), "search returned no playable tracks");
        let stream_client = Client::builder()
            .no_proxy()
            .user_agent("Yandex-Music-API")
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        let mut cover_ok = false;
        if let Some(cover) = tracks
            .iter()
            .find_map(|track| track.thumbnail_url.as_deref())
        {
            let cover_url = Url::parse(cover).unwrap();
            assert!(crate::commands::is_allowed_image_host(
                cover_url.host_str().unwrap()
            ));
            if let Ok(response) = stream_client.get(cover_url).send().await {
                cover_ok = response.status().is_success()
                    && response
                        .bytes()
                        .await
                        .map(|bytes| !bytes.is_empty())
                        .unwrap_or(false);
            }
        }
        assert!(cover_ok, "cover image request failed");
        let mut playable = false;
        for track in tracks {
            let stream = match source.resolve(&track.id).await {
                Ok(stream) => stream,
                Err(err) => {
                    eprintln!("resolve: {err}");
                    continue;
                }
            };
            let response = match stream_client
                .get(&stream.url)
                .header(reqwest::header::RANGE, "bytes=0-1023")
                .send()
                .await
            {
                Ok(response) => response,
                Err(_) => {
                    eprintln!("range: network error");
                    continue;
                }
            };
            eprintln!("range: HTTP {}", response.status());
            if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                playable = response
                    .bytes()
                    .await
                    .map(|bytes| !bytes.is_empty())
                    .unwrap_or(false);
                if playable {
                    break;
                }
            }
        }
        assert!(
            playable,
            "no result yielded a full stream with HTTP Range support"
        );
    });
}

#[test]
fn constructs_signed_link_and_rejects_untrusted_hosts() {
    let xml = "<download-info><host>storage.yandex.net</host><path>/abc</path><ts>123</ts><s>xyz</s></download-info>";
    let expected = "https://storage.yandex.net/get-mp3/f9a64526668963e5f6bcfca5348fed38/123/abc";
    assert_eq!(direct_link(xml).as_deref(), Some(expected));
    assert!(direct_link(&xml.replace("storage.yandex.net", "evil.example")).is_none());
    assert!(trusted_url("https://yandex.net.evil.example/x").is_none());
    assert!(trusted_url("http://storage.yandex.net/x").is_none());
}

#[test]
fn accepts_alphanumeric_timestamp_without_allowing_url_delimiters() {
    let xml = "<download-info><host>api.music.yandex.net</host><path>/abc</path><ts>Ab12cd34</ts><region>1</region><s>xyz</s></download-info>";
    let link = direct_link(xml).expect("alphanumeric timestamp should be accepted");
    assert!(link.contains("/Ab12cd34/abc"));
    for invalid in ["Ab/12", "Ab 12", "Ab?12", "Ab#12", "Ab%12", ""] {
        assert!(direct_link(&xml.replace("Ab12cd34", invalid)).is_none());
    }
}

#[test]
fn selects_only_available_full_mp3() {
    let entries = json!([
        {"codec":"mp3", "preview":false, "bitrateInKbps":128, "downloadInfoUrl":"https://storage.yandex.net/a"},
        {"codec":"mp3", "preview":true, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/b"},
        {"codec":"mp3", "preview":false, "available":false, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/c"},
        {"codec":"aac", "preview":false, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/d"},
        {"codec":"mp3", "preview":false, "bitrateInKbps":320, "downloadInfoUrl":"https://evil.example/e"}
    ]);
    assert_eq!(
        best_download(entries.as_array().unwrap()).unwrap()["bitrateInKbps"],
        128
    );
    assert!(best_download(&entries.as_array().unwrap()[1..]).is_none());
}
