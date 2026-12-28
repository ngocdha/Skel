//! Select the inner executable after procfs preflight, before running any workload.

use crate::bwrap::BwrapArgs;
use crate::bwrap::ProcAccess;
use crate::mounts::Op;
use crate::mounts::Source;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

/// Skel only: where the running executable is in the sandbox if no fd of it can be reached there. The
/// name says what it is asked for, since an older bubblewrap cannot.
pub(crate) const MOUNTED: &str = "/dev/codex-linux-sandbox";

/// Use the running executable if its fd will be reachable inside the mounts. If it is not, and it `must`
/// be this executable, mount it there: a command can have put another one at its path.
pub(crate) fn pin_if_visible(launch: &mut BwrapArgs, must: bool) -> io::Result<bool> {
    if launch.proc_self_fd_access == ProcAccess::Hidden && !must {
        return Ok(false);
    }
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let exe_fd = rustix::fs::open("/proc/self/exe", flags, Mode::empty())?;
    let exe = File::from(crate::proxy_lifecycle::move_fd_above_stdio(exe_fd)?);
    let fd = exe.as_raw_fd();
    let args = &mut launch.args;
    let separator = args
        .iter()
        .position(|arg| arg == "--")
        .ok_or_else(|| io::Error::other("missing inner command"))?;
    let fd_path = format!("/proc/self/fd/{fd}");
    let use_fd = match launch.proc_self_fd_access {
        ProcAccess::Fresh => true,
        ProcAccess::Hidden => false,
        // A bind carries host submounts and masks along with procfs.
        ProcAccess::Inherited => {
            matches!((Path::new(&fd_path).metadata(), exe.metadata()), (Ok(path), Ok(file))
            if (path.dev(), path.ino()) == (file.dev(), file.ino()))
        }
    };
    if use_fd {
        args[separator + 1] = fd_path;
        args.insert(separator + 2, format!("--inner-exe-fd={fd}"));
        launch.preserved_files.push(exe);
    } else if must {
        // What is mounted after it can only hide it, and then nothing runs.
        let dev = launch
            .mounts
            .iter()
            .rposition(|mount| matches!(mount.op, Op::Dev));
        let dev = dev.ok_or_else(|| io::Error::other("no place for the inner executable"))?;
        let exe = Op::Read(Source::Fd(Arc::new(exe))).at(MOUNTED);
        launch.mounts.insert(dev + 1, exe);
        args[separator + 1] = MOUNTED.to_string();
    }
    Ok(use_fd || must)
}
