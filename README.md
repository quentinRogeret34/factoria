<p align="center">
  <a href="https://factoria.qrogeret.xyz">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/readme/banner-dark.png">
      <img src="assets/readme/banner-light.png" alt="Factoria: a software factory that runs on your machine" width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <a href="https://github.com/quentinRogeret34/factoria/releases/latest"><img src="https://img.shields.io/github/v/release/quentinRogeret34/factoria?style=flat-square&color=18181b&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon-18181b?style=flat-square&logo=apple" alt="macOS Apple Silicon">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20egui-18181b?style=flat-square&logo=rust" alt="Built with Rust and egui">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-18181b?style=flat-square" alt="License Apache-2.0"></a>
</p>

<p align="center">
  <a href="https://factoria.qrogeret.xyz">Website</a> ·
  <a href="https://github.com/quentinRogeret34/factoria/releases/latest">Download</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#a-factory-folder">Factory format</a> ·
  <a href="#command-line">CLI</a>
</p>

---

Factoria runs every coding task through a blueprint you version: plan, implement, review, verify. Agent CLIs do the work in isolated git worktrees, you approve the steps that matter, and every run is scored.

Factories are plain folders that follow the [Open Factory Spec](https://github.com/warpdotdev/open-factory-spec) (OFS) v0.1, the open, MIT-licensed format published by Warp. They live in their own repository, never in the client's code: nothing is written to the target repository except the branch the agents work on.

## Features

- **Blueprints**: stages, workers, transitions and gates described in YAML, with a live graph of each run.
- **Several agent CLIs**: Claude Code, Codex, Gemini CLI, OpenCode and Antigravity, detected on the machine and set up per profile (account folder, model, gateway such as OpenRouter or Ollama).
- **Interactive or headless runs**: drive the agent in an embedded terminal, or let the daemon walk the blueprint stage by stage.
- **Gates**: a run stops for your approval on a plan, a diff or a release, and resumes on approve or revise.
- **Scores**: scorers grade each run (tests, lint, diff size, plan adherence) with a justification.
- **Benchmarks**: replay a suite of reference tasks after each blueprint change and compare refs.
- **Self-improvement**: proposals touch only `skills/`, `workers/` and `stages/`, on an `improve/<date>` branch. Nothing is merged for you.
- **GitHub**: pull requests and checks per run, with per-client `gh` accounts.
- **Desktop app**: native egui app with light and dark themes, in English and French.

## Install

### macOS app

Download the `.dmg` from the [latest release](https://github.com/quentinRogeret34/factoria/releases/latest) (Apple Silicon) and drag Factoria to Applications. The app is not notarized: on first launch, right-click it and choose Open, or run:

```sh
xattr -dr com.apple.quarantine /Applications/Factoria.app
```

### From source

Requires Rust 1.95 or newer and at least one supported agent CLI on the `PATH`.

```sh
make run            # build and launch the desktop app (release)
make install        # install the lfactory binary into ~/.cargo/bin
```

To build the macOS bundle, install [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) and run `cargo packager --release`. The `.dmg` lands in `target/release/`.

## Quick start

1. Launch the app and open the settings. The **Agent CLIs** card lists the CLIs found on the machine: create a profile for one in a click.
2. Click **New project**: pick a folder for the factory, the local path of the repository to work on, and optionally a template to copy.
3. Click **New run**, describe the task, choose a branch name and a mode, and launch.

## A factory folder

```
my-factory/
├── factory.yaml          # repositories, workerDefaults, mcpServers, blueprint
├── targets.local.yaml    # Factoria only, gitignored: repository name -> local checkout
├── stages/               # stage prompt files referenced by blueprint
├── workers/              # worker.md per worker, with its own skills/
├── skills/               # shared skills (SKILL.md)
├── scorers/              # scorer.md per scorer
├── benchmarks/           # suites of reference tasks
├── automations/          # event- or cron-driven triggers (automation.md)
├── runners/              # execution environment definitions
└── webhooks/             # inbound webhook sources
```

Everything except `targets.local.yaml` follows [OFS v0.1](https://github.com/warpdotdev/open-factory-spec/blob/main/SPEC.md). Factoria adds `targets.local.yaml` to map repositories to local checkouts. `factory.yaml` `mcpServers` are injected into runs and `automations/` cron triggers feed the Scheduler; event webhooks and remote runners are validated and ready for future execution engines.

```yaml
schemaVersion: "0.1"
name: my-factory
codeForges:
  - github
repositories:
  - owner: my-org
    name: app-backend
workerDefaults:
  model: claude-sonnet-4-6
blueprint:
  worker: foreman
  start:
    to: plan
  stages:
    plan:
      worker: foreman
      prompt: Analyze the task and outline a concise plan.
      gates:
        plan_signoff:
          when: Always.
          prompt: Review the plan before any code is written.
          outputs: "'approved' or 'revise' with feedback."
      to: implement
    implement:
      worker: implementer
      x-model: sonnet
      prompt: Implement the plan and add tests.
      to: verify
    verify:
      worker: implementer
      prompt: Run linters and tests.
      to:
        - stage: end
          when: All checks pass.
        - stage: implement
          when: Checks fail.
```

Unknown keys are rejected per OFS v0.1 (`additionalProperties: false`). Local extensions start with `x-`, for example `x-model` (model of a stage), `x-profile` (default launch profile) or `x-client` (grouping in the sidebar).

## Command line

The `lfactory` binary is both the app and a CLI. Run `lfactory --help` for every option.

| Command | What it does |
|---|---|
| `lfactory` / `lfactory app [path]` | Launch the desktop app |
| `lfactory init <dir>` | Scaffold a new factory folder |
| `lfactory validate <factory>` | Validate a factory against OFS v0.1 |
| `lfactory sync [dir]` | Register every factory found under a folder |
| `lfactory run <factory> <task>` | Start a run for a task |
| `lfactory gate <id> <decision>` | Approve or revise a pending gate |
| `lfactory score <run-id>` | Run every scorer on a finished run |
| `lfactory bench` | Run a benchmark suite against a git ref |
| `lfactory improve` | Run the self-improvement loop |
| `lfactory report` | Runs, costs, tokens and scores per client and factory |
| `lfactory gc` | Prune old run worktrees and caches |
| `lfactory server` | Run the daemon on its own |

The Makefile wraps the common ones: `make help` lists them.

## How it works

- A local daemon keeps state in SQLite and listens on a Unix socket. The app starts one if none is running.
- Each run gets its own git worktree and a generated config (plugins, MCP server, hooks, system prompt) passed to the agent CLI through flags, so the target repository is never modified.
- Gates and stage transitions reach the daemon through an MCP server (`lfactory mcp`) and hooks (`lfactory hook`).
- Data lives in `~/.local/share/lfactory` (override with `LFACTORY_DATA_DIR`), caches in `~/.cache/lfactory`, the socket in `$XDG_RUNTIME_DIR` or the temp folder.

## Development

```sh
make test       # tests, warnings denied
make clippy     # lints, warnings denied
make fmt
```

The design file is `design-plans/design.fig` (OpenPencil): design system, app screens and website.

## License

Factoria is released under the [Apache License 2.0](LICENSE). The bundled Geist fonts are under the SIL Open Font License and the Lucide icons under the ISC license; their license files sit next to them in `assets/`.
