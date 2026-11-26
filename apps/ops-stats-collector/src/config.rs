//! Collector configuration. Paths name local services and a local database.

use std::{path::Path, path::PathBuf};

use serde::Deserialize;

/// One collector configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Scrape spacing; the default is 60 seconds.
    #[serde(default = "default_interval")]
    pub interval_seconds: u64,
    /// Local redb file.
    pub database: PathBuf,
    /// Mailbox loopback stats URL, for example `http://127.0.0.1:9465/stats`.
    #[serde(default)]
    pub mailbox_stats: Option<String>,
    /// Push-gateway loopback stats URL.
    #[serde(default)]
    pub push_stats: Option<String>,
    /// Relay Prometheus endpoint on loopback.
    #[serde(default = "default_relay")]
    pub relay_metrics: String,
    /// systemd units whose restart counter is read.
    #[serde(default)]
    pub services: Vec<String>,
    /// Filesystem whose use is reported; defaults to the database directory.
    #[serde(default)]
    pub disk_path: Option<PathBuf>,
}

fn default_interval() -> u64 {
    60
}

fn default_relay() -> String {
    "http://127.0.0.1:9090/metrics".to_owned()
}

impl Config {
    /// Reads and validates one TOML file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let config: Self =
            toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        if config.interval_seconds == 0 {
            return Err(format!(
                "{}: interval_seconds must be positive",
                path.display()
            ));
        }
        for (name, url) in [
            ("mailbox_stats", config.mailbox_stats.as_deref()),
            ("push_stats", config.push_stats.as_deref()),
        ] {
            if let Some(url) = url {
                require_loopback(name, url)?;
            }
        }
        require_loopback("relay_metrics", &config.relay_metrics)?;
        Ok(config)
    }

    /// The filesystem path used for disk gauges.
    #[must_use]
    pub fn disk_path(&self) -> &Path {
        self.disk_path
            .as_deref()
            .or_else(|| self.database.parent())
            .unwrap_or_else(|| Path::new("."))
    }
}

fn require_loopback(name: &str, url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("{name}: invalid URL"))?;
    let host = parsed.host_str().unwrap_or("");
    if host != "127.0.0.1" && host != "::1" && host != "localhost" {
        return Err(format!("{name}: only a loopback URL is allowed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn parse(text: &str) -> Result<Config, String> {
        let config: Config = toml::from_str(text).map_err(|error| error.to_string())?;
        if let Some(url) = config.mailbox_stats.as_deref() {
            require_loopback("mailbox_stats", url)?;
        }
        Ok(config)
    }

    #[test]
    fn the_example_parses_and_public_sources_are_refused() {
        let example = include_str!("../../../deploy/ops-stats/config.example.toml");
        let config: Config = toml::from_str(example).unwrap();
        assert_eq!(config.interval_seconds, 60);
        assert!(parse("database='x'\nmailbox_stats='http://10.0.0.1:1/stats'\n").is_err());
        assert!(parse("database='x'\nmailbox_stats='http://127.0.0.1:1/stats'\n").is_ok());
    }
}
