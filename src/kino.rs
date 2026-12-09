use crate::handlers::group::html_escape;
use rand::seq::SliceRandom;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};

#[derive(Clone, Debug)]
pub struct KinoOption {
    pub title: String,
    pub year: u16,
    pub genre: String,
    pub tagline: String,
    pub media_type: &'static str, // "movie" or "serial"
}

#[derive(Clone, Debug)]
pub struct KinoTenderSession {
    pub id: String,
    pub chat_id: i64,
    pub genre_key: String,
    pub custom_query: Option<String>,
    pub options: Vec<KinoOption>,
    pub votes: HashMap<u64, usize>, // user_id -> option_idx (0..options.len())
    pub message_id: i32,
    pub created_by: u64,
    pub created_by_name: String,
    pub expires_at: i64,
    pub round: usize,
    pub launched: bool,
}

static KINO_SESSIONS: OnceLock<Mutex<HashMap<String, KinoTenderSession>>> = OnceLock::new();

fn sessions_map() -> &'static Mutex<HashMap<String, KinoTenderSession>> {
    KINO_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn save_session(session: KinoTenderSession) {
    if let Ok(mut guard) = sessions_map().lock() {
        let now = chrono::Utc::now().timestamp();
        guard.retain(|_, s| s.expires_at + 1800 > now && !s.launched);
        guard.insert(session.id.clone(), session);
    }
}

pub fn get_session(session_id: &str) -> Option<KinoTenderSession> {
    sessions_map().lock().ok()?.get(session_id).cloned()
}

pub fn update_session<F, R>(session_id: &str, f: F) -> Option<R>
where
    F: FnOnce(&mut KinoTenderSession) -> R,
{
    let mut guard = sessions_map().lock().ok()?;
    let sess = guard.get_mut(session_id)?;
    Some(f(sess))
}

struct CatalogItem {
    title: &'static str,
    year: u16,
    genre_key: &'static str,
    genre_label: &'static str,
    tagline: &'static str,
    media_type: &'static str,
}

const CATALOG: &[CatalogItem] = &[
    // --- 🔥 ТОП / КУЛЬТ ---
    CatalogItem { title: "Интерстеллар", year: 2014, genre_key: "top", genre_label: "Фантастика · Драма", tagline: "Полёт сквозь червоточину ради спасения человечества", media_type: "movie" },
    CatalogItem { title: "Начало", year: 2010, genre_key: "top", genre_label: "Триллер · Sci-Fi", tagline: "Ограбление внутри многослойных снов", media_type: "movie" },
    CatalogItem { title: "Джентльмены", year: 2019, genre_key: "top", genre_label: "Криминал · Комедия", tagline: "Стильные разборки британской мафии от Гая Ричи", media_type: "movie" },
    CatalogItem { title: "Бойцовский клуб", year: 1999, genre_key: "top", genre_label: "Триллер · Культ", tagline: "Первое правило клуба — никому не рассказывать", media_type: "movie" },
    CatalogItem { title: "Волк с Уолл-стрит", year: 2013, genre_key: "top", genre_label: "Драма · Комедия", tagline: "Безумный взлёт, деньги и вечеринки брокера", media_type: "movie" },
    CatalogItem { title: "Матрица", year: 1999, genre_key: "top", genre_label: "Киберпанк · Экшен", tagline: "Красная таблетка и пробуждение из симуляции", media_type: "movie" },
    CatalogItem { title: "Престиж", year: 2006, genre_key: "top", genre_label: "Детектив · Триллер", tagline: "Смертельное соперничество двух великих иллюзионистов", media_type: "movie" },
    CatalogItem { title: "Остров проклятых", year: 2009, genre_key: "top", genre_label: "Детектив · Триллер", tagline: "Мрачное расследование в психиатрической лечебнице", media_type: "movie" },
    CatalogItem { title: "Дюна: Часть вторая", year: 2024, genre_key: "top", genre_label: "Эпик · Sci-Fi", tagline: "Масштабная битва за Арракис и власть песчаных червей", media_type: "movie" },
    CatalogItem { title: "Зелёная миля", year: 1999, genre_key: "top", genre_label: "Драма · Мистика", tagline: "Трогательная история о чуде в камере смертников", media_type: "movie" },
    CatalogItem { title: "Платформа", year: 2019, genre_key: "top", genre_label: "Триллер · Антиутопия", tagline: "Вертикальная тюрьма, где еда спускается сверху вниз", media_type: "movie" },
    CatalogItem { title: "Паразиты", year: 2019, genre_key: "top", genre_label: "Триллер · Сатира", tagline: "Бедная семья хитро пробирается в дом миллионеров", media_type: "movie" },
    CatalogItem { title: "1+1", year: 2011, genre_key: "top", genre_label: "Драма · Комедия", tagline: "Неожиданная дружба аристократа и парня с окраин", media_type: "movie" },
    CatalogItem { title: "Джокер", year: 2019, genre_key: "top", genre_label: "Психологический триллер", tagline: "Трансформация одинокого комика в символ хаоса", media_type: "movie" },
    CatalogItem { title: "Назад в будущее", year: 1985, genre_key: "top", genre_label: "Приключения · Sci-Fi", tagline: "Путешествие на DeLorean в прошлое родителей", media_type: "movie" },

    // --- 😂 КОМЕДИИ ---
    CatalogItem { title: "Мальчишник в Вегасе", year: 2009, genre_key: "comedy", genre_label: "Комедия · Угар", tagline: "Пропавший жених, тигр в ванной и ноль воспоминаний", media_type: "movie" },
    CatalogItem { title: "Мы — Миллеры", year: 2013, genre_key: "comedy", genre_label: "Комедия · Дорожное", tagline: "Фейковая семья везёт тонну контрабанды через границу", media_type: "movie" },
    CatalogItem { title: "Мачо и ботан", year: 2012, genre_key: "comedy", genre_label: "Комедия · Боевик", tagline: "Два горе-копа под прикрытием возвращаются в школу", media_type: "movie" },
    CatalogItem { title: "Дэдпул", year: 2016, genre_key: "comedy", genre_label: "Экшен · Чёрный юмор", tagline: "Болтливый наёмник с бессмертием ломает четвёртую стену", media_type: "movie" },
    CatalogItem { title: "Проект X: Дорвались", year: 2012, genre_key: "comedy", genre_label: "Комедия · Вечеринка", tagline: "Домашняя тусовка вышла из-под контроля всего города", media_type: "movie" },
    CatalogItem { title: "Большой куш", year: 2000, genre_key: "comedy", genre_label: "Криминальная комедия", tagline: "Бриллиант, цыгане, боксёрские ставки и Гай Ричи", media_type: "movie" },
    CatalogItem { title: "Евротур", year: 2004, genre_key: "comedy", genre_label: "Комедия · Культ", tagline: "Безумное путешествие выпускников по Европе в поисках любви", media_type: "movie" },
    CatalogItem { title: "Третий лишний", year: 2012, genre_key: "comedy", genre_label: "Комедия · Абсурд", tagline: "Оживший плюшевый медведь с крайне дурным характером", media_type: "movie" },
    CatalogItem { title: "SuperПерцы", year: 2007, genre_key: "comedy", genre_label: "Комедия · Школа", tagline: "Двое друзей любой ценой добывают бухло на тусовку", media_type: "movie" },
    CatalogItem { title: "Такси", year: 1998, genre_key: "comedy", genre_label: "Комедия · Гонки", tagline: "Бешеный Peugeot по улицам Марселя и нелепый коп", media_type: "movie" },
    CatalogItem { title: "Одноклассники", year: 2010, genre_key: "comedy", genre_label: "Комедия · Друзья", tagline: "Старые друзья детства отрываются в домике у озера", media_type: "movie" },
    CatalogItem { title: "Зелёная книга", year: 2018, genre_key: "comedy", genre_label: "Трагикомедия · Роуд-муви", tagline: "Вышибала и гениальный пианист в турне по Югу США", media_type: "movie" },
    CatalogItem { title: "Каникулы строгого режима", year: 2009, genre_key: "comedy", genre_label: "Комедия", tagline: "Беглые зэки прячутся вожатыми в детском лагере", media_type: "movie" },
    CatalogItem { title: "Убойные каникулы", year: 2010, genre_key: "comedy", genre_label: "Чёрная комедия", tagline: "Студенты приняли добрых фермеров за маньяков", media_type: "movie" },
    CatalogItem { title: "Борат", year: 2006, genre_key: "comedy", genre_label: "Комедия · Мокьюментари", tagline: "Легендарный репортаж из сердца Америки без цензуры", media_type: "movie" },

    // --- 👻 УЖАСЫ И ТРИЛЛЕР ---
    CatalogItem { title: "Заклятие", year: 2013, genre_key: "horror", genre_label: "Ужасы · Мистика", tagline: "Охотники за призраками против демона на старой ферме", media_type: "movie" },
    CatalogItem { title: "Оно", year: 2017, genre_key: "horror", genre_label: "Хоррор · Стивен Кинг", tagline: "Клоун Пеннивайз охотится на детей в городке Дерри", media_type: "movie" },
    CatalogItem { title: "Синистер", year: 2012, genre_key: "horror", genre_label: "Ужасы · Жуткое", tagline: "Писатель находит на чердаке плёнки с проклятием Багула", media_type: "movie" },
    CatalogItem { title: "Астрал", year: 2010, genre_key: "horror", genre_label: "Мистика · Хоррор", tagline: "Мальчик впадает в кому и попадает в мир злых духов", media_type: "movie" },
    CatalogItem { title: "Поезд в Пусан", year: 2016, genre_key: "horror", genre_label: "Зомби · Триллер", tagline: "Отчаянная борьба за выживание в скоростном поезде", media_type: "movie" },
    CatalogItem { title: "Тихое место", year: 2018, genre_key: "horror", genre_label: "Хоррор · Напряжение", tagline: "Издашь хоть один звук — монстры уже здесь", media_type: "movie" },
    CatalogItem { title: "Прочь", year: 2017, genre_key: "horror", genre_label: "Психологический хоррор", tagline: "Знакомство с родителями девушки оборачивается кошмаром", media_type: "movie" },
    CatalogItem { title: "Семь", year: 1995, genre_key: "horror", genre_label: "Нуар · Триллер", tagline: "Детективы идут по следу маньяка, карающего за 7 грехов", media_type: "movie" },
    CatalogItem { title: "Пила", year: 2004, genre_key: "horror", genre_label: "Триллер · Хоррор", tagline: "Двое просыпаются прикованными в игре на выживание", media_type: "movie" },
    CatalogItem { title: "Реинкарнация", year: 2018, genre_key: "horror", genre_label: "Мрачный хоррор", tagline: "Родовое проклятие срывает крышу всей семье", media_type: "movie" },
    CatalogItem { title: "Молчание ягнят", year: 1991, genre_key: "horror", genre_label: "Триллер · Детектив", tagline: "Агент ФБР просит помощи у гения-каннибала Ганнибала Лектера", media_type: "movie" },
    CatalogItem { title: "Солнцестояние", year: 2019, genre_key: "horror", genre_label: "Фолк-хоррор", tagline: "Светлый шведский фестиваль с леденящими обрядами", media_type: "movie" },
    CatalogItem { title: "Улыбка", year: 2022, genre_key: "horror", genre_label: "Хоррор · Мистика", tagline: "Жуткое проклятие передаётся через зловещую улыбку", media_type: "movie" },
    CatalogItem { title: "Оцепеневшие от страха", year: 2017, genre_key: "horror", genre_label: "Ужасы", tagline: "Паранормальная аномалия атакует сразу несколько квартир", media_type: "movie" },
    CatalogItem { title: "Звонок", year: 2002, genre_key: "horror", genre_label: "Хоррор · Культ", tagline: "Семь дней после просмотра проклятой видеокассеты", media_type: "movie" },

    // --- 🚀 ФАНТАСТИКА / КИБЕРПАНК ---
    CatalogItem { title: "Бегущий по лезвию 2049", year: 2017, genre_key: "scifi", genre_label: "Киберпанк · Нео-нуар", tagline: "Репликант-полицейский раскрывает тайну будущего", media_type: "movie" },
    CatalogItem { title: "Апгрейд", year: 2018, genre_key: "scifi", genre_label: "Киберпанк · Экшен", tagline: "Боевой ИИ-чип в теле мстителя творит жёсткий экшен", media_type: "movie" },
    CatalogItem { title: "Грань будущего", year: 2014, genre_key: "scifi", genre_label: "Sci-Fi · Боевик", tagline: "Солдат умирает и перезапускает битву с пришельцами", media_type: "movie" },
    CatalogItem { title: "Прибытие", year: 2016, genre_key: "scifi", genre_label: "Sci-Fi · Интеллект", tagline: "Лингвист расшифровывает язык пришельцев и природу времени", media_type: "movie" },
    CatalogItem { title: "Пятый элемент", year: 1997, genre_key: "scifi", genre_label: "Фантастика · Драйв", tagline: "Таксист будущего и рыжеволосое чудо спасают галактику", media_type: "movie" },
    CatalogItem { title: "Марсианин", year: 2015, genre_key: "scifi", genre_label: "Космос · Выживание", tagline: "Астронавт выращивает картошку и выживает на Марсе один", media_type: "movie" },
    CatalogItem { title: "Район №9", year: 2009, genre_key: "scifi", genre_label: "Sci-Fi · Экшен", tagline: "Гетто пришельцев в Йоханнесбурге и мутация чиновника", media_type: "movie" },
    CatalogItem { title: "Из машины", year: 2014, genre_key: "scifi", genre_label: "ИИ · Триллер", tagline: "Опасный тест Тьюринга с идеальным киборгом в бункере", media_type: "movie" },
    CatalogItem { title: "Первому игроку приготовиться", year: 2018, genre_key: "scifi", genre_label: "VR · Приключения", tagline: "Охота за пасхалкой в огромной виртуальной вселенной", media_type: "movie" },
    CatalogItem { title: "Алита: Боевой ангел", year: 2019, genre_key: "scifi", genre_label: "Киберпанк · Экшен", tagline: "Киборг-девушка вспоминает древнее боевое искусство", media_type: "movie" },
    CatalogItem { title: "Аватар", year: 2009, genre_key: "scifi", genre_label: "Фантастика · Мир", tagline: "Неоновые джунгли Пандоры и война за планету", media_type: "movie" },
    CatalogItem { title: "Петля времени", year: 2012, genre_key: "scifi", genre_label: "Sci-Fi · Триллер", tagline: "Киллер должен устранить самого себя из будущего", media_type: "movie" },
    CatalogItem { title: "Терминатор 2: Судный день", year: 1991, genre_key: "scifi", genre_label: "Боевик · Легенда", tagline: "Т-800 защищает Джона Коннора от жидкого Т-1000", media_type: "movie" },
    CatalogItem { title: "Элизиум: Рай не на Земле", year: 2013, genre_key: "scifi", genre_label: "Киберпанк · Антиутопия", tagline: "Работяга в экзоскелете прорывается на орбитальную станцию богачей", media_type: "movie" },
    CatalogItem { title: "Трон: Наследие", year: 2010, genre_key: "scifi", genre_label: "Неон · Sci-Fi", tagline: "Неоновые гонки на светоциклах под саундтрек Daft Punk", media_type: "movie" },

    // --- 💥 БОЕВИКИ И КРИМИНАЛ ---
    CatalogItem { title: "Джон Уик", year: 2014, genre_key: "action", genre_label: "Боевик · Ган-фу", tagline: "Легендарный киллер выходит на тропу мести из-за щенка", media_type: "movie" },
    CatalogItem { title: "Безумный Макс: Дорога ярости", year: 2015, genre_key: "action", genre_label: "Экшен · Драйв", tagline: "Двухчасовая адреналиновая погоня по пустоши", media_type: "movie" },
    CatalogItem { title: "Гнев человеческий", year: 2021, genre_key: "action", genre_label: "Боевик · Криминал", tagline: "Хладнокровный Стэйтем устраивается инкассатором ради мести", media_type: "movie" },
    CatalogItem { title: "Тёмный рыцарь", year: 2008, genre_key: "action", genre_label: "Экшен · Криминал", tagline: "Бэтмен против гениального хаоса Джокера Хита Леджера", media_type: "movie" },
    CatalogItem { title: "Никто", year: 2021, genre_key: "action", genre_label: "Боевик · Драйв", tagline: "Тихий семьянин вспоминает прошлое спецагента Найшуллера", media_type: "movie" },
    CatalogItem { title: "Рейд", year: 2011, genre_key: "action", genre_label: "Боевые искусства", tagline: "Спецназ штурмует небоскрёб мафии без единой пощады", media_type: "movie" },
    CatalogItem { title: "Отступники", year: 2006, genre_key: "action", genre_label: "Криминал · Триллер", tagline: "Двойные агенты полиции и мафии ищут крота друг в друге", media_type: "movie" },
    CatalogItem { title: "Законопослушный гражданин", year: 2009, genre_key: "action", genre_label: "Триллер · Месть", tagline: "Гениальный инженер ставит систему правосудия на колени из тюрьмы", media_type: "movie" },
    CatalogItem { title: "Драйв", year: 2011, genre_key: "action", genre_label: "Нео-нуар · Криминал", tagline: "Молчаливый гонщик-каскадёр вляпывается в криминальную разборку", media_type: "movie" },
    CatalogItem { title: "Олдбой", year: 2003, genre_key: "action", genre_label: "Триллер · Детектив", tagline: "15 лет загадочного плена и шокирующая правда в конце", media_type: "movie" },
    CatalogItem { title: "Перевозчик", year: 2002, genre_key: "action", genre_label: "Боевик · Классика", tagline: "Три правила идеального курьера мафии на BMW", media_type: "movie" },
    CatalogItem { title: "Форсаж 3: Токийский дрифт", year: 2006, genre_key: "action", genre_label: "Гонки · Атмосфера", tagline: "Ночной дрифт в Токио, неон и легенда Хан", media_type: "movie" },
    CatalogItem { title: "Лицо со шрамом", year: 1983, genre_key: "action", genre_label: "Мафия · Культ", tagline: "Путь Тони Монтаны от беженца до короля Майами", media_type: "movie" },
    CatalogItem { title: "Схватка", year: 1995, genre_key: "action", genre_label: "Криминал · Легенда", tagline: "Аль Пачино и Де Ниро: лучшая перестрелка в истории кино", media_type: "movie" },
    CatalogItem { title: "Топ Ган: Мэверик", year: 2022, genre_key: "action", genre_label: "Авиа · Адреналин", tagline: "Сверхзвуковые истребители и невозможная миссия пилотов", media_type: "movie" },

    // --- 🌸 АНИМЕ ---
    CatalogItem { title: "Унесённые призраками", year: 2001, genre_key: "anime", genre_label: "Аниме · Фэнтези", tagline: "Миядзаки: девочка спасает родителей в мире духов", media_type: "movie" },
    CatalogItem { title: "Твоё имя", year: 2016, genre_key: "anime", genre_label: "Аниме · Романтика", tagline: "Юноша и девушка меняются телами сквозь время", media_type: "movie" },
    CatalogItem { title: "Ходячий замок", year: 2004, genre_key: "anime", genre_label: "Аниме · Сказка", tagline: "Волшебник Хаул, огненный демон Кальцифер и летающий замок", media_type: "movie" },
    CatalogItem { title: "Форма голоса", year: 2016, genre_key: "anime", genre_label: "Аниме · Драма", tagline: "Трогательная история искупления школьной ошибки", media_type: "movie" },
    CatalogItem { title: "Судзумэ, закрывающая двери", year: 2022, genre_key: "anime", genre_label: "Аниме · Приключения", tagline: "Путешествие по Японии для закрытия порталов бедствий", media_type: "movie" },
    CatalogItem { title: "Дитя погоды", year: 2019, genre_key: "anime", genre_label: "Аниме · Магия", tagline: "Девушка, способная разгонять токийский ливень", media_type: "movie" },
    CatalogItem { title: "Магическая битва 0", year: 2021, genre_key: "anime", genre_label: "Аниме · Экшен", tagline: "Проклятие особого уровня Юты Оккоцу и магия", media_type: "movie" },
    CatalogItem { title: "Клинок, рассекающий демонов: Бесконечный поезд", year: 2020, genre_key: "anime", genre_label: "Аниме · Сёнен", tagline: "Тандзиро и Столп Пламени Рэнгоку против высшей луны", media_type: "movie" },
    CatalogItem { title: "Призрак в доспехах", year: 1995, genre_key: "anime", genre_label: "Аниме · Киберпанк", tagline: "Майор Кусанаги на грани человеческого сознания и сети", media_type: "movie" },
    CatalogItem { title: "Акира", year: 1988, genre_key: "anime", genre_label: "Аниме · Культ", tagline: "Нео-Токио, байкеры и психокинетическая катастрофа", media_type: "movie" },
    CatalogItem { title: "Паприка", year: 2006, genre_key: "anime", genre_label: "Аниме · Психоделика", tagline: "Терапия через чужие сны (вдохновитель фильма Начало)", media_type: "movie" },
    CatalogItem { title: "Хочу съесть твою поджелудочную", year: 2018, genre_key: "anime", genre_label: "Аниме · Драма", tagline: "Невероятно светлая история о ценности каждого дня", media_type: "movie" },
    CatalogItem { title: "Мальчик и птица", year: 2023, genre_key: "anime", genre_label: "Аниме · Фэнтези", tagline: "Новейший философский шедевр Хаяо Миядзаки", media_type: "movie" },
    CatalogItem { title: "Красная черта", year: 2009, genre_key: "anime", genre_label: "Аниме · Безумные гонки", tagline: "Самые сумасшедшие рисованные космические гонки", media_type: "movie" },
    CatalogItem { title: "Человек-бензопила: Истинная сила", year: 2022, genre_key: "anime", genre_label: "Аниме · Экшен", tagline: "Дэндзи, Почита и рубка демонов на полную катушку", media_type: "serial" },

    // --- 📺 СЕРИАЛЫ ---
    CatalogItem { title: "Во все тяжкие", year: 2008, genre_key: "serial", genre_label: "Сериал · Криминал", tagline: "Учитель химии превращается в легендарного Гайзенберга", media_type: "serial" },
    CatalogItem { title: "Пацаны", year: 2019, genre_key: "serial", genre_label: "Сериал · Сатира", tagline: "Жёсткая правда о коррумпированных супергероях", media_type: "serial" },
    CatalogItem { title: "Аркейн", year: 2021, genre_key: "serial", genre_label: "Анимация · Стимпанк", tagline: "Вай и Джинкс между роскошным Пилтовером и мрачным Зауном", media_type: "serial" },
    CatalogItem { title: "Киберпанк: Бегущие по краю", year: 2022, genre_key: "serial", genre_label: "Аниме-сериал · Неон", tagline: "Дэвид Мартинес и Люси на улицах Найт-Сити", media_type: "serial" },
    CatalogItem { title: "Очень странные дела", year: 2016, genre_key: "serial", genre_label: "Сериал · Мистика", tagline: "Друзья 80-х сталкиваются с Изнанкой и монстрами", media_type: "serial" },
    CatalogItem { title: "Игра в кальмара", year: 2021, genre_key: "serial", genre_label: "Сериал · Выживание", tagline: "Детские игры на смертельный куш 45.6 миллиарда вон", media_type: "serial" },
    CatalogItem { title: "Чёрное зеркало", year: 2011, genre_key: "serial", genre_label: "Антология · Sci-Fi", tagline: "Жутковатые сценарии будущего с нашими технологиями", media_type: "serial" },
    CatalogItem { title: "Настоящий детектив", year: 2014, genre_key: "serial", genre_label: "Нуар · Детектив", tagline: "Раст Коул и мрачное ритуальное дело в Луизиане", media_type: "serial" },
    CatalogItem { title: "Рик и Морти", year: 2013, genre_key: "serial", genre_label: "Мультсериал · Угар", tagline: "Безумный гений и внук скачут по мультивселенным", media_type: "serial" },
    CatalogItem { title: "Бумажный дом", year: 2017, genre_key: "serial", genre_label: "Ограбление · Триллер", tagline: "Профессор и банда в масках Дали берут Монетный двор", media_type: "serial" },
    CatalogItem { title: "Тьма", year: 2017, genre_key: "serial", genre_label: "Sci-Fi · Петли времени", tagline: "Четыре семьи, пещера и самая сложная загадка времени", media_type: "serial" },
    CatalogItem { title: "Шерлок", year: 2010, genre_key: "serial", genre_label: "Детектив", tagline: "Бенедикт Камбербэтч решает дела в современном Лондоне", media_type: "serial" },
    CatalogItem { title: "Острые козырьки", year: 2013, genre_key: "serial", genre_label: "Гангстеры · Драма", tagline: "Томас Шелби строит империю в послевоенном Бирмингеме", media_type: "serial" },
    CatalogItem { title: "Фоллаут", year: 2024, genre_key: "serial", genre_label: "Постапокалипсис", tagline: "Выходец из Убежища 33 выходит в безумную Пустошь", media_type: "serial" },
    CatalogItem { title: "Сверхъестественное", year: 2005, genre_key: "serial", genre_label: "Мистика · Классика", tagline: "Братья Винчестеры на Impala охотятся на нечисть", media_type: "serial" },
];

pub fn catalog_total() -> usize {
    CATALOG.len()
}

pub fn genre_display(genre_key: &str) -> &'static str {
    match genre_key {
        "top" => "🔥 Топ и Культ",
        "comedy" => "😂 Комедии и Угар",
        "horror" => "👻 Ужасы и Триллер",
        "scifi" => "🚀 Фантастика / Киберпанк",
        "action" => "💥 Боевик и Криминал",
        "anime" => "🌸 Аниме",
        "serial" => "📺 Сериалы",
        "custom" => "🔮 По вашему запросу",
        _ => "🎲 Микс всего каталога",
    }
}

pub fn pick_batch(genre_key: &str, custom_query: Option<&str>, round: usize) -> Vec<KinoOption> {
    let mut pool: Vec<&CatalogItem> = if genre_key == "all" || genre_key == "custom" {
        CATALOG.iter().collect()
    } else {
        CATALOG.iter().filter(|c| c.genre_key == genre_key).collect()
    };

    if pool.is_empty() {
        pool = CATALOG.iter().collect();
    }

    if let Some(q) = custom_query {
        let low = q.to_lowercase();
        let matched: Vec<&CatalogItem> = CATALOG
            .iter()
            .filter(|c| {
                c.title.to_lowercase().contains(&low)
                    || c.genre_label.to_lowercase().contains(&low)
                    || c.tagline.to_lowercase().contains(&low)
            })
            .collect();
        if matched.len() >= 3 {
            pool = matched;
        }
    }

    let mut rng = rand::thread_rng();
    pool.shuffle(&mut rng);

    let count = pool.len().min(5);
    let offset = if pool.len() > count {
        (round * 5) % (pool.len() - count + 1)
    } else {
        0
    };

    pool[offset..offset + count]
        .iter()
        .map(|item| KinoOption {
            title: item.title.to_string(),
            year: item.year,
            genre: item.genre_label.to_string(),
            tagline: item.tagline.to_string(),
            media_type: item.media_type,
        })
        .collect()
}

#[derive(Deserialize)]
struct AiKinoJson {
    title: String,
    #[serde(default)]
    year: Option<u16>,
    #[serde(default)]
    genre: Option<String>,
    #[serde(default)]
    tagline: Option<String>,
    #[serde(default)]
    is_serial: bool,
}

/// Calls Groq to suggest 5 tailored movies/series for a custom query; falls back to the 105-title catalog on limit/error.
pub async fn resolve_options_with_ai_or_catalog(
    client: &reqwest::Client,
    api_key: &str,
    genre_key: &str,
    custom_query: Option<&str>,
    round: usize,
) -> Vec<KinoOption> {
    if let Some(q) = custom_query {
        let trimmed = q.trim();
        if !trimmed.is_empty() && !api_key.is_empty() {
            let prompt = format!(
                "Подбери 5 крутых фильмов или сериалов для совместного просмотра по запросу: \"{}\". \
                Вариант раунда #{}. Не повторяйся, выбирай зрелищные тайтлы с русскими названиями. \
                Ответь СТРОГО JSON-массивом из 5 объектов без markdown:\n\
                [{{\"title\":\"Название\",\"year\":2020,\"genre\":\"Жанр\",\"tagline\":\"Короткое описание в 5-8 слов\",\"is_serial\":false}}]",
                trimmed, round + 1
            );
            let body = serde_json::json!({
                "model": "openai/gpt-oss-120b",
                "messages": [{"role": "user", "content": prompt}],
                "temperature": 0.75,
                "max_tokens": 500,
                "reasoning_effort": "low"
            });
            if let Ok(resp) = client
                .post("https://api.groq.com/openai/v1/chat/completions")
                .header("Authorization", format!("Bearer {}", api_key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        if let Some(raw) = val["choices"][0]["message"]["content"].as_str() {
                            if let (Some(s), Some(e)) = (raw.find('['), raw.rfind(']')) {
                                if s < e {
                                    if let Ok(items) = serde_json::from_str::<Vec<AiKinoJson>>(&raw[s..=e]) {
                                        if items.len() >= 3 {
                                            return items
                                                .into_iter()
                                                .take(5)
                                                .map(|i| KinoOption {
                                                    title: i.title,
                                                    year: i.year.unwrap_or(2020),
                                                    genre: i.genre.unwrap_or_else(|| "Подборка ИИ".to_string()),
                                                    tagline: i.tagline.unwrap_or_else(|| "Рекомендовано под ваш запрос".to_string()),
                                                    media_type: if i.is_serial { "serial" } else { "movie" },
                                                })
                                                .collect();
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

    pick_batch(genre_key, custom_query, round)
}

pub fn render_kino_tender_text(s: &KinoTenderSession) -> String {
    let now = chrono::Utc::now().timestamp();
    let left_secs = (s.expires_at - now).max(0);
    let total_votes = s.votes.len();

    let mut counts = vec![0usize; s.options.len()];
    for &opt_idx in s.votes.values() {
        if let Some(c) = counts.get_mut(opt_idx) {
            *c += 1;
        }
    }

    let genre_line = if let Some(ref q) = s.custom_query {
        format!("🔮 Запрос: <b>{}</b>", html_escape(q))
    } else {
        format!("🎭 Подборка: <b>{}</b>", genre_display(&s.genre_key))
    };

    let nums = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣"];
    let mut list_block = String::new();

    for (idx, opt) in s.options.iter().enumerate() {
        let v = counts[idx];
        let pct = if total_votes > 0 { (v * 100) / total_votes } else { 0 };
        let filled = if total_votes > 0 { (v * 6 + total_votes - 1) / total_votes } else { 0 };
        let filled = filled.min(6);
        let bar = format!("{}{}", "🟩".repeat(filled), "⬛".repeat(6 - filled));
        let kind_icon = if opt.media_type == "serial" { "📺" } else { "🎬" };
        list_block.push_str(&format!(
            "{} {} <b>{}</b> (<code>{}</code>) · <i>{}</i>\n   💬 {}\n   {} <b>{}</b> ({}%)\n\n",
            nums.get(idx).copied().unwrap_or("▫️"),
            kind_icon,
            html_escape(&opt.title),
            opt.year,
            html_escape(&opt.genre),
            html_escape(&opt.tagline),
            bar,
            v,
            pct
        ));
    }

    format!(
        "🍿 <b>APEX CINEMA · КИНО-ТЕНДЕР</b> 🎬\n\
        ━━━━━━━━━━━━━━━\n\
        ╭ 👤 <b>Инициатор:</b> {}\n\
        ├ {}\n\
        ╰ 📚 <b>База каталога:</b> <code>{}</code>+ тайтлов · ⏳ <b>Таймер:</b> <code>{}с</code>\n\n\
        <blockquote>{}</blockquote>\n\
        👇 <i>Голосуйте за фильм кнопками или листайте жанры («🔄 Ещё 5»):</i>",
        html_escape(&s.created_by_name),
        genre_line,
        catalog_total(),
        left_secs,
        list_block.trim_end()
    )
}

pub fn build_kino_tender_keyboard(s: &KinoTenderSession) -> InlineKeyboardMarkup {
    let mut counts = vec![0usize; s.options.len()];
    for &opt_idx in s.votes.values() {
        if let Some(c) = counts.get_mut(opt_idx) {
            *c += 1;
        }
    }
    let nums = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣"];

    let mut rows = Vec::new();
    for (idx, opt) in s.options.iter().enumerate() {
        let short_title = if opt.title.chars().count() > 22 {
            format!("{}…", opt.title.chars().take(21).collect::<String>())
        } else {
            opt.title.clone()
        };
        let label = format!(
            "{} {} ({} 🗳️)",
            nums.get(idx).copied().unwrap_or("•"),
            short_title,
            counts[idx]
        );
        rows.push(vec![InlineKeyboardButton::callback(
            label,
            format!("kino_vote_{}_{}", s.id, idx),
        )]);
    }

    // Genre switching matrix
    let g_pill = |key: &str, label: &str| {
        if s.genre_key == key {
            format!("💠 {}", label)
        } else {
            label.to_string()
        }
    };
    rows.push(vec![
        InlineKeyboardButton::callback(g_pill("top", "🔥 Топ"), format!("kino_gen_{}_top", s.id)),
        InlineKeyboardButton::callback(g_pill("comedy", "😂 Комедии"), format!("kino_gen_{}_comedy", s.id)),
        InlineKeyboardButton::callback(g_pill("horror", "👻 Ужасы"), format!("kino_gen_{}_horror", s.id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback(g_pill("scifi", "🚀 Sci-Fi"), format!("kino_gen_{}_scifi", s.id)),
        InlineKeyboardButton::callback(g_pill("action", "💥 Боевик"), format!("kino_gen_{}_action", s.id)),
        InlineKeyboardButton::callback(g_pill("anime", "🌸 Аниме"), format!("kino_gen_{}_anime", s.id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback(g_pill("serial", "📺 Сериалы"), format!("kino_gen_{}_serial", s.id)),
        InlineKeyboardButton::callback(g_pill("all", "🎲 Микс"), format!("kino_gen_{}_all", s.id)),
        InlineKeyboardButton::callback("🔄 Ещё 5", format!("kino_reroll_{}", s.id)),
    ]);
    rows.push(vec![
        InlineKeyboardButton::callback("▶️ Запустить лидера!", format!("kino_start_{}", s.id)),
        InlineKeyboardButton::callback("✖ Закрыть", format!("kino_close_{}", s.id)),
    ]);

    InlineKeyboardMarkup::new(rows)
}

pub fn pick_winner(s: &KinoTenderSession) -> Option<KinoOption> {
    if s.options.is_empty() {
        return None;
    }
    let mut counts = vec![0usize; s.options.len()];
    for &opt_idx in s.votes.values() {
        if let Some(c) = counts.get_mut(opt_idx) {
            *c += 1;
        }
    }
    let best_idx = counts
        .iter()
        .enumerate()
        .max_by_key(|(idx, &cnt)| (cnt, usize::MAX - *idx))
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    s.options.get(best_idx).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_catalog_has_rich_genres_and_batches() {
        assert!(catalog_total() >= 100);
        for g in ["top", "comedy", "horror", "scifi", "action", "anime", "serial", "all"] {
            let batch = pick_batch(g, None, 0);
            assert_eq!(batch.len(), 5, "genre {} should produce 5 choices", g);
        }
    }

    #[test]
    fn test_winner_selection_tie_breaks_cleanly() {
        let opts = pick_batch("top", None, 0);
        let mut votes = HashMap::new();
        votes.insert(1, 2);
        votes.insert(2, 2);
        votes.insert(3, 0);
        let sess = KinoTenderSession {
            id: "abc".to_string(),
            chat_id: 1,
            genre_key: "top".to_string(),
            custom_query: None,
            options: opts.clone(),
            votes,
            message_id: 1,
            created_by: 1,
            created_by_name: "u".to_string(),
            expires_at: 9999999999,
            round: 0,
            launched: false,
        };
        let win = pick_winner(&sess).unwrap();
        assert_eq!(win.title, opts[2].title);
    }
}
