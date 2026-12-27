//! 👤 Apex Profile — личный профиль, уровень активности и достижения.
//!
//! Команда `/profile` (она же `/профиль` и `/me`) показывает участнику его
//! статистику: уровень активности, место в топе по сообщениям, балансы,
//! репутацию, решённые загадки и бейджи. В группе можно ответить на чужое
//! сообщение или указать `@username`, в ЛС — только себя или `@username`.
//!
//! Все отправки идут через автоудаление; HTML экранируется.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::Database;
use crate::logger::html_escape;
use crate::reputation::KEEPER_REPUTATION;
use crate::snowshop;
use std::collections::HashMap;
use teloxide::prelude::*;
use teloxide::types::{Message, ParseMode, User};

/// Пороги уровней активности (сообщений). Уровень 1 доступен с 0 сообщений,
/// уровень 10 — с 5000 сообщений.
pub const ACTIVITY_THRESHOLDS: [u32; 10] = [0, 10, 30, 70, 150, 300, 600, 1000, 2000, 5000];

/// Названия уровней активности (индекс = уровень − 1).
pub const ACTIVITY_TITLES: [&str; 10] = [
    "Новичок",
    "Читатель",
    "Участник",
    "Активный",
    "Общительный",
    "Завсегдатай",
    "Старожил",
    "Ветеран чата",
    "Душа компании",
    "Легенда Апекса",
];

pub const MAX_ACTIVITY_LEVEL: usize = ACTIVITY_THRESHOLDS.len();

/// Уровень активности и прогресс до следующего уровня.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityInfo {
    /// 1..=10.
    pub level: usize,
    pub title: &'static str,
    pub next_threshold: Option<u32>,
    /// Сколько ещё сообщений нужно до следующего уровня (0 на максимуме).
    pub messages_to_next: u32,
    /// Прогресс внутри текущего уровня, 0..=100.
    pub percent: u8,
}

/// Чистая функция: сообщения → уровень, название и прогресс.
pub fn activity_info(messages: u32) -> ActivityInfo {
    let mut idx = 0usize;
    for (i, &threshold) in ACTIVITY_THRESHOLDS.iter().enumerate() {
        if messages >= threshold {
            idx = i;
        } else {
            break;
        }
    }
    let start = ACTIVITY_THRESHOLDS[idx];
    let next = ACTIVITY_THRESHOLDS.get(idx + 1).copied();
    let (messages_to_next, percent) = match next {
        Some(next_threshold) => {
            let span = next_threshold.saturating_sub(start).max(1);
            let done = messages.saturating_sub(start).min(span);
            let pct = ((done as u64 * 100) / span as u64).min(100) as u8;
            (next_threshold.saturating_sub(messages), pct)
        }
        None => (0, 100),
    };
    ActivityInfo {
        level: idx + 1,
        title: ACTIVITY_TITLES[idx],
        next_threshold: next,
        messages_to_next,
        percent,
    }
}

/// Полоска прогресса из 10 сегментов.
pub fn progress_bar(percent: u8) -> String {
    let pct = percent.min(100) as usize;
    let filled = ((pct * 10) + 50) / 100;
    format!("{}{}", "▰".repeat(filled), "▱".repeat(10 - filled))
}

/// Место в топе по сообщениям.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankInfo {
    /// 1-based место.
    pub rank: usize,
    pub total: usize,
}

/// Чистая функция: место в топе по количеству сообщений.
/// Сортировка по убыванию сообщений, при равенстве — по возрастанию user_id.
/// Участники с 0 сообщений в топ не попадают.
pub fn rank_for_user(counts: &HashMap<u64, u32>, user_id: u64) -> Option<RankInfo> {
    let mut ranked: Vec<(u64, u32)> = counts
        .iter()
        .filter(|(_, &count)| count > 0)
        .map(|(&id, &count)| (id, count))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let total = ranked.len();
    ranked
        .iter()
        .position(|&(id, _)| id == user_id)
        .map(|pos| RankInfo {
            rank: pos + 1,
            total,
        })
}

/// Данные для расчёта бейджей.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BadgeStats {
    pub grinch_solved: u32,
    pub coins: i64,
    pub winter_points: u32,
    pub owned_titles: usize,
    pub reputation: i64,
    pub messages: u32,
    pub trusted: bool,
}

/// Описание бейджа и его состояние.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadgeDef {
    pub icon: &'static str,
    pub title: &'static str,
    /// Короткая подсказка, как получить бейдж.
    pub requirement: &'static str,
    pub unlocked: bool,
}

/// Чистая функция: все бейджи профиля (8 штук) и их состояние.
pub fn compute_badges(stats: &BadgeStats) -> Vec<BadgeDef> {
    vec![
        BadgeDef {
            icon: "🎯",
            title: "Охотник за загадками",
            requirement: "реши 1 загадку",
            unlocked: stats.grinch_solved >= 1,
        },
        BadgeDef {
            icon: "🏆",
            title: "Легенда загадок",
            requirement: "реши 10 загадок",
            unlocked: stats.grinch_solved >= 10,
        },
        BadgeDef {
            icon: "💰",
            title: "Богач",
            requirement: "1 000 монет",
            unlocked: stats.coins >= 1000,
        },
        BadgeDef {
            icon: "❄️",
            title: "Снежный",
            requirement: "100 заработанных снежинок",
            unlocked: stats.winter_points >= 100,
        },
        BadgeDef {
            icon: "🎖",
            title: "Титулованный",
            requirement: "получи зимний титул",
            unlocked: stats.owned_titles > 0,
        },
        BadgeDef {
            icon: "🌟",
            title: "Хранитель чата",
            requirement: "10 репутации",
            unlocked: stats.reputation >= KEEPER_REPUTATION,
        },
        BadgeDef {
            icon: "💬",
            title: "Ветеран",
            requirement: "1 000 сообщений",
            unlocked: stats.messages >= 1000,
        },
        BadgeDef {
            icon: "🛡️",
            title: "Проверенный",
            requirement: "доверие администрации",
            unlocked: stats.trusted,
        },
    ]
}

/// Всё, что нужно для отрисовки карточки профиля.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileView {
    pub user_id: u64,
    pub display_name: String,
    pub username: Option<String>,
    pub messages: u32,
    pub coins: i64,
    /// Доступный остаток снежинок (`get_snow_balance`).
    pub snowflakes: u32,
    /// Всего заработано снежинок (`winter_points`).
    pub snow_earned: u32,
    pub reputation: i64,
    pub riddles_solved: u32,
    pub first_seen: i64,
    pub rank: Option<RankInfo>,
    /// Уже готовая подпись активного титула (через `snowshop::title_label`).
    pub active_title: Option<String>,
    pub owned_titles: usize,
    pub trusted: bool,
}

/// Обрезает строку до `max_chars` символов (с многоточием).
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    let clean = input.trim();
    if max_chars == 0 {
        return String::new();
    }
    if clean.chars().count() <= max_chars {
        clean.to_string()
    } else {
        let mut out: String = clean.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

/// Сколько полных дней участник в чате (`None`, если `first_seen` неизвестен).
pub fn days_in_chat(first_seen: i64, now: i64) -> Option<u64> {
    if first_seen <= 0 {
        return None;
    }
    Some(now.saturating_sub(first_seen).max(0) as u64 / 86_400)
}

/// Чистая функция: HTML-карточка профиля. Всегда короче лимита Telegram
/// (4096 символов) даже при максимальных значениях.
pub fn render_profile_card(view: &ProfileView, now: i64) -> String {
    let name = truncate_chars(&view.display_name, 64);
    let name = if name.is_empty() {
        format!("Участник {}", view.user_id)
    } else {
        name
    };
    let name_html = html_escape(&name);
    let user_link = format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        view.user_id, name_html
    );
    let username_part = match view
        .username
        .as_deref()
        .map(|u| u.trim().trim_start_matches('@'))
        .filter(|u| !u.is_empty())
    {
        Some(un) => format!(" · @{}", html_escape(&truncate_chars(un, 40))),
        None => String::new(),
    };

    let title_line = match view
        .active_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(title) => format!("🎖 <b>Титул:</b> {}\n", html_escape(&truncate_chars(title, 64))),
        None => String::new(),
    };

    let activity = activity_info(view.messages);
    let next_line = match activity.next_threshold {
        Some(_) => format!(
            "до следующего уровня: <b>{}</b> сообщ.",
            activity.messages_to_next
        ),
        None => "максимальный уровень 🔥".to_string(),
    };
    let rank_line = match view.rank {
        Some(rank) => format!(
            "🏅 <b>Место в топе:</b> #{} из {}",
            rank.rank, rank.total
        ),
        None => "🏅 <b>Место в топе:</b> <i>пока нет</i>".to_string(),
    };

    let snow_line = if view.snow_earned != view.snowflakes {
        format!(
            "❄️ <b>Снежинки:</b> {} · всего заработано: {}",
            view.snowflakes, view.snow_earned
        )
    } else {
        format!("❄️ <b>Снежинки:</b> {}", view.snowflakes)
    };

    let days_line = match days_in_chat(view.first_seen, now) {
        Some(0) => {
            let since = chrono::DateTime::from_timestamp(view.first_seen, 0)
                .map(|dt| format!(" <i>(с {})</i>", dt.format("%d.%m.%Y")))
                .unwrap_or_default();
            format!("📅 <b>В чате:</b> меньше дня{}", since)
        }
        Some(days) => {
            let since = chrono::DateTime::from_timestamp(view.first_seen, 0)
                .map(|dt| format!(" <i>(с {})</i>", dt.format("%d.%m.%Y")))
                .unwrap_or_default();
            format!("📅 <b>В чате:</b> {} дн.{}", days, since)
        }
        None => "📅 <b>В чате:</b> —".to_string(),
    };

    let badge_stats = BadgeStats {
        grinch_solved: view.riddles_solved,
        coins: view.coins,
        winter_points: view.snow_earned,
        owned_titles: view.owned_titles,
        reputation: view.reputation,
        messages: view.messages,
        trusted: view.trusted,
    };
    let badges = compute_badges(&badge_stats);
    let unlocked_count = badges.iter().filter(|b| b.unlocked).count();
    let mut badges_block = format!(
        "🏅 <b>Достижения:</b> {}/{}\n",
        unlocked_count,
        badges.len()
    );
    for badge in &badges {
        if badge.unlocked {
            badges_block.push_str(&format!(
                "✅ {} <b>{}</b>\n",
                badge.icon, badge.title
            ));
        }
    }
    for badge in &badges {
        if !badge.unlocked {
            badges_block.push_str(&format!(
                "🔒 {} <b>{}</b> — <i>{}</i>\n",
                badge.icon, badge.title, badge.requirement
            ));
        }
    }

    format!(
        "👤 <b>ПРОФИЛЬ УЧАСТНИКА</b>\n\
         ━━━━━━━━━━━━━━━━━━━━\n\
         {}{}\n\
         🆔 <code>{}</code>\n\
         {}\
         \n\
         📈 <b>Уровень активности:</b> {}/{} · {}\n\
         {} <code>{}%</code> · {}\n\
         💬 <b>Сообщений:</b> {}\n\
         {}\n\
         💰 <b>Монеты:</b> {}\n\
         {}\n\
         🌟 <b>Репутация:</b> {}\n\
         🎯 <b>Загадок решено:</b> {}\n\
         {}\n\
         \n\
         {}\
         💡 <i>Сказать спасибо: /thanks в ответ на сообщение или /thanks @username.</i>",
        user_link,
        username_part,
        view.user_id,
        title_line,
        activity.level,
        MAX_ACTIVITY_LEVEL,
        html_escape(activity.title),
        progress_bar(activity.percent),
        activity.percent,
        next_line,
        view.messages,
        rank_line,
        view.coins,
        snow_line,
        view.reputation,
        view.riddles_solved,
        days_line,
        badges_block,
    )
}

/// Разбирает команду профиля и возвращает строку аргументов.
/// Поддерживает `/profile`, `/профиль`, `/me`, `/проф`, `/я` (в т.ч. с
/// `@botname` и `!`-префиксом). `None` — это не команда профиля.
pub fn parse_profile_command(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (head, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (trimmed, ""),
    };
    let cmd = head.split('@').next().unwrap_or(head).to_lowercase();
    if matches!(
        cmd.as_str(),
        "/profile" | "/профиль" | "/me" | "/проф" | "/я" | "!профиль" | "!profile"
    ) {
        Some(rest.to_string())
    } else {
        None
    }
}

/// Достаёт первый `@username` из аргументов команды.
pub fn first_mention(args: &str) -> Option<String> {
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

    // Профиль бота в группе доступен только как ошибка — распознаём по username.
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

async fn send_profile_error(bot: &Bot, msg: &Message, text: String) {
    let _ = bot
        .send_message_auto(msg.chat.id, text)
        .parse_mode(ParseMode::Html)
        .disable_notification(true)
        .await;
}

/// Обрабатывает `/profile` / `/профиль` / `/me`. Возвращает `false`, если
/// это не команда профиля; `true` — команда обработана (карточка или
/// короткая ошибка отправлены через автоудаление).
pub async fn handle_profile_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
) -> bool {
    let _ = cfg;
    let Some(from_user) = msg.from.as_ref() else {
        return false;
    };
    if from_user.is_bot {
        return false;
    }
    let Some(args) = parse_profile_command(msg.text().unwrap_or("")) else {
        return false;
    };

    let is_group = msg.chat.is_group() || msg.chat.is_supergroup();
    let reply_target = if is_group {
        msg.reply_to_message()
            .and_then(|reply| reply.from.as_ref())
            .map(target_from_user)
    } else {
        None
    };
    let mention = first_mention(&args);

    let target = match (reply_target, mention) {
        (Some(target), _) if !target.is_bot => target,
        (_, Some(clean)) => match resolve_mention(bot, msg, db, &clean).await {
            Some(target) => target,
            None => {
                send_profile_error(
                    bot,
                    msg,
                    format!(
                        "🔍 Не нашёл участника <b>@{}</b> в базе чата.\n\
                         <i>Попробуй ответить на его сообщение или проверить username.</i>",
                        html_escape(&truncate_chars(&clean, 40))
                    ),
                )
                .await;
                return true;
            }
        },
        // Ответ на сообщение бота без явного @username.
        (Some(target), None) => target,
        (None, None) => target_from_user(from_user),
    };

    if target.is_bot {
        send_profile_error(
            bot,
            msg,
            "🤖 <b>Профиль бота недоступен.</b>\n<i>Выбери участника чата: ответь на его сообщение или укажи @username.</i>"
                .to_string(),
        )
        .await;
        return true;
    }

    let uid = target.id;
    let now = chrono::Utc::now().timestamp();

    // Короткий снимок состояния под read-lock; никаких await внутри блока.
    let (
        messages,
        first_seen,
        reputation,
        snow_earned,
        riddles_solved,
        owned_titles,
        active_title_key,
        trusted,
        rank,
    ) = {
        let data = db.data.read().await;
        (
            data.user_message_count.get(&uid).copied().unwrap_or(0),
            data.user_first_seen.get(&uid).copied().unwrap_or(0),
            data.reputation.get(&uid).copied().unwrap_or(0),
            data.winter_points.get(&uid).copied().unwrap_or(0),
            data.grinch_solved.get(&uid).copied().unwrap_or(0),
            data.snow_titles.get(&uid).map(|titles| titles.len()).unwrap_or(0),
            data.snow_active_title.get(&uid).cloned(),
            data.trusted_users.contains(&uid),
            rank_for_user(&data.user_message_count, uid),
        )
    };

    let active_title = active_title_key
        .as_deref()
        .and_then(snowshop::title_label)
        .map(|label| label.to_string());
    let coins = db.get_balance(uid).await;
    let snowflakes = db.get_snow_balance(uid).await;

    let view = ProfileView {
        user_id: uid,
        display_name: target.display_name,
        username: target.username,
        messages,
        coins,
        snowflakes,
        snow_earned,
        reputation,
        riddles_solved,
        first_seen,
        rank,
        active_title,
        owned_titles,
        trusted,
    };
    let card = render_profile_card(&view, now);
    let _ = bot
        .send_message_auto(msg.chat.id, card)
        .parse_mode(ParseMode::Html)
        .disable_notification(true)
        .await;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(pairs: &[(u64, u32)]) -> HashMap<u64, u32> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn activity_level_one_starts_at_zero() {
        let info = activity_info(0);
        assert_eq!(info.level, 1);
        assert_eq!(info.title, "Новичок");
        assert_eq!(info.next_threshold, Some(10));
        assert_eq!(info.messages_to_next, 10);
        assert_eq!(info.percent, 0);
    }

    #[test]
    fn activity_levels_cross_thresholds() {
        assert_eq!(activity_info(9).level, 1);
        assert_eq!(activity_info(9).messages_to_next, 1);
        assert_eq!(activity_info(9).percent, 90);
        assert_eq!(activity_info(10).level, 2);
        assert_eq!(activity_info(10).title, "Читатель");
        assert_eq!(activity_info(30).level, 3);
        assert_eq!(activity_info(70).level, 4);
        assert_eq!(activity_info(150).level, 5);
        assert_eq!(activity_info(300).level, 6);
        assert_eq!(activity_info(600).level, 7);
        assert_eq!(activity_info(1000).level, 8);
        assert_eq!(activity_info(1000).title, "Ветеран чата");
        assert_eq!(activity_info(2000).level, 9);
        assert_eq!(activity_info(5000).level, 10);
    }

    #[test]
    fn activity_max_level_is_complete() {
        let info = activity_info(5000);
        assert_eq!(info.level, MAX_ACTIVITY_LEVEL);
        assert_eq!(info.title, "Легенда Апекса");
        assert_eq!(info.next_threshold, None);
        assert_eq!(info.messages_to_next, 0);
        assert_eq!(info.percent, 100);
        assert_eq!(activity_info(999_999).level, 10);
        assert_eq!(activity_info(999_999).percent, 100);
    }

    #[test]
    fn activity_progress_stays_in_range() {
        for messages in [0u32, 1, 9, 10, 29, 30, 600, 1000, 4999, 5000, 100_000] {
            let info = activity_info(messages);
            assert!((1..=MAX_ACTIVITY_LEVEL).contains(&info.level));
            assert!(info.percent <= 100);
        }
    }

    #[test]
    fn progress_bar_edges() {
        assert_eq!(progress_bar(0), "▱▱▱▱▱▱▱▱▱▱");
        assert_eq!(progress_bar(100), "▰▰▰▰▰▰▰▰▰▰");
        assert_eq!(progress_bar(50), "▰▰▰▰▰▱▱▱▱▱");
        assert_eq!(progress_bar(250), progress_bar(100));
    }

    #[test]
    fn rank_sorts_descending_with_user_id_tiebreak() {
        let map = counts(&[(10, 50), (20, 100), (30, 50), (40, 7)]);
        assert_eq!(rank_for_user(&map, 20), Some(RankInfo { rank: 1, total: 4 }));
        assert_eq!(rank_for_user(&map, 10), Some(RankInfo { rank: 2, total: 4 }));
        assert_eq!(rank_for_user(&map, 30), Some(RankInfo { rank: 3, total: 4 }));
        assert_eq!(rank_for_user(&map, 40), Some(RankInfo { rank: 4, total: 4 }));
    }

    #[test]
    fn rank_excludes_zero_message_users() {
        let map = counts(&[(1, 5), (2, 0), (3, 2)]);
        assert_eq!(rank_for_user(&map, 1), Some(RankInfo { rank: 1, total: 2 }));
        assert_eq!(rank_for_user(&map, 3), Some(RankInfo { rank: 2, total: 2 }));
        assert_eq!(rank_for_user(&map, 2), None);
        assert_eq!(rank_for_user(&map, 999), None);
        assert_eq!(rank_for_user(&HashMap::new(), 1), None);
    }

    #[test]
    fn all_badges_locked_for_newbie() {
        let badges = compute_badges(&BadgeStats::default());
        assert_eq!(badges.len(), 8);
        assert!(badges.iter().all(|b| !b.unlocked));
        let titles: Vec<&str> = badges.iter().map(|b| b.title).collect();
        assert_eq!(
            titles,
            vec![
                "Охотник за загадками",
                "Легенда загадок",
                "Богач",
                "Снежный",
                "Титулованный",
                "Хранитель чата",
                "Ветеран",
                "Проверенный",
            ]
        );
    }

    #[test]
    fn badges_unlock_at_thresholds() {
        let unlocked_titles = |stats: &BadgeStats| -> Vec<&'static str> {
            compute_badges(stats)
                .into_iter()
                .filter(|b| b.unlocked)
                .map(|b| b.title)
                .collect()
        };

        assert_eq!(
            unlocked_titles(&BadgeStats { grinch_solved: 1, ..Default::default() }),
            vec!["Охотник за загадками"]
        );
        assert_eq!(
            unlocked_titles(&BadgeStats { grinch_solved: 10, ..Default::default() }),
            vec!["Охотник за загадками", "Легенда загадок"]
        );
        assert_eq!(
            unlocked_titles(&BadgeStats { coins: 1000, ..Default::default() }),
            vec!["Богач"]
        );
        assert!(unlocked_titles(&BadgeStats { coins: 999, ..Default::default() }).is_empty());
        assert_eq!(
            unlocked_titles(&BadgeStats { winter_points: 100, ..Default::default() }),
            vec!["Снежный"]
        );
        assert_eq!(
            unlocked_titles(&BadgeStats { owned_titles: 1, ..Default::default() }),
            vec!["Титулованный"]
        );
        assert_eq!(
            unlocked_titles(&BadgeStats { reputation: 10, ..Default::default() }),
            vec!["Хранитель чата"]
        );
        assert!(unlocked_titles(&BadgeStats { reputation: 9, ..Default::default() }).is_empty());
        assert_eq!(
            unlocked_titles(&BadgeStats { messages: 1000, ..Default::default() }),
            vec!["Ветеран"]
        );
        assert_eq!(
            unlocked_titles(&BadgeStats { trusted: true, ..Default::default() }),
            vec!["Проверенный"]
        );
    }

    #[test]
    fn all_badges_can_unlock_together() {
        let stats = BadgeStats {
            grinch_solved: 10,
            coins: 5000,
            winter_points: 500,
            owned_titles: 2,
            reputation: 42,
            messages: 5000,
            trusted: true,
        };
        let badges = compute_badges(&stats);
        assert_eq!(badges.iter().filter(|b| b.unlocked).count(), 8);
    }

    #[test]
    fn days_in_chat_handles_unknown_and_zero() {
        assert_eq!(days_in_chat(0, 1_000_000), None);
        let now = 1_800_000_000;
        assert_eq!(days_in_chat(now - 12 * 86_400, now), Some(12));
        assert_eq!(days_in_chat(now, now), Some(0));
        assert_eq!(days_in_chat(now + 500, now), Some(0));
    }

    #[test]
    fn parse_profile_command_aliases() {
        assert_eq!(parse_profile_command("/profile"), Some(String::new()));
        assert_eq!(parse_profile_command("/profile @user"), Some("@user".to_string()));
        assert_eq!(parse_profile_command("/профиль"), Some(String::new()));
        assert_eq!(parse_profile_command("/me"), Some(String::new()));
        assert_eq!(
            parse_profile_command("/profile@ApexBot @user"),
            Some("@user".to_string())
        );
        assert_eq!(parse_profile_command("  /профиль@bot  "), Some(String::new()));
        assert_eq!(parse_profile_command("/profiled"), None);
        assert_eq!(parse_profile_command("profile"), None);
        assert_eq!(parse_profile_command("/start"), None);
        assert_eq!(parse_profile_command(""), None);
    }

    #[test]
    fn first_mention_extracts_clean_username() {
        assert_eq!(first_mention("@user"), Some("user".to_string()));
        assert_eq!(first_mention("привет @User_123, как дела"), Some("User_123".to_string()));
        assert_eq!(first_mention("без упоминаний"), None);
        assert_eq!(first_mention("@"), None);
    }

    fn sample_view(now: i64) -> ProfileView {
        ProfileView {
            user_id: 42,
            display_name: "<b>Иван</b>".to_string(),
            username: Some("ivan".to_string()),
            messages: 47,
            coins: 1234,
            snowflakes: 56,
            snow_earned: 120,
            reputation: 12,
            riddles_solved: 2,
            first_seen: now - 12 * 86_400,
            rank: Some(RankInfo { rank: 2, total: 10 }),
            active_title: Some("❄️ Снегирь".to_string()),
            owned_titles: 1,
            trusted: true,
        }
    }

    #[test]
    fn profile_card_contains_stats_and_escapes_html() {
        let now = 1_800_000_000;
        let card = render_profile_card(&sample_view(now), now);

        assert!(card.contains("&lt;b&gt;Иван&lt;/b&gt;"));
        assert!(!card.contains("<b>Иван</b>"));
        assert!(card.contains("tg://user?id=42"));
        assert!(card.contains("@ivan"));
        assert!(card.contains("<code>42</code>"));
        assert!(card.contains("❄️ Снегирь"));
        assert!(card.contains("Уровень активности:</b> 3/10 · Участник"));
        assert!(card.contains("Сообщений:</b> 47"));
        assert!(card.contains("#2 из 10"));
        assert!(card.contains("Монеты:</b> 1234"));
        assert!(card.contains("Снежинки:</b> 56 · всего заработано: 120"));
        assert!(card.contains("Репутация:</b> 12"));
        assert!(card.contains("Загадок решено:</b> 2"));
        assert!(card.contains("В чате:</b> 12 дн."));
        assert!(card.contains("Достижения:</b> 6/8"));
        assert!(card.contains("✅ 🎯 <b>Охотник за загадками</b>"));
        assert!(card.contains("🔒 🏆 <b>Легенда загадок</b>"));
        assert!(card.contains("🔒 💬 <b>Ветеран</b>"));
        assert!(card.contains("✅ 🛡️ <b>Проверенный</b>"));
    }

    #[test]
    fn profile_card_handles_newbie_without_title_or_rank() {
        let now = 1_800_000_000;
        let view = ProfileView {
            user_id: 7,
            display_name: "Новичок".to_string(),
            username: None,
            messages: 0,
            coins: 100,
            snowflakes: 0,
            snow_earned: 0,
            reputation: 0,
            riddles_solved: 0,
            first_seen: 0,
            rank: None,
            active_title: None,
            owned_titles: 0,
            trusted: false,
        };
        let card = render_profile_card(&view, now);
        assert!(card.contains("Уровень активности:</b> 1/10 · Новичок"));
        assert!(card.contains("Место в топе:</b> <i>пока нет</i>"));
        assert!(card.contains("В чате:</b> —"));
        assert!(!card.contains("Титул:"));
        assert!(card.contains("Достижения:</b> 0/8"));
        assert!(!card.contains("✅"));
    }

    #[test]
    fn profile_card_stays_under_telegram_limit() {
        let now = 1_800_000_000;
        let long_name = "ОченьДлинноеИмя".repeat(40);
        let view = ProfileView {
            user_id: 9_999_999_999,
            display_name: long_name,
            username: Some("x".repeat(100)),
            messages: 999_999,
            coins: i64::MAX,
            snowflakes: 999_999,
            snow_earned: 999_999,
            reputation: i64::MAX,
            riddles_solved: 999_999,
            first_seen: 1,
            rank: Some(RankInfo { rank: 999_999, total: 999_999 }),
            active_title: Some("🎖".repeat(200)),
            owned_titles: 999,
            trusted: true,
        };
        let card = render_profile_card(&view, now);
        assert!(
            card.chars().count() < 4096,
            "карточка профиля слишком длинная: {} символов",
            card.chars().count()
        );
    }
}
