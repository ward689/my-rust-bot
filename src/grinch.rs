//! 🎄 «Операция „Гринч“» — новогодний ивент с банком сложных загадок.
//!
//! Окно ивента задано по времени Израиля (UTC+2, зимнее время):
//! 23 декабря 2026 00:00 — 1 января 2027 00:00 (то есть по 31 декабря 23:59:59).
//! В полночь 1 января 2027 запускается одноразовая новогодняя амнистия.

use crate::config::Config;
use crate::db::{AmnestyStats, Database, GrinchRiddleState, GrinchSolveResult};
use crate::logger;
use chrono::{FixedOffset, TimeZone, Timelike, Utc};
use serde::Deserialize;
use std::sync::LazyLock;
use std::time::Duration;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    ChatId, ChatPermissions, InlineKeyboardButton, InlineKeyboardMarkup, ParseMode, UserId,
};
use tokio::sync::Mutex;

pub const TOTAL_RIDDLES: usize = 360;
pub const RIDDLE_ROTATE_SECS: i64 = 4 * 60 * 60;
/// После правильного ответа новая загадка появляется не раньше чем через 2 часа.
pub const RIDDLE_SOLVE_COOLDOWN_SECS: i64 = 2 * 60 * 60;
pub const EVENT_TZ_OFFSET_SECS: i32 = 2 * 60 * 60;

static RIDDLE_POST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::const_new(()));

/// Сколько ещё ждать после последнего правильного ответа (0 — кулдауна нет).
pub fn solve_cooldown_remaining(now: i64, solved_at: i64) -> i64 {
    if solved_at <= 0 {
        return 0;
    }
    (solved_at + RIDDLE_SOLVE_COOLDOWN_SECS - now).max(0)
}

pub fn format_cooldown_remaining(seconds: i64) -> String {
    let minutes = ((seconds.max(0) + 59) / 60).max(1);
    if minutes >= 60 {
        let hours = minutes / 60;
        let rest = minutes % 60;
        if rest == 0 {
            format!("{} ч", hours)
        } else {
            format!("{} ч {} мин", hours, rest)
        }
    } else {
        format!("{} мин", minutes)
    }
}

/// Нужно ли планировщику пытаться выложить новую загадку (без учёта active).
pub fn is_riddle_due(now: i64, last_post: i64, solved_at: i64, quiet_hours: bool) -> bool {
    if quiet_hours {
        return false;
    }
    if solved_at > 0 {
        return solve_cooldown_remaining(now, solved_at) == 0;
    }
    last_post == 0 || now - last_post >= RIDDLE_ROTATE_SECS
}

#[derive(Clone, Debug, Deserialize)]
pub struct GrinchRiddle {
    pub id: u32,
    pub topic: String,
    pub level: u8,
    pub q: String,
    pub a: Vec<String>,
    pub hint: String,
}

static RIDDLES: LazyLock<Vec<GrinchRiddle>> = LazyLock::new(|| {
    let raw = include_str!("../assets/grinch_riddles.json");
    let parsed: Vec<GrinchRiddle> =
        serde_json::from_str(raw).expect("assets/grinch_riddles.json должен быть корректным JSON");
    parsed
});

pub fn all_riddles() -> &'static [GrinchRiddle] {
    &RIDDLES
}

/// ID загадок идут с единицы и совпадают с позицией в банке.
pub fn riddle(id: u32) -> Option<&'static GrinchRiddle> {
    let idx = (id as usize).checked_sub(1)?;
    RIDDLES.get(idx)
}

fn event_tz() -> FixedOffset {
    FixedOffset::east_opt(EVENT_TZ_OFFSET_SECS).expect("корректный часовой пояс UTC+2")
}

pub fn event_start_ts() -> i64 {
    event_tz()
        .with_ymd_and_hms(2026, 12, 23, 0, 0, 0)
        .single()
        .expect("корректная дата старта")
        .timestamp()
}

/// 1 января 2027 00:00 UTC+2 — окончание загадок и момент амнистии.
pub fn event_end_ts() -> i64 {
    event_tz()
        .with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
        .single()
        .expect("корректная дата финала")
        .timestamp()
}

pub fn local_time(now_ts: i64) -> chrono::DateTime<FixedOffset> {
    event_tz()
        .timestamp_opt(now_ts, 0)
        .single()
        .expect("корректная метка времени")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrinchPhase {
    Before,
    Running,
    Finished,
}

pub fn phase_at(now_ts: i64) -> GrinchPhase {
    if now_ts < event_start_ts() {
        GrinchPhase::Before
    } else if now_ts < event_end_ts() {
        GrinchPhase::Running
    } else {
        GrinchPhase::Finished
    }
}

pub fn is_running_at(now_ts: i64) -> bool {
    phase_at(now_ts) == GrinchPhase::Running
}

fn esc(input: &str) -> String {
    logger::html_escape(input)
}

fn format_countdown(seconds: i64) -> String {
    let total = seconds.max(0);
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let mins = (total % 3_600) / 60;
    if days > 0 {
        format!("{} дн. {} ч. {} мин.", days, hours, mins)
    } else {
        format!("{} ч. {} мин.", hours, mins)
    }
}

/// Уровень → (зимние баллы, коины).
pub fn reward_for(level: u8) -> (u32, i64) {
    match level {
        6 => (100, 1200),
        5 => (65, 650),
        4 => (50, 500),
        3 => (35, 300),
        2 => (20, 150),
        _ => (10, 75),
    }
}

fn level_badge(level: u8) -> &'static str {
    match level {
        6 => "🔥🔥🔥🔥🔥🔥 Абсолютный хардкор",
        5 => "🔥🔥🔥🔥🔥 Легендарный хардкор",
        4 => "🔥🔥🔥🔥 Очень сложная",
        3 => "🔥🔥🔥 Хардкор",
        2 => "🔥🔥 Очень сложная",
        _ => "🔥 Сложная",
    }
}

/// Приводит ответ к сравнению: нижний регистр, «ё» → «е», без пунктуации и лишних пробелов.
pub fn normalize_answer(input: &str) -> String {
    let lower = input.trim().to_lowercase().replace('ё', "е");
    let mut out = String::new();
    let mut last_was_space = true;
    for ch in lower.chars() {
        if ch.is_alphanumeric() || ch == '+' {
            out.push(ch);
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }
    out.trim().to_string()
}

fn prepare_guess(text: &str) -> String {
    let mut norm = normalize_answer(text);
    for prefix in [
        "правильный ответ ",
        "мой ответ ",
        "ответ ",
    ] {
        if let Some(rest) = norm.strip_prefix(prefix) {
            norm = rest.trim().to_string();
            break;
        }
    }
    if let Some(rest) = norm.strip_prefix("это ") {
        norm = rest.trim().to_string();
    }
    norm
}

/// Сверяет ответ игрока с любым из допустимых вариантов загадки.
pub fn check_answer(riddle_id: u32, text: &str) -> bool {
    let guess = prepare_guess(text);
    if guess.is_empty() || guess.chars().count() > 120 {
        return false;
    }
    let Some(riddle) = riddle(riddle_id) else {
        return false;
    };
    riddle
        .a
        .iter()
        .any(|answer| normalize_answer(answer) == guess)
}

fn grinch_cover() -> &'static str {
    "🎄✨ <b>ОПЕРАЦИЯ «ГРИНЧ»</b> ✨🎄\n\
     ━━━━━━━━━━━━━━━━━━━━━━\n\
             🎄   🎁   🎄\n\
          ❄️  НОВЫЙ ГОД  ❄️\n\
              под угрозой…\n\
     ━━━━━━━━━━━━━━━━━━━━━━"
}

fn grinch_lore() -> &'static str {
    "😈 <i>Гринч пробрался в чат перед самым праздником и унёс ёлку. Он уверен, что без неё Новый год не наступит.</i>\n\n\
     <i>Но он не учёл одного: здесь живут те, кто умеет разгадывать загадки. Каждый верный ответ возвращает празднику частичку волшебства. Слушай подсказки, отвечай первым — и помоги вернуть ёлку до полуночи.</i>"
}

pub fn render_announcement() -> String {
    format!(
        "{}\n\n{}\n\n\
         ╭ 📅 <b>Когда играем:</b> 23 декабря 00:00 — 31 декабря 23:59\n\
         ├ 🧩 <b>Как играть:</b> Гринч будет подкидывать загадки в чат. Первый, кто напишет правильный ответ, забирает награду.\n\
         ├ 🎁 <b>Награда:</b> от +10 ❄️ и +75 🪙 до +100 ❄️ и +1200 🪙 — зависит от сложности.\n\
         ├ 💡 <b>Подсказка:</b> нажми на кнопку под загадкой.\n\
         ╰ 📊 <b>Штаб и топ:</b> <code>/grinch</code>\n\n\
         <blockquote>🕊️ <b>1 января 2027, 00:00:</b> новогодняя амнистия — все варны и временные ограничения обнулятся. <b>Баны остаются в силе.</b></blockquote>\n\
         ❄️ <i>Время Израиля (UTC+2). Напиши свой ответ прямо в чат — удачи, спасатель Нового года!</i>",
        grinch_cover(),
        grinch_lore()
    )
}

fn render_riddle_message(riddle: &GrinchRiddle, points: u32, coins: i64) -> String {
    format!(
        "🎄❄️ <b>ОПЕРАЦИЯ «ГРИНЧ» · ЗАГАДКА #{}</b> ❄️🎄\n\
         ━━━━━━━━━━━━━━━━━━━\n\
         😈 <i>Гринч снова что-то спрятал! Разгадай — и праздник останется твоим.</i>\n\n\
         🏷 <b>Тема:</b> {}  ·  <b>Сложность:</b> {}\n\n\
         <blockquote>{}</blockquote>\n\n\
         🎁 <b>Награда:</b> +{} ❄️ и +{} 🪙\n\
         ✍️ <i>Пиши ответ в чат. Первый правильный ответ забирает всё!</i>",
        riddle.id,
        esc(&riddle.topic),
        level_badge(riddle.level),
        esc(&riddle.q),
        points,
        coins
    )
}

pub fn render_solved_message(
    user_html: &str,
    result: &GrinchSolveResult,
    riddle: Option<&GrinchRiddle>,
) -> String {
    let topic = riddle.map(|r| r.topic.as_str()).unwrap_or("Загадка");
    format!(
        "✅❄️ <b>ГРИНЧ ПОВЕРЖЕН!</b> ❄️✅\n\
         ━━━━━━━━━━━━━━━━━━━\n\
         🧩 <b>Загадка #{} · {}</b>\n\
         👤 <b>Победитель:</b> {}\n\
         💡 <b>Правильный ответ:</b> <code>{}</code>\n\n\
         🎁 <b>Награда:</b> +{} ❄️ и +{} 🪙\n\
         🏆 <b>Личных побед:</b> {}\n\n\
         🎄 <i>Праздник спасён ещё на один кусочек! Следующая загадка появится через {} ч.</i>",
        result.riddle_id,
        esc(topic),
        user_html,
        esc(&result.correct_answer),
        result.reward_points,
        result.reward_coins,
        result.player_solved,
        RIDDLE_SOLVE_COOLDOWN_SECS / 3600
    )
}

/// Текст, которым заменяется исходное сообщение с уже разгаданной загадкой.
pub fn render_solved_riddle_message(
    user_html: &str,
    result: &GrinchSolveResult,
    riddle: Option<&GrinchRiddle>,
) -> String {
    let topic = riddle.map(|r| r.topic.as_str()).unwrap_or("Загадка");
    format!(
        "✅ <b>ЗАГАДКА #{} РАЗГАДАНА!</b>\n\
         ━━━━━━━━━━━━━━━━━━━\n\
         🏆 <b>Победитель:</b> {}  ·  <i>{}</i>\n\
         💡 <b>Ответ:</b> <code>{}</code>\n\
         🎁 <b>Награда:</b> +{} ❄️ и +{} 🪙",
        result.riddle_id,
        user_html,
        esc(topic),
        esc(&result.correct_answer),
        result.reward_points,
        result.reward_coins
    )
}

pub fn hint_text(riddle_id: u32) -> Option<String> {
    let riddle = riddle(riddle_id)?;
    Some(format!("💡 Подсказка к загадке #{}:\n{}", riddle.id, riddle.hint))
}

/// Кладёт в чат следующую ещё не использованную загадку.
/// Возвращает `None`, если ивент не идёт, текущая загадка ещё свежа или отправка не удалась.
pub async fn post_next_riddle(bot: &Bot, db: &Database, chat_id: i64) -> Option<u32> {
    let _guard = RIDDLE_POST_LOCK.lock().await;
    let now = Utc::now().timestamp();
    if !is_running_at(now) {
        return None;
    }

    if let Some(active) = db.get_grinch_riddle(chat_id).await {
        if now - active.created_at < RIDDLE_ROTATE_SECS {
            return None;
        }
    }
    if solve_cooldown_remaining(now, db.get_grinch_solved_at(chat_id).await) > 0 {
        return None;
    }

    let riddle_id = db
        .allocate_grinch_riddle(chat_id, TOTAL_RIDDLES as u32)
        .await?;
    send_allocated_riddle(bot, db, chat_id, riddle_id, now, false).await
}

/// GOD MODE: выкладывает загадку немедленно, игнорируя расписание и кулдаун.
/// `level = Some(5)` / `Some(6)` выбирает только загадки нужной сложности.
pub async fn post_forced_riddle(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    level: Option<u8>,
) -> Option<u32> {
    let _guard = RIDDLE_POST_LOCK.lock().await;
    let now = Utc::now().timestamp();
    let riddle_id = match level {
        Some(level) => {
            let allowed: Vec<u32> = all_riddles()
                .iter()
                .filter(|riddle| riddle.level == level)
                .map(|riddle| riddle.id)
                .collect();
            db.allocate_grinch_riddle_from(chat_id, &allowed).await?
        }
        None => {
            db.allocate_grinch_riddle(chat_id, TOTAL_RIDDLES as u32)
                .await?
        }
    };
    send_allocated_riddle(bot, db, chat_id, riddle_id, now, true).await
}

async fn send_allocated_riddle(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    riddle_id: u32,
    now: i64,
    forced: bool,
) -> Option<u32> {
    let riddle = riddle(riddle_id)?;
    let (points, coins) = reward_for(riddle.level);

    let keyboard = InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "💡 Подсказка",
        format!("gr_hint_{}", riddle.id),
    )]]);

    match bot
        .send_message_auto(ChatId(chat_id), render_riddle_message(riddle, points, coins))
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await
    {
        Ok(sent) => {
            db.set_grinch_riddle(
                chat_id,
                GrinchRiddleState {
                    riddle_id: riddle.id,
                    created_at: now,
                    message_id: sent.id.0,
                    forced,
                },
                now,
            )
            .await;
            log::info!("Grinch: sent riddle #{} to chat {}", riddle.id, chat_id);
            Some(riddle.id)
        }
        Err(e) => {
            log::warn!("Grinch: failed to send riddle #{} to chat {}: {}", riddle.id, chat_id, e);
            None
        }
    }
}

fn render_leaderboard(top: &[(u64, u32, Option<String>, Option<String>)]) -> String {
    if top.is_empty() {
        return "<i>Пока никого. Стань первым охотником за праздником!</i>".to_string();
    }
    let mut out = String::new();
    for (idx, (uid, solved, username, first_name)) in top.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let medal = match idx {
            0 => "🥇",
            1 => "🥈",
            2 => "🥉",
            _ => "•",
        };
        let label = username
            .as_ref()
            .map(|u| format!("@{}", esc(u)))
            .or_else(|| first_name.as_ref().map(|f| esc(f)))
            .unwrap_or_else(|| format!("ID {}", uid));
        out.push_str(&format!("{} {} — <code>{} побед</code>", medal, label, solved));
    }
    out
}

/// Панель «Штаб Гринча» для команды /grinch (или /tree). Кнопок в сообщениях нет.
pub async fn render_panel(db: &Database, chat_id: i64, user_id: u64) -> String {
    let now = Utc::now().timestamp();
    let start = event_start_ts();
    let end = event_end_ts();
    let phase = phase_at(now);
    let active = db.get_grinch_riddle(chat_id).await;
    let user_solved = db.get_grinch_solved_count(user_id).await;
    let snow_title = db.get_snow_active_title(user_id).await;
    let snow_title_line = snow_title
        .as_deref()
        .and_then(crate::snowshop::title_label)
        .map(|label| format!("🎖 <b>Твой титул:</b> {}\n", esc(label)))
        .unwrap_or_default();
    let top = db.get_grinch_leaderboard(5).await;
    let amnesty_done = db.is_grinch_amnesty_done().await;

    let status_line = match phase {
        GrinchPhase::Before => format!(
            "⏳ <b>До старта:</b> {}",
            format_countdown(start - now)
        ),
        GrinchPhase::Running => format!(
            "🔥 <b>Ивент идёт!</b> До финала: <b>{}</b>",
            format_countdown(end - now)
        ),
        GrinchPhase::Finished => "🏁 <b>Ивент завершён. Гринч убрался восвояси!</b>".to_string(),
    };

    let mut out = format!(
        "{}\n\n{}\n\n\
         {}\n\
         📅 <b>Окно ивента:</b> 23–31 декабря · <i>время Израиля (UTC+2)</i>\n\
         🏆 <b>Твои победы:</b> <code>{}</code>\n\
         {}\n\
         <b>Топ охотников за праздником:</b>\n{}",
        grinch_cover(),
        grinch_lore(),
        status_line,
        user_solved,
        snow_title_line,
        render_leaderboard(&top)
    );

    if phase == GrinchPhase::Running {
        out.push_str("\n\n");
        match active.and_then(|a| riddle(a.riddle_id)) {
            Some(r) => out.push_str(&format!(
                "🧩 <b>Сейчас в игре загадка #{} · {}</b>\n<blockquote>{}</blockquote>\n\
                 <i>Ответ пиши прямо в чат. Подсказка — на кнопке под загадкой.</i>",
                r.id,
                level_badge(r.level),
                esc(&r.q)
            )),
            None => out.push_str(
                "🧩 <i>Активной загадки нет — нажми «Следующая загадка» или дождись новой публикации.</i>",
            ),
        }
    }

    out.push_str("\n\n");
    match phase {
        GrinchPhase::Before => {
            out.push_str("🕊️ <b>1 января 2027, 00:00:</b> новогодняя амнистия — все варны и временные ограничения обнулятся, баны останутся.");
        }
        GrinchPhase::Running => {
            out.push_str("🕊️ <b>1 января 2027, 00:00:</b> новогодняя амнистия — все варны и временные ограничения обнулятся. <b>Баны остаются в силе.</b>");
        }
        GrinchPhase::Finished => {
            if amnesty_done {
                out.push_str("🕊️ <b>Новогодняя амнистия 2027 проведена:</b> варны и временные ограничения обнулены. <b>Баны не затронуты.</b>");
            } else {
                out.push_str("🕊️ <i>Новогодняя амнистия готовится к запуску…</i>");
            }
        }
    }

    out
}

pub fn build_panel_keyboard(chat_id: i64, active_id: Option<u32>, running: bool) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    if running {
        if let Some(id) = active_id {
            rows.push(vec![InlineKeyboardButton::callback(
                "💡 Подсказка",
                format!("gr_hint_{}", id),
            )]);
        }
        rows.push(vec![InlineKeyboardButton::callback(
            "🧩 Следующая загадка",
            format!("gr_next_{}", chat_id),
        )]);
    }
    rows.push(vec![InlineKeyboardButton::callback(
        "❄️ Закрыть",
        "close_panel".to_string(),
    )]);
    InlineKeyboardMarkup::new(rows)
}

pub async fn send_panel(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    user_id: u64,
) -> Option<teloxide::types::Message> {
    let now = Utc::now().timestamp();
    let running = is_running_at(now);
    let text = render_panel(db, chat_id, user_id).await;
    let active_id = if running {
        db.get_grinch_riddle(chat_id).await.map(|a| a.riddle_id)
    } else {
        None
    };
    let keyboard = build_panel_keyboard(chat_id, active_id, running);
    bot.send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await
        .ok()
}

pub async fn send_announcement(bot: &Bot, db: &Database, chat_id: i64) -> bool {
    let keyboard = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback(
            "🧩 Получить первую загадку",
            format!("gr_next_{}", chat_id),
        ),
    ]]);
    match bot
        .send_message_auto(ChatId(chat_id), render_announcement())
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await
    {
        Ok(_) => {
            db.mark_grinch_announced(chat_id).await;
            true
        }
        Err(e) => {
            log::warn!("Grinch: failed to announce in chat {}: {}", chat_id, e);
            false
        }
    }
}

fn render_amnesty_message(
    stats: &AmnestyStats,
    unmuted: usize,
    top: &[(u64, u32, Option<String>, Option<String>)],
) -> String {
    format!(
        "🕊️✨ <b>НОВОГОДНЯЯ АМНИСТИЯ 2027</b> ✨🕊️\n\
         ━━━━━━━━━━━━━━━━━━━\n\
         🎄 <i>Гринч покинул чат, а вместе с ним — всё старые обиды и нарушения.</i>\n\n\
         🧹 <b>С чистого листа:</b>\n\
         • Варнов обнулено: <b>{}</b> (у {} пользователей)\n\
         • Временных ограничений снято: <b>{}</b> (муты, войс-баны, стикер-баны, клоун, режим вежливости)\n\
         • Мутов снято в Telegram: <b>{}</b>\n\n\
         ⚖️ <b>Важно:</b> баны остаются в силе — амнистия их не отменяет.\n\n\
         🏆 <b>Итоги «Операции Гринч»:</b>\n{}\n\n\
         🎆 <i>С Новым 2027 годом! Начинаем год с чистого листа.</i>",
        stats.warns_cleared,
        stats.warned_users_cleared,
        stats.restrictions_cleared,
        unmuted,
        render_leaderboard(top)
    )
}

async fn run_amnesty(bot: &Bot, db: &Database, cfg: &Config) {
    let chats = db.get_chats().await;
    let default_perms = ChatPermissions::SEND_MESSAGES
        | ChatPermissions::SEND_MEDIA_MESSAGES
        | ChatPermissions::SEND_OTHER_MESSAGES
        | ChatPermissions::ADD_WEB_PAGE_PREVIEWS;

    let mut unmuted = 0usize;
    for chat in &chats {
        let mutes = db.get_active_mutes(chat.id).await;
        for (uid, _name, _until) in mutes {
            match bot
                .restrict_chat_member(ChatId(chat.id), UserId(uid), default_perms)
                .await
            {
                Ok(_) => unmuted += 1,
                Err(e) => log::warn!(
                    "Grinch amnesty: failed to unmute {} in chat {}: {}",
                    uid,
                    chat.id,
                    e
                ),
            }
        }
    }

    let stats = db.grant_new_year_amnesty_2027().await;
    let top = db.get_grinch_leaderboard(5).await;
    let text = render_amnesty_message(&stats, unmuted, &top);

    for chat in &chats {
        if let Err(e) = bot
            .send_message_auto(ChatId(chat.id), text.clone())
            .parse_mode(ParseMode::Html)
            .await
        {
            log::warn!("Grinch amnesty: failed to notify chat {}: {}", chat.id, e);
        }
        tokio::time::sleep(Duration::from_millis(90)).await;
    }

    let log_channel = db.get_log_channel(cfg.log_channel_id).await;
    let log_text = format!(
        "🕊️✨ <b>НОВОГОДНЯЯ АМНИСТИЯ 2027 ПРОВЕДЕНА</b>\n\n\
         • Варнов обнулено: {}\n\
         • Затронуто пользователей: {}\n\
         • Временных ограничений снято: {}\n\
         • Мутов снято в Telegram: {}\n\
         • Баны: <b>остались в силе</b>\n\
         • Чатов обработано: {}",
        stats.warns_cleared,
        stats.warned_users_cleared,
        stats.restrictions_cleared,
        unmuted,
        chats.len()
    );
    let _ = logger::log_system_event(bot, log_channel, &log_text).await;
    log::info!(
        "Grinch amnesty 2027 complete: warns={}, restrictions={}, unmuted={}",
        stats.warns_cleared,
        stats.restrictions_cleared,
        unmuted
    );
}

/// Основной фоновый цикл ивента. Запускается из main.rs.
pub async fn run_scheduler(bot: Bot, db: Database, cfg: Config) {
    log::info!(
        "Grinch scheduler started: event {}..{} (UTC+2), riddle rotation {}s",
        event_start_ts(),
        event_end_ts(),
        RIDDLE_ROTATE_SECS
    );
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        interval.tick().await;
        let now = Utc::now().timestamp();

        if now >= event_end_ts() {
            if !db.is_grinch_amnesty_done().await {
                log::info!("Grinch: launching New Year amnesty 2027");
                run_amnesty(&bot, &db, &cfg).await;
            }
            continue;
        }

        if now < event_start_ts() {
            continue;
        }

        let local = local_time(now);
        let hour = local.hour();
        let chats = db.get_chats().await;

        for chat in chats {
            let announced = db.is_grinch_announced(chat.id).await;
            let announced = if announced {
                true
            } else {
                let ok = send_announcement(&bot, &db, chat.id).await;
                if ok {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
                ok
            };
            if !announced {
                continue;
            }

            let active = db.get_grinch_riddle(chat.id).await;
            let last_post = db.get_grinch_last_post_ts(chat.id).await;
            let active_is_fresh = active
                .as_ref()
                .map(|a| now - a.created_at < RIDDLE_ROTATE_SECS)
                .unwrap_or(false);
            let quiet_hours = !(9..=23).contains(&hour);
            let solved_at = db.get_grinch_solved_at(chat.id).await;
            let due = is_riddle_due(now, last_post, solved_at, quiet_hours);

            if !active_is_fresh && due {
                if let Some(riddle_id) = post_next_riddle(&bot, &db, chat.id).await {
                    log::info!(
                        "Grinch: next riddle #{} in chat {} (issued at local {:02}:{:02})",
                        riddle_id,
                        chat.id,
                        local.hour(),
                        local.minute()
                    );
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn bank_contains_360_unique_riddles_and_hard_tiers() {
        let all = all_riddles();
        assert_eq!(all.len(), 360);
        let mut ids = HashSet::new();
        let mut questions = HashSet::new();
        for (index, entry) in all.iter().enumerate() {
            assert_eq!(entry.id, index as u32 + 1, "ID должны идти подряд с 1");
            assert!(ids.insert(entry.id), "дубликат ID {}", entry.id);
            assert!(!entry.topic.trim().is_empty());
            assert!(!entry.q.trim().is_empty());
            assert!(!entry.a.is_empty());
            assert!(!entry.hint.trim().is_empty());
            assert!((1..=6).contains(&entry.level));
            assert!(
                questions.insert(normalize_answer(&entry.q)),
                "дубликат вопроса: {}",
                entry.id
            );
            assert_eq!(riddle(entry.id).map(|r| r.id), Some(entry.id));
        }
        assert_eq!(all.iter().filter(|r| r.level == 5).count(), 30);
        assert_eq!(all.iter().filter(|r| r.level == 6).count(), 30);
    }

    #[test]
    fn event_window_is_new_year_2027_israel_time() {
        let start = event_start_ts();
        let end = event_end_ts();
        assert_eq!(start, 1_797_976_800, "2026-12-23 00:00 UTC+2");
        assert_eq!(end, 1_798_754_400, "2027-01-01 00:00 UTC+2");
        assert_eq!(local_time(start).date_naive().to_string(), "2026-12-23");
        assert_eq!(local_time(end).date_naive().to_string(), "2027-01-01");
        assert_eq!(phase_at(start - 1), GrinchPhase::Before);
        assert_eq!(phase_at(start), GrinchPhase::Running);
        assert_eq!(phase_at(end - 1), GrinchPhase::Running);
        assert_eq!(phase_at(end), GrinchPhase::Finished);
        assert!(is_running_at(start));
        assert!(!is_running_at(end));
    }

    #[test]
    fn grinch_riddle_rotation_is_four_hours() {
        assert_eq!(RIDDLE_ROTATE_SECS, 4 * 60 * 60);
    }

    #[test]
    fn solved_riddle_has_two_hour_cooldown_even_if_old_post_was_overdue() {
        let solved_at = 10_000;
        assert_eq!(solve_cooldown_remaining(solved_at, solved_at), 7_200);
        assert_eq!(solve_cooldown_remaining(solved_at + 7_199, solved_at), 1);
        assert_eq!(solve_cooldown_remaining(solved_at + 7_200, solved_at), 0);
        assert!(!is_riddle_due(solved_at + 1, 0, solved_at, false));
        assert!(!is_riddle_due(solved_at + 7_199, 0, solved_at, false));
        assert!(is_riddle_due(solved_at + 7_200, 0, solved_at, false));
        assert!(!is_riddle_due(solved_at + 7_200, 0, solved_at, true));
        assert!(!is_riddle_due(100 + 14_399, 100, 0, false));
        assert!(is_riddle_due(100 + 14_400, 100, 0, false));
    }

    #[test]
    fn answer_normalization_and_variants() {
        assert_eq!(normalize_answer("  Ёлка!  "), "елка");
        assert!(check_answer(1, "90"));
        assert!(check_answer(1, "90 градусов."));
        assert!(check_answer(1, "Ответ: девяносто!"));
        assert!(check_answer(1, "Это 90"));
        assert!(!check_answer(1, "91"));
        assert!(!check_answer(1, ""));
        let all_ok = all_riddles().iter().all(|r| check_answer(r.id, &r.a[0]));
        assert!(all_ok, "каждый основной ответ должен приниматься");
    }

    #[test]
    fn cover_is_story_driven_without_riddle_count() {
        let announcement = render_announcement();
        assert!(announcement.contains("ОПЕРАЦИЯ «ГРИНЧ»"));
        assert!(!announcement.contains("300 загадок"));
        assert!(!announcement.contains("300+"));
    }

    #[test]
    fn rewards_grow_with_difficulty() {
        let (p1, c1) = reward_for(1);
        let (p2, c2) = reward_for(2);
        let (p3, c3) = reward_for(3);
        let (p4, c4) = reward_for(4);
        let (p5, c5) = reward_for(5);
        let (p6, c6) = reward_for(6);
        assert!(p1 < p2 && p2 < p3 && p3 < p4 && p4 < p5 && p5 < p6);
        assert!(c1 < c2 && c2 < c3 && c3 < c4 && c4 < c5 && c5 < c6);
        assert_eq!((p5, c5), (65, 650));
        assert_eq!((p6, c6), (100, 1200));
    }

    #[tokio::test]
    async fn forced_riddle_allocation_filters_by_level_and_cycles_the_pool() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "apex_grinch_hard_test_{}_{}.json",
            std::process::id(),
            nanos
        ));
        let path_str = path.to_string_lossy().to_string();
        let db = Database::load_or_create(&path_str, 1, None);
        let ids5: Vec<u32> = all_riddles()
            .iter()
            .filter(|r| r.level == 5)
            .map(|r| r.id)
            .collect();
        let ids6: Vec<u32> = all_riddles()
            .iter()
            .filter(|r| r.level == 6)
            .map(|r| r.id)
            .collect();
        assert_eq!(ids5.len(), 30);
        assert_eq!(ids6.len(), 30);

        let mut seen5 = HashSet::new();
        for _ in 0..30 {
            let id = db.allocate_grinch_riddle_from(-999, &ids5).await.unwrap();
            assert_eq!(riddle(id).unwrap().level, 5);
            assert!(seen5.insert(id), "загадка уровня 5 не должна повторяться до круга");
        }
        // 31-й вызов начинает новый круг, но по-прежнему не выходит за уровень 5.
        let again = db.allocate_grinch_riddle_from(-999, &ids5).await.unwrap();
        assert_eq!(riddle(again).unwrap().level, 5);
        let id6 = db.allocate_grinch_riddle_from(-999, &ids6).await.unwrap();
        assert_eq!(riddle(id6).unwrap().level, 6);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}.bak", path_str));
    }
}
