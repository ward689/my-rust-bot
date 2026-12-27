//! 🛡️ Apex SafeLink — предупреждения о подозрительных ссылках.
//!
//! Модуль не удаляет и не блокирует сообщения: он лишь мягко предупреждает
//! участника, если ссылка выглядит фишинговой или скамной. Проверка работает
//! только по видимым признакам (домен, TLD, бренд, слова-приманки), без
//! сетевых запросов к самим ссылкам.
//!
//! Вызов: [`check_message_links`] — возвращает `true`, если предупреждение
//! было отправлено. Ссылки от ботов, администраторов/владельцев и команды
//! не проверяются.

use crate::auto_delete::AutoDeleteSendExt;
use crate::config::Config;
use crate::db::Database;
use crate::logger::html_escape;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;
use teloxide::prelude::*;
use teloxide::types::{Message, MessageEntityKind, ParseMode};

/// Максимум ссылок, которые перечисляем в одном предупреждении.
pub const MAX_LINKS_IN_WARNING: usize = 4;

/// Домены, которым мы доверяем и НЕ проверяем их по эвристикам.
/// Совпадение — по самому домену или его поддомену (`en.wikipedia.org`).
pub const SAFE_DOMAINS: &[&str] = &[
    "t.me",
    "telegram.me",
    "telegram.dog",
    "telegram.org",
    "telegra.ph",
    "graph.org",
    "youtube.com",
    "youtu.be",
    "youtube-nocookie.com",
    "github.com",
    "github.io",
    "githubusercontent.com",
    "gitlab.com",
    "bitbucket.org",
    "wikipedia.org",
    "wikimedia.org",
    "google.com",
    "google.ru",
    "google.co.il",
    "googleusercontent.com",
    "gstatic.com",
    "yandex.ru",
    "yandex.com",
    "yandex.by",
    "ya.ru",
    "instagram.com",
    "vk.com",
    "vk.ru",
    "vkontakte.ru",
    "ok.ru",
    "wa.me",
    "whatsapp.com",
    "whatsapp.net",
    "facebook.com",
    "fb.com",
    "threads.net",
    "x.com",
    "twitter.com",
    "linkedin.com",
    "pinterest.com",
    "snapchat.com",
    "tiktok.com",
    "reddit.com",
    "twitch.tv",
    "spotify.com",
    "soundcloud.com",
    "netflix.com",
    "apple.com",
    "icloud.com",
    "microsoft.com",
    "office.com",
    "live.com",
    "outlook.com",
    "gmail.com",
    "dropbox.com",
    "notion.so",
    "openai.com",
    "chatgpt.com",
    "anthropic.com",
    "claude.ai",
    "cloudflare.com",
    "mozilla.org",
    "w3.org",
    "stackoverflow.com",
    "stackexchange.com",
    "python.org",
    "rust-lang.org",
    "crates.io",
    "docs.rs",
    "npmjs.com",
    "pypi.org",
    "archive.org",
    "booking.com",
    "airbnb.com",
    "amazon.com",
    "ebay.com",
    "aliexpress.com",
    "paypal.com",
    "stripe.com",
    "wise.com",
    "visa.com",
    "mastercard.com",
    "binance.com",
    "bybit.com",
    "okx.com",
    "coinbase.com",
    "kraken.com",
    "coinmarketcap.com",
    "coingecko.com",
    "ozon.ru",
    "wildberries.ru",
    "avito.ru",
    "megamarket.ru",
    "dns-shop.ru",
    "mvideo.ru",
    "citilink.ru",
    "onlinetrade.ru",
    "kuper.ru",
    "samokat.ru",
    "2gis.ru",
    "2gis.com",
    "tutu.ru",
    "rzd.ru",
    "aeroflot.ru",
    "s7.ru",
    "sberbank.ru",
    "sberbank.com",
    "tinkoff.ru",
    "tbank.ru",
    "alfabank.ru",
    "gosuslugi.ru",
    "mos.ru",
    "mail.ru",
    "rutube.ru",
    "kinopoisk.ru",
    "ivi.ru",
    "okko.tv",
    "wink.ru",
    "hh.ru",
    "ria.ru",
    "rbc.ru",
    "lenta.ru",
    "rt.com",
    "bbc.com",
    "bbc.co.uk",
    "cnn.com",
    "nytimes.com",
    "washingtonpost.com",
    "theguardian.com",
    "forbes.com",
    "habr.com",
    "vc.ru",
    "pikabu.ru",
    "dzen.ru",
    "gov.il",
    "yad2.co.il",
    "bankhapoalim.co.il",
    "leumi.co.il",
    "cal-online.co.il",
    "clalit.org.il",
    "maccabi4u.co.il",
    "meuhedet.co.il",
    "alljobs.co.il",
    "walla.co.il",
    "ynet.co.il",
    "mako.co.il",
    "n12.co.il",
    "kan.org.il",
    "timesofisrael.com",
    "jpost.com",
    "haaretz.co.il",
    "globes.co.il",
    "calcalist.co.il",
    "zap.co.il",
    "ksp.co.il",
    "bug.co.il",
    "ivory.co.il",
    "super-pharm.co.il",
    "waze.com",
    "moovitapp.com",
    "elal.com",
    "isracard.co.il",
    "max.co.il",
    "bit.co.il",
    "paybox.co.il",
    "cellcom.co.il",
    "partner.co.il",
    "pelephone.co.il",
    "hot.net.il",
    "bezeq.co.il",
    "yes.co.il",
];

/// Известные сокращатели ссылок: домен назначения скрыт.
pub const SHORTENER_DOMAINS: &[&str] = &[
    "bit.ly",
    "bitly.com",
    "tinyurl.com",
    "goo.gl",
    "t.co",
    "ow.ly",
    "is.gd",
    "v.gd",
    "cutt.ly",
    "cutt.us",
    "rb.gy",
    "rb.link",
    "shorturl.at",
    "shorturl.ae",
    "shorturl.com",
    "clck.ru",
    "clc.am",
    "vk.cc",
    "u.to",
    "rebrand.ly",
    "bit.do",
    "adf.ly",
    "s.id",
    "lnkd.in",
    "tiny.cc",
    "soo.gd",
    "qps.ru",
    "dlvr.it",
    "shrtco.de",
    "bl.ink",
    "urlz.fr",
    "t.ly",
    "surl.li",
    "shorte.st",
    "bc.vc",
    "ouo.io",
    "exe.io",
    "adshrink.it",
    "gplinks.co",
    "za.gl",
    "mtl.pw",
    "tii.ai",
    "x.co",
    "mcaf.ee",
    "su.pr",
    "twurl.nl",
    "snipurl.com",
    "budurl.com",
    "ity.im",
    "yourls.org",
    "short.link",
    "urlgeni.us",
    "trib.al",
    "flip.it",
    "ift.tt",
    "wp.me",
    "buff.ly",
    "2.gy",
    "4ty.me",
    "7.ly",
    "chilp.it",
    "clicky.me",
    "git.io",
    "kl.am",
    "moourl.com",
    "nn.gg",
    "po.st",
    "qr.ae",
    "qr.net",
    "tr.im",
    "url.ie",
];

/// TLD, которые чаще всего используются в фишинге и скам-раздачах.
pub const SUSPICIOUS_TLDS: &[&str] = &[
    "tk", "ml", "ga", "cf", "gq", "xyz", "top", "click", "link", "buzz", "work", "loan", "win",
    "bid", "icu", "cyou", "sbs", "rest", "quest", "monster", "cam", "lol", "fit", "zip", "mov",
    "mom", "bond", "autos", "boats", "hair", "beauty", "skin", "makeup", "tattoo", "christmas",
    "stream", "download", "racing", "review", "country", "kim", "cricket", "date", "faith", "men",
    "accountant", "science", "party", "trade", "gdn", "webcam", "support", "help", "bar", "cfd",
    "pw", "cc", "ws", "su", "club",
];

/// «Длинные» бренды: ищем подстроку в метке/сжатом домене.
const LONG_BRANDS: &[(&str, &str)] = &[
    ("telegram", "Telegram"),
    ("telegran", "Telegram"),
    ("teligram", "Telegram"),
    ("telergam", "Telegram"),
    ("whatsapp", "WhatsApp"),
    ("whatsap", "WhatsApp"),
    ("instagram", "Instagram"),
    ("instagran", "Instagram"),
    ("tiktok", "TikTok"),
    ("youtube", "YouTube"),
    ("youtub", "YouTube"),
    ("google", "Google"),
    ("g00gle", "Google"),
    ("gmail", "Gmail"),
    ("icloud", "iCloud"),
    ("microsoft", "Microsoft"),
    ("discord", "Discord"),
    ("binance", "Binance"),
    ("bybit", "Bybit"),
    ("coinbase", "Coinbase"),
    ("kraken", "Kraken"),
    ("metamask", "MetaMask"),
    ("trustwallet", "Trust Wallet"),
    ("steamcommunity", "Steam"),
    ("steampowered", "Steam"),
    ("netflix", "Netflix"),
    ("spotify", "Spotify"),
    ("paypal", "PayPal"),
    ("facebook", "Facebook"),
    ("faceb00k", "Facebook"),
    ("sberbank", "Сбербанк"),
    ("tinkoff", "Тинькофф"),
    ("tbank", "Т-Банк"),
    ("alfabank", "Альфа-Банк"),
    ("wildberries", "Wildberries"),
    ("yandex", "Яндекс"),
    ("yoomoney", "ЮMoney"),
    ("qiwi", "QIWI"),
    ("webmoney", "WebMoney"),
    ("advcash", "AdvCash"),
    ("payeer", "Payeer"),
    ("gosuslugi", "Госуслуги"),
    ("kinopoisk", "Кинопоиск"),
    ("rutube", "Rutube"),
    ("avito", "Avito"),
    ("steam", "Steam"),
];

/// «Короткие» бренды: ищем совпадение с начала метки или целый токен
/// (чтобы `apple-gift.com` ловился, а `pineapple.com` — нет).
const SHORT_BRANDS: &[(&str, &str)] = &[
    ("vk", "ВКонтакте"),
    ("sber", "Сбербанк"),
    ("ozon", "Ozon"),
    ("okx", "OKX"),
    ("apple", "Apple"),
];

/// Однозначные «скамные» токены (ищутся подстрокой в буквенно-цифровой
/// склейке URL). Сюда не попадают короткие общие слова вроде `ton`/`free`.
const STRONG_SCAM_TOKENS: &[&str] = &[
    "airdrop",
    "giveaway",
    "giveaways",
    "nitro",
    "crypto",
    "bonus",
    "bonuses",
    "claim",
    "prize",
    "prizes",
    "whitelist",
    "presale",
    "payout",
    "withdraw",
    "doubler",
    "freebie",
    "metamask",
    "trustwallet",
    "seedphrase",
    "promocode",
    "giftcard",
    "giftcards",
    "steamgift",
    "steamgifts",
    "robux",
    "vbucks",
    "csgoskins",
    "csgobet",
    "freecase",
    "opencase",
    "freemoney",
    "airdropclaim",
    "tokenclaim",
    "claimreward",
    // Русскоязычные приманки.
    "розыгрыш",
    "раздача",
    "промокод",
    "бесплатн",
    "выигрыш",
    "крипт",
];

const LURE_WORDS: &[&str] = &[
    "free", "gift", "gifts", "bonus", "claim", "win", "winner", "get", "earn", "daily",
    "exclusive", "promo", "seed", "telegram", "steam", "discord", "give", "grab", "receive",
];

const REWARD_WORDS: &[&str] = &[
    "nitro", "steam", "telegram", "stars", "premium", "coins", "coin", "ton", "usdt", "btc",
    "eth", "nft", "airdrop", "robux", "vbucks", "skins", "gift", "gifts", "money", "cash",
    "dollars", "rubles", "rub", "diamonds", "keys", "case", "cases", "drop", "prize", "prizes",
    "reward", "rewards", "sub", "subscription", "boost", "crypto", "balance", "bonus", "code",
    "phrase", "card", "cards", "account", "accounts", "pass", "access",
];

static URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:https?://[^\s<>"']+|www\.[^\s<>"']+|\b(?:t\.me|telegram\.me|telegram\.dog|telegra\.ph|youtu\.be|bit\.ly|tinyurl\.com|goo\.gl|clck\.ru|vk\.cc|is\.gd|cut\.ly|rb\.gy|shorturl\.at|ow\.ly)/[^\s<>"']*)"#,
    )
    .expect("корректный regex для URL")
});

/// Разбор ссылки: реальный хост (после возможного `userinfo@`) и признак
/// трюка с `@` в authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub host: String,
    pub userinfo: bool,
}

/// Результат проверки одной ссылки: видимый домен и причины предупреждения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkVerdict {
    pub host: String,
    pub reasons: Vec<String>,
}

/// Добавляет схему к «голым» ссылкам (`t.me/...`, `www....`, `bit.ly/...`).
pub fn normalize_url(raw: &str) -> String {
    let raw = raw.trim();
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        raw.to_string()
    } else {
        format!("https://{}", raw)
    }
}

/// Срезает хвостовую пунктуацию, не ломая парные скобки в URL
/// (`.../Foo_(bar)`), но убирая лишнюю `)` из `(https://.../x)`.
pub fn trim_url_trailing(raw: &str) -> &str {
    let mut end = raw.trim_end().len();
    loop {
        let Some(ch) = raw[..end].chars().last() else {
            break;
        };
        let trim = match ch {
            '.' | ',' | ';' | ':' | '!' | '?' | '»' | '«' | '"' | '\'' | '…' | '`' => true,
            ')' => raw[..end].matches(')').count() > raw[..end].matches('(').count(),
            ']' => raw[..end].matches(']').count() > raw[..end].matches('[').count(),
            '}' => raw[..end].matches('}').count() > raw[..end].matches('{').count(),
            _ => false,
        };
        if !trim {
            break;
        }
        end -= ch.len_utf8();
    }
    raw[..end].trim()
}

/// Достаёт уникальные ссылки из текста/подписи. Понимает `http(s)://`,
/// `www.`, а также популярные «голые» ссылки (`t.me/...`, `bit.ly/...`).
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for m in URL_RE.find_iter(text) {
        let raw = trim_url_trailing(m.as_str());
        if raw.is_empty() {
            continue;
        }
        let normalized = normalize_url(raw);
        if seen.insert(normalized.to_ascii_lowercase()) {
            out.push(normalized);
        }
    }
    out
}

/// Вырезает подстроку по UTF-16 offset/length (так Telegram задаёт offsets
/// сущностей). Возвращает `None`, если границы не совпадают с символами.
fn utf16_slice(text: &str, offset: usize, length: usize) -> Option<&str> {
    let end_target = offset.checked_add(length)?;
    let mut utf16_pos = 0usize;
    let mut start_byte: Option<usize> = if offset == 0 { Some(0) } else { None };
    let mut end_byte: Option<usize> = if end_target == 0 { Some(0) } else { None };
    for (byte_idx, ch) in text.char_indices() {
        if start_byte.is_none() && utf16_pos == offset {
            start_byte = Some(byte_idx);
        }
        if end_byte.is_none() && utf16_pos == end_target {
            end_byte = Some(byte_idx);
        }
        if start_byte.is_some() && end_byte.is_some() {
            break;
        }
        utf16_pos += ch.len_utf16();
    }
    if start_byte.is_none() && utf16_pos == offset {
        start_byte = Some(text.len());
    }
    if end_byte.is_none() && utf16_pos == end_target {
        end_byte = Some(text.len());
    }
    match (start_byte, end_byte) {
        (Some(s), Some(e)) if s <= e => Some(&text[s..e]),
        _ => None,
    }
}

/// Это команда (в т.ч. `!спасибо` или `апекс ...`)? Ссылки в командах не
/// проверяем: это могут быть аргументы админских/служебных команд.
pub fn is_command_text(text: &str) -> bool {
    let t = text.trim_start();
    if t.is_empty() {
        return false;
    }
    if let Some(rest) = t.strip_prefix('/') {
        return rest.chars().next().map(|c| c.is_alphabetic()).unwrap_or(false);
    }
    if let Some(rest) = t.strip_prefix('!') {
        let token = rest.split_whitespace().next().unwrap_or("");
        let token = token.split('@').next().unwrap_or("");
        return !token.is_empty()
            && token.chars().count() <= 24
            && token.chars().all(|c| c.is_alphabetic() || c == '_');
    }
    let lower = t.to_lowercase();
    lower == "апекс" || lower.starts_with("апекс ") || lower.starts_with("apex ")
}

/// Разбор authority: реальный хост, порт отбрасывается, `@` до хоста
/// помечается как userinfo-трюк.
pub fn parse_url_host(raw: &str) -> Option<ParsedUrl> {
    let normalized = normalize_url(raw);
    let lower = normalized.to_ascii_lowercase();
    let scheme_end = lower.find("://")?;
    let rest = &normalized[scheme_end + 3..];
    let authority_end = rest
        .find(|c| matches!(c, '/' | '?' | '#' | '\\'))
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (!u.is_empty(), h),
        None => (false, authority),
    };
    let hostport = hostport.trim();
    if hostport.is_empty() {
        return None;
    }
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        let end = stripped.find(']')?;
        format!("[{}]", &stripped[..end])
    } else {
        match hostport.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                h.to_string()
            }
            _ => hostport.to_string(),
        }
    };
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some(ParsedUrl { host, userinfo })
}

/// Домен (или его поддомен) в белом списке?
pub fn is_allowlisted_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h);
    SAFE_DOMAINS
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{}", d)))
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{}", domain))
}

/// Ссылка через известный сокращатель?
pub fn is_shortener(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    SHORTENER_DOMAINS.iter().any(|d| host_matches_domain(&h, d))
}

/// Хост — IPv4/IPv6 или числовой/hex IP-адрес?
pub fn is_ip_host(host: &str) -> bool {
    let h = host.trim();
    if h.starts_with('[') && h.ends_with(']') {
        return true;
    }
    if h.matches(':').count() >= 2 {
        return true;
    }
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.chars().all(|c| c.is_ascii_digit())
                && p.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
        })
    {
        return true;
    }

    // Десятичный/hex IP вида http://2130706433/ или http://0x7f000001/.
    if h.len() >= 7 && h.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if let Some(hex) = h.strip_prefix("0x") {
        if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return true;
        }
    }
    false
}

/// Punycode-метка (`xn--...`) в домене?
pub fn has_punycode(host: &str) -> bool {
    host.split('.')
        .any(|label| label.starts_with("xn--"))
}

/// В домене смешаны латиница и кириллица/греческий (визуальная подмена
/// букв, например `telegrаm` с кириллической «а»)? Обычные латинские
/// диакритики (`café.de`) сюда не относятся.
pub fn has_mixed_scripts(host: &str) -> bool {
    let mut latin = false;
    let mut cyrillic = false;
    let mut greek = false;
    for ch in host.chars() {
        if ch.is_ascii_alphabetic() {
            latin = true;
        } else if ('\u{0400}'..='\u{04FF}').contains(&ch) {
            cyrillic = true;
        } else if ('\u{0370}'..='\u{03FF}').contains(&ch) {
            greek = true;
        }
    }
    (latin && (cyrillic || greek)) || (cyrillic && greek)
}

/// Подозрительная зона домена (если есть).
pub fn suspicious_tld(host: &str) -> Option<&'static str> {
    let tld = host.trim_end_matches('.').rsplit('.').next()?.to_ascii_lowercase();
    SUSPICIOUS_TLDS.iter().find(|t| **t == tld).copied()
}

/// Домен похож на известный бренд, но не является его официальным сайтом
/// (официальные домены отсекаются белым списком до вызова).
pub fn brand_lookalike(host: &str) -> Option<&'static str> {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let raw_labels: Vec<&str> = h.split('.').filter(|label| !label.is_empty()).collect();
    let labels: Vec<String> = raw_labels
        .iter()
        .map(|label| {
            label
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
        })
        .filter(|label| !label.is_empty())
        .collect();
    if labels.is_empty() {
        return None;
    }
    let compact = labels.concat();

    // Маскировка под t.me: t.me-gift.com / tme-gift.com / tme.evil.com.
    if h.starts_with("t.me-") || h.starts_with("tme-") || h.starts_with("tme.") {
        return Some("t.me");
    }

    for (brand, display) in LONG_BRANDS {
        if labels.iter().any(|l| l.contains(brand)) || compact.contains(brand) {
            return Some(display);
        }
    }
    for (brand, display) in SHORT_BRANDS {
        let matched = labels.iter().any(|label| label.starts_with(brand))
            || raw_labels.iter().any(|label| {
                label
                    .split('-')
                    .any(|token| !token.is_empty() && token == *brand)
            });
        if matched {
            return Some(display);
        }
    }
    None
}

/// Слишком сложный домен: много поддоменов или дефисов.
pub fn looks_complex_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.');
    let labels = h.split('.').filter(|l| !l.is_empty()).count();
    let hyphens = h.matches('-').count();
    labels >= 5 || hyphens >= 3
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Базовое percent-декодирование (для поиска слов-приманок в URL).
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Ищет слова-приманки в домене/пути/параметрах ссылки
/// (airdrop, giveaway, free-nitro, crypto-bonus, promo code и т.п.).
pub fn scam_keyword(raw: &str) -> Option<String> {
    let decoded = percent_decode(raw).to_lowercase();
    let tokens: Vec<String> = decoded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let compact: String = tokens.concat();

    for kw in STRONG_SCAM_TOKENS {
        if compact.contains(kw) {
            return Some((*kw).to_string());
        }
    }
    for pair in tokens.windows(2) {
        if LURE_WORDS.contains(&pair[0].as_str()) && REWARD_WORDS.contains(&pair[1].as_str()) {
            return Some(format!("{} {}", pair[0], pair[1]));
        }
    }
    None
}

/// Полная проверка одной ссылки. `None` — ссылка безопасна/в белом списке
/// либо недостаточно признаков для предупреждения.
pub fn analyze_url(raw: &str) -> Option<LinkVerdict> {
    let parsed = parse_url_host(raw)?;
    let host = parsed.host.as_str();
    if is_allowlisted_host(host) {
        return None;
    }

    let mut reasons: Vec<String> = Vec::new();
    if parsed.userinfo {
        reasons.push("маскировка под чужой домен (в ссылке есть @)".to_string());
    }
    if is_shortener(host) {
        reasons.push("сокращающая ссылка скрывает настоящий адрес".to_string());
    }
    if is_ip_host(host) {
        reasons.push("ссылка ведёт на IP-адрес, а не на домен".to_string());
    }
    if has_punycode(host) {
        reasons.push("punycode-домен (может маскировать кириллицу/латиницу)".to_string());
    } else if has_mixed_scripts(host) {
        reasons.push("смешанные алфавиты в домене (маскировка под латиницу)".to_string());
    }
    if let Some(tld) = suspicious_tld(host) {
        reasons.push(format!("подозрительная зона .{}", tld));
    }
    if let Some(brand) = brand_lookalike(host) {
        reasons.push(format!(
            "домен похож на бренд «{}», но это не его официальный сайт",
            brand
        ));
    }
    if let Some(kw) = scam_keyword(raw) {
        reasons.push(format!("в ссылке есть приманка «{}»", kw));
    }
    if looks_complex_host(host) {
        reasons.push("слишком сложный домен (много поддоменов/дефисов)".to_string());
    }

    if reasons.is_empty() {
        None
    } else {
        Some(LinkVerdict {
            host: host.to_string(),
            reasons,
        })
    }
}

/// Обрезает слишком длинный домен, чтобы предупреждение гарантированно
/// помещалось в лимит Telegram (4096 символов).
fn display_host(host: &str) -> String {
    if host.chars().count() <= 80 {
        host.to_string()
    } else {
        let mut out: String = host.chars().take(79).collect();
        out.push('…');
        out
    }
}

fn build_warning(verdicts: &[LinkVerdict]) -> String {
    let total = verdicts.len();
    let mut lines = String::new();
    for v in verdicts.iter().take(MAX_LINKS_IN_WARNING) {
        lines.push_str(&format!(
            "• <code>{}</code> — {}\n",
            html_escape(&display_host(&v.host)),
            html_escape(&v.reasons.join("; "))
        ));
    }
    if total > MAX_LINKS_IN_WARNING {
        lines.push_str(&format!(
            "• …и ещё {} подозрительных ссылок\n",
            total - MAX_LINKS_IN_WARNING
        ));
    }
    format!(
        "⚠️ <b>Проверь ссылку перед переходом</b>\n\
         {}\
         \n🤔 Это не обязательно мошенничество, но такие ссылки часто ведут на фишинг и скам. \
         Не вводи данные, коды и пароли и не переходи по ссылке, если не доверяешь отправителю.",
        lines
    )
}

/// Проверяет ссылки в сообщении (текст или подпись, включая скрытые
/// `TextLink`-сущности). При подозрении отправляет ОДНО предупреждение
/// в чат (через автоудаление) и возвращает `true`. Сообщение не удаляется.
pub async fn check_message_links(bot: &Bot, msg: &Message, db: &Database, cfg: &Config) -> bool {
    let Some(from_user) = msg.from.as_ref() else {
        return false;
    };
    if from_user.is_bot {
        return false;
    }

    let text = msg.text().or_else(|| msg.caption()).unwrap_or("");
    if text.trim().is_empty() {
        return false;
    }
    if is_command_text(text) {
        return false;
    }

    let mut candidates = extract_urls(text);
    // Сущности Telegram: скрытые ссылки TextLink («нажми сюда» → URL) и
    // Url-сущности, которые могут содержать домен без схемы (`phish.xyz`).
    let entities = msg
        .entities()
        .or_else(|| msg.caption_entities())
        .unwrap_or(&[]);
    let push_candidate = |raw: &str, candidates: &mut Vec<String>| {
        let raw = trim_url_trailing(raw);
        if raw.is_empty() {
            return;
        }
        let normalized = normalize_url(raw);
        if !candidates
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&normalized))
        {
            candidates.push(normalized);
        }
    };
    for entity in entities {
        match &entity.kind {
            MessageEntityKind::TextLink { url } => {
                if url.scheme() == "http" || url.scheme() == "https" {
                    push_candidate(url.as_str(), &mut candidates);
                }
            }
            MessageEntityKind::Url => {
                if let Some(raw) = utf16_slice(text, entity.offset, entity.length) {
                    push_candidate(raw, &mut candidates);
                }
            }
            _ => {}
        }
    }
    if candidates.is_empty() {
        return false;
    }

    let mut seen_hosts: HashSet<String> = HashSet::new();
    let mut suspicious: Vec<LinkVerdict> = Vec::new();
    for raw in &candidates {
        if let Some(verdict) = analyze_url(raw) {
            // Один домен — одно предупреждение, даже если ссылок на него несколько.
            if seen_hosts.insert(verdict.host.clone()) {
                suspicious.push(verdict);
            }
        }
    }
    if suspicious.is_empty() {
        return false;
    }

    // Не предупреждаем владельцев и администраторов (включая глобальных
    // админов/доверенных). Проверяем только когда ссылка уже признана
    // подозрительной, чтобы не дёргать getChatAdministrators на каждый URL.
    if crate::handlers::group::is_group_admin_or_owner(bot, db, cfg, from_user.id.0, msg.chat.id.0)
        .await
    {
        return false;
    }

    let warning = build_warning(&suspicious);
    bot.send_message_auto(msg.chat.id, warning)
        .parse_mode(ParseMode::Html)
        .disable_notification(true)
        .await
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasons(raw: &str) -> Vec<String> {
        analyze_url(raw).map(|v| v.reasons).unwrap_or_default()
    }

    fn has_reason(raw: &str, needle: &str) -> bool {
        reasons(raw).iter().any(|r| r.contains(needle))
    }

    #[test]
    fn extracts_http_and_bare_urls() {
        let text = "Смотри https://example.com/page, и ещё t.me/somechannel и www.example.org/x";
        let urls = extract_urls(text);
        assert_eq!(
            urls,
            vec![
                "https://example.com/page",
                "https://t.me/somechannel",
                "https://www.example.org/x"
            ]
        );
    }

    #[test]
    fn extracts_shortener_without_scheme() {
        assert_eq!(extract_urls("пиши bit.ly/abc"), vec!["https://bit.ly/abc"]);
    }

    #[test]
    fn trims_trailing_punctuation_and_unbalanced_brackets() {
        let urls = extract_urls("(https://evil.example/x). И ещё https://evil.example/y, всё");
        assert_eq!(
            urls,
            vec!["https://evil.example/x", "https://evil.example/y"]
        );
    }

    #[test]
    fn keeps_balanced_parentheses_in_wikipedia_url() {
        let urls = extract_urls("https://en.wikipedia.org/wiki/Foo_(bar)");
        assert_eq!(urls, vec!["https://en.wikipedia.org/wiki/Foo_(bar)"]);
    }

    #[test]
    fn deduplicates_urls_case_insensitively() {
        let urls = extract_urls("https://Example.com/x https://example.com/x");
        assert_eq!(urls.len(), 1);
    }

    #[test]
    fn no_urls_for_plain_text() {
        assert!(extract_urls("привет, как дела? без ссылок").is_empty());
    }

    #[test]
    fn utf16_slice_handles_emoji_and_cyrillic_offsets() {
        // Эмодзи занимает 2 UTF-16 code unit, поэтому URL начинается с offset 3.
        let text = "\u{1F600} https://evil.xyz";
        assert_eq!(utf16_slice(text, 3, 16), Some("https://evil.xyz"));
        let cyr = "привет https://evil.xyz";
        assert_eq!(utf16_slice(cyr, 7, 16), Some("https://evil.xyz"));
        // Разрез внутри суррогатной пары — недопустимая граница.
        assert_eq!(utf16_slice(text, 1, 1), None);
        assert_eq!(utf16_slice(text, 3, 9999), None);
    }

    #[test]
    fn detects_commands_and_leaves_regular_text_alone() {
        assert!(is_command_text("/start https://evil.example"));
        assert!(is_command_text("!спасибо https://evil.example"));
        assert!(is_command_text("апекс мут 5м https://evil.example"));
        assert!(!is_command_text("привет https://evil.example"));
        assert!(!is_command_text("!!! https://evil.example"));
        assert!(!is_command_text(""));
    }

    #[test]
    fn allowlist_covers_required_safe_domains_and_subdomains() {
        for host in [
            "t.me",
            "telegram.org",
            "youtube.com",
            "youtu.be",
            "github.com",
            "wikipedia.org",
            "google.com",
            "yandex.ru",
            "instagram.com",
            "vk.com",
            "wa.me",
            "apple.com",
            "ozon.ru",
            "wildberries.ru",
            "gov.il",
            "yad2.co.il",
        ] {
            assert!(is_allowlisted_host(host), "должен быть в белом списке: {host}");
        }
        assert!(is_allowlisted_host("www.youtube.com"));
        assert!(is_allowlisted_host("en.wikipedia.org"));
        assert!(is_allowlisted_host("music.yandex.ru"));
        assert!(!is_allowlisted_host("google.com.evil.xyz"));
        assert!(!is_allowlisted_host("t.me.evil.com"));
        assert!(!is_allowlisted_host("notgoogle.com"));
    }

    #[test]
    fn safe_links_are_not_flagged() {
        for url in [
            "https://t.me/somechannel",
            "https://www.youtube.com/watch?v=abc123",
            "https://youtu.be/abc123",
            "https://github.com/user/repo",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://yad2.co.il/item/123",
            "https://example.com/some/page",
            "https://www.example.com",
            "https://sub.example.co.uk/path",
        ] {
            assert!(analyze_url(url).is_none(), "не должна срабатывать: {url}");
        }
    }

    #[test]
    fn shortener_is_flagged() {
        assert!(has_reason("https://bit.ly/abc", "сокращ"));
        assert!(has_reason("https://www.tinyurl.com/xyz", "сокращ"));
        assert!(has_reason("https://clck.ru/abc", "сокращ"));
    }

    #[test]
    fn ip_addresses_are_flagged() {
        assert!(has_reason("http://192.168.1.10/login", "IP-адрес"));
        assert!(has_reason("http://[2001:db8::1]/x", "IP-адрес"));
        assert!(has_reason("http://2130706433/", "IP-адрес"));
        assert!(is_ip_host("[::1]"));
        assert!(!is_ip_host("example.com"));
        assert!(!is_ip_host("999.1.1.1"));
    }

    #[test]
    fn suspicious_tld_is_flagged() {
        assert!(has_reason("https://promo.example.xyz/", "зона .xyz"));
        assert!(has_reason("https://example.top/", "зона .top"));
        assert_eq!(suspicious_tld("example.xyz"), Some("xyz"));
        assert_eq!(suspicious_tld("example.com"), None);
    }

    #[test]
    fn punycode_and_mixed_scripts_are_flagged() {
        assert!(has_reason("https://xn--80ak6aa92e.com/", "punycode"));
        // «а» здесь кириллическая (U+0430), остальные буквы латинские.
        let mixed = "https://telegr\u{0430}m-gift.com/";
        assert!(has_reason(mixed, "смешанные алфавиты"));
        assert!(has_mixed_scripts("telegr\u{0430}m.com"));
        assert!(!has_mixed_scripts("example.com"));
        assert!(!has_mixed_scripts("\u{043f}\u{0440}\u{0438}\u{043c}\u{0435}\u{0440}.\u{0440}\u{0444}"));
        // Латинская диакритика — не «смешанный алфавит».
        assert!(!has_mixed_scripts("caf\u{00e9}.de"));
    }

    #[test]
    fn brand_lookalikes_are_flagged_but_official_sites_are_safe() {
        assert!(has_reason("https://telegram-premium.com/", "бренд"));
        assert!(has_reason("https://sberbank-gift.ru/", "бренд"));
        assert!(has_reason("https://t.me-gift.com/", "бренд"));
        assert!(has_reason("https://ozon-prize.ru/", "бренд"));
        assert!(has_reason("https://g00gle-login.com/", "бренд"));
        assert!(has_reason("https://apple-gift.com/", "бренд"));
        assert!(has_reason("https://gift-apple.com/", "бренд"));
        assert!(analyze_url("https://www.google.com/search?q=x").is_none());
        assert!(analyze_url("https://sberbank.ru/").is_none());
        assert!(analyze_url("https://ozon.ru/product/1").is_none());
        // «pineapple» не должен считаться брендом Apple.
        assert!(!has_reason("https://pineapple.example.com/", "бренд"));
    }

    #[test]
    fn userinfo_trick_shows_real_host() {
        let verdict = analyze_url("https://t.me@evil.com/login").expect("должно сработать");
        assert_eq!(verdict.host, "evil.com");
        assert!(verdict.reasons.iter().any(|r| r.contains("чужой домен")));
        // Настоящий t.me без userinfo — безопасен.
        assert!(analyze_url("https://t.me/evil_channel").is_none());
    }

    #[test]
    fn too_many_subdomains_or_hyphens_are_flagged() {
        assert!(has_reason(
            "https://login.secure.verify.example.com/",
            "сложный домен"
        ));
        assert!(has_reason(
            "https://my-super-free-gift-shop.com/",
            "сложный домен"
        ));
        assert!(!looks_complex_host("my-shop.com"));
        assert!(!looks_complex_host("www.example.co.uk"));
    }

    #[test]
    fn scam_keywords_in_domain_or_path_are_flagged() {
        assert!(has_reason("https://example.com/airdrop", "приманка"));
        assert!(has_reason("https://example.com/giveaway", "приманка"));
        assert!(has_reason("https://free-nitro.xyz/", "приманка"));
        assert!(has_reason("https://crypto-bonus.example.com/", "приманка"));
        assert!(has_reason("https://example.com/page?promo=code", "приманка"));
        assert!(has_reason("https://example.com/seed-phrase", "приманка"));
        assert!(scam_keyword("https://example.com/free-nitro").is_some());
        assert!(scam_keyword("https://example.com/airdrop").is_some());
        assert!(scam_keyword("https://example.com/free%2Dnitro").is_some());
        assert!(scam_keyword("https://example.com/about").is_none());
    }

    #[test]
    fn keyword_does_not_fire_on_ordinary_words() {
        assert!(scam_keyword("https://example.com/tonight/station").is_none());
        assert!(scam_keyword("https://example.com/freecodecamp").is_none());
        assert!(scam_keyword("https://example.com/feedback").is_none());
    }

    #[test]
    fn reasons_are_combined_and_host_is_visible() {
        let verdict = analyze_url("https://free-nitro.xyz/").expect("должно сработать");
        assert_eq!(verdict.host, "free-nitro.xyz");
        assert!(verdict.reasons.iter().any(|r| r.contains("зона .xyz")));
        assert!(verdict.reasons.iter().any(|r| r.contains("приманка")));
    }

    #[test]
    fn warning_text_escapes_html_and_lists_domains() {
        let verdicts = vec![
            LinkVerdict {
                host: "evil.example".to_string(),
                reasons: vec!["<b>причина</b>".to_string()],
            },
            LinkVerdict {
                host: "bad.example".to_string(),
                reasons: vec!["зона .xyz".to_string()],
            },
        ];
        let text = build_warning(&verdicts);
        assert!(text.contains("evil.example"));
        assert!(text.contains("bad.example"));
        assert!(text.contains("&lt;b&gt;причина&lt;/b&gt;"));
        assert!(!text.contains("<b>причина</b>"));
        assert!(text.contains("не обязательно мошенничество"));
    }

    #[test]
    fn warning_caps_number_of_listed_links() {
        let verdicts: Vec<LinkVerdict> = (0..MAX_LINKS_IN_WARNING + 2)
            .map(|i| LinkVerdict {
                host: format!("bad{}.example", i),
                reasons: vec!["причина".to_string()],
            })
            .collect();
        let text = build_warning(&verdicts);
        assert!(text.contains("…и ещё 2 подозрительных ссылок"));
    }

    #[test]
    fn warning_stays_under_telegram_limit_for_huge_hosts() {
        let verdicts: Vec<LinkVerdict> = (0..MAX_LINKS_IN_WARNING + 2)
            .map(|_| LinkVerdict {
                host: format!("{}.xyz", "a".repeat(4000)),
                reasons: vec!["причина".to_string()],
            })
            .collect();
        let text = build_warning(&verdicts);
        assert!(
            text.chars().count() < 4096,
            "предупреждение слишком длинное: {} символов",
            text.chars().count()
        );
        assert!(text.contains('…'));
    }
}
