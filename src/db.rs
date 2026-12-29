use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

static STATE_SAVE_LOCK: LazyLock<AsyncMutex<()>> = LazyLock::new(|| AsyncMutex::new(()));

pub const DEFAULT_OWNERS: [u64; 2] = [7823802800, 7991589995];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManagedChat {
    pub id: i64,
    pub title: String,
    pub anti_raid: bool,
    pub auto_delete_service: bool,
    pub ai_enabled: bool,
    pub ai_sensitivity: u8, // 1: Low, 2: Medium, 3: Strict
    pub sync_moderation: bool,
    pub anti_channel: bool, // Block messages from channels
    pub voice_scan: bool,   // Whisper transcription of voices and video notes
    pub name_scan: bool,    // Scan first/last names on join
    pub deobfuscate: bool,  // Homoglyphs and invisible unicode cleanup
    pub anti_nuke: bool,    // Demote rogue admin if >= 20 bans in 2 min
    pub auto_slowmode: bool,// Auto slowmode on flood
    #[serde(default)]
    pub auto_clean_commands: bool, // Auto-delete user's command triggers
    #[serde(default)]
    pub anonymous_admin: bool,     // Anonymous admin in moderation actions
    #[serde(default)]
    pub custom_ai_rules: String,   // Per-chat custom instructions for AI moderation
    #[serde(default)]
    pub custom_ai_whitelist_words: Vec<String>,
    #[serde(default = "default_cat_mode")]
    pub ai_cat_drugs: String,      // "normal" | "strict" | "off"
    #[serde(default = "default_cat_mode")]
    pub ai_cat_nazism: String,
    #[serde(default = "default_cat_mode")]
    pub ai_cat_ads: String,
    #[serde(default = "default_cat_mode")]
    pub ai_cat_nsfw: String,
    #[serde(default = "default_true")]
    pub ai_double_judge: bool,     // 4B -> 120B check on borderline cases
    #[serde(default = "default_true")]
    pub ai_newbie_strict: bool,    // Stricter on newcomers (< 5 msgs), softer on regulars (>= 30 msgs)
    #[serde(default)]
    pub ai_faq: String,            // Per-chat FAQ / knowledge base for AI auto-assistant
    #[serde(default)]
    pub lockdown: bool,            // Strict lockdown: only admins can send messages
}

fn default_cat_mode() -> String {
    "normal".to_string()
}

fn default_true() -> bool {
    true
}

impl Default for ManagedChat {
    fn default() -> Self {
        Self {
            id: 0,
            title: "Группа".to_string(),
            anti_raid: false,
            auto_delete_service: true,
            ai_enabled: true,
            ai_sensitivity: 2,
            sync_moderation: true,
            anti_channel: true,
            voice_scan: true,
            name_scan: true,
            deobfuscate: true,
            anti_nuke: true,
            auto_slowmode: false,
            auto_clean_commands: false,
            anonymous_admin: false,
            custom_ai_rules: String::new(),
            custom_ai_whitelist_words: Vec::new(),
            ai_cat_drugs: default_cat_mode(),
            ai_cat_nazism: default_cat_mode(),
            ai_cat_ads: default_cat_mode(),
            ai_cat_nsfw: default_cat_mode(),
            ai_double_judge: true,
            ai_newbie_strict: true,
            ai_faq: String::new(),
            lockdown: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdminUser {
    pub user_id: u64,
    pub username: Option<String>,
    pub is_owner: bool,
    pub added_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct WarnRecord {
    pub user_id: u64,
    pub chat_id: i64,
    pub count: u32,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarriageRecord {
    pub spouse_id: u64,
    pub spouse_name: String,
    pub married_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminEconomyOp {
    TakeCoins,
    GiveSnowflakes,
    TakeSnowflakes,
    GiveTitle,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PendingAction {
    WaitingForChatId,
    WaitingForAdminId,
    WaitingForPassword { target_chat_id: i64 },
    WaitingForAnonNote { target_chat_id: i64 },
    WaitingForCrushTarget { target_chat_id: i64 },
    WaitingForBroadcast,
    WaitingForChatAnnouncement { target_chat_id: i64 },
    WaitingForMultiAnnouncement,
    WaitingForClownTarget { target_chat_id: i64 },
    WaitingForPoliteTarget { target_chat_id: i64 },
    WaitingForGodVoice { target_chat_id: i64 },
    WaitingForShieldAdd { target_chat_id: i64 },
    WaitingForShieldDel { target_chat_id: i64 },
    WaitingForGodPassword { target_chat_id: i64 },
    WaitingForWhitelistChannelAdd { target_chat_id: i64 },
    WaitingForWhitelistChannelDel { target_chat_id: i64 },
    WaitingForTimedAnnounceTime { target_chat_id: i64 },
    WaitingForTimedAnnounceText { target_chat_id: i64, duration_secs: i64 },
    WaitingForMultiTimedAnnounceTime,
    WaitingForMultiTimedAnnounceText { duration_secs: i64 },
    WaitingForNewMasterPassword { target_chat_id: i64 },
    WaitingForRoleAssignTarget { target_chat_id: i64, role: String },
    WaitingForAdWhitelistAdd { target_chat_id: i64 },
    WaitingForAdWhitelistDel { target_chat_id: i64 },
    WaitingForCaptchaTarget { target_chat_id: i64 },
    WaitingForCoinGrantUsername { target_chat_id: i64 },
    WaitingForCoinGrantAmount { target_chat_id: i64, target_uid: u64, target_name: String },
    WaitingForAdminEconomyTarget { target_chat_id: i64, op: AdminEconomyOp },
    WaitingForAdminEconomyAmount { target_chat_id: i64, target_uid: u64, target_name: String, op: AdminEconomyOp },
    WaitingForCustomAiRules { target_chat_id: i64 },
    WaitingForAiTestPhrase { target_chat_id: i64 },
    WaitingForAiWhitelistWords { target_chat_id: i64 },
    WaitingForAiFaq { target_chat_id: i64 },
    WaitingForGlobalBanTarget { target_chat_id: i64 },
    WaitingForBirthdayUsername { target_chat_id: i64 },
    WaitingForBirthdayDate {
        target_chat_id: i64,
        target_uid: u64,
        target_name: String,
        target_username: Option<String>,
    },
    WaitingForMarketPrice {
        target_chat_id: i64,
        title_key: String,
    },
    WaitingForApexIdTarget { target_chat_id: i64 },
    WaitingForIdeaText { category: String },
    WaitingForIdeaReply { idea_id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiFeedbackExample {
    pub text: String,
    pub is_violation: bool,
    pub note: String,
    pub added_at: i64,
}

/// Тяжёлый случай ИИ (сексуальное насилие над детьми), который нельзя
/// применять автоматически: сначала подтверждение владельца в лог-канале.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SevereModerationCase {
    pub id: String,
    pub chat_id: i64,
    pub chat_title: String,
    pub message_id: i32,
    pub user_id: u64,
    pub user_html: String,
    pub source_kind: String,
    pub content: String,
    pub reason: String,
    pub confidence: f32,
    pub created_at: i64,
    /// "pending" | "confirmed" | "rejected" | "done"
    pub state: String,
    pub confirmed_by: Option<u64>,
    pub log_channel_id: Option<i64>,
    pub log_message_id: Option<i32>,
    pub resolution: Option<String>,
}

/// Обращение участника из Apex Idea Box. Карточка уходит только владельцу.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FeedbackIdea {
    pub id: String,
    pub user_id: u64,
    pub user_name: String,
    pub username: Option<String>,
    pub category: String,
    pub text: String,
    pub created_at: i64,
    pub reply: Option<String>,
    pub replied_at: Option<i64>,
}

/// Ставка игрока в общем Crash-раунде чата.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrashBet {
    pub user_id: u64,
    pub user_name: String,
    pub username: Option<String>,
    /// "coins" | "snowflakes"
    pub currency: String,
    pub amount: i64,
    pub cashout_multiplier: Option<f64>,
    pub payout: Option<i64>,
}

/// Один активный/последний Crash-раунд чата.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrashRound {
    pub id: String,
    pub chat_id: i64,
    pub panel_message_id: i32,
    /// "betting" | "running" | "finished"
    pub phase: String,
    pub created_at_ms: i64,
    pub betting_ends_at_ms: i64,
    pub running_started_at_ms: Option<i64>,
    pub crash_multiplier: f64,
    pub finished_at_ms: Option<i64>,
    pub bets: HashMap<u64, CrashBet>,
}

/// Участник события Apex Events.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventRsvp {
    pub user_id: u64,
    pub display_name: String,
    pub username: Option<String>,
    /// "go" | "maybe" | "no"
    pub status: String,
    pub updated_at: i64,
}

/// Событие/встреча, созданная администратором чата.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatEvent {
    pub id: String,
    pub chat_id: i64,
    pub title: String,
    pub description: String,
    pub location: String,
    pub starts_at: i64,
    pub created_by: u64,
    pub created_at: i64,
    pub message_id: i32,
    #[serde(default)]
    pub rsvps: HashMap<u64, EventRsvp>,
    #[serde(default)]
    pub reminded_1h: bool,
}

/// День рождения, зарегистрированный администратором в панели.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BirthdayEntry {
    pub chat_id: i64,
    pub user_id: u64,
    pub username: Option<String>,
    pub display_name: String,
    pub day: u8,
    pub month: u8,
    pub year: Option<i32>,
    pub added_by: u64,
    pub added_at: i64,
}

/// Лот Apex Market: продажа зимнего титула за коины.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarketListing {
    pub id: String,
    pub chat_id: i64,
    pub seller_id: u64,
    pub seller_name: String,
    pub seller_username: Option<String>,
    pub title_key: String,
    pub price: i64,
    pub created_at: i64,
}

/// Подтверждённый админом случай, который ИИ пропустил. Используется
/// как осторожный положительный пример в промпте.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiMissedExample {
    pub text: String,
    pub chat_id: i64,
    pub note: String,
    pub added_at: i64,
    pub added_by: u64,
}

/// Последнее сообщение чата для контекста Apex AI Brain.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrainMessageEntry {
    pub user_id: u64,
    pub display_name: String,
    pub username: Option<String>,
    pub text: String,
    pub timestamp: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveCaptcha {
    pub chat_id: i64,
    pub user_id: u64,
    pub challenge_name: String,
    pub correct_emoji: String,
    pub options: Vec<String>,
    pub expires_at: i64,
    pub message_id: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisionSettings {
    pub enabled: bool,
    pub scan_photos: bool,
    pub scan_videos: bool,
    pub scan_video_notes: bool,
    pub scan_stickers: bool,
    pub scan_qr: bool,
    pub action: String, // "mute_2m", "delete_only", "ban"
}

impl Default for VisionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            scan_photos: true,
            scan_videos: true,
            scan_video_notes: true,
            scan_stickers: false,
            scan_qr: true,
            action: "mute_2m".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RolePermissions {
    #[serde(default = "default_role_rank")]
    pub rank: u8,           // Iris-style level 1..=5
    pub max_mute_secs: i64, // 0 = unlimited
    pub can_ban: bool,
    pub can_kick: bool,
    pub can_warn: bool,
    pub can_unmute: bool,
    pub can_settings: bool,
    #[serde(default)]
    pub can_ai_tuning: bool,
    #[serde(default)]
    pub can_global_ban: bool,
    #[serde(default)]
    pub daily_ban_limit: u32, // 0 = unlimited
}

fn default_role_rank() -> u8 {
    1
}

pub fn normalize_role_key(role: &str) -> &'static str {
    match role.trim() {
        "owner" | "Владелец бота" | "Владелец" => "owner",
        "leadership" | "Руководство" => "leadership",
        "head_admin" | "Главный администратор" | "Главный админ" => "head_admin",
        "senior_admin" | "Старший администратор" | "Старший админ" => "senior_admin",
        "junior_admin" | "Младший администратор" | "Младший админ" => "junior_admin",
        _ => "junior_admin",
    }
}

pub fn default_role_permissions() -> HashMap<String, RolePermissions> {
    let mut map = HashMap::new();
    map.insert("junior_admin".to_string(), RolePermissions {
        rank: 1,
        max_mute_secs: 3600, // 1 hour max
        can_ban: false,
        can_kick: false,
        can_warn: true,
        can_unmute: true,
        can_settings: false,
        can_ai_tuning: false,
        can_global_ban: false,
        daily_ban_limit: 3,
    });
    map.insert("senior_admin".to_string(), RolePermissions {
        rank: 2,
        max_mute_secs: 86400, // 24 hours max
        can_ban: false,
        can_kick: true,
        can_warn: true,
        can_unmute: true,
        can_settings: false,
        can_ai_tuning: false,
        can_global_ban: false,
        daily_ban_limit: 5,
    });
    map.insert("head_admin".to_string(), RolePermissions {
        rank: 3,
        max_mute_secs: 0, // unlimited
        can_ban: true,
        can_kick: true,
        can_warn: true,
        can_unmute: true,
        can_settings: true,
        can_ai_tuning: true,
        can_global_ban: false,
        daily_ban_limit: 15,
    });
    map.insert("leadership".to_string(), RolePermissions {
        rank: 4,
        max_mute_secs: 0,
        can_ban: true,
        can_kick: true,
        can_warn: true,
        can_unmute: true,
        can_settings: true,
        can_ai_tuning: true,
        can_global_ban: true,
        daily_ban_limit: 0,
    });
    map.insert("owner".to_string(), RolePermissions {
        rank: 5,
        max_mute_secs: 0,
        can_ban: true,
        can_kick: true,
        can_warn: true,
        can_unmute: true,
        can_settings: true,
        can_ai_tuning: true,
        can_global_ban: true,
        daily_ban_limit: 0,
    });
    map
}

pub fn get_role_badge(role: &str) -> &'static str {
    match normalize_role_key(role) {
        "owner" => "👑 Владелец бота",
        "leadership" => "⚜️ Руководство",
        "head_admin" => "⚡ Главный админ",
        "senior_admin" => "🛡️ Старший админ",
        "junior_admin" => "🔰 Младший админ",
        _ => "👤 Администратор",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimedAnnouncement {
    pub chat_id: i64,
    pub message_id: i32,
    pub delete_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WhitelistChannelEntry {
    pub id: Option<i64>,
    pub username: Option<String>,
    pub title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatSnapshot {
    pub created_at: i64,
    pub chat: ManagedChat,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GodDropSession {
    pub drop_id: String,
    pub chat_id: i64,
    pub amount: i64,
    pub max_claims: u32,
    pub claimed_users: Vec<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnakeGame {
    pub snake: Vec<(i32, i32)>,
    pub food: (i32, i32),
    pub score: u32,
    pub user_id: u64,
    pub game_over: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct MusicTrack {
    pub title: String,
    pub url: String,
    pub requested_by: String,
    pub requested_by_id: u64,
    pub is_playing: bool,
    pub volume: u32,
    #[serde(default)]
    pub is_8d: bool,
    #[serde(default)]
    pub is_video: bool,
    #[serde(default)]
    pub media_type: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuoteRecord {
    pub id: usize,
    pub text: String,
    pub author_name: String,
    pub author_id: u64,
    pub saved_by: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoteMuteSession {
    pub target_id: u64,
    pub target_name: String,
    pub chat_id: i64,
    pub votes_for: Vec<u64>,     // user_ids
    pub votes_against: Vec<u64>, // user_ids
    pub created_at: i64,
    pub message_id: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveSantaRiddle {
    pub question: String,
    pub answers: Vec<String>,
    pub reward_points: u32,
    pub reward_coins: i64,
    pub created_at: i64,
    #[serde(default)]
    pub message_id: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SantaGiftDrop {
    pub chat_id: i64,
    pub reward_coins: i64,
    pub reward_points: u32,
    pub max_claims: usize,
    pub claimed_by: HashSet<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GrinchRiddleState {
    pub riddle_id: u32,
    pub created_at: i64,
    pub message_id: i32,
    #[serde(default)]
    pub forced: bool,
}

#[derive(Clone, Debug)]
pub struct GrinchSolveResult {
    pub riddle_id: u32,
    pub correct_answer: String,
    pub reward_points: u32,
    pub reward_coins: i64,
    pub message_id: i32,
    pub player_solved: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AmnestyStats {
    pub warned_users_cleared: usize,
    pub warns_cleared: usize,
    pub restrictions_cleared: usize,
    pub mutes_cleared: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppData {
    pub owners: Vec<u64>,
    pub admins: HashMap<u64, AdminUser>,
    pub chats: HashMap<i64, ManagedChat>,
    pub warns: HashMap<String, WarnRecord>, // Key: "{user_id}_{chat_id}"
    pub marriages: HashMap<u64, MarriageRecord>, // Key: user_id
    #[serde(default)]
    pub custom_log_channel: Option<i64>,
    #[serde(default)]
    pub quotes: HashMap<i64, Vec<QuoteRecord>>,
    #[serde(default)]
    pub balances: HashMap<u64, i64>,
    #[serde(default)]
    pub daily_bonus_claim: HashMap<u64, i64>,
    #[serde(default)]
    pub usernames: HashMap<String, u64>, // lowercase username -> user_id
    #[serde(default)]
    pub last_anon_note_time: HashMap<i64, i64>, // chat_id -> timestamp
    #[serde(default)]
    pub crushes: HashMap<u64, u64>, // user_id -> target_user_id
    #[serde(default)]
    pub polite_mode: HashMap<u64, i64>, // user_id -> expire_timestamp
    #[serde(default)]
    pub clown_mode: HashMap<u64, i64>, // user_id -> expire_timestamp
    #[serde(default)]
    pub voice_ban: HashMap<u64, i64>, // user_id -> expire_timestamp
    #[serde(default)]
    pub sticker_ban: HashMap<u64, i64>, // user_id -> expire_timestamp
    #[serde(default)]
    pub user_message_count: HashMap<u64, u32>,
    #[serde(default)]
    pub user_first_seen: HashMap<u64, i64>,
    #[serde(default)]
    pub cookie_cooldowns: HashMap<u64, i64>, // user_id -> timestamp
    #[serde(default)]
    pub music_player: HashMap<i64, MusicTrack>, // chat_id -> current track
    #[serde(default)]
    pub music_public_dj: HashMap<i64, bool>, // chat_id -> is public DJ access open for current voice session
    pub global_sync: bool,
    pub ai_action: String,
    #[serde(default)]
    pub votemutes: HashMap<String, VoteMuteSession>, // key: "{chat_id}_{target_id}"
    #[serde(default)]
    pub admin_panel_tab: HashMap<String, String>, // key: "{chat_id}_{user_id}" -> "actions" | "modules" | "mutes"
    #[serde(default)]
    pub active_mutes: HashMap<String, (String, i64)>, // key: "{chat_id}_{user_id}" -> (user_name, until_ts)
    #[serde(default)]
    pub stats_messages_today: HashMap<i64, u32>,
    #[serde(default)]
    pub stats_spam_deleted: HashMap<i64, u32>,
    #[serde(default)]
    pub stats_voices_transcribed: HashMap<i64, u32>,
    #[serde(default)]
    pub pending_actions: HashMap<u64, PendingAction>,
    #[serde(default)]
    pub glass_mode: HashMap<u64, i64>, // user_id -> expire_timestamp
    #[serde(default)]
    pub game_cooldowns: HashMap<String, i64>, // "{user_id}_{game}" -> timestamp
    #[serde(default)]
    pub snake_games: HashMap<i32, SnakeGame>, // message_id -> game
    #[serde(default)]
    pub admin_actions: HashMap<String, Vec<i64>>, // "{chat_id}_{admin_id}" -> timestamps
    #[serde(default)]
    pub pending_proposals: HashMap<u64, (u64, String)>, // target_user_id -> (proposer_id, proposer_name)
    #[serde(default)]
    pub purge_mode_until: HashMap<i64, i64>, // chat_id -> until_timestamp
    #[serde(default)]
    pub authenticated_admins: HashMap<String, i64>, // "{chat_id}_{user_id}" -> timestamp
    #[serde(default)]
    pub authenticated_pm_users: HashSet<u64>,
    #[serde(default)]
    pub voice_transcripts: HashMap<String, String>, // unique_id -> transcript
    #[serde(default)]
    pub chat_message_times: HashMap<i64, Vec<i64>>, // chat_id -> timestamps
    #[serde(default)]
    pub shield_users: HashSet<u64>,
    #[serde(default = "default_whitelisted_channels_list")]
    pub whitelisted_channels_list: Vec<WhitelistChannelEntry>,
    #[serde(default)]
    pub admin_quarantine: HashMap<i64, bool>,
    #[serde(default)]
    pub chat_snapshots: HashMap<i64, ChatSnapshot>,
    #[serde(default)]
    pub auto_backup: HashMap<i64, bool>,
    #[serde(default)]
    pub god_drops: HashMap<String, GodDropSession>,
    #[serde(default)]
    pub pending_god_drop_amount: HashMap<u64, i64>,
    #[serde(default)]
    pub pending_god_drop_limit: HashMap<u64, u32>,
    #[serde(default)]
    pub rules_accepted: HashSet<String>,
    #[serde(default)]
    pub user_joined_at: HashMap<String, i64>,
    #[serde(default)]
    pub rules_reminder_sent: HashSet<String>,
    #[serde(default)]
    pub rules_welcome_msg_id: HashMap<String, i32>,
    #[serde(default)]
    pub snow_frozen_until: HashMap<String, i64>,
    #[serde(default)]
    pub snow_hits: HashMap<u64, u32>,
    #[serde(default)]
    pub timed_announcements: Vec<TimedAnnouncement>,
    #[serde(default)]
    pub custom_master_password: Option<String>,
    #[serde(default)]
    pub admin_roles: HashMap<u64, Vec<String>>,
    #[serde(default = "default_role_permissions")]
    pub role_permissions: HashMap<String, RolePermissions>,
    #[serde(default)]
    pub user_last_seen: HashMap<u64, i64>,
    #[serde(default)]
    pub user_first_names: HashMap<u64, String>,
    #[serde(default)]
    pub user_usernames: HashMap<u64, String>,
    #[serde(default)]
    pub snow_shield_until: HashMap<u64, i64>,
    #[serde(default)]
    pub vip_users: HashSet<u64>,
    #[serde(default)]
    pub ad_whitelist_users: HashSet<u64>,
    #[serde(default)]
    pub holy_immunity: HashMap<u64, i64>, // user_id -> expire_timestamp (-1 or 0 for permanent)
    #[serde(default)]
    pub voice_muted: HashMap<i64, bool>, // chat_id -> is voice call muted
    #[serde(default)]
    pub admin_audit_stats: HashMap<u64, (u32, i64)>, // admin_id -> (actions_count, last_action_ts)
    #[serde(default)]
    pub active_captchas: HashMap<String, ActiveCaptcha>,
    #[serde(default)]
    pub vision_settings: VisionSettings,
    #[serde(default)]
    pub vision_stats_scanned: u64,
    #[serde(default)]
    pub vision_stats_blocked: u64,
    #[serde(default)]
    pub trusted_users: HashSet<u64>,
    #[serde(default)]
    pub announce_selected_chats: HashMap<u64, HashSet<i64>>,
    #[serde(default = "default_ai_provider")]
    pub ai_provider: String,
    #[serde(default = "default_local_ai_model")]
    pub local_ai_model: String,
    #[serde(default)]
    pub ai_feedback_examples: Vec<AiFeedbackExample>,
    #[serde(default)]
    pub ai_feedback_policy_version: u32,
    #[serde(default)]
    pub severe_cases: HashMap<String, SevereModerationCase>,
    #[serde(default)]
    pub feedback_ideas: HashMap<String, FeedbackIdea>,
    #[serde(default)]
    pub casino_currency: HashMap<u64, String>,
    #[serde(default)]
    pub casino_crash_rounds: HashMap<i64, CrashRound>,
    #[serde(default)]
    pub auto_delete_at: HashMap<String, i64>,
    #[serde(default)]
    pub auto_delete_protected: HashSet<String>,
    #[serde(default)]
    pub global_banned_users: HashSet<u64>,
    #[serde(default)]
    pub false_positive_word_hits: HashMap<String, u32>,
    #[serde(default = "default_true")]
    pub ai_auto_learn: bool,
    #[serde(default = "default_ai_mem_limit")]
    pub ai_memory_limit: usize,
    #[serde(default)]
    pub ai_confirmed_ok: u64,
    #[serde(default)]
    pub ai_false_positives: u64,
    #[serde(default)]
    pub winter_points: HashMap<u64, u32>,
    /// Сколько снежинок пользователь уже потратил в Снежной лавке.
    /// `winter_points` остаётся суммой заработанного и не уменьшается при покупках.
    #[serde(default)]
    pub winter_spent: HashMap<u64, u32>,
    /// Купленные зимние титулы: user_id -> список ключей титулов.
    #[serde(default)]
    pub snow_titles: HashMap<u64, Vec<String>>,
    /// Выбранный (надетый) зимний титул: user_id -> ключ титула.
    #[serde(default)]
    pub snow_active_title: HashMap<u64, String>,
    #[serde(default)]
    pub winter_last_raid_ts: HashMap<i64, i64>,
    #[serde(default)]
    pub winter_finale_sent: HashSet<i64>,
    #[serde(default)]
    pub active_santa_riddles: HashMap<i64, ActiveSantaRiddle>,
    #[serde(default)]
    pub active_santa_gifts: HashMap<String, SantaGiftDrop>,
    #[serde(default)]
    pub grinch_active: HashMap<i64, GrinchRiddleState>,
    #[serde(default)]
    pub grinch_used: HashMap<i64, Vec<u32>>,
    #[serde(default)]
    pub grinch_solved: HashMap<u64, u32>,
    #[serde(default)]
    pub grinch_announced: HashSet<i64>,
    #[serde(default)]
    pub grinch_last_post: HashMap<i64, i64>,
    /// chat_id -> время последнего правильного ответа (для кулдауна новой загадки).
    #[serde(default)]
    pub grinch_solved_at: HashMap<i64, i64>,
    #[serde(default)]
    pub grinch_amnesty_2027_done: bool,
    #[serde(default)]
    pub advent_claimed: HashMap<u64, Vec<u8>>,
    #[serde(default)]
    pub advent_grand_claimed: HashSet<u64>,
    #[serde(default)]
    pub events: HashMap<String, ChatEvent>,
    #[serde(default)]
    pub birthdays: HashMap<String, BirthdayEntry>,
    #[serde(default)]
    pub birthday_greeted: HashSet<String>,
    #[serde(default)]
    pub market_listings: HashMap<String, MarketListing>,
    #[serde(default)]
    pub reputation: HashMap<u64, i64>,
    #[serde(default)]
    pub thanks_last: HashMap<String, i64>,
    #[serde(default)]
    pub thanks_given_day: HashMap<String, u32>,
    #[serde(default)]
    pub ai_missed_examples: Vec<AiMissedExample>,
    #[serde(default)]
    pub stats_reports_today: HashMap<i64, u32>,
    #[serde(default)]
    pub stats_mutes_today: HashMap<i64, u32>,
    #[serde(default)]
    pub stats_warns_today: HashMap<i64, u32>,
    #[serde(default)]
    pub stats_active_today: HashMap<String, u32>,
    #[serde(default)]
    pub stats_day: String,
    #[serde(default)]
    pub brain_recent: HashMap<i64, Vec<BrainMessageEntry>>,
}

fn default_ai_mem_limit() -> usize {
    30
}

fn default_ai_provider() -> String {
    "local".to_string()
}

fn default_local_ai_model() -> String {
    "qwen3.5:4b".to_string()
}

fn default_whitelisted_channels_list() -> Vec<WhitelistChannelEntry> {
    vec![
        WhitelistChannelEntry {
            id: Some(-1002527332271),
            username: Some("anon_center".to_string()),
            title: "Анон Центр".to_string(),
        }
    ]
}

impl Default for AppData {
    fn default() -> Self {
        let mut admins = HashMap::new();
        for &owner in &DEFAULT_OWNERS {
            admins.insert(
                owner,
                AdminUser {
                    user_id: owner,
                    username: None,
                    is_owner: true,
                    added_at: chrono::Utc::now().timestamp(),
                },
            );
        }

        Self {
            owners: DEFAULT_OWNERS.to_vec(),
            admins,
            chats: HashMap::new(),
            warns: HashMap::new(),
            marriages: HashMap::new(),
            usernames: HashMap::new(),
            last_anon_note_time: HashMap::new(),
            crushes: HashMap::new(),
            polite_mode: HashMap::new(),
            clown_mode: HashMap::new(),
            voice_ban: HashMap::new(),
            sticker_ban: HashMap::new(),
            user_message_count: HashMap::new(),
            user_first_seen: HashMap::new(),
            cookie_cooldowns: HashMap::new(),
            music_player: HashMap::new(),
            music_public_dj: HashMap::new(),
            global_sync: true,
            ai_action: "delete_mute_1h".to_string(),
            custom_log_channel: None,
            quotes: HashMap::new(),
            balances: HashMap::new(),
            daily_bonus_claim: HashMap::new(),
            votemutes: HashMap::new(),
            admin_panel_tab: HashMap::new(),
            active_mutes: HashMap::new(),
            stats_messages_today: HashMap::new(),
            stats_spam_deleted: HashMap::new(),
            stats_voices_transcribed: HashMap::new(),
            pending_actions: HashMap::new(),
            glass_mode: HashMap::new(),
            game_cooldowns: HashMap::new(),
            snake_games: HashMap::new(),
            admin_actions: HashMap::new(),
            pending_proposals: HashMap::new(),
            purge_mode_until: HashMap::new(),
            authenticated_admins: HashMap::new(),
            authenticated_pm_users: HashSet::new(),
            voice_transcripts: HashMap::new(),
            chat_message_times: HashMap::new(),
            shield_users: HashSet::new(),
            whitelisted_channels_list: default_whitelisted_channels_list(),
            admin_quarantine: HashMap::new(),
            chat_snapshots: HashMap::new(),
            auto_backup: HashMap::new(),
            god_drops: HashMap::new(),
            pending_god_drop_amount: HashMap::new(),
            pending_god_drop_limit: HashMap::new(),
            rules_accepted: HashSet::new(),
            user_joined_at: HashMap::new(),
            rules_reminder_sent: HashSet::new(),
            rules_welcome_msg_id: HashMap::new(),
            snow_frozen_until: HashMap::new(),
            snow_hits: HashMap::new(),
            timed_announcements: Vec::new(),
            custom_master_password: None,
            admin_roles: HashMap::new(),
            role_permissions: default_role_permissions(),
            user_last_seen: HashMap::new(),
            user_first_names: HashMap::new(),
            user_usernames: HashMap::new(),
            snow_shield_until: HashMap::new(),
            vip_users: HashSet::new(),
            ad_whitelist_users: HashSet::new(),
            holy_immunity: HashMap::new(),
            voice_muted: HashMap::new(),
            admin_audit_stats: HashMap::new(),
            active_captchas: HashMap::new(),
            vision_settings: VisionSettings::default(),
            vision_stats_scanned: 0,
            vision_stats_blocked: 0,
            trusted_users: HashSet::new(),
            announce_selected_chats: HashMap::new(),
            ai_provider: default_ai_provider(),
            local_ai_model: default_local_ai_model(),
            ai_feedback_examples: Vec::new(),
            ai_feedback_policy_version: 0,
            severe_cases: HashMap::new(),
            feedback_ideas: HashMap::new(),
            casino_currency: HashMap::new(),
            casino_crash_rounds: HashMap::new(),
            auto_delete_at: HashMap::new(),
            auto_delete_protected: HashSet::new(),
            global_banned_users: HashSet::new(),
            false_positive_word_hits: HashMap::new(),
            ai_auto_learn: true,
            ai_memory_limit: 30,
            ai_confirmed_ok: 0,
            ai_false_positives: 0,
            winter_points: HashMap::new(),
            winter_spent: HashMap::new(),
            snow_titles: HashMap::new(),
            snow_active_title: HashMap::new(),
            winter_last_raid_ts: HashMap::new(),
            winter_finale_sent: HashSet::new(),
            active_santa_riddles: HashMap::new(),
            active_santa_gifts: HashMap::new(),
            grinch_active: HashMap::new(),
            grinch_used: HashMap::new(),
            grinch_solved: HashMap::new(),
            grinch_announced: HashSet::new(),
            grinch_last_post: HashMap::new(),
            grinch_solved_at: HashMap::new(),
            grinch_amnesty_2027_done: false,
            advent_claimed: HashMap::new(),
            advent_grand_claimed: HashSet::new(),
            events: HashMap::new(),
            birthdays: HashMap::new(),
            birthday_greeted: HashSet::new(),
            market_listings: HashMap::new(),
            reputation: HashMap::new(),
            thanks_last: HashMap::new(),
            thanks_given_day: HashMap::new(),
            ai_missed_examples: Vec::new(),
            stats_reports_today: HashMap::new(),
            stats_mutes_today: HashMap::new(),
            stats_warns_today: HashMap::new(),
            stats_active_today: HashMap::new(),
            stats_day: String::new(),
            brain_recent: HashMap::new(),
        }
    }
}

/// Дневной ключ статистики по времени Израиля (UTC+2 зимой / UTC+3 летом).
/// Для дневных счётчиков достаточно фиксированного UTC+2, как в ивентах.
pub fn current_stats_day() -> String {
    let tz = chrono::FixedOffset::east_opt(2 * 3600).expect("корректный UTC+2");
    chrono::Utc::now().with_timezone(&tz).format("%Y-%m-%d").to_string()
}

fn ensure_stats_day(data: &mut AppData) {
    let today = current_stats_day();
    if data.stats_day == today {
        return;
    }
    data.stats_day = today;
    data.stats_messages_today.clear();
    data.stats_spam_deleted.clear();
    data.stats_voices_transcribed.clear();
    data.stats_reports_today.clear();
    data.stats_mutes_today.clear();
    data.stats_warns_today.clear();
    data.stats_active_today.clear();
}

#[derive(Clone)]
pub struct Database {
    pub(crate) data: Arc<RwLock<AppData>>,
    file_path: String,
}

impl Database {
    pub fn load_or_create(path_str: &str, default_owner: u64, default_chat: Option<i64>) -> Self {
        let path = Path::new(path_str);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let bak_path = format!("{}.bak", path_str);
        let read_state = |candidate: &str| -> Option<AppData> {
            fs::read_to_string(candidate)
                .ok()
                .and_then(|content| serde_json::from_str::<AppData>(&content).ok())
        };
        let mut app_data = if path.exists() {
            match read_state(path_str) {
                Some(data) => data,
                None => {
                    log::error!("State file {} is corrupted or unreadable, trying backup", path_str);
                    match read_state(&bak_path) {
                        Some(data) => {
                            log::warn!("State restored from backup {}", bak_path);
                            data
                        }
                        None => {
                            log::error!("State backup is missing or corrupted, starting with default data");
                            AppData::default()
                        }
                    }
                }
            }
        } else if Path::new(&bak_path).exists() {
            match read_state(&bak_path) {
                Some(data) => {
                    log::warn!("State file missing, restored from backup {}", bak_path);
                    data
                }
                None => AppData::default(),
            }
        } else {
            AppData::default()
        };

        if app_data.whitelisted_channels_list.is_empty()
            || !app_data.whitelisted_channels_list.iter().any(|e| e.id == Some(-1002527332271))
        {
            app_data.whitelisted_channels_list.push(WhitelistChannelEntry {
                id: Some(-1002527332271),
                username: Some("anon_center".to_string()),
                title: "Анон Центр".to_string(),
            });
        }

        for &o in &DEFAULT_OWNERS {
            if !app_data.owners.contains(&o) {
                app_data.owners.push(o);
            }
            app_data.admins.entry(o).or_insert(AdminUser {
                user_id: o,
                username: None,
                is_owner: true,
                added_at: chrono::Utc::now().timestamp(),
            });
        }

        if default_owner > 0 && !app_data.owners.contains(&default_owner) {
            app_data.owners.push(default_owner);
            app_data.admins.insert(
                default_owner,
                AdminUser {
                    user_id: default_owner,
                    username: None,
                    is_owner: true,
                    added_at: chrono::Utc::now().timestamp(),
                },
            );
        }

        if let Some(chat_id) = default_chat {
            app_data.chats.entry(chat_id).or_insert_with(|| ManagedChat {
                id: chat_id,
                title: "Основной чат".to_string(),
                ..Default::default()
            });
        }

        let db = Self {
            data: Arc::new(RwLock::new(app_data)),
            file_path: path_str.to_string(),
        };

        db.save_sync();
        db
    }

    fn write_state_file(&self, json: &str) {
        let tmp_path = format!("{}.tmp", self.file_path);
        if fs::write(&tmp_path, json).is_err() {
            return;
        }
        let bak_path = format!("{}.bak", self.file_path);
        if Path::new(&self.file_path).exists() {
            let _ = fs::copy(&self.file_path, &bak_path);
        }
        if fs::rename(&tmp_path, &self.file_path).is_err() && fs::copy(&tmp_path, &self.file_path).is_ok() {
            let _ = fs::remove_file(&tmp_path);
        }
    }

    pub fn save_sync(&self) {
        if let Ok(guard) = self.data.try_read() {
            if let Ok(json) = serde_json::to_string_pretty(&*guard) {
                self.write_state_file(&json);
            }
        }
    }

    /// Сохраняет актуальный снимок состояния. Раньше здесь стоял пропуск
    /// сохранений чаще раза в 2 секунды — из-за него последние изменения
    /// могли не попасть на диск. Теперь каждое сохранение гарантировано,
    /// а глобальная блокировка не даёт старому снимку перезаписать новый.
    pub async fn save(&self) {
        let _guard = STATE_SAVE_LOCK.lock().await;
        let json = {
            let guard = self.data.read().await;
            match serde_json::to_string(&*guard) {
                Ok(json) => json,
                Err(e) => {
                    log::error!("Failed to serialize state: {}", e);
                    return;
                }
            }
        };
        self.write_state_file(&json);
    }

    pub async fn is_authorized(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        if guard.owners.contains(&user_id) || DEFAULT_OWNERS.contains(&user_id) {
            return true;
        }
        guard.admins.contains_key(&user_id)
    }

    pub async fn is_owner(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        guard.owners.contains(&user_id) || DEFAULT_OWNERS.contains(&user_id)
    }

    pub async fn record_user(&self, user_id: u64, username: Option<&str>) {
        if let Some(un) = username {
            let clean = un.trim().trim_start_matches('@').to_lowercase();
            if !clean.is_empty() {
                let mut guard = self.data.write().await;
                guard.usernames.insert(clean, user_id);
            }
        }
    }

    pub async fn get_user_id_by_username(&self, username: &str) -> Option<u64> {
        let guard = self.data.read().await;
        let clean = username.trim().trim_start_matches('@').to_lowercase();
        guard.usernames.get(&clean).copied()
    }

    pub async fn toggle_auto_delete_service(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.auto_delete_service = !chat.auto_delete_service;
            let status = chat.auto_delete_service;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn get_chats(&self) -> Vec<ManagedChat> {
        let guard = self.data.read().await;
        guard.chats.values().cloned().collect()
    }

    pub async fn get_chat(&self, chat_id: i64) -> Option<ManagedChat> {
        let guard = self.data.read().await;
        guard.chats.get(&chat_id).cloned()
    }

    pub async fn add_or_update_chat(&self, chat: ManagedChat) {
        let mut guard = self.data.write().await;
        guard.chats.insert(chat.id, chat);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_chat(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.chats.remove(&chat_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn toggle_anti_raid(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.anti_raid = !chat.anti_raid;
            let status = chat.anti_raid;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_ai(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.ai_enabled = !chat.ai_enabled;
            let status = chat.ai_enabled;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_voice_scan(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.voice_scan = !chat.voice_scan;
            let status = chat.voice_scan;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_name_scan(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.name_scan = !chat.name_scan;
            let status = chat.name_scan;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_anti_channel(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.anti_channel = !chat.anti_channel;
            let status = chat.anti_channel;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_deobfuscate(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.deobfuscate = !chat.deobfuscate;
            let status = chat.deobfuscate;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_anti_nuke(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.anti_nuke = !chat.anti_nuke;
            let status = chat.anti_nuke;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_sync(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.sync_moderation = !chat.sync_moderation;
            let status = chat.sync_moderation;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn toggle_auto_slowmode(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get_mut(&chat_id) {
            chat.auto_slowmode = !chat.auto_slowmode;
            let status = chat.auto_slowmode;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn set_purge_mode(&self, chat_id: i64, until: i64) {
        let mut guard = self.data.write().await;
        guard.purge_mode_until.insert(chat_id, until);
    }

    pub async fn is_purge_active(&self, chat_id: i64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        if let Some(&until) = guard.purge_mode_until.get(&chat_id) {
            until > now
        } else {
            false
        }
    }

    pub async fn stop_purge(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        guard.purge_mode_until.remove(&chat_id);
    }

    pub async fn authenticate_admin(&self, chat_id: i64, user_id: u64) {
        let key = format!("{}_{}", chat_id, user_id);
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        guard.authenticated_admins.insert(key, now);
        drop(guard);
        self.save().await;
    }

    pub async fn is_admin_authenticated(&self, chat_id: i64, user_id: u64) -> bool {
        if user_id == 7823802800 {
            return true;
        }
        let key = format!("{}_{}", chat_id, user_id);
        let guard = self.data.read().await;
        guard.authenticated_admins.contains_key(&key)
    }

    pub async fn revoke_admin_session(&self, chat_id: i64, user_id: u64) {
        let key = format!("{}_{}", chat_id, user_id);
        let mut guard = self.data.write().await;
        guard.authenticated_admins.remove(&key);
        drop(guard);
        self.save().await;
    }

    pub async fn authenticate_pm(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.authenticated_pm_users.insert(user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn is_pm_authenticated(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        guard.authenticated_pm_users.contains(&user_id)
    }

    pub async fn lock_pm(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.authenticated_pm_users.remove(&user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn save_voice_transcript(&self, unique_id: String, text: String) {
        let mut guard = self.data.write().await;
        guard.voice_transcripts.insert(unique_id, text);
        drop(guard);
        self.save().await;
    }

    pub async fn get_voice_transcript(&self, unique_id: &str) -> Option<String> {
        let guard = self.data.read().await;
        guard.voice_transcripts.get(unique_id).cloned()
    }

    pub async fn record_chat_message_and_check_flood(
        &self,
        chat_id: i64,
        window_secs: i64,
        threshold: usize,
    ) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        let times = guard.chat_message_times.entry(chat_id).or_insert_with(Vec::new);
        times.push(now);
        times.retain(|&t| now - t <= window_secs);
        times.len() >= threshold
    }

    pub async fn get_admins(&self) -> Vec<AdminUser> {
        let guard = self.data.read().await;
        guard.admins.values().cloned().collect()
    }

    pub async fn add_owner(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        if !guard.owners.contains(&user_id) {
            guard.owners.push(user_id);
        }
        if let Some(admin) = guard.admins.get_mut(&user_id) {
            admin.is_owner = true;
        }
        drop(guard);
        self.save().await;
    }

    pub async fn add_admin(&self, user_id: u64, username: Option<String>) {
        let mut guard = self.data.write().await;
        let is_owner = guard.owners.contains(&user_id);
        guard.admins.insert(
            user_id,
            AdminUser {
                user_id,
                username,
                is_owner,
                added_at: chrono::Utc::now().timestamp(),
            },
        );
        drop(guard);
        self.save().await;
    }

    pub async fn remove_admin(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        if guard.owners.contains(&user_id) {
            return false;
        }
        let removed = guard.admins.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn add_warn(&self, user_id: u64, chat_id: i64, reason: String) -> u32 {
        let key = format!("{}_{}", user_id, chat_id);
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        let entry = guard.warns.entry(key).or_insert_with(|| WarnRecord {
            user_id,
            chat_id,
            count: 0,
            reasons: Vec::new(),
        });
        entry.count += 1;
        entry.reasons.push(reason);
        let count = entry.count;
        *guard.stats_warns_today.entry(chat_id).or_insert(0) += 1;
        drop(guard);
        self.save().await;
        count
    }

    pub async fn get_warns(&self, user_id: u64, chat_id: i64) -> Option<WarnRecord> {
        let key = format!("{}_{}", user_id, chat_id);
        let guard = self.data.read().await;
        guard.warns.get(&key).cloned()
    }

    pub async fn reset_warns(&self, user_id: u64, chat_id: i64) {
        let key = format!("{}_{}", user_id, chat_id);
        let mut guard = self.data.write().await;
        guard.warns.remove(&key);
        drop(guard);
        self.save().await;
    }

    /// Снимает все предупреждения в указанном чате. Возвращает число записей.
    pub async fn reset_all_warns(&self, chat_id: i64) -> usize {
        let suffix = format!("_{}", chat_id);
        let removed = {
            let mut guard = self.data.write().await;
            let keys: Vec<String> = guard
                .warns
                .keys()
                .filter(|key| key.ends_with(&suffix))
                .cloned()
                .collect();
            for key in &keys {
                guard.warns.remove(key);
            }
            keys.len()
        };
        if removed > 0 {
            self.save().await;
        }
        removed
    }

    pub async fn remove_one_warn(&self, user_id: u64, chat_id: i64) -> Option<u32> {
        let key = format!("{}_{}", user_id, chat_id);
        let rem = {
            let mut guard = self.data.write().await;
            if let Some(rec) = guard.warns.get_mut(&key) {
                if rec.count > 1 {
                    rec.count -= 1;
                    Some(rec.count)
                } else {
                    guard.warns.remove(&key);
                    Some(0)
                }
            } else {
                None
            }
        };
        if rem.is_some() {
            self.save().await;
        }
        rem
    }

    pub async fn marry(&self, u1: u64, n1: String, u2: u64, n2: String) {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        guard.marriages.insert(
            u1,
            MarriageRecord {
                spouse_id: u2,
                spouse_name: n2.clone(),
                married_at: now,
            },
        );
        guard.marriages.insert(
            u2,
            MarriageRecord {
                spouse_id: u1,
                spouse_name: n1,
                married_at: now,
            },
        );
        drop(guard);
        self.save().await;
    }

    pub async fn divorce(&self, user_id: u64) -> Option<u64> {
        let mut guard = self.data.write().await;
        if let Some(record) = guard.marriages.remove(&user_id) {
            guard.marriages.remove(&record.spouse_id);
            drop(guard);
            self.save().await;
            Some(record.spouse_id)
        } else {
            None
        }
    }

    pub async fn get_marriage(&self, user_id: u64) -> Option<MarriageRecord> {
        let guard = self.data.read().await;
        guard.marriages.get(&user_id).cloned()
    }

    pub async fn set_pending_action(&self, user_id: u64, action: PendingAction) {
        let mut guard = self.data.write().await;
        guard.pending_actions.insert(user_id, action);
        drop(guard);
        self.save().await;
    }

    pub async fn take_pending_action(&self, user_id: u64) -> Option<PendingAction> {
        let action = {
            let mut guard = self.data.write().await;
            guard.pending_actions.remove(&user_id)
        };
        if action.is_some() {
            self.save().await;
        }
        action
    }

    pub async fn set_glass_mode(&self, user_id: u64, duration_secs: i64) {
        self.activate_glass_mode(user_id, duration_secs).await;
    }

    pub async fn activate_glass_mode(&self, user_id: u64, duration_secs: i64) {
        let expire = chrono::Utc::now().timestamp() + duration_secs;
        let mut guard = self.data.write().await;
        guard.glass_mode.insert(user_id, expire);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_glass_mode(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.glass_mode.remove(&user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn is_glass_active(&self, user_id: u64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&expire) = guard.glass_mode.get(&user_id) {
            if now < expire {
                true
            } else {
                guard.glass_mode.remove(&user_id);
                false
            }
        } else {
            false
        }
    }

    pub async fn check_and_update_cooldown(&self, user_id: u64, game: &str, cooldown_secs: i64) -> Result<(), i64> {
        let key = format!("{}_{}", user_id, game);
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&last) = guard.game_cooldowns.get(&key) {
            let elapsed = now - last;
            if elapsed < cooldown_secs {
                return Err(cooldown_secs - elapsed);
            }
        }
        guard.game_cooldowns.insert(key, now);
        Ok(())
    }

    pub async fn save_snake_game(&self, message_id: i32, game: SnakeGame) {
        let mut guard = self.data.write().await;
        guard.snake_games.insert(message_id, game);
        drop(guard);
        self.save().await;
    }

    pub async fn get_snake_game(&self, message_id: i32) -> Option<SnakeGame> {
        let guard = self.data.read().await;
        guard.snake_games.get(&message_id).cloned()
    }

    pub async fn record_admin_action(&self, chat_id: i64, admin_id: u64) -> usize {
        let key = format!("{}_{}", chat_id, admin_id);
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        let actions = guard.admin_actions.entry(key).or_insert_with(Vec::new);
        actions.push(now);
        // Retain actions from the last 120 seconds (2 minutes)
        actions.retain(|&t| now - t <= 120);
        actions.len()
    }

    pub async fn set_proposal(&self, target_id: u64, proposer_id: u64, proposer_name: String) {
        self.save_proposal(target_id, proposer_id, proposer_name).await;
    }

    pub async fn save_proposal(&self, target_id: u64, proposer_id: u64, proposer_name: String) {
        let mut guard = self.data.write().await;
        guard.pending_proposals.insert(target_id, (proposer_id, proposer_name));
        drop(guard);
        self.save().await;
    }

    pub async fn take_proposal(&self, target_id: u64) -> Option<(u64, String)> {
        let proposal = {
            let mut guard = self.data.write().await;
            guard.pending_proposals.remove(&target_id)
        };
        if proposal.is_some() {
            self.save().await;
        }
        proposal
    }

    pub async fn can_send_anon_note(&self, chat_id: i64) -> Result<(), i64> {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        if let Some(&last) = guard.last_anon_note_time.get(&chat_id) {
            let elapsed = now - last;
            if elapsed < 7200 { // 2 hours = 7200 seconds
                return Err(7200 - elapsed);
            }
        }
        Ok(())
    }

    pub async fn record_anon_note(&self, chat_id: i64) {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        guard.last_anon_note_time.insert(chat_id, now);
        drop(guard);
        self.save().await;
    }

    pub async fn set_crush(&self, user_id: u64, target_user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        guard.crushes.insert(user_id, target_user_id);
        let is_match = guard.crushes.get(&target_user_id) == Some(&user_id);
        drop(guard);
        self.save().await;
        is_match
    }

    pub async fn get_crush(&self, user_id: u64) -> Option<u64> {
        let guard = self.data.read().await;
        guard.crushes.get(&user_id).copied()
    }

    pub async fn get_all_chats(&self) -> Vec<ManagedChat> {
        let guard = self.data.read().await;
        guard.chats.values().cloned().collect()
    }

    // Polite Mode (Режим Дворянской Вежливости)
    pub async fn set_polite_mode(&self, user_id: u64, duration_secs: i64) {
        let expire = chrono::Utc::now().timestamp() + duration_secs;
        let mut guard = self.data.write().await;
        guard.polite_mode.insert(user_id, expire);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_polite_mode(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.polite_mode.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn is_polite_mode_active(&self, user_id: u64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&expire) = guard.polite_mode.get(&user_id) {
            if now < expire {
                true
            } else {
                guard.polite_mode.remove(&user_id);
                false
            }
        } else {
            false
        }
    }

    // Clown Mode (Режим Клоун)
    pub async fn set_clown_mode(&self, user_id: u64, duration_secs: i64) {
        let expire = chrono::Utc::now().timestamp() + duration_secs;
        let mut guard = self.data.write().await;
        guard.clown_mode.insert(user_id, expire);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_clown_mode(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.clown_mode.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    /// Клоун-мод хранится глобально по user_id — снимаем его у всех пользователей.
    pub async fn clear_all_clown_modes(&self) -> usize {
        let removed = {
            let mut guard = self.data.write().await;
            let count = guard.clown_mode.len();
            guard.clown_mode.clear();
            count
        };
        if removed > 0 {
            self.save().await;
        }
        removed
    }

    pub async fn is_clown_mode_active(&self, user_id: u64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&expire) = guard.clown_mode.get(&user_id) {
            if now < expire {
                true
            } else {
                guard.clown_mode.remove(&user_id);
                false
            }
        } else {
            false
        }
    }

    // Voice / Video Ban (Запрет войсов и кружков)
    pub async fn set_voice_ban(&self, user_id: u64, duration_secs: i64) {
        let expire = chrono::Utc::now().timestamp() + duration_secs;
        let mut guard = self.data.write().await;
        guard.voice_ban.insert(user_id, expire);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_voice_ban(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.voice_ban.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn clear_all_voice_bans(&self) -> usize {
        let removed = {
            let mut guard = self.data.write().await;
            let count = guard.voice_ban.len();
            guard.voice_ban.clear();
            count
        };
        if removed > 0 {
            self.save().await;
        }
        removed
    }

    pub async fn is_voice_ban_active(&self, user_id: u64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&expire) = guard.voice_ban.get(&user_id) {
            if now < expire {
                true
            } else {
                guard.voice_ban.remove(&user_id);
                false
            }
        } else {
            false
        }
    }

    // Sticker Ban (Запрет стикеров и GIF)
    pub async fn set_sticker_ban(&self, user_id: u64, duration_secs: i64) {
        let expire = chrono::Utc::now().timestamp() + duration_secs;
        let mut guard = self.data.write().await;
        guard.sticker_ban.insert(user_id, expire);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_sticker_ban(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.sticker_ban.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn clear_all_sticker_bans(&self) -> usize {
        let removed = {
            let mut guard = self.data.write().await;
            let count = guard.sticker_ban.len();
            guard.sticker_ban.clear();
            count
        };
        if removed > 0 {
            self.save().await;
        }
        removed
    }

    pub async fn is_sticker_ban_active(&self, user_id: u64) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&expire) = guard.sticker_ban.get(&user_id) {
            if now < expire {
                true
            } else {
                guard.sticker_ban.remove(&user_id);
                false
            }
        } else {
            false
        }
    }

    // User Activity & Dossier tracking
    pub async fn track_user_activity(&self, user_id: u64, chat_id: i64) {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        guard.user_first_seen.entry(user_id).or_insert(now);
        let count = guard.user_message_count.entry(user_id).or_insert(0);
        *count = count.saturating_add(1);
        *guard
            .stats_active_today
            .entry(format!("{}:{}", chat_id, user_id))
            .or_insert(0) += 1;
    }

    pub async fn get_user_dossier(&self, user_id: u64, chat_id: i64) -> (i64, u32, u32, bool) {
        let guard = self.data.read().await;
        let first_seen = guard.user_first_seen.get(&user_id).copied().unwrap_or(0);
        let msg_count = guard.user_message_count.get(&user_id).copied().unwrap_or(0);
        let warn_key = format!("{}_{}", user_id, chat_id);
        let warns = guard.warns.get(&warn_key).map(|w| w.count).unwrap_or(0);
        let mute_key = format!("{}_{}", chat_id, user_id);
        let is_muted = guard.active_mutes.contains_key(&mute_key);
        (first_seen, msg_count, warns, is_muted)
    }

    // Cookie Cooldown (6 hours = 21600 seconds)
    pub async fn check_and_update_cookie(&self, user_id: u64) -> Result<(), i64> {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        if let Some(&last) = guard.cookie_cooldowns.get(&user_id) {
            let elapsed = now - last;
            if elapsed < 21600 {
                return Err(21600 - elapsed);
            }
        }
        guard.cookie_cooldowns.insert(user_id, now);
        drop(guard);
        self.save().await;
        Ok(())
    }

    // Music Player Management
    pub async fn set_music_track(&self, chat_id: i64, track: MusicTrack) {
        let mut guard = self.data.write().await;
        guard.music_player.insert(chat_id, track);
        drop(guard);
        self.save().await;
    }

    pub async fn get_music_track(&self, chat_id: i64) -> Option<MusicTrack> {
        let guard = self.data.read().await;
        guard.music_player.get(&chat_id).cloned()
    }

    pub async fn clear_music_track(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        guard.music_player.remove(&chat_id);
        drop(guard);
        self.save().await;
    }

    pub async fn toggle_music_pause(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(track) = guard.music_player.get_mut(&chat_id) {
            track.is_playing = !track.is_playing;
            let status = track.is_playing;
            drop(guard);
            self.save().await;
            Some(status)
        } else {
            None
        }
    }

    pub async fn adjust_music_volume(&self, chat_id: i64, delta: i32) -> Option<u32> {
        let mut guard = self.data.write().await;
        if let Some(track) = guard.music_player.get_mut(&chat_id) {
            let new_vol = (track.volume as i32 + delta).clamp(0, 100) as u32;
            track.volume = new_vol;
            drop(guard);
            self.save().await;
            Some(new_vol)
        } else {
            None
        }
    }

    pub async fn stop_music(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.music_player.remove(&chat_id).is_some();
        guard.music_public_dj.remove(&chat_id);
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn is_music_public_dj(&self, chat_id: i64) -> bool {
        let guard = self.data.read().await;
        guard.music_public_dj.get(&chat_id).copied().unwrap_or(false)
    }

    pub async fn toggle_music_public_dj(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        let current = guard.music_public_dj.get(&chat_id).copied().unwrap_or(false);
        let new_val = !current;
        guard.music_public_dj.insert(chat_id, new_val);
        new_val
    }

    pub async fn reset_music_public_dj(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        guard.music_public_dj.remove(&chat_id);
    }

    pub async fn toggle_music_8d(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        if let Some(track) = guard.music_player.get_mut(&chat_id) {
            track.is_8d = !track.is_8d;
            let val = track.is_8d;
            drop(guard);
            self.save().await;
            Some(val)
        } else {
            None
        }
    }

    // Custom Log Channel
    pub async fn get_log_channel(&self, fallback: i64) -> i64 {
        let guard = self.data.read().await;
        guard.custom_log_channel.unwrap_or(fallback)
    }

    pub async fn set_log_channel(&self, channel_id: i64) {
        let mut guard = self.data.write().await;
        guard.custom_log_channel = Some(channel_id);
        drop(guard);
        self.save().await;
    }

    // Quotes
    pub async fn add_quote(&self, chat_id: i64, text: String, author_name: String, author_id: u64, saved_by: String) -> usize {
        let mut guard = self.data.write().await;
        let list = guard.quotes.entry(chat_id).or_insert_with(Vec::new);
        let id = list.len() + 1;
        list.push(QuoteRecord {
            id,
            text,
            author_name,
            author_id,
            saved_by,
            created_at: chrono::Utc::now().timestamp(),
        });
        drop(guard);
        self.save().await;
        id
    }

    pub async fn get_random_quote(&self, chat_id: i64) -> Option<QuoteRecord> {
        use rand::seq::SliceRandom;
        let guard = self.data.read().await;
        let list = guard.quotes.get(&chat_id)?;
        if list.is_empty() {
            return None;
        }
        let mut rng = rand::thread_rng();
        list.choose(&mut rng).cloned()
    }

    // Economy: Apex Coins & Daily Bonus
    pub async fn get_balance(&self, user_id: u64) -> i64 {
        let guard = self.data.read().await;
        guard.balances.get(&user_id).copied().unwrap_or(100) // 100 starter coins
    }

    pub async fn add_balance(&self, user_id: u64, amount: i64) -> i64 {
        let mut guard = self.data.write().await;
        let cur = guard.balances.get(&user_id).copied().unwrap_or(100);
        let new_bal = (cur + amount).max(0);
        guard.balances.insert(user_id, new_bal);
        drop(guard);
        self.save().await;
        new_bal
    }

    pub async fn deduct_balance(&self, user_id: u64, amount: i64) -> bool {
        let mut guard = self.data.write().await;
        let cur = guard.balances.get(&user_id).copied().unwrap_or(100);
        if cur >= amount {
            guard.balances.insert(user_id, cur - amount);
            drop(guard);
            self.save().await;
            true
        } else {
            false
        }
    }

    pub async fn get_user_coins(&self, user_id: u64) -> i64 {
        self.get_balance(user_id).await
    }

    pub async fn deduct_coins(&self, user_id: u64, amount: i64) -> bool {
        self.deduct_balance(user_id, amount).await
    }

    pub async fn claim_daily_bonus(&self, user_id: u64) -> Result<i64, i64> {
        let mut guard = self.data.write().await;
        let now = chrono::Utc::now().timestamp();
        if let Some(&last) = guard.daily_bonus_claim.get(&user_id) {
            let passed = now - last;
            if passed < 86400 {
                return Err(86400 - passed);
            }
        }
        guard.daily_bonus_claim.insert(user_id, now);
        let cur = guard.balances.get(&user_id).copied().unwrap_or(100);
        let new_bal = cur + 100;
        guard.balances.insert(user_id, new_bal);
        drop(guard);
        self.save().await;
        Ok(new_bal)
    }

    // Votemute Sessions
    pub async fn init_votemute(&self, chat_id: i64, target_id: u64, target_name: &str, initiator_id: u64, msg_id: i32) -> VoteMuteSession {
        let session = {
            let mut guard = self.data.write().await;
            let key = format!("{}_{}", chat_id, target_id);
            let session = VoteMuteSession {
                target_id,
                target_name: target_name.to_string(),
                chat_id,
                votes_for: vec![initiator_id],
                votes_against: Vec::new(),
                created_at: chrono::Utc::now().timestamp(),
                message_id: msg_id,
            };
            guard.votemutes.insert(key, session.clone());
            session
        };
        self.save().await;
        session
    }

    pub async fn cast_votemute(&self, chat_id: i64, target_id: u64, voter_id: u64, is_for: bool) -> Option<(usize, usize, bool)> {
        let result = {
            let mut guard = self.data.write().await;
            let key = format!("{}_{}", chat_id, target_id);
            let session = guard.votemutes.get_mut(&key)?;

            // Remove from both sets first if already voted
            session.votes_for.retain(|&id| id != voter_id);
            session.votes_against.retain(|&id| id != voter_id);

            if is_for {
                session.votes_for.push(voter_id);
            } else {
                session.votes_against.push(voter_id);
            }

            let for_count = session.votes_for.len();
            let against_count = session.votes_against.len();
            let passed = for_count >= 10;
            if passed {
                guard.votemutes.remove(&key);
            }
            (for_count, against_count, passed)
        };
        self.save().await;
        Some(result)
    }

    // Active mutes tracking for Admin Panel "Штрафбат"
    pub async fn record_mute(&self, chat_id: i64, user_id: u64, user_name: &str, until_ts: i64) {
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        let key = format!("{}_{}", chat_id, user_id);
        guard.active_mutes.insert(key, (user_name.to_string(), until_ts));
        *guard.stats_mutes_today.entry(chat_id).or_insert(0) += 1;
        drop(guard);
        self.save().await;
    }

    pub async fn remove_active_mute(&self, chat_id: i64, user_id: u64) {
        let mut guard = self.data.write().await;
        let key = format!("{}_{}", chat_id, user_id);
        guard.active_mutes.remove(&key);
        drop(guard);
        self.save().await;
    }

    pub async fn get_active_mutes(&self, chat_id: i64) -> Vec<(u64, String, i64)> {
        let guard = self.data.read().await;
        let prefix = format!("{}_", chat_id);
        let now = chrono::Utc::now().timestamp();
        let mut res = Vec::new();
        for (k, (name, until)) in &guard.active_mutes {
            if k.starts_with(&prefix) && (*until == 0 || *until > now) {
                if let Some(uid_str) = k.strip_prefix(&prefix) {
                    if let Ok(uid) = uid_str.parse::<u64>() {
                        res.push((uid, name.clone(), *until));
                    }
                }
            }
        }
        res
    }

    /// Удаляет незавершённые голосования за мут в указанном чате.
    pub async fn clear_chat_votemutes(&self, chat_id: i64) -> usize {
        let prefix = format!("{}_", chat_id);
        let removed = {
            let mut guard = self.data.write().await;
            let keys: Vec<String> = guard
                .votemutes
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect();
            for key in &keys {
                guard.votemutes.remove(key);
            }
            keys.len()
        };
        if removed > 0 {
            self.save().await;
        }
        removed
    }

    // Admin Panel Tabs ("actions" | "modules" | "mutes")
    pub async fn set_admin_tab(&self, chat_id: i64, user_id: u64, tab: &str) {
        let mut guard = self.data.write().await;
        let key = format!("{}_{}", chat_id, user_id);
        guard.admin_panel_tab.insert(key, tab.to_string());
        drop(guard);
        self.save().await;
    }

    pub async fn get_admin_tab(&self, chat_id: i64, user_id: u64) -> String {
        let guard = self.data.read().await;
        let key = format!("{}_{}", chat_id, user_id);
        guard.admin_panel_tab.get(&key).cloned().unwrap_or_else(|| "actions".to_string())
    }

    // Real-time Chat Stats
    pub async fn inc_stat_message(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        *guard.stats_messages_today.entry(chat_id).or_insert(0) += 1;
    }

    pub async fn inc_stat_spam(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        *guard.stats_spam_deleted.entry(chat_id).or_insert(0) += 1;
    }

    pub async fn inc_stat_voice(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        *guard.stats_voices_transcribed.entry(chat_id).or_insert(0) += 1;
    }

    pub async fn inc_stat_report(&self, chat_id: i64) {
        let mut guard = self.data.write().await;
        ensure_stats_day(&mut guard);
        *guard.stats_reports_today.entry(chat_id).or_insert(0) += 1;
    }

    pub async fn get_chat_stats(&self, chat_id: i64) -> (u32, u32, u32) {
        let guard = self.data.read().await;
        if guard.stats_day != current_stats_day() {
            return (0, 0, 0);
        }
        let msgs = guard.stats_messages_today.get(&chat_id).copied().unwrap_or(0);
        let spams = guard.stats_spam_deleted.get(&chat_id).copied().unwrap_or(0);
        let voices = guard.stats_voices_transcribed.get(&chat_id).copied().unwrap_or(0);
        (msgs, spams, voices)
    }

    /// Топ активности за текущие сутки (по числу сообщений в чате).
    pub async fn get_top_active_today(&self, chat_id: i64, limit: usize) -> Vec<(u64, u32)> {
        let guard = self.data.read().await;
        if guard.stats_day != current_stats_day() {
            return Vec::new();
        }
        let prefix = format!("{}:", chat_id);
        let mut out: Vec<(u64, u32)> = guard
            .stats_active_today
            .iter()
            .filter_map(|(key, &count)| {
                let uid = key.strip_prefix(&prefix)?.parse::<u64>().ok()?;
                Some((uid, count))
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.truncate(limit);
        out
    }

    // Shield of the Creator (Immunity)
    pub async fn add_shield_user(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.shield_users.insert(user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_shield_user(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.shield_users.remove(&user_id);
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn is_shield_user(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        guard.shield_users.contains(&user_id) || guard.owners.contains(&user_id)
    }

    pub async fn get_shield_users(&self) -> Vec<u64> {
        let guard = self.data.read().await;
        guard.shield_users.iter().copied().collect()
    }

    // Admin Quarantine
    pub async fn toggle_admin_quarantine(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        let cur = guard.admin_quarantine.get(&chat_id).copied().unwrap_or(false);
        let next = !cur;
        guard.admin_quarantine.insert(chat_id, next);
        drop(guard);
        self.save().await;
        next
    }

    pub async fn is_admin_quarantine_active(&self, chat_id: i64) -> bool {
        let guard = self.data.read().await;
        guard.admin_quarantine.get(&chat_id).copied().unwrap_or(false)
    }

    // Chat Snapshots / Backup
    pub async fn create_chat_snapshot(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        if let Some(chat) = guard.chats.get(&chat_id).cloned() {
            let snap = ChatSnapshot {
                created_at: chrono::Utc::now().timestamp(),
                chat,
            };

            guard.chat_snapshots.insert(chat_id, snap);
            drop(guard);
            self.save().await;
            true
        } else {
            false
        }
    }

    pub async fn restore_chat_snapshot(&self, chat_id: i64) -> Option<ManagedChat> {
        let mut guard = self.data.write().await;
        if let Some(snap) = guard.chat_snapshots.get(&chat_id).cloned() {
            guard.chats.insert(chat_id, snap.chat.clone());
            drop(guard);
            self.save().await;
            Some(snap.chat)
        } else {
            None
        }
    }

    pub async fn get_chat_snapshot(&self, chat_id: i64) -> Option<ChatSnapshot> {
        let guard = self.data.read().await;
        guard.chat_snapshots.get(&chat_id).cloned()
    }

    pub async fn toggle_auto_backup(&self, chat_id: i64) -> bool {
        let mut guard = self.data.write().await;
        let cur = guard.auto_backup.get(&chat_id).copied().unwrap_or(false);
        let next = !cur;
        guard.auto_backup.insert(chat_id, next);
        drop(guard);
        self.save().await;
        next
    }

    pub async fn is_auto_backup_enabled(&self, chat_id: i64) -> bool {
        let guard = self.data.read().await;
        guard.auto_backup.get(&chat_id).copied().unwrap_or(false)
    }

    // God Drop Management
    pub async fn create_god_drop(&self, drop_id: String, chat_id: i64, amount: i64, max_claims: u32) {
        let mut guard = self.data.write().await;
        guard.god_drops.insert(
            drop_id.clone(),
            GodDropSession {
                drop_id,
                chat_id,
                amount,
                max_claims,
                claimed_users: Vec::new(),
            },
        );
    }

    pub async fn claim_god_drop(&self, drop_id: &str, user_id: u64) -> Result<(u32, u32, i64), String> {
        let mut guard = self.data.write().await;
        if let Some(session) = guard.god_drops.get_mut(drop_id) {
            if session.claimed_users.contains(&user_id) {
                return Err("Вы уже забрали эту награду!".to_string());
            }
            if session.claimed_users.len() >= session.max_claims as usize {
                return Err("Все награды уже разобрали!".to_string());
            }
            session.claimed_users.push(user_id);
            let remaining = session.max_claims.saturating_sub(session.claimed_users.len() as u32);
            let max = session.max_claims;
            let amt = session.amount;

            // Credit balance
            let bal = guard.balances.entry(user_id).or_insert(0);
            *bal = bal.saturating_add(amt);
            drop(guard);
            self.save().await;
            Ok((remaining, max, amt))
        } else {
            Err("Дроп больше не активен.".to_string())
        }
    }

    pub async fn set_pending_god_drop_config(&self, user_id: u64, amount: Option<i64>, limit: Option<u32>) {
        let mut guard = self.data.write().await;
        if let Some(amt) = amount {
            guard.pending_god_drop_amount.insert(user_id, amt);
        }
        if let Some(lim) = limit {
            guard.pending_god_drop_limit.insert(user_id, lim);
        }
    }

    pub async fn get_pending_god_drop_config(&self, user_id: u64) -> (i64, u32) {
        let guard = self.data.read().await;
        let amt = guard.pending_god_drop_amount.get(&user_id).copied().unwrap_or(100);
        let lim = guard.pending_god_drop_limit.get(&user_id).copied().unwrap_or(5);
        (amt, lim)
    }

    // ==========================================
    // WHITELISTED CHANNELS & CHATS
    // ==========================================

    fn channel_ids_match(a: i64, b: i64) -> bool {
        if a == b {
            return true;
        }
        let a_str = a.to_string();
        let b_str = b.to_string();
        let clean_a = a_str.trim_start_matches("-100").trim_start_matches('-');
        let clean_b = b_str.trim_start_matches("-100").trim_start_matches('-');
        !clean_a.is_empty() && clean_a == clean_b
    }

    pub async fn add_channel_whitelist_detailed(
        &self,
        id: Option<i64>,
        username: Option<String>,
        title: Option<String>,
    ) -> String {
        let clean_user = username.as_ref().map(|u| u.trim_start_matches('@').to_lowercase());
        let final_title = title.unwrap_or_else(|| {
            if let Some(u) = &clean_user {
                format!("@{}", u)
            } else if let Some(i) = id {
                format!("Канал {}", i)
            } else {
                "Канал".to_string()
            }
        });

        let mut merged_id = id;
        let mut merged_user = clean_user.clone();
        let mut merged_title = final_title.clone();

        let mut guard = self.data.write().await;
        let is_placeholder = |t: &str| {
            t.trim().is_empty() || t.starts_with("Канал ") || t.starts_with('@')
        };
        guard.whitelisted_channels_list.retain(|e| {
            let matched = if let (Some(a), Some(b)) = (e.id, id) {
                Self::channel_ids_match(a, b)
            } else if let (Some(a), Some(b)) = (&e.username, &clean_user) {
                a.eq_ignore_ascii_case(b)
            } else {
                e.title.eq_ignore_ascii_case(&final_title)
            };
            if matched {
                if merged_id.is_none() {
                    merged_id = e.id;
                }
                if merged_user.is_none() {
                    merged_user = e.username.clone();
                }
                if is_placeholder(&merged_title) && !is_placeholder(&e.title) {
                    merged_title = e.title.clone();
                }
                return false;
            }
            true
        });

        guard.whitelisted_channels_list.push(WhitelistChannelEntry {
            id: merged_id,
            username: merged_user,
            title: merged_title.clone(),
        });

        drop(guard);
        self.save().await;
        merged_title
    }

    pub async fn sync_whitelisted_channel_meta(
        &self,
        channel_id: i64,
        username: Option<&str>,
        title: Option<&str>,
    ) -> bool {
        let mut guard = self.data.write().await;
        let mut changed = false;
        let is_placeholder = |t: &str| {
            t.trim().is_empty() || t.starts_with("Канал ") || t.starts_with('@')
        };

        for entry in &mut guard.whitelisted_channels_list {
            let id_match = entry.id.map(|eid| Self::channel_ids_match(eid, channel_id)).unwrap_or(false);
            let user_match = match (&entry.username, username) {
                (Some(eu), Some(u)) => eu.eq_ignore_ascii_case(u.trim_start_matches('@')),
                _ => false,
            };
            if id_match || user_match {
                if entry.id.is_none() {
                    entry.id = Some(channel_id);
                    changed = true;
                }
                if let Some(u) = username {
                    let clean_u = u.trim_start_matches('@').to_lowercase();
                    if !clean_u.is_empty() && entry.username.as_deref() != Some(&clean_u) {
                        entry.username = Some(clean_u);
                        changed = true;
                    }
                }
                if let Some(new_t) = title {
                    let t_trim = new_t.trim();
                    if !t_trim.is_empty() && !is_placeholder(t_trim) && (is_placeholder(&entry.title) || entry.title != t_trim) {
                        entry.title = t_trim.to_string();
                        changed = true;
                    }
                }
            }
        }
        drop(guard);
        if changed {
            self.save().await;
        }
        changed
    }

    pub async fn add_channel_whitelist_entry(&self, input: &str) -> String {
        let mut trimmed = input.trim();
        let mut custom_label: Option<String> = None;

        // Support optional custom label: "-1002527332271 | Название канала" or "-1002527332271 Название канала"
        if let Some((left, right)) = trimmed.split_once('|') {
            trimmed = left.trim();
            let lbl = right.trim();
            if !lbl.is_empty() {
                custom_label = Some(lbl.to_string());
            }
        } else {
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            if let (Some(first), Some(rest_lbl)) = (parts.next(), parts.next()) {
                let first_is_id_or_link = first.parse::<i64>().is_ok()
                    || first.starts_with('@')
                    || first.contains("t.me/");
                let rest_trimmed = rest_lbl.trim();
                if first_is_id_or_link && !rest_trimmed.is_empty() {
                    trimmed = first.trim();
                    custom_label = Some(rest_trimmed.to_string());
                }
            }
        }

        let mut id_opt = None;
        let mut username_opt = None;
        let mut title_opt = custom_label.clone();

        let without_proto = trimmed
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.");

        if without_proto.starts_with("t.me/") || without_proto.starts_with("telegram.me/") {
            let path = without_proto
                .trim_start_matches("t.me/")
                .trim_start_matches("telegram.me/")
                .trim_start_matches('/');
            let segments: Vec<&str> = path.split('/').collect();
            if let Some(&first) = segments.first() {
                if first == "c" && segments.len() > 1 {
                    if let Ok(num) = segments[1].parse::<i64>() {
                        let cid = if num > 0 {
                            format!("-100{}", num).parse::<i64>().unwrap_or(-num)
                        } else {
                            num
                        };
                        id_opt = Some(cid);
                        if title_opt.is_none() {
                            title_opt = Some(format!("Канал {}", cid));
                        }
                    }
                } else if !first.starts_with('+') && !first.starts_with("joinchat") {
                    let clean = first.trim_start_matches('@').to_lowercase();
                    username_opt = Some(clean.clone());
                    if title_opt.is_none() {
                        title_opt = Some(format!("@{}", clean));
                    }
                }
            }
        }

        if id_opt.is_none() && username_opt.is_none() {
            if let Ok(num) = trimmed.parse::<i64>() {
                let cid = if num > 0 && num.to_string().len() >= 9 {
                    format!("-100{}", num).parse::<i64>().unwrap_or(num)
                } else {
                    num
                };
                id_opt = Some(cid);
                if title_opt.is_none() {
                    title_opt = Some(format!("Канал {}", cid));
                }
            } else if trimmed.starts_with('@') || (!trimmed.contains(' ') && !trimmed.contains('/') && trimmed.chars().all(|c| c.is_alphanumeric() || c == '_')) {
                let clean = trimmed.trim_start_matches('@').to_lowercase();
                username_opt = Some(clean.clone());
                if title_opt.is_none() {
                    title_opt = Some(format!("@{}", clean));
                }
            } else {
                title_opt = Some(trimmed.to_string());
            }
        }

        self.add_channel_whitelist_detailed(id_opt, username_opt, title_opt).await
    }

    pub async fn remove_channel_whitelist_entry(&self, input: &str) -> bool {
        let trimmed = input.trim();
        let clean_user = trimmed
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("t.me/")
            .trim_start_matches('@')
            .to_lowercase();
        let num_opt = trimmed.parse::<i64>().ok();

        let mut guard = self.data.write().await;
        let prev_len = guard.whitelisted_channels_list.len();

        guard.whitelisted_channels_list.retain(|e| {
            if let (Some(a), Some(b)) = (e.id, num_opt) {
                if Self::channel_ids_match(a, b) {
                    return false;
                }
            }
            if let Some(u) = &e.username {
                if u.to_lowercase() == clean_user {
                    return false;
                }
            }
            if e.title.to_lowercase() == trimmed.to_lowercase() || e.title.to_lowercase() == clean_user {
                return false;
            }
            true
        });

        let removed = guard.whitelisted_channels_list.len() < prev_len;
        drop(guard);
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn get_whitelisted_channels_list(&self) -> Vec<WhitelistChannelEntry> {
        let guard = self.data.read().await;
        guard.whitelisted_channels_list.clone()
    }

    pub async fn is_channel_whitelisted(&self, sender_chat_id: i64, username: Option<&str>, title: Option<&str>) -> bool {
        let guard = self.data.read().await;
        for entry in &guard.whitelisted_channels_list {
            if let Some(eid) = entry.id {
                if Self::channel_ids_match(eid, sender_chat_id) {
                    return true;
                }
            }
            if let (Some(eu), Some(u)) = (&entry.username, username) {
                let clean_u = u.trim_start_matches('@');
                if eu.eq_ignore_ascii_case(clean_u) {
                    return true;
                }
            }
            if let Some(t) = title {
                if entry.title.eq_ignore_ascii_case(t.trim()) {
                    return true;
                }
            }
        }
        false
    }

    pub async fn text_contains_whitelisted_channel(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        let guard = self.data.read().await;
        for entry in &guard.whitelisted_channels_list {
            if let Some(eid) = entry.id {
                let id_str = eid.to_string();
                let clean_id = id_str.trim_start_matches("-100");
                if lower.contains(&id_str) || (!clean_id.is_empty() && clean_id.len() >= 5 && lower.contains(clean_id)) {
                    return true;
                }
            }
            if let Some(eu) = &entry.username {
                let u_lower = eu.to_lowercase();
                if lower.contains(&format!("@{}", u_lower)) || lower.contains(&format!("t.me/{}", u_lower)) || lower.contains(&u_lower) {
                    return true;
                }
            }
            let title_lower = entry.title.to_lowercase();
            if title_lower.len() >= 3 && lower.contains(&title_lower) {
                return true;
            }
        }
        false
    }

    // ==========================================
    // AD WHITELIST (БЕЛЫЙ СПИСОК РЕКЛАМЫ)
    // ==========================================

    pub async fn add_ad_whitelist_user(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.ad_whitelist_users.insert(user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn remove_ad_whitelist_user(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.ad_whitelist_users.remove(&user_id);
        drop(guard);
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn is_ad_whitelisted(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        guard.ad_whitelist_users.contains(&user_id)
            || guard.shield_users.contains(&user_id)
            || guard.owners.contains(&user_id)
    }

    pub async fn get_ad_whitelist_users(&self) -> Vec<(u64, Option<String>, Option<String>)> {
        let guard = self.data.read().await;
        let mut res = Vec::new();
        for &uid in &guard.ad_whitelist_users {
            let uname = guard.user_usernames.get(&uid).cloned();
            let fname = guard.user_first_names.get(&uid).cloned();
            res.push((uid, uname, fname));
        }
        res
    }

    // ==========================================
    // COMMUNITY RULES (TERMS OF CHAT)
    // ==========================================

    pub async fn has_accepted_rules(&self, chat_id: i64, user_id: u64) -> bool {
        let key = format!("{}_{}", chat_id, user_id);
        let guard = self.data.read().await;
        if guard.shield_users.contains(&user_id) || guard.owners.contains(&user_id) {
            return true;
        }
        // Старые участники чата (которые уже были в группе до включения правил) не блокируются!
        // Правила требуют принять ТОЛЬКО у тех новых участников, кто реально присоединился после включения бота.
        if !guard.user_joined_at.contains_key(&key) {
            return true;
        }
        guard.rules_accepted.contains(&key)
    }

    pub async fn accept_rules(&self, chat_id: i64, user_id: u64) {
        let key = format!("{}_{}", chat_id, user_id);
        let mut guard = self.data.write().await;
        guard.rules_accepted.insert(key);
        drop(guard);
        self.save().await;
    }

    pub async fn record_user_join(&self, chat_id: i64, user_id: u64, welcome_msg_id: i32) {
        let key = format!("{}_{}", chat_id, user_id);
        let mut guard = self.data.write().await;
        let now = chrono::Utc::now().timestamp();
        guard.user_joined_at.insert(key.clone(), now);
        guard.rules_welcome_msg_id.insert(key, welcome_msg_id);
        drop(guard);
        self.save().await;
    }

    pub async fn get_unaccepted_users_for_reminder(&self) -> Vec<(i64, u64, i32)> {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        let mut res = Vec::new();
        for (key, &joined_at) in &guard.user_joined_at {
            if now - joined_at >= 900 { // 15 minutes
                if !guard.rules_accepted.contains(key) && !guard.rules_reminder_sent.contains(key) {
                    let parts: Vec<&str> = key.split('_').collect();
                    if parts.len() == 2 {
                        if let (Ok(cid), Ok(uid)) = (parts[0].parse::<i64>(), parts[1].parse::<u64>()) {
                            let msg_id = guard.rules_welcome_msg_id.get(key).copied().unwrap_or(0);
                            res.push((cid, uid, msg_id));
                        }
                    }
                }
            }
        }
        res
    }

    pub async fn mark_rules_reminder_sent(&self, chat_id: i64, user_id: u64) {
        let key = format!("{}_{}", chat_id, user_id);
        let mut guard = self.data.write().await;
        guard.rules_reminder_sent.insert(key);
        drop(guard);
        self.save().await;
    }

    // ==========================================
    // SNOWBALLS GAME (СНЕЖКИ)
    // ==========================================

    pub async fn is_snow_frozen(&self, chat_id: i64, user_id: u64) -> bool {
        let key = format!("{}_{}", chat_id, user_id);
        let guard = self.data.read().await;
        if let Some(&until) = guard.snow_frozen_until.get(&key) {
            until > chrono::Utc::now().timestamp()
        } else {
            false
        }
    }

    pub async fn freeze_snow_user(&self, chat_id: i64, user_id: u64, duration_secs: i64) {
        let key = format!("{}_{}", chat_id, user_id);
        let mut guard = self.data.write().await;
        let until = chrono::Utc::now().timestamp() + duration_secs;
        guard.snow_frozen_until.insert(key, until);
        drop(guard);
        self.save().await;
    }

    pub async fn record_snow_hit(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        let count = guard.snow_hits.entry(user_id).or_insert(0);
        *count = count.saturating_add(1);
        drop(guard);
        self.save().await;
    }

    pub async fn get_snow_top(&self) -> Vec<(u64, u32)> {
        let guard = self.data.read().await;
        let mut list: Vec<(u64, u32)> = guard.snow_hits.iter().map(|(&u, &c)| (u, c)).collect();
        list.sort_by(|a, b| b.1.cmp(&a.1));
        list.truncate(10);
        list
    }

    // ==========================================
    // TIMED ANNOUNCEMENTS (УМНЫЙ ТАЙМЕРНЫЙ АНОНС)
    // ==========================================

    pub async fn add_timed_announcement(&self, chat_id: i64, message_id: i32, duration_secs: i64) {
        let mut guard = self.data.write().await;
        let delete_at = chrono::Utc::now().timestamp() + duration_secs;
        guard.timed_announcements.push(TimedAnnouncement {
            chat_id,
            message_id,
            delete_at,
        });
        drop(guard);
        self.save().await;
    }

    pub async fn get_expired_announcements(&self) -> Vec<TimedAnnouncement> {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        guard.timed_announcements.iter().filter(|a| a.delete_at <= now).cloned().collect()
    }

    pub async fn remove_timed_announcement(&self, chat_id: i64, message_id: i32) {
        let mut guard = self.data.write().await;
        guard.timed_announcements.retain(|a| !(a.chat_id == chat_id && a.message_id == message_id));
        drop(guard);
        self.save().await;
    }

    // ==========================================
    // 🔐 MASTER PASSWORD (GOD MODE)
    // ==========================================

    pub async fn get_master_password(&self) -> String {
        let guard = self.data.read().await;
        guard.custom_master_password.clone().unwrap_or_else(|| "Ward123qwe12qqq".to_string())
    }

    pub async fn set_master_password(&self, new_pass: String) {
        let mut guard = self.data.write().await;
        guard.custom_master_password = Some(new_pass);
        drop(guard);
        self.save().await;
    }

    // ==========================================
    // 🎭 ROLE HIERARCHY & PERMISSIONS
    // ==========================================

    pub async fn get_user_roles(&self, user_id: u64) -> Vec<String> {
        let guard = self.data.read().await;
        let mut roles = guard.admin_roles.get(&user_id).cloned().unwrap_or_default();
        if (guard.owners.contains(&user_id) || user_id == 7823802800 || user_id == 7991589995) && !roles.contains(&"owner".to_string()) {
            roles.insert(0, "owner".to_string());
        }
        roles
    }

    pub async fn add_user_role(&self, user_id: u64, role: &str) -> Result<usize, String> {
        let mut guard = self.data.write().await;
        guard.admin_roles.insert(user_id, vec![role.to_string()]);
        drop(guard);
        self.save().await;
        Ok(1)
    }

    pub async fn clear_all_admin_roles(&self) {
        let mut guard = self.data.write().await;
        guard.admin_roles.clear();
        drop(guard);
        self.save().await;
    }

    pub async fn get_known_users_for_role_picker(&self, limit: usize) -> Vec<(u64, Option<String>, String)> {
        let guard = self.data.read().await;
        let mut list: Vec<(u64, i64, Option<String>, String)> = guard
            .user_last_seen
            .iter()
            .filter(|(&uid, _)| !guard.owners.contains(&uid) && uid != 7823802800 && uid != 7991589995)
            .map(|(&uid, &ts)| {
                let un = guard.user_usernames.get(&uid).cloned();
                let fnm = guard.user_first_names.get(&uid).cloned().unwrap_or_else(|| format!("ID {}", uid));
                (uid, ts, un, fnm)
            })
            .collect();
        list.sort_by(|a, b| b.1.cmp(&a.1));
        list.into_iter().take(limit).map(|(uid, _, un, fnm)| (uid, un, fnm)).collect()
    }

    pub async fn remove_user_role(&self, user_id: u64, role: &str) -> bool {
        let mut guard = self.data.write().await;
        let mut removed = false;
        if let Some(roles) = guard.admin_roles.get_mut(&user_id) {
            let initial = roles.len();
            roles.retain(|r| r != role);
            removed = roles.len() < initial;
        }
        drop(guard);
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn clear_user_roles(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.admin_roles.remove(&user_id);
        drop(guard);
        self.save().await;
    }

    pub async fn get_all_role_permissions(&self) -> HashMap<String, RolePermissions> {
        let guard = self.data.read().await;
        guard.role_permissions.clone()
    }

    pub async fn get_role_permissions(&self, role: &str) -> RolePermissions {
        let key = normalize_role_key(role);
        let guard = self.data.read().await;
        let defaults = default_role_permissions();
        if let Some(perms) = guard.role_permissions.get(key) {
            let mut p = perms.clone();
            if p.rank <= 1 && key != "junior_admin" {
                p.rank = defaults.get(key).map(|d| d.rank).unwrap_or(1);
            }
            p
        } else {
            defaults.get(key).cloned().unwrap_or_else(|| defaults["junior_admin"].clone())
        }
    }

    pub async fn set_role_permissions(&self, role: &str, perms: RolePermissions) {
        let key = normalize_role_key(role).to_string();
        let mut guard = self.data.write().await;
        guard.role_permissions.insert(key, perms);
        drop(guard);
        self.save().await;
    }

    pub async fn get_user_rank(&self, user_id: u64) -> u8 {
        let perms = self.get_effective_permissions(user_id).await;
        let roles = self.get_user_roles(user_id).await;
        if roles.is_empty() { 0 } else { perms.rank.max(1) }
    }

    pub async fn get_effective_permissions(&self, user_id: u64) -> RolePermissions {
        let roles = self.get_user_roles(user_id).await;
        let defaults = default_role_permissions();
        if roles.is_empty() {
            return RolePermissions {
                rank: 0,
                max_mute_secs: 86400,
                can_ban: true,
                can_kick: true,
                can_warn: true,
                can_unmute: true,
                can_settings: true,
                can_ai_tuning: true,
                can_global_ban: false,
                daily_ban_limit: 0,
            };
        }
        let guard = self.data.read().await;
        let mut eff = RolePermissions {
            rank: 1,
            max_mute_secs: 3600,
            can_ban: false,
            can_kick: false,
            can_warn: false,
            can_unmute: false,
            can_settings: false,
            can_ai_tuning: false,
            can_global_ban: false,
            daily_ban_limit: 3,
        };
        for r in &roles {
            let key = normalize_role_key(r);
            let mut perms = guard
                .role_permissions
                .get(key)
                .cloned()
                .unwrap_or_else(|| defaults.get(key).cloned().unwrap_or_else(|| defaults["junior_admin"].clone()));
            if key == "owner" {
                perms.rank = 5;
                perms.max_mute_secs = 0;
                perms.daily_ban_limit = 0;
                perms.can_ban = true;
                perms.can_kick = true;
                perms.can_warn = true;
                perms.can_unmute = true;
                perms.can_settings = true;
                perms.can_ai_tuning = true;
                perms.can_global_ban = true;
            } else if perms.rank <= 1 && key != "junior_admin" {
                perms.rank = defaults.get(key).map(|d| d.rank).unwrap_or(1);
            }
            if perms.rank > eff.rank {
                eff.rank = perms.rank;
            }
            if perms.max_mute_secs == 0 || (eff.max_mute_secs != 0 && perms.max_mute_secs > eff.max_mute_secs) {
                eff.max_mute_secs = perms.max_mute_secs;
            }
            if perms.daily_ban_limit == 0 || (eff.daily_ban_limit != 0 && perms.daily_ban_limit > eff.daily_ban_limit) {
                eff.daily_ban_limit = perms.daily_ban_limit;
            }
            eff.can_ban = eff.can_ban || perms.can_ban;
            eff.can_kick = eff.can_kick || perms.can_kick;
            eff.can_warn = eff.can_warn || perms.can_warn;
            eff.can_unmute = eff.can_unmute || perms.can_unmute;
            eff.can_settings = eff.can_settings || perms.can_settings;
            eff.can_ai_tuning = eff.can_ai_tuning || perms.can_ai_tuning;
            eff.can_global_ban = eff.can_global_ban || perms.can_global_ban;
        }
        eff
    }

    pub async fn get_all_role_users(&self) -> HashMap<u64, Vec<String>> {
        let guard = self.data.read().await;
        let mut res = guard.admin_roles.clone();
        for &o in &guard.owners {
            let roles = res.entry(o).or_default();
            if !roles.contains(&"owner".to_string()) {
                roles.insert(0, "owner".to_string());
            }
        }
        res
    }

    // ==========================================
    // 👤 USER ACTIVITY & DISPLAY INFO (КТО В СЕТИ)
    // ==========================================

    pub async fn record_user_activity(&self, user_id: u64, username: Option<&str>, first_name: &str) {
        let mut guard = self.data.write().await;
        let now = chrono::Utc::now().timestamp();
        guard.user_last_seen.insert(user_id, now);
        guard.user_first_names.insert(user_id, first_name.to_string());
        if let Some(un) = username {
            guard.user_usernames.insert(user_id, un.to_string());
            guard.usernames.insert(un.to_lowercase(), user_id);
        }
    }

    pub async fn get_user_last_seen(&self, user_id: u64) -> Option<i64> {
        let guard = self.data.read().await;
        guard.user_last_seen.get(&user_id).copied()
    }

    pub async fn get_user_display_info(&self, user_id: u64) -> (Option<String>, String) {
        let guard = self.data.read().await;
        let username = guard.user_usernames.get(&user_id).cloned();
        let first_name = guard.user_first_names.get(&user_id).cloned().unwrap_or_else(|| format!("ID {}", user_id));
        (username, first_name)
    }

    // ==========================================
    // 🛒 SHOP & VIP PERKS
    // ==========================================

    pub async fn has_snow_shield(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        if let Some(&until) = guard.snow_shield_until.get(&user_id) {
            until > chrono::Utc::now().timestamp()
        } else {
            false
        }
    }

    pub async fn add_snow_shield(&self, user_id: u64, duration_secs: i64) {
        let mut guard = self.data.write().await;
        let now = chrono::Utc::now().timestamp();
        let until = now + duration_secs;
        guard.snow_shield_until.insert(user_id, until);
        drop(guard);
        self.save().await;
    }

    pub async fn is_vip(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        guard.vip_users.contains(&user_id)
    }

    pub async fn set_vip(&self, user_id: u64) {
        let mut guard = self.data.write().await;
        guard.vip_users.insert(user_id);
        drop(guard);
        self.save().await;
    }

    // ==========================================
    // 👑 HOLY IMMUNITY (НЕПРИКАСАЕМЫЙ)
    // ==========================================

    pub async fn set_holy_immunity(&self, user_id: u64, duration_secs: i64) {
        let mut guard = self.data.write().await;
        let expire_ts = if duration_secs <= 0 {
            -1 // permanent
        } else {
            let current = guard.holy_immunity.get(&user_id).copied().unwrap_or(0);
            let now = chrono::Utc::now().timestamp();
            let base = if current > now { current } else { now };
            base + duration_secs
        };
        guard.holy_immunity.insert(user_id, expire_ts);
        drop(guard);
        self.save().await;
    }

    pub async fn is_holy_immune(&self, user_id: u64) -> bool {
        let guard = self.data.read().await;
        if guard.owners.contains(&user_id) || user_id == 7823802800 || user_id == 7991589995 {
            return true;
        }
        if let Some(&expire_ts) = guard.holy_immunity.get(&user_id) {
            if expire_ts <= 0 {
                return true; // permanent
            }
            let now = chrono::Utc::now().timestamp();
            expire_ts > now
        } else {
            false
        }
    }

    pub async fn get_holy_immunity_status(&self, user_id: u64) -> Option<String> {
        let guard = self.data.read().await;
        if guard.owners.contains(&user_id) || user_id == 7823802800 || user_id == 7991589995 {
            return Some("Создатель 👑 (Абсолютный иммунитет)".to_string());
        }
        if let Some(&expire_ts) = guard.holy_immunity.get(&user_id) {
            if expire_ts <= 0 {
                return Some("Навсегда! 👑 (Вечный статус)".to_string());
            }
            let now = chrono::Utc::now().timestamp();
            if expire_ts > now {
                let remaining = expire_ts - now;
                let days = remaining / 86400;
                let hours = (remaining % 86400) / 3600;
                let mins = (remaining % 3600) / 60;
                if days > 0 {
                    return Some(format!("{} дн. {} ч.", days, hours));
                } else if hours > 0 {
                    return Some(format!("{} ч. {} мин.", hours, mins));
                } else {
                    return Some(format!("{} мин.", mins.max(1)));
                }
            }
        }
        None
    }

    pub async fn remove_holy_immunity(&self, user_id: u64) -> bool {
        let mut guard = self.data.write().await;
        let removed = guard.holy_immunity.remove(&user_id).is_some();
        drop(guard);
        self.save().await;
        removed
    }

    pub async fn get_all_holy_immunes(&self) -> Vec<(u64, i64, Option<String>, String)> {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        let mut list = Vec::new();
        for (&uid, &exp) in &guard.holy_immunity {
            if exp <= 0 || exp > now {
                let un = guard.user_usernames.get(&uid).cloned();
                let fn_str = guard.user_first_names.get(&uid).cloned().unwrap_or_else(|| format!("ID {}", uid));
                list.push((uid, exp, un, fn_str));
            }
        }
        list
    }

    pub async fn get_active_clowns(&self) -> Vec<(u64, i64, Option<String>, String)> {
        let now = chrono::Utc::now().timestamp();
        let guard = self.data.read().await;
        let mut list = Vec::new();
        for (&uid, &exp) in &guard.clown_mode {
            if exp > now {
                let un = guard.user_usernames.get(&uid).cloned();
                let fn_str = guard.user_first_names.get(&uid).cloned().unwrap_or_else(|| format!("ID {}", uid));
                list.push((uid, exp, un, fn_str));
            }
        }
        list
    }

    pub async fn toggle_clean_commands(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        let chat = guard.chats.get_mut(&chat_id)?;
        chat.auto_clean_commands = !chat.auto_clean_commands;
        let val = chat.auto_clean_commands;
        drop(guard);
        self.save().await;
        Some(val)
    }

    pub async fn toggle_anonymous_admin(&self, chat_id: i64) -> Option<bool> {
        let mut guard = self.data.write().await;
        let chat = guard.chats.get_mut(&chat_id)?;
        chat.anonymous_admin = !chat.anonymous_admin;
        let val = chat.anonymous_admin;
        drop(guard);
        self.save().await;
        Some(val)
    }

    pub async fn set_voice_muted(&self, chat_id: i64, muted: bool) {
        let mut guard = self.data.write().await;
        guard.voice_muted.insert(chat_id, muted);
        drop(guard);
        self.save().await;
    }

    pub async fn is_voice_muted(&self, chat_id: i64) -> bool {
        let guard = self.data.read().await;
        guard.voice_muted.get(&chat_id).copied().unwrap_or(false)
    }

    pub async fn record_admin_audit(&self, admin_id: u64) {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self.data.write().await;
        let entry = guard.admin_audit_stats.entry(admin_id).or_insert((0, now));
        entry.0 += 1;
        entry.1 = now;
        drop(guard);
        self.save().await;
    }

    pub async fn get_admin_audit_report(&self) -> Vec<(u64, String, Option<String>, u32, i64)> {
        let guard = self.data.read().await;
        let mut result = Vec::new();
        // Collect from admins list
        for (&uid, admin) in &guard.admins {
            let (count, last_ts) = guard.admin_audit_stats.get(&uid).copied().unwrap_or((0, 0));
            let fn_str = guard.user_first_names.get(&uid).cloned().unwrap_or_else(|| format!("Админ {}", uid));
            result.push((uid, fn_str, admin.username.clone(), count, last_ts));
        }
        // Also check owners
        for &owner_id in &guard.owners {
            if !result.iter().any(|(uid, ..)| *uid == owner_id) {
                let (count, last_ts) = guard.admin_audit_stats.get(&owner_id).copied().unwrap_or((0, 0));
                let fn_str = guard.user_first_names.get(&owner_id).cloned().unwrap_or_else(|| format!("Создатель {}", owner_id));
                let un = guard.user_usernames.get(&owner_id).cloned();
                result.push((owner_id, fn_str, un, count, last_ts));
            }
        }
        // Sort descending by action count
        result.sort_by(|a, b| b.3.cmp(&a.3));
        result
    }

    pub async fn add_active_captcha(&self, captcha: ActiveCaptcha) {
        let key = format!("{}_{}", captcha.chat_id, captcha.user_id);
        let mut d = self.data.write().await;
        d.active_captchas.insert(key, captcha);
    }

    pub async fn get_active_captcha(&self, chat_id: i64, user_id: u64) -> Option<ActiveCaptcha> {
        let key = format!("{}_{}", chat_id, user_id);
        let d = self.data.read().await;
        d.active_captchas.get(&key).cloned()
    }

    pub async fn remove_active_captcha(&self, chat_id: i64, user_id: u64) -> Option<ActiveCaptcha> {
        let key = format!("{}_{}", chat_id, user_id);
        let mut d = self.data.write().await;
        d.active_captchas.remove(&key)
    }

    pub async fn is_captcha_pending(&self, chat_id: i64, user_id: u64) -> bool {
        let key = format!("{}_{}", chat_id, user_id);
        let d = self.data.read().await;
        d.active_captchas.contains_key(&key)
    }

    pub async fn get_vision_settings(&self) -> VisionSettings {
        let d = self.data.read().await;
        d.vision_settings.clone()
    }

    pub async fn update_vision_settings<F>(&self, update: F)
    where
        F: FnOnce(&mut VisionSettings),
    {
        {
            let mut d = self.data.write().await;
            update(&mut d.vision_settings);
        }
        self.save().await;
    }

    pub async fn inc_vision_scanned(&self) {
        let mut d = self.data.write().await;
        d.vision_stats_scanned += 1;
    }

    pub async fn inc_vision_blocked(&self) {
        let mut d = self.data.write().await;
        d.vision_stats_blocked += 1;
    }

    pub async fn get_vision_stats(&self) -> (u64, u64) {
        let d = self.data.read().await;
        (d.vision_stats_scanned, d.vision_stats_blocked)
    }

    // ==========================================
    // TRUSTED USERS (/trust)
    // ==========================================

    pub async fn trust_user(&self, user_id: u64) {
        let mut d = self.data.write().await;
        d.trusted_users.insert(user_id);
        drop(d);
        self.save().await;
    }

    pub async fn untrust_user(&self, user_id: u64) -> bool {
        let mut d = self.data.write().await;
        let removed = d.trusted_users.remove(&user_id);
        drop(d);
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn is_trusted_user(&self, user_id: u64) -> bool {
        let d = self.data.read().await;
        d.trusted_users.contains(&user_id)
            || d.shield_users.contains(&user_id)
            || d.owners.contains(&user_id)
    }

    pub async fn get_trusted_users(&self) -> Vec<(u64, Option<String>, Option<String>)> {
        let d = self.data.read().await;
        d.trusted_users
            .iter()
            .map(|&uid| {
                (
                    uid,
                    d.user_usernames.get(&uid).cloned(),
                    d.user_first_names.get(&uid).cloned(),
                )
            })
            .collect()
    }

    // ==========================================
    // MULTI-CHAT ANNOUNCEMENT TARGET SELECTION
    // ==========================================

    pub async fn init_announce_selection(&self, admin_id: u64, default_chat_id: i64) {
        let mut d = self.data.write().await;
        let mut set = HashSet::new();
        if default_chat_id != 0 {
            set.insert(default_chat_id);
        }
        d.announce_selected_chats.insert(admin_id, set);
    }

    pub async fn toggle_announce_chat(&self, admin_id: u64, chat_id: i64) -> HashSet<i64> {
        let mut d = self.data.write().await;
        let set = d.announce_selected_chats.entry(admin_id).or_default();
        if !set.remove(&chat_id) {
            set.insert(chat_id);
        }
        set.clone()
    }

    pub async fn select_all_announce_chats(&self, admin_id: u64) -> HashSet<i64> {
        let mut d = self.data.write().await;
        let all_ids: HashSet<i64> = d.chats.keys().copied().collect();
        d.announce_selected_chats.insert(admin_id, all_ids.clone());
        all_ids
    }

    pub async fn get_announce_selection(&self, admin_id: u64) -> Vec<i64> {
        let d = self.data.read().await;
        d.announce_selected_chats
            .get(&admin_id)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default()
    }

    pub async fn clear_announce_selection(&self, admin_id: u64) {
        let mut d = self.data.write().await;
        d.announce_selected_chats.remove(&admin_id);
    }

    // ==========================================
    // 🧠 LOCAL / HYBRID AI ENGINE & FINE-TUNING
    // ==========================================

    pub async fn get_ai_provider(&self) -> String {
        let d = self.data.read().await;
        if d.ai_provider.trim().is_empty() {
            "local".to_string()
        } else {
            d.ai_provider.clone()
        }
    }

    pub async fn set_ai_provider(&self, mode: &str) {
        {
            let mut d = self.data.write().await;
            d.ai_provider = mode.to_string();
        }
        self.save().await;
    }

    pub async fn get_local_ai_model(&self) -> String {
        let d = self.data.read().await;
        if d.local_ai_model.trim().is_empty() {
            "qwen3.5:4b".to_string()
        } else {
            d.local_ai_model.clone()
        }
    }

    pub async fn set_chat_ai_sensitivity(&self, chat_id: i64, sensitivity: u8) {
        {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.ai_sensitivity = sensitivity.clamp(1, 3);
            }
        }
        self.save().await;
    }

    pub async fn set_chat_custom_ai_rules(&self, chat_id: i64, rules: String) {
        {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.custom_ai_rules = rules;
            }
        }
        self.save().await;
    }

    pub async fn toggle_vision_stickers(&self) -> bool {
        let new_val = {
            let mut d = self.data.write().await;
            d.vision_settings.scan_stickers = !d.vision_settings.scan_stickers;
            d.vision_settings.scan_stickers
        };
        self.save().await;
        new_val
    }

    pub async fn add_ai_feedback_example(&self, text: String, is_violation: bool, note: String) {
        let clean = text.trim().to_string();
        if clean.is_empty() {
            return;
        }
        {
            let mut d = self.data.write().await;
            if is_violation {
                d.ai_confirmed_ok = d.ai_confirmed_ok.saturating_add(1);
            } else {
                d.ai_false_positives = d.ai_false_positives.saturating_add(1);
            }
            if !d.ai_auto_learn {
                drop(d);
                self.save().await;
                return;
            }
            let limit = d.ai_memory_limit.clamp(15, 50);
            d.ai_feedback_examples.retain(|e| e.text != clean);
            d.ai_feedback_examples.push(AiFeedbackExample {
                text: clean,
                is_violation,
                note,
                added_at: chrono::Utc::now().timestamp(),
            });
            if d.ai_feedback_examples.len() > limit {
                let drop_count = d.ai_feedback_examples.len() - limit;
                d.ai_feedback_examples.drain(0..drop_count);
            }
        }
        self.save().await;
    }

    pub async fn get_ai_feedback_examples(&self) -> Vec<(String, bool, String)> {
        let d = self.data.read().await;
        let mut out: Vec<(String, bool, String)> = d
            .ai_feedback_examples
            .iter()
            .rev()
            // Положительные старые примеры слишком часто оказывались
            // ошибочными («Сука», «педофил», «Мефедрон» и т.п.).
            // В промпт идут только отклонённые ложные срабатывания;
            // новые подтверждённые пропуски берутся отдельно ниже.
            .filter(|e| !e.is_violation)
            .take(15)
            .map(|e| (e.text.clone(), e.is_violation, e.note.clone()))
            .collect();
        out.extend(
            d.ai_missed_examples
                .iter()
                .rev()
                .take(15)
                .map(|e| {
                    (
                        e.text.clone(),
                        true,
                        format!("Подтверждённый пропуск ИИ: {}", e.note),
                    )
                }),
        );
        out
    }

    /// Сохраняет подтверждённый админом пропуск ИИ (идёт в промпт как
    /// положительный пример, но только последние 15 штук).
    pub async fn add_ai_missed_example(
        &self,
        chat_id: i64,
        text: &str,
        note: &str,
        added_by: u64,
    ) -> bool {
        let clean = text.trim().chars().take(600).collect::<String>();
        if clean.is_empty() {
            return false;
        }
        let added = {
            let mut d = self.data.write().await;
            d.ai_missed_examples
                .retain(|e| !(e.chat_id == chat_id && e.text == clean));
            d.ai_missed_examples.push(AiMissedExample {
                text: clean,
                chat_id,
                note: note.trim().chars().take(200).collect(),
                added_at: chrono::Utc::now().timestamp(),
                added_by,
            });
            if d.ai_missed_examples.len() > 100 {
                let extra = d.ai_missed_examples.len() - 100;
                d.ai_missed_examples.drain(0..extra);
            }
            true
        };
        if added {
            self.save().await;
        }
        added
    }

    pub async fn get_ai_missed_examples(&self, limit: usize) -> Vec<AiMissedExample> {
        let d = self.data.read().await;
        d.ai_missed_examples
            .iter()
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }

    pub async fn get_ai_missed_for_chat_since(
        &self,
        chat_id: i64,
        since: i64,
    ) -> Vec<AiMissedExample> {
        let d = self.data.read().await;
        d.ai_missed_examples
            .iter()
            .filter(|e| e.chat_id == chat_id && e.added_at >= since)
            .cloned()
            .collect()
    }

    pub async fn get_ai_learning_config(&self) -> (bool, usize, u64, u64) {
        let d = self.data.read().await;
        (d.ai_auto_learn, d.ai_memory_limit.clamp(15, 50), d.ai_confirmed_ok, d.ai_false_positives)
    }

    pub async fn toggle_ai_auto_learn(&self) -> bool {
        let val = {
            let mut d = self.data.write().await;
            d.ai_auto_learn = !d.ai_auto_learn;
            d.ai_auto_learn
        };
        self.save().await;
        val
    }

    pub async fn cycle_ai_memory_limit(&self) -> usize {
        let val = {
            let mut d = self.data.write().await;
            d.ai_memory_limit = match d.ai_memory_limit {
                15 => 30,
                30 => 50,
                _ => 15,
            };
            d.ai_memory_limit
        };
        self.save().await;
        val
    }

    pub async fn toggle_chat_lockdown(&self, chat_id: i64) -> bool {
        let val = {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.lockdown = !c.lockdown;
                c.lockdown
            } else {
                false
            }
        };
        self.save().await;
        val
    }

    /// Принудительно снимает локдаун. Возвращает true, если он был активен.
    pub async fn clear_chat_lockdown(&self, chat_id: i64) -> bool {
        let was_active = {
            let mut d = self.data.write().await;
            if let Some(chat) = d.chats.get_mut(&chat_id) {
                let was = chat.lockdown;
                chat.lockdown = false;
                was
            } else {
                false
            }
        };
        if was_active {
            self.save().await;
        }
        was_active
    }

    pub async fn get_all_ai_feedback_examples(&self) -> Vec<AiFeedbackExample> {
        let d = self.data.read().await;
        d.ai_feedback_examples.clone()
    }

    pub async fn delete_ai_feedback_example_by_index(&self, idx: usize) -> bool {
        let removed = {
            let mut d = self.data.write().await;
            if idx < d.ai_feedback_examples.len() {
                d.ai_feedback_examples.remove(idx);
                true
            } else {
                false
            }
        };
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn clear_ai_feedback_examples(&self) {
        {
            let mut d = self.data.write().await;
            d.ai_feedback_examples.clear();
        }
        self.save().await;
    }

    /// Одноразовый сброс старой памяти ИИ: в ней были пометки вроде
    /// «Сука» / «педофил» / «Мефедрон» = нарушение, из-за которых модель
    /// начинала реагировать на отдельные слова. Новые примеры начнут
    /// накапливаться уже по текущим правилам.
    pub async fn migrate_ai_feedback_policy_v2(&self) -> bool {
        let changed = {
            let mut d = self.data.write().await;
            if d.ai_feedback_policy_version >= 2 {
                false
            } else {
                d.ai_feedback_policy_version = 2;
                d.ai_feedback_examples.clear();
                d.ai_confirmed_ok = 0;
                d.ai_false_positives = 0;
                true
            }
        };
        if changed {
            self.save().await;
        }
        changed
    }

    /// Запоминает пример владельца принудительно и не зависит от ai_auto_learn.
    pub async fn add_ai_feedback_example_forced(
        &self,
        text: String,
        is_violation: bool,
        note: String,
    ) {
        let clean = text.trim().to_string();
        if clean.is_empty() {
            return;
        }
        {
            let mut d = self.data.write().await;
            if is_violation {
                d.ai_confirmed_ok = d.ai_confirmed_ok.saturating_add(1);
            } else {
                d.ai_false_positives = d.ai_false_positives.saturating_add(1);
            }
            let limit = d.ai_memory_limit.clamp(15, 50);
            d.ai_feedback_examples.retain(|e| e.text != clean);
            d.ai_feedback_examples.push(AiFeedbackExample {
                text: clean,
                is_violation,
                note,
                added_at: chrono::Utc::now().timestamp(),
            });
            if d.ai_feedback_examples.len() > limit {
                let drop_count = d.ai_feedback_examples.len() - limit;
                d.ai_feedback_examples.drain(0..drop_count);
            }
        }
        self.save().await;
    }

    /// Создаёт дело для подтверждения владельцем. Повторный ИИ-детект того же
    /// сообщения не создаёт дубль, пока дело ещё живо.
    pub async fn create_severe_case(&self, case: SevereModerationCase) -> bool {
        let inserted = {
            let mut d = self.data.write().await;
            let exists = d
                .severe_cases
                .values()
                .any(|c| c.chat_id == case.chat_id && c.message_id == case.message_id);
            if exists {
                false
            } else {
                d.severe_cases.insert(case.id.clone(), case);
                true
            }
        };
        if inserted {
            self.save().await;
        }
        inserted
    }

    pub async fn get_severe_case(&self, case_id: &str) -> Option<SevereModerationCase> {
        let d = self.data.read().await;
        d.severe_cases.get(case_id).cloned()
    }

    /// true, если владелец уже отклонял точно такой же текст как «не нарушение».
    pub async fn is_rejected_severe_content(&self, text: &str) -> bool {
        let needle = text.trim().to_lowercase();
        if needle.is_empty() {
            return false;
        }
        let d = self.data.read().await;
        d.severe_cases.values().any(|c| {
            c.state == "rejected" && c.content.trim().to_lowercase() == needle
        })
    }

    pub async fn update_severe_case<F>(
        &self,
        case_id: &str,
        update: F,
    ) -> Option<SevereModerationCase>
    where
        F: FnOnce(&mut SevereModerationCase) + Send,
    {
        let updated = {
            let mut d = self.data.write().await;
            d.severe_cases.get_mut(case_id).map(|case| {
                update(case);
                case.clone()
            })
        };
        if updated.is_some() {
            self.save().await;
        }
        updated
    }

    /// Переводит pending → confirmed. Возвращает дело только первому нажавшему.
    pub async fn confirm_severe_case(
        &self,
        case_id: &str,
        admin_id: u64,
        log_channel_id: i64,
        log_message_id: i32,
    ) -> Option<SevereModerationCase> {
        let updated = {
            let mut d = self.data.write().await;
            d.severe_cases.get_mut(case_id).and_then(|case| {
                if case.state != "pending" {
                    return None;
                }
                case.state = "confirmed".to_string();
                case.confirmed_by = Some(admin_id);
                case.log_channel_id = Some(log_channel_id);
                case.log_message_id = Some(log_message_id);
                Some(case.clone())
            })
        };
        if updated.is_some() {
            self.save().await;
        }
        updated
    }

    pub async fn delete_severe_case(&self, case_id: &str) -> bool {
        let removed = {
            let mut d = self.data.write().await;
            d.severe_cases.remove(case_id).is_some()
        };
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn add_feedback_idea(&self, idea: FeedbackIdea) -> bool {
        let inserted = {
            let mut d = self.data.write().await;
            d.feedback_ideas.insert(idea.id.clone(), idea);
            true
        };
        if inserted {
            self.save().await;
        }
        inserted
    }

    pub async fn get_feedback_idea(&self, idea_id: &str) -> Option<FeedbackIdea> {
        let d = self.data.read().await;
        d.feedback_ideas.get(idea_id).cloned()
    }

    pub async fn set_feedback_idea_reply(
        &self,
        idea_id: &str,
        reply: &str,
    ) -> Option<FeedbackIdea> {
        let updated = {
            let mut d = self.data.write().await;
            d.feedback_ideas.get_mut(idea_id).map(|idea| {
                idea.reply = Some(reply.to_string());
                idea.replied_at = Some(chrono::Utc::now().timestamp());
                idea.clone()
            })
        };
        if updated.is_some() {
            self.save().await;
        }
        updated
    }

    pub async fn get_feedback_ideas(&self, limit: usize) -> Vec<FeedbackIdea> {
        let d = self.data.read().await;
        let mut ideas: Vec<FeedbackIdea> = d.feedback_ideas.values().cloned().collect();
        ideas.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        ideas.truncate(limit);
        ideas
    }

    pub async fn get_casino_currency(&self, user_id: u64) -> String {
        let d = self.data.read().await;
        d.casino_currency
            .get(&user_id)
            .cloned()
            .filter(|c| c == "coins" || c == "snowflakes")
            .unwrap_or_else(|| "coins".to_string())
    }

    pub async fn toggle_casino_currency(&self, user_id: u64) -> String {
        let next = {
            let mut d = self.data.write().await;
            let next = if d.casino_currency.get(&user_id).map(|c| c.as_str()) == Some("snowflakes") {
                "coins"
            } else {
                "snowflakes"
            };
            d.casino_currency.insert(user_id, next.to_string());
            next.to_string()
        };
        self.save().await;
        next
    }

    pub async fn get_crash_round(&self, chat_id: i64) -> Option<CrashRound> {
        let d = self.data.read().await;
        d.casino_crash_rounds.get(&chat_id).cloned()
    }

    pub async fn get_crash_rounds(&self) -> Vec<CrashRound> {
        let d = self.data.read().await;
        d.casino_crash_rounds.values().cloned().collect()
    }

    pub async fn save_crash_round(&self, round: CrashRound) {
        {
            let mut d = self.data.write().await;
            d.casino_crash_rounds.insert(round.chat_id, round);
        }
        self.save().await;
    }

    pub async fn remove_crash_round(&self, chat_id: i64, round_id: &str) -> bool {
        let removed = {
            let mut d = self.data.write().await;
            if d.casino_crash_rounds
                .get(&chat_id)
                .map(|r| r.id == round_id)
                .unwrap_or(false)
            {
                d.casino_crash_rounds.remove(&chat_id);
                true
            } else {
                false
            }
        };
        if removed {
            self.save().await;
        }
        removed
    }

    /// Ставит сообщение Апекса в очередь на удаление. Уже защищённые и уже
    /// запланированные сообщения не перезаписываются.
    pub async fn schedule_auto_delete(&self, chat_id: i64, message_id: i32, delete_at: i64) {
        let key = format!("{}:{}", chat_id, message_id);
        let changed = {
            let mut d = self.data.write().await;
            if d.auto_delete_protected.contains(&key) || d.auto_delete_at.contains_key(&key) {
                false
            } else {
                d.auto_delete_at.insert(key, delete_at);
                true
            }
        };
        if changed {
            self.save().await;
        }
    }

    pub async fn get_due_auto_deletes(&self, now: i64) -> Vec<(String, i64, i32)> {
        let d = self.data.read().await;
        let mut due: Vec<(String, i64, i32)> = d
            .auto_delete_at
            .iter()
            .filter(|(_, &delete_at)| delete_at <= now)
            .filter_map(|(key, _)| {
                let (chat, message) = key.split_once(':')?;
                Some((key.clone(), chat.parse::<i64>().ok()?, message.parse::<i32>().ok()?))
            })
            .collect();
        due.sort_by_key(|(_, chat, message)| (*chat, *message));
        due
    }

    pub async fn postpone_auto_delete(&self, key: &str, new_at: i64) -> bool {
        let changed = {
            let mut d = self.data.write().await;
            if let Some(time) = d.auto_delete_at.get_mut(key) {
                *time = new_at;
                true
            } else {
                false
            }
        };
        if changed {
            self.save().await;
        }
        changed
    }

    pub async fn remove_auto_delete(&self, key: &str) -> bool {
        let removed = {
            let mut d = self.data.write().await;
            d.auto_delete_at.remove(key).is_some()
        };
        if removed {
            self.save().await;
        }
        removed
    }

    /// Закреплённое сообщение никогда не удаляется автоудалятором.
    pub async fn protect_auto_delete_message(&self, chat_id: i64, message_id: i32) -> bool {
        let key = format!("{}:{}", chat_id, message_id);
        let changed = {
            let mut d = self.data.write().await;
            let added = d.auto_delete_protected.insert(key.clone());
            let removed = d.auto_delete_at.remove(&key).is_some();
            added || removed
        };
        if changed {
            self.save().await;
        }
        changed
    }

    pub async fn is_auto_delete_protected(&self, chat_id: i64, message_id: i32) -> bool {
        let d = self.data.read().await;
        d.auto_delete_protected
            .contains(&format!("{}:{}", chat_id, message_id))
    }

    /// Активные вопросы Гринча и Деда Мороза не удаляем до ответа/замены.
    pub async fn is_active_riddle_message(&self, chat_id: i64, message_id: i32) -> bool {
        let d = self.data.read().await;
        let grinch = d
            .grinch_active
            .get(&chat_id)
            .map(|r| r.message_id == message_id)
            .unwrap_or(false);
        let santa = d
            .active_santa_riddles
            .get(&chat_id)
            .map(|r| r.message_id == message_id)
            .unwrap_or(false);
        grinch || santa
    }

    pub async fn toggle_chat_double_judge(&self, chat_id: i64) -> bool {
        let val = {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.ai_double_judge = !c.ai_double_judge;
                c.ai_double_judge
            } else {
                false
            }
        };
        self.save().await;
        val
    }

    pub async fn toggle_chat_newbie_strict(&self, chat_id: i64) -> bool {
        let val = {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.ai_newbie_strict = !c.ai_newbie_strict;
                c.ai_newbie_strict
            } else {
                false
            }
        };
        self.save().await;
        val
    }

    pub async fn cycle_chat_ai_category(&self, chat_id: i64, cat: &str) -> String {
        let next_mode = |cur: &str| -> String {
            match cur {
                "normal" => "strict".to_string(),
                "strict" => "off".to_string(),
                _ => "normal".to_string(),
            }
        };
        let new_val = {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                let target = match cat {
                    "drugs" => &mut c.ai_cat_drugs,
                    "nazism" => &mut c.ai_cat_nazism,
                    "ads" => &mut c.ai_cat_ads,
                    "nsfw" => &mut c.ai_cat_nsfw,
                    _ => return "normal".to_string(),
                };
                *target = next_mode(target);
                target.clone()
            } else {
                "normal".to_string()
            }
        };
        self.save().await;
        new_val
    }

    pub async fn set_chat_ai_whitelist_words(&self, chat_id: i64, words: Vec<String>) {
        {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.custom_ai_whitelist_words = words;
            }
        }
        self.save().await;
    }

    pub async fn get_user_msg_count(&self, user_id: u64) -> u32 {
        let d = self.data.read().await;
        d.user_message_count.get(&user_id).copied().unwrap_or(0)
    }

    pub async fn set_chat_ai_faq(&self, chat_id: i64, faq: String) {
        {
            let mut d = self.data.write().await;
            if let Some(c) = d.chats.get_mut(&chat_id) {
                c.ai_faq = faq;
            }
        }
        self.save().await;
    }

    /// Automatically promotes a user to Trusted ("Проверенный") once they reach 300+ messages with 0 warns.
    pub async fn maybe_auto_trust_user(&self, user_id: u64, chat_id: i64) -> bool {
        let promoted = {
            let mut d = self.data.write().await;
            if d.trusted_users.contains(&user_id) || d.shield_users.contains(&user_id) || d.owners.contains(&user_id) {
                false
            } else {
                let msg_count = d.user_message_count.get(&user_id).copied().unwrap_or(0);
                let warn_key = format!("{}_{}", user_id, chat_id);
                let warns = d.warns.get(&warn_key).map(|w| w.count).unwrap_or(0);
                if msg_count >= 300 && warns == 0 {
                    d.trusted_users.insert(user_id);
                    true
                } else {
                    false
                }
            }
        };
        if promoted {
            self.save().await;
        }
        promoted
    }

    // ==========================================
    // GLOBAL HQ, TRUST SCORE & SELF-LEARNING AI
    // ==========================================

    pub async fn get_all_chat_ids(&self) -> Vec<i64> {
        let d = self.data.read().await;
        d.chats.keys().copied().collect()
    }

    pub async fn add_global_ban(&self, user_id: u64) {
        {
            let mut d = self.data.write().await;
            d.global_banned_users.insert(user_id);
        }
        self.save().await;
    }

    pub async fn remove_global_ban(&self, user_id: u64) -> bool {
        let removed = {
            let mut d = self.data.write().await;
            d.global_banned_users.remove(&user_id)
        };
        if removed {
            self.save().await;
        }
        removed
    }

    pub async fn is_global_banned(&self, user_id: u64) -> bool {
        let d = self.data.read().await;
        d.global_banned_users.contains(&user_id)
    }

    pub async fn get_global_banned_count(&self) -> usize {
        let d = self.data.read().await;
        d.global_banned_users.len()
    }

    /// Clones AI tuning, sensitivity, category modes, custom rules, whitelist words, FAQ, and modules
    /// from `source_chat_id` to all other managed chats.
    pub async fn clone_chat_settings_to_all(&self, source_chat_id: i64) -> usize {
        let updated = {
            let mut d = self.data.write().await;
            let Some(src) = d.chats.get(&source_chat_id).cloned() else {
                return 0;
            };
            let mut count = 0usize;
            for (cid, dst) in d.chats.iter_mut() {
                if *cid == source_chat_id {
                    continue;
                }
                dst.ai_enabled = src.ai_enabled;
                dst.ai_sensitivity = src.ai_sensitivity;
                dst.deobfuscate = src.deobfuscate;
                dst.voice_scan = src.voice_scan;
                dst.name_scan = src.name_scan;
                dst.anti_channel = src.anti_channel;
                dst.custom_ai_rules = src.custom_ai_rules.clone();
                dst.custom_ai_whitelist_words = src.custom_ai_whitelist_words.clone();
                dst.ai_cat_drugs = src.ai_cat_drugs.clone();
                dst.ai_cat_nazism = src.ai_cat_nazism.clone();
                dst.ai_cat_ads = src.ai_cat_ads.clone();
                dst.ai_cat_nsfw = src.ai_cat_nsfw.clone();
                dst.ai_double_judge = src.ai_double_judge;
                dst.ai_newbie_strict = src.ai_newbie_strict;
                dst.ai_faq = src.ai_faq.clone();
                count += 1;
            }
            count
        };
        if updated > 0 {
            self.save().await;
        }
        updated
    }

    /// Cross-chat Trust Score (0..=100) across the entire Apex chat network.
    pub async fn compute_trust_score(&self, user_id: u64, chat_id: i64) -> u8 {
        let d = self.data.read().await;
        if d.owners.contains(&user_id) || d.shield_users.contains(&user_id) {
            return 100;
        }
        if d.global_banned_users.contains(&user_id) {
            return 0;
        }
        let msgs = d.user_message_count.get(&user_id).copied().unwrap_or(0);
        let msg_bonus = ((msgs / 15).min(35)) as i32;
        let trusted_bonus = if d.trusted_users.contains(&user_id) { 15 } else { 0 };
        let vip_bonus = if d.vip_users.contains(&user_id) { 10 } else { 0 };
        let warn_key = format!("{}_{}", user_id, chat_id);
        let warns = d.warns.get(&warn_key).map(|w| w.count as i32).unwrap_or(0);
        let mute_key = format!("{}_{}", chat_id, user_id);
        let mute_penalty = if d.active_mutes.contains_key(&mute_key) { 15 } else { 0 };

        let score = 50 + msg_bonus + trusted_bonus + vip_bonus - (warns * 12) - mute_penalty;
        score.clamp(0, 100) as u8
    }

    pub async fn get_admin_audit_ranking(&self) -> Vec<(u64, u32, i64, Option<String>, Option<String>)> {
        let d = self.data.read().await;
        let mut out: Vec<_> = d
            .admin_audit_stats
            .iter()
            .map(|(&uid, &(cnt, ts))| {
                (
                    uid,
                    cnt,
                    ts,
                    d.user_usernames.get(&uid).cloned(),
                    d.user_first_names.get(&uid).cloned(),
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1));
        out
    }

    /// Tracks candidate slang words from false-positive feedback; returns `Some((word, hits))` when hits >= 3.
    pub async fn record_false_positive_words(&self, text: &str, existing_wl: &[String]) -> Option<(String, u32)> {
        let mut candidate: Option<(String, u32)> = None;
        {
            let mut d = self.data.write().await;
            let wl_low: HashSet<String> = existing_wl.iter().map(|w| w.trim().to_lowercase()).collect();
            for raw_tok in text.split(|c: char| !c.is_alphanumeric()) {
                let tok = raw_tok.trim().to_lowercase();
                if tok.chars().count() < 4 || tok.chars().count() > 24 || wl_low.contains(&tok) {
                    continue;
                }
                let entry = d.false_positive_word_hits.entry(tok.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
                if *entry >= 3 && (*entry % 3 == 0) {
                    candidate = Some((tok, *entry));
                    break;
                }
            }
        }
        if candidate.is_some() {
            self.save().await;
        }
        candidate
    }

    // ==========================================
    // 🎅 WINTER EVENT (DEC 1 - DEC 31)
    // ==========================================

    pub async fn get_winter_points(&self, user_id: u64) -> u32 {
        let d = self.data.read().await;
        d.winter_points.get(&user_id).copied().unwrap_or(0)
    }

    /// Начисляет снежинки (например, за адвент-календарь).
    pub async fn add_winter_points(&self, user_id: u64, amount: u32) -> u32 {
        let new_total = {
            let mut d = self.data.write().await;
            let entry = d.winter_points.entry(user_id).or_insert(0);
            *entry = entry.saturating_add(amount);
            *entry
        };
        self.save().await;
        new_total
    }

    pub async fn get_advent_claimed(&self, user_id: u64) -> Vec<u8> {
        let d = self.data.read().await;
        d.advent_claimed.get(&user_id).cloned().unwrap_or_default()
    }

    /// Атомарно отмечает окошко открытым. false — если оно уже было открыто.
    pub async fn claim_advent_day(&self, user_id: u64, day: u8) -> bool {
        let newly_claimed = {
            let mut d = self.data.write().await;
            let claimed = d.advent_claimed.entry(user_id).or_default();
            if claimed.contains(&day) {
                false
            } else {
                claimed.push(day);
                claimed.sort_unstable();
                true
            }
        };
        if newly_claimed {
            self.save().await;
        }
        newly_claimed
    }

    pub async fn is_advent_grand_claimed(&self, user_id: u64) -> bool {
        let d = self.data.read().await;
        d.advent_grand_claimed.contains(&user_id)
    }

    pub async fn claim_advent_grand(&self, user_id: u64) -> bool {
        let newly_claimed = {
            let mut d = self.data.write().await;
            d.advent_grand_claimed.insert(user_id)
        };
        if newly_claimed {
            self.save().await;
        }
        newly_claimed
    }

    /// Доступный остаток снежинок = заработано всего − потрачено в лавке.
    pub async fn get_snow_balance(&self, user_id: u64) -> u32 {
        let d = self.data.read().await;
        let earned = d.winter_points.get(&user_id).copied().unwrap_or(0);
        let spent = d.winter_spent.get(&user_id).copied().unwrap_or(0);
        earned.saturating_sub(spent)
    }

    /// Атомарно списывает снежинки. Возвращает новый баланс или None, если не хватает.
    pub async fn try_spend_snowflakes(&self, user_id: u64, amount: u32) -> Option<u32> {
        if amount == 0 {
            return None;
        }
        let new_balance = {
            let mut d = self.data.write().await;
            let earned = d.winter_points.get(&user_id).copied().unwrap_or(0);
            let spent = d.winter_spent.get(&user_id).copied().unwrap_or(0);
            if earned.saturating_sub(spent) < amount {
                return None;
            }
            let new_spent = spent.saturating_add(amount);
            d.winter_spent.insert(user_id, new_spent);
            earned.saturating_sub(new_spent)
        };
        self.save().await;
        Some(new_balance)
    }

    /// Возврат снежинок (например, если Telegram не дал снять мут).
    pub async fn refund_snowflakes(&self, user_id: u64, amount: u32) -> u32 {
        let new_balance = {
            let mut d = self.data.write().await;
            let spent = d.winter_spent.get(&user_id).copied().unwrap_or(0);
            let new_spent = spent.saturating_sub(amount);
            if new_spent == 0 {
                d.winter_spent.remove(&user_id);
            } else {
                d.winter_spent.insert(user_id, new_spent);
            }
            let earned = d.winter_points.get(&user_id).copied().unwrap_or(0);
            earned.saturating_sub(new_spent)
        };
        self.save().await;
        new_balance
    }

    pub async fn get_snow_titles(&self, user_id: u64) -> Vec<String> {
        let d = self.data.read().await;
        d.snow_titles.get(&user_id).cloned().unwrap_or_default()
    }

    pub async fn get_snow_active_title(&self, user_id: u64) -> Option<String> {
        let d = self.data.read().await;
        d.snow_active_title.get(&user_id).cloned()
    }

    pub async fn grant_snow_title(&self, user_id: u64, key: &str) {
        {
            let mut d = self.data.write().await;
            let owned = d.snow_titles.entry(user_id).or_default();
            if !owned.iter().any(|existing| existing == key) {
                owned.push(key.to_string());
            }
            d.snow_active_title.insert(user_id, key.to_string());
        }
        self.save().await;
    }

    /// Надеть купленный титул или снять активный (`None`). Возвращает false,
    /// если титул не куплен.
    pub async fn set_snow_active_title(&self, user_id: u64, key: Option<&str>) -> bool {
        let changed = {
            let mut d = self.data.write().await;
            match key {
                Some(title_key) => {
                    let owned = d
                        .snow_titles
                        .get(&user_id)
                        .map(|v| v.iter().any(|existing| existing == title_key))
                        .unwrap_or(false);
                    if owned {
                        d.snow_active_title.insert(user_id, title_key.to_string());
                        true
                    } else {
                        false
                    }
                }
                None => d.snow_active_title.remove(&user_id).is_some(),
            }
        };
        if changed {
            self.save().await;
        }
        changed
    }

    pub async fn get_winter_leaderboard(&self, limit: usize) -> Vec<(u64, u32, Option<String>, Option<String>)> {
        let d = self.data.read().await;
        let mut out: Vec<_> = d
            .winter_points
            .iter()
            .filter(|(_, &pts)| pts > 0)
            .map(|(&uid, &pts)| {
                (
                    uid,
                    pts,
                    d.user_usernames.get(&uid).cloned(),
                    d.user_first_names.get(&uid).cloned(),
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1));
        out.truncate(limit);
        out
    }

    pub async fn should_trigger_winter_event(&self, chat_id: i64, now: i64, interval_secs: i64) -> bool {
        let d = self.data.read().await;
        let last = d.winter_last_raid_ts.get(&chat_id).copied().unwrap_or(0);
        now - last >= interval_secs
    }

    pub async fn mark_winter_event_triggered(&self, chat_id: i64, now: i64) {
        {
            let mut d = self.data.write().await;
            d.winter_last_raid_ts.insert(chat_id, now);
        }
        self.save().await;
    }

    pub async fn get_active_santa_riddle(&self, chat_id: i64) -> Option<ActiveSantaRiddle> {
        let d = self.data.read().await;
        d.active_santa_riddles.get(&chat_id).cloned()
    }

    pub async fn set_active_santa_riddle(&self, chat_id: i64, riddle: ActiveSantaRiddle) {
        {
            let mut d = self.data.write().await;
            d.active_santa_riddles.insert(chat_id, riddle);
        }
        self.save().await;
    }

    pub async fn try_solve_santa_riddle(&self, chat_id: i64, user_id: u64, text: &str) -> Option<(u32, i64, String, i32)> {
        let norm = text.trim().to_lowercase();
        if norm.is_empty() || norm.chars().count() > 64 {
            return None;
        }
        let result = {
            let mut d = self.data.write().await;
            let expired = d
                .active_santa_riddles
                .get(&chat_id)
                .map(|r| chrono::Utc::now().timestamp() - r.created_at > 1800)
                .unwrap_or(false);
            if expired {
                d.active_santa_riddles.remove(&chat_id);
                return None;
            }
            let matched = d.active_santa_riddles.get(&chat_id).and_then(|r| {
                r.answers.iter().find(|ans| {
                    let a = ans.to_lowercase();
                    norm == a || norm.split_whitespace().any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) == a)
                }).cloned()
            });
            if let Some(matched_ans) = matched {
                if let Some(r) = d.active_santa_riddles.remove(&chat_id) {
                    let pts_entry = d.winter_points.entry(user_id).or_insert(0);
                    *pts_entry = pts_entry.saturating_add(r.reward_points);
                    let cur_bal = d.balances.get(&user_id).copied().unwrap_or(100);
                    d.balances.insert(user_id, cur_bal + r.reward_coins);
                    Some((r.reward_points, r.reward_coins, matched_ans, r.message_id))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if result.is_some() {
            self.save().await;
        }
        result
    }

    pub async fn create_santa_gift(&self, gift_id: String, chat_id: i64, reward_coins: i64, reward_points: u32, max_claims: usize) {
        {
            let mut d = self.data.write().await;
            d.active_santa_gifts.insert(
                gift_id,
                SantaGiftDrop {
                    chat_id,
                    reward_coins,
                    reward_points,
                    max_claims,
                    claimed_by: HashSet::new(),
                },
            );
        }
        self.save().await;
    }

    pub async fn claim_santa_gift(&self, gift_id: &str, user_id: u64) -> Result<(i64, u32, usize, usize), &'static str> {
        let res = {
            let mut d = self.data.write().await;
            let (coins, pts, cnt, max_c) = match d.active_santa_gifts.get_mut(gift_id) {
                Some(g) => {
                    if g.claimed_by.contains(&user_id) {
                        return Err("already");
                    }
                    if g.claimed_by.len() >= g.max_claims {
                        return Err("exhausted");
                    }
                    g.claimed_by.insert(user_id);
                    (g.reward_coins, g.reward_points, g.claimed_by.len(), g.max_claims)
                }
                None => return Err("expired"),
            };
            let pts_entry = d.winter_points.entry(user_id).or_insert(0);
            *pts_entry = pts_entry.saturating_add(pts);
            let cur_bal = d.balances.get(&user_id).copied().unwrap_or(100);
            d.balances.insert(user_id, cur_bal + coins);
            if cnt >= max_c {
                d.active_santa_gifts.remove(gift_id);
            }
            Ok((coins, pts, cnt, max_c))
        };
        if res.is_ok() {
            self.save().await;
        }
        res
    }

    pub async fn claim_winter_finale(&self, chat_id: i64) -> bool {
        let inserted = {
            let mut d = self.data.write().await;
            d.winter_finale_sent.insert(chat_id)
        };
        if inserted {
            self.save().await;
        }
        inserted
    }

    // ==========================================
    // 🎄 GRINCH EVENT (DEC 23 - DEC 31, 2026)
    // ==========================================

    /// Выдаёт случайную загадку, которую этот чат ещё не получал.
    /// Когда все 300 использованы, мешок начинается заново.
    pub async fn allocate_grinch_riddle(&self, chat_id: i64, total: u32) -> Option<u32> {
        use rand::seq::SliceRandom;
        let riddle_id = {
            let mut d = self.data.write().await;
            let used = d.grinch_used.entry(chat_id).or_default();
            if used.len() >= total as usize {
                used.clear();
            }
            let candidates: Vec<u32> = (1..=total).filter(|id| !used.contains(id)).collect();
            let chosen = *candidates.choose(&mut rand::thread_rng())?;
            used.push(chosen);
            chosen
        };
        self.save().await;
        Some(riddle_id)
    }

    /// Выбирает случайную загадку только из заданного списка (например, уровня 5/6).
    /// Если все загадки этого уровня уже выдавались, сбрасывает только их отметки.
    pub async fn allocate_grinch_riddle_from(&self, chat_id: i64, allowed: &[u32]) -> Option<u32> {
        use rand::seq::SliceRandom;
        if allowed.is_empty() {
            return None;
        }
        let riddle_id = {
            let mut d = self.data.write().await;
            let used = d.grinch_used.entry(chat_id).or_default();
            let mut candidates: Vec<u32> = allowed
                .iter()
                .copied()
                .filter(|id| !used.contains(id))
                .collect();
            if candidates.is_empty() {
                used.retain(|id| !allowed.contains(id));
                candidates = allowed.to_vec();
            }
            let chosen = *candidates.choose(&mut rand::thread_rng())?;
            used.push(chosen);
            chosen
        };
        self.save().await;
        Some(riddle_id)
    }

    pub async fn get_grinch_riddle(&self, chat_id: i64) -> Option<GrinchRiddleState> {
        let d = self.data.read().await;
        d.grinch_active.get(&chat_id).cloned()
    }

    pub async fn set_grinch_riddle(&self, chat_id: i64, state: GrinchRiddleState, posted_at: i64) {
        {
            let mut d = self.data.write().await;
            d.grinch_active.insert(chat_id, state);
            d.grinch_last_post.insert(chat_id, posted_at);
        }
        self.save().await;
    }

    pub async fn get_grinch_last_post_ts(&self, chat_id: i64) -> i64 {
        let d = self.data.read().await;
        d.grinch_last_post.get(&chat_id).copied().unwrap_or(0)
    }

    pub async fn get_grinch_solved_at(&self, chat_id: i64) -> i64 {
        let d = self.data.read().await;
        d.grinch_solved_at.get(&chat_id).copied().unwrap_or(0)
    }

    pub async fn reset_grinch_solved_at(&self, chat_id: i64) {
        let changed = {
            let mut d = self.data.write().await;
            d.grinch_solved_at.remove(&chat_id).is_some()
        };
        if changed {
            self.save().await;
        }
    }

    pub async fn get_grinch_issued_count(&self, chat_id: i64) -> usize {
        let d = self.data.read().await;
        d.grinch_used.get(&chat_id).map(|v| v.len()).unwrap_or(0)
    }

    pub async fn get_grinch_solved_count(&self, user_id: u64) -> u32 {
        let d = self.data.read().await;
        d.grinch_solved.get(&user_id).copied().unwrap_or(0)
    }

    pub async fn get_grinch_leaderboard(
        &self,
        limit: usize,
    ) -> Vec<(u64, u32, Option<String>, Option<String>)> {
        let d = self.data.read().await;
        let mut out: Vec<_> = d
            .grinch_solved
            .iter()
            .filter(|(_, &solved)| solved > 0)
            .map(|(&uid, &solved)| {
                (
                    uid,
                    solved,
                    d.user_usernames.get(&uid).cloned(),
                    d.user_first_names.get(&uid).cloned(),
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out.truncate(limit);
        out
    }

    /// Проверяет ответ на активную загадку чата. При успехе начисляет награду
    /// и снимает загадку с игрового стола. Работает только внутри окна ивента.
    pub async fn try_solve_grinch_riddle(
        &self,
        chat_id: i64,
        user_id: u64,
        text: &str,
    ) -> Option<GrinchSolveResult> {
        let now = chrono::Utc::now().timestamp();
        if text.trim().is_empty() {
            return None;
        }

        let result = {
            let mut d = self.data.write().await;
            let active = d.grinch_active.get(&chat_id).cloned()?;
            if !crate::grinch::is_running_at(now) && !active.forced {
                return None;
            }
            let riddle = crate::grinch::riddle(active.riddle_id)?;
            if !crate::grinch::check_answer(active.riddle_id, text) {
                return None;
            }

            let (reward_points, reward_coins) = crate::grinch::reward_for(riddle.level);
            d.grinch_active.remove(&chat_id);
            d.grinch_solved_at.insert(chat_id, now);

            let player_solved = {
                let entry = d.grinch_solved.entry(user_id).or_insert(0);
                *entry = entry.saturating_add(1);
                *entry
            };

            let pts = d.winter_points.entry(user_id).or_insert(0);
            *pts = pts.saturating_add(reward_points);

            let balance = d.balances.get(&user_id).copied().unwrap_or(100);
            d.balances.insert(user_id, balance + reward_coins);

            GrinchSolveResult {
                riddle_id: active.riddle_id,
                correct_answer: riddle.a.first().cloned().unwrap_or_default(),
                reward_points,
                reward_coins,
                message_id: active.message_id,
                player_solved,
            }
        };
        self.save().await;
        Some(result)
    }

    pub async fn is_grinch_announced(&self, chat_id: i64) -> bool {
        let d = self.data.read().await;
        d.grinch_announced.contains(&chat_id)
    }

    pub async fn mark_grinch_announced(&self, chat_id: i64) {
        {
            let mut d = self.data.write().await;
            d.grinch_announced.insert(chat_id);
        }
        self.save().await;
    }

    pub async fn is_grinch_amnesty_done(&self) -> bool {
        let d = self.data.read().await;
        d.grinch_amnesty_2027_done
    }

    /// Одноразовая новогодняя амнистия 1 января 2027.
    /// Обнуляет варны и временные ограничения, но НЕ трогает баны
    /// (`global_banned_users` и баны в Telegram остаются как есть).
    pub async fn grant_new_year_amnesty_2027(&self) -> AmnestyStats {
        let now = chrono::Utc::now().timestamp();
        let mut d = self.data.write().await;
        let stats = AmnestyStats {
            warned_users_cleared: d.warns.len(),
            warns_cleared: d.warns.values().map(|w| w.count as usize).sum(),
            mutes_cleared: d
                .active_mutes
                .values()
                .filter(|(_, until)| *until == 0 || *until > now)
                .count(),
            restrictions_cleared: d.active_mutes.len()
                + d.clown_mode.len()
                + d.polite_mode.len()
                + d.voice_ban.len()
                + d.sticker_ban.len(),
        };
        d.warns.clear();
        d.active_mutes.clear();
        d.clown_mode.clear();
        d.polite_mode.clear();
        d.voice_ban.clear();
        d.sticker_ban.clear();
        d.grinch_active.clear();
        d.grinch_amnesty_2027_done = true;
        drop(d);
        self.save().await;
        stats
    }
}
