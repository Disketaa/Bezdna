use super::*;
use std::io::Write as _;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};

const TOTAL: u64 = 200_000;

fn pattern() -> Vec<u8> {
    (0..TOTAL).map(|i| (i % 251) as u8).collect()
}

#[test]
fn initial_chunk_serves_reads_and_seeks_without_network() {
    let mut reader = HttpRangeReader {
        pool: HttpPool::new().unwrap(),
        url: "http://127.0.0.1:1/unreachable".into(),
        total: 4,
        pos: 0,
        buf: Vec::new(),
        buf_start: 0,
        seek_margin: 0,
        refresher: None,
        prefetch: VecDeque::new(),
        prefetch_blocks: 0,
    };
    reader.set_initial_chunk(vec![1, 2, 3, 4]);
    let mut bytes = [0; 2];
    reader.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, [1, 2]);
    reader.seek(SeekFrom::Start(1)).unwrap();
    reader.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, [2, 3]);
}

/** Minimal HTTP/1.1 range server. `/expired` answers 401 on the first request
and 206 afterwards; `/ok` aborts the first body mid-way to exercise retry. */
fn spawn_server(abort_first: bool) -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let body = pattern();
    std::thread::spawn(move || {
        let mut expired_seen = false;
        let mut aborted = false;
        while !stop_thread.load(Ordering::Acquire) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            request.extend_from_slice(&buf);
            let text = String::from_utf8_lossy(&request);
            let first = text.lines().next().unwrap_or("");
            let path = first.split_whitespace().nth(1).unwrap_or("");
            let range = text
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                .and_then(|l| l.split_once('='))
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_else(|| "bytes=0-0".to_string());
            let (start, end) = range
                .strip_prefix("bytes=")
                .and_then(|v| v.split_once('-'))
                .map(|(a, b)| (a.parse::<u64>().unwrap_or(0), b.parse::<u64>().unwrap_or(0)))
                .unwrap_or((0, 0));

            if path.starts_with("/expired") && !expired_seen && !(start == 0 && end == 0) {
                expired_seen = true;
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            if path.starts_with("/ok") && abort_first && !aborted {
                aborted = true;
                let end = ((start + 1024) as usize).min(body.len());
                let slice = &body[start as usize..end];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    TOTAL - 1,
                    TOTAL,
                    slice.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(slice);
                continue;
            }
            let end = end.min(TOTAL - 1);
            if start >= TOTAL || start > end {
                let head = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{TOTAL}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                continue;
            }
            let slice = &body[start as usize..=end as usize];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{TOTAL}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                slice.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(slice);
        }
    });
    (format!("http://{addr}/expired"), stop)
}

#[test]
#[ignore = "needs a no-proxy local client; system proxy intercepts 127.0.0.1"]
fn prefetch_and_expired_link_recovery() {
    let (url, stop) = spawn_server(true);
    let pool = HttpPool::new().expect("pool");
    let refresher_url = url.replace("/expired", "/ok");
    let refresher: UrlRefresher = Arc::new(move || Some(refresher_url.clone()));
    let mut reader =
        HttpRangeReader::new_with_options(url, pool, 0, Some(refresher), 1).expect("reader");
    let mut out = Vec::new();
    reader.read_to_end(&mut out).expect("read");
    stop.store(true, Ordering::Release);
    assert_eq!(
        out,
        pattern(),
        "prefetch + 401 refresh must deliver the full body"
    );
}
