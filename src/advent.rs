//! 🎄 Адвент-календарь Apex: с 24 по 31 декабря — восемь окошек.
//! Каждое окошко можно открыть только в свой день (UTC+2, время Израиля).

use crate::db::Database;
use crate::snowshop::ADVENT_TITLE_KEY;
use chrono::{Datelike, FixedOffset, TimeZone, Utc};
use std::sync::LazyLock;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    CallbackQuery, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, ParseMode,
};
use tokio::sync::Mutex;

const TZ_OFFSET_SECS: i32 = 2 * 60 * 60;
const TOTAL_DAYS: usize = 8;
const GRAND_SNOWFLAKES: u32 = 100;

struct AdventReward {
    coins: i64,
    snowflakes: u32,
}

/// Индексы: 0 = 24 декабря, ..., 7 = 31 декабря.
const REWARDS: [AdventReward; TOTAL_DAYS] = [
    AdventReward { coins: 100, snowflakes: 0 },
    AdventReward { coins: 0, snowflakes: 10 },
    AdventReward { coins: 150, snowflakes: 0 },
    AdventReward { coins: 0, snowflakes: 15 },
    AdventReward { coins: 250, snowflakes: 0 },
    AdventReward { coins: 0, snowflakes: 20 },
    AdventReward { coins: 350, snowflakes: 0 },
    AdventReward { coins: 500, snowflakes: 30 },
];

static ADVENT_CLAIM_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::const_new(()));

fn event_tz() -> FixedOffset {
    FixedOffset::east_opt(TZ_OFFSET_SECS).expect("корректный часовой пояс UTC+2")
}

fn event_start_ts() -> i64 {
    event_tz()
        .with_ymd_and_hms(2026, 12, 24, 0, 0, 0)
        .single()
        .expect("корректная дата старта адвента")
        .timestamp()
}

fn event_end_ts() -> i64 {
    event_tz()
        .with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
        .single()
        .expect("корректная дата финала адвента")
        .timestamp()
}

fn day_date(day: u8) -> u32 {
    u32::from(day) + 23
}

/// 1 = 24 декабря, ..., 8 = 31 декабря; None до или после окна.
pub fn current_day_index(now_ts: i64) -> Option<u8> {
    if now_ts < event_start_ts() || now_ts >= event_end_ts() {
        return None;
    }
    let dt = event_tz().timestamp_opt(now_ts, 0).single()?;
    Some((dt.day() - 23) as u8)
}

fn reward_text(day: u8) -> String {
    let reward = &REWARDS[(day - 1) as usize];
    let mut parts = Vec::new();
    if reward.coins > 0 {
        parts.push(format!("+{} 🪙", reward.coins));
    }
    if reward.snowflakes > 0 {
        parts.push(format!("+{} ❄️", reward.snowflakes));
    }
    parts.join(" · ")
}

async fn render_panel(
    db: &Database,
    user_id: u64,
) -> (String, InlineKeyboardMarkup) {
    let now = Utc::now().timestamp();
    let today = current_day_index(now);
    let claimed = db.get_advent_claimed(user_id).await;
    let grand_claimed = db.is_advent_grand_claimed(user_id).await;

    let status = if now < event_start_ts() {
        "⏳ <b>Календарь откроется 24 декабря в 00:00 (UTC+2).</b>".to_string()
    } else if now >= event_end_ts() {
        "🎁 <b>Календарь завершён. Спасибо за игру!</b>".to_string()
    } else if let Some(day) = today {
        if claimed.contains(&day) {
            format!(
                "🎄 <b>Сегодня {} декабря.</b> Окошко уже открыто — приходи завтра!",
                day_date(day)
            )
        } else {
            format!(
                "🎄 <b>Сегодня {} декабря.</b> Твоё окошко ждёт!",
                day_date(day)
            )
        }
    } else {
        "🎄 <b>Адвент-календарь.</b>".to_string()
    };

    let mut lines = String::new();
    for day in 1..=TOTAL_DAYS as u8 {
        let is_claimed = claimed.contains(&day);
        let is_today = today == Some(day);
        let is_past = today.map(|t| day < t).unwrap_or(false);
        let icon = if is_claimed {
            "✅"
        } else if is_today {
            "🎁"
        } else if is_past {
            "⌛"
        } else {
            "🔒"
        };
        lines.push_str(&format!(
            "{} <b>{} декабря</b> — {}\n",
            icon,
            day_date(day),
            reward_text(day)
        ));
    }

    let grand_line = if grand_claimed {
        "🏆 <b>Главный приз получен:</b> титул «🎁 Хранитель Адвента» +100 ❄️!"
    } else {
        "🏆 <b>За все 8 открытых окон:</b> уникальный титул «🎁 Хранитель Адвента» и +100 ❄️."
    };

    let text = format!(
        "🎄✨ <b>АДВЕНТ-КАЛЕНДАРЬ APEX 2027</b> ✨🎄\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         <i>Каждый день — новое окошко с подарком. Открывай своё до полуночи!</i>\n\n\
         {}\n\n\
         {}\n\
         📦 <b>Открыто:</b> {}/8\n\
         {}\n\n\
         👇 <i>Нажми на сегодняшнее окошко:</i>",
        status,
        lines.trim_end(),
        claimed.len().min(TOTAL_DAYS),
        grand_line
    );

    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for pair in (1..=TOTAL_DAYS as u8).collect::<Vec<u8>>().chunks(2) {
        let mut row = Vec::new();
        for &day in pair {
            let is_claimed = claimed.contains(&day);
            let is_today = today == Some(day);
            let label = if is_claimed {
                format!("✅ {} дек", day_date(day))
            } else if is_today {
                format!("🎁 {} дек · открыть", day_date(day))
            } else if today.map(|t| day < t).unwrap_or(false) {
                format!("⌛ {} дек", day_date(day))
            } else {
                format!("🔒 {} дек", day_date(day))
            };
            row.push(InlineKeyboardButton::callback(
                label,
                format!("advent_open_{}", day),
            ));
        }
        rows.push(row);
    }
    rows.push(vec![
        InlineKeyboardButton::callback("🔄 Обновить", "advent_refresh".to_string()),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);

    (text, InlineKeyboardMarkup::new(rows))
}

pub async fn send_panel(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    user_id: u64,
) -> Option<teloxide::types::Message> {
    let (text, keyboard) = render_panel(db, user_id).await;
    bot.send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await
        .ok()
}

async fn refresh_panel(
    bot: &Bot,
    db: &Database,
    chat_id: ChatId,
    message_id: teloxide::types::MessageId,
    user_id: u64,
) -> bool {
    let (text, keyboard) = render_panel(db, user_id).await;
    match bot
        .edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await
    {
        Ok(_) => true,
        Err(e) => {
            let text = e.to_string().to_lowercase();
            text.contains("message is not modified")
                || text.contains("message not modified")
                || text.contains("messagenotmodified")
        }
    }
}

pub async fn handle_callback(
    bot: Bot,
    q: CallbackQuery,
    db: Database,
    data: String,
) -> ResponseResult<()> {
    let callback_id = q.id.clone();
    let user_id = q.from.id.0;
    let (chat_id, message_id) = match q.message.as_ref() {
        Some(message) => (message.chat().id, message.id()),
        None => {
            let _ = bot.answer_callback_query(callback_id).await;
            return Ok(());
        }
    };

    if data == "advent_panel" {
        if send_panel(&bot, &db, chat_id.0, user_id).await.is_some() {
            let _ = bot.delete_message(chat_id, message_id).await;
        }
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    }

    if data == "advent_refresh" {
        let _ = refresh_panel(&bot, &db, chat_id, message_id, user_id).await;
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    }

    if let Some(day_str) = data.strip_prefix("advent_open_") {
        let Some(day) = day_str
            .parse::<u8>()
            .ok()
            .filter(|d| (1..=TOTAL_DAYS as u8).contains(d))
        else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("🎄 Такого окошка нет.")
                .show_alert(true)
                .await;
            return Ok(());
        };

        let _lock = ADVENT_CLAIM_LOCK.lock().await;
        let now = Utc::now().timestamp();
        let today = current_day_index(now);
        let claimed = db.get_advent_claimed(user_id).await;

        if some_claim_error(&bot, &callback_id, &claimed, today, day, now).await {
            return Ok(());
        }

        let today = today.expect("checked above");
        if day != today {
            return Ok(());
        }
        if !db.claim_advent_day(user_id, day).await {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("Сегодняшнее окошко уже открыто. Возвращайся завтра!")
                .show_alert(true)
                .await;
            return Ok(());
        }

        let reward = &REWARDS[(day - 1) as usize];
        let mut reward_parts = Vec::new();
        if reward.coins > 0 {
            db.add_balance(user_id, reward.coins).await;
            reward_parts.push(format!("+{} 🪙", reward.coins));
        }
        if reward.snowflakes > 0 {
            db.add_winter_points(user_id, reward.snowflakes).await;
            reward_parts.push(format!("+{} ❄️", reward.snowflakes));
        }

        let claimed_after = db.get_advent_claimed(user_id).await;
        let mut answer = format!(
            "🎁 {} декабря: открыто! Награда: {}. Окон открыто: {}/8.",
            day_date(day),
            reward_parts.join(" + "),
            claimed_after.len().min(TOTAL_DAYS)
        );

        let all_claimed = (1..=TOTAL_DAYS as u8).all(|d| claimed_after.contains(&d));
        if all_claimed && !db.is_advent_grand_claimed(user_id).await {
            if db.claim_advent_grand(user_id).await {
                db.add_winter_points(user_id, GRAND_SNOWFLAKES).await;
                db.grant_snow_title(user_id, ADVENT_TITLE_KEY).await;
                answer.push_str(" 🏆 Все 8 окон! Титул «Хранитель Адвента» +100 ❄️!");
            }
        }

        if !refresh_panel(&bot, &db, chat_id, message_id, user_id).await {
            let _ = send_panel(&bot, &db, chat_id.0, user_id).await;
        }
        let _ = bot
            .answer_callback_query(callback_id)
            .text(answer)
            .show_alert(true)
            .await;
        return Ok(());
    }

    let _ = bot
        .answer_callback_query(callback_id)
        .text("🎄 Неизвестное действие адвент-календаря.")
        .show_alert(true)
        .await;
    Ok(())
}

/// Отправляет пользователю понятное уведомление, если окошко открыть нельзя.
/// true — дальше обрабатывать не нужно.
async fn some_claim_error(
    bot: &Bot,
    callback_id: &str,
    claimed: &[u8],
    today: Option<u8>,
    day: u8,
    now: i64,
) -> bool {
    let message = if now < event_start_ts() {
        Some("⏳ Адвент-календарь откроется 24 декабря в 00:00 (UTC+2).".to_string())
    } else if now >= event_end_ts() {
        Some("🎁 Адвент-календарь уже завершён. Спасибо за игру!".to_string())
    } else if let Some(today) = today {
        if day != today {
            if claimed.contains(&day) {
                Some("✅ Это окошко уже открыто.".to_string())
            } else if day < today {
                Some("⌛ Это окошко уже пропущено.".to_string())
            } else {
                Some(format!("🔒 Это окошко откроется {} декабря.", day_date(day)))
            }
        } else if claimed.contains(&day) {
            Some("Сегодняшнее окошко уже открыто. Возвращайся завтра!".to_string())
        } else {
            None
        }
    } else {
        Some("🎄 Сейчас окошко открыть нельзя.".to_string())
    };

    if let Some(message) = message {
        let _ = bot
            .answer_callback_query(callback_id.to_string())
            .text(message)
            .show_alert(true)
            .await;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advent_runs_dec_24_to_dec_31_israel_time() {
        assert_eq!(current_day_index(event_start_ts() - 1), None);
        assert_eq!(current_day_index(event_start_ts()), Some(1));
        assert_eq!(current_day_index(event_end_ts() - 1), Some(8));
        assert_eq!(current_day_index(event_end_ts()), None);
        assert_eq!(day_date(1), 24);
        assert_eq!(day_date(8), 31);
    }

    #[test]
    fn advent_has_eight_rewards_and_grand_prize() {
        assert_eq!(REWARDS.len(), 8);
        assert!(REWARDS.iter().any(|r| r.coins > 0));
        assert!(REWARDS.iter().any(|r| r.snowflakes > 0));
        assert_eq!(GRAND_SNOWFLAKES, 100);
    }
}
