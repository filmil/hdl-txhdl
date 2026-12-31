# FireSim in TxHDL

FireSim simulates a RISC-V system on an FPGA: the design runs as hardware, at speed, while a host steps it and reads it through drivers.
Its flow used to need sbt, conda and a Vivado project on the host.
It now builds with Bazel, from source, as a toolchain of its own that TxHDL uses as a consumer (#1927).
This page says what that toolchain is, what TxHDL takes of it today, and what comes next.

## The toolchain

The toolchain is published apart from TxHDL:

* [filmil/bazel_rules_firesim](https://github.com/filmil/bazel_rules_firesim) v0.1.0, the rules;
* [filmil/bazel_firesim_goldengate](https://github.com/filmil/bazel_firesim_goldengate) 1.22.0, FireSim's Golden Gate compiler, built in a repository of its own;
* 22 modules in the [filmil registry](https://github.com/filmil/bazel-registry), most of them overlays on the upstream commits Chipyard 1.15.0 pins.

It targets FireSim 1.22.0, and has four rules:

| Rule | What it makes |
|---|---|
| `firesim_elaborate` | The target design, as legacy SFC FIRRTL, from Chipyard's generator |
| `firesim_goldengate` | Golden Gate's output: `FireSim-generated.sv`, the driver header and the constraints |
| `firesim_driver` | The host driver for one design and platform |
| `firesim_bitstream` | The bitstream, by the board project's own build script under rules_vivado |

Golden Gate is a separate Scala world from the target, Chisel 3.6.1 against the target's Chisel 6.7.0.
rules_scala takes its Scala version from the root module alone, so Golden Gate is built in its own repository and used as a prebuilt tool.

The one platform is FireSim's RHS Research Nitefury II (`xc7a200tfbg484-2`), on Vivado 2025.2.
FireSim's own flow for it is pinned to Vivado 2022.1; the change 2025.2 needs, XDMA 4.1 to 4.2, is a patch in `firesim_platform_nitefury`.
FireSim's `nitefury_firesim_rocket_singlecore_no_nic` recipe goes from Chisel to a bitstream that meets timing.
On one build machine (eph4, eight cores), from a warm cache, elaboration and Golden Gate take about 1.5 minutes, and the bitstream about 30 minutes, at a worst negative slack of +0.318 ns and 69% of the part's LUTs.
An opt-in shell built on rules_vivado's own rules, `firesim_nitefury_shell`, makes the same shell without a block design, so its cores and synthesis are cached apart.

The toolchain's README says how a consumer sets it up: the registry lines for `.bazelrc`, and what only the root module can state in `MODULE.bazel`, namely Scala 2.13.16, the C++ toolchain, Vivado and a lock file for the Maven set.

## What TxHDL takes of it today

Only Golden Gate, through one test (PR 1929):

* `MODULE.bazel` depends on the module `firesim_goldengate` 1.22.0, which holds Golden Gate prebuilt; the rule of the same name in rules_firesim runs it from there.
* `//firesim:goldengate_test` runs that prebuilt binary, `@firesim_goldengate//:goldengate`, directly and not through the rule, on FireSim's GCD example for the Nitefury II platform.
  The example is checked in under `firesim/testdata/`, GCD elaborated by FireSim 1.22.0's examples generator, about 22 KB of FIRRTL and annotations.
  The test checks that the Verilog and the driver header come out, with the simulator's top module, `FPGATop`, and GCD's own logic in the Verilog, and the register blocks of GCD's two bridges, peek-poke and the clock, in the header.

`//firesim/ax7a200b` is FireSim's GCD example on the AX7A200B with Ethernet as the host link instead of PCIe (#1931, milestone 1).
It takes FireSim's driver sources and example drivers from the module `firesim_target` 1.22.0.bcr.1.
On the board, `HostBridge` (`//lib/parts`, `remote::host`) takes register reads and writes off the Ethernet port in frames and performs them on the control port of Golden Gate's `FPGATop`, at 50 MHz.
On the host, `gcd_eth_driver` is FireSim's GCD test with a platform file, `simif_ax7a200b_eth.cc`, that sends those frames on a raw socket.
`gcd_eth_pnr` meets timing, with 0.534 ns of setup slack.

It passed on the board on 2026-10-27 at `main` 83a5613b, from srv over the cable; the output is on #1931.
The driver read the simulator's fingerprint, stepped GCD on 64 and 48, read back 16, and printed `[GCD]PASS Test`, 12 cycles in all.
To repeat it, holding the BOARD TOKEN:

1. Program the board with `gcd_eth_prog`, as the comment beside it in `firesim/ax7a200b/BUILD.bazel` says.
2. Build the driver with `bazel build //firesim/ax7a200b:gcd_eth_driver`, copy `bazel-bin/firesim/ax7a200b/gcd_eth_driver` to srv, which works since it needs no library beyond libc, and let it open a raw socket: `sudo setcap cap_net_raw+ep gcd_eth_driver`.
3. Run it on the port cabled to the board, with nothing else sending there: `timeout 120 ./gcd_eth_driver +iface=fpga-a200t-eth0`.

It passes when it exits 0 and prints `PASS Test`.
`no answer to a read at 0x0` means no frame came back: the bitstream isn't loaded, or the interface is wrong.

A TxHDL design runs under FireSim as a Verilog black box in the place of GCD's design (#2229).
The clock bridge, the peek-poke bridge, the board's top and the driver stay as they are, and Golden Gate gates the box's clock.
`//firesim/ax7a200b/counter` has a counter in the box, in simulation and on the board.
`//firesim/ax7a200b/vreteno` has Vreteno in it, with a program in its memories, in simulation, and `//firesim/ax7a200b:vreteno_eth_pnr` builds its bitstream.
Golden Gate doesn't see what is in the box, so both use one simulator, made once, as both boxes have GCD's ports.
A design with other ports needs a circuit of its own, and Golden Gate again.
For each, the design's own Rust run writes the script that the host follows, in steps of one cycle and more, with what it must see after each.
Vreteno's holds a reset for two cycles at least (#2281), and is for one program, `hello`.
The script and the bitstream have to hold the same build of that program.
So `//firesim/ax7a200b:vreteno_board` packs both, with the host's program and their hashes, into one archive.
`wrong_script.txt` in it has one wanted value changed: a run with it has to report exactly one wrong value and end with an error, which shows that the host compares.

FireAxe, a part of FireSim, cuts a design in two, so that each half can have a board of its own (#2245).
So far that runs in simulation alone: `bazel test //firesim/ax7a200b/counter:cut_tests` joins the halves of two designs by a model of a cable, and compares every value with the design in one piece.
A few cases are wrong on purpose, with a word lost or the tokens a cycle late, and have to go wrong in the way that was worked out.
FireAxe's words have no number, and it says nothing when one is lost: the halves go on, and a value may then be a cycle old.
FireSim warns of an unstable value and goes on too, so the counter's host program ends the run there.
FireAxe doesn't see into a black box either.
A path through the box from an input to an output within one cycle has to be declared to it, by an annotation.
A path that nobody declared is taken for none, and the halves then give wrong values with no message.
`cut_through_near_test` shows it: a word goes to the box and comes back in the same cycle, the run goes on to its end, and nearly every value is wrong.
What comes back is made of the word of the cycle before: `cut_through_late_near_test` compares the same run with a model that does that, and there every value is right.
In one piece the same two units are right.
So the build refuses to cut a design with such a path, and names the two ports (#2385): `check.rs` asks the netlist of each unit at a cut, and has the one list of the paths that are known.
It also refuses a unit with a channel at its edge, whose `ready` it cannot tell, and a box around a unit that does more than join ports by their names.
The other boxes that are cut out there have no such path: their outputs depend on registers alone.

Milestone 2's streams have their path over frames (#1984).
FireSim's driver moves a CPU-managed stream with `cpu_managed_axi4_read` and `cpu_managed_axi4_write`, on `FPGATop`'s 128-bit AXI4 port.
`StreamBridge` (`//lib/parts`, `remote::stream`) carries those one 16-byte beat per frame, under EtherType 0x88b6, so `EthShare` can split them from `HostBridge`'s frames by type.
`simif_ax7a200b_eth.cc` implements both calls with those frames, and `eth_frame.h` lays out both kinds of frame.
A stream read or write can't be repeated or skipped, so the driver's first stream ask is a no-op, which sets the tag the board keeps.
`ex_stream` in `//docs:examples` shows the frames on a queue.

Milestone 2, FireSim's Rocket design, passed on the board on 2026-10-27 (#1988).
The design is `rocket_nitefury-v0.2.1.tar.gz`, Golden Gate's outputs for `FireSimRocket1GiBDRAMConfig`, prebuilt by bazel_rules_firesim's CI and fetched by sha256 as `@firesim_rocket_nitefury`, so TxHDL needs no Scala.
`rocket_eth_top.v` joins all three of `FPGATop`'s ports:

* the control port and the stream port to `rocket_link`, which splits the frames by EtherType between `HostLink` with `LiteMaster` and `StreamBridge`;
* `mem_0`, the target's DRAM, through an AXI clock converter to `rocket_mig`, `//ddr3`'s MIG with its AXI port at `FPGATop`'s 64-bit data and 16-bit IDs.

`rocket_eth_pnr` meets timing with 0.096 ns of setup slack, in the L2 cache's logic on the simulator's clock, and uses 60% of the LUTs.
The driver, `rocket_eth_driver`, loaded `hello.riscv` into the DDR3 over TSI; the target printed `Hello from Rocket on the AX7A200B, over Ethernet.` on its UART and ended with `*** PASSED ***` after 68,162,012 target cycles.
The bitstream merged with PR 1991, whose host link waits for the simulator's reset, passed the same run again the same evening, after 48,114,362 target cycles.
The count differs from run to run because the target waits in its boot ROM while the driver loads the program over Ethernet, so it measures the host's pace more than the design's.
To repeat it, holding the BOARD TOKEN:

1. Program the board with `rocket_eth_prog`, as the comment beside it says.
2. Build `//firesim/ax7a200b:rocket_eth_driver` and `:hello_riscv`, copy both to srv, and let the driver open a raw socket: `sudo setcap cap_net_raw+ep rocket_eth_driver`.
   The driver is one file: it links Spike statically, through `riscv_isa_sim` `0.0.0-chipyard.1.15.0.bcr.1` (#2001).
   The board runs of #1988 predate that and needed Spike's shared libraries beside a driver linked with an absolute `-rpath`, since a binary given `cap_net_raw` ignores `LD_LIBRARY_PATH`.
3. Run `./rocket_eth_driver +permissive +iface=fpga-a200t-eth0 +permissive-off hello.riscv`.
   The driver's own plusargs go inside the `+permissive` block; outside it, fesvr takes the first one for the program.
   `+device` defaults to 5, the device number of `rocket_link_v`, which the top is built from.
   Two boards on one switch need two numbers, or each performs the asks for the other (#2376).
   `rocket_link_6_v` and, for the other tops, `hostlink_6_v` are the same links with the number 6.
   The driver sends to `02:00:00:00:00:` and the number, the address that the board answers from, and the board answers to the address that the ask came from.
   A switch learns the board's port from its first answer; until then the reset, which has no answer, and the first ask still go to every machine on it, and the frames after that to the board alone.

FireSim expects a freshly programmed FPGA for each run, so the driver resets the simulator before each one (#2007).
A run that ends leaves its step unfinished: the driver writes `STEP` once, and after it exits the TSI bridge stops the target until a host serves it.
`STEP` is a queue that takes a write only once the step before has finished, so without a reset the fourth run on one programming waited for ever on its `STEP` write, and nothing on the control path answered after it.
The driver's first frame is a reset frame, kind 0x04 on EtherType 0x88b5 with the device number at byte 15, and it gets no answer.
`ResetTap`, in front of `EthShare` in `rocket_link`, passes every frame on and raises `reset` at the end of one; it reads frames as they go, so it sees a reset while `LiteMaster` is stuck.
`rocket_eth_top.v` then starts the MIG's power-on reset again, and the MIG's calibration holds the clock converter, `FPGATop` and the link in reset, as at power-on.
The driver gives its first ask five seconds for an answer while the memory calibrates.

`+eth_log=<file>`, inside the `+permissive` block, logs with its time every register frame sent, so an ask sent again shows twice, every read's word, every stream beat, and why the driver stopped, if it did.
On a board that stops answering, the log's last lines name the access it stopped at.

The board counts the frames that its receiver drops, and the driver says at the end of a run how many were lost while it ran (#2259).
It reads them over the control port, where an address with bit 31 set is the board's own and not the simulator's: `board_regs.rs` has the table.
There are three counts, for want of room, for a bad check and for a frame's size, and a fourth of the times that the PHY's clock was lost since the last reset.
A run that ends because an ask failed does not read them, so the log still ends at the access it stopped at.
The next run prints at its start what the board has dropped since it was loaded, if anything.
Each has 16 bits and wraps, so a run that loses more than 65,535 frames of one kind shows fewer.
A bitstream from before #2259 has no counts, and the driver says so.
`+drop=64` loses some frames on purpose before the run, to see the first count move: 64 of the longest frames in a row, of a kind that nothing on the board takes.
The driver prints how many the board dropped, which depends on the gaps between them, and warns if it was none or if another count moved.
On a bitstream without the counts, `+drop` ends the program.
No board has been seen to take such a burst yet.

When the cable says nothing, LED 4 of the board does (#2258).
It sends the state of the build as a line that a phone can record, eight bytes again and again, on the board's own 200 MHz, so it goes on when every other clock has stopped.
It tells:

* the design, and 16 bits of a hash of the sources and constraints, so a video shows which bitstream ran;
* how far the start got: the board's clock, the PHY's clock, the memory's clock, the memory's calibration, the simulator out of reset, a frame received, an answer sent;
* which access on the control port, the stream port or the memory has waited for longer than a second;
* the first error since the bitstream was loaded, which stays, and the runs since then;
* the frames dropped for want of room and for a bad check, the most between two resets of the receiver, and how often the PHY's clock was lost.

`board_status.rs` has the table of the bytes and of the errors.
A PHY's clock that is lost before the first good frame is counted and is no error, since it may come and go while the link is made.
The simulated clock and the state of the link are not in it yet, and their bits are 0.
The line cannot see that a run has ended: if the simulator leaves an access open at the end of one, the line tells it as an access with no answer, so such an error after a finished run may be only that.
LEDs 1 to 3 show what they did before: the board's clock locked, a byte taken in or the memory calibrated, and an answer sent.
For about two seconds in every twenty all four go dark, light together, go dark again and then light one after the other, since the reader finds the LEDs by that.
To read it, record a video of the four LEDs for a minute as `ledcam/VIDEO.md` says, and then:

```sh
bazel run //ledcam:video -- VIDEO WORKDIR
bazel run //firesim/ax7a200b:status_read -- WORKDIR/out/line3.bin
```

A frame takes about six seconds, and what it tells may be one frame older than that.
One whole frame is enough.
In twenty simulated videos of 89 seconds, with a phone's noise, jitter and lost pictures, the reader read 74 bytes on average and 56, seven frames, in the worst, whatever the other three LEDs showed; so a minute should hold four or five at least.
The dark moment before the pattern costs some of that: without it, and with the other LEDs dark, it was 80 and 64, but with them lit the reader found no pattern at all.
No board has run it yet.

Linux boots on the Rocket design (#2015).
`//firesim/ax7a200b/linux:rocket_linux` is one ELF: OpenSBI 1.6, with Linux 6.18.55 inside it and a BusyBox initramfs inside that.
`//linux`'s scripts build it, as they build Vreteno's Linux, with the same hermetic LLVM, for RV64.
The kernel is `tinyconfig` with `rocket.config` over it, for what the device tree in the design's boot ROM describes: one RV64 hart with Sv39, the CLINT, the PLIC, a SiFive serial port at 0x10020000 and 1 GiB of DRAM.
`/init` shows the machine and powers off, and OpenSBI passes the power-off to the driver through `tohost`.
To repeat it, with the board programmed and the driver set up as above:

```sh
bazel build //firesim/ax7a200b/linux:rocket_linux
# copy bazel-bin/firesim/ax7a200b/linux/rocket_linux.elf beside the driver, then:
./rocket_eth_driver +permissive +iface=fpga-a200t-eth0 +permissive-off rocket_linux.elf
```

It passes when the console shows `txhdl: userspace is up on Rocket`, the driver prints `*** PASSED ***` and exits 0.
On 2026-10-30 the whole run took 4 min 36 s and 288,686,162 target cycles: 4 min 22 s to load the ELF's 3.45 MB, and 13 s from OpenSBI's banner to the power-off.
The load was slow because FireSim writes the memory four bytes per register write, and each write waited for its answer, one round trip on the cable of about 0.3 ms.

Since #2019 the driver keeps register writes in flight, eight at first (the default is now 32, below), and the same boot took 46.0 s, twice in a row on 2026-10-31.
The boot itself is unchanged, 288,686,162 target cycles and about 13 s, so the load takes about 33 s, against 4 min 22 s before.
This works because `LiteMaster` on the board now performs an ask only when its tag follows the last one it performed, and answers any other ask from the last answer it kept:

* an answer says that every ask up to its tag is done;
* each answer also names, in byte 18, the ask it answers;
* an answer to an ask ahead of the one after the last says that one was lost, and the driver sends the window again from the first ask not yet answered, once until more is done;
* an answer to an ask behind it is a late copy of one already answered, and the driver passes over it;
* a write's answer carries the count of failed transactions so far, so a refused write whose own answer was lost still stops the run;
* a read waits for every write before it, and goes alone.

`eth_window.h` holds the driver's side, and `eth_window_test` runs it against a model of the board that loses one frame in ten each way.
`+window=<n>` sets the number of writes in flight, from 1 to 128.
On 2026-10-31 the whole boot took 45.6 s at 8, 38.5 s at 12, 42.7 s at 16, 71.0 s at 32 and 102 s at 64: above about eight, frames were lost, and at 32 the driver sent 5.5 million asks again for about 860,000 writes.

They were lost on the board's receive side (#2026).
srv's USB Ethernet adapter, a Realtek RTL8153, packs the frames waiting for it into one USB transfer, so a window's asks reach the cable back to back, whatever the driver's spacing.
The link reads one byte per 50 MHz cycle, half the cable's rate, and the MAC holds two frames, behind a clock crossing that held 16 bytes.
So a window sent again after a timeout lost all but its first few asks, and each loss set off another.
On srv the counters showed it: in a window-32 boot on 2026-11-01, before the fix, the adapter sent 4.38 million asks and received 3.12 million answers, and every answer reached the driver.
The crossing now holds 2048 bytes, 34 asks of 60 bytes.
That is enough for a window of 128 in steady state, which is what the runs below measured: there the driver sends one ask per answer, and a burst is what the adapter packs into one USB transfer, a few frames at these rates.
A window the driver sends again after a timeout or a lost ask is one burst of the whole window, 7,680 bytes at 128, more than three times what the crossing holds, so a resend that large can still lose asks.
On 2026-11-01 the boot took 46.6 s at 8, 24.8 s at 32, 23.9 s at 64 and 23.5 s at 128, with no ask sent again at any of them, and srv's sent and received counts were equal.
The default window is 32, and the load takes about 12 s.
`hello` and `bench` pass at the same cycles.
A queue of 128 asks in front of `LiteMaster`, which went in with the crossing, made no difference on the board, no ask sent again with it either and the boot no faster, 24.8 s at 32 and 24.2 s at 128, so it came out again (#2032).
On a bitstream from before #2026, a window above eight is slower; give `+window=8` there.
A driver from #2019 on a bitstream whose answers name no ask says so and sends one write at a time, since the older board would perform asks sent again out of order.
`hello` and `bench` pass at the same target cycles, `bench` in 13.9 s against 15.0 s, and the driver of release `firesim-ax7a200b-rocket-v1` still passes on the new bitstream.
The driver takes the board's tag from the answer to its first ask, so it also works on a bitstream that was not reset since an earlier run, as GCD's is.
On such a bitstream the board does not perform the first read: it answers from what it kept, so the word the driver logs for it is the last answer of the earlier run.
A driver from before #2019 on such a bitstream counts on from a random tag, which the board now answers from its last answer, and so stops with `no answer`.

Two things had to match FireSim:

* The console runs at 3686400 baud, the speed the serial port's divisor resets to on the 1 GHz bus, which FireSim's UART bridge decodes.
  At Linux's default of 115200, every byte after the console's handover arrived as a NUL.
* OpenSBI links itself position independent, and FireSim's front end loads such an ELF 0x80000000 higher.
  The DRAM's alias still took the load, but the front end polled `tohost` at 0x1_00042a90.
  That run took 18 min and 36.0 billion target cycles, and ended about two minutes after the kernel's power-off.
  `build.sh payload` marks the ELF an executable, since its segments are at their run addresses already.

Linux also boots with its root file system on FireSim's block-device bridge (#2020).
The prebuilt design already has the device: Chipyard's `BlockDeviceController` in the SoC, `BlockDevBridgeModule` among the bridges, and `blkdev-controller@10015000`, compatible `ucb-bar,blkdev`, in the boot ROM's device tree.
The driver already serves it too, since FireChip's bridge drivers include `blockdev_t`, which reads and writes the file `+blkdev0=` names.
So the change is the target's software only:

* `//firesim/ax7a200b/linux:blk_kernel` is the kernel with `rocket_blk.config` over `rocket.config`, FireSim's `iceblk.c` (`@iceblk_driver`, from `firesim/iceblk-driver`) built in, and no initramfs.
  `build.sh` builds that driver into `drivers/block` from a tree of hard links, so the fetched kernel tree is never written.
  Its command line mounts `/dev/iceblk` read-only as an ext2 root and runs `/init` from it.
* `//firesim/ax7a200b/linux:blk_root` is that root, a 4 MiB ext2 image of BusyBox and `blk_init`, written by `genext2fs` (`//third_party/genext2fs`) with every owner root and every time stamp at the epoch, so it is the same bytes from the same inputs.
Its `-q` also clears the group and other permission bits, so the image holds 0700 and 0600; the kernel and init run as root.
* `//firesim/ax7a200b/linux:rocket_blk_linux` is OpenSBI around that kernel, the ELF the driver loads.

To repeat it, with the board programmed and the driver set up as above:

```sh
bazel build //firesim/ax7a200b/linux:rocket_blk_linux //firesim/ax7a200b/linux:blk_root
# copy rocket_blk_linux.elf and blk_root.ext2 beside the driver; the driver
# opens the image for writing, so make the copy writable, then:
./rocket_eth_driver +permissive +iface=fpga-a200t-eth0 +blkdev0=blk_root.ext2 +permissive-off rocket_blk_linux.elf
```

It passes when the console shows `txhdl: the root is on the block device`, after a line `/init` read from `/etc/txhdl-root` on the image, and the driver prints `*** PASSED ***`.
On 2026-10-31, with #2019's write window at 8 and answers that name their ask, the run took 111.7 s and 244,581,332 target cycles, against 45.6 s for the initramfs boot on the same bitstream and driver.
The kernel it loads is smaller, 2.7 MB with no initramfs inside, so the 66 s are the block device: every block access is a register exchange over the cable.
An earlier run, on a bitstream whose answers did not name their ask, took 132 s, since a late answer read as a loss and the driver resent 4,653,320 asks; with the ask named it resent 6,720.

### Without Vivado

The release [`firesim-ax7a200b-rocket-v1`](https://git.hdlfactory.com/HDL/txhdl/releases/tag/firesim-ax7a200b-rocket-v1) holds, from `main` at 6365564b (#2016):

* `rocket_eth_ax7a200b.bit`, the bitstream of `:rocket_eth_pnr`, with that target's timing and utilization reports;
* `rocket_eth_driver`, the driver of `:rocket_eth_driver` for x86-64 Linux, which needs only glibc's own shared libraries;
* `hello.riscv`, `bench.riscv` and `echo.riscv`, from `:hello_riscv`, `:bench_riscv` and `:echo_riscv`;
* `SHA256SUMS`, and a `README.md` that is also the release's text.

The README says how to run them: program the bitstream with any tool that writes a 7-series `.bit`, such as AMD's Vivado Lab Edition, give the driver `cap_net_raw`, and run it as in step 3 above.
It was checked on the board on 2026-10-30: `hello` and `bench` passed twice each on one programming, `bench` at 639,520,037 target cycles.
`echo` was not run on this build; it passed on the bitstream of 2026-10-28.
A later release is cut by hand the same way: build the five targets above from one commit of `main` with `bazel build`, check them on the board, and attach them with the two reports, `rocket_eth_pnr.timing_summary.pnr.rpt` and `rocket_eth_pnr.utilization.pnr.rpt`, and the checksums.

`rules_firesim` itself is not a dependency yet; it comes in with the first change that uses its rules.
`firesim_target` has already moved `rules_cc`, `dtc` and five more modules to the newer releases they share.

## What comes next

Part (c) of #1927 is a FireSim platform for the AX7A200B, the board TxHDL runs on, reusing `//pcie`'s XDMA endpoint and `//ddr3`'s MIG controller.
As far as is known, the board has what FireSim needs: XDMA over its PCIe edge, Gen2 with two lanes in `//pcie` against the Nitefury II's four, so half the bandwidth, and DDR3 through `//ddr3`.
The published platform and the bitstreams built so far are for the Nitefury II, a different board with the same part, which TxHDL does not have.

A run on hardware needs more than a platform.
FireSim's host driver reaches the FPGA over PCIe, through XDMA's `/dev/xdma`, so the board must sit in a PCIe slot of a host that runs the driver.
Today it does not: it hangs off a host over JTAG and a serial line only, and TxHDL's own PCIe endpoint has not run in a host yet, as `//docs:pcie` says.
So the first platform for the board uses its Ethernet port instead (#1931), at a cost in speed: a register access takes tens of microseconds over a frame and its answer, against about one over PCIe.
Milestone 1 was FireSim's GCD example, whose bridges are registers only; milestone 2, a Rocket core with its DRAM on `//ddr3` and FireSim's streams over frames, passed as well, and that core boots Linux.

## What it is not

FireSim here is a way to run a RISC-V design built by Chipyard far faster than a software simulator can.
It is not TxHDL's own flow: TxHDL's designs are lowered by `#[lower]` and built by `rules_vivado` directly, and nothing in `//lib` depends on FireSim.
