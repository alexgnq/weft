//! Weft for Rex: start changes, follow agents and decide on review findings.
//! See README.md and RECIPE.md.

mod app;
mod board;
mod demo;
mod engine;
mod github;
mod graphics;
mod install;
mod mission;
mod rex;
mod rounds;
mod settings;
mod timing;
mod ui;
mod urls;

use anyhow::Result;
use app::{App, Outside, Tab};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream, KeyEventKind};
use engine::{Cmd, Core};
use futures::StreamExt;
use std::io::Write;
use std::time::Duration;
use tokio::time::Instant as TokioInstant;

const SPINNER_INTERVAL: Duration = Duration::from_millis(120);
const WAITED_INTERVAL: Duration = Duration::from_secs(60);
const TOAST_TTL: Duration = Duration::from_millis(5_050);

fn spinner_visible(app: &App) -> bool {
    match app.tab {
        Tab::Missions => app
            .view
            .missions
            .iter()
            .any(|m| m.implementer.as_deref() == Some("working") || m.reviewer.as_deref() == Some("working")),
        Tab::Agents => app
            .view
            .sessions
            .iter()
            .flat_map(|s| &s.groups)
            .any(|g| g.agent.as_ref().and_then(|a| a.status.as_deref()) == Some("working")),
        Tab::Triage => false,
    }
}

fn waited_visible(app: &App) -> bool {
    match app.tab {
        Tab::Missions => !app.view.inbox.is_empty(),
        Tab::Agents => app
            .view
            .sessions
            .iter()
            .flat_map(|s| &s.groups)
            .any(|g| g.agent.as_ref().and_then(|a| a.since).is_some()),
        Tab::Triage => !app.view.issues.is_empty(),
    }
}

/// Next time the current screen needs a timer-driven redraw, or `None` when completely static.
fn next_redraw_deadline(app: &App, now: TokioInstant) -> Option<TokioInstant> {
    if app.modal.is_none() && app.motion.is_some_and(|t| t.elapsed() < Duration::from_millis(240)) {
        return Some(now + Duration::from_millis(40));
    }
    if app.modal.is_none() && spinner_visible(app) {
        return Some(now + SPINNER_INTERVAL);
    }
    let mut next: Option<TokioInstant> = None;
    if let Some((_, _, at)) = &app.toast {
        let expires = TokioInstant::from_std(*at) + TOAST_TTL;
        if expires > now {
            next = Some(expires);
        }
    }
    if waited_visible(app) {
        let waited_at = now + WAITED_INTERVAL;
        next = Some(match next {
            Some(cur) => cur.min(waited_at),
            None => waited_at,
        });
    }
    next
}

async fn sleep_until_opt(deadline: Option<TokioInstant>) {
    match deadline {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending::<()>().await,
    }
}

const USAGE: &str = "rexo: Weft for coding agents in Rex

Usage:
  rexo            open Weft (best in a Rex pane)
  rexo install    add the ⌘⇧O action to Rex (rexo uninstall removes it)
  rexo --demo     try it with made-up changes and agents (nothing is sent)
  rexo --demo-html <dir>  write its main screens as HTML
  rexo --version  print the version

Settings: ~/.config/rex/orchestrator/settings.json (see README.md).";

fn b64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Tells Rex what Weft is waiting for (OSC 7501), so its sidebar shows it.
fn report(needs: usize) {
    let rec = if needs > 0 {
        format!("state=blocked:app=rex-orchestrator:msg={}", b64(&format!("{needs} need{} you", if needs == 1 { "s" } else { "" })))
    } else {
        "state=idle:app=rex-orchestrator".to_string()
    };
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]7501;{rec}\x1b\\");
    let _ = out.flush();
}

/// Runs the editor on `path` outside the TUI.
fn edit(editor: &str, path: &str) -> Result<()> {
    crossterm::execute!(std::io::stdout(), DisableMouseCapture)?;
    ratatui::restore();
    std::process::Command::new("sh").arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(path).status()?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    timing::init();
    timing::mark("start", "");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("rexo {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--demo-html") => {
            let dir = args.get(1).map(std::path::PathBuf::from).unwrap_or_else(|| ".".into());
            for f in demo::write_frames(&dir)? {
                println!("{f}");
            }
            return Ok(());
        }
        Some("--demo") => return run_demo().await,
        Some("--bench") => return run_bench(),
        Some(cmd @ ("install" | "uninstall")) => {
            let init = install::init_file();
            let done = if cmd == "install" {
                let bin = std::env::current_exe()?.canonicalize()?;
                install::install(&init, &bin)?
            } else {
                install::uninstall(&init)?
            };
            for line in done {
                println!("{line}");
            }
            println!("Run `rex config reload` to apply it{}.", if cmd == "install" { "; then ⌘⇧O opens Weft" } else { "" });
            return Ok(());
        }
        Some(_) => {
            println!("{USAGE}");
            return Ok(());
        }
        None => {}
    }
    let dir = settings::dir();
    let (settings, problem) = settings::Settings::load(&dir);
    let gh = github::Gh::for_user(settings.github_user.clone());
    let editor = settings.editor();
    let (tx, mut view, mut msgs) = Core::start(settings, dir, gh);
    let mut app = App::new(tx);
    if let Some(p) = problem {
        app.toast(p, true);
    }
    let mut terminal = ratatui::init();
    app.graphics = graphics::Graphics::detect();
    if let Some(g) = &mut app.graphics {
        g.flush();
    }
    let mut events = EventStream::new();
    let mut reported: Option<usize> = None;
    let mut reason = "init";
    let mut dirty = true;
    let mut timer_deadline = next_redraw_deadline(&app, TokioInstant::now());
    let result: Result<()> = async {
        crossterm::execute!(std::io::stdout(), EnableMouseCapture)?;
        loop {
            if dirty {
                let t_draw = if timing::enabled() { Some(std::time::Instant::now()) } else { None };
                terminal.draw(|f| ui::draw(f, &mut app))?;
                if let Some(g) = &mut app.graphics {
                    g.flush();
                }
                if let Some(t) = t_draw {
                    timing::mark("draw", &format!("reason={reason} connected={} dur_us={}", app.view.connected, t.elapsed().as_micros()));
                }
                let needs = app.view.needs_count();
                if reported != Some(needs) {
                    reported = Some(needs);
                    report(needs);
                }
                dirty = false;
                timer_deadline = next_redraw_deadline(&app, TokioInstant::now());
            }
            tokio::select! {
                Some(ev) = events.next() => match ev? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => {
                        if timing::enabled() {
                            timing::mark("key", &format!("{:?}", k.code));
                        }
                        reason = "key";
                        app.on_key(k);
                        dirty = true;
                    }
                    Event::Mouse(mouse) if app.on_mouse(mouse) => {
                        reason = "mouse";
                        dirty = true;
                    }
                    Event::Resize(..) => {
                        reason = "resize";
                        dirty = true;
                    }
                    _ => {}
                },
                Ok(()) = view.changed() => {
                    app.update(view.borrow_and_update().clone());
                    reason = "view";
                    dirty = true;
                }
                Some(m) = msgs.recv() => {
                    if timing::enabled() {
                        let tag = match &m {
                            engine::UiMsg::Question { .. } => "question",
                            engine::UiMsg::Preview { .. } => "preview",
                            engine::UiMsg::Info(_) => "info",
                            engine::UiMsg::Error(_) => "error",
                            engine::UiMsg::DraftError(_) => "draft_error",
                            engine::UiMsg::Edit { .. } => "edit",
                        };
                        timing::mark("ui_msg", tag);
                    }
                    reason = "msg";
                    app.on_msg(m);
                    dirty = true;
                }
                _ = sleep_until_opt(timer_deadline) => {
                    reason = "tick";
                    dirty = true;
                }
            }
            if let Some(o) = app.outside.take() {
                if view.has_changed().unwrap_or(false) {
                    app.update(view.borrow_and_update().clone());
                }
                if let Some(g) = &mut app.graphics {
                    g.clear();
                }
                // The editor runs in this terminal; the event reader pauses meanwhile.
                drop(events);
                match o {
                    Outside::Brief { id, path } => {
                        edit(&editor, &path)?;
                        app.edited_brief(&id);
                    }
                    Outside::Message(preview) => {
                        let path = std::env::temp_dir().join(format!("rexo-message-{}.md", std::process::id()));
                        std::fs::write(&path, &preview.text)?;
                        edit(&editor, &path.to_string_lossy())?;
                        let edited = std::fs::read_to_string(&path);
                        let _ = std::fs::remove_file(&path);
                        match edited {
                            Ok(text) => app.edited_message(preview, text),
                            Err(e) => app.toast(format!("Couldn't read the edited message: {e}. Nothing sent."), true),
                        }
                    }
                }
                terminal = ratatui::init();
                crossterm::execute!(std::io::stdout(), EnableMouseCapture)?;
                terminal.clear()?;
                if let Some(g) = &mut app.graphics {
                    g.ensure_static();
                    g.flush();
                }
                events = EventStream::new();
                reported = None;
                reason = "outside";
                dirty = true;
            }
            if app.quit {
                return Ok(());
            }
        }
    }
    .await;
    if let Some(g) = &mut app.graphics {
        g.clear();
    }
    let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]7501;state=clear:app=rex-orchestrator\x1b\\");
    let _ = out.flush();
    result
}

/// The UI on made-up data: keys work, nothing reaches Rex or GitHub.
async fn run_demo() -> Result<()> {
    let (tx, mut cmds) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(tx);
    app.view = demo::view();
    let mut terminal = ratatui::init();
    app.graphics = graphics::Graphics::detect();
    if let Some(g) = &mut app.graphics {
        g.flush();
    }
    let mut events = EventStream::new();
    let mut dirty = true;
    let mut timer_deadline = next_redraw_deadline(&app, TokioInstant::now());
    let result: Result<()> = async {
        crossterm::execute!(std::io::stdout(), EnableMouseCapture)?;
        loop {
            if dirty {
                terminal.draw(|f| ui::draw(f, &mut app))?;
                if let Some(g) = &mut app.graphics {
                    g.flush();
                }
                dirty = false;
                timer_deadline = next_redraw_deadline(&app, TokioInstant::now());
            }
            tokio::select! {
                Some(ev) = events.next() => match ev? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => {
                        app.on_key(k);
                        dirty = true;
                    }
                    Event::Mouse(mouse) if app.on_mouse(mouse) => dirty = true,
                    Event::Resize(..) => {
                        dirty = true;
                    }
                    _ => {}
                },
                Some(c) = cmds.recv() => {
                    if matches!(c, Cmd::NewMission(_)) {
                        app.modal = None;
                    }
                    app.toast(format!("Demo: would {}", demo_verb(&c)), false);
                    dirty = true;
                }
                _ = sleep_until_opt(timer_deadline) => {
                    dirty = true;
                }
            }
            app.outside = None;
            if app.quit {
                return Ok(());
            }
        }
    }
    .await;
    if let Some(g) = &mut app.graphics {
        g.clear();
    }
    let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

fn demo_verb(c: &Cmd) -> &'static str {
    match c {
        Cmd::Focus { .. } => "go to that pane",
        Cmd::Answer { .. } => "answer",
        Cmd::Say { .. } => "send that",
        Cmd::Dispatch { .. } => "start the change",
        Cmd::Review { .. } => "start a review pass",
        Cmd::SendRound { .. } => "send to builder",
        Cmd::CloseOut { .. } => "clean up the change",
        Cmd::NewMission(_) => "write the brief",
        Cmd::Verdict { .. } => "record the decision",
        _ => "do that",
    }
}

/// Repeatable microbenchmark of `on_key` + `ui::draw` on `demo::view()` (no Rex or GitHub).
fn run_bench() -> Result<()> {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(tx);
    app.view = demo::view();
    let mut term = Terminal::new(TestBackend::new(140, 40))?;
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('k'),
        KeyCode::Char('2'),
        KeyCode::Char('j'),
        KeyCode::Char('3'),
        KeyCode::Char('1'),
        KeyCode::Char('n'),
        KeyCode::Esc,
    ];
    // Warmup
    for &c in &keys {
        app.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        term.draw(|f| ui::draw(f, &mut app))?;
    }
    let iters = 1000usize;
    let t0 = std::time::Instant::now();
    for i in 0..iters {
        let c = keys[i % keys.len()];
        app.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        term.draw(|f| ui::draw(f, &mut app))?;
    }
    let dt = t0.elapsed();
    let us_per = dt.as_secs_f64() * 1e6 / iters as f64;
    println!("demo key+draw (140x40, {iters} iters): {us_per:.1} us/frame ({:.1} ms total)", dt.as_secs_f64() * 1e3);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(super::b64("2 need you"), "MiBuZWVkIHlvdQ==");
        assert_eq!(super::b64("abc"), "YWJj");
    }

    #[test]
    fn redraw_deadline_is_event_driven_when_idle() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        let now = TokioInstant::now();

        // Empty missions tab: completely static.
        assert_eq!(next_redraw_deadline(&app, now), None);

        app.motion = Some(std::time::Instant::now());
        assert_eq!(next_redraw_deadline(&app, now), Some(now + Duration::from_millis(40)));
        app.motion = Some(std::time::Instant::now() - Duration::from_millis(250));
        assert_eq!(next_redraw_deadline(&app, now), None);

        // Active toast schedules a one-shot wakeup ~5s later; expired toast does not.
        app.toast = Some(("Saved".into(), false, std::time::Instant::now()));
        let d = next_redraw_deadline(&app, now).expect("toast deadline");
        assert!(d > now && d <= now + TOAST_TTL + Duration::from_millis(50));

        app.toast = Some(("Old".into(), false, std::time::Instant::now() - Duration::from_secs(6)));
        assert_eq!(next_redraw_deadline(&app, now), None);

        // Demo view on Missions has a working implementer -> 120ms spinner cadence.
        app.view = demo::view();
        assert_eq!(next_redraw_deadline(&app, now), Some(now + SPINNER_INTERVAL));

        app.view.missions.clear();
        app.view.inbox = board::inbox::queue(&app.view.sessions, &[], &Default::default(), 0);
        assert_eq!(next_redraw_deadline(&app, now), Some(now + WAITED_INTERVAL));

        // On Triage with issues, no spinner -> 60s waited() cadence.
        app.tab = Tab::Triage;
        assert_eq!(next_redraw_deadline(&app, now), Some(now + WAITED_INTERVAL));

        // On Agents with only idle/blocked agents (no working), 60s waited() cadence.
        app.tab = Tab::Agents;
        for s in &mut app.view.sessions {
            for g in &mut s.groups {
                if let Some(a) = &mut g.agent {
                    a.status = Some("idle".into());
                }
            }
        }
        assert_eq!(next_redraw_deadline(&app, now), Some(now + WAITED_INTERVAL));
    }
}
