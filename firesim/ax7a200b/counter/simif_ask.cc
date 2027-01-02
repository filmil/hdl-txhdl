// SPDX-License-Identifier: Apache-2.0
// FireSim's host interface to a half whose board is a model in a process of
// its own (issue 2387): each access goes there over a socket, +ask=<fd>, as it
// goes to a board over its Ethernet. cut_boards.rs is at the other end. So a
// run can end, and the next begin on the same two boards.
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>

#include <sys/socket.h>

#include "ask.h"
#include "core/simif.h"

namespace {

class simif_ask_t final : public simif_t {
public:
  simif_ask_t(const TargetConfig &config, int argc, char **argv)
      : simif_t(config) {
    for (int k = 1; k < argc; ++k)
      if (strncmp(argv[k], "+ask=", 5) == 0)
        fd = atoi(argv[k] + 5);
    if (fd < 0) {
      fprintf(stderr, "no +ask=: cut_boards.rs starts this program\n");
      exit(2);
    }
  }
  void write(size_t addr, uint32_t data) override {
    access({1, static_cast<uint32_t>(addr), data});
  }
  uint32_t read(size_t addr) override {
    return access({0, static_cast<uint32_t>(addr), 0});
  }

private:
  uint32_t access(const Ask &ask) {
    Answer answer;
    if (send(fd, &ask, sizeof ask, MSG_NOSIGNAL) != sizeof ask ||
        recv(fd, &answer, sizeof answer, MSG_WAITALL) != sizeof answer) {
      fprintf(stderr, "the board is gone\n");
      exit(4);
    }
    if (answer.resp != 0) {
      fprintf(stderr, "a %s at 0x%x is answered by %u\n",
              ask.write ? "write" : "read", ask.addr, answer.resp);
      exit(1);
    }
    return answer.data;
  }
  int fd = -1;
};

} // namespace

std::unique_ptr<simif_t> create_simif(const TargetConfig &config, int argc,
                                      char **argv) {
  return std::make_unique<simif_ask_t>(config, argc, argv);
}
