/*! Yandex Device Flow. OAuth tokens never leave the backend or enter configuration. */
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::{db::Database, AppState};
use serde::{Deserialize, Serialize};
use tauri::State;
use tokio::time::Instant;

const SERVICE: &str = "bezdna";
const ACCOUNT: &str = "yandex-music";

#[derive(Clone, Serialize)]
pub struct AuthStatus {
    status: &'static str,
    message: &'static str,
    verification_url: Option<String>,
    user_code: Option<String>,
}

impl AuthStatus {
    fn new(status: &'static str, message: &'static str) -> Self {
        Self {
            status,
            message,
            verification_url: None,
            user_code: None,
        }
    }
}

struct FlowState {
    generation: u64,
    status: AuthStatus,
}

fn state() -> &'static Mutex<FlowState> {
    static STATE: OnceLock<Mutex<FlowState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(FlowState {
            generation: 0,
            status: AuthStatus::new("idle", "Not connected"),
        })
    })
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| "Credential storage unavailable".into())
}

/** Backend-only access for the Yandex source. Never expose this through IPC or logs. */
pub fn yandex_token() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err("Credential storage unavailable".into()),
    }
}

#[derive(Deserialize)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_url: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    error: Option<String>,
}

fn set_if_current(generation: u64, status: AuthStatus) {
    let mut state = state().lock().unwrap();
    if state.generation == generation {
        state.status = status;
    }
}

#[tauri::command]
pub async fn yandex_auth_start(app: State<'_, AppState>) -> Result<AuthStatus, String> {
    let core = app.core_async().await.map_err(|err| err.to_string())?;
    let generation = {
        let mut state = state().lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.status = AuthStatus::new("starting", "Requesting a sign-in code...");
        state.generation
    };
    tauri::async_runtime::spawn(run_flow(generation, core.db.clone()));
    Ok(state().lock().unwrap().status.clone())
}

#[tauri::command]
pub async fn yandex_auth_status() -> Result<AuthStatus, String> {
    let status = state().lock().unwrap().status.clone();
    if status.status == "idle" {
        return Ok(if yandex_token()?.is_some() {
            AuthStatus::new("connected", "Connected")
        } else {
            status
        });
    }
    Ok(status)
}

#[tauri::command]
pub async fn yandex_auth_open_browser() -> Result<(), String> {
    let url = {
        let state = state().lock().unwrap();
        if state.status.status != "pending" {
            return Err("No active sign-in request".into());
        }
        state
            .status
            .verification_url
            .clone()
            .ok_or("No verification link")?
    };
    open::that(url).map_err(|_| "Could not open the default browser".into())
}

#[tauri::command]
pub async fn yandex_auth_disconnect(app: State<'_, AppState>) -> Result<AuthStatus, String> {
    let core = app.core_async().await.map_err(|err| err.to_string())?;
    let mut state = state().lock().unwrap();
    state.generation = state.generation.wrapping_add(1);
    state.status = AuthStatus::new("idle", "Not connected");
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {
            clear_provider_cache(&core.db);
            Ok(state.status.clone())
        }
        Err(_) => {
            state.status = AuthStatus::new("error", "Could not remove saved credentials");
            Err("Could not remove saved credentials".into())
        }
    }
}

fn clear_provider_cache(db: &Database) {
    if let Err(err) = db.with_conn(|conn| {
        conn.execute("DELETE FROM provider_track_mappings", [])?;
        Ok(())
    }) {
        tracing::warn!(error = %err, "could not clear provider mapping cache");
    }
}

async fn run_flow(generation: u64, db: Database) {
    let result = device_flow(generation, db).await;
    if let Err(message) = result {
        set_if_current(generation, AuthStatus::new("error", message));
    }
}

fn oauth_var(
    runtime: Result<String, std::env::VarError>,
    embedded: Option<&'static str>,
) -> Option<String> {
    runtime
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            embedded
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned)
        })
}

async fn device_flow(generation: u64, db: Database) -> Result<(), &'static str> {
    let client_id = oauth_var(
        std::env::var("YANDEX_OAUTH_CLIENT_ID"),
        option_env!("YANDEX_OAUTH_CLIENT_ID"),
    )
    .ok_or("Set YANDEX_OAUTH_CLIENT_ID to configure Yandex sign-in")?;
    let client_secret = oauth_var(
        std::env::var("YANDEX_OAUTH_CLIENT_SECRET"),
        option_env!("YANDEX_OAUTH_CLIENT_SECRET"),
    )
    .ok_or("Set YANDEX_OAUTH_CLIENT_SECRET to configure Yandex sign-in")?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Could not initialize network client")?;
    let device_id = uuid::Uuid::new_v4().simple().to_string();
    let response = client
        .post("https://oauth.yandex.ru/device/code")
        .form(&[
            ("client_id", client_id.as_str()),
            ("device_id", &device_id[..10]),
            ("device_name", "YandexMusicAPI"),
        ])
        .send()
        .await
        .map_err(|_| "Could not reach Yandex authorization")?;
    if !response.status().is_success() {
        return Err("Yandex could not issue a sign-in code");
    }
    let code: DeviceCode = response
        .json()
        .await
        .map_err(|_| "Invalid response from Yandex")?;
    let url = url::Url::parse(&code.verification_url).map_err(|_| "Invalid verification link")?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("oauth.yandex.ru" | "oauth.yandex.com" | "ya.ru")
        )
        || url.path() != "/device"
        || url.query().is_some()
        || url.fragment().is_some()
        || !(1..=16).contains(&code.user_code.len())
        || !code
            .user_code
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || code.device_code.is_empty()
        || code.expires_in == 0
    {
        return Err("Invalid response from Yandex");
    }
    let deadline = Instant::now() + Duration::from_secs(code.expires_in.min(3600));
    let mut interval = Duration::from_secs(code.interval.clamp(1, 3601));
    set_if_current(
        generation,
        AuthStatus {
            status: "pending",
            message: "Enter the code on Yandex and confirm access",
            verification_url: Some(code.verification_url),
            user_code: Some(code.user_code),
        },
    );
    loop {
        if state().lock().unwrap().generation != generation {
            return Ok(());
        }
        let response = tokio::time::timeout_at(
            deadline,
            client
                .post("https://oauth.yandex.ru/token")
                .form(&[
                    ("grant_type", "device_code"),
                    ("code", &code.device_code),
                    ("client_id", client_id.as_str()),
                    ("client_secret", client_secret.as_str()),
                ])
                .send(),
        )
        .await
        .map_err(|_| "Sign-in code expired. Please try again")?
        .map_err(|_| "Could not reach Yandex authorization")?;
        let result: TokenResponse = tokio::time::timeout_at(deadline, response.json())
            .await
            .map_err(|_| "Sign-in code expired. Please try again")?
            .map_err(|_| "Invalid response from Yandex")?;
        if let Some(token) = result.access_token.filter(|s| !s.is_empty()) {
            let mut state = state().lock().unwrap();
            if state.generation != generation {
                return Ok(());
            }
            entry()
                .map_err(|_| "Credential storage unavailable")?
                .set_password(&token)
                .map_err(|_| "Could not securely save credentials")?;
            clear_provider_cache(&db);
            state.status = AuthStatus::new("connected", "Connected");
            return Ok(());
        }
        match result.error.as_deref() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += Duration::from_secs(5),
            Some("access_denied") => return Err("Authorization was denied"),
            Some("expired_token") => return Err("Sign-in code expired. Please try again"),
            _ => return Err("Yandex authorization failed. Please try again"),
        }
        if Instant::now() + interval >= deadline {
            tokio::time::sleep_until(deadline).await;
            return Err("Sign-in code expired. Please try again");
        }
        tokio::time::sleep(interval).await;
    }
}
