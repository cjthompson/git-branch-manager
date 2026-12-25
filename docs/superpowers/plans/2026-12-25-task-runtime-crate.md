# Lane Runtime Implementation Plan

> **For agentic workers** — Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task by task. Checkboxes track implementation.

**Goal** — Deliver an independently packageable Rust library for submitting, scheduling, controlling and observing blocking tasks within one process.

**Architecture** — A scheduler owns all lifecycle transitions and feeds ready workers from configured FIFO lanes. Clients submit without waiting and read immutable snapshots. One receiver delivers owned events in order.

**Tech stack** — Stable Rust, standard threads, private `crossbeam-channel` transport and timers.

**Spec** — The contracts and acceptance tests below are self-contained.

## Global constraints

- Use `lane-runtime` (import `lane_runtime`) as the working name and `0.1.0` as its own starting version. Use `crates/lane-runtime/` as the package root. Paths below are relative to it unless marked workspace. Workspace membership is optional packaging infrastructure. The manifest, docs, license, examples and tests must work outside the workspace.
- Keep every public type and error independent of Crossbeam. All state is session-only. No persistence, automatic retries, process management or presentation logic.
- Default to 128 logical top-level slots, 128 preallocated history records and one general lane with `available_parallelism()` clamped to 1–4 workers (fallback 1). Make lane counts, queue limits, child windows and delivery capacities configurable. Reject zero capacities and invalid lane definitions at startup.
- Use monotonic time. Test ordering with barriers and controllable clocks, with timeouts only as deadlock guards. For each task run the listed test first with the new assertions failing, then again after implementation. Review each passing change independently.

## Review focus

1. An accepted ID is immediately controllable, even before the scheduler dequeues it.
2. Slow listeners cannot consume the last outcome or control credit with progress or stages.
3. Parents cannot starve their own children when every logical slot is taken.
4. Priority changes and deadlines cannot release an exclusive resource prematurely.
5. Shutdown can race dispatch, interrupted publication and cleanup without losing a blocker.

## Public contract

Create `src/lib.rs` as the re-export surface. Split implementation into the modules in the tasks below. Use `E: Send + 'static` and `K: Clone + Eq + Hash + Send + 'static`. Keep keys and event values out of public snapshots. The following signatures describe the API, with bounds elided.

```rust
pub trait Task<E, K>: Send + 'static {
    fn spec(&self) -> TaskSpec<K>;
    fn run(self: Box<Self>, cx: &TaskContext<E, K>) -> TaskExit<E, K>;
}
pub enum TaskExit<E, K> {
    Complete { outcome: Outcome, event: Option<E> },
    Publish { event: E, then: Box<dyn Task<E, K>> },
    After { prerequisite: Box<dyn Task<E, K>>, then: Box<dyn Task<E, K>> },
    FanOut(Box<dyn Batch<E, K>>),
    Yield(Box<dyn Task<E, K>>),
}
pub trait Batch<E, K>: Send + 'static {
    fn total(&self) -> Option<u64>;
    fn next(&mut self) -> Option<Box<dyn Task<E, K>>>;
    fn reduce_window(self: Box<Self>) -> Box<dyn Batch<E, K>>;
    fn finalize(self: Box<Self>, counts: BatchCounts) -> Option<Box<dyn Task<E, K>>>;
}
impl<E, K> TaskManager<E, K> {
    pub fn start(config: SchedulerConfig) -> std::io::Result<(Self, TaskEvents<E>)>;
    pub fn client(&self) -> TaskClient<E, K>;
}
impl<E, K> TaskClient<E, K> {
    pub fn try_submit<T: Task<E, K>>(&self, task: T) -> Result<TaskId, SubmitError<T>>;
    pub fn try_control(&self, id: TaskId, command: Control) -> Result<(), ControlError>;
    pub fn snapshot(&self) -> Arc<TaskSnapshot>;
    pub fn try_shutdown(&self, command: ShutdownCommand) -> Result<(), ControlError>;
}
impl<E> TaskEvents<E> {
    pub fn try_event(&mut self) -> Option<TaskEvent<E>>;
}
impl<E, K> TaskContext<E, K> {
    pub fn checkpoint(&self) -> Directive;
    pub fn deadline(&self) -> Option<Instant>;
    pub fn progress(&self, settled: u64, total: Option<u64>);
    pub fn emit(&self, event: E, then: Box<dyn Task<E, K>>) -> TaskExit<E, K>;
}
```

## Task 1 — Admission, workers and status

- [ ] Create `Cargo.toml` with explicit metadata and a direct `crossbeam-channel = "0.5"` dependency. If using a workspace, register the member and refresh the workspace lockfile. Create `tests/runtime.rs` and run `cargo test --test runtime` from the package root.
- [ ] Test `full_returns_original` with 128 live tasks and a non-cloneable sentinel in request 129. Assert `SubmitError::Full(task)` returns that value immediately with no side effects, ID gap, queue or history entry. Distinguish `Closed(task)` and invalid specifications. Repeat with undrained terminal events and with concurrent submitters competing for the last slot.
- [ ] In `src/admission.rs` reserve a logical slot, ingress space and terminal credit together before assigning a session ID. Use one ordered ingress for submissions and controls with separate capacity accounting. Release a logical slot on settlement and the terminal credit on consumption. Cloneable clients own no receiver.
- [ ] In `src/scheduler.rs` and `src/worker.rs` add ready-worker dispatch, bounded worker returns and panic containment. Configure independent lanes, including a reserved worker and a serial FIFO. `TaskSpec<K>` supplies a bounded name, lane, optional exclusive key, capabilities, queue expiry and execution deadline. Roll back partial worker startup on failure.
- [ ] In `src/status.rs` publish immutable, nonblocking snapshots with ordered names and counts per lane, logical queue total, active IDs, progress, enqueue/start/settle times and cancellation requests. Derive live runtime at query time, separate from queue wait. Record success, failure, cancellation, expiry and supersession. Overwrite the oldest fixed-size summary, truncating names and errors at UTF-8 boundaries. Retain no payloads.
- [ ] Verify FIFO, reserved capacity under load, queued versus running duration, panic recovery, multibyte truncation, oldest eviction after 129 completions and empty history in a new session. Require `cargo test --test runtime` to pass.

## Task 2 — Reliable delivery and controls

- [ ] Add `tests/delivery.rs`. Exercise `control_immediately_after_submit`, `stalled_receiver` and `disconnect_with_live_clients` using capacities of one per class. Run `cargo test --test delivery`.
- [ ] In `src/events.rs` implement non-cloneable `TaskEvents<E>` over one ordered FIFO sized for the sum of separate bounded stage, control reply and terminal credits. Tag each event with its task ID. Deliver every accepted decision and one terminal outcome per logical task while connected. Only progress may be coalesced or dropped.
- [ ] Make `emit` return `Publish` at a safe boundary after releasing exclusive access. On stage exhaustion park the owned value and continuation under the same ID, release the worker and resume only after enqueue. Bound parked values by admitted work and internal dispatch windows. Preserve stage-before-outcome order for that task. Other tasks can still finish.
- [ ] In `src/control.rs` reserve a reply before accepting a command. Return immediate full/closed errors without accepting it. Report applied, rejected or already settled asynchronously. Check capabilities for cancellation, pause, resume and promotion. Stop queued work before dispatch. Running checkpoints return continue, cancel or yield-for-pause. Preserve ID and accumulated runtime across yields.
- [ ] Test queue expiry, promotion to a free reserved lane, unsupported pause and a noncooperative task exceeding its deadline. Keep the worker occupied until actual return. On receiver loss close admission, release reservations, wake parked tasks and finish safe cancellation and cleanup. Verify the scheduler never blocks sending events and `cargo test --test delivery` passes.

## Task 3 — Ephemeral child queues

- [ ] Write `tests/batches.rs` and run `cargo test --test batches`. Hold one worker until 128 parents are accepted. Release it and require every parent to finish without another top-level submission, including a delayed last child and a failing finalizer.
- [ ] In `src/batch.rs` give each admitted parent one temporary FIFO logically sized to its child count. Populate small batches with lightweight descriptors. Materialize a bounded ordered window for large or unknown totals. Rotate eligible queues fairly, preserving child dispatch order within each queue. Use bounded internal credits independent of top-level slots for children, reductions and finalization. Release the waiting parent's worker.
- [ ] Give each child an ordinal and a slot for its owned result in a batch-owned window. Write the result before reporting settlement. Allow out-of-order completion. Reduce a completed window in ordinal order on a worker before slot reuse. Keep producer and finalizer construction cheap and contain callback panics.
- [ ] Expose child IDs, names, queue membership and live runtimes on demand. Count the parent once. Report elapsed time since first dispatch, settled/total, logical remaining versus buffered descriptors and separate success, failure, cancellation and skipped counts. Show counts alone until an unknown total seals.
- [ ] Seal on exhaustion or cancellation. On cancellation stop production and dispatch, count queued and known unmaterialized children as skipped, drain running children and settle reductions. Pass counts to the optional finalizer once, restricting it to safe cleanup on cancellation. Retire the FIFO only after finalization, publishing one outcome and one summary even for zero children or failure.
- [ ] Verify bounded peak descriptors and result slots, reverse completion order, fairness, empty and unknown totals, pause/resume, cancellation mid-window and panics in reduction and finalization. Require `cargo test --test batches` to pass.

## Task 4 — Exclusive keys and success dependencies

- [ ] Add `tests/dependencies.rs` and run `cargo test --test dependencies`. Prove two independent keys overlap while equal keys across lanes stay FIFO, including promotion, failure, panic and cancellation during cleanup.
- [ ] In `src/scheduler.rs` distinguish FIFO position from an active claim. Reserve order at admission for keyed work. Dispatch only the first eligible claimant for a key and hold exclusivity through actual settlement and cleanup. A queued reader requiring stable access uses the same exclusive key. Earlier failure permits its successor after cleanup. Expiry or cancellation of waiting work removes its position.
- [ ] In `src/dependency.rs` implement `After` under the original ID with internal capacity. At a safe boundary release the worker and active claim. Preserve the continuation's ordered position for a declared key. For version 0.1 accept only unkeyed prerequisites. Reject a keyed prerequisite before enqueue, including any keyed descendant or continuation created within prerequisite work. Require the dependent continuation to retain its original key or lack of key. Propagate these checks through nested exits without allowing a key change. Schedule the owned prerequisite on its specified lane. Success enables the continuation. Rejection, failure or cancellation propagates the cause and suppresses the continuation.
- [ ] Use a serial in-memory counter service and a one-worker configuration. Verify dependent computation observes an acknowledged update, failed updates never invoke it, and a later claimant cannot overtake a waiting continuation. Attempt same-key and opposing A→B and B→A dependencies, including a nested keyed child. Verify prompt rejection before keyed enqueue and subsequent FIFO progress. Repeat with a stalled receiver and history capacity one. Require `cargo test --test dependencies` to pass without event-driven scheduling.

## Task 5 — Shutdown and lifecycle

- [ ] Add `tests/shutdown.rs`. Race freeze against dispatch at a barrier under full ingress and exhausted delivery credits. Run `cargo test --test shutdown`.
- [ ] In `src/shutdown.rs` provide a separate shutdown path. Linearize freeze with admission and dispatch, expose an acknowledged frozen state and snapshot queued and active blockers by ID and name. Allow only explicitly permitted settlement and cleanup during freeze. Support resuming, discarding pending work or draining selected IDs before closing. Keep unrelated work frozen as active tasks return.
- [ ] Define explicit close and join on the manager for callers outside latency-sensitive loops. On drop request closure and safe settlement. Wake idle workers and suspended publishers on teardown. Never treat timeout as termination of running code.
- [ ] Verify freeze/resume and selective drain, discard while cleanup runs, disconnect during freeze and a non-interruptible worker released by a latch. Check no worker remains after join and `cargo test --test shutdown` passes.

## Task 6 — Portable example and package review

- [ ] Create `examples/batch.rs` using public APIs alone. Submit a named batch computing integer sums, observe names, counts and progress, drain stages and outcomes, then close and join. Run `cargo run --example batch` and verify the expected sum and clean exit.
- [ ] Document configuration, bounds, delivery, cancellation limits, shutdown and failure handling in `README.md` and public rustdoc. Include a package-local MIT license with the original copyright notice and matching metadata. Run `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test --all-targets`, `cargo test --doc` and `cargo build`.
- [ ] Review `cargo package --list` for missing files or external path dependencies. Run `cargo package` with verification enabled. Unpack the archive into a temporary directory outside any workspace and repeat the tests and example there. If using a workspace also run `cargo test --workspace` and `cargo build` at its root.

**Acceptance** — Require passing race, saturation, bounded-memory and disconnect tests plus an independently verified archive. Check registry name availability before any publication decision. This plan ends at package verification.
