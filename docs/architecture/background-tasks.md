# Background task architecture

This is the Milestone 1 design proposal. Milestone 2 implements the internal API and migrates existing work. A new task-management modal is separate.

The app needs one way to submit work and observe its lifecycle. The UI must be able to query queued task counts and names, elapsed runtime for active tasks, progress for grouped work, and recent completions. Task metadata and history live in memory for the duration of the process. The existing SQLite databases remain Git computation caches.

## Current behavior

- Startup and view loaders spawn feature-owned threads and return typed channels. Several loaders create their own batch workers. The UI owns the view state and polls those channels before drawing and processing input. [Startup](../../src/main.rs) · [UI loop](../../src/app/event_loop.rs) · [Graph patch workers](../../src/git/graph/patch.rs)
- Confirmed Git actions use a FIFO queue. It starts one job at a time and retains its place while a cancelled worker settles. A job reports progress, operation results, and before/after repository state. Automatic and manual fetch currently have independent dispatch paths. [Action queue](../../src/job_queue/queue.rs) · [Automatic fetch](../../src/app/loading.rs) · [Manual fetch](../../src/app/refresh.rs)
- Some UI handlers still open a repository, scan refs, compute ahead/behind counts, or load SQLite caches. In a cache-disabled startup fixture, graph ref collection took 1.89 s on a worker and the subsequent UI-thread repository scan took 1.45 s. Drawing the first graph frame took 3 ms. Moving result preparation off the UI thread is part of the design. [Result handler](../../src/app/drain.rs) · [Graph refs](../../src/git/graph/refs.rs) · [Repository state](../../src/git/graph/state.rs)

## UI boundary

Treat 150 ms as a maximum latency budget for responsiveness checks. Start by budgeting 5–10 ms for result application per UI turn and measure the full input-to-frame latency. The UI may enqueue a request, read an in-memory snapshot, apply bounded batches of owned results, and render. Git, subprocesses, cache and config I/O, and potentially slow result preparation run on workers. Jobs return errors as data. The UI may handle an error from a bounded in-memory operation, such as a full submission queue. Startup repository discovery and initial cache access move behind the same boundary so the terminal can draw a loading frame.

The worker interface keeps Git repositories and SQLite connections on their owning threads. Workers publish owned domain data, such as a graph snapshot or repository delta. During migration, preserve staged branch loading, stale-result rejection by generation, and reconciliation of fetch deltas that arrive before the first graph frame. The UI continues to decide which results apply to the active view.

## Executor options

| Architecture | What the crates provide | Fit for GBM |
| --- | --- | --- |
| **Synchronous scheduler with bounded Crossbeam channels and fixed workers** | `crossbeam-channel` provides bounded multi-producer, multi-consumer channels, nonblocking send and receive, selection, and timer channels. It is already in `Cargo.lock` transitively. Declare it directly when implementing the scheduler. | **Recommended.** Fits blocking Git and SQLite calls without converting the terminal loop to async. The app supplies queue policy, lifecycle tracking, panic containment, history, and repository exclusion. [Crossbeam documentation](https://docs.rs/crossbeam-channel/latest/crossbeam_channel/) |
| **Tokio supervisor with gated blocking work** | Tokio provides async channels, timers, process I/O, and task completion via `JoinSet`. `tokio-util` supplies cooperative cancellation and shutdown tracking. | Attractive if the app adopts async subprocess I/O broadly. Started `spawn_blocking` work keeps running until it returns. GBM would still need admission, a bounded blocking-work policy, logical batch accounting, and repository exclusion. [Tokio blocking tasks](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html) · [JoinSet](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html) · [TaskTracker](https://docs.rs/tokio-util/latest/tokio_util/task/task_tracker/struct.TaskTracker.html) |
| **Apalis with its in-memory backend** | Provides a channel-backed queue, async worker hosting, task middleware, and retry and observability facilities. | The closest job framework reviewed. Its documented memory backend lacks task listing, lookup, and update support, so GBM would still own much of the registry and queued-task controls. Automatic mutation retries would also need to be excluded. Recheck the chosen release's backend API before adoption. [Apalis](https://docs.rs/apalis/latest/apalis/) · [Memory backend](https://docs.rs/apalis-core/latest/apalis_core/backend/memory/struct.MemoryStorage.html) |

Use a dedicated scheduler thread with Crossbeam channels. Keep app-specific scheduling policy in that one component and reuse the crate for transport and timers. The constraints on Git mutations, graph generations, grouped progress, and cache durability apply regardless of executor. A work-stealing compute pool can help a measured pure compute kernel later. Rayon’s FIFO spawning orders work relative to submissions from the same thread, so the task registry remains responsible for the app’s FIFO and display order. [Rayon FIFO semantics](https://docs.rs/rayon/latest/rayon/fn.spawn_fifo.html)

## Scheduling and reporting

```text
UI, startup, feature services
    |  try_submit / try_control
    v
Session scheduler and task registry ------> immutable status snapshots --> UI
    |                                      owned results / progress ---> UI
    |
    +-- default FIFO + batch FIFOs -------> bounded blocking workers
    +-- interactive FIFO ----------------> reserved blocking worker
    +-- repository mutation FIFO --------> blocking worker, one per repo
    +-- SQLite write FIFO ---------------> dedicated writer thread

Worker outcomes --> scheduler --> dependents, group progress, completion ring
```

- **Default work.** Start with a configurable limit of one to four general workers. Default to the available parallelism clamped to that range and tune with measurements. The interactive worker and SQLite writer have separately accounted capacity. Route Git subprocesses through the same budget and avoid hidden per-feature fan-out.
- **Grouped work.** A logical batch such as “Check squash merges” owns a transient FIFO of independent child jobs. Children use the shared worker budget. They start in FIFO dispatch order within the batch and can finish out of order. The scheduler rotates among ready default and batch queues. The parent holds no worker while it waits for child outcomes. Stateful sequences stay together as one job or advance via explicit dependencies. Close a batch when its producer has sealed it and the last child has settled. Empty batches finish immediately.
- **Batch progress.** For a known total, progress is settled children divided by total children. Report failed, cancelled, and skipped counts separately from successful children. A batch with an open producer and unknown total reports counts until sealed. The default summary shows one parent. A detailed query can show child names and runtimes. For a large batch, submit children in bounded windows. The group reports its remaining workload separately from children that have been admitted to a queue.
- **Interactive work.** Reserve one worker for short, cancellable reads such as opening commit details. A request can start promptly if that worker is free and dependencies permit it. Allow eligible queued work to move to the interactive lane without bypassing repository ordering, its group’s sequencing requirements, or SQLite FIFO. Give requests a queue expiry and a cooperative run deadline where useful. A reserved worker avoids contention with bulk work. It cannot make a busy worker or a blocked resource available immediately.
- **Repository writes.** Serialize confirmed Git mutations and automatic/manual fetch against the same canonical Git common directory, including its linked worktrees. Preserve FIFO within that repository. The scheduler dispatches a mutation only when its prerequisite and repository slot are ready. Include Git steps that update refs in this lane. Keep before/after capture, operation outcome, and graph delta with the mutation so the UI can refresh consistently even after a cancellation request or partial failure. Reads that may run concurrently must validate their input generation before publication. Reads that require a stable repository wait through an explicit dependency.
- **Admission and delivery.** Bound submission queues and bulk fan-out. Return a visible busy or closed error when the UI cannot submit. Coalesce superseded refreshes and replace older progress values. Keep final outcomes and confirmed mutations reliable. Use separate capacity for control and final outcomes so a progress flood cannot prevent cancellation, shutdown, or applying a completed mutation. The UI processes results under a count and time budget and can reschedule remaining work on the next turn.

The scheduler is the sole writer of task lifecycle state. It publishes bounded metadata snapshots for UI queries without waiting for workers or disk. Use monotonic timestamps for enqueue, start, and settle. A running child reports its elapsed runtime at query time. A batch reports elapsed time since its first dispatch, plus aggregate progress. The queue snapshot includes FIFO-ordered queued names, counts by lane and batch, and a logical total that counts each batch once. Queue wait and execution time are separate. Cancellation-requested work remains visible until the underlying operation actually settles.

Retain completions in a preallocated ring, initially 128 fixed-size records. Store names and error summaries in fixed byte slots truncated at UTF-8 boundaries. Keep results and child payloads outside the ring. Record logical batch completions once with compact child outcome totals. Overwrite the oldest record at capacity. Report success, failure, cancellation, expiry, and supersession distinctly. Neither live state nor the completion ring is persisted.

## SQLite cache lane

Use a dedicated FIFO writer because SQLite serializes writers to a database. In WAL mode, readers and a writer can proceed concurrently. Run reads on background workers with separate connections. Route write transactions, schema changes, and cache file maintenance through the writer's ordering boundary. Its queue order applies within this app session. Retain busy handling for concurrent GBM processes. [SQLite WAL concurrency](https://sqlite.org/wal.html#concurrency)

Send bounded, owned cache deltas with the original repository and base scope. Preserve transactional dirty-row updates and authoritative audit precedence. Use the computation's input identity or version checks where a stale result could overwrite newer cache data. Replace live database and sidecar unlinking with transactional clearing and an epoch that invalidates earlier pending writes. A transaction that requires a read of its own write performs both on the writer connection, or the subsequent read explicitly depends on the commit acknowledgment. Use short read transactions for consistent multi-table snapshots. [Current cache clearing](../../src/git/cache/entries.rs)

Best-effort persistence is the default for derived cache data. A graph, branch, or enrichment task reports completion when its result is ready for the app. A pending cache write is tracked separately and finishes when its transaction commits or rolls back. A dropped or failed optional write is observable and can become a cache miss next launch. Bound the queue, coalesce compatible deltas when ordering permits, and discard optional waiting writes under overload or shutdown. Operations that explicitly promise that cache maintenance has been applied complete after the writer acknowledges the transaction. Cache transactions already running settle during a normal exit. [Current cache persistence](../../src/git/cache/persist.rs) · [Existing shutdown design](../superpowers/specs/2026-09-25-safe-shutdown-design.md)

## Task control and shutdown

Capabilities describe what the operation can do safely. A queued job can usually be removed before dispatch. A running job may check cancellation at safe boundaries. Pause a group by stopping further dispatch. Pause a running task only if its implementation has a safe point where it can yield without holding a repository slot, transaction, or worker. Defer running-task pause until a task needs it and can define that contract.

An in-process Git call may ignore a deadline until it returns. Keep its worker and repository slot occupied until it settles, even after a timeout has been reported. An interruptible subprocess can have an enforced execution deadline when its owner drains pipes, signals its child process group on expiry, and reaps it. Use this only for operations that can safely be interrupted. A potentially stuck mutation remains visible for shutdown decisions.

On quit, freeze new dispatch, request cancellation of safe work, discard optional pending cache writes, and expose queued and active operations that require a user decision. Preserve the existing safe-shutdown design for running mutations, queued confirmed actions, and explicit force quit. Ordinary exit lets active mutations and cache transactions settle. An explicit force quit can interrupt a mutation and may leave changes partially applied. The task manager supplies shutdown state and manages workers and children. The modal and terminal restoration belong to the application. [Safe shutdown design](../superpowers/specs/2026-09-25-safe-shutdown-design.md)

## Internal API contract

Use a library module such as `tasks` for the scheduler, snapshot types, and worker protocol. Parameterize it over an owned event type `E` so the task manager can serve interactive and noninteractive callers. The TUI defines its result events and maps them to app state. Task definitions own their input, describe their execution requirements, and use existing Git operations and cache services. The Rust-style signatures below omit implementation bodies.

```rust
pub trait Task<E>: Send + 'static {
    fn spec(&self) -> TaskSpec;
    fn run(self: Box<Self>, cx: &TaskContext<E>) -> TaskExit<E>;
}

pub enum TaskExit<E> {
    Complete { outcome: Outcome, event: Option<E> },
    FanOut(Box<dyn Batch<E>>),
    Yield(Box<dyn Task<E>>),
}

pub trait Batch<E>: Send + 'static {
    fn total(&self) -> Option<u64>;
    fn next(&mut self) -> Option<Box<dyn Task<E>>>;
    fn finalize(self: Box<Self>, counts: BatchCounts) -> Option<Box<dyn Task<E>>>;
}

impl<E: Send + 'static> TaskClient<E> {
    pub fn try_submit<T: Task<E>>(&self, task: T) -> Result<TaskId, SubmitError<T>>;
    pub fn try_control(&self, id: TaskId, command: Control) -> Result<(), ControlError>;
    pub fn snapshot(&self) -> Arc<TaskSnapshot>;
    pub fn try_event(&self) -> Option<TaskEvent<E>>;
    pub fn try_shutdown(&self, command: ShutdownCommand) -> Result<(), ControlError>;
}

impl<E> TaskContext<E> {
    pub fn checkpoint(&self) -> Directive;
    pub fn deadline(&self) -> Option<Instant>;
    pub fn progress(&self, settled: u64, total: Option<u64>);
    pub fn emit(&self, event: E) -> Result<(), PublishError<E>>;
}

impl CacheWriter {
    pub fn try_enqueue(&self, write: CacheWrite) -> Result<TaskId, CacheSubmitError>;
}
```

| API type | Required semantics |
| --- | --- |
| `TaskSpec` | A bounded display name, lane, optional repository scope and generation, effect class, capabilities, and optional queue and execution deadlines. Use distinct effect classes for reads, repository mutations, and SQLite writes. The scheduler checks that effect class and lane are compatible. Classify Git work by side effects, including ref-updating fetches. |
| `TaskId` and `TaskSnapshot` | Stable IDs during a session. Snapshots show named queues with count and ordered names, active entries with start time and progress, and recent completed entries. A detailed snapshot exposes child IDs and queue membership. The caller can derive live elapsed times from the published timestamps without asking workers to refresh them. |
| `TaskEvent<E>` | Progress, typed feature results, control decisions, and final outcomes keyed by task ID. Mutation completion carries the operation result and repository delta together. A failed or interrupted observation triggers reconciliation or a reload. Publish the terminal outcome once, after operation cleanup. Stale results can settle normally while the UI ignores their payload. |
| `Control` and `Directive` | Accept cancellation, pause, resume, and promotion requests only where task capabilities and scheduler state allow. The enqueue response acknowledges receipt. A subsequent event reports applied, rejected, or already settled. A cooperative checkpoint returns continue, cancel, or yield-for-pause. A yielded continuation retains its task ID and accumulated runtime. |
| `Batch<E>` | Only cheap, bounded descriptor extraction from `next` on the scheduler thread. Returning `None` seals the batch. Run expensive preparation, aggregation, and optional finalizers on workers. If aggregation needs child data, use a typed owned accumulator or ordered reducer fed by the child results. The scheduler handles group-level counts and readiness. |
| `CacheWrite` | Owned, scoped cache deltas with stale-input protection and durability intent. An optional cache write has its own ID and outcome. An acknowledged write provides a completion dependency before publishing operations that promise persistence. |
| `ShutdownCommand` | Begin a safe shutdown, resume the session, run or discard queued confirmed actions, or force quit after confirmation. Expose pending and active blockers with counts and names. Admission and dispatch changes are coordinated with shutdown state and existing permission for mutation cleanup. |

Reserve a submission credit and terminal outcome capacity before returning a new task ID. Saturation returns the original task in `SubmitError`. Have workers report readiness so the scheduler can choose eligible work before assigning it. Keep the UI and scheduler responsive when a worker is blocked. On a worker panic, record failure and recover the worker slot. For mutations, also request state reconciliation before dependent graph results are applied. Progress can be lossy. Terminal outcomes and typed mutation results must survive concurrent requests and UI backpressure.

## Milestone 2 — Implement the task APIs

1. Implement the scheduler, fixed workers, admission bounds, snapshots, control API, completion ring, and typed event delivery. Test FIFO dispatch, fair batching, deadlines, cooperative cancellation, overload, and a slow or disconnected consumer.
2. Migrate startup and Graph. Build the graph snapshot and its repository observation using a shared worker-side ref pass. Preserve the complete ref and root set needed for deltas and filter only the presentation data. Reuse tracking counts for identical tip/upstream pairs. Move other synchronous Git and cache work out of startup and result handlers. Time responsiveness with a fresh or disabled cache and deliberately slow Git and storage. Bound UI work by time and item count, including large snapshots.
3. Migrate the SQLite writer, acknowledged maintenance commands, and remaining feature workers. Route all cache mutation callers through the writer so schema setup, saves, patch IDs, cache corrections, and clearing participate in the same ordering. Preserve correctness when cache writes are dropped or arrive after clear. Reuse the scheduler for noninteractive commands that launch the same worker flows. CLI callers may wait for results outside the UI loop.
4. Move confirmed actions and both fetch paths under the repository mutation gate. Preserve existing action status and cancellation, partial results, and graph reconciliation. Cover queue ordering across linked worktrees, cancellation during cleanup, old graph revisions, and fetch completion during first graph publication. Verify normal quit with a transaction in flight and explicit force quit with a stuck child.

A future TUI task list can consume these snapshots and controls. Implementing that view is separate from Milestone 2.
