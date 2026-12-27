//! AI-дайджест и AI-ассистент администратора (`/digest`, `/ask`).
//!
//! Команды доступны только администраторам (владельцы, глобальные админы и
//! разблокированные PM-админы) и только в личном чате с ботом. Модуль не
//! читает личные переписки и не отправляет ничего в группы: контекст строится
//! только из агрегированных счётчиков, активных мутов, событий, дней рождения
//! и подтверждённых администраторами пропусков ИИ.
//!
//! Все исходящие сообщения уходят через [`AutoDeleteSendExt::send_message_auto`]
//! (автоудаление через 10 минут) с `ParseMode::Html`; весь динамический текст
//! экранируется через [`crate::logger::html_escape`].
//!
//! Синтаксис:
//! * `/digest` — основной чат (`cfg.default_chat_id`) или все чаты, если он не задан;
//! * `/digest all` — сводка по всем чатам;
//! * `/digest <chat_id>` — по выбранному чату;
//! * `/ask <вопрос>` — вопрос по основному чату / всем чатам;
//! * `/ask all | <вопрос>` — по всем чатам;
//! * `/ask <chat_id> | <вопрос>` (или `/ask <chat_id> <вопрос>`) — по выбранному чату.
//!
//! У команд допускается суффикс имени бота: `/digest@apex_bot`, `/ask@apex_bot ...`.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::{AiMissedExample, AppData, BirthdayEntry, ChatEvent, Database, ManagedChat};
use crate::logger::html_escape;
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeZone, Utc};
use std::collections::HashMap;
use teloxide::prelude::*;
use teloxide::types::ParseMode;

// ============================================================================
// Константы
// ============================================================================

/// Дневные счётчики бота ведутся по фиксированному UTC+2 (см. `db::current_stats_day`).
const TZ_OFFSET_SECS: i32 = 2 * 3600;
const DAY_SECS: i64 = 24 * 60 * 60;

/// Жёсткий предел длины HTML-сообщения `/digest` (лимит Telegram — 4096).
const DIGEST_MSG_LIMIT: usize = 3400;
/// Жёсткий предел длины HTML-сообщения `/ask`.
const ASK_MSG_LIMIT: usize = 3450;
/// Бюджет детерминированной части дайджеста до AI-комментария.
const DIGEST_BODY_BUDGET: usize = 2300;
/// Максимум символов AI-комментария к дайджесту.
const DIGEST_AI_COMMENT_CHARS: usize = 700;
/// Максимум символов AI-ответа в `/ask` (groq уже режет до ~2200).
const ASK_AI_ANSWER_CHARS: usize = 2200;
/// Максимум символов DATA-блока, который уходит в AI.
const AI_CONTEXT_BUDGET: usize = 9000;

const MAX_QUOTE_CHARS: usize = 120;
const MAX_NOTE_CHARS: usize = 100;
const MAX_NAME_CHARS: usize = 40;
const MAX_USERNAME_CHARS: usize = 32;
const MAX_TITLE_CHARS: usize = 60;
const MAX_EVENT_TITLE_CHARS: usize = 60;
const MAX_BIRTHDAY_NAME_CHARS: usize = 64;
const MAX_QUESTION_CHARS: usize = 200;
const BIRTHDAY_LOOKAHEAD_DAYS: i64 = 7;

// Сколько записей показываем в HTML-дайджесте.
const DIGEST_MAX_MUTES: usize = 5;
const DIGEST_MAX_TOP: usize = 5;
const DIGEST_MAX_MISSED: usize = 2;
const DIGEST_MAX_EVENTS: usize = 2;
const DIGEST_MAX_BIRTHDAYS_TODAY: usize = 3;
const DIGEST_MAX_BIRTHDAYS_UPCOMING: usize = 3;

// Сколько записей показываем в DATA-блоке для AI.
const CONTEXT_MAX_MUTES: usize = 10;
const CONTEXT_MAX_TOP: usize = 8;
const CONTEXT_MAX_MISSED: usize = 5;
const CONTEXT_MAX_EVENTS: usize = 4;
const CONTEXT_MAX_BIRTHDAYS_TODAY: usize = 5;
const CONTEXT_MAX_BIRTHDAYS_UPCOMING: usize = 5;
const CONTEXT_GLOBAL_MAX_MUTES: usize = 12;
const CONTEXT_GLOBAL_MAX_MISSED: usize = 8;

const DIGEST_AI_PROMPT: &str = "Сделай краткий дайджест по данным выше (2–4 предложения): \
что главное за сегодня, кого мутили, какие были жалобы и что ИИ мог пропустить. \
Не выдумывай чисел и фактов, опирайся только на блок ДАННЫЕ.";

const ADMIN_AI_HELP: &str = "<b>📊 /digest</b> — дайджест за сегодня\n\
• <code>/digest</code> — основной чат (или все чаты, если основной не задан)\n\
• <code>/digest all</code> — по всем чатам\n\
• <code>/digest &lt;chat_id&gt;</code> — по выбранному чату\n\n\
<b>🤖 /ask</b> — вопрос ИИ по статистике и модерации\n\
• <code>/ask &lt;вопрос&gt;</code> — по основному чату / всем чатам\n\
• <code>/ask all | &lt;вопрос&gt;</code> — по всем чатам\n\
• <code>/ask &lt;chat_id&gt; | &lt;вопрос&gt;</code> — по выбранному чату\n\
• <code>/ask &lt;chat_id&gt; &lt;вопрос&gt;</code> — тоже по выбранному чату\n\n\
<i>Пример: /ask -1001234567890 | кто был в муте за сутки?</i>\n\
<i>Если вопрос начинается с числа — отделите его от chat_id знаком «|».</i>\n\
<i>Команды работают только в ЛС бота. Сообщения удаляются через 10 минут.</i>";

// ============================================================================
// Разбор команд (чистые функции, покрыты тестами)
// ============================================================================

/// Выбранный администратором чат (или цель по умолчанию).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChatTarget {
    /// Основной чат из `cfg.default_chat_id`, иначе все чаты.
    Default,
    /// Все известные боту чаты.
    All,
    /// Конкретный чат по ID.
    Chat(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdminCommandKind {
    Digest,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageProblem {
    DigestTarget,
    EmptyQuestion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedAdminCommand {
    Digest { target: ChatTarget },
    Ask { target: ChatTarget, question: String },
    Invalid { kind: AdminCommandKind, problem: UsageProblem },
}

fn resolve_target(target: ChatTarget, default_chat_id: Option<i64>) -> ChatTarget {
    match target {
        ChatTarget::Default => default_chat_id
            .map(ChatTarget::Chat)
            .unwrap_or(ChatTarget::All),
        other => other,
    }
}

/// `all` / `все` / `всё` → все чаты; ненулевое целое → ID чата.
fn parse_target_token(token: &str) -> Option<ChatTarget> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let lower = token.to_lowercase();
    if lower == "all" || lower == "все" || lower == "всё" {
        return Some(ChatTarget::All);
    }
    match token.parse::<i64>() {
        Ok(id) if id != 0 => Some(ChatTarget::Chat(id)),
        _ => None,
    }
}

/// Возвращает `None`, если текст вообще не является командой `/digest` или `/ask`.
/// Для любой команды с этими именами (включая неверные аргументы) возвращает `Some`.
fn parse_admin_command(text: &str) -> Option<ParsedAdminCommand> {
    let trimmed = text.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next()?.trim();
    let rest = parts.next().unwrap_or("").trim();
    let head = head.strip_prefix('/')?;
    // `/digest@apex_bot` → `digest`.
    let command = head
        .split('@')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match command.as_str() {
        "digest" => Some(parse_digest_args(rest)),
        "ask" => Some(parse_ask_args(rest)),
        _ => None,
    }
}

fn parse_digest_args(rest: &str) -> ParsedAdminCommand {
    let rest = rest.trim();
    if rest.is_empty() {
        return ParsedAdminCommand::Digest {
            target: ChatTarget::Default,
        };
    }
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 1 {
        return ParsedAdminCommand::Invalid {
            kind: AdminCommandKind::Digest,
            problem: UsageProblem::DigestTarget,
        };
    }
    match parse_target_token(tokens[0]) {
        Some(target) => ParsedAdminCommand::Digest { target },
        None => ParsedAdminCommand::Invalid {
            kind: AdminCommandKind::Digest,
            problem: UsageProblem::DigestTarget,
        },
    }
}

fn parse_ask_args(rest: &str) -> ParsedAdminCommand {
    let rest = rest.trim();
    if rest.is_empty() {
        return ParsedAdminCommand::Invalid {
            kind: AdminCommandKind::Ask,
            problem: UsageProblem::EmptyQuestion,
        };
    }
    // `/ask | вопрос` — без явного чата.
    if let Some(after) = rest.strip_prefix('|') {
        return ask_or_empty(ChatTarget::Default, after);
    }
    // `/ask all | вопрос`, `/ask <chat_id> | вопрос` (в т.ч. без пробелов у «|»).
    if let Some((before, after)) = rest.split_once('|') {
        if let Some(target) = parse_target_token(before) {
            return ask_or_empty(target, after);
        }
    }
    // `/ask <chat_id> вопрос`, `/ask all вопрос`.
    let (first, after) = match rest.split_once(char::is_whitespace) {
        Some((f, a)) => (f, a.trim()),
        None => (rest, ""),
    };
    if let Some(target) = parse_target_token(first) {
        return ask_or_empty(target, after);
    }
    // Обычный вопрос без указания чата.
    ParsedAdminCommand::Ask {
        target: ChatTarget::Default,
        question: rest.to_string(),
    }
}

fn ask_or_empty(target: ChatTarget, question: &str) -> ParsedAdminCommand {
    let question = question.trim();
    if question.is_empty() {
        ParsedAdminCommand::Invalid {
            kind: AdminCommandKind::Ask,
            problem: UsageProblem::EmptyQuestion,
        }
    } else {
        ParsedAdminCommand::Ask {
            target,
            question: question.to_string(),
        }
    }
}

fn usage_text(kind: AdminCommandKind, problem: UsageProblem) -> String {
    let warning = match (kind, problem) {
        (AdminCommandKind::Digest, UsageProblem::DigestTarget) => {
            "⚠️ Не понял, какой чат указан. Используйте <code>/digest</code>, \
             <code>/digest all</code> или <code>/digest &lt;chat_id&gt;</code>."
        }
        (AdminCommandKind::Ask, UsageProblem::EmptyQuestion) => {
            "⚠️ Напишите вопрос после команды, например: <code>/ask кто был в муте?</code>"
        }
        _ => "⚠️ Неверный формат команды.",
    };
    format!("{warning}\n\n{ADMIN_AI_HELP}")
}

// ============================================================================
// Снимок данных для дайджеста / контекста AI
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum DigestScope {
    Chat(i64),
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MuteInfo {
    user_id: u64,
    name: String,
    /// 0 — навсегда, иначе unix-время окончания.
    until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveUserInfo {
    name: String,
    count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MissedInfo {
    text: String,
    note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EventInfo {
    title: String,
    starts_at: i64,
    going: u32,
    maybe: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BirthdayInfo {
    name: String,
    day: u8,
    month: u8,
    /// 0 — сегодня, 1..=7 — в ближайшие дни.
    days_until: i64,
}

/// Все данные по одному чату, уже приведённые к безопасному виду (обрезаны
/// длинные строки, отфильтровано «за 24 часа» и т.п.).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChatDigest {
    chat_id: i64,
    title: String,
    messages_today: u32,
    violations_deleted_today: u32,
    voices_today: u32,
    reports_today: u32,
    mutes_today: u32,
    warns_today: u32,
    active_mutes: Vec<MuteInfo>,
    top_active: Vec<ActiveUserInfo>,
    missed_24h: Vec<MissedInfo>,
    events_upcoming: Vec<EventInfo>,
    birthdays_today: Vec<BirthdayInfo>,
    birthdays_upcoming: Vec<BirthdayInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DigestData {
    scope: DigestScope,
    chats: Vec<ChatDigest>,
    total_known_users: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Totals {
    messages: u64,
    deleted: u64,
    voices: u64,
    reports: u64,
    mutes: u64,
    warns: u64,
    active_mutes: u64,
    missed: u64,
    active_chats: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LoadError {
    ChatNotFound(i64),
    NoChats,
}

// ============================================================================
// Время и строки
// ============================================================================

fn utc_plus_2() -> FixedOffset {
    FixedOffset::east_opt(TZ_OFFSET_SECS).expect("UTC+2 — корректный часовой пояс")
}

fn local_dt(ts: i64) -> DateTime<FixedOffset> {
    Utc.timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(|| {
            Utc.timestamp_opt(0, 0)
                .single()
                .expect("unix epoch всегда корректен")
        })
        .with_timezone(&utc_plus_2())
}

/// Дневной ключ статистики по UTC+2 (тот же формат, что `db::current_stats_day`).
fn stats_day_for(ts: i64) -> String {
    local_dt(ts).format("%Y-%m-%d").to_string()
}

/// «27.12 18:00» в текущем году, иначе «27.12.2027 18:00» (UTC+2).
fn format_moment(ts: i64, now_ts: i64) -> String {
    let dt = local_dt(ts);
    let now = local_dt(now_ts);
    if dt.year() == now.year() {
        dt.format("%d.%m %H:%M").to_string()
    } else {
        dt.format("%d.%m.%Y %H:%M").to_string()
    }
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    let s = s.trim();
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn join_limited(items: &[String], limit: usize) -> String {
    let mut out = items
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    let rest = items.len().saturating_sub(limit);
    if rest > 0 {
        if !out.is_empty() {
            out.push_str("; ");
        }
        out.push_str(&format!("и ещё {}", rest));
    }
    out
}

/// Аккуратно обрезает HTML до `max_chars` символов: не разрывает теги и
/// HTML-сущности, добавляет «…» и закрывает незакрытые теги из нашего
/// ограниченного набора (`b`, `i`, `code`, `blockquote`). Результат может быть
/// длиннее `max_chars` на длину закрывающих тегов (не более ~25 символов).
fn truncate_html(html: &str, max_chars: usize) -> String {
    if html.chars().count() <= max_chars {
        return html.to_string();
    }
    let budget = max_chars.saturating_sub(1);
    let mut out = String::new();
    let mut stack: Vec<&'static str> = Vec::new();
    let mut iter = html.char_indices().peekable();
    let mut used = 0usize;

    while let Some((idx, ch)) = iter.next() {
        if ch == '<' {
            if let Some(rel_end) = html[idx..].find('>') {
                let tag_end = idx + rel_end + 1;
                let raw = &html[idx..tag_end];
                let raw_len = raw.chars().count();
                if used + raw_len > budget {
                    break;
                }
                let is_closing = raw.starts_with("</");
                let name = raw
                    .trim_matches(|c| c == '<' || c == '>' || c == '/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let close_tag = match name.as_str() {
                    "b" => Some("</b>"),
                    "i" => Some("</i>"),
                    "code" => Some("</code>"),
                    "blockquote" => Some("</blockquote>"),
                    _ => None,
                };
                out.push_str(raw);
                used += raw_len;
                if let Some(close) = close_tag {
                    if is_closing {
                        if let Some(pos) = stack.iter().rposition(|t| *t == close) {
                            stack.truncate(pos);
                        }
                    } else if !raw.ends_with("/>") {
                        stack.push(close);
                    }
                }
                while let Some(&(next_idx, _)) = iter.peek() {
                    if next_idx < tag_end {
                        iter.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        // HTML-сущность (&amp;, &lt;, &gt;) считаем одним атомом.
        if ch == '&' {
            if let Some(rel_semi) = html[idx..].find(';') {
                if rel_semi <= 10 {
                    let ent_end = idx + rel_semi + 1;
                    let ent = &html[idx..ent_end];
                    let ent_len = ent.chars().count();
                    if used + ent_len > budget {
                        break;
                    }
                    out.push_str(ent);
                    used += ent_len;
                    while let Some(&(next_idx, _)) = iter.peek() {
                        if next_idx < ent_end {
                            iter.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        if used + 1 > budget {
            break;
        }
        out.push(ch);
        used += 1;
    }

    out.push('…');
    while let Some(close) = stack.pop() {
        out.push_str(close);
    }
    out
}

// ============================================================================
// Чтение `db.data` и сбор снимка
// ============================================================================

fn display_name(data: &AppData, user_id: u64, fallback: Option<&str>) -> String {
    let first_name = data
        .user_first_names
        .get(&user_id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let username = data
        .user_usernames
        .get(&user_id)
        .map(|s| s.trim().trim_start_matches('@'))
        .filter(|s| !s.is_empty());
    match (first_name, username) {
        (Some(name), Some(uname)) => format!(
            "{} (@{})",
            clip_chars(name, MAX_NAME_CHARS),
            clip_chars(uname, MAX_USERNAME_CHARS)
        ),
        (Some(name), None) => clip_chars(name, MAX_NAME_CHARS),
        (None, Some(uname)) => format!("@{}", clip_chars(uname, MAX_USERNAME_CHARS)),
        (None, None) => match fallback.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => clip_chars(name, MAX_NAME_CHARS),
            None => format!("ID {}", user_id),
        },
    }
}

fn birthday_label(entry: &BirthdayEntry) -> String {
    let name = {
        let raw = entry.display_name.trim();
        if raw.is_empty() {
            format!("ID {}", entry.user_id)
        } else {
            clip_chars(raw, MAX_NAME_CHARS)
        }
    };
    match entry
        .username
        .as_deref()
        .map(|u| u.trim().trim_start_matches('@'))
        .filter(|u| !u.is_empty())
    {
        Some(uname) => format!("{} (@{})", name, clip_chars(uname, MAX_USERNAME_CHARS)),
        None => name,
    }
}

/// Сколько дней осталось до дня рождения (0 — сегодня). Учитывает переход
/// через год и 29 февраля (ищет ближайший корректный год в пределах двух лет).
fn days_until_birthday(day: u8, month: u8, today: NaiveDate) -> Option<i64> {
    let day = day as u32;
    let month = month as u32;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    for add_years in 0..=2 {
        let year = today.year() + add_years;
        let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
            continue;
        };
        if date >= today {
            return Some((date - today).num_days());
        }
    }
    None
}

fn build_chat_digest(
    data: &AppData,
    chat: &ManagedChat,
    now_ts: i64,
    since_24h: i64,
) -> ChatDigest {
    let stats_day_matches = data.stats_day == stats_day_for(now_ts);
    let daily = |map: &HashMap<i64, u32>| -> u32 {
        if stats_day_matches {
            map.get(&chat.id).copied().unwrap_or(0)
        } else {
            0
        }
    };
    let messages_today = daily(&data.stats_messages_today);
    let violations_deleted_today = daily(&data.stats_spam_deleted);
    let voices_today = daily(&data.stats_voices_transcribed);
    let reports_today = daily(&data.stats_reports_today);
    let mutes_today = daily(&data.stats_mutes_today);
    let warns_today = daily(&data.stats_warns_today);

    // Активные муты: ключ `"{chat_id}_{user_id}"` → (имя, until_ts).
    let mute_prefix = format!("{}_", chat.id);
    let mut active_mutes: Vec<MuteInfo> = data
        .active_mutes
        .iter()
        .filter_map(|(key, (name, until))| {
            let uid = key.strip_prefix(&mute_prefix)?.parse::<u64>().ok()?;
            if *until != 0 && *until <= now_ts {
                return None;
            }
            Some(MuteInfo {
                user_id: uid,
                name: display_name(data, uid, Some(name)),
                until: *until,
            })
        })
        .collect();
    active_mutes.sort_by(|a, b| {
        a.until
            .cmp(&b.until)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.user_id.cmp(&b.user_id))
    });

    // Топ активности за сегодня: ключ `"{chat_id}:{user_id}"`.
    let top_prefix = format!("{}:", chat.id);
    let mut top_counts: Vec<(u64, u32)> = if stats_day_matches {
        data.stats_active_today
            .iter()
            .filter_map(|(key, &count)| {
                let uid = key.strip_prefix(&top_prefix)?.parse::<u64>().ok()?;
                if count == 0 {
                    None
                } else {
                    Some((uid, count))
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    top_counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_active: Vec<ActiveUserInfo> = top_counts
        .into_iter()
        .map(|(uid, count)| ActiveUserInfo {
            name: display_name(data, uid, None),
            count,
        })
        .collect();

    // Подтверждённые администраторами пропуски ИИ за последние 24 часа.
    let mut missed: Vec<&AiMissedExample> = data
        .ai_missed_examples
        .iter()
        .filter(|e| e.chat_id == chat.id && e.added_at >= since_24h)
        .collect();
    missed.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.text.cmp(&b.text)));
    let missed_24h: Vec<MissedInfo> = missed
        .into_iter()
        .map(|e| MissedInfo {
            text: clip_chars(&single_line(&e.text), MAX_QUOTE_CHARS),
            note: clip_chars(&single_line(&e.note), MAX_NOTE_CHARS),
        })
        .collect();

    // Ближайшие события чата.
    let mut events: Vec<&ChatEvent> = data
        .events
        .values()
        .filter(|e| e.chat_id == chat.id && e.starts_at >= now_ts)
        .collect();
    events.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    });
    let events_upcoming: Vec<EventInfo> = events
        .into_iter()
        .map(|e| EventInfo {
            title: clip_chars(&single_line(&e.title), MAX_EVENT_TITLE_CHARS),
            starts_at: e.starts_at,
            going: e.rsvps.values().filter(|r| r.status == "go").count() as u32,
            maybe: e.rsvps.values().filter(|r| r.status == "maybe").count() as u32,
        })
        .collect();

    // Дни рождения: сегодня и в ближайшие 7 дней.
    let today = local_dt(now_ts).date_naive();
    let mut birthdays_today: Vec<BirthdayInfo> = Vec::new();
    let mut birthdays_upcoming: Vec<BirthdayInfo> = Vec::new();
    for entry in data.birthdays.values().filter(|b| b.chat_id == chat.id) {
        let Some(days_until) = days_until_birthday(entry.day, entry.month, today) else {
            continue;
        };
        let info = BirthdayInfo {
            name: birthday_label(entry),
            day: entry.day,
            month: entry.month,
            days_until,
        };
        if days_until == 0 {
            birthdays_today.push(info);
        } else if days_until <= BIRTHDAY_LOOKAHEAD_DAYS {
            birthdays_upcoming.push(info);
        }
    }
    birthdays_today.sort_by(|a, b| a.name.cmp(&b.name));
    birthdays_upcoming.sort_by(|a, b| {
        a.days_until
            .cmp(&b.days_until)
            .then_with(|| a.name.cmp(&b.name))
    });

    ChatDigest {
        chat_id: chat.id,
        title: chat.title.clone(),
        messages_today,
        violations_deleted_today,
        voices_today,
        reports_today,
        mutes_today,
        warns_today,
        active_mutes,
        top_active,
        missed_24h,
        events_upcoming,
        birthdays_today,
        birthdays_upcoming,
    }
}

fn activity_rank(c: &ChatDigest) -> u64 {
    let daily = c.messages_today as u64
        + 20 * (c.violations_deleted_today as u64
            + c.reports_today as u64
            + c.mutes_today as u64
            + c.warns_today as u64);
    let signals = 12 * c.missed_24h.len() as u64
        + 10 * c.active_mutes.len() as u64
        + 8 * (c.birthdays_today.len() as u64 + c.birthdays_upcoming.len() as u64)
        + 6 * c.events_upcoming.len() as u64;
    daily + signals
}

/// В режиме «все чаты» сначала показываем самые «горячие» чаты.
fn sort_chats_for_display(chats: &mut Vec<ChatDigest>) {
    chats.sort_by(|a, b| {
        activity_rank(b)
            .cmp(&activity_rank(a))
            .then_with(|| b.messages_today.cmp(&a.messages_today))
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
}

async fn load_digest_data(
    db: &Database,
    target: ChatTarget,
    default_chat_id: Option<i64>,
    now_ts: i64,
) -> Result<DigestData, LoadError> {
    let resolved = resolve_target(target, default_chat_id);
    let data = db.data.read().await;
    let since = now_ts - DAY_SECS;
    let total_known_users = data.user_last_seen.len();
    match resolved {
        ChatTarget::All => {
            if data.chats.is_empty() {
                return Err(LoadError::NoChats);
            }
            let mut chats: Vec<ChatDigest> = data
                .chats
                .values()
                .map(|chat| build_chat_digest(&data, chat, now_ts, since))
                .collect();
            sort_chats_for_display(&mut chats);
            Ok(DigestData {
                scope: DigestScope::All,
                chats,
                total_known_users,
            })
        }
        ChatTarget::Chat(chat_id) => {
            let Some(chat) = data.chats.get(&chat_id) else {
                return Err(LoadError::ChatNotFound(chat_id));
            };
            let digest = build_chat_digest(&data, chat, now_ts, since);
            Ok(DigestData {
                scope: DigestScope::Chat(chat_id),
                chats: vec![digest],
                total_known_users,
            })
        }
        ChatTarget::Default => unreachable!("resolve_target не возвращает Default"),
    }
}

fn aggregate(data: &DigestData) -> Totals {
    let mut totals = Totals::default();
    for c in &data.chats {
        totals.messages += c.messages_today as u64;
        totals.deleted += c.violations_deleted_today as u64;
        totals.voices += c.voices_today as u64;
        totals.reports += c.reports_today as u64;
        totals.mutes += c.mutes_today as u64;
        totals.warns += c.warns_today as u64;
        totals.active_mutes += c.active_mutes.len() as u64;
        totals.missed += c.missed_24h.len() as u64;
        if c.messages_today > 0
            || c.violations_deleted_today > 0
            || c.voices_today > 0
            || c.reports_today > 0
            || c.mutes_today > 0
            || c.warns_today > 0
        {
            totals.active_chats += 1;
        }
    }
    totals
}

fn load_error_html(err: &LoadError) -> String {
    match err {
        LoadError::ChatNotFound(chat_id) => format!(
            "⚠️ Чат <code>{}</code> не найден в базе бота. \
             Проверьте ID или используйте <code>/digest all</code>.",
            chat_id
        ),
        LoadError::NoChats => {
            "ℹ️ Пока нет данных: бот ещё не добавлен ни в один чат.".to_string()
        }
    }
}

// ============================================================================
// Подписи для вывода (plain text; для HTML экранируются целиком)
// ============================================================================

fn format_mute(m: &MuteInfo, now_ts: i64) -> String {
    let name = clip_chars(&m.name, MAX_NAME_CHARS);
    if m.until == 0 {
        format!("{} — навсегда", name)
    } else {
        format!("{} — до {}", name, format_moment(m.until, now_ts))
    }
}

fn format_active_user(u: &ActiveUserInfo) -> String {
    format!("{} — {}", clip_chars(&u.name, MAX_NAME_CHARS), u.count)
}

fn format_missed(m: &MissedInfo) -> String {
    let text = clip_chars(&single_line(&m.text), MAX_QUOTE_CHARS);
    let note = clip_chars(&single_line(&m.note), MAX_NOTE_CHARS);
    if note.is_empty() {
        format!("«{}»", text)
    } else {
        format!("«{}» — {}", text, note)
    }
}

fn format_event(e: &EventInfo, now_ts: i64) -> String {
    let mut out = format!(
        "«{}» — {}",
        clip_chars(&single_line(&e.title), MAX_EVENT_TITLE_CHARS),
        format_moment(e.starts_at, now_ts)
    );
    if e.going > 0 || e.maybe > 0 {
        out.push_str(&format!(" (идут: {}, возможно: {})", e.going, e.maybe));
    }
    out
}

fn birthday_name(b: &BirthdayInfo) -> String {
    clip_chars(&b.name, MAX_BIRTHDAY_NAME_CHARS)
}

fn format_birthday_today(b: &BirthdayInfo) -> String {
    birthday_name(b)
}

fn format_birthday_upcoming(b: &BirthdayInfo) -> String {
    format!(
        "{} — {:02}.{:02} (через {} дн.)",
        birthday_name(b),
        b.day,
        b.month,
        b.days_until
    )
}

fn scope_label(data: &DigestData) -> String {
    match data.scope {
        DigestScope::Chat(_) => data
            .chats
            .first()
            .map(|c| format!("Чат «{}» ({})", clip_chars(&c.title, MAX_TITLE_CHARS), c.chat_id))
            .unwrap_or_else(|| "Чат".to_string()),
        DigestScope::All => format!("Все чаты ({})", data.chats.len()),
    }
}

// ============================================================================
// DATA-блок для AI (обычный текст)
// ============================================================================

fn render_chat_context_block(c: &ChatDigest, now_ts: i64) -> String {
    let mut out = String::new();
    out.push_str(&format!("=== ЧАТ: «{}» (id: {}) ===\n", clip_chars(&c.title, MAX_TITLE_CHARS), c.chat_id));
    out.push_str(&format!("Сообщений сегодня: {}\n", c.messages_today));
    out.push_str(&format!(
        "Удалено нарушений/спама сегодня: {}; голосовых расшифровано: {}\n",
        c.violations_deleted_today, c.voices_today
    ));
    out.push_str(&format!("Жалоб/репортов сегодня: {}\n", c.reports_today));
    out.push_str(&format!(
        "Мутов сегодня: {}; предупреждений сегодня: {}\n",
        c.mutes_today, c.warns_today
    ));

    if c.active_mutes.is_empty() {
        out.push_str("Активные муты сейчас: нет\n");
    } else {
        let items: Vec<String> = c
            .active_mutes
            .iter()
            .map(|m| format_mute(m, now_ts))
            .collect();
        out.push_str(&format!(
            "Активные муты сейчас ({}): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_MUTES)
        ));
    }

    if c.top_active.is_empty() {
        out.push_str("Топ активности сегодня: нет данных\n");
    } else {
        let items: Vec<String> = c.top_active.iter().map(format_active_user).collect();
        out.push_str(&format!(
            "Топ активности сегодня ({} чел.): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_TOP)
        ));
    }

    if c.missed_24h.is_empty() {
        out.push_str("Пропуски ИИ за 24ч: нет\n");
    } else {
        let items: Vec<String> = c.missed_24h.iter().map(format_missed).collect();
        out.push_str(&format!(
            "Пропуски ИИ за 24ч ({}): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_MISSED)
        ));
    }

    if c.events_upcoming.is_empty() {
        out.push_str("События ближайшие: нет\n");
    } else {
        let items: Vec<String> = c
            .events_upcoming
            .iter()
            .map(|e| format_event(e, now_ts))
            .collect();
        out.push_str(&format!(
            "События ближайшие ({}): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_EVENTS)
        ));
    }

    if c.birthdays_today.is_empty() {
        out.push_str("Дни рождения сегодня: нет\n");
    } else {
        let items: Vec<String> = c.birthdays_today.iter().map(format_birthday_today).collect();
        out.push_str(&format!(
            "Дни рождения сегодня ({}): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_BIRTHDAYS_TODAY)
        ));
    }

    if c.birthdays_upcoming.is_empty() {
        out.push_str("Дни рождения в ближайшие 7 дней: нет\n");
    } else {
        let items: Vec<String> = c
            .birthdays_upcoming
            .iter()
            .map(format_birthday_upcoming)
            .collect();
        out.push_str(&format!(
            "Дни рождения в ближайшие 7 дней ({}): {}\n",
            items.len(),
            join_limited(&items, CONTEXT_MAX_BIRTHDAYS_UPCOMING)
        ));
    }
    out
}

/// Собирает компактный DATA-блок для `groq::ask_admin_question`. Общий бюджет
/// `budget` символов; в режиме «все чаты» сначала идут итоги и глобальные
/// списки мутов/пропусков, затем подробности по самым активным чатам.
fn render_ai_context_budgeted(data: &DigestData, now_ts: i64, budget: usize) -> String {
    let now = local_dt(now_ts);
    let since = now_ts - DAY_SECS;
    let mut out = String::new();
    out.push_str("ДАННЫЕ БОТА APEX SENTINEL (только для администратора)\n");
    out.push_str(&format!(
        "Сейчас: {} (UTC+2). Дневные счётчики: за {} (UTC+2). Пропуски ИИ: за последние 24ч (с {}).\n",
        now.format("%d.%m.%Y %H:%M"),
        stats_day_for(now_ts),
        local_dt(since).format("%d.%m.%Y %H:%M"),
    ));
    out.push_str(&format!("Область: {}\n", scope_label(data)));
    out.push_str(&format!(
        "Пользователей в базе бота: {}\n",
        data.total_known_users
    ));

    if matches!(data.scope, DigestScope::All) {
        let totals = aggregate(data);
        out.push_str(&format!(
            "ИТОГО ПО ВСЕМ ЧАТАМ: сообщений сегодня {}; удалено нарушений/спама {}; \
             голосовых расшифровано {}; жалоб/репортов {}; мутов {}; предупреждений {}; \
             пропусков ИИ за 24ч {}; активных мутов сейчас {}; активных чатов {} из {}.\n",
            totals.messages,
            totals.deleted,
            totals.voices,
            totals.reports,
            totals.mutes,
            totals.warns,
            totals.missed,
            totals.active_mutes,
            totals.active_chats,
            data.chats.len()
        ));

        let mut mute_items: Vec<String> = Vec::new();
        let mut missed_items: Vec<String> = Vec::new();
        for c in &data.chats {
            let chat_title = clip_chars(&c.title, 30);
            for m in &c.active_mutes {
                mute_items.push(format!("[{}] {}", chat_title, format_mute(m, now_ts)));
            }
            for m in &c.missed_24h {
                missed_items.push(format!("[{}] {}", chat_title, format_missed(m)));
            }
        }
        if mute_items.is_empty() {
            out.push_str("Активные муты сейчас (все чаты): нет\n");
        } else {
            out.push_str(&format!(
                "Активные муты сейчас (все чаты, {}): {}\n",
                mute_items.len(),
                join_limited(&mute_items, CONTEXT_GLOBAL_MAX_MUTES)
            ));
        }
        if missed_items.is_empty() {
            out.push_str("Пропуски ИИ за 24ч (все чаты): нет\n");
        } else {
            out.push_str(&format!(
                "Пропуски ИИ за 24ч (все чаты, {}): {}\n",
                missed_items.len(),
                join_limited(&missed_items, CONTEXT_GLOBAL_MAX_MISSED)
            ));
        }
    }
    out.push('\n');

    let mut included = 0usize;
    for c in &data.chats {
        let block = render_chat_context_block(c, now_ts);
        // Хотя бы один чат включаем всегда (для одиночного чата это гарантирует,
        // что контекст не останется пустым).
        if included > 0 && out.chars().count() + block.chars().count() > budget {
            break;
        }
        out.push_str(&block);
        out.push('\n');
        included += 1;
    }
    if included < data.chats.len() {
        out.push_str(&format!(
            "... ещё {} чат(ов) не вошли в контекст из-за ограничения размера; \
             их суммарные показатели учтены в ИТОГО выше.\n",
            data.chats.len() - included
        ));
    }
    out.trim_end().to_string()
}

fn render_ai_context(data: &DigestData, now_ts: i64) -> String {
    render_ai_context_budgeted(data, now_ts, AI_CONTEXT_BUDGET)
}

// ============================================================================
// HTML-дайджест (детерминированная часть + комментарий ИИ)
// ============================================================================

fn render_chat_block_html(c: &ChatDigest, now_ts: i64, index: Option<usize>) -> String {
    let title = html_escape(&clip_chars(&c.title, MAX_TITLE_CHARS));
    let mut out = String::new();
    match index {
        Some(i) => out.push_str(&format!("\n<b>{}. {}</b> · <code>{}</code>\n", i, title, c.chat_id)),
        None => out.push_str(&format!("\n<b>{}</b> · <code>{}</code>\n", title, c.chat_id)),
    }
    out.push_str(&format!(
        "Сообщений: {} · удалено: {} · голос.: {}\n",
        c.messages_today, c.violations_deleted_today, c.voices_today
    ));
    out.push_str(&format!(
        "Жалобы: {} · муты: {} · предупреждения: {}\n",
        c.reports_today, c.mutes_today, c.warns_today
    ));

    if c.active_mutes.is_empty() {
        out.push_str("🔇 Активные муты: нет\n");
    } else {
        let items: Vec<String> = c
            .active_mutes
            .iter()
            .map(|m| html_escape(&format_mute(m, now_ts)))
            .collect();
        out.push_str(&format!(
            "🔇 Активные муты ({}): {}\n",
            items.len(),
            join_limited(&items, DIGEST_MAX_MUTES)
        ));
    }

    if c.top_active.is_empty() {
        out.push_str("🏆 Топ активности: нет данных\n");
    } else {
        let items: Vec<String> = c
            .top_active
            .iter()
            .map(|u| html_escape(&format_active_user(u)))
            .collect();
        out.push_str(&format!(
            "🏆 Топ активности: {}\n",
            join_limited(&items, DIGEST_MAX_TOP)
        ));
    }

    if c.missed_24h.is_empty() {
        out.push_str("🧠 Пропуски ИИ за 24ч: нет\n");
    } else {
        let items: Vec<String> = c
            .missed_24h
            .iter()
            .map(|m| html_escape(&format_missed(m)))
            .collect();
        out.push_str(&format!(
            "🧠 Пропуски ИИ за 24ч ({}): {}\n",
            items.len(),
            join_limited(&items, DIGEST_MAX_MISSED)
        ));
    }

    if !c.events_upcoming.is_empty() {
        let items: Vec<String> = c
            .events_upcoming
            .iter()
            .map(|e| html_escape(&format_event(e, now_ts)))
            .collect();
        out.push_str(&format!(
            "📅 События: {}\n",
            join_limited(&items, DIGEST_MAX_EVENTS)
        ));
    }

    if !c.birthdays_today.is_empty() {
        let items: Vec<String> = c
            .birthdays_today
            .iter()
            .map(|b| html_escape(&format_birthday_today(b)))
            .collect();
        out.push_str(&format!(
            "🎂 Дни рождения сегодня: {}\n",
            join_limited(&items, DIGEST_MAX_BIRTHDAYS_TODAY)
        ));
    }

    if !c.birthdays_upcoming.is_empty() {
        let items: Vec<String> = c
            .birthdays_upcoming
            .iter()
            .map(|b| html_escape(&format_birthday_upcoming(b)))
            .collect();
        out.push_str(&format!(
            "🎂 Дни рождения скоро: {}\n",
            join_limited(&items, DIGEST_MAX_BIRTHDAYS_UPCOMING)
        ));
    }
    out
}

/// Детерминированная HTML-сводка (без AI-комментария). В режиме «все чаты»
/// подробные блоки добавляются, пока помещаются в `DIGEST_BODY_BUDGET`.
fn render_digest_html(data: &DigestData, now_ts: i64) -> String {
    let now = local_dt(now_ts);
    let mut out = String::new();
    out.push_str("<b>📊 AI-дайджест Apex Sentinel</b>\n");
    out.push_str(&format!(
        "<i>{} · UTC+2 · счётчики за сегодня</i>\n",
        now.format("%d.%m.%Y")
    ));
    match data.scope {
        DigestScope::All => {
            let totals = aggregate(data);
            out.push_str(&format!(
                "<b>Все чаты: {}</b> (активных сегодня: {}) · пользователей в базе бота: {}\n",
                data.chats.len(),
                totals.active_chats,
                data.total_known_users
            ));
            out.push_str(&format!(
                "<b>Итого:</b> сообщений {} · удалено {} · жалоб {} · мутов {} · предупреждений {} · пропусков ИИ {}\n",
                totals.messages,
                totals.deleted,
                totals.reports,
                totals.mutes,
                totals.warns,
                totals.missed
            ));
            let mut included = 0usize;
            for (idx, chat) in data.chats.iter().enumerate() {
                let block = render_chat_block_html(chat, now_ts, Some(idx + 1));
                // Первый (самый активный) чат показываем всегда; итоговый лимит
                // длины всё равно гарантирован `finish_digest_html`.
                if included > 0 && out.chars().count() + block.chars().count() > DIGEST_BODY_BUDGET {
                    break;
                }
                out.push_str(&block);
                included += 1;
            }
            let remaining = data.chats.len().saturating_sub(included);
            if remaining > 0 {
                out.push_str(&format!(
                    "\n… и ещё {} чат(ов) — уточните: <code>/digest &lt;chat_id&gt;</code>\n",
                    remaining
                ));
            }
        }
        DigestScope::Chat(_) => {
            if let Some(chat) = data.chats.first() {
                out.push_str(&format!(
                    "Чат: <b>{}</b> · <code>{}</code> · пользователей в базе бота: {}\n",
                    html_escape(&clip_chars(&chat.title, MAX_TITLE_CHARS)),
                    chat.chat_id,
                    data.total_known_users
                ));
                out.push_str(&render_chat_block_html(chat, now_ts, None));
            }
        }
    }
    out.trim_end().to_string()
}

/// Добавляет AI-комментарий (или пометку о его недоступности) и гарантирует
/// итоговый лимит длины `DIGEST_MSG_LIMIT`.
fn finish_digest_html(deterministic: &str, ai_comment: Option<&str>) -> String {
    let mut out = deterministic.trim_end().to_string();
    let comment = ai_comment
        .map(|c| clip_chars(c, DIGEST_AI_COMMENT_CHARS))
        .filter(|c| !c.is_empty());
    match comment {
        Some(comment) => {
            out.push_str("\n\n🤖 <b>Комментарий ИИ:</b>\n");
            out.push_str(&html_escape(&comment));
            out.push_str("\n<i>Ответ ИИ по данным бота — проверяйте важные выводы.</i>");
        }
        None => {
            out.push_str(
                "\n\n<i>ℹ️ AI-комментарий сейчас недоступен — показаны только точные счётчики.</i>",
            );
        }
    }
    truncate_html(&out, DIGEST_MSG_LIMIT)
}

// ============================================================================
// HTML для `/ask` (ответ, ошибка/фолбэк, краткая сводка)
// ============================================================================

fn render_short_stats_html(data: &DigestData) -> String {
    match data.scope {
        DigestScope::Chat(_) => match data.chats.first() {
            Some(c) => format!(
                "<b>{}</b> (<code>{}</code>)\n\
                 Сообщений: {} · удалено: {} · жалоб: {} · мутов: {} · предупреждений: {} · активных мутов: {}",
                html_escape(&clip_chars(&c.title, MAX_TITLE_CHARS)),
                c.chat_id,
                c.messages_today,
                c.violations_deleted_today,
                c.reports_today,
                c.mutes_today,
                c.warns_today,
                c.active_mutes.len()
            ),
            None => "Нет данных по чату.".to_string(),
        },
        DigestScope::All => {
            let totals = aggregate(data);
            format!(
                "Чатов: {} (активных сегодня: {})\n\
                 Сообщений: {} · удалено: {} · жалоб: {} · мутов: {} · предупреждений: {} · активных мутов: {}",
                data.chats.len(),
                totals.active_chats,
                totals.messages,
                totals.deleted,
                totals.reports,
                totals.mutes,
                totals.warns,
                totals.active_mutes
            )
        }
    }
}

fn render_ask_answer_html(
    data: &DigestData,
    now_ts: i64,
    question: &str,
    answer: &str,
) -> String {
    let now = local_dt(now_ts);
    let mut out = String::new();
    out.push_str("<b>🤖 AI-ассистент администратора</b>\n");
    out.push_str(&format!(
        "<i>{} · {} · UTC+2</i>\n",
        html_escape(&scope_label(data)),
        now.format("%d.%m.%Y")
    ));
    out.push_str(&format!(
        "❓ <i>{}</i>\n\n",
        html_escape(&clip_chars(&single_line(question), MAX_QUESTION_CHARS))
    ));
    out.push_str(&format!(
        "<blockquote>{}</blockquote>\n\n",
        html_escape(&clip_chars(answer.trim(), ASK_AI_ANSWER_CHARS))
    ));
    out.push_str("<i>⚠️ Ответ ИИ по данным бота — может быть неточным. Проверяйте важные выводы.</i>");
    truncate_html(&out, ASK_MSG_LIMIT)
}

fn render_ask_error_html(data: &DigestData, now_ts: i64) -> String {
    let now = local_dt(now_ts);
    let mut out = String::new();
    out.push_str("<b>🤖 AI-ассистент администратора</b>\n");
    out.push_str(&format!(
        "<i>{} · {} · UTC+2</i>\n\n",
        html_escape(&scope_label(data)),
        now.format("%d.%m.%Y")
    ));
    out.push_str("⚠️ <b>ИИ сейчас недоступен.</b> Не удалось получить ответ — попробуйте позже.\n\n");
    out.push_str("<b>Кратко по данным бота:</b>\n");
    out.push_str(&render_short_stats_html(data));
    out.push_str("\n<i>Точные счётчики бота без AI-обработки.</i>");
    truncate_html(&out, ASK_MSG_LIMIT)
}

// ============================================================================
// Обработчики команд
// ============================================================================

async fn handle_digest(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    target: ChatTarget,
) {
    let now = Utc::now().timestamp();
    let data = match load_digest_data(db, target, cfg.default_chat_id, now).await {
        Ok(data) => data,
        Err(err) => {
            let _ = bot
                .send_message_auto(msg.chat.id, load_error_html(&err))
                .parse_mode(ParseMode::Html)
                .await;
            return;
        }
    };

    let deterministic = render_digest_html(&data, now);
    let context = render_ai_context(&data, now);
    let provider = db.get_ai_provider().await;
    let local_model = db.get_local_ai_model().await;

    let comment = match crate::groq::ask_admin_question(
        http_client,
        &cfg.groq_api_key,
        &provider,
        &local_model,
        &context,
        DIGEST_AI_PROMPT,
    )
    .await
    {
        Ok(comment) if !comment.trim().is_empty() => Some(comment),
        Ok(_) => None,
        Err(err) => {
            log::warn!("admin_ai: /digest AI comment failed: {}", err);
            None
        }
    };

    let html = finish_digest_html(&deterministic, comment.as_deref());
    if let Err(err) = bot
        .send_message_auto(msg.chat.id, html)
        .parse_mode(ParseMode::Html)
        .await
    {
        log::warn!("admin_ai: failed to send /digest reply: {}", err);
    }
}

async fn handle_ask(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    target: ChatTarget,
    question: &str,
) {
    let now = Utc::now().timestamp();
    let data = match load_digest_data(db, target, cfg.default_chat_id, now).await {
        Ok(data) => data,
        Err(err) => {
            let _ = bot
                .send_message_auto(msg.chat.id, load_error_html(&err))
                .parse_mode(ParseMode::Html)
                .await;
            return;
        }
    };

    let context = render_ai_context(&data, now);
    let provider = db.get_ai_provider().await;
    let local_model = db.get_local_ai_model().await;

    let answer = match crate::groq::ask_admin_question(
        http_client,
        &cfg.groq_api_key,
        &provider,
        &local_model,
        &context,
        question,
    )
    .await
    {
        Ok(answer) if !answer.trim().is_empty() => Some(answer),
        Ok(_) => None,
        Err(err) => {
            log::warn!("admin_ai: /ask AI request failed: {}", err);
            None
        }
    };

    let html = match answer {
        Some(answer) => render_ask_answer_html(&data, now, question, &answer),
        None => render_ask_error_html(&data, now),
    };
    if let Err(err) = bot
        .send_message_auto(msg.chat.id, html)
        .parse_mode(ParseMode::Html)
        .await
    {
        log::warn!("admin_ai: failed to send /ask reply: {}", err);
    }
}

/// Точка входа из обработчика личных сообщений (вызывается до stealth-авторизации).
///
/// * Возвращает `false`, если текст не является командой `/digest` или `/ask`
///   (включая `/digest@bot`), либо если сообщение не из личного чата — тогда
///   обработчик продолжает обычную обработку.
/// * Для не-админа отвечает «⛔ Только для администраторов.» и возвращает `true`.
/// * Для админа выполняет команду (все отправки — через `send_message_auto` с
///   HTML-разметкой) и возвращает `true`.
pub async fn handle_private_admin_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    text: &str,
) -> bool {
    let Some(command) = parse_admin_command(text) else {
        return false;
    };
    // Никогда не отвечаем в группах: команда только для ЛС бота.
    if !msg.chat.is_private() {
        return false;
    }
    let Some(user) = msg.from.as_ref() else {
        return false;
    };
    let user_id = user.id.0;

    let is_admin = db.is_authorized(user_id).await || db.is_pm_authenticated(user_id).await;
    if !is_admin {
        let _ = bot
            .send_message_auto(msg.chat.id, "⛔ <b>Только для администраторов.</b>")
            .parse_mode(ParseMode::Html)
            .await;
        return true;
    }

    match command {
        ParsedAdminCommand::Digest { target } => {
            handle_digest(bot, msg, db, cfg, http_client, target).await;
        }
        ParsedAdminCommand::Ask { target, question } => {
            handle_ask(bot, msg, db, cfg, http_client, target, &question).await;
        }
        ParsedAdminCommand::Invalid { kind, problem } => {
            let reply = usage_text(kind, problem);
            let _ = bot
                .send_message_auto(msg.chat.id, reply)
                .parse_mode(ParseMode::Html)
                .await;
        }
    }
    true
}

// ============================================================================
// Тесты: только чистые функции, без сети и без Telegram API
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// 27.12.2026 12:00 по UTC+2.
    fn test_now() -> i64 {
        Utc.with_ymd_and_hms(2026, 12, 27, 10, 0, 0)
            .single()
            .expect("корректное тестовое время")
            .timestamp()
    }

    fn sample_chat(id: i64, title: &str) -> ChatDigest {
        ChatDigest {
            chat_id: id,
            title: title.to_string(),
            messages_today: 120,
            violations_deleted_today: 5,
            voices_today: 2,
            reports_today: 3,
            mutes_today: 1,
            warns_today: 2,
            active_mutes: vec![MuteInfo {
                user_id: 1,
                name: "Иван (@ivan)".to_string(),
                until: 0,
            }],
            top_active: vec![
                ActiveUserInfo {
                    name: "Иван (@ivan)".to_string(),
                    count: 30,
                },
                ActiveUserInfo {
                    name: "Пётр".to_string(),
                    count: 12,
                },
            ],
            missed_24h: vec![MissedInfo {
                text: "реклама казино <b>".to_string(),
                note: "подтверждено".to_string(),
            }],
            events_upcoming: vec![EventInfo {
                title: "Встреча".to_string(),
                starts_at: test_now() + 3600,
                going: 3,
                maybe: 1,
            }],
            birthdays_today: vec![BirthdayInfo {
                name: "Иван (@ivan)".to_string(),
                day: 27,
                month: 12,
                days_until: 0,
            }],
            birthdays_upcoming: vec![BirthdayInfo {
                name: "Пётр".to_string(),
                day: 28,
                month: 12,
                days_until: 1,
            }],
        }
    }

    fn sample_data() -> DigestData {
        DigestData {
            scope: DigestScope::Chat(-1_001_234_567_890),
            chats: vec![sample_chat(-1_001_234_567_890, "Тестовый <чат> & Co")],
            total_known_users: 42,
        }
    }

    fn assert_balanced_tags(html: &str) {
        for tag in ["b", "i", "code", "blockquote"] {
            let open = html.matches(&format!("<{tag}>")).count();
            let close = html.matches(&format!("</{tag}>")).count();
            assert_eq!(open, close, "несбалансированный <{tag}> в: {html}");
        }
    }

    // ------------------------- Разбор команд -------------------------

    #[test]
    fn parses_digest_commands() {
        use ChatTarget::*;
        use ParsedAdminCommand::*;

        assert_eq!(
            parse_admin_command("/digest"),
            Some(Digest { target: Default })
        );
        assert_eq!(
            parse_admin_command("  /digest@ApexBot  "),
            Some(Digest { target: Default })
        );
        assert_eq!(
            parse_admin_command("/digest all"),
            Some(Digest { target: All })
        );
        assert_eq!(
            parse_admin_command("/digest@apex_bot all"),
            Some(Digest { target: All })
        );
        assert_eq!(
            parse_admin_command("/digest ВСЕ"),
            Some(Digest { target: All })
        );
        assert_eq!(
            parse_admin_command("/digest -1001234567890"),
            Some(Digest {
                target: Chat(-1_001_234_567_890)
            })
        );
        assert_eq!(
            parse_admin_command("/digest 123"),
            Some(Digest { target: Chat(123) })
        );

        assert!(matches!(
            parse_admin_command("/digest 0"),
            Some(Invalid {
                kind: AdminCommandKind::Digest,
                problem: UsageProblem::DigestTarget
            })
        ));
        assert!(matches!(
            parse_admin_command("/digest foo"),
            Some(Invalid {
                kind: AdminCommandKind::Digest,
                ..
            })
        ));
        assert!(matches!(
            parse_admin_command("/digest all extra"),
            Some(Invalid {
                kind: AdminCommandKind::Digest,
                ..
            })
        ));
    }

    #[test]
    fn parses_ask_commands() {
        use ChatTarget::*;
        use ParsedAdminCommand::*;

        assert_eq!(
            parse_admin_command("/ask кто был в муте?"),
            Some(Ask {
                target: Default,
                question: "кто был в муте?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask@ApexBot  кто активнее всех?  "),
            Some(Ask {
                target: Default,
                question: "кто активнее всех?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask all | кто был в муте?"),
            Some(Ask {
                target: All,
                question: "кто был в муте?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask all кто был в муте?"),
            Some(Ask {
                target: All,
                question: "кто был в муте?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask -1001234567890 | что с жалобами?"),
            Some(Ask {
                target: Chat(-1_001_234_567_890),
                question: "что с жалобами?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask -1001234567890 что с жалобами?"),
            Some(Ask {
                target: Chat(-1_001_234_567_890),
                question: "что с жалобами?".to_string()
            })
        );
        // «|» может примыкать к chat_id / all без пробелов.
        assert_eq!(
            parse_admin_command("/ask -1001234567890|что с жалобами?"),
            Some(Ask {
                target: Chat(-1_001_234_567_890),
                question: "что с жалобами?".to_string()
            })
        );
        assert_eq!(
            parse_admin_command("/ask all|кто в муте?"),
            Some(Ask {
                target: All,
                question: "кто в муте?".to_string()
            })
        );
        // Вопрос, начинающийся с числа: «|» отделяет его от chat_id.
        assert_eq!(
            parse_admin_command("/ask | 5 сообщений за сегодня"),
            Some(Ask {
                target: Default,
                question: "5 сообщений за сегодня".to_string()
            })
        );
        // «|» внутри обычного вопроса не ломает разбор.
        assert_eq!(
            parse_admin_command("/ask кто в муте | и сколько?"),
            Some(Ask {
                target: Default,
                question: "кто в муте | и сколько?".to_string()
            })
        );

        assert!(matches!(
            parse_admin_command("/ask"),
            Some(Invalid {
                kind: AdminCommandKind::Ask,
                problem: UsageProblem::EmptyQuestion
            })
        ));
        assert!(matches!(
            parse_admin_command("/ask all | "),
            Some(Invalid {
                kind: AdminCommandKind::Ask,
                problem: UsageProblem::EmptyQuestion
            })
        ));
        assert!(matches!(
            parse_admin_command("/ask |"),
            Some(Invalid {
                kind: AdminCommandKind::Ask,
                problem: UsageProblem::EmptyQuestion
            })
        ));
        assert!(matches!(
            parse_admin_command("/ask -1001234567890"),
            Some(Invalid {
                kind: AdminCommandKind::Ask,
                problem: UsageProblem::EmptyQuestion
            })
        ));
    }

    #[test]
    fn ignores_non_admin_ai_text() {
        for text in [
            "",
            "привет",
            "/help",
            "/digestive",
            "/digest/all",
            "/asker",
            "/ask_me",
            "digest all",
            "@bot /digest",
            " /start",
        ] {
            assert_eq!(parse_admin_command(text), None, "текст: {text:?}");
        }
    }

    #[test]
    fn resolves_default_target() {
        assert_eq!(resolve_target(ChatTarget::Default, None), ChatTarget::All);
        assert_eq!(
            resolve_target(ChatTarget::Default, Some(-100)),
            ChatTarget::Chat(-100)
        );
        assert_eq!(
            resolve_target(ChatTarget::All, Some(-100)),
            ChatTarget::All
        );
        assert_eq!(
            resolve_target(ChatTarget::Chat(-5), Some(-100)),
            ChatTarget::Chat(-5)
        );
    }

    #[test]
    fn usage_documents_syntax_and_escapes_placeholders() {
        let text = usage_text(AdminCommandKind::Ask, UsageProblem::EmptyQuestion);
        assert!(text.contains("/digest all"));
        assert!(text.contains("/digest &lt;chat_id&gt;"));
        assert!(text.contains("/ask all | &lt;вопрос&gt;"));
        assert!(text.contains("&lt;chat_id&gt; | &lt;вопрос&gt;"));
        assert!(!text.contains("<chat_id>"));
        let digest = usage_text(AdminCommandKind::Digest, UsageProblem::DigestTarget);
        assert!(digest.contains("Не понял, какой чат указан"));
        assert!(digest.contains("/ask &lt;вопрос&gt;"));
    }

    // ------------------------- Время и строки -------------------------

    #[test]
    fn stats_day_uses_utc_plus_2() {
        let before = Utc
            .with_ymd_and_hms(2026, 12, 27, 21, 59, 0)
            .single()
            .unwrap()
            .timestamp();
        let after = Utc
            .with_ymd_and_hms(2026, 12, 27, 22, 30, 0)
            .single()
            .unwrap()
            .timestamp();
        assert_eq!(stats_day_for(before), "2026-12-27");
        assert_eq!(stats_day_for(after), "2026-12-28");
    }

    #[test]
    fn clip_chars_marks_truncation() {
        assert_eq!(clip_chars("  100", 10), "100");
        assert_eq!(clip_chars("abcdef", 4), "abc…");
        assert_eq!(clip_chars("abcdef", 6), "abcdef");
        assert_eq!(clip_chars("abcdef", 1), "…");
        assert_eq!(clip_chars("abcdef", 0), "");
        assert_eq!(clip_chars("  много   пробелов  ", 50), "много   пробелов");
    }

    #[test]
    fn truncate_html_keeps_tags_balanced_and_entities_intact() {
        let html = "<b>Привет &amp; мир</b> <i>ещё текст</i>";
        let out = truncate_html(html, 24);
        assert!(out.chars().count() <= 40, "слишком длинно: {out}");
        assert!(out.contains('…'));
        assert!(out.contains("&amp;"));
        assert_balanced_tags(&out);
        // Ни одна сущность не разорвана.
        let without_entities = out.replace("&amp;", "");
        assert!(!without_entities.contains("&am"));
        assert!(!without_entities.contains("&"));

        // Обрезка посреди текста внутри <b>.
        assert_eq!(truncate_html("<b>Hello</b>", 4), "<b>…</b>");

        // Короткий текст не трогаем.
        assert_eq!(truncate_html("<b>ok</b>", 100), "<b>ok</b>");

        // Вложенные теги: blockquote + b.
        let nested = truncate_html(
            "<blockquote><b>abcdefghijklmnopqrstuvwxyz</b></blockquote>",
            24,
        );
        assert_balanced_tags(&nested);
        assert!(nested.starts_with("<blockquote><b>"));
        assert!(nested.ends_with("…</b></blockquote>"));
        assert!(nested.chars().count() <= 24 + 25);
    }

    // ------------------------- Дни рождения -------------------------

    #[test]
    fn birthday_countdown_handles_today_and_year_wrap() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        assert_eq!(days_until_birthday(27, 12, today), Some(0));
        assert_eq!(days_until_birthday(28, 12, today), Some(1));
        assert_eq!(days_until_birthday(2, 1, today), Some(6));
        let past = days_until_birthday(26, 12, today).expect("перенос на следующий год");
        assert!(past > 300, "ожидался перенос через год, получено {past}");
        assert_eq!(days_until_birthday(31, 2, today), None);
        assert_eq!(days_until_birthday(0, 1, today), None);
        assert_eq!(days_until_birthday(1, 13, today), None);
    }

    // ------------------------- Сборка из AppData -------------------------

    fn sample_event(id: &str, chat_id: i64, title: &str, starts_at: i64) -> ChatEvent {
        ChatEvent {
            id: id.to_string(),
            chat_id,
            title: title.to_string(),
            description: String::new(),
            location: String::new(),
            starts_at,
            created_by: 1,
            created_at: starts_at - 1000,
            message_id: 1,
            rsvps: HashMap::new(),
            reminded_1h: false,
        }
    }

    fn sample_birthday(
        chat_id: i64,
        user_id: u64,
        username: Option<&str>,
        display_name: &str,
        day: u8,
        month: u8,
    ) -> BirthdayEntry {
        BirthdayEntry {
            chat_id,
            user_id,
            username: username.map(str::to_string),
            display_name: display_name.to_string(),
            day,
            month,
            year: None,
            added_by: 1,
            added_at: 0,
        }
    }

    #[test]
    fn build_chat_digest_reads_appdata_counters_and_filters() {
        let now = test_now();
        let since = now - DAY_SECS;
        let mut app = AppData::default();
        app.stats_day = stats_day_for(now);
        app.stats_messages_today.insert(-100, 50);
        app.stats_spam_deleted.insert(-100, 4);
        app.stats_voices_transcribed.insert(-100, 1);
        app.stats_reports_today.insert(-100, 2);
        app.stats_mutes_today.insert(-100, 1);
        app.stats_warns_today.insert(-100, 3);
        app.stats_active_today.insert("-100:10".to_string(), 9);
        app.stats_active_today.insert("-100:11".to_string(), 4);
        app.stats_active_today.insert("-100:13".to_string(), 0);
        app.stats_active_today.insert("-200:12".to_string(), 999);
        app.user_first_names.insert(10, "Иван".to_string());
        app.user_usernames.insert(10, "ivan".to_string());
        app.user_first_names.insert(11, "Пётр".to_string());
        app.user_first_names.insert(12, "Чужой".to_string());
        app.user_last_seen.insert(10, now);
        app.user_last_seen.insert(11, now);
        app.user_last_seen.insert(12, now);
        app.active_mutes
            .insert("-100_10".to_string(), ("Иван".to_string(), 0));
        app.active_mutes
            .insert("-100_11".to_string(), ("Пётр".to_string(), now - 1));
        app.active_mutes
            .insert("-100_12".to_string(), ("Без имени".to_string(), now + 3600));
        app.active_mutes
            .insert("-200_10".to_string(), ("Чужой чат".to_string(), 0));
        app.ai_missed_examples.push(AiMissedExample {
            text: "спам <b>".to_string(),
            chat_id: -100,
            note: "жалоба".to_string(),
            added_at: now - 10,
            added_by: 1,
        });
        app.ai_missed_examples.push(AiMissedExample {
            text: "старый".to_string(),
            chat_id: -100,
            note: "старое".to_string(),
            added_at: since - 1,
            added_by: 1,
        });
        app.ai_missed_examples.push(AiMissedExample {
            text: "другой чат".to_string(),
            chat_id: -200,
            note: String::new(),
            added_at: now - 10,
            added_by: 1,
        });
        app.events
            .insert("e1".to_string(), sample_event("e1", -100, "Встреча", now + 3600));
        app.events
            .insert("e0".to_string(), sample_event("e0", -100, "Прошлое", now - 3600));
        app.events
            .insert("e2".to_string(), sample_event("e2", -200, "Чужое", now + 3600));
        app.birthdays.insert(
            "b1".to_string(),
            sample_birthday(-100, 10, Some("ivan"), "Иван", 27, 12),
        );
        app.birthdays.insert(
            "b2".to_string(),
            sample_birthday(-100, 11, None, "Пётр", 28, 12),
        );
        app.birthdays.insert(
            "b3".to_string(),
            sample_birthday(-100, 12, None, "Далеко", 10, 1),
        );

        let chat = ManagedChat {
            id: -100,
            title: "Тестовый".to_string(),
            ..Default::default()
        };
        let d = build_chat_digest(&app, &chat, now, since);

        assert_eq!(d.messages_today, 50);
        assert_eq!(d.violations_deleted_today, 4);
        assert_eq!(d.voices_today, 1);
        assert_eq!(d.reports_today, 2);
        assert_eq!(d.mutes_today, 1);
        assert_eq!(d.warns_today, 3);

        assert_eq!(d.top_active.len(), 2);
        assert_eq!(d.top_active[0].name, "Иван (@ivan)");
        assert_eq!(d.top_active[0].count, 9);
        assert_eq!(d.top_active[1].name, "Пётр");
        assert_eq!(d.top_active[1].count, 4);

        assert_eq!(d.active_mutes.len(), 2);
        assert!(d.active_mutes.iter().any(|m| m.user_id == 10 && m.until == 0));
        assert!(d.active_mutes.iter().any(|m| m.user_id == 12 && m.until > now));
        assert!(!d.active_mutes.iter().any(|m| m.user_id == 11));

        assert_eq!(d.missed_24h.len(), 1);
        assert_eq!(d.missed_24h[0].text, "спам <b>");
        assert_eq!(d.missed_24h[0].note, "жалоба");

        assert_eq!(d.events_upcoming.len(), 1);
        assert_eq!(d.events_upcoming[0].title, "Встреча");
        assert_eq!(d.events_upcoming[0].going, 0);
        assert_eq!(d.events_upcoming[0].maybe, 0);

        assert_eq!(d.birthdays_today.len(), 1);
        assert_eq!(d.birthdays_today[0].name, "Иван (@ivan)");
        assert_eq!(d.birthdays_today[0].days_until, 0);
        assert_eq!(d.birthdays_upcoming.len(), 1);
        assert_eq!(d.birthdays_upcoming[0].name, "Пётр");
        assert_eq!(d.birthdays_upcoming[0].days_until, 1);
    }

    #[test]
    fn stale_stats_day_is_treated_as_zero() {
        let now = test_now();
        let mut app = AppData::default();
        app.stats_day = "2000-01-01".to_string();
        app.stats_messages_today.insert(-100, 99);
        app.stats_reports_today.insert(-100, 9);
        app.stats_active_today.insert("-100:1".to_string(), 5);
        let chat = ManagedChat {
            id: -100,
            title: "Т".to_string(),
            ..Default::default()
        };
        let d = build_chat_digest(&app, &chat, now, now - DAY_SECS);
        assert_eq!(d.messages_today, 0);
        assert_eq!(d.reports_today, 0);
        assert!(d.top_active.is_empty());
    }

    #[test]
    fn event_rsvp_counts_are_reported() {
        let now = test_now();
        let mut app = AppData::default();
        app.stats_day = stats_day_for(now);
        let mut ev = sample_event("e1", -100, "Сходка", now + 3600);
        for (uid, status) in [(1, "go"), (2, "go"), (3, "maybe"), (4, "no")] {
            ev.rsvps.insert(
                uid,
                crate::db::EventRsvp {
                    user_id: uid,
                    display_name: format!("U{uid}"),
                    username: None,
                    status: status.to_string(),
                    updated_at: now,
                },
            );
        }
        app.events.insert("e1".to_string(), ev);
        let chat = ManagedChat {
            id: -100,
            title: "Т".to_string(),
            ..Default::default()
        };
        let d = build_chat_digest(&app, &chat, now, now - DAY_SECS);
        assert_eq!(d.events_upcoming.len(), 1);
        assert_eq!(d.events_upcoming[0].going, 2);
        assert_eq!(d.events_upcoming[0].maybe, 1);
        let ctx = render_ai_context(
            &DigestData {
                scope: DigestScope::Chat(-100),
                chats: vec![d],
                total_known_users: 1,
            },
            now,
        );
        assert!(ctx.contains("Сходка"));
        assert!(ctx.contains("идут: 2, возможно: 1"));
    }

    // ------------------------- HTML-дайджест -------------------------

    #[test]
    fn digest_html_contains_stats_and_escapes_dynamic_text() {
        let now = test_now();
        let data = sample_data();
        let html = render_digest_html(&data, now);
        assert!(html.contains("AI-дайджест"));
        assert!(html.contains("27.12.2026"));
        assert!(html.contains("Тестовый &lt;чат&gt; &amp; Co"));
        assert!(!html.contains("Тестовый <чат>"));
        assert!(html.contains("Сообщений: 120"));
        assert!(html.contains("удалено: 5"));
        assert!(html.contains("голос.: 2"));
        assert!(html.contains("Жалобы: 3"));
        assert!(html.contains("муты: 1"));
        assert!(html.contains("предупреждения: 2"));
        assert!(html.contains("Активные муты (1): Иван (@ivan) — навсегда"));
        assert!(html.contains("Топ активности: Иван (@ivan) — 30; Пётр — 12"));
        assert!(html.contains("Пропуски ИИ за 24ч (1)"));
        assert!(html.contains("&lt;b&gt;"));
        assert!(!html.contains("реклама казино <b>"));
        assert!(html.contains("События"));
        assert!(html.contains("«Встреча» — 27.12 13:00 (идут: 3, возможно: 1)"));
        assert!(html.contains("Дни рождения сегодня: Иван (@ivan)"));
        assert!(html.contains("Дни рождения скоро: Пётр — 28.12 (через 1 дн.)"));
        assert!(html.chars().count() <= DIGEST_MSG_LIMIT);
        assert_balanced_tags(&html);
    }

    #[test]
    fn digest_shows_zero_counters_and_empty_states() {
        let now = test_now();
        let mut c = sample_chat(-1, "Пустой");
        c.messages_today = 0;
        c.violations_deleted_today = 0;
        c.voices_today = 0;
        c.reports_today = 0;
        c.mutes_today = 0;
        c.warns_today = 0;
        c.active_mutes.clear();
        c.top_active.clear();
        c.missed_24h.clear();
        c.events_upcoming.clear();
        c.birthdays_today.clear();
        c.birthdays_upcoming.clear();
        let data = DigestData {
            scope: DigestScope::Chat(-1),
            chats: vec![c],
            total_known_users: 0,
        };
        let html = render_digest_html(&data, now);
        for needle in [
            "Сообщений: 0",
            "удалено: 0",
            "голос.: 0",
            "Жалобы: 0",
            "муты: 0",
            "предупреждения: 0",
            "Активные муты: нет",
            "Топ активности: нет данных",
            "Пропуски ИИ за 24ч: нет",
        ] {
            assert!(html.contains(needle), "нет {needle:?} в: {html}");
        }

        let ctx = render_ai_context(&data, now);
        assert!(ctx.contains("Сообщений сегодня: 0"));
        assert!(ctx.contains("Удалено нарушений/спама сегодня: 0; голосовых расшифровано: 0"));
        assert!(ctx.contains("Жалоб/репортов сегодня: 0"));
        assert!(ctx.contains("Мутов сегодня: 0; предупреждений сегодня: 0"));
        assert!(ctx.contains("Активные муты сейчас: нет"));
        assert!(ctx.contains("Топ активности сегодня: нет данных"));
        assert!(ctx.contains("Пропуски ИИ за 24ч: нет"));
        assert!(ctx.contains("События ближайшие: нет"));
        assert!(ctx.contains("Дни рождения сегодня: нет"));
        assert!(ctx.contains("Дни рождения в ближайшие 7 дней: нет"));
    }

    #[test]
    fn all_chats_digest_aggregates_totals() {
        let now = test_now();
        let a = sample_chat(-100, "Альфа");
        let mut b = sample_chat(-200, "Бета");
        b.messages_today = 80;
        b.reports_today = 1;
        b.mutes_today = 0;
        b.warns_today = 0;
        b.active_mutes.clear();
        b.missed_24h.clear();
        let data = DigestData {
            scope: DigestScope::All,
            chats: vec![a, b],
            total_known_users: 42,
        };
        let html = render_digest_html(&data, now);
        assert!(html.contains("Все чаты: 2"));
        assert!(html.contains("активных сегодня: 2"));
        assert!(html.contains("пользователей в базе бота: 42"));
        assert!(html.contains("сообщений 200"));
        assert!(html.contains("удалено 10"));
        assert!(html.contains("жалоб 4"));
        assert!(html.contains("мутов 1"));
        assert!(html.contains("предупреждений 2"));
        assert!(html.contains("1. Альфа"));
        assert!(html.contains("2. Бета"));
        assert_balanced_tags(&html);

        let ctx = render_ai_context(&data, now);
        assert!(ctx.contains("Область: Все чаты (2)"));
        assert!(ctx.contains("ИТОГО ПО ВСЕМ ЧАТАМ: сообщений сегодня 200"));
        assert!(ctx.contains("удалено нарушений/спама 10"));
        assert!(ctx.contains("активных мутов сейчас 1"));
        assert!(ctx.contains("Активные муты сейчас (все чаты, 1)"));
        assert!(ctx.contains("Пропуски ИИ за 24ч (все чаты, 1)"));
        assert!(ctx.contains("=== ЧАТ: «Альфа»"));
        assert!(ctx.contains("=== ЧАТ: «Бета»"));
    }

    #[test]
    fn all_chats_sorted_by_activity() {
        let mut quiet = sample_chat(-1, "Тихий");
        quiet.messages_today = 1;
        let mut active = sample_chat(-2, "Активный");
        active.messages_today = 500;
        let mut chats = vec![quiet, active];
        sort_chats_for_display(&mut chats);
        assert_eq!(chats[0].chat_id, -2);
        assert_eq!(chats[1].chat_id, -1);
    }

    #[test]
    fn finish_digest_appends_comment_or_fallback() {
        let with_comment = finish_digest_html("СТАТЫ", Some("Всё <ок> & спокойно"));
        assert!(with_comment.contains("СТАТЫ"));
        assert!(with_comment.contains("Комментарий ИИ"));
        assert!(with_comment.contains("Всё &lt;ок&gt; &amp; спокойно"));
        assert!(with_comment.contains("Ответ ИИ по данным бота"));
        assert_balanced_tags(&with_comment);

        let without_comment = finish_digest_html("СТАТЫ", None);
        assert!(without_comment.contains("СТАТЫ"));
        assert!(without_comment.contains("недоступен"));
        assert!(!without_comment.contains("Комментарий ИИ"));

        let empty_comment = finish_digest_html("СТАТЫ", Some("   "));
        assert!(empty_comment.contains("недоступен"));

        // Даже очень длинный комментарий не пробивает лимит сообщения.
        let huge = finish_digest_html(
            &render_digest_html(&sample_data(), test_now()),
            Some(&"очень длинный текст ".repeat(500)),
        );
        assert!(huge.chars().count() <= 3500, "длина {}", huge.chars().count());
        assert_balanced_tags(&huge);
        assert!(huge.contains('…'));
    }

    #[test]
    fn worst_case_digest_stays_under_telegram_safe_limit() {
        let now = test_now();
        let mut c = sample_chat(-1, &"<&>".repeat(100));
        c.active_mutes = (0u64..20)
            .map(|i| MuteInfo {
                user_id: i,
                name: "<Иван> & Co ".repeat(10),
                until: if i == 0 { 0 } else { now + 3600 },
            })
            .collect();
        c.top_active = (0u32..30)
            .map(|i| ActiveUserInfo {
                name: format!("{} (@user{})", "Очень длинное имя ".repeat(5), i),
                count: 100 - i,
            })
            .collect();
        c.missed_24h = (0u32..20)
            .map(|_| MissedInfo {
                text: format!("{}<b>&", "очень длинный текст ".repeat(20)),
                note: "заметка ".repeat(40),
            })
            .collect();
        c.events_upcoming = (0u32..20)
            .map(|_| EventInfo {
                title: "Очень длинное событие ".repeat(10),
                starts_at: now + 3600,
                going: 100,
                maybe: 50,
            })
            .collect();
        c.birthdays_today = (0u32..20)
            .map(|_| BirthdayInfo {
                name: "Очень длинное имя ".repeat(10),
                day: 27,
                month: 12,
                days_until: 0,
            })
            .collect();
        c.birthdays_upcoming = (0u32..20)
            .map(|_| BirthdayInfo {
                name: "Очень длинное имя ".repeat(10),
                day: 28,
                month: 12,
                days_until: 1,
            })
            .collect();
        let data = DigestData {
            scope: DigestScope::Chat(-1),
            chats: vec![c],
            total_known_users: 1_000_000,
        };

        let deterministic = render_digest_html(&data, now);
        let html = finish_digest_html(&deterministic, Some(&"Комментарий <b> ".repeat(500)));
        assert!(html.chars().count() <= 3500, "длина {}", html.chars().count());
        assert_balanced_tags(&html);
        assert!(html.contains('…'));

        let ctx = render_ai_context(&data, now);
        assert!(
            ctx.chars().count() <= AI_CONTEXT_BUDGET + 200,
            "контекст длиннее бюджета: {}",
            ctx.chars().count()
        );
    }

    // ------------------------- DATA-блок для AI -------------------------

    #[test]
    fn ai_context_contains_required_data_and_clips_missed_text() {
        let now = test_now();
        let mut c = sample_chat(-1_001_234_567_890, "Тестовый <чат>");
        c.active_mutes.push(MuteInfo {
            user_id: 2,
            name: "Пётр".to_string(),
            until: now + 3600,
        });
        c.missed_24h.push(MissedInfo {
            text: "x".repeat(300),
            note: "очень длинная заметка ".repeat(20),
        });
        let data = DigestData {
            scope: DigestScope::Chat(-1_001_234_567_890),
            chats: vec![c],
            total_known_users: 77,
        };
        let ctx = render_ai_context(&data, now);

        assert!(ctx.contains("ДАННЫЕ БОТА APEX SENTINEL"));
        assert!(ctx.contains("Сейчас: 27.12.2026 12:00 (UTC+2)"));
        assert!(ctx.contains("Дневные счётчики: за 2026-12-27 (UTC+2)"));
        assert!(ctx.contains("Область: Чат «Тестовый <чат>» (-1001234567890)"));
        assert!(ctx.contains("Пользователей в базе бота: 77"));
        assert!(ctx.contains("=== ЧАТ: «Тестовый <чат>» (id: -1001234567890) ==="));
        assert!(ctx.contains("Сообщений сегодня: 120"));
        assert!(ctx.contains("Удалено нарушений/спама сегодня: 5; голосовых расшифровано: 2"));
        assert!(ctx.contains("Жалоб/репортов сегодня: 3"));
        assert!(ctx.contains("Мутов сегодня: 1; предупреждений сегодня: 2"));
        assert!(ctx.contains("Активные муты сейчас (2):"));
        assert!(ctx.contains("Иван (@ivan) — навсегда"));
        assert!(ctx.contains("Пётр — до 27.12 13:00"));
        assert!(ctx.contains("Топ активности сегодня (2 чел.): Иван (@ivan) — 30; Пётр — 12"));
        assert!(ctx.contains("Пропуски ИИ за 24ч (2):"));
        assert!(ctx.contains("События ближайшие (1): «Встреча» — 27.12 13:00 (идут: 3, возможно: 1)"));
        assert!(ctx.contains("Дни рождения сегодня (1): Иван (@ivan)"));
        assert!(ctx.contains("Дни рождения в ближайшие 7 дней (1): Пётр — 28.12 (через 1 дн.)"));
        assert!(ctx.chars().count() <= AI_CONTEXT_BUDGET);

        // Текст пропуска обрезан до 120 символов (119 + «…»), заметка — до 100.
        assert!(!ctx.contains(&"x".repeat(121)));
        assert!(ctx.contains(&format!("«{}…»", "x".repeat(119))));
        assert!(!ctx.contains(&"очень длинная заметка ".repeat(6)));
    }

    #[test]
    fn ai_context_respects_budget_for_many_chats() {
        let now = test_now();
        let mut chats = Vec::new();
        for i in 0..200u32 {
            let mut c = sample_chat(-1000 - i as i64, &format!("Чат номер {}", i));
            c.messages_today = (200 - i) * 3;
            chats.push(c);
        }
        let data = DigestData {
            scope: DigestScope::All,
            chats,
            total_known_users: 999,
        };
        let ctx = render_ai_context(&data, now);
        assert!(
            ctx.chars().count() <= AI_CONTEXT_BUDGET + 200,
            "контекст длиннее бюджета: {}",
            ctx.chars().count()
        );
        assert!(ctx.contains("ИТОГО ПО ВСЕМ ЧАТАМ"));
        assert!(ctx.contains("не вошли в контекст из-за ограничения размера"));
        assert!(ctx.contains("=== ЧАТ: «Чат номер 0»"));
    }

    // ------------------------- /ask HTML -------------------------

    #[test]
    fn ask_answer_and_error_fallback_are_safe_html() {
        let now = test_now();
        let data = sample_data();
        let html = render_ask_answer_html(
            &data,
            now,
            "Кто <был> в муте?",
            "Иван был в муте <b>навсегда</b> & всё",
        );
        assert!(html.contains("AI-ассистент администратора"));
        assert!(html.contains("Ответ ИИ по данным бота"));
        assert!(html.contains("Кто &lt;был&gt; в муте?"));
        assert!(html.contains("Иван был в муте &lt;b&gt;навсегда&lt;/b&gt; &amp; всё"));
        assert!(html.contains("<blockquote>"));
        assert_balanced_tags(&html);
        assert!(html.chars().count() <= 3500);

        let long_answer = "ответ ".repeat(2000);
        let long_html = render_ask_answer_html(&data, now, "вопрос", &long_answer);
        assert!(long_html.chars().count() <= 3500, "длина {}", long_html.chars().count());
        assert_balanced_tags(&long_html);

        let err = render_ask_error_html(&data, now);
        assert!(err.contains("ИИ сейчас недоступен"));
        assert!(err.contains("Кратко по данным бота"));
        assert!(err.contains("Тестовый &lt;чат&gt; &amp; Co"));
        assert!(err.contains("Сообщений: 120"));
        assert_balanced_tags(&err);
        assert!(err.chars().count() <= 3500);
    }

    #[test]
    fn load_error_messages_are_html_safe() {
        assert!(load_error_html(&LoadError::ChatNotFound(-100)).contains("<code>-100</code>"));
        assert!(load_error_html(&LoadError::NoChats).contains("Пока нет данных"));
    }
}
