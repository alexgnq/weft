//! Drawing. Pure functions of `App` (plus lazy Kitty graphics uploads when detected).

use crate::app::{App, Modal, Row, TABS, Tab};
use crate::board::{Card, Column, waited};
use crate::engine::{MissionView, now_ms};
use crate::graphics::{self, AgentKind};
use crate::mission::{Stage, Waiting};
use crate::rounds::Verdict;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod map;
mod start;

// Layered dark surfaces (canvas -> panel -> elevated chrome/modal -> selection)
pub const BG_BASE: Color = Color::Rgb(11, 21, 29);
pub const BG_SURFACE: Color = Color::Rgb(16, 30, 40);
pub const BG_ELEVATED: Color = Color::Rgb(23, 40, 52);
pub const BG_SELECTED: Color = Color::Rgb(25, 61, 70);
pub const BG_SELECTED_DIM: Color = Color::Rgb(23, 48, 59);
pub const BG_SCRIM: Color = Color::Rgb(7, 15, 22);
pub const KEY_BG: Color = Color::Rgb(32, 60, 70);

// Borders and hairlines
pub const BORDER: Color = Color::Rgb(47, 71, 84);
pub const BORDER_FOCUS: Color = Color::Rgb(65, 147, 147);
pub const BORDER_SUBTLE: Color = Color::Rgb(33, 55, 68);

// Text hierarchy
pub const TEXT: Color = Color::Rgb(234, 246, 244);
pub const TEXT_SOFT: Color = Color::Rgb(195, 214, 222);
pub const DIM: Color = Color::Rgb(146, 171, 186);
pub const FAINT: Color = Color::Rgb(112, 139, 156);

// Semantic accents and soft tinted badge fills
pub const ACCENT: Color = Color::Rgb(102, 232, 203);
pub const ACCENT_BG: Color = Color::Rgb(21, 63, 65);
pub const AMBER: Color = Color::Rgb(255, 191, 120);
pub const AMBER_BG: Color = Color::Rgb(64, 47, 35);
pub const CYAN: Color = Color::Rgb(126, 207, 230);
pub const CYAN_BG: Color = Color::Rgb(23, 55, 71);
pub const GREEN: Color = ACCENT;
pub const GREEN_BG: Color = ACCENT_BG;
pub const RED: Color = Color::Rgb(255, 128, 134);
pub const RED_BG: Color = Color::Rgb(67, 35, 46);
pub const PURPLE: Color = Color::Rgb(188, 170, 255);
pub const PURPLE_BG: Color = Color::Rgb(45, 41, 74);
pub const NEUTRAL_BG: Color = Color::Rgb(35, 53, 67);

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn dim(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(DIM))
}

fn soft(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(TEXT_SOFT))
}

fn faint(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(FAINT))
}

/// Cuts `s` to `w` columns, with an ellipsis.
pub fn trunc(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    if s.width() <= w {
        return s.to_string();
    }
    if w == 1 {
        return "…".into();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out + "…"
}

fn tail(s: &str, room: usize) -> &str {
    let mut width = 0;
    for (i, c) in s.char_indices().rev() {
        width += c.width().unwrap_or(0);
        if width > room {
            return &s[i + c.len_utf8()..];
        }
    }
    s
}

/// Pads a line of spans to `w` columns with `bg` so row/card highlights have a crisp right edge.
fn pad_line(mut spans: Vec<Span<'static>>, w: usize, bg: Color) -> Line<'static> {
    let used: usize = spans.iter().map(|s| s.width()).sum();
    if used < w {
        spans.push(Span::styled(" ".repeat(w - used), Style::new().bg(bg)));
    }
    Line::from(spans).style(Style::new().bg(bg))
}

/// Renders a quiet uppercase section heading with a trailing hairline rule.
fn section_heading(label: &str, right: Option<Span<'static>>, w: usize, bg: Color) -> Line<'static> {
    let title = label.to_uppercase();
    let mut spans = vec![Span::styled(title, Style::new().fg(DIM).bold())];
    let right_w = right.as_ref().map(|s| s.width() + 1).unwrap_or(0);
    let left_w = spans[0].width();
    if left_w + right_w + 2 <= w {
        let rule_w = w - left_w - right_w - 1;
        spans.push(Span::styled(format!(" {}", "─".repeat(rule_w)), Style::new().fg(BORDER_SUBTLE)));
    } else if left_w + right_w < w {
        spans.push(Span::raw(" ".repeat(w - left_w - right_w)));
    }
    if let Some(r) = right {
        spans.push(Span::raw(" "));
        spans.push(r);
    }
    pad_line(spans, w, bg)
}

fn spinner(app: &App) -> &'static str {
    SPIN[(app.started.elapsed().as_millis() / 90) as usize % SPIN.len()]
}

/// An agent's state as a glyph.
fn state_glyph(app: &App, state: Option<&str>) -> Span<'static> {
    match state {
        Some("blocked") => Span::styled("◆", Style::new().fg(AMBER).bold()),
        Some("working") => Span::styled(spinner(app), Style::new().fg(CYAN)),
        Some("done") => Span::styled("✓", Style::new().fg(GREEN)),
        Some("error") => Span::styled("✗", Style::new().fg(RED)),
        Some("ended") | None => Span::styled("·", Style::new().fg(FAINT)),
        _ => Span::styled("○", Style::new().fg(DIM)),
    }
}

fn ci_glyph(checks: Option<&str>) -> Span<'static> {
    match checks {
        Some("SUCCESS") => Span::styled("✓", Style::new().fg(GREEN)),
        Some("FAILURE" | "ERROR") => Span::styled("✗", Style::new().fg(RED)),
        Some("PENDING" | "EXPECTED") => Span::styled("●", Style::new().fg(AMBER)),
        _ => Span::styled("–", Style::new().fg(FAINT)),
    }
}

fn ci_label(checks: Option<&str>, bg: Color) -> Option<Span<'static>> {
    match checks {
        Some("SUCCESS") => Some(Span::styled("CI ✓", Style::new().fg(GREEN).bg(bg))),
        Some("FAILURE" | "ERROR") => Some(Span::styled("CI ✗", Style::new().fg(RED).bg(bg))),
        Some("PENDING" | "EXPECTED") => Some(Span::styled("CI …", Style::new().fg(AMBER).bg(bg))),
        _ => None,
    }
}

fn pill(label: &str, fg: Color, bg: Color) -> Span<'static> {
    Span::styled(format!(" {label} "), Style::new().fg(fg).bg(bg).bold())
}

fn status_pill(label: &str) -> Span<'static> {
    match label {
        "Answer" | "Decide" | "Clean up" => pill(label, AMBER, AMBER_BG),
        "Fix CI" => pill(label, RED, RED_BG),
        "Building" | "CI" => pill(label, CYAN, CYAN_BG),
        "Review" => pill(label, PURPLE, PURPLE_BG),
        "Merge" | "Merged" => pill(label, GREEN, GREEN_BG),
        _ => pill(label, DIM, NEUTRAL_BG),
    }
}

fn agent_label<'a>(app: &App, block: &str, state: &'a str) -> &'a str {
    match state {
        "blocked" => "Answer",
        "working" if app.view.missions.iter().any(|m| m.m.reviewer.block.as_deref() == Some(block)) => "Review",
        "working" => "Building",
        _ => state,
    }
}

fn card_pill(app: &App, card: &Card) -> Span<'static> {
    if let Some(m) = app.view.missions.iter().find(|m| !m.m.closed_out && m.m.pr.as_ref() == Some(&card.pr.url)) {
        return status_pill(m.label());
    }
    status_pill(match card.column {
        Column::Needs => "Fix CI",
        Column::Review if card.pr.draft => "Draft",
        Column::Review if card.pr.pending() => "CI",
        Column::Review => "Review",
        Column::Ready => "Merge",
        Column::Done if card.pr.state == "MERGED" => "Merged",
        Column::Done => "Closed",
    })
}

fn keycap(k: &str) -> Span<'static> {
    Span::styled(format!(" {k} "), Style::new().fg(ACCENT).bg(KEY_BG).bold())
}

fn panel(title: &str, focused: bool, right: Option<Span<'static>>) -> Block<'static> {
    let border_c = if focused { BORDER_FOCUS } else { BORDER };
    let title_style = if focused { Style::new().fg(TEXT).bold() } else { Style::new().fg(DIM) };
    let mut b = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(border_c).bg(BG_SURFACE))
        .style(Style::new().bg(BG_SURFACE))
        .title(Line::from(vec![
            Span::styled(if focused { " ▪ " } else { " " }, Style::new().fg(ACCENT).bg(BG_SURFACE)),
            Span::styled(format!("{title} "), title_style.bg(BG_SURFACE)),
        ]))
        .padding(Padding::horizontal(2));
    if let Some(r) = right {
        b = b.title_top(Line::from(vec![Span::styled(" ", Style::new().bg(BG_SURFACE)), r, Span::styled(" ", Style::new().bg(BG_SURFACE))]).right_aligned());
    }
    b
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if let Some(g) = &mut app.graphics {
        g.begin_frame();
    }
    // Paint deepest canvas background first.
    f.render_widget(Block::new().style(Style::new().bg(BG_BASE)), area);

    app.wide = area.width >= 100;
    app.badge = None;
    if let Some(Modal::Form(form)) = &app.modal {
        start::draw(f, form, &app.view.settings, &mut app.graphics, area);
        return;
    }
    let notice = app.toast.as_ref().filter(|(_, _, at)| at.elapsed().as_secs() < 5)
        .map(|(s, err, _)| (s.clone(), *err)).or_else(|| app.view.error.clone().map(|e| (e, true)));
    let [head, body, message, foot] = Layout::vertical([
        Constraint::Length(2), Constraint::Min(3), Constraint::Length(u16::from(notice.is_some())), Constraint::Length(1),
    ]).areas(area);
    header(f, app, head);
    if app.detail || app.verdicts.is_some() {
        detail(f, app, body);
    } else if app.tab == Tab::Missions && area.width >= 72 && body.height >= 15 && app.selected().is_some() {
        map::changes(f, app, body);
    } else if app.tab == Tab::Agents && area.width >= 72 && body.height >= 15 && app.group().is_some() {
        map::agents(f, app, body);
    } else if app.wide {
        let [l, _gap, r] = Layout::horizontal([Constraint::Percentage(45), Constraint::Length(1), Constraint::Min(30)]).areas(body);
        list(f, app, l);
        detail(f, app, r);
    } else {
        list(f, app, body);
    }
    if let Some((text, error)) = notice {
        let (mark, fg, bg) = if error { (" ✗ ", RED, RED_BG) } else { (" › ", ACCENT, ACCENT_BG) };
        let text = format!("{mark}{}", trunc(&text, area.width.saturating_sub(4) as usize));
        f.render_widget(Paragraph::new(text).style(Style::new().fg(fg).bg(bg)), message);
    }
    footer(f, app, foot);
    if let Some(m) = &mut app.modal {
        modal(f, m, area);
    } else if let Some(t) = app.motion.filter(|t| t.elapsed().as_millis() < 240) {
        // A short shuttle of light across the selected band. Never re-upload the image.
        let progress = t.elapsed().as_secs_f32() / 0.24;
        let buf = f.buffer_mut();
        for y in body.y..body.bottom() {
            for x in body.x..body.right() {
                let cell = &mut buf[(x, y)];
                if cell.bg == BG_SELECTED {
                    let d = x as f32 / body.width as f32 - (1.5 * progress - 0.25);
                    let light = (1. - d.abs() * 4.).max(0.) * 20.;
                    cell.set_bg(Color::Rgb(25, 61 + light as u8, 70 + light as u8));
                }
            }
        }
    }
}

fn header(f: &mut Frame, app: &mut App, area: Rect) {
    let v = &app.view;
    let agents: usize = v.sessions.iter().map(|s| s.groups.iter().filter(|g| g.agent.is_some()).count()).sum();
    let missions = v.missions.iter().filter(|m| !m.m.closed_out).count();
    let counts = [missions, agents, v.issues.len()];

    let w = area.width as usize;
    let compact = w < 88;
    let has_gfx = app.graphics.is_some();

    let mut spans: Vec<Span<'static>> = Vec::new();
    // Leave a two-cell slot for the woven mark.
    spans.push(Span::styled(" ", Style::new().bg(BG_ELEVATED)));
    let logo_x = area.x + 1;
    if has_gfx {
        spans.push(Span::styled("  ", Style::new().bg(BG_ELEVATED)));
    } else {
        spans.push(Span::styled("≋ ", Style::new().fg(ACCENT).bg(BG_ELEVATED).bold()));
    }
    if w >= 78 {
        spans.push(Span::styled(" Weft    ", Style::new().fg(ACCENT).bg(BG_ELEVATED).bold()));
    }

    let mut active_span: Option<(usize, usize)> = None;
    for (i, t) in TABS.iter().enumerate() {
        let name = match t {
            Tab::Missions => "Changes",
            Tab::Agents => "Agents",
            Tab::Triage => "Issues",
        };
        let on = *t == app.tab;
        let n = counts[i];
        let start = spans.iter().map(|s| s.width()).sum::<usize>();
        if on {
            spans.push(Span::styled(format!(" {} ", i + 1), Style::new().fg(ACCENT).bg(ACCENT_BG).bold()));
            spans.push(Span::styled(name, Style::new().fg(TEXT).bg(ACCENT_BG).bold()));
            if n > 0 {
                spans.push(Span::styled(format!(" {n} "), Style::new().fg(ACCENT).bg(ACCENT_BG).bold()));
            } else {
                spans.push(Span::styled(" ", Style::new().bg(ACCENT_BG)));
            }
            let end = spans.iter().map(|s| s.width()).sum::<usize>();
            active_span = Some((start, end));
        } else {
            spans.push(Span::styled(format!(" {} ", i + 1), Style::new().fg(FAINT).bg(BG_ELEVATED)));
            spans.push(Span::styled(name, Style::new().fg(DIM).bg(BG_ELEVATED)));
            if n > 0 {
                spans.push(Span::styled(format!(" {n} "), Style::new().fg(FAINT).bg(BG_ELEVATED)));
            } else {
                spans.push(Span::styled(" ", Style::new().bg(BG_ELEVATED)));
            }
        }
        spans.push(Span::styled(" ", Style::new().bg(BG_ELEVATED)));
    }

    // Right status cluster: attention pill + Rex connection dot (always fits, even on narrow screens)
    let mut right: Vec<Span<'static>> = Vec::new();
    let n = v.needs_count();
    let label = format!("i  ◆ {n} need{} you", if n == 1 { "s" } else { "" });
    right.push(if n > 0 { pill(&label, AMBER, AMBER_BG) } else { pill(&label, ACCENT, ACCENT_BG) });
    right.push(Span::styled(" ", Style::new().bg(BG_ELEVATED)));
    let dot_c = if v.connected { GREEN } else { RED };
    if compact {
        right.push(Span::styled("● ", Style::new().fg(dot_c).bg(BG_ELEVATED)));
    } else {
        right.push(Span::styled("● ", Style::new().fg(dot_c).bg(BG_ELEVATED)));
        right.push(Span::styled("Rex ", Style::new().fg(if v.connected { TEXT_SOFT } else { RED }).bg(BG_ELEVATED)));
    }

    let left_w: usize = spans.iter().map(|s| s.width()).sum();
    let right_w: usize = right.iter().map(|s| s.width()).sum();
    if left_w + right_w <= w {
        let start = area.right() - right_w as u16;
        app.badge = Some(start..start + right[0].width() as u16);
        spans.push(Span::styled(" ".repeat(w - left_w - right_w), Style::new().bg(BG_ELEVATED)));
        spans.extend(right);
    } else if left_w < w {
        spans.push(Span::styled(" ".repeat(w - left_w), Style::new().bg(BG_ELEVATED)));
    }

    // Row 1: hairline divider with crisp active-tab underline
    let rule_spans = if let Some((s, e)) = active_span.filter(|(s, _)| *s < w) {
        let end = e.min(w);
        vec![
            Span::styled("─".repeat(s), Style::new().fg(BORDER).bg(BG_BASE)),
            Span::styled("━".repeat(end.saturating_sub(s)), Style::new().fg(ACCENT).bg(BG_BASE)),
            Span::styled("─".repeat(w.saturating_sub(end)), Style::new().fg(BORDER).bg(BG_BASE)),
        ]
    } else {
        vec![Span::styled("─".repeat(w), Style::new().fg(BORDER).bg(BG_BASE))]
    };

    f.render_widget(Paragraph::new(vec![Line::from(spans).style(Style::new().bg(BG_ELEVATED)), Line::from(rule_spans)]), area);

    if has_gfx && area.width >= 4 && area.height > 0 {
        graphics::place(f.buffer_mut(), Rect { x: logo_x, y: area.y, width: 2, height: 1 }, graphics::ID_LOGO, BG_ELEVATED);
    }
}

/// Context-sensitive footer hints: only advertise keys that do something for the current selection.
fn footer_keys(app: &App) -> Vec<(&'static str, &'static str)> {
    if let Some(i) = app.verdicts {
        let mut keys = vec![("y", "fix"), ("n", "drop")];
        if let Some(m) = app.mission() {
            let open: Vec<_> = m.threads.iter().filter(|t| !t.resolved).collect();
            if let Some(t) = open.get(i.min(open.len().saturating_sub(1))) {
                if m.m.verdicts.contains_key(&t.id) {
                    keys.push(("u", "undo"));
                }
                if t.link().is_some() {
                    keys.push(("o", "open thread"));
                }
            }
            let impl_alive = m.m.implementer.block.as_deref().is_some_and(|b| app.view.pane(b).is_some());
            let can_send = m.m.pr.is_some()
                && !open.is_empty()
                && open.iter().all(|t| m.m.verdicts.contains_key(&t.id))
                && open.iter().any(|t| m.m.verdicts.get(&t.id).is_some_and(|j| j.sent.is_none()))
                && impl_alive
                && m.implementer.as_deref() != Some("blocked");
            if can_send {
                keys.insert(0, ("s", "send to builder"));
            }
        }
        keys.insert(if keys[0].0 == "s" { 3 } else { 2 }, ("esc", "back"));
        return keys;
    }

    let mut list = match app.context() {
        Tab::Missions => match app.mission() {
            None => vec![("n", "new change"), ("3", "issues"), ("R", "refresh")],
            Some(m) if m.status.stage == Stage::Draft => {
                vec![("d", "start build"), ("e", "edit brief"), ("X", "discard"), ("n", "new change")]
            }
            Some(m) if m.m.closed_out => {
                let mut k = Vec::new();
                if m.m.pr.is_some() || m.m.source.as_deref().is_some_and(|s| s.starts_with("https://")) {
                    k.push(("o", if m.m.pr.is_some() { "open PR" } else { "open source" }));
                }
                k.push(("n", "new change"));
                k.push(("R", "refresh"));
                k
            }
            Some(m) => {
                let open: Vec<_> = m.threads.iter().filter(|t| !t.resolved).collect();
                let impl_alive = m.m.implementer.block.as_deref().is_some_and(|b| app.view.pane(b).is_some());
                let rev_alive = m.m.reviewer.block.as_deref().is_some_and(|b| app.view.pane(b).is_some());
                let asking = m.asking().is_some();
                let can_send = m.m.pr.is_some()
                    && !open.is_empty()
                    && open.iter().all(|t| m.m.verdicts.contains_key(&t.id))
                    && open.iter().any(|t| m.m.verdicts.get(&t.id).is_some_and(|j| j.sent.is_none()))
                    && impl_alive
                    && m.implementer.as_deref() != Some("blocked");
                let can_review = m.m.pr.is_some()
                    && m.pr.as_ref().is_none_or(|p| p.state == "OPEN")
                    && m.reviewer.as_deref() != Some("working")
                    && m.m.waiting_on != Some(Waiting::Reviewer);
                let can_ci = m.m.pr.is_some() && m.pr.as_ref().is_some_and(|p| p.failing());
                let can_open = m.m.pr.is_some() || m.m.source.as_deref().is_some_and(|s| s.starts_with("https://"));

                let mut k = Vec::new();
                if asking {
                    k.push(("a", "answer"));
                }
                if !open.is_empty() {
                    k.push(("f", "decide findings"));
                }
                if can_send {
                    k.push(("s", "send to builder"));
                }
                if can_ci {
                    k.push(("c", "preview CI"));
                }
                if can_review {
                    k.push(("r", "start review pass"));
                }
                let reviewer_asks = asking && m.asking() == m.m.reviewer.block.as_deref();
                if impl_alive || asking {
                    k.push(("g", if reviewer_asks { "go to reviewer" } else { "go to builder" }));
                }
                if rev_alive && !reviewer_asks {
                    k.push(("G", "go to reviewer"));
                }
                if can_open {
                    k.push(("o", if m.m.pr.is_some() { "open PR" } else { "open source" }));
                }
                if m.m.dispatched && !m.m.closed_out {
                    k.push(("x", "clean up"));
                }
                let primary = match m.label() {
                    "Answer" => "a",
                    "Fix CI" => "c",
                    "Clean up" => "x",
                    "Merge" => "o",
                    "Decide" if m.status.stage == Stage::Review => "r",
                    "Decide" if can_send => "s",
                    _ => "f",
                };
                k.sort_by_key(|(key, _)| *key != primary);
                k
            }
        },
        Tab::Agents => match app.selected() {
            Some(Row::Agent(s, g) | Row::Card(s, g, _)) => {
                let grp = &app.view.sessions[s].groups[g];
                let alive = grp.agent.is_some() && !grp.ended;
                let asking = grp.agent.as_ref().and_then(|a| a.status.as_deref()) == Some("blocked");
                let cards = match app.selected() {
                    Some(Row::Card(_, _, i)) => &grp.cards[i..=i],
                    _ => grp.cards.as_slice(),
                };
                let mut k = Vec::new();
                if asking {
                    k.push(("a", "answer"));
                }
                if cards.iter().any(|c| c.pr.failing()) {
                    k.push(("c", "preview CI"));
                }
                if alive {
                    k.push(("g", "go to agent"));
                    k.push(("m", "message agent"));
                }
                if !cards.is_empty() {
                    k.push(("o", "open PR"));
                }
                if cards.iter().any(|c| c.pr.open_threads > 0) {
                    k.push(("t", "preview threads"));
                }
                if k.is_empty() {
                    k.push(("R", "refresh"));
                }
                k
            }
            _ => vec![("R", "refresh")],
        },
        Tab::Triage => match app.selected() {
            Some(Row::Issue(_)) => vec![("↵", "draft from issue"), ("o", "open issue"), ("R", "refresh")],
            _ => vec![("n", "new change"), ("R", "refresh")],
        },
    };
    if app.selected().is_some() {
        if app.detail {
            list.insert(1.min(list.len()), ("esc", "back"));
        } else {
            list.insert(1.min(list.len()), ("space", "detail"));
        }
        if app.tab == Tab::Missions && !list.iter().any(|(k, _)| *k == "n") {
            list.push(("n", "new change"));
        }
    }
    list
}

fn footer(f: &mut Frame, app: &App, area: Rect) {
    let w = area.width as usize;

    let mut keys = footer_keys(app);

    // Always pin `? help` on the right so narrow viewports never clip it.
    let help_spans = vec![keycap("?"), Span::styled(" help ", Style::new().fg(DIM).bg(BG_ELEVATED))];
    let help_w: usize = help_spans.iter().map(|s| s.width()).sum();

    let mode = if app.verdicts.is_some() { " Findings " } else { " " };
    let mut left = vec![Span::styled(mode, Style::new().fg(AMBER).bg(BG_ELEVATED))];
    let mut used = mode.width();
    let budget = w.saturating_sub(help_w + 1);
    for (k, what) in keys.drain(..) {
        let item_w = k.width() + 2 + 1 + what.width() + 2;
        if used + item_w > budget {
            break;
        }
        left.push(if used == mode.width() { pill(k, BG_BASE, ACCENT) } else { keycap(k) });
        left.push(soft(format!(" {what}  ")));
        used += item_w;
    }

    if used + help_w <= w {
        left.push(Span::styled(" ".repeat(w - used - help_w), Style::new().bg(BG_ELEVATED)));
        left.extend(help_spans);
    } else if used < w {
        left.push(Span::styled(" ".repeat(w - used), Style::new().bg(BG_ELEVATED)));
    }
    f.render_widget(Paragraph::new(Line::from(left).style(Style::new().bg(BG_ELEVATED))), area);
}

fn list(f: &mut Frame, app: &App, area: Rect) {
    let rows = app.rows();
    let w = area.width.saturating_sub(4) as usize;
    let sel = app.selected_index();
    let list_focused = app.verdicts.is_none() && (app.wide || !app.detail);

    let mut state = ListState::default();
    let mut k = 0;
    let mut items = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let mut on = false;
        if r.selectable() {
            if k == sel {
                state.select(Some(i));
                on = true;
            }
            k += 1;
        }
        let bg = if on {
            if list_focused { BG_SELECTED } else { BG_SELECTED_DIM }
        } else {
            BG_SURFACE
        };
        let is_first = i == 0;
        let prev_is_heading = i > 0 && matches!(rows[i - 1], Row::Heading(_));
        let is_last_card = matches!(r, Row::Card(s, g, c) if *c + 1 == app.view.sessions[*s].groups[*g].cards.len());
        let text = if app.tab == Tab::Missions && r.selectable() {
            map::plain(app, r, k - 1, w, on, bg)
        } else {
            row_text(app, r, w, on, list_focused, bg, is_first, prev_is_heading, is_last_card)
        };
        items.push(ListItem::new(text));
    }

    let (title, meta) = match app.tab {
        Tab::Missions => {
            let active = app.view.missions.iter().filter(|m| !m.m.closed_out).count();
            ("Changes", if active > 0 { Some(Span::styled(format!("{active} active"), Style::new().fg(DIM).bg(BG_SURFACE))) } else { None })
        }
        Tab::Agents => {
            let n: usize = app.view.sessions.iter().map(|s| s.groups.iter().filter(|g| g.agent.is_some()).count()).sum();
            ("Agents", if n > 0 { Some(Span::styled(format!("{n} live"), Style::new().fg(DIM).bg(BG_SURFACE))) } else { None })
        }
        Tab::Triage => {
            let n = app.view.issues.len();
            ("Open issues", if n > 0 { Some(Span::styled(format!("{n} open"), Style::new().fg(DIM).bg(BG_SURFACE))) } else { None })
        }
    };

    // No highlight_symbol here: every selectable row owns columns 0..2 (`▎ ` / `  `) so text never shifts!
    let list = List::new(items).block(panel(title, list_focused, meta));
    f.render_stateful_widget(list, area, &mut state);
}

#[allow(clippy::too_many_arguments)]
fn row_text(app: &App, r: &Row, w: usize, on: bool, focused: bool, bg: Color, is_first: bool, prev_is_heading: bool, is_last_card: bool) -> Text<'static> {
    let v = &app.view;
    let bar = if on {
        Span::styled("▎ ", Style::new().fg(if focused { ACCENT } else { BORDER_FOCUS }).bg(bg))
    } else {
        Span::styled("  ", Style::new().bg(bg))
    };
    let meta_c = if on { DIM } else { FAINT };

    match r {
        Row::Heading(h) => {
            let mut lines = Vec::new();
            if !is_first {
                lines.push(pad_line(vec![], w, BG_SURFACE));
            }
            lines.push(section_heading(h, None, w, BG_SURFACE));
            Text::from(lines)
        }
        Row::Note(n) => {
            let mut lines = vec![pad_line(vec![], w, BG_SURFACE)];
            for l in wrap(n, w.saturating_sub(2)) {
                lines.push(pad_line(vec![Span::styled("  ", Style::new().bg(BG_SURFACE)), dim(l)], w, BG_SURFACE));
            }
            Text::from(lines)
        }
        Row::Mission(_) => unreachable!("changes use map::plain"),
        Row::Agent(s, g) => {
            let g = &v.sessions[*s].groups[*g];
            let state = if g.ended { Some("ended") } else { g.agent.as_ref().and_then(|a| a.status.as_deref()) };
            let wait_pill = g.agent.as_ref().and_then(|p| {
                let wt = waited(p.since, now_ms());
                if p.status.as_deref() == Some("blocked") {
                    Some(pill(&format!("Answer {wt}"), AMBER, AMBER_BG))
                } else {
                    None
                }
            });
            let app_tag = g.app.as_ref().map(|a| format!("  {a}")).unwrap_or_default();
            let reserve = 4 + app_tag.width() + wait_pill.as_ref().map(|p| p.width() + 1).unwrap_or(0);
            let mut spans = vec![
                bar.clone(),
                state_glyph(app, state),
                Span::styled(" ", Style::new().bg(bg)),
                Span::styled(trunc(&g.name, w.saturating_sub(reserve)), Style::new().fg(TEXT).bg(bg).bold()),
            ];
            if !app_tag.is_empty() {
                spans.push(Span::styled(app_tag, Style::new().fg(meta_c).bg(bg)));
            }
            if let Some(wp) = wait_pill {
                let used: usize = spans.iter().map(|s| s.width()).sum();
                let gap = w.saturating_sub(used + wp.width());
                if gap > 0 {
                    spans.push(Span::styled(" ".repeat(gap), Style::new().bg(bg)));
                }
                spans.push(wp);
            }
            let mut lines = Vec::new();
            if !is_first && !prev_is_heading {
                lines.push(pad_line(vec![], w, BG_SURFACE));
            }
            lines.push(pad_line(spans, w, bg));
            if let Some(msg) = g.agent.as_ref().and_then(|a| a.msg.clone()).filter(|m| !m.is_empty()) {
                let msg_c = if state == Some("blocked") { AMBER } else { DIM };
                lines.push(pad_line(
                    vec![
                        if on { Span::styled("▎ ", Style::new().fg(if focused { ACCENT } else { BORDER_FOCUS }).bg(bg)) } else { Span::styled("  ", Style::new().bg(bg)) },
                        Span::styled("  ", Style::new().bg(bg)),
                        Span::styled(trunc(&msg, w.saturating_sub(5)), Style::new().fg(msg_c).bg(bg)),
                    ],
                    w,
                    bg,
                ));
            }
            Text::from(lines)
        }
        Row::Card(s, g, c) => {
            let card: &Card = &v.sessions[*s].groups[*g].cards[*c];
            let p = &card.pr;
            let repo = p.repo.split('/').nth(1).unwrap_or(&p.repo).to_string();
            let branch_stem = if is_last_card { "  └─ " } else { "  ├─ " };
            let mut spans = vec![
                bar,
                Span::styled(branch_stem, Style::new().fg(meta_c).bg(bg)),
                Span::styled(format!("#{} ", p.number), Style::new().fg(ACCENT).bg(bg)),
                Span::styled(format!("{repo} "), Style::new().fg(DIM).bg(bg)),
            ];
            if card.column != Column::Done && card.reason != Some("CI failed") {
                if let Some(ci) = ci_label(p.checks.as_deref(), bg) {
                    spans.push(ci);
                    spans.push(Span::styled("  ", Style::new().bg(bg)));
                }
            }
            let badge = card_pill(app, card);
            let threads = if p.open_threads > 0 { format!("✎{} ", p.open_threads) } else { String::new() };
            let prefix_w: usize = spans.iter().map(|s| s.width()).sum();
            let room = w.saturating_sub(prefix_w + badge.width() + threads.width() + 1);
            if room >= 8 {
                spans.push(Span::styled(trunc(&p.title, room), Style::new().fg(if on { TEXT } else { TEXT_SOFT }).bg(bg)));
            }
            let used: usize = spans.iter().map(|s| s.width()).sum();
            let gap = w.saturating_sub(used + badge.width() + threads.width());
            if gap > 0 {
                spans.push(Span::styled(" ".repeat(gap), Style::new().bg(bg)));
            }
            if !threads.is_empty() {
                spans.push(Span::styled(threads, Style::new().fg(PURPLE).bg(bg)));
            }
            spans.push(badge);
            Text::from(pad_line(spans, w, bg))
        }
        Row::Issue(i) => {
            let is = &v.issues[*i];
            let age = crate::board::parse_ms(&is.updated_at).map(|at| waited(Some(at), now_ms())).unwrap_or_default();
            let age_w = if age.is_empty() { 0 } else { age.width() + 1 };
            let title = trunc(&is.title, w.saturating_sub(3 + age_w));
            let gap = w.saturating_sub(2 + title.width() + age_w);
            let mut l1 = vec![
                bar.clone(),
                Span::styled(title, Style::new().fg(if on { TEXT } else { TEXT_SOFT }).bg(bg).bold()),
                Span::styled(" ".repeat(gap), Style::new().bg(bg)),
            ];
            if !age.is_empty() {
                l1.push(Span::styled(format!(" {age}"), Style::new().fg(meta_c).bg(bg)));
            }
            let head = format!("{}#{}", is.repo, is.number);
            let label_bg = if on { BG_ELEVATED } else { NEUTRAL_BG };
            let label_fg = if on { TEXT_SOFT } else { DIM };
            let mut l2 = vec![
                if on { Span::styled("▎ ", Style::new().fg(if focused { ACCENT } else { BORDER_FOCUS }).bg(bg)) } else { Span::styled("  ", Style::new().bg(bg)) },
                Span::styled(head, Style::new().fg(ACCENT).bg(bg)),
            ];
            for l in is.labels.iter().take(3) {
                let used: usize = l2.iter().map(|s| s.width()).sum();
                if used + l.width() + 3 > w {
                    break;
                }
                l2.push(Span::styled(" ", Style::new().bg(bg)));
                l2.push(Span::styled(format!(" {l} "), Style::new().fg(label_fg).bg(label_bg)));
            }
            let spacer = pad_line(vec![], w, BG_SURFACE);
            Text::from(vec![pad_line(l1, w, bg), pad_line(l2, w, bg), spacer])
        }
    }
}

fn detail(f: &mut Frame, app: &mut App, area: Rect) {
    match app.context() {
        Tab::Missions => match app.mission().cloned() {
            Some(m) => mission_detail(f, app, &m, area),
            None => empty(
                f,
                area,
                "Changes",
                &[
                    Line::from(Span::styled("No change selected", Style::new().fg(TEXT).bold())),
                    Line::raw(""),
                    Line::from(soft("Start with an issue or write a brief:")),
                    Line::raw(""),
                    Line::from(vec![
                        Span::styled("● Brief", Style::new().fg(DIM)),
                        faint(" ── "),
                        Span::styled("● Build", Style::new().fg(CYAN)),
                        faint(" ── "),
                        Span::styled("● Review", Style::new().fg(PURPLE)),
                        faint(" ── "),
                        Span::styled("◉ Decide", Style::new().fg(AMBER)),
                        faint(" ── "),
                        Span::styled("● Ready", Style::new().fg(GREEN)),
                    ]),
                    Line::raw(""),
                    Line::from(vec![keycap("n"), dim(" start a new change   "), keycap("3"), dim(" choose from Issues")]),
                ],
            ),
        },
        Tab::Agents => agent_detail(f, app, area),
        Tab::Triage => issue_detail(f, app, area),
    }
}

fn empty(f: &mut Frame, area: Rect, title: &str, lines: &[Line<'static>]) {
    let mut padded = vec![Line::raw("")];
    padded.extend(lines.iter().cloned());
    f.render_widget(Paragraph::new(padded).wrap(Wrap { trim: false }).block(panel(title, false, None)), area);
}

fn kv(k: &str, v: Vec<Span<'static>>) -> Line<'static> {
    let mut s = vec![Span::styled(format!("{k:<12}"), Style::new().fg(DIM))];
    s.extend(v);
    Line::from(s)
}

/// Review, decisions and fixes share a step because they repeat on the same PR.
fn pipeline_line(m: &MissionView, w: usize) -> Line<'static> {
    let stage = m.status.stage;
    let cur: u8 = match stage {
        Stage::Draft => 0,
        Stage::Building => 1,
        Stage::Review | Stage::Verdicts | Stage::Fixing | Stage::Ci => 2,
        Stage::Ready | Stage::Merged | Stage::Closed => 3,
    };
    let round_sfx = if m.m.round > 0 { format!(" pass {}", m.m.round) } else { String::new() };
    let loop_label = match stage {
        Stage::Review | Stage::Verdicts | Stage::Fixing => format!("{}{round_sfx} ↻", m.label()),
        Stage::Ci => format!("CI{round_sfx}"),
        Stage::Draft | Stage::Building => "Review ↻".to_string(),
        Stage::Ready | Stage::Merged | Stage::Closed => format!("Review{round_sfx}"),
    };
    let loop_color = match stage {
        Stage::Review => PURPLE,
        Stage::Verdicts => AMBER,
        Stage::Fixing => CYAN,
        _ => PURPLE,
    };
    let (end_label, end_color) = if stage == Stage::Merged || m.label() == "Merged" {
        ("Merged", GREEN)
    } else if stage == Stage::Closed {
        ("Closed", DIM)
    } else {
        ("Ready", GREEN)
    };

    let steps: [(String, u8, Color); 4] = [
        ("Brief".into(), 0, DIM),
        ("Build".into(), 1, CYAN),
        (loop_label, 2, loop_color),
        (end_label.into(), 3, end_color),
    ];
    let conn = if w >= 54 { " ── " } else { " " };
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, (name, step, active_c)) in steps.into_iter().enumerate() {
        if idx > 0 {
            let line_c = if step <= cur { BORDER_FOCUS } else { BORDER_SUBTLE };
            spans.push(Span::styled(conn, Style::new().fg(line_c)));
        }
        if step < cur || (step == 3 && m.m.closed_out) {
            spans.push(Span::styled("✓ ", Style::new().fg(if step == 3 { end_color } else { GREEN })));
            spans.push(Span::styled(name, Style::new().fg(if step == 3 { end_color } else { DIM })));
        } else if step == cur {
            spans.push(Span::styled("◉ ", Style::new().fg(active_c).bold()));
            spans.push(Span::styled(name, Style::new().fg(active_c).bold()));
        } else {
            spans.push(Span::styled("○ ", Style::new().fg(FAINT)));
            spans.push(Span::styled(name, Style::new().fg(FAINT)));
        }
    }
    Line::from(spans)
}

/// Segmented findings progress bar in plain Unicode (used when Kitty graphics are unavailable).
fn findings_bar_spans(cols: usize, keep: usize, drop: usize, pending: usize) -> Vec<Span<'static>> {
    let total = keep + drop + pending;
    if total == 0 || cols < 4 {
        return Vec::new();
    }
    let mut k = (keep * cols + total / 2) / total;
    let mut d = (drop * cols + total / 2) / total;
    if keep > 0 && k == 0 {
        k = 1;
    }
    if drop > 0 && d == 0 {
        d = 1;
    }
    while k + d > cols {
        if k >= d && k > 0 {
            k -= 1;
        } else if d > 0 {
            d -= 1;
        }
    }
    let p = cols.saturating_sub(k + d);
    let mut out = Vec::new();
    if k > 0 {
        out.push(Span::styled("━".repeat(k), Style::new().fg(GREEN)));
    }
    if d > 0 {
        out.push(Span::styled("━".repeat(d), Style::new().fg(RED)));
    }
    if p > 0 {
        out.push(Span::styled("━".repeat(p), Style::new().fg(AMBER)));
    }
    out
}

fn mission_detail(f: &mut Frame, app: &mut App, m: &MissionView, area: Rect) {
    let focused = app.verdicts.is_some() || app.detail;
    let compact = app.wide && !app.detail && app.verdicts.is_none() && area.height < 18;
    let [workspace, review] = if app.wide {
        Layout::horizontal([Constraint::Percentage(44), Constraint::Min(48)]).areas(area)
    } else { [area, area] };
    let mut block = panel("Change", focused, None);
    let inner = block.inner(workspace);
    let w = inner.width as usize;

    let st = m.status.stage;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut gfx_slots: Vec<(usize, u16, u16, u32, Color)> = Vec::new(); // (line_idx, col_offset, cols, img_id, bg)
    let has_gfx = app.graphics.is_some();

    // Title (stage is shown by the stepper + callout below, not duplicated as a chip here)
    let title = trunc(&m.m.title, w);
    lines.push(pad_line(vec![Span::styled(title, Style::new().fg(TEXT).bold())], w, BG_SURFACE));

    // Repo / branch subtitle (round is shown once in the stepper)
    let repo = if w < 48 { m.m.repo.rsplit('/').next().unwrap_or_default() } else { &m.m.repo };
    let branch = trunc(&m.m.branch, w.saturating_sub(repo.width() + m.m.base.width() + 6));
    lines.push(Line::from(vec![soft(repo.to_string()), faint(" · "), Span::styled(branch, Style::new().fg(ACCENT)), dim(format!(" ← {}", m.m.base))]));
    if !compact {
        lines.push(Line::raw(""));
        lines.push(pipeline_line(m, w));
    }

    // Prominent tinted needs-you callout banner with selection-accurate hint
    if let Some(n) = &m.status.needs {
        if !compact { lines.push(Line::raw("")); }
        let asking = m.asking().is_some();
        let (fg, bg, hint) = if asking {
            (AMBER, AMBER_BG, "a answer")
        } else {
            match st {
                Stage::Ready => (GREEN, GREEN_BG, "o open PR"),
                Stage::Draft => (AMBER, AMBER_BG, "d start build · e edit brief"),
                Stage::Verdicts => {
                    if app.verdicts.is_some() {
                        (AMBER, AMBER_BG, "y fix · n drop")
                    } else if n == "Send to builder" {
                        (AMBER, AMBER_BG, "s send to builder")
                    } else {
                        (AMBER, AMBER_BG, "f decide findings")
                    }
                }
                Stage::Fixing if m.label() == "Fix CI" => (RED, RED_BG, "c preview CI"),
                Stage::Review => (AMBER, AMBER_BG, "r start review pass"),
                Stage::Merged | Stage::Closed | Stage::Building => (AMBER, AMBER_BG, "x clean up"),
                _ => (AMBER, AMBER_BG, "f decide findings"),
            }
        };
        let hint_w = hint.width() + 2;
        let room = w.saturating_sub(3 + hint_w);
        let msg = if st == Stage::Verdicts && n.width() > room && n != "Send to builder" {
            format!("{} pending", map::weave(m).decisions[2])
        } else {
            trunc(n, room)
        };
        let gap = w.saturating_sub(2 + msg.width() + hint_w);
        lines.push(pad_line(
            vec![
                Span::styled("▎ ", Style::new().fg(fg).bg(bg).bold()),
                Span::styled(msg, Style::new().fg(fg).bg(bg).bold()),
                Span::styled(" ".repeat(gap), Style::new().bg(bg)),
                Span::styled(format!("{hint} "), Style::new().fg(TEXT_SOFT).bg(bg)),
            ],
            w,
            bg,
        ));
    }

    if !compact || inner.height > 10 { lines.push(Line::raw("")); }

    // PR row
    match &m.pr {
        Some(p) => {
            let mut v = vec![
                Span::styled(format!("#{}", p.number), Style::new().fg(ACCENT).bold()),
                Span::raw("  "),
                ci_glyph(p.checks.as_deref()),
                soft(format!(" {}", p.checks.as_deref().map(|c| c.to_lowercase()).unwrap_or_else(|| "no checks".into()))),
            ];
            if p.open_threads > 0 {
                v.push(Span::raw("  "));
                v.push(pill(&format!("✎ {} open", p.open_threads), PURPLE, PURPLE_BG));
            }
            if p.draft {
                v.push(Span::raw("  "));
                v.push(status_pill("Draft"));
            }
            if p.state != "OPEN" {
                v.push(Span::raw("  "));
                v.push(status_pill(if p.state == "MERGED" { "Merged" } else { "Closed" }));
            }
            lines.push(kv("PR", v));
        }
        None => lines.push(kv("PR", vec![dim(m.m.pr.clone().unwrap_or_else(|| "not opened yet".into()))])),
    }

    // Implementer & Reviewer rows (with optional Kitty provider avatar)
    for (label, state, role) in [("Builder", &m.implementer, &m.m.implementer), ("Reviewer", &m.reviewer, &m.m.reviewer)] {
        let gone = role.block.is_some() && state.is_none();
        let st_opt = if role.block.is_none() {
            None
        } else if gone {
            Some("ended")
        } else {
            state.as_deref()
        };
        let what = if role.block.is_none() {
            "not started".to_string()
        } else if gone {
            "pane closed".into()
        } else {
            agent_label(app, role.block.as_deref().unwrap_or_default(), state.as_deref().unwrap_or_default()).into()
        };
        let mut v = Vec::new();
        if has_gfx {
            let line_idx = lines.len();
            let kind = AgentKind::from_name(Some(&role.agent));
            gfx_slots.push((line_idx, 12, 2, kind.image_id(), BG_SURFACE));
            v.push(Span::raw("   "));
        }
        v.push(state_glyph(app, st_opt));
        v.push(Span::raw(" "));
        v.push(Span::styled(role.agent.clone(), Style::new().fg(TEXT)));
        let status_c = match st_opt {
            Some("blocked") => AMBER,
            Some("working") => CYAN,
            Some("done") => GREEN,
            Some("error") => RED,
            _ => DIM,
        };
        v.push(Span::styled(format!("  {what}"), Style::new().fg(status_c)));
        lines.push(kv(label, v));

        if let Some(msg) = role.block.as_ref().and_then(|b| app.view.pane(b)).and_then(|p| p.msg.clone()).filter(|s| !s.is_empty()) {
            lines.push(kv("", vec![Span::styled("↳ ", Style::new().fg(FAINT)), soft(trunc(&msg, w.saturating_sub(15)))]));
        }
    }

    if !compact || lines.len() + 2 <= inner.height as usize {
        let brief = m.m.brief.rsplit('/').next().unwrap_or_default();
        for (key, path) in [("Worktree", m.m.worktree.as_str()), ("Brief", brief)] {
            let room = w.saturating_sub(12);
            let label = if path.width() <= room { path.to_string() } else { format!("…{}", tail(path, room.saturating_sub(1))) };
            lines.push(kv(key, vec![dim(label)]));
        }
    }
    if !compact && m.m.log.len() >= 2 && w >= 30 {
        let first = m.m.log.first().unwrap().at;
        let last = m.m.log.last().unwrap().at;
        if last > first {
            let cols = w.min(48) as u16;
            let marks: Vec<u16> = m.m.log.iter().map(|n| {
                let fraction = (n.at - first) as f64 / (last - first) as f64;
                (fraction.clamp(0., 1.) * f64::from(cols - 1)).round() as u16
            }).collect();
            lines.push(Line::raw(""));
            lines.push(section_heading("Timeline", Some(dim(format!("{} events · {} min", marks.len(), (last - first) / 60_000))), w, BG_SURFACE));
            if let Some(g) = &mut app.graphics {
                let id = g.timeline(cols, &marks);
                gfx_slots.push((lines.len(), 0, cols, id, BG_SURFACE));
                lines.push(Line::raw(""));
            } else {
                let ticks: String = (0..cols).map(|i| if marks.contains(&i) { '●' } else { '─' }).collect();
                lines.push(Line::from(Span::styled(ticks, Style::new().fg(ACCENT))));
            }
            let time = |at| chrono::DateTime::from_timestamp_millis(at)
                .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
            lines.push(Line::from(vec![dim(time(first)), Span::raw(" ".repeat(cols as usize - 10)), dim(time(last))]));
        }
    }

    // Findings section with summary + segmented breakdown bar + exact scroll anchor
    let open: Vec<_> = m.threads.iter().filter(|t| !t.resolved).collect();
    let mut selected_finding_line: Option<usize> = None;
    let place = |f: &mut Frame, inner: Rect, scroll: u16, slots: &mut Vec<(usize, u16, u16, u32, Color)>| {
        for (line, x, width, id, bg) in slots.drain(..) {
            if let Some(y) = line.checked_sub(scroll as usize).filter(|&r| r < inner.height as usize)
                && x + width <= inner.width
            {
                graphics::place(f.buffer_mut(), Rect::new(inner.x + x, inner.y + y as u16, width, 1), id, bg);
            }
        }
    };
    if app.wide {
        f.render_widget(Paragraph::new(std::mem::take(&mut lines)).block(block), workspace);
        place(f, inner, 0, &mut gfx_slots);
        let title = if app.verdicts.is_some() { "Fix or drop" } else if open.is_empty() { "Activity" } else { "Review" };
        block = panel(title, app.verdicts.is_some(), None);
    }
    let inner = block.inner(review);
    let w = inner.width as usize;

    if !open.is_empty() {
        let [keep_n, drop_n, pend_n] = map::weave(m).decisions;

        if !app.wide { lines.push(Line::raw("")); }
        let bar_cols = 14usize.min(w / 4);
        let summary_text = format!("{keep_n} fix · {drop_n} drop · {pend_n} pending");
        let heading_idx = lines.len();
        let mut hspans = vec![
            Span::styled(format!("FINDINGS · {}", open.len()), Style::new().fg(DIM).bold()),
            Span::styled("  ", Style::new().bg(BG_SURFACE)),
            Span::styled(summary_text, Style::new().fg(TEXT_SOFT)),
        ];
        let used_h: usize = hspans.iter().map(|s| s.width()).sum();
        if bar_cols >= 6 && used_h + bar_cols + 2 <= w {
            let pad_h = w - used_h - bar_cols;
            hspans.push(Span::styled(" ".repeat(pad_h), Style::new().bg(BG_SURFACE)));
            let bar_x = (w - bar_cols) as u16;
            if let Some(g) = &mut app.graphics {
                if let Some(id) = g.findings_bar_id(bar_cols as u16, keep_n, drop_n, pend_n) {
                    gfx_slots.push((heading_idx, bar_x, bar_cols as u16, id, BG_SURFACE));
                    hspans.push(Span::styled(" ".repeat(bar_cols), Style::new().bg(BG_SURFACE)));
                } else {
                    hspans.extend(findings_bar_spans(bar_cols, keep_n, drop_n, pend_n));
                }
            } else {
                hspans.extend(findings_bar_spans(bar_cols, keep_n, drop_n, pend_n));
            }
        }
        lines.push(pad_line(hspans, w, BG_SURFACE));
        if !compact {
            lines.push(Line::from(Span::styled("─".repeat(w), Style::new().fg(BORDER_SUBTLE))));
        }

        for (i, t) in open.iter().enumerate() {
            let sel = app.verdicts == Some(i);
            if sel {
                selected_finding_line = Some(lines.len());
            }
            let j = m.m.verdicts.get(&t.id);
            let vpill = match j.map(|j| j.verdict) {
                Some(Verdict::Keep) => pill("✓ fix", GREEN, GREEN_BG),
                Some(Verdict::Drop) => pill("✗ drop", RED, RED_BG),
                None => pill("· pending", AMBER, AMBER_BG),
            };
            let sent = j.and_then(|j| j.sent).map(|r| format!(" pass {r}")).unwrap_or_default();
            let bg = if sel { BG_SELECTED } else { BG_SURFACE };
            let first = t.comments.first();
            let body = first.map(|c| c.body.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let author = trunc(first.map(|c| c.author.as_str()).unwrap_or("?"), 18);
            let author_tag = format!("@{author}");
            let place_room = w.saturating_sub(2 + vpill.width() + sent.width() + author_tag.width() + 3);
            let place = trunc(&t.place(), place_room);

            let mut head = vec![
                Span::styled(if sel { "▎ " } else { "  " }, Style::new().fg(ACCENT).bg(bg)),
                vpill,
                Span::styled(sent, Style::new().fg(FAINT).bg(bg)),
                Span::styled(format!(" {place}"), Style::new().fg(ACCENT).bg(bg)),
            ];
            let used: usize = head.iter().map(|s| s.width()).sum();
            let gap = w.saturating_sub(used + author_tag.width());
            if gap > 0 {
                head.push(Span::styled(" ".repeat(gap), Style::new().bg(bg)));
            }
            head.push(Span::styled(author_tag, Style::new().fg(DIM).bg(bg)));
            lines.push(pad_line(head, w, bg));

            let body_w = w.saturating_sub(4);
            let limit = if compact { body_w } else if sel { body_w * 4 } else { body_w * 2 };
            for chunk in wrap(&trunc(&body, limit), body_w) {
                lines.push(pad_line(
                    vec![
                        Span::styled(if sel { "▎   " } else { "    " }, Style::new().fg(ACCENT).bg(bg)),
                        Span::styled(chunk, Style::new().fg(if sel { TEXT } else { TEXT_SOFT }).bg(bg)),
                    ],
                    w,
                    bg,
                ));
            }
            if let Some(j) = j.filter(|j| j.verdict == Verdict::Drop && !j.note.is_empty()) {
                lines.push(pad_line(
                    vec![
                        Span::styled(if sel { "▎   " } else { "    " }, Style::new().fg(ACCENT).bg(bg)),
                        Span::styled(format!("↳ reason: {}", trunc(&j.note, w.saturating_sub(14))), Style::new().fg(RED).bg(bg)),
                    ],
                    w,
                    bg,
                ));
            }
            // Quiet breathing gap between findings
            if !compact { lines.push(pad_line(vec![], w, BG_SURFACE)); }
        }
    }

    let show_log = !compact || open.is_empty() || lines.len() + 3 <= inner.height as usize;
    if !m.m.log.is_empty() && (!open.is_empty() || !app.wide) && show_log {
        lines.push(Line::raw(""));
        lines.push(section_heading("ACTIVITY", None, w, BG_SURFACE));
    }
    if m.m.log.is_empty() && open.is_empty() {
        lines.push(Line::from(dim("No activity yet.")));
    } else if show_log {
        for n in m.m.log.iter().rev().take(8) {
            let t = chrono::DateTime::from_timestamp_millis(n.at)
                .map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string())
                .unwrap_or_default();
            lines.push(Line::from(vec![
                Span::styled(format!("{t}  "), Style::new().fg(FAINT)),
                dim(trunc(&n.text, w.saturating_sub(15))),
            ]));
        }
    }

    // Only scroll when the selected finding (plus its body) falls outside the visible viewport.
    let scroll = match selected_finding_line {
        Some(ln) if ln + 5 > inner.height as usize => (ln as u16).saturating_sub(inner.height / 3),
        _ => 0,
    };

    f.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), review);
    place(f, inner, scroll, &mut gfx_slots);
}

fn wrap(s: &str, w: usize) -> Vec<String> {
    if w == 0 {
        return vec![String::new()];
    }
    let mut out = vec![String::new()];
    for word in s.split(' ') {
        let cur = out.last_mut().unwrap();
        if !cur.is_empty() && cur.width() + word.width() + 1 > w {
            out.push(word.to_string());
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    out
}

fn agent_detail(f: &mut Frame, app: &App, area: Rect) {
    let Some(g) = app.group().cloned() else {
        return empty(
            f,
            area,
            "Agent",
            &[
                Line::from(Span::styled("No agent selected", Style::new().fg(TEXT).bold())),
                Line::raw(""),
                Line::from(soft("Every coding agent across your Rex sessions appears here alongside its PRs.")),
                Line::raw(""),
                Line::from(vec![dim("Agents waiting for an answer rise to the top — press "), keycap("a"), dim(" to answer directly.")]),
            ],
        );
    };
    let selected = match app.selected() {
        Some(Row::Card(_, _, i)) => g.cards.get(i),
        _ => None,
    };
    let block = panel("Agent", app.detail, None);
    let inner = block.inner(area);
    let w = inner.width as usize;
    let has_gfx = app.graphics.is_some();
    let mut avatar_slot: Option<(usize, u16, u32)> = None;

    let mut lines: Vec<Line<'static>> = Vec::new();
    let status_pill = if let Some(p) = &g.agent {
        let st = p.status.as_deref().unwrap_or("shell");
        let wt = waited(p.since, now_ms());
        let label = agent_label(app, &p.block, st);
        let lbl = if wt.is_empty() { label.to_string() } else { format!("{label} · {wt}") };
        match st {
            "blocked" => pill(&lbl, AMBER, AMBER_BG),
            "working" => pill(&lbl, CYAN, CYAN_BG),
            "done" => pill(&lbl, GREEN, GREEN_BG),
            "error" => pill(&lbl, RED, RED_BG),
            _ => pill(&lbl, DIM, NEUTRAL_BG),
        }
    } else {
        pill("ended", DIM, NEUTRAL_BG)
    };

    let title = trunc(&g.name, w.saturating_sub(status_pill.width() + 2));
    let gap = w.saturating_sub(title.width() + status_pill.width());
    lines.push(pad_line(
        vec![Span::styled(title, Style::new().fg(TEXT).bold()), Span::raw(" ".repeat(gap)), status_pill],
        w,
        BG_SURFACE,
    ));

    if let Some(card) = selected {
        let pr = &card.pr;
        let label = format!("{}#{}  ", pr.repo, pr.number);
        lines.push(Line::from(vec![
            Span::styled(label.clone(), Style::new().fg(ACCENT).bold()),
            soft(trunc(&pr.title, w.saturating_sub(label.width()))),
        ]));
        lines.push(Line::from(vec![ci_glyph(pr.checks.as_deref()), soft(format!("  {} open threads  ", pr.open_threads)), card_pill(app, card)]));
    }

    if let Some(p) = &g.agent {
        let mut sub = Vec::new();
        if has_gfx {
            avatar_slot = Some((lines.len(), 0, AgentKind::from_name(g.app.as_deref()).image_id()));
            sub.push(Span::raw("   "));
        }
        sub.push(state_glyph(app, p.status.as_deref()));
        sub.push(Span::raw(" "));
        sub.push(soft(g.app.clone().unwrap_or_else(|| "terminal".into())));
        lines.push(Line::from(sub));

        if let Some(msg) = &p.msg {
            lines.push(Line::raw(""));
            if p.status.as_deref() == Some("blocked") {
                for (idx, l) in wrap(msg, w.saturating_sub(4)).into_iter().enumerate() {
                    let hint = if idx == 0 { " a answer " } else { "" };
                    let room = w.saturating_sub(2 + l.width() + hint.width());
                    lines.push(pad_line(
                        vec![
                            Span::styled("▎ ", Style::new().fg(AMBER).bg(AMBER_BG).bold()),
                            Span::styled(l, Style::new().fg(AMBER).bg(AMBER_BG).bold()),
                            Span::styled(" ".repeat(room), Style::new().bg(AMBER_BG)),
                            Span::styled(hint, Style::new().fg(DIM).bg(AMBER_BG)),
                        ],
                        w,
                        AMBER_BG,
                    ));
                }
            } else {
                for l in wrap(msg, w) {
                    lines.push(Line::from(soft(l)));
                }
            }
        }
        lines.push(Line::raw(""));
        if let Some(c) = &p.cwd {
            lines.push(kv("Folder", vec![dim(trunc(c, w.saturating_sub(12)))]));
        }
        if let Some(b) = &p.branch {
            lines.push(kv("Branch", vec![Span::styled(b.clone(), Style::new().fg(ACCENT))]));
        }
        if let Some(m) = app.view.missions.iter().find(|m| [&m.m.implementer.block, &m.m.reviewer.block].iter().any(|b| b.as_deref() == Some(&p.block))) {
            lines.push(kv("Change", vec![Span::styled(m.m.title.clone(), Style::new().fg(ACCENT).bold())]));
        }
    } else {
        lines.push(Line::from(dim("This agent has ended; its PRs stay linked here.")));
    }

    if selected.is_none() && !g.cards.is_empty() {
        lines.push(Line::raw(""));
        lines.push(section_heading("PULL REQUESTS", Some(faint(format!("{}", g.cards.len()))), w, BG_SURFACE));
        for c in &g.cards {
            let p = &c.pr;
            let badge = card_pill(app, c);
            let mut head = vec![
                ci_glyph(p.checks.as_deref()),
                Span::styled(format!(" {}#{}", p.repo, p.number), Style::new().fg(ACCENT).bold()),
            ];
            if p.open_threads > 0 {
                head.push(Span::styled(format!("  ✎ {}", p.open_threads), Style::new().fg(PURPLE)));
            }
            let used: usize = head.iter().map(|s| s.width()).sum();
            let gap = w.saturating_sub(used + badge.width());
            if gap > 0 {
                head.push(Span::raw(" ".repeat(gap)));
            }
            head.push(badge);
            lines.push(pad_line(head, w, BG_SURFACE));
            lines.push(Line::from(vec![Span::raw("  "), soft(trunc(&p.title, w.saturating_sub(2)))]));
            lines.push(Line::raw(""));
        }
    }

    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);

    if has_gfx {
        if let Some((line_idx, col_off, id)) = avatar_slot {
            if (line_idx as u16) < inner.height && col_off + 2 <= inner.width {
                graphics::place(
                    f.buffer_mut(),
                    Rect { x: inner.x + col_off, y: inner.y + line_idx as u16, width: 2, height: 1 },
                    id,
                    BG_SURFACE,
                );
            }
        }
    }
}

fn issue_detail(f: &mut Frame, app: &App, area: Rect) {
    let Some(Row::Issue(i)) = app.selected() else {
        let mut lines = vec![
            Line::from(Span::styled("No issue selected", Style::new().fg(TEXT).bold())),
            Line::raw(""),
            Line::from(soft("Issues from your GitHub triage queries (settings.json):")),
            Line::raw(""),
        ];
        for q in &app.view.settings.triage {
            lines.push(Line::from(vec![Span::styled("  • ", Style::new().fg(ACCENT)), dim(q.clone())]));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![keycap("n"), dim(" new change   "), keycap("R"), dim(" refresh")]));
        return empty(f, area, "Issues", &lines);
    };
    let focused = app.detail;
    let is = &app.view.issues[i];
    let age = crate::board::parse_ms(&is.updated_at).map(|at| waited(Some(at), now_ms())).unwrap_or_default();
    let block = panel("Issue", focused, if age.is_empty() { None } else { Some(Span::styled(format!("updated {age}"), Style::new().fg(DIM).bg(BG_SURFACE))) });
    let w = block.inner(area).width as usize;

    let mut lines = vec![
        Line::from(Span::styled(is.title.clone(), Style::new().fg(TEXT).bold())),
        Line::from(vec![
            Span::styled(format!("{}#{}", is.repo, is.number), Style::new().fg(ACCENT).bold()),
            dim(format!(" · @{}", is.author)),
        ]),
    ];
    if !is.labels.is_empty() {
        let mut lspans = Vec::new();
        for l in &is.labels {
            lspans.push(pill(l, TEXT_SOFT, NEUTRAL_BG));
            lspans.push(Span::raw(" "));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(lspans));
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled("─".repeat(w), Style::new().fg(BORDER_SUBTLE))));
    lines.push(Line::raw(""));

    // Light markdown styling so issue descriptions read cleanly.
    for raw in is.body.lines().take(60) {
        let trimmed = raw.trim_start();
        if let Some(rest) = trimmed.strip_prefix("### ").or_else(|| trimmed.strip_prefix("## ")).or_else(|| trimmed.strip_prefix("# ")) {
            lines.push(Line::from(Span::styled(rest.to_string(), Style::new().fg(TEXT).bold())));
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let indent = raw.len().saturating_sub(trimmed.len());
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled("• ", Style::new().fg(ACCENT)),
                soft(rest.to_string()),
            ]));
        } else {
            lines.push(Line::from(soft(raw.to_string())));
        }
    }
    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2)).max(10.min(area.width));
    let h = h.min(area.height.saturating_sub(2)).max(6.min(area.height));
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

/// Dims the entire background behind an open modal so the elevated dialog stands out clearly.
fn apply_scrim(f: &mut Frame, area: Rect) {
    let buf = f.buffer_mut();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let cell = &mut buf[(x, y)];
            cell.set_bg(BG_SCRIM);
            if graphics::Graphics::image_cell(cell.symbol()).is_some() {
                cell.set_symbol(" ");
            }
            cell.set_fg(Color::Rgb(47, 66, 78));
            cell.modifier.remove(Modifier::BOLD);
        }
    }
}

fn dialog(title: &str, color: Color) -> Block<'static> {
    Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(BORDER_FOCUS).bg(BG_ELEVATED))
        .style(Style::new().bg(BG_ELEVATED))
        .title(Line::from(vec![
            Span::styled(" ≋ ", Style::new().fg(BG_BASE).bg(color).bold()),
            Span::raw(" "),
            Span::styled(format!("{title} "), Style::new().fg(TEXT).bg(BG_ELEVATED).bold()),
        ]))
        .padding(Padding::new(3, 3, 1, 1))
}

/// Styles and pre-wraps captured agent screen lines inside the Question modal so tinted diff
/// backgrounds stay crisp and full-width even when a long line wraps.
fn style_screen_lines(screen: &str, w: usize) -> Vec<Line<'static>> {
    let w = w.max(1);
    let mut out = Vec::new();
    for line in screen.lines() {
        let trimmed = line.trim_start();
        let (fg, bg, bold) = if trimmed.starts_with('+') && !trimmed.starts_with("+++") {
            (GREEN, GREEN_BG, false)
        } else if trimmed.starts_with('-') && !trimmed.starts_with("---") {
            (RED, RED_BG, false)
        } else if trimmed.starts_with('⏺') || trimmed.starts_with('●') {
            (CYAN, BG_BASE, true)
        } else if trimmed.ends_with('?') {
            (TEXT, BG_BASE, true)
        } else {
            (TEXT_SOFT, BG_BASE, false)
        };
        let style = if bold { Style::new().fg(fg).bg(bg).bold() } else { Style::new().fg(fg).bg(bg) };
        let lead_len = line.len() - trimmed.len();
        let lead = &line[..lead_len];
        let wrapped = wrap(trimmed, w.saturating_sub(lead.width().min(w / 2)).max(1));
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            let prefix = if idx == 0 { lead.to_string() } else { " ".repeat(lead.width().min(w / 2)) };
            out.push(pad_line(vec![Span::styled(format!("{prefix}{chunk}"), style)], w, bg));
        }
    }
    out
}

fn modal_footer(items: &[(&str, &str)], w: usize) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (k, what)) in items.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ", Style::new().bg(BG_ELEVATED)));
        }
        spans.push(if i == 0 { pill(k, BG_BASE, ACCENT) } else { keycap(k) });
        spans.push(soft(format!(" {what}")));
    }
    pad_line(spans, w, BG_ELEVATED)
}

fn modal(f: &mut Frame, m: &mut Modal, area: Rect) {
    apply_scrim(f, area);

    match m {
        Modal::Help { scroll } => {
            let two_col = area.width >= 116 && area.height >= 23;
            let (mw, mh) = if two_col { (116, 21) } else { (74, 38) };
            let r = centered(area, mw, mh);
            f.render_widget(Clear, r);
            let blk = dialog("Keyboard shortcuts", ACCENT);
            let inner = blk.inner(r);
            f.render_widget(blk, r);

            let [content, foot] = Layout::vertical([Constraint::Min(3), Constraint::Length(2)]).areas(inner);

            let left_rows: &[(&str, &str)] = &[
                ("NAVIGATION", ""),
                ("1 2 3 / tab", "Changes, Agents, Issues"),
                ("i", "jump to Needs you in Changes"),
                ("j k ↑ ↓", "move selection"),
                ("space / esc", "toggle detail / back"),
                ("n", "new change"),
                ("R", "refresh Rex and GitHub"),
                ("q", "quit"),
                ("", ""),
                ("AGENTS", ""),
                ("g · a · m", "go to agent, answer, message"),
                ("c · t · o", "preview CI or threads, open PR"),
                ("", ""),
                ("ISSUES", ""),
                ("↵ · o", "draft from issue, open issue"),
            ];
            let right_rows: &[(&str, &str)] = &[
                ("CHANGES", ""),
                ("d · e · X", "start build, edit brief, discard"),
                ("f", "decide findings"),
                ("s", "send to builder"),
                ("r", "start review pass · posts to GitHub"),
                ("g", "go to asking agent or builder"),
                ("G", "go to reviewer"),
                ("a · c", "answer, preview message to fix CI"),
                ("o", "open PR or source, never merge"),
                ("x", "clean up panes and worktree"),
                ("", ""),
                ("FINDINGS", ""),
                ("y · n · u", "fix, drop with reason, undo"),
                ("o", "open thread"),
                ("s · esc", "send to builder, back"),
            ];

            let build_rows = |rows: &[(&str, &str)], w: usize| -> Vec<Line<'static>> {
                rows.iter()
                    .map(|(k, v)| {
                        if k.is_empty() && v.is_empty() {
                            Line::raw("")
                        } else if v.is_empty() {
                            section_heading(k, None, w, BG_ELEVATED)
                        } else {
                            let kw = 13usize;
                            let pad_k = kw.saturating_sub(k.width() + 2);
                            Line::from(vec![
                                keycap(k),
                                Span::styled(" ".repeat(pad_k + 1), Style::new().bg(BG_ELEVATED)),
                                Span::styled(trunc(v, w.saturating_sub(kw + 2)), Style::new().fg(TEXT_SOFT).bg(BG_ELEVATED)),
                            ])
                        }
                    })
                    .collect()
            };

            if two_col {
                *scroll = 0;
                let [c1, _g, c2] = Layout::horizontal([Constraint::Percentage(49), Constraint::Length(2), Constraint::Percentage(49)]).areas(content);
                f.render_widget(Paragraph::new(build_rows(left_rows, c1.width as usize)), c1);
                f.render_widget(Paragraph::new(build_rows(right_rows, c2.width as usize)), c2);
            } else {
                let mut all = left_rows.to_vec();
                all.push(("", ""));
                all.extend_from_slice(right_rows);
                *scroll = (*scroll).min((all.len() as u16).saturating_sub(content.height));
                f.render_widget(Paragraph::new(build_rows(&all, content.width as usize)).scroll((*scroll, 0)), content);
            }

            let fw = foot.width as usize;
            let flines = vec![
                Line::from(Span::styled("─".repeat(fw), Style::new().fg(BORDER).bg(BG_ELEVATED))),
                modal_footer(if two_col { &[("esc / ?", "close")] } else { &[("↑ ↓", "scroll"), ("esc / ?", "close")] }, fw),
            ];
            f.render_widget(Paragraph::new(flines), foot);
        }
        Modal::Confirm { text, then } => {
            let width = area.width.saturating_sub(8).clamp(1, 72);
            let lines_count: usize = text.lines().flat_map(|l| wrap(l, width as usize))
                .map(|s| s.width().max(1).div_ceil(width as usize)).sum();
            let r = centered(area, width + 6, (lines_count + 6).min(area.height as usize) as u16);
            f.render_widget(Clear, r);
            let (title, yes, no) = match then {
                crate::app::Confirm::Dispatch(_) => ("Start change", "start", "keep draft"),
                crate::app::Confirm::CloseOut(_) => ("Clean up change", "clean up", "cancel"),
                crate::app::Confirm::Discard(_) => ("Discard draft", "discard", "cancel"),
            };
            let blk = dialog(title, AMBER);
            let inner = blk.inner(r);
            f.render_widget(blk, r);
            let [body, foot] = Layout::vertical([Constraint::Min(2), Constraint::Length(2)]).areas(inner);
            let lines: Vec<Line> = text.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::new().fg(TEXT).bg(BG_ELEVATED)))).collect();
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            let fw = foot.width as usize;
            let flines = vec![
                Line::from(Span::styled("─".repeat(fw), Style::new().fg(BORDER).bg(BG_ELEVATED))),
                modal_footer(&[("y / ↵", yes), ("n / esc", no)], fw),
            ];
            f.render_widget(Paragraph::new(flines), foot);
        }
        Modal::Input { title, text, then } => {
            let drop = matches!(then, crate::app::After::Drop { .. });
            let r = centered(area, 74, if drop { 12 } else { 10 });
            f.render_widget(Clear, r);
            let blk = dialog(title, ACCENT);
            let inner = blk.inner(r);
            f.render_widget(blk, r);
            let [hint, input_box, _gap, foot] = Layout::vertical([
                Constraint::Length(if drop { 2 } else { 0 }), Constraint::Min(3), Constraint::Length(1), Constraint::Length(2),
            ]).areas(inner);
            if drop {
                f.render_widget(Paragraph::new(soft("The builder will reply with your reason and resolve the thread."))
                    .wrap(Wrap { trim: true }), hint);
            }
            let iw = input_box.width as usize;
            let mut ilines: Vec<Line<'static>> = Vec::new();
            let raw_lines: Vec<&str> = if text.is_empty() { vec![""] } else { text.split('\n').collect() };
            let last_idx = raw_lines.len().saturating_sub(1);
            for (idx, l) in raw_lines.iter().enumerate() {
                let mut sp = vec![Span::styled(" ", Style::new().bg(BG_BASE)), Span::styled((*l).to_string(), Style::new().fg(TEXT).bg(BG_BASE))];
                if idx == last_idx {
                    sp.push(Span::styled("▏", Style::new().fg(ACCENT).bg(BG_BASE).bold()));
                }
                ilines.push(pad_line(sp, iw, BG_BASE));
            }
            while ilines.len() < input_box.height as usize {
                ilines.push(pad_line(vec![], iw, BG_BASE));
            }
            f.render_widget(Paragraph::new(ilines).style(Style::new().bg(BG_BASE)), input_box);
            let fw = foot.width as usize;
            let flines = vec![
                Line::from(Span::styled("─".repeat(fw), Style::new().fg(BORDER).bg(BG_ELEVATED))),
                if drop && text.trim().is_empty() {
                    Line::from(vec![Span::styled("Reason required   ", Style::new().fg(AMBER)), keycap("esc"), soft(" cancel")])
                } else {
                    modal_footer(&[("↵", if drop { "save reason" } else { "send" }), ("alt-↵", "new line"), ("esc", "cancel")], fw)
                },
            ];
            f.render_widget(Paragraph::new(flines), foot);
        }
        Modal::Question { name, screen, options, sel, .. } => {
            let max_w = 92u16.min(area.width.saturating_sub(2));
            let inner_w = max_w.saturating_sub(6).max(1) as usize;
            let wrapped: usize = screen.lines().map(|l| l.width().max(1).div_ceil(inner_w)).sum();
            let want = (wrapped + options.len() + 10) as u16;
            let r = centered(area, max_w, want.min(area.height.saturating_sub(2)));
            f.render_widget(Clear, r);
            let blk = dialog(&format!("Answer {name}"), AMBER);
            let inner = blk.inner(r);
            f.render_widget(blk, r);

            let oh = (options.len().max(1) as u16) + 4;
            let [top, bottom] = Layout::vertical([Constraint::Min(3), Constraint::Length(oh)]).areas(inner);
            let tw = top.width as usize;

            // Recessed terminal snippet box with pre-wrapped diff syntax highlighting
            let mut screen_lines = style_screen_lines(screen, tw);
            let total_screen = screen_lines.len() as u16;
            while screen_lines.len() < top.height as usize {
                screen_lines.push(pad_line(vec![], tw, BG_BASE));
            }
            let skip = total_screen.saturating_sub(top.height);
            f.render_widget(Paragraph::new(screen_lines).style(Style::new().bg(BG_BASE)).scroll((skip, 0)), top);

            let bw = bottom.width as usize;
            let mut lines = vec![Line::raw("")];
            if options.is_empty() {
                lines.push(Line::from(dim("No numbered choices. Press m to message or g to go to the agent.")));
            }
            for (i, o) in options.iter().enumerate() {
                let on = i == *sel;
                let bg = if on { BG_SELECTED } else { BG_ELEVATED };
                lines.push(pad_line(
                    vec![
                        Span::styled(if on { "▎ " } else { "  " }, Style::new().fg(AMBER).bg(bg).bold()),
                        Span::styled(
                            format!(" {} ", o.n),
                            if on { Style::new().fg(AMBER).bg(AMBER_BG).bold() } else { Style::new().fg(DIM).bg(KEY_BG) },
                        ),
                        Span::styled(" ", Style::new().bg(bg)),
                        Span::styled(
                            trunc(&o.label, bw.saturating_sub(7)),
                            if on { Style::new().fg(TEXT).bg(bg).bold() } else { Style::new().fg(TEXT_SOFT).bg(bg) },
                        ),
                    ],
                    bw,
                    bg,
                ));
            }
            lines.push(Line::from(Span::styled("─".repeat(bw), Style::new().fg(BORDER).bg(BG_ELEVATED))));
            let keys = [("1-9 / ↵", "answer"), ("m", "message"), ("g", "go to agent"), ("esc", "close")];
            lines.push(modal_footer(&keys[usize::from(options.is_empty())..], bw));
            f.render_widget(Paragraph::new(lines), bottom);
        }
        Modal::Preview(crate::app::Preview { title, text, targets, sel, scroll, edited }) => {
            let max_w = 96u16.min(area.width.saturating_sub(2));
            let inner_w = max_w.saturating_sub(6).max(1) as usize;
            let wrapped: usize = text.lines().map(|l| l.width().max(1).div_ceil(inner_w)).sum();
            let want = (wrapped + targets.len().max(1) + 10) as u16;
            let r = centered(area, max_w, want.max(14));
            f.render_widget(Clear, r);
            let blk = dialog(title, ACCENT);
            let inner = blk.inner(r);
            f.render_widget(blk, r);
            let th = (targets.len() as u16 + 4).min((inner.height / 2).max(5));
            let [top, bottom] = Layout::vertical([Constraint::Min(3), Constraint::Length(th)]).areas(inner);
            let tw = top.width as usize;
            let mut preview_lines: Vec<Line<'static>> = text
                .lines()
                .map(|l| {
                    let trimmed = l.trim_start();
                    let fg = if trimmed.starts_with("FAIL ") { RED } else if trimmed.starts_with("- ") { TEXT } else { TEXT_SOFT };
                    pad_line(vec![Span::styled(format!(" {l}"), Style::new().fg(fg).bg(BG_BASE))], tw, BG_BASE)
                })
                .collect();
            while preview_lines.len() < top.height as usize {
                preview_lines.push(pad_line(vec![], tw, BG_BASE));
            }
            f.render_widget(Paragraph::new(preview_lines).style(Style::new().bg(BG_BASE)).wrap(Wrap { trim: false }).scroll((*scroll, 0)), top);

            let bw = bottom.width as usize;
            let capacity = bottom.height.saturating_sub(4) as usize;
            let start = (*sel + 1).saturating_sub(capacity);
            let heading = if targets.len() > 1 {
                format!("Send to · {} of {}", *sel + 1, targets.len())
            } else {
                "Send to".into()
            };
            let hints = match (targets.len() > 1, wrapped > top.height as usize || *scroll > 0) {
                (true, true) => Some(dim("↑↓ choose · space scroll")),
                (true, false) => Some(dim("↑↓ choose")),
                (false, true) => Some(dim("space scroll")),
                (false, false) => None,
            };
            let mut lines = vec![Line::raw(""), section_heading(&heading, hints, bw, BG_ELEVATED)];
            for (i, (_, name, note)) in targets.iter().enumerate().skip(start).take(capacity) {
                let on = i == *sel;
                let bg = if on { BG_SELECTED } else { BG_ELEVATED };
                lines.push(pad_line(
                    vec![
                        Span::styled(if on { "▎ " } else { "  " }, Style::new().fg(ACCENT).bg(bg)),
                        Span::styled(name.clone(), if on { Style::new().fg(TEXT).bg(bg).bold() } else { Style::new().fg(TEXT_SOFT).bg(bg) }),
                        Span::styled(format!("  {note}"), Style::new().fg(DIM).bg(bg)),
                    ],
                    bw,
                    bg,
                ));
            }
            lines.push(Line::from(Span::styled("─".repeat(bw), Style::new().fg(BORDER).bg(BG_ELEVATED))));
            let (block, name, _) = &targets[*sel];
            let edit = if *edited { "edit again" } else { "edit first" };
            let cancel = ("esc", "cancel");
            let actions = if block.is_empty() {
                modal_footer(&[("↑↓", "pick a recipient"), cancel], bw)
            } else if text.trim().is_empty() {
                modal_footer(&[("e", "edit empty message"), cancel], bw)
            } else {
                let fixed = modal_footer(&[("↵", "send to "), ("e", edit), cancel], 0).width();
                let send = format!("send to {}", trunc(name, bw.saturating_sub(fixed)));
                modal_footer(&[("↵", &send), ("e", edit), cancel], bw)
            };
            lines.push(actions);
            f.render_widget(Paragraph::new(lines), bottom);
        }
        Modal::Form(_) => unreachable!("the brief editor occupies the whole screen"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Card, Group, Pane};
    use crate::engine::{SessionView, View};
    use crate::github::Pr;
    use crate::mission::{Judged, Mission, Next, Role, Status};
    use crate::rounds::{Comment, Thread};
    use crossterm::event::{KeyCode, KeyEvent};
    use ratatui::{Terminal, backend::TestBackend};

    fn screen(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    fn demo() -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        let pr = Pr { url: "https://github.com/acme/billing-api/pull/467".into(), number: 467, repo: "acme/billing-api".into(), title: "Retry webhook deliveries with backoff".into(), state: "OPEN".into(), checks: Some("SUCCESS".into()), open_threads: 2, ..Default::default() };
        let thread = |id: &str, path: &str, body: &str| Thread { id: id.into(), path: Some(path.into()), line: Some(42), comments: vec![Comment { author: "octo-reviewer".into(), body: body.into(), url: None }], ..Default::default() };
        let threads = vec![thread("a", "src/retry.rs", "major: the backoff never caps, so a dead endpoint retries forever"), thread("b", "src/lib.rs", "minor: rename `go` to `deliver`")];
        let mut m = Mission { id: "retry".into(), title: "Retry webhook deliveries".into(), repo: "acme/billing-api".into(), branch: "467-retry-webhooks".into(), base: "main".into(), worktree: "~/.worktrees/billing-api/467-retry-webhooks".into(), brief: "~/.config/rex/orchestrator/briefs/retry.md".into(), dispatched: true, round: 1, implementer: Role { agent: "claude:opus".into(), block: Some("b1".into()) }, reviewer: Role { agent: "codex:gpt-6.2-sol".into(), block: Some("b2".into()) }, pr: Some(pr.url.clone()), ..Default::default() };
        m.verdicts.insert("b".into(), Judged { verdict: crate::rounds::Verdict::Drop, note: "the name matches the public API".into(), sent: None });
        let mv = MissionView { m, status: Status { stage: Stage::Verdicts, needs: Some("1 finding needs a decision".into()), next: Next::Nothing }, pr: Some(pr.clone()), threads, implementer: Some("idle".into()), reviewer: Some("done".into()) };
        let agent = Pane { block: "b1".into(), status: Some("blocked".into()), app: Some("claude-code".into()), msg: Some("Allow edit to src/retry.rs?".into()), name: "Retry webhook deliveries".into(), ..Default::default() };
        let group = Group { id: "b1".into(), agent: Some(agent), name: "Retry webhook deliveries".into(), app: Some("claude-code".into()), ended: false, cards: vec![Card { pr, column: Column::Review, reason: None, fixer: None }] };
        app.view = View { missions: vec![mv], sessions: vec![SessionView { id: "s".into(), short: "a1b2c3".into(), label: "billing".into(), groups: vec![group], older: 0 }], connected: true, ..Default::default() };
        let seen = [(format!("findings:{}", app.view.missions[0].m.pr.as_ref().unwrap()), now_ms() - 60_000)].into();
        app.view.inbox = crate::board::inbox::queue(&app.view.sessions, &app.view.missions, &seen, now_ms());
        app
    }

    #[test]
    fn decision_follows_the_change_and_open_thread_through_reordering() {
        use crate::engine::Cmd;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = demo().view;
        app.on_key(KeyEvent::from(KeyCode::Char('f')));
        let mut next = app.view.clone();
        let mut new = next.missions[0].clone();
        new.m.id = "billing".into();
        new.m.pr = Some("https://github.com/acme/billing-api/pull/466".into());
        new.pr.as_mut().unwrap().url = new.m.pr.clone().unwrap();
        next.missions.push(new);
        next.missions[0].threads.reverse();
        let mut seen = crate::board::inbox::waits(&next.inbox, &Default::default(), |_| false);
        seen.insert("findings:https://github.com/acme/billing-api/pull/466".into(), now_ms() - 120_000);
        next.inbox = crate::board::inbox::queue(&next.sessions, &next.missions, &seen, now_ms());
        app.update(next);
        assert_eq!(app.selected_index(), 1);
        app.on_key(KeyEvent::from(KeyCode::Char('y')));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Verdict { id, thread, verdict: Some(Verdict::Keep), .. })
            if id == "retry" && thread == "a"));
    }

    #[test]
    fn disappearing_decision_target_closes_the_reason_dialog_without_a_verdict() {
        for removed in [false, true] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(tx);
            app.view = demo().view;
            for c in ['f', 'n', 'x'] {
                app.on_key(KeyEvent::from(KeyCode::Char(c)));
            }
            let mut next = app.view.clone();
            if removed {
                next.missions[0].m.id = "billing".into();
            } else {
                next.missions[0].threads[0].resolved = true;
            }
            app.update(next);
            assert!(app.verdicts.is_none() && app.modal.is_none());
            assert!(screen(&mut app, 100, 30).contains(if removed { "Change no longer" } else { "Finding no longer" }));
            app.on_key(KeyEvent::from(KeyCode::Enter));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn refresh_keeps_the_selected_agent_pr_and_issue_across_tabs() {
        let mut app = demo();
        app.view = crate::demo::view();
        app.tab = Tab::Agents;
        let block = app.group().unwrap().id.clone();
        let mut next = app.view.clone();
        next.sessions.reverse();
        app.update(next);
        assert_eq!(app.group().unwrap().id, block);
        for c in ['j', 'j', '3', 'j'] {
            app.on_key(KeyEvent::from(KeyCode::Char(c)));
        }
        let mut next = app.view.clone();
        next.sessions.reverse();
        next.issues.reverse();
        app.update(next);
        let Some(Row::Issue(i)) = app.selected() else { panic!("expected an issue") };
        assert_eq!(app.view.issues[i].number, 1219);
        app.on_key(KeyEvent::from(KeyCode::Char('2')));
        let Some(Row::Card(s, g, c)) = app.selected() else { panic!("expected a PR") };
        assert_eq!(app.view.sessions[s].groups[g].cards[c].pr.number, 467);
    }

    #[test]
    fn edited_preview_keeps_the_recipient_and_waits_for_explicit_send() {
        use crate::app::Outside;
        use crate::engine::{Cmd, UiMsg};
        use KeyCode::{Char, Down, Enter, Esc};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();
        for (text, confirm) in [("Original", Esc), ("Revised", Enter)] {
            app.on_msg(UiMsg::Preview {
                title: "Review threads".into(),
                text: "Original".into(),
                url: "https://github.com/acme/billing-api/pull/467".into(),
            });
            for k in [Down, Char(' '), Char('e')] {
                app.on_key(KeyEvent::from(k));
            }
            let Some(Outside::Message(p)) = app.outside.take() else { panic!("expected editor") };
            app.edited_message(p, text.into());
            let frame = screen(&mut app, 100, 24);
            assert!(frame.contains(text) && frame.contains("send to Fix export rounding for invoices") && frame.contains("edit again"), "{frame}");
            assert!(rx.try_recv().is_err());
            app.on_key(KeyEvent::from(confirm));
            if confirm == Enter {
                assert!(matches!(rx.try_recv(), Ok(Cmd::Say { block, text }) if block == "export-rounding-impl" && text == "Revised"));
            }
            assert!(app.modal.is_none() && rx.try_recv().is_err());
        }
    }

    #[test]
    fn preview_scrolls_recipients_without_losing_the_send_keys() {
        let mut app = demo();
        app.modal = Some(Modal::Preview(crate::app::Preview {
            title: "CI failure".into(), text: "Test failed".into(),
            targets: (1..=20).map(|i| (i.to_string(), format!("octo {i}"), "builder".into())).collect(),
            sel: 0, scroll: 0, edited: false,
        }));
        for _ in 1..20 {
            app.on_key(KeyEvent::from(KeyCode::Down));
        }
        let frame = screen(&mut app, 80, 24);
        assert!(frame.contains("▎ octo 20") && frame.contains("send to octo 20") && frame.contains("cancel"), "{frame}");
        assert!(!frame.contains("octo 1  builder"));
    }

    #[test]
    fn drop_requires_a_reason_before_saving() {
        use crate::engine::Cmd;
        use KeyCode::{Char, Enter};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = demo().view;
        for k in [Char('f'), Char('n'), Enter, Char(' '), Enter] {
            app.on_key(KeyEvent::from(k));
        }
        let frame = screen(&mut app, 100, 30);
        assert!(frame.contains("reply with your reason") && frame.contains("resolve the thread") && frame.contains("required"), "{frame}");
        assert!(rx.try_recv().is_err());
        for c in "Already fixed".chars() {
            app.on_key(KeyEvent::from(Char(c)));
        }
        app.on_key(KeyEvent::from(Enter));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Verdict { thread, verdict: Some(Verdict::Drop), note, .. })
            if thread == "a" && note.trim() == "Already fixed"));
    }

    #[test]
    fn fix_and_saved_drop_skip_decided_findings_and_wrap() {
        use KeyCode::{Char, Enter, Up};
        let mut app = demo();
        let threads = &mut app.view.missions[0].threads;
        threads.push(Thread { id: "c".into(), ..Default::default() });
        threads.push(Thread { id: "d".into(), ..Default::default() });
        app.on_key(KeyEvent::from(Char('f')));
        let footer = screen(&mut app, 72, 24);
        let footer = footer.lines().last().unwrap();
        assert!(footer.contains("Findings") && footer.contains("n  drop") && footer.contains("esc"));
        app.on_key(KeyEvent::from(Char('y')));
        assert_eq!(app.verdicts, Some(2));
        app.view.missions[0].m.verdicts.insert("a".into(), Judged { verdict: Verdict::Keep, note: String::new(), sent: None });
        for key in [Char('j'), Char('n'), Char('x')] {
            app.on_key(KeyEvent::from(key));
        }
        assert_eq!(app.verdicts, Some(3));
        app.on_key(KeyEvent::from(Enter));
        assert_eq!(app.verdicts, Some(2));
        app.on_key(KeyEvent::from(Up));
        assert_eq!(app.verdicts, Some(1));
    }

    #[test]
    fn standalone_and_change_requests_share_badge_and_wait_columns() {
        use crate::board::inbox::{queue, waits};
        let mut app = demo();
        app.view = crate::demo::view();
        let v = &mut app.view;
        let seen = waits(&v.inbox, &Default::default(), |_| false);
        v.missions.retain(|m| !matches!(m.m.id.as_str(), "sso-timeout" | "export-rounding"));
        v.inbox = queue(&v.sessions, &v.missions, &seen, now_ms());
        for width in [72, 100, 150] {
            let frame = screen(&mut app, width, 40);
            let columns = |badge, wait| {
                let line = frame.lines().find(|l| l.contains(badge) && l.contains(wait)).unwrap();
                (line.split_once(badge).unwrap().0.width(), line.split_once(wait).unwrap().0.width())
            };
            let change = columns("Decide", "31m");
            assert_eq!(columns("Fix CI", "18m"), change);
            assert_eq!(columns("Answer", "6m"), change);
        }
    }

    #[test]
    fn standalone_requests_keep_waits_detail_and_keys_when_their_changes_disappear() {
        use crate::board::inbox::{queue, waits};
        use crate::engine::Cmd;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();
        let key = |c| KeyEvent::from(KeyCode::Char(c));
        app.on_key(key('j'));
        let mut next = app.view.clone();
        let seen = waits(&next.inbox, &Default::default(), |_| false);
        next.missions.clear();
        next.sessions.reverse();
        next.inbox = queue(&next.sessions, &[], &seen, now_ms());
        app.update(next);
        assert_eq!(app.selected(), Some(Row::Card(0, 0, 0)));
        for width in [60, 72, 140] {
            let text = screen(&mut app, width, 30);
            assert!(text.lines().any(|l| l.contains("Raise the SSO") && l.contains("18m") && l.contains("Fix CI")), "{text}");
            assert!(text.lines().any(|l| l.contains("Fix export") && l.contains("6m") && l.contains("Answer")));
            assert!(!text.contains("╰─") && !text.contains("Top: review"));
        }
        app.on_key(key(' '));
        assert!(screen(&mut app, 72, 24).contains("acme/web#1204"));
        app.on_key(key('c'));
        assert!(matches!(rx.try_recv(), Ok(Cmd::CiRound { url }) if url.ends_with("/web/pull/1204")));
        app.on_key(key('o'));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Open { url }) if url.ends_with("/web/pull/1204")));
        app.on_key(key('j'));
        assert!(screen(&mut app, 72, 24).contains("Allow edit to src/export/csv.rs?"));
        app.on_key(key('a'));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Question { block }) if block == "export-rounding-impl"));
        app.on_key(key('g'));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Focus { block }) if block == "export-rounding-impl"));
        app.on_key(key('s'));
        assert!(app.modal.is_none() && rx.try_recv().is_err());
        app.on_key(key('m'));
        assert!(matches!(app.modal, Some(Modal::Input { then: crate::app::After::Say(_), .. })));
    }

    #[test]
    fn compact_changes_reclaim_the_track_for_the_title_and_action() {
        let mut app = demo();
        app.view = crate::demo::view();
        let frame = screen(&mut app, 72, 24);
        assert!(frame.contains("Close the books per tenant timezone") && frame.contains("Merge on GitHub"));
        assert!(!frame.contains("CIReady") && !frame.contains("Top: review") && !frame.contains("↻"));
        app.on_key(KeyEvent::from(KeyCode::Char('2')));
        let agents = screen(&mut app, 140, 40);
        assert!(!agents.contains("blocked") && agents.contains("Answer") && agents.contains("Decide") && agents.contains("Fix CI"));
    }

    #[test]
    fn message_key_also_works_for_a_question_without_numbered_choices() {
        let mut app = demo();
        app.on_msg(crate::engine::UiMsg::Question {
            block: "b1".into(), name: "octo".into(), screen: "Which branch?".into(), options: vec![],
        });
        app.on_key(KeyEvent::from(KeyCode::Char('s')));
        let frame = screen(&mut app, 72, 24);
        assert!(frame.contains("Press m to message") && !frame.contains("1-9 /"));
        app.on_key(KeyEvent::from(KeyCode::Char('m')));
        assert!(matches!(app.modal, Some(Modal::Input { then: crate::app::After::Say(block), .. }) if block == "b1"));
    }

    #[test]
    fn help_scrolls_to_the_last_key_and_only_esc_or_question_mark_closes_it() {
        use KeyCode::{Char, End, Enter, Esc, Up};
        let mut app = demo();
        for close in [Esc, Char('?')] {
            app.on_key(KeyEvent::from(Char('?')));
            let top = screen(&mut app, 72, 24);
            assert!(top.contains("NAVIGATION") && top.contains("scroll") && !top.contains("open thread"));
            for key in [Char('q'), Char('n'), Enter, End] {
                app.on_key(KeyEvent::from(key));
            }
            let end = screen(&mut app, 72, 24);
            assert!(end.contains("FINDINGS") && end.contains("send to builder, back") && end.contains("drop with reason"), "{end}");
            app.on_key(KeyEvent::from(Up));
            assert!(!screen(&mut app, 72, 24).contains("send to builder, back"));
            app.on_key(KeyEvent::from(close));
            assert!(app.modal.is_none() && !app.quit);
        }
    }

    #[test]
    fn notices_keep_draft_start_back_and_help_visible_and_cleanup_explains_open_pr() {
        let mut app = demo();
        app.view = crate::demo::view();
        app.on_key(KeyEvent::from(KeyCode::Char('x')));
        let confirm = screen(&mut app, 100, 30);
        assert!(confirm.contains("Clean up") && confirm.contains("The PR stays open"));
        app.on_key(KeyEvent::from(KeyCode::Esc));
        app.edited_brief("dark-mode-charts");
        app.on_key(KeyEvent::from(KeyCode::Esc));
        app.on_key(KeyEvent::from(KeyCode::Char(' ')));
        let frame = screen(&mut app, 72, 24);
        assert!(frame.contains("Draft saved"));
        let footer = frame.lines().last().unwrap();
        assert!(footer.contains("d  start build") && footer.contains("esc") && footer.contains("?  help"), "{footer}");
        app.view.issues.clear();
        app.on_key(KeyEvent::from(KeyCode::Char('3')));
        let issues = screen(&mut app, 120, 30);
        assert!(issues.matches("n  new change").count() >= 2 && !issues.contains("start a change"), "{issues}");
    }

    #[test]
    fn draft_keeps_issue_and_edits_through_invalid_repo_and_missing_clone() {
        use crate::app::{F_IMPL, F_REPO, F_SOURCE};
        use crate::engine::{Cmd, UiMsg};
        use crossterm::event::KeyModifiers;
        use KeyCode::{BackTab, Char, Enter, Tab};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();
        app.tab = crate::app::Tab::Triage;
        let issue = app.view.issues[0].clone();
        let ctrl = |c| KeyEvent::new(Char(c), KeyModifiers::CONTROL);
        for key in [Enter, BackTab, BackTab, Char('b'), Tab] {
            app.on_key(KeyEvent::from(key));
        }
        assert!(matches!(&app.modal, Some(Modal::Form(f)) if f.at == F_SOURCE));
        app.on_key(KeyEvent::from(Tab));
        assert!(matches!(&app.modal, Some(Modal::Form(f)) if f.at == F_IMPL));
        for _ in 0..3 { app.on_key(KeyEvent::from(BackTab)); }
        app.on_key(ctrl('u'));
        app.on_key(KeyEvent::from(Char('/')));
        app.on_key(ctrl('s'));
        assert!(rx.try_recv().is_err());
        assert!(screen(&mut app, 72, 24).contains("Name the repo as owner/name"));
        app.on_key(ctrl('u'));
        for c in issue.repo.chars() { app.on_key(KeyEvent::from(Char(c))); }
        for _ in 0..2 {
            app.on_key(ctrl('s'));
            app.on_key(ctrl('s'));
            let Ok(Cmd::NewMission(d)) = rx.try_recv() else { panic!("missing draft") };
            assert_eq!((&d.title, &d.body, &d.repo), (&issue.title, &issue.body, &issue.repo));
            assert_eq!(d.source.as_ref(), Some(&issue.url));
            assert_eq!(d.branch, "b");
            assert!(rx.try_recv().is_err());
            app.on_msg(UiMsg::DraftError("No clone of acme/billing-api".into()));
            assert!(matches!(&app.modal, Some(Modal::Form(f)) if f.at == F_REPO && !f.saving));
            let page = screen(&mut app, 100, 30);
            let mut lines = page.lines().skip_while(|l| !l.contains("Repo"));
            assert!(lines.next().unwrap().contains("acme/billing-api"));
            assert!(lines.next().unwrap().contains("No clone"));
            let narrow = screen(&mut app, 64, 24);
            for end in ["auto", "No agent starts yet.", "in a new window.", "Pass limit: 4.", "cancel"] {
                assert!(narrow.lines().any(|l| l.ends_with(end)), "{narrow}");
            }
        }
    }

    #[test]
    fn shortcut_and_badge_jump_from_each_view_to_the_oldest_request() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut app = demo();
        app.view = crate::demo::view();
        for tab in ['1', '2', '3'] {
            for key in [tab, 'j', ' '] {
                app.on_key(KeyEvent::from(KeyCode::Char(key)));
            }
            app.on_key(KeyEvent::from(KeyCode::Char('i')));
            assert_eq!(app.tab, Tab::Missions);
            assert!(!app.detail);
            assert_eq!(app.mission().unwrap().m.id, "retry-webhooks");
            let text = screen(&mut app, 100, 30);
            let header = text.lines().nth(2).unwrap();
            assert!(header.contains("NEEDS YOU") && header.contains("Ready"));
            for label in ["◆ 4 need you", "Decide   31m", "Fix CI   18m", "Answer   6m", "Merge   2m", "billing", "web"] {
                assert!(text.contains(label), "missing {label}:\n{text}");
            }
            app.on_key(KeyEvent::from(KeyCode::Char('f')));
            assert!(screen(&mut app, 100, 30).contains("Fix or drop"));
            app.on_key(KeyEvent::from(KeyCode::Esc));
            assert!(!app.detail && app.selected_index() == 0);
        }
        for width in [72, 100, 140] {
            app.on_key(KeyEvent::from(KeyCode::Char('2')));
            let text = screen(&mut app, width, 30);
            let x = text.lines().next().unwrap().split_once("◆ 4").unwrap().0.width() as u16;
            let click = |column, row| MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left), column, row, modifiers: crossterm::event::KeyModifiers::NONE,
            };
            assert!(!app.on_mouse(click(x, 1)) && !app.on_mouse(click(width - 1, 0)));
            assert!(app.on_mouse(click(x, 0)));
            assert_eq!(app.tab, Tab::Missions);
            assert_eq!(app.selected_index(), 0);
        }
    }

    #[test]
    fn go_and_answer_use_the_asking_reviewer_and_selection_survives_regrouping() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        let mut v = crate::demo::view();
        let index = v.missions.iter().position(|m| m.m.id == "usage-alerts").unwrap();
        let block = v.missions[index].m.reviewer.block.clone().unwrap();
        let key = |c| KeyEvent::from(KeyCode::Char(c));
        app.view = v.clone();
        app.on_key(key('i'));
        v.missions[index].reviewer = Some("blocked".into());
        v.missions[index].status.needs = Some("Answer reviewer".into());
        v.inbox = crate::board::inbox::queue(&v.sessions, &v.missions, &Default::default(), now_ms());
        app.update(v);
        assert_eq!(app.mission().unwrap().m.id, "retry-webhooks");
        app.on_key(KeyEvent::from(KeyCode::Home));
        let pos = app.view.inbox.iter().position(|i| i.key == format!("ask:{block}")).unwrap();
        for _ in 0..pos {
            app.on_key(key('j'));
        }
        app.on_key(key('a'));
        app.on_key(key('g'));
        assert!(matches!(rx.try_recv(), Ok(crate::engine::Cmd::Question { block: b }) if b == block));
        assert!(matches!(rx.try_recv(), Ok(crate::engine::Cmd::Focus { block: b }) if b == block));
        app.update(crate::demo::view());
        assert_eq!(app.mission().unwrap().m.id, "usage-alerts");
        assert!(app.selected_index() >= app.view.needs_count());
    }

    #[test]
    fn unicode_map_keeps_independent_checks_passes_and_stage_labels_at_100x30() {
        let mut app = demo();
        app.view = crate::demo::view();
        let map = screen(&mut app, 100, 30);
        assert!(map.contains("Top: review") && map.contains("Loop: one pass") && map.contains("Beads: findings") && map.contains("Bottom: CI"));
        let mut lines = map.lines().skip_while(|l| !l.contains("Retry webhook deliveries"));
        let review = lines.next().unwrap();
        assert!(review.contains('↻') && review.contains("✓×?"));
        let checks = lines.next().unwrap();
        assert!(checks.contains('╰') && !checks.contains(['×', '?']));
        assert!(map.contains("CI ✓") && map.contains("CI ✗") && map.contains("CI …"));
        let mut sso = map.lines().skip_while(|l| !l.contains("SSO login"));
        assert!(sso.next().unwrap().contains("Fix CI"));
        assert!(sso.next().unwrap().contains("CI failed · web"));
        assert!(map.lines().any(|l| l.matches('↻').count() == 2 && l.contains("pass 2")));
        assert!(map.contains("1 fix · 1 drop · 1 pending"));
        app.on_key(KeyEvent::from(KeyCode::Char(' ')));
        let expanded = screen(&mut app, 100, 30);
        assert!(expanded.contains("4 events") && !expanded.contains("DRAFTS"));
        app.on_key(KeyEvent::from(KeyCode::Esc));
        assert!(screen(&mut app, 100, 30).contains("DRAFTS"));

        app.view.missions = vec![app.mission().unwrap().clone(); 18];
        app.view.sessions.clear();
        for (i, m) in app.view.missions.iter_mut().enumerate() {
            m.m.id = format!("billing-{i}");
            m.m.pr = Some(format!("https://github.com/acme/billing-api/pull/{}", 100 + i));
        }
        app.view.missions[17].m.title = "Last visible change".into();
        app.view.inbox = crate::board::inbox::queue(&[], &app.view.missions, &Default::default(), now_ms());
        app.on_key(KeyEvent::from(KeyCode::End));
        let scrolled = screen(&mut app, 100, 30);
        assert!(scrolled.lines().any(|l| l.contains("NEEDS YOU") && l.contains("Build") && l.contains("Ready")));
        assert!(scrolled.lines().any(|l| l.contains("Last visible change") && l.contains("Decide")));
    }

    #[test]
    fn draft_keeps_the_issue_clear_of_the_pair_and_the_shortcut_in_the_footer() {
        for (w, h) in [(140, 40), (100, 30)] {
            let mut app = demo();
            app.view = crate::demo::view();
            app.view.issues[0].body = "Long issue text\n".repeat(60);
            app.on_key(KeyEvent::from(KeyCode::Char('3')));
            app.on_key(KeyEvent::from(KeyCode::Enter));
            let draft = screen(&mut app, w, h);
            let lines: Vec<_> = draft.lines().collect();
            let last_issue = lines.iter().rposition(|l| l.contains("Long issue text")).unwrap();
            let pair = lines.iter().position(|l| l.contains("Builder") && l.contains("Reviewer")).unwrap();
            assert!(pair > last_issue + 1 && lines[pair - 1].trim().is_empty());
            assert!(lines.iter().any(|l| l.contains("Brief") && l.contains("Build") && l.contains("Review") && l.contains("CI") && l.contains("Ready")));
            assert_eq!(draft.matches("↻").count(), app.view.settings.max_rounds as usize);
            assert_eq!(draft.matches("ctrl-s").count(), 1);
            assert!(draft.trim_end().lines().last().unwrap().contains("ctrl-s") && !draft.contains("Branch follows"));
        }
    }

    #[test]
    fn issue_draft_explains_the_branch_pairing_and_start_boundary() {
        let mut app = demo();
        app.view = crate::demo::view();
        app.view.settings.auto_review = false;
        let issue = &app.view.issues[0];
        let branch = crate::mission::branch_for(&issue.title, Some(&issue.url));
        app.on_key(KeyEvent::from(KeyCode::Char('3')));
        app.on_key(KeyEvent::from(KeyCode::Enter));
        let draft = screen(&mut app, 100, 30);
        for label in ["acme/billing-api#481", "that day.", &branch, "Builder", "Reviewer", "different model family",
                      "No agent starts yet", "Press r to start a review"] {
            assert!(draft.contains(label), "{label} not visible:\n{draft}");
        }
        app.on_key(KeyEvent::from(KeyCode::Tab));
        app.on_key(KeyEvent::from(KeyCode::Left));
        let manual = screen(&mut app, 100, 30);
        assert!(manual.contains("manual") && manual.contains("Same model family"));
        for _ in 0..2 {
            app.on_key(KeyEvent::from(KeyCode::BackTab));
        }
        app.on_key(KeyEvent::new(KeyCode::Char('u'), crossterm::event::KeyModifiers::CONTROL));
        assert!(screen(&mut app, 100, 30).contains("Original issue #481"));
    }

    #[test]
    fn agent_grid_balances_each_session_and_keeps_its_history_in_the_heading() {
        let mut app = demo();
        app.view = crate::demo::view();
        app.on_key(KeyEvent::from(KeyCode::Char('2')));
        for (w, h) in [(100, 30), (140, 40)] {
            let wall = screen(&mut app, w, h);
            let lines: Vec<_> = wall.lines().collect();
            let right_col = |left: &str, right: &str| {
                let row = lines.iter().find(|l| l.contains(left) && l.contains(right)).unwrap();
                row.split_once(right).unwrap().0.width()
            };
            assert_eq!(right_col("Fix export", "Retry webhook"), right_col("Review: usage", "Usage alerts per plan"));
            assert!(lines.iter().any(|l| l.contains("BILLING") && l.contains("2 merged or closed earlier")));
            let web = lines.iter().position(|l| l.trim_start().starts_with("WEB ")).unwrap();
            assert!(lines[web - 1].is_empty());
            assert!(lines[web + 1].contains("copilot") && lines[web + 1].width() > w as usize - 5);
        }
        app.on_key(KeyEvent::from(KeyCode::End));
        let scrolled = screen(&mut app, 100, 18);
        assert!(scrolled.contains("WEB ") && scrolled.contains("└─ #1204"));
    }

    #[test]
    fn agent_tiles_scroll_prs_and_show_the_selected_title_in_detail() {
        let mut app = demo();
        let groups = &mut app.view.sessions[0].groups;
        let mut other = groups[0].clone();
        other.name = "Second agent".into();
        other.cards.clear();
        groups[0].cards = vec![groups[0].cards[0].clone(); 7];
        let last = &mut groups[0].cards[6].pr;
        last.number = 782;
        last.title = "Cap webhook retries at expiry".into();
        groups.push(other);
        app.on_key(KeyEvent::from(KeyCode::Char('2')));
        for _ in 0..7 {
            app.on_key(KeyEvent::from(KeyCode::Down));
        }
        let wall = screen(&mut app, 100, 30);
        assert!(wall.contains("PR 7 of 7"));
        assert!(wall.lines().any(|l| l.contains("Retry webhook deliveries") && l.contains("Second agent")));
        assert!(wall.lines().any(|l| l.contains("└─ #782")));
        assert!(wall.contains("acme/billing-api#782  Cap webhook retries at expiry"));
        app.on_key(KeyEvent::from(KeyCode::Down));
        assert_eq!(app.group().unwrap().name, "Second agent");
    }

    #[test]
    fn dialog_backdrop_hides_kitty_placements_until_dismissed() {
        let mut app = demo();
        app.graphics = Some(graphics::Graphics::for_demo());
        let map = screen(&mut app, 100, 30);
        assert!(map.contains('\u{10EEEE}'));
        app.on_key(KeyEvent::from(KeyCode::Char('?')));
        assert!(!screen(&mut app, 100, 30).contains('\u{10EEEE}'));
        app.on_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(screen(&mut app, 100, 30), map);
    }

    #[test]
    fn draws_the_wide_layout() {
        let mut app = demo();
        let s = screen(&mut app, 140, 36);
        if std::env::var("SHOW").is_ok() {
            println!("{s}");
        }
        assert!(s.contains("Weft") && s.contains("2 need you"));
        assert!(s.contains("Retry webhook deliveries") && s.contains("Decide"));
        assert!(s.contains("FINDINGS · 2") && s.contains("reason: the name matches the public API"));
        app.on_key(KeyEvent::from(KeyCode::Char('2')));
        let s = screen(&mut app, 140, 36);
        if std::env::var("SHOW").is_ok() {
            println!("{s}");
        }
        assert!(s.contains("Allow edit to src/retry.rs?") && s.contains("#467"));
    }

    #[test]
    fn draws_narrow_without_overflowing() {
        let mut app = demo();
        for w in [40, 60, 72, 80] {
            let s = screen(&mut app, w, 24);
            assert!(s.lines().all(|l| l.width() <= w as usize));
        }
        // Narrow header keeps the attention count and connection dot, and footer keeps `? help`.
        let s72 = screen(&mut app, 72, 24);
        let first = s72.lines().next().unwrap_or("");
        let last = s72.lines().last().unwrap_or("");
        assert!(first.contains("◆ 2") && first.contains("●"), "narrow header lost status: {first}");
        assert!(last.contains("? ") && last.contains("help"), "narrow footer clipped help: {last}");
    }

    #[test]
    fn modals_render_cleanly_at_wide_and_80x24() {
        for (w, h) in [(150, 40), (80, 24)] {
            for key in [KeyCode::Char('?'), KeyCode::Char('n'), KeyCode::Char('x')] {
                let mut app = demo();
                app.on_key(KeyEvent::from(key));
                let s = screen(&mut app, w, h);
                assert!(s.lines().all(|l| l.width() <= w as usize));
            }
        }
    }

    #[test]
    fn selection_does_not_shift_row_text() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();
        let s = screen(&mut app, 140, 36);
        let list_col = |needle: &str| {
            s.lines()
                .filter_map(|l| l.find(needle).map(|idx| l[..idx].width()))
                .min()
                .unwrap()
        };
        // Selected first mission and unselected second mission start at the exact same column in the list pane.
        let c1 = list_col("Retry webhook deliveries");
        let c2 = list_col("Fix export rounding for invoices");
        assert_eq!(c1, c2, "selected mission shifted horizontally ({c1} vs {c2})");
    }

    #[test]
    fn demo_statuses_follow_mission_status_and_place_blocked_in_needs_you() {
        let v = crate::demo::view();
        for mv in &v.missions {
            let expected = crate::mission::status(
                &mv.m,
                &crate::mission::Facts {
                    pr: mv.pr.as_ref(),
                    threads: &mv.threads,
                    implementer: mv.implementer.as_deref(),
                    reviewer: mv.reviewer.as_deref(),
                    auto_review: v.settings.auto_review,
                    max_rounds: v.settings.max_rounds,
                },
            );
            assert_eq!(mv.status, expected, "demo status diverged for {}", mv.m.id);
        }
        let export = v.missions.iter().find(|m| m.m.id == "export-rounding").unwrap();
        assert_eq!(export.implementer.as_deref(), Some("blocked"));
        assert!(export.status.needs.is_some(), "blocked mission must land under Needs you");

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = v;
        let rows = app.mission_rows();
        let in_flight_pos = rows.iter().position(|r| matches!(r, Row::Heading(h) if h.starts_with("In progress"))).unwrap();
        let export_pos = rows.iter().position(|r| matches!(r, Row::Mission(i) if app.view.missions[*i].m.id == "export-rounding")).unwrap();
        assert!(export_pos < in_flight_pos, "blocked export-rounding must appear under Needs you");
    }

    #[test]
    fn need_you_count_matches_the_needs_you_section_and_counts_each_thing_once() {
        let v = crate::demo::view();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = v.clone();
        let rows = app.mission_rows();
        let section = |name: &str| {
            rows.iter()
                .find_map(|r| match r {
                    Row::Heading(h) if h.starts_with(name) => h.rsplit(' ').next().and_then(|n| n.parse::<usize>().ok()),
                    _ => None,
                })
                .unwrap_or(0)
        };
        // The demo's blocked agent and failing PR both belong to missions already listed.
        assert_eq!(v.needs_count(), section("Needs you"));
        assert!(section("Drafts") >= 1, "a draft waits to be dispatched, it doesn't need you");
        let draft = v.missions.iter().position(|m| m.status.stage == crate::mission::Stage::Draft).unwrap();
        let mut more = v.clone();
        more.missions.remove(draft);
        let count = |v: &View| crate::board::inbox::queue(&v.sessions, &v.missions, &Default::default(), now_ms()).len();
        assert_eq!(count(&more), v.needs_count(), "drafts never count");
        let export = more.missions.iter().position(|m| m.m.id == "export-rounding").unwrap();
        more.missions.remove(export);
        assert_eq!(count(&more), v.needs_count(), "its blocked agent counts once it has no mission");
    }

    #[test]
    fn detail_shows_loop_stepper_without_duplicate_stage_or_round() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();
        let map = screen(&mut app, 150, 40);
        assert!(map.contains("Merged") && !map.contains(" Closed "));
        app.on_key(KeyEvent::from(KeyCode::Char(' ')));
        let s = screen(&mut app, 150, 40);
        let top_detail: String = s.lines().take(10).collect::<Vec<_>>().join("\n");
        assert_eq!(s.to_uppercase().matches("ACTIVITY").count(), 1);
        assert!(s.contains("TIMELINE") && s.contains("retry-webhooks.md") && !s.contains("/briefs/"));
        assert!(top_detail.contains("Decide pass 1 ↻"), "repeating loop stepper missing pass/loop marker:\n{top_detail}");
        assert_eq!(top_detail.matches("pass 1").count(), 1, "duplicate pass in detail header:\n{top_detail}");
        assert_eq!(top_detail.matches("Decide").count(), 1, "stage duplicated: {top_detail}");
    }

    #[test]
    fn footer_hints_follow_selection_and_form_marks_auto_reviewer() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = crate::demo::view();

        // First mission: Verdicts (1 finding pending, nobody asking) -> no `a answer`, no `s send round`.
        let k0: Vec<&str> = footer_keys(&app).into_iter().map(|(k, _)| k).collect();
        assert!(k0.contains(&"f") && !k0.contains(&"a") && !k0.contains(&"s"), "unexpected keys for Verdicts: {k0:?}");

        // Move to blocked mission (Fix export rounding) -> `a answer` appears, no `f verdicts` or `o PR`.
        while app.mission().is_some_and(|m| m.m.id != "export-rounding") {
            app.on_key(KeyEvent::from(KeyCode::Down));
        }
        let kb: Vec<&str> = footer_keys(&app).into_iter().map(|(k, _)| k).collect();
        assert!(kb.contains(&"a") && !kb.contains(&"f") && !kb.contains(&"o"), "unexpected keys for blocked mission: {kb:?}");

        // Move to Draft -> `d dispatch`, `X discard`, no `x close out`.
        while app.mission().is_some_and(|m| m.m.id != "dark-mode-charts") {
            app.on_key(KeyEvent::from(KeyCode::Down));
        }
        let kd: Vec<&str> = footer_keys(&app).into_iter().map(|(k, _)| k).collect();
        assert!(kd.contains(&"d") && kd.contains(&"X") && !kd.contains(&"x"), "unexpected keys for Draft: {kd:?}");

        // Move to Done (closed out) -> no `x close out`, no `a answer`.
        while app.mission().is_some_and(|m| m.m.id != "invoice-pdf") {
            app.on_key(KeyEvent::from(KeyCode::Down));
        }
        let kdone: Vec<&str> = footer_keys(&app).into_iter().map(|(k, _)| k).collect();
        assert!(!kdone.contains(&"x") && !kdone.contains(&"a") && kdone.contains(&"o"), "unexpected keys for Done: {kdone:?}");

        // Triage uses `R refresh`, never `reload`.
        app.on_key(KeyEvent::from(KeyCode::Char('3')));
        let kt = footer_keys(&app);
        assert!(kt.contains(&("R", "refresh")));

        // New mission form marks reviewer as auto-picked from another model family.
        app.on_key(KeyEvent::from(KeyCode::Enter));
        let form_screen = screen(&mut app, 150, 40);
        assert!(form_screen.contains("Auto-picked a different model family"), "missing auto reviewer marker:\n{form_screen}");
    }
}
