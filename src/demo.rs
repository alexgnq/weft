//! `rexo --demo`: Weft with made-up changes, agents and issues, touching neither Rex nor
//! GitHub. `rexo --demo-html <dir>` writes the main screens as HTML, for screenshots.

use crate::app::App;
use crate::board::{Card, Column, Group, Pane};
use crate::engine::{MissionView, SessionView, View, now_ms};
use crate::github::{Issue, Pr};
use crate::mission::{self, Facts, Judged, Mission, Note, Role, Waiting};
use crate::rounds::{Comment, Thread, Verdict};
use crate::settings::Settings;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

const MIN: i64 = 60_000;

fn pr(repo: &str, n: u64, title: &str, checks: Option<&str>, threads: usize) -> Pr {
    Pr {
        url: format!("https://github.com/{repo}/pull/{n}"),
        number: n,
        repo: repo.into(),
        title: title.into(),
        state: "OPEN".into(),
        checks: checks.map(String::from),
        open_threads: threads,
        head: Some(format!("{n:x}a1b2c3")),
        created_at: Some(format!("2026-12-1{}T09:00:00Z", n % 10)),
        ..Default::default()
    }
}

fn thread(id: &str, path: &str, line: u64, who: &str, body: &str) -> Thread {
    Thread {
        id: id.into(),
        path: Some(path.into()),
        line: Some(line),
        comments: vec![Comment { author: who.into(), body: body.into(), url: Some(format!("https://github.com/acme/billing-api/pull/467#discussion_{id}")) }],
        ..Default::default()
    }
}

fn pane(block: &str, name: &str, app: &str, status: &str, msg: Option<&str>, ago: i64) -> Pane {
    Pane {
        block: block.into(),
        session: "s1".into(),
        status: Some(status.into()),
        app: Some(app.into()),
        msg: msg.map(String::from),
        name: name.into(),
        cwd: Some(format!("~/.worktrees/billing-api/{block}")),
        branch: Some(block.into()),
        since: Some(now_ms() - ago * MIN),
        local: true,
        ..Default::default()
    }
}

fn mission(id: &str, title: &str, repo: &str, n: Option<u64>, round: u32) -> Mission {
    let name = repo.split('/').nth(1).unwrap();
    Mission {
        id: id.into(),
        title: title.into(),
        repo: repo.into(),
        session: if repo == "acme/web" { "s2" } else { "s1" }.into(),
        branch: match n {
            Some(n) => format!("{n}-{id}"),
            None => id.into(),
        },
        base: "main".into(),
        worktree: format!("~/.worktrees/{name}/{id}"),
        brief: format!("~/.config/rex/orchestrator/briefs/{id}.md"),
        dispatched: true,
        round,
        implementer: Role { agent: "claude:opus".into(), block: Some(format!("{id}-impl")) },
        reviewer: Role { agent: "codex:gpt-6.2-sol".into(), block: (round > 0).then(|| format!("{id}-review")) },
        pr: n.map(|n| format!("https://github.com/{repo}/pull/{n}")),
        created_at: now_ms() - 90 * MIN,
        log: vec![Note { at: now_ms() - 80 * MIN, text: "Started with claude:opus".into() }],
        ..Default::default()
    }
}

pub fn view() -> View {
    let settings = Settings::default();

    // Retry webhooks: the review is in, two findings judged, one not.
    let retry_pr = pr("acme/billing-api", 467, "Retry webhook deliveries with backoff", Some("SUCCESS"), 3);
    let mut retry = mission("retry-webhooks", "Retry webhook deliveries", "acme/billing-api", Some(467), 1);
    retry.reviewed_head = retry_pr.head.clone();
    retry.verdicts.insert("t2".into(), Judged { verdict: Verdict::Keep, note: String::new(), sent: None });
    retry.verdicts.insert("t3".into(), Judged { verdict: Verdict::Drop, note: "the name matches the public API".into(), sent: None });
    retry.log.extend([
        Note { at: now_ms() - 52 * MIN, text: "PR opened: https://github.com/acme/billing-api/pull/467".into() },
        Note { at: now_ms() - 50 * MIN, text: "Review pass 1 started".into() },
        Note { at: now_ms() - 31 * MIN, text: "The reviewer finished".into() },
    ]);
    let retry_threads = vec![
        thread("t1", "src/retry.rs", 42, "octo-reviewer", "major: the backoff never caps, so a dead endpoint is retried every few seconds forever. Cap it at the delivery's expiry."),
        thread("t2", "src/retry.rs", 88, "octo-reviewer", "major: a 410 from the endpoint should stop retries for that subscription, not only this delivery."),
        thread("t3", "src/lib.rs", 12, "octo-reviewer", "minor: rename `go` to `deliver`: it says more."),
    ];

    let alerts_pr = pr("acme/billing-api", 470, "Usage alerts per plan", Some("PENDING"), 0);
    let mut alerts = mission("usage-alerts", "Usage alerts per plan", "acme/billing-api", Some(470), 2);
    alerts.waiting_on = Some(Waiting::Reviewer);

    let mut export = mission("export-rounding", "Fix export rounding for invoices", "acme/billing-api", None, 0);
    export.waiting_on = Some(Waiting::Implementer);

    let ledger_pr = pr("acme/ledger", 88, "Close the books per tenant timezone", Some("SUCCESS"), 0);
    let mut ledger = mission("ledger-timezones", "Close the books per tenant timezone", "acme/ledger", Some(88), 2);
    ledger.reviewed_head = ledger_pr.head.clone();

    let mut login = mission("sso-timeout", "SSO login times out on slow IdPs", "acme/web", Some(1204), 1);
    login.implementer.block = Some("login-impl".into());
    let login_pr = pr("acme/web", 1204, "Raise the SSO callback timeout", Some("FAILURE"), 0);
    login.reviewed_head = login_pr.head.clone();

    let mut draft = mission("dark-mode-charts", "Dark mode for usage charts", "acme/web", None, 0);
    draft.dispatched = false;
    draft.implementer.block = None;
    draft.log.clear();

    let mut merged = mission("invoice-pdf", "Invoice PDFs in the customer's language", "acme/billing-api", Some(455), 2);
    merged.closed_out = true;
    let mut merged_pr = pr("acme/billing-api", 455, "Invoice PDFs in the customer's language", Some("SUCCESS"), 0);
    merged_pr.state = "MERGED".into();

    // Build sessions first so every mission reads its live pane states from the same source of truth.
    let card = |p: &Pr, column, reason| Card { pr: p.clone(), column, reason, fixer: None };
    let g = |p: Pane, cards: Vec<Card>| Group { id: p.block.clone(), name: p.name.clone(), app: p.app.clone(), ended: false, agent: Some(p), cards };
    let billing = vec![
        g(pane("export-rounding-impl", "Fix export rounding for invoices", "claude-code", "blocked", Some("Allow edit to src/export/csv.rs?"), 6), vec![]),
        g(pane("retry-webhooks-impl", "Retry webhook deliveries", "claude-code", "idle", None, 31), vec![card(&retry_pr, Column::Review, None)]),
        g(pane("usage-alerts-review", "Review: usage alerts", "codex", "working", Some("Reading src/alerts/plan.rs"), 3), vec![]),
        g(pane("usage-alerts-impl", "Usage alerts per plan", "claude-code", "done", Some("READY https://github.com/acme/billing-api/pull/470"), 12), vec![card(&alerts_pr, Column::Review, None)]),
    ];
    let web = vec![g(pane("login-impl", "SSO login times out", "copilot", "idle", None, 18), vec![card(&login_pr, Column::Needs, Some("CI failed"))])];
    let sessions = vec![
        SessionView { id: "s1".into(), short: "a1b2c3".into(), label: "billing".into(), groups: billing, older: 2 },
        SessionView { id: "s2".into(), short: "d4e5f6".into(), label: "web".into(), groups: web, older: 0 },
    ];

    let pane_state = |block: &Option<String>, fallback: Option<&str>| -> Option<String> {
        let b = block.as_deref()?;
        sessions
            .iter()
            .flat_map(|s| &s.groups)
            .filter_map(|g| g.agent.as_ref())
            .find(|p| p.block == b)
            .and_then(|p| p.status.clone())
            .or_else(|| fallback.map(String::from))
    };

    let build_mv = |m: Mission, pr: Option<Pr>, threads: Vec<Thread>, impl_fb: Option<&str>, rev_fb: Option<&str>| -> MissionView {
        let implementer = pane_state(&m.implementer.block, impl_fb);
        let reviewer = pane_state(&m.reviewer.block, rev_fb);
        let status = mission::status(
            &m,
            &Facts {
                pr: pr.as_ref(),
                threads: &threads,
                implementer: implementer.as_deref(),
                reviewer: reviewer.as_deref(),
                auto_review: settings.auto_review,
                max_rounds: settings.max_rounds,
            },
        );
        MissionView { m, status, pr, threads, implementer, reviewer }
    };

    let now = now_ms();
    let first_seen = [
        (format!("findings:{}", retry_pr.url), now - 31 * MIN),
        (format!("ci:{}", login_pr.url), now - 18 * MIN),
        (format!("ready:{}", ledger_pr.url), now - 2 * MIN),
    ].into_iter().collect();
    let missions = vec![
        build_mv(merged, Some(merged_pr), vec![], None, None),
        build_mv(draft, None, vec![], None, None),
        build_mv(ledger, Some(ledger_pr), vec![], Some("done"), Some("done")),
        build_mv(export, None, vec![], None, None),
        build_mv(alerts, Some(alerts_pr.clone()), vec![], None, None),
        build_mv(login, Some(login_pr.clone()), vec![], None, Some("done")),
        build_mv(retry, Some(retry_pr.clone()), retry_threads, None, Some("done")),
    ];

    let inbox = crate::board::inbox::queue(&sessions, &missions, &first_seen, now);

    let issue = |repo: &str, n: u64, title: &str, labels: &[&str], ago: i64, body: &str| Issue {
        url: format!("https://github.com/{repo}/issues/{n}"),
        number: n,
        repo: repo.into(),
        title: title.into(),
        body: body.into(),
        labels: labels.iter().map(|s| s.to_string()).collect(),
        updated_at: chrono::DateTime::from_timestamp_millis(now_ms() - ago * MIN).unwrap().to_rfc3339(),
        author: "octo".into(),
    };
    let issues = vec![
        issue("acme/billing-api", 481, "Proration is off by a day for plans changed at midnight UTC", &["bug", "billing"], 40, "A customer on the Team plan upgraded at 00:00 UTC and was charged for an extra day.\n\nSteps:\n1. Change plan at midnight UTC\n2. Look at the next invoice\n\nExpected: the change counts from that day."),
        issue("acme/web", 1219, "Usage chart tooltips overflow on narrow screens", &["bug", "ui"], 180, "On a phone the tooltip runs off the right edge."),
        issue("acme/ledger", 93, "Export a tenant's ledger as CSV", &["feature"], 1440, "Finance wants a CSV per tenant and month."),
        issue("acme/billing-api", 476, "Webhook signatures should include a timestamp", &["security"], 2880, "Replay protection: sign the timestamp with the body."),
    ];
    View { own_session: Some("s1".into()), sessions, missions, issues, issues_state: String::new(), error: None, inbox, connected: true, settings }
}

fn hex(c: Color, default: &str) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Reset => default.into(),
        Color::Black => "#1a1b26".into(),
        Color::White | Color::Gray => "#c0caf5".into(),
        Color::DarkGray => "#565f89".into(),
        _ => default.into(),
    }
}

/// A frame as HTML: one <pre>, a <span> per run of cells that look alike.
fn html(buf: &Buffer, graphics: Option<&crate::graphics::Graphics>) -> String {
    let bg = hex(crate::ui::BG_BASE, "black");
    let fg = hex(crate::ui::TEXT, "white");
    let images = graphics.and_then(crate::graphics::Graphics::images);
    let mut overlays = String::new();
    let a = buf.area;
    let mut out = String::new();
    for y in a.y..a.y + a.height {
        let mut run = String::new();
        let mut cur: Option<(String, String, bool)> = None;
        let flush = |out: &mut String, run: &mut String, cur: &Option<(String, String, bool)>| {
            if let Some((fg, bg, bold)) = cur {
                let esc = run
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('\u{1}', "<i>")
                    .replace('\u{2}', "</i>")
                    .replace("&amp;amp;", "&amp;")
                    .replace("&amp;lt;", "&lt;");
                out.push_str(&format!("<span style=\"color:{fg};background:{bg};{}\">{esc}</span>", if *bold { "font-weight:700" } else { "" }));
            }
            run.clear();
        };
        for x in a.x..a.x + a.width {
            let c = &buf[(x, y)];
            if c.symbol().is_empty() {
                continue;
            }
            let key = (hex(c.fg, &fg), hex(c.bg, &bg), c.modifier.contains(Modifier::BOLD));
            if cur.as_ref() != Some(&key) {
                flush(&mut out, &mut run, &cur);
                cur = Some(key);
            }
            let sym = c.symbol();
            if let Some(pos) = crate::graphics::Graphics::image_cell(sym) {
                run.push(' ');
                if pos == (0, 0) && let Color::Rgb(0, 0, id) = c.fg
                    && let Some(image) = images.and_then(|m| m.get(&u32::from(id)))
                {
                    overlays.push_str(&format!(
                        "<canvas width={} height={} style=\"position:absolute;left:{x}ch;top:{}px;width:{}ch;height:{}px\" data-px=\"{}\"></canvas>",
                        image.width, image.height, y * 17, image.cols, image.rows * 17, image.pixels
                    ));
                }
            } else if sym.is_ascii() {
                run.push_str(sym);
            } else {
                let esc = sym.replace('&', "&amp;").replace('<', "&lt;");
                run.push_str(&format!("\u{1}{esc}\u{2}"));
            }
        }
        flush(&mut out, &mut run, &cur);
        out.push('\n');
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;background:{bg}}}\
         pre{{position:relative;margin:14px 16px;font:14px/17px 'SF Mono',Menlo,monospace;color:{fg};background:{bg}}}\
         span{{display:inline-block;height:17px;vertical-align:top}}\
         i{{font-style:normal;display:inline-block;width:1ch;text-align:center;overflow:visible}}</style></head>\
         <body><pre>{out}{overlays}</pre><script>for(const c of document.querySelectorAll('canvas')){{\
         const px=Uint8ClampedArray.from(atob(c.dataset.px),s=>s.charCodeAt(0));\
         c.getContext('2d').putImageData(new ImageData(px,c.width,c.height),0,0)}}</script></body></html>"
    )
}

/// Draws the app at w×h after pressing `keys`, as HTML.
pub fn frame(app: &mut App, w: u16, h: u16, keys: &[crossterm::event::KeyCode]) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    for k in keys {
        app.on_key(crossterm::event::KeyEvent::from(*k));
    }
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| crate::ui::draw(f, app)).unwrap();
    html(t.backend().buffer(), app.graphics.as_ref())
}

/// The screens README and reviews show.
pub fn write_frames(dir: &std::path::Path) -> anyhow::Result<Vec<String>> {
    use crossterm::event::KeyCode::*;
    std::fs::create_dir_all(dir)?;
    let fresh = || {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(tx);
        app.view = view();
        if std::env::var_os("REXO_NO_GRAPHICS").is_none() {
            app.graphics = Some(crate::graphics::Graphics::for_demo());
        }
        app
    };
    let shots: Vec<(&str, u16, u16, Vec<crossterm::event::KeyCode>)> = vec![
        ("missions", 150, 40, vec![]),
        ("mixed", 150, 40, vec![Char('i'), Down]),
        ("help-small", 72, 24, vec![Char('?'), End]),
        ("repo-error", 64, 24, vec![]),
        ("draft-saved", 72, 24, vec![Esc]),
        ("agent-prs", 140, 40, vec![Char('2'), Down, Down, Down, Down]),
        ("verdicts", 150, 40, vec![Char('f')]),
        ("agents", 140, 40, vec![Char('2')]),
        ("question", 150, 40, vec![]),
        ("triage", 150, 40, vec![Char('3')]),
        ("new-mission", 140, 40, vec![Char('3'), Enter]),
        ("narrow", 100, 30, vec![]),
        ("weft-narrow", 100, 30, vec![]),
        ("compact", 72, 34, vec![]),
        ("agents-narrow", 100, 30, vec![Char('2')]),
        ("start-narrow", 100, 30, vec![Char('3'), Enter]),
        ("blank", 100, 30, vec![Char('n')]),
        ("detail", 150, 40, vec![Char(' ')]),
        ("help", 150, 40, vec![Char('?')]),
        ("input", 150, 40, vec![Char('f'), Char('n')]),
        ("preview", 150, 40, vec![]),
        ("preview-edited", 150, 40, vec![]),
        ("confirm", 150, 40, vec![Char('x')]),
    ];
    let mut out = Vec::new();
    for (name, w, h, keys) in shots {
        let mut app = fresh();
        if name == "narrow" || name == "compact" {
            app.graphics = None;
        }
        if name == "mixed" {
            let seen = crate::board::inbox::waits(&app.view.inbox, &Default::default(), |_| false);
            app.view.missions.retain(|m| !matches!(m.m.id.as_str(), "export-rounding" | "sso-timeout"));
            app.view.inbox = crate::board::inbox::queue(&app.view.sessions, &app.view.missions, &seen, now_ms());
        } else if name == "draft-saved" {
            app.edited_brief("dark-mode-charts");
        } else if name == "agent-prs" {
            let groups = &mut app.view.sessions[0].groups;
            let card = groups[1].cards[0].clone();
            groups[0].cards = (1..=9).map(|i| {
                let mut c = card.clone();
                c.pr.number = 500 + i;
                c.pr.url = format!("https://github.com/acme/billing-api/pull/{}", c.pr.number);
                c.pr.title = format!("Invoice export: case {i}");
                c
            }).collect();
        } else if name == "repo-error" {
            app.on_key(crossterm::event::KeyEvent::from(Char('3')));
            app.on_key(crossterm::event::KeyEvent::from(Enter));
            app.on_msg(crate::engine::UiMsg::DraftError("No clone of acme/billing-api in ~/code".into()));
        } else if name == "question" {
            app.on_key(crossterm::event::KeyEvent::from(Char('2')));
            app.on_msg(crate::engine::UiMsg::Question {
                block: "export-rounding-impl".into(),
                name: "Fix export rounding for invoices".into(),
                screen: "⏺ Update(src/export/csv.rs)\n  ⎿  Rounds each line to the invoice currency's minor unit\n     before summing, so totals match the PDF.\n\n  - let total: Decimal = lines.iter().map(|l| l.amount).sum();\n  + let total: Decimal = lines.iter().map(|l| l.amount.round_dp(currency.minor_units())).sum();\n\n Do you want to make this edit to csv.rs?".into(),
                options: vec![
                    crate::rounds::Choice { n: 1, label: "Yes".into(), selected: true },
                    crate::rounds::Choice { n: 2, label: "Yes, allow all edits during this session".into(), selected: false },
                    crate::rounds::Choice { n: 3, label: "No, and tell Claude what to do differently".into(), selected: false },
                ],
            });
        } else if name == "preview" || name == "preview-edited" {
            app.on_key(crossterm::event::KeyEvent::from(Char('2')));
            app.on_msg(crate::engine::UiMsg::Preview {
                title: "Send CI failure for acme/web#1204".into(),
                text: "CI failed on https://github.com/acme/web/pull/1204:\n\n- test / unit (https://github.com/acme/web/actions/runs/9102)\n  FAIL src/auth/sso.test.ts\n  Expected callback timeout to be 15000ms, received 5000ms\n\nFix the failing test, rerun the suite, and push.".into(),
                url: "https://github.com/acme/web/pull/1204".into(),
            });
            if name == "preview-edited" {
                app.on_key(crossterm::event::KeyEvent::from(Char('e')));
                if let Some(crate::app::Outside::Message(preview)) = app.outside.take() {
                    app.edited_message(preview, "Check why the SSO callback timed out before changing the test.".into());
                }
            }
        }
        let path = dir.join(format!("{name}.html"));
        std::fs::write(&path, frame(&mut app, w, h, &keys))?;
        out.push(path.to_string_lossy().to_string());
    }
    Ok(out)
}
