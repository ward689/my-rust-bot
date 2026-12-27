//! 🎪 Apex Market — безопасная продажа зимних титулов за коины.
//!
//! Бот выступает гарантом сделки: лот хранится в состоянии бота, а при покупке
//! коины и титул переходят атомарно под одной блокировкой состояния.
//! Продаются только титулы из Снежной лавки (`snowshop::TITLES`); событийный
//! `advent_keeper` в торгах не участвует.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::{AppData, Database, MarketListing, PendingAction};
use crate::logger::html_escape;
use crate::snowshop::{self, SnowTitleDef};
use chrono::Utc;
use std::collections::HashMap;
use teloxide::prelude::*;
use teloxide::types::{
    CallbackQuery, Chat, ChatId, InlineKeyboardButton, InlineKeyboardMarkup, Message, MessageId,
    ParseMode, User,
};

/// Минимальная цена лота в коинах.
pub const MIN_PRICE: i64 = 1;
/// Максимальная цена лота в коинах.
pub const MAX_PRICE: i64 = 1_000_000;
/// Комиссия рынка в процентах (удерживается с продавца при покупке).
pub const FEE_PERCENT: i64 = 10;
const MAX_LISTINGS_SHOWN: usize = 10;
const ANSWER_MAX_CHARS: usize = 195;

// ─────────────────────────── Чистая логика ───────────────────────────

/// Комиссия рынка: 10% от цены, округление вверх, минимум 1 коин.
/// Для неположительной цены возвращает 0 — такие лоты не создаются.
pub fn calculate_fee(price: i64) -> i64 {
    if price <= 0 {
        return 0;
    }
    let mut fee = price / FEE_PERCENT;
    if price % FEE_PERCENT != 0 {
        fee += 1;
    }
    fee.max(1)
}

/// Сколько получит продавец после удержания комиссии. Никогда не отрицательно.
pub fn seller_payout(price: i64) -> i64 {
    if price <= 0 {
        return 0;
    }
    price.saturating_sub(calculate_fee(price)).max(0)
}

/// Титул можно продавать, только если он продаётся в Снежной лавке.
/// Событийный `advent_keeper` (price == 0) и неизвестные ключи — нельзя.
pub fn is_tradeable_title(key: &str) -> bool {
    snowshop::title_info(key)
        .map(|title| title.price > 0)
        .unwrap_or(false)
}

/// Допустимая цена лота: целое число от 1 до 1 000 000 коинов.
pub fn is_valid_price(price: i64) -> bool {
    (MIN_PRICE..=MAX_PRICE).contains(&price)
}

/// Строгий разбор цены из сообщения пользователя: только цифры, без знаков,
/// пробелов внутри и дробей. Возвращает `None`, если число вне диапазона.
fn parse_price(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<i64>().ok().filter(|price| is_valid_price(*price))
}

fn is_cancel_text(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "отмена" | "отменить" | "cancel" | "/cancel"
    )
}

/// 1 000 000 → «1 000 000». Используется в текстах и алертах.
fn format_coins(amount: i64) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    if amount < 0 {
        format!("-{}", out)
    } else {
        out
    }
}

/// Краткое название титула для plain-text ответов (алертов).
fn title_text(key: &str) -> String {
    snowshop::title_label(key)
        .map(|label| label.to_string())
        .unwrap_or_else(|| key.to_string())
}

/// Название титула для HTML-сообщений; неизвестный ключ экранируется.
fn title_text_html(key: &str) -> String {
    snowshop::title_label(key)
        .map(|label| label.to_string())
        .unwrap_or_else(|| html_escape(key))
}

/// Как показывать продавца: @username, если он есть, иначе отображаемое имя.
fn seller_display(username: Option<&str>, display_name: &str) -> String {
    let uname = username
        .map(|u| u.trim().trim_start_matches('@'))
        .unwrap_or("");
    if !uname.is_empty() {
        format!("@{}", uname)
    } else {
        let name = display_name.trim();
        if name.is_empty() {
            "участник".to_string()
        } else {
            name.to_string()
        }
    }
}

fn user_display_name(user: &User) -> String {
    let first = user.first_name.trim();
    let last = user.last_name.as_deref().map(str::trim).unwrap_or("");
    match (first.is_empty(), last.is_empty()) {
        (false, false) => format!("{} {}", first, last),
        (false, true) => first.to_string(),
        (true, false) => last.to_string(),
        (true, true) => format!("ID {}", user.id.0),
    }
}

/// Имя пользователя для plain-text алертов.
fn user_choice_display(user: &User) -> String {
    seller_display(user.username.as_deref(), &user_display_name(user))
}

/// Контекст панели: id группы либо 0 для лички (только для отображения/лота).
fn panel_context_chat(chat: &Chat) -> i64 {
    if chat.is_private() {
        0
    } else {
        chat.id.0
    }
}

fn owns_title(data: &AppData, user_id: u64, title_key: &str) -> bool {
    data.snow_titles
        .get(&user_id)
        .map(|owned| owned.iter().any(|key| key == title_key))
        .unwrap_or(false)
}

/// Титулы пользователя, которые можно выставить: купленные в лавке и ещё
/// не выставленные им на продажу. Порядок — как в Снежной лавке.
fn sellable_titles(
    owned: &[String],
    listings: &HashMap<String, MarketListing>,
    seller_id: u64,
) -> Vec<SnowTitleDef> {
    snowshop::TITLES
        .iter()
        .copied()
        .filter(|title| title.price > 0)
        .filter(|title| owned.iter().any(|key| key == title.key))
        .filter(|title| {
            !listings
                .values()
                .any(|listing| listing.seller_id == seller_id && listing.title_key == title.key)
        })
        .collect()
}

/// Новый callback-safe id лота: только цифры, без подчёркиваний.
/// `now_ms` — миллисекунды UTC; при коллизии добавляется счётчик попыток.
fn next_listing_id(data: &AppData, now_ms: i64) -> String {
    let base = now_ms.max(0);
    let mut attempt: u64 = 0;
    loop {
        let id = format!("{}{}", base, attempt);
        if !data.market_listings.contains_key(&id) {
            return id;
        }
        attempt = attempt.saturating_add(1);
    }
}

fn is_listing_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_digit())
}

fn is_callback_title_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn parse_i64_strict(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()
}

/// Разбор callback data Apex Market. Все id лотов — только цифры.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MarketCallback {
    Buy(String),
    Sell(i64),
    SellPick { chat_id: i64, title_key: String },
    Mine(i64),
    Cancel(String),
    Refresh(i64),
    Back(i64),
    Unknown,
}

fn parse_market_callback(data: &str) -> MarketCallback {
    // sell_pick проверяем раньше sell, иначе он будет принят за Sell.
    if let Some(rest) = data.strip_prefix("market_sell_pick_") {
        // chat_id — всегда первый сегмент (без подчёркиваний), всё остальное —
        // ключ титула (может содержать подчёркивания, например advent_keeper).
        if let Some((chat_s, title_key)) = rest.split_once('_') {
            if let Some(chat_id) = parse_i64_strict(chat_s) {
                if is_callback_title_key(title_key) {
                    return MarketCallback::SellPick {
                        chat_id,
                        title_key: title_key.to_string(),
                    };
                }
            }
        }
        return MarketCallback::Unknown;
    }
    if let Some(rest) = data.strip_prefix("market_buy_") {
        return if is_listing_id(rest) {
            MarketCallback::Buy(rest.to_string())
        } else {
            MarketCallback::Unknown
        };
    }
    if let Some(rest) = data.strip_prefix("market_cancel_") {
        return if is_listing_id(rest) {
            MarketCallback::Cancel(rest.to_string())
        } else {
            MarketCallback::Unknown
        };
    }
    if let Some(rest) = data.strip_prefix("market_sell_") {
        return parse_i64_strict(rest)
            .map(MarketCallback::Sell)
            .unwrap_or(MarketCallback::Unknown);
    }
    if let Some(rest) = data.strip_prefix("market_mine_") {
        return parse_i64_strict(rest)
            .map(MarketCallback::Mine)
            .unwrap_or(MarketCallback::Unknown);
    }
    if let Some(rest) = data.strip_prefix("market_refresh_") {
        return parse_i64_strict(rest)
            .map(MarketCallback::Refresh)
            .unwrap_or(MarketCallback::Unknown);
    }
    if let Some(rest) = data.strip_prefix("market_back_") {
        return parse_i64_strict(rest)
            .map(MarketCallback::Back)
            .unwrap_or(MarketCallback::Unknown);
    }
    MarketCallback::Unknown
}

/// Ошибки атомарных операций рынка. Тексты — для ответа пользователю.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MarketError {
    ListingNotFound,
    OwnListing,
    AlreadyOwned,
    SellerNoLongerOwns,
    InsufficientFunds { balance: i64, price: i64 },
    InvalidListing,
    NotYourListing,
    TitleNotTradeable,
    TitleNotOwned,
    AlreadyListed,
    InvalidPrice,
}

impl MarketError {
    fn user_message(&self) -> String {
        match self {
            Self::ListingNotFound => {
                "❌ Лот не найден — возможно, его уже купили или сняли с продажи.".to_string()
            }
            Self::OwnListing => "❌ Нельзя купить собственный лот.".to_string(),
            Self::AlreadyOwned => {
                "❌ У тебя уже есть этот титул — повторно купить его нельзя.".to_string()
            }
            Self::SellerNoLongerOwns => {
                "❌ У продавца больше нет этого титула. Лот недействителен.".to_string()
            }
            Self::InsufficientFunds { balance, price } => format!(
                "❌ Не хватает коинов: нужно {} 🪙, а на балансе {} 🪙.",
                format_coins(*price),
                format_coins(*balance)
            ),
            Self::InvalidListing => "❌ Лот повреждён или больше не продаётся.".to_string(),
            Self::NotYourListing => {
                "❌ Это не твой лот — снять его может только продавец.".to_string()
            }
            Self::TitleNotTradeable => {
                "❌ Этот титул нельзя продавать: в Снежной лавке он не продаётся.".to_string()
            }
            Self::TitleNotOwned => "❌ У тебя нет этого титула.".to_string(),
            Self::AlreadyListed => {
                "❌ Этот титул уже выставлен на продажу — сначала сними старый лот.".to_string()
            }
            Self::InvalidPrice => format!(
                "❌ Цена должна быть целым числом от {} до {} коинов.",
                format_coins(MIN_PRICE),
                format_coins(MAX_PRICE)
            ),
        }
    }
}

/// Результат успешной покупки — для подтверждения в callback-алерте.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BuyOutcome {
    title_key: String,
    price: i64,
    fee: i64,
    seller_payout: i64,
    seller_display: String,
}

/// Атомарная покупка: все проверки и изменения выполняются под одной
/// блокировкой состояния. При любой ошибке состояние не меняется.
fn execute_buy(
    data: &mut AppData,
    listing_id: &str,
    buyer_id: u64,
) -> Result<BuyOutcome, MarketError> {
    let listing = data
        .market_listings
        .get(listing_id)
        .cloned()
        .ok_or(MarketError::ListingNotFound)?;

    if !is_tradeable_title(&listing.title_key) || !is_valid_price(listing.price) {
        return Err(MarketError::InvalidListing);
    }
    if listing.seller_id == buyer_id {
        return Err(MarketError::OwnListing);
    }
    if owns_title(data, buyer_id, &listing.title_key) {
        return Err(MarketError::AlreadyOwned);
    }
    if !owns_title(data, listing.seller_id, &listing.title_key) {
        return Err(MarketError::SellerNoLongerOwns);
    }

    // Баланс по умолчанию — 100 стартовых коинов (как в Database::get_balance).
    let buyer_balance = data.balances.get(&buyer_id).copied().unwrap_or(100);
    if buyer_balance < listing.price {
        return Err(MarketError::InsufficientFunds {
            balance: buyer_balance,
            price: listing.price,
        });
    }

    let fee = calculate_fee(listing.price);
    let payout = seller_payout(listing.price);
    let seller_balance = data
        .balances
        .get(&listing.seller_id)
        .copied()
        .unwrap_or(100)
        .saturating_add(payout);
    let buyer_balance_after = buyer_balance - listing.price;

    // Проверки пройдены — дальше только безопасные изменения в памяти.
    if let Some(owned) = data.snow_titles.get_mut(&listing.seller_id) {
        owned.retain(|key| key != &listing.title_key);
    }
    if data
        .snow_titles
        .get(&listing.seller_id)
        .map(|owned| owned.is_empty())
        .unwrap_or(false)
    {
        data.snow_titles.remove(&listing.seller_id);
    }
    if data
        .snow_active_title
        .get(&listing.seller_id)
        .map(|active| active == &listing.title_key)
        .unwrap_or(false)
    {
        data.snow_active_title.remove(&listing.seller_id);
    }
    {
        let owned = data.snow_titles.entry(buyer_id).or_default();
        if !owned.iter().any(|key| key == &listing.title_key) {
            owned.push(listing.title_key.clone());
        }
    }
    data.balances.insert(buyer_id, buyer_balance_after);
    data.balances.insert(listing.seller_id, seller_balance);
    data.market_listings.remove(listing_id);

    Ok(BuyOutcome {
        title_key: listing.title_key,
        price: listing.price,
        fee,
        seller_payout: payout,
        seller_display: seller_display(listing.seller_username.as_deref(), &listing.seller_name),
    })
}

/// Атомарное снятие лота: только сам продавец. Возвращает снятый лот.
fn execute_cancel(
    data: &mut AppData,
    listing_id: &str,
    user_id: u64,
) -> Result<MarketListing, MarketError> {
    let listing = data
        .market_listings
        .get(listing_id)
        .cloned()
        .ok_or(MarketError::ListingNotFound)?;
    if listing.seller_id != user_id {
        return Err(MarketError::NotYourListing);
    }
    data.market_listings.remove(listing_id);
    Ok(listing)
}

/// Атомарное создание лота. Продавец должен владеть титулом из лавки и ещё
/// не иметь активного лота на этот же титул.
#[allow(clippy::too_many_arguments)]
fn execute_create_listing(
    data: &mut AppData,
    seller_id: u64,
    seller_name: &str,
    seller_username: Option<&str>,
    chat_id: i64,
    title_key: &str,
    price: i64,
    now_ms: i64,
) -> Result<MarketListing, MarketError> {
    if !is_tradeable_title(title_key) {
        return Err(MarketError::TitleNotTradeable);
    }
    if !is_valid_price(price) {
        return Err(MarketError::InvalidPrice);
    }
    if !owns_title(data, seller_id, title_key) {
        return Err(MarketError::TitleNotOwned);
    }
    if data
        .market_listings
        .values()
        .any(|listing| listing.seller_id == seller_id && listing.title_key == title_key)
    {
        return Err(MarketError::AlreadyListed);
    }

    let id = next_listing_id(data, now_ms);
    let listing = MarketListing {
        id: id.clone(),
        chat_id,
        seller_id,
        seller_name: seller_name.to_string(),
        seller_username: seller_username
            .map(|name| name.trim().trim_start_matches('@').to_string())
            .filter(|name| !name.is_empty()),
        title_key: title_key.to_string(),
        price,
        created_at: Utc::now().timestamp(),
    };
    data.market_listings.insert(id, listing.clone());
    if matches!(
        data.pending_actions.get(&seller_id),
        Some(PendingAction::WaitingForMarketPrice { .. })
    ) {
        data.pending_actions.remove(&seller_id);
    }
    Ok(listing)
}

// ─────────────────────────── Панели и клавиатуры ───────────────────────────

struct MarketPanel {
    text: String,
    keyboard: InlineKeyboardMarkup,
}

fn sorted_listings(listings: &HashMap<String, MarketListing>) -> Vec<MarketListing> {
    let mut all: Vec<MarketListing> = listings.values().cloned().collect();
    // Новые лоты — сверху; id как стабильный тай-брейкер.
    all.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    all
}

fn render_main_text(
    listings: &[MarketListing],
    total: usize,
    balance: Option<i64>,
) -> String {
    let mut text = String::from(
        "🎪 <b>APEX MARKET</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         🛡️ <i>Бот — гарант сделки: коины и титул переходят одновременно.</i>\n\
         💸 <b>Комиссия продавца:</b> 10% (минимум 1 🪙).\n",
    );
    if let Some(balance) = balance {
        text.push_str(&format!(
            "💳 <b>Твой баланс:</b> <code>{}</code> 🪙\n",
            format_coins(balance)
        ));
    }
    text.push('\n');

    if listings.is_empty() {
        text.push_str(
            "🎖 <b>Лоты на продажу:</b>\n\
             <i>Пока лотов нет. Стань первым продавцом!</i>\n",
        );
    } else {
        text.push_str("🎖 <b>Лоты на продажу:</b>\n");
        for (idx, listing) in listings.iter().enumerate() {
            let label = title_text_html(&listing.title_key);
            let seller = html_escape(&seller_display(
                listing.seller_username.as_deref(),
                &listing.seller_name,
            ));
            text.push_str(&format!(
                "{}. {} — <b>{} 🪙</b> · {}\n",
                idx + 1,
                label,
                format_coins(listing.price),
                seller
            ));
        }
        if total > listings.len() {
            text.push_str(&format!(
                "<i>Показаны первые {} из {} лотов — обнови позже.</i>\n",
                listings.len(),
                total
            ));
        }
    }

    text.push_str("\n👇 <i>Купить титул или выставить свой:</i>");
    text
}

fn build_main_keyboard(listings: &[MarketListing], context_chat_id: i64) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for listing in listings {
        rows.push(vec![InlineKeyboardButton::callback(
            format!(
                "🛒 Купить: {} — {} 🪙",
                title_text(&listing.title_key),
                format_coins(listing.price)
            ),
            format!("market_buy_{}", listing.id),
        )]);
    }
    rows.push(vec![
        InlineKeyboardButton::callback(
            "🎖 Продать титул",
            format!("market_sell_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback("📋 Мои лоты", format!("market_mine_{}", context_chat_id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback(
            "🔄 Обновить",
            format!("market_refresh_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);
    InlineKeyboardMarkup::new(rows)
}

async fn build_main_panel(db: &Database, context_chat_id: i64, viewer_id: u64) -> MarketPanel {
    let (listings, total, balance) = {
        let data = db.data.read().await;
        let all = sorted_listings(&data.market_listings);
        let total = all.len();
        let shown: Vec<MarketListing> = all.into_iter().take(MAX_LISTINGS_SHOWN).collect();
        // Баланс показываем только в личке, чтобы не светить его в общем чате.
        let balance = if context_chat_id == 0 {
            Some(data.balances.get(&viewer_id).copied().unwrap_or(100))
        } else {
            None
        };
        (shown, total, balance)
    };
    let text = render_main_text(&listings, total, balance);
    let keyboard = build_main_keyboard(&listings, context_chat_id);
    MarketPanel { text, keyboard }
}

fn render_mine_text(listings: &[MarketListing], balance: Option<i64>) -> String {
    let mut text = String::from("📋 <b>МОИ ЛОТЫ</b>\n━━━━━━━━━━━━━━━━━━━━\n");
    if let Some(balance) = balance {
        text.push_str(&format!(
            "💳 <b>Твой баланс:</b> <code>{}</code> 🪙\n",
            format_coins(balance)
        ));
    }
    text.push('\n');

    if listings.is_empty() {
        text.push_str(
            "<i>У тебя пока нет активных лотов.</i>\n\n\
             Нажми «🎖 Продать титул», чтобы выставить титул из Снежной лавки.\n",
        );
    } else {
        for listing in listings {
            let label = title_text_html(&listing.title_key);
            let fee = calculate_fee(listing.price);
            let payout = seller_payout(listing.price);
            text.push_str(&format!(
                "🎖 <b>{}</b>\n\
                 💰 Цена: <b>{} 🪙</b>\n\
                 💸 Комиссия при продаже: {} 🪙 → получишь {} 🪙\n\n",
                label,
                format_coins(listing.price),
                format_coins(fee),
                format_coins(payout),
            ));
        }
        text.push_str(
            "<i>Снять лот можно кнопкой ниже. Комиссия удерживается только при покупке.</i>",
        );
    }
    text
}

fn build_mine_keyboard(listings: &[MarketListing], context_chat_id: i64) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for listing in listings {
        rows.push(vec![InlineKeyboardButton::callback(
            format!(
                "❌ Снять: {} — {} 🪙",
                title_text(&listing.title_key),
                format_coins(listing.price)
            ),
            format!("market_cancel_{}", listing.id),
        )]);
    }
    rows.push(vec![
        InlineKeyboardButton::callback(
            "🎖 Продать титул",
            format!("market_sell_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback(
            "🔄 Обновить",
            format!("market_mine_{}", context_chat_id),
        ),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback(
            "🔙 К рынку",
            format!("market_back_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);
    InlineKeyboardMarkup::new(rows)
}

async fn build_mine_panel(db: &Database, context_chat_id: i64, user_id: u64) -> MarketPanel {
    let (listings, balance) = {
        let data = db.data.read().await;
        let mut mine: Vec<MarketListing> = data
            .market_listings
            .values()
            .filter(|listing| listing.seller_id == user_id)
            .cloned()
            .collect();
        mine.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        let balance = if context_chat_id == 0 {
            Some(data.balances.get(&user_id).copied().unwrap_or(100))
        } else {
            None
        };
        (mine, balance)
    };
    let text = render_mine_text(&listings, balance);
    let keyboard = build_mine_keyboard(&listings, context_chat_id);
    MarketPanel { text, keyboard }
}

fn render_sell_picker_panel(defs: &[SnowTitleDef], context_chat_id: i64) -> MarketPanel {
    let text = format!(
        "🎖 <b>ПРОДАТЬ ТИТУЛ</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         Выбери титул из Снежной лавки, который хочешь выставить на Apex Market.\n\
         После выбора бот пришлёт цену в ЛС.\n\n\
         💸 Комиссия при продаже: <b>10%</b> (минимум 1 🪙) — удерживается с продавца.\n\
         🛡️ <i>Бот гарантирует сделку: покупатель получит титул, только когда оплатит.</i>\n\n\
         👇 <i>Какой титул продаём?</i>"
    );
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for def in defs {
        rows.push(vec![InlineKeyboardButton::callback(
            format!("🎖 {}", def.label),
            format!("market_sell_pick_{}_{}", context_chat_id, def.key),
        )]);
    }
    rows.push(vec![
        InlineKeyboardButton::callback(
            "🔙 К рынку",
            format!("market_back_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);
    MarketPanel {
        text,
        keyboard: InlineKeyboardMarkup::new(rows),
    }
}

async fn build_sell_picker_panel(
    db: &Database,
    context_chat_id: i64,
    user_id: u64,
) -> Option<MarketPanel> {
    let (owned, all_listings) = {
        let data = db.data.read().await;
        (
            data.snow_titles.get(&user_id).cloned().unwrap_or_default(),
            data.market_listings.clone(),
        )
    };
    let sellable = sellable_titles(&owned, &all_listings, user_id);
    if sellable.is_empty() {
        return None;
    }
    Some(render_sell_picker_panel(&sellable, context_chat_id))
}

fn render_price_requested_panel(title_key: &str, context_chat_id: i64) -> MarketPanel {
    let label = title_text_html(title_key);
    let text = format!(
        "✍️ <b>ЦЕНА ЗАПРОШЕНА В ЛС</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         🎖 Титул: <b>{label}</b>\n\n\
         Открой личные сообщения с ботом и напиши цену в коинах — целое число от <b>{min}</b> до <b>{max}</b>.\n\
         <i>Для отмены напиши «отмена».</i>",
        label = label,
        min = format_coins(MIN_PRICE),
        max = format_coins(MAX_PRICE),
    );
    let keyboard = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback(
            "🔙 К рынку",
            format!("market_back_{}", context_chat_id),
        ),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]]);
    MarketPanel { text, keyboard }
}

// ─────────────────────────── Telegram-хелперы ───────────────────────────

fn truncate_answer(text: &str) -> String {
    if text.chars().count() <= ANSWER_MAX_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(ANSWER_MAX_CHARS - 1).collect();
    out.push('…');
    out
}

async fn answer_alert(bot: &Bot, callback_id: String, text: impl Into<String>) {
    let text = truncate_answer(&text.into());
    let _ = bot
        .answer_callback_query(callback_id)
        .text(text)
        .show_alert(true)
        .await;
}

async fn answer_toast(bot: &Bot, callback_id: String, text: &str) {
    let _ = bot
        .answer_callback_query(callback_id)
        .text(truncate_answer(text))
        .await;
}

/// Редактирует текущее сообщение панели. Если редактирование невозможно
/// (например, сообщение удалено), отправляет свежую панель новым сообщением.
async fn edit_or_send(
    bot: &Bot,
    chat_id: ChatId,
    message_id: MessageId,
    panel: &MarketPanel,
) -> bool {
    let edit_result = bot
        .edit_message_text(chat_id, message_id, panel.text.as_str())
        .parse_mode(ParseMode::Html)
        .reply_markup(panel.keyboard.clone())
        .await;
    match edit_result {
        Ok(_) => true,
        Err(e) => {
            let lower = e.to_string().to_lowercase();
            if lower.contains("message is not modified")
                || lower.contains("message not modified")
                || lower.contains("messagenotmodified")
            {
                return true;
            }
            log::warn!(
                "Market: failed to edit panel message {}/{}: {}",
                chat_id.0,
                message_id.0,
                e
            );
            bot.send_message_auto(chat_id, panel.text.clone())
                .parse_mode(ParseMode::Html)
                .reply_markup(panel.keyboard.clone())
                .disable_notification(true)
                .await
                .is_ok()
        }
    }
}

/// Снимает только «рыночный» pending, не трогая чужое незавершённое действие.
async fn clear_market_pending(db: &Database, user_id: u64) {
    if let Some(action) = db.take_pending_action(user_id).await {
        if !matches!(action, PendingAction::WaitingForMarketPrice { .. }) {
            db.set_pending_action(user_id, action).await;
        }
    }
}

// ─────────────────────────── Публичный API ───────────────────────────

/// `/market` и `/маркет` в группе или в ЛС. Возвращает `true`, если команда
/// распознана (сообщение обработано).
pub async fn handle_market_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    _cfg: &Config,
) -> bool {
    let text = msg.text().unwrap_or("").trim();
    if text.is_empty() {
        return false;
    }
    let command = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    let base = command.split('@').next().unwrap_or("");
    if !matches!(base, "/market" | "/маркет") {
        return false;
    }
    let Some(user) = msg.from.as_ref() else {
        return true;
    };

    let chat_id = msg.chat.id;
    let context_chat_id = panel_context_chat(&msg.chat);
    let panel = build_main_panel(db, context_chat_id, user.id.0).await;
    if let Err(e) = bot
        .send_message_auto(chat_id, panel.text)
        .parse_mode(ParseMode::Html)
        .reply_markup(panel.keyboard)
        .disable_notification(true)
        .await
    {
        log::warn!("Market: failed to send panel to chat {}: {}", chat_id.0, e);
    }
    true
}

/// Callback-и Apex Market (`market_*`). Возвращает `true`, если data относится
/// к рынку (в этом случае callback всегда отвечен).
pub async fn handle_callback(
    bot: &Bot,
    q: &CallbackQuery,
    db: &Database,
    _cfg: &Config,
    data: &str,
) -> bool {
    if !data.starts_with("market_") {
        return false;
    }

    let callback_id = q.id.clone();
    let user_id = q.from.id.0;
    let Some(message) = q.message.as_ref() else {
        let _ = bot.answer_callback_query(callback_id).await;
        return true;
    };
    let chat = message.chat();
    let chat_id = chat.id;
    let message_id = message.id();
    let context_chat_id = panel_context_chat(chat);
    let action = parse_market_callback(data);

    match action {
        MarketCallback::Buy(listing_id) => {
            let result = {
                let mut guard = db.data.write().await;
                execute_buy(&mut guard, &listing_id, user_id)
            };
            match result {
                Ok(outcome) => {
                    db.save().await;
                    let panel = build_main_panel(db, context_chat_id, user_id).await;
                    let _ = edit_or_send(bot, chat_id, message_id, &panel).await;

                    let buyer = user_choice_display(&q.from);
                    let alert = format!(
                        "✅ {} купил(а) {} у {} за {} 🪙. Комиссия {} 🪙, продавцу {} 🪙.",
                        buyer,
                        title_text(&outcome.title_key),
                        outcome.seller_display,
                        format_coins(outcome.price),
                        format_coins(outcome.fee),
                        format_coins(outcome.seller_payout),
                    );
                    answer_alert(bot, callback_id, alert).await;
                }
                Err(err) => {
                    if matches!(&err, MarketError::ListingNotFound) {
                        let panel = build_main_panel(db, context_chat_id, user_id).await;
                        let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
                    }
                    answer_alert(bot, callback_id, err.user_message()).await;
                }
            }
        }

        MarketCallback::Cancel(listing_id) => {
            let result = {
                let mut guard = db.data.write().await;
                execute_cancel(&mut guard, &listing_id, user_id)
            };
            match result {
                Ok(listing) => {
                    db.save().await;
                    let panel = build_mine_panel(db, context_chat_id, user_id).await;
                    let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
                    let alert = format!(
                        "🗑 Лот снят с продажи: {} — {} 🪙.",
                        title_text(&listing.title_key),
                        format_coins(listing.price)
                    );
                    answer_alert(bot, callback_id, alert).await;
                }
                Err(err) => {
                    if matches!(&err, MarketError::ListingNotFound) {
                        let panel = build_mine_panel(db, context_chat_id, user_id).await;
                        let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
                    }
                    answer_alert(bot, callback_id, err.user_message()).await;
                }
            }
        }

        MarketCallback::Mine(_) => {
            let panel = build_mine_panel(db, context_chat_id, user_id).await;
            let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
            let _ = bot.answer_callback_query(callback_id).await;
        }

        MarketCallback::Refresh(_) | MarketCallback::Back(_) => {
            let panel = build_main_panel(db, context_chat_id, user_id).await;
            let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
            let _ = bot.answer_callback_query(callback_id).await;
        }

        MarketCallback::Sell(_) => match build_sell_picker_panel(db, context_chat_id, user_id).await {
            Some(panel) => {
                let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
                answer_toast(bot, callback_id, "🎖 Выбери титул для продажи.").await;
            }
            None => {
                answer_alert(
                    bot,
                    callback_id,
                    "🎖 У тебя нет титулов для продажи: купленные титулы уже выставлены, а адвент-титул продать нельзя.",
                )
                .await;
            }
        },

        MarketCallback::SellPick { title_key, .. } => {
            if !is_tradeable_title(&title_key) {
                answer_alert(bot, callback_id, MarketError::TitleNotTradeable.user_message()).await;
                return true;
            }
            let (owned, already_listed) = {
                let data = db.data.read().await;
                (
                    owns_title(&data, user_id, &title_key),
                    data.market_listings
                        .values()
                        .any(|listing| listing.seller_id == user_id && listing.title_key == title_key),
                )
            };
            if !owned {
                answer_alert(bot, callback_id, MarketError::TitleNotOwned.user_message()).await;
                return true;
            }
            if already_listed {
                answer_alert(bot, callback_id, MarketError::AlreadyListed.user_message()).await;
                return true;
            }

            let label = title_text(&title_key);
            let prompt = format!(
                "🎖 <b>Apex Market — продажа титула</b>\n\
                 ━━━━━━━━━━━━━━━━━━━━\n\
                 Титул: <b>{label}</b>\n\n\
                 Напиши цену в коинах — целое число от <b>{min}</b> до <b>{max}</b>.\n\n\
                 💸 Комиссия рынка: <b>10%</b> (минимум 1 🪙) удерживается с продавца при покупке.\n\
                 Например: цена 100 🪙 → комиссия 10 🪙, тебе придёт 90 🪙.\n\n\
                 <i>Для отмены напиши «отмена».</i>",
                label = label,
                min = format_coins(MIN_PRICE),
                max = format_coins(MAX_PRICE),
            );

            // Сначала пытаемся написать в ЛС. Pending ставим только после успешной
            // отправки — иначе пользователь остался бы в неотвеченном состоянии.
            match bot
                .send_message_auto(ChatId(user_id as i64), prompt)
                .parse_mode(ParseMode::Html)
                .await
            {
                Ok(_) => {
                    db.set_pending_action(
                        user_id,
                        PendingAction::WaitingForMarketPrice {
                            target_chat_id: context_chat_id,
                            title_key: title_key.clone(),
                        },
                    )
                    .await;
                    let panel = render_price_requested_panel(&title_key, context_chat_id);
                    let _ = edit_or_send(bot, chat_id, message_id, &panel).await;
                    answer_toast(bot, callback_id, "✍️ Цена запрошена в ЛС бота.").await;
                }
                Err(e) => {
                    log::warn!("Market: failed to DM user {}: {}", user_id, e);
                    clear_market_pending(db, user_id).await;
                    answer_alert(
                        bot,
                        callback_id,
                        "❌ Не удалось написать тебе в ЛС. Напиши боту /start в личке и попробуй снова.",
                    )
                    .await;
                }
            }
        }

        MarketCallback::Unknown => {
            answer_alert(bot, callback_id, "🎪 Неизвестное действие Apex Market.").await;
        }
    }

    true
}

/// Вызывается из private-хендлера, когда пользователь присылает цену титула
/// после нажатия «Продать титул». `PendingAction` мог быть уже извлечён
/// вызывающим кодом — функция сама снимает/переустанавливает его при
/// необходимости (невалидная цена → повторная попытка, «отмена» → отмена).
pub async fn handle_pending_price(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    text: &str,
    target_chat_id: i64,
    title_key: &str,
) -> ResponseResult<()> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let user_id = user.id.0;
    let dm_chat = ChatId(user_id as i64);
    let trimmed = text.trim();

    if is_cancel_text(trimmed) {
        clear_market_pending(db, user_id).await;
        let _ = bot
            .send_message_auto(
                dm_chat,
                "❌ <b>Продажа титула отменена.</b> Лот не выставлен.",
            )
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    }

    let Some(price) = parse_price(trimmed) else {
        // Даём шанс исправить цену, не заставляя заново открывать меню.
        db.set_pending_action(
            user_id,
            PendingAction::WaitingForMarketPrice {
                target_chat_id,
                title_key: title_key.to_string(),
            },
        )
        .await;
        let prompt = format!(
            "❌ <b>Неверная цена.</b>\n\
             Нужно целое число от <b>{min}</b> до <b>{max}</b> коинов — например, <code>150</code>.\n\n\
             <i>Попробуй ещё раз или напиши «отмена».</i>",
            min = format_coins(MIN_PRICE),
            max = format_coins(MAX_PRICE),
        );
        let _ = bot
            .send_message_auto(dm_chat, prompt)
            .parse_mode(ParseMode::Html)
            .await;
        return Ok(());
    };

    let seller_name = user_display_name(user);
    let seller_username = user.username.clone();
    let created = {
        let mut guard = db.data.write().await;
        let now_ms = Utc::now().timestamp_millis();
        execute_create_listing(
            &mut guard,
            user_id,
            &seller_name,
            seller_username.as_deref(),
            target_chat_id,
            title_key,
            price,
            now_ms,
        )
    };

    match created {
        Ok(listing) => {
            db.save().await;
            let label = title_text_html(&listing.title_key);
            let fee = calculate_fee(listing.price);
            let payout = seller_payout(listing.price);
            let confirmation = format!(
                "✅ <b>Лот выставлен на Apex Market!</b>\n\
                 ━━━━━━━━━━━━━━━━━━━━\n\
                 🎖 <b>Титул:</b> {label}\n\
                 💰 <b>Цена:</b> {price} 🪙\n\
                 💸 <b>Комиссия при продаже:</b> {fee} 🪙 → тебе придёт {payout} 🪙\n\
                 🆔 <b>Лот:</b> <code>{id}</code>\n\n\
                 <i>Лот уже виден в /market. Снять его можно в «📋 Мои лоты».</i>",
                label = label,
                price = format_coins(listing.price),
                fee = format_coins(fee),
                payout = format_coins(payout),
                id = listing.id,
            );
            if let Err(e) = bot
                .send_message_auto(dm_chat, confirmation)
                .parse_mode(ParseMode::Html)
                .await
            {
                log::warn!(
                    "Market: listing {} created, but confirmation DM to {} failed: {}",
                    listing.id,
                    user_id,
                    e
                );
            }
        }
        Err(err) => {
            clear_market_pending(db, user_id).await;
            let message = format!(
                "<b>Не удалось выставить лот.</b>\n{}",
                html_escape(&err.user_message())
            );
            let _ = bot
                .send_message_auto(dm_chat, message)
                .parse_mode(ParseMode::Html)
                .await;
        }
    }

    Ok(())
}

// ─────────────────────────── Тесты ───────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_listing(id: &str, seller_id: u64, title_key: &str, price: i64) -> MarketListing {
        MarketListing {
            id: id.to_string(),
            chat_id: 0,
            seller_id,
            seller_name: format!("Seller {}", seller_id),
            seller_username: Some(format!("seller{}", seller_id)),
            title_key: title_key.to_string(),
            price,
            created_at: 1_700_000_000,
        }
    }

    fn listing(id: &str, seller_id: u64, title_key: &str, price: i64) -> MarketListing {
        sample_listing(id, seller_id, title_key, price)
    }

    // ── Комиссия ──

    #[test]
    fn fee_is_ten_percent_rounded_up_with_minimum_one() {
        assert_eq!(calculate_fee(0), 0);
        assert_eq!(calculate_fee(-100), 0);
        assert_eq!(calculate_fee(1), 1);
        assert_eq!(calculate_fee(2), 1);
        assert_eq!(calculate_fee(9), 1);
        assert_eq!(calculate_fee(10), 1);
        assert_eq!(calculate_fee(11), 2);
        assert_eq!(calculate_fee(19), 2);
        assert_eq!(calculate_fee(20), 2);
        assert_eq!(calculate_fee(21), 3);
        assert_eq!(calculate_fee(25), 3);
        assert_eq!(calculate_fee(99), 10);
        assert_eq!(calculate_fee(100), 10);
        assert_eq!(calculate_fee(101), 11);
        assert_eq!(calculate_fee(150), 15);
        assert_eq!(calculate_fee(151), 16);
        assert_eq!(calculate_fee(1_000_000), 100_000);
    }

    #[test]
    fn seller_payout_never_negative_and_fee_never_exceeds_price() {
        for price in 1..=1_000_000 {
            let fee = calculate_fee(price);
            assert!(fee >= 1, "fee must be at least 1 for price {}", price);
            assert!(fee <= price, "fee {} must not exceed price {}", fee, price);
            let payout = seller_payout(price);
            assert_eq!(payout, price - fee);
            assert!(payout >= 0, "payout must never be negative (price {})", price);
        }
        assert_eq!(seller_payout(0), 0);
        assert_eq!(seller_payout(-50), 0);
        // Цена 1 коин: комиссия минимальная, продавец получает 0, но не уходит в минус.
        assert_eq!(seller_payout(1), 0);
        assert_eq!(seller_payout(10), 9);
        assert_eq!(seller_payout(11), 9);
        assert_eq!(seller_payout(100), 90);
    }

    // ── Валидация титулов и цены ──

    #[test]
    fn only_shop_titles_are_tradeable() {
        for title in snowshop::TITLES {
            assert!(is_tradeable_title(title.key), "{} must be tradeable", title.key);
        }
        assert!(is_tradeable_title("snowbird"));
        assert!(is_tradeable_title("snowbaron"));
        assert!(is_tradeable_title("keeper"));
        assert!(is_tradeable_title("blizzard"));
        // Событийный титул в лавке не продаётся (price == 0) — торговать нельзя.
        assert!(!is_tradeable_title(snowshop::ADVENT_TITLE_KEY));
        assert!(!is_tradeable_title("advent_keeper"));
        assert!(!is_tradeable_title(""));
        assert!(!is_tradeable_title("unknown"));
        assert!(!is_tradeable_title("SNOWBIRD"));
        assert!(!is_tradeable_title("snowbird "));
    }

    #[test]
    fn price_range_and_strict_parsing() {
        assert!(is_valid_price(1));
        assert!(is_valid_price(1_000_000));
        assert!(!is_valid_price(0));
        assert!(!is_valid_price(-1));
        assert!(!is_valid_price(1_000_001));
        assert!(!is_valid_price(i64::MAX));

        assert_eq!(parse_price("1"), Some(1));
        assert_eq!(parse_price(" 150 "), Some(150));
        assert_eq!(parse_price("1000000"), Some(1_000_000));
        assert_eq!(parse_price("0"), None);
        assert_eq!(parse_price("-5"), None);
        assert_eq!(parse_price("1000001"), None);
        assert_eq!(parse_price("999999999999999999999999"), None);
        assert_eq!(parse_price(""), None);
        assert_eq!(parse_price("abc"), None);
        assert_eq!(parse_price("100 coins"), None);
        assert_eq!(parse_price("1.5"), None);
        assert_eq!(parse_price("1_000"), None);
        assert_eq!(parse_price("+100"), None);
    }

    #[test]
    fn cancel_words_are_recognized() {
        for word in ["отмена", "Отмена", " отменить ", "cancel", "/cancel"] {
            assert!(is_cancel_text(word), "{} should cancel", word);
        }
        for word in ["100", "отмена 100", "cancel please", ""] {
            assert!(!is_cancel_text(word), "{} should not cancel", word);
        }
    }

    // ── Callback parsing / id safety ──

    #[test]
    fn callback_parsing_handles_all_market_actions() {
        assert_eq!(
            parse_market_callback("market_buy_17000000001230"),
            MarketCallback::Buy("17000000001230".to_string())
        );
        assert_eq!(
            parse_market_callback("market_cancel_42"),
            MarketCallback::Cancel("42".to_string())
        );
        assert_eq!(
            parse_market_callback("market_sell_0"),
            MarketCallback::Sell(0)
        );
        assert_eq!(
            parse_market_callback("market_sell_-1001234567890"),
            MarketCallback::Sell(-1_001_234_567_890)
        );
        assert_eq!(
            parse_market_callback("market_mine_0"),
            MarketCallback::Mine(0)
        );
        assert_eq!(
            parse_market_callback("market_refresh_-100"),
            MarketCallback::Refresh(-100)
        );
        assert_eq!(
            parse_market_callback("market_back_0"),
            MarketCallback::Back(0)
        );
        assert_eq!(
            parse_market_callback("market_sell_pick_0_snowbird"),
            MarketCallback::SellPick {
                chat_id: 0,
                title_key: "snowbird".to_string()
            }
        );
        assert_eq!(
            parse_market_callback("market_sell_pick_-1001234567890_blizzard"),
            MarketCallback::SellPick {
                chat_id: -1_001_234_567_890,
                title_key: "blizzard".to_string()
            }
        );
        // Парсер не решает, торгуемый ли титул — это делает обработчик.
        assert_eq!(
            parse_market_callback("market_sell_pick_0_advent_keeper"),
            MarketCallback::SellPick {
                chat_id: 0,
                title_key: "advent_keeper".to_string()
            }
        );
    }

    #[test]
    fn callback_parsing_rejects_malformed_or_foreign_data() {
        for data in [
            "",
            "snowshop_title_snowbird",
            "market_unknown",
            "market_buy_",
            "market_buy_abc",
            "market_buy_12_34",
            "market_cancel_",
            "market_cancel_x1",
            "market_sell_",
            "market_sell_abc",
            "market_mine_",
            "market_refresh_ten",
            "market_back_",
            "market_sell_pick_0",
            "market_sell_pick_x_snowbird",
            "market_sell_pick_0_",
            "market_sell_pick_0_bad-key",
        ] {
            assert_eq!(
                parse_market_callback(data),
                MarketCallback::Unknown,
                "data {:?} must be unknown",
                data
            );
        }
    }

    #[test]
    fn listing_ids_are_digits_only_and_collision_safe() {
        let mut data = AppData::default();
        let base = 1_700_000_000_123_i64;
        let first = next_listing_id(&data, base);
        assert!(first.chars().all(|c| c.is_ascii_digit()));
        assert!(!first.contains('_'));
        assert_eq!(first, "17000000001230");

        data.market_listings
            .insert(first.clone(), listing(&first, 10, "snowbird", 100));
        let second = next_listing_id(&data, base);
        assert_ne!(first, second);
        assert!(second.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(second, "17000000001231");

        // Callback с таким id помещается в лимит Telegram (64 байта) и парсится.
        let buy = format!("market_buy_{}", second);
        assert!(buy.len() <= 64);
        assert_eq!(parse_market_callback(&buy), MarketCallback::Buy(second));
    }

    // ── Выбор титулов для продажи ──

    #[test]
    fn sellable_titles_skips_listed_event_and_foreign_titles() {
        let owned = vec![
            "snowbird".to_string(),
            "keeper".to_string(),
            "advent_keeper".to_string(),
        ];
        let mut listings = HashMap::new();
        // Чужой лот не мешает мне продавать keeper.
        listings.insert(
            "1".to_string(),
            listing("1", 99, "keeper", 100),
        );
        let mine = sellable_titles(&owned, &listings, 10);
        let keys: Vec<&str> = mine.iter().map(|title| title.key).collect();
        assert_eq!(keys, vec!["snowbird", "keeper"]);

        // Мой лот на keeper скрывает его из списка; advent_keeper не предлагается.
        listings.insert(
            "2".to_string(),
            listing("2", 10, "keeper", 120),
        );
        let mine = sellable_titles(&owned, &listings, 10);
        let keys: Vec<&str> = mine.iter().map(|title| title.key).collect();
        assert_eq!(keys, vec!["snowbird"]);

        assert!(sellable_titles(&[], &listings, 10).is_empty());
        assert!(sellable_titles(&["advent_keeper".to_string()], &listings, 10).is_empty());
    }

    // ── Атомарная покупка ──

    #[test]
    fn buy_transfers_title_and_coins_with_fee() {
        let mut data = AppData::default();
        data.snow_titles.insert(
            10,
            vec!["snowbird".to_string(), "keeper".to_string()],
        );
        data.snow_active_title.insert(10, "snowbird".to_string());
        data.balances.insert(10, 500);
        data.balances.insert(20, 100);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 90));

        let outcome = execute_buy(&mut data, "m1", 20).expect("buy must succeed");
        assert_eq!(outcome.title_key, "snowbird");
        assert_eq!(outcome.price, 90);
        assert_eq!(outcome.fee, 9);
        assert_eq!(outcome.seller_payout, 81);
        assert_eq!(outcome.seller_display, "@seller10");

        // Лот удалён из рынка.
        assert!(!data.market_listings.contains_key("m1"));
        // Титул ушёл от продавца и пришёл покупателю.
        assert_eq!(
            data.snow_titles.get(&10).cloned().unwrap_or_default(),
            vec!["keeper".to_string()]
        );
        assert_eq!(
            data.snow_titles.get(&20).cloned().unwrap_or_default(),
            vec!["snowbird".to_string()]
        );
        // Активный титул продавца снят, ведь он продан.
        assert!(!data.snow_active_title.contains_key(&10));
        // Покупатель не получает титул автоматически надетым.
        assert!(!data.snow_active_title.contains_key(&20));
        // 100 - 90 = 10; 500 + 81 = 581; комиссия 9 испаряется из экономики.
        assert_eq!(data.balances.get(&20).copied(), Some(10));
        assert_eq!(data.balances.get(&10).copied(), Some(581));
    }

    #[test]
    fn buy_keeps_seller_other_active_title() {
        let mut data = AppData::default();
        data.snow_titles.insert(
            10,
            vec!["snowbird".to_string(), "keeper".to_string()],
        );
        data.snow_active_title.insert(10, "keeper".to_string());
        data.balances.insert(10, 100);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 50));

        execute_buy(&mut data, "m1", 20).expect("buy must succeed");
        assert_eq!(
            data.snow_active_title.get(&10).map(String::as_str),
            Some("keeper")
        );
    }

    #[test]
    fn buy_uses_starter_balance_for_new_buyer() {
        let mut data = AppData::default();
        data.snow_titles.insert(10, vec!["snowbird".to_string()]);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 100));
        // У покупателя ещё нет записи в balances — стартовые 100 коинов.
        execute_buy(&mut data, "m1", 20).expect("buy with starter balance must succeed");
        assert_eq!(data.balances.get(&20).copied(), Some(0));
        // Продавец без записи в balances: 100 + 90.
        assert_eq!(data.balances.get(&10).copied(), Some(190));
    }

    #[test]
    fn buy_rejects_own_listing_without_changes() {
        let mut data = AppData::default();
        data.snow_titles.insert(10, vec!["snowbird".to_string()]);
        data.balances.insert(10, 500);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 100));

        assert_eq!(
            execute_buy(&mut data, "m1", 10),
            Err(MarketError::OwnListing)
        );
        assert!(data.market_listings.contains_key("m1"));
        assert_eq!(
            data.snow_titles.get(&10).cloned().unwrap_or_default(),
            vec!["snowbird".to_string()]
        );
        assert_eq!(data.balances.get(&10).copied(), Some(500));
    }

    #[test]
    fn buy_rejects_insufficient_funds_without_changes() {
        let mut data = AppData::default();
        data.snow_titles.insert(10, vec!["snowbird".to_string()]);
        data.snow_active_title.insert(10, "snowbird".to_string());
        data.balances.insert(10, 500);
        data.balances.insert(20, 40);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 90));

        assert_eq!(
            execute_buy(&mut data, "m1", 20),
            Err(MarketError::InsufficientFunds {
                balance: 40,
                price: 90
            })
        );
        // Ничего не изменилось: ни лот, ни титулы, ни балансы.
        assert!(data.market_listings.contains_key("m1"));
        assert_eq!(
            data.snow_titles.get(&10).cloned().unwrap_or_default(),
            vec!["snowbird".to_string()]
        );
        assert!(!data.snow_titles.contains_key(&20));
        assert_eq!(
            data.snow_active_title.get(&10).map(String::as_str),
            Some("snowbird")
        );
        assert_eq!(data.balances.get(&20).copied(), Some(40));
        assert_eq!(data.balances.get(&10).copied(), Some(500));
    }

    #[test]
    fn buy_rejects_buyer_who_already_owns_title() {
        let mut data = AppData::default();
        data.snow_titles.insert(10, vec!["snowbird".to_string()]);
        data.snow_titles.insert(20, vec!["snowbird".to_string()]);
        data.balances.insert(20, 500);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 90));

        assert_eq!(
            execute_buy(&mut data, "m1", 20),
            Err(MarketError::AlreadyOwned)
        );
        assert!(data.market_listings.contains_key("m1"));
        assert_eq!(data.balances.get(&20).copied(), Some(500));
        assert_eq!(
            data.snow_titles.get(&10).cloned().unwrap_or_default(),
            vec!["snowbird".to_string()]
        );
    }

    #[test]
    fn buy_rejects_seller_without_title_and_missing_listing() {
        let mut data = AppData::default();
        // Покупатель владеет другим титулом, но не тем, что продаётся.
        data.snow_titles.insert(20, vec!["keeper".to_string()]);
        data.balances.insert(20, 500);
        data.balances.insert(10, 500);
        // Лот есть, но у продавца титула уже нет (например, забрал админ).
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 90));

        assert_eq!(
            execute_buy(&mut data, "m1", 20),
            Err(MarketError::SellerNoLongerOwns)
        );
        // Покупка не должна «напечатать» титул из воздуха или списать коины.
        assert!(data.market_listings.contains_key("m1"));
        assert!(!data.snow_titles.contains_key(&10));
        assert_eq!(
            data.snow_titles.get(&20).cloned().unwrap_or_default(),
            vec!["keeper".to_string()]
        );
        assert_eq!(data.balances.get(&20).copied(), Some(500));
        assert_eq!(data.balances.get(&10).copied(), Some(500));

        assert_eq!(
            execute_buy(&mut data, "missing", 20),
            Err(MarketError::ListingNotFound)
        );
    }

    #[test]
    fn buy_rejects_non_tradeable_or_badly_priced_listing() {
        let mut data = AppData::default();
        data.snow_titles.insert(
            10,
            vec!["snowbird".to_string(), "advent_keeper".to_string()],
        );
        data.balances.insert(20, 500);
        data.market_listings.insert(
            "event".to_string(),
            listing("event", 10, "advent_keeper", 100),
        );
        data.market_listings
            .insert("free".to_string(), listing("free", 10, "snowbird", 0));
        data.market_listings.insert(
            "expensive".to_string(),
            listing("expensive", 10, "snowbird", MAX_PRICE + 1),
        );

        assert_eq!(
            execute_buy(&mut data, "event", 20),
            Err(MarketError::InvalidListing)
        );
        assert_eq!(
            execute_buy(&mut data, "free", 20),
            Err(MarketError::InvalidListing)
        );
        assert_eq!(
            execute_buy(&mut data, "expensive", 20),
            Err(MarketError::InvalidListing)
        );
        assert!(data.market_listings.contains_key("event"));
        assert_eq!(data.balances.get(&20).copied(), Some(500));
        assert!(!data.snow_titles.contains_key(&20));
    }

    #[test]
    fn buy_at_full_price_keeps_seller_non_negative() {
        let mut data = AppData::default();
        data.snow_titles.insert(10, vec!["snowbird".to_string()]);
        data.balances.insert(10, 0);
        data.balances.insert(20, 1);
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 1));

        let outcome = execute_buy(&mut data, "m1", 20).expect("1-coin buy must succeed");
        assert_eq!(outcome.fee, 1);
        assert_eq!(outcome.seller_payout, 0);
        assert_eq!(data.balances.get(&20).copied(), Some(0));
        // Продавец получил 0, а не -1 или меньше.
        assert_eq!(data.balances.get(&10).copied(), Some(0));
        assert!(data.snow_titles.get(&20).map(|v| v.contains(&"snowbird".to_string())).unwrap_or(false));
    }

    // ── Атомарная отмена ──

    #[test]
    fn cancel_only_by_owner() {
        let mut data = AppData::default();
        data.market_listings
            .insert("m1".to_string(), listing("m1", 10, "snowbird", 100));

        assert_eq!(
            execute_cancel(&mut data, "m1", 20).unwrap_err(),
            MarketError::NotYourListing
        );
        assert!(data.market_listings.contains_key("m1"));

        let removed = execute_cancel(&mut data, "m1", 10).expect("owner may cancel");
        assert_eq!(removed.id, "m1");
        assert_eq!(removed.seller_id, 10);
        assert!(!data.market_listings.contains_key("m1"));
        assert_eq!(
            execute_cancel(&mut data, "m1", 10).unwrap_err(),
            MarketError::ListingNotFound
        );
    }

    // ── Атомарное создание лота ──

    #[test]
    fn create_listing_validates_ownership_price_and_duplicates() {
        let mut data = AppData::default();
        data.snow_titles.insert(
            10,
            vec!["snowbird".to_string(), "snowbaron".to_string()],
        );
        data.pending_actions.insert(
            10,
            PendingAction::WaitingForMarketPrice {
                target_chat_id: -100,
                title_key: "snowbird".to_string(),
            },
        );

        // Чужой/несуществующий титул, событийный титул, неверная цена.
        assert_eq!(
            execute_create_listing(&mut data, 10, "Seller", Some("seller"), -100, "keeper", 100, 1)
                .unwrap_err(),
            MarketError::TitleNotOwned
        );
        assert_eq!(
            execute_create_listing(&mut data, 10, "Seller", Some("seller"), -100, "advent_keeper", 100, 1)
                .unwrap_err(),
            MarketError::TitleNotTradeable
        );
        assert_eq!(
            execute_create_listing(&mut data, 10, "Seller", Some("seller"), -100, "snowbird", 0, 1)
                .unwrap_err(),
            MarketError::InvalidPrice
        );
        assert_eq!(
            execute_create_listing(&mut data, 10, "Seller", Some("seller"), -100, "snowbird", MAX_PRICE + 1, 1)
                .unwrap_err(),
            MarketError::InvalidPrice
        );
        // Ошибки не должны снимать pending или создавать лот.
        assert!(data.pending_actions.contains_key(&10));
        assert!(data.market_listings.is_empty());

        let created = execute_create_listing(
            &mut data,
            10,
            "Seller Name",
            Some("@seller"),
            -100,
            "snowbird",
            150,
            1_700_000_000_123,
        )
        .expect("valid listing must be created");
        assert_eq!(created.chat_id, -100);
        assert_eq!(created.seller_id, 10);
        assert_eq!(created.seller_name, "Seller Name");
        assert_eq!(created.seller_username.as_deref(), Some("seller"));
        assert_eq!(created.title_key, "snowbird");
        assert_eq!(created.price, 150);
        assert!(created.id.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(data.market_listings.len(), 1);
        // Успешное создание снимает ожидание цены.
        assert!(!data.pending_actions.contains_key(&10));

        // Повторно тот же титул выставить нельзя, а другой — можно.
        assert_eq!(
            execute_create_listing(&mut data, 10, "Seller", Some("seller"), -100, "snowbird", 200, 1_700_000_000_123)
                .unwrap_err(),
            MarketError::AlreadyListed
        );
        let second = execute_create_listing(
            &mut data,
            10,
            "Seller",
            Some("seller"),
            0,
            "snowbaron",
            75,
            1_700_000_000_123,
        )
        .expect("second title must be listed");
        assert_ne!(created.id, second.id);
        assert!(second.id.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(data.market_listings.len(), 2);
    }

    // ── Рендер панели ──

    #[test]
    fn main_panel_escapes_seller_content_and_exposes_actions() {
        let mut first = listing("100", 10, "snowbird", 150);
        first.seller_username = None;
        first.seller_name = "<b>Evil</b> & Co".to_string();
        let second = listing("200", 11, "keeper", 1_000_000);

        let text = render_main_text(&[first.clone(), second.clone()], 12, Some(500));
        assert!(text.contains("APEX MARKET"));
        assert!(text.contains("Снегирь"));
        assert!(text.contains("&lt;b&gt;Evil&lt;/b&gt; &amp; Co"));
        assert!(!text.contains("<b>Evil</b>"));
        assert!(text.contains("@seller11"));
        assert!(text.contains("1 000 000"));
        assert!(text.contains("Показаны первые 2 из 12 лотов"));
        assert!(text.contains("Твой баланс"));

        let keyboard = build_main_keyboard(&[first, second], 0);
        let debug = format!("{:?}", keyboard);
        assert!(debug.contains("market_buy_100"));
        assert!(debug.contains("market_buy_200"));
        assert!(debug.contains("market_sell_0"));
        assert!(debug.contains("market_mine_0"));
        assert!(debug.contains("market_refresh_0"));
        assert!(debug.contains("close_panel"));

        // В группе баланс не показываем.
        let group_text = render_main_text(&[], 0, None);
        assert!(!group_text.contains("Твой баланс"));
        assert!(group_text.contains("Пока лотов нет"));
    }

    #[test]
    fn mine_panel_lists_only_own_lots_and_cancel_buttons() {
        let mut data = AppData::default();
        data.market_listings
            .insert("10".to_string(), listing("10", 7, "snowbird", 90));
        data.market_listings
            .insert("20".to_string(), listing("20", 8, "keeper", 50));
        let all = sorted_listings(&data.market_listings);
        let mine: Vec<MarketListing> = all
            .into_iter()
            .filter(|listing| listing.seller_id == 7)
            .collect();
        assert_eq!(mine.len(), 1);
        let text = render_mine_text(&mine, Some(300));
        assert!(text.contains("МОИ ЛОТЫ"));
        assert!(text.contains("Снегирь"));
        assert!(text.contains("90"));
        assert!(!text.contains("Хранитель"));
        let keyboard = format!("{:?}", build_mine_keyboard(&mine, 0));
        assert!(keyboard.contains("market_cancel_10"));
        assert!(!keyboard.contains("market_cancel_20"));
        assert!(keyboard.contains("market_sell_0"));
        assert!(keyboard.contains("market_back_0"));
    }

    #[test]
    fn sell_picker_offers_only_tradeable_titles() {
        let defs = vec![
            snowshop::title_info("snowbird").unwrap(),
            snowshop::title_info("blizzard").unwrap(),
        ];
        let panel = render_sell_picker_panel(&defs, -100);
        assert!(panel.text.contains("ПРОДАТЬ ТИТУЛ"));
        assert!(panel.text.contains("10%"));
        let debug = format!("{:?}", panel.keyboard);
        assert!(debug.contains("market_sell_pick_-100_snowbird"));
        assert!(debug.contains("market_sell_pick_-100_blizzard"));
        assert!(debug.contains("market_back_-100"));
        assert!(!debug.contains("advent_keeper"));
    }
}
