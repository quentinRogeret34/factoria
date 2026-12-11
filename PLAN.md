# local-factory - Implementation plan

Local software-factory runtime: a Rust daemon driving the Claude Code CLI, with its
UI delivered as a mod of Herdr (https://github.com/herdrdev/herdr-app). Interactive
Claude Code sessions run in Herdr panes. Factory definitions follow the Open Factory Spec (OFS) v0.1 and live
in their own repository, never in the client's code repository.

## 1. Goals and hard constraints

- **Zero write in the client repository.** No `.claude/`, `CLAUDE.md`, skill, hook or
  config file is ever created in the target repo. Everything is injected through
  Claude Code CLI flags (section 4). Git worktrees are allowed: their metadata goes to
  `.git/worktrees/`, never to tracked files.
- **Local only.** No cloud runner, no webhook receiver, no external service other than
  the model API already used by Claude Code.
- **Claude Code CLI is the only agent runtime.** There is no Rust Agent SDK: the app
  spawns `claude` (interactive in a Herdr pane, or headless with `-p`).
- **OFS-compatible files.** Parse the subset of OFS needed here; unknown keys are
  ignored, never rejected. Local-only extensions are prefixed `x-`.
- **Human keeps control.** Self-improvement only proposes branches; it never merges.

## 2. Repositories

```
~/Developer/local-factory/          # this tool (Rust)
~/Developer/factories/              # factory definitions, one folder per client
  lamy/
    factory.yaml                    # OFS: repositories, defaults, blueprint
    targets.local.yaml              # gitignored: repo name -> local path
    stages/<name>.md
    workers/foreman/worker.md
    workers/<name>/worker.md
    workers/<name>/skills/<skill>/SKILL.md
    skills/<skill>/SKILL.md
    scorers/<slug>/scorer.md
    benchmarks/<suite>/suite.yaml
    benchmarks/<suite>/tasks/<task>.yaml
```

`targets.local.yaml` maps the OFS `repositories` entries to local checkouts, because
paths are machine-specific:

```yaml
repositories:
  lamy-bizy: /home/qrogeret/Documents/Work/lamy-bizy
```

## 3. Process architecture

Two deliverables:

- `lfactory`: single Rust binary (daemon + CLI). No UI, no PTY handling.
- `herdr-mod/`: a JavaScript Herdr mod (`mod.json` + JS, typed against Herdr's
  `herdr.d.ts` / `gpui-kit.d.ts`) that renders the factory views and calls the
  `lfactory` CLI for actions.

Herdr owns the terminals: interactive Claude Code sessions are opened in Herdr tabs or
panes by the daemon through `herdr-app do` (section 5). Herdr's own agents sidebar
shows Working / Blocked / Done / Idle for those panes.

| Command | Role |
|---|---|
| `lfactory server` | Background daemon. Owns state (SQLite), headless subprocesses, Unix socket `$XDG_RUNTIME_DIR/lfactory.sock`. Writes UI snapshots (section 7). |
| `lfactory api <method> [json]` | Generic JSON call to the daemon, prints JSON. Used by the Herdr mod and scripts. |
| `lfactory gate <gate_id> approve|revise [--feedback <text>]` | Resolve a gate (called by the mod buttons). |
| `lfactory mcp --run <run_id>` | MCP stdio server launched by Claude Code via `--mcp-config`. Thin shim: forwards tool calls to the daemon socket. |
| `lfactory hook <event>` | Claude Code hook command. Reads hook JSON on stdin, forwards to the daemon socket, exits 0. |
| `lfactory run <factory> "<task>"` | Start a run from the CLI (same as the mod action). |
| `lfactory score <run_id>` | Run all scorers on a finished run. |
| `lfactory bench <factory> <suite> [--ref <git-ref>]` | Run a benchmark suite against a factory git ref. |
| `lfactory improve <factory>` | Self-improvement loop (section 9). |

Socket protocol: newline-delimited JSON, request/response.

Suggested crates (verify current versions and APIs before use):
`tokio`, `serde`, `serde_yaml`, `serde_json`, `rusqlite` (bundled), `rmcp`
(official Rust MCP SDK) for the MCP server, `clap`, plain `git` subprocess for
worktrees. Herdr is driven only through the `herdr-app` CLI subprocess.

## 4. Injecting the factory into Claude Code without touching the client repo

All flags below are confirmed present in Claude Code 2.1.345 (`claude --help`).

| Need | Flag | Source in the factory |
|---|---|---|
| Skills, agents (workers), hooks | `--plugin-dir <dir>` | Generated plugin dir under `$XDG_CACHE_HOME/lfactory/<factory>/<run>/plugin` built from `skills/`, `workers/*/skills/`, `workers/*/worker.md` |
| Specialist workers as subagents | `--agents <json-or-file>` | Alternative to plugin agents, built from `workers/*/worker.md` |
| Stage / foreman instructions | `--append-system-prompt-file <file>` | `workers/foreman/worker.md` + generated blueprint summary |
| Factory MCP tools | `--mcp-config <file>` | Generated JSON pointing to `lfactory mcp --run <id>` |
| Hooks to the daemon | `--settings <file-or-json>` | Generated JSON: `PostToolUse`, `Stop`, `SubagentStop`, `Notification` -> `lfactory hook <event>` |
| Run correlation | `--session-id <uuid>` | One UUID per run, stored in SQLite |
| Headless stages, scorers, benchmarks | `-p`, `--output-format stream-json` | - |
| Model per worker | `--model <model>` | `worker.md` frontmatter or `factory.yaml` defaults |
| Permissions | `--permission-mode`, `--allowed-tools` | `factory.yaml` governance or worker frontmatter |

Working directory of every session: a git worktree of the target repo created under
`$XDG_DATA_HOME/lfactory/worktrees/<factory>/<run_id>`, on a branch named from the
task. The client repo's own `CLAUDE.md` is still read by Claude Code: that is wanted.

Generated files (plugin dir, mcp json, settings json) live in the cache dir, are
rebuilt at each run start, and are never written inside the target repo or the
factory repo.

## 5. Blueprint execution

Two modes per run, chosen at start:

- **Interactive**: the daemon prepares the worktree and generated config, then opens
  a Herdr tab running `claude` with all flags from section 4:

  ```
  herdr-app do tab.new '{"name":"lamy #42 sql-billing","folder":"<worktree>","argv":["claude","--session-id","<uuid>","--plugin-dir","<dir>","--mcp-config","<file>","--settings","<file>","--append-system-prompt-file","<file>"],"task":"<task text>"}'
  ```

  `argv` shape (array vs string) and `task` behavior must be checked against
  Herdr's `docs/commands.md`. Claude reports progress through MCP tools; the user
  types in the Herdr pane as usual. If no Herdr window is open, `lfactory run`
  prints the equivalent `claude ...` command instead of failing.
- **Headless**: the daemon walks the blueprint itself. Each stage is a
  `claude -p --resume <session>` (or a fresh session per worker when the stage uses a
  different worker). The stage prompt asks for a final JSON block
  `{"outputs": "...", "next": "<stage>", "reason": "..."}`; the daemon validates
  `next` against the allowed transitions.

MCP tools exposed by `lfactory mcp`:

| Tool | Input | Effect |
|---|---|---|
| `factory_get_blueprint` | - | Returns stages, transitions (with `when` text), gates, current stage |
| `factory_enter_stage` | `stage` | Validates the transition from the current stage, records a `stage_event` |
| `factory_report_output` | `stage`, `outputs`, `artifacts[]` (PR URL, files) | Stores the stage outputs |
| `factory_request_gate` | `gate`, `summary` | Blocks until the user decides in the Herdr mod. Returns `{decision: "approved" | "revise", feedback}` |
| `factory_complete` | `summary` | Marks the run done, triggers scorers |

Invalid transition -> tool error with the list of allowed next stages, so Claude
self-corrects.

Gate blocking risk: Claude Code MCP tool calls have a timeout. Check the current way
to raise it (env var such as `MCP_TOOL_TIMEOUT`, to verify) and set it in the
generated settings. Fallback if blocking is not viable: the tool returns
`{"status": "pending"}` and the foreman prompt tells Claude to call
`factory_gate_status` until resolved.

Hooks are the backup signal: if Claude forgets `factory_enter_stage`, the mod still
shows activity (last tool, idle/working/blocked) from hook events.

## 6. Storage (SQLite, `$XDG_DATA_HOME/lfactory/state.db`)

```
factories(id, name, path, git_ref)
runs(id, factory_id, task, mode, session_id, worktree, branch, status, started_at, ended_at, cost_usd, tokens_in, tokens_out)
stage_events(id, run_id, stage, kind, payload_json, at)   -- kind: enter|output|gate_request|gate_decision|hook
gates(id, run_id, stage, gate, summary, decision, feedback, requested_at, decided_at)
scores(id, run_id, scorer, score, max, rationale, at)
bench_results(id, suite, task, factory_ref, run_id, at)
```

Transcript source: the Claude Code JSONL transcript for the run's `session_id`
(locate under `~/.claude/projects/`, path scheme to verify). Store the path, not a copy.

## 7. UI: Herdr mod

Location: `herdr-mod/` in this repo, installed by symlink into
`~/.config/herdr-app/mods/lfactory`, validated with
`herdr-app check ~/.config/herdr-app/mods/lfactory`.

Data flow (daemon -> mod): the daemon writes JSON snapshots to
`$XDG_RUNTIME_DIR/lfactory/ui/` (`runs.json`, `run-<id>.json`, `gates.json`,
`scores.json`, `bench.json`), atomically (write temp + rename). The mod uses
`watchFolder(path)` to re-render on change. No polling, no network.

Actions (mod -> daemon): the mod runs the `lfactory` CLI (mods can run programs):
`lfactory run`, `lfactory gate ...`, `lfactory score`, `lfactory bench`,
`lfactory improve`, and `herdr-app do agent.focus` / `tab` focus to jump to a run's
Claude pane.

Panels (one mod, `props.view` selects the view; register palette entries in
`mod.json` to open each):

| View | Content |
|---|---|
| `runs` | Runs grouped by factory: state, current stage, cost, last score. Enter = focus the Claude pane. |
| `blueprint` | Stages as boxes, current one highlighted, transitions with their `when` text, gates marked. |
| `gates` | Pending gates with summary; Approve / Revise (feedback input). |
| `scores` | Per-run scorer results with rationale and violations (file:line). |
| `bench` | Factory ref A vs ref B per task: scores and cost. |
| `improve` | Proposed `improve/<date>` branch: changed files, score/cost delta. |

Run states shown: `working`, `blocked` (gate pending), `idle`, `done`, `failed`.
Herdr's own sidebar already shows the agent's terminal state; the mod shows the
factory state (stage, gate, score).

Mod API (rendering primitives, available calls, how to spawn a program and read its
output) must be taken from Herdr's `herdr.d.ts`, `gpui-kit.d.ts`,
`defaults/AGENTS.md` and `docs/mods.md`. Do not guess it.

## 8. Scorers

- **LLM-as-a-judge** (`scorers/<slug>/scorer.md`, OFS): run
  `claude -p --output-format json` in the run worktree with the scorer prompt, the
  transcript path and `git diff <base>...HEAD`. Required answer:
  `{"score": n, "max": n, "rationale": "...", "violations": [{"file": "", "line": 0, "rule": ""}]}`.
- **Deterministic** (local extension): frontmatter `x-command: <shell>` in
  `scorer.md`. Run in the worktree; stdout must be the same JSON. Examples for Lamy:
  test files unchanged between `characterize` and `migrate`; PHPStan baseline entry
  count not increased.
- Scorers run automatically on `factory_complete` and on demand.

## 9. Benchmarks and self-improvement

Benchmark task (`tasks/<task>.yaml`): `repository`, `base_sha`, `prompt`, optional
`reference_ref` (human solution, e.g. a merged `refacto/sql-*` branch). Run: worktree
at `base_sha`, headless run, gates auto-resolved by suite policy
(`x-gate-policy: approve|fail`), then all scorers. `--ref` checks out the factory repo
at that git ref into the cache dir so two factory versions can be compared.

`lfactory improve <factory>`:
1. Select the N lowest-scored runs since the last improvement.
2. Headless `claude -p` in a worktree of the **factory repo**: input = scorer
   rationales, violations, transcript paths; task = propose edits to `skills/`,
   `workers/`, `stages/` only.
3. Commit the edits on branch `improve/<date>` in the factory repo.
4. Run the benchmark suite on `main` and on `improve/<date>`.
5. Mod `improve` view: diff + score/cost delta per task. Merge stays manual (git).

## 10. Milestones and acceptance criteria

| # | Scope | Done when |
|---|---|---|
| M0 | Cargo workspace, `clap` CLI, OFS parser for `factory.yaml`, `stages/`, `workers/`, `scorers/`, `targets.local.yaml` | `lfactory validate <factory>` reports errors with file:line on the Lamy example |
| M1 | Daemon + socket + SQLite + UI snapshots; Herdr mod with `runs` and `blueprint` views | Mod shows the Lamy blueprint graph; restarting the daemon keeps state |
| M2 | Interactive run: worktree, generated plugin/mcp/settings, Claude opened in a Herdr tab via `herdr-app do`, MCP tools, hook forwarding | A run on Lamy shows live stage changes in the mod; `git status` in the client repo is clean after the run |
| M3 | Gates in the mod | `factory_request_gate` blocks; Approve/Revise in the mod unblocks Claude with the feedback |
| M4 | Scorers (LLM + `x-command`) | `lfactory score` stores scores; `scores` view shows them |
| M5 | Headless mode + benchmarks | Two factory refs compared on 2 Lamy tasks with score and cost table |
| M6 | `improve` | Branch created in factory repo, benchmark delta displayed, nothing merged automatically |

Each milestone ships with at least one integration test. For anything that calls
`claude`, use a fake `claude` script on `PATH` that emits recorded stream-json, so the
tests run without the API.

## 11. Out of scope (v1)

Webhooks, cron automations, cloud runners, Windows, multi-user, standalone UI outside
Herdr, OFS features not listed above (network policies, cloud identity, secret references).

## 12. Example factory: Lamy (to create in `~/Developer/factories/lamy`)

```yaml
# factory.yaml
version: "0.1"
repositories:
  - name: lamy-bizy
defaults:
  model: <model id>
blueprint:
  worker: foreman
  start:
    to: characterize
  stages:
    characterize:
      worker: implementer
      prompt: Write a functional test of the repository against the current DBAL code and make it pass.
      outputs: Test file path and green test run output.
      to: migrate
    migrate:
      worker: implementer
      inputs: Test from characterize.
      prompt: Migrate the entity and repository to Doctrine ORM without modifying the test.
      outputs: Changed files and green test run output.
      gates:
        schema_signoff:
          when: A Doctrine migration or SQL schema change is produced.
          prompt: Review the schema change.
          outputs: "'approved' or 'revise' with feedback."
      to:
        - stage: verify
          when: Tests are green and the gate, if any, is approved.
        - stage: migrate
          when: The gate returned 'revise' or tests fail.
    verify:
      worker: implementer
      prompt: Run phpstan and the full test suite; the PHPStan baseline must not grow.
      outputs: phpstan and test summaries.
      to: handoff
    handoff:
      worker: foreman
      prompt: Summarize the work and list the branch. Do not commit or push.
      to: end
```

Scorers: `conventions` (LLM, rules from the Lamy `AGENTS.md`), `iso-behavior`
(`x-command`), `phpstan-baseline` (`x-command`). Benchmark suite `sql-refacto` built
from merged `refacto/sql-*` branches.

Lamy rules to respect in every worker prompt: no commit or push by the agent, no
`Co-Authored-By` trailer, no code comments.

## 13. To verify before or during implementation

- Exact OFS v0.1 schemas: read `SPEC.md` and `schemas/` in
  https://github.com/warpdotdev/open-factory-spec and align the parser.
- Claude Code: MCP tool timeout setting, hook event names and stdin payload, transcript
  path for a given `--session-id`, plugin directory layout expected by `--plugin-dir`.
- `rmcp`: current API.
- Herdr (https://github.com/herdrdev/herdr-app): `herdr-app do tab.new` argument
  shapes (`argv`, `task`, `folder`), how to target/focus a tab later (ids returned?),
  `herdr-app status` / `ls` output format, mod API (`herdr.d.ts`, `gpui-kit.d.ts`,
  `defaults/AGENTS.md`), how a mod spawns a program and reads its stdout, whether
  `watchFolder` works on `$XDG_RUNTIME_DIR`. `herdr-app --skill` prints the agent
  guide for driving the window: read it first.
