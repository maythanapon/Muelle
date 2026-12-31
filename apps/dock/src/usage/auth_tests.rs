//! Synthetic credentials and loopback HTTP only; never read a user's session.
use super::*;
use super::{
    claude::fetch_claude_at, clients::ActiveClients, gemini::fetch_gemini_cli_at, monitor::merge,
};
use reqwest::blocking::Client;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

struct Credentials(PathBuf);
impl Credentials {
    fn new(value: &Value) -> anyhow::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "muelle-usage-auth-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, serde_json::to_vec(value)?)?;
        Ok(Self(path))
    }
}
impl Drop for Credentials {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct Server {
    endpoint: String,
    thread: Option<thread::JoinHandle<anyhow::Result<Vec<String>>>>,
}
impl Server {
    fn new(replies: Vec<(u16, Value)>) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let endpoint = format!("http://{}", listener.local_addr()?);
        let thread = thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, value) in replies {
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            if Instant::now() >= deadline {
                                return Ok(requests);
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                requests.push(read_request(&mut stream)?);
                let body = serde_json::to_vec(&value)?;
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )?;
                stream.write_all(&body)?;
            }
            Ok(requests)
        });
        Ok(Self {
            endpoint,
            thread: Some(thread),
        })
    }

    fn requests(mut self) -> anyhow::Result<Vec<String>> {
        self.thread
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing test server"))?
            .join()
            .map_err(|_| anyhow::anyhow!("test server panicked"))?
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> anyhow::Result<String> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 1024];
    while bytes.len() < 16384 {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let header = std::str::from_utf8(&bytes[..end])?;
            let length = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("Content-Length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                break;
            }
        }
    }
    Ok(String::from_utf8(bytes)?)
}

fn client() -> anyhow::Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?)
}

#[test]
fn claude_desktop_without_cli_credentials_does_not_contact_quota_service() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let auth = Credentials::new(&serde_json::json!({}))?;
    let client = client()?;
    // An installed/running Desktop is not a Claude Code quota session.
    for present in [true, false] {
        if !present {
            fs::remove_file(&auth.0)?;
        }
        let fetched = fetch_claude_at(&client, &auth.0, &endpoint, &endpoint);
        assert!(fetched.state == State::SignIn);
        assert!(fetched.windows.is_empty());
        let mut previous = ready(vec![Window {
            label: None,
            minutes: 300,
            used_percent: 93,
            resets_at: None,
        }]);
        merge(&mut previous, fetched);
        assert!(
            previous.windows.is_empty(),
            "signed-out accounts must not retain old quotas"
        );
    }
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    Ok(())
}

#[test]
fn claude_authenticated_quota_fetch_preserves_zero_and_does_not_rewrite_session()
-> anyhow::Result<()> {
    let auth = Credentials::new(&serde_json::json!({"claudeAiOauth": {"accessToken": "fixture"}}))?;
    let before = fs::read(&auth.0)?;
    let server = Server::new(vec![(
        200,
        serde_json::json!({
            "five_hour": {"utilization": 0.0, "resets_at": Utc::now() + chrono::Duration::hours(5)},
            "seven_day": {"utilization": 93.0, "resets_at": Utc::now() + chrono::Duration::days(7)}
        }),
    )])?;
    let fetched = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(fetched.state == State::Ready);
    assert_eq!(fetched.compact_text(), "0%");
    assert_eq!(fetched.windows[1].used_percent, 93);
    assert!(
        fetched
            .windows
            .iter()
            .all(|window| window.resets_at.is_some())
    );
    assert_eq!(server.requests()?.len(), 1);
    assert_eq!(fs::read(&auth.0)?, before);
    Ok(())
}

#[test]
fn claude_forbidden_quota_is_not_a_logged_out_session() -> anyhow::Result<()> {
    let auth = Credentials::new(&serde_json::json!({"claudeAiOauth": {"accessToken": "fixture"}}))?;
    let server = Server::new(vec![(
        403,
        serde_json::json!({"error": {"type": "permission_error"}}),
    )])?;
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::Unavailable);
    assert_eq!(server.requests()?.len(), 1);
    Ok(())
}

#[test]
fn claude_expired_session_without_refresh_token_asks_to_sign_in_without_contacting_anyone()
-> anyhow::Result<()> {
    // Claude Code stops refreshing its file when it is not run from the
    // command line; the expired token got 429s and 401s every 5 minutes and
    // left the panel saying "Unavailable" instead of how to get it back.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let auth = Credentials::new(&serde_json::json!({"claudeAiOauth": {
        "accessToken": "fixture", "expiresAt": Utc::now().timestamp_millis() - 60_000
    }}))?;
    let before = fs::read(&auth.0)?;
    let usage = fetch_claude_at(&client()?, &auth.0, &endpoint, &endpoint);
    assert!(usage.state == State::SignIn);
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert_eq!(
        fs::read(&auth.0)?,
        before,
        "Muelle must not rewrite credentials"
    );
    Ok(())
}

fn expired_claude_session() -> Value {
    serde_json::json!({
        "claudeAiOauth": {
            "accessToken": "old-access",
            "refreshToken": "old-refresh",
            "expiresAt": Utc::now().timestamp_millis() - 60_000,
            "scopes": ["user:inference", "user:profile"],
            "subscriptionType": "max"
        },
        "otherClient": {"kept": true}
    })
}

#[test]
fn claude_expired_session_is_refreshed_written_back_and_then_read() -> anyhow::Result<()> {
    let auth = Credentials::new(&expired_claude_session())?;
    let server = Server::new(vec![
        (
            200,
            serde_json::json!({
                "access_token": "new-access", "refresh_token": "new-refresh",
                "expires_in": 28_800, "token_type": "Bearer"
            }),
        ),
        (200, serde_json::json!({"five_hour": {"utilization": 41.0}})),
    ])?;
    let before = Utc::now().timestamp_millis();
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::Ready);
    assert_eq!(usage.compact_text(), "41%");

    let requests = server.requests()?;
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("POST "));
    let body: Value = serde_json::from_str(
        requests[0]
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or_default(),
    )?;
    assert_eq!(body["grant_type"], "refresh_token");
    assert_eq!(body["refresh_token"], "old-refresh");
    assert_eq!(body["client_id"], "9d1c250a-e61b-44d9-88ed-5944d1962f5e");
    assert_eq!(body["scope"], "user:inference user:profile");
    assert!(requests[1].starts_with("GET "));
    assert!(requests[1].contains("Bearer new-access"));

    let saved: Value = serde_json::from_slice(&fs::read(&auth.0)?)?;
    assert_eq!(saved["claudeAiOauth"]["accessToken"], "new-access");
    assert_eq!(saved["claudeAiOauth"]["refreshToken"], "new-refresh");
    let expires = saved["claudeAiOauth"]["expiresAt"]
        .as_i64()
        .unwrap_or_default();
    assert!(expires >= before + 28_800_000);
    assert_eq!(saved["claudeAiOauth"]["subscriptionType"], "max");
    assert_eq!(saved["otherClient"]["kept"], true);
    Ok(())
}

#[test]
fn claude_refresh_without_new_refresh_token_keeps_the_old_one() -> anyhow::Result<()> {
    let auth = Credentials::new(&expired_claude_session())?;
    let server = Server::new(vec![
        (
            200,
            serde_json::json!({"access_token": "new-access", "expires_in": 3600}),
        ),
        (200, serde_json::json!({"five_hour": {"utilization": 5.0}})),
    ])?;
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::Ready);
    let saved: Value = serde_json::from_slice(&fs::read(&auth.0)?)?;
    assert_eq!(saved["claudeAiOauth"]["accessToken"], "new-access");
    assert_eq!(saved["claudeAiOauth"]["refreshToken"], "old-refresh");
    Ok(())
}

#[test]
fn claude_rejected_refresh_asks_to_sign_in_and_leaves_the_file_alone() -> anyhow::Result<()> {
    let auth = Credentials::new(&expired_claude_session())?;
    let before = fs::read(&auth.0)?;
    let server = Server::new(vec![(400, serde_json::json!({"error": "invalid_grant"}))])?;
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::SignIn);
    assert_eq!(
        server.requests()?.len(),
        1,
        "no quota request after a failed refresh"
    );
    assert_eq!(fs::read(&auth.0)?, before);
    Ok(())
}

#[test]
fn claude_failing_token_service_is_unavailable_not_signed_out() -> anyhow::Result<()> {
    let auth = Credentials::new(&expired_claude_session())?;
    let before = fs::read(&auth.0)?;
    let server = Server::new(vec![(503, serde_json::json!({}))])?;
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::Unavailable);
    assert_eq!(fs::read(&auth.0)?, before);
    Ok(())
}

#[test]
fn claude_does_not_discard_a_token_with_thirty_seconds_remaining() -> anyhow::Result<()> {
    let auth = Credentials::new(&serde_json::json!({"claudeAiOauth": {
        "accessToken": "fixture", "expiresAt": Utc::now().timestamp_millis() + 30_000
    }}))?;
    let server = Server::new(vec![(
        200,
        serde_json::json!({"five_hour": {"utilization": 12.0}}),
    )])?;
    let usage = fetch_claude_at(&client()?, &auth.0, &server.endpoint, &server.endpoint);
    assert!(usage.state == State::Ready);
    assert_eq!(server.requests()?.len(), 1);
    Ok(())
}

#[test]
fn gemini_does_not_discard_a_token_with_thirty_seconds_remaining() -> anyhow::Result<()> {
    let auth = Credentials::new(&serde_json::json!({
        "access_token": "fixture", "expiry_date": Utc::now().timestamp_millis() + 30_000
    }))?;
    let before = fs::read(&auth.0)?;
    let server = Server::new(vec![
        (
            200,
            serde_json::json!({"cloudaicompanionProject": "fixture-project"}),
        ),
        (
            200,
            serde_json::json!({"buckets": [{"modelId":"gemini-3-pro", "remainingFraction":0.6}]}),
        ),
    ])?;
    let usage = fetch_gemini_cli_at(
        &client()?,
        &auth.0,
        &format!("{}/v1internal", server.endpoint),
    );
    assert!(usage.state == State::Ready);
    assert_eq!(usage.compact_text(), "40%");
    let requests = server.requests()?;
    assert_eq!(requests.len(), 2);
    assert!(requests[1].contains("\"project\":\"fixture-project\""));
    assert_eq!(
        fs::read(&auth.0)?,
        before,
        "Muelle must not rewrite credentials"
    );
    Ok(())
}

#[test]
fn custom_credential_directories_follow_each_clients_own_convention() {
    let home = Path::new(r"C:\fixture\home");
    let custom = Path::new(r"C:\fixture\custom");
    assert_eq!(
        auth::claude_path(None, Some(home)),
        Some(home.join(".claude/.credentials.json"))
    );
    assert_eq!(
        auth::claude_path(Some(custom), Some(home)),
        Some(custom.join(".credentials.json"))
    );
    assert_eq!(
        auth::gemini_path(None, Some(home)),
        Some(home.join(".gemini/oauth_creds.json"))
    );
    assert_eq!(
        auth::gemini_path(Some(custom), Some(home)),
        Some(custom.join(".gemini/oauth_creds.json"))
    );
    assert_eq!(
        auth::claude_path(Some(Path::new("")), Some(home)),
        auth::claude_path(None, Some(home))
    );
    assert_eq!(
        auth::gemini_path(Some(Path::new("")), Some(home)),
        auth::gemini_path(None, Some(home))
    );
    // An unusable explicit override must not select another stored account.
    assert!(auth::claude_path(Some(Path::new("relative")), Some(home)).is_none());
    assert!(auth::gemini_path(Some(Path::new("relative")), Some(home)).is_none());
}

#[test]
fn credentials_distinguish_absent_from_unreadable_invalid_or_oversized() -> anyhow::Result<()> {
    let file = Credentials::new(&serde_json::json!({}))?;
    fs::write(&file.0, b"{")?;
    assert!(matches!(
        auth::read_credentials(&file.0, Provider::Claude),
        Err(State::Unavailable)
    ));
    fs::write(&file.0, vec![b' '; 1024 * 1024 + 1])?;
    assert!(matches!(
        auth::read_credentials(&file.0, Provider::Gemini),
        Err(State::Unavailable)
    ));
    // Model a client replacing credentials while Muelle polls, without ACL
    // changes or touching a real account's files.
    use std::os::windows::fs::OpenOptionsExt;
    fs::write(&file.0, b"{}")?;
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file.0)?;
    assert!(matches!(
        auth::read_credentials(&file.0, Provider::Claude),
        Err(State::Unavailable)
    ));
    drop(locked);
    assert!(auth::read_credentials(&file.0, Provider::Claude).is_ok());
    fs::remove_file(&file.0)?;
    assert!(matches!(
        auth::read_credentials(&file.0, Provider::Claude),
        Err(State::SignIn)
    ));
    Ok(())
}

#[test]
fn gemini_keeps_one_quota_source_and_does_not_reuse_the_other_clients_cache() {
    let monitor = Monitor::new(0, 0);
    let mut clients = ActiveClients::default();
    clients.providers.0[Provider::Gemini as usize] = true;
    monitor.record_active(clients);
    let measured = ready(vec![Window {
        label: Some("Pro".into()),
        minutes: 0,
        used_percent: 40,
        resets_at: None,
    }]);
    monitor
        .current
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .providers[Provider::Gemini as usize] = measured.clone();
    monitor.record_active(clients);
    assert_eq!(
        monitor.snapshot().get(Provider::Gemini).compact_text(),
        "40%"
    );
    clients.antigravity = true;
    monitor.record_active(clients);
    assert!(monitor.snapshot().get(Provider::Gemini).windows.is_empty());
    monitor
        .current
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .providers[Provider::Gemini as usize] = measured;
    monitor.mark_inactive();
    clients.antigravity = false;
    monitor.record_active(clients);
    assert!(monitor.snapshot().get(Provider::Gemini).windows.is_empty());
}

#[test]
fn gemini_stops_after_a_rejected_account_lookup_and_classifies_auth_errors() -> anyhow::Result<()> {
    let auth = Credentials::new(&serde_json::json!({"access_token": "fixture"}))?;
    for (status, expected) in [
        (401, State::SignIn),
        (403, State::Unavailable),
        (429, State::Unavailable),
        (503, State::Unavailable),
    ] {
        // A second reply catches an unnecessary quota request after a failed lookup.
        let server = Server::new(vec![
            (status, serde_json::json!({})),
            (200, serde_json::json!({})),
        ])?;
        let usage = fetch_gemini_cli_at(
            &client()?,
            &auth.0,
            &format!("{}/v1internal", server.endpoint),
        );
        assert!(usage.state == expected);
        assert_eq!(
            server.requests()?.len(),
            1,
            "a rejected lookup must not trigger another query"
        );
    }
    Ok(())
}
