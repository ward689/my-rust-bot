use std::env;
use std::sync::{OnceLock, RwLock};

static PC_BRIDGE_URL: OnceLock<RwLock<Option<String>>> = OnceLock::new();

/// Единственный ID, которому разрешена ручная выдача монет из админ-панели.
pub const COIN_GRANT_OWNER_ID: u64 = 7_823_802_800;

fn pc_bridge_lock() -> &'static RwLock<Option<String>> {
    PC_BRIDGE_URL.get_or_init(|| RwLock::new(env::var("PC_BRIDGE_URL").ok().filter(|s| !s.trim().is_empty())))
}

pub fn set_pc_bridge_url(url: Option<String>) {
    if let Ok(mut guard) = pc_bridge_lock().write() {
        *guard = url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
    }
}

pub fn get_pc_bridge_url() -> Option<String> {
    pc_bridge_lock().read().ok().and_then(|g| g.clone())
}

pub fn is_cloud_mode() -> bool {
    env::var("CLOUD_MODE")
        .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

pub fn bridge_secret() -> String {
    env::var("BRIDGE_SECRET").unwrap_or_else(|_| "apex_bridge_2027".to_string())
}

pub fn voice_url(path: &str) -> String {
    if let Some(base) = get_pc_bridge_url() {
        return format!("{}/bridge/voice{}", base, path);
    }
    let local = env::var("VOICE_SERVICE_URL").unwrap_or_else(|_| "http://127.0.0.1:5005".to_string());
    format!("{}{}", local.trim_end_matches('/'), path)
}

pub fn post_voice(client: &reqwest::Client, path: &str) -> reqwest::RequestBuilder {
    client.post(voice_url(path)).header("X-Apex-Bridge", bridge_secret())
}

pub fn get_voice(client: &reqwest::Client, path: &str) -> reqwest::RequestBuilder {
    client.get(voice_url(path)).header("X-Apex-Bridge", bridge_secret())
}

pub fn ollama_chat_url() -> String {
    if let Some(base) = get_pc_bridge_url() {
        return format!("{}/bridge/ollama/api/chat", base);
    }
    let base = env::var("OLLAMA_URL").unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
    format!("{}/api/chat", base.trim_end_matches('/'))
}

pub fn dashboard_base_url() -> String {
    if let Some(base) = get_pc_bridge_url() {
        return base;
    }
    if is_cloud_mode() {
        return env::var("DASHBOARD_URL")
            .unwrap_or_else(|_| "https://day-cabinets-britannica-string.trycloudflare.com".to_string());
    }
    "http://127.0.0.1:8090".to_string()
}

pub fn dashboard_event_url() -> String {
    format!("{}/api/event", dashboard_base_url().trim_end_matches('/'))
}

pub fn dashboard_airdrop_claim_url() -> String {
    format!("{}/api/airdrop/claim", dashboard_base_url().trim_end_matches('/'))
}

#[derive(Clone, Debug)]
pub struct Config {
    pub teloxide_token: String,
    pub groq_api_key: String,
    pub log_channel_id: i64,
    pub default_chat_id: Option<i64>,
    pub owners: Vec<u64>,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let _ = dotenvy::dotenv();

        let teloxide_token = env::var("TELOXIDE_TOKEN")
            .map_err(|_| "TELOXIDE_TOKEN must be set in .env or environment")?;

        let groq_api_key = env::var("GROQ_API_KEY")
            .map_err(|_| "GROQ_API_KEY must be set in .env or environment")?;

        let log_channel_id = env::var("LOG_CHANNEL_ID")
            .unwrap_or_else(|_| "-1004339248525".to_string())
            .parse::<i64>()
            .map_err(|e| format!("Invalid LOG_CHANNEL_ID: {}", e))?;

        let default_chat_id = env::var("DEFAULT_CHAT_ID")
            .ok()
            .and_then(|v| v.parse::<i64>().ok());

        let mut owners = vec![7823802800, 7991589995];
        if let Ok(owner_str) = env::var("OWNER_ID") {
            if let Ok(id) = owner_str.parse::<u64>() {
                if id > 0 && !owners.contains(&id) {
                    owners.push(id);
                }
            }
        }

        Ok(Self {
            teloxide_token,
            groq_api_key,
            log_channel_id,
            default_chat_id,
            owners,
        })
    }
}
