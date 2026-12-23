//! 💡 Apex Idea Box: идеи, баги и жалобы участников.
//! Принимается только в личке с ботом; карточка уходит ТОЛЬКО владельцу.
//! Владелец может нажать «Ответить» и отправить ответ автору в ЛС.

use crate::config::{Config, COIN_GRANT_OWNER_ID};
use crate::db::{Database, FeedbackIdea, PendingAction};
use chrono::{DateTime, Local, Utc};
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    CallbackQuery, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, Message, ParseMode,
};

const MAX_IDEA_CHARS: usize = 2000;

fn category_by_key(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "idea" => Some(("💡 Идея", "💡 Опиши идею или предложение одним сообщением.")),
        "bug" => Some(("🐞 Баг", "🐞 Опиши баг: что произошло и где.")),
        "report" => Some(("📣 Жалоба", "📣 Опиши, на что жалуешься, одним сообщением.")),
        "other" => Some(("💬 Другое", "💬 Напиши обращение одним сообщением.")),
        _ => None,
    }
}

fn is_cancel(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "отмена" | "cancel" | "/cancel" | "отменить"
    )
}

async fn send_category_picker(bot: &Bot, user_id: u64) -> ResponseResult<()> {
    let kb = InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("💡 Идея", "idea_cat_idea".to_string()),
            InlineKeyboardButton::callback("🐞 Баг", "idea_cat_bug".to_string()),
        ],
        vec![
            InlineKeyboardButton::callback("📣 Жалоба", "idea_cat_report".to_string()),
            InlineKeyboardButton::callback("💬 Другое", "idea_cat_other".to_string()),
        ],
    ]);
    bot.send_message_auto(
        ChatId(user_id as i64),
        "💡 <b>Apex Idea Box</b>\n\nВыбери тип обращения. Сообщение увидит только владелец Apex.",
    )
    .parse_mode(ParseMode::Html)
    .reply_markup(kb)
    .await?;
    Ok(())
}

async fn send_idea_card(bot: &Bot, idea: &FeedbackIdea) -> bool {
    let created = DateTime::<Utc>::from_timestamp(idea.created_at, 0)
        .map(|dt| dt.with_timezone(&Local).format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string());
    let username = idea
        .username
        .as_ref()
        .map(|u| format!("@{}", u))
        .unwrap_or_else(|| "без username".to_string());
    let text = format!(
        "💌 <b>APEX IDEA BOX · {}</b>\n\
         <code>───────────────────────</code>\n\
         👤 <b>Автор:</b> {} · {}\n\
         🆔 <code>{}</code>\n\
         🕒 <code>{}</code>\n\n\
         💬 <b>Текст обращения:</b>\n\
         <blockquote expandable>{}</blockquote>",
        idea.category,
        crate::handlers::group::html_escape(&idea.user_name),
        crate::handlers::group::html_escape(&username),
        idea.user_id,
        created,
        crate::handlers::group::html_escape(&idea.text)
    );
    let kb = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "✍️ Ответить автору",
        format!("idea_reply_{}", idea.id),
    )]]);
    bot.send_message_auto(ChatId(COIN_GRANT_OWNER_ID as i64), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await
        .is_ok()
}

async fn submit_idea(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    category: &str,
    text: &str,
) -> ResponseResult<()> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let user_id = user.id.0;
    if text.chars().count() > MAX_IDEA_CHARS {
        let _ = bot
            .send_message_auto(
                msg.chat.id,
                format!(
                    "❌ Слишком длинное обращение (максимум {} символов).",
                    MAX_IDEA_CHARS
                ),
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }
    if text.chars().count() < 3 {
        let _ = bot
            .send_message_auto(msg.chat.id, "❌ Опиши чуть подробнее — минимум 3 символа.")
            .await;
        return Ok(());
    }

    let idea_id = format!(
        "{}_{}_{}",
        Utc::now().timestamp(),
        user_id,
        rand::random::<u16>()
    );
    let idea = FeedbackIdea {
        id: idea_id.clone(),
        user_id,
        user_name: user.first_name.clone(),
        username: user.username.clone(),
        category: category.to_string(),
        text: text.to_string(),
        created_at: Utc::now().timestamp(),
        reply: None,
        replied_at: None,
    };
    db.add_feedback_idea(idea.clone()).await;
    let delivered = send_idea_card(bot, &idea).await;
    let confirmation = if delivered {
        "✅ <b>Обращение отправлено лично владельцу Apex.</b>\n\
         Если он ответит — ответ придёт тебе сюда, в ЛС."
    } else {
        "✅ <b>Обращение сохранено.</b>\n\
         Владелец увидит его, когда откроет личку с ботом."
    };
    let _ = bot
        .send_message_auto(msg.chat.id, confirmation)
        .parse_mode(ParseMode::Html)
        .await;
    Ok(())
}

/// Вызывается из private.rs для pending-состояния: пользователь присылает текст идеи.
pub async fn finish_submission(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    category: &str,
) -> ResponseResult<()> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let text = msg.text().unwrap_or("").trim();
    if is_cancel(text) {
        let _ = bot
            .send_message_auto(msg.chat.id, "❌ Отправка обращения отменена.")
            .await;
        return Ok(());
    }
    if text.is_empty() {
        let _ = bot
            .send_message_auto(msg.chat.id, "Напиши обращение текстом. Для отмены — «отмена».")
            .await;
        db.set_pending_action(
            user.id.0,
            PendingAction::WaitingForIdeaText {
                category: category.to_string(),
            },
        )
        .await;
        return Ok(());
    }
    if text.chars().count() > MAX_IDEA_CHARS || text.chars().count() < 3 {
        let _ = bot
            .send_message_auto(
                msg.chat.id,
                format!(
                    "❌ Длина обращения должна быть от 3 до {} символов. Попробуй ещё раз.",
                    MAX_IDEA_CHARS
                ),
            )
            .parse_mode(ParseMode::Html)
            .await;
        db.set_pending_action(
            user.id.0,
            PendingAction::WaitingForIdeaText {
                category: category.to_string(),
            },
        )
        .await;
        return Ok(());
    }
    submit_idea(bot, msg, db, category, text).await
}

/// Вызывается из private.rs для pending-состояния владельца: он пишет ответ.
pub async fn finish_reply(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    idea_id: &str,
) -> ResponseResult<()> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    if user.id.0 != COIN_GRANT_OWNER_ID {
        let _ = bot.send_message_auto(msg.chat.id, "⛔ Это действие только для владельца бота.").await;
        return Ok(());
    }
    let text = msg.text().unwrap_or("").trim();
    if is_cancel(text) {
        let _ = bot.send_message_auto(msg.chat.id, "❌ Ответ отменён.").await;
        return Ok(());
    }
    if text.is_empty() || text.chars().count() > MAX_IDEA_CHARS {
        let _ = bot
            .send_message_auto(
                msg.chat.id,
                format!(
                    "❌ Ответ должен быть от 1 до {} символов. Попробуй ещё раз.",
                    MAX_IDEA_CHARS
                ),
            )
            .await;
        db.set_pending_action(
            user.id.0,
            PendingAction::WaitingForIdeaReply {
                idea_id: idea_id.to_string(),
            },
        )
        .await;
        return Ok(());
    }
    let Some(idea) = db.get_feedback_idea(idea_id).await else {
        let _ = bot
            .send_message_auto(msg.chat.id, "⚠️ Обращение не найдено — возможно, оно уже потеряно.")
            .await;
        return Ok(());
    };
    let excerpt: String = idea.text.chars().take(400).collect();
    let reply_text = format!(
        "💌 <b>Ответ от владельца Apex</b>\n\n\
         <b>Твоё обращение:</b>\n\
         <blockquote>{}</blockquote>\n\n\
         <b>Ответ:</b>\n{}",
        crate::handlers::group::html_escape(&excerpt),
        crate::handlers::group::html_escape(text)
    );
    match bot
        .send_message_auto(ChatId(idea.user_id as i64), reply_text)
        .parse_mode(ParseMode::Html)
        .await
    {
        Ok(_) => {
            db.set_feedback_idea_reply(idea_id, text).await;
            let _ = bot
                .send_message_auto(msg.chat.id, "✅ Ответ отправлен автору в ЛС.")
                .parse_mode(ParseMode::Html)
                .await;
        }
        Err(e) => {
            log::warn!("Idea reply delivery failed to {}: {}", idea.user_id, e);
            let _ = bot
                .send_message_auto(
                    msg.chat.id,
                    "❌ Не удалось доставить ответ — возможно, пользователь заблокировал бота.",
                )
                .await;
        }
    }
    Ok(())
}

/// В группе идеи не публикуем: удаляем команду и отправляем пользователя в ЛС.
pub async fn send_group_redirect(bot: &Bot, msg: &Message) -> ResponseResult<()> {
    let _ = bot.delete_message(msg.chat.id, msg.id).await;
    let mut kb: Option<InlineKeyboardMarkup> = None;
    if let Ok(me) = bot.get_me().await {
        let username = me.username();
        if !username.is_empty() {
            kb = Some(InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::url(
                    "💬 Открыть ЛС бота",
                    format!("https://t.me/{}", username).parse().unwrap(),
                ),
            ]]));
        }
    }
    let mut req = bot
        .send_message_auto(
            msg.chat.id,
            "💡 <b>Apex Idea Box</b>\n\
             Напиши боту в ЛС: <code>/idea</code> — выбери тип и опиши.\n\
             <i>Сообщение увидит только владелец Apex.</i>",
        )
        .parse_mode(ParseMode::Html)
        .disable_notification(true);
    if let Some(kb) = kb {
        req = req.reply_markup(kb);
    }
    if let Ok(sent) = req.await {
        let bot_c = bot.clone();
        let cid = msg.chat.id;
        let mid = sent.id;
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            let _ = bot_c.delete_message(cid, mid).await;
        });
    }
    Ok(())
}

/// Команды Idea Box в личке. Возвращает true, если сообщение обработано.
pub async fn handle_private_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
) -> ResponseResult<bool> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(false);
    };
    let text = msg.text().unwrap_or("").trim();
    if text.is_empty() {
        return Ok(false);
    }
    let mut parts = text.splitn(2, |c: char| c.is_whitespace());
    let command = parts.next().unwrap_or("").to_lowercase();
    let base = command.split('@').next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    if matches!(base, "/idea" | "/идея" | "/feedback" | "/suggest") {
        if rest.is_empty() {
            send_category_picker(bot, user.id.0).await?;
        } else {
            submit_idea(bot, msg, db, "💡 Идея", rest).await?;
        }
        return Ok(true);
    }

    if matches!(base, "/bug" | "/баг") {
        if rest.is_empty() {
            db.set_pending_action(
                user.id.0,
                PendingAction::WaitingForIdeaText {
                    category: "🐞 Баг".to_string(),
                },
            )
            .await;
            bot.send_message_auto(
                msg.chat.id,
                "🐞 Опиши баг одним сообщением. Для отмены — «отмена».",
            )
            .await?;
        } else {
            submit_idea(bot, msg, db, "🐞 Баг", rest).await?;
        }
        return Ok(true);
    }

    if matches!(base, "/ideas" | "/идеи") && user.id.0 == COIN_GRANT_OWNER_ID {
        let ideas = db.get_feedback_ideas(20).await;
        if ideas.is_empty() {
            bot.send_message_auto(msg.chat.id, "💡 Идей пока нет.").await?;
            return Ok(true);
        }
        let unreplied = ideas.iter().filter(|i| i.reply.is_none()).count();
        bot.send_message_auto(
            msg.chat.id,
            format!(
                "💡 <b>Идеи и обращения</b>\nВсего показано: {} · без ответа: {}",
                ideas.len(),
                unreplied
            ),
        )
        .await?;
        for idea in &ideas {
            send_idea_card(bot, idea).await;
        }
        return Ok(true);
    }

    Ok(false)
}

pub async fn handle_callback(
    bot: Bot,
    q: CallbackQuery,
    db: Database,
    _cfg: Config,
    data: String,
) -> ResponseResult<()> {
    let callback_id = q.id.clone();
    let user_id = q.from.id.0;
    let Some(message) = q.message.as_ref() else {
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    };

    if let Some(key) = data.strip_prefix("idea_cat_") {
        let Some((category, prompt)) = category_by_key(key) else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Неизвестная категория.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        db.set_pending_action(
            user_id,
            PendingAction::WaitingForIdeaText {
                category: category.to_string(),
            },
        )
        .await;
        let _ = bot
            .send_message_auto(
                ChatId(user_id as i64),
                format!("<b>{}</b>\n\n{}\n<i>Для отмены напиши «отмена».</i>", category, prompt),
            )
            .parse_mode(ParseMode::Html)
            .await;
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    }

    if let Some(idea_id) = data.strip_prefix("idea_reply_") {
        if user_id != COIN_GRANT_OWNER_ID {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⛔ Идеи и ответы доступны только владельцу бота.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        let Some(idea) = db.get_feedback_idea(idea_id).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("⚠️ Обращение не найдено.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        db.set_pending_action(
            user_id,
            PendingAction::WaitingForIdeaReply {
                idea_id: idea_id.to_string(),
            },
        )
        .await;
        let excerpt: String = idea.text.chars().take(500).collect();
        let _ = bot
            .send_message_auto(
                ChatId(user_id as i64),
                format!(
                    "✍️ <b>Ответ на обращение</b>\n\n\
                     <blockquote>{}</blockquote>\n\n\
                     Напиши ответ одним сообщением. Для отмены — «отмена».",
                    crate::handlers::group::html_escape(&excerpt)
                ),
            )
            .parse_mode(ParseMode::Html)
            .await;
        let _ = bot
            .answer_callback_query(callback_id)
            .text("✍️ Напиши ответ в ЛС боту.")
            .await;
        return Ok(());
    }

    // Если это был не callback Idea Box — отвечаем, чтобы кнопка не висела.
    let _ = bot.answer_callback_query(callback_id).await;
    let _ = message;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idea_box_categories_and_cancel_words() {
        assert_eq!(category_by_key("idea").unwrap().0, "💡 Идея");
        assert_eq!(category_by_key("bug").unwrap().0, "🐞 Баг");
        assert_eq!(category_by_key("report").unwrap().0, "📣 Жалоба");
        assert_eq!(category_by_key("other").unwrap().0, "💬 Другое");
        assert!(category_by_key("unknown").is_none());
        assert!(is_cancel("Отмена"));
        assert!(is_cancel("/cancel"));
        assert!(!is_cancel("нормальный текст"));
    }
}
