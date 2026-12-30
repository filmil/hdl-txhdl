// SPDX-License-Identifier: Apache-2.0
//! The core and its debug module, joined as the board joins them, the
//! module first. Wires go both ways between the two, so in the run one of
//! them reads the other's a cycle late whichever is polled first, and the
//! netlist reads both on time (issue 2262). `compare.rs` asks whether a
//! debugger can tell.
use txhdl::comp::{join2, signal, tie, DefaultClock, In, Out, Rx, Tx, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};
use txhdl_parts::bus::axi::{Done, Grant, Issue, R, W};
use txhdl_parts::bus::axi_lite::{
    LiteAr, LiteAw, LiteB, LitePort, LiteR, LiteW,
};
use vreteno32::core::Writeback;
use vreteno32::debug::{Dm, DmCore};
use vreteno32::hart::{Hart, HartIn, HartOut};
use vreteno32::isa::{add, addi, jal};
use vreteno32::program::Asm;

/// The two, with the debugger's bus and what the core retires outside.
/// The core's bus is outside too, and nothing answers it: the program
/// stays in the instruction memory.
#[derive(Trace, Default)]
pub struct Dbgpair {
    pub dmod: Dm,
    pub cpu: Hart<2, 16384, 1, 0, 0>,
}

impl Dbgpair {
    /// The two, with the core's program loaded.
    pub fn with(program: &[u32]) -> Self {
        Dbgpair {
            dmod: Dm::default(),
            cpu: Hart::with(program),
        }
    }
}

/// A loop that counts in `x5` and writes what it makes of `x5` and `x7`,
/// so that what a debugger reads says when the core halted, and what the
/// core retires says what a debugger wrote.
pub fn program() -> Vec<u32> {
    let mut a = Asm::default();
    a.emit(addi(5, 0, 0));
    a.emit(addi(7, 0, 64));
    let top = a.label();
    a.place(top);
    a.emit(addi(5, 5, 1));
    a.emit(add(8, 7, 5));
    a.emit(addi(9, 8, 3));
    a.to(top, |o| jal(0, o));
    a.words()
}

#[lower]
impl Unit for Dbgpair {
    async fn run(
        &mut self,
        (rst, aw, ar, w, rdata, done, grant): (
            In<Bit>,
            Rx<LiteAw<32>>,
            Rx<LiteAr<32>>,
            Rx<LiteW<32, 4>>,
            Rx<R<32, 2>>,
            Rx<Done<2>>,
            Rx<Grant<2>>,
        ),
        (b, r, wb, issue, wbeat, release): (
            Tx<LiteB>,
            Tx<LiteR<32>>,
            Out<Writeback>,
            Tx<Issue<32>>,
            Tx<W<32, 4>>,
            Tx<Grant<2>>,
        ),
    ) {
        let (haltreq_o, haltreq_i) = signal::<Bit, DefaultClock>();
        let (resumereq_o, resumereq_i) = signal::<Bit, DefaultClock>();
        let (regno_o, regno_i) = signal::<U<16>, DefaultClock>();
        let (wdata_o, wdata_i) = signal::<U<32>, DefaultClock>();
        let (we_o, we_i) = signal::<Bit, DefaultClock>();
        let (debug_o, debug_i) = signal::<Bit, DefaultClock>();
        let (word_o, word_i) = signal::<U<32>, DefaultClock>();
        // What the core says and nobody here reads.
        let (halt_o, _halt_i) = signal::<Bit, DefaultClock>();
        let (instr_o, _instr_i) = signal::<U<32>, DefaultClock>();
        let (asleep_o, _asleep_i) = signal::<Bit, DefaultClock>();
        join2(
            self.dmod.run(
                LitePort { aw, ar, w, b, r },
                DmCore {
                    halted: debug_i,
                    rdata: word_i,
                    haltreq_o,
                    resumereq_o,
                    regno_o,
                    wdata_o,
                    we_o,
                },
            ),
            self.cpu.run(
                HartIn {
                    rst,
                    irq: tie(Bit::Zero),
                    tirq: tie(Bit::Zero),
                    sirq: tie(Bit::Zero),
                    rdata,
                    done,
                    grant,
                    haltreq: haltreq_i,
                    resumereq: resumereq_i,
                    dbg_regno: regno_i,
                    dbg_wdata: wdata_i,
                    dbg_we: we_i,
                    time: tie(U::<64>::from(0u64)),
                    seirq: tie(Bit::Zero),
                    dc_snoop: tie(U::<9>::from(0u16)),
                },
                HartOut {
                    halt: halt_o,
                    instr: instr_o,
                    wb,
                    issue,
                    wbeat,
                    release,
                    dbg: debug_o,
                    dbg_rdata: word_o,
                    asleep: asleep_o,
                },
            ),
        )
        .await;
    }
}
