// SPDX-License-Identifier: Apache-2.0
//
// FireSim's host link to the AX7A200B over Ethernet (issue 1931).
//
// FireSim's driver reaches the FPGA through its platform file: 32-bit
// register reads and writes on the simulator's AXI4-Lite control port,
// and, for designs that have them, CPU-managed streams on a 128-bit
// AXI4 port. The published platforms carry those over PCIe. This one
// carries them over raw Ethernet frames, one ask per frame and one
// answer back for each:
//
// - the registers to the board's HostLink and LiteMaster
//   (lib/parts/src/remote/host.rs, issue 1931), in RemoteLink's frame:
//   type 0x88b5, kind 0x02 asking and 0x82 answering;
// - the streams to its StreamLink and BeatMaster
//   (lib/parts/src/remote/stream.rs, issue 1984), one 16-byte beat per
//   frame: type 0x88b6, kind 0x03 asking and 0x83 answering.
//
// eth_frame.h lays out both.
//
// A lost frame is sent again with the same tag, and the board answers
// a repeat from what it kept rather than performing it twice. Each path
// keeps its own tag.
//
// On the control path, the board performs an ask only when its tag
// follows the last one it performed, so register writes need not wait
// for their answers: up to +window of them are in flight, and
// eth_window.h sends them again from the first one lost (issue 2019).
// A read waits for the writes before it. The first ask is a read of a
// plain register, under a random tag, and the tags go on from the tag
// its answer carries, whatever the board performed last. A bridge from
// before 2019 does not name the ask it answers, and then each write
// waits for its answer, as before.
//
// The stream path waits for each beat's answer. Its first ask is a
// no-op under a random tag, sent at the first stream access so a design
// without streams never asks for one. Whatever the board last kept,
// every tag after it differs from it. The control path's writes in
// flight are answered before each beat goes.
//
// Before all of that, the driver sends a reset frame (issue 2007).
// FireSim expects a fresh simulator for each run: a run that ends leaves
// its step unfinished, and the fourth run on one simulator would wait
// for ever on its first STEP write. The Rocket design's board resets
// the simulator and the link on the frame, and its memory calibrates
// again, so the first ask waits up to five seconds for an answer. A
// design without the reset unit ignores the frame.
//
// Plusargs:
//   +iface=<name>        the interface cabled to the board (required)
//   +device=<n>          the design's device number (default 5)
//   +timeout_ms=<n>      how long to wait for an answer (default 20)
//   +retries=<n>         how many times to send an ask (default 50)
//   +window=<n>          register writes in flight, 1 to 128 (default 32)
//   +drop=<n>            before the run, send n long frames in a row that
//                        the board cannot all take, up to 1000, and print how
//                        many it counts as dropped (default 0, none)
//   +eth_log=<file>      log every register frame sent, every read's
//                        word, every stream beat, and a stop on the
//                        register path to <file>, one line each
//                        (issue 2007)
//
// The raw socket needs CAP_NET_RAW: root, or this binary given it with
// `setcap cap_net_raw+ep`.

#include <arpa/inet.h>
#include <net/if.h>
#include <netpacket/packet.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <random>
#include <string>
#include <thread>
#include <vector>

#include "bridges/cpu_managed_stream.h"
#include "core/simif.h"
#include "board_counts.h"
#include "eth_frame.h"
#include "eth_window.h"

namespace {

using namespace eth_frame;

std::string plusarg(const std::vector<std::string> &args,
                    const std::string &name,
                    const std::string &dflt) {
  const std::string key = "+" + name + "=";
  for (const auto &a : args) {
    if (a.rfind(key, 0) == 0) {
      return a.substr(key.size());
    }
  }
  return dflt;
}

// A whole-number plusarg in [lo, hi]; anything else stops the driver.
int plusint(const std::vector<std::string> &args, const std::string &name,
            int dflt, int lo, int hi) {
  const std::string v = plusarg(args, name, std::to_string(dflt));
  char *end = nullptr;
  const long n = strtol(v.c_str(), &end, 10);
  if (v.empty() || *end != '\0' || n < lo || n > hi) {
    fprintf(stderr, "simif_ax7a200b_eth: +%s=%s is not a number from %d to %d\n",
            name.c_str(), v.c_str(), lo, hi);
    exit(1);
  }
  return static_cast<int>(n);
}

[[noreturn]] void die(const char *what) {
  fprintf(stderr, "simif_ax7a200b_eth: %s: %s\n", what, strerror(errno));
  exit(1);
}

} // namespace

class simif_ax7a200b_eth_t final : public simif_t,
                                   public CPUManagedStreamIO {
public:
  simif_ax7a200b_eth_t(const TargetConfig &config,
                       const std::vector<std::string> &args);
  ~simif_ax7a200b_eth_t() override;

  void write(size_t addr, uint32_t data) override;
  uint32_t read(size_t addr) override;

  CPUManagedStreamIO &get_cpu_managed_stream_io() override { return *this; }

private:
  uint32_t mmio_read(size_t addr) override { return read(addr); }
  size_t
  cpu_managed_axi4_write(size_t addr, const char *data, size_t size) override;
  size_t cpu_managed_axi4_read(size_t addr, char *data, size_t size) override;
  uint64_t get_beat_bytes() const override { return BEAT_BYTES; }

  // Sends the reset frame, which gets no answer.
  void send_reset();
  // Sends `n` long frames in a row, which the board drops some of and
  // answers none of, and prints what it counted.
  void drop_some(int n);
  // Opens a raw socket for one EtherType, bound to the interface.
  int open_socket(uint16_t type);
  // Sends the frame `f` on `sock` and resends it until `answered` takes
  // an answer from a frame that came in, or the tries run out.
  template <typename Answered>
  void exchange(int sock, const uint8_t *f, Answered answered,
                const char *what, uint64_t addr);
  // Waits up to `ms` for an answer to a register ask from this device.
  bool receive_answer(int ms, Answer *a);
  // One beat on the stream port. Returns the beat a read read in `out`.
  void beat(uint8_t flags, uint64_t addr, const uint8_t in[BEAT_BYTES],
            uint16_t strb, uint8_t out[BEAT_BYTES]);
  // Sends the stream path's first ask, once.
  void start_streams();
  // The board's own registers, or none on a bitstream without them.
  board_counts::Counts read_board_counts();
  // Seconds since the driver started, for the log.
  double since_start() const;

  FILE *log = nullptr;
  // What the board had lost when the run began.
  board_counts::Counts lost_before;
  std::chrono::steady_clock::time_point start =
      std::chrono::steady_clock::now();

  int fd = -1;
  int sfd = -1;
  bool streams_ready = false;
  // An ask has failed, and the run with it. The driver's object is global,
  // so its destructor runs at exit() too, and must not ask again then.
  bool stopped = false;
  uint8_t stag = 0;
  int ifindex = 0;
  uint8_t mac[6] = {0x02, 0, 0, 0, 0, 0x10};
  uint8_t device = 5;
  int timeout_ms = 20;
  int retries = 50;
  int window = 32;
  uint64_t resends = 0;
  std::unique_ptr<AskWindow> asks;
};

simif_ax7a200b_eth_t::simif_ax7a200b_eth_t(
    const TargetConfig &config, const std::vector<std::string> &args)
    : simif_t(config) {
  const std::string iface = plusarg(args, "iface", "");
  if (iface.empty() || iface.size() >= IFNAMSIZ) {
    fprintf(stderr,
            "simif_ax7a200b_eth: give +iface=<interface>, at most %d "
            "characters\n",
            IFNAMSIZ - 1);
    exit(1);
  }
  device = static_cast<uint8_t>(plusint(args, "device", 5, 0, 255));
  timeout_ms = plusint(args, "timeout_ms", 20, 1, 60000);
  retries = plusint(args, "retries", 50, 1, 1000000);
  window = plusint(args, "window", 32, 1, 128);
  const int drop = plusint(args, "drop", 0, 0, 1000);
  const std::string log_name = plusarg(args, "eth_log", "");
  if (!log_name.empty()) {
    log = fopen(log_name.c_str(), "w");
    if (!log) {
      die("+eth_log");
    }
    // Line by line, so a run that hangs keeps its log up to the hang.
    setvbuf(log, nullptr, _IOLBF, 0);
  }

  fd = socket(AF_PACKET, SOCK_RAW, htons(ETHERTYPE));
  if (fd < 0) {
    die("raw socket (needs cap_net_raw)");
  }
  struct ifreq ifr = {};
  strncpy(ifr.ifr_name, iface.c_str(), IFNAMSIZ - 1);
  if (ioctl(fd, SIOCGIFINDEX, &ifr) < 0) {
    die("interface index");
  }
  ifindex = ifr.ifr_ifindex;
  if (ioctl(fd, SIOCGIFHWADDR, &ifr) == 0) {
    memcpy(mac, ifr.ifr_hwaddr.sa_data, 6);
  }
  close(fd);
  fd = open_socket(ETHERTYPE);
  sfd = open_socket(ETHERTYPE_STREAM);
  // The first ask is a read nothing depends on, under a random tag. The
  // board performs it if it has performed nothing since its reset, or
  // if the tag happens to follow its last; otherwise it answers from
  // what it kept. Either way the answer's tag is the board's last, and
  // the asks after it count on from there. Address 0 is a plain
  // register that reading does nothing to: GCD's simulation master's
  // INIT_DONE, and the Rocket design's block device's read_latency
  // (FireSim-generated.const.h).
  //
  // After a reset the link answers once the memory has calibrated
  // again: hence the longer wait for the first answer.
  send_reset();
  struct sockaddr_ll to = {};
  to.sll_family = AF_PACKET;
  to.sll_ifindex = ifindex;
  to.sll_halen = 6;
  to_board(to.sll_addr, device);
  asks = std::make_unique<AskWindow>(
      mac, device, window, timeout_ms, retries,
      [this, to](const uint8_t *f) {
        if (sendto(fd, f, MIN_FRAME, 0,
                   reinterpret_cast<const struct sockaddr *>(&to),
                   sizeof(to)) < 0) {
          die("send");
        }
        if (log) {
          // Time, C for control, W or R, address, word, and tag.
          const uint32_t addr = (uint32_t(f[18]) << 24) |
                                (uint32_t(f[19]) << 16) |
                                (uint32_t(f[20]) << 8) | f[21];
          const uint32_t data = (uint32_t(f[22]) << 24) |
                                (uint32_t(f[23]) << 16) |
                                (uint32_t(f[24]) << 8) | f[25];
          fprintf(log, "%.6f C %c %08x %08x %u\n", since_start(),
                  f[17] ? 'W' : 'R', addr, data, f[16]);
        }
      },
      [this](int ms, Answer *a) { return receive_answer(ms, a); },
      [this](const std::string &why) {
        if (log) {
          fprintf(log, "%.6f stop %s\n", since_start(), why.c_str());
        }
        fprintf(stderr, "simif_ax7a200b_eth: %s\n", why.c_str());
        stopped = true;
        exit(1);
      });
  // Not zero: a bridge from before issue 2019 leaves the answer's byte
  // 18 at zero, and a nonzero tag there says this one names its ask.
  uint8_t first = 0;
  while (first == 0) {
    first = static_cast<uint8_t>(std::random_device{}());
  }
  const Answer a = asks->start(first, 0, std::max(5000, timeout_ms));
  if (log) {
    fprintf(log, "%.6f first tag %u answered as %u, word %08x\n",
            since_start(), first, a.tag, a.data);
  }
  if (!asks->echoes()) {
    fprintf(stdout,
            "simif_ax7a200b_eth: the board's bridge is from before issue "
            "2019, so each write waits for its answer\n");
  }
  fprintf(stdout,
          "simif_ax7a200b_eth: device %u on %s, answering\n",
          device,
          iface.c_str());
  lost_before = read_board_counts();
  const std::string earlier = board_counts::earlier(lost_before);
  if (!earlier.empty()) {
    fprintf(stdout, "simif_ax7a200b_eth: %s\n", earlier.c_str());
  }
  if (drop) {
    drop_some(drop);
  }
}

simif_ax7a200b_eth_t::~simif_ax7a200b_eth_t() {
  if (asks) {
    if (!stopped) {
      asks->flush();
      // A bitstream without the counts is not asked a second time.
      const board_counts::Counts now = lost_before.there
                                           ? read_board_counts()
                                           : board_counts::Counts();
      fprintf(stdout, "simif_ax7a200b_eth: %s\n",
              board_counts::report(lost_before, now).c_str());
    } else if (lost_before.there) {
      fprintf(stdout,
              "simif_ax7a200b_eth: an ask failed, so what the board dropped "
              "in this run was not read; the next run includes it in what it "
              "prints at its start\n");
    }
    resends += asks->resends;
    if (asks->first_tries) {
      fprintf(stdout,
              "simif_ax7a200b_eth: the first ask went %lu times more while "
              "the memory calibrated\n",
              static_cast<unsigned long>(asks->first_tries));
    }
  }
  if (resends) {
    fprintf(stdout, "simif_ax7a200b_eth: %lu asks sent again\n",
            static_cast<unsigned long>(resends));
  }
  // What each socket received and dropped for want of room in its
  // receive buffer, so a run with asks sent again shows whether the
  // answers were lost here rather than on the wire or the board (issue
  // 2026). Reading the counts also clears them.
  const struct {
    int sock;
    const char *what;
  } socks[] = {{fd, "control"}, {sfd, "stream"}};
  for (const auto &k : socks) {
    // The kernel's struct tpacket_stats, from <linux/if_packet.h>, which
    // clashes with <netpacket/packet.h>.
    struct {
      unsigned int tp_packets;
      unsigned int tp_drops;
    } st = {};
    socklen_t len = sizeof(st);
    int buf = 0;
    socklen_t blen = sizeof(buf);
    if (k.sock >= 0 &&
        getsockopt(k.sock, SOL_PACKET, PACKET_STATISTICS, &st, &len) == 0 &&
        getsockopt(k.sock, SOL_SOCKET, SO_RCVBUF, &buf, &blen) == 0) {
      // The kernel counts the dropped frames among those it saw.
      fprintf(stdout,
              "simif_ax7a200b_eth: %s socket saw %u frames and dropped %u "
              "of them (receive buffer %d bytes)\n",
              k.what, st.tp_packets, st.tp_drops, buf);
    }
  }
  if (fd >= 0) {
    close(fd);
  }
  if (sfd >= 0) {
    close(sfd);
  }
  if (log) {
    fclose(log);
  }
}

board_counts::Counts simif_ax7a200b_eth_t::read_board_counts() {
  return board_counts::read_counts([this](uint32_t a) { return read(a); });
}

double simif_ax7a200b_eth_t::since_start() const {
  return std::chrono::duration<double>(std::chrono::steady_clock::now() -
                                       start)
      .count();
}

void simif_ax7a200b_eth_t::send_reset() {
  uint8_t f[MIN_FRAME];
  encode_reset(f, mac, device);
  // Three times, since nothing answers it: one lost frame would leave
  // the run on the simulator the last run left. The three arrive within
  // microseconds, and a second reset while the first holds is harmless.
  struct sockaddr_ll to = {};
  to.sll_family = AF_PACKET;
  to.sll_ifindex = ifindex;
  to.sll_halen = 6;
  to_board(to.sll_addr, device);
  for (int i = 0; i < 3; i++) {
    if (sendto(fd, f, MIN_FRAME, 0,
               reinterpret_cast<struct sockaddr *>(&to), sizeof(to)) < 0) {
      die("send");
    }
  }
  if (log) {
    fprintf(log, "%.6f reset\n", since_start());
  }
  // The reset takes the link within microseconds; an ask sent before
  // it could be answered, and the asks after it lost to the reset.
  std::this_thread::sleep_for(std::chrono::milliseconds(10));
}

void simif_ax7a200b_eth_t::drop_some(int n) {
  if (!lost_before.there) {
    fprintf(stderr, "simif_ax7a200b_eth: +drop needs a bitstream that counts "
                    "the frames it loses\n");
    exit(1);
  }
  uint8_t f[LONG_FRAME];
  encode_long(f, mac, device);
  struct sockaddr_ll to = {};
  to.sll_family = AF_PACKET;
  to.sll_ifindex = ifindex;
  to.sll_halen = 6;
  to_board(to.sll_addr, device);
  for (int i = 0; i < n; i++) {
    if (sendto(fd, f, LONG_FRAME, 0,
               reinterpret_cast<struct sockaddr *>(&to), sizeof(to)) < 0) {
      die("send");
    }
  }
  if (log) {
    fprintf(log, "%.6f sent %d long frames\n", since_start(), n);
  }
  // A thousand take 12 ms on the wire.
  std::this_thread::sleep_for(std::chrono::milliseconds(50));
  const board_counts::Counts now = read_board_counts();
  fprintf(stdout, "simif_ax7a200b_eth: %s\n",
          board_counts::on_purpose(lost_before, now, n).c_str());
  // So the line at the end is about the run alone. Counts that could not be
  // read are none to begin from.
  if (now.there) {
    lost_before = now;
  }
}

int simif_ax7a200b_eth_t::open_socket(uint16_t type) {
  const int s = socket(AF_PACKET, SOCK_RAW, htons(type));
  if (s < 0) {
    die("raw socket (needs cap_net_raw)");
  }
  struct sockaddr_ll sll = {};
  sll.sll_family = AF_PACKET;
  sll.sll_protocol = htons(type);
  sll.sll_ifindex = ifindex;
  if (bind(s, reinterpret_cast<struct sockaddr *>(&sll), sizeof(sll)) < 0) {
    die("bind");
  }
  return s;
}

template <typename Answered>
void simif_ax7a200b_eth_t::exchange(int sock, const uint8_t *f,
                                    Answered answered, const char *what,
                                    uint64_t addr) {
  struct sockaddr_ll to = {};
  to.sll_family = AF_PACKET;
  to.sll_ifindex = ifindex;
  to.sll_halen = 6;
  to_board(to.sll_addr, device);

  for (int attempt = 0; attempt < retries; attempt++) {
    if (attempt) {
      resends++;
      if (log) {
        fprintf(log, "%.6f again %s %llx\n", since_start(), what,
                static_cast<unsigned long long>(addr));
      }
    }
    if (sendto(sock, f, MIN_FRAME, 0,
               reinterpret_cast<struct sockaddr *>(&to), sizeof(to)) < 0) {
      die("send");
    }
    const auto until = std::chrono::steady_clock::now() +
                       std::chrono::milliseconds(timeout_ms);
    for (;;) {
      const auto left = std::chrono::duration_cast<std::chrono::milliseconds>(
                            until - std::chrono::steady_clock::now())
                            .count();
      if (left <= 0) {
        break;
      }
      struct pollfd p = {sock, POLLIN, 0};
      const int r = poll(&p, 1, static_cast<int>(left));
      if (r < 0 && errno != EINTR) {
        die("poll");
      }
      if (r <= 0) {
        continue; // interrupted, or the wait ran out: checked above
      }
      uint8_t in[1600];
      struct sockaddr_ll from = {};
      socklen_t fl = sizeof(from);
      ssize_t n = recvfrom(sock, in, sizeof(in), 0,
                           reinterpret_cast<struct sockaddr *>(&from), &fl);
      if (n < 0 || from.sll_pkttype == PACKET_OUTGOING) {
        continue;
      }
      if (answered(in, static_cast<size_t>(n))) {
        return;
      }
    }
  }
  if (log) {
    fprintf(log, "%.6f none %s %llx\n", since_start(), what,
            static_cast<unsigned long long>(addr));
  }
  fprintf(stderr,
          "simif_ax7a200b_eth: no answer to a %s at 0x%llx after %d tries\n",
          what,
          static_cast<unsigned long long>(addr),
          retries);
  stopped = true;
  exit(1);
}

bool simif_ax7a200b_eth_t::receive_answer(int ms, Answer *a) {
  const auto until =
      std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
  for (;;) {
    const auto left = std::chrono::duration_cast<std::chrono::milliseconds>(
                          until - std::chrono::steady_clock::now())
                          .count();
    if (left <= 0) {
      return false;
    }
    struct pollfd p = {fd, POLLIN, 0};
    const int r = poll(&p, 1, static_cast<int>(left));
    if (r < 0 && errno != EINTR) {
      die("poll");
    }
    if (r <= 0) {
      continue; // interrupted, or the wait ran out: checked above
    }
    uint8_t in[1600];
    struct sockaddr_ll from = {};
    socklen_t fl = sizeof(from);
    const ssize_t n = recvfrom(fd, in, sizeof(in), 0,
                               reinterpret_cast<struct sockaddr *>(&from), &fl);
    if (n < 0 || from.sll_pkttype == PACKET_OUTGOING) {
      continue;
    }
    // Not an answer, or another device's: wait on.
    if (decode_answer(in, static_cast<size_t>(n), a) && a->device == device) {
      return true;
    }
  }
}

void simif_ax7a200b_eth_t::beat(uint8_t flags, uint64_t addr,
                                const uint8_t in[BEAT_BYTES], uint16_t strb,
                                uint8_t out[BEAT_BYTES]) {
  // A beat goes after every register write before it.
  asks->flush();
  stag = static_cast<uint8_t>(stag + 1);
  uint8_t f[MIN_FRAME];
  encode_beat(f, mac, device, stag, flags, addr, in, strb);
  BeatAnswer a;
  const char *what = (flags & BEAT_NOOP)    ? "stream no-op"
                     : (flags & BEAT_WRITE) ? "stream write"
                                            : "stream read";
  exchange(
      sfd,
      f,
      [&](const uint8_t *frame, size_t n) {
        return decode_beat_answer(frame, n, &a) && a.device == device &&
               a.tag == stag;
      },
      what,
      addr);
  if (log) {
    // Time, S for stream, N(o-op), W or R, address, the beat written or
    // read as bytes 15 down to 0, and the answer's error flag.
    const uint8_t *b = (flags & BEAT_WRITE) ? in : a.beat;
    fprintf(log, "%.6f S %c %08llx ", since_start(),
            (flags & BEAT_NOOP) ? 'N' : (flags & BEAT_WRITE) ? 'W' : 'R',
            static_cast<unsigned long long>(addr));
    for (int i = static_cast<int>(BEAT_BYTES) - 1; i >= 0; i--) {
      fprintf(log, "%02x", b[i]);
    }
    fprintf(log, " %d\n", a.err ? 1 : 0);
  }
  if (a.err) {
    fprintf(stderr,
            "simif_ax7a200b_eth: the stream port refused a %s at 0x%llx\n",
            what,
            static_cast<unsigned long long>(addr));
    exit(1);
  }
  if (out) {
    memcpy(out, a.beat, BEAT_BYTES);
  }
}

void simif_ax7a200b_eth_t::write(size_t addr, uint32_t data) {
  asks->write(static_cast<uint32_t>(addr), data);
}

uint32_t simif_ax7a200b_eth_t::read(size_t addr) {
  const uint32_t word = asks->read(static_cast<uint32_t>(addr));
  if (log) {
    // Time, R for a read's answer, address and word.
    fprintf(log, "%.6f R %08zx %08x\n", since_start(), addr, word);
  }
  return word;
}

// A beat goes to lane 0 of the port, so a transfer must start on a
// beat. FireSim's stream addresses do.
static void check_aligned(size_t addr) {
  if (addr % BEAT_BYTES != 0) {
    fprintf(stderr,
            "simif_ax7a200b_eth: a stream transfer at 0x%zx is not on a "
            "%zu-byte beat\n",
            addr,
            BEAT_BYTES);
    exit(1);
  }
}

// The first stream access starts the stream path's tags with a no-op,
// as the constructor starts the control path's with a read.
void simif_ax7a200b_eth_t::start_streams() {
  if (streams_ready) {
    return;
  }
  stag = static_cast<uint8_t>(std::random_device{}());
  const uint8_t zero[BEAT_BYTES] = {};
  beat(BEAT_NOOP, 0, zero, 0, nullptr);
  streams_ready = true;
}

size_t simif_ax7a200b_eth_t::cpu_managed_axi4_write(size_t addr,
                                                    const char *data,
                                                    size_t size) {
  start_streams();
  check_aligned(addr);
  // One beat per frame; a last beat shorter than sixteen bytes is sent
  // with only its own lanes in the strobe.
  for (size_t at = 0; at < size; at += BEAT_BYTES) {
    const size_t n = std::min(BEAT_BYTES, size - at);
    uint8_t b[BEAT_BYTES] = {};
    memcpy(b, data + at, n);
    const uint16_t strb =
        n == BEAT_BYTES ? 0xffff : static_cast<uint16_t>((1u << n) - 1);
    beat(BEAT_WRITE, addr + at, b, strb, nullptr);
  }
  return size;
}

size_t simif_ax7a200b_eth_t::cpu_managed_axi4_read(size_t addr,
                                                   char *data,
                                                   size_t size) {
  start_streams();
  check_aligned(addr);
  const uint8_t zero[BEAT_BYTES] = {};
  for (size_t at = 0; at < size; at += BEAT_BYTES) {
    uint8_t b[BEAT_BYTES];
    beat(0, addr + at, zero, 0, b);
    memcpy(data + at, b, std::min(BEAT_BYTES, size - at));
  }
  return size;
}

std::unique_ptr<simif_t>
create_simif(const TargetConfig &config, int argc, char **argv) {
  std::vector<std::string> args(argv + 1, argv + argc);
  return std::make_unique<simif_ax7a200b_eth_t>(config, args);
}
