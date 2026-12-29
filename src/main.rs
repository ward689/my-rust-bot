mod advent;
mod admin_ai;
mod ai_accuracy;
mod apex_id;
mod auto_delete;
mod brain;
mod birthdays;
mod casino;
mod commander;
mod child_safety;
mod config;
mod ideas;
mod db;
mod deobfuscate;
mod events;
mod games;
mod grinch;
mod groq;
mod handlers;
mod kino;
mod logger;
mod market;
mod parser;
mod profile;
mod reputation;
mod safelink;
mod snowshop;
mod translator;
mod winter;

use config::Config;
use db::Database;
use auto_delete::AutoDeleteSendExt;
use handlers::callback::handle_callback_query;
use handlers::group::{handle_group_edited_message, handle_group_message};
use handlers::private::handle_private_message;
use teloxide::dispatching::UpdateFilterExt;
use teloxide::prelude::*;
use teloxide::types::Update;

fn main() {
    let _ = dotenvy::dotenv();
    env_logger::init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(16 * 1024 * 1024)
        .build()
        .expect("Failed to build Tokio runtime");

    runtime.block_on(async_main());
}

async fn async_main() {
    log::info!("Starting Apex Moderation Bot...");

    tokio::spawn(async {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let port = std::env::var("PORT").unwrap_or_else(|_| "10000".to_string());
        let listener = TcpListener::bind(format!("0.0.0.0:{}", port))
            .await
            .expect("Failed to bind port");

        loop {
            if let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK";
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        }
    });

    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Configuration error: {}", e);
            std::process::exit(1);
        }
    };

    let default_owner = cfg.owners.first().copied().unwrap_or(0);
    let state_path = std::env::var("APEX_STATE_PATH")
        .unwrap_or_else(|_| "data/apex_state.json".to_string());
    let db = Database::load_or_create(
        &state_path,
        default_owner,
        cfg.default_chat_id,
    );
    log::info!("State file: {}", state_path);
    if db.migrate_ai_feedback_policy_v2().await {
        log::info!("AI feedback memory reset: old poisoned examples removed");
    }

    // Страховочное автосохранение: даже если какой-то код изменил данные
    // без явного save(), снимок всё равно уйдёт на диск в течение 15 секунд.
    let db_autosave = db.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            db_autosave.save().await;
        }
    });

    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("Failed to build HTTP client");

    let bot = Bot::with_client(&cfg.teloxide_token, http_client.clone());
    let mut attempt = 0;
    let me = loop {
        attempt += 1;
        match bot.get_me().await {
            Ok(info) => break info,
            Err(e) => {
                log::warn!(
                    "Telegram connect attempt {} failed: {}. Retrying in 3s...",
                    attempt,
                    e
                );
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        }
    };
    log::info!("Bot @{} successfully connected!", me.username());
    auto_delete::start_worker(bot.clone(), db.clone(), cfg.log_channel_id);

    // Короткое видимое меню: только основные команды. Остальное — в /help боту в ЛС.
    let bot_commands = vec![
        teloxide::types::BotCommand::new("start", "Старт"),
        teloxide::types::BotCommand::new("help", "Помощь"),
        teloxide::types::BotCommand::new("translate", "Переводчик"),
        teloxide::types::BotCommand::new("brain", "AI Brain"),
        teloxide::types::BotCommand::new("profile", "Профиль"),
        teloxide::types::BotCommand::new("apex", "Apex Commander"),
        teloxide::types::BotCommand::new("id", "Apex ID"),
        teloxide::types::BotCommand::new("event", "События"),
        teloxide::types::BotCommand::new("market", "Маркет титулов"),
        teloxide::types::BotCommand::new("thanks", "Спасибо"),
        teloxide::types::BotCommand::new("casino", "Казино"),
        teloxide::types::BotCommand::new("advent", "Адвент"),
        teloxide::types::BotCommand::new("shop", "Магазин"),
        teloxide::types::BotCommand::new("snowshop", "Снежная лавка"),
        teloxide::types::BotCommand::new("grinch", "Гринч"),
        teloxide::types::BotCommand::new("santa", "Дед Мороз"),
        teloxide::types::BotCommand::new("game", "Игры"),
    ];
    if let Err(e) = bot.set_my_commands(bot_commands).await {
        log::warn!("Failed to set Telegram command menu: {}", e);
    }

    let startup_notice = format!(
        "🚀 <b>Apex запущен</b>\n👤 @{}",
        me.username()
    );
    let _ = logger::log_system_event(&bot, cfg.log_channel_id, &startup_notice).await;

    // Resolve human-readable titles/usernames for whitelisted channels
    {
        let bot_sync = bot.clone();
        let db_sync = db.clone();
        let client_sync = http_client.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            handlers::group::sync_all_whitelisted_channels(&bot_sync, &db_sync, &client_sync).await;
        });
    }

    // Background 24h Auto-Backup task
    let db_backup = db.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            interval.tick().await;
            let chats = db_backup.get_chats().await;
            for c in chats {
                if db_backup.is_auto_backup_enabled(c.id).await {
                    let now = chrono::Utc::now().timestamp();
                    let should_snap = match db_backup.get_chat_snapshot(c.id).await {
                        Some(snap) => now - snap.created_at >= 86400,
                        None => true,
                    };
                    if should_snap {
                        db_backup.create_chat_snapshot(c.id).await;
                    }
                }
            }
        }
    });

    // 🎄 Операция «Гринч»: 360 загадок (23–31 декабря, UTC+2) и амнистия 1 января 2027.
    let bot_grinch = bot.clone();
    let db_grinch = db.clone();
    let cfg_grinch = cfg.clone();
    tokio::spawn(async move {
        grinch::run_scheduler(bot_grinch, db_grinch, cfg_grinch).await;
    });

    let bot_casino = bot.clone();
    let db_casino = db.clone();
    tokio::spawn(async move {
        casino::run_scheduler(bot_casino, db_casino).await;
    });

    // Background Rules Reminder (15 mins after join if rules not accepted)
    let db_rules = db.clone();
    let bot_rules = bot.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            interval.tick().await;
            let reminders = db_rules.get_unaccepted_users_for_reminder().await;
            for (cid, uid, _msg_id) in reminders {
                let reminder_text = format!(
                    "⚠️ <a href=\"tg://user?id={}\">Участник</a>, вы не приняли правила сообщества!\n\n\
                    📖 <b>Правила:</b> <a href=\"https://graph.org/Pravila-soobshchestva-09-02\">Ознакомиться</a>\n\n\
                    <i>Без этого ты не сможешь использовать полностью чат! (отправка ссылок, фото, видео и кружков временно заблокирована)</i>",
                    uid
                );
                let rules_kb = teloxide::types::InlineKeyboardMarkup::new(vec![
                    vec![
                        teloxide::types::InlineKeyboardButton::callback(
                            "🤝 Принимаю правила чата",
                            format!("accept_rules_{}_{}", uid, cid),
                        ),
                    ],
                    vec![teloxide::types::InlineKeyboardButton::url(
                        "📖 Читать правила",
                        "https://graph.org/Pravila-soobshchestva-09-02".parse().unwrap(),
                    )],
                ]);
                let _ = bot_rules
                    .send_message_auto(teloxide::types::ChatId(cid), reminder_text)
                    .parse_mode(teloxide::types::ParseMode::Html)
                    .reply_markup(rules_kb)
                    .disable_notification(true)
                    .await;
                db_rules.mark_rules_reminder_sent(cid, uid).await;
            }
        }
    });

    // Background Timed Announcements Cleanup
    let db_announce = db.clone();
    let bot_announce = bot.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
        loop {
            interval.tick().await;
            let expired = db_announce.get_expired_announcements().await;
            for a in expired {
                let _ = bot_announce
                    .unpin_chat_message(teloxide::types::ChatId(a.chat_id))
                    .message_id(teloxide::types::MessageId(a.message_id))
                    .await;
                let _ = bot_announce
                    .delete_message(
                        teloxide::types::ChatId(a.chat_id),
                        teloxide::types::MessageId(a.message_id),
                    )
                    .await;
                db_announce.remove_timed_announcement(a.chat_id, a.message_id).await;
            }
        }
    });

    // Background Winter Event Scheduler
    let db_winter = db.clone();
    let bot_winter = bot.clone();
    tokio::spawn(async move {
        use chrono::{Datelike, Timelike};

        let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            interval.tick().await;
            let now_local = chrono::Local::now();
            if now_local.month() != 12 {
                continue;
            }
            let now_ts = chrono::Utc::now().timestamp();
            let chats = db_winter.get_chats().await;

            if now_local.day() == 31 && now_local.hour() == 23 && now_local.minute() >= 55 {
                let top = db_winter.get_winter_leaderboard(5).await;
                let mut top_lines = String::new();
                for (idx, (uid, pts, uname, fname)) in top.iter().enumerate() {
                    let medal = match idx {
                        0 => "👑",
                        1 => "🥈",
                        2 => "🥉",
                        _ => "•",
                    };
                    let label = uname
                        .as_ref()
                        .map(|u| format!("@{}", u))
                        .or_else(|| fname.clone())
                        .unwrap_or_else(|| format!("ID {}", uid));
                    let title_note = if idx == 0 {
                        " — <b>Титул: Легенда Зимы 2027</b>"
                    } else {
                        ""
                    };
                    top_lines.push_str(&format!(
                        "{} {} — <code>{}</code> ❄️{}\n",
                        medal, label, pts, title_note
                    ));
                }
                if top_lines.is_empty() {
                    top_lines.push_str("<i>Все участники молодцы!</i>\n");
                }
                let finale_text = format!(
                    "🥂 <b>С НОВЫМ 2027 ГОДОМ! · ИТОГИ ДЕКАБРЯ</b> 🎆\n\
                    ───────────────────────\n\
                    🍾 Куранты вот-вот пробьют полночь! Дед Мороз благодарит весь чат за атмосферу.\n\n\
                    🏆 <b>Лучшие участники зимнего сезона:</b>\n{}\n\
                    ✨ <i>Желаем счастья, здоровья и ярких побед в новом году!</i>",
                    top_lines
                );
                for c in &chats {
                    if db_winter.claim_winter_finale(c.id).await {
                        let _ = bot_winter
                            .send_message_auto(teloxide::types::ChatId(c.id), finale_text.clone())
                            .parse_mode(teloxide::types::ParseMode::Html)
                            .await;
                    }
                }
                continue;
            }

            if !(10..=23).contains(&now_local.hour()) {
                continue;
            }
            for c in chats {
                if !db_winter.should_trigger_winter_event(c.id, now_ts, 21600).await {
                    continue;
                }
                db_winter.mark_winter_event_triggered(c.id, now_ts).await;
                let seed = (now_ts as u64).wrapping_add(c.id.unsigned_abs());
                if seed % 2 == 0 {
                    crate::winter::post_raid(&bot_winter, &db_winter, c.id, now_ts).await;
                } else {
                    crate::winter::post_riddle(&bot_winter, &db_winter, c.id, now_ts).await;
                }
            }
        }
    });

    // 📅 Apex Events: напоминания за час до события.
    tokio::spawn(crate::events::run_scheduler(bot.clone(), db.clone()));
    // 🎂 Дни рождения: утренние поздравления и награды.
    tokio::spawn(crate::birthdays::run_scheduler(bot.clone(), db.clone()));

    let handler = dptree::entry()
        .branch(
            Update::filter_message()
                .branch(
                    dptree::filter(|msg: Message| msg.chat.is_group() || msg.chat.is_supergroup())
                        .endpoint(dispatch_group_message),
                )
                .branch(
                    dptree::filter(|msg: Message| msg.chat.is_private())
                        .endpoint(dispatch_private_message),
                ),
        )
        .branch(
            Update::filter_edited_message().branch(
                dptree::filter(|msg: Message| msg.chat.is_group() || msg.chat.is_supergroup())
                    .endpoint(dispatch_group_edited_message),
            ),
        )
        .branch(Update::filter_callback_query().endpoint(dispatch_callback_query))
        .branch(Update::filter_pre_checkout_query().endpoint(dispatch_pre_checkout_query));

    loop {
        let mut dispatcher = Dispatcher::builder(bot.clone(), handler.clone())
            .dependencies(dptree::deps![db.clone(), cfg.clone(), http_client.clone()])
            .enable_ctrlc_handler()
            .build();

        log::info!("Apex dispatcher starting polling loop...");
        dispatcher.dispatch().await;
        log::warn!("Apex dispatcher stopped or disconnected, restarting in 3 seconds...");
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

async fn dispatch_group_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    tokio::spawn(async move {
        if let Err(e) = handle_group_message(bot, msg, db, cfg, http_client).await {
            log::error!("Error in group message handler: {:?}", e);
        }
    });
    Ok(())
}

async fn dispatch_private_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    tokio::spawn(async move {
        if let Err(e) = handle_private_message(bot, msg, db, cfg, http_client).await {
            log::error!("Error in private message handler: {:?}", e);
        }
    });
    Ok(())
}

async fn dispatch_callback_query(
    bot: Bot,
    q: teloxide::types::CallbackQuery,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    tokio::spawn(async move {
        if let Err(e) = handle_callback_query(bot, q, db, cfg, http_client).await {
            log::error!("Error in callback query handler: {:?}", e);
        }
    });
    Ok(())
}

async fn dispatch_group_edited_message(
    bot: Bot,
    msg: Message,
    db: Database,
    cfg: Config,
    http_client: reqwest::Client,
) -> ResponseResult<()> {
    tokio::spawn(async move {
        if let Err(e) = handle_group_edited_message(bot, msg, db, cfg, http_client).await {
            log::error!("Error in group edited message handler: {:?}", e);
        }
    });
    Ok(())
}

async fn dispatch_pre_checkout_query(
    bot: Bot,
    q: teloxide::types::PreCheckoutQuery,
) -> ResponseResult<()> {
    tokio::spawn(async move {
        let _ = bot.answer_pre_checkout_query(q.id, true).await;
    });
    Ok(())
}

pub async fn log_to_channel(bot: &Bot, msg: &str) {
    let chat_id_str = match std::env::var("LOG_CHAT_ID") {
        Ok(v) => v,
        Err(_) => return,
    };
    let chat_id: i64 = match chat_id_str.parse() {
        Ok(id) => id,
        Err(_) => return,
    };

    let text = if msg.len() > 4000 { &msg[..4000] } else { msg };
    let _ = bot.send_message_auto(teloxide::types::ChatId(chat_id), text).await;
}
