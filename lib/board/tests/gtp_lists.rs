// SPDX-License-Identifier: Apache-2.0
//! Are the transceivers of the link set as those of the bit error test?
//!
//! The bit error test (issue 2372) measures the cables with a transceiver set
//! up in one file, and a link runs through another one, set up in `gtp_lane.v`
//! and `gtp_pair.v` (issue 2333). What is found with the first holds for the
//! second only as far as the two are set alike. So this reads every attribute
//! and every port of both, and fails at a difference that `DIFFERENT` doesn't
//! have with its reason, or has with other values. An entry there that no
//! longer differs is red too. The PLL has a list of its own, `PLL`.
//!
//! Only the text is compared. Two signals of one name pass for the same here,
//! whatever drives them, and one signal of two names is listed.
use std::collections::BTreeMap;

const LINK_LANE: &str = include_str!("../gtp_lane.v");
const LINK_PAIR: &str = include_str!("../gtp_pair.v");
const LINK_ENDS: &str = include_str!("../gtp_ends.v");
const TEST_LANE: &str = include_str!("../../../sfp/board/bit_errors_lane.v");
const TEST_TOP: &str = include_str!("../../../sfp/board/sfp_bit_errors_top.v");

/// A name, its value in the link and in the test, and why they differ. An
/// attribute that isn't named has the primitive's default, `-` here. A port
/// that is left open has no value.
type Entry = (&'static str, &'static str, &'static str, &'static str);

const DIFFERENT: &[Entry] = &[
    ("RX_DATA_WIDTH", "WIDTH", "20", WIDTH),
    ("TX_DATA_WIDTH", "WIDTH", "20", WIDTH),
    (
        "RX8B10BEN",
        "1'b1",
        "1'b0",
        "the link's characters are coded",
    ),
    (
        "TX8B10BEN",
        "1'b1",
        "1'b0",
        "the link's characters are coded",
    ),
    (
        "CBCC_DATA_SOURCE_SEL",
        "\"DECODED\"",
        "\"ENCODED\"",
        "goes with 8b/10b or without it",
    ),
    ("ALIGN_COMMA_DOUBLE", "\"FALSE\"", "-", COMMA),
    ("ALIGN_COMMA_ENABLE", "10'b1111111111", "-", COMMA),
    ("ALIGN_COMMA_WORD", "1", "-", COMMA),
    ("CLK_COR_SEQ_LEN", "1", "-", COMMA),
    ("ALIGN_MCOMMA_DET", "\"TRUE\"", "-", COMMA),
    ("ALIGN_MCOMMA_VALUE", "10'b1010000011", "-", COMMA),
    ("ALIGN_PCOMMA_DET", "\"TRUE\"", "-", COMMA),
    ("ALIGN_PCOMMA_VALUE", "10'b0101111100", "-", COMMA),
    ("SHOW_REALIGN_COMMA", "\"TRUE\"", "-", COMMA),
    ("DEC_VALID_COMMA_ONLY", "\"TRUE\"", "-", COMMA),
    ("CLK_COR_MIN_LAT", "WIDTH == 20 ? 7 : 8", "7", WIDTH),
    ("CLK_COR_MAX_LAT", "WIDTH == 20 ? 9 : 10", "9", WIDTH),
    ("RXCOMMADETEN", "1'b1", "1'b0", COMMA),
    ("RXMCOMMAALIGNEN", "search", "1'b0", COMMA),
    ("RXPCOMMAALIGNEN", "search", "1'b0", COMMA),
    ("TXDATA", "give_data", "32'h0000_0000", SENT),
    ("TXCHARISK", "give_k", "4'b0000", SENT),
    ("TXPRBSSEL", "3'b000", "tx_prbs", PATTERN),
    ("TXPRBSFORCEERR", "1'b0", "tx_spoil", PATTERN),
    ("RXPRBSSEL", "3'b000", "rx_prbs", PATTERN),
    (
        "LOOPBACK",
        "3'b000",
        "{1'b0, near, 1'b0}",
        "only the test turns back",
    ),
    ("RXDATA", "got_data", "rx_data", NAME),
    ("RXCHARISK", "got_k", "", DECODED),
    ("RXDISPERR", "got_disparity", "", DECODED),
    ("RXNOTINTABLE", "got_table", "", DECODED),
    ("RXCOMMADET", "got_comma", "", COMMA),
    ("RXBYTEISALIGNED", "got_aligned", "", COMMA),
    ("RXBUFSTATUS", "got_buffer", "", "only the link shows it"),
    ("RXPRBSERR", "", "rx_error", PATTERN),
    (
        "TXDIFFCTRL",
        "SWING",
        "swing",
        "fixed in the link, and the host's in the test; 1000 in both at first",
    ),
    ("RXPOLARITY", "INVERT_RX", "rx_polarity", POLARITY),
    ("TXPOLARITY", "INVERT_TX", "tx_polarity", POLARITY),
    ("RXUSRCLK2", "clk_got", "clk_recovered", WIDTH),
    ("TXUSRCLK2", "clk_give", "clk_line", WIDTH),
    ("TXUSRCLK", "clk_250", "clk_line", NAME),
    ("GTRXRESET", "rx_reset", "rx_gtreset", NAME),
    ("GTTXRESET", "tx_reset", "tx_gtreset", NAME),
    ("RXPMARESETDONE", "rx_pma", "rx_pma_done", NAME),
];
/// The same for the PLL that both lanes share.
const PLL: &[Entry] = &[("PLL0RESET", "pll_reset", "pll_reset_out", NAME)];
const COMMA: &str = "the test's line has no commas";
const WIDTH: &str = "the same at 20 bits, and a lane can have 40";
const DECODED: &str = "only the link's characters are decoded";
const SENT: &str = "the test sends the transceiver's own pattern";
const PATTERN: &str = "the link sends no pattern";
const POLARITY: &str = "fixed in the link, and the host's in the test";
const NAME: &str = "the same signal by another name";

/// Low in both, as the vendor's wizard has them: the model of the
/// transceiver gives no word while the receiver's is high, and the guide
/// says high. So to be the same in both files isn't enough here.
const LOW: [&str; 2] = ["RXPHDLYPD", "TXPHDLYPD"];

type Values = BTreeMap<String, String>;

/// The text up to the parenthesis that closes the one it begins with, and
/// what comes after it.
fn inside(text: &str) -> (&str, &str) {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return (&text[1..at], &text[at + 1..]);
        }
    }
    panic!("a parenthesis is not closed");
}

/// The next list of `.NAME(value)` in the text, and what comes after it.
fn list(text: &str) -> (Values, &str) {
    let (mut body, rest) = inside(&text[text.find('(').expect("a list")..]);
    let mut values = Values::new();
    while let Some(dot) = body.find('.') {
        let open = dot + body[dot..].find('(').expect("a value");
        let (value, after) = inside(&body[open..]);
        let name = body[dot + 1..open].trim().to_string();
        let words: Vec<_> = value.split_whitespace().collect();
        let old = values.insert(name, words.join(" "));
        assert_eq!(old, None, "a name is there twice");
        body = after;
    }
    (values, rest)
}

/// The attributes and the ports of the one `cell` in a file.
fn cell(file: &str, cell: &str) -> (Values, Values) {
    assert!(
        !file.contains("/*"),
        "only comments of one line are read here"
    );
    let lines = file.lines().map(|l| l.split("//").next().unwrap());
    let text = lines.collect::<Vec<_>>().join("\n");
    let parts: Vec<_> = text.split(&format!("{cell} #")).collect();
    assert_eq!(parts.len(), 2, "one {cell} in a file");
    let (attributes, rest) = list(parts[1]);
    (attributes, list(rest).0)
}

/// What differs between the link's and the test's, attributes and ports.
fn differences(
    link: &(Values, Values),
    test: &(Values, Values),
) -> BTreeMap<String, (String, String)> {
    let mut found = BTreeMap::new();
    for (ours, theirs) in [(&link.0, &test.0), (&link.1, &test.1)] {
        for name in ours.keys().chain(theirs.keys()) {
            let value = |v: &Values| v.get(name).map_or("-", |s| s).to_string();
            let (a, b) = (value(ours), value(theirs));
            if a != b {
                found.insert(name.clone(), (a, b));
            }
        }
    }
    found
}

/// The two files' `cell` differs in what `list` has, and in nothing else.
fn differs_only_by(list: &[Entry], of: &str, link: &str, test: &str) {
    let found = differences(&cell(link, of), &cell(test, of));
    let mut listed = BTreeMap::new();
    for (name, ours, theirs, why) in list {
        assert!(!why.is_empty());
        let pair = (ours.to_string(), theirs.to_string());
        let old = listed.insert(name.to_string(), pair);
        assert_eq!(old, None, "{name} is listed twice");
    }
    for (name, values) in &found {
        assert_eq!(listed.get(name), Some(values), "{name} differs");
    }
    for name in listed.keys() {
        assert!(found.contains_key(name), "{name} no longer differs");
    }
}

#[test]
fn a_lane_differs_only_where_it_says_so() {
    differs_only_by(DIFFERENT, "GTPE2_CHANNEL", LINK_LANE, TEST_LANE);
}

/// What is called `WIDTH` above is the same in both unless a design asks for
/// 40 bits, and so are the swing and the polarity. Each of the three files has
/// its own defaults, and a design gets those of the outermost.
#[test]
fn a_lane_has_the_defaults_of_the_test() {
    let lane = [
        "parameter integer WIDTH = 20,",
        "parameter [3:0] SWING = 4'b1000,",
        "parameter INVERT_RX = 1'b0,",
        "parameter INVERT_TX = 1'b0\n",
    ];
    let both = [
        "parameter integer WIDTH0 = 20,",
        "parameter integer WIDTH1 = 20,",
        "parameter [3:0] SWING = 4'b1000,",
        "parameter [1:0] INVERT_RX = 2'b00,",
        "parameter [1:0] INVERT_TX = 2'b00\n",
    ];
    let files = [
        ("gtp_lane.v", LINK_LANE, &lane[..]),
        ("gtp_pair.v", LINK_PAIR, &both[..]),
        ("gtp_ends.v", LINK_ENDS, &both[..]),
    ];
    for (name, file, lines) in files {
        for line in lines {
            assert_eq!(file.matches(line).count(), 1, "{name}: {line}");
        }
    }
}

/// The clocks of the ports, which the lane chooses by its width.
#[test]
fn a_lane_of_20_bits_has_the_clocks_of_the_test() {
    let (_, rest) = LINK_LANE
        .split_once("if (WIDTH == 20) begin : halves")
        .expect("the lane of 20 bits");
    let (halves, _) = rest
        .split_once("end else begin : whole")
        .expect("the lane of 40 bits");
    for line in [
        "assign clk_got  = clk_recovered;",
        "assign clk_give = clk_250;",
    ] {
        assert_eq!(halves.matches(line).count(), 1, "{line}");
    }
}

#[test]
fn the_pll_differs_only_where_it_says_so() {
    differs_only_by(PLL, "GTPE2_COMMON", LINK_PAIR, TEST_TOP);
}

#[test]
fn the_phase_aligners_have_their_power() {
    for file in [LINK_LANE, TEST_LANE] {
        let (_, ports) = cell(file, "GTPE2_CHANNEL");
        for name in LOW {
            assert_eq!(ports[name], "1'b0", "{name}");
        }
    }
}

#[test]
fn a_difference_is_seen() {
    let of = |text: &str| cell(text, "CELL");
    let a = of("CELL #(.A(1), .B(\"x\"), .C(3)) c (
            .I(1'b0), // a comment (with .X(1) in it
            .J({2{1'b0}}), .K(), .O(o), .P(), .S(s), .T(t));");
    let b = of("CELL #(.A(2), .C(3)) c (
            .I(i), .J(j), .K(k), .O(p), .P(), .S({s, 1'b0}), .T(t));");
    let names: Vec<_> = differences(&a, &b).into_keys().collect();
    assert_eq!(names, ["A", "B", "I", "J", "K", "O", "S"]);
}
