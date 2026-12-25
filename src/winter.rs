//! ❄️ Зимние события Деда Мороза: внезапные рейды и загадки.
//!
//! Используется и плановым декабрьским шедулером, и кнопками GOD MODE
//! (принудительный вызов загадки/рейда в любое время).

use crate::auto_delete::AutoDeleteSendExt;
use crate::db::{ActiveSantaRiddle, Database};
use chrono::Utc;
use rand::Rng;
use teloxide::prelude::*;
use teloxide::types::{ChatId, InlineKeyboardButton, InlineKeyboardMarkup, ParseMode};

pub const RIDDLES: &[(&str, &[&str])] = &[
    ("Зимой и летом одним цветом?", &["елка", "ёлка", "ель", "сосна"]),
    ("Без рук, без ног, а рисовать умеет на стекле?", &["мороз"]),
    ("Белая морковка зимой растёт?", &["сосулька"]),
    ("Что за звёздочки сквозные на пальто и на платке?", &["снежинка", "снежинки"]),
    ("Кто под Новый год приносит подарки под ёлку?", &["дед мороз", "санта"]),
    ("Какой фрукт пахнет Новым годом больше всего?", &["мандарин", "мандарины"]),
    ("Искрящийся напиток под бой курантов?", &["шампанское"]),
    ("Морковка вместо носа, ведро на голове — кто это?", &["снеговик"]),
    ("Двенадцать раз бьют в полночь 31 декабря — что это?", &["куранты", "часы"]),
    ("Разноцветные огоньки на новогодней ёлке?", &["гирлянда", "гирлянды"]),
    ("Внучка Деда Мороза?", &["снегурочка"]),
    ("С неба падают зимой и кружатся над землёй?", &["снег", "снежинки"]),
    ("Главный зимний салат на новогоднем столе?", &["оливье"]),
    ("Хлопает громко и осыпает конфетти — что это?", &["хлопушка"]),
];

pub const TOASTS: &[&str] = &[
    "Пусть в новом году баны обходят стороной, а в кошельке звенят коины!",
    "Поднимаем бокалы за адекватный чат, топовый актив и ноль токсичности!",
    "С наступающим! Желаем тёплой компании, удачи и жирных дропов!",
    "За друзей в чате, крепкий вайб и только хорошие новости в новом году!",
];

/// Плановый рейд: общий seed с временем и id чата, как в декабрьском шедулере.
pub async fn post_raid(bot: &Bot, db: &Database, chat_id: i64, now_ts: i64) -> bool {
    let seed = (now_ts as u64).wrapping_add(chat_id.unsigned_abs());
    post_raid_with_index(bot, db, chat_id, now_ts, (seed as usize) % TOASTS.len()).await
}

pub async fn post_raid_with_index(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    now_ts: i64,
    toast_index: usize,
) -> bool {
    let gift_id = format!("{}_{}", chat_id.unsigned_abs(), now_ts);
    db.create_santa_gift(gift_id.clone(), chat_id, 75, 10, 5).await;
    let toast = TOASTS[toast_index % TOASTS.len()];
    let text = format!(
        "🎅 <b>ВНЕЗАПНЫЙ РЕЙД ДЕДА МОРОЗА!</b> 🌲\n\
        ───────────────────────\n\
        🥂 <i>{}</i>\n\n\
        🎁 <b>Дроп подарков:</b> первые <b>5</b> участников получат <code>+75 🪙</code> и <code>+10 ❄️</code>!",
        toast
    );
    let kb = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "🎁 Забрать подарок",
        format!("santa_gift_{}", gift_id),
    )]]);
    match bot
        .send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await
    {
        Ok(_) => true,
        Err(e) => {
            log::warn!("Santa raid send failed in chat {}: {}", chat_id, e);
            false
        }
    }
}

/// Плановая загадка: seed выбирает вопрос из банка.
pub async fn post_riddle(bot: &Bot, db: &Database, chat_id: i64, now_ts: i64) -> bool {
    let seed = (now_ts as u64).wrapping_add(chat_id.unsigned_abs());
    post_riddle_with_index(bot, db, chat_id, now_ts, (seed as usize) % RIDDLES.len()).await
}

/// GOD MODE: новая случайная загадка, не повторяющая текущую (если возможно).
pub async fn post_random_riddle(bot: &Bot, db: &Database, chat_id: i64) -> bool {
    let current = db
        .get_active_santa_riddle(chat_id)
        .await
        .map(|riddle| riddle.question);
    let mut index = rand::thread_rng().gen_range(0..RIDDLES.len());
    if current.as_deref() == Some(RIDDLES[index].0) {
        index = (index + 1) % RIDDLES.len();
    }
    post_riddle_with_index(bot, db, chat_id, Utc::now().timestamp(), index).await
}

pub async fn post_riddle_with_index(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    now_ts: i64,
    riddle_index: usize,
) -> bool {
    let (q, ans) = RIDDLES[riddle_index % RIDDLES.len()];
    let text = format!(
        "🎅 <b>ЗАГАДКА ДЕДА МОРОЗА</b> ❓\n\
        ───────────────────────\n\
        ❄️ <i>{}</i>\n\n\
        🏆 Первый, кто напишет правильный ответ в чат, получит <code>+15 ❄️</code> и <code>+100 🪙</code>!",
        q
    );
    match bot
        .send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .await
    {
        Ok(sent) => {
            let riddle = ActiveSantaRiddle {
                question: q.to_string(),
                answers: ans.iter().map(|s| s.to_string()).collect(),
                reward_points: 15,
                reward_coins: 100,
                created_at: now_ts,
                message_id: sent.id.0,
            };
            db.set_active_santa_riddle(chat_id, riddle).await;
            true
        }
        Err(e) => {
            log::warn!("Santa riddle send failed in chat {}: {}", chat_id, e);
            false
        }
    }
}
