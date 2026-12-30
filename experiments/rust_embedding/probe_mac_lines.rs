// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. The pipeline by hand with five lines, whose number does
// not fit the two bits of its tag. Expected to fail with E0080, "Mac: one to
// four lines".
use pipehand::Mac;

pub fn five() -> Mac<5> {
    Mac::default()
}
