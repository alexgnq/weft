# Orchestrator for Rex

A board for running several coding agents at once in [Rex](https://www.superlogical.com/rex/).
It shows every agent in your sessions and, under each, the pull requests it created, from opened to
merged: Needs you, In review, Ready, Merged. Answer an agent's question or send it a CI failure or
its review threads from the command palette.

```
 Board  2 need you                    all sessions
 ─────────────────────────────────────────────────
 billing                                5 open PRs
 ● Fix the billing export        1 open  asks · 6m
   Allow edit to src/export/api.ts?
   │ ✗ billing-api #467 CI failed · Needs approval
   │   Fix export rounding for invoices in other …
 ⠴ Usage alerts                        3 open  12m
   │ ✓ billing-api #470                   Approved
   │   Add usage alerts
   │ ● billing-api #471        2 threads · Changes
   │   Alert thresholds per plan
```

## Needs

Rex, Node 22 or later, and the GitHub CLI signed in (`gh auth login`). Agents that report their
status to Rex (Claude Code, Codex and others do) show as working, asking or done.

## Install

```sh
git clone <this repo> ~/code/rex-orchestrator
ln -s ~/code/rex-orchestrator/lua/orchestrator.lua ~/.config/rex/orchestrator.lua
```

Add to `~/.config/rex/init.lua`:

```lua
require("orchestrator").setup{
  root = "~/code/rex-orchestrator",
  -- node = "/abs/path/to/node",  -- if Rex can't find Node 22+ by itself
  -- keys = false,                -- or a table to change the default keys
}
```

Then `rex config check` and `rex config reload`.

## Use

| Palette | Key | Does |
| --- | --- | --- |
| Orchestrator: Open Board | `cmd+shift+o` | Opens the board beside the focused pane |
| Orchestrator: Pull Requests… | `alt+cmd+k` | Every PR: open it, go to its agent, send CI failure or threads, hide |
| Orchestrator: Answer Agent… | `cmd+shift+k` | The first agent that asks: its question and choices |
| Orchestrator: Send CI Failure… | | The failing checks and log excerpts, to the agent you pick |
| Orchestrator: Send Review Threads… | | Every unresolved thread, to the agent you pick |

In the board: `↑↓` move, `Enter` opens the PR or goes to the agent, `a` answer, `c` CI failure,
`t` threads, `x` hide, `K` kanban, `s` this session or all, `r` refresh, `q` quit. PRs that need you
or are ready to merge also show in Rex's Activity sidebar.

Optional settings in `~/.config/rex/orchestrator/settings.json`: `{ "githubUser": "<login>" }`
picks which `gh` account to use.

## How it decides

See [RECIPE.md](RECIPE.md): which PRs belong to a session, which agent a PR goes under, and when a
PR moves column.
