//! 🧹 Автоудаление сообщений Апекса через 10 минут.
//!
//! Все обычные `bot.send_message_auto(...)` попадают в персистентную очередь.
//! Не удаляются: сообщения лог-канала, закреплённые сообщения и активные
//! вопросы Гринча/Деда Мороза (они ждут ответа игроков).

use crate::db::Database;
use chrono::Utc;
use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::OnceLock;
use std::time::Duration;
use teloxide::prelude::*;
use teloxide::requests::HasPayload;
use teloxide::types::{ChatId, Message, MessageId, Recipient};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

pub const AUTO_DELETE_SECS: i64 = 10 * 60;
const DELETE_WORKER_TICK_SECS: u64 = 5;

static AUTO_DELETE_TX: OnceLock<UnboundedSender<(i64, i32)>> = OnceLock::new();

/// Централизованный аналог `Bot::send_message`: после успешной отправки
/// ставит сообщение в очередь на удаление через 10 минут.
pub trait AutoDeleteSendExt {
    fn send_message_auto<C, T>(&self, chat_id: C, text: T) -> AutoDeleteSendMessage
    where
        C: Into<Recipient>,
        T: Into<String>;
}

impl AutoDeleteSendExt for Bot {
    fn send_message_auto<C, T>(&self, chat_id: C, text: T) -> AutoDeleteSendMessage
    where
        C: Into<Recipient>,
        T: Into<String>,
    {
        AutoDeleteSendMessage {
            inner: self.send_message(chat_id, text),
        }
    }
}

#[must_use = "Requests do nothing unless sent"]
pub struct AutoDeleteSendMessage {
    inner: teloxide::requests::JsonRequest<teloxide::payloads::SendMessage>,
}

impl HasPayload for AutoDeleteSendMessage {
    type Payload = teloxide::payloads::SendMessage;

    fn payload_mut(&mut self) -> &mut Self::Payload {
        self.inner.payload_mut()
    }

    fn payload_ref(&self) -> &Self::Payload {
        self.inner.payload_ref()
    }
}

impl IntoFuture for AutoDeleteSendMessage {
    type Output = ResponseResult<Message>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let result = self.inner.await;
            if let Ok(message) = &result {
                schedule_after_send(message.chat.id.0, message.id.0);
            }
            result
        })
    }
}

fn schedule_after_send(chat_id: i64, message_id: i32) {
    if let Some(tx) = AUTO_DELETE_TX.get() {
        let _ = tx.send((chat_id, message_id));
    } else {
        log::warn!("auto-delete queue is not started; message {}/{} will stay", chat_id, message_id);
    }
}

/// Закрепить сообщение и навсегда исключить его из автоудаления.
pub async fn pin_and_protect(
    bot: &Bot,
    db: &Database,
    chat_id: ChatId,
    message_id: MessageId,
) -> bool {
    let ok = bot.pin_chat_message(chat_id, message_id).await.is_ok();
    if ok {
        db.protect_auto_delete_message(chat_id.0, message_id.0).await;
    }
    ok
}

/// Запускает фоновый воркер очереди. Вызывается один раз из main.
pub fn start_worker(bot: Bot, db: Database, default_log_channel: i64) {
    let (tx, mut rx) = unbounded_channel::<(i64, i32)>();
    if AUTO_DELETE_TX.set(tx).is_err() {
        log::warn!("auto-delete worker already started");
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(DELETE_WORKER_TICK_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                maybe = rx.recv() => {
                    if let Some((chat_id, message_id)) = maybe {
                        db.schedule_auto_delete(
                            chat_id,
                            message_id,
                            Utc::now().timestamp() + AUTO_DELETE_SECS,
                        ).await;
                    }
                }
                _ = interval.tick() => {
                    process_due(&bot, &db, default_log_channel).await;
                }
            }
        }
    });
    log::info!("Auto-delete worker started (TTL {}s)", AUTO_DELETE_SECS);
}

async fn process_due(bot: &Bot, db: &Database, default_log_channel: i64) {
    let now = Utc::now().timestamp();
    let due = db.get_due_auto_deletes(now).await;
    if due.is_empty() {
        return;
    }
    let log_channel = db.get_log_channel(default_log_channel).await;
    let mut pinned_cache: HashMap<i64, Option<i32>> = HashMap::new();

    for (key, chat_id, message_id) in due {
        // Лог-канал — это архив модерации, его сообщения не трогаем.
        if chat_id == log_channel {
            db.remove_auto_delete(&key).await;
            continue;
        }
        if db.is_auto_delete_protected(chat_id, message_id).await {
            db.remove_auto_delete(&key).await;
            continue;
        }
        // Активный вопрос загадки живёт, пока его не разгадали/не заменили.
        if db.is_active_riddle_message(chat_id, message_id).await {
            db.postpone_auto_delete(&key, now + 60).await;
            continue;
        }

        // Если сообщение закрепили вручную уже после отправки — тоже сохраняем.
        let pinned = match pinned_cache.get(&chat_id) {
            Some(pinned) => *pinned,
            None => {
                let pinned = bot
                    .get_chat(ChatId(chat_id))
                    .await
                    .ok()
                    .and_then(|chat| chat.pinned_message)
                    .map(|message| message.id.0);
                pinned_cache.insert(chat_id, pinned);
                pinned
            }
        };
        if pinned == Some(message_id) {
            db.protect_auto_delete_message(chat_id, message_id).await;
            db.remove_auto_delete(&key).await;
            continue;
        }

        let _ = bot.delete_message(ChatId(chat_id), MessageId(message_id)).await;
        db.remove_auto_delete(&key).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_delete_ttl_is_ten_minutes() {
        assert_eq!(AUTO_DELETE_SECS, 600);
    }
}
