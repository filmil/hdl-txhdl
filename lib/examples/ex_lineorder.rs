// SPDX-License-Identifier: Apache-2.0
//! Characters of a recovered line, put back in order.
//!
//! A receiver that gives four characters a clock has to begin a beat
//! somewhere. It finds where a character begins by the comma, and then
//! puts the first one on character 0 or on character 2, and which of the
//! two may differ from one start to the next. `LineOrder` looks at the
//! idle beats, which it knows, and joins the halves of two beats where
//! the characters came in the second position.
//!
//! The line here begins in that position: every beat holds the upper half
//! of one sent beat and the lower half of the next. After a frame the
//! cable is pulled, and all that comes is bad. When it is back the
//! characters are on character 0, and the same frame comes again. The run
//! prints when the line is in order, when it is lost, when the bit that a
//! second clock watches turns, and each word that is not idle. The build
//! simulates the netlist against this run under nvc and Verilator.
use txhdl::comp::trace::{stop, Wave};
use txhdl::comp::{now, signal, DefaultClock, Running, Unit};
use txhdl::types::{Bit, U};
use txhdl_parts::boardlink::{IDLE, START};
use txhdl_parts::lineorder::{lost_after, LineOrder};

/// How long a line in order may go without a good idle beat, for a link
/// whose frames take five clocks.
const LOST: usize = lost_after(5);
type Order = LineOrder![LOST = LOST, Domain = DefaultClock];

/// Four characters, the first the lowest, and a mark for each that is a
/// control character.
type Beat = (u32, u8);

/// A frame of three beats, with the idle beat that follows every frame.
const FRAME: [Beat; 4] = [
    (0x3322_1100 | START, 1),
    (0x7766_5544, 0),
    (0xbbaa_9988, 0),
    (IDLE, 1),
];

/// What a receiver makes of the beat `last` and then `now` where it puts
/// the first character on character 2.
fn second_position(last: Beat, now: Beat) -> Beat {
    (now.0 << 16 | last.0 >> 16, (now.1 << 2 | last.1 >> 2) & 15)
}

fn main() {
    let (data_out, data) = signal::<U<32>, DefaultClock>();
    let (k_out, k) = signal::<U<4>, DefaultClock>();
    let (bad_out, bad) = signal::<U<4>, DefaultClock>();
    let (runs_out, runs) = signal::<Bit, DefaultClock>();
    let (line_data_out, line_data) = signal::<U<32>, DefaultClock>();
    let (line_k_out, line_k) = signal::<U<4>, DefaultClock>();
    let (line_bad_out, line_bad) = signal::<Bit, DefaultClock>();
    let (line_valid_out, line_valid) = signal::<Bit, DefaultClock>();
    let (search_out, search) = signal::<Bit, DefaultClock>();
    let (turn_out, turn) = signal::<Bit, DefaultClock>();
    let mut order = Order::default();

    if let Some(mut w) = Wave::from_env() {
        w.clock::<DefaultClock>();
        w.add("data", &data);
        w.add("k", &k);
        w.add("bad", &bad);
        w.add("runs", &runs);
        w.add("line_order", &order);
        w.add("line_data", &line_data);
        w.add("line_k", &line_k);
        w.add("line_bad", &line_bad);
        w.add("line_valid", &line_valid);
        w.add("search", &search);
        w.add("turn", &turn);
        w.start();
    }

    let mut sim = Running::new(order.run(
        (data, k, bad, runs),
        (
            line_data_out,
            line_k_out,
            line_bad_out,
            line_valid_out,
            search_out,
            turn_out,
        ),
    ));

    // What is sent in each cycle, and nothing where the cable is out.
    let idle = |n: usize| vec![Some((IDLE, 1)); n];
    let frame = FRAME.map(Some).to_vec();
    let script = [
        vec![Some((0, 0)); 2],
        idle(12),
        frame.clone(),
        idle(4),
        vec![None; 70],
        idle(12),
        frame,
        idle(4),
    ];
    let mut last: Beat = (0, 0);
    let mut high = true;
    let mut was = (false, false);
    let mut words = vec![];
    for (cycle, sent) in script.concat().into_iter().enumerate() {
        // The receiver is in reset for the first two cycles, and nothing
        // moves in them: the wave has no sample of the first one's inputs.
        runs_out.set(cycle >= 2);
        high &= sent.is_some();
        let beat = sent.unwrap_or_default();
        let (d, marks) = if high {
            second_position(last, beat)
        } else {
            beat
        };
        last = beat;
        data_out.set(U::from(d));
        k_out.set(U::from(marks));
        bad_out.set(U::from(if sent.is_some() { 0u8 } else { 15 }));
        sim.cycle();

        let is = (line_valid.get().to_bool(), turn.get().to_bool());
        assert_eq!(search.get().to_bool(), !is.0);
        if is.0 != was.0 {
            let say = if is.0 { "in order" } else { "lost" };
            println!("t={:>3} {say}", now());
        }
        if is.1 != was.1 {
            println!("t={:>3} turn {}", now(), is.1 as u8);
        }
        was = is;
        let word = line_data.get().raw() as u32;
        if is.0 && !line_bad.get().to_bool() && word != IDLE {
            let marks = line_k.get().raw();
            println!("t={:>3} word {word:08x} marks {marks:04b}", now());
            words.push(word);
        }
    }
    let sent = [0, 1, 2].map(|i| FRAME[i].0);
    assert_eq!(words, [sent, sent].concat());

    stop();
    txhdl::netlist::write_vhdl_from_env(&Order::lowered("line_order"));
    print!("\n{}", Order::verilog("line_order"));
}
