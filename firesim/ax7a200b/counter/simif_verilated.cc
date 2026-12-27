// SPDX-License-Identifier: Apache-2.0
// FireSim's host interface over a Verilated FPGATop (issue 2229): a register
// access is one beat on the control port, and the simulator's clock runs only
// while there is one, and for a few cycles more. It stands where
// simif_ax7a200b_eth.cc stands on the board.
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <vector>

#include "VFPGATop.h"
#include "core/simif.h"
#include "verilated.h"

double sc_time_stamp() { return 0; }

namespace {

class simif_verilated_t final : public simif_t {
public:
  simif_verilated_t(const TargetConfig &config, int argc, char **argv)
      : simif_t(config) {
    context.commandArgs(argc, argv);
    top.reset = 1;
    ticks(20);
    top.reset = 0;
    ticks(20);
  }

  void write(size_t addr, uint32_t data) override {
    top.ctrl_aw_bits_addr = addr;
    top.ctrl_aw_bits_size = 2;
    top.ctrl_aw_bits_burst = 1;
    top.ctrl_aw_valid = 1;
    top.ctrl_w_bits_data = data;
    top.ctrl_w_bits_strb = 0xf;
    top.ctrl_w_bits_last = 1;
    top.ctrl_w_valid = 1;
    top.ctrl_b_ready = 1;
    // Each channel's offer ends at the edge that takes it.
    unsigned waited = 0;
    for (bool done = false; !done;) {
      settle("write", addr, waited);
      const bool aw = top.ctrl_aw_valid && top.ctrl_aw_ready;
      const bool w = top.ctrl_w_valid && top.ctrl_w_ready;
      done = top.ctrl_b_valid;
      if (done)
        answered("write", addr, top.ctrl_b_bits_resp);
      tick();
      if (aw)
        top.ctrl_aw_valid = 0;
      if (w)
        top.ctrl_w_valid = 0;
    }
    top.ctrl_b_ready = 0;
    idle();
  }

  uint32_t read(size_t addr) override {
    top.ctrl_ar_bits_addr = addr;
    top.ctrl_ar_bits_size = 2;
    top.ctrl_ar_bits_burst = 1;
    top.ctrl_ar_valid = 1;
    top.ctrl_r_ready = 1;
    uint32_t data = 0;
    unsigned waited = 0;
    for (bool done = false; !done;) {
      settle("read", addr, waited);
      const bool ar = top.ctrl_ar_valid && top.ctrl_ar_ready;
      done = top.ctrl_r_valid;
      if (done) {
        answered("read", addr, top.ctrl_r_bits_resp);
        data = top.ctrl_r_bits_data;
      }
      tick();
      if (ar)
        top.ctrl_ar_valid = 0;
    }
    top.ctrl_r_ready = 0;
    idle();
    return data;
  }

private:
  void tick() {
    top.clock = 1;
    top.eval();
    top.clock = 0;
    top.eval();
  }
  void ticks(unsigned n) {
    for (unsigned k = 0; k < n; ++k)
      tick();
  }
  /// What the inputs make of the outputs, before the edge. An access that is
  /// not answered would hang the test, and so would a simulation that ended.
  void settle(const char *what, size_t addr, unsigned &waited) {
    top.eval();
    if (context.gotFinish()) {
      fprintf(stderr, "the simulation ended in a %s at 0x%zx\n", what, addr);
      exit(1);
    }
    if (++waited > 100000) {
      fprintf(stderr, "no answer to a %s at 0x%zx\n", what, addr);
      exit(1);
    }
  }
  /// An answer other than "okay" means that there is no such register.
  void answered(const char *what, size_t addr, unsigned resp) {
    if (resp != 0) {
      fprintf(stderr, "a %s at 0x%zx is answered by %u\n", what, addr, resp);
      exit(1);
    }
  }
  /// A few cycles without an access, more or fewer, as frames on a cable
  /// leave them, so that the edges of a step fall anywhere; and once in some
  /// 64 accesses a few hundred, so that the gate is shut for long too.
  void idle() {
    lfsr = (lfsr >> 1) ^ (-(lfsr & 1u) & 0xb400u);
    ticks((lfsr & 0x3f) == 0 ? 200 + (lfsr >> 8) : lfsr & 7);
  }

  // The model's own context, made before it and gone after it. FireSim keeps
  // this object in a global, so with Verilator's default context, a global
  // too, the model would be taken down after its context, which aborts.
  VerilatedContext context;
  VFPGATop top{&context};
  uint32_t lfsr = 0xace1;
};

} // namespace

std::unique_ptr<simif_t>
create_simif(const TargetConfig &config, int argc, char **argv) {
  return std::make_unique<simif_verilated_t>(config, argc, argv);
}
