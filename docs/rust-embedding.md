<!-- SPDX-License-Identifier: Apache-2.0 -->
# Embedding TxHDL in Rust

Status: design, September 11, 2026.
Author: automated coding assistant, with human supervision.

Every claim in this document about what Rust does was compiled.
The probes are in `//experiments/rust_embedding`, one per question, and
section 7 states what each one answered.
Where a probe failed, that failure is the answer and the probe is kept,
tagged `manual` so it stays out of `//...`.

The proposal is to stop defining a language and start defining a library.
TxHDL source becomes Rust source, `rustc` does the parsing, and every
construct Rust already provides is deleted rather than specified.


## 1. The rule

> Delete every construct Rust already provides.
> Rename every construct whose name collides with a Rust concept.
> What remains is the library.

The measure of success is how little remains.

`module` becomes `unit`, so that `mod` keeps its Rust meaning and nothing
has two meanings.


## 2. The vocabulary

Four of the library's modules hold everything the language still needs;
the others (the netlist, foreign modules, formal checks, address and
register maps) are what the library does with a design.

```rust
crate::types::Transaction   // data that moves between units
crate::types::Tag           // a synchronisation domain and its policy

crate::comp::Unit           // a unit (`Module` until 924ba2f)
crate::comp::Bus            // a bundle of channels
crate::comp::Chan           // one channel, its ends Tx and Rx
crate::comp::Signal         // one wire, its ends Out and In
crate::comp::Clock          // a clock domain, as a type

crate::pipeline::*          // operators that may take a cycle
crate::funcs::*             // operators that cannot

interface!                  // a link's members, a struct per role
config!                     // a build, as one item
```

Everything below is a plain Rust struct, trait or function.

| Was | Is now |
|---|---|
| `transaction T { .. }` | `struct T { .. }` plus `#[derive(Transaction)]` |
| `module M { .. }` | `struct M { .. }`, a unit, plus `impl Unit for M` |
| `bus B { .. }` | `struct B { .. }` plus `#[derive(Bus)]` |
| `interface I { .. }` | `interface!`, its members declared once |
| `modport R { .. }` | `struct R`, which `interface!` writes |
| `channel c: T` | a field of type `Chan<T>` |
| `port p` | an end the unit's `run` takes |
| `flow f(..)` | `fn f(..)` |
| `seq s { .. }` | `async fn` |
| `pipeline`, `stage`, `pipe` | `async fn` and `.await` (section 4) |
| `tag T` | `struct T` plus `impl Tag for T`, used as a type parameter |
| `config`, `bind` | a `type` alias (section 5) |
| `domain D` | a type parameter |
| `assert`, `assume`, `cover` | Rust's own macros (section 6) |

Seventeen constructs deleted. What is left is a library, not a keyword
list.


## 3. `fn` and `async fn` replace `flow` and `seq`

This is the part of the embedding that pays for itself.

The merged specification spends a section on the rule that a `flow` is
timeless and a `seq` counts cycles, and states that a cycle count inside a
`flow` is a compile error.

In Rust that rule needs no enforcement, because it cannot be broken.
A cycle count is spelled `.await`.
A plain `fn` is not `async`, so it has no `.await`, so it cannot state a
cycle count.
`rustc` rejects it already.

Two constructs deleted, and a semantic rule turned into a fact about the
type system.


## 4. A pipeline is an async fn

A pipeline and a sequence are one construct driven two ways.
A sequence runs one invocation to completion before starting the next.
A pipeline starts a new invocation every cycle, so several are in flight,
each at a different point in the body.
That difference belongs at the call site.

```rust
use crate::pipeline::{add, mul};

async fn mac(a: U<32>, b: U<32>, prev: U<64>) -> U<64> {
    let p = mul(a, b).await;   // the multiplier's latency
    add(prev, p).await         // and the adder's
}
```

Three constructs go, and one of them takes a compiler pass with it.

`pipe` declared a value that crosses a stage boundary so live range
analysis would hold it.
In an async fn a local live across an `.await` is held in the generated
state machine, because that is what async functions do.
`p` above crosses the await and needs no declaration.

Three things this does not settle:

* **Named stages are gone.** Boundaries are awaits, not named blocks.
* **The initiation interval moves to the call site.** From a keyword to an
  argument. A fair trade, not a free one.
* **Resource sharing needs proving.** A real pipeline shares one multiplier
  across every item in flight. Concurrent invocations are the same code at
  the same await index, so the lowering can share them, but that is a claim
  about the compiler rather than about Rust.

Stalling is the one that improves: it was a statement, and it is now an
await that has not completed.


## 5. A config is a struct

A config gathers every choice a build makes: which implementation fills
each socket, what each generic parameter is, and what the physical numbers
are.
A trait with associated types and associated constants holds all three, and
a struct implements it, which is the same shape as `Transaction`, `Bus` and
`Tag`.

```rust
pub trait Config {
    type Mac: MacOp;          // a socket
    type Clock: Tag;          // a domain
    const TAPS: usize;        // a generic parameter
    const CLK_HZ: u64;        // a physical number
}

pub struct Fpga;
impl Config for Fpga {
    type Mac = DspSliceMac;
    type Clock = Elastic;
    const TAPS: usize = 16;
    const CLK_HZ: u64 = 100_000_000;
}
```

The design is generic over the whole config rather than over one parameter
per choice, so adding a knob does not change every unit's signature.

The part worth noticing is what happens to the path.
`bind top.filter.mac => DspSliceMac` names a route through the instance
hierarchy, and that route goes stale whenever the hierarchy is rearranged.
A nested unit is generic over the same config, so the choice reaches it
with nobody naming a path:

```rust
pub struct Filter<C: Config> { pub mac: C::Mac, pub acc: u64 }
pub struct Top<C: Config>    { pub filter: Filter<C> }

pub type FpgaBuild = Top<Fpga>;
pub type AsicBuild = Top<Asic>;
```

Rearranging the hierarchy cannot invalidate a binding, because there is no
binding to invalidate.

`config`, `bind` and `domain` all disappear and what they expressed
survives. Probe 6 compiles it, including
`const TAP_BUFFER: [u64; FPGA_TAPS]`, which is a context that accepts
nothing but a true compile-time constant.

## 6. Non-synthesisable code is allowed

`assert!`, `println!` and the rest stay in the source.
They are Rust, so they cost the language nothing.
In the loop of a lowered unit the macros that print, assert or panic are passed over by name, and any other macro that does not lower is refused, `todo!` too.

Synthesis skips them.
The rule that makes this safe is that a construct which is skipped may not
change the hardware: it may read state, and it may not drive anything.
An `assert!` that observes a signal is fine.
A skipped block that assigns to a signal would make the synthesised design
differ from the simulated one, and has to be an error rather than a
silent omission.

This deletes `assert`, `assume`, `cover` and `property` as language
constructs, and it also settles a question the merged specification had to
argue about at length. Section 3 of `unification-analysis.md` resolved
whether verification belongs in the language. Embedded in Rust the question
does not arise: Rust's constructs are already there.


## 7. What the probes established

Run them with `bazel build //experiments/rust_embedding/...`.
Those expected to fail are tagged `manual`.

| Probe | Question | Answer |
|---|---|---|
| `probe_widths` | Does `U<{A + B}>` compile on stable? | **No.** `error: generic parameters may not be used in const operations`, on Rust 1.90.0 |
| `probe_widths_nightly` | Does it compile on nightly? | **Yes**, with `#![feature(generic_const_exprs)]`, and `mul(a, b)` resolves to `U<64>` at the call site |
| `probe_design` | Is `async fn` in a trait usable on stable? | **Yes**, with an `async_fn_in_trait` warning: auto trait bounds such as `Send` cannot be stated |
| `probe_design` | Can inputs and outputs be type parameters? | **Yes.** One struct implements `Module` twice with different shapes |
| `probe_design` | Interface as struct, modport as trait? | **Yes**, including a unit generic over the role rather than the bus |
| `probe_comp` | Do `Bus`, `Port`, `Signal`, `Chan` hold together? | **Yes**, and construction compiles |
| `probe_comp` | Is a `Tag` type parameter workable? | **Yes**, with the policy as associated constants readable in the body |
| `probe_attr_block` | Is `#[tag(..)]` on a block stable? | **No.** `error[E0658]: attributes on expressions are experimental` |
| `probe_processes` | Can `run` join two processes? | **Yes**, with processes taking `&self` and registers as cells |
| `probe_processes_mut` | Can they take `&mut self`? | **No.** `error[E0499]: cannot borrow *self as mutable more than once at a time` |
| `probe_config` | Is a config a struct with associated types and constants? | **Yes**, and its constants work in an array length, so they are genuinely compile-time |
| `probe_infer` | May a const width be left to inference, as `_`? | **Yes**, since Rust 1.89, where the context fixes it: an annotated destination, a typed use, the other operand, the return type |
| `probe_infer_bad` | A width nothing fixes, a slice compared with a number? | **No.** `error[E0284]: type annotations needed`; the lowering, which sees no types, asks for every width it needs |
| `probe_infer_lower` | A width Rust would infer, under `#[lower]`? | **Refused:** `` `slice::<..>` needs its width written: the lowering sees no types``; `concat`'s low operand is the one width it does not need |
| `probe_infer_zext` | An extension with its width left to inference, `x.zext()`, under `#[lower]`? | **Refused:** `` `zext` needs its width written, as `zext::<8>()` ``; without it the netlist would size what is extended by where it goes, and keep a carry the Rust run cuts |
| `probe_local_bound` | May the upper bound of a `for` that waits read a local, `0..n as usize`? | **Refused:** ``the upper bound of a `for` that waits reads the `let` `n` ``: the counter's width is evaluated where the local does not exist (issue 2158). A bound that reads the register, `self.n.get().raw() as usize`, lowers |
| `probe_send_twice` | May two arms of an `if` each `send` on one channel? | **No:** ``one `send` per channel under `if` ``. Choose the value with a `let mut` in the arms, and send it once |
| `probe_let_self_wait` | May `let a = a + 1` after a wait read the `a` from before it? | **Refused:** `` `a` is bound before an earlier wait, and a `let` is a wire that does not hold: a value that crosses a wait is kept in a register`` |
| `probe_mut_wait_if` | May an `if` with a wait inside assign to a `let mut` from before it? | **Not yet:** ``a `let mut` from before an `if` with a wait inside, and is assigned or bound again`` (issue 2174). Choose the value before the `if` |
| `probe_for_output` | May an unrolled `for` drive outputs in a body of several waits? | **Not yet:** ``an output or a `send` in an unrolled `for` of a body with several waits`` (issue 2175) |
| `probe_for_send` | And may it `send` there? | **Not yet:** the same message (issue 2175) |
| `probe_let_mut_self_wait` | May `let mut a = a + 1` after a wait read the `a` from before it? | **Refused**, as `probe_let_self_wait` is |
| `probe_cond_old_let` | May the condition of an `if` that waits read a `let` from before an earlier wait? | **Refused:** `` `a` is bound before an earlier wait, and a `let` is a wire that does not hold: a value that crosses a wait is kept in a register`` |
| `probe_until_old_let` | And may the condition of a wait, `until(.., \|\| a == 3)`? | **Refused:** the same message |
| `probe_child_beside_loop` | May a unit join a child's `run` with a loop of its own? | **Refused:** `` `self.kid.run(..)` stands beside a loop: a unit joins children or has loops of its own, not both. Put the loop in a unit of its own and join the two`` (issue 2197). Before, the netlist left the child out |
| `probe_set_before_loop` | May a register be set before the loop? | **Refused:** ``stands outside of the loops of `run`, and no hardware does it: a register's first value is its `Reg::new(..)`, and what happens once goes after a first wait inside the loop`` |
| `probe_let_before_loop` | May a `let` that does not name `self` stand there? | **Refused:** the same message |
| `probe_after_loop` | And a statement after a loop with a `break`? | **Refused:** `` `self.r.set(U::from(5u8))` stands after a loop, and a loop of a netlist does not end, so it would be lost: put it inside the loop`` |
| `probe_loop_in_if` | May the loop stand in an `if`? | **Refused:** the `if` ``stands outside of the loops of `run`, and no hardware does it``. Before, the netlist had the loop whether or not the `if` held (issue 2197) |
| `probe_loop_in_unsafe` | In an `unsafe` block? | **Refused:** the same message |
| `probe_loop_in_block` | In a block of its own, after a `set`? | **Refused:** the same message |
| `probe_loop_in_async` | In an `async` block that nothing awaits? | **Refused:** the same message |
| `probe_loop_cfg` | May a loop have a `#[cfg(..)]`? | **Refused:** the same message. The attributes of a lint, `#[allow(..)]` and its like, are taken |
| `probe_join_no_await` | May a join of loops go without its `.await`? | **Refused:** ``has no `.await`, so the Rust run would not run it`` |
| `probe_join_no_block` | May an argument of a join be something else than an `async` block? | **Refused:** ``stands beside a loop in a join, and is no `async` block with a loop of its own`` |
| `probe_join_macro_nothing` | Does `join!()` join nothing? | **Refused:** `` `join!` joins nothing: give it one process or more`` (issue 2236) |
| `probe_join_macro_no_await` | May a `join!` of loops go without its `.await`? | **Refused:** ``has no `.await`, so the Rust run would not run it`` |
| `probe_join_macro_kids` | And a `join!` of children? | **Refused:** the same message |
| `probe_join_macro_beside` | May something else than a child stand beside one, `join2(self.a.run(d, q), join!(count()))`? | **Refused:** `` `count()` stands in a join of children and is none: the netlist would not have it`` |
| `probe_join_macro_block` | May a `join!` of children stand in a block? | **Refused:** `` `join!` stands inside something else: in a unit of units it is a statement of `run` ``, or an argument of another join. Its `.await` would not be looked for |
| `probe_join_macro_child` | May a child's `run` stand beside a loop in a `join!`? | **Refused:** `` `self.kid.run(..)` stands beside a loop``, as with `join2` |
| `probe_join_macro_method` | May a method that is a process in the Rust run stand there? | **Refused:** ``stands beside a loop in a join, and is no `async` block with a loop of its own`` |
| `probe_join_macro_in_loop` | May a `join!` stand in the body of a loop? | **Refused:** `` `join!` stands in a loop, and a loop is one process of the netlist``. It would be left out of the netlist |
| `probe_dropped_check_in_fn`, `probe_dropped_check_in_closure` | May a `check!` stand in a function under `#[lower]`, or in a closure's body? | **Refused:** `` `check!(..)` in the body of `next` would not be in the netlist``. Before, the Rust run held it and the netlist did not have it (issue 2342) |
| `probe_dropped_check_elsewhere` | And in a lowered function that comes from another module? | **Refused:** the function has no lowering, so `error[E0599]`, ``no function or associated item named `lowered` found for struct `next` ``. It does not name the `check!` |
| `probe_dropped_check_in_block` | Or in a block that yields a value, `let y = { check!(..); x + 1 }`? | **Refused:** ``a block that yields a value in a lowered body is one expression`` |
| `probe_dropped_let_mut`, `probe_dropped_let_typed` | May a `let` in a lowered function be `mut`, or state its type? | **Refused:** ``a `let` in a function or a closure that is lowered is `let name = value` `` (issue 2342) |
| `probe_kids_join2_no_await`, `probe_kids_no_await` | May a `join2` of children, or one child, go without its `.await`? | **Refused:** ``has no `.await`, so the Rust run would not run it``. Before, the netlist had the children (issues 2238 and 2339) |
| `probe_kids_join2_method`, `probe_kids_join2_block`, `probe_kids_join2_array` | May something else than a child stand beside one in a `join2`? | **Refused:** ``stands in a join of children and is none``, as in a `join!` (issue 2238) |
| `probe_kids_in_block` | May a child stand in a block with something else? | **Refused:** ``has a child in it and is no join of children`` |
| `probe_kids_in_a_row` | May two children be awaited one after the other? | **Refused:** ``stands behind the children, which never end``. Before, the netlist had both at once |
| `probe_kids_wait_before`, `probe_kids_array_alone` | May a statement with no child that the lowering reads stand in a unit of units? | **Refused:** ``a unit of units' `run` is lets of `chan()` `` and so on, and a join of the children's `run` |
| `probe_wide` | Is a `U<200>`, wider than the `u128` it is kept in, refused? | **Yes**: `error[E0080]: evaluation panicked: a U<N> is at most 128 bits wide`, where such a value is made, or a struct holding one is laid out |
| `probe_macro_in_macro` | Does `#[lower]` written by a macro's output expand, and does a port's field, `p.tag`, lower? | **Yes** to both: the unit lowers, and the field is the slice of the port's data the value's layout gives it |
| `probe_lost_macro_set` | May a macro of the user's own, which writes `q.set(..)`, stand in the loop of `run`? | **Refused:** ``cannot lower `drive!(q,d)`: the lowering does not see what `drive!` writes``. Before, the netlist did not have it, with no message (issue 2353). `println!`, `assert!` and their like are passed over still |
| `probe_lost_macro_fn` | And one that writes a function, whose name is a lowered one's further out? | **Refused:** the same message. Before, the netlist had the one further out |
| `probe_lost_macro_pipeline` | And in a function under `#[pipeline]`? | **Refused:** the same message |
| `probe_reserved_field` | Is a field named for a target's reserved word, a register called `next`, refused? | **Yes**, at the field: ``error: field `next` is a reserved word of VHDL: the netlist names it as written and would not analyse, so rename it (see issue 77)`` |
| `probe_reserved_let` | Are a port called `out` and a computed `let inside` refused? | **Yes**, each where it is named: ``port `out` is a reserved word of VHDL`` and ``the `let` `inside` is a reserved word of Verilog`` |
| `probe_shadow` | Does a computed `let` with a register's name lower? | **Yes**, since issue 171: the wire takes `pend_w`, chosen by a constant because `#[lower]` does not see the struct, and the netlist says ``// `let pend` is the wire pend_w.`` It was refused before that, with the check's own message |
| `probe_tuple_let` | Is a tuple `let` in a lowered function whose value is not a tuple refused? | **Yes**, where the helper is called: ``the tuple `let` of `pair` binds 2 names to something that is not a tuple of 2 values: a helper's `let` is a substitution, so write one `let` per name (issue 159)`` |
| `probe_shadow_generic` | Is the answer the same in a generic unit? | **Yes.** The constant is evaluated for every type the unit is lowered at, so a generic unit nobody lowers needs no instantiation to be right; while the collision was refused rather than renamed, that was the gap |
| `probe_lit_signal` | Is an expression the lowering does not read, `U::<8>::new(n)`, which names a wire, refused? | **Yes**, at the statement: ``error: cannot lower `U::<8>::new(n)`: it names `n`, which is a signal of the unit, so the expression cannot be a constant``; before issue 128 it became a constant and `rustc` reported `n` as missing at the attribute |
| `probe_attr_order` | May another attribute, or a doc comment, stand between `#[lower]` and the `fn`? | **Yes**, since issue 234. The lowering finds its functions by a scan of the file, which insisted on the marker standing last; the call was refused with ``function `plus_one` is not lowered`` |

Three of these change the design.

**The numeric library needs nightly**, or every width is declared by hand.
This is the largest single constraint in the proposal, and it is now
measured rather than guessed. The choice is `generic_const_exprs` on
nightly, or a `mul_32x32`-shaped function per width pair, which probe 1
shows compiles on stable.

**A tag cannot be an attribute on a block**, so it is a type parameter
instead. That was going to be the design anyway, and the probe turned a
guess into a reason.

**A unit's parallel processes cannot take `&mut self`.**
Hardware processes share state, and Rust permits one mutable borrow at a
time, so the two facts collide directly.
The repair is that a register is a `Cell` and a process takes `&self`.
`run` still takes `&mut self`; the processes it starts do not.
The repair also describes a register better than the version that failed:
a register is a thing several processes reach.


## 8. What Rust still cannot do

One wall is left, and it is the real one.

**Control flow on a signal.** A signal is a node in a graph, so it has no
value while the Rust program runs.

```rust
if cond { a } else { b }        // cond must be a bool. A signal is not.
```

`if` and `match` take a `bool` and a pattern and cannot be overloaded.
The ways out are `mux(cond, a, b)`, or a macro, or a proc macro that reads
the source and reinterprets `if` structurally.

**Bit slicing** is a smaller version of the same thing. `w[0..8]` cannot
work, because `Index` returns a reference to something that exists and a
slice of a signal is a new node. It becomes `w.slice::<0, 8>()`.


## 9. What it costs elsewhere

**Structural typing on data changes shape.**
The merged specification made transaction compatibility structural: two
transactions with matching fields are compatible whatever they are called.
Rust is nominal. A derive can recover it through an associated layout type,
but positionally, so the rule becomes "the same field types in the same
order" rather than "the same fields". That is a real change to a decision
already made, and it is not yet probed.

**`concat!` is taken** by `std`. The bit concatenation macro needs another
name.

**Thesis 2 is inverted.**
`filmil/theses.md` names embedding in an existing language as one direction
and then takes the other, on the grounds that a full toolchain is now
affordable. This proposal takes the direction the thesis declined. The
thesis is the rationale section of the merged specification, so it should be
rewritten rather than quietly contradicted.

The argument survives the change of direction, though. A toolchain is still
being built. It buys a `syn` front end rather than a lexer and a parser, and
the type system, the module system, the generics and the tooling come free.


## 10. The decision that governs the rest

Two ways to turn this Rust into hardware, and they are not compatible.

**Runtime elaboration.** The program runs, builds a netlist through side
effects, and emits Verilog. Full Rust is available for generating hardware
and no proc macros are needed. `if` on a signal stays impossible, so
section 8 stands.

**Proc macro elaboration.** `#[unit]` parses the item's source and emits
hardware from it. `if` and `match` on signals can be reinterpreted
structurally, which removes section 8, and errors arrive at compile time.
The cost is that the code looks like Rust and does not mean Rust.

The recommendation is **proc macro elaboration**, because section 8 is the
largest remaining cost of embedding and this is the only approach that
removes it.


## 11. Open questions

1. **Nightly or hand-declared widths.** Section 7. This one blocks the
   numeric library and nothing else can be designed around it.
2. **Does the layout derive give usable errors** when two transactions are
   not compatible? Not yet probed.
3. **Does `mux` read acceptably** in a page of real logic, or does
   section 8 force the proc macro? Write one page both ways.
4. **Is `Module` the right name for the trait**, given the item is called a
   unit? `crate::comp::Unit` would match the noun. The instruction said
   `Module`, and it is recorded here as asked.
