// SPDX-License-Identifier: Apache-2.0
// The cable between two halves of a design that FireAxe has cut (issue 2245),
// as a model. Each half is a process with its own Verilated FPGATop. At each
// host cycle the two exchange one message over a socket: the word that the
// half sends in that cycle, or none. So the two clocks run in step, a run is
// the same each time, and a word takes a given number of host cycles.
//
// FireSim has a model of its own, midas/src/main/cc/emul/qsfp.h, which by
// reading loses the upper half of each 64 bits, and runs the halves apart.
#ifndef FIRESIM_COUNTER_LINK_H
#define FIRESIM_COUNTER_LINK_H

#include <sys/socket.h>

#include <array>
#include <cstdint>
#include <cstdio>
#include <deque>

class Link {
public:
  /// One word of the cable: FireAxe's 224 bits of data behind a tag of 32.
  using Word = std::array<uint32_t, 8>;

  /// `delay`: the host cycles from sending to arriving, at least one. `lose`:
  /// the word to be lost, counted from 1; none with 0.
  Link(int fd, unsigned delay, uint64_t lose)
      : fd(fd), delay(delay == 0 ? 1 : delay), lose(lose) {}

  /// The word that has arrived and has not been taken, if there is one.
  const Word *arrived() const {
    return !coming.empty() && coming.front().at <= now ? &coming.front().word
                                                       : nullptr;
  }
  void take() { coming.pop_front(); }

  /// The end of a host cycle: `sent` goes out, or nothing with a null. False
  /// if the other half has ended.
  bool cycle(const Word *sent) {
    Message out = {};
    if (sent != nullptr) {
      if (++count == lose) {
        gone = true;
      } else {
        out.valid = 1;
        out.word = *sent;
      }
    }
    Message in;
    if (send(fd, &out, sizeof out, MSG_NOSIGNAL) != sizeof out ||
        recv(fd, &in, sizeof in, MSG_WAITALL) != sizeof in)
      return false;
    ++now;
    if (in.valid)
      coming.push_back({now + delay - 1, in.word});
    return true;
  }

  uint64_t cycles() const { return now; }
  /// Whether the word that was to be lost has been.
  bool lost() const { return gone; }

private:
  struct Message {
    uint32_t valid;
    Word word;
  };
  struct Coming {
    uint64_t at;
    Word word;
  };
  const int fd;
  const unsigned delay;
  const uint64_t lose;
  uint64_t now = 0, count = 0;
  bool gone = false;
  std::deque<Coming> coming;
};

#endif // FIRESIM_COUNTER_LINK_H
