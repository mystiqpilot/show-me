//! The interface in English and Ukrainian. Texts are written in English in
//! the code (`tr("Record")`) and looked up in the Ukrainian table here; a text
//! with a `{name}` part is filled in after the lookup. A unit test makes sure
//! every `tr` text has its Ukrainian line.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static UKRAINIAN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Uk,
}

impl Lang {
    /// From the `language` setting: `uk`, `en`, or anything else (`auto`)
    /// for the system's language.
    pub fn from_setting(value: &str) -> Lang {
        match value.trim().to_ascii_lowercase().as_str() {
            "uk" => Lang::Uk,
            "en" => Lang::En,
            _ => Lang::system(),
        }
    }

    pub fn system() -> Lang {
        if system_locales().iter().any(|tag| Lang::of_locale(tag) == Lang::Uk) { Lang::Uk } else { Lang::En }
    }

    /// Ukrainian for Ukrainian and Russian (`uk_UA.UTF-8`, `ru-RU`), English
    /// for everything else.
    pub fn of_locale(tag: &str) -> Lang {
        let lang = tag.split(['-', '_', '.', '@']).next().unwrap_or("").to_ascii_lowercase();
        if lang == "uk" || lang == "ru" { Lang::Uk } else { Lang::En }
    }

    pub fn setting(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Uk => "uk",
        }
    }
}

pub fn set(lang: Lang) {
    UKRAINIAN.store(lang == Lang::Uk, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if UKRAINIAN.load(Ordering::Relaxed) { Lang::Uk } else { Lang::En }
}

/// The text in the interface language.
pub fn tr(en: &'static str) -> &'static str {
    if !UKRAINIAN.load(Ordering::Relaxed) {
        return en;
    }
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| UK.iter().copied().collect()).get(en).copied().unwrap_or(en)
}

/// The languages the system names for its messages, most important first.
fn system_locales() -> Vec<String> {
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{GetUserDefaultLocaleName, GetUserDefaultUILanguage};
        // The display language as a language id: its low 10 bits are the
        // language (0x22 Ukrainian, 0x19 Russian).
        let ui = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
        match ui {
            0x22 => found.push("uk".to_owned()),
            0x19 => found.push("ru".to_owned()),
            _ => {}
        }
        let mut name = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
        if len > 1 {
            found.push(String::from_utf16_lossy(&name[..len as usize - 1]));
        }
    }
    #[cfg(target_os = "android")]
    {
        // Put into the environment by MainActivity from the system's locale.
        if let Ok(tag) = std::env::var("SHOWME_LOCALE") {
            found.push(tag);
        }
    }
    #[cfg(all(unix, not(target_os = "android")))]
    {
        // As gettext reads them: LANGUAGE's list, then LC_ALL, LC_MESSAGES, LANG.
        if let Ok(list) = std::env::var("LANGUAGE") {
            found.extend(list.split(':').filter(|s| !s.is_empty()).map(str::to_owned));
        }
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(var)
                && !value.is_empty()
            {
                found.push(value);
                break;
            }
        }
    }
    found
}

/// English text, Ukrainian text.
static UK: &[(&str, &str)] = &[
    // Window and status
    ("Picture frozen for {time}", "Картинка застигла {time} тому"),
    ("{n} s", "{n} с"),
    ("REC paused", "REC на паузі"),
    ("stream connecting…", "трансляція: підключення…"),
    ("stream reconnecting…", "трансляція: перепідключення…"),
    ("CONNECTING…", "ПІДКЛЮЧЕННЯ…"),
    ("RECONNECTING…", "ПЕРЕПІДКЛЮЧЕННЯ…"),
    ("The device sends no pictures", "Пристрій не надсилає кадрів"),
    ("The recording goes on in a new file when the device is back", "Запис продовжиться в новому файлі, щойно пристрій повернеться"),
    ("No signal: waiting for a picture", "Немає сигналу: чекаю на картинку"),
    ("Starting the video…", "Запуск відео…"),
    ("Looking for a video device…", "Пошук відеопристрою…"),
    ("Touch and hold for the menu", "Торкніться й утримуйте, щоб відкрити меню"),
    ("Right-click for the menu", "Меню — права кнопка миші"),
    // Menu
    ("Record", "Почати запис"),
    ("Stop recording", "Зупинити запис"),
    ("Split now", "Розділити зараз"),
    ("ffmpeg not found: no recording", "ffmpeg не знайдено: запис неможливий"),
    ("Auto record", "Автозапис"),
    ("Off", "Вимкнено"),
    ("While the device is connected", "Поки пристрій підключено"),
    ("One file per flight (by signal)", "Файл на кожен політ (за сигналом)"),
    ("Split every", "Ділити кожні"),
    ("{n} min", "{n} хв"),
    ("Quality", "Якість"),
    ("Compact (H.264)", "Компактна (H.264)"),
    ("Original (MJPEG, large files)", "Оригінальна (MJPEG, великі файли)"),
    ("Sound", "Звук"),
    ("None", "Немає"),
    ("Recordings folder…", "Тека записів…"),
    ("Open recordings folder", "Відкрити теку записів"),
    ("Saved to {path}", "Записи зберігаються в {path}"),
    ("Start streaming", "Почати трансляцію"),
    ("Stop streaming", "Зупинити трансляцію"),
    ("Stream settings", "Налаштування трансляції"),
    ("Server and key…", "Сервер і ключ…"),
    ("Bitrate", "Бітрейт"),
    ("{n} kbit/s", "{n} кбіт/с"),
    (" kbit/s", " кбіт/с"),
    (
        "Lower keeps the picture moving\non a weak link. A running stream\nreconnects at the new rate.",
        "Нижчий бітрейт не дає картинці\nзавмирати на слабкому звʼязку.\nТрансляція одразу перепідключиться.",
    ),
    ("Device", "Пристрій"),
    ("No video device found", "Відеопристроїв не знайдено"),
    ("Format", "Формат"),
    ("Auto", "Авто"),
    ("Aspect", "Пропорції"),
    ("Picture", "Картинка"),
    ("Picture settings…", "Налаштування картинки…"),
    ("Anti-haze", "Проти туману"),
    ("Focus assist", "Допомога з фокусом"),
    ("Focus assist: on", "Допомога з фокусом: увімкнено"),
    ("Peaking colour", "Колір контурів різкості"),
    ("Red", "Червоний"),
    ("Yellow", "Жовтий"),
    ("Green", "Зелений"),
    ("Cyan", "Блакитний"),
    ("White", "Білий"),
    ("Focus", "Фокус"),
    ("best {n}", "найкраще {n}"),
    ("Motion", "Рух"),
    ("Detection", "Виявлення"),
    ("Detect objects", "Виявляти обʼєкти"),
    ("Boxes in the window", "Рамки у вікні"),
    ("Boxes in the stream", "Рамки в трансляції"),
    ("Sound on detection", "Звук під час виявлення"),
    ("Detection settings…", "Налаштування виявлення…"),
    ("Model", "Модель"),
    ("Default", "Типова"),
    ("Show", "Показувати"),
    ("everything, or e.g. person, car", "усе або, наприклад, person, car"),
    ("Least score", "Найменша впевненість"),
    ("A Hugging Face model id (owner/name) with ONNX files,\nor a .onnx file. Downloaded once, then kept.", "Ідентифікатор моделі Hugging Face (власник/назва) з файлами ONNX\nабо файл .onnx. Завантажується один раз і зберігається."),
    ("Loading the detection model…", "Завантаження моделі виявлення…"),
    ("Downloading", "Завантаження"),
    ("{n} classes, {ms} ms a picture", "Класів: {n}, {ms} мс на кадр"),
    ("Highlight what moves", "Підсвічувати те, що рухається"),
    ("Magnify small movements", "Підсилювати дрібні рухи"),
    ("For a camera standing still.\nStrength: Picture settings.", "Для нерухомої камери.\nСила: Налаштування картинки."),
    (
        "Takes the veil off, then brings\nup local contrast. Window and stream.",
        "Знімає серпанок, потім підсилює\nмісцевий контраст. Для вікна й трансляції.",
    ),
    ("Thermal palette", "Палітра тепловізора"),
    ("Zoom", "Масштаб"),
    ("Images…", "Зображення…"),
    ("Images", "Зображення"),
    ("No images yet.", "Зображень ще немає."),
    ("cannot read", "не читається"),
    ("Opacity", "Непрозорість"),
    ("Remove", "Прибрати"),
    ("Add image…", "Додати зображення…"),
    ("Cannot read this image", "Не вдається прочитати це зображення"),
    ("Drag an image to move it, two fingers resize it.", "Перетягніть зображення, щоб пересунути його; двома пальцями змінюйте розмір."),
    ("Drag an image on the picture to move it; the mouse wheel over it changes its size.", "Перетягніть зображення на картинці, щоб пересунути його; коліщатко миші над ним змінює розмір."),
    ("Drag to move", "Перетягувати мишею"),
    ("Follows the pointer", "Іде за вказівником"),
    ("Magnifier lens", "Лупа"),
    ("Zoom in the stream", "Масштаб у трансляції"),
    ("Zoom in recordings", "Масштаб у записах"),
    ("Reset zoom", "Скинути масштаб"),
    ("Mouse wheel or keys 1–8 zoom.", "Масштаб: коліщатко миші або клавіші 1–8."),
    ("Two fingers zoom, a drag moves the picture.", "Двома пальцями змінюйте масштаб, перетягуванням зсувайте картинку."),
    ("White hot", "Біле — гаряче"),
    ("Black hot", "Чорне — гаряче"),
    ("Ironbow", "Ironbow"),
    ("Rainbow", "Веселка"),
    ("Rainbow HC", "Веселка HC"),
    ("Lava", "Лава"),
    ("Arctic", "Арктика"),
    ("Sepia", "Сепія"),
    ("Shader", "Шейдер"),
    ("Open shaders folder", "Відкрити теку шейдерів"),
    ("Show overlay", "Показати накладення"),
    ("Hide overlay", "Сховати накладення"),
    ("Overlay settings…", "Налаштування накладення…"),
    ("Full screen", "На весь екран"),
    ("Leave full screen", "Вийти з повноекранного режиму"),
    ("Window", "Вікно"),
    ("Hide window frame", "Сховати рамку вікна"),
    ("Show window frame", "Показати рамку вікна"),
    ("Always on top", "Поверх інших вікон"),
    ("Fit window to picture", "Підігнати вікно під картинку"),
    ("Show statistics", "Показати статистику"),
    ("Hide statistics", "Сховати статистику"),
    ("Language", "Мова"),
    ("Quit", "Вийти"),
    // Dialogs
    ("Server", "Сервер"),
    ("Stream key", "Ключ трансляції"),
    ("Save", "Зберегти"),
    ("Cancel", "Скасувати"),
    ("Overlay", "Накладення"),
    ("Show on screen", "Показувати на екрані"),
    ("Show in the stream", "Показувати в трансляції"),
    ("Text", "Текст"),
    ("Callsign", "Позивний"),
    ("Corner", "Кут"),
    ("Top left", "Угорі ліворуч"),
    ("Top right", "Угорі праворуч"),
    ("Bottom left", "Унизу ліворуч"),
    ("Bottom right", "Унизу праворуч"),
    ("Clock", "Годинник"),
    ("Time", "Час"),
    ("Date and time", "Дата й час"),
    ("Size", "Розмір"),
    ("Background opacity", "Непрозорість тла"),
    ("Corner rounding", "Заокруглення кутів"),
    ("Border width", "Товщина рамки"),
    ("Colours", "Кольори"),
    ("Background", "Тло"),
    ("Border", "Рамка"),
    ("Recordings", "Записи"),
    ("Subtitle file next to each recording", "Файл субтитрів поряд із кожним записом"),
    ("Video players show it over the video and can switch it off.", "Відеоплеєри показують його поверх відео й можуть його вимкнути."),
    ("Burn into recordings", "Вшивати в записи"),
    ("Recordings are then always re-encoded, also with Original quality.", "Тоді записи завжди перекодовуються, навіть з оригінальною якістю."),
    (
        "The stream carries the OSD as the window shows it, brightness, contrast and palette too. Recordings keep the camera's picture.",
        "Трансляція показує накладення так, як вікно, разом з яскравістю, контрастом і палітрою. Записи зберігають оригінальну картинку камери.",
    ),
    ("Done", "Готово"),
    ("Reset to defaults", "Скинути до типових"),
    ("Reset", "Скинути"),
    ("Brightness", "Яскравість"),
    ("Contrast", "Контраст"),
    ("Window and stream; recordings keep the camera's picture.", "Для вікна й трансляції; записи зберігають оригінальну картинку камери."),
    // Messages
    ("ffmpeg not found: put ffmpeg.exe next to the app or install it (winget install ffmpeg)", "ffmpeg не знайдено: покладіть ffmpeg.exe поряд із програмою або встановіть його (winget install ffmpeg)"),
    ("ffmpeg not found: install ffmpeg", "ffmpeg не знайдено: встановіть ffmpeg"),
    ("The video device stopped sending pictures", "Відеопристрій перестав надсилати кадри"),
    ("Video device disconnected", "Відеопристрій відключено"),
    ("The recording will not go on when the device is back", "Запис не продовжиться, коли пристрій повернеться"),
    ("Saved {name}", "Збережено {name}"),
    ("Recording stopped: {why}", "Запис зупинено: {why}"),
    ("Stream: {why}", "Трансляція: {why}"),
    ("No video device", "Немає відеопристрою"),
    ("Waiting for “{name}”", "Чекаю на «{name}»"),
    ("Hardware encoder failed, recording with x264", "Апаратний кодувальник не впорався, запис через x264"),
    ("No video to record", "Немає відео для запису"),
    ("Cannot use {path}: {why}", "Не вдається використати {path}: {why}"),
    ("Cannot start ffmpeg: {why}", "Не вдається запустити ffmpeg: {why}"),
    ("Set the stream server first: Stream settings → Server and key…", "Спершу вкажіть сервер: Налаштування трансляції → Сервер і ключ…"),
    // When no graphics adapter can draw the window (Windows)
    ("Show Me cannot show its window: no graphics adapter could draw it.", "Show Me не може показати своє вікно: жоден графічний адаптер не зміг його намалювати."),
    (
        "Show Me needs DirectX 12, Vulkan or OpenGL 3.3, and a desktop to show the window on (a remote shell has none).",
        "Show Me потрібні DirectX 12, Vulkan або OpenGL 3.3 і робочий стіл, на якому можна показати вікно (у віддаленій командній оболонці його немає).",
    ),
    ("No graphics adapter was found.", "Не знайдено жодного графічного адаптера."),
    ("What was tried:", "Спроби:"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ukrainian_and_russian_systems_get_ukrainian() {
        assert_eq!(Lang::of_locale("uk_UA.UTF-8"), Lang::Uk);
        assert_eq!(Lang::of_locale("ru-RU"), Lang::Uk);
        assert_eq!(Lang::of_locale("ru"), Lang::Uk);
        assert_eq!(Lang::of_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::of_locale("C"), Lang::En);
        assert_eq!(Lang::of_locale("de-DE"), Lang::En);
        assert_eq!(Lang::from_setting("uk"), Lang::Uk);
        assert_eq!(Lang::from_setting("EN"), Lang::En);
    }

    /// Every `tr("…")` text in the sources has a Ukrainian line, and every
    /// line is still used.
    #[test]
    fn every_text_is_translated() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut used = std::collections::BTreeSet::new();
        let mut files = vec![dir.clone()];
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut rest = text.as_str();
            while let Some(at) = rest.find("tr(\"") {
                let start = &rest[at + 4..];
                // `tr(` itself, not the end of another name such as `from_str(`.
                let own = rest[..at].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                let mut end = 0;
                let bytes = start.as_bytes();
                while !(bytes[end] == b'"' && (end == 0 || bytes[end - 1] != b'\\')) {
                    end += 1;
                }
                if own {
                    used.insert(start[..end].replace("\\n", "\n").replace("\\\"", "\""));
                }
                rest = &start[end..];
            }
        }
        let table: std::collections::BTreeSet<String> = UK.iter().map(|(en, _)| en.to_string()).collect();
        let missing: Vec<_> = used.difference(&table).collect();
        let unused: Vec<_> = table.difference(&used).collect();
        assert!(missing.is_empty(), "no Ukrainian text for {missing:#?}");
        assert!(unused.is_empty(), "Ukrainian lines nothing uses: {unused:#?}");
        let mut seen = std::collections::HashSet::new();
        for (en, uk) in UK {
            assert!(seen.insert(en), "{en} is in the table twice");
            assert_eq!(en.matches('{').count(), uk.matches('{').count(), "{en}: the {{}} parts differ");
        }
    }
}
