# AGENTS.md

The maintainer's guide to this repo: a PR board for coding agents in Rex. [RECIPE.md](RECIPE.md) is
the spec: what the board shows and every rule it follows. Keep it true with each change.
[README.md](README.md) is for people installing it.

For any Rex API you touch, check `rex <command> --help`, `rex api describe <method>` and the docs
(https://www.superlogical.com/rex/docs/, whole text at `/rex/docs/llms-full.txt`). The installed
Rex is the truth, not memory.

## Change loop

1. **Spec first.** Read the RECIPE sections about the behaviour you're changing.
2. **Logic in the pure modules.** Anything that needs no Rex or GitHub call goes in `model.js`,
   `github.js`, `urls.js`, `rounds.js` or `view.js`, with a test in `tests/`. Done when
   `npm test` is green, and `luajit tests/lua_harness.lua` passes for Lua changes.
3. **Try it.** `node board/board.js --demo --once --width 50` prints a frame without Rex or GitHub.
   For the real thing, `rex config check`, then `rex config reload`, and open the board with
   Orchestrator: Open Board.
4. **See it work** on screen, not only in a passing test.
5. **Docs in the same commit.** RECIPE.md, and README.md when people see the change.

## Working beside the person

The person works in Rex while you test, so everything you open lands in front of them.

- **Read freely:** `rex ls`, `rex block ls`, `rex capture`, read-only `rex do -e`.
- **Ask before you write:** sending text or keys to a block, focusing, opening panes, running an
  action that prompts, `rex config reload`, or editing `~/.config/rex/init.lua`.
- **Clean up afterwards:** close test panes and sessions, and remove test PRs from
  `~/.config/rex/orchestrator/state.json`.

## Rules

- **Made-up names** in tests and docs: `acme`, `octo`, `billing-api`, `example-corp`.
- **Commits:** conventional subjects (`feat:`, `fix:`), no tool or AI attribution.
- **No dependencies:** Node 22 built-ins and Rex's Lua only.
- **GitHub:** the token comes from `gh auth token` and lives only in memory. The board reads
  GitHub, and sends text or keys to agents only after the person picks something.

## Decisions

Carried over from the Herdr board; each was the person's call.

- **A session is a Rex session.** Its PRs are the ones its terminals printed or named, and those on
  its agents' branches, not every PR the person authored.
- **A PR belongs to the agent that created it:** the terminal where `gh pr create` printed it, else
  the one agent alone in its worktree on the PR's branch, else the first terminal to name it.
- **No reading agents' transcripts.** Terminal output and short references only.
- **The list shows what's in play:** open PRs, agents first when they ask. Merged and closed PRs
  are on the kanban.
