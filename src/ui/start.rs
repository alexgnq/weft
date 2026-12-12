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
        let value = if active {
            tail(&item.text, room).to_string()
        } else if i == F_SOURCE && item.text.width() > room && item.text.starts_with("https://github.com/") {
            trunc(item.text.trim_start_matches("https://github.com/"), room)
        } else if i == F_SOURCE && item.text.width() > room {
            format!("…{}", tail(&item.text, room.saturating_sub(1)))
        } else {
            trunc(&item.text, room)
        };
        let style = if active || i == F_TITLE { Style::new().fg(TEXT).bold() } else { Style::new().fg(TEXT_SOFT) };
        spans.push(Span::styled(value, style));
        if active {
            spans.push(Span::styled("▏", Style::new().fg(ACCENT)));
        }
    }
    pad_line(spans, width as usize, bg)
}

fn agent(f: &mut Frame, has_graphics: bool, form: &Form, i: usize, family: &str, r: Rect) {
    let item = &form.fields[i];
    let active = i == form.at;
    let bg = if active { BG_SELECTED } else { BG_SURFACE };
    let color = if i == F_IMPL { ACCENT } else { PURPLE };
    let label = format!("     {}  ", item.label);
    let mode = if form.reviewer_touched { "manual" } else { "auto" };
    let compact = i == F_REVIEW && label.width() + family.width() + 5 + mode.width() > r.width as usize;
    let mut header = vec![Span::styled(label, Style::new().fg(color).bold())];
    if !compact {
        header.push(dim(family));
    }
    if i == F_REVIEW {
        header.push(soft(if compact { mode.to_string() } else { format!("  ·  {mode}") }));
    }
    let value = trunc(&item.text, r.width.saturating_sub(8) as usize);
    let choose = active && !item.choices.is_empty();
    let selection = Line::from(vec![
        Span::styled(if choose { "   ‹ " } else { "     " }, Style::new().fg(ACCENT)),
        Span::styled(value, Style::new().fg(TEXT).bold()),
        Span::styled(if choose { " ›" } else { "" }, Style::new().fg(ACCENT)),
    ]);
    let pad = r.height.saturating_sub(2) / 2;
    let body = Rect::new(r.x, r.y + pad, r.width, r.height.min(2));
    f.render_widget(Paragraph::new(vec![Line::from(header), selection]).style(Style::new().bg(bg)), body);
    if r.width >= 5 && r.height > 0 {
        let slot = Rect::new(r.x + 1, r.y + pad, 2, 1);
        if has_graphics {
            graphics::place(f.buffer_mut(), slot, AgentKind::from_name(Some(&item.text)).image_id(), bg);
        } else {
            f.render_widget(Span::styled(if i == F_IMPL { "✦" } else { "◎" }, Style::new().fg(color)), slot);
        }
    }
}

pub(super) fn draw(
    f: &mut Frame,
    form: &Form,
    settings: &crate::settings::Settings,
    graphics: &mut Option<graphics::Graphics>,
    area: Rect,
) {
    let value = |i: usize| form.fields[i].text.trim();
    let source = value(F_SOURCE);
    let title = value(F_TITLE);
    let branch =
        if title.is_empty() { "From the title".into() } else { crate::mission::branch_for(title, Some(source)) };
    let family = |i| crate::settings::family(value(i).split_once(':').map_or(value(i), |(_, model)| model));
    let (builder, reviewer) = (family(F_IMPL), family(F_REVIEW));
    let short = area.height < 27;
    let spacious = area.height >= 34;
    let w = area.width.saturating_sub(4).min(128);
    let h = area.height.min(34);
    let page = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    let [head, name, origin, _, pairing, _, next, foot] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Min(5),
        Constraint::Length(1),
        Constraint::Length(if spacious {
            6
        } else if short {
            3
        } else {
            4
        }),
        Constraint::Length(1),
        Constraint::Length(4),
        Constraint::Length(1),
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
    let error = |field, width| form.error.as_ref().filter(|(i, _)| *i == field).map(|(_, message)| {
        Line::styled(trunc(&format!("  {message}"), width), Style::new().fg(RED).bold())
    });
    if let Some(line) = error(F_TITLE, w as usize) {
        f.render_widget(line, Rect::new(name.x, name.y + 1, w, 1));
    }
    let left = if w >= 88 { (w / 2).max(56) } else { w };
    let [dest, _, context] = Layout::horizontal([
        Constraint::Length(left),
        Constraint::Length(if left == w { 0 } else { 2 }),
        Constraint::Min(0),
    ])
    .areas(origin);
    let auto = (settings.auto_review && settings.max_rounds > 0).then_some(settings.max_rounds);
    let repo_error = error(F_REPO, dest.width as usize);
    let preview = dest.height >= 10 + u16::from(repo_error.is_some()) && dest.width >= 34;
    let [fields, future] = Layout::vertical([
        Constraint::Min(4),
        Constraint::Length(if !preview {
            0
        } else if spacious {
            8
        } else {
            6
        }),
    ])
    .areas(dest);
    let mut lines = vec![section_heading("Workspace", None, dest.width as usize, BG_BASE)];
    for (i, hint) in
        [(F_REPO, "owner/name"), (F_BRANCH, branch.as_str()), (F_SOURCE, "Issue link or ticket key (optional)")]
    {
        if fields.height >= 7 && !(i == F_BRANCH && repo_error.is_some()) {
            lines.push(Line::raw(""));
        }
        lines.push(field(form, i, hint, dest.width));
        if i == F_REPO && let Some(line) = repo_error.clone() {
            lines.push(line);
        }
    }
    f.render_widget(Paragraph::new(lines), fields);
    if preview {
        let cols = future.width.min(48);
        let x = future.x + (future.width - cols) / 2;
        let y = future.y + if spacious { 2 } else { 1 };
        f.render_widget(section_heading("Preview", None, future.width as usize, BG_BASE), future);
        map::axis(f, Rect::new(x, y, cols, 1));
        let path = graphics::Weave {
            preview: true,
            started: false,
            pr: false,
            passes: auto.unwrap_or(1),
            decisions: [0; 3],
            ci: graphics::Check::Unknown,
            ready: false,
            closed: false,
        };
        let rows = if spacious && graphics.is_some() { 4 } else { 3 };
        map::strands(f, graphics, Rect::new(x, y + 1, cols, rows), path, BG_BASE);
    }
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
                .filter(|line| origin.height >= 15 || !line.trim().is_empty())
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
    f.render_widget(Block::new().style(Style::new().bg(BG_SURFACE)), pairing);
    let [pair, rationale] = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(pairing);
    let pair_width = pair.width.min(87);
    let controls = Rect::new(pair.x + (pair.width - pair_width) / 2, pair.y, pair_width, pair.height);
    let [a, flow, b] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(7), Constraint::Fill(1)]).areas(controls);
    agent(f, graphics.is_some(), form, F_IMPL, builder, a);
    agent(f, graphics.is_some(), form, F_REVIEW, reviewer, b);
    f.render_widget(
        Span::styled(" ────→ ", Style::new().fg(ACCENT)),
        Rect::new(flow.x, flow.y + pair.height / 2, flow.width, 1),
    );
    let (why, color) = if builder == "other" || reviewer == "other" {
        ("Unknown model family. Check the pairing.", AMBER)
    } else if builder == reviewer {
        ("Same model family. Choose another reviewer for a second perspective.", AMBER)
    } else if form.reviewer_touched {
        ("You chose a reviewer from a different model family.", DIM)
    } else {
        ("Auto-picked a different model family for review.", PURPLE)
    };
    f.render_widget(Line::styled(why, Style::new().fg(color)).centered(), rationale);
    let review = if let Some(limit) = auto {
        format!("Automatic review. Pass limit: {limit}.")
    } else {
        "Press r to start a review.".into()
    };
    let mut steps = vec![
        kv("  Brief", vec![soft("Opens in your editor. No agent starts yet.")]),
        kv("  Confirm", vec![soft("New worktree. Builder starts in a new window.")]),
        kv("  On PR", vec![soft(review)]),
    ];
    if form.saving {
        steps.push(Line::from(soft("  Writing the brief…")));
    }
    f.render_widget(Paragraph::new(steps), next);
    let action = if form.fields[form.at].choices.is_empty() { ("ctrl-u", "clear") } else { ("← →", "choose") };
    let edit = if w < 61 { "edit" } else { "edit brief" };
    f.render_widget(
        modal_footer(&[("ctrl-s", edit), ("tab", "next"), action, ("esc", "cancel")], w as usize),
        foot,
    );
}
