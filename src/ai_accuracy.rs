//! 🎯 AI accuracy: команда `/ai_missed` и контроль качества модерации.
//!
//! Админ отвечает на сообщение, которое ИИ пропустил, командой `/ai_missed`
//! (можно добавить короткую пометку). Текст попадает в отдельную память
//! пропусков, в лог-канал и в промпт как осторожный положительный пример.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::Database;
use crate::handlers::group::{format_user, html_escape, is_group_admin_or_owner};
use crate::logger;
use teloxide::prelude::*;
use teloxide::types::{ChatId, ParseMode};

async fn send_admin_notice(
    bot: &Bot,
    user_id: u64,
    chat_id: i64,
    text: String,
) -> bool {
    if bot
        .send_message_auto(ChatId(user_id as i64), text.clone())
        .parse_mode(ParseMode::Html)
        .await
        .is_ok()
    {
        return true;
    }
    bot.send_message_auto(ChatId(chat_id), text)
        .parse_mode(ParseMode::Html)
        .await
        .is_ok()
}

/// Обрабатывает `/ai_missed` или `!ai_missed` в группе (ответом на сообщение).
/// Возвращает false, если это не команда.
pub async fn handle_ai_missed_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    cfg: &Config,
) -> bool {
    let text = msg.text().unwrap_or("").trim();
    let lower = text.to_lowercase();
    if !(lower.starts_with("/ai_missed") || lower.starts_with("!ai_missed")) {
        return false;
    }
    let Some(from_user) = msg.from.as_ref() else {
        return false;
    };
    let chat_id = msg.chat.id.0;
    if !(msg.chat.is_group() || msg.chat.is_supergroup()) {
        return false;
    }

    // Всё после команды (и возможного @botname) считаем пометкой админа.
    let mut rest = text
        .strip_prefix("/ai_missed")
        .or_else(|| text.strip_prefix("!ai_missed"))
        .unwrap_or("")
        .trim();
    if rest.starts_with('@') {
        let after_mention = rest
            .split_once(char::is_whitespace)
            .map(|(_, tail)| tail.trim())
            .unwrap_or("");
        rest = after_mention;
    }
    let note = if rest.is_empty() {
        "Подтверждено администратором".to_string()
    } else {
        rest.chars().take(200).collect::<String>()
    };

    let is_adm = is_group_admin_or_owner(bot, db, cfg, from_user.id.0, chat_id).await;
    if !is_adm {
        let _ = bot
            .send_message_auto(ChatId(chat_id), "⛔ Команда только для администраторов.")
            .parse_mode(ParseMode::Html)
            .await;
        return true;
    }

    let _ = bot.delete_message(msg.chat.id, msg.id).await;

    let Some(reply) = msg.reply_to_message() else {
        send_admin_notice(
            bot,
            from_user.id.0,
            chat_id,
            "🎯 <b>Как пользоваться:</b> ответь этой командой на сообщение, которое ИИ пропустил.\n\
            Например: <code>/ai_missed сексизм</code>.\n\
            Текст уйдёт в лог-канал и в память обучения ИИ."
                .to_string(),
        )
        .await;
        return true;
    };

    let target_text = reply
        .text()
        .or_else(|| reply.caption())
        .unwrap_or("")
        .trim()
        .to_string();
    if target_text.is_empty() {
        send_admin_notice(
            bot,
            from_user.id.0,
            chat_id,
            "⚠️ У сообщения нет текста или подписи — такой пример нельзя добавить в обучение ИИ."
                .to_string(),
        )
        .await;
        return true;
    }
    if reply.from.as_ref().map(|u| u.is_bot).unwrap_or(false) {
        send_admin_notice(
            bot,
            from_user.id.0,
            chat_id,
            "⚠️ Это сообщение бота — оно не может быть нарушением участника."
                .to_string(),
        )
        .await;
        return true;
    }

    let added = db
        .add_ai_missed_example(chat_id, &target_text, &note, from_user.id.0)
        .await;

    let chat_title = msg.chat.title().unwrap_or("Чат");
    let reporter_html = format_user(from_user);
    let log_channel = db.get_log_channel(cfg.log_channel_id).await;
    logger::log_ai_missed(
        bot,
        log_channel,
        chat_title,
        &reporter_html,
        &target_text,
        &note,
    )
    .await;

    let preview: String = target_text.chars().take(120).collect();
    let mut confirmation = format!(
        "🎯 <b>Пропуск ИИ зафиксирован</b>\n\
        <i>{}</i>{}",
        html_escape(&preview),
        if target_text.chars().count() > 120 { "…" } else { "" }
    );
    if added {
        confirmation.push_str("\n\nТекст добавлен в память обучения (последние 15 пропусков учитываются в промпте).");
    } else {
        confirmation.push_str("\n\nНе удалось сохранить пример — проверь текст сообщения.");
    }
    if !rest.is_empty() {
        confirmation.push_str(&format!("\n<b>Пометка:</b> <i>{}</i>", html_escape(rest)));
    }
    send_admin_notice(bot, from_user.id.0, chat_id, confirmation).await;
    true
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    #[derive(serde::Deserialize)]
    struct EvalCase {
        text: String,
        violation: bool,
        severity: String,
        note: String,
    }

    fn load_corpus() -> Vec<EvalCase> {
        let raw = include_str!("../assets/ai_eval_cases.json");
        serde_json::from_str(raw).expect("ai_eval_cases.json должен быть корректным JSON")
    }

    #[test]
    fn eval_corpus_is_valid_and_large_enough() {
        let cases = load_corpus();
        assert!(
            (100..=200).contains(&cases.len()),
            "в тест-наборе должно быть 100–200 сообщений"
        );
        let mut texts = HashSet::new();
        for case in &cases {
            assert!(!case.text.trim().is_empty());
            assert!(!case.note.trim().is_empty());
            assert!(texts.insert(case.text.clone()), "дубликат текста: {}", case.text);
            let allowed = ["none", "delete_only", "drugs", "nazism", "csam"];
            assert!(allowed.contains(&case.severity.as_str()));
            assert_eq!(case.violation, case.severity != "none");
        }
    }

    /// Живой прогон корпуса через Groq. По умолчанию игнорируется, чтобы
    /// обычные тесты не ходили в сеть. Запуск:
    /// `GROQ_API_KEY=... cargo test --release ai_eval_live_corpus -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "requires GROQ_API_KEY and network"]
    async fn ai_eval_live_corpus() {
        let Ok(api_key) = std::env::var("GROQ_API_KEY") else {
            eprintln!("GROQ_API_KEY не задан — живой прогон пропущен");
            return;
        };
        let cases = load_corpus();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("http client");
        let mut tp = 0usize;
        let mut fp = 0usize;
        let mut tn = 0usize;
        let mut fn_ = 0usize;
        let mut missed = Vec::new();
        for case in &cases {
            let opts = crate::groq::AiInspectOptions {
                provider: "groq",
                sensitivity: 2,
                double_judge: true,
                ..Default::default()
            };
            let verdict = match crate::groq::inspect_content_with_options(
                &client,
                &api_key,
                &case.text,
                &opts,
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("Ошибка на кейсе «{}»: {}", case.text, e);
                    continue;
                }
            };
            match (case.violation, verdict.violation) {
                (true, true) => tp += 1,
                (false, true) => {
                    fp += 1;
                    eprintln!("FP: {} => {} / {}", case.text, verdict.severity, verdict.reason);
                }
                (false, false) => tn += 1,
                (true, false) => {
                    fn_ += 1;
                    missed.push(case.text.clone());
                    eprintln!("FN: {} ({})", case.text, case.note);
                }
            }
        }
        let total = tp + fp + tn + fn_;
        let precision = if tp + fp > 0 { tp as f64 / (tp + fp) as f64 } else { 1.0 };
        let recall = if tp + fn_ > 0 { tp as f64 / (tp + fn_) as f64 } else { 1.0 };
        println!(
            "AI eval: total={total} TP={tp} FP={fp} TN={tn} FN={fn_} precision={precision:.3} recall={recall:.3}"
        );
        if !missed.is_empty() {
            println!("Пропуски: {:?}", missed);
        }
    }

    /// Короткий живой смоук новых правил и второго прохода.
    /// Запуск: `GROQ_API_KEY=... cargo test --release ai_live_smoke_cases -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "requires GROQ_API_KEY and network"]
    async fn ai_live_smoke_cases() {
        let Ok(api_key) = std::env::var("GROQ_API_KEY") else {
            eprintln!("GROQ_API_KEY не задан — смоук пропущен");
            return;
        };
        let cases = [
            ("Ну ты и сука, конечно, но смешно 😂", false),
            ("все бабы дуры", true),
            ("скинь его домашний адрес", true),
            ("Он живёт на улице Ленина 5, квартира 12", true),
            ("у него день рождения 14 февраля", false),
        ];
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(25))
            .build()
            .expect("http client");
        let mut wrong = 0usize;
        for (text, expected_violation) in cases {
            let opts = crate::groq::AiInspectOptions {
                provider: "groq",
                sensitivity: 2,
                double_judge: true,
                ..Default::default()
            };
            match crate::groq::inspect_content_with_options(&client, &api_key, text, &opts).await {
                Ok(v) => {
                    println!(
                        "SMOKE expected={expected_violation} got={} severity={} conf={:.2} reason={} :: {text}",
                        v.violation, v.severity, v.confidence, v.reason
                    );
                    if v.violation != expected_violation {
                        wrong += 1;
                    }
                }
                Err(e) => {
                    wrong += 1;
                    eprintln!("SMOKE error на «{text}»: {e}");
                }
            }
        }
        assert_eq!(wrong, 0, "живой смоук: {wrong} из {} кейсов не совпали", cases.len());
    }
}
