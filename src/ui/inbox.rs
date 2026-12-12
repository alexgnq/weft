use super::*;
use crate::board::inbox::Target;
use crate::engine::{SessionView, View};

fn session_name(s: &SessionView) -> &str {
    if s.label.is_empty() {
        &s.short
    } else {
        &s.label
    }
}

fn change_session(view: &View, m: &MissionView) -> String {
    let id = m
        .asking()
        .and_then(|b| view.pane(b))
        .map_or(&m.m.session, |p| &p.session);
    view.sessions
        .iter()
        .find(|s| s.id == *id)
        .map(|s| session_name(s).to_string())
        .unwrap_or_else(|| crate::rex::short_id(id))
}

pub(super) fn draw(f: &mut Frame, app: &mut App, area: Rect, selected: usize) {
    let view = &app.view;
    let count = view.needs_count();
    if count == 0 {
        resting(f, view, &mut app.graphics, area);
        return;
    }
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    let dock = if app.wide && body.height >= 16 {
        body.height / 3
    } else {
        0
    };
    let row_h = if body.height - dock >= 12 { 3 } else { 2 };
    let capacity = usize::from((body.height - dock) / row_h);
    let start = (selected + 1).saturating_sub(capacity);
    let has_changes = view
        .inbox
        .iter()
        .skip(start)
        .take(capacity)
        .any(|i| matches!(i.target, Target::Change(_)));
    let graph_w = if area.width >= 100 && has_changes {
        (area.width / 3).min(48)
    } else {
        0
    };
    let graph_x = area.right() - graph_w;
    let caption = format!("  Inbox   ·   oldest first     {} of {count}", selected + 1);
    f.render_widget(Span::styled(caption, Style::new().fg(TEXT).bold()), head);
    if graph_w > 0 && head.height > 0 {
        map::axis(f, Rect::new(graph_x, head.y, graph_w, 1));
    }
    let now = now_ms();
    let mut y = body.y;
    for (i, item) in view.inbox.iter().enumerate().skip(start).take(capacity) {
        let on = i == selected;
        let bg = if on {
            BG_SELECTED
        } else if i % 2 == 0 {
            BG_SURFACE
        } else {
            BG_BASE
        };
        let band = Rect::new(area.x, y, area.width, row_h);
        f.render_widget(Block::new().style(Style::new().bg(bg)), band);
        let (request, session, title, context, color) = match item.target {
            Target::Change(index) => {
                let m = &view.missions[index];
                if graph_w > 0 {
                    map::strands(
                        f,
                        &mut app.graphics,
                        Rect::new(graph_x, y, graph_w, row_h),
                        map::weave(m),
                        bg,
                    );
                }
                let reason = match m.status.stage {
                    Stage::Verdicts if map::weave(m).decisions[2] > 0 => "Decide on findings",
                    _ if m.implementer.as_deref() == Some("blocked") => "Builder asks",
                    _ if m.reviewer.as_deref() == Some("blocked") => "Reviewer asks",
                    _ => m.status.needs.as_deref().unwrap_or_default(),
                };
                let color = match m.status.stage {
                    Stage::Ready | Stage::Merged => GREEN,
                    Stage::Verdicts => PURPLE,
                    Stage::Fixing
                        if m.pr.as_ref().is_some_and(|p| p.failing()) && m.asking().is_none() =>
                    {
                        RED
                    }
                    _ => AMBER,
                };
                let message = m
                    .asking()
                    .and_then(|b| view.pane(b))
                    .and_then(|p| p.msg.clone());
                let context = message.unwrap_or_else(|| match &m.pr {
                    Some(p) => format!("{} #{}", p.repo, p.number),
                    None => m.m.repo.clone(),
                });
                (reason, change_session(view, m), &m.m.title, context, color)
            }
            Target::Agent(si, gi) => {
                let s = &view.sessions[si];
                let g = &s.groups[gi];
                let message = g
                    .agent
                    .as_ref()
                    .and_then(|a| a.msg.clone())
                    .unwrap_or_default();
                (
                    "Agent asks",
                    session_name(s).into(),
                    &g.name,
                    message,
                    AMBER,
                )
            }
            Target::Pr(si, gi, ci) => {
                let s = &view.sessions[si];
                let g = &s.groups[gi];
                let p = &g.cards[ci].pr;
                let context = format!("{} #{} · {}", p.repo, p.number, g.name);
                ("CI failed", session_name(s).into(), &p.title, context, RED)
            }
        };
        let age = waited(Some(item.since), now);
        let pin = if on { "◆" } else { "◇" };
        let age_col = Rect::new(area.x, y, area.width.min(10), row_h);
        let mut marks = vec![Line::from(Span::styled(
            format!("{age:>6} {pin}"),
            Style::new().fg(color).bold(),
        ))];
        if i + 1 < count {
            marks.extend((1..row_h).map(|_| Line::from(faint("       │"))));
        }
        f.render_widget(Paragraph::new(marks), age_col);
        let right = if matches!(item.target, Target::Change(_)) {
            graph_x
        } else {
            area.right()
        };
        let room = right.saturating_sub(age_col.right());
        let action_w = (room / 2).min(21);
        let w = action_w.saturating_sub(1) as usize;
        let action = vec![
            Line::from(Span::styled(
                trunc(request, w),
                Style::new().fg(color).bold(),
            )),
            Line::from(dim(trunc(&session, w))),
        ];
        f.render_widget(
            Paragraph::new(action),
            Rect::new(age_col.right(), y, action_w, 2),
        );
        let w = (room - action_w).saturating_sub(1) as usize;
        let subject = vec![
            Line::from(Span::styled(
                trunc(title, w),
                Style::new().fg(if on { TEXT } else { TEXT_SOFT }).bold(),
            )),
            Line::from(dim(trunc(&context, w))),
        ];
        f.render_widget(
            Paragraph::new(subject),
            Rect::new(age_col.right() + action_w, y, room - action_w, 2),
        );
        y += row_h;
    }
    if dock > 0 {
        detail(f, app, Rect::new(area.x, y, area.width, area.bottom() - y));
    }
}

fn resting(f: &mut Frame, view: &View, graphics: &mut Option<graphics::Graphics>, area: Rect) {
    let [head, body] = Layout::vertical([Constraint::Length(4), Constraint::Min(0)]).areas(area);
    let title = Span::styled(
        "  Inbox is empty. Nothing needs you.",
        Style::new().fg(ACCENT).bold(),
    );
    f.render_widget(Paragraph::new(vec![Line::raw(""), Line::from(title)]), head);
    let mut work = Vec::new();
    for m in &view.missions {
        if matches!(
            m.status.stage,
            Stage::Building | Stage::Fixing | Stage::Review
        ) {
            let agent = [&m.m.implementer, &m.m.reviewer]
                .iter()
                .filter_map(|r| r.block.as_ref().and_then(|b| view.pane(b)))
                .find(|p| p.status.as_deref() == Some("working"));
            let message = agent.and_then(|p| p.msg.as_deref()).unwrap_or(&m.m.repo);
            work.push((
                m.status.stage.label(),
                &m.m.title,
                change_session(view, m),
                message,
                Some(m),
            ));
        }
    }
    for s in &view.sessions {
        for g in &s.groups {
            if let Some(a) = &g.agent
                && a.status.as_deref() == Some("working")
                && !view.missions.iter().any(|m| {
                    !m.m.closed_out
                        && (m.m.implementer.block.as_ref() == Some(&a.block)
                            || m.m.reviewer.block.as_ref() == Some(&a.block))
                })
            {
                work.push((
                    "Working",
                    &g.name,
                    session_name(s).into(),
                    a.msg.as_deref().unwrap_or(""),
                    None,
                ));
            }
            for c in &g.cards {
                if c.pr.pending()
                    && !view
                        .missions
                        .iter()
                        .any(|m| m.m.pr.as_ref() == Some(&c.pr.url))
                {
                    work.push((
                        "CI running",
                        &c.pr.title,
                        session_name(s).into(),
                        &c.pr.repo,
                        None,
                    ));
                }
            }
        }
    }
    if work.is_empty() || body.height == 0 {
        f.render_widget(dim("  No work in progress."), body);
        return;
    }
    let graph_w = if area.width >= 100 && work.iter().any(|row| row.4.is_some()) {
        area.width / 3
    } else {
        0
    };
    let text_w = area.width - graph_w;
    let caption = format!("  In progress · {}", work.len());
    f.render_widget(
        section_heading(&caption, None, text_w as usize, BG_BASE),
        Rect::new(body.x, body.y, text_w, 1),
    );
    if graph_w > 0 {
        map::axis(f, Rect::new(body.x + text_w, body.y, graph_w, 1));
    }
    let mut y = body.y + 1;
    for (stage, title, session, message, change) in work {
        if body.bottom() - y < 2 {
            break;
        }
        let label = Span::styled(format!("  {stage:<13}"), Style::new().fg(CYAN));
        let name = Span::styled(
            format!("  {:<13}", trunc(&session, 11)),
            Style::new().fg(DIM),
        );
        let lines = vec![
            Line::from(vec![label, soft(title)]),
            Line::from(vec![name, dim(message)]),
        ];
        f.render_widget(Paragraph::new(lines), Rect::new(body.x, y, text_w, 2));
        if graph_w > 0
            && let Some(m) = change
        {
            map::strands(
                f,
                graphics,
                Rect::new(body.x + text_w, y, graph_w, 2),
                map::weave(m),
                BG_BASE,
            );
        }
        y += 3;
        if y >= body.bottom() {
            break;
        }
    }
}
