//! Drawing. Fits an 80x25 console and grows from there.
use crate::{
    app::{App, Found, Play, View, mmss},
    plex::Track,
    queue::Repeat,
    theme::{Kind, Theme},
};
use ratatui::{
    Frame,
    crossterm::event::KeyCode,
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph},
};
use ratatui_image::{FilterType, Resize, StatefulImage};
use unicode_width::UnicodeWidthStr;

const HELP: &str = "\
\x201 to 5 / Tab  Switch screens
 /             Search / filter albums
 Enter         Open / play song
 P             Play whole playlist or album
 S             Shuffle whole playlist or album
 A             Play the album this song is on
 a / e         Add to end of queue / play next
 d  J  K       Queue: remove, move down, up
 c             Queue: go to current song
 Space         Play / pause
 Left Right    Previous / next song
 ,  .          Seek back / forward 10 seconds
 + -           Volume
 s  r          Shuffle on/off, repeat mode
 F5            Reload playlists and albums
 q             Quit";

pub fn draw(f: &mut Frame, app: &mut App) {
    let t = app.theme;
    let area = f.area();
    // Short windows give up the hints first, then the buttons, then the progress bar.
    let controls = match area.height {
        0..=6 => 1,
        7..=13 => 2,
        _ => 3,
    };
    let [head, body, now, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(controls),
        Constraint::Length((area.height >= 10) as u16),
    ])
    .areas(area);
    header(f, app, head);

    // Wide windows keep the cover in view beside whatever is being browsed.
    app.cover_at = Rect::default();
    let mut body = body;
    if app.view != View::Now && app.queue.current().is_some() && body.width >= 130 && body.height >= 20 {
        let side = (body.width / 3).min(body.height * 11 / 10).max(40);
        let [l, r] = Layout::horizontal([Constraint::Min(0), Constraint::Length(side)]).areas(body);
        body = l;
        playing(f, app, r);
    }

    app.page = body.height.saturating_sub(2) as usize;
    match app.view {
        View::Playlists | View::Albums => shelf(f, app, body),
        View::Search => search(f, app, body),
        View::Queue => queue(f, app, body),
        View::Now => playing(f, app, body),
    }
    now_playing(f, app, now);

    let hint = match (&app.status, app.view) {
        (Some((s, bad, _)), _) => {
            Line::styled(format!(" {}", t.text(s)), Style::new().fg(if *bad { t.error } else { t.accent }))
        }
        (_, View::Albums) if app.typing => hints(&t, foot.width, "type to filter albums  Enter/Down go to list"),
        (_, View::Playlists | View::Albums) => {
            if app.shelf().is_some_and(|s| s.open.is_some()) {
                hints(&t, foot.width, "P play all  S shuffle all  Enter play from here  a queue  Esc back  ? help")
            } else {
                hints(&t, foot.width, "P play all  S shuffle all  Enter open  a queue  / find  ? help")
            }
        }
        (_, View::Search) if app.typing => hints(&t, foot.width, "type to search  Enter/Down go to results"),
        (_, View::Search) => {
            let at = app.found_at.selected().and_then(|i| app.found.get(i));
            hints(&t, foot.width, match at {
                Some(Found::Album(_)) => "P play album  S shuffle it  Enter open  a queue  / edit  ? help",
                _ => "Enter play  A play its album  e play next  a queue  / edit  ? help",
            })
        },
        (_, View::Now) => hints(&t, foot.width, "Space pause  Left/Right skip  A play this album  3 queue  ? help"),
        (_, View::Queue) => hints(&t, foot.width, "Enter jump to song  d remove  J/K move  s shuffle  ? help"),
    };
    f.render_widget(hint, foot);

    if app.help {
        let advice = app.font_advice.as_deref().map(|s| t.text(s).into_owned());
        let wide = advice.as_ref().map_or(0, |s| s.len() as u16 + 4);
        let (w, h) = (wide.max(52).min(area.width), (18 + 2 * (wide > 0) as u16).min(area.height));
        let r = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let help = match advice {
            Some(s) => format!("{HELP}\n\n {s}"),
            None => HELP.to_string(),
        };
        f.render_widget(Clear, r);
        f.render_widget(Paragraph::new(help).block(block(&t, "Keys")), r);
    }

    if t.own_palette {
        // Going back to the default colour does not undo brightness on the kernel console, so
        // text next to a bright part of the cover would come out wrong. Name the colour instead.
        for cell in f.buffer_mut().content.iter_mut().filter(|c| c.fg == Color::Reset) {
            cell.fg = Color::Gray;
        }
    }
}

/// As many whole hints as fit; they are separated by two spaces.
fn hints(t: &Theme, width: u16, s: &str) -> Line<'static> {
    let mut out = String::new();
    for h in s.split("  ") {
        if out.len() + h.len() + 2 <= width as usize {
            out += if out.is_empty() { " " } else { "  " };
            out += h;
        }
    }
    Line::styled(out, Style::new().fg(t.muted))
}

fn header(f: &mut Frame, app: &App, area: Rect) {
    let t = app.theme;
    // Full names, or only numbers for the views that are not open.
    let full: usize = View::ALL.iter().map(|v| v.1.len() + 5).sum();
    let named = area.width as usize >= full + 9;
    let mut spans = vec![];
    if area.width >= 36 {
        spans.push(Span::styled(" hifitty ", t.strong()));
    }
    for (n, (v, name)) in View::ALL.into_iter().enumerate() {
        let open = app.view == v;
        let label = if named || open { format!(" {} {name} ", n + 1) } else { format!(" {} ", n + 1) };
        spans.extend([Span::raw(" "), Span::styled(label, if open { t.selected() } else { Style::new() })]);
    }
    let line = Line::from(spans);
    let used = line.width() as u16;
    f.render_widget(line, area);
    let name = t.text(&app.plex.server_name).into_owned();
    if area.width as usize >= used as usize + name.width() + 2 {
        let right = Rect { x: area.x + used, width: area.width - used, ..area };
        f.render_widget(Line::styled(format!("{name} "), Style::new().fg(t.muted)).right_aligned(), right);
    }
}

fn block<'a>(t: &Theme, title: &str) -> Block<'a> {
    Block::bordered()
        .border_set(t.border())
        .border_style(Style::new().fg(t.muted))
        .title(Line::styled(format!(" {} ", t.text(title)), Style::new().fg(t.accent)))
}

fn columns(t: &Theme, tr: &Track, width: usize) -> String {
    let time = format!("{:>7}", mmss(tr.duration_ms));
    let w = width.saturating_sub(time.len());
    if w < 40 {
        return format!("{}{time}", t.fit(&format!("{} - {}", tr.title, tr.artist), w));
    }
    let (a, b) = if w >= 90 { (w * 4 / 10, w * 3 / 10) } else { (w * 11 / 20, w - w * 11 / 20 - 1) };
    let mut s = format!("{} {}", t.fit(&tr.title, a), t.fit(&tr.artist, b));
    if w >= 90 {
        s += &format!(" {}", t.fit(&tr.album, w - a - b - 2));
    }
    s + &time
}

fn draw_list(f: &mut Frame, t: &Theme, area: Rect, title: &str, rows: Vec<ListItem>, at: &mut ListState) {
    let l = List::new(rows).block(block(t, title)).highlight_style(t.selected());
    f.render_stateful_widget(l, area, at);
}

/// Build only the rows near the visible part: playlists can hold thousands of songs.
fn rows<'a, T>(items: &[T], at: &ListState, height: usize, row: impl Fn(usize, &T) -> ListItem<'a>) -> Vec<ListItem<'a>> {
    let sel = at.selected().unwrap_or(0);
    let lo = at.offset().min(sel).saturating_sub(height);
    let hi = at.offset().max(sel) + 2 * height;
    let it = items.iter().enumerate();
    it.map(|(i, x)| if (lo..=hi).contains(&i) { row(i, x) } else { ListItem::new("") }).collect()
}

fn message(f: &mut Frame, t: &Theme, area: Rect, title: &str, text: &str) {
    f.render_widget(Paragraph::new(format!(" {text}")).block(block(t, title)), area);
}

fn shelf(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let w = area.width.saturating_sub(2) as usize;
    let h = area.height as usize;
    let wait = if app.loading { " (loading)" } else { "" };
    let albums = app.view == View::Albums;
    let (typing, filter) = (app.typing, app.filter.clone());
    let Some(s) = app.shelf() else { return };
    if let Some((c, tracks)) = &s.open {
        let by = if c.artist.is_empty() { String::new() } else { format!(" - {}", c.artist) };
        let title = format!("{}{by} {} {} songs{wait}", c.title, t.dot, tracks.len());
        let r = rows(tracks, &s.open_at, h, |_, x| ListItem::new(columns(&t, x, w)));
        return draw_list(f, &t, area, &title, r, &mut s.open_at);
    }
    let name = if albums { "Albums" } else { "Playlists" };
    let title = match (typing, filter.is_empty()) {
        _ if !albums => format!("{name}{wait}"),
        (true, _) => format!("{name}, filter: {filter}_"),
        (_, false) => format!("{name}, filter: {filter} (Esc clears){wait}"),
        _ => format!("{name}{wait}"),
    };
    match &s.items {
        None => message(f, &t, area, &title, "Loading..."),
        Some(p) if p.is_empty() => message(f, &t, area, &title, "Nothing here."),
        Some(p) => {
            let r = rows(p, &s.at, h, |_, x| {
                if albums {
                    let year = x.year.map_or("    ".into(), |y| format!("{y:>4}"));
                    let info = format!(" {year} {:>4} songs", x.count);
                    let room = w.saturating_sub(info.len() + 1);
                    let a = room * 4 / 10;
                    return ListItem::new(format!("{} {}{info}", t.fit(&x.artist, a), t.fit(&x.title, room - a)));
                }
                let info = format!("{:>6} songs {:>9}", x.count, mmss(x.duration_ms));
                ListItem::new(format!("{}{info}", t.fit(&x.title, w.saturating_sub(info.len()))))
            });
            draw_list(f, &t, area, &title, r, &mut s.at);
        }
    }
}

fn search(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let [top, rest] = Layout::vertical([Constraint::Length(3), Constraint::Min(2)]).areas(area);
    app.page = rest.height.saturating_sub(2) as usize;
    let room = top.width.saturating_sub(4) as usize;
    let mut shown = t.text(&app.input).into_owned();
    while shown.width() > room {
        shown.remove(0);
    }
    if app.typing {
        f.set_cursor_position((top.x + 2 + shown.width() as u16, top.y + 1));
    }
    f.render_widget(Paragraph::new(format!(" {shown}")).block(block(&t, "Find a song, album or artist")), top);
    if app.found.is_empty() {
        let text = match (app.searching, app.input.trim().is_empty()) {
            (true, _) => "Searching...",
            (_, true) => "Type a song, an album or an artist.",
            _ => "Nothing found.",
        };
        return message(f, &t, rest, "Results", text);
    }
    let albums = app.found.iter().filter(|x| matches!(x, Found::Album(_))).count();
    let wait = if app.searching || app.loading { " (loading)" } else { "" };
    let title = format!("{}, {}{wait}", count(albums, "album"), count(app.found.len() - albums, "song"));
    let w = rest.width.saturating_sub(2) as usize;
    let r = rows(&app.found, &app.found_at, rest.height as usize, |_, x| match x {
        Found::Song(s) => ListItem::new(columns(&t, s, w)),
        Found::Album(a) => {
            let year = a.year.map_or(String::new(), |y| format!(" ({y})"));
            let name = format!("[Album] {}{year} - {}", a.title, a.artist);
            let count = format!("{:>4} songs", a.count);
            ListItem::new(format!("{}{count}", t.fit(&name, w.saturating_sub(count.len())))).style(Style::new().fg(t.accent))
        }
    });
    // While typing, no row is highlighted, so it is clear where keys go.
    let mut none = ListState::default();
    let at = if app.typing { &mut none } else { &mut app.found_at };
    draw_list(f, &t, rest, &title, r, at);
}

fn queue(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let q = &app.queue;
    if q.entries.is_empty() {
        return message(f, &t, area, "Queue", "The queue is empty. Play a playlist or search for a song.");
    }
    let left: u64 = q.entries[q.current.unwrap_or(0)..].iter().map(|e| e.track.duration_ms).sum();
    let place = q.current.map_or(0, |c| c + 1);
    let title = format!("Queue {} {place}/{} {} {} left", t.dot, q.entries.len(), t.dot, mmss(left));
    let w = (area.width as usize).saturating_sub(2 + 2 + 4);
    let r = rows(&q.entries, &app.queue_at, area.height as usize, |i, e| {
        let current = q.current == Some(i);
        let mark = match (current, app.state) {
            (true, Play::Playing) => t.play,
            (true, Play::Paused) => t.pause,
            (true, Play::Stopped) => t.stop,
            _ => " ",
        };
        let ready = match app.cache.progress(&e.track.key) {
            _ if e.failed => "  ! ".into(),
            Some(100) => format!("  {} ", t.ready),
            Some(p) => format!("{p:>3}%"),
            None => "    ".into(),
        };
        let style = match (current, e.failed, q.current.is_some_and(|c| i < c)) {
            (_, true, _) => Style::new().fg(t.error),
            (true, ..) => t.strong(),
            (.., true) => Style::new().fg(t.muted),
            _ => Style::new(),
        };
        ListItem::new(format!("{mark} {}{ready}", columns(&t, &e.track, w))).style(style)
    });
    draw_list(f, &t, area, &title, r, &mut app.queue_at);
}

/// Transport buttons. Each one does the same as its key.
fn buttons(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let playing = app.state == Play::Playing;
    let names = |long: bool| {
        let mut all = vec![
            ("|<", KeyCode::Left, false),
            (if playing { "Pause" } else { "Play " }, KeyCode::Char(' '), playing),
            (">|", KeyCode::Right, false),
            (if long { "Shuffle" } else { "Shuf" }, KeyCode::Char('s'), app.queue.shuffle),
            (
                match (app.queue.repeat, long) {
                    (Repeat::Off, true) => "Repeat: off",
                    (Repeat::All, true) => "Repeat: all",
                    (Repeat::One, true) => "Repeat: one",
                    (Repeat::Off, false) => "Rep",
                    (Repeat::All, false) => "Rep all",
                    (Repeat::One, false) => "Rep one",
                },
                KeyCode::Char('r'),
                app.queue.repeat != Repeat::Off,
            ),
        ];
        if matches!(app.view, View::Playlists | View::Albums) {
            all.push((if long { "Play all" } else { "All" }, KeyCode::Char('P'), false));
        }
        all
    };
    let width = |all: &[(&str, KeyCode, bool)]| all.iter().map(|b| b.0.len() as u16 + 5).sum::<u16>();
    let mut all = names(true);
    if width(&all) > area.width {
        all = names(false);
    }
    app.buttons.clear();
    let total = width(&all);
    let mut x = area.x + area.width.saturating_sub(total) / 2;
    for (label, key, on) in all {
        let r = Rect { x, width: label.len() as u16 + 4, ..area };
        if r.right() > area.right() {
            break;
        }
        let style = if on { t.strong() } else { Style::new() };
        f.render_widget(Line::styled(format!("[ {label} ]"), style), r);
        app.buttons.push((r, key));
        x = r.right() + 1;
    }
}

/// The cover on the left, or on top in tall windows, with the song and what follows it.
fn playing(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let Some(e) = app.queue.current() else {
        return message(f, &t, area, "Playing", "Nothing playing. Start a playlist, an album or a song.");
    };
    let tr = e.track.clone();
    let area = area.inner(Margin::new(2.min(area.width / 20), (area.height >= 8) as u16));
    // Character cells are about twice as tall as they are wide.
    let cell = app.picker.as_ref().map(|p| p.font_size()).filter(|c| c.width > 0 && c.height > 0);
    let shape = cell.map_or(2.0, |c| c.height as f32 / c.width as f32);
    let wide = area.width as f32 > area.height as f32 * shape * 1.1;
    let (cover, info) = if wide {
        let w = ((area.height as f32 * shape) as u16).min(area.width.saturating_sub(34)).min(area.width * 6 / 10);
        let h = ((w as f32 / shape).round() as u16).min(area.height);
        let [l, r] = Layout::horizontal([Constraint::Length(w), Constraint::Min(0)]).spacing(3).areas(area);
        (Rect { y: l.y + (l.height - h) / 2, height: h, ..l }, r)
    } else {
        let h = ((area.width as f32 / shape) as u16).min(area.height.saturating_sub(8));
        let w = ((h as f32 * shape).round() as u16).min(area.width);
        let [a, b] = Layout::vertical([Constraint::Length(h), Constraint::Min(0)]).spacing(1).areas(area);
        (Rect { x: a.x + (a.width - w) / 2, width: w, ..a }, b)
    };
    let (cover, info) = if cover.width < 10 || cover.height < 5 { (Rect::default(), area) } else { (cover, info) };
    app.cover_at = cover;
    draw_cover(f, app, cover);

    let muted = Style::new().fg(t.muted);
    let w = info.width as usize;
    let mut lines: Vec<Line> = wrap(&t.text(&tr.title), w, 3).into_iter().map(|l| Line::styled(l, t.strong())).collect();
    lines.push(Line::raw(t.fit(&tr.artist, w)));
    let year = tr.year.map_or(String::new(), |y| format!(" ({y})"));
    lines.push(Line::styled(t.fit(&format!("{}{year}", tr.album), w), muted));
    if !tr.codec.is_empty() {
        let rate = if tr.kbps > 0 { format!("  {} kbps", tr.kbps) } else { String::new() };
        lines.push(Line::raw(""));
        lines.push(Line::styled(t.fit(&format!("{}{rate}", tr.codec.to_uppercase()), w), muted));
    }
    let q = &app.queue;
    let from = q.current.unwrap_or(0) + 1;
    let room = (info.height as usize).saturating_sub(lines.len() + 3);
    if from < q.entries.len() && room > 0 {
        lines.push(Line::raw(""));
        lines.push(Line::styled("Up next", t.strong()));
        for e in q.entries[from..].iter().filter(|e| !e.failed).take(room) {
            lines.push(Line::raw(t.fit(&format!("{} - {}", e.track.title, e.track.artist), w)));
        }
    }
    let h = (lines.len() as u16).min(info.height);
    let y = if wide { info.y + (info.height - h) / 2 } else { info.y };
    f.render_widget(Paragraph::new(lines), Rect { y, height: h, ..info });
}

fn draw_cover(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    if area.width < 8 || area.height < 4 {
        return;
    }
    let Some(art) = &mut app.art else {
        return f.render_widget(block(&t, "No cover"), area);
    };
    match (t.kind, &app.picker) {
        (Kind::Rich, Some(p)) => {
            let proto = art.proto.get_or_insert_with(|| p.new_resize_protocol(art.img.clone()));
            let image = StatefulImage::new().resize(Resize::Scale(Some(FilterType::Triangle)));
            f.render_stateful_widget(image, area, proto);
        }
        (Kind::Ascii, _) => art.draw_ascii(area, f.buffer_mut()),
        _ => art.draw_console(area, f.buffer_mut(), t.own_palette, t.blocks),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Break text between words into at most `max` lines.
fn wrap(s: &str, width: usize, max: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let lines = out.len();
        let last = out.last_mut().unwrap();
        if last.is_empty() || last.width() + 1 + word.width() <= width {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        } else if lines < max {
            out.push(word.into());
        } else {
            last.push_str("...");
            break;
        }
    }
    out
}

fn now_playing(f: &mut Frame, app: &mut App, area: Rect) {
    let t = app.theme;
    let line = |n: u16| Rect { y: area.y + n, height: 1, ..area };
    let top = line(0);
    app.buttons.clear();
    if area.height > 2 {
        buttons(f, app, line(2));
    }
    let icon = match app.state {
        Play::Playing => t.play,
        Play::Paused => t.pause,
        Play::Stopped => t.stop,
    };
    let modes = if area.width >= 36 { format!(" vol {}% ", app.volume) } else { String::new() };
    let [name, right] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(modes.len() as u16)]).areas(top);
    f.render_widget(Line::styled(modes, Style::new().fg(t.muted)), right);
    let Some(e) = app.queue.current() else {
        return f.render_widget(Line::styled(format!(" {icon} Nothing playing"), Style::new().fg(t.muted)), name);
    };
    let tr = &e.track;
    f.render_widget(
        Line::from(vec![
            Span::styled(format!(" {icon} {}", t.text(&tr.title)), t.strong()),
            Span::raw(format!("  {}", t.text(&tr.artist))),
            Span::styled(format!("  {}", t.text(&tr.album)), Style::new().fg(t.muted)),
        ]),
        name,
    );
    if area.height < 2 {
        return;
    }
    let bottom = line(1);
    let pos = if app.state == Play::Stopped { 0 } else { app.position() };
    let (a, b) = (format!(" {} ", mmss(pos)), format!(" {} ", mmss(tr.duration_ms)));
    let w = (bottom.width as usize).saturating_sub(a.len() + b.len());
    let full = (w as u64 * pos.min(tr.duration_ms) / tr.duration_ms.max(1)) as usize;
    f.render_widget(
        Line::from(vec![
            Span::raw(a),
            Span::styled(t.bar_full.repeat(full), Style::new().fg(t.accent)),
            Span::styled(t.bar_empty.repeat(w - full), Style::new().fg(t.muted)),
            Span::raw(b),
        ]),
        bottom,
    );
}
