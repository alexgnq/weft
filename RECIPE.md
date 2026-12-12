# Orchestrator for Rex

A board for running several coding agents at once in [Rex](https://www.superlogical.com/rex/docs/).
Each Rex session is one piece of work. The board shows every agent in it and, under each agent, the
pull requests it created, in any repo, from opened to merged. PRs move between Needs you, In
review, Ready and Merged by themselves, worked out from GitHub and the agents' own status.

Ported from the Herdr orchestrator board. Rex has no panel or webview API, so the port leans on what
Rex does have:

| Herdr | Rex |
| --- | --- |
| Side board block in the layout | **Board pane**: a terminal running `board/board.js`, a live text view with keys and clickable links |
| Kanban view (`cmd-k`) | The board pane's `K` key toggles list and kanban |
| Dialogs (Answer, Send CI failure, Send threads) | **Palette prompts**: Lua actions with `rex.ui.pick` / `rex.ui.input` |
| `notify`, Dock badge | **Program status (OSC 7501)** from the board pane, app `rex-orchestrator`: a PR in Needs you is a `blocked` record (no `kind`: none fits a CI failure), a Ready PR a `done` record, id `pr/<owner>/<repo>/<n>`, under a root `idle` record whose msg counts them ("1 PR needs you · 1 ready to merge"). Only changes are written; the board clears all its records on start and on exit. They show in Rex's Activity sidebar and notifications |
| `agents()` status and `since` | Rex's own program status records (`claude-code`, `codex`, …: `working`, `blocked`, `done`, `idle`, `error`, `msg`, `updated_at`) |
| `terminalRows` / `hc read` | `rex capture` (whole scrollback, unwrapped) |
| `hc send`, `hc keys` | a `paste` event (`block.event`: bracketed when the agent asks, so newlines don't submit), and `rex send-key` once per key, 50 ms apart |
| Herdr space | Rex session |

## Parts

- `board/urls.js`, `board/model.js`, `board/github.js`, `board/rounds.js`: pure, unchanged from Herdr
  except where Rex needs it; tested in `tests/`.
- `board/rex.js`: the only module that talks to Rex, through the `rex` CLI. Finds the binary
  (`REX_BIN`, else `rex` on `PATH`, else
  `~/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex`).
  One `rex do - --json` call per tick (`--autostart=false`, so the board never starts a server)
  attaches to each session (`rex.session.attach`: without it a script can't see the blocks) and
  returns every session, block, process, title and status record as JSON. A block is local when
  its `host_id` is `server.status.host_id`; remote blocks are shown, never read or branch-checked.
- `board/engine.js`: state, reading terminals, GitHub polling; produces the **snapshot**.
- `board/view.js`: pure renderer, snapshot → lines of text with ANSI colours and OSC 8 links.
- `board/board.js`: the board pane program (tick loop, keys, OSC 7501 records).
- `board/cli.js`: one-shot commands for the Lua actions and the board's keys.
- `lua/orchestrator.lua`: palette actions and key bindings, loaded from the person's `init.lua`
  with `require("orchestrator").setup{ ... }`.

## Files

All in `~/.config/rex/orchestrator/` (created on first run):

- `state.json`: owned by the engine (only the board process writes it): found PRs per session
  (`seen`, `creator`, `branch`), merged and closed PRs, rejected references, git remotes per
  folder, agents' last names, read bookmarks, folds, counters.
- `hidden.json`: `{ "<short session id>": ["<pr url>", ...] }`. Written by `cli.js hide|unhide`, re-read by
  the engine each tick.
- `snapshot.json`: written by the engine after each tick that changed something. Read by
  `cli.js snapshot` and the Lua actions.
- `settings.json`, optional: `{ "githubUser": "<login>" }` picks which `gh` account's token to use.

## Snapshot (the contract between engine, view, cli and Lua)

```json
{
  "at": 1765400000000,
  "needs": 1, "asks": 1, "scope": "all", "error": null,
  "stats": { "since": 1765390000000, "processes": 7, "requests": 1, "reads": 6 },
  "sessions": [
    {
      "id": "a1b2c3", "sessionId": "session:01a2…a1b2c3", "label": "billing",
      "local": true, "folded": false,
      "notes": { "doneEarlier": 2, "hidden": 1 },
      "groups": [
        {
          "key": "block:01a2…", "block": "block:01a2…", "name": "Fix the billing export",
          "app": "claude-code", "state": "blocked", "msg": "Allow edit to api.ts?",
          "since": 1765399000000, "ended": false, "cwd": "/src/billing-api", "branch": "fix/export",
          "prs": [
            {
              "url": "https://github.com/acme/billing-api/pull/467", "repo": "billing-api",
              "owner": "acme", "number": 467, "title": "Fix export rounding", "branch": "fix/export",
              "column": "needs", "reason": "CI failed", "checks": "FAILURE", "threads": 0,
              "review": "REVIEW_REQUIRED", "draft": false, "state": "OPEN",
              "createdAt": "2026-12-01T10:00:00Z", "mergedAt": null, "closedAt": null,
              "fixer": { "block": "block:01a2…", "app": "codex", "state": "working" }
            }
          ]
        }
      ]
    }
  ]
}
```

- `state` is the agent's program status: `working`, `blocked`, `done`, `idle`, `error`, or `ended`
  when its block or program is gone. A group with `key: "other"` and `block: null` is "Other PRs".
- `needs` counts PRs in Needs you, `asks` agents that are `blocked`. `error` names a GitHub or
  token problem. `id` is the short session id (the last 6 hex of its UUID), `sessionId` the full one.
- A plain shell that created a PR is a group with state `idle`. The board pane's own block
  (`REX_BLOCK`) is never a group.
- `column` is `needs`, `review`, `ready` or `done` (`model.js` `columnOf`).
- `self` is the short id of the session holding the board's block (`REX_BLOCK`), else `REX_SESSION`'s.
  `local: false` means the session has blocks on another machine: their PRs aren't looked up.
- Sessions are ordered with the board's own session first; groups that ask come first, the one
  that waited longest first (`byWaiting`).

## cli.js

Each command prints JSON on stdout and exits 0, or prints `{ "error": "..." }` and exits 1.

| Command | Does |
| --- | --- |
| `snapshot` | The latest `snapshot.json` (computes one if none is under a minute old). |
| `question <block>` | `{ block, session, name, app, msg, screen, options: [{ n, label, selected }] }`: the agent's screen end and numbered choices (`rounds.js`). |
| `answer <block> <n>` | Sends the keys that pick choice `n` (`optionKeys`). |
| `say <block> <text>` | Pastes text and presses Enter. |
| `ci <url>` | `{ text, to: [{ block, name, app, owner? }] }`: the CI failure message and who could get it, the PR's group first; `owner: true` only on the PR's own agent while it runs. |
| `threads <url>` | The same for unresolved review threads. |
| `send <block> <file> [--force]` | Pastes the file's text and presses Enter. Refuses an agent that is `blocked` (it would answer its dialog) unless `--force`. |
| `hide <session> <url>`, `unhide <session>` | Edits `hidden.json`. |
| `focus <block>` | Shows that block: `session.focus_block`, then `session.select` on the person's Rex app. |

## Board pane keys

`↑/↓` or `j/k` move between agents and PRs (`g`/`G`, Home/End, PgUp/PgDn jump), `Enter` opens
the PR or goes to the agent, `a` answers (the selected agent, else the first that asks), `c` Send CI
failure, `t` Send threads, `x` hides a PR, `u` shows the session's hidden PRs again, `K` list /
kanban, `s` this session / all sessions (both views), `r` refresh, `q` quit. PR names and titles are
links (Cmd-click). `--demo` shows a made-up board without Rex or GitHub; `--once --width N` prints
one frame. `a`, `c` and `t` run
the matching palette action with `rex do`, so the prompt opens in the Rex app.

## Palette actions (Lua)

| Action | Title | Default key |
| --- | --- | --- |
| `orchestrator_board` | Orchestrator: Open Board | `cmd+shift+o` |
| `orchestrator_prs` | Orchestrator: Pull Requests… | `alt+cmd+k` (`cmd+k` is Rex's Change Session) |
| `orchestrator_answer` | Orchestrator: Answer Agent… | `cmd+shift+k` |
| `orchestrator_ci` | Orchestrator: Send CI Failure… | |
| `orchestrator_threads` | Orchestrator: Send Review Threads… | |

## Rules kept from Herdr

Everything under "How it behaves" in the Herdr RECIPE still holds unless the table above replaces
it: columns, which PRs belong to a session, which agent a PR goes under, read costs, GitHub
polling (one GraphQL request, 30 s while CI runs or an agent works, 5 min otherwise, never with
nothing open), the token from `gh auth token` held in memory only, and sending text or keys to an
agent only after the person picks something.

## Watch out

- A `rex do` script sees and acts on a session's blocks only after `rex.session.attach` (listing, reading, `session.focus_block`).
- Empty Lua tables come back from `rex do --json` as `{}`, not `[]`.
- `rex.log` does nothing in config actions: they report failures with `error(msg, 0)`, which also
  makes `rex do` exit 1. Prompts don't work inside `pcall`.
- This Rex has no terminal `input` method (the docs list one): keys and pastes go through
  `rex send-key` and `block.event`.
- Rex shows one column fewer than a pane reports: the board draws one column narrower.
- In the Send prompt Return picks the first item: it is the PR's own agent, or "Nobody yet" when
  that agent isn't running, never another agent.
- In "this session" the header counts the other sessions with agents (`· 2 more (s)`).
- `cmd+k` is Rex's Change Session; the PR list is `alt+cmd+k`.
- A plain shell has no status records, so its read bookmark never moves: it is read once, and a
  `gh pr create` there later isn't found until the board restarts.
- An agent on the alternate screen gives `rex capture` only its screen; Herdr's once-a-minute peek
  at screen-only agents isn't ported.

## Tried live

Opening the board, finding an agent and its PR, Answer (keys), say and a multi-line send (one
paste, one submit), and Send CI failure from the palette.

## Not yet tried live

`rex do <action>` started from the board pane's keys, how the status records look in the
Activity sidebar, and "Edit first…".
