//! 📅 Apex Events — встречи и события чата.
//!
//! Администратор чата создаёт карточку события командой
//! `/event Название | 28.12 19:00 | Место | Описание` (описание необязательно).
//! Участники отмечаются кнопками «Пойду / Может быть / Не смогу», а за час до
//! начала всем, кто выбрал «Пойду» или «Может быть», уходит напоминание в ЛС
//! (если ни одно ЛС не доставлено — одно напоминание в чат).
//!
//! Все отправки идут через `send_message_auto`, состояние — в `AppData.events`.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::{ChatEvent, Database, EventRsvp};
use crate::handlers::group::is_group_admin_or_owner;
use crate::logger::html_escape;
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, TimeZone, Utc};
use rand::Rng;
use std::collections::HashMap;
use std::time::Duration;
use teloxide::prelude::*;
use teloxide::types::{
    CallbackQuery, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, MessageId, ParseMode, User,
};

/// Израильское время: фиксированный UTC+2 (как у Гринча/Адвента).
const EVENT_TZ_OFFSET_SECS: i32 = 2 * 60 * 60;
/// Напоминание отправляется, когда до начала осталось от 1 до 3600 секунд.
const REMINDER_WINDOW_SECS: i64 = 3600;
/// Период проверки планировщика.
const REMINDER_TICK_SECS: u64 = 30;
/// Допустимый горизонт планирования: не дальше ~5 лет вперёд.
const MAX_FUTURE_SECS: i64 = 5 * 365 * 24 * 60 * 60;
const MAX_TITLE_CHARS: usize = 100;
const MAX_LOCATION_CHARS: usize = 100;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_LIST_EVENTS: usize = 15;
const MAX_NAMES_PER_STATUS: usize = 10;
/// Мягкий лимит длины карточки; если не влезаем — переходим на компактный вид.
const MAX_CARD_CHARS: usize = 3900;
/// Безопасный предел Telegram для текста сообщения.
const TELEGRAM_TEXT_LIMIT: usize = 4096;

// ────────────────────────────────────────────────────────────────────────────
// Публичный API
// ────────────────────────────────────────────────────────────────────────────

/// Ранний перехват `/event` / `/events` в групповом сообщении.
///
/// Возвращает `false` максимально быстро, если текст не является командой
/// событий (в этом случае сообщение должно обрабатываться дальше как обычно).
pub async fn handle_event_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
) -> bool {
    if !(msg.chat.is_group() || msg.chat.is_supergroup()) {
        return false;
    }
    let Some(text) = msg.text() else {
        return false;
    };
    let trimmed = text.trim();
    if !trimmed.starts_with('/') {
        return false;
    }
    let Some(command) = parse_event_command(trimmed) else {
        return false;
    };

    let chat_id = msg.chat.id;
    match command {
        EventCommand::Usage => {
            send_html(bot, chat_id, usage_text(), None).await;
        }
        EventCommand::List => {
            show_upcoming_events(bot, db, chat_id).await;
        }
        EventCommand::Create(args) => {
            let Some(user) = msg.from.as_ref() else {
                return true;
            };
            handle_create_event(bot, msg, db, cfg, user, &args).await;
        }
        EventCommand::Cancel(raw_id) => {
            handle_cancel_command(bot, msg, db, cfg, raw_id).await;
        }
    }
    true
}

/// Обработка inline-кнопок событий. `false` — данные не относятся к событиям.
pub async fn handle_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    data: &str,
) -> bool {
    if !data.starts_with("event_") {
        return false;
    }
    let Some((action, event_id)) = parse_event_callback(data) else {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⚠️ Неизвестная кнопка события.")
            .show_alert(true)
            .await;
        return true;
    };
    let Some(message) = q.message.as_ref() else {
        let _ = bot.answer_callback_query(q.id.clone()).await;
        return true;
    };
    let chat_id = message.chat().id;
    let user_id = q.from.id.0;

    match action {
        "go" | "maybe" | "no" => {
            handle_rsvp_callback(bot, q, db, chat_id, event_id, action).await;
        }
        "cancel" => {
            handle_cancel_callback(bot, q, db, cfg, chat_id, user_id, event_id).await;
        }
        _ => {
            let _ = bot
                .answer_callback_query(q.id.clone())
                .text("⚠️ Неизвестная кнопка события.")
                .show_alert(true)
                .await;
        }
    }
    true
}

/// Фоновый планировщик напоминаний. Запускается один раз из main.rs.
pub async fn run_scheduler(bot: Bot, db: Database) {
    log::info!(
        "Apex Events scheduler started (tick {}s, reminder window {}s)",
        REMINDER_TICK_SECS,
        REMINDER_WINDOW_SECS
    );
    let mut interval = tokio::time::interval(Duration::from_secs(REMINDER_TICK_SECS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        run_reminder_pass(&bot, &db, Utc::now().timestamp()).await;
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Команды
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum EventCommand {
    /// Аргументы после `/event` (сырой текст для `parse_event_args`).
    Create(String),
    List,
    Usage,
    Cancel(Option<String>),
}

/// Разбирает текст сообщения как команду событий.
/// `None` — это не команда `/event`/`/events` (в том числе `/eventual`).
fn parse_event_command(text: &str) -> Option<EventCommand> {
    let trimmed = text.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let head = split.next()?.trim();
    let rest = split.next().unwrap_or("").trim();
    if !head.starts_with('/') || head.len() < 2 {
        return None;
    }
    let head = head.trim_start_matches('/');
    let command = head.split('@').next().unwrap_or("").to_lowercase();
    let plural = match command.as_str() {
        "event" | "событие" | "ивент" => false,
        "events" | "события" | "ивенты" => true,
        _ => return None,
    };

    // Первое слово аргументов (для list / cancel / help).
    let mut words = rest.splitn(2, char::is_whitespace);
    let first = words.next().unwrap_or("").trim();
    let tail = words.next().unwrap_or("").trim();
    let lower = first.to_lowercase();

    if lower == "cancel" || lower == "отмена" || lower == "отменить" || lower == "удалить" {
        let id = tail.trim().trim_start_matches('#').trim();
        return Some(EventCommand::Cancel(if id.is_empty() {
            None
        } else {
            Some(id.to_string())
        }));
    }

    if plural {
        return Some(EventCommand::List);
    }

    if rest.is_empty() {
        return Some(EventCommand::Usage);
    }
    if lower == "list" || lower == "список" {
        return Some(EventCommand::List);
    }
    if lower == "help" || lower == "помощь" || lower == "?" {
        return Some(EventCommand::Usage);
    }
    Some(EventCommand::Create(rest.to_string()))
}

/// Разобранные аргументы создания события (дата ещё не проверена).
#[derive(Debug, Clone, PartialEq, Eq)]
struct EventDraft {
    title: String,
    when_raw: String,
    location: String,
    description: String,
}

fn normalize_inline(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `Название | ДД.ММ ЧЧ:ММ | Место [| Описание]` → поля события.
fn parse_event_args(args: &str) -> Result<EventDraft, String> {
    let raw = args.trim();
    if raw.is_empty() {
        return Err("Укажи название, дату и место события.".to_string());
    }
    let parts: Vec<&str> = raw.splitn(4, '|').collect();
    if parts.len() < 3 {
        return Err(
            "Нужно минимум три поля: <code>Название | ДД.ММ ЧЧ:ММ | Место</code>.".to_string(),
        );
    }
    let title = normalize_inline(parts[0]);
    let when_raw = normalize_inline(parts[1]);
    let location = normalize_inline(parts[2]);
    let description = parts
        .get(3)
        .map(|s| s.trim().replace("\r\n", "\n").replace('\r', "\n"))
        .unwrap_or_default();

    if title.is_empty() {
        return Err("Название события не может быть пустым.".to_string());
    }
    if when_raw.is_empty() {
        return Err("Укажи дату и время события.".to_string());
    }
    if location.is_empty() {
        return Err("Место события не может быть пустым.".to_string());
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(format!(
            "Название слишком длинное (максимум {} символов).",
            MAX_TITLE_CHARS
        ));
    }
    if when_raw.chars().count() > 40 {
        return Err("Слишком длинная строка даты/времени.".to_string());
    }
    if location.chars().count() > MAX_LOCATION_CHARS {
        return Err(format!(
            "Место слишком длинное (максимум {} символов).",
            MAX_LOCATION_CHARS
        ));
    }
    if description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "Описание слишком длинное (максимум {} символов).",
            MAX_DESCRIPTION_CHARS
        ));
    }

    Ok(EventDraft {
        title,
        when_raw,
        location,
        description,
    })
}

fn usage_text() -> String {
    [
        "📅 <b>Apex Events — встречи и события чата</b>",
        "",
        "<b>Создать событие</b> (только администраторы чата):",
        "<code>/event Название | 28.12 19:00 | Место | Описание</code>",
        "",
        "• Дата и время: <code>ДД.ММ ЧЧ:ММ</code> или <code>ДД.ММ.ГГГГ ЧЧ:ММ</code>, время израильское (UTC+2).",
        "• Описание — необязательно; всё после третьего <code>|</code> считается описанием.",
        "• Год можно не указывать: если дата уже прошла, берётся следующий год.",
        "",
        "<b>Команды:</b>",
        "<code>/event list</code> — ближайшие события",
        "<code>/event cancel ID</code> — отменить событие (администратор)",
        "<code>/event</code> — эта справка",
        "",
        "<i>Отметить участие можно кнопками под карточкой. За час до начала напоминание придёт в ЛС тем, кто выбрал «Пойду» или «Может быть».</i>",
    ]
    .join("\n")
}

async fn send_usage_error(bot: &Bot, chat_id: ChatId, error: &str) {
    let text = format!(
        "⚠️ <b>Не получилось создать событие</b>\n\n{}\n\n<i>Формат:</i> <code>/event Название | ДД.ММ ЧЧ:ММ | Место | Описание</code>\n<i>Справка:</i> <code>/event</code>",
        error
    );
    send_html(bot, chat_id, text, None).await;
}

// ────────────────────────────────────────────────────────────────────────────
// Дата и время (Израиль, UTC+2)
// ────────────────────────────────────────────────────────────────────────────

fn event_tz() -> FixedOffset {
    FixedOffset::east_opt(EVENT_TZ_OFFSET_SECS).expect("корректный часовой пояс UTC+2")
}

fn local_datetime(ts: i64) -> DateTime<FixedOffset> {
    event_tz()
        .timestamp_opt(ts, 0)
        .single()
        .expect("корректная метка времени")
}

fn local_datetime_for(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let naive = date.and_hms_opt(hour, minute, 0)?;
    event_tz()
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp())
}

/// Парсит `ДД.ММ ЧЧ:ММ` или `ДД.ММ.ГГГГ ЧЧ:ММ` в timestamp (UTC+2).
///
/// Если год не указан и дата уже в прошлом — берётся следующий год.
/// Явно указанная прошедшая дата и дата дальше ~5 лет отклоняются.
fn parse_event_datetime(raw: &str, now_ts: i64) -> Result<i64, String> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.len() != 2 {
        return Err("Неверный формат даты/времени. Нужно: <code>ДД.ММ ЧЧ:ММ</code> или <code>ДД.ММ.ГГГГ ЧЧ:ММ</code>.".to_string());
    }
    let date_tokens: Vec<&str> = tokens[0].split('.').collect();
    if date_tokens.len() != 2 && date_tokens.len() != 3 {
        return Err("Некорректная дата. Нужно: <code>ДД.ММ</code> или <code>ДД.ММ.ГГГГ</code>.".to_string());
    }
    let day: u32 = date_tokens[0]
        .parse()
        .map_err(|_| "Некорректный день в дате.".to_string())?;
    let month: u32 = date_tokens[1]
        .parse()
        .map_err(|_| "Некорректный месяц в дате.".to_string())?;
    let explicit_year: Option<i32> = if date_tokens.len() == 3 {
        let raw_year: i32 = date_tokens[2]
            .parse()
            .map_err(|_| "Некорректный год в дате.".to_string())?;
        let year = if (0..100).contains(&raw_year) {
            2000 + raw_year
        } else {
            raw_year
        };
        if !(2000..=2100).contains(&year) {
            return Err("Некорректный год (допустимо 2000–2100).".to_string());
        }
        Some(year)
    } else {
        None
    };

    let time_tokens: Vec<&str> = tokens[1].split(':').collect();
    if time_tokens.len() != 2 {
        return Err("Неверный формат времени. Нужно: <code>ЧЧ:ММ</code>.".to_string());
    }
    let hour: u32 = time_tokens[0]
        .parse()
        .map_err(|_| "Некорректный час во времени.".to_string())?;
    let minute: u32 = time_tokens[1]
        .parse()
        .map_err(|_| "Некорректные минуты во времени.".to_string())?;
    if hour > 23 || minute > 59 {
        return Err("Некорректное время: часы 00–23, минуты 00–59.".to_string());
    }

    // Проверяем существование даты (например, 30.02 или 29.02 в невисокосный год).
    let current_year = local_datetime(now_ts).year();
    let check_year = explicit_year.unwrap_or(current_year);
    if local_datetime_for(check_year, month, day, hour, minute).is_none() {
        return Err("Такой даты не существует — проверь день, месяц и год.".to_string());
    }

    let starts_at = match explicit_year {
        Some(year) => local_datetime_for(year, month, day, hour, minute)
            .ok_or_else(|| "Такой даты не существует — проверь день, месяц и год.".to_string())?,
        None => {
            let this_year = local_datetime_for(current_year, month, day, hour, minute)
                .ok_or_else(|| "Такой даты не существует — проверь день, месяц и год.".to_string())?;
            if this_year <= now_ts {
                local_datetime_for(current_year + 1, month, day, hour, minute).ok_or_else(
                    || "Такой даты не существует — проверь день, месяц и год.".to_string(),
                )?
            } else {
                this_year
            }
        }
    };

    if starts_at <= now_ts {
        return Err("Эта дата уже прошла — укажи будущую дату и время.".to_string());
    }
    if starts_at - now_ts > MAX_FUTURE_SECS {
        return Err("Слишком далёкая дата — планируй событие не дальше чем на 5 лет вперёд.".to_string());
    }
    Ok(starts_at)
}

/// `28.12.2026 19:00` (в израильском времени UTC+2).
fn format_event_time(ts: i64) -> String {
    local_datetime(ts).format("%d.%m.%Y %H:%M").to_string()
}

fn format_countdown(secs: i64) -> String {
    let total = secs.max(0);
    if total >= 86_400 {
        let days = total / 86_400;
        let hours = (total % 86_400) / 3_600;
        format!("{} дн. {} ч.", days, hours)
    } else if total >= 3_600 {
        let hours = total / 3_600;
        let minutes = (total % 3_600) / 60;
        format!("{} ч. {} мин.", hours, minutes)
    } else {
        format!("{} мин.", ((total + 59) / 60).max(1))
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Карточка события, списки и клавиатура
// ────────────────────────────────────────────────────────────────────────────

fn event_callback_data(action: &str, event_id: &str) -> String {
    format!("event_{}_{}", action, event_id)
}

/// `event_go_<id>` → `("go", "<id>")`. ID события не содержит `_`.
fn parse_event_callback(data: &str) -> Option<(&str, &str)> {
    let rest = data.strip_prefix("event_")?;
    let (action, event_id) = rest.split_once('_')?;
    if action.is_empty() || event_id.is_empty() {
        return None;
    }
    Some((action, event_id))
}

/// Уникальный ID события: `e` + hex(timestamp millis) + 8 hex random.
/// Только `[0-9a-f]`, поэтому безопасен для callback_data (разделитель `_`).
fn generate_event_id(now_ms: i64) -> String {
    let random: u32 = rand::thread_rng().gen();
    format!("e{:x}{:08x}", now_ms.max(0) as u64, random)
}

async fn generate_unique_event_id(db: &Database, now_ms: i64) -> String {
    loop {
        let candidate = generate_event_id(now_ms);
        let exists = {
            let d = db.data.read().await;
            d.events.contains_key(&candidate)
        };
        if !exists {
            return candidate;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

fn empty_keyboard() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(Vec::<Vec<InlineKeyboardButton>>::new())
}

fn build_event_keyboard(event_id: &str) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(
                "✅ Пойду",
                event_callback_data("go", event_id),
            ),
            InlineKeyboardButton::callback(
                "🤔 Может быть",
                event_callback_data("maybe", event_id),
            ),
            InlineKeyboardButton::callback(
                "❌ Не смогу",
                event_callback_data("no", event_id),
            ),
        ],
        vec![InlineKeyboardButton::callback(
            "🗑 Отменить событие (админ)",
            event_callback_data("cancel", event_id),
        )],
    ])
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Отображаемое имя участника для карточки: `@username` или ссылка-упоминание.
fn format_rsvp_name(rsvp: &EventRsvp, max_chars: usize) -> String {
    if let Some(username) = rsvp
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        return format!(
            "@{}",
            html_escape(&truncate_chars(username, max_chars))
        );
    }
    let raw = rsvp.display_name.trim();
    let name = if raw.is_empty() { "Участник" } else { raw };
    format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        rsvp.user_id,
        html_escape(&truncate_chars(name, max_chars))
    )
}

fn sorted_rsvps_for<'a>(event: &'a ChatEvent, status: &str) -> Vec<&'a EventRsvp> {
    let mut list: Vec<&EventRsvp> = event
        .rsvps
        .values()
        .filter(|r| r.status == status)
        .collect();
    list.sort_by_key(|r| (r.updated_at, r.user_id));
    list
}

fn rsvp_count(event: &ChatEvent, status: &str) -> usize {
    event.rsvps.values().filter(|r| r.status == status).count()
}

fn render_event_card_inner(
    event: &ChatEvent,
    now_ts: i64,
    max_names: usize,
    max_description_chars: usize,
) -> String {
    let mut out = String::new();
    out.push_str("📅 <b>СОБЫТИЕ</b>\n━━━━━━━━━━━━━━━━━━━━━━\n\n");
    out.push_str(&format!("📌 <b>{}</b>\n\n", html_escape(&event.title)));
    out.push_str(&format!(
        "🕐 <b>{}</b> (UTC+2)\n",
        format_event_time(event.starts_at)
    ));
    out.push_str(&format!("📍 {}\n", html_escape(&event.location)));

    let description = event.description.trim();
    if !description.is_empty() {
        let description = truncate_chars(description, max_description_chars);
        out.push_str(&format!("\n💬 {}\n", html_escape(&description)));
    }
    out.push('\n');

    let lead = event.starts_at - now_ts;
    if lead > 0 {
        out.push_str(&format!(
            "⏳ До начала: <b>{}</b>\n",
            format_countdown(lead)
        ));
    } else {
        out.push_str("🔒 <b>Событие уже началось — запись закрыта.</b>\n");
    }
    out.push('\n');

    for (status, icon, label) in [
        ("go", "✅", "Пойду"),
        ("maybe", "🤔", "Может быть"),
        ("no", "❌", "Не смогу"),
    ] {
        let all = sorted_rsvps_for(event, status);
        out.push_str(&format!("{} <b>{} ({})</b>\n", icon, label, all.len()));
        if all.is_empty() {
            out.push_str("—\n");
        } else if max_names > 0 {
            let shown = all.len().min(max_names);
            let names: Vec<String> = all
                .iter()
                .take(shown)
                .map(|r| format_rsvp_name(r, 28))
                .collect();
            out.push_str(&names.join(", "));
            if all.len() > shown {
                out.push_str(&format!(" и ещё {}", all.len() - shown));
            }
            out.push('\n');
        }
        out.push('\n');
    }

    out.push_str(
        "<i>Нажми кнопку ниже, чтобы отметить участие. Напоминание придёт в ЛС за час до начала.</i>",
    );
    out
}

/// Полная карточка события; при переполнении — компактный вариант без списков имён.
fn render_event_card(event: &ChatEvent, now_ts: i64) -> String {
    let full = render_event_card_inner(event, now_ts, MAX_NAMES_PER_STATUS, MAX_DESCRIPTION_CHARS);
    if full.chars().count() <= MAX_CARD_CHARS {
        return full;
    }
    let compact = render_event_card_inner(event, now_ts, 0, 250);
    truncate_chars(&compact, TELEGRAM_TEXT_LIMIT)
}

fn render_cancelled_event_card(event: &ChatEvent) -> String {
    format!(
        "❌ <b>СОБЫТИЕ ОТМЕНЕНО</b>\n━━━━━━━━━━━━━━━━━━━━━━\n\n📌 <b>{}</b>\n🕐 {}\n📍 {}\n\n<i>Событие отменено администратором. Напоминаний не будет.</i>",
        html_escape(&event.title),
        format_event_time(event.starts_at),
        html_escape(&event.location)
    )
}

/// Ближайшие события конкретного чата, отсортированные по времени начала.
fn collect_upcoming_events(
    events: &HashMap<String, ChatEvent>,
    chat_id: i64,
    now_ts: i64,
) -> Vec<ChatEvent> {
    let mut list: Vec<ChatEvent> = events
        .values()
        .filter(|e| e.chat_id == chat_id && e.starts_at > now_ts)
        .cloned()
        .collect();
    list.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

fn render_events_list(events: &[ChatEvent], now_ts: i64) -> String {
    if events.is_empty() {
        return "📭 <b>Ближайших событий пока нет.</b>\n\nСоздать событие может администратор чата:\n<code>/event Название | 28.12 19:00 | Место | Описание</code>".to_string();
    }
    let mut out = String::from("📅 <b>Ближайшие события</b>\n━━━━━━━━━━━━━━━━━━━━━━\n");
    let shown = events.len().min(MAX_LIST_EVENTS);
    for (idx, event) in events.iter().take(shown).enumerate() {
        out.push_str(&format!(
            "\n{}. <b>{}</b>\n   🕐 {} (UTC+2)\n   📍 {}\n   ⏳ До начала: {}\n   ✅ {} · 🤔 {} · ❌ {}\n   <i>ID:</i> <code>{}</code>\n",
            idx + 1,
            html_escape(&event.title),
            format_event_time(event.starts_at),
            html_escape(&event.location),
            format_countdown(event.starts_at - now_ts),
            rsvp_count(event, "go"),
            rsvp_count(event, "maybe"),
            rsvp_count(event, "no"),
            event.id
        ));
        let description = event.description.trim();
        if !description.is_empty() {
            out.push_str(&format!(
                "   💬 {}\n",
                html_escape(&truncate_chars(description, 80))
            ));
        }
    }
    if events.len() > shown {
        out.push_str(&format!(
            "\n<i>…и ещё {} событий.</i>\n",
            events.len() - shown
        ));
    }
    out.push_str("\n<i>Отменить событие может администратор: <code>/event cancel ID</code>.</i>");
    out
}

// ────────────────────────────────────────────────────────────────────────────
// Напоминания
// ────────────────────────────────────────────────────────────────────────────

/// Условие напоминания: до начала от 1 до 3600 секунд и ещё не напоминали.
fn should_remind(event: &ChatEvent, now_ts: i64) -> bool {
    if event.reminded_1h {
        return false;
    }
    let lead = event.starts_at - now_ts;
    (1..=REMINDER_WINDOW_SECS).contains(&lead)
}

fn reminder_description_block(event: &ChatEvent, max_chars: usize) -> String {
    let description = event.description.trim();
    if description.is_empty() {
        return String::new();
    }
    format!(
        "\n💬 {}\n",
        html_escape(&truncate_chars(description, max_chars))
    )
}

/// ЛС-напоминание конкретному участнику (с упоминанием `tg://user?id=`).
fn render_event_reminder_dm(event: &ChatEvent, rsvp: &EventRsvp, now_ts: i64) -> String {
    let raw_name = rsvp.display_name.trim();
    let name = if raw_name.is_empty() {
        "друг".to_string()
    } else {
        html_escape(&truncate_chars(raw_name, 40))
    };
    let status_line = match rsvp.status.as_str() {
        "go" => "Ты выбрал(а) «✅ Пойду» — ждём тебя!",
        "maybe" => "Ты выбрал(а) «🤔 Может быть» — надеемся, получится прийти!",
        _ => "Ты отметил(а) участие в событии.",
    };
    let lead = (event.starts_at - now_ts).max(0);
    format!(
        "🔔 <a href=\"tg://user?id={}\">{}</a>, напоминаю о событии!\n\n📌 <b>{}</b>\n🕐 <b>{}</b> (UTC+2)\n📍 {}\n{}\n⏳ До начала: <b>{}</b>\n\n{}\n\n<i>До встречи! Карточка события — в чате.</i>",
        rsvp.user_id,
        name,
        html_escape(&event.title),
        format_event_time(event.starts_at),
        html_escape(&event.location),
        reminder_description_block(event, 300),
        format_countdown(lead),
        status_line
    )
}

/// Общее напоминание в чат (если ни одно ЛС не доставлено).
fn render_event_chat_reminder(event: &ChatEvent, now_ts: i64) -> String {
    let lead = (event.starts_at - now_ts).max(0);
    let mut out = format!(
        "🔔 <b>Напоминание о событии</b>\n\n📌 <b>{}</b>\n🕐 <b>{}</b> (UTC+2)\n📍 {}\n{}\n⏳ До начала: <b>{}</b>\n",
        html_escape(&event.title),
        format_event_time(event.starts_at),
        html_escape(&event.location),
        reminder_description_block(event, 300),
        format_countdown(lead)
    );

    let mut expected: Vec<&EventRsvp> = event
        .rsvps
        .values()
        .filter(|r| r.status == "go" || r.status == "maybe")
        .collect();
    expected.sort_by_key(|r| (r.updated_at, r.user_id));
    if !expected.is_empty() {
        let shown = expected.len().min(15);
        let names: Vec<String> = expected
            .iter()
            .take(shown)
            .map(|r| format_rsvp_name(r, 28))
            .collect();
        out.push_str(&format!("\n👥 <b>Собираются:</b> {}", names.join(", ")));
        if expected.len() > shown {
            out.push_str(&format!(" и ещё {}", expected.len() - shown));
        }
        out.push('\n');
    }

    out.push_str("\n<i>Отметься на карточке события — и не пропусти!</i>");
    out
}

/// Один проход планировщика: «захватывает» события к напоминанию и рассылает их.
async fn run_reminder_pass(bot: &Bot, db: &Database, now_ts: i64) {
    let due_ids: Vec<String> = {
        let d = db.data.read().await;
        d.events
            .values()
            .filter(|e| should_remind(e, now_ts))
            .map(|e| e.id.clone())
            .collect()
    };
    if due_ids.is_empty() {
        return;
    }

    for id in due_ids {
        // Атомарно помечаем reminded_1h = true до отправки, чтобы не напомнить дважды.
        let claimed: Option<ChatEvent> = {
            let mut d = db.data.write().await;
            match d.events.get_mut(&id) {
                Some(ev) if should_remind(ev, now_ts) => {
                    ev.reminded_1h = true;
                    Some(ev.clone())
                }
                _ => None,
            }
        };
        let Some(event) = claimed else {
            continue;
        };
        db.save().await;
        send_event_reminders(bot, &event, now_ts).await;
    }
}

/// Рассылает ЛС всем `go`/`maybe`; если ни одно ЛС не доставлено — одно в чат.
async fn send_event_reminders(bot: &Bot, event: &ChatEvent, now_ts: i64) {
    let mut recipients: Vec<&EventRsvp> = event
        .rsvps
        .values()
        .filter(|r| r.status == "go" || r.status == "maybe")
        .collect();
    recipients.sort_by_key(|r| (r.updated_at, r.user_id));

    let mut delivered = 0usize;
    for rsvp in &recipients {
        let text = render_event_reminder_dm(event, rsvp, now_ts);
        match bot
            .send_message_auto(ChatId(rsvp.user_id as i64), text)
            .parse_mode(ParseMode::Html)
            .await
        {
            Ok(_) => delivered += 1,
            Err(e) => log::warn!(
                "Events: failed to DM user {} about event {}: {}",
                rsvp.user_id,
                event.id,
                e
            ),
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }

    if delivered == 0 {
        let chat_text = render_event_chat_reminder(event, now_ts);
        if let Err(e) = bot
            .send_message_auto(ChatId(event.chat_id), chat_text)
            .parse_mode(ParseMode::Html)
            .await
        {
            log::warn!(
                "Events: failed to send chat reminder for event {} in chat {}: {}",
                event.id,
                event.chat_id,
                e
            );
        }
    }

    log::info!(
        "Events: reminder for '{}' ({}) delivered to {}/{} recipients",
        event.title,
        event.id,
        delivered,
        recipients.len()
    );
}

// ────────────────────────────────────────────────────────────────────────────
// Отправка/редактирование
// ────────────────────────────────────────────────────────────────────────────

async fn send_html(
    bot: &Bot,
    chat_id: ChatId,
    text: impl Into<String>,
    keyboard: Option<InlineKeyboardMarkup>,
) -> Option<Message> {
    let text: String = text.into();
    let request = bot
        .send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html);
    let request = match keyboard {
        Some(kb) => request.reply_markup(kb),
        None => request,
    };
    match request.await {
        Ok(message) => Some(message),
        Err(e) => {
            log::warn!("Events: failed to send message to chat {}: {}", chat_id.0, e);
            None
        }
    }
}

fn is_not_modified_error(error: &teloxide::RequestError) -> bool {
    let text = error.to_string().to_lowercase();
    text.contains("message is not modified")
        || text.contains("message not modified")
        || text.contains("messagenotmodified")
}

/// Редактирует карточку. `true` также при «message is not modified».
async fn edit_event_card(
    bot: &Bot,
    chat_id: ChatId,
    message_id: MessageId,
    text: String,
    keyboard: InlineKeyboardMarkup,
) -> bool {
    match bot
        .edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await
    {
        Ok(_) => true,
        Err(e) if is_not_modified_error(&e) => true,
        Err(e) => {
            log::warn!(
                "Events: failed to edit card {} in chat {}: {}",
                message_id.0,
                chat_id.0,
                e
            );
            false
        }
    }
}

/// Перерисовывает карточку события после изменения RSVP.
/// Если сообщение нельзя отредактировать (например, старше 48 часов) —
/// публикует свежую карточку и запоминает её message_id.
async fn refresh_event_card(bot: &Bot, db: &Database, event: &ChatEvent) -> bool {
    let now_ts = Utc::now().timestamp();
    let text = render_event_card(event, now_ts);
    let keyboard = build_event_keyboard(&event.id);
    let chat_id = ChatId(event.chat_id);
    let old_message_id = MessageId(event.message_id);

    if old_message_id.0 != 0
        && edit_event_card(bot, chat_id, old_message_id, text.clone(), keyboard.clone()).await
    {
        return true;
    }

    // Fallback: старое сообщение могло быть удалено или уже недоступно для правки.
    let Some(sent) = send_html(bot, chat_id, text, Some(keyboard)).await else {
        return false;
    };
    db.protect_auto_delete_message(event.chat_id, sent.id.0).await;
    {
        let mut d = db.data.write().await;
        if let Some(ev) = d.events.get_mut(&event.id) {
            ev.message_id = sent.id.0;
        }
    }
    db.save().await;
    if old_message_id.0 != 0 {
        let _ = bot.delete_message(chat_id, old_message_id).await;
    }
    true
}

// ────────────────────────────────────────────────────────────────────────────
// Создание / список / отмена
// ────────────────────────────────────────────────────────────────────────────

fn display_name_for_user(user: &User) -> String {
    let first = user.first_name.trim();
    let last = user.last_name.as_deref().unwrap_or("").trim();
    let full = if last.is_empty() {
        first.to_string()
    } else {
        format!("{} {}", first, last)
    };
    let full = full.trim();
    if full.is_empty() {
        "Участник".to_string()
    } else {
        full.to_string()
    }
}

async fn handle_create_event(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    user: &User,
    args: &str,
) {
    let chat_id = msg.chat.id;
    let user_id = user.id.0;

    if !is_group_admin_or_owner(bot, db, cfg, user_id, chat_id.0).await {
        send_html(
            bot,
            chat_id,
            "⛔ <b>Создавать события могут только администраторы чата.</b>",
            None,
        )
        .await;
        return;
    }

    let draft = match parse_event_args(args) {
        Ok(d) => d,
        Err(e) => {
            send_usage_error(bot, chat_id, &e).await;
            return;
        }
    };
    let now_ts = Utc::now().timestamp();
    let starts_at = match parse_event_datetime(&draft.when_raw, now_ts) {
        Ok(ts) => ts,
        Err(e) => {
            send_usage_error(bot, chat_id, &e).await;
            return;
        }
    };

    let now_ms = Utc::now().timestamp_millis();
    let id = generate_unique_event_id(db, now_ms).await;
    let event = ChatEvent {
        id: id.clone(),
        chat_id: chat_id.0,
        title: draft.title,
        description: draft.description,
        location: draft.location,
        starts_at,
        created_by: user_id,
        created_at: now_ts,
        message_id: 0,
        rsvps: HashMap::new(),
        reminded_1h: false,
    };

    {
        let mut d = db.data.write().await;
        d.events.insert(id.clone(), event.clone());
    }
    db.save().await;

    let card = render_event_card(&event, now_ts);
    let keyboard = build_event_keyboard(&id);
    match send_html(bot, chat_id, card, Some(keyboard)).await {
        Some(sent) => {
            {
                let mut d = db.data.write().await;
                if let Some(ev) = d.events.get_mut(&id) {
                    ev.message_id = sent.id.0;
                }
            }
            // Карточка должна жить до события и после него — защищаем от автоудаления.
            db.protect_auto_delete_message(chat_id.0, sent.id.0).await;
            db.save().await;
            log::info!(
                "Events: created '{}' ({}) in chat {} at {} (msg {})",
                event.title,
                event.id,
                event.chat_id,
                format_event_time(event.starts_at),
                sent.id.0
            );
        }
        None => {
            // Не оставляем «призрак» события без карточки.
            {
                let mut d = db.data.write().await;
                d.events.remove(&id);
            }
            db.save().await;
            send_html(
                bot,
                chat_id,
                "⚠️ Не удалось опубликовать карточку события. Попробуй ещё раз чуть позже.",
                None,
            )
            .await;
        }
    }
}

async fn show_upcoming_events(bot: &Bot, db: &Database, chat_id: ChatId) {
    let now_ts = Utc::now().timestamp();
    let events = {
        let d = db.data.read().await;
        collect_upcoming_events(&d.events, chat_id.0, now_ts)
    };
    let text = render_events_list(&events, now_ts);
    send_html(bot, chat_id, text, None).await;
}

/// Отменяет событие: удаляет из состояния, перерисовывает карточку как отменённую.
async fn cancel_event(bot: &Bot, db: &Database, event: &ChatEvent) -> bool {
    let removed = {
        let mut d = db.data.write().await;
        d.events.remove(&event.id).is_some()
    };
    if !removed {
        return false;
    }
    db.save().await;

    let text = render_cancelled_event_card(event);
    let chat_id = ChatId(event.chat_id);
    let message_id = MessageId(event.message_id);
    let edited = message_id.0 != 0
        && edit_event_card(bot, chat_id, message_id, text.clone(), empty_keyboard()).await;
    if !edited {
        // Если карточку не удалось отредактировать (удалена/старая) — шлём отмену в чат.
        let _ = send_html(bot, chat_id, text, None).await;
    }
    log::info!(
        "Events: cancelled '{}' ({}) in chat {}",
        event.title,
        event.id,
        event.chat_id
    );
    true
}

async fn handle_cancel_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    raw_id: Option<String>,
) {
    let chat_id = msg.chat.id;
    let Some(user) = msg.from.as_ref() else {
        return;
    };
    if !is_group_admin_or_owner(bot, db, cfg, user.id.0, chat_id.0).await {
        send_html(
            bot,
            chat_id,
            "⛔ <b>Отменять события могут только администраторы чата.</b>",
            None,
        )
        .await;
        return;
    }
    let Some(raw_id) = raw_id.filter(|s| !s.trim().is_empty()) else {
        send_html(
            bot,
            chat_id,
            "Укажи ID события: <code>/event cancel ID</code>\n<i>ID можно посмотреть в <code>/event list</code>.</i>",
            None,
        )
        .await;
        return;
    };
    let id = raw_id.trim().trim_start_matches('#').trim().to_string();
    let event = {
        let d = db.data.read().await;
        d.events
            .get(&id)
            .filter(|e| e.chat_id == chat_id.0)
            .cloned()
    };
    let Some(event) = event else {
        send_html(
            bot,
            chat_id,
            "⚠️ Событие с таким ID не найдено в этом чате.",
            None,
        )
        .await;
        return;
    };
    if cancel_event(bot, db, &event).await {
        let _ = send_html(
            bot,
            chat_id,
            format!("🗑 Событие <b>{}</b> отменено.", html_escape(&event.title)),
            None,
        )
        .await;
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Колбэки
// ────────────────────────────────────────────────────────────────────────────

async fn handle_rsvp_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    chat_id: ChatId,
    event_id: &str,
    status: &str,
) {
    let user_id = q.from.id.0;
    let now_ts = Utc::now().timestamp();

    let snapshot = {
        let d = db.data.read().await;
        d.events
            .get(event_id)
            .filter(|e| e.chat_id == chat_id.0)
            .cloned()
    };
    let Some(event) = snapshot else {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⚠️ Событие не найдено или уже отменено.")
            .show_alert(true)
            .await;
        return;
    };
    if now_ts >= event.starts_at {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("🔒 Событие уже началось — запись закрыта.")
            .show_alert(true)
            .await;
        return;
    }

    let display_name = display_name_for_user(&q.from);
    let username = q
        .from
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(|u| u.to_string());

    let updated: Option<ChatEvent> = {
        let mut d = db.data.write().await;
        match d.events.get_mut(event_id) {
            Some(ev) if ev.chat_id == chat_id.0 => {
                ev.rsvps.insert(
                    user_id,
                    EventRsvp {
                        user_id,
                        display_name,
                        username,
                        status: status.to_string(),
                        updated_at: now_ts,
                    },
                );
                Some(ev.clone())
            }
            _ => None,
        }
    };
    let Some(updated) = updated else {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⚠️ Событие не найдено или уже отменено.")
            .show_alert(true)
            .await;
        return;
    };
    db.save().await;

    let toast = match status {
        "go" => "✅ Отмечено: Пойду",
        "maybe" => "🤔 Отмечено: Может быть",
        "no" => "❌ Отмечено: Не смогу",
        _ => "Отмечено",
    };
    let _ = bot.answer_callback_query(q.id.clone()).text(toast).await;

    refresh_event_card(bot, db, &updated).await;
}

async fn handle_cancel_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    chat_id: ChatId,
    user_id: u64,
    event_id: &str,
) {
    let snapshot = {
        let d = db.data.read().await;
        d.events
            .get(event_id)
            .filter(|e| e.chat_id == chat_id.0)
            .cloned()
    };
    let Some(event) = snapshot else {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⚠️ Событие не найдено или уже отменено.")
            .show_alert(true)
            .await;
        return;
    };

    if !is_group_admin_or_owner(bot, db, cfg, user_id, event.chat_id).await {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⛔ Отменять события могут только администраторы чата.")
            .show_alert(true)
            .await;
        return;
    }

    if cancel_event(bot, db, &event).await {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("🗑 Событие отменено")
            .await;
    } else {
        let _ = bot
            .answer_callback_query(q.id.clone())
            .text("⚠️ Событие уже отменено или не найдено.")
            .show_alert(true)
            .await;
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Тесты (без сети): даты, аргументы, карточка, напоминания, колбэки
// ────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn ts_local(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        event_tz()
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .single()
            .expect("корректная локальная дата")
            .timestamp()
    }

    /// 27 декабря 2026, 12:00 по Израилю.
    fn fixed_now() -> i64 {
        ts_local(2026, 12, 27, 12, 0)
    }

    fn make_rsvp(
        user_id: u64,
        display_name: &str,
        username: Option<&str>,
        status: &str,
        updated_at: i64,
    ) -> EventRsvp {
        EventRsvp {
            user_id,
            display_name: display_name.to_string(),
            username: username.map(|u| u.to_string()),
            status: status.to_string(),
            updated_at,
        }
    }

    fn base_event() -> ChatEvent {
        ChatEvent {
            id: "eabc123".to_string(),
            chat_id: -100123,
            title: "Новогодний ужин".to_string(),
            description: "Обсуждаем планы и едим оливье.".to_string(),
            location: "Кафе «Уют»".to_string(),
            starts_at: ts_local(2026, 12, 28, 19, 0),
            created_by: 42,
            created_at: fixed_now(),
            message_id: 777,
            rsvps: HashMap::new(),
            reminded_1h: false,
        }
    }

    fn event_at(starts_at: i64) -> ChatEvent {
        let mut e = base_event();
        e.starts_at = starts_at;
        e
    }

    // ── дата/время ─────────────────────────────────────────────────────────

    #[test]
    fn parses_date_without_year_in_israel_time() {
        let now = fixed_now();
        let got = parse_event_datetime("28.12 19:00", now).expect("валидная дата");
        assert_eq!(got, ts_local(2026, 12, 28, 19, 0));
        // UTC+2: 19:00 по Израилю = 17:00 UTC.
        assert_eq!(
            got,
            Utc.with_ymd_and_hms(2026, 12, 28, 17, 0, 0)
                .single()
                .unwrap()
                .timestamp()
        );
    }

    #[test]
    fn parses_date_with_explicit_year_and_single_digit_hour() {
        let now = fixed_now();
        let got = parse_event_datetime("01.01.2027 9:05", now).expect("валидная дата");
        assert_eq!(got, ts_local(2027, 1, 1, 9, 5));
    }

    #[test]
    fn accepts_extra_spaces_around_datetime() {
        let now = fixed_now();
        let got = parse_event_datetime("  28.12   19:00  ", now).expect("валидная дата");
        assert_eq!(got, ts_local(2026, 12, 28, 19, 0));
    }

    #[test]
    fn omitted_year_rolls_to_next_year_when_date_already_passed() {
        let now = fixed_now(); // 27.12.2026 12:00
        let got = parse_event_datetime("01.01 00:00", now).expect("перенос на следующий год");
        assert_eq!(got, ts_local(2027, 1, 1, 0, 0));

        // Даже «сегодняшнее» время, которое уже прошло, переносится на следующий год.
        let got_same_day_past = parse_event_datetime("27.12 11:59", now).expect("перенос");
        assert_eq!(got_same_day_past, ts_local(2027, 12, 27, 11, 59));

        // А будущее сегодняшнее время остаётся в текущем году.
        let got_same_day_future = parse_event_datetime("27.12 12:01", now).expect("этот год");
        assert_eq!(got_same_day_future, ts_local(2026, 12, 27, 12, 1));
    }

    #[test]
    fn leap_day_is_valid_only_in_leap_year() {
        let now = fixed_now();
        assert_eq!(
            parse_event_datetime("29.02.2028 10:00", now).expect("2028 високосный"),
            ts_local(2028, 2, 29, 10, 0)
        );
        assert!(parse_event_datetime("29.02.2026 10:00", now).is_err());
        assert!(parse_event_datetime("29.02 10:00", now).is_err());
    }

    #[test]
    fn rejects_invalid_datetime_formats_and_values() {
        let now = fixed_now();
        for bad in [
            "",
            "28.12",
            "28.12.2026",
            "19:00",
            "28.12 19",
            "28.12 19:00:00",
            "28.12 24:00",
            "28.12 19:60",
            "32.12 10:00",
            "00.12 10:00",
            "28.13 10:00",
            "28.0 10:00",
            "28.12.26.1 10:00",
            "garbage",
            "28/12 19:00",
            "28.12 7pm",
            "28.12.2026 10:00 лишнее",
        ] {
            assert!(
                parse_event_datetime(bad, now).is_err(),
                "должно отклоняться: {bad:?}"
            );
        }
    }

    #[test]
    fn rejects_explicit_past_and_too_far_future_dates() {
        let now = fixed_now();
        // Явно указанный прошлый год — ошибка, а не перенос.
        assert!(parse_event_datetime("01.01.2020 10:00", now).is_err());
        assert!(parse_event_datetime("27.12.2026 11:59", now).is_err());
        // Ровно «сейчас» тоже уже прошло.
        assert!(parse_event_datetime("27.12.2026 12:00", now).is_err());
        // Слишком далёкое будущее.
        assert!(parse_event_datetime("01.01.2099 10:00", now).is_err());
        // Ближайшее будущее — ок.
        assert!(parse_event_datetime("27.12.2026 12:01", now).is_ok());
        assert!(parse_event_datetime("28.12.2026 12:00", now).is_ok());
    }

    #[test]
    fn timezone_is_fixed_utc_plus_two() {
        // 31.12.2026 22:00 UTC = 01.01.2027 00:00 по Израилю.
        let utc = Utc
            .with_ymd_and_hms(2026, 12, 31, 22, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        assert_eq!(format_event_time(utc), "01.01.2027 00:00");
        assert_eq!(format_event_time(ts_local(2026, 12, 28, 19, 0)), "28.12.2026 19:00");
    }

    // ── разбор аргументов ─────────────────────────────────────────────────

    #[test]
    fn parses_full_args_with_description() {
        let d = parse_event_args(
            "Новогодний ужин | 28.12 19:00 | Кафе «Уют» | Обсуждаем планы и едим оливье.",
        )
        .expect("валидные аргументы");
        assert_eq!(d.title, "Новогодний ужин");
        assert_eq!(d.when_raw, "28.12 19:00");
        assert_eq!(d.location, "Кафе «Уют»");
        assert_eq!(d.description, "Обсуждаем планы и едим оливье.");
    }

    #[test]
    fn description_is_optional() {
        let d = parse_event_args("Встреча | 01.01.2027 10:00 | Парк").expect("без описания");
        assert_eq!(d.title, "Встреча");
        assert_eq!(d.when_raw, "01.01.2027 10:00");
        assert_eq!(d.location, "Парк");
        assert_eq!(d.description, "");

        let with_empty_tail = parse_event_args("Встреча | 01.01.2027 10:00 | Парк | ")
            .expect("пустое описание");
        assert_eq!(with_empty_tail.description, "");
    }

    #[test]
    fn description_may_contain_pipes_and_newlines() {
        let d = parse_event_args("A | 01.01.2027 10:00 | B | первая | вторая\nтретья")
            .expect("пайпы в описании");
        assert_eq!(d.title, "A");
        assert_eq!(d.location, "B");
        assert_eq!(d.description, "первая | вторая\nтретья");
    }

    #[test]
    fn trims_and_normalizes_inline_fields() {
        let d = parse_event_args("  Вечеринка   у   моря  |  28.12   19:00  |  Набережная  ")
            .expect("нормализация");
        assert_eq!(d.title, "Вечеринка у моря");
        assert_eq!(d.when_raw, "28.12 19:00");
        assert_eq!(d.location, "Набережная");
    }

    #[test]
    fn rejects_missing_or_empty_fields() {
        for bad in [
            "",
            "   ",
            "Только название",
            "Название | 28.12 19:00",
            " | 28.12 19:00 | Место",
            "Название |  | Место",
            "Название | 28.12 19:00 | ",
            "Название | 28.12 19:00 | Место | Описание | ещё",
        ] {
            if bad == "Название | 28.12 19:00 | Место | Описание | ещё" {
                // Лишние `|` уходят в описание — это допустимо.
                let d = parse_event_args(bad).expect("лишние пайпы в описании");
                assert_eq!(d.description, "Описание | ещё");
                continue;
            }
            assert!(parse_event_args(bad).is_err(), "должно отклоняться: {bad:?}");
        }
    }

    #[test]
    fn rejects_too_long_fields() {
        let long_title = "я".repeat(MAX_TITLE_CHARS + 1);
        let long_place = "м".repeat(MAX_LOCATION_CHARS + 1);
        let long_desc = "о".repeat(MAX_DESCRIPTION_CHARS + 1);
        assert!(parse_event_args(&format!("{long_title} | 28.12 19:00 | Место")).is_err());
        assert!(parse_event_args(&format!("A | 28.12 19:00 | {long_place}")).is_err());
        assert!(parse_event_args(&format!("A | 28.12 19:00 | Место | {long_desc}")).is_err());
        // На границе — ок.
        let at_limit = "я".repeat(MAX_TITLE_CHARS);
        assert!(parse_event_args(&format!("{at_limit} | 28.12 19:00 | Место")).is_ok());
    }

    // ── команды ────────────────────────────────────────────────────────────

    #[test]
    fn recognizes_event_commands() {
        assert_eq!(
            parse_event_command("/event A | 28.12 19:00 | M"),
            Some(EventCommand::Create("A | 28.12 19:00 | M".to_string()))
        );
        assert_eq!(parse_event_command("/event"), Some(EventCommand::Usage));
        assert_eq!(parse_event_command("/event@apex_bot"), Some(EventCommand::Usage));
        assert_eq!(
            parse_event_command("/event@apex_bot list"),
            Some(EventCommand::List)
        );
        assert_eq!(parse_event_command("/event list"), Some(EventCommand::List));
        assert_eq!(parse_event_command("/event LIST"), Some(EventCommand::List));
        assert_eq!(parse_event_command("/events"), Some(EventCommand::List));
        assert_eq!(
            parse_event_command("/events@apex_bot"),
            Some(EventCommand::List)
        );
        assert_eq!(
            parse_event_command("/event cancel eabc123"),
            Some(EventCommand::Cancel(Some("eabc123".to_string())))
        );
        assert_eq!(
            parse_event_command("/event cancel #eabc123"),
            Some(EventCommand::Cancel(Some("eabc123".to_string())))
        );
        assert_eq!(
            parse_event_command("/event cancel"),
            Some(EventCommand::Cancel(None))
        );
        // Русские алиасы.
        assert_eq!(
            parse_event_command("/событие Встреча | 28.12 19:00 | Парк"),
            Some(EventCommand::Create("Встреча | 28.12 19:00 | Парк".to_string()))
        );
        assert_eq!(parse_event_command("/события"), Some(EventCommand::List));
    }

    #[test]
    fn ignores_unrelated_messages() {
        for text in [
            "привет",
            "просто текст /event внутри",
            "event A | 28.12 19:00 | M",
            "/eventual A | 28.12 19:00 | M",
            "/events2",
            "/event-helper",
            "/",
            "",
        ] {
            assert_eq!(parse_event_command(text), None, "не команда: {text:?}");
        }
    }

    #[test]
    fn help_keyword_shows_usage_not_list() {
        assert_eq!(parse_event_command("/event help"), Some(EventCommand::Usage));
        assert_eq!(parse_event_command("/event помощь"), Some(EventCommand::Usage));
    }

    // ── карточка и клавиатура ─────────────────────────────────────────────

    #[test]
    fn renders_card_with_all_fields_and_rsvp_counts() {
        let mut event = base_event();
        event.rsvps.insert(
            101,
            make_rsvp(101, "Аня", None, "go", 100),
        );
        event.rsvps.insert(
            102,
            make_rsvp(102, "Борис", Some("boris"), "maybe", 101),
        );
        event.rsvps.insert(
            103,
            make_rsvp(103, "Вика", None, "no", 102),
        );
        event.rsvps.insert(
            104,
            make_rsvp(104, "Гоша", None, "go", 103),
        );

        let card = render_event_card(&event, fixed_now());
        assert!(card.contains("Новогодний ужин"));
        assert!(card.contains("28.12.2026 19:00"));
        assert!(card.contains("UTC+2"));
        assert!(card.contains("Кафе «Уют»"));
        assert!(card.contains("Обсуждаем планы и едим оливье."));
        assert!(card.contains("✅ <b>Пойду (2)</b>"));
        assert!(card.contains("🤔 <b>Может быть (1)</b>"));
        assert!(card.contains("❌ <b>Не смогу (1)</b>"));
        assert!(card.contains("@boris"));
        assert!(card.contains("tg://user?id=101"));
        assert!(card.contains("tg://user?id=104"));
        assert!(card.contains("Аня"));
        assert!(card.contains("Гоша"));
        assert!(card.contains("Вика"));
        assert!(card.contains("До начала:"));
    }

    #[test]
    fn card_counts_follow_status_changes() {
        let mut event = base_event();
        event.rsvps.insert(101, make_rsvp(101, "Аня", None, "go", 100));
        let before = render_event_card(&event, fixed_now());
        assert!(before.contains("✅ <b>Пойду (1)</b>"));
        assert!(before.contains("🤔 <b>Может быть (0)</b>"));

        // Аня передумала: go → maybe.
        event.rsvps.insert(101, make_rsvp(101, "Аня", None, "maybe", 200));
        let after = render_event_card(&event, fixed_now());
        assert!(after.contains("✅ <b>Пойду (0)</b>"));
        assert!(after.contains("🤔 <b>Может быть (1)</b>"));

        // Затем → no.
        event.rsvps.insert(101, make_rsvp(101, "Аня", None, "no", 300));
        let after_no = render_event_card(&event, fixed_now());
        assert!(after_no.contains("🤔 <b>Может быть (0)</b>"));
        assert!(after_no.contains("❌ <b>Не смогу (1)</b>"));
    }

    #[test]
    fn card_escapes_html_from_title_place_description_and_names() {
        let mut event = base_event();
        event.title = "Ужин <b>&</b> встреча".to_string();
        event.location = "Кафе <script>alert(1)</script> & \"Уют\"".to_string();
        event.description = "<i>описание</i> & <script>".to_string();
        event
            .rsvps
            .insert(201, make_rsvp(201, "<b>Злой</b> & Ко", None, "go", 100));
        event
            .rsvps
            .insert(202, make_rsvp(202, "user", Some("bad<name>&"), "maybe", 101));

        let card = render_event_card(&event, fixed_now());
        assert!(card.contains("Ужин &lt;b&gt;&amp;&lt;/b&gt; встреча"));
        assert!(card.contains("Кафе &lt;script&gt;alert(1)&lt;/script&gt; &amp; \"Уют\""));
        assert!(card.contains("&lt;i&gt;описание&lt;/i&gt; &amp; &lt;script&gt;"));
        assert!(card.contains("&lt;b&gt;Злой&lt;/b&gt; &amp; Ко"));
        assert!(card.contains("@bad&lt;name&gt;&amp;"));
        assert!(!card.contains("<script>"));
        assert!(!card.contains("<b>Злой</b>"));
    }

    #[test]
    fn card_marks_started_event_and_never_exceeds_telegram_limit() {
        let mut event = base_event();
        event.description = "&".repeat(MAX_DESCRIPTION_CHARS);
        for i in 0..180u64 {
            event.rsvps.insert(
                1000 + i,
                make_rsvp(
                    1000 + i,
                    &format!("Очень длинное имя участника номер {i} & <друзья>"),
                    None,
                    match i % 3 {
                        0 => "go",
                        1 => "maybe",
                        _ => "no",
                    },
                    100 + i as i64,
                ),
            );
        }
        let upcoming = render_event_card(&event, fixed_now());
        assert!(upcoming.chars().count() <= TELEGRAM_TEXT_LIMIT);
        assert!(upcoming.contains("✅ <b>Пойду (60)</b>"));

        let started = render_event_card(&event, event.starts_at + 10);
        assert!(started.chars().count() <= TELEGRAM_TEXT_LIMIT);
        assert!(started.contains("Событие уже началось"));
    }

    #[test]
    fn cancelled_card_is_rendered_and_escaped() {
        let mut event = base_event();
        event.title = "Ужин <b>".to_string();
        let card = render_cancelled_event_card(&event);
        assert!(card.contains("СОБЫТИЕ ОТМЕНЕНО"));
        assert!(card.contains("Ужин &lt;b&gt;"));
        assert!(card.contains("Кафе «Уют»"));
        assert!(card.contains("28.12.2026 19:00"));
    }

    #[test]
    fn keyboard_has_required_rsvp_buttons_with_unique_event_callbacks() {
        let kb = build_event_keyboard("eabc123");
        let json = serde_json::to_value(&kb).expect("сериализация клавиатуры");
        let raw = json.to_string();
        assert!(raw.contains("✅ Пойду"));
        assert!(raw.contains("🤔 Может быть"));
        assert!(raw.contains("❌ Не смогу"));
        assert!(raw.contains("event_go_eabc123"));
        assert!(raw.contains("event_maybe_eabc123"));
        assert!(raw.contains("event_no_eabc123"));
        assert!(raw.contains("event_cancel_eabc123"));

        // Кнопки разных событий не пересекаются.
        let other = serde_json::to_value(build_event_keyboard("efed999"))
            .unwrap()
            .to_string();
        assert!(!other.contains("event_go_eabc123"));
        assert!(other.contains("event_go_efed999"));

        // Ровно 3 кнопки статусов + 1 кнопка отмены.
        let rows = json
            .get("inline_keyboard")
            .and_then(|v| v.as_array())
            .expect("inline_keyboard — массив рядов");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].as_array().unwrap().len(), 3);
        assert_eq!(rows[1].as_array().unwrap().len(), 1);
    }

    #[test]
    fn parses_event_callbacks_and_ignores_foreign_data() {
        assert_eq!(
            parse_event_callback("event_go_eabc123"),
            Some(("go", "eabc123"))
        );
        assert_eq!(
            parse_event_callback("event_maybe_eabc123"),
            Some(("maybe", "eabc123"))
        );
        assert_eq!(
            parse_event_callback("event_no_eabc123"),
            Some(("no", "eabc123"))
        );
        assert_eq!(
            parse_event_callback("event_cancel_eabc123"),
            Some(("cancel", "eabc123"))
        );
        for bad in [
            "event_",
            "event_go_",
            "event_go",
            "event__eabc123",
            "snowshop_open",
            "admin_event_go_x",
            "",
        ] {
            assert_eq!(parse_event_callback(bad), None, "не event-колбэк: {bad:?}");
        }
    }

    #[test]
    fn generated_event_ids_are_callback_safe_and_unique() {
        let ids: Vec<String> = (0..50).map(|_| generate_event_id(1_800_000_000_000)).collect();
        for id in &ids {
            assert!(id.starts_with('e'));
            assert!(id.chars().all(|c| c.is_ascii_hexdigit()), "id: {id}");
            assert!(!id.contains('_'), "id не должен содержать '_': {id}");
            assert!(format!("event_maybe_{id}").len() <= 64);
        }
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "ID должны быть уникальными");
    }

    // ── список событий ────────────────────────────────────────────────────

    #[test]
    fn collects_only_upcoming_events_of_this_chat_sorted_by_start() {
        let now = fixed_now();
        let mut map: HashMap<String, ChatEvent> = HashMap::new();
        let mut later = event_at(now + 7_200);
        later.id = "elater".to_string();
        later.title = "Позже".to_string();
        let mut sooner = event_at(now + 3_600);
        sooner.id = "esooner".to_string();
        sooner.title = "Скоро".to_string();
        let mut past = event_at(now - 10);
        past.id = "epast".to_string();
        past.title = "Прошло".to_string();
        let mut other_chat = event_at(now + 1_800);
        other_chat.id = "eother".to_string();
        other_chat.chat_id = -100999;
        other_chat.title = "Другой чат".to_string();
        for e in [later, sooner, past, other_chat] {
            map.insert(e.id.clone(), e);
        }
        let upcoming = collect_upcoming_events(&map, -100123, now);
        let ids: Vec<&str> = upcoming.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["esooner", "elater"]);
    }

    #[test]
    fn events_list_renders_titles_dates_counts_and_empty_state() {
        let now = fixed_now();
        let empty = render_events_list(&[], now);
        assert!(empty.contains("Ближайших событий пока нет"));

        let mut event = base_event();
        event.rsvps.insert(101, make_rsvp(101, "Аня", None, "go", 100));
        event.rsvps.insert(102, make_rsvp(102, "Борис", Some("boris"), "maybe", 101));
        event.rsvps.insert(103, make_rsvp(103, "Вика", None, "no", 102));
        let list = render_events_list(&[event], now);
        assert!(list.contains("Новогодний ужин"));
        assert!(list.contains("28.12.2026 19:00"));
        assert!(list.contains("Кафе «Уют»"));
        assert!(list.contains("✅ 1 · 🤔 1 · ❌ 1"));
        assert!(list.contains("eabc123"));
        assert!(list.contains("До начала:"));
    }

    // ── напоминания ───────────────────────────────────────────────────────

    #[test]
    fn reminder_window_is_one_to_sixty_minutes_before_start() {
        let now = fixed_now();
        let mut event = base_event();

        event.starts_at = now + 3_601;
        assert!(!should_remind(&event, now));
        event.starts_at = now + 3_600;
        assert!(should_remind(&event, now));
        event.starts_at = now + 1;
        assert!(should_remind(&event, now));
        event.starts_at = now; // уже началось
        assert!(!should_remind(&event, now));
        event.starts_at = now - 5;
        assert!(!should_remind(&event, now));

        // Уже напоминали — второй раз нельзя.
        event.starts_at = now + 600;
        event.reminded_1h = true;
        assert!(!should_remind(&event, now));
        event.reminded_1h = false;
        assert!(should_remind(&event, now));
    }

    #[test]
    fn reminder_dm_contains_title_time_place_and_user_mention() {
        let now = fixed_now();
        let event = event_at(ts_local(2026, 12, 28, 19, 0));
        let rsvp = make_rsvp(777, "Аня <3>", Some("anya"), "go", 100);
        let text = render_event_reminder_dm(&event, &rsvp, now);
        assert!(text.contains("Новогодний ужин"));
        assert!(text.contains("28.12.2026 19:00"));
        assert!(text.contains("UTC+2"));
        assert!(text.contains("Кафе «Уют»"));
        assert!(text.contains("tg://user?id=777"));
        assert!(text.contains("Аня &lt;3&gt;"));
        assert!(text.contains("Пойду"));
        assert!(text.contains("До начала:"));
        assert!(!text.contains("Аня <3>"));

        // «Может быть» тоже получает напоминание со своим текстом.
        let maybe = make_rsvp(778, "Борис", Some("boris"), "maybe", 101);
        let text_maybe = render_event_reminder_dm(&event, &maybe, now);
        assert!(text_maybe.contains("Может быть"));
    }

    #[test]
    fn chat_reminder_contains_event_details_and_expected_people() {
        let now = fixed_now();
        let mut event = event_at(ts_local(2026, 12, 28, 19, 0));
        event.rsvps.insert(101, make_rsvp(101, "Аня", None, "go", 100));
        event.rsvps.insert(102, make_rsvp(102, "Борис", Some("boris"), "maybe", 101));
        event.rsvps.insert(103, make_rsvp(103, "Вика", None, "no", 102));
        let text = render_event_chat_reminder(&event, now);
        assert!(text.contains("Напоминание о событии"));
        assert!(text.contains("Новогодний ужин"));
        assert!(text.contains("28.12.2026 19:00"));
        assert!(text.contains("Кафе «Уют»"));
        assert!(text.contains("tg://user?id=101"));
        assert!(text.contains("@boris"));
        assert!(!text.contains("tg://user?id=103"), "no-участники не упоминаются");
        assert!(text.contains("До начала:"));
    }
}
