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
//   +speed=<n>       then one step of n cycles, timed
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
    unsigned at = 0, wants = 0, wrong = 0, passed_over = 0;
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
      } else if (what == "reset") {
        poke("reset", x);
      } else if (what == "step") {
        step(x);
      } else if (what == "pause") {
        if (pauses)
          std::this_thread::sleep_for(std::chrono::microseconds(x));
      } else {
        ++wants;
        const uint32_t count = peek("io_z"), zero = peek("io_v");
        if (count != x || zero != y) {
          if (++wrong <= 20) {
            fprintf(stderr,
                    "line %u, target cycle %llu: z is %u, want %u; v is %u, "
                    "want %u\n",
                    at, static_cast<unsigned long long>(cycles()), count, x,
                    zero, y);
          }
          expect(false, nullptr);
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

private:
  std::string script;
  uint32_t speed = 0;
  bool fresh = false, pauses = true;
};

TEST_MAIN(TestCounter)
