use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;

use crate::error::AppError;

pub struct ReadySlot<T> {
    value: OnceLock<Result<T, String>>,
    notify: tokio::sync::Notify,
    condvar: Condvar,
    done: Mutex<bool>,
}

impl<T> Default for ReadySlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ReadySlot<T> {
    pub fn new() -> Self {
        Self {
            value: OnceLock::new(),
            notify: tokio::sync::Notify::new(),
            condvar: Condvar::new(),
            done: Mutex::new(false),
        }
    }

    pub fn set(&self, result: Result<T, String>) {
        let _ = self.value.set(result);
        if let Ok(mut guard) = self.done.lock() {
            *guard = true;
            self.condvar.notify_all();
        }
        self.notify.notify_waiters();
    }

    pub fn get_ready(&self) -> Option<&T> {
        self.value.get().and_then(|res| res.as_ref().ok())
    }

    pub fn wait(&self) -> Result<&T, AppError> {
        if let Some(res) = self.value.get() {
            return res.as_ref().map_err(|err| AppError::Source(err.clone()));
        }
        if let Ok(mut guard) = self.done.lock() {
            while !*guard {
                guard = match self.condvar.wait(guard) {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        }
        match self.value.get() {
            Some(Ok(val)) => Ok(val),
            Some(Err(err)) => Err(AppError::Source(err.clone())),
            None => Err(AppError::Source("backend initialization incomplete".into())),
        }
    }

    pub async fn wait_async(&self) -> Result<&T, AppError> {
        loop {
            let notified = self.notify.notified();
            if let Some(res) = self.value.get() {
                return res.as_ref().map_err(|err| AppError::Source(err.clone()));
            }
            notified.await;
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::ReadySlot;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn ready_slot_separates_pending_ready_and_error_states() {
        let slot: Arc<ReadySlot<u32>> = Arc::new(ReadySlot::new());
        assert!(slot.get_ready().is_none());
        let waiter = Arc::clone(&slot);
        let handle = std::thread::spawn(move || waiter.wait().copied());
        std::thread::sleep(Duration::from_millis(15));
        slot.set(Ok(42));
        assert_eq!(handle.join().unwrap().unwrap(), 42);
        assert_eq!(slot.get_ready(), Some(&42));

        let err_slot: ReadySlot<u32> = ReadySlot::new();
        err_slot.set(Err("db failed".into()));
        assert!(err_slot.get_ready().is_none());
        assert!(err_slot.wait().is_err());
    }

    #[tokio::test]
    async fn ready_slot_wait_async_wakes_on_completion() {
        let slot: Arc<ReadySlot<&'static str>> = Arc::new(ReadySlot::new());
        let setter = Arc::clone(&slot);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            setter.set(Ok("hydrated"));
        });
        assert_eq!(*slot.wait_async().await.unwrap(), "hydrated");
    }
}
