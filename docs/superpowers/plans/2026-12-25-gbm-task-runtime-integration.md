# Git Branch Manager Task Runtime Integration Plan

> **For agentic workers** — Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task by task. Checkboxes track implementation.

**Goal** — Keep Git Branch Manager responsive during startup, large loads, cache maintenance and repository changes while preserving observable results and safe shutdown.

**Architecture** — Import the public `lane_runtime` API and create one session per TUI or command invocation. GBM owns domain tasks, typed events, repository identity, cache consistency and quit policy. The runtime schedules workers, orders exclusive claims and prerequisites, and reports lifecycle state.

**Tech stack** — Rust 2021, ratatui/crossterm, git2, managed Git and gh subprocesses, rusqlite and the existing PTY harness.

**Spec** — This plan defines the application contract. Read the [runtime public contract](2026-12-25-task-runtime-crate.md#public-contract) and [safe shutdown design](../specs/2026-09-25-safe-shutdown-design.md) before implementing.

## Global constraints

- Require a tested runtime dependency and completed [safe shutdown implementation](2026-09-25-safe-shutdown.md) before migrating live work. Recheck current file locations and active shell-outs against those changes. Preserve independent changes and keep local development version edits out of commits.
- One non-cloneable event receiver per session. Only the TUI dispatcher or the command driver drains it. Producers get cloneable clients. Keep Crossbeam internals outside the adapter.
- Maximum input-to-new-frame latency is **150 ms**. Start with at most 32 events or 5 ms per UI turn, whichever comes first. Measure actual frame latency. Bound individual application steps as well as event counts.
- UI work consists of in-memory requests, snapshots, bounded result application and drawing. Keep repository discovery, Git, subprocesses, SQLite, config I/O, expensive sorting, cloning and result preparation on workers. Keep repository handles and connections on their owning threads. Pass owned values or immutable shared data.
- Keep task metadata and recent history in session memory. Preserve the existing operation status, results and quit UI. A general task viewer or control modal requires separate scope.
- For each task add its failing regression first, run the focused command, implement, rerun to green and run `cargo build`. Review the gate before advancing.

## Review focus

1. A full queue must leave the original request recoverable and no phantom loading or action state.
2. An early fetch and a stale Graph update must never publish an obsolete first frame.
3. A delayed fill must never undo a cache clear or authoritative correction.
4. Linked worktrees, cancelled mutations and both fetch paths must share one ordering boundary.
5. Latency probes must observe a new response while work is blocked, including with SQLite entirely disabled.

## Task 1 — Import and bind the session to safe shutdown

**Files** — Root `Cargo.toml`, `Cargo.lock`, `src/lib.rs`, new `src/tasks/{mod,events,session}.rs`, `src/main.rs`, `src/terminal.rs`, `src/app/{mod,construct,event_loop,drain}.rs`, `src/dump.rs`, the shutdown gate and `tests/integration/{main,task_session}.rs`.

- [ ] Verify the shutdown gate already freezes dispatch, tracks unsafe scopes, grants scoped recovery permits and manages child registration, signal handling, pipe drainage, reaping and terminal restoration. Run `cargo test shutdown` and verify actual coverage. Complete missing prerequisite work in its owning plan before cutover.
- [ ] Under `[dependencies]` use `lane-runtime = { version = "0.1.0", path = "crates/lane-runtime" }` for a local package, adjusting the path to the verified checkout. Once a compatible release exists use `lane-runtime = "0.1.0"` instead, matching the published name and version. Require no registry upload for local development. Verify `cargo tree -p git-branch-manager` resolves one intended copy.
- [ ] Register `task_session` tests in the integration root. Run `cargo test task_session` for an immediate cancel, delayed consumer, rejected admission, receiver loss and a dispatch racing quit. Assert a frozen session cannot begin an unrelated operation.
- [ ] Implement `TaskSession::start` around `TaskManager::<GbmEvent, RepoKey>::start`. Configure 128 logical slots and 128 history entries, 1–4 general workers based on available parallelism, one reserved interactive worker and a dedicated FIFO writer with one worker. Account for repository work in the general pool. Define `RepoKey` from the canonical common Git directory on a worker. Fail closed on unresolved identity.
- [ ] Wire freeze to the existing shutdown gate. Close the shared start gate before requesting runtime freeze, await acknowledgement without blocking input, then inspect queued and active blockers. A racing dispatch must either register inside the gate or stay pending without touching the repository. Keep one owner for activity permits and child cleanup.
- [ ] Give `App` the TUI receiver and the dump driver its own receiver in command mode. Route `TaskEvent<GbmEvent>` by ID and domain token through one dispatcher. Distinguish stages, control decisions and terminal outcomes. Consume progress via snapshots. Perform stale-result checks even on terminal errors. Clear settled bookkeeping even when ignoring a stale payload.
- [ ] On `SubmitError::Full(task)` retain user intent for explicit retry and show **Busy with other work. Try again shortly.** Do not allocate an operation row, advance a generation or leave a spinner running. Keep closed-session errors distinct. Coalesce background refresh requests only when equivalent. Never automatically retry a mutation.

**Gate** — Saturate all slots and stage credits. Verify input and shutdown still work, a control reply and terminal outcome arrive exactly once, and only the owning dispatcher reads events.

## Task 2 — Startup, staged branches and Graph

**Files** — `src/main.rs`, `src/config.rs`, `src/phase1.rs`, `src/ahead_behind.rs`, `src/app/{mod,construct,loading,drain,refresh,settings}.rs`, `src/git/graph/{load,refs,state,relationships}.rs`, `src/view/graph/mod.rs`, new `src/tasks/{startup,graph}.rs`, `tests/integration/{graph/,pty_tui.rs}`.

- [ ] Add tests for a blocked discovery, reordered loads, stale enrichment and a fetch before the first Graph frame. First extend `pty_tui.rs` with a reusable launcher, matching only after a recorded output offset, a key-to-frame timer and a test-gated child barrier. Run `cargo test graph`, `cargo test phase1` and fresh-cache PTY probes with startup, Graph collection and enrichment blocked, following Task 6's measurement rules. SQLite-disabled runs belong to Task 6. Capture the failing input-to-frame measurement before moving the work.
- [ ] Draw a loading frame before discovery and initial cache access. Move config load/migration, repository discovery, base detection, initial view requests and launch verification into owned tasks. Defer pruning from the entrypoint to background maintenance and route it through the writer in Task 3. Handle discovery errors through terminal restoration. Preserve CLI overrides and view preload options.
- [ ] Publish `Fast` first under one logical load. Keep `MergeBaseCommits` before `MergeStatuses` and allow `AheadBehind` to arrive independently after `Fast`. Preserve audit corrections arriving between stages. Share tracking counts only for identical tip/upstream OID pairs. Prepare cache inputs for subsequent checks off the UI thread, including refresh paths.
- [ ] Search `rg -n 'graph_repository_state|GraphRepositoryState::capture' src`. Remove the write-only field, constructor initialization, assignment in refresh and redundant full scan in `App::drain_channels`. Preserve complete before/after captures for mutations and fetch. Test a capture counter showing no extra initial scan.
- [ ] Capture generation at request time. Carry it through results and enrichment, including failures. Check Graph revision, max count, remote inclusion, base and line style before applying updates. Discard superseded work without restamping it with the current generation.
- [ ] Stage the initial snapshot privately while replaying pending deltas in order, including arrivals during replay. Publish only the reconciled result. On observation failure, missing baseline or incompatible delta, request a fresh generation. Move expensive snapshot copies and transformations to workers and apply prepared chunks within the UI budget.

**Gate** — Assert no obsolete first frame, duplicate tracking calculation or UI-thread repository/cache work. Confirm errors, changes to Graph options and reloads during enrichment leave current state intact.

## Task 3 — Move all SQLite writes together

**Files** — New `src/tasks/cache.rs`, `src/git/cache/{mod,db,entries,persist,prune}.rs`, `src/main.rs`, `src/phase1.rs`, `src/git/branch/{mod,remote}.rs`, `src/git/{squash_loader,cherry_loader}.rs`, `src/git/diagnostics/{mod,verify,workers}.rs`, `src/git/graph/{patch,relationships}.rs`, `src/app/{drain,refresh}.rs`, `src/dump.rs`, `tests/integration/cache_audit.rs`.

- [ ] Run `cargo test cache` with new tests for commit, rollback, queue overload, competing connections, stale epochs, delayed corrections and pruning while a database is open. Inventory all production writers with `rg -n '\.save\(|execute_batch|\.execute\(|transaction\(|prune_stale_caches|remove_file|patch_id' src`. Trace implicit writes on connection open and read paths.
- [ ] Add owned `CacheDelta` values with repository, original base, input identity, epoch and bounded dirty rows. In one cutover route schema creation and migration, journal setup, every save including `src/git/branch/mod.rs`, patch IDs and diff text, audit corrections, clear and pruning through the serial writer. Restrict write entry points to that adapter. Keep separate short read transactions on background connections and preserve cross-process busy handling.
- [ ] Keep derived fills optional. Report the computation when its result is ready. Track accepted writes separately through commit or rollback. Bound pending data by bytes and count, merge compatible deltas only within the same scope and ordering interval, and record skipped or failed fills. Discard waiting optional fills under pressure or shutdown.
- [ ] For acknowledged maintenance return `TaskExit::After` with an unkeyed serial writer prerequisite that succeeds only after commit. Run the dependent refresh only on success. Surface rollback, rejection and cancellation without claiming success. For read-your-write use the same transaction or an acknowledged continuation. Never hold a worker, transaction or repository claim waiting for another task or UI event.
- [ ] Clear rows and advance the scoped epoch in one transaction. Capture the epoch before computation and verify it in the write transaction, alongside input identity and audit precedence. Reject stale writes even if submitted after clear. Preserve dirty-row merging and ensure an older computed value cannot overwrite a verified correction. Keep live database and sidecar files intact. Prune only demonstrably inactive artifacts, skipping uncertain ownership or concurrent use.
- [ ] Test dispatch with one general worker and a stalled event consumer. Verify that delivery delay cannot postpone dependency readiness, rollback suppresses dependent reads, and optional write failure keeps useful results. Repeat the inventory and explain every remaining low-level write site.

**Gate** — Run `cargo test cache`, `cargo test patch` and `cargo test dump`. Verify the writer owns all maintenance and a normal exit waits for a transaction in progress.

## Task 4 — Group loaders and migrate remaining reads

**Files** — New `src/tasks/loaders.rs`, `src/git/{squash_loader,cherry_loader,pr_loader,commit_details,tags,worktree}.rs`, `src/git/branch/remote.rs`, `src/git/graph/{patch,cherry,squash,relationships}.rs`, `src/git/diagnostics/workers.rs`, `src/app/{loading,drain,refresh,keys_views,delete_preflight}.rs`, `src/dump.rs`, `tests/integration/{dump,commit_details,remotes,worktree_list}.rs`.

- [ ] Add tests with one general worker, reversed completion order, superseded requests and cancelled groups. Run `cargo test squash`, `cargo test cherry`, `cargo test worktree` and `cargo test dump`.
- [ ] Replace private thread pools and feature receivers with public tasks or `FanOut` batches for branch checks, remote enrichment, Graph patches, diagnostics, PRs, tags and worktrees. Use one logical parent per group, count-sized temporary FIFOs, bounded windows and indexed worker reductions. Preserve deterministic row order and partial failures. Finalize once after child settlement. Retain generation checks and expose aggregate progress.
- [ ] Route short cancellable reads such as commit details to the reserved lane. Apply queue expiry and cooperative deadlines where safe. Promotion must respect key ordering and batch constraints. Supersede obsolete requests and keep non-interruptible calls visible through real settlement.
- [ ] Remove residual synchronous Git and config I/O from handlers, preflight, settings and refresh. Audit `rg -n 'thread::spawn|Command::new|Repository::|BranchCache::|Config::' src`. Keep managed process helpers inside worker budgets. Document remaining infrastructure threads.
- [ ] Drive all noninteractive views through their own session dispatcher. Permit waiting outside the TUI. Preserve enriched output, colors, errors, deprecated aliases and exit codes. Ensure no worker drains the receiver or joins a dependent worker.

**Gate** — Run the focused tests and compare command output on fixture repositories. Confirm group completion under full admission and prompt interactive reads while general workers are saturated.

## Task 5 — Serialize confirmed actions and both fetch paths

**Files** — New `src/tasks/mutations.rs`, `src/job_queue/{mod,queue,execute,cascade}.rs`, `src/app/{loading,refresh,drain,overlay_keys,event_loop}.rs`, `src/git/graph/state.rs`, shutdown and operation helpers, `tests/integration/{local_ops,remote_ops,worktree_ops,pty_tui}.rs`.

- [ ] Add a barrier test across linked worktrees queuing a confirmed mutation, automatic fetch, manual fetch and a stable read. Run `cargo test job_queue` and `cargo test fetch`. Assert FIFO on the canonical common directory, concurrent unrelated repositories and no overtaking during cancellation cleanup.
- [ ] Replace the action queue's thread launcher with a presentation adapter keyed by runtime ID. Preserve confirmation, target and remote selection, cascade order, progress, results and draining status. Submit both fetch paths and every ref-changing step through the same exclusive `RepoKey`. Remove duplicate dispatch and independent advancement logic.
- [ ] Distinguish ordering from success. A stable read joins the same key FIFO and holds exclusivity through the read even after earlier failure. Use `After` only for unkeyed success-dependent preparation, preserving the mutation's FIFO position while waiting without an active claim. Reject nested keyed prerequisites and test that no queued mutation stalls on rejection. Concurrent reads validate generation before publication.
- [ ] Keep before capture, operation, cleanup, after capture and delta construction within the claim. Return owned partial results and observations even after a cancellation request. Reconcile changed state on failure, falling back to reload on incomplete observation. Publish only after releasing the claim. Retain the worker and claim through non-interruptible calls and subprocess reaping.
- [ ] Exercise `Stay`, `Discard & quit` and `Run & quit` against the frozen queue. Only the last permits pending confirmed actions during exit. Settling an active job cannot advance the queue by itself. Signals discard pending actions, restore the terminal and wait safely. Verify a stuck child requires explicit second confirmation for force quit and preserve warnings and recovery permits.

**Gate** — Test cancellation during cleanup, failed and partially successful operations, stale Graph revisions, fetch during initial publication and shutdown with both mutation and writer active. Run `cargo test shutdown` and the action, remote and worktree suites.

## Task 6 — Responsiveness and release checks

**Files** — `tests/integration/pty_tui.rs`, `tests/integration/common.rs`, test hooks in `src/tasks/` and the cache adapter, `docs/architecture/background-tasks.md`.

- [ ] Extend the PTY helper from Task 2. Use isolated fixtures and child-only settings. Run with a fresh cache and with SQLite disabled entirely via a test-only bypass. Assert zero database opens in disabled mode. An empty directory alone still permits SQLite.
- [ ] Block a worker using a deterministic test barrier during startup, Graph collection and enrichment. Separately inject a large prepared result and signal when application begins with work remaining. Synchronize on the expected prior frame, drain buffered bytes and record the output offset. Start a monotonic timer immediately before sending a key with a distinct visible effect.
- [ ] Parse only bytes after that offset for the new frame reflecting that input. Require **≤150 ms** for each probe while the barrier remains held or the large result is still being applied. Release barriers even on failure. Report phase, cache mode, elapsed time and terminal tail. Reject old frame matches, sleeps as synchronization and average-only checks.
- [ ] Run `cargo test pty_tui -- --nocapture`, `cargo test`, `cargo test --workspace`, `cargo clippy --workspace --all-targets`, `cargo build` and `git diff --check`. Check actual test counts and investigate any skipped platform coverage. Verify the dependency build also works using its packaged source outside the workspace.
- [ ] Update the architecture index to reflect actual wiring. Review the diff for leftover feature pools, extra consumers, direct SQLite writes, duplicate scans, bypassed shutdown gates and accidental version changes.

**Acceptance** — Require passing full tests and per-probe latency measurements, preserved CLI and TUI behavior, demonstrated ordering and safe shutdown, and an inventory accounting for every remaining thread and persistence path.
