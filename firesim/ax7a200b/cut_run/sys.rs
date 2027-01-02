// SPDX-License-Identifier: Apache-2.0
//! The calls of the C library that the standard library has no name for. It is
//! linked with that library already. The numbers are Linux's, on x86-64 and on
//! ARM's 64 bits alike.
use std::ffi::{c_int, c_short, c_ulong, c_void};
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::Ordering;

const AF_UNIX: c_int = 1;
const SOCK_SEQPACKET: c_int = 5;
const SOCK_CLOEXEC: c_int = 0o2000000;
const F_SETFD: c_int = 2;
const POLLIN: c_short = 1;
const MSG_PEEK: c_int = 2;
const MSG_NOSIGNAL: c_int = 0x4000;

pub const SIGINT: c_int = 2;
pub const SIGKILL: c_int = 9;
pub const SIGTERM: c_int = 15;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

extern "C" {
    fn socketpair(
        domain: c_int,
        kind: c_int,
        protocol: c_int,
        ends: *mut c_int,
    ) -> c_int;
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    fn poll(fds: *mut PollFd, count: c_ulong, ms: c_int) -> c_int;
    fn recv(fd: c_int, to: *mut c_void, len: usize, flags: c_int) -> isize;
    fn send(fd: c_int, from: *const c_void, len: usize, flags: c_int) -> isize;
    fn signal(number: c_int, handler: extern "C" fn(c_int)) -> usize;
    fn kill(pid: c_int, number: c_int) -> c_int;
    fn getpid() -> c_int;
    fn getpgrp() -> c_int;
    fn setpgid(pid: c_int, group: c_int) -> c_int;
}

extern "C" fn told_to_stop(_: c_int) {
    crate::steps::STOP.store(true, Ordering::SeqCst);
}

/// From now on this signal ends a run properly, by `steps::STOP`.
pub fn stop_by(number: c_int) {
    // SAFETY: the handler does no more than store a flag.
    unsafe { signal(number, told_to_stop) };
}

/// Sends a signal to this process.
pub fn signal_self(number: c_int) {
    // SAFETY: there is no memory in it.
    unsafe { kill(getpid(), number) };
}

/// Sends a signal to this process's whole group, as a terminal does.
pub fn signal_group(number: c_int) {
    // SAFETY: there is no memory in it.
    unsafe { kill(0, number) };
}

/// Puts this process in a group, 0 for one of its own, and gives the one that
/// it was in.
pub fn enter_group(group: c_int) -> c_int {
    // SAFETY: there is no memory in it.
    unsafe {
        let was = getpgrp();
        setpgid(0, group);
        was
    }
}

/// Two ends of a socket that keeps each message whole and tells one end when
/// the other is closed. FireSim's programs send each ask in one call and take
/// each answer in one (simif_ask.cc), so a message is an access. A program that
/// is started gets neither end by itself.
pub fn socket_pair() -> Result<(OwnedFd, OwnedFd)> {
    let mut ends = [0; 2];
    // SAFETY: there is room for two numbers.
    let r = unsafe {
        socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, ends.as_mut_ptr())
    };
    if r != 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: the two are new and nobody else has them.
    Ok(unsafe {
        (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]))
    })
}

/// Lets the program that this process turns into have the descriptor. It may be
/// called between `fork` and `exec`: it takes no memory and no lock.
pub(crate) fn keep_over_exec(fd: RawFd) -> Result<()> {
    // SAFETY: a number that is no descriptor is an error and no more.
    match unsafe { fcntl(fd, F_SETFD, 0 as c_int) } {
        -1 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Which of the descriptors have something to read, or are closed at the other
/// end, within so many milliseconds. A signal ends the wait early.
pub fn readable(fds: &[BorrowedFd], ms: i32) -> Result<Vec<bool>> {
    let mut polled: Vec<PollFd> = fds
        .iter()
        .map(|fd| PollFd {
            fd: fd.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        })
        .collect();
    // SAFETY: as many as it is told.
    let r = unsafe { poll(polled.as_mut_ptr(), polled.len() as c_ulong, ms) };
    if r < 0 {
        let e = Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
        return Ok(vec![false; fds.len()]);
    }
    Ok(polled.iter().map(|p| p.revents != 0).collect())
}

/// Waits for a message and gives its length, 0 if the other end is closed. A
/// signal may break off the wait, and is no end of anything. With `leave` the
/// message stays there to be read.
pub fn receive(fd: BorrowedFd, to: &mut [u8], leave: bool) -> Result<usize> {
    let flags = if leave { MSG_PEEK } else { 0 };
    loop {
        // SAFETY: it writes no more than the length that it is told.
        let n = unsafe {
            recv(fd.as_raw_fd(), to.as_mut_ptr().cast(), to.len(), flags)
        };
        if let Ok(n) = usize::try_from(n) {
            return Ok(n);
        }
        let e = Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Sends a message. Where the other end is closed that is an error and no
/// signal.
pub fn send_whole(fd: BorrowedFd, from: &[u8]) -> Result<()> {
    loop {
        // SAFETY: it reads no more than the length that it is told.
        let n = unsafe {
            send(
                fd.as_raw_fd(),
                from.as_ptr().cast(),
                from.len(),
                MSG_NOSIGNAL,
            )
        };
        if n >= 0 {
            return Ok(());
        }
        let e = Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
}
