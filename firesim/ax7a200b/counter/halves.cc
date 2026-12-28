// SPDX-License-Identifier: Apache-2.0
// Runs the two halves of a design that FireAxe has cut (issue 2245), with a
// socket between them for link.h:
//
//   halves <base> <half> <want> [arguments for the base] [-- for both]
//
// The base has the script. Its end is the end of the run, and the other half
// ends when its socket closes. `want` is the status that the base has to end
// with: 0 for a run that is right, another for one that is wrong on purpose.
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

namespace {

pid_t start(const char *program, std::vector<std::string> args, int mine,
            int other) {
  args.insert(args.begin(), program);
  args.push_back("+link=" + std::to_string(mine));
  const pid_t pid = fork();
  if (pid != 0)
    return pid;
  close(other);
  std::vector<char *> argv;
  for (std::string &a : args)
    argv.push_back(a.data());
  argv.push_back(nullptr);
  execv(program, argv.data());
  perror(program);
  _exit(127);
}

} // namespace

int main(int argc, char **argv) {
  if (argc < 4) {
    fprintf(stderr, "usage: halves <base> <half> <want> [args] [-- args]\n");
    return 2;
  }
  std::vector<std::string> base, both;
  bool shared = false;
  for (int k = 4; k < argc; ++k) {
    const std::string a = argv[k];
    if (a == "--")
      shared = true;
    else
      (shared ? both : base).push_back(a);
  }
  base.insert(base.end(), both.begin(), both.end());
  int ends[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends) != 0) {
    perror("socketpair");
    return 2;
  }
  const pid_t base_pid = start(argv[1], base, ends[0], ends[1]);
  const pid_t half_pid = start(argv[2], both, ends[1], ends[0]);
  // Neither end may stay open here, or a half would not see the other's end.
  close(ends[0]);
  close(ends[1]);
  if (base_pid < 0 || half_pid < 0) {
    perror("halves");
    return 2;
  }
  // Each as it ends, so that the first of them is seen to be the first: when
  // one ends for a reason of its own, the other follows with 4.
  int got = -1, half = -1;
  for (int k = 0; k < 2; ++k) {
    int status = 0;
    const pid_t ended = wait(&status);
    if (ended < 0) {
      perror("halves");
      return 2;
    }
    const bool is_base = ended == base_pid;
    int &what = is_base ? got : half;
    what = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    printf("the %s ended with %d\n", is_base ? "base" : "other half", what);
  }
  const int want = atoi(argv[3]);
  printf("wanted: %d of the base, 4 of the other half\n", want);
  return got == want && half == 4 ? 0 : 1;
}
