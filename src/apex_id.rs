//! 🪪 Apex ID — админ-досье и управление любым пользователем.
//!
//! Администратор открывает карточку по числовому ID или `@username`
//! (`/id`, `/apexid`, `/досье`, `/whois`), даже если пользователя нет в базе
//! или он не состоит в чате. Карточка показывает активность, экономику,
//! статусы и контекст выбранного чата, а inline-кнопки позволяют выдавать
//! монеты/снежинки/титулы, менять доверие/VIP, выдавать варны, мут и бан.
//!
//! Безопасность:
//! * все команды и колбэки проверяют права администратора (владелец/админ
//!   бота в ЛС, админ чата в группе или админ целевого чата);
//! * кнопки подписаны stateless-снимком состояния (`action_sig`): после
//!   изменения данных старые кнопки считаются устаревшими и лишь обновляют
//!   карточку, что защищает от случайного двойного нажатия;
//! * разрушительные действия (бан в чате и глобал-бан) требуют подтверждения;
//! * все исходящие сообщения уходят через `send_message_auto`, динамический
//!   HTML экранируется, а блокировка `db.data` никогда не удерживается
//!   поверх Telegram-запросов.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::{Database, PendingAction};
use crate::handlers::group::{is_group_admin_or_owner, is_owner_check};
use crate::logger::html_escape;
use crate::snowshop;
use chrono::{DateTime, Local, Utc};
use std::sync::LazyLock;
use teloxide::prelude::*;
use teloxide::types::{
    CallbackQuery, ChatId, ChatMemberKind, ChatPermissions, InlineKeyboardButton,
    InlineKeyboardMarkup, Message, ParseMode, Recipient, UserId,
};

// ============================================================
// Константы и ограничения
// ============================================================

/// Практический предел Telegram-идентификаторов. Нужен, чтобы callback-данные
/// гарантированно помещались в лимит Telegram (1–64 байта) даже с подписью.
const USER_ID_MAX: u64 = 9_999_999_999_999;
const CHAT_ID_MAX: i64 = 9_999_999_999_999;

/// Длина hex-подписи состояния в callback-данных.
const SIG_LEN: usize = 12;
/// Служебное имя действия для подписи кнопки «Титулы».
const TITLES_ACTION: &str = "titles";

const COIN_OPS: [(&str, i64); 5] = [
    ("cp100", 100),
    ("cp500", 500),
    ("cp1000", 1000),
    ("cm100", -100),
    ("cm500", -500),
];

const SNOW_OPS: [(&str, u32); 3] = [("sp10", 10), ("sp50", 50), ("sp100", 100)];

const MUTE_OPS: [(&str, i64, &str); 4] = [
    ("m1h", 3600, "1 час"),
    ("m24h", 86_400, "24 часа"),
    ("m7d", 604_800, "7 дней"),
    ("m30d", 2_592_000, "30 дней"),
];

/// Один общий шлюз для мутирующих действий. Подпись состояния защищает от
/// повторного клика по уже изменённым данным, а шлюз закрывает гонку, когда
/// два клика приходят одновременно и оба успевают прочитать старое состояние.
static ACTION_GATE: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::const_new(()));

fn member_permissions() -> ChatPermissions {
    ChatPermissions::SEND_MESSAGES
        | ChatPermissions::SEND_MEDIA_MESSAGES
        | ChatPermissions::SEND_OTHER_MESSAGES
        | ChatPermissions::ADD_WEB_PAGE_PREVIEWS
}

// ============================================================
// Разбор команды и целей
// ============================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum TargetRef {
    Id(u64),
    Username(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandArgs {
    target: Option<TargetRef>,
    chat_id: Option<i64>,
}

/// Возвращает остаток после команды, если текст — одна из команд Apex ID.
/// `@botname` у команды отбрасывается.
fn command_rest(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next()?;
    if !head.starts_with('/') {
        return None;
    }
    let cmd = head.split('@').next().unwrap_or(head).to_lowercase();
    if matches!(cmd.as_str(), "/id" | "/apexid" | "/досье" | "/whois") {
        Some(parts.next().unwrap_or("").trim())
    } else {
        None
    }
}

/// `None` — это не наша команда; `Some(Err(..))` — наша, но с ошибкой ввода.
fn parse_command(text: &str) -> Option<Result<CommandArgs, String>> {
    let rest = command_rest(text)?;
    Some(parse_command_args(rest))
}

fn parse_command_args(rest: &str) -> Result<CommandArgs, String> {
    let mut tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(CommandArgs {
            target: None,
            chat_id: None,
        });
    }

    // Админы часто копируют ID как «ID 123456» — поддерживаем и такой вид.
    if tokens[0].eq_ignore_ascii_case("id") {
        tokens.remove(0);
        if tokens.is_empty() {
            return Err("Укажи числовой ID или @username.".to_string());
        }
    }

    let target = parse_target_ref(tokens[0])?;
    let chat_id = match tokens.get(1) {
        Some(tok) => Some(parse_chat_id_token(tok)?),
        None => None,
    };
    if tokens.len() > 2 {
        return Err("Слишком много аргументов. Формат: /id <ID | @username> [chat_id].".to_string());
    }

    Ok(CommandArgs {
        target: Some(target),
        chat_id,
    })
}

fn parse_user_id_digits(digits: &str) -> Result<u64, String> {
    let uid: u64 = digits
        .parse()
        .map_err(|_| "Некорректный числовой ID пользователя.".to_string())?;
    if uid == 0 {
        return Err("ID пользователя должен быть больше нуля.".to_string());
    }
    if uid > USER_ID_MAX {
        return Err("Слишком большой ID пользователя.".to_string());
    }
    Ok(uid)
}

fn parse_chat_id_token(token: &str) -> Result<i64, String> {
    let cid: i64 = token
        .parse()
        .map_err(|_| "Чат_ID должен быть числом, например -1001234567890.".to_string())?;
    if cid == 0 {
        return Err("Чат_ID не может быть 0.".to_string());
    }
    if cid.unsigned_abs() > CHAT_ID_MAX as u64 {
        return Err("Слишком большой Чат_ID.".to_string());
    }
    Ok(cid)
}

fn parse_username_ref(name: &str) -> Result<TargetRef, String> {
    let clean = name.trim().trim_start_matches('@');
    let len = clean.chars().count();
    let valid = (5..=32).contains(&len)
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err("Неверный username или ID. Пример: 123456789 или @username.".to_string());
    }
    Ok(TargetRef::Username(clean.to_ascii_lowercase()))
}

/// Числовой ID, `@username`, голый username, `id123`, ссылка `t.me/username`.
fn parse_target_ref(raw: &str) -> Result<TargetRef, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Укажи числовой ID или @username.".to_string());
    }

    let lower = raw.to_ascii_lowercase();
    let link_like = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("t.me/")
        || lower.contains("t.me/")
        || lower.contains("telegram.me/");
    if link_like {
        let tail = raw.rsplit('/').next().unwrap_or("");
        let name = tail
            .split(|c| c == '?' || c == '#')
            .next()
            .unwrap_or("");
        return parse_username_ref(name);
    }

    if raw.chars().all(|c| c.is_ascii_digit()) {
        return parse_user_id_digits(raw).map(TargetRef::Id);
    }
    if let Some(rest) = lower.strip_prefix("id") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return parse_user_id_digits(rest).map(TargetRef::Id);
        }
    }

    parse_username_ref(raw)
}

/// Ввод цели после кнопки «Apex ID» в ЛС: только ID или @username.
fn parse_pending_input(text: &str) -> Result<TargetRef, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Отправь ID или @username текстом.".to_string());
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    match tokens.as_slice() {
        [one] => parse_target_ref(one),
        [id_kw, value] if id_kw.eq_ignore_ascii_case("id") => parse_target_ref(value),
        _ => Err("Отправь только ID или @username (без лишних слов).".to_string()),
    }
}

// ============================================================
// Разбор callback-данных
// ============================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionRef {
    chat_id: Option<i64>,
    user_id: u64,
    op: String,
    sig: String,
}

fn parse_cid_token(token: &str) -> Option<Option<i64>> {
    let cid: i64 = token.parse().ok()?;
    if cid == 0 {
        Some(None)
    } else if cid.unsigned_abs() <= CHAT_ID_MAX as u64 {
        Some(Some(cid))
    } else {
        None
    }
}

fn parse_cb_uid(token: &str) -> Option<u64> {
    let uid: u64 = token.parse().ok()?;
    if uid == 0 || uid > USER_ID_MAX {
        None
    } else {
        Some(uid)
    }
}

fn parse_cb_sig(token: &str) -> Option<String> {
    if token.len() == SIG_LEN && token.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

/// `{chat}_{uid}_{op}_{sig}`.
fn parse_action_ref(rest: &str) -> Option<ActionRef> {
    let parts: Vec<&str> = rest.splitn(4, '_').collect();
    if parts.len() != 4 {
        return None;
    }
    let chat_id = parse_cid_token(parts[0])?;
    let user_id = parse_cb_uid(parts[1])?;
    let op = parts[2];
    if op.is_empty()
        || op.len() > 16
        || !op.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    let sig = parse_cb_sig(parts[3])?;
    Some(ActionRef {
        chat_id,
        user_id,
        op: op.to_string(),
        sig,
    })
}

/// `apexid_t_{chat}_{uid}_{sig}`.
fn parse_picker_ref(rest: &str) -> Option<(Option<i64>, u64, String)> {
    let parts: Vec<&str> = rest.splitn(3, '_').collect();
    if parts.len() != 3 {
        return None;
    }
    let cid = parse_cid_token(parts[0])?;
    let uid = parse_cb_uid(parts[1])?;
    let sig = parse_cb_sig(parts[2])?;
    Some((cid, uid, sig))
}

/// `apexid_r_{chat}_{uid}`.
fn parse_refresh_ref(rest: &str) -> Option<(Option<i64>, u64)> {
    let (cid_s, uid_s) = rest.split_once('_')?;
    let cid = parse_cid_token(cid_s)?;
    let uid = parse_cb_uid(uid_s)?;
    Some((cid, uid))
}

fn parse_open_ref(rest: &str) -> Option<i64> {
    let cid: i64 = rest.parse().ok()?;
    if cid == 0 || cid.unsigned_abs() > CHAT_ID_MAX as u64 {
        None
    } else {
        Some(cid)
    }
}

// ============================================================
// Снимок состояния, подпись и карточка
// ============================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    user_id: u64,
    chat_id: i64,
    messages: u32,
    coins: i64,
    snow_earned: u32,
    snow_spent: u32,
    warns: u32,
    mute_until: Option<i64>,
    active_title: Option<String>,
    owned_titles: Vec<String>,
    trusted: bool,
    vip: bool,
    shield: bool,
    global_banned: bool,
    is_owner: bool,
    is_admin: bool,
    roles: Vec<String>,
    first_seen: i64,
    last_seen: i64,
    reputation: i64,
    holy_until: Option<i64>,
    clown_until: Option<i64>,
    polite_until: Option<i64>,
    voice_ban_until: Option<i64>,
    sticker_ban_until: Option<i64>,
    snow_shield_until: Option<i64>,
    rank: Option<crate::profile::RankInfo>,
    managed_chat_title: Option<String>,
}

#[derive(Debug, Clone)]
struct ResolvedUser {
    user_id: u64,
    display_name: String,
    username: Option<String>,
}

/// Всё, что нужно для отрисовки карточки. `now` фиксируется один раз, чтобы
/// статусы и подпись были согласованы внутри одного рендера.
#[derive(Debug, Clone)]
struct CardView {
    snapshot: Snapshot,
    display_name: String,
    username: Option<String>,
    chat_title: String,
    trust_score: u8,
    now: i64,
}

/// Короткий FNV-1a: подпись не является средством аутентификации (все действия
/// всё равно проверяют права), она лишь делает кнопку привязанной к снимку.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn action_sig(snapshot: &Snapshot, chat_id: Option<i64>, user_id: u64, action: &str) -> String {
    let mut payload = String::from("apexid-v1");
    payload.push_str(&format!("|c={}", chat_id.unwrap_or(0)));
    payload.push_str(&format!("|u={}", user_id));
    payload.push_str(&format!("|a={}", action));
    payload.push_str(&format!("|coin={}", snapshot.coins));
    payload.push_str(&format!("|se={}", snapshot.snow_earned));
    payload.push_str(&format!("|ss={}", snapshot.snow_spent));
    payload.push_str(&format!("|w={}", snapshot.warns));
    match snapshot.mute_until {
        Some(v) => payload.push_str(&format!("|m={}", v)),
        None => payload.push_str("|m=-"),
    }
    payload.push_str(&format!(
        "|at={}",
        snapshot.active_title.as_deref().unwrap_or("-")
    ));
    payload.push_str(&format!("|ot={}", snapshot.owned_titles.join(",")));
    payload.push_str(&format!(
        "|t={}|v={}|sh={}|gb={}|ow={}",
        snapshot.trusted as u8,
        snapshot.vip as u8,
        snapshot.shield as u8,
        snapshot.global_banned as u8,
        snapshot.is_owner as u8
    ));
    payload.push_str(&format!("|sc={}", snapshot.chat_id));
    format!(
        "{:012x}",
        fnv1a64(payload.as_bytes()) & 0x0000_ffff_ffff_ffff
    )
}

async fn load_snapshot(
    db: &Database,
    cfg: &Config,
    user_id: u64,
    chat_id: Option<i64>,
) -> Snapshot {
    let data = db.data.read().await;
    let cid = chat_id.unwrap_or(0);
    let warn_key = format!("{}_{}", user_id, cid);
    let mute_key = format!("{}_{}", cid, user_id);

    let is_owner = data.owners.contains(&user_id)
        || crate::db::DEFAULT_OWNERS.contains(&user_id)
        || cfg.owners.contains(&user_id);
    let is_admin = data.admins.contains_key(&user_id) || is_owner;

    let mut owned_titles = data.snow_titles.get(&user_id).cloned().unwrap_or_default();
    owned_titles.sort();

    Snapshot {
        user_id,
        chat_id: cid,
        messages: data.user_message_count.get(&user_id).copied().unwrap_or(0),
        coins: data.balances.get(&user_id).copied().unwrap_or(100),
        snow_earned: data.winter_points.get(&user_id).copied().unwrap_or(0),
        snow_spent: data.winter_spent.get(&user_id).copied().unwrap_or(0),
        warns: if cid != 0 {
            data.warns.get(&warn_key).map(|w| w.count).unwrap_or(0)
        } else {
            0
        },
        mute_until: if cid != 0 {
            data.active_mutes.get(&mute_key).map(|(_, until)| *until)
        } else {
            None
        },
        active_title: data.snow_active_title.get(&user_id).cloned(),
        owned_titles,
        trusted: data.trusted_users.contains(&user_id),
        vip: data.vip_users.contains(&user_id),
        shield: data.shield_users.contains(&user_id),
        global_banned: data.global_banned_users.contains(&user_id),
        is_owner,
        is_admin,
        roles: data.admin_roles.get(&user_id).cloned().unwrap_or_default(),
        first_seen: data.user_first_seen.get(&user_id).copied().unwrap_or(0),
        last_seen: data.user_last_seen.get(&user_id).copied().unwrap_or(0),
        reputation: data.reputation.get(&user_id).copied().unwrap_or(0),
        holy_until: data.holy_immunity.get(&user_id).copied(),
        clown_until: data.clown_mode.get(&user_id).copied(),
        polite_until: data.polite_mode.get(&user_id).copied(),
        voice_ban_until: data.voice_ban.get(&user_id).copied(),
        sticker_ban_until: data.sticker_ban.get(&user_id).copied(),
        snow_shield_until: data.snow_shield_until.get(&user_id).copied(),
        rank: crate::profile::rank_for_user(&data.user_message_count, user_id),
        managed_chat_title: data.chats.get(&cid).map(|c| c.title.clone()),
    }
}

fn title_text(key: &str) -> String {
    match snowshop::title_label(key) {
        Some(label) => label.to_string(),
        None => key.to_string(),
    }
}

fn title_label_escaped(key: &str) -> String {
    html_escape(&title_text(key))
}

/// Группировка разрядов пробелами: 1200 → «1 200».
fn fmt_int(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    if n < 0 {
        format!("-{}", out)
    } else {
        out
    }
}

fn fmt_signed(n: i64) -> String {
    if n > 0 {
        format!("+{}", fmt_int(n))
    } else {
        fmt_int(n)
    }
}

/// Локальное время в формате `ДД.ММ.ГГГГ ЧЧ:ММ`; `0` — «нет данных».
fn fmt_ts(ts: i64) -> String {
    if ts <= 0 {
        return "—".to_string();
    }
    match DateTime::<Utc>::from_timestamp(ts, 0) {
        Some(dt) => dt
            .with_timezone(&Local)
            .format("%d.%m.%Y %H:%M")
            .to_string(),
        None => "—".to_string(),
    }
}

fn escape_display_name(name: &str) -> String {
    let clean = name.trim();
    if clean.is_empty() {
        "без имени".to_string()
    } else {
        html_escape(clean)
    }
}

fn render_card(view: &CardView) -> String {
    let s = &view.snapshot;
    let now = view.now;
    let name = escape_display_name(&view.display_name);
    let username = view
        .username
        .as_deref()
        .map(|u| u.trim().trim_start_matches('@'))
        .filter(|u| !u.is_empty());
    let username_line = match username {
        Some(u) => format!("🔗 @{}", html_escape(u)),
        None => "🔗 <i>без username</i>".to_string(),
    };

    let mut out = String::new();
    out.push_str("🪪 <b>APEX ID</b> · админ-досье\n");
    out.push_str("━━━━━━━━━━━━━━━━━━━━━━\n");
    out.push_str(&format!(
        "👤 <a href=\"tg://user?id={}\">{}</a>\n",
        s.user_id, name
    ));
    out.push_str(&format!("{} · 🆔 <code>{}</code>\n", username_line, s.user_id));

    // ── Статусы ──────────────────────────────────────────────
    let mut badges: Vec<&str> = Vec::new();
    if s.is_owner {
        badges.push("👑 Владелец");
    }
    if s.is_admin && !s.is_owner {
        badges.push("🛠 Админ бота");
    }
    if s.shield {
        badges.push("🛡 Shield");
    }
    if s.trusted {
        badges.push("🤝 Доверенный");
    }
    if s.vip {
        badges.push("⭐ VIP");
    }
    let badges_line = if badges.is_empty() {
        "👤 Обычный участник".to_string()
    } else {
        badges.join(" · ")
    };

    let roles: Vec<String> = s
        .roles
        .iter()
        .filter(|r| !r.trim().is_empty() && !r.eq_ignore_ascii_case("owner"))
        .map(|r| html_escape(r.trim()))
        .collect();

    out.push_str("\n🛡 <b>Статусы</b>\n");
    out.push_str(&format!("• {}\n", badges_line));
    if !roles.is_empty() {
        out.push_str(&format!("• 🎭 Роли: {}\n", roles.join(", ")));
    }
    out.push_str(&format!("• Trust score: <b>{}/100</b>\n", view.trust_score));
    out.push_str(&format!(
        "• 🌐 Глобал-бан: <b>{}</b>\n",
        if s.global_banned { "да" } else { "нет" }
    ));

    let mut modes: Vec<String> = Vec::new();
    if let Some(ts) = s.clown_until {
        if ts > now {
            modes.push(format!("🤡 Клоун-мод до {}", fmt_ts(ts)));
        }
    }
    if let Some(ts) = s.polite_until {
        if ts > now {
            modes.push(format!("🎩 Дворянин до {}", fmt_ts(ts)));
        }
    }
    if let Some(ts) = s.voice_ban_until {
        if ts > now {
            modes.push(format!("🔇 Войс-бан до {}", fmt_ts(ts)));
        }
    }
    if let Some(ts) = s.sticker_ban_until {
        if ts > now {
            modes.push(format!("🏷 Стикер-бан до {}", fmt_ts(ts)));
        }
    }
    if let Some(ts) = s.snow_shield_until {
        if ts > now {
            modes.push(format!("❄️ Снежный щит до {}", fmt_ts(ts)));
        }
    }
    if !s.is_owner {
        if let Some(ts) = s.holy_until {
            if ts <= 0 {
                modes.push("👑 Неприкасаемый (навсегда)".to_string());
            } else if ts > now {
                modes.push(format!("👑 Неприкасаемый до {}", fmt_ts(ts)));
            }
        }
    }
    if !modes.is_empty() {
        out.push_str(&format!("• ✨ {}\n", modes.join(" · ")));
    }

    // ── Активность ───────────────────────────────────────────
    let act = crate::profile::activity_info(s.messages);
    let bar = crate::profile::progress_bar(act.percent);
    let rank_line = match s.rank {
        Some(r) => format!("#{} из {}", r.rank, r.total),
        None => "вне топа".to_string(),
    };
    let next_line = match act.next_threshold {
        Some(_) => format!("до следующего уровня: {} сообщ.", act.messages_to_next),
        None => "максимальный уровень".to_string(),
    };
    out.push_str("\n📊 <b>Активность</b>\n");
    out.push_str(&format!(
        "• Сообщений: <b>{}</b> · в топе: <b>{}</b>\n",
        fmt_int(s.messages as i64),
        rank_line
    ));
    out.push_str(&format!(
        "• Уровень {}/{} · {} · {} {}%\n",
        act.level,
        crate::profile::MAX_ACTIVITY_LEVEL,
        act.title,
        bar,
        act.percent
    ));
    out.push_str(&format!("• {}\n", next_line));
    out.push_str(&format!(
        "• Первое появление: {}\n• Последняя активность: {}\n",
        fmt_ts(s.first_seen),
        fmt_ts(s.last_seen)
    ));

    // ── Экономика ────────────────────────────────────────────
    let snow_available = s.snow_earned.saturating_sub(s.snow_spent);
    let owned_labels: Vec<String> = s
        .owned_titles
        .iter()
        .map(|k| title_label_escaped(k))
        .collect();
    let active_line = match s.active_title.as_deref() {
        Some(k) => format!("🎖 Надет титул: <b>{}</b>", title_label_escaped(k)),
        None => "🎖 Титул: <i>не надет</i>".to_string(),
    };
    out.push_str("\n💰 <b>Экономика</b>\n");
    out.push_str(&format!("• Монеты: <b>{}</b> 🪙\n", fmt_int(s.coins)));
    out.push_str(&format!(
        "• Снежинки: <b>{}</b> ❄️ <i>(всего заработано: {})</i>\n",
        fmt_int(snow_available as i64),
        fmt_int(s.snow_earned as i64)
    ));
    out.push_str(&format!(
        "• Репутация: <b>{}</b>\n",
        fmt_signed(s.reputation)
    ));
    out.push_str(&format!("• {}\n", active_line));
    if owned_labels.is_empty() {
        out.push_str("• Купленные титулы: <i>нет</i>\n");
    } else {
        out.push_str(&format!(
            "• Купленные титулы ({}): {}\n",
            owned_labels.len(),
            owned_labels.join(", ")
        ));
    }

    // ── Чат ──────────────────────────────────────────────────
    out.push_str("\n💬 <b>Чат</b>\n");
    if s.chat_id == 0 {
        out.push_str("• <i>Чат не выбран — мут, варны и бан недоступны.</i>\n");
        out.push_str(&format!(
            "• Укажи чат: <code>/id {} &lt;chat_id&gt;</code>\n",
            s.user_id
        ));
    } else {
        out.push_str(&format!(
            "• {} · <code>{}</code>\n",
            html_escape(&view.chat_title),
            s.chat_id
        ));
        out.push_str(&format!("• Варны: <b>{}</b>\n", s.warns));
        let mute = match s.mute_until {
            None => "нет".to_string(),
            Some(0) => "🔇 активен (бессрочно)".to_string(),
            Some(ts) if ts > now => format!("🔇 активен до {}", fmt_ts(ts)),
            Some(ts) => format!("нет <i>(запись истекла {})</i>", fmt_ts(ts)),
        };
        out.push_str(&format!("• Мут: {}\n", mute));
    }

    out.push_str("\n<i>🪪 Apex ID · только для администрации · /id &lt;ID | @username&gt; [chat_id]</i>");
    out
}

fn render_title_picker(view: &CardView) -> String {
    let s = &view.snapshot;
    let name = escape_display_name(&view.display_name);
    let active = match s.active_title.as_deref() {
        Some(k) => format!("<b>{}</b>", title_label_escaped(k)),
        None => "<i>не надет</i>".to_string(),
    };
    let owned: Vec<String> = s
        .owned_titles
        .iter()
        .map(|k| title_label_escaped(k))
        .collect();
    let owned_line = if owned.is_empty() {
        "<i>пока нет</i>".to_string()
    } else {
        owned.join(", ")
    };
    format!(
        "🎖 <b>Титулы · Apex ID</b>\n\
         ━━━━━━━━━━━━━━━━━━━━━━\n\
         👤 <a href=\"tg://user?id={}\">{}</a> · <code>{}</code>\n\n\
         🎯 Сейчас надет: {}\n\
         📚 Куплено: {}\n\n\
         <i>Нажми на титул, чтобы выдать его и надеть. Повторное нажатие безопасно.\n\
         «Снять титул» уберёт его с профиля, но оставит в коллекции.</i>",
        s.user_id, name, s.user_id, active, owned_line
    )
}

fn render_confirm(view: &CardView, op: &str) -> String {
    let s = &view.snapshot;
    let name = escape_display_name(&view.display_name);
    let mut out = String::new();
    if op == "gban" {
        out.push_str("⚠️ <b>Подтверждение: глобальный бан</b>\n");
        out.push_str("━━━━━━━━━━━━━━━━━━━━━━\n");
        out.push_str(&format!(
            "👤 <a href=\"tg://user?id={}\">{}</a> · <code>{}</code>\n\n",
            s.user_id, name, s.user_id
        ));
        out.push_str("Пользователь будет добавлен в <b>глобальный бан-лист Apex</b>.\n");
        if s.chat_id != 0 {
            out.push_str(&format!(
                "• В чате {} (<code>{}</code>) бан сработает сразу.\n",
                html_escape(&view.chat_title),
                s.chat_id
            ));
        }
        out.push_str("• В остальных чатах сети — при следующем сообщении пользователя.\n");
        out.push_str("\n<i>Снять глобал-бан можно кнопкой в карточке; локальные баны в чатах остаются.</i>");
    } else {
        out.push_str("⚠️ <b>Подтверждение: бан в чате</b>\n");
        out.push_str("━━━━━━━━━━━━━━━━━━━━━━\n");
        out.push_str(&format!(
            "👤 <a href=\"tg://user?id={}\">{}</a> · <code>{}</code>\n",
            s.user_id, name, s.user_id
        ));
        out.push_str(&format!(
            "💬 {} · <code>{}</code>\n\n",
            html_escape(&view.chat_title),
            s.chat_id
        ));
        out.push_str("Пользователь будет забанен в этом чате. Разбанить можно кнопкой «Разбанить» в карточке.\n");
        out.push_str("\n<i>Нажми «Подтвердить», чтобы выполнить действие.</i>");
    }
    out
}

// ============================================================
// Клавиатуры
// ============================================================

fn action_callback(view: &CardView, op: &str) -> String {
    let s = &view.snapshot;
    let cid = if s.chat_id != 0 { Some(s.chat_id) } else { None };
    format!(
        "apexid_a_{}_{}_{}_{}",
        cid.unwrap_or(0),
        s.user_id,
        op,
        action_sig(s, cid, s.user_id, op)
    )
}

fn picker_callback(view: &CardView) -> String {
    let s = &view.snapshot;
    let cid = if s.chat_id != 0 { Some(s.chat_id) } else { None };
    format!(
        "apexid_t_{}_{}_{}",
        cid.unwrap_or(0),
        s.user_id,
        action_sig(s, cid, s.user_id, TITLES_ACTION)
    )
}

fn refresh_callback(view: &CardView) -> String {
    let s = &view.snapshot;
    let cid = if s.chat_id != 0 { Some(s.chat_id) } else { None };
    format!("apexid_r_{}_{}", cid.unwrap_or(0), s.user_id)
}

fn build_card_keyboard(view: &CardView, actor_is_owner: bool) -> InlineKeyboardMarkup {
    let s = &view.snapshot;
    let has_chat = s.chat_id != 0;
    let add = |label: &str, op: &str| InlineKeyboardButton::callback(label, action_callback(view, op));

    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();

    // Экономика.
    rows.push(vec![
        add("🪙 +100", "cp100"),
        add("🪙 +500", "cp500"),
        add("🪙 +1000", "cp1000"),
    ]);
    rows.push(vec![
        add("🪙 −100", "cm100"),
        add("🪙 −500", "cm500"),
        add("❄️ +10", "sp10"),
        add("❄️ +50", "sp50"),
        add("❄️ +100", "sp100"),
    ]);

    // Модерация в целевом чате.
    if has_chat {
        rows.push(vec![
            add("⚠️ Варн +1", "warn"),
            add("🕊 Сбросить варны", "warnreset"),
        ]);
        rows.push(vec![
            add("🔇 1ч", "m1h"),
            add("🔇 24ч", "m24h"),
            add("🔇 7д", "m7d"),
            add("🔇 30д", "m30d"),
        ]);
        rows.push(vec![
            add("🔊 Размутить", "unmute"),
            add("🔨 Забанить", "ban"),
            add("🕊 Разбанить", "unban"),
        ]);
    }

    // Глобал-бан — только владельцу Apex.
    if actor_is_owner {
        if s.global_banned {
            rows.push(vec![add("🌐 Снять глобал-бан", "gunban")]);
        } else {
            rows.push(vec![add("🌐 Глобал-бан", "gban")]);
        }
    }

    // Титулы.
    let mut title_row = vec![InlineKeyboardButton::callback(
        "🎖 Титулы",
        picker_callback(view),
    )];
    if s.active_title.is_some() {
        title_row.push(add("🎭 Снять титул", "untitle"));
    }
    rows.push(title_row);

    // Доверие и VIP.
    rows.push(vec![
        add(
            if s.trusted {
                "🚫 Снять доверие"
            } else {
                "🤝 Доверие"
            },
            if s.trusted { "untrust" } else { "trust" },
        ),
        add(
            if s.vip { "☆ Снять VIP" } else { "⭐ VIP" },
            if s.vip { "unvip" } else { "vip" },
        ),
    ]);

    // Обновление карточки.
    rows.push(vec![InlineKeyboardButton::callback(
        "🔄 Обновить",
        refresh_callback(view),
    )]);

    InlineKeyboardMarkup::new(rows)
}

fn build_title_picker_keyboard(view: &CardView) -> InlineKeyboardMarkup {
    let s = &view.snapshot;
    let titles = grantable_titles();
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for (chunk_idx, chunk) in titles.chunks(2).enumerate() {
        let mut row = Vec::new();
        for (j, (key, label)) in chunk.iter().enumerate() {
            let idx = chunk_idx * 2 + j;
            let mark = if s.active_title.as_deref() == Some(*key) {
                "✅ "
            } else if s.owned_titles.iter().any(|k| k.as_str() == *key) {
                "🎖 "
            } else {
                ""
            };
            row.push(InlineKeyboardButton::callback(
                format!("{}{}", mark, label),
                action_callback(view, &title_op_for_index(idx)),
            ));
        }
        rows.push(row);
    }
    if s.active_title.is_some() {
        rows.push(vec![InlineKeyboardButton::callback(
            "🎭 Снять титул",
            action_callback(view, "untitle"),
        )]);
    }
    rows.push(vec![InlineKeyboardButton::callback(
        "↩️ К карточке",
        refresh_callback(view),
    )]);
    InlineKeyboardMarkup::new(rows)
}

fn build_confirm_keyboard(view: &CardView, op: &str) -> InlineKeyboardMarkup {
    let s = &view.snapshot;
    let cid = if s.chat_id != 0 { Some(s.chat_id) } else { None };
    let confirm = format!(
        "apexid_c_{}_{}_{}_{}",
        cid.unwrap_or(0),
        s.user_id,
        op,
        action_sig(s, cid, s.user_id, op)
    );
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("✅ Подтвердить", confirm),
        InlineKeyboardButton::callback("↩️ Отмена", refresh_callback(view)),
    ]])
}

// ============================================================
// Список титулов и действий
// ============================================================

fn grantable_titles() -> Vec<(&'static str, &'static str)> {
    let mut titles: Vec<(&'static str, &'static str)> = snowshop::TITLES
        .iter()
        .map(|t| (t.key, t.label))
        .collect();
    titles.push((snowshop::ADVENT_TITLE_KEY, snowshop::ADVENT_TITLE_LABEL));
    titles
}

fn title_op_for_index(index: usize) -> String {
    format!("t{}", index)
}

fn title_for_op(op: &str) -> Option<(&'static str, &'static str)> {
    let idx: usize = op.strip_prefix('t')?.parse().ok()?;
    grantable_titles().get(idx).copied()
}

fn is_known_op(op: &str) -> bool {
    COIN_OPS.iter().any(|(o, _)| *o == op)
        || SNOW_OPS.iter().any(|(o, _)| *o == op)
        || MUTE_OPS.iter().any(|(o, _, _)| *o == op)
        || matches!(
            op,
            "warn"
                | "warnreset"
                | "unmute"
                | "ban"
                | "unban"
                | "gban"
                | "gunban"
                | "trust"
                | "untrust"
                | "vip"
                | "unvip"
                | "untitle"
        )
        || title_for_op(op).is_some()
}

fn op_requires_chat(op: &str) -> bool {
    matches!(op, "warn" | "warnreset" | "unmute" | "ban" | "unban")
        || MUTE_OPS.iter().any(|(o, _, _)| *o == op)
}

fn is_destructive(op: &str) -> bool {
    matches!(op, "ban" | "gban")
}

// ============================================================
// Права доступа и разрешение пользователя
// ============================================================

/// Проверка прав для колбэка: в группе нужны права в чате-источнике (и в
/// целевом чате, если он другой); в ЛС — админ бота/PM-пульта либо админ
/// целевого чата.
async fn is_admin_for_context(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    target_chat: Option<i64>,
    origin_chat: i64,
) -> bool {
    if is_owner_check(user_id, cfg, db).await {
        return true;
    }
    if origin_chat < 0 {
        // В группе у карточки всегда есть целевой чат (по умолчанию — этот же);
        // глобальные действия без чата из группы не разрешаем.
        let Some(cid) = target_chat else {
            return false;
        };
        if !is_group_admin_or_owner(bot, db, cfg, user_id, origin_chat).await {
            return false;
        }
        if cid == origin_chat {
            true
        } else {
            is_group_admin_or_owner(bot, db, cfg, user_id, cid).await
        }
    } else {
        if db.is_authorized(user_id).await || db.is_pm_authenticated(user_id).await {
            return true;
        }
        match target_chat {
            Some(cid) => is_group_admin_or_owner(bot, db, cfg, user_id, cid).await,
            None => false,
        }
    }
}

async fn resolve_user_by_id(bot: &Bot, db: &Database, user_id: u64) -> ResolvedUser {
    let (db_username, mut name) = db.get_user_display_info(user_id).await;
    let mut username = db_username
        .map(|u| u.trim().trim_start_matches('@').to_string())
        .filter(|u| !u.is_empty());
    let placeholder = name.trim().is_empty() || name == format!("ID {}", user_id);

    // Telegram иногда отдаёт профиль по числовому ID (если пользователь
    // когда-либо взаимодействовал с ботом). Это необязательное обогащение.
    if placeholder || username.is_none() {
        if let Ok(chat) = bot.get_chat(ChatId(user_id as i64)).await {
            if chat.id.0 > 0 {
                if username.is_none() {
                    username = chat
                        .username()
                        .map(|u| u.trim().trim_start_matches('@').to_string())
                        .filter(|u| !u.is_empty());
                }
                if placeholder {
                    if let Some(first) = chat
                        .first_name()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        name = first;
                    } else if let Some(title) = chat
                        .title()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        name = title;
                    }
                }
            }
        }
    }

    if name.trim().is_empty() {
        name = format!("ID {}", user_id);
    }
    if let Some(u) = username.as_deref() {
        db.record_user(user_id, Some(u)).await;
    }
    ResolvedUser {
        user_id,
        display_name: name.trim().to_string(),
        username,
    }
}

async fn resolve_target(bot: &Bot, db: &Database, target: &TargetRef) -> Result<ResolvedUser, String> {
    match target {
        TargetRef::Id(uid) => Ok(resolve_user_by_id(bot, db, *uid).await),
        TargetRef::Username(name) => {
            if let Some(uid) = db.get_user_id_by_username(name).await {
                let mut user = resolve_user_by_id(bot, db, uid).await;
                if user.username.is_none() {
                    user.username = Some(name.clone());
                }
                return Ok(user);
            }

            // Fallback: публичный username через Telegram.
            match bot
                .get_chat(Recipient::ChannelUsername(format!("@{}", name)))
                .await
            {
                Ok(chat) if chat.id.0 > 0 => {
                    let uid = chat.id.0 as u64;
                    let tg_username = chat
                        .username()
                        .map(|u| u.trim().trim_start_matches('@').to_string())
                        .filter(|u| !u.is_empty());
                    let tg_name = chat
                        .first_name()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            chat.title()
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                        });
                    let (db_username, db_name) = db.get_user_display_info(uid).await;
                    let placeholder = db_name.trim().is_empty() || db_name == format!("ID {}", uid);
                    let display_name = if placeholder {
                        tg_name.unwrap_or_else(|| format!("@{}", name))
                    } else {
                        db_name
                    };
                    let username = db_username
                        .map(|u| u.trim().trim_start_matches('@').to_string())
                        .filter(|u| !u.is_empty())
                        .or(tg_username)
                        .or_else(|| Some(name.clone()));
                    if let Some(u) = username.as_deref() {
                        db.record_user(uid, Some(u)).await;
                    }
                    Ok(ResolvedUser {
                        user_id: uid,
                        display_name,
                        username,
                    })
                }
                Ok(_) => Err(format!(
                    "@{} — это чат или канал, а не пользователь.",
                    name
                )),
                Err(_) => Err(format!(
                    "Пользователь @{} не найден. Проверь username или укажи числовой ID.",
                    name
                )),
            }
        }
    }
}

async fn resolve_chat_title(bot: &Bot, db: &Database, chat_id: Option<i64>) -> String {
    let Some(cid) = chat_id else {
        return String::new();
    };
    let db_title = db
        .get_chat(cid)
        .await
        .map(|c| c.title)
        .filter(|t| !t.trim().is_empty());
    if db_title.is_none() {
        if let Ok(chat) = bot.get_chat(ChatId(cid)).await {
            if let Some(title) = chat.title().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                return title;
            }
            if let Some(un) = chat.username().map(|u| u.trim()).filter(|u| !u.is_empty()) {
                return format!("@{}", un);
            }
        }
    }
    db_title.unwrap_or_else(|| format!("Чат {}", cid))
}

async fn load_card_view_for(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    user: ResolvedUser,
    chat_id: Option<i64>,
    now: i64,
) -> CardView {
    let snapshot = load_snapshot(db, cfg, user.user_id, chat_id).await;
    let chat_title = resolve_chat_title(bot, db, chat_id).await;
    let trust_score = db.compute_trust_score(user.user_id, chat_id.unwrap_or(0)).await;
    CardView {
        snapshot,
        display_name: user.display_name,
        username: user.username,
        chat_title,
        trust_score,
        now,
    }
}

async fn load_card_view(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    chat_id: Option<i64>,
    now: i64,
) -> CardView {
    let user = resolve_user_by_id(bot, db, user_id).await;
    load_card_view_for(bot, db, cfg, user, chat_id, now).await
}

struct CardRender {
    text: String,
    keyboard: InlineKeyboardMarkup,
}

async fn build_card_render(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    chat_id: Option<i64>,
    actor_is_owner: bool,
) -> CardRender {
    let now = Utc::now().timestamp();
    let view = load_card_view(bot, db, cfg, user_id, chat_id, now).await;
    CardRender {
        text: render_card(&view),
        keyboard: build_card_keyboard(&view, actor_is_owner),
    }
}

// ============================================================
// Вспомогательные функции отправки/редактирования
// ============================================================

async fn send_notice(bot: &Bot, chat_id: ChatId, text: &str) {
    let _ = bot
        .send_message_auto(chat_id, text.to_string())
        .parse_mode(ParseMode::Html)
        .disable_notification(true)
        .await;
}

async fn answer_cb(bot: &Bot, q: &CallbackQuery, text: &str, alert: bool) {
    let mut out: String = text.chars().take(196).collect();
    if text.chars().count() > 196 {
        out.push('…');
    }
    let req = bot.answer_callback_query(q.id.clone()).text(out);
    let req = if alert { req.show_alert(true) } else { req };
    let _ = req.await;
}

fn callback_origin(q: &CallbackQuery) -> Option<i64> {
    q.message.as_ref().map(|m| m.chat().id.0)
}

/// Обновляет сообщение с кнопками, из которого пришёл колбэк. Если текст не
/// изменился — не трогает сообщение; если Telegram не дал отредактировать —
/// отправляет свежую карточку через автоудаление.
async fn apply_text_and_keyboard(
    bot: &Bot,
    q: &CallbackQuery,
    text: &str,
    keyboard: InlineKeyboardMarkup,
) -> bool {
    let Some(message) = q.message.as_ref() else {
        return false;
    };
    let chat_id = message.chat().id;
    let message_id = message.id();
    let current_text = message.regular_message().and_then(|m| m.text());
    if current_text == Some(text) {
        return true;
    }

    match bot
        .edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard.clone())
        .await
    {
        Ok(_) => true,
        Err(e) => {
            let raw = e.to_string();
            if raw.contains("message is not modified") {
                return true;
            }
            log::warn!("Apex ID: edit_message_text failed: {}", raw);
            bot.send_message_auto(chat_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(keyboard)
                .disable_notification(true)
                .await
                .is_ok()
        }
    }
}

/// Короткий текст ошибки Telegram для callback-тоста (без HTML-разметки).
fn short_tg_error(err: &teloxide::RequestError) -> String {
    let raw = err.to_string().replace(['\n', '\r'], " ");
    let slice = raw
        .find("Bad Request:")
        .or_else(|| raw.find("Forbidden:"))
        .or_else(|| raw.find("Too Many Requests:"))
        .or_else(|| raw.find("Conflict:"))
        .map(|i| &raw[i..])
        .unwrap_or(raw.trim());
    let cleaned = slice.trim_end_matches(|c: char| c == ')' || c == '"' || c == ' ');
    let mut out: String = cleaned.chars().take(90).collect();
    if cleaned.chars().count() > 90 {
        out.push('…');
    }
    out.trim().to_string()
}

fn usage_text(error: Option<&str>) -> String {
    let mut out = String::from("🪪 <b>Apex ID</b> — досье и управление пользователем\n\n");
    if let Some(e) = error {
        out.push_str(&format!("⚠️ {}\n\n", html_escape(e)));
    }
    out.push_str("<b>Синтаксис:</b> <code>/id &lt;ID | @username&gt; [chat_id]</code>\n");
    out.push_str("• <code>/id 123456789</code> — карточка по ID\n");
    out.push_str("• <code>/id @username</code> — поиск по username\n");
    out.push_str("• <code>/id 123456789 -100…</code> — указать чат для мутов, варнов и банов\n");
    out.push_str("• В группе можно ответить на сообщение пользователя командой <code>/id</code>.\n\n");
    out.push_str("<i>Также работают: /apexid, /досье, /whois. Доступно только администрации.</i>");
    out
}

fn pending_target_prompt(chat_title: Option<&str>, target_chat_id: i64) -> String {
    let chat_line = match (target_chat_id != 0, chat_title) {
        (true, Some(t)) if !t.trim().is_empty() => format!(
            "Целевой чат: <b>{}</b> · <code>{}</code>",
            html_escape(t),
            target_chat_id
        ),
        (true, _) => format!("Целевой чат: <code>{}</code>", target_chat_id),
        (false, _) => "Целевой чат: <i>не выбран (глобальные действия)</i>".to_string(),
    };
    format!(
        "🪪 <b>Apex ID</b> · ввод цели\n\
         ━━━━━━━━━━━━━━━━━━━━━━\n\
         {}\n\n\
         Отправь <b>ID</b> или <b>@username</b> пользователя одним сообщением.\n\n\
         <i>Для отмены — /cancel.</i>",
        chat_line
    )
}

// ============================================================
// Команды
// ============================================================

/// `/id`, `/apexid`, `/досье`, `/whois` — команда Apex ID.
/// Возвращает `false`, если это не наша команда.
pub async fn handle_apex_id_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    text: &str,
) -> bool {
    let Some(parsed) = parse_command(text) else {
        return false;
    };
    let Some(from) = msg.from.as_ref() else {
        return true;
    };
    if from.is_bot {
        return true;
    }

    let actor = from.id.0;
    let in_group = msg.chat.is_group() || msg.chat.is_supergroup();
    let current_chat = msg.chat.id.0;
    let explicit_chat = parsed.as_ref().ok().and_then(|a| a.chat_id);
    let target_chat = if in_group {
        Some(explicit_chat.unwrap_or(current_chat))
    } else {
        explicit_chat.or(cfg.default_chat_id)
    };

    // В группе нужны права в текущем чате (и в целевом, если он указан явно).
    // В ЛС — админ бота/PM-пульта либо админ целевого чата.
    let group_admin = if in_group {
        is_group_admin_or_owner(bot, db, cfg, actor, current_chat).await
    } else {
        false
    };
    let target_admin_ok = match target_chat {
        Some(cid) => {
            if in_group && cid == current_chat {
                group_admin
            } else {
                is_group_admin_or_owner(bot, db, cfg, actor, cid).await
            }
        }
        None => false,
    };
    let pm_admin = is_owner_check(actor, cfg, db).await
        || db.is_authorized(actor).await
        || db.is_pm_authenticated(actor).await;
    let allowed = if in_group {
        group_admin
            && (explicit_chat.is_none()
                || explicit_chat == Some(current_chat)
                || target_admin_ok)
    } else {
        pm_admin || target_admin_ok
    };

    if !allowed {
        let refusal = if in_group {
            "⛔ <b>Apex ID</b> доступен только администрации этого чата."
        } else {
            "⛔ <b>Apex ID</b> доступен только администрации Apex или администратору целевого чата."
        };
        send_notice(bot, msg.chat.id, refusal).await;
        return true;
    }

    let args = match parsed {
        Ok(a) => a,
        Err(e) => {
            send_notice(bot, msg.chat.id, &usage_text(Some(&e))).await;
            return true;
        }
    };

    let target = match args.target {
        Some(t) => t,
        None => {
            let reply_user = msg.reply_to_message().and_then(|r| r.from.as_ref());
            if let Some(ru) = reply_user {
                if ru.is_bot {
                    send_notice(
                        bot,
                        msg.chat.id,
                        "🤖 <b>Карточка бота недоступна.</b>\n<i>Укажи ID или @username пользователя.</i>",
                    )
                    .await;
                    return true;
                }
                TargetRef::Id(ru.id.0)
            } else if !in_group {
                // В ЛС `/id` без аргументов открывает карточку самого админа.
                TargetRef::Id(actor)
            } else {
                send_notice(
                    bot,
                    msg.chat.id,
                    &usage_text(Some(
                        "Укажи ID или @username — или ответь на сообщение пользователя.",
                    )),
                )
                .await;
                return true;
            }
        }
    };

    let resolved = match resolve_target(bot, db, &target).await {
        Ok(user) => user,
        Err(e) => {
            let notice = format!(
                "🔍 <b>Apex ID</b>\n\n{}\n\n<i>Пример: <code>/id 123456789</code> или <code>/id @username</code>.</i>",
                html_escape(&e)
            );
            send_notice(bot, msg.chat.id, &notice).await;
            return true;
        }
    };

    let actor_owner = is_owner_check(actor, cfg, db).await;
    let now = Utc::now().timestamp();
    let view = load_card_view_for(bot, db, cfg, resolved, target_chat, now).await;
    let card = render_card(&view);
    let keyboard = build_card_keyboard(&view, actor_owner);
    let _ = bot
        .send_message_auto(msg.chat.id, card)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await;
    true
}

/// Ввод цели после нажатия «🪪 Apex ID» в админ-панели (ЛС бота).
pub async fn handle_pending_target(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    text: &str,
    target_chat_id: i64,
) -> ResponseResult<()> {
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    if from.is_bot {
        return Ok(());
    }
    let actor = from.id.0;
    let chat = msg.chat.id;

    let pm_admin = is_owner_check(actor, cfg, db).await
        || db.is_authorized(actor).await
        || db.is_pm_authenticated(actor).await;
    let pending_cid = if target_chat_id != 0 {
        Some(target_chat_id)
    } else {
        None
    };
    let pending_admin = match pending_cid {
        Some(cid) => is_group_admin_or_owner(bot, db, cfg, actor, cid).await,
        None => false,
    };
    if !(pm_admin || pending_admin) {
        send_notice(
            bot,
            chat,
            "⛔ <b>Apex ID</b> доступен только администрации Apex или администратору целевого чата.",
        )
        .await;
        return Ok(());
    }

    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    if lower == "/cancel" || lower == "отмена" || lower == "cancel" {
        send_notice(bot, chat, "✖️ Ввод цели Apex ID отменён.").await;
        return Ok(());
    }

    let mut explicit_chat: Option<i64> = None;
    let target_result: Result<TargetRef, String>;

    if trimmed.starts_with('/') {
        match parse_command(trimmed) {
            Some(Ok(args)) => {
                explicit_chat = args.chat_id;
                target_result = match args.target {
                    Some(t) => Ok(t),
                    None => Err("Укажи ID или @username после команды.".to_string()),
                };
            }
            Some(Err(e)) => {
                target_result = Err(e);
            }
            None => {
                send_notice(
                    bot,
                    chat,
                    "ℹ️ Ввод цели Apex ID отменён: получена другая команда.\n\
                     Чтобы открыть досье: <code>/id &lt;ID | @username&gt; [chat_id]</code>",
                )
                .await;
                return Ok(());
            }
        }
    } else {
        target_result = parse_pending_input(trimmed);
    }

    // Если в команде указан другой чат — нужны права и на него.
    if let Some(cid) = explicit_chat {
        if pending_cid != Some(cid)
            && !pm_admin
            && !is_group_admin_or_owner(bot, db, cfg, actor, cid).await
        {
            send_notice(
                bot,
                chat,
                "⛔ У тебя нет прав администратора в указанном чате.",
            )
            .await;
            return Ok(());
        }
    }
    let target_chat = explicit_chat.or(pending_cid);

    let target = match target_result {
        Ok(t) => t,
        Err(e) => {
            let retry_cid = explicit_chat.unwrap_or(target_chat_id);
            db.set_pending_action(
                actor,
                PendingAction::WaitingForApexIdTarget {
                    target_chat_id: retry_cid,
                },
            )
            .await;
            let title = db.get_chat(retry_cid).await.map(|c| c.title);
            let mut prompt = pending_target_prompt(title.as_deref(), retry_cid);
            prompt.push_str(&format!("\n\n⚠️ {}", html_escape(&e)));
            send_notice(bot, chat, &prompt).await;
            return Ok(());
        }
    };

    let resolved = match resolve_target(bot, db, &target).await {
        Ok(user) => user,
        Err(e) => {
            let retry_cid = explicit_chat.unwrap_or(target_chat_id);
            db.set_pending_action(
                actor,
                PendingAction::WaitingForApexIdTarget {
                    target_chat_id: retry_cid,
                },
            )
            .await;
            let title = db.get_chat(retry_cid).await.map(|c| c.title);
            let mut prompt = pending_target_prompt(title.as_deref(), retry_cid);
            prompt.push_str(&format!("\n\n⚠️ {}", html_escape(&e)));
            send_notice(bot, chat, &prompt).await;
            return Ok(());
        }
    };

    let actor_owner = is_owner_check(actor, cfg, db).await;
    let now = Utc::now().timestamp();
    let view = load_card_view_for(bot, db, cfg, resolved, target_chat, now).await;
    let card = render_card(&view);
    let keyboard = build_card_keyboard(&view, actor_owner);
    let _ = bot
        .send_message_auto(chat, card)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await;
    Ok(())
}

// ============================================================
// Callback-и
// ============================================================

/// Обработка всех колбэков `apexid_*`. Возвращает `true`, если колбэк наш.
pub async fn handle_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    data: &str,
) -> bool {
    if !data.starts_with("apexid_") {
        return false;
    }

    if let Some(rest) = data.strip_prefix("apexid_open_") {
        match parse_open_ref(rest) {
            Some(cid) => handle_open_callback(bot, q, db, cfg, cid).await,
            None => {
                answer_cb(
                    bot,
                    q,
                    "⚠️ Некорректная кнопка Apex ID. Открой /id заново.",
                    true,
                )
                .await
            }
        }
        return true;
    }

    if let Some(rest) = data.strip_prefix("apexid_a_") {
        match parse_action_ref(rest) {
            Some(a) => handle_action_callback(bot, q, db, cfg, a, false).await,
            None => answer_cb(bot, q, "⚠️ Некорректная кнопка Apex ID.", true).await,
        }
        return true;
    }

    if let Some(rest) = data.strip_prefix("apexid_c_") {
        match parse_action_ref(rest) {
            Some(a) => handle_action_callback(bot, q, db, cfg, a, true).await,
            None => answer_cb(bot, q, "⚠️ Некорректная кнопка подтверждения.", true).await,
        }
        return true;
    }

    if let Some(rest) = data.strip_prefix("apexid_t_") {
        match parse_picker_ref(rest) {
            Some((cid, uid, sig)) => handle_picker_callback(bot, q, db, cfg, cid, uid, &sig).await,
            None => answer_cb(bot, q, "⚠️ Некорректная кнопка титулов.", true).await,
        }
        return true;
    }

    if let Some(rest) = data.strip_prefix("apexid_r_") {
        match parse_refresh_ref(rest) {
            Some((cid, uid)) => handle_refresh_callback(bot, q, db, cfg, cid, uid).await,
            None => answer_cb(bot, q, "⚠️ Некорректная кнопка обновления.", true).await,
        }
        return true;
    }

    answer_cb(bot, q, "⚠️ Неизвестная кнопка Apex ID.", true).await;
    true
}

async fn handle_open_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    target_chat_id: i64,
) {
    let actor = q.from.id.0;
    let Some(origin) = callback_origin(q) else {
        answer_cb(bot, q, "⚠️ Сообщение недоступно. Открой /id заново.", true).await;
        return;
    };
    if !is_admin_for_context(bot, db, cfg, actor, Some(target_chat_id), origin).await {
        answer_cb(bot, q, "⛔ Только для администрации чата!", true).await;
        return;
    }

    let title = db
        .get_chat(target_chat_id)
        .await
        .map(|c| c.title)
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| format!("Чат {}", target_chat_id));
    let prompt = pending_target_prompt(Some(&title), target_chat_id);

    match bot
        .send_message_auto(ChatId(actor as i64), prompt)
        .parse_mode(ParseMode::Html)
        .await
    {
        Ok(_) => {
            db.set_pending_action(
                actor,
                PendingAction::WaitingForApexIdTarget { target_chat_id },
            )
            .await;
            answer_cb(bot, q, "🪪 Отправь ID или @username в ЛС боту.", false).await;
        }
        Err(e) => {
            log::warn!(
                "Apex ID: failed to DM admin {} for pending target: {}",
                actor,
                short_tg_error(&e)
            );
            answer_cb(
                bot,
                q,
                "⚠️ Не удалось написать тебе в ЛС. Нажми /start у бота и повтори.",
                true,
            )
            .await;
        }
    }
}

async fn handle_refresh_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    chat_id: Option<i64>,
    user_id: u64,
) {
    let actor = q.from.id.0;
    let Some(origin) = callback_origin(q) else {
        answer_cb(bot, q, "⚠️ Сообщение недоступно. Открой /id заново.", true).await;
        return;
    };
    if !is_admin_for_context(bot, db, cfg, actor, chat_id, origin).await {
        answer_cb(bot, q, "⛔ Только для администрации чата!", true).await;
        return;
    }

    let actor_owner = is_owner_check(actor, cfg, db).await;
    let render = build_card_render(bot, db, cfg, user_id, chat_id, actor_owner).await;
    let ok = apply_text_and_keyboard(bot, q, &render.text, render.keyboard).await;
    if ok {
        answer_cb(bot, q, "🔄 Карточка обновлена.", false).await;
    } else {
        answer_cb(
            bot,
            q,
            "⚠️ Не удалось обновить карточку. Открой /id заново.",
            true,
        )
        .await;
    }
}

async fn handle_picker_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    chat_id: Option<i64>,
    user_id: u64,
    sig: &str,
) {
    let actor = q.from.id.0;
    let Some(origin) = callback_origin(q) else {
        answer_cb(bot, q, "⚠️ Сообщение недоступно. Открой /id заново.", true).await;
        return;
    };
    if !is_admin_for_context(bot, db, cfg, actor, chat_id, origin).await {
        answer_cb(bot, q, "⛔ Только для администрации чата!", true).await;
        return;
    }

    let actor_owner = is_owner_check(actor, cfg, db).await;
    let now = Utc::now().timestamp();
    let view = load_card_view(bot, db, cfg, user_id, chat_id, now).await;
    if action_sig(&view.snapshot, chat_id, user_id, TITLES_ACTION) != sig {
        let render = build_card_render(bot, db, cfg, user_id, chat_id, actor_owner).await;
        apply_text_and_keyboard(bot, q, &render.text, render.keyboard).await;
        answer_cb(
            bot,
            q,
            "🔄 Данные изменились — карточка обновлена. Нажми «Титулы» ещё раз.",
            true,
        )
        .await;
        return;
    }

    let Some(message) = q.message.as_ref() else {
        answer_cb(bot, q, "⚠️ Сообщение недоступно. Открой /id заново.", true).await;
        return;
    };
    let text = render_title_picker(&view);
    let keyboard = build_title_picker_keyboard(&view);
    match bot
        .send_message_auto(message.chat().id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await
    {
        Ok(_) => answer_cb(bot, q, "🎖 Выбери титул в меню.", false).await,
        Err(e) => {
            log::warn!("Apex ID: failed to send title picker: {}", short_tg_error(&e));
            answer_cb(bot, q, "⚠️ Не удалось открыть меню титулов.", true).await;
        }
    }
}

async fn handle_action_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    a: ActionRef,
    is_confirm: bool,
) {
    let actor = q.from.id.0;
    let Some(origin) = callback_origin(q) else {
        answer_cb(bot, q, "⚠️ Сообщение недоступно. Открой /id заново.", true).await;
        return;
    };
    if !is_admin_for_context(bot, db, cfg, actor, a.chat_id, origin).await {
        answer_cb(bot, q, "⛔ Только для администрации чата!", true).await;
        return;
    }
    if is_confirm && !is_destructive(&a.op) {
        answer_cb(bot, q, "⚠️ Некорректное подтверждение.", true).await;
        return;
    }

    // Сериализуем мутирующие действия: второй клик из пары «двойного нажатия»
    // дождётся первого и увидит уже изменившийся снимок (устаревшую подпись).
    let _gate = ACTION_GATE.lock().await;

    let actor_owner = is_owner_check(actor, cfg, db).await;
    let now = Utc::now().timestamp();
    let view = load_card_view(bot, db, cfg, a.user_id, a.chat_id, now).await;

    if action_sig(&view.snapshot, a.chat_id, a.user_id, &a.op) != a.sig {
        let render = build_card_render(bot, db, cfg, a.user_id, a.chat_id, actor_owner).await;
        apply_text_and_keyboard(bot, q, &render.text, render.keyboard).await;
        answer_cb(
            bot,
            q,
            "🔄 Данные изменились — карточка обновлена. Нажми кнопку ещё раз.",
            true,
        )
        .await;
        return;
    }

    if let Err(outcome) = validate_action(db, cfg, actor, actor_owner, &a).await {
        answer_cb(bot, q, &outcome.text, true).await;
        return;
    }

    // Бан и глобал-бан — через экран подтверждения.
    if !is_confirm && is_destructive(&a.op) {
        let text = render_confirm(&view, &a.op);
        let keyboard = build_confirm_keyboard(&view, &a.op);
        let ok = apply_text_and_keyboard(bot, q, &text, keyboard).await;
        if ok {
            answer_cb(bot, q, "Подтверди действие кнопкой ниже.", false).await;
        } else {
            answer_cb(
                bot,
                q,
                "⚠️ Не удалось открыть подтверждение. Открой карточку заново.",
                true,
            )
            .await;
        }
        return;
    }

    let outcome = execute_action(bot, db, &a, &view).await;
    let render = build_card_render(bot, db, cfg, a.user_id, a.chat_id, actor_owner).await;
    apply_text_and_keyboard(bot, q, &render.text, render.keyboard).await;
    answer_cb(bot, q, &outcome.text, outcome.alert).await;
}

// ============================================================
// Валидация и выполнение действий
// ============================================================

struct ActionOutcome {
    text: String,
    alert: bool,
}

impl ActionOutcome {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            alert: false,
        }
    }

    fn err(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            alert: true,
        }
    }
}

/// Проверки до выполнения (и до показа подтверждения): известное действие,
/// права на глобал-бан, наличие чата, защита владельца/Shield/неприкасаемого.
async fn validate_action(
    db: &Database,
    cfg: &Config,
    actor: u64,
    actor_owner: bool,
    a: &ActionRef,
) -> Result<(), ActionOutcome> {
    if !is_known_op(&a.op) {
        return Err(ActionOutcome::err("⚠️ Неизвестное действие Apex ID."));
    }
    if matches!(a.op.as_str(), "gban" | "gunban") && !actor_owner {
        return Err(ActionOutcome::err(
            "⛔ Глобал-бан доступен только владельцу Apex.",
        ));
    }
    if op_requires_chat(&a.op) && a.chat_id.is_none() {
        return Err(ActionOutcome::err(format!(
            "⚠️ Нужен чат: /id {} <chat_id>",
            a.user_id
        )));
    }

    let moderation = matches!(a.op.as_str(), "warn" | "ban" | "gban")
        || MUTE_OPS.iter().any(|(o, _, _)| *o == a.op);
    if moderation {
        if a.user_id == actor {
            return Err(ActionOutcome::err(
                "⚠️ Нельзя применить это действие к самому себе.",
            ));
        }
        if is_owner_check(a.user_id, cfg, db).await {
            return Err(ActionOutcome::err(
                "👑 Владелец Apex защищён от этого действия.",
            ));
        }
        if db.is_shield_user(a.user_id).await {
            return Err(ActionOutcome::err("🛡 Пользователь под защитой Shield."));
        }
        if db.is_holy_immune(a.user_id).await {
            return Err(ActionOutcome::err(
                "👑 Неприкасаемый: иммунитет запрещает действие.",
            ));
        }
    }

    Ok(())
}

async fn set_vip_flag(db: &Database, user_id: u64, enabled: bool) -> bool {
    let changed = {
        let mut data = db.data.write().await;
        if enabled {
            data.vip_users.insert(user_id)
        } else {
            data.vip_users.remove(&user_id)
        }
    };
    if changed {
        db.save().await;
    }
    changed
}

fn record_name(view: &CardView) -> String {
    let name = view.display_name.trim();
    if name.is_empty() {
        format!("ID {}", view.snapshot.user_id)
    } else {
        name.to_string()
    }
}

async fn execute_action(
    bot: &Bot,
    db: &Database,
    a: &ActionRef,
    view: &CardView,
) -> ActionOutcome {
    let uid = a.user_id;

    // ── Монеты ───────────────────────────────────────────────
    if let Some((_, delta)) = COIN_OPS.iter().find(|(o, _)| *o == a.op) {
        let previous = view.snapshot.coins;
        let new_balance = db.add_balance(uid, *delta).await;
        if *delta > 0 {
            return ActionOutcome::ok(format!(
                "💰 Начислено +{} 🪙 · баланс: {}",
                fmt_int(*delta),
                fmt_int(new_balance)
            ));
        }
        let wanted = delta.unsigned_abs() as i64;
        let taken = previous.max(0).min(wanted);
        if taken == 0 {
            return ActionOutcome::ok(format!(
                "💰 Списывать нечего · баланс: {}",
                fmt_int(new_balance)
            ));
        }
        return ActionOutcome::ok(format!(
            "💰 Списано {} 🪙 · баланс: {}",
            fmt_int(taken),
            fmt_int(new_balance)
        ));
    }

    // ── Снежинки ─────────────────────────────────────────────
    if let Some((_, amount)) = SNOW_OPS.iter().find(|(o, _)| *o == a.op) {
        let new_total = db.add_winter_points(uid, *amount).await;
        let available = db.get_snow_balance(uid).await;
        return ActionOutcome::ok(format!(
            "❄️ Начислено +{} · баланс: {} ❄️ (всего заработано: {})",
            amount,
            fmt_int(available as i64),
            fmt_int(new_total as i64)
        ));
    }

    // ── Варны ────────────────────────────────────────────────
    if a.op == "warn" {
        let cid = a.chat_id.unwrap_or(0);
        let count = db
            .add_warn(
                uid,
                cid,
                "Apex ID: ручной варн администратора".to_string(),
            )
            .await;
        return ActionOutcome::ok(format!("⚠️ Выдан варн · всего в чате: {}", count));
    }
    if a.op == "warnreset" {
        let cid = a.chat_id.unwrap_or(0);
        if view.snapshot.warns == 0 {
            return ActionOutcome::ok("ℹ️ Варнов и так нет.");
        }
        db.reset_warns(uid, cid).await;
        return ActionOutcome::ok(format!(
            "🕊 Варны сброшены (было {}).",
            view.snapshot.warns
        ));
    }

    // ── Мут ──────────────────────────────────────────────────
    if let Some((_, secs, label)) = MUTE_OPS.iter().find(|(o, _, _)| *o == a.op) {
        let cid = a.chat_id.unwrap_or(0);
        let until_ts = Utc::now().timestamp() + *secs;
        let Some(until_dt) = DateTime::<Utc>::from_timestamp(until_ts, 0) else {
            return ActionOutcome::err("❌ Не удалось рассчитать время мута.");
        };
        let request = bot
            .restrict_chat_member(ChatId(cid), UserId(uid), ChatPermissions::empty())
            .until_date(until_dt);
        return match request.await {
            Ok(_) => {
                let name = record_name(view);
                db.record_mute(cid, uid, &name, until_ts).await;
                ActionOutcome::ok(format!(
                    "🔇 Мут на {} выдан · до {}",
                    label,
                    fmt_ts(until_ts)
                ))
            }
            Err(e) => ActionOutcome::err(format!(
                "❌ Не удалось выдать мут: {}",
                short_tg_error(&e)
            )),
        };
    }
    if a.op == "unmute" {
        let cid = a.chat_id.unwrap_or(0);
        return match bot
            .restrict_chat_member(ChatId(cid), UserId(uid), member_permissions())
            .await
        {
            Ok(_) => {
                db.remove_active_mute(cid, uid).await;
                ActionOutcome::ok("🔊 Мут снят, права писать восстановлены.")
            }
            Err(e) => ActionOutcome::err(format!(
                "❌ Не удалось снять мут: {}",
                short_tg_error(&e)
            )),
        };
    }

    // ── Бан в чате ───────────────────────────────────────────
    if a.op == "ban" {
        let cid = a.chat_id.unwrap_or(0);
        // Идемпотентность: повторный клик по подтверждению не должен звать бан
        // заново, если пользователь уже забанен.
        if let Ok(member) = bot.get_chat_member(ChatId(cid), UserId(uid)).await {
            if matches!(member.kind, ChatMemberKind::Banned(_)) {
                return ActionOutcome::ok("ℹ️ Пользователь уже забанен в этом чате.");
            }
        }
        return match bot.ban_chat_member(ChatId(cid), UserId(uid)).await {
            Ok(_) => {
                db.remove_active_mute(cid, uid).await;
                ActionOutcome::ok("🔨 Пользователь забанен в чате.")
            }
            Err(e) => ActionOutcome::err(format!(
                "❌ Не удалось забанить: {}",
                short_tg_error(&e)
            )),
        };
    }
    if a.op == "unban" {
        let cid = a.chat_id.unwrap_or(0);
        return match bot.unban_chat_member(ChatId(cid), UserId(uid)).await {
            Ok(_) => ActionOutcome::ok("🕊 Пользователь разбанен в чате."),
            Err(e) => ActionOutcome::err(format!(
                "❌ Не удалось разбанить: {}",
                short_tg_error(&e)
            )),
        };
    }

    // ── Глобал-бан (только владелец, после подтверждения) ────
    if a.op == "gban" {
        db.add_global_ban(uid).await;
        let mut note = String::new();
        if let Some(cid) = a.chat_id {
            match bot.ban_chat_member(ChatId(cid), UserId(uid)).await {
                Ok(_) => {
                    db.remove_active_mute(cid, uid).await;
                    note = " В целевом чате забанен сразу.".to_string();
                }
                Err(e) => {
                    note = format!(
                        " В целевом чате бан не удался: {}.",
                        short_tg_error(&e)
                    );
                }
            }
        }
        return ActionOutcome::ok(format!(
            "🌐 Глобал-бан выдан.{} В остальных чатах — при следующем сообщении.",
            note
        ));
    }
    if a.op == "gunban" {
        let removed = db.remove_global_ban(uid).await;
        return if removed {
            ActionOutcome::ok("🌐 Глобал-бан снят. Локальные баны в чатах остаются.")
        } else {
            ActionOutcome::ok("ℹ️ Пользователь не был в глобальном бан-листе.")
        };
    }

    // ── Доверие / VIP ────────────────────────────────────────
    if a.op == "trust" {
        db.trust_user(uid).await;
        return ActionOutcome::ok("🤝 Доверие выдано.");
    }
    if a.op == "untrust" {
        let removed = db.untrust_user(uid).await;
        return if removed {
            ActionOutcome::ok("🚫 Доверие снято.")
        } else {
            ActionOutcome::ok("ℹ️ Пользователь не в списке доверия (Shield/владелец не снимаются).")
        };
    }
    if a.op == "vip" || a.op == "unvip" {
        let enable = a.op == "vip";
        let changed = set_vip_flag(db, uid, enable).await;
        return match (enable, changed) {
            (true, true) => ActionOutcome::ok("⭐ VIP выдан."),
            (true, false) => ActionOutcome::ok("ℹ️ VIP уже был выдан."),
            (false, true) => ActionOutcome::ok("☆ VIP снят."),
            (false, false) => ActionOutcome::ok("ℹ️ VIP и так не был выдан."),
        };
    }

    // ── Титулы ───────────────────────────────────────────────
    if let Some((key, label)) = title_for_op(&a.op) {
        db.grant_snow_title(uid, key).await;
        return ActionOutcome::ok(format!("🎖 Титул «{}» выдан и надет.", label));
    }
    if a.op == "untitle" {
        let changed = db.set_snow_active_title(uid, None).await;
        return if changed {
            ActionOutcome::ok("🎭 Активный титул снят (остался в коллекции).")
        } else {
            ActionOutcome::ok("ℹ️ Активный титул и так не надет.")
        };
    }

    ActionOutcome::err("⚠️ Неизвестное действие Apex ID.")
}

// ============================================================
// Тесты (без сети)
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;
    use teloxide::types::InlineKeyboardButtonKind;

    fn callbacks(keyboard: &InlineKeyboardMarkup) -> Vec<String> {
        keyboard
            .inline_keyboard
            .iter()
            .flatten()
            .filter_map(|b| match &b.kind {
                InlineKeyboardButtonKind::CallbackData(data) => Some(data.clone()),
                _ => None,
            })
            .collect()
    }

    fn base_snapshot() -> Snapshot {
        Snapshot {
            user_id: 42,
            chat_id: -1_001_234_567_890,
            messages: 42,
            coins: 1200,
            snow_earned: 80,
            snow_spent: 50,
            warns: 2,
            mute_until: Some(1_800_003_600),
            active_title: Some("snowbird".to_string()),
            owned_titles: vec!["keeper".to_string(), "snowbird".to_string()],
            trusted: true,
            vip: false,
            shield: false,
            global_banned: false,
            is_owner: false,
            is_admin: false,
            roles: Vec::new(),
            first_seen: 1_700_000_000,
            last_seen: 1_799_900_000,
            reputation: 5,
            holy_until: None,
            clown_until: None,
            polite_until: None,
            voice_ban_until: None,
            sticker_ban_until: None,
            snow_shield_until: None,
            rank: Some(crate::profile::RankInfo { rank: 7, total: 100 }),
            managed_chat_title: Some("Тестовый чат".to_string()),
        }
    }

    fn base_view() -> CardView {
        CardView {
            snapshot: base_snapshot(),
            display_name: "Иван".to_string(),
            username: Some("ivan".to_string()),
            chat_title: "Тестовый чат".to_string(),
            trust_score: 87,
            now: 1_800_000_000,
        }
    }

    // ── Парсинг команды ──────────────────────────────────────

    #[test]
    fn command_parsing_accepts_id_and_username() {
        let args = parse_command("/id 123456").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Id(123456)));
        assert_eq!(args.chat_id, None);

        let args = parse_command("/apexid @User_Name").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Username("user_name".to_string())));
        assert_eq!(args.chat_id, None);

        let args = parse_command("/досье 777 -1001234567890").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Id(777)));
        assert_eq!(args.chat_id, Some(-1_001_234_567_890));

        let args = parse_command("/whois@apex_bot ID 555").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Id(555)));
        assert_eq!(args.chat_id, None);
    }

    #[test]
    fn command_parsing_handles_links_and_id_prefix() {
        let args = parse_command("/id id12345").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Id(12345)));

        let args = parse_command("/id https://t.me/some_user?x=1").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Username("some_user".to_string())));

        let args = parse_command("/id t.me/Another_User").unwrap().unwrap();
        assert_eq!(args.target, Some(TargetRef::Username("another_user".to_string())));

        // `/id` без аргументов — валидная команда (таргет выбирает обработчик).
        let args = parse_command("/id").unwrap().unwrap();
        assert_eq!(args.target, None);
        assert_eq!(args.chat_id, None);
    }

    #[test]
    fn command_parsing_ignores_other_commands() {
        assert!(parse_command("/profile").is_none());
        assert!(parse_command("/idea 123").is_none());
        assert!(parse_command("/idle 123").is_none());
        assert!(parse_command("id 123").is_none());
        assert!(parse_command("").is_none());
        assert!(parse_command("/id@bot").unwrap().unwrap().target.is_none());
    }

    #[test]
    fn command_parsing_reports_bad_arguments() {
        assert!(parse_command("/id 0").unwrap().is_err());
        assert!(parse_command("/id -5").unwrap().is_err());
        assert!(parse_command("/id 10000000000000").unwrap().is_err()); // > USER_ID_MAX
        assert!(parse_command("/id 123 not-a-chat").unwrap().is_err());
        assert!(parse_command("/id 123 0").unwrap().is_err());
        assert!(parse_command("/id 123 456 789").unwrap().is_err());
        assert!(parse_command("/id abc").unwrap().is_err()); // username < 5
        assert!(parse_command("/id @bad-name").unwrap().is_err());
        assert!(parse_command("/id id").unwrap().is_err());
    }

    #[test]
    fn target_ref_parsing_accepts_valid_forms() {
        assert_eq!(parse_target_ref("123").unwrap(), TargetRef::Id(123));
        assert_eq!(parse_target_ref("9999999999999").unwrap(), TargetRef::Id(9_999_999_999_999));
        assert_eq!(parse_target_ref(" @User_Name ").unwrap(), TargetRef::Username("user_name".to_string()));
        assert_eq!(parse_target_ref("username").unwrap(), TargetRef::Username("username".to_string()));
        assert_eq!(parse_target_ref("id777").unwrap(), TargetRef::Id(777));
        assert_eq!(parse_target_ref("https://t.me/abcde?x=1").unwrap(), TargetRef::Username("abcde".to_string()));

        assert!(parse_target_ref("").is_err());
        assert!(parse_target_ref("0").is_err());
        assert!(parse_target_ref("10000000000000").is_err());
        assert!(parse_target_ref("-100123").is_err());
        assert!(parse_target_ref("abc").is_err());
        assert!(parse_target_ref("@bad-name").is_err());
    }

    #[test]
    fn pending_input_accepts_only_id_or_username() {
        assert_eq!(parse_pending_input("12345").unwrap(), TargetRef::Id(12345));
        assert_eq!(parse_pending_input("@User_Name").unwrap(), TargetRef::Username("user_name".to_string()));
        assert_eq!(parse_pending_input("ID 12345").unwrap(), TargetRef::Id(12345));
        assert_eq!(parse_pending_input(" id @Username ").unwrap(), TargetRef::Username("username".to_string()));

        assert!(parse_pending_input("").is_err());
        assert!(parse_pending_input("12345 -1001234567890").is_err());
        assert!(parse_pending_input("hello world").is_err());
        assert!(parse_pending_input("ID").is_err());
    }

    // ── Парсинг callback-данных ─────────────────────────────

    #[test]
    fn callback_parsing_roundtrip_and_validation() {
        let view = base_view();
        let kb = build_card_keyboard(&view, true);
        let cbs = callbacks(&kb);

        let coin = cbs.iter().find(|d| d.contains("_cp100_")).unwrap();
        let a = parse_action_ref(coin.strip_prefix("apexid_a_").unwrap()).unwrap();
        assert_eq!(a.chat_id, Some(-1_001_234_567_890));
        assert_eq!(a.user_id, 42);
        assert_eq!(a.op, "cp100");
        assert_eq!(a.sig.len(), SIG_LEN);
        assert_eq!(
            action_sig(&view.snapshot, a.chat_id, a.user_id, &a.op),
            a.sig
        );

        let picker = cbs.iter().find(|d| d.starts_with("apexid_t_")).unwrap();
        let (cid, uid, sig) = parse_picker_ref(picker.strip_prefix("apexid_t_").unwrap()).unwrap();
        assert_eq!(cid, Some(-1_001_234_567_890));
        assert_eq!(uid, 42);
        assert_eq!(action_sig(&view.snapshot, cid, uid, TITLES_ACTION), sig);

        let refresh = cbs.iter().find(|d| d.starts_with("apexid_r_")).unwrap();
        let (cid, uid) = parse_refresh_ref(refresh.strip_prefix("apexid_r_").unwrap()).unwrap();
        assert_eq!(cid, Some(-1_001_234_567_890));
        assert_eq!(uid, 42);

        assert_eq!(parse_open_ref("-1001234567890"), Some(-1_001_234_567_890));
        assert_eq!(parse_open_ref("0"), None);
        assert_eq!(parse_open_ref("abc"), None);

        // Битые данные не принимаются.
        assert!(parse_action_ref("abc_42_cp100_0123456789ab").is_none());
        assert!(parse_action_ref("-100_0_cp100_0123456789ab").is_none());
        assert!(parse_action_ref("-100_42_cp100_short").is_none());
        assert!(parse_action_ref("-100_42_../bad_0123456789ab").is_none());
        assert!(parse_refresh_ref("oops").is_none());
    }

    #[test]
    fn confirm_callbacks_parse_and_are_owner_only_in_keyboard() {
        let view = base_view();
        let owner_kb = build_card_keyboard(&view, true);
        let owner_cbs = callbacks(&owner_kb);
        assert!(owner_cbs.iter().any(|d| d.contains("_gban_")));
        assert!(!owner_cbs.iter().any(|d| d.contains("_gunban_")));

        let admin_kb = build_card_keyboard(&view, false);
        let admin_cbs = callbacks(&admin_kb);
        assert!(!admin_cbs.iter().any(|d| d.contains("_gban_") || d.contains("_gunban_")));

        let confirm_kb = build_confirm_keyboard(&view, "ban");
        let confirm_cbs = callbacks(&confirm_kb);
        let confirm = confirm_cbs.iter().find(|d| d.starts_with("apexid_c_")).unwrap();
        let a = parse_action_ref(confirm.strip_prefix("apexid_c_").unwrap()).unwrap();
        assert_eq!(a.op, "ban");
        assert_eq!(a.user_id, 42);
        assert_eq!(a.sig, action_sig(&view.snapshot, a.chat_id, a.user_id, "ban"));
        assert!(confirm_cbs.iter().any(|d| d.starts_with("apexid_r_")));
    }

    #[test]
    fn all_callbacks_fit_telegram_limit_even_for_max_ids() {
        for chat_id in [-CHAT_ID_MAX, CHAT_ID_MAX] {
            for actor_is_owner in [false, true] {
                let mut snapshot = base_snapshot();
                snapshot.user_id = USER_ID_MAX;
                snapshot.chat_id = chat_id;
                snapshot.mute_until = None;
                snapshot.active_title = Some("advent_keeper".to_string());
                snapshot.owned_titles = vec!["advent_keeper".to_string(), "snowbird".to_string()];
                snapshot.global_banned = false;
                let view = CardView {
                    snapshot,
                    display_name: "Максимальный пользователь".to_string(),
                    username: Some("max_user".to_string()),
                    chat_title: "Очень длинное название чата".to_string(),
                    trust_score: 50,
                    now: 1_800_000_000,
                };

                let mut keyboards = vec![
                    build_card_keyboard(&view, actor_is_owner),
                    build_title_picker_keyboard(&view),
                    build_confirm_keyboard(&view, "ban"),
                    build_confirm_keyboard(&view, "gban"),
                ];
                let mut banned_snapshot = view.snapshot.clone();
                banned_snapshot.global_banned = true;
                let mut banned_view = view.clone();
                banned_view.snapshot = banned_snapshot;
                keyboards.push(build_card_keyboard(&banned_view, true));

                for kb in keyboards {
                    for data in callbacks(&kb) {
                        assert!(!data.is_empty());
                        assert!(
                            data.len() <= 64,
                            "callback too long ({} bytes): {}",
                            data.len(),
                            data
                        );
                        assert!(data.starts_with("apexid_"), "callback prefix: {}", data);
                        let valid = if let Some(rest) = data.strip_prefix("apexid_a_") {
                            parse_action_ref(rest).is_some()
                        } else if let Some(rest) = data.strip_prefix("apexid_c_") {
                            parse_action_ref(rest).is_some()
                        } else if let Some(rest) = data.strip_prefix("apexid_t_") {
                            parse_picker_ref(rest).is_some()
                        } else if let Some(rest) = data.strip_prefix("apexid_r_") {
                            parse_refresh_ref(rest).is_some()
                        } else {
                            false
                        };
                        assert!(valid, "callback does not parse: {}", data);
                    }
                }
            }
        }
    }

    // ── Подпись состояния ────────────────────────────────────

    #[test]
    fn signature_is_deterministic_and_hex() {
        let s = base_snapshot();
        let a = action_sig(&s, Some(s.chat_id), s.user_id, "cp100");
        let b = action_sig(&s, Some(s.chat_id), s.user_id, "cp100");
        assert_eq!(a, b);
        assert_eq!(a.len(), SIG_LEN);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));

        // Другое действие / другой чат / другой пользователь — другая подпись.
        assert_ne!(a, action_sig(&s, Some(s.chat_id), s.user_id, "cp500"));
        assert_ne!(a, action_sig(&s, None, s.user_id, "cp100"));
        assert_ne!(a, action_sig(&s, Some(s.chat_id), s.user_id + 1, "cp100"));
    }

    #[test]
    fn signature_invalidates_stale_buttons_after_state_change() {
        let s = base_snapshot();
        let old = action_sig(&s, Some(s.chat_id), s.user_id, "cp100");

        // Первый клик начислил +100 — старый callback больше не валиден.
        let mut after_coins = s.clone();
        after_coins.coins += 100;
        assert_ne!(
            old,
            action_sig(&after_coins, Some(s.chat_id), s.user_id, "cp100")
        );

        // Варн, мут, титул, доверие, VIP, глобал-бан тоже меняют подпись.
        let mut after_warn = s.clone();
        after_warn.warns += 1;
        assert_ne!(old, action_sig(&after_warn, Some(s.chat_id), s.user_id, "cp100"));

        let mut after_mute = s.clone();
        after_mute.mute_until = None;
        assert_ne!(old, action_sig(&after_mute, Some(s.chat_id), s.user_id, "cp100"));

        let mut after_title = s.clone();
        after_title.active_title = None;
        assert_ne!(old, action_sig(&after_title, Some(s.chat_id), s.user_id, "cp100"));

        let mut after_trust = s.clone();
        after_trust.trusted = false;
        assert_ne!(old, action_sig(&after_trust, Some(s.chat_id), s.user_id, "cp100"));

        let mut after_vip = s.clone();
        after_vip.vip = true;
        assert_ne!(old, action_sig(&after_vip, Some(s.chat_id), s.user_id, "cp100"));

        let mut after_gban = s.clone();
        after_gban.global_banned = true;
        assert_ne!(old, action_sig(&after_gban, Some(s.chat_id), s.user_id, "cp100"));

        // Активность (сообщения/даты/репутация) не должна «старить» кнопки.
        let mut after_activity = s.clone();
        after_activity.messages += 5;
        after_activity.last_seen += 60;
        after_activity.reputation += 10;
        assert_eq!(
            old,
            action_sig(&after_activity, Some(s.chat_id), s.user_id, "cp100")
        );
    }

    // ── Отрисовка карточки ──────────────────────────────────

    #[test]
    fn card_shows_all_main_sections() {
        let view = base_view();
        let card = render_card(&view);

        assert!(card.contains("APEX ID"));
        assert!(card.contains("Иван"));
        assert!(card.contains("@ivan"));
        assert!(card.contains("<code>42</code>"));
        assert!(card.contains("tg://user?id=42"));
        assert!(card.contains("Доверенный"));

        // Активность.
        assert!(card.contains("Сообщений: <b>42</b>"));
        assert!(card.contains("в топе: <b>#7 из 100</b>"));
        assert!(card.contains("Уровень 3/10 · Участник"));
        assert!(card.contains("до следующего уровня: 28 сообщ."));

        // Экономика.
        assert!(card.contains("Монеты: <b>1 200</b>"));
        assert!(card.contains("Снежинки: <b>30</b>"));
        assert!(card.contains("всего заработано: 80"));
        assert!(card.contains("Репутация: <b>+5</b>"));
        assert!(card.contains("Надет титул: <b>❄️ Снегирь</b>"));
        assert!(card.contains("Купленные титулы (2)"));
        assert!(card.contains("🎄 Хранитель Ёлки"));

        // Статусы и чат.
        assert!(card.contains("Trust score: <b>87/100</b>"));
        assert!(card.contains("Глобал-бан: <b>нет</b>"));
        assert!(card.contains("Тестовый чат"));
        assert!(card.contains("Варны: <b>2</b>"));
        assert!(card.contains("Мут: 🔇 активен до"));

        // Мусорные/служебные поля не должны протекать в текст.
        assert!(!card.contains("managed_chat_title"));
    }

    #[test]
    fn card_without_chat_asks_for_chat_and_hides_chat_actions() {
        let mut view = base_view();
        view.snapshot.chat_id = 0;
        view.snapshot.warns = 0;
        view.snapshot.mute_until = None;
        view.chat_title = String::new();

        let card = render_card(&view);
        assert!(card.contains("Чат не выбран"));
        assert!(card.contains("Укажи чат"));
        assert!(card.contains("/id 42 &lt;chat_id&gt;"));
        assert!(!card.contains("Варны:"));
        assert!(!card.contains("Мут:"));

        let kb = build_card_keyboard(&view, false);
        let cbs = callbacks(&kb);
        assert!(cbs.iter().any(|d| d.contains("_cp100_")));
        assert!(cbs.iter().any(|d| d.contains("_sp10_")));
        assert!(cbs.iter().any(|d| d.starts_with("apexid_t_")));
        assert!(!cbs.iter().any(|d| d.contains("_warn_")));
        assert!(!cbs.iter().any(|d| d.contains("_warnreset_")));
        assert!(!cbs.iter().any(|d| d.contains("_m1h_")));
        assert!(!cbs.iter().any(|d| d.contains("_ban_")));
        // Владелец всё ещё может выдать глобал-бан без чата.
        let owner_cbs = callbacks(&build_card_keyboard(&view, true));
        assert!(owner_cbs.iter().any(|d| d.contains("_gban_")));
    }

    #[test]
    fn card_escapes_dynamic_html() {
        let mut view = base_view();
        view.display_name = "<b>Bad</b> & <script>alert(1)</script>".to_string();
        view.username = Some("evil\"><script>".to_string());
        view.chat_title = "<i>chat</i>".to_string();
        view.snapshot.roles = vec!["<b>role</b>".to_string()];
        view.snapshot.active_title = Some("<y>".to_string());
        view.snapshot.owned_titles = vec!["<x>".to_string()];

        let card = render_card(&view);
        assert!(!card.contains("<script>"));
        assert!(!card.contains("<i>chat</i>"));
        assert!(!card.contains("<b>Bad</b>"));
        assert!(card.contains("&lt;script&gt;"));
        assert!(card.contains("&lt;i&gt;chat&lt;/i&gt;"));
        assert!(card.contains("&lt;b&gt;role&lt;/b&gt;"));
        assert!(card.contains("&lt;x&gt;"));
        assert!(card.contains("&lt;y&gt;"));
        assert!(card.contains("&amp;"));

        let picker = render_title_picker(&view);
        assert!(!picker.contains("<script>"));
        assert!(picker.contains("&lt;script&gt;"));
    }

    #[test]
    fn card_shows_expired_mute_as_inactive_and_flags_special_statuses() {
        let mut view = base_view();
        view.snapshot.mute_until = Some(1_799_999_000);
        view.snapshot.clown_until = Some(1_800_000_600);
        view.snapshot.snow_shield_until = Some(1_800_000_700);
        view.snapshot.holy_until = Some(-1);
        view.snapshot.vip = true;
        view.snapshot.global_banned = true;
        view.snapshot.is_admin = true;
        view.snapshot.roles = vec!["owner".to_string(), "moderator".to_string()];

        let card = render_card(&view);
        assert!(card.contains("запись истекла"));
        assert!(card.contains("🤡 Клоун-мод до"));
        assert!(card.contains("❄️ Снежный щит до"));
        assert!(card.contains("Неприкасаемый (навсегда)"));
        assert!(card.contains("Глобал-бан: <b>да</b>"));
        assert!(card.contains("⭐ VIP"));
        assert!(card.contains("🛠 Админ бота"));
        assert!(card.contains("Роли: moderator"));
        assert!(!card.contains("Роли: owner"));
    }

    #[test]
    fn owner_card_shows_owner_badge_without_holy_duplicate() {
        let mut view = base_view();
        view.snapshot.is_owner = true;
        view.snapshot.is_admin = true;
        view.snapshot.shield = true;
        view.snapshot.trusted = false;
        view.snapshot.holy_until = Some(-1);
        let card = render_card(&view);
        assert!(card.contains("👑 Владелец"));
        assert!(!card.contains("🛠 Админ бота"));
        assert!(!card.contains("Неприкасаемый"));
        assert!(card.contains("🛡 Shield"));
    }

    #[test]
    fn title_picker_marks_owned_and_active_titles() {
        let view = base_view();
        let text = render_title_picker(&view);
        assert!(text.contains("Титулы · Apex ID"));
        assert!(text.contains("Сейчас надет"));
        assert!(text.contains("Снегирь"));
        assert!(text.contains("Хранитель Ёлки"));

        let kb = build_title_picker_keyboard(&view);
        let cbs = callbacks(&kb);
        let titles = grantable_titles();
        for (idx, _) in titles.iter().enumerate() {
            let op = format!("_t{}_", idx);
            assert!(
                cbs.iter().any(|d| d.starts_with("apexid_a_") && d.contains(&op)),
                "no button for title index {}",
                idx
            );
        }
        assert!(cbs.iter().any(|d| d.contains("_untitle_")));
        assert!(cbs.iter().any(|d| d.starts_with("apexid_r_")));

        let labels: Vec<&str> = kb
            .inline_keyboard
            .iter()
            .flatten()
            .map(|b| b.text.as_str())
            .collect();
        assert!(labels.iter().any(|l| l.starts_with("✅ ") && l.contains("Снегирь")));
        assert!(labels.iter().any(|l| l.starts_with("🎖 ") && l.contains("Хранитель Ёлки")));

        // Без активного титула кнопки «снять» нет.
        let mut no_active = base_view();
        no_active.snapshot.active_title = None;
        let no_active_cbs = callbacks(&build_title_picker_keyboard(&no_active));
        assert!(!no_active_cbs.iter().any(|d| d.contains("_untitle_")));
    }

    #[test]
    fn confirm_screen_mentions_target_chat_and_buttons() {
        let view = base_view();
        let ban = render_confirm(&view, "ban");
        assert!(ban.contains("Подтверждение: бан в чате"));
        assert!(ban.contains("Иван"));
        assert!(ban.contains("<code>42</code>"));
        assert!(ban.contains("Тестовый чат"));
        assert!(ban.contains("Разбанить"));
        assert!(!ban.contains("глобальный бан-лист"));

        let gban = render_confirm(&view, "gban");
        assert!(gban.to_lowercase().contains("глобальный бан"));
        assert!(gban.contains("глобальный бан-лист Apex"));
        assert!(gban.contains("при следующем сообщении"));

        let kb = build_confirm_keyboard(&view, "ban");
        let cbs = callbacks(&kb);
        assert!(cbs.iter().any(|d| d.starts_with("apexid_c_") && d.contains("_ban_")));
        assert!(cbs.iter().any(|d| d.starts_with("apexid_r_")));
    }

    // ── Вспомогательные функции и списки действий ───────────

    #[test]
    fn formatting_helpers() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(999), "999");
        assert_eq!(fmt_int(1000), "1 000");
        assert_eq!(fmt_int(1200), "1 200");
        assert_eq!(fmt_int(1234567), "1 234 567");
        assert_eq!(fmt_int(-1234567), "-1 234 567");
        assert_eq!(fmt_ts(0), "—");
        assert_eq!(fmt_ts(-10), "—");
        assert_eq!(fmt_signed(5), "+5");
        assert_eq!(fmt_signed(0), "0");
        assert_eq!(fmt_signed(-7), "-7");
    }

    #[test]
    fn action_lists_are_consistent() {
        assert_eq!(COIN_OPS.len(), 5);
        assert_eq!(SNOW_OPS.len(), 3);
        assert_eq!(MUTE_OPS.len(), 4);

        for (op, _) in COIN_OPS {
            assert!(is_known_op(op), "coin op {} unknown", op);
            assert!(!op_requires_chat(op));
        }
        for (op, _) in SNOW_OPS {
            assert!(is_known_op(op));
            assert!(!op_requires_chat(op));
        }
        for (op, _, _) in MUTE_OPS {
            assert!(is_known_op(op));
            assert!(op_requires_chat(op));
        }
        for op in [
            "warn", "warnreset", "unmute", "ban", "unban", "gban", "gunban", "trust",
            "untrust", "vip", "unvip", "untitle",
        ] {
            assert!(is_known_op(op), "op {} unknown", op);
        }
        assert!(op_requires_chat("ban"));
        assert!(op_requires_chat("unban"));
        assert!(op_requires_chat("warn"));
        assert!(op_requires_chat("warnreset"));
        assert!(!op_requires_chat("gban"));
        assert!(!op_requires_chat("trust"));
        assert!(is_destructive("ban"));
        assert!(is_destructive("gban"));
        assert!(!is_destructive("unban"));

        assert!(!is_known_op("dropdb"));
        assert!(!is_known_op("titles"));
        assert!(!is_known_op("t999"));
    }

    #[test]
    fn title_ops_map_to_grantable_titles() {
        let titles = grantable_titles();
        assert!(!titles.is_empty());
        assert_eq!(titles[0].0, "snowbird");
        assert!(titles.iter().any(|(key, _)| *key == snowshop::ADVENT_TITLE_KEY));

        for (idx, (key, label)) in titles.iter().enumerate() {
            let op = title_op_for_index(idx);
            let found = title_for_op(&op).expect("title op must resolve");
            assert_eq!(found.0, *key);
            assert_eq!(found.1, *label);
            assert!(is_known_op(&op));
            assert!(!op_requires_chat(&op));
        }
        assert!(title_for_op("t999").is_none());
        assert!(title_for_op("trust").is_none());
        assert!(title_for_op("").is_none());
    }

    #[test]
    fn usage_and_pending_prompts_are_html_safe() {
        let usage = usage_text(Some("<bad> & error"));
        assert!(usage.contains("Apex ID"));
        assert!(usage.contains("&lt;bad&gt; &amp; error"));
        assert!(usage.contains("/id 123456789"));
        assert!(usage.contains("&lt;ID | @username&gt; [chat_id]"));

        let prompt = pending_target_prompt(Some("<script>chat</script>"), -1001234567890);
        assert!(prompt.contains("Apex ID"));
        assert!(prompt.contains("&lt;script&gt;chat&lt;/script&gt;"));
        assert!(prompt.contains("<code>-1001234567890</code>"));
        assert!(prompt.contains("/cancel"));
        assert!(!prompt.contains("<script>"));

        let no_chat = pending_target_prompt(None, 0);
        assert!(no_chat.contains("не выбран"));
    }
}
