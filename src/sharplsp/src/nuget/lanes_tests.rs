//! A lane is one per directory, whatever the spelling, and holds a second
//! taker until the first lets go. [NUGET-REQUESTS-INSTALLED]
use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use super::{lane, package_restore_turn};
use crate::host_state::Host;

#[path = "lanes_model_tests.rs"]
mod model;

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries runtime errors"
)]
fn projects_in_one_directory_share_a_lane_and_take_it_in_turn() -> anyhow::Result<()> {
    let host = Host::default();
    let base = std::env::temp_dir();
    let project = base.join("slsp-lane").join("App.csproj");
    let props = base.join("slsp-lane").join("Directory.Build.props");
    let other = base.join("slsp-lane-other").join("App.csproj");
    let first = lane(&host, &project.to_string_lossy())?;
    assert!(
        Arc::ptr_eq(&first, &lane(&host, &props.to_string_lossy())?),
        "a props file restores in its project's lane"
    );
    assert!(
        !Arc::ptr_eq(&first, &lane(&host, &other.to_string_lossy())?),
        "another directory restores in its own lane"
    );

    let runtime = tokio::runtime::Runtime::new()?;
    let held = runtime.block_on(Arc::clone(&first).lock_owned());
    let waiting = runtime.block_on(async {
        tokio::time::timeout(Duration::from_millis(50), first.lock())
            .await
            .is_err()
    });
    assert!(
        waiting,
        "a second restore waits while the first holds the lane"
    );
    drop(held);
    let free = runtime.block_on(async {
        tokio::time::timeout(Duration::from_millis(50), first.lock())
            .await
            .is_ok()
    });
    assert!(free, "the lane opens once the first restore lets go");
    Ok(())
}

/// Memory leak: every directory ever restored kept its lane for the host's
/// life, so a long session across many projects and solution switches only
/// ever grew the map. An idle lane is dropped; a held one survives.
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries runtime errors"
)]
fn idle_lanes_are_dropped_and_held_ones_kept() -> anyhow::Result<()> {
    let host = Host::default();
    let base = std::env::temp_dir().join("slsp-lane-retention");
    let project = |n: usize| base.join(format!("P{n}")).join("App.csproj");
    let held = lane(&host, &project(0).to_string_lossy())?;
    for n in 1..=200 {
        drop(lane(&host, &project(n).to_string_lossy())?);
    }
    let _next = lane(
        &host,
        &base.join("Next").join("App.csproj").to_string_lossy(),
    )?;

    let kept = host.nuget.lanes.read(std::collections::HashMap::len);
    assert_eq!(kept, 2, "only the held lane and the newest one stay");
    assert!(
        Arc::ptr_eq(&held, &lane(&host, &project(0).to_string_lossy())?),
        "a held lane is still the one its directory's next restore takes"
    );
    Ok(())
}

/// A scan holding the lane for a slow `dotnet list --vulnerable` must not let a
/// queued package restore block every workspace open behind it. [PKG-VULN-DIAG]
#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries runtime errors"
)]
fn a_restore_queued_behind_a_busy_lane_never_blocks_workspace_opens() -> anyhow::Result<()> {
    let host = Host::default();
    let project = std::env::temp_dir()
        .join("slsp-lane-turn")
        .join("App.csproj");
    let busy = lane(&host, &project.to_string_lossy())?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let workspace_restores = tokio::sync::RwLock::new(());
        let scan = busy.lock().await;
        let mut restore = pin!(package_restore_turn(&busy, &workspace_restores));
        let turn = poll_fn(|context| Poll::Ready(restore.as_mut().poll(context))).await;
        assert!(
            turn.is_pending(),
            "the package restore waits for its directory"
        );
        assert!(
            workspace_restores.try_read().is_ok(),
            "a workspace open can proceed"
        );
        drop(scan);
        let active = tokio::time::timeout(Duration::from_secs(5), restore).await?;
        assert!(
            workspace_restores.try_read().is_err(),
            "the package restore runs exclusively"
        );
        drop(active);
        assert!(
            workspace_restores.try_write().is_ok(),
            "the restore releases workspace opens"
        );
        Ok(())
    })
}
