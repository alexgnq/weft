# Mission control for Rex: the spec

What mission control shows and every rule it follows. Keep it true with each change.

Mission control is one Rust program (`rexo`) running in a Rex pane. It replaced a Node board and
palette actions: Rex has no panel API, and a palette can't show live state or hold a dialog open,
so a full-screen terminal app does both.

## Parts

| File | What it does |
|---|---|
| `src/rex.rs` | The only Rex caller, through the `rex` CLI: the event stream, one persistent `rex do` worker (world, terminal reads, API calls, focus), and pane/key helpers |
| `src/github.rs` | The only GitHub caller, through `gh api` |
| `src/engine.rs` | The core: one task owns all state, reads Rex and GitHub, moves missions, publishes a `View` |
| `src/mission.rs` | Missions: stages, the ready gate, briefs (pure) |
| `src/board.rs` | Agents and their PRs: owners, columns (pure) |
| `src/urls.rs`, `src/rounds.rs` | PR links in terminal text; messages for agents; reading an agent's choices (pure) |
| `src/settings.rs` | settings.json, agent profiles, model families (pure) |
| `src/app.rs`, `src/ui.rs` | Keys and drawing |
| `src/timing.rs` | Optional `REXO_TIMING=<file>` latency log (no-op when unset) |
| `src/graphics.rs` | Kitty graphics protocol (`U=1`) detection, procedural RGBA icons/bars, plain-cell fallback |
| `src/install.rs` | `rexo install`/`uninstall`: write the built-in `orchestrator.lua` beside Rex's `init.lua` and add (or remove) one marked line loading it; never writes through a link, never replaces a foreign file |
| `lua/orchestrator.lua` | The one palette action, Mission Control (⌘⇧O): open or go to the pane labelled `mission control` |

## Files

All in `~/.config/rex/orchestrator/` (`REXO_DIR` overrides it, for tests):

- `settings.json`: optional, see README.
- `missions.json`: every mission.
- `board.json`: PRs each session's terminals produced (`found`, with who named it when and who ran
  `gh pr create`), merged and closed PRs (final), rejected references (a week), each folder's
  `origin`, ended agents' names, and the signature each terminal was last read at.
- `briefs/<mission>.md`, `briefs/<mission>-review.md`, `briefs/_rules.md`.

## Views

- **Missions**: sections Needs you, In flight, Drafts, Done (closed out; displayed as **Merged** when the
  PR merged, else **Closed out**). Each row shows the stage pill, the repo, the PR with its labeled
  CI status (`CI ✓`, `CI ✗`, `CI …`), the round (`rN`), and one clear state (what needs you, or the
  active agent). The detail shows a repeating-loop stepper (`Brief ── Build ── Review / Verdicts /
  Fixing rN ↻ ── Ready / Merged / Closed out`), an action callout when attention is needed (without
  repeating the stage pill or round), the PR, both agents and their messages, the worktree, the
  brief, open findings with a breakdown bar and verdicts, and the log.
- **Agents**: per session (this one first), each agent and the PRs it created, with labeled CI and
  a column pill each. Agents that ask come first, the one that has waited longest first.
- **Triage**: issues from settings' `triage` searches, loaded when the view first opens and with `R`
  (refresh).

The layout is two panes from 100 columns. Below that it shows one: the list, or with Enter the
detail (Esc returns). Surfaces use four dark tones (canvas, panel, elevated modal over a dimmed
backdrop scrim, and full-width selection highlight with a fixed two-column left gutter so moving
selection never shifts row text). The footer follows the selection—showing only keys that apply to
the selected item—adapts to terminal width, and keeps `? help` pinned right.

At startup `rexo` probes Kitty graphics protocol support (`a=q`) with a short timeout. When the
terminal answers `OK` (Rex / libghostty does), `src/graphics.rs` uploads small procedural RGBA
images using `U=1` virtual placements and places them via Unicode placeholders (`U+10EEEE`) for
the header mark, agent avatars, and the mission findings breakdown bar. Set `REXO_NO_GRAPHICS=1`
to disable graphics and use the plain-Unicode fallbacks (also used automatically in non-Kitty
terminals and headless frame captures).

## Missions

A mission has: title, source (issue link or ticket key), repo, clone, worktree, branch, base,
brief, the Rex session its window is in, implementer and reviewer (`profile:model` and their
block), PR, round, the head last reviewed, verdicts by thread id, who it's waiting on, a log.

**Stage**, from `mission::status`, first match wins:

1. Closed out: **Closed** (shown in the UI as **Merged** when the PR merged, else **Closed out**).
2. Not dispatched: **Draft**, needs "Dispatch it".
3. No PR: **Building**. It needs you when the implementer asks, or when its pane is gone.
4. PR merged: **Merged** ("Close it out"). PR closed: **Closed** ("close it out").
5. The implementer asks: **Fixing**. The reviewer asks: **Review**.
6. The reviewer works, or mission control prompted it and it hasn't worked and stopped since:
   **Review**.
7. The implementer works, or was prompted and hasn't finished: **Building** before the first
   review, **Fixing** after.
8. Open threads without a verdict: **Verdicts** ("N findings need a verdict").
9. Verdicts not sent: **Verdicts** ("Send the round").
10. Threads still open after their round: **Fixing**.
11. CI failed: **Fixing** ("CI failed").
12. The PR head isn't the one last reviewed. Past `maxRounds`, it needs you ("N rounds done:
    review again?"). With `autoReview` on, mission control starts the next round itself. Otherwise
    it needs you ("Start the review").
13. CI still running: **Review**.
14. Otherwise **Ready** ("Ready to merge").

"Prompted and hasn't finished" (`waiting_on`): set when a prompt goes out, cleared once that agent
has been seen `working` and then `idle`, `done` or `error`. Then its PR threads are read again
before the stage moves on. Codex sits idle for up to a minute before it starts, so idle alone means
nothing.

**New mission**: title and repo (`owner/name`) are needed. The reviewer is picked automatically
from another model family than the implementer (marked `auto · other family` in the form until
changed manually). The branch is `<issue number>-<slug>`, `<ticket key>-<slug>`, or `<slug>`. The
worktree is `<worktrees>/<repo name>/<branch>`. The clone is from `repos`, else `<code dir>/<name>`
whose `origin` is the repo. The base is `origin/HEAD`, else `main`. The brief has Why (the issue
body), Work, Done when and the rules (`briefs/_rules.md`, written with defaults the first time).
Then it opens in the editor, and dispatching it is confirmed.

**Dispatch**: refuses an existing worktree path; `git fetch origin <base>`, `git worktree add -b
<branch> <path> origin/<base>`, then `rex run` in a new window of the session, labelled with the
mission id: the implementer with `Read and follow <brief>`.

**The PR**: the implementer's `READY <url>` (read when its status changes), else GitHub's newest PR
on the branch.

**Review**: the reviewer's brief (`-review.md`) says leave the code alone, post one review with
inline comments per actionable finding, severity first, no signature, end with `REVIEWED <url>`.
The first round starts the reviewer in a split below the implementer (a new window when that pane
is gone). Later rounds prompt the same reviewer to review the changes since the last reviewed
commit. Each round records the head it reviews. If starting fails, the round is undone.

**Verdicts**: findings are the PR's unresolved review threads, whoever wrote them. Each gets **fix**
(`y`, optional note; serialized as `keep` in `missions.json`) or **drop** (`n`, with a reason).
Sending a round needs a verdict on every open finding; it sends the ones not sent yet, as one
message (`rounds::round_message`). Fix these, and for the dropped ones, reply with the reason and
resolve. Then rerun checks, push, reply on fixed threads with the commit, resolve, and end with
READY. It refuses while the implementer asks something. A round sent before any review mission
control started counts as round 1.

**Close out** (confirmed): closes both panes, then `git worktree remove` (never forced, so a dirty
worktree stays and says so). Then `git branch -D` when the PR merged, else `-d`, which keeps
unmerged work.

## Agents and their PRs

Kept from the Herdr board:

- A session's PRs are the ones its terminals printed or named (full links, `owner/repo#n`, and
  `repo#n` for the owners of the session's remotes), and those on its agents' branches. GitHub
  confirms each one; references that aren't PRs are dropped for a week.
- A PR goes under the agent that created it: the terminal where `gh pr create` printed it, else
  the one agent alone in its worktree on the PR's branch, else the first terminal to name it. Else
  it goes under "Other PRs". An ended agent keeps its PRs under its last name.
- Columns: **Needs you** (CI failed, not a draft, nobody working on its branch), **In review**
  (draft, CI running, open threads, changes requested or approval required, or an agent working on
  its branch), **Ready**, **Merged** (merged or closed; older than a day folds into a count).
- An agent is a block with a status record naming an app other than `rex-orchestrator`, or a
  known agent in the foreground. Records left by a program that exited don't count. The record
  that matters most is one that asks, then one that failed, then one that works.
- Mission control's own pane is never an agent and never gets text.

**Messages** (`rounds.rs`), all at most 16,000 characters:
- **CI failure**: each failed check with its link and the failing step of up to three job logs,
  without timestamps or escape sequences.
- **Review threads**: each unresolved thread with its place, comments and link.

Before sending, mission control shows the message and who gets it. It goes first to the mission's
implementer, else to the PR's own agent while it runs, else to "Nobody yet", which can't be sent
to. The session's other agents follow. `e` edits the message in the editor first.

**Answer** reads the last numbered choices on the agent's screen (exactly one selected, numbers in
sequence), and presses up or down and Enter. It reads the screen again just before, so a stale
choice isn't picked.

## Rex

- **Events**: one `rex events --all --json`, restarted 3 s after it ends. Status, title, process
  and block-closed events apply directly to the cached world in place (capturing only that terminal
  when its status signature changes and it isn't working). Structural events (sessions, windows,
  labels, new blocks, folder changes) schedule a full world read 40 ms later, plus every 20 s as a
  fallback. Client connects (mission control's own calls make them) are ignored.
- **The worker**: one persistent `rex do -e` Lua process keeps a Rex connection and session
  attachments alive, serving world snapshots, single and batched terminal reads, API calls, and
  focus over JSON lines (restarted automatically if it exits).
- **Reading a terminal**: `block.method` `format` (with `unwrap`, `trim`, and `blob_read` for
  large scrollback) through the persistent worker, 4,000 lines the first time and 400 after. On
  startup the view publishes right after the world snapshot, then unread terminals are captured in
  one batch. A terminal is read only when its status signature changes and it isn't working.
- **Remotes**: each local folder's `origin` remote is read from `.git/config` (following worktree
  `commondir`) directly in Rust, falling back to `git remote get-url origin` when `[include]` or
  `[url]` rules appear.
- **Writing**: a paste is `block.event` (bracketed when the program asks for it), then Enter
  80 ms later. Keys are `rex send-key`, one per process, 50 ms apart. Going to an agent is
  `session.focus_block`, plus `client.perform session.select` for each app client. Panes are
  `rex run` (new window) and `rex split`, with `--interactive` so agents find their login PATH.
- Every call passes `--autostart=false`.
- Mission control reports `blocked` ("N need you") or `idle` as app `rex-orchestrator` (OSC 7501),
  and `clear` when it quits. N counts each thing once, the same as the header badge: missions under
  Needs you (never drafts), plus blocked agents and Needs-you PRs that belong to no open mission.
- **Drawing**: event-driven — redraws only on key/resize, changed `View` snapshots, UI messages, a
  120 ms spinner timer while a working agent is visible on the active tab, a one-shot toast expiry
  timer, and a 60 s timer when relative wait times are visible.

## GitHub

- Everything goes through `gh`: `gh api graphql --input -` with values as variables, and `gh api
  --allow-escape-sequences` for job logs. The token stays with gh. With `githubUser` set, that
  account's token is resolved lazily in the background (without blocking startup) and passed to gh
  alone, as `GH_TOKEN`.
- One GraphQL request (40 aliases per batch, batches run concurrently) covers every followed PR,
  every agent's branch, and every mission branch without a PR yet. Triage queries and CI job log
  fetches also run concurrently. Polling runs every 30 s while CI runs, an agent works or a
  mission is open, every 5 min otherwise, and never with nothing to follow.
- A mission's threads are read when it has none yet, when its PR's head or open thread count
  changes, and when a prompted agent finishes. A failed read keeps what was known (so it never
  looks like a clean review) and backs off for 30 s (cleared on manual refresh).
- Merged and closed PRs are stored and never asked about again.

## Watch out

- Codex starts `idle` and runs its prompt up to a minute later: don't prompt it twice.
- The `rex` binary isn't on PATH outside Rex: `rex.rs` falls back to the one in the Mac app.
- An agent on the alternate screen gives `rex capture` only its screen.
- A plain shell has no status records, so it's read once. A `gh pr create` there later is found
  only through the branch lookup.

## Tried live

Against a scratch Rex session, with local stand-in agents and public PRs (nothing written to
GitHub):

- The Agents view across three sessions.
- Answer on a numbered question.
- Send CI failure with a real job log.
- New mission, the brief, dispatch (worktree and window), the PR found from READY, findings from
  real review threads, a verdict and the round sent, a review started by hand and by auto-review,
  Ready, and close out (panes, worktree, branch).

## Not yet tried live

A real implementer and reviewer (Claude Code, Codex) opening and reviewing a PR end to end, the
⌘⇧O action after `rex config reload`, editing a message before sending (`e`), Triage with your own
searches, and how the status record looks in the Activity sidebar.
