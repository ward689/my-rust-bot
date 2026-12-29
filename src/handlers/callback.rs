use crate::config::Config;
use crate::db::{AdminEconomyOp, Database, PendingAction};
use crate::games::{get_snake_keyboard, render_snake_board};
use crate::handlers::group::{
    build_ad_whitelist_keyboard, build_god_audit_keyboard, build_god_backup_keyboard,
    build_god_drop_keyboard, build_god_imm_keyboard, build_god_mode_keyboard,
    build_god_roles_keyboard, build_god_shield_keyboard, build_god_events_keyboard,
    build_group_user_keyboard,
    build_help_keyboard, build_role_perms_keyboard, build_shop_keyboard,
    build_whitelist_channels_keyboard, is_owner_check, refresh_admin_panel,
    render_ad_whitelist_text, render_god_audit_text, render_god_backup_text,
    render_god_drop_text, render_god_imm_text, render_god_mode_text, render_god_events_text,
    render_god_roles_view, render_god_shield_text, render_help_admins_text,
    render_help_main_text, render_help_report_text, render_help_shop_text,
    render_help_users_text, render_role_perms_text, render_shop_main_text,
    render_user_menu_text, render_whitelist_channels_text,
    build_god_vision_keyboard, render_god_vision_text,
    build_ai_tuning_keyboard, render_ai_tuning_text,
    build_ai_feedback_list_keyboard, render_ai_feedback_list_text, format_ai_cat_mode,
    render_ai_accuracy_report_text,
    build_god_hq_keyboard, render_god_hq_text,
    build_god_pc_keyboard, collect_pc_status_text,
    build_god_rollback_keyboard, render_god_rollback_text,
    count_recent_chat_msgs, take_rollback_targets,
    build_single_role_cfg_keyboard, render_single_role_cfg_text,
    peek_pending_mute_actor, take_pending_mute, format_duration,
    launch_kino_tender_winner, render_announce_target_picker, sync_all_whitelisted_channels,
};
use crate::handlers::private::send_main_menu;
use rand::Rng;
use std::time::Duration;
use chrono::{DateTime, Utc};
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{CallbackQuery, ChatPermissions, InlineKeyboardButton, InlineKeyboardMarkup, ParseMode, UserId};

fn extract_logged_quote(html: &str) -> Option<String> {
    let start_tag = if let Some(p) = html.find("<blockquote expandable>") {
        p + "<blockquote expandable>".len()
    } else if let Some(p) = html.find("<blockquote>") {
        p + "<blockquote>".len()
    } else {
        return None;
    };
    let rest = &html[start_tag..];
    let end = rest.find("</blockquote>")?;
    let raw = &rest[..end];
    let unescaped = raw
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let clean = unescaped.trim().to_string();
    if clean.is_empty() || clean.contains("[пусто") {
        None
    } else {
        Some(clean)
    }
}

pub fn build_music_player_keyboard(cid: i64, is_playing: bool, is_public_dj: bool, is_8d: bool, has_seek: bool) -> InlineKeyboardMarkup {
    let pause_label = if is_playing { "⏸️ Пауза" } else { "▶️ Возобновить" };
    let dj_btn_label = if is_public_dj { "🔒 Закрыть доступ" } else { "🔓 Поделиться доступом" };
    let d8_btn_label = if is_8d { "🎧 8D: ВКЛ (🟢)" } else { "🎧 8D: ВЫКЛ (⚪)" };

    let mut rows = Vec::new();

    if has_seek {
        rows.push(vec![
            InlineKeyboardButton::callback("⏪ -5с", format!("music_seek_-5_{}", cid)),
            InlineKeyboardButton::callback("⏩ +5с", format!("music_seek_5_{}", cid)),
            InlineKeyboardButton::callback("⏩ +30с", format!("music_seek_30_{}", cid)),
        ]);
    }

    rows.push(vec![
        InlineKeyboardButton::callback(pause_label, format!("music_pause_{}", cid)),
        InlineKeyboardButton::callback("⏹️ Стоп", format!("music_stop_{}", cid)),
        InlineKeyboardButton::callback("⏭️ Пропустить", format!("music_skip_{}", cid)),
    ]);

    rows.push(vec![
        InlineKeyboardButton::callback("🔉 -10%", format!("music_voldown_{}", cid)),
        InlineKeyboardButton::callback("🔊 +10%", format!("music_volup_{}", cid)),
        InlineKeyboardButton::callback("📋 Очередь", format!("music_queue_{}", cid)),
    ]);

    rows.push(vec![
        InlineKeyboardButton::callback(d8_btn_label, format!("music_toggle8d_{}", cid)),
        InlineKeyboardButton::callback(dj_btn_label, format!("music_toggledj_{}", cid)),
    ]);

    rows.push(vec![
        InlineKeyboardButton::callback("🔄 Обновить консоль", format!("music_refresh_{}", cid)),
    ]);

    InlineKeyboardMarkup::new(rows)
}

pub fn render_music_player_text(title: &str, requested_by: &str, is_playing: bool, volume: u32, is_public_dj: bool, is_8d: bool, is_video: bool, media_type: &str) -> String {
    let (header, type_icon) = match media_type {
        "movie" => ("🍿 <b>APEX CINEMA · КИНОЗАЛ 24/7</b> 🎬", "🍿 <b>Фильм:</b>"),
        "serial" => ("📺 <b>APEX CINEMA · СЕРИАЛЫ</b> 🍿", "📺 <b>Сериал:</b>"),
        _ if is_video => ("🎬 <b>APEX STREAM · ВИДЕОПОТОК</b> 📺", "🎬 <b>Видео:</b>"),
        _ => ("🎧 <b>APEX DJ · МУЗЫКА В ВОЙСЕ</b> 🎶", "🎵 <b>Трек:</b>"),
    };
    let status_str = if is_playing { "🟢 В эфире" } else { "⏸️ Пауза" };
    let dj_status_str = if media_type == "movie" || media_type == "serial" {
        "🍿 Открыто для всех"
    } else if is_public_dj {
        "🔓 Общий DJ-пульт"
    } else {
        "🔒 Автор и админы"
    };
    let d8_status_str = if is_8d { "🟢 8D Surround" } else { "⚫ Обычный" };
    format!(
        "{}\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>╭ {} <code>{}</code>\n\
        ├ 👤 <b>Запустил:</b> {}\n\
        ╰ 🎙️ <b>Ассистент:</b> @apexmusic12</blockquote>\n\
        ▶️ <b>Статус:</b> {} · 🔊 <b>Громкость:</b> <code>{}%</code>\n\
        🌀 <b>Звук:</b> {} · 👥 <b>Пульт:</b> {}\n\n\
        🎛️ <i>Управление воспроизведением:</i>",
        header,
        type_icon,
        crate::handlers::group::html_escape(title),
        requested_by,
        status_str,
        volume,
        d8_status_str,
        dj_status_str
    )
}

fn admin_confirm_spec(action: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match action {
        "freeze" => Some((
            "❄️ <b>Заморозить чат?</b>",
            "Участники не смогут писать в чате, пока ты вручную не нажмёшь «Разморозить».",
            "❄️ Да, заморозить",
        )),
        "lockdown" => Some((
            "🔒 <b>Включить локдаун чата?</b>",
            "Писать в чате смогут только администраторы, пока локдаун не будет снят.",
            "🔒 Да, включить локдаун",
        )),
        "captcha" => Some((
            "🧩 <b>Выдать ручную капчу?</b>",
            "Следующим шагом бот попросит в личке @username или ID участника. Ему придёт капча на 60 секунд.",
            "🧩 Да, выдать капчу",
        )),
        "godmode" => Some((
            "⚡ <b>Войти в GOD MODE?</b>",
            "Откроется расширенный пульт управления чатом. Если сессия ещё не подтверждена, понадобится мастер-пароль.",
            "⚡ Да, войти в GOD MODE",
        )),
        "massclown" => Some((
            "😈 <b>Снять всех клоунов?</b>",
            "Будут сняты активные клоун-моды у всех пользователей во всех чатах — клоун-мод в боте общий для всех чатов.",
            "😈 Да, снять всех",
        )),
        "massmutes" => Some((
            "🔊 <b>Размутить всех в этом чате?</b>",
            "Бот снимет все активные муты из базы и попробует вернуть участникам право писать в этом чате. Заморозка чата и локдаун при этом не снимаются.",
            "🔊 Да, размутить всех",
        )),
        "masswarns" => Some((
            "⚠️ <b>Снять все варны в этом чате?</b>",
            "Все предупреждения в этом чате будут удалены. Это действие необратимо.",
            "⚠️ Да, снять все варны",
        )),
        "massunfreeze" => Some((
            "🔥 <b>Разморозить чат и снять локдаун?</b>",
            "Бот вернёт участникам право писать и отключит локдаун в этом чате.",
            "🔥 Да, снять ограничения",
        )),
        "massreset" => Some((
            "🧹 <b>Полный сброс всех наказаний?</b>",
            "В этом чате: снять муты и вернуть право писать, удалить варны, незавершённые голосования, снять локдаун и заморозку, выключить голосовой мьют. Глобально: снять всех клоунов, войс- и стикер-баны. Это необратимо.",
            "🧹 Да, сбросить всё",
        )),
        _ => None,
    }
}

fn admin_confirm_callback(action: &str, cid: i64) -> Option<String> {
    match action {
        "freeze" => Some(format!("admin_act_freeze_{}", cid)),
        "lockdown" => Some(format!("admin_toggle_lockdown_{}", cid)),
        "captcha" => Some(format!("admin_act_captcha_{}", cid)),
        "godmode" => Some(format!("admin_act_godmode_{}", cid)),
        "massclown" => Some(format!("admin_mass_clear_clowns_{}", cid)),
        "massmutes" => Some(format!("admin_mass_unmute_all_{}", cid)),
        "masswarns" => Some(format!("admin_mass_reset_warns_{}", cid)),
        "massunfreeze" => Some(format!("admin_mass_unfreeze_{}", cid)),
        "massreset" => Some(format!("admin_mass_reset_all_{}", cid)),
        _ => None,
    }
}

async fn start_admin_economy_flow(
    bot: &Bot,
    db: &Database,
    user_id: u64,
    cid: i64,
    op: AdminEconomyOp,
) {
    let (title, question) = match op {
        AdminEconomyOp::TakeCoins => ("СПИСАНИЕ МОНЕТ", "У кого списать монеты?"),
        AdminEconomyOp::GiveSnowflakes => ("ВЫДАЧА СНЕЖИНОК", "Кому начислить снежинки?"),
        AdminEconomyOp::TakeSnowflakes => ("СПИСАНИЕ СНЕЖИНОК", "У кого списать снежинки?"),
        AdminEconomyOp::GiveTitle => ("ВЫДАЧА ТИТУЛА", "Кому выдать титул?"),
    };
    db.set_pending_action(
        user_id,
        PendingAction::WaitingForAdminEconomyTarget {
            target_chat_id: cid,
            op,
        },
    )
    .await;
    let prompt = format!(
        "🛠 <b>{}</b>\n\
         ━━━━━━━━━━━━━━━\n\
         👤 <b>Шаг 1 из 2.</b> {}\n\n\
         Отправьте <b>@username</b> получателя или его <b>числовой Telegram ID</b>.\n\
         <i>Для отмены напишите «отмена».</i>",
        title, question
    );
    let _ = bot
        .send_message_auto(teloxide::types::ChatId(user_id as i64), prompt)
        .parse_mode(ParseMode::Html)
        .await;
}

fn default_member_permissions() -> teloxide::types::ChatPermissions {
    teloxide::types::ChatPermissions::SEND_MESSAGES
        | teloxide::types::ChatPermissions::SEND_MEDIA_MESSAGES
        | teloxide::types::ChatPermissions::SEND_OTHER_MESSAGES
        | teloxide::types::ChatPermissions::ADD_WEB_PAGE_PREVIEWS
}

pub async fn handle_callback_query(
    bot: Bot,
    q: CallbackQuery,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    let mut data = match &q.data {
        Some(d) => d.clone(),
        None => return Ok(()),
    };

    let user_id = q.from.id.0;
    let chat_id = match q.message.as_ref() {
        Some(m) => m.chat().id,
        None => return Ok(()),
    };

    let message_id = match q.message.as_ref() {
        Some(m) => m.id(),
        None => return Ok(()),
    };

    // ❄️ Снежная лавка (зимняя валюта за загадки и ивенты)
    if data.starts_with("snowshop_") {
        return crate::snowshop::handle_callback(bot, q, db, data).await;
    }

    if data.starts_with("advent_") {
        return crate::advent::handle_callback(bot, q, db, data).await;
    }

    if data.starts_with("cs_") {
        return crate::child_safety::handle_callback(bot, q, db, cfg, data).await;
    }

    if data.starts_with("idea_") {
        return crate::ideas::handle_callback(bot, q, db, cfg, data).await;
    }

    if data.starts_with("casino_") {
        return crate::casino::handle_callback(bot, q, db, cfg, data).await;
    }

    if data.starts_with("event_")
        && crate::events::handle_callback(&bot, &q, &db, &cfg, &data).await
    {
        return Ok(());
    }

    if data.starts_with("market_")
        && crate::market::handle_callback(&bot, &q, &db, &cfg, &data).await
    {
        return Ok(());
    }

    if data.starts_with("admin_birthday")
        && crate::birthdays::handle_callback(&bot, &q, &db, &cfg, &data).await
    {
        return Ok(());
    }

    if data.starts_with("cmdr_")
        && crate::commander::handle_callback(&bot, &q, &db, &cfg, &http_client, &data).await
    {
        return Ok(());
    }

    if data.starts_with("apexid_")
        && crate::apex_id::handle_callback(&bot, &q, &db, &cfg, &data).await
    {
        return Ok(());
    }

    // ⚠️ Двухшаговое подтверждение опасных действий админ-панели.
    if let Some(rest) = data.strip_prefix("admin_confirm_req_") {
        if let Some((action, cid_s)) = rest.split_once('_') {
            if let (Ok(cid), Some((question, details, button_label))) =
                (cid_s.parse::<i64>(), admin_confirm_spec(action))
            {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot
                        .answer_callback_query(q.id)
                        .text("⛔ Только для администрации чата!")
                        .show_alert(true)
                        .await;
                    return Ok(());
                }
                let text = format!(
                    "⚠️ <b>ПОДТВЕРДИ ДЕЙСТВИЕ</b>\n\
                     ━━━━━━━━━━━━━━━━━━━━\n\n\
                     {}\n\n\
                     <blockquote>{}</blockquote>\n\n\
                     <i>Это защита от случайного нажатия. Выбери «Да» или «Отмена».</i>",
                    question, details
                );
                let kb = InlineKeyboardMarkup::new(vec![
                    vec![InlineKeyboardButton::callback(
                        button_label,
                        format!("admin_confirm_exec_{}_{}", action, cid),
                    )],
                    vec![InlineKeyboardButton::callback(
                        "↩️ Отмена",
                        format!("admin_confirm_cancel_{}", cid),
                    )],
                ]);
                let _ = bot
                    .edit_message_text(chat_id, message_id, text)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(kb)
                    .await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_confirm_cancel_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Только для администрации чата!")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("↩️ Действие отменено").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_confirm_exec_") {
        if let Some((action, cid_s)) = rest.split_once('_') {
            if let Ok(cid) = cid_s.parse::<i64>() {
                if let Some(original) = admin_confirm_callback(action, cid) {
                    data = original;
                } else {
                    let _ = bot
                        .answer_callback_query(q.id)
                        .text("⚠️ Неизвестное действие для подтверждения.")
                        .show_alert(true)
                        .await;
                    return Ok(());
                }
            }
        }
    }

    // 0. Quick No-op Handler
    if data == "noop" {
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    // 0.5. Log Channel Interactive Quick Actions (lg_<action>_<cid>_<uid>)
    if let Some(rest) = data.strip_prefix("lg_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            let act = parts[0];
            if let (Ok(cid), Ok(uid)) = (parts[1].parse::<i64>(), parts[2].parse::<u64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot
                        .answer_callback_query(q.id)
                        .text("⛔ Кнопки логов доступны только администрации!")
                        .show_alert(true)
                        .await;
                    return Ok(());
                }

                let admin_label = q
                    .from
                    .username
                    .as_ref()
                    .map(|u| format!("@{}", u))
                    .unwrap_or_else(|| q.from.first_name.clone());

                let default_perms = teloxide::types::ChatPermissions::SEND_MESSAGES
                    | teloxide::types::ChatPermissions::SEND_MEDIA_MESSAGES
                    | teloxide::types::ChatPermissions::SEND_OTHER_MESSAGES
                    | teloxide::types::ChatPermissions::ADD_WEB_PAGE_PREVIEWS;

                let (verdict_line, status_pill, toast_msg) = match act {
                    "unmute" => {
                        let _ = bot
                            .restrict_chat_member(
                                teloxide::types::ChatId(cid),
                                teloxide::types::UserId(uid),
                                default_perms,
                            )
                            .await;
                        db.remove_active_mute(cid, uid).await;
                        if let Some(orig_html) = crate::logger::get_cached_log_html(chat_id.0, message_id.0) {
                            if let Some(quoted) = extract_logged_quote(&orig_html) {
                                if !quoted.starts_with('[') {
                                    db.add_ai_feedback_example(
                                        quoted.clone(),
                                        false,
                                        "Ложное срабатывание (отмечено админом)".to_string(),
                                    )
                                    .await;
                                    let existing_wl = db.get_chat(cid).await.map(|c| c.custom_ai_whitelist_words).unwrap_or_default();
                                    if let Some((word, hits)) = db.record_false_positive_words(&quoted, &existing_wl).await {
                                        let suggest_kb = InlineKeyboardMarkup::new(vec![vec![
                                            InlineKeyboardButton::callback(
                                                format!("🏷️ Добавить «{}» в исключения", word),
                                                format!("ai_autowl_add_{}_{}", cid, word),
                                            ),
                                        ]]);
                                        let _ = bot.send_message_auto(
                                            teloxide::types::ChatId(user_id as i64),
                                            format!(
                                                "🧬 <b>[САМООБУЧЕНИЕ ИИ]</b>\n\nСлово <code>{}</code> уже <b>{}</b> раз(а) попадало в ложные срабатывания.\nДобавить его в <b>Слова-исключения</b> этого чата?",
                                                crate::handlers::group::html_escape(&word),
                                                hits
                                            ),
                                        ).parse_mode(ParseMode::Html).reply_markup(suggest_kb).await;
                                    }
                                }
                            }
                        }
                        (
                            "🟢 <b>ВЕРДИКТ: Ложное срабатывание · Мут снят</b>",
                            "✅ Ложное · Размучен",
                            "🔊 Мут снят, пример добавлен в обучение ИИ!",
                        )
                    }
                    "unban" => {
                        let _ = bot
                            .unban_chat_member(
                                teloxide::types::ChatId(cid),
                                teloxide::types::UserId(uid),
                            )
                            .await;
                        (
                            "🕊️ <b>ВЕРДИКТ: Разбан · Ошибочная блокировка снята</b>",
                            "🕊️ Разбанен",
                            "🕊️ Пользователь разбанен!",
                        )
                    }
                    "mute1h" => {
                        let until_ts = chrono::Utc::now().timestamp() + 3600;
                        let mut req = bot.restrict_chat_member(
                            teloxide::types::ChatId(cid),
                            teloxide::types::UserId(uid),
                            teloxide::types::ChatPermissions::empty(),
                        );
                        if let Some(dt) = chrono::DateTime::from_timestamp(until_ts, 0) {
                            req = req.until_date(dt);
                        }
                        let _ = req.await;
                        db.record_mute(cid, uid, &format!("ID {}", uid), until_ts).await;
                        if let Some(orig_html) = crate::logger::get_cached_log_html(chat_id.0, message_id.0) {
                            if let Some(quoted) = extract_logged_quote(&orig_html) {
                                if !quoted.starts_with('[') {
                                    db.add_ai_feedback_example(
                                        quoted,
                                        true,
                                        "Подтверждено модератором (Мут 1ч)".to_string(),
                                    )
                                    .await;
                                }
                            }
                        }
                        (
                            "⏳ <b>ЭСКАЛАЦИЯ: Выдан мут на 1 час</b>",
                            "⏳ Мут 1ч выдан",
                            "⏳ Нарушителю выдан мут на 1 час, ИИ обучен!",
                        )
                    }
                    "ban" => {
                        let _ = bot
                            .ban_chat_member(
                                teloxide::types::ChatId(cid),
                                teloxide::types::UserId(uid),
                            )
                            .await;
                        db.remove_active_mute(cid, uid).await;
                        if let Some(orig_html) = crate::logger::get_cached_log_html(chat_id.0, message_id.0) {
                            if let Some(quoted) = extract_logged_quote(&orig_html) {
                                if !quoted.starts_with('[') {
                                    db.add_ai_feedback_example(
                                        quoted,
                                        true,
                                        "Подтверждённое нарушение (бан админом)".to_string(),
                                    )
                                    .await;
                                }
                            }
                        }
                        (
                            "🔨 <b>ЭСКАЛАЦИЯ: Выдан бан навсегда</b>",
                            "🔨 Забанен",
                            "🔨 Нарушитель забанен навсегда!",
                        )
                    }
                    "shield" => {
                        let _ = bot
                            .restrict_chat_member(
                                teloxide::types::ChatId(cid),
                                teloxide::types::UserId(uid),
                                default_perms,
                            )
                            .await;
                        db.remove_active_mute(cid, uid).await;
                        db.add_shield_user(uid).await;
                        if let Some(orig_html) = crate::logger::get_cached_log_html(chat_id.0, message_id.0) {
                            if let Some(quoted) = extract_logged_quote(&orig_html) {
                                if !quoted.starts_with('[') {
                                    db.add_ai_feedback_example(
                                        quoted,
                                        false,
                                        "Ложное срабатывание (Выдан Shield)".to_string(),
                                    )
                                    .await;
                                }
                            }
                        }
                        (
                            "🛡️ <b>ВЕРДИКТ: Выдан Shield · Фильтры отключены</b>",
                            "🛡️ Выдан Shield",
                            "🛡️ Пользователь добавлен под защиту Shield, ИИ учёл ошибку!",
                        )
                    }
                    _ => {
                        if let Some(orig_html) = crate::logger::get_cached_log_html(chat_id.0, message_id.0) {
                            if let Some(quoted) = extract_logged_quote(&orig_html) {
                                if !quoted.starts_with('[') {
                                    db.add_ai_feedback_example(
                                        quoted,
                                        true,
                                        "Подтверждённое нарушение (Верно)".to_string(),
                                    )
                                    .await;
                                }
                            }
                        }
                        (
                            "☑️ <b>ПРОВЕРЕНО: Действие подтверждено · ИИ обучен</b>",
                            "✔️ Подтверждено",
                            "✔️ Вердикт подтверждён и сохранён в память ИИ!",
                        )
                    }
                };

                crate::logger::mark_log_resolved(
                    &bot,
                    chat_id,
                    message_id,
                    verdict_line,
                    &admin_label,
                    status_pill,
                )
                .await;

                let _ = bot
                    .answer_callback_query(q.id)
                    .text(toast_msg)
                    .show_alert(false)
                    .await;
                return Ok(());
            }
        }
    }

    // ==========================================
    // ⚡ GOD MODE CALLBACKS (MASTER-PASSWORD CONTROL)
    // ==========================================

    if let Some(rest) = data.strip_prefix("admin_act_godmode_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }

            let is_auth = db.is_pm_authenticated(user_id).await;
            if !is_auth {
                db.set_pending_action(user_id, PendingAction::WaitingForGodPassword { target_chat_id: cid }).await;
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(user_id as i64),
                    "🔐 <b>[ВХОД В APEX GOD MODE]</b>\n\nВведите секретный мастер-пароль Создателя:\n<i>(Сообщение с паролем будет мгновенно удалено)</i>",
                ).parse_mode(ParseMode::Html).await;
                refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
                let _ = bot.answer_callback_query(q.id).text("🔐 Введите мастер-пароль в ЛС боту!").show_alert(true).await;
                return Ok(());
            }

            if let Some(chat) = db.get_chat(cid).await {
                let shield_count = db.get_shield_users().await.len();
                let snap = db.get_chat_snapshot(cid).await;
                let snap_info = if let Some(s) = snap {
                    chrono::DateTime::from_timestamp(s.created_at, 0)
                        .map(|dt| dt.format("%d.%m %H:%M").to_string())
                        .unwrap_or_else(|| "Создан".to_string())
                } else {
                    "Нет".to_string()
                };
                let is_q = db.is_admin_quarantine_active(cid).await;
                let auto_b = db.is_auto_backup_enabled(cid).await;

                let text = render_god_mode_text(
                    &chat.title,
                    shield_count,
                    &snap_info,
                    is_q,
                    auto_b,
                );
                let kb = build_god_mode_keyboard(cid, is_q);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).text("⚡ GOD MODE активирован!").await;
                return Ok(());
            }
        }
    }



    if let Some(rest) = data.strip_prefix("god_menu_riddles_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            if let Some(chat) = db.get_chat(cid).await {
                let text = render_god_events_text(&chat.title);
                let kb = build_god_events_keyboard(cid);
                let _ = bot.edit_message_text(chat_id, message_id, text)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(kb)
                    .await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    // GOD MODE: принудительный вызов загадки Гринча (любая / только 5 / только 6).
    if let Some(rest) = data.strip_prefix("god_riddle_grinch_") {
        if let Some((tag, cid_str)) = rest.rsplit_once('_') {
            if let Ok(cid) = cid_str.parse::<i64>() {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                    return Ok(());
                }
                let level = match tag {
                    "5" => Some(5u8),
                    "6" => Some(6u8),
                    _ => None,
                };
                let old = db.get_grinch_riddle(cid).await;
                match crate::grinch::post_forced_riddle(&bot, &db, cid, level).await {
                    Some(id) => {
                        if let Some(old) = old {
                            if old.message_id != 0 {
                                let _ = bot.delete_message(
                                    teloxide::types::ChatId(cid),
                                    teloxide::types::MessageId(old.message_id),
                                ).await;
                            }
                        }
                        let _ = bot.answer_callback_query(q.id)
                            .text(format!("🧩 Загадка #{} отправлена в чат", id))
                            .await;
                    }
                    None => {
                        let _ = bot.answer_callback_query(q.id)
                            .text("⚠️ Не удалось отправить загадку. Проверь права бота в чате.")
                            .show_alert(true)
                            .await;
                    }
                }
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_riddle_santa_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let old = db.get_active_santa_riddle(cid).await;
            if crate::winter::post_random_riddle(&bot, &db, cid).await {
                if let Some(old) = old {
                    if old.message_id != 0 {
                        let _ = bot.delete_message(
                            teloxide::types::ChatId(cid),
                            teloxide::types::MessageId(old.message_id),
                        ).await;
                    }
                }
                let _ = bot.answer_callback_query(q.id).text("🎅 Загадка Деда Мороза отправлена в чат").await;
            } else {
                let _ = bot.answer_callback_query(q.id)
                    .text("⚠️ Не удалось отправить загадку Деда Мороза.")
                    .show_alert(true)
                    .await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_santa_raid_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            if crate::winter::post_raid(&bot, &db, cid, chrono::Utc::now().timestamp()).await {
                let _ = bot.answer_callback_query(q.id).text("🎁 Рейд Деда Мороза отправлен в чат").await;
            } else {
                let _ = bot.answer_callback_query(q.id)
                    .text("⚠️ Не удалось отправить рейд Деда Мороза.")
                    .show_alert(true)
                    .await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_grinch_announce_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            if crate::grinch::send_announcement(&bot, &db, cid).await {
                let _ = bot.answer_callback_query(q.id).text("📢 Анонс Гринча отправлен в чат").await;
            } else {
                let _ = bot.answer_callback_query(q.id)
                    .text("⚠️ Не удалось отправить анонс Гринча.")
                    .show_alert(true)
                    .await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_grinch_reset_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            db.reset_grinch_solved_at(cid).await;
            let _ = bot.answer_callback_query(q.id)
                .text("♻️ Кулдаун Гринча сброшен. Можно вызывать следующую загадку.")
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("open_god_mode_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }

            if let Some(chat) = db.get_chat(cid).await {
                let shield_count = db.get_shield_users().await.len();
                let snap = db.get_chat_snapshot(cid).await;
                let snap_info = if let Some(s) = snap {
                    chrono::DateTime::from_timestamp(s.created_at, 0)
                        .map(|dt| dt.format("%d.%m %H:%M").to_string())
                        .unwrap_or_else(|| "Создан".to_string())
                } else {
                    "Нет".to_string()
                };
                let is_q = db.is_admin_quarantine_active(cid).await;
                let auto_b = db.is_auto_backup_enabled(cid).await;

                let text = render_god_mode_text(
                    &chat.title,
                    shield_count,
                    &snap_info,
                    is_q,
                    auto_b,
                );
                let kb = build_god_mode_keyboard(cid, is_q);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }



    if let Some(rest) = data.strip_prefix("god_menu_imm_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let immunes = db.get_all_holy_immunes().await;
            let text = render_god_imm_text(&immunes);
            let kb = build_god_imm_keyboard(cid, &immunes);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_imm_del_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                    return Ok(());
                }
                db.remove_holy_immunity(uid).await;
                let immunes = db.get_all_holy_immunes().await;
                let text = render_god_imm_text(&immunes);
                let kb = build_god_imm_keyboard(cid, &immunes);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).text("👑 Неприкасаемость успешно аннулирована!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_audit_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let report = db.get_admin_audit_report().await;
            let text = render_god_audit_text(&report);
            let kb = build_god_audit_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_vision_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Создателю и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_toggle_vision_photo_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| s.scan_photos = !s.scan_photos).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("📸 Анализ фото переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_toggle_vision_video_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| s.scan_videos = !s.scan_videos).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("🎥 Анализ видео переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_toggle_vision_vnote_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| s.scan_video_notes = !s.scan_video_notes).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("📹 Анализ кружков переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_toggle_vision_qr_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| s.scan_qr = !s.scan_qr).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("🏁 Сканирование QR переключено!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_toggle_vision_stickers_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| s.scan_stickers = !s.scan_stickers).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("🎭 Анализ стикеров переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_cycle_vision_act_") {
        if let Ok(cid) = rest.parse::<i64>() {
            db.update_vision_settings(|s| {
                s.action = match s.action.as_str() {
                    "mute_2m" => "delete_only".to_string(),
                    "delete_only" => "ban".to_string(),
                    _ => "mute_2m".to_string(),
                };
            }).await;
            let s = db.get_vision_settings().await;
            let (scanned, blocked) = db.get_vision_stats().await;
            let text = render_god_vision_text(&s, scanned, blocked);
            let kb = build_god_vision_keyboard(cid, &s);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text(format!("⚙️ Политика: {}", s.action)).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_act_amnesty_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let mutes = db.get_active_mutes(cid).await;
            let default_perms = teloxide::types::ChatPermissions::SEND_MESSAGES
                | teloxide::types::ChatPermissions::SEND_MEDIA_MESSAGES
                | teloxide::types::ChatPermissions::SEND_OTHER_MESSAGES
                | teloxide::types::ChatPermissions::ADD_WEB_PAGE_PREVIEWS;

            for (uid, _name, _until) in &mutes {
                let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), teloxide::types::UserId(*uid), default_perms).await;
                db.remove_active_mute(cid, *uid).await;
            }

            let _ = bot.send_message_auto(
                teloxide::types::ChatId(cid),
                "🕊️ <b>[ВСЕОБЩАЯ АМНИСТИЯ СОЗДАТЕЛЯ]</b>\nВсе ограничения и штрафбат полностью аннулированы!",
            ).parse_mode(ParseMode::Html).disable_notification(true).await;

            let log_cid = db.get_log_channel(cfg.log_channel_id).await;
            crate::logger::log_moderation(
                &bot, log_cid, "ВСЕОБЩАЯ АМНИСТИЯ", "🕊️", "Чат",
                &format!("Создатель ID {}", user_id), "Все участники",
                "—", "Амнистия через GOD MODE", false,
            ).await;

            let _ = bot.answer_callback_query(q.id).text(format!("🕊️ Амнистия проведена! Размучено: {} чел.", mutes.len())).show_alert(true).await;

            if let Some(chat) = db.get_chat(cid).await {
                let shield_count = db.get_shield_users().await.len();
                let snap = db.get_chat_snapshot(cid).await;
                let snap_info = if let Some(s) = snap {
                    chrono::DateTime::from_timestamp(s.created_at, 0)
                        .map(|dt| dt.format("%d.%m %H:%M").to_string())
                        .unwrap_or_else(|| "Создан".to_string())
                } else {
                    "Нет".to_string()
                };
                let is_q = db.is_admin_quarantine_active(cid).await;
                let auto_b = db.is_auto_backup_enabled(cid).await;

                let text = render_god_mode_text(
                    &chat.title,
                    shield_count,
                    &snap_info,
                    is_q,
                    auto_b,
                );
                let kb = build_god_mode_keyboard(cid, is_q);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_act_voice_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            db.set_pending_action(user_id, PendingAction::WaitingForGodVoice { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "📢 <b>[ГОЛОС СВЫШЕ]</b>\n\nОтправьте текст обращения Создателя в ответ на это сообщение.\nБот опубликует его в чате от своего лица и автоматически закрепит!",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("📢 Отправьте текст обращения в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_shield_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let shield_users = db.get_shield_users().await;
            let text = render_god_shield_text(&shield_users);
            let kb = build_god_shield_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_shield_add_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            db.set_pending_action(user_id, PendingAction::WaitingForShieldAdd { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🛡️ <b>[ДОБАВЛЕНИЕ В ЩИТ СОЗДАТЕЛЯ]</b>\n\nОтправьте в ответ <code>@username</code> или числовой ID пользователя.\nОн получит абсолютный иммунитет от всех фильтров, мутов и ограничений.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🛡️ Отправьте @username или ID в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_shield_del_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            db.set_pending_action(user_id, PendingAction::WaitingForShieldDel { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🛡️ <b>[УДАЛЕНИЕ ИЗ ЩИТА СОЗДАТЕЛЯ]</b>\n\nОтправьте в ответ <code>@username</code> или числовой ID пользователя для снятия иммунитета.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🛡️ Отправьте @username или ID в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_act_quarantine_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let active = db.toggle_admin_quarantine(cid).await;
            if active {
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(cid),
                    "🤐 <b>[РЕЖИМ ТИШИНЫ ДЛЯ МОДЕРАЦИИ]</b>\nВключен карантин администраторов. Обсуждения перенесены в ЛС.",
                ).parse_mode(ParseMode::Html).disable_notification(true).await;
                let _ = bot.answer_callback_query(q.id).text("🤐 Карантин админов включен!").show_alert(true).await;
            } else {
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(cid),
                    "🟢 <b>[КАРАНТИН СНЯТ]</b>\nАдминистрация может писать в чат.",
                ).parse_mode(ParseMode::Html).disable_notification(true).await;
                let _ = bot.answer_callback_query(q.id).text("🟢 Карантин админов снят!").show_alert(true).await;
            }

            if let Some(chat) = db.get_chat(cid).await {
                let shield_count = db.get_shield_users().await.len();
                let snap = db.get_chat_snapshot(cid).await;
                let snap_info = if let Some(s) = snap {
                    chrono::DateTime::from_timestamp(s.created_at, 0)
                        .map(|dt| dt.format("%d.%m %H:%M").to_string())
                        .unwrap_or_else(|| "Создан".to_string())
                } else {
                    "Нет".to_string()
                };
                let is_q = db.is_admin_quarantine_active(cid).await;
                let auto_b = db.is_auto_backup_enabled(cid).await;

                let text = render_god_mode_text(
                    &chat.title,
                    shield_count,
                    &snap_info,
                    is_q,
                    auto_b,
                );
                let kb = build_god_mode_keyboard(cid, is_q);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_backup_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let snap = db.get_chat_snapshot(cid).await;
            let auto_b = db.is_auto_backup_enabled(cid).await;
            let text = render_god_backup_text(snap.as_ref(), auto_b);
            let kb = build_god_backup_keyboard(cid, auto_b);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_backup_create_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            db.create_chat_snapshot(cid).await;
            let _ = bot.answer_callback_query(q.id).text("📸 Точка сохранения успешно создана!").show_alert(true).await;

            let snap = db.get_chat_snapshot(cid).await;
            let auto_b = db.is_auto_backup_enabled(cid).await;
            let text = render_god_backup_text(snap.as_ref(), auto_b);
            let kb = build_god_backup_keyboard(cid, auto_b);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_backup_restore_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let restored = db.restore_chat_snapshot(cid).await;
            if restored.is_some() {
                let _ = bot.answer_callback_query(q.id).text("🔄 Настройки чата успешно восстановлены из слепка!").show_alert(true).await;
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(cid),
                    "💾 <b>[ОТКАТ НАСТРОЕК ЧАТА]</b>\nКонфигурация параметров безопасности успешно восстановлена из слепка Создателя.",
                ).parse_mode(ParseMode::Html).disable_notification(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("⚠️ Слепок еще не был создан.").show_alert(true).await;
            }

            let snap = db.get_chat_snapshot(cid).await;
            let auto_b = db.is_auto_backup_enabled(cid).await;
            let text = render_god_backup_text(snap.as_ref(), auto_b);
            let kb = build_god_backup_keyboard(cid, auto_b);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_backup_toggle_auto_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let auto_b = db.toggle_auto_backup(cid).await;
            let st = if auto_b { "⚙️ Авто-бэкап включен (каждые 24ч)" } else { "⚙️ Авто-бэкап выключен" };
            let _ = bot.answer_callback_query(q.id).text(st).await;

            let snap = db.get_chat_snapshot(cid).await;
            let text = render_god_backup_text(snap.as_ref(), auto_b);
            let kb = build_god_backup_keyboard(cid, auto_b);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_drop_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let (amt, lim) = db.get_pending_god_drop_config(user_id).await;
            let text = render_god_drop_text(amt, lim);
            let kb = build_god_drop_keyboard(cid, amt, lim);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_drop_amt_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(amt), Ok(cid)) = (parts[0].parse::<i64>(), parts[1].parse::<i64>()) {
                db.set_pending_god_drop_config(user_id, Some(amt), None).await;
                let (_, lim) = db.get_pending_god_drop_config(user_id).await;
                let text = render_god_drop_text(amt, lim);
                let kb = build_god_drop_keyboard(cid, amt, lim);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }



    if let Some(rest) = data.strip_prefix("god_drop_lim_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(lim), Ok(cid)) = (parts[0].parse::<u32>(), parts[1].parse::<i64>()) {
                db.set_pending_god_drop_config(user_id, None, Some(lim)).await;
                let (amt, _) = db.get_pending_god_drop_config(user_id).await;
                let text = render_god_drop_text(amt, lim);
                let kb = build_god_drop_keyboard(cid, amt, lim);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }



    if let Some(rest) = data.strip_prefix("god_drop_launch_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }

            let (amt, lim) = db.get_pending_god_drop_config(user_id).await;
            let drop_id = {
                let mut rng = rand::thread_rng();
                format!("{:08x}", rng.gen::<u32>())
            };
            db.create_god_drop(drop_id.clone(), cid, amt, lim).await;

            let drop_text = format!(
                "🎁 <b>[БОЖЕСТВЕННЫЙ ДРОП ОТ СОЗДАТЕЛЯ]</b>\n\
                ─────────────────────────────\n\
                Создатель запустил раздачу коинов в чат!\n\
                ● Награда: <b>{}</b> коинов каждому\n\
                ● Мест: <b>0 / {}</b> забрали\n\
                ─────────────────────────────\n\
                <i>Успей забрать по кнопке ниже:</i>",
                amt, lim
            );
            let drop_kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback(
                    format!("⚡ Забрать дроп (0/{})", lim),
                    format!("claim_god_drop_{}_{}", drop_id, cid)
                )
            ]]);

            let _ = bot.send_message_auto(teloxide::types::ChatId(cid), drop_text)
                .parse_mode(ParseMode::Html)
                .reply_markup(drop_kb)
                .disable_notification(true)
                .await;

            let _ = bot.answer_callback_query(q.id).text("🚀 Божественный дроп успешно запущен в чат!").show_alert(true).await;

            if let Some(chat) = db.get_chat(cid).await {
                let shield_count = db.get_shield_users().await.len();
                let snap = db.get_chat_snapshot(cid).await;
                let snap_info = if let Some(s) = snap {
                    chrono::DateTime::from_timestamp(s.created_at, 0)
                        .map(|dt| dt.format("%d.%m %H:%M").to_string())
                        .unwrap_or_else(|| "Создан".to_string())
                } else {
                    "Нет".to_string()
                };
                let is_q = db.is_admin_quarantine_active(cid).await;
                let auto_b = db.is_auto_backup_enabled(cid).await;

                let text = render_god_mode_text(
                    &chat.title,
                    shield_count,
                    &snap_info,
                    is_q,
                    auto_b,
                );
                let kb = build_god_mode_keyboard(cid, is_q);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("claim_god_drop_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let drop_id = parts[0];
            if let Ok(cid) = parts[1].parse::<i64>() {
                match db.claim_god_drop(drop_id, user_id).await {
                    Ok((remaining, max, amt)) => {
                        let claimed = max.saturating_sub(remaining);
                        let _ = bot.answer_callback_query(q.id).text(format!("🎉 Вы успешно забрали +{} коинов!", amt)).show_alert(true).await;

                        if remaining == 0 {
                            let finish_text = format!(
                                "🎁 <b>[БОЖЕСТВЕННЫЙ ДРОП ЗАВЕРШЕН]</b>\n\
                                ─────────────────────────────\n\
                                Все награды по <b>{}</b> коинов успешно разобраны (<b>{}/{}</b>)!\n\
                                ─────────────────────────────\n\
                                <i>Дроп исчерпан. Ждите следующей раздачи!</i>",
                                amt, max, max
                            );
                            let finish_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::callback("🔒 Дроп разобран", "noop")
                            ]]);
                            let _ = bot.edit_message_text(chat_id, message_id, finish_text)
                                .parse_mode(ParseMode::Html)
                                .reply_markup(finish_kb)
                                .await;
                        } else {
                            let updated_text = format!(
                                "🎁 <b>[БОЖЕСТВЕННЫЙ ДРОП ОТ СОЗДАТЕЛЯ]</b>\n\
                                ─────────────────────────────\n\
                                Создатель запустил раздачу коинов в чат!\n\
                                ● Награда: <b>{}</b> коинов каждому\n\
                                ● Мест: <b>{} / {}</b> забрали\n\
                                ─────────────────────────────\n\
                                <i>Успей забрать по кнопке ниже:</i>",
                                amt, claimed, max
                            );
                            let updated_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::callback(
                                    format!("⚡ Забрать дроп ({}/{})", claimed, max),
                                    format!("claim_god_drop_{}_{}", drop_id, cid)
                                )
                            ]]);
                            let _ = bot.edit_message_text(chat_id, message_id, updated_text)
                                .parse_mode(ParseMode::Html)
                                .reply_markup(updated_kb)
                                .await;
                        }
                    }
                    Err(err_msg) => {
                        let _ = bot.answer_callback_query(q.id).text(err_msg).show_alert(true).await;
                    }
                }
                return Ok(());
            }
        }
    }



    // ==========================================
    // CLOSE PANEL
    // ==========================================
    if let Some(_rest) = data.strip_prefix("close_panel_") {
        let _ = bot.delete_message(chat_id, message_id).await;
        let _ = bot.answer_callback_query(q.id).text("Панель закрыта").await;
        return Ok(());
    }

    // ==========================================
    // HELP CENTER HANDLERS
    // ==========================================
    if let Some(rest) = data.strip_prefix("help_tab_users_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = render_help_users_text();
            let kb = build_help_keyboard(cid, "users");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("help_tab_admins_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Данная вкладка доступна только Администраторам чата!").show_alert(true).await;
                return Ok(());
            }
            let text = render_help_admins_text();
            let kb = build_help_keyboard(cid, "admins");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("help_tab_report_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = render_help_report_text();
            let kb = build_help_keyboard(cid, "report");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("help_tab_shop_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = render_help_shop_text();
            let kb = build_help_keyboard(cid, "shop");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("user_help_short_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = crate::handlers::group::render_help_short_text();
            let kb = crate::handlers::group::build_help_short_keyboard(cid);
            let _ = bot
                .edit_message_text(chat_id, message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("help_main_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = render_help_main_text(&q.from.first_name);
            let kb = build_help_keyboard(cid, "main");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // ==========================================
    // REPORT RESOLUTION HANDLERS (LOG CHANNEL)
    // ==========================================
    if let Some(rest) = data.strip_prefix("rep_m1h_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            if let (Ok(cid), Ok(uid), Ok(mid)) = (parts[0].parse::<i64>(), parts[1].parse::<u64>(), parts[2].parse::<i32>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы этого чата могут принимать решения!").show_alert(true).await;
                    return Ok(());
                }
                let until = Utc::now().timestamp() + 3600;
                if let Some(dt) = DateTime::from_timestamp(until, 0) {
                    let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), UserId(uid), ChatPermissions::empty()).until_date(dt).await;
                }
                let _ = bot.delete_message(teloxide::types::ChatId(cid), teloxide::types::MessageId(mid)).await;
                let admin_name = q.from.first_name.clone();
                let res_text = format!(
                    "✅ <b>[ЖАЛОБА РАССМОТРЕНА]</b>\n\
                    👑 <b>Модератор:</b> {}\n\
                    ⚡ <b>Решение:</b> Выдан Мут на 1 час + Сообщение удалено.\n\
                    🎯 <b>Нарушитель ID:</b> <code>{}</code>",
                    crate::handlers::group::html_escape(&admin_name), uid
                );
                let _ = bot.edit_message_text(chat_id, message_id, res_text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("✅ Выдан мут на 1 час, сообщение удалено!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("rep_m24h_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            if let (Ok(cid), Ok(uid), Ok(mid)) = (parts[0].parse::<i64>(), parts[1].parse::<u64>(), parts[2].parse::<i32>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы этого чата могут принимать решения!").show_alert(true).await;
                    return Ok(());
                }
                let until = Utc::now().timestamp() + 86400;
                if let Some(dt) = DateTime::from_timestamp(until, 0) {
                    let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), UserId(uid), ChatPermissions::empty()).until_date(dt).await;
                }
                let _ = bot.delete_message(teloxide::types::ChatId(cid), teloxide::types::MessageId(mid)).await;
                let admin_name = q.from.first_name.clone();
                let res_text = format!(
                    "✅ <b>[ЖАЛОБА РАССМОТРЕНА]</b>\n\
                    👑 <b>Модератор:</b> {}\n\
                    ⚡ <b>Решение:</b> Выдан Мут на 24 часа + Сообщение удалено.\n\
                    🎯 <b>Нарушитель ID:</b> <code>{}</code>",
                    crate::handlers::group::html_escape(&admin_name), uid
                );
                let _ = bot.edit_message_text(chat_id, message_id, res_text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("✅ Выдан мут на 24 часа, сообщение удалено!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("rep_ban_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            if let (Ok(cid), Ok(uid), Ok(mid)) = (parts[0].parse::<i64>(), parts[1].parse::<u64>(), parts[2].parse::<i32>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы этого чата могут принимать решения!").show_alert(true).await;
                    return Ok(());
                }
                let _ = bot.ban_chat_member(teloxide::types::ChatId(cid), UserId(uid)).await;
                let _ = bot.delete_message(teloxide::types::ChatId(cid), teloxide::types::MessageId(mid)).await;
                let admin_name = q.from.first_name.clone();
                let res_text = format!(
                    "🚫 <b>[НАРУШИТЕЛЬ ЗАБАНЕН]</b>\n\
                    👑 <b>Модератор:</b> {}\n\
                    ⚡ <b>Решение:</b> Перманентный бан в группе + Удаление сообщения.\n\
                    🎯 <b>Нарушитель ID:</b> <code>{}</code>",
                    crate::handlers::group::html_escape(&admin_name), uid
                );
                let _ = bot.edit_message_text(chat_id, message_id, res_text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("🚫 Нарушитель забанен, сообщение удалено!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("rep_del_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(cid), Ok(mid)) = (parts[0].parse::<i64>(), parts[1].parse::<i32>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы этого чата могут принимать решения!").show_alert(true).await;
                    return Ok(());
                }
                let _ = bot.delete_message(teloxide::types::ChatId(cid), teloxide::types::MessageId(mid)).await;
                let admin_name = q.from.first_name.clone();
                let res_text = format!(
                    "🗑️ <b>[СООБЩЕНИЕ УДАЛЕНО]</b>\n\
                    👑 <b>Модератор:</b> {}\n\
                    ⚡ <b>Решение:</b> Сообщение нарушителя удалено из чата.",
                    crate::handlers::group::html_escape(&admin_name)
                );
                let _ = bot.edit_message_text(chat_id, message_id, res_text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("🗑️ Сообщение удалено!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("rep_skip_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(cid), Ok(_mid)) = (parts[0].parse::<i64>(), parts[1].parse::<i32>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы этого чата могут принимать решения!").show_alert(true).await;
                    return Ok(());
                }
                let admin_name = q.from.first_name.clone();
                let res_text = format!(
                    "⚪ <b>[ЖАЛОБА ОТКЛОНЕНА]</b>\n\
                    👑 <b>Модератор:</b> {}\n\
                    ⚡ <b>Вердикт:</b> Ложная тревога / Нарушение отсутствует.",
                    crate::handlers::group::html_escape(&admin_name)
                );
                let _ = bot.edit_message_text(chat_id, message_id, res_text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("⚪ Жалоба отклонена как ложная.").show_alert(true).await;
                return Ok(());
            }
        }
    }

    // ==========================================
    // SHOP HANDLERS
    // ==========================================
    if let Some(rest) = data.strip_prefix("shop_tab_coins_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let coins = db.get_user_coins(user_id).await;
            let text = render_shop_main_text(coins);
            let kb = build_shop_keyboard(cid, "coins");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("mute_cancel_") {
        if let Ok(nonce) = rest.parse::<u64>() {
            if let Some(actor) = peek_pending_mute_actor(nonce) {
                if user_id != actor && !is_owner_check(user_id, &cfg, &db).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только инициатор или Владелец может отменить!").show_alert(true).await;
                    return Ok(());
                }
            }
            let _ = take_pending_mute(nonce);
            let _ = bot.edit_message_text(chat_id, message_id, "❌ <b>Мут отменён.</b>").parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("Отменено").await;
            return Ok(());
        }
    }

    if data.starts_with("mute_one_") || data.starts_with("mute_all_") {
        let is_all = data.starts_with("mute_all_");
        let rest = if is_all { &data["mute_all_".len()..] } else { &data["mute_one_".len()..] };
        if let Ok(nonce) = rest.parse::<u64>() {
            if let Some(actor) = peek_pending_mute_actor(nonce) {
                if user_id != actor && !is_owner_check(user_id, &cfg, &db).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только инициатор мута или Владелец может выбрать!").show_alert(true).await;
                    return Ok(());
                }
            }
            let Some(info) = take_pending_mute(nonce) else {
                let _ = bot.answer_callback_query(q.id).text("⏳ Запрос устарел или уже выполнен.").show_alert(true).await;
                return Ok(());
            };
            let permissions = ChatPermissions::empty();
            let until_dt = if info.duration_secs > 0 {
                DateTime::from_timestamp(Utc::now().timestamp() + info.duration_secs, 0)
            } else {
                DateTime::from_timestamp(Utc::now().timestamp() + 365 * 86400 * 50, 0)
            };
            let mut req = bot.restrict_chat_member(teloxide::types::ChatId(info.chat_id), UserId(info.target_uid), permissions);
            if let Some(dt) = until_dt {
                req = req.until_date(dt);
            }
            match req.await {
                Ok(_) => {
                    let until_ts = if info.duration_secs > 0 { Utc::now().timestamp() + info.duration_secs } else { 0 };
                    db.record_mute(info.chat_id, info.target_uid, &info.target_name, until_ts).await;
                    let mut synced_chats = 1usize;
                    if is_all {
                        let all_chats = db.get_chats().await;
                        for c in all_chats {
                            if c.id != info.chat_id {
                                let mut r = bot.restrict_chat_member(teloxide::types::ChatId(c.id), UserId(info.target_uid), permissions);
                                if let Some(dt) = until_dt {
                                    r = r.until_date(dt);
                                }
                                if r.await.is_ok() {
                                    synced_chats += 1;
                                }
                            }
                        }
                    }
                    let duration_str = format_duration(info.duration_secs);
                    let scope_text = if is_all {
                        format!(" (Во всех <b>{}</b> чатах сети)", synced_chats)
                    } else {
                        " (Только в этом чате)".to_string()
                    };
                    let reply_text = format!(
                        "🔇 <b>Пользователь {} замучен!</b>\n⏳ <b>Срок:</b> {}\n📝 <b>Причина:</b> <i>{}</i>{}",
                        info.target_str,
                        duration_str,
                        crate::handlers::group::html_escape(&info.reason),
                        scope_text
                    );
                    let _ = bot.edit_message_text(chat_id, message_id, reply_text).parse_mode(ParseMode::Html).await;
                    let _ = bot.answer_callback_query(q.id).text("🔇 Мут применён!").await;
                    crate::logger::log_moderation(
                        &bot,
                        info.log_cid,
                        "МУТ",
                        "🔇",
                        &info.chat_title,
                        &info.moderator_str,
                        &info.target_str,
                        &duration_str,
                        &info.reason,
                        is_all,
                    )
                    .await;
                }
                Err(err) => {
                    let _ = bot.edit_message_text(
                        chat_id,
                        message_id,
                        format!("❌ <b>Не удалось замутить!</b>\n<code>{}</code>", crate::handlers::group::html_escape(&err.to_string())),
                    ).parse_mode(ParseMode::Html).await;
                    let _ = bot.answer_callback_query(q.id).text("❌ Ошибка мута").show_alert(true).await;
                }
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_tab_fun_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let coins = db.get_user_coins(user_id).await;
            let text = render_shop_main_text(coins);
            let kb = build_shop_keyboard(cid, "fun");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_unwarn_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let cur_coins = db.get_user_coins(user_id).await;
            if cur_coins < 200 {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 200 🪙)").show_alert(true).await;
                return Ok(());
            }
            if let Some(rem) = db.remove_one_warn(user_id, cid).await {
                db.deduct_coins(user_id, 200).await;
                let _ = bot.answer_callback_query(q.id).text(format!("⚠️ 1 варн снят! Осталось варнов: {}/3", rem)).show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("✅ У вас и так 0 варнов! Коины не списаны.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_fun_clown_pick_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let users = db.get_known_users_for_role_picker(10).await;
            let mut rows = Vec::new();
            let mut cur = Vec::new();
            for (uid, un_opt, fnm) in users {
                let label = un_opt.map(|u| format!("@{}", u)).unwrap_or_else(|| fnm.chars().take(16).collect());
                cur.push(InlineKeyboardButton::callback(label, format!("shop_buy_fun_clown_{}_{}", uid, cid)));
                if cur.len() == 2 {
                    rows.push(cur);
                    cur = Vec::new();
                }
            }
            if !cur.is_empty() {
                rows.push(cur);
            }
            rows.push(vec![InlineKeyboardButton::callback("« Назад в Фан-приколы", format!("shop_tab_fun_{}", cid))]);
            let _ = bot.edit_message_text(
                chat_id,
                message_id,
                "🤡 <b>КЛОУН-МЕТКА (180 🪙)</b>\n\nВыберите жертву — на 10 минут бот будет реагировать на её сообщения клоуном:",
            ).parse_mode(ParseMode::Html).reply_markup(InlineKeyboardMarkup::new(rows)).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_fun_clown_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(uid_s), Some(cid_s)) = (parts.next(), parts.next()) {
            if let (Ok(target_uid), Ok(cid)) = (uid_s.parse::<u64>(), cid_s.parse::<i64>()) {
                if !db.deduct_coins(user_id, 180).await {
                    let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 180 🪙)").show_alert(true).await;
                    return Ok(());
                }
                db.set_clown_mode(target_uid, 600).await;
                let (_, fnm) = db.get_user_display_info(target_uid).await;
                let buyer_name = q.from.first_name.clone();
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(cid),
                    format!("🤡 <b>ШОПИНГ-ПРИКОЛ!</b>\n<b>{}</b> купил(а) клоун-метку на <b>{}</b> на 10 минут!", crate::handlers::group::html_escape(&buyer_name), crate::handlers::group::html_escape(&fnm)),
                ).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("🤡 Клоун-метка повешена на 10 минут!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_fun_freeze_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let users = db.get_known_users_for_role_picker(15).await;
            let candidates: Vec<_> = users.into_iter().filter(|(uid, _, _)| *uid != user_id).collect();
            if candidates.is_empty() {
                let _ = bot.answer_callback_query(q.id).text("❄️ Пока нет целей для заморозки!").show_alert(true).await;
                return Ok(());
            }
            if !db.deduct_coins(user_id, 120).await {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 120 🪙)").show_alert(true).await;
                return Ok(());
            }
            let idx = rand::thread_rng().gen_range(0..candidates.len());
            let (target_uid, _, fnm) = &candidates[idx];
            db.freeze_snow_user(cid, *target_uid, 180).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(cid),
                format!("❄️ <b>СНЕЖНАЯ БУРЯ!</b>\n<b>{}</b> заморозил(а) <b>{}</b> на 3 минуты через магазин!", crate::handlers::group::html_escape(&q.from.first_name), crate::handlers::group::html_escape(fnm)),
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("❄️ Случайный участник заморожен!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_fun_chest_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !db.deduct_coins(user_id, 100).await {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 100 🪙)").show_alert(true).await;
                return Ok(());
            }
            let roll: u8 = rand::thread_rng().gen_range(0..100);
            let msg_res = if roll < 10 {
                db.set_vip(user_id).await;
                "🎁 ДЖЕКПОТ! Вы вытащили ✨ Золотой VIP-статус!".to_string()
            } else if roll < 25 {
                db.add_balance(user_id, 350).await;
                "🎁 УДАЧА! Из сундука выпало 350 🪙!".to_string()
            } else if roll < 60 {
                db.add_balance(user_id, 140).await;
                "🎁 Неплохо! Из сундука выпало 140 🪙!".to_string()
            } else {
                db.add_balance(user_id, 50).await;
                "🎁 В сундуке оказалось 50 🪙!".to_string()
            };
            let _ = bot.answer_callback_query(q.id).text(&msg_res).show_alert(true).await;
            let coins = db.get_user_coins(user_id).await;
            let text = render_shop_main_text(coins);
            let kb = build_shop_keyboard(cid, "fun");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_fun_dj_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !db.deduct_coins(user_id, 150).await {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 150 🪙)").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(cid),
                format!("🎧 <b>VIP-ТРЕК ВНЕ ОЧЕРЕДИ!</b>\n<b>{}</b> купил(а) проходку DJ — следующий его /play трек идёт без очереди!", crate::handlers::group::html_escape(&q.from.first_name)),
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🎧 DJ-проходка активирована!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_tab_stars_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let coins = db.get_user_coins(user_id).await;
            let text = render_shop_main_text(coins);
            let kb = build_shop_keyboard(cid, "stars");
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_shield_") {
        if let Ok(_cid) = rest.parse::<i64>() {
            if db.deduct_coins(user_id, 100).await {
                db.add_snow_shield(user_id, 3600).await;
                let _ = bot.answer_callback_query(q.id).text("❄️ Снежный щит активирован на 1 час! Вы неуязвимы для снежков.").show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 100 🪙)").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_glass_") {
        if let Ok(_cid) = rest.parse::<i64>() {
            if db.deduct_coins(user_id, 150).await {
                let _ = bot.answer_callback_query(q.id).text("🪞 Иммунитет к зеркалу активирован на 24 часа!").show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 150 🪙)").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_vip_") {
        if let Ok(_cid) = rest.parse::<i64>() {
            if db.deduct_coins(user_id, 250).await {
                db.set_vip(user_id).await;
                let _ = bot.answer_callback_query(q.id).text("✨ Поздравляем! Вам выдан Золотой VIP-статус.").show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("❌ Недостаточно коинов! (Нужно 250 🪙)").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_info_imm_") {
        if let Ok(_cid) = rest.parse::<i64>() {
            let info = "👑 ПРИВИЛЕГИЯ [НЕПРИКАСАЕМЫЙ]\n\n\
            🛡️ Полный иммунитет от действий модераторов:\n\
            • Нельзя замутить, забанить, выдать варн или кикнуть\n\
            • Защита от клоун-мода, заморозки и зеркала\n\
            • Защита от автокика спам-фильтра\n\n\
            ⚖️ Наложить ограничение может ТОЛЬКО Владелец группы или Главный администратор!\n\n\
            💰 Стоимость:\n\
            • 7 дней — 50 ⭐️ (Звёзд)\n\
            • 30 дней — 150 ⭐️ (Звёзд)\n\
            • Навсегда! (Выгодно!!) — 250 ⭐️ (Звёзд)";
            let _ = bot.answer_callback_query(q.id).text(info).show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_imm_7d_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_imm_7d_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Неприкасаемый (7 дней)",
                "description": "Полный иммунитет от любых наказаний модераторов на 7 дней в чате",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Неприкасаемый 7д", "amount": 50}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 50 XTR (Звёзд)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "👑 Нажмите кнопку ниже для оплаты <b>50 ⭐️</b> через Telegram Stars. Статус <b>«Неприкасаемый» на 7 дней</b> активируется моментально:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_imm_30d_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_imm_30d_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Неприкасаемый (30 дней)",
                "description": "Полный иммунитет от любых наказаний модераторов на 30 дней в чате",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Неприкасаемый 30д", "amount": 150}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 150 XTR (Звёзд)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "👑 Нажмите кнопку ниже для оплаты <b>150 ⭐️</b> через Telegram Stars. Статус <b>«Неприкасаемый» на 30 дней</b> активируется моментально:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_imm_perm_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_imm_perm_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Неприкасаемый (Навсегда!)",
                "description": "Вечный и абсолютный иммунитет от любых наказаний модераторов в чате",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Неприкасаемый навсегда", "amount": 250}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 250 XTR (Звёзд)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "👑🌟 Нажмите кнопку ниже для оплаты <b>250 ⭐️</b> через Telegram Stars. <b>Вечный статус «Неприкасаемый»</b> активируется навсегда:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_stars_link_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_link_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Одноразовая ссылка (1 чел)",
                "description": "Пригласительная ссылка для входа 1 человека в чат",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Инвайт-ссылка", "amount": 2}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 2 XTR (Звезды)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "🔗 Нажмите кнопку ниже для оплаты <b>2 ⭐️</b> через Telegram Stars. Одноразовая инвайт-ссылка будет выдана мгновенно после оплаты:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_stars_unmute_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_unmute_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Досрочный размут",
                "description": "Снятие ограничения на отправку сообщений в чате",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Размут в чате", "amount": 5}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 5 XTR (Звезды)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "🔊 Нажмите кнопку ниже для оплаты <b>5 ⭐️</b> за размут. Ограничение будет снято мгновенно после оплаты:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("shop_buy_stars_unban_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let url = format!("https://api.telegram.org/bot{}/createInvoiceLink", cfg.teloxide_token);
            let payload = format!("stars_unban_{}_{}", cid, user_id);
            let req_body = serde_json::json!({
                "title": "Досрочный разбан",
                "description": "Снятие блокировки и разрешение входа в чат",
                "payload": payload,
                "provider_token": "",
                "currency": "XTR",
                "prices": [{"label": "Разбан в чате", "amount": 10}]
            });
            let res = http_client.post(&url).json(&req_body).send().await;
            if let Ok(resp) = res {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(link) = json.get("result").and_then(|r| r.as_str()) {
                        if let Ok(target_url) = reqwest::Url::parse(link) {
                            let pay_kb = InlineKeyboardMarkup::new(vec![vec![
                                InlineKeyboardButton::url("⭐️ Оплатить 10 XTR (Звезды)", target_url),
                            ]]);
                            let _ = bot.send_message_auto(chat_id, "🕊️ Нажмите кнопку ниже для оплаты <b>10 ⭐️</b> за разбан:").parse_mode(ParseMode::Html).reply_markup(pay_kb).await;
                            let _ = bot.answer_callback_query(q.id).await;
                            return Ok(());
                        }
                    }
                }
            }
            let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось сформировать счёт на оплату.").show_alert(true).await;
            return Ok(());
        }
    }

    // ==========================================
    // GOD MODE ROLES & MASTER PASSWORD
    // ==========================================
    if let Some(rest) = data.strip_prefix("god_menu_roles_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let text = render_god_roles_view(&db).await;
            let kb = build_god_roles_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_add_pick_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let kb = InlineKeyboardMarkup::new(vec![
                vec![
                    InlineKeyboardButton::callback("🎖️ Руководство", format!("god_r_pick_lead_{}", cid)),
                    InlineKeyboardButton::callback("⚔️ Главный админ", format!("god_r_pick_head_{}", cid)),
                ],
                vec![
                    InlineKeyboardButton::callback("🛡️ Старший админ", format!("god_r_pick_sen_{}", cid)),
                    InlineKeyboardButton::callback("🔰 Младший админ", format!("god_r_pick_jun_{}", cid)),
                ],
                vec![
                    InlineKeyboardButton::callback("🔙 Назад к ролям", format!("god_menu_roles_{}", cid)),
                ],
            ]);
            let _ = bot.edit_message_text(chat_id, message_id, "🎭 <b>Выберите роль, которую хотите назначить участнику:</b>\n<i>(Напоминание: участник может иметь до 2 ролей одновременно)</i>").parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_r_pick_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let r_code = parts[0];
            if let Ok(cid) = parts[1].parse::<i64>() {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                    return Ok(());
                }
                let role_name = match r_code {
                    "lead" => "Руководство",
                    "head" => "Главный администратор",
                    "sen" => "Старший администратор",
                    _ => "Младший администратор",
                };
                db.set_pending_action(user_id, PendingAction::WaitingForRoleAssignTarget {
                    target_chat_id: cid,
                    role: role_name.to_string(),
                }).await;

                let prompt = format!(
                    "🎭 <b>[НАЗНАЧЕНИЕ РОЛИ: «{}»]</b>\n\n\
                    Отправьте в этот чат <b>@username</b> или <b>ID</b> пользователя, которому хотите присвоить данную роль:",
                    role_name
                );
                let _ = bot.send_message_auto(chat_id, prompt).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_del_pick_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                return Ok(());
            }
            let all = db.get_all_role_users().await;
            let mut rows = Vec::new();
            for (uid, roles) in all {
                let (un, fnm) = db.get_user_display_info(uid).await;
                let label = if let Some(u) = un { format!("@{}", u) } else if !fnm.is_empty() { fnm } else { format!("ID {}", uid) };
                for r in roles {
                    let r_code = match r.as_str() {
                        "Руководство" | "leadership" => "lead",
                        "Главный администратор" | "head_admin" => "head",
                        "Старший администратор" | "senior_admin" => "sen",
                        _ => "jun",
                    };
                    rows.push(vec![
                        InlineKeyboardButton::callback(
                            format!("❌ {} ({})", label, r),
                            format!("god_rd_{}_{}_{}", uid, r_code, cid),
                        )
                    ]);
                }
            }
            if rows.is_empty() {
                rows.push(vec![InlineKeyboardButton::callback("ℹ️ Нет назначенных ролей", "noop".to_string())]);
            }
            rows.push(vec![InlineKeyboardButton::callback("🔙 Назад к ролям", format!("god_menu_roles_{}", cid))]);
            let kb = InlineKeyboardMarkup::new(rows);
            let _ = bot.edit_message_text(chat_id, message_id, "🎭 <b>Выберите роль участника для снятия:</b>").parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_rd_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            if let (Ok(uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[2].parse::<i64>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                    return Ok(());
                }
                let r_code = parts[1];
                let role_name = match r_code {
                    "lead" => "Руководство",
                    "head" => "Главный администратор",
                    "sen" => "Старший администратор",
                    _ => "Младший администратор",
                };
                db.remove_user_role(uid, role_name).await;
                let _ = bot.answer_callback_query(q.id).text("✅ Роль снята с пользователя!").show_alert(true).await;
                let text = render_god_roles_view(&db).await;
                let kb = build_god_roles_keyboard(cid);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("ai_autowl_add_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(cid_str), Some(word)) = (parts.next(), parts.next()) {
            if let Ok(cid) = cid_str.parse::<i64>() {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации!").show_alert(true).await;
                    return Ok(());
                }
                if let Some(chat) = db.get_chat(cid).await {
                    let mut wl = chat.custom_ai_whitelist_words;
                    if !wl.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                        wl.push(word.to_string());
                        db.set_chat_ai_whitelist_words(cid, wl).await;
                    }
                }
                let _ = bot.edit_message_text(
                    chat_id,
                    message_id,
                    format!("✅ Слово <code>{}</code> добавлено в <b>Слова-исключения</b>!", crate::handlers::group::html_escape(word)),
                ).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("🏷️ Добавлено в исключения!").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_pc_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let text = collect_pc_status_text(&http_client).await;
            let kb = build_god_pc_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_logs_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let boot_tail = tokio::fs::read_to_string(r"C:\Users\ward\.gemini\antigravity\scratch\apex_moderator\logs\boot_all.log")
                .await
                .map(|s| s.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))
                .unwrap_or_else(|_| "Нет файла boot_all.log".to_string());
            let bot_tail = tokio::fs::read_to_string(r"C:\Users\ward\.gemini\antigravity\scratch\apex_moderator\logs\bot_err.log")
                .await
                .map(|s| s.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))
                .unwrap_or_else(|_| "Нет файла bot_err.log".to_string());
            let msg_txt = format!(
                "📜 <b>ПОСЛЕДНИЕ ЛОГИ ПК</b>\n━━━━━━━━━━━━━━━\n<b>Boot:</b>\n<pre>{}</pre>\n<b>Bot:</b>\n<pre>{}</pre>",
                crate::handlers::group::html_escape(&boot_tail),
                crate::handlers::group::html_escape(&bot_tail),
            );
            let kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback("« Назад в Управление ПК", format!("god_menu_pc_{}", cid)),
            ]]);
            let _ = bot.edit_message_text(chat_id, message_id, msg_txt).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_restart_ollama_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.answer_callback_query(q.id).text("🧠 Перезапускаю Ollama...").await;
            let _ = tokio::process::Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "Get-Process -Name 'ollama*' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Seconds 1; $env:OLLAMA_MODELS='D:\\OllamaModels'; Start-Process -FilePath 'C:\\Users\\ward\\AppData\\Local\\Programs\\Ollama\\ollama.exe' -ArgumentList 'serve' -WindowStyle Hidden"])
                .spawn();
            tokio::time::sleep(Duration::from_secs(3)).await;
            let text = collect_pc_status_text(&http_client).await;
            let kb = build_god_pc_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_restart_voice_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.answer_callback_query(q.id).text("🎵 Перезапускаю service.py...").await;
            let _ = tokio::process::Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'python.exe' -and $_.CommandLine -match 'service\\.py' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Seconds 1; $env:PATH='C:\\Users\\ward\\AppData\\Local\\Microsoft\\WinGet\\Packages\\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\\ffmpeg-9.0-full_build\\bin;'+$env:PATH; $env:PYTHONPATH='C:\\Users\\ward\\AppData\\Roaming\\Python\\Python312\\site-packages'; Start-Process -FilePath 'C:\\Users\\ward\\AppData\\Local\\Programs\\Python\\Python312\\python.exe' -ArgumentList 'assistant\\service.py' -WorkingDirectory 'C:\\Users\\ward\\.gemini\\antigravity\\scratch\\apex_moderator' -WindowStyle Hidden"])
                .spawn();
            tokio::time::sleep(Duration::from_secs(3)).await;
            let text = collect_pc_status_text(&http_client).await;
            let kb = build_god_pc_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_restart_dash_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.answer_callback_query(q.id).text("🌐 Перезапускаю дашборд и туннель...").await;
            let _ = tokio::process::Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "Get-Process -Name 'cloudflared' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'python.exe' -and $_.CommandLine -match 'server\\.py' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Seconds 1; Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"C:\\Users\\ward\\.gemini\\antigravity\\scratch\\apex_moderator\\boot_all.ps1\"' -WindowStyle Hidden"])
                .spawn();
            tokio::time::sleep(Duration::from_secs(5)).await;
            let text = collect_pc_status_text(&http_client).await;
            let kb = build_god_pc_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_reboot_ask_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let kb = InlineKeyboardMarkup::new(vec![
                vec![InlineKeyboardButton::callback("🔴 ДА, ПЕРЕЗАГРУЗИТЬ ПК!", format!("god_pc_reboot_confirm_{}", cid))],
                vec![InlineKeyboardButton::callback("« Отмена", format!("god_menu_pc_{}", cid))],
            ]);
            let _ = bot.edit_message_text(
                chat_id,
                message_id,
                "⚠️ <b>ПОДТВЕРЖДЕНИЕ ПЕРЕЗАГРУЗКИ ПК</b>\n\nПК перезагрузится через 5 секунд, а бот и все сервисы автоматически поднимутся при загрузке Windows.",
            ).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_pc_reboot_confirm_") {
        if let Ok(_cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельца бота!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.answer_callback_query(q.id).text("⚡ Перезагружаю ПК через 5 сек...").show_alert(true).await;
            let _ = bot.edit_message_text(chat_id, message_id, "⚡ <b>Команда перезагрузки ПК отправлена (5 сек)...</b>").parse_mode(ParseMode::Html).await;
            let _ = tokio::process::Command::new("shutdown")
                .args(["/r", "/t", "5"])
                .spawn();
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_menu_hq_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let chat_cnt = db.get_all_chat_ids().await.len();
            let gban_cnt = db.get_global_banned_count().await;
            let kpi = db.get_admin_audit_ranking().await;
            let text = render_god_hq_text(chat_cnt, gban_cnt, &kpi);
            let kb = build_god_hq_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_hq_clone_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let cloned = db.clone_chat_settings_to_all(cid).await;
            let _ = bot.answer_callback_query(q.id).text(format!("✅ Настройки ИИ, FAQ и фильтры применены к {} чатам!", cloned)).show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("ticket_claim_") {
        let adm_name = q.from.username.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| q.from.first_name.clone());
        let orig_txt = q.message.as_ref().and_then(|m| match m {
            teloxide::types::MaybeInaccessibleMessage::Regular(r) => r.text().map(|s| s.to_string()),
            _ => None,
        }).unwrap_or_else(|| "🚨 Жалоба".to_string());
        let mut parts = rest.splitn(2, '_');
        let cid_s = parts.next().unwrap_or("0");
        let uid_s = parts.next().unwrap_or("0");
        let target_cid = cid_s.parse::<i64>().unwrap_or(chat_id.0);
        db.record_admin_action(target_cid, user_id).await;
        let updated = format!("{}\n\n🛠️ <b>В работе у:</b> {}", crate::handlers::group::html_escape(&orig_txt), crate::handlers::group::html_escape(&adm_name));
        let kb = InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback("✅ Закрыть тикет", format!("ticket_close_{}_{}", cid_s, uid_s)),
        ]]);
        let _ = bot.edit_message_text(chat_id, message_id, updated).parse_mode(ParseMode::Html).reply_markup(kb).await;
        let _ = bot.answer_callback_query(q.id).text("🛠️ Тикет взят в работу!").await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("ticket_close_") {
        let adm_name = q.from.username.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| q.from.first_name.clone());
        let orig_txt = q.message.as_ref().and_then(|m| match m {
            teloxide::types::MaybeInaccessibleMessage::Regular(r) => r.text().map(|s| s.to_string()),
            _ => None,
        }).unwrap_or_else(|| "🚨 Жалоба".to_string());
        let target_cid = rest.split('_').next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(chat_id.0);
        db.record_admin_action(target_cid, user_id).await;
        let updated = format!("{}\n\n✅ <b>Тикет закрыт:</b> {}", crate::handlers::group::html_escape(&orig_txt), crate::handlers::group::html_escape(&adm_name));
        let _ = bot.edit_message_text(chat_id, message_id, updated).parse_mode(ParseMode::Html).await;
        let _ = bot.answer_callback_query(q.id).text("✅ Тикет закрыт!").await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("god_menu_rollback_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let m5 = count_recent_chat_msgs(cid, 5);
            let m15 = count_recent_chat_msgs(cid, 15);
            let m30 = count_recent_chat_msgs(cid, 30);
            let text = render_god_rollback_text(m5, m15, m30);
            let kb = build_god_rollback_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_rollback_exec_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(mins_str), Some(cid_str)) = (parts.next(), parts.next()) {
            if let (Ok(mins), Ok(cid)) = (mins_str.parse::<i64>(), cid_str.parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                    return Ok(());
                }
                let targets = take_rollback_targets(cid, mins);
                let mut del_cnt = 0usize;
                let mut banned_uids = std::collections::HashSet::new();
                for (mid, uid) in targets {
                    if is_owner_check(uid, &cfg, &db).await || db.is_shield_user(uid).await || db.is_authorized(uid).await {
                        continue;
                    }
                    if bot.delete_message(teloxide::types::ChatId(cid), teloxide::types::MessageId(mid)).await.is_ok() {
                        del_cnt += 1;
                    }
                    if banned_uids.insert(uid) {
                        let _ = bot.ban_chat_member(teloxide::types::ChatId(cid), UserId(uid)).await;
                    }
                }
                let _ = bot.answer_callback_query(q.id).text(format!("⏪ Откат выполнен: удалено {} сообщ., забанено {} чел.", del_cnt, banned_uids.len())).show_alert(true).await;
                let text = render_god_rollback_text(count_recent_chat_msgs(cid, 5), count_recent_chat_msgs(cid, 15), count_recent_chat_msgs(cid, 30));
                let kb = build_god_rollback_keyboard(cid);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_hq_gban_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForGlobalBanTarget { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🚫 <b>[ГЛОБАЛ-БАН ПО ВСЕЙ СЕТКЕ]</b>\n\nОтправьте <code>@username</code> или числовой <code>user_id</code> нарушителя.\nОн будет мгновенно забанен во всех управляемых чатах!",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("✏️ Введите цель глобал-бана в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_clear_all_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_owner_check(user_id, &cfg, &db).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Владельцев бота!").show_alert(true).await;
                return Ok(());
            }
            db.clear_all_admin_roles().await;
            let text = render_god_roles_view(&db).await;
            let kb = build_god_roles_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("🧹 Все админ-роли сняты!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_quick_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let users = db.get_known_users_for_role_picker(12).await;
            let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
            let mut cur = Vec::new();
            for (uid, un_opt, fnm) in users {
                let label = if let Some(u) = un_opt {
                    format!("@{}", u)
                } else {
                    fnm.chars().take(18).collect()
                };
                cur.push(InlineKeyboardButton::callback(label, format!("god_role_picku_{}_{}", uid, cid)));
                if cur.len() == 2 {
                    rows.push(cur);
                    cur = Vec::new();
                }
            }
            if !cur.is_empty() {
                rows.push(cur);
            }
            rows.push(vec![InlineKeyboardButton::callback("« Назад к ролям", format!("god_menu_roles_{}", cid))]);
            let _ = bot.edit_message_text(
                chat_id,
                message_id,
                "⚡ <b>БЫСТРОЕ НАЗНАЧЕНИЕ РОЛИ</b>\n\nВыберите участника из недавних активных (или вернитесь и нажмите <b>➕ По @username</b>):",
            ).parse_mode(ParseMode::Html).reply_markup(InlineKeyboardMarkup::new(rows)).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_picku_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(uid_s), Some(cid_s)) = (parts.next(), parts.next()) {
            if let (Ok(target_uid), Ok(cid)) = (uid_s.parse::<u64>(), cid_s.parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                    return Ok(());
                }
                let (un_opt, fnm) = db.get_user_display_info(target_uid).await;
                let who = un_opt.map(|u| format!("@{} ({})", u, crate::handlers::group::html_escape(&fnm))).unwrap_or_else(|| crate::handlers::group::html_escape(&fnm));
                let kb = InlineKeyboardMarkup::new(vec![
                    vec![
                        InlineKeyboardButton::callback("🔰 Младший (Ур.1)", format!("god_role_setu_{}_jun_{}", target_uid, cid)),
                        InlineKeyboardButton::callback("🛡️ Старший (Ур.2)", format!("god_role_setu_{}_sen_{}", target_uid, cid)),
                    ],
                    vec![
                        InlineKeyboardButton::callback("⚡ Главный (Ур.3)", format!("god_role_setu_{}_head_{}", target_uid, cid)),
                        InlineKeyboardButton::callback("⚜️ Руководство (Ур.4)", format!("god_role_setu_{}_lead_{}", target_uid, cid)),
                    ],
                    vec![
                        InlineKeyboardButton::callback("❌ Снять роль", format!("god_role_setu_{}_none_{}", target_uid, cid)),
                    ],
                    vec![
                        InlineKeyboardButton::callback("« К списку", format!("god_role_quick_{}", cid)),
                    ],
                ]);
                let _ = bot.edit_message_text(
                    chat_id,
                    message_id,
                    format!("🎭 <b>ВЫБЕРИТЕ РАНГ ДЛЯ:</b>\n{}\n<code>{}</code>", who, target_uid),
                ).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_setu_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            if let (Ok(target_uid), r_code, Ok(cid)) = (parts[0].parse::<u64>(), parts[1], parts[2].parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                    return Ok(());
                }
                if r_code == "none" {
                    db.clear_user_roles(target_uid).await;
                    let _ = bot.answer_callback_query(q.id).text("❌ Роль снята!").await;
                } else {
                    let role_name = match r_code {
                        "lead" => "Руководство",
                        "head" => "Главный администратор",
                        "sen" => "Старший администратор",
                        _ => "Младший администратор",
                    };
                    let _ = db.add_user_role(target_uid, role_name).await;
                    let _ = bot.answer_callback_query(q.id).text(format!("✅ Назначен: {}", role_name)).await;
                }
                let text = render_god_roles_view(&db).await;
                let kb = build_god_roles_keyboard(cid);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_perms_menu_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                return Ok(());
            }
            let perms_map = db.get_all_role_permissions().await;
            let text = render_role_perms_text(&perms_map);
            let kb = build_role_perms_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("god_role_cfg_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(r_code), Some(cid_str)) = (parts.next(), parts.next()) {
            if let Ok(cid) = cid_str.parse::<i64>() {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя!").show_alert(true).await;
                    return Ok(());
                }
                let (role_key, role_label) = match r_code {
                    "lead" => ("leadership", "⚜️ Руководство"),
                    "head" => ("head_admin", "⚡ Главный администратор"),
                    "sen" => ("senior_admin", "🛡️ Старший администратор"),
                    _ => ("junior_admin", "🔰 Младший администратор"),
                };
                let p = db.get_role_permissions(role_key).await;
                let text = render_single_role_cfg_text(role_label, &p);
                let kb = build_single_role_cfg_keyboard(cid, r_code, &p);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_tog_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            let r_code = parts[0];
            let action_field = parts[1];
            if let Ok(cid) = parts[2].parse::<i64>() {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                    return Ok(());
                }
                let (role_key, role_label) = match r_code {
                    "lead" => ("leadership", "⚜️ Руководство"),
                    "head" => ("head_admin", "⚡ Главный администратор"),
                    "sen" => ("senior_admin", "🛡️ Старший администратор"),
                    _ => ("junior_admin", "🔰 Младший администратор"),
                };
                let mut p = db.get_role_permissions(role_key).await;
                match action_field {
                    "rank" => p.rank = if p.rank >= 5 { 1 } else { p.rank.max(1) + 1 },
                    "mute" => {
                        p.max_mute_secs = match p.max_mute_secs {
                            3600 => 21600,
                            21600 => 86400,
                            86400 => 604800,
                            604800 => 0,
                            _ => 3600,
                        };
                    }
                    "banlim" => {
                        p.daily_ban_limit = match p.daily_ban_limit {
                            3 => 5,
                            5 => 15,
                            15 => 0,
                            _ => 3,
                        };
                    }
                    "ban" => p.can_ban = !p.can_ban,
                    "kick" => p.can_kick = !p.can_kick,
                    "warn" => p.can_warn = !p.can_warn,
                    "unmute" => p.can_unmute = !p.can_unmute,
                    "settings" => p.can_settings = !p.can_settings,
                    "ai" => p.can_ai_tuning = !p.can_ai_tuning,
                    "gban" => p.can_global_ban = !p.can_global_ban,
                    _ => {}
                }
                db.set_role_permissions(role_key, p.clone()).await;
                let _ = bot.answer_callback_query(q.id).text("✅ Права роли обновлены!").await;
                let text = render_single_role_cfg_text(role_label, &p);
                let kb = build_single_role_cfg_keyboard(cid, r_code, &p);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("god_act_changepass_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для Создателя и Администрации!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForNewMasterPassword { target_chat_id: cid }).await;
            let prompt = "🔐 <b>[СМЕНА МАСТЕР-ПАРОЛЯ]</b>\n\n\
                Введите новый мастер-пароль прямо в этот чат (не менее 4 символов).\n\
                <i>Ваше сообщение будет мгновенно удалено ботом для конфиденциальности.</i>";
            let _ = bot.send_message_auto(chat_id, prompt).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // Whitelist Channels / Chats Callbacks
    if let Some(rest) = data.strip_prefix("admin_menu_whitelist_ad_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let users = db.get_ad_whitelist_users().await;
            let text = render_ad_whitelist_text(&users);
            let kb = build_ad_whitelist_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ad_add_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForAdWhitelistAdd { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "📢 <b>[ДОБАВЛЕНИЕ В БЕЛЫЙ СПИСОК РЕКЛАМЫ]</b>\n\n\
                Отправьте в ответ <code>@username</code> или числовой <code>Telegram ID</code> пользователя, которому разрешено публиковать рекламу и ссылки в чате:\n\n\
                <i>• Его рекламные сообщения и ссылки не будут удаляться ботом.\n\
                • Он получает полный иммунитет от спам-фильтра.</i>",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("📢 Отправьте @username или ID в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ad_del_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let users = db.get_ad_whitelist_users().await;
            if users.is_empty() {
                let _ = bot.answer_callback_query(q.id).text("Список рекламодателей пуст!").show_alert(true).await;
                return Ok(());
            }
            let mut rows = Vec::new();
            for (uid, uname, fname) in &users {
                let label = if let Some(un) = uname {
                    format!("❌ @{}", un)
                } else if let Some(fn_str) = fname {
                    format!("❌ {}", fn_str)
                } else {
                    format!("❌ ID {}", uid)
                };
                rows.push(vec![
                    InlineKeyboardButton::callback(label, format!("ad_d_{}_{}", uid, cid))
                ]);
            }
            rows.push(vec![
                InlineKeyboardButton::callback("« Назад к рекламе", format!("admin_menu_whitelist_ad_{}", cid))
            ]);
            let _ = bot.edit_message_text(
                chat_id,
                message_id,
                "📢 <b>[УДАЛЕНИЕ РЕКЛАМОДАТЕЛЯ]</b>\n\nНажмите на пользователя, которого хотите удалить из белого списка рекламы:"
            ).parse_mode(ParseMode::Html).reply_markup(InlineKeyboardMarkup::new(rows)).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("ad_d_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                db.remove_ad_whitelist_user(uid).await;
                let _ = bot.answer_callback_query(q.id).text("🗑️ Пользователь удален из белого списка рекламы!").show_alert(true).await;
                let users = db.get_ad_whitelist_users().await;
                let text = render_ad_whitelist_text(&users);
                let kb = build_ad_whitelist_keyboard(cid);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_menu_whitelist_channels_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            sync_all_whitelisted_channels(&bot, &db, &http_client).await;
            let channels = db.get_whitelisted_channels_list().await;
            let text = render_whitelist_channels_text(&channels);
            let kb = build_whitelist_channels_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_whitelist_channels_sync_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            sync_all_whitelisted_channels(&bot, &db, &http_client).await;
            let channels = db.get_whitelisted_channels_list().await;
            let text = render_whitelist_channels_text(&channels);
            let kb = build_whitelist_channels_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).text("🔄 Названия доступных каналов обновлены!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_whitelist_channel_add_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForWhitelistChannelAdd { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "📢 <b>[ДОБАВЛЕНИЕ В БЕЛЫЙ СПИСОК КАНАЛОВ И ЧАТОВ]</b>\n\n\
                Отправьте в ответ числовой ID (например: <code>-1002527332271</code>), <code>@username</code> или название канала (например: <code>анон центр</code>):\n\n\
                <i>• Канал сможет отправлять сообщения в группу.\n\
                • Участники смогут упоминать его и отправлять ссылки без блокировки.</i>",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("📢 Отправьте ID, @username или название в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_whitelist_channel_del_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForWhitelistChannelDel { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "📢 <b>[УДАЛЕНИЕ ИЗ БЕЛОГО СПИСКА]</b>\n\n\
                Отправьте ID, @username или название канала/чата для удаления из списка разрешенных:",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("📢 Отправьте ID, @username или название в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    // 1. Password Admin Panel Login
    if let Some(rest) = data.strip_prefix("admin_login_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, target_cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступ разрешен только администраторам группы!").show_alert(true).await;
                return Ok(());
            }

            if db.is_admin_authenticated(target_cid, user_id).await {
                refresh_admin_panel(&bot, chat_id, target_cid, message_id, &db, &cfg, user_id).await;
                let _ = bot.answer_callback_query(q.id).text("🔓 Доступ открыт!").await;
                return Ok(());
            }

            db.set_pending_action(user_id, PendingAction::WaitingForPassword { target_chat_id: target_cid }).await;

            let pm_res = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🔐 <b>Вход в панель администратора:</b>\n\nОтправьте в ответ мастер-пароль для открытия панели настроек:",
            ).parse_mode(ParseMode::Html).await;

            if pm_res.is_ok() {
                let _ = bot.answer_callback_query(q.id).text("🔑 Запрос отправлен в ЛС бота! Отправьте мастер-пароль").show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("⚠️ Откройте ЛС с ботом и нажмите /start для ввода пароля, либо отправьте мастер-пароль в чат").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if data == "pm_prompt_password" {
        db.set_pending_action(user_id, PendingAction::WaitingForPassword { target_chat_id: -1003018474298 }).await;
        let _ = bot.answer_callback_query(q.id).await;
        let _ = bot.send_message_auto(
            teloxide::types::ChatId(user_id as i64),
            "🔐 <b>Авторизация в скрытом пульте управления:</b>\n\nОтправьте мастер-пароль в чат (сообщение будет удалено сразу после ввода для безопасности):",
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if data == "pm_user_help" {
        let help_text = crate::handlers::group::render_help_main_text(&q.from.first_name);
        let default_chat = cfg.default_chat_id.unwrap_or(0);
        let kb = crate::handlers::group::build_help_keyboard(default_chat, "main");
        let _ = bot
            .send_message_auto(teloxide::types::ChatId(user_id as i64), help_text)
            .parse_mode(ParseMode::Html)
            .reply_markup(kb)
            .await;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    // 2. Snake Game Movements
    if data.starts_with("snake_") {
        if let Some(mut game) = db.get_snake_game(message_id.0).await {
            if game.user_id != user_id {
                let _ = bot.answer_callback_query(q.id).text("Не ваша змейка! Начните свою командой /game").await;
                return Ok(());
            }

            if !game.game_over {
                let (dr, dc) = match data.as_str() {
                    "snake_up" => (-1, 0),
                    "snake_down" => (1, 0),
                    "snake_left" => (0, -1),
                    "snake_right" => (0, 1),
                    _ => (0, 0),
                };

                let head = game.snake[0];
                let new_head = (head.0 + dr, head.1 + dc);

                // Check collision with walls or self
                if new_head.0 < 0 || new_head.0 >= 5 || new_head.1 < 0 || new_head.1 >= 5 || game.snake.contains(&new_head) {
                    game.game_over = true;
                } else {
                    game.snake.insert(0, new_head);
                    if new_head == game.food {
                        game.score += 1;
                        let mut free_spots = Vec::new();
                        for r in 0..5 {
                            for c in 0..5 {
                                if !game.snake.contains(&(r, c)) {
                                    free_spots.push((r, c));
                                }
                            }
                        }
                        if free_spots.is_empty() {
                            game.game_over = true;
                        } else {
                            let new_food = {
                                let mut rng = rand::thread_rng();
                                free_spots[rng.gen_range(0..free_spots.len())]
                            };
                            game.food = new_food;
                        }
                    } else {
                        game.snake.pop();
                    }
                }

                db.save_snake_game(message_id.0, game.clone()).await;
                let board = render_snake_board(&game);
                let _ = bot.edit_message_text(chat_id, message_id, board).parse_mode(ParseMode::Html).reply_markup(get_snake_keyboard()).await;
            }

            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // 3. Marriage callbacks
    if let Some(rest) = data.strip_prefix("marry_accept_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let u1: u64 = parts[0].parse().unwrap_or(0);
            let u2: u64 = parts[1].parse().unwrap_or(0);

            if user_id != u2 {
                let _ = bot.answer_callback_query(q.id).text("Это предложение сделано не вам!").show_alert(true).await;
                return Ok(());
            }

            let proposer_name = match db.take_proposal(u2).await {
                Some((p_id, name)) if p_id == u1 => name,
                _ => "Партнер".to_string(),
            };

            let acceptor_name = q.from.first_name.clone();
            db.marry(u1, proposer_name.clone(), u2, acceptor_name.clone()).await;

            let text = format!(
                "🎉 <b>ГОРЬКО! СВАДЬБА СОСТОЯЛАСЬ!</b>\n\n\
                💍 <b>{}</b> и <b>{}</b> теперь официально в браке!\n\
                Совет да любовь молодым! 🥂🍾",
                proposer_name, acceptor_name
            );

            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("💍 Поздравляем со свадьбой!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("marry_decline_") {
        if let Ok(u2) = rest.parse::<u64>() {
            if user_id != u2 {
                let _ = bot.answer_callback_query(q.id).text("Это предложение сделано не вам!").show_alert(true).await;
                return Ok(());
            }
            db.take_proposal(u2).await;
            let text = "💔 <b>Предложение было отклонено...</b> Сердце разбито вдребезги.";
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // 4. Group General Actions (available for all group members)
    if data == "close_panel" {
        let _ = bot.delete_message(chat_id, message_id).await;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "play_snake_now" {
        let _ = crate::games::start_snake_game_in_chat(&bot, chat_id, &db, user_id).await;
        let _ = bot.answer_callback_query(q.id).text("🐍 Игра запущена!").await;
        return Ok(());
    }

    if data == "play_dice_now" {
        if let Ok(sent) = bot.send_dice(chat_id).await {
            let bot_del = bot.clone();
            let mid = sent.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let _ = bot_del.delete_message(chat_id, mid).await;
            });
        }
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "help_war" {
        let _ = bot.answer_callback_query(q.id).text("⚔️ Ответьте на сообщение игрока /war или напишите /war @username").show_alert(true).await;
        return Ok(());
    }

    if data == "help_merry" {
        let _ = bot.answer_callback_query(q.id).text("💍 Чтобы сделать предложение, ответьте на сообщение /merry или напишите /merry @username").show_alert(true).await;
        return Ok(());
    }

    if data == "help_glass" {
        let _ = bot.answer_callback_query(q.id).text("🪞 Ответьте на сообщение пользователя /glass, чтобы включить троллинг на 1 минуту!").show_alert(true).await;
        return Ok(());
    }

    if data == "help_anon" {
        let _ = bot.answer_callback_query(q.id).text("💌 Напишите /anon [текст записки]. Записка появится анонимно! Действует кулдаун 2 часа на весь чат.").show_alert(true).await;
        return Ok(());
    }

    if data == "help_crush" {
        let _ = bot.answer_callback_query(q.id).text("💘 Напишите /crush @username. Это анонимно! Если человек тоже укажет вас, бот свяжет вас в ЛС.").show_alert(true).await;
        return Ok(());
    }

    if data == "user_cookie" {
        match db.check_and_update_cookie(user_id).await {
            Ok(()) => {
                let _ = bot.answer_callback_query(q.id).text("🥠 Разламываем печенье...").await;
                let user_name = q.from.username.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| q.from.first_name.clone());
                let pred = crate::groq::generate_cookie_prediction(&http_client, &cfg.groq_api_key, &user_name).await;
                let reply = format!(
                    "🥠 <b>[НОВОГОДНЕЕ ПЕЧЕНЬЕ С ПРЕДСКАЗАНИЕМ 2027]</b> ❄️ ❅ ❆\n\n\
                    <b>{}</b> <i>разламывает хрустящее золотистое печенье...</i> ✨\n\n\
                    📜 <b>Внутри записка:</b>\n\
                    <i>«{}»</i>\n\n\
                    ⏳ <i>Следующее печенье вы сможете открыть через 6 часов.</i>\n\n\
                    ⏱️ <i>Сообщение исчезнет через 30 секунд</i>",
                    crate::handlers::group::html_escape(&user_name),
                    crate::handlers::group::html_escape(&pred)
                );
                if let Ok(sent) = bot.send_message_auto(chat_id, reply).parse_mode(ParseMode::Html).await {
                    let bot_del = bot.clone();
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                        let _ = bot_del.delete_message(chat_id, mid).await;
                    });
                }
            }
            Err(remaining) => {
                let hours = remaining / 3600;
                let mins = (remaining % 3600) / 60;
                let secs = remaining % 60;
                let alert = format!("⏳ Ваше следующее печенье предсказаний будет готово через: {} ч. {} мин. {} сек.", hours, mins, secs);
                let _ = bot.answer_callback_query(q.id).text(alert).show_alert(true).await;
            }
        }
        return Ok(());
    }

    if data == "user_tree" {
        let _ = bot
            .answer_callback_query(q.id)
            .text("📊 Штаб Гринча теперь открывается командой /grinch")
            .show_alert(true)
            .await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("gr_hint_") {
        if let Ok(riddle_id) = rest.parse::<u32>() {
            let active = db.get_grinch_riddle(chat_id.0).await;
            let hint = if active.as_ref().map(|a| a.riddle_id == riddle_id).unwrap_or(false) {
                crate::grinch::hint_text(riddle_id)
                    .unwrap_or_else(|| "💡 Подсказка недоступна.".to_string())
            } else {
                "❄️ Эта загадка уже разгадана или заменена новой.".to_string()
            };
            let _ = bot.answer_callback_query(q.id).text(hint).show_alert(true).await;
        } else {
            let _ = bot.answer_callback_query(q.id).await;
        }
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("gr_next_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if cid != chat_id.0 {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Эта кнопка работает только в своём чате.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            let now = chrono::Utc::now().timestamp();
            if !crate::grinch::is_running_at(now) {
                let alert = if now < crate::grinch::event_start_ts() {
                    "⏳ Операция «Гринч» ещё не началась. Старт — 23 декабря 2026 в 00:00 (UTC+2)."
                } else {
                    "🏁 Операция «Гринч» завершена. Ждём новогоднюю амнистию!"
                };
                let _ = bot.answer_callback_query(q.id).text(alert).show_alert(true).await;
                return Ok(());
            }
            let solved_at = db.get_grinch_solved_at(cid).await;
            let remaining = crate::grinch::solve_cooldown_remaining(now, solved_at);
            if remaining > 0 {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text(format!(
                        "⏳ Новая загадка появится через {}.",
                        crate::grinch::format_cooldown_remaining(remaining)
                    ))
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if let Some(active) = db.get_grinch_riddle(cid).await {
                if now - active.created_at < crate::grinch::RIDDLE_ROTATE_SECS {
                    let _ = bot
                        .answer_callback_query(q.id)
                        .text("🧩 Сначала разгадайте текущую загадку — напишите ответ прямо в чат!")
                        .show_alert(true)
                        .await;
                    return Ok(());
                }
            }
            let _ = bot
                .answer_callback_query(q.id)
                .text("🧩 Гринч готовит следующую загадку…")
                .await;
            if crate::grinch::post_next_riddle(&bot, &db, cid).await.is_none() {
                let _ = bot
                    .send_message_auto(ChatId(cid), "❄️ Не получилось достать загадку. Попробуйте ещё раз чуть позже.")
                    .await;
            }
            return Ok(());
        }
    }

    if data == "user_santa" {
        let pts = db.get_winter_points(user_id).await;
        let top = db.get_winter_leaderboard(5).await;
        let mut text = crate::handlers::group::render_santa_text_with_stats(pts, &top);
        text.push_str("\n\n⏱️ <i>Сообщение исчезнет через 30 секунд</i>");
        let kb = InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback("❌ Закрыть", "close_panel".to_string()),
        ]]);
        if let Ok(sent) = bot.send_message_auto(chat_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await {
            let bot_del = bot.clone();
            let mid = sent.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let _ = bot_del.delete_message(chat_id, mid).await;
            });
        }
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if let Some(gift_id) = data.strip_prefix("santa_gift_") {
        match db.claim_santa_gift(gift_id, user_id).await {
            Ok((coins, pts, cnt, max_c)) => {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text(format!("🎁 Подарок получен! +{} 🪙 и +{} ❄️ ({}/{})", coins, pts, cnt, max_c))
                    .show_alert(true)
                    .await;
                if cnt >= max_c {
                    let done_text = "🎅 <b>РЕЙД ДЕДА МОРОЗА ЗАВЕРШЁН</b> 🌲\n───────────────────────\n✅ Все подарки разобраны!";
                    let _ = bot
                        .edit_message_text(chat_id, message_id, done_text)
                        .parse_mode(ParseMode::Html)
                        .await;
                }
            }
            Err("already") => {
                let _ = bot.answer_callback_query(q.id).text("🎁 Вы уже забрали свой подарок в этом рейде!").show_alert(true).await;
            }
            Err("exhausted") | Err(_) => {
                let _ = bot.answer_callback_query(q.id).text("❄️ Подарки уже разобрали или рейд закончился.").show_alert(true).await;
            }
        }
        return Ok(());
    }

    // AirDrop Claim Handler (100% Synchronized with Web Dashboard)
    if let Some(rest) = data.strip_prefix("airdrop_claim_") {
        let uname = q.from.username.as_deref().unwrap_or("anon");
        let fname = &q.from.first_name;
        let resp = http_client.post(crate::config::dashboard_airdrop_claim_url()).header("X-Apex-Bridge", crate::config::bridge_secret())
            .json(&serde_json::json!({
                "airdrop_id": rest,
                "user_id": user_id,
                "username": uname,
                "first_name": fname
            }))
            .send()
            .await;

        if let Ok(res) = resp {
            if let Ok(json) = res.json::<serde_json::Value>().await {
                let msg = json.get("message").and_then(|v| v.as_str()).unwrap_or("Готово!");
                let _ = bot.answer_callback_query(q.id).text(msg).show_alert(true).await;
                return Ok(());
            }
        }
        let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось забрать долю. Попробуйте снова.").show_alert(true).await;
        return Ok(());
    }

    if data == "user_track_help" {
        let _ = bot.answer_callback_query(q.id).text("🎧 Отправьте в чат: апекс трек [название песни или ссылка]").show_alert(true).await;
        return Ok(());
    }

    // Music Player controls
    if let Some(rest) = data.strip_prefix("music_seek_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let delta = parts[0].parse::<i64>().unwrap_or(0);
            let cid = parts[1].parse::<i64>().unwrap_or(0);

            if cid != 0 {
                if let Some(track) = db.get_music_track(cid).await {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                    let is_public_dj = db.is_music_public_dj(cid).await;
                    let is_author = track.requested_by_id == user_id;
                    let is_free_media = track.media_type == "movie" || track.media_type == "serial";

                    if !is_free_media && !is_author && !is_adm && !is_public_dj {
                        let _ = bot.answer_callback_query(q.id).text("❌ Перематывать видео могут только автор, администраторы, или если открыт общий доступ!").show_alert(true).await;
                        return Ok(());
                    }

                    let resp = crate::config::post_voice(&http_client, "/seek")
                        .json(&serde_json::json!({ "chat_id": cid, "delta_secs": delta }))
                        .send()
                        .await;

                    if let Ok(res) = resp {
                        if let Ok(sdata) = res.json::<serde_json::Value>().await {
                            let status = sdata.get("status").and_then(|v| v.as_str()).unwrap_or("");
                            if status == "ok" {
                                let new_pos = sdata.get("new_pos").and_then(|v| v.as_i64()).unwrap_or(0);
                                let duration = sdata.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
                                let m = new_pos / 60;
                                let s = new_pos % 60;
                                let dur_m = duration / 60;
                                let dur_s = duration % 60;
                                let arrow = if delta > 0 { "⏩ +" } else { "⏪ " };
                                let toast = format!("{} {}с (Позиция: {:02}:{:02} / {:02}:{:02})", arrow, delta.abs(), m, s, dur_m, dur_s);
                                let _ = bot.answer_callback_query(q.id).text(toast).await;
                                return Ok(());
                            } else if status == "skipped" {
                                let _ = bot.answer_callback_query(q.id).text("⏭️ Достигнут конец видео, переключено на следующее!").await;
                                return Ok(());
                            }
                        }
                    }
                    let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось перемотать поток.").await;
                } else {
                    let _ = bot.answer_callback_query(q.id).text("Сейчас ничего не воспроизводится.").show_alert(true).await;
                }
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_pause_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if track.requested_by_id != user_id && !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("❌ Управлять треком может только автор трека или администратор чата!").show_alert(true).await;
                    return Ok(());
                }

                if let Some(now_playing) = db.toggle_music_pause(cid).await {
                    let endpoint = if now_playing { "/resume" } else { "/pause" };
                    let _ = crate::config::post_voice(&http_client, endpoint).json(&serde_json::json!({ "chat_id": cid })).send().await;

                    let is_public_dj = db.is_music_public_dj(cid).await;
                    let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
                    let text = render_music_player_text(&track.title, &track.requested_by, now_playing, track.volume, is_public_dj, track.is_8d, track.is_video, &track.media_type);
                    let kb = build_music_player_keyboard(cid, now_playing, is_public_dj, track.is_8d, has_seek);
                    let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    let action_notice = if now_playing { "▶️ Воспроизведение возобновлено" } else { "⏸️ Трек поставлен на паузу" };
                    let _ = bot.answer_callback_query(q.id).text(action_notice).await;
                }
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_stop_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if track.requested_by_id != user_id && !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("❌ Управлять треком может только автор трека или администратор чата!").show_alert(true).await;
                    return Ok(());
                }

                let _ = crate::config::post_voice(&http_client, "/stop").json(&serde_json::json!({ "chat_id": cid })).send().await;
                db.stop_music(cid).await;
                let user_name = q.from.username.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| q.from.first_name.clone());
                let text = format!(
                    "⏹️ <b>[МУЗЫКАЛЬНЫЙ / ВИДЕОПЛЕЕР ОСТАНОВЛЕН]</b>\n\n\
                    🎵 Воспроизведение <code>{}</code> остановлено пользователем <b>{}</b>.\n\
                    🎙️ Ассистент покинул голосовой / видеочат.",
                    crate::handlers::group::html_escape(&track.title),
                    crate::handlers::group::html_escape(&user_name)
                );
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("⏹️ Воспроизведение остановлено!").await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_volup_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if track.requested_by_id != user_id && !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("❌ Управлять треком может только автор трека или администратор чата!").show_alert(true).await;
                    return Ok(());
                }

                if let Some(new_vol) = db.adjust_music_volume(cid, 10).await {
                    let _ = crate::config::post_voice(&http_client, "/volume").json(&serde_json::json!({ "chat_id": cid, "volume": new_vol })).send().await;

                    let is_public_dj = db.is_music_public_dj(cid).await;
                    let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
                    let text = render_music_player_text(&track.title, &track.requested_by, track.is_playing, new_vol, is_public_dj, track.is_8d, track.is_video, &track.media_type);
                    let kb = build_music_player_keyboard(cid, track.is_playing, is_public_dj, track.is_8d, has_seek);
                    let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    let _ = bot.answer_callback_query(q.id).text(format!("🔊 Громкость: {}%", new_vol)).await;
                }
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_voldown_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if track.requested_by_id != user_id && !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("❌ Управлять треком может только автор трека или администратор чата!").show_alert(true).await;
                    return Ok(());
                }

                if let Some(new_vol) = db.adjust_music_volume(cid, -10).await {
                    let _ = crate::config::post_voice(&http_client, "/volume").json(&serde_json::json!({ "chat_id": cid, "volume": new_vol })).send().await;

                    let is_public_dj = db.is_music_public_dj(cid).await;
                    let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
                    let text = render_music_player_text(&track.title, &track.requested_by, track.is_playing, new_vol, is_public_dj, track.is_8d, track.is_video, &track.media_type);
                    let kb = build_music_player_keyboard(cid, track.is_playing, is_public_dj, track.is_8d, has_seek);
                    let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    let _ = bot.answer_callback_query(q.id).text(format!("🔉 Громкость: {}%", new_vol)).await;
                }
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_toggle8d_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                let is_public_dj = db.is_music_public_dj(cid).await;
                if track.requested_by_id != user_id && !is_adm && !is_public_dj {
                    let _ = bot.answer_callback_query(q.id).text("❌ Управлять 8D эффектом может автор трека или администратор!").show_alert(true).await;
                    return Ok(());
                }

                let resp = crate::config::post_voice(&http_client, "/toggle_8d").json(&serde_json::json!({ "chat_id": cid })).send().await;
                let new_8d = if let Ok(res) = resp {
                    if let Ok(d) = res.json::<serde_json::Value>().await {
                        d.get("is_8d").and_then(|v| v.as_bool()).unwrap_or(!track.is_8d)
                    } else {
                        !track.is_8d
                    }
                } else {
                    !track.is_8d
                };

                let mut updated = track.clone();
                updated.is_8d = new_8d;
                db.set_music_track(cid, updated.clone()).await;

                let has_seek = updated.is_video || updated.media_type == "movie" || updated.media_type == "serial";
                let text = render_music_player_text(&updated.title, &updated.requested_by, updated.is_playing, updated.volume, is_public_dj, new_8d, updated.is_video, &updated.media_type);
                let kb = build_music_player_keyboard(cid, updated.is_playing, is_public_dj, new_8d, has_seek);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;

                let alert_msg = if new_8d {
                    "🎧 Режим 8D Audio ВКЛЮЧЕН!\nЗвук плавно вращается вокруг головы 🌀 (наденьте наушники)"
                } else {
                    "🎧 Режим 8D Audio выключен (стандартное стерео)."
                };
                let _ = bot.answer_callback_query(q.id).text(alert_msg).show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_toggledj_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                if track.requested_by_id != user_id && !is_adm {
                    let _ = bot.answer_callback_query(q.id).text("❌ Только автор плейлиста или администратор чата может делиться доступом!").show_alert(true).await;
                    return Ok(());
                }

                let new_dj_state = db.toggle_music_public_dj(cid).await;
                let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
                let text = render_music_player_text(&track.title, &track.requested_by, track.is_playing, track.volume, new_dj_state, track.is_8d, track.is_video, &track.media_type);
                let kb = build_music_player_keyboard(cid, track.is_playing, new_dj_state, track.is_8d, has_seek);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;

                let alert_msg = if new_dj_state {
                    "✅ Доступ открыт! Теперь любой участник чата может добавлять треки и видео в очередь."
                } else {
                    "🔒 Доступ закрыт: добавлять треки могут только автор и администраторы."
                };
                let _ = bot.answer_callback_query(q.id).text(alert_msg).show_alert(true).await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_skip_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if let Some(track) = db.get_music_track(cid).await {
                let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                let is_public_dj = db.is_music_public_dj(cid).await;
                let is_free_media = track.media_type == "movie" || track.media_type == "serial";
                if !is_free_media && track.requested_by_id != user_id && !is_adm && !is_public_dj {
                    let _ = bot.answer_callback_query(q.id).text("❌ Пропускать треки могут автор, администраторы, или если открыт общий доступ!").show_alert(true).await;
                    return Ok(());
                }

                let resp = crate::config::post_voice(&http_client, "/skip").json(&serde_json::json!({ "chat_id": cid })).send().await;
                if let Ok(res) = resp {
                    if let Ok(data) = res.json::<serde_json::Value>().await {
                        let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("");
                        if status == "ok" {
                            let next_title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Следующий трек");
                            let next_url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");
                            let next_req_by = data.get("requested_by").and_then(|v| v.as_str()).unwrap_or(&track.requested_by);
                            let next_req_id = data.get("requested_by_id").and_then(|v| v.as_u64()).unwrap_or(track.requested_by_id);
                            let is_vid = data.get("is_video").and_then(|v| v.as_bool()).unwrap_or(false);
                            let is_8d_mode = data.get("is_8d").and_then(|v| v.as_bool()).unwrap_or(false);
                            let med_type = data.get("media_type").and_then(|v| v.as_str()).unwrap_or("audio");

                            let mut updated = track.clone();
                            updated.title = next_title.to_string();
                            updated.url = next_url.to_string();
                            updated.requested_by = next_req_by.to_string();
                            updated.requested_by_id = next_req_id;
                            updated.is_video = is_vid;
                            updated.is_8d = is_8d_mode;
                            updated.media_type = med_type.to_string();
                            db.set_music_track(cid, updated).await;

                            let has_seek = is_vid || med_type == "movie" || med_type == "serial";
                            let text = render_music_player_text(next_title, next_req_by, true, track.volume, is_public_dj, is_8d_mode, is_vid, med_type);
                            let kb = build_music_player_keyboard(cid, true, is_public_dj, is_8d_mode, has_seek);
                            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                            let _ = bot.answer_callback_query(q.id).text(format!("⏭️ Пропущено! Сейчас играет: {}", next_title)).await;
                            return Ok(());
                        } else if status == "empty" {
                            db.stop_music(cid).await;
                            let user_name = q.from.username.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| q.from.first_name.clone());
                            let text = format!(
                                "⏹️ <b>[ОЧЕРЕДЬ ТРЕКОВ И ВИДЕО ЗАВЕРШЕНА]</b>\n\n\
                                🎵 Последний трек пропущен пользователем <b>{}</b>.\n\
                                🎙️ Ассистент покинул голосовой / видеочат.",
                                crate::handlers::group::html_escape(&user_name)
                            );
                            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).await;
                            let _ = bot.answer_callback_query(q.id).text("⏹️ Очередь пуста, плеер остановлен.").await;
                            return Ok(());
                        }
                    }
                }
                let _ = bot.answer_callback_query(q.id).text("⚠️ Не удалось пропустить трек.").await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_queue_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let resp = crate::config::get_voice(&http_client, &format!("/queue?chat_id={}", cid)).send().await;
            if let Ok(res) = resp {
                if let Ok(data) = res.json::<serde_json::Value>().await {
                    let current_opt = data.get("current");
                    let queue_arr = data.get("queue").and_then(|v| v.as_array());

                    let mut text = String::from("📋 <b>[ПЛЕЙЛИСТ И ОЧЕРЕДЬ ВОСПРОИЗВЕДЕНИЯ]</b> 🎶\n\n");
                    if let Some(cur) = current_opt {
                        if !cur.is_null() {
                            let cur_title = cur.get("title").and_then(|v| v.as_str()).unwrap_or("Неизвестный трек");
                            let cur_user = cur.get("requested_by").and_then(|v| v.as_str()).unwrap_or("Пользователь");
                            let is_vid = cur.get("is_video").and_then(|v| v.as_bool()).unwrap_or(false);
                            let prefix = if is_vid { "🎬 [Видео]" } else { "🎵" };
                            text.push_str(&format!("▶️ <b>Сейчас воспроизводится:</b>\n• {} <code>{}</code> ({})\n\n", prefix, crate::handlers::group::html_escape(cur_title), cur_user));
                        } else {
                            text.push_str("▶️ <i>Сейчас ничего не воспроизводится.</i>\n\n");
                        }
                    }
                    text.push_str("📝 <b>Далее в очереди:</b>\n");
                    if let Some(q_items) = queue_arr {
                        if q_items.is_empty() {
                            text.push_str("<i>Очередь пуста. Отправьте <code>апекс трек [название]</code> или <code>апекс видео [ссылка]</code>, чтобы добавить!</i>\n");
                        } else {
                            for item in q_items {
                                let pos = item.get("pos").and_then(|v| v.as_i64()).unwrap_or(0);
                                let item_title = item.get("title").and_then(|v| v.as_str()).unwrap_or("Трек");
                                let item_req = item.get("requested_by").and_then(|v| v.as_str()).unwrap_or("Участник");
                                let is_vid = item.get("is_video").and_then(|v| v.as_bool()).unwrap_or(false);
                                let prefix = if is_vid { "🎬" } else { "🎵" };
                                text.push_str(&format!("{}. {} <code>{}</code> (от {})\n", pos, prefix, crate::handlers::group::html_escape(item_title), item_req));
                            }
                        }
                    } else {
                        text.push_str("<i>Очередь пуста.</i>\n");
                    }

                    let kb = InlineKeyboardMarkup::new(vec![
                        vec![
                            InlineKeyboardButton::callback("⏭️ Пропустить", format!("music_skip_{}", cid)),
                            InlineKeyboardButton::callback("🔄 Обновить", format!("music_queue_{}", cid)),
                        ],
                        vec![
                            InlineKeyboardButton::callback("❌ Закрыть", "close_panel".to_string()),
                        ],
                    ]);
                    if let Ok(sent) = bot.send_message_auto(chat_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await {
                        let bot_del = bot.clone();
                        let mid = sent.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                            let _ = bot_del.delete_message(chat_id, mid).await;
                        });
                    }
                    let _ = bot.answer_callback_query(q.id).await;
                    return Ok(());
                }
            }
            let _ = bot.answer_callback_query(q.id).text("ℹ️ Очередь пуста или сервис недоступен.").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("music_refresh_") {
        if let Ok(cid) = rest.parse::<i64>() {
            // Keep DB synced with assistant queue
            if let Ok(res) = crate::config::get_voice(&http_client, &format!("/queue?chat_id={}", cid)).send().await {
                if let Ok(qdata) = res.json::<serde_json::Value>().await {
                    if let Some(cur) = qdata.get("current") {
                        if !cur.is_null() {
                            let title = cur.get("title").and_then(|v| v.as_str()).unwrap_or("");
                            let req = cur.get("requested_by").and_then(|v| v.as_str()).unwrap_or("");
                            let req_id = cur.get("requested_by_id").and_then(|v| v.as_u64()).unwrap_or(0);
                            let url = cur.get("url").and_then(|v| v.as_str()).unwrap_or("");
                            let is_vid = cur.get("is_video").and_then(|v| v.as_bool()).unwrap_or(false);
                            let is_8d_mode = cur.get("is_8d").and_then(|v| v.as_bool()).unwrap_or(false);
                            let med_type = cur.get("media_type").and_then(|v| v.as_str()).unwrap_or("audio");
                            if let Some(mut existing) = db.get_music_track(cid).await {
                                existing.title = title.to_string();
                                existing.requested_by = req.to_string();
                                if req_id != 0 {
                                    existing.requested_by_id = req_id;
                                }
                                existing.url = url.to_string();
                                existing.is_video = is_vid;
                                existing.is_8d = is_8d_mode;
                                existing.media_type = med_type.to_string();
                                db.set_music_track(cid, existing).await;
                            }
                        } else {
                            db.stop_music(cid).await;
                        }
                    }
                }
            }

            if let Some(track) = db.get_music_track(cid).await {
                let is_public_dj = db.is_music_public_dj(cid).await;
                let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
                let text = render_music_player_text(&track.title, &track.requested_by, track.is_playing, track.volume, is_public_dj, track.is_8d, track.is_video, &track.media_type);
                let kb = build_music_player_keyboard(cid, track.is_playing, is_public_dj, track.is_8d, has_seek);
                let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).text("🔄 Консоль обновлена!").await;
            } else {
                let _ = bot.answer_callback_query(q.id).text("Трек уже не воспроизводится.").show_alert(true).await;
            }
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("open_user_menu_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let text = render_user_menu_text(&q.from);
            let kb = build_group_user_keyboard(cid);
            let _ = bot.edit_message_text(chat_id, message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("voice_tldr_") {
        if let Some(transcript) = db.get_voice_transcript(rest).await {
            let _ = bot.answer_callback_query(q.id).text("Слушаю, ща перескажу...").await;
            match crate::groq::summarize_text(&http_client, &cfg.groq_api_key, &transcript).await {
                Ok(summary) => {
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::callback("📜 Весь текст", format!("voice_full_{}", rest)),
                    ]]);
                    let reply_text = format!(
                        "🗣️ <b>В двух словах о чём тут:</b>\n\n\
                        {}\n\n\
                        <i>(если лень слушать)</i>",
                        crate::handlers::group::html_escape(&summary)
                    );
                    let _ = bot.edit_message_text(chat_id, message_id, reply_text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                }
                Err(_) => {
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::callback("📝 В двух словах", format!("voice_tldr_{}", rest)),
                    ]]);
                    let reply_text = format!(
                        "📝 <b>Вот что там сказали:</b>\n\n\
                        «{}»",
                        crate::handlers::group::html_escape(&transcript)
                    );
                    let _ = bot.edit_message_text(chat_id, message_id, reply_text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                }
            }
        } else {
            let _ = bot.answer_callback_query(q.id).text("Не успел разобрать этот войс, перешли его еще раз.").show_alert(true).await;
        }
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("voice_full_") {
        if let Some(transcript) = db.get_voice_transcript(rest).await {
            let _ = bot.answer_callback_query(q.id).await;
            let kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback("📝 В двух словах", format!("voice_tldr_{}", rest)),
            ]]);
            let reply_text = format!(
                "📝 <b>Дословный текст из войса:</b>\n\n\
                «{}»",
                crate::handlers::group::html_escape(&transcript)
            );
            let _ = bot.edit_message_text(chat_id, message_id, reply_text).parse_mode(ParseMode::Html).reply_markup(kb).await;
        } else {
            let _ = bot.answer_callback_query(q.id).text("Текст этого войса не сохранился.").show_alert(true).await;
        }
        return Ok(());
    }

    // 5. Group Admin Panel & Toggles (strictly restricted to group admins / owners)
    if let Some(rest) = data.strip_prefix("open_admin_panel_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Панель настроек доступна только владельцу чата (7823802800) и администраторам!").show_alert(true).await;
                return Ok(());
            }

            let is_auth = db.is_admin_authenticated(cid, user_id).await;
            if !is_auth {
                db.set_pending_action(user_id, PendingAction::WaitingForPassword { target_chat_id: cid }).await;
                let _ = bot.send_message_auto(
                    teloxide::types::ChatId(user_id as i64),
                    "🔐 <b>Вход в панель администратора:</b>\n\nОтправьте в ответ мастер-пароль для открытия настроек чата:",
                ).parse_mode(ParseMode::Html).await;
                let _ = bot.answer_callback_query(q.id).text("🔒 Введите мастер-пароль в ЛС бота или напишите его в чате.").show_alert(true).await;
                return Ok(());
            }

            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // Admin Panel Tab switching
    if let Some(rest) = data.strip_prefix("admin_tab_actions_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Управление панелью доступно только Администрации!").show_alert(true).await;
                return Ok(());
            }
            db.set_admin_tab(cid, user_id, "actions").await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_actions_sub_") {
        if let Some((section, cid_s)) = rest.rsplit_once('_') {
            if let Ok(cid) = cid_s.parse::<i64>() {
                if matches!(section, "users" | "fun" | "service" | "mass") {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
                    if !is_adm {
                        let _ = bot
                            .answer_callback_query(q.id)
                            .text("⛔ Управление панелью доступно только Администрации!")
                            .show_alert(true)
                            .await;
                        return Ok(());
                    }
                    if section == "mass"
                        && user_id != crate::config::COIN_GRANT_OWNER_ID
                    {
                        let _ = bot
                            .answer_callback_query(q.id)
                            .text("⛔ Массовые действия доступны только владельцу бота.")
                            .show_alert(true)
                            .await;
                        return Ok(());
                    }
                    db.set_admin_tab(cid, user_id, &format!("actions_{}", section)).await;
                    refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
                    let _ = bot.answer_callback_query(q.id).await;
                    return Ok(());
                }
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_tab_modules_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Управление панелью доступно только Администрации!").show_alert(true).await;
                return Ok(());
            }
            db.set_admin_tab(cid, user_id, "modules").await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_tab_mutes_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Управление панелью доступно только Администрации!").show_alert(true).await;
                return Ok(());
            }
            db.set_admin_tab(cid, user_id, "mutes").await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // Admin Presets
    if let Some(rest) = data.strip_prefix("admin_preset_chill_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            if let Some(mut chat) = db.get_chat(cid).await {
                chat.anti_raid = false;
                chat.ai_enabled = true;
                chat.voice_scan = true;
                chat.auto_slowmode = false;
                chat.auto_delete_service = true;
                chat.name_scan = false;
                chat.anti_channel = false;
                chat.anti_nuke = true;
                db.add_or_update_chat(chat).await;
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🟢 Пресет «Чилл» применён!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_preset_standard_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            if let Some(mut chat) = db.get_chat(cid).await {
                chat.anti_raid = false;
                chat.ai_enabled = true;
                chat.voice_scan = true;
                chat.auto_slowmode = false;
                chat.auto_delete_service = true;
                chat.name_scan = true;
                chat.anti_channel = true;
                chat.anti_nuke = true;
                db.add_or_update_chat(chat).await;
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🟡 Пресет «Стандарт» применён!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_preset_siege_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            if let Some(mut chat) = db.get_chat(cid).await {
                chat.anti_raid = true;
                chat.ai_enabled = true;
                chat.voice_scan = true;
                chat.auto_slowmode = true;
                chat.auto_delete_service = true;
                chat.name_scan = true;
                chat.anti_channel = true;
                chat.anti_nuke = true;
                db.add_or_update_chat(chat).await;
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🔴 Пресет «Осада» применён!").await;
            return Ok(());
        }
    }

    // Quick Actions
    if let Some(rest) = data.strip_prefix("admin_act_givecoins_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Выдача монет доступна только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Нужны права администратора этого чата.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            db.set_pending_action(
                user_id,
                PendingAction::WaitingForCoinGrantUsername { target_chat_id: cid },
            )
            .await;
            let prompt = "🪙 <b>ВЫДАЧА МОНЕТ</b>\n\
                ━━━━━━━━━━━━━━━\n\
                👤 <b>Шаг 1 из 2.</b> Кому начислить монеты?\n\n\
                Отправьте <b>@username</b> получателя или его <b>числовой Telegram ID</b>.\n\
                <i>Для отмены напишите «отмена».</i>";
            let _ = bot
                .send_message_auto(teloxide::types::ChatId(user_id as i64), prompt)
                .parse_mode(ParseMode::Html)
                .await;
            let _ = bot
                .answer_callback_query(q.id)
                .text("🪙 Продолжите в личке с ботом")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_takecoins_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Списание монет доступно только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Нужны права администратора этого чата.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            start_admin_economy_flow(&bot, &db, user_id, cid, AdminEconomyOp::TakeCoins).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text("➖ Продолжите в личке с ботом")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_givesnow_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Выдача снежинок доступна только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Нужны права администратора этого чата.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            start_admin_economy_flow(&bot, &db, user_id, cid, AdminEconomyOp::GiveSnowflakes).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text("❄️ Продолжите в личке с ботом")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_takesnow_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Списание снежинок доступно только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Нужны права администратора этого чата.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            start_admin_economy_flow(&bot, &db, user_id, cid, AdminEconomyOp::TakeSnowflakes).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text("➖ Продолжите в личке с ботом")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_givetitle_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Выдача титулов доступна только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Нужны права администратора этого чата.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            start_admin_economy_flow(&bot, &db, user_id, cid, AdminEconomyOp::GiveTitle).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text("🎖 Продолжите в личке с ботом")
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_give_title_") {
        let mut parts = rest.splitn(3, '_');
        let parsed = (|| {
            let target_uid = parts.next()?.parse::<u64>().ok()?;
            let cid = parts.next()?.parse::<i64>().ok()?;
            let key = parts.next()?;
            Some((target_uid, cid, key))
        })();
        if let Some((target_uid, cid, key)) = parsed {
            if user_id != crate::config::COIN_GRANT_OWNER_ID {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Выдача титулов доступна только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            if let Some(title) = crate::snowshop::title_info(key) {
                db.grant_snow_title(target_uid, key).await;
                let (uname, first_name) = db.get_user_display_info(target_uid).await;
                let label = uname
                    .map(|u| format!("@{}", u))
                    .unwrap_or_else(|| first_name.clone());
                let text = format!(
                    "🎖 <b>Титул выдан!</b>\n\
                     ━━━━━━━━━━━━━━━\n\
                     👤 <b>Получатель:</b> {} · <code>{}</code>\n\
                     🎖 <b>Титул:</b> {}\n\n\
                     <i>Титул уже надет и виден в Снежной лавке и штабе Гринча.</i>",
                    crate::handlers::group::html_escape(&label),
                    target_uid,
                    title.label
                );
                let kb = InlineKeyboardMarkup::new(vec![vec![
                    InlineKeyboardButton::callback(
                        "⬅️ В панель",
                        format!("admin_tab_actions_{}", cid),
                    ),
                ]]);
                let _ = bot
                    .edit_message_text(chat_id, message_id, text)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(kb)
                    .await;
                let _ = bot
                    .answer_callback_query(q.id)
                    .text(format!("🎖 Титул {} выдан!", title.label))
                    .await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_mass_clear_clowns_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID
                || !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await
            {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Массовые действия доступны только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            let removed = db.clear_all_clown_modes().await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text(format!("😈 Снято клоун-модов: {}", removed))
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_mass_unmute_all_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID
                || !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await
            {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Массовые действия доступны только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            let active = db.get_active_mutes(cid).await;
            let removed = active.len();
            for (uid, _name, _until) in active {
                let _ = bot
                    .restrict_chat_member(
                        teloxide::types::ChatId(cid),
                        teloxide::types::UserId(uid),
                        default_member_permissions(),
                    )
                    .await;
                db.remove_active_mute(cid, uid).await;
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text(format!("🔊 Снято мутов: {}", removed))
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_mass_reset_warns_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID
                || !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await
            {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Массовые действия доступны только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            let removed = db.reset_all_warns(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text(format!("⚠️ Снято записей с варнами: {}", removed))
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_mass_unfreeze_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID
                || !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await
            {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Массовые действия доступны только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }
            let _ = bot
                .set_chat_permissions(
                    teloxide::types::ChatId(cid),
                    default_member_permissions(),
                )
                .await;
            let had_lockdown = db.clear_chat_lockdown(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text(if had_lockdown {
                    "🔥 Чат разморожен, локдаун снят"
                } else {
                    "🔥 Чат разморожен"
                })
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_mass_reset_all_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if user_id != crate::config::COIN_GRANT_OWNER_ID
                || !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await
            {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("⛔ Массовые действия доступны только владельцу бота.")
                    .show_alert(true)
                    .await;
                return Ok(());
            }

            let active = db.get_active_mutes(cid).await;
            let mutes = active.len();
            for (uid, _name, _until) in active {
                let _ = bot
                    .restrict_chat_member(
                        teloxide::types::ChatId(cid),
                        teloxide::types::UserId(uid),
                        default_member_permissions(),
                    )
                    .await;
                db.remove_active_mute(cid, uid).await;
            }
            let _ = bot
                .set_chat_permissions(
                    teloxide::types::ChatId(cid),
                    default_member_permissions(),
                )
                .await;
            db.clear_chat_lockdown(cid).await;
            db.clear_chat_votemutes(cid).await;
            let warns = db.reset_all_warns(cid).await;
            let clowns = db.clear_all_clown_modes().await;
            let voice_bans = db.clear_all_voice_bans().await;
            let sticker_bans = db.clear_all_sticker_bans().await;
            if db.is_voice_muted(cid).await {
                let _ = crate::config::post_voice(
                    &reqwest::Client::new(),
                    &format!("/unmute_voice?chat_id={}", cid),
                )
                .send()
                .await;
                db.set_voice_muted(cid, false).await;
            }

            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot
                .answer_callback_query(q.id)
                .text(format!(
                    "🧹 Сброс выполнен. Мутов: {} · варнов: {} · клоунов: {} · войс-банов: {} · стикер-банов: {}",
                    mutes, warns, clowns, voice_bans, sticker_bans
                ))
                .show_alert(true)
                .await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_clown_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForClownTarget { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🤡 <b>Активация режима «Клоун»:</b>\n\nОтправьте в ответ @username или числовой ID пользователя, которого хотите перевести в клоун-мод.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🤡 Отправьте @username или ID в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_polite_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForPoliteTarget { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "👑 <b>Активация режима «Дворянин»:</b>\n\nОтправьте в ответ @username или числовой ID пользователя, чьи сообщения будут переводиться в изысканный дворянский стиль.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("👑 Отправьте @username или ID в ЛС боту").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_captcha_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForCaptchaTarget { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🧩 <b>[РУЧНАЯ КАПЧА: ЗАПРОС ПРОВЕРКИ]</b>\n\nОтправьте <b>@username</b> или числовой ID участника, которого хотите немедленно отправить на проверку капчей (60 сек).",
            ).parse_mode(ParseMode::Html).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🧩 Запрос цели отправлен в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("captcha_ok_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() >= 2 {
            if let (Ok(target_uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if user_id != target_uid {
                    let _ = bot.answer_callback_query(q.id).text("❌ Это не ваша капча! Вы не можете решать ее за других.").show_alert(true).await;
                    return Ok(());
                }
                if db.is_captcha_pending(cid, target_uid).await {
                    let _ = db.remove_active_captcha(cid, target_uid).await;
                    let normal_perms = ChatPermissions::SEND_MESSAGES
                        | ChatPermissions::SEND_MEDIA_MESSAGES
                        | ChatPermissions::SEND_OTHER_MESSAGES
                        | ChatPermissions::ADD_WEB_PAGE_PREVIEWS;
                    let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), UserId(target_uid), normal_perms).await;
                    let _ = bot.answer_callback_query(q.id).text("✅ Капча пройдена! Вы подтвердили, что человек.").await;

                    if let Some(msg) = q.message {
                        let ok_text = "✅ <b>[КАПЧА ПРОЙДЕНА]</b>\nПользователь успешно подтвердил, что он человек. Ограничения сняты!";
                        let _ = bot.edit_message_text(teloxide::types::ChatId(cid), msg.id(), ok_text).parse_mode(ParseMode::Html).await;
                        let bot_c = bot.clone();
                        let mid = msg.id();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            let _ = bot_c.delete_message(teloxide::types::ChatId(cid), mid).await;
                        });
                    }
                } else {
                    let _ = bot.answer_callback_query(q.id).text("ℹ️ Эта проверка уже завершена.").show_alert(true).await;
                }
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("captcha_fail_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() >= 2 {
            if let (Ok(target_uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if user_id != target_uid {
                    let _ = bot.answer_callback_query(q.id).text("❌ Это не ваша капча!").show_alert(true).await;
                    return Ok(());
                }
                if db.is_captcha_pending(cid, target_uid).await {
                    let _ = db.remove_active_captcha(cid, target_uid).await;
                    let _ = bot.ban_chat_member(teloxide::types::ChatId(cid), UserId(target_uid)).await;
                    let _ = bot.unban_chat_member(teloxide::types::ChatId(cid), UserId(target_uid)).await;
                    let _ = bot.answer_callback_query(q.id).text("❌ Неверный ответ! Вы исключены из группы.").show_alert(true).await;

                    if let Some(msg) = q.message {
                        let fail_text = "❌ <b>[КАПЧА ПРОВАЛЕНА]</b>\nНеверный выбор. Пользователь исключен из сообщества.";
                        let _ = bot.edit_message_text(teloxide::types::ChatId(cid), msg.id(), fail_text).parse_mode(ParseMode::Html).await;
                        let bot_c = bot.clone();
                        let mid = msg.id();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(10)).await;
                            let _ = bot_c.delete_message(teloxide::types::ChatId(cid), mid).await;
                        });
                    }
                } else {
                    let _ = bot.answer_callback_query(q.id).text("ℹ️ Эта проверка уже завершена.").show_alert(true).await;
                }
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("captcha_bypass_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() >= 2 {
            if let (Ok(target_uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только администраторы могут досрочно снять капчу!").show_alert(true).await;
                    return Ok(());
                }
                let _ = db.remove_active_captcha(cid, target_uid).await;
                let normal_perms = ChatPermissions::SEND_MESSAGES
                    | ChatPermissions::SEND_MEDIA_MESSAGES
                    | ChatPermissions::SEND_OTHER_MESSAGES
                    | ChatPermissions::ADD_WEB_PAGE_PREVIEWS;
                let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), UserId(target_uid), normal_perms).await;
                let _ = bot.answer_callback_query(q.id).text("🛡️ Капча снята администратором.").await;

                if let Some(msg) = q.message {
                    let text = "🛡️ <b>[КАПЧА СНЯТА]</b>\nАдминистратор снял проверку с пользователя. Ограничения аннулированы.";
                    let _ = bot.edit_message_text(teloxide::types::ChatId(cid), msg.id(), text).parse_mode(ParseMode::Html).await;
                    let bot_c = bot.clone();
                    let mid = msg.id();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = bot_c.delete_message(teloxide::types::ChatId(cid), mid).await;
                    });
                }
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_startradio_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let body = serde_json::json!({
                "chat_id": cid,
                "station": "Европа Плюс"
            });
            let _ = crate::config::post_voice(&http_client, "/radio")
                .json(&body)
                .send()
                .await;
            let _ = bot.answer_callback_query(q.id).text("📻 Радио Европа Плюс запущено в войс!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_clean20_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let start_id = message_id.0;
            let mut deleted = 0;
            for offset in 1..=20 {
                let target_mid = teloxide::types::MessageId(start_id - offset);
                if bot.delete_message(teloxide::types::ChatId(cid), target_mid).await.is_ok() {
                    deleted += 1;
                }
            }
            let log_cid = db.get_log_channel(cfg.log_channel_id).await;
            crate::logger::log_moderation(
                &bot, log_cid, "ОЧИСТКА", "🧹", "Чат",
                &format!("Администратор ID {}", user_id), "Сообщения чата",
                &format!("{} шт.", deleted), "Быстрая очистка через панель (20)", false
            ).await;
            let _ = bot.answer_callback_query(q.id).text(format!("🧹 Удалено сообщений: {}", deleted)).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_clean50_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let start_id = message_id.0;
            let mut deleted = 0;
            for offset in 1..=50 {
                let target_mid = teloxide::types::MessageId(start_id - offset);
                if bot.delete_message(teloxide::types::ChatId(cid), target_mid).await.is_ok() {
                    deleted += 1;
                }
            }
            let log_cid = db.get_log_channel(cfg.log_channel_id).await;
            crate::logger::log_moderation(
                &bot, log_cid, "ОЧИСТКА", "🧹", "Чат",
                &format!("Администратор ID {}", user_id), "Сообщения чата",
                &format!("{} шт.", deleted), "Быстрая очистка через панель (50)", false
            ).await;
            let _ = bot.answer_callback_query(q.id).text(format!("🧹 Удалено сообщений: {}", deleted)).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_freeze_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let no_send = teloxide::types::ChatPermissions::empty();
            let _ = bot.set_chat_permissions(teloxide::types::ChatId(cid), no_send).await;
            let log_cid = db.get_log_channel(cfg.log_channel_id).await;
            crate::logger::log_moderation(
                &bot, log_cid, "ЗАМОРОЗКА ЧАТА", "❄️", "Чат",
                &format!("Администратор ID {}", user_id), "Все участники",
                "До разморозки", "Заморозка через панель администратора", false
            ).await;
            let _ = bot.send_message_auto(teloxide::types::ChatId(cid), "❄️ <b>Чат временно заморожен администратором!</b>").parse_mode(ParseMode::Html).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("❄️ Чат успешно заморожен!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_unfreeze_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let default_perms = teloxide::types::ChatPermissions::SEND_MESSAGES
                | teloxide::types::ChatPermissions::SEND_MEDIA_MESSAGES
                | teloxide::types::ChatPermissions::SEND_OTHER_MESSAGES
                | teloxide::types::ChatPermissions::ADD_WEB_PAGE_PREVIEWS;
            let _ = bot.set_chat_permissions(teloxide::types::ChatId(cid), default_perms).await;
            let log_cid = db.get_log_channel(cfg.log_channel_id).await;
            crate::logger::log_moderation(
                &bot, log_cid, "РАЗМОРОЗКА ЧАТА", "🔥", "Чат",
                &format!("Администратор ID {}", user_id), "Все участники",
                "—", "Разморозка через панель администратора", false
            ).await;
            let _ = bot.send_message_auto(teloxide::types::ChatId(cid), "🔥 <b>Чат разморожен! Общение восстановлено.</b>").parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🔥 Чат разморожен!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_stopvoice_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let _ = crate::config::post_voice(&http_client, "/stop")
                .json(&serde_json::json!({ "chat_id": cid }))
                .send()
                .await;
            db.clear_music_track(cid).await;
            let _ = bot.answer_callback_query(q.id).text("🛑 Голосовой чат/трансляция остановлена!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_postannounce_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.init_announce_selection(user_id, cid).await;
            let chats = db.get_all_chats().await;
            let sel: std::collections::HashSet<i64> = db.get_announce_selection(user_id).await.into_iter().collect();
            let (picker_text, picker_kb) = render_announce_target_picker(false, cid, &chats, &sel);
            let _ = bot.send_message_auto(teloxide::types::ChatId(user_id as i64), picker_text)
                .parse_mode(ParseMode::Html)
                .reply_markup(picker_kb)
                .await;
            let _ = bot.answer_callback_query(q.id).text("📢 Выберите группы в ЛС боту и введите текст!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_timed_announce_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.init_announce_selection(user_id, cid).await;
            let chats = db.get_all_chats().await;
            let sel: std::collections::HashSet<i64> = db.get_announce_selection(user_id).await.into_iter().collect();
            let (picker_text, picker_kb) = render_announce_target_picker(true, cid, &chats, &sel);
            let _ = bot.send_message_auto(teloxide::types::ChatId(user_id as i64), picker_text)
                .parse_mode(ParseMode::Html)
                .reply_markup(picker_kb)
                .await;
            let _ = bot.answer_callback_query(q.id).text("⏳ Выберите группы для таймерного анонса в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    // Multi-chat Announcement Target Picker callbacks
    if let Some(rest) = data.strip_prefix("ann_t_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 3 {
            let is_timed = parts[0] == "1";
            if let (Ok(origin_cid), Ok(target_cid)) = (parts[1].parse::<i64>(), parts[2].parse::<i64>()) {
                let sel = db.toggle_announce_chat(user_id, target_cid).await;
                let chats = db.get_all_chats().await;
                let (picker_text, picker_kb) = render_announce_target_picker(is_timed, origin_cid, &chats, &sel);
                let _ = bot.edit_message_text(chat_id, message_id, picker_text).parse_mode(ParseMode::Html).reply_markup(picker_kb).await;
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("ann_all_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let is_timed = parts[0] == "1";
            if let Ok(origin_cid) = parts[1].parse::<i64>() {
                let sel = db.select_all_announce_chats(user_id).await;
                let chats = db.get_all_chats().await;
                let (picker_text, picker_kb) = render_announce_target_picker(is_timed, origin_cid, &chats, &sel);
                let _ = bot.edit_message_text(chat_id, message_id, picker_text).parse_mode(ParseMode::Html).reply_markup(picker_kb).await;
                let _ = bot.answer_callback_query(q.id).text("🌐 Выбраны все группы сети!").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("ann_one_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let is_timed = parts[0] == "1";
            if let Ok(origin_cid) = parts[1].parse::<i64>() {
                db.init_announce_selection(user_id, origin_cid).await;
                let sel: std::collections::HashSet<i64> = db.get_announce_selection(user_id).await.into_iter().collect();
                let chats = db.get_all_chats().await;
                let (picker_text, picker_kb) = render_announce_target_picker(is_timed, origin_cid, &chats, &sel);
                let _ = bot.edit_message_text(chat_id, message_id, picker_text).parse_mode(ParseMode::Html).reply_markup(picker_kb).await;
                let _ = bot.answer_callback_query(q.id).text("🎯 Выбран только текущий чат!").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("ann_go_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let is_timed = parts[0] == "1";
            if let Ok(_origin_cid) = parts[1].parse::<i64>() {
                let selected = db.get_announce_selection(user_id).await;
                if selected.is_empty() {
                    let _ = bot.answer_callback_query(q.id).text("⚠️ Выберите хотя бы одну группу!").show_alert(true).await;
                    return Ok(());
                }
                if is_timed {
                    db.set_pending_action(user_id, PendingAction::WaitingForMultiTimedAnnounceTime).await;
                    let _ = bot.send_message_auto(
                        chat_id,
                        format!("⏳ Выбрано групп: <b>{}</b>.\nУкажите длительность закрепления (напр. <code>30м</code>, <code>2ч</code>, <code>1д</code>):", selected.len()),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    db.set_pending_action(user_id, PendingAction::WaitingForMultiAnnouncement).await;
                    let _ = bot.send_message_auto(
                        chat_id,
                        format!("✍️ Выбрано групп: <b>{}</b>.\nОтправьте текст объявления ответным сообщением — бот сразу опубликует его во все выбранные группы:", selected.len()),
                    ).parse_mode(ParseMode::Html).await;
                }
                let _ = bot.answer_callback_query(q.id).await;
                return Ok(());
            }
        }
    }

    if let Some(_rest) = data.strip_prefix("ann_cancel_") {
        db.clear_announce_selection(user_id).await;
        let _ = bot.delete_message(chat_id, message_id).await;
        let _ = bot.answer_callback_query(q.id).text("Отменено").await;
        return Ok(());
    }

    // Kino-Tender (Interactive Movie Voting & Auto-Stream)
    if let Some(rest) = data.strip_prefix("kino_vote_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let sid = parts[0];
            if let Ok(opt_idx) = parts[1].parse::<usize>() {
                let updated = crate::kino::update_session(sid, |s| {
                    if s.launched || opt_idx >= s.options.len() {
                        return None;
                    }
                    s.votes.insert(user_id, opt_idx);
                    Some(s.clone())
                })
                .flatten();
                if let Some(sess) = updated {
                    let txt = crate::kino::render_kino_tender_text(&sess);
                    let kb = crate::kino::build_kino_tender_keyboard(&sess);
                    let _ = bot.edit_message_text(chat_id, message_id, txt).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    let _ = bot.answer_callback_query(q.id).text("✅ Ваш голос учтён!").await;
                } else {
                    let _ = bot.answer_callback_query(q.id).text("⏳ Голосование уже завершено.").show_alert(true).await;
                }
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("kino_gen_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            let sid = parts[0];
            let new_genre = parts[1].to_string();
            let updated = crate::kino::update_session(sid, |s| {
                if s.launched {
                    return None;
                }
                s.genre_key = new_genre.clone();
                s.custom_query = None;
                s.round = 0;
                s.options = crate::kino::pick_batch(&new_genre, None, 0);
                s.votes.clear();
                s.expires_at = chrono::Utc::now().timestamp() + 75;
                Some(s.clone())
            })
            .flatten();
            if let Some(sess) = updated {
                let txt = crate::kino::render_kino_tender_text(&sess);
                let kb = crate::kino::build_kino_tender_keyboard(&sess);
                let _ = bot.edit_message_text(chat_id, message_id, txt).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).text("🎭 Жанр обновлён!").await;
            }
            return Ok(());
        }
    }

    if let Some(sid) = data.strip_prefix("kino_reroll_") {
        let sess_snap = crate::kino::get_session(sid);
        if let Some(snap) = sess_snap {
            if snap.launched {
                let _ = bot.answer_callback_query(q.id).text("⏳ Тендер уже завершён.").show_alert(true).await;
                return Ok(());
            }
            let next_round = snap.round + 1;
            let new_opts = crate::kino::resolve_options_with_ai_or_catalog(
                &http_client,
                &cfg.groq_api_key,
                &snap.genre_key,
                snap.custom_query.as_deref(),
                next_round,
            )
            .await;
            let updated = crate::kino::update_session(sid, |s| {
                if s.launched {
                    return None;
                }
                s.round = next_round;
                s.options = new_opts;
                s.votes.clear();
                s.expires_at = chrono::Utc::now().timestamp() + 75;
                Some(s.clone())
            })
            .flatten();
            if let Some(sess) = updated {
                let txt = crate::kino::render_kino_tender_text(&sess);
                let kb = crate::kino::build_kino_tender_keyboard(&sess);
                let _ = bot.edit_message_text(chat_id, message_id, txt).parse_mode(ParseMode::Html).reply_markup(kb).await;
                let _ = bot.answer_callback_query(q.id).text("🔄 Загружено 5 свежих вариантов!").await;
            }
        }
        return Ok(());
    }

    if let Some(sid) = data.strip_prefix("kino_start_") {
        if let Some(sess) = crate::kino::get_session(sid) {
            let is_adm = crate::handlers::group::is_group_admin_or_owner(&bot, &db, &cfg, user_id, sess.chat_id).await;
            if user_id != sess.created_by && !is_adm && sess.votes.is_empty() {
                let _ = bot.answer_callback_query(q.id).text("⚠️ Сначала проголосуйте или попросите автора/админа запустить!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.answer_callback_query(q.id).text("🍿 Запускаю победителя в видеочат!").await;
            launch_kino_tender_winner(&bot, &db, &http_client, sid).await;
        }
        return Ok(());
    }

    if let Some(sid) = data.strip_prefix("kino_close_") {
        if let Some(sess) = crate::kino::get_session(sid) {
            let is_adm = crate::handlers::group::is_group_admin_or_owner(&bot, &db, &cfg, user_id, sess.chat_id).await;
            if user_id != sess.created_by && !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Закрыть может автор или админ.").show_alert(true).await;
                return Ok(());
            }
            let _ = crate::kino::update_session(sid, |s| s.launched = true);
            let _ = bot.delete_message(chat_id, message_id).await;
            let _ = bot.answer_callback_query(q.id).await;
        }
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("accept_rules_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(target_uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if user_id != target_uid {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Это окно правил предназначено для другого участника!").show_alert(true).await;
                    return Ok(());
                }
                db.accept_rules(cid, user_id).await;
                let _ = bot.answer_callback_query(q.id).text("✅ Правила сообщества приняты! Все ограничения сняты.").show_alert(true).await;
                let first_name = q.from.first_name.clone();
                let accepted_text = format!(
                    "📜 <b>Правила сообщества:</b> <a href=\"https://graph.org/Pravila-soobshchestva-09-02\">Ознакомиться</a>\n\n\
                    ✅ <b>{}</b> подтвердил(а) согласие с правилами чата! Все ограничения на отправку медиа и ссылок сняты.",
                    crate::handlers::group::html_escape(&first_name)
                );
                let _ = bot.edit_message_text(chat_id, message_id, accepted_text)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(InlineKeyboardMarkup::new(vec![
                        vec![InlineKeyboardButton::url("📖 Читать правила", "https://graph.org/Pravila-soobshchestva-09-02".parse().unwrap())]
                    ]))
                    .await;
                return Ok(());
            }
        }
    }



    if let Some(rest) = data.strip_prefix("admin_act_unmute_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                let default_perms = teloxide::types::ChatPermissions::SEND_MESSAGES
                    | teloxide::types::ChatPermissions::SEND_MEDIA_MESSAGES
                    | teloxide::types::ChatPermissions::SEND_OTHER_MESSAGES
                    | teloxide::types::ChatPermissions::ADD_WEB_PAGE_PREVIEWS;
                let _ = bot.restrict_chat_member(teloxide::types::ChatId(cid), teloxide::types::UserId(uid), default_perms).await;
                db.remove_active_mute(cid, uid).await;
                let log_cid = db.get_log_channel(cfg.log_channel_id).await;
                crate::logger::log_moderation(
                    &bot, log_cid, "РАЗМУТ (ШТРАФБАТ)", "🔊", "Чат",
                    &format!("Администратор ID {}", user_id), &format!("ID {}", uid),
                    "—", "Досрочный размут через Штрафбат", false
                ).await;
                refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
                let _ = bot.answer_callback_query(q.id).text("🔊 Пользователь размучен!").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_unclown_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(uid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                db.remove_clown_mode(uid).await;
                let log_cid = db.get_log_channel(cfg.log_channel_id).await;
                crate::logger::log_moderation(
                    &bot, log_cid, "СНЯТИЕ КЛОУН-МОДА", "🤡", "Чат",
                    &format!("Администратор ID {}", user_id), &format!("ID {}", uid),
                    "—", "Досрочное снятие клоун-мода через Штрафбат", false
                ).await;
                refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
                let _ = bot.answer_callback_query(q.id).text("🤡 Клоун-мод успешно снят!").show_alert(true).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_mutevoice_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let _ = crate::config::post_voice(&reqwest::Client::new(), &format!("/mute_voice?chat_id={}", cid)).send().await;
            db.set_voice_muted(cid, true).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🔇 Войс заглушен для участников!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_act_unmutevoice_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let _ = crate::config::post_voice(&reqwest::Client::new(), &format!("/unmute_voice?chat_id={}", cid)).send().await;
            db.set_voice_muted(cid, false).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🔊 Войс разглушен!").show_alert(true).await;
            return Ok(());
        }
    }



    // Votemute Callbacks
    if let Some(rest) = data.strip_prefix("vm_for_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(tid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if user_id == tid {
                    let _ = bot.answer_callback_query(q.id).text("Вы не можете голосовать в суде над собой!").show_alert(true).await;
                    return Ok(());
                }
                if let Some((for_cnt, against_cnt, passed)) = db.cast_votemute(cid, tid, user_id, true).await {
                    if passed {
                        let until_dt = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() + 1800, 0);
                        let mut req = bot.restrict_chat_member(teloxide::types::ChatId(cid), teloxide::types::UserId(tid), teloxide::types::ChatPermissions::empty());
                        if let Some(dt) = until_dt {
                            req = req.until_date(dt);
                        }
                        let _ = req.await;
                        db.record_mute(cid, tid, &format!("ID {}", tid), chrono::Utc::now().timestamp() + 1800).await;
                        let log_cid = db.get_log_channel(cfg.log_channel_id).await;
                        crate::logger::log_moderation(
                            &bot,
                            log_cid,
                            "НАРОДНЫЙ МУТ (VOTEMUTE)",
                            "🗳️",
                            "Чат",
                            "Голосование участников (10 голосов)",
                            &format!("ID {}", tid),
                            "30 минут",
                            "Решение чата по результатам голосования",
                            false,
                        ).await;

                        let text = format!(
                            "⚖️ <b>[РЕШЕНИЕ НАРОДА ВСТУПИЛО В СИЛУ]</b>\n\n\
                            Участник <a href=\"tg://user?id={}\">ID {}</a> набрал <b>10 голосов «ЗА»</b> и отправлен в мут на 30 минут! 🔇",
                            tid, tid
                        );
                        let _ = bot.edit_message_text(teloxide::types::ChatId(cid), message_id, text).parse_mode(ParseMode::Html).await;
                        let _ = bot.answer_callback_query(q.id).text("Голос принят! Порог в 10 голосов достигнут, мут выдан.").await;
                    } else {
                        let kb = InlineKeyboardMarkup::new(vec![vec![
                            InlineKeyboardButton::callback(format!("👍 За мут ({}/10)", for_cnt), format!("vm_for_{}_{}", tid, cid)),
                            InlineKeyboardButton::callback(format!("👎 Против ({})", against_cnt), format!("vm_against_{}_{}", tid, cid)),
                        ]]);
                        let text = format!(
                            "🗳️ <b>[НАРОДНОЕ ГОЛОСОВАНИЕ ЗА МУТ]</b>\n\n\
                            Участники решают судьбу:\n\
                            👤 <b>Нарушитель:</b> <a href=\"tg://user?id={}\">ID {}</a>\n\
                            ⏳ <b>Наказание:</b> Мут на 30 минут\n\
                            ⚖️ <b>Необходимо:</b> 10 голосов «ЗА»\n\n\
                            📊 <b>Текущие голоса:</b>\n\
                            • 👍 За мут: <b>{} / 10</b>\n\
                            • 👎 Против: <b>{}</b>",
                            tid, tid, for_cnt, against_cnt
                        );
                        let _ = bot.edit_message_text(teloxide::types::ChatId(cid), message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                        let _ = bot.answer_callback_query(q.id).text("Ваш голос «ЗА» учтён!").await;
                    }
                }
            }
        }
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("vm_against_") {
        let parts: Vec<&str> = rest.split('_').collect();
        if parts.len() == 2 {
            if let (Ok(tid), Ok(cid)) = (parts[0].parse::<u64>(), parts[1].parse::<i64>()) {
                if user_id == tid {
                    let _ = bot.answer_callback_query(q.id).text("Вы не можете голосовать в суде над собой!").show_alert(true).await;
                    return Ok(());
                }
                if let Some((for_cnt, against_cnt, _)) = db.cast_votemute(cid, tid, user_id, false).await {
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::callback(format!("👍 За мут ({}/10)", for_cnt), format!("vm_for_{}_{}", tid, cid)),
                        InlineKeyboardButton::callback(format!("👎 Против ({})", against_cnt), format!("vm_against_{}_{}", tid, cid)),
                    ]]);
                    let text = format!(
                        "🗳️ <b>[НАРОДНОЕ ГОЛОСОВАНИЕ ЗА МУТ]</b>\n\n\
                        Участники решают судьбу:\n\
                        👤 <b>Нарушитель:</b> <a href=\"tg://user?id={}\">ID {}</a>\n\
                        ⏳ <b>Наказание:</b> Мут на 30 минут\n\
                        ⚖️ <b>Необходимо:</b> 10 голосов «ЗА»\n\n\
                        📊 <b>Текущие голоса:</b>\n\
                        • 👍 За мут: <b>{} / 10</b>\n\
                        • 👎 Против: <b>{}</b>",
                        tid, tid, for_cnt, against_cnt
                    );
                    let _ = bot.edit_message_text(teloxide::types::ChatId(cid), message_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    let _ = bot.answer_callback_query(q.id).text("Ваш голос «ПРОТИВ» учтён!").await;
                }
            }
        }
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("refresh_grp_panel_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только администрации чата!").show_alert(true).await;
                return Ok(());
            }

            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🔄 Статус обновлен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_refresh_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Управление панелью доступно только Администрации!").show_alert(true).await;
                return Ok(());
            }
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🔄 Статус обновлен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_close_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Закрыть панель может только Администратор!").show_alert(true).await;
                return Ok(());
            }
            let _ = bot.delete_message(chat_id, message_id).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if data == "admin_close" || data == "close_panel" {
        let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, chat_id.0).await;
        if !is_adm {
            let _ = bot.answer_callback_query(q.id).text("⛔ Закрыть панель может только Администратор!").show_alert(true).await;
            return Ok(());
        }
        let _ = bot.delete_message(chat_id, message_id).await;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("show_mod_commands_") {
        if let Ok(cid) = rest.parse::<i64>() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await;
            if !is_adm {
                let _ = bot.answer_callback_query(q.id).text("⛔ Доступно только Администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let mod_help = "<b>APEX CONTROL</b> · <i>КОМАНДЫ МОДЕРАТОРА</i>\n\
                ─────────────────────────────\n\
                <b>⚖️ Модерация:</b>\n\
                • <code>апекс мут 1ч [причина]</code> · <code>размут</code>\n\
                • <code>апекс бан 2д [причина]</code> · <code>разбан</code>\n\
                • <code>апекс варн [причина]</code> · <code>разварн</code> · <code>кик</code>\n\
                • <code>/votemute @user</code> — суд чата\n\n\
                <b>📢 Умные Анонсы (с авто-удалением):</b>\n\
                • <code>апекс анонс [время] [текст]</code> <i>(например: 30м, 1ч, 2ч, 1д)</i>\n\
                • Закрепляет объявление и автоматически снимает и удаляет по таймеру\n\
                • Кнопка <code>📢 Умный анонс</code> во вкладке «Действия»\n\n\
                <b>⚪ Белый список каналов:</b>\n\
                • <code>апекс белыйканал [ID/username]</code> — разрешить отправку от канала\n\
                • <code>апекс удалитьбелыйканал [ID/username]</code> — убрать из белого списка\n\
                • <code>апекс белыеканалы</code> — список разрешенных каналов\n\n\
                <b>📜 Гейткипер правил сообщества:</b>\n\
                • https://graph.org/Pravila-soobshchestva-09-02\n\
                • Новые участники обязаны нажать «🤝 Принимаю правила»\n\
                • До принятия: разрешен только текст (ссылки, медиа, кружочки удаляются)\n\
                • Напоминание через 15 минут при бездействии\n\n\
                <b>❄️ Зимние Снежки:</b>\n\
                • <code>апекс снежок @user</code> — бросить снежок (кд 30с, заморозка на 2 мин с реакциями 🥶)\n\
                • <code>/snowtop</code> · <code>апекс снежкитоп</code> — таблица топ снайперов чата\n\n\
                <b>🤡 Рофло-моды & Ограничения:</b>\n\
                • <code>апекс клоун 30м</code> · <code>снятьклоуна</code>\n\
                • <code>апекс дворянин 30м</code> · <code>снятьвежливость</code>\n\
                • <code>апекс рот 1ч</code> · <code>снятьрот</code> <i>(блок войсов)</i>\n\
                • <code>апекс стикербан 2ч</code> · <code>снятьстикербан</code>\n\n\
                <b>📻 Эфир & Войс:</b>\n\
                • <code>апекс радио [станция]</code> <i>(24/7 прямой поток)</i>\n\
                • <code>апекс стопвойс</code> · <code>апекс войскик @user</code>\n\n\
                <b>🔍 Разведка & Логи:</b>\n\
                • <code>апекс досье @user</code> <i>(или чек в ответ)</i>\n\
                • <code>апекс штрафбат</code> <i>(список мутов)</i>\n\
                • <code>/setlog [ID]</code> <i>(канал логов)</i>\n\
                • <code>/purge 30м</code> · <code>/purge stop</code> <i>(Судная ночь)</i>\n\n\
                <b>⚡ GOD MODE (Секретный пульт Создателя):</b>\n\
                • Кнопка <code>[ ⚡ GOD MODE ]</code> в Панели управления\n\
                • 🕊️ Мгновенная амнистия · 📢 Голос Свыше · 🛡️ Щит Создателя (по ID/@username)\n\
                • 🤐 Карантин админов · 💾 Точка сохранения · 🎁 Дроп коинов\n\
                ─────────────────────────────\n\
                <i>Команды можно писать как в ответ на сообщение, так и с @username/ID.</i>";

            let kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback("« Назад в панель", format!("open_admin_panel_{}", cid)),
            ]]);
            let _ = bot.edit_message_text(chat_id, message_id, mod_help).parse_mode(ParseMode::Html).reply_markup(kb).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // Fast Toggles in Group Admin Panel
    if let Some(rest) = data.strip_prefix("toggle_grp_antiraid_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_anti_raid(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🛡️ Антирейд переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_ai_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_ai(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🛡️ Фильтр спама переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_whisper_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_voice_scan(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🎙️ Скан войсов переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_autoslowmode_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_auto_slowmode(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("⏳ Авто-Слоумод переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_service_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_auto_delete_service(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🧹 Сервисные сообщения переключены!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_namescan_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_name_scan(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("📛 Скан профилей переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_channel_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_anti_channel(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🚫 Запрет каналов переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_antinuke_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_anti_nuke(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🚨 Anti-Nuke переключен!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_sync_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.toggle_sync(cid).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let _ = bot.answer_callback_query(q.id).text("🌐 Синхронизация переключена!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_clean_cmd_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let new_val = db.toggle_clean_commands(cid).await.unwrap_or(false);
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let txt = if new_val { "🟢 Чистка команд включена! Сообщения с вызовами команд будут автоматически удаляться." } else { "⚪ Чистка команд отключена." };
            let _ = bot.answer_callback_query(q.id).text(txt).show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_grp_anon_adm_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let new_val = db.toggle_anonymous_admin(cid).await.unwrap_or(false);
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            let txt = if new_val { "🟢 Анонимность админов включена! Наказания будут публиковаться от лица Администрации чата." } else { "⚪ Анонимность админов отключена." };
            let _ = bot.answer_callback_query(q.id).text(txt).show_alert(true).await;
            return Ok(());
        }
    }

    async fn render_ai_tuning_msg(
        bot: &Bot,
        panel_chat_id: teloxide::types::ChatId,
        message_id: teloxide::types::MessageId,
        db: &Database,
        cid: i64,
    ) {
        if let Some(chat) = db.get_chat(cid).await {
            let ai_prov = db.get_ai_provider().await;
            let local_mdl = db.get_local_ai_model().await;
            let v_set = db.get_vision_settings().await;
            let fb_cnt = db.get_all_ai_feedback_examples().await.len();
            let text = render_ai_tuning_text(&chat, &ai_prov, &local_mdl, v_set.scan_stickers, fb_cnt);
            let kb = build_ai_tuning_keyboard(cid, &chat, &ai_prov, v_set.scan_stickers, fb_cnt);
            let _ = bot
                .edit_message_text(panel_chat_id, message_id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
        }
    }

    async fn render_ai_fb_msg(
        bot: &Bot,
        panel_chat_id: teloxide::types::ChatId,
        message_id: teloxide::types::MessageId,
        db: &Database,
        cid: i64,
    ) {
        let examples = db.get_all_ai_feedback_examples().await;
        let text = render_ai_feedback_list_text(&examples);
        let kb = build_ai_feedback_list_keyboard(cid, examples.len());
        let _ = bot
            .edit_message_text(panel_chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(kb)
            .await;
    }

    if let Some(rest) = data.strip_prefix("admin_toggle_lockdown_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let active = db.toggle_chat_lockdown(cid).await;
            let _ = bot.answer_callback_query(q.id).text(if active { "🔒 Локдаун чата ВКЛЮЧЁН (пишут только админы)" } else { "🔓 Локдаун чата СНЯТ" }).show_alert(true).await;
            refresh_admin_panel(&bot, chat_id, cid, message_id, &db, &cfg, user_id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_autolearn_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let enabled = db.toggle_ai_auto_learn().await;
            let _ = bot.answer_callback_query(q.id).text(if enabled { "🧠 Самообучение ИИ: ВКЛ" } else { "⚫ Самообучение ИИ: ВЫКЛ" }).show_alert(true).await;
            return Ok(());
        }
    }

    if data.starts_with("admin_ai_report_") || data.starts_with("admin_ai_memlim_") {
        let is_cycle = data.starts_with("admin_ai_memlim_");
        let cid_str = if is_cycle { &data["admin_ai_memlim_".len()..] } else { &data["admin_ai_report_".len()..] };
        if let Ok(cid) = cid_str.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            if is_cycle {
                let new_lim = db.cycle_ai_memory_limit().await;
                let _ = bot.answer_callback_query(q.id).text(format!("📚 Лимит памяти ИИ: {} кейсов", new_lim)).await;
            } else {
                let _ = bot.answer_callback_query(q.id).await;
            }
            let chat_title = db.get_chat(cid).await.map(|c| c.title).unwrap_or_else(|| "Чат".to_string());
            let (auto_learn, mem_limit, confirmed, false_pos) = db.get_ai_learning_config().await;
            let ex_cnt = db.get_all_ai_feedback_examples().await.len();
            let (vis_scan, vis_blk) = db.get_vision_stats().await;
            let txt = render_ai_accuracy_report_text(&chat_title, auto_learn, mem_limit, confirmed, false_pos, ex_cnt, vis_scan, vis_blk);
            let kb = InlineKeyboardMarkup::new(vec![
                vec![
                    InlineKeyboardButton::callback(if auto_learn { "🧠 Самообучение: ВКЛ" } else { "⚫ Самообучение: ВЫКЛ" }, format!("admin_ai_autolearn_{}", cid)),
                    InlineKeyboardButton::callback(format!("📚 Лимит: {} шт.", mem_limit), format!("admin_ai_memlim_{}", cid)),
                ],
                vec![
                    InlineKeyboardButton::callback("⚙️ В ИИ-Тюнинг", format!("admin_ai_tuning_{}", cid)),
                    InlineKeyboardButton::callback("« Назад", format!("open_admin_panel_{}", cid)),
                ],
            ]);
            let _ = bot.edit_message_text(chat_id, message_id, txt).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_tuning_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_prov_") {
        let (mode, cid_str) = if let Some(s) = rest.strip_prefix("local_only_") {
            ("local_only", s)
        } else if let Some(s) = rest.strip_prefix("local_") {
            ("local", s)
        } else if let Some(s) = rest.strip_prefix("groq_") {
            ("groq", s)
        } else {
            ("", "")
        };
        if let Ok(cid) = cid_str.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_ai_provider(mode).await;
            render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).text("⚙️ Движок ИИ переключён!").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_sens_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(s_str), Some(c_str)) = (parts.next(), parts.next()) {
            if let (Ok(sens), Ok(cid)) = (s_str.parse::<u8>(), c_str.parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                db.set_chat_ai_sensitivity(cid, sens).await;
                render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
                let _ = bot.answer_callback_query(q.id).text("🎚️ Чувствительность обновлена!").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_stickers_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let enabled = db.toggle_vision_stickers().await;
            render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
            let msg_txt = if enabled { "🎭 Скан стикеров включён" } else { "🎭 Скан стикеров выключен (рекомендуется)" };
            let _ = bot.answer_callback_query(q.id).text(msg_txt).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_rules_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForCustomAiRules { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "📜 <b>[СВОИ ПРАВИЛА ДЛЯ ИИ]</b>\n\nОтправьте в ответ инструкции для нейросети именно по этому чату (например: <i>«Разрешен мат, игры и обсуждение крипты; любые ссылки на левые ТГ-боты удалять»</i>).\n\nДля сброса отправьте <code>/clear</code>.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("✏️ Введите правила чата в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_wl_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForAiWhitelistWords { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🏷️ <b>[СЛОВА-ИСКЛЮЧЕНИЯ ЧАТА]</b>\n\nОтправьте слова, сленг или локальные мемы через запятую (например: <i>овервотч, катка, трейд, дота</i>).\nИИ не будет трогать сообщения с ними.\n\nДля очистки отправьте <code>/clear</code>.",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🏷️ Отправьте слова в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_faq_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let current_faq = db.get_chat(cid).await.map(|c| c.ai_faq).unwrap_or_default();
            let preview_block = if current_faq.trim().is_empty() {
                "<i>Пока не задан.</i>".to_string()
            } else {
                let short: String = current_faq.trim().chars().take(1200).collect();
                format!("<b>Текущий FAQ:</b>\n<blockquote>{}</blockquote>", crate::handlers::group::html_escape(&short))
            };
            db.set_pending_action(user_id, PendingAction::WaitingForAiFaq { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                format!(
                    "❓ <b>[ИИ-FAQ / БАЗА ЗНАНИЙ ЧАТА]</b>\n\n{}\n\nОтправьте новый текст справки (<b>до 20 000 символов</b>), чтобы заменить текущий, или начните с <code>/add </code> чтобы дописать в конец.\n\nДля очистки отправьте <code>/clear</code>.",
                    preview_block
                ),
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("❓ Отправьте справку FAQ в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_test_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.set_pending_action(user_id, PendingAction::WaitingForAiTestPhrase { target_chat_id: cid }).await;
            let _ = bot.send_message_auto(
                teloxide::types::ChatId(user_id as i64),
                "🧪 <b>[ПЕСОЧНИЦА ТЕСТА ИИ]</b>\n\nОтправьте любую фразу в этот чат — бот проверит её по текущим правилам группы без банов и покажет отчёт (модель, время, % и вердикт).",
            ).parse_mode(ParseMode::Html).await;
            let _ = bot.answer_callback_query(q.id).text("🧪 Напишите тестовую фразу в ЛС боту!").show_alert(true).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_cat_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(cat), Some(cid_str)) = (parts.next(), parts.next()) {
            if let Ok(cid) = cid_str.parse::<i64>() {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                let new_mode = db.cycle_chat_ai_category(cid, cat).await;
                render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
                let _ = bot.answer_callback_query(q.id).text(format!("🎛️ Категория: {}", format_ai_cat_mode(&new_mode))).await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_dj_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let val = db.toggle_chat_double_judge(cid).await;
            render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).text(if val { "⚖️ Двойной судья (4B → 120B) ВКЛ" } else { "⚖️ Двойной судья ВЫКЛ" }).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_newbie_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            let val = db.toggle_chat_newbie_strict(cid).await;
            render_ai_tuning_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).text(if val { "👁️ Строгость по стажу ВКЛ" } else { "👁️ Строгость по стажу ВЫКЛ" }).await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_fb_del_") {
        let mut parts = rest.splitn(2, '_');
        if let (Some(idx_str), Some(cid_str)) = (parts.next(), parts.next()) {
            if let (Ok(idx), Ok(cid)) = (idx_str.parse::<usize>(), cid_str.parse::<i64>()) {
                if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                    let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                    return Ok(());
                }
                db.delete_ai_feedback_example_by_index(idx).await;
                render_ai_fb_msg(&bot, chat_id, message_id, &db, cid).await;
                let _ = bot.answer_callback_query(q.id).text("🗑️ Пример удалён").await;
                return Ok(());
            }
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_fb_clear_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            db.clear_ai_feedback_examples().await;
            render_ai_fb_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).text("🧹 Память примеров очищена").await;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("admin_ai_fb_") {
        if let Ok(cid) = rest.parse::<i64>() {
            if !is_group_admin_or_owner(&bot, &db, &cfg, user_id, cid).await {
                let _ = bot.answer_callback_query(q.id).text("⛔ Только для администрации чата!").show_alert(true).await;
                return Ok(());
            }
            render_ai_fb_msg(&bot, chat_id, message_id, &db, cid).await;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    // Navigation and admin menu checks
    if !db.is_authorized(user_id).await {
        let _ = bot.answer_callback_query(q.id).text("⛔ У вас нет доступа к управлению ботом.").await;
        return Ok(());
    }

    if data == "menu_main" {
        let _ = bot.delete_message(chat_id, message_id).await;
        send_main_menu(&bot, chat_id, &db, user_id).await?;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "menu_chats" {
        show_chats_menu(&bot, chat_id, message_id, &db).await?;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "action_add_chat" {
        db.set_pending_action(user_id, PendingAction::WaitingForChatId).await;
        let text = "➕ <b>Добавление чата в сеть:</b>\n\n\
            Отправьте в ответ числовой ID группы/канала.\n\
            <i>Пример:</i> <code>-1003018474298</code>\n\n\
            ⚠️ <b>Важно:</b> Бот @apexuserhelperbot должен быть предварительно добавлен в группу и назначен <b>Администратором</b>!";

        let keyboard = InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback("« Отмена", "menu_chats"),
        ]]);

        let _ = bot
            .edit_message_text(chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard)
            .await;

        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("chat_view_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
        }
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    // Feature Toggles
    if let Some(rest) = data.strip_prefix("toggle_antiraid_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_anti_raid(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🚨 Антирейд включен!",
                Some(false) => "🟢 Антирейд выключен.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_ai_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_ai(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🤖 AI Модерация включена!",
                Some(false) => "⏸️ AI Модерация выключена.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_voice_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_voice_scan(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🎙️ Сканер войсов/кружков включен!",
                Some(false) => "⚪ Сканер войсов выключен.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_namescan_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_name_scan(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🥷 Сканер имен включен!",
                Some(false) => "⚪ Сканер имен выключен.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_antichannel_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_anti_channel(target_cid).await;
            let status_text = match new_st {
                Some(true) => "📢 Анти-Канал включен!",
                Some(false) => "⚪ Анти-Канал выключен.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_deobf_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_deobfuscate(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🔠 Деобфускация включена!",
                Some(false) => "⚪ Деобфускация выключена.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_antinuke_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_anti_nuke(target_cid).await;
            let status_text = match new_st {
                Some(true) => "💥 Anti-Nuke включен!",
                Some(false) => "⚪ Anti-Nuke выключен.",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("toggle_sync_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            let new_st = db.toggle_sync(target_cid).await;
            let status_text = match new_st {
                Some(true) => "🌐 Синхронизация наказаний ВКЛЮЧЕНА!",
                Some(false) => "📍 Синхронизация выключена (локальный режим).",
                None => "Чат не найден",
            };
            let _ = bot.answer_callback_query(q.id).text(status_text).await;
            show_single_chat(&bot, chat_id, message_id, &db, &cfg, user_id, target_cid).await?;
            return Ok(());
        }
    }

    if let Some(rest) = data.strip_prefix("delete_chat_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            db.remove_chat(target_cid).await;
            let _ = bot.answer_callback_query(q.id).text("🗑️ Чат удален из сети").await;
            show_chats_menu(&bot, chat_id, message_id, &db).await?;
            return Ok(());
        }
    }

    if data == "menu_antiraid" {
        show_antiraid_menu(&bot, chat_id, message_id, &db).await?;
        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if let Some(rest) = data.strip_prefix("antiraid_quick_") {
        if let Ok(target_cid) = rest.parse::<i64>() {
            db.toggle_anti_raid(target_cid).await;
            show_antiraid_menu(&bot, chat_id, message_id, &db).await?;
            let _ = bot.answer_callback_query(q.id).await;
            return Ok(());
        }
    }

    if data == "menu_ai" {
        let text = "🤖 <b>[НАСТРОЙКИ AI МОДЕРАЦИИ (GROQ)]</b>\n\n\
            ⚡ <b>Движок:</b> Groq Cloud API (LPU Inference)\n\
            🧠 <b>Модель текста:</b> <code>qwen/qwen3.8-27b</code> (~100 мс)\n\
            🎙️ <b>Модель аудио:</b> <code>whisper-large-v3-turbo</code> (Войсы и кружочки)\n\
            🛡️ <b>Функции:</b> Автоматическое распознавание скрытого спама, рекламы, ставок, токсичности и скама.\n\n\
            <i>Чувствительность и модули настраиваются индивидуально для каждого чата.</i>";

        let keyboard = InlineKeyboardMarkup::new(vec![
            vec![InlineKeyboardButton::callback("📁 Настроить в чатах", "menu_chats")],
            vec![InlineKeyboardButton::callback("« В главное меню", "menu_main")],
        ]);

        let _ = bot
            .edit_message_text(chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard)
            .await;

        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "menu_stats" {
        let chats = db.get_chats().await;
        let antiraid_active = chats.iter().filter(|c| c.anti_raid).count();
        let ai_active = chats.iter().filter(|c| c.ai_enabled).count();

        let text = format!(
            "📊 <b>[СТАТИСТИКА И ЛОГИ СИСТЕМЫ]</b>\n\n\
            📁 <b>Всего подключено чатов:</b> {}\n\
            🚨 <b>Чатов под защитой Антирейда:</b> {}\n\
            🤖 <b>Чатов с активным AI:</b> {}\n\
            📢 <b>Канал аудита (логов):</b> <code>{}</code>\n\n\
            <i>Все действия модерации, баны, муты и отчеты AI непрерывно отправляются в лог-канал.</i>",
            chats.len(),
            antiraid_active,
            ai_active,
            cfg.log_channel_id
        );

        let keyboard = InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback("« В главное меню", "menu_main"),
        ]]);

        let _ = bot
            .edit_message_text(chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard)
            .await;

        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "menu_admins" {
        let admins = db.get_admins().await;
        let mut list_str = String::new();
        for a in &admins {
            let role = if a.is_owner { "👑 Главный Владелец" } else { "👮 Администратор" };
            list_str.push_str(&format!("• <code>{}</code> — {}\n", a.user_id, role));
        }

        let text = format!(
            "👥 <b>[БЕЛЫЙ СПИСОК АДМИНИСТРАТОРОВ]</b>\n\n\
            {}\n\
            Администраторы из списка имеют доступ к управлению сетью чатов и режимом антирейда.",
            list_str
        );

        let keyboard = InlineKeyboardMarkup::new(vec![
            vec![InlineKeyboardButton::callback("➕ Добавить админа", "action_add_admin")],
            vec![InlineKeyboardButton::callback("« В главное меню", "menu_main")],
        ]);

        let _ = bot
            .edit_message_text(chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard)
            .await;

        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    if data == "action_add_admin" {
        db.set_pending_action(user_id, PendingAction::WaitingForAdminId).await;
        let text = "➕ <b>Добавление администратора:</b>\n\nОтправьте в ответ числовой Telegram ID пользователя (например: <code>123456789</code>).";
        let keyboard = InlineKeyboardMarkup::new(vec![vec![
            InlineKeyboardButton::callback("« Отмена", "menu_admins"),
        ]]);

        let _ = bot
            .edit_message_text(chat_id, message_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard)
            .await;

        let _ = bot.answer_callback_query(q.id).await;
        return Ok(());
    }

    let _ = bot.answer_callback_query(q.id).await;
    Ok(())
}

async fn show_chats_menu(
    bot: &Bot,
    chat_id: teloxide::types::ChatId,
    message_id: teloxide::types::MessageId,
    db: &Database,
) -> ResponseResult<()> {
    let chats = db.get_chats().await;

    let mut buttons = Vec::new();
    for c in &chats {
        let title_button = format!("📁 {} (ID: {})", c.title, c.id);
        buttons.push(vec![InlineKeyboardButton::callback(
            title_button,
            format!("chat_view_{}", c.id),
        )]);
    }

    buttons.push(vec![InlineKeyboardButton::callback(
        "➕ Добавить чат по ID",
        "action_add_chat",
    )]);
    buttons.push(vec![InlineKeyboardButton::callback(
        "« В главное меню",
        "menu_main",
    )]);

    let text = format!(
        "📁 <b>[СЕТЬ УПРАВЛЯЕМЫХ ЧАТОВ]</b>\n\n\
        Подключено чатов: <b>{}</b>\n\
        Нажмите на папку с чатом, чтобы открыть его детальные настройки:",
        chats.len()
    );

    let keyboard = InlineKeyboardMarkup::new(buttons);
    bot.edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await?;

    Ok(())
}

async fn show_single_chat(
    bot: &Bot,
    chat_id: teloxide::types::ChatId,
    message_id: teloxide::types::MessageId,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    target_chat_id: i64,
) -> ResponseResult<()> {
    refresh_admin_panel(bot, chat_id, target_chat_id, message_id, db, cfg, user_id).await;
    Ok(())
}

async fn show_antiraid_menu(
    bot: &Bot,
    chat_id: teloxide::types::ChatId,
    message_id: teloxide::types::MessageId,
    db: &Database,
) -> ResponseResult<()> {
    let chats = db.get_chats().await;

    let mut buttons = Vec::new();
    for c in &chats {
        let status_emoji = if c.anti_raid { "🔴 ВКЛ" } else { "🟢 ВЫКЛ" };
        let label = format!("[{}] 📁 {}", status_emoji, c.title);
        buttons.push(vec![InlineKeyboardButton::callback(
            label,
            format!("antiraid_quick_{}", c.id),
        )]);
    }

    buttons.push(vec![InlineKeyboardButton::callback(
        "« В главное меню",
        "menu_main",
    )]);

    let text = "🛡️ <b>[РЕЖИМ АНТИРЕЙД (БЫСТРОЕ ПЕРЕКЛЮЧЕНИЕ)]</b>\n\n\
        Когда Антирейд <b>ВКЛЮЧЕН (🔴)</b>:\n\
        • Любой новый участник мгновенно блокируется и исключается.\n\
        • Сервисное сообщение о входе удаляется.\n\
        • В канал логов уходит тревожное уведомление.\n\n\
        Нажмите на чат, чтобы переключить режим:";

    let keyboard = InlineKeyboardMarkup::new(buttons);
    bot.edit_message_text(chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await?;

    Ok(())
}

async fn is_group_admin_or_owner(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    group_chat_id: i64,
) -> bool {
    if is_owner_check(user_id, cfg, db).await {
        return true;
    }
    if db.is_authorized(user_id).await {
        return true;
    }
    match bot.get_chat_administrators(teloxide::types::ChatId(group_chat_id)).await {
        Ok(admins) => {
            for a in &admins {
                db.record_user(a.user.id.0, a.user.username.as_deref()).await;
            }
            admins.iter().any(|a| a.user.id.0 == user_id)
        }
        Err(_) => false,
    }
}
