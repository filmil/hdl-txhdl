// SPDX-License-Identifier: Apache-2.0
// Probe for #2252. One value awaited twice. Expected to fail with E0382,
// "use of moved value: `p`", since `.await` takes it.
use txhdl::pipeline::ops::mul;
use txhdl::types::U;

pub async fn mac(a: U<32>, b: U<32>) -> U<64> {
    let p = mul::<3>(a, b);
    p.await + p.await
}
