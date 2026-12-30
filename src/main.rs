mod app;
mod art;
mod audio;
mod fonts;
mod plex;
mod queue;
mod stream;
mod theme;
mod ui;

use anyhow::{Context, Result, bail};
use app::App;
use plex::{Config, Plex};
use ratatui::crossterm::{
    cursor,
    event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyEventKind},
    execute, terminal,
};
use std::{io::Write, sync::mpsc, time::Duration};
use theme::{Kind, Theme};

const USAGE: &str = "\
hifitty - play music from a Plex Media Server in a terminal

  --ui rich|console|ascii   override how the terminal is drawn
  --font                    suggest a font for this terminal and your language
  --server                  choose a different server
  --sign-out                forget the Plex account on this machine
  --version, --help

Set HIFITTY_SERVER (http://host:32400) and HIFITTY_TOKEN to skip sign-in.";

fn main() -> Result<()> {
    let mut kind = Theme::detect();
    let mut choose = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--ui" => {
                kind = match args.next().as_deref() {
                    Some("rich") => Kind::Rich,
                    Some("console") => Kind::Console,
                    Some("ascii") => Kind::Ascii,
                    _ => bail!("--ui needs rich, console or ascii"),
                }
            }
            "--server" => choose = true,
            "--font" => {
                println!("{}", fonts::advice(kind));
                return Ok(());
            }
            "--sign-out" => {
                let mut c = Config::load()?;
                (c.token, c.server_id) = (None, None);
                c.save()?;
                println!("Signed out.");
                return Ok(());
            }
            "--version" => {
                println!("hifitty {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => bail!("unknown option {a}\n\n{USAGE}"),
        }
    }

    let mut cfg = Config::load()?;
    let plex = connect(&mut cfg, choose)?;
    let cache = stream::Cache::new(cfg.ahead_mb.unwrap_or(512) << 20);
    let (audio_tx, audio_rx) = mpsc::channel();
    let audio = audio::Audio::start(audio_tx, cache.clone())?;
    let (tx, rx) = mpsc::channel();
    let mut look = Theme::new(kind);
    if let Some(font) = theme::console_font().filter(|_| kind == Kind::Console) {
        look.use_font(font);
        // Reading all the fonts takes a while on a slow computer.
        let tx = tx.clone();
        std::thread::spawn(move || fonts::short_advice().map(|s| tx.send(app::Msg::Font(s))));
    }
    if std::env::var_os("HIFITTY_NO_HALF_BLOCKS").is_some() {
        look.blocks = theme::Blocks::Shades([true, true, false, true]);
    }
    let mut app = App::new(look, plex, cfg, audio, cache, tx);

    let mut term = ratatui::init();
    if app.theme.own_palette {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| {
            print!("{}", art::CONSOLE_RESET);
            hook(p);
        }));
    }
    if kind == Kind::Rich {
        // Asks the terminal what it can show, so it must come before we start reading keys.
        app.picker = ratatui_image::picker::Picker::from_query_stdio().ok();
    }
    let _ = execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture);
    let result = (|| -> Result<()> {
        // The kernel console has no alternate screen, so start from a clean one.
        term.clear()?;
        let mut scene = app.scene();
        while !app.quit {
            if app.scene() != scene {
                scene = app.scene();
                term.clear()?;
            }
            term.draw(|f| ui::draw(f, &mut app))?;
            if event::poll(Duration::from_millis(100))? {
                while event::poll(Duration::ZERO)? {
                    match event::read()? {
                        Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
                        Event::Mouse(m) => app.mouse(m),
                        Event::Paste(s) => app.paste(&s),
                        _ => {}
                    }
                }
            }
            audio_rx.try_iter().for_each(|e| app.engine(e));
            rx.try_iter().for_each(|m| app.message(m));
            app.tick();
        }
        Ok(())
    })();
    let mut out = std::io::stdout();
    let _ = execute!(out, DisableMouseCapture, DisableBracketedPaste);
    if app.theme.own_palette {
        print!("{}", art::CONSOLE_RESET);
    }
    if kind != Kind::Rich {
        let _ = execute!(out, terminal::Clear(terminal::ClearType::All), cursor::MoveTo(0, 0));
    }
    ratatui::restore();
    app.shutdown();
    result
}

fn connect(cfg: &mut Config, choose: bool) -> Result<Plex> {
    if let Ok(url) = std::env::var("HIFITTY_SERVER") {
        let token = std::env::var("HIFITTY_TOKEN").unwrap_or_default();
        return Plex::direct(cfg, &url, &token, "Plex").with_context(|| format!("could not use {url}"));
    }
    if cfg.token.is_none() {
        plex::sign_in(cfg)?;
    }
    println!("  Connecting...");
    let servers = plex::servers(cfg)
        .context("could not list your servers (if you were signed out, run: hifitty --sign-out)")?;
    let saved = servers.iter().position(|s| Some(&s.id) == cfg.server_id.as_ref());
    let pick = match (servers.len(), saved) {
        (0, _) => bail!("this account has no Plex Media Server"),
        (1, _) => 0,
        (_, Some(i)) if !choose => i,
        _ => {
            println!();
            for (i, s) in servers.iter().enumerate() {
                println!("  {}. {}", i + 1, s.name);
            }
            loop {
                print!("\n  Which server? ");
                std::io::stdout().flush()?;
                let mut l = String::new();
                if std::io::stdin().read_line(&mut l)? == 0 {
                    bail!("no server chosen");
                }
                match l.trim().parse::<usize>() {
                    Ok(n) if (1..=servers.len()).contains(&n) => break n - 1,
                    _ => println!("  Enter a number from the list."),
                }
            }
        }
    };
    let plex = Plex::connect(cfg, &servers[pick])?;
    cfg.server_id = Some(servers[pick].id.clone());
    cfg.save()?;
    Ok(plex)
}
