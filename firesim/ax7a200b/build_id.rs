// SPDX-License-Identifier: Apache-2.0
//! The module `build_id` of a FireSim top: the first three bytes that LED 4
//! sends (issue 2258). The first argument is the design's number, as
//! `board_status.rs` has it, and the others are the files that the bitstream is
//! made from, its constraints among them. Of what is in them, and not of their
//! names or times, it takes a hash of 16 bits, so that a video tells which
//! build ran.
use board_status::VERSION;

/// FNV-1a of 64 bits, folded to 16: enough to tell one build from another,
/// and no crate is needed for it.
fn hash(files: impl Iterator<Item = Vec<u8>>) -> u16 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for file in files {
        for b in file {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    (h ^ (h >> 16) ^ (h >> 32) ^ (h >> 48)) as u16
}

/// The module, for a design and a hash. The version and the design are the
/// lowest byte, which goes first.
fn module(design: u32, hash: u16) -> String {
    let id = ((hash as u32) << 8) | (design << 4) | VERSION;
    format!(
        "// The design and the build, for LED 4 (issue 2258).\n\
         module build_id (output [23:0] id);\n  \
         assign id = 24'h{id:06x};\n\
         endmodule\n"
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let design = args
        .next()
        .and_then(|a| a.parse().ok())
        .filter(|d| (1..16).contains(d))
        .expect("the design's number, 1 to 15");
    let files = args.map(|f| {
        std::fs::read(&f).unwrap_or_else(|e| panic!("cannot read {f}: {e}"))
    });
    print!("{}", module(design, hash(files)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash follows what is in the files and their order, and a byte
    /// changed anywhere changes it.
    #[test]
    fn the_hash_is_of_the_contents() {
        let of = |files: &[&[u8]]| hash(files.iter().map(|f| f.to_vec()));
        let a = of(&[b"module a;", b"endmodule"]);
        assert_eq!(a, of(&[b"module a;", b"endmodule"]));
        assert_ne!(a, of(&[b"module b;", b"endmodule"]));
        assert_ne!(a, of(&[b"endmodule", b"module a;"]));
        // The numbers that the authors of FNV-1a give for "a".
        assert_eq!(of(&[b"a"]), {
            let h = 0xaf63_dc4c_8601_ec8cu64;
            (h ^ (h >> 16) ^ (h >> 32) ^ (h >> 48)) as u16
        });
    }

    #[test]
    fn the_bytes_are_in_their_places() {
        let v = module(3, 0xbeef);
        assert!(v.contains("assign id = 24'hbeef31;"), "{v}");
    }
}
