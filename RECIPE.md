# Weft for Rex: the spec

What Weft shows and every rule it follows. Keep it true with each change.

Weft is one Rust program (`rexo`) running in a Rex pane. It replaced a Node board and
palette actions: Rex has no panel API, and a palette can't show live state or hold a dialog open,
so a full-screen terminal app does both.

## Parts

| File | What it does |
|---|---|
| `src/rex.rs` | The only Rex caller, through the `rex` CLI: the event stream, one persistent `rex do` worker (world, terminal reads, API calls, focus), and pane/key helpers |
| `src/github.rs` | The only GitHub caller, through `gh api` |
| `src/engine.rs` | The core: one task owns all state, reads Rex and GitHub, moves changes, publishes a `View` |
| `src/mission.rs` | Changes: stages, the ready gate, briefs (pure) |
| `src/board.rs` | Agents and their PRs: owners, columns (pure) |
| `src/board/inbox.rs` | Requests across sessions, deduplication and wait times (pure) |
| `src/urls.rs`, `src/rounds.rs` | PR links in terminal text; messages for agents; reading an agent's choices (pure) |
| `src/settings.rs` | settings.json, agent profiles, model families (pure) |
| `src/app.rs`, `src/ui.rs`, `src/ui/` | Keys and drawing, including the map, agent tiles and new change screen |
| `src/timing.rs` | Optional `REXO_TIMING=<file>` latency log (no-op when unset) |
| `src/graphics.rs` | Kitty graphics detection and cached `U=1` images for tracks, timelines, bars and icons |
| `src/install.rs` | `rexo install`/`uninstall`: write the built-in `orchestrator.lua` beside Rex's `init.lua` and add (or remove) one marked line loading it; never writes through a link, never replaces a foreign file |
| `lua/orchestrator.lua` | The one palette action, Weft (⌘⇧O): open or go to the pane labelled `Weft` |

## Files

All in `~/.config/rex/orchestrator/` (`REXO_DIR` overrides it, for tests):

- `settings.json`: optional, see README.
- `missions.json`: every change.
- `board.json`: PRs each session's terminals produced (`found`, with who named it when and who ran
  `gh pr create`), merged and closed PRs (final), rejected references (a week), each folder's
  `origin`, ended agents' names, the signature each terminal was last read at and the first
  time Weft saw each outstanding Inbox request (`first_seen`, epoch milliseconds).
- `briefs/<change>.md`, `briefs/<change>-review.md`, `briefs/_rules.md`.

## Views

- **Changes** groups tracks under Needs you, In progress, Drafts and Finished. The horizontal
  axis shows stages, not time. Each track splits at Build. The upper strand loops for each
  review pass, up to five loops with the pass number alongside. Dots sample up to eight open
  findings, grouped by fix, drop and pending. The lower strand follows CI independently.
  The text shows the repo, PR, CI, stage and next action or working agent. Detail shows the
  branch, agents and messages, worktree, brief, exact finding counts, decisions and log.
  The activity timeline places log entries by timestamp between the first and last event.
- **Agents** balances each session's tiles across full rows, this session first. The heading
  includes the count of older merged or closed PRs. Agents that ask come first, longest wait
  first. Each tile shows elapsed time beside the status, the latest message or branch and
  selectable PRs. Navigation visits an agent then its PRs before the next tile.
- **Issues**: issues from settings' `triage` searches, loaded when the view first opens and with `R`
  (refresh).

At 100 columns the map and tiles have a detail area below them. Issues shows the description
beside the list. Below 100 columns, Space opens detail and Esc returns. Space also expands
detail on wide screens. Enter on a change opens detail on narrow screens or decisions on wide
ones. Below 72 columns or 18 rows, compact lists replace the map and tiles. The footer follows
the selection and keeps `? help` pinned right.

On refresh, each tab keeps its selection by change ID, session and agent ID, session and PR
URL, or issue URL. Decisions follow the open thread ID within the selected change, including
in Inbox. If the change, thread or Inbox request disappears, Weft leaves decision mode,
closes any drop dialog without saving and explains why in a toast.

**Inbox** is a mode over the three views. Press `i` or click the header badge. Esc or `i`
returns to the previous view, selection and detail level. The queue shows the oldest request
first, its session and wait, the change or agent, and the change's strands when space permits.
It includes the current action for each change under Needs you, plus blocked agents and failed
CI on PRs in the Needs you column. A question counts once per block and CI once per PR across
sessions. An open change takes precedence over a separate card for its PR. Drafts don't count.

`a` answers, `g` goes to the asking agent, `f` opens decisions, `c` previews a CI message and
`o` opens the PR. The usual confirmation and send steps still apply. Opening a PR doesn't merge
it or clear the request. A refresh keeps the selection by request, advancing to the next when
it clears, then back to the oldest. With none waiting, Inbox shows active changes, working
agents and pending CI. For a new question Weft uses Rex's state time when available. Other waits
start on first sight. A restart keeps those times while GitHub data loads. Deciding findings
and sending that feedback share one wait. A new action on the same PR starts a new wait.

At startup `rexo` probes Kitty graphics protocol support (`a=q`) with a short timeout. When the
terminal answers `OK` (Rex / libghostty does), `src/graphics.rs` uploads small procedural RGBA
images using `U=1` virtual placements and places them via Unicode placeholders (`U+10EEEE`) for
the header, agents, tracks, timeline and findings bar. `REXO_NO_GRAPHICS=1` or no response
selects Unicode instead. `scripts/shots.sh` uses the same RGBA buffers in headless captures.
`narrow.png` always shows the 100×30 Unicode map, `compact.png` the 72-column version.

## Changes

A change has: title, source (issue link or ticket key), repo, clone, worktree, branch, base,
brief, the Rex session its window is in, builder and reviewer (`profile:model` and their
block), PR, pass, the head last reviewed, decisions by thread id, who it's waiting on, a log.

**Stage**, from `mission::status`, first match wins:

1. Finished: **Closed** (shown in the UI as **Merged** when the PR merged, else **Finished**).
2. Not started: **Draft**, needs "Start the build".
3. No PR: **Building**. It needs you when the builder asks, or when its pane is gone.
4. PR merged: **Merged**. PR closed: **Closed**. Both show "Finish the change".
5. The builder asks: **Fixing**. The reviewer asks: **Review**.
6. The reviewer works, or Weft prompted it and it hasn't worked and stopped since:
   **Review**.
7. The builder works, or was prompted and hasn't finished: **Building** before the first
   review, **Fixing** after.
8. Open threads without a decision: **Decide** ("N findings need a decision").
9. Decisions not sent: **Decide** ("Send feedback").
10. Threads still open after their pass: **Fixing**.
11. CI failed: **Fixing** ("CI failed").
12. The PR head isn't the one last reviewed. Past `maxRounds`, it needs you ("N passes done:
    review again?"). With `autoReview` on, Weft starts the next pass itself. Otherwise
    it needs you ("Start the review").
13. CI still running: **Review**.
14. Otherwise **Ready** ("Ready to merge").

"Prompted and hasn't finished" (`waiting_on`): set when a prompt goes out, cleared once that agent
has been seen `working` and then `idle`, `done` or `error`. Then its PR threads are read again
before the stage moves on. Codex sits idle for up to a minute before it starts, so idle alone means
nothing.

**New change**: `n` starts with the last repo. Enter in Issues copies the title, repo, source
and issue body, then focuses the builder. The full-screen draft requires title and repo
(`owner/name`). Tab moves through fields, Ctrl+U clears a text field and ←/→ cycles agents.
The reviewer follows the builder until manually changed. Weft prefers another model family
and flags matching or unknown families. An empty branch previews `mission::branch_for` as the
title or source changes: `<issue number>-<slug>`, `<ticket key>-<slug>`, or `<slug>`. The
workspace and issue sit above a single builder/reviewer pair. When space permits, a strand
below the workspace previews the route to Ready. Hollow nodes mark future stages. The loops
show the automatic pass limit, capped at five, or one example pass for manual review. The
worktree is `<worktrees>/<repo name>/<branch>`. The clone is from `repos`, else `<code dir>/<name>`
whose `origin` is the repo. The base is `origin/HEAD`, else `main`. The brief has Why (the issue
body), Work, Done when and the rules (`briefs/_rules.md`, written with defaults the first time).
Ctrl+S or Enter on Source writes the draft and opens the editor. Confirm to start or cancel to
keep the draft. The confirmation reflects `autoReview` and `maxRounds`.

**Start**: refuses an existing worktree path; `git fetch origin <base>`, `git worktree add -b
<branch> <path> origin/<base>`, then `rex run` in a new window of the session, labelled with the
change id: the builder with `Read and follow <brief>`.

**The PR**: the builder's `READY <url>` (read when its status changes), else GitHub's newest PR
on the branch.

**Review** (`r` start review pass): the reviewer's brief (`-review.md`) says to leave the code
alone and post one review on GitHub with one inline comment per actionable finding, severity
first, no signature. The reviewer ends with `REVIEWED <url>`.
The first pass starts the reviewer in a split below the builder (a new window when that pane
is gone). Later passes prompt the same reviewer to review the changes since the last reviewed
commit. Each pass records the head it reviews. If starting fails, the pass is undone.

**Decide** (`f` decide findings): findings are the PR's unresolved review threads, whoever
wrote them. Each gets **fix** (`y`, optional note; serialized as `keep` in `missions.json`)
or **drop** (`n`, with a reason).
The dialog explains that the builder will reply with the reason and resolve the thread. It
stays open for blank or whitespace-only input. Weft also refuses to send a saved drop without
a reason. `s` (send to builder) needs a decision on every open finding. It sends the ones not
sent yet as one message (`rounds::round_message`). Fix these, and for the dropped ones, reply with the reason and
resolve. Then rerun checks, push, reply on fixed threads with the commit, resolve, and end with
READY. It refuses while the builder asks something. Feedback sent before Weft starts a
review counts as pass 1.

**Finish** (confirmed): closes both panes, then `git worktree remove` (never forced, so a dirty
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
- Weft's own pane is never an agent and never gets text.

**Messages** (`rounds.rs`), all at most 16,000 characters:
- **CI failure**: each failed check with its link and the failing step of up to three job logs,
  without timestamps or escape sequences.
- **Review threads**: each unresolved thread with its place, comments and link.

Before sending, Weft shows the message and who gets it. It goes first to the change's
builder, else to the PR's own agent while it runs, else to "Nobody yet", which can't be sent
to. The session's other agents follow. The list scrolls to keep the selected recipient visible.
`e` opens the editor. Closing it returns to the preview with the same recipient and the new
text, even if unchanged. `e` edits again, Esc cancels and only Enter sends a nonblank message
to the named recipient.

**Answer** reads the last numbered choices on the agent's screen (exactly one selected, numbers in
sequence), and presses up or down and Enter. It reads the screen again just before, so a stale
choice isn't picked.

## Rex

- **Events**: one `rex events --all --json`, restarted 3 s after it ends. Status, title, process
  and block-closed events apply directly to the cached world in place (capturing only that terminal
  when its status signature changes and it isn't working). Structural events (sessions, windows,
  labels, new blocks, folder changes) schedule a full world read 40 ms later, plus every 20 s as a
  fallback. Client connects (Weft's own calls make them) are ignored.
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
- Weft reports `blocked` ("N need you") or `idle` as app `rex-orchestrator` (OSC 7501),
  and `clear` when it quits. N and the header badge both use the length of the published Inbox.
- **Drawing**: keys, resizes, changed snapshots and UI messages trigger redraws. A selection or
  status change briefly lights the selection, every 40 ms for 240 ms. Working agents use a
  120 ms spinner timer, toasts expire once and relative times update every minute.

## GitHub

- Everything goes through `gh`: `gh api graphql --input -` with values as variables, and `gh api
  --allow-escape-sequences` for job logs. The token stays with gh. With `githubUser` set, that
  account's token is resolved lazily in the background (without blocking startup) and passed to gh
  alone, as `GH_TOKEN`.
- One GraphQL request (40 aliases per batch, batches run concurrently) covers every followed PR,
  every agent's branch, and every change branch without a PR yet. Issue queries and CI job log
  fetches also run concurrently. Polling runs every 30 s while CI runs, an agent works or a
  change is open, every 5 min otherwise, and never with nothing to follow.
- A change's threads are read when it has none yet, when its PR's head or open thread count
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
- New change, the brief, start (worktree and window), the PR found from READY, findings from
  real review threads, a decision and the pass sent, a review started by hand and by auto-review,
  Ready, and finish (panes, worktree, branch).

## Not yet tried live

A real builder and reviewer (Claude Code, Codex) opening and reviewing a PR end to end, the
⌘⇧O action after `rex config reload`, editing a message before sending (`e`), Issues with your own
searches, and how the status record looks in the Activity sidebar.
