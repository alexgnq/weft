use super::*;
use crate::app::{F_BRANCH, F_IMPL, F_REPO, F_REVIEW, F_SOURCE, F_TITLE, Form};

fn field(form: &Form, i: usize, hint: &str, width: u16) -> Line<'static> {
    let item = &form.fields[i];
    let active = i == form.at;
    let bg = if active { BG_SELECTED } else { BG_BASE };
    let room = width.saturating_sub(12) as usize;
    let mut spans = vec![
        Span::styled(if active { "▎ " } else { "  " }, Style::new().fg(ACCENT)),
        Span::styled(format!("{:<8}", item.label), Style::new().fg(if active { ACCENT } else { DIM })),
    ];
    if item.text.is_empty() {
        if active {
            spans.push(Span::styled("▏", Style::new().fg(ACCENT)));
        }
        spans.push(dim(trunc(hint, room)));
    } else {
        let value = if active { tail(&item.text, room) } else { &item.text };
        let style = if active || i == F_TITLE { Style::new().fg(TEXT).bold() } else { Style::new().fg(TEXT_SOFT) };
        spans.push(Span::styled(trunc(value, room), style));
        if active {
            spans.push(Span::styled("▏", Style::new().fg(ACCENT)));
        }
    }
    pad_line(spans, width as usize, bg)
}

fn agent(f: &mut Frame, app: &App, form: &Form, i: usize, family: &str, r: Rect) {
    let item = &form.fields[i];
    let active = i == form.at;
    let bg = if active { BG_SELECTED } else { BG_SURFACE };
    let color = if i == F_IMPL { ACCENT } else { PURPLE };
    let mut header = vec![Span::styled(format!("     {}  ", item.label), Style::new().fg(color).bold()), dim(family)];
    if i == F_REVIEW {
        header.push(soft(if form.reviewer_touched { "  ·  manual" } else { "  ·  auto" }));
    }
    let value = trunc(&item.text, r.width.saturating_sub(8) as usize);
    let choose = active && !item.choices.is_empty();
    let selection = Line::from(vec![
        Span::styled(if choose { "   ‹ " } else { "     " }, Style::new().fg(ACCENT)),
        Span::styled(value, Style::new().fg(TEXT).bold()),
        Span::styled(if choose { " ›" } else { "" }, Style::new().fg(ACCENT)),
    ]);
    let pad = r.height.saturating_sub(2) / 2;
    let mut lines = vec![Line::raw(""); pad as usize];
    lines.extend([Line::from(header), selection]);
    f.render_widget(Paragraph::new(lines).style(Style::new().bg(bg)), r);
    if r.width >= 5 && r.height > 0 {
        let slot = Rect::new(r.x + 1, r.y + pad, 2, 1);
        if app.graphics.is_some() {
            graphics::place(f.buffer_mut(), slot, AgentKind::from_name(Some(&item.text)).image_id(), bg);
        } else {
            f.render_widget(Span::styled(if i == F_IMPL { "✦" } else { "◎" }, Style::new().fg(color)), slot);
        }
    }
}

pub(super) fn draw(f: &mut Frame, app: &App, form: &Form, area: Rect) {
    let settings = &app.view.settings;
    let value = |i: usize| form.fields[i].text.trim();
    let source = value(F_SOURCE);
    let title = value(F_TITLE);
    let automatic = value(F_BRANCH).is_empty();
    let branch = if !automatic {
        value(F_BRANCH).to_string()
    } else if title.is_empty() {
        "From the title".into()
    } else {
        crate::mission::branch_for(title, Some(source))
    };
    let family = |i| crate::settings::family(value(i).split_once(':').map_or(value(i), |(_, model)| model));
    let (builder, reviewer) = (family(F_IMPL), family(F_REVIEW));
    let short = area.height < 27;
    let inset = if area.width >= 90 { 3 } else { 1 };
    let w = area.width.saturating_sub(2 * inset).min(120);
    let h = area.height.min(32);
    let page = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    let [head, name, origin, pair, rationale, next, foot] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Min(5),
        Constraint::Length(if short { 2 } else { 4 }),
        Constraint::Length(2),
        Constraint::Length(if short { 4 } else { 5 }),
        Constraint::Length(2),
    ])
    .areas(page);
    f.render_widget(
        Line::from(vec![
            Span::styled(" ≋ Weft ", Style::new().fg(BG_BASE).bg(ACCENT).bold()),
            dim("  /  "),
            Span::styled("New change", Style::new().fg(TEXT).bold()),
            dim("    Draft only"),
        ]),
        head,
    );
    f.render_widget(field(form, F_TITLE, "What should change?", w), name);
    let [dest, _, context] = Layout::horizontal([
        Constraint::Percentage(if w >= 86 { 60 } else { 100 }),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(origin);
    let mut lines = vec![section_heading("Workspace", None, dest.width as usize, BG_BASE)];
    for (i, hint) in
        [(F_REPO, "owner/name"), (F_BRANCH, branch.as_str()), (F_SOURCE, "Issue link or ticket key (optional)")]
    {
        if origin.height >= 8 {
            lines.push(Line::raw(""));
        }
        lines.push(field(form, i, hint, dest.width));
    }
    lines.push(Line::from(dim(if automatic {
        "  Branch follows title and source."
    } else {
        "  Custom branch. Clear to use the title."
    })));
    f.render_widget(Paragraph::new(lines), dest);
    if context.width > 0 {
        let (heading, body) = match &form.issue {
            Some(i) => {
                let label = if source == i.url {
                    format!("{}#{}  ·  @{}", i.repo, i.number, i.author)
                } else {
                    format!("Original issue #{}  ·  {}", i.number, i.repo)
                };
                (label, i.body.trim())
            }
            None => {
                ("Brief".into(), "Describe why the change matters, what to build and how to check it in the editor.")
            }
        };
        let mut text = vec![Line::from(Span::styled(heading, Style::new().fg(ACCENT).bold())), Line::raw("")];
        text.extend(
            body.lines()
                .filter(|line| origin.height >= 14 || !line.trim().is_empty())
                .take(origin.height as usize)
                .map(|line| Line::from(soft(line))),
        );
        let padding = if origin.height >= 8 { 1 } else { 0 };
        f.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: true })
                .block(Block::new().style(Style::new().bg(BG_SURFACE)).padding(Padding::new(2, 2, padding, 1))),
            context,
        );
    }
    let [a, flow, b] =
        Layout::horizontal([Constraint::Percentage(47), Constraint::Length(5), Constraint::Min(1)]).areas(pair);
    agent(f, app, form, F_IMPL, builder, a);
    agent(f, app, form, F_REVIEW, reviewer, b);
    f.render_widget(Paragraph::new(vec![Line::raw(""), Line::from(dim(" ──→ "))]), flow);
    let (why, color) = if builder == "other" || reviewer == "other" {
        ("Unknown model family. Check the pairing.", AMBER)
    } else if builder == reviewer {
        ("Same model family. Choose another reviewer for a second perspective.", AMBER)
    } else if form.reviewer_touched {
        ("You chose a reviewer from a different model family.", DIM)
    } else {
        ("Auto-picked a different model family for an independent review.", PURPLE)
    };
    f.render_widget(Span::styled(format!("  {why}"), Style::new().fg(color)), rationale);
    let review = if settings.auto_review && settings.max_rounds > 0 {
        format!("On PR   Review starts automatically. Pass limit: {}.", settings.max_rounds)
    } else {
        "On PR   Press r to start a review.".into()
    };
    let mut steps = vec![
        Line::from(vec![keycap("ctrl-s"), soft("  Open the brief in your editor. No agent starts yet.")]),
        Line::from(soft("  Confirm   Create the worktree and start the builder in a new window.")),
        Line::from(soft(format!("    {review}"))),
    ];
    if let Some((message, true, at)) = &app.toast
        && at.elapsed().as_secs() < 5
    {
        steps.push(Line::from(Span::styled(format!("  {message}"), Style::new().fg(RED).bold())));
    }
    f.render_widget(Paragraph::new(steps), next);
    let action = if form.fields[form.at].choices.is_empty() { ("ctrl-u", "clear") } else { ("← →", "choose") };
    f.render_widget(
        modal_footer(&[("ctrl-s", "edit brief"), ("tab", "next"), action, ("esc", "cancel")], w as usize),
        foot,
    );
}
