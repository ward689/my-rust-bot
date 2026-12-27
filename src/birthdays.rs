//! 🎂 Дни рождения, регистрируемые администраторами в админ-панели.
//!
//! Публичной команды `/birthday` нет: регистрация доступна только
//! администраторам чата и целиком проходит в личном чате с ботом.
//!
//! Поток из двух шагов:
//! 1. `admin_birthdays_{chat_id}` (кнопка в админ-панели) или
//!    `admin_birthday_add_{chat_id}` → админ вводит `@username` участника;
//! 2. админ вводит дату `ДД.ММ` / `ДД.ММ.ГГГГ` → запись сохраняется.
//!
//! Список и удаление:
//! * `admin_birthdays_{chat_id}` / `admin_birthdays_{chat_id}_{page}` — список,
//!   отсортированный по ближайшей дате;
//! * `admin_birthday_add_{chat_id}` — добавить ещё;
//! * `admin_birthday_remove_{chat_id}_{user_id}` — удалить запись;
//! * `admin_birthday_add_cancel_{chat_id}` — кнопка «Отмена» под подсказкой.
//!
//! Все сообщения отправляются только в ЛС администратора (кроме поздравителя),
//! данные дней рождения никогда не публикуются в групповом чате.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::{BirthdayEntry, Database, PendingAction};
use crate::logger::html_escape;
use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use std::time::Duration;
use teloxide::prelude::*;
use teloxide::types::{
    CallbackQuery, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, Message, MessageId,
    ParseMode, Recipient,
};

/// Израильское время в требованиях зафиксировано как UTC+2 (без перехода на летнее).
const ISRAEL_UTC_OFFSET_SECS: i32 = 2 * 3600;
/// Поздравления отправляются только с 09:00 по израильскому времени.
const GREETING_START_HOUR: u32 = 9;
/// Награда имениннику — один раз в год на чат/пользователя.
const BIRTHDAY_REWARD_COINS: i64 = 100;
/// Как часто планировщик проверяет, не наступило ли 09:00 / не появились ли новые записи.
const SCHEDULER_TICK_SECS: u64 = 30;
/// Сколько записей показывать на одной странице списка.
const LIST_PAGE_SIZE: usize = 15;
/// Минимальный и максимальный допустимый год рождения.
const MIN_BIRTH_YEAR: i32 = 1900;

// ============================================================
// Время и даты
// ============================================================

/// Текущее время в израильском поясе (фиксированный UTC+2).
fn israel_now() -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(ISRAEL_UTC_OFFSET_SECS).expect("valid UTC+2 offset");
    Utc::now().with_timezone(&offset)
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Число дней в месяце. Для февраля без года допускаем 29 дней,
/// чтобы можно было сохранить «29.02» без указания года.
fn days_in_month(month: u8, year: Option<i32>) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => match year {
            Some(y) if !is_leap_year(y) => 28,
            _ => 29,
        },
        _ => 0,
    }
}

fn parse_digits(part: &str, min_len: usize, max_len: usize) -> Option<u32> {
    if part.len() < min_len || part.len() > max_len || part.is_empty() {
        return None;
    }
    if !part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    part.parse::<u32>().ok()
}

/// Разбирает дату рождения: `ДД.ММ`, `ДД.ММ.ГГГГ` или `ДД.ММ.ГГ`.
///
/// Допускаются разделители `.`, `-`, `/` и пробелы по краям. День и месяц
/// можно писать одной цифрой (`1.2`). Двузначный год трактуется как
/// `19xx` для 30..99 и `20xx` для 00..29. Год не может быть в будущем
/// относительно `current_year`; без года 29.02 разрешено.
///
/// Возвращает `(day, month, year)` либо `None` для несуществующей даты.
fn parse_birth_date(input: &str, current_year: i32) -> Option<(u8, u8, Option<i32>)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed
        .split(|c| c == '.' || c == '-' || c == '/')
        .collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }

    let day = parse_digits(parts[0], 1, 2)? as u8;
    let month = parse_digits(parts[1], 1, 2)? as u8;
    let year = if parts.len() == 3 {
        let raw_year = parse_digits(parts[2], 2, 4)?;
        let parsed = match raw_year {
            // 4 цифры — полный год.
            1000..=9999 => raw_year as i32,
            // 2 цифры — сокращённый год.
            0..=99 => {
                if raw_year >= 30 {
                    1900 + raw_year as i32
                } else {
                    2000 + raw_year as i32
                }
            }
            _ => return None,
        };
        if parsed < MIN_BIRTH_YEAR || parsed > current_year {
            return None;
        }
        Some(parsed)
    } else {
        None
    };

    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    if day > days_in_month(month, year) {
        return None;
    }
    Some((day, month, year))
}

fn birthday_date_label(day: u8, month: u8) -> String {
    format!("{:02}.{:02}", day, month)
}

fn birthday_full_date_label(day: u8, month: u8, year: Option<i32>) -> String {
    match year {
        Some(y) => format!("{:02}.{:02}.{}", day, month, y),
        None => birthday_date_label(day, month),
    }
}

// ============================================================
// Ключи и «одна поздравительная отметка в год»
// ============================================================

/// Ключ записи в `AppData.birthdays`: `"{chat_id}:{user_id}"`.
fn birthday_key(chat_id: i64, user_id: u64) -> String {
    format!("{}:{}", chat_id, user_id)
}

/// Ключ отметки в `AppData.birthday_greeted`: `"{chat_id}:{user_id}:{year}"`.
fn greeting_key(chat_id: i64, user_id: u64, year: i32) -> String {
    format!("{}:{}:{}", chat_id, user_id, year)
}

/// Поздравлять можно только с 09:00 по местному времени (UTC+2).
fn is_birthday_greeting_time(local_hour: u32) -> bool {
    local_hour >= GREETING_START_HOUR
}

fn birthday_matches(entry: &BirthdayEntry, month: u8, day: u8) -> bool {
    entry.month == month && entry.day == day
}

/// Ключ сортировки «ближайший день рождения»: сегодняшние и будущие даты
/// этого года идут первыми, прошедшие — в конце (как следующие в году).
fn upcoming_sort_key(month: u8, day: u8, today_month: u8, today_day: u8) -> (u8, u8) {
    if (month, day) >= (today_month, today_day) {
        (month, day)
    } else {
        (month.saturating_add(12), day)
    }
}

/// Сортирует записи по ближайшей дате; при равных датах — по имени и ID.
fn sort_birthdays_upcoming(entries: &mut [BirthdayEntry], today_month: u8, today_day: u8) {
    entries.sort_by(|a, b| {
        upcoming_sort_key(a.month, a.day, today_month, today_day)
            .cmp(&upcoming_sort_key(b.month, b.day, today_month, today_day))
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
}

// ============================================================
// Ввод/отмена и username
// ============================================================

fn is_cancel_text(text: &str) -> bool {
    let low = text.trim().to_lowercase();
    if matches!(
        low.as_str(),
        "отмена" | "отменить" | "отмена!" | "отмена." | "cancel"
    ) {
        return true;
    }
    low == "/cancel"
        || low.starts_with("/cancel@")
        || low.starts_with("/cancel ")
        || low.starts_with("/cancel\n")
}

/// Приводит ввод к нижнему регистру username: снимает `@`, ссылки `t.me/…`,
/// пробелы и завершающий `/`. Возвращает `None` для заведомо неверного формата.
fn normalize_username_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let mut candidate: &str = lower.as_str();
    for prefix in ["https://t.me/", "http://t.me/", "t.me/"] {
        if let Some(rest) = candidate.strip_prefix(prefix) {
            candidate = rest;
            break;
        }
    }
    let clean = candidate
        .trim()
        .trim_start_matches('@')
        .trim_end_matches('/')
        .to_string();
    if clean.is_empty() || clean.len() > 32 {
        return None;
    }
    if !clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(clean)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn cancel_keyboard(target_chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "❌ Отмена",
        format!("admin_birthday_add_cancel_{}", target_chat_id),
    )]])
}

// ============================================================
// Callback-данные
// ============================================================

fn parse_chat_callback(rest: &str) -> Option<i64> {
    let chat_id = rest.trim().parse::<i64>().ok()?;
    if chat_id == 0 {
        None
    } else {
        Some(chat_id)
    }
}

/// `admin_birthdays_{chat_id}` или `admin_birthdays_{chat_id}_{page}`.
fn parse_list_callback(rest: &str) -> Option<(i64, usize)> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if let Ok(chat_id) = rest.parse::<i64>() {
        return if chat_id == 0 { None } else { Some((chat_id, 0)) };
    }
    let (chat_part, page_part) = rest.rsplit_once('_')?;
    let chat_id = chat_part.parse::<i64>().ok()?;
    if chat_id == 0 || page_part.is_empty() || !page_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let page = page_part.parse::<usize>().ok()?;
    Some((chat_id, page))
}

/// `admin_birthday_add_{chat_id}`.
fn parse_add_callback(rest: &str) -> Option<i64> {
    parse_chat_callback(rest)
}

/// `admin_birthday_remove_{chat_id}_{user_id}`.
fn parse_remove_callback(rest: &str) -> Option<(i64, u64)> {
    let (chat_part, uid_part) = rest.trim().rsplit_once('_')?;
    let chat_id = chat_part.parse::<i64>().ok()?;
    let user_id = uid_part.parse::<u64>().ok()?;
    if chat_id == 0 || user_id == 0 {
        return None;
    }
    Some((chat_id, user_id))
}

// ============================================================
// Небольшие помощники для БД (блокировки не держим на await!)
// ============================================================

async fn chat_title_for(db: &Database, chat_id: i64) -> String {
    db.get_chat(chat_id)
        .await
        .map(|c| c.title.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| format!("чат {}", chat_id))
}

async fn collect_birthdays(db: &Database, chat_id: i64) -> Vec<BirthdayEntry> {
    let guard = db.data.read().await;
    guard
        .birthdays
        .values()
        .filter(|e| e.chat_id == chat_id)
        .cloned()
        .collect()
}

/// Сохраняет запись, возвращая `true`, если запись этого участника уже была.
async fn save_birthday_entry(db: &Database, entry: BirthdayEntry) -> bool {
    let key = birthday_key(entry.chat_id, entry.user_id);
    let existed = {
        let mut guard = db.data.write().await;
        let existed = guard.birthdays.contains_key(&key);
        guard.birthdays.insert(key, entry);
        existed
    };
    db.save().await;
    existed
}

async fn remove_birthday_entry(db: &Database, chat_id: i64, user_id: u64) -> bool {
    let key = birthday_key(chat_id, user_id);
    let removed = {
        let mut guard = db.data.write().await;
        guard.birthdays.remove(&key).is_some()
    };
    if removed {
        db.save().await;
    }
    removed
}

/// Снимает pending только если это действие регистрации дня рождения;
/// чужие ожидающие действия (пароль, монеты и т.п.) не трогаем.
async fn clear_birthday_pending(db: &Database, user_id: u64) -> bool {
    let removed = {
        let mut guard = db.data.write().await;
        let is_birthday = matches!(
            guard.pending_actions.get(&user_id),
            Some(PendingAction::WaitingForBirthdayUsername { .. })
                | Some(PendingAction::WaitingForBirthdayDate { .. })
        );
        if is_birthday {
            guard.pending_actions.remove(&user_id);
            true
        } else {
            false
        }
    };
    if removed {
        db.save().await;
    }
    removed
}

// ============================================================
// Поиск участника по username / ID
// ============================================================

struct ResolvedTarget {
    uid: u64,
    name: String,
    username: Option<String>,
}

fn clean_username(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_start_matches('@')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Ищет участника: сначала в базе бота (username → user_id), затем через
/// `get_chat("@username")`. Для числового ID дополнительно пробует `get_chat(id)`.
async fn resolve_target_by_uid(
    bot: &Bot,
    db: &Database,
    uid: u64,
    fallback_username: Option<String>,
) -> ResolvedTarget {
    let (db_username, mut name) = db.get_user_display_info(uid).await;
    let mut username = clean_username(db_username.as_deref().unwrap_or(""))
        .or_else(|| clean_username(fallback_username.as_deref().unwrap_or("")));
    let placeholder = name.trim().is_empty() || name == format!("ID {}", uid);

    if placeholder || username.is_none() {
        if let Ok(chat) = bot.get_chat(ChatId(uid as i64)).await {
            // Нас интересует только личный чат пользователя (положительный ID).
            if chat.id.0 > 0 {
                if username.is_none() {
                    if let Some(un) = chat.username() {
                        username = clean_username(un);
                    }
                }
                if placeholder {
                    if let Some(first) = chat.first_name().filter(|s| !s.trim().is_empty()) {
                        name = first.to_string();
                    } else if let Some(title) = chat.title().filter(|s| !s.trim().is_empty()) {
                        name = title.to_string();
                    }
                }
            }
        }
    }

    if name.trim().is_empty() {
        name = format!("ID {}", uid);
    }

    ResolvedTarget {
        uid,
        name: name.trim().to_string(),
        username,
    }
}

async fn resolve_target(bot: &Bot, db: &Database, raw: &str) -> Option<ResolvedTarget> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    // Числовой Telegram ID тоже принимаем — он однозначен.
    if let Ok(uid) = raw.parse::<u64>() {
        if uid == 0 {
            return None;
        }
        return Some(resolve_target_by_uid(bot, db, uid, None).await);
    }

    let normalized = normalize_username_input(raw)?;
    if let Some(uid) = db.get_user_id_by_username(&normalized).await {
        return Some(resolve_target_by_uid(bot, db, uid, Some(normalized)).await);
    }

    // Fallback: Telegram API по публичному username.
    if let Ok(chat) = bot
        .get_chat(Recipient::ChannelUsername(format!("@{}", normalized)))
        .await
    {
        if chat.id.0 > 0 {
            let uid = chat.id.0 as u64;
            let username = chat
                .username()
                .and_then(clean_username)
                .or(Some(normalized.clone()));
            let name = chat
                .first_name()
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    chat.title()
                        .map(|s| s.to_string())
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or_else(|| {
                    format!("@{}", username.clone().unwrap_or_else(|| normalized.clone()))
                });
            return Some(ResolvedTarget { uid, name, username });
        }
    }

    None
}

// ============================================================
// Отображение
// ============================================================

/// Отображаемое имя для ссылки/поздравления: `@username` или имя.
fn entry_link_label(entry: &BirthdayEntry) -> String {
    if let Some(username) = clean_username(entry.username.as_deref().unwrap_or("")) {
        format!("@{}", username)
    } else if !entry.display_name.trim().is_empty() {
        entry.display_name.trim().to_string()
    } else {
        format!("ID {}", entry.user_id)
    }
}

/// HTML-ссылка `tg://user?id=…` с username и/или именем.
fn entry_text_html(entry: &BirthdayEntry) -> String {
    let username = clean_username(entry.username.as_deref().unwrap_or(""));
    let name = entry.display_name.trim();
    let placeholder_name = name.is_empty() || name == format!("ID {}", entry.user_id);
    let label = match username.as_deref() {
        Some(u) => format!("@{}", u),
        None => {
            if placeholder_name {
                format!("ID {}", entry.user_id)
            } else {
                name.to_string()
            }
        }
    };
    let link = format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        entry.user_id,
        html_escape(&label)
    );
    let show_name = match username.as_deref() {
        Some(u) => !placeholder_name && name != u,
        None => false,
    };
    if show_name {
        format!("{} · {}", link, html_escape(name))
    } else {
        link
    }
}

/// «@username · Имя» для подсказок и подтверждения.
fn target_display_html(uid: u64, name: &str, username: Option<&str>) -> String {
    let name = name.trim();
    let username = username
        .map(|u| u.trim().trim_start_matches('@'))
        .filter(|u| !u.is_empty());
    let placeholder = name.is_empty() || name == format!("ID {}", uid);
    match (username, placeholder) {
        (Some(u), true) => format!("<b>@{}</b>", html_escape(u)),
        (Some(u), false) => format!("<b>@{}</b> · {}", html_escape(u), html_escape(name)),
        (None, _) => format!(
            "<b>{}</b>",
            html_escape(if name.is_empty() { "участник" } else { name })
        ),
    }
}

/// Текст списка + inline-клавиатура. `page` — с нуля; при выходе за границы
/// подрезается до последней страницы.
async fn build_list_view(
    db: &Database,
    chat_id: i64,
    requested_page: usize,
) -> (String, InlineKeyboardMarkup) {
    let chat_title = chat_title_for(db, chat_id).await;
    let mut entries = collect_birthdays(db, chat_id).await;
    let now = israel_now();
    let today_month = now.month() as u8;
    let today_day = now.day() as u8;
    sort_birthdays_upcoming(&mut entries, today_month, today_day);

    let total = entries.len();
    let page_count = if total == 0 {
        1
    } else {
        (total + LIST_PAGE_SIZE - 1) / LIST_PAGE_SIZE
    };
    let page = if total == 0 {
        0
    } else {
        requested_page.min(page_count.saturating_sub(1))
    };
    let start = page.saturating_mul(LIST_PAGE_SIZE);
    let end = (start + LIST_PAGE_SIZE).min(total);

    let mut text = format!(
        "🎂 <b>ДНИ РОЖДЕНИЯ</b>\n\
         ━━━━━━━━━━━━━━━\n\
         💬 <b>Чат:</b> {}\n\
         📊 <b>Зарегистрировано:</b> {}\n",
        html_escape(&chat_title),
        total
    );

    if total == 0 {
        text.push_str(
            "\nПока никто не зарегистрирован.\n\
             Нажмите «➕ Добавить», чтобы внести день рождения участника.",
        );
    } else {
        text.push('\n');
        for (offset, entry) in entries[start..end].iter().enumerate() {
            let number = start + offset + 1;
            let today_mark = if entry.month == today_month && entry.day == today_day {
                " 🎉 <b>сегодня</b>"
            } else {
                ""
            };
            text.push_str(&format!(
                "{}. {} — <b>{}</b>{}\n",
                number,
                entry_text_html(entry),
                birthday_date_label(entry.day, entry.month),
                today_mark
            ));
        }
        if page_count > 1 {
            text.push_str(&format!(
                "\n<i>Страница {} из {} · всего {}</i>\n",
                page + 1,
                page_count,
                total
            ));
        }
        text.push_str("\n<i>Нажмите «🗑 Удалить», чтобы убрать запись.</i>");
    }

    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for entry in entries.get(start..end).unwrap_or(&[]) {
        let label = truncate_chars(&entry_link_label(entry), 30);
        rows.push(vec![InlineKeyboardButton::callback(
            format!("🗑 Удалить: {}", label),
            format!(
                "admin_birthday_remove_{}_{}",
                chat_id, entry.user_id
            ),
        )]);
    }
    rows.push(vec![
        InlineKeyboardButton::callback(
            "➕ Добавить",
            format!("admin_birthday_add_{}", chat_id),
        ),
        InlineKeyboardButton::callback(
            "🔄 Обновить",
            format!("admin_birthdays_{}_{}", chat_id, page),
        ),
    ]);
    if page_count > 1 {
        let mut nav: Vec<InlineKeyboardButton> = Vec::new();
        if page > 0 {
            nav.push(InlineKeyboardButton::callback(
                "⬅️ Назад",
                format!("admin_birthdays_{}_{}", chat_id, page - 1),
            ));
        }
        if page + 1 < page_count {
            nav.push(InlineKeyboardButton::callback(
                "➡️ Далее",
                format!("admin_birthdays_{}_{}", chat_id, page + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
    }

    (text, InlineKeyboardMarkup::new(rows))
}

fn dm_edit_target(q: &CallbackQuery, admin_id: u64) -> Option<(ChatId, MessageId)> {
    q.message.as_ref().and_then(|m| {
        if m.chat().is_private() && m.chat().id.0 == admin_id as i64 {
            Some((m.chat().id, m.id()))
        } else {
            None
        }
    })
}

/// Редактирует сообщение в ЛС админа (если это возможно), иначе отправляет
/// новый список в ЛС. В групповой чат список не уходит никогда.
async fn send_or_edit_list(
    bot: &Bot,
    db: &Database,
    admin_id: u64,
    target_chat_id: i64,
    page: usize,
    edit_target: Option<(ChatId, MessageId)>,
) -> Result<(), String> {
    let (text, kb) = build_list_view(db, target_chat_id, page).await;
    if let Some((chat_id, message_id)) = edit_target {
        match bot
            .edit_message_text(chat_id, message_id, text.clone())
            .parse_mode(ParseMode::Html)
            .reply_markup(kb.clone())
            .await
        {
            Ok(_) => return Ok(()),
            Err(e) => {
                let low = e.to_string().to_lowercase();
                let not_modified = low.contains("message is not modified")
                    || low.contains("message not modified")
                    || low.contains("messagenotmodified");
                if not_modified {
                    return Ok(());
                }
            }
        }
    }
    bot.send_message_auto(ChatId(admin_id as i64), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

async fn answer_toast(bot: &Bot, q: &CallbackQuery, text: &str) {
    let _ = bot
        .answer_callback_query(q.id.clone())
        .text(text.to_string())
        .await;
}

async fn answer_alert(bot: &Bot, q: &CallbackQuery, text: &str) {
    let _ = bot
        .answer_callback_query(q.id.clone())
        .text(text.to_string())
        .show_alert(true)
        .await;
}

async fn dm_failure_alert(bot: &Bot) -> String {
    match bot.get_me().await {
        Ok(me) => format!(
            "⚠️ Не удалось отправить сообщение в ЛС. Откройте личку с ботом @{} и нажмите кнопку ещё раз.",
            me.username()
        ),
        Err(_) => {
            "⚠️ Не удалось отправить сообщение в ЛС. Откройте личку с ботом и нажмите кнопку ещё раз."
                .to_string()
        }
    }
}

async fn admin_ok(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    target_chat_id: i64,
) -> bool {
    if crate::handlers::group::is_group_admin_or_owner(bot, db, cfg, q.from.id.0, target_chat_id)
        .await
    {
        true
    } else {
        answer_alert(bot, q, "⛔ Только для администрации чата!").await;
        false
    }
}

// ============================================================
// Callback-обработчик
// ============================================================

/// Обрабатывает только callback-данные дней рождения:
/// `admin_birthdays_*`, `admin_birthday_add_*`, `admin_birthday_remove_*`
/// (включая кнопку отмены `admin_birthday_add_cancel_*`).
/// Возвращает `false` для всех остальных данных.
pub async fn handle_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    cfg: &Config,
    data: &str,
) -> bool {
    let admin_id = q.from.id.0;

    // ❌ Отмена шага добавления (кнопка под подсказкой).
    // Префикс начинается с `admin_birthday_add_`, чтобы попадать в те же
    // маршруты диспетчера, что и остальные callback'и дней рождения.
    if let Some(rest) = data.strip_prefix("admin_birthday_add_cancel_") {
        let Some(target_chat_id) = parse_chat_callback(rest) else {
            answer_alert(bot, q, "⚠️ Некорректные данные кнопки.").await;
            return true;
        };
        if !admin_ok(bot, q, db, cfg, target_chat_id).await {
            return true;
        }
        let cleared = clear_birthday_pending(db, admin_id).await;
        let text = "🎂 <b>Регистрация дня рождения отменена.</b>\n\n\
                    Нажмите кнопку ниже, чтобы открыть список.";
        let kb = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
            "📋 Список дней рождения",
            format!("admin_birthdays_{}", target_chat_id),
        )]]);
        let mut edited = false;
        if let Some((chat_id, message_id)) = dm_edit_target(q, admin_id) {
            edited = bot
                .edit_message_text(chat_id, message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb.clone())
                .await
                .is_ok();
        }
        if !edited {
            let _ = bot
                .send_message_auto(ChatId(admin_id as i64), text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
        }
        answer_toast(
            bot,
            q,
            if cleared {
                "❌ Регистрация отменена"
            } else {
                "❌ Отменено"
            },
        )
        .await;
        return true;
    }

    // 📋 Список дней рождения (кнопка в админ-панели / обновление списка).
    if let Some(rest) = data.strip_prefix("admin_birthdays_") {
        let Some((target_chat_id, page)) = parse_list_callback(rest) else {
            answer_alert(bot, q, "⚠️ Некорректные данные кнопки.").await;
            return true;
        };
        if !admin_ok(bot, q, db, cfg, target_chat_id).await {
            return true;
        }
        let edit_target = dm_edit_target(q, admin_id);
        let edited = edit_target.is_some();
        match send_or_edit_list(bot, db, admin_id, target_chat_id, page, edit_target).await {
            Ok(()) => {
                answer_toast(
                    bot,
                    q,
                    if edited {
                        "✅ Список обновлён"
                    } else {
                        "📬 Список отправлен в ЛС"
                    },
                )
                .await;
            }
            Err(_) => {
                let alert = dm_failure_alert(bot).await;
                answer_alert(bot, q, &alert).await;
            }
        }
        return true;
    }

    // ➕ Добавить день рождения — шаг 1: username участника.
    if let Some(rest) = data.strip_prefix("admin_birthday_add_") {
        let Some(target_chat_id) = parse_add_callback(rest) else {
            answer_alert(bot, q, "⚠️ Некорректные данные кнопки.").await;
            return true;
        };
        if !admin_ok(bot, q, db, cfg, target_chat_id).await {
            return true;
        }
        let chat_title = chat_title_for(db, target_chat_id).await;
        db.set_pending_action(
            admin_id,
            PendingAction::WaitingForBirthdayUsername { target_chat_id },
        )
        .await;
        let prompt = format!(
            "🎂 <b>ДНИ РОЖДЕНИЯ · ДОБАВЛЕНИЕ</b>\n\
             ━━━━━━━━━━━━━━━\n\
             💬 <b>Чат:</b> {}\n\
             👤 <b>Шаг 1 из 2.</b> Отправьте <b>@username</b> участника, чей день рождения добавляем.\n\
             <i>Можно также отправить числовой Telegram ID. Если участник ещё не писал в чате, попросите его написать любое сообщение — бот запомнит username.</i>\n\n\
             <i>Для отмены напишите «отмена» или нажмите кнопку ниже.</i>",
            html_escape(&chat_title)
        );
        match bot
            .send_message_auto(ChatId(admin_id as i64), prompt)
            .parse_mode(ParseMode::Html)
            .reply_markup(cancel_keyboard(target_chat_id))
            .await
        {
            Ok(_) => {
                answer_toast(bot, q, "✍️ Отправьте @username в ЛС боту").await;
            }
            Err(_) => {
                clear_birthday_pending(db, admin_id).await;
                let alert = dm_failure_alert(bot).await;
                answer_alert(bot, q, &alert).await;
            }
        }
        return true;
    }

    // 🗑 Удалить запись из списка.
    if let Some(rest) = data.strip_prefix("admin_birthday_remove_") {
        let Some((target_chat_id, target_uid)) = parse_remove_callback(rest) else {
            answer_alert(bot, q, "⚠️ Некорректные данные кнопки.").await;
            return true;
        };
        if !admin_ok(bot, q, db, cfg, target_chat_id).await {
            return true;
        }
        let removed = remove_birthday_entry(db, target_chat_id, target_uid).await;
        let edit_target = dm_edit_target(q, admin_id);
        match send_or_edit_list(bot, db, admin_id, target_chat_id, 0, edit_target).await {
            Ok(()) => {
                answer_toast(
                    bot,
                    q,
                    if removed {
                        "🗑 День рождения удалён"
                    } else {
                        "⚠️ Запись уже была удалена"
                    },
                )
                .await;
            }
            Err(_) => {
                let alert = dm_failure_alert(bot).await;
                answer_alert(bot, q, &alert).await;
            }
        }
        return true;
    }

    false
}

// ============================================================
// Pending-шаги (вызываются из handlers/private.rs)
// ============================================================

/// Шаг 1: администратор прислал username (или Telegram ID) участника.
pub async fn handle_pending_username(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    text: &str,
    target_chat_id: i64,
) -> ResponseResult<()> {
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let admin_id = from.id.0;
    let chat_title = chat_title_for(db, target_chat_id).await;

    // Вся регистрация идёт в ЛС. Если сообщение пришло не оттуда — просим
    // продолжить в личке (и оставляем ожидание активным).
    if !msg.chat.is_private() {
        db.set_pending_action(
            admin_id,
            PendingAction::WaitingForBirthdayUsername { target_chat_id },
        )
        .await;
        let _ = bot
            .send_message_auto(
                ChatId(admin_id as i64),
                format!(
                    "🎂 <b>Добавление дня рождения</b>\n\n\
                     💬 <b>Чат:</b> {}\n\
                     Продолжите в личном чате с ботом: отправьте <b>@username</b> участника.\n\
                     <i>Для отмены напишите «отмена».</i>",
                    html_escape(&chat_title)
                ),
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }

    let text = text.trim();
    if is_cancel_text(text) {
        clear_birthday_pending(db, admin_id).await;
        let _ = bot
            .send_message_auto(
                ChatId(admin_id as i64),
                format!(
                    "❌ <b>Добавление дня рождения отменено.</b>\n\n💬 <b>Чат:</b> {}",
                    html_escape(&chat_title)
                ),
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }

    if text.is_empty() {
        db.set_pending_action(
            admin_id,
            PendingAction::WaitingForBirthdayUsername { target_chat_id },
        )
        .await;
        let _ = bot
            .send_message_auto(
                ChatId(admin_id as i64),
                "⚠️ <b>Отправьте @username участника.</b>\n\
                 <i>Для отмены напишите «отмена».</i>",
            )
            .parse_mode(ParseMode::Html)
            .reply_markup(cancel_keyboard(target_chat_id))
            .await;
        return Ok(());
    }

    match resolve_target(bot, db, text).await {
        Some(target) => {
            db.set_pending_action(
                admin_id,
                PendingAction::WaitingForBirthdayDate {
                    target_chat_id,
                    target_uid: target.uid,
                    target_name: target.name.clone(),
                    target_username: target.username.clone(),
                },
            )
            .await;
            let prompt = format!(
                "🎂 <b>ДНИ РОЖДЕНИЯ · ШАГ 2 ИЗ 2</b>\n\
                 ━━━━━━━━━━━━━━━\n\
                 💬 <b>Чат:</b> {}\n\
                 👤 <b>Участник:</b> {} · <code>{}</code>\n\n\
                 📅 Отправьте дату рождения в формате <code>ДД.ММ</code> (например, <code>15.05</code>) или <code>ДД.ММ.ГГГГ</code> (например, <code>15.05.1990</code>).\n\
                 <i>Для отмены напишите «отмена» или нажмите кнопку ниже.</i>",
                html_escape(&chat_title),
                target_display_html(target.uid, &target.name, target.username.as_deref()),
                target.uid
            );
            let sent = bot
                .send_message_auto(ChatId(admin_id as i64), prompt)
                .parse_mode(ParseMode::Html)
                .reply_markup(cancel_keyboard(target_chat_id))
                .await;
            if sent.is_err() {
                // До админа не достучались в ЛС — не оставляем его в pending.
                clear_birthday_pending(db, admin_id).await;
            }
        }
        None => {
            db.set_pending_action(
                admin_id,
                PendingAction::WaitingForBirthdayUsername { target_chat_id },
            )
            .await;
            let note = format!(
                "❌ <b>Не удалось найти пользователя «{}».</b>\n\n\
                 Попросите участника написать любое сообщение в чат — после этого бот запомнит его username. Затем отправьте <b>@username</b> ещё раз (можно также числовой Telegram ID).\n\
                 <i>Для отмены напишите «отмена».</i>",
                html_escape(&truncate_chars(text, 60))
            );
            let sent = bot
                .send_message_auto(ChatId(admin_id as i64), note)
                .parse_mode(ParseMode::Html)
                .reply_markup(cancel_keyboard(target_chat_id))
                .await;
            if sent.is_err() {
                clear_birthday_pending(db, admin_id).await;
            }
        }
    }
    Ok(())
}

/// Шаг 2: администратор прислал дату рождения участника.
pub async fn handle_pending_date(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    text: &str,
    target_chat_id: i64,
    target_uid: u64,
    target_name: &str,
    target_username: Option<&str>,
) -> ResponseResult<()> {
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let admin_id = from.id.0;

    // Вся регистрация идёт в ЛС. Если сообщение пришло не оттуда — просим
    // продолжить в личке (и оставляем ожидание активным).
    if !msg.chat.is_private() {
        db.set_pending_action(
            admin_id,
            PendingAction::WaitingForBirthdayDate {
                target_chat_id,
                target_uid,
                target_name: target_name.to_string(),
                target_username: target_username.map(|s| s.to_string()),
            },
        )
        .await;
        let _ = bot
            .send_message_auto(
                ChatId(admin_id as i64),
                "🎂 <b>Добавление дня рождения</b>\n\n\
                 Продолжите в личном чате с ботом: отправьте дату рождения в формате <code>ДД.ММ</code> или <code>ДД.ММ.ГГГГ</code>.\n\
                 <i>Для отмены напишите «отмена».</i>",
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }

    let text = text.trim();
    if is_cancel_text(text) {
        clear_birthday_pending(db, admin_id).await;
        let _ = bot
            .send_message_auto(
                ChatId(admin_id as i64),
                "❌ <b>Добавление дня рождения отменено.</b>",
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }

    let current_year = israel_now().year();
    let Some((day, month, year)) = parse_birth_date(text, current_year) else {
        db.set_pending_action(
            admin_id,
            PendingAction::WaitingForBirthdayDate {
                target_chat_id,
                target_uid,
                target_name: target_name.to_string(),
                target_username: target_username.map(|s| s.to_string()),
            },
        )
        .await;
        let note = format!(
            "❌ <b>Некорректная дата «{}».</b>\n\n\
             Укажите реальную дату в формате <code>ДД.ММ</code> (например, <code>15.05</code>) или <code>ДД.ММ.ГГГГ</code> (например, <code>15.05.1990</code>).\n\
             <i>Проверьте день, месяц и год — год рождения не может быть в будущем.</i>\n\
             <i>Для отмены напишите «отмена».</i>",
            html_escape(&truncate_chars(text, 40))
        );
        let sent = bot
            .send_message_auto(ChatId(admin_id as i64), note)
            .parse_mode(ParseMode::Html)
            .reply_markup(cancel_keyboard(target_chat_id))
            .await;
        if sent.is_err() {
            clear_birthday_pending(db, admin_id).await;
        }
        return Ok(());
    };

    let safe_name = if target_name.trim().is_empty() {
        format!("ID {}", target_uid)
    } else {
        target_name.trim().to_string()
    };
    let clean_uname = clean_username(target_username.unwrap_or(""));
    let entry = BirthdayEntry {
        chat_id: target_chat_id,
        user_id: target_uid,
        username: clean_uname.clone(),
        display_name: safe_name.clone(),
        day,
        month,
        year,
        added_by: admin_id,
        added_at: Utc::now().timestamp(),
    };
    let existed = save_birthday_entry(db, entry).await;

    let chat_title = chat_title_for(db, target_chat_id).await;
    let confirmation = format!(
        "✅ <b>День рождения {}!</b>\n\
         ━━━━━━━━━━━━━━━\n\
         💬 <b>Чат:</b> {}\n\
         👤 <b>Участник:</b> {} · <code>{}</code>\n\
         📅 <b>Дата:</b> {}\n\n\
         <i>В день рождения бот поздравит участника в чате и начислит +{} 🪙 (один раз в год).</i>",
        if existed { "обновлён" } else { "сохранён" },
        html_escape(&chat_title),
        target_display_html(target_uid, &safe_name, clean_uname.as_deref()),
        target_uid,
        birthday_full_date_label(day, month, year),
        BIRTHDAY_REWARD_COINS
    );
    let kb = InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(
                "➕ Добавить ещё",
                format!("admin_birthday_add_{}", target_chat_id),
            ),
            InlineKeyboardButton::callback(
                "📋 Список",
                format!("admin_birthdays_{}", target_chat_id),
            ),
        ],
        vec![InlineKeyboardButton::callback(
            "🗑 Удалить эту запись",
            format!("admin_birthday_remove_{}_{}", target_chat_id, target_uid),
        )],
    ]);
    let _ = bot
        .send_message_auto(ChatId(admin_id as i64), confirmation)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await;

    Ok(())
}

// ============================================================
// Ежедневный планировщик
// ============================================================

/// Текст поздравления с HTML-ссылкой `tg://user?id=…`.
fn render_greeting(entry: &BirthdayEntry) -> String {
    let link_label = entry_link_label(entry);
    let mention = format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        entry.user_id,
        html_escape(&link_label)
    );
    let username = clean_username(entry.username.as_deref().unwrap_or(""));
    let name = entry.display_name.trim();
    let show_name = match username.as_deref() {
        Some(u) => !name.is_empty() && name != format!("ID {}", entry.user_id) && name != u,
        None => false,
    };
    let extra = if show_name {
        format!(" ({})", html_escape(name))
    } else {
        String::new()
    };
    format!(
        "🎉🎂 <b>С ДНЁМ РОЖДЕНИЯ!</b> 🎂🎉\n\
         ━━━━━━━━━━━━━━━\n\
         Сегодня день рождения отмечает {}{}!\n\n\
         От всей души поздравляем! Желаем крепкого здоровья, счастья, удачи и исполнения всех желаний. ✨\n\n\
         🎁 <b>Подарок от Apex:</b> +{} 🪙 на баланс!\n\
         <i>Пусть этот год принесёт только хорошее!</i>",
        mention, extra, BIRTHDAY_REWARD_COINS
    )
}

/// Атомарно (под одной write-блокировкой) ставит отметку о поздравлении и
/// начисляет +100 монет; затем сохраняет состояние. `false` — уже отмечено.
async fn mark_greeted_and_reward(db: &Database, key: &str, user_id: u64) -> bool {
    let marked = {
        let mut guard = db.data.write().await;
        if guard.birthday_greeted.contains(key) {
            false
        } else {
            guard.birthday_greeted.insert(key.to_string());
            let current = guard.balances.get(&user_id).copied().unwrap_or(100);
            guard
                .balances
                .insert(user_id, current.saturating_add(BIRTHDAY_REWARD_COINS).max(0));
            true
        }
    };
    if marked {
        db.save().await;
    }
    marked
}

/// Один проход планировщика: поздравить всех, у кого сегодня день рождения
/// (по израильской дате UTC+2), если уже наступило 09:00 и отметки ещё нет.
async fn process_due_birthdays(bot: &Bot, db: &Database) {
    let now = israel_now();
    if !is_birthday_greeting_time(now.hour()) {
        return;
    }
    let year = now.year();
    let month = now.month() as u8;
    let day = now.day() as u8;

    let due: Vec<BirthdayEntry> = {
        let guard = db.data.read().await;
        let mut due: Vec<BirthdayEntry> = guard
            .birthdays
            .values()
            .filter(|e| birthday_matches(e, month, day))
            .cloned()
            .collect();
        due.sort_by_key(|e| (e.chat_id, e.user_id));
        due
    };
    if due.is_empty() {
        return;
    }

    for entry in due {
        let key = greeting_key(entry.chat_id, entry.user_id, year);
        let already_greeted = {
            let guard = db.data.read().await;
            guard.birthday_greeted.contains(&key)
        };
        if already_greeted {
            continue;
        }

        let text = render_greeting(&entry);
        match bot
            .send_message_auto(ChatId(entry.chat_id), text)
            .parse_mode(ParseMode::Html)
            .await
        {
            Ok(_) => {
                let granted = mark_greeted_and_reward(db, &key, entry.user_id).await;
                if granted {
                    log::info!(
                        "Birthday: greeted chat={} user={} year={} (+{} coins)",
                        entry.chat_id,
                        entry.user_id,
                        year,
                        BIRTHDAY_REWARD_COINS
                    );
                }
            }
            Err(e) => {
                // Не отмечаем как поздравленного: попробуем на следующем тике.
                log::warn!(
                    "Birthday: failed to greet chat={} user={} year={}: {}",
                    entry.chat_id,
                    entry.user_id,
                    year,
                    e
                );
            }
        }
    }
}

/// Фоновый планировщик дней рождения. Запускается один раз из main:
/// `tokio::spawn(crate::birthdays::run_scheduler(bot, db));`
pub async fn run_scheduler(bot: Bot, db: Database) {
    log::info!(
        "Birthday scheduler started (Israel time UTC+2, greetings from {:02}:00)",
        GREETING_START_HOUR
    );
    let mut interval = tokio::time::interval(Duration::from_secs(SCHEDULER_TICK_SECS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        process_due_birthdays(&bot, &db).await;
    }
}

// ============================================================
// Тесты (без сети)
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_day_month_without_year() {
        assert_eq!(parse_birth_date("15.05", 2026), Some((15, 5, None)));
        assert_eq!(parse_birth_date(" 1.2 ", 2026), Some((1, 2, None)));
        assert_eq!(parse_birth_date("29.02", 2026), Some((29, 2, None)));
        assert_eq!(parse_birth_date("31.12", 2026), Some((31, 12, None)));
        assert_eq!(parse_birth_date("01.01", 2026), Some((1, 1, None)));
    }

    #[test]
    fn parses_full_and_short_years() {
        assert_eq!(
            parse_birth_date("15.05.1990", 2026),
            Some((15, 5, Some(1990)))
        );
        assert_eq!(
            parse_birth_date("15.05.24", 2026),
            Some((15, 5, Some(2024)))
        );
        assert_eq!(
            parse_birth_date("15.05.99", 2026),
            Some((15, 5, Some(1999)))
        );
        assert_eq!(
            parse_birth_date("29.02.2024", 2026),
            Some((29, 2, Some(2024)))
        );
        assert_eq!(
            parse_birth_date("15-05-2020", 2026),
            Some((15, 5, Some(2020)))
        );
        assert_eq!(
            parse_birth_date("15/05/2020", 2026),
            Some((15, 5, Some(2020)))
        );
    }

    #[test]
    fn rejects_invalid_or_impossible_dates() {
        let bad = [
            "",
            "   ",
            "15",
            "15.05.",
            "15.05.202",
            "15.05.20245",
            "32.01",
            "00.05",
            "15.00",
            "15.13",
            "31.04",
            "30.02.2024",
            "29.02.2023",
            "29.02.1900",
            "29.02.2100",
            "15.05.1899",
            "15.05.2027",
            "abc",
            "15.05.20a4",
            "-",
            "15.05.2020.1",
            "15..05",
            "015.05",
        ];
        for input in bad {
            assert_eq!(
                parse_birth_date(input, 2026),
                None,
                "expected invalid date: {input:?}"
            );
        }
    }

    #[test]
    fn feb29_without_year_allowed_but_leap_year_checked_with_year() {
        assert_eq!(parse_birth_date("29.02", 2023), Some((29, 2, None)));
        assert_eq!(
            parse_birth_date("29.02.2024", 2024),
            Some((29, 2, Some(2024)))
        );
        assert_eq!(parse_birth_date("29.02.2023", 2024), None);
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2023));
        assert!(is_leap_year(2024));
    }

    #[test]
    fn current_year_is_allowed_but_future_year_is_not() {
        assert_eq!(
            parse_birth_date("27.12.2026", 2026),
            Some((27, 12, Some(2026)))
        );
        assert_eq!(parse_birth_date("28.12.2026", 2026), Some((28, 12, Some(2026))));
        assert_eq!(parse_birth_date("01.01.2027", 2026), None);
    }

    #[test]
    fn greeting_key_format_and_uniqueness() {
        assert_eq!(
            greeting_key(-1001234567890, 42, 2026),
            "-1001234567890:42:2026"
        );
        assert_eq!(greeting_key(777, 1, 2025), "777:1:2025");
        assert_ne!(greeting_key(-100, 42, 2026), greeting_key(-100, 42, 2027));
        assert_ne!(greeting_key(-100, 42, 2026), greeting_key(-101, 42, 2026));
        assert_ne!(greeting_key(-100, 42, 2026), greeting_key(-100, 43, 2026));
    }

    #[test]
    fn birthday_map_key_format() {
        assert_eq!(birthday_key(-1001234567890, 42), "-1001234567890:42");
        assert_ne!(birthday_key(-100, 42), birthday_key(-100, 43));
    }

    #[test]
    fn greeting_time_gate_is_0900_israel_time() {
        for hour in 0..GREETING_START_HOUR {
            assert!(
                !is_birthday_greeting_time(hour),
                "must not greet at {hour:02}:00"
            );
        }
        for hour in GREETING_START_HOUR..24 {
            assert!(
                is_birthday_greeting_time(hour),
                "must greet at {hour:02}:00"
            );
        }
        assert!(!is_birthday_greeting_time(8));
        assert!(is_birthday_greeting_time(9));
        assert!(is_birthday_greeting_time(23));
    }

    #[test]
    fn birthday_matching_uses_day_and_month_only() {
        let entry = BirthdayEntry {
            chat_id: -100,
            user_id: 1,
            username: Some("user".to_string()),
            display_name: "User".to_string(),
            day: 15,
            month: 5,
            year: Some(1990),
            added_by: 10,
            added_at: 0,
        };
        assert!(birthday_matches(&entry, 5, 15));
        assert!(!birthday_matches(&entry, 5, 16));
        assert!(!birthday_matches(&entry, 6, 15));
    }

    #[test]
    fn upcoming_order_puts_today_first_then_future_then_next_year() {
        let mk = |name: &str, day: u8, month: u8| BirthdayEntry {
            chat_id: -100,
            user_id: 1,
            username: None,
            display_name: name.to_string(),
            day,
            month,
            year: None,
            added_by: 10,
            added_at: 0,
        };
        let mut entries = vec![
            mk("jan", 1, 1),
            mk("may20", 20, 5),
            mk("today", 15, 5),
            mk("may10", 10, 5),
            mk("june", 1, 6),
        ];
        sort_birthdays_upcoming(&mut entries, 5, 15);
        let dates: Vec<(u8, u8)> = entries.iter().map(|e| (e.month, e.day)).collect();
        assert_eq!(
            dates,
            vec![(5, 15), (5, 20), (6, 1), (1, 1), (5, 10)],
            "today, later dates, then next year's dates"
        );
    }

    #[test]
    fn username_normalization_accepts_common_forms() {
        assert_eq!(
            normalize_username_input("@Some_User"),
            Some("some_user".to_string())
        );
        assert_eq!(
            normalize_username_input("Some_User"),
            Some("some_user".to_string())
        );
        assert_eq!(
            normalize_username_input("https://t.me/Some_User"),
            Some("some_user".to_string())
        );
        assert_eq!(
            normalize_username_input("  t.me/some_user/ "),
            Some("some_user".to_string())
        );
        assert_eq!(
            normalize_username_input("user123"),
            Some("user123".to_string())
        );
        assert_eq!(normalize_username_input("bad name"), None);
        assert_eq!(normalize_username_input("user-name"), None);
        assert_eq!(normalize_username_input(""), None);
        assert_eq!(normalize_username_input("@"), None);
        assert_eq!(normalize_username_input(&"a".repeat(33)), None);
        assert_eq!(
            normalize_username_input(&"a".repeat(32)),
            Some("a".repeat(32))
        );
    }

    #[test]
    fn cancel_words_are_recognized() {
        for word in [
            "отмена",
            "Отмена",
            " ОТМЕНА ",
            "отменить",
            "/cancel",
            " /cancel ",
            "/cancel@apex_moderator_bot",
            "cancel",
        ] {
            assert!(is_cancel_text(word), "must cancel: {word:?}");
        }
        for word in ["", "нет", "отмена завтра", "cancel please", "15.05"] {
            assert!(!is_cancel_text(word), "must not cancel: {word:?}");
        }
    }

    #[test]
    fn callback_payload_parsing() {
        assert_eq!(
            parse_list_callback("-1001234567890"),
            Some((-1001234567890, 0))
        );
        assert_eq!(
            parse_list_callback("-1001234567890_2"),
            Some((-1001234567890, 2))
        );
        assert_eq!(parse_list_callback("42_1"), Some((42, 1)));
        assert_eq!(parse_list_callback(""), None);
        assert_eq!(parse_list_callback("abc"), None);
        assert_eq!(parse_list_callback("0"), None);
        assert_eq!(parse_list_callback("-100_bad"), None);

        assert_eq!(parse_add_callback("-1001234567890"), Some(-1001234567890));
        assert_eq!(parse_add_callback("0"), None);
        assert_eq!(parse_add_callback("1_2"), None);

        assert_eq!(
            parse_remove_callback("-1001234567890_42"),
            Some((-1001234567890, 42))
        );
        assert_eq!(parse_remove_callback("42_7"), Some((42, 7)));
        assert_eq!(parse_remove_callback("-100_0"), None);
        assert_eq!(parse_remove_callback("-100_abc"), None);
        assert_eq!(parse_remove_callback("bad"), None);
    }

    #[test]
    fn short_truncation_is_safe_for_unicode() {
        assert_eq!(truncate_chars("привет", 3), "пр…");
        assert_eq!(truncate_chars("ok", 10), "ok");
        assert_eq!(truncate_chars("anything", 0), "");
    }

    fn temp_db_path(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Пишем рядом с тестовым бинарником (каталог сборки заведомо доступен
        // на запись), а не в %TEMP%: в некоторых песочницах запись туда закрыта,
        // а `Database::save` ошибки записи не пробрасывает.
        let base = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "apex_birthday_{}_{}_{}.json",
            tag,
            std::process::id(),
            nanos
        ))
    }

    fn cleanup_temp_db(path: &std::path::Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(format!("{}.bak", path.to_string_lossy()));
        let _ = std::fs::remove_file(format!("{}.tmp", path.to_string_lossy()));
    }

    #[tokio::test]
    async fn greeted_key_rewards_coins_once_and_persists() {
        let path = temp_db_path("reward");
        let path_str = path.to_string_lossy().to_string();
        let db = Database::load_or_create(&path_str, 1, None);

        let key_2026 = greeting_key(-100, 42, 2026);
        assert_eq!(db.get_user_coins(42).await, 100, "starter balance");

        // Первое поздравление: +100 и отметка.
        assert!(mark_greeted_and_reward(&db, &key_2026, 42).await);
        assert_eq!(db.get_user_coins(42).await, 200);
        assert!(db.data.read().await.birthday_greeted.contains(&key_2026));

        // Повторный вызов с тем же ключом: без повторной награды.
        assert!(!mark_greeted_and_reward(&db, &key_2026, 42).await);
        assert_eq!(db.get_user_coins(42).await, 200);

        // Новый год — новый ключ, снова +100.
        let key_2027 = greeting_key(-100, 42, 2027);
        assert!(mark_greeted_and_reward(&db, &key_2027, 42).await);
        assert_eq!(db.get_user_coins(42).await, 300);

        // Другой чат в том же году — отдельный ключ (key включает chat_id).
        let other_chat_key = greeting_key(-101, 42, 2026);
        assert!(mark_greeted_and_reward(&db, &other_chat_key, 42).await);
        assert_eq!(db.get_user_coins(42).await, 400);

        // Отметки и баланс переживают перезагрузку с диска.
        assert!(
            path.exists(),
            "state file must be written to {}",
            path.to_string_lossy()
        );
        drop(db);
        let reloaded = Database::load_or_create(&path_str, 1, None);
        {
            let guard = reloaded.data.read().await;
            assert!(guard.birthday_greeted.contains(&key_2026));
            assert!(guard.birthday_greeted.contains(&key_2027));
            assert!(guard.birthday_greeted.contains(&other_chat_key));
        }
        assert_eq!(reloaded.get_user_coins(42).await, 400);
        drop(reloaded);
        cleanup_temp_db(&path);
    }

    #[tokio::test]
    async fn birthday_entry_upsert_list_and_remove() {
        let path = temp_db_path("crud");
        let path_str = path.to_string_lossy().to_string();
        let db = Database::load_or_create(&path_str, 1, None);

        let make = |day: u8, month: u8| BirthdayEntry {
            chat_id: -100,
            user_id: 42,
            username: Some("user".to_string()),
            display_name: "User".to_string(),
            day,
            month,
            year: None,
            added_by: 7,
            added_at: 0,
        };

        // Новая запись.
        assert!(!save_birthday_entry(&db, make(15, 5)).await);
        assert_eq!(collect_birthdays(&db, -100).await.len(), 1);
        // Другой чат не видит запись.
        assert!(collect_birthdays(&db, -200).await.is_empty());

        // Повторное сохранение того же участника обновляет дату, а не дублирует.
        assert!(save_birthday_entry(&db, make(20, 6)).await);
        let entries = collect_birthdays(&db, -100).await;
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].day, entries[0].month), (20, 6));

        // Удаление.
        assert!(remove_birthday_entry(&db, -100, 42).await);
        assert!(!remove_birthday_entry(&db, -100, 42).await);
        assert!(collect_birthdays(&db, -100).await.is_empty());

        // Удаление переживает перезагрузку с диска.
        assert!(
            path.exists(),
            "state file must be written to {}",
            path.to_string_lossy()
        );
        drop(db);
        let reloaded = Database::load_or_create(&path_str, 1, None);
        assert!(reloaded.data.read().await.birthdays.is_empty());
        drop(reloaded);
        cleanup_temp_db(&path);
    }
}
