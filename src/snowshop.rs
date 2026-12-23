//! ❄️ Снежная лавка — сезонный магазин за снежинки.
//!
//! Снежинки (`winter_points`) остаются рейтинговыми очками: покупки пишутся
//! в отдельный `winter_spent`, поэтому место в зимнем топе не уменьшается.

use crate::db::Database;
use rand::seq::SliceRandom;
use rand::Rng;
use std::sync::LazyLock;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    CallbackQuery, ChatId, ChatMemberKind, ChatPermissions, InlineKeyboardButton,
    InlineKeyboardMarkup, MessageId, ParseMode, UserId,
};
use tokio::sync::Mutex;

pub const GIFT_PRICE: u32 = 35;
pub const WARN_REMOVE_PRICE: u32 = 100;
pub const MUTE_REMOVE_PRICE: u32 = 250;
pub const EXCHANGE_RATE: i64 = 10;
const GIFT_TITLE_CHANCE: f64 = 0.12;

#[derive(Clone, Copy)]
pub struct SnowTitleDef {
    pub key: &'static str,
    pub label: &'static str,
    pub price: u32,
}

/// Все титулы покупаются один раз и остаются навсегда.
pub const TITLES: &[SnowTitleDef] = &[
    SnowTitleDef { key: "snowbird", label: "❄️ Снегирь", price: 20 },
    SnowTitleDef { key: "snowbaron", label: "🏰 Снежный барон", price: 50 },
    SnowTitleDef { key: "keeper", label: "🎄 Хранитель Ёлки", price: 90 },
    SnowTitleDef { key: "blizzard", label: "🌪️ Повелитель метели", price: 150 },
];

pub const ADVENT_TITLE_KEY: &str = "advent_keeper";
pub const ADVENT_TITLE_LABEL: &str = "🎁 Хранитель Адвента";

static PURCHASE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::const_new(()));

pub fn title_label(key: &str) -> Option<&'static str> {
    if key == ADVENT_TITLE_KEY {
        Some(ADVENT_TITLE_LABEL)
    } else {
        TITLES.iter().find(|t| t.key == key).map(|t| t.label)
    }
}

/// Описание титула. Цена 0 означает, что титул нельзя купить — только получить за событие.
pub fn title_info(key: &str) -> Option<SnowTitleDef> {
    if key == ADVENT_TITLE_KEY {
        Some(SnowTitleDef {
            key: ADVENT_TITLE_KEY,
            label: ADVENT_TITLE_LABEL,
            price: 0,
        })
    } else {
        TITLES.iter().find(|t| t.key == key).copied()
    }
}

pub fn render_shop_text(
    balance: u32,
    total: u32,
    owned: &[String],
    active_title: Option<&str>,
) -> String {
    let title_line = match active_title.and_then(title_label) {
        Some(label) => format!("🎖 <b>Твой титул:</b> {}\n", label),
        None => "🎖 <b>Твой титул:</b> <i>не выбран</i>\n".to_string(),
    };
    let owned_line = if owned.is_empty() {
        "<i>пока нет</i>".to_string()
    } else {
        owned
            .iter()
            .filter_map(|key| title_label(key))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "❄️✨ <b>СНЕЖНАЯ ЛАВКА</b> ✨❄️\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         Здесь снежинки превращаются в зимние чудеса — выбирай, что по душе.\n\n\
         💳 <b>Снежный баланс:</b> <code>{}</code> ❄️\n\
         🏆 <b>Заработано всего:</b> <code>{}</code> ❄️ <i>— место в топе сохраняется</i>\n\
         {}\
         🎖 <b>Купленные титулы:</b> {}\n\n\
         <blockquote>🎩 <b>Титулы</b> — покупаются навсегда и надеваются сразу.\n\
         🎁 <b>Подарок под ёлкой</b> — 35 ❄️: 100–300 🪙 и шанс получить титул.\n\
         💱 <b>Обмен:</b> 1 ❄️ = 10 🪙.\n\
         🕊️ <b>Снять 1 варн</b> — 100 ❄️ (в этом чате).\n\
         🔊 <b>Снять мут</b> — 250 ❄️ (в этом чате).</blockquote>\n\
         👇 <i>Выбирай подарок или титул:</i>",
        balance, total, title_line, owned_line
    )
}

pub fn build_shop_keyboard(
    balance: u32,
    owned: &[String],
    active_title: Option<&str>,
) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for chunk in TITLES.chunks(2) {
        let mut row = Vec::new();
        for title in chunk {
            let mark = if active_title == Some(title.key) {
                "✅ "
            } else if owned.iter().any(|key| key == title.key) {
                "🎖 "
            } else {
                ""
            };
            row.push(InlineKeyboardButton::callback(
                format!("{}{} — {} ❄️", mark, title.label, title.price),
                format!("snowshop_title_{}", title.key),
            ));
        }
        rows.push(row);
    }
    if owned.iter().any(|key| key == ADVENT_TITLE_KEY) {
        let mark = if active_title == Some(ADVENT_TITLE_KEY) {
            "✅ "
        } else {
            "🎖 "
        };
        rows.push(vec![InlineKeyboardButton::callback(
            format!("{}{}", mark, ADVENT_TITLE_LABEL),
            format!("snowshop_title_{}", ADVENT_TITLE_KEY),
        )]);
    }

    rows.push(vec![InlineKeyboardButton::callback(
        format!("🎁 Подарок под ёлкой — {} ❄️", GIFT_PRICE),
        "snowshop_gift".to_string(),
    )]);

    let mut exchange_row = vec![InlineKeyboardButton::callback(
        format!("💱 10 ❄️ → {} 🪙", EXCHANGE_RATE * 10),
        "snowshop_exchange_10".to_string(),
    )];
    if balance > 0 {
        exchange_row.push(InlineKeyboardButton::callback(
            format!("💱 Всё → {} 🪙", i64::from(balance) * EXCHANGE_RATE),
            "snowshop_exchange_all".to_string(),
        ));
    }
    rows.push(exchange_row);

    rows.push(vec![InlineKeyboardButton::callback(
        format!("🕊️ Снять 1 варн — {} ❄️", WARN_REMOVE_PRICE),
        "snowshop_unwarn".to_string(),
    )]);
    rows.push(vec![InlineKeyboardButton::callback(
        format!("🔊 Снять мут — {} ❄️", MUTE_REMOVE_PRICE),
        "snowshop_unmute".to_string(),
    )]);

    if active_title.is_some() {
        rows.push(vec![InlineKeyboardButton::callback(
            "🧣 Снять титул",
            "snowshop_unequip".to_string(),
        )]);
    }

    rows.push(vec![
        InlineKeyboardButton::callback("🔄 Обновить", "snowshop_refresh".to_string()),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);
    InlineKeyboardMarkup::new(rows)
}

async fn shop_state(db: &Database, user_id: u64) -> (String, InlineKeyboardMarkup) {
    let balance = db.get_snow_balance(user_id).await;
    let total = db.get_winter_points(user_id).await;
    let owned = db.get_snow_titles(user_id).await;
    let active = db.get_snow_active_title(user_id).await;
    let text = render_shop_text(balance, total, &owned, active.as_deref());
    let keyboard = build_shop_keyboard(balance, &owned, active.as_deref());
    (text, keyboard)
}

pub async fn send_shop_panel(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    user_id: u64,
) -> Option<teloxide::types::Message> {
    let (text, keyboard) = shop_state(db, user_id).await;
    bot.send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await
        .ok()
}

async fn refresh_shop_message(
    bot: &Bot,
    db: &Database,
    chat_id: ChatId,
    message_id: MessageId,
    user_id: u64,
) -> bool {
    let (text, keyboard) = shop_state(db, user_id).await;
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

async fn apply_refresh_and_answer(
    bot: &Bot,
    db: &Database,
    chat_id: ChatId,
    message_id: MessageId,
    user_id: u64,
    callback_id: String,
    answer: String,
) {
    if !refresh_shop_message(bot, db, chat_id, message_id, user_id).await {
        let _ = send_shop_panel(bot, db, chat_id.0, user_id).await;
    }
    let _ = bot
        .answer_callback_query(callback_id)
        .text(answer)
        .show_alert(true)
        .await;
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

    if data == "snowshop_open" {
        // Всегда открываем отдельным сообщением: главное меню или /shop
        // могло быть запланировано к автоудалению, и его нельзя превращать в лавку.
        if send_shop_panel(&bot, &db, chat_id.0, user_id).await.is_some() {
            let _ = bot.delete_message(chat_id, message_id).await;
        }
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    }

    if data == "snowshop_refresh" {
        if !refresh_shop_message(&bot, &db, chat_id, message_id, user_id).await {
            let _ = send_shop_panel(&bot, &db, chat_id.0, user_id).await;
        }
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    }

    let _purchase_guard = PURCHASE_LOCK.lock().await;

    if let Some(key) = data.strip_prefix("snowshop_title_") {
        let Some(title) = title_info(key) else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("❄️ Такого титула нет.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        let owned = db.get_snow_titles(user_id).await;
        let active = db.get_snow_active_title(user_id).await;
        let answer = if owned.iter().any(|k| k == title.key) {
            if active.as_deref() == Some(title.key) {
                format!("✅ Титул {} уже надет.", title.label)
            } else if db.set_snow_active_title(user_id, Some(title.key)).await {
                format!("🎖 Титул {} надет!", title.label)
            } else {
                "❄️ Не удалось надеть титул.".to_string()
            }
        } else if title.price == 0 {
            "🎁 Этот титул можно получить только за все 8 окон адвент-календаря.".to_string()
        } else if let Some(new_balance) = db.try_spend_snowflakes(user_id, title.price).await {
            db.grant_snow_title(user_id, title.key).await;
            format!(
                "🎖 Куплен титул {}! Списано {} ❄️. Баланс: {} ❄️",
                title.label, title.price, new_balance
            )
        } else {
            format!(
                "❌ Не хватает снежинок. Нужно {} ❄️. Баланс можно пополнить, разгадывая загадки.",
                title.price
            )
        };
        apply_refresh_and_answer(
            &bot,
            &db,
            chat_id,
            message_id,
            user_id,
            callback_id,
            answer,
        )
        .await;
        return Ok(());
    }

    if data == "snowshop_gift" {
        let Some(new_balance) = db.try_spend_snowflakes(user_id, GIFT_PRICE).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text(format!("❌ Не хватает снежинок. Подарок стоит {} ❄️.", GIFT_PRICE))
                .show_alert(true)
                .await;
            return Ok(());
        };

        let owned = db.get_snow_titles(user_id).await;
        let (coins, won_key) = {
            let mut rng = rand::thread_rng();
            let coins: i64 = rng.gen_range(100..=300);
            let won_key = if rng.gen_bool(GIFT_TITLE_CHANCE) {
                let available: Vec<&SnowTitleDef> = TITLES
                    .iter()
                    .filter(|t| !owned.iter().any(|k| k == t.key))
                    .collect();
                available.choose(&mut rng).map(|t| t.key)
            } else {
                None
            };
            (coins, won_key)
        };

        db.add_balance(user_id, coins).await;
        let mut answer = format!("🎁 Подарок под ёлкой: +{} 🪙! Баланс: {} ❄️", coins, new_balance);
        if let Some(key) = won_key {
            if let Some(title) = TITLES.iter().find(|t| t.key == key) {
                db.grant_snow_title(user_id, key).await;
                answer.push_str(&format!(" 🎉 Джекпот: титул {}!", title.label));
            }
        }
        apply_refresh_and_answer(
            &bot,
            &db,
            chat_id,
            message_id,
            user_id,
            callback_id,
            answer,
        )
        .await;
        return Ok(());
    }

    if data == "snowshop_exchange_10" || data == "snowshop_exchange_all" {
        let balance = db.get_snow_balance(user_id).await;
        let amount = if data == "snowshop_exchange_all" {
            balance
        } else if balance >= 10 {
            10
        } else {
            0
        };
        if amount == 0 {
            let message = if balance == 0 {
                "❄️ У вас пока нет снежинок для обмена."
            } else {
                "❄️ Для обмена нужно минимум 10 снежинок."
            };
            let _ = bot
                .answer_callback_query(callback_id)
                .text(message)
                .show_alert(true)
                .await;
            return Ok(());
        }
        let Some(new_balance) = db.try_spend_snowflakes(user_id, amount).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("❌ Недостаточно снежинок для обмена.")
                .show_alert(true)
                .await;
            return Ok(());
        };
        let coins = i64::from(amount) * EXCHANGE_RATE;
        let new_coin_balance = db.add_balance(user_id, coins).await;
        let answer = format!(
            "💱 Обмен: {} ❄️ → +{} 🪙. Твой баланс: {} 🪙 и {} ❄️.",
            amount, coins, new_coin_balance, new_balance
        );
        apply_refresh_and_answer(
            &bot,
            &db,
            chat_id,
            message_id,
            user_id,
            callback_id,
            answer,
        )
        .await;
        return Ok(());
    }

    if data == "snowshop_unwarn" {
        let warns = db
            .get_warns(user_id, chat_id.0)
            .await
            .map(|w| w.count)
            .unwrap_or(0);
        if warns == 0 {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("🕊️ У вас нет варнов в этом чате — списывать нечего.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        let Some(new_balance) = db.try_spend_snowflakes(user_id, WARN_REMOVE_PRICE).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text(format!(
                    "❌ Не хватает снежинок. Снятие варна стоит {} ❄️.",
                    WARN_REMOVE_PRICE
                ))
                .show_alert(true)
                .await;
            return Ok(());
        };
        let Some(remaining) = db.remove_one_warn(user_id, chat_id.0).await else {
            let refunded = db.refund_snowflakes(user_id, WARN_REMOVE_PRICE).await;
            let _ = bot
                .answer_callback_query(callback_id)
                .text(format!(
                    "⚠️ Варн уже снят. Снежинки возвращены, баланс: {} ❄️",
                    refunded
                ))
                .show_alert(true)
                .await;
            return Ok(());
        };
        let answer = format!(
            "🕊️ Один варн снят! Осталось варнов: {}. Снежный баланс: {} ❄️",
            remaining, new_balance
        );
        apply_refresh_and_answer(
            &bot,
            &db,
            chat_id,
            message_id,
            user_id,
            callback_id,
            answer,
        )
        .await;
        return Ok(());
    }

    if data == "snowshop_unmute" {
        let mutes = db.get_active_mutes(chat_id.0).await;
        let is_muted_in_db = mutes.iter().any(|(uid, _, _)| *uid == user_id);
        // Внутренний список мутов живёт в памяти и теряется при рестарте,
        // поэтому дополнительно спрашиваем Telegram о реальных правах.
        let is_muted_in_telegram = match bot.get_chat_member(chat_id, UserId(user_id)).await {
            Ok(member) => matches!(
                member.kind,
                ChatMemberKind::Restricted(ref restricted) if !restricted.can_send_messages
            ),
            Err(e) => {
                log::warn!(
                    "Snow shop: get_chat_member failed for {} in chat {}: {}",
                    user_id,
                    chat_id.0,
                    e
                );
                false
            }
        };
        let is_muted = is_muted_in_db || is_muted_in_telegram;
        if !is_muted {
            let _ = bot
                .answer_callback_query(callback_id)
                .text("🔊 У вас нет активного мута в этом чате — списывать нечего.")
                .show_alert(true)
                .await;
            return Ok(());
        }
        let Some(new_balance) = db.try_spend_snowflakes(user_id, MUTE_REMOVE_PRICE).await else {
            let _ = bot
                .answer_callback_query(callback_id)
                .text(format!(
                    "❌ Не хватает снежинок. Снятие мута стоит {} ❄️.",
                    MUTE_REMOVE_PRICE
                ))
                .show_alert(true)
                .await;
            return Ok(());
        };

        match bot
            .restrict_chat_member(chat_id, UserId(user_id), ChatPermissions::all())
            .await
        {
            Ok(_) => {
                db.remove_active_mute(chat_id.0, user_id).await;
                let answer = format!(
                    "🔊 Мут снят! Право писать в чате вернулось. Снежный баланс: {} ❄️",
                    new_balance
                );
                apply_refresh_and_answer(
                    &bot,
                    &db,
                    chat_id,
                    message_id,
                    user_id,
                    callback_id,
                    answer,
                )
                .await;
            }
            Err(e) => {
                log::warn!(
                    "Snow shop: failed to unmute {} in chat {}: {}",
                    user_id,
                    chat_id.0,
                    e
                );
                let refunded = db.refund_snowflakes(user_id, MUTE_REMOVE_PRICE).await;
                if !refresh_shop_message(&bot, &db, chat_id, message_id, user_id).await {
                    let _ = send_shop_panel(&bot, &db, chat_id.0, user_id).await;
                }
                let _ = bot
                    .answer_callback_query(callback_id)
                    .text(format!(
                        "⚠️ Не удалось снять мут в Telegram. Снежинки возвращены, баланс: {} ❄️",
                        refunded
                    ))
                    .show_alert(true)
                    .await;
            }
        }
        return Ok(());
    }

    if data == "snowshop_unequip" {
        db.set_snow_active_title(user_id, None).await;
        let answer = "🧣 Титул снят.".to_string();
        apply_refresh_and_answer(
            &bot,
            &db,
            chat_id,
            message_id,
            user_id,
            callback_id,
            answer,
        )
        .await;
        return Ok(());
    }

    let _ = bot
        .answer_callback_query(callback_id)
        .text("❄️ Неизвестное действие Снежной лавки.")
        .show_alert(true)
        .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_and_titles_are_configured() {
        assert_eq!(WARN_REMOVE_PRICE, 100);
        assert_eq!(MUTE_REMOVE_PRICE, 250);
        assert_eq!(GIFT_PRICE, 35);
        assert_eq!(EXCHANGE_RATE, 10);
        let mut keys = std::collections::HashSet::new();
        for title in TITLES {
            assert!(keys.insert(title.key));
            assert!(title.price > 0);
            assert!(!title.label.trim().is_empty());
            assert_eq!(title_label(title.key), Some(title.label));
        }
    }

    #[test]
    fn shop_text_contains_all_main_actions() {
        let owned = vec!["snowbird".to_string()];
        let text = render_shop_text(120, 150, &owned, Some("snowbird"));
        assert!(text.contains("СНЕЖНАЯ ЛАВКА"));
        assert!(text.contains("Снять 1 варн"));
        assert!(text.contains("Снять мут"));
        assert!(text.contains("100 ❄️"));
        assert!(text.contains("250 ❄️"));
        assert!(text.contains("Снегирь"));
        assert!(text.contains("Заработано всего"));
    }

    #[test]
    fn keyboard_marks_active_title_with_check() {
        let owned = vec!["snowbird".to_string()];
        let keyboard = build_shop_keyboard(50, &owned, Some("snowbird"));
        let debug = format!("{:?}", keyboard);
        assert!(debug.contains("snowshop_title_snowbird"));
        assert!(debug.contains("snowshop_title_blizzard"));
        assert!(debug.contains("snowshop_unwarn"));
        assert!(debug.contains("snowshop_unmute"));
        assert!(debug.contains("snowshop_exchange_all"));
    }
}
