// SPDX-License-Identifier: Apache-2.0
//! What a host does with a design that FireAxe has cut over two boards
//! (issues 2378, 2406 and 2436): the steps of a run, and its two programs,
//! FireSim's, one for each half.
//!
//! [`steps::Steps`] makes a run of whatever two boards it is given: the real
//! ones on the Ethernet, and two Verilated ones in `counter/cut_boards.rs`. So
//! what runs on the boards has run in the simulation.
pub mod program;
pub mod steps;
pub mod sys;

/// What FireSim's programs ask for and get, one access of a register at a time.
/// `ask.h` has the same for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    pub write: bool,
    pub addr: u32,
    pub data: u32,
}

/// `resp` is AXI's, and 0 is good.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub data: u32,
    pub resp: u32,
}

impl Ask {
    /// The bytes of one on the socket.
    pub const BYTES: usize = 12;

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let [write, addr, data] = words(bytes)?;
        Some(Ask {
            write: write != 0,
            addr,
            data,
        })
    }
    pub fn to_bytes(self) -> Vec<u8> {
        bytes(&[self.write as u32, self.addr, self.data])
    }
}

impl Answer {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let [data, resp] = words(bytes)?;
        Some(Answer { data, resp })
    }
    pub fn to_bytes(self) -> Vec<u8> {
        bytes(&[self.data, self.resp])
    }
}

/// Both ends of the socket are on this host, so the words are in its order.
fn words<const N: usize>(bytes: &[u8]) -> Option<[u32; N]> {
    if bytes.len() != 4 * N {
        return None;
    }
    let mut words = [0; N];
    for (word, four) in words.iter_mut().zip(bytes.chunks_exact(4)) {
        *word = u32::from_ne_bytes(four.try_into().ok()?);
    }
    Some(words)
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_ne_bytes()).collect()
}
