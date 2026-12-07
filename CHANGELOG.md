# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.2.3] - 2026-12-07

### Security
- **Stopped logging plaintext Spotify auth headers**: Scoped the default `tracing` filter to `spotiline=info,rspotify=warn,rspotify_http=warn` (and clamped `rspotify_http=warn` on blanket `RUST_LOG` values unless explicitly targeted), preventing `rspotify_http::reqwest` from writing unredacted `Bearer` and `Basic` `Authorization` headers to daily log files.
- **Enabled native OS keychain backends in `keyring`**: Enabled `windows-native`, `apple-native`, and pure-Rust Linux Secret Service (`async-secret-service`, `async-io`, `crypto-rust`). Previously, bare `keyring = "3.6"` silently used an in-memory mock store.
- **Removed unconditional plaintext secret writes**: New credentials and OAuth tokens are saved and read-back verified in the OS keychain only. Legacy plaintext secrets in `credentials.toml` and `config.toml` are automatically migrated to the OS keychain on `spotiline daemon start` and removed once verified. Headless/SSH systems can explicitly opt into restricted file storage (`credentials.toml` and separate `token.json`, `0600` on Unix) via `SPOTILINE_ALLOW_PLAINTEXT_STORAGE=1`.
- **Hardened OAuth 2.0 callback & secret prompts**: Validated the CSRF `state` parameter using constant-time comparison (for both auto-capture and manual paste), percent-decoded query parameters via `url`, failed fast on `error=access_denied`, rejected empty `code=` values, returned `404` for non-callback paths (e.g. `/favicon.ico`), added `Content-Length` headers with static XSS-safe HTML responses, masked `SPOTIFY_CLIENT_SECRET` terminal input via `rpassword`, and rejected empty credentials.

### Fixed
- **CI `rustfmt` failure**: Formatted `src/api/spotify.rs`, `src/cli/commands.rs`, and `src/tui/ui.rs`.
- **Linux `aarch64` release build failure**: Switched `rspotify` from OpenSSL (`native-tls`) to pure-Rust `reqwest-rustls-tls` and moved the `aarch64-unknown-linux-gnu` release job to a native `ubuntu-24.04-arm` runner.
- **Release artifact packaging**: Moved binary stripping into `[profile.release]`, packaged distinct per-target `.tar.gz` / `.zip` archives with `SHA256SUMS.txt` (fixing filename collisions), added `permissions: contents: write` and `fail-fast: false`, and updated GitHub Actions to Node-24-compatible versions with Cargo caching.
- **Log file formatting & retention**: Disabled ANSI escape codes in log files, switched to `tracing_appender::non_blocking` with a held `WorkerGuard` flushed before exit, logged daemon initialization failures to file, and capped daily log rotation at 7 files.
- **JSON error escaping**: Replaced hand-formatted error JSON strings with `serde_json::json!` so backslashes and newlines produce valid JSON.
- **Config fallback path**: Fixed non-Windows config fallback using an unexpanded literal `~` path and deduplicated `get_log_dir()`.

### Changed
- Set accurate `rust-version = "1.88"` in `Cargo.toml` and updated MSRV documentation (previously listed `1.70+`).
- Excluded `docs/`, `.github/`, `.freebuff/`, and `.gitignore` from the published `crates.io` tarball (removes ~938 KB logo asset).
- Tracked `Cargo.lock` for reproducible binary builds (`cargo install --locked`).
- Added `.github/workflows/docs.yml` for automated mdBook builds and GitHub Pages deployment.
- Enhanced `spotiline daemon diagnose` to report keychain errors, environment variables, opt-in plaintext mode, and migration hints for legacy plaintext files.

## [1.2.2] - 2026-10-14

### Added
- **Spotify Playlists Support for CLI & Agents**:
  - `spotiline playlist list`: List all user playlists with names, IDs, track counts, and visibility.
  - `spotiline playlist tracks <name|id|uri>`: Inspect tracks in a playlist with track titles, artists, and duration.
  - `spotiline playlist play <name|id|uri>`: Start immediate playback of a playlist context.
  - Global `--json` support across all playlist commands for AI agents and script automation.
- **TUI Real Playlist Browsing**:
  - Automatically loads user's real Spotify playlists and track counts into the Left Pane on startup.
  - Dynamically inspects and navigates tracks for the highlighted playlist in the Center Pane.
  - Pressing `Enter` in the playlists list plays the entire playlist context; pressing `Enter` on a track plays that track.
  - Added active pane focus indicators (focused pane borders highlighted in accent color, unfocused in muted gray).
- **Auto Device Fallback**: Automatically targets available open Spotify devices if no device is actively playing when starting playback, eliminating `404 No Active Device` errors when Spotify is open but paused.
- **Length-Prefixed IPC Framing**: Upgraded daemon-client IPC communication to 4-byte length-prefixed messages, eliminating buffer truncation bugs on large payloads.

### Fixed
- **Missing Playing Track Title & Artist**: Fixed bug where playing tracks showed empty track title and artist. Spotify Web API removed legacy metadata fields, causing `rspotify` to deserialize tracks as `PlayableItem::Unknown(Value)`. Added robust extraction falling back to raw JSON parsing.
- **Spotify 403 Forbidden on Playlist Tracks**: Migrated playlist track retrieval from deprecated `/v1/playlists/{id}/tracks` endpoint to `/v1/playlists/{id}/items` (`playlist_items_manual`).

## [1.2.1] - 2026-10-14

### Fixed
- **TUI Playback Header Border Collision**: Fixed track title and artist clipping into the top block border by properly splitting the inner area (`block.inner(area)`).
- **TUI Empty Track State**: Friendly placeholder message displayed when playback is stopped/idle instead of an empty playback header.
- **TUI Search Input Lag**: Added a 250ms debouncer to live search, preventing synchronous network calls on every keystroke and eliminating UI freezes.
- **TUI Search Results Navigation**: Fixed Up/Down arrow keys in search mode to directly navigate the search results list rather than manipulating the inactive playlists pane.
- **Immediate Playback on Selection**: Added `IPCCommand::PlayUri` so selecting a track immediately plays it via Spotify API (`start_uris_playback`) instead of merely queueing it to the end.
- **Windows Dead Process Lockout**: Fixed broken `tasklist` check that erroneously evaluated dead PIDs as running processes due to stdout length checks, permanently blocking restarts.
- **Non-Track Search Types**: Added full support for parsing `SearchResult::Albums`, `SearchResult::Artists`, and `SearchResult::Playlists` in `spotiline search --type <type>`.
- **CLI Global `--json` Flag**: Added `--json` as a top-level global flag so all subcommands (`search`, `play`, `pause`, `status`, etc.) cleanly support machine-readable JSON for autonomous agents.
- **CLI Error Exit Codes**: Commands that fail on the daemon side (e.g. 404 No Active Device, 403 Forbidden) now exit with non-zero exit code `1` instead of `0`.
- **Friendly Spotify Error Messages**: Mapped raw HTTP 404/403/429 errors to clear, actionable guidance (e.g. prompt to open Spotify on a device when no active player is found).
- **Dynamic Theme Customization**: TUI now respects custom `color_bg` and `color_highlight` hex values from `config.toml`.
- **Panic Hook**: Added graceful terminal panic hook restoring raw mode, cursor visibility, and leaving alternate screen.

### Changed
- Removed unused dependencies `tokio-serde`, `tokio-util`, and `futures` from `Cargo.toml`.
- Joined all contributing artist names in track status displays instead of only the first artist.

## [1.2.0] - 2026-09-12

### Fixed
- **Critical Performance Fix:** TUI input lag reduced from 700ms to <50ms
  - Refactored event loop to use non-blocking background status polling
  - Status updates now run in separate task (1 second interval)
  - Keyboard input no longer blocked by IPC calls to daemon

### Changed
- Improved README clarity for new users:
  - Added explicit Rust installation requirement
  - Added step-by-step Spotify Developer credential setup
  - Removed excessive emoji usage for professional tone
  - Clarified authentication flow and credential storage
- Updated documentation (`intro.md`, `installation.md`) with Rust prerequisites

### Technical Details
- TUI event polling reduced from 100ms to 50ms for snappier response
- Background task updates playback state every 1 second via tokio channel
- Main event loop no longer blocks on IPC status queries

## [1.1.4] - 2026-09-12

### Added
- Dual credential and token storage: Keyring + config file fallback (`credentials.toml` and `config.toml`)
- Enhanced `daemon diagnose` to show found status for both Keyring and File storage

### Fixed
- Fixed `client_id: Not present` during OAuth due to Windows Credential Manager save/load failures

## [1.1.3] - 2026-09-12

### Added
- `spotiline daemon diagnose` command to troubleshoot credentials, keyring storage, and daemon health
- Explicit error reporting and verification for system keychain token saves (preventing silent credential loss)
- Daemon-safe API initialization (`new_daemon_mode`) preventing background hangs when tokens are missing

### Fixed
- Fixed critical bug where tokens were silently failing to save to Windows Credential Manager / system keyring
- Fixed daemon hanging silently on startup when unauthenticated

## [1.1.2] - 2026-09-12

### Added
- Automatic OAuth callback capture via local HTTP server (no more manual URL paste)
- Auto-open default browser for authorization
- 120-second timeout with graceful fallback to manual mode
- User-friendly success page in browser after authorization
- Clear error messages and manual fallback instructions

### Fixed
- Confusing "This site can't be reached" error during OAuth (now auto-captured with success page)
- Improved manual authorization instructions for edge cases (firewall, port conflict, headless)

## [1.1.1] - 2026-09-11

### Fixed
- Changed OAuth redirect URI from `http://localhost:8888/callback` to `http://127.0.0.1:8888/callback` (Spotify requires IP address format)

### Migration Note
**For existing users (v1.1.0 or earlier):**

If you already set up Spotiline, update your Spotify Developer Dashboard:

1. Visit https://developer.spotify.com/dashboard
2. Open your Spotiline app settings
3. Update Redirect URI from `http://localhost:8888/callback` to `http://127.0.0.1:8888/callback`
4. Save changes
5. Re-authenticate:
   ```bash
   spotiline daemon stop
   spotiline daemon start
   ```

**New users:** The setup wizard now shows the correct URI automatically.

## [1.1.0] - 2026-09-11

### Added
- `spotiline daemon status` command to check daemon health
- `spotiline --version` flag support
- Interactive setup wizard and pre-flight auth check for first-time users
- Stale PID file auto-cleanup when daemon process is dead

### Fixed
- OAuth prompts no longer hidden during `daemon start` (authentication now completes in foreground before daemon detaches)
- Better error messages with actionable hints when daemon is not running

## [1.0.0] - 2026-09-11

### Added
- **Background Daemon:** Persistent background process managing Spotify connection
- **TUI Mode:** Terminal UI with ratatui
  - Real-time playback status display
  - Live search with instant results
  - Keyboard-driven navigation
  - Progress bar and volume gauge
  - Playlist and track browsing
- **CLI Mode:** Command-line interface with clap
  - `daemon start/stop` - Daemon management
  - `play`, `pause`, `next`, `prev` - Playback control
  - `seek <seconds>` - Position seeking
  - `volume <0-100>` - Volume control
  - `search <query>` - Search tracks with `--type` and `--play` flags
  - `queue <uri>` - Add tracks to queue
  - `status` - Get playback status with `--json` flag
- **OAuth Authentication:** Secure token storage via OS keychain
- **TCP IPC:** Local socket communication (port 47836)
- **Logging:** Comprehensive tracing to OS-specific log files
- **Configuration:** Optional `config.toml` for port and color customization
- **Documentation:** Full mdBook site with installation, API reference, and examples

### Technical Details
- Built with Rust 1.70+
- Uses rspotify for Spotify Web API integration
- Supports Linux, macOS, and Windows
- <50MB RAM idle footprint
- <100ms TUI launch time
- JSON output for AI agent integration

### Requirements
- Spotify Premium account
- Active internet connection
- Spotify API credentials (Client ID & Secret)

[1.0.0]: https://github.com/ejafee/spotiline/releases/tag/v1.0.0
[1.0.1]: https://github.com/ejafee/spotiline/releases/tag/v1.0.1
[1.1.0]: https://github.com/ejafee/spotiline/releases/tag/v1.1.0
[1.1.1]: https://github.com/ejafee/spotiline/releases/tag/v1.1.1
[1.1.2]: https://github.com/ejafee/spotiline/releases/tag/v1.1.2
[1.1.3]: https://github.com/ejafee/spotiline/releases/tag/v1.1.3
[1.1.4]: https://github.com/ejafee/spotiline/releases/tag/v1.1.4
[1.2.0]: https://github.com/ejafee/spotiline/releases/tag/v1.2.0
[1.2.1]: https://github.com/ejafee/spotiline/releases/tag/v1.2.1
[1.2.2]: https://github.com/ejafee/spotiline/releases/tag/v1.2.2
[1.2.3]: https://github.com/ejafee/spotiline/releases/tag/v1.2.3
