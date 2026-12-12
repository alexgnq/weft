# AGENTS.md

The maintainer's guide to this repo: Weft for coding agents in Rex, a Rust TUI
(`rexo`) plus one palette action. [RECIPE.md](RECIPE.md) is the spec: what it shows and every
rule it follows. Keep it true with each change. [README.md](README.md) is for people installing it.

For any Rex API you touch, check `rex <command> --help`, `rex api describe <method>` and the docs
(https://www.superlogical.com/rex/docs/, whole text at `/rex/docs/llms-full.txt`). The installed
Rex is the truth, not memory.

## Change loop

1. **Spec first.** Read the RECIPE sections about the behaviour you're changing.
2. **Logic in the pure modules.** Anything that needs no Rex or GitHub call goes in `mission.rs`,
   `board.rs`, `urls.rs`, `rounds.rs`, `settings.rs` or `github.rs` (query building and reading),
   with a unit test beside it. Drawing has tests in `ui.rs` on a `TestBackend`: run
   `SHOW=1 cargo test draws_the_wide -- --nocapture` to see a frame, or `scripts/shots.sh` for
   PNGs of the main screens on the demo data (`src/demo.rs`, headless Chrome). Done when `cargo test` and
   `luajit tests/lua_harness.lua` pass and `cargo build` has no warnings.
3. **Try it** in a Rex session of your own (`rex new <label> -- sleep 3600`), never the person's:
   `rex split -s <yours> --focus=false --env REXO_DIR=<scratch dir> -- target/debug/rexo`. Drive it
   with `rex send-key` and `rex send`, and read it with `rex capture`. Stand-in agents are any
   script that reports OSC 7501 status and prints `READY <url>`, listed under `agents` in the
   scratch settings.
4. **See it work** on screen, not only in a passing test.
5. **Docs in the same commit.** RECIPE.md, and README.md when people see the change. When a screen in
   the README changes, run `scripts/shots.sh` and copy its PNG over the one in `docs/`
   (`missions.png` → `docs/changes.png`, `agents.png` → `docs/agents.png`,
   `new-mission.png` → `docs/new-change.png`). Check `mixed.png` for standalone requests in Changes.
6. **Release** is a push to `main`: people install with `cargo install --git` and `rexo install`,
   which carries `lua/orchestrator.lua` inside the binary. Try `rexo install` against a scratch
   `REX_CONFIG`, never the person's `init.lua`.

## Working beside the person

The person works in Rex while you test, so everything you open in their sessions lands in front of
them.

- **Read freely:** `rex ls`, `rex block ls`, `rex capture`, read-only `rex do -e`, `rex events`.
- **Ask before you write** to their sessions: sending text or keys to a block, focusing, opening
  panes, `rex config reload`, or editing `~/.config/rex/init.lua`.
- **Nothing on GitHub** without asking: tests use public PRs read-only, and a change's real
  builder pushes and opens PRs.
- **Clean up afterwards:** close your test sessions, worktrees and branches, and your scratch
  `REXO_DIR`.

## Rules

- **Made-up names** in tests and docs: `acme`, `octo`, `billing-api`, `example-corp`.
- **Commits:** conventional subjects (`feat:`, `fix:`), no tool or AI attribution.
- **Few dependencies:** ratatui, crossterm, tokio, serde, regex, chrono. GitHub and Rex are reached
  through `gh` and `rex`, not HTTP libraries.
- **GitHub:** the token stays with `gh`. Weft sends text or keys to an agent only after
  the person picks something, or as a step of a change they started: the brief, a review
  pass or their feedback on the findings.

## Decisions

Each was the person's call.

- **Weft, not a board.** One Rust TUI replaces the Node board and palette actions.
  Changes are the main view; the PR board lives on as Agents.
- **The person decides.** They mark every finding fix or drop before sending feedback.
  An agent proposing decisions may come later, confirmed by them.
- **Reviews come from another model family** than the builder by default.
- **One Rex server for now.** `rex.rs` is the seam where more servers (SSH, Tailscale) would go.
- **A session is a Rex session.** Its PRs are the ones its terminals printed or named, and those on
  its agents' branches, not every PR the person authored.
- **A PR belongs to the agent that created it:** the terminal where `gh pr create` printed it, else
  the one agent alone in its worktree on the PR's branch, else the first terminal to name it.
- **No reading agents' transcripts.** Terminal output and short references only.
- **Merging is the person's.** Ready is as far as Weft goes.
