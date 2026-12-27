//! 🌟 Apex «Спасибо» — благодарности и репутация участников.
//!
//! `/thanks` (она же `/спасибо`) в ответ на сообщение или с `@username`
//! повышает репутацию получателя на +1. Защита от накрутки:
//! - благодарить может участник с минимум 5 сообщениями;
//! - одному и тому же получателю — не чаще раза в 24 часа;
//! - не более 5 благодарностей от одного участника в день;
//! - себе и ботам — нельзя.
//!
//! Проверка и изменение состояния выполняются атомарно под write-lock
//! `db.data`, затем состояние сохраняется через `db.save().await`.
//! Все ответы уходят через автоудаление; HTML экранируется.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::Database;
use crate::logger::html_escape;
use std::collections::HashMap;
use teloxide::prelude::*;
use teloxide::types::{ChatId, Message, ParseMode, User};

/// Минимум сообщений у того, кто говорит спасибо (защита от ферм).
pub const MIN_GIVER_MESSAGES: u32 = 5;
/// Одному получателю от одного отправителя — раз в 24 часа.
pub const THANKS_COOLDOWN_SECS: i64 = 24 * 60 * 60;
/// Максимум благодарностей от одного участника за календарный день (UTC+2).
pub const MAX_THANKS_PER_DAY: u32 = 5;
/// Порог репутации для бейджа «Хранитель чата» (используется в профиле).
pub const KEEPER_REPUTATION: i64 = 10;

/// Ключ `thanks_last`: `"{giver}_{receiver}"`.
pub fn thanks_last_key(giver: u64, receiver: u64) -> String {
    format!("{}_{}", giver, receiver)
}

/// Ключ `thanks_given_day`: `"{giver}_{YYYY-MM-DD}"`.
pub fn thanks_day_key(giver: u64, day: &str) -> String {
    format!("{}_{}", giver, day)
}

/// Причина отказа в благодарности.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThanksReject {
    SelfThanks,
    TooFewMessages { have: u32, need: u32 },
    Cooldown { remaining_secs: i64 },
    DailyLimit { used: u32, limit: u32 },
}

/// Чистая атомарная операция «сказать спасибо»: проверяет все лимиты и только
/// при успехе меняет `reputation`, `thanks_last` и `thanks_given_day`.
/// Возвращает новую репутацию получателя. При ошибке состояние не меняется.
pub fn apply_thanks(
    reputation: &mut HashMap<u64, i64>,
    thanks_last: &mut HashMap<String, i64>,
    thanks_given_day: &mut HashMap<String, u32>,
    giver: u64,
    receiver: u64,
    now: i64,
    day: &str,
    giver_messages: u32,
) -> Result<i64, ThanksReject> {
    if giver == receiver {
        return Err(ThanksReject::SelfThanks);
    }
    if giver_messages < MIN_GIVER_MESSAGES {
        return Err(ThanksReject::TooFewMessages {
            have: giver_messages,
            need: MIN_GIVER_MESSAGES,
        });
    }

    let pair_key = thanks_last_key(giver, receiver);
    if let Some(&last) = thanks_last.get(&pair_key) {
        let elapsed = now.saturating_sub(last).max(0);
        if elapsed < THANKS_COOLDOWN_SECS {
            return Err(ThanksReject::Cooldown {
                remaining_secs: THANKS_COOLDOWN_SECS - elapsed,
            });
        }
    }

    let day_key = thanks_day_key(giver, day);
    let used = thanks_given_day.get(&day_key).copied().unwrap_or(0);
    if used >= MAX_THANKS_PER_DAY {
        return Err(ThanksReject::DailyLimit {
            used,
            limit: MAX_THANKS_PER_DAY,
        });
    }

    // Все проверки пройдены — мутируем состояние.
    let total = reputation
        .get(&receiver)
        .copied()
        .unwrap_or(0)
        .saturating_add(1);
    reputation.insert(receiver, total);
    thanks_last.insert(pair_key, now);
    thanks_given_day.insert(day_key, used + 1);
    Ok(total)
}

/// Человекочитаемая длительность кулдауна (округляет вверх).
pub fn format_cooldown(remaining_secs: i64) -> String {
    let secs = remaining_secs.max(1);
    if secs >= 3600 {
        format!("{} ч.", (secs + 3599) / 3600)
    } else {
        format!("{} мин.", (secs + 59) / 60)
    }
}

/// Текст короткой ошибки для пользователя (HTML, без имени получателя).
pub fn thanks_reject_text(reject: ThanksReject) -> String {
    match reject {
        ThanksReject::SelfThanks => {
            "🙃 Нельзя сказать спасибо самому себе — выбери другого участника.".to_string()
        }
        ThanksReject::TooFewMessages { have, need } => format!(
            "🕊️ Спасибо можно говорить после <b>{}</b> сообщений в чате (у тебя пока {}).",
            need, have
        ),
        ThanksReject::Cooldown { remaining_secs } => format!(
            "⏳ Ты уже благодарил(а) этого участника. Повторить можно через <b>{}</b>.",
            format_cooldown(remaining_secs)
        ),
        ThanksReject::DailyLimit { used, limit } => format!(
            "📆 Лимит благодарностей на сегодня исчерпан: <b>{}/{}</b> — возвращайся завтра!",
            used, limit
        ),
    }
}

/// Публичное подтверждение благодарности. Теги уже отформатированы и
/// экранированы (см. [`user_tag`]).
pub fn thanks_confirmation(
    giver_tag: &str,
    target_tag: &str,
    old_total: i64,
    new_total: i64,
) -> String {
    let mut text = format!(
        "🌟 {} получает <b>+1 к репутации</b> от {}.\n💛 Всего репутации: <b>{}</b>",
        target_tag, giver_tag, new_total
    );
    if old_total < KEEPER_REPUTATION && new_total >= KEEPER_REPUTATION {
        text.push_str("\n🏅 <b>Новый бейдж:</b> «Хранитель чата» — 10 благодарностей!");
    }
    text
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let clean = input.trim();
    if clean.chars().count() <= max_chars {
        clean.to_string()
    } else {
        let mut out: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// HTML-ссылка на участника: `@username`, если он есть, иначе имя.
pub fn user_tag(id: u64, username: Option<&str>, display_name: &str) -> String {
    let name = truncate_chars(display_name, 48);
    let name = if name.is_empty() {
        format!("Участник {}", id)
    } else {
        name
    };
    match username
        .map(|u| u.trim().trim_start_matches('@'))
        .filter(|u| !u.is_empty())
    {
        Some(un) => format!(
            "<a href=\"tg://user?id={}\">@{}</a>",
            id,
            html_escape(&truncate_chars(un, 40))
        ),
        None => format!(
            "<a href=\"tg://user?id={}\">{}</a>",
            id,
            html_escape(&name)
        ),
    }
}

/// Разбирает команду «спасибо» и возвращает строку аргументов.
/// Поддерживает `/thanks`, `/спасибо`, `!thanks`, `!спасибо` (в т.ч. с
/// `@botname`). `None` — это не команда благодарности.
pub fn parse_thanks_command(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (head, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (trimmed, ""),
    };
    let cmd = head.split('@').next().unwrap_or(head).to_lowercase();
    if matches!(
        cmd.as_str(),
        "/thanks" | "/спасибо" | "!thanks" | "!спасибо"
    ) {
        Some(rest.to_string())
    } else {
        None
    }
}

/// Достаёт первый `@username` из аргументов команды.
pub fn extract_mention(args: &str) -> Option<String> {
    for token in args.split_whitespace() {
        if let Some(rest) = token.strip_prefix('@') {
            let clean: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct TargetInfo {
    id: u64,
    username: Option<String>,
    display_name: String,
    is_bot: bool,
}

fn target_from_user(user: &User) -> TargetInfo {
    TargetInfo {
        id: user.id.0,
        username: user.username.clone(),
        display_name: user.full_name(),
        is_bot: user.is_bot,
    }
}

async fn resolve_mention(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    clean: &str,
) -> Option<TargetInfo> {
    let clean = clean.trim_start_matches('@');
    let lower = clean.to_lowercase();

    if let Ok(me) = bot.get_me().await {
        if me.username().eq_ignore_ascii_case(&lower) {
            return Some(TargetInfo {
                id: me.id.0,
                username: Some(me.username().to_string()),
                display_name: me.full_name(),
                is_bot: true,
            });
        }
    }

    if let Some(id) = db.get_user_id_by_username(&lower).await {
        let (username, display_name) = db.get_user_display_info(id).await;
        return Some(TargetInfo {
            id,
            username: username.or_else(|| Some(clean.to_string())),
            display_name,
            is_bot: false,
        });
    }

    // Если username не встречался в сообщениях — поищем среди админов чата.
    if msg.chat.is_group() || msg.chat.is_supergroup() {
        if let Ok(admins) = bot.get_chat_administrators(msg.chat.id).await {
            for admin in admins {
                db.record_user(admin.user.id.0, admin.user.username.as_deref())
                    .await;
                if let Some(un) = admin.user.username.as_deref() {
                    if un.eq_ignore_ascii_case(&lower) {
                        return Some(target_from_user(&admin.user));
                    }
                }
            }
        }
    }
    None
}

async fn send_notice(bot: &Bot, chat_id: ChatId, text: String, silent: bool) -> bool {
    let mut request = bot
        .send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html);
    if silent {
        request = request.disable_notification(true);
    }
    request.await.is_ok()
}

async fn send_error(bot: &Bot, chat_id: ChatId, text: String) {
    let _ = send_notice(bot, chat_id, text, true).await;
}

/// Обрабатывает `/thanks` / `/спасибо`. Возвращает `false`, если это не
/// команда благодарности; `true` — команда обработана (подтверждение или
/// короткая ошибка отправлены через автоудаление).
pub async fn handle_thanks_command(bot: &Bot, msg: &Message, db: &Database, cfg: &Config) -> bool {
    let _ = cfg;
    let Some(giver_user) = msg.from.as_ref() else {
        return false;
    };
    if giver_user.is_bot {
        return false;
    }
    let Some(args) = parse_thanks_command(msg.text().unwrap_or("")) else {
        return false;
    };

    let chat_id = msg.chat.id;
    let giver_id = giver_user.id.0;

    // Цель: ответ на сообщение (приоритет), иначе первый @username.
    let reply_target = msg
        .reply_to_message()
        .and_then(|reply| reply.from.as_ref())
        .map(target_from_user);
    let mention = extract_mention(&args);
    let target = match (reply_target, mention) {
        (Some(target), _) if !target.is_bot => Some(target),
        (_, Some(clean)) => match resolve_mention(bot, msg, db, &clean).await {
            Some(target) => Some(target),
            None => {
                send_error(
                    bot,
                    chat_id,
                    format!(
                        "🔍 Не нашёл участника <b>@{}</b>. Попробуй ответить на его сообщение.",
                        html_escape(&truncate_chars(&clean, 40))
                    ),
                )
                .await;
                return true;
            }
        },
        // Ответ на сообщение бота без явного @username.
        (Some(target), None) => Some(target),
        (None, None) => None,
    };

    let Some(target) = target else {
        send_error(
            bot,
            chat_id,
            "🤝 Чтобы сказать спасибо, ответь на сообщение участника или укажи @username:\n\
             <code>/thanks @user</code>"
                .to_string(),
        )
        .await;
        return true;
    };

    if target.is_bot {
        send_error(
            bot,
            chat_id,
            "🤖 Боту спасибо не нужно — выбери участника чата.".to_string(),
        )
        .await;
        return true;
    }
    if target.id == giver_id {
        send_error(
            bot,
            chat_id,
            thanks_reject_text(ThanksReject::SelfThanks),
        )
        .await;
        return true;
    }

    // Вся проверка лимитов + начисление — атомарно под одним write-lock.
    // Никаких Telegram-await внутри блока.
    let now = chrono::Utc::now().timestamp();
    let day = crate::db::current_stats_day();
    let outcome = {
        let mut data = db.data.write().await;
        let giver_messages = data.user_message_count.get(&giver_id).copied().unwrap_or(0);
        // Разбиваем guard на поля, чтобы взять три независимых &mut одновременно.
        let crate::db::AppData {
            reputation,
            thanks_last,
            thanks_given_day,
            ..
        } = &mut *data;
        apply_thanks(
            reputation,
            thanks_last,
            thanks_given_day,
            giver_id,
            target.id,
            now,
            &day,
            giver_messages,
        )
    };

    let new_total = match outcome {
        Ok(total) => total,
        Err(reject) => {
            send_error(bot, chat_id, thanks_reject_text(reject)).await;
            return true;
        }
    };

    // Сначала фиксируем состояние на диске, только потом отвечаем в чат.
    db.save().await;

    let giver_tag = user_tag(
        giver_id,
        giver_user.username.as_deref(),
        &giver_user.full_name(),
    );
    let target_tag = user_tag(
        target.id,
        target.username.as_deref(),
        &target.display_name,
    );
    let old_total = new_total.saturating_sub(1);
    let confirmation = thanks_confirmation(&giver_tag, &target_tag, old_total, new_total);
    let _ = send_notice(bot, chat_id, confirmation, false).await;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    type Rep = HashMap<u64, i64>;
    type Last = HashMap<String, i64>;
    type PerDay = HashMap<String, u32>;

    fn empty_state() -> (Rep, Last, PerDay) {
        (HashMap::new(), HashMap::new(), HashMap::new())
    }

    const DAY: &str = "2026-12-27";

    #[test]
    fn thanks_rejects_self() {
        let (mut rep, mut last, mut day) = empty_state();
        let res = apply_thanks(&mut rep, &mut last, &mut day, 1, 1, 1000, DAY, 100);
        assert_eq!(res, Err(ThanksReject::SelfThanks));
        assert!(rep.is_empty());
        assert!(last.is_empty());
        assert!(day.is_empty());
    }

    #[test]
    fn thanks_requires_minimum_giver_messages() {
        let (mut rep, mut last, mut day) = empty_state();
        assert_eq!(
            apply_thanks(&mut rep, &mut last, &mut day, 1, 2, 1000, DAY, 4),
            Err(ThanksReject::TooFewMessages { have: 4, need: 5 })
        );
        assert!(rep.is_empty());
        assert!(last.is_empty());
        assert!(day.is_empty());

        // Ровно 5 сообщений — уже можно.
        assert_eq!(
            apply_thanks(&mut rep, &mut last, &mut day, 1, 2, 1000, DAY, 5),
            Ok(1)
        );
        assert_eq!(rep.get(&2), Some(&1));
    }

    #[test]
    fn thanks_increments_reputation_and_writes_state() {
        let (mut rep, mut last, mut day) = empty_state();
        let now = 1_800_000_000;
        let total = apply_thanks(&mut rep, &mut last, &mut day, 10, 20, now, DAY, 5).unwrap();
        assert_eq!(total, 1);
        assert_eq!(rep.get(&20), Some(&1));
        assert_eq!(rep.get(&10), None);
        assert_eq!(last.get("10_20"), Some(&now));
        assert_eq!(day.get(&format!("10_{}", DAY)), Some(&1));
    }

    #[test]
    fn thanks_stacks_with_existing_reputation() {
        let (mut rep, mut last, mut day) = empty_state();
        rep.insert(20, 9);
        let total = apply_thanks(&mut rep, &mut last, &mut day, 10, 20, 1000, DAY, 5).unwrap();
        assert_eq!(total, 10);
        assert_eq!(rep.get(&20), Some(&10));
    }

    #[test]
    fn cooldown_blocks_same_pair_for_24_hours() {
        let (mut rep, mut last, mut day) = empty_state();
        let t0 = 1_800_000_000;
        assert_eq!(apply_thanks(&mut rep, &mut last, &mut day, 1, 2, t0, DAY, 10), Ok(1));

        // Спустя 24ч − 1с: ещё нельзя, остаётся 1 секунда.
        let res = apply_thanks(&mut rep, &mut last, &mut day, 1, 2, t0 + 86_399, "2026-12-28", 10);
        assert_eq!(res, Err(ThanksReject::Cooldown { remaining_secs: 1 }));
        assert_eq!(rep.get(&2), Some(&1), "отказ не должен менять репутацию");
        assert_eq!(last.get("1_2"), Some(&t0));
        assert_eq!(day.get(&format!("1_{}", DAY)), Some(&1));
        assert_eq!(day.get("1_2026-12-28"), None, "отказ не должен тратить дневной лимит");

        // Ровно через 24ч — уже можно.
        assert_eq!(
            apply_thanks(&mut rep, &mut last, &mut day, 1, 2, t0 + 86_400, "2026-12-28", 10),
            Ok(2)
        );
        assert_eq!(rep.get(&2), Some(&2));
        assert_eq!(last.get("1_2"), Some(&(t0 + 86_400)));
        assert_eq!(day.get("1_2026-12-28"), Some(&1));
    }

    #[test]
    fn cooldown_is_per_pair_and_per_giver() {
        let (mut rep, mut last, mut day) = empty_state();
        let t0 = 1_800_000_000;
        assert_eq!(apply_thanks(&mut rep, &mut last, &mut day, 1, 2, t0, DAY, 10), Ok(1));
        // Другой получатель — можно сразу.
        assert_eq!(apply_thanks(&mut rep, &mut last, &mut day, 1, 3, t0, DAY, 10), Ok(1));
        // Другой отправитель тому же получателю — можно сразу.
        assert_eq!(apply_thanks(&mut rep, &mut last, &mut day, 4, 2, t0, DAY, 10), Ok(2));
    }

    #[test]
    fn daily_limit_is_five_per_giver() {
        let (mut rep, mut last, mut day) = empty_state();
        let t0 = 1_800_000_000;
        for receiver in 100..105u64 {
            assert_eq!(
                apply_thanks(&mut rep, &mut last, &mut day, 1, receiver, t0, DAY, 10),
                Ok(1),
                "получатель {receiver} должен быть доступен"
            );
        }
        assert_eq!(day.get(&format!("1_{}", DAY)), Some(&5));

        // Шестая благодарность за день — отказ, состояние не меняется.
        let res = apply_thanks(&mut rep, &mut last, &mut day, 1, 105, t0, DAY, 10);
        assert_eq!(res, Err(ThanksReject::DailyLimit { used: 5, limit: 5 }));
        assert_eq!(rep.get(&105), None);
        assert_eq!(last.get("1_105"), None);
        assert_eq!(day.get(&format!("1_{}", DAY)), Some(&5));

        // Другой участник не страдает от чужого лимита.
        assert_eq!(apply_thanks(&mut rep, &mut last, &mut day, 2, 105, t0, DAY, 10), Ok(1));

        // На следующий день лимит снова доступен.
        assert_eq!(
            apply_thanks(&mut rep, &mut last, &mut day, 1, 106, t0 + 86_400, "2026-12-28", 10),
            Ok(1)
        );
        assert_eq!(day.get("1_2026-12-28"), Some(&1));
    }

    #[test]
    fn daily_counter_is_keyed_by_day() {
        let (mut rep, mut last, mut day) = empty_state();
        let t0 = 1_800_000_000;
        for receiver in 100..105u64 {
            apply_thanks(&mut rep, &mut last, &mut day, 1, receiver, t0, DAY, 10).unwrap();
        }
        assert_eq!(day.get(&format!("1_{}", DAY)), Some(&5));
        // Новый день — новый ключ, старый счётчик не мешает.
        assert_eq!(
            apply_thanks(&mut rep, &mut last, &mut day, 1, 200, t0 + 86_400, "2026-12-28", 10),
            Ok(1)
        );
        assert_eq!(day.get("1_2026-12-28"), Some(&1));
        assert_eq!(day.get(&format!("1_{}", DAY)), Some(&5));
    }

    #[test]
    fn keys_match_state_field_format() {
        assert_eq!(thanks_last_key(123, 456), "123_456");
        assert_eq!(thanks_day_key(123, "2026-12-27"), "123_2026-12-27");
    }

    #[test]
    fn cooldown_text_is_human_readable() {
        assert_eq!(format_cooldown(1), "1 мин.");
        assert_eq!(format_cooldown(59), "1 мин.");
        assert_eq!(format_cooldown(60), "1 мин.");
        assert_eq!(format_cooldown(61), "2 мин.");
        assert_eq!(format_cooldown(3599), "60 мин.");
        assert_eq!(format_cooldown(3600), "1 ч.");
        assert_eq!(format_cooldown(7200), "2 ч.");
        assert_eq!(format_cooldown(86_399), "24 ч.");
        assert_eq!(format_cooldown(0), "1 мин.");
        assert_eq!(format_cooldown(-5), "1 мин.");
    }

    #[test]
    fn reject_texts_explain_the_problem() {
        assert!(thanks_reject_text(ThanksReject::SelfThanks).contains("самому себе"));
        let too_few = thanks_reject_text(ThanksReject::TooFewMessages { have: 2, need: 5 });
        assert!(too_few.contains('5'));
        assert!(too_few.contains('2'));
        let cooldown = thanks_reject_text(ThanksReject::Cooldown { remaining_secs: 7200 });
        assert!(cooldown.contains("2 ч."));
        let limit = thanks_reject_text(ThanksReject::DailyLimit { used: 5, limit: 5 });
        assert!(limit.contains("5/5"));
        assert!(limit.contains("завтра"));
    }

    #[test]
    fn confirmation_announces_keeper_badge_on_crossing_ten() {
        let giver = user_tag(1, Some("giver"), "Giver");
        let target = user_tag(2, Some("target"), "Target");
        let text = thanks_confirmation(&giver, &target, 9, 10);
        assert!(text.contains("@target"));
        assert!(text.contains("@giver"));
        assert!(text.contains("+1 к репутации"));
        assert!(text.contains("Всего репутации: <b>10</b>"));
        assert!(text.contains("Хранитель чата"));

        // Уже был бейдж — повторно не анонсируем.
        assert!(!thanks_confirmation(&giver, &target, 10, 11).contains("Хранитель чата"));
        // Обычная благодарность без бейджа.
        assert!(!thanks_confirmation(&giver, &target, 0, 1).contains("Хранитель чата"));
    }

    #[test]
    fn user_tag_uses_username_or_escaped_name() {
        let with_username = user_tag(42, Some("@Ivan"), "<b>Иван</b>");
        assert_eq!(
            with_username,
            "<a href=\"tg://user?id=42\">@Ivan</a>"
        );
        let without = user_tag(42, None, "<b>Иван</b>");
        assert_eq!(
            without,
            "<a href=\"tg://user?id=42\">&lt;b&gt;Иван&lt;/b&gt;</a>"
        );
        let empty = user_tag(42, Some("  "), "");
        assert!(empty.contains("Участник 42"));
    }

    #[test]
    fn parse_thanks_command_aliases() {
        assert_eq!(parse_thanks_command("/thanks"), Some(String::new()));
        assert_eq!(
            parse_thanks_command("/thanks @user"),
            Some("@user".to_string())
        );
        assert_eq!(
            parse_thanks_command("/спасибо @user"),
            Some("@user".to_string())
        );
        assert_eq!(
            parse_thanks_command("!спасибо @user"),
            Some("@user".to_string())
        );
        assert_eq!(
            parse_thanks_command("/thanks@ApexBot @user"),
            Some("@user".to_string())
        );
        assert_eq!(parse_thanks_command("/thanksful @user"), None);
        assert_eq!(parse_thanks_command("спасибо @user"), None);
        assert_eq!(parse_thanks_command("/start"), None);
        assert_eq!(parse_thanks_command(""), None);
    }

    #[test]
    fn extract_mention_stops_at_punctuation() {
        assert_eq!(extract_mention("@user"), Some("user".to_string()));
        assert_eq!(
            extract_mention("спасибо @User_123, ты лучший"),
            Some("User_123".to_string())
        );
        assert_eq!(extract_mention("без упоминаний"), None);
        assert_eq!(extract_mention("@"), None);
    }
}
