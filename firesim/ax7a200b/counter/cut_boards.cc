// SPDX-License-Identifier: Apache-2.0
// Two boards, each with its half of a design that FireAxe has cut and all that
// stands beside it there (issue 2387), as Verilog, and the cable between them:
//
//   cut_boards <base driver> <half driver> [for both drivers]
//
// A board is cut_half.v: FireSim's own half and `cut_side`, joined by wires.
// It has three clocks: its host's at 50 MHz, its own at 125, and the other
// board's, by which the line comes. The two boards' crystals are not quite the
// same, as on a desk. The transceivers and the cable are a delay.
//
// FireSim's two programs are processes of their own and speak to their boards
// by simif_ask.cc. A program thinks in no time: a board's host clock stands
// still until it has asked for something, so a run is the same each time.
//
// What is done is what a host does:
//
//  1. Power on, tell the boards apart, and open the link's first session.
//  2. Start both halves and their programs. Amid the run the cable is pulled.
//     Both gates have to say that the run is broken, and a half that is broken
//     still answers. Neither program may have ended by then: it would have
//     seen a wrong value, and a gate is there so that none is seen.
//  3. Hold both halves and plug the cable in, or the other way round, so that
//     the link is in its next session before the halves are held. Open the
//     session, start again, and pull the cable once more, eight times in all,
//     each time at another moment.
//  4. Amid them comes a run that the host ends by itself, with the cable in:
//     it ends the session at one board, and the gates have to clear what is
//     under way.
//  5. Run the script to its end.
//
// Where the base waits for its program, the other half's word for the next
// cycle has come and lies in FireSim's queue there. That is most of the time,
// and only the half's reset takes it out.
//
// Every value is compared by the program, so a word left over from a run before
// would be seen: each value after it would be a cycle late. It ends with 0 if
// all of that is so.
//
// Holding a half resets its simulator, and not the design in it: the design's
// registers keep what the run before has left there. So the script begins with
// a reset of the design, as any program has to that is not the first since the
// board was loaded.
//
// The longest time that an access to a simulator took is printed for each run.
// The control port's own limit has to be longer; cut_netlist.rs says what such
// an access can wait for.
//
// A pulled cable is silence here. A real one gives wrong characters first, and
// the link's own tests, lib/parts/src/boardlink/tests.rs, have those.
#include <cinttypes>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

#include "Vcut_half_base.h"
#include "Vcut_half_half.h"
#include "ask.h"
#include "verilated.h"

double sc_time_stamp() { return 0; }

namespace {

// The gate's registers, `gate_regs` in cut_gate.rs.
constexpr uint32_t GATE = 0x40000000, ID = GATE, CONTROL = GATE + 4,
                   STATE = GATE + 8, LINK = GATE + 12, OPEN = GATE + 20;
constexpr uint32_t HOLD = 0, GO = 1, END = 2;
constexpr uint32_t HELD = 0, RUNNING = 1, BROKEN = 2;
uint32_t now_of(uint32_t state) { return state & 3; }
bool whole(uint32_t state) { return state >> 2 & 1; }
bool up(uint32_t link) { return link >> 16 & 1; }
bool opened(uint32_t link) { return link >> 17 & 1; }
uint32_t session(uint32_t link) { return link & 0xffff; }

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
  int fd = -1;
  pid_t pid = -1;
  unsigned idle = 0;
  uint32_t lfsr = 0xace1;
  /// The accesses of the program to the simulator, and the longest.
  uint64_t count = 0, longest = 0;
  Ask slowest = {};
};

class World {
public:
  World() {
    board[0] = std::make_unique<BoardOf<Vcut_half_base>>();
    board[1] = std::make_unique<BoardOf<Vcut_half_half>>();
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

  /// An access of our own, which waits for one of the program's to end.
  Answer access(int b, const Ask &ask) {
    Host &h = host[b];
    h.want = ask;
    h.wanted = true;
    h.done = false;
    for (const uint64_t from = clocks; !h.done; step())
      if (clocks - from > PATIENCE)
        fail("board " + std::to_string(b) + " does not answer");
    return h.said;
  }
  uint32_t read(int b, uint32_t addr) {
    const Answer a = access(b, {0, addr, 0});
    if (a.resp != 0)
      fail("an error for a read");
    return a.data;
  }
  bool write(int b, uint32_t addr, uint32_t data) {
    return access(b, {1, addr, data}).resp == 0;
  }
  void until(const char *what, const std::function<bool()> &is) {
    for (const uint64_t from = clocks; !is();)
      if (clocks - from > MOST)
        fail(std::string("never: ") + what);
  }

  void start(int b, const char *program, std::vector<std::string> args) {
    int ends[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends) != 0)
      fail("no socket");
    args.insert(args.begin(), program);
    args.push_back("+ask=" + std::to_string(ends[1]));
    std::vector<char *> argv;
    for (std::string &a : args)
      argv.push_back(a.data());
    argv.push_back(nullptr);
    const pid_t pid = fork();
    if (pid == 0) {
      close(ends[0]);
      // Or this one would not see the other program's end.
      if (host[1 - b].fd >= 0)
        close(host[1 - b].fd);
      execv(program, argv.data());
      perror(program);
      _exit(127);
    }
    close(ends[1]);
    if (pid < 0)
      fail("no process");
    Host &h = host[b];
    h.fd = ends[0];
    h.pid = pid;
    h.idle = 0;
    h.count = h.longest = 0;
    h.slowest = {};
  }
  bool runs(int b) const { return host[b].fd >= 0; }
  /// Ends a program that has not ended, and gives what it ended with. One that
  /// has just had an answer may be on its way to its end: so it has to ask
  /// again first, or close its socket.
  int ended(int b) {
    Host &h = host[b];
    while (h.busy)
      step();
    char any;
    if (h.fd >= 0 && recv(h.fd, &any, 1, MSG_PEEK) <= 0) {
      close(h.fd);
      h.fd = -1;
    }
    if (h.fd >= 0) {
      kill(h.pid, SIGKILL);
      close(h.fd);
      h.fd = -1;
    }
    int status = 0;
    if (waitpid(h.pid, &status, 0) != h.pid)
      fail("no end of a program");
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
  }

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
    clocks += b == 0;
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
      next(h, ticks[b]);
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
    if (h.fd >= 0)
      send(h.fd, &a, sizeof a, MSG_NOSIGNAL);
    // A few clocks without an access, and once in some 64 a few hundred, as
    // in simif_verilated.cc.
    h.lfsr = (h.lfsr >> 1) ^ (-(h.lfsr & 1u) & 0xb400u);
    h.idle = (h.lfsr & 0x3f) == 0 ? 200 + (h.lfsr >> 8) : h.lfsr & 7;
  }

  void next(Host &h, uint64_t now) {
    h.ours = h.wanted;
    if (h.wanted) {
      h.ask = h.want;
      h.wanted = false;
    } else if (h.fd < 0) {
      return;
    } else if (h.idle != 0) {
      --h.idle;
      return;
    } else if (recv(h.fd, &h.ask, sizeof h.ask, MSG_WAITALL) != sizeof h.ask) {
      close(h.fd);
      h.fd = -1;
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

/// Both gates and both links, for a message.
std::string gates(World &w) {
  char text[120];
  const uint32_t s[2] = {w.read(0, STATE), w.read(1, STATE)};
  const uint32_t l[2] = {w.read(0, LINK), w.read(1, LINK)};
  snprintf(text, sizeof text, "the gates are %x and %x, the links %x and %x",
           s[0], s[1], l[0], l[1]);
  return text;
}

void longest(const World &w) {
  for (int b = 0; b < 2; ++b) {
    const Host &h = w.host[b];
    printf("  board %d: the longest of %" PRIu64 " accesses took %" PRIu64
           " host clocks, a %s at 0x%x\n",
           b, h.count, h.longest, h.slowest.write ? "write" : "read",
           h.slowest.addr);
  }
}

void hold(World &w) {
  for (int b = 0; b < 2; ++b) {
    if (!w.write(b, CONTROL, HOLD))
      fail("no hold");
    if (const uint32_t s = w.read(b, STATE); now_of(s) != HELD || whole(s))
      fail("not held, or called whole");
    // A half in reset has no control port.
    if (w.access(b, {0, 0, 0}).resp == 0)
      fail("a half that is held has answered");
  }
}

/// Whether a gate says that its run is broken, and then not `whole` any more.
bool is_broken(World &w, int b) {
  const uint32_t s = w.read(b, STATE);
  if (now_of(s) == BROKEN && whole(s))
    fail("a broken run is called whole");
  return now_of(s) == BROKEN;
}

/// Ends both programs amid their run. One that has ended by itself has seen a
/// wrong value, or its script is too short.
void end_programs(World &w) {
  for (int b = 0; b < 2; ++b)
    if (const int got = w.ended(b); got != 128 + SIGKILL)
      fail("the program of half " + std::to_string(b) +
           " has ended amid its run, with " + std::to_string(got));
}

/// Waits for so many accesses of the base's program.
void accesses(World &w, uint64_t n) {
  w.until("accesses in the run", [&] {
    w.run(1);
    return (w.host[0].count > n && w.host[1].count > 0) || !w.runs(0) ||
           !w.runs(1);
  });
}

/// Amid a run the host ends the session at one board. The other board's link
/// hears of it, and its gate calls that a break.
void ends(World &w) {
  accesses(w, 1000);
  for (int b = 0; b < 2; ++b)
    if (const uint32_t s = w.read(b, STATE); now_of(s) != RUNNING || !whole(s))
      fail("a run is not whole: " + gates(w));
  end_programs(w);
  if (!w.write(0, CONTROL, END))
    fail("the session is not ended");
  w.until("the other gate hears of the end", [&] { return is_broken(w, 1); });
  // The ended link stays down until its half is held.
  w.until("both links down",
          [&] { return !up(w.read(0, LINK)) && !up(w.read(1, LINK)); });
  printf("the host has ended the session\n");
}

/// Amid a run the cable is pulled, so many clocks after so many accesses of
/// the base's program, and both gates have to say so.
void broken(World &w, uint64_t n, uint64_t clocks) {
  accesses(w, n);
  w.run(clocks);
  w.cut = true;
  w.until("both broken", [&] { return is_broken(w, 0) && is_broken(w, 1); });
  // The gates know it some clocks before the links' own status.
  w.until("both links down",
          [&] { return !up(w.read(0, LINK)) && !up(w.read(1, LINK)); });
  for (int b = 0; b < 2; ++b)
    w.read(b, 0);
  end_programs(w);
  printf("the cable is pulled and both gates say so\n");
  longest(w);
}

/// The host's order, up to a run at both, and the two programs.
void start(World &w, const char *const *programs,
           const std::vector<std::string> &args) {
  hold(w);
  // The session may be another one between the look and the write, and then its
  // number has to be told anew. A number is told once, unless it is refused.
  uint32_t link[2] = {}, told[2] = {};
  w.until("both open in one session", [&] {
    for (int b = 0; b < 2; ++b)
      link[b] = w.read(b, LINK);
    if (!up(link[0]) || !up(link[1]) || session(link[0]) != session(link[1])) {
      told[0] = told[1] = 0;
      return false;
    }
    for (int b = 0; b < 2; ++b)
      if (told[b] != session(link[b]) && w.write(b, OPEN, session(link[b])))
        told[b] = session(link[b]);
    return opened(link[0]) && opened(link[1]);
  });
  for (int b = 0; b < 2; ++b) {
    if (!w.write(b, CONTROL, GO))
      fail("no start");
    if (const uint32_t s = w.read(b, STATE); now_of(s) != RUNNING || !whole(s))
      fail("started, and not running whole: " + gates(w));
  }
  printf("session %u is open and both halves run\n", session(link[0]));
  for (int b = 0; b < 2; ++b)
    w.start(b, programs[b], args);
}

} // namespace

int main(int argc, char **argv) {
  if (argc < 3) {
    fprintf(stderr, "usage: cut_boards <base driver> <half driver> "
                    "[for both drivers]\n");
    return 2;
  }
  setvbuf(stdout, nullptr, _IOLBF, 0);
  const std::vector<std::string> args(argv + 3, argv + argc);
  World w;
  for (uint32_t b = 0; b < 2; ++b)
    if (w.read(b, ID) != 0x43555400 + b)
      fail("another half on board " + std::to_string(b));

  const char *const programs[2] = {argv[1], argv[2]};
  for (unsigned k = 0; k < 8; ++k) {
    if (k == 4) {
      start(w, programs, args);
      ends(w);
    }
    // Well after the programs' own beginning, and before the script's end.
    start(w, programs, args);
    broken(w, 600 + 101 * k, 7 * k);
    // Held before the cable is back, and after.
    const bool held_first = k % 2 == 0;
    if (held_first)
      hold(w);
    w.cut = false;
    if (!held_first) {
      w.until("the link's next session",
              [&] { return up(w.read(0, LINK)) && up(w.read(1, LINK)); });
      for (int b = 0; b < 2; ++b)
        if (!is_broken(w, b))
          fail("a run has left its break by itself");
    }
  }

  start(w, programs, args);
  const uint64_t from = w.clocks;
  while (w.runs(0) && w.runs(1)) {
    w.run(1000);
    if (w.clocks - from > 20'000'000)
      fail("no end of the last run: " + gates(w));
  }
  if (w.runs(0))
    fail("the half's program has ended before the base's: " + gates(w));
  for (int b = 0; b < 2; ++b)
    if (const uint32_t s = w.read(b, STATE); now_of(s) != RUNNING || !whole(s))
      fail("the last run is not whole: " + gates(w));
  const int got = w.ended(0);
  if (const int half = w.ended(1); half != 128 + SIGKILL)
    fail("the half's program has ended too, with " + std::to_string(half));
  longest(w);
  printf("the last run took %" PRIu64 " host clocks\n", w.clocks - from);
  if (got != 0)
    fail("in the last run the base's program ended with " +
         std::to_string(got));
  return 0;
}
