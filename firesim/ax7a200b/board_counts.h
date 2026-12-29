// SPDX-License-Identifier: Apache-2.0
//
// The board's own registers, as board_regs.rs lays them out (issue 2259):
// the frames that its receiver dropped, by cause, and the lock of the
// PHY's receive clock. The driver reads them when a run starts and when it
// ends, and says what was lost between the two.
#pragma once

#include <cstdint>
#include <string>

namespace board_counts {

// Bit 31 of a control address: the board's, and not the simulator's, whose
// control space is 32 MB.
constexpr uint32_t BOARD = 0x80000000;
constexpr uint32_t ADDR_MAGIC = BOARD + 0x0;
constexpr uint32_t ADDR_ROOM = BOARD + 0x4;
constexpr uint32_t ADDR_CHECK = BOARD + 0x8;
constexpr uint32_t ADDR_SIZE = BOARD + 0xc;
constexpr uint32_t ADDR_LOCK = BOARD + 0x10;
// "TB", and the version of the table.
constexpr uint32_t MAGIC = 0x54420001;

struct Counts {
  // The bitstream has these registers.
  bool there = false;
  // Frames dropped for want of room, for a bad check and for their size.
  uint16_t room = 0;
  uint16_t check = 0;
  uint16_t size = 0;
  // How often the PHY's clock was lost since the last reset of the link:
  // each run resets it on the Rocket board, and only loading the board, or a
  // loss of the board's own clock, on the other.
  uint16_t lost = 0;
};

// Reads the registers through `read`, which takes an address and returns
// the word there. A bitstream from before them looks at the low 25 bits of
// an address alone, and so answers the first read from the simulator's
// address 0. Nothing else is read then: at another address a read might do
// something.
template <typename Read> Counts read_counts(Read read) {
  Counts c;
  if (read(ADDR_MAGIC) != MAGIC) {
    return c;
  }
  c.there = true;
  c.room = static_cast<uint16_t>(read(ADDR_ROOM));
  c.check = static_cast<uint16_t>(read(ADDR_CHECK));
  c.size = static_cast<uint16_t>(read(ADDR_SIZE));
  c.lost = static_cast<uint16_t>(read(ADDR_LOCK) >> 16);
  return c;
}

// What the board had lost before the first reading, in one line, or nothing if
// that is none. A run that a failed ask ends has no last reading, and the
// frames it lost are said here, by the next one. The times that the clock was
// lost begin again at another reset, so they stand apart.
inline std::string earlier(const Counts &before) {
  std::string said;
  if (before.room || before.check || before.size) {
    said = "since the board was loaded it has dropped " +
           std::to_string(before.room) + " frames for want of room, " +
           std::to_string(before.check) + " for a bad check and " +
           std::to_string(before.size) +
           " for their size, each count modulo 65536, before this run";
  }
  if (before.lost) {
    said += std::string(said.empty() ? "" : "; ") +
            "the PHY's clock was lost " + std::to_string(before.lost) +
            " times since the last reset";
  }
  return said;
}

// What was lost between two readings, in one line. The counts have 16 bits
// and wrap, and so does the difference: a run that lost more than 65,535
// frames of one kind shows fewer.
inline std::string report(const Counts &before, const Counts &after) {
  if (!before.there) {
    return "this bitstream does not count the frames it loses";
  }
  if (!after.there) {
    return "WARNING: the board's counts were there when the run began and are "
           "not now, so what it lost is not known";
  }
  const auto since = [](uint16_t a, uint16_t b) {
    return static_cast<uint16_t>(b - a);
  };
  const uint16_t room = since(before.room, after.room);
  const uint16_t check = since(before.check, after.check);
  const uint16_t size = since(before.size, after.size);
  const uint16_t lost = since(before.lost, after.lost);
  if (!room && !check && !size && !lost) {
    return "the board dropped no frame";
  }
  return "WARNING: the board dropped " + std::to_string(room) +
         " frames for want of room, " + std::to_string(check) +
         " for a bad check and " + std::to_string(size) +
         " for their size, each count modulo 65536, and lost the PHY's "
         "clock " +
         std::to_string(lost) + " times";
}

// What the board counted of `sent` frames that were meant to be too many for
// it, in one line. Wanted is that some were dropped for want of room and that
// nothing else was lost; if it is not so, the line is a warning with all of the
// counts. `before` has to be there.
inline std::string on_purpose(const Counts &before, const Counts &after,
                              int sent) {
  const std::string frames =
      std::to_string(sent) + " frames sent to be too many";
  if (!after.there) {
    return "WARNING: the board's counts could not be read after " + frames;
  }
  const auto since = [](uint16_t a, uint16_t b) {
    return static_cast<uint16_t>(b - a);
  };
  const uint16_t room = since(before.room, after.room);
  const uint16_t check = since(before.check, after.check);
  const uint16_t size = since(before.size, after.size);
  const uint16_t lost = since(before.lost, after.lost);
  const std::string said = "of " + frames + ", the board dropped " +
                           std::to_string(room) + " for want of room";
  if (room < 1 || room > sent || check || size || lost) {
    return "WARNING: " + said + ", " + std::to_string(check) +
           " for a bad check and " + std::to_string(size) +
           " for their size, and lost the PHY's clock " +
           std::to_string(lost) + " times; wanted were 1 to " +
           std::to_string(sent) + " for want of room and nothing else";
  }
  return said + " and lost nothing else";
}

} // namespace board_counts
