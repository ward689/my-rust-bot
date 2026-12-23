//! 🛡 APEX SAFETY: тяжёлые случаи ИИ (сексуальное насилие над детьми).
//! Ничего не удаляется и не применяется до подтверждения владельцем.
//! После подтверждения владелец выбирает мут (1ч/24ч/7д/30д) или бан в ЛС.

use crate::config::Config;
use crate::db::{Database, SevereModerationCase};
use chrono::Utc;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    CallbackQuery, ChatId, ChatPermissions, InlineKeyboardButton, InlineKeyboardMarkup,
    MessageId, ParseMode, UserId,
};

pub fn is_csam_severity(severity: &str) -> bool {
    severity == "csam"
}

fn admin_label(q: &CallbackQuery) -> String {
    q.from
        .username
        .as_ref()
        .map(|u| format!("@{}", u))
        .unwrap_or_else(|| q.from.first_name.clone())
}

async fn case_user_name(db: &Database, user_id: u64) -> String {
    let (username, first_name) = db.get_user_display_info(user_id).await;
    username
        .map(|u| format!("@{}", u))
        .unwrap_or_else(|| {
            if first_name.trim().is_empty() {
                format!("ID {}", user_id)
            } else {
                first_name
            }
        })
}

async fn mark_case_log(
    bot: &Bot,
    case: &SevereModerationCase,
    verdict_line: &str,
    admin_label: &str,
    status_pill: &str,
) {
    if let (Some(log_cid), Some(log_mid)) = (case.log_channel_id, case.log_message_id) {
        crate::logger::mark_log_resolved(
            bot,
            ChatId(log_cid),
            MessageId(log_mid),
            verdict_line,
            admin_label,
            status_pill,
        )
        .await;
    }
}

/// Создаёт pending-дело и отправляет карточку в лог-канал. Возвращает false,
/// если такое сообщение уже ждёт решения или лог-канал недоступен.
pub async fn request_confirmation(
    bot: &Bot,
    db: &Database,
    log_channel: i64,
    chat_id: i64,
    chat_title: &str,
    message_id: i32,
    user_id: u64,
    user_html: &str,
    source_kind: &str,
    content: &str,
    reason: &str,
    confidence: f32,
) -> bool {
    if user_id == 0 {
        return false;
    }
    if db.is_rejected_severe_content(content).await {
        return false;
    }
    let case_id = format!(
        "{}_{}_{}",
        Utc::now().timestamp(),
        message_id,
        rand::random::<u16>()
    );
    let case = SevereModerationCase {
        id: case_id.clone(),
        chat_id,
        chat_title: chat_title.to_string(),
        message_id,
        user_id,
        user_html: user_html.to_string(),
        source_kind: source_kind.to_string(),
        content: content.to_string(),
        reason: reason.to_string(),
        confidence,
        created_at: Utc::now().timestamp(),
        state: "pending".to_string(),
        confirmed_by: None,
        log_channel_id: None,
        log_message_id: None,
        resolution: None,
    };
    if !db.create_severe_case(case).await {
        return false;
    }
    let sent = crate::logger::log_ai_severe_pending(
        bot,
        log_channel,
        crate::logger::SevereLogEntry {
            case_id: &case_id,
            chat_id,
            chat_title,
            message_id,
            source_kind,
            user_id,
            user_html,
            message_text: content,
            reason,
            confidence,
        },
    )
    .await;
    if !sent {
        db.delete_severe_case(&case_id).await;
        log::warn!("Severe AI case {} not saved: log channel unavailable", case_id);
    }
    sent
}

pub async fn handle_callback(
    bot: Bot,
    q: CallbackQuery,
    db: Database,
    cfg: Config,
    data: String,
) -> ResponseResult<()> {
    let callback_id = q.id.clone();
    let user_id = q.from.id.0;
    let Some(message) = q.message.as_ref() else {
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    };
    let log_or_dm_chat_id = message.chat().id;
    let log_or_dm_message_id = message.id();

    if !crate::handlers::group::is_owner_check(user_id, &cfg, &db).await {
        let _ = bot
            .answer_callback_query(callback_id)
            .text("⛔ Тяжёлые ИИ-сигналы подтверждает только владелец бота.")
            .show_alert(true)
            .await;
        return Ok(());
    }

    if let Some(case_id) = data.strip_prefix("cs_confirm_") {
        let Some(case) = db.get_severe_case(case_id).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело не найдено или уже устарело.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        if case.state != "pending" {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Это дело уже обработано.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        let Some(case) = db
            .confirm_severe_case(
                case_id,
                user_id,
                log_or_dm_chat_id.0,
                log_or_dm_message_id.0,
            )
            .await
        else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело уже обработано.")
                .show_alert(true)
                .await;
            return Ok(());
        };

        let user_name = case_user_name(&db, case.user_id).await;
        let preview: String = case.content.chars().take(500).collect();
        let text = format!(
            "⚠️ <b>Сигнал подтверждён</b>\n\
             ━━━━━━━━━━━━━━━\n\
             💬 <b>Чат:</b> {}\n\
             👤 <b>Нарушитель:</b> {}\n\
             🧾 <b>Сигнал:</b> <i>{}</i>\n\n\
             <blockquote>{}</blockquote>\n\n\
             <b>Выбери меру.</b> Сообщение будет удалено после выбора.",
            crate::handlers::group::html_escape(&case.chat_title),
            crate::handlers::group::html_escape(&user_name),
            crate::handlers::group::html_escape(&case.reason),
            crate::handlers::group::html_escape(&preview)
        );
        let kb = InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🕐 1 час", format!("cs_action_{}_1h", case_id)),
                InlineKeyboardButton::callback("🕐 24 часа", format!("cs_action_{}_24h", case_id)),
            ],
            vec![
                InlineKeyboardButton::callback("📅 7 дней", format!("cs_action_{}_7d", case_id)),
                InlineKeyboardButton::callback("📅 30 дней", format!("cs_action_{}_30d", case_id)),
            ],
            vec![InlineKeyboardButton::callback(
                "⛔ Бан навсегда",
                format!("cs_action_{}_ban", case_id),
            )],
        ]);
        let dm_sent = bot
            .send_message_auto(ChatId(user_id as i64), text)
            .parse_mode(ParseMode::Html)
            .reply_markup(kb)
            .await
            .is_ok();
        if !dm_sent {
            let _ = db
                .update_severe_case(case_id, |c| {
                    c.state = "pending".to_string();
                    c.confirmed_by = None;
                    c.log_channel_id = None;
                    c.log_message_id = None;
                })
                .await;
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Не удалось написать в ЛС. Открой бота /start в личке и попробуй снова.")
                .show_alert(true)
                .await;
            return Ok(());
        }

        let admin_label = admin_label(&q);
        crate::logger::mark_log_resolved(
            &bot,
            log_or_dm_chat_id,
            log_or_dm_message_id,
            "✅ <b>Подтверждено владельцем</b> · мера выбирается в ЛС",
            &admin_label,
            "✅ Подтверждено",
        )
        .await;
        let _ = bot
            .answer_callback_query(callback_id)
            .text("✅ Подтверждено. Выбери меру в ЛС бота.")
            .await;
        return Ok(());
    }

    if let Some(case_id) = data.strip_prefix("cs_reject_") {
        let Some(case) = db.get_severe_case(case_id).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело не найдено или уже устарело.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        if case.state != "pending" {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Это дело уже обработано.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        let updated = db
            .update_severe_case(case_id, |c| {
                c.state = "rejected".to_string();
                c.confirmed_by = Some(user_id);
                c.resolution = Some("Не нарушение".to_string());
            })
            .await;
        if updated.is_none() {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело уже обработано.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        db.add_ai_feedback_example_forced(
            case.content.clone(),
            false,
            "Владелец отклонил тяжёлый ИИ-сигнал: это НЕ нарушение".to_string(),
        )
        .await;
        let admin_label = admin_label(&q);
        crate::logger::mark_log_resolved(
            &bot,
            log_or_dm_chat_id,
            log_or_dm_message_id,
            "❌ <b>Не нарушение</b> · ИИ запомнил: похожий текст не трогать",
            &admin_label,
            "❌ Отклонено",
        )
        .await;
        let _ = bot
            .answer_callback_query(callback_id)
            .text("❌ Не нарушение. Запомнил: похожий текст больше не трогать.")
            .await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("cs_action_") {
        let Some((case_id, choice)) = rest.rsplit_once('_') else {
            return Ok(());
        };
        let Some(case) = db.get_severe_case(case_id).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело не найдено.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        if case.state != "confirmed" {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Дело уже закрыто или ещё не подтверждено.")
                .show_alert(true)
                .await;
            return Ok(());
        }

        let (label, duration_secs): (&str, i64) = match choice {
            "1h" => ("Мут на 1 час", 3600),
            "24h" => ("Мут на 24 часа", 86_400),
            "7d" => ("Мут на 7 дней", 604_800),
            "30d" => ("Мут на 30 дней", 2_592_000),
            "ban" => ("Бан навсегда", 0),
            _ => {
                let _ = bot
                    .answer_callback_query(callback_id)
                    .text("⚠️ Неизвестная мера.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
        };

        let user_name = case_user_name(&db, case.user_id).await;
        if choice == "ban" {
            let _ = bot
                .ban_chat_member(ChatId(case.chat_id), UserId(case.user_id))
                .await;
            db.remove_active_mute(case.chat_id, case.user_id).await;
        } else {
            let until_ts = Utc::now().timestamp() + duration_secs;
            if let Some(until_dt) = chrono::DateTime::from_timestamp(until_ts, 0) {
                let _ = bot
                    .restrict_chat_member(
                        ChatId(case.chat_id),
                        UserId(case.user_id),
                        ChatPermissions::empty(),
                    )
                    .until_date(until_dt)
                    .await;
            }
            db.record_mute(
                case.chat_id,
                case.user_id,
                &user_name,
                until_ts,
            )
            .await;
        }
        let _ = bot
            .delete_message(ChatId(case.chat_id), MessageId(case.message_id))
            .await;
        db.inc_stat_spam(case.chat_id).await;
        db.add_ai_feedback_example_forced(
            case.content.clone(),
            true,
            format!(
                "Владелец подтвердил тяжёлый ИИ-сигнал: {} · {}",
                label, case.reason
            ),
        )
        .await;
        let updated = db
            .update_severe_case(case_id, |c| {
                c.state = "done".to_string();
                c.resolution = Some(label.to_string());
            })
            .await;

        let admin_label = admin_label(&q);
        if let Some(updated_case) = updated.as_ref() {
            mark_case_log(
                &bot,
                updated_case,
                &format!(
                    "🔨 <b>Мера:</b> {} · сообщение удалено",
                    crate::handlers::group::html_escape(label)
                ),
                &admin_label,
                "🔨 Мера применена",
            )
            .await;
        }

        let result_text = format!(
            "✅ <b>Мера применена</b>\n\
             👤 {}\n\
             📏 {}\n\
             🗑 Сообщение удалено",
            crate::handlers::group::html_escape(&user_name),
            label
        );
        let _ = bot
            .edit_message_text(log_or_dm_chat_id, log_or_dm_message_id, result_text)
            .parse_mode(ParseMode::Html)
            .reply_markup(InlineKeyboardMarkup::default())
            .await;
        let _ = bot
            .answer_callback_query(callback_id)
            .text(format!("Готово: {}", label))
            .await;
        return Ok(());
    }

    let _ = bot.answer_callback_query(callback_id).await;
    Ok(())
}
