#![cfg(test)]
use std::{path::Path, sync::Arc};

use futures::executor::block_on;

use super::{
    test_support::{FakeFilesystem, FakeRunner},
    CommandOutput, CpuArchitecture, DiskSpaceProbe, LocalInstallStatus, MacosDiskSpaceProbe,
    MacosHost, MacosPlatformAdapter, MacosVersion, UnsupportedReason, MAX_COMMAND_OUTPUT_BYTES,
};
use crate::codex_desktop::platform::CodexDesktopPlatform;

#[test]
fn version_parsing_uses_numeric_components() {
    assert!(MacosVersion::parse("14").unwrap() < MacosVersion::parse("14.1").unwrap());
    assert!(MacosVersion::parse("14.1.9").unwrap() < MacosVersion::parse("14.2").unwrap());
    for invalid in ["", "14.", "14.beta", "14.0.1.2", "65536"] {
        assert!(
            MacosVersion::parse(invalid).is_err(),
            "{invalid} must be rejected"
        );
    }
}

#[test]
fn command_output_is_bounded_before_test_diagnostics_can_observe_it() {
    let output = CommandOutput::success(vec![b'x'; MAX_COMMAND_OUTPUT_BYTES + 1024]);
    assert_eq!(output.stdout().len(), MAX_COMMAND_OUTPUT_BYTES);
}

#[test]
fn disk_space_probe_uses_fixed_df_arguments_and_caches_the_snapshot() {
    let runner = Arc::new(FakeRunner::new());
    runner.queue_success(
            "df",
            b"Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1 1000 1 999 1% /\n"
                .to_vec(),
        );
    let probe = MacosDiskSpaceProbe::new(runner.clone());

    let volume = probe.volume_key(Path::new("/Applications")).unwrap();
    assert_eq!(probe.available_bytes(&volume).unwrap(), 999 * 1024);
    runner.assert_drained();

    let invocation = runner.invocations().pop().unwrap();
    assert_eq!(invocation.program(), "df");
    assert_eq!(invocation.arguments()[0], "-Pk");
    assert_eq!(invocation.arguments()[1], "/Applications");
}

#[test]
fn intel_host_is_explicitly_unsupported_without_touching_a_real_host() {
    let runner = Arc::new(FakeRunner::new());
    let filesystem = Arc::new(FakeFilesystem::new());
    let host = MacosHost::new(
        CpuArchitecture::X86_64UnsupportedMac,
        "14.0",
        "/Applications".into(),
        "/Users/test/Applications".into(),
    )
    .unwrap();
    let adapter = MacosPlatformAdapter::new(runner.clone(), filesystem, host);

    assert_eq!(
        block_on(adapter.inspect_local()).unwrap(),
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::Architecture,
        }
    );
    runner.assert_drained();
}
