mod advent;
mod config;
mod db;
mod deobfuscate;
mod games;
mod grinch;
mod groq;
mod handlers;
mod kino;
mod logger;
mod parser;
mod snowshop;

use config::Config;
use db::Database;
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

    // Видимое меню команд Telegram. /advent должен быть на виду у всех.
    let bot_commands = vec![
        teloxide::types::BotCommand::new("start", "🏠 Главное меню"),
        teloxide::types::BotCommand::new("help", "📖 Справка по командам"),
        teloxide::types::BotCommand::new("advent", "🎄 Адвент-календарь (24–31 декабря)"),
        teloxide::types::BotCommand::new("shop", "🛒 Магазин за коины"),
        teloxide::types::BotCommand::new("snowshop", "❄️ Снежная лавка за снежинки"),
        teloxide::types::BotCommand::new("grinch", "😈 Операция «Гринч»"),
        teloxide::types::BotCommand::new("santa", "🎅 Дед Мороз и зимний топ"),
        teloxide::types::BotCommand::new("cookie", "🥠 Печенье с предсказанием"),
        teloxide::types::BotCommand::new("bonus", "🎁 Ежедневный бонус"),
        teloxide::types::BotCommand::new("balance", "💰 Мой баланс"),
        teloxide::types::BotCommand::new("game", "🎮 Играть: Змейка и Кости"),
    ];
    if let Err(e) = bot.set_my_commands(bot_commands).await {
        log::warn!("Failed to set Telegram command menu: {}", e);
    }

    let startup_notice = format!(
        "🚀 <b>Апекс успешно запущен и готов к работе!</b>\n\n\
        👤 <b>Профиль:</b> @{}\n\
        🆔 <b>ID:</b> <code>{}</code>\n\
        🛡️ <b>Фильтрация чата:</b> Активна\n\
        🎙️ <b>Сканирование войсов/кружков:</b> Активно\n\
        💥 <b>Anti-Nuke защита:</b> В строю\n\
        🎮 <b>Модули:</b> Музыка, Кино, Игры, Ёлка",
        me.username(),
        me.id.0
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

    // 🎄 Операция «Гринч»: 300 загадок (23–31 декабря, UTC+2) и амнистия 1 января 2027.
    let bot_grinch = bot.clone();
    let db_grinch = db.clone();
    let cfg_grinch = cfg.clone();
    tokio::spawn(async move {
        grinch::run_scheduler(bot_grinch, db_grinch, cfg_grinch).await;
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
                    .send_message(teloxide::types::ChatId(cid), reminder_text)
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
        const RIDDLES: &[(&str, &[&str])] = &[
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
        const TOASTS: &[&str] = &[
            "Пусть в новом году баны обходят стороной, а в кошельке звенят коины!",
            "Поднимаем бокалы за адекватный чат, топовый актив и ноль токсичности!",
            "С наступающим! Желаем тёплой компании, удачи и жирных дропов!",
            "За друзей в чате, крепкий вайб и только хорошие новости в новом году!",
        ];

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
                            .send_message(teloxide::types::ChatId(c.id), finale_text.clone())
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
                    let gift_id = format!("{}_{}", c.id.unsigned_abs(), now_ts);
                    db_winter.create_santa_gift(gift_id.clone(), c.id, 75, 10, 5).await;
                    let toast = TOASTS[(seed as usize) % TOASTS.len()];
                    let text = format!(
                        "🎅 <b>ВНЕЗАПНЫЙ РЕЙД ДЕДА МОРОЗА!</b> 🌲\n\
                        ───────────────────────\n\
                        🥂 <i>{}</i>\n\n\
                        🎁 <b>Дроп подарков:</b> первые <b>5</b> участников получат <code>+75 🪙</code> и <code>+10 ❄️</code>!",
                        toast
                    );
                    let kb = teloxide::types::InlineKeyboardMarkup::new(vec![vec![
                        teloxide::types::InlineKeyboardButton::callback(
                            "🎁 Забрать подарок",
                            format!("santa_gift_{}", gift_id),
                        ),
                    ]]);
                    let _ = bot_winter
                        .send_message(teloxide::types::ChatId(c.id), text)
                        .parse_mode(teloxide::types::ParseMode::Html)
                        .reply_markup(kb)
                        .await;
                } else {
                    let (q, ans) = RIDDLES[(seed as usize) % RIDDLES.len()];
                    let text = format!(
                        "🎅 <b>ЗАГАДКА ДЕДА МОРОЗА</b> ❓\n\
                        ───────────────────────\n\
                        ❄️ <i>{}</i>\n\n\
                        🏆 Первый, кто напишет правильный ответ в чат, получит <code>+15 ❄️</code> и <code>+100 🪙</code>!",
                        q
                    );
                    match bot_winter
                        .send_message(teloxide::types::ChatId(c.id), text)
                        .parse_mode(teloxide::types::ParseMode::Html)
                        .await
                    {
                        Ok(sent) => {
                            let riddle = db::ActiveSantaRiddle {
                                question: q.to_string(),
                                answers: ans.iter().map(|s| s.to_string()).collect(),
                                reward_points: 15,
                                reward_coins: 100,
                                created_at: now_ts,
                                message_id: sent.id.0,
                            };
                            db_winter.set_active_santa_riddle(c.id, riddle).await;
                        }
                        Err(e) => {
                            log::warn!("Santa riddle send failed in chat {}: {}", c.id, e);
                        }
                    }
                }
            }
        }
    });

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
    let _ = bot.send_message(teloxide::types::ChatId(chat_id), text).await;
}
