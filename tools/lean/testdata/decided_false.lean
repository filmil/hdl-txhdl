-- SPDX-License-Identifier: Apache-2.0
-- A statement `decide` evaluates and finds false: rejected with both
-- parts of its message, the verdict and the statement.
theorem wrong : 1 + 1 = 3 := by
  decide
