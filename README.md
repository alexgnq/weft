# Weft for Rex

Run coding agents in [Rex](https://www.superlogical.com/rex/) with `rexo`. One agent builds a
change in its own worktree. Another reviews the PR. You choose which findings to fix and when
to merge.

![Changes: one track per change, with review passes and CI as strands](docs/changes.png)

**Changes** starts with **Needs you**. Press `i` in any main view or click **◆ 4 need you**
to jump to the oldest request across all Rex sessions. Each row shows how long the request
has waited and what to do next. Questions and failed checks outside a change have no track.

On a change's track, each loop on the upper strand is a review pass. The beads are findings.
The lower strand shows CI, so you can see a green check and a pending decision at the same
time. The strands meet at Ready. Press Space for the timeline, agent messages and findings.

![Agents: every coding agent in every Rex session](docs/agents.png)

**Agents** groups the panes by Rex session. The time beside each status tells you how long
the agent has been in that state. Agents waiting for an answer come first. Press `a` to
answer without switching panes. Rex's sidebar also shows how many things need you.

**Issues** lists the GitHub issues from your searches. Press Enter to draft a change from one.
The draft shows the issue, the branch, the builder and reviewer pair, and a preview of the
change's strand.

![New change: the issue beside the builder and reviewer pair](docs/new-change.png)

The screenshots use `rexo --demo`, which shows made-up changes and agents without touching Rex or
GitHub.

## Needs

- Rex.
- The GitHub CLI, signed in (`gh auth login`).
- Rust, to build it (`brew install rustup && rustup default stable`).
- The coding agents you want to run: Claude Code, Codex and Copilot CLI are set up out of the
  box. They report their status to Rex themselves.

## Install

```sh
cargo install --git https://github.com/alexgnq/rex-orchestrator
rexo install
rex config reload
```

`rexo install` puts the ⌘⇧O action in `~/.config/rex/orchestrator.lua` (beside `REX_CONFIG` when
that's set) and adds one marked line to `init.lua` that loads it. Run it again after an upgrade.
`rexo uninstall` removes both. If your `init.lua` already loads `orchestrator`, it's left as it is.

**⌘⇧O** opens Weft beside the focused pane or goes to it if it's open. You can also run
`rexo` in any Rex pane. Try `rexo --demo` with made-up changes and agents. It doesn't touch
Rex or GitHub. Weft draws the tracks and avatars with Kitty graphics when available.
Use `REXO_NO_GRAPHICS=1 rexo --demo` to see the Unicode version.

## Use

| Where | Keys |
|---|---|
| Main views | `1` `2` `3` or Tab switch views · `j` `k` move · Space toggle detail · Esc back · `n` new change · `R` refresh · `?` keys · `q` quit |
| Needs you | `i` jump to the oldest request · `a` answer · `c` preview CI failure · `g` go to the agent asking |
| Changes | `d` start build · `e` edit brief · `X` discard draft · `f` decide findings · `s` send to builder · `r` start review pass · `g` go to builder unless an agent is asking · `G` go to reviewer · `o` open PR or source · `x` clean up |
| Findings | `y` fix · `n` drop with a reason · `u` undo · `o` open thread · `s` send to builder · Esc back |
| Agents | `g` or Enter go to agent · `a` answer · `m` message agent · `c` preview CI failure · `t` preview review threads · `o` open the PR |
| Issues | Enter draft a change · `o` open the issue |

Scroll Help with ↑/↓ or Page Up/Down. Esc or `?` closes it.

When the lists reorder, your selection follows the same change, agent, PR or issue. If the
change or finding you're deciding on disappears, Weft tells you and exits decision mode.

In a CI or review thread preview, use ↑/↓ to choose the recipient. Press `e` to edit the
message. Closing the editor takes you back to the preview. Check the name and text, then
press Enter to send, `e` to edit again or Esc to cancel.

## Start a change

1. Press `n`, or Enter on an issue. Check the title, repo and branch. Leave Branch empty to use
   the suggested name. The preview shows where review and CI branch off after the build.
   Tab through the fields, use Ctrl+U to clear text and ←/→ to pick agents. If Weft can't
   find the clone, it keeps your entries and shows the error under Repo.
   Weft suggests a reviewer from a different model family when possible. Pick one yourself to
   keep that reviewer when you switch builders.
2. Ctrl+S opens the brief in your editor (`editor` in settings, `$VISUAL` or `$EDITOR`).
   Fill in Why, Work and Done when. Save and close the editor. Confirm to start the builder,
   or press Esc to keep the draft. Press `d` to start it later.
3. A worktree on a new branch from `origin/<default branch>` opens in a new window of this session,
   with the builder reading the brief. By default, the reviewer starts in a split below it
   when Weft finds the PR. `r` starts a review pass manually. The reviewer posts to GitHub.
4. Press `f` and mark each finding fix (`y`) or drop (`n`, with a reason). Each decision takes
   you to the next undecided finding. Send them to the builder with `s`. The builder makes
   the fixes and pushes. For each dropped finding, the builder
   replies with your reason and resolves the thread. After four review passes by default,
   Weft asks before starting another.
5. **Merge** means the change has reached Ready. CI is green, the reviewer has reviewed the
   latest commit, and every thread is resolved. Press `o` to open the PR and merge it yourself.
   `x` closes the panes, removes a clean worktree and deletes the merged branch. An open PR stays open.

## Settings

`~/.config/rex/orchestrator/settings.json`. Every key is optional:

```json
{
  "githubUser": "octo",
  "codeDirs": ["~/code"],
  "repos": { "acme/billing-api": "~/src/billing-api" },
  "worktrees": "~/.worktrees",
  "implementer": "claude:opus",
  "reviewer": "codex:gpt-6.2-sol",
  "autoReview": true,
  "maxRounds": 4,
  "triage": ["is:open is:issue assignee:@me archived:false sort:updated-desc"],
  "editor": "code --wait",
  "agents": [
    { "id": "claude", "label": "Claude Code", "models": ["opus", "sonnet"],
      "command": ["claude", "--model", "{model}", "{prompt}"] }
  ]
}
```

- **Clones** are found as `<code dir>/<repo name>` with a matching `origin`, or listed under
  `repos`.
- **The rules** every brief ends with are in `briefs/_rules.md` beside the settings. Edit them
  once, and every new brief uses them.
- **Agents**: each one is a command, with `{model}` and `{prompt}` filled in. `agents` replaces the
  built-in list (Claude Code, Codex, Copilot CLI).

Weft keeps changes in `missions.json` and agents' PRs in `board.json` beside your settings.
The builder setting is still called `implementer`. Existing drafts and settings work as before.

## License

MIT
