//! Which font to suggest, going by the terminal, the language and the fonts installed here.
use crate::theme::{Kind, console_font};
use std::{collections::HashSet, fs, io::Read, path::Path, process::Command};

/// Where distributions keep console fonts.
const DIRS: [&str; 4] =
    ["/usr/share/consolefonts", "/usr/share/kbd/consolefonts", "/usr/lib/kbd/consolefonts", "/usr/share/kbd/fonts"];
const HALVES: &str = "▀▄";
/// Nice to have: other symbols on our screens, and letters common in names from Western Europe.
const EXTRAS: &str = "█░▒▓─│┌┐└┘·àáâãäåæçèéêëìíîïñòóôõöøùúûüýÿßÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÑÒÓÔÕÖØÙÚÛÜÝ";

/// Two-letter language from the usual variables; English if none is set.
pub fn language() -> String {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    code(&["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(var).unwrap_or_default())
}

fn code(locale: &str) -> String {
    let l = locale.split(['_', '.', '@', '-']).next().unwrap_or("").to_lowercase();
    if l.len() < 2 || l == "posix" { "en".into() } else { l }
}

/// Letters a language needs beyond plain English ones, or None if no console font can write it.
fn letters(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "ja" | "zh" | "ko" | "yue" | "hi" | "mr" | "ne" | "bn" | "pa" | "gu" | "ta" | "te" | "kn" | "ml" | "si" | "my"
        | "km" => return None,
        "de" => "äöüßÄÖÜ",
        "fr" => "àâçèéêëîïôùûœÀÂÇÈÉÊËÎÏÔÙÛŒ",
        "es" | "gl" | "eu" => "áéíñóúü¿¡ÁÉÍÑÓÚÜ",
        "ca" => "àçèéíïòóúüÀÇÈÉÍÏÒÓÚÜ",
        "pt" => "àáâãçéêíóôõúÀÁÂÃÇÉÊÍÓÔÕÚ",
        "it" => "àèéìòùÀÈÉÌÒÙ",
        "sv" | "fi" => "åäöÅÄÖ",
        "da" | "nb" | "nn" | "no" => "æøåÆØÅ",
        "is" => "áðéíóúýþæöÁÐÉÍÓÚÝÞÆÖ",
        "pl" => "ąćęłńóśźżĄĆĘŁŃÓŚŹŻ",
        "cs" | "sk" => "áčďéěíľĺňóôŕřšťúůýžÁČĎÉĚÍĽŇÓŘŠŤÚŮÝŽ",
        "hu" => "áéíóöőúüűÁÉÍÓÖŐÚÜŰ",
        "ro" => "ăâîșțĂÂÎȘȚ",
        "hr" | "sl" | "bs" => "čćđšžČĆĐŠŽ",
        "tr" | "az" => "çğıöşüÇĞİÖŞÜ",
        "lt" => "ąčęėįšųūžĄČĘĖĮŠŲŪŽ",
        "lv" => "āčēģīķļņšūžĀČĒĢĪĶĻŅŠŪŽ",
        "et" => "äõöüšžÄÕÖÜŠŽ",
        "eo" => "ĉĝĥĵŝŭĈĜĤĴŜŬ",
        "vi" => "ăâđêôơưạảấầẩẫậắằẳẵặẹẻẽếềểễệỉịọỏốồổỗộớờởỡợụủứừửữựỳỵỷỹ",
        "ru" | "bg" => "абвгдежзийклмнопрстуфхцчшщъыьэюяАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯё",
        "uk" => "абвгґдеєжзиіїйклмнопрстуфхцчшщьюяАБВГҐДЕЄЖЗИІЇЙКЛМНОПРСТУФХЦЧШЩЬЮЯ",
        "be" => "абвгдеёжзійклмнопрстуўфхцчшыьэюяАБВГДЕЁЖЗІЙКЛМНОПРСТУЎФХЦЧШЫЬЭЮЯ",
        "sr" => "абвгдђежзијклљмнњопрстћуфхцчџшАБВГДЂЕЖЗИЈКЛЉМНЊОПРСТЋУФХЦЧЏШ",
        "mk" => "абвгдѓежзѕијклљмнњопрстќуфхцчџшАБВГДЃЕЖЗЅИЈКЛЉМНЊОПРСТЌУФХЦЧЏШ",
        "kk" => "аәбвгғдежзийкқлмнңоөпрстуұүфхһцчшщъыіьэюяӘҒҚҢӨҰҮҺІ",
        "el" => "αβγδεζηθικλμνξοπρσςτυφχψωάέήίόύώΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩ",
        "he" | "yi" => "אבגדהוזחטיךכלםמןנסעףפץצקרשת",
        "ar" | "fa" | "ur" => "ابتثجحخدذرزسشصضطظعغفقكلمنهوي",
        "hy" => "աբգդեզէըթժիլխծկհձղճմյնշոչպջռսվտրցւփքօֆ",
        "ka" => "აბგდევზთიკლმნოპჟრსტუფქღყშჩცძწჭხჯჰ",
        "th" => "กขคงจชซญดตถทนบปผพฟมยรลวสหอ",
        _ => "",
    })
}

/// A console font: the characters it has, and their size in pixels.
struct Font {
    chars: HashSet<char>,
    size: (u32, u32),
}

/// Reads the PSF format, versions 1 and 2. Fonts without a character table are of no use here.
fn parse(d: &[u8]) -> Option<Font> {
    let mut chars = HashSet::new();
    if d.starts_with(&[0x72, 0xb5, 0x4a, 0x86]) {
        let n = |i: usize| Some(u32::from_le_bytes(d.get(i * 4..i * 4 + 4)?.try_into().ok()?));
        let (header, flags, count, bytes, h, w) = (n(2)?, n(3)?, n(4)?, n(5)?, n(6)?, n(7)?);
        if flags & 1 == 0 {
            return None;
        }
        let table = d.get((header as usize).checked_add((count as usize).checked_mul(bytes as usize)?)?..)?;
        for glyph in table.split(|&b| b == 0xff).take(count as usize) {
            // After 0xfe come sequences of several characters, which the kernel ignores.
            let single = glyph.split(|&b| b == 0xfe).next().unwrap_or(&[]);
            chars.extend(String::from_utf8_lossy(single).chars());
        }
        return Some(Font { chars, size: (w, h) });
    }
    let &[0x36, 0x04, mode, h, ..] = d else { return None };
    if mode & 6 == 0 {
        return None;
    }
    let count = if mode & 1 != 0 { 512 } else { 256 };
    let mut single = true;
    for u in d.get(4 + count * h as usize..)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])) {
        match u {
            0xffff => single = true,
            0xfffe => single = false,
            _ if single => chars.extend(char::from_u32(u.into())),
            _ => {}
        }
    }
    Some(Font { chars, size: (8, h.into()) })
}

fn read(path: &Path) -> Option<Font> {
    let raw = fs::read(path).ok()?;
    if raw.starts_with(&[0x1f, 0x8b]) {
        let mut out = vec![];
        flate2::read::GzDecoder::new(&raw[..]).take(4 << 20).read_to_end(&mut out).ok()?;
        return parse(&out);
    }
    parse(&raw)
}

fn missing(chars: &HashSet<char>, want: &str) -> usize {
    want.chars().filter(|c| !chars.contains(c)).count()
}

/// What matters most comes first: writing the language, then sharp covers.
fn faults(chars: &HashSet<char>, letters: &str) -> (usize, bool) {
    (missing(chars, letters), missing(chars, HALVES) > 0)
}

/// The best font that improves on the current one without changing the text size much.
fn choose(now: &HashSet<char>, size: (u32, u32), lang: &str, fonts: impl Iterator<Item = (String, Font)>) -> Option<String> {
    let need = letters(lang)?;
    let have = faults(now, need);
    if have == (0, false) {
        return None;
    }
    fonts
        .filter(|(_, f)| faults(&f.chars, need) < have && f.size.1 * 4 >= size.1 * 3 && f.size.1 * 3 <= size.1 * 4)
        .min_by_key(|(name, f)| {
            let resize = f.size.0.abs_diff(size.0) + f.size.1.abs_diff(size.1);
            // Terminus is the easiest to read of the common ones.
            let style = (!name.contains("Terminus"), name.contains("Bold"));
            (faults(&f.chars, need), resize, missing(&f.chars, EXTRAS), style, name.clone())
        })
        .map(|(name, _)| name)
}

fn installed() -> impl Iterator<Item = (String, Font)> {
    let files = DIRS.into_iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path());
    files.filter_map(|p| {
        let name = p.file_name()?.to_str()?.split(".psf").next()?.to_string();
        Some((name, read(&p)?))
    })
}

/// The size of the characters on the console we are on.
fn console_size() -> Option<(u32, u32)> {
    #[repr(C)]
    struct Request {
        op: u32,
        flags: u32,
        width: u32,
        height: u32,
        count: u32,
        data: *mut u8,
    }
    const KDFONTOP: u32 = 0x4B72;
    let mut r = Request { op: 1, flags: 0, width: 32, height: 32, count: 512, data: std::ptr::null_mut() };
    // SAFETY: operation 1 reads the font, and without a buffer only its size is filled in.
    let done = unsafe { libc::ioctl(libc::STDOUT_FILENO, KDFONTOP as _, &mut r) };
    (done == 0 && r.height > 0).then_some((r.width, r.height))
}

/// A better console font, or a remark if none can help. None when all is well or unknown.
pub enum Hint {
    Font(String),
    Impossible,
}

fn console_hint(lang: &str) -> Option<Hint> {
    let now = console_font()?;
    if letters(lang).is_none() {
        return Some(Hint::Impossible);
    }
    choose(&now, console_size().unwrap_or((8, 16)), lang, installed()).map(Hint::Font)
}

/// One line for the screen, while playing on the Linux console.
pub fn short_advice() -> Option<String> {
    Some(match console_hint(&language())? {
        Hint::Font(f) => format!("A better font for this screen: sudo setfont {f}"),
        Hint::Impossible => "The Linux console cannot show your language; kmscon can".into(),
    })
}

/// The program drawing this terminal, found among our parent processes, and where its font is set.
fn terminal() -> Option<(&'static str, &'static str)> {
    const KNOWN: [(&str, &str, &str); 13] = [
        ("sshd", "SSH", "on the computer you are connecting from"),
        ("kmscon", "kmscon", "font-name= in /etc/kmscon/kmscon.conf"),
        ("konsole", "Konsole", "Settings > Edit Current Profile > Appearance"),
        ("yakuake", "Yakuake", "Edit Current Profile > Appearance"),
        ("ptyxis", "Ptyxis", "Preferences > Appearance"),
        ("gnome-terminal", "GNOME Terminal", "Preferences > your profile > Text"),
        ("kgx", "GNOME Console", "the monospace font in GNOME Tweaks"),
        ("xfce4-terminal", "Xfce Terminal", "Edit > Preferences > Appearance"),
        ("kitty", "kitty", "font_family in ~/.config/kitty/kitty.conf"),
        ("alacritty", "Alacritty", "font.normal in ~/.config/alacritty/alacritty.toml"),
        ("foot", "foot", "font= in ~/.config/foot/foot.ini"),
        ("wezterm", "WezTerm", "config.font in ~/.wezterm.lua"),
        ("xterm", "xterm", "XTerm*faceName in ~/.Xresources"),
    ];
    let mut pid = std::process::id().to_string();
    for _ in 0..20 {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name is in brackets and may itself contain brackets.
        let (name, rest) = stat.split_once('(')?.1.rsplit_once(')')?;
        if let Some(k) = KNOWN.iter().find(|k| name.starts_with(k.0)) {
            return Some((k.1, k.2));
        }
        pid = rest.split_whitespace().nth(1)?.to_string();
    }
    None
}

/// An installed monospaced font that can write the language, as far as fontconfig knows.
fn desktop_font(lang: &str) -> String {
    let want = format!("monospace:lang={lang}:charset=2580 2502");
    let out = Command::new("fc-match").args(["-f", "%{family[0]}", &want]).output();
    let found = out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    found.filter(|f| !f.is_empty()).unwrap_or_else(|| {
        match lang {
            "ja" => "Noto Sans Mono CJK JP",
            "ko" => "Noto Sans Mono CJK KR",
            "zh" | "yue" => "Noto Sans Mono CJK SC",
            _ => "DejaVu Sans Mono",
        }
        .into()
    })
}

/// The full answer, for `hifitty --font`.
pub fn advice(kind: Kind) -> String {
    let lang = language();
    if console_font().is_some() {
        let keep = if Path::new("/etc/default/console-setup").exists() {
            |f: &str| format!("add  FONT=\"{f}.psf.gz\"  to the end of /etc/default/console-setup")
        } else {
            |f: &str| format!("set  FONT={f}  in /etc/vconsole.conf")
        };
        return match console_hint(&lang) {
            Some(Hint::Font(f)) => format!(
                "Suggested font for this console (language: {lang}):\n\n  sudo setfont {f}\n\nThat lasts until you restart. To keep it, {}.",
                keep(&f)
            ),
            Some(Hint::Impossible) => format!(
                "The Linux console cannot show your language ({lang}) with any font.\nA terminal such as kmscon can, with the font {}.",
                desktop_font(&lang)
            ),
            None => format!("Found nothing better than the font you have (language: {lang})."),
        };
    }
    if kind == Kind::Console {
        return "Cannot see this console's font from here.\nRun this on the console itself, not over SSH or inside tmux or screen.".into();
    }
    let font = desktop_font(&lang);
    match terminal() {
        Some((name, place)) => format!("Suggested font for {name} (language: {lang}): {font}\nWhere to set it: {place}"),
        None => format!("Suggested font for this terminal (language: {lang}): {font}\nSet it in the terminal's own settings."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(chars: &str, size: (u32, u32)) -> Font {
        Font { chars: chars.chars().collect(), size }
    }

    #[test]
    fn language_comes_from_the_locale() {
        for (l, want) in [("en_US.UTF-8", "en"), ("pt_BR", "pt"), ("C.UTF-8", "en"), ("POSIX", "en"), ("", "en"), ("sr@latin", "sr")] {
            assert_eq!(code(l), want, "{l}");
        }
    }

    #[test]
    fn suggestion_fits_language_and_size() {
        let all = || {
            let ru = letters("ru").unwrap();
            [
                ("Big", font(&format!("▀▄{ru}"), (16, 32))),
                ("Cyr", font(&format!("▀▄{ru}"), (8, 16))),
                ("CyrPlain", font(ru, (8, 16))),
                ("West-Terminus", font(&format!("▀▄{EXTRAS}"), (8, 16))),
                ("West", font(&format!("▀▄{EXTRAS}"), (8, 16))),
            ]
            .into_iter()
            .map(|(n, f)| (n.to_string(), f))
        };
        let now = "█▒░".chars().collect();
        assert_eq!(choose(&now, (8, 16), "en", all()).unwrap(), "West-Terminus");
        assert_eq!(choose(&now, (8, 16), "ru", all()).unwrap(), "Cyr");
        assert_eq!(choose(&now, (16, 32), "ru", all()).unwrap(), "Big");
        // Nothing to say when the font is already right, or nothing is better.
        assert_eq!(choose(&HALVES.chars().collect(), (8, 16), "en", all()), None);
        assert_eq!(choose(&now, (8, 16), "en", std::iter::empty()), None);
        assert_eq!(choose(&now, (8, 16), "ja", all()), None);
    }

    #[test]
    fn reads_both_font_formats_and_survives_bad_files() {
        let mut one = vec![0x36, 0x04, 2, 1];
        one.extend([0; 256]);
        for u in [0x2580u16, 0xfffe, 0x41, 0xffff, 0x42, 0xffff] {
            one.extend(u.to_le_bytes());
        }
        let f = parse(&one).unwrap();
        assert_eq!((f.chars, f.size), (HashSet::from(['▀', 'B']), (8, 1)));
        let mut two = vec![0x72, 0xb5, 0x4a, 0x86];
        for n in [0u32, 32, 1, 1, 2, 2, 8] {
            two.extend(n.to_le_bytes());
        }
        two.extend([0, 0]);
        two.extend("ж".as_bytes());
        two.push(0xff);
        let f = parse(&two).unwrap();
        assert_eq!((f.chars, f.size), (HashSet::from(['ж']), (8, 2)));
        for d in [&one[..], &two[..]] {
            (0..d.len()).for_each(|n| drop(parse(&d[..n])));
        }
        two[16..20].fill(0xff);
        two[20..24].fill(0xff);
        assert!(parse(&two).is_none());
    }
}
