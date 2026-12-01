//! Full-stack .NET profiling through the shared service: the real engine
//! attached to the real `HotLeakApp` / `HotLeakAppFs` fixtures, no mocks.
//! Tests [PROF-DOTNET], [PROF-DOTNET-CPU], [PROF-DOTNET-MEMORY] and
//! [PROFILER-SHARED-LIBRARY-ENGINE]. The engine (`make _build-dotnet`) and the
//! fixtures must be built first; their absence fails a suite, never skips it.
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "e2e test code: a panic with the observed JSON is the failure report"
)]

mod csharp;
mod fsharp;
#[cfg(unix)]
mod held;
#[cfg(unix)]
mod stopped_process;
mod support;
