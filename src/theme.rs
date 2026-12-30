//! How to draw on this terminal: full colour, a bare Linux console, or plain ASCII.
use ratatui::{
    style::{Color, Modifier, Style},
    symbols::border,
};
use std::{borrow::Cow, collections::HashSet};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A terminal emulator with a full font and 24-bit or 256 colours.
    Rich,
    /// The kernel console: 16 colours and a font of a few hundred characters.
    Console,
    /// Anything older, or a locale without UTF-8.
    Ascii,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub kind: Kind,
    pub accent: Color,
    pub muted: Color,
    pub error: Color,
    pub play: &'static str,
    pub pause: &'static str,
    pub stop: &'static str,
    pub bar_full: &'static str,
    pub bar_empty: &'static str,
    pub ready: &'static str,
    pub dot: &'static str,
    pub ellipsis: &'static str,
    /// A Linux console whose 16 colours we may redefine.
    pub own_palette: bool,
    pub blocks: Blocks,
    /// What the console font has, where that is known.
    font: Option<&'static HashSet<char>>,
    /// The font has no line-drawing characters.
    plain_border: bool,
    truecolor: bool,
}

/// What a console font offers for drawing covers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Blocks {
    /// Two pixels in each character.
    Half,
    /// One pixel in each character, shaded with as many of ░▒▓█ as the font has.
    Shades([bool; 4]),
}

pub const SHADES: [char; 4] = ['░', '▒', '▓', '█'];

/// The characters in the font of the Linux console we are on, if we are on one.
pub fn console_font() -> Option<HashSet<char>> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Pair {
        unicode: u16,
        position: u16,
    }
    #[repr(C)]
    struct Request {
        count: u16,
        entries: *mut Pair,
    }
    const GIO_UNIMAP: u32 = 0x4B66;
    let mut pairs = vec![Pair::default(); u16::MAX as usize];
    let mut r = Request { count: u16::MAX, entries: pairs.as_mut_ptr() };
    // SAFETY: the kernel writes at most `count` entries, which is how many there is room for.
    let done = unsafe { libc::ioctl(libc::STDOUT_FILENO, GIO_UNIMAP as _, &mut r) };
    if done != 0 || r.count == 0 {
        return None;
    }
    Some(pairs[..r.count as usize].iter().filter_map(|p| char::from_u32(p.unicode.into())).collect())
}

const ASCII_BORDER: border::Set = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

impl Theme {
    pub fn detect() -> Kind {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].map(var).into_iter().find(|v| !v.is_empty());
        let utf8 = locale.is_some_and(|l| {
            let l = l.to_lowercase();
            l.contains("utf-8") || l.contains("utf8")
        });
        Self::pick(&var("TERM"), utf8)
    }

    fn pick(term: &str, utf8: bool) -> Kind {
        if !utf8 || term.is_empty() || term == "dumb" || term.starts_with("vt") || term == "ansi" {
            Kind::Ascii
        } else if term.starts_with("linux") {
            Kind::Console
        } else {
            Kind::Rich
        }
    }

    pub fn new(kind: Kind) -> Theme {
        let rich = kind == Kind::Rich;
        let ascii = kind == Kind::Ascii;
        let truecolor = std::env::var("COLORTERM").is_ok_and(|c| c == "truecolor" || c == "24bit");
        Theme {
            kind,
            accent: match (rich, truecolor) {
                (true, true) => Color::Rgb(229, 160, 13),
                (true, false) => Color::Indexed(178),
                _ => Color::Yellow,
            },
            // The console cannot dim text, so use its ordinary grey rather than near-black.
            muted: if rich { Color::DarkGray } else { Color::Gray },
            error: Color::LightRed,
            play: if rich { "▶" } else { ">" },
            pause: if rich { "⏸" } else { "=" },
            stop: if rich { "■" } else { "-" },
            bar_full: match kind {
                Kind::Rich => "━",
                Kind::Console => "█",
                Kind::Ascii => "=",
            },
            bar_empty: match kind {
                Kind::Rich => "─",
                Kind::Console => "░",
                Kind::Ascii => "-",
            },
            ready: if rich { "●" } else { "*" },
            dot: if ascii { "-" } else { "·" },
            ellipsis: if rich { "…" } else { "~" },
            own_palette: kind == Kind::Console && std::env::var("TERM").is_ok_and(|t| t.starts_with("linux")),
            blocks: Blocks::Half,
            font: None,
            plain_border: false,
            truecolor,
        }
    }

    /// Avoid the symbols this console font lacks; the kernel would show a question mark or diamond.
    pub fn use_font(&mut self, font: HashSet<char>) {
        // There is only ever one of these, and it is needed until the end.
        let font: &'static _ = Box::leak(Box::new(font));
        self.font = Some(font);
        let has = |c| font.contains(&c);
        if !(has('▀') && has('▄')) {
            self.blocks = Blocks::Shades(SHADES.map(has));
        }
        if !(has('█') && has('░')) {
            (self.bar_full, self.bar_empty) = ("=", "-");
        }
        if !has('·') {
            self.dot = "-";
        }
        self.plain_border = !['┌', '┐', '└', '┘', '─', '│'].into_iter().all(has);
    }

    pub fn border(&self) -> border::Set<'static> {
        match self.kind {
            Kind::Console if self.plain_border => ASCII_BORDER,
            Kind::Rich => border::ROUNDED,
            Kind::Console => border::PLAIN,
            Kind::Ascii => ASCII_BORDER,
        }
    }

    /// Take the accent from a cover. On a real console the palette does this by itself.
    pub fn set_accent(&mut self, [r, g, b]: [u8; 3]) {
        if self.truecolor && !self.own_palette && self.kind != Kind::Ascii {
            self.accent = Color::Rgb(r, g, b);
        }
    }

    pub fn strong(&self) -> Style {
        // The console shows bold as a different colour, so it is left out there.
        let s = Style::new().fg(self.accent);
        if self.kind == Kind::Console { s } else { s.add_modifier(Modifier::BOLD) }
    }

    pub fn selected(&self) -> Style {
        // Reverse video works everywhere, including monochrome.
        Style::new().add_modifier(Modifier::REVERSED)
    }

    /// Replace what this terminal's font cannot show, keeping column widths honest.
    pub fn text<'a>(&self, s: &'a str) -> Cow<'a, str> {
        if s.is_ascii() && !s.contains(|c: char| c.is_control()) {
            return Cow::Borrowed(s);
        }
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if c.is_control() {
                out.push(' ');
                continue;
            }
            if self.kind == Kind::Rich || c.is_ascii() {
                out.push(c);
                continue;
            }
            match c {
                '‘' | '’' | '‚' | '′' | 'ʼ' => out.push('\''),
                '“' | '”' | '„' | '″' => out.push('"'),
                '‐'..='―' | '−' => out.push('-'),
                '…' => out.push_str("..."),
                '•' | '·' => out.push('-'),
                '×' => out.push('x'),
                '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{3000}' => out.push(' '),
                _ if c.width() == Some(0) => {}
                _ if self.kind == Kind::Console && c.width() == Some(1) && self.font_has(c) => out.push(c),
                _ => match unaccent(c) {
                    Some(b) => out.push(b),
                    None => out.extend(std::iter::repeat_n('?', c.width().unwrap_or(1))),
                },
            }
        }
        Cow::Owned(out)
    }

    fn font_has(&self, c: char) -> bool {
        match self.font {
            Some(f) => f.contains(&c),
            // Latin-1 and Latin Extended-A are in the usual console fonts.
            None => ('\u{a1}'..='\u{17f}').contains(&c),
        }
    }

    /// Fit text into exactly `width` columns.
    pub fn fit(&self, s: &str, width: usize) -> String {
        let s = self.text(s);
        let w = s.width();
        if w <= width {
            return format!("{s}{}", " ".repeat(width - w));
        }
        let mut out = String::new();
        let mut used = 0;
        for c in s.chars() {
            let cw = c.width().unwrap_or(0);
            if used + cw + 1 > width {
                break;
            }
            out.push(c);
            used += cw;
        }
        if width > 0 {
            out.push_str(self.ellipsis);
            used += 1;
        }
        out + &" ".repeat(width.saturating_sub(used))
    }
}

fn unaccent(c: char) -> Option<char> {
    const FROM: &str = "ÀÁÂÃÄÅàáâãäåÇçÈÉÊËèéêëÌÍÎÏìíîïÑñÒÓÔÕÖØòóôõöøÙÚÛÜùúûüÝýÿŠšŽžČčŘřĆćŁłŃńŚśŻżŹźĄąĘęŐőŰűĞğŞşİıĀāĒēĪīŌōŪū";
    const TO: &str = "AAAAAAaaaaaaCcEEEEeeeeIIIIiiiiNnOOOOOOooooooUUUUuuuuYyySsZzCcRrCcLlNnSsZzZzAaEeOoUuGgSsIiAaEeIiOoUu";
    FROM.chars().zip(TO.chars()).find(|p| p.0 == c).map(|p| p.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_right_look() {
        assert_eq!(Theme::pick("linux", true), Kind::Console);
        assert_eq!(Theme::pick("linux", false), Kind::Ascii);
        assert_eq!(Theme::pick("xterm-256color", true), Kind::Rich);
        assert_eq!(Theme::pick("vt100", true), Kind::Ascii);
    }

    #[test]
    fn console_text_is_safe_and_aligned() {
        let t = Theme::new(Kind::Console);
        assert_eq!(t.text("Don’t Stop – Björk…"), "Don't Stop - Björk...");
        assert_eq!(t.text("椎名"), "????");
        assert_eq!(t.text("e\u{301}"), "e");
        let a = Theme::new(Kind::Ascii);
        assert_eq!(a.text("Björk Łódź"), "Bjork Lodz");
        assert!(a.text("Sigur Rós ( ) 椎名 ♥").is_ascii());
        assert_eq!(Theme::new(Kind::Rich).text("a\u{1b}[2Jb"), "a [2Jb");
    }

    #[test]
    fn missing_symbols_are_avoided() {
        let mut t = Theme::new(Kind::Console);
        t.use_font("·█▀▄▒░┌┐└┘─│".chars().collect());
        assert_eq!((t.blocks, t.bar_full, t.border()), (Blocks::Half, "█", border::PLAIN));
        // Terminus, as many distributions ship it.
        t.use_font("·█▒░┌┐└┘─│ж".chars().collect());
        assert_eq!(t.text("жö椎"), "жo??");
        assert_eq!((t.blocks, t.bar_full), (Blocks::Shades([true, true, false, true]), "█"));
        t.use_font((' '..='~').collect());
        assert_eq!(t.blocks, Blocks::Shades([false; 4]));
        assert!(t.bar_full.is_ascii() && t.bar_empty.is_ascii() && t.dot.is_ascii());
        assert_eq!(t.border(), ASCII_BORDER);
    }

    #[test]
    fn fit_is_exact() {
        for k in [Kind::Rich, Kind::Console, Kind::Ascii] {
            let t = Theme::new(k);
            for s in ["", "short", "a much longer title than fits", "椎名林檎の歌がここにある"] {
                for w in 0..20 {
                    assert_eq!(t.fit(s, w).width(), w, "{k:?} {s} {w}");
                }
            }
        }
    }
}
