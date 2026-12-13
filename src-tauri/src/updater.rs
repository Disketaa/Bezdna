use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::AppState;

const RELEASES_LATEST_URL: &str = "https://api.github.com/repos/Disketaa/Bezdna/releases/latest";
const RELEASES_WEB_LATEST_URL: &str = "https://github.com/Disketaa/Bezdna/releases/latest";
const USER_AGENT: &str = concat!("Bezdna/", env!("CARGO_PKG_VERSION"));

static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
static INSTALL_RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub size_mb: f64,
    pub date: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub stage: &'static str,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn parse_version_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn format_display_version(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if let Some((major, minor, patch)) = parse_version_tuple(trimmed) {
        if patch == 0 {
            return format!("{major}.{minor}");
        }
        return format!("{major}.{minor}.{patch}");
    }
    trimmed.to_string()
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_version_tuple(latest), parse_version_tuple(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn is_allowed_download_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("github.com") {
        return url.path().starts_with("/Disketaa/Bezdna/");
    }
    host.eq_ignore_ascii_case("objects.githubusercontent.com")
        || host.eq_ignore_ascii_case("release-assets.githubusercontent.com")
        || host.eq_ignore_ascii_case("github-releases.githubusercontent.com")
}

fn backup_path_for(exe_path: &std::path::Path) -> Option<PathBuf> {
    let file_name = exe_path.file_name()?.to_string_lossy();
    Some(exe_path.with_file_name(format!("{file_name}.old")))
}

fn temp_path_for(exe_path: &std::path::Path) -> PathBuf {
    exe_path.with_file_name("bezdna.update.tmp")
}

pub fn cleanup_old_executable() {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    if let Some(backup) = backup_path_for(&exe_path) {
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
    }
    let temp = temp_path_for(&exe_path);
    if temp.exists() {
        let _ = fs::remove_file(&temp);
    }
}

async fn fetch_latest_release_via_web(client: &Client) -> Result<Option<GitHubRelease>, String> {
    let response = client
        .get(RELEASES_WEB_LATEST_URL)
        .send()
        .await
        .map_err(|err| format!("web update check failed: {err}"))?;

    if response.status().as_u16() == 404 {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(format!(
            "github web releases returned {}",
            response.status()
        ));
    }

    let path = response.url().path();
    let Some(tag_name) = path
        .split("/releases/tag/")
        .nth(1)
        .map(|s| s.trim_end_matches('/'))
    else {
        return Ok(None);
    };
    if tag_name.is_empty() || !is_newer_version(tag_name, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }

    let download_url =
        format!("https://github.com/Disketaa/Bezdna/releases/download/{tag_name}/Bezdna.exe");
    let head = client
        .head(&download_url)
        .send()
        .await
        .map_err(|err| format!("asset head failed: {err}"))?;
    if !head.status().is_success() {
        return Ok(None);
    }

    let size = head.content_length().unwrap_or(0);
    Ok(Some(GitHubRelease {
        tag_name: tag_name.to_string(),
        draft: false,
        prerelease: false,
        published_at: None,
        assets: vec![GitHubAsset {
            name: "Bezdna.exe".to_string(),
            size,
            browser_download_url: download_url,
        }],
    }))
}

#[tauri::command]
pub async fn updater_check(state: State<'_, AppState>) -> Result<Option<UpdateInfo>, String> {
    let client = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|err| format!("http client error: {err}"))?;

    let core = state.core_async().await.map_err(|err| err.to_string())?;
    let release = core
        .pool
        .runtime()
        .spawn(async move {
            let response = client
                .get(RELEASES_LATEST_URL)
                .header("Accept", "application/vnd.github+json")
                .send()
                .await;

            match response {
                Ok(resp) if resp.status().as_u16() == 404 => {
                    Ok::<Option<GitHubRelease>, String>(None)
                }
                Ok(resp) if resp.status().is_success() => {
                    let parsed = resp
                        .json::<GitHubRelease>()
                        .await
                        .map_err(|err| format!("invalid release json: {err}"))?;
                    Ok(Some(parsed))
                }
                _ => fetch_latest_release_via_web(&client).await,
            }
        })
        .await
        .map_err(|err| format!("updater task failed: {err}"))??;

    let Some(release) = release else {
        return Ok(None);
    };

    if release.draft || release.prerelease {
        return Ok(None);
    }

    if !is_newer_version(&release.tag_name, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }

    let asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("bezdna.exe"))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        });

    let Some(asset) = asset else {
        return Ok(None);
    };

    if !is_allowed_download_url(&asset.browser_download_url) {
        return Err("disallowed update download host".to_string());
    }

    let date = release
        .published_at
        .as_deref()
        .and_then(|s| s.get(..10))
        .unwrap_or("")
        .to_string();

    Ok(Some(UpdateInfo {
        version: format_display_version(&release.tag_name),
        download_url: asset.browser_download_url.clone(),
        size_bytes: asset.size,
        size_mb: asset.size as f64 / (1024.0 * 1024.0),
        date,
    }))
}

#[tauri::command]
pub fn updater_cancel() -> Result<(), String> {
    CANCEL_REQUESTED.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub async fn updater_install(
    app: AppHandle,
    state: State<'_, AppState>,
    download_url: String,
) -> Result<(), String> {
    if !is_allowed_download_url(&download_url) {
        return Err("disallowed update download host".to_string());
    }

    if INSTALL_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("update already in progress".to_string());
    }
    CANCEL_REQUESTED.store(false, Ordering::SeqCst);

    let result = run_install(&app, &state, download_url).await;
    INSTALL_RUNNING.store(false, Ordering::SeqCst);
    result
}

async fn run_install(
    app: &AppHandle,
    state: &State<'_, AppState>,
    download_url: String,
) -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|err| format!("failed to locate current exe: {err}"))?;
    let temp_exe = temp_path_for(&current_exe);
    let backup_exe = backup_path_for(&current_exe)
        .ok_or_else(|| "failed to resolve executable backup path".to_string())?;

    let client = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|err| format!("http client error: {err}"))?;

    let app_handle = app.clone();
    let temp_for_task = temp_exe.clone();

    let core = state.core_async().await.map_err(|err| err.to_string())?;
    let download_result = core
        .pool
        .runtime()
        .spawn(async move {
            let mut response = client
                .get(&download_url)
                .send()
                .await
                .map_err(|err| format!("download failed: {err}"))?;

            if !response.status().is_success() {
                return Err(format!("download returned {}", response.status()));
            }

            let total_bytes = response.content_length().unwrap_or(0);
            let mut file = File::create(&temp_for_task)
                .map_err(|err| format!("failed to create temp file: {err}"))?;

            let mut downloaded_bytes: u64 = 0;
            let mut last_emit = Instant::now() - Duration::from_millis(100);
            let mut last_percent: u8 = 255;

            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|err| format!("download interrupted: {err}"))?
            {
                if CANCEL_REQUESTED.load(Ordering::SeqCst) {
                    drop(file);
                    let _ = fs::remove_file(&temp_for_task);
                    return Err("cancelled".to_string());
                }

                file.write_all(&chunk)
                    .map_err(|err| format!("failed to write update file: {err}"))?;
                downloaded_bytes += chunk.len() as u64;

                let percent = downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(total_bytes)
                    .map_or(0, |p| p.min(100) as u8);

                if percent != last_percent || last_emit.elapsed() >= Duration::from_millis(50) {
                    last_percent = percent;
                    last_emit = Instant::now();
                    let _ = app_handle.emit(
                        "updater:progress",
                        UpdateProgress {
                            stage: "downloading",
                            downloaded_bytes,
                            total_bytes,
                            percent,
                        },
                    );
                }
            }

            file.flush()
                .map_err(|err| format!("failed to flush update file: {err}"))?;
            Ok::<u64, String>(downloaded_bytes)
        })
        .await
        .map_err(|err| format!("download task failed: {err}"))?;

    let downloaded_bytes = match download_result {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_file(&temp_exe);
            return Err(err);
        }
    };

    let _ = app.emit(
        "updater:progress",
        UpdateProgress {
            stage: "installing",
            downloaded_bytes,
            total_bytes: downloaded_bytes,
            percent: 100,
        },
    );

    if backup_exe.exists() {
        let _ = fs::remove_file(&backup_exe);
    }

    if let Err(err) = fs::rename(&current_exe, &backup_exe) {
        let _ = fs::remove_file(&temp_exe);
        return Err(format!("failed to stage current executable: {err}"));
    }

    if let Err(err) = fs::rename(&temp_exe, &current_exe) {
        let _ = fs::rename(&backup_exe, &current_exe);
        let _ = fs::remove_file(&temp_exe);
        return Err(format!("failed to replace executable: {err}"));
    }

    if let Err(err) = Command::new(&current_exe).spawn() {
        return Err(format!("updated, but failed to relaunch: {err}"));
    }

    let app_for_exit = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        app_for_exit.exit(0);
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_with_and_without_patch() {
        assert!(is_newer_version("v0.2", "0.1.0"));
        assert!(is_newer_version("0.2.1", "0.2.0"));
        assert!(is_newer_version("v1.0", "0.9.0"));
        assert!(!is_newer_version("v0.1", "0.1.0"));
        assert!(!is_newer_version("v0.1.0", "0.2.0"));
    }

    #[test]
    fn formats_display_version_without_zero_patch() {
        assert_eq!(format_display_version("v0.2"), "0.2");
        assert_eq!(format_display_version("v0.2.0"), "0.2");
        assert_eq!(format_display_version("v1.2.3"), "1.2.3");
    }

    #[test]
    fn validates_github_download_urls() {
        assert!(is_allowed_download_url(
            "https://github.com/Disketaa/Bezdna/releases/download/v0.2/bezdna.exe"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-2e65be/bezdna.exe"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/Disketaa/Bezdna/releases/download/v0.2/bezdna.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/other/repo/releases/download/v0.2/bezdna.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://evil.example.com/bezdna.exe"
        ));
    }
}
