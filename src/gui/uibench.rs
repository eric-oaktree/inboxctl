//! Input-to-frame latency harness.
//!
//! [`crate::bench_support`] and `inboxctl-bench` time the store. This times
//! the thread the window runs on, which is the only thread whose stalls a
//! reader can feel: a query that takes a second leaves the list stale, but a
//! frame that takes a second leaves the typed character off the screen.
//!
//! It drives the real widgets — the same [`MessagesList`], [`TreeView`],
//! [`BodyView`] and [`TextInput`] the window paints, against the real store —
//! through the sequences a reader actually performs, and reports each step as
//! the frame it costs. Nothing here opens a window: the frame is rasterized
//! into a [`Canvas`] and dropped, which is every part of painting except the
//! blit.
//!
//! Budgets are per frame, against the refresh rate the window is expected
//! to hold: at 144 Hz a frame has 6.9 ms, and a step over that is a visible
//! stutter the run reports as such.

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use winit::keyboard::Key;

use super::draw::{Canvas, Rect, write_png};
use super::gpubench::Blitter;
use super::font::TextRenderer;
use super::keys::{KeyPress, ListAction};
use super::layout::{Content, Layouts, Pane};
use super::widgets::body::BodyView;
use super::widgets::editor::Measure;
use super::widgets::messages_list::MessagesList;
use super::widgets::picker::{Picker, PickerItem};
use super::widgets::text_input::TextInput;
use super::widgets::tree::{TreeGroup, TreeLoose, TreeView};
use super::widgets::{style, UiMetrics};
use super::{LIST_LIMIT, SidebarInputs, collection_sidebar};
use crate::rules::badge::BadgeRules;
use crate::settings::config::Config;
use crate::bench_rules::{self, Vocabulary};
use crate::rules::display_rules::parse_display_rules;
use crate::rules::query;
use crate::store::EmailStore;

/// The refresh rate the window is held to. Every frame budget below
/// follows from it, so a slower display is a one-line change here.
const REFRESH_HZ: u64 = 144;

/// One frame's worth of work. Over this the frame is late and the display
/// shows the previous one again.
const FRAME_BUDGET: Duration = Duration::from_nanos(1_000_000_000 / REFRESH_HZ);

/// Where a step stops having comfortable room. Under this a frame absorbs
/// a slower machine, a fuller list or a scheduling blip without dropping;
/// between here and the budget it holds only while nothing goes wrong.
const HEADROOM: Duration =
    Duration::from_nanos(3 * (1_000_000_000 / REFRESH_HZ) / 4);
/// How often a held key repeats. macOS delivers one press every `KeyRepeat`
/// sixtieths of a second, and 2 — the fastest the keyboard slider goes — is
/// this. Nothing that repeats can be asked to be quicker than the repeats
/// arrive, so it is what a whole input cycle is judged against.
const REPEAT_INTERVAL: Duration = Duration::from_nanos(2 * 1_000_000_000 / 60);

/// What a worker may take before the reader notices the list is stale.
/// Nothing freezes while it runs — the window keeps painting — so this is
/// a much looser bound than a frame's, and a different kind of failure.
const RESULT_BUDGET: Duration = Duration::from_millis(250);

/// Whether a step runs on the thread that paints. Only that thread can
/// drop a frame; a worker running long leaves the window responsive and
/// the list behind, which is worth reporting but is not a stall.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Thread {
    Window,
    /// The GPU's own clock, around the blit that puts the frame on screen.
    /// Judged against the frame budget like the window's thread: the blit
    /// is part of the frame, wherever it runs.
    Gpu,
    /// A whole input cycle, or a step the window never blocks on — waiting
    /// for the queue to report a submitted blit finished, which the window
    /// does not do. Neither is a frame, so neither is judged as one: what
    /// they have to keep up with is the key repeating.
    Cycle,
    Worker,
}

pub struct Args {
    /// Store to measure. The live store by default: a synthetic mailbox has
    /// none of a real one's size, index shape or write history, and the
    /// paths measured here are the ones a real corpus makes expensive.
    pub db: PathBuf,
    pub width: usize,
    pub height: usize,
    pub scale: f64,
    /// Typed one character at a time by the search scenario.
    pub query: String,
    /// Folder the folder-switching scenario opens.
    pub folder: String,
    /// How long `j` is held down for. Long enough that the number is a rate
    /// and not a handful of samples.
    pub hold: Duration,
    /// Where the held-key scenario writes the frames the GPU produced.
    pub shots: Option<PathBuf>,
    /// The display-rule counts the scaling scenario sweeps. Three orders of
    /// magnitude: a file somebody wrote, and a file that grew.
    pub rule_counts: Vec<usize>,
}

impl Default for Args {
    fn default() -> Self {
        Args {
            db: EmailStore::default_path(),
            // A full-screen window on a Retina display, in physical pixels:
            // the rasterizer's cost is per pixel, so measuring a small
            // window measures nothing anyone runs.
            width: 3024,
            height: 1890,
            scale: 2.0,
            query: "Brave".to_string(),
            folder: "INBOX".to_string(),
            hold: Duration::from_secs(5),
            shots: None,
            rule_counts: vec![10, 100, 1000],
        }
    }
}

pub fn parse_args(args: &[String]) -> Result<Args, Box<dyn Error>> {
    let mut parsed = Args::default();
    let value = |i: usize| -> Result<&String, Box<dyn Error>> {
        args.get(i + 1).ok_or_else(|| format!("{} needs a value", args[i]).into())
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => parsed.db = PathBuf::from(value(i)?),
            "--width" => parsed.width = value(i)?.parse()?,
            "--height" => parsed.height = value(i)?.parse()?,
            "--scale" => parsed.scale = value(i)?.parse()?,
            "--query" => parsed.query = value(i)?.clone(),
            "--folder" => parsed.folder = value(i)?.clone(),
            "--hold-seconds" => parsed.hold = Duration::from_secs_f64(value(i)?.parse()?),
            "--shots" => parsed.shots = Some(PathBuf::from(value(i)?)),
            "--rule-counts" => {
                parsed.rule_counts =
                    value(i)?.split(',').map(|n| n.trim().parse()).collect::<Result<_, _>>()?
            }
            other => return Err(format!("unknown option {other}").into()),
        }
        i += 2;
    }
    Ok(parsed)
}

/// A fixed unit of arithmetic, run before and after the measurements.
///
/// Every number below is wall-clock on a shared machine, so a run that
/// competed with a compiler for cores reports the compiler, not the
/// program. This workload cannot get faster than the machine allows, so the
/// spread across repeats says whether anything else was running: on a quiet
/// machine the repeats agree, and under load they do not.
fn machine_noise() -> (Duration, Duration) {
    let mut fastest = Duration::MAX;
    let mut slowest = Duration::ZERO;
    for _ in 0..15 {
        let start = Instant::now();
        let mut total = 0u64;
        for i in 0..2_000_000u64 {
            total = total.wrapping_add(i ^ (total >> 7));
        }
        std::hint::black_box(total);
        let took = start.elapsed();
        fastest = fastest.min(took);
        slowest = slowest.max(took);
    }
    (fastest, slowest)
}

/// Runnable threads per core, from the kernel. A benchmark on a machine
/// that is already busy measures the other work, and the arithmetic probe
/// above cannot see it: a spare core keeps one loop fast while every other
/// core is taken.
fn load_per_core() -> Option<f64> {
    let cores = std::thread::available_parallelism().ok()?.get() as f64;
    let out = std::process::Command::new("sysctl").arg("-n").arg("vm.loadavg").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "{ 1.83 2.15 2.09 }" — the one-minute average is the first.
    let one_minute: f64 = text.trim_matches(|c: char| !c.is_ascii_digit() && c != '.')
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(one_minute / cores)
}

/// Reports whether the machine was quiet enough for the numbers to mean
/// anything. Returns false when it was not.
fn report_machine(stage: &str) -> bool {
    let (fastest, slowest) = machine_noise();
    let spread = slowest.as_secs_f64() / fastest.as_secs_f64().max(f64::EPSILON);
    println!("  machine {stage}: {} to {} on a fixed workload", ms(fastest), ms(slowest));
    if let Some(load) = load_per_core()
        && load > 0.7
    {
        println!(
            "  WARNING {load:.1} runnable threads per core. This machine is already busy, so\n\
             \x20         every timing below includes time spent waiting for a core."
        );
        return false;
    }
    if spread > 1.5 {
        println!(
            "  WARNING the same workload ran {spread:.1}x slower on some repeats. Something\n\
             \x20         else is using this machine, and every timing below is inflated by\n\
             \x20         an unknown amount. Re-run on an idle machine before believing it."
        );
        return false;
    }
    true
}

/// Times one step and records it. Steps are named for what the reader did,
/// not for the function that ran.
struct Samples {
    label: String,
    thread: Thread,
    times: Vec<Duration>,
}

impl Samples {
    /// A step the window's thread runs, judged against the frame budget.
    fn frame(label: &str) -> Self {
        Samples { label: label.to_string(), thread: Thread::Window, times: Vec::new() }
    }

    /// A step the GPU runs, judged against the frame budget.
    fn gpu(label: &str) -> Self {
        Samples { label: label.to_string(), thread: Thread::Gpu, times: Vec::new() }
    }

    /// A whole cycle of input, judged against the rate input arrives at.
    fn cycle(label: &str) -> Self {
        Samples { label: label.to_string(), thread: Thread::Cycle, times: Vec::new() }
    }

    /// A step a worker runs, judged against how long the list may lag.
    fn worker(label: &str) -> Self {
        Samples { label: label.to_string(), thread: Thread::Worker, times: Vec::new() }
    }

    fn budget(&self) -> Duration {
        match self.thread {
            Thread::Window | Thread::Gpu => FRAME_BUDGET,
            Thread::Cycle => REPEAT_INTERVAL,
            Thread::Worker => RESULT_BUDGET,
        }
    }

    fn over_budget(&self) -> bool {
        self.judged() > self.budget()
    }

    /// The sample a verdict rests on: the worst one where a step ran a few
    /// dozen times, the 99th percentile where it ran hundreds. A held key
    /// takes a thousand frames in five seconds, and one of a thousand being
    /// late is the machine having a bad moment — a step that misses often
    /// enough to be the program's fault misses more than one in a hundred.
    fn judged(&self) -> Duration {
        if self.times.len() >= 200 { self.percentile(0.99) } else { self.max() }
    }

    fn record<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let value = f();
        self.times.push(start.elapsed());
        value
    }

    /// A duration measured elsewhere — by the GPU's clock, or around a
    /// sequence of steps already recorded individually.
    fn add(&mut self, took: Duration) {
        self.times.push(took);
    }

    fn mean(&self) -> Duration {
        if self.times.is_empty() {
            return Duration::ZERO;
        }
        self.times.iter().sum::<Duration>() / self.times.len() as u32
    }

    fn percentile(&self, fraction: f64) -> Duration {
        let mut sorted = self.times.clone();
        sorted.sort();
        if sorted.is_empty() {
            return Duration::ZERO;
        }
        let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
        sorted[index]
    }

    fn max(&self) -> Duration {
        self.times.iter().copied().max().unwrap_or_default()
    }
}

/// A scenario's steps, printed as one block.
struct Report {
    title: String,
    note: Option<String>,
    rows: Vec<Samples>,
}

impl Report {
    fn new(title: impl Into<String>) -> Self {
        Report { title: title.into(), note: None, rows: Vec::new() }
    }

    fn push(&mut self, samples: Samples) {
        self.rows.push(samples);
    }

    /// True when the window's thread missed a 60 Hz frame.
    ///
    /// On a quiet machine the worst sample is the one that counts: one
    /// dropped frame is one visible stutter. On a busy machine any single
    /// sample may be someone else's compile, so the median is judged
    /// instead — a program that misses the budget half the time is broken
    /// under any amount of load, and nothing else can be concluded.
    fn stutters(&self, quiet: bool) -> bool {
        self.rows.iter().filter(|row| matches!(row.thread, Thread::Window | Thread::Gpu)).any(|row| {
            if quiet { row.over_budget() } else { row.percentile(0.5) > row.budget() }
        })
    }

    /// True when a repeating input arrived faster than a whole cycle of
    /// handling it finished — the point where a held key outruns the
    /// program and the list keeps moving after the finger lifts.
    fn falls_behind(&self, quiet: bool) -> bool {
        self.rows.iter().filter(|row| row.thread == Thread::Cycle).any(|row| {
            if quiet { row.over_budget() } else { row.percentile(0.5) > row.budget() }
        })
    }

    /// True when a worker took long enough for the reader to see stale rows.
    fn lags(&self, quiet: bool) -> bool {
        self.rows.iter().filter(|row| row.thread == Thread::Worker).any(|row| {
            if quiet { row.over_budget() } else { row.percentile(0.5) > row.budget() }
        })
    }

    fn print(&self) {
        println!("\n{}", self.title);
        if let Some(note) = &self.note {
            println!("  {note}");
        }
        println!(
            "  {:<34} {:>9} {:>9} {:>9} {:>7}",
            "step", "median", "p95", "worst", "n"
        );
        for row in &self.rows {
            // Flagged on the same sample the verdict below rests on, so a
            // table with no flag in it cannot end in a failure.
            let judged = row.judged();
            let flag = match row.thread {
                Thread::Window | Thread::Gpu if judged > FRAME_BUDGET => "  DROPPED FRAME",
                Thread::Window | Thread::Gpu if judged > HEADROOM => "  no headroom",
                Thread::Cycle if judged > REPEAT_INTERVAL => "  FALLS BEHIND THE KEY",
                Thread::Worker if judged > RESULT_BUDGET => "  RESULTS LATE",
                _ => "",
            };
            println!(
                "  {:<34} {:>9} {:>9} {:>9} {:>7}{}",
                row.label,
                ms(row.percentile(0.5)),
                ms(row.percentile(0.95)),
                ms(row.max()),
                row.times.len(),
                flag,
            );
        }
    }
}

fn ms(d: Duration) -> String {
    format!("{:.2}ms", d.as_secs_f64() * 1000.0)
}

/// The window's state, minus the window. Painting mirrors `App::paint`'s
/// pane loop; the modal chrome it draws on top of the panes is left out
/// because none of these scenarios opens a modal.
struct Harness {
    text: TextRenderer,
    canvas: Canvas,
    layout: Layouts,
    scale: f64,
    font_size: f32,
    folders: TreeView,
    tags: TreeView,
    messages: MessagesList,
    body: BodyView,
    search_input: Option<TextInput>,
}

impl Harness {
    fn new(config: &Config, args: &Args) -> Result<Self, Box<dyn Error>> {
        Ok(Harness {
            text: TextRenderer::load_with(&config.ui.font.families, super::platform::monospace_families())?,
            canvas: Canvas::new(args.width, args.height),
            layout: Layouts::default(),
            scale: args.scale,
            font_size: config.ui.font.size,
            folders: TreeView::new("Folders", "no folders — run classify"),
            tags: TreeView::new("Tags", "no tags — run classify"),
            messages: {
                let mut list = MessagesList::new();
                list.configure(&config.ui);
                list
            },
            body: BodyView::new(config.ui.block_images),
            search_input: None,
        })
    }

    fn metrics(&self) -> UiMetrics {
        UiMetrics::new(&self.text, self.font_size, self.scale)
    }

    fn pane_rect(&self, pane: Pane) -> Rect {
        let (width, height) = (self.canvas.width as f64, self.canvas.height as f64);
        let resolved = self.layout.resolve(&[]);
        self.layout
            .frame(&resolved, width, height, self.scale)
            .rect_of_pane(pane)
            .unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 })
    }

    /// One frame, painted the way the window paints it.
    fn paint(&mut self) {
        let metrics = self.metrics();
        let (width, height) = (self.canvas.width as f64, self.canvas.height as f64);
        self.canvas.fill(style().window_bg);
        let resolved = self.layout.resolve(&[]);
        let frame = self.layout.frame(&resolved, width, height, self.scale);
        let mut fixed = super::panes::FixedPanes {
            folders: &mut self.folders,
            tags: &mut self.tags,
            messages: &mut self.messages,
            body: &mut self.body,
            search_input: self.search_input.as_ref(),
            search_end: None,
            search_has_keys: true,
            focus: super::scope::SidebarFocus::Folders,
        };
        for (content, rect) in frame.contents() {
            match content {
                Content::Pane(pane) => {
                    fixed.draw(pane, rect, &mut self.canvas, &mut self.text, &metrics);
                }
                Content::Dynamic(_) => {}
            }
        }
        for bar in frame.bars() {
            if bar.drawn {
                self.canvas.fill_rect(bar.rect, style().splitter);
            }
        }
    }
}

/// Puts a full list back under the harness.
///
/// Scenarios run in sequence against one harness, and several of them leave
/// the list holding whatever they were measuring — the search scenario ends
/// on the handful of rows its last keystroke matched. Anything that measures
/// scrolling, threading or marking has to start from a full list, or it
/// measures a list with nothing in it.
fn fill_list(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<usize, Box<dyn Error>> {
    let rows = query::run_query(store, "", LIST_LIMIT, now)?;
    let count = rows.len();
    harness.messages.set_rows("Recent".to_string(), rows);
    harness.messages.unmark_all();
    Ok(count)
}

/// A single printable character arriving from the keyboard.
fn typed(character: char) -> (Key, String) {
    let text = character.to_string();
    (Key::Character(text.as_str().into()), text)
}

pub fn main(args: &[String]) -> Result<(), Box<dyn Error>> {
    let args = parse_args(args)?;
    // The reader's own font is what gets shaped, so the real configuration
    // is the one to measure; a run with no config directory to write to
    // falls back to the shipped defaults rather than refusing to measure.
    let config = Config::load().or_else(|_| Config::from_user_toml(""))?;
    let store = EmailStore::open_read_only(&args.db)?;
    let now = chrono::Utc::now().timestamp();

    println!("inboxctl-uibench");
    println!("  store   {}", args.db.display());
    println!("  frame   {}x{} at {}x", args.width, args.height, args.scale);
    println!("  budget  {} per frame ({REFRESH_HZ}Hz)", ms(FRAME_BUDGET));
    print_store_health(&args.db, &store);
    let quiet_before = report_machine("before");

    // The blit is measured where there is a GPU to measure it on; a run
    // without one still reports everything up to the pixel buffer rather
    // than refusing to start.
    let mut blitter = match Blitter::new(args.width as u32, args.height as u32) {
        Ok(blitter) => {
            println!(
                "  gpu     {} ({}), {}",
                blitter.adapter,
                blitter.backend,
                if blitter.has_gpu_clock() {
                    "timestamp queries available"
                } else {
                    "no timestamp queries — the blit is timed from outside only"
                }
            );
            Some(blitter)
        }
        Err(error) => {
            println!("  gpu     unavailable ({error}); the blit is not measured");
            None
        }
    };

    let mut harness = Harness::new(&config, &args)?;
    let mut reports = vec![
        scenario_cold_frame(&mut harness, &store, &args, now)?,
        scenario_typing(&mut harness, &store, &args, now)?,
        scenario_walking(&mut harness, &store, now)?,
        scenario_holding_j(&mut harness, &store, &args, blitter.as_mut(), now)?,
        scenario_scrolling(&mut harness, &store, now)?,
        scenario_threading(&mut harness, &store, now)?,
        scenario_marking(&mut harness, &store, now)?,
        scenario_display_rules(&mut harness, &store, now)?,
    ];
    reports.extend(scenario_display_rules_at_scale(&mut harness, &store, &args, now)?);
    reports.push(scenario_body(&mut harness, &store)?);
    reports.push(scenario_sidebar(&mut harness));
    reports.push(scenario_picker(&mut harness));
    reports.push(scenario_editor_reports(&mut harness));
    reports.push(scenario_folder_switch(&mut harness, &store, &args)?);
    reports.push(scenario_resize(&mut harness, &args));
    // Checked before the scenario that deliberately loads the machine, so
    // the reading is about the machine and not about this program.
    let quiet_after = report_machine("after");
    reports.push(scenario_under_load(&mut harness, &args, now)?);

    for report in &reports {
        report.print();
    }

    let quiet = quiet_before && quiet_after;
    let stuttering: Vec<&str> =
        reports.iter().filter(|r| r.stutters(quiet)).map(|r| r.title.as_str()).collect();
    let lagging: Vec<&str> =
        reports.iter().filter(|r| r.lags(quiet)).map(|r| r.title.as_str()).collect();
    let behind: Vec<&str> =
        reports.iter().filter(|r| r.falls_behind(quiet)).map(|r| r.title.as_str()).collect();
    println!();
    if !quiet {
        println!(
            "this machine was busy with other work, so the worst sample of anything here\n\
             may be someone else's; only the medians are judged below."
        );
    }
    if !lagging.is_empty() {
        println!("results arrived late in: {}", lagging.join(", "));
    }
    if !behind.is_empty() {
        println!(
            "input arrived faster than it could be handled in: {} (repeats every {})",
            behind.join(", "),
            ms(REPEAT_INTERVAL)
        );
    }
    if stuttering.is_empty() {
        let held = if quiet { "every frame" } else { "every median frame" };
        println!("{held} held its {REFRESH_HZ}Hz budget ({}).", ms(FRAME_BUDGET));
        Ok(())
    } else {
        println!("dropped frames in: {}", stuttering.join(", "));
        Err("the window's thread stalled under at least one scenario".into())
    }
}

/// The write-ahead log belongs in a latency report because it is unbounded:
/// it is only reset when a checkpoint finds no reader mid-snapshot, and the
/// window keeps six reader connections open for as long as it runs. Its
/// measured cost to a warm read is small; what it costs is disk, without
/// limit, and it is the first thing to rule out when reads are slow.
fn print_store_health(path: &Path, store: &EmailStore) {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let db = size(path);
    let wal = size(&PathBuf::from(format!("{}-wal", path.display())));
    println!(
        "  size    {:.2} GB database, {:.2} GB write-ahead log",
        db as f64 / 1e9,
        wal as f64 / 1e9
    );
    if wal > db / 2 && wal > 100_000_000 {
        println!(
            "  WARNING the write-ahead log is {:.0}% of the database and is never reset\n\
             \x20         while a reader connection is open across a checkpoint. Compare a\n\
             \x20         `VACUUM INTO` copy with --db to see what it costs this store.",
            wal as f64 / db.max(1) as f64 * 100.0
        );
    }
    if let Ok(count) = store.message_count() {
        println!("  corpus  {count} messages");
    }
}

/// The first frame after launch, and then the same frame repainted. The gap
/// between them is what the shaped-text cache is worth: a repaint of an
/// unchanged screen should shape nothing at all.
fn scenario_cold_frame(
    harness: &mut Harness,
    store: &EmailStore,
    args: &Args,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("opening the window");

    let mut sidebar = Samples::worker("read sidebar (store)");
    let inputs =
        SidebarInputs { account_names: account_names(store)?, count_rules: BadgeRules::default() };
    let (folders, paints, tags, ranked) =
        sidebar.record(|| collection_sidebar(store, &inputs))?;
    report.push(sidebar);

    let groups: Vec<TreeGroup> = folders
        .accounts
        .iter()
        .map(|(id, counts, entries)| TreeGroup {
            key: format!("account:{id}"),
            label: format!("Account {id}"),
            counts: counts.clone(),
            key_prefix: format!("folder:{id}:"),
            entries: entries.clone(),
            separators: Vec::new(),
            ranked: ranked.clone(),
        })
        .collect();
    harness.folders.set_count_paints(&paints);
    let filed = TreeLoose {
        key_prefix: super::FILED_KEY_PREFIX.to_string(),
        entries: folders.filed.clone(),
        separators: Vec::new(),
        ranked: ranked.clone(),
        paints: Vec::new(),
    };
    harness.folders.set_grouped_entries(&groups, &filed);
    harness.tags.set_entries(&tags);

    let mut recent = Samples::worker("read the recent list (store)");
    let rows = recent.record(|| query::run_query(store, "", LIST_LIMIT, now))?;
    report.push(recent);
    let first = rows.first().map(|row| row.id);
    harness.messages.set_rows("Recent".to_string(), rows);

    if let Some(id) = first {
        let mut body = Samples::worker("read the first message (store)");
        let message = body.record(|| store.get_message(id))?;
        report.push(body);
        harness.body.set_message(message);
    }

    let mut cold = Samples::frame("first frame (nothing shaped yet)");
    cold.record(|| harness.paint());
    report.push(cold);

    let mut warm = Samples::frame("repaint, unchanged");
    for _ in 0..30 {
        warm.record(|| harness.paint());
    }
    report.push(warm);

    report.note = Some(format!(
        "{} folders, {} tags, {} rows, {}x{}",
        groups.iter().map(|g| g.entries.len()).sum::<usize>(),
        tags.len(),
        harness.messages.rows.len(),
        args.width,
        args.height,
    ));
    Ok(report)
}

/// `/` then the query, one character at a time — the sequence that stalled.
///
/// Each character costs the reader two frames: the one that shows the
/// character, painted straight away, and the one that shows the results,
/// painted when the search worker answers. The worker's own time is
/// measured beside them because it is what the second frame waits on, even
/// though it does not run here.
fn scenario_typing(
    harness: &mut Harness,
    store: &EmailStore,
    args: &Args,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new(format!("typing \"/{}\" into the message list", args.query));

    let mut open = Samples::frame("`/` opens the field");
    open.record(|| harness.search_input = Some(TextInput::new(String::new())));
    open.record(|| harness.paint());
    report.push(open);

    let mut key = Samples::frame("keystroke handling");
    let mut echo = Samples::frame("frame showing the character");
    let mut worker = Samples::worker("search query (worker thread)");
    let mut apply = Samples::frame("taking the results");
    let mut results = Samples::frame("frame showing the results");

    let mut typed_so_far = String::new();
    for character in args.query.chars() {
        let (logical, text) = typed(character);
        let press = KeyPress {
            key: &logical,
            key_unmodified: None,
            text: Some(&text),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        };
        let input = harness.search_input.as_mut().expect("field is open");
        key.record(|| input.key(&press));
        echo.record(|| harness.paint());

        typed_so_far.push(character);
        // The window debounces a typing burst, so not every keystroke runs a
        // query; measuring every one is the pessimistic reading, and the
        // last character's is the one nobody can debounce away.
        let rows = worker.record(|| query::run_search(store, &typed_so_far, LIST_LIMIT, now))?;
        let count = rows.len();
        // Per keystroke, because the cost is not spread evenly across them:
        // the first character or two matches most of the corpus, and those
        // are the ones the reader waits on.
        let took = *worker.times.last().expect("just recorded");
        apply.record(|| harness.messages.set_rows(typed_so_far.clone(), rows));
        results.record(|| harness.paint());
        println!("  typed {typed_so_far:<20} {count:>4} rows in {:>8}", ms(took));
    }

    report.push(key);
    report.push(echo);
    report.push(worker);
    report.push(apply);
    report.push(results);
    Ok(report)
}

/// `j` down the list and back up with `k`, repainting each step — the
/// fastest input the program takes, and the one a held key repeats.
fn scenario_walking(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("walking the list with j/k");
    let rows = fill_list(harness, store, now)?;
    report.note = Some(format!("{rows} rows"));
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);

    let mut step = Samples::frame("selection moves");
    let mut frame = Samples::frame("frame after the move");
    let mut body = Samples::worker("read the message (worker thread)");
    let mut show = Samples::frame("frame showing the message");

    for round in 0..80 {
        let action = if round < 40 { ListAction::NextRow } else { ListAction::PrevRow };
        step.record(|| harness.messages.select(action, rect, &metrics));
        frame.record(|| harness.paint());
        let Some(id) = harness.messages.selected else { continue };
        let message = body.record(|| store.get_message(id))?;
        harness.body.set_message(message);
        show.record(|| harness.paint());
    }

    report.push(step);
    report.push(frame);
    report.push(body);
    report.push(show);
    Ok(report)
}

/// `j` held down, for as long as a reader holds it.
///
/// [`scenario_walking`] takes 80 steps and asks what one costs. This asks
/// the question a held key actually raises: with the next repeat already on
/// its way before the last frame is done, what is the time between one
/// message being selected and the next — and how many messages a second
/// does that come to. It is the whole cycle, not a part of it: the
/// selection move, the repaint, and the frame's trip through the GPU.
///
/// The body read is deliberately outside the cycle. It runs on a worker in
/// the live window, so a held `j` outruns it and the reader sees the list
/// move with the body catching up behind — measuring it here would report a
/// rate no reader ever waits for.
///
/// The walk reverses at the ends of the list rather than stopping there: a
/// held key that has reached the last row repaints a list that no longer
/// moves, which is a cheaper frame than the one being measured.
fn scenario_holding_j(
    harness: &mut Harness,
    store: &EmailStore,
    args: &Args,
    mut blitter: Option<&mut Blitter>,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("holding `j` on the message list");
    let rows = fill_list(harness, store, now)?;
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);
    harness.messages.select(ListAction::FirstRow, rect, &metrics);

    let mut switch = Samples::cycle("one switch, end to end");
    let mut step = Samples::frame("the selection moves");
    let mut paint = Samples::frame("the panes repaint");
    let mut submit = Samples::frame("the frame is uploaded and queued");
    let mut complete = Samples::cycle("the blit finishes (waited for)");
    let mut render = Samples::gpu("the GPU draws the frame");

    // Screenshots come from three points in the hold, and each is the frame
    // the GPU produced, read back off the target: a run that cannot open a
    // window can still show what it drew.
    let mut shots: Vec<(usize, Vec<u8>)> = Vec::new();
    let shot_at = |taken: usize, elapsed: Duration, hold: Duration| {
        taken == 1 || (elapsed * 2 >= hold && elapsed * 2 < hold + Duration::from_millis(40))
    };

    let mut down = true;
    let mut previous = harness.messages.selected;
    let mut moved = 0_usize;
    let start = Instant::now();
    while start.elapsed() < args.hold {
        let began = Instant::now();
        let action = if down { ListAction::NextRow } else { ListAction::PrevRow };
        step.record(|| harness.messages.select(action, rect, &metrics));
        paint.record(|| harness.paint());
        if let Some(blitter) = blitter.as_deref_mut() {
            let blit = blitter.blit(&harness.canvas.pixels)?;
            submit.add(blit.submit);
            complete.add(blit.complete);
            if let Some(gpu) = blit.gpu {
                render.add(gpu);
            }
        }
        switch.add(began.elapsed());

        if harness.messages.selected != previous {
            moved += 1;
        } else {
            // Clamped at an end of the list: turn around and keep holding.
            down = !down;
        }
        previous = harness.messages.selected;

        if let Some(blitter) = blitter.as_deref_mut()
            && args.shots.is_some()
            && shot_at(switch.times.len(), start.elapsed(), args.hold)
        {
            shots.push((switch.times.len(), blitter.capture()?));
        }
    }
    let held = start.elapsed();
    let taken = switch.times.len();

    if let (Some(dir), Some(blitter)) = (&args.shots, blitter) {
        std::fs::create_dir_all(dir)?;
        shots.push((taken, blitter.capture()?));
        for (index, (at, pixels)) in shots.iter().enumerate() {
            let path = dir.join(format!("hold-j-{index}-switch-{at}.png"));
            write_png(&path, pixels, args.width as u32, args.height as u32)?;
            println!(
                "  wrote {} — switch {at}, {}",
                path.display(),
                describe_frame(pixels)
            );
        }
    }

    report.note = Some(format!(
        "{rows} rows, `j` held {:.1}s: {taken} switches ({moved} of them onto a new message), \
         {:.1} per second, {} between them on average",
        held.as_secs_f64(),
        taken as f64 / held.as_secs_f64(),
        ms(switch.mean()),
    ));

    report.push(switch);
    report.push(step);
    report.push(paint);
    if !submit.times.is_empty() {
        report.push(submit);
        report.push(complete);
    }
    if !render.times.is_empty() {
        report.push(render);
    }
    Ok(report)
}

/// What a read-back frame contains, in one line.
///
/// A blit that drew nothing is timed exactly like one that drew the window,
/// so a screenshot is only evidence if something says it is not a flat
/// rectangle of one color.
fn describe_frame(rgba: &[u8]) -> String {
    let mut colors: HashMap<[u8; 3], usize> = HashMap::new();
    for pixel in rgba.as_chunks::<4>().0.iter().step_by(7) {
        *colors.entry([pixel[0], pixel[1], pixel[2]]).or_default() += 1;
    }
    let sampled: usize = colors.values().sum();
    let mut common: Vec<_> = colors.iter().collect();
    common.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
    match common.first() {
        Some((color, count)) => format!(
            "{} distinct colors, most common #{:02x}{:02x}{:02x} over {:.0}% of it",
            colors.len(),
            color[0],
            color[1],
            color[2],
            **count as f64 / sampled.max(1) as f64 * 100.0
        ),
        None => "empty".to_string(),
    }
}

/// Every way the list moves. Each brings rows into view that have never
/// been shaped, which is where a list pays for its length — and they differ
/// in how many arrive at once: a wheel tick uncovers three rows, a page
/// uncovers a screenful, and a dragged scrollbar can uncover the far end of
/// the list from a standing start.
fn scenario_scrolling(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("scrolling the message list");
    let rows = fill_list(harness, store, now)?;
    report.note = Some(format!("{rows} rows"));
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);
    let page = (rect.h - metrics.header_height).max(metrics.row_height);

    let mut wheel = Samples::frame("frame per wheel tick (3 rows)");
    for tick in 0..120 {
        let delta = if tick < 60 { metrics.row_height * 3.0 } else { -metrics.row_height * 3.0 };
        harness.messages.scroll_by(delta, rect, &metrics);
        wheel.record(|| harness.paint());
    }
    report.push(wheel);

    // A flick of the trackpad: a screenful per frame, so every row painted
    // is one the frame before did not touch.
    let mut fling = Samples::frame("frame per fling (a screenful)");
    for step in 0..60 {
        let delta = if step < 30 { page } else { -page };
        harness.messages.scroll_by(delta, rect, &metrics);
        fling.record(|| harness.paint());
    }
    report.push(fling);

    // The far end of the list, where the scroll offset is largest and the
    // subject column has had the most chances to widen.
    let mut bottom = Samples::frame("frame at the end of the list");
    harness.messages.scroll_by(-f64::from(u32::MAX), rect, &metrics);
    for _ in 0..20 {
        bottom.record(|| harness.paint());
    }
    report.push(bottom);
    harness.messages.scroll_by(f64::from(u32::MAX), rect, &metrics);

    // Sideways: each step re-measures the subjects on screen to decide how
    // far the column may travel.
    let mut sideways = Samples::frame("frame per sideways step");
    for step in 0..40 {
        let delta = if step < 20 { -metrics.pad * 4.0 } else { metrics.pad * 4.0 };
        harness.messages.scroll_horizontally(delta, rect, &metrics, &harness.text as &dyn Measure);
        sideways.record(|| harness.paint());
    }
    report.push(sideways);

    // Dragging the scrollbar: the pointer moves continuously and the list
    // jumps wherever it points, with no locality between frames.
    let mut dragged = Samples::frame("frame per scrollbar drag step");
    let x = rect.right() - metrics.pad;
    harness.messages.scrollbar_pressed(x, rect.y + metrics.header_height + 1.0, rect, &metrics);
    for step in 0..60 {
        let travel = (step as f64 / 60.0) * (rect.h - metrics.header_height);
        harness.messages.scrollbar_dragged(rect.y + metrics.header_height + travel, rect, &metrics);
        dragged.record(|| harness.paint());
    }
    harness.messages.scrollbar_released();
    report.push(dragged);
    Ok(report)
}

/// `o t`: the same rows as a reply tree. Grouping walks every row and the
/// guides are traced through the whole list, so this is the one list
/// operation whose cost is in the rows off screen as well as on.
fn scenario_threading(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("threading the list");
    let rows = fill_list(harness, store, now)?;
    report.note = Some(format!("{rows} rows"));
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);

    let mut toggle = Samples::frame("regrouping into threads");
    let mut frame = Samples::frame("frame, threaded");
    let mut scroll = Samples::frame("frame per wheel tick, threaded");
    for round in 0..10 {
        toggle.record(|| harness.messages.toggle_threading(rect, &metrics));
        // Half the rounds paint flat and half threaded, so both are timed
        // the same number of times.
        frame.record(|| harness.paint());
        if round % 2 == 0 {
            for tick in 0..12 {
                let step = if tick < 6 { 1.0 } else { -1.0 };
                harness.messages.scroll_by(step * metrics.row_height * 3.0, rect, &metrics);
                scroll.record(|| harness.paint());
            }
        }
    }
    report.push(toggle);
    report.push(frame);
    report.push(scroll);
    Ok(report)
}

/// Space down a run of rows. Every marked row paints a second background
/// band under its text.
fn scenario_marking(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("marking a run of messages");
    let rows = fill_list(harness, store, now)?;
    report.note = Some(format!("{rows} rows"));
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);
    let mut mark = Samples::frame("space marks the row");
    let mut frame = Samples::frame("frame with the marks");
    for _ in 0..60 {
        harness.messages.select(ListAction::NextRow, rect, &metrics);
        mark.record(|| harness.messages.toggle_marked());
        frame.record(|| harness.paint());
    }
    harness.messages.unmark_all();
    report.push(mark);
    report.push(frame);
    Ok(report)
}

/// Display rules applied to the loaded rows.
///
/// An `align` column is the rightmost gap end among the rows on screen, so
/// it is re-measured every frame rather than memoized like a subject width.
/// A list under rules is the most expensive list the program paints, and it
/// is what a reader who writes rules sees all day.
fn scenario_display_rules(
    harness: &mut Harness,
    store: &EmailStore,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("the list under display rules");
    let listed = fill_list(harness, store, now)?;
    // Exercised deliberately: a colour is free, but `match` runs a regexp
    // per row and `align` re-measures the band on screen every frame.
    let rules = parse_display_rules(
        "is:unread -> color:from cyan\n\
         all -> match:msg /[A-Z][a-z]+/ color yellow\n\
         all -> align:msg /\\S/ /\\s\\S+$/\n",
    )
    .map_err(|error| format!("bench display rules: {error}"))?;
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::MessageList);
    // The window evaluates the band it can draw from, so the benchmark asks
    // the same question of the same rows.
    let band = harness.messages.context_band(rect, &metrics);
    let ids = harness.messages.band_ids(band.clone());

    let mut evaluate = Samples::worker("evaluating the rules (worker thread)");
    let rewrites = evaluate.record(|| rules.evaluate(store, &ids, now, &[]))?;
    report.push(evaluate);
    report.note = Some(format!(
        "{} of {} rows in the band rewritten, {listed} loaded",
        rewrites.len(),
        ids.len()
    ));

    let mut apply = Samples::frame("taking the rewrites");
    apply.record(|| harness.messages.set_rewrites(rewrites));
    report.push(apply);
    let mut frame = Samples::frame("frame under rules");
    for _ in 0..20 {
        frame.record(|| harness.paint());
    }
    report.push(frame);

    let mut scrolled = Samples::frame("frame per wheel tick, under rules");
    let mut again = Samples::worker("re-evaluating the band scrolled onto (worker thread)");
    let mut evaluated = band;
    for tick in 0..60 {
        let step = if tick < 30 { 1.0 } else { -1.0 };
        harness.messages.scroll_by(step * metrics.row_height * 3.0, rect, &metrics);
        scrolled.record(|| harness.paint());
        let visible = harness.messages.visible_band(rect, &metrics);
        if visible.start < evaluated.start || visible.end > evaluated.end {
            evaluated = harness.messages.context_band(rect, &metrics);
            let ids = harness.messages.band_ids(evaluated.clone());
            let rewrites = again.record(|| rules.evaluate(store, &ids, now, &[]))?;
            harness.messages.set_rewrites(rewrites);
        }
    }
    report.push(scrolled);
    report.push(again);

    harness.messages.set_rewrites(HashMap::new());
    Ok(report)
}

/// The same list under a display-rules file that grew.
///
/// [`scenario_display_rules`] answers what three rules cost. This answers
/// what a thousand cost, which is a different question in two places: the
/// worker compiles and evaluates every rule against every loaded row before
/// the list can be restyled, and the frame then draws whatever those rules
/// accumulated — a row carrying two hundred prefixes is a row with more text
/// on it than the message has.
///
/// Rules are drawn from the store's own senders, folders and subject words,
/// so they match the way a reader's own file matches. A file of rules that
/// missed everything would report the cheap case and call it the cost.
fn scenario_display_rules_at_scale(
    harness: &mut Harness,
    store: &EmailStore,
    args: &Args,
    now: i64,
) -> Result<Vec<Report>, Box<dyn Error>> {
    let vocabulary = Vocabulary::sample(store)?;
    let mut reports = Vec::new();
    for &count in &args.rule_counts {
        let mut report = Report::new(format!("the list under {count} display rules"));
        let listed = fill_list(harness, store, now)?;
        let text = bench_rules::display_rules(&vocabulary, count, 0x5EED);
        let rules = parse_display_rules(&text)
            .map_err(|error| format!("bench display rules ({count}): {error}"))?;
        let metrics = harness.metrics();
        let rect = harness.pane_rect(Pane::MessageList);
        let band = harness.messages.context_band(rect, &metrics);
        let ids = harness.messages.band_ids(band.clone());

        let mut evaluate = Samples::worker("evaluating the rules (worker thread)");
        let mut rewrites = HashMap::new();
        for _ in 0..3 {
            rewrites = evaluate.record(|| rules.evaluate(store, &ids, now, &[]))?;
        }
        report.note = Some(format!(
            "{} of {} rows in the band rewritten, {listed} loaded",
            rewrites.len(),
            ids.len()
        ));
        report.push(evaluate);

        let mut apply = Samples::frame("taking the rewrites");
        apply.record(|| harness.messages.set_rewrites(rewrites));
        report.push(apply);
        let mut frame = Samples::frame("frame under rules");
        for _ in 0..20 {
            frame.record(|| harness.paint());
        }
        report.push(frame);

        let mut scrolled = Samples::frame("frame per wheel tick, under rules");
        let mut again = Samples::worker("re-evaluating the band scrolled onto (worker thread)");
        let mut evaluated = band;
        for tick in 0..60 {
            let step = if tick < 30 { 1.0 } else { -1.0 };
            harness.messages.scroll_by(step * metrics.row_height * 3.0, rect, &metrics);
            scrolled.record(|| harness.paint());
            let visible = harness.messages.visible_band(rect, &metrics);
            if visible.start < evaluated.start || visible.end > evaluated.end {
                evaluated = harness.messages.context_band(rect, &metrics);
                let ids = harness.messages.band_ids(evaluated.clone());
                let rewrites = again.record(|| rules.evaluate(store, &ids, now, &[]))?;
                harness.messages.set_rewrites(rewrites);
            }
        }
        report.push(scrolled);
        report.push(again);

        harness.messages.set_rewrites(HashMap::new());
        reports.push(report);
    }
    Ok(reports)
}

/// Reading a long message: scrolling its body, and dragging a selection
/// through it. Body text is wrapped and shaped rather than laid out in
/// fixed rows, so its cost follows the message and not the pane.
fn scenario_body(harness: &mut Harness, store: &EmailStore) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("reading a long message");
    let Some((id, length)) = longest_body(store)? else {
        report.note = Some("no message bodies in this store".to_string());
        return Ok(report);
    };
    report.note = Some(format!("message {id}, {} KB of text", length / 1024));

    let mut load = Samples::worker("read the message (worker thread)");
    let message = load.record(|| store.get_message(id))?;
    report.push(load);

    let mut show = Samples::frame("frame showing it");
    harness.body.set_message(message);
    show.record(|| harness.paint());
    report.push(show);

    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::Message);
    let mut scrolled = Samples::frame("frame per wheel tick in the body");
    for tick in 0..120 {
        let step = if tick < 60 { 1.0 } else { -1.0 };
        harness.body.scroll_by(step * metrics.line_height * 3.0, rect, &metrics);
        scrolled.record(|| harness.paint());
    }
    report.push(scrolled);

    // A selection drag: one frame per pointer move, each re-resolving where
    // the pointer sits in wrapped text.
    let mut dragged = Samples::frame("frame per selection drag step");
    let start_y = rect.y + metrics.header_height + metrics.line_height;
    harness.body.text_pressed(rect.x + metrics.pad, start_y, rect, &metrics, &harness.text);
    for step in 0..60 {
        let y = start_y + (step as f64 / 60.0) * (rect.h - metrics.header_height * 2.0);
        let x = rect.x + metrics.pad + (step as f64 * metrics.pad);
        harness.body.text_dragged(x, y, rect, &metrics, &harness.text);
        dragged.record(|| harness.paint());
    }
    let end_y = start_y + (rect.h - metrics.header_height * 2.0);
    harness.body.text_released(rect.x + metrics.pad, end_y, rect, &metrics, &harness.text);
    report.push(dragged);

    // Resizing rewraps the body, so the pane's width changing costs the
    // whole message again. Measured here, with the long message
    // deliberately open, rather than left to contaminate whatever scenario
    // happened to run next.
    let width = harness.canvas.width;
    let mut resized = Samples::frame("frame per resize step, this message open");
    for step in 0..30 {
        harness.canvas.resize(width - (step % 15) * (width / 60), harness.canvas.height);
        resized.record(|| harness.paint());
    }
    harness.canvas.resize(width, harness.canvas.height);
    report.push(resized);

    // Put a typical message back: every scenario after this one would
    // otherwise be measuring the longest body in the store.
    if let Some(row) = harness.messages.rows.first() {
        let typical = store.get_message(row.id)?;
        harness.body.set_message(typical);
    }
    Ok(report)
}

/// Ctrl-J/Ctrl-K down the folder tree, and folding an account away. Folding
/// rebuilds the visible rows from the tree.
fn scenario_sidebar(harness: &mut Harness) -> Report {
    let mut report = Report::new("walking the sidebar");
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::Folders);

    let mut step = Samples::frame("selection moves");
    let mut frame = Samples::frame("frame after the move");
    for round in 0..60 {
        let action = if round < 30 { ListAction::NextRow } else { ListAction::PrevRow };
        step.record(|| harness.folders.select_relative(action, rect, &metrics));
        frame.record(|| harness.paint());
    }
    report.push(step);
    report.push(frame);

    let mut fold = Samples::frame("folding the selection");
    let mut folded = Samples::frame("frame after folding");
    for round in 0..20 {
        fold.record(|| harness.folders.fold_selected(round % 2 == 0));
        folded.record(|| harness.paint());
    }
    report.push(fold);
    report.push(folded);

    let mut scrolled = Samples::frame("frame per wheel tick in the tree");
    for tick in 0..40 {
        let delta = if tick < 20 { metrics.row_height * 3.0 } else { -metrics.row_height * 3.0 };
        harness.folders.scroll_by(delta, rect, &metrics);
        scrolled.record(|| harness.paint());
    }
    report.push(scrolled);
    report
}

/// Measures editor reports without requiring a mailbox copy or its schema migration.
#[cfg(test)]
#[test]
#[ignore]
fn live_editor_report_latency() {
    let config = Config::from_user_toml("").unwrap();
    let mut harness = Harness::new(&config, &Args::default()).unwrap();
    let before = report_machine("before editor reports");
    let report = scenario_editor_reports(&mut harness);
    let after = report_machine("after editor reports");
    report.print();
    assert!(!report.stutters(before && after), "editor reports exceed the frame budget");
}

/// Applies and paints reports for a 120-line rule file.
fn scenario_editor_reports(harness: &mut Harness) -> Report {
    use super::widgets::editor::{Caret, EditorView, StatusRun};
    let mut report = Report::new("drawing child-editor reports");
    let mut editor = EditorView::new("editor".into(), "");
    let mut lines: Vec<String> = (0..120).map(|n| format!("Rule {n}: subject matches a phrase and assigns a tag")).collect();
    let metrics = harness.metrics();
    let rect = harness.pane_rect(Pane::Message);
    let mut motion = Samples::frame("cursor and search report, then paint");
    let mut typing = Samples::frame("changed buffer report, then paint");
    for tick in 0..240 {
        let row = tick % lines.len();
        motion.record(|| {
            editor.set_driven(lines.clone(), vec![Caret::at(row, 5)], vec![StatusRun::plain("normal")], "phrase");
            editor.draw(&mut harness.canvas, &mut harness.text, &metrics, rect);
        });
        lines[row].push('x');
        typing.record(|| {
            editor.set_driven(lines.clone(), vec![Caret::at(row, lines[row].len())], vec![StatusRun::plain("insert")], "phrase");
            editor.draw(&mut harness.canvas, &mut harness.text, &metrics, rect);
        });
    }
    report.push(motion);
    report.push(typing);
    report
}

/// Filters the folder and tag picker on each key.
fn scenario_picker(harness: &mut Harness) -> Report {
    let mut report = Report::new("filtering the `g` modal");
    let folders = harness.folders.all_entries().into_iter();
    let tags = harness.tags.all_entries().into_iter();
    let items: Vec<PickerItem> = folders
        .chain(tags)
        .map(|(label, key)| PickerItem { label, key })
        .collect();
    report.note = Some(format!("{} rows to filter", items.len()));
    let mut picker = Picker::new(items);

    let mut key = Samples::frame("keystroke filters the list");
    let mut frame = Samples::frame("frame showing the matches");
    let metrics = harness.metrics();
    let (width, height) = (harness.canvas.width as f64, harness.canvas.height as f64);
    let window = Rect { x: 0.0, y: 0.0, w: width, h: height };
    for character in "archive".chars() {
        let (logical, text) = typed(character);
        let press = KeyPress {
            key: &logical,
            key_unmodified: None,
            text: Some(&text),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        };
        key.record(|| picker.key(&press));
        frame.record(|| {
            harness.paint();
            picker.draw(&mut harness.canvas, &mut harness.text, &metrics, window);
        });
    }
    report.push(key);
    report.push(frame);
    report
}

/// The id of the longest stored body, and its length.
fn longest_body(store: &EmailStore) -> Result<Option<(i64, usize)>, Box<dyn Error>> {
    let conn = store.raw_connection();
    let mut stmt = conn.prepare(
        "SELECT message_id, length(body_text) AS n FROM message_text \
         WHERE body_text IS NOT NULL ORDER BY n DESC LIMIT 1",
    )?;
    let mut rows = stmt.query([])?;
    match rows.next()? {
        Some(row) => Ok(Some((row.get(0)?, row.get::<_, i64>(1)? as usize))),
        None => Ok(None),
    }
}

/// Clicking a folder in the sidebar: the read, then the frame it feeds.
fn scenario_folder_switch(
    harness: &mut Harness,
    store: &EmailStore,
    args: &Args,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new(format!("opening the {} folder", args.folder));
    let accounts = account_names(store)?;
    let Some(account) = accounts.first().cloned() else {
        report.note = Some("no accounts in this store".to_string());
        return Ok(report);
    };

    let mut read = Samples::worker("read the folder (worker thread)");
    let mut apply = Samples::frame("taking the rows");
    let mut frame = Samples::frame("frame showing the folder");
    for _ in 0..5 {
        let rows =
            read.record(|| store.list_account_folder(&account, &args.folder, LIST_LIMIT))?;
        apply.record(|| harness.messages.set_rows(args.folder.clone(), rows));
        frame.record(|| harness.paint());
    }
    report.push(read);
    report.push(apply);
    report.push(frame);
    Ok(report)
}

/// A live resize with an ordinary message open. macOS holds the last frame
/// on screen until a new one is presented, so every frame here is one the
/// reader watches for. The same sweep with a very long message open is
/// measured by [`scenario_body`], where that message is the point.
fn scenario_resize(harness: &mut Harness, args: &Args) -> Report {
    let mut report = Report::new("dragging the window edge");
    let mut frame = Samples::frame("frame per resize step");
    for step in 0..40 {
        let width = args.width - (step % 20) * (args.width / 60);
        harness.canvas.resize(width, args.height);
        frame.record(|| harness.paint());
    }
    harness.canvas.resize(args.width, args.height);
    report.push(frame);
    report
}

/// The same typing, with the store as busy as a live session keeps it.
///
/// The window is one of seven connections to the same file: the collection,
/// body, badge, rewrite and mark workers all read it, and a sync writes to
/// it. Measured alone, every read here is fast; what a reader waits on is a
/// read taken while the rest of the program is already reading, so this runs
/// the search again with the others working underneath it.
fn scenario_under_load(
    harness: &mut Harness,
    args: &Args,
    now: i64,
) -> Result<Report, Box<dyn Error>> {
    let mut report = Report::new("the same search, with the other workers reading");
    let store = EmailStore::open_read_only(&args.db)?;
    let accounts = account_names(&store)?;
    let Some(account) = accounts.first().cloned() else {
        report.note = Some("no accounts in this store".to_string());
        return Ok(report);
    };
    let ids: Vec<i64> = harness.messages.rows.iter().take(64).map(|row| row.id).collect();

    let stop = AtomicBool::new(false);
    let mut query = Samples::worker("search query (worker thread)");
    let mut apply = Samples::frame("taking the results");
    let mut frame = Samples::frame("frame showing the results");

    std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
        for worker in 0..5 {
            let (stop, path, ids) = (&stop, args.db.clone(), ids.clone());
            let (folder, account) = (args.folder.clone(), account.clone());
            scope.spawn(move || {
                let Ok(store) = EmailStore::open_read_only(&path) else { return };
                while !stop.load(Ordering::Relaxed) {
                    match worker {
                        0 => drop(store.list_account_folder(&account, &folder, LIST_LIMIT)),
                        1 => drop(query::run_query(&store, "is:unread", LIST_LIMIT, now)),
                        2 => drop(store.account_folder_paths(&account)),
                        _ => {
                            for id in &ids {
                                drop(store.get_message(*id));
                            }
                        }
                    }
                }
            });
        }

        let mut typed_so_far = String::new();
        for character in args.query.chars() {
            typed_so_far.push(character);
            let rows =
                query.record(|| query::run_search(&store, &typed_so_far, LIST_LIMIT, now))?;
            apply.record(|| harness.messages.set_rows(typed_so_far.clone(), rows));
            frame.record(|| harness.paint());
        }
        stop.store(true, Ordering::Relaxed);
        Ok(())
    })?;

    report.push(query);
    report.push(apply);
    report.push(frame);
    Ok(report)
}

fn account_names(store: &EmailStore) -> Result<Vec<String>, Box<dyn Error>> {
    let conn = store.raw_connection();
    let mut stmt = conn.prepare("SELECT DISTINCT account FROM messages ORDER BY account")?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names)
}
