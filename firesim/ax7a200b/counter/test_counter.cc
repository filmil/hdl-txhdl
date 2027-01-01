// SPDX-License-Identifier: Apache-2.0
// The host's side of the counter (issue 2229), in simulation and on the board
// alike: it does what a script says and compares what it sees. main.rs writes
// the script, with the count of the unit's own Rust run, and says what its
// lines are.
//
//   +script=<file>   the script
//   +fresh           the design has just been loaded, so that the lines which
//                    are true only then are compared as well
//   +nopause         no time is spent on the script's pauses, for a simulation,
//                    whose clock stops with the host
//   +strict          the run ends with 1 at the first value that is wrong, for
//                    one that something else will end
//   +speed=<n>       then one step of n cycles, timed
//   +late            the design is cut in two, with a starting token in each
//                    half (issue 2245): what is wanted is worked out here for
//                    that fault, and has to differ from the script; for the
//                    counter alone
//   +wrong           the design has been made wrong: the test is right if every
//                    value was compared and some were wrong
//   +wrong=<n>       the same, with exactly n of them wrong
//
// It ends with 0 if all is right, with 1 if not, and with 7 if a value does
// not settle, and goes no further then. FireSim itself waits a tenth of a
// second for that, warns of an unstable value, and goes on with what it has. In
// a design that is cut in two that is all that can be seen of a word which the
// cable has lost: the values after it may be a cycle old, or right (issue
// 2245).
//
// A peek after `step(n)` is taken to show the state after n edges, as in
// Chisel's own tests. That holds if Golden Gate takes the box's outputs as not
// depending on its inputs in the same cycle. If it takes them as depending,
// the token of `z` waits for the next inputs, and each value here is that of
// the cycle before: an error of exactly one step in every line. That is the
// bridge and not the clock gate, and the answer is an annotation of the box's
// paths, not a shifted script.
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <sstream>
#include <string>
#include <thread>

#include "TestHarness.h"

/// The counter as the host sees it when each half of a cut begins with one
/// token too many: the inputs are a cycle late, and so are the outputs, so a
/// value comes two cycles late in all. FireAxe's token is all ones, a reset
/// among them. The script does not show what is in it, only that it is there:
/// the counter begins with zero, and the first look comes after a step.
class Late {
public:
  struct Inputs {
    uint32_t a, b, e, reset;
  };
  struct Seen {
    uint32_t z, v;
  };
  void cycle(const Inputs &now) {
    seen = {count, count == 0};
    count = late.reset ? 0 : (late.e ? late.a : count + late.b) & 0xffff;
    late = now;
  }
  Seen seen = {0xffff, 1};

private:
  Inputs late = {0xffff, 0xffff, 1, 1};
  uint32_t count = 0;
};

class TestCounter final : public TestHarness {
public:
  TestCounter(widget_registry_t &registry,
              const std::vector<std::string> &args,
              std::string_view target_name)
      : TestHarness(registry, args, target_name) {
    for (const auto &a : args) {
      if (a.rfind("+script=", 0) == 0) {
        script = a.substr(8);
      } else if (a.rfind("+speed=", 0) == 0) {
        speed = strtoul(a.c_str() + 7, nullptr, 10);
      } else if (a == "+fresh") {
        fresh = true;
      } else if (a == "+nopause") {
        pauses = false;
      } else if (a == "+strict") {
        strict = true;
      } else if (a == "+late") {
        late = true;
      } else if (a == "+wrong") {
        to_be_wrong = true;
      } else if (a.rfind("+wrong=", 0) == 0) {
        to_be_wrong = true;
        how_many = strtoul(a.c_str() + 7, nullptr, 10);
      }
    }
    // One line for each access would be some 40,000.
    log = false;
  }

  void run_test() override {
    std::ifstream in(script);
    if (!in) {
      fprintf(stderr, "no script at '%s'; give +script=<file>\n",
              script.c_str());
      expect(false, "the script");
      return;
    }
    std::string line;
    unsigned at = 0, wants = 0, wrong = 0, passed_over = 0, other = 0;
    Late model;
    Late::Inputs inputs = {0, 0, 0, 0};
    while (std::getline(in, line)) {
      ++at;
      std::istringstream words(line);
      std::string what, rest;
      words >> what;
      // As many numbers as the command has, and nothing behind them.
      const int numbers = what == "poke"                        ? 3
                          : what == "want" || what == "fresh"   ? 2
                          : what == "reset" || what == "step" ||
                                  what == "pause"
                              ? 1
                              : 0;
      uint32_t n[3] = {};
      for (int k = 0; k < numbers; ++k)
        words >> n[k];
      if (numbers == 0 || !words || words >> rest) {
        fprintf(stderr, "line %u is not understood: %s\n", at, line.c_str());
        expect(false, "the script");
        return;
      }
      const uint32_t x = n[0], y = n[1], z = n[2];
      if (what == "fresh" && !fresh) {
        ++passed_over;
      } else if (what == "poke") {
        poke("io_a", x);
        poke("io_b", y);
        poke("io_e", z);
        inputs = {x, y, z, inputs.reset};
      } else if (what == "reset") {
        poke("reset", x);
        inputs.reset = x;
      } else if (what == "step") {
        step(x);
        for (uint32_t k = 0; late && k < x; ++k)
          model.cycle(inputs);
      } else if (what == "pause") {
        if (pauses)
          std::this_thread::sleep_for(std::chrono::microseconds(x));
      } else {
        ++wants;
        uint32_t count = 0, zero = 0;
        if (!look("io_z", count) || !look("io_v", zero)) {
          fprintf(stderr,
                  "line %u, target cycle %llu: a value does not settle, after "
                  "%u that were compared, %u of them wrong; a word may be lost "
                  "between the halves of a design that is cut\n",
                  at, static_cast<unsigned long long>(cycles()), wants - 1,
                  wrong);
          settled = false;
          expect(false, nullptr);
          return;
        }
        const uint32_t z = late ? model.seen.z : x;
        const uint32_t v = late ? model.seen.v : y;
        other += z != x || v != y;
        if (count != z || zero != v) {
          if (++wrong <= 20) {
            fprintf(stderr,
                    "line %u, target cycle %llu: z is %u, want %u; v is %u, "
                    "want %u\n",
                    at, static_cast<unsigned long long>(cycles()), count, z,
                    zero, v);
          }
          if (!to_be_wrong)
            expect(false, nullptr);
          // At once, with no access more: who looks at this run from outside
          // could else end it on its way to its end.
          if (strict)
            std::_Exit(1);
        }
      }
    }
    printf("%u values compared, %u wrong, in %llu target cycles\n", wants,
           wrong, static_cast<unsigned long long>(cycles()));
    if (passed_over != 0) {
      printf("%u lines passed over, true only of a design just loaded; "
             "+fresh compares them\n",
             passed_over);
    }
    if (to_be_wrong) {
      printf("some of them have to be wrong\n");
      expect(wrong != 0, "the fault shows nowhere");
      expect(how_many == 0 || wrong == how_many,
             "not the number of wrong values that +wrong says");
    }
    if (late) {
      printf("%u of them are not what the script says\n", other);
      expect(other != 0, "the fault shows nowhere");
    }
    if (wants == 0) {
      expect(false, "a script with nothing to compare");
    }
    if (speed != 0) {
      const auto from = std::chrono::steady_clock::now();
      step(speed);
      const std::chrono::duration<double> took =
          std::chrono::steady_clock::now() - from;
      printf("%u target cycles in %.3f s, %.2f MHz\n", speed, took.count(),
             speed / took.count() / 1e6);
    }
  }

  int simulation_run() override {
    const int status = TestHarness::simulation_run();
    return settled ? status : 7;
  }

private:
  /// Reads an output of the design, and says whether it has settled. FireSim
  /// waits for a time, a tenth of a second, and a busy machine may do little
  /// in that. So it is asked so many times that by its accesses alone, two or
  /// more each time, a simulation has gone on for a thousand host cycles.
  bool look(std::string_view id, uint32_t &value) {
    for (int k = 0; k < 200; ++k) {
      value = peek(id);
      if (!peek_poke.unstable())
        return true;
    }
    return false;
  }

  std::string script;
  uint32_t speed = 0, how_many = 0;
  bool fresh = false, pauses = true, late = false, to_be_wrong = false;
  bool strict = false;
  bool settled = true;
};

TEST_MAIN(TestCounter)
