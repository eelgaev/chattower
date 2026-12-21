//! Runs other programs locked in with bubblewrap: without any network, without the files of this computer except
//! the installed programs, and with nothing to write to but a small folder in memory, unless it gets one on disk. There is no way around it:
//! where the sandbox doesn't work, the program doesn't run.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use tokio::net::{TcpListener, TcpSocket};

/// Where a program in the sandbox finds us, if it may talk to us.
pub const PORT: u16 = 4000;

#[derive(Default)]
pub struct Plan<'a> {
    /// A folder that it may change, and where it finds it.
    pub folder: Option<(&'a str, &'a str)>,
    /// Files and folders it may read, and where it finds them.
    pub files: &'a [(&'a str, &'a str)],
    /// Like files, but nobody else on this computer can see them: where, and what is in them.
    pub texts: &'a [(&'a str, &'a str)],
    pub env: &'a [(&'a str, &'a str)],
    /// How much it may write to /tmp.
    pub tmp_mb: u64,
    /// Most memory that each of its processes may ask for.
    pub memory_mb: Option<u64>,
    /// It can't start other processes, as each would get as much memory again.
    pub alone: bool,
    /// Most processes and threads that it may have at the same time.
    pub tasks: Option<u16>,
    /// Largest file that it may write, and for how many seconds each process may keep a processor busy.
    pub most: Option<(u64, u64)>,
    /// It may talk to us, and we make this many connections to it. All of that stays inside of the
    /// sandbox's own network, which ends there.
    pub calls: Option<usize>,
    pub run: &'a [&'a str],
}

/// Both ends of its network: where it calls us, and connections that only have to be made.
pub type Doors = (TcpListener, Vec<TcpSocket>);

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(not(target_os = "linux"))]
mod none;
#[cfg(not(target_os = "linux"))]
pub use none::*;
