// SPDX-License-Identifier: Apache-2.0
// The host's steps for a design that FireAxe has cut over two boards (issue
// 2406): what has to happen at both boards before FireSim's two programs run,
// while they run, and after. The boards are whatever does `Boards`: two models
// in a simulation, counter/cut_boards.cc, or two boards on a network.
//
// FireSim's driver is a program for one half. So the two are processes of their
// own, started here, and each makes its accesses over a socket (simif_ask.cc),
// one at a time. Between two of them the gates are looked at.
//
// The gate's registers, and why the order is this one, are in cut_gate.rs.
//
// Holding a half resets FireSim's simulator, and NOT the design in it. So each
// script, or whatever a program does first, has to begin with the design's own
// reset, unless the board has just been loaded. Nothing here can look after
// that: without it a run may be called right and begin with what the run before
// has left in the design's registers.
//
// The only user today has both boards in one thread, where nothing moves while
// a step is being made, and `Program` is made for that: its `next` waits for
// the program's next access, for as long as that thinks, and sees neither a
// limit of time nor `stop` there, and no other thread may use the same
// `Program`. How two real boards are served, which do not stand still for each
// other, is open.
#pragma once

#include <array>
#include <cerrno>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <stdexcept>
#include <string>
#include <vector>

#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

#include "ask.h"

namespace cut_run {

// `gate_regs` in cut_gate.rs, and the words for `control`.
constexpr uint32_t GATE = 0x40000000, ID = GATE, CONTROL = GATE + 4,
                   STATE = GATE + 8, LINK = GATE + 12, OPEN = GATE + 20;
constexpr uint32_t HOLD = 0, GO = 1, END = 2;
constexpr uint32_t HELD = 0, RUNNING = 1, BROKEN = 2;
/// What `id` reads at the base, and one more at the other half: cut_netlist.rs.
constexpr uint32_t FIRST_ID = 0x43555400;

inline uint32_t now_of(uint32_t state) { return state & 3; }
inline bool whole(uint32_t state) { return state >> 2 & 1; }
inline bool up(uint32_t link) { return link >> 16 & 1; }
inline bool opened(uint32_t link) { return link >> 17 & 1; }
inline uint32_t session(uint32_t link) { return link & 0xffff; }
/// Why the session before ended.
inline uint32_t reason(uint32_t link) { return link >> 18 & 3; }

/// How a run has ended, which is the host program's exit status.
enum class End {
  /// The base's program has ended by itself and has found all values right,
  /// and no word was lost.
  Right = 0,
  /// It has not, or a program has ended by itself. No word was lost.
  Wrong = 1,
  /// A board has not the half that it should have.
  Misplaced = 3,
  /// The two links were not open in one session in the time for that.
  NoLink = 4,
  /// The link has fallen amid the run. Nothing that was read counts.
  Broken = 5,
  /// The run took longer than it may.
  TooLong = 6,
  /// This program was told to stop.
  Stopped = 7,
  /// A board does not answer, or not as a gate has to: an error for a read, a
  /// half that is not held, or a session that is not ended when told. Or this
  /// host could not start a program.
  NoAnswer = 8,
};

struct Result {
  End end = End::Right;
  std::string why;
  /// What the two programs have ended with, by `Program::ended`; -1 for one
  /// that was not started, or of which nothing is known.
  std::array<int, 2> ended = {-1, -1};
};

/// What `Program::ended` gives for one that was ended here. It is no exit
/// status and no signal, for a program may be killed by others too: a host that
/// is out of memory does that.
constexpr int BY_US = -2;

/// One of FireSim's two programs, and the socket that it asks over.
class Program {
public:
  Program() = default;
  Program(const Program &) = delete;
  Program &operator=(const Program &) = delete;
  ~Program() {
    if (pid > 0)
      ended();
  }

  void start(const std::string &path, std::vector<std::string> args) {
    // An end that a program has of the other one's socket would keep that open.
    int ends[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, ends) != 0)
      throw std::runtime_error("no socket for a program");
    args.insert(args.begin(), path);
    args.push_back("+ask=" + std::to_string(ends[1]));
    std::vector<char *> argv;
    for (std::string &a : args)
      argv.push_back(a.data());
    argv.push_back(nullptr);
    const pid_t child = fork();
    if (child == 0) {
      // In a group of its own, so that Ctrl-C at a terminal comes to the host's
      // program alone, which then ends this one.
      setpgid(0, 0);
      fcntl(ends[1], F_SETFD, 0);
      execv(path.c_str(), argv.data());
      perror(path.c_str());
      _exit(127);
    }
    close(ends[1]);
    if (child < 0) {
      close(ends[0]);
      throw std::runtime_error("no process for a program");
    }
    fd = ends[0];
    pid = child;
  }

  /// Whether it has not been seen to end.
  bool runs() const { return fd >= 0; }
  /// Its next access, which this waits for; false if it has ended.
  bool next(Ask &ask) {
    // A signal may break off the wait, and is no end of the program.
    for (size_t got = 0; got < sizeof ask;) {
      const ssize_t n = recv(fd, reinterpret_cast<char *>(&ask) + got,
                             sizeof ask - got, MSG_WAITALL);
      if (n > 0) {
        got += n;
      } else if (n == 0 || errno != EINTR) {
        leave();
        return false;
      }
    }
    return true;
  }
  /// If it has ended, `next` is what sees that.
  void answer(const Answer &a) {
    for (size_t sent = 0; fd >= 0 && sent < sizeof a;) {
      const ssize_t n = send(fd, reinterpret_cast<const char *>(&a) + sent,
                             sizeof a - sent, MSG_NOSIGNAL);
      if (n > 0)
        sent += n;
      else if (n == 0 || errno != EINTR)
        return;
    }
  }

  /// Ends it if it has not ended, which gives `BY_US`, or gives what it ended
  /// with: its exit status, or 128 and the signal for one that somebody else's
  /// signal has ended. It must have no access under way. One that has just had
  /// an answer may be on its way to its end, so it is given ten seconds to ask
  /// again or to end, whatever limits the run has, and is ended after that.
  int ended() {
    int status = 0;
    pid_t got = 0;
    for (int turn = 0; turn < 1000 && !asks(10); ++turn)
      if ((got = waitpid(pid, &status, WNOHANG)) != 0)
        break;
    const bool by_us = got == 0;
    if (by_us) {
      kill(pid, SIGKILL);
      while ((got = waitpid(pid, &status, 0)) < 0 && errno == EINTR)
        ;
    }
    leave();
    pid = -1;
    if (got < 0)
      return 127;
    // It may have ended by itself just before.
    if (WIFEXITED(status))
      return WEXITSTATUS(status);
    return by_us ? BY_US : 128 + WTERMSIG(status);
  }

private:
  /// Whether it asks for something within so many milliseconds. If its socket
  /// is closed, that is just a wait.
  bool asks(int ms) {
    char any;
    pollfd p = {fd, POLLIN, 0};
    if (poll(&p, 1, ms) <= 0)
      return false;
    const ssize_t n = recv(fd, &any, 1, MSG_PEEK);
    if (n == 0 || (n < 0 && errno != EINTR))
      leave();
    return n > 0;
  }
  void leave() {
    if (fd >= 0)
      close(fd);
    fd = -1;
  }
  int fd = -1;
  pid_t pid = -1;
};

/// The two boards, the base's first. `access` throws a `std::exception` where a
/// board does not answer at all, and so has to give up waiting at some time,
/// for an access of the board's program that is under way too. `ended` does not
/// wait for such a board.
class Boards {
public:
  virtual ~Boards() = default;
  /// An access by this program. It waits for one of the board's program to end.
  virtual Answer access(int b, const Ask &ask) = 0;
  /// Starts the program of a board. Its accesses are made from then on.
  virtual void start(int b, const std::string &path,
                     const std::vector<std::string> &args) = 0;
  virtual bool runs(int b) const = 0;
  /// `Program::ended`, once an access under way is over.
  virtual int ended(int b) = 0;
  /// Lets the programs go on for a little.
  virtual void pause() = 0;
  /// The seconds that have passed.
  virtual double seconds() const = 0;
  /// What the accesses of the run were like, on standard output.
  virtual void tell() const = 0;
};

/// How long the boards may take, in seconds, to open the link and for the run.
struct Limits {
  double link = 10, run = 3600;
};

/// Set by a signal's handler to end the run.
inline volatile std::sig_atomic_t stop = 0;

class Steps {
public:
  Steps(Boards &boards, const Limits &limits) : w(boards), limits(limits) {}

  /// A whole run. After it no program is left behind, and each half is held
  /// whose board answers. So a half may still run on a board that does not. A
  /// board whose `id` is that of no half is read and never written: what is the
  /// gate here may be anything there.
  Result run(const std::array<std::string, 2> &programs,
             const std::vector<std::string> &args) {
    Result r;
    for (int b = 0; b < 2; ++b)
      ours[b] = started[b] = false;
    try {
      r = body(programs, args);
    } catch (const std::exception &e) {
      r = {End::NoAnswer, e.what()};
    }
    for (int b = 0; b < 2; ++b)
      if (started[b]) {
        try {
          r.ended[b] = w.ended(b);
        } catch (const std::exception &e) {
          r.end = End::NoAnswer;
          r.why += std::string("; ") + e.what();
        }
      }
    for (int b = 0; b < 2; ++b)
      if (ours[b]) {
        try {
          hold(b);
        } catch (const std::exception &e) {
          r.end = End::NoAnswer;
          r.why +=
              std::string("; ") + e.what() + ", and its half may still run";
        }
      } else {
        r.why += "; board " + std::to_string(b) + " is left as it was";
      }
    if (started[0])
      w.tell();
    return judged(r);
  }

  /// Both gates and both links, for a message.
  std::string gates() {
    char text[160];
    const uint32_t s[2] = {read(0, STATE), read(1, STATE)};
    const uint32_t l[2] = {read(0, LINK), read(1, LINK)};
    snprintf(text, sizeof text,
             "the gates read %x and %x, the links %x and %x, which ended for "
             "the reasons %u and %u before",
             s[0], s[1], l[0], l[1], reason(l[0]), reason(l[1]));
    return text;
  }

private:
  Result body(const std::array<std::string, 2> &programs,
              const std::vector<std::string> &args) {
    uint32_t id[2] = {};
    // The other board is asked too if one is silent, or its half would be left
    // running if it runs.
    std::string silent;
    for (int b = 0; b < 2; ++b) {
      try {
        id[b] = read(b, ID);
      } catch (const std::exception &e) {
        silent += std::string("; ") + e.what();
      }
      ours[b] = id[b] == FIRST_ID || id[b] == FIRST_ID + 1;
    }
    if (!silent.empty())
      return {End::NoAnswer, silent};
    if (id[0] != FIRST_ID || id[1] != FIRST_ID + 1) {
      char text[100];
      snprintf(text, sizeof text, "the boards read %x and %x, not %x and %x",
               id[0], id[1], FIRST_ID, FIRST_ID + 1);
      return {End::Misplaced, text};
    }
    if (const Result r = open(); r.end != End::Right)
      return r;
    for (int b = 0; b < 2; ++b) {
      w.start(b, programs[b], args);
      started[b] = true;
    }
    return watch();
  }

  /// With what the programs have ended with. One that was not ended here has
  /// seen a wrong value, or something else that it ends for; only the base's
  /// may end well, with 0, and without that no run is right. Of a run that was
  /// broken this tells too if a program had ended by itself, before the link
  /// fell or after it.
  static Result judged(Result r) {
    const bool base = r.ended[0] >= 0, half = r.ended[1] >= 0;
    std::string why;
    if (base && r.ended[0] != 0)
      why += "; the base's program has ended by itself, with " +
             std::to_string(r.ended[0]);
    if (half)
      why += "; the half's program has ended by itself, with " +
             std::to_string(r.ended[1]);
    if (r.end == End::Right && !base)
      why += "; the base's program has not come to its end";
    if (r.end == End::Right && !why.empty())
      r.end = End::Wrong;
    r.why += why;
    if (r.why.rfind("; ", 0) == 0)
      r.why.erase(0, 2);
    return r;
  }

  /// Up to a start of both halves. Until the programs run nothing is lost by
  /// beginning again, and that is done if the link falls on the way. Where a
  /// gate has not heard of the fall yet, it takes its start, and `watch` finds
  /// the run broken.
  ///
  /// A run has a session of its own, or words of the one before could come into
  /// it. So whatever session there is, is ended first, at one board, whose link
  /// stays down until its half is held.
  Result open() {
    const double until = w.seconds() + limits.link;
    for (;;) {
      hold(1);
      if (!write(0, CONTROL, END))
        throw std::runtime_error("the session is not ended");
      uint32_t link[2] = {}, told[2] = {NONE, NONE};
      do {
        if (const Result r = look(link, until); r.end != End::Right)
          return r;
      } while (up(link[0]) || up(link[1]));
      hold(0);
      do {
        if (const Result r = look(link, until); r.end != End::Right)
          return r;
        // The session may be another one between this look and the write, and
        // then its number is told anew. It is told once, unless it is refused.
        if (!up(link[0]) || !up(link[1]) ||
            session(link[0]) != session(link[1])) {
          told[0] = told[1] = NONE;
          continue;
        }
        for (int b = 0; b < 2; ++b)
          if (told[b] != session(link[b]) && write(b, OPEN, session(link[b])))
            told[b] = session(link[b]);
      } while (!(up(link[0]) && up(link[1]) && opened(link[0]) &&
                 opened(link[1]) && session(link[0]) == session(link[1])));
      if (write(0, CONTROL, GO) && write(1, CONTROL, GO)) {
        printf("session %u is open and both halves run\n", session(link[0]));
        return {End::Right, ""};
      }
    }
  }

  /// A look at both links, in a while, or why there is to be none.
  Result look(uint32_t (&link)[2], double until) {
    if (stop)
      return {End::Stopped, "told to stop before the run"};
    if (w.seconds() > until)
      return {End::NoLink, "no open link in time: " + gates()};
    w.pause();
    for (int b = 0; b < 2; ++b)
      link[b] = read(b, LINK);
    return {End::Right, ""};
  }

  /// Until the base's program has ended, or the run has.
  Result watch() {
    const double until = w.seconds() + limits.run;
    for (bool last = false;;) {
      // A program that has ended is seen before the gates are read, so the
      // gates have been whole for all that it has read.
      last = !w.runs(0) || !w.runs(1);
      for (int b = 0; b < 2; ++b)
        if (const uint32_t s = read(b, STATE);
            now_of(s) != RUNNING || !whole(s))
          return {End::Broken, "the link has fallen amid the run, seen at "
                               "board " +
                                   std::to_string(b) + ": " + gates()};
      if (last)
        return {End::Right, ""};
      if (stop)
        return {End::Stopped, "told to stop amid the run"};
      if (w.seconds() > until)
        return {End::TooLong, "the run takes too long: " + gates()};
      w.pause();
    }
  }

  /// More than a session's number can be.
  static constexpr uint32_t NONE = 1 << 16;

  void hold(int b) {
    if (!write(b, CONTROL, HOLD) || now_of(read(b, STATE)) != HELD)
      throw std::runtime_error("the half on board " + std::to_string(b) +
                               " is not held");
  }
  uint32_t read(int b, uint32_t addr) {
    const Answer a = w.access(b, {0, addr, 0});
    if (a.resp != 0)
      throw std::runtime_error("an error for a read at board " +
                               std::to_string(b));
    return a.data;
  }
  /// Whether it was taken.
  bool write(int b, uint32_t addr, uint32_t data) {
    return w.access(b, {1, addr, data}).resp == 0;
  }

  Boards &w;
  const Limits limits;
  /// The boards that have a half, and the programs that were started.
  bool ours[2] = {}, started[2] = {};
};

} // namespace cut_run
