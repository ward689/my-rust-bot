use crate::config::Config;
use crate::db::{AdminEconomyOp, Database, ManagedChat, PendingAction};
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{ChatId, InlineKeyboardButton, InlineKeyboardMarkup, Message, ParseMode};

pub async fn handle_private_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    let user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };
    let user_id = user.id.0;
    let username = user.username.clone();
    let text = msg.text().unwrap_or("").trim();

    // Check successful Telegram Stars / invoice payment
    if msg.successful_payment().is_some() {
        return crate::handlers::group::handle_successful_payment(&bot, &msg, &db, &cfg).await;
    }

    // PC <-> Cloud Bridge auto-registration (/pc_bridge <url> <secret>)
    if text.starts_with("/pc_bridge ") {
        let parts: Vec<&str> = text.split_whitespace().collect();
        if parts.len() >= 3 && parts[2] == crate::config::bridge_secret() {
            let is_trusted_bridge_sender = user_id == 8465396669 || db.is_authorized(user_id).await || cfg.owners.contains(&user_id);
            if is_trusted_bridge_sender {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let bridge_url = parts[1].to_string();
                crate::config::set_pc_bridge_url(Some(bridge_url.clone()));
                log::info!("PC Bridge registered live URL: {}", bridge_url);
                let _ = bot.send_message_auto(msg.chat.id, format!("✅ PC Bridge connected: <code>{}</code>", bridge_url))
                    .parse_mode(ParseMode::Html)
                    .await;
                return Ok(());
            }
        }
    }

    // Direct stealth unlock with master password anywhere in PM
    let master_pwd = db.get_master_password().await;
    let is_master_pw = text == master_pwd
        || text.to_lowercase() == master_pwd.to_lowercase()
        || text.to_lowercase() == format!("/login {}", master_pwd.to_lowercase());

    if is_master_pw {
        let _ = bot.delete_message(msg.chat.id, msg.id).await;
        db.authenticate_pm(user_id).await;
        db.add_admin(user_id, username.clone()).await;

        let target_cid = -1003018474298;
        db.authenticate_admin(target_cid, user_id).await;

        let welcome = "🔓 <b>Скрытый пульт управления Апекс активирован</b>\n\n\
            Доступ к оперативным настройкам, модулям защиты и штрафбату чата открыт.";
        let _ = bot.send_message_auto(msg.chat.id, welcome).parse_mode(ParseMode::Html).await;
        return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_cid).await;
    }

    if text == "/lock" || text.to_lowercase() == "заблокировать" {
        db.lock_pm(user_id).await;
        let _ = bot.send_message_auto(
            msg.chat.id,
            "🔒 <b>Скрытый пульт заблокирован.</b>\nДля повторного входа введите мастер-пароль.",
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    // Check pending actions (entering chat ID, admin ID, password, announcement, etc.)
    if let Some(action) = db.take_pending_action(user_id).await {
        match action {
            PendingAction::WaitingForPassword { target_chat_id } => {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let master_pwd = db.get_master_password().await;
                if text == master_pwd || text.to_lowercase() == master_pwd.to_lowercase() {
                    db.authenticate_pm(user_id).await;
                    db.add_admin(user_id, username.clone()).await;
                    db.authenticate_admin(target_chat_id, user_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "🔓 <b>Пароль верный! Скрытый пульт активирован.</b>",
                    ).parse_mode(ParseMode::Html).await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ <b>Неверный пароль!</b> Доступ к пульту отклонен.").parse_mode(ParseMode::Html).await;
                    return Ok(());
                }
            }
            PendingAction::WaitingForChatAnnouncement { target_chat_id } => {
                if !text.is_empty() {
                    let post_text = format!(
                        "📢 <b>[ОБЪЯВЛЕНИЕ АДМИНИСТРАЦИИ]</b>\n\n\
                        {}\n\n\
                        <i>— Опубликовано через скрытый пульт Апекс</i>",
                        crate::handlers::group::html_escape(text)
                    );
                    let _ = bot.send_message_auto(teloxide::types::ChatId(target_chat_id), post_text)
                        .parse_mode(ParseMode::Html)
                        .await;
                    let _ = bot.send_message_auto(msg.chat.id, "✅ <b>Объявление успешно опубликовано в группе!</b>").parse_mode(ParseMode::Html).await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                return Ok(());
            }
            PendingAction::WaitingForMultiAnnouncement => {
                let targets = db.get_announce_selection(user_id).await;
                if !text.is_empty() && !targets.is_empty() {
                    let (ok_cnt, total_cnt) = crate::handlers::group::publish_multi_chat_announcement(&bot, &db, &targets, text, None).await;
                    db.clear_announce_selection(user_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("✅ <b>Объявление опубликовано в <code>{}</code> из <code>{}</code> выбранных групп!</b>", ok_cnt, total_cnt),
                    ).parse_mode(ParseMode::Html).await;
                    if let Some(&first_cid) = targets.first() {
                        return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, first_cid).await;
                    }
                }
                return Ok(());
            }
            PendingAction::WaitingForMultiTimedAnnounceTime => {
                let duration_opt = crate::parser::parse_duration_token(text);
                if let Some(dur_secs) = duration_opt {
                    if dur_secs < 60 {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            "⚠️ Минимальная длительность анонса — 1 минута. Попробуйте еще раз (например: <code>30м</code>, <code>2ч</code>):",
                        ).parse_mode(ParseMode::Html).await;
                        db.set_pending_action(user_id, PendingAction::WaitingForMultiTimedAnnounceTime).await;
                        return Ok(());
                    }
                    db.set_pending_action(user_id, PendingAction::WaitingForMultiTimedAnnounceText { duration_secs: dur_secs }).await;
                    let dur_str = format_duration_desc(dur_secs);
                    let targets = db.get_announce_selection(user_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("⏳ Длительность: <b>{}</b> · Групп выбрано: <b>{}</b>.\n\nТеперь отправьте текст таймерного объявления:", dur_str, targets.len()),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "❌ Неверный формат времени. Введите например: <code>30м</code>, <code>1ч</code>, <code>2ч</code>, <code>1д</code>:",
                    ).parse_mode(ParseMode::Html).await;
                    db.set_pending_action(user_id, PendingAction::WaitingForMultiTimedAnnounceTime).await;
                }
                return Ok(());
            }
            PendingAction::WaitingForMultiTimedAnnounceText { duration_secs } => {
                let targets = db.get_announce_selection(user_id).await;
                if !text.is_empty() && !targets.is_empty() {
                    let dur_str = format_duration_desc(duration_secs);
                    let (ok_cnt, total_cnt) = crate::handlers::group::publish_multi_chat_announcement(&bot, &db, &targets, text, Some(duration_secs)).await;
                    db.clear_announce_selection(user_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("✅ <b>Таймерный анонс опубликован и закреплён на {} в <code>{}</code> из <code>{}</code> выбранных групп!</b>", dur_str, ok_cnt, total_cnt),
                    ).parse_mode(ParseMode::Html).await;
                    if let Some(&first_cid) = targets.first() {
                        return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, first_cid).await;
                    }
                }
                return Ok(());
            }
            PendingAction::WaitingForTimedAnnounceTime { target_chat_id } => {
                let duration_opt = crate::parser::parse_duration_token(text);
                if let Some(dur_secs) = duration_opt {
                    if dur_secs < 60 {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            "⚠️ Минимальная длительность анонса — 1 минута. Попробуйте еще раз (например: <code>30м</code>, <code>2ч</code>):",
                        ).parse_mode(ParseMode::Html).await;
                        return Ok(());
                    }
                    db.set_pending_action(user_id, PendingAction::WaitingForTimedAnnounceText { target_chat_id, duration_secs: dur_secs }).await;
                    let dur_str = format_duration_desc(dur_secs);
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("⏳ Длительность анонса: <b>{}</b>.\n\nТеперь отправьте текст объявления, которое нужно опубликовать и закрепить в группе:", dur_str),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "❌ Неверный формат времени. Введите длительность, например: <code>30м</code>, <code>1ч</code>, <code>2ч</code>, <code>1д</code>:",
                    ).parse_mode(ParseMode::Html).await;
                }
                return Ok(());
            }
            PendingAction::WaitingForTimedAnnounceText { target_chat_id, duration_secs } => {
                if !text.is_empty() {
                    let dur_str = format_duration_desc(duration_secs);
                    let post_text = format!(
                        "📢 <b>[ВАЖНОЕ ОБЪЯВЛЕНИЕ]</b>\n\n\
                        {}\n\n\
                        ⏱️ <i>Автоматически исчезнет через: {}</i>",
                        crate::handlers::group::html_escape(text),
                        dur_str
                    );
                    match bot.send_message_auto(teloxide::types::ChatId(target_chat_id), post_text)
                        .parse_mode(ParseMode::Html)
                        .await 
                    {
                        Ok(sent) => {
                            crate::auto_delete::pin_and_protect(&bot, &db, teloxide::types::ChatId(target_chat_id), sent.id).await;
                            db.add_timed_announcement(target_chat_id, sent.id.0, duration_secs).await;
                            let _ = bot.send_message_auto(
                                msg.chat.id,
                                format!("✅ Объявление успешно опубликовано и закреплено на <b>{}</b> в группе!", dur_str),
                            ).parse_mode(ParseMode::Html).await;
                        }
                        Err(e) => {
                            let _ = bot.send_message_auto(
                                msg.chat.id,
                                format!("❌ Ошибка отправки объявления в группу: <code>{}</code>", e),
                            ).parse_mode(ParseMode::Html).await;
                        }
                    }
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                return Ok(());
            }
            PendingAction::WaitingForClownTarget { target_chat_id } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(tid) = target_uid {
                    db.set_clown_mode(tid, 1800).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🤡 <b>Режим Клоун активирован</b> на 30 минут для пользователя <code>{}</code>.", tid),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForCaptchaTarget { target_chat_id } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(tid) = target_uid {
                    let _ = bot.restrict_chat_member(teloxide::types::ChatId(target_chat_id), teloxide::types::UserId(tid), teloxide::types::ChatPermissions::empty()).await;

                    let challenges = [
                        ("Яблоко", "🍎", vec!["🍌", "🍎", "🍇", "🍓"]),
                        ("Котик", "🐱", vec!["🐶", "🐱", "🐰", "🦊"]),
                        ("Машина", "🚗", vec!["✈️", "🚀", "🚗", "🚲"]),
                        ("Солнышко", "☀️", vec!["🌧️", "⚡", "❄️", "☀️"]),
                        ("Пицца", "🍕", vec!["🍔", "🍕", "🍟", "🍩"]),
                        ("Звездочка", "⭐", vec!["💎", "🔥", "⭐", "🍀"]),
                    ];
                    let choice_idx = (chrono::Utc::now().timestamp_millis().abs() as usize) % challenges.len();
                    let (name, correct_emoji, mut options) = challenges[choice_idx].clone();
                    let shift = (tid as usize) % options.len();
                    options.rotate_left(shift);

                    let (un_opt, fn_str) = db.get_user_display_info(tid).await;
                    let target_name = un_opt.map(|u| format!("@{}", u)).unwrap_or(fn_str);
                    let mod_name = msg.from.as_ref().map(|u| u.first_name.clone()).unwrap_or_else(|| "Администратор".to_string());

                    let c_text = format!(
                        "🧩 <b>[ПРОВЕРКА НА ЧЕЛОВЕКА / КАПЧА]</b>\n\n\
                        Внимание, <b>{}</b>!\n\
                        Администратор <b>{}</b> запросил ручную верификацию.\n\n\
                        👉 <b>Выберите:</b> {} (<b>{}</b>)\n\
                        ⏳ <b>Время на ответ:</b> 60 секунд.\n\
                        <i>⚠️ При ошибке или бездействии вы будете исключены из чата!</i>",
                        target_name, mod_name, correct_emoji, name
                    );

                    let mut row: Vec<InlineKeyboardButton> = Vec::new();
                    for opt in &options {
                        if opt == &correct_emoji {
                            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_ok_{}_{}", tid, target_chat_id)));
                        } else {
                            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_fail_{}_{}", tid, target_chat_id)));
                        }
                    }
                    let bypass_row = vec![
                        InlineKeyboardButton::callback("🛡️ Снять капчу (Админ)", format!("captcha_bypass_{}_{}", tid, target_chat_id))
                    ];
                    let kb = InlineKeyboardMarkup::new(vec![row, bypass_row]);

                    if let Ok(sent_msg) = bot.send_message_auto(teloxide::types::ChatId(target_chat_id), c_text).parse_mode(ParseMode::Html).reply_markup(kb).await {
                        let active = crate::db::ActiveCaptcha {
                            chat_id: target_chat_id,
                            user_id: tid,
                            challenge_name: name.to_string(),
                            correct_emoji: correct_emoji.to_string(),
                            options: options.iter().map(|s| s.to_string()).collect(),
                            expires_at: chrono::Utc::now().timestamp() + 60,
                            message_id: sent_msg.id.0,
                        };
                        db.add_active_captcha(active).await;

                        let bot_clone = bot.clone();
                        let db_clone = db.clone();
                        let cid = teloxide::types::ChatId(target_chat_id);
                        let mid = sent_msg.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                            if db_clone.is_captcha_pending(cid.0, tid).await {
                                let _ = db_clone.remove_active_captcha(cid.0, tid).await;
                                let _ = bot_clone.ban_chat_member(cid, teloxide::types::UserId(tid)).await;
                                let _ = bot_clone.unban_chat_member(cid, teloxide::types::UserId(tid)).await;
                                let fail_text = format!(
                                    "⏳ <b>[ВРЕМЯ ВЫШЛО]</b>\nПользователь <code>{}</code> не прошел проверку за 60 секунд и был исключен из чата.",
                                    tid
                                );
                                let _ = bot_clone.edit_message_text(cid, mid, fail_text).parse_mode(ParseMode::Html).await;
                                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                                let _ = bot_clone.delete_message(cid, mid).await;
                            }
                        });
                    }

                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🧩 <b>Капча успешно отправлена в чат</b> для пользователя <code>{}</code>!", tid)
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForPoliteTarget { target_chat_id } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(tid) = target_uid {
                    db.set_polite_mode(tid, 1800).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("👑 <b>Дворянская вежливость активирована</b> на 30 минут для пользователя <code>{}</code>.", tid),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForCoinGrantUsername { target_chat_id } => {
                if user_id != crate::config::COIN_GRANT_OWNER_ID {
                    let _ = bot
                        .send_message_auto(msg.chat.id, "⛔ Выдача монет доступна только владельцу бота.")
                        .await;
                    return Ok(());
                }
                let is_cancel = text.eq_ignore_ascii_case("отмена")
                    || text.eq_ignore_ascii_case("cancel")
                    || text.eq_ignore_ascii_case("/cancel");
                if is_cancel {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Выдача монет отменена.").await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }

                let raw_target = text.trim();
                let clean_username = raw_target.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = raw_target.parse::<u64>() {
                    if uid > 0 { Some(uid) } else { None }
                } else {
                    db.get_user_id_by_username(&clean_username).await
                };

                if let Some(tid) = target_uid {
                    let (uname, first_name) = db.get_user_display_info(tid).await;
                    let target_name = uname
                        .as_ref()
                        .map(|u| format!("@{}", u))
                        .unwrap_or_else(|| first_name.clone());
                    db.set_pending_action(
                        user_id,
                        PendingAction::WaitingForCoinGrantAmount {
                            target_chat_id,
                            target_uid: tid,
                            target_name: target_name.clone(),
                        },
                    )
                    .await;
                    let prompt = format!(
                        "🪙 <b>ВЫДАЧА МОНЕТ</b>\n\
                         ━━━━━━━━━━━━━━━\n\
                         👤 <b>Получатель:</b> {} · <code>{}</code>\n\n\
                         💰 <b>Шаг 2 из 2.</b> Сколько монет начислить?\n\
                         Отправьте целое положительное число — например, <code>500</code>.\n\
                         <i>Для отмены напишите «отмена».</i>",
                        crate::handlers::group::html_escape(&target_name),
                        tid
                    );
                    let _ = bot
                        .send_message_auto(msg.chat.id, prompt)
                        .parse_mode(ParseMode::Html)
                        .await;
                } else {
                    db.set_pending_action(
                        user_id,
                        PendingAction::WaitingForCoinGrantUsername { target_chat_id },
                    )
                    .await;
                    let note = format!(
                        "❌ <b>Пользователь «{}» не найден в базе бота.</b>\n\
                         Попросите его написать любое сообщение в чат — после этого username появится в базе. Либо отправьте его числовой Telegram ID ещё раз.\n\
                         <i>Для отмены напишите «отмена».</i>",
                        crate::handlers::group::html_escape(raw_target)
                    );
                    let _ = bot
                        .send_message_auto(msg.chat.id, note)
                        .parse_mode(ParseMode::Html)
                        .await;
                }
                return Ok(());
            }
            PendingAction::WaitingForCoinGrantAmount { target_chat_id, target_uid, target_name } => {
                if user_id != crate::config::COIN_GRANT_OWNER_ID {
                    let _ = bot
                        .send_message_auto(msg.chat.id, "⛔ Выдача монет доступна только владельцу бота.")
                        .await;
                    return Ok(());
                }
                let is_cancel = text.eq_ignore_ascii_case("отмена")
                    || text.eq_ignore_ascii_case("cancel")
                    || text.eq_ignore_ascii_case("/cancel");
                if is_cancel {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Выдача монет отменена.").await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }

                let cleaned: String = text
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '_' && *c != ',')
                    .collect();
                let amount = cleaned
                    .parse::<i64>()
                    .ok()
                    .filter(|value| *value > 0 && *value <= 1_000_000_000_000);

                if let Some(amount) = amount {
                    let new_balance = db.add_balance(target_uid, amount).await;
                    let success = format!(
                        "✅ <b>Монеты успешно начислены!</b>\n\
                         ━━━━━━━━━━━━━━━\n\
                         👤 <b>Получатель:</b> {} · <code>{}</code>\n\
                         💰 <b>Начислено:</b> +{} 🪙\n\
                         💳 <b>Новый баланс:</b> {} 🪙",
                        crate::handlers::group::html_escape(&target_name),
                        target_uid,
                        amount,
                        new_balance
                    );
                    let _ = bot
                        .send_message_auto(msg.chat.id, success)
                        .parse_mode(ParseMode::Html)
                        .await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }

                db.set_pending_action(
                    user_id,
                    PendingAction::WaitingForCoinGrantAmount {
                        target_chat_id,
                        target_uid,
                        target_name,
                    },
                )
                .await;
                let _ = bot
                    .send_message_auto(
                        msg.chat.id,
                        "❌ <b>Нужно целое положительное число</b> (например, <code>500</code>). Попробуйте ещё раз.\n<i>Для отмены напишите «отмена».</i>",
                    )
                    .parse_mode(ParseMode::Html)
                    .await;
                return Ok(());
            }
            PendingAction::WaitingForAdminEconomyTarget { target_chat_id, op } => {
                if user_id != crate::config::COIN_GRANT_OWNER_ID {
                    let _ = bot
                        .send_message_auto(msg.chat.id, "⛔ Операция доступна только владельцу бота.")
                        .await;
                    return Ok(());
                }
                let is_cancel = text.eq_ignore_ascii_case("отмена")
                    || text.eq_ignore_ascii_case("cancel")
                    || text.eq_ignore_ascii_case("/cancel");
                if is_cancel {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Операция отменена.").await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }

                let raw_target = text.trim();
                let clean_username = raw_target.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = raw_target.parse::<u64>() {
                    if uid > 0 { Some(uid) } else { None }
                } else {
                    db.get_user_id_by_username(&clean_username).await
                };
                let Some(tid) = target_uid else {
                    db.set_pending_action(
                        user_id,
                        PendingAction::WaitingForAdminEconomyTarget { target_chat_id, op },
                    )
                    .await;
                    let note = format!(
                        "❌ <b>Пользователь «{}» не найден в базе бота.</b>\n\
                         Попросите его написать любое сообщение в чат или отправьте числовой Telegram ID ещё раз.\n\
                         <i>Для отмены напишите «отмена».</i>",
                        crate::handlers::group::html_escape(raw_target)
                    );
                    let _ = bot
                        .send_message_auto(msg.chat.id, note)
                        .parse_mode(ParseMode::Html)
                        .await;
                    return Ok(());
                };

                let (uname, first_name) = db.get_user_display_info(tid).await;
                let target_name = uname
                    .as_ref()
                    .map(|u| format!("@{}", u))
                    .unwrap_or_else(|| first_name.clone());

                if op == AdminEconomyOp::GiveTitle {
                    let owned = db.get_snow_titles(tid).await;
                    let mut defs: Vec<crate::snowshop::SnowTitleDef> =
                        crate::snowshop::TITLES.to_vec();
                    if let Some(advent) =
                        crate::snowshop::title_info(crate::snowshop::ADVENT_TITLE_KEY)
                    {
                        defs.push(advent);
                    }
                    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
                    for chunk in defs.chunks(2) {
                        let mut row = Vec::new();
                        for title in chunk {
                            let mark = if owned.iter().any(|key| key == title.key) {
                                "✅ "
                            } else {
                                ""
                            };
                            row.push(InlineKeyboardButton::callback(
                                format!("{}{}", mark, title.label),
                                format!(
                                    "admin_give_title_{}_{}_{}",
                                    tid, target_chat_id, title.key
                                ),
                            ));
                        }
                        rows.push(row);
                    }
                    rows.push(vec![InlineKeyboardButton::callback(
                        "⬅️ В панель",
                        format!("admin_tab_actions_{}", target_chat_id),
                    )]);
                    let prompt = format!(
                        "🎖 <b>ВЫДАЧА ТИТУЛА</b>\n\
                         ━━━━━━━━━━━━━━━\n\
                         👤 <b>Получатель:</b> {} · <code>{}</code>\n\n\
                         Выбери титул для выдачи:",
                        crate::handlers::group::html_escape(&target_name),
                        tid
                    );
                    let _ = bot
                        .send_message_auto(msg.chat.id, prompt)
                        .parse_mode(ParseMode::Html)
                        .reply_markup(InlineKeyboardMarkup::new(rows))
                        .await;
                    return Ok(());
                }

                let action_label = match op {
                    AdminEconomyOp::TakeCoins => "Сколько монет списать?",
                    AdminEconomyOp::GiveSnowflakes => "Сколько снежинок выдать?",
                    AdminEconomyOp::TakeSnowflakes => "Сколько снежинок списать?",
                    AdminEconomyOp::GiveTitle => "Выберите титул кнопкой ниже.",
                };
                db.set_pending_action(
                    user_id,
                    PendingAction::WaitingForAdminEconomyAmount {
                        target_chat_id,
                        target_uid: tid,
                        target_name: target_name.clone(),
                        op,
                    },
                )
                .await;
                let prompt = format!(
                    "🛠 <b>ШАГ 2 ИЗ 2</b>\n\
                     ━━━━━━━━━━━━━━━\n\
                     👤 <b>Получатель:</b> {} · <code>{}</code>\n\n\
                     {}\n\
                     Отправьте целое положительное число — например, <code>500</code>.\n\
                     <i>Для отмены напишите «отмена».</i>",
                    crate::handlers::group::html_escape(&target_name),
                    tid,
                    action_label
                );
                let _ = bot
                    .send_message_auto(msg.chat.id, prompt)
                    .parse_mode(ParseMode::Html)
                    .await;
                return Ok(());
            }
            PendingAction::WaitingForAdminEconomyAmount {
                target_chat_id,
                target_uid,
                target_name,
                op,
            } => {
                if user_id != crate::config::COIN_GRANT_OWNER_ID {
                    let _ = bot
                        .send_message_auto(msg.chat.id, "⛔ Операция доступна только владельцу бота.")
                        .await;
                    return Ok(());
                }
                let is_cancel = text.eq_ignore_ascii_case("отмена")
                    || text.eq_ignore_ascii_case("cancel")
                    || text.eq_ignore_ascii_case("/cancel");
                if is_cancel {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Операция отменена.").await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                if op == AdminEconomyOp::GiveTitle {
                    let _ = bot
                        .send_message_auto(msg.chat.id, "🎖 Для выдачи титула выберите его кнопкой из списка выше.")
                        .await;
                    return Ok(());
                }

                let cleaned: String = text
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '_' && *c != ',')
                    .collect();
                let max_amount: i64 = match op {
                    AdminEconomyOp::GiveSnowflakes | AdminEconomyOp::TakeSnowflakes => {
                        1_000_000_000
                    }
                    _ => 1_000_000_000_000,
                };
                let amount = cleaned
                    .parse::<i64>()
                    .ok()
                    .filter(|value| *value > 0 && *value <= max_amount);

                let Some(amount) = amount else {
                    db.set_pending_action(
                        user_id,
                        PendingAction::WaitingForAdminEconomyAmount {
                            target_chat_id,
                            target_uid,
                            target_name,
                            op,
                        },
                    )
                    .await;
                    let _ = bot
                        .send_message_auto(
                            msg.chat.id,
                            "❌ <b>Нужно целое положительное число.</b> Попробуйте ещё раз.\n<i>Для отмены напишите «отмена».</i>",
                        )
                        .parse_mode(ParseMode::Html)
                        .await;
                    return Ok(());
                };

                let safe_target_name = crate::handlers::group::html_escape(&target_name);
                let result_text = match op {
                    AdminEconomyOp::TakeCoins => {
                        if db.deduct_coins(target_uid, amount).await {
                            let new_balance = db.get_user_coins(target_uid).await;
                            format!(
                                "✅ <b>Монеты списаны!</b>\n\
                                 👤 {} · <code>{}</code>\n\
                                 ➖ Списано: {} 🪙\n\
                                 💳 Остаток: {} 🪙",
                                safe_target_name, target_uid, amount, new_balance
                            )
                        } else {
                            let current = db.get_user_coins(target_uid).await;
                            format!(
                                "❌ <b>Недостаточно монет.</b> У {} только {} 🪙 — ничего не списано.",
                                safe_target_name, current
                            )
                        }
                    }
                    AdminEconomyOp::GiveSnowflakes => {
                        db.add_winter_points(target_uid, amount as u32).await;
                        let balance = db.get_snow_balance(target_uid).await;
                        format!(
                            "✅ <b>Снежинки начислены!</b>\n\
                             👤 {} · <code>{}</code>\n\
                             ❄️ Начислено: +{} ❄️\n\
                             💳 Снежный баланс: {} ❄️",
                            safe_target_name, target_uid, amount, balance
                        )
                    }
                    AdminEconomyOp::TakeSnowflakes => {
                        if let Some(balance) =
                            db.try_spend_snowflakes(target_uid, amount as u32).await
                        {
                            format!(
                                "✅ <b>Снежинки списаны!</b>\n\
                                 👤 {} · <code>{}</code>\n\
                                 ➖ Списано: {} ❄️\n\
                                 💳 Снежный баланс: {} ❄️",
                                safe_target_name, target_uid, amount, balance
                            )
                        } else {
                            let current = db.get_snow_balance(target_uid).await;
                            format!(
                                "❌ <b>Недостаточно снежинок.</b> У {} только {} ❄️ — ничего не списано.",
                                safe_target_name, current
                            )
                        }
                    }
                    AdminEconomyOp::GiveTitle => String::new(),
                };
                let _ = bot
                    .send_message_auto(msg.chat.id, result_text)
                    .parse_mode(ParseMode::Html)
                    .await;
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForGodPassword { target_chat_id } => {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let master_pwd = db.get_master_password().await;
                if text == master_pwd || text.to_lowercase() == master_pwd.to_lowercase() {
                    db.authenticate_pm(user_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "⚡ <b>Пароль подтвержден! Доступ к GOD MODE открыт.</b>",
                    ).parse_mode(ParseMode::Html).await;
                    return show_god_mode_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ <b>Неверный пароль!</b> Доступ к GOD MODE отклонен.").parse_mode(ParseMode::Html).await;
                    return Ok(());
                }
            }
            PendingAction::WaitingForNewMasterPassword { target_chat_id } => {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let new_pwd = text.trim();
                if new_pwd.len() < 4 {
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "❌ <b>Слишком короткий пароль!</b> Минимальная длина — 4 символа. Попробуйте еще раз:"
                    ).parse_mode(ParseMode::Html).await;
                    db.set_pending_action(user_id, PendingAction::WaitingForNewMasterPassword { target_chat_id }).await;
                    return Ok(());
                }
                db.set_master_password(new_pwd.to_string()).await;
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "✅ <b>Мастер-пароль успешно изменён!</b>\n\nНовый пароль сохранён в базе данных.\n<i>(Ваше сообщение с паролем удалено в целях безопасности)</i>"
                ).parse_mode(ParseMode::Html).await;
                return show_god_mode_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForRoleAssignTarget { target_chat_id, role } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(t_uid) = target_uid {
                    match db.add_user_role(t_uid, &role).await {
                        Ok(_) => {
                            let _ = bot.send_message_auto(
                                msg.chat.id,
                                format!("✅ <b>Роль «{}» успешно назначена пользователю <code>{}</code>!</b>", role, t_uid)
                            ).parse_mode(ParseMode::Html).await;
                        }
                        Err(err) => {
                            let _ = bot.send_message_auto(
                                msg.chat.id,
                                format!("⚠️ <b>Не удалось назначить роль:</b> {}", err)
                            ).parse_mode(ParseMode::Html).await;
                        }
                    }
                } else {
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "❌ <b>Пользователь не найден!</b> Попросите его написать любое сообщение в группе или укажите его числовой Telegram ID."
                    ).parse_mode(ParseMode::Html).await;
                }
                let text_m = crate::handlers::group::render_god_roles_view(&db).await;
                let kb = crate::handlers::group::build_god_roles_keyboard(target_chat_id);
                let _ = bot.send_message_auto(msg.chat.id, text_m).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            PendingAction::WaitingForGodVoice { target_chat_id } => {
                if !text.is_empty() {
                    let post_text = format!(
                        "⚡ <b>[ВЕРДИКТ СОЗДАТЕЛЯ]</b>\n\n\
                        <i>«{}»</i>\n\n\
                        ─────────────────────────────\n\
                        <i>Сообщение высшего приоритета сети.</i>",
                        crate::handlers::group::html_escape(text)
                    );
                    if let Ok(sent) = bot.send_message_auto(teloxide::types::ChatId(target_chat_id), post_text)
                        .parse_mode(ParseMode::Html)
                        .await
                    {
                        crate::auto_delete::pin_and_protect(&bot, &db, teloxide::types::ChatId(target_chat_id), sent.id).await;
                    }
                    let _ = bot.send_message_auto(msg.chat.id, "✅ <b>Обращение Создателя опубликовано и закреплено в группе!</b>").parse_mode(ParseMode::Html).await;
                    return show_god_mode_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                return Ok(());
            }
            PendingAction::WaitingForShieldAdd { target_chat_id } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(tid) = target_uid {
                    db.add_shield_user(tid).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🛡️ <b>Пользователь <code>{}</code> успешно добавлен в Щит Создателя!</b>\nОн получил абсолютный иммунитет от любых ограничений.", tid),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                return show_god_shield_menu(&bot, msg.chat.id, &db, target_chat_id).await;
            }
            PendingAction::WaitingForShieldDel { target_chat_id } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                let target_uid = if let Ok(uid) = text.parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(&clean).await
                };
                if let Some(tid) = target_uid {
                    db.remove_shield_user(tid).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🛡️ <b>Пользователь <code>{}</code> удален из Щита Создателя.</b>", tid),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                return show_god_shield_menu(&bot, msg.chat.id, &db, target_chat_id).await;
            }
            PendingAction::WaitingForWhitelistChannelAdd { target_chat_id } => {
                let title = if let Some(fwd_chat) = msg.forward_from_chat() {
                    db.add_channel_whitelist_detailed(
                        Some(fwd_chat.id.0),
                        fwd_chat.username().map(|s| s.to_string()),
                        fwd_chat.title().map(|s| s.to_string()),
                    ).await
                } else {
                    crate::handlers::group::add_channel_with_resolution(&bot, &db, &http_client, text).await
                };
                let msg_text = format!(
                    "✅ <b>Канал/чат «{}» успешно добавлен в белый список!</b>\n\n\
                    • Разрешена отправка сообщений от лица этого канала в чат.\n\
                    • Разрешены упоминания, обсуждения и ссылки на него.",
                    crate::handlers::group::html_escape(&title)
                );
                let _ = bot.send_message_auto(msg.chat.id, msg_text).parse_mode(ParseMode::Html).await;
                crate::handlers::group::sync_all_whitelisted_channels(&bot, &db, &http_client).await;
                let channels = db.get_whitelisted_channels_list().await;
                let text = crate::handlers::group::render_whitelist_channels_text(&channels);
                let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_chat_id);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            PendingAction::WaitingForWhitelistChannelDel { target_chat_id } => {
                let del_target = if let Some(fwd_chat) = msg.forward_from_chat() {
                    fwd_chat.username().map(|u| format!("@{}", u)).unwrap_or_else(|| fwd_chat.id.0.to_string())
                } else {
                    text.to_string()
                };
                let ok = db.remove_channel_whitelist_entry(&del_target).await;
                let msg_text = if ok {
                    format!("🗑️ <b>Канал «{}» удален из белого списка.</b>", crate::handlers::group::html_escape(&del_target))
                } else {
                    "⚠️ Канал не найден в белом списке.".to_string()
                };
                let _ = bot.send_message_auto(msg.chat.id, msg_text).parse_mode(ParseMode::Html).await;
                let channels = db.get_whitelisted_channels_list().await;
                let text = crate::handlers::group::render_whitelist_channels_text(&channels);
                let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_chat_id);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            PendingAction::WaitingForAdWhitelistAdd { target_chat_id } => {
                let trimmed = text.trim();
                let clean_user = trimmed.trim_start_matches('@');
                let target_uid_opt = if let Ok(num) = clean_user.parse::<u64>() {
                    Some(num)
                } else {
                    db.get_user_id_by_username(clean_user).await
                };

                if let Some(target_uid) = target_uid_opt {
                    db.add_ad_whitelist_user(target_uid).await;
                    let (uname, fname) = db.get_user_display_info(target_uid).await;
                    let name_disp = uname.as_deref().map(|u| format!("@{}", u)).unwrap_or(fname);
                    let msg_text = format!(
                        "✅ <b>Пользователь {} (<code>{}</code>) успешно добавлен в белый список рекламы!</b>\n\n\
                        • Разрешена публикация рекламных постов, ссылок и промо-сообщений в группе.\n\
                        • Полный иммунитет от фильтра спама и рекламы.",
                        name_disp, target_uid
                    );
                    let _ = bot.send_message_auto(msg.chat.id, msg_text).parse_mode(ParseMode::Html).await;
                } else {
                    let err = format!(
                        "⚠️ Пользователь «{}» не найден в базе данных бота.\n\
                        <i>Подсказка:</i> укажите его числовой <code>Telegram ID</code> или попросите его написать любое сообщение в чат группы, чтобы бот запомнил его юзернейм.",
                        crate::handlers::group::html_escape(trimmed)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, err).parse_mode(ParseMode::Html).await;
                }
                let users = db.get_ad_whitelist_users().await;
                let text_menu = crate::handlers::group::render_ad_whitelist_text(&users);
                let kb = crate::handlers::group::build_ad_whitelist_keyboard(target_chat_id);
                let _ = bot.send_message_auto(msg.chat.id, text_menu).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            PendingAction::WaitingForAdWhitelistDel { target_chat_id } => {
                let trimmed = text.trim();
                let clean_user = trimmed.trim_start_matches('@');
                let target_uid_opt = if let Ok(num) = clean_user.parse::<u64>() {
                    Some(num)
                } else {
                    db.get_user_id_by_username(clean_user).await
                };

                if let Some(target_uid) = target_uid_opt {
                    let ok = db.remove_ad_whitelist_user(target_uid).await;
                    let msg_text = if ok {
                        format!("🗑️ Пользователь <code>{}</code> удален из белого списка рекламы.", target_uid)
                    } else {
                        "⚠️ Пользователь не найден в белом списке рекламы.".to_string()
                    };
                    let _ = bot.send_message_auto(msg.chat.id, msg_text).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден в базе данных бота.").await;
                }
                let users = db.get_ad_whitelist_users().await;
                let text_menu = crate::handlers::group::render_ad_whitelist_text(&users);
                let kb = crate::handlers::group::build_ad_whitelist_keyboard(target_chat_id);
                let _ = bot.send_message_auto(msg.chat.id, text_menu).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            PendingAction::WaitingForChatId => {
                if let Ok(target_chat_id) = text.parse::<i64>() {
                    match bot.get_chat(ChatId(target_chat_id)).await {
                        Ok(remote_chat) => {
                            let title = remote_chat.title().unwrap_or("Новый чат").to_string();
                            let managed = ManagedChat {
                                id: target_chat_id,
                                title: title.clone(),
                                ..Default::default()
                            };
                            db.add_or_update_chat(managed).await;

                            let success_msg = format!(
                                "✅ <b>Чат успешно добавлен в сеть!</b>\n\n📁 <b>{}</b>\n🆔 <code>{}</code>\n\nТеперь он подключен к глобальной модерации и защите.",
                                title, target_chat_id
                            );
                            let _ = bot.send_message_auto(msg.chat.id, success_msg).parse_mode(ParseMode::Html).await;
                        }
                        Err(e) => {
                            let err_msg = format!(
                                "⚠️ <b>Не удалось найти чат <code>{}</code>!</b>\n\n<b>Ошибка:</b> {}\n\n👉 <b>Убедитесь, что:</b>\n1. Вы добавили бота в группу.\n2. Выдали боту права <b>Администратора</b>.",
                                target_chat_id, e
                            );
                            let _ = bot.send_message_auto(msg.chat.id, err_msg).parse_mode(ParseMode::Html).await;
                        }
                    }
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Неверный формат ID. ID чата должен быть числом, например: <code>-1003018474298</code>").parse_mode(ParseMode::Html).await;
                }
                return send_main_menu(&bot, msg.chat.id, &db, user_id).await;
            }
            PendingAction::WaitingForAdminId => {
                if let Ok(new_admin_id) = text.parse::<u64>() {
                    db.add_admin(new_admin_id, None).await;
                    let _ = bot
                        .send_message_auto(
                            msg.chat.id,
                            format!("✅ Пользователь <code>{}</code> добавлен в список администраторов!", new_admin_id),
                        )
                        .parse_mode(ParseMode::Html)
                        .await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ ID администратора должен быть числом.").await;
                }
                return send_main_menu(&bot, msg.chat.id, &db, user_id).await;
            }
            PendingAction::WaitingForAnonNote { target_chat_id } => {
                if !text.is_empty() {
                    match db.can_send_anon_note(target_chat_id).await {
                        Ok(()) => {
                            db.record_anon_note(target_chat_id).await;
                            let note_post = format!(
                                "💌 <b>[АНОНИМНАЯ ЗАПИСКА]</b>\n\n\
                                <i>«{}»</i>\n\n\
                                ⏳ <i>Следующая анонимная записка доступна через 2 часа.</i>",
                                crate::handlers::group::html_escape(text)
                            );
                            let _ = bot.send_message_auto(teloxide::types::ChatId(target_chat_id), note_post).parse_mode(ParseMode::Html).await;
                            let _ = bot.send_message_auto(msg.chat.id, "✅ Ваша анонимная записка успешно отправлена в группу!").await;
                        }
                        Err(remaining) => {
                            let mins = remaining / 60;
                            let secs = remaining % 60;
                            let notice = format!(
                                "⏳ <b>Почтовый ящик записок закрыт!</b>\n\n\
                                До следующей записки осталось: <b>{} мин. {} сек.</b>",
                                mins, secs
                            );
                            let _ = bot.send_message_auto(msg.chat.id, notice).parse_mode(ParseMode::Html).await;
                        }
                    }
                }
                return Ok(());
            }
            PendingAction::WaitingForCrushTarget { target_chat_id: _ } => {
                let clean = text.trim_start_matches('@').to_lowercase();
                if let Some(tid) = db.get_user_id_by_username(&clean).await {
                    if tid == user_id {
                        let _ = bot.send_message_auto(msg.chat.id, "😅 Вы не можете указать в симпатиях самого себя!").await;
                        return Ok(());
                    }
                    let is_match = db.set_crush(user_id, tid).await;
                    if is_match {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            format!("💘 <b>[ВЗАИМНАЯ СИМПАТИЯ!]</b>\n\nПоздравляем! Ваша симпатия к <b>@{}</b> оказалась взаимной! 💕 Напишите друг другу!", clean),
                        ).parse_mode(ParseMode::Html).await;
                        let _ = bot.send_message_auto(
                            teloxide::types::ChatId(tid as i64),
                            format!("💘 <b>[ВЗАИМНАЯ СИМПАТИЯ!]</b>\n\nПоздравляем! Участник <b>@{}</b> ответил вам взаимной симпатией! 💕", username.as_deref().unwrap_or("Участник")),
                        ).parse_mode(ParseMode::Html).await;
                    } else {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            "💖 <b>Ваша тайная симпатия сохранена!</b>\n\nНикто об этом не узнает. Если этот человек тоже укажет вас, бот свяжет вас в ЛС!",
                        ).parse_mode(ParseMode::Html).await;
                    }
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь пока не найден в базе бота. Попросите его написать любое сообщение в группе.").await;
                }
                return Ok(());
            }
            PendingAction::WaitingForCustomAiRules { target_chat_id } => {
                if text == "/clear" || text.to_lowercase() == "сброс" || text == "-" {
                    db.set_chat_custom_ai_rules(target_chat_id, String::new()).await;
                    let _ = bot.send_message_auto(msg.chat.id, "🧹 <b>Свои правила ИИ для чата очищены!</b>").parse_mode(ParseMode::Html).await;
                } else if !text.is_empty() {
                    let clean_rules: String = text.chars().take(600).collect();
                    db.set_chat_custom_ai_rules(target_chat_id, clean_rules.clone()).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!(
                            "✅ <b>Правила ИИ для чата обновлены!</b>\n\n<blockquote>{}</blockquote>",
                            crate::handlers::group::html_escape(&clean_rules)
                        ),
                    ).parse_mode(ParseMode::Html).await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForAiWhitelistWords { target_chat_id } => {
                if text == "/clear" || text.to_lowercase() == "сброс" || text == "-" {
                    db.set_chat_ai_whitelist_words(target_chat_id, Vec::new()).await;
                    let _ = bot.send_message_auto(msg.chat.id, "🧹 <b>Слова-исключения чата очищены!</b>").parse_mode(ParseMode::Html).await;
                } else if !text.is_empty() {
                    let words: Vec<String> = text
                        .split(|c| c == ',' || c == '\n' || c == ';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .take(30)
                        .collect();
                    db.set_chat_ai_whitelist_words(target_chat_id, words.clone()).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!(
                            "✅ <b>Слова-исключения обновлены (<code>{}</code> шт.):</b>\n<blockquote>{}</blockquote>",
                            words.len(),
                            crate::handlers::group::html_escape(&words.join(", "))
                        ),
                    ).parse_mode(ParseMode::Html).await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForAiFaq { target_chat_id } => {
                if text == "/clear" || text.to_lowercase() == "сброс" || text == "-" {
                    db.set_chat_ai_faq(target_chat_id, String::new()).await;
                    let _ = bot.send_message_auto(msg.chat.id, "🧹 <b>База знаний ИИ-FAQ очищена!</b>").parse_mode(ParseMode::Html).await;
                } else if !text.is_empty() {
                    let final_faq: String = if let Some(extra) = text.strip_prefix("/add ") {
                        let existing = db.get_chat(target_chat_id).await.map(|c| c.ai_faq).unwrap_or_default();
                        let combined = if existing.trim().is_empty() {
                            extra.trim().to_string()
                        } else {
                            format!("{}\n\n{}", existing.trim(), extra.trim())
                        };
                        combined.chars().take(20000).collect()
                    } else {
                        text.chars().take(20000).collect()
                    };
                    db.set_chat_ai_faq(target_chat_id, final_faq.clone()).await;
                    let preview: String = final_faq.chars().take(900).collect();
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!(
                            "✅ <b>База знаний ИИ-FAQ обновлена (<code>{}</code> / 20000 симв.)!</b>\n\n<blockquote>{}</blockquote>",
                            final_faq.chars().count(),
                            crate::handlers::group::html_escape(&preview)
                        ),
                    ).parse_mode(ParseMode::Html).await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForGlobalBanTarget { target_chat_id } => {
                let target_uid = if let Ok(uid) = text.trim().parse::<u64>() {
                    Some(uid)
                } else {
                    db.get_user_id_by_username(text.trim()).await
                };
                if let Some(tid) = target_uid {
                    db.add_global_ban(tid).await;
                    let chat_ids = db.get_all_chat_ids().await;
                    let mut banned_chats = 0usize;
                    for cid in &chat_ids {
                        if bot.ban_chat_member(teloxide::types::ChatId(*cid), teloxide::types::UserId(tid)).await.is_ok() {
                            banned_chats += 1;
                        }
                    }
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!(
                            "🚫 <b>Глобал-бан выполнен!</b>\n\nПользователь <code>{}</code> внесён в глобальный бан-лист и заблокирован в <code>{}</code> из <code>{}</code> чатов.",
                            tid, banned_chats, chat_ids.len()
                        ),
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Не удалось найти пользователя. Укажите числовой <code>user_id</code> или <code>@username</code>, который уже писал в чате.").parse_mode(ParseMode::Html).await;
                }
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForBirthdayUsername { target_chat_id } => {
                return crate::birthdays::handle_pending_username(&bot, &msg, &db, text, target_chat_id).await;
            }
            PendingAction::WaitingForBirthdayDate {
                target_chat_id,
                target_uid,
                target_name,
                target_username,
            } => {
                return crate::birthdays::handle_pending_date(
                    &bot,
                    &msg,
                    &db,
                    text,
                    target_chat_id,
                    target_uid,
                    &target_name,
                    target_username.as_deref(),
                )
                .await;
            }
            PendingAction::WaitingForMarketPrice { target_chat_id, title_key } => {
                return crate::market::handle_pending_price(
                    &bot,
                    &msg,
                    &db,
                    text,
                    target_chat_id,
                    &title_key,
                )
                .await;
            }
            PendingAction::WaitingForApexIdTarget { target_chat_id } => {
                return crate::apex_id::handle_pending_target(
                    &bot, &msg, &db, &cfg, text, target_chat_id,
                )
                .await;
            }
            PendingAction::WaitingForAiTestPhrase { target_chat_id } => {
                let test_text = text.trim();
                if test_text.is_empty() {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Отправьте непустую фразу для теста.").await;
                    return Ok(());
                }
                let chat = db.get_chat(target_chat_id).await.unwrap_or_default();
                let clean = if chat.deobfuscate {
                    crate::deobfuscate::normalize_text(test_text)
                } else {
                    test_text.to_string()
                };
                let meta = crate::handlers::group::ExtractedMessageMeta::default();
                if let Some(ad_reason) = crate::handlers::group::detect_commercial_ad(&clean, &meta, false) {
                    let rep = format!(
                        "🧪 <b>РЕЗУЛЬТАТ ТЕСТА (Анти-реклама)</b>\n\
                        ━━━━━━━━━━━━━━━\n\
                        🚫 <b>Итог:</b> Будет УДАЛЕНО (без ИИ)\n\
                        🔍 <b>Причина:</b> <i>{}</i>",
                        crate::handlers::group::html_escape(&ad_reason)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, rep).parse_mode(ParseMode::Html).await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                if crate::handlers::group::should_bypass_ai_prefilter(&chat, &clean, &meta, false, 99) {
                    let rep = "🧪 <b>РЕЗУЛЬТАТ ТЕСТА (Быстрый префильтр)</b>\n\
                        ━━━━━━━━━━━━━━━\n\
                        ✅ <b>Итог:</b> ПРОПУЩЕНО без нагрузки на ИИ\n\
                        ⚡ <b>Модель:</b> <code>prefilter (0 ms)</code>";
                    let _ = bot.send_message_auto(msg.chat.id, rep).parse_mode(ParseMode::Html).await;
                    return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
                }
                let ai_provider = db.get_ai_provider().await;
                let local_model = db.get_local_ai_model().await;
                let feedback_ex = db.get_ai_feedback_examples().await;
                let opts = crate::groq::AiInspectOptions {
                    provider: &ai_provider,
                    local_model: &local_model,
                    sensitivity: chat.ai_sensitivity,
                    chat_context: &[],
                    custom_rules: &chat.custom_ai_rules,
                    whitelist_words: &chat.custom_ai_whitelist_words,
                    feedback_examples: &feedback_ex,
                    double_judge: chat.ai_double_judge,
                    cat_drugs: &chat.ai_cat_drugs,
                    cat_nazism: &chat.ai_cat_nazism,
                    cat_ads: &chat.ai_cat_ads,
                    cat_nsfw: &chat.ai_cat_nsfw,
                };
                let rep = match crate::groq::inspect_content_detailed(&http_client, &cfg.groq_api_key, &clean, &opts).await {
                    Ok(res) => {
                        let applied = crate::handlers::group::evaluate_ai_verdict_with_chat_tuning(
                            &res.verdict,
                            &clean,
                            &meta,
                            false,
                            false,
                            chat.ai_sensitivity,
                            &chat,
                        );
                        let outcome = if applied {
                            if matches!(res.verdict.severity.as_str(), "drugs" | "nazism") {
                                "🚫 УДАЛЕНИЕ + МУТ"
                            } else {
                                "🗑️ ТОЛЬКО УДАЛЕНИЕ"
                            }
                        } else {
                            "✅ ПРОПУЩЕНО (без санкций)"
                        };
                        format!(
                            "🧪 <b>РЕЗУЛЬТАТ ТЕСТА (Песочница)</b>\n\
                            ━━━━━━━━━━━━━━━\n\
                            ╭ 📌 <b>Итог:</b> {}\n\
                            ├ 🤖 <b>Модель:</b> <code>{}</code>\n\
                            ├ ⏱️ <b>Время:</b> <code>{} мс</code> · 🎯 <b>AI:</b> <code>{:.0}%</code>\n\
                            ├ ⚖️ <b>Двойной судья:</b> {}\n\
                            ╰ 💬 <b>Вердикт ИИ:</b> <i>{}</i>",
                            outcome,
                            crate::handlers::group::html_escape(&res.model_used),
                            res.elapsed_ms,
                            res.verdict.confidence * 100.0,
                            if res.double_judged { "Да (перепроверено 120B)" } else { "Нет" },
                            crate::handlers::group::html_escape(&res.verdict.reason),
                        )
                    }
                    Err(e) => format!("❌ Ошибка теста ИИ: <code>{}</code>", crate::handlers::group::html_escape(&e)),
                };
                let _ = bot.send_message_auto(msg.chat.id, rep).parse_mode(ParseMode::Html).await;
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_chat_id).await;
            }
            PendingAction::WaitingForBroadcast => {
                if !text.is_empty() {
                    let chats = db.get_all_chats().await;
                    let mut count = 0;
                    let post_text = format!(
                        "📢 <b>[ГЛОБАЛЬНОЕ ОБЪЯВЛЕНИЕ СЕТИ АПЕКС]</b>\n\n\
                        {}\n\n\
                        <i>— Администрация сети чатов Апекс</i>",
                        text
                    );
                    for c in chats {
                        if bot.send_message_auto(teloxide::types::ChatId(c.id), &post_text).parse_mode(ParseMode::Html).await.is_ok() {
                            count += 1;
                        }
                    }
                    let _ = bot.send_message_auto(msg.chat.id, format!("✅ Объявление успешно разослано в <b>{}</b> чатов!", count)).await;
                }
                return send_main_menu(&bot, msg.chat.id, &db, user_id).await;
            }
            PendingAction::WaitingForIdeaText { category } => {
                crate::ideas::finish_submission(&bot, &msg, &db, &category).await?;
                return Ok(());
            }
            PendingAction::WaitingForIdeaReply { idea_id } => {
                crate::ideas::finish_reply(&bot, &msg, &db, &idea_id).await?;
                return Ok(());
            }
        }
    }

    if crate::ideas::handle_private_command(&bot, &msg, &db).await? {
        return Ok(());
    }

    // Админские AI-команды: /digest и /ask — только в ЛС и только для админов.
    if crate::admin_ai::handle_private_admin_command(&bot, &msg, &db, &cfg, &http_client, text).await {
        return Ok(());
    }
    if crate::commander::handle_commander_command(
        &bot, &msg, &db, &cfg, &http_client, text,
    )
    .await
    {
        return Ok(());
    }
    if crate::apex_id::handle_apex_id_command(&bot, &msg, &db, &cfg, text).await {
        return Ok(());
    }
    if crate::brain::handle_brain_message(
        &bot, &msg, &db, &cfg, &http_client, text,
    )
    .await
    {
        return Ok(());
    }
    // Публичные ЛС-команды: профиль и маркет.
    if crate::market::handle_market_command(&bot, &msg, &db, &cfg).await {
        return Ok(());
    }
    if crate::profile::handle_profile_command(&bot, &msg, &db, &cfg).await {
        return Ok(());
    }

    // Stealth check: if user hasn't unlocked the PM console yet
    if !db.is_pm_authenticated(user_id).await {
        if text.starts_with("/crush") || text.starts_with("/match") || text.starts_with("/симпатия") {
            let tokens: Vec<&str> = text.split_whitespace().collect();
            if let Some(target) = tokens.get(1) {
                let clean = target.trim_start_matches('@').to_lowercase();
                if let Some(tid) = db.get_user_id_by_username(&clean).await {
                    if tid == user_id {
                        let _ = bot.send_message_auto(msg.chat.id, "😅 Вы не можете указать в симпатиях самого себя!").await;
                        return Ok(());
                    }
                    let is_match = db.set_crush(user_id, tid).await;
                    if is_match {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            format!("💘 <b>[ВЗАИМНАЯ СИМПАТИЯ!]</b>\n\nПоздравляем! Ваша симпатия к <b>@{}</b> оказалась взаимной! 💕 Напишите друг другу!", clean),
                        ).parse_mode(ParseMode::Html).await;
                        let _ = bot.send_message_auto(
                            teloxide::types::ChatId(tid as i64),
                            format!("💘 <b>[ВЗАИМНАЯ СИПАТИЯ!]</b>\n\nПоздравляем! Участник <b>@{}</b> ответил вам взаимной симпатией! 💕", username.as_deref().unwrap_or("Участник")),
                        ).parse_mode(ParseMode::Html).await;
                    } else {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            "💖 <b>Ваша тайная симпатия сохранена!</b>\n\nНикто об этом не узнает. Если этот человек тоже напишет <code>/crush</code> с вашим юзернеймом, бот свяжет вас в ЛС!",
                        ).parse_mode(ParseMode::Html).await;
                    }
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь пока не найден в базе бота. Попросите его написать любое сообщение в группе.").await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "💘 Напишите команду с ником: <code>/crush @username</code>").parse_mode(ParseMode::Html).await;
            }
            return Ok(());
        }

        let lower = text.to_lowercase();
        if lower == "/shop" || lower == "/магазин" || lower == "шоп" || lower == "магазин" {
            let coins = db.get_user_coins(user_id).await;
            let shop_text = crate::handlers::group::render_shop_main_text(coins);
            let default_chat = cfg.default_chat_id.unwrap_or(0);
            let kb = crate::handlers::group::build_shop_keyboard(default_chat, "main");
            let _ = bot.send_message_auto(msg.chat.id, shop_text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            return Ok(());
        }

        if lower == "/help" || lower == "/помощь" || lower == "помощь" {
            let help_text = crate::handlers::group::render_help_main_text(&user.first_name);
            let default_chat = cfg.default_chat_id.unwrap_or(0);
            let kb = crate::handlers::group::build_help_keyboard(default_chat, "main");
            let _ = bot.send_message_auto(msg.chat.id, help_text)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;
            return Ok(());
        }

        let stealth_text = format!(
            "🛡️ <b>APEX SENTINEL CORE</b>\n\n\
            Привет, <b>{}</b>! Бот активен и осуществляет защиту чатов.\n\n\
            🔒 <i>Для доступа к скрытому пульту управления введите мастер-пароль:</i>",
            crate::handlers::group::html_escape(&user.first_name)
        );
        let keyboard = InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🔐 Ввести мастер-пароль", "pm_prompt_password".to_string()),
            ],
            vec![
                InlineKeyboardButton::callback("📖 Справка для участников", "pm_user_help".to_string()),
            ],
        ]);
        let _ = bot.send_message_auto(msg.chat.id, stealth_text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
        return Ok(());
    }

    // Authenticated PM session
    if text.starts_with("/broadcast") {
        let is_owner = db.is_owner(user_id).await;
        if is_owner {
            let broadcast_text = text.strip_prefix("/broadcast").unwrap_or("").trim();
            if broadcast_text.is_empty() {
                let _ = bot.send_message_auto(msg.chat.id, "📢 Введите текст объявления: <code>/broadcast [текст]</code>").parse_mode(ParseMode::Html).await;
                return Ok(());
            }
            let chats = db.get_all_chats().await;
            let mut count = 0;
            let post_text = format!(
                "📢 <b>[ГЛОБАЛЬНОЕ ОБЪЯВЛЕНИЕ СЕТИ АПЕКС]</b>\n\n\
                {}\n\n\
                <i>— Администрация сети чатов Апекс</i>",
                broadcast_text
            );
            for c in chats {
                if bot.send_message_auto(teloxide::types::ChatId(c.id), &post_text).parse_mode(ParseMode::Html).await.is_ok() {
                    count += 1;
                }
            }
            let _ = bot.send_message_auto(msg.chat.id, format!("✅ Объявление успешно разослано в <b>{}</b> чатов сети!", count)).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    }

    let target_cid = -1003018474298;

    // Check if user forwarded a post from a channel to PM
    if let Some(fwd_chat) = msg.forward_from_chat() {
        let is_adm = db.is_authorized(user_id).await || cfg.owners.contains(&user_id);
        if is_adm {
            let ch_id = fwd_chat.id.0;
            let ch_title = fwd_chat.title().unwrap_or("Канал");
            let ch_user = fwd_chat.username().map(|u| format!("@{}", u)).unwrap_or_else(|| "—".to_string());
            let title = db.add_channel_whitelist_detailed(
                Some(ch_id),
                fwd_chat.username().map(|s| s.to_string()),
                Some(ch_title.to_string()),
            ).await;
            let channels = db.get_whitelisted_channels_list().await;
            let text = format!(
                "✅ <b>Канал «{}» добавлен в белый список по пересланному сообщению!</b>\n\n\
                • <b>ID:</b> <code>{}</code>\n\
                • <b>Юзернейм:</b> {}\n\
                • <b>Название:</b> {}\n\n\
                <i>Сообщения от лица этого канала теперь разрешены в чате!</i>\n\n\
                {}",
                crate::handlers::group::html_escape(&title),
                ch_id,
                ch_user,
                crate::handlers::group::html_escape(ch_title),
                crate::handlers::group::render_whitelist_channels_text(&channels)
            );
            let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
            let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
            return Ok(());
        }
    }

    if let Some(cmd) = crate::parser::parse_apex_command(text) {
        let is_adm = db.is_authorized(user_id).await || cfg.owners.contains(&user_id);
        match cmd.action {
            crate::parser::ActionType::WhitelistChannelList => {
                if !is_adm {
                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Доступно только администрации.").await;
                    return Ok(());
                }
                crate::handlers::group::sync_all_whitelisted_channels(&bot, &db, &http_client).await;
                let channels = db.get_whitelisted_channels_list().await;
                let text = crate::handlers::group::render_whitelist_channels_text(&channels);
                let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            crate::parser::ActionType::WhitelistChannelAdd { input } => {
                if !is_adm {
                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Доступно только администрации.").await;
                    return Ok(());
                }
                if input.trim().is_empty() {
                    crate::handlers::group::sync_all_whitelisted_channels(&bot, &db, &http_client).await;
                    let channels = db.get_whitelisted_channels_list().await;
                    let text = crate::handlers::group::render_whitelist_channels_text(&channels);
                    let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    return Ok(());
                }
                let title = crate::handlers::group::add_channel_with_resolution(&bot, &db, &http_client, &input).await;
                let channels = db.get_whitelisted_channels_list().await;
                let text = format!(
                    "✅ <b>Канал «{}» успешно добавлен в белый список!</b>\n\n\
                    • Сообщения от лица этого канала разрешены в группе.\n\
                    • Упоминания и ссылки на него в чате разрешены.\n\n\
                    {}",
                    crate::handlers::group::html_escape(&title),
                    crate::handlers::group::render_whitelist_channels_text(&channels)
                );
                let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            crate::parser::ActionType::WhitelistChannelDel { input } => {
                if !is_adm {
                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Доступно только администрации.").await;
                    return Ok(());
                }
                if input.trim().is_empty() {
                    let channels = db.get_whitelisted_channels_list().await;
                    let text = crate::handlers::group::render_whitelist_channels_text(&channels);
                    let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    return Ok(());
                }
                let ok = db.remove_channel_whitelist_entry(&input).await;
                let channels = db.get_whitelisted_channels_list().await;
                let prefix = if ok {
                    format!("🗑️ <b>Канал «{}» удален из белого списка.</b>\n\n", crate::handlers::group::html_escape(&input))
                } else {
                    "⚠️ Канал не найден в белом списке.\n\n".to_string()
                };
                let text = format!("{}{}", prefix, crate::handlers::group::render_whitelist_channels_text(&channels));
                let kb = crate::handlers::group::build_whitelist_channels_keyboard(target_cid);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
            crate::parser::ActionType::Captcha { target_username, target_id } => {
                if !is_adm {
                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Доступно только администрации.").await;
                    return Ok(());
                }
                let target_uid = if let Some(id) = target_id {
                    Some(id)
                } else if let Some(un) = target_username.as_deref() {
                    let clean = un.trim_start_matches('@').to_lowercase();
                    db.get_user_id_by_username(&clean).await
                } else {
                    None
                };

                if let Some(tid) = target_uid {
                    let _ = bot.restrict_chat_member(teloxide::types::ChatId(target_cid), teloxide::types::UserId(tid), teloxide::types::ChatPermissions::empty()).await;

                    let challenges = [
                        ("Яблоко", "🍎", vec!["🍌", "🍎", "🍇", "🍓"]),
                        ("Котик", "🐱", vec!["🐶", "🐱", "🐰", "🦊"]),
                        ("Машина", "🚗", vec!["✈️", "🚀", "🚗", "🚲"]),
                        ("Солнышко", "☀️", vec!["🌧️", "⚡", "❄️", "☀️"]),
                        ("Пицца", "🍕", vec!["🍔", "🍕", "🍟", "🍩"]),
                        ("Звездочка", "⭐", vec!["💎", "🔥", "⭐", "🍀"]),
                    ];
                    let choice_idx = (chrono::Utc::now().timestamp_millis().abs() as usize) % challenges.len();
                    let (name, correct_emoji, mut options) = challenges[choice_idx].clone();
                    let shift = (tid as usize) % options.len();
                    options.rotate_left(shift);

                    let (un_opt, fn_str) = db.get_user_display_info(tid).await;
                    let target_name = un_opt.map(|u| format!("@{}", u)).unwrap_or(fn_str);
                    let mod_name = msg.from.as_ref().map(|u| u.first_name.clone()).unwrap_or_else(|| "Администратор".to_string());

                    let c_text = format!(
                        "🧩 <b>[ПРОВЕРКА НА ЧЕЛОВЕКА / КАПЧА]</b>\n\n\
                        Внимание, <b>{}</b>!\n\
                        Администратор <b>{}</b> запросил ручную верификацию.\n\n\
                        👉 <b>Выберите:</b> {} (<b>{}</b>)\n\
                        ⏳ <b>Время на ответ:</b> 60 секунд.\n\
                        <i>⚠️ При ошибке или бездействии вы будете исключены из чата!</i>",
                        target_name, mod_name, correct_emoji, name
                    );

                    let mut row: Vec<InlineKeyboardButton> = Vec::new();
                    for opt in &options {
                        if opt == &correct_emoji {
                            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_ok_{}_{}", tid, target_cid)));
                        } else {
                            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_fail_{}_{}", tid, target_cid)));
                        }
                    }
                    let bypass_row = vec![
                        InlineKeyboardButton::callback("🛡️ Снять капчу (Админ)", format!("captcha_bypass_{}_{}", tid, target_cid))
                    ];
                    let kb = InlineKeyboardMarkup::new(vec![row, bypass_row]);

                    if let Ok(sent_msg) = bot.send_message_auto(teloxide::types::ChatId(target_cid), c_text).parse_mode(ParseMode::Html).reply_markup(kb).await {
                        let active = crate::db::ActiveCaptcha {
                            chat_id: target_cid,
                            user_id: tid,
                            challenge_name: name.to_string(),
                            correct_emoji: correct_emoji.to_string(),
                            options: options.iter().map(|s| s.to_string()).collect(),
                            expires_at: chrono::Utc::now().timestamp() + 60,
                            message_id: sent_msg.id.0,
                        };
                        db.add_active_captcha(active).await;

                        let bot_clone = bot.clone();
                        let db_clone = db.clone();
                        let cid = teloxide::types::ChatId(target_cid);
                        let mid = sent_msg.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                            if db_clone.is_captcha_pending(cid.0, tid).await {
                                let _ = db_clone.remove_active_captcha(cid.0, tid).await;
                                let _ = bot_clone.ban_chat_member(cid, teloxide::types::UserId(tid)).await;
                                let _ = bot_clone.unban_chat_member(cid, teloxide::types::UserId(tid)).await;
                                let fail_text = format!(
                                    "⏳ <b>[ВРЕМЯ ВЫШЛО]</b>\nПользователь <code>{}</code> не прошел проверку за 60 секунд и был исключен из чата.",
                                    tid
                                );
                                let _ = bot_clone.edit_message_text(cid, mid, fail_text).parse_mode(ParseMode::Html).await;
                                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                                let _ = bot_clone.delete_message(cid, mid).await;
                            }
                        });
                    }

                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🧩 <b>Капча успешно отправлена в чат</b> для пользователя <code>{}</code>!", tid)
                    ).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден. Укажите @username или числовой ID.").await;
                }
                return Ok(());
            }
            crate::parser::ActionType::Help | crate::parser::ActionType::AdminPanel | crate::parser::ActionType::Start => {
                return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_cid).await;
            }
            _ => {}
        }
    }

    if text == "/start" || text == "/menu" || text == "/panel" || text == "/admin" || text.to_lowercase() == "меню" || text.to_lowercase() == "пульт" {
        return show_chat_admin_panel(&bot, msg.chat.id, &db, &cfg, user_id, target_cid).await;
    } else if text == "/help" {
        let help_text = "💠 <b>APEX · СКРЫТЫЙ ПУЛЬТ УПРАВЛЕНИЯ</b>\n\
            ━━━━━━━━━━━━━━━\n\
            <blockquote>🔓 Удалённое управление защитой вашей группы без спама в общем чате:</blockquote>\n\
            ╭ ⚡ <b>Команды в ЛС:</b>\n\
            ├ 🎛️ <code>/menu</code> или <code>/panel</code> — интерактивный пульт\n\
            ├ 🔒 <code>/lock</code> — блокировка пульта до нового ввода пароля\n\
            ├ 📊 <code>/digest [chat_id|all]</code> — AI-дайджест за сутки\n\
            ├ 🤖 <code>/ask вопрос</code> — AI-ассистент по статистике и модерации\n\
            ├ ⚡ <code>/apex ...</code> — Apex Commander: AI-управление чатами\n\
            ├ 🪪 <code>/id ID</code> — Apex ID: карточка и санкции/награды\n\
            ├ 🧠 <code>/brain вопрос</code> — Apex AI Brain\n\
            ├ 👤 <code>/profile</code> и <code>/market</code> — профиль и маркет\n\
            ╰ 📢 <code>/broadcast [текст]</code> — рассылка во все чаты сети";
        let _ = bot.send_message_auto(msg.chat.id, help_text).parse_mode(ParseMode::Html).await;
    } else {
        // Helpful response in PM instead of unsolicited AI moderation test
        let info_text = "🛡️ <b>APEX · ПРИВАТНЫЙ ПУЛЬТ</b>\n\
            ━━━━━━━━━━━━━━━\n\
            <blockquote>✨ Все настройки защиты, ИИ-модерации и шлюза каналов доступны в одном клике:</blockquote>\n\
            👇 <i>Откройте панель управления или Web Dashboard:</i>";
        let kb = InlineKeyboardMarkup::new(vec![
            vec![InlineKeyboardButton::callback("🎛️ Открыть Панель", format!("open_admin_panel_{}", target_cid))],
            vec![InlineKeyboardButton::url("🌐 Web Dashboard & TMA", crate::handlers::group::get_dashboard_url())],
        ]);
        let _ = bot.send_message_auto(msg.chat.id, info_text).parse_mode(ParseMode::Html).reply_markup(kb).await;
    }

    Ok(())
}

pub async fn send_main_menu(bot: &Bot, chat_id: ChatId, db: &Database, user_id: u64) -> ResponseResult<()> {
    let is_owner = db.is_owner(user_id).await;
    let chats = db.get_chats().await;

    let text = format!(
        "💠 <b>APEX SENTINEL · ГЛАВНЫЙ ПУЛЬТ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>👑 <b>Статус:</b> {}\n\
        📁 <b>Сеть чатов:</b> <code>{}</code> групп</blockquote>\n\
        ╭ 🛡️ <b>ИИ-Модерация:</b> 🟢 Активна\n\
        ╰ 🎙️ <b>Анализ войсов:</b> 🟢 Активен\n\n\
        👇 <i>Выберите нужный раздел управления ниже:</i>",
        if is_owner { "Главный Владелец" } else { "Администратор сети" },
        chats.len()
    );

    let mut buttons = vec![
        vec![
            InlineKeyboardButton::callback("📁 Моя сеть чатов", "menu_chats"),
            InlineKeyboardButton::callback("🛡️ Режим Антирейд", "menu_antiraid"),
        ],
        vec![
            InlineKeyboardButton::callback("🛡️ Фильтр чата", "menu_ai"),
            InlineKeyboardButton::callback("📊 Статистика и Логи", "menu_stats"),
        ],
    ];

    if is_owner {
        buttons.push(vec![
            InlineKeyboardButton::callback("👥 Белый список админов", "menu_admins"),
        ]);
    }

    let keyboard = InlineKeyboardMarkup::new(buttons);
    bot.send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await?;

    Ok(())
}

pub async fn show_chat_admin_panel(
    bot: &Bot,
    chat_id: ChatId,
    db: &Database,
    cfg: &Config,
    user_id: u64,
    target_chat_id: i64,
) -> ResponseResult<()> {
    if let Some(chat) = db.get_chat(target_chat_id).await {
        let is_owner = crate::handlers::group::is_owner_check(user_id, cfg, db).await;
        let tab = db.get_admin_tab(target_chat_id, user_id).await;
        let active_mutes = db.get_active_mutes(target_chat_id).await;
        let active_clowns = db.get_active_clowns().await;
        let is_voice_muted = db.is_voice_muted(target_chat_id).await;
        let stats = db.get_chat_stats(target_chat_id).await;
        let text = crate::handlers::group::render_admin_panel_text(&chat, is_owner, user_id, &tab, &active_mutes, &active_clowns, stats);
        let kb = crate::handlers::group::build_group_admin_keyboard(target_chat_id, &chat, &tab, &active_mutes, &active_clowns, is_voice_muted, user_id);
        bot.send_message_auto(chat_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(kb)
            .await?;
    } else {
        bot.send_message_auto(chat_id, "⚠️ Чат не найден в базе данных.").await?;
    }
    Ok(())
}

pub async fn show_god_mode_panel(
    bot: &Bot,
    chat_id: ChatId,
    db: &Database,
    _cfg: &Config,
    _user_id: u64,
    target_chat_id: i64,
) -> ResponseResult<()> {
    if let Some(chat) = db.get_chat(target_chat_id).await {
        let shield_count = db.get_shield_users().await.len();
        let snap = db.get_chat_snapshot(target_chat_id).await;
        let snap_info = if let Some(s) = snap {
            chrono::DateTime::from_timestamp(s.created_at, 0)
                .map(|dt| dt.format("%d.%m %H:%M").to_string())
                .unwrap_or_else(|| "Создан".to_string())
        } else {
            "Нет".to_string()
        };
        let is_q = db.is_admin_quarantine_active(target_chat_id).await;
        let auto_b = db.is_auto_backup_enabled(target_chat_id).await;

        let text = crate::handlers::group::render_god_mode_text(
            &chat.title,
            shield_count,
            &snap_info,
            is_q,
            auto_b,
        );
        let kb = crate::handlers::group::build_god_mode_keyboard(target_chat_id, is_q);
        bot.send_message_auto(chat_id, text)
            .parse_mode(ParseMode::Html)
            .reply_markup(kb)
            .await?;
    } else {
        bot.send_message_auto(chat_id, "⚠️ Чат не найден в базе данных.").await?;
    }
    Ok(())
}

pub async fn show_god_shield_menu(
    bot: &Bot,
    chat_id: ChatId,
    db: &Database,
    target_chat_id: i64,
) -> ResponseResult<()> {
    let shield_users = db.get_shield_users().await;
    let text = crate::handlers::group::render_god_shield_text(&shield_users);
    let kb = crate::handlers::group::build_god_shield_keyboard(target_chat_id);
    bot.send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await?;
    Ok(())
}

#[allow(dead_code)]
pub async fn show_god_backup_menu(
    bot: &Bot,
    chat_id: ChatId,
    db: &Database,
    target_chat_id: i64,
) -> ResponseResult<()> {
    let snap = db.get_chat_snapshot(target_chat_id).await;
    let auto_b = db.is_auto_backup_enabled(target_chat_id).await;
    let text = crate::handlers::group::render_god_backup_text(snap.as_ref(), auto_b);
    let kb = crate::handlers::group::build_god_backup_keyboard(target_chat_id, auto_b);
    bot.send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await?;
    Ok(())
}

#[allow(dead_code)]
pub async fn show_god_drop_menu(
    bot: &Bot,
    chat_id: ChatId,
    db: &Database,
    user_id: u64,
    target_chat_id: i64,
) -> ResponseResult<()> {
    let (amt, lim) = db.get_pending_god_drop_config(user_id).await;
    let text = crate::handlers::group::render_god_drop_text(amt, lim);
    let kb = crate::handlers::group::build_god_drop_keyboard(target_chat_id, amt, lim);
    bot.send_message_auto(chat_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await?;
    Ok(())
}

fn format_duration_desc(secs: i64) -> String {
    if secs >= 86400 && secs % 86400 == 0 {
        format!("{} дн.", secs / 86400)
    } else if secs >= 3600 && secs % 3600 == 0 {
        format!("{} ч.", secs / 3600)
    } else if secs >= 60 && secs % 60 == 0 {
        format!("{} мин.", secs / 60)
    } else if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{} ч. {} мин.", h, m)
    } else {
        format!("{} сек.", secs)
    }
}
