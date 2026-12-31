// SPDX-License-Identifier: Apache-2.0
//! `#[pipelined]` writes the unit that `mac.rs` has by hand (issue 2252): the
//! same netlist, to the byte, and the same run. And other functions of its
//! one shape: an operation of another length, one argument, arguments that
//! are used twice or not kept, and an expression as an operand.
use txhdl::comp::{chan, DefaultClock, Running, Rx, Tx, Unit};
use txhdl::types::U;
use txhdl::{lower, pipelined};

#[pipelined(mul = 3)]
pub async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
    let p = mul(a, b);
    p.await + c
}

/// One argument, and nothing to keep for later.
#[pipelined(mul = 1)]
async fn square(x: U<32>) -> U<64> {
    let y = mul(x, x);
    y.await
}

/// Operands of several tokens, an argument that the operation and the result
/// both use, and one with a name that the unit has too; four clocks, so five
/// lines and not a power of two.
#[pipelined(mul = 4)]
async fn scaled_sum(scale: U<32>, x: U<32>, last: U<64>) -> U<64> {
    let product = mul(scale ^ x, x + 1);
    last + product.await + x.zext::<64>() - last.slice::<0, 8>().zext::<64>()
}

/// A function of the file's own, which a result calls.
#[lower]
fn half(x: U<64>) -> U<64> {
    x >> 1u32
}

#[pipelined(mul = 2)]
async fn halved(x: U<32>, y: U<32>) -> U<64> {
    let p = mul(x, y);
    half(p.await)
}

#[test]
fn it_writes_the_netlist_of_the_unit_by_hand() {
    let (written, by_hand) =
        (Mac::lowered("mac"), pipehand::Mac::<4>::lowered("mac"));
    assert_eq!(written.verilog(), by_hand.verilog());
    assert_eq!(written.vhdl(), by_hand.vhdl());
}

/// The results of a unit that is offered `calls`, one at a time where `x`,
/// a run of random numbers, says so, with room for a result where it says so;
/// each with the clock it came in.
fn results<In, F>(
    calls: &[In],
    unit: impl FnOnce(Rx<In>, Tx<U<64>>) -> F,
) -> Vec<(usize, u64)>
where
    In: txhdl::types::Transaction + Copy + Default + 'static,
    F: std::future::Future<Output = ()>,
{
    let (tx, inp) = chan::<In, DefaultClock>();
    let (out, rx) = chan::<U<64>, DefaultClock>();
    let mut sim = Running::new(unit(inp, out));
    let (mut came, mut next, mut x) = (Vec::new(), 0, 0x9e37_79b9_u64);
    for t in 0..600 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        if (x >> 20) & 3 != 0 {
            came.extend(rx.recv().map(|v| (t, v.raw() as u64)));
        }
        if next < calls.len() && (x >> 30) & 3 != 0 && tx.ready().to_bool() {
            tx.send(calls[next]);
            next += 1;
        }
        sim.cycle();
    }
    came
}

fn values(came: &[(usize, u64)]) -> Vec<u64> {
    came.iter().map(|(_, v)| *v).collect()
}

/// A hundred words with bits all over.
fn words() -> Vec<u32> {
    (1..=100u32).map(|n| n.wrapping_mul(0x9e37_79b9)).collect()
}

#[test]
fn it_runs_as_the_unit_by_hand_does() {
    let args = |n: &u32| (U::from(*n), U::from(!*n), U::from(*n >> 3));
    let calls: Vec<MacIn> = words()
        .iter()
        .map(|n| {
            let (a, b, c) = args(n);
            MacIn { a, b, c }
        })
        .collect();
    let same: Vec<pipehand::MacIn> = words()
        .iter()
        .map(|n| {
            let (a, b, c) = args(n);
            pipehand::MacIn { a, b, c }
        })
        .collect();
    let (mut written, mut by_hand) =
        (Mac::default(), pipehand::Mac::<4>::default());
    let came = results(&calls, |i, o| written.run(i, o));
    assert_eq!(came.len(), 100);
    assert_eq!(came, results(&same, |i, o| by_hand.run(i, o)));
}

#[test]
fn one_argument_is_the_channels_own_type() {
    let calls: Vec<U<32>> = words().into_iter().map(U::from).collect();
    let mut unit = Square::default();
    let came = results(&calls, |i, o| unit.run(i, o));
    let want: Vec<u64> = words()
        .iter()
        .map(|n| u64::from(*n) * u64::from(*n))
        .collect();
    assert_eq!(values(&came), want);
    // Two lines, and no cell but the product's.
    let v = Square::lowered("square").verilog();
    assert!(v.contains("wait0_y [0:1];"), "{v}");
    assert!(!v.contains("wait0_x"), "{v}");
}

#[test]
fn five_lines_and_arguments_used_twice() {
    let calls: Vec<ScaledSumIn> = words()
        .iter()
        .map(|n| ScaledSumIn {
            scale: U::from(*n),
            x: U::from(*n >> 5),
            last: U::from(u64::from(*n) << 9 | 7),
        })
        .collect();
    let want: Vec<u64> = words()
        .iter()
        .map(|n| {
            let (scale, x) = (u64::from(*n), u64::from(*n >> 5));
            let last = scale << 9 | 7;
            let product = (scale ^ x) * (x + 1);
            last.wrapping_add(product)
                .wrapping_add(x)
                .wrapping_sub(last & 0xff)
        })
        .collect();
    let mut unit = ScaledSum::default();
    let came = results(&calls, |i, o| unit.run(i, o));
    assert_eq!(values(&came), want);
    // What the result does not use is not kept.
    let v = ScaledSum::lowered("sum").verilog();
    assert!(v.contains("wait0_x [0:4];"), "{v}");
    assert!(v.contains("wait0_last [0:4];"), "{v}");
    assert!(!v.contains("wait0_scale"), "{v}");
}

/// With the output always open, the results of a unit and those of the
/// function it was written of, run by `pipeline::drive`: the same, in the
/// same clocks, a call offered in every clock but each `gap`th.
fn beside<In, F, G>(
    calls: &[In],
    gap: usize,
    unit: impl FnOnce(Rx<In>, Tx<U<64>>) -> F,
    function: impl FnOnce(Rx<In>, Tx<U<64>>) -> G,
) where
    In: txhdl::types::Transaction + Copy + Default + 'static,
    F: std::future::Future<Output = ()>,
    G: std::future::Future<Output = ()>,
{
    fn open<In, F>(
        calls: &[In],
        gap: usize,
        unit: impl FnOnce(Rx<In>, Tx<U<64>>) -> F,
    ) -> Vec<(usize, u64)>
    where
        In: txhdl::types::Transaction + Copy + Default + 'static,
        F: std::future::Future<Output = ()>,
    {
        let (tx, inp) = chan::<In, DefaultClock>();
        let (out, rx) = chan::<U<64>, DefaultClock>();
        let mut sim = Running::new(unit(inp, out));
        let (mut came, mut next) = (Vec::new(), 0);
        for t in 0..220 {
            came.extend(rx.recv().map(|v| (t, v.raw() as u64)));
            if next < calls.len() && t % gap != 0 && tx.ready().to_bool() {
                tx.send(calls[next]);
                next += 1;
            }
            sim.cycle();
        }
        came
    }
    let came = open(calls, gap, unit);
    assert_eq!(came.len(), calls.len());
    assert_eq!(came, open(calls, gap, function), "a gap at each {gap}th");
}

#[test]
fn each_function_runs_as_its_unit() {
    use txhdl::pipeline::drive;
    for gap in [2, 3, 1000] {
        let calls: Vec<MacIn> = words()
            .iter()
            .map(|n| MacIn {
                a: U::from(*n),
                b: U::from(!*n),
                c: U::from(*n >> 3),
            })
            .collect();
        let mut unit = Mac::default();
        beside(
            &calls,
            gap,
            |i, o| unit.run(i, o),
            |i, o| drive(|x: MacIn| mac(x.a, x.b, x.c), i, o),
        );
        let calls: Vec<U<32>> = words().into_iter().map(U::from).collect();
        let mut unit = Square::default();
        beside(
            &calls,
            gap,
            |i, o| unit.run(i, o),
            |i, o| drive(square, i, o),
        );
        let calls: Vec<ScaledSumIn> = words()
            .iter()
            .map(|n| ScaledSumIn {
                scale: U::from(*n),
                x: U::from(*n >> 5),
                last: U::from(u64::from(*n) << 9 | 7),
            })
            .collect();
        let mut unit = ScaledSum::default();
        beside(
            &calls,
            gap,
            |i, o| unit.run(i, o),
            |i, o| {
                drive(|x: ScaledSumIn| scaled_sum(x.scale, x.x, x.last), i, o)
            },
        );
    }
}

#[test]
fn a_result_may_call_a_lowered_function() {
    let calls: Vec<HalvedIn> = words()
        .iter()
        .map(|n| HalvedIn {
            x: U::from(*n),
            y: U::from(!*n),
        })
        .collect();
    let want: Vec<u64> = words()
        .iter()
        .map(|n| u64::from(*n) * u64::from(!*n) / 2)
        .collect();
    let mut unit = Halved::default();
    let came = results(&calls, |i, o| unit.run(i, o));
    assert_eq!(values(&came), want);
    let v = Halved::lowered("halved").verilog();
    assert!(v.contains(" >> "), "{v}");
}
