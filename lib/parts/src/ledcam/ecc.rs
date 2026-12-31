// SPDX-License-Identifier: Apache-2.0
//! A text code for the four LEDs with error correction (issue 2282): the
//! software model, the reference that a board design and the reader
//! follow.
//!
//! The first video of the LED test lost texts not to symbols read wrong
//! but at their edges, and a frame of the line code above is lost to one
//! bad symbol and can take the next frame's flag with it. This code has
//! no flags and no stuffing. After each calibration the four LEDs send
//! groups of `GROUP_SYMBOLS` symbols together, on a grid timed from the
//! calibration, and each group carries a count, `PAYLOAD` bytes and a
//! CRC-16 in four BCH(31,21) blocks that each correct any two bits.
//!
//! - **Block:** BCH(31,21), t = 2, systematic. A block is a `u32` whose
//!   bit 30 goes first: 21 data bits, the first data bit first, then the
//!   10 parity bits, the remainder of the data times x¹⁰ modulo `G`.
//! - **Group:** 84 bits, cut into four blocks of 21 in order: the count
//!   modulo 16 in 4 bits, the payload, high bit of each byte first, and
//!   a CRC-16 over the text's number and those 68 bits.
//! - **Text number:** 2 bits, counted up each time the text changes,
//!   that go into the CRC before the count and are not sent. A reader
//!   tries the four and takes the one the CRC agrees with, so that the
//!   groups of two texts in one video are not put together as one. The
//!   CRC runs from zero, so number 0 adds nothing: its groups are those
//!   of the code without numbers.
//! - **Spread:** symbol i of a group on LED k carries bit i of block
//!   (k − i) mod 4, so that the symbols of one LED in a row, and the four
//!   LEDs at one moment, each fall in four different blocks: a burst of
//!   up to eight symbols on one LED, or two whole moments, is corrected.
//! - **Scrambler:** each LED's bits are XORed with a PN sequence,
//!   x⁷ + x⁶ + 1 from a seed of its own, started again at every group,
//!   so that long runs of one level are rare and the grid keeps finding
//!   edges. A group so stands on its own: it is read wherever the grid
//!   finds it, before a prefix as well as after, and its count gives its
//!   place. The same bytes in two groups look alike on the LEDs, so a
//!   reader does not find its grid by comparing groups.
//! - **Bits a symbol:** a symbol carries `b` bits, 1 to 3. Each LED's
//!   scrambled bits are cut into groups of `b`, first bit highest, and
//!   each group is Gray coded into one of 2^b levels; a group of 31 bits
//!   takes ⌈31/b⌉ symbols, the last padded with zeros.
//!
//! A whole LED lost is not covered: that is 31 errors in a group, 7 or 8
//! a block.

/// Bits in a block.
pub const N: usize = 31;
/// Data bits in a block.
pub const K: usize = 21;
/// Parity bits in a block.
pub const R: usize = N - K;
/// The generator, (x⁵ + x² + 1)(x⁵ + x⁴ + x³ + x² + 1) =
/// x¹⁰ + x⁹ + x⁸ + x⁶ + x⁵ + x³ + 1.
pub const G: u32 = 0x769;
/// Blocks in a group, one per LED.
pub const BLOCKS: usize = 4;
/// Payload bytes in a group.
pub const PAYLOAD: usize = 8;
/// Symbols of a group on each LED at one bit a symbol.
pub const GROUP_SYMBOLS: usize = N;
/// The CRC-16's polynomial, x¹⁶ + x¹³ + x¹² + x¹¹ + x¹⁰ + x⁸ + x⁶ + x⁵ +
/// x² + 1, run from zero, not reflected, and its result inverted
/// (CRC-16/EN-13757, over bits). A block taken for another word gives
/// its data a code word's difference, and the CRC cannot see a
/// difference that is a multiple of its polynomial. Of the 31 such
/// multiples that fit in a block's 21 data bits, the lightest code word
/// has 13 bits, against 7 for CCITT's 0x1021, whose five plain shifts
/// are code words a decoder picks at three to five errors.
pub const CRC16_POLY: u16 = 0x3d65;
/// The scrambler's state `n` steps after `seed`.
const fn pn_after(seed: u8, n: usize) -> u8 {
    let mut s = seed;
    let mut i = 0;
    while i < n {
        let fb = (s >> 6 ^ s >> 5) & 1;
        s = (s << 1 | fb) & 0x7f;
        i += 1;
    }
    s
}

/// How far along LED 0's sequence each LED's scrambler starts. Far apart,
/// so that neighbours never show each other's last symbols, the worst
/// case for glow and for a picture across an edge.
pub const PN_SHIFTS: [usize; 4] = [0, 32, 64, 96];
/// The scrambler's seeds, one per LED: LED 0's seed 0x01 moved on by
/// `PN_SHIFTS`: 0x01, 0x16, 0x12 and 0x4b.
pub const PN_SEEDS: [u8; 4] = [
    pn_after(0x01, PN_SHIFTS[0]),
    pn_after(0x01, PN_SHIFTS[1]),
    pn_after(0x01, PN_SHIFTS[2]),
    pn_after(0x01, PN_SHIFTS[3]),
];

/// The remainder of `v` modulo `G`.
fn rem(mut v: u32) -> u32 {
    for i in (R..32).rev() {
        if v >> i & 1 != 0 {
            v ^= G << (i - R);
        }
    }
    v
}

/// The block of 21 data bits, `data`'s low 21.
pub fn encode(data: u32) -> u32 {
    let d = data & ((1 << K) - 1);
    d << R | rem(d << R)
}

/// The error pattern for each syndrome: zero for none, a pattern of one
/// or two bits, or `u32::MAX` where more than two bits are wrong.
pub fn syndromes() -> Vec<u32> {
    let mut t = vec![u32::MAX; 1 << R];
    t[0] = 0;
    for i in 0..N {
        t[rem(1 << i) as usize] = 1 << i;
        for j in i + 1..N {
            t[rem(1 << i | 1 << j) as usize] = 1 << i | 1 << j;
        }
    }
    t
}

/// A block read: its data and how many bits were put right, or `None`
/// if more than two are wrong and the decoder can tell. With three or
/// more wrong it often cannot, and gives another word's data; the
/// group's CRC is what finds that.
pub fn decode(table: &[u32], word: u32) -> Option<(u32, u32)> {
    let e = table[rem(word & ((1 << N) - 1)) as usize];
    (e != u32::MAX).then(|| ((word ^ e) >> R & ((1 << K) - 1), e.count_ones()))
}

/// The CRC-16 over `bits` in order.
pub fn crc16(bits: impl IntoIterator<Item = bool>) -> u16 {
    let mut c: u16 = 0;
    for b in bits {
        let top = c & 0x8000 != 0;
        c <<= 1;
        if top != b {
            c ^= CRC16_POLY;
        }
    }
    !c
}

/// Text numbers: the 2 bits the CRC covers and the air does not carry.
pub const NUMBERS: u8 = 4;

/// What a group carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// The text's number, below `NUMBERS`: in the CRC, not sent.
    pub number: u8,
    /// The count, modulo 16.
    pub count: u8,
    /// The bytes.
    pub payload: [u8; PAYLOAD],
}

/// The CRC over the text's number `number`, 2 bits high first, and then
/// the group's 68 bits, `bits`.
fn crc_with(number: u8, bits: &[bool]) -> u16 {
    crc16(
        (0..2)
            .rev()
            .map(|i| number >> i & 1 != 0)
            .chain(bits.iter().copied()),
    )
}

/// The 68 bits sent that the CRC covers, in order: the count and the
/// payload.
fn checked_bits(g: &Group) -> Vec<bool> {
    let mut v: Vec<bool> =
        (0..4).rev().map(|i| g.count >> i & 1 != 0).collect();
    for b in g.payload {
        v.extend((0..8).rev().map(|i| b >> i & 1 != 0));
    }
    v
}

/// A group's four blocks. A number of `NUMBERS` or more, or a count of
/// 16 or more, panics: either would be cut to its bits, and the group
/// sent as another one.
pub fn blocks(g: &Group) -> [u32; BLOCKS] {
    assert!(g.number < NUMBERS, "a text number is 2 bits");
    assert!(g.count < 16, "a count is 4 bits");
    let mut bits = checked_bits(g);
    let c = crc_with(g.number, &bits);
    bits.extend((0..16).rev().map(|i| c >> i & 1 != 0));
    std::array::from_fn(|b| {
        encode(
            bits[b * K..(b + 1) * K]
                .iter()
                .fold(0, |a, &x| a << 1 | x as u32),
        )
    })
}

/// The block that symbol `i` of a group on LED `k` carries a bit of.
pub fn block_of(k: usize, i: usize) -> usize {
    (k + BLOCKS - i % BLOCKS) % BLOCKS
}

/// Bit `i` of a block, in the order sent.
fn bit(word: u32, i: usize) -> bool {
    word >> (N - 1 - i) & 1 != 0
}

/// The four LEDs' bits of a group, before scrambling.
pub fn spread(blocks: &[u32; BLOCKS]) -> [[bool; N]; 4] {
    std::array::from_fn(|k| {
        std::array::from_fn(|i| bit(blocks[block_of(k, i)], i))
    })
}

/// The blocks back from the four LEDs' bits.
pub fn gather(lines: &[[bool; N]; 4]) -> [u32; BLOCKS] {
    let mut w = [0u32; BLOCKS];
    for (k, line) in lines.iter().enumerate() {
        for (i, &b) in line.iter().enumerate() {
            if b {
                w[block_of(k, i)] |= 1 << (N - 1 - i);
            }
        }
    }
    w
}

/// Why a group was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// A block with more than two bits wrong, as the decoder could tell.
    Block(usize),
    /// The blocks decoded, but the CRC disagrees under every text
    /// number: a block was taken for another word.
    Crc,
}

/// A group read from the four LEDs' bits, after descrambling, with the
/// bits put right in all. Its text number is the first of the four the
/// CRC agrees with.
///
/// Four tries cost four chances: a group with a block taken for another
/// word passes, read wrong, if the CRC agrees under any of the four
/// numbers, about 4 · 2⁻¹⁶ of such groups where the error is as good as
/// random, against 2⁻¹⁶ for one. The number 0 alone keeps what the
/// polynomial's choice bought; `the_crc_choice_on_a_million_groups`
/// counts both.
pub fn read_group(
    table: &[u32],
    lines: &[[bool; N]; 4],
) -> Result<(Group, u32), Lost> {
    let mut bits = Vec::with_capacity(BLOCKS * K);
    let mut fixed = 0;
    for (b, w) in gather(lines).into_iter().enumerate() {
        let (d, f) = decode(table, w).ok_or(Lost::Block(b))?;
        fixed += f;
        bits.extend((0..K).rev().map(|i| d >> i & 1 != 0));
    }
    let take = |from: usize, n: usize| {
        bits[from..from + n]
            .iter()
            .fold(0u32, |a, &x| a << 1 | x as u32)
    };
    let mut g = Group {
        number: 0,
        count: take(0, 4) as u8,
        payload: std::array::from_fn(|i| take(4 + 8 * i, 8) as u8),
    };
    let sent = take(68, 16) as u16;
    let checked = checked_bits(&g);
    g.number = (0..NUMBERS)
        .find(|&n| crc_with(n, &checked) == sent)
        .ok_or(Lost::Crc)?;
    Ok((g, fixed))
}

/// The scrambler of one LED: x⁷ + x⁶ + 1, a period of 127.
#[derive(Clone, Copy, Debug)]
pub struct Pn(u8);

impl Pn {
    /// The scrambler of LED `k`, as after a calibration.
    pub fn new(k: usize) -> Self {
        Pn(PN_SEEDS[k])
    }
    /// The next bit to XOR with.
    pub fn next_bit(&mut self) -> bool {
        let out = self.0 >> 6 & 1;
        let fb = (self.0 >> 6 ^ self.0 >> 5) & 1;
        self.0 = (self.0 << 1 | fb) & 0x7f;
        out != 0
    }
}

/// Gray code of `v`.
pub fn gray(v: u8) -> u8 {
    v ^ v >> 1
}

/// The value of Gray code `g`.
pub fn ungray(mut g: u8) -> u8 {
    let mut v = 0;
    while g != 0 {
        v ^= g;
        g >>= 1;
    }
    v
}

/// One LED's bits as levels of `b` bits a symbol, 0 to 2^b − 1, the last
/// symbol padded with zeros.
pub fn pack(bits: &[bool], b: usize) -> Vec<u8> {
    assert!((1..=3).contains(&b), "1 to 3 bits a symbol");
    bits.chunks(b)
        .map(|c| {
            gray(
                (0..b).fold(0u8, |a, i| {
                    a << 1 | *c.get(i).unwrap_or(&false) as u8
                }),
            )
        })
        .collect()
}

/// The bits back from levels of `b` bits a symbol.
pub fn unpack(levels: &[u8], b: usize) -> Vec<bool> {
    assert!((1..=3).contains(&b), "1 to 3 bits a symbol");
    levels
        .iter()
        .flat_map(|&l| {
            let v = ungray(l);
            (0..b).rev().map(move |i| v >> i & 1 != 0)
        })
        .collect()
}

/// The levels each LED shows for `groups` after a calibration, at `b`
/// bits a symbol: each group spread, scrambled, packed.
pub fn send(groups: &[Group], b: usize) -> [Vec<u8>; 4] {
    let mut out: [Vec<u8>; 4] = Default::default();
    for g in groups {
        let mut pn: [Pn; 4] = std::array::from_fn(Pn::new);
        let lines = spread(&blocks(g));
        for ((line, p), o) in lines.iter().zip(&mut pn).zip(&mut out) {
            let bits: Vec<bool> =
                line.iter().map(|&x| x ^ p.next_bit()).collect();
            o.extend(pack(&bits, b));
        }
    }
    out
}

/// The groups read back from the levels each LED showed after a
/// calibration, at `b` bits a symbol: one result a group.
pub fn receive(
    levels: &[Vec<u8>; 4],
    b: usize,
) -> Vec<Result<(Group, u32), Lost>> {
    let table = syndromes();
    let per = N.div_ceil(b);
    let groups = levels.iter().map(|l| l.len() / per).min().unwrap_or(0);
    (0..groups)
        .map(|n| {
            let mut pn: [Pn; 4] = std::array::from_fn(Pn::new);
            let lines: [[bool; N]; 4] = std::array::from_fn(|k| {
                let bits = unpack(&levels[k][n * per..(n + 1) * per], b);
                std::array::from_fn(|i| bits[i] ^ pn[k].next_bit())
            });
            read_group(&table, &lines)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text number past its 2 bits is refused, not cut to them.
    #[test]
    #[should_panic(expected = "a text number is 2 bits")]
    fn a_number_past_two_bits_panics() {
        blocks(&Group {
            number: NUMBERS,
            count: 0,
            payload: [0; PAYLOAD],
        });
    }

    /// A small generator of test data, so that the tests need no crate.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }

    fn group(n: u32) -> Group {
        let mut r = Lcg(n as u64 + 1);
        Group {
            number: 0,
            count: (n % 16) as u8,
            payload: std::array::from_fn(|_| r.next() as u8),
        }
    }

    /// Every block is divisible by the generator, and a code word's
    /// data comes back.
    #[test]
    fn a_block_is_a_code_word() {
        let t = syndromes();
        let mut r = Lcg(7);
        for _ in 0..1000 {
            let d = r.next() & ((1 << K) - 1);
            let w = encode(d);
            assert_eq!(rem(w), 0);
            assert_eq!(decode(&t, w), Some((d, 0)));
        }
    }

    /// Each of the 31 one-bit and 465 two-bit errors has a syndrome of
    /// its own, and every one is put right, in many words.
    #[test]
    fn every_error_of_one_or_two_bits_is_put_right() {
        let t = syndromes();
        assert_eq!(t.iter().filter(|&&e| e != u32::MAX).count(), 1 + 31 + 465);
        let mut r = Lcg(11);
        for _ in 0..20 {
            let d = r.next() & ((1 << K) - 1);
            let w = encode(d);
            for i in 0..N {
                assert_eq!(decode(&t, w ^ 1 << i), Some((d, 1)), "bit {i}");
                for j in i + 1..N {
                    assert_eq!(
                        decode(&t, w ^ 1 << i ^ 1 << j),
                        Some((d, 2)),
                        "bits {i} {j}"
                    );
                }
            }
        }
    }

    /// Three bits wrong are never put right: the decoder refuses them or
    /// takes them for another word, which then has data of its own.
    #[test]
    fn three_bits_wrong_are_never_read_as_the_word() {
        let t = syndromes();
        let d = 0x12345;
        let w = encode(d);
        let (mut refused, mut other) = (0, 0);
        for i in 0..N {
            for j in i + 1..N {
                for k in j + 1..N {
                    match decode(&t, w ^ 1 << i ^ 1 << j ^ 1 << k) {
                        None => refused += 1,
                        Some((x, _)) => {
                            assert_ne!(x, d);
                            other += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(refused + other, 4495);
        println!("three bits wrong: {refused} refused, {other} taken for another word");
    }

    /// The CRC-16 is CRC-16/EN-13757: "123456789" gives 0xc2b7, the
    /// check value of its definition.
    #[test]
    fn the_crc_is_the_named_one() {
        let bits = b"123456789"
            .iter()
            .flat_map(|&b| (0..8).rev().map(move |i| b >> i & 1 != 0));
        assert_eq!(crc16(bits), 0xc2b7);
    }

    /// The lightest code word whose data, as a polynomial, is a nonzero
    /// multiple of `poly` (x¹⁶ + `poly`): what a block taken for another
    /// word must be for the CRC not to see it.
    fn lightest_unseen(poly: u16) -> u32 {
        let g = 1u32 << 16 | poly as u32;
        (1u32..1 << (K - 16))
            .map(|q| {
                // q times g, carry-less.
                let d = (0..K - 16)
                    .filter(|&i| q >> i & 1 != 0)
                    .fold(0u32, |a, i| a ^ g << i);
                encode(d).count_ones()
            })
            .min()
            .unwrap_or(u32::MAX)
    }

    /// What the choice of polynomial stands on: no code word under 13
    /// bits whose data the CRC cannot see. CCITT's would have one of 7.
    #[test]
    fn the_crc_sees_every_light_misread_block() {
        assert_eq!(lightest_unseen(0x1021), 7, "CCITT, for comparison");
        let mine = lightest_unseen(CRC16_POLY);
        assert!(mine >= 13, "{mine}");
        println!(
            "lightest code word the CRC cannot see: {mine} bits; CCITT's 7"
        );
    }

    /// The scrambler runs through all 127 states before it repeats.
    #[test]
    fn the_scrambler_has_a_period_of_127() {
        for k in 0..4 {
            let mut p = Pn::new(k);
            let start = p.0;
            let mut n = 0;
            loop {
                p.next_bit();
                n += 1;
                if p.0 == start {
                    break;
                }
            }
            assert_eq!(n, 127, "LED {k}");
        }
    }

    /// Each LED's scrambler runs LED 0's sequence from its shift, so the
    /// four never run near one another; the seeds are printed.
    #[test]
    fn the_scrambler_runs_four_shifts_far_apart() {
        let zero: Vec<bool> = {
            let mut p = Pn::new(0);
            (0..254).map(|_| p.next_bit()).collect()
        };
        for k in 0..4 {
            let mut p = Pn::new(k);
            let mine: Vec<bool> = (0..127).map(|_| p.next_bit()).collect();
            assert_eq!(
                mine[..],
                zero[PN_SHIFTS[k]..PN_SHIFTS[k] + 127],
                "LED {k}"
            );
            assert_ne!(PN_SEEDS[k], 0, "LED {k}");
        }
        println!("scrambler seeds: {:#04x?}", PN_SEEDS);
    }

    /// Spread and gathered, the blocks are the same; each LED's symbols
    /// in a row, and the four LEDs at one moment, are in four blocks.
    #[test]
    fn the_spread_puts_neighbours_in_different_blocks() {
        let b = blocks(&group(3));
        assert_eq!(gather(&spread(&b)), b);
        for k in 0..4 {
            for i in 0..N - 3 {
                let mut seen: Vec<usize> =
                    (i..i + 4).map(|j| block_of(k, j)).collect();
                seen.sort();
                assert_eq!(seen, [0, 1, 2, 3]);
            }
        }
        for i in 0..N {
            let mut seen: Vec<usize> = (0..4).map(|k| block_of(k, i)).collect();
            seen.sort();
            assert_eq!(seen, [0, 1, 2, 3]);
        }
    }

    /// Gray coded, levels a step apart differ in one bit, and packed bits
    /// come back, at 1, 2 and 3 bits a symbol.
    #[test]
    fn levels_are_gray_coded_and_come_back() {
        for b in 1..=3 {
            for v in 0..(1u8 << b) - 1 {
                assert_eq!((gray(v) ^ gray(v + 1)).count_ones(), 1);
                assert_eq!(ungray(gray(v)), v);
            }
            let bits: Vec<bool> =
                (0..N).map(|i| (i * 7).is_multiple_of(3)).collect();
            let back = unpack(&pack(&bits, b), b);
            assert_eq!(&back[..N], &bits[..]);
            assert!(back[N..].iter().all(|&x| !x));
        }
    }

    /// Sent and received with nothing wrong, the groups come back, at
    /// each number of bits a symbol.
    #[test]
    fn groups_come_back() {
        let gs: Vec<Group> = (0..8).map(group).collect();
        for b in 1..=3 {
            let got = receive(&send(&gs, b), b);
            assert_eq!(got.len(), 8);
            for (g, r) in gs.iter().zip(got) {
                assert_eq!(r, Ok((*g, 0)), "{b} bits a symbol");
            }
        }
    }

    /// At one bit a symbol: any run of up to eight symbols wrong on one
    /// LED, or two whole moments of all four, is put right; nine on one
    /// LED in a row is not always.
    #[test]
    fn bursts_are_put_right() {
        let gs: Vec<Group> = (0..2).map(group).collect();
        let sent = send(&gs, 1);
        for k in 0..4 {
            for len in 1..=8 {
                for at in 0..=2 * N - len {
                    let mut l = sent.clone();
                    for s in &mut l[k][at..at + len] {
                        *s ^= 1;
                    }
                    for (g, r) in gs.iter().zip(receive(&l, 1)) {
                        assert_eq!(
                            r.map(|x| x.0),
                            Ok(*g),
                            "LED {k}, {len} from {at}"
                        );
                    }
                }
            }
        }
        for a in 0..N {
            for b in a + 1..N {
                let mut l = sent.clone();
                for line in &mut l {
                    line[a] ^= 1;
                    line[b] ^= 1;
                }
                assert_eq!(
                    receive(&l, 1)[0].map(|x| x.0),
                    Ok(gs[0]),
                    "moments {a} and {b}"
                );
            }
        }
        let mut l = sent.clone();
        for s in &mut l[0][0..12] {
            *s ^= 1;
        }
        assert!(receive(&l, 1)[0].is_err(), "twelve in a row on one LED");
    }

    /// Scattered errors, at most two in each block, are all put right.
    #[test]
    fn two_in_each_block_are_put_right() {
        let gs = [group(5)];
        let sent = send(&gs, 1);
        let mut r = Lcg(3);
        for _ in 0..500 {
            let mut l = sent.clone();
            for blk in 0..BLOCKS {
                let mut picks: Vec<(usize, usize)> = (0..4)
                    .flat_map(|k| (0..N).map(move |i| (k, i)))
                    .filter(|&(k, i)| block_of(k, i) == blk)
                    .collect();
                for _ in 0..2 {
                    let (k, i) =
                        picks.swap_remove(r.next() as usize % picks.len());
                    l[k][i] ^= 1;
                }
            }
            let got = receive(&l, 1)[0];
            assert_eq!(got.map(|x| x.0), Ok(gs[0]));
            assert_eq!(got.unwrap().1, 8);
        }
    }
}

/// The old line code against this one, symbol by symbol, with no
/// pictures: each side sends texts of `PAYLOAD` bytes after each
/// calibration of today's board, `CAL_LEN` symbols every `EVERY`, the
/// symbols go through some noise at one bit a symbol, and each side's
/// reader reads them back. A text is read, lost, or read WRONG: given
/// out as good with bytes that were not sent.
#[cfg(test)]
mod compare {
    use super::*;
    use crate::ledcam::board::EVERY;
    use crate::ledcam::read::{encode as old_encode, idle, Deframer, Event};
    use crate::ledcam::CAL_LEN;

    /// Symbols a second, a fifteenth of a second each.
    const RATE: f64 = 15.0;
    /// The prefix the board will send with each calibration: the mark,
    /// each LED alone at three lit levels, neighbour patterns (#2282).
    const PREFIX: usize = 94;
    /// Calibration periods sent for each kind of noise.
    const PERIODS: usize = 500;
    /// On average one burst, or one loss of whole moments, in this many
    /// symbols.
    const EVENT_EVERY: f64 = 200.0;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Noise {
        /// Each symbol flipped alone with this chance.
        Flips(f64),
        /// Runs of this many symbols flipped on one LED.
        Burst(usize),
        /// This many whole moments in a row lost: each LED's symbol a
        /// guess.
        Moments(usize),
    }

    fn noisy(lines: &mut [Vec<bool>; 4], noise: Noise, r: &mut Rng) {
        let len = lines.iter().map(|l| l.len()).min().unwrap_or(0);
        match noise {
            Noise::Flips(p) => {
                for l in lines.iter_mut() {
                    for x in l.iter_mut() {
                        if r.unit() < p {
                            *x = !*x;
                        }
                    }
                }
            }
            Noise::Burst(n) => {
                for i in 0..len {
                    if r.unit() < 1.0 / EVENT_EVERY {
                        let k = r.below(4);
                        for x in lines[k].iter_mut().skip(i).take(n) {
                            *x = !*x;
                        }
                    }
                }
            }
            Noise::Moments(n) => {
                for i in 0..len {
                    if r.unit() < 1.0 / EVENT_EVERY {
                        for l in lines.iter_mut() {
                            for x in l.iter_mut().skip(i).take(n) {
                                *x = r.next() & 1 != 0;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Texts read, lost and read wrong, and the texts sent.
    #[derive(Default, Debug)]
    struct Count {
        read: usize,
        lost: usize,
        wrong: usize,
        sent: usize,
        /// Groups whose blocks all decoded, with one block taken for
        /// another word, and with more than one: those the CRC must
        /// find.
        reached_one: usize,
        reached_more: usize,
    }

    /// The old code: each LED its own line, frames of `PAYLOAD` bytes
    /// as long as they fit in `EVERY` symbols with the closing flag.
    fn old(noise: Noise, seed: u64) -> Count {
        let mut r = Rng(seed);
        let mut c = Count::default();
        for _ in 0..PERIODS {
            let mut sent: [Vec<(u8, Vec<u8>)>; 4] = Default::default();
            let mut lines: [Vec<bool>; 4] = Default::default();
            for (k, line) in lines.iter_mut().enumerate() {
                let mut run = (false, 0u8);
                let mut seq = 0u8;
                loop {
                    let payload: Vec<u8> =
                        (0..PAYLOAD).map(|_| r.next() as u8).collect();
                    let mut try_run = run;
                    let f = old_encode(seq, &payload, &mut try_run);
                    // Room for this frame and a closing flag of at most 9.
                    if line.len() + f.len() + 9 > EVERY {
                        break;
                    }
                    line.extend(f);
                    run = try_run;
                    sent[k].push((seq, payload));
                    seq = (seq + 1) & 15;
                }
                line.extend(idle(&mut run));
            }
            noisy(&mut lines, noise, &mut r);
            for (k, line) in lines.iter().enumerate() {
                c.sent += sent[k].len();
                let mut d = Deframer::new();
                let mut got = vec![false; sent[k].len()];
                for &x in line {
                    if let Some(Event::Frame { seq, payload }) = d.push(x) {
                        match sent[k].iter().position(|s| s.0 == seq) {
                            Some(j) if sent[k][j].1 == payload => got[j] = true,
                            _ => c.wrong += 1,
                        }
                    }
                }
                let read = got.iter().filter(|&&g| g).count();
                c.read += read;
                c.lost += sent[k].len() - read;
            }
        }
        c
    }

    /// This code: `EVERY / N` groups after each calibration, all four
    /// LEDs together. Each group read wrong is printed, block by block:
    /// its bits wrong, whether it was taken for another word, and whether
    /// that word's data differs by a multiple of the CRC's polynomial.
    fn new(noise: Noise, seed: u64) -> Count {
        let mut r = Rng(seed);
        let mut c = Count::default();
        let table = syndromes();
        let g = 1u32 << 16 | CRC16_POLY as u32;
        let multiple = |mut d: u32| {
            for i in (16..K).rev() {
                if d >> i & 1 != 0 {
                    d ^= g << (i - 16);
                }
            }
            d == 0
        };
        for _ in 0..PERIODS {
            let groups: Vec<Group> = (0..EVERY / N)
                .map(|n| Group {
                    number: 0,
                    count: (n % 16) as u8,
                    payload: std::array::from_fn(|_| r.next() as u8),
                })
                .collect();
            let levels = send(&groups, 1);
            let mut lines: [Vec<bool>; 4] = std::array::from_fn(|k| {
                levels[k].iter().map(|&v| v != 0).collect()
            });
            noisy(&mut lines, noise, &mut r);
            let back: [Vec<u8>; 4] = std::array::from_fn(|k| {
                lines[k].iter().map(|&x| x as u8).collect()
            });
            // The blocks as received, descrambled, as `receive` takes them.
            for (n, (sent, got)) in
                groups.iter().zip(receive(&back, 1)).enumerate()
            {
                let mut pn: [Pn; 4] = std::array::from_fn(Pn::new);
                let rx: [[bool; N]; 4] = std::array::from_fn(|k| {
                    std::array::from_fn(|i| {
                        (back[k][n * N + i] != 0) ^ pn[k].next_bit()
                    })
                });
                let words = gather(&rx);
                let want = blocks(sent);
                let decoded: Vec<Option<u32>> = words
                    .iter()
                    .map(|&w| decode(&table, w).map(|x| x.0))
                    .collect();
                let misread = (0..BLOCKS)
                    .filter(
                        |&b| matches!(decoded[b], Some(d) if d != want[b] >> R),
                    )
                    .count();
                if decoded.iter().all(|d| d.is_some()) {
                    match misread {
                        0 => {}
                        1 => c.reached_one += 1,
                        _ => c.reached_more += 1,
                    }
                }
                c.sent += 1;
                match got {
                    Ok((h, _)) if h == *sent => c.read += 1,
                    Ok(_) => {
                        c.wrong += 1;
                        let mut line =
                            format!("{noise:?}: a group read WRONG:");
                        for b in 0..BLOCKS {
                            let errors = (words[b] ^ want[b]).count_ones();
                            let what = match decoded[b].map(|d| d ^ want[b] >> R) {
                                Some(0) => "read right".to_string(),
                                Some(d) => format!(
                                    "taken for another word, data off by {d:#08x}, a multiple of the CRC's: {}",
                                    multiple(d)
                                ),
                                None => "refused".to_string(),
                            };
                            line.push_str(&format!(
                                " block {b} {errors} bits wrong, {what};"
                            ));
                        }
                        println!("{line}");
                    }
                    Err(_) => c.lost += 1,
                }
            }
        }
        c
    }

    /// Both codes under each noise, printed side by side; this code
    /// never reads a text wrong up to 1.2 % flips, in bursts and in lost
    /// moments, and at 3 % within the CRC's chance. The net rates, in
    /// bytes a second of texts sent, follow, with the calibration, and
    /// with the prefix in its place.
    #[test]
    fn the_old_code_against_this_one() {
        let mut noises = vec![
            Noise::Flips(0.001),
            Noise::Flips(0.004),
            Noise::Flips(0.012),
            Noise::Flips(0.03),
        ];
        noises.extend((2..=10).map(Noise::Burst));
        noises.extend([Noise::Moments(1), Noise::Moments(2)]);
        for (i, &noise) in noises.iter().enumerate() {
            let o = old(noise, 1000 + i as u64);
            let n = new(noise, 2000 + i as u64);
            let what = match noise {
                Noise::Flips(p) if i == 0 => format!(
                    "flips {:.1} % (measured on the first video)",
                    p * 100.0
                ),
                Noise::Flips(p) => format!("flips {:.1} %", p * 100.0),
                Noise::Burst(b) => {
                    format!("bursts of {b} on one LED, one in {EVENT_EVERY} symbols")
                }
                Noise::Moments(m) => {
                    format!(
                        "{m} whole moments lost, one in {EVENT_EVERY} symbols"
                    )
                }
            };
            println!(
                "{what}: old read {} lost {} WRONG {} of {}; new read {} lost {} WRONG {} of {}, reached the CRC with one block taken for another word {}, with more {}",
                o.read, o.lost, o.wrong, o.sent, n.read, n.lost, n.wrong, n.sent, n.reached_one, n.reached_more
            );
            assert!(n.sent >= PERIODS * (EVERY / N), "{what}: {} sent", n.sent);
            match noise {
                // At 3 %, thirty times the measured rate, groups with two
                // or more blocks taken for other words pass the CRC with
                // a chance of 2^-16 each; one block alone, as the CRC's
                // test shows, all but never. The bound is one, and ten
                // times that chance rounded up: 2 as soon as any group
                // has more than one block taken for another word.
                Noise::Flips(p) if p > 0.02 => {
                    let bound = 1 + (10 * n.reached_more).div_ceil(1 << 16);
                    assert!(
                        n.wrong <= bound,
                        "{what}: this code read {} wrong, bound {bound}",
                        n.wrong
                    );
                }
                _ => assert_eq!(
                    n.wrong, 0,
                    "{what}: this code read {} wrong",
                    n.wrong
                ),
            }
        }
        // Texts sent per calibration period, without noise.
        let per_old = old(Noise::Flips(0.0), 1).sent as f64 / PERIODS as f64;
        let bytes = PAYLOAD as f64;
        let secs = |sym: usize| sym as f64 / RATE;
        println!(
            "net rate, bytes a second: old {:.2}, new {:.2}, with the calibration every {EVERY}",
            per_old * bytes / secs(EVERY + CAL_LEN),
            (EVERY / N) as f64 * bytes / secs(EVERY + CAL_LEN),
        );
        // The prefix takes the calibration's place, as its mark and its
        // slots of each LED alone do that work, once a round.
        for round in [EVERY, 450] {
            println!(
                "net rate, bytes a second: new with the prefix of {PREFIX} in place of the calibration, a round of {round}: {:.2}",
                (round / N) as f64 * bytes / secs(round + PREFIX),
            );
        }
    }

    /// The text number costs nothing on the air and changes nothing at
    /// number 0: its CRC is the plain one, and a group of each number
    /// reads back with its own number, its bytes whole.
    #[test]
    fn each_text_number_reads_back_and_zero_is_the_plain_code() {
        let table = syndromes();
        for n in 0..64u32 {
            let g = Group {
                number: 0,
                count: (n % 16) as u8,
                payload: std::array::from_fn(|i| {
                    (n * 37 + i as u32 * 11) as u8
                }),
            };
            let bits = checked_bits(&g);
            assert_eq!(crc_with(0, &bits), crc16(bits.iter().copied()));
            for number in 0..NUMBERS {
                let h = Group { number, ..g };
                let lines = spread(&blocks(&h));
                assert_eq!(
                    read_group(&table, &lines),
                    Ok((h, 0)),
                    "{n} {number}"
                );
            }
        }
    }

    /// The CRC's choice measured: a million groups at 3 % flips, each
    /// group's four blocks given the same errors under CCITT's 0x1021
    /// (from all ones) and under this code's CRC, and the groups that
    /// either lets through with wrong bytes counted. About five are
    /// expected with 0x1021 and next to none with this one. Also counted:
    /// with the reader's four tries of the text number, the groups that
    /// pass under another number than the true one, near 3 · 2⁻¹⁶ of
    /// those that reach the CRC with a block taken for another word. They
    /// do not spoil the text, which is read under its own number, but
    /// show as a second text of one group. Run by hand:
    ///   bazel test //lib/parts:parts_test --test_output=all
    ///     --test_arg=--ignored --test_arg=crc_choice
    #[test]
    #[ignore = "a million groups; run by hand, see the comment"]
    fn the_crc_choice_on_a_million_groups() {
        let ccitt = |bits: &[bool]| {
            let mut c: u16 = 0xffff;
            for &b in bits {
                let top = c & 0x8000 != 0;
                c <<= 1;
                if top != b {
                    c ^= 0x1021;
                }
            }
            c
        };
        let ours = |bits: &[bool]| crc16(bits.iter().copied());
        let table = syndromes();
        let mut r = Rng(77);
        let mut wrong = [0usize; 2];
        // Ours with the reader's four tries of the text number: the
        // groups that pass under the true number, 0, which spoil the
        // text, and those that pass under another only, which show as a
        // second text of their own.
        let mut wrong_other = 0usize;
        let mut reached = [0usize; 2];
        let groups = 1_000_000;
        for _ in 0..groups {
            let g = Group {
                number: 0,
                count: (r.next() & 15) as u8,
                payload: std::array::from_fn(|_| r.next() as u8),
            };
            // The same errors for both, on the four blocks' 124 bits.
            let errors: [u32; BLOCKS] =
                std::array::from_fn(|_| {
                    (0..N).fold(0u32, |e, i| {
                        if r.unit() < 0.03 {
                            e | 1 << i
                        } else {
                            e
                        }
                    })
                });
            let crcs: [&dyn Fn(&[bool]) -> u16; 2] = [&ccitt, &ours];
            for (v, crc) in crcs.iter().enumerate() {
                let mut bits = checked_bits(&g);
                let c = crc(&bits);
                bits.extend((0..16).rev().map(|i| c >> i & 1 != 0));
                let mut back = Vec::with_capacity(BLOCKS * K);
                let mut misread = false;
                let mut refused = false;
                for (b, e) in errors.iter().enumerate() {
                    let d = bits[b * K..(b + 1) * K]
                        .iter()
                        .fold(0u32, |a, &x| a << 1 | x as u32);
                    match decode(&table, encode(d) ^ e) {
                        Some((got, _)) => {
                            misread |= got != d;
                            back.extend(
                                (0..K).rev().map(|i| got >> i & 1 != 0),
                            );
                        }
                        None => refused = true,
                    }
                }
                if refused || !misread {
                    continue;
                }
                reached[v] += 1;
                let sent =
                    back[68..].iter().fold(0u16, |a, &x| a << 1 | x as u16);
                if crc(&back[..68]) == sent {
                    wrong[v] += 1;
                }
                if v == 1
                    && crc(&back[..68]) != sent
                    && (1..NUMBERS).any(|n| crc_with(n, &back[..68]) == sent)
                {
                    wrong_other += 1;
                }
            }
        }
        println!(
            "a million groups at 3 %: reached the CRC with a block taken for another word: CCITT {}, ours {}; read WRONG: CCITT {}, ours {}; with the four text numbers tried, ours under the true number {} (in the text), under another only {} (a second text)",
            reached[0], reached[1], wrong[0], wrong[1], wrong[1], wrong_other
        );
        assert!(wrong[1] <= wrong[0], "ours let more through than CCITT");
    }
}
