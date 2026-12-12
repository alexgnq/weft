use super::*;
use crate::graphics::{Check, Weave};

pub(super) fn weave(m: &MissionView) -> Weave {
    let mut decisions = [0; 3];
    for thread in m.threads.iter().filter(|t| !t.resolved) {
        let i = match m.m.verdicts.get(&thread.id).map(|j| j.verdict) {
            Some(Verdict::Keep) => 0,
            Some(Verdict::Drop) => 1,
            None => 2,
        };
        decisions[i] += 1;
    }
    let ci = match &m.pr {
        Some(p) if p.failing() => Check::Failed,
        Some(p) if p.pending() => Check::Running,
        Some(p) if p.checks.as_deref() == Some("SUCCESS") => Check::Passed,
        _ => Check::Unknown,
    };
    Weave {
        preview: false,
        started: m.m.dispatched,
        pr: m.m.pr.is_some() || m.pr.is_some(),
        passes: m.m.round,
        decisions,
        ci,
        ready: matches!(m.status.stage, Stage::Ready | Stage::Merged)
            || m.pr.as_ref().is_some_and(|p| p.state == "MERGED"),
        closed: m.m.closed_out,
    }
}

pub(super) fn axis(f: &mut Frame, r: Rect) {
    for (pct, label) in [(6, "Brief"), (24, "Build"), (52, "Review"), (78, "CI"), (94, "Ready")] {
        let x = (r.x + (r.width * pct / 100).saturating_sub(label.len() as u16 / 2))
            .min(r.right().saturating_sub(label.len() as u16));
        f.render_widget(dim(label), Rect::new(x, r.y, label.len() as u16, 1));
    }
}

pub(super) fn strands(f: &mut Frame, graphics: &mut Option<graphics::Graphics>, r: Rect, data: Weave, bg: Color) {
    if let Some(g) = graphics {
        let id = g.weave(r.width, r.height, data);
        graphics::place(f.buffer_mut(), r, id, bg);
        return;
    }
    let at = |pct| r.x + r.width * pct / 100;
    let mut mark = |x, y, glyph: &str, color| {
        f.buffer_mut()[(x, y)].set_symbol(glyph).set_fg(color);
    };
    let upper = r.y;
    let lower = r.bottom() - 1;
    let ci = match data.ci {
        Check::Failed => ("✗", RED),
        Check::Passed => ("✓", GREEN),
        Check::Running => ("…", AMBER),
        Check::Unknown if data.preview => ("○", ACCENT),
        Check::Unknown => ("·", FAINT),
    };
    for x in at(6)..=at(94) {
        let active = if x < at(24) {
            data.started
        } else if x < at(72) {
            data.pr
        } else {
            data.ready
        };
        mark(x, upper, if active { "━" } else { "┄" }, if active || data.preview { ACCENT } else { BORDER });
        if x > at(24) && x < at(94) {
            mark(
                x,
                lower,
                "─",
                if x <= at(78) {
                    ci.1
                } else if data.ready || data.preview {
                    ACCENT
                } else {
                    BORDER
                },
            );
        }
    }
    for x in [at(24), at(94)] {
        if r.height > 2 {
            mark(x, upper + 1, "│", BORDER_FOCUS);
        }
        mark(x, lower, if x == at(24) { "╰" } else { "╯" }, BORDER_FOCUS);
    }
    mark(at(6), upper, "●", ACCENT);
    mark(at(24), upper, if data.started { "●" } else { "○" }, if data.started { ACCENT } else { FAINT });
    mark(at(94), upper, if data.ready { "●" } else { "○" }, if data.ready { ACCENT } else { FAINT });
    mark(at(78), lower, ci.0, ci.1);
    let loops = data.passes.min(5) as u16;
    for i in 0..loops {
        mark(at(52) + i - loops / 2, upper, "↻", PURPLE);
    }
    let [fix, drop, pending] = data.decisions;
    for (i, (n, glyph, color)) in [(fix, "✓", GREEN), (drop, "×", RED), (pending, "?", AMBER)].into_iter().enumerate()
    {
        if n > 0 {
            mark(at(52) + 4 + i as u16, upper, glyph, color);
        }
    }
}

/// Scroll whole bands, keeping the selected band fully visible.
fn offset(heights: &[u16], selected: usize, height: u16) -> usize {
    let mut start = selected;
    let mut used = heights[selected];
    while start > 0 && used.saturating_add(heights[start - 1]) <= height {
        start -= 1;
        used += heights[start];
    }
    start
}

fn session(view: &crate::engine::View, id: &str) -> String {
    match view.sessions.iter().find(|s| s.id == id) {
        Some(s) if !s.label.is_empty() => s.label.clone(),
        Some(s) => s.short.clone(),
        None => crate::rex::short_id(id),
    }
}

fn action_width(width: usize) -> usize {
    (width * 28 / 100).min(44)
}

fn state_line(app: &App, index: usize, label: &str) -> Vec<Span<'static>> {
    let mut spans = vec![status_pill(label)];
    if let Some(item) = app.view.inbox.get(index) {
        spans.push(soft(format!("  {}", waited(Some(item.since), now_ms()))));
    }
    spans
}

/// A compact change or a standalone request, with no track.
pub(super) fn plain(app: &App, row: &Row, index: usize, width: usize, on: bool, bg: Color) -> Text<'static> {
    let v = &app.view;
    let (title, meta, label) = match *row {
        Row::Mission(i) => {
            let m = &v.missions[i];
            let mut meta = m.m.repo.clone();
            if let Some(p) = &m.pr {
                meta.push_str(&format!(" #{}", p.number));
            }
            if let Some(n) = &m.status.needs && n != m.label() {
                meta.push_str(&format!(" · {n}"));
            }
            if m.needs_you() {
                meta.push_str(&format!(" · {}", session(v, &m.m.session)));
            }
            (&m.m.title, meta, m.label())
        }
        Row::Agent(s, g) => {
            let group = &v.sessions[s].groups[g];
            let question = group.agent.as_ref().and_then(|a| a.msg.as_deref()).unwrap_or("Agent question");
            (&group.name, format!("{} · {question}", session(v, &v.sessions[s].id)), "Answer")
        }
        Row::Card(s, g, c) => {
            let group = &v.sessions[s].groups[g];
            let pr = &group.cards[c].pr;
            let meta = format!("{} · {} #{} · {}", session(v, &v.sessions[s].id), pr.repo, pr.number, group.name);
            (&pr.title, meta, "Fix CI")
        }
        _ => unreachable!(),
    };
    let state = state_line(app, index, label);
    let reserved = action_width(width).saturating_sub(1).max(state.iter().map(Span::width).sum());
    let room = width.saturating_sub(2 + reserved);
    let title = trunc(title, room.saturating_sub(1));
    let bar = Span::styled(if on { "▎ " } else { "  " }, Style::new().fg(ACCENT));
    let gap = " ".repeat(room.saturating_sub(title.width()));
    let mut first = vec![bar.clone(), Span::styled(title, Style::new().fg(TEXT).bold()), Span::raw(gap)];
    first.extend(state);
    Text::from(vec![
        pad_line(first, width, bg),
        pad_line(vec![bar, dim(trunc(&meta, width.saturating_sub(2)))], width, bg),
    ])
}

pub(super) fn changes(f: &mut Frame, app: &mut App, area: Rect) {
    let rows = app.mission_rows();
    let selected = rows.iter().enumerate().filter(|(_, r)| r.selectable()).nth(app.selected_index()).unwrap().0;
    let dock = if app.wide { (area.height / 3).clamp(7, 12) } else { 0 };
    let graph_w = (area.width * 35 / 100).min(48);
    let graph = graph_w >= 34 && rows.iter().any(|r| matches!(r, Row::Mission(_)));
    let legend = "  Top: review  ·  Loop: one pass  ·  Beads: findings (fix / drop / pending)  ·  Bottom: CI";
    let key = graph && legend.width() <= area.width as usize && area.height - dock >= 16;
    // Borrow the legend line from the detail dock before dropping a whole track.
    let room = area.height - dock.max(u16::from(key));
    let row_h = if graph && room >= 24 { 3 } else { 2 };
    let heights: Vec<_> = rows.iter().map(|r| if r.selectable() { row_h } else { 1 }).collect();
    let h = room.min(heights.iter().copied().fold(0, u16::saturating_add));
    let right_w = action_width(area.width as usize) as u16;
    let left_w = area.width - right_w - graph_w;
    let graph_x = area.x + left_w;
    let mut start = offset(&heights, selected, h);
    let mut y = area.y;
    if rows[start].selectable() {
        start = offset(&heights, selected, h - 1);
        if rows[start].selectable()
            && let Some(Row::Heading(title)) = rows[..start].iter().rev().find(|r| !r.selectable())
        {
            f.render_widget(
                Span::styled(format!("  {}", title.to_uppercase()), Style::new().fg(DIM).bold()),
                Rect::new(area.x, y, if graph { left_w } else { area.width }, 1),
            );
            y += 1;
        }
    }
    if graph {
        axis(f, Rect::new(graph_x, area.y, graph_w, 1));
    }
    if key {
        f.render_widget(dim(legend), Rect::new(area.x, area.y + 1, area.width, 1));
    }
    let mut index = rows[..start].iter().filter(|r| r.selectable()).count();
    for (i, row) in rows.iter().enumerate().skip(start) {
        if key && y == area.y + 1 {
            y += 1;
        }
        let height = heights[i];
        if y + height > area.y + h + u16::from(key) {
            break;
        }
        let band = Rect::new(area.x, y, area.width, height);
        if let Row::Heading(title) = row {
            f.render_widget(Span::styled(format!("  {}", title.to_uppercase()), Style::new().fg(DIM).bold()), band);
        } else {
            let on = i == selected;
            let bg = if on {
                BG_SELECTED
            } else if index % 2 != 0 {
                BG_SURFACE
            } else {
                BG_BASE
            };
            f.render_widget(Block::new().style(Style::new().bg(bg)), band);
            let position = index;
            index += 1;
            if !graph || !matches!(row, Row::Mission(_)) {
                f.render_widget(Paragraph::new(plain(app, row, position, band.width as usize, on, bg)), band);
                y += height;
                continue;
            }
            let Row::Mission(mi) = row else { unreachable!() };
            let m = &app.view.missions[*mi];
            let data = weave(m);
            let graph = Rect::new(graph_x, y, graph_w, height);
            let width = left_w as usize - 3;
            let repo = if width < 30 { m.m.repo.rsplit('/').next().unwrap_or_default() } else { &m.m.repo };
            let mut meta = vec![dim(trunc(repo, width.saturating_sub(if m.pr.is_some() { 12 } else { 0 })))];
            if let Some(p) = &m.pr {
                meta.push(soft(format!(" #{}  ", p.number)));
                if let Some(ci) = ci_label(p.checks.as_deref(), bg) {
                    meta.push(ci);
                }
            }
            let title =
                Span::styled(trunc(&m.m.title, width), Style::new().fg(if on { TEXT } else { TEXT_SOFT }).bold());
            let left = Rect::new(area.x + 2, y, width as u16, 2);
            f.render_widget(Paragraph::new(vec![Line::from(title), Line::from(meta)]), left);
            if on {
                for yy in y..y + height {
                    f.buffer_mut()[(area.x, yy)].set_symbol("▎").set_fg(ACCENT);
                }
            }
            let mut state = state_line(app, position, m.label());
            if data.passes > 0 {
                state.push(dim(format!("  pass {}", data.passes)));
            }
            let working = m.reviewer.as_deref() == Some("working") || m.implementer.as_deref() == Some("working");
            if working {
                state.push(Span::styled(format!("  {}", spinner(app)), Style::new().fg(CYAN)));
            }
            let text = m.status.needs.as_deref().unwrap_or_else(|| {
                if m.reviewer.as_deref() == Some("working") {
                    &m.m.reviewer.agent
                } else if m.implementer.as_deref() == Some("working") {
                    &m.m.implementer.agent
                } else if m.implementer.as_deref() == Some("error") {
                    "Builder error"
                } else if m.reviewer.as_deref() == Some("error") {
                    "Reviewer error"
                } else if data.ci == Check::Running {
                    "Waiting for CI"
                } else {
                    ""
                }
            });
            let color = match m.status.stage {
                Stage::Ready => GREEN,
                _ if matches!(text, "CI failed" | "Builder error" | "Reviewer error") => RED,
                Stage::Draft => DIM,
                _ if m.status.needs.is_some() => AMBER,
                _ => DIM,
            };
            let right = Rect::new(graph.right() + 1, y, right_w - 2, 2);
            let mut action = text.to_string();
            if m.needs_you() {
                let session = session(&app.view, &m.m.session);
                if text.width() + 3 + session.width() > right.width as usize && data.decisions[2] > 0 && m.status.stage == Stage::Verdicts {
                    action = format!("{} pending", data.decisions[2]);
                }
                action.push_str(&format!(" · {session}"));
            }
            let action = Span::styled(trunc(&action, right.width as usize), Style::new().fg(color));
            f.render_widget(Paragraph::new(vec![Line::from(state), Line::from(action)]), right);
            strands(f, &mut app.graphics, graph, data, bg);
        }
        y += height;
    }
    if dock > 0 {
        detail(f, app, Rect::new(area.x, y, area.width, area.bottom() - y));
    }
}

/// Pack a session's agents across the screen. PRs remain individually selectable
/// and follow their owner in keyboard order, even when a tile has to scroll.
pub(super) fn agents(f: &mut Frame, app: &App, area: Rect) {
    let max_cols = (area.width / 46).clamp(1, 4) as usize;
    let rows = app.agent_rows();
    let selected = rows.iter().enumerate().filter(|(_, r)| r.selectable()).nth(app.selected_index()).unwrap().0;
    let mut bands = Vec::new();
    let mut heights = Vec::new();
    let mut heading = 0;
    let mut i = 0;
    while i < rows.len() {
        let Row::Agent(si, gi) = rows[i] else {
            if matches!(rows[i], Row::Heading(_)) {
                heading = i;
            }
            i += 1;
            continue;
        };
        // Split four agents 2+2 instead of 3+1, then use the whole width of each row.
        let remaining = app.view.sessions[si].groups.len() - gi;
        let cols = remaining.div_ceil(remaining.div_ceil(max_cols));
        let mut tiles = Vec::with_capacity(cols);
        let mut cards = 0;
        for _ in 0..cols {
            let start = i;
            i += 1;
            while matches!(rows.get(i), Some(Row::Card(..))) {
                i += 1;
            }
            cards = cards.max(i - start - 1);
            tiles.push(start..i);
        }
        let first = gi == 0;
        heights.push(4 + cards.min(4) as u16 + u16::from(first));
        bands.push((heading, first, tiles));
    }
    let current = bands.iter().position(|(_, _, tiles)| tiles.iter().any(|t| t.contains(&selected))).unwrap();
    let available = if app.wide { area.height - (area.height / 3).min(13) } else { area.height };
    let mut start = offset(&heights, current, available);
    if !bands[start].1 {
        start = offset(&heights, current, available - 1);
    }
    let mut y = area.y;
    for (idx, (heading, first, tiles)) in bands.iter().enumerate().skip(start) {
        let show_heading = *first || idx == start;
        let h = heights[idx] - u16::from(*first);
        if y + h + u16::from(show_heading) > area.y + available {
            break;
        }
        if show_heading && let Row::Heading(label) = &rows[*heading] {
            let Row::Agent(si, _) = rows[tiles[0].start] else { unreachable!() };
            let older = app.view.sessions[si].older;
            let note = (older > 0).then(|| dim(format!("{older} merged or closed earlier  ")));
            let title = trunc(label, area.width as usize - note.as_ref().map_or(4, |n| n.width() + 4));
            f.render_widget(
                section_heading(&format!("  {title}"), note, area.width as usize, BG_BASE),
                Rect::new(area.x, y, area.width, 1),
            );
            y += 1;
        }
        let widths = Layout::horizontal(vec![Constraint::Fill(1); tiles.len()]).spacing(2).split(Rect::new(
            area.x,
            y,
            area.width,
            h - 1,
        ));
        for (tile, &r) in tiles.iter().zip(widths.iter()) {
            let Row::Agent(si, gi) = rows[tile.start] else { unreachable!() };
            let group = &app.view.sessions[si].groups[gi];
            let pane = group.agent.as_ref();
            let status = pane.and_then(|p| p.status.as_deref()).unwrap_or(if group.ended { "ended" } else { "idle" });
            let on = tile.contains(&selected);
            let bg = if on { BG_SELECTED } else { BG_SURFACE };
            let x = r.x;
            let w = r.width;
            f.render_widget(Block::new().style(Style::new().bg(bg)), r);
            let mut header = vec![state_glyph(app, Some(status)), soft(format!(" {}", agent_label(app, &group.id, status)))];
            if let Some(since) = pane.and_then(|p| p.since) {
                header.push(dim(format!(" · {}", waited(Some(since), now_ms()))));
            }
            let provider = group.app.as_deref().unwrap_or("terminal");
            let position = if group.cards.len() > (h - 4) as usize {
                if on && selected > tile.start {
                    format!("  PR {} of {}", selected - tile.start, group.cards.len())
                } else {
                    format!("  {} PRs", group.cards.len())
                }
            } else { String::new() };
            let mut text = vec![
                Line::from(header),
                Line::from(vec![
                    Span::styled(trunc(&group.name, ((w - 4) as usize).saturating_sub(position.width())), Style::new().fg(TEXT).bold()),
                    dim(position),
                ]),
            ];
            if let Some(msg) = pane.and_then(|p| p.msg.as_deref()).filter(|s| !s.is_empty()) {
                let color = if status == "blocked" { AMBER } else { DIM };
                text.push(Line::from(Span::styled(trunc(msg, (w - 4) as usize), Style::new().fg(color))));
            }
            if (text.len() < 3 || group.cards.is_empty() && r.height > 3)
                && let Some(branch) = pane.and_then(|p| p.branch.as_deref())
            {
                text.push(Line::from(dim(trunc(&format!("Branch  {branch}"), (w - 4) as usize))));
            }
            let inner = Rect::new(x + 2, y, w - 4, r.height);
            f.render_widget(Paragraph::new(text), inner);
            let provider = trunc(provider, 12);
            let brand = Rect::new(r.right() - 2 - provider.width() as u16, y, provider.width() as u16, 1);
            f.render_widget(dim(provider), brand);
            if app.graphics.is_some() {
                let id = AgentKind::from_name(group.app.as_deref()).image_id();
                graphics::place(f.buffer_mut(), Rect::new(brand.x - 3, y, 2, 1), id, bg);
            }
            if on {
                f.buffer_mut()[(x, y + 1)].set_symbol("▎").set_fg(ACCENT);
            }
            let skip = if on { (selected - tile.start).saturating_sub((h - 4) as usize) } else { 0 };
            for (line, n) in tile.clone().skip(1 + skip).take((h - 4) as usize).enumerate() {
                let active = n == selected;
                let row_bg = if active { BG_ELEVATED } else { bg };
                let card =
                    row_text(app, &rows[n], r.width as usize, active, true, row_bg, false, false, n + 1 == tile.end);
                f.render_widget(Paragraph::new(card), Rect::new(x, y + 3 + line as u16, r.width, 1));
            }
        }
        y += h;
    }
    if app.wide {
        agent_detail(f, app, Rect::new(area.x, y, area.width, area.bottom() - y));
    }
}
