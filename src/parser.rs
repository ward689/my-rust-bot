use regex::Regex;

#[derive(Debug, PartialEq, Clone)]
pub enum ActionType {
    Mute { duration_secs: i64, reason: String },
    Ban { duration_secs: i64, reason: String },
    Unmute,
    Unban,
    Warn { reason: String },
    Unwarn,
    Kick { reason: String },
    Info,
    Status,
    AntiRaidToggle,
    AiToggle,
    AddAdmin,
    RemoveAdmin,
    AssignRole { role: String },
    RemoveRole { role: Option<String> },
    AdWhitelistAdd,
    AdWhitelistDel,
    AdWhitelistList,
    Report { reason: String },
    Help,
    Start,
    Radio { station: String },
    Game { sub: Option<String> },
    War,
    Marry,
    Divorce,
    Glass,
    AdminPanel,
    Purge { duration_secs: i64, stop: bool },
    Clean { count: u32 },
    AnonNote { text: String },
    Crush { target_username: Option<String>, target_id: Option<u64> },
    Broadcast { message: String },
    Tree,
    Cookie,
    Polite { target_username: Option<String>, target_id: Option<u64>, duration_secs: i64, remove: bool },
    Clown { target_username: Option<String>, target_id: Option<u64>, duration_secs: i64, remove: bool },
    VoiceBan { target_username: Option<String>, target_id: Option<u64>, duration_secs: i64, remove: bool },
    StickerBan { target_username: Option<String>, target_id: Option<u64>, duration_secs: i64, remove: bool },
    VoiceStop,
    VoiceKick { target_username: Option<String>, target_id: Option<u64> },
    Dossier { target_username: Option<String>, target_id: Option<u64> },
    PenalList,
    MusicTrack { query: String },
    MusicVideo { query: String },
    MusicMovie { query: String },
    MusicSerial { query: String },
    MusicQueue,
    MusicSkip,
    MusicToggle8D,
    Santa,
    Sfx { name: String },
    VoteMute,
    Quote,
    RandomQuote,
    Bonus,
    Balance,
    Casino { bet: i64 },
    CasinoLobby,
    Transfer { amount: i64 },
    SetLogChannel { channel_id: Option<i64> },
    WhitelistChannelAdd { input: String },
    WhitelistChannelDel { input: String },
    WhitelistChannelList,
    Snowball,
    SnowTop,
    TimedAnnounce { duration_secs: i64, text: String },
    OnlineAdmins,
    Shop,
    SnowShop,
    Advent,
    Translate,
    Idea,
    ImmunityCheck,
    ImmunitySet { duration_secs: i64 },
    ImmunityRemove,
    Captcha { target_username: Option<String>, target_id: Option<u64> },
    TrustUser,
    UntrustUser,
    TrustList,
    Kino { query: String },
    MarkSpam,
}

#[derive(Debug, Clone)]
pub struct ParsedCommand {
    pub action: ActionType,
    pub target_username: Option<String>,
    pub target_id: Option<u64>,
}

pub fn parse_apex_command(text: &str) -> Option<ParsedCommand> {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();

    // Check slash commands and help/start triggers
    if lower == "/start"
        || lower == "/start@apexuserhelperbot"
        || lower == "старт"
        || lower == "!start"
    {
        return Some(ParsedCommand {
            action: ActionType::Start,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/help"
        || lower == "/help@apexuserhelperbot"
        || lower == "/menu"
        || lower == "/menu@apexuserhelperbot"
        || lower == "/settings"
        || lower == "/settings@apexuserhelperbot"
        || lower == "помощь"
        || lower == "хелп"
        || lower == "меню"
        || lower == "настройки"
        || lower == "!help"
        || lower == "!menu"
    {
        return Some(ParsedCommand {
            action: ActionType::Help,
            target_username: None,
            target_id: None,
        });
    }

    // /tr <язык> [текст] и /translate <язык> [текст]. /transfer сюда не попадает.
    let first_cmd = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    let first_cmd = first_cmd.split('@').next().unwrap_or("");
    if matches!(first_cmd, "/tr" | "/translate" | "/trans" | "/перевести") {
        return Some(ParsedCommand {
            action: ActionType::Translate,
            target_username: None,
            target_id: None,
        });
    }

    if matches!(
        first_cmd,
        "/idea" | "/идея" | "/feedback" | "/suggest" | "/bug" | "/баг"
    ) {
        return Some(ParsedCommand {
            action: ActionType::Idea,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "кто в сети"
        || lower == "кто всети"
        || lower == "кто онлайн"
        || lower == "админы"
        || lower == "администрация"
        || lower == "/online"
        || lower == "/online@apexuserhelperbot"
        || lower == "/admins"
        || lower == "/admins@apexuserhelperbot"
        || lower == "апекс кто в сети"
        || lower == "апекс админы"
        || lower == "апекс онлайн"
    {
        return Some(ParsedCommand {
            action: ActionType::OnlineAdmins,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/advent"
        || lower == "/advent@apexuserhelperbot"
        || lower == "/адвент"
        || lower == "/адвент@apexuserhelperbot"
        || lower == "/календарь"
        || lower == "адвент"
        || lower == "адвент-календарь"
        || lower == "адвент календарь"
    {
        return Some(ParsedCommand {
            action: ActionType::Advent,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/snowshop"
        || lower == "/snowshop@apexuserhelperbot"
        || lower == "/снежлавка"
        || lower == "/снежнаялавка"
        || lower == "снежная лавка"
        || lower == "апекс лавка"
    {
        return Some(ParsedCommand {
            action: ActionType::SnowShop,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/shop"
        || lower == "/shop@apexuserhelperbot"
        || lower == "/магазин"
        || lower == "/магазин@apexuserhelperbot"
        || lower == "апекс магазин"
        || lower == "апекс шоп"
        || lower == "шоп"
        || lower == "магазин"
    {
        return Some(ParsedCommand {
            action: ActionType::Shop,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/immunity"
        || lower == "/immunity@apexuserhelperbot"
        || lower == "/неприкасаемый"
        || lower == "/неприкасаемый@apexuserhelperbot"
        || lower == "!иммунитет"
        || lower == "иммунитет"
        || lower == "неприкасаемый"
    {
        return Some(ParsedCommand {
            action: ActionType::ImmunityCheck,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("!неприкасаемый")
        || lower.starts_with("/неприкасаемый")
        || lower.starts_with("!снять_неприкасаемый")
        || lower.starts_with("!снять_иммунитет")
        || lower.starts_with("/delimmunity")
    {
        let tokens: Vec<&str> = text.split_whitespace().collect();
        let is_del = lower.contains("снять") || lower.contains("del") || lower.contains("rem");
        let (target_username, target_id) = extract_target(&tokens[1..]);

        if is_del {
            return Some(ParsedCommand {
                action: ActionType::ImmunityRemove,
                target_username,
                target_id,
            });
        }

        let mut duration_secs: i64 = 0; // default permanent if not specified
        for t in &tokens[1..] {
            let low_t = t.to_lowercase();
            if low_t == "7д" || low_t == "7d" || low_t == "неделя" {
                duration_secs = 7 * 86400;
            } else if low_t == "30д" || low_t == "30d" || low_t == "месяц" {
                duration_secs = 30 * 86400;
            } else if low_t == "навсегда" || low_t == "вечно" || low_t == "perm" {
                duration_secs = 0;
            } else if let Some(secs) = parse_duration_token(&low_t) {
                duration_secs = secs;
            }
        }

        return Some(ParsedCommand {
            action: ActionType::ImmunitySet { duration_secs },
            target_username,
            target_id,
        });
    }

    if lower == "/whitechannels"
        || lower == "/whitechannels@apexuserhelperbot"
        || lower == "/channels"
        || lower == "/channels@apexuserhelperbot"
        || lower == "/белыеканалы"
        || lower == "/белыеканалы@apexuserhelperbot"
        || lower == "белые каналы"
        || lower == "белыеканалы"
        || lower == "список каналов"
        || lower == "белый список каналов"
        || lower == "каналы"
    {
        return Some(ParsedCommand {
            action: ActionType::WhitelistChannelList,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/whitechannel")
        || lower.starts_with("/addchannel")
        || lower.starts_with("+канал")
        || lower.starts_with("+белыйканал")
    {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let input = if tokens.len() > 1 {
            trimmed[tokens[0].len()..].trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::WhitelistChannelAdd { input },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/delwhitechannel")
        || lower.starts_with("/delchannel")
        || lower.starts_with("-канал")
        || lower.starts_with("-белыйканал")
    {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let input = if tokens.len() > 1 {
            trimmed[tokens[0].len()..].trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::WhitelistChannelDel { input },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/captcha")
        || lower.starts_with("/капча")
        || lower.starts_with("капча")
        || lower.starts_with("captcha")
    {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Captcha {
                target_username: target_username.clone(),
                target_id,
            },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/game") {
        let parts: Vec<&str> = lower.split_whitespace().collect();
        let sub = parts.get(1).map(|&s| s.to_string());
        return Some(ParsedCommand {
            action: ActionType::Game { sub },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/war") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::War,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/merry") || lower.starts_with("/marry") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Marry,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/divorce") {
        return Some(ParsedCommand {
            action: ActionType::Divorce,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/glass") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Glass,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/purge") {
        let parts: Vec<&str> = lower.split_whitespace().collect();
        let stop = parts.get(1).map(|&s| s == "stop" || s == "стоп" || s == "off").unwrap_or(false);
        let duration_secs = if stop {
            0
        } else if let Some(arg) = parts.get(1) {
            if parts.len() > 2 {
                let combined = format!("{}{}", parts[1], parts[2]);
                parse_duration_token(&combined).unwrap_or_else(|| parse_duration_token(arg).unwrap_or(1800))
            } else {
                parse_duration_token(arg).unwrap_or(1800)
            }
        } else {
            1800
        };

        return Some(ParsedCommand {
            action: ActionType::Purge { duration_secs, stop },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/clean") || lower.starts_with("/clear") {
        let parts: Vec<&str> = lower.split_whitespace().collect();
        let count = parts.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(10).min(100);
        return Some(ParsedCommand {
            action: ActionType::Clean { count },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/anon") || lower.starts_with("/note") {
        let text = if let Some(stripped) = trimmed.strip_prefix("/anon") {
            stripped.trim().to_string()
        } else if let Some(stripped) = trimmed.strip_prefix("/note") {
            stripped.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::AnonNote { text },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/crush") || lower.starts_with("/match") || lower.starts_with("/симпатия") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Crush { target_username: target_username.clone(), target_id },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/broadcast") {
        let message = trimmed.strip_prefix("/broadcast").unwrap_or("").trim().to_string();
        return Some(ParsedCommand {
            action: ActionType::Broadcast { message },
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/tree"
        || lower == "/елка"
        || lower == "/ёлка"
        || lower == "/grinch"
        || lower == "/гринч"
        || lower == "гринч"
        || lower == "grinch"
    {
        return Some(ParsedCommand {
            action: ActionType::Tree,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/cookie" || lower == "/печенье" {
        return Some(ParsedCommand {
            action: ActionType::Cookie,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/santa" || lower == "/дедмороз" || lower == "/санта" {
        return Some(ParsedCommand {
            action: ActionType::Santa,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/role") || lower.starts_with("/setrole") || lower.starts_with("/роль") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        let lower_all = lower.clone();
        let role = if lower_all.contains("руковод") || lower_all.contains("lead") {
            "Руководство".to_string()
        } else if lower_all.contains("главн") || lower_all.contains("head") {
            "Главный администратор".to_string()
        } else if lower_all.contains("старш") || lower_all.contains("sen") {
            "Старший администратор".to_string()
        } else {
            "Младший администратор".to_string()
        };
        return Some(ParsedCommand {
            action: ActionType::AssignRole { role },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/removerole") || lower.starts_with("/delrole") || lower.starts_with("/снятьроль") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        let lower_all = lower.clone();
        let role = if lower_all.contains("руковод") || lower_all.contains("lead") {
            Some("Руководство".to_string())
        } else if lower_all.contains("главн") || lower_all.contains("head") {
            Some("Главный администратор".to_string())
        } else if lower_all.contains("старш") || lower_all.contains("sen") {
            Some("Старший администратор".to_string())
        } else if lower_all.contains("младш") || lower_all.contains("jun") {
            Some("Младший администратор".to_string())
        } else {
            None
        };
        return Some(ParsedCommand {
            action: ActionType::RemoveRole { role },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/ad ") || lower == "/ad" || lower.starts_with("/реклама") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::AdWhitelistAdd,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/delad") || lower.starts_with("/снятьрекламу") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::AdWhitelistDel,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/video") || lower.starts_with("/клип") {
        let query = if let Some(q) = trimmed.strip_prefix("/video") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/клип") {
            q.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::MusicVideo { query },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/kino") || lower.starts_with("/кино") || lower.starts_with("/cinema") || lower.starts_with("/кинотендер") {
        let query = trimmed
            .split_once(char::is_whitespace)
            .map(|(_, q)| q.trim().to_string())
            .unwrap_or_default();
        return Some(ParsedCommand {
            action: ActionType::Kino { query },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/trustlist") || lower.starts_with("/доверенные") {
        return Some(ParsedCommand {
            action: ActionType::TrustList,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/spam") || lower.starts_with("/спам") {
        return Some(ParsedCommand {
            action: ActionType::MarkSpam,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/untrust") || lower.starts_with("/снятьдоверие") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::UntrustUser,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/trust") || lower.starts_with("/доверие") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::TrustUser,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/film") || lower.starts_with("/фильм") || lower.starts_with("/movie") {
        let query = if let Some(q) = trimmed.strip_prefix("/film") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/фильм") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/movie") {
            q.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::MusicMovie { query },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/serial") || lower.starts_with("/сериал") || lower.starts_with("/series") || lower.starts_with("/anime") || lower.starts_with("/аниме") {
        let query = if let Some(q) = trimmed.strip_prefix("/serial") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/сериал") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/series") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/anime") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/аниме") {
            q.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::MusicSerial { query },
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/8d" || lower == "/8д" {
        return Some(ParsedCommand {
            action: ActionType::MusicToggle8D,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/track") || lower.starts_with("/play") {
        let query = if let Some(q) = trimmed.strip_prefix("/track") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/play") {
            q.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::MusicTrack { query },
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/queue" || lower == "/очередь" || lower == "/плейлист" {
        return Some(ParsedCommand {
            action: ActionType::MusicQueue,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/skip" || lower == "/пропустить" || lower == "/следующий" {
        return Some(ParsedCommand {
            action: ActionType::MusicSkip,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "досье" || lower == "чек" || lower.starts_with("досье ") || lower.starts_with("чек ") || lower.starts_with("/dossier") || lower.starts_with("/check") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Dossier { target_username: target_username.clone(), target_id },
            target_username,
            target_id,
        });
    }

    if lower == "штрафбат" || lower == "/штрафбат" || lower == "/penal" || lower == "/mutes" {
        return Some(ParsedCommand {
            action: ActionType::PenalList,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "стопвойс" || lower == "/stopvoice" || lower == "/voiceoff" || lower == "стопзвук" {
        return Some(ParsedCommand {
            action: ActionType::VoiceStop,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("войскик") || lower.starts_with("/voicekick") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::VoiceKick { target_username: target_username.clone(), target_id },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/clown") || lower.starts_with("клоун") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 1800);
        return Some(ParsedCommand {
            action: ActionType::Clown { target_username: target_username.clone(), target_id, duration_secs, remove: false },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/unclown") || lower.starts_with("снятьклоуна") || lower.starts_with("снять_клоуна") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Clown { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/polite") || lower.starts_with("/вежливость") || lower.starts_with("вежливость") || lower.starts_with("дворянин") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 1800);
        return Some(ParsedCommand {
            action: ActionType::Polite { target_username: target_username.clone(), target_id, duration_secs, remove: false },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/unpolite") || lower.starts_with("/снятьвежливость") || lower.starts_with("снятьвежливость") || lower.starts_with("снятьдворянина") || lower.starts_with("снять_вежливость") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Polite { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/voiceban") || lower.starts_with("рот") || lower.starts_with("мутвойс") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 3600);
        return Some(ParsedCommand {
            action: ActionType::VoiceBan { target_username: target_username.clone(), target_id, duration_secs, remove: false },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/unvoiceban") || lower.starts_with("снятьрот") || lower.starts_with("размутвойс") || lower.starts_with("снять_рот") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::VoiceBan { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/stickerban") || lower.starts_with("стикербан") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 7200);
        return Some(ParsedCommand {
            action: ActionType::StickerBan { target_username: target_username.clone(), target_id, duration_secs, remove: false },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/unstickerban") || lower.starts_with("снятьстикербан") || lower.starts_with("снять_стикербан") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::StickerBan { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/sfx") || lower.starts_with("/сфх") {
        let name = if let Some(n) = trimmed.strip_prefix("/sfx") {
            n.trim().to_string()
        } else if let Some(n) = trimmed.strip_prefix("/сфх") {
            n.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::Sfx { name },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/votemute")
        || lower.starts_with("/vm")
        || lower.starts_with("/воутмут")
        || lower.starts_with("/замутить")
        || lower.starts_with("/голосование")
        || lower.starts_with("/суд")
    {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::VoteMute,
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/radio") || lower.starts_with("/радио") {
        let station = if let Some(q) = trimmed.strip_prefix("/radio") {
            q.trim().to_string()
        } else if let Some(q) = trimmed.strip_prefix("/радио") {
            q.trim().to_string()
        } else {
            String::new()
        };
        return Some(ParsedCommand {
            action: ActionType::Radio { station },
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/q" || lower == "/цитата" || lower == "/quote" {
        return Some(ParsedCommand {
            action: ActionType::Quote,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/база" || lower == "/base" || lower == "/randomquote" {
        return Some(ParsedCommand {
            action: ActionType::RandomQuote,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/bonus" || lower == "/бонус" {
        return Some(ParsedCommand {
            action: ActionType::Bonus,
            target_username: None,
            target_id: None,
        });
    }

    if lower == "/balance" || lower == "/баланс" || lower == "/coins" || lower == "/коины" {
        return Some(ParsedCommand {
            action: ActionType::Balance,
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/casino") || lower.starts_with("/казино") || lower.starts_with("/рулетка") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 2 {
            return Some(ParsedCommand {
                action: ActionType::CasinoLobby,
                target_username: None,
                target_id: None,
            });
        }
        let bet = tokens.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(10);
        return Some(ParsedCommand {
            action: ActionType::Casino { bet },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("/transfer") || lower.starts_with("/перевод") || lower.starts_with("/передать") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        let amount = tokens.iter().find_map(|s| s.parse::<i64>().ok()).unwrap_or(0);
        return Some(ParsedCommand {
            action: ActionType::Transfer { amount },
            target_username,
            target_id,
        });
    }

    if lower.starts_with("/setlog") || lower.starts_with("/логканал") || lower.starts_with("/logchannel") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let channel_id = tokens.get(1).and_then(|s| s.parse::<i64>().ok());
        return Some(ParsedCommand {
            action: ActionType::SetLogChannel { channel_id },
            target_username: None,
            target_id: None,
        });
    }

    if lower.starts_with("!админ")
        || lower.starts_with("!admin")
        || lower.starts_with("/report")
        || lower.starts_with("/админ")
        || lower.starts_with("/admin")
        || lower == "!админ"
        || lower == "!admin"
        || lower == "/report"
    {
        let reason = if let Some(stripped) = trimmed.strip_prefix("!админ") {
            stripped.trim().to_string()
        } else if let Some(stripped) = trimmed.strip_prefix("!admin") {
            stripped.trim().to_string()
        } else if let Some(stripped) = trimmed.strip_prefix("/report") {
            stripped.trim().to_string()
        } else if let Some(stripped) = trimmed.strip_prefix("/админ") {
            stripped.trim().to_string()
        } else if let Some(stripped) = trimmed.strip_prefix("/admin") {
            stripped.trim().to_string()
        } else {
            String::new()
        };
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let (target_username, target_id) = extract_target(&tokens[1..]);
        return Some(ParsedCommand {
            action: ActionType::Report { reason },
            target_username,
            target_id,
        });
    }

    // Check prefix commands: "апекс ..." / "apex ..."
    let prefix = if lower.starts_with("апекс ") {
        "апекс "
    } else if lower.starts_with("apex ") {
        "apex "
    } else if lower.starts_with("!апекс ") {
        "!апекс "
    } else if lower.starts_with("!apex ") {
        "!apex "
    } else if lower == "апекс" || lower == "apex" {
        return Some(ParsedCommand {
            action: ActionType::Help,
            target_username: None,
            target_id: None,
        });
    } else {
        return None;
    };

    let rest = trimmed[prefix.len()..].trim();
    if rest.is_empty() {
        return Some(ParsedCommand {
            action: ActionType::Help,
            target_username: None,
            target_id: None,
        });
    }

    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let cmd = tokens[0].to_lowercase();

    match cmd.as_str() {
        "помощь" | "хелп" | "help" | "старт" | "start" | "меню" | "menu" => Some(ParsedCommand {
            action: ActionType::Help,
            target_username: None,
            target_id: None,
        }),
        "мут" | "mute" => parse_timed_command(&tokens[1..], true),
        "бан" | "ban" => parse_timed_command(&tokens[1..], false),
        "размут" | "unmute" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Unmute,
                target_username,
                target_id,
            })
        }
        "разбан" | "unban" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Unban,
                target_username,
                target_id,
            })
        }
        "варн" | "пред" | "warn" => {
            let (target_username, target_id, reason) = extract_target_and_reason(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Warn {
                    reason: if reason.is_empty() { "Нарушение правил".to_string() } else { reason },
                },
                target_username,
                target_id,
            })
        }
        "разварн" | "снятьпред" | "unwarn" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Unwarn,
                target_username,
                target_id,
            })
        }
        "кик" | "kick" => {
            let (target_username, target_id, reason) = extract_target_and_reason(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Kick {
                    reason: if reason.is_empty() { "Кик модератором".to_string() } else { reason },
                },
                target_username,
                target_id,
            })
        }
        "инфо" | "info" => Some(ParsedCommand {
            action: ActionType::Help,
            target_username: None,
            target_id: None,
        }),
        "статус" | "status" => Some(ParsedCommand {
            action: ActionType::Status,
            target_username: None,
            target_id: None,
        }),
        "антирейд" | "antiraid" => Some(ParsedCommand {
            action: ActionType::AntiRaidToggle,
            target_username: None,
            target_id: None,
        }),
        "ии" | "ai" => Some(ParsedCommand {
            action: ActionType::AiToggle,
            target_username: None,
            target_id: None,
        }),
        "админ" | "admin" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::AddAdmin,
                target_username,
                target_id,
            })
        }
        "снятьадмина" | "unadmin" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::RemoveAdmin,
                target_username,
                target_id,
            })
        }
        "роль" | "выдатьроль" | "setrole" | "role" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            let lower_all = text.to_lowercase();
            let role = if lower_all.contains("руковод") || lower_all.contains("lead") {
                "Руководство".to_string()
            } else if lower_all.contains("главн") || lower_all.contains("head") {
                "Главный администратор".to_string()
            } else if lower_all.contains("старш") || lower_all.contains("sen") {
                "Старший администратор".to_string()
            } else {
                "Младший администратор".to_string()
            };
            Some(ParsedCommand {
                action: ActionType::AssignRole { role },
                target_username,
                target_id,
            })
        }
        "снятьроль" | "delrole" | "removerole" | "unrole" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            let lower_all = text.to_lowercase();
            let role = if lower_all.contains("руковод") || lower_all.contains("lead") {
                Some("Руководство".to_string())
            } else if lower_all.contains("главн") || lower_all.contains("head") {
                Some("Главный администратор".to_string())
            } else if lower_all.contains("старш") || lower_all.contains("sen") {
                Some("Старший администратор".to_string())
            } else if lower_all.contains("младш") || lower_all.contains("jun") {
                Some("Младший администратор".to_string())
            } else {
                None
            };
            Some(ParsedCommand {
                action: ActionType::RemoveRole { role },
                target_username,
                target_id,
            })
        }
        "панель" | "настройки" | "panel" => Some(ParsedCommand {
            action: ActionType::AdminPanel,
            target_username: None,
            target_id: None,
        }),
        "реклама" | "ad" | "ads" => {
            let first_sub = tokens.get(1).map(|s| s.to_lowercase());
            if matches!(first_sub.as_deref(), Some("снять") | Some("удалить") | Some("del") | Some("remove")) {
                let (target_username, target_id) = extract_target(&tokens[2..]);
                Some(ParsedCommand {
                    action: ActionType::AdWhitelistDel,
                    target_username,
                    target_id,
                })
            } else if matches!(first_sub.as_deref(), Some("список") | Some("лист") | Some("list") | Some("инфо")) {
                Some(ParsedCommand {
                    action: ActionType::AdWhitelistList,
                    target_username: None,
                    target_id: None,
                })
            } else {
                let (target_username, target_id) = extract_target(&tokens[1..]);
                Some(ParsedCommand {
                    action: ActionType::AdWhitelistAdd,
                    target_username,
                    target_id,
                })
            }
        }
        "снятьрекламу" | "delad" | "removead" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::AdWhitelistDel,
                target_username,
                target_id,
            })
        }
        "репорт" | "жалоба" | "report" => {
            let reason = if tokens.len() > 1 {
                tokens[1..].join(" ")
            } else {
                String::new()
            };
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Report { reason },
                target_username,
                target_id,
            })
        }
        "игра" | "игры" | "game" => {
            let sub = tokens.get(1).map(|&s| s.to_string());
            Some(ParsedCommand {
                action: ActionType::Game { sub },
                target_username: None,
                target_id: None,
            })
        }
        "война" | "дуэль" | "war" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::War,
                target_username,
                target_id,
            })
        }
        "брак" | "пожениться" | "marry" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Marry,
                target_username,
                target_id,
            })
        }
        "развод" => Some(ParsedCommand {
            action: ActionType::Divorce,
            target_username: None,
            target_id: None,
        }),
        "зеркало" | "стекло" | "glass" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Glass,
                target_username,
                target_id,
            })
        }
        "суднаяночь" | "судная_ночь" | "purge" => {
            let stop = tokens.get(1).map(|&s| s == "stop" || s == "стоп" || s == "off").unwrap_or(false);
            let duration_secs = if stop {
                0
            } else if let Some(arg) = tokens.get(1) {
                if tokens.len() > 2 {
                    let combined = format!("{}{}", tokens[1], tokens[2]);
                    parse_duration_token(&combined).unwrap_or_else(|| parse_duration_token(arg).unwrap_or(1800))
                } else {
                    parse_duration_token(arg).unwrap_or(1800)
                }
            } else {
                1800
            };
            Some(ParsedCommand {
                action: ActionType::Purge { duration_secs, stop },
                target_username: None,
                target_id: None,
            })
        }
        "удалить" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("канал") => {
            let prefix_len = tokens[0].len() + 1 + tokens[1].len();
            let input = rest.get(prefix_len..).unwrap_or("").trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelDel { input },
                target_username: None,
                target_id: None,
            })
        }
        "удалить" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("белый") && tokens.get(2).map(|&s| s.to_lowercase()).as_deref() == Some("канал") => {
            let prefix_len = tokens[0].len() + 1 + tokens[1].len() + 1 + tokens[2].len();
            let input = rest.get(prefix_len..).unwrap_or("").trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelDel { input },
                target_username: None,
                target_id: None,
            })
        }
        "очистить" | "удалить" | "clean" | "clear" => {
            let count = tokens.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(10).min(100);
            Some(ParsedCommand {
                action: ActionType::Clean { count },
                target_username: None,
                target_id: None,
            })
        }
        "записка" | "анон" | "anon" => {
            let text = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::AnonNote { text },
                target_username: None,
                target_id: None,
            })
        }
        "симпатия" | "краш" | "crush" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Crush { target_username: target_username.clone(), target_id },
                target_username,
                target_id,
            })
        }
        "елка" | "ёлка" | "tree" | "grinch" | "гринч" => Some(ParsedCommand {
            action: ActionType::Tree,
            target_username: None,
            target_id: None,
        }),
        "печенье" | "cookie" => Some(ParsedCommand {
            action: ActionType::Cookie,
            target_username: None,
            target_id: None,
        }),
        "санта" | "дедмороз" | "дед_мороз" | "santa" => Some(ParsedCommand {
            action: ActionType::Santa,
            target_username: None,
            target_id: None,
        }),
        "трек" | "музыка" | "песня" | "music" | "track" | "play" | "включи" => {
            let query = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::MusicTrack { query },
                target_username: None,
                target_id: None,
            })
        }
        "видео" | "клип" | "video" | "clip" => {
            let query = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::MusicVideo { query },
                target_username: None,
                target_id: None,
            })
        }
        "фильм" | "film" | "movie" => {
            let query = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::MusicMovie { query },
                target_username: None,
                target_id: None,
            })
        }
        "сериал" | "серия" | "аниме" | "serial" | "series" | "anime" => {
            let query = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::MusicSerial { query },
                target_username: None,
                target_id: None,
            })
        }
        "8d" | "8д" => Some(ParsedCommand {
            action: ActionType::MusicToggle8D,
            target_username: None,
            target_id: None,
        }),
        "очередь" | "плейлист" | "queue" => Some(ParsedCommand {
            action: ActionType::MusicQueue,
            target_username: None,
            target_id: None,
        }),
        "пропустить" | "скип" | "следующий" | "skip" | "next" => Some(ParsedCommand {
            action: ActionType::MusicSkip,
            target_username: None,
            target_id: None,
        }),
        "клоун" | "clown" => {
            let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 1800);
            Some(ParsedCommand {
                action: ActionType::Clown { target_username: target_username.clone(), target_id, duration_secs, remove: false },
                target_username,
                target_id,
            })
        }
        "снятьклоуна" | "снять_клоуна" | "unclown" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Clown { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
                target_username,
                target_id,
            })
        }
        "вежливость" | "дворянин" | "этикет" | "polite" => {
            let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 1800);
            Some(ParsedCommand {
                action: ActionType::Polite { target_username: target_username.clone(), target_id, duration_secs, remove: false },
                target_username,
                target_id,
            })
        }
        "снятьвежливость" | "снять_вежливость" | "снятьдворянина" | "unpolite" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Polite { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
                target_username,
                target_id,
            })
        }
        "рот" | "voiceban" | "мутвойс" => {
            let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 3600);
            Some(ParsedCommand {
                action: ActionType::VoiceBan { target_username: target_username.clone(), target_id, duration_secs, remove: false },
                target_username,
                target_id,
            })
        }
        "снятьрот" | "снять_рот" | "unvoiceban" | "размутвойс" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::VoiceBan { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
                target_username,
                target_id,
            })
        }
        "стикербан" | "stickerban" => {
            let (target_username, target_id, duration_secs) = parse_sub_timed_target(&tokens[1..], 7200);
            Some(ParsedCommand {
                action: ActionType::StickerBan { target_username: target_username.clone(), target_id, duration_secs, remove: false },
                target_username,
                target_id,
            })
        }
        "снятьстикербан" | "снять_стикербан" | "unstickerban" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::StickerBan { target_username: target_username.clone(), target_id, duration_secs: 0, remove: true },
                target_username,
                target_id,
            })
        }
        "стопвойс" | "стопзвук" | "stopvoice" => Some(ParsedCommand {
            action: ActionType::VoiceStop,
            target_username: None,
            target_id: None,
        }),
        "войскик" | "voicekick" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::VoiceKick { target_username: target_username.clone(), target_id },
                target_username,
                target_id,
            })
        }
        "досье" | "чек" | "dossier" | "check" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Dossier { target_username: target_username.clone(), target_id },
                target_username,
                target_id,
            })
        }
        "штрафбат" | "penal" | "mutes" => Some(ParsedCommand {
            action: ActionType::PenalList,
            target_username: None,
            target_id: None,
        }),
        "сфх" | "sfx" | "мем" => {
            let name = tokens.get(1).map(|&s| s.to_string()).unwrap_or_default();
            Some(ParsedCommand {
                action: ActionType::Sfx { name },
                target_username: None,
                target_id: None,
            })
        }
        "воутмут" | "votemute" | "замутить" | "голосование" | "суд" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::VoteMute,
                target_username,
                target_id,
            })
        }
        "радио" | "radio" => {
            let station = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::Radio { station },
                target_username: None,
                target_id: None,
            })
        }
        "цитата" | "цитировать" => Some(ParsedCommand {
            action: ActionType::Quote,
            target_username: None,
            target_id: None,
        }),
        "база" => Some(ParsedCommand {
            action: ActionType::RandomQuote,
            target_username: None,
            target_id: None,
        }),
        "бонус" | "bonus" => Some(ParsedCommand {
            action: ActionType::Bonus,
            target_username: None,
            target_id: None,
        }),
        "баланс" | "balance" | "коины" => Some(ParsedCommand {
            action: ActionType::Balance,
            target_username: None,
            target_id: None,
        }),
        "казино" | "casino" | "рулетка" => {
            let bet = tokens.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(10);
            Some(ParsedCommand {
                action: ActionType::Casino { bet },
                target_username: None,
                target_id: None,
            })
        }
        "перевод" | "перевести" | "transfer" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            let amount = tokens.iter().find_map(|s| s.parse::<i64>().ok()).unwrap_or(0);
            Some(ParsedCommand {
                action: ActionType::Transfer { amount },
                target_username,
                target_id,
            })
        }
        "логканал" | "лог" | "setlog" => {
            let channel_id = tokens.get(1).and_then(|s| s.parse::<i64>().ok());
            Some(ParsedCommand {
                action: ActionType::SetLogChannel { channel_id },
                target_username: None,
                target_id: None,
            })
        }
        "белыйканал" | "whitelistchannel" | "+канал" | "+белыйканал" => {
            let input = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelAdd { input },
                target_username: None,
                target_id: None,
            })
        }
        "белый" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("канал") => {
            let prefix_len = tokens[0].len() + 1 + tokens[1].len();
            let input = rest.get(prefix_len..).unwrap_or("").trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelAdd { input },
                target_username: None,
                target_id: None,
            })
        }
        "добавить" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("канал") => {
            let prefix_len = tokens[0].len() + 1 + tokens[1].len();
            let input = rest.get(prefix_len..).unwrap_or("").trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelAdd { input },
                target_username: None,
                target_id: None,
            })
        }
        "добавить" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("белый") && tokens.get(2).map(|&s| s.to_lowercase()).as_deref() == Some("канал") => {
            let prefix_len = tokens[0].len() + 1 + tokens[1].len() + 1 + tokens[2].len();
            let input = rest.get(prefix_len..).unwrap_or("").trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelAdd { input },
                target_username: None,
                target_id: None,
            })
        }
        "удалитьбелыйканал" | "разбелыйканал" | "unwhitelistchannel" | "-канал" | "-белыйканал" => {
            let input = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::WhitelistChannelDel { input },
                target_username: None,
                target_id: None,
            })
        }
        "белыеканалы" | "whitelistchannels" | "белыйсписокканалов" | "каналы" | "channels" => Some(ParsedCommand {
            action: ActionType::WhitelistChannelList,
            target_username: None,
            target_id: None,
        }),
        "белые" if tokens.get(1).map(|&s| s.to_lowercase()).as_deref() == Some("каналы") => Some(ParsedCommand {
            action: ActionType::WhitelistChannelList,
            target_username: None,
            target_id: None,
        }),
        "капча" | "captcha" | "проверка" | "чекбот" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Captcha {
                    target_username: target_username.clone(),
                    target_id,
                },
                target_username,
                target_id,
            })
        }
        "снежок" | "снежки" | "снег" | "snow" | "snowball" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::Snowball,
                target_username,
                target_id,
            })
        }
        "снежкитоп" | "snowtop" | "топснежки" => Some(ParsedCommand {
            action: ActionType::SnowTop,
            target_username: None,
            target_id: None,
        }),
        "кино" | "kino" | "кинотендер" | "cinema" => {
            let query = rest[cmd.len()..].trim().to_string();
            Some(ParsedCommand {
                action: ActionType::Kino { query },
                target_username: None,
                target_id: None,
            })
        }
        "доверие" | "доверить" | "trust" => {
            let is_remove = tokens.iter().any(|t| matches!(t.to_lowercase().as_str(), "снять" | "убрать" | "удалить" | "del" | "remove"));
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: if is_remove { ActionType::UntrustUser } else { ActionType::TrustUser },
                target_username,
                target_id,
            })
        }
        "снятьдоверие" | "untrust" => {
            let (target_username, target_id) = extract_target(&tokens[1..]);
            Some(ParsedCommand {
                action: ActionType::UntrustUser,
                target_username,
                target_id,
            })
        }
        "доверенные" | "trustlist" => Some(ParsedCommand {
            action: ActionType::TrustList,
            target_username: None,
            target_id: None,
        }),
        "спам" | "скам" | "реклама" | "spam" => Some(ParsedCommand {
            action: ActionType::MarkSpam,
            target_username: None,
            target_id: None,
        }),
        "анонс" | "объявление" | "announce" => {
            if tokens.len() >= 3 {
                let duration_secs = parse_duration_token(tokens[1]).unwrap_or(3600);
                let text = tokens[2..].join(" ");
                Some(ParsedCommand {
                    action: ActionType::TimedAnnounce { duration_secs, text },
                    target_username: None,
                    target_id: None,
                })
            } else if tokens.len() == 2 {
                let text = tokens[1].to_string();
                Some(ParsedCommand {
                    action: ActionType::TimedAnnounce { duration_secs: 3600, text },
                    target_username: None,
                    target_id: None,
                })
            } else {
                None
            }
        },
        _ => None,
    }
}

fn parse_timed_command(args: &[&str], is_mute: bool) -> Option<ParsedCommand> {
    if args.is_empty() {
        let default_secs = if is_mute { 3600 } else { 86400 };
        return Some(ParsedCommand {
            action: if is_mute {
                ActionType::Mute {
                    duration_secs: default_secs,
                    reason: "Нарушение правил".to_string(),
                }
            } else {
                ActionType::Ban {
                    duration_secs: default_secs,
                    reason: "Нарушение правил".to_string(),
                }
            },
            target_username: None,
            target_id: None,
        });
    }

    let mut target_username = None;
    let mut target_id = None;
    let mut duration_secs = if is_mute { 3600 } else { 86400 };
    let mut reason_tokens = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i];

        if arg.starts_with('@') && target_username.is_none() {
            target_username = Some(arg.trim_start_matches('@').to_string());
            i += 1;
            continue;
        }

        if target_id.is_none() && target_username.is_none() && arg.len() >= 6 && arg.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(id) = arg.parse::<u64>() {
                target_id = Some(id);
                i += 1;
                continue;
            }
        }

        // Check two-token duration (e.g. "2" "минуты", "2" "дня")
        if i + 1 < args.len() {
            let combined = format!("{}{}", args[i], args[i + 1]);
            if let Some(parsed_secs) = parse_duration_token(&combined) {
                duration_secs = parsed_secs;
                i += 2;
                continue;
            }
        }

        if let Some(parsed_secs) = parse_duration_token(arg) {
            duration_secs = parsed_secs;
            i += 1;
            continue;
        }

        reason_tokens.push(arg);
        i += 1;
    }

    let mut reason = reason_tokens.join(" ");
    if reason.starts_with('(') && reason.ends_with(')') && reason.len() >= 2 {
        reason = reason[1..reason.len() - 1].trim().to_string();
    }

    if reason.is_empty() {
        reason = "Нарушение правил".to_string();
    }

    let action = if is_mute {
        ActionType::Mute {
            duration_secs,
            reason,
        }
    } else {
        ActionType::Ban {
            duration_secs,
            reason,
        }
    };

    Some(ParsedCommand {
        action,
        target_username,
        target_id,
    })
}

pub fn parse_duration_token(token: &str) -> Option<i64> {
    let lower = token.to_lowercase();
    let clean = lower.trim_matches(|c: char| c == '(' || c == ')' || c == ',');

    if clean == "навсегда" || clean == "перм" || clean == "perm" || clean == "0" {
        return Some(0);
    }

    let re = Regex::new(r"^(\d+)([а-яa-z]+)?$").ok()?;
    let caps = re.captures(clean)?;
    let num = caps.get(1)?.as_str().parse::<i64>().ok()?;
    let unit = caps.get(2).map(|m| m.as_str()).unwrap_or("м");

    match unit {
        "с" | "сек" | "секунд" | "секунды" | "s" | "sec" => Some(num),
        "м" | "мин" | "минут" | "минуты" | "минута" | "m" | "min" => Some(num * 60),
        "ч" | "час" | "часа" | "часов" | "h" | "hour" | "hours" => Some(num * 3600),
        "д" | "день" | "дня" | "дней" | "d" | "day" | "days" => Some(num * 86400),
        "н" | "нед" | "неделя" | "недели" | "недель" | "w" | "week" | "weeks" => Some(num * 86400 * 7),
        "мес" | "месяц" | "месяца" | "месяцев" | "mo" | "month" => Some(num * 86400 * 30),
        _ => None,
    }
}

pub fn extract_target(args: &[&str]) -> (Option<String>, Option<u64>) {
    let mut username = None;
    let mut id = None;

    for arg in args {
        if arg.starts_with('@') && username.is_none() {
            username = Some(arg.trim_start_matches('@').to_string());
        } else if id.is_none() && arg.len() >= 6 && arg.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(parsed) = arg.parse::<u64>() {
                id = Some(parsed);
            }
        }
    }

    (username, id)
}

fn extract_target_and_reason(args: &[&str]) -> (Option<String>, Option<u64>, String) {
    let mut username = None;
    let mut id = None;
    let mut reason_tokens = Vec::new();

    for arg in args {
        if arg.starts_with('@') && username.is_none() {
            username = Some(arg.trim_start_matches('@').to_string());
        } else if id.is_none() && username.is_none() && arg.len() >= 6 && arg.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(parsed) = arg.parse::<u64>() {
                id = Some(parsed);
            } else {
                reason_tokens.push(*arg);
            }
        } else {
            reason_tokens.push(*arg);
        }
    }

    let mut reason = reason_tokens.join(" ");
    if reason.starts_with('(') && reason.ends_with(')') && reason.len() >= 2 {
        reason = reason[1..reason.len() - 1].trim().to_string();
    }

    (username, id, reason)
}

pub fn parse_sub_timed_target(args: &[&str], default_secs: i64) -> (Option<String>, Option<u64>, i64) {
    let mut target_username = None;
    let mut target_id = None;
    let mut duration_secs = default_secs;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        if arg.starts_with('@') && target_username.is_none() {
            target_username = Some(arg.trim_start_matches('@').to_string());
            i += 1;
            continue;
        }
        if target_id.is_none() && target_username.is_none() && arg.len() >= 6 && arg.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(id) = arg.parse::<u64>() {
                target_id = Some(id);
                i += 1;
                continue;
            }
        }
        if i + 1 < args.len() {
            let combined = format!("{}{}", args[i], args[i + 1]);
            if let Some(parsed) = parse_duration_token(&combined) {
                duration_secs = parsed;
                i += 2;
                continue;
            }
        }
        if let Some(parsed) = parse_duration_token(arg) {
            duration_secs = parsed;
            i += 1;
            continue;
        }
        i += 1;
    }
    (target_username, target_id, duration_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translator_does_not_shadow_coin_transfer() {
        assert!(matches!(
            parse_apex_command("/tr en Привет").map(|c| c.action),
            Some(ActionType::Translate)
        ));
        assert!(matches!(
            parse_apex_command("/translate he שלום").map(|c| c.action),
            Some(ActionType::Translate)
        ));
        assert!(matches!(
            parse_apex_command("/transfer @user 10").map(|c| c.action),
            Some(ActionType::Transfer { .. })
        ));
        assert!(matches!(
            parse_apex_command("/idea Добавить идею").map(|c| c.action),
            Some(ActionType::Idea)
        ));
        assert!(matches!(
            parse_apex_command("/casino").map(|c| c.action),
            Some(ActionType::CasinoLobby)
        ));
        assert!(matches!(
            parse_apex_command("/casino 50").map(|c| c.action),
            Some(ActionType::Casino { bet: 50 })
        ));
    }
}
