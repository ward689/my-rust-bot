use crate::db::{Database, SnakeGame};
use rand::Rng;
use teloxide::prelude::*;
use crate::auto_delete::AutoDeleteSendExt;
use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup, Message, ParseMode, UserId};

pub async fn handle_game_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    sub: Option<String>,
) -> ResponseResult<()> {
    let user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    // Cooldown removed upon request (no delay)

    match sub.as_deref() {
        Some("dice") | Some("кубик") => {
            let _ = bot.send_dice(msg.chat.id).await;
        }
        _ => {
            // Default: Interactive Snake game
            start_snake_game(bot, msg, db, user.id.0).await?;
        }
    }

    Ok(())
}

pub async fn start_snake_game(bot: &Bot, msg: &Message, db: &Database, user_id: u64) -> ResponseResult<()> {
    start_snake_game_in_chat(bot, msg.chat.id, db, user_id).await
}

pub async fn start_snake_game_in_chat(bot: &Bot, chat_id: teloxide::types::ChatId, db: &Database, user_id: u64) -> ResponseResult<()> {
    let initial_game = SnakeGame {
        snake: vec![(2, 2), (2, 1)],
        food: (1, 1),
        score: 0,
        user_id,
        game_over: false,
    };

    let board = render_snake_board(&initial_game);
    let keyboard = get_snake_keyboard();

    let sent = bot
        .send_message_auto(chat_id, board)
        .parse_mode(ParseMode::Html)
        .reply_markup(keyboard)
        .await?;

    db.save_snake_game(sent.id.0, initial_game).await;
    Ok(())
}

pub fn render_snake_board(game: &SnakeGame) -> String {
    let mut grid = vec![vec!["⬛"; 5]; 5];

    // Place food
    if game.food.0 >= 0 && game.food.0 < 5 && game.food.1 >= 0 && game.food.1 < 5 {
        grid[game.food.0 as usize][game.food.1 as usize] = "🍎";
    }

    // Place snake body
    for (i, &(r, c)) in game.snake.iter().enumerate() {
        if r >= 0 && r < 5 && c >= 0 && c < 5 {
            grid[r as usize][c as usize] = if i == 0 { "🟢" } else { "🟩" };
        }
    }

    let mut out = format!("🐍 <b>[МИНИ-ИГРА: ЗМЕЙКА]</b>\nОчки: <b>{}</b>\n\n", game.score);
    for row in grid {
        out.push_str(&row.join(""));
        out.push('\n');
    }

    if game.game_over {
        out.push_str("\n💥 <b>ИГРА ОКОНЧЕНА!</b> Змейка врезалась в стену или хвост.");
    }

    out
}

pub fn get_snake_keyboard() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(" ", "noop"),
            InlineKeyboardButton::callback("⬆️", "snake_up"),
            InlineKeyboardButton::callback(" ", "noop"),
        ],
        vec![
            InlineKeyboardButton::callback("⬅️", "snake_left"),
            InlineKeyboardButton::callback("⬇️", "snake_down"),
            InlineKeyboardButton::callback("➡️", "snake_right"),
        ],
    ])
}

pub async fn handle_war_cmd(
    bot: &Bot,
    msg: &Message,
    _db: &Database,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let attacker = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    // Cooldown removed upon request (no delay)

    let target_user = if let Some(reply) = msg.reply_to_message() {
        reply.from.clone()
    } else if let Some(id) = target_id {
        Some(teloxide::types::User {
            id: UserId(id),
            is_bot: false,
            first_name: format!("ID:{}", id),
            last_name: None,
            username: target_username.clone(),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        })
    } else if let Some(un) = target_username {
        Some(teloxide::types::User {
            id: UserId(0),
            is_bot: false,
            first_name: format!("@{}", un),
            last_name: None,
            username: Some(un),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        })
    } else {
        None
    };

    let target = match target_user {
        Some(t) => t,
        None => {
            let _ = bot.send_message_auto(msg.chat.id, "⚔️ Чтобы объявить войну, ответьте на сообщение врага командой <code>/war</code> или укажите <code>/war @username</code>!").parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    if target.id == attacker.id {
        let _ = bot.send_message_auto(msg.chat.id, "🤡 Вы не можете объявить войну самому себе, шизофрения до добра не доведет.").await;
        return Ok(());
    }

    let (final_atk, def_roll, crit) = {
        let mut rng = rand::thread_rng();
        let atk_roll: u32 = rng.gen_range(30..=100);
        let def_roll: u32 = rng.gen_range(30..=100);
        let crit = rng.gen_bool(0.25);
        let final_atk = if crit { atk_roll * 2 } else { atk_roll };
        (final_atk, def_roll, crit)
    };

    let text = if final_atk >= def_roll {
        let crit_str = if crit { "\n💥 <b>КРИТИЧЕСКИЙ УДАР ТИТАНА!</b>" } else { "" };
        format!(
            "⚔️ <b>[ВОЙНА НАЧАЛАСЬ!]</b>\n\n\
            🤺 <b>Атакующий:</b> {}\n\
            🛡️ <b>Защитник:</b> {}\n\n\
            🗡️ Урон атаки: <b>{}</b>{}\n\
            🛡️ Защита цели: <b>{}</b>\n\n\
            🏆 <b>Победа за {}!</b> Противник разгромлен и с позором бежит с поля боя!",
            format_user_link(attacker),
            format_user_link(&target),
            final_atk,
            crit_str,
            def_roll,
            format_user_link(attacker)
        )
    } else {
        format!(
            "⚔️ <b>[ВОЙНА НАЧАЛАСЬ!]</b>\n\n\
            🤺 <b>Атакующий:</b> {}\n\
            🛡️ <b>Защитник:</b> {}\n\n\
            🗡️ Урон атаки: <b>{}</b>\n\
            🛡️ Броня цели: <b>{}</b>\n\n\
            🛡️ <b>Контратака!</b> {} отразил(а) удар щитом и сокрушил(а) нападавшего в ответ!",
            format_user_link(attacker),
            format_user_link(&target),
            final_atk,
            def_roll,
            format_user_link(&target)
        )
    };

    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    Ok(())
}

pub async fn handle_marry_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let proposer = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    if let Some(existing) = db.get_marriage(proposer.id.0).await {
        let text = format!("💍 Вы уже состоите в законном браке с <b>{}</b>! Сначала оформите развод командой <code>/divorce</code>.", existing.spouse_name);
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let target_user = if let Some(reply) = msg.reply_to_message() {
        reply.from.clone()
    } else if let Some(id) = target_id {
        Some(teloxide::types::User {
            id: UserId(id),
            is_bot: false,
            first_name: format!("ID:{}", id),
            last_name: None,
            username: target_username.clone(),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        })
    } else {
        None
    };

    let target = match target_user {
        Some(t) => t,
        None => {
            let _ = bot.send_message_auto(msg.chat.id, "💒 Чтобы сделать предложение, ответьте на сообщение второй половинки командой <code>/merry</code>!").parse_mode(ParseMode::Html).await;
            return Ok(());
        }
    };

    if target.id == proposer.id {
        let _ = bot.send_message_auto(msg.chat.id, "💔 Любить себя — это здорово, но жениться на себе в Telegram нельзя.").await;
        return Ok(());
    }

    if let Some(existing) = db.get_marriage(target.id.0).await {
        let text = format!("💔 Увы, {} уже состоит в браке с <b>{}</b>!", format_user_link(&target), existing.spouse_name);
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
        return Ok(());
    }

    let proposer_name = proposer.first_name.clone();
    db.set_proposal(target.id.0, proposer.id.0, proposer_name.clone()).await;

    let text = format!(
        "💍 <b>ПРЕДЛОЖЕНИЕ РУКИ И СЕРДЦА!</b>\n\n\
        {} сделал(а) предложение {}!\n\n\
        <i>Согласны ли вы связать свои узы в этом чате?</i>",
        format_user_link(proposer),
        format_user_link(&target)
    );

    let keyboard = InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("💍 Согласен(на)", format!("marry_accept_{}_{}", proposer.id.0, target.id.0)),
        InlineKeyboardButton::callback("💔 Отказ", format!("marry_decline_{}", target.id.0)),
    ]]);

    let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).reply_markup(keyboard).await;
    Ok(())
}

pub async fn handle_divorce_cmd(bot: &Bot, msg: &Message, db: &Database) -> ResponseResult<()> {
    let user = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    if let Some(_ex_spouse) = db.divorce(user.id.0).await {
        let text = format!("💔 <b>БРАК РАСТОРГНУТ!</b>\n{} теперь свободен(на). Половина имущества ушла боту в фонд модерации.", format_user_link(user));
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
    } else {
        let _ = bot.send_message_auto(msg.chat.id, "ℹ️ Вы не состоите в браке.").await;
    }

    Ok(())
}

pub async fn handle_glass_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let caller = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };

    let target = if let Some(reply) = msg.reply_to_message() {
        reply.from.clone()
    } else if let Some(id) = target_id {
        Some(teloxide::types::User {
            id: UserId(id),
            is_bot: false,
            first_name: format!("ID:{}", id),
            last_name: None,
            username: target_username.clone(),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        })
    } else if let Some(un) = target_username.as_ref() {
        let clean = un.trim_start_matches('@').to_lowercase();
        if let Some(uid) = db.get_user_id_by_username(&clean).await {
            Some(teloxide::types::User {
                id: UserId(uid),
                is_bot: false,
                first_name: format!("@{}", clean),
                last_name: None,
                username: Some(clean),
                language_code: None,
                is_premium: false,
                added_to_attachment_menu: false,
            })
        } else {
            None
        }
    } else {
        Some(caller.clone())
    };

    if let Some(t) = target {
        let uid = t.id.0;
        if db.is_holy_immune(uid).await {
            let target_name = format_user_link(&t);
            let text = format!(
                "👑 <b>[ОТКАЗАНО: НЕПРИКАСАЕМЫЙ]</b>\n\n\
                Участник {} обладает статусом <b>«Неприкасаемый»</b>!\n\
                🪞 Зеркало бессильно против высшей защиты.",
                target_name
            );
            let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;
            return Ok(());
        }
        db.set_glass_mode(uid, 60).await;
        let target_name = format_user_link(&t);
        let text = format!(
            "🪞 <b>[РЕЖИМ ЗЕРКАЛА АКТИВИРОВАН НА РОВНО 1 МИНУТУ]</b>\n\n\
            Цель: {}\n\
            Бот теперь пристально следит за каждым твоим словом и не оставит без жесткого ответа! 😈\n\
            <i>Ровно через 60 секунд зеркало автоматически отключится.</i>",
            target_name
        );
        let _ = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).await;

        let bot_c = bot.clone();
        let db_c = db.clone();
        let cid = msg.chat.id;
        let t_name = target_name.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            db_c.remove_glass_mode(uid).await;
            let _ = bot_c.send_message_auto(
                cid,
                format!("🪞 <b>[РЕЖИМ ЗЕРКАЛА ЗАВЕРШЕН]</b>\n1 минута истекла. Троллинг {} завершен, зеркало снято!", t_name),
            ).parse_mode(ParseMode::Html).await;
        });
    } else {
        let _ = bot.send_message_auto(msg.chat.id, "⚠️ Пользователь не найден. Укажите @username или ответьте на его сообщение командой <code>/glass</code>.").parse_mode(ParseMode::Html).await;
    }

    Ok(())
}

pub fn get_random_roast() -> &'static str {
    let roasts = [
        "Опять ты свой рот открыл, лучше бы книгу умную почитал 🤡",
        "Твое мнение очень важно для нас (на самом деле всем похуй) 💅",
        "Зеркало треснуло от такой гениальной мысли 🪞💥",
        "Ученые до сих пор исследуют феномен, как ты умудряешься писать такую дичь 🔬",
        "Брат, выдохни, даже серверная стойка устала это обрабатывать 🗿",
        "Это было сказано сильно... жаль, что абсолютно бессмысленно 🤷‍♂️",
        "С каждым твоим сообщением IQ чата падает на 5 пунктов 📉",
        "Ты сейчас попытался сострить или это был крик о помощи? 🚑",
    ];
    let mut rng = rand::thread_rng();
    roasts[rng.gen_range(0..roasts.len())]
}

fn format_user_link(user: &teloxide::types::User) -> String {
    if let Some(un) = &user.username {
        format!("@{}", un)
    } else {
        format!("<a href=\"tg://user?id={}\">{}</a>", user.id.0, user.first_name)
    }
}

pub async fn handle_snowball_cmd(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    target_username: Option<String>,
    target_id: Option<u64>,
) -> ResponseResult<()> {
    let caller = match msg.from.as_ref() {
        Some(u) => u,
        None => return Ok(()),
    };
    let caller_id = caller.id.0;
    let chat_id = msg.chat.id.0;

    // Check 30s anti-spam cooldown
    if let Err(remaining) = db.check_and_update_cooldown(caller_id, "snowball", 30).await {
        let warn = format!("⏳ <b>Перезарядка!</b> Снежок можно кинуть раз в 30 секунд. Подождите ещё {} сек.", remaining);
        if let Ok(sent_warn) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
            let bot_c = bot.clone();
            let cid = msg.chat.id;
            let mid1 = msg.id;
            let mid2 = sent_warn.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                let _ = bot_c.delete_message(cid, mid1).await;
                let _ = bot_c.delete_message(cid, mid2).await;
            });
        }
        return Ok(());
    }

    let target = if let Some(reply) = msg.reply_to_message() {
        reply.from.clone()
    } else if let Some(id) = target_id {
        Some(teloxide::types::User {
            id: UserId(id),
            is_bot: false,
            first_name: format!("ID:{}", id),
            last_name: None,
            username: target_username.clone(),
            language_code: None,
            is_premium: false,
            added_to_attachment_menu: false,
        })
    } else if let Some(un) = target_username.as_ref() {
        let clean = un.trim_start_matches('@').to_lowercase();
        if let Some(uid) = db.get_user_id_by_username(&clean).await {
            Some(teloxide::types::User {
                id: UserId(uid),
                is_bot: false,
                first_name: format!("@{}", clean),
                last_name: None,
                username: Some(clean),
                language_code: None,
                is_premium: false,
                added_to_attachment_menu: false,
            })
        } else {
            None
        }
    } else {
        None
    };

    let target_user = match target {
        Some(t) => t,
        None => {
            let warn = "🎯 <b>Укажите жертву для снежка!</b>\nОтветьте на сообщение участника или укажите: <code>апекс снежок @username</code>";
            if let Ok(sent) = bot.send_message_auto(msg.chat.id, warn).parse_mode(ParseMode::Html).disable_notification(true).await {
                let bot_c = bot.clone();
                let cid = msg.chat.id;
                let mid1 = msg.id;
                let mid2 = sent.id;
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    let _ = bot_c.delete_message(cid, mid1).await;
                    let _ = bot_c.delete_message(cid, mid2).await;
                });
            }
            return Ok(());
        }
    };

    if target_user.id.0 == caller_id {
        let self_throw = "🤦‍♂️ Вы слепили снежок, замахнулись и уронили его себе за шиворот! Морозно...";
        if let Ok(sent) = bot.send_message_auto(msg.chat.id, self_throw).parse_mode(ParseMode::Html).disable_notification(true).await {
            let bot_c = bot.clone();
            let cid = msg.chat.id;
            let mid1 = msg.id;
            let mid2 = sent.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                let _ = bot_c.delete_message(cid, mid1).await;
                let _ = bot_c.delete_message(cid, mid2).await;
            });
        }
        return Ok(());
    }

    let caller_str = format_user_link(caller);
    let target_str = format_user_link(&target_user);

    if db.is_holy_immune(target_user.id.0).await || db.has_snow_shield(target_user.id.0).await {
        let shield_text = format!(
            "🛡️ {} запустил снежок в {}, но у цели активен <b>статус «Неприкасаемый» / Снежный щит</b>! ❄️\nСнежок бессильно разбился о сияющий купол.",
            caller_str, target_str
        );
        if let Ok(sent) = bot.send_message_auto(msg.chat.id, shield_text).parse_mode(ParseMode::Html).disable_notification(true).await {
            let bot_c = bot.clone();
            let cid = msg.chat.id;
            let mid1 = msg.id;
            let mid2 = sent.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let _ = bot_c.delete_message(cid, mid1).await;
                let _ = bot_c.delete_message(cid, mid2).await;
            });
        }
        return Ok(());
    }

    let roll = {
        let mut rng = rand::thread_rng();
        rng.gen_range(0..100)
    };

    let text = if roll < 25 {
        // Miss
        format!(
            "❄️ {} слепил крепкий снежок и запустил в {}!\n💨 <b>Мимо!</b> Снежок пролетел со свистом мимо уха и врезался в сугроб.",
            caller_str, target_str
        )
    } else if roll < 80 {
        // Normal hit
        db.freeze_snow_user(chat_id, target_user.id.0, 120).await;
        db.record_snow_hit(caller_id).await;
        format!(
            "❄️ <b>ТОЧНОЕ ПОПАДАНИЕ!</b> 🎯\n{} влепил снежком прямо в куртку {}!\n🥶 <b>Жертва замерзает на 2 минуты!</b> (Каждое сообщение покрывается льдом)",
            caller_str, target_str
        )
    } else {
        // Critical headshot
        db.freeze_snow_user(chat_id, target_user.id.0, 120).await;
        db.record_snow_hit(caller_id).await;
        format!(
            "💥 <b>КРИТИЧЕСКИЙ ХЕДШОТ!</b> 🧊\n{} запустил увесистую ледышку прямо в лоб {}!\n🥶 <b>Глубокая заморозка на 2 минуты!</b> Все сообщения трясутся от холода.",
            caller_str, target_str
        )
    };

    if let Ok(sent) = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).disable_notification(true).await {
        let bot_c = bot.clone();
        let cid = msg.chat.id;
        let mid_user = msg.id;
        let mid_bot = sent.id;
        // Auto-cleanup both messages after exactly 30 seconds
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = bot_c.delete_message(cid, mid_user).await;
            let _ = bot_c.delete_message(cid, mid_bot).await;
        });
    }

    Ok(())
}

pub async fn handle_snowtop_cmd(bot: &Bot, msg: &Message, db: &Database) -> ResponseResult<()> {
    let top = db.get_snow_top().await;
    let mut text = String::from("🏆 <b>[ТОП СНАЙПЕРОВ СНЕЖНОЙ БИТВЫ ❄️]</b>\n─────────────────────────────\n");
    if top.is_empty() {
        text.push_str("<i>Снежная битва ещё не началась. Слепите первый снежок: <code>апекс снежок @user</code></i>\n");
    } else {
        for (i, (uid, hits)) in top.iter().enumerate() {
            let medal = match i {
                0 => "🥇",
                1 => "🥈",
                2 => "🥉",
                _ => "🎯",
            };
            text.push_str(&format!("{}. {} <a href=\"tg://user?id={}\">ID:{}</a> — <b>{}</b> попаданий ❄️\n", i + 1, medal, uid, uid, hits));
        }
    }
    text.push_str("─────────────────────────────\n<i>Кинуть снежок: <code>апекс снежок @user</code></i>");

    if let Ok(sent) = bot.send_message_auto(msg.chat.id, text).parse_mode(ParseMode::Html).disable_notification(true).await {
        let bot_c = bot.clone();
        let cid = msg.chat.id;
        let mid1 = msg.id;
        let mid2 = sent.id;
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = bot_c.delete_message(cid, mid1).await;
            let _ = bot_c.delete_message(cid, mid2).await;
        });
    }

    Ok(())
}
