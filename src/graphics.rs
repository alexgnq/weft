//! Kitty graphics protocol support (`U=1` Unicode placeholders).
//!
//! The change map, emblem, agent marks and findings bar all have Unicode fallbacks.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};

pub const ID_LOGO: u32 = 1;
pub const ID_AVATAR_CLAUDE: u32 = 2;
pub const ID_AVATAR_CODEX: u32 = 3;
pub const ID_AVATAR_COPILOT: u32 = 4;
pub const ID_AVATAR_GENERIC: u32 = 5;

const DYNAMIC_BASE: u32 = 100;
const DYNAMIC_SLOTS: u32 = 48;

/// Placeholder character from the Kitty graphics Unicode placeholder specification.
const PLACEHOLDER: char = '\u{10EEEE}';

/// First 48 combining diacritics from Kitty's `rowcolumn-diacritics.txt`.
const DIACRITICS: [char; 48] = [
    '\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}', '\u{033D}', '\u{033E}', '\u{033F}',
    '\u{0346}', '\u{034A}', '\u{034B}', '\u{034C}', '\u{0350}', '\u{0351}', '\u{0352}', '\u{0357}',
    '\u{035B}', '\u{0363}', '\u{0364}', '\u{0365}', '\u{0366}', '\u{0367}', '\u{0368}', '\u{0369}',
    '\u{036A}', '\u{036B}', '\u{036C}', '\u{036D}', '\u{036E}', '\u{036F}', '\u{0483}', '\u{0484}',
    '\u{0485}', '\u{0486}', '\u{0487}', '\u{0592}', '\u{0593}', '\u{0594}', '\u{0595}', '\u{0597}',
    '\u{0598}', '\u{0599}', '\u{059C}', '\u{059D}', '\u{059E}', '\u{059F}', '\u{05A0}', '\u{05A1}',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Claude,
    Codex,
    Copilot,
    Generic,
}

impl AgentKind {
    pub fn from_name(app: Option<&str>) -> Self {
        let s = app.unwrap_or("").split(':').next().unwrap_or_default().to_ascii_lowercase();
        if s.contains("claude") {
            AgentKind::Claude
        } else if s.contains("codex") || s.contains("openai") || s.contains("gpt") {
            AgentKind::Codex
        } else if s.contains("copilot") {
            AgentKind::Copilot
        } else {
            AgentKind::Generic
        }
    }

    pub fn image_id(self) -> u32 {
        match self {
            AgentKind::Claude => ID_AVATAR_CLAUDE,
            AgentKind::Codex => ID_AVATAR_CODEX,
            AgentKind::Copilot => ID_AVATAR_COPILOT,
            AgentKind::Generic => ID_AVATAR_GENERIC,
        }
    }
}

pub struct Graphics {
    cell_px: (u16, u16),
    uploaded: HashSet<u32>,
    pending: Vec<String>,
    dynamic_cache: HashMap<String, u32>,
    visible: HashSet<u32>,
    next_dynamic: u32,
    capture: Option<HashMap<u32, Image>>,
}

pub struct Image {
    pub cols: u16,
    pub rows: u16,
    pub width: u16,
    pub height: u16,
    pub pixels: String,
}

/// A change's topology, independent of terminal size. The two strands share the
/// build node but checks and the review loop can finish in either order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weave {
    pub preview: bool,
    pub started: bool,
    pub pr: bool,
    pub passes: u32,
    pub decisions: [usize; 3],
    pub ci: Check,
    pub ready: bool,
    pub closed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Unknown,
    Running,
    Passed,
    Failed,
}

impl Graphics {
    /// Probes the terminal for Kitty graphics protocol support (`a=q`).
    /// Returns `None` outside a real TTY, when `REXO_NO_GRAPHICS=1`, or when unsupported.
    pub fn detect() -> Option<Self> {
        if std::env::var_os("REXO_NO_GRAPHICS").is_some() {
            return None;
        }
        if std::env::var("TERM").ok().as_deref() == Some("dumb") {
            return None;
        }
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return None;
        }
        if !probe_kitty() {
            return None;
        }
        let cell_px = query_cell_px();
        Some(Self::with_cell_px(cell_px))
    }

    pub fn with_cell_px(cell_px: (u16, u16)) -> Self {
        Self::new(cell_px, None)
    }

    pub fn for_demo() -> Self {
        Self::new((16, 32), Some(HashMap::new()))
    }

    pub fn images(&self) -> Option<&HashMap<u32, Image>> {
        self.capture.as_ref()
    }

    fn new(cell_px: (u16, u16), capture: Option<HashMap<u32, Image>>) -> Self {
        let mut g = Graphics {
            capture,
            cell_px,
            uploaded: HashSet::new(),
            pending: Vec::new(),
            dynamic_cache: HashMap::new(),
            visible: HashSet::new(),
            next_dynamic: 0,
        };
        g.ensure_static();
        g
    }

    /// Ensures the fixed emblems are queued for upload.
    pub fn ensure_static(&mut self) {
        let (cw, ch) = self.cell_px;
        let w = (cw * 2).clamp(16, 96);
        let h = ch.clamp(14, 64);
        if !self.uploaded.contains(&ID_LOGO) {
            let px = render_logo(w, h);
            self.queue_upload(ID_LOGO, 2, 1, w, h, &px);
        }
        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Copilot, AgentKind::Generic] {
            let id = kind.image_id();
            if !self.uploaded.contains(&id) {
                let px = render_avatar(kind, w, h);
                self.queue_upload(id, 2, 1, w, h, &px);
            }
        }
    }

    /// Returns a Kitty image ID for a smooth segmented findings breakdown bar (`cols × 1`).
    pub fn findings_bar_id(&mut self, cols: u16, keep: usize, drop: usize, pending: usize) -> Option<u32> {
        let cols = cols.min(DIACRITICS.len() as u16);
        if cols < 4 || keep + drop + pending == 0 {
            return None;
        }
        let key = format!("f:{cols}:{keep}:{drop}:{pending}");
        Some(self.cached(key, cols, 1, |w, h| render_findings_bar(w, h, keep, drop, pending)))
    }

    pub fn weave(&mut self, cols: u16, rows: u16, data: Weave) -> u32 {
        self.cached(format!("w:{cols}:{rows}:{data:?}"), cols, rows, |w, h| render_weave(w, h, data))
    }

    /// A right-anchored state interval, or a full interval with activity marks.
    pub fn ribbon(&mut self, cols: u16, start: u16, marks: &[u16], color: Color) -> u32 {
        self.cached(format!("t:{cols}:{start}:{marks:?}:{color}"), cols, 1, |w, h| {
            let Color::Rgb(r, g, b) = color else { unreachable!() };
            let ink = [r, g, b].map(|c| c as f32 / 255.);
            let step = w as f32 / cols as f32;
            let mut ticks = vec![false; cols as usize];
            for &mark in marks {
                ticks[mark as usize] = true;
            }
            supersample(w, h, |x, y| {
                let col = (x / step) as u16;
                let d = (y - h as f32 * 0.5).abs();
                let active = col >= start;
                let dot = ticks[col as usize];
                let radius = if dot { 0.33 } else if active { 0.12 } else { 0.045 };
                let c = if active { mix_rgb(TRACK, ink, 0.4 + 0.6 * x / w as f32) } else { TRACK };
                let dx = (x % step) - step * 0.5;
                let distance = if dot && d > h as f32 * 0.12 { dx.hypot(d) } else { d };
                [c[0], c[1], c[2], (radius * h as f32 - distance + 0.5).clamp(0., 1.)]
            })
        })
    }

    pub fn begin_frame(&mut self) {
        self.visible.clear();
    }

    fn cached(&mut self, key: String, cols: u16, rows: u16, render: impl FnOnce(u16, u16) -> Vec<u8>) -> u32 {
        if let Some(&id) = self.dynamic_cache.get(&key) {
            self.visible.insert(id);
            return id;
        }
        // Replacing a Kitty image changes every placement, including earlier rows in this frame.
        let slots = DYNAMIC_SLOTS.max(self.visible.len() as u32 + 1);
        let id = loop {
            let candidate = DYNAMIC_BASE + self.next_dynamic % slots;
            self.next_dynamic = self.next_dynamic.wrapping_add(1);
            if self.visible.insert(candidate) {
                break candidate;
            }
        };
        self.dynamic_cache.retain(|_, v| *v != id);
        self.dynamic_cache.insert(key, id);

        let (cw, ch) = self.cell_px;
        let w = cw.min(16) * cols;
        let h = ch.min(32) * rows;
        self.queue_upload(id, cols, rows, w, h, &render(w, h));
        id
    }

    fn queue_upload(&mut self, id: u32, cols: u16, rows: u16, w: u16, h: u16, rgba: &[u8]) {
        if let Some(images) = &mut self.capture {
            images.insert(id, Image { cols, rows, width: w, height: h, pixels: base64_encode(rgba) });
        } else {
            self.pending.push(encode_kitty_virtual(id, cols, rows, w, h, rgba));
        }
        self.uploaded.insert(id);
    }

    pub fn image_cell(symbol: &str) -> Option<(usize, usize)> {
        let mut chars = symbol.chars();
        if chars.next()? != PLACEHOLDER {
            return None;
        }
        let mut coord = || {
            let mark = chars.next()?;
            DIACRITICS.iter().position(|&c| c == mark)
        };
        Some((coord()?, coord()?))
    }

    /// Sends queued image uploads to stdout before the next Ratatui draw.
    pub fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let mut out = std::io::stdout();
        for seq in self.pending.drain(..) {
            let _ = out.write_all(seq.as_bytes());
        }
        let _ = out.flush();
    }

    /// Deletes all uploaded Kitty images (used before external editor or exit).
    pub fn clear(&mut self) {
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b_Ga=d,d=a,q=2\x1b\\");
        let _ = out.flush();
        self.uploaded.clear();
        self.dynamic_cache.clear();
        self.pending.clear();
    }
}

/// Writes Kitty `U=1` Unicode placeholder cells into `buf` for `area`.
pub fn place(buf: &mut Buffer, area: Rect, id: u32, bg: Color) {
    let fg = Color::Rgb(((id >> 16) & 0xff) as u8, ((id >> 8) & 0xff) as u8, (id & 0xff) as u8);
    let max_c = (area.width as usize).min(DIACRITICS.len());
    let max_r = (area.height as usize).min(DIACRITICS.len());
    for r in 0..max_r {
        for c in 0..max_c {
            let x = area.x + c as u16;
            let y = area.y + r as u16;
            if x >= buf.area.x + buf.area.width || y >= buf.area.y + buf.area.height {
                continue;
            }
            let mut sym = String::with_capacity(8);
            sym.push(PLACEHOLDER);
            sym.push(DIACRITICS[r]);
            sym.push(DIACRITICS[c]);
            buf[(x, y)].set_symbol(&sym).set_fg(fg).set_bg(bg);
        }
    }
}

fn query_cell_px() -> (u16, u16) {
    if let Ok(ws) = crossterm::terminal::window_size() {
        if ws.columns > 0 && ws.rows > 0 && ws.width > 0 && ws.height > 0 {
            let cw = (ws.width / ws.columns).clamp(6, 32);
            let ch = (ws.height / ws.rows).clamp(12, 64);
            return (cw, ch);
        }
    }
    (9, 18)
}

#[cfg(unix)]
fn probe_kitty() -> bool {
    use std::io::Read;
    use std::os::unix::io::AsRawFd;
    use std::time::{Duration, Instant};

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x0001;
    #[cfg(target_os = "macos")]
    type NfdsT = u32;
    #[cfg(not(target_os = "macos"))]
    type NfdsT = std::ffi::c_ulong;
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: NfdsT, timeout: i32) -> i32;
    }

    let was_raw = crossterm::terminal::is_raw_mode_enabled().unwrap_or(false);
    if !was_raw && crossterm::terminal::enable_raw_mode().is_err() {
        return false;
    }
    let mut out = std::io::stdout();
    let sent = out.write_all(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c").and_then(|_| out.flush()).is_ok();
    let mut buf = Vec::with_capacity(128);
    if sent {
        let mut stdin = std::io::stdin();
        let fd = stdin.as_raw_fd();
        let deadline = Instant::now() + Duration::from_millis(160);
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now()).as_millis() as i32;
            let mut pfd = PollFd { fd, events: POLLIN, revents: 0 };
            let rc = unsafe { poll(&mut pfd, 1, rem.max(1)) };
            if rc <= 0 || (pfd.revents & POLLIN) == 0 {
                break;
            }
            let mut chunk = [0u8; 256];
            match stdin.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    // Stop as soon as DA1 terminator `\x1b[...c` arrives.
                    if buf.windows(2).any(|w| w == b"\x1b[") && buf.ends_with(b"c") {
                        break;
                    }
                    if buf.len() >= 1024 {
                        break;
                    }
                }
            }
        }
    }
    if !was_raw {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    String::from_utf8_lossy(&buf).contains("\x1b_Gi=31;OK")
}

#[cfg(not(unix))]
fn probe_kitty() -> bool {
    false
}

/// Encodes an RGBA image as a chunked Kitty `a=T,U=1,f=32,q=2` virtual placement.
pub fn encode_kitty_virtual(id: u32, cols: u16, rows: u16, w: u16, h: u16, rgba: &[u8]) -> String {
    let b64 = base64_encode(rgba);
    const CHUNK: usize = 4096;
    let bytes = b64.as_bytes();
    let mut out = String::with_capacity(bytes.len() + 128);
    let mut offset = 0;
    let mut first = true;
    while offset < bytes.len() || first {
        let end = (offset + CHUNK).min(bytes.len());
        let more = if end < bytes.len() { 1 } else { 0 };
        let slice = std::str::from_utf8(&bytes[offset..end]).unwrap_or("");
        if first {
            out.push_str(&format!("\x1b_Ga=T,U=1,f=32,s={w},v={h},c={cols},r={rows},i={id},q=2,m={more};{slice}\x1b\\"));
            first = false;
        } else {
            out.push_str(&format!("\x1b_Gm={more},q=2;{slice}\x1b\\"));
        }
        offset = end;
        if more == 0 {
            break;
        }
    }
    out
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[((n >> (18 - 6 * i)) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

// ---- Anti-aliased procedural RGBA renderers (4x supersampled SDFs) ----

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn mix_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn blend_over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let sa = src[3].clamp(0.0, 1.0);
    let da = dst[3].clamp(0.0, 1.0);
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return [0.0; 4];
    }
    [
        (src[0] * sa + dst[0] * da * (1.0 - sa)) / out_a,
        (src[1] * sa + dst[1] * da * (1.0 - sa)) / out_a,
        (src[2] * sa + dst[2] * da * (1.0 - sa)) / out_a,
        out_a,
    ]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn supersample<F>(w: u16, h: u16, sample: F) -> Vec<u8>
where
    F: Fn(f32, f32) -> [f32; 4],
{
    let mut out = vec![0u8; w as usize * h as usize * 4];
    const SUB: [f32; 2] = [0.25, 0.75];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for sy in SUB {
                for sx in SUB {
                    let c = sample(x as f32 + sx, y as f32 + sy);
                    for k in 0..4 {
                        acc[k] += c[k] * 0.25;
                    }
                }
            }
            let idx = (y as usize * w as usize + x as usize) * 4;
            out[idx] = (acc[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[idx + 1] = (acc[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[idx + 2] = (acc[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[idx + 3] = (acc[3].clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

/// Two threads crossing in the header.
pub fn render_logo(w: u16, h: u16) -> Vec<u8> {
    supersample(w, h, |x, y| {
        let t = x / w as f32;
        let wave = (t * std::f32::consts::TAU).sin() * 0.23;
        let d = y / h as f32 - 0.5;
        let color = mix_rgb(MINT, IRIS, t);
        let a = 1.0 - smoothstep(0.055, 0.13, (d.abs() - wave.abs()).abs());
        [color[0], color[1], color[2], a]
    })
}

const MINT: [f32; 3] = [0.39, 0.91, 0.79];
const IRIS: [f32; 3] = [0.72, 0.65, 1.0];
const PEACH: [f32; 3] = [1.0, 0.75, 0.47];
const CORAL: [f32; 3] = [1.0, 0.47, 0.49];
const TRACK: [f32; 3] = [0.25, 0.35, 0.41];

/// Stage axis, not elapsed time. The review strand folds back once per pass.
/// Sample curves once per column; a soft one-pixel edge avoids supersampling the map.
fn render_weave(w: u16, h: u16, data: Weave) -> Vec<u8> {
    let mut pixels = vec![0; w as usize * h as usize * 4];
    let width = w as f32;
    let mid = h as f32 * 0.5;
    let unit = (mid * 0.08).clamp(1.0, 2.6);
    let ci = match data.ci {
        Check::Passed => MINT,
        Check::Failed => CORAL,
        Check::Running => PEACH,
        Check::Unknown if data.preview => mix_rgb(TRACK, MINT, 0.6),
        Check::Unknown => TRACK,
    };
    let end = if data.ready || data.preview { MINT } else { TRACK };
    let build = if data.started || data.preview { MINT } else { TRACK };
    let review = if data.passes > 0 { IRIS } else { TRACK };
    let mut nodes = vec![
        (0.06, mid, MINT, true),
        (0.24, mid, build, data.started),
        (0.78, mid * 1.46, ci, data.ci != Check::Unknown),
        (0.94, mid, end, data.ready),
    ];
    let total: usize = data.decisions.iter().sum();
    let mut beads = Vec::new();
    for i in 0..total.min(8) {
        let x = 0.52 + (i as f32 - (total.min(8) - 1) as f32 * 0.5) * 0.032;
        let idx = i * total / total.min(8);
        let [fix, drop, _] = data.decisions;
        beads.push((x, mid * 0.27, if idx < fix { MINT } else if idx < fix + drop { CORAL } else { PEACH }, true));
    }
    let main_nodes = nodes.len();
    nodes.extend(beads);
    for x in 0..w {
        let t = (x as f32 + 0.5) / width;
        if !(0.02..0.98).contains(&t) {
            continue;
        }
        let split = smoothstep(0.24, 0.37, t) * (1.0 - smoothstep(0.81, 0.94, t));
        let phase = ((t - 0.36) / 0.32).clamp(0., 1.);
        let wave = (phase * std::f32::consts::PI * data.passes.min(5) as f32).sin();
        let upper = mid * (1.0 - split * 0.25);
        let lower = mid * (1.0 + split * 0.46);
        let thread = if t < 0.24 { build } else if t > 0.81 { end } else if data.pr || data.preview {
            mix_rgb(MINT, review, smoothstep(0.24, 0.48, t))
        } else { TRACK };
        let lower_color = if t > 0.81 { end } else { ci };
        for y in 0..h {
            let py = y as f32 + 0.5;
            let mut pixel = [0.; 4];
            let mut paint = |d: f32, radius: f32, c: [f32; 3], alpha: f32| {
                if d < radius + 0.75 {
                    let a = alpha * (radius + 0.6 - d).clamp(0., 1.);
                    pixel = blend_over(pixel, [c[0], c[1], c[2], a]);
                }
            };
            if (0.06..=0.94).contains(&t) {
                if t > 0.24 {
                    paint((py - lower).abs(), unit * 0.74, lower_color, 0.85);
                }
                let loop_d = (py - upper).abs() - wave.abs() * mid * 0.22;
                paint(loop_d.abs(), unit * 3.6, thread, 0.075);
                paint(loop_d.abs(), unit, thread, 1.);
            }
            for (i, &(nx, ny, c, filled)) in nodes.iter().enumerate() {
                let dx = (t - nx) * width;
                let r = unit * if i < main_nodes { 3.1 } else { 2.0 };
                if dx.abs() < r * 2.0 {
                    let d = dx.hypot(py - ny);
                    paint(d, r * 1.8, c, 0.16);
                    paint(if filled { d } else { (d - r).abs() }, if filled { r } else { unit }, c, 1.);
                }
            }
            let idx = (y as usize * w as usize + x as usize) * 4;
            for k in 0..4 {
                let dim = if data.closed && k == 3 { 0.52 } else { 1. };
                pixels[idx + k] = (pixel[k] * 255. * dim) as u8;
            }
        }
    }
    pixels
}

/// Crisp geometric provider mark for Agent detail.
pub fn render_avatar(kind: AgentKind, w: u16, h: u16) -> Vec<u8> {
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let r = (w.min(h) as f32) * 0.44;
    let (primary, secondary, fill_bg) = match kind {
        AgentKind::Claude => ([235.0 / 255.0, 165.0 / 255.0, 104.0 / 255.0], [232.0 / 255.0, 126.0 / 255.0, 110.0 / 255.0], [52.0 / 255.0, 36.0 / 255.0, 26.0 / 255.0]),
        AgentKind::Codex => ([108.0 / 255.0, 204.0 / 255.0, 180.0 / 255.0], [108.0 / 255.0, 182.0 / 255.0, 226.0 / 255.0], [22.0 / 255.0, 44.0 / 255.0, 44.0 / 255.0]),
        AgentKind::Copilot => ([122.0 / 255.0, 162.0 / 255.0, 247.0 / 255.0], [168.0 / 255.0, 146.0 / 255.0, 236.0 / 255.0], [30.0 / 255.0, 38.0 / 255.0, 66.0 / 255.0]),
        AgentKind::Generic => ([150.0 / 255.0, 160.0 / 255.0, 186.0 / 255.0], [108.0 / 255.0, 117.0 / 255.0, 144.0 / 255.0], [33.0 / 255.0, 38.0 / 255.0, 52.0 / 255.0]),
    };

    supersample(w, h, |x, y| {
        let dx = (x - cx) / r;
        let dy = (y - cy) / r;
        let rad = (dx * dx + dy * dy).sqrt();
        let grad = ((dx + dy) * 0.4 + 0.5).clamp(0.0, 1.0);
        let col = mix_rgb(primary, secondary, grad);

        let mut c = [0.0; 4];
        // Soft circular badge background + ring
        let circle = 1.0 - smoothstep(0.90, 1.02, rad);
        if circle > 0.0 {
            c = blend_over(c, [fill_bg[0], fill_bg[1], fill_bg[2], circle * 0.95]);
        }
        let ring = 1.0 - smoothstep(0.06, 0.14, (rad - 0.90).abs());
        if ring > 0.0 {
            c = blend_over(c, [col[0], col[1], col[2], ring * 0.85]);
        }

        // Inner geometric motif per provider
        let motif = match kind {
            AgentKind::Claude => {
                // 4-point warm spark star
                let a = (dx.abs().powf(0.65) + dy.abs().powf(0.65)).powf(1.0 / 0.65);
                1.0 - smoothstep(0.46, 0.58, a)
            }
            AgentKind::Codex => {
                // Crisp hexagon outline + dot
                let ax = dx.abs();
                let ay = dy.abs();
                let hex = (ax * 0.8660254 + ay * 0.5).max(ay);
                let edge = 1.0 - smoothstep(0.08, 0.16, (hex - 0.50).abs());
                let dot = 1.0 - smoothstep(0.16, 0.24, rad);
                edge.max(dot)
            }
            AgentKind::Copilot => {
                // Twin rounded visor pills
                let left = ((dx + 0.26) / 0.22).hypot(dy / 0.26);
                let right = ((dx - 0.26) / 0.22).hypot(dy / 0.26);
                (1.0 - smoothstep(0.75, 1.0, left)).max(1.0 - smoothstep(0.75, 1.0, right))
            }
            AgentKind::Generic => {
                // Small chevron `>`
                let d1 = ((dx + 0.12) - dy * 0.9).abs();
                let d2 = ((dx + 0.12) + dy * 0.9).abs();
                let in_x = dx > -0.35 && dx < 0.30;
                let in_y = dy.abs() < 0.42;
                if in_x && in_y {
                    1.0 - smoothstep(0.08, 0.16, d1.min(d2))
                } else {
                    0.0
                }
            }
        };
        if motif > 0.0 {
            c = blend_over(c, [col[0], col[1], col[2], motif]);
        }
        c
    })
}

/// Anti-aliased rounded horizontal progress pill showing keep / drop / pending proportions.
pub fn render_findings_bar(w: u16, h: u16, keep: usize, drop: usize, pending: usize) -> Vec<u8> {
    let total = (keep + drop + pending).max(1) as f32;
    let wf = w as f32;
    let hf = h as f32;
    let bar_h = (hf * 0.46).clamp(5.0, 12.0);
    let cy = hf * 0.5;
    let pad_x = 1.5;
    let inner_w = (wf - pad_x * 2.0).max(4.0);
    let r = bar_h * 0.5;

    let f_keep = keep as f32 / total;
    let f_drop = drop as f32 / total;
    let x_keep_end = pad_x + inner_w * f_keep;
    let x_drop_end = pad_x + inner_w * (f_keep + f_drop);

    let track = [33.0 / 255.0, 38.0 / 255.0, 52.0 / 255.0];
    let green_a = [0.24, 0.75, 0.67];
    let green_b = MINT;
    let red_a = [218.0 / 255.0, 102.0 / 255.0, 118.0 / 255.0];
    let red_b = [240.0 / 255.0, 128.0 / 255.0, 140.0 / 255.0];
    let amber_a = [224.0 / 255.0, 168.0 / 255.0, 82.0 / 255.0];
    let amber_b = [245.0 / 255.0, 196.0 / 255.0, 112.0 / 255.0];

    supersample(w, h, |x, y| {
        // Signed distance to a horizontal stadium/capsule
        let ax = (x - pad_x - r).clamp(0.0, (inner_w - 2.0 * r).max(0.0)) + pad_x + r;
        let d = (x - ax).hypot(y - cy) - r;
        let alpha = 1.0 - smoothstep(-0.6, 0.6, d);
        if alpha <= 0.0 {
            return [0.0; 4];
        }
        // Subtle 1.5px dark divider between adjacent non-empty segments
        let gap = 0.8;
        let on_keep_sep = keep > 0 && (drop > 0 || pending > 0) && (x - x_keep_end).abs() < gap;
        let on_drop_sep = drop > 0 && pending > 0 && (x - x_drop_end).abs() < gap;
        if on_keep_sep || on_drop_sep {
            return [track[0], track[1], track[2], alpha];
        }
        let v_grad = ((cy - y) / bar_h + 0.5).clamp(0.0, 1.0);
        let col = if keep > 0 && x <= x_keep_end {
            mix_rgb(green_a, green_b, v_grad)
        } else if drop > 0 && x <= x_drop_end {
            mix_rgb(red_a, red_b, v_grad)
        } else {
            mix_rgb(amber_a, amber_b, v_grad)
        };
        [col[0], col[1], col[2], alpha]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_virtual_kitty_chunks() {
        let rgba = vec![122, 162, 247, 255].repeat(16 * 16);
        let seq = encode_kitty_virtual(1, 2, 1, 16, 16, &rgba);
        assert!(seq.starts_with("\x1b_Ga=T,U=1,f=32,s=16,v=16,c=2,r=1,i=1,q=2,m="));
        assert!(seq.ends_with("\x1b\\"));
        assert!(seq.contains("m=0;"));
    }

    #[test]
    fn places_unicode_placeholders_in_buffer() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
        place(&mut buf, Rect::new(1, 0, 2, 1), ID_LOGO, Color::Rgb(28, 32, 45));
        assert_eq!(buf[(1, 0)].symbol(), "\u{10EEEE}\u{0305}\u{0305}");
        assert_eq!(buf[(2, 0)].symbol(), "\u{10EEEE}\u{0305}\u{030D}");
        assert_eq!(buf[(1, 0)].fg, Color::Rgb(0, 0, ID_LOGO as u8));
        assert_eq!(buf[(1, 0)].bg, Color::Rgb(28, 32, 45));
    }

    #[test]
    fn cached_tracks_follow_ci_and_review_without_overwriting_live_placements() {
        let mut g = Graphics::with_cell_px((8, 16));
        let data = Weave {
            preview: false, started: true, pr: true, passes: 1, decisions: [1, 0, 1],
            ci: Check::Running, ready: false, closed: false,
        };
        let first = g.weave(26, 2, data);
        let uploaded = g.pending.len();
        assert_eq!(g.weave(26, 2, data), first);
        assert_eq!(g.pending.len(), uploaded);
        let pixels = render_weave(208, 32, data);
        assert_eq!(pixels.len(), 208 * 32 * 4);
        for changed in [Weave { ci: Check::Failed, ..data }, Weave { passes: 2, ..data }, Weave { decisions: [1, 1, 0], ..data }] {
            assert!(pixels != render_weave(208, 32, changed));
        }
        for i in 1..DYNAMIC_SLOTS {
            g.begin_frame();
            g.weave(26, 2, Weave { passes: i + 1, ..data });
        }
        g.begin_frame();
        assert_eq!(g.weave(26, 2, data), first);
        assert_ne!(g.weave(26, 2, Weave { ci: Check::Passed, ..data }), first);
        assert_eq!(g.weave(26, 2, data), first);
    }

    #[test]
    fn rasterizers_produce_exact_rgba_buffers() {
        let logo = render_logo(24, 18);
        assert_eq!(logo.len(), 24 * 18 * 4);
        assert!(logo.chunks_exact(4).any(|px| px[3] > 200));

        let bar = render_findings_bar(160, 18, 1, 1, 1);
        assert_eq!(bar.len(), 160 * 18 * 4);
        assert!(bar.chunks_exact(4).any(|px| px[3] > 200));

        for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Copilot, AgentKind::Generic] {
            let av = render_avatar(kind, 24, 18);
            assert_eq!(av.len(), 24 * 18 * 4);
            assert!(av.chunks_exact(4).any(|px| px[3] > 200));
        }
    }
}
