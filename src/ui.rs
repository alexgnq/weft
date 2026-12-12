//! Drawing. Pure functions of `App`: nothing here changes state.

use crate::app::{App, Modal, Row, TABS, Tab};
use crate::board::{Card, Column, waited};
use crate::engine::{MissionView, now_ms};
use crate::mission::Stage;
use crate::rounds::Verdict;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub const ACCENT: Color = Color::Rgb(130, 170, 255);
pub const AMBER: Color = Color::Rgb(255, 190, 100);
pub const CYAN: Color = Color::Rgb(110, 210, 230);
pub const GREEN: Color = Color::Rgb(150, 210, 120);
pub const RED: Color = Color::Rgb(240, 110, 130);
pub const PURPLE: Color = Color::Rgb(190, 150, 255);
pub const DIM: Color = Color::Rgb(115, 122, 155);
pub const FAINT: Color = Color::Rgb(70, 76, 102);
pub const TEXT: Color = Color::Rgb(220, 224, 240);
pub const SEL_BG: Color = Color::Rgb(38, 42, 60);

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn dim(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(DIM))
}

/// Cuts `s` to `w` columns, with an ellipsis.
pub fn trunc(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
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

fn stage_color(s: Stage) -> Color {
    match s {
        Stage::Draft | Stage::Closed => DIM,
        Stage::Building | Stage::Fixing => CYAN,
        Stage::Review => PURPLE,
        Stage::Verdicts => AMBER,
        Stage::Ready | Stage::Merged => GREEN,
    }
}

fn chip(label: &str, c: Color) -> Span<'static> {
    Span::styled(format!(" {label} "), Style::new().fg(Color::Rgb(20, 22, 32)).bg(c).bold())
}

fn column_chip(c: Column, reason: Option<&str>) -> Span<'static> {
    match c {
        Column::Needs => Span::styled(format!(" {} ", reason.unwrap_or("Needs you")), Style::new().fg(AMBER).bold()),
        Column::Review => Span::styled(" In review ", Style::new().fg(PURPLE)),
        Column::Ready => Span::styled(" Ready ", Style::new().fg(GREEN).bold()),
        Column::Done => Span::styled(" Merged ", Style::new().fg(DIM)),
    }
}

fn panel(title: &str) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(FAINT))
        .title(Span::styled(format!(" {title} "), Style::new().fg(DIM)))
        .padding(Padding::horizontal(1))
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.wide = area.width >= 100;
    let [head, body, foot] = Layout::vertical([Constraint::Length(2), Constraint::Min(3), Constraint::Length(1)]).areas(area);
    header(f, app, head);
    if app.wide {
        let [l, r] = Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)]).areas(body);
        list(f, app, l);
        detail(f, app, r);
    } else if app.detail {
        detail(f, app, body);
    } else {
        list(f, app, body);
    }
    footer(f, app, foot);
    if let Some(m) = app.modal.clone() {
        modal(f, &m, area);
    }
}

fn header(f: &mut Frame, app: &App, area: Rect) {
    let v = &app.view;
    let agents: usize = v.sessions.iter().map(|s| s.groups.iter().filter(|g| g.agent.is_some()).count()).sum();
    let missions = v.missions.iter().filter(|m| !m.m.closed_out).count();
    let counts = [missions, agents, v.issues.len()];
    let mut spans = vec![Span::styled(" ◆ ", Style::new().fg(ACCENT).bold()), Span::styled("Mission control  ", Style::new().fg(TEXT).bold())];
    for (i, t) in TABS.iter().enumerate() {
        let name = match t {
            Tab::Missions => "Missions",
            Tab::Agents => "Agents",
            Tab::Triage => "Triage",
        };
        let on = *t == app.tab;
        let style = if on { Style::new().fg(Color::Rgb(20, 22, 32)).bg(ACCENT).bold() } else { Style::new().fg(DIM) };
        spans.push(Span::styled(format!(" {} {name} ", i + 1), style));
        let n = counts[i];
        spans.push(Span::styled(if n > 0 { format!("{n}  ") } else { "  ".into() }, Style::new().fg(if on { ACCENT } else { FAINT })));
    }
    let mut right = Vec::new();
    if v.needs > 0 {
        right.push(Span::styled(format!(" {} need{} you ", v.needs, if v.needs == 1 { "s" } else { "" }), Style::new().fg(Color::Rgb(20, 22, 32)).bg(AMBER).bold()));
        right.push(Span::raw(" "));
    }
    right.push(if v.connected { Span::styled("● Rex ", Style::new().fg(GREEN)) } else { Span::styled("● Rex ", Style::new().fg(RED)) });
    let used: usize = spans.iter().map(|s| s.width()).sum::<usize>() + right.iter().map(|s| s.width()).sum::<usize>();
    if used < area.width as usize {
        spans.push(Span::raw(" ".repeat(area.width as usize - used)));
        spans.extend(right);
    }
    let rule = Line::from(Span::styled("─".repeat(area.width as usize), Style::new().fg(FAINT)));
    f.render_widget(Paragraph::new(vec![Line::from(spans), rule]), area);
}

fn footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some((t, err, at)) = &app.toast {
        if at.elapsed().as_secs() < 5 {
            let (g, c) = if *err { ("✗ ", RED) } else { ("› ", ACCENT) };
            f.render_widget(Paragraph::new(Line::from(vec![Span::styled(g, Style::new().fg(c)), Span::styled(t.clone(), Style::new().fg(c))])), area);
            return;
        }
    }
    if let Some(e) = &app.view.error {
        f.render_widget(Paragraph::new(Line::from(vec![Span::styled("! ", Style::new().fg(RED)), Span::styled(e.clone(), Style::new().fg(RED))])), area);
        return;
    }
    let keys: &[(&str, &str)] = if app.verdicts.is_some() {
        &[("y", "keep"), ("n", "drop"), ("u", "undo"), ("o", "open"), ("s", "send round"), ("esc", "back")]
    } else {
        match app.tab {
            Tab::Missions => match app.mission().map(|m| m.status.stage) {
                Some(Stage::Draft) => &[("d", "dispatch"), ("e", "edit brief"), ("X", "discard"), ("n", "new"), ("?", "help")],
                Some(_) => &[("f", "verdicts"), ("s", "send round"), ("r", "review"), ("g", "go"), ("a", "answer"), ("o", "PR"), ("x", "close out"), ("?", "help")],
                None => &[("n", "new mission"), ("3", "triage"), ("?", "help"), ("q", "quit")],
            },
            Tab::Agents => &[("↵", "go to"), ("a", "answer"), ("s", "say"), ("c", "CI failure"), ("t", "threads"), ("o", "PR"), ("?", "help")],
            Tab::Triage => &[("↵", "new mission"), ("o", "open"), ("R", "reload"), ("?", "help")],
        }
    };
    let mut spans = vec![Span::raw(" ")];
    for (k, what) in keys {
        spans.push(Span::styled(k.to_string(), Style::new().fg(ACCENT).bold()));
        spans.push(Span::styled(format!(" {what}  "), Style::new().fg(DIM)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn list(f: &mut Frame, app: &App, area: Rect) {
    let rows = app.rows();
    let w = area.width.saturating_sub(4) as usize;
    let sel = app.selected_index();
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
        // The row's own background, under its spans: a stage chip keeps its colour when selected.
        let item = ListItem::new(row_text(app, r, w));
        items.push(if on { item.style(Style::new().bg(SEL_BG)) } else { item });
    }
    let title = match app.tab {
        Tab::Missions => "Missions",
        Tab::Agents => "Agents",
        Tab::Triage => "Issues to triage",
    };
    let list = List::new(items).block(panel(title)).highlight_symbol(Span::styled("▌", Style::new().fg(ACCENT)));
    f.render_stateful_widget(list, area, &mut state);
}

fn row_text(app: &App, r: &Row, w: usize) -> Text<'static> {
    let v = &app.view;
    match r {
        Row::Heading(h) => Text::from(vec![Line::raw(""), Line::from(Span::styled(h.to_uppercase(), Style::new().fg(DIM).add_modifier(Modifier::BOLD)))]),
        Row::Note(n) => Text::from([Line::raw("")].into_iter().chain(wrap(n, w).into_iter().map(|l| Line::from(dim(format!(" {l}"))))).collect::<Vec<_>>()),
        Row::Mission(i) => {
            let m = &v.missions[*i];
            let st = m.status.stage;
            let label = st.label();
            let title = trunc(&m.m.title, w.saturating_sub(label.len() + 4));
            let pad = w.saturating_sub(title.width() + label.len() + 3);
            let line1 = Line::from(vec![Span::styled(format!(" {title}"), Style::new().fg(TEXT).bold()), Span::raw(" ".repeat(pad)), chip(label, stage_color(st))]);
            let mut l2 = vec![Span::raw(" "), state_glyph(app, m.implementer.as_deref()), Span::raw(" ")];
            if m.m.reviewer.block.is_some() {
                l2.push(state_glyph(app, m.reviewer.as_deref()));
                l2.push(Span::raw(" "));
            }
            l2.push(dim(m.m.repo.clone()));
            if let Some(p) = &m.pr {
                l2.push(dim(format!(" #{} ", p.number)));
                l2.push(ci_glyph(p.checks.as_deref()));
            }
            if m.m.round > 0 {
                l2.push(dim(format!(" r{}", m.m.round)));
            }
            if let Some(n) = &m.status.needs {
                l2.push(Span::raw("  "));
                l2.push(Span::styled(n.clone(), Style::new().fg(if st == Stage::Ready { GREEN } else { AMBER })));
            }
            Text::from(vec![line1, Line::from(l2)])
        }
        Row::Agent(s, g) => {
            let g = &v.sessions[*s].groups[*g];
            let state = if g.ended { Some("ended") } else { g.agent.as_ref().and_then(|a| a.status.as_deref()) };
            let mut spans = vec![Span::raw(" "), state_glyph(app, state), Span::raw(" "), Span::styled(trunc(&g.name, w.saturating_sub(20)), Style::new().fg(TEXT).bold())];
            if let Some(a) = &g.app {
                spans.push(dim(format!("  {a}")));
            }
            if let Some(p) = &g.agent {
                let wt = waited(p.since, now_ms());
                if p.status.as_deref() == Some("blocked") && !wt.is_empty() {
                    spans.push(Span::styled(format!("  {wt}"), Style::new().fg(AMBER)));
                }
            }
            let mut lines = vec![Line::from(spans)];
            if let Some(msg) = g.agent.as_ref().and_then(|a| a.msg.clone()).filter(|m| !m.is_empty()) {
                lines.push(Line::from(vec![Span::raw("   "), dim(trunc(&msg, w.saturating_sub(4)))]));
            }
            Text::from(lines)
        }
        Row::Card(s, g, c) => {
            let card: &Card = &v.sessions[*s].groups[*g].cards[*c];
            let p = &card.pr;
            let repo = p.repo.split('/').nth(1).unwrap_or(&p.repo).to_string();
            let mut spans = vec![Span::styled("   └ ", Style::new().fg(FAINT)), ci_glyph(p.checks.as_deref()), Span::styled(format!(" #{} ", p.number), Style::new().fg(ACCENT)), dim(format!("{repo} "))];
            let chip = column_chip(card.column, card.reason);
            let threads = if p.open_threads > 0 { format!(" ✎{}", p.open_threads) } else { String::new() };
            let room = w.saturating_sub(spans.iter().map(|s| s.width()).sum::<usize>() + chip.width() + threads.width() + 1);
            spans.push(Span::styled(trunc(&p.title, room), Style::new().fg(TEXT)));
            let used: usize = spans.iter().map(|s| s.width()).sum();
            spans.push(Span::raw(" ".repeat(w.saturating_sub(used + chip.width() + threads.width()))));
            spans.push(Span::styled(threads, Style::new().fg(PURPLE)));
            spans.push(chip);
            Text::from(Line::from(spans))
        }
        Row::Issue(i) => {
            let is = &v.issues[*i];
            let head = format!("{}#{}", is.repo, is.number);
            let line1 = Line::from(vec![Span::raw(" "), Span::styled(trunc(&is.title, w.saturating_sub(2)), Style::new().fg(TEXT).bold())]);
            let mut l2 = vec![Span::raw(" "), Span::styled(head, Style::new().fg(ACCENT))];
            for l in is.labels.iter().take(3) {
                l2.push(dim(format!(" · {l}")));
            }
            if let Some(at) = crate::board::parse_ms(&is.updated_at) {
                l2.push(dim(format!(" · {}", waited(Some(at), now_ms()))));
            }
            Text::from(vec![line1, Line::from(l2)])
        }
    }
}

fn detail(f: &mut Frame, app: &App, area: Rect) {
    match app.tab {
        Tab::Missions => match app.mission() {
            Some(m) => mission_detail(f, app, m, area),
            None => empty(f, area, "Missions", "A mission carries one change from an issue to a merged PR:\n\n  brief → implementer → PR → review → your verdicts → rounds → ready\n\nPress n to start one, or pick an issue in Triage (3)."),
        },
        Tab::Agents => agent_detail(f, app, area),
        Tab::Triage => issue_detail(f, app, area),
    }
}

fn empty(f: &mut Frame, area: Rect, title: &str, text: &str) {
    f.render_widget(Paragraph::new(text.to_string()).fg(DIM).wrap(Wrap { trim: false }).block(panel(title)), area);
}

fn kv(k: &str, v: Vec<Span<'static>>) -> Line<'static> {
    let mut s = vec![Span::styled(format!("{k:<12}"), Style::new().fg(DIM))];
    s.extend(v);
    Line::from(s)
}

fn mission_detail(f: &mut Frame, app: &App, m: &MissionView, area: Rect) {
    let w = area.width.saturating_sub(4) as usize;
    let st = m.status.stage;
    let mut lines: Vec<Line> = Vec::new();
    let title = trunc(&m.m.title, w.saturating_sub(st.label().len() + 3));
    let pad = w.saturating_sub(title.width() + st.label().len() + 2);
    lines.push(Line::from(vec![Span::styled(title, Style::new().fg(TEXT).bold()), Span::raw(" ".repeat(pad)), chip(st.label(), stage_color(st))]));
    lines.push(Line::from(vec![dim(format!("{} · {} · from {}", m.m.repo, m.m.branch, m.m.base)), if m.m.round > 0 { dim(format!(" · round {}", m.m.round)) } else { dim("") }]));
    if let Some(n) = &m.status.needs {
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![Span::styled("▶ ", Style::new().fg(AMBER)), Span::styled(n.clone(), Style::new().fg(if st == Stage::Ready { GREEN } else { AMBER }).bold())]));
    }
    lines.push(Line::raw(""));
    match &m.pr {
        Some(p) => {
            let mut v = vec![Span::styled(format!("#{} ", p.number), Style::new().fg(ACCENT)), ci_glyph(p.checks.as_deref()), dim(format!(" {}", p.checks.as_deref().map(|c| c.to_lowercase()).unwrap_or("no checks".into())))];
            if p.open_threads > 0 {
                v.push(Span::styled(format!("  ✎ {} open thread{}", p.open_threads, if p.open_threads == 1 { "" } else { "s" }), Style::new().fg(PURPLE)));
            }
            if p.draft {
                v.push(dim("  draft"));
            }
            if p.state != "OPEN" {
                v.push(Span::styled(format!("  {}", p.state.to_lowercase()), Style::new().fg(GREEN)));
            }
            lines.push(kv("PR", v));
        }
        None => lines.push(kv("PR", vec![dim(m.m.pr.clone().unwrap_or("not yet".into()))])),
    }
    let agent = |state: &Option<String>, role: &crate::mission::Role| -> Vec<Span<'static>> {
        let gone = role.block.is_some() && state.is_none();
        let st = if role.block.is_none() { None } else if gone { Some("ended") } else { state.as_deref() };
        let what = if role.block.is_none() { "not started".to_string() } else if gone { "pane closed".into() } else { state.clone().unwrap_or_default() };
        vec![state_glyph(app, st), Span::raw(" "), Span::styled(role.agent.clone(), Style::new().fg(TEXT)), dim(format!("  {what}"))]
    };
    for (label, state, role) in [("Implementer", &m.implementer, &m.m.implementer), ("Reviewer", &m.reviewer, &m.m.reviewer)] {
        lines.push(kv(label, agent(state, role)));
        if let Some(msg) = role.block.as_ref().and_then(|b| app.view.pane(b)).and_then(|p| p.msg.clone()).filter(|m| !m.is_empty()) {
            lines.push(kv("", vec![dim(format!("  {}", trunc(&msg, w.saturating_sub(14))))]));
        }
    }
    lines.push(kv("Worktree", vec![dim(trunc(&m.m.worktree, w.saturating_sub(12)))]));
    lines.push(kv("Brief", vec![dim(trunc(&m.m.brief, w.saturating_sub(12)))]));

    // Findings: the PR's open review threads, each with its verdict.
    let open: Vec<_> = m.threads.iter().filter(|t| !t.resolved).collect();
    if !open.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(format!("FINDINGS · {}", open.len()), Style::new().fg(DIM).bold())));
        for (i, t) in open.iter().enumerate() {
            let sel = app.verdicts == Some(i);
            let j = m.m.verdicts.get(&t.id);
            let (mark, c) = match j.map(|j| j.verdict) {
                Some(Verdict::Keep) => ("✓ fix ", GREEN),
                Some(Verdict::Drop) => ("✗ drop", RED),
                None => ("? ----", AMBER),
            };
            let sent = j.and_then(|j| j.sent).map(|r| format!(" r{r}")).unwrap_or_default();
            let bg = if sel { Style::new().bg(SEL_BG) } else { Style::new() };
            let first = t.comments.first();
            let body = first.map(|c| c.body.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let author = trunc(first.map(|c| c.author.as_str()).unwrap_or("?"), 18);
            lines.push(
                Line::from(vec![
                    Span::styled(if sel { "▌" } else { " " }, Style::new().fg(ACCENT)),
                    Span::styled(mark, Style::new().fg(c).bold()),
                    dim(sent),
                    Span::styled(format!(" {}", trunc(&t.place(), w.saturating_sub(12 + author.width()))), Style::new().fg(ACCENT)),
                    dim(format!("  @{author}")),
                ])
                .style(bg),
            );
            let width = if sel { w.saturating_sub(4) * 3 } else { w.saturating_sub(4) };
            for chunk in wrap(&trunc(&body, width), w.saturating_sub(4)) {
                lines.push(Line::from(vec![Span::raw("    "), Span::styled(chunk, Style::new().fg(if sel { TEXT } else { DIM }))]).style(bg));
            }
            if let Some(j) = j.filter(|j| j.verdict == Verdict::Drop && !j.note.is_empty()) {
                lines.push(Line::from(vec![Span::raw("    "), Span::styled(format!("reason: {}", trunc(&j.note, w.saturating_sub(12))), Style::new().fg(RED))]).style(bg));
            }
        }
    }
    if !m.m.log.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled("LOG", Style::new().fg(DIM).bold())));
        for n in m.m.log.iter().rev().take(8) {
            let t = chrono::DateTime::from_timestamp_millis(n.at).map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or_default();
            lines.push(Line::from(vec![Span::styled(format!("{t}  "), Style::new().fg(FAINT)), dim(trunc(&n.text, w.saturating_sub(15)))]));
        }
    }
    // Keep the selected finding in view.
    let scroll = app.verdicts.map(|i| (i as u16 * 3).saturating_sub(area.height / 3)).unwrap_or(0);
    let block = panel(if app.verdicts.is_some() { "Verdicts: y fix · n drop · s send" } else { "Mission" });
    f.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), area);
}

fn wrap(s: &str, w: usize) -> Vec<String> {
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
    let Some(g) = app.group() else {
        return empty(f, area, "Agent", "Every coding agent in every Rex session, with the PRs it made.\n\nAn agent that asks you something comes first: press a to answer it from here.");
    };
    let w = area.width.saturating_sub(4) as usize;
    let mut lines = vec![Line::from(Span::styled(g.name.clone(), Style::new().fg(TEXT).bold()))];
    if let Some(p) = &g.agent {
        let state = p.status.clone().unwrap_or("shell".into());
        lines.push(Line::from(vec![state_glyph(app, p.status.as_deref()), dim(format!(" {} · {}", g.app.clone().unwrap_or_default(), state)), dim(match waited(p.since, now_ms()).as_str() { "" => String::new(), x => format!(" for {x}") })]));
        if let Some(msg) = &p.msg {
            lines.push(Line::raw(""));
            for l in wrap(msg, w) {
                lines.push(Line::from(Span::styled(l, Style::new().fg(if p.status.as_deref() == Some("blocked") { AMBER } else { TEXT }))));
            }
        }
        lines.push(Line::raw(""));
        if let Some(c) = &p.cwd {
            lines.push(kv("Folder", vec![dim(trunc(c, w.saturating_sub(12)))]));
        }
        if let Some(b) = &p.branch {
            lines.push(kv("Branch", vec![dim(b.clone())]));
        }
        if let Some(m) = app.view.missions.iter().find(|m| [&m.m.implementer.block, &m.m.reviewer.block].iter().any(|b| b.as_deref() == Some(&p.block))) {
            lines.push(kv("Mission", vec![Span::styled(m.m.title.clone(), Style::new().fg(ACCENT))]));
        }
    } else {
        lines.push(dim("This agent has ended; its PRs stay here.").into());
    }
    if !g.cards.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled("PULL REQUESTS", Style::new().fg(DIM).bold())));
        for c in &g.cards {
            let p = &c.pr;
            lines.push(Line::from(vec![ci_glyph(p.checks.as_deref()), Span::styled(format!(" {}#{}", p.repo, p.number), Style::new().fg(ACCENT)), Span::raw(" "), column_chip(c.column, c.reason)]));
            lines.push(Line::from(vec![Span::raw("  "), Span::styled(trunc(&p.title, w.saturating_sub(2)), Style::new().fg(TEXT))]));
        }
    }
    f.render_widget(Paragraph::new(lines).block(panel("Agent")).wrap(Wrap { trim: false }), area);
}

fn issue_detail(f: &mut Frame, app: &App, area: Rect) {
    let Some(Row::Issue(i)) = app.selected() else {
        let q = app.view.settings.triage.join("\n  ");
        return empty(f, area, "Triage", &format!("Issues from these GitHub searches (settings.json \"triage\"):\n\n  {q}\n\nPress Enter on one to start a mission from it."));
    };
    let is = &app.view.issues[i];
    let mut lines = vec![
        Line::from(Span::styled(is.title.clone(), Style::new().fg(TEXT).bold())),
        Line::from(vec![Span::styled(format!("{}#{}", is.repo, is.number), Style::new().fg(ACCENT)), dim(format!(" · @{}", is.author))]),
        Line::raw(""),
    ];
    for l in is.body.lines().take(60) {
        lines.push(Line::from(Span::styled(l.to_string(), Style::new().fg(DIM))));
    }
    f.render_widget(Paragraph::new(lines).block(panel("Issue")).wrap(Wrap { trim: false }), area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn dialog(title: &str, color: Color) -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .title(Span::styled(format!(" {title} "), Style::new().fg(color).bold()))
        .padding(Padding::new(2, 2, 1, 0))
}

fn modal(f: &mut Frame, m: &Modal, area: Rect) {
    match m {
        Modal::Help => {
            let r = centered(area, 72, 30);
            let rows: &[(&str, &str)] = &[
                ("1 2 3 / tab", "Missions, Agents, Triage"),
                ("j k ↑ ↓", "move"),
                ("n", "new mission"),
                ("R", "refresh Rex and GitHub"),
                ("", ""),
                ("MISSIONS", ""),
                ("d · e · X", "dispatch, edit the brief, discard (drafts)"),
                ("f", "give verdicts on the review's findings"),
                ("s", "send the round to the implementer"),
                ("r", "start the next review round now"),
                ("g · G", "go to the implementer, the reviewer"),
                ("a · c · o", "answer a question, send CI failure, open the PR"),
                ("x", "close out: panes, worktree, branch"),
                ("", ""),
                ("AGENTS", ""),
                ("↵ · a · s", "go to, answer, say something"),
                ("c · t · o", "send CI failure, send review threads, open the PR"),
                ("", ""),
                ("TRIAGE", ""),
                ("↵ · o", "start a mission from the issue, open it"),
            ];
            let lines: Vec<Line> = rows
                .iter()
                .map(|(k, v)| {
                    if v.is_empty() {
                        Line::from(Span::styled(k.to_string(), Style::new().fg(DIM).bold()))
                    } else {
                        Line::from(vec![Span::styled(format!("{k:<14}"), Style::new().fg(ACCENT).bold()), Span::styled(v.to_string(), Style::new().fg(TEXT))])
                    }
                })
                .collect();
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines).block(dialog("Keys", ACCENT)), r);
        }
        Modal::Confirm { text, .. } => {
            let r = centered(area, 70, 12);
            f.render_widget(Clear, r);
            let mut lines: Vec<Line> = text.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::new().fg(TEXT)))).collect();
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![Span::styled("y", Style::new().fg(GREEN).bold()), dim(" yes   "), Span::styled("n", Style::new().fg(RED).bold()), dim(" no")]));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(dialog("Confirm", AMBER)), r);
        }
        Modal::Input { title, text, .. } => {
            let r = centered(area, 72, 9);
            f.render_widget(Clear, r);
            let lines = vec![
                Line::from(vec![Span::styled(text.clone(), Style::new().fg(TEXT)), Span::styled("▏", Style::new().fg(ACCENT))]),
                Line::raw(""),
                Line::from(vec![Span::styled("↵", Style::new().fg(ACCENT).bold()), dim(" send   "), Span::styled("alt-↵", Style::new().fg(ACCENT).bold()), dim(" new line   "), Span::styled("esc", Style::new().fg(ACCENT).bold()), dim(" cancel")]),
            ];
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(dialog(title, ACCENT)), r);
        }
        Modal::Question { name, screen, options, sel, .. } => {
            // As tall as what it shows: the screen's lines (wrapped), the choices, the keys.
            let inner_w = 90u16.min(area.width.saturating_sub(2)).saturating_sub(6) as usize;
            let wrapped: usize = screen.lines().map(|l| l.width().max(1).div_ceil(inner_w.max(1))).sum();
            let want = (wrapped + options.len() + 7) as u16;
            let r = centered(area, 90, want.min(area.height.saturating_sub(4)));
            f.render_widget(Clear, r);
            let blk = dialog(&format!("{name} asks"), AMBER);
            let inner = blk.inner(r);
            f.render_widget(blk, r);
            let oh = options.len() as u16 + 3;
            let [top, bottom] = Layout::vertical([Constraint::Min(3), Constraint::Length(oh)]).areas(inner);
            let screen_lines: Vec<Line> = screen.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::new().fg(TEXT)))).collect();
            // Its end matters most: keep the last lines in view.
            let skip = (wrapped as u16).saturating_sub(top.height);
            f.render_widget(Paragraph::new(screen_lines).wrap(Wrap { trim: false }).scroll((skip, 0)), top);
            let mut lines = vec![Line::raw("")];
            if options.is_empty() {
                lines.push(Line::from(dim("No numbered choices on its screen. s: say something · g: go there")));
            }
            for (i, o) in options.iter().enumerate() {
                let on = i == *sel;
                lines.push(Line::from(vec![
                    Span::styled(if on { "❯ " } else { "  " }, Style::new().fg(AMBER)),
                    Span::styled(format!("{}. {}", o.n, o.label), if on { Style::new().fg(TEXT).bold() } else { Style::new().fg(DIM) }),
                ]));
            }
            lines.push(Line::from(vec![Span::styled("1-9 ↵", Style::new().fg(ACCENT).bold()), dim(" answer   "), Span::styled("s", Style::new().fg(ACCENT).bold()), dim(" say   "), Span::styled("g", Style::new().fg(ACCENT).bold()), dim(" go there   "), Span::styled("esc", Style::new().fg(ACCENT).bold()), dim(" close")]));
            f.render_widget(Paragraph::new(lines), bottom);
        }
        Modal::Preview { title, text, targets, sel, scroll } => {
            let r = centered(area, 100, area.height.saturating_sub(2));
            f.render_widget(Clear, r);
            let blk = dialog(title, ACCENT);
            let inner = blk.inner(r);
            f.render_widget(blk, r);
            let th = (targets.len() as u16 + 3).min(inner.height / 2);
            let [top, bottom] = Layout::vertical([Constraint::Min(3), Constraint::Length(th)]).areas(inner);
            f.render_widget(Paragraph::new(text.clone()).fg(TEXT).wrap(Wrap { trim: false }).scroll((*scroll, 0)), top);
            let mut lines = vec![Line::from(Span::styled("SEND TO", Style::new().fg(DIM).bold()))];
            for (i, (_, name, note)) in targets.iter().enumerate() {
                let on = i == *sel;
                lines.push(Line::from(vec![
                    Span::styled(if on { "❯ " } else { "  " }, Style::new().fg(ACCENT)),
                    Span::styled(name.clone(), if on { Style::new().fg(TEXT).bold() } else { Style::new().fg(DIM) }),
                    dim(format!("  {note}")),
                ]));
            }
            lines.push(Line::from(vec![Span::styled("↵", Style::new().fg(ACCENT).bold()), dim(" send   "), Span::styled("e", Style::new().fg(ACCENT).bold()), dim(" edit first   "), Span::styled("space", Style::new().fg(ACCENT).bold()), dim(" scroll   "), Span::styled("esc", Style::new().fg(ACCENT).bold()), dim(" cancel")]));
            f.render_widget(Paragraph::new(lines), bottom);
        }
        Modal::Form(form) => {
            let r = centered(area, 80, 18);
            f.render_widget(Clear, r);
            let mut lines = Vec::new();
            for (i, fl) in form.fields.iter().enumerate() {
                let on = i == form.at;
                let label = Span::styled(format!("{:<13}", fl.label), if on { Style::new().fg(ACCENT).bold() } else { Style::new().fg(DIM) });
                let value = if fl.choices.is_empty() {
                    let hint = match (i, fl.text.is_empty()) {
                        (crate::app::F_BRANCH, true) => "from the title",
                        (crate::app::F_REPO, true) => "owner/name",
                        (crate::app::F_SOURCE, true) => "issue link or ticket key (optional)",
                        _ => "",
                    };
                    let mut v = vec![Span::styled(fl.text.clone(), Style::new().fg(TEXT))];
                    if on {
                        v.push(Span::styled("▏", Style::new().fg(ACCENT)));
                    }
                    if !hint.is_empty() {
                        v.push(dim(hint.to_string()));
                    }
                    v
                } else {
                    let fam = crate::settings::family(fl.text.split_once(':').map_or("", |x| x.1));
                    vec![
                        Span::styled(if on { "‹ " } else { "  " }, Style::new().fg(ACCENT)),
                        Span::styled(fl.text.clone(), Style::new().fg(TEXT).bold()),
                        Span::styled(if on { " ›" } else { "  " }, Style::new().fg(ACCENT)),
                        dim(format!("  {fam}")),
                    ]
                };
                let mut spans = vec![label];
                spans.extend(value);
                lines.push(Line::from(spans));
                lines.push(Line::raw(""));
            }
            let fam = |i: usize| crate::settings::family(form.fields[i].text.split_once(':').map_or("", |x| x.1));
            if fam(crate::app::F_IMPL) == fam(crate::app::F_REVIEW) {
                lines.push(Line::from(Span::styled("The reviewer is of the same model family as the implementer.", Style::new().fg(AMBER))));
            }
            lines.push(Line::from(vec![Span::styled("tab", Style::new().fg(ACCENT).bold()), dim(" next   "), Span::styled("← →", Style::new().fg(ACCENT).bold()), dim(" choose   "), Span::styled("ctrl-s", Style::new().fg(ACCENT).bold()), dim(" write the brief   "), Span::styled("esc", Style::new().fg(ACCENT).bold()), dim(" cancel")]));
            f.render_widget(Paragraph::new(lines).block(dialog("New mission", ACCENT)), r);
        }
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
        let mv = MissionView { m, status: Status { stage: Stage::Verdicts, needs: Some("1 finding needs a verdict".into()), next: Next::Nothing }, pr: Some(pr.clone()), threads, implementer: Some("idle".into()), reviewer: Some("done".into()) };
        let agent = Pane { block: "b1".into(), status: Some("blocked".into()), app: Some("claude-code".into()), msg: Some("Allow edit to src/retry.rs?".into()), name: "Retry webhook deliveries".into(), ..Default::default() };
        let group = Group { id: "b1".into(), agent: Some(agent), name: "Retry webhook deliveries".into(), app: Some("claude-code".into()), ended: false, cards: vec![Card { pr, column: Column::Review, reason: None, fixer: None }] };
        app.view = View { missions: vec![mv], sessions: vec![SessionView { id: "s".into(), short: "a1b2c3".into(), label: "billing".into(), groups: vec![group], older: 0 }], needs: 2, connected: true, ..Default::default() };
        app
    }

    #[test]
    fn draws_the_wide_layout() {
        let mut app = demo();
        let s = screen(&mut app, 140, 36);
        if std::env::var("SHOW").is_ok() {
            println!("{s}");
        }
        assert!(s.contains("Mission control") && s.contains("2 need you"));
        assert!(s.contains("Retry webhook deliveries") && s.contains("Verdicts"));
        assert!(s.contains("FINDINGS · 2") && s.contains("reason: the name matches the public API"));
        app.on_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('2')));
        let s = screen(&mut app, 140, 36);
        if std::env::var("SHOW").is_ok() {
            println!("{s}");
        }
        assert!(s.contains("Allow edit to src/retry.rs?") && s.contains("#467"));
    }

    #[test]
    fn draws_narrow_without_overflowing() {
        let mut app = demo();
        for w in [40, 60, 80] {
            let s = screen(&mut app, w, 24);
            assert!(s.lines().all(|l| l.width() <= w as usize));
        }
    }
}
