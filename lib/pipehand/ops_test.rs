// SPDX-License-Identifier: Apache-2.0
//! The operations of `pipeline::ops`, whose values are still to come (issue
//! 2252): how many clocks they take, what a wait after them does, and what
//! becomes of a value that is misused. What the compiler refuses is in the
//! probes `probe_later_*` of `experiments`.
use pipehand::{Mac, MacIn};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use txhdl::comp::{
    chan, join2, now, settle, tick, Clock, DefaultClock, Running, Rx, Tx, Unit,
};
use txhdl::pipeline::drive;
use txhdl::pipeline::ops::{mul, Later};
use txhdl::types::U;

/// The function of the unit by hand.
async fn mac(a: U<32>, b: U<32>, c: U<64>) -> U<64> {
    let p = mul::<3>(a, b);
    p.await + c
}

fn u<const N: usize>(v: u64) -> U<N> {
    U::from(v)
}

/// How many clocks a call takes, and what it gives.
fn clocks(f: impl Future<Output = U<64>>) -> (u64, u64) {
    let got = Cell::new(None);
    {
        let mut sim = Running::new(async {
            DefaultClock::rising().await;
            let start = now();
            let v = f.await;
            let took = (now() - start) / DefaultClock::PERIOD;
            got.set(Some((took, v.raw() as u64)));
        });
        for _ in 0..40 {
            if sim.cycle() {
                break;
            }
        }
    }
    got.get().expect("it ends")
}

#[test]
fn it_takes_its_clocks_from_the_call() {
    assert_eq!(clocks(mac(u(6), u(7), u(100))), (3, 142));
}

/// Two that are called together run side by side, in whatever order they
/// are awaited, and of whatever length.
#[test]
fn two_run_side_by_side() {
    let one_way = async {
        let p = mul::<3>(u(2), u(3));
        let q = mul::<3>(u(4), u(5));
        p.await + q.await
    };
    assert_eq!(clocks(one_way), (3, 26));
    let other_way = async {
        let p = mul::<2>(u(2), u(3));
        let q = mul::<5>(u(4), u(5));
        q.await + p.await
    };
    assert_eq!(clocks(other_way), (5, 26));
}

/// One that needs the other's value starts when that has come.
#[test]
fn one_after_the_other_adds_up() {
    let chain = async {
        let p = mul::<3>(u(2), u(3)).await;
        mul::<2>(p.resize::<32>(), u(4)).await
    };
    assert_eq!(clocks(chain), (5, 24));
}

/// Why an `async fn` is not enough as the operation: it starts at its
/// first poll, so the second one waits for the first.
#[test]
fn an_async_fn_starts_late() {
    async fn lazy(a: U<32>, b: U<32>) -> U<64> {
        for _ in 0..3 {
            tick().await;
        }
        a.mul::<64>(b)
    }
    let two = async {
        let p = lazy(u(2), u(3));
        let q = lazy(u(4), u(5));
        p.await + q.await
    };
    assert_eq!(clocks(two), (6, 26));
}

/// Never awaited: Rust says so for a bare call and for an unused name
/// (`probe_later_dropped`, `probe_later_unused`), and Clippy for `let _`,
/// but nobody says so for a name with an underscore. The call takes no
/// time for either, and the annotation has to refuse them, since the
/// hardware would hold an operation for nothing.
#[test]
#[allow(clippy::let_underscore_future)]
fn one_never_awaited_can_be_silent() {
    let quiet = async {
        let _ = mul::<3>(u(2), u(3));
        let _p = mul::<9>(u(2), u(3));
        u::<64>(1)
    };
    assert_eq!(clocks(quiet), (0, 1));
}

/// Awaited twice: refused by name (`probe_later_twice`), but not through
/// a reference, where the value just comes again.
#[test]
fn a_second_await_through_a_reference_gives_it_again() {
    let twice = async {
        let mut p = mul::<3>(u(2), u(3));
        (&mut p).await + p.await
    };
    assert_eq!(clocks(twice), (3, 12));
}

/// Kept from one call to the next: Rust allows it, in a cell outside of
/// the function, and the call then gives a value of another one. The
/// annotation has to refuse every name that is neither an argument nor a
/// `let` of the function. As an argument it cannot come, since no
/// channel takes it (`probe_later_argument`).
#[test]
fn one_kept_for_the_next_call_mixes_the_calls() {
    let kept: RefCell<Option<Later<U<64>>>> = RefCell::new(None);
    let call = |a: u64| {
        let before = kept.replace(Some(mul::<3>(u(a), u(10))));
        async move {
            match before {
                Some(p) => p.await,
                None => u(0),
            }
        }
    };
    let two = async {
        let first = call(1).await;
        let second = call(2).await;
        first + second
    };
    // The second call gives the first one's ten, and not its twenty.
    assert_eq!(clocks(two), (3, 10));
}

/// The results of a unit that takes `calls`, one offered in every clock
/// that is not a multiple of `gap`, with the clock each came in.
fn results<F: Future<Output = ()>>(
    gap: usize,
    unit: impl FnOnce(Rx<MacIn>, Tx<U<64>>) -> F,
) -> Vec<(usize, u64)> {
    let (tx, inp) = chan::<MacIn, DefaultClock>();
    let (out, rx) = chan::<U<64>, DefaultClock>();
    let mut sim = Running::new(unit(inp, out));
    let mut came = Vec::new();
    for t in 0..80 {
        if let Some(v) = rx.recv() {
            came.push((t, v.raw() as u64));
        }
        if t % gap != 0 && tx.ready().to_bool() {
            let n = t as u64;
            tx.send(MacIn {
                a: u(n),
                b: u(n + 1),
                c: u(1000 * n),
            });
        }
        sim.cycle();
    }
    came
}

/// Run by today's `drive`, the function gives what the unit by hand
/// gives, in the same clocks, as long as the output has room.
#[test]
fn the_function_keeps_the_clocks_of_the_unit_by_hand() {
    for gap in [2, 3, 7, 100] {
        let function = results(gap, |inp, out| {
            drive(|i: MacIn| mac(i.a, i.b, i.c), inp, out)
        });
        let mut unit = Mac::<4>::default();
        let by_hand = results(gap, |inp, out| unit.run(inp, out));
        assert!(function.len() > 30, "{}", function.len());
        assert_eq!(function, by_hand, "a gap at every {gap}th clock");
    }
}

/// With the output shut at random, `drive` holds all its calls and the unit
/// by hand only those that have no room, so the clocks differ. The values and
/// their order do not: a hundred calls give the same results.
#[test]
fn a_shut_output_changes_no_value() {
    fn values<F: Future<Output = ()>>(
        unit: impl FnOnce(Rx<MacIn>, Tx<U<64>>) -> F,
    ) -> Vec<u64> {
        let (tx, inp) = chan::<MacIn, DefaultClock>();
        let (out, rx) = chan::<U<64>, DefaultClock>();
        let mut sim = Running::new(unit(inp, out));
        let (mut came, mut n, mut x) = (Vec::new(), 0, 0x9e37_79b9_u64);
        for _ in 0..1000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            if x >> 20 & 3 != 0 {
                came.extend(rx.recv().map(|v| v.raw() as u64));
            }
            if n < 100 && x >> 30 & 3 != 0 && tx.ready().to_bool() {
                tx.send(MacIn {
                    a: u(n),
                    b: u(n + 1),
                    c: u(1000 * n),
                });
                n += 1;
            }
            sim.cycle();
        }
        came
    }
    let function =
        values(|inp, out| drive(|i: MacIn| mac(i.a, i.b, i.c), inp, out));
    let mut unit = Mac::<4>::default();
    let by_hand = values(|inp, out| unit.run(inp, out));
    assert_eq!(function.len(), 100);
    assert_eq!(function, by_hand);
}

/// Run a future in a process of its own to its end, for four hundred steps at
/// most, and give what it leaves.
fn to_the_end<T: Copy>(f: impl Future<Output = T>) -> T {
    let got = Cell::new(None);
    {
        let mut sim = Running::new(async { got.set(Some(f.await)) });
        let ended = (0..400).any(|_| sim.step());
        assert!(ended, "it ends");
    }
    got.get().expect("it left a value")
}

/// A wait after the value is for the next edge, also where the value was due
/// long before it was awaited.
#[test]
fn a_wait_after_the_value_takes_a_clock() {
    let took = to_the_end(async {
        DefaultClock::rising().await;
        let start = now();
        let _ = mul::<3>(u(2), u(3)).await;
        let came = now();
        tick().await;
        let next = now();
        let p = mul::<2>(u(2), u(3));
        for _ in 0..7 {
            tick().await;
        }
        let late = now();
        let _ = p.await;
        let same = now();
        tick().await;
        [came - start, next - came, same - late, now() - same]
    });
    assert_eq!(took, [6, 2, 0, 2]);
}

/// The process is held while the value falls due, as `drive` holds a call
/// when the output has no room. It goes on at the first edge after that, also
/// where it is polled again between two edges, and a wait after the value
/// takes a clock of its own.
#[test]
fn a_wait_after_a_value_that_came_while_held_takes_a_clock() {
    // How many steps after the call the process is polled again, and how many
    // after it the process goes on.
    for (again, came) in [(22, 22), (23, 24)] {
        let seen = RefCell::new(Vec::new());
        let mut sim = Running::new(async {
            DefaultClock::rising().await;
            let p = mul::<3>(u(2), u(3));
            seen.borrow_mut().push(now());
            let _ = p.await;
            seen.borrow_mut().push(now());
            tick().await;
            seen.borrow_mut().push(now());
        });
        while seen.borrow().is_empty() {
            sim.step();
        }
        let made = seen.borrow()[0];
        while now() < made + again {
            settle();
        }
        while !sim.step() {}
        drop(sim);
        let seen = seen.into_inner();
        let took: Vec<u64> = seen.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(took, [came, 2], "polled again after {again} steps");
    }
}

/// A clock of another period and phase, beside the default one.
struct Slow;
impl Clock for Slow {
    const NAME: &'static str = "slow";
    const PERIOD: u64 = 6;
    const PHASE: u64 = 1;
}

/// The clocks are those of the process, and from the edge it is at.
#[test]
fn the_clocks_are_those_of_the_process() {
    let took = to_the_end(async {
        Slow::rising().await;
        let start = now();
        let _ = mul::<3>(u(2), u(3)).await;
        let rose = now();
        Slow::falling().await;
        let fell = now();
        let _ = mul::<2>(u(2), u(3)).await;
        [rose - start, fell - rose, now() - fell]
    });
    assert_eq!(took, [18, 3, 12]);
}

/// Made in one clock's process and awaited in another's: a message, and not
/// a number of clocks that is wrong for one of them.
#[test]
#[should_panic(expected = "awaited in another clock")]
fn a_value_stays_in_its_clock() {
    let kept: RefCell<Option<Later<U<64>>>> = RefCell::new(None);
    let mut makes = Running::new(async {
        DefaultClock::rising().await;
        kept.replace(Some(mul::<3>(u(2), u(3))));
    });
    makes.cycle();
    to_the_end(async {
        Slow::rising().await;
        let p = kept.take().expect("made");
        p.await
    });
}

/// Called where no edge has been crossed, there is no clock to count in.
#[test]
#[should_panic(expected = "starts at an edge of a clock")]
fn an_operation_starts_at_an_edge() {
    to_the_end(async { mul::<3>(u(2), u(3)).await });
}

/// Awaited in a process that has crossed no edge, there is no telling whether
/// it is of the right clock.
#[test]
#[should_panic(expected = "crossed no edge of a clock yet")]
fn a_value_is_awaited_in_a_clock() {
    to_the_end(async {
        DefaultClock::rising().await;
        let p = mul::<3>(u(2), u(3));
        let other = async {
            let _ = p.await;
        };
        join2(other, async {}).await;
    });
}

/// A clock whose every edge is one of the default clock's as well.
struct Third;
impl Clock for Third {
    const NAME: &'static str = "third";
    const PERIOD: u64 = 6;
}

/// Two processes, whose clocks have edges in common, each start an operation
/// right after they awaited one: each counts in its own clock, whichever is
/// polled first.
#[test]
fn an_operation_right_after_another_counts_in_its_own_clock() {
    async fn two<C: Clock>(came: &RefCell<Vec<u64>>) {
        C::rising().await;
        came.borrow_mut().push(now());
        let _ = mul::<3>(u(2), u(3)).await;
        came.borrow_mut().push(now());
        let _ = mul::<2>(u(2), u(3)).await;
        came.borrow_mut().push(now());
    }
    let gaps = |v: &RefCell<Vec<u64>>| -> Vec<u64> {
        v.borrow().windows(2).map(|w| w[1] - w[0]).collect()
    };
    for default_first in [true, false] {
        let (fast, slow) = (RefCell::default(), RefCell::default());
        let mut sim: Running<Pin<Box<dyn Future<Output = ()> + '_>>> =
            Running::new(if default_first {
                Box::pin(join2(two::<DefaultClock>(&fast), two::<Third>(&slow)))
            } else {
                Box::pin(join2(two::<Third>(&slow), two::<DefaultClock>(&fast)))
            });
        while !sim.step() {}
        drop(sim);
        assert_eq!(gaps(&fast), [6, 4], "default first: {default_first}");
        assert_eq!(gaps(&slow), [18, 12], "default first: {default_first}");
    }
}

/// One process polls a value, then a process of another clock, then a second
/// value that is due at the same edge. It has crossed that edge with the
/// first, so the second crosses nothing; what it starts then still counts in
/// its own clock, and not in that of the process polled between.
struct Between<'a> {
    first: Option<Later<U<64>>>,
    other: Pin<Box<dyn Future<Output = ()> + 'a>>,
    second: Later<U<64>>,
}
impl Future for Between<'_> {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if let Some(p) = self.first.as_mut() {
            if Pin::new(p).poll(cx).is_ready() {
                self.first = None;
            }
        }
        let _ = self.other.as_mut().poll(cx);
        Pin::new(&mut self.second).poll(cx).map(|_| ())
    }
}

#[test]
fn a_process_polled_between_does_not_lend_its_clock() {
    let took = to_the_end(async {
        DefaultClock::rising().await;
        // So that the values are due at an edge of both clocks.
        while !Third::rising_at(now()) {
            tick().await;
        }
        let third = async {
            loop {
                Third::rising().await;
            }
        };
        let first = Some(mul::<3>(u(2), u(3)));
        let second = mul::<3>(u(2), u(3));
        // The join gives the other its own process.
        let other = Box::pin(join2(third, async {}));
        Between {
            first,
            other,
            second,
        }
        .await;
        let start = now();
        let _ = mul::<2>(u(2), u(3)).await;
        now() - start
    });
    assert_eq!(took, 4);
}

/// Two values awaited by one process at once, neither in a process of its
/// own, and the clocks after which each comes.
struct Both {
    values: [Option<Later<U<64>>>; 2],
    came: [u64; 2],
}
impl Future for Both {
    type Output = [u64; 2];
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<[u64; 2]> {
        for i in 0..2 {
            let done = self.values[i]
                .as_mut()
                .is_some_and(|p| Pin::new(p).poll(cx).is_ready());
            if done {
                self.values[i] = None;
                self.came[i] = now();
            }
        }
        if self.values.iter().any(Option::is_some) {
            return Poll::Pending;
        }
        Poll::Ready(self.came)
    }
}

type Makes = fn() -> Later<U<64>>;

/// Under one process, the edge one value crosses is not lost for the other.
#[test]
fn two_values_of_one_process_both_come_in_time() {
    fn came(p: Makes, q: Makes) -> [u64; 2] {
        to_the_end(async move {
            DefaultClock::rising().await;
            let start = now();
            let values = [Some(p()), Some(q())];
            let came = [0; 2];
            Both { values, came }.await.map(|t| (t - start) / 2)
        })
    }
    let two: Makes = || mul::<2>(u(2), u(3));
    let three: Makes = || mul::<3>(u(2), u(3));
    assert_eq!(came(three, three), [3, 3]);
    assert_eq!(came(two, three), [2, 3]);
    assert_eq!(came(three, two), [3, 2]);
    assert_eq!(came(two, two), [2, 2]);
}

/// Calls in flight under `drive`, one more at every clock, whose values fall
/// due at the same edge for one pair and at different ones for the next, and
/// which each wait a clock after that. No call takes a clock of another.
#[test]
fn calls_in_flight_keep_their_own_clocks() {
    async fn call(x: U<32>) -> U<64> {
        let v = if x.bit(0).to_bool() {
            mul::<2>(x, u(1)).await
        } else {
            mul::<3>(x, u(1)).await
        };
        tick().await;
        v
    }
    // By itself a call takes its operation's clocks and one more.
    assert_eq!(clocks(call(u(1))), (3, 1));
    assert_eq!(clocks(call(u(2))), (4, 2));
    let (tx, inp) = chan::<U<32>, DefaultClock>();
    let (out, rx) = chan::<U<64>, DefaultClock>();
    let mut sim = Running::new(drive(call, inp, out));
    let mut came = Vec::new();
    let mut n = 1;
    for t in 0..60u64 {
        if let Some(v) = rx.recv() {
            came.push((t, v.raw() as u64));
        }
        if tx.ready().to_bool() {
            tx.send(u(n));
            n += 1;
        }
        sim.cycle();
    }
    // Call `n` starts at clock `n` and is done three or four later; the
    // results leave in order, one in a clock.
    let mut free = 0;
    let want: Vec<(u64, u64)> = (1..=came.len() as u64)
        .map(|n| {
            free = free.max(n + if n % 2 == 1 { 3 } else { 4 });
            free += 1;
            (free - 1, n)
        })
        .collect();
    assert!(came.len() > 40, "{}", came.len());
    let from = came[0].0 - want[0].0;
    let want: Vec<_> = want.iter().map(|(t, v)| (t + from, *v)).collect();
    assert_eq!(came, want);
}
