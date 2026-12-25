# Background task plans

[Lane Runtime implementation](../superpowers/plans/2026-12-25-task-runtime-crate.md) specifies the standalone Rust crate, its public API, and its acceptance tests. The crate uses bounded Crossbeam channels internally and can be built, tested, and packaged independently.

[Git Branch Manager integration](../superpowers/plans/2026-12-25-gbm-task-runtime-integration.md) specifies how the application adopts the crate and migrates startup, Git operations, cache work, and shutdown. The migration depends on the crate's public API and completion of the application's safe-shutdown implementation.

The working crate name is `lane-runtime`. Registry availability and publication are separate decisions.
