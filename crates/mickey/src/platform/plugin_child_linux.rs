//! Tie a Linux audio adapter to the desktop plugin process that owns it.
use std::os::unix::process::CommandExt;
use std::process::Command;

pub fn stop_with_parent(cmd: &mut Command) {
    // The plugin host can terminate the worker without running destructors.
    let parent = std::process::id();
    // SAFETY: the child hook only calls async-signal-safe Linux process operations.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0
                || libc::getppid() as u32 != parent
            {
                return Err(std::io::Error::other("Microphone worker exited"));
            }
            Ok(())
        });
    }
}
