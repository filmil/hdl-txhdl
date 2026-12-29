// SPDX-License-Identifier: Apache-2.0
//
// board_counts.h against a table of words where the board is.
#include "board_counts.h"

#include <cstdio>
#include <map>
#include <vector>

using namespace board_counts;

static int failures = 0;

static void expect(bool ok, const char *what) {
  if (!ok) {
    printf("FAILED: %s\n", what);
    failures++;
  }
}

static bool has(const std::string &s, const char *part) {
  return s.find(part) != std::string::npos;
}

int main() {
  std::map<uint32_t, uint32_t> words = {{0x80000000, 0x54420001},
                                        {0x80000004, 3},
                                        {0x80000008, 0xfffe},
                                        {0x8000000c, 7},
                                        {0x80000010, 0x00020001}};
  std::vector<uint32_t> asked;
  const auto board = [&](uint32_t a) {
    asked.push_back(a);
    return words.count(a) ? words[a] : 0xdeadbeef;
  };
  const Counts before = read_counts(board);
  expect(before.there && before.room == 3 && before.check == 0xfffe &&
             before.size == 7 && before.lost == 2,
         "each count from its own word");
  expect(asked.size() == 5, "five reads");
  expect(report(before, before) == "the board dropped no frame",
         "nothing lost");

  // What an earlier run lost, one that died among them.
  const std::string first = earlier(before);
  expect(has(first, "dropped 3 frames for want of room"), "the room before");
  expect(has(first, " 65534 for a bad check"), "the bad checks before");
  expect(has(first, " 7 for their size"), "the sizes before");
  expect(has(first, "before this run"), "said to be from before");
  Counts clean = before;
  clean.room = clean.check = clean.size = 0;
  expect(earlier(clean) ==
             "the PHY's clock was lost 2 times since the last reset",
         "the clock's losses alone");
  expect(has(first, "; the PHY's clock was lost 2 times"),
         "the clock's losses beside the frames");
  clean.lost = 0;
  expect(earlier(clean).empty(), "nothing lost before");
  clean.size = 1;
  expect(!earlier(clean).empty(), "one count is enough");

  // 5 more for want of room; the bad checks wrap, 4 more; one loss of the
  // clock.
  words[0x80000004] = 8;
  words[0x80000008] = 2;
  words[0x80000010] = 0x00030001;
  const std::string said = report(before, read_counts(board));
  expect(has(said, "WARNING"), "a loss is a warning");
  expect(has(said, " 5 frames for want of room"), "the room's difference");
  expect(has(said, " 4 for a bad check"), "a count that wrapped");
  expect(has(said, " 0 for their size"), "the size's difference");
  expect(has(said, "clock 1 times"), "the clock's difference");

  // A loss on purpose: some dropped for want of room, and nothing else.
  const auto dropped = [&](int n) {
    Counts c = before;
    c.room = static_cast<uint16_t>(c.room + n);
    return c;
  };
  for (int n : {1, 40, 64}) {
    expect(on_purpose(before, dropped(n), 64) ==
               "of 64 frames sent to be too many, the board dropped " +
                   std::to_string(n) +
                   " for want of room and lost nothing else",
           "a loss on purpose");
  }
  Counts wrapped = before;
  wrapped.room = 0xffff;
  expect(on_purpose(wrapped, before, 64) == on_purpose(before, dropped(4), 64),
         "a count that wrapped, on purpose");
  expect(has(on_purpose(before, before, 64), "WARNING"), "none dropped");
  expect(has(on_purpose(before, dropped(65), 64), "WARNING"),
         "more than were sent");
  // Another count that moved is said, and by how much.
  Counts more = dropped(40);
  more.check += 2;
  expect(has(on_purpose(before, more, 64), "WARNING") &&
             has(on_purpose(before, more, 64), ", 2 for a bad check"),
         "bad checks too");
  more = dropped(40);
  more.size += 3;
  expect(has(on_purpose(before, more, 64), "WARNING") &&
             has(on_purpose(before, more, 64), " 3 for their size"),
         "sizes too");
  more = dropped(40);
  more.lost += 1;
  expect(has(on_purpose(before, more, 64), "WARNING") &&
             has(on_purpose(before, more, 64), "clock 1 times"),
         "the clock too");
  expect(on_purpose(before, Counts(), 64) ==
             "WARNING: the board's counts could not be read after 64 frames "
             "sent to be too many",
         "no number when the counts are gone");

  // A bitstream from before the registers answers from address 0. It is
  // asked once, since a read elsewhere might do something.
  asked.clear();
  const auto old = [&](uint32_t a) {
    asked.push_back(a);
    return uint32_t(1);
  };
  const Counts none = read_counts(old);
  expect(!none.there && asked.size() == 1, "an old bitstream, asked once");
  expect(has(report(none, none), "does not count"), "and said to be one");
  expect(earlier(none).empty(), "with nothing to say of earlier runs");

  // There at the start and gone at the end is a fault, not an old bitstream.
  const std::string gone = report(before, none);
  expect(has(gone, "WARNING") && !has(gone, "does not count"),
         "counts that went away");

  if (failures) {
    return 1;
  }
  printf("board_counts: every check passed\n");
  return 0;
}
