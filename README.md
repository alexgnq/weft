# Mission control for Rex

A terminal app for running coding agents in [Rex](https://www.superlogical.com/rex/). A **mission**
is one change, from an issue to a merged PR. Mission control writes the brief and makes a worktree.
It starts an implementer agent, finds its PR, and has an agent from another model family review it.
You keep or drop each finding, and it sends the round back. It's ready when CI is green and every
finding has your verdict.

```
 ◆ Mission control   1 Missions 3   2 Agents 5   3 Triage 12              2 need you  ● Rex
──────────────────────────────────────────────────────────────────────────────────────────────
╭ Missions ─────────────────────────────────╮╭ Mission ─────────────────────────────────────────╮
│  NEEDS YOU · 1                            ││ Retry webhook deliveries               Verdicts  │
│ ▌ Retry webhook deliveries     Verdicts   ││ acme/billing-api · 467-retry-webhooks · round 1  │
│   ○ ✓ acme/billing-api #467 ✓ r1          ││ ▶ 1 finding needs a verdict                      │
│                                           ││ PR          #467 ✓ success  ✎ 2 open threads     │
│  IN FLIGHT · 2                            ││ Implementer ○ claude:opus  idle                  │
│   Usage alerts per plan        Building   ││ Reviewer    ✓ codex:gpt-6.2-sol  done            │
│   ⠴ acme/billing-api                      ││ FINDINGS · 2                                     │
│   Export rounding               Review    ││  ? ---- src/retry.rs:42  @octo-reviewer          │
│   ✓ ⠴ acme/billing-api #470 ● r2          ││     major: the backoff never caps, so a dead…    │
│                                           ││  ✗ drop src/lib.rs:42  @octo-reviewer            │
│                                           ││     reason: the name matches the public API      │
╰───────────────────────────────────────────╯╰──────────────────────────────────────────────────╯
 f verdicts  s send round  r review  g go  a answer  o PR  x close out  ? help
```

- **Missions** move through Draft, Building, Review, Verdicts, Fixing and Ready to Merged. What
  needs you comes first.
- **Agents**: every coding agent in every Rex session, with the PRs it made (Needs you, In review,
  Ready, Merged). Answer an agent's question from here, say something to it, or send it a CI
  failure or its PR's review threads.
- **Triage**: GitHub issues from your searches. Press Enter on one to start a mission from it.

It reacts to Rex's event stream, so an agent that asks something shows up at once. Mission control
reports its own status to Rex too, so the sidebar says when it needs you.

## Needs

- Rex.
- The GitHub CLI, signed in (`gh auth login`).
- Rust, to build it (`brew install rustup && rustup default stable`).
- The coding agents you want to dispatch: Claude Code, Codex and Copilot CLI are set up out of the
  box. They report their status to Rex themselves.

## Install

```sh
git clone <this repo> ~/code/rex-orchestrator
cd ~/code/rex-orchestrator && cargo build --release
ln -s ~/code/rex-orchestrator/lua/orchestrator.lua ~/.config/rex/orchestrator.lua
```

Add to `~/.config/rex/init.lua`, then run `rex config reload`:

```lua
require("orchestrator").setup{ root = "~/code/rex-orchestrator" }
```

**⌘⇧O** opens mission control beside the focused pane, or goes to it when it's open. You can
also run `target/release/rexo` in any Rex pane. `rexo --demo` shows it on made-up missions and
agents, without touching Rex or GitHub.

## Use

| Where | Keys |
|---|---|
| Everywhere | `1` `2` `3` or Tab switch views · `n` new mission · `R` refresh · `?` keys · `q` quit |
| Missions | `d` dispatch a draft · `e` edit its brief · `f` verdicts (`y` fix, `n` drop with a reason) · `s` send the round · `r` review now · `g`/`G` go to the implementer/reviewer · `a` answer · `c` send CI failure · `o` open the PR · `x` close out |
| Agents | Enter go to · `a` answer · `s` say · `c` send CI failure · `t` send review threads · `o` open the PR |
| Triage | Enter start a mission · `o` open the issue |

**A mission, step by step:**

1. Press `n`, or Enter on an issue in Triage. Fill in the title and repo, and pick the implementer
   and reviewer. The reviewer defaults to another model family than the implementer.
2. The brief opens in your editor (`$VISUAL`, `$EDITOR` or `editor` in settings). Fill in Why,
   Work and Done when, save, and confirm.
3. A worktree on a new branch from `origin/<default branch>` opens in a new window of this session,
   with the implementer reading the brief. When it opens its PR (or prints `READY <url>`), the
   reviewer starts in a split below it.
4. Press `f` and keep (`y`) or drop (`n`, with a reason) each finding, then `s` to send the round.
   The implementer fixes what you kept, replies on the dropped threads, and pushes. The reviewer
   reviews again, for up to four rounds before it asks you.
5. **Ready** means CI is green, the reviewer has reviewed the latest commit, and every thread is
   resolved. Merging stays yours. `x` closes the panes, removes the worktree, and deletes the
   branch once it's merged.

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

Mission control keeps missions in `missions.json` and what it learned about agents' PRs in
`board.json`. Both live in the same folder.

## License

MIT
