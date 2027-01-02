// SPDX-License-Identifier: Apache-2.0
//! One of FireSim's two programs, and the socket that it asks over.
use crate::{sys, Answer, Ask};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command};

/// What a program has ended with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ended {
    /// It was not started, or nothing is known of it.
    #[default]
    Unknown,
    /// It was ended here. That is no exit status and no signal, for a program
    /// may be killed by others too: a host that is out of memory does that.
    ByUs,
    /// Its exit status, or 128 and the signal for one that somebody else's
    /// signal has ended.
    With(i32),
}

/// How long a program that has just had an answer is given to ask again or to
/// end, in hundredths of a second.
const PATIENCE: u32 = 1000;

pub struct Program {
    child: Child,
    /// None once it has been seen to end.
    socket: Option<OwnedFd>,
    /// What it has sent last has had no answer, and it may wait for one. That
    /// is so for good after a message that is no access, which gets none.
    owed: bool,
}

impl Program {
    /// Starts it with `args`, and with `+ask=` and the number of its socket. A
    /// name alone is a file here, and is not looked for where the shell looks.
    pub fn start(path: &Path, args: &[String]) -> std::io::Result<Self> {
        // An end that a program has of the other one's socket would keep that
        // open. The socket keeps each ask whole, so `next_ask` never waits for
        // the rest of one.
        let (ours, theirs) = sys::socket_pair()?;
        let fd = theirs.as_raw_fd();
        // A whole path stays as it is by this.
        let mut command = Command::new(Path::new(".").join(path));
        command.args(args).arg(format!("+ask={fd}"));
        // In a group of its own, so that Ctrl-C at a terminal comes to the
        // host's program alone, which then ends this one.
        command.process_group(0);
        // SAFETY: between `fork` and `exec`, where `keep_over_exec` may run.
        unsafe { command.pre_exec(move || sys::keep_over_exec(fd)) };
        Ok(Program {
            child: command.spawn()?,
            socket: Some(ours),
            owed: false,
        })
    }

    /// Whether it has not been seen to end.
    pub fn runs(&self) -> bool {
        self.socket.is_some()
    }
    /// Where its next access can be waited for.
    pub fn socket(&self) -> Option<BorrowedFd<'_>> {
        self.socket.as_ref().map(|s| s.as_fd())
    }

    /// Its next access, which this waits for. None if it has ended, or has sent
    /// what is no access and gets no answer.
    pub fn next_ask(&mut self) -> Option<Ask> {
        let socket = self.socket.as_ref()?;
        // One byte more, so that a message that is too long is seen.
        let mut bytes = [0; Ask::BYTES + 1];
        let n = sys::receive(socket.as_fd(), &mut bytes, false).unwrap_or(0);
        self.owed = n > 0;
        let ask = Ask::from_bytes(&bytes[..n]);
        if ask.is_none() {
            self.socket = None;
        }
        ask
    }

    /// If it has ended, `next_ask` is what sees that.
    pub fn answer(&mut self, answer: Answer) {
        self.owed = false;
        if let Some(socket) = &self.socket {
            let _ = sys::send_whole(socket.as_fd(), &answer.to_bytes());
        }
    }

    /// Ends it if it has not ended, or says what it ended with. One that
    /// still waits for an answer, from a board that is silent, is ended at
    /// once. One that has just had an answer may be on its way to its end, so
    /// it is given ten seconds to ask again or to end, whatever limits the run
    /// has, and is ended after that.
    pub fn ended(mut self) -> Ended {
        self.end()
    }

    fn end(&mut self) -> Ended {
        let mut got = self.child.try_wait().ok().flatten();
        for _ in 0..PATIENCE {
            if got.is_some() || self.owed || self.asks(10) {
                break;
            }
            got = self.child.try_wait().ok().flatten();
        }
        let by_us = got.is_none();
        if by_us {
            let _ = self.child.kill();
            got = self.child.wait().ok();
        }
        self.socket = None;
        // It may have ended by itself just before it was ended here.
        match got.map(|status| (status.code(), status.signal())) {
            Some((Some(code), _)) => Ended::With(code),
            Some(_) if by_us => Ended::ByUs,
            Some((None, Some(signal))) => Ended::With(128 + signal),
            _ => Ended::With(127),
        }
    }

    /// Whether it asks for something within so many milliseconds. If its socket
    /// is closed, that is just a wait.
    fn asks(&mut self, ms: u32) -> bool {
        let Some(socket) = &self.socket else {
            std::thread::sleep(std::time::Duration::from_millis(ms as u64));
            return false;
        };
        let fd = socket.as_fd();
        if !sys::readable(&[fd], ms as i32).is_ok_and(|r| r[0]) {
            return false;
        }
        let asks = sys::receive(fd, &mut [0], true).is_ok_and(|n| n > 0);
        if !asks {
            self.socket = None;
        }
        asks
    }
}

/// A run that ends early leaves no program behind.
impl Drop for Program {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Program {
        // The socket's number may have two digits, which a smaller shell
        // does not take.
        let args = ["-c", script, "bash"].map(String::from);
        Program::start(Path::new("/bin/bash"), &args).expect("a shell")
    }

    #[test]
    fn a_program_that_ends_says_with_what() {
        let mut p = shell("exit 3");
        assert!(p.runs());
        assert_eq!(p.next_ask(), None);
        assert!(!p.runs(), "its socket has closed with it");
        assert_eq!(p.ended(), Ended::With(3));
    }

    #[test]
    fn one_that_another_has_killed_is_told_from_one_ended_here() {
        let mut p = shell("kill -9 $$");
        assert_eq!(p.next_ask(), None);
        assert_eq!(p.ended(), Ended::With(128 + 9));
    }

    /// It has asked for something and waits, so it gets no ten seconds.
    #[test]
    fn one_that_waits_for_an_answer_is_ended_at_once() {
        // Twelve bytes to the socket, whose number is the last argument.
        let mut p = shell(
            "fd=${1#+ask=}; \
             printf '\\1\\0\\0\\0\\2\\0\\0\\0\\3\\0\\0\\0' >&$fd; \
             exec sleep 60",
        );
        let ask = Ask {
            write: true,
            addr: 2,
            data: 3,
        };
        assert_eq!(p.next_ask(), Some(ask));
        let from = std::time::Instant::now();
        assert_eq!(p.ended(), Ended::ByUs);
        assert!(from.elapsed().as_secs() < 5);
    }

    /// It may be on its way to its end after an answer, and is given the time.
    #[test]
    fn one_that_ends_a_little_after_an_answer_says_with_what() {
        let mut p = shell(
            "fd=${1#+ask=}; \
             printf '\\0\\0\\0\\0\\2\\0\\0\\0\\0\\0\\0\\0' >&$fd; \
             head -c 8 <&$fd >/dev/null; sleep 0.3; exit 5",
        );
        assert!(p.next_ask().is_some());
        p.answer(Answer::default());
        assert_eq!(p.ended(), Ended::With(5));
    }

    #[test]
    fn what_is_no_access_ends_the_talk() {
        for no_access in ["too long for one", "short"] {
            let mut p = shell(&format!(
                "fd=${{1#+ask=}}; printf '{no_access}' >&$fd; exit"
            ));
            assert_eq!(p.next_ask(), None);
            assert!(!p.runs());
        }
    }

    /// There is a `bash` where the shell looks, and none here.
    #[test]
    fn a_name_alone_is_a_file_here() {
        assert!(Program::start(Path::new("bash"), &[]).is_err());
    }
}
