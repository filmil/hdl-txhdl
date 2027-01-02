// SPDX-License-Identifier: Apache-2.0
//! Characters of a recovered line, put back in order.
//!
//! A receiver that gives four characters a clock has to begin a beat
//! somewhere. It finds where a character begins by the comma, and then
//! puts the first one on any of the four, and which one it is may differ
//! from one start to the next. `LineOrder` looks at the idle beats, which
//! it knows, and joins the last characters of one beat to the first ones of
//! the next where the first one is not on character 0.
//!
//! The line here begins on character 3: every beat holds the last three of
//! one sent beat and the first one of the next. After a frame the cable
//! is pulled, and all that comes is bad. When it is back the first one is
//! on character 1, and the same frame comes again. Then it is on character
//! 2, and at last on character 0. The run prints when the line is in order,
//! when it is lost, when the bit that a second clock watches turns, and
//! each word that is not idle. The build simulates the netlist against this
//! run under nvc and Verilator.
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
/// the first character on character `place`.
fn received(place: u32, last: Beat, now: Beat) -> Beat {
    let data = (now.0 as u64) << 32 | last.0 as u64;
    let marks = (now.1 << place | last.1 >> (4 - place)) & 15;
    ((data >> (32 - 8 * place)) as u32, marks)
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

    // Where the receiver puts the first character in each cycle, and what
    // is sent, or nothing where the cable is out.
    let places = [3, 1, 2, 0];
    let mut script = vec![(places[0], Some((0, 0))); 2];
    for (i, place) in places.into_iter().enumerate() {
        if i != 0 {
            script.extend([(place, None); 70]);
        }
        let line = [vec![FRAME[3]; 12], FRAME.to_vec(), vec![FRAME[3]; 4]];
        script.extend(line.concat().iter().map(|beat| (place, Some(*beat))));
    }
    let mut last: Beat = (0, 0);
    let mut was = (false, false);
    let mut words = vec![];
    for (cycle, (place, sent)) in script.into_iter().enumerate() {
        // The receiver is in reset for the first two cycles, and nothing
        // moves in them: the wave has no sample of the first one's inputs.
        runs_out.set(cycle >= 2);
        let beat = sent.unwrap_or_default();
        let (d, marks) = received(place, last, beat);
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
    assert_eq!(words, [sent; 4].concat());

    stop();
    txhdl::netlist::write_vhdl_from_env(&Order::lowered("line_order"));
    print!("\n{}", Order::verilog("line_order"));
}
