// Keep this test in its own binary. If another thread forks while the destination file is
// open for writing, the child can inherit the writable file descriptor, causing execution
// of the copied file to fail with "Text file busy".

// smoelius: This test passes on macOS but for the wrong reason. On recent macOS versions (e.g.,
// Tahoe), if you copy `/bin/sleep` to you local directory and run it, it will be killed, even
// without `child.kill()`. I haven't yet figured out how best to address this.
#![cfg(all(not(feature = "__driver_from_crates_io"), not(target_os = "macos")))]

use dylint::{driver_builder, opts};
use dylint_internal::CommandExt;
use std::{
    fs::copy,
    process::{Command, ExitStatus},
};
use tempfile::tempdir;

#[test]
fn can_install_while_driver_is_running() {
    const WHICH: &str = if cfg!(target_os = "windows") {
        "where"
    } else {
        "which"
    };

    let tempdir = tempdir().unwrap();
    let driver = tempdir.path().join("dylint-driver");

    // Set tmpdir/dylint-driver to `sleep` and call it with `infinity`.
    let stdout = Command::new(WHICH)
        .arg("sleep")
        .logged_output(false)
        .unwrap()
        .stdout;
    let sleep_path = String::from_utf8(stdout).unwrap();
    copy(sleep_path.trim_end(), &driver).unwrap();
    let mut child = Command::new(driver).arg("infinity").spawn().unwrap();

    // Install should not fail with "text file busy".
    driver_builder::__build(&opts::Dylint::default(), "nightly", tempdir.path()).unwrap();

    child.kill().unwrap();
    let _: ExitStatus = child.wait().unwrap();
}
