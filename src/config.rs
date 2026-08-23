use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::Deserialize;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Args {
    #[arg(long, default_value = "config.toml")]
    config: PathBuf,
    #[arg(long, env = "TEAMVIEWRELAY_RELAY_URL")]
    relay_url: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_ROOM_CODE")]
    room_code: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_SOURCE_URL")]
    source_url: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_SOURCE_COOKIE_FILE")]
    source_cookie_file: Option<PathBuf>,
    #[arg(long, env = "TEAMVIEWRELAY_SOURCE_USER_AGENT")]
    source_user_agent: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_SOURCE_REFERER")]
    source_referer: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_DISPLAY_NAME")]
    display_name: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_POSITION_RESOLUTION_BLOCKS")]
    position_resolution_blocks: Option<f64>,
    #[arg(long, env = "TEAMVIEWRELAY_POLL_INTERVAL_SECS")]
    poll_interval_secs: Option<u64>,
    #[arg(long, env = "TEAMVIEWRELAY_FAILURE_GRACE_SECS")]
    failure_grace_secs: Option<u64>,
    #[arg(
        long,
        env = "TEAMVIEWRELAY_NORMALIZE_DIMENSIONS",
        action = clap::ArgAction::Set
    )]
    normalize_dimensions: Option<bool>,
    #[arg(long, env = "TEAMVIEWRELAY_SOURCE_ID")]
    source_id: Option<Uuid>,
    #[arg(long, env = "TEAMVIEWRELAY_HISTORY_STATE_PATH")]
    history_state_path: Option<PathBuf>,
    #[arg(long, env = "TEAMVIEWRELAY_HISTORY_RETENTION_DAYS")]
    history_retention_days: Option<u64>,
    #[arg(long, env = "TEAMVIEWRELAY_HISTORY_FLUSH_INTERVAL_SECS")]
    history_flush_interval_secs: Option<u64>,
    #[arg(long, env = "TEAMVIEWRELAY_RELATIONSHIPS_URL")]
    relationships_url: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_RELATIONSHIPS_FORMAT")]
    relationships_format: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_RELATIONSHIPS_POLL_INTERVAL_SECS")]
    relationships_poll_interval_secs: Option<u64>,
    #[arg(long, env = "TEAMVIEWRELAY_RELATIONSHIPS_STALE_AFTER_SECS")]
    relationships_stale_after_secs: Option<u32>,
    #[arg(long, env = "TEAMVIEWRELAY_REALM_ID")]
    realm_id: Option<String>,
    #[arg(long, env = "TEAMVIEWRELAY_RELATIONSHIP_DATASET_ID")]
    relationship_dataset_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    relay_url: Option<String>,
    room_code: Option<String>,
    source_url: Option<String>,
    source_cookie_file: Option<PathBuf>,
    source_user_agent: Option<String>,
    source_referer: Option<String>,
    display_name: Option<String>,
    position_resolution_blocks: Option<f64>,
    poll_interval_secs: Option<u64>,
    failure_grace_secs: Option<u64>,
    normalize_dimensions: Option<bool>,
    source_id: Option<Uuid>,
    history_state_path: Option<PathBuf>,
    history_retention_days: Option<u64>,
    history_flush_interval_secs: Option<u64>,
    relationships_url: Option<String>,
    relationships_format: Option<String>,
    relationships_poll_interval_secs: Option<u64>,
    relationships_stale_after_secs: Option<u32>,
    realm_id: Option<String>,
    relationship_dataset_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub relay_url: Url,
    pub room_code: String,
    pub source_url: Url,
    pub source_cookie_file: Option<PathBuf>,
    pub source_user_agent: Option<String>,
    pub source_referer: Option<String>,
    pub display_name: String,
    pub position_resolution_blocks: f64,
    pub poll_interval: Duration,
    pub failure_grace: Duration,
    pub normalize_dimensions: bool,
    pub source_id: Uuid,
    pub history_state_path: PathBuf,
    pub history_retention_days: u64,
    pub history_flush_interval: Duration,
    pub relationships_url: Option<Url>,
    pub relationships_format: String,
    pub relationships_poll_interval: Duration,
    pub relationships_stale_after_secs: u32,
    pub realm_id: String,
    pub relationship_dataset_id: String,
}

impl Config {
    pub fn load() -> Result<Self> {
        let args = Args::parse();
        let file = if args.config.is_file() {
            let raw = fs::read_to_string(&args.config)
                .with_context(|| format!("read config {}", args.config.display()))?;
            toml::from_str::<FileConfig>(&raw)
                .with_context(|| format!("parse config {}", args.config.display()))?
        } else {
            FileConfig::default()
        };

        let relay_raw = args
            .relay_url
            .or(file.relay_url)
            .context("relay_url is required (config, --relay-url, or TEAMVIEWRELAY_RELAY_URL)")?;
        let relay_url = Url::parse(&relay_raw).context("invalid relay_url")?;
        if !matches!(relay_url.scheme(), "ws" | "wss") {
            bail!("relay_url must use ws or wss");
        }

        let source_raw = args.source_url.or(file.source_url).context(
            "source_url is required (config, --source-url, or TEAMVIEWRELAY_SOURCE_URL)",
        )?;
        let source_url = Url::parse(&source_raw).context("invalid source_url")?;
        if !matches!(source_url.scheme(), "http" | "https") {
            bail!("source_url must use http or https");
        }

        let source_cookie_file = args.source_cookie_file.or(file.source_cookie_file);
        let source_user_agent = args
            .source_user_agent
            .or(file.source_user_agent)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let source_referer = args
            .source_referer
            .or(file.source_referer)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        let room_code = args
            .room_code
            .or(file.room_code)
            .unwrap_or_else(|| "default".to_owned())
            .trim()
            .to_owned();
        if room_code.is_empty() {
            bail!("room_code must not be empty");
        }

        let display_name = args
            .display_name
            .or(file.display_name)
            .unwrap_or_else(|| "Squaremap".to_owned())
            .trim()
            .to_owned();
        if display_name.is_empty() {
            bail!("display_name must not be empty");
        }
        let position_resolution_blocks = args
            .position_resolution_blocks
            .or(file.position_resolution_blocks)
            .unwrap_or(1.0);
        if !position_resolution_blocks.is_finite() || position_resolution_blocks <= 0.0 {
            bail!("position_resolution_blocks must be finite and positive");
        }

        let poll_secs = args
            .poll_interval_secs
            .or(file.poll_interval_secs)
            .unwrap_or(5);
        let grace_secs = args
            .failure_grace_secs
            .or(file.failure_grace_secs)
            .unwrap_or(30);
        if poll_secs == 0 || grace_secs == 0 {
            bail!("poll_interval_secs and failure_grace_secs must be positive");
        }
        let normalize_dimensions = args
            .normalize_dimensions
            .or(file.normalize_dimensions)
            .unwrap_or(true);

        let source_id = args.source_id.or(file.source_id).unwrap_or_else(|| {
            let seed = format!("{}|{}|{}", relay_url, room_code, source_url);
            Uuid::new_v5(&Uuid::NAMESPACE_URL, seed.as_bytes())
        });
        let history_state_path = args
            .history_state_path
            .or(file.history_state_path)
            .unwrap_or_else(|| PathBuf::from("data/history-v1.json"));
        let history_retention_days = args
            .history_retention_days
            .or(file.history_retention_days)
            .unwrap_or(90);
        let history_flush_interval_secs = args
            .history_flush_interval_secs
            .or(file.history_flush_interval_secs)
            .unwrap_or(60);
        if history_flush_interval_secs == 0 {
            bail!("history_flush_interval_secs must be positive");
        }

        let relationships_url = args
            .relationships_url
            .or(file.relationships_url)
            .map(|raw| Url::parse(&raw).context("invalid relationships_url"))
            .transpose()?;
        if relationships_url
            .as_ref()
            .is_some_and(|url| !matches!(url.scheme(), "http" | "https"))
        {
            bail!("relationships_url must use http or https");
        }
        let relationships_format = args
            .relationships_format
            .or(file.relationships_format)
            .unwrap_or_else(|| crate::political::FORMAT.to_owned());
        if relationships_format != crate::political::FORMAT {
            bail!("unsupported relationships_format: {relationships_format}");
        }
        let relationships_poll_interval_secs = args
            .relationships_poll_interval_secs
            .or(file.relationships_poll_interval_secs)
            .unwrap_or(300);
        if relationships_poll_interval_secs == 0 {
            bail!("relationships_poll_interval_secs must be positive");
        }
        let relationships_stale_after_secs = args
            .relationships_stale_after_secs
            .or(file.relationships_stale_after_secs)
            .unwrap_or(604_800);
        if relationships_stale_after_secs == 0 {
            bail!("relationships_stale_after_secs must be positive");
        }
        let realm_id = args
            .realm_id
            .or(file.realm_id)
            .unwrap_or_else(|| room_code.clone())
            .trim()
            .to_owned();
        let relationship_dataset_id = args
            .relationship_dataset_id
            .or(file.relationship_dataset_id)
            .unwrap_or_else(|| "political-directory".to_owned())
            .trim()
            .to_owned();
        if realm_id.is_empty() || relationship_dataset_id.is_empty() {
            bail!("realm_id and relationship_dataset_id must not be empty");
        }
        if relationships_url.is_some() && realm_id != room_code {
            bail!("realm_id must match room_code for relationship queries");
        }

        Ok(Self {
            relay_url,
            room_code,
            source_url,
            source_cookie_file,
            source_user_agent,
            source_referer,
            display_name,
            position_resolution_blocks,
            poll_interval: Duration::from_secs(poll_secs),
            failure_grace: Duration::from_secs(grace_secs),
            normalize_dimensions,
            source_id,
            history_state_path,
            history_retention_days,
            history_flush_interval: Duration::from_secs(history_flush_interval_secs),
            relationships_url,
            relationships_format,
            relationships_poll_interval: Duration::from_secs(relationships_poll_interval_secs),
            relationships_stale_after_secs,
            realm_id,
            relationship_dataset_id,
        })
    }
}
