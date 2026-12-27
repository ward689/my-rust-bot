use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use teloxide::prelude::*;
use teloxide::types::{ChatId, InlineKeyboardButton, InlineKeyboardMarkup, MessageId, ParseMode};

static LOG_HTML_CACHE: OnceLock<Mutex<HashMap<(i64, i32), String>>> = OnceLock::new();

fn log_cache() -> &'static Mutex<HashMap<(i64, i32), String>> {
    LOG_HTML_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_log_html(chat_id: i64, msg_id: i32, html: String) {
    if let Ok(mut map) = log_cache().lock() {
        if map.len() > 400 {
            map.clear();
        }
        map.insert((chat_id, msg_id), html);
    }
}

pub fn get_cached_log_html(chat_id: i64, msg_id: i32) -> Option<String> {
    log_cache()
        .lock()
        .ok()
        .and_then(|map| map.get(&(chat_id, msg_id)).cloned())
}

fn now_local_str() -> String {
    chrono::Local::now().format("%d.%m.%Y %H:%M:%S").to_string()
}

pub fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn format_quote(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "<blockquote><i>[без текстового содержимого]</i></blockquote>".to_string();
    }
    let count = trimmed.chars().count();
    let preview = if count > max_chars {
        let truncated: String = trimmed.chars().take(max_chars).collect();
        format!("{}…", truncated.trim_end())
    } else {
        trimmed.to_string()
    };
    let escaped = html_escape(&preview);
    if count > 140 {
        format!("<blockquote expandable>{}</blockquote>", escaped)
    } else {
        format!("<blockquote>{}</blockquote>", escaped)
    }
}

async fn send_log_card(
    bot: &Bot,
    log_channel: i64,
    html: String,
    kb: Option<InlineKeyboardMarkup>,
) -> bool {
    let mut req = bot.send_message(ChatId(log_channel), &html).parse_mode(ParseMode::Html);
    if let Some(markup) = kb.clone() {
        req = req.reply_markup(markup);
    }
    match req.await {
        Ok(sent) => {
            if kb.is_some() {
                cache_log_html(sent.chat.id.0, sent.id.0, html);
            }
            true
        }
        Err(e) => {
            log::warn!("Failed to send log message to {}: {}", log_channel, e);
            false
        }
    }
}

/// Updates an interactive log message after a moderator clicks an action button.
pub async fn mark_log_resolved(
    bot: &Bot,
    log_chat_id: ChatId,
    log_msg_id: MessageId,
    verdict_line: &str,
    admin_label: &str,
    status_pill: &str,
) {
    let done_kb = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        format!("▪ {} · {}", status_pill, admin_label),
        "noop",
    )]]);

    if let Some(orig_html) = get_cached_log_html(log_chat_id.0, log_msg_id.0) {
        let updated = format!(
            "{}\n\n───────────────\n{}\n<b>Модератор:</b> {}  |  <code>{}</code>",
            orig_html,
            verdict_line,
            html_escape(admin_label),
            now_local_str()
        );
        if bot
            .edit_message_text(log_chat_id, log_msg_id, updated)
            .parse_mode(ParseMode::Html)
            .reply_markup(done_kb.clone())
            .await
            .is_ok()
        {
            return;
        }
    }

    let _ = bot
        .edit_message_reply_markup(log_chat_id, log_msg_id)
        .reply_markup(done_kb)
        .await;
}

pub struct AiLogEntry<'a> {
    pub chat_id: i64,
    pub chat_title: &'a str,
    pub source_kind: &'a str,
    pub severity: &'a str,
    pub user_id: u64,
    pub user_html: &'a str,
    pub message_text: &'a str,
    pub reason: &'a str,
    pub confidence: f32,
    pub action_taken: &'a str,
    pub mute_applied: bool,
}

fn classify_header(severity: &str, source_kind: &str, reason: &str) -> (&'static str, &'static str) {
    if source_kind.contains("VISION") {
        return ("▪", "APEX VISION // МЕДИА-ПЕРЕХВАТ");
    }
    if source_kind.contains("ВОЙС") {
        return ("▪", "APEX AUDIO // ВОЙС-ПЕРЕХВАТ");
    }
    match severity {
        "drugs" => ("▪", "APEX // УГРОЗА: НАРКОТИКИ"),
        "nazism" => ("▪", "APEX // УГРОЗА: ЭКСТРЕМИЗМ"),
        "nazism_or_drugs" => ("▪", "APEX // КРИТИЧЕСКОЕ НАРУШЕНИЕ"),
        "delete_only" => {
            let r = reason.to_lowercase();
            if r.contains("реклам") || r.contains("спам") || r.contains("ссылк") || r.contains("канал") {
                ("▪", "APEX // АНТИ-СПАМ И РЕКЛАМА")
            } else if r.contains("сексизм") || r.contains("сексист") {
                ("▪", "APEX // СЕКСИЗМ")
            } else if r.contains("деанон") || r.contains("данн") || r.contains("адрес") || r.contains("карт") {
                ("▪", "APEX // ЗАЩИТА ПЕРСОНАЛЬНЫХ ДАННЫХ")
            } else {
                ("▪", "APEX // КОНТЕНТ 18+ / ПРАВИЛА")
            }
        }
        _ => ("▪", "APEX // ЖУРНАЛ БЕЗОПАСНОСТИ"),
    }
}

pub async fn log_ai_detection(bot: &Bot, log_channel: i64, entry: AiLogEntry<'_>) {
    let (badge, header_title) = classify_header(entry.severity, entry.source_kind, entry.reason);
    let ts = now_local_str();
    let pct = (entry.confidence * 100.0).clamp(0.0, 100.0);
    let id_badge = if entry.user_id > 0 {
        format!(" [<code>{}</code>]", entry.user_id)
    } else {
        String::new()
    };

    let quote = format_quote(entry.message_text, 280);

    let text = format!(
        "<b>{badge} {header_title}</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{chat_title}</code>\n\
        <b>Модуль:</b> <code>{source_kind}</code>  |  <b>AI:</b> <code>{pct:.0}%</code>\n\
        <b>Объект:</b> {user_html}{id_badge}\n\
        <b>Мера:</b> <code>{action_taken}</code>\n\
        <b>Время:</b> <code>{ts}</code>\n\
        <b>Вердикт:</b> <i>{reason}</i>\n\n\
        <b>Контент:</b>\n{quote}",
        badge = badge,
        header_title = header_title,
        chat_title = html_escape(entry.chat_title),
        source_kind = html_escape(entry.source_kind),
        user_html = entry.user_html,
        id_badge = id_badge,
        ts = ts,
        pct = pct,
        action_taken = html_escape(entry.action_taken),
        reason = html_escape(entry.reason),
        quote = quote,
    );

    let kb = if entry.user_id > 0 {
        let first_btn = if entry.mute_applied {
            InlineKeyboardButton::callback(
                "❌ Не нарушение · снять мут",
                format!("lg_unmute_{}_{}", entry.chat_id, entry.user_id),
            )
        } else {
            InlineKeyboardButton::callback(
                "❌ Не нарушение · под защиту",
                format!("lg_shield_{}_{}", entry.chat_id, entry.user_id),
            )
        };
        Some(InlineKeyboardMarkup::new(vec![
            vec![
                first_btn,
                InlineKeyboardButton::callback(
                    "✅ Нарушение",
                    format!("lg_ok_{}_{}", entry.chat_id, entry.user_id),
                ),
            ],
            vec![
                InlineKeyboardButton::callback(
                    "🕐 Мут на 1 час",
                    format!("lg_mute1h_{}_{}", entry.chat_id, entry.user_id),
                ),
                InlineKeyboardButton::callback(
                    "⛔ Бан навсегда",
                    format!("lg_ban_{}_{}", entry.chat_id, entry.user_id),
                ),
            ],
        ]))
    } else {
        None
    };

    send_log_card(bot, log_channel, text, kb).await;
}

/// Карточка для случаев, которые ИИ пропустил, а администратор отметил
/// командой `/ai_missed`. Уходит в лог-канал для истории и обучения.
pub async fn log_ai_missed(
    bot: &Bot,
    log_channel: i64,
    chat_title: &str,
    reporter_html: &str,
    message_text: &str,
    note: &str,
) {
    let ts = now_local_str();
    let quote = format_quote(message_text, 500);
    let note_html = if note.trim().is_empty() {
        String::new()
    } else {
        format!("\n<b>Пометка админа:</b> <i>{}</i>", html_escape(note.trim()))
    };
    let text = format!(
        "<b>🔎 APEX // ПОДТВЕРЖДЁННЫЙ ПРОПУСК ИИ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\
        <b>Отметил:</b> {}\n\
        <b>Время:</b> <code>{}</code>{}\n\n\
        <b>Сообщение, которое ИИ пропустил:</b>\n{}",
        html_escape(chat_title),
        reporter_html,
        ts,
        note_html,
        quote
    );
    send_log_card(bot, log_channel, text, None).await;
}

pub struct SevereLogEntry<'a> {
    pub case_id: &'a str,
    pub chat_id: i64,
    pub chat_title: &'a str,
    pub message_id: i32,
    pub source_kind: &'a str,
    pub user_id: u64,
    pub user_html: &'a str,
    pub message_text: &'a str,
    pub reason: &'a str,
    pub confidence: f32,
}

/// Карточка тяжёлого ИИ-сигнала: действие не применяется до решения владельца.
pub async fn log_ai_severe_pending(
    bot: &Bot,
    log_channel: i64,
    entry: SevereLogEntry<'_>,
) -> bool {
    let ts = now_local_str();
    let pct = (entry.confidence * 100.0).clamp(0.0, 100.0);
    let quote = format_quote(entry.message_text, 1200);
    let msg_link = if entry.chat_id < 0 && entry.message_id > 0 {
        let clean = entry.chat_id.to_string();
        let clean = clean.trim_start_matches("-100");
        format!(
            "\n🔗 <a href=\"https://t.me/c/{}/{}\">Открыть сообщение в чате</a>",
            clean, entry.message_id
        )
    } else {
        String::new()
    };

    let text = format!(
        "⚠️ <b>APEX SAFETY // ТРЕБУЕТСЯ РЕШЕНИЕ</b>\n\
         <code>───────────────────────</code>\n\
         <b>Чат:</b> <code>{chat_title}</code>\n\
         <b>Объект:</b> {user_html} [<code>{user_id}</code>]\n\
         <b>Источник:</b> <code>{source_kind}</code>  |  <b>AI:</b> <code>{pct:.0}%</code>\n\
         <b>Время:</b> <code>{ts}</code>\n\
         <b>Сигнал:</b> <i>{reason}</i>\n\n\
         <b>Сообщение пользователя:</b>\n{quote}{msg_link}\n\n\
         🛑 <b>Ничего не удалено и не применено.</b>\n\
         <i>Если это реальное нарушение — нажми «Подтвердить». Тогда бот пришлёт тебе в ЛС выбор меры. \
         Если это ложное срабатывание — нажми «Не нарушение», и бот запомнит этот пример.</i>",
        chat_title = html_escape(entry.chat_title),
        user_html = entry.user_html,
        user_id = entry.user_id,
        source_kind = html_escape(entry.source_kind),
        pct = pct,
        ts = ts,
        reason = html_escape(entry.reason),
        quote = quote,
        msg_link = msg_link,
    );

    let kb = InlineKeyboardMarkup::new(vec![
        vec![InlineKeyboardButton::callback(
            "✅ Подтвердить",
            format!("cs_confirm_{}", entry.case_id),
        )],
        vec![InlineKeyboardButton::callback(
            "❌ Не нарушение",
            format!("cs_reject_{}", entry.case_id),
        )],
    ]);

    send_log_card(bot, log_channel, text, Some(kb)).await
}

pub async fn log_moderation(
    bot: &Bot,
    log_channel: i64,
    action_name: &str,
    _emoji: &str,
    chat_title: &str,
    moderator_str: &str,
    target_str: &str,
    duration_str: &str,
    reason: &str,
    is_global: bool,
) {
    let scope_badge = if is_global {
        "<b>Вся сеть чатов</b>"
    } else {
        "Локально в чате"
    };

    let text = format!(
        "<b>▪ APEX MOD // {action_name}</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{chat_title}</code>\n\
        <b>Охват:</b> {scope_badge}\n\
        <b>Модератор:</b> {moderator_str}\n\
        <b>Объект:</b> {target_str}\n\
        <b>Срок:</b> <code>{duration_str}</code>  |  <code>{ts}</code>\n\n\
        <b>Основание:</b>\n{quote}",
        action_name = html_escape(action_name),
        chat_title = html_escape(chat_title),
        scope_badge = scope_badge,
        moderator_str = moderator_str,
        target_str = target_str,
        duration_str = html_escape(duration_str),
        ts = now_local_str(),
        quote = format_quote(reason, 220),
    );

    send_log_card(bot, log_channel, text, None).await;
}

pub async fn log_antiraid_event(
    bot: &Bot,
    log_channel: i64,
    chat_id: i64,
    chat_title: &str,
    user_id: u64,
    user_str: &str,
    action_taken: &str,
) {
    let text = format!(
        "<b>▪ APEX SHIELD // АНТИРЕЙД-БЛОКИРОВКА</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{chat_title}</code>\n\
        <b>Объект:</b> {user_str} [<code>{user_id}</code>]\n\
        <b>Время:</b> <code>{ts}</code>\n\
        <b>Режим:</b> Активен протокол Антирейда\n\
        <b>Мера:</b> <code>{action_taken}</code>",
        chat_title = html_escape(chat_title),
        user_str = user_str,
        user_id = user_id,
        ts = now_local_str(),
        action_taken = html_escape(action_taken)
    );

    let kb = if user_id > 0 {
        Some(InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback(
                "↩ Разбанить",
                format!("lg_unban_{}_{}", chat_id, user_id),
            ),
            InlineKeyboardButton::callback(
                "✓ Подтвердить",
                format!("lg_ok_{}_{}", chat_id, user_id),
            ),
        ]]))
    } else {
        None
    };

    send_log_card(bot, log_channel, text, kb).await;
}

pub async fn log_antinuke_event(
    bot: &Bot,
    log_channel: i64,
    chat_title: &str,
    admin_str: &str,
    action_count: usize,
) {
    let text = format!(
        "<b>▪ APEX // КРИТИЧЕСКАЯ ТРЕВОГА: ANTI-NUKE</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{chat_title}</code>\n\
        <b>Администратор:</b> {admin_str}\n\
        <b>Инцидент:</b> Массовые баны ({action_count} за 2 мин)\n\
        <b>Время:</b> <code>{ts}</code>\n\
        <b>Реакция:</b> Полномочия отозваны. Владельцы уведомлены.",
        chat_title = html_escape(chat_title),
        admin_str = admin_str,
        action_count = action_count,
        ts = now_local_str(),
    );

    send_log_card(bot, log_channel, text, None).await;
}

pub async fn log_system_event(bot: &Bot, log_channel: i64, message: &str) {
    let text = format!(
        "<b>▪ APEX CORE // СИСТЕМНЫЙ ПРОТОКОЛ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Время:</b> <code>{}</code>\n\n{}",
        now_local_str(),
        message
    );

    send_log_card(bot, log_channel, text, None).await;
}

pub async fn log_edited_violation(
    bot: &Bot,
    log_channel: i64,
    chat_id: i64,
    chat_title: &str,
    user_id: u64,
    user_str: &str,
    edited_text: &str,
    violation_reason: &str,
) {
    let text = format!(
        "<b>▪ APEX SENTINEL // ПОДМЕНА ПРАВКОЙ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\
        <b>Объект:</b> {} [<code>{}</code>]\n\
        <b>Время:</b> <code>{}</code>\n\
        <b>Мера:</b> Сообщение удалено\n\
        <b>Причина:</b> <i>{}</i>\n\n\
        <b>Текст после правки:</b>\n{}",
        html_escape(chat_title),
        user_str,
        user_id,
        now_local_str(),
        html_escape(violation_reason),
        format_quote(edited_text, 280),
    );

    let kb = if user_id > 0 {
        Some(InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback(
                    "❌ Не нарушение · под защиту",
                    format!("lg_shield_{}_{}", chat_id, user_id),
                ),
                InlineKeyboardButton::callback(
                    "✅ Нарушение",
                    format!("lg_ok_{}_{}", chat_id, user_id),
                ),
            ],
            vec![
                InlineKeyboardButton::callback(
                    "🕐 Мут на 1 час",
                    format!("lg_mute1h_{}_{}", chat_id, user_id),
                ),
                InlineKeyboardButton::callback(
                    "⛔ Бан навсегда",
                    format!("lg_ban_{}_{}", chat_id, user_id),
                ),
            ],
        ]))
    } else {
        None
    };

    send_log_card(bot, log_channel, text, kb).await;
}

#[allow(dead_code)]
pub async fn log_deleted_violation(
    bot: &Bot,
    log_channel: i64,
    chat_title: &str,
    user_str: &str,
    message_text: &str,
    violation_reason: &str,
) {
    let text = format!(
        "<b>▪ APEX SENTINEL // УДАЛЕНИЕ КОНТЕНТА</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\
        <b>Объект:</b> {}\n\
        <b>Время:</b> <code>{}</code>\n\
        <b>Причина:</b> <i>{}</i>\n\n\
        <b>Текст:</b>\n{}",
        html_escape(chat_title),
        user_str,
        now_local_str(),
        html_escape(violation_reason),
        format_quote(message_text, 280),
    );

    send_log_card(bot, log_channel, text, None).await;
}
