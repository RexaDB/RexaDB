//! Starting helper programs (`pg_dump`, `ssh`, the AI CLIs, …).

use std::ffi::OsStr;
use std::process::Command;

/// `Command::new` for console programs. The app has no console on Windows, so
/// without this flag every helper would open a terminal window of its own.
/// For tokio, use `tokio::process::Command::from(command(..))`.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
