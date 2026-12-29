// SPDX-License-Identifier: Apache-2.0
// The machine's netlist by itself, without FireSim (issue 2229): the script
// that the host follows under FireSim, with the clock here in the hand of the
// test. If this differs from the script, the netlist and the Rust run do.
//
// The lines are those of ../counter/main.rs.
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <sstream>
#include <string>

#include "Vgcd_box.h"
#include "verilated.h"

double sc_time_stamp() { return 0; }

int main(int argc, char **argv) {
  std::ifstream in(argc > 1 ? argv[1] : "");
  if (!in) {
    fprintf(stderr, "usage: plain_test <script>\n");
    return 2;
  }
  VerilatedContext context;
  Vgcd_box top(&context);
  top.clock = 0;
  top.reset = 0;
  top.eval();
  std::string line;
  unsigned at = 0, wants = 0, wrong = 0;
  uint64_t cycles = 0;
  while (std::getline(in, line)) {
    ++at;
    std::istringstream words(line);
    std::string what;
    unsigned x = 0, y = 0, z = 0;
    words >> what >> x;
    if (what == "poke" && words >> y >> z) {
      top.io_a = x;
      top.io_b = y;
      top.io_e = z;
      top.eval();
    } else if (what == "want" && words >> y) {
      ++wants;
      if (top.io_z != x || top.io_v != y) {
        if (++wrong <= 20) {
          fprintf(stderr,
                  "line %u, cycle %llu: z is %u, want %u; v is %u, want %u\n",
                  at, static_cast<unsigned long long>(cycles),
                  static_cast<unsigned>(top.io_z), x,
                  static_cast<unsigned>(top.io_v), y);
        }
      }
    } else if (what == "reset" && words) {
      top.reset = x;
      top.eval();
    } else if (what == "step" && words) {
      for (unsigned k = 0; k < x; ++k, ++cycles) {
        top.clock = 1;
        top.eval();
        top.clock = 0;
        top.eval();
      }
    } else if (what != "pause" || !words) {
      fprintf(stderr, "line %u is not understood: %s\n", at, line.c_str());
      return 2;
    }
  }
  top.final();
  printf("%u values compared, %u wrong, in %llu cycles\n", wants, wrong,
         static_cast<unsigned long long>(cycles));
  return wants == 0 || wrong != 0;
}
