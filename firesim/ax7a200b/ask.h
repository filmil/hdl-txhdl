// SPDX-License-Identifier: Apache-2.0
// What FireSim's host program and the model of its board say to each other
// over a socket (issue 2387): one access of a register at a time.
#ifndef FIRESIM_COUNTER_ASK_H
#define FIRESIM_COUNTER_ASK_H

#include <cstdint>

struct Ask {
  uint32_t write, addr, data;
};
struct Answer {
  uint32_t data, resp;
};

#endif // FIRESIM_COUNTER_ASK_H
