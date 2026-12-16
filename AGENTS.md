<!-- TRELLIS:START -->
# mini-trellis

This project uses mini-trellis as a memory layer. Working knowledge lives under `.trellis/`:

- `.trellis/spec/` — durable contracts (short markdown; read `index.md` first)
- `.trellis/research/` — cross-task research by recurring question (`<topic>.md`; `README.md` is not a topic)
- `.trellis/workspace/` — per-developer journals

Save project knowledge with `/mini-trellis:remember` (Claude/OpenCode), `/mini-trellis-remember` (Pi/OMP/Kiro/Antigravity/Droid/Trae), `$mini-trellis-remember` (Codex/ZCode), or the `mini-trellis-remember` skill (Cursor and DeepSeek Harness). Before proposing a design, changing existing behavior, or answering how this project does something, use the relevant project knowledge. If the current context is insufficient, check `.trellis/index.md` and open the entries that apply. Use `mini-trellis mem recall` when project documents may fill the remaining gap, or `--source history` for original dialogue. If evidence is still insufficient, try one query rewrite grounded in a project term. Stop when the evidence suffices, and skip lookup for unrelated work. Promote lasting boundaries into spec with `mini-trellis-update-spec`.

When the user confirms or corrects a project rule, save it through remember even without an explicit “remember” request, unless they ask not to save. An agreed future policy is recorded as agreed, not implemented. Save findings with evidence that another task can use for a specific decision. Questions, reviews, ordinary edits and unconfirmed proposals need no new record. New installs write notes without an automatic git commit; use `mini-trellis doctor` to check host wiring and `mini-trellis refresh --dry-run` before refreshing assets.

Keep one current rule in the document that already owns it. Preserve conditions with their rules: “when X, do not Y” must not become “never Y.” Unconfirmed scope, exceptions, and implementation choices stay open or are labeled as inference, not added to the contract.

For a confirmed update, use remember to edit the existing topic, verify the saved section once and finish. A journal entry is optional, including in older installations whose stock mini-memory guide required one. For the same event and outcome, link to the original entry as written. For a separate entry requested by the user or a new milestone worth dating, record it and check the entry/index row. Keep status, tests and next steps in the existing plan or report. Complete these authorized steps in the same turn without asking again between writes. Reuse returned file contents while unchanged instead of repeating reads. Journal-only success is not topic success; report partial writes accurately. New notes follow the requested or discussion language; updates preserve the document language.

For a memory-only update, reply with one short sentence linking the actual files updated; expand for conflicts or partial writes. In a development task, include the links briefly with the requested result. Update affected README/docs/spec/research descriptions, including stale implementation status, in the same turn as the code. This maintenance needs no separate remember request or new journal entry.

When recall excerpts already answer the question with source and qualifiers, cite them and stop. Expand only missing context; do not repeat a lookup or fall back to dialogue-only `search` merely to reconfirm sufficient evidence.

Use project knowledge or supply Markdown/text exports when working with earlier ZCode, Kiro, or OMP conversations. To organize selected past sessions or supplied exports into project knowledge, use `mini-trellis-session-insight`, update existing documents, and preserve sources.

mini-trellis does not create or drive tasks.

Managed by mini-trellis. Edits outside this block are preserved.
<!-- TRELLIS:END -->

# AGENTS.md

## Source of truth
- Prefer `justfile`, root `Cargo.toml`, and `src/zot-cli/src/main.rs` over prose when they differ.
- `skills/zot/SKILL.md` is worth checking for real operator workflows around `doctor`, write actions, and workspaces.

## Workspace map
- This is a Rust workspace (`edition = 2024`, `rust-version = 1.89`) with 5 crates under `src/`:
  - `zot-cli` — binary crate for `zot`; real CLI entrypoint is `src/zot-cli/src/main.rs`
  - `zot-core` — config, models, errors, JSON envelope
  - `zot-local` — local `zotero.sqlite` reads, PDF extraction/cache, workspace/RAG
  - `zot-desktop` — loopback-only Zotero Desktop connector integration
  - `zot-remote` — Zotero Web API writes, Semantic Scholar, embeddings
- Ignore `ref/` when reasoning about the active app: it is a legacy/reference Python implementation, not part of the Rust workspace.

## Dev commands
- Main verification command is `just ci`.
- `just ci` is a pure check alias for `just ci-check`; it runs fmt, locked workspace check,
  clippy, tests, version guards, and canonical-skill mirror checks without rewriting files.
- Use `just version-sync` and `just skills-sync` only when intentionally regenerating versioned
  skill metadata or local mirrors.
- Focused commands:
  - `cargo check -p zot-cli`
  - `cargo test -p zot-local`
  - `cargo run -q -p zot-cli -- ...` for one-off CLI runs without installing
- Release/local install:
  - `just build`
  - `just install`

## Runtime habits that matter
- For any new environment, any write action, any PDF extraction issue, any workspace indexing/query issue, or any “why is this broken” report, run `zot --json doctor` first.
- If `zot` is not installed, use `cargo run -q -p zot-cli -- --json doctor`.
- Pick one invocation path for the whole session (`zot ...` if installed, otherwise `cargo run -q -p zot-cli -- ...`) and keep it consistent.
- Prefer `--json` for agent-driven runs. The CLI returns a standard envelope:
  - success: `{"ok": true, "data": ..., "meta": ...}`
  - failure: `{"ok": false, "error": {"code": "...", "message": "...", "hint": "..."}}`

## Read/write boundaries
- Local SQLite (`zot-local`, `zotero.sqlite` plus attachment storage) remains read-only. Zotero 10+ Local API supports authenticated local writes through `zot-desktop` for `item update`, collection membership, and single-key collection delete with explicit `--write-backend local`.
- The built-in connector (`zot-desktop`) is import-only. The connector imports new BibTeX/RIS into Zotero's currently selected writable target. The connector does not update, merge, tag, note, or mutate collections.
- Other library mutations go through the Zotero Web API via `zot-remote`. Existing commands default to Web; local writes preview by default and require `--confirm --expected-server-id ... --expected-version ...`. Collection delete can explicitly use local preview and confirm, bound to the Server ID, the collection object version, and the descendant SHA-256. Collection rename and reparent stay on the Web API. Never automatically switch transports.
- Never write `zotero.sqlite` directly.
- `zot mcp serve` is scaffolded but currently returns `mcp-not-implemented`; do not build workflows around MCP yet.

## Config and scope quirks
- Config and state paths come from `dirs::config_dir()` (`AppConfig::config_dir` / `config_file` / `state_dir` in `src/zot-core/src/config.rs`). Do not present `~/.config/zot/...` as a universal path.
- Runtime truth is `zot --json doctor` / `zot --json config show` (`doctor.data.config_file`).
- Typical examples (label the platform):
  - Linux/XDG: `~/.config/zot/config.toml`
  - macOS: `~/Library/Application Support/zot/config.toml`
  - Windows: `%AppData%\zot\config.toml` (example: `C:\Users\<user>\AppData\Roaming\zot\config.toml`)
- Supported env overrides are:
  - `ZOT_DATA_DIR`
  - `ZOT_LIBRARY_ID`
  - `ZOT_API_KEY`
  - `ZOT_EMBEDDING_URL`
  - `ZOT_EMBEDDING_KEY`
  - `ZOT_EMBEDDING_MODEL`
  - `SEMANTIC_SCHOLAR_API_KEY`
  - `S2_API_KEY`
- `--library` only accepts `user` or `group:<id>`.

## Workspace / RAG storage
- Default workspace root is `AppConfig::state_dir().join("workspaces")` in `src/zot-local/src/workspace.rs`.
- Typical examples (label the platform):
  - Linux/XDG: `~/.config/zot/workspaces`
  - macOS: `~/Library/Application Support/zot/workspaces`
  - Windows: `%AppData%\zot\workspaces`
- Each workspace is stored as `<name>.toml`.
- Index sidecar is `<name>.idx.sqlite`.
- Workspace PDF cache sidecar is `.md_cache.sqlite` in the workspace root.
- Workspace names must be kebab-case (`llm-safety` style).

## Constraints and repo hygiene
- Every workspace member inherits lints that forbid `unsafe`, `dbg!`, `todo!`, and `unwrap()`.
- `.github/workflows/ci.yml` runs the pure gate on Linux, Windows, and macOS, checks Rust 1.89
  MSRV, and includes dependency security and unused-dependency jobs. Local `just ci` remains the
  source of truth for the stable build/test sequence.
- Tests are mostly inline crate tests. `src/zot-cli/tests/` also has integration targets
  (`json_error_contract.rs`, `workspace_version_guard.rs`). `cargo test --workspace` remains
  the expected gate.
- Treat `target/`, `.omx/`, `.claude/`, workspace index files, and PDF cache files as generated state, not source.

## Agent skills

### Agent harnesses

Claude Code, Codex, Grok Build, Kimi Code, and Oh My Pi (OMP) share this file. Claude Code does not auto-read `AGENTS.md`; tracked root `CLAUDE.md` imports this file with `@AGENTS.md`. Five-tool matrix, sources, and evidence levels: `docs/agents/harnesses.md`.

Trellis supports the platform IDs `claude`, `codex`, `grok`, `kimi`, and `omp`. The local renderer maps `claude` / `kimi` / `omp` to `Claude Code` / `Kimi Code` / `Oh My Pi`. Rendered workflow text proves routing only; client rule discovery, hooks, and context injection require separate runtime evidence.

Codex uses the explicit project setting `codex.dispatch_mode: inline` in `.trellis/config.yaml`. This Codex-only setting overrides the generated Trellis default `auto`; implementation and checks load task context in the main session. Other platforms follow their matching workflow sections and available native tools.

Grok Build and Kimi Code have matching workflow sections with pull-based context loading. After user approval, artifact review, and `task.py start`, use the installed native entrypoint and the rendered Phase 2 instructions. A dispatched prompt starts with `Active task: <task path>`; the agent reads the task artifacts, context manifest, and referenced specs before work. Native dispatch must be available and authorized. If dispatch is unavailable, report the limitation and load the same context before an authorized inline fallback. Details: `docs/agents/harnesses.md`.

Planning does not authorize implementation. Harness capability does not authorize delegation, external actions, or a model change. Use strong models for planning and final review; use a verified lower-cost model only for approved work with fixed files and checks. If session identity is missing, set `TRELLIS_CONTEXT_ID` in the current process only. Do not write the user's global environment.

### Issue tracker

Issues and specs are tracked in GitHub Issues for `bahayonghang/zotero-cli` (do not create, comment on, label, or close GitHub issues without explicit authorization). See `docs/agents/issue-tracker.md`.

### Triage labels

The repo uses the canonical five-label triage vocabulary. See `docs/agents/triage-labels.md`.

### Domain docs

This repo uses the single-context domain-doc layout. See `docs/agents/domain.md`.

### Performance and behaviour limits

Operational ceilings (semantic search O(N), embedding batch size, LIKE escape
semantics, Scite chunking, PDF outline depth, polite-pool email, envelope
`api_version`). See `docs/agents/limits.md`.
