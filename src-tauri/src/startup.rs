use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START_INSTANT: OnceLock<Instant> = OnceLock::new();
static MARKS: OnceLock<Mutex<Vec<(String, f64)>>> = OnceLock::new();

pub fn init_clock() {
    let _ = START_INSTANT.set(Instant::now());
    let _ = MARKS.set(Mutex::new(Vec::new()));
}

pub fn elapsed_ms() -> f64 {
    START_INSTANT
        .get()
        .map(|start| start.elapsed().as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

pub fn mark(stage: &str) -> f64 {
    let ms = elapsed_ms();
    if let Some(marks) = MARKS.get() {
        if let Ok(mut guard) = marks.lock() {
            guard.push((stage.to_string(), ms));
        }
    }
    if std::env::var_os("BEZDNA_STARTUP_BENCH").is_some() {
        tracing::info!(stage, elapsed_ms = ms, "startup milestone");
    }
    ms
}

pub fn dump_bench_json(extra: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(marks) = MARKS.get() {
        if let Ok(guard) = marks.lock() {
            for (stage, ms) in guard.iter() {
                parts.push(format!("\"{stage}\":{ms:.2}"));
            }
        }
    }
    if let Some(extra) = extra {
        parts.push(format!("\"extra\":{extra}"));
    }
    format!("{{{}}}", parts.join(","))
}

#[tauri::command]
pub fn startup_mark(app: tauri::AppHandle, stage: String, frontend_ms: Option<f64>) -> f64 {
    let ms = elapsed_ms();
    if let Some(marks) = MARKS.get() {
        if let Ok(mut guard) = marks.lock() {
            guard.push((stage.clone(), ms));
            if let Some(fe_ms) = frontend_ms {
                guard.push((format!("{stage}_fe"), fe_ms));
            }
        }
    }
    if let Some(mode) = std::env::var_os("BEZDNA_STARTUP_BENCH") {
        tracing::info!(stage = %stage, elapsed_ms = ms, frontend_ms = ?frontend_ms, "startup milestone");
        if stage == "bench_done" {
            println!("[startup-bench] {}", dump_bench_json(None));
            if mode == "exit" {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    handle.exit(0);
                });
            }
        }
    }
    ms
}
