// SPDX-License-Identifier: Apache-2.0
// Two boards, each with its half of a design that FireAxe has cut and all that
// stands beside it there (issue 2387), as Verilog, and the cable between them:
//
//   cut_boards <base driver> <half driver> <short script> <long script>
//
// A board is cut_half.v: FireSim's own half and `cut_side`, joined by wires.
// It has three clocks: its host's at 50 MHz, its own at 125, and the other
// board's, by which the line comes. The two boards' crystals are not quite the
// same, as on a desk. The transceivers and the cable are a delay.
//
// What a host does with them is not here but in cut_run.h, and is the same for
// two real boards (issue 2406). Here it is run many times over on the same two
// boards, and each time something else goes wrong in the middle of it:
//
// - the cable is pulled, as the base makes a step, at eight moments of a run,
//   before its first access, and after the last value before the gates are
//   looked at once more;
// - the session is another one between the look at it and the word that opens
//   it, at either board, and the link falls between the starts of the two
//   halves, where both gates hear of it before the second start. Nothing is
//   lost then, and the run has to be right;
// - a program ends by itself, also with 0, or somebody else kills it;
// - this program is told to stop, before the link is open and amid a run;
// - the link never comes up, and a run takes too long;
// - a board answers nothing, from the beginning or amid a run, or has another
//   design, and the two halves are on each other's boards.
//
// Each has to end as cut_run.h says, and with each half held, but on a board
// that is silent or has another design. The next run has to be right. Before
// each run the host ends the session, most often with the cable in, and the
// gates alone have to clear what is under way. The last run is long.
//
// The pull at a step is the first, since it loses a word for certain: the one
// that the base sends for that step. Its half has gone on, and the other one
// has not. If the two were not put back before the next run, by the reset of
// their simulators, the other half would wait for that word and never go on.
// A program that waits goes on asking, so only a run that has to come to its
// end shows that, and there is one behind each fault.
//
// Holding a half resets its simulator, and not the design in it: the design's
// registers keep what the run before has left there. So the script begins with
// a reset of the design, as any program has to that is not the first since the
// board was loaded.
//
// FireSim's two programs are processes of their own. A program thinks in no
// time: a board's host clock stands still until it has asked for something, so
// a run is the same each time.
//
// A pulled cable is silence here. A real one gives wrong characters first, and
// the link's own tests, lib/parts/src/boardlink/tests.rs, have those.
#include <array>
#include <cinttypes>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "Vcut_half_base.h"
#include "Vcut_half_half.h"
#include "cut_run.h"
#include "verilated.h"

double sc_time_stamp() { return 0; }

namespace {

using namespace cut_run;

[[noreturn]] void fail(const std::string &why) {
  fprintf(stderr, "WRONG: %s\n", why.c_str());
  // The two programs end when their sockets close.
  exit(1);
}

/// What a transceiver gives the fabric, or takes from it, in a clock.
struct Beat {
  uint32_t data = 0;
  uint32_t k = 0;
  bool valid = false;
};

/// A board, whichever half is on it.
struct Board {
  virtual ~Board() = default;
  virtual void eval() = 0;
  virtual void reset(bool on) = 0;
  virtual void clk(bool on) = 0;
  virtual void clk_board(bool on) = 0;
  virtual void clk_line(bool on) = 0;
  virtual Beat sent() = 0;
  virtual void line(const Beat &b) = 0;
  /// The host's offers: an address, a word to write, and room for answers.
  virtual void offer(const Ask &ask, bool aw, bool w, bool ar) = 0;
  /// Which of the offers are taken at the next edge.
  virtual void taken(bool &aw, bool &w, bool &ar) = 0;
  virtual bool answer(bool write, Answer &a) = 0;
};

template <class Top> struct BoardOf final : Board {
  VerilatedContext context;
  Top top{&context};
  BoardOf() {
    top.counts = 0;
    top.locked = 1;
    top.line_bad = 0;
    top.bus_b_ready = top.bus_r_ready = 1;
  }
  void eval() override { top.eval(); }
  void reset(bool on) override { top.rst = on; }
  void clk(bool on) override { top.clk = on; }
  void clk_board(bool on) override { top.clk_board = on; }
  void clk_line(bool on) override { top.clk_line = on; }
  Beat sent() override { return {top.sent_data, top.sent_k, true}; }
  void line(const Beat &b) override {
    top.line_data = b.data;
    top.line_k = b.k;
    top.line_valid = b.valid;
  }
  void offer(const Ask &ask, bool aw, bool w, bool ar) override {
    const uint64_t addr = static_cast<uint64_t>(ask.addr) << 3;
    top.bus_aw_data = top.bus_ar_data = addr;
    top.bus_w_data = static_cast<uint64_t>(ask.data) << 4 | 0xf;
    top.bus_aw_valid = aw;
    top.bus_w_valid = w;
    top.bus_ar_valid = ar;
  }
  void taken(bool &aw, bool &w, bool &ar) override {
    aw = top.bus_aw_valid && top.bus_aw_ready;
    w = top.bus_w_valid && top.bus_w_ready;
    ar = top.bus_ar_valid && top.bus_ar_ready;
  }
  bool answer(bool write, Answer &a) override {
    if (write) {
      a = {0, static_cast<uint32_t>(top.bus_b_data)};
      return top.bus_b_valid;
    }
    const uint64_t r = top.bus_r_data;
    a = {static_cast<uint32_t>(r >> 2), static_cast<uint32_t>(r & 3)};
    return top.bus_r_valid;
  }
};

/// A clock, its times in tenths of a picosecond.
struct Edges {
  uint64_t half, next;
  bool high = false;
};

/// A board's host: the access under way, its own or a program's.
struct Host {
  Ask ask = {};
  bool busy = false, ours = false, aw = false, w = false, ar = false;
  uint64_t since = 0;
  /// The answer to an access of our own.
  bool done = false;
  Answer said = {};
  /// The next access of our own.
  bool wanted = false;
  Ask want = {};
  /// The program, and the clocks that it waits before its next access.
  Program program;
  unsigned idle = 0;
  uint32_t lfsr = 0xace1;
  /// The accesses of the program to the simulator, and the longest.
  uint64_t count = 0, longest = 0;
  Ask slowest = {};
};

class World final : public Boards {
public:
  /// With `swapped` each half is on the other one's board.
  explicit World(bool swapped) {
    board[swapped] = std::make_unique<BoardOf<Vcut_half_base>>();
    board[!swapped] = std::make_unique<BoardOf<Vcut_half_half>>();
    for (int b = 0; b < 2; ++b) {
      way[b].assign(WAY, Beat{});
      board[b]->offer({}, false, false, false);
      board[b]->line({});
      board[b]->reset(true);
    }
    run(200);
    for (auto &b : board)
      b->reset(false);
    run(20);
  }

  /// So many clocks of the first host.
  void run(uint64_t n) {
    for (const uint64_t end = clocks + n; clocks < end;)
      step();
  }

  Answer access(int b, const Ask &ask) override {
    if (const auto now = before; now)
      now(b, ask);
    if (silent == b)
      throw std::runtime_error("board " + std::to_string(b) +
                               " does not answer");
    if (alien == b) {
      if (ask.write)
        fail("a board with another design is written");
      return {0x12345678, 0};
    }
    return own(b, ask);
  }
  Answer own(int b, const Ask &ask) {
    Host &h = host[b];
    h.want = ask;
    h.wanted = true;
    h.done = false;
    for (const uint64_t from = clocks; !h.done; step())
      if (clocks - from > PATIENCE)
        fail("board " + std::to_string(b) + " does not answer");
    return h.said;
  }
  void start(int b, const std::string &path,
             const std::vector<std::string> &args) override {
    Host &h = host[b];
    h.program.start(path, args);
    h.idle = 0;
    h.count = h.longest = 0;
    h.slowest = {};
  }
  bool runs(int b) const override { return host[b].program.runs(); }
  /// A board that is silent here still ends the access that is under way, as
  /// the control port would within its own time.
  int ended(int b) override {
    while (host[b].busy)
      step();
    return host[b].program.ended();
  }
  void pause() override { run(200); }
  double seconds() const override { return clocks * 20e-9; }
  void tell() const override {
    for (int b = 0; b < 2; ++b) {
      const Host &h = host[b];
      printf("  board %d: the longest of %" PRIu64 " accesses took %" PRIu64
             " host clocks, a %s at 0x%x\n",
             b, h.count, h.longest, h.slowest.write ? "write" : "read",
             h.slowest.addr);
    }
  }

  /// Waits, by the boards' time, until both links are up or both are down.
  void links(bool are_up) {
    for (const uint64_t from = clocks;;) {
      // Not by `access`, which may be where this is called from.
      bool all = true;
      for (int b = 0; b < 2; ++b)
        all &= up(look(b, LINK)) == are_up;
      if (all)
        return;
      if (clocks - from > MOST)
        fail("the links do not change");
    }
  }
  uint32_t look(int b, uint32_t addr) { return own(b, {0, addr, 0}).data; }

  /// The board that answers nothing any more, and the one that has a design
  /// which is no half; -1 for none.
  int silent = -1, alien = -1;
  /// Called before each access of cut_run's, and at each clock of the first
  /// host: here the tests pull the cable and do the rest.
  std::function<void(int, const Ask &)> before;
  std::function<void()> each_clock;

  Host host[2];
  uint64_t clocks = 0;
  /// The cable is pulled.
  bool cut = false;

private:
  /// The beats that the longest way takes, `LinkConfig::WAY`, less what of it
  /// is in the link's own registers.
  static constexpr size_t WAY = 40;
  /// The clocks that something may take to happen, and an access: that is more
  /// than the control port's own time, 5,000,000, so its error comes first.
  static constexpr uint64_t MOST = 2'000'000, PATIENCE = 6'000'000;

  /// The next edge of any clock. A board's own clock is the other one's line
  /// clock.
  void step() {
    Edges *first = &edges[0];
    for (Edges &e : edges)
      if (e.next < first->next)
        first = &e;
    const size_t which = first - edges;
    const int b = which & 1;
    first->next += first->half;
    first->high = !first->high;
    if (which >= 2)
      line_edge(b, first->high);
    else
      host_edge(b, first->high);
  }

  void line_edge(int b, bool high) {
    Board &from = *board[b], &to = *board[1 - b];
    // What the transceiver takes at this edge is from before it.
    const Beat sent = high ? from.sent() : Beat{};
    from.clk_board(high);
    to.clk_line(high);
    from.eval();
    to.eval();
    if (!high)
      return;
    way[b].push_back(cut ? Beat{} : sent);
    to.line(cut ? Beat{} : way[b].front());
    way[b].pop_front();
    to.eval();
  }

  void host_edge(int b, bool high) {
    Board &board_b = *board[b];
    Host &h = host[b];
    if (!high) {
      board_b.clk(false);
      board_b.eval();
      return;
    }
    if (b == 0) {
      ++clocks;
      if (each_clock)
        each_clock();
    }
    bool aw, w, ar;
    board_b.taken(aw, w, ar);
    Answer a = {}, other;
    const bool answered = h.busy && board_b.answer(h.ask.write, a);
    if (board_b.answer(!h.ask.write, other) ||
        (!h.busy && board_b.answer(h.ask.write, other)))
      fail("an answer that nobody has asked for, at board " +
           std::to_string(b));
    board_b.clk(true);
    board_b.eval();
    ++ticks[b];
    h.aw &= !aw;
    h.w &= !w;
    h.ar &= !ar;
    if (answered && (h.aw || h.w || h.ar))
      fail("an answer before the whole of its access has gone, at board " +
           std::to_string(b));
    if (answered)
      answer(h, a, ticks[b]);
    if (!h.busy)
      next(h, ticks[b], silent == b);
    board_b.offer(h.ask, h.aw, h.w, h.ar);
    board_b.eval();
  }

  void answer(Host &h, const Answer &a, uint64_t now) {
    h.busy = false;
    if (h.ours) {
      h.said = a;
      h.done = true;
      return;
    }
    const uint64_t took = now - h.since;
    ++h.count;
    if (took > h.longest) {
      h.longest = took;
      h.slowest = h.ask;
    }
    h.program.answer(a);
    // A few clocks without an access, and once in some 64 a few hundred, as
    // in simif_verilated.cc.
    h.lfsr = (h.lfsr >> 1) ^ (-(h.lfsr & 1u) & 0xb400u);
    h.idle = (h.lfsr & 0x3f) == 0 ? 200 + (h.lfsr >> 8) : h.lfsr & 7;
  }

  void next(Host &h, uint64_t now, bool is_silent) {
    h.ours = h.wanted;
    if (h.wanted) {
      h.ask = h.want;
      h.wanted = false;
    } else if (is_silent || !h.program.runs()) {
      return;
    } else if (h.idle != 0) {
      --h.idle;
      return;
    } else if (!h.program.next(h.ask)) {
      return;
    }
    h.busy = true;
    h.since = now;
    h.aw = h.w = h.ask.write;
    h.ar = !h.ask.write;
  }

  std::unique_ptr<Board> board[2];
  /// The two hosts' clocks, then the two boards' own, which are 100 parts in a
  /// million apart.
  Edges edges[4] = {
      {100'000, 0}, {100'010, 33'000}, {40'000, 11'000}, {40'004, 27'000}};
  /// What is on its way from each board.
  std::deque<Beat> way[2];
  uint64_t ticks[2] = {};
};

/// All that a run is made of here.
struct Test {
  World &w;
  const std::array<std::string, 2> programs;
  const std::vector<std::string> args;
  Limits limits = {0.001, 0.02};

  /// One run, which has to end as it is said here, and its programs too, and
  /// whose message has to have `why` in it. It leaves each half held but one
  /// that is `left`.
  void ends(const char *what, End want, std::array<int, 2> programs_end = {},
            int left = -1, const char *why = "") {
    if (programs_end == std::array<int, 2>{})
      programs_end = {want == End::Right ? 0 : BY_US, BY_US};
    printf("%s\n", what);
    const Result got = Steps(w, limits).run(programs, args);
    w.silent = w.alien = -1;
    w.before = nullptr;
    w.each_clock = nullptr;
    w.cut = false;
    stop = 0;
    printf("  ended with %d %s\n", static_cast<int>(got.end), got.why.c_str());
    if (got.end != want)
      fail("not as it should");
    if (got.why.find(why) == std::string::npos)
      fail(std::string("it does not say \"") + why + "\"");
    if (got.ended != programs_end)
      fail("the programs have ended with " + std::to_string(got.ended[0]) +
           " and " + std::to_string(got.ended[1]));
    for (int b = 0; b < 2; ++b) {
      if (w.runs(b))
        fail("a program is left behind");
      if (b == left)
        continue;
      if (const uint32_t s = w.look(b, STATE); now_of(s) != HELD || whole(s))
        fail("a half is left, or called whole");
      // A half in reset has no control port.
      if (w.own(b, {0, 0, 0}).resp == 0)
        fail("a half that is held has answered");
    }
  }
};

/// Where the base's program writes how many cycles to go on, in FireSim's own
/// map, FireSim-generated.const.h. If that moves, no cable is pulled at a step,
/// and the test fails for it.
constexpr uint32_t STEP = 76;

/// In the environment of a program: what it ends with, if it is this one.
constexpr char END_WITH[] = "CUT_BOARDS_END_WITH";

/// Whether both halves' programs have made so many accesses.
bool made(const World &w, uint64_t n) {
  return w.runs(0) && w.runs(1) && w.host[0].count >= n &&
         w.host[1].count >= (n != 0);
}

} // namespace

int main(int argc, char **argv) {
  // Started in the place of a half's program, this ends by itself: with 3, or
  // as END_WITH has it, by a signal if that is less than zero.
  for (int k = 1; k < argc; ++k)
    if (std::string(argv[k]).rfind("+ask=", 0) == 0) {
      const char *const with = getenv(END_WITH);
      const int status = with ? atoi(with) : 3;
      if (status < 0)
        kill(getpid(), -status);
      return status;
    }
  if (argc != 5) {
    fprintf(stderr, "usage: cut_boards <base driver> <half driver> "
                    "<short script> <long script>\n");
    return 2;
  }
  setvbuf(stdout, nullptr, _IOLBF, 0);
  std::signal(SIGTERM, [](int) { stop = 1; });
  const std::array<std::string, 2> programs = {argv[1], argv[2]};
  const auto args = [](const char *script) {
    return std::vector<std::string>{std::string("+script=") + script,
                                    "+nopause", "+strict"};
  };
  {
    World w(true);
    Test{w, programs, args(argv[3])}.ends("the halves are swapped",
                                          End::Misplaced, {-1, -1});
  }

  World w(false);
  Test brief{w, programs, args(argv[3])},
      whole_script{w, programs, args(argv[4])};
  const auto right = [&] { brief.ends("a run", End::Right); };
  right();

  w.each_clock = [&] {
    const Host &h = w.host[0];
    if (!w.cut && made(w, 500) && h.busy && !h.ours && h.ask.write &&
        h.ask.addr == STEP)
      w.cut = true;
  };
  whole_script.ends("the cable is pulled at a step", End::Broken);
  right();

  for (unsigned k = 0; k < 9; ++k) {
    // The first time before any access, and then at another moment each time,
    // in a run that is long enough.
    const uint64_t n = k == 0 ? 0 : 500 + 101 * k;
    uint64_t left = 7 * k;
    w.each_clock = [&] {
      if (!w.cut && made(w, n) && left-- == 0)
        w.cut = true;
    };
    // Every other time the cable is back, and the link in its next session,
    // before the halves are held. A gate does not leave its break by that.
    if (k % 2 == 1)
      w.before = [&](int b, const Ask &ask) {
        if (!w.cut || ask.write == 0 || ask.addr != CONTROL)
          return;
        w.before = nullptr;
        w.each_clock = nullptr;
        w.links(false);
        w.cut = false;
        w.links(true);
        for (int side = 0; side < 2; ++side)
          if (const uint32_t s = w.look(side, STATE);
              now_of(s) != BROKEN || whole(s))
            fail("a run has left its break by itself");
      };
    whole_script.ends("the cable is pulled", End::Broken);
    right();
  }

  // The base's program has read all its values, and has ended well.
  bool ran = false;
  w.before = [&](int, const Ask &ask) {
    ran |= w.runs(0);
    if (w.cut || !ran || w.runs(0) || ask.addr != STATE)
      return;
    w.cut = true;
    w.links(false);
  };
  brief.ends("the cable is pulled before the last look", End::Broken,
             {0, BY_US});
  right();

  // A program that has ended for a wrong value says so, though the run is
  // broken after that: here it is this one, which ends with 3.
  w.before = [&](int, const Ask &ask) {
    if (w.cut || w.runs(0) || !w.runs(1) || ask.addr != STATE)
      return;
    w.cut = true;
    w.links(false);
  };
  Test{w, {argv[0], programs[1]}, whole_script.args}.ends(
      "the base's program ends before a break", End::Broken, {3, BY_US}, -1,
      "the base's program has ended by itself, with 3");
  right();

  // Before the first board is told the number, and between the two.
  for (const int at : {0, 1}) {
    w.before = [&w, at](int b, const Ask &ask) {
      if (b != at || ask.addr != OPEN)
        return;
      w.before = nullptr;
      w.cut = true;
      w.links(false);
      w.cut = false;
      w.links(true);
    };
    brief.ends("another session before its number is told", End::Right);
  }

  w.before = [&](int b, const Ask &ask) {
    if (b != 1 || ask.addr != CONTROL || ask.data != GO)
      return;
    w.before = nullptr;
    w.cut = true;
    w.links(false);
    w.cut = false;
  };
  brief.ends("the link falls between the two starts", End::Right);

  // Ctrl-C at a terminal goes to a whole group of processes. The programs must
  // not hear of it, or they would seem to have ended by themselves.
  const pid_t group = getpgrp();
  setpgid(0, 0);
  w.each_clock = [&] {
    if (stop == 0 && made(w, 1000))
      kill(0, SIGTERM);
  };
  whole_script.ends("this program is told to stop", End::Stopped);
  setpgid(0, group);
  right();
  w.before = [&](int, const Ask &ask) {
    if (ask.addr == LINK)
      std::raise(SIGTERM);
  };
  brief.ends("this program is told to stop before the run", End::Stopped,
             {-1, -1});
  right();

  Test{w, {programs[0], argv[0]}, whole_script.args}.ends(
      "the half's program ends by itself", End::Wrong, {BY_US, 3});
  right();
  Test{w, {argv[0], programs[1]}, whole_script.args}.ends(
      "the base's program ends by itself", End::Wrong, {3, BY_US});
  right();
  // Only the base's program may end well.
  setenv(END_WITH, "0", 1);
  Test{w, {programs[0], argv[0]}, whole_script.args}.ends(
      "the half's program ends well", End::Wrong, {BY_US, 0});
  right();
  // As a host does that is out of memory, and as cut_run.h does itself.
  setenv(END_WITH, std::to_string(-SIGKILL).c_str(), 1);
  Test{w, {argv[0], programs[1]}, whole_script.args}.ends(
      "the base's program is killed by another", End::Wrong,
      {128 + SIGKILL, BY_US});
  right();
  unsetenv(END_WITH);

  w.cut = true;
  brief.ends("the cable is not in", End::NoLink, {-1, -1});
  right();

  for (const int b : {0, 1}) {
    w.alien = b;
    brief.ends("a board has another design", End::Misplaced, {-1, -1}, b);
    right();
  }

  for (const int b : {0, 1}) {
    w.each_clock = [&w, b] {
      if (w.silent < 0 && made(w, 1000))
        w.silent = b;
    };
    whole_script.ends("a board does not answer any more", End::NoAnswer,
                      {BY_US, BY_US}, b);
    // Its half goes on, and has to be held though the other board, which is
    // asked first, is silent now.
    if (b == 1) {
      if (now_of(w.look(1, STATE)) == HELD)
        fail("the half of a silent board is held");
      w.silent = 0;
      brief.ends("a board is silent and the other half runs", End::NoAnswer,
                 {-1, -1}, 0);
    }
    right();
  }

  Test{w, programs, whole_script.args, {0.001, 0.0005}}.ends(
      "a run has too little time", End::TooLong);
  right();

  whole_script.ends("the long run", End::Right);
  return 0;
}
