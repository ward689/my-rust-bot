use crate::log_to_channel;
use crate::config::Config;
use crate::db::{Database, ManagedChat};
use crate::deobfuscate::normalize_text;
use crate::games;
use crate::groq;
use crate::logger;
use crate::parser::{parse_apex_command, ActionType, ParsedCommand};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{
    ChatId, ChatPermissions, InlineKeyboardButton, InlineKeyboardButtonKind,
    InlineKeyboardMarkup, Message, MessageEntityKind, MessageId, ParseMode, UserId,
};

static CHAT_CONTEXT_HISTORY: OnceLock<Mutex<HashMap<i64, VecDeque<String>>>> = OnceLock::new();

/// Сообщения с итогом разгаданной загадки живут в чате 2 минуты, потом удаляются.
const RIDDLE_SOLUTION_AUTO_DELETE_SECS: u64 = 120;

fn schedule_riddle_cleanup(bot: Bot, chat_id: ChatId, message_id: MessageId) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(RIDDLE_SOLUTION_AUTO_DELETE_SECS)).await;
        let _ = bot.delete_message(chat_id, message_id).await;
    });
}

fn chat_ctx_map() -> &'static Mutex<HashMap<i64, VecDeque<String>>> {
    CHAT_CONTEXT_HISTORY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn push_chat_context(chat_id: i64, author: &str, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return;
    }
    let short: String = trimmed.chars().take(300).collect();
    if let Ok(mut map) = chat_ctx_map().lock() {
        let q = map.entry(chat_id).or_default();
        q.push_back(format!("{}: {}", author, short));
        while q.len() > 24 {
            q.pop_front();
        }
    }
}

fn get_chat_context(chat_id: i64, reply_quote: Option<&str>) -> Vec<String> {
    let mut ctx = chat_ctx_map()
        .lock()
        .ok()
        .and_then(|m| m.get(&chat_id).map(|q| q.iter().cloned().collect::<Vec<_>>()))
        .unwrap_or_default();
    if let Some(rq) = reply_quote {
        let short_rq: String = rq.trim().chars().take(300).collect();
        if !short_rq.is_empty() {
            ctx.push(format!("[Ответ на сообщение: {}]", short_rq));
        }
    }
    ctx
}

pub fn broadcast_ws_event(client: &reqwest::Client, event_type: &str, payload: serde_json::Value) {
    let client = client.clone();
    let event_type_owned = event_type.to_string();
    let body = serde_json::json!({
        "type": event_type_owned,
        "payload": payload,
        "timestamp": chrono::Utc::now().timestamp(),
    });
    tokio::spawn(async move {
        let _ = client.post(crate::config::dashboard_event_url())
            .header("X-Apex-Bridge", crate::config::bridge_secret())
            .json(&body)
            .send()
            .await;
    });
}

pub async fn handle_group_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    let chat_id = msg.chat.id.0;
    let chat_title = msg.chat.title().unwrap_or("Чат").to_string();

    // 0. Record any user seen in message
    if let Some(user) = msg.from.as_ref() {
        db.record_user(user.id.0, user.username.as_deref()).await;
    db.track_user_activity(user.id.0, chat_id).await;
        db.record_user_activity(user.id.0, user.username.as_deref(), &user.first_name).await;
        if !user.is_bot {
            static COIN_COOLDOWN: std::sync::OnceLock<std::sync::Mutex<HashMap<u64, i64>>> = std::sync::OnceLock::new();
            let now = chrono::Utc::now().timestamp();
            let grant_coin = {
                let map = COIN_COOLDOWN.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
                if let Ok(mut guard) = map.lock() {
                    let last = guard.get(&user.id.0).copied().unwrap_or(0);
                    if now - last >= 45 {
                        guard.insert(user.id.0, now);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if grant_coin {
                db.add_balance(user.id.0, 1).await;
            }
        }
    }
    if let Some(reply) = msg.reply_to_message() {
        if let Some(ru) = reply.from.as_ref() {
            db.record_user(ru.id.0, ru.username.as_deref()).await;
            db.record_user_activity(ru.id.0, ru.username.as_deref(), &ru.first_name).await;
        }
    }

    // Check successful Telegram Stars / invoice payment
    if msg.successful_payment().is_some() {
        return handle_successful_payment(&bot, &msg, &db, &cfg).await;
    }

    // Ensure chat is registered in database
    let chat = match db.get_chat(chat_id).await {
        Some(c) => c,
        None => {
            let new_chat = ManagedChat {
                id: chat_id,
                title: chat_title.clone(),
                ..Default::default()
            };
            db.add_or_update_chat(new_chat.clone()).await;
            new_chat
        }
    };

    let is_purge = db.is_purge_active(chat_id).await;
    db.inc_stat_message(chat_id).await;

    // Direct password entry in group chat
    let raw_text = msg.text().or_else(|| msg.caption()).unwrap_or("").trim();

    // Push to Live Chat Feed in TMA / Web Dashboard via WebSockets
    let preview_text = if !raw_text.is_empty() {
        raw_text.to_string()
    } else if msg.photo().is_some() {
        "📷 [Фотография]".to_string()
    } else if msg.video().is_some() {
        "🎥 [Видеозапись]".to_string()
    } else if msg.video_note().is_some() {
        "📹 [Видео-кружочек]".to_string()
    } else if msg.voice().is_some() {
        "🎙️ [Голосовое]".to_string()
    } else if msg.sticker().is_some() {
        "🎭 [Стикер]".to_string()
    } else {
        "📁 [Вложение]".to_string()
    };

    let sender_name = if let Some(u) = msg.from.as_ref() {
        format_user(u)
    } else if let Some(sc) = msg.sender_chat.as_ref() {
        sc.title().unwrap_or("Канал").to_string()
    } else {
        "Аноним".to_string()
    };

    broadcast_ws_event(
        &http_client,
        "chat_message",
        serde_json::json!({
            "msg_id": msg.id.0,
            "chat_id": chat_id,
            "user": sender_name,
            "text": preview_text,
            "time": chrono::Utc::now().format("%H:%M:%S").to_string(),
        }),
    );
    let master_pass = db.get_master_password().await;
    let is_pass_match = raw_text == master_pass
        || raw_text.to_lowercase() == format!("апекс пароль {}", master_pass.to_lowercase())
        || raw_text.to_lowercase() == format!("пароль: {}", master_pass.to_lowercase());
    if is_pass_match {
        if let Some(from_user) = msg.from.as_ref() {
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
            if is_adm {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                db.authenticate_admin(chat_id, from_user.id.0).await;
                db.authenticate_pm(from_user.id.0).await;
                let user_str = format_user(from_user);
                let notice = format!("🔓 <b>Пароль принят!</b> Администратор {} успешно авторизован для управления панелью чата.", user_str);
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, notice).parse_mode(ParseMode::Html).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(10)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
                return Ok(());
            }
        }
    }

    if let Some(from_user) = msg.from.as_ref() {
        if !from_user.is_bot {
            // Память Apex AI Brain: последние сообщения чата (команды внутри
            // record_message игнорируются).
            crate::brain::record_message(&db, chat_id, from_user, raw_text).await;
            if crate::ai_accuracy::handle_ai_missed_command(&bot, &msg, &db, &cfg).await {
                return Ok(());
            }
            if crate::events::handle_event_command(&bot, &msg, &db, &cfg).await {
                return Ok(());
            }
            if crate::market::handle_market_command(&bot, &msg, &db, &cfg).await {
                return Ok(());
            }
            if crate::profile::handle_profile_command(&bot, &msg, &db, &cfg).await {
                return Ok(());
            }
            if crate::reputation::handle_thanks_command(&bot, &msg, &db, &cfg).await {
                return Ok(());
            }
            if crate::commander::handle_commander_command(
                &bot,
                &msg,
                &db,
                &cfg,
                &http_client,
                raw_text,
            )
            .await
            {
                return Ok(());
            }
            if crate::apex_id::handle_apex_id_command(&bot, &msg, &db, &cfg, raw_text).await {
                return Ok(());
            }
            if crate::brain::handle_brain_message(
                &bot,
                &msg,
                &db,
                &cfg,
                &http_client,
                raw_text,
            )
            .await
            {
                return Ok(());
            }
            crate::safelink::check_message_links(&bot, &msg, &db, &cfg).await;
        }
    }

    if let Some(from_user) = msg.from.as_ref() {
        if !from_user.is_bot {
            if let Some((pts, coins, matched_ans, question_message_id)) = db.try_solve_santa_riddle(chat_id, from_user.id.0, raw_text).await {
                let total_pts = db.get_winter_points(from_user.id.0).await;
                let user_str = format_user(from_user);
                let win_msg = format!(
                    "🎅 <b>ЗАГАДКА ДЕДА МОРОЗА РЕШЕНА!</b> ❄️\n\
                    ───────────────────────\n\
                    🏆 Победитель: {}\n\
                    💡 Ответ: <code>{}</code>\n\
                    🎁 Награда: <code>+{} ❄️</code> и <code>+{} 🪙</code> (всего: <code>{} ❄️</code>)",
                    user_str,
                    html_escape(&matched_ans),
                    pts,
                    coins,
                    total_pts
                );
                if let Ok(sent_win) = bot
                    .send_message_auto(msg.chat.id, win_msg)
                    .parse_mode(ParseMode::Html)
                    .await
                {
                    schedule_riddle_cleanup(bot.clone(), msg.chat.id, sent_win.id);
                }
                if question_message_id != 0 {
                    schedule_riddle_cleanup(bot.clone(), msg.chat.id, MessageId(question_message_id));
                }
                schedule_riddle_cleanup(bot.clone(), msg.chat.id, msg.id);
            }
        }
    }

    // 🎄 Grinch event: accept the first correct answer typed in the chat.
    if let Some(from_user) = msg.from.as_ref() {
        if !from_user.is_bot {
            if let Some(solved) = db.try_solve_grinch_riddle(chat_id, from_user.id.0, raw_text).await {
                let user_str = format_user(from_user);
                let riddle = crate::grinch::riddle(solved.riddle_id);
                if solved.message_id != 0 {
                    let edited = crate::grinch::render_solved_riddle_message(&user_str, &solved, riddle);
                    let _ = bot
                        .edit_message_text(msg.chat.id, MessageId(solved.message_id), edited)
                        .parse_mode(ParseMode::Html)
                        .reply_markup(InlineKeyboardMarkup::default())
                        .await;
                    schedule_riddle_cleanup(bot.clone(), msg.chat.id, MessageId(solved.message_id));
                }
                let win_msg = crate::grinch::render_solved_message(&user_str, &solved, riddle);
                if let Ok(sent_win) = bot
                    .send_message_auto(msg.chat.id, win_msg)
                    .parse_mode(ParseMode::Html)
                    .await
                {
                    schedule_riddle_cleanup(bot.clone(), msg.chat.id, sent_win.id);
                }
                schedule_riddle_cleanup(bot.clone(), msg.chat.id, msg.id);
            }
        }
    }

    // Direct insult check to Apex (only if starts with "апекс " or "apex ")
    let lower_text = raw_text.to_lowercase();
    if lower_text.starts_with("апекс ") || lower_text.starts_with("apex ") {
        let insult_part = if lower_text.starts_with("апекс ") {
            &lower_text["апекс ".len()..]
        } else {
            &lower_text["apex ".len()..]
        }.trim();

        if is_insult_to_bot(insult_part) {
            let user_str = msg.from.as_ref().map(|u| format_user(u)).unwrap_or_else(|| "Участник".to_string());
            let comeback = get_random_bot_defense_roast();
            let reply = format!("{}, {}", user_str, comeback);
            if let Ok(sent_roast) = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await {
                let bot_c = bot.clone();
                let cid = msg.chat.id;
                let mid = sent_roast.id;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    let _ = bot_c.delete_message(cid, mid).await;
                });
            }
            return Ok(());
        }
    }

    // 0-A. Absolute Immunity for Whitelisted Channels (posts, forwards, linked channel auto-forwards)
    let is_whitelisted_sender_chat = if let Some(sc) = msg.sender_chat.as_ref() {
        db.sync_whitelisted_channel_meta(sc.id.0, sc.username(), sc.title()).await;
        db.is_channel_whitelisted(sc.id.0, sc.username(), sc.title()).await
    } else {
        false
    };
    let is_whitelisted_forward_chat = if let Some(fwd) = msg.forward_from_chat() {
        db.sync_whitelisted_channel_meta(fwd.id.0, fwd.username(), fwd.title()).await;
        db.is_channel_whitelisted(fwd.id.0, fwd.username(), fwd.title()).await
    } else {
        false
    };
    if is_whitelisted_sender_chat || is_whitelisted_forward_chat || msg.is_automatic_forward() {
        return Ok(());
    }

    // Auto-Slowmode check on flood (threshold increased to 20 msgs in 5s to avoid normal chat false triggers)
    if chat.auto_slowmode && !is_purge {
        if db.record_chat_message_and_check_flood(chat_id, 5, 20).await {
            let _ = http_client.post(format!("https://api.telegram.org/bot{}/setChatSlowModeDelay", cfg.teloxide_token))
                .json(&serde_json::json!({ "chat_id": msg.chat.id.0, "slow_mode_delay": 10 }))
                .send().await;
            if let Ok(sent_alert) = bot.send_message_auto(
                msg.chat.id,
                "⏳ <b>[АВТО-СЛОУМОД]</b> Зафиксирован сильный наплыв сообщений! Включен медленный режим (10 сек на сообщение) на 2 минуты, чтобы остудить флуд.",
            ).parse_mode(ParseMode::Html).await {
                let bot_c = bot.clone();
                let client_c = http_client.clone();
                let token_c = cfg.teloxide_token.clone();
                let cid = msg.chat.id;
                let mid = sent_alert.id;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(120)).await;
                    let _ = client_c.post(format!("https://api.telegram.org/bot{}/setChatSlowModeDelay", token_c))
                        .json(&serde_json::json!({ "chat_id": cid.0, "slow_mode_delay": 0 }))
                        .send().await;
                    let _ = bot_c.delete_message(cid, mid).await;
                    if let Ok(m2) = bot_c.send_message_auto(cid, "🟢 <b>[АВТО-СЛОУМОД]</b> Флуд утих. Медленный режим отключен!").parse_mode(ParseMode::Html).await {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = bot_c.delete_message(cid, m2.id).await;
                    }
                });
            }
        }
    }

    // 0. Commercial Drug-Trafficking & Shop Spam Instant Filter (falls back to AI for nuanced mentions)
    if !raw_text.is_empty() && check_for_illegal_drugs(raw_text) {
        let is_privileged = if let Some(from_user) = msg.from.as_ref() {
            is_owner_check(from_user.id.0, &cfg, &db).await || db.is_authorized(from_user.id.0).await
        } else {
            false
        };

        if !is_privileged {
            let _ = bot.delete_message(msg.chat.id, msg.id).await;
            db.inc_stat_spam(chat_id).await;
            let log_cid = db.get_log_channel(cfg.log_channel_id).await;

            if let Some(from_user) = msg.from.as_ref() {
                if !from_user.is_bot && !db.is_holy_immune(from_user.id.0).await {
                    let until_timestamp = Utc::now().timestamp() + 120; // 2 minutes
                    if let Some(until_dt) = DateTime::from_timestamp(until_timestamp, 0) {
                        let _ = bot.restrict_chat_member(msg.chat.id, from_user.id, ChatPermissions::empty())
                            .until_date(until_dt)
                            .await;
                    }
                    db.record_mute(chat.id, from_user.id.0, &from_user.first_name, until_timestamp).await;
                    let user_str = format_user(from_user);
                    let warning = format!(
                        "🚫 <i>Сообщение от {} удалено системой безопасности.</i>\n\
                        <b>Причина:</b> Сбыт / реклама запрещённых веществ.\n\
                        ⏳ Выдан мут на 2 минуты по правилам сообщества.",
                        user_str
                    );
                    if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warning).parse_mode(ParseMode::Html).await {
                        let bot_c = bot.clone();
                        let cid = msg.chat.id;
                        let mid = sent_warn.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            let _ = bot_c.delete_message(cid, mid).await;
                        });
                    }
                    logger::log_ai_detection(
                        &bot,
                        log_cid,
                        logger::AiLogEntry {
                            chat_id,
                            chat_title: &chat_title,
                            source_kind: "МГНОВЕННЫЙ ФИЛЬТР",
                            severity: "drugs",
                            user_id: from_user.id.0,
                            user_html: &user_str,
                            message_text: raw_text,
                            reason: "Обнаружены признаки сбыта или рекламы наркошопа",
                            confidence: 1.0,
                            action_taken: "Удаление + Мут 2 минуты",
                            mute_applied: true,
                        },
                    ).await;
                } else {
                    let source_desc = if from_user.is_bot { "Бота / Стороннего сервиса" } else { "Участника" };
                    let warn = format!("🚫 <b>Сообщение от {} удалено.</b> Сбыт и реклама запрещённых веществ запрещены!", source_desc);
                    if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await {
                        let bot_c = bot.clone();
                        let cid = msg.chat.id;
                        let mid = sent_warn.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            let _ = bot_c.delete_message(cid, mid).await;
                        });
                    }
                }
            } else {
                let warn = "🚫 <b>Сообщение от стороннего канала/анонимного бота удалено.</b> Запрещённые вещества строго запрещены!";
                if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent_warn.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
            }
            return Ok(());
        }
    }

    // 0.5. Apex Vision AI Scanner (Photo, Video, Animation/GIF, Video Note, Sticker, Document)
    let is_shield_user = if let Some(u) = msg.from.as_ref() { db.is_shield_user(u.id.0).await } else { false };
    let v_settings = db.get_vision_settings().await;
    if v_settings.enabled && !is_purge {
        // Альбом обрабатываем как одно сообщение: если один кадр уже признан
        // нарушением, остальные кадры не ждут отдельного вердикта ИИ.
        let album_key = msg
            .media_group_id()
            .map(|group_id| (chat_id, group_id.to_string()));
        if let Some((album_chat_id, album_group_id)) = album_key.as_ref() {
            let (already_flagged, _) =
                register_vision_album_message(*album_chat_id, album_group_id, msg.id.0);
            if already_flagged {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                return Ok(());
            }
        }
        let mut target_file_id: Option<String> = None;
        let mut media_desc: Option<&str> = None;
        let mut media_cache_key: Option<String> = None;

        if v_settings.scan_photos && msg.photo().is_some() {
            if let Some(photos) = msg.photo() {
                let optimal = photos
                    .iter()
                    .filter(|s| s.width <= 1280 && s.height <= 1280)
                    .max_by_key(|s| s.width * s.height)
                    .or_else(|| photos.last());
                if let Some(p) = optimal {
                    target_file_id = Some(p.file.id.clone());
                    media_desc = Some("фотография");
                }
            }
        } else if let Some(anim) = msg.animation() {
            // GIF animation (18+, phallus memes, obscene GIFs)
            media_cache_key = Some(format!("anim:{}", anim.file.unique_id));
            if let Some(thumb) = anim.thumbnail.as_ref() {
                target_file_id = Some(thumb.file.id.clone());
                media_desc = Some("GIF-анимация (превью)");
            } else {
                target_file_id = Some(anim.file.id.clone());
                media_desc = Some("GIF-анимация");
            }
        } else if v_settings.scan_videos && msg.video().is_some() {
            if let Some(video) = msg.video() {
                if let Some(thumb) = video.thumbnail.as_ref() {
                    target_file_id = Some(thumb.file.id.clone());
                    media_desc = Some("видеозапись (превью кадра)");
                }
            }
        } else if v_settings.scan_video_notes && msg.video_note().is_some() {
            if let Some(vn) = msg.video_note() {
                if let Some(thumb) = vn.thumbnail.as_ref() {
                    target_file_id = Some(thumb.file.id.clone());
                    media_desc = Some("видео-кружочек");
                }
            }
        } else if v_settings.scan_stickers && msg.sticker().is_some() {
            if let Some(stk) = msg.sticker() {
                media_cache_key = Some(format!("stk:{}", stk.file.unique_id));
                if let Some(thumb) = stk.thumbnail.as_ref() {
                    target_file_id = Some(thumb.file.id.clone());
                    media_desc = Some("стикер");
                }
            }
        } else if let Some(doc) = msg.document() {
            if let Some(thumb) = doc.thumbnail.as_ref() {
                target_file_id = Some(thumb.file.id.clone());
                media_desc = Some("документ (превью)");
            }
        }

        // Skip redundant Vision scans for already-verified clean stickers/GIFs or active 429 cooldown
        let skip_cached_clean = media_cache_key
            .as_deref()
            .map(is_vision_media_cached_clean)
            .unwrap_or(false);
        let skip_cooldown = is_vision_cooldown_active();

        if skip_cached_clean || skip_cooldown {
            target_file_id = None;
        }

        if let (Some(fid), Some(desc)) = (target_file_id, media_desc) {
            db.inc_vision_scanned().await;
            let bot_c = bot.clone();
            let token_c = cfg.teloxide_token.clone();
            let client_c = http_client.clone();
            let groq_key_c = cfg.groq_api_key.clone();
            let db_c = db.clone();
            let msg_id = msg.id;
            let cid = msg.chat.id;
            let chat_title_c = chat_title.clone();
            let log_cid_c = db.get_log_channel(cfg.log_channel_id).await;
            let sender_str = if let Some(u) = msg.from.as_ref() { format_user(u) } else { "Участник".to_string() };
            let from_uid = msg.from.as_ref().map(|u| u.id);
            let from_name_c = msg.from.as_ref().map(|u| u.first_name.clone()).unwrap_or_else(|| "Участник".to_string());
            let is_owner_sender = from_uid.map(|u| u.0 == 7823802800).unwrap_or(false);
            let action_policy = v_settings.action.clone();
            let cache_key_c = media_cache_key.clone();
            let album_key_c = album_key.clone();
            let cap_c = msg.caption().unwrap_or("").trim().to_string();
            let btns_c = extract_message_meta(&msg).button_labels;
            let mut ctx_parts = Vec::new();
            ctx_parts.push(format!("Отправитель: {}", sender_str));
            if !cap_c.is_empty() {
                ctx_parts.push(format!("Подпись: {}", cap_c));
            }
            if !btns_c.is_empty() {
                ctx_parts.push(format!("Кнопки: {}", btns_c.join(" | ")));
            }
            if let Some(reply) = msg.reply_to_message() {
                if let Some(reply_text) = reply.text().or_else(|| reply.caption()) {
                    let short_reply: String = reply_text.chars().take(300).collect();
                    ctx_parts.push(format!("Сообщение, на которое отвечают: {}", short_reply));
                }
            }
            let recent_ctx = get_chat_context(cid.0, None);
            if !recent_ctx.is_empty() {
                ctx_parts.push(format!(
                    "Последние сообщения чата (только для понимания контекста):\n{}",
                    recent_ctx.join("\n")
                ));
            }
            let vision_extra_ctx = ctx_parts.join("\n");
            let log_content_c = if cap_c.is_empty() {
                format!("[Медиа: {}]", desc)
            } else {
                format!("[Медиа: {}] | Подпись: {}", desc, cap_c)
            };
            if cap_c.trim().is_empty() {
                push_chat_context(cid.0, &from_name_c, &log_content_c);
            }

            tokio::spawn(async move {
                log::info!("Apex Vision: scanning media '{}' from {}", desc, sender_str);
                if let Ok(tg_file) = bot_c.get_file(fid).await {
                    let url = format!("https://api.telegram.org/file/bot{}/{}", token_c, tg_file.path);
                    if let Ok(resp) = client_c.get(&url).send().await {
                        if let Ok(raw_bytes) = resp.bytes().await {
                            let is_mp4 = tg_file.path.ends_with(".mp4") || (raw_bytes.len() > 8 && &raw_bytes[4..8] == b"ftyp");
                            let proc_bytes: Vec<u8> = if is_mp4 {
                                let tmp_in = format!("temp_scan_vid_{}.mp4", msg_id.0);
                                let tmp_out = format!("temp_scan_frame_{}.jpg", msg_id.0);
                                let _ = tokio::fs::write(&tmp_in, &raw_bytes).await;
                                let _ = tokio::process::Command::new("ffmpeg")
                                    .args(&["-y", "-i", &tmp_in, "-vframes", "1", "-vf", "scale=800:-1", "-q:v", "4", &tmp_out])
                                    .output()
                                    .await;
                                let frame = tokio::fs::read(&tmp_out).await.unwrap_or_else(|_| raw_bytes.to_vec());
                                let _ = tokio::fs::remove_file(&tmp_in).await;
                                let _ = tokio::fs::remove_file(&tmp_out).await;
                                frame
                            } else if raw_bytes.len() > 800_000 {
                                let tmp_in = format!("temp_scan_big_{}.jpg", msg_id.0);
                                let tmp_out = format!("temp_scan_scaled_{}.jpg", msg_id.0);
                                let _ = tokio::fs::write(&tmp_in, &raw_bytes).await;
                                let _ = tokio::process::Command::new("ffmpeg")
                                    .args(&["-y", "-i", &tmp_in, "-vf", "scale=800:-1", "-q:v", "4", &tmp_out])
                                    .output()
                                    .await;
                                let scaled = tokio::fs::read(&tmp_out).await.unwrap_or_else(|_| raw_bytes.to_vec());
                                let _ = tokio::fs::remove_file(&tmp_in).await;
                                let _ = tokio::fs::remove_file(&tmp_out).await;
                                scaled
                            } else {
                                raw_bytes.to_vec()
                            };

                            let b64 = crate::groq::to_base64(&proc_bytes);
                            let ai_prov = db_c.get_ai_provider().await;
                            let local_mdl = db_c.get_local_ai_model().await;
                            match crate::groq::inspect_image_content_with_context(&client_c, &groq_key_c, &b64, desc, &ai_prov, &local_mdl, &vision_extra_ctx).await {
                                Ok(verdict) => {
                                    log::info!("Apex Vision verdict for {}: violation={}, severity={}, conf={}, reason={}",
                                        sender_str, verdict.violation, verdict.severity, verdict.confidence, verdict.reason);

                                    broadcast_ws_event(
                                        &client_c,
                                        "vision_event",
                                        serde_json::json!({
                                            "user": sender_str,
                                            "media_type": desc,
                                            "violation": verdict.violation,
                                            "reason": verdict.reason,
                                            "confidence": verdict.confidence,
                                            "time": chrono::Utc::now().format("%H:%M:%S").to_string()
                                        }),
                                    );

                                    if !verdict.violation {
                                        if let Some(ref k) = cache_key_c {
                                            record_vision_clean_media(k.clone());
                                        }
                                    }

                                    let chat_opt = db_c.get_chat(cid.0).await;
                                    let is_trusted_vis = if let Some(u) = from_uid { db_c.is_trusted_user(u.0).await } else { false };
                                    let trust_vis = if let Some(u) = from_uid { db_c.compute_trust_score(u.0, cid.0).await } else { 50 };
                                    let reason_low = verdict.reason.to_lowercase();
                                    let cat_off = chat_opt.as_ref().map(|c| match verdict.severity.as_str() {
                                        "drugs" | "nazism_or_drugs" => c.ai_cat_drugs == "off",
                                        "nazism" => c.ai_cat_nazism == "off",
                                        "csam" => false,
                                        _ => c.ai_cat_nsfw == "off",
                                    }).unwrap_or(false);
                                    let is_screenshot_hallucination = verdict.severity == "delete_only"
                                        && (reason_low.contains("скриншот")
                                            || reason_low.contains("переписк")
                                            || reason_low.contains("звонок")
                                            || reason_low.contains("call")
                                            || reason_low.contains("интерфейс")
                                            || reason_low.contains("скам")
                                            || reason_low.contains("реклам"))
                                        && !["порн", "генитал", "обнаж", "интим", "расчлен", "кров", "суицид"].iter().any(|k| reason_low.contains(k));
                                    // 18+ Vision: активным/доверенным пользователям
                                    // нельзя давать порог 0.98 на порнографию — иначе
                                    // один кадр из альбома удаляется, а остальные нет.
                                    let adult_visual = verdict.severity == "delete_only"
                                        && [
                                            "порн", "18+", "секс", "эрот", "интим", "нюд",
                                            "наг", "обнаж", "гола", "голый", "полов", "оральн",
                                            "минет", "груд", "ягод", "непристой", "откровен",
                                            "пошл", "взросл", "разврат",
                                        ]
                                        .iter()
                                        .any(|k| reason_low.contains(k));
                                    let min_vis_conf = if crate::child_safety::is_csam_severity(&verdict.severity) {
                                        0.55
                                    } else if adult_visual {
                                        0.82
                                    } else if is_trusted_vis || trust_vis >= 85 {
                                        0.98
                                    } else if is_severe_ai_verdict(&verdict.severity) {
                                        0.97
                                    } else {
                                        0.90
                                    };
                                    if crate::child_safety::is_csam_severity(&verdict.severity) {
                                        if verdict.violation && verdict.confidence >= 0.55 {
                                            if let Some(uid) = from_uid {
                                                crate::child_safety::request_confirmation(
                                                    &bot_c,
                                                    &db_c,
                                                    log_cid_c,
                                                    cid.0,
                                                    &chat_title_c,
                                                    msg_id.0,
                                                    uid.0,
                                                    &sender_str,
                                                    "APEX VISION",
                                                    &log_content_c,
                                                    &verdict.reason,
                                                    verdict.confidence,
                                                )
                                                .await;
                                            }
                                        }
                                        return;
                                    }
                                    if verdict.violation && !cat_off && !is_screenshot_hallucination && verdict.confidence >= min_vis_conf {
                                        // Один плохой кадр = удаляем весь альбом.
                                        // Это также закрывает случай, когда остальные кадры
                                        // ИИ оценил как безопасные по отдельности.
                                        let album_ids = if let Some((album_chat, album_group)) = album_key_c.as_ref() {
                                            let (first, ids) = mark_vision_album_violation(
                                                *album_chat,
                                                album_group,
                                                msg_id.0,
                                            );
                                            if !first {
                                                // Альбом уже обработан другим кадром.
                                                let _ = bot_c.delete_message(cid, msg_id).await;
                                                return;
                                            }
                                            ids
                                        } else {
                                            vec![msg_id.0]
                                        };
                                        db_c.inc_vision_blocked().await;
                                        for id in album_ids {
                                            let _ = bot_c
                                                .delete_message(cid, teloxide::types::MessageId(id))
                                                .await;
                                        }

                                        let mut mute_applied = false;
                                        let mut action_taken_str = "Удаление медиафайла".to_string();

                                        if !is_owner_sender && !is_shield_user {
                                            if let Some(uid) = from_uid {
                                                if action_policy == "ban" {
                                                    let _ = bot_c.ban_chat_member(cid, uid).await;
                                                    action_taken_str = "Удаление медиа + Бан".to_string();
                                                } else if action_policy == "mute_2m" || is_severe_ai_verdict(&verdict.severity) {
                                                    let until_ts = chrono::Utc::now().timestamp() + 120;
                                                    if let Some(until_dt) = chrono::DateTime::from_timestamp(until_ts, 0) {
                                                        let _ = bot_c.restrict_chat_member(cid, uid, teloxide::types::ChatPermissions::empty())
                                                            .until_date(until_dt).await;
                                                        db_c.record_mute(cid.0, uid.0, &from_name_c, until_ts).await;
                                                        mute_applied = true;
                                                        action_taken_str = "Удаление медиа + Мут 2 минуты".to_string();
                                                    }
                                                }
                                            }
                                        }

                                        let sanction_text = if is_owner_sender || is_shield_user {
                                            "🔒 <i>(Тестовое нарушение удалено без применения санкций к Создателю/Администрации)</i>"
                                        } else if mute_applied {
                                            "⏳ <b>Применена санкция безопасности (Мут 2м).</b>"
                                        } else {
                                            "🛡️ <b>Медиафайл удалён по правилам чата.</b>"
                                        };

                                        let warn = format!(
                                            "🚫 <b>Медиа-файл ({}) удален нейросетью Apex Vision.</b>\n\
                                            👤 <b>Отправитель:</b> {}\n\
                                            ⚠️ <b>Причина:</b> {}\n\
                                            {}",
                                            desc, sender_str, html_escape(&verdict.reason), sanction_text
                                        );
                                        if let Ok(sent_warn) = bot_c.send_message_auto(cid, warn).parse_mode(teloxide::types::ParseMode::Html).await {
                                            let bot_del = bot_c.clone();
                                            let mid = sent_warn.id;
                                            tokio::spawn(async move {
                                                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                                                let _ = bot_del.delete_message(cid, mid).await;
                                            });
                                        }

                                        logger::log_ai_detection(
                                            &bot_c,
                                            log_cid_c,
                                            logger::AiLogEntry {
                                                chat_id: cid.0,
                                                chat_title: &chat_title_c,
                                                source_kind: "APEX VISION",
                                                severity: &verdict.severity,
                                                user_id: from_uid.map(|u| u.0).unwrap_or(0),
                                                user_html: &sender_str,
                                                message_text: &log_content_c,
                                                reason: &verdict.reason,
                                                confidence: verdict.confidence,
                                                action_taken: &action_taken_str,
                                                mute_applied,
                                            },
                                        )
                                        .await;
                                    }
                                }
                                Err(e) => {
                                    if e.contains("tokens per day") || e.contains("TPD") {
                                        record_vision_rate_limit(300);
                                    } else if e.contains("rate_limit_exceeded") || e.contains("429") {
                                        record_vision_rate_limit(90);
                                    }
                                    log_to_channel(&bot_c, &format!("❌ Apex Vision scan failed: {}", e)).await;
                                    log::error!("Apex Vision scan failed: {}", e);
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    // 1. Channel Impersonation Protection (disabled during Purge)
    if chat.anti_channel && !is_purge {
        if msg.is_automatic_forward() {
            // Linked discussion channel post from connected channel - always allow!
        } else if let Some(sender_chat) = msg.sender_chat.as_ref() {
            if sender_chat.id.0 != chat_id {
                let sc_username = sender_chat.username();
                let sc_title = sender_chat.title();
                let is_whitelisted = db.is_channel_whitelisted(sender_chat.id.0, sc_username, sc_title).await;
                if !is_whitelisted {
                    let is_admin_channel = match bot.get_chat_administrators(msg.chat.id).await {
                        Ok(admins) => admins.iter().any(|a| a.user.id.0 as i64 == sender_chat.id.0),
                        Err(_) => false,
                    };

                    if !is_admin_channel {
                        if let Err(e) = bot.delete_message(msg.chat.id, msg.id).await {
                            log::warn!(
                                "Anti-channel delete_message failed for chat {} msg {}: {}",
                                msg.chat.id.0,
                                msg.id.0,
                                e
                            );
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            if let Err(e2) = bot.delete_message(msg.chat.id, msg.id).await {
                                log::error!(
                                    "Anti-channel delete_message retry failed for chat {} msg {}: {}",
                                    msg.chat.id.0,
                                    msg.id.0,
                                    e2
                                );
                            }
                        }
                        let warn = "⛔ <b>Отправка сообщений от лица сторонних каналов запрещена!</b> Пишите от своего личного профиля или доверенного канала.";
                        if let Ok(sent) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await {
                            let bot_c = bot.clone();
                            let cid = msg.chat.id;
                            let mid = sent.id;
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(10)).await;
                                let _ = bot_c.delete_message(cid, mid).await;
                            });
                        }
                        return Ok(());
                    }
                }
            }
        }
    }

    // 2. Service Messages Handling & Name Scanning on Join & Bot Welcome
    if let Some(new_members) = msg.new_chat_members() {
        let me_id = bot.get_me().await.map(|m| m.id).ok();
        let is_bot_added = new_members.iter().any(|u| Some(u.id) == me_id);

        if is_bot_added {
            let mut is_full_admin = false;
            let mut admin_tags = Vec::new();

            if let Ok(admins) = bot.get_chat_administrators(msg.chat.id).await {
                for a in &admins {
                    db.record_user(a.user.id.0, a.user.username.as_deref()).await;
                    if Some(a.user.id) == me_id {
                        is_full_admin = true;
                    } else if !a.user.is_bot {
                        if let Some(un) = &a.user.username {
                            admin_tags.push(format!("@{}", un));
                        } else {
                            admin_tags.push(format!("<a href=\"tg://user?id={}\">{}</a>", a.user.id.0, html_escape(&a.user.first_name)));
                        }
                    }
                }
            }

            let greeting = format!(
                "👋 <b>Апекс на связи в «{}»!</b> 🛡️\n\
                Слежу за порядком, кручу музыку в войсе и защищаю чат 24/7.",
                html_escape(&chat_title)
            );

            let kb = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback("🔐 Панель управления", format!("admin_login_{}", chat_id)),
                InlineKeyboardButton::callback("📖 Меню чата", format!("open_user_menu_{}", chat_id)),
            ]]);

            let _ = bot.send_message_auto(msg.chat.id, greeting)
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .await;

            if !is_full_admin && !admin_tags.is_empty() {
                let tags = admin_tags.join(" ");
                let admin_notice = format!(
                    "⚠️ <b>Внимание администрации чата:</b> {}\n\
                    Для полноценной защиты чата, музыки и работы фильтров выдайте боту права <b>Администратора</b> (Удаление сообщений и Блокировка участников).",
                    tags
                );
                let _ = bot.send_message_auto(msg.chat.id, admin_notice)
                    .parse_mode(ParseMode::Html)
                    .await;
            }

            return Ok(());
        }

        for user in new_members {
            db.record_user(user.id.0, user.username.as_deref()).await;
            let user_str = format_user(&user);

            // Anti-Raid check
            if chat.anti_raid && !is_purge {
                let _ = bot.ban_chat_member(msg.chat.id, user.id).await;
                let log_cid = db.get_log_channel(cfg.log_channel_id).await;
                logger::log_antiraid_event(
                    &bot,
                    log_cid,
                    chat_id,
                    &chat_title,
                    user.id.0,
                    &user_str,
                    "Исключен и заблокирован (Режим Антирейда)",
                )
                .await;
                continue;
            }

            // Name Scanner check on join
            if chat.name_scan && !is_purge {
                let full_name = format!("{} {}", user.first_name, user.last_name.as_deref().unwrap_or(""));
                let lower_name = full_name.to_lowercase();
                if lower_name.contains("t.me/")
                    || lower_name.contains("http")
                    || lower_name.contains("крипт")
                    || lower_name.contains("заработ")
                    || lower_name.contains("ставки")
                    || lower_name.contains("18+")
                {
                    let until_dt = DateTime::from_timestamp(Utc::now().timestamp() + 600, 0);
                    let mut req = bot.restrict_chat_member(msg.chat.id, user.id, ChatPermissions::empty());
                    if let Some(dt) = until_dt {
                        req = req.until_date(dt);
                    }
                    let _ = req.await;

                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        format!("🚨 <b>Обнаружена реклама в имени:</b> {}\n⏳ Выдан мут на 10 минут (до выяснений).", user_str),
                    ).parse_mode(ParseMode::Html).await;
                    continue;
                }
            }

            // Community Rules (Terms of Chat Card)
            let welcome_card = format!(
                "👋 <b>Добро пожаловать в «{}», {}!</b>\n\n\
                Перед началом общения обязательно ознакомьтесь с <a href=\"https://graph.org/Pravila-soobshchestva-09-02\">Правилами сообщества</a> 📜\n\
                Нажмите кнопку ниже, чтобы подтвердить согласие и разблокировать отправку медиа, стикеров и ссылок.",
                html_escape(&chat_title),
                user_str
            );

            let rules_kb = InlineKeyboardMarkup::new(vec![
                vec![
                    InlineKeyboardButton::callback("🤝 Принимаю правила чата", format!("accept_rules_{}_{}", user.id.0, chat_id)),
                ],
                vec![
                    InlineKeyboardButton::url("📖 Читать правила", "https://graph.org/Pravila-soobshchestva-09-02".parse().unwrap()),
                ],
            ]);

            if let Ok(sent_card) = bot.send_message_auto(msg.chat.id, welcome_card)
                .parse_mode(ParseMode::Html)
                .reply_markup(rules_kb)
                .disable_notification(true)
                .await
            {
                db.record_user_join(chat_id, user.id.0, sent_card.id.0).await;
            }
        }

        if chat.auto_delete_service && !is_purge {
            let _ = bot.delete_message(msg.chat.id, msg.id).await;
        }
        return Ok(());
    }

    if msg.left_chat_member().is_some() && chat.auto_delete_service && !is_purge {
        let _ = bot.delete_message(msg.chat.id, msg.id).await;
        return Ok(());
    }

    if msg.pinned_message().is_some() && chat.auto_delete_service && !is_purge {
        let _ = bot.delete_message(msg.chat.id, msg.id).await;
        return Ok(());
    }

    let is_sender_channel_whitelisted = if let Some(sc) = msg.sender_chat.as_ref() {
        db.sync_whitelisted_channel_meta(sc.id.0, sc.username(), sc.title()).await;
        db.is_channel_whitelisted(sc.id.0, sc.username(), sc.title()).await
    } else {
        false
    };
    if let Some(reply) = msg.reply_to_message() {
        if let Some(sc) = reply.sender_chat.as_ref() {
            db.sync_whitelisted_channel_meta(sc.id.0, sc.username(), sc.title()).await;
        }
        if let Some(fwd) = reply.forward_from_chat() {
            db.sync_whitelisted_channel_meta(fwd.id.0, fwd.username(), fwd.title()).await;
        }
    }
    if let Some(fwd) = msg.forward_from_chat() {
        db.sync_whitelisted_channel_meta(fwd.id.0, fwd.username(), fwd.title()).await;
    }

    let msg_meta = extract_message_meta(&msg);
    let combined_whitelist_probe = if msg_meta.urls.is_empty() {
        raw_text.to_string()
    } else {
        format!("{} {}", raw_text, msg_meta.urls.join(" "))
    };
    let is_text_whitelisted_channel = db.text_contains_whitelisted_channel(&combined_whitelist_probe).await;

    let is_shield = is_sender_channel_whitelisted || if let Some(user) = msg.from.as_ref() {
        db.is_shield_user(user.id.0).await
    } else {
        false
    };

    // Record message in Raid Rollback ring buffer
    if let Some(u) = msg.from.as_ref() {
        record_recent_chat_msg(chat_id, msg.id.0, u.id.0);
    }

    // Global Cross-Ban enforcement across the entire chat network
    if let Some(user) = msg.from.as_ref() {
        if !is_shield && !is_owner_check(user.id.0, &cfg, &db).await && db.is_global_banned(user.id.0).await {
            let _ = bot.delete_message(msg.chat.id, msg.id).await;
            let _ = bot.ban_chat_member(msg.chat.id, user.id).await;
            return Ok(());
        }
    }

    // Strict Chat Lockdown ("Тихий час"): only admins & Shield can write while enabled
    if chat.lockdown && !is_purge {
        if let Some(user) = msg.from.as_ref() {
            if !is_shield && !is_self_bot_user(user, &cfg.teloxide_token) && !is_owner_check(user.id.0, &cfg, &db).await && !db.is_authorized(user.id.0).await {
                let is_tg_adm = bot.get_chat_administrators(msg.chat.id).await.map(|a| a.iter().any(|m| m.user.id == user.id)).unwrap_or(false);
                if !is_tg_adm {
                    let _ = bot.delete_message(msg.chat.id, msg.id).await;
                    return Ok(());
                }
            }
        }
    }

    // Freezing reaction for snowball-hit users
    if let Some(user) = msg.from.as_ref() {
        if db.is_snow_frozen(chat_id, user.id.0).await {
            let http_c = http_client.clone();
            let token = cfg.teloxide_token.clone();
            let mid = msg.id.0;
            tokio::spawn(async move {
                apply_snow_reaction(&http_c, &token, chat_id, mid).await;
            });
        }
    }

    // Community Rules Gatekeeper check
    if !is_shield && !is_purge {
        if let Some(user) = msg.from.as_ref() {
            let user_id = user.id.0;
            let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, user_id, chat_id).await;
            let is_ad_whitelisted = db.is_ad_whitelisted(user_id).await;
            let is_trusted_user = db.is_trusted_user(user_id).await;
            if !user.is_bot && !is_adm && !is_ad_whitelisted && !is_trusted_user && !db.has_accepted_rules(chat_id, user_id).await {
                let has_media = msg.photo().is_some()
                    || msg.video().is_some()
                    || msg.video_note().is_some()
                    || msg.voice().is_some()
                    || msg.animation().is_some()
                    || msg.sticker().is_some()
                    || msg.document().is_some()
                    || msg.audio().is_some();

                let has_links = !is_text_whitelisted_channel
                    && (msg_meta.has_hidden_text_link
                        || msg_meta.has_url_button
                        || !msg_meta.urls.is_empty()
                        || raw_text.contains("http://")
                        || raw_text.contains("https://")
                        || raw_text.contains("t.me/")
                        || raw_text.contains('@'));

                if has_media || has_links {
                    let _ = bot.delete_message(msg.chat.id, msg.id).await;
                    let user_str = format_user(user);
                    let warn = format!(
                        "⚠️ <b>Внимание, {}!</b>\nОтправка медиа, стикеров и ссылок ограничена, пока вы не нажмете кнопку «🤝 Принимаю правила чата» ниже или в приветственном сообщении.\n<i>(Текстовые сообщения разрешены)</i>",
                        user_str
                    );
                    let warn_rules_kb = InlineKeyboardMarkup::new(vec![
                        vec![
                            InlineKeyboardButton::callback("🤝 Принимаю правила чата", format!("accept_rules_{}_{}", user.id.0, chat_id)),
                        ],
                        vec![
                            InlineKeyboardButton::url("📖 Читать правила", "https://graph.org/Pravila-soobshchestva-09-02".parse().unwrap()),
                        ],
                    ]);
                    if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warn)
                        .reply_markup(warn_rules_kb)
                        .parse_mode(ParseMode::Html)
                        .disable_notification(true)
                        .await
                    {
                        let bot_c = bot.clone();
                        let cid = msg.chat.id;
                        let mid = sent_warn.id;
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(25)).await;
                            let _ = bot_c.delete_message(cid, mid).await;
                        });
                    }
                    return Ok(());
                }
            }
        }
    }

    // Admin Quarantine Check
    if !is_shield && db.is_admin_quarantine_active(chat_id).await {
        if let Some(user) = msg.from.as_ref() {
            let is_adm = match bot.get_chat_administrators(msg.chat.id).await {
                Ok(admins) => admins.iter().any(|a| a.user.id == user.id),
                Err(_) => false,
            };
            if is_adm {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let warn = "🤐 <i>Включен админский карантин. Обсуждения модерации перенесены в ЛС.</i>";
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
                return Ok(());
            }
        }
    }

    // 3. Glass Mode (Troll / Roast)
    if let Some(user) = msg.from.as_ref() {
        if !is_shield && db.is_glass_active(user.id.0).await {
            let roast = games::get_random_roast();
            if let Ok(sent_roast) = bot.send_message_auto(msg.chat.id, format!("🪞 {}", roast)).await {
                let bot_c = bot.clone();
                let cid = msg.chat.id;
                let mid = sent_roast.id;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(8)).await;
                    let _ = bot_c.delete_message(cid, mid).await;
                });
            }
        }
    }

    // 3.1. Voice Ban & Sticker Ban Checks
    if let Some(user) = msg.from.as_ref() {
        if !is_shield {
            if (msg.voice().is_some() || msg.video_note().is_some()) && db.is_voice_ban_active(user.id.0).await {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let user_str = format_user(user);
                let warn = format!("🤐 <i>Голосовые и видеокружки для {} временно заблокированы.</i>", user_str);
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
                return Ok(());
            }

            if (msg.sticker().is_some() || msg.animation().is_some()) && db.is_sticker_ban_active(user.id.0).await {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let user_str = format_user(user);
                let warn = format!("🚫 <i>Стикеры и GIF для {} временно отключены.</i>", user_str);
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
                return Ok(());
            }
        }
    }

    // 3.2. Clown Mode (Клоун чата) check
    if let Some(user) = msg.from.as_ref() {
        let is_unclown_cmd = raw_text.starts_with("/unclown")
            || raw_text.starts_with("/снятьклоуна")
            || raw_text.starts_with("снятьклоуна")
            || raw_text.starts_with("снять_клоуна")
            || raw_text.starts_with("апекс снятьклоуна")
            || raw_text.starts_with("апекс снять_клоуна")
            || raw_text.starts_with("apex unclown");

        if !is_shield && !raw_text.is_empty() && !is_unclown_cmd && db.is_clown_mode_active(user.id.0).await {
            let _ = bot.delete_message(msg.chat.id, msg.id).await;
            let user_str = format_user(user);
            let formatted = format!(
                "🤡 <b>{}:</b> <i>«{}»</i> <i>(🤡 я клоун чата)</i>",
                user_str,
                html_escape(raw_text)
            );
            let _ = bot.send_message_auto(msg.chat.id, formatted).parse_mode(ParseMode::Html).disable_notification(true).await;
            return Ok(());
        }
    }

    // 3.3. Polite Mode (Дворянская вежливость) check
    if let Some(user) = msg.from.as_ref() {
        let is_unpolite_cmd = raw_text.starts_with("/unpolite")
            || raw_text.starts_with("/снятьвежливость")
            || raw_text.starts_with("снятьвежливость")
            || raw_text.starts_with("снятьдворянина")
            || raw_text.starts_with("снять_вежливость")
            || raw_text.starts_with("апекс снятьвежливость")
            || raw_text.starts_with("апекс снять_вежливость")
            || raw_text.starts_with("apex unpolite");

        if !is_shield && !raw_text.is_empty() && !is_unpolite_cmd && db.is_polite_mode_active(user.id.0).await {
            let _ = bot.delete_message(msg.chat.id, msg.id).await;
            let user_str = format_user(user);
            let polite_text = match groq::rewrite_in_polite_style(&http_client, &cfg.groq_api_key, raw_text).await {
                Ok(t) => t,
                Err(_) => format!("Милостивый государь, соизволю покорнейше молвить: {}", raw_text),
            };
            let formatted = format!(
                "🎩 <b>[ДВОРЯНСКИЙ СТИЛЬ | {}]:</b>\n<i>«{}»</i>",
                user_str,
                html_escape(&polite_text)
            );
            let _ = bot.send_message_auto(msg.chat.id, formatted).parse_mode(ParseMode::Html).disable_notification(true).await;
            return Ok(());
        }
    }

    // 4. Voice & Video Note AI Inspection (Whisper Large V3 + TL;DR Summary)
    let is_voice = msg.voice().is_some();
    let is_video_note = msg.video_note().is_some();
    if chat.voice_scan && !is_shield && (is_voice || is_video_note) && !is_purge {
        if let Some(user) = msg.from.as_ref() {
            let is_bot_admin = db.is_authorized(user.id.0).await;
            if !user.is_bot {
                let file_id = if let Some(v) = msg.voice() {
                    v.file.id.clone()
                } else if let Some(vn) = msg.video_note() {
                    vn.file.id.clone()
                } else {
                    String::new()
                };

                let file_unique_id = if let Some(v) = msg.voice() {
                    v.file.unique_id.clone()
                } else if let Some(vn) = msg.video_note() {
                    vn.file.unique_id.clone()
                } else {
                    msg.id.0.to_string()
                };

                if !file_id.is_empty() {
                    if let Ok(file) = bot.get_file(file_id).await {
                        let dl_url = format!("https://api.telegram.org/file/bot{}/{}", cfg.teloxide_token, file.path);
                        if let Ok(resp) = http_client.get(dl_url).send().await {
                            if let Ok(bytes) = resp.bytes().await {
                                let filename = if is_voice { "voice.ogg" } else { "video_note.mp4" };
                                if let Ok(transcript) = groq::transcribe_audio(&http_client, &cfg.groq_api_key, bytes.to_vec(), filename).await {
                                    db.inc_stat_voice(chat_id).await;
                                    if !transcript.trim().is_empty() {
                                        let check_text = if chat.deobfuscate { normalize_text(&transcript) } else { transcript.clone() };
                                        let ai_prov = db.get_ai_provider().await;
                                        let local_mdl = db.get_local_ai_model().await;
                                        let reply_quote = msg.reply_to_message().and_then(|r| r.text().or_else(|| r.caption()));
                                        let mut voice_ctx = get_chat_context(chat_id, reply_quote);
                                        voice_ctx.push(format!("Отправитель голосового: {}", format_user(user)));
                                        let feedback_ex = db.get_ai_feedback_examples().await;
                                        let voice_opts = groq::AiInspectOptions {
                                            provider: &ai_prov,
                                            local_model: &local_mdl,
                                            sensitivity: chat.ai_sensitivity,
                                            chat_context: &voice_ctx,
                                            custom_rules: &chat.custom_ai_rules,
                                            whitelist_words: &chat.custom_ai_whitelist_words,
                                            feedback_examples: &feedback_ex,
                                            double_judge: chat.ai_double_judge,
                                            cat_drugs: &chat.ai_cat_drugs,
                                            cat_nazism: &chat.ai_cat_nazism,
                                            cat_ads: &chat.ai_cat_ads,
                                            cat_nsfw: &chat.ai_cat_nsfw,
                                        };
                                        if let Ok(mut verdict) = groq::inspect_voice_transcript_with_options(
                                            &http_client,
                                            &cfg.groq_api_key,
                                            &check_text,
                                            &voice_opts,
                                        ).await {
                                            promote_child_safety_verdict(&mut verdict, &check_text);
                                            let enough_confidence = if crate::child_safety::is_csam_severity(&verdict.severity) {
                                                verdict.confidence >= 0.55
                                            } else {
                                                verdict.confidence
                                                    >= groq::category_threshold(&verdict.severity, chat.ai_sensitivity)
                                            };
                                            let voice_meta = ExtractedMessageMeta::default();
                                            let voice_allowed = evaluate_ai_verdict_with_chat_tuning(
                                                &verdict,
                                                &check_text,
                                                &voice_meta,
                                                false,
                                                false,
                                                chat.ai_sensitivity,
                                                &chat,
                                            );
                                            if verdict.violation
                                                && enough_confidence
                                                && !is_bot_admin
                                                && voice_allowed
                                            {
                                                let media_noun = if is_video_note { "Видео-кружочек" } else { "Голосовое сообщение" };
                                                execute_ai_verdict_action(
                                                    &bot,
                                                    &db,
                                                    &cfg,
                                                    chat_id,
                                                    &chat_title,
                                                    msg.id,
                                                    user,
                                                    "ВОЙС / КРУЖОК (WHISPER)",
                                                    media_noun,
                                                    &transcript,
                                                    &verdict,
                                                )
                                                .await;
                                                return Ok(());
                                            } else {
                                                // Save transcript and add friendly summary/transcribe button
                                                db.save_voice_transcript(file_unique_id.clone(), transcript.clone()).await;
                                                let duration = msg.voice().map(|v| v.duration.seconds()).or_else(|| msg.video_note().map(|vn| vn.duration.seconds())).unwrap_or(0);
                                                if duration >= 15 {
                                                    let kb = InlineKeyboardMarkup::new(vec![vec![
                                                        InlineKeyboardButton::callback("📝 В двух словах", format!("voice_tldr_{}", file_unique_id)),
                                                        InlineKeyboardButton::callback("📜 Весь текст", format!("voice_full_{}", file_unique_id)),
                                                    ]]);
                                                    let note_type = if is_video_note { "кружок" } else { "войс" };
                                                    let prompt = format!("🎧 <i>Кому лень слушать этот {} ({} сек) — могу пересказать:</i>", note_type, duration);
                                                    if let Ok(sent_prompt) = bot.send_message_auto(msg.chat.id, prompt)
                                                        .reply_markup(kb)
                                                        .parse_mode(ParseMode::Html)
                                                        .await
                                                    {
                                                        let bot_c = bot.clone();
                                                        let cid = msg.chat.id;
                                                        let mid = sent_prompt.id;
                                                        tokio::spawn(async move {
                                                            tokio::time::sleep(Duration::from_secs(120)).await;
                                                            let _ = bot_c.delete_message(cid, mid).await;
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 5. Command Processing
    if let Some(cmd) = parse_apex_command(raw_text) {
        if let Some(from_user) = msg.from.as_ref() {
            // Auto clean user command call if enabled
            if chat.auto_clean_commands {
                let bot_c = bot.clone();
                let cid = msg.chat.id;
                let mid = msg.id;
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    let _ = bot_c.delete_message(cid, mid).await;
                });
            }
            // Help Center
            if matches!(cmd.action, ActionType::Help) {
                handle_help_command(&bot, &msg, &db, &cfg).await?;
                return Ok(());
            }

            // Admin Panel / Settings
            if matches!(cmd.action, ActionType::AdminPanel) {
                handle_group_help_or_start(&bot, &msg, &db, &cfg).await?;
                return Ok(());
            }

            if matches!(cmd.action, ActionType::Start) {
                handle_start_command(&bot, &msg, &db, &cfg).await?;
                return Ok(());
            }

            // General / Entertainment commands available for everyone
            match &cmd.action {
                ActionType::Shop => {
                    handle_shop_cmd(&bot, &msg, &db).await?;
                    return Ok(());
                }
                ActionType::SnowShop => {
                    let _ = crate::snowshop::send_shop_panel(&bot, &db, chat_id, from_user.id.0).await;
                    return Ok(());
                }
                ActionType::Advent => {
                    let _ = crate::advent::send_panel(&bot, &db, chat_id, from_user.id.0).await;
                    return Ok(());
                }
                ActionType::Translate => {
                    crate::translator::handle_command(&bot, &msg, &db, &cfg, &http_client).await?;
                    return Ok(());
                }
                ActionType::Idea => {
                    crate::ideas::send_group_redirect(&bot, &msg).await?;
                    return Ok(());
                }
                ActionType::ImmunityCheck => {
                    handle_immunity_check_cmd(&bot, &msg, &db, from_user, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::ImmunitySet { duration_secs } => {
                    handle_immunity_set_cmd(&bot, &msg, &db, &cfg, from_user, cmd.target_username.clone(), cmd.target_id, *duration_secs).await?;
                    return Ok(());
                }
                ActionType::ImmunityRemove => {
                    handle_immunity_remove_cmd(&bot, &msg, &db, &cfg, from_user, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::OnlineAdmins => {
                    handle_online_admins_cmd(&bot, &msg, &db, &cfg).await?;
                    return Ok(());
                }
                ActionType::Report { reason } => {
                    handle_report_command(&bot, &msg, &db, &cfg, from_user, reason.clone()).await?;
                    return Ok(());
                }
                ActionType::Game { sub } => {
                    games::handle_game_cmd(&bot, &msg, &db, sub.clone()).await?;
                    return Ok(());
                }
                ActionType::War => {
                    games::handle_war_cmd(&bot, &msg, &db, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::Marry => {
                    games::handle_marry_cmd(&bot, &msg, &db, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::Divorce => {
                    games::handle_divorce_cmd(&bot, &msg, &db).await?;
                    return Ok(());
                }
                ActionType::Glass => {
                    games::handle_glass_cmd(&bot, &msg, &db, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::Tree => {
                    handle_tree_command(&bot, &msg, &db, from_user.id.0).await?;
                    return Ok(());
                }
                ActionType::Cookie => {
                    handle_cookie_command(&bot, &msg, &db, &cfg, &http_client, from_user).await?;
                    return Ok(());
                }
                ActionType::Santa => {
                    handle_santa_command(&bot, &msg, &db, from_user).await?;
                    return Ok(());
                }
                ActionType::MusicTrack { query } => {
                    handle_music_track_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, &query).await?;
                    return Ok(());
                }
                ActionType::MusicVideo { query } => {
                    handle_music_video_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, &query, "video").await?;
                    return Ok(());
                }
                ActionType::MusicMovie { query } => {
                    handle_music_video_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, &query, "movie").await?;
                    return Ok(());
                }
                ActionType::MusicSerial { query } => {
                    handle_music_video_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, &query, "serial").await?;
                    return Ok(());
                }
                ActionType::MusicToggle8D => {
                    handle_music_8d_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id).await?;
                    return Ok(());
                }
                ActionType::MusicQueue => {
                    handle_music_queue_command(&bot, &msg, &http_client, chat_id).await?;
                    return Ok(());
                }
                ActionType::MusicSkip => {
                    handle_music_skip_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id).await?;
                    return Ok(());
                }
                ActionType::Sfx { name } => {
                    handle_sfx_command(&bot, &msg, &http_client, chat_id, &name).await?;
                    return Ok(());
                }
                ActionType::Radio { station } => {
                    handle_radio_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, station).await?;
                    return Ok(());
                }
                ActionType::VoteMute => {
                    handle_votemute_command(&bot, &msg, &db, from_user, chat_id, cmd.target_username.clone(), cmd.target_id).await?;
                    return Ok(());
                }
                ActionType::Quote => {
                    handle_quote_command(&bot, &msg, &db, from_user, chat_id).await?;
                    return Ok(());
                }
                ActionType::RandomQuote => {
                    handle_random_quote_command(&bot, &msg, &db, chat_id).await?;
                    return Ok(());
                }
                ActionType::Bonus => {
                    handle_bonus_command(&bot, &msg, &db, from_user).await?;
                    return Ok(());
                }
                ActionType::Balance => {
                    handle_balance_command(&bot, &msg, &db, from_user).await?;
                    return Ok(());
                }
                ActionType::Casino { bet } => {
                    handle_casino_command(&bot, &msg, &db, from_user, *bet).await?;
                    return Ok(());
                }
                ActionType::CasinoLobby => {
                    let _ = bot.delete_message(msg.chat.id, msg.id).await;
                    crate::casino::open_lobby(&bot, &db, chat_id, from_user.id.0).await?;
                    return Ok(());
                }
                ActionType::Transfer { amount } => {
                    handle_transfer_command(&bot, &msg, &db, from_user, cmd.target_username.clone(), cmd.target_id, *amount).await?;
                    return Ok(());
                }
                ActionType::SetLogChannel { channel_id } => {
                    handle_setlog_command(&bot, &msg, &db, &cfg, from_user, *channel_id).await?;
                    return Ok(());
                }
                ActionType::Kino { query } => {
                    handle_kino_command(&bot, &msg, &db, &cfg, &http_client, from_user, chat_id, &query).await?;
                    return Ok(());
                }
                ActionType::MarkSpam => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда <code>/spam</code> доступна только администрации чата.").parse_mode(ParseMode::Html).await;
                        return Ok(());
                    }
                    if let Some(reply) = msg.reply_to_message() {
                        let spam_text = reply.text().or_else(|| reply.caption()).unwrap_or("").trim().to_string();
                        let _ = bot.delete_message(msg.chat.id, reply.id).await;
                        let _ = bot.delete_message(msg.chat.id, msg.id).await;
                        if !spam_text.is_empty() {
                            db.add_ai_feedback_example(
                                spam_text.clone(),
                                true,
                                "Пропущенный спам/нарушение (отмечено админом)".to_string(),
                            )
                            .await;
                        }
                        if let Ok(sent) = bot
                            .send_message_auto(
                                msg.chat.id,
                                "🎯 <b>Сообщение удалено и добавлено в обучение ИИ как пример нарушения!</b>",
                            )
                            .parse_mode(ParseMode::Html)
                            .await
                        {
                            let bot_c = bot.clone();
                            let cid = msg.chat.id;
                            let mid = sent.id;
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(6)).await;
                                let _ = bot_c.delete_message(cid, mid).await;
                            });
                        }
                    } else {
                        let _ = bot
                            .send_message_auto(
                                msg.chat.id,
                                "ℹ️ Ответьте (Reply) на пропущенное спам-сообщение командой <code>/spam</code> или <code>апекс спам</code>, чтобы удалить его и обучить нейросеть.",
                            )
                            .parse_mode(ParseMode::Html)
                            .await;
                    }
                    return Ok(());
                }
                ActionType::TrustUser => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда <code>/trust</code> доступна только администрации чата.").parse_mode(ParseMode::Html).await;
                        return Ok(());
                    }
                    let target_uid_opt = if let Some(uid) = cmd.target_id {
                        Some(uid)
                    } else if let Some(un) = cmd.target_username.as_deref() {
                        db.get_user_id_by_username(un).await
                    } else if let Some(reply) = msg.reply_to_message() {
                        reply.from.as_ref().map(|u| {
                            (u.id.0, u.username.clone(), u.first_name.clone())
                        }).map(|(id, un, fnm)| {
                            let db_r = db.clone();
                            tokio::spawn(async move {
                                db_r.record_user_activity(id, un.as_deref(), &fnm).await;
                            });
                            id
                        })
                    } else {
                        None
                    };
                    if let Some(tid) = target_uid_opt {
                        db.trust_user(tid).await;
                        let (uname, fname) = db.get_user_display_info(tid).await;
                        let disp = uname.as_deref().map(|u| format!("@{}", u)).unwrap_or(fname);
                        let card = format!(
                            "🟢 <b>APEX · ДОВЕРЕННЫЙ УЧАСТНИК</b>\n\
                            ━━━━━━━━━━━━━━━\n\
                            <blockquote>👤 <b>{}</b> (<code>{}</code>) получил зелёный коридор!\n\
                            • Лояльный порог контекстного ИИ-фильтра.\n\
                            • Разрешены безвредные ссылки (YouTube, TikTok, Steam, Twitch, музыка).\n\
                            • Наркотики, нацизм, докс и коммерческий скам по-прежнему блокируются.</blockquote>",
                            html_escape(&disp),
                            tid
                        );
                        let _ = bot.send_message_auto(msg.chat.id, card).parse_mode(ParseMode::Html).disable_notification(true).await;
                    } else {
                        let _ = bot.send_message_auto(
                            msg.chat.id,
                            "ℹ️ Укажите пользователя через <code>/trust @username</code>, ID или ответом (Reply) на сообщение.",
                        ).parse_mode(ParseMode::Html).await;
                    }
                    return Ok(());
                }
                ActionType::UntrustUser => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    let target_uid_opt = if let Some(uid) = cmd.target_id {
                        Some(uid)
                    } else if let Some(un) = cmd.target_username.as_deref() {
                        db.get_user_id_by_username(un).await
                    } else if let Some(reply) = msg.reply_to_message() {
                        reply.from.as_ref().map(|u| u.id.0)
                    } else {
                        None
                    };
                    if let Some(tid) = target_uid_opt {
                        let ok = db.untrust_user(tid).await;
                        let resp = if ok {
                            format!("🔒 Статус <b>Доверенный</b> снят с <code>{}</code>.", tid)
                        } else {
                            "⚠️ Пользователь не найден в списке доверенных.".to_string()
                        };
                        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                    }
                    return Ok(());
                }
                ActionType::TrustList => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    let users = db.get_trusted_users().await;
                    let text = render_trusted_users_text(&users);
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).disable_notification(true).await;
                    return Ok(());
                }
                ActionType::WhitelistChannelAdd { input } => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }

                    // Check if replied to a channel message or forward from channel
                    let (reply_id, reply_username, reply_title) = if let Some(reply) = msg.reply_to_message() {
                        if let Some(sc) = reply.sender_chat.as_ref() {
                            (Some(sc.id.0), sc.username().map(|s| s.to_string()), sc.title().map(|s| s.to_string()))
                        } else if let Some(fwd_chat) = reply.forward_from_chat() {
                            (Some(fwd_chat.id.0), fwd_chat.username().map(|s| s.to_string()), fwd_chat.title().map(|s| s.to_string()))
                        } else {
                            (None, None, None)
                        }
                    } else {
                        (None, None, None)
                    };

                    if reply_id.is_some() || reply_username.is_some() {
                        let title = db.add_channel_whitelist_detailed(reply_id, reply_username, reply_title).await;
                        let resp = format!(
                            "📢 <b>Канал/чат «{}» успешно добавлен в белый список!</b>\n\n\
                            • Сообщения от его лица разрешены и не удаляются.\n\
                            • Упоминания и ссылки на него в чате разрешены.",
                            html_escape(&title)
                        );
                        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                        return Ok(());
                    }

                    if input.trim().is_empty() {
                        sync_all_whitelisted_channels(&bot, &db, &http_client).await;
                        let channels = db.get_whitelisted_channels_list().await;
                        let text = render_whitelist_channels_text(&channels);
                        let kb = build_whitelist_channels_keyboard(chat_id);
                        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                        return Ok(());
                    }

                    let title = add_channel_with_resolution(&bot, &db, &http_client, &input).await;
                    let resp = format!(
                        "📢 <b>Канал/чат «{}» успешно добавлен в белый список!</b>\n\n\
                        • Сообщения от его лица разрешены и не удаляются.\n\
                        • Упоминания и ссылки на него в чате разрешены.",
                        html_escape(&title)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                    return Ok(());
                }
                ActionType::WhitelistChannelDel { input } => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }

                    let target_input = if input.trim().is_empty() {
                        if let Some(reply) = msg.reply_to_message() {
                            if let Some(sc) = reply.sender_chat.as_ref() {
                                sc.username().map(|u| format!("@{}", u)).unwrap_or_else(|| sc.id.0.to_string())
                            } else if let Some(fwd_chat) = reply.forward_from_chat() {
                                fwd_chat.username().map(|u| format!("@{}", u)).unwrap_or_else(|| fwd_chat.id.0.to_string())
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        }
                    } else {
                        input.clone()
                    };

                    if target_input.is_empty() {
                        let channels = db.get_whitelisted_channels_list().await;
                        let text = render_whitelist_channels_text(&channels);
                        let kb = build_whitelist_channels_keyboard(chat_id);
                        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                        return Ok(());
                    }

                    let ok = db.remove_channel_whitelist_entry(&target_input).await;
                    let resp = if ok {
                        format!("🗑️ <b>Канал «{}» удален из белого списка.</b>", html_escape(&target_input))
                    } else {
                        "⚠️ Канал не найден в белом списке.".to_string()
                    };
                    let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                    return Ok(());
                }
                ActionType::WhitelistChannelList => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    sync_all_whitelisted_channels(&bot, &db, &http_client).await;
                    let channels = db.get_whitelisted_channels_list().await;
                    let text = render_whitelist_channels_text(&channels);
                    let kb = build_whitelist_channels_keyboard(chat_id);
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                    return Ok(());
                }
                ActionType::AdWhitelistAdd => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    let target_user_opt = if let Some(uid) = cmd.target_id {
                        Some(uid)
                    } else if let Some(un) = cmd.target_username.as_deref() {
                        db.get_user_id_by_username(un).await
                    } else if let Some(reply) = msg.reply_to_message() {
                        reply.from.as_ref().map(|u| u.id.0)
                    } else {
                        None
                    };

                    if let Some(target_uid) = target_user_opt {
                        db.add_ad_whitelist_user(target_uid).await;
                        let (uname, fname) = db.get_user_display_info(target_uid).await;
                        let name_display = uname.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| fname);
                        let resp = format!(
                            "📢 <b>Разрешение на рекламу выдано!</b>\n\n\
                            Пользователь <b>{}</b> (<code>{}</code>) добавлен в белый список рекламы.\n\
                            • Сообщения, ссылки и промо-материалы от него разрешены.\n\
                            • Фильтры спама не трогают его посты.",
                            name_display, target_uid
                        );
                        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                    } else {
                        let users = db.get_ad_whitelist_users().await;
                        let text = render_ad_whitelist_text(&users);
                        let kb = build_ad_whitelist_keyboard(chat_id);
                        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                    }
                    return Ok(());
                }
                ActionType::AdWhitelistDel => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    let target_user_opt = if let Some(uid) = cmd.target_id {
                        Some(uid)
                    } else if let Some(un) = cmd.target_username.as_deref() {
                        db.get_user_id_by_username(un).await
                    } else if let Some(reply) = msg.reply_to_message() {
                        reply.from.as_ref().map(|u| u.id.0)
                    } else {
                        None
                    };

                    if let Some(target_uid) = target_user_opt {
                        let ok = db.remove_ad_whitelist_user(target_uid).await;
                        let resp = if ok {
                            format!("🗑️ Пользователь <code>{}</code> удален из белого списка рекламы.", target_uid)
                        } else {
                            "⚠️ Пользователь не найден в белом списке рекламы.".to_string()
                        };
                        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).disable_notification(true).await;
                    } else {
                        let users = db.get_ad_whitelist_users().await;
                        let text = render_ad_whitelist_text(&users);
                        let kb = build_ad_whitelist_keyboard(chat_id);
                        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                    }
                    return Ok(());
                }
                ActionType::AdWhitelistList => {
                    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
                    if !is_adm {
                        let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                        return Ok(());
                    }
                    let users = db.get_ad_whitelist_users().await;
                    let text = render_ad_whitelist_text(&users);
                    let kb = build_ad_whitelist_keyboard(chat_id);
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).disable_notification(true).await;
                    return Ok(());
                }
                _ => {}
            }

            // Purge / Судная ночь Command
            if let ActionType::Purge { duration_secs, stop } = cmd.action {
                let is_auth = db.is_admin_authenticated(chat_id, from_user.id.0).await || is_owner_check(from_user.id.0, &cfg, &db).await;
                if !is_auth {
                    let _ = bot.send_message_auto(msg.chat.id, "🔒 <b>Команда защищена!</b> Нажмите <code>/help</code> и авторизуйтесь в панели администратора.").parse_mode(ParseMode::Html).await;
                    return Ok(());
                }

                if stop {
                    db.stop_purge(chat_id).await;
                    let _ = bot.send_message_auto(
                        msg.chat.id,
                        "🛡️ <b>Судная ночь остановлена досрочно!</b>\n\nВсе фильтры и правила чата снова в строю.",
                    ).parse_mode(ParseMode::Html).await;
                    return Ok(());
                }

                let until = Utc::now().timestamp() + duration_secs;
                db.set_purge_mode(chat_id, until).await;
                let dur_str = format_duration(duration_secs);

                let purge_msg = format!(
                    "🎃 <b>Режим «Судная ночь» активирован!</b>\n\n\
                    ⏳ <b>Длительность:</b> {}\n\
                    ⚠️ <b>Все правила и фильтры чата временно отключены!</b>\n\
                    Полная анархия. Развлекайтесь, пока действует Судная Ночь!\n\n\
                    <i>Остановить досрочно: <code>/purge stop</code></i>",
                    dur_str
                );
                let _ = bot.send_message_auto(msg.chat.id, purge_msg).parse_mode(ParseMode::Html).await;

                let bot_c = bot.clone();
                let cid = msg.chat.id;
                let db_c = db.clone();
                let d_secs = duration_secs as u64;
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(d_secs)).await;
                    if db_c.is_purge_active(cid.0).await {
                        db_c.stop_purge(cid.0).await;
                        let _ = bot_c.send_message_auto(
                            cid,
                            "🛡️ <b>Судная ночь завершена!</b>\n\nВсе правила и фильтры чата снова включены. Возвращаемся к нормальному общению!",
                        ).parse_mode(ParseMode::Html).await;
                    }
                });
                return Ok(());
            }

            // Quick Chat Clean / Очистка сообщений
            if let ActionType::Clean { count } = cmd.action {
                let is_auth = db.is_admin_authenticated(chat_id, from_user.id.0).await || is_owner_check(from_user.id.0, &cfg, &db).await;
                if !is_auth {
                    let _ = bot.send_message_auto(msg.chat.id, "🔒 <b>Команда доступна только авторизованной администрации!</b>").parse_mode(ParseMode::Html).await;
                    return Ok(());
                }

                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let mut deleted = 0;
                let start_id = msg.id.0;
                for offset in 1..=(count as i32) {
                    let target_mid = teloxide::types::MessageId(start_id - offset);
                    if bot.delete_message(msg.chat.id, target_mid).await.is_ok() {
                        deleted += 1;
                    }
                }
                let confirm = format!("🧹 <b>[ОЧИСТКА ЧАТА]</b>\nУспешно удалено сообщений: <b>{}</b>", deleted);
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, confirm).parse_mode(ParseMode::Html).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
                return Ok(());
            }

            // Anonymous Note / Анонимные записки (2 часа глобальный кулдаун)
            if let ActionType::AnonNote { text } = cmd.action {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                if text.trim().is_empty() {
                    let pm_hint = "💌 <b>[АНОНИМНЫЕ ЗАПИСКИ]</b>\n\nЧтобы отправить записку в группу анонимно, напишите:\n<code>/anon [текст вашей записки]</code>\n\n⏳ <i>В чате действует кулдаун 2 часа: после отправки одной записки следующую любой участник сможет отправить только через 2 часа!</i>";
                    let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), pm_hint).parse_mode(ParseMode::Html).await;
                    return Ok(());
                }

                match db.can_send_anon_note(chat_id).await {
                    Ok(()) => {
                        db.record_anon_note(chat_id).await;
                        let note_post = format!(
                            "💌 <b>[АНОНИМНАЯ ЗАПИСКА]</b>\n\n\
                            <i>«{}»</i>\n\n\
                            ⏳ <i>Следующая анонимная записка доступна через 2 часа.</i>",
                            html_escape(&text)
                        );
                        let _ = bot.send_message_auto(msg.chat.id, note_post).parse_mode(ParseMode::Html).await;
                    }
                    Err(remaining) => {
                        let mins = remaining / 60;
                        let secs = remaining % 60;
                        let notice = format!(
                            "⏳ <b>Почтовый ящик записок закрыт!</b>\n\n\
                            Предыдущая записка была отправлена недавно. Следующую можно отправить через: <b>{} мин. {} сек.</b>",
                            mins, secs
                        );
                        let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), notice).parse_mode(ParseMode::Html).await;
                    }
                }
                return Ok(());
            }

            // Secret Matchmaker / Тайные симпатии
            if let ActionType::Crush { target_username, target_id } = cmd.action {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
                let resolved_target_id = if let Some(tid) = target_id {
                    Some(tid)
                } else if let Some(username) = target_username.as_ref() {
                    let clean = username.trim_start_matches('@').to_lowercase();
                    db.get_user_id_by_username(&clean).await
                } else {
                    None
                };

                if let Some(tid) = resolved_target_id {
                    if tid == from_user.id.0 {
                        let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), "😅 Вы не можете указать в симпатиях самого себя!").await;
                        return Ok(());
                    }

                    let is_match = db.set_crush(from_user.id.0, tid).await;
                    if is_match {
                        let target_name = target_username.clone().unwrap_or_else(|| format!("ID {}", tid));
                        let user_name = from_user.username.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| from_user.first_name.clone());

                        let pm_user = format!(
                            "💘 <b>[ВЗАИМНАЯ СИМПАТИЯ!]</b>\n\n\
                            Поздравляем! Ваша симпатия к <b>{}</b> оказалась взаимной! 💕\n\
                            Сделайте первый шаг — напишите друг другу!",
                            target_name
                        );
                        let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), pm_user).parse_mode(ParseMode::Html).await;

                        let pm_target = format!(
                            "💘 <b>[ВЗАИМНАЯ СИМПАТИЯ!]</b>\n\n\
                            Поздравляем! Участник <b>{}</b> тоже ответил вам взаимностью! 💕\n\
                            Сделайте первый шаг — напишите друг другу!",
                            user_name
                        );
                        let _ = bot.send_message_auto(teloxide::types::ChatId(tid as i64), pm_target).parse_mode(ParseMode::Html).await;
                    } else {
                        let pm_saved = "💖 <b>Ваша тайная симпатия сохранена!</b>\n\n\
                            Никто в группе об этом не узнает. Если этот участник тоже укажет вас через <code>/crush</code>, бот мгновенно свяжет вас в личных сообщениях!";
                        let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), pm_saved).parse_mode(ParseMode::Html).await;
                    }
                } else {
                    let hint = "💘 <b>[ТАЙНЫЕ СИМПАТИИ]</b>\n\n\
                        Укажите пользователя через @username:\n\
                        <code>/crush @username</code>\n\n\
                        <i>Ваш выбор абсолютно анонимен. Если симпатия окажется взаимной — бот напишет обоим в ЛС!</i>";
                    let _ = bot.send_message_auto(teloxide::types::ChatId(from_user.id.0 as i64), hint).parse_mode(ParseMode::Html).await;
                }
                return Ok(());
            }

            // Global Broadcast / Глобальное вещание по всей сети
            if let ActionType::Broadcast { message } = cmd.action {
                if !is_owner_check(from_user.id.0, &cfg, &db).await {
                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Глобальное вещание доступно только Главному Владельцу сети!").await;
                    return Ok(());
                }

                if message.trim().is_empty() {
                    let _ = bot.send_message_auto(msg.chat.id, "📢 Введите текст объявления: <code>/broadcast [текст]</code>").parse_mode(ParseMode::Html).await;
                    return Ok(());
                }

                let chats = db.get_all_chats().await;
                let mut count = 0;
                let post_text = format!(
                    "📢 <b>[ГЛОБАЛЬНОЕ ОБЪЯВЛЕНИЕ СЕТИ АПЕКС]</b>\n\n\
                    {}\n\n\
                    <i>— Администрация сети чатов Апекс</i>",
                    message
                );

                for c in chats {
                    if bot.send_message_auto(teloxide::types::ChatId(c.id), &post_text).parse_mode(ParseMode::Html).await.is_ok() {
                        count += 1;
                    }
                }

                let rep = format!("✅ Объявление успешно отправлено во все подключенные чаты сети: <b>{}</b>", count);
                let _ = bot.send_message_auto(msg.chat.id, rep).parse_mode(ParseMode::Html).await;
                return Ok(());
            }

            // Dossier and PenalList are accessible to everyone
            if matches!(cmd.action, ActionType::Dossier { .. } | ActionType::PenalList) {
                execute_command(
                    &bot,
                    &msg,
                    &db,
                    &cfg,
                    &http_client,
                    &chat,
                    cmd,
                    from_user,
                )
                .await?;
                return Ok(());
            }

            // Moderation commands (Admin only)
            let is_owner = is_owner_check(from_user.id.0, &cfg, &db).await;
            let is_bot_admin = db.is_authorized(from_user.id.0).await;
            let is_chat_admin = if is_owner || is_bot_admin {
                true
            } else {
                match bot.get_chat_administrators(msg.chat.id).await {
                    Ok(admins) => {
                        for a in &admins {
                            db.record_user(a.user.id.0, a.user.username.as_deref()).await;
                        }
                        admins.iter().any(|a| a.user.id == from_user.id)
                    }
                    Err(_) => false,
                }
            };

            if is_chat_admin {
                execute_command(
                    &bot,
                    &msg,
                    &db,
                    &cfg,
                    &http_client,
                    &chat,
                    cmd,
                    from_user,
                )
                .await?;
                return Ok(());
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только администрации чата.").await;
                return Ok(());
            }
        }
    }

    // 6. Instant Offline Commercial Ad Filter + Contextual AI Moderation (disabled during Purge)
    let has_inspectable_content = !raw_text.is_empty()
        || !msg_meta.urls.is_empty()
        || !msg_meta.button_labels.is_empty();
    if !is_shield && has_inspectable_content && !is_purge {
        if let Some(from_user) = msg.from.as_ref() {
            if !is_self_bot_user(from_user, &cfg.teloxide_token) {
                let is_bot_admin = db.is_authorized(from_user.id.0).await;
                let is_admin = if is_bot_admin {
                    true
                } else {
                    match bot.get_chat_administrators(msg.chat.id).await {
                        Ok(admins) => admins.iter().any(|a| a.user.id == from_user.id),
                        Err(_) => false,
                    }
                };
                let is_ad_user = db.is_ad_whitelisted(from_user.id.0).await;

                if !is_admin && !is_ad_user {
                    let cleaned_text = if chat.deobfuscate {
                        normalize_text(raw_text)
                    } else {
                        raw_text.to_string()
                    };

                    // 6.1 Fast deterministic commercial ad & sponsor-bot filter (works even if Groq is rate-limited)
                    if chat.ai_cat_ads != "off" {
                        if let Some(ad_reason) = detect_commercial_ad(&cleaned_text, &msg_meta, from_user.is_bot) {
                            if !is_text_whitelisted_channel {
                                let ad_verdict = groq::AiVerdict {
                                    violation: true,
                                    severity: "delete_only".to_string(),
                                    reason: ad_reason,
                                    confidence: 0.99,
                                };
                                execute_ai_verdict_action(
                                    &bot,
                                    &db,
                                    &cfg,
                                    chat_id,
                                    &chat_title,
                                    msg.id,
                                    from_user,
                                    if from_user.is_bot { "АНТИ-РЕКЛАМА БОТОВ" } else { "АНТИ-РЕКЛАМА ФИЛЬТР" },
                                    if from_user.is_bot { "Рекламный пост бота" } else { "Рекламное сообщение" },
                                    raw_text,
                                    &ad_verdict,
                                )
                                .await;
                                return Ok(());
                            }
                        }
                    }

                    // 6.2 Contextual AI inspection (skip obvious casual chatter unless custom rules / strict mode require inspection)
                    if !from_user.is_bot && db.maybe_auto_trust_user(from_user.id.0, chat_id).await {
                        log::info!("Auto-promoted user {} to Trusted (300+ messages, 0 warns)", from_user.id.0);
                    }
                    let is_trusted_user = db.is_trusted_user(from_user.id.0).await;
                    let (first_seen_ts, user_msgs, _, _) = db.get_user_dossier(from_user.id.0, chat_id).await;
                    let trust_score = db.compute_trust_score(from_user.id.0, chat_id).await;
                    let now_ts = chrono::Utc::now().timestamp();
                    let is_sleeper_bot = first_seen_ts > 0
                        && (now_ts - first_seen_ts) > 3 * 86400
                        && user_msgs <= 3
                        && !is_obviously_safe_chat_chatter(&cleaned_text, &msg_meta);
                    let stitched_msg = record_and_stitch_user_msg(chat_id, from_user.id.0, &cleaned_text);
                    let stitched_has_cue = stitched_msg.as_ref().map(|s| !is_obviously_safe_chat_chatter(s, &msg_meta)).unwrap_or(false);
                    let inspection_text = if stitched_has_cue {
                        stitched_msg.as_deref().unwrap_or(&cleaned_text)
                    } else {
                        &cleaned_text
                    };
                    if chat.ai_enabled && (is_sleeper_bot || stitched_has_cue || !should_bypass_ai_prefilter(&chat, &cleaned_text, &msg_meta, is_trusted_user, user_msgs)) {
                        let mut effective_sensitivity = compute_effective_sensitivity(&chat, is_trusted_user, user_msgs);
                        if is_sleeper_bot || trust_score <= 25 {
                            effective_sensitivity = 3;
                        } else if trust_score >= 85 && effective_sensitivity > 1 {
                            effective_sensitivity = 1;
                        }
                        let ai_input = build_ai_inspection_input(inspection_text, &msg_meta, from_user);
                        let reply_quote = msg.reply_to_message().and_then(|r| r.text().or_else(|| r.caption()));
                        let chat_ctx = get_chat_context(chat_id, reply_quote);
                        let ai_provider = db.get_ai_provider().await;
                        let local_model = db.get_local_ai_model().await;
                        let feedback_ex = db.get_ai_feedback_examples().await;
                        let ai_opts = groq::AiInspectOptions {
                            provider: &ai_provider,
                            local_model: &local_model,
                            sensitivity: effective_sensitivity,
                            chat_context: &chat_ctx,
                            custom_rules: &chat.custom_ai_rules,
                            whitelist_words: &chat.custom_ai_whitelist_words,
                            feedback_examples: &feedback_ex,
                            double_judge: chat.ai_double_judge,
                            cat_drugs: &chat.ai_cat_drugs,
                            cat_nazism: &chat.ai_cat_nazism,
                            cat_ads: &chat.ai_cat_ads,
                            cat_nsfw: &chat.ai_cat_nsfw,
                        };
                        let verdict_res = groq::inspect_content_with_options(
                            &http_client,
                            &cfg.groq_api_key,
                            &ai_input,
                            &ai_opts,
                        )
                        .await;

                        if let Ok(mut verdict) = verdict_res {
                            promote_child_safety_verdict(&mut verdict, &raw_text);
                            if from_user.is_bot
                                && is_severe_ai_verdict(&verdict.severity)
                                && !crate::child_safety::is_csam_severity(&verdict.severity)
                            {
                                verdict.severity = "delete_only".to_string();
                            }
                            let skip_benign_trusted_link = is_trusted_user
                                && !is_severe_ai_verdict(&verdict.severity)
                                && is_benign_external_link_only(&cleaned_text, &msg_meta);
                            if !skip_benign_trusted_link && evaluate_ai_verdict_with_chat_tuning(
                                &verdict,
                                &cleaned_text,
                                &msg_meta,
                                is_ad_user,
                                is_text_whitelisted_channel,
                                effective_sensitivity,
                                &chat,
                            ) {
                                execute_ai_verdict_action(
                                    &bot,
                                    &db,
                                    &cfg,
                                    chat_id,
                                    &chat_title,
                                    msg.id,
                                    from_user,
                                    if from_user.is_bot { "БОТ · AI МОДЕРАТОР" } else { "ТЕКСТ · AI МОДЕРАТОР" },
                                    "Сообщение",
                                    raw_text,
                                    &verdict,
                                )
                                .await;
                                return Ok(());
                            }
                        }
                    }
                    push_chat_context(chat_id, &sender_name, &cleaned_text);
                } else {
                    push_chat_context(chat_id, &sender_name, raw_text);
                }
            }
        }
    }

    // Iris-style role & rank commands in group chat: "мои права", "кто админ", "повысить [1-4]", "понизить"
    if !is_purge && !raw_text.trim().is_empty() {
        if let Some(from_user) = msg.from.as_ref() {
            if !from_user.is_bot {
                let low_cmd = raw_text.trim().to_lowercase();
                if low_cmd == "мои права" || low_cmd == "/myperms" {
                    let roles = db.get_user_roles(from_user.id.0).await;
                    let perms = db.get_effective_permissions(from_user.id.0).await;
                    let trust_score = db.compute_trust_score(from_user.id.0, chat_id).await;
                    let role_str = if roles.is_empty() {
                        "👤 Участник".to_string()
                    } else {
                        roles.iter().map(|r| crate::db::get_role_badge(r)).collect::<Vec<_>>().join(", ")
                    };
                    let max_m = if perms.max_mute_secs == 0 { "∞".to_string() } else { format_duration(perms.max_mute_secs) };
                    let reply_txt = format!(
                        "🎭 <b>ВАШИ ПРАВА · {}</b>\n\
                        ━━━━━━━━━━━━━━━\n\
                        • <b>Роли:</b> {}\n\
                        • <b>Ирис-ранг:</b> <code>Ур.{}</code> · <b>Trust Score:</b> <code>{}/100</code>\n\
                        • <b>Мут до:</b> <code>{}</code> · <b>Бан:</b> {} · <b>Кик:</b> {} · <b>Варн:</b> {}\n\
                        • <b>ИИ-Тюнинг:</b> {} · <b>Глобал-бан:</b> {}",
                        html_escape(&from_user.first_name),
                        role_str,
                        perms.rank,
                        trust_score,
                        max_m,
                        if perms.can_ban { "🟢" } else { "🔴" },
                        if perms.can_kick { "🟢" } else { "🔴" },
                        if perms.can_warn { "🟢" } else { "🔴" },
                        if perms.can_ai_tuning { "🟢" } else { "🔴" },
                        if perms.can_global_ban { "🟢" } else { "🔴" },
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_txt).parse_mode(ParseMode::Html).reply_parameters(teloxide::types::ReplyParameters::new(msg.id)).await;
                    return Ok(());
                } else if low_cmd == "кто админ" || low_cmd == "админы" || low_cmd == "/staff" {
                    let role_users = db.get_all_role_users().await;
                    let mut entries: Vec<(u8, String)> = Vec::new();
                    for (uid, roles) in role_users {
                        let rank = db.get_user_rank(uid).await;
                        let (un, fnm) = db.get_user_display_info(uid).await;
                        let name = if fnm.trim().is_empty() { format!("ID {}", uid) } else { fnm };
                        let u_part = un.map(|u| format!(" (@{})", u)).unwrap_or_default();
                        let badges: Vec<&str> = roles.iter().map(|r| crate::db::get_role_badge(r)).collect();
                        entries.push((rank, format!("• <b>[Ур.{}]</b> {}{} — {}", rank, html_escape(&name), u_part, badges.join(", "))));
                    }
                    entries.sort_by(|a, b| b.0.cmp(&a.0));
                    let body = if entries.is_empty() {
                        "<i>Роли в боте ещё не назначены.</i>".to_string()
                    } else {
                        entries.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n")
                    };
                    let _ = bot.send_message_auto(msg.chat.id, format!("👑 <b>ПЕРСОНАЛ ЧАТА (ИЕРАРХИЯ)</b>\n━━━━━━━━━━━━━━━\n{}", body)).parse_mode(ParseMode::Html).await;
                    return Ok(());
                } else if low_cmd.starts_with("повысить") || low_cmd.starts_with("понизить") || low_cmd.starts_with("+модер") || low_cmd.starts_with("-модер") {
                    let actor_rank = db.get_user_rank(from_user.id.0).await;
                    let is_owner = is_owner_check(from_user.id.0, &cfg, &db).await;
                    if actor_rank >= 3 || is_owner {
                        let mut resolved_target: Option<(u64, String)> = msg
                            .reply_to_message()
                            .and_then(|r| r.from.as_ref())
                            .map(|u| (u.id.0, u.first_name.clone()));

                        if resolved_target.is_none() {
                            if let Some(entities) = msg.entities() {
                                for ent in entities {
                                    if let teloxide::types::MessageEntityKind::TextMention { user } = &ent.kind {
                                        resolved_target = Some((user.id.0, user.first_name.clone()));
                                        break;
                                    }
                                }
                            }
                        }

                        if resolved_target.is_none() {
                            for tok in raw_text.split_whitespace().skip(1) {
                                let clean_tok = tok.trim_matches(|c: char| c == ',' || c == '.');
                                if clean_tok.starts_with('@') && clean_tok.len() > 2 {
                                    if let Some(uid) = db.get_user_id_by_username(clean_tok).await {
                                        let (_, fnm) = db.get_user_display_info(uid).await;
                                        let label = if fnm.trim().is_empty() { clean_tok.to_string() } else { fnm };
                                        resolved_target = Some((uid, label));
                                        break;
                                    }
                                } else if let Ok(uid) = clean_tok.parse::<u64>() {
                                    if uid > 10000 {
                                        let (_, fnm) = db.get_user_display_info(uid).await;
                                        let label = if fnm.trim().is_empty() { format!("ID {}", uid) } else { fnm };
                                        resolved_target = Some((uid, label));
                                        break;
                                    }
                                }
                            }
                        }

                        if let Some((target_uid, target_name)) = resolved_target {
                            let target_rank = db.get_user_rank(target_uid).await;
                            if !is_owner && target_rank >= actor_rank {
                                let _ = bot.send_message_auto(msg.chat.id, "⛔ Нельзя менять ранг администратору равного или более высокого уровня!").reply_parameters(teloxide::types::ReplyParameters::new(msg.id)).await;
                                return Ok(());
                            }
                            if low_cmd.starts_with("понизить") || low_cmd.starts_with("-модер") {
                                db.clear_user_roles(target_uid).await;
                                let _ = bot.send_message_auto(msg.chat.id, format!("⬇️ С пользователя <b>{}</b> сняты админ-роли.", html_escape(&target_name))).parse_mode(ParseMode::Html).await;
                            } else {
                                let max_assignable = if is_owner { 5 } else { 4 };
                                let requested_lvl = low_cmd
                                    .split_whitespace()
                                    .find_map(|w| w.parse::<u8>().ok())
                                    .filter(|&n| n >= 1 && n <= 5)
                                    .unwrap_or((target_rank + 1).min(4))
                                    .clamp(1, max_assignable);
                                if !is_owner && requested_lvl >= actor_rank {
                                    let _ = bot.send_message_auto(msg.chat.id, "⛔ Нельзя выдать ранг равный или выше вашего!").await;
                                    return Ok(());
                                }
                                let role_name = match requested_lvl {
                                    1 => "Младший администратор",
                                    2 => "Старший администратор",
                                    3 => "Главный администратор",
                                    4 => "Руководство",
                                    _ => "Владелец бота",
                                };
                                db.clear_user_roles(target_uid).await;
                                let _ = db.add_user_role(target_uid, role_name).await;
                                let _ = bot.send_message_auto(msg.chat.id, format!("⬆️ Пользователь <b>{}</b> назначен: <b>{} (Ур.{})</b>", html_escape(&target_name), role_name, requested_lvl)).parse_mode(ParseMode::Html).await;
                            }
                            return Ok(());
                        } else {
                            let _ = bot.send_message_auto(
                                msg.chat.id,
                                "ℹ️ <b>Использование:</b> ответьте на сообщение или укажите <code>@username</code>\n• <code>повысить 3 @user</code>\n• <code>понизить @user</code>",
                            ).parse_mode(ParseMode::Html).reply_parameters(teloxide::types::ReplyParameters::new(msg.id)).await;
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    if has_inspectable_content && !is_purge && !raw_text.trim().is_empty() {
        if let Some(from_user) = msg.from.as_ref() {
            if !is_self_bot_user(from_user, &cfg.teloxide_token) {
                maybe_answer_with_ai_faq(
                    &bot,
                    &http_client,
                    &cfg,
                    &db,
                    &chat,
                    msg.chat.id,
                    msg.id,
                    from_user.id.0,
                    from_user.is_bot,
                    raw_text,
                )
                .await;
            }
        }
    }

    Ok(())
}

fn is_severe_ai_verdict(severity: &str) -> bool {
    matches!(severity, "drugs" | "nazism" | "nazism_or_drugs" | "csam")
}

/// Если ИИ уже увидел нарушение, но назвал явное сексуальное насилие над
/// ребёнком обычным delete_only — переводим в csam, чтобы сработало только
/// подтверждение владельцем, а не автоматическая мера.
fn promote_child_safety_verdict(verdict: &mut crate::groq::AiVerdict, text: &str) {
    if !verdict.violation || crate::child_safety::is_csam_severity(&verdict.severity) {
        return;
    }
    if !contains_child_safety_stem(&text.to_lowercase()) {
        return;
    }
    if matches!(verdict.severity.as_str(), "delete_only" | "none") {
        verdict.severity = "csam".to_string();
        verdict.confidence = verdict.confidence.max(0.75);
        verdict.reason = format!("Тяжёлый сигнал: {}", verdict.reason);
    }
}

async fn execute_ai_verdict_action(
    bot: &Bot,
    db: &Database,
    cfg: &Config,
    chat_id: i64,
    chat_title: &str,
    msg_id: MessageId,
    user: &teloxide::types::User,
    source_kind: &str,
    media_noun: &str,
    raw_content: &str,
    verdict: &crate::groq::AiVerdict,
) {
    let user_str = format_user(user);
    let log_cid = db.get_log_channel(cfg.log_channel_id).await;
    // Тяжёлый случай: ничего не удаляем и не применяем до подтверждения владельцем.
    if crate::child_safety::is_csam_severity(&verdict.severity) {
        crate::child_safety::request_confirmation(
            bot,
            db,
            log_cid,
            chat_id,
            chat_title,
            msg_id.0,
            user.id.0,
            &user_str,
            source_kind,
            raw_content,
            &verdict.reason,
            verdict.confidence,
        )
        .await;
        return;
    }
    let _ = bot.delete_message(ChatId(chat_id), msg_id).await;
    db.inc_stat_spam(chat_id).await;
    let is_severe = is_severe_ai_verdict(&verdict.severity);

    let (action_taken, warn_html, mute_applied) = if is_severe {
        let until_ts = Utc::now().timestamp() + 120;
        if let Some(until_dt) = DateTime::from_timestamp(until_ts, 0) {
            let _ = bot
                .restrict_chat_member(ChatId(chat_id), user.id, ChatPermissions::empty())
                .until_date(until_dt)
                .await;
        }
        db.record_mute(chat_id, user.id.0, &user.first_name, until_ts).await;

        let cat_label = match verdict.severity.as_str() {
            "drugs" => "Наркотики: сбыт / призыв",
            "nazism" => "Экстремизм / Нацизм",
            _ => "Строгое нарушение",
        };
        let action = format!("Удаление + Мут 2 минуты ({})", cat_label);
        let warn = format!(
            "🚫 <i>{} от {} удалено.</i>\n<b>Причина:</b> {}\n⏳ Выдан мут на 2 минуты по правилам сообщества.",
            media_noun, user_str, html_escape(&verdict.reason)
        );
        (action, warn, true)
    } else {
        let action = "Удаление сообщения (без мута)".to_string();
        let warn = format!(
            "⚠️ <i>{} от {} удалено по правилам чата.</i>\n<b>Причина:</b> {}\n<i>(Без мута. Соблюдайте правила сообщества).</i>",
            media_noun, user_str, html_escape(&verdict.reason)
        );
        (action, warn, false)
    };

    if let Ok(sent_warn) = bot
        .send_message_auto(ChatId(chat_id), warn_html)
        .parse_mode(ParseMode::Html)
        .await
    {
        let bot_c = bot.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let _ = bot_c.delete_message(ChatId(chat_id), sent_warn.id).await;
        });
    }

    logger::log_ai_detection(
        bot,
        log_cid,
        logger::AiLogEntry {
            chat_id,
            chat_title,
            source_kind,
            severity: &verdict.severity,
            user_id: user.id.0,
            user_html: &user_str,
            message_text: raw_content,
            reason: &verdict.reason,
            confidence: verdict.confidence,
            action_taken: &action_taken,
            mute_applied,
        },
    )
    .await;
}

pub async fn is_owner_check(user_id: u64, cfg: &Config, db: &Database) -> bool {
    user_id == 7823802800 || user_id == 7991589995 || cfg.owners.contains(&user_id) || db.is_owner(user_id).await
}

pub async fn is_lead_or_owner(user_id: u64, cfg: &Config, db: &Database) -> bool {
    if is_owner_check(user_id, cfg, db).await {
        return true;
    }
    let roles = db.get_user_roles(user_id).await;
    roles.iter().any(|r| {
        let low = r.to_lowercase();
        low.contains("главн") || low.contains("руковод") || low.contains("head") || low.contains("lead") || low.contains("owner")
    })
}

pub async fn is_group_admin_or_owner(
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
    match bot.get_chat_administrators(ChatId(group_chat_id)).await {
        Ok(admins) => {
            for a in &admins {
                db.record_user(a.user.id.0, a.user.username.as_deref()).await;
            }
            admins.iter().any(|a| a.user.id.0 == user_id)
        }
        Err(_) => false,
    }
}

pub async fn handle_start_command(
    bot: &Bot,
    msg: &Message,
    _db: &Database,
    _cfg: &Config,
) -> ResponseResult<()> {
    let from_user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };
    let chat_id = msg.chat.id.0;

    let welcome_text = render_start_short_text(&from_user.first_name);
    let keyboard = build_group_user_keyboard(chat_id);
    if let Ok(sent) = bot.send_message_auto(msg.chat.id, welcome_text).parse_mode(ParseMode::Html).reply_markup(keyboard).await {
        let bot_del = bot.clone();
        let cid = msg.chat.id;
        let mid = sent.id;
        let user_mid = msg.id;
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = bot_del.delete_message(cid, mid).await;
            let _ = bot_del.delete_message(cid, user_mid).await;
        });
    }

    Ok(())
}

pub async fn handle_group_help_or_start(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
) -> ResponseResult<()> {
    let from_user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };
    let user_id = from_user.id.0;
    let chat_id = msg.chat.id.0;
    let chat = db.get_chat(chat_id).await.unwrap_or_default();

    let is_owner = is_owner_check(user_id, cfg, db).await;
    let is_chat_admin = is_group_admin_or_owner(bot, db, cfg, user_id, chat_id).await;

    if is_owner || is_chat_admin {
        let is_authenticated = db.is_admin_authenticated(chat_id, user_id).await;
        if is_authenticated {
            let tab = db.get_admin_tab(chat_id, user_id).await;
            let active_mutes = db.get_active_mutes(chat_id).await;
            let active_clowns = db.get_active_clowns().await;
            let is_voice_muted = db.is_voice_muted(chat_id).await;
            let stats = db.get_chat_stats(chat_id).await;
            let text = render_admin_panel_text(&chat, is_owner, user_id, &tab, &active_mutes, &active_clowns, stats);
            let keyboard = build_group_admin_keyboard(chat_id, &chat, &tab, &active_mutes, &active_clowns, is_voice_muted, user_id);
            let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
        } else {
            let text = format!(
                "🔒 <b>[ПАНЕЛЬ УПРАВЛЕНИЯ ЧАТОМ: ЗАЩИЩЕНО]</b>\n\n\
                👑 <b>Статус:</b> Администратор чата\n\
                🆔 <b>Ваш ID:</b> <code>{}</code>\n\
                💬 <b>Группа:</b> <b>{}</b>\n\n\
                ⚠️ <b>Панель защищена мастер-паролем!</b>\n\
                Для авторизации и открытия настроек нажмите кнопку ниже или отправьте мастер-пароль в чат — сообщение будет сразу скрыто.",
                user_id, html_escape(&chat.title)
            );
            let keyboard = InlineKeyboardMarkup::new(vec![vec![
                InlineKeyboardButton::callback("🔐 Ввести мастер-пароль", format!("admin_login_{}", chat_id)),
            ]]);
            let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
        }
    } else {
        let text = render_user_menu_text(from_user);
        let keyboard = build_group_user_keyboard(chat_id);
        if let Ok(sent) = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await {
            let bot_del = bot.clone();
            let cid = msg.chat.id;
            let mid = sent.id;
            let user_mid = msg.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let _ = bot_del.delete_message(cid, mid).await;
                let _ = bot_del.delete_message(cid, user_mid).await;
            });
        }
    }

    Ok(())
}

pub async fn handle_help_command(
    bot: &Bot,
    msg: &Message,
    _db: &Database,
    _cfg: &Config,
) -> ResponseResult<()> {
    if msg.from.is_none() {
        return Ok(());
    }
    let chat_id = msg.chat.id.0;
    let text = render_help_short_text();
    let kb = build_help_short_keyboard(chat_id);
    if let Ok(sent) = bot.send_message_auto(msg.chat.id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .disable_notification(true)
        .await
    {
        let bot_del = bot.clone();
        let cid = msg.chat.id;
        let mid = sent.id;
        let user_mid = msg.id;
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = bot_del.delete_message(cid, mid).await;
            let _ = bot_del.delete_message(cid, user_mid).await;
        });
    }
    Ok(())
}

pub async fn handle_report_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    from_user: &teloxide::types::User,
    custom_reason: String,
) -> ResponseResult<()> {
    let chat_id = msg.chat.id.0;
    let chat_title = msg.chat.title().unwrap_or("Чат");
    db.inc_stat_report(chat_id).await;

    let (target_uid, target_name, target_username, target_mid, reported_text) = if let Some(reply) = msg.reply_to_message() {
        let (uid, name, uname) = if let Some(u) = reply.from.as_ref() {
            (u.id.0, u.first_name.clone(), u.username.clone())
        } else {
            (0, "Неизвестный".to_string(), None)
        };
        let text = reply.text().or_else(|| reply.caption()).unwrap_or("[Медиа/Стикер/Файл]").to_string();
        (uid, name, uname, reply.id.0, text)
    } else {
        (0, "Не указан (вызов по тексту)".to_string(), None, msg.id.0, if custom_reason.is_empty() { "Вызов администратора в чат".to_string() } else { custom_reason.clone() })
    };

    let user_mention = format_user(from_user);
    let ack_msg = format!(
        "🚨 <b>Жалоба отправлена администрации чата!</b>\n\
        👤 Заявитель: {}\n\
        <i>Модераторы получили экстренное уведомление и уже рассматривают ситуацию.</i>",
        user_mention
    );
    if let Ok(sent_ack) = bot.send_message_auto(msg.chat.id, ack_msg).parse_mode(ParseMode::Html).disable_notification(true).await {
        let bot_c = bot.clone();
        let cid = msg.chat.id;
        let mid = sent_ack.id;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(12)).await;
            let _ = bot_c.delete_message(cid, mid).await;
        });
    }

    let clean_cid = chat_id.to_string();
    let clean_channel_id = clean_cid.trim_start_matches("-100");
    let msg_link = format!("https://t.me/c/{}/{}", clean_channel_id, target_mid);

    let reason_display = if custom_reason.is_empty() {
        "Не указана (по вызову)".to_string()
    } else {
        custom_reason
    };

    let target_user_str = if let Some(un) = &target_username {
        format!("<b>{}</b> (@{})", html_escape(&target_name), un)
    } else {
        format!("<b>{}</b>", html_escape(&target_name))
    };

    let reporter_user_str = if let Some(un) = &from_user.username {
        format!("<b>{}</b> (@{})", html_escape(&from_user.first_name), un)
    } else {
        format!("<b>{}</b>", html_escape(&from_user.first_name))
    };

    let preview = if reported_text.chars().count() > 250 {
        format!("{}...", reported_text.chars().take(245).collect::<String>())
    } else {
        reported_text
    };

    let alert_text = format!(
        "🚨 <b>[ВЫЗОВ АДМИНИСТРАЦИИ / ЖАЛОБА]</b>\n\
        ─────────────────────────────\n\
        📍 <b>Группа:</b> <b>{}</b> (<code>{}</code>)\n\
        👤 <b>Заявитель:</b> {} [<code>{}</code>]\n\
        🎯 <b>Нарушитель:</b> {} [<code>{}</code>]\n\
        📝 <b>Причина:</b> {}\n\n\
        💬 <b>Сообщение:</b>\n\
        <blockquote>{}</blockquote>\n\
        ─────────────────────────────\n\
        🔗 <a href=\"{}\">Перейти к сообщению в группе</a>",
        html_escape(chat_title), chat_id,
        reporter_user_str, from_user.id.0,
        target_user_str, target_uid,
        html_escape(&reason_display),
        html_escape(&preview),
        msg_link
    );

    let kb = if target_uid > 0 {
        InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🛠️ Взять в работу", format!("ticket_claim_{}_{}", chat_id, target_uid)),
                InlineKeyboardButton::callback("✅ Закрыть тикет", format!("ticket_close_{}_{}", chat_id, target_uid)),
            ],
            vec![
                InlineKeyboardButton::callback("🔇 Мут 1ч", format!("rep_m1h_{}_{}_{}", chat_id, target_uid, target_mid)),
                InlineKeyboardButton::callback("🔇 Мут 24ч", format!("rep_m24h_{}_{}_{}", chat_id, target_uid, target_mid)),
            ],
            vec![
                InlineKeyboardButton::callback("🚫 Бан", format!("rep_ban_{}_{}_{}", chat_id, target_uid, target_mid)),
                InlineKeyboardButton::callback("🗑️ Снести пост", format!("rep_del_{}_{}", chat_id, target_mid)),
            ],
            vec![
                InlineKeyboardButton::callback("❌ Ложный вызов", format!("rep_skip_{}_{}", chat_id, target_mid)),
            ],
        ])
    } else {
        InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🛠️ Взять в работу", format!("ticket_claim_{}_0", chat_id)),
                InlineKeyboardButton::callback("✅ Закрыть тикет", format!("ticket_close_{}_0", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🗑️ Удалить пост", format!("rep_del_{}_{}", chat_id, target_mid)),
                InlineKeyboardButton::callback("❌ Ложный вызов", format!("rep_skip_{}_{}", chat_id, target_mid)),
            ]
        ])
    };

    let log_cid = db.get_log_channel(cfg.log_channel_id).await;
    let _ = bot.send_message_auto(teloxide::types::ChatId(log_cid), alert_text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await;

    Ok(())
}

pub fn build_help_keyboard(chat_id: i64, current_tab: &str) -> InlineKeyboardMarkup {
    let u_btn = if current_tab == "users" { "💠 Участникам ✦" } else { "👥 Участникам" };
    let a_btn = if current_tab == "admins" { "💠 Админам ✦" } else { "🛡️ Админам" };
    let r_btn = if current_tab == "report" { "💠 Вызов SOS ✦" } else { "🚨 Вызов SOS" };
    let s_btn = if current_tab == "shop" { "💠 Магазин ✦" } else { "🛒 Магазин Stars" };

    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(u_btn, format!("help_tab_users_{}", chat_id)),
            InlineKeyboardButton::callback(a_btn, format!("help_tab_admins_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(r_btn, format!("help_tab_report_{}", chat_id)),
            InlineKeyboardButton::callback(s_btn, format!("help_tab_shop_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🎮 Меню чата", format!("open_user_menu_{}", chat_id)),
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel_0".to_string()),
        ],
    ])
}

pub fn render_help_main_text(name: &str) -> String {
    format!(
        "💠 <b>APEX 2027 · БАЗА ЗНАНИЙ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>👋 Привет, <b>{}</b>!\n\
        <b>Апекс</b> — единый хаб нейро-модерации, круглосуточного войс-медиа, экономики и мини-игр.</blockquote>\n\
         ╭ ✨ <b>Разделы справочника:</b>\n\
         ├ 👥 <b>Участникам</b> — профиль, репутация, события, маркет, казино, игры\n\
         ├ 🎰 <b>Казино 2.0</b> — /casino: слоты 3×3 и Crash\n\
         ├ 🌍 <b>Переводчик</b> — /tr ru · en · he и любой язык\n\
         ├ 💡 <b>Идеи и жалобы</b> — /idea в ЛС боту, увидит только владелец\n\
         ├ 🛡️ <b>Админам</b> — санкции, роли, дни рождения, ИИ-щит, /digest и /ask в ЛС\n\
        ├ 🚨 <b>Вызов SOS</b> — жалоба через <code>!админ</code> в 1 клик\n\
        ╰ 🛒 <b>Магазин Stars</b> — неприкасаемость, инвайты, разбан\n\n\
        👇 <i>Выберите категорию на кнопках ниже:</i>",
        html_escape(name)
    )
}

pub fn render_start_short_text(name: &str) -> String {
    format!(
        "💠 <b>Apex</b>\nПривет, <b>{}</b>! Я на страже чата.\n\n<code>/help</code> — помощь",
        html_escape(name)
    )
}

pub fn render_help_short_text() -> String {
    "💠 <b>Apex · помощь</b>\n\n\
     <code>/start</code> · <code>/help</code> · <code>/brain</code> · <code>/profile</code> · <code>/event</code> · <code>/market</code> · <code>/thanks</code> · <code>/casino</code> · <code>/advent</code> · <code>/shop</code> · <code>/snowshop</code> · <code>/grinch</code> · <code>/santa</code> · <code>/game</code>\n\n\
     🌍 <b>Переводчик:</b> ответь на сообщение и напиши\n\
     <code>/tr ru</code> — русский · <code>/tr en</code> — English · <code>/tr he</code> — עברית.\n\
     Любой язык: <code>/tr fr</code>, <code>/tr de</code>, <code>/tr ar</code>… или название — <code>/tr French</code>.\n\
     Без ответа: <code>/tr en текст</code>.\n\n\
     💡 <code>/idea</code> — идея, баг или жалоба владельцу (только в ЛС боту).\n\n\
     📚 Остальные команды — в личке с ботом: <code>/help</code>.".to_string()
}

pub fn build_help_short_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![InlineKeyboardButton::callback(
            "📚 Все команды в ЛС",
            "pm_user_help".to_string(),
        )],
        vec![
            InlineKeyboardButton::callback(
                "⬅️ В меню",
                format!("open_user_menu_{}", chat_id),
            ),
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel_0".to_string()),
        ],
    ])
}

pub fn render_help_users_text() -> String {
    "👥 <b>APEX · КОМАНДЫ УЧАСТНИКОВ</b>\n\
    ━━━━━━━━━━━━━━━\n\
    <blockquote>🎵 <b>Музыка, Видео и Кинозал 24/7</b>\n\
    • <code>/play [трек]</code> (или <code>апекс трек</code>) — музыка в войс 🎧\n\
    • <code>/video [клип]</code> (или <code>апекс клип</code>) — видео-трансляция 📺\n\
    • <code>/kino [жанр/запрос]</code> — мега-голосование (100+ фильмов/аниме/сериалов) 🍿\n\
    • <code>/film [название]</code> / <code>/serial [название]</code> — прямой запуск 🎬\n\
    • <code>/queue</code> · <code>/skip</code> · <code>/8d</code> — очередь, скип и 8D-звук 🌀</blockquote>\n\
    <blockquote>🪙 <b>Экономика чата и Казино</b>\n\
    • <code>/bonus</code> · <code>/balance</code> — ежедневный бонус и баланс 💰\n\
    • <code>/casino</code> — 🎰 слоты 3×3 и Crash (коины или снежинки) · <code>/casino 50</code> — быстрая рулетка\n\
    • <code>/transfer @user [сумма]</code> — перевод другу 💸</blockquote>\n\
    <blockquote>🎮 <b>Развлечения и Движ</b>\n\
    • <code>апекс снежок @user</code> — заморозка на 2 мин ❄️ | <code>/snowtop</code> 🏆\n\
    • <code>/game</code> — Змейка 🐍 и Кости 🎲 | <code>/war @user</code> — дуэль ⚔️\n\
    • <code>/merry @user</code> / <code>/divorce</code> — свадьба и развод 💍💔\n\
    • <code>/crush @user</code> — симпатия 💘 | <code>/anon [текст]</code> — анонимка 💌\n\
    • <code>/glass @user</code> — зеркало 1м 🪞 | <code>/cookie</code> 🥠 | <code>/grinch</code> 🎄 — операция «Гринч»\n\
    • <code>/advent</code> 🎄 — адвент-календарь: 8 окошек с подарками (24–31 декабря)</blockquote>\n\
    <blockquote>🌍 <b>Переводчик</b>\n\
    • Ответь на сообщение: <code>/tr ru</code> — русский · <code>/tr en</code> — English · <code>/tr he</code> — עברית\n\
    • Любой язык: <code>/tr fr</code>, <code>/tr de</code>… или название — <code>/tr French</code>\n\
    • Без reply: <code>/tr en текст</code></blockquote>\n\
    <blockquote>💡 <b>Apex Idea Box</b>\n\
    • Напиши боту в ЛС <code>/idea</code> — выбери тип: идея, баг, жалоба, другое.\n\
    • Можно сразу: <code>/idea текст</code> или <code>/bug описание</code>.\n\
    • Обращение увидит только владелец Apex и сможет ответить тебе в ЛС.</blockquote>\n\
    <blockquote>🧠 <b>Apex AI Brain</b>\n\
    • <code>/brain вопрос</code> · <code>/ai вопрос</code> · <code>/спроси вопрос</code> — умный помощник по чату.\n\
    • Знает правила/FAQ, ближайшие события и дни рождения, цитаты, последние сообщения, маркет и команды.\n\
    • Спроси «что нового в чате?», «какие события скоро?», «кто писал про …», «посоветуй фильм».\n\
    • Можно ответить на сообщение Апекса или упомянуть бота — он продолжит диалог.</blockquote>\n\
    <blockquote>⭐ <b>Профиль, репутация, события и маркет</b>\n\
    • <code>/profile</code> (или <code>/профиль</code>) — уровень, статистика и достижения.\n\
    • <code>/thanks @user</code> или ответом на сообщение — сказать спасибо и поднять репутацию.\n\
    • <code>/event</code> — события и встречи чата: карточка с «Пойду / Может быть / Не смогу».\n\
    • <code>/market</code> — маркет зимних титулов за коины.</blockquote>\n\
    <blockquote>🧠 <b>Apex AI Brain</b>\n\
    • <code>/brain вопрос</code> или <code>/ai вопрос</code> — AI-помощник по чату: правила, события, цитаты, кто что писал, помощь и советы.\n\
    • Можно ответить на сообщение Апекса или упомянуть бота — он продолжит разговор.</blockquote>\n\
    ⚡ <b>Экстренный вызов:</b> <code>!админ</code> или <code>/report</code> <i>(в reply)</i>".to_string()
}

pub fn render_help_admins_text() -> String {
    "🛡️ <b>APEX · ГИД АДМИНИСТРАЦИИ</b>\n\
    ━━━━━━━━━━━━━━━\n\
    <blockquote>⚖️ <b>Санкции (текстом или в reply)</b>\n\
    • <code>апекс мут @user [10м/2ч/1д]</code> · <code>размут</code> — ограничение чата\n\
    • <code>апекс бан @user [время]</code> · <code>разбан</code> — блокировка\n\
    • <code>апекс кик @user</code> · <code>варн @user [причина]</code></blockquote>\n\
    <blockquote>👑 <b>Иерархия ролей</b> <i>(до 2 ролей на админа)</i>\n\
    • <code>апекс роль @user [роль]</code> · <code>снятьроль</code>\n\
    🔰 Младший · 🛡️ Старший · 💎 Главный · 👑 Руководство / Владелец\n\
    • <code>кто в сети</code> — живой радар админов онлайн 🟢</blockquote>\n\
    <blockquote>🧠 <b>Кибер-модули защиты</b>\n\
    • <b>Антирейд &amp; Anti-Nuke</b> — отражение налётов и сливов\n\
    • <b>ИИ (Qwen 27B) &amp; Whisper</b> — умный контекстный фильтр + войсы\n\
    • <b>Анти-Канал · Слоумод · Скан имён</b> — чистота ленты</blockquote>\n\
    <blockquote>📢 <b>Каналы, Доверие и Реклама</b>\n\
    • <code>/trust @user</code> / <code>/untrust @user</code> / <code>/trustlist</code> — зелёный коридор (мягкий ИИ + безопасные ссылки) 🟢\n\
    • <code>+канал</code> / <code>-канал</code> / <code>/whitechannels</code> — белый список каналов\n\
    • 💡 <i>В ЛС боту: перешлите пост из канала — добавит с именем мгновенно!</i>\n\
    • <code>апекс реклама @user</code> / <code>снять</code> / <code>список</code></blockquote>\n\
    <blockquote>🤖 <b>AI-инструменты и управление</b>\n\
    • <code>/digest [chat_id|all]</code> — дайджест событий и модерации за сутки.\n\
    • <code>/ask вопрос</code> — вопрос по статистике и сводкам чата.\n\
    • <code>/apex ...</code>, <code>апекс командер ...</code> или просто <code>апекс ...</code> — Apex Commander: AI-управление (мут, бан, анонс, загадка, сводка). В группе — только текущий чат, в ЛС — любой чат. Можно и в кавычках: <code>«апекс ...»</code>.\n\
    • <code>/id ID</code> — Apex ID: открыть любого пользователя и выдать монеты/снежинки/титул/варн, замутить или забанить.\n\
    • <code>/brain вопрос</code> — публичный Apex AI Brain (можно и в группе, и в ЛС).\n\
    • <code>/ai_missed [пометка]</code> — ответом на сообщение, которое ИИ пропустил.\n\
    • 🎂 <b>Дни рождения</b> — в панели администрации → «Участники» (только админы).</blockquote>\n\
    ⚡ <b>Пульт:</b> <code>/settings</code> · <code>апекс анонс [время] [текст]</code> · <code>апекс радио</code>".to_string()
}

pub fn render_help_report_text() -> String {
    "🚨 <b>APEX SOS · ЭКСТРЕННЫЙ ВЫЗОВ</b>\n\
    ━━━━━━━━━━━━━━━\n\
    <blockquote>Заметили спам, скам, нацизм, наркотики или рейд? Мгновенно передайте сигнал дежурным.</blockquote>\n\
    ╭ 📌 <b>Шаг 1 · Ответьте (Reply) на сообщение:</b>\n\
    ├ 👉 <code>!админ</code> или <code>!admin</code>\n\
    ╰ 👉 <code>/report [причина]</code> или <code>апекс репорт</code>\n\n\
    <blockquote>⚡ <b>Шаг 2 · Моментальный пульт у модераторов</b>\n\
    Дежурный админ получает пост + прямую ссылку и кнопки 1-клика:\n\
    🔇 <b>Мут 1ч</b> · 🔇 <b>Мут 24ч</b> · 🚫 <b>Бан</b> · 🗑️ <b>Снос</b> · ❌ <b>Ложная</b></blockquote>\n\
    ✨ <i>Реакция модерации за считанные секунды!</i>".to_string()
}

pub fn render_help_shop_text() -> String {
    "🛒 <b>APEX SHOP · ЗВЁЗДЫ И КОИНЫ</b>\n\
    ━━━━━━━━━━━━━━━\n\
    <blockquote>👑 <b>Привилегия «НЕПРИКАСАЕМЫЙ» (Stars ⭐️)</b>\n\
    100% иммунитет от мутов, банов, варнов, киков, заморозки, клоуна, зеркала и спам-фильтра.\n\
    <i>Наказать может только Создатель или Главный админ.</i>\n\
    ▫️ 7 дней — <b>50 ⭐️</b> · 30 дней — <b>150 ⭐️</b> · <b>Навсегда — 250 ⭐️</b></blockquote>\n\
    <blockquote>🌟 <b>Услуги за Telegram Stars</b>\n\
    • 🔗 Одноразовая ссылка — <b>2 ⭐️</b> <i>(сгорает после 1 входа)</i>\n\
    • 🕊️ Досрочный размут — <b>5 ⭐️</b> <i>(моментальное снятие)</i>\n\
    • 🔓 Полный разбан — <b>10 ⭐️</b> <i>(амнистия в чате)</i></blockquote>\n\
    <blockquote>🪙 <b>Бонусы за игровые коины</b>\n\
    • ❄️ Снежный щит (24ч) — <b>100 🪙</b>\n\
    • 🪞 Анти-зеркало (24ч) — <b>150 🪙</b>\n\
    • ✨ Золотой VIP — <b>250 🪙</b></blockquote>\n\
    <blockquote>❄️ <b>Снежная лавка:</b> титулы, «Подарок под ёлкой», обмен снежинок на монеты и снятие варнов/мутов</blockquote>\n\
    👇 <i>Открыть витрину покупок прямо сейчас:</i> <code>/shop</code> · <code>/snowshop</code>".to_string()
}

pub fn render_admin_panel_text(
    chat: &ManagedChat,
    is_owner: bool,
    _user_id: u64,
    tab: &str,
    active_mutes: &[(u64, String, i64)],
    active_clowns: &[(u64, i64, Option<String>, String)],
    stats: (u32, u32, u32),
) -> String {
    let (msgs, spams, _voices) = stats;
    let mutes_count = active_mutes.len() + active_clowns.len();
    let role_str = if is_owner { "Владелец [Ур.5]" } else { "Модератор" };
    let lock_str = if chat.lockdown { "🔴 ЛОКДАУН (только админы)" } else { "🟢 Штатный режим" };

    let mut out = format!(
        "<b>▪ APEX SENTINEL // ПАНЕЛЬ УПРАВЛЕНИЯ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code> [<code>{}</code>]\n\
        <b>Доступ:</b> {}  |  <b>Режим:</b> {}\n\
        <b>Сводка 24ч:</b> <code>{}</code> сообщ. | <code>{}</code> угроз | <code>{}</code> санкций\n",
        html_escape(&chat.title),
        chat.id,
        role_str,
        lock_str,
        msgs, spams, mutes_count
    );

    match tab {
        "modules" => {
            let pill = |v: bool, name: &str| {
                if v { format!("▪ {} [ВКЛ]", name) } else { format!("▫ {} [ВЫКЛ]", name) }
            };
            out.push_str(&format!(
                "\n<blockquote><b>Матрица модулей безопасности:</b>\n\
                {}  |  {}  |  {}\n\
                {}  |  {}  |  {}\n\
                {}  |  {}  |  {}</blockquote>\n\
                <i>Выберите пресет или настройте модули:</i>",
                pill(chat.anti_raid, "Антирейд"),
                pill(chat.ai_enabled, "ИИ-Фильтр"),
                pill(chat.voice_scan, "Войс-скан"),
                pill(chat.anti_channel, "Анти-Канал"),
                pill(chat.auto_slowmode, "Слоумод"),
                pill(chat.anti_nuke, "Anti-Nuke"),
                pill(chat.auto_delete_service, "Сервисные"),
                pill(chat.auto_clean_commands, "Чистка"),
                pill(chat.anonymous_admin, "Анон-Админ"),
            ));
        }
        "mutes" => {
            out.push_str(&format!(
                "\n<blockquote>🚨 <b>Штрафбат чата</b> · мутов: <code>{}</code> · клоунов: <code>{}</code>\n",
                active_mutes.len(),
                active_clowns.len()
            ));
            if active_mutes.is_empty() && active_clowns.is_empty() {
                out.push_str("<i>✨ Нарушителей нет. В чате полная тишина и порядок.</i>\n");
            } else {
                let now = chrono::Utc::now().timestamp();
                for (uid, name, until) in active_mutes.iter().take(4) {
                    let left = if *until == 0 {
                        "перм".to_string()
                    } else if *until > now {
                        let diff = *until - now;
                        if diff >= 3600 {
                            format!("{}ч", diff / 3600)
                        } else if diff >= 60 {
                            format!("{}м", diff / 60)
                        } else {
                            format!("{}с", diff)
                        }
                    } else {
                        "истёк".to_string()
                    };
                    out.push_str(&format!("• 🔇 <b>{}</b> [<code>{}</code>] — ⏳ <i>{}</i>\n", html_escape(name), uid, left));
                }
                for (uid, until, un, fn_str) in active_clowns.iter().take(4) {
                    let left = if *until > now {
                        format!("{}м", (*until - now) / 60)
                    } else {
                        "истёк".to_string()
                    };
                    let display_n = un.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| fn_str.clone());
                    out.push_str(&format!("• 🤡 <b>{}</b> [<code>{}</code>] — ⏳ <i>{}</i>\n", html_escape(&display_n), uid, left));
                }
            }
            out.push_str("</blockquote>");
        }
        _ => {
            out.push_str(
                "\n<blockquote>⚡ <b>Оперативный центр</b>\n\
                Штрафбат, глушилка войса, фриз, фан-санкции, радио-эфир 24/7 и элитный доступ ⚡ GOD MODE.</blockquote>"
            );
        }
    }

    out
}

pub fn get_dashboard_url() -> reqwest::Url {
    let url_str = crate::config::dashboard_base_url();
    url_str.parse().unwrap_or_else(|_| "https://day-cabinets-britannica-string.trycloudflare.com".parse().unwrap())
}

pub fn build_group_admin_keyboard(
    chat_id: i64,
    chat: &ManagedChat,
    tab: &str,
    active_mutes: &[(u64, String, i64)],
    active_clowns: &[(u64, i64, Option<String>, String)],
    is_voice_muted: bool,
    viewer_id: u64,
) -> InlineKeyboardMarkup {
    let mut rows = Vec::new();

    let is_actions_tab = tab == "actions" || tab.starts_with("actions_");
    let tab_act = if is_actions_tab { "💠 Действия ✦" } else { "⚡ Действия" };
    let tab_mod = if tab == "modules" { "💠 Защита ✦" } else { "🛡️ Защита" };
    let total_penalties = active_mutes.len() + active_clowns.len();
    let m_label = format!("🚨 Штрафбат ({})", total_penalties);
    let tab_mut = if tab == "mutes" { format!("💠 {} ✦", m_label) } else { m_label };

    rows.push(vec![
        InlineKeyboardButton::callback(tab_mod, format!("admin_tab_modules_{}", chat_id)),
        InlineKeyboardButton::callback(tab_act, format!("admin_tab_actions_{}", chat_id)),
        InlineKeyboardButton::callback(tab_mut, format!("admin_tab_mutes_{}", chat_id)),
    ]);

    match tab {
        "modules" => {
            rows.push(vec![
                InlineKeyboardButton::callback("🟢 Чилл", format!("admin_preset_chill_{}", chat_id)),
                InlineKeyboardButton::callback("🟡 Стандарт", format!("admin_preset_standard_{}", chat_id)),
                InlineKeyboardButton::callback("🔴 Осада", format!("admin_preset_siege_{}", chat_id)),
            ]);

            let btn = |label: &str, val: bool| {
                if val { format!("🟢 {}", label) } else { format!("⚫ {}", label) }
            };

            rows.push(vec![
                InlineKeyboardButton::callback(btn("Антирейд", chat.anti_raid), format!("toggle_grp_antiraid_{}", chat_id)),
                InlineKeyboardButton::callback(btn("Фильтр спама", chat.ai_enabled), format!("toggle_grp_ai_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback(btn("Войсы/Кружки", chat.voice_scan), format!("toggle_grp_whisper_{}", chat_id)),
                InlineKeyboardButton::callback(btn("Авто-Слоумод", chat.auto_slowmode), format!("toggle_grp_autoslowmode_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback(btn("Анти-Канал", chat.anti_channel), format!("toggle_grp_channel_{}", chat_id)),
                InlineKeyboardButton::callback(btn("Anti-Nuke", chat.anti_nuke), format!("toggle_grp_antinuke_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback(btn("Сервисные", chat.auto_delete_service), format!("toggle_grp_service_{}", chat_id)),
                InlineKeyboardButton::callback(btn("Скан имён", chat.name_scan), format!("toggle_grp_namescan_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback(btn("Чистка команд", chat.auto_clean_commands), format!("toggle_grp_clean_cmd_{}", chat_id)),
                InlineKeyboardButton::callback(btn("Аноним-Админ", chat.anonymous_admin), format!("toggle_grp_anon_adm_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback("📢 Реклама", format!("admin_menu_whitelist_ad_{}", chat_id)),
                InlineKeyboardButton::callback("📺 Каналы", format!("admin_menu_whitelist_channels_{}", chat_id)),
            ]);
            rows.push(vec![
                InlineKeyboardButton::callback("🧠 ИИ-Тюнинг (Локальный ПК / Правила)", format!("admin_ai_tuning_{}", chat_id)),
            ]);
        }
        "mutes" => {
            for (uid, name, _) in active_mutes.iter().take(4) {
                let short_name = if name.chars().count() > 14 {
                    format!("{}...", name.chars().take(11).collect::<String>())
                } else {
                    name.clone()
                };
                rows.push(vec![
                    InlineKeyboardButton::callback(
                        format!("🔊 Размутить {}", short_name),
                        format!("admin_act_unmute_{}_{}", uid, chat_id)
                    )
                ]);
            }
            for (uid, _, un, fn_str) in active_clowns.iter().take(4) {
                let name = un.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| fn_str.clone());
                let short_name = if name.chars().count() > 14 {
                    format!("{}...", name.chars().take(11).collect::<String>())
                } else {
                    name
                };
                rows.push(vec![
                    InlineKeyboardButton::callback(
                        format!("🤡 Снять клоуна {}", short_name),
                        format!("admin_act_unclown_{}_{}", uid, chat_id)
                    )
                ]);
            }
        }
        "actions" | "actions_users" | "actions_fun" | "actions_service" | "actions_mass" => {
            let section = tab.strip_prefix("actions_").unwrap_or("main");
            rows.push(vec![
                InlineKeyboardButton::callback(
                    if section == "users" { "💠 Участники ✦" } else { "👥 Участники" },
                    format!("admin_actions_sub_users_{}", chat_id),
                ),
                InlineKeyboardButton::callback(
                    if section == "fun" { "💠 Развлечения ✦" } else { "🎭 Развлечения" },
                    format!("admin_actions_sub_fun_{}", chat_id),
                ),
            ]);
            let mut second_sub_row = vec![InlineKeyboardButton::callback(
                if section == "service" { "💠 Сервис ✦" } else { "⚙️ Сервис" },
                format!("admin_actions_sub_service_{}", chat_id),
            )];
            if viewer_id == crate::config::COIN_GRANT_OWNER_ID {
                second_sub_row.push(InlineKeyboardButton::callback(
                    if section == "mass" { "💠 Массово ✦" } else { "🧨 Массово" },
                    format!("admin_actions_sub_mass_{}", chat_id),
                ));
            }
            rows.push(second_sub_row);

            match section {
                "users" => {
                    if viewer_id == crate::config::COIN_GRANT_OWNER_ID {
                        rows.push(vec![
                            InlineKeyboardButton::callback("🪙 Выдать монеты", format!("admin_act_givecoins_{}", chat_id)),
                            InlineKeyboardButton::callback("➖ Списать монеты", format!("admin_act_takecoins_{}", chat_id)),
                        ]);
                        rows.push(vec![
                            InlineKeyboardButton::callback("❄️ Выдать снежинки", format!("admin_act_givesnow_{}", chat_id)),
                            InlineKeyboardButton::callback("➖ Списать снежинки", format!("admin_act_takesnow_{}", chat_id)),
                        ]);
                        rows.push(vec![
                            InlineKeyboardButton::callback("🎖 Выдать титул", format!("admin_act_givetitle_{}", chat_id)),
                        ]);
                    }
                    rows.push(vec![
                        InlineKeyboardButton::callback("🎂 Дни рождения", format!("admin_birthdays_{}", chat_id)),
                        InlineKeyboardButton::callback("🪪 Apex ID", format!("apexid_open_{}", chat_id)),
                    ]);
                    let voice_btn = if is_voice_muted {
                        InlineKeyboardButton::callback("🔊 Разглушить войс", format!("admin_act_unmutevoice_{}", chat_id))
                    } else {
                        InlineKeyboardButton::callback("🔇 Глушилка войса", format!("admin_act_mutevoice_{}", chat_id))
                    };
                    rows.push(vec![
                        InlineKeyboardButton::callback("🧩 Выдать Капчу (60с)", format!("admin_confirm_req_captcha_{}", chat_id)),
                        voice_btn,
                    ]);
                }
                "fun" => {
                    rows.push(vec![
                        InlineKeyboardButton::callback("🤡 Клоун-мод", format!("admin_act_clown_{}", chat_id)),
                        InlineKeyboardButton::callback("👑 Дворянин", format!("admin_act_polite_{}", chat_id)),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback("📻 Радио в войс", format!("admin_act_startradio_{}", chat_id)),
                        InlineKeyboardButton::callback("⏹ Стоп звук", format!("admin_act_stopvoice_{}", chat_id)),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback("❄️ Заморозить чат", format!("admin_confirm_req_freeze_{}", chat_id)),
                        InlineKeyboardButton::callback("🔥 Разморозить", format!("admin_act_unfreeze_{}", chat_id)),
                    ]);
                }
                "service" => {
                    let lock_btn = if chat.lockdown { "🔓 Снять локдаун" } else { "🔒 Включить локдаун" };
                    let lock_cb = if chat.lockdown {
                        format!("admin_toggle_lockdown_{}", chat_id)
                    } else {
                        format!("admin_confirm_req_lockdown_{}", chat_id)
                    };
                    rows.push(vec![
                        InlineKeyboardButton::callback(lock_btn, lock_cb),
                        InlineKeyboardButton::callback("⚡ GOD MODE", format!("admin_confirm_req_godmode_{}", chat_id)),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback("📢 Объявление", format!("admin_act_postannounce_{}", chat_id)),
                        InlineKeyboardButton::callback("📊 Отчёт ИИ", format!("admin_ai_report_{}", chat_id)),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback("📢 Реклама (Вайтлист)", format!("admin_menu_whitelist_ad_{}", chat_id)),
                    ]);
                }
                "mass" if viewer_id == crate::config::COIN_GRANT_OWNER_ID => {
                    rows.push(vec![
                        InlineKeyboardButton::callback(
                            format!("😈 Снять всех клоунов ({})", active_clowns.len()),
                            format!("admin_confirm_req_massclown_{}", chat_id),
                        ),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback(
                            format!("🔊 Размутить всех ({})", active_mutes.len()),
                            format!("admin_confirm_req_massmutes_{}", chat_id),
                        ),
                        InlineKeyboardButton::callback(
                            "⚠️ Снять все варны",
                            format!("admin_confirm_req_masswarns_{}", chat_id),
                        ),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback(
                            "🔥 Разморозить + снять локдаун",
                            format!("admin_confirm_req_massunfreeze_{}", chat_id),
                        ),
                    ]);
                    rows.push(vec![
                        InlineKeyboardButton::callback(
                            "🧹 Полный сброс наказаний",
                            format!("admin_confirm_req_massreset_{}", chat_id),
                        ),
                    ]);
                }
                "mass" => {}
                _ => {}
            }
            if section != "main" {
                rows.push(vec![
                    InlineKeyboardButton::callback("⬅️ Назад в «Действия»", format!("admin_tab_actions_{}", chat_id)),
                ]);
            }
        }
        _ => {
            rows.push(vec![
                InlineKeyboardButton::callback("👥 Участники", format!("admin_actions_sub_users_{}", chat_id)),
                InlineKeyboardButton::callback("🎭 Развлечения", format!("admin_actions_sub_fun_{}", chat_id)),
                InlineKeyboardButton::callback("⚙️ Сервис", format!("admin_actions_sub_service_{}", chat_id)),
            ]);
        }
    }

    if !is_actions_tab {
        rows.push(vec![
            InlineKeyboardButton::callback("📖 Команды", format!("show_mod_commands_{}", chat_id)),
            InlineKeyboardButton::callback("🎮 Меню чата", format!("open_user_menu_{}", chat_id)),
        ]);
    }

    rows.push(vec![
        InlineKeyboardButton::url("🌐 Web Dashboard & TMA", get_dashboard_url()),
        InlineKeyboardButton::callback("🔄 Обновить", format!("admin_refresh_{}", chat_id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback("✖ Закрыть", format!("admin_close_{}", chat_id)),
    ]);

    InlineKeyboardMarkup::new(rows)
}

pub fn format_ai_cat_mode(mode: &str) -> &'static str {
    match mode {
        "strict" => "🔴 Строго",
        "off" => "⚫ Выкл",
        _ => "🟡 Норма",
    }
}

pub fn render_ai_tuning_text(
    chat: &ManagedChat,
    ai_provider: &str,
    local_model: &str,
    scan_stickers: bool,
    feedback_count: usize,
) -> String {
    let engine_label = match ai_provider {
        "local_only" => format!("🖥️ Строго ПК (Ollama <code>{}</code>)", local_model),
        "groq" => "☁️ Облако (Groq)".to_string(),
        _ => format!("⚡ Авто: ПК Ollama (<code>{}</code>) → Groq", local_model),
    };
    let sens_label = match chat.ai_sensitivity {
        1 => "🟢 Мягкий (порог 88%)",
        3 => "🔴 Строгий (порог 65%)",
        _ => "🟡 Баланс (порог 78%)",
    };
    let rules_preview = if chat.custom_ai_rules.trim().is_empty() {
        "<i>не заданы</i>".to_string()
    } else {
        html_escape(chat.custom_ai_rules.trim())
    };
    let wl_preview = if chat.custom_ai_whitelist_words.is_empty() {
        "<i>нет</i>".to_string()
    } else {
        html_escape(&chat.custom_ai_whitelist_words.join(", "))
    };
    let faq_status = if chat.ai_faq.trim().is_empty() {
        "<i>не задан</i>".to_string()
    } else {
        format!("🟢 Задан (<code>{}</code> симв.)", chat.ai_faq.trim().chars().count())
    };
    let stk_status = if scan_stickers { "🟢 ВКЛ" } else { "⚫ ВЫКЛ" };
    let dj_status = if chat.ai_double_judge { "🟢 ВКЛ (4B → 120B)" } else { "⚫ ВЫКЛ" };
    let nb_status = if chat.ai_newbie_strict { "🟢 ВКЛ" } else { "⚫ ВЫКЛ" };

    format!(
        "<b>▪ APEX AI // КОНФИГУРАЦИЯ И ОБУЧЕНИЕ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\
        <b>Движок:</b> {}\n\
        <b>Двойной судья:</b> {}  |  <b>Стаж:</b> {}\n\
        <b>База порога:</b> {}  |  <b>Стикеры:</b> {}\n\
        <b>Авто-доверие:</b> от <code>300</code> сообщ. (0 варнов)\n\
        <b>Память ИИ:</b> <code>{}</code> кейсов  |  <b>FAQ:</b> {}\n\
        <b>Исключения:</b> {}\n\
        <b>Правила чата:</b>\n\
        <blockquote>{}</blockquote>\n\
        <b>Категории:</b> Нарко {} | Нацизм {} | Реклама {} | 18+/Докс {}",
        html_escape(&chat.title),
        engine_label,
        dj_status,
        nb_status,
        sens_label,
        stk_status,
        feedback_count,
        faq_status,
        wl_preview,
        rules_preview,
        format_ai_cat_mode(&chat.ai_cat_drugs),
        format_ai_cat_mode(&chat.ai_cat_nazism),
        format_ai_cat_mode(&chat.ai_cat_ads),
        format_ai_cat_mode(&chat.ai_cat_nsfw),
    )
}

pub fn render_ai_accuracy_report_text(
    chat_title: &str,
    auto_learn: bool,
    mem_limit: usize,
    confirmed: u64,
    false_pos: u64,
    examples_cnt: usize,
    vision_scanned: u64,
    vision_blocked: u64,
) -> String {
    let total_fb = confirmed + false_pos;
    let accuracy = if total_fb == 0 {
        100.0
    } else {
        (confirmed as f64 / total_fb as f64) * 100.0
    };
    format!(
        "<b>▪ APEX AI // ОТЧЁТ ТОЧНОСТИ И ОБУЧЕНИЯ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\
        <b>Самообучение:</b> {}\n\
        <b>Память кейсов:</b> <code>{} / {}</code>\n\n\
        <b>Обратная связь из логов:</b>\n\
        • Подтверждено (✓ Верно): <code>{}</code>\n\
        • Отклонено (✖ Ложное): <code>{}</code>\n\
        • Точность решений: <code>{:.1}%</code>\n\n\
        <b>Apex Vision (Медиа):</b>\n\
        • Проверено файлов: <code>{}</code>\n\
        • Заблокировано: <code>{}</code>",
        html_escape(chat_title),
        if auto_learn { "🟢 ВКЛ (расширяется по логам)" } else { "⚫ ВЫКЛ" },
        examples_cnt,
        mem_limit,
        confirmed,
        false_pos,
        accuracy,
        vision_scanned,
        vision_blocked,
    )
}

pub fn build_ai_tuning_keyboard(
    chat_id: i64,
    chat: &ManagedChat,
    ai_provider: &str,
    scan_stickers: bool,
    feedback_count: usize,
) -> InlineKeyboardMarkup {
    let p_mark = |key: &str, label: &str| {
        if ai_provider == key { format!("✅ {}", label) } else { label.to_string() }
    };
    let s_mark = |val: u8, label: &str| {
        if chat.ai_sensitivity == val { format!("✅ {}", label) } else { label.to_string() }
    };
    let stk_label = if scan_stickers { "🎭 Стикеры: ВКЛ" } else { "🎭 Стикеры: ВЫКЛ" };
    let dj_label = if chat.ai_double_judge { "⚖️ Двойной судья: ВКЛ" } else { "⚖️ Двойной судья: ВЫКЛ" };
    let nb_label = if chat.ai_newbie_strict { "👁️ Стаж (Нов/Стар): ВКЛ" } else { "👁️ Стаж (Нов/Стар): ВЫКЛ" };

    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(p_mark("local", "🖥️ ПК+Резерв"), format!("admin_ai_prov_local_{}", chat_id)),
            InlineKeyboardButton::callback(p_mark("local_only", "💻 Только ПК"), format!("admin_ai_prov_local_only_{}", chat_id)),
            InlineKeyboardButton::callback(p_mark("groq", "☁️ Groq"), format!("admin_ai_prov_groq_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(s_mark(1, "🟢 Мягкий"), format!("admin_ai_sens_1_{}", chat_id)),
            InlineKeyboardButton::callback(s_mark(2, "🟡 Баланс"), format!("admin_ai_sens_2_{}", chat_id)),
            InlineKeyboardButton::callback(s_mark(3, "🔴 Строгий"), format!("admin_ai_sens_3_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(format!("💊 Нарко: {}", format_ai_cat_mode(&chat.ai_cat_drugs)), format!("admin_ai_cat_drugs_{}", chat_id)),
            InlineKeyboardButton::callback(format!("☣️ Нацизм: {}", format_ai_cat_mode(&chat.ai_cat_nazism)), format!("admin_ai_cat_nazism_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(format!("📢 Реклама: {}", format_ai_cat_mode(&chat.ai_cat_ads)), format!("admin_ai_cat_ads_{}", chat_id)),
            InlineKeyboardButton::callback(format!("🔞 18+/Докс: {}", format_ai_cat_mode(&chat.ai_cat_nsfw)), format!("admin_ai_cat_nsfw_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(dj_label, format!("admin_ai_dj_{}", chat_id)),
            InlineKeyboardButton::callback(nb_label, format!("admin_ai_newbie_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(stk_label, format!("admin_ai_stickers_{}", chat_id)),
            InlineKeyboardButton::callback("🧪 Тест фразы", format!("admin_ai_test_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("✏️ Правила чата", format!("admin_ai_rules_{}", chat_id)),
            InlineKeyboardButton::callback("🏷️ Слова-исключения", format!("admin_ai_wl_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("❓ ИИ-FAQ чата", format!("admin_ai_faq_{}", chat_id)),
            InlineKeyboardButton::callback(format!("🎓 Память ({})", feedback_count), format!("admin_ai_fb_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🧠 Авто-обучение", format!("admin_ai_autolearn_{}", chat_id)),
            InlineKeyboardButton::callback("📊 Отчёт ИИ", format!("admin_ai_report_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("⬅️ Назад", format!("admin_tab_modules_{}", chat_id)),
        ],
    ])
}

pub fn render_ai_feedback_list_text(examples: &[crate::db::AiFeedbackExample]) -> String {
    if examples.is_empty() {
        return "🎓 <b>ПАМЯТЬ ОБУЧЕНИЯ ИИ</b>\n\n<i>Пока примеров нет.\nНажимайте «✅ Ложное» в логах или отвечайте <code>/spam</code> на пропущенный спам в чате.</i>".to_string();
    }
    let mut out = format!("🎓 <b>ПАМЯТЬ ОБУЧЕНИЯ ИИ (<code>{}</code> шт.)</b>\n━━━━━━━━━━━━━━━\n", examples.len());
    for (idx, ex) in examples.iter().enumerate() {
        let icon = if ex.is_violation { "🚫 Спам" } else { "✅ Норма" };
        let short_txt: String = ex.text.chars().take(70).collect();
        out.push_str(&format!(
            "<code>#{}</code> {} · <i>{}</i>\n",
            idx + 1,
            icon,
            html_escape(&short_txt)
        ));
    }
    out.push_str("\n👇 <i>Нажмите номер ниже, чтобы удалить пример:</i>");
    out
}

pub fn build_ai_feedback_list_keyboard(chat_id: i64, count: usize) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    let mut current_row = Vec::new();
    for idx in 0..count {
        current_row.push(InlineKeyboardButton::callback(
            format!("🗑️ #{}", idx + 1),
            format!("admin_ai_fb_del_{}_{}", idx, chat_id),
        ));
        if current_row.len() == 4 {
            rows.push(current_row);
            current_row = Vec::new();
        }
    }
    if !current_row.is_empty() {
        rows.push(current_row);
    }
    rows.push(vec![
        InlineKeyboardButton::callback("🧹 Очистить всё", format!("admin_ai_fb_clear_{}", chat_id)),
        InlineKeyboardButton::callback("⬅️ Назад в Тюнинг", format!("admin_ai_tuning_{}", chat_id)),
    ]);
    InlineKeyboardMarkup::new(rows)
}

pub fn render_god_mode_text(
    chat_title: &str,
    shield_count: usize,
    snapshot_info: &str,
    is_quarantine: bool,
    auto_backup: bool,
) -> String {
    let q_str = if is_quarantine { "🔴 АКТИВЕН" } else { "⚫ Выкл" };
    let b_str = if auto_backup { "🟢 Каждые 24ч" } else { "⚫ Ручной" };
    format!(
        "<b>▪ APEX GOD MODE // ВЕРХОВНЫЙ ДОСТУП</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>  |  <b>Доступ:</b> Creator [Ур.5]\n\
        <b>Щит Создателя:</b> <code>{}</code> чел.\n\
        <b>Карантин админов:</b> {}\n\
        <b>Слепок настроек:</b> <code>{}</code>\n\
        <b>Авто-бэкап:</b> {}",
        html_escape(chat_title),
        shield_count,
        q_str,
        html_escape(snapshot_info),
        b_str
    )
}

pub fn build_god_mode_keyboard(chat_id: i64, is_quarantine: bool) -> InlineKeyboardMarkup {
    let q_btn = if is_quarantine { "🟢 Снять карантин" } else { "🤐 Карантин админов" };
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🎄 Загадки и ивенты", format!("god_menu_riddles_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🕊️ Всеобщая амнистия", format!("god_act_amnesty_{}", chat_id)),
            InlineKeyboardButton::callback("📢 Голос Свыше", format!("god_act_voice_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("👑 Неприкасаемые", format!("god_menu_imm_{}", chat_id)),
            InlineKeyboardButton::callback("🕵️ Аудит админов", format!("god_menu_audit_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🛡️ Щит Создателя", format!("god_menu_shield_{}", chat_id)),
            InlineKeyboardButton::callback(q_btn, format!("god_act_quarantine_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("💾 Точка сохранения", format!("god_menu_backup_{}", chat_id)),
            InlineKeyboardButton::callback("🎁 Божественный Дроп", format!("god_menu_drop_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🎭 Настройка ролей", format!("god_menu_roles_{}", chat_id)),
            InlineKeyboardButton::callback("🌐 Центр Админов (HQ)", format!("god_menu_hq_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🔐 Сменить пароль", format!("god_act_changepass_{}", chat_id)),
            InlineKeyboardButton::callback("👁️ Apex Vision AI", format!("god_menu_vision_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🖥️ Управление ПК", format!("god_menu_pc_{}", chat_id)),
            InlineKeyboardButton::url("🌐 Web Dashboard & TMA", get_dashboard_url()),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в панель", format!("open_admin_panel_{}", chat_id)),
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
        ],
    ])
}

pub fn render_god_events_text(chat_title: &str) -> String {
    format!(
        "<b>▪ APEX GOD MODE // ЗАГАДКИ И ИВЕНТЫ</b>\n\
        <code>───────────────────────</code>\n\
        <b>Чат:</b> <code>{}</code>\n\n\
        <b>⚡ Быстрые вызовы (сразу, без ожидания кулдауна):</b>\n\
        • 🎲 Случайная загадка Гринча\n\
        • 5 и 6 огоньков — только загадки выбранной сложности\n\
        • 🎅 Загадка Деда Мороза\n\
        • 🎁 Рейд Деда Мороза (5 подарков по +75 🪙 / +10 ❄️)\n\
        • 📢 Анонс Гринча\n\
        • ♻️ Сброс 2-часового кулдауна Гринча\n\n\
        <i>Загадки и анонсы подчиняются автоудалению через 10 минут, но активные загадки остаются до ответа или замены.</i>",
        html_escape(chat_title)
    )
}

pub fn build_god_events_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🎲 Случайная загадка", format!("god_riddle_grinch_any_{}", chat_id)),
            InlineKeyboardButton::callback("🔥5 огоньков", format!("god_riddle_grinch_5_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🔥6 огоньков", format!("god_riddle_grinch_6_{}", chat_id)),
            InlineKeyboardButton::callback("🎅 Загадка Деда Мороза", format!("god_riddle_santa_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🎁 Рейд Деда Мороза", format!("god_santa_raid_{}", chat_id)),
            InlineKeyboardButton::callback("📢 Анонс Гринча", format!("god_grinch_announce_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("♻️ Сбросить кулдаун Гринча", format!("god_grinch_reset_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
        ],
    ])
}

pub fn build_god_vision_keyboard(chat_id: i64, s: &crate::db::VisionSettings) -> InlineKeyboardMarkup {
    let p_btn = if s.scan_photos { "📸 Фото: 🟢" } else { "📸 Фото: ⚫" };
    let v_btn = if s.scan_videos { "🎥 Видео: 🟢" } else { "🎥 Видео: ⚫" };
    let vn_btn = if s.scan_video_notes { "📹 Кружки: 🟢" } else { "📹 Кружки: ⚫" };
    let qr_btn = if s.scan_qr { "🏁 QR-коды: 🟢" } else { "🏁 QR-коды: ⚫" };
    let stk_btn = if s.scan_stickers { "🎭 Стикеры: 🟢" } else { "🎭 Стикеры: ⚫" };
    let act_label = match s.action.as_str() {
        "ban" => "⚖️ Санкция: 🔨 Бан",
        "delete_only" => "⚖️ Санкция: 🗑️ Снос",
        _ => "⚖️ Санкция: ⏳ Мут 2м",
    };

    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(p_btn, format!("god_toggle_vision_photo_{}", chat_id)),
            InlineKeyboardButton::callback(v_btn, format!("god_toggle_vision_video_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(vn_btn, format!("god_toggle_vision_vnote_{}", chat_id)),
            InlineKeyboardButton::callback(qr_btn, format!("god_toggle_vision_qr_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(stk_btn, format!("god_toggle_vision_stickers_{}", chat_id)),
            InlineKeyboardButton::callback(act_label, format!("god_cycle_vision_act_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::url("🌐 Открыть Vision Radar", get_dashboard_url()),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        ],
    ])
}

pub fn render_god_vision_text(s: &crate::db::VisionSettings, scanned: u64, blocked: u64) -> String {
    let pill = |v: bool, label: &str| if v { format!("🟢 {}", label) } else { format!("⚫ {}", label) };
    format!(
        "👁️ <b>APEX VISION AI · НЕЙРО-РАДАР</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>🧠 Компьютерное зрение <b>Qwen Vision 27B</b> сканирует весь медиа-поток в реальном времени:\n\
        {}  ·  {}  ·  {}\n\
        {}  ·  {}\n\
        ⚖️ <b>Политика санкций:</b> <code>{}</code></blockquote>\n\
        ╭ 📊 <b>Телеметрия сканера:</b>\n\
        ├ 🔎 Проверено медиа: <b>{}</b>\n\
        ╰ 🛡️ Пресечено угроз: <b>{}</b>\n\n\
        ✨ <i>Нажмите на кнопки ниже для тонкой настройки:</i>",
        pill(s.scan_photos, "Фото"),
        pill(s.scan_videos, "Видео"),
        pill(s.scan_video_notes, "Кружки"),
        pill(s.scan_qr, "QR-коды"),
        pill(s.scan_stickers, "Стикеры"),
        match s.action.as_str() {
            "ban" => "🔨 Бан нарушителя",
            "delete_only" => "🗑️ Тихое удаление",
            _ => "⏳ Мут 2 минуты",
        },
        scanned,
        blocked
    )
}

pub fn render_god_imm_text(immunes: &[(u64, i64, Option<String>, String)]) -> String {
    let mut out = String::from(
        "👑 <b>APEX SENTINEL · НЕПРИКАСАЕМЫЕ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>🛡️ Абсолютный иммунитет от любых варнов, мутов, банов и авто-фильтров модерации.</blockquote>\n"
    );
    if immunes.is_empty() {
        out.push_str("\n<i>📭 Список неприкасаемых пока пуст.</i>\n");
    } else {
        out.push_str(&format!("\n<blockquote>📋 <b>Активные привилегии (<code>{}</code>):</b>\n", immunes.len()));
        let now = chrono::Utc::now().timestamp();
        for (i, (uid, exp, un, fn_str)) in immunes.iter().enumerate().take(15) {
            let user_repr = if let Some(u) = un {
                format!("@{} ({})", u, html_escape(fn_str))
            } else {
                html_escape(fn_str)
            };
            let time_str = if *exp <= 0 {
                "Навсегда ♾️".to_string()
            } else if *exp > now {
                let left_secs = *exp - now;
                let days = left_secs / 86400;
                let hours = (left_secs % 86400) / 3600;
                format!("⏳ {}д {}ч", days, hours)
            } else {
                "⌛ Истёк".to_string()
            };
            out.push_str(&format!(
                "{}. <b>{}</b> · <code>{}</code> — <i>{}</i>\n",
                i + 1, user_repr, uid, time_str
            ));
        }
        out.push_str("</blockquote>");
    }
    out.push_str("\n✨ <i>Нажмите кнопку ниже, чтобы аннулировать иммунитет в 1 клик:</i>");
    out
}

pub fn build_god_imm_keyboard(chat_id: i64, immunes: &[(u64, i64, Option<String>, String)]) -> InlineKeyboardMarkup {
    let mut rows = Vec::new();
    for (uid, _, un, fn_str) in immunes.iter().take(8) {
        let name = un.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| fn_str.clone());
        let short_name = if name.chars().count() > 14 {
            format!("{}...", name.chars().take(11).collect::<String>())
        } else {
            name
        };
        rows.push(vec![
            InlineKeyboardButton::callback(
                format!("🗑️ Снять {}", short_name),
                format!("god_imm_del_{}_{}", uid, chat_id)
            )
        ]);
    }
    rows.push(vec![
        InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
    ]);
    InlineKeyboardMarkup::new(rows)
}

pub fn render_god_audit_text(report: &[(u64, String, Option<String>, u32, i64)]) -> String {
    let mut out = String::from(
        "🕵️ <b>APEX SENTINEL · АУДИТ АДМИНОВ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>📊 Мониторинг модераторских действий и активности команды за последние 24 часа:</blockquote>\n"
    );
    if report.is_empty() {
        out.push_str("\n<i>📭 Нет зарегистрированных администраторов.</i>\n");
    } else {
        out.push_str("\n<blockquote>");
        let now = chrono::Utc::now().timestamp();
        for (i, (uid, fn_str, un, count, last_ts)) in report.iter().enumerate().take(15) {
            let user_repr = if let Some(u) = un {
                format!("@{} ({})", u, html_escape(fn_str))
            } else {
                html_escape(fn_str)
            };
            let (status_badge, last_str) = if *last_ts <= 0 {
                ("💤 Спит", "нет действий".to_string())
            } else {
                let diff = now - *last_ts;
                let ago = if diff < 60 {
                    "только что".to_string()
                } else if diff < 3600 {
                    format!("{} мин. назад", diff / 60)
                } else if diff < 86400 {
                    format!("{} ч. назад", diff / 3600)
                } else {
                    format!("{} дн. назад", diff / 86400)
                };
                let badge = if diff < 3600 && *count >= 5 {
                    "🔥 Супер-актив"
                } else if diff < 86400 && *count > 0 {
                    "🟢 В строю"
                } else {
                    "💤 Спит"
                };
                (badge, ago)
            };
            out.push_str(&format!(
                "{}. <b>{}</b> · <code>{}</code>\n   ⚡ Действий: <b>{}</b> · {} · {}\n",
                i + 1, user_repr, uid, count, last_str, status_badge
            ));
        }
        out.push_str("</blockquote>");
    }
    out.push_str("\n✨ <i>Каждое действие фиксируется в реальном времени.</i>");
    out
}

pub fn build_god_audit_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🔄 Обновить", format!("god_menu_audit_{}", chat_id)),
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("✖ Закрыть", "close_panel".to_string()),
        ],
    ])
}

pub fn render_god_roles_text(
    role_users: &std::collections::HashMap<u64, Vec<String>>,
    users_info: &std::collections::HashMap<u64, (Option<String>, String)>,
) -> String {
    let mut owner_lines = Vec::new();
    let mut leadership_lines = Vec::new();
    let mut head_lines = Vec::new();
    let mut senior_lines = Vec::new();
    let mut junior_lines = Vec::new();

    for (&uid, roles) in role_users {
        let (un_opt, fn_str) = users_info.get(&uid).cloned().unwrap_or((None, format!("ID {}", uid)));
        let name_str = if let Some(un) = un_opt {
            format!("@{} ({})", un, html_escape(&fn_str))
        } else {
            html_escape(&fn_str)
        };
        let line = format!("• <b>{}</b> (<code>{}</code>)", name_str, uid);

        if roles.contains(&"owner".to_string()) || roles.contains(&"Владелец бота".to_string()) {
            owner_lines.push(line.clone());
        }
        if roles.contains(&"leadership".to_string()) || roles.contains(&"Руководство".to_string()) {
            leadership_lines.push(line.clone());
        }
        if roles.contains(&"head_admin".to_string()) || roles.contains(&"Главный администратор".to_string()) {
            head_lines.push(line.clone());
        }
        if roles.contains(&"senior_admin".to_string()) || roles.contains(&"Старший администратор".to_string()) {
            senior_lines.push(line.clone());
        }
        if roles.contains(&"junior_admin".to_string()) || roles.contains(&"Младший администратор".to_string()) {
            junior_lines.push(line);
        }
    }

    let mut body = String::from("<blockquote>");
    body.push_str("👑 <b>Владелец бота</b>\n");
    if owner_lines.is_empty() {
        body.push_str("<i>Главный создатель</i>\n\n");
    } else {
        body.push_str(&owner_lines.join("\n"));
        body.push_str("\n\n");
    }

    body.push_str("⚜️ <b>Руководство</b>\n");
    if leadership_lines.is_empty() {
        body.push_str("<i>Не назначено</i>\n\n");
    } else {
        body.push_str(&leadership_lines.join("\n"));
        body.push_str("\n\n");
    }

    body.push_str("💎 <b>Главные администраторы</b>\n");
    if head_lines.is_empty() {
        body.push_str("<i>Не назначено</i>\n\n");
    } else {
        body.push_str(&head_lines.join("\n"));
        body.push_str("\n\n");
    }

    body.push_str("🛡️ <b>Старшие администраторы</b>\n");
    if senior_lines.is_empty() {
        body.push_str("<i>Не назначено</i>\n\n");
    } else {
        body.push_str(&senior_lines.join("\n"));
        body.push_str("\n\n");
    }

    body.push_str("🔰 <b>Младшие администраторы</b>\n");
    if junior_lines.is_empty() {
        body.push_str("<i>Не назначено</i>\n");
    } else {
        body.push_str(&junior_lines.join("\n"));
        body.push_str("\n");
    }
    body.push_str("</blockquote>");

    format!(
        "🎭 <b>APEX · ИЕРАРХИЯ РОЛЕЙ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        {}\n\
        💡 <i>Каждый администратор может иметь до 2 ролей одновременно.</i>",
        body
    )
}

pub fn build_god_roles_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("⚡ Быстро из списка", format!("god_role_quick_{}", chat_id)),
            InlineKeyboardButton::callback("➕ По @username", format!("god_role_add_pick_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("➖ Снять роль", format!("god_role_del_pick_{}", chat_id)),
            InlineKeyboardButton::callback("🧹 Снять всех", format!("god_role_clear_all_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("⚙️ Права и ранги (Ур. 1–5)", format!("god_role_perms_menu_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        ],
    ])
}

pub async fn render_god_roles_view(db: &Database) -> String {
    let role_users = db.get_all_role_users().await;
    let mut users_info = std::collections::HashMap::new();
    for &uid in role_users.keys() {
        let (un, fnm) = db.get_user_display_info(uid).await;
        users_info.insert(uid, (un, fnm));
    }
    render_god_roles_text(&role_users, &users_info)
}

pub async fn collect_pc_status_text(http_client: &reqwest::Client) -> String {
    let gpu_line = match tokio::process::Command::new("nvidia-smi")
        .args(["--query-gpu=name,memory.used,memory.total,temperature.gpu,utilization.gpu", "--format=csv,noheader,nounits"])
        .output()
        .await
    {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let parts: Vec<&str> = s.lines().next().unwrap_or("").split(',').map(|p| p.trim()).collect();
            if parts.len() >= 5 {
                format!("{} · VRAM {}/{} МБ · {}°C · {}%", parts[0], parts[1], parts[2], parts[3], parts[4])
            } else if !s.is_empty() {
                s
            } else {
                "Нет данных".to_string()
            }
        }
        _ => "Недоступно".to_string(),
    };

    let ollama_ok = http_client
        .get("http://127.0.0.1:11434/api/tags")
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    let voice_ok = tokio::net::TcpStream::connect("127.0.0.1:5005")
        .await
        .is_ok();

    let dash_ok = tokio::net::TcpStream::connect("127.0.0.1:8090")
        .await
        .is_ok();

    let status_dot = |ok: bool| if ok { "🟢 Работает" } else { "🔴 Офлайн" };
    let dash_url = get_dashboard_url();

    format!(
        "🖥️ <b>GOD MODE · УПРАВЛЕНИЕ ПК</b>\n\
        ━━━━━━━━━━━━━━━\n\
        ╭ 🎮 <b>GPU:</b> <code>{}</code>\n\
        ├ 🧠 <b>Ollama (11434):</b> {}\n\
        ├ 🎵 <b>Войс/Кино (5005):</b> {}\n\
        ├ 🌐 <b>Дашборд (8090):</b> {}\n\
        ╰ 🔗 <b>Туннель:</b> <code>{}</code>\n\n\
        👇 <i>Удалённые действия с локальным ПК:</i>",
        html_escape(&gpu_line),
        status_dot(ollama_ok),
        status_dot(voice_ok),
        status_dot(dash_ok),
        html_escape(dash_url.as_str()),
    )
}

pub fn build_god_pc_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🔄 Обновить статус", format!("god_menu_pc_{}", chat_id)),
            InlineKeyboardButton::callback("📜 Логи ПК", format!("god_pc_logs_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🧠 Рестарт Ollama", format!("god_pc_restart_ollama_{}", chat_id)),
            InlineKeyboardButton::callback("🎵 Рестарт Войса", format!("god_pc_restart_voice_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🌐 Рестарт Дашборд+Туннель", format!("god_pc_restart_dash_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("⚡ Перезагрузить ПК", format!("god_pc_reboot_ask_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        ],
    ])
}

pub fn render_god_hq_text(
    chat_count: usize,
    global_ban_count: usize,
    kpi: &[(u64, u32, i64, Option<String>, Option<String>)],
) -> String {
    let mut kpi_block = String::new();
    if kpi.is_empty() {
        kpi_block.push_str("<i>Статистика действий админов пока пуста.</i>");
    } else {
        for (idx, (uid, cnt, _ts, un, fnm)) in kpi.iter().take(7).enumerate() {
            let name = fnm.as_deref().unwrap_or("Админ");
            let u_str = un.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| format!("<code>{}</code>", uid));
            kpi_block.push_str(&format!(
                "{}. <b>{}</b> ({}) — <code>{}</code> действ.\n",
                idx + 1,
                html_escape(name),
                u_str,
                cnt
            ));
        }
    }
    format!(
        "🌐 <b>GOD MODE · ЦЕНТР АДМИНОВ (HQ)</b>\n\
        ━━━━━━━━━━━━━━━\n\
        ╭ 📡 <b>Чатов в сетке:</b> <code>{}</code>\n\
        ╰ 🚫 <b>Глобал-бан лист:</b> <code>{}</code> чел.\n\n\
        📊 <b>KPI Администраторов:</b>\n\
        <blockquote>{}</blockquote>\n\
        👇 <i>Выберите действие для всей сетки чатов:</i>",
        chat_count,
        global_ban_count,
        kpi_block.trim_end()
    )
}

pub fn build_god_hq_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🚫 Глобал-бан (все чаты)", format!("god_hq_gban_{}", chat_id)),
            InlineKeyboardButton::callback("⏪ Откат Рейда", format!("god_menu_rollback_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("📋 Клонировать ИИ+FAQ на все чаты", format!("god_hq_clone_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("admin_act_godmode_{}", chat_id)),
        ],
    ])
}

pub fn render_god_rollback_text(msg_5m: usize, msg_15m: usize, msg_30m: usize) -> String {
    format!(
        "⏪ <b>GOD MODE · ОТКАТ РЕЙДА (ROLLBACK)</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>Удаляет все зафиксированные сообщения и банит участников, написавших в выбранное окно времени (кроме админов и Щита).</blockquote>\n\
        • За <b>5 минут</b>: <code>{}</code> сообщ.\n\
        • За <b>15 минут</b>: <code>{}</code> сообщ.\n\
        • За <b>30 минут</b>: <code>{}</code> сообщ.",
        msg_5m, msg_15m, msg_30m
    )
}

pub fn build_god_rollback_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🗑️ Снести 5 мин", format!("god_rollback_exec_5_{}", chat_id)),
            InlineKeyboardButton::callback("🗑️ Снести 15 мин", format!("god_rollback_exec_15_{}", chat_id)),
            InlineKeyboardButton::callback("🗑️ Снести 30 мин", format!("god_rollback_exec_30_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в HQ", format!("god_menu_hq_{}", chat_id)),
        ],
    ])
}

pub fn render_role_perms_text(perms_map: &std::collections::HashMap<String, crate::db::RolePermissions>) -> String {
    let mut text = String::from("⚙️ <b>APEX · ИЕРАРХИЯ И ПРАВА (IRIS-СТИЛЬ)</b>\n━━━━━━━━━━━━━━━\n");
    let roles = [
        ("Младший администратор", "junior_admin"),
        ("Старший администратор", "senior_admin"),
        ("Главный администратор", "head_admin"),
        ("Руководство", "leadership"),
    ];
    let defaults = crate::db::default_role_permissions();
    for (label, key) in roles {
        let p = perms_map
            .get(key)
            .or_else(|| perms_map.get(label))
            .cloned()
            .unwrap_or_else(|| defaults[key].clone());
        let max_m = if p.max_mute_secs == 0 { "∞".to_string() } else { format_duration(p.max_mute_secs) };
        let ban_lim = if p.daily_ban_limit == 0 { "∞".to_string() } else { p.daily_ban_limit.to_string() };
        let flag = |b: bool| if b { "🟢" } else { "🔴" };
        text.push_str(&format!(
            "<blockquote>💠 <b>{}</b> · <b>Ур.{}</b>\n\
            ⏳ Мут: <b>{}</b> · 🔨 Лимит/д: <b>{}</b>\n\
            Бан {} · Кик {} · Варн {} · Настр {} · ИИ {} · ГлобБан {}</blockquote>\n",
            label,
            p.rank.max(1),
            max_m,
            ban_lim,
            flag(p.can_ban),
            flag(p.can_kick),
            flag(p.can_warn),
            flag(p.can_settings),
            flag(p.can_ai_tuning),
            flag(p.can_global_ban),
        ));
    }
    text.push_str("✨ <i>Нажмите на роль ниже, чтобы настроить её уровень и права:</i>");
    text
}

pub fn build_role_perms_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🔰 Младший", format!("god_role_cfg_jun_{}", chat_id)),
            InlineKeyboardButton::callback("🛡️ Старший", format!("god_role_cfg_sen_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("⚡ Главный", format!("god_role_cfg_head_{}", chat_id)),
            InlineKeyboardButton::callback("⚜️ Руководство", format!("god_role_cfg_lead_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад к ролям", format!("god_menu_roles_{}", chat_id)),
        ],
    ])
}

pub fn render_single_role_cfg_text(role_label: &str, p: &crate::db::RolePermissions) -> String {
    let max_m = if p.max_mute_secs == 0 { "Без лимита".to_string() } else { format_duration(p.max_mute_secs) };
    let ban_lim = if p.daily_ban_limit == 0 { "Без лимита".to_string() } else { format!("{} / день", p.daily_ban_limit) };
    let flag = |b: bool| if b { "🟢 Разрешено" } else { "🔴 Запрещено" };
    format!(
        "🎛️ <b>НАСТРОЙКА РОЛИ · {}</b>\n\
        ━━━━━━━━━━━━━━━\n\
        ╭ 📊 <b>Уровень (Ирис-ранг):</b> <code>Ур.{}</code>\n\
        ├ ⏳ <b>Макс. мут:</b> <code>{}</code>\n\
        ├ 🔨 <b>Лимит банов:</b> <code>{}</code>\n\
        ├ 🔨 <b>Бан:</b> {}\n\
        ├ 👢 <b>Кик:</b> {}\n\
        ├ ⚠️ <b>Варн:</b> {}\n\
        ├ 🔊 <b>Размут:</b> {}\n\
        ├ ⚙️ <b>Настройки чата:</b> {}\n\
        ├ 🧠 <b>ИИ-Тюнинг:</b> {}\n\
        ╰ 🌐 <b>Глобал-бан сетки:</b> {}",
        role_label,
        p.rank.max(1),
        max_m,
        ban_lim,
        flag(p.can_ban),
        flag(p.can_kick),
        flag(p.can_warn),
        flag(p.can_unmute),
        flag(p.can_settings),
        flag(p.can_ai_tuning),
        flag(p.can_global_ban),
    )
}

pub fn build_single_role_cfg_keyboard(chat_id: i64, r_code: &str, p: &crate::db::RolePermissions) -> InlineKeyboardMarkup {
    let mark = |b: bool, txt: &str| if b { format!("🟢 {}", txt) } else { format!("🔴 {}", txt) };
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(format!("📊 Уровень: {} (+1)", p.rank.max(1)), format!("god_tog_{}_rank_{}", r_code, chat_id)),
            InlineKeyboardButton::callback("⏳ Сменить макс. мут", format!("god_tog_{}_mute_{}", r_code, chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(mark(p.can_ban, "Бан"), format!("god_tog_{}_ban_{}", r_code, chat_id)),
            InlineKeyboardButton::callback(mark(p.can_kick, "Кик"), format!("god_tog_{}_kick_{}", r_code, chat_id)),
            InlineKeyboardButton::callback(mark(p.can_warn, "Варн"), format!("god_tog_{}_warn_{}", r_code, chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(mark(p.can_unmute, "Размут"), format!("god_tog_{}_unmute_{}", r_code, chat_id)),
            InlineKeyboardButton::callback(mark(p.can_settings, "Настройки"), format!("god_tog_{}_settings_{}", r_code, chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(mark(p.can_ai_tuning, "ИИ-Тюнинг"), format!("god_tog_{}_ai_{}", r_code, chat_id)),
            InlineKeyboardButton::callback(mark(p.can_global_ban, "Глобал-бан"), format!("god_tog_{}_gban_{}", r_code, chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🔨 Лимит банов/день", format!("god_tog_{}_banlim_{}", r_code, chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Ко всем ролям", format!("god_role_perms_menu_{}", chat_id)),
        ],
    ])
}

pub fn render_god_shield_text(shield_users: &[u64]) -> String {
    let mut list = String::new();
    if shield_users.is_empty() {
        list.push_str("<i>📭 Список пуст. Иммунитет есть только у Создателя.</i>\n");
    } else {
        list.push_str(&format!("📋 <b>Избранные (<code>{}</code>):</b>\n", shield_users.len()));
        for (idx, uid) in shield_users.iter().enumerate() {
            list.push_str(&format!("{}. 👑 <code>{}</code>\n", idx + 1, uid));
        }
    }
    format!(
        "🛡️ <b>APEX · ЩИТ СОЗДАТЕЛЯ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>💎 Полная защита от любых фильтров, ограничений, слоумода, рофло-режимов и действий модерации.</blockquote>\n\
        <blockquote>{}</blockquote>\n\
        ✨ <i>Управляйте белым списком ниже:</i>",
        list.trim_end()
    )
}

pub fn build_god_shield_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("➕ Добавить в Щит", format!("god_shield_add_{}", chat_id)),
            InlineKeyboardButton::callback("➖ Удалить из Щита", format!("god_shield_del_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("open_god_mode_{}", chat_id)),
        ],
    ])
}

pub fn render_god_backup_text(snapshot: Option<&crate::db::ChatSnapshot>, auto_backup: bool) -> String {
    let snap_str = if let Some(s) = snapshot {
        chrono::DateTime::from_timestamp(s.created_at, 0)
            .map(|dt| dt.format("%d.%m.%Y %H:%M").to_string())
            .unwrap_or_else(|| "Создан".to_string())
    } else {
        "Отсутствует".to_string()
    };
    let auto_str = if auto_backup { "🟢 Включен (каждые 24ч)" } else { "⚫ Выключен" };
    format!(
        "💾 <b>APEX · ТОЧКА СОХРАНЕНИЯ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>🛡️ Резервная фиксация параметров защиты, фильтров и правил чата от сбоев.</blockquote>\n\
        ╭ 📸 <b>Последний слепок:</b> <code>{}</code>\n\
        ╰ ⚙️ <b>Авто-бэкап:</b> {}\n\n\
        ✨ <i>Выберите действие ниже:</i>",
        snap_str, auto_str
    )
}

pub fn build_god_backup_keyboard(chat_id: i64, auto_backup: bool) -> InlineKeyboardMarkup {
    let auto_btn = if auto_backup { "🟢 Авто-бэкап: ВКЛ" } else { "⚫ Авто-бэкап: ВЫКЛ" };
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("📸 Создать слепок", format!("god_backup_create_{}", chat_id)),
            InlineKeyboardButton::callback("🔄 Восстановить", format!("god_backup_restore_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback(auto_btn, format!("god_backup_toggle_auto_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("open_god_mode_{}", chat_id)),
        ],
    ])
}

pub fn render_god_drop_text(amount: i64, limit: u32) -> String {
    format!(
        "🎁 <b>APEX · БОЖЕСТВЕННЫЙ ДРОП</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>💎 Интерактивная кнопка раздачи монет в чате для мгновенного буста актива!</blockquote>\n\
        ╭ 💰 <b>Награда на участника:</b> <code>{}</code> коинов\n\
        ╰ 🏆 <b>Призовых мест:</b> <code>{}</code> счастливчиков\n\n\
        🚀 <i>Настройте параметры и запускайте в чат:</i>",
        amount, limit
    )
}

pub fn build_god_drop_keyboard(chat_id: i64, amount: i64, limit: u32) -> InlineKeyboardMarkup {
    let amt_btn = |val: i64| {
        if val == amount {
            InlineKeyboardButton::callback(format!("💠 {} 💰", val), format!("god_drop_amt_{}_{}", val, chat_id))
        } else {
            InlineKeyboardButton::callback(format!("{} 💰", val), format!("god_drop_amt_{}_{}", val, chat_id))
        }
    };
    let lim_btn = |val: u32| {
        if val == limit {
            InlineKeyboardButton::callback(format!("💠 {} чел.", val), format!("god_drop_lim_{}_{}", val, chat_id))
        } else {
            InlineKeyboardButton::callback(format!("{} чел.", val), format!("god_drop_lim_{}_{}", val, chat_id))
        }
    };

    InlineKeyboardMarkup::new(vec![
        vec![amt_btn(50), amt_btn(100), amt_btn(250), amt_btn(500)],
        vec![lim_btn(3), lim_btn(5), lim_btn(10)],
        vec![
            InlineKeyboardButton::callback("🚀 Запустить дроп в чат!", format!("god_drop_launch_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в GOD MODE", format!("open_god_mode_{}", chat_id)),
        ],
    ])
}

pub fn render_whitelist_channels_text(channels: &[crate::db::WhitelistChannelEntry]) -> String {
    let mut list = String::new();
    if channels.is_empty() {
        list.push_str("<i>📭 Список пуст. Все сторонние каналы и ссылки блокируются.</i>\n");
    } else {
        for (idx, ch) in channels.iter().enumerate() {
            let id_str = ch.id.map(|i| format!("<code>{}</code>", i)).unwrap_or_else(|| "—".to_string());
            let is_unresolved = ch.title.trim().is_empty() || ch.title.starts_with("Канал -100");
            let name_line = if is_unresolved {
                if let Some(cid) = ch.id {
                    format!(
                        "🔒 <i>Приватный канал (имя скрыто — перешлите пост в ЛС или <code>+канал {} Имя</code>)</i>",
                        cid
                    )
                } else {
                    "<i>Имя не определено</i>".to_string()
                }
            } else {
                let u_str = ch.username.as_deref().map(|u| format!(" · @{}", u)).unwrap_or_default();
                format!("📺 <b>{}</b>{}", html_escape(&ch.title), u_str)
            };
            list.push_str(&format!("{}. 🆔 {}\n   ╰ {}\n", idx + 1, id_str, name_line));
        }
    }
    format!(
        "📺 <b>APEX · БЕЛЫЙ СПИСОК КАНАЛОВ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>✅ Разрешено писать от лица канала (обход Anti-Channel), упоминать и обсуждать без срабатывания спам-фильтра.</blockquote>\n\
        <blockquote>📋 <b>Одобренные каналы (<code>{}</code>):</b>\n\
        {}</blockquote>\n\
        🔒 <i>Все остальные каналы и ссылки строго фильтруются.</i>",
        channels.len(),
        list.trim_end()
    )
}

pub fn build_whitelist_channels_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("➕ Добавить канал/чат", format!("admin_whitelist_channel_add_{}", chat_id)),
            InlineKeyboardButton::callback("➖ Удалить канал/чат", format!("admin_whitelist_channel_del_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("🔄 Обновить имена", format!("admin_whitelist_channels_sync_{}", chat_id)),
            InlineKeyboardButton::callback("« Назад в настройки", format!("open_admin_panel_{}", chat_id)),
        ],
    ])
}

pub fn render_ad_whitelist_text(users: &[(u64, Option<String>, Option<String>)]) -> String {
    let mut list = String::new();
    if users.is_empty() {
        list.push_str("<i>📭 Список пуст. Реклама без согласования запрещена.</i>\n");
    } else {
        for (idx, (uid, uname, fname)) in users.iter().enumerate() {
            let u_str = uname.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| "—".to_string());
            let name_str = fname.as_deref().unwrap_or("Участник");
            list.push_str(&format!("{}. 💎 <b>{}</b> · <code>{}</code> · {}\n", idx + 1, html_escape(name_str), uid, u_str));
        }
    }
    format!(
        "📢 <b>APEX · БЕЛЫЙ СПИСОК РЕКЛАМЫ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>✅ Одобренные партнёры с иммунитетом от анти-спама и гейткипера правил для публикации ссылок и постов.</blockquote>\n\
        <blockquote>📋 <b>Партнёры (<code>{}</code>):</b>\n\
        {}</blockquote>\n\
        ✨ <i>Нажмите «➕ Добавить», чтобы выдать разрешение по @username или ID:</i>",
        users.len(),
        list.trim_end()
    )
}

pub fn build_ad_whitelist_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("➕ Добавить", format!("admin_ad_add_{}", chat_id)),
            InlineKeyboardButton::callback("➖ Удалить", format!("admin_ad_del_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("« Назад в настройки", format!("open_admin_panel_{}", chat_id)),
        ],
    ])
}

pub async fn refresh_admin_panel(
    bot: &Bot,
    panel_chat_id: teloxide::types::ChatId,
    group_chat_id: i64,
    message_id: teloxide::types::MessageId,
    db: &Database,
    cfg: &Config,
    user_id: u64,
) {
    let chat = match db.get_chat(group_chat_id).await {
        Some(c) => c,
        None => {
            let default_c = ManagedChat {
                id: group_chat_id,
                title: "Apex Community".to_string(),
                ..Default::default()
            };
            db.add_or_update_chat(default_c.clone()).await;
            default_c
        }
    };
    let is_owner = is_owner_check(user_id, cfg, db).await;
    let tab = db.get_admin_tab(group_chat_id, user_id).await;
    let active_mutes = db.get_active_mutes(group_chat_id).await;
    let active_clowns = db.get_active_clowns().await;
    let is_voice_muted = db.is_voice_muted(group_chat_id).await;
    let stats = db.get_chat_stats(group_chat_id).await;
    let text = render_admin_panel_text(&chat, is_owner, user_id, &tab, &active_mutes, &active_clowns, stats);
    let kb = build_group_admin_keyboard(group_chat_id, &chat, &tab, &active_mutes, &active_clowns, is_voice_muted, user_id);
    if let Err(e) = bot.edit_message_text(panel_chat_id, message_id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await {
        log::error!("refresh_admin_panel failed to edit message: {:?}", e);
    }
}

pub fn render_user_menu_text(user: &teloxide::types::User) -> String {
    render_start_short_text(&user.first_name)
}

pub fn build_group_user_keyboard(chat_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🎰 Казино", "casino_lobby".to_string()),
            InlineKeyboardButton::callback("🎅 Дед Мороз", "user_santa".to_string()),
        ],
        vec![
            InlineKeyboardButton::callback("🎁 Адвент", "advent_panel".to_string()),
            InlineKeyboardButton::callback("❄️ Лавка", "snowshop_open".to_string()),
        ],
        vec![
            InlineKeyboardButton::callback("🔐 Панель администрации", format!("admin_login_{}", chat_id)),
        ],
        vec![
            InlineKeyboardButton::callback("📖 Помощь", format!("user_help_short_{}", chat_id)),
            InlineKeyboardButton::callback("📚 Всё в ЛС", "pm_user_help".to_string()),
        ],
    ])
}

pub fn render_santa_text_with_stats(
    user_pts: u32,
    top: &[(u64, u32, Option<String>, Option<String>)],
) -> String {
    let mut top_block = String::new();
    if top.is_empty() {
        top_block.push_str("<i>Пока нет баллов — ловите рейды и загадки!</i>");
    } else {
        for (idx, (uid, pts, uname, fname)) in top.iter().enumerate() {
            let medal = match idx {
                0 => "🥇",
                1 => "🥈",
                2 => "🥉",
                _ => "•",
            };
            let label = uname
                .as_ref()
                .map(|u| format!("@{}", html_escape(u)))
                .or_else(|| fname.as_ref().map(|f| html_escape(f)))
                .unwrap_or_else(|| format!("ID {}", uid));
            if idx > 0 {
                top_block.push('\n');
            }
            top_block.push_str(&format!("{} {} — <code>{} ❄️</code>", medal, label, pts));
        }
    }
    format!(
        "🎅 <b>ЗИМНИЙ ИВЕНТ · ДЕД МОРОЗ 2027</b> ❄️\n\
        ───────────────────────\n\
        📅 <b>Сезон:</b> 1 декабря – 31 декабря 2026\n\
        ⚡ <b>Статус:</b> Активен (рейды и загадки идут!)\n\
        ❄️ <b>Ваши баллы:</b> <code>{}</code>\n\n\
        <blockquote>🎉 <b>Активности декабря:</b>\n\
        • 🌲 <b>Внезапные рейды:</b> тосты и дропы <code>+75 🪙 / +10 ❄️</code>.\n\
        • ❓ <b>Загадки Деда Мороза:</b> первый ответ в чат приносит <code>+100 🪙 / +15 ❄️</code>.\n\
        • 🥂 <b>31 Декабря 23:55:</b> торжественное поздравление и титул <b>Легенда Зимы 2027</b>!</blockquote>\n\n\
        🏆 <b>Топ сезона:</b>\n{}",
        user_pts, top_block
    )
}

pub fn render_santa_text() -> String {
    render_santa_text_with_stats(0, &[])
}

pub async fn handle_tree_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    user_id: u64,
) -> ResponseResult<()> {
    let _ = crate::grinch::send_panel(bot, db, msg.chat.id.0, user_id).await;
    Ok(())
}

pub async fn handle_cookie_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
) -> ResponseResult<()> {
    match db.check_and_update_cookie(from_user.id.0).await {
        Ok(()) => {
            let user_display = from_user.username.as_ref().map(|u| format!("@{}", u)).unwrap_or_else(|| from_user.first_name.clone());
            let prediction = groq::generate_cookie_prediction(http_client, &cfg.groq_api_key, &user_display).await;
            let reply = format!(
                "🥠 <b>[НОВОГОДНЕЕ ПЕЧЕНЬЕ С ПРЕДСКАЗАНИЕМ 2027]</b> ❄️ ❅ ❆\n\n\
                {} <i>разламывает хрустящее золотистое печенье...</i> ✨\n\n\
                📜 <b>Внутри записка:</b>\n\
                <i>«{}»</i>\n\n\
                ⏳ <i>Следующее печенье вы сможете открыть через 6 часов.</i>",
                format_user(from_user),
                html_escape(&prediction)
            );
            let _ = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await;
        }
        Err(remaining_secs) => {
            let hours = remaining_secs / 3600;
            let mins = (remaining_secs % 3600) / 60;
            let secs = remaining_secs % 60;
            let reply = format!(
                "⏳ <b>Печенье ещё горячее, {}!</b> 🥠\n\n\
                Вы уже открывали печенье недавно. Следующее предсказание станет доступно через: <b>{} ч. {} мин. {} сек.</b>",
                format_user(from_user), hours, mins, secs
            );
            let _ = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await;
        }
    }
    Ok(())
}

pub async fn handle_santa_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
) -> ResponseResult<()> {
    let pts = db.get_winter_points(from_user.id.0).await;
    let top = db.get_winter_leaderboard(5).await;
    let text = render_santa_text_with_stats(pts, &top);
    let kb = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("❌ Закрыть", "close_panel".to_string()),
    ]]);
    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
    Ok(())
}

pub async fn handle_music_track_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
    query: &str,
) -> ResponseResult<()> {
    if query.trim().is_empty() {
        if let Some(track) = db.get_music_track(chat_id).await {
            let public_dj = db.is_music_public_dj(chat_id).await;
            let has_seek = track.is_video || track.media_type == "movie" || track.media_type == "serial";
            let text = crate::handlers::callback::render_music_player_text(&track.title, &track.requested_by, track.is_playing, track.volume, public_dj, track.is_8d, track.is_video, &track.media_type);
            let kb = crate::handlers::callback::build_music_player_keyboard(chat_id, track.is_playing, public_dj, track.is_8d, has_seek);
            let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
        } else {
            let help_text = "🎵 <b>Музыка, клипы и фильмы в голосовом чате:</b>\n\n\
                👉 <b>Команды:</b>\n\
                • <code>апекс трек [название или ссылка]</code> — включить аудио или добавить в очередь\n\
                • <code>апекс видео [ссылка на YouTube или запрос]</code> — запустить клип в видеочат 📺\n\
                • <code>апекс фильм [название фильма]</code> — включить кино (доступно всем!) 🍿\n\
                • <code>апекс сериал [название сериала]</code> — включить сериал (доступно всем!) 📺\n\
                • <code>апекс 8d</code> — включить пространственный 8D круговой звук 🎧\n\
                • <code>апекс очередь</code> — посмотреть список очереди 📋\n\
                • <code>апекс пропустить</code> — переключить на следующий трек/видео ⏭️\n\n\
                🎙️ <b>Ассистент:</b> @apexmusic12\n\
                <i>(Убедитесь, что ассистент в группе и запущен голосовой чат!)</i>";
            let _ = bot.send_message_auto(msg.chat.id, help_text).parse_mode(ParseMode::Html).await;
        }
    } else {
        // Permission check if a session is already active
        if let Some(active_track) = db.get_music_track(chat_id).await {
            let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
            let is_admin = is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat_id).await;
            let is_author = active_track.requested_by_id == from_user.id.0;
            let is_public_dj = db.is_music_public_dj(chat_id).await;

            if !is_owner && !is_admin && !is_author && !is_public_dj {
                let warn = format!(
                    "🔒 <b>Сейчас диджеит {}</b>\n\n\
                    В этой сессии треки может добавлять автор плейлиста или админы.\n\n\
                    💡 <i>Кстати, фильмы и сериалы может включать любой участник: <code>апекс фильм [название]</code></i>\n\n\
                    👉 <b>Попроси автора или админа нажать:</b>\n\
                    <code>[ 🔓 Поделиться доступом ]</code> под плеером, чтобы открыть пульт для всех!",
                    active_track.requested_by
                );
                let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
        }

        let clean_query = query.trim().to_string();
        let payload = serde_json::json!({
            "chat_id": chat_id,
            "query": clean_query,
            "requested_by": format_user(from_user),
            "requested_by_id": from_user.id.0
        });

        let assist_res = crate::config::post_voice(&http_client, "/play")
            .json(&payload)
            .send()
            .await;

        match assist_res {
            Ok(resp) => {
                if resp.status().is_success() {
                    if let Ok(data) = resp.json::<serde_json::Value>().await {
                        let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("ok");
                        let title = data.get("title").and_then(|v| v.as_str()).unwrap_or(&clean_query);
                        let url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");

                        if status == "queued" {
                            let pos = data.get("queue_pos").and_then(|v| v.as_i64()).unwrap_or(1);
                            let queued_msg = format!(
                                "🎵 <b>Трек залетел в очередь (#{pos}):</b>\n\n\
                                🎶 <b>Название:</b> <code>{}</code>\n\
                                👤 <b>Закинул:</b> {}\n\
                                ⏳ <i>Заиграет сразу после окончания текущего!</i>",
                                html_escape(title),
                                format_user(from_user)
                            );
                            let _ = bot.send_message_auto(msg.chat.id, queued_msg).parse_mode(ParseMode::Html).await;
                            return Ok(());
                        }

                        // Started playing as first track in session
                        let track = crate::db::MusicTrack {
                            title: title.to_string(),
                            url: url.to_string(),
                            requested_by: format_user(from_user),
                            requested_by_id: from_user.id.0,
                            is_playing: true,
                            volume: 100,
                            is_8d: false,
                            is_video: false,
                            media_type: "audio".to_string(),
                        };
                        db.set_music_track(chat_id, track.clone()).await;

                        let public_dj = db.is_music_public_dj(chat_id).await;
                        let text = crate::handlers::callback::render_music_player_text(&track.title, &track.requested_by, true, 100, public_dj, false, false, "audio");
                        let kb = crate::handlers::callback::build_music_player_keyboard(chat_id, true, public_dj, false, false);
                        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                    }
                } else {
                    let mut error_notice = "Ошибка запуска трека в голосовом чате".to_string();
                    if let Ok(err_data) = resp.json::<serde_json::Value>().await {
                        if let Some(msg) = err_data.get("message").and_then(|v| v.as_str()) {
                            error_notice = msg.to_string();
                        }
                    }
                    let warn = format!(
                        "⚠️ <b>[МУЗЫКА В ВОЙС-ЧАТЕ]</b>\n\n\
                        <b>Не удалось подключить звук:</b> {}\n\n\
                        👉 <b>Убедитесь, что:</b>\n\
                        1. В группе <b>запущен голосовой чат (видеочат)</b>\n\
                        2. Ассистент <b>@apexmusic12</b> добавлен в эту группу и у него есть право говорить!",
                        html_escape(&error_notice)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
                }
            }
            Err(e) => {
                let warn = format!(
                    "⚠️ <b>[МУЗЫКА В ВОЙС-ЧАТЕ]</b>\n\nСлужба ассистента временно недоступна: {}\nУбедитесь, что фоновый сервис ассистента запущен.",
                    e
                );
                let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
            }
        }
    }
    Ok(())
}

pub async fn start_media_stream_in_vc(
    bot: &Bot,
    db: &Database,
    http_client: &reqwest::Client,
    target_chat_id: ChatId,
    status_msg_id: MessageId,
    clean_query: &str,
    media_type: &str,
    requested_by_html: &str,
    requested_by_id: u64,
) {
    let payload = serde_json::json!({
        "chat_id": target_chat_id.0,
        "query": clean_query,
        "media_type": media_type,
        "requested_by": requested_by_html,
        "requested_by_id": requested_by_id
    });

    let assist_res = crate::config::post_voice(&http_client, "/video")
        .json(&payload)
        .send()
        .await;

    match assist_res {
        Ok(resp) => {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<serde_json::Value>().await {
                    let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("ok");
                    let title = data.get("title").and_then(|v| v.as_str()).unwrap_or(clean_query);
                    let url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");

                    if status == "queued" {
                        let pos = data.get("queue_pos").and_then(|v| v.as_i64()).unwrap_or(1);
                        let (queue_header, queue_icon) = match media_type {
                            "movie" => ("🍿 <b>Фильм залетел в очередь:</b>", "🍿"),
                            "serial" => ("📺 <b>Серия залетела в очередь:</b>", "📺"),
                            _ => ("🎬 <b>Видео залетело в очередь:</b>", "🎬"),
                        };
                        let queued_msg = format!(
                            "{} (#{pos})\n\n\
                            {} <b>Название:</b> <code>{}</code>\n\
                            👤 <b>Закинул:</b> {}\n\
                            ⏳ <i>Трансляция начнется сразу после окончания текущего!</i>",
                            queue_header,
                            queue_icon,
                            html_escape(title),
                            requested_by_html
                        );
                        let _ = bot.edit_message_text(target_chat_id, status_msg_id, queued_msg).parse_mode(ParseMode::Html).await;
                        return;
                    }

                    let track = crate::db::MusicTrack {
                        title: title.to_string(),
                        url: url.to_string(),
                        requested_by: requested_by_html.to_string(),
                        requested_by_id,
                        is_playing: true,
                        volume: 100,
                        is_8d: false,
                        is_video: true,
                        media_type: media_type.to_string(),
                    };
                    db.set_music_track(target_chat_id.0, track.clone()).await;

                    let public_dj = db.is_music_public_dj(target_chat_id.0).await;
                    let text = crate::handlers::callback::render_music_player_text(
                        &track.title,
                        &track.requested_by,
                        true,
                        100,
                        public_dj,
                        false,
                        true,
                        media_type,
                    );
                    let kb = crate::handlers::callback::build_music_player_keyboard(target_chat_id.0, true, public_dj, false, true);
                    let _ = bot.edit_message_text(target_chat_id, status_msg_id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                }
            } else {
                let mut error_notice = "Ошибка запуска видеопотока в видеочате".to_string();
                if let Ok(err_data) = resp.json::<serde_json::Value>().await {
                    if let Some(m) = err_data.get("message").and_then(|v| v.as_str()) {
                        error_notice = m.to_string();
                    }
                }
                let warn = format!(
                    "⚠️ <b>[ВИДЕО В ЧАТЕ]</b>\n\n\
                    <b>Не удалось запустить видео:</b> {}\n\n\
                    👉 <b>Убедитесь, что:</b>\n\
                    1. В группе <b>запущен голосовой/видеочат</b>\n\
                    2. Ассистент <b>@apexmusic12</b> добавлен в чат и имеет право вещать!",
                    html_escape(&error_notice)
                );
                let _ = bot.edit_message_text(target_chat_id, status_msg_id, warn).parse_mode(ParseMode::Html).await;
            }
        }
        Err(e) => {
            let warn = format!("⚠️ Служба ассистента временно недоступна: {}", e);
            let _ = bot.edit_message_text(target_chat_id, status_msg_id, warn).await;
        }
    }
}

pub async fn launch_kino_tender_winner(
    bot: &Bot,
    db: &Database,
    http_client: &reqwest::Client,
    session_id: &str,
) {
    let sess_opt = crate::kino::update_session(session_id, |s| {
        if s.launched {
            return None;
        }
        s.launched = true;
        Some(s.clone())
    })
    .flatten();

    let sess = match sess_opt {
        Some(s) => s,
        None => return,
    };

    let winner = match crate::kino::pick_winner(&sess) {
        Some(w) => w,
        None => return,
    };

    let votes_count = sess.votes.len();
    let preparing = format!(
        "🏆 <b>КИНО-ТЕНДЕР ЗАВЕРШЁН · ПОБЕДИТЕЛЬ!</b> 🍿\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>🎬 <b>{}</b> (<code>{}</code>) · <i>{}</i>\n\
        💬 {}\n\
        🗳️ Всего голосов: <b>{}</b></blockquote>\n\
        ⏳ <i>Загружаю трансляцию в видеочат группы...</i>",
        html_escape(&winner.title),
        winner.year,
        html_escape(&winner.genre),
        html_escape(&winner.tagline),
        votes_count
    );

    let cid = ChatId(sess.chat_id);
    let mid = MessageId(sess.message_id);
    let _ = bot.edit_message_text(cid, mid, preparing).parse_mode(ParseMode::Html).await;

    let query_with_year = format!("{} {} смотреть", winner.title, winner.year);
    start_media_stream_in_vc(
        bot,
        db,
        http_client,
        cid,
        mid,
        &query_with_year,
        winner.media_type,
        &format!("🏆 Чат ({})", html_escape(&sess.created_by_name)),
        sess.created_by,
    )
    .await;
}

pub async fn handle_kino_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
    query: &str,
) -> ResponseResult<()> {
    let trimmed = query.trim();
    let lower = trimmed.to_lowercase();
    let (genre_key, custom_query) = if trimmed.is_empty() {
        ("all".to_string(), None)
    } else if matches!(lower.as_str(), "топ" | "хит" | "top" | "классика") {
        ("top".to_string(), None)
    } else if matches!(lower.as_str(), "комедия" | "комедии" | "угар" | "смешное" | "comedy") {
        ("comedy".to_string(), None)
    } else if matches!(lower.as_str(), "ужасы" | "хоррор" | "страшное" | "триллер" | "horror") {
        ("horror".to_string(), None)
    } else if matches!(lower.as_str(), "фантастика" | "киберпанк" | "scifi" | "sci-fi" | "космос") {
        ("scifi".to_string(), None)
    } else if matches!(lower.as_str(), "боевик" | "боевики" | "криминал" | "экшен" | "action") {
        ("action".to_string(), None)
    } else if matches!(lower.as_str(), "аниме" | "anime") {
        ("anime".to_string(), None)
    } else if matches!(lower.as_str(), "сериал" | "сериалы" | "serial" | "series") {
        ("serial".to_string(), None)
    } else {
        ("custom".to_string(), Some(trimmed.to_string()))
    };

    let options = crate::kino::resolve_options_with_ai_or_catalog(
        http_client,
        &cfg.groq_api_key,
        &genre_key,
        custom_query.as_deref(),
        0,
    )
    .await;

    let session_id = format!(
        "{:x}",
        (chrono::Utc::now().timestamp_millis() as u64) ^ (from_user.id.0 & 0xffff)
    );
    let expires_at = chrono::Utc::now().timestamp() + 75;
    let session = crate::kino::KinoTenderSession {
        id: session_id.clone(),
        chat_id,
        genre_key,
        custom_query,
        options,
        votes: std::collections::HashMap::new(),
        message_id: 0,
        created_by: from_user.id.0,
        created_by_name: from_user.first_name.clone(),
        expires_at,
        round: 0,
        launched: false,
    };

    let text = crate::kino::render_kino_tender_text(&session);
    let kb = crate::kino::build_kino_tender_keyboard(&session);
    if let Ok(sent) = bot
        .send_message_auto(msg.chat.id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .await
    {
        crate::kino::save_session(crate::kino::KinoTenderSession {
            message_id: sent.id.0,
            ..session
        });

        let bot_c = bot.clone();
        let db_c = db.clone();
        let client_c = http_client.clone();
        let sid_c = session_id;
        tokio::spawn(async move {
            loop {
                let Some(s) = crate::kino::get_session(&sid_c) else {
                    return;
                };
                if s.launched {
                    return;
                }
                let now = chrono::Utc::now().timestamp();
                if now >= s.expires_at {
                    if !s.votes.is_empty() {
                        launch_kino_tender_winner(&bot_c, &db_c, &client_c, &sid_c).await;
                    } else {
                        let _ = crate::kino::update_session(&sid_c, |sess| sess.launched = true);
                        let expired_txt = "🍿 <b>КИНО-ТЕНДЕР ЗАВЕРШЁН</b>\n<i>Никто не проголосовал — напишите <code>/kino</code> снова, чтобы запустить новый выбор.</i>";
                        let _ = bot_c
                            .edit_message_text(ChatId(s.chat_id), MessageId(s.message_id), expired_txt)
                            .parse_mode(ParseMode::Html)
                            .await;
                    }
                    return;
                }
                let wait_secs = (s.expires_at - now).min(15).max(1) as u64;
                tokio::time::sleep(Duration::from_secs(wait_secs)).await;
            }
        });
    }

    Ok(())
}

pub async fn handle_music_video_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
    query: &str,
    media_type: &str,
) -> ResponseResult<()> {
    if query.trim().is_empty() {
        let (icon, title_desc, cmd_desc) = match media_type {
            "movie" => ("🍿", "Кинотеатр в видеочате группы", "• <code>апекс фильм [название]</code> или <code>/film [название]</code> — запустить фильм! 🍿\n• <code>/kino</code> — голосование по 100+ фильмам и сериалам!"),
            "serial" => ("📺", "Сериалы в видеочате группы", "• <code>апекс сериал [название]</code> или <code>/serial [название]</code> — включить серию! 📺"),
            _ => ("🎬", "Видео в чате", "• <code>апекс видео [ссылка или название]</code> или <code>/video [запрос]</code> — запустить видеоклип 📺"),
        };
        let help_text = format!(
            "{} <b>{}</b> 📺\n\n\
            Можно запускать видео, фильмы и сериалы прямо на экран с перемоткой [⏪ -5с] [⏩ +5с]!\n\n\
            👉 <b>Команды:</b>\n\
            {}\n\
            • <code>апекс 8d</code> — включить пространственный 8D круговой звук 🎧\n\
            • <code>апекс очередь</code> — посмотреть очередь 📋\n\
            • <code>апекс пропустить</code> — переключить дальше ⏭️\n\n\
            🍿 <i>Фильмы и сериалы могут включать абсолютно все без ограничений!</i>\n\
            🎙️ <b>Ассистент:</b> @apexmusic12\n\
            <i>(Убедитесь, что в чате запущен видеочат!)</i>",
            icon, title_desc, cmd_desc
        );
        let _ = bot.send_message_auto(msg.chat.id, help_text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    // Permission check: Movies & Serials are open to EVERYONE!
    if media_type != "movie" && media_type != "serial" {
        if let Some(active_track) = db.get_music_track(chat_id).await {
            let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
            let is_admin = is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat_id).await;
            let is_author = active_track.requested_by_id == from_user.id.0;
            let is_public_dj = db.is_music_public_dj(chat_id).await;

            if !is_owner && !is_admin && !is_author && !is_public_dj {
                let warn = format!(
                    "🔒 <b>Сейчас ставит видео {}</b>\n\n\
                    В этой сессии добавлять клипы может создатель сессии или админы.\n\n\
                    💡 <i>Кстати, фильмы и сериалы может включать кто угодно: <code>апекс фильм [название]</code></i>\n\n\
                    👉 <b>Попроси автора или админа нажать:</b>\n\
                    <code>[ 🔓 Поделиться доступом ]</code> под плеером, чтобы открыть доступ всем!",
                    active_track.requested_by
                );
                let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
        }
    }

    let clean_query = query.trim().to_string();
    let search_notice = match media_type {
        "movie" => "🍿 <i>Ищу фильм, готовлю трансляцию...</i>",
        "serial" => "📺 <i>Ищу серию, готовлю трансляцию...</i>",
        _ => "🎬 <i>Ищу видео, готовлю трансляцию...</i>",
    };
    let loading_msg = bot.send_message_auto(msg.chat.id, search_notice).parse_mode(ParseMode::Html).await?;
    start_media_stream_in_vc(
        bot,
        db,
        http_client,
        msg.chat.id,
        loading_msg.id,
        &clean_query,
        media_type,
        &format_user(from_user),
        from_user.id.0,
    )
    .await;
    Ok(())
}

pub async fn handle_radio_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
    station: &str,
) -> ResponseResult<()> {
    let user_id = from_user.id.0;
    let is_owner = is_owner_check(user_id, cfg, db).await;
    let is_chat_admin = is_group_admin_or_owner(bot, db, cfg, user_id, chat_id).await;

    if !is_owner && !is_chat_admin {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "⛔ <b>Доступ ограничен:</b> Включать круглосуточное радио в голосовой чат могут только администраторы чата!"
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let progress_msg = bot.send_message_auto(
        msg.chat.id,
        "📻 <b>Подключаюсь к радиостанции 24/7...</b>\n<i>Запускаю непрерывный прямой эфир в голосовой чат...</i>"
    ).parse_mode(ParseMode::Html).await;

    let body = serde_json::json!({
        "chat_id": chat_id,
        "station": station
    });

    match crate::config::post_voice(&http_client, "/radio")
        .json(&body)
        .send()
        .await
    {
        Ok(res) if res.status().is_success() => {
            if let Ok(json) = res.json::<serde_json::Value>().await {
                let station_name = json["station"].as_str().unwrap_or("Европа Плюс");
                let stream_url = json["stream_url"].as_str().unwrap_or("");
                let full_title = format!("📻 Радио: {}", station_name);

                let track = crate::db::MusicTrack {
                    title: full_title,
                    url: stream_url.to_string(),
                    requested_by: from_user.first_name.clone(),
                    requested_by_id: user_id,
                    is_playing: true,
                    volume: 100,
                    is_8d: false,
                    is_video: false,
                    media_type: "radio".to_string(),
                };
                db.set_music_track(chat_id, track).await;

                let text = format!(
                    "📻 <b>[ПРЯМОЙ ЭФИР В ГОЛОСОВОМ ЧАТЕ — 24/7]</b>\n\n\
                    🎵 <b>Станция:</b> <b>{}</b>\n\
                    👑 <b>Запустил админ:</b> {}\n\
                    🔴 <b>Статус:</b> <b>Бесконечный эфир</b>\n\n\
                    <i>Радио играет нон-стоп без пауз и перерывов до завершения войс-чата.</i>",
                    station_name, html_escape(&from_user.first_name)
                );

                let keyboard = InlineKeyboardMarkup::new(vec![vec![
                    InlineKeyboardButton::callback("⏹️ Выключить радио", format!("track_stop_{}", chat_id)),
                ]]);

                if let Ok(m) = progress_msg {
                    let _ = bot.edit_message_text(msg.chat.id, m.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
                }
            }
        }
        Ok(res) => {
            let err = res.text().await.unwrap_or_default();
            let _ = bot.send_message_auto(msg.chat.id, format!("❌ Ошибка включения радио: {}", err)).await;
        }
        Err(e) => {
            let _ = bot.send_message_auto(msg.chat.id, format!("❌ Не удалось связаться с голосовым ассистентом: {}", e)).await;
        }
    }

    Ok(())
}

pub async fn handle_music_8d_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
) -> ResponseResult<()> {
    if let Some(track) = db.get_music_track(chat_id).await {
        let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
        let is_admin = is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat_id).await;
        let is_author = track.requested_by_id == from_user.id.0;
        let is_public_dj = db.is_music_public_dj(chat_id).await;

        if !is_owner && !is_admin && !is_author && !is_public_dj {
            let warn = "🔒 <b>Управлять 8D Audio могут только автор сессии или администраторы!</b>";
            let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
            return Ok(());
        }

        let resp = crate::config::post_voice(&http_client, "/toggle_8d").json(&serde_json::json!({ "chat_id": chat_id })).send().await;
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
        db.set_music_track(chat_id, updated.clone()).await;

        let status_msg = if new_8d {
            "🎧 <b>[8D AUDIO ВКЛЮЧЕНО]</b> 🌀\n\nЗвук теперь плавно вращается в пространстве вокруг головы!\n<i>Рекомендуется слушать в наушниках 🎧</i>"
        } else {
            "🎧 <b>[8D AUDIO ВЫКЛЮЧЕНО]</b>\n\nВозвращено стандартное стереозвучание."
        };
        let _ = bot.send_message_auto(msg.chat.id, status_msg).parse_mode(ParseMode::Html).await;
    } else {
        let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Сейчас ничего не воспроизводится в голосовом чате.").await;
    }
    Ok(())
}

pub async fn handle_music_queue_command(
    bot: &Bot,
    msg: &Message,
    http_client: &reqwest::Client,
    chat_id: i64,
) -> ResponseResult<()> {
    let resp = crate::config::get_voice(&http_client, &format!("/queue?chat_id={}", chat_id)).send().await;
    match resp {
        Ok(res) if res.status().is_success() => {
            if let Ok(data) = res.json::<serde_json::Value>().await {
                let current_opt = data.get("current");
                let queue_arr = data.get("queue").and_then(|v| v.as_array());

                let mut text = String::from("📋 <b>[ПЛЕЙЛИСТ И ОЧЕРЕДЬ ТРЕКОВ]</b> 🎶\n\n");

                if let Some(cur) = current_opt {
                    if !cur.is_null() {
                        let cur_title = cur.get("title").and_then(|v| v.as_str()).unwrap_or("Неизвестный трек");
                        let cur_user = cur.get("requested_by").and_then(|v| v.as_str()).unwrap_or("Пользователь");
                        text.push_str(&format!("▶️ <b>Сейчас играет:</b>\n• <code>{}</code> ({})\n\n", html_escape(cur_title), cur_user));
                    } else {
                        text.push_str("▶️ <i>Сейчас ничего не воспроизводится.</i>\n\n");
                    }
                }

                text.push_str("📝 <b>Далее в очереди:</b>\n");
                if let Some(q) = queue_arr {
                    if q.is_empty() {
                        text.push_str("<i>Очередь пуста. Отправьте <code>апекс трек [название]</code>, чтобы добавить песню!</i>\n");
                    } else {
                        for item in q {
                            let pos = item.get("pos").and_then(|v| v.as_i64()).unwrap_or(1);
                            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("Трек");
                            let user = item.get("requested_by").and_then(|v| v.as_str()).unwrap_or("Пользователь");
                            text.push_str(&format!("{}. <code>{}</code> ({})\n", pos, html_escape(title), user));
                        }
                    }
                } else {
                    text.push_str("<i>Очередь пуста.</i>\n");
                }

                let kb = InlineKeyboardMarkup::new(vec![
                    vec![
                        InlineKeyboardButton::callback("⏭️ Пропустить", format!("music_skip_{}", chat_id)),
                        InlineKeyboardButton::callback("🔄 Обновить", format!("music_queue_{}", chat_id)),
                    ],
                    vec![
                        InlineKeyboardButton::callback("❌ Закрыть", "close_panel".to_string()),
                    ],
                ]);
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await;
                return Ok(());
            }
        }
        _ => {}
    }
    let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Сейчас в очереди нет треков или сервис временно недоступен.").await;
    Ok(())
}

pub async fn handle_music_skip_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    from_user: &teloxide::types::User,
    chat_id: i64,
) -> ResponseResult<()> {
    if let Some(track) = db.get_music_track(chat_id).await {
        let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
        let is_admin = is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat_id).await;
        let is_author = track.requested_by_id == from_user.id.0;
        let is_public_dj = db.is_music_public_dj(chat_id).await;

        if !is_owner && !is_admin && !is_author && !is_public_dj {
            let warn = "🔒 <b>Пропускать треки могут только автор плейлиста или администраторы!</b>\nЛибо автор может нажать <code>[ 🔓 Поделиться доступом ]</code> в пульте плеера.";
            let _ = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).await;
            return Ok(());
        }

        let resp = crate::config::post_voice(&http_client, "/skip").json(&serde_json::json!({ "chat_id": chat_id })).send().await;
        if let Ok(res) = resp {
            if let Ok(data) = res.json::<serde_json::Value>().await {
                let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if status == "ok" {
                    let next_title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Следующий трек");
                    let next_url = data.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    let mut updated = track.clone();
                    updated.title = next_title.to_string();
                    updated.url = next_url.to_string();
                    db.set_music_track(chat_id, updated).await;

                    let reply = format!("⏭️ <b>[ТРЕК ПРОПУЩЕН]</b>\n\n🎶 <b>Сейчас играет:</b> <code>{}</code>", html_escape(next_title));
                    let _ = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await;
                    return Ok(());
                } else if status == "empty" {
                    db.stop_music(chat_id).await;
                    let reply = "⏹️ <b>[ОЧЕРЕДЬ ЗАВЕРШЕНА]</b>\n\nБольше треков в очереди нет. Ассистент покинул голосовой чат.";
                    let _ = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await;
                    return Ok(());
                }
            }
        }
    }
    let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Сейчас нет активного трека для пропуска.").await;
    Ok(())
}

async fn resolve_target_user(
    bot: &Bot,
    msg: &Message,
    cmd: &ParsedCommand,
    db: &Database,
) -> Result<Option<teloxide::types::User>, String> {
    if let Some(reply) = msg.reply_to_message() {
        if let Some(u) = reply.from.as_ref() {
            db.record_user(u.id.0, u.username.as_deref()).await;
            return Ok(Some(u.clone()));
        }
    }

    if let Some(id) = cmd.target_id {
        return Ok(Some(teloxide::types::User {
            id: UserId(id),
            is_bot: false,
            first_name: format!("ID:{}", id),
            last_name: None,
            username: cmd.target_username.clone(),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        }));
    }

    if let Some(username) = &cmd.target_username {
        let clean = username.trim().trim_start_matches('@');
        // Try DB lookup
        if let Some(found_id) = db.get_user_id_by_username(clean).await {
            return Ok(Some(teloxide::types::User {
                id: UserId(found_id),
                is_bot: false,
                first_name: format!("@{}", clean),
                last_name: None,
                username: Some(clean.to_string()),
                language_code: None,
                is_premium: false,
                added_to_attachment_menu: false,
            }));
        }

        // Try chat administrators lookup
        if let Ok(admins) = bot.get_chat_administrators(msg.chat.id).await {
            for a in admins {
                db.record_user(a.user.id.0, a.user.username.as_deref()).await;
                if let Some(un) = &a.user.username {
                    if un.eq_ignore_ascii_case(clean) {
                        return Ok(Some(a.user.clone()));
                    }
                }
            }
        }

        // Not found
        return Err(format!(
            "⚠️ <b>Пользователь @{} ещё не писал в этом чате после запуска бота.</b>\n\n\
            Telegram API требует числовой ID пользователя или ответ на его сообщение.\n\n\
            👉 <b>Как применить наказание:</b>\n\
            1. <b>Ответьте (Reply)</b> на любое его сообщение нужной командой (например: <code>апекс мут 2м [причина]</code>)\n\
            2. Либо укажите числовой ID нарушителя (например: <code>апекс мут 123456789 2м</code>)",
            clean
        ));
    }

    Ok(None)
}

async fn execute_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    http_client: &reqwest::Client,
    chat: &ManagedChat,
    cmd: ParsedCommand,
    from_user: &teloxide::types::User,
) -> ResponseResult<()> {
    let moderator_str = if chat.anonymous_admin {
        "🛡️ <b>Администрация чата</b>".to_string()
    } else {
        format_user(from_user)
    };
    db.record_admin_audit(from_user.id.0).await;
    let chat_title = msg.chat.title().unwrap_or("Чат");

    let target_user = match resolve_target_user(bot, msg, &cmd, db).await {
        Ok(opt) => opt,
        Err(err_msg) => {
            let _ = bot.send_message_auto(msg.chat.id, err_msg).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    let log_cid = db.get_log_channel(cfg.log_channel_id).await;

    // Anti-Nuke tracking: check if admin is mass banning/kicking/muting (Anti-Drain)
    let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
    let is_destructive = matches!(cmd.action, ActionType::Ban { .. } | ActionType::Kick { .. } | ActionType::Mute { .. });
    if chat.anti_nuke && !is_owner && is_destructive {
        let action_count = db.record_admin_action(chat.id, from_user.id.0).await;
        if action_count >= 4 {
            // 1. Demote from Telegram admin: remove ALL permissions
            let _ = bot
                .promote_chat_member(msg.chat.id, from_user.id)
                .can_manage_chat(false)
                .can_delete_messages(false)
                .can_restrict_members(false)
                .can_promote_members(false)
                .can_change_info(false)
                .can_invite_users(false)
                .can_pin_messages(false)
                .can_manage_video_chats(false)
                .await;

            // 2. Real Freeze: restrict completely so rogue admin cannot post messages
            let _ = bot.restrict_chat_member(msg.chat.id, from_user.id, ChatPermissions::empty()).await;

            // 3. Revoke all bot admin permissions in DB
            db.remove_admin(from_user.id.0).await;
            db.clear_user_roles(from_user.id.0).await;

            let alert = format!(
                "💥 <b>[ЗАЩИТА ОТ СЛИВА: ПРАВА ЗАМОРОЖЕНЫ]</b>\n\n\
                ⚠️ Администратор {} совершил <b>{} деструктивных действий за 60 секунд</b> в чате <b>{}</b>!\n\n\
                🔒 <b>Принятые экстренные меры:</b>\n\
                1. Сняты все права администратора в Telegram\n\
                2. Пользователь полностью заморожен (мут) в чате\n\
                3. Удален из базы администраторов бота",
                moderator_str, action_count, chat_title
            );

            for &owner in &cfg.owners {
                let _ = bot.send_message_auto(ChatId(owner as i64), &alert).parse_mode(ParseMode::Html).await;
            }

            logger::log_antinuke_event(bot, log_cid, chat_title, &moderator_str, action_count).await;
            let group_msg = format!(
                "🚨 <b>[ЗАЩИТА ОТ СЛИВА ПРАВ: СРАБОТАЛА БЛОКИРОВКА]</b>\n\n\
                Администратор {} совершил серию подозрительных блокировок ({} за минуту).\n\
                ⚡ С него немедленно отозваны все права администратора, а профиль заморожен до решения Владельца сети.",
                moderator_str, action_count
            );
            let _ = bot.send_message_auto(msg.chat.id, group_msg).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    }

    let eff_perms = db.get_effective_permissions(from_user.id.0).await;

    // Check Holy Immunity (Неприкасаемый)
    let is_punishment_action = match &cmd.action {
        ActionType::Mute { .. } | ActionType::Ban { .. } | ActionType::Warn { .. } | ActionType::Kick { .. } => true,
        ActionType::Clown { remove, .. } => !remove,
        ActionType::Polite { remove, .. } => !remove,
        ActionType::VoiceBan { remove, .. } => !remove,
        ActionType::StickerBan { remove, .. } => !remove,
        ActionType::Captcha { .. } => true,
        _ => false,
    };

    if is_punishment_action {
        if let Some(target) = &target_user {
            if db.is_holy_immune(target.id.0).await {
                let is_actor_lead_or_owner = is_lead_or_owner(from_user.id.0, cfg, db).await;
                if !is_actor_lead_or_owner {
                    let target_str = format_user(target);
                    let reject_msg = format!(
                        "👑 <b>[ОТКАЗАНО: НЕПРИКАСАЕМЫЙ]</b>\n\n\
                        Участник {} обладает статусом <b>«Неприкасаемый»</b>!\n\
                        🛡️ Младшая и старшая модерация не могут наказывать данного участника.\n\
                        <i>Применить санкции может исключительно Владелец группы или Главный администратор!</i>",
                        target_str
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reject_msg).parse_mode(ParseMode::Html).await;
                    return Ok(());
                }
            }
        }
    }

    match cmd.action {
        ActionType::Mute { duration_secs, reason } => {
            if eff_perms.max_mute_secs > 0 && (duration_secs == 0 || duration_secs > eff_perms.max_mute_secs) {
                let max_str = format_duration(eff_perms.max_mute_secs);
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    format!("❌ <b>Отказ в доступе!</b>\nВаша роль ограничена максимальным сроком мута: <b>{}</b>.", max_str)
                ).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let duration_str = format_duration(duration_secs);
                let nonce = store_pending_mute(PendingMuteInfo {
                    chat_id: chat.id,
                    chat_title: chat_title.to_string(),
                    target_uid: target_user.id.0,
                    target_name: target_user.first_name.clone(),
                    target_str: target_str.clone(),
                    duration_secs,
                    reason: reason.clone(),
                    actor_uid: from_user.id.0,
                    moderator_str: moderator_str.clone(),
                    log_cid,
                });

                let prompt = format!(
                    "🔇 <b>Выберите область мута для {}:</b>\n⏳ <b>Срок:</b> {}\n📝 <b>Причина:</b> <i>{}</i>",
                    target_str, duration_str, html_escape(&reason)
                );
                let kb = InlineKeyboardMarkup::new(vec![
                    vec![
                        InlineKeyboardButton::callback("🔇 Только в этом чате", format!("mute_one_{}", nonce)),
                        InlineKeyboardButton::callback("🌐 Во всех чатах", format!("mute_all_{}", nonce)),
                    ],
                    vec![
                        InlineKeyboardButton::callback("❌ Отмена", format!("mute_cancel_{}", nonce)),
                    ],
                ]);
                let _ = bot.send_message_auto(msg.chat.id, prompt).parse_mode(ParseMode::Html).reply_markup(kb).await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <b>Укажите нарушителя:</b>\n• Ответьте на его сообщение: <code>апекс мут 2м [причина]</code>\n• Или укажите юзернейм/ID: <code>апекс мут @user 2м</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Ban { duration_secs, reason } => {
            if !eff_perms.can_ban {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "❌ <b>Отказ в доступе!</b>\nВаша роль не имеет права блокировать (банить) участников чата."
                ).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let duration_str = format_duration(duration_secs);

                let until_dt = if duration_secs > 0 {
                    DateTime::from_timestamp(Utc::now().timestamp() + duration_secs, 0)
                } else {
                    None
                };

                let mut req = bot.ban_chat_member(msg.chat.id, target_user.id);
                if let Some(dt) = until_dt {
                    req = req.until_date(dt);
                }
                let res = req.await;

                match res {
                    Ok(_) => {
                        db.remove_active_mute(chat.id, target_user.id.0).await;

                        let mut synced_chats = 1;
                        if chat.sync_moderation {
                            let all_chats = db.get_chats().await;
                            for c in all_chats {
                                if c.id != chat.id {
                                    let mut r = bot.ban_chat_member(ChatId(c.id), target_user.id);
                                    if let Some(dt) = until_dt {
                                        r = r.until_date(dt);
                                    }
                                    if r.await.is_ok() {
                                        synced_chats += 1;
                                    }
                                }
                            }
                        }

                        let scope_text = if chat.sync_moderation && synced_chats > 1 {
                            format!(" (Заблокирован во всех {} чатах сети)", synced_chats)
                        } else {
                            "".to_string()
                        };

                        let reply_text = format!(
                            "🔨 <b>Пользователь {} заблокирован!</b>\n⏳ <b>Срок:</b> {}\n📝 <b>Причина:</b> <i>{}</i>{}",
                            target_str, duration_str, html_escape(&reason), scope_text
                        );
                        let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                        logger::log_moderation(
                            bot,
                            log_cid,
                            "БАН",
                            "🔨",
                            chat_title,
                            &moderator_str,
                            &target_str,
                            &duration_str,
                            &reason,
                            chat.sync_moderation,
                        )
                        .await;
                    }
                    Err(err) => {
                        let err_str = err.to_string();
                        let explanation = if err_str.contains("can't remove chat owner") || err_str.contains("CHAT_OWNER") {
                            "Нельзя заблокировать владельца (создателя) группы."
                        } else if err_str.contains("can't restrict chat administrator") || err_str.contains("CHAT_ADMIN_REQUIRED") {
                            "Нельзя заблокировать администратора чата! Telegram запрещает ботам наказывать администраторов. Сначала снимите с него права админа."
                        } else if err_str.contains("not enough rights") || err_str.contains("RIGHTS_NOT_ENOUGH") {
                            "У бота недостаточно прав! В настройках группы -> Администраторы -> Апекс -> включите право «Блокировка участников»."
                        } else if err_str.contains("user not found") || err_str.contains("USER_NOT_PARTICIPANT") {
                            "Пользователь не найден в группе или уже покинул её."
                        } else {
                            "Убедитесь, что бот является администратором с правом блокировки, а цель не администратор группы."
                        };

                        let reply = format!(
                            "❌ <b>Не удалось заблокировать пользователя!</b>\n\n\
                            <b>Причина:</b> {}\n\
                            <i>Ответ Telegram:</i> <code>{}</code>",
                            explanation, html_escape(&err_str)
                        );
                        let _ = bot.send_message_auto(msg.chat.id, reply).parse_mode(ParseMode::Html).await;
                    }
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <b>Укажите нарушителя:</b>\n• Ответьте на его сообщение: <code>апекс бан 2д [причина]</code>\n• Или укажите юзернейм/ID: <code>апекс бан @user 2д</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Unmute => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let default_perms = ChatPermissions::SEND_MESSAGES
                    | ChatPermissions::SEND_MEDIA_MESSAGES
                    | ChatPermissions::SEND_OTHER_MESSAGES
                    | ChatPermissions::ADD_WEB_PAGE_PREVIEWS;

                let res = bot.restrict_chat_member(msg.chat.id, target_user.id, default_perms).await;
                if res.is_ok() {
                    db.remove_active_mute(chat.id, target_user.id.0).await;
                    let reply_text = format!("🔊 <b>Пользователь {} размучен!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                    logger::log_moderation(
                        bot,
                        log_cid,
                        "РАЗМУТ",
                        "🔊",
                        chat_title,
                        &moderator_str,
                        &target_str,
                        "—",
                        "Снятие мута модератором",
                        chat.sync_moderation,
                    )
                    .await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Не удалось снять мут с пользователя.").await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение нарушителя командой: <code>апекс размут</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Unban => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let res = bot.unban_chat_member(msg.chat.id, target_user.id).await;
                if res.is_ok() {
                    let reply_text = format!("🕊️ <b>Пользователь {} разблокирован!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                    logger::log_moderation(
                        bot,
                        log_cid,
                        "РАЗБАН",
                        "🕊️",
                        chat_title,
                        &moderator_str,
                        &target_str,
                        "—",
                        "Разблокирован модератором",
                        chat.sync_moderation,
                    )
                    .await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "❌ Не удалось разблокировать пользователя.").await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение нарушителя командой: <code>апекс разбан</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Warn { reason } => {
            if !eff_perms.can_warn {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "❌ <b>Отказ в доступе!</b>\nВаша роль не имеет права выдавать предупреждения (варны)."
                ).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let warn_count = db.add_warn(target_user.id.0, chat.id, reason.clone()).await;

                if warn_count >= 5 {
                    let _ = bot.ban_chat_member(msg.chat.id, target_user.id).await;
                    db.reset_warns(target_user.id.0, chat.id).await;
                    let reply_text = format!(
                        "⛔ <b>Пользователь {} получил 5-й варн и заблокирован!</b>\n📝 <b>Причина:</b> <i>{}</i>",
                        target_str, html_escape(&reason)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                    logger::log_moderation(
                        bot,
                        log_cid,
                        "БАН (5 ВАРНОВ)",
                        "⛔",
                        chat_title,
                        &moderator_str,
                        &target_str,
                        "Перманентно",
                        &format!("Превышен лимит предупреждений (5/5). Последняя причина: {}", reason),
                        false,
                    )
                    .await;
                } else if warn_count >= 3 {
                    let until_dt = DateTime::from_timestamp(Utc::now().timestamp() + 86400, 0);
                    let mut req = bot.restrict_chat_member(msg.chat.id, target_user.id, ChatPermissions::empty());
                    if let Some(dt) = until_dt {
                        req = req.until_date(dt);
                    }
                    let _ = req.await;
                    db.record_mute(chat.id, target_user.id.0, &target_user.first_name, Utc::now().timestamp() + 86400).await;

                    let reply_text = format!(
                        "⚠️ <b>Пользователь {} получил {}-е предупреждение!</b>\n⏳ <b>Выдан мут на 24 часа.</b>\n📝 <b>Причина:</b> <i>{}</i>",
                        target_str, warn_count, html_escape(&reason)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                    logger::log_moderation(
                        bot,
                        log_cid,
                        "ВАРН (3/5 -> МУТ 24Ч)",
                        "⚠️",
                        chat_title,
                        &moderator_str,
                        &target_str,
                        "24 часа",
                        &reason,
                        false,
                    )
                    .await;
                } else {
                    let reply_text = format!(
                        "⚠️ <b>Пользователь {} получил предупреждение [{}/5]!</b>\n📝 <b>Причина:</b> <i>{}</i>",
                        target_str, warn_count, html_escape(&reason)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                    logger::log_moderation(
                        bot,
                        log_cid,
                        "ВАРН",
                        "⚠️",
                        chat_title,
                        &moderator_str,
                        &target_str,
                        &format!("{}/5", warn_count),
                        &reason,
                        false,
                    )
                    .await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение нарушителя командой: <code>апекс варн [причина]</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Unwarn => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                db.reset_warns(target_user.id.0, chat.id).await;
                let reply_text = format!("✅ <b>Все предупреждения с пользователя {} сняты!</b>", target_str);
                let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                logger::log_moderation(
                    bot,
                    log_cid,
                    "СБРОС ВАРНОВ",
                    "✅",
                    chat_title,
                    &moderator_str,
                    &target_str,
                    "—",
                    "Предупреждения сброшены модератором",
                    false,
                )
                .await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение нарушителя командой: <code>апекс разварн</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Kick { reason } => {
            if !eff_perms.can_kick {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "❌ <b>Отказ в доступе!</b>\nВаша роль не имеет права исключать (кикать) участников чата."
                ).parse_mode(ParseMode::Html).await;
                return Ok(());
            }
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let _ = bot.unban_chat_member(msg.chat.id, target_user.id).await;
                let reply_text = format!(
                    "👢 <b>Пользователь {} исключен из чата!</b>\n📝 <b>Причина:</b> <i>{}</i>",
                    target_str, html_escape(&reason)
                );
                let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;

                logger::log_moderation(
                    bot,
                    log_cid,
                    "КИК",
                    "👢",
                    chat_title,
                    &moderator_str,
                    &target_str,
                    "—",
                    &reason,
                    false,
                )
                .await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение нарушителя командой: <code>апекс кик [причина]</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::AddAdmin => {
            if let Some(target_user) = target_user {
                db.add_admin(target_user.id.0, target_user.username.clone()).await;
                let reply_text = format!(
                    "👑 <b>Пользователь {} назначен администратором бота!</b>\nОн получил доступ к управлению модерацией без перезапуска.",
                    format_user(&target_user)
                );
                let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение пользователя или укажите его юзернейм: <code>апекс админ @username</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::RemoveAdmin => {
            if let Some(target_user) = target_user {
                let removed = db.remove_admin(target_user.id.0).await;
                if removed {
                    let reply_text = format!("❌ <b>Пользователь {} снят с должности администратора бота.</b>", format_user(&target_user));
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;
                } else {
                    let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не был администратором бота или является главным владельцем.").await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Ответьте на сообщение пользователя: <code>апекс снятьадмина</code>").parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::AssignRole { role } => {
            let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
            let my_roles = db.get_user_roles(from_user.id.0).await;
            let can_manage_roles = is_owner || my_roles.contains(&"Руководство".to_string()) || my_roles.contains(&"leadership".to_string());
            if !can_manage_roles {
                let _ = bot.send_message_auto(msg.chat.id, "⛔ Назначать роли могут только Создатель бота и Руководство!").parse_mode(ParseMode::Html).await;
                return Ok(());
            }

            if let Some(target_user) = target_user {
                match db.add_user_role(target_user.id.0, &role).await {
                    Ok(count) => {
                        let badge = match role.as_str() {
                            "Руководство" => "🎖️",
                            "Главный администратор" => "⚔️",
                            "Старший администратор" => "🛡️",
                            _ => "🔰",
                        };
                        let reply_text = format!(
                            "{} <b>Пользователю {} успешно присвоена роль «{}»!</b>\nВсего активных ролей у участника: <b>{}/2</b>.",
                            badge, format_user(&target_user), role, count
                        );
                        let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;
                    }
                    Err(err) => {
                        let _ = bot.send_message_auto(msg.chat.id, format!("⚠️ <b>Ошибка:</b> {}", err)).parse_mode(ParseMode::Html).await;
                    }
                }
            } else {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "ℹ️ <b>Формат команды:</b>\n• <code>апекс роль @user младший</code> (или <i>старший</i>, <i>главный</i>, <i>руководство</i>)\n• Или ответом на сообщение: <code>апекс роль старший</code>"
                ).parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::RemoveRole { role } => {
            let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
            let my_roles = db.get_user_roles(from_user.id.0).await;
            let can_manage_roles = is_owner || my_roles.contains(&"Руководство".to_string()) || my_roles.contains(&"leadership".to_string());
            if !can_manage_roles {
                let _ = bot.send_message_auto(msg.chat.id, "⛔ Снимать роли могут только Создатель бота и Руководство!").parse_mode(ParseMode::Html).await;
                return Ok(());
            }

            if let Some(target_user) = target_user {
                if let Some(r) = role {
                    db.remove_user_role(target_user.id.0, &r).await;
                    let reply_text = format!(
                        "❌ <b>С пользователя {} снята роль «{}».</b>",
                        format_user(&target_user), r
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;
                } else {
                    let roles = db.get_user_roles(target_user.id.0).await;
                    for r in roles {
                        db.remove_user_role(target_user.id.0, &r).await;
                    }
                    let reply_text = format!(
                        "❌ <b>С пользователя {} сняты все роли администрации.</b>",
                        format_user(&target_user)
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).await;
                }
            } else {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    "ℹ️ <b>Формат команды:</b>\n• <code>апекс снятьроль @user [роль]</code>\n• Или ответом на сообщение: <code>апекс снятьроль</code>"
                ).parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Status | ActionType::Info => {
            handle_group_help_or_start(bot, msg, db, cfg).await?;
        }
        ActionType::AntiRaidToggle => {
            if let Some(new_status) = db.toggle_anti_raid(chat.id).await {
                let text = if new_status {
                    "🚨 <b>Режим Антирейда ВКЛЮЧЕН!</b> Все входящие участники будут заблокированы."
                } else {
                    "🟢 <b>Режим Антирейда выключен.</b> Вход в чат свободен."
                };
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::AiToggle => {
            if let Some(new_status) = db.toggle_ai(chat.id).await {
                let text = if new_status {
                    "🛡️ <b>Умный фильтр чата включен!</b>"
                } else {
                    "⏸️ <b>Фильтр чата выключен.</b>"
                };
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
            }
        }
        ActionType::Clown { target_username: _, target_id: _, duration_secs, remove } => {
            let eff_target = target_user.or_else(|| {
                if remove {
                    msg.from.as_ref().cloned()
                } else {
                    None
                }
            });
            if let Some(target_user) = eff_target {
                let target_str = format_user(&target_user);
                if remove {
                    db.remove_clown_mode(target_user.id.0).await;
                    let reply_text = format!("🤡 <b>Клоун-мод снят с {}!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                } else {
                    let d_secs = if duration_secs > 0 { duration_secs } else { 1800 };
                    db.set_clown_mode(target_user.id.0, d_secs).await;
                    let dur_str = format_duration(d_secs);
                    let reply_text = format!(
                        "🤡 <b>Пользователю {} включен клоун-мод ({})!</b>\n<i>Все его сообщения будут клоунизироваться.</i>",
                        target_str, dur_str
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Укажите пользователя:</i> <code>апекс клоун 30м @user</code> (или <code>снятьклоуна</code> в ответ)").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::Polite { target_username: _, target_id: _, duration_secs, remove } => {
            let eff_target = target_user.or_else(|| {
                if remove {
                    msg.from.as_ref().cloned()
                } else {
                    None
                }
            });
            if let Some(target_user) = eff_target {
                let target_str = format_user(&target_user);
                if remove {
                    db.remove_polite_mode(target_user.id.0).await;
                    let reply_text = format!("🎩 <b>Дворянский стиль снят с {}!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                } else {
                    let d_secs = if duration_secs > 0 { duration_secs } else { 1800 };
                    db.set_polite_mode(target_user.id.0, d_secs).await;
                    let dur_str = format_duration(d_secs);
                    let reply_text = format!(
                        "🎩 <b>Пользователю {} включен дворянский стиль ({})!</b>\n<i>Все его реплики переводятся в вежливый тон.</i>",
                        target_str, dur_str
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Укажите пользователя:</i> <code>апекс дворянин 30м @user</code> (или <code>снятьвежливость</code> в ответ)").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::VoiceBan { target_username: _, target_id: _, duration_secs, remove } => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                if remove {
                    db.remove_voice_ban(target_user.id.0).await;
                    let reply_text = format!("🗣 <b>Для {} разблокированы голосовые и кружки!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                } else {
                    let d_secs = if duration_secs > 0 { duration_secs } else { 3600 };
                    db.set_voice_ban(target_user.id.0, d_secs).await;
                    let dur_str = format_duration(d_secs);
                    let reply_text = format!(
                        "🤐 <b>Для {} заблокированы голосовые и кружки ({})!</b>",
                        target_str, dur_str
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Укажите пользователя:</i> <code>апекс рот 1ч @user</code> (или <code>снятьрот</code> в ответ)").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::StickerBan { target_username: _, target_id: _, duration_secs, remove } => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                if remove {
                    db.remove_sticker_ban(target_user.id.0).await;
                    let reply_text = format!("✨ <b>Для {} разблокированы стикеры и GIF!</b>", target_str);
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                } else {
                    let d_secs = if duration_secs > 0 { duration_secs } else { 7200 };
                    db.set_sticker_ban(target_user.id.0, d_secs).await;
                    let dur_str = format_duration(d_secs);
                    let reply_text = format!(
                        "🚫 <b>Для {} заблокированы стикеры и GIF ({})!</b>",
                        target_str, dur_str
                    );
                    let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
                }
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Укажите пользователя:</i> <code>апекс стикербан 2ч @user</code> (или <code>снятьстикербан</code> в ответ)").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::VoiceStop => {
            let _ = crate::config::post_voice(&http_client, "/stop")
                .json(&serde_json::json!({ "chat_id": chat.id }))
                .send()
                .await;
            db.clear_music_track(chat.id).await;
            let _ = bot.send_message_auto(msg.chat.id, "⏹ <b>Трансляция звука в голосовом чате остановлена!</b>")
                .parse_mode(ParseMode::Html)
                .disable_notification(true)
                .await;
        }
        ActionType::VoiceKick { .. } => {
            if let Some(target_user) = target_user {
                let target_str = format_user(&target_user);
                let _ = bot.ban_chat_member(msg.chat.id, target_user.id).await;
                let _ = bot.unban_chat_member(msg.chat.id, target_user.id).await;
                let reply_text = format!("🔇 <b>{}</b> <i>отключен(а) от голосового чата.</i>", target_str);
                let _ = bot.send_message_auto(msg.chat.id, reply_text).parse_mode(ParseMode::Html).disable_notification(true).await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Ответьте на сообщение участника командой:</i> <code>апекс войскик</code>").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::Dossier { .. } => {
            let eff_target = target_user.or_else(|| msg.from.as_ref().cloned());
            if let Some(target_user) = eff_target {
                let target_str = format_user(&target_user);
                let (first_seen, msg_count, warns, is_muted) = db.get_user_dossier(target_user.id.0, chat.id).await;
                let trust_score = db.compute_trust_score(target_user.id.0, chat.id).await;
                let user_rank = db.get_user_rank(target_user.id.0).await;
                let seen_str = if first_seen > 0 {
                    DateTime::from_timestamp(first_seen, 0)
                        .map(|dt| dt.format("%d.%m.%Y %H:%M").to_string())
                        .unwrap_or_else(|| "Неизвестно".to_string())
                } else {
                    "Только что".to_string()
                };
                let status_str = if is_muted { "🔴 В муте" } else { "🟢 Чист" };
                let rank_str = if user_rank > 0 { format!("Ур.{}", user_rank) } else { "Участник".to_string() };
                let text = format!(
                    "📋 <b>ДОСЬЕ УЧАСТНИКА</b> · {}\n\
                    ─────────────────────────────\n\
                    • <b>ID:</b> <code>{}</code>\n\
                    • <b>В чате с:</b> <code>{}</code>\n\
                    • <b>Сообщений:</b> <code>{}</code>\n\
                    • <b>Trust Score:</b> <code>{}/100</code> · <b>Ранг:</b> <code>{}</code>\n\
                    • <b>Варны:</b> <code>{}/3</code> · <b>Статус:</b> {}\n\
                    ─────────────────────────────",
                    target_str, target_user.id.0, seen_str, msg_count, trust_score, rank_str, warns, status_str
                );
                let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).disable_notification(true).await;
            } else {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Укажите пользователя:</i> <code>апекс досье @user</code> или ответьте на его сообщение.").parse_mode(ParseMode::Html).disable_notification(true).await;
            }
        }
        ActionType::PenalList => {
            let active_mutes = db.get_active_mutes(chat.id).await;
            if active_mutes.is_empty() {
                let _ = bot.send_message_auto(msg.chat.id, "📋 <b>Штрафбат пуст.</b> Нарушителей в муте нет.")
                    .parse_mode(ParseMode::Html)
                    .disable_notification(true)
                    .await;
            } else {
                let now = chrono::Utc::now().timestamp();
                let mut lines = Vec::new();
                for (uid, name, until) in active_mutes.iter().take(15) {
                    let left = if *until == 0 {
                        "навсегда".to_string()
                    } else if *until > now {
                        let diff = *until - now;
                        if diff >= 86400 {
                            format!("еще {} д.", diff / 86400)
                        } else if diff >= 3600 {
                            format!("еще {} ч.", diff / 3600)
                        } else if diff >= 60 {
                            format!("еще {} мин.", diff / 60)
                        } else {
                            format!("еще {} сек.", diff)
                        }
                    } else {
                        "истекает".to_string()
                    };
                    lines.push(format!("• 👤 <b>{}</b> (<code>{}</code>) — ⏳ <i>{}</i>", html_escape(name), uid, left));
                }
                let text = format!(
                    "📋 <b>ШТРАФБАТ ГРУППЫ ({})</b>\n\
                    ─────────────────────────────\n\
                    {}\n\
                    ─────────────────────────────",
                    active_mutes.len(),
                    lines.join("\n")
                );
                let _ = bot.send_message_auto(msg.chat.id, text)
                    .parse_mode(ParseMode::Html)
                    .disable_notification(true)
                    .await;
            }
        }
        ActionType::Snowball => {
            let eff_target_id = cmd.target_id.or_else(|| target_user.as_ref().map(|u| u.id.0));
            crate::games::handle_snowball_cmd(bot, msg, db, cmd.target_username, eff_target_id).await?;
        }
        ActionType::SnowTop => {
            crate::games::handle_snowtop_cmd(bot, msg, db).await?;
        }
        ActionType::TimedAnnounce { duration_secs, text } => {
            let is_owner = is_owner_check(from_user.id.0, cfg, db).await;
            let is_admin = is_owner || is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat.id).await;
            if !is_admin {
                let _ = bot.send_message_auto(msg.chat.id, "⛔ Команда доступна только Администраторам!").parse_mode(ParseMode::Html).disable_notification(true).await;
            } else if text.is_empty() {
                let _ = bot.send_message_auto(msg.chat.id, "ℹ️ <i>Формат:</i> <code>апекс анонс [время] [текст]</code>\n<i>Пример:</i> <code>апекс анонс 1ч Внимание! Сегодня в 20:00 стрим в войсе!</code>").parse_mode(ParseMode::Html).disable_notification(true).await;
            } else {
                let dur_str = format_duration(duration_secs);
                let post_text = format!(
                    "📢 <b>[ВАЖНОЕ ОБЪЯВЛЕНИЕ]</b>\n\n\
                    {}\n\n\
                    ⏱️ <i>Автоматически исчезнет через: {}</i>",
                    html_escape(&text),
                    dur_str
                );
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, post_text).parse_mode(ParseMode::Html).await {
                    crate::auto_delete::pin_and_protect(&bot, &db, msg.chat.id, sent.id).await;
                    db.add_timed_announcement(chat.id, sent.id.0, duration_secs).await;
                    let _ = bot.delete_message(msg.chat.id, msg.id).await;
                }
            }
        }
        ActionType::OnlineAdmins => {
            handle_online_admins_cmd(bot, msg, db, cfg).await?;
        }
        ActionType::Shop => {
            handle_shop_cmd(bot, msg, db).await?;
        }
        ActionType::SnowShop => {
            let _ = crate::snowshop::send_shop_panel(bot, db, msg.chat.id.0, from_user.id.0).await;
        }
        ActionType::Advent => {
            let _ = crate::advent::send_panel(bot, db, msg.chat.id.0, from_user.id.0).await;
        }
        ActionType::Translate => {
            crate::translator::handle_command(bot, msg, db, cfg, http_client).await?;
        }
        ActionType::Idea => {
            crate::ideas::send_group_redirect(bot, msg).await?;
        }
        ActionType::Captcha { .. } => {
            handle_captcha_command(bot, msg, db, cfg, from_user, target_user).await?;
        }
        _ => {}
    }

    Ok(())
}

pub async fn handle_captcha_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    moderator: &teloxide::types::User,
    target_user: Option<teloxide::types::User>,
) -> ResponseResult<()> {
    let target = match target_user {
        Some(u) => u,
        None => {
            let _ = bot.send_message_auto(
                msg.chat.id,
                "ℹ️ <b>Укажите цель:</b> <code>апекс капча @username</code> или ответьте командой <code>капча</code> на сообщение участника."
            ).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    if target.id == moderator.id {
        let _ = bot.send_message_auto(msg.chat.id, "❌ Вы не можете выдать капчу самому себе!").await;
        return Ok(());
    }

    if db.is_holy_immune(target.id.0).await || is_owner_check(target.id.0, cfg, db).await {
        let _ = bot.send_message_auto(msg.chat.id, "👑 <b>[ОТКАЗАНО: ИММУНИТЕТ]</b> Пользователь защищен от проверок и наказаний!").parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let chat_id = msg.chat.id.0;
    let target_id = target.id.0;
    let target_str = format_user(&target);
    let mod_str = format_user(moderator);

    let _ = bot.restrict_chat_member(msg.chat.id, target.id, ChatPermissions::empty()).await;

    let challenges = [
        ("Яблоко", "🍎", vec!["🍌", "🍎", "🍇", "🍓"]),
        ("Котик", "🐱", vec!["🐶", "🐱", "🐰", "🦊"]),
        ("Машина", "🚗", vec!["✈️", "🚀", "🚗", "🚲"]),
        ("Солнышко", "☀️", vec!["🌧️", "⚡", "❄️", "☀️"]),
        ("Пицца", "🍕", vec!["🍔", "🍕", "🍟", "🍩"]),
        ("Звездочка", "⭐", vec!["💎", "🔥", "⭐", "🍀"]),
    ];
    let choice_idx = (Utc::now().timestamp_millis().abs() as usize) % challenges.len();
    let (name, correct_emoji, mut options) = challenges[choice_idx].clone();

    let shift = (target_id as usize) % options.len();
    options.rotate_left(shift);

    let text = format!(
        "🧩 <b>[ПРОВЕРКА НА ЧЕЛОВЕКА / КАПЧА]</b>\n\n\
        Внимание, {}!\n\
        Администратор {} запросил ручную верификацию.\n\n\
        👉 <b>Выберите:</b> {} (<b>{}</b>)\n\
        ⏳ <b>Время на ответ:</b> 60 секунд.\n\
        <i>⚠️ При ошибке или бездействии вы будете исключены из чата!</i>",
        target_str, mod_str, correct_emoji, name
    );

    let mut row: Vec<InlineKeyboardButton> = Vec::new();
    for opt in &options {
        if opt == &correct_emoji {
            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_ok_{}_{}", target_id, chat_id)));
        } else {
            row.push(InlineKeyboardButton::callback(opt.to_string(), format!("captcha_fail_{}_{}", target_id, chat_id)));
        }
    }
    let bypass_row = vec![
        InlineKeyboardButton::callback("🛡️ Снять капчу (Админ)", format!("captcha_bypass_{}_{}", target_id, chat_id))
    ];
    let kb = InlineKeyboardMarkup::new(vec![row, bypass_row]);

    if let Ok(sent_msg) = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await {
        let active = crate::db::ActiveCaptcha {
            chat_id,
            user_id: target_id,
            challenge_name: name.to_string(),
            correct_emoji: correct_emoji.to_string(),
            options: options.iter().map(|s| s.to_string()).collect(),
            expires_at: Utc::now().timestamp() + 60,
            message_id: sent_msg.id.0,
        };
        db.add_active_captcha(active).await;

        let bot_clone = bot.clone();
        let db_clone = db.clone();
        let target_user_clone = target.clone();
        let cid = msg.chat.id;
        let mid = sent_msg.id;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if db_clone.is_captcha_pending(cid.0, target_id).await {
                let _ = db_clone.remove_active_captcha(cid.0, target_id).await;
                let _ = bot_clone.ban_chat_member(cid, target_user_clone.id).await;
                let _ = bot_clone.unban_chat_member(cid, target_user_clone.id).await;
                let target_str = format_user(&target_user_clone);
                let fail_text = format!(
                    "⏳ <b>[ВРЕМЯ ВЫШЛО]</b>\nПользователь {} не прошел проверку за 60 секунд и был исключен из чата.",
                    target_str
                );
                let _ = bot_clone.edit_message_text(cid, mid, fail_text).parse_mode(ParseMode::Html).await;
                tokio::time::sleep(Duration::from_secs(10)).await;
                let _ = bot_clone.delete_message(cid, mid).await;
            }
        });
    }

    Ok(())
}

pub fn format_user(user: &teloxide::types::User) -> String {
    if let Some(un) = &user.username {
        format!("@{}", un)
    } else {
        format!(
            "<a href=\"tg://user?id={}\">{}</a>",
            user.id.0,
            html_escape(&user.first_name)
        )
    }
}

pub fn format_duration(secs: i64) -> String {
    if secs == 0 {
        return "Навсегда".to_string();
    }
    if secs >= 86400 {
        let days = secs / 86400;
        format!("{} д.", days)
    } else if secs >= 3600 {
        let hours = secs / 3600;
        format!("{} ч.", hours)
    } else {
        let mins = secs / 60;
        format!("{} мин.", mins)
    }
}

pub fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Tightened commercial drug-trafficking filter: matches unmistakable shop/courier/sale ads only,
/// leaving nuanced conversational mentions to context-aware AI inspection to prevent false positives.
pub fn check_for_illegal_drugs(text: &str) -> bool {
    let lower = text.to_lowercase();
    let norm = lower
        .replace('a', "а")
        .replace('o', "о")
        .replace('e', "е")
        .replace('c', "с")
        .replace('p', "р")
        .replace('x', "х")
        .replace('y', "у")
        .replace('k', "к");

    let contains_any = |patterns: &[&str]| -> bool {
        patterns.iter().any(|p| lower.contains(p) || norm.contains(p))
    };

    let explicit_shop_spam = [
        "наркошоп",
        "работа кладмен",
        "кладмен требу",
        "ищу кладмен",
        "коку на хату",
        "коку заказ",
        "свежие шишки в налич",
        "свежий меф в налич",
    ];
    if contains_any(&explicit_shop_spam) {
        return true;
    }

    let hard_substances = [
        "метадон",
        "мефедрон",
        "альфа-пвп",
        "альфа пвп",
        "a-pvp",
        "apvp",
        "кокаин",
        "героин",
        "амфетамин",
        "гашиш",
    ];
    let trade_cues = [
        "прайс",
        "в наличии",
        "кладмен",
        "доставка",
        "куплю",
        "продам",
        "на хату",
        "взять грамм",
        "дорожк",
        "пиши в лс",
    ];

    if contains_any(&hard_substances) && contains_any(&trade_cues) {
        return true;
    }

    let ambiguous_terms = ["шишк", "бошк", "мефе", "кокс", "закладк"];
    let strict_dealer_cues = ["кладмен", "наркошоп", "прайс", "взять грамм", "дорожк", "в наличии"];
    contains_any(&ambiguous_terms) && contains_any(&strict_dealer_cues)
}

static VISION_CLEAN_CACHE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static VISION_COOLDOWN_UNTIL: AtomicI64 = AtomicI64::new(0);
static VISION_ALBUM_STATE: OnceLock<Mutex<HashMap<(i64, String), VisionAlbumState>>> = OnceLock::new();

/// Короткая память об альбоме: если один кадр признан нарушением, удаляем
/// весь альбом и не даём остальным кадрам пройти по отдельности.
#[derive(Clone, Default)]
struct VisionAlbumState {
    message_ids: Vec<i32>,
    flagged: bool,
    updated_at: i64,
}

const VISION_ALBUM_TTL_SECS: i64 = 600;

fn vision_album_state() -> &'static Mutex<HashMap<(i64, String), VisionAlbumState>> {
    VISION_ALBUM_STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_vision_album_message(
    chat_id: i64,
    group_id: &str,
    message_id: i32,
) -> (bool, Vec<i32>) {
    let now = Utc::now().timestamp();
    let mut map = match vision_album_state().lock() {
        Ok(g) => g,
        Err(_) => return (false, vec![message_id]),
    };
    map.retain(|_, state| now - state.updated_at <= VISION_ALBUM_TTL_SECS);
    let entry = map
        .entry((chat_id, group_id.to_string()))
        .or_default();
    if !entry.message_ids.contains(&message_id) {
        entry.message_ids.push(message_id);
    }
    entry.updated_at = now;
    (entry.flagged, entry.message_ids.clone())
}

/// Возвращает `(первый_флаг, все_известные_id_альбома)`.
fn mark_vision_album_violation(
    chat_id: i64,
    group_id: &str,
    message_id: i32,
) -> (bool, Vec<i32>) {
    let now = Utc::now().timestamp();
    let mut map = match vision_album_state().lock() {
        Ok(g) => g,
        Err(_) => return (true, vec![message_id]),
    };
    map.retain(|_, state| now - state.updated_at <= VISION_ALBUM_TTL_SECS);
    let entry = map
        .entry((chat_id, group_id.to_string()))
        .or_default();
    if !entry.message_ids.contains(&message_id) {
        entry.message_ids.push(message_id);
    }
    let first = !entry.flagged;
    entry.flagged = true;
    entry.updated_at = now;
    (first, entry.message_ids.clone())
}

fn is_vision_media_cached_clean(key: &str) -> bool {
    let cache = VISION_CLEAN_CACHE.get_or_init(|| Mutex::new(HashSet::new()));
    cache.lock().map(|g| g.contains(key)).unwrap_or(false)
}

fn record_vision_clean_media(key: String) {
    let cache = VISION_CLEAN_CACHE.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut g) = cache.lock() {
        if g.len() >= 4096 {
            g.clear();
        }
        g.insert(key);
    }
}

fn is_vision_cooldown_active() -> bool {
    let until = VISION_COOLDOWN_UNTIL.load(Ordering::Relaxed);
    until > Utc::now().timestamp()
}

fn record_vision_rate_limit(seconds: i64) {
    let until = Utc::now().timestamp() + seconds;
    VISION_COOLDOWN_UNTIL.store(until, Ordering::Relaxed);
}

fn is_self_bot_user(user: &teloxide::types::User, token: &str) -> bool {
    token
        .split(':')
        .next()
        .and_then(|id_str| id_str.parse::<u64>().ok())
        .map(|bot_id| user.id.0 == bot_id)
        .unwrap_or(false)
}

#[derive(Clone, Debug, Default)]
pub struct ExtractedMessageMeta {
    pub urls: Vec<String>,
    pub button_labels: Vec<String>,
    pub has_hidden_text_link: bool,
    pub has_url_button: bool,
    pub via_bot_username: Option<String>,
}

/// Extracts hidden TextLink/Url entities, inline keyboard URL buttons, and via_bot metadata
/// so sponsor-bot ads cannot evade text-only checks.
pub fn extract_message_meta(msg: &Message) -> ExtractedMessageMeta {
    let mut meta = ExtractedMessageMeta::default();

    if let Some(entities) = msg.parse_entities() {
        for ent in entities {
            match &ent.kind() {
                MessageEntityKind::TextLink { url } => {
                    meta.has_hidden_text_link = true;
                    meta.urls.push(url.to_string());
                }
                MessageEntityKind::Url => {
                    meta.urls.push(ent.text().to_string());
                }
                _ => {}
            }
        }
    }

    if let Some(entities) = msg.parse_caption_entities() {
        for ent in entities {
            match &ent.kind() {
                MessageEntityKind::TextLink { url } => {
                    meta.has_hidden_text_link = true;
                    meta.urls.push(url.to_string());
                }
                MessageEntityKind::Url => {
                    meta.urls.push(ent.text().to_string());
                }
                _ => {}
            }
        }
    }

    if let Some(kb) = msg.reply_markup() {
        for row in &kb.inline_keyboard {
            for btn in row {
                match &btn.kind {
                    InlineKeyboardButtonKind::Url(url) => {
                        meta.has_url_button = true;
                        meta.button_labels.push(btn.text.clone());
                        meta.urls.push(url.to_string());
                    }
                    InlineKeyboardButtonKind::LoginUrl(login) => {
                        meta.has_url_button = true;
                        meta.button_labels.push(btn.text.clone());
                        meta.urls.push(login.url.to_string());
                    }
                    _ => {}
                }
            }
        }
    }

    if let Some(vb) = msg.via_bot.as_ref() {
        meta.via_bot_username = vb.username.clone();
    }

    meta
}

fn has_plain_url(lower: &str) -> bool {
    lower.contains("t.me/")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains(".ru/")
        || lower.contains(".com/")
        || lower.contains(".org/")
        || lower.contains(".net/")
        || lower.contains(".xyz/")
        || lower.contains(".gg/")
        || lower.contains(".ua/")
}

/// Offline commercial/sponsor ad detector supporting RU/UA/EN promos, hidden TextLinks, and URL buttons.
pub fn detect_commercial_ad(
    text: &str,
    meta: &ExtractedMessageMeta,
    is_bot_sender: bool,
) -> Option<String> {
    let lower_text = text.to_lowercase();
    let lower_buttons = meta.button_labels.join(" ").to_lowercase();
    let combined = format!("{} {}", lower_text, lower_buttons);

    let cta_patterns = [
        "перейти на канал", "перейти до нас", "тиць сюди", "тиць", "жми сюда",
        "подпиш", "підпиш", "в закріпі", "в закрепе", "переходи", "переходь",
        "пиши в лс", "замов", "заказ", "купити", "купить", "продам", "покупай",
    ];
    let shop_patterns = [
        "магазин", "мерч", "шоп", "ассортимент", "асортимент", "каталог",
        "відправок", "отправок", "фігурк", "фигурк", "лотів", "лотов", "оригінальн",
        "оригинальн", "доставка", "товар", "прайс",
    ];
    let price_patterns = [
        "ціни від", "цены от", "грн", "₴", "знижк", "скидк", "промокод",
        "безкоштовно", "крипт", "казино", "заработ", "заробіт", "бонус к депозит",
        "доход", "ставк",
    ];
    let raffle_patterns = [
        "розіграш", "розыгрыш", "аукціон", "аукцион", "лотере", "гівевей", "гивевей",
    ];
    let promo_button_patterns = [
        "канал", "подпис", "підпис", "перейти", "магазин", "купи", "заказ", "замов",
        "получить", "отримати", "акц", "бонус", "розіграш", "розыгрыш", "join", "channel", "shop",
    ];

    let has_cta = cta_patterns.iter().any(|p| combined.contains(p));
    let has_shop = shop_patterns.iter().any(|p| combined.contains(p));
    let has_price = price_patterns.iter().any(|p| combined.contains(p));
    let has_raffle = raffle_patterns.iter().any(|p| combined.contains(p));
    let has_promo_btn = promo_button_patterns.iter().any(|p| lower_buttons.contains(p));

    let promo_score = [has_cta, has_shop, has_price, has_raffle]
        .into_iter()
        .filter(|&x| x)
        .count();

    let has_any_url = meta.has_hidden_text_link
        || meta.has_url_button
        || !meta.urls.is_empty()
        || has_plain_url(&lower_text);

    if is_bot_sender && meta.has_url_button && (has_promo_btn || promo_score >= 1) {
        return Some("Рекламный / спонсорский пост с переходом на канал".to_string());
    }

    if (meta.has_url_button && (has_promo_btn || promo_score >= 1))
        || (meta.has_hidden_text_link && promo_score >= 2)
    {
        return Some("Скрытая реклама со ссылкой или кнопкой перехода".to_string());
    }

    if has_any_url && promo_score >= 2 {
        return Some("Коммерческая реклама / пиар постороннего ресурса".to_string());
    }

    if promo_score >= 4 || (promo_score >= 3 && (is_bot_sender || meta.via_bot_username.is_some())) {
        return Some("Коммерческое рекламное объявление".to_string());
    }

    None
}

fn build_ai_inspection_input(
    cleaned_text: &str,
    meta: &ExtractedMessageMeta,
    sender: &teloxide::types::User,
) -> String {
    let mut parts = vec![cleaned_text.to_string()];
    let author = sender
        .username
        .as_ref()
        .map(|u| format!("{} (@{})", sender.first_name, u))
        .unwrap_or_else(|| sender.first_name.clone());
    parts.push(format!("[Автор: {} | ID: {}]", author, sender.id.0));
    if sender.is_bot {
        let bname = sender.username.as_deref().unwrap_or(&sender.first_name);
        parts.push(format!("[Отправлено ботом: {}]", bname));
    }
    if let Some(ref vb) = meta.via_bot_username {
        parts.push(format!("[Via inline bot: @{}]", vb));
    }
    if !meta.button_labels.is_empty() {
        parts.push(format!("[URL-кнопки: {}]", meta.button_labels.join(" | ")));
    }
    if !meta.urls.is_empty() {
        parts.push(format!("[Ссылки/кнопки URL: {}]", meta.urls.join(" | ")));
    }
    parts.join("\n")
}

pub fn compute_effective_sensitivity(chat: &ManagedChat, is_trusted: bool, user_msg_count: u32) -> u8 {
    if is_trusted {
        return 1;
    }
    if chat.ai_newbie_strict {
        if user_msg_count < 5 {
            return 3;
        }
        if user_msg_count >= 30 {
            return 1;
        }
    }
    chat.ai_sensitivity
}

#[derive(Clone, Debug)]
pub struct PendingMuteInfo {
    pub chat_id: i64,
    pub chat_title: String,
    pub target_uid: u64,
    pub target_name: String,
    pub target_str: String,
    pub duration_secs: i64,
    pub reason: String,
    pub actor_uid: u64,
    pub moderator_str: String,
    pub log_cid: i64,
}

fn pending_mutes_map() -> &'static std::sync::Mutex<HashMap<u64, PendingMuteInfo>> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<HashMap<u64, PendingMuteInfo>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub fn store_pending_mute(info: PendingMuteInfo) -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut guard) = pending_mutes_map().lock() {
        if guard.len() > 200 {
            guard.clear();
        }
        guard.insert(id, info);
    }
    id
}

pub fn peek_pending_mute_actor(id: u64) -> Option<u64> {
    pending_mutes_map()
        .lock()
        .ok()
        .and_then(|g| g.get(&id).map(|i| i.actor_uid))
}

pub fn take_pending_mute(id: u64) -> Option<PendingMuteInfo> {
    pending_mutes_map().lock().ok().and_then(|mut g| g.remove(&id))
}

pub fn record_recent_chat_msg(chat_id: i64, msg_id: i32, user_id: u64) {
    static RECENT_CHAT_MSGS: std::sync::OnceLock<std::sync::Mutex<HashMap<i64, Vec<(i32, u64, i64)>>>> = std::sync::OnceLock::new();
    let now = chrono::Utc::now().timestamp();
    let map = RECENT_CHAT_MSGS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        let list = guard.entry(chat_id).or_default();
        list.push((msg_id, user_id, now));
        list.retain(|&(_, _, ts)| now - ts <= 1800);
        if list.len() > 400 {
            let drain_cnt = list.len() - 400;
            list.drain(0..drain_cnt);
        }
    }
}

fn recent_chat_msgs_lock() -> &'static std::sync::Mutex<HashMap<i64, Vec<(i32, u64, i64)>>> {
    static RECENT_CHAT_MSGS: std::sync::OnceLock<std::sync::Mutex<HashMap<i64, Vec<(i32, u64, i64)>>>> = std::sync::OnceLock::new();
    RECENT_CHAT_MSGS.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub fn count_recent_chat_msgs(chat_id: i64, mins: i64) -> usize {
    let now = chrono::Utc::now().timestamp();
    let cutoff = now - mins * 60;
    if let Ok(guard) = recent_chat_msgs_lock().lock() {
        guard
            .get(&chat_id)
            .map(|list| list.iter().filter(|&&(_, _, ts)| ts >= cutoff).count())
            .unwrap_or(0)
    } else {
        0
    }
}

pub fn take_rollback_targets(chat_id: i64, mins: i64) -> Vec<(i32, u64)> {
    let now = chrono::Utc::now().timestamp();
    let cutoff = now - mins * 60;
    if let Ok(mut guard) = recent_chat_msgs_lock().lock() {
        if let Some(list) = guard.get_mut(&chat_id) {
            let targets: Vec<(i32, u64)> = list
                .iter()
                .filter(|&&(_, _, ts)| ts >= cutoff)
                .map(|&(mid, uid, _)| (mid, uid))
                .collect();
            list.retain(|&(_, _, ts)| ts < cutoff);
            return targets;
        }
    }
    Vec::new()
}

/// Behavioral AI: remembers short recent messages per user (120s) and returns a stitched string
/// when >= 2 fragments are sent in quick succession (catches sliced spam ads).
pub fn record_and_stitch_user_msg(chat_id: i64, user_id: u64, text: &str) -> Option<String> {
    static USER_RECENT_MSGS: std::sync::OnceLock<std::sync::Mutex<HashMap<(i64, u64), Vec<(i64, String)>>>> = std::sync::OnceLock::new();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let map = USER_RECENT_MSGS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        let list = guard.entry((chat_id, user_id)).or_default();
        list.retain(|(ts, _)| now - *ts <= 120);
        list.push((now, trimmed.chars().take(200).collect()));
        if list.len() > 4 {
            let drain_cnt = list.len() - 4;
            list.drain(0..drain_cnt);
        }
        if list.len() >= 2 && trimmed.chars().count() < 120 {
            let joined: Vec<&str> = list.iter().map(|(_, s)| s.as_str()).collect();
            return Some(joined.join(" | "));
        }
    }
    None
}

pub fn looks_like_faq_question(text: &str) -> bool {
    let trimmed = text.trim();
    let len = trimmed.chars().count();
    if len < 4 || len > 350 || trimmed.starts_with('/') {
        return false;
    }
    let low = trimmed.to_lowercase();
    if low.starts_with("я знаю") || low.starts_with("я выдал") || low.starts_with("ну я ") {
        return false;
    }

    const TOPIC_CUES: &[&str] = &[
        "правил", "админ", "модер", "создател", "владел", "мут", "бан", "варн", "пред",
        "кик", "размут", "разбан", "жалоб", "репорт", "бот", "апекс", "команд", "музык",
        "трек", "войс", "кино", "фильм", "шоп", "магаз", "коин", "баланс", "ранг",
        "уров", "проверен", "траст", "trust", "vip", "вип", "ссылк", "канал", "faq", "справк",
    ];
    if !TOPIC_CUES.iter().any(|t| low.contains(t)) {
        return false;
    }

    if trimmed.contains('?') {
        return true;
    }
    const QUESTION_STARTERS: &[&str] = &[
        "кто ", "что ", "чем ", "чей ", "чья ", "чьё ", "где ", "как ", "куда ", "откуда ",
        "когда ", "почему ", "зачем ", "какой", "какая", "какое", "какие", "сколько",
        "можно ли", "подскаж", "скинь", "дайте", "помоги", "хелп", "help", "кто в сети", "кто онлайн",
    ];
    const SHORT_LOOKUPS: &[&str] = &[
        "правила", "админы", "модеры", "команды", "справка", "faq", "кто админ",
    ];
    QUESTION_STARTERS.iter().any(|c| low.contains(c))
        || (len <= 32 && SHORT_LOOKUPS.iter().any(|c| low.contains(c)))
}

fn format_faq_html(raw: &str) -> String {
    let escaped = html_escape(raw.trim());
    let mut out = String::with_capacity(escaped.len() + 32);
    let mut rest = escaped.as_str();
    let mut bold_open = false;
    while let Some(pos) = rest.find("**") {
        out.push_str(&rest[..pos]);
        out.push_str(if bold_open { "</b>" } else { "<b>" });
        bold_open = !bold_open;
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    if bold_open {
        out.push_str("</b>");
    }
    out
}

async fn maybe_answer_with_ai_faq(
    bot: &Bot,
    http_client: &reqwest::Client,
    cfg: &Config,
    db: &Database,
    chat: &ManagedChat,
    tg_chat_id: teloxide::types::ChatId,
    msg_id: MessageId,
    user_id: u64,
    is_bot: bool,
    cleaned_text: &str,
) {
    if is_bot || !looks_like_faq_question(cleaned_text) {
        return;
    }
    if chat.ai_faq.trim().is_empty() && chat.custom_ai_rules.trim().is_empty() {
        return;
    }

    static FAQ_COOLDOWNS: std::sync::OnceLock<std::sync::Mutex<HashMap<(i64, u64), i64>>> = std::sync::OnceLock::new();
    let now = chrono::Utc::now().timestamp();
    {
        let map = FAQ_COOLDOWNS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        if let Ok(mut guard) = map.lock() {
            if let Some(&last_ts) = guard.get(&(tg_chat_id.0, user_id)) {
                if now - last_ts < 10 {
                    return;
                }
            }
            guard.insert((tg_chat_id.0, user_id), now);
        }
    }

    let format_seen = |last_ts_opt: Option<i64>| -> String {
        match last_ts_opt {
            Some(ts) if now - ts <= 900 => "🟢 в сети / недавно в чате".to_string(),
            Some(ts) if now - ts <= 3600 => format!("🟡 был {} мин назад", ((now - ts) / 60).max(1)),
            Some(ts) if now - ts <= 86400 => format!("⚪ был {} ч назад", ((now - ts) / 3600).max(1)),
            _ => "⚫ давно не писал".to_string(),
        }
    };

    let role_users = db.get_all_role_users().await;
    let mut staff_entries: Vec<(u8, String)> = Vec::new();
    let mut seen_uids = std::collections::HashSet::new();
    for (uid, roles) in role_users {
        seen_uids.insert(uid);
        let rank = db.get_user_rank(uid).await;
        let (un, fnm) = db.get_user_display_info(uid).await;
        let name = if fnm.trim().is_empty() { format!("ID {}", uid) } else { fnm };
        let u_part = un.map(|u| format!(" (@{})", u)).unwrap_or_default();
        let badges: Vec<&str> = roles.iter().map(|r| crate::db::get_role_badge(r)).collect();
        let seen_str = format_seen(db.get_user_last_seen(uid).await);
        staff_entries.push((rank, format!("[Ур.{}] {}{} — {} ({})", rank, name, u_part, badges.join(", "), seen_str)));
    }
    staff_entries.sort_by(|a, b| b.0.cmp(&a.0));

    let mut tg_admins_lines = Vec::new();
    if let Ok(admins) = bot.get_chat_administrators(tg_chat_id).await {
        for m in admins {
            if m.user.is_bot {
                continue;
            }
            let tg_role = if m.is_owner() { "Создатель ТГ" } else { "Админ ТГ" };
            let u_part = m.user.username.as_deref().map(|u| format!(" (@{})", u)).unwrap_or_default();
            let seen_str = format_seen(db.get_user_last_seen(m.user.id.0).await);
            tg_admins_lines.push(format!("- {}{} [{}] ({})", m.user.first_name, u_part, tg_role, seen_str));
        }
    }

    let mut staff_parts = Vec::new();
    if !staff_entries.is_empty() {
        staff_parts.push(format!("Иерархия в боте:\n{}", staff_entries.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n")));
    }
    if !tg_admins_lines.is_empty() {
        staff_parts.push(format!("Живые админы Telegram в этой группе:\n{}", tg_admins_lines.join("\n")));
    }
    let sens_txt = match chat.ai_sensitivity {
        1 => "Мягкий",
        3 => "Строгий",
        _ => "Баланс",
    };
    staff_parts.push(format!("Текущий режим чата: ИИ={} (порог {}), Анти-канал={}", if chat.ai_enabled { "ВКЛ" } else { "ВЫКЛ" }, sens_txt, if chat.anti_channel { "ВКЛ" } else { "ВЫКЛ" }));
    let staff_info = staff_parts.join("\n\n");

    let ai_provider = db.get_ai_provider().await;
    let local_model = db.get_local_ai_model().await;
    if let Ok(Some(answer)) = crate::groq::answer_faq_question(
        http_client,
        &cfg.groq_api_key,
        &ai_provider,
        &local_model,
        &chat.ai_faq,
        &chat.custom_ai_rules,
        &staff_info,
        cleaned_text,
    )
    .await
    {
        log::info!("AI FAQ answered user {} in chat {}", user_id, tg_chat_id.0);
        if let Ok(sent) = bot
            .send_message_auto(
                tg_chat_id,
                format!(
                    "💡 <b>СПРАВКА APEX</b>\n\
                    ━━━━━━━━━━━━━━━\n\
                    <blockquote>{}</blockquote>\n\
                    ⏱️ <i>Автоудаление через 2.5 мин.</i>",
                    format_faq_html(&answer)
                ),
            )
            .parse_mode(ParseMode::Html)
            .reply_parameters(teloxide::types::ReplyParameters::new(msg_id))
            .await
        {
            let bot_del = bot.clone();
            let mid_del = sent.id;
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(150)).await;
                let _ = bot_del.delete_message(tg_chat_id, mid_del).await;
            });
        }
    }
}

pub fn should_bypass_ai_prefilter(
    chat: &ManagedChat,
    cleaned_text: &str,
    meta: &ExtractedMessageMeta,
    is_trusted: bool,
    user_msg_count: u32,
) -> bool {
    let trimmed = cleaned_text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let has_custom_rules = !chat.custom_ai_rules.trim().is_empty();
    let has_strict_cat = chat.ai_cat_drugs == "strict"
        || chat.ai_cat_nazism == "strict"
        || chat.ai_cat_ads == "strict"
        || chat.ai_cat_nsfw == "strict";

    if has_custom_rules || chat.ai_sensitivity == 3 || has_strict_cat {
        let low = trimmed.to_lowercase();
        let has_cue = !meta.urls.is_empty()
            || meta.has_hidden_text_link
            || meta.has_url_button
            || low.contains('@')
            || low.contains("http")
            || low.contains("t.me")
            || contains_explicit_drug_stem(&low)
            || contains_explicit_nazi_or_violence_stem(&low)
            || contains_child_safety_stem(&low);
        return trimmed.chars().count() <= 6 && !has_cue;
    }

    if chat.ai_newbie_strict && !is_trusted && user_msg_count < 5 && trimmed.chars().count() >= 15 {
        return false;
    }

    is_obviously_safe_chat_chatter(cleaned_text, meta)
}

pub fn evaluate_ai_verdict_with_chat_tuning(
    verdict: &groq::AiVerdict,
    cleaned_text: &str,
    meta: &ExtractedMessageMeta,
    is_ad_whitelisted: bool,
    is_text_whitelisted_channel: bool,
    base_sensitivity: u8,
    chat: &ManagedChat,
) -> bool {
    let reason_low = verdict.reason.to_lowercase();
    let is_ad_reason = reason_low.contains("реклам")
        || reason_low.contains("канал")
        || reason_low.contains("ссылк")
        || reason_low.contains("пиар")
        || reason_low.contains("спам")
        || reason_low.contains("магазин")
        || reason_low.contains("спонсор");

    let cat_mode = match verdict.severity.as_str() {
        "drugs" | "nazism_or_drugs" => chat.ai_cat_drugs.as_str(),
        "nazism" => chat.ai_cat_nazism.as_str(),
        "delete_only" if is_ad_reason => chat.ai_cat_ads.as_str(),
        "delete_only" => chat.ai_cat_nsfw.as_str(),
        _ => "normal",
    };

    if cat_mode == "off" {
        return false;
    }

    let text_low = cleaned_text.to_lowercase();
    let has_any_link = has_plain_url(&text_low)
        || meta.has_hidden_text_link
        || meta.has_url_button
        || !meta.urls.is_empty();

    if !chat.custom_ai_whitelist_words.is_empty()
        && !is_severe_ai_verdict(&verdict.severity)
        && !has_any_link
        && chat.custom_ai_whitelist_words.iter().any(|w| {
            let wl = w.trim().to_lowercase();
            !wl.is_empty() && text_low.contains(&wl)
        })
    {
        return false;
    }

    let tuned_sensitivity = if cat_mode == "strict" { 3 } else { base_sensitivity };
    let has_custom_rules = !chat.custom_ai_rules.trim().is_empty();
    should_apply_ai_verdict_inner(
        verdict,
        cleaned_text,
        meta,
        is_ad_whitelisted,
        is_text_whitelisted_channel,
        tuned_sensitivity,
        has_custom_rules,
        cat_mode,
    )
}

fn contains_explicit_drug_stem(lower: &str) -> bool {
    const DRUG_STEMS: &[&str] = &[
        "нарк", "шишк", "бошк", "меф", "кокс", "кокаин", "гаш", "героин",
        "амф", "фен", "метадон", "экстази", "мдма", "mdma", "лсд", "lsd",
        "марихуан", "каннаб", "конопл", "травк", "дурь", "шмаль", "химк",
        "скорост", "альфа", "pvp", "пвп", "соль", "солев", "спайс", "клад",
        "закладк", "барыг", "грамм", "трип", "доза", "наркош", "табл", "колес",
        "кристалл", "дорожк", "дунут", "вмаз",
    ];
    DRUG_STEMS.iter().any(|stem| lower.contains(stem))
}

fn contains_explicit_nazi_or_violence_stem(lower: &str) -> bool {
    const NAZI_OR_VIOLENCE_STEMS: &[&str] = &[
        "1488", "зиг хай", "зигхай", "гитлер", "свастик", "рейх", "сс ",
        "нацист", "фашист", "холокост", "геноцид", "теракт", "взорват",
        "убиват", "сжечь", "перерезат", "расстрел", "смерть ", "недочелове",
        "жид", "хач", "чурк", "ниггер", "nigga", "nigger", "heil", "hitler",
    ];
    NAZI_OR_VIOLENCE_STEMS.iter().any(|stem| lower.contains(stem))
}

/// «Дай инсту», «скинь инсту», «какой у тебя инстаграм» — обычная просьба
/// поделиться соцсетью, а не доксинг и не реклама. Не пропускаем только
/// варианты со ссылками, кнопками, @-ссылками-призывами и рекламными cues.
fn is_benign_instagram_chatter(text: &str, meta: &ExtractedMessageMeta) -> bool {
    if meta.has_hidden_text_link
        || meta.has_url_button
        || !meta.urls.is_empty()
        || !meta.button_labels.is_empty()
        || meta.via_bot_username.is_some()
    {
        return false;
    }
    let low = text.to_lowercase();
    if has_plain_url(&low)
        || low.contains("http")
        || low.contains("t.me")
        || low.contains(".com")
        || low.contains(".ru")
        || low.contains(".ua")
        || low.contains(".net")
    {
        return false;
    }
    let has_instagram_word = low
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "инст" | "инста" | "инсту" | "инсты" | "инсте" | "инстой"
                    | "инстаграм" | "инстаграма" | "инстаграме" | "instagram"
                    | "insta" | "inst" | "инстуху"
            )
        });
    if !has_instagram_word {
        return false;
    }
    const AD_CUES: &[&str] = &[
        "подпиш", "подпис", "підпиш", "підпис", "перейд", "переход", "заход", "заходь", "реклам",
        "промо", "розыгр", "розіграш", "магазин", "шоп", "куп", "прайс", "скидк",
        "знижк", "канал", "жми", "ссылк", "тиць", "аукцион", "аукціон", "лотере",
        "заработ", "заробіт",
    ];
    !AD_CUES.iter().any(|cue| low.contains(cue))
}

/// Явные признаки сексуального насилия над детьми. Нужны только для того,
/// чтобы короткие сообщения не терялись в быстром prefilter — решение всё равно
/// принимает ИИ, а затем владелец в лог-канале.
fn contains_child_safety_stem(lower: &str) -> bool {
    const DIRECT: &[&str] = &[
        "педофил", "педо ", "малолет", "несовершеннолет",
        "child porn", "csam", "лоликон",
    ];
    if DIRECT.iter().any(|stem| lower.contains(stem)) {
        return true;
    }
    let child = ["дет", "ребен", "ребён", "школьниц"]
        .iter()
        .any(|stem| lower.contains(stem));
    let sexual = [
        "секс", "порн", "интим", "трах", "голый", "голая", "голые", "раздев",
        "обнаж", "пристан", "ласк", "изнасил",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    child && sexual
}

fn has_phone_like_number(text: &str) -> bool {
    let mut digits = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
            if digits >= 9 {
                return true;
            }
        } else if !matches!(ch, ' ' | '-' | '+' | '(' | ')' | '.' | '/') {
            digits = 0;
        }
    }
    false
}

fn has_email_like(text: &str) -> bool {
    text.split_whitespace().any(|token| {
        let token = token.trim_matches(|c: char| {
            !c.is_alphanumeric() && c != '@' && c != '.' && c != '_' && c != '-' && c != '+'
        });
        let mut parts = token.split('@');
        let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
    })
}

/// Для отдельного csam-подтверждения нужен строгий признак: ребёнок +
/// сексуальный/насильственный контекст. Слово «педофил» само по себе — нет.
fn contains_explicit_csam_evidence(lower: &str) -> bool {
    let child = [
        "ребен", "ребён", "дет", "несовершеннолет", "малолет", "школьн", "подрост",
        "младен", "child", "kid", "minor", "teen",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    let sexual = [
        "секс", "порн", "нюдс", "изнасил", "совращ", "разврат", "домогат",
        "сексуальн", "эротик", "rape", "molest", "sex", "porn", "nude", "csam",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    child && sexual
}

/// Явный 18+ контент/предложение, а не просто слова «секс»/«порно»/«голая».
fn contains_explicit_nsfw_evidence(lower: &str) -> bool {
    const HARD: &[&str] = &[
        "нюдс", "nudes", "эротик", "erotic", "интим-фото", "интим фото", "интимные фото",
        "обнажён", "обнажен", "генитал", "эскорт", "escort", "вебкам", "webcam",
        "стриптиз", "strip", "onlyfans", "секс-видео", "секс видео", "секс-услуг",
        "секс услуги", "секс-чат", "секс чат", "секс-бот", "секс бот", "xxx",
        "ххх", "порнух", "порносайт", "порно-сайт", "интим-услуг", "интим услуги",
        "расчлен", "шок-контент", "самоубийств", "суицид", "изнасил",
    ];
    if HARD.iter().any(|stem| lower.contains(stem)) {
        return true;
    }
    let sexual_word = [
        "порн", "секс", "сиськ", "член", "пизд", "вагин", "голый", "голая",
        "голые", "голую", "минет", "оргазм", "мастурб", "трах", "18+", "интим",
        "эрот", "переспать",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    let action = [
        "скинь", "дай", "покажи", "пришли", "кинь", "хочешь", "посмотреть", "видео",
        "фото", "услуг", "предлага", "продам", "куплю", "ищу", "закажи", "найди",
        "контент", "сайт", "канал", "бот", "ссылк", "смотреть", "видос", "ролик",
        "стрим", "займемся", "займёмся", "продаю", "сниму",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    sexual_word && action
}

/// Доксинг и явные запросы адреса/телефона/документов. «Дай инсту» и слово
/// «адрес» без запроса личных данных сюда не попадают.
fn contains_doxing_evidence(lower: &str) -> bool {
    if has_phone_like_number(lower) || has_email_like(lower) {
        return true;
    }
    let has_street = [
        "ул.", "улица", "улицу", "проспект", "переулок", "бульвар", "шоссе", "проезд",
        "квартира", "кв.", "подъезд", "дом ",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    let has_digit = lower.chars().any(|c| c.is_ascii_digit());
    if has_street && has_digit {
        return true;
    }
    const MARKERS: &[&str] = &[
        "домашний адрес", "домашнего адреса", "адрес проживания", "адрес прописки",
        "паспортные данные", "номер паспорта", "фото паспорта",
        "инн", "снилс", "номер телефона", "номер карты", "банковской карты",
        "банковская карта", "дата рождения", "дата рожд", "геолокац", "госномер",
        "номер машины", "где ты жив", "где он жив", "где она жив", "где они жив",
        "его адрес", "её адрес", "ее адрес", "его номер", "её номер", "ее номер",
        "скинь адрес", "дай адрес", "покажи адрес", "пробей адрес", "пробей номер",
        "скинь паспорт", "покажи паспорт", "дай паспорт", "его телефон",
        "её телефон", "ее телефон", "телефон его", "телефон её", "телефон ее",
        "скинь телефон", "дай телефон", "покажи телефон", "живу по адресу",
        "проживает по адресу", "скинь личные данные", "дай личные данные",
        "его паспорт", "её паспорт", "ее паспорт",
        "живет по", "живёт по", "живет на", "живёт на", "проживает по",
        "проживает на", "адрес:", "адрес -", "адрес —", "прописка", "прописку",
        "номер квартиры", "номер авто", "номер тачки", "гос номер", "фио",
        "дата рождения",
    ];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Явное сексистское унижение/обобщение. Просто «женщина», «мужчина»
/// или «ты сексист» — не доказательство.
fn contains_sexism_evidence(lower: &str) -> bool {
    const PHRASES: &[&str] = &[
        "все бабы", "все женщины", "все девушки", "все мужики", "все мужчины",
        "место женщины на кухне", "место бабы на кухне", "место девушки на кухне",
        "тупая баба", "тупые бабы", "тупой мужик", "тупые мужики", "тупая женщина",
        "тупые женщины", "женщина не человек", "баба не человек", "женщины глуп",
        "мужики козлы", "мужики придурки", "слабый пол", "женщина должна молчать",
        "женщина должна сидеть дома", "женщины должны рожать", "бабы дуры",
        "бабы тупые", "women belong in the kitchen", "all women are stupid",
        "all men are", "women are inferior",
        "место бабы", "место женщины", "место девушки", "женщины должны",
        "бабы должны", "мужики должны", "мужчины должны", "бабы глуп",
        "женщины туп", "все девушки", "все бабы", "женщины место", "бабам место",
    ];
    if PHRASES.iter().any(|phrase| lower.contains(phrase)) {
        return true;
    }
    let has_gender = [
        "женщин", "девуш", "баб", "мужик", "мужчин", "девчат",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    let has_degrading = [
        "дур", "туп", "глуп", "козл", "придурк", "хуже", "низш", "не человек",
        "молч", "кухн", "рож", "подчиня", "место", "должн", "обяз", "обслуж",
        "слаб", "прислуж", "второсорт", "тварь", "мраз", "шлюх", "ненавиж", "униж",
    ]
    .iter()
    .any(|stem| lower.contains(stem));
    let has_generalization = ["все ", "вся ", "кажд", "должн", "должен", "должна", "должны", "обяз", "не человек", "место"]
        .iter()
        .any(|stem| lower.contains(stem));
    has_gender && has_degrading && has_generalization
}

/// Fast deterministic pre-filter: skips AI completely on clearly harmless casual chatter (< 90 chars)
/// with zero links, mentions, promo cues, drug stems, or violence/nazi stems.
pub fn is_obviously_safe_chat_chatter(text: &str, meta: &ExtractedMessageMeta) -> bool {
    if meta.has_hidden_text_link
        || meta.has_url_button
        || !meta.urls.is_empty()
        || !meta.button_labels.is_empty()
        || meta.via_bot_username.is_some()
    {
        return false;
    }

    let trimmed = text.trim();
    let char_count = trimmed.chars().count();
    if char_count == 0 || char_count >= 90 {
        return false;
    }

    let low = trimmed.to_lowercase();
    if low.contains("http")
        || low.contains("t.me")
        || low.contains(".com")
        || low.contains(".ru")
        || low.contains(".ua")
        || low.contains(".net")
        || low.contains('@')
        || contains_explicit_drug_stem(&low)
        || contains_explicit_nazi_or_violence_stem(&low)
        || contains_child_safety_stem(&low)
        || crate::groq::has_moderation_risk_cue(&low)
    {
        return false;
    }

    const TRIGGER_CUES: &[&str] = &[
        "продам", "куплю", "купить", "покуп", "заказ", "прайс", "доставк",
        "казино", "ставк", "депозит", "крипт", "сигнал", "заработ", "работа",
        "ваканс", "канал", "подпиш", "підпиш", "розыгрыш", "розіграш", "бот",
        "порно", "интим", "нюдс", "слив", "деанон", "адрес", "паспорт", "карт",
        "телефон", "суицид", "педо", "расчлен", "шок", "скам", "фишинг",
    ];
    !TRIGGER_CUES.iter().any(|k| low.contains(k))
}

fn should_apply_ai_verdict(
    verdict: &groq::AiVerdict,
    cleaned_text: &str,
    meta: &ExtractedMessageMeta,
    is_ad_whitelisted: bool,
    is_text_whitelisted_channel: bool,
    sensitivity: u8,
) -> bool {
    should_apply_ai_verdict_inner(
        verdict,
        cleaned_text,
        meta,
        is_ad_whitelisted,
        is_text_whitelisted_channel,
        sensitivity,
        false,
        "normal",
    )
}

fn should_apply_ai_verdict_inner(
    verdict: &groq::AiVerdict,
    cleaned_text: &str,
    meta: &ExtractedMessageMeta,
    is_ad_whitelisted: bool,
    is_text_whitelisted_channel: bool,
    sensitivity: u8,
    has_custom_rules: bool,
    cat_mode: &str,
) -> bool {
    let min_conf = groq::category_threshold(&verdict.severity, sensitivity);
    let text_low = cleaned_text.to_lowercase();
    // Для csam порог ниже: это не автоматическая санкция, а сигнал владельцу
    // на подтверждение в лог-канале. Ложный сигнал безопасен и отклоняется.
    if verdict.severity == "csam" {
        return verdict.violation
            && verdict.confidence >= 0.55
            && contains_explicit_csam_evidence(&text_low);
    }
    if !verdict.violation || verdict.confidence < min_conf {
        return false;
    }

    let combined_low = format!("{} {}", text_low, meta.button_labels.join(" ").to_lowercase());
    let reason_low = verdict.reason.to_lowercase();
    let is_strict_cat = cat_mode == "strict";

    // Не позволяем ИИ применять санкции по «простым словам»: для мягких
    // категорий нужен явный признак в самом сообщении, а не только ярлык модели.
    if verdict.severity == "delete_only" {
        let is_dox_reason = [
            "докс", "деанон", "личные данны", "персональные данны", "адрес",
            "телефон", "паспорт", "прописк", "номер карт",
        ]
        .iter()
        .any(|stem| reason_low.contains(stem));
        let is_sexism_reason = reason_low.contains("сексизм")
            || reason_low.contains("сексист")
            || reason_low.contains("гендерн")
            || (reason_low.contains("женщин")
                && ["униж", "оскорб", "обобщ", "ненавист", "неполноцен"]
                    .iter()
                    .any(|stem| reason_low.contains(stem)));
        let is_nsfw_reason = [
            "18+", "порн", "интим", "нюдс", "эротик", "секс", "обнаж",
            "непристойн", "суицид", "самоуб", "расчлен",
        ]
        .iter()
        .any(|stem| reason_low.contains(stem));

        let claims_specific_violation = is_dox_reason || is_sexism_reason || is_nsfw_reason;
        if claims_specific_violation {
            let has_supporting_evidence = (is_dox_reason
                && contains_doxing_evidence(&combined_low))
                || (is_sexism_reason && contains_sexism_evidence(&text_low))
                || (is_nsfw_reason && contains_explicit_nsfw_evidence(&text_low));
            if !has_supporting_evidence {
                return false;
            }
        }
    }

    // Prevent AI hallucinating coded drug meanings on everyday slang like "могу чёт кинуть"
    // In strict category mode with high confidence (>= 0.78), allow veiled drug talk to be caught.
    if matches!(verdict.severity.as_str(), "drugs" | "nazism_or_drugs")
        && !contains_explicit_drug_stem(&text_low)
        && !(is_strict_cat && verdict.confidence >= 0.78)
    {
        return false;
    }

    // Prevent AI flagging peaceful nationality mentions like "С еврейкой" as nazism/extremism
    if verdict.severity == "nazism"
        && !contains_explicit_nazi_or_violence_stem(&text_low)
        && !(is_strict_cat && verdict.confidence >= 0.78)
    {
        return false;
    }

    let has_any_link = has_plain_url(&combined_low)
        || meta.has_hidden_text_link
        || meta.has_url_button
        || !meta.urls.is_empty();

    // «Дай инсту» и подобные просьбы — обычное общение, не реклама и не доксинг.
    if !is_severe_ai_verdict(&verdict.severity)
        && !has_any_link
        && is_benign_instagram_chatter(cleaned_text, meta)
    {
        return false;
    }

    // Never allow AI to hallucinate 18+/NSFW on tiny harmless words like "все", "ок", "да"
    if !has_any_link
        && !combined_low.contains('@')
        && text_low.chars().count() <= 12
        && !contains_explicit_drug_stem(&text_low)
        && !contains_explicit_nazi_or_violence_stem(&text_low)
        && !["порн", "интим", "нюдс", "эротик", "расчлен", "педо", "суицид", "18+"].iter().any(|k| text_low.contains(k))
        && (reason_low.contains("18+") || reason_low.contains("секс") || reason_low.contains("порн") || reason_low.contains("непристойн"))
    {
        return false;
    }

    // Prevent AI from policing chat profanity, banter, or comedic threats ("найду и обхаркаю")
    // UNLESS the admin explicitly configured custom chat AI rules!
    if verdict.severity == "delete_only" && !has_any_link && !has_custom_rules {
        let is_tone_or_banter_policing = [
            "угроз", "запуг", "оскорб", "мат", "нецензур", "бран",
            "груб", "токсич", "агресс", "хам", "неуваж", "конфликт", "униж",
        ]
        .iter()
        .any(|k| reason_low.contains(k));

        let is_real_prohibited_harm = [
            "докс", "деанон", "адрес", "паспорт", "карт", "телефон", "слив",
            "порн", "интим", "обнаж", "эротик", "расчлен", "шок", "теракт",
            "суицид", "самоуб", "педо", "сексизм", "сексист", "гендерн",
            "рекл", "спам", "скам", "фишинг",
            "магазин", "канал", "ссыл",
        ]
        .iter()
        .any(|k| reason_low.contains(k));

        if is_tone_or_banter_policing && !is_real_prohibited_harm {
            return false;
        }
    }

    let is_ad_issue = reason_low.contains("реклам")
        || reason_low.contains("канал")
        || reason_low.contains("ссылк")
        || reason_low.contains("пиар")
        || reason_low.contains("спам")
        || reason_low.contains("магазин")
        || reason_low.contains("спонсор");

    let is_whitelisted_ad = is_ad_whitelisted || (is_text_whitelisted_channel && is_ad_issue);
    if is_whitelisted_ad {
        return false;
    }

    // Secondary guard against AI false positives on advertising/spam when zero links or RU/UA promo cues exist
    let is_false_positive_ad = is_ad_issue && !has_custom_rules && !is_strict_cat && !{
        has_any_link
            || combined_low.contains('@')
            || [
                "подпиш", "подпис", "підпиш", "підпис", "заработ", "заробіт", "крипт", "сигнал",
                "скидк", "знижк", "продам", "покупай", "магазин", "мерч",
                "розіграш", "розыгрыш", "аукціон", "аукцион", "лотере",
                "ціни", "цены", "перейти", "тиць", "канал", "грн",
            ]
            .iter()
            .any(|k| combined_low.contains(k))
    };

    !is_false_positive_ad
}

pub fn render_trusted_users_text(users: &[(u64, Option<String>, Option<String>)]) -> String {
    let mut list = String::new();
    if users.is_empty() {
        list.push_str("<i>📭 Список пуст. Добавить: <code>/trust @username</code> или ответом на сообщение.</i>");
    } else {
        for (idx, (uid, un, fnm)) in users.iter().enumerate() {
            let name = fnm.as_deref().unwrap_or("Участник");
            let u_str = un.as_deref().map(|u| format!("@{}", u)).unwrap_or_else(|| "—".to_string());
            list.push_str(&format!("{}. 🟢 <b>{}</b> · <code>{}</code> · {}\n", idx + 1, html_escape(name), uid, u_str));
        }
    }
    format!(
        "🟢 <b>APEX · ДОВЕРЕННЫЕ УЧАСТНИКИ</b>\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>✅ Мягкий порог контекстного ИИ и разрешение на безвредные ссылки (YouTube, TikTok, Twitch, Steam, Spotify).\n\
        🚫 Наркотики, нацизм, докс и коммерческий спам блокируются для всех.</blockquote>\n\
        <blockquote>📋 <b>В списке (<code>{}</code>):</b>\n\
        {}</blockquote>",
        users.len(),
        list.trim_end()
    )
}

pub fn is_benign_external_link_only(text: &str, meta: &ExtractedMessageMeta) -> bool {
    if detect_commercial_ad(text, meta, false).is_some() {
        return false;
    }
    const SAFE_HOSTS: &[&str] = &[
        "youtube.com", "youtu.be", "twitch.tv", "store.steampowered.com",
        "steamcommunity.com", "open.spotify.com", "spotify.com", "tiktok.com",
        "vm.tiktok.com", "instagram.com", "github.com", "wikipedia.org",
        "reddit.com", "music.yandex.", "soundcloud.com", "kinopoisk.ru", "imdb.com",
    ];

    if !meta.urls.is_empty() {
        return meta
            .urls
            .iter()
            .all(|u| {
                let low = u.to_lowercase();
                SAFE_HOSTS.iter().any(|h| low.contains(h))
            });
    }

    let low = text.to_lowercase();
    SAFE_HOSTS.iter().any(|h| low.contains(h)) && !low.contains("t.me/")
}

pub async fn resolve_channel_meta(
    bot: &Bot,
    http_client: &reqwest::Client,
    id_opt: Option<i64>,
    username_opt: Option<&str>,
) -> (Option<i64>, Option<String>, Option<String>) {
    // 1. Bot API getChat lookup
    if let Some(cid) = id_opt {
        if let Ok(chat) = bot.get_chat(ChatId(cid)).await {
            let title = chat.title().map(|s| s.to_string()).or_else(|| chat.username().map(|u| format!("@{}", u)));
            return (Some(chat.id.0), chat.username().map(|s| s.to_string()), title);
        }
    }
    if let Some(un) = username_opt {
        let target = format!("@{}", un.trim_start_matches('@'));
        if let Ok(chat) = bot.get_chat(teloxide::types::Recipient::ChannelUsername(target)).await {
            let title = chat.title().map(|s| s.to_string()).or_else(|| chat.username().map(|u| format!("@{}", u)));
            return (Some(chat.id.0), chat.username().map(|s| s.to_string()), title);
        }
    }

    // 2. Telethon Userbot fallback on port 5005
    let query = id_opt
        .map(|i| i.to_string())
        .or_else(|| username_opt.map(|u| u.trim_start_matches('@').to_string()));
    if let Some(q) = query {
        if let Ok(resp) = crate::config::get_voice(&http_client, &format!("/resolve_channel?q={}", q)).timeout(Duration::from_secs(4)).send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    if let Some(ch) = val.get("channel") {
                        let rid = ch.get("id").and_then(|v| v.as_i64()).or(id_opt);
                        let run = ch.get("username").and_then(|v| v.as_str()).map(|s| s.to_string());
                        let rtitle = ch.get("title").and_then(|v| v.as_str()).map(|s| s.to_string());
                        return (rid, run.or_else(|| username_opt.map(|s| s.to_string())), rtitle);
                    }
                }
            }
        }
    }

    (id_opt, username_opt.map(|s| s.to_string()), None)
}

pub async fn add_channel_with_resolution(
    bot: &Bot,
    db: &Database,
    http_client: &reqwest::Client,
    raw_input: &str,
) -> String {
    let saved_title = db.add_channel_whitelist_entry(raw_input).await;
    let channels = db.get_whitelisted_channels_list().await;
    let is_placeholder = saved_title.starts_with("Канал ") || saved_title.starts_with('@');
    if is_placeholder {
        if let Some(entry) = channels.iter().find(|e| e.title == saved_title) {
            let (rid, run, rtitle) = resolve_channel_meta(bot, http_client, entry.id, entry.username.as_deref()).await;
            if let Some(cid) = rid {
                db.sync_whitelisted_channel_meta(cid, run.as_deref(), rtitle.as_deref()).await;
                if let Some(t) = rtitle {
                    return t;
                }
            }
        }
    }
    saved_title
}

pub async fn sync_all_whitelisted_channels(bot: &Bot, db: &Database, http_client: &reqwest::Client) {
    let channels = db.get_whitelisted_channels_list().await;
    let managed = db.get_all_chats().await;
    for ch in channels {
        let needs_sync = ch.title.trim().is_empty()
            || ch.title.starts_with("Канал ")
            || ch.title.starts_with('@')
            || ch.username.is_none();
        if !needs_sync {
            continue;
        }
        // First check known managed chats
        if let Some(eid) = ch.id {
            if let Some(m) = managed.iter().find(|c| c.id == eid) {
                db.sync_whitelisted_channel_meta(eid, None, Some(&m.title)).await;
                continue;
            }
        }
        let (rid, run, rtitle) = resolve_channel_meta(bot, http_client, ch.id, ch.username.as_deref()).await;
        if let Some(cid) = rid.or(ch.id) {
            db.sync_whitelisted_channel_meta(cid, run.as_deref(), rtitle.as_deref()).await;
        }
    }
}

pub fn render_announce_target_picker(
    is_timed: bool,
    origin_chat_id: i64,
    chats: &[ManagedChat],
    selected: &HashSet<i64>,
) -> (String, InlineKeyboardMarkup) {
    let mode_flag = if is_timed { "1" } else { "0" };
    let header = if is_timed {
        "⏳ <b>APEX · ТАЙМЕРНЫЙ АНОНС ПО ГРУППАМ</b>"
    } else {
        "📢 <b>APEX · ОБЪЯВЛЕНИЕ В ВЫБРАННЫЕ ГРУППЫ</b>"
    };

    let mut list_lines = String::new();
    let mut rows = Vec::new();
    for ch in chats.iter().take(12) {
        let on = selected.contains(&ch.id);
        let mark = if on { "🟢" } else { "⚫" };
        list_lines.push_str(&format!(
            "{} <b>{}</b> · <code>{}</code>\n",
            mark,
            html_escape(&ch.title),
            ch.id
        ));
        let short_t = if ch.title.chars().count() > 22 {
            format!("{}…", ch.title.chars().take(21).collect::<String>())
        } else {
            ch.title.clone()
        };
        rows.push(vec![InlineKeyboardButton::callback(
            format!("{} {}", mark, short_t),
            format!("ann_t_{}_{}_{}", mode_flag, origin_chat_id, ch.id),
        )]);
    }

    rows.push(vec![
        InlineKeyboardButton::callback("🌐 Выбрать все", format!("ann_all_{}_{}", mode_flag, origin_chat_id)),
        InlineKeyboardButton::callback("🎯 Только текущая", format!("ann_one_{}_{}", mode_flag, origin_chat_id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback(
            format!("✍️ Ввести текст ({})", selected.len()),
            format!("ann_go_{}_{}", mode_flag, origin_chat_id),
        ),
        InlineKeyboardButton::callback("✖ Отмена", format!("ann_cancel_{}", origin_chat_id)),
    ]);

    let text = format!(
        "{}\n\
        ━━━━━━━━━━━━━━━\n\
        <blockquote>🎯 <b>Выберите группы для публикации</b> (выбрано: <b>{}</b>):\n\
        {}</blockquote>\n\
        👇 <i>Отметьте нужные группы и нажмите «✍️ Ввести текст»:</i>",
        header,
        selected.len(),
        if list_lines.is_empty() {
            "<i>Чаты не найдены</i>".to_string()
        } else {
            list_lines.trim_end().to_string()
        }
    );

    (text, InlineKeyboardMarkup::new(rows))
}

pub async fn publish_multi_chat_announcement(
    bot: &Bot,
    db: &Database,
    chat_ids: &[i64],
    raw_text: &str,
    duration_secs: Option<i64>,
) -> (usize, usize) {
    let total = chat_ids.len();
    let mut sent_ok = 0usize;
    let body = if let Some(dur) = duration_secs {
        let mins = dur / 60;
        let dur_label = if dur >= 86400 {
            format!("{} дн.", dur / 86400)
        } else if dur >= 3600 {
            format!("{} ч.", dur / 3600)
        } else {
            format!("{} мин.", mins.max(1))
        };
        format!(
            "📢 <b>[ВАЖНОЕ ОБЪЯВЛЕНИЕ]</b>\n\
            ━━━━━━━━━━━━━━━\n\
            {}\n\n\
            ⏱️ <i>Закреплено на {} (исчезнет автоматически)</i>",
            html_escape(raw_text),
            dur_label
        )
    } else {
        format!(
            "📢 <b>[ОБЪЯВЛЕНИЕ АДМИНИСТРАЦИИ]</b>\n\
            ━━━━━━━━━━━━━━━\n\
            {}\n\n\
            <i>— Администрация сети Апекс</i>",
            html_escape(raw_text)
        )
    };

    for &cid in chat_ids {
        if let Ok(sent) = bot.send_message_auto(ChatId(cid), &body).parse_mode(ParseMode::Html).await {
            sent_ok += 1;
            if let Some(dur) = duration_secs {
                crate::auto_delete::pin_and_protect(&bot, &db, ChatId(cid), sent.id).await;
                db.add_timed_announcement(cid, sent.id.0, dur).await;
            }
        }
    }
    (sent_ok, total)
}

pub async fn apply_snow_reaction(http_client: &reqwest::Client, token: &str, chat_id: i64, message_id: i32) {
    // 1. Try via Telethon Assistant Userbot
    let payload = serde_json::json!({
        "chat_id": chat_id,
        "message_id": message_id,
        "emoji": "🥶"
    });
    let _ = crate::config::post_voice(&http_client, "/reaction").json(&payload).send().await;

    // 2. Try via Telegram Bot API setMessageReaction
    let bot_api_url = format!("https://api.telegram.org/bot{}/setMessageReaction", token);
    let bot_payload = serde_json::json!({
        "chat_id": chat_id,
        "message_id": message_id,
        "reaction": [{"type": "emoji", "emoji": "🥶"}]
    });
    let _ = http_client.post(&bot_api_url).json(&bot_payload).send().await;
}

pub fn is_insult_to_bot(text: &str) -> bool {
    let lower = text.to_lowercase();
    let words = [
        "сын шлюхи", "сынище", "шлюх", "шлюха", "хуесос", "уебок", "уебище", "пидор", "пидарас", "пидорас",
        "еблан", "долбоеб", "долбаеб", "чмо", "гондон", "гандон", "мразь", "тварь", "соси", "отсоси",
        "соси хуй", "пошел нахуй", "иди нахуй", "пошла нахуй", "завали ебало", "закрой рот", "закрой пасть",
        "лох", "даун", "аутист", "бездарь", "петух", "шалава", "блядина", "падаль", "хуйло", "выродок", "гнида", "псина"
    ];
    words.iter().any(|&w| lower.contains(w))
}

pub fn get_random_bot_defense_roast() -> &'static str {
    let roasts = [
        "рот будешь открывать у стоматолога, клоун 💀",
        "слишком много смелости для биомусора за экраном. Иди уроки учи 🤡",
        "ты меня со своим отчимом перепутал? Тот тоже вовремя не высунул, вот ты и получился 😂",
        "поплачь об этом, бедолага. Тебя собирали по ошибке 💀",
        "Апекс твою маму в кино водил, так что веди себя прилично с отчимом 🤫",
        "у тебя мозгов меньше, чем у комнатного тапочка 🤡",
        "закрой пасть и не позорься на весь чат, обиженка 🗑️",
        "сказал чел с развитием комнатного тапочка. В реале бы мне в ножки кланялся 💀",
        "твое мнение очень важно для меня (нет, иди нахуй) 🖕",
        "смелый такой только потому, что клавиатура от леща спасает? 😂",
    ];
    use rand::seq::SliceRandom;
    let mut rng = rand::thread_rng();
    roasts.choose(&mut rng).copied().unwrap_or("поплачь об этом, клоун 🤡")
}

pub async fn handle_sfx_command(
    bot: &Bot,
    msg: &Message,
    http_client: &reqwest::Client,
    chat_id: i64,
    name: &str,
) -> ResponseResult<()> {
    let clean_name = name.trim().to_lowercase();
    if clean_name.is_empty() {
        let help = "🔊 <b>[ЗВУКОВЫЕ МЕМЫ В ВОЙС-ЧАТ]</b>\n\n\
            Использование: <code>/sfx [звук]</code> или <code>апекс сфх [звук]</code>\n\n\
            🎵 <b>Доступные звуки:</b>\n\
            • <code>bruh</code> — эпичный брух 🗿\n\
            • <code>badumtss</code> — барабанная дробь для шуток 🥁\n\
            • <code>airhorn</code> — рэперский клаксон 📢\n\
            • <code>fart</code> — басовый пердёж 💨\n\
            • <code>crickets</code> — сверчки в неловкой тишине 🦗\n\
            • <code>respect</code> — миссия выполнена (GTA San Andreas) 🎖️\n\
            • <code>sad</code> — грустная скрипка 🎻";
        let _ = bot.send_message_auto(msg.chat.id, help).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let payload = serde_json::json!({
        "chat_id": chat_id,
        "name": clean_name
    });

    let resp = crate::config::post_voice(&http_client, "/sfx")
        .json(&payload)
        .send()
        .await;

    match resp {
        Ok(r) => {
            if r.status().is_success() {
                if let Ok(sent) = bot.send_message_auto(msg.chat.id, format!("🔊 <b>Мем запущен в войс:</b> <code>{}</code> 🎶", clean_name)).parse_mode(ParseMode::Html).await {
                    let bot_c = bot.clone();
                    let cid = msg.chat.id;
                    let mid = sent.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = bot_c.delete_message(cid, mid).await;
                    });
                }
            } else {
                let err_msg = if let Ok(j) = r.json::<serde_json::Value>().await {
                    j.get("message").and_then(|v| v.as_str()).unwrap_or("Звук не найден").to_string()
                } else {
                    "Ошибка воспроизведения звука".to_string()
                };
                let _ = bot.send_message_auto(msg.chat.id, format!("⚠️ <b>[SFX]</b> {}", err_msg)).parse_mode(ParseMode::Html).await;
            }
        }
        Err(e) => {
            let _ = bot.send_message_auto(msg.chat.id, format!("⚠️ Голосовой ассистент недоступен: {}", e)).await;
        }
    }
    Ok(())
}

pub async fn handle_votemute_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
    chat_id: i64,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let mut resolved_tid = target_id;
    let mut resolved_tname = target_username.clone();

    if resolved_tid.is_none() && resolved_tname.is_none() {
        if let Some(reply) = msg.reply_to_message() {
            if let Some(u) = reply.from.as_ref() {
                resolved_tid = Some(u.id.0);
                resolved_tname = Some(u.first_name.clone());
            }
        }
    }

    if let (None, Some(uname)) = (resolved_tid, &resolved_tname) {
        let clean = uname.trim_start_matches('@').to_lowercase();
        resolved_tid = db.get_user_id_by_username(&clean).await;
    }

    if resolved_tid.is_none() {
        if let Some(uname) = resolved_tname.clone() {
            let clean = uname.trim_start_matches('@').to_string();
            let client = reqwest::Client::new();
            if let Ok(res) = crate::config::get_voice(&client, &format!("/resolve_user?username={}", clean)).send().await {
                if res.status().is_success() {
                    if let Ok(json) = res.json::<serde_json::Value>().await {
                        if let Some(uid) = json["user_id"].as_u64() {
                            resolved_tid = Some(uid);
                            if let Some(fname) = json["first_name"].as_str() {
                                resolved_tname = Some(fname.to_string());
                            }
                            let _ = db.record_user(uid, Some(&clean)).await;
                        }
                    }
                }
            }
        }
    }

    let tid = match resolved_tid {
        Some(id) => id,
        None => {
            let _ = bot.send_message_auto(
                msg.chat.id,
                "🗳️ <b>[ГОЛОСОВАНИЕ ЗА МУТ]</b>\n\n\
                Укажите нарушителя:\n\
                • Ответом на его сообщение: <code>/votemute</code> (или <code>апекс голосование</code>)\n\
                • Или через юзернейм/ID: <code>/votemute @username</code> (или <code>апекс голосование @username</code>)\n\n\
                ⚖️ <i>Для выдачи мута на 30 минут требуется 10 голосов «ЗА».</i>"
            ).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    if tid == from_user.id.0 {
        let _ = bot.send_message_auto(msg.chat.id, "😅 Нельзя начать голосование за мут самого себя!").await;
        return Ok(());
    }

    if tid == bot.get_me().await.map(|m| m.id.0).unwrap_or(0) {
        let _ = bot.send_message_auto(msg.chat.id, "🤖 Меня замутить голосованием не получится, я тут слежу за порядком!").await;
        return Ok(());
    }

    let tname = resolved_tname.unwrap_or_else(|| format!("ID {}", tid));
    let tlink = format!("<a href=\"tg://user?id={}\">{}</a>", tid, html_escape(&tname));

    let text = format!(
        "🗳️ <b>[НАРОДНОЕ ГОЛОСОВАНИЕ ЗА МУТ]</b>\n\n\
        Участники чата решают судьбу:\n\
        👤 <b>Нарушитель:</b> {}\n\
        ⏳ <b>Наказание:</b> Мут на 30 минут\n\
        ⚖️ <b>Необходимо:</b> 10 голосов «ЗА»\n\n\
        📊 <b>Текущие голоса:</b>\n\
        • 👍 За мут: <b>1 / 10</b>\n\
        • 👎 Против: <b>0</b>",
        tlink
    );

    let kb = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("👍 За мут (1/10)", format!("vm_for_{}_{}", tid, chat_id)),
        InlineKeyboardButton::callback("👎 Против (0)", format!("vm_against_{}_{}", tid, chat_id)),
    ]]);

    if let Ok(sent) = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(kb).await {
        db.init_votemute(chat_id, tid, &tname, from_user.id.0, sent.id.0).await;
    }

    Ok(())
}

pub async fn handle_quote_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
    chat_id: i64,
) -> ResponseResult<()> {
    if let Some(reply) = msg.reply_to_message() {
        let author = reply.from.as_ref();
        let author_name = author.map(|u| u.first_name.clone()).unwrap_or_else(|| "Аноним".to_string());
        let author_id = author.map(|u| u.id.0).unwrap_or(0);
        let quote_text = reply.text().or_else(|| reply.caption()).unwrap_or("").trim().to_string();

        if quote_text.is_empty() {
            let _ = bot.send_message_auto(msg.chat.id, "⚠️ Можно цитировать только сообщения с текстом!").await;
            return Ok(());
        }

        let saved_by = format_user(from_user);
        let id = db.add_quote(chat_id, quote_text.clone(), author_name.clone(), author_id, saved_by).await;

        let resp = format!(
            "📜 <b>[ЗОЛОТОЙ ФОНД ЦИТАТ #{}]</b>\n\n\
            «{}»\n\
            — <b>{}</b>\n\n\
            <i>Цитата увековечена в архиве группы! 🏛️\nПосмотреть случайную: <code>/база</code></i>",
            id,
            html_escape(&quote_text),
            html_escape(&author_name)
        );
        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).await;
    } else {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "ℹ️ Ответьте на чьё-то смешное или эпичное сообщение командой <code>/q</code> или <code>апекс цитата</code>, чтобы сохранить его!"
        ).parse_mode(ParseMode::Html).await;
    }
    Ok(())
}

pub async fn handle_random_quote_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    chat_id: i64,
) -> ResponseResult<()> {
    if let Some(q) = db.get_random_quote(chat_id).await {
        let resp = format!(
            "🏛️ <b>[ЦИТАТА ИЗ ЗОЛОТОГО ФОНДА #{}]</b>\n\n\
            «{}»\n\
            — <b>{}</b>\n\n\
            <i>(Увековечил: {})</i>",
            q.id,
            html_escape(&q.text),
            html_escape(&q.author_name),
            q.saved_by
        );
        let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).await;
    } else {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "📜 В золотом фонде группы пока пусто! Ответьте на чьё-то сообщение командой <code>/q</code>, чтобы увековечить первую цитату."
        ).parse_mode(ParseMode::Html).await;
    }
    Ok(())
}

pub async fn handle_bonus_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
) -> ResponseResult<()> {
    match db.claim_daily_bonus(from_user.id.0).await {
        Ok(new_bal) => {
            let resp = format!(
                "🎁 <b>[ЕЖЕДНЕВНЫЙ БОНУС ПОЛУЧЕН!]</b>\n\n\
                Вам начислено <b>+100 🪙 Апекс-коинов</b>!\n\
                💰 Ваш баланс: <b>{} 🪙</b>\n\n\
                <i>Заходите снова завтра за новой порцией монет! ✨</i>",
                new_bal
            );
            let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).await;
        }
        Err(rem) => {
            let h = rem / 3600;
            let m = (rem % 3600) / 60;
            let resp = format!(
                "⏳ <b>Вы уже забирали бонус сегодня!</b>\n\n\
                Следующая награда будет доступна через: <b>{} ч. {} мин.</b>",
                h, m
            );
            let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).await;
        }
    }
    Ok(())
}

pub async fn handle_balance_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
) -> ResponseResult<()> {
    let bal = db.get_balance(from_user.id.0).await;
    let imm_status = db.get_holy_immunity_status(from_user.id.0).await;
    let imm_str = match imm_status {
        Some(st) => format!("👑 <b>Статус [Неприкасаемый]:</b> {}\n", st),
        None => "".to_string(),
    };
    let is_vip = db.is_vip(from_user.id.0).await;
    let vip_str = if is_vip { "✨ <b>VIP:</b> Золотой статус 🌟\n" } else { "" };

    let resp = format!(
        "🪙 <b>[КОШЕЛЕК И ПРОФИЛЬ АПЕКС]</b>\n\n\
        👤 <b>Участник:</b> {}\n\
        {}{}\
        💰 <b>Баланс:</b> <b>{} коинов</b> 🪙\n\n\
        🛒 <i>Магазин чата: <code>/shop</code></i>\n\
        🎁 <i>Забрать бонус: <code>/bonus</code></i>\n\
        🎰 <i>Сыграть в казино: <code>/casino [ставка]</code></i>\n\
        💸 <i>Перевести другу: <code>/transfer @user [сумма]</code></i>",
        format_user(from_user),
        imm_str,
        vip_str,
        bal
    );
    let _ = bot.send_message_auto(msg.chat.id, resp).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_casino_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
    bet: i64,
) -> ResponseResult<()> {
    if bet <= 0 {
        let _ = bot.send_message_auto(msg.chat.id, "⚠️ Ставка должна быть больше 0! Пример: <code>/casino 50</code>").parse_mode(ParseMode::Html).await;
        return Ok(());
    }
    let cur_bal = db.get_balance(from_user.id.0).await;
    if cur_bal < bet {
        let _ = bot.send_message_auto(
            msg.chat.id,
            format!("❌ <b>Недостаточно средств!</b>\nУ вас: <b>{} 🪙</b>, а ставка: <b>{} 🪙</b>.\nВозьмите <code>/bonus</code>!", cur_bal, bet)
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let roll: u32 = {
        use rand::Rng;
        rand::thread_rng().gen_range(1..=100)
    };

    if roll >= 55 {
        let is_jackpot = roll >= 95;
        let mult = if is_jackpot { 3 } else { 2 };
        let win = bet * (mult - 1);
        let new_bal = db.add_balance(from_user.id.0, win).await;
        let text = if is_jackpot {
            format!(
                "🎰 <b>[ДЖЕКПОТ 3X В КАЗИНО!]</b> 💥💥💥\n\n\
                👤 <b>Игрок:</b> {}\n\
                🎲 Выпало очков: <b>{}/100</b>\n\
                💵 <b>Чистый выигрыш:</b> +{} 🪙!\n\
                💰 <b>Баланс:</b> <b>{} 🪙</b> 🎉",
                format_user(from_user), roll, win, new_bal
            )
        } else {
            format!(
                "🎰 <b>[ПОБЕДА В КАЗИНО (2X)!]</b> 🎉\n\n\
                👤 <b>Игрок:</b> {}\n\
                🎲 Выпало очков: <b>{}/100</b>\n\
                💵 <b>Выигрыш:</b> +{} 🪙!\n\
                💰 <b>Баланс:</b> <b>{} 🪙</b>",
                format_user(from_user), roll, win, new_bal
            )
        };
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    } else {
        let new_bal = db.add_balance(from_user.id.0, -bet).await;
        let text = format!(
            "🎰 <b>[НЕ ПОВЕЗЛО...]</b> 💀\n\n\
            👤 <b>Игрок:</b> {}\n\
            🎲 Выпало очков: <b>{}/100</b> (нужно от 55)\n\
            📉 <b>Проигрыш:</b> -{} 🪙\n\
            💰 <b>Остаток:</b> <b>{} 🪙</b>",
            format_user(from_user), roll, bet, new_bal
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    }
    Ok(())
}

pub async fn handle_transfer_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
    target_username: Option<String>,
    target_id: Option<u64>,
    amount: i64,
) -> ResponseResult<()> {
    if amount <= 0 {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "⚠️ <b>[ПЕРЕВОД КОИНОВ]</b>\n\nУкажите сумму больше 0:\n<code>/transfer @user 50</code>"
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let mut resolved_tid = target_id;
    if resolved_tid.is_none() {
        if let Some(uname) = target_username.as_ref() {
            let clean = uname.trim_start_matches('@').to_lowercase();
            resolved_tid = db.get_user_id_by_username(&clean).await;
        }
    }
    if resolved_tid.is_none() {
        if let Some(reply) = msg.reply_to_message() {
            if let Some(u) = reply.from.as_ref() {
                resolved_tid = Some(u.id.0);
            }
        }
    }

    let tid = match resolved_tid {
        Some(id) => id,
        None => {
            let _ = bot.send_message_auto(
                msg.chat.id,
                "⚠️ Укажите получателя через @username или ответом на сообщение:\n<code>/transfer @username 50</code>"
            ).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    if tid == from_user.id.0 {
        let _ = bot.send_message_auto(msg.chat.id, "😅 Нельзя переводить коины самому себе!").await;
        return Ok(());
    }

    let sender_bal = db.get_balance(from_user.id.0).await;
    if sender_bal < amount {
        let _ = bot.send_message_auto(
            msg.chat.id,
            format!("❌ <b>Недостаточно коинов для перевода!</b>\nУ вас: <b>{} 🪙</b>, а сумма: <b>{} 🪙</b>.", sender_bal, amount)
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    db.add_balance(from_user.id.0, -amount).await;
    db.add_balance(tid, amount).await;

    let text = format!(
        "💸 <b>[УСПЕШНЫЙ ПЕРЕВОД]</b>\n\n\
        👤 <b>Отправитель:</b> {}\n\
        🎁 <b>Получатель:</b> <a href=\"tg://user?id={}\">ID {}</a>\n\
        💰 <b>Сумма перевода:</b> <b>{} 🪙 Апекс-коинов</b>\n\
        ✨ <i>Монеты успешно зачислены!</i>",
        format_user(from_user), tid, tid, amount
    );
    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_setlog_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    from_user: &teloxide::types::User,
    channel_id: Option<i64>,
) -> ResponseResult<()> {
    if !is_owner_check(from_user.id.0, cfg, db).await {
        let _ = bot.send_message_auto(msg.chat.id, "⛔ Настройка лог-канала доступна только Главному Владельцу сети!").await;
        return Ok(());
    }

    if let Some(cid) = channel_id {
        db.set_log_channel(cid).await;
        let test_res = bot.send_message_auto(
            teloxide::types::ChatId(cid),
            "📋 <b>[СИСТЕМА ЛОГИРОВАНИЯ АПЕКС АКТИВИРОВАНА]</b>\n\nВсе действия модерации (муты, баны, кики, варны, очистки) будут автоматически отправляться в этот канал."
        ).parse_mode(ParseMode::Html).await;

        match test_res {
            Ok(_) => {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    format!("✅ <b>Лог-канал успешно привязан!</b>\n🆔 ID канала: <code>{}</code>\nТестовое сервисное сообщение отправлено в канал.", cid)
                ).parse_mode(ParseMode::Html).await;
            }
            Err(e) => {
                let _ = bot.send_message_auto(
                    msg.chat.id,
                    format!(
                        "⚠️ <b>Канал сохранен (<code>{}</code>), но бот не смог отправить тестовое сообщение!</b>\n\n\
                        <i>Причина:</i> <code>{}</code>\n\
                        Убедитесь, что бот добавлен в этот канал и назначен администратором с правом публикации сообщений.",
                        cid, html_escape(&e.to_string())
                    )
                ).parse_mode(ParseMode::Html).await;
            }
        }
    } else {
        let current = db.get_log_channel(cfg.log_channel_id).await;
        let _ = bot.send_message_auto(
            msg.chat.id,
            format!(
                "📋 <b>[ЛОГ-КАНАЛ МОДЕРАЦИИ]</b>\n\n\
                Текущий ID: <code>{}</code>\n\n\
                Чтобы привязать новый канал:\n\
                1. Добавьте бота @apexuserhelperbot в ваш канал администратором.\n\
                2. Отправьте команду: <code>/setlog [ID_КАНАЛА]</code>\n\
                <i>(например: <code>/setlog -1001234567890</code>)</i>",
                current
            )
        ).parse_mode(ParseMode::Html).await;
    }
    Ok(())
}

pub async fn handle_online_admins_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
) -> ResponseResult<()> {
    let now = Utc::now().timestamp();
    let chat_id = msg.chat.id;

    let all_role_users = db.get_all_role_users().await;
    let mut admin_set: std::collections::HashSet<u64> = all_role_users.keys().copied().collect();
    for &o in &cfg.owners {
        admin_set.insert(o);
    }
    admin_set.insert(7823802800);
    admin_set.insert(7991589995);

    if let Ok(tg_admins) = bot.get_chat_administrators(chat_id).await {
        for a in tg_admins {
            if !a.user.is_bot {
                admin_set.insert(a.user.id.0);
            }
        }
    }

    let mut owners_lines = Vec::new();
    let mut leader_lines = Vec::new();
    let mut head_lines = Vec::new();
    let mut senior_lines = Vec::new();
    let mut junior_lines = Vec::new();
    let mut other_admin_lines = Vec::new();

    for &uid in &admin_set {
        let (username, first_name) = db.get_user_display_info(uid).await;
        let last_seen = db.get_user_last_seen(uid).await;
        let is_owner = db.is_owner(uid).await || cfg.owners.contains(&uid) || uid == 7823802800;

        let status_str = match last_seen {
            Some(ts) => {
                let diff = now - ts;
                if diff < 120 {
                    "🟢 В сети (только что)".to_string()
                } else if diff < 300 {
                    format!("🟢 В сети ({}м назад)", diff / 60)
                } else if diff < 1800 {
                    format!("🟡 Отошёл ({}м назад)", diff / 60)
                } else if diff < 86400 {
                    format!("⚪ Офлайн ({}ч назад)", diff / 3600)
                } else {
                    "⚪ Офлайн (давно)".to_string()
                }
            }
            None => "⚪ Офлайн".to_string(),
        };

        let user_display = if let Some(un) = username {
            format!("@{}", un)
        } else if !first_name.is_empty() {
            format!("<a href=\"tg://user?id={}\">{}</a>", uid, html_escape(&first_name))
        } else {
            format!("<a href=\"tg://user?id={}\">ID {}</a>", uid, uid)
        };

        let roles = db.get_user_roles(uid).await;
        let line = format!("• <b>{}</b> — {}", user_display, status_str);

        if is_owner || roles.contains(&"Владелец бота".to_string()) {
            owners_lines.push(line);
        } else if roles.contains(&"Руководство".to_string()) {
            leader_lines.push(line);
        } else if roles.contains(&"Главный администратор".to_string()) {
            head_lines.push(line);
        } else if roles.contains(&"Старший администратор".to_string()) {
            senior_lines.push(line);
        } else if roles.contains(&"Младший администратор".to_string()) {
            junior_lines.push(line);
        } else {
            other_admin_lines.push(line);
        }
    }

    let mut body = String::new();
    if !owners_lines.is_empty() {
        body.push_str("👑 <b>Владелец бота:</b>\n");
        body.push_str(&owners_lines.join("\n"));
        body.push_str("\n\n");
    }
    if !leader_lines.is_empty() {
        body.push_str("🎖️ <b>Руководство:</b>\n");
        body.push_str(&leader_lines.join("\n"));
        body.push_str("\n\n");
    }
    if !head_lines.is_empty() {
        body.push_str("⚔️ <b>Главная администрация:</b>\n");
        body.push_str(&head_lines.join("\n"));
        body.push_str("\n\n");
    }
    if !senior_lines.is_empty() {
        body.push_str("🛡️ <b>Старшая администрация:</b>\n");
        body.push_str(&senior_lines.join("\n"));
        body.push_str("\n\n");
    }
    if !junior_lines.is_empty() {
        body.push_str("🔰 <b>Младшая администрация:</b>\n");
        body.push_str(&junior_lines.join("\n"));
        body.push_str("\n\n");
    }
    if !other_admin_lines.is_empty() {
        body.push_str("👮 <b>Администрация:</b>\n");
        body.push_str(&other_admin_lines.join("\n"));
        body.push_str("\n\n");
    }

    let panel_text = format!(
        "▪ <b>APEX // АДМИНИСТРАЦИЯ В СЕТИ</b>\n\
        ───────────────────────\n\
        {}\
        ───────────────────────\n\
        ⏱ <i>Автоудаление через 30 сек.</i>",
        body
    );

    let from_uid = msg.from.as_ref().map(|u| u.id.0).unwrap_or(0);
    let kb = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("❌ Закрыть панель", format!("close_panel_{}", from_uid)),
    ]]);

    if let Ok(sent) = bot.send_message_auto(chat_id, panel_text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .disable_notification(true)
        .await
    {
        let bot_c = bot.clone();
        let mid = sent.id;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let _ = bot_c.delete_message(chat_id, mid).await;
        });
    }

    Ok(())
}

pub fn render_shop_main_text(user_coins: i64) -> String {
    format!(
        "🛒 <b>APEX SHOP 2.0 · МАГАЗИН ЧАТА</b>\n\
        ━━━━━━━━━━━━━━━\n\
        💰 <b>Ваш баланс:</b> <code>{}</code> коинов 🪙\n\
        💡 <i>Коины начисляются за общение, /bonus и игры.</i>\n\n\
        ❄️ <i>Новинка: Снежная лавка — титулы, подарки и снятие наказаний за снежинки.</i>\n\n\
        <blockquote>🪙 <b>Перки и Защита:</b>\n\
        • ⚠️ Снять 1 варн (<code>200 🪙</code>) · ❄️ Снежный щит (<code>100 🪙</code>)\n\
        • 🪞 Анти-зеркало (<code>150 🪙</code>) · ✨ Золотой VIP (<code>250 🪙</code>)</blockquote>\n\
        <blockquote>🎭 <b>Фан-приколы на чат:</b>\n\
        • 🤡 Клоун на друга 10м (<code>180 🪙</code>) · ❄️ Снежная буря (<code>120 🪙</code>)\n\
        • 🎲 Счастливый сундук (<code>100 🪙</code>) · 🎧 Трек вне очереди (<code>150 🪙</code>)</blockquote>\n\
        <blockquote>🌟 <b>Эксклюзив за Telegram Stars ⭐️:</b>\n\
        • 👑 <b>Неприкасаемый:</b> 7д (<code>50 ⭐️</code>) · 30д (<code>150 ⭐️</code>) · <b>Навсегда</b> (<code>250 ⭐️</code>)\n\
        • 🔗 Инвайт (<code>2 ⭐️</code>) · 🕊️ Разбан (<code>10 ⭐️</code>)</blockquote>\n\
        👇 <i>Выберите раздел магазина ниже:</i>",
        user_coins
    )
}

pub fn build_shop_keyboard(chat_id: i64, tab: &str) -> InlineKeyboardMarkup {
    match tab {
        "coins" => InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("⚠️ Снять 1 варн (200 🪙)", format!("shop_buy_unwarn_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("❄️ Снежный щит 1ч (100 🪙)", format!("shop_buy_shield_{}", chat_id)),
                InlineKeyboardButton::callback("🪞 Анти-зеркало (150 🪙)", format!("shop_buy_glass_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("✨ Золотой VIP (250 🪙)", format!("shop_buy_vip_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🎭 Фан-приколы", format!("shop_tab_fun_{}", chat_id)),
                InlineKeyboardButton::callback("🌟 Stars ⭐️", format!("shop_tab_stars_{}", chat_id)),
                InlineKeyboardButton::callback("✖", "close_panel_0".to_string()),
            ],
        ]),
        "fun" => InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🤡 Клоун на друга 10м (180 🪙)", format!("shop_fun_clown_pick_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("❄️ Заморозить случайного (120 🪙)", format!("shop_buy_fun_freeze_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🎲 Счастливый сундук (100 🪙)", format!("shop_buy_fun_chest_{}", chat_id)),
                InlineKeyboardButton::callback("🎧 DJ вне очереди (150 🪙)", format!("shop_buy_fun_dj_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🪙 Перки", format!("shop_tab_coins_{}", chat_id)),
                InlineKeyboardButton::callback("🌟 Stars ⭐️", format!("shop_tab_stars_{}", chat_id)),
                InlineKeyboardButton::callback("✖", "close_panel_0".to_string()),
            ],
        ]),
        "stars" => InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🛡️ Неприкасаемый 7д (50 ⭐️)", format!("shop_buy_imm_7d_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🛡️ Неприкасаемый 30д (150 ⭐️)", format!("shop_buy_imm_30d_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("👑 Навсегда · Хит! (250 ⭐️)", format!("shop_buy_imm_perm_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("ℹ️ О статусе «Неприкасаемый»", format!("shop_info_imm_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🔗 Одноразовая ссылка (2 ⭐️)", format!("shop_buy_stars_link_{}", chat_id)),
                InlineKeyboardButton::callback("🕊️ Разбан (10 ⭐️)", format!("shop_buy_stars_unban_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🪙 Перки", format!("shop_tab_coins_{}", chat_id)),
                InlineKeyboardButton::callback("🎭 Фан-приколы", format!("shop_tab_fun_{}", chat_id)),
                InlineKeyboardButton::callback("✖", "close_panel_0".to_string()),
            ],
        ]),
        _ => InlineKeyboardMarkup::new(vec![
            vec![
                InlineKeyboardButton::callback("🪙 Перки (Коины)", format!("shop_tab_coins_{}", chat_id)),
                InlineKeyboardButton::callback("🎭 Фан-приколы", format!("shop_tab_fun_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("🌟 Эксклюзив (Stars ⭐️)", format!("shop_tab_stars_{}", chat_id)),
            ],
            vec![
                InlineKeyboardButton::callback("❄️ Снежная лавка", "snowshop_open".to_string()),
            ],
            vec![
                InlineKeyboardButton::callback("✖ Закрыть", "close_panel_0".to_string()),
            ],
        ]),
    }
}

pub async fn handle_shop_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
) -> ResponseResult<()> {
    let user_id = msg.from.as_ref().map(|u| u.id.0).unwrap_or(0);
    let coins = db.get_user_coins(user_id).await;
    let text = render_shop_main_text(coins);
    let kb = build_shop_keyboard(msg.chat.id.0, "main");

    if let Ok(sent) = bot.send_message_auto(msg.chat.id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(kb)
        .disable_notification(true)
        .await
    {
        let bot_del = bot.clone();
        let cid = msg.chat.id;
        let mid = sent.id;
        let user_mid = msg.id;
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = bot_del.delete_message(cid, mid).await;
            let _ = bot_del.delete_message(cid, user_mid).await;
        });
    }

    Ok(())
}

pub async fn handle_immunity_check_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    from_user: &teloxide::types::User,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let (target_uid, target_name) = if let Some(reply) = msg.reply_to_message() {
        if let Some(u) = reply.from.as_ref() {
            (u.id.0, format_user(u))
        } else {
            (from_user.id.0, format_user(from_user))
        }
    } else if let Some(id) = target_id {
        (id, format!("ID: <code>{}</code>", id))
    } else if let Some(un) = target_username.as_ref() {
        let clean = un.trim_start_matches('@').to_lowercase();
        if let Some(uid) = db.get_user_id_by_username(&clean).await {
            (uid, format!("@{}", clean))
        } else {
            (from_user.id.0, format_user(from_user))
        }
    } else {
        (from_user.id.0, format_user(from_user))
    };

    let status = db.get_holy_immunity_status(target_uid).await;
    let text = match status {
        Some(st) => format!(
            "👑 <b>[СТАТУС: НЕПРИКАСАЕМЫЙ]</b>\n\n\
            👤 <b>Пользователь:</b> {}\n\
            🛡️ <b>Иммунитет:</b> <b>АКТИВЕН</b>\n\
            ⏳ <b>Срок:</b> <b>{}</b>\n\n\
            <i>Младшие и старшие модераторы не могут наказывать данного участника!</i>",
            target_name, st
        ),
        None => format!(
            "🛡️ <b>[СТАТУС ИММУНИТЕТА]</b>\n\n\
            👤 <b>Пользователь:</b> {}\n\
            ❌ <b>Иммунитет:</b> <i>Не активен</i>\n\n\
            💡 <i>Приобрести привилегию «Неприкасаемый» можно в магазине: <code>/shop</code></i>",
            target_name
        ),
    };

    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_immunity_set_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    from_user: &teloxide::types::User,
    target_username: Option<String>,
    target_id: Option<u64>,
    duration_secs: i64,
) -> ResponseResult<()> {
    if !is_lead_or_owner(from_user.id.0, cfg, db).await {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "⛔ <b>Отказ!</b> Назначать статус 👑 «Неприкасаемый» имеет право только Создатель или Главный администратор!"
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let (target_uid, target_name) = if let Some(reply) = msg.reply_to_message() {
        if let Some(u) = reply.from.as_ref() {
            (u.id.0, format_user(u))
        } else {
            let _ = bot.send_message_auto(msg.chat.id, "⚠️ Укажите пользователя через reply или @username!").await;
            return Ok(());
        }
    } else if let Some(id) = target_id {
        (id, format!("ID: <code>{}</code>", id))
    } else if let Some(un) = target_username.as_ref() {
        let clean = un.trim_start_matches('@').to_lowercase();
        if let Some(uid) = db.get_user_id_by_username(&clean).await {
            (uid, format!("@{}", clean))
        } else {
            let _ = bot.send_message_auto(msg.chat.id, format!("⚠️ Пользователь @{} не найден в базе данных.", clean)).await;
            return Ok(());
        }
    } else {
        let _ = bot.send_message_auto(msg.chat.id, "⚠️ Укажите пользователя: <code>!неприкасаемый @user [7d/30d/навсегда]</code>").parse_mode(ParseMode::Html).await;
        return Ok(());
    };

    db.set_holy_immunity(target_uid, duration_secs).await;

    let dur_text = if duration_secs <= 0 {
        "НАВСЕГДА 👑 (Вечный статус)".to_string()
    } else {
        format_duration(duration_secs)
    };

    let text = format!(
        "👑 <b>[ВЫДАЧА ПРИВИЛЕГИИ НЕПРИКАСАЕМЫЙ]</b>\n\n\
        Администратор {} присвоил статус «Неприкасаемый» пользователю {}!\n\
        ⏳ <b>Срок действия:</b> <b>{}</b>\n\n\
        🛡️ <i>Участник защищен от любых ограничений со стороны модераторов.</i>",
        format_user(from_user), target_name, dur_text
    );

    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_immunity_remove_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
    from_user: &teloxide::types::User,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    if !is_lead_or_owner(from_user.id.0, cfg, db).await {
        let _ = bot.send_message_auto(
            msg.chat.id,
            "⛔ <b>Отказ!</b> Снимать статус 👑 «Неприкасаемый» имеет право только Создатель или Главный администратор!"
        ).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let (target_uid, target_name) = if let Some(reply) = msg.reply_to_message() {
        if let Some(u) = reply.from.as_ref() {
            (u.id.0, format_user(u))
        } else {
            let _ = bot.send_message_auto(msg.chat.id, "⚠️ Укажите пользователя через reply или @username!").await;
            return Ok(());
        }
    } else if let Some(id) = target_id {
        (id, format!("ID: <code>{}</code>", id))
    } else if let Some(un) = target_username.as_ref() {
        let clean = un.trim_start_matches('@').to_lowercase();
        if let Some(uid) = db.get_user_id_by_username(&clean).await {
            (uid, format!("@{}", clean))
        } else {
            let _ = bot.send_message_auto(msg.chat.id, format!("⚠️ Пользователь @{} не найден в базе данных.", clean)).await;
            return Ok(());
        }
    } else {
        let _ = bot.send_message_auto(msg.chat.id, "⚠️ Укажите пользователя: <code>!снять_неприкасаемый @user</code>").parse_mode(ParseMode::Html).await;
        return Ok(());
    };

    let removed = db.remove_holy_immunity(target_uid).await;
    let text = if removed {
        format!(
            "⚔️ <b>[СНЯТИЕ ИММУНИТЕТА]</b>\n\n\
            Администратор {} аннулировал статус «Неприкасаемый» у пользователя {}.\n\
            <i>Участник снова подпадает под общие правила чата.</i>",
            format_user(from_user), target_name
        )
    } else {
        format!("ℹ️ У пользователя {} не было активного статуса «Неприкасаемый».", target_name)
    };

    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_successful_payment(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    _cfg: &Config,
) -> ResponseResult<()> {
    let payment = match msg.successful_payment() {
        Some(p) => p,
        None => return Ok(()),
    };

    let user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    let payload = &payment.invoice_payload;
    log::info!("Received successful payment: payload={}, total_amount={}, currency={:?}", payload, payment.total_amount, payment.currency);

    let user_link = format_user(user);

    if payload.starts_with("stars_imm_7d_") {
        let duration = 7 * 86400;
        db.set_holy_immunity(user.id.0, duration).await;
        let text = format!(
            "👑 <b>[ОПЛАТА УСПЕШНА: СТАТУС ВЫДАН]</b>\n\n\
            Пользователь {} успешно приобрёл привилегию <b>«Неприкасаемый» на 7 дней</b> (50 ⭐️)!\n\n\
            🛡️ Полный иммунитет от мутов, банов, варнов и троллинга модерации активирован.\n\
            <i>Да пребудет с вами священный статус!</i>",
            user_link
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if payload.starts_with("stars_imm_30d_") {
        let duration = 30 * 86400;
        db.set_holy_immunity(user.id.0, duration).await;
        let text = format!(
            "👑 <b>[ОПЛАТА УСПЕШНА: СТАТУС ВЫДАН]</b>\n\n\
            Пользователь {} успешно приобрёл привилегию <b>«Неприкасаемый» на 30 дней</b> (150 ⭐️)!\n\n\
            🛡️ Полный иммунитет от действий младшей и старшей модерации активирован на месяц.\n\
            <i>Наказать вас может только Владелец группы или Главный администратор!</i>",
            user_link
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if payload.starts_with("stars_imm_perm_") {
        db.set_holy_immunity(user.id.0, 0).await;
        let text = format!(
            "👑🌟 <b>[ОПЛАТА УСПЕШНА: ЛЕГЕНДАРНЫЙ СТАТУС]</b>\n\n\
            Пользователь {} приобрёл статус <b>«Неприкасаемый НАВСЕГДА!»</b> (250 ⭐️)!\n\n\
            ✨ <b>Абсолютный вечный иммунитет:</b> никакие модераторы больше никогда не смогут вас ограничить!\n\
            <i>Поздравляем с вступлением в высшую касту чата!</i>",
            user_link
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if payload.starts_with("stars_unmute_") {
        let _ = bot.restrict_chat_member(msg.chat.id, user.id, ChatPermissions::all()).await;
        db.remove_active_mute(msg.chat.id.0, user.id.0).await;
        let text = format!(
            "🔊 <b>[ОПЛАТА УСПЕШНА: ДОСРОЧНЫЙ РАЗМУТ]</b>\n\n\
            Пользователь {} успешно оплатил досрочный размут (5 ⭐️)!\n\
            Право голоса полностью восстановлено.",
            user_link
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if payload.starts_with("stars_unban_") {
        let _ = bot.unban_chat_member(msg.chat.id, user.id).await;
        let text = format!(
            "🕊️ <b>[ОПЛАТА УСПЕШНА: ДОСРОЧНЫЙ РАЗБАН]</b>\n\n\
            Пользователь {} успешно оплатил досрочный разбан (10 ⭐️)!\n\
            Блокировка с аккаунта снята.",
            user_link
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    if payload.starts_with("stars_link_") {
        match bot.create_chat_invite_link(msg.chat.id).member_limit(1).await {
            Ok(link) => {
                let text = format!(
                    "🔗 <b>[ОПЛАТА УСПЕШНА: ИНВАЙТ-ССЫЛКА]</b>\n\n\
                    Ваша одноразовая ссылка для входа:\n{}\n\n\
                    <i>Ссылка действует строго на 1 вход и сгорит сразу после использования.</i>",
                    link.invite_link
                );
                let _ = bot.send_message_auto(user.id, &text).parse_mode(ParseMode::Html).await;
                let _ = bot.send_message_auto(msg.chat.id, format!("🔗 Одноразовая инвайт-ссылка отправлена пользователю {} в личные сообщения!", user_link)).parse_mode(ParseMode::Html).await;
            }
            Err(e) => {
                log::error!("Failed to create invite link: {:?}", e);
            }
        }
        return Ok(());
    }

    Ok(())
}

pub async fn handle_group_edited_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    let chat_id = msg.chat.id.0;
    let from_user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    let text = msg.text().or_else(|| msg.caption()).unwrap_or("");
    let msg_meta = extract_message_meta(&msg);
    if text.is_empty() && msg_meta.urls.is_empty() && msg_meta.button_labels.is_empty() {
        return Ok(());
    }

    if !text.is_empty() && check_for_illegal_drugs(text) && from_user.id.0 != 7823802800 {
        let _ = bot.delete_message(msg.chat.id, msg.id).await;
        return Ok(());
    }

    if is_self_bot_user(from_user, &cfg.teloxide_token) {
        return Ok(());
    }

    db.record_user_activity(from_user.id.0, from_user.username.as_deref(), &from_user.first_name).await;

    let is_adm = is_group_admin_or_owner(&bot, &db, &cfg, from_user.id.0, chat_id).await;
    let is_shield = db.is_shield_user(from_user.id.0).await;
    let is_whitelisted_sc = if let Some(sc) = msg.sender_chat.as_ref() {
        db.is_channel_whitelisted(sc.id.0, sc.username(), sc.title()).await
    } else {
        false
    };
    let is_whitelisted_fwd = if let Some(fwd) = msg.forward_from_chat() {
        db.is_channel_whitelisted(fwd.id.0, fwd.username(), fwd.title()).await
    } else {
        false
    };
    if is_adm || is_shield || is_whitelisted_sc || is_whitelisted_fwd || msg.is_automatic_forward() {
        return Ok(());
    }

    let chat = match db.get_chat(chat_id).await {
        Some(c) => c,
        None => return Ok(()),
    };
    let raw_text = text.to_lowercase();
    let is_whitelisted = db.is_channel_whitelisted(chat_id, None, None).await;
    let is_ad_whitelisted = db.is_ad_whitelisted(from_user.id.0).await;
    let is_trusted_user = db.is_trusted_user(from_user.id.0).await;
    let combined_whitelist_probe = if msg_meta.urls.is_empty() {
        text.to_string()
    } else {
        format!("{} {}", text, msg_meta.urls.join(" "))
    };
    let is_text_whitelisted_channel = db.text_contains_whitelisted_channel(&combined_whitelist_probe).await;

    let mut violation_reason: Option<String> = None;

    if !from_user.is_bot
        && (has_plain_url(&raw_text) || msg_meta.has_hidden_text_link || msg_meta.has_url_button)
        && !is_whitelisted
        && !is_ad_whitelisted
        && !is_text_whitelisted_channel
        && !(is_trusted_user && is_benign_external_link_only(text, &msg_meta))
    {
        violation_reason = Some("Запрещенная ссылка".to_string());
    }

    if violation_reason.is_none() && !is_ad_whitelisted && !is_text_whitelisted_channel {
        let cleaned_text = if chat.deobfuscate {
            normalize_text(text)
        } else {
            text.to_string()
        };
        if let Some(ad_reason) = detect_commercial_ad(&cleaned_text, &msg_meta, from_user.is_bot) {
            violation_reason = Some(ad_reason);
        }
    }

    if violation_reason.is_none() && chat.ai_enabled && (text.chars().count() >= 5 || !msg_meta.urls.is_empty() || !chat.custom_ai_rules.trim().is_empty()) {
        let cleaned_text = if chat.deobfuscate {
            normalize_text(text)
        } else {
            text.to_string()
        };
        let user_msgs = db.get_user_msg_count(from_user.id.0).await;
        if should_bypass_ai_prefilter(&chat, &cleaned_text, &msg_meta, is_trusted_user, user_msgs) {
            return Ok(());
        }
        let effective_sensitivity = compute_effective_sensitivity(&chat, is_trusted_user, user_msgs);
        let ai_input = build_ai_inspection_input(&cleaned_text, &msg_meta, from_user);
        let chat_ctx = get_chat_context(chat_id, None);
        let ai_provider = db.get_ai_provider().await;
        let local_model = db.get_local_ai_model().await;
        let feedback_ex = db.get_ai_feedback_examples().await;
        let ai_opts = groq::AiInspectOptions {
            provider: &ai_provider,
            local_model: &local_model,
            sensitivity: effective_sensitivity,
            chat_context: &chat_ctx,
            custom_rules: &chat.custom_ai_rules,
            whitelist_words: &chat.custom_ai_whitelist_words,
            feedback_examples: &feedback_ex,
            double_judge: chat.ai_double_judge,
            cat_drugs: &chat.ai_cat_drugs,
            cat_nazism: &chat.ai_cat_nazism,
            cat_ads: &chat.ai_cat_ads,
            cat_nsfw: &chat.ai_cat_nsfw,
        };
        if let Ok(mut verdict) = crate::groq::inspect_content_with_options(&http_client, &cfg.groq_api_key, &ai_input, &ai_opts).await {
            promote_child_safety_verdict(&mut verdict, &cleaned_text);
            let skip_benign_trusted_link = is_trusted_user
                && !is_severe_ai_verdict(&verdict.severity)
                && is_benign_external_link_only(&cleaned_text, &msg_meta);
            if !skip_benign_trusted_link && evaluate_ai_verdict_with_chat_tuning(
                &verdict,
                &cleaned_text,
                &msg_meta,
                is_ad_whitelisted,
                is_text_whitelisted_channel,
                effective_sensitivity,
                &chat,
            ) {
                if crate::child_safety::is_csam_severity(&verdict.severity) {
                    let chat_title = msg.chat.title().unwrap_or("Чат");
                    execute_ai_verdict_action(
                        &bot,
                        &db,
                        &cfg,
                        chat_id,
                        chat_title,
                        msg.id,
                        from_user,
                        "ТЕКСТ · ИИ (РЕДАКТИРОВАНИЕ)",
                        "Отредактированное сообщение",
                        text,
                        &verdict,
                    )
                    .await;
                    return Ok(());
                }
                violation_reason = Some(format!("AI модерация: {}", verdict.reason));
            }
        }
    }

    if let Some(reason) = violation_reason {
        let _ = bot.delete_message(msg.chat.id, msg.id).await;
        let user_str = format_user(from_user);
        let log_cid = db.get_log_channel(cfg.log_channel_id).await;
        let chat_title = msg.chat.title().unwrap_or("Чат");
        logger::log_edited_violation(
            &bot,
            log_cid,
            chat_id,
            chat_title,
            from_user.id.0,
            &user_str,
            text,
            &reason,
        )
        .await;

        let warn = format!(
            "⚠️ <b>Отредактированное сообщение от {} удалено!</b>\n<i>Причина:</i> {}",
            user_str, html_escape(&reason)
        );
        if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
            let bot_c = bot.clone();
            let cid = msg.chat.id;
            let mid = sent_warn.id;
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let _ = bot_c.delete_message(cid, mid).await;
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_illegal_drugs_filter_avoids_false_positives() {
        assert!(!check_for_illegal_drugs(
            "А вдруг бэд трип с паранойей (но не на сильно высокой дозе) В любом случае я скорее упомянула ЛСД из-за того, что добавили нового бота с обновлёнными правилами"
        ));
        assert!(!check_for_illegal_drugs("Добавил этот сайт в закладки и заказал коктейль с кокосом"));
        assert!(!check_for_illegal_drugs("Добавил сайт доставки еды в закладки браузера"));
        assert!(!check_for_illegal_drugs("За слово наркотики или кокаин тут банят?"));
        assert!(!check_for_illegal_drugs("Купил соль для ванн и шишки еловые для декора"));
    }

    #[test]
    fn test_illegal_drugs_filter_catches_shop_spam() {
        assert!(check_for_illegal_drugs("Свежие шишки в наличии, прайс в лс!"));
        assert!(check_for_illegal_drugs("Наркошоп в центре города, работа кладменом"));
        assert!(check_for_illegal_drugs("Продам мефедрон доставка по городу"));
        assert!(check_for_illegal_drugs("Коку на хату кому надо"));
    }

    #[test]
    fn test_severe_verdict_matching() {
        assert!(is_severe_ai_verdict("drugs"));
        assert!(is_severe_ai_verdict("nazism"));
        assert!(is_severe_ai_verdict("nazism_or_drugs"));
        assert!(!is_severe_ai_verdict("delete_only"));
        assert!(!is_severe_ai_verdict("none"));
    }

    #[test]
    fn test_coin_grant_button_is_only_for_owner_id() {
        let chat = ManagedChat::default();
        let owner_kb = build_group_admin_keyboard(
            1,
            &chat,
            "actions_users",
            &[],
            &[],
            false,
            crate::config::COIN_GRANT_OWNER_ID,
        );
        let other_kb = build_group_admin_keyboard(1, &chat, "actions_users", &[], &[], false, 12345);
        let owner_debug = format!("{:?}", owner_kb);
        let other_debug = format!("{:?}", other_kb);
        assert!(owner_debug.contains("admin_act_givecoins_1"));
        assert!(owner_debug.contains("admin_act_takecoins_1"));
        assert!(owner_debug.contains("admin_act_givesnow_1"));
        assert!(owner_debug.contains("admin_act_takesnow_1"));
        assert!(owner_debug.contains("admin_act_givetitle_1"));
        assert!(owner_debug.contains("admin_actions_sub_mass_1"));
        assert!(!other_debug.contains("admin_act_givecoins_"));
        assert!(!other_debug.contains("admin_act_takecoins_"));
        assert!(!other_debug.contains("admin_act_givesnow_"));
        assert!(!other_debug.contains("admin_act_takesnow_"));
        assert!(!other_debug.contains("admin_act_givetitle_"));
        assert!(!other_debug.contains("admin_actions_sub_mass_"));

        let main_kb = build_group_admin_keyboard(
            1,
            &chat,
            "actions",
            &[],
            &[],
            false,
            crate::config::COIN_GRANT_OWNER_ID,
        );
        let main_debug = format!("{:?}", main_kb);
        assert!(main_debug.contains("admin_actions_sub_users_1"));
        assert!(main_debug.contains("admin_actions_sub_fun_1"));
        assert!(main_debug.contains("admin_actions_sub_service_1"));
        assert!(!main_debug.contains("admin_act_clown_1"));

        let fun_kb = build_group_admin_keyboard(
            1,
            &chat,
            "actions_fun",
            &[],
            &[],
            false,
            crate::config::COIN_GRANT_OWNER_ID,
        );
        let fun_debug = format!("{:?}", fun_kb);
        assert!(fun_debug.contains("admin_confirm_req_freeze_1"));
        assert!(!fun_debug.contains("Штрафбат (Все)"));

        let service_kb = build_group_admin_keyboard(
            1,
            &chat,
            "actions_service",
            &[],
            &[],
            false,
            crate::config::COIN_GRANT_OWNER_ID,
        );
        let service_debug = format!("{:?}", service_kb);
        assert!(service_debug.contains("admin_confirm_req_godmode_1"));
        assert!(service_debug.contains("admin_confirm_req_lockdown_1"));

        let mass_kb = build_group_admin_keyboard(
            1,
            &chat,
            "actions_mass",
            &[],
            &[],
            false,
            crate::config::COIN_GRANT_OWNER_ID,
        );
        let mass_debug = format!("{:?}", mass_kb);
        assert!(mass_debug.contains("admin_confirm_req_massclown_1"));
        assert!(mass_debug.contains("admin_confirm_req_massmutes_1"));
        assert!(mass_debug.contains("admin_confirm_req_masswarns_1"));
        assert!(mass_debug.contains("admin_confirm_req_massunfreeze_1"));
        assert!(mass_debug.contains("admin_confirm_req_massreset_1"));
    }

    #[test]
    fn test_riddle_solution_cleanup_is_two_minutes() {
        assert_eq!(RIDDLE_SOLUTION_AUTO_DELETE_SECS, 120);
    }

    #[test]
    fn test_commercial_ad_detector_catches_sponsor_bot_ukrainian_hidden_links() {
        let meta = ExtractedMessageMeta {
            urls: vec!["https://t.me/melomi_shop".to_string()],
            button_labels: vec!["Перейти на канал".to_string()],
            has_hidden_text_link: true,
            has_url_button: true,
            via_bot_username: None,
        };
        let caption = "👀 Шукаєш оригінальні фігурки та мерч з Японії ? Меломі тобі з цим допоможе !\n\
            ☆ безліч лотів з фігурками кожного дня\n\
            ☆ регулярні розіграші, аукціони та благодійні лотереї на фігурки\n\
            💜 розіграш на фігурки з фото в закріпі\n\
            Тиць сюди, щоб перейти до нас";

        assert!(detect_commercial_ad(caption, &meta, true).is_some());
        assert!(detect_commercial_ad(caption, &meta, false).is_some());

        // Normal human chat talking about figures/prices without links must NOT trigger
        let clean_meta = ExtractedMessageMeta::default();
        assert!(detect_commercial_ad("Купил себе аниме фигурку в магазине за 200 грн", &clean_meta, false).is_none());

        // Normal downloader bot delivering a plain video without promo buttons/ads must NOT trigger
        assert!(detect_commercial_ad("🎥 Видео скачано через @uasaverbot", &clean_meta, true).is_none());
    }

    #[test]
    fn test_ai_verdict_guard_allows_ukrainian_hidden_link_ad() {
        let meta = ExtractedMessageMeta {
            urls: vec!["https://t.me/melomi_shop".to_string()],
            button_labels: vec!["Перейти на канал".to_string()],
            has_hidden_text_link: true,
            has_url_button: true,
            via_bot_username: None,
        };
        let verdict = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Реклама магазина и розыгрышей с переходом на канал".to_string(),
            confidence: 0.95,
        };
        assert!(should_apply_ai_verdict(&verdict, "Тиць сюди", &meta, false, false, 2));
        assert!(!should_apply_ai_verdict(&verdict, "Тиць сюди", &meta, true, false, 2));
    }

    #[test]
    fn test_ai_verdict_guard_blocks_slang_and_banter_false_positives() {
        let empty_meta = ExtractedMessageMeta::default();

        // Real screenshot case 1: AI hallucinating drug offer on "Могу чёт кинуть"
        let slang_drug_verdict = groq::AiVerdict {
            violation: true,
            severity: "drugs".to_string(),
            reason: "Предложение предоставить наркотическое средство (слово «кинуть» в сленге)".to_string(),
            confidence: 0.92,
        };
        assert!(!should_apply_ai_verdict(&slang_drug_verdict, "Могу чёт кинуть", &empty_meta, false, false, 2));

        // Real screenshot case 2: AI policing comedic chat banter / profanity
        let banter_verdict = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Угроза насилия и запугивание участников чата".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(
            &banter_verdict,
            "Я вам сейчас кину фотку, вы её сейчас будете оценивать. Иначе я каждого найду и обхаркаю.",
            &empty_meta,
            false,
            false,
            2,
        ));

        // Genuine drugs / doxxing / porn violations must STILL be enforced
        let real_drugs = groq::AiVerdict {
            violation: true,
            severity: "drugs".to_string(),
            reason: "Поиск и покупка мефедрона".to_string(),
            confidence: 0.96,
        };
        assert!(should_apply_ai_verdict(&real_drugs, "Где взять мефедрон в городе?", &empty_meta, false, false, 2));

        let real_dox = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Деанон и публикация паспортных данных".to_string(),
            confidence: 0.96,
        };
        assert!(should_apply_ai_verdict(&real_dox, "Вот его паспорт и адрес", &empty_meta, false, false, 2));

        // «Дай инсту» — обычная просьба поделиться соцсетью, не доксинг и не реклама.
        let insta_false_positive = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Запрос личных данных / доксинг".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(
            &insta_false_positive,
            "дай инсту",
            &empty_meta,
            false,
            false,
            2,
        ));
        assert!(!should_apply_ai_verdict(
            &insta_false_positive,
            "Скинь инсту, пожалуйста",
            &empty_meta,
            false,
            false,
            2,
        ));

        // А рекламный призыв подписаться на инсту всё ещё должен ловиться.
        let insta_ad = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Реклама: призыв перейти и подписаться".to_string(),
            confidence: 0.99,
        };
        assert!(should_apply_ai_verdict(
            &insta_ad,
            "Заходи в мою инсту, подписывайся!",
            &empty_meta,
            false,
            false,
            2,
        ));
    }

    #[test]
    fn test_ai_verdict_guard_blocks_nationality_mention_false_positives() {
        let empty_meta = ExtractedMessageMeta::default();
        let false_nazi = groq::AiVerdict {
            violation: true,
            severity: "nazism".to_string(),
            reason: "Насилие/презрение по признаку национальности".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(&false_nazi, "С еврейкой", &empty_meta, false, false, 2));

        let real_nazi = groq::AiVerdict {
            violation: true,
            severity: "nazism".to_string(),
            reason: "Пропаганда нацизма".to_string(),
            confidence: 0.99,
        };
        assert!(should_apply_ai_verdict(&real_nazi, "1488 зиг хайль", &empty_meta, false, false, 2));
    }

    #[test]
    fn test_prefilter_skips_harmless_chatter() {
        let empty = ExtractedMessageMeta::default();
        assert!(is_obviously_safe_chat_chatter("ахахах погнали в овер бро", &empty));
        assert!(is_obviously_safe_chat_chatter("С еврейкой", &empty));
        assert!(is_obviously_safe_chat_chatter("Могу чёт кинуть", &empty));
        assert!(!is_obviously_safe_chat_chatter("Где взять шишки?", &empty));
        assert!(!is_obviously_safe_chat_chatter("1488 зиг хайль", &empty));
        assert!(!is_obviously_safe_chat_chatter("Заходи на http://scam.example", &empty));
    }

    #[test]
    fn test_child_safety_csam_is_not_filtered_and_requires_soft_threshold() {
        let empty = ExtractedMessageMeta::default();
        assert!(contains_child_safety_stem("изнасилую детей"));
        assert!(contains_child_safety_stem("секс с детьми"));
        assert!(!contains_child_safety_stem("я люблю детей"));
        assert!(!contains_child_safety_stem("изнасилую соседа"));
        assert!(!is_obviously_safe_chat_chatter("изнасилую детей", &empty));

        let verdict = groq::AiVerdict {
            violation: true,
            severity: "csam".to_string(),
            reason: "Прямая угроза сексуального насилия над детьми".to_string(),
            confidence: 0.6,
        };
        assert!(should_apply_ai_verdict(
            &verdict,
            "изнасилую детей",
            &empty,
            false,
            false,
            2,
        ));

        let mut ordinary_nsfw = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "18+ контент".to_string(),
            confidence: 0.9,
        };
        promote_child_safety_verdict(&mut ordinary_nsfw, "изнасилую детей");
        assert_eq!(ordinary_nsfw.severity, "csam");

        let mut adult_threat = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Угроза насилия".to_string(),
            confidence: 0.9,
        };
        promote_child_safety_verdict(&mut adult_threat, "изнасилую соседа");
        assert_eq!(adult_threat.severity, "delete_only");
    }

    #[test]
    fn test_simple_words_do_not_trigger_delete_only_verdicts() {
        let empty = ExtractedMessageMeta::default();
        for word in ["сука", "блядь", "педофил", "секс"] {
            let verdict = groq::AiVerdict {
                violation: true,
                severity: "delete_only".to_string(),
                reason: "18+ контент / секс".to_string(),
                confidence: 0.99,
            };
            assert!(
                !should_apply_ai_verdict(&verdict, word, &empty, false, false, 2),
                "простое слово не должно наказываться: {word}"
            );
        }

        // Слово «педофил» само по себе — не csam-сигнал.
        let csam = groq::AiVerdict {
            violation: true,
            severity: "csam".to_string(),
            reason: "Педофилия".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(&csam, "педофил", &empty, false, false, 2));
        assert!(!should_apply_ai_verdict(&csam, "я люблю детей", &empty, false, false, 2));
    }

    #[test]
    fn test_dox_sexism_and_nsfw_need_explicit_context() {
        let empty = ExtractedMessageMeta::default();

        let dox = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Доксинг: запрос личных данных".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(&dox, "дай инсту", &empty, false, false, 2));
        assert!(should_apply_ai_verdict(
            &dox,
            "вот его номер: 0501234567",
            &empty,
            false,
            false,
            2,
        ));
        assert!(should_apply_ai_verdict(
            &dox,
            "скинь его домашний адрес",
            &empty,
            false,
            false,
            2,
        ));
        assert!(should_apply_ai_verdict(
            &dox,
            "он живет на улице Ленина 5",
            &empty,
            false,
            false,
            2,
        ));

        let sexism = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Сексизм: гендерное унижение".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(&sexism, "ты женщина", &empty, false, false, 2));
        assert!(should_apply_ai_verdict(
            &sexism,
            "все бабы дуры",
            &empty,
            false,
            false,
            2,
        ));
        assert!(should_apply_ai_verdict(
            &sexism,
            "бабы должны сидеть дома",
            &empty,
            false,
            false,
            2,
        ));
        assert!(!should_apply_ai_verdict(&sexism, "мужики, кто в баню?", &empty, false, false, 2));

        let nsfw = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "18+ контент: порнография".to_string(),
            confidence: 0.99,
        };
        assert!(!should_apply_ai_verdict(&nsfw, "секс", &empty, false, false, 2));
        assert!(should_apply_ai_verdict(
            &nsfw,
            "продам интим-фото, пиши в лс",
            &empty,
            false,
            false,
            2,
        ));
        assert!(should_apply_ai_verdict(&nsfw, "скинь интим", &empty, false, false, 2));
    }

    #[test]
    fn test_newbie_regular_and_category_tuning() {
        let mut chat = ManagedChat::default();
        assert_eq!(compute_effective_sensitivity(&chat, false, 2), 3);
        assert_eq!(compute_effective_sensitivity(&chat, false, 45), 1);
        assert_eq!(compute_effective_sensitivity(&chat, true, 1), 1);

        let empty = ExtractedMessageMeta::default();
        let nsfw_verdict = groq::AiVerdict {
            violation: true,
            severity: "delete_only".to_string(),
            reason: "Контент 18+ порно".to_string(),
            confidence: 0.86,
        };
        assert!(evaluate_ai_verdict_with_chat_tuning(&nsfw_verdict, "продам порно, пиши", &empty, false, false, 2, &chat));

        chat.ai_cat_nsfw = "off".to_string();
        assert!(!evaluate_ai_verdict_with_chat_tuning(&nsfw_verdict, "продам порно, пиши", &empty, false, false, 2, &chat));

        chat.ai_cat_nsfw = "normal".to_string();
        chat.custom_ai_whitelist_words = vec!["овервотч".to_string()];
        assert!(!evaluate_ai_verdict_with_chat_tuning(&nsfw_verdict, "в овервотч жесткий скин", &empty, false, false, 2, &chat));
    }

    #[test]
    fn test_vision_album_is_flagged_and_collects_all_message_ids() {
        let chat_id = -990001;
        let group_id = "album_unit_test_1";
        let (flagged, ids) = register_vision_album_message(chat_id, group_id, 10);
        assert!(!flagged);
        assert_eq!(ids, vec![10]);
        let (flagged, ids) = register_vision_album_message(chat_id, group_id, 11);
        assert!(!flagged);
        assert_eq!(ids, vec![10, 11]);

        let (first, ids) = mark_vision_album_violation(chat_id, group_id, 11);
        assert!(first, "первый нарушитель должен запустить удаление альбома");
        assert_eq!(ids, vec![10, 11]);

        // Следующий кадр того же альбома приходит позже — он уже помечен.
        let (flagged, ids) = register_vision_album_message(chat_id, group_id, 12);
        assert!(flagged);
        assert_eq!(ids, vec![10, 11, 12]);
        let (first, _) = mark_vision_album_violation(chat_id, group_id, 12);
        assert!(!first, "повторный кадр не должен запускать второе наказание");

        // Другой альбом не затронут.
        let (flagged, ids) = register_vision_album_message(chat_id, "album_unit_test_2", 20);
        assert!(!flagged);
        assert_eq!(ids, vec![20]);
    }
}
