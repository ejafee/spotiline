use crate::config::ALLOW_PLAINTEXT_STORAGE_ENV;
use crate::daemon::state::{PlaylistInfo, TrackInfo};
use anyhow::{anyhow, Result};
use rspotify::{model::SearchType, prelude::*, AuthCodeSpotify, Credentials, OAuth};
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::{timeout, Duration};
use tracing::{info, warn};

const KEYRING_SERVICE: &str = "spotiline";
const TOKEN_KEYRING_KEY: &str = "spotify_token";

#[derive(Debug, Clone, PartialEq, Eq)]
enum CallbackResult {
    Authorized(String),
    Denied(String),
    StateMismatch,
    InvalidCallback,
    NotCallback,
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn load_keyring_secret(key: &str) -> Result<Option<String>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, key)?;
    match entry.get_password() {
        Ok(val) => {
            let trimmed = val.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed))
            }
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn save_keyring_secret_verified(key: &str, value: &str) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, key)?;
    entry.set_password(value)?;
    let read_back = entry
        .get_password()
        .map_err(|e| anyhow!("Keyring verification read failed: {}", e))?;
    if read_back != value {
        return Err(anyhow!(
            "Keyring verification mismatch after saving '{}'",
            key
        ));
    }
    Ok(())
}

async fn wait_for_oauth_callback(
    auth_url: &str,
    expected_state: &str,
    timeout_secs: u64,
) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:8888")
        .await
        .map_err(|e| anyhow!("Cannot bind port 8888: {}", e))?;

    println!("🌐 Opening browser to authorize...");

    if let Err(e) = open::that(auth_url) {
        println!("⚠️  Could not auto-open browser: {}", e);
        println!("   Please manually open: {}\n", auth_url);
    }

    println!(
        "⏳ Waiting for authorization (timeout: {}s)...",
        timeout_secs
    );

    let result = timeout(Duration::from_secs(timeout_secs), async {
        loop {
            match listener.accept().await {
                Ok((mut stream, _)) => {
                    let mut reader = BufReader::new(&mut stream);
                    let mut request_line = String::new();

                    let parsed = if reader.read_line(&mut request_line).await.is_ok() {
                        parse_callback_request(&request_line, expected_state)
                    } else {
                        CallbackResult::InvalidCallback
                    };

                    match parsed {
                        CallbackResult::Authorized(code) => {
                            let response = build_success_html();
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.flush().await;
                            return Ok(code);
                        }
                        CallbackResult::Denied(reason) => {
                            let response = build_error_html(
                                "400 Bad Request",
                                "Authorization Cancelled",
                                "Authorization was denied or cancelled. Return to your terminal for details.",
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.flush().await;
                            return Err(anyhow!("Spotify authorization denied: {}", reason));
                        }
                        CallbackResult::StateMismatch => {
                            warn!("Rejected OAuth callback with missing or mismatched CSRF state");
                            let response = build_error_html(
                                "400 Bad Request",
                                "Security Check Failed",
                                "Invalid OAuth state parameter. Please restart authorization from your terminal.",
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.flush().await;
                        }
                        CallbackResult::NotCallback => {
                            let response = build_error_html(
                                "404 Not Found",
                                "Not Found",
                                "This local listener only accepts Spotify OAuth callbacks.",
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.flush().await;
                        }
                        CallbackResult::InvalidCallback => {
                            let response = build_error_html(
                                "400 Bad Request",
                                "Invalid Request",
                                "Missing or empty authorization code. Please authorize through the link shown in your terminal.",
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.flush().await;
                        }
                    }
                }
                Err(e) => {
                    return Err(anyhow!("Accept error: {}", e));
                }
            }
        }
    })
    .await;

    match result {
        Ok(Ok(code)) => Ok(code),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(anyhow!("Timeout waiting for authorization")),
    }
}

fn parse_callback_request(request_line: &str, expected_state: &str) -> CallbackResult {
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 || !parts[0].eq_ignore_ascii_case("GET") {
        return CallbackResult::InvalidCallback;
    }

    let path = parts[1];
    if !path.starts_with('/') {
        return CallbackResult::InvalidCallback;
    }

    let full_url = format!("http://127.0.0.1:8888{path}");
    match url::Url::parse(&full_url) {
        Ok(parsed) => parse_callback_url(&parsed, expected_state),
        Err(_) => CallbackResult::InvalidCallback,
    }
}

fn parse_callback_url(parsed: &url::Url, expected_state: &str) -> CallbackResult {
    let path = parsed.path();
    if path != "/callback" && path != "/callback/" {
        return CallbackResult::NotCallback;
    }

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    let mut error_description: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_description = Some(v.into_owned()),
            _ => {}
        }
    }

    if let Some(err) = error.filter(|e| !e.trim().is_empty()) {
        let detail = match error_description.filter(|d| !d.trim().is_empty()) {
            Some(desc) => format!("{err}: {desc}"),
            None => err,
        };
        return CallbackResult::Denied(detail);
    }

    let Some(received_state) = state else {
        return CallbackResult::StateMismatch;
    };
    if expected_state.is_empty() || !constant_time_eq(&received_state, expected_state) {
        return CallbackResult::StateMismatch;
    }

    match code.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
        Some(c) => CallbackResult::Authorized(c),
        None => CallbackResult::InvalidCallback,
    }
}

fn build_http_html(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    )
}

fn build_success_html() -> String {
    let body = "<!DOCTYPE html>\
        <html><head><title>Spotiline - Authorized</title>\
        <style>body{font-family:sans-serif;text-align:center;padding:50px;background:#1DB954;color:white}\
        h1{font-size:3em}p{font-size:1.2em}</style></head>\
        <body><h1>✓ Authorization Complete!</h1>\
        <p>You can close this window and return to your terminal.</p>\
        <p>Spotiline is now connected to Spotify.</p></body></html>";
    build_http_html("200 OK", body)
}

fn build_error_html(status: &str, heading: &str, message: &str) -> String {
    let body = format!(
        "<!DOCTYPE html>\
        <html><head><title>Spotiline - {heading}</title>\
        <style>body{{font-family:sans-serif;text-align:center;padding:50px;background:#f44336;color:white}}</style></head>\
        <body><h1>✗ {heading}</h1>\
        <p>{message}</p></body></html>"
    );
    build_http_html(status, &body)
}

pub struct SpotifyApi {
    client: AuthCodeSpotify,
}

impl SpotifyApi {
    pub async fn new() -> Result<Self> {
        let client_id =
            Self::get_or_prompt_credential("SPOTIFY_CLIENT_ID", "Spotify Client ID", false)?;
        let client_secret =
            Self::get_or_prompt_credential("SPOTIFY_CLIENT_SECRET", "Spotify Client Secret", true)?;

        // Clean up legacy credentials.toml once both secrets are verified in the OS keychain.
        if !crate::config::allow_plaintext_storage()
            && crate::config::get_credentials_path().exists()
            && matches!(load_keyring_secret("SPOTIFY_CLIENT_ID"), Ok(Some(_)))
            && matches!(load_keyring_secret("SPOTIFY_CLIENT_SECRET"), Ok(Some(_)))
        {
            if let Err(e) = crate::config::remove_credentials_file() {
                warn!(
                    "Could not remove legacy credentials.toml after keychain migration: {}",
                    e
                );
            } else {
                info!("Removed legacy plaintext credentials.toml after keychain migration");
                println!("✓ Removed legacy plaintext credentials.toml");
            }
        }

        let creds = Credentials::new(&client_id, &client_secret);

        let mut scopes = HashSet::new();
        scopes.insert("user-read-playback-state".to_string());
        scopes.insert("user-modify-playback-state".to_string());
        scopes.insert("user-read-currently-playing".to_string());
        scopes.insert("playlist-read-private".to_string());
        scopes.insert("user-library-read".to_string());

        let oauth = OAuth {
            redirect_uri: "http://127.0.0.1:8888/callback".to_string(),
            scopes,
            ..Default::default()
        };

        let client = AuthCodeSpotify::new(creds, oauth);

        // Try to load token from OS keychain first, then legacy/opt-in file storage.
        let (token_str_opt, loaded_from_file) = match load_keyring_secret(TOKEN_KEYRING_KEY) {
            Ok(Some(t)) => (Some(t), false),
            Ok(None) => (crate::config::load_any_file_token(), true),
            Err(e) => {
                warn!("System keychain unavailable when loading token: {}", e);
                (crate::config::load_any_file_token(), true)
            }
        };

        if let Some(token_str) = token_str_opt {
            if let Ok(token) = serde_json::from_str::<rspotify::Token>(&token_str) {
                if loaded_from_file && !crate::config::allow_plaintext_storage() {
                    match save_keyring_secret_verified(TOKEN_KEYRING_KEY, &token_str) {
                        Ok(()) => {
                            info!("Migrated Spotify OAuth token into system keychain");
                            println!("✓ Migrated authentication token to system keychain");
                            Self::cleanup_plaintext_token_files();
                        }
                        Err(e) => {
                            warn!(
                                "Could not migrate plaintext token to system keychain: {}",
                                e
                            );
                            println!(
                                "⚠️  Warning: System keychain unavailable ({}). Using existing local token file.",
                                e
                            );
                        }
                    }
                } else if !loaded_from_file && !crate::config::allow_plaintext_storage() {
                    Self::cleanup_plaintext_token_files();
                }

                *client.token.lock().await.unwrap() = Some(token);
                info!("Loaded token from storage");
                return Ok(Self { client });
            }
        }

        println!("\n╔════════════════════════════════════════════════════════╗");
        println!("║         Welcome to Spotiline! 🎵                        ║");
        println!("║  First-time setup: Let's connect to Spotify            ║");
        println!("╚════════════════════════════════════════════════════════╝\n");

        println!("📋 Prerequisites:");
        println!("  1. Spotify Premium account");
        println!("  2. Spotify Developer credentials\n");

        println!("💡 If you don't have credentials yet:");
        println!("  → Visit: https://developer.spotify.com/dashboard");
        println!("  → Create a new app");
        println!("  → Add redirect URI: http://127.0.0.1:8888/callback");
        println!("  → Copy your Client ID and Secret\n");

        // Perform OAuth flow with CSRF state verification
        let expected_state = client.oauth.state.clone();
        let auth_url = client.get_authorize_url(false)?;

        // Try auto-capture first
        match wait_for_oauth_callback(&auth_url, &expected_state, 120).await {
            Ok(code) => {
                println!("✓ Authorization received!");
                client.request_token(&code).await?;
            }
            Err(e) if e.to_string().contains("Spotify authorization denied:") => {
                return Err(e);
            }
            Err(e) => {
                println!("\n⚠️  Auto-capture failed: {}", e);
                println!("\n╔═══════════════════════════════════════════════════════╗");
                println!("║  Manual Authorization Required                        ║");
                println!("╚═══════════════════════════════════════════════════════╝\n");

                println!("1. Open this URL in your browser:\n   {}\n", auth_url);
                println!("2. Click 'Agree' to authorize Spotiline");
                println!("3. Your browser will show 'This site can't be reached' - THIS IS NORMAL");
                println!("4. Copy the FULL URL from your browser's address bar");
                println!("   Example: http://127.0.0.1:8888/callback?code=AQBx...&state=...\n");
                println!("5. Paste that URL here:");

                let mut redirect_url = String::new();
                std::io::stdin().read_line(&mut redirect_url)?;

                let parsed = url::Url::parse(redirect_url.trim()).map_err(|_| {
                    anyhow!(
                        "Failed to parse redirect URL. Ensure you copied the full URL including 'http://127.0.0.1:8888/callback?code=...&state=...'"
                    )
                })?;

                let code = match parse_callback_url(&parsed, &expected_state) {
                    CallbackResult::Authorized(code) => code,
                    CallbackResult::Denied(reason) => {
                        return Err(anyhow!("Spotify authorization denied: {}", reason));
                    }
                    CallbackResult::StateMismatch => {
                        return Err(anyhow!(
                            "OAuth state mismatch. Make sure you pasted the full redirect URL from this authorization attempt."
                        ));
                    }
                    CallbackResult::NotCallback | CallbackResult::InvalidCallback => {
                        return Err(anyhow!(
                            "Invalid redirect URL. Ensure it points to '/callback' and includes a non-empty 'code' parameter."
                        ));
                    }
                };
                client.request_token(&code).await?;
            }
        }

        // Save token to OS keychain (only write plaintext file if explicitly opted in)
        if let Some(token) = client.token.lock().await.unwrap().as_ref() {
            let token_str = serde_json::to_string(&token)?;

            match save_keyring_secret_verified(TOKEN_KEYRING_KEY, &token_str) {
                Ok(()) => {
                    info!("Saved token to system keychain");
                    if !crate::config::allow_plaintext_storage() {
                        Self::cleanup_plaintext_token_files();
                    }
                    println!("✓ Token saved to system keychain");
                }
                Err(kr_err) => {
                    if crate::config::allow_plaintext_storage() {
                        crate::config::save_token_to_file(&token_str)?;
                        warn!(
                            "Keyring unavailable ({}); saved token to restricted plaintext file ({}=1)",
                            kr_err, ALLOW_PLAINTEXT_STORAGE_ENV
                        );
                        println!(
                            "⚠️  Keychain unavailable; saved token to {} ({}=1 enabled)",
                            crate::config::get_token_path().display(),
                            ALLOW_PLAINTEXT_STORAGE_ENV
                        );
                    } else {
                        return Err(anyhow!(
                            "Failed to save token to system keychain: {}.\n\
                             Unlock your OS keychain, or for headless/SSH environments set {}=1 to opt in to restricted local file storage ({}).",
                            kr_err,
                            ALLOW_PLAINTEXT_STORAGE_ENV,
                            crate::config::get_token_path().display()
                        ));
                    }
                }
            }
        }

        println!("\n✓ Setup complete! Starting daemon...\n");

        Ok(Self { client })
    }

    fn cleanup_plaintext_token_files() {
        if crate::config::get_token_path().exists() {
            if let Err(e) = crate::config::remove_token_file() {
                warn!("Could not remove legacy token.json: {}", e);
            } else {
                info!("Removed plaintext token.json after keychain verification");
            }
        }
        match crate::config::clear_legacy_token_from_config() {
            Ok(true) => {
                info!("Removed legacy plaintext token field from config.toml");
                println!("✓ Removed legacy plaintext token from config.toml");
            }
            Ok(false) => {}
            Err(e) => warn!("Could not clear legacy token from config.toml: {}", e),
        }
    }

    pub async fn new_daemon_mode() -> Result<Self> {
        let (client, _) = Self::from_keyring_or_fail()?;

        let token_str_opt = match load_keyring_secret(TOKEN_KEYRING_KEY) {
            Ok(Some(t)) => Some(t),
            Ok(None) => crate::config::load_any_file_token(),
            Err(e) => {
                warn!("Keychain read failed in daemon mode: {}", e);
                crate::config::load_any_file_token()
            }
        };

        if let Some(token_str) = token_str_opt {
            if let Ok(token) = serde_json::from_str::<rspotify::Token>(&token_str) {
                *client.token.lock().await.unwrap() = Some(token);
                info!("Loaded token from storage (daemon mode)");
                return Ok(Self { client });
            }
        }

        Err(anyhow!(
            "No authentication token found in storage.\n\
             Run 'spotiline daemon start' to authenticate."
        ))
    }

    fn from_keyring_or_fail() -> Result<(AuthCodeSpotify, ())> {
        let client_id = Self::get_credential_or_fail("SPOTIFY_CLIENT_ID")?;
        let client_secret = Self::get_credential_or_fail("SPOTIFY_CLIENT_SECRET")?;

        let creds = Credentials::new(&client_id, &client_secret);

        let mut scopes = HashSet::new();
        scopes.insert("user-read-playback-state".to_string());
        scopes.insert("user-modify-playback-state".to_string());
        scopes.insert("user-read-currently-playing".to_string());
        scopes.insert("playlist-read-private".to_string());
        scopes.insert("user-library-read".to_string());

        let oauth = OAuth {
            redirect_uri: "http://127.0.0.1:8888/callback".to_string(),
            scopes,
            ..Default::default()
        };

        Ok((AuthCodeSpotify::new(creds, oauth), ()))
    }

    fn get_credential_or_fail(env_var: &str) -> Result<String> {
        if let Ok(val) = std::env::var(env_var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        if let Ok(Some(val)) = load_keyring_secret(env_var) {
            return Ok(val);
        }

        let creds = crate::config::load_credentials();
        let val = if env_var == "SPOTIFY_CLIENT_ID" {
            creds.client_id
        } else {
            creds.client_secret
        };
        if let Some(v) = val {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        Err(anyhow!(
            "Credential {} not found. Run 'spotiline daemon start' to authenticate.",
            env_var
        ))
    }

    fn get_or_prompt_credential(env_var: &str, prompt: &str, is_secret: bool) -> Result<String> {
        if let Ok(val) = std::env::var(env_var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        match load_keyring_secret(env_var) {
            Ok(Some(val)) => return Ok(val),
            Ok(None) => {}
            Err(e) => warn!("System keychain unavailable for {}: {}", env_var, e),
        }

        let creds = crate::config::load_credentials();
        let file_val = if env_var == "SPOTIFY_CLIENT_ID" {
            creds.client_id
        } else {
            creds.client_secret
        };
        if let Some(v) = file_val
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            if !crate::config::allow_plaintext_storage() {
                match save_keyring_secret_verified(env_var, &v) {
                    Ok(()) => {
                        info!("Migrated {} into system keychain", env_var);
                        println!("✓ Migrated {} to system keychain", prompt);
                    }
                    Err(e) => {
                        warn!("Could not migrate {} to system keychain: {}", env_var, e);
                        println!(
                            "⚠️  Warning: System keychain unavailable ({}). Using existing credentials.toml.",
                            e
                        );
                    }
                }
            }
            return Ok(v);
        }

        let input = if is_secret && std::io::stdin().is_terminal() {
            rpassword::prompt_password(format!("Enter {} (hidden): ", prompt))?
                .trim()
                .to_string()
        } else {
            print!("Enter {}: ", prompt);
            let _ = std::io::stdout().flush();
            let mut buf = String::new();
            std::io::stdin().read_line(&mut buf)?;
            buf.trim().to_string()
        };

        if input.is_empty() {
            return Err(anyhow!("{} cannot be empty.", prompt));
        }

        match save_keyring_secret_verified(env_var, &input) {
            Ok(()) => {
                info!("Saved {} to system keychain", env_var);
                println!("✓ {} saved to system keychain", prompt);
            }
            Err(kr_err) => {
                if crate::config::allow_plaintext_storage() {
                    let mut config_creds = crate::config::load_credentials();
                    if env_var == "SPOTIFY_CLIENT_ID" {
                        config_creds.client_id = Some(input.clone());
                    } else {
                        config_creds.client_secret = Some(input.clone());
                    }
                    crate::config::save_credentials(&config_creds)?;
                    warn!(
                        "Keyring unavailable ({}); saved {} to restricted credentials.toml ({}=1)",
                        kr_err, env_var, ALLOW_PLAINTEXT_STORAGE_ENV
                    );
                    println!(
                        "⚠️  Keychain unavailable; saved {} to {} ({}=1 enabled)",
                        prompt,
                        crate::config::get_credentials_path().display(),
                        ALLOW_PLAINTEXT_STORAGE_ENV
                    );
                } else {
                    return Err(anyhow!(
                        "Failed to save {} to system keychain: {}.\n\
                         Unlock your OS keychain, or for headless/SSH environments set {}=1 to opt in to restricted local file storage ({}).",
                        prompt,
                        kr_err,
                        ALLOW_PLAINTEXT_STORAGE_ENV,
                        crate::config::get_credentials_path().display()
                    ));
                }
            }
        }

        Ok(input)
    }

    pub async fn get_target_device_id(&self) -> Option<String> {
        if let Ok(devices) = self.client.device().await {
            if let Some(active) = devices.iter().find(|d| d.is_active) {
                if let Some(id) = &active.id {
                    return Some(id.clone());
                }
            }
            if let Some(first) = devices.first() {
                if let Some(id) = &first.id {
                    return Some(id.clone());
                }
            }
        }
        None
    }

    pub async fn play(&self) -> Result<()> {
        let dev = self.get_target_device_id().await;
        self.client.resume_playback(dev.as_deref(), None).await?;
        Ok(())
    }

    pub async fn pause(&self) -> Result<()> {
        let dev = self.get_target_device_id().await;
        self.client.pause_playback(dev.as_deref()).await?;
        Ok(())
    }

    pub async fn next(&self) -> Result<()> {
        let dev = self.get_target_device_id().await;
        self.client.next_track(dev.as_deref()).await?;
        Ok(())
    }

    pub async fn previous(&self) -> Result<()> {
        let dev = self.get_target_device_id().await;
        self.client.previous_track(dev.as_deref()).await?;
        Ok(())
    }

    pub async fn seek(&self, position_ms: u32) -> Result<()> {
        use chrono::TimeDelta;
        let delta = TimeDelta::milliseconds(position_ms as i64);
        let dev = self.get_target_device_id().await;
        self.client.seek_track(delta, dev.as_deref()).await?;
        Ok(())
    }

    pub async fn set_volume(&self, volume: u8) -> Result<()> {
        let dev = self.get_target_device_id().await;
        self.client.volume(volume, dev.as_deref()).await?;
        Ok(())
    }

    pub async fn get_current_playback(
        &self,
    ) -> Result<Option<rspotify::model::CurrentPlaybackContext>> {
        Ok(self.client.current_playback(None, None::<&[_]>).await?)
    }

    pub async fn add_to_queue(&self, uri: &str) -> Result<()> {
        use rspotify::model::{PlayableId, TrackId};
        let track_id = TrackId::from_id_or_uri(uri)?;
        let dev = self.get_target_device_id().await;
        self.client
            .add_item_to_queue(PlayableId::Track(track_id), dev.as_deref())
            .await?;
        Ok(())
    }

    pub async fn play_uri(&self, uri: &str) -> Result<()> {
        use rspotify::model::{PlayableId, TrackId};
        let track_id = TrackId::from_id_or_uri(uri)?;
        let dev = self.get_target_device_id().await;
        self.client
            .start_uris_playback([PlayableId::Track(track_id)], dev.as_deref(), None, None)
            .await?;
        Ok(())
    }

    pub fn extract_playable_item_info(
        item: &rspotify::model::PlayableItem,
    ) -> (String, String, String, u64) {
        use rspotify::model::PlayableItem;
        match item {
            PlayableItem::Track(t) => {
                let name = t.name.clone();
                let artist = t
                    .artists
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let uri =
                    t.id.as_ref()
                        .map(|id| format!("spotify:track:{}", id.id()))
                        .unwrap_or_default();
                let dur = t.duration.num_milliseconds().max(0) as u64;
                (name, artist, uri, dur)
            }
            PlayableItem::Episode(e) => {
                let name = e.name.clone();
                let artist = e.show.name.clone();
                let uri = format!("spotify:episode:{}", e.id.id());
                let dur = e.duration.num_milliseconds().max(0) as u64;
                (name, artist, uri, dur)
            }
            PlayableItem::Unknown(val) => {
                let name = val
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let artist = if let Some(artists) = val.get("artists").and_then(|a| a.as_array()) {
                    artists
                        .iter()
                        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                } else if let Some(show) = val
                    .get("show")
                    .and_then(|s| s.get("name"))
                    .and_then(|n| n.as_str())
                {
                    show.to_string()
                } else {
                    String::new()
                };
                let uri = val
                    .get("uri")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let dur = val.get("duration_ms").and_then(|d| d.as_u64()).unwrap_or(0);
                (name, artist, uri, dur)
            }
        }
    }

    pub async fn get_currently_playing(&self) -> Result<Option<rspotify::model::PlayableItem>> {
        let ctx = self.client.current_user_playing_item().await?;
        Ok(ctx.and_then(|c| c.item))
    }

    pub async fn get_user_playlists(&self, limit: u32) -> Result<Vec<PlaylistInfo>> {
        let page = self
            .client
            .current_user_playlists_manual(Some(limit), None)
            .await?;
        let mut result = Vec::new();
        for p in page.items {
            result.push(PlaylistInfo {
                id: p.id.id().to_string(),
                name: p.name,
                uri: format!("spotify:playlist:{}", p.id.id()),
                total_tracks: p.items.total,
                owner: p
                    .owner
                    .display_name
                    .unwrap_or_else(|| p.owner.id.id().to_string()),
            });
        }
        Ok(result)
    }

    pub async fn get_playlist_tracks(
        &self,
        playlist_id_or_name: &str,
        limit: u32,
    ) -> Result<(String, Vec<TrackInfo>)> {
        use rspotify::model::PlaylistId;

        let trimmed = playlist_id_or_name.trim();
        let (playlist_id, playlist_name) = if let Ok(id) = PlaylistId::from_id_or_uri(trimmed) {
            let static_id = id.into_static();
            let id_str = static_id.id().to_string();
            let name = match self.client.playlist(static_id.clone(), None, None).await {
                Ok(p) => p.name,
                Err(_) => id_str,
            };
            (static_id, name)
        } else {
            let user_playlists = self.get_user_playlists(50).await?;
            let target = trimmed.to_lowercase();
            let matched = user_playlists
                .into_iter()
                .find(|p| p.name.to_lowercase() == target || p.id == trimmed);
            if let Some(p) = matched {
                let id = PlaylistId::from_id(&p.id)?.into_static();
                (id, p.name)
            } else {
                return Err(anyhow::anyhow!(
                    "Playlist '{}' not found in your library.",
                    playlist_id_or_name
                ));
            }
        };

        let page = self
            .client
            .playlist_items_manual(playlist_id, None, None, Some(limit), None)
            .await?;

        let mut tracks = Vec::new();
        for item in page.items {
            if let Some(playable) = item.item {
                let (name, artist, uri, duration_ms) = Self::extract_playable_item_info(&playable);
                if !name.is_empty() {
                    tracks.push(TrackInfo {
                        name,
                        artist,
                        uri,
                        duration_ms,
                    });
                }
            }
        }

        Ok((playlist_name, tracks))
    }

    pub async fn play_context(&self, uri_or_name: &str) -> Result<()> {
        use rspotify::model::{PlayContextId, PlaylistId};

        let trimmed = uri_or_name.trim();
        let playlist_id = if let Ok(id) = PlaylistId::from_id_or_uri(trimmed) {
            id.into_static()
        } else {
            let user_playlists = self.get_user_playlists(50).await?;
            let target = trimmed.to_lowercase();
            let matched = user_playlists
                .into_iter()
                .find(|p| p.name.to_lowercase() == target || p.id == trimmed);
            if let Some(p) = matched {
                PlaylistId::from_id(&p.id)?.into_static()
            } else {
                return Err(anyhow::anyhow!(
                    "Playlist '{}' not found in your library.",
                    uri_or_name
                ));
            }
        };

        let context_id = PlayContextId::Playlist(playlist_id);
        self.client
            .start_context_playback(context_id, None, None, None)
            .await?;
        Ok(())
    }

    pub async fn search(&self, query: &str, search_type: Option<&str>) -> Result<Vec<TrackInfo>> {
        let stype = match search_type {
            Some("album") => SearchType::Album,
            Some("artist") => SearchType::Artist,
            Some("playlist") => SearchType::Playlist,
            _ => SearchType::Track,
        };

        let results = self
            .client
            .search(query, stype, None, None, Some(10), None)
            .await?;

        let mut tracks = Vec::new();

        match results {
            rspotify::model::SearchResult::Tracks(track_page) => {
                for track in track_page.items {
                    tracks.push(TrackInfo {
                        name: track.name.clone(),
                        artist: track
                            .artists
                            .iter()
                            .map(|a| a.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        uri: track
                            .id
                            .map(|id| format!("spotify:track:{}", id.id()))
                            .unwrap_or_default(),
                        duration_ms: track.duration.num_milliseconds().max(0) as u64,
                    });
                }
            }
            rspotify::model::SearchResult::Albums(album_page) => {
                for album in album_page.items {
                    let artist = album
                        .artists
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    tracks.push(TrackInfo {
                        name: album.name,
                        artist: if artist.is_empty() {
                            "Album".to_string()
                        } else {
                            format!("Album • {}", artist)
                        },
                        uri: album
                            .id
                            .map(|id| format!("spotify:album:{}", id.id()))
                            .unwrap_or_default(),
                        duration_ms: 0,
                    });
                }
            }
            rspotify::model::SearchResult::Artists(artist_page) => {
                for artist in artist_page.items {
                    tracks.push(TrackInfo {
                        name: artist.name,
                        artist: "Artist".to_string(),
                        uri: format!("spotify:artist:{}", artist.id.id()),
                        duration_ms: 0,
                    });
                }
            }
            rspotify::model::SearchResult::Playlists(playlist_page) => {
                for playlist in playlist_page.items {
                    let owner = playlist
                        .owner
                        .display_name
                        .unwrap_or_else(|| "Spotify".to_string());
                    tracks.push(TrackInfo {
                        name: playlist.name,
                        artist: format!("Playlist • by {}", owner),
                        uri: format!("spotify:playlist:{}", playlist.id.id()),
                        duration_ms: 0,
                    });
                }
            }
            _ => {}
        }

        Ok(tracks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_callback_valid_request() {
        let request = "GET /callback?code=AQBx123&state=expected_state HTTP/1.1";
        assert_eq!(
            parse_callback_request(request, "expected_state"),
            CallbackResult::Authorized("AQBx123".to_string())
        );
    }

    #[test]
    fn test_parse_callback_trailing_slash_and_percent_decoding() {
        let request = "GET /callback/?code=AQBx%2B123%3D&state=s%2D1 HTTP/1.1";
        assert_eq!(
            parse_callback_request(request, "s-1"),
            CallbackResult::Authorized("AQBx+123=".to_string())
        );
    }

    #[test]
    fn test_parse_callback_rejects_missing_or_mismatched_state() {
        assert_eq!(
            parse_callback_request("GET /callback?code=AQBx123 HTTP/1.1", "abc"),
            CallbackResult::StateMismatch
        );
        assert_eq!(
            parse_callback_request("GET /callback?code=AQBx123&state=wrong HTTP/1.1", "abc"),
            CallbackResult::StateMismatch
        );
        assert_eq!(
            parse_callback_request("GET /callback?code=AQBx123&state=abc HTTP/1.1", ""),
            CallbackResult::StateMismatch
        );
    }

    #[test]
    fn test_parse_callback_handles_denied_error() {
        assert_eq!(
            parse_callback_request(
                "GET /callback?error=access_denied&state=abc HTTP/1.1",
                "abc"
            ),
            CallbackResult::Denied("access_denied".to_string())
        );
        assert_eq!(
            parse_callback_request(
                "GET /callback?error=access_denied&error_description=User%20cancelled HTTP/1.1",
                "abc"
            ),
            CallbackResult::Denied("access_denied: User cancelled".to_string())
        );
    }

    #[test]
    fn test_parse_callback_rejects_empty_code_and_invalid_requests() {
        assert_eq!(
            parse_callback_request("GET /callback?code=&state=abc HTTP/1.1", "abc"),
            CallbackResult::InvalidCallback
        );
        assert_eq!(
            parse_callback_request("GET /callback?state=abc HTTP/1.1", "abc"),
            CallbackResult::InvalidCallback
        );
        assert_eq!(
            parse_callback_request("POST /callback?code=AQBx123&state=abc HTTP/1.1", "abc"),
            CallbackResult::InvalidCallback
        );
        assert_eq!(
            parse_callback_request("GET / HTTP/1.1", "abc"),
            CallbackResult::NotCallback
        );
        assert_eq!(
            parse_callback_request("GET /favicon.ico HTTP/1.1", "abc"),
            CallbackResult::NotCallback
        );
        assert_eq!(
            parse_callback_request("", "abc"),
            CallbackResult::InvalidCallback
        );
    }

    #[test]
    fn test_constant_time_eq() {
        assert!(constant_time_eq("secret123", "secret123"));
        assert!(!constant_time_eq("secret123", "secret124"));
        assert!(!constant_time_eq("short", "longer"));
    }

    #[test]
    fn test_success_and_error_html_contain_headers() {
        let html = build_success_html();
        assert!(html.contains("HTTP/1.1 200 OK"));
        assert!(html.contains("Content-Length:"));
        assert!(html.contains("Authorization Complete"));

        let err = build_error_html("400 Bad Request", "Security Check Failed", "Bad state");
        assert!(err.contains("HTTP/1.1 400 Bad Request"));
        assert!(err.contains("Content-Length:"));
        assert!(err.contains("Security Check Failed"));
    }

    #[test]
    fn test_extract_playable_item_info_unknown_track() {
        use rspotify::model::PlayableItem;
        let json = serde_json::json!({
            "name": "Gee",
            "artists": [
                {"name": "Girls' Generation"}
            ],
            "duration_ms": 201160,
            "uri": "spotify:track:0t7kjpVLgOYITrSfFCoBEA"
        });
        let item = PlayableItem::Unknown(json);
        let (name, artist, uri, duration) = SpotifyApi::extract_playable_item_info(&item);
        assert_eq!(name, "Gee");
        assert_eq!(artist, "Girls' Generation");
        assert_eq!(uri, "spotify:track:0t7kjpVLgOYITrSfFCoBEA");
        assert_eq!(duration, 201160);
    }

    #[test]
    fn test_extract_playable_item_info_multiple_artists() {
        use rspotify::model::PlayableItem;
        let json = serde_json::json!({
            "name": "Under Pressure",
            "artists": [
                {"name": "Queen"},
                {"name": "David Bowie"}
            ],
            "duration_ms": 248000,
            "uri": "spotify:track:abc123"
        });
        let item = PlayableItem::Unknown(json);
        let (name, artist, uri, duration) = SpotifyApi::extract_playable_item_info(&item);
        assert_eq!(name, "Under Pressure");
        assert_eq!(artist, "Queen, David Bowie");
        assert_eq!(uri, "spotify:track:abc123");
        assert_eq!(duration, 248000);
    }

    #[test]
    fn test_extract_playable_item_info_unknown_episode() {
        use rspotify::model::PlayableItem;
        let json = serde_json::json!({
            "name": "Rust in Production",
            "show": {
                "name": "Software Engineering Daily"
            },
            "duration_ms": 1800000,
            "uri": "spotify:episode:ep123"
        });
        let item = PlayableItem::Unknown(json);
        let (name, artist, uri, duration) = SpotifyApi::extract_playable_item_info(&item);
        assert_eq!(name, "Rust in Production");
        assert_eq!(artist, "Software Engineering Daily");
        assert_eq!(uri, "spotify:episode:ep123");
        assert_eq!(duration, 1800000);
    }
}
