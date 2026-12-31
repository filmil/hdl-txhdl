// SPDX-License-Identifier: Apache-2.0
// The cable between two halves of a design that FireAxe has cut (issue 2245),
// as a model. Each half is a process with its own Verilated FPGATop. At each
// host cycle the two exchange one message over a socket: the word that the
// half sends in that cycle, or none. So the two clocks run in step, a run is
// the same each time, and a word takes a given number of host cycles.
//
// The cable can be made to refuse a word: it holds a given number of words at
// most, each from its sending until the other half has taken it, and it can be
// shut for a while, again and again, each way by itself. Each half also hears
// from the model how many words the other has sent, and so knows at the end
// whether one was lost. FireAxe's words have no number, and no half can tell
// by them.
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

  struct Kind {
    /// The host cycles from sending to arriving, at least one.
    uint64_t delay;
    /// The word to be lost, counted from 1; none with 0.
    uint64_t lose;
    /// The words that the cable holds each way; any number with 0.
    uint64_t room;
    /// The cable is open and shut in turn, for up to so many host cycles each
    /// time, at random; always open with 0.
    uint64_t busy;
    /// Where the random numbers begin, not 0. The two halves need different
    /// ones, or both ways would be open and shut together.
    uint64_t seed;
  };

  Link(int fd, const Kind &kind)
      : fd(fd), kind(kind), random(static_cast<uint32_t>(kind.seed)) {}

  /// Whether the cable takes a word in this host cycle.
  bool ready() const { return !shut && (kind.room == 0 || held < kind.room); }

  /// The word that has arrived and has not been taken, if there is one.
  const Word *arrived() const {
    return !coming.empty() && coming.front().at <= now ? &coming.front().word
                                                       : nullptr;
  }
  void take() {
    coming.pop_front();
    took = true;
    ++taken;
  }

  /// The end of a host cycle: `sent` goes out, or nothing with a null, and
  /// `refused` says that a word was offered and not taken. False if the other
  /// half has ended.
  bool cycle(const Word *sent, bool refused) {
    const uint64_t before = count;
    Message out = {};
    if (sent != nullptr) {
      ++held;
      if (++count != kind.lose) {
        out.valid = 1;
        out.word = *sent;
      }
    }
    out.sent = count;
    out.arrived = arrived_in_all();
    out.took = took;
    out.refused = refused;
    took = false;
    Message in;
    if (send(fd, &out, sizeof out, MSG_NOSIGNAL) != sizeof out ||
        recv(fd, &in, sizeof in, MSG_WAITALL) != sizeof in)
      return false;
    ++now;
    if (in.valid)
      coming.push_back({now + (kind.delay == 0 ? 1 : kind.delay) - 1, in.word});
    // The room of a lost word is never given back.
    held -= in.took;
    held_up += refused;
    apart += refused && in.sent != theirs;
    apart_coming += in.refused && sent != nullptr;
    theirs = in.sent;
    // What the other half says has arrived does not count this cycle's word.
    missing_there = before - in.arrived;
    random = (random >> 1) ^ (-(random & 1u) & 0xa3000000u);
    if (kind.busy != 0 && left-- == 0) {
      shut = !shut;
      left = random % kind.busy;
    }
    return true;
  }

  uint64_t cycles() const { return now; }
  /// What this half has sent, a lost word too, and what it has taken.
  uint64_t words_sent() const { return count; }
  uint64_t words_taken() const { return taken; }
  /// The words that one half has sent and that have neither been taken by the
  /// other nor are on the way: to this half, and from it.
  uint64_t missing_here() const { return theirs - arrived_in_all(); }
  uint64_t missing() const { return missing_there; }

  /// The cycles in which a word from this half was refused, and those of them
  /// in which the cable took one from the other.
  uint64_t refused() const { return held_up; }
  uint64_t one_way() const { return apart; }
  /// Whether a cable that is to be busy has been: each half had a word refused
  /// while the cable took one from the other.
  bool busy_as_asked() const {
    return kind.busy == 0 || (apart != 0 && apart_coming != 0);
  }

private:
  struct Message {
    uint64_t sent, arrived;
    uint32_t valid, took, refused;
    Word word;
  };
  struct Coming {
    uint64_t at;
    Word word;
  };
  /// What has come out of the cable or is on the way in it.
  uint64_t arrived_in_all() const { return taken + coming.size(); }
  const int fd;
  const Kind kind;
  uint32_t random;
  uint64_t now = 0, count = 0, taken = 0, theirs = 0, held = 0, left = 0;
  uint64_t held_up = 0, apart = 0, apart_coming = 0, missing_there = 0;
  bool took = false, shut = false;
  std::deque<Coming> coming;
};

#endif // FIRESIM_COUNTER_LINK_H
