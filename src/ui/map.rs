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
        let label = if r.width < 32 && pct == 6 { "New" } else { label };
        let x = r.x + (r.width * pct / 100).saturating_sub(label.len() as u16 / 2);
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
        mark(at(52) + i * 2 + 1 - loops, upper, "↻", PURPLE);
    }
    let [fix, drop, pending] = data.decisions;
    for (i, (n, glyph, color)) in [(fix, "✓", GREEN), (drop, "×", RED), (pending, "?", AMBER)].into_iter().enumerate()
    {
        if n > 0 {
            mark(at(52) + i as u16 * 2 - 2, lower, glyph, color);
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

pub(super) fn changes(f: &mut Frame, app: &mut App, area: Rect) {
    let rows = app.mission_rows();
    let selected = rows.iter().enumerate().filter(|(_, r)| r.selectable()).nth(app.selected_index()).unwrap().0;
    let dock = if app.wide { (area.height / 3).clamp(7, 12) } else { 0 };
    let row_h = if area.height - dock >= 24 { 3 } else { 2 };
    let heights: Vec<_> = rows.iter().map(|r| if r.selectable() { row_h } else { 1 }).collect();
    let h = (area.height - dock).min(heights.iter().copied().fold(0, u16::saturating_add));
    let graph_w = (area.width * 35 / 100).clamp(26, 48);
    let right_w = (area.width * 28 / 100).min(44);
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
                Rect::new(area.x, y, left_w, 1),
            );
            y += 1;
        }
    }
    axis(f, Rect::new(graph_x, area.y, graph_w, 1));
    let mut alternate = rows[..start].iter().filter(|r| r.selectable()).count() % 2 != 0;
    for (i, row) in rows.iter().enumerate().skip(start) {
        let height = heights[i];
        if y + height > area.y + h {
            break;
        }
        let band = Rect::new(area.x, y, area.width, height);
        let graph = Rect::new(graph_x, y, graph_w, height);
        if let Row::Heading(title) = row {
            f.render_widget(Span::styled(format!("  {}", title.to_uppercase()), Style::new().fg(DIM).bold()), band);
        } else if let Row::Mission(index) = row {
            let m = &app.view.missions[*index];
            let data = weave(m);
            let on = i == selected;
            let bg = if on {
                BG_SELECTED
            } else if alternate {
                BG_SURFACE
            } else {
                BG_BASE
            };
            alternate = !alternate;
            f.render_widget(Block::new().style(Style::new().bg(bg)), band);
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
            let mut state = vec![mission_stage_pill(m)];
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
            let action =
                if text.width() > right.width as usize && m.status.stage == Stage::Verdicts && data.decisions[2] > 0 {
                    format!("{} pending", data.decisions[2])
                } else {
                    trunc(text, right.width as usize)
                };
            let action = Span::styled(action, Style::new().fg(color));
            f.render_widget(Paragraph::new(vec![Line::from(state), Line::from(action)]), right);
            strands(f, &mut app.graphics, graph, data, bg);
        }
        y += height;
    }
    if dock > 0 {
        detail(f, app, Rect::new(area.x, y, area.width, area.bottom() - y));
    }
}

fn duration(f: &mut Frame, graphics: &mut Option<graphics::Graphics>, r: Rect, since: i64, status: &str, bg: Color) {
    let color = match status {
        "blocked" => AMBER,
        "working" => CYAN,
        "error" => RED,
        "done" => ACCENT,
        _ => DIM,
    };
    let elapsed = now_ms().saturating_sub(since).clamp(0, 3_600_000);
    let start = r.width - ((elapsed * i64::from(r.width) + 3_599_999) / 3_600_000) as u16;
    if let Some(g) = graphics {
        let id = g.ribbon(r.width, start, &[], color);
        graphics::place(f.buffer_mut(), r, id, bg);
    } else {
        f.render_widget(
            Line::from(vec![
                Span::styled("─".repeat(start as usize), Style::new().fg(BORDER)),
                Span::styled("━".repeat((r.width - start) as usize), Style::new().fg(color)),
            ]),
            r,
        );
    }
}

/// Pack a session's agents across the screen. PRs remain individually selectable
/// and follow their owner in keyboard order, even when a tile has to scroll.
pub(super) fn agents(f: &mut Frame, app: &mut App, area: Rect) {
    let cols = (area.width / 46).clamp(1, 4) as usize;
    let rows = app.agent_rows();
    let selected = rows.iter().enumerate().filter(|(_, r)| r.selectable()).nth(app.selected_index()).unwrap().0;
    let mut bands: Vec<Vec<std::ops::Range<usize>>> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let mut band = Vec::new();
        if matches!(rows[i], Row::Agent(..)) {
            while band.len() < cols && matches!(rows.get(i), Some(Row::Agent(..))) {
                let start = i;
                i += 1;
                while matches!(rows.get(i), Some(Row::Card(..))) {
                    i += 1;
                }
                band.push(start..i);
            }
        } else {
            band.push(i..i + 1);
            i += 1;
        }
        bands.push(band);
    }
    let current = bands.iter().position(|b| b.iter().any(|tile| tile.contains(&selected))).unwrap();
    let available = if app.wide { area.height - (area.height / 3).min(13) } else { area.height };
    let heights: Vec<_> = bands
        .iter()
        .map(|b| {
            if rows[b[0].start].selectable() {
                (4 + b.iter().map(|tile| tile.len().saturating_sub(1)).max().unwrap_or(0).min(4)) as u16
            } else {
                1
            }
        })
        .collect();
    let w = area.width / cols as u16;
    let mut y = area.y;
    for (idx, band) in bands.iter().enumerate().skip(offset(&heights, current, available)) {
        let h = heights[idx];
        if y + h > area.y + available {
            break;
        }
        for (col, tile) in band.iter().enumerate() {
            let x = area.x + col as u16 * w;
            match &rows[tile.start] {
                Row::Heading(s) => {
                    let legend = (idx == 0).then(|| dim("Time in state  ·  last hour  "));
                    f.render_widget(
                        section_heading(&format!("  {s}"), legend, area.width as usize, BG_BASE),
                        Rect::new(x, y, area.width, 1),
                    );
                }
                Row::Note(s) => {
                    f.render_widget(dim(format!("  {s}")), Rect::new(x, y, area.width, 1));
                }
                Row::Agent(si, gi) => {
                    let group = &app.view.sessions[*si].groups[*gi];
                    let pane = group.agent.as_ref();
                    let status =
                        pane.and_then(|p| p.status.as_deref()).unwrap_or(if group.ended { "ended" } else { "idle" });
                    let on = tile.contains(&selected);
                    let bg = if on { BG_SELECTED } else { BG_SURFACE };
                    let r = Rect::new(x, y, w - 1, h - 1);
                    f.render_widget(Block::new().style(Style::new().bg(bg)), r);
                    let mut header = vec![state_glyph(app, Some(status)), soft(format!(" {status}  "))];
                    if let Some(a) = pane {
                        header.push(dim(waited(a.since, now_ms())));
                    }
                    let provider = group.app.as_deref().unwrap_or("terminal");
                    let text = vec![
                        Line::from(header),
                        Line::from(Span::styled(trunc(&group.name, (w - 5) as usize), Style::new().fg(TEXT).bold())),
                        Line::from(Span::styled(
                            trunc(pane.and_then(|p| p.msg.as_deref()).unwrap_or(""), (w - 5) as usize),
                            Style::new().fg(if status == "blocked" { AMBER } else { DIM }),
                        )),
                    ];
                    let inner = Rect::new(x + 2, y, w - 4, 3);
                    f.render_widget(Paragraph::new(text), inner);
                    let provider = trunc(provider, 12);
                    let brand = Rect::new(r.right() - 2 - provider.width() as u16, y, provider.width() as u16, 1);
                    f.render_widget(dim(provider), brand);
                    if app.graphics.is_some() {
                        let id = AgentKind::from_name(group.app.as_deref()).image_id();
                        graphics::place(f.buffer_mut(), Rect::new(brand.x - 3, y, 2, 1), id, bg);
                    }
                    if let Some(since) = pane.and_then(|p| p.since) {
                        duration(f, &mut app.graphics, Rect::new(x + 19, y, (w - 37).min(48), 1), since, status, bg);
                    }
                    if on {
                        f.buffer_mut()[(x, y + 1)].set_symbol("▎").set_fg(ACCENT);
                    }
                    let skip = if on { (selected - tile.start).saturating_sub((h - 4) as usize) } else { 0 };
                    for (line, n) in tile.clone().skip(1 + skip).take((h - 4) as usize).enumerate() {
                        let active = n == selected;
                        let row_bg = if active { BG_ELEVATED } else { bg };
                        let card = row_text(
                            app,
                            &rows[n],
                            r.width as usize,
                            active,
                            true,
                            row_bg,
                            false,
                            false,
                            n + 1 == tile.end,
                        );
                        f.render_widget(Paragraph::new(card), Rect::new(x, y + 3 + line as u16, r.width, 1));
                    }
                }
                _ => unreachable!(),
            }
        }
        y += h;
    }
    if app.wide {
        agent_detail(f, app, Rect::new(area.x, y, area.width, area.bottom() - y));
    }
}
