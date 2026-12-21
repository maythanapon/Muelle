//! Claude Code's quota, with Claude Desktop's local reading as fallback.
//!
//! When Claude Code's access token has expired, Muelle refreshes it the way
//! Claude Code does and writes the new tokens back to the same file. Claude's
//! refresh tokens are single use, so a refresh kept only in memory would sign
//! Claude Code out.

use chrono::{DateTime, Utc};
use reqwest::{blocking::Client, header::CONTENT_TYPE};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{
    Provider, ProviderUsage, State, Window, auth, desktop, home, percent, ready, sign_in,
    unavailable,
};

const USAGE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
/// Claude Code's own token endpoint and public OAuth client.
const TOKEN_ENDPOINT: &str = "https://platform.claude.com/v1/oauth/token";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

pub(super) fn fetch_claude(client: &Client, desktop_active: bool) -> ProviderUsage {
    let config = env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let home = home();
    let Some(path) = auth::claude_path(config.as_deref(), home.as_deref()) else {
        return unavailable();
    };
    let fetched = fetch_claude_at(client, &path, USAGE_ENDPOINT, TOKEN_ENDPOINT);
    desktop::fallback(fetched, desktop_active, config.as_deref(), || {
        let roaming = env::var_os("APPDATA").map(PathBuf::from);
        let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        desktop::read(
            &path,
            home.as_deref(),
            roaming.as_deref(),
            local.as_deref(),
            SystemTime::now(),
        )
    })
}

pub(super) fn fetch_claude_at(
    client: &Client,
    path: &Path,
    endpoint: &str,
    token_endpoint: &str,
) -> ProviderUsage {
    let credentials = match auth::read_credentials(path, Provider::Claude) {
        Ok(value) => value,
        Err(state) => {
            return ProviderUsage {
                state,
                ..Default::default()
            };
        }
    };
    let Some(token) = credentials
        .pointer("/claudeAiOauth/accessToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
    else {
        return sign_in();
    };
    // Claude Code refreshes this token only while it runs from the command
    // line (not inside Claude Desktop). Sending it expired only earned 401s
    // and then 429s every 5 minutes, so refresh it first.
    let expired = credentials
        .pointer("/claudeAiOauth/expiresAt")
        .and_then(Value::as_i64)
        .is_some_and(|expiry_ms| expiry_ms <= Utc::now().timestamp_millis());
    let refreshed;
    let token = if expired {
        match refresh(client, path, &credentials, token_endpoint) {
            Ok(fresh) => {
                refreshed = fresh;
                refreshed.as_str()
            }
            Err(state) => {
                return ProviderUsage {
                    state,
                    ..Default::default()
                };
            }
        }
    } else {
        token
    };
    let Ok(response) = client
        .get(endpoint)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
    else {
        return unavailable();
    };
    let value = match auth::response_json(response, Provider::Claude) {
        Ok(value) => value,
        Err(state) => {
            return ProviderUsage {
                state,
                ..Default::default()
            };
        }
    };
    let windows = parse_claude(&value);
    if windows.is_empty() {
        unavailable()
    } else {
        ready(windows)
    }
}

/// Trades the stored refresh token for a new access token and saves both.
/// Returns the access token to use for this reading.
fn refresh(
    client: &Client,
    path: &Path,
    credentials: &Value,
    token_endpoint: &str,
) -> Result<String, State> {
    let Some(refresh_token) = credentials
        .pointer("/claudeAiOauth/refreshToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
    else {
        return Err(State::SignIn);
    };
    let mut body = serde_json::json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": CLIENT_ID,
    });
    if let Some(scopes) = credentials
        .pointer("/claudeAiOauth/scopes")
        .and_then(Value::as_array)
    {
        let scopes: Vec<&str> = scopes.iter().filter_map(Value::as_str).collect();
        if !scopes.is_empty() {
            body["scope"] = Value::from(scopes.join(" "));
        }
    }
    let body = serde_json::to_vec(&body).map_err(|_| State::Unavailable)?;
    let response = client
        .post(token_endpoint)
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .map_err(|_| State::Unavailable)?;
    let status = response.status();
    if !status.is_success() {
        // Never record tokens, response bodies, account names or paths.
        muelle_shell::log::line(&format!(
            "uso IA {}: renovación de sesión HTTP {}",
            Provider::Claude.name(),
            status.as_u16()
        ));
        // 400 invalid_grant: the refresh token was revoked or already used.
        return Err(if matches!(status.as_u16(), 400 | 401) {
            State::SignIn
        } else {
            State::Unavailable
        });
    }
    let value = auth::response_json(response, Provider::Claude)?;
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or(State::Unavailable)?;
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds > 0)
        .ok_or(State::Unavailable)?;
    // Without a new refresh token, the old one stays valid (as Claude Code assumes).
    let new_refresh = value
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .unwrap_or(refresh_token);
    let expires_at = Utc::now().timestamp_millis() + expires_in * 1000;
    save(path, refresh_token, access_token, new_refresh, expires_at);
    Ok(access_token.to_owned())
}

/// Writes the refreshed tokens into Claude Code's file and keeps every other
/// field. Skipped when Claude Code refreshed the file meanwhile: its tokens
/// are newer than ours.
fn save(path: &Path, used_refresh: &str, access: &str, refresh: &str, expires_at: i64) {
    let Ok(mut current) = auth::read_credentials(path, Provider::Claude) else {
        return;
    };
    let Some(oauth) = current
        .get_mut("claudeAiOauth")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if oauth.get("refreshToken").and_then(Value::as_str) != Some(used_refresh) {
        return;
    }
    oauth.insert("accessToken".into(), Value::from(access));
    oauth.insert("refreshToken".into(), Value::from(refresh));
    oauth.insert("expiresAt".into(), Value::from(expires_at));
    let Ok(bytes) = serde_json::to_vec(&current) else {
        return;
    };
    // Write beside the file and swap it in, so Claude Code never reads half a file.
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".muelle.tmp");
    let temporary = PathBuf::from(temporary);
    let written = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        muelle_shell::log::line(&format!(
            "uso IA {}: no se pudo guardar la sesión renovada ({:?})",
            Provider::Claude.name(),
            error.kind()
        ));
    }
}

pub(super) fn parse_claude(value: &Value) -> Vec<Window> {
    [("five_hour", 300), ("seven_day", 10_080)]
        .into_iter()
        .filter_map(|(key, minutes)| {
            let entry = value.get(key)?;
            let used_percent = percent(entry.get("utilization")?)?;
            let resets_at = entry
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                .map(|time| time.with_timezone(&Utc));
            Some(Window {
                label: None,
                minutes,
                used_percent,
                resets_at,
            })
        })
        .collect()
}
