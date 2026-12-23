//! 🎰 Apex Casino 2.0: лобби, слоты 3×3 и общий Crash-раунд на чат.
//!
//! Валюта ставки — коины или снежинки (выбор пользователя для слотов;
//! в Crash можно выбрать валюту каждой ставки кнопкой).
//! 2% каждой ставки (с округлением вверх до целого) уходят владельцу Apex.

use crate::config::COIN_GRANT_OWNER_ID;
use crate::db::{CrashBet, CrashRound, Database};
use chrono::Utc;
use rand::rngs::OsRng;
use rand::Rng;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    CallbackQuery, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, MessageId, ParseMode,
};
use tokio::sync::Mutex as AsyncMutex;

static GAME_LOCK: LazyLock<AsyncMutex<()>> = LazyLock::new(|| AsyncMutex::const_new(()));
static SPIN_BUSY: LazyLock<std::sync::Mutex<HashSet<(i64, u64)>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

const CRASH_BETTING_MS: i64 = 12_000;
const CRASH_MAX_MULTIPLIER: f64 = 100.0;
const CRASH_GROWTH_PER_SEC: f64 = 0.16;
const CRASH_FINISH_KEEP_MS: i64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Currency {
    Coins,
    Snowflakes,
}

impl Currency {
    fn from_key(key: &str) -> Option<Self> {
        match key {
            "coins" => Some(Self::Coins),
            "snowflakes" => Some(Self::Snowflakes),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Coins => "coins",
            Self::Snowflakes => "snowflakes",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Coins => "Коины",
            Self::Snowflakes => "Снежинки",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Coins => "🪙",
            Self::Snowflakes => "❄️",
        }
    }

    fn min_bet(self) -> i64 {
        match self {
            Self::Coins => 10,
            Self::Snowflakes => 1,
        }
    }

    fn max_bet(self) -> i64 {
        match self {
            Self::Coins => 5_000,
            Self::Snowflakes => 100,
        }
    }

    fn presets(self) -> [i64; 5] {
        match self {
            Self::Coins => [10, 50, 100, 500, 1_000],
            Self::Snowflakes => [1, 2, 5, 10, 25],
        }
    }

    fn invalid_balance_message(self) -> &'static str {
        match self {
            Self::Coins => "❌ Недостаточно коинов для такой ставки.",
            Self::Snowflakes => "❌ Недостаточно снежинок для такой ставки.",
        }
    }
}

async fn current_currency(db: &Database, user_id: u64) -> Currency {
    Currency::from_key(&db.get_casino_currency(user_id).await).unwrap_or(Currency::Coins)
}

/// 2% ставки, округлённые вверх до целой единицы (минимум 1).
fn house_fee(amount: i64) -> i64 {
    if amount <= 0 {
        0
    } else {
        ((amount.saturating_mul(2) + 99) / 100).max(1)
    }
}

/// Списывает ставку и сразу зачисляет 2% владельцу. Возвращает новый баланс игрока.
async fn take_bet(
    db: &Database,
    user_id: u64,
    currency: Currency,
    amount: i64,
) -> Result<i64, String> {
    if amount <= 0 {
        return Err("❌ Ставка должна быть больше нуля.".to_string());
    }
    let fee = house_fee(amount);
    match currency {
        Currency::Coins => {
            if !db.deduct_coins(user_id, amount).await {
                return Err(Currency::Coins.invalid_balance_message().to_string());
            }
            db.add_balance(COIN_GRANT_OWNER_ID, fee).await;
            Ok(db.get_balance(user_id).await)
        }
        Currency::Snowflakes => {
            let amount_u32 = u32::try_from(amount)
                .map_err(|_| "❌ Слишком большая ставка снежинками.".to_string())?;
            if db.try_spend_snowflakes(user_id, amount_u32).await.is_none() {
                return Err(Currency::Snowflakes.invalid_balance_message().to_string());
            }
            db.add_winter_points(COIN_GRANT_OWNER_ID, fee as u32).await;
            Ok(db.get_snow_balance(user_id).await as i64)
        }
    }
}

async fn credit_payout(db: &Database, user_id: u64, currency: Currency, amount: i64) {
    if amount <= 0 {
        return;
    }
    match currency {
        Currency::Coins => {
            db.add_balance(user_id, amount).await;
        }
        Currency::Snowflakes => {
            db.add_winter_points(user_id, amount as u32).await;
        }
    }
}

struct SpinGuard {
    chat_id: i64,
    user_id: u64,
}

impl Drop for SpinGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = SPIN_BUSY.lock() {
            set.remove(&(self.chat_id, self.user_id));
        }
    }
}

fn try_spin_guard(chat_id: i64, user_id: u64) -> Option<SpinGuard> {
    let mut set = SPIN_BUSY.lock().ok()?;
    if !set.insert((chat_id, user_id)) {
        return None;
    }
    Some(SpinGuard { chat_id, user_id })
}

struct SlotSymbol {
    emoji: &'static str,
    weight: u32,
    payout: i64,
}

const SLOT_SYMBOLS: [SlotSymbol; 5] = [
    SlotSymbol { emoji: "🍒", weight: 300, payout: 2 },
    SlotSymbol { emoji: "🍋", weight: 250, payout: 3 },
    SlotSymbol { emoji: "🔔", weight: 200, payout: 4 },
    SlotSymbol { emoji: "💎", weight: 150, payout: 9 },
    SlotSymbol { emoji: "7️⃣", weight: 100, payout: 27 },
];
const SLOT_LINES: [[usize; 3]; 5] = [
    [0, 1, 2],
    [3, 4, 5],
    [6, 7, 8],
    [0, 4, 8],
    [2, 4, 6],
];
const SLOT_LINE_NAMES: [&str; 5] = ["верх", "центр", "низ", "диагональ ↘", "диагональ ↙"];

fn random_slot_grid() -> [u8; 9] {
    let mut rng = OsRng;
    let mut grid = [0u8; 9];
    for cell in grid.iter_mut() {
        let roll: u32 = rng.gen_range(1..=1000);
        let mut cumulative = 0u32;
        let mut picked = 0usize;
        for (idx, symbol) in SLOT_SYMBOLS.iter().enumerate() {
            cumulative += symbol.weight;
            if roll <= cumulative {
                picked = idx;
                break;
            }
        }
        *cell = picked as u8;
    }
    grid
}

fn render_slot_grid(grid: &[u8; 9]) -> String {
    let emoji = |idx: usize| SLOT_SYMBOLS[idx].emoji;
    format!(
        "{} {} {}\n{} {} {}\n{} {} {}",
        emoji(grid[0] as usize), emoji(grid[1] as usize), emoji(grid[2] as usize),
        emoji(grid[3] as usize), emoji(grid[4] as usize), emoji(grid[5] as usize),
        emoji(grid[6] as usize), emoji(grid[7] as usize), emoji(grid[8] as usize),
    )
}

/// Возвращает сумму множителей по всем выигрышным линиям и их описание.
fn evaluate_slot_grid(grid: &[u8; 9]) -> (i64, Vec<String>) {
    let mut total_multiplier = 0i64;
    let mut wins = Vec::new();
    for (line_idx, line) in SLOT_LINES.iter().enumerate() {
        let first = grid[line[0]];
        if first == grid[line[1]] && first == grid[line[2]] {
            let symbol = &SLOT_SYMBOLS[first as usize];
            total_multiplier += symbol.payout;
            wins.push(format!(
                "{}: {} ×{}",
                SLOT_LINE_NAMES[line_idx], symbol.emoji, symbol.payout
            ));
        }
    }
    (total_multiplier, wins)
}

fn slots_view(db_currency: Currency, coins: i64, snowflakes: i64) -> (String, InlineKeyboardMarkup) {
    let balance = match db_currency {
        Currency::Coins => format!("{} 🪙", coins),
        Currency::Snowflakes => format!("{} ❄️", snowflakes),
    };
    let text = format!(
        "🎰 <b>APEX SLOTS 3×3</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         💱 <b>Валюта:</b> {} {}\n\
         💰 <b>Баланс:</b> {}\n\
         🎲 <b>Линии:</b> 3 ряда + 2 диагонали · RTP ≈95%\n\n\
         <b>Выплаты за 3 одинаковых:</b>\n\
         🍒 ×2 · 🍋 ×3 · 🔔 ×4 · 💎 ×9 · 7️⃣ ×27\n\n\
         <i>Ставка списывается сразу. Выигрыш начисляется за каждую линию.</i>",
        db_currency.symbol(),
        db_currency.label(),
        balance
    );
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    let presets = db_currency.presets();
    for chunk in presets.chunks(3) {
        rows.push(
            chunk
                .iter()
                .map(|amount| {
                    InlineKeyboardButton::callback(
                        format!("{} {}", amount, db_currency.symbol()),
                        format!("casino_slots_spin_{}_{}", db_currency.key(), amount),
                    )
                })
                .collect(),
        );
    }
    rows.push(vec![
        InlineKeyboardButton::callback(
            format!("💰 Всё (до {})", db_currency.max_bet()),
            format!("casino_slots_spin_{}_all", db_currency.key()),
        ),
        InlineKeyboardButton::callback(
            "🔁 Сменить валюту",
            "casino_toggle_currency".to_string(),
        ),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback("🏠 В лобби", "casino_lobby".to_string()),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel_0".to_string()),
    ]);
    (text, InlineKeyboardMarkup::new(rows))
}

async fn lobby_view(db: &Database, user_id: u64) -> (String, InlineKeyboardMarkup) {
    let coins = db.get_balance(user_id).await;
    let snowflakes = db.get_snow_balance(user_id).await;
    let currency = current_currency(db, user_id).await;
    let text = format!(
        "🎰 <b>APEX CASINO 2.0</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         💰 <b>Коины:</b> <code>{}</code> 🪙\n\
         ❄️ <b>Снежинки:</b> <code>{}</code> ❄️\n\n\
         💱 <b>Валюта для слотов:</b> {} {}\n\
         💸 <b>2%</b> каждой ставки (мин. 1) уходят владельцу Apex.\n\n\
         🎮 <b>Игры:</b> Слоты 3×3 · Crash на весь чат\n\
         <i>Быстрая рулетка на коинах: /casino 50</i>",
        coins,
        snowflakes,
        currency.symbol(),
        currency.label()
    );
    let keyboard = InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🎰 Слоты 3×3", "casino_slots".to_string()),
            InlineKeyboardButton::callback("🚀 Crash", "casino_crash".to_string()),
        ],
        vec![InlineKeyboardButton::callback(
            format!("💱 Валюта: {} {}", currency.symbol(), currency.label()),
            "casino_toggle_currency".to_string(),
        )],
        vec![
            InlineKeyboardButton::callback("🔄 Обновить", "casino_lobby".to_string()),
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel_0".to_string()),
        ],
    ]);
    (text, keyboard)
}

pub async fn open_lobby(
    bot: &Bot,
    db: &Database,
    chat_id: i64,
    user_id: u64,
) -> ResponseResult<()> {
    let (text, keyboard) = lobby_view(db, user_id).await;
    bot.send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .disable_notification(true)
        .await?;
    Ok(())
}

async fn handle_slots_spin(
    bot: &Bot,
    _q: &CallbackQuery,
    db: &Database,
    callback_id: String,
    chat_id: i64,
    message_id: MessageId,
    user_id: u64,
    currency_key: &str,
    amount_arg: &str,
) -> ResponseResult<()> {
    let Some(mut guard) = try_spin_guard(chat_id, user_id) else {
        let _ = bot
            .answer_callback_query(callback_id)
            .text("⏳ Барабаны уже крутятся — подожди секунду.")
            .show_alert(true)
            .await;
        return Ok(());
    };
    let _ = &mut guard;
    let Some(currency) = Currency::from_key(currency_key) else {
        let _ = bot.answer_callback_query(callback_id).text("⚠️ Неизвестная валюта.").show_alert(true).await;
        return Ok(());
    };
    if current_currency(db, user_id).await != currency {
        let _ = bot
            .answer_callback_query(callback_id)
            .text("💱 Валюта изменилась — открой слоты заново.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    let balance = match currency {
        Currency::Coins => db.get_balance(user_id).await,
        Currency::Snowflakes => db.get_snow_balance(user_id).await as i64,
    };
    let amount = if amount_arg == "all" {
        balance.min(currency.max_bet())
    } else {
        amount_arg.parse::<i64>().unwrap_or(0)
    };
    if amount < currency.min_bet() || amount > currency.max_bet() || amount > balance {
        let _ = bot
            .answer_callback_query(callback_id)
            .text(format!(
                "❌ Ставка от {} до {}, и не больше баланса ({} {}).",
                currency.min_bet(),
                currency.max_bet(),
                balance,
                currency.symbol()
            ))
            .show_alert(true)
            .await;
        return Ok(());
    }

    let _game = GAME_LOCK.lock().await;
    let balance_after = match take_bet(db, user_id, currency, amount).await {
        Ok(balance) => balance,
        Err(message) => {
            drop(_game);
            let _ = bot
                .answer_callback_query(callback_id)
                .text(message)
                .show_alert(true)
                .await;
            return Ok(());
        }
    };
    drop(_game);

    let _ = bot
        .answer_callback_query(callback_id)
        .text("🎰 Крутим барабаны...")
        .await;

    let final_grid = random_slot_grid();
    let (multiplier, wins) = evaluate_slot_grid(&final_grid);
    let payout = amount.saturating_mul(multiplier);

    let first_grid = random_slot_grid();
    let spinning_text = format!(
        "🎰 <b>APEX SLOTS 3×3</b>\n\n<blockquote>{}</blockquote>\n\n<i>Барабаны крутятся...</i>",
        render_slot_grid(&first_grid)
    );
    let _ = bot
        .edit_message_text(ChatId(chat_id), message_id, spinning_text)
        .parse_mode(ParseMode::Html)
        .reply_markup(InlineKeyboardMarkup::default())
        .await;

    tokio::time::sleep(Duration::from_millis(420)).await;

    if payout > 0 {
        credit_payout(db, user_id, currency, payout).await;
    }
    let new_balance = match currency {
        Currency::Coins => db.get_balance(user_id).await,
        Currency::Snowflakes => db.get_snow_balance(user_id).await as i64,
    };

    let result_line = if payout > 0 {
        format!(
            "🏆 <b>Выигрыш: +{} {} · ×{}</b>\n{}",
            payout,
            currency.symbol(),
            multiplier,
            crate::handlers::group::html_escape(&wins.join(" · "))
        )
    } else {
        "💀 <b>Не повезло — выигрышных линий нет.</b>".to_string()
    };
    let result_text = format!(
        "🎰 <b>APEX SLOTS 3×3</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         <blockquote>{}</blockquote>\n\n\
         <b>Ставка:</b> {} {}\n\
         {}\n\
         💰 <b>Баланс:</b> {} {}",
        render_slot_grid(&final_grid),
        amount,
        currency.symbol(),
        result_line,
        new_balance,
        currency.symbol()
    );
    let result_kb = InlineKeyboardMarkup::new(vec![
        vec![InlineKeyboardButton::callback(
            "🔁 Играть снова",
            "casino_slots".to_string(),
        )],
        vec![
            InlineKeyboardButton::callback("🏠 В лобби", "casino_lobby".to_string()),
            InlineKeyboardButton::callback("🚀 Crash", "casino_crash".to_string()),
        ],
    ]);
    let _ = bot
        .edit_message_text(ChatId(chat_id), message_id, result_text)
        .parse_mode(ParseMode::Html)
        .reply_markup(result_kb)
        .await;
    let _ = &balance_after;
    Ok(())
}

// ───────────────────────────── CRASH ─────────────────────────────

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Crash-точка: распределение P(C ≥ m) ≈ 0.98/m, с потолком 100×.
fn generate_crash_multiplier() -> f64 {
    let mut rng = OsRng;
    let u: f64 = rng.gen::<f64>();
    let raw = 0.98 / (1.0 - u).max(1e-12);
    let capped = raw.min(CRASH_MAX_MULTIPLIER);
    ((capped * 100.0).floor() / 100.0).max(1.0)
}

fn crash_multiplier_now(round: &CrashRound, now: i64) -> f64 {
    let started = round.running_started_at_ms.unwrap_or(now);
    let elapsed_secs = ((now - started).max(0) as f64) / 1000.0;
    (CRASH_GROWTH_PER_SEC * elapsed_secs).exp()
}

fn crash_display_multiplier(round: &CrashRound, now: i64) -> f64 {
    ((crash_multiplier_now(round, now) * 100.0).floor() / 100.0).max(1.0)
}

fn bet_display_name(bet: &CrashBet) -> String {
    let raw = bet
        .username
        .as_ref()
        .map(|u| format!("@{}", u))
        .unwrap_or_else(|| bet.user_name.clone());
    crate::handlers::group::html_escape(&raw)
}

fn currency_for_bet(bet: &CrashBet) -> Currency {
    Currency::from_key(&bet.currency).unwrap_or(Currency::Coins)
}

fn build_crash_panel(round: &CrashRound, now: i64) -> (String, InlineKeyboardMarkup) {
    let mut sorted: Vec<&CrashBet> = round.bets.values().collect();
    sorted.sort_by_key(|b| b.user_id);
    let mut text = String::new();
    match round.phase.as_str() {
        "betting" => {
            let seconds = ((round.betting_ends_at_ms - now + 999) / 1000).max(0);
            text.push_str("🚀 <b>APEX CRASH</b>\n━━━━━━━━━━━━━━━━━━━━\n\n");
            text.push_str(&format!(
                "🟢 <b>СТАВКИ ОТКРЫТЫ</b>\n⏳ До старта: <b>{} сек.</b>\n💣 Ракета может упасть в любой момент.\n\n",
                seconds
            ));
            if sorted.is_empty() {
                text.push_str("<i>Пока никто не поставил — будь первым!</i>\n\n");
            } else {
                text.push_str(&format!("👥 <b>Игроки ({}):</b>\n", sorted.len()));
                for bet in sorted.iter().take(10) {
                    text.push_str(&format!(
                        "• {} — <code>{}</code> {}\n",
                        bet_display_name(bet),
                        bet.amount,
                        currency_for_bet(bet).symbol()
                    ));
                }
                if sorted.len() > 10 {
                    text.push_str("… и ещё игроки\n");
                }
                text.push('\n');
            }
            text.push_str(
                "<i>Нажми сумму — ставка спишется сразу. Одна ставка на игрока.</i>\n\n\
                 💸 2% каждой ставки уходит владельцу Apex.",
            );
            let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
            rows.push(
                [10, 50, 100, 500]
                    .iter()
                    .map(|amount| {
                        InlineKeyboardButton::callback(
                            format!("🪙 {}", amount),
                            format!("casino_crash_join_{}_coins_{}", round.id, amount),
                        )
                    })
                    .collect(),
            );
            rows.push(
                [1, 5, 10, 25]
                    .iter()
                    .map(|amount| {
                        InlineKeyboardButton::callback(
                            format!("❄️ {}", amount),
                            format!("casino_crash_join_{}_snowflakes_{}", round.id, amount),
                        )
                    })
                    .collect(),
            );
            (text, InlineKeyboardMarkup::new(rows))
        }
        "running" => {
            let multiplier = crash_display_multiplier(round, now);
            let mut active_count = 0usize;
            let mut cashed_count = 0usize;
            for bet in &sorted {
                if bet.cashout_multiplier.is_some() {
                    cashed_count += 1;
                } else {
                    active_count += 1;
                }
            }
            text.push_str("🚀 <b>APEX CRASH</b>\n━━━━━━━━━━━━━━━━━━━━\n\n");
            text.push_str(&format!(
                "🔥 <b>РАКЕТА ЛЕТИТ</b>\n💥 Множитель: <b>×{:.2}</b>\n👥 В игре: {} · 💰 Забрали: {}\n\n",
                multiplier, active_count, cashed_count
            ));
            for bet in sorted.iter().take(10) {
                if let Some(cashed) = bet.cashout_multiplier {
                    text.push_str(&format!(
                        "✅ {} — забрал ×{:.2} · +{} {}\n",
                        bet_display_name(bet),
                        cashed,
                        bet.payout.unwrap_or(0),
                        currency_for_bet(bet).symbol()
                    ));
                } else {
                    text.push_str(&format!(
                        "• {} — {} {} · в игре\n",
                        bet_display_name(bet),
                        bet.amount,
                        currency_for_bet(bet).symbol()
                    ));
                }
            }
            if sorted.len() > 10 {
                text.push_str("… и ещё игроки\n");
            }
            text.push_str("\n<i>Жми «Забрать» до падения ракеты.</i>");
            let kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback(
                    format!("💰 Забрать ×{:.2}", multiplier),
                    format!("casino_crash_cashout_{}", round.id),
                ),
            ]]);
            (text, kb)
        }
        _ => {
            let crash_value = round.crash_multiplier;
            let winners: Vec<&CrashBet> = sorted
                .iter()
                .copied()
                .filter(|b| b.cashout_multiplier.is_some())
                .collect();
            let losers = sorted.len().saturating_sub(winners.len());
            text.push_str("💥 <b>РАКЕТА УПАЛА</b>\n━━━━━━━━━━━━━━━━━━━━\n\n");
            text.push_str(&format!(
                "Множитель падения: <b>×{:.2}</b>\n\n",
                crash_value
            ));
            if winners.is_empty() {
                text.push_str("<i>Никто не успел забрать — ставки сгорели.</i>\n");
            } else {
                text.push_str("🟢 <b>Успели забрать:</b>\n");
                for bet in winners.iter().take(10) {
                    text.push_str(&format!(
                        "✅ {} — ×{:.2} → <b>+{} {}</b>\n",
                        bet_display_name(bet),
                        bet.cashout_multiplier.unwrap_or(0.0),
                        bet.payout.unwrap_or(0),
                        currency_for_bet(bet).symbol()
                    ));
                }
            }
            if losers > 0 {
                text.push_str(&format!("\n💀 Не успели забрать: <b>{}</b>\n", losers));
            }
            let kb = InlineKeyboardMarkup::new(vec![
                vec![InlineKeyboardButton::callback(
                    "🚀 Новый раунд",
                    "casino_crash".to_string(),
                )],
                vec![
                    InlineKeyboardButton::callback("🏠 В лобби", "casino_lobby".to_string()),
                    InlineKeyboardButton::callback("🎰 Слоты", "casino_slots".to_string()),
                ],
            ]);
            (text, kb)
        }
    }
}

async fn edit_crash_panel(bot: &Bot, round: &CrashRound, now: i64) {
    let (text, kb) = build_crash_panel(round, now);
    if let Err(e) = bot
        .edit_message_text(ChatId(round.chat_id), MessageId(round.panel_message_id), text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await
    {
        let low = e.to_string().to_lowercase();
        if !low.contains("not modified") {
            log::debug!("Crash panel edit failed in {}: {}", round.chat_id, e);
        }
    }
}

pub async fn run_scheduler(bot: Bot, db: Database) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_shown: HashMap<i64, String> = HashMap::new();
    loop {
        interval.tick().await;
        let now = now_ms();
        for mut round in db.get_crash_rounds().await {
            match round.phase.as_str() {
                "betting" if now >= round.betting_ends_at_ms => {
                    let _game = GAME_LOCK.lock().await;
                    let Some(mut current) = db.get_crash_round(round.chat_id).await else {
                        continue;
                    };
                    if current.id != round.id || current.phase != "betting" {
                        continue;
                    }
                    current.phase = "running".to_string();
                    current.running_started_at_ms = Some(now);
                    db.save_crash_round(current.clone()).await;
                    drop(_game);
                    round = current;
                }
                "running" => {
                    if crash_multiplier_now(&round, now) >= round.crash_multiplier {
                        let _game = GAME_LOCK.lock().await;
                        let Some(mut current) = db.get_crash_round(round.chat_id).await else {
                            continue;
                        };
                        if current.id != round.id || current.phase != "running" {
                            continue;
                        }
                        current.phase = "finished".to_string();
                        current.finished_at_ms = Some(now);
                        db.save_crash_round(current.clone()).await;
                        drop(_game);
                        round = current;
                    }
                }
                _ => {}
            }

            if round.phase == "finished" {
                if let Some(finished) = round.finished_at_ms {
                    if now - finished > CRASH_FINISH_KEEP_MS {
                        db.remove_crash_round(round.chat_id, &round.id).await;
                        last_shown.remove(&round.chat_id);
                        continue;
                    }
                }
            }

            let (text, _kb) = build_crash_panel(&round, now);
            let need_edit = last_shown
                .get(&round.chat_id)
                .map(|previous| previous != &text)
                .unwrap_or(true);
            if need_edit {
                edit_crash_panel(&bot, &round, now).await;
                last_shown.insert(round.chat_id, text);
            }
        }
    }
}

async fn handle_crash_open(
    bot: &Bot,
    _q: &CallbackQuery,
    db: &Database,
    callback_id: String,
    chat_id: i64,
    message_id: MessageId,
    user_id: u64,
) -> ResponseResult<()> {
    let _game = GAME_LOCK.lock().await;
    if let Some(active) = db.get_crash_round(chat_id).await {
        if active.phase != "finished" {
            drop(_game);
            let _ = bot
                .answer_callback_query(callback_id)
                .text("🚀 Раунд уже идёт — жми ставку или «Забрать» в его сообщении.")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }
    let now = now_ms();
    let round_id = format!(
        "{}{:05}",
        now,
        rand::random::<u16>() as u32 % 100_000
    );
    let round = CrashRound {
        id: round_id,
        chat_id,
        panel_message_id: message_id.0,
        phase: "betting".to_string(),
        created_at_ms: now,
        betting_ends_at_ms: now + CRASH_BETTING_MS,
        running_started_at_ms: None,
        crash_multiplier: generate_crash_multiplier(),
        finished_at_ms: None,
        bets: HashMap::new(),
    };
    db.save_crash_round(round.clone()).await;
    drop(_game);
    edit_crash_panel(bot, &round, now).await;
    log::info!("Crash round {} started in chat {} by {}", round.id, chat_id, user_id);
    let _ = bot
        .answer_callback_query(callback_id)
        .text("🚀 Ставки открыты на 12 секунд!")
        .await;
    Ok(())
}

async fn handle_crash_join(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    callback_id: String,
    chat_id: i64,
    user_id: u64,
    round_id: &str,
    currency_key: &str,
    amount_arg: &str,
) -> ResponseResult<()> {
    let Some(currency) = Currency::from_key(currency_key) else {
        let _ = bot.answer_callback_query(callback_id).text("⚠️ Неизвестная валюта.").show_alert(true).await;
        return Ok(());
    };
    let amount = amount_arg.parse::<i64>().unwrap_or(0);
    if ![10, 50, 100, 500].contains(&amount) && currency == Currency::Coins
        || !matches!(amount, 1 | 5 | 10 | 25) && currency == Currency::Snowflakes
    {
        let _ = bot.answer_callback_query(callback_id).text("⚠️ Недоступная ставка.").show_alert(true).await;
        return Ok(());
    }
    let _game = GAME_LOCK.lock().await;
    let Some(mut round) = db.get_crash_round(chat_id).await else {
        drop(_game);
        let _ = bot.answer_callback_query(callback_id).text("⚠️ Раунд уже завершён.").show_alert(true).await;
        return Ok(());
    };
    let now = now_ms();
    if round.id != round_id || round.phase != "betting" || now >= round.betting_ends_at_ms {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("⏳ Ставки в этом раунде уже закрыты.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    if round.bets.contains_key(&user_id) {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("У тебя уже есть ставка в этом раунде.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    if let Err(message) = take_bet(db, user_id, currency, amount).await {
        drop(_game);
        let _ = bot.answer_callback_query(callback_id).text(message).show_alert(true).await;
        return Ok(());
    }
    round.bets.insert(
        user_id,
        CrashBet {
            user_id,
            user_name: q.from.first_name.clone(),
            username: q.from.username.clone(),
            currency: currency.key().to_string(),
            amount,
            cashout_multiplier: None,
            payout: None,
        },
    );
    db.save_crash_round(round.clone()).await;
    drop(_game);
    edit_crash_panel(bot, &round, now).await;
    let _ = bot
        .answer_callback_query(callback_id)
        .text(format!("✅ Ставка принята: {} {}", amount, currency.symbol()))
        .await;
    Ok(())
}

async fn handle_crash_cashout(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    callback_id: String,
    chat_id: i64,
    user_id: u64,
    round_id: &str,
) -> ResponseResult<()> {
    let _game = GAME_LOCK.lock().await;
    let Some(mut round) = db.get_crash_round(chat_id).await else {
        drop(_game);
        let _ = bot.answer_callback_query(callback_id).text("⚠️ Раунд уже завершён.").show_alert(true).await;
        return Ok(());
    };
    if round.id != round_id || round.phase != "running" {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("⚠️ Раунд ещё не начался или уже завершён.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    let Some(bet) = round.bets.get(&user_id).cloned() else {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("У тебя нет ставки в этом раунде.")
            .show_alert(true)
            .await;
        return Ok(());
    };
    if bet.cashout_multiplier.is_some() {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("Ты уже забрал выигрыш в этом раунде.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    let now = now_ms();
    if crash_multiplier_now(&round, now) >= round.crash_multiplier {
        drop(_game);
        let _ = bot
            .answer_callback_query(callback_id)
            .text("💥 Ракета уже упала — ставка сгорела.")
            .show_alert(true)
            .await;
        return Ok(());
    }
    let multiplier = crash_display_multiplier(&round, now);
    let payout = ((bet.amount as f64) * multiplier).floor() as i64;
    let currency = currency_for_bet(&bet);
    if let Some(entry) = round.bets.get_mut(&user_id) {
        entry.cashout_multiplier = Some(multiplier);
        entry.payout = Some(payout);
    }
    db.save_crash_round(round.clone()).await;
    credit_payout(db, user_id, currency, payout).await;
    drop(_game);
    edit_crash_panel(bot, &round, now).await;
    let _ = bot
        .answer_callback_query(callback_id)
        .text(format!(
            "💰 Забрал ×{:.2} → +{} {}",
            multiplier,
            payout,
            currency.symbol()
        ))
        .await;
    let _ = q;
    Ok(())
}

pub async fn handle_callback(
    bot: Bot,
    q: CallbackQuery,
    db: Database,
    _cfg: crate::config::Config,
    data: String,
) -> ResponseResult<()> {
    let callback_id = q.id.clone();
    let user_id = q.from.id.0;
    let Some(message) = q.message.as_ref() else {
        let _ = bot.answer_callback_query(callback_id).await;
        return Ok(());
    };
    let chat_id = message.chat().id.0;
    let message_id = message.id();

    match data.as_str() {
        "casino_lobby" => {
            let (text, kb) = lobby_view(&db, user_id).await;
            let _ = bot
                .edit_message_text(ChatId(chat_id), message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            let _ = bot.answer_callback_query(callback_id).await;
            return Ok(());
        }
        "casino_toggle_currency" => {
            db.toggle_casino_currency(user_id).await;
            let (text, kb) = lobby_view(&db, user_id).await;
            let _ = bot
                .edit_message_text(ChatId(chat_id), message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            let _ = bot.answer_callback_query(callback_id).await;
            return Ok(());
        }
        "casino_slots" => {
            let currency = current_currency(&db, user_id).await;
            let (coins, snowflakes) = (
                db.get_balance(user_id).await,
                db.get_snow_balance(user_id).await as i64,
            );
            let (text, kb) = slots_view(currency, coins, snowflakes);
            let _ = bot
                .edit_message_text(ChatId(chat_id), message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            let _ = bot.answer_callback_query(callback_id).await;
            return Ok(());
        }
        "casino_crash" => {
            return handle_crash_open(
                &bot, &q, &db, callback_id, chat_id, message_id, user_id,
            )
            .await;
        }
        _ => {}
    }

    if let Some(rest) = data.strip_prefix("casino_slots_spin_") {
        if let Some((currency_key, amount_arg)) = rest.split_once('_') {
            return handle_slots_spin(
                &bot,
                &q,
                &db,
                callback_id,
                chat_id,
                message_id,
                user_id,
                currency_key,
                amount_arg,
            )
            .await;
        }
    }

    if let Some(rest) = data.strip_prefix("casino_crash_join_") {
        let mut parts = rest.splitn(3, '_');
        let (Some(round_id), Some(currency_key), Some(amount_arg)) =
            (parts.next(), parts.next(), parts.next())
        else {
            let _ = bot.answer_callback_query(callback_id).await;
            return Ok(());
        };
        return handle_crash_join(
            &bot,
            &q,
            &db,
            callback_id,
            chat_id,
            user_id,
            round_id,
            currency_key,
            amount_arg,
        )
        .await;
    }

    if let Some(round_id) = data.strip_prefix("casino_crash_cashout_") {
        return handle_crash_cashout(
            &bot,
            &q,
            &db,
            callback_id,
            chat_id,
            user_id,
            round_id,
        )
        .await;
    }

    let _ = bot.answer_callback_query(callback_id).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casino_fee_is_two_percent_rounded_up_with_minimum_one() {
        assert_eq!(house_fee(0), 0);
        assert_eq!(house_fee(1), 1);
        assert_eq!(house_fee(50), 1);
        assert_eq!(house_fee(100), 2);
        assert_eq!(house_fee(1_000), 20);
        assert_eq!(house_fee(5_000), 100);
    }

    #[test]
    fn slots_symbol_weights_sum_to_1000_and_rtp_is_near_95_percent() {
        assert_eq!(SLOT_SYMBOLS.iter().map(|s| s.weight).sum::<u32>(), 1_000);
        let per_line: f64 = SLOT_SYMBOLS
            .iter()
            .map(|s| {
                let p = s.weight as f64 / 1_000.0;
                p.powi(3) * s.payout as f64
            })
            .sum();
        let rtp = per_line * SLOT_LINES.len() as f64;
        assert!((0.94..=0.96).contains(&rtp), "unexpected slot RTP: {}", rtp);
    }

    #[test]
    fn slot_lines_find_three_in_a_row_and_diagonal() {
        let grid = [0u8, 0, 0, 1, 2, 3, 4, 1, 2];
        let (mult, wins) = evaluate_slot_grid(&grid);
        assert_eq!(mult, SLOT_SYMBOLS[0].payout);
        assert!(wins.iter().any(|w| w.contains("верх")));
    }

    #[test]
    fn crash_multiplier_is_bounded() {
        for _ in 0..1_000 {
            let multiplier = generate_crash_multiplier();
            assert!((1.0..=CRASH_MAX_MULTIPLIER).contains(&multiplier));
        }
    }

    #[test]
    fn crash_growth_starts_at_one_and_doubles_near_expected_time() {
        let round = CrashRound {
            id: "1".to_string(),
            chat_id: 1,
            panel_message_id: 1,
            phase: "running".to_string(),
            created_at_ms: 0,
            betting_ends_at_ms: 0,
            running_started_at_ms: Some(1_000),
            crash_multiplier: 10.0,
            finished_at_ms: None,
            bets: HashMap::new(),
        };
        assert!((crash_multiplier_now(&round, 1_000) - 1.0).abs() < 0.001);
        let at_two_x_ms = 1_000 + ((2.0_f64.ln() / CRASH_GROWTH_PER_SEC) * 1_000.0) as i64;
        assert!((crash_multiplier_now(&round, at_two_x_ms) - 2.0).abs() < 0.02);
    }
}
