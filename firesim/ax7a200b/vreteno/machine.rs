// SPDX-License-Identifier: Apache-2.0
//! Vreteno with a program, as one unit for FireSim to step (issue 2229): one
//! hart, the boot memory with the program, the data memory, the timer and the
//! serial port, on one clock, and [`Look`] beside them for the host.
//!
//! It is the machine of `vreteno32::run`, with that machine's address map and
//! types, written as a unit of units, so that it has a netlist. The memories
//! are inside, so FireSim has nothing to model.
use crate::look::Look;
use txhdl::comp::{chan, join2, signal, tie, DefaultClock, In, Out, Unit};
use txhdl::types::{Bit, U};
use txhdl::{lower, Trace};
use txhdl_parts::bus::axi::{
    Answer, Ar, Aw, AxiHost, AxiPer, Done, Grant, Issue, PerPort, PerReq, B, R,
    W,
};
use txhdl_parts::bus::axi_lite::{
    LiteAr, LiteAw, LiteB, LitePort, LiteR, LiteW,
};
use vreteno32::core::Writeback;
use vreteno32::dmem::Dmem;
use vreteno32::hart::{Hart, HartIn, HartOut};
use vreteno32::rom::Rom;
use vreteno32::run::{Rtr, Serial};
use vreteno32::timer::Timer;
use vreteno32::uart::Uart;

/// The machine. The serial port sends at four cycles a bit.
#[derive(Trace, Default)]
pub struct Machine {
    pub cpu: Hart![ID = 2],
    pub host: AxiHost![ADDR = 32, DATA = 32, STRB = 4, ID = 2, IDS = 4],
    pub router: Rtr,
    pub pdmem: AxiPer![ADDR = 32, DATA = 32, STRB = 4, ID = 2],
    pub dmem: Dmem![ID = 2],
    pub ptimer: AxiPer![ADDR = 32, DATA = 32, STRB = 4, ID = 2],
    pub timer: Timer<2>,
    pub puart: Serial,
    pub uart: Uart<4>,
    pub prom: AxiPer![ADDR = 32, DATA = 32, STRB = 4, ID = 2],
    pub rom: Rom<2>,
    pub look: Look,
}

impl Machine {
    /// The machine with a program in its boot memory, and the first bytes of
    /// its data memory.
    pub fn with(text: &[u32], data: &[u8]) -> Self {
        Machine {
            cpu: Hart::with(text),
            dmem: Dmem::with(data),
            rom: Rom::with(text),
            ..Default::default()
        }
    }
}

#[lower]
impl Unit for Machine {
    async fn run(
        &mut self,
        (rst, a): (In<Bit>, In<U<16>>),
        (z, v): (Out<U<16>>, Out<Bit>),
    ) {
        let rst_timer = rst.clone();
        let rst_uart = rst.clone();
        // The hart and its tracker.
        let (issue_tx, issue_rx) = chan::<Issue<32>, DefaultClock>();
        let (wbeat_tx, wbeat_rx) = chan::<W<32, 4>, DefaultClock>();
        let (release_tx, release_rx) = chan::<Grant<2>, DefaultClock>();
        let (grant_tx, grant_rx) = chan::<Grant<2>, DefaultClock>();
        let (done_tx, done_rx) = chan::<Done<2>, DefaultClock>();
        let (rdata_tx, rdata_rx) = chan::<R<32, 2>, DefaultClock>();
        // What the hart says of each cycle, and the timer's lines to it.
        let (halt_o, halt_i) = signal::<Bit, DefaultClock>();
        let (instr_o, instr_i) = signal::<U<32>, DefaultClock>();
        let (retire_o, retire_i) = signal::<Writeback, DefaultClock>();
        let (tirq_o, tirq_i) = signal::<Bit, DefaultClock>();
        let (sirq_o, sirq_i) = signal::<Bit, DefaultClock>();
        let (time_o, time_i) = signal::<U<64>, DefaultClock>();
        // Lines that nothing here reads: a second hart's, the debugger's, the
        // hart asleep, and the serial port's interrupt.
        let (tirq1_o, _tirq1_i) = signal::<Bit, DefaultClock>();
        let (sirq1_o, _sirq1_i) = signal::<Bit, DefaultClock>();
        let (debug_o, _debug_i) = signal::<Bit, DefaultClock>();
        let (dbg_rdata_o, _dbg_rdata_i) = signal::<U<32>, DefaultClock>();
        let (asleep_o, _asleep_i) = signal::<Bit, DefaultClock>();
        let (uirq_o, _uirq_i) = signal::<Bit, DefaultClock>();
        // The serial line.
        let (line_o, line_i) = signal::<Bit, DefaultClock>();
        // The tracker and the router.
        let (aw_tx, aw_rx) = chan::<Aw<32, 2>, DefaultClock>();
        let (ar_tx, ar_rx) = chan::<Ar<32, 2>, DefaultClock>();
        let (w_tx, w_rx) = chan::<W<32, 4>, DefaultClock>();
        let (b_tx, b_rx) = chan::<B<2>, DefaultClock>();
        let (r_tx, r_rx) = chan::<R<32, 2>, DefaultClock>();
        // The router and each peripheral's tracker, in the map's order: the
        // data memory, the timer, the serial port, the boot memory.
        let (aw0_tx, aw0_rx) = chan::<Aw<32, 2>, DefaultClock>();
        let (ar0_tx, ar0_rx) = chan::<Ar<32, 2>, DefaultClock>();
        let (w0_tx, w0_rx) = chan::<W<32, 4>, DefaultClock>();
        let (b0_tx, b0_rx) = chan::<B<2>, DefaultClock>();
        let (r0_tx, r0_rx) = chan::<R<32, 2>, DefaultClock>();
        let (aw1_tx, aw1_rx) = chan::<Aw<32, 2>, DefaultClock>();
        let (ar1_tx, ar1_rx) = chan::<Ar<32, 2>, DefaultClock>();
        let (w1_tx, w1_rx) = chan::<W<32, 4>, DefaultClock>();
        let (b1_tx, b1_rx) = chan::<B<2>, DefaultClock>();
        let (r1_tx, r1_rx) = chan::<R<32, 2>, DefaultClock>();
        let (aw2_tx, aw2_rx) = chan::<Aw<32, 2>, DefaultClock>();
        let (ar2_tx, ar2_rx) = chan::<Ar<32, 2>, DefaultClock>();
        let (w2_tx, w2_rx) = chan::<W<32, 4>, DefaultClock>();
        let (b2_tx, b2_rx) = chan::<B<2>, DefaultClock>();
        let (r2_tx, r2_rx) = chan::<R<32, 2>, DefaultClock>();
        let (aw3_tx, aw3_rx) = chan::<Aw<32, 2>, DefaultClock>();
        let (ar3_tx, ar3_rx) = chan::<Ar<32, 2>, DefaultClock>();
        let (w3_tx, w3_rx) = chan::<W<32, 4>, DefaultClock>();
        let (b3_tx, b3_rx) = chan::<B<2>, DefaultClock>();
        let (r3_tx, r3_rx) = chan::<R<32, 2>, DefaultClock>();
        // Each tracker and its peripheral.
        let (req0_tx, req0_rx) = chan::<PerReq<32, 2>, DefaultClock>();
        let (wd0_tx, wd0_rx) = chan::<W<32, 4>, DefaultClock>();
        let (ans0_tx, ans0_rx) = chan::<Answer<2>, DefaultClock>();
        let (rb0_tx, rb0_rx) = chan::<R<32, 2>, DefaultClock>();
        let (req1_tx, req1_rx) = chan::<PerReq<32, 2>, DefaultClock>();
        let (wd1_tx, wd1_rx) = chan::<W<32, 4>, DefaultClock>();
        let (ans1_tx, ans1_rx) = chan::<Answer<2>, DefaultClock>();
        let (rb1_tx, rb1_rx) = chan::<R<32, 2>, DefaultClock>();
        let (req3_tx, req3_rx) = chan::<PerReq<32, 2>, DefaultClock>();
        let (wd3_tx, wd3_rx) = chan::<W<32, 4>, DefaultClock>();
        let (ans3_tx, ans3_rx) = chan::<Answer<2>, DefaultClock>();
        let (rb3_tx, rb3_rx) = chan::<R<32, 2>, DefaultClock>();
        // The bridge and the serial port.
        let (law_tx, law_rx) = chan::<LiteAw<32>, DefaultClock>();
        let (lar_tx, lar_rx) = chan::<LiteAr<32>, DefaultClock>();
        let (lw_tx, lw_rx) = chan::<LiteW<32, 4>, DefaultClock>();
        let (lb_tx, lb_rx) = chan::<LiteB, DefaultClock>();
        let (lr_tx, lr_rx) = chan::<LiteR<32>, DefaultClock>();
        // A unit that drives a wire runs before the one that reads it: the
        // timer before the hart, and all of them before `look`.
        join2(
            join2(
                join2(
                    join2(
                        self.timer.run(
                            PerPort {
                                req: req1_rx,
                                w: wd1_rx,
                                ans: ans1_tx,
                                r: rb1_tx,
                            },
                            (
                                rst_timer, tirq_o, sirq_o, time_o, tirq1_o,
                                sirq1_o,
                            ),
                        ),
                        self.uart.run(
                            LitePort {
                                aw: law_rx,
                                ar: lar_rx,
                                w: lw_rx,
                                b: lb_tx,
                                r: lr_tx,
                            },
                            (rst_uart, tie(Bit::One), line_o, uirq_o),
                        ),
                    ),
                    join2(
                        join2(
                            self.dmem.run(
                                PerPort {
                                    req: req0_rx,
                                    w: wd0_rx,
                                    ans: ans0_tx,
                                    r: rb0_tx,
                                },
                                (),
                            ),
                            self.rom.run(
                                PerPort {
                                    req: req3_rx,
                                    w: wd3_rx,
                                    ans: ans3_tx,
                                    r: rb3_tx,
                                },
                                (),
                            ),
                        ),
                        self.cpu.run(
                            HartIn {
                                rst,
                                irq: tie(Bit::Zero),
                                tirq: tirq_i,
                                sirq: sirq_i,
                                rdata: rdata_rx,
                                done: done_rx,
                                grant: grant_rx,
                                haltreq: tie(Bit::Zero),
                                resumereq: tie(Bit::Zero),
                                dbg_regno: tie(U::<16>::from(0u16)),
                                dbg_wdata: tie(U::<32>::from(0u32)),
                                dbg_we: tie(Bit::Zero),
                                time: time_i,
                                seirq: tie(Bit::Zero),
                                dc_snoop: tie(U::<9>::from(0u16)),
                            },
                            HartOut {
                                halt: halt_o,
                                instr: instr_o,
                                wb: retire_o,
                                issue: issue_tx,
                                wbeat: wbeat_tx,
                                release: release_tx,
                                dbg: debug_o,
                                dbg_rdata: dbg_rdata_o,
                                asleep: asleep_o,
                            },
                        ),
                    ),
                ),
                join2(
                    self.host.run(
                        (issue_rx, wbeat_rx, b_rx, r_rx, release_rx),
                        (aw_tx, ar_tx, w_tx, grant_tx, done_tx, rdata_tx),
                    ),
                    self.router.run(
                        (
                            aw_rx,
                            ar_rx,
                            w_rx,
                            [b0_rx, b1_rx, b2_rx, b3_rx],
                            [r0_rx, r1_rx, r2_rx, r3_rx],
                        ),
                        (
                            [aw0_tx, aw1_tx, aw2_tx, aw3_tx],
                            [ar0_tx, ar1_tx, ar2_tx, ar3_tx],
                            [w0_tx, w1_tx, w2_tx, w3_tx],
                            b_tx,
                            r_tx,
                        ),
                    ),
                ),
            ),
            join2(
                join2(
                    join2(
                        self.pdmem.run(
                            (aw0_rx, ar0_rx, w0_rx, ans0_rx, rb0_rx),
                            (req0_tx, wd0_tx, b0_tx, r0_tx),
                        ),
                        self.ptimer.run(
                            (aw1_rx, ar1_rx, w1_rx, ans1_rx, rb1_rx),
                            (req1_tx, wd1_tx, b1_tx, r1_tx),
                        ),
                    ),
                    join2(
                        self.puart.run(
                            (aw2_rx, ar2_rx, w2_rx, [lb_rx], [lr_rx]),
                            ([law_tx], [lar_tx], [lw_tx], b2_tx, r2_tx),
                        ),
                        self.prom.run(
                            (aw3_rx, ar3_rx, w3_rx, ans3_rx, rb3_rx),
                            (req3_tx, wd3_tx, b3_tx, r3_tx),
                        ),
                    ),
                ),
                self.look
                    .run((a, line_i, halt_i, instr_i, retire_i), (z, v)),
            ),
        )
        .await;
    }
}
