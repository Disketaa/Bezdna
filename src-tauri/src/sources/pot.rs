//! bgutil PO Token provider sidecar.
//!
//! The bgutil yt-dlp plugin needs a token server. This module owns that
//! process: it starts `node build/main.js` from the bundled server directory,
//! waits until the port accepts connections, and kills the child on drop.
//!
//! The provider is optional: when it is disabled or cannot be started, yt-dlp
//! still works for videos that do not require a PO Token.

use std::{
    path::PathBuf,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use tokio::process::{Child, Command};

use crate::error::AppError;

/// Default port of the bgutil token server.
pub const DEFAULT_PORT: u16 = 4416;

/// How long to wait for the server to accept connections.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

/// A cloneable handle to the token server process.
#[derive(Clone)]
pub struct PotProvider(Arc<Inner>);

struct Inner {
    server_dir: Option<PathBuf>,
    port: u16,
    child: Mutex<Option<Child>>,
    start_lock: tokio::sync::Mutex<()>,
    ready: AtomicBool,
}

impl PotProvider {
    pub fn new(server_dir: Option<PathBuf>, port: u16) -> Self {
        Self(Arc::new(Inner {
            server_dir,
            port,
            child: Mutex::new(None),
            start_lock: tokio::sync::Mutex::new(()),
            ready: AtomicBool::new(false),
        }))
    }

    pub fn port(&self) -> u16 {
        self.0.port
    }

    pub fn is_ready(&self) -> bool {
        self.0.ready.load(Ordering::Acquire)
    }

    /// Starts the server unless it is already running.
    ///
    /// Safe to call from multiple tasks: only one start attempt is performed.
    pub async fn ensure_ready(&self) -> Result<(), AppError> {
        if self.is_ready() {
            return Ok(());
        }
        let _guard = self.0.start_lock.lock().await;
        if self.is_ready() {
            return Ok(());
        }
        self.start().await?;
        self.0.ready.store(true, Ordering::Release);
        Ok(())
    }

    async fn start(&self) -> Result<(), AppError> {
        let Some(dir) = self.0.server_dir.as_deref() else {
            return Err(AppError::Source(
                "bgutil server directory is not configured".to_string(),
            ));
        };
        let entry = dir.join("build").join("main.js");
        if !entry.is_file() {
            return Err(AppError::Source(format!(
                "bgutil server entry not found: {}",
                entry.display()
            )));
        }

        let mut command = Command::new("node");
        command
            .arg(&entry)
            .arg("--port")
            .arg(self.0.port.to_string())
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        match command.spawn() {
            Ok(child) => {
                *self.0.child.lock().expect("pot child mutex poisoned") = Some(child);
            }
            Err(err) => {
                // Another instance may already own the port.
                if self.port_open().await {
                    return Ok(());
                }
                return Err(AppError::Source(format!(
                    "failed to spawn bgutil server ({}): {err}",
                    dir.display()
                )));
            }
        }

        if self.wait_for_port().await {
            return Ok(());
        }

        Err(AppError::Source(format!(
            "bgutil server did not open port {} within {}s",
            self.0.port,
            STARTUP_TIMEOUT.as_secs()
        )))
    }

    async fn wait_for_port(&self) -> bool {
        let deadline = tokio::time::Instant::now() + STARTUP_TIMEOUT;
        loop {
            if self.port_open().await {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn port_open(&self) -> bool {
        tokio::time::timeout(
            Duration::from_millis(500),
            tokio::net::TcpStream::connect(("127.0.0.1", self.0.port)),
        )
        .await
        .is_ok()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.start_kill();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_provider_reports_not_ready() {
        let provider = PotProvider::new(None, DEFAULT_PORT);
        assert!(!provider.is_ready());
        assert_eq!(provider.port(), DEFAULT_PORT);
    }
}
