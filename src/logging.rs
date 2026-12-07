use anyhow::Result;
use std::path::PathBuf;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// Default log filter that keeps application logs at `info` while suppressing
/// `rspotify_http`'s `info`-level request dumps (which contain unredacted
/// `Authorization` Bearer/Basic headers).
pub const DEFAULT_LOG_FILTER: &str = "spotiline=info,rspotify=warn,rspotify_http=warn";

/// Maximum number of daily rotated log files retained on disk.
pub const MAX_LOG_FILES: usize = 7;

pub fn build_env_filter(rust_log: Option<&str>) -> EnvFilter {
    match rust_log {
        Some(spec) if !spec.trim().is_empty() => match EnvFilter::try_new(spec) {
            Ok(mut filter) => {
                // Prevent accidental Authorization header dumps from blanket `RUST_LOG=debug`
                // unless the caller explicitly targets `rspotify_http`.
                if !spec.contains("rspotify_http") {
                    if let Ok(directive) = "rspotify_http=warn".parse() {
                        filter = filter.add_directive(directive);
                    }
                }
                filter
            }
            Err(_) => EnvFilter::new(DEFAULT_LOG_FILTER),
        },
        _ => EnvFilter::new(DEFAULT_LOG_FILTER),
    }
}

pub fn init_logging() -> Result<WorkerGuard> {
    let log_dir = get_log_dir()?;
    std::fs::create_dir_all(&log_dir)?;

    let file_appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("spotiline.log")
        .max_log_files(MAX_LOG_FILES)
        .build(log_dir)?;

    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = build_env_filter(std::env::var("RUST_LOG").ok().as_deref());

    tracing_subscriber::registry()
        .with(env_filter)
        .with(fmt::layer().with_ansi(false).with_writer(non_blocking))
        .init();

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        tracing::error!("PANIC: {:?}", panic_info);
        default_hook(panic_info);
    }));

    Ok(guard)
}

pub fn get_log_dir() -> Result<PathBuf> {
    let log_dir = if cfg!(target_os = "windows") {
        dirs::data_local_dir()
            .ok_or_else(|| anyhow::anyhow!("Cannot find local data dir"))?
            .join("spotiline")
            .join("logs")
    } else if cfg!(target_os = "macos") {
        dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Cannot find home dir"))?
            .join("Library")
            .join("Logs")
            .join("spotiline")
    } else {
        dirs::data_local_dir()
            .ok_or_else(|| anyhow::anyhow!("Cannot find local data dir"))?
            .join("spotiline")
    };

    Ok(log_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_filter_suppresses_rspotify_http_info() {
        let filter = build_env_filter(None);
        let spec = filter.to_string();
        assert!(spec.contains("spotiline=info"), "got: {spec}");
        assert!(spec.contains("rspotify=warn"), "got: {spec}");
        assert!(spec.contains("rspotify_http=warn"), "got: {spec}");
    }

    #[test]
    fn test_empty_or_invalid_rust_log_falls_back_to_safe_default() {
        assert_eq!(
            build_env_filter(Some("   ")).to_string(),
            build_env_filter(None).to_string()
        );
        assert_eq!(
            build_env_filter(Some("invalid[directive")).to_string(),
            build_env_filter(None).to_string()
        );
    }

    #[test]
    fn test_custom_rust_log_respected() {
        let filter = build_env_filter(Some("spotiline=debug,rspotify_http=error"));
        let spec = filter.to_string();
        assert!(spec.contains("spotiline=debug"), "got: {spec}");
        assert!(spec.contains("rspotify_http=error"), "got: {spec}");
    }

    #[test]
    fn test_blanket_debug_still_clamps_rspotify_http() {
        let filter = build_env_filter(Some("debug"));
        let spec = filter.to_string();
        assert!(spec.contains("debug"), "got: {spec}");
        assert!(spec.contains("rspotify_http=warn"), "got: {spec}");
    }
}
