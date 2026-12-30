// SPDX-License-Identifier: Apache-2.0
//! The generated half of the datasheets: for every component, the
//! parameters it is lowered with here, and its ports, its state and its
//! children as its own lowering states them, written as LaTeX
//! definitions on standard output.
//!
//! A datasheet in `docs/datasheets/` asks for its tables by the
//! component's key, and the document refuses to build when this
//! program has not defined them. So a component's ports on its sheet
//! are always the ports its netlist has.
use txhdl::comp::trace::Kind;
use txhdl::comp::{Clock, DefaultClock};
use txhdl::map::AddrMap;
use txhdl::netlist::Lowered;

use ddr3::Ddr3Per;
use pcie::bar::{BarRegs, PcieBar};
use razboj::doorbell::Doorbell;
use razboj::fb::Fb;
use razboj::raster::Raster;
use txhdl::regmap::RegMap;
use txhdl::types::U;
use txhdl_parts::boardlink::{BoardLink, Standard};
use txhdl_parts::buffer::Buffer;
use txhdl_parts::bus::arbiter::Arbiter2;
use txhdl_parts::bus::axi::{AxiHost, AxiPer};
use txhdl_parts::bus::axi::{Issue, R};
use txhdl_parts::bus::axi_lite::LiteBridge;
use txhdl_parts::bus::axi_per_pins::AxiPerPins;
use txhdl_parts::bus::axi_pins::AxiPins;
use txhdl_parts::bus::exmon::ExMon;
use txhdl_parts::bus::lite_split::LiteSplit;
use txhdl_parts::bus::noc::bridge::{HostBridge, PerBridge};
use txhdl_parts::bus::noc::mesh::Mesh;
use txhdl_parts::bus::noc::node::Node;
use txhdl_parts::bus::noc::switch::Switch;
use txhdl_parts::bus::wb::AxiWb;
use txhdl_parts::cdc::ChanCdc;
use txhdl_parts::cfgflash::CfgFlash;
use txhdl_parts::dma::{LineBuf, LineFetch, LineStore, NoBeats, NoReads};
use txhdl_parts::dtm::{Dtm, DtmBridge};
use txhdl_parts::eth::{EthLite, EthRx, EthTx};
use txhdl_parts::ethdma::{FrameIn, FrameLen, FrameOut};
use txhdl_parts::ethshare::EthShare;
use txhdl_parts::ethslots::EthSlots;
use txhdl_parts::fifo::Fifo;
use txhdl_parts::flashwin::FlashWin;
use txhdl_parts::gpio::Gpio;
use txhdl_parts::gtp::{LinkReset, PllReset, RxReset, TxReset};
use txhdl_parts::hdmi::{vga, Hdmi, I2cInit};
use txhdl_parts::i2c::I2c;
use txhdl_parts::lineorder::LineOrder;
use txhdl_parts::mdio::Mdio;
use txhdl_parts::mmu::Mmu8;
use txhdl_parts::plic::Plic3;
use txhdl_parts::pwm::Pwm;
use txhdl_parts::redundant::{Check, Tee};
use txhdl_parts::remote::eth::RemoteLink;
use txhdl_parts::remote::host::{HostLink, LiteMaster};
use txhdl_parts::remote::stream::{BeatMaster, StreamLink};
use txhdl_parts::remote::Remote;
use txhdl_parts::scanout::{LinePair, ScanCtl, ScanFetch, ScanVideo};
use txhdl_parts::sd::Sd;
use txhdl_parts::settable::SetTable;
use txhdl_parts::spi::Spi;
use txhdl_parts::station::Station3;
use txhdl_parts::syscon::Syscon;
use txhdl_parts::tracer::Tracer;
use txhdl_parts::trng::{Entropy, Trng};
use txhdl_parts::udprx::UdpRx;
use txhdl_parts::wdog::Wdog;
use vreteno32::board::{Board, BoardRouter};
use vreteno32::core::Vreteno;
use vreteno32::dcsnoop::DcSnoop;
use vreteno32::debug::Dm;
use vreteno32::dmem::Dmem;
use vreteno32::hart::Hart;
use vreteno32::pair::{Inject, Pair, Watch};
use vreteno32::rom::Rom;
use vreteno32::timer::Timer;
use vreteno32::uart::Uart;

/// The map of the bridge the sheet is written for: Vreteno's serial
/// port, a nibble of the address space at 0x3000.
struct SerialMap;

impl AddrMap<1> for SerialMap {
    const RANGES: [(usize, usize); 1] = [(0x3000, 0xf000)];
}

/// Text for LaTeX: the characters a name or a type may hold that
/// LaTeX would read otherwise.
fn tex(s: &str) -> String {
    s.replace('\\', "\\textbackslash{}")
        .replace('_', "\\_")
        .replace('&', "\\&")
        .replace('#', "\\#")
        .replace('{', "\\{")
        .replace('}', "\\}")
}

/// What a port or a field is, in a datasheet's words.
fn kind(k: Option<Kind>) -> &'static str {
    match k {
        Some(Kind::In) => "in, wire",
        Some(Kind::Out) => "out, wire",
        Some(Kind::Rx) => "in, channel",
        Some(Kind::Tx) => "out, channel",
        Some(Kind::Reg) => "register",
        Some(Kind::Mem) => "memory",
        Some(Kind::Wire) => "wire kept",
        Some(Kind::Pad) => "pad, both ways",
        None => "part",
    }
}

/// One LaTeX definition, `\ds@<what>@<key>`, holding `body`.
fn define(what: &str, key: &str, body: &str) {
    println!(
        "\\expandafter\\def\\csname ds@{what}@{key}\\endcsname{{%\n{body}}}"
    );
}

/// A table, or a line saying there is nothing to put in one. It is a
/// `longtable`, which breaks across pages with its heading repeated: a
/// `tabular` is one box, and a component with many fields, Razboj's
/// rasteriser, ran off its page with the rest of its rows on no page
/// at all (issue 1614).
fn table(cols: &str, head: &str, rows: &[String], none: &str) -> String {
    if rows.is_empty() {
        return format!("\\noindent\\emph{{{none}}}\\par\n");
    }
    format!(
        "{{\\footnotesize\n\\begin{{longtable}}{{@{{}}{cols}@{{}}}}\n\
         \\toprule\n{head} \\\\\n\\midrule\n\\endhead\n\
         \\bottomrule\n\\endfoot\n{}\n\\end{{longtable}}}}\n",
        rows.join("\n")
    )
}

/// A component's register table, from the map its peripheral declares
/// (issue 499): the offset, the name, the access and the sentence.
fn regs(key: &str, map: &RegMap) {
    define(
        "regs",
        key,
        &table(
            "llp{0.16\\textwidth}p{0.42\\textwidth}",
            "Offset & Register & Access & What it is",
            &map.tex_rows(),
            "No registers.",
        ),
    );
}

/// A count and its noun, the noun plural unless the count is one.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A port's label in the diagram: its name, and its width where the
/// width says something, which a one-bit wire's does not.
fn label(n: &str, k: Kind, w: usize) -> String {
    let what = match k {
        Kind::Rx | Kind::Tx => "~(ch)",
        _ => "",
    };
    if w == 1 {
        format!("\\code{{{}}}{what}", tex(n))
    } else {
        format!("\\code{{{}}}{what}~[{w}]", tex(n))
    }
}

/// The tallest interface box, in millimetres: what fits under a
/// sheet's heading on a page (issue 841).
const MAX_HEIGHT: f64 = 200.0;

/// The diagram of a component's interfaces: a box with the inputs
/// down its left side and the outputs down its right, each arrow
/// labelled with the port and its width. A channel is marked, since
/// it is three wires rather than one and carries a handshake.
///
/// It is drawn from the lowering, as the tables are, so it cannot say
/// a port the netlist does not have.
fn figure(key: &str, net: &Lowered) -> String {
    let side = |want: &[Kind]| -> Vec<(String, Kind, usize)> {
        net.ports
            .iter()
            .filter(|(_, k, _, _)| want.contains(k))
            .map(|(n, k, w, _)| (n.clone(), *k, *w))
            .collect()
    };
    let ins = side(&[Kind::In, Kind::Rx]);
    let outs = side(&[Kind::Out, Kind::Tx]);
    let pads = side(&[Kind::Pad]);
    let rows = ins.len().max(outs.len()).max(1);
    // A row is 7mm, and the box is as tall as the longer side, but no
    // taller than fits under a sheet's heading: a component with many
    // ports gets closer rows rather than a box that runs off the page
    // (issue 841). Board's 39 outputs made it 279mm, a whole page.
    let pitch = 7.0f64.min((MAX_HEIGHT - 6.0) / rows as f64);
    let height = pitch * rows as f64 + 6.0;
    let mut out = String::new();
    out.push_str(
        "\\begin{center}\\footnotesize\n\\begin{tikzpicture}[\n\
         every node/.style={font=\\footnotesize},\n\
         pin/.style={-{Stealth[length=1.6mm]}, thin}]\n",
    );
    out.push_str(&format!(
        "\\node[draw, rounded corners, minimum width=34mm, \
         minimum height={height}mm, align=center] (u) \
         {{\\code{{{key}}}}};\n"
    ));
    let place = |list: &[(String, Kind, usize)], left: bool| -> String {
        let mut s = String::new();
        let n = list.len();
        for (i, (name, k, w)) in list.iter().enumerate() {
            // Down the side, spread over the box's height.
            let y = height / 2.0 - 3.0 - (pitch * i as f64);
            let (x0, x1, anchor) = if left {
                (-17.0 - 12.0, -17.0, "east")
            } else {
                (17.0 + 12.0, 17.0, "west")
            };
            let _ = n;
            let (from, to) = if left { (x0, x1) } else { (x1, x0) };
            s.push_str(&format!(
                "\\draw[pin] ({from}mm,{y}mm) -- ({to}mm,{y}mm);\n\
                 \\node[anchor={anchor}] at ({x0}mm,{y}mm) {{{}}};\n",
                label(name, *k, *w)
            ));
        }
        s
    };
    out.push_str(&place(&ins, true));
    out.push_str(&place(&outs, false));
    if !pads.is_empty() {
        let names: Vec<String> =
            pads.iter().map(|(n, k, w)| label(n, *k, *w)).collect();
        out.push_str(&format!(
            "\\node[anchor=north, text width=60mm, align=center] at \
             (0mm,{}mm) {{pads, both ways: {}}};\n",
            -height / 2.0 - 1.0,
            names.join(", ")
        ));
    }
    out.push_str("\\end{tikzpicture}\n\\end{center}\n");
    out
}

/// How a component is made and joined, from its lowering: the type as
/// this document lowers it, a value of it, and the call that gives its
/// ports to the simulator.
///
/// The ports are named in the order `run` takes them. Where the
/// inputs all come before the outputs, which is this repository's
/// habit, the call is written with the two tuples the unit's `run`
/// has; where they are mixed, the ports are listed instead, since the
/// lowering keeps their order and not their grouping.
fn instance(ty: &str, net: &Lowered) -> String {
    let is_in = |k: &Kind| matches!(k, Kind::In | Kind::Rx);
    let split = net.ports.iter().position(|(_, k, _, _)| !is_in(k));
    let tidy = ty.replace('<', "::<");
    let var = {
        let head: String =
            ty.chars().take_while(|c| c.is_alphanumeric()).collect();
        head.chars()
            .enumerate()
            .flat_map(|(i, c)| {
                if c.is_uppercase() && i > 0 {
                    vec!['_', c.to_ascii_lowercase()]
                } else {
                    vec![c.to_ascii_lowercase()]
                }
            })
            .collect::<String>()
    };
    // An array of ports, `ins: [Rx<T>; N]`, is ports `ins_0` to
    // `ins_{N-1}` in the lowering, in order, and `run` takes it as one
    // array: so a run of two or more ports `base_0`, `base_1`, .. of one
    // kind is written `[base_0, base_1, ..]` (issue 612).
    let names = |r: &[(String, Kind, usize)]| -> String {
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < r.len() {
            let (n, k, _) = &r[i];
            let base = n.strip_suffix("_0");
            let mut j = i + 1;
            if let Some(base) = base {
                while j < r.len()
                    && r[j].1 == *k
                    && r[j].0 == format!("{base}_{}", j - i)
                {
                    j += 1;
                }
            }
            if base.is_some() && j - i >= 2 {
                let arr: Vec<String> =
                    r[i..j].iter().map(|(n, _, _)| n.clone()).collect();
                out.push(format!("[{}]", arr.join(", ")));
                i = j;
            } else {
                out.push(n.clone());
                i += 1;
            }
        }
        out.join(", ")
    };
    let all: Vec<(String, Kind, usize)> = net
        .ports
        .iter()
        .map(|(n, k, w, _)| (n.clone(), *k, *w))
        .collect();
    let call = match split {
        Some(i) if all[i..].iter().all(|(_, k, _)| !is_in(k)) => {
            format!("{var}.run(({}), ({}))", names(&all[..i]), names(&all[i..]))
        }
        _ => format!("{var}.run(/* {} */)", names(&all)),
    };
    // Three lines, each a short one, since a sheet is not the place
    // for a wrapped call. `lstlisting` cannot be used here: listings
    // reads its body from the file, and this arrives through a macro.
    let lines = [
        format!("let mut {var} = {tidy}::default();"),
        format!("sim.spawn({call});"),
        format!("let net = {tidy}::lowered(\"{var}\");"),
    ];
    let rows: Vec<String> = lines
        .iter()
        .map(|l| format!("\\code{{{}}} \\\\", tex(l)))
        .collect();
    format!(
        "\\begin{{center}}\\footnotesize\n\\begin{{tabular}}{{@{{}}p{{0.92\\textwidth}}@{{}}}}\n{}\n\\end{{tabular}}\n\\end{{center}}\n",
        rows.join("\n")
    )
}

/// The outputs that nothing drives and that are meant so: the component's
/// key, the output, as [`undriven`] names it, and why.
const MEANT: &[(&str, &str, &str)] = &[];

/// The outputs of a component that nothing drives, its children's after its
/// own, each by its path (issue 2231).
fn undriven(net: &Lowered) -> Vec<String> {
    let own = net.undriven().into_iter().map(|(n, _)| n);
    let kids = net.instances.iter().flat_map(|i| {
        let of = undriven(&i.unit);
        of.into_iter().map(|n| format!("{}.{n}", i.name))
    });
    own.chain(kids).collect()
}

/// Refuse a component with an output that nothing drives. The netlist holds
/// it at 0, which looks as good for one whose driver the lowering lost, so
/// here somebody has to say that it is meant; and to take that back when it
/// is so no more, or the next driver lost there would pass.
fn refuse_undriven(key: &str, net: &Lowered, meant: &[(&str, &str, &str)]) {
    let found = undriven(net);
    for (k, m, _) in meant.iter().filter(|(k, _, _)| *k == key) {
        assert!(
            found.iter().any(|n| n == m),
            "`MEANT` of tools/datasheet/main.rs names `{m}` of `{k}`, which \
             is driven, or is no output of it: take the entry out (issue \
             2231)"
        );
    }
    let left: Vec<String> = found
        .into_iter()
        .filter(|n| !meant.iter().any(|(k, m, _)| *k == key && m == n))
        .collect();
    assert!(
        left.is_empty(),
        "nothing drives {left:?} of `{key}`: drive it, or, if that is meant, \
         name it in `MEANT` of tools/datasheet/main.rs with the reason; if \
         the source does drive it, the lowering has lost the driver, which \
         is a bug to file (issue 2231)"
    );
}

/// Refuse an entry of `meant` whose component has no sheet among `keys`.
fn refuse_unknown(keys: &[String], meant: &[(&str, &str, &str)]) {
    for (k, m, _) in meant {
        assert!(
            keys.iter().any(|x| x == k),
            "`MEANT` of tools/datasheet/main.rs names `{m}` of `{k}`, and no \
             sheet has that key (issue 2231)"
        );
    }
}

thread_local! {
    /// The keys of the sheets written so far.
    static KEYS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The tables of one component, lowered as `ty` states it.
fn sheet(key: &str, ty: &str, net: Lowered) {
    refuse_undriven(key, &net, MEANT);
    KEYS.with(|k| k.borrow_mut().push(key.to_string()));
    define("type", key, &format!("\\code{{{}}}", tex(ty)));
    let ports: Vec<String> = net
        .ports
        .iter()
        .map(|(n, k, w, _)| {
            format!("\\code{{{}}} & {} & {} \\\\", tex(n), kind(Some(*k)), w)
        })
        .collect();
    define(
        "ports",
        key,
        &table("lll", "Port & What & Width", &ports, "No ports."),
    );
    // A child is a field of its parent, and is in the children's table,
    // so the state is the fields of a kind.
    let own: Vec<_> = net.fields.iter().filter(|f| f.1.is_some()).collect();
    let state: Vec<String> = own
        .iter()
        .map(|(n, k, w, d)| {
            let depth = if *d > 0 { d.to_string() } else { String::new() };
            format!(
                "\\code{{{}}} & {} & {} & {} \\\\",
                tex(n),
                kind(*k),
                w,
                depth
            )
        })
        .collect();
    define(
        "state",
        key,
        &table(
            "llrr",
            "Field & What & Width & Words",
            &state,
            "No state of its own.",
        ),
    );
    let children: Vec<String> = net
        .instances
        .iter()
        .map(|i| {
            let what = match &i.unit.foreign {
                Some(_) => "foreign module",
                None => "lowered unit",
            };
            format!(
                "\\code{{{}}} & \\code{{{}}} & {} \\\\",
                tex(&i.name),
                tex(&i.unit.name),
                what
            )
        })
        .collect();
    define(
        "children",
        key,
        &table(
            "lll",
            "Child & Module & What",
            &children,
            "No children: the unit is a leaf.",
        ),
    );
    let bits: usize = own
        .iter()
        .map(|(_, k, w, d)| match k {
            Some(Kind::Mem) => w * d,
            _ => *w,
        })
        .sum();
    define("figure", key, &figure(key, &net));
    define("instance", key, &instance(ty, &net));
    define(
        "counts",
        key,
        &format!(
            "{}, {} holding {}, {} and {}",
            count(net.ports.len(), "port", "ports"),
            count(own.len(), "field", "fields"),
            count(bits, "bit", "bits"),
            count(net.instances.len(), "child", "children"),
            count(net.procs.len(), "process", "processes"),
        ),
    );
}

/// A second clock, so that the crossing can be lowered with the two
/// domains it is for. Its rate is the pixel clock's in `ex_scanout`;
/// the sheet's tables only need the two to be different types.
pub struct ClkPix;
impl Clock for ClkPix {
    const NAME: &'static str = "clk_pix";
    const PERIOD: u64 = 6;
    const PHASE: u64 = 2;
}

/// A board's own clock, for the link between two boards.
pub struct ClkBoard;
impl Clock for ClkBoard {
    const NAME: &'static str = "clk_board";
    const PERIOD: u64 = 8;
}

/// The clock its receiver recovers from the line.
pub struct ClkLine;
impl Clock for ClkLine {
    const NAME: &'static str = "clk_line";
    const PERIOD: u64 = 8;
    const PHASE: u64 = 2;
}

fn main() {
    println!("% Generated by //tools/datasheet. Do not edit.");
    sheet(
        "BoardLink",
        "BoardLink<Config<Standard>, 1, 32, 1, 64, 1, 4, 32, 16, 3, 8, 4, HostClock<DefaultClock>, BoardClock<ClkBoard>, LineClock<ClkLine>>",
        <BoardLink![
            Config = Standard,
            CHANNELS = 1,
            WIDTH = 32,
            LIMBS = 1,
            BODY = 64,
            BODY_LIMBS = 1,
            CHARS = 4,
            LINE = 32,
            SESSION = 16,
            ADDR = 3,
            DEPTH = 8,
            PTRS = 4,
            HostClock = DefaultClock,
            BoardClock = ClkBoard,
            LineClock = ClkLine,
        ]>::lowered("board_link"),
    );
    sheet("Buffer", "Buffer<8>", Buffer::<8>::lowered("buffer"));
    sheet(
        "ChanCdc",
        "ChanCdc<Data<U<32>>, 4, 16, 5, WriteClock<DefaultClock>, ReadClock<ClkPix>>",
        <ChanCdc![
            Data = U<32>,
            ADDR = 4,
            DEPTH = 16,
            PTRS = 5,
            WriteClock = DefaultClock,
            ReadClock = ClkPix,
        ]>::lowered("chan_cdc"),
    );
    sheet(
        "Fifo",
        "Fifo<Data<U<8>>, 2, 4>",
        <Fifo![Data = U<8>, PTRS = 2, DEPTH = 4]>::lowered("fifo"),
    );
    sheet(
        "SetTable",
        "SetTable<16, 8, 3, 8, 4>",
        <SetTable![
            KEY = 16,
            VALUE = 8,
            ROW_ADDR = 3,
            ROWS = 8,
            WAYS = 4,
        ]>::lowered("settable"),
    );
    sheet(
        "LineBuf",
        "LineBuf<32, 5, Domain<ClkPix>>",
        <LineBuf![LEN = 32, COL = 5, Domain = ClkPix]>::lowered("linebuf"),
    );
    sheet(
        "LineFetch",
        "LineFetch<32, 2, 16, 16>",
        <LineFetch![ADDR = 32, ID = 2, BEATS = 16, COUNT = 16]>::lowered(
            "linefetch",
        ),
    );
    sheet(
        "LineOrder",
        "LineOrder<64, Domain<ClkLine>>",
        <LineOrder![LOST = 64, Domain = ClkLine]>::lowered("line_order"),
    );
    sheet(
        "LinePair",
        "LinePair<8, 3, 4, 6, 32, 0, 1024, Domain<ClkPix>>",
        <LinePair![
            LEN = 8,
            COL = 3,
            ROWS = 4,
            TOTAL = 6,
            STRIDE = 32,
            LO = 0,
            HI = 1024,
            Domain = ClkPix
        ]>::lowered("linepair"),
    );
    sheet(
        "LineStore",
        "LineStore<32, 2, 16, 16>",
        <LineStore![ADDR = 32, ID = 2, BEATS = 16, COUNT = 16]>::lowered(
            "linestore",
        ),
    );
    sheet(
        "LinkReset",
        "LinkReset<HostClock<DefaultClock>, BoardClock<ClkBoard>>",
        <LinkReset![HostClock = DefaultClock, BoardClock = ClkBoard]>::lowered(
            "link_reset",
        ),
    );
    sheet(
        "ScanFetch",
        "ScanFetch<32, 16, 8>",
        <ScanFetch![ADDR = 32, COUNT = 16, LEN = 8]>::lowered("scanfetch"),
    );
    sheet("ScanCtl", "ScanCtl", ScanCtl::lowered("scan_ctl"));
    sheet(
        "ScanVideo",
        concat!(
            "ScanVideo<640, 16, 96, 48, 480, 10, 2, 33, 2, 10, 525, 4096, ",
            "0x4000_0000, 0x8000_0000>"
        ),
        <ScanVideo![
            H_ACTIVE = vga::HV,
            H_FRONT = vga::HFP,
            H_SYNC = vga::HSW,
            H_BACK = vga::HBP,
            V_ACTIVE = vga::VV,
            V_FRONT = vga::VFP,
            V_SYNC = vga::VSW,
            V_BACK = vga::VBP,
            SHIFT = 2,
            COL = 10,
            TOTAL = 525,
            STRIDE = 4096,
            LO = 0x4000_0000,
            HI = 0x8000_0000
        ]>::lowered("scan_video"),
    );
    sheet("NoBeats", "NoBeats", NoBeats::lowered("nobeats"));
    sheet("NoReads", "NoReads", NoReads::<1>::lowered("noreads"));
    sheet(
        "PllReset",
        "PllReset<200, Domain<DefaultClock>>",
        <PllReset![LOCK = 200, Domain = DefaultClock]>::lowered("pll_reset"),
    );
    sheet(
        "RxReset",
        "RxReset<12, 400, Domain<DefaultClock>>",
        <RxReset![RECOVERY = 12, LATEST = 400, Domain = DefaultClock]>::lowered(
            "rx_reset",
        ),
    );
    sheet(
        "Station",
        "Station3<4, 16, U<2>, U<16>, U<16>>",
        Station3::<4, 16, U<2>, U<16>, U<16>>::lowered("station"),
    );
    sheet(
        "TxReset",
        "TxReset<400, Domain<DefaultClock>>",
        <TxReset![LATEST = 400, Domain = DefaultClock]>::lowered("tx_reset"),
    );
    sheet(
        "AxiHost",
        "AxiHost<32, 32, 4, 2, 4>",
        <AxiHost![ADDR = 32, DATA = 32, STRB = 4, ID = 2, IDS = 4]>::lowered(
            "axi_host",
        ),
    );
    sheet(
        "AxiPer",
        "AxiPer<32, 32, 4, 2>",
        <AxiPer![ADDR = 32, DATA = 32, STRB = 4, ID = 2]>::lowered("axi_per"),
    );
    sheet(
        "Router",
        "Router<8, Map<BoardMap>, 32, 32, 4, 5>",
        BoardRouter::lowered("router"),
    );
    sheet(
        "Arbiter",
        "Arbiter2<16, 32, 4, 2, 5, 0>",
        <Arbiter2![
            ADDR = 16,
            DATA = 32,
            STRB = 4,
            ID = 2,
            PER_ID = 5,
            FIXED = 0
        ]>::lowered("arbiter"),
    );
    sheet(
        "ExMon",
        "ExMon<5, 2, 0, 7, 0x40000000, 0xc0000000>",
        <ExMon![
            PER_ID = 5,
            ID = 2,
            PORT0 = 0,
            PORT1 = 7,
            BASE = 0x4000_0000,
            MASK = 0xc000_0000
        ]>::lowered("exmon"),
    );
    sheet(
        "LiteBridge",
        "LiteBridge<1, Map<SerialMap>, 32, 32, 4, 2>",
        <LiteBridge![
            PORTS = 1,
            Map = SerialMap,
            ADDR = 32,
            DATA = 32,
            STRB = 4,
            ID = 2
        ]>::lowered("lite_bridge"),
    );
    sheet(
        "LiteSplit",
        "LiteSplit<32, 32, 4, 7>",
        <LiteSplit![ADDR = 32, DATA = 32, STRB = 4, BIT = 7]>::lowered(
            "lite_split",
        ),
    );
    sheet(
        "AxiWb",
        "AxiWb<32, 2, 28>",
        <AxiWb![ADDR = 32, ID = 2, WB_ADDR = ddr3::AW]>::lowered("axi_wb"),
    );
    sheet(
        "AxiPins",
        "AxiPins<32, 64, 8, 4>",
        <AxiPins![ADDR = 32, DATA = 64, STRB = 8, ID = 4]>::lowered("axi_pins"),
    );
    sheet(
        "AxiPerPins",
        "AxiPerPins<32, 32, 4, 5>",
        <AxiPerPins![ADDR = 32, DATA = 32, STRB = 4, ID = 5]>::lowered(
            "axi_per_pins",
        ),
    );
    sheet(
        "Switch",
        "Switch<2, 2, 32, 32, 4, 2>",
        <Switch![
            X_BITS = 2,
            Y_BITS = 2,
            ADDR = 32,
            DATA = 32,
            STRB = 4,
            ID = 2
        ]>::lowered("switch"),
    );
    sheet(
        "Node",
        "Node<2, 2, 32, 32, 4, 2>",
        <Node![
            X_BITS = 2,
            Y_BITS = 2,
            ADDR = 32,
            DATA = 32,
            STRB = 4,
            ID = 2
        ]>::lowered("node"),
    );
    sheet(
        "Mesh",
        "Mesh<3, 2, 6, 2, 1, 8, 8, 1, 2>",
        <Mesh![
            COLS = 3,
            ROWS = 2,
            NODES = 6,
            X_BITS = 2,
            Y_BITS = 1,
            ADDR = 8,
            DATA = 8,
            STRB = 1,
            ID = 2
        ]>::lowered("mesh"),
    );
    sheet(
        "HostBridge",
        "soc::Bridge<0, 0>",
        <HostBridge![
            COL = 0,
            ROW = 0,
            X_BITS = 2,
            Y_BITS = 2,
            ADDR = 32,
            DATA = 32,
            STRB = 4,
            ID = 2,
            BASE0 = 0x3000,
            MASK0 = 0xffff_f000,
            COL0 = 1,
            ROW0 = 1,
            BASE1 = 0x1000,
            MASK1 = 0xffff_f000,
            COL1 = 0,
            ROW1 = 1,
            BASE2 = 0,
            MASK2 = 0,
            COL2 = 0,
            ROW2 = 1
        ]>::lowered("host_bridge"),
    );
    sheet(
        "PerBridge",
        "PerBridge<0, 1, 2, 2, 32, 32, 4, 2, 4>",
        <PerBridge![
            COL = 0,
            ROW = 1,
            X_BITS = 2,
            Y_BITS = 2,
            ADDR = 32,
            DATA = 32,
            STRB = 4,
            ID = 2,
            IDS = 4
        ]>::lowered("per_bridge"),
    );
    sheet("EthTx", "EthTx", EthTx::lowered("eth_tx"));
    sheet("EthRx", "EthRx", EthRx::lowered("eth_rx"));
    sheet("UdpRx", "UdpRx", UdpRx::lowered("udp_rx"));
    sheet("EthLite", "EthLite", EthLite::lowered("eth_lite"));
    sheet(
        "EthSlots",
        "EthSlots<0x4100_0000>",
        EthSlots::<0x4100_0000>::lowered("ethslots"),
    );
    sheet("FrameOut", "FrameOut", FrameOut::lowered("frame_out"));
    sheet("FrameIn", "FrameIn", FrameIn::lowered("frame_in"));
    sheet("FrameLen", "FrameLen", FrameLen::lowered("framelen"));
    sheet(
        "EthShare",
        "EthShare<0x88b5>",
        EthShare::<0x88b5>::lowered("ethshare"),
    );
    sheet(
        "Hdmi",
        "Hdmi<640, 16, 96, 48, 480, 10, 2, 33, 2>",
        <Hdmi![
            H_ACTIVE = vga::HV,
            H_FRONT = vga::HFP,
            H_SYNC = vga::HSW,
            H_BACK = vga::HBP,
            V_ACTIVE = vga::VV,
            V_FRONT = vga::VFP,
            V_SYNC = vga::VSW,
            V_BACK = vga::VBP,
            SHIFT = 2
        ]>::lowered("hdmi_video"),
    );
    sheet(
        "I2cInit",
        "I2cInit<63, 2520000>",
        <I2cInit![DIV = 63, HOLD = 2_520_000]>::lowered("hdmi_i2c"),
    );
    sheet("Watch", "Watch", Watch::lowered("watch"));
    sheet("Inject", "Inject", Inject::lowered("inject"));
    sheet("Pair", "Pair<2>", Pair::<2>::lowered("pair"));
    sheet(
        "Vreteno",
        "Vreteno<2>",
        <Vreteno![ID = 2]>::lowered("vreteno"),
    );
    sheet("Hart", "Hart<2>", <Hart![ID = 2]>::lowered("hart"));
    sheet("Mmu", "Mmu8", Mmu8::lowered("mmu"));
    sheet("Dmem", "Dmem<4>", <Dmem![ID = 4]>::lowered("dmem"));
    sheet("DcSnoop", "DcSnoop<7>", DcSnoop::<7>::lowered("dcsnoop"));
    sheet("Rom", "Rom<4>", Rom::<4>::lowered("rom"));
    sheet("Timer", "Timer<4>", Timer::<4>::lowered("timer"));
    sheet("Plic", "Plic3<0>", Plic3::<0>::lowered("plic"));
    sheet("Dm", "Dm", Dm::lowered("dm"));
    sheet("Dtm", "Dtm", Dtm::lowered("dtm"));
    sheet(
        "DtmBridge",
        "DtmBridge<0x10000000, 1>",
        <DtmBridge![DM_AT = 0x1000_0000, ID = 1]>::lowered("dtm_bridge"),
    );
    sheet("Gpio", "Gpio<8>", Gpio::<8>::lowered("gpio"));
    sheet("Pwm", "Pwm", Pwm::lowered("pwm"));
    sheet(
        "Tee",
        "Tee<R<32, 2>>",
        Tee::<R![DATA = 32, ID = 2]>::lowered("tee"),
    );
    sheet(
        "Check",
        "Check<Issue<32>>",
        Check::<Issue<32>>::lowered("check"),
    );
    sheet(
        "CfgFlash",
        "CfgFlash<1>",
        CfgFlash::<1>::lowered("cfgflash"),
    );
    sheet(
        "FlashWin",
        "FlashWin<1, 2>",
        <FlashWin![DIV = 1, ID = 2]>::lowered("flashwin"),
    );
    sheet("Remote", "Remote<40>", Remote::<40>::lowered("remote"));
    sheet(
        "RemoteLink",
        "RemoteLink<3>",
        RemoteLink::<3>::lowered("remote_link"),
    );
    sheet(
        "HostLink",
        "HostLink<5>",
        HostLink::<5>::lowered("host_link"),
    );
    sheet(
        "LiteMaster",
        "LiteMaster",
        LiteMaster::lowered("lite_master"),
    );
    sheet(
        "StreamLink",
        "StreamLink<5>",
        StreamLink::<5>::lowered("stream_link"),
    );
    sheet(
        "BeatMaster",
        "BeatMaster",
        BeatMaster::lowered("beat_master"),
    );
    sheet("Spi", "Spi", Spi::lowered("spi"));
    sheet("Tracer", "Tracer<8>", Tracer::<8>::lowered("tracer"));
    sheet("I2c", "I2c", I2c::lowered("i2c"));
    sheet("Mdio", "Mdio", Mdio::lowered("mdio"));
    sheet("Sd", "Sd", Sd::lowered("sd"));
    sheet(
        "Wdog",
        "Wdog<0x57444f47>",
        Wdog::<0x5744_4f47>::lowered("wdog"),
    );
    sheet(
        "Syscon",
        "Syscon<0x74780001, 0x10000, 0, 0, 0x52535421>",
        <Syscon![
            DESIGN = 0x7478_0001,
            VERSION = 0x1_0000,
            STAMP0 = 0,
            STAMP1 = 0,
            KEY = 0x5253_5421
        ]>::lowered("syscon"),
    );
    sheet("Uart", "Uart<868>", Uart::<868>::lowered("uart"));
    sheet("Ddr3Per", "Ddr3Per", Ddr3Per::lowered("ddr3"));
    regs("Sd", &txhdl_parts::sd::regs::MAP);
    regs("EthLite", &txhdl_parts::eth::regs::MAP);
    regs("EthSlots", &txhdl_parts::ethslots::regs::MAP);
    regs("Gpio", &txhdl_parts::gpio::regs::MAP);
    regs("Hdmi", &txhdl_parts::hdmi::regs::MAP);
    regs("ScanCtl", &txhdl_parts::scanout::scan::MAP);
    regs("I2c", &txhdl_parts::i2c::regs::MAP);
    regs("Mdio", &txhdl_parts::mdio::regs::MAP);
    regs("Pwm", &txhdl_parts::pwm::regs::MAP);
    regs("Spi", &txhdl_parts::spi::regs::MAP);
    regs("Syscon", &txhdl_parts::syscon::regs::MAP);
    regs("Timer", &vreteno32::timer::clint::MAP);
    regs("Tracer", &txhdl_parts::tracer::regs::MAP);
    regs("Trng", &txhdl_parts::trng::regs::MAP);
    regs("Uart", &vreteno32::uart::serial::MAP);
    regs("Wdog", &txhdl_parts::wdog::regs::MAP);
    sheet("Entropy", "Entropy", Entropy::lowered("entropy"));
    sheet("Trng", "Trng", Trng::lowered("trng"));
    sheet("Board", "Board<868>", Board::<868>::lowered("board"));
    sheet("BarRegs", "BarRegs<4>", BarRegs::<4>::lowered("bar_regs"));
    sheet("PcieBar", "PcieBar", PcieBar::lowered("pcie_bar"));
    sheet(
        "Fb",
        "Fb<16, 2, 1024>",
        <Fb![ADDR = 16, ID = 2, WORDS = 1024]>::lowered("fb"),
    );
    sheet(
        "Raster",
        "Raster<16, 2, 4, 16, 0, 0x400, 0x600>",
        <Raster![
            ADDR = 16,
            ID = 2,
            LOG_WIDTH = 4,
            HEIGHT = 16,
            FB_AT = 0,
            LIST_AT = 0x400,
            COUNT_AT = 0x600
        ]>::lowered("raster"),
    );
    regs("Doorbell", &razboj::doorbell::doorbell::MAP);
    sheet("Doorbell", "Doorbell", Doorbell::lowered("doorbell"));
    KEYS.with(|k| refuse_unknown(&k.borrow(), MEANT));
}

#[cfg(test)]
mod tests {
    use super::{refuse_undriven, refuse_unknown, undriven};
    use txhdl::comp::{Clock, DefaultClock, In, Out, Reg, Unit};
    use txhdl::types::Bit;
    use txhdl::{join, lower, Trace};

    /// A unit with an output that nothing sets, and one around it.
    #[derive(Trace, Default)]
    pub struct Spare {
        pub n: Reg<Bit>,
    }

    #[allow(unused_variables)]
    #[lower]
    impl Unit for Spare {
        async fn run(&mut self, a: In<Bit>, (q, spare): (Out<Bit>, Out<Bit>)) {
            loop {
                DefaultClock::rising().await;
                self.n.set(a.get());
                q.set(self.n);
            }
        }
    }

    #[derive(Trace, Default)]
    pub struct Around {
        pub kid: Spare,
    }

    #[lower]
    impl Unit for Around {
        async fn run(&mut self, a: In<Bit>, (q, r): (Out<Bit>, Out<Bit>)) {
            join!(self.kid.run(a, (q, r))).await;
        }
    }

    #[test]
    #[should_panic(expected = "nothing drives [\"spare\"] of `Spare`: drive")]
    fn an_output_that_nothing_drives_is_refused() {
        refuse_undriven("Spare", &Spare::lowered("spare_u"), &[]);
    }

    #[test]
    fn it_is_found_in_a_child_too_and_passes_with_a_reason() {
        let net = Around::lowered("around");
        assert_eq!(undriven(&net), ["kid.spare"]);
        let why = [("Around", "kid.spare", "for the test")];
        refuse_undriven("Around", &net, &why);
        refuse_unknown(&["Around".to_string()], &why);
    }

    #[test]
    #[should_panic(expected = "names `q` of `Around`, which is driven")]
    fn a_reason_for_an_output_that_is_driven_is_refused() {
        let why = [("Around", "kid.spare", "yes"), ("Around", "q", "no")];
        refuse_undriven("Around", &Around::lowered("around"), &why);
    }

    #[test]
    #[should_panic(expected = "of `Arround`, and no sheet has that key")]
    fn a_reason_for_no_component_is_refused() {
        let why = [("Arround", "kid.spare", "a wrong key")];
        refuse_unknown(&["Around".to_string()], &why);
    }
}
