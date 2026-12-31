// SPDX-License-Identifier: Apache-2.0
//! A round of the text code on the board (issue 2282): the prefix, then
//! the text in groups of [`super::ecc`], over and over. The software
//! model, as `ecc` is, that a board design and the reader follow.
//!
//! The prefix takes the calibration's place, and does its work:
//! - **The mark**, `MARK_EACH` symbols all dark, as many all lit, as many
//!   all dark. Nothing else in a round lights all four for as long, so a
//!   reader finds it without a flag, and times its grid from it.
//! - **Each LED alone at each lit level**: LED 0 at its three lit
//!   levels, then LED 1, and so on, `SLOT` symbols each. From these a
//!   reader learns the LEDs' order, each LED's own level at each lit
//!   level, and how much of it falls on each neighbour.
//! - **Neighbours together at known levels**: four patterns of `SLOT`
//!   symbols, which show whether the neighbours' glow adds up as the
//!   slots alone say.
//!
//! A group stands on its own, as its scrambler starts anew with it: the
//! reader reads the groups forwards after each prefix and backwards
//! before it, so a video that holds only the end of one round and the
//! start of the next is read, and a prefix the reader missed costs no
//! group if the marks either side of it are found. Each group's count
//! gives its place modulo 16, so [`text_of`] puts a text of up to 16
//! groups, 128 bytes, in order. A longer one repeats its places: where a
//! video holds two groups of one place, the place is told as a clash and
//! not read.
//!
//! A text that changes carries a new number, 0 to 3, which its groups'
//! CRC covers and the air does not carry (`ecc`). The reader keeps the
//! groups of each number apart: a video in which the text changed gives
//! two texts, each whole or in part, and not one made of both. That holds
//! for up to four texts in one video. A fifth has the first one's number
//! again, and a board loaded or reset in the middle of a video starts at
//! number 0 again: where the two texts' groups of one place differ, the
//! place is told as a clash and not read, so no text is made of both.
//!
//! The three lit levels are a parameter, `lit`, duties out of `FULL`,
//! the highest of them `FULL`: the text goes at one bit a symbol, dark
//! and `FULL`, and a reader learns how a lit LED looks from that slot.
use super::ecc::{receive, send, Group, Lost, N, NUMBERS, PAYLOAD};

/// A whole PWM period lit: the duty of a full LED.
pub const FULL: u16 = 1024;
/// Symbols of each part of the mark.
pub const MARK_EACH: usize = 10;
/// The mark: dark, lit, dark.
pub const MARK: usize = 3 * MARK_EACH;
/// Symbols of each slot of the prefix after the mark.
pub const SLOT: usize = 4;
/// Each LED alone at each of its three lit levels.
pub const ALONE: usize = 4 * 3 * SLOT;
/// The neighbours' patterns.
pub const PATTERNS: usize = 4 * SLOT;
/// The prefix: 94 symbols, 6.3 s at 15 a second.
pub const PREFIX: usize = MARK + ALONE + PATTERNS;

/// One symbol: each LED's duty, 0 to `FULL`.
pub type Symbol = [u16; 4];

/// The prefix, with the three lit levels `lit`, lowest first. The
/// highest must be `FULL`, as a reader learns a lit LED's look from its
/// slot: any other panics.
pub fn prefix(lit: [u16; 3]) -> Vec<Symbol> {
    assert_eq!(lit[2], FULL, "the highest lit level is the text's, FULL");
    let mut out = Vec::with_capacity(PREFIX);
    out.extend([[0; 4]; MARK_EACH]);
    out.extend([[FULL; 4]; MARK_EACH]);
    out.extend([[0; 4]; MARK_EACH]);
    for k in 0..4 {
        for &level in &lit {
            let mut s = [0; 4];
            s[k] = level;
            out.extend(std::iter::repeat_n(s, SLOT));
        }
    }
    let [low, mid, high] = lit;
    for s in [
        [mid; 4],
        [high, 0, high, 0],
        [0, high, 0, high],
        [low, high, low, high],
    ] {
        out.extend(std::iter::repeat_n(s, SLOT));
    }
    out
}

/// The text cut into groups of `PAYLOAD` bytes, the last padded with
/// zeros, each with its place modulo 16 as its count.
///
/// The padding is not marked: a text read back ends in as many zero
/// bytes as were needed to fill its last group, and cannot be told from
/// a text that ended in zero bytes itself. A text that may end in a zero
/// byte carries its own length or end.
pub fn groups(text: &[u8]) -> Vec<Group> {
    groups_of(text, 0)
}

/// `groups`, for the text numbered `number`.
pub fn groups_of(text: &[u8], number: u8) -> Vec<Group> {
    assert!(number < NUMBERS, "a text number is 2 bits");
    text.chunks(PAYLOAD)
        .enumerate()
        .map(|(n, c)| Group {
            number,
            count: (n % 16) as u8,
            payload: std::array::from_fn(|i| c.get(i).copied().unwrap_or(0)),
        })
        .collect()
}

/// One round: the prefix, then the text's groups at one bit a symbol.
/// The text's number is 0. A text of no bytes has no groups: the round is
/// its prefix alone. A text of more than 16 groups, 128 bytes, is sent,
/// but no reader can put it together, as the groups' places repeat and
/// clash: one that may be longer is cut, or refused, before it gets here.
pub fn round(text: &[u8], lit: [u16; 3]) -> Vec<Symbol> {
    round_of(text, lit, 0)
}

/// `round`, for the text numbered `number`.
pub fn round_of(text: &[u8], lit: [u16; 3], number: u8) -> Vec<Symbol> {
    let mut out = prefix(lit);
    let lines = send(&groups_of(text, number), 1);
    let len = lines[0].len();
    out.extend((0..len).map(|i| {
        std::array::from_fn(|k| if lines[k][i] != 0 { FULL } else { 0 })
    }));
    out
}

/// Where a mark starts in symbols read as lit or dark: `MARK_EACH` all
/// dark, as many all lit, as many all dark.
pub fn marks(on: &[[bool; 4]]) -> Vec<usize> {
    let all = |p: usize, lit: bool| {
        on[p..p + MARK_EACH]
            .iter()
            .all(|s| s.iter().all(|&x| x == lit))
    };
    (0..on.len().saturating_sub(MARK - 1))
        .filter(|&p| {
            all(p, false)
                && all(p + MARK_EACH, true)
                && all(p + 2 * MARK_EACH, false)
        })
        .collect()
}

/// A group read, or why not, with the symbol it starts at.
pub type Read = (usize, Result<(Group, u32), Lost>);

/// The groups read after each mark, forwards to the next mark or the
/// end, and before it, backwards to the end of the prefix before or the
/// start: whole groups only, each with the symbol it starts at, in the
/// order of the symbols. Between two marks a round apart the two ways
/// give the same groups; where a mark between them was missed they do
/// not, and the groups before the later mark are still read backwards
/// from it, while those read forwards past the missed prefix are lost.
pub fn read(on: &[[bool; 4]]) -> Vec<Read> {
    let m = marks(on);
    let mut starts = Vec::new();
    for (i, &p) in m.iter().enumerate() {
        // Forwards from the end of this prefix.
        let end = m.get(i + 1).copied().unwrap_or(on.len());
        let mut s = p + PREFIX;
        while s + N <= end {
            starts.push(s);
            s += N;
        }
        // Backwards to the end of the prefix before, or the start.
        let from = if i == 0 { 0 } else { m[i - 1] + PREFIX };
        let mut s = p;
        while s >= from + N {
            s -= N;
            starts.push(s);
        }
    }
    starts.sort_unstable();
    starts.dedup();
    starts
        .into_iter()
        .map(|s| {
            let levels: [Vec<u8>; 4] = std::array::from_fn(|k| {
                on[s..s + N].iter().map(|x| x[k] as u8).collect()
            });
            let r = receive(&levels, 1).into_iter().next().expect("a group");
            (s, r)
        })
        .collect()
}

/// A text as read from a video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    /// The text's number, which its groups' CRC agreed with.
    pub number: u8,
    /// The groups in their places, `None` where a place was not read.
    pub groups: Vec<Option<[u8; PAYLOAD]>>,
    /// Whether the text's end is in the video. If not, `groups` runs to
    /// the last place read, and more may follow it.
    pub end_known: bool,
    /// The places read with two different groups, which are `None` in
    /// `groups`, the places read past the end, and the places of a second
    /// end before it: two texts of one number in the video, or a text of
    /// more than 16 groups. A text with a clash may be neither text.
    pub clashes: usize,
}

/// The texts in the symbols, one for each text number whose groups were
/// read, in the order of their first group in the video: two where the
/// text changed in it, at most four. Each is put together from its own
/// groups alone, as `text_of_number` says. Two texts of one number, the
/// first and the fifth in a video, or two either side of a reset, give
/// one text with its clashes counted: the number tells four texts apart,
/// no more.
pub fn texts_of(on: &[[bool; 4]]) -> Vec<Text> {
    let reads = read(on);
    let mut numbers: Vec<u8> = Vec::new();
    for (_, r) in &reads {
        if let Ok((g, _)) = r {
            if !numbers.contains(&g.number) {
                numbers.push(g.number);
            }
        }
    }
    let m = marks(on);
    numbers
        .into_iter()
        .filter_map(|n| text_of_number(&m, &reads, n))
        .collect()
}

/// The text, where the symbols hold groups of one text number only;
/// `None` where they hold none, or several, for which `texts_of`.
pub fn text_of(on: &[[bool; 4]]) -> Option<Text> {
    let mut t = texts_of(on);
    if t.len() == 1 {
        t.pop()
    } else {
        None
    }
}

/// The text numbered `number` from the groups read, put in order by
/// their counts. The number of groups comes from the group that ends
/// where a mark starts, the text's last: its count and one, up to 16
/// groups. A place read with two different groups is left out and
/// counted as a clash: a text of more than 16 groups, whose counts
/// repeat, is told so where the video holds both groups of a place, and
/// so are two texts of one number. So is each place read past the end,
/// and each place of a group that ends at a mark where the last does
/// not: two texts of one number that begin alike, one longer, are told
/// so in either order, and a text of more than 16 groups from one
/// round. Without the last group, the groups
/// read are given in their places, and the end is not known. `None` only
/// where no group of it was read.
fn text_of_number(m: &[usize], reads: &[Read], number: u8) -> Option<Text> {
    let counts: Vec<(usize, usize, [u8; PAYLOAD])> = reads
        .iter()
        .filter_map(|(s, r)| match r {
            Ok((g, _)) if g.number == number => {
                Some((*s, g.count as usize, g.payload))
            }
            _ => None,
        })
        .collect();
    let last = counts
        .iter()
        .find_map(|&(s, c, _)| m.contains(&(s + N)).then_some(c));
    let len = match last {
        Some(c) => c + 1,
        None => counts.iter().map(|&(_, c, _)| c + 1).max()?,
    };
    let mut groups = vec![None; len];
    let mut clash = vec![false; len];
    // Places past the end: another, longer text of this number.
    let mut past: Vec<usize> = Vec::new();
    for &(s, c, p) in &counts {
        match groups.get_mut(c) {
            Some(Some(q)) if *q != p => clash[c] = true,
            Some(slot) => *slot = Some(p),
            None if !past.contains(&c) => past.push(c),
            None => {}
        }
        // Another end before the end: another, shorter text of this
        // number, whose groups may all be the longer one's.
        if last.is_some_and(|l| l != c) && m.contains(&(s + N)) {
            if let Some(x) = clash.get_mut(c) {
                *x = true;
            }
        }
    }
    for (g, &x) in groups.iter_mut().zip(&clash) {
        if x {
            *g = None;
        }
    }
    Some(Text {
        number,
        groups,
        end_known: last.is_some(),
        clashes: clash.iter().filter(|&&x| x).count() + past.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some lit levels for the tests, none of them the board's choice.
    const LIT: [u16; 3] = [100, 400, FULL];

    fn text(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 37 + 11) as u8).collect()
    }

    fn lit_or_dark(s: &[Symbol]) -> Vec<[bool; 4]> {
        s.iter().map(|x| x.map(|d| d * 2 > FULL)).collect()
    }

    /// A prefix spoiled so that its mark is not found costs the groups
    /// read forwards past it, but those before the next mark are read
    /// backwards from that mark: three rounds give all their groups.
    #[test]
    fn a_missed_prefix_costs_no_round() {
        let r = round(&text(64), LIT);
        let groups = (r.len() - PREFIX) / N;
        let mut stream = Vec::new();
        for _ in 0..3 {
            stream.extend_from_slice(&r);
        }
        let mut on = lit_or_dark(&stream);
        // One symbol of the second mark's lit part read dark.
        on[r.len() + MARK_EACH + 3] = [false; 4];
        assert_eq!(marks(&on), vec![0, 2 * r.len()]);
        let ok = read(&on).iter().filter(|(_, x)| x.is_ok()).count();
        assert_eq!(ok, 3 * groups);
        let t = text_of(&on).expect("a text");
        assert!(t.end_known && t.groups.len() == groups && t.clashes == 0);
        assert!(t.groups.iter().all(Option::is_some));
    }

    /// The prefix is 94 symbols, its slots light one LED each, and a
    /// mark is found only where it starts, in many rounds.
    #[test]
    fn the_mark_is_found_only_at_its_place() {
        assert_eq!(prefix(LIT).len(), 94);
        for (n, s) in prefix(LIT)[MARK..MARK + ALONE].iter().enumerate() {
            let k = n / (3 * SLOT);
            assert!(
                s.iter().enumerate().all(|(j, &d)| (j == k) == (d != 0)),
                "{n}"
            );
        }
        for len in [8, 64, 120, 128] {
            let r = round(&text(len), LIT);
            let mut stream = Vec::new();
            for _ in 0..4 {
                stream.extend_from_slice(&r);
            }
            let want: Vec<usize> = (0..4).map(|i| i * r.len()).collect();
            assert_eq!(marks(&lit_or_dark(&stream)), want, "{len} bytes");
        }
    }

    /// Every round gives its text's groups back, forwards.
    #[test]
    fn a_round_is_read_forwards() {
        let t = text(100);
        let r = round(&t, LIT);
        let got = read(&lit_or_dark(&r));
        let want = groups(&t);
        assert_eq!(got.len(), want.len());
        for ((at, g), w) in got.iter().zip(&want) {
            assert_eq!(g.as_ref().map(|x| x.0), Ok(*w), "group at {at}");
        }
    }

    /// How long a video must be to hold one prefix and the whole text,
    /// starting anywhere: for texts of 1 to 16 groups, every start in a
    /// round, the shortest stretch from which every group is read and
    /// their number known. The groups before a mark are read backwards
    /// from it, and the number comes from the group that ends at a mark,
    /// which must be whole in the video. So a stretch that starts just
    /// inside the last group needs the next round's last group and the
    /// mark after it: less than the round, a group and a mark. Printed
    /// for each length.
    #[test]
    fn a_video_of_a_round_and_a_group_holds_the_text() {
        for n in [1, 2, 4, 8, 12, 16] {
            let t = text(n * PAYLOAD);
            let r = round(&t, LIT);
            let mut stream = Vec::new();
            for _ in 0..4 {
                stream.extend_from_slice(&r);
            }
            let on = lit_or_dark(&stream);
            let whole = |a: usize, len: usize| {
                text_of(&on[a..a + len]).is_some_and(|got| {
                    got.end_known
                        && got.groups.len() == n
                        && got
                            .groups
                            .iter()
                            .zip(groups(&t))
                            .all(|(got, want)| *got == Some(want.payload))
                })
            };
            // The shortest length for each start, by halving: a longer
            // stretch from the same start holds all a shorter one does.
            let longest = (r.len()..2 * r.len())
                .map(|a| {
                    assert!(whole(a, 2 * r.len()), "{n} groups from {a}");
                    let (mut lo, mut hi) = (0, 2 * r.len());
                    while lo + 1 < hi {
                        let mid = (lo + hi) / 2;
                        if whole(a, mid) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    hi
                })
                .max()
                .unwrap_or(0);
            println!(
                "{n} groups, a round of {} symbols: every start read within {longest} symbols, {:.1} s",
                r.len(),
                longest as f64 / 15.0
            );
            assert!(longest < r.len() + N + MARK, "{n} groups: {longest}");
        }
    }

    /// Runs of one level on one LED, and moments with no edge on any LED,
    /// over random texts: counted and printed, not bounded, as the data
    /// and the scrambler together can make any pattern. The grid lives
    /// from all four LEDs together.
    #[test]
    fn runs_and_edges_are_counted() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut t = vec![0u8; 16 * PAYLOAD * 50];
        for b in t.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        let lines = send(&groups(&t), 1);
        let len = lines[0].len();
        let mut long_runs = 0;
        let mut longest = 0;
        for l in &lines {
            let mut run = 1;
            for i in 1..len {
                run = if l[i] == l[i - 1] { run + 1 } else { 1 };
                longest = longest.max(run);
                if run == 10 {
                    long_runs += 1;
                }
            }
        }
        let still = (1..len)
            .filter(|&i| lines.iter().all(|l| l[i] == l[i - 1]))
            .count();
        let mut still_run = 0;
        let mut still_longest = 0;
        for i in 1..len {
            still_run = if lines.iter().all(|l| l[i] == l[i - 1]) {
                still_run + 1
            } else {
                0
            };
            still_longest = still_longest.max(still_run);
        }
        println!(
            "over {len} symbols of random text: runs of 10 or more on one LED {long_runs}, the longest {longest}; moments with no edge on any LED {still} ({:.1} %), the longest stretch of them {still_longest}",
            100.0 * still as f64 / len as f64
        );
    }

    /// A video that holds the start of a text but not its end gives the
    /// groups it read, in their places, and says the end is not in it.
    #[test]
    fn a_text_without_its_end_is_given_as_far_as_read() {
        let t = text(10 * PAYLOAD);
        let r = round(&t, LIT);
        let cut = PREFIX + 6 * N;
        let got = text_of(&lit_or_dark(&r[..cut])).expect("groups read");
        assert!(!got.end_known);
        assert_eq!(got.groups.len(), 6);
        for (got, want) in got.groups.iter().zip(groups(&t)) {
            assert_eq!(*got, Some(want.payload));
        }
    }

    /// A text that changes between two rounds of one video gives two
    /// texts, each whole and with its end, by the numbers. Under one
    /// number, as two texts of number 0 behind one another, every group
    /// has a good CRC, and the places read with both texts' groups are
    /// told as clashes and not read: no text made of both.
    #[test]
    fn a_text_that_changes_gives_two_texts_never_one_of_both() {
        let a = text(40);
        let b: Vec<u8> = (0..40).map(|i| (i * 53 + 5) as u8).collect();
        for (first, second) in [(0, 1), (1, 2), (3, 0)] {
            let mut stream = Vec::new();
            for _ in 0..2 {
                stream.extend(round_of(&a, LIT, first));
            }
            for _ in 0..2 {
                stream.extend(round_of(&b, LIT, second));
            }
            // From the middle of the first round on.
            let on = lit_or_dark(&stream[50..]);
            let got = texts_of(&on);
            assert_eq!(got.len(), 2, "{first} then {second}");
            for (t, (want, n)) in got.iter().zip([(&a, first), (&b, second)]) {
                assert_eq!(t.number, n);
                assert!(t.end_known, "text {n}: its end");
                let bytes: Vec<u8> = t
                    .groups
                    .iter()
                    .flat_map(|g| g.expect("each group"))
                    .collect();
                assert_eq!(&bytes, want, "text {n}");
            }
            assert_eq!(text_of(&on), None, "two texts are not one");
        }
        // Under one number, a video that ends two groups into the new
        // text's first round: its two groups clash with the old text's
        // in their places, and the old text's other three are read.
        let mut stream = Vec::new();
        for t in [&a, &a, &b] {
            stream.extend(round(t, LIT));
        }
        let cut = 2 * round(&a, LIT).len() + PREFIX + 2 * N;
        let one = text_of(&lit_or_dark(&stream[50..cut])).expect("one text");
        assert_eq!(one.clashes, 2, "{one:?}");
        assert!(one.end_known);
        let want: Vec<Option<[u8; PAYLOAD]>> = groups(&a)
            .iter()
            .enumerate()
            .map(|(n, g)| (n >= 2).then_some(g.payload))
            .collect();
        assert_eq!(one.groups, want, "under one number, no mixture");
    }

    /// A text of 17 groups: group 16 has group 0's count, so its last
    /// group gives a length of one, place 0 is read with two different
    /// groups, and places 1 to 15 lie past that end. It is told as 16
    /// clashes, and nothing is read; from about a round too.
    #[test]
    fn a_text_of_17_groups_is_told_as_a_clash() {
        let t = text(17 * PAYLOAD);
        let r = round(&t, LIT);
        let mut stream = Vec::new();
        for _ in 0..2 {
            stream.extend_from_slice(&r);
        }
        let got = text_of(&lit_or_dark(&stream)).expect("a text");
        assert!(got.end_known);
        assert_eq!(got.groups, vec![None], "{got:?}");
        assert_eq!(got.clashes, 16, "{got:?}");
        // About a round: from past group 0 to one group past the next
        // prefix, so that group 16 ends at that mark and group 0 follows.
        let cut = &stream[PREFIX + 6..r.len() + PREFIX + N];
        let one = text_of(&lit_or_dark(cut)).expect("a text");
        assert!(one.end_known);
        assert_eq!(one.groups, vec![None], "{one:?}");
        assert_eq!(one.clashes, 16, "{one:?}");
    }

    /// Two texts of number 0 behind one another, the second the first
    /// with one group more: every place they share is read alike, so
    /// only an end tells them apart. The shorter first, the longer's last
    /// place lies past the end; the longer first, the shorter's last
    /// group ends at a mark where the end is not. Either way a clash, and
    /// never the one text whole.
    #[test]
    fn a_longer_text_of_one_number_is_told_as_a_clash() {
        let a = text(40);
        let mut b = a.clone();
        b.extend((0..PAYLOAD).map(|i| (i * 29 + 3) as u8));
        let ga = groups(&a);
        for (first, second) in [(&a, &b), (&b, &a)] {
            let mut stream = Vec::new();
            for t in [first, first, second, second] {
                stream.extend(round(t, LIT));
            }
            let got = text_of(&lit_or_dark(&stream[50..])).expect("one text");
            assert!(got.end_known);
            assert_eq!(got.clashes, 1, "{got:?}");
            if first.len() < second.len() {
                let want: Vec<_> = ga.iter().map(|g| Some(g.payload)).collect();
                assert_eq!(got.groups, want, "{got:?}");
            } else {
                assert_eq!(got.groups.len(), ga.len() + 1, "{got:?}");
                assert_eq!(got.groups[ga.len() - 1], None, "{got:?}");
            }
        }
    }

    /// A text of no bytes: the round is its prefix alone, the marks are
    /// all found, and no text is read.
    #[test]
    fn no_text_is_prefixes_only() {
        assert_eq!(round(&[], LIT), prefix(LIT));
        let mut stream = Vec::new();
        for _ in 0..4 {
            stream.extend(round(&[], LIT));
        }
        let on = lit_or_dark(&stream);
        assert_eq!(marks(&on), vec![0, PREFIX, 2 * PREFIX, 3 * PREFIX]);
        assert!(texts_of(&on).is_empty());
        assert_eq!(text_of(&on), None);
    }
}
