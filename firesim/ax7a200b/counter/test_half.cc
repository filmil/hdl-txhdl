// SPDX-License-Identifier: Apache-2.0
// The host of the half that FireAxe has cut out (issue 2245). It has nothing
// to say to the design, whose inputs come over the cable. FireAxe gives the
// half a peek-poke bridge of its own, for a reset that this design does not
// use, and a target cycle passes only when that bridge has been given a step.
// So it asks for more steps than any script has, and ends with the base.
#include "TestHarness.h"

class TestHalf final : public TestHarness {
public:
  using TestHarness::TestHarness;

  void run_test() override {
    log = false;
    poke("reset", 0);
    step(0xffffffff);
    expect(false, "the steps of the half have run out");
  }
};

TEST_MAIN(TestHalf)
