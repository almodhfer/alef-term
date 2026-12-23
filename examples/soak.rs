//! Long-session check: feeds far more output than the scrollback holds through
//! the real parser and renderer, and prints memory and speed as it goes.
//!
//!   cargo run --release --example soak -- <scenario> [scrollback] [columns]
//!
//! Once the history is full, memory should stay level and frames should not
//! slow down. Scenarios: `log` (mixed Arabic and English), `words` (Arabic
//! words that keep changing), `marks` (vocalised text), `links` (OSC 8),
//! `images` (sixel), `tui` (full-screen repaints), `search` (`log`, with the
//! search bar open), `tabs` (open and close). Add `gpu` at the end to draw
//! through the GPU instead of the software canvas.
use alef_term::font::Fonts;
use alef_term::gpu::Gpu;
use alef_term::render::{Canvas, DrawOpts, Renderer};
use alef_term::search::{Index, Search};
use alef_term::term::{Terminal, Vt};
use std::time::Instant;

const ROWS: usize = 50;
const STEPS: usize = 8;

/// Resident memory in MB.
fn resident() -> f64 {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().unwrap_or(0.0) / 1024.0
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
}

struct Session {
    fonts: Fonts,
    term: Terminal,
    vt: Vt,
    renderer: Renderer,
    buf: Vec<u32>,
    w: usize,
    h: usize,
    gpu: Option<Gpu>,
    search: Option<(Index, Search)>,
    epoch: u64,
}

impl Session {
    fn new(scrollback: usize, cols: usize) -> Session {
        let fonts = Fonts::new(15.0, None).unwrap();
        let (w, h) = ((cols as f32 * fonts.cell_w) as usize + 24, (ROWS as f32 * fonts.cell_h) as usize + 20);
        let mut term = Terminal::new(ROWS, cols, scrollback);
        term.set_cell_px(fonts.cell_w, fonts.cell_h);
        Session { fonts, term, vt: Vt::new(), renderer: Renderer::new(), buf: vec![0; w * h], w, h, gpu: None, search: None, epoch: 0 }
    }

    fn feed(&mut self, text: &str) {
        self.vt.feed(&mut self.term, text.as_bytes());
    }

    fn draw(&mut self) -> f64 {
        let start = Instant::now();
        let mut opts = DrawOpts::default();
        if let Some((index, search)) = &mut self.search {
            self.epoch += 1;
            search.refresh(index, &self.term.grid, self.epoch);
            opts.highlights = &search.spans;
        }
        if let Some(gpu) = &mut self.gpu {
            gpu.begin();
            self.renderer.draw(gpu, &self.term, &mut self.fonts, &opts);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            gpu.render_headless().expect("GPU frame");
            return ms;
        }
        let mut canvas = Canvas { buf: &mut self.buf, width: self.w, height: self.h };
        self.renderer.draw(&mut canvas, &self.term, &mut self.fonts, &opts);
        start.elapsed().as_secs_f64() * 1000.0
    }
}

const ARABIC: [&str; 7] = ["بسم الله الرحمن الرحيم", "مرحبا بالعالم", "لم يتم العثور على الملف",
    "تم إنشاء المشروع بنجاح", "السلام عليكم ورحمة الله", "إصلاح خطأ في الترميز", "احفظ التغييرات"];
const ENGLISH: [&str; 5] = ["error:", "warning:", "src/main.rs", "cargo build --release", "ok"];
const LETTERS: [char; 28] = ['ا', 'ب', 'ت', 'ث', 'ج', 'ح', 'خ', 'د', 'ذ', 'ر', 'ز', 'س', 'ش', 'ص', 'ض',
    'ط', 'ظ', 'ع', 'غ', 'ف', 'ق', 'ك', 'ل', 'م', 'ن', 'ه', 'و', 'ي'];

fn line(scenario: &str, n: usize, r: &mut Random) -> String {
    match scenario {
        "log" | "search" => format!("\x1b[3{}m{n:>8}\x1b[0m {} {} \x1b[1m{}\x1b[0m\r\n", r.below(8),
            ENGLISH[r.below(5)], ARABIC[r.below(7)], ARABIC[r.below(7)]),
        "words" => {
            let mut s = String::new();
            for _ in 0..8 {
                for _ in 0..2 + r.below(8) { s.push(LETTERS[r.below(28)]); }
                s.push(' ');
            }
            s + "\r\n"
        }
        "marks" => format!("{n} بِسْمِ اللَّهِ الرَّحْمَٰنِ الرَّحِيمِ الْحَمْدُ لِلَّهِ رَبِّ الْعَالَمِينَ\r\n"),
        "links" => format!("\x1b]8;;file://host/home/user/projects/arabic-terminal/src/file-{n}.rs\x1b\\file-{n}.rs\x1b]8;;\x1b\\  {} \r\n", ENGLISH[r.below(5)]),
        "images" => {
            // A 400x240 picture, about what a plotting tool prints.
            let mut s = String::from("\x1bPq\"1;1;400;240#1;2;80;20;20#1");
            for _ in 0..40 { s.push_str("!400~-"); }
            s + "\x1b\\\r\n"
        }
        "tui" => {
            let mut s = String::from("\x1b[H");
            for row in 0..ROWS {
                s.push_str(&format!("\x1b[{};1H│ {:>4} │ {} │ {} {}\x1b[K", row + 1, r.below(1000),
                    ARABIC[r.below(7)], ENGLISH[r.below(5)], n));
            }
            s
        }
        other => panic!("unknown scenario {other}"),
    }
}

/// Open eight sessions as tabs would, then close them, over and over.
fn tabs(scrollback: usize, cols: usize) {
    println!("{:>8} {:>12} {:>12} {:>12}", "round", "8 open MB", "closed MB", "open ms");
    for round in 1..=5 {
        let start = Instant::now();
        let mut open: Vec<Session> = (0..8).map(|_| Session::new(scrollback, cols)).collect();
        let ms = start.elapsed().as_secs_f64() * 1000.0 / 8.0;
        for s in &mut open {
            s.feed("مرحبا بالعالم hello\r\n");
            s.draw();
        }
        let used = resident();
        drop(open);
        println!("{round:>8} {used:>12.1} {:>12.1} {ms:>12.1}", resident());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = args.first().map_or("log", String::as_str);
    let scrollback = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let cols = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(200);
    println!("--- {scenario}: {ROWS}x{cols}, {scrollback} lines of history ---");
    if scenario == "tabs" {
        return tabs(scrollback, cols);
    }
    let mut session = Session::new(scrollback, cols);
    if args.last().is_some_and(|a| a == "gpu") {
        session.gpu = Some(Gpu::headless(session.w as u32, session.h as u32).expect("a GPU"));
    }
    if scenario == "search" {
        session.search = Some((Index::default(), Search { query: "الملف".into(), ..Default::default() }));
    }
    session.draw();
    println!("start: {:.1} MB", resident());
    if scenario == "tui" {
        session.feed("\x1b[?1049h");
    }
    // Enough to replace the whole history several times over.
    let (per_step, per_frame) = match scenario {
        "images" => (50, 1),
        "search" => (scrollback.max(1000) * 2, 200),
        "tui" => (1000, 1),
        _ => (scrollback.max(1000) * 2, 40),
    };
    let mut random = Random(7);
    let mut n = 0;
    println!("{:>9} {:>9} {:>11} {:>10} {:>10}", "written", "MB", "write us", "frame ms", "worst ms");
    for _ in 0..STEPS {
        let (mut writing, mut frames, mut worst, mut drawn) = (0.0, 0.0, 0.0f64, 0);
        for _ in 0..per_step {
            n += 1;
            let text = line(scenario, n, &mut random);
            let start = Instant::now();
            session.feed(&text);
            writing += start.elapsed().as_secs_f64() * 1e6;
            if n % per_frame == 0 {
                let ms = session.draw();
                frames += ms;
                worst = worst.max(ms);
                drawn += 1;
            }
        }
        println!("{n:>9} {:>9.1} {:>11.2} {:>10.3} {worst:>10.3}",
            resident(), writing / per_step as f64, frames / drawn.max(1) as f64);
    }
    println!("kept: {} lines, {} images", session.term.grid.scrollback.len(), session.term.images.len());
}
