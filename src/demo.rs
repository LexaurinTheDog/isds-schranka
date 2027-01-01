//! Předváděcí videa do README (jen s funkcí `demo`): skutečné okno aplikace vykreslené bez displeje,
//! ukázková data, žádná síť ani Klíčenka. Snímky jdou rovnou do ffmpeg.
//!
//! cargo run --release --features demo -- --demo <výstupní složka>

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};

use crate::SchrankaApp;

pub const FPS: u32 = 30;
const LW: f32 = 860.0;
/// okno 600 px + pruh titulků
const BAND: f32 = 64.0;
const LH: f32 = 600.0 + BAND;
const SCALE: f32 = 2.0;
const PW: usize = (LW * SCALE) as usize;
const PH: usize = (LH * SCALE) as usize;

type Task = Box<dyn FnOnce() + Send>;
static QUEUE: Mutex<Vec<Task>> = Mutex::new(Vec::new());
thread_local! { static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) }; }

struct Proxy;
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, f: Box<dyn FnOnce() + Send>) -> Result<(), slint::EventLoopError> {
        QUEUE.lock().unwrap().push(f);
        Ok(())
    }
}

struct DemoPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for DemoPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        CLOCK.with(|c| c.get())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy))
    }
}

/// Musí proběhnout před vytvořením okna.
pub fn install() -> Rc<MinimalSoftwareWindow> {
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(DemoPlatform(w.clone()))).expect("platforma");
    w
}

pub struct Rec<'a> {
    win: Rc<MinimalSoftwareWindow>,
    pub app: &'a SchrankaApp,
    dir: PathBuf,
    ff: Option<Child>,
    buf: Vec<Rgb8Pixel>,
    cur: (f32, f32),
    ripple: Option<(f32, f32, u32)>,
    pub frames: u64,
    shot_n: u32,
}

impl<'a> Rec<'a> {
    pub fn new(win: Rc<MinimalSoftwareWindow>, app: &'a SchrankaApp, dir: &Path) -> Self {
        std::fs::create_dir_all(dir.join("keyframes")).unwrap();
        app.set_demo_band(BAND);
        app.show().unwrap();
        win.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE });
        win.set_size(PhysicalSize::new(PW as u32, PH as u32));
        Rec { win, app, dir: dir.into(), ff: None, buf: vec![Rgb8Pixel::default(); PW * PH], cur: (LW * 0.6, LH * 0.7), ripple: None, frames: 0, shot_n: 0 }
    }

    pub fn start(&mut self, name: &str) {
        self.finish();
        let out = self.dir.join(format!("{name}.mp4"));
        let child = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{PW}x{PH}"), "-r", &FPS.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "slow", "-crf", "20", "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(&out)
            .stdin(Stdio::piped())
            .spawn()
            .expect("ffmpeg");
        self.ff = Some(child);
        self.shot_n = 0;
        println!("scéna {name}");
    }

    pub fn finish(&mut self) {
        if let Some(mut c) = self.ff.take() {
            drop(c.stdin.take());
            assert!(c.wait().unwrap().success(), "ffmpeg selhal");
        }
    }

    fn pump(&mut self) {
        CLOCK.with(|c| c.set(c.get() + Duration::from_micros(1_000_000 / u64::from(FPS))));
        let tasks: Vec<Task> = std::mem::take(&mut *QUEUE.lock().unwrap());
        for t in tasks {
            t();
        }
        slint::platform::update_timers_and_animations();
    }

    fn frame(&mut self) {
        self.pump();
        self.win.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(self.cur.0, self.cur.1) });
        let buf = &mut self.buf;
        self.win.draw_if_needed(|r| {
            r.render(buf, PW);
        });
        let mut rgb: Vec<u8> = Vec::with_capacity(PW * PH * 3);
        for p in &self.buf {
            rgb.extend([p.r, p.g, p.b]);
        }
        if let Some((x, y, age)) = self.ripple {
            ring(&mut rgb, x * SCALE, y * SCALE, age);
            self.ripple = if age > 12 { None } else { Some((x, y, age + 1)) };
        }
        cursor(&mut rgb, self.cur.0 * SCALE, self.cur.1 * SCALE);
        if let Some(c) = self.ff.as_mut() {
            c.stdin.as_mut().unwrap().write_all(&rgb).unwrap();
        }
        self.frames += 1;
    }

    /// Uloží aktuální snímek jako PNG pro kontrolu.
    pub fn shot(&mut self, label: &str) {
        self.frame();
        self.shot_n += 1;
        let mut rgb: Vec<u8> = Vec::with_capacity(PW * PH * 3);
        for p in &self.buf {
            rgb.extend([p.r, p.g, p.b]);
        }
        let img = image::RgbImage::from_raw(PW as u32, PH as u32, rgb).unwrap();
        img.save(self.dir.join("keyframes").join(format!("{label}.png"))).unwrap();
    }

    pub fn hold(&mut self, secs: f32) {
        for _ in 0..(secs * FPS as f32) as u32 {
            self.frame();
        }
    }

    pub fn move_to(&mut self, x: f32, y: f32, secs: f32) {
        let (x0, y0) = self.cur;
        let n = ((secs * FPS as f32) as u32).max(1);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let e = if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 };
            self.cur = (x0 + (x - x0) * e, y0 + (y - y0) * e);
            self.frame();
        }
    }

    /// Poloha středu prvku podle přístupného popisku (např. text tlačítka). `nth` volí mezi shodnými.
    pub fn find(&self, label: &str, nth: usize) -> Option<(f32, f32)> {
        let all: Vec<ElementHandle> = ElementHandle::find_by_accessible_label(self.app, label).filter(|e| e.is_valid() && e.size().width > 0.0).collect();
        let e = all.get(nth)?;
        let p = e.absolute_position();
        let s = e.size();
        Some((p.x + s.width / 2.0, p.y + s.height / 2.0))
    }

    pub fn at(&self, label: &str) -> (f32, f32) {
        self.find(label, 0).unwrap_or_else(|| panic!("prvek „{label}“ nenalezen"))
    }

    /// Dojede kurzorem a skutečně klikne (pro bezpečné ovládací prvky: karty, Zpět, výběr ze seznamu).
    pub fn click_at(&mut self, (x, y): (f32, f32)) {
        self.move_to(x, y, 0.7);
        self.hold(0.15);
        let p = LogicalPosition::new(x, y);
        self.win.dispatch_event(WindowEvent::PointerPressed { position: p, button: PointerEventButton::Left });
        self.ripple = Some((x, y, 0));
        self.hold(0.12);
        self.win.dispatch_event(WindowEvent::PointerReleased { position: p, button: PointerEventButton::Left });
        self.hold(0.25);
    }

    pub fn click(&mut self, label: &str) {
        let p = self.at(label);
        self.click_at(p);
    }

    /// Dojede kurzorem, ukáže kliknutí a místo skutečné akce (síť, dialog) provede `f`.
    pub fn touch(&mut self, label: &str, f: impl FnOnce(&SchrankaApp)) {
        let p = self.at(label);
        self.touch_at(p, f);
    }

    pub fn touch_at(&mut self, (x, y): (f32, f32), f: impl FnOnce(&SchrankaApp)) {
        self.move_to(x, y, 0.7);
        self.hold(0.15);
        self.ripple = Some((x, y, 0));
        self.hold(0.3);
        f(self.app);
    }

    pub fn caption(&mut self, s: &str) {
        self.app.set_demo_caption(s.into());
    }

    pub fn title(&mut self, t: &str, sub: &str, secs: f32) {
        self.app.set_demo_caption("".into());
        self.app.set_demo_title(t.into());
        self.app.set_demo_subtitle(sub.into());
        self.hold(secs);
        self.app.set_demo_title("".into());
        self.app.set_demo_subtitle("".into());
    }

    /// Skutečné stisky kláves do prvku s fokusem (spouští i `edited`).
    pub fn keys(&mut self, text: &str, cps: f32) {
        for ch in text.chars() {
            let t: slint::SharedString = ch.to_string().into();
            self.win.dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
            self.win.dispatch_event(WindowEvent::KeyReleased { text: t });
            self.hold(1.0 / cps);
        }
    }

    pub fn backspace(&mut self, n: usize, cps: f32) {
        for _ in 0..n {
            let t: slint::SharedString = slint::platform::Key::Backspace.into();
            self.win.dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
            self.win.dispatch_event(WindowEvent::KeyReleased { text: t });
            self.hold(1.0 / cps);
        }
    }

    /// Nechá proběhnout práci na pozadí (náhled přes LibreOffice apod.); ve videu nejvýš `shown` sekund čekání.
    pub fn wait_busy(&mut self, shown: f32) {
        self.hold(0.2);
        let mut left = (shown * FPS as f32) as u32;
        while self.app.get_busy() {
            if left > 0 {
                self.frame();
                left -= 1;
            } else {
                std::thread::sleep(Duration::from_millis(30));
                self.pump();
            }
        }
    }

    pub fn scroll(&mut self, dy: f32, secs: f32) {
        let n = ((secs * FPS as f32) as u32).max(1);
        for _ in 0..n {
            self.win.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(self.cur.0, self.cur.1), delta_x: 0.0, delta_y: dy / n as f32 });
            self.frame();
        }
    }
}

impl Drop for Rec<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

fn blend(rgb: &mut [u8], x: i32, y: i32, c: (u8, u8, u8), a: f32) {
    if x < 0 || y < 0 || x as usize >= PW || y as usize >= PH {
        return;
    }
    let i = (y as usize * PW + x as usize) * 3;
    for (k, v) in [c.0, c.1, c.2].into_iter().enumerate() {
        rgb[i + k] = (rgb[i + k] as f32 * (1.0 - a) + v as f32 * a) as u8;
    }
}

/// Šipka kurzoru (černý obrys, bílá výplň), vyhlazená převzorkováním.
fn cursor(rgb: &mut [u8], x: f32, y: f32) {
    let s = SCALE * 1.15;
    let poly: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.2, 19.6), (9.8, 18.4), (6.9, 12.2), (12.2, 12.2)];
    let pts: Vec<(f32, f32)> = poly.iter().map(|(a, b)| (x + a * s, y + b * s)).collect();
    let inside = |px: f32, py: f32, p: &[(f32, f32)]| {
        let mut c = false;
        let mut j = p.len() - 1;
        for i in 0..p.len() {
            let (xi, yi) = p[i];
            let (xj, yj) = p[j];
            if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                c = !c;
            }
            j = i;
        }
        c
    };
    // vnitřek: polygon zmenšený k těžišti
    let (cx, cy) = (x + 4.5 * s, y + 10.0 * s);
    let inner: Vec<(f32, f32)> = pts.iter().map(|(a, b)| (cx + (a - cx) * 0.78, cy + (b - cy) * 0.82)).collect();
    let (x0, y0) = (x as i32 - 2, y as i32 - 2);
    for py in y0..y0 + (22.0 * s) as i32 {
        for px in x0..x0 + (15.0 * s) as i32 {
            let (mut o, mut w) = (0, 0);
            for sy in 0..3 {
                for sx in 0..3 {
                    let (fx, fy) = (px as f32 + (sx as f32 + 0.5) / 3.0, py as f32 + (sy as f32 + 0.5) / 3.0);
                    if inside(fx, fy, &pts) {
                        o += 1;
                        if inside(fx, fy, &inner) {
                            w += 1;
                        }
                    }
                }
            }
            if o > 0 {
                let a = o as f32 / 9.0;
                let wf = w as f32 / o as f32;
                let v = (255.0 * wf) as u8;
                blend(rgb, px, py, (v, v, v), a);
            }
        }
    }
}

/// Kroužek kliknutí.
fn ring(rgb: &mut [u8], x: f32, y: f32, age: u32) {
    let r = (8.0 + age as f32 * 2.2) * SCALE;
    let a = 0.55 * (1.0 - age as f32 / 13.0);
    let w = 2.2 * SCALE;
    let ri = (r + w) as i32 + 1;
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            let k = 1.0 - ((d - r).abs() / w).min(1.0);
            if k > 0.0 {
                blend(rgb, x as i32 + dx, y as i32 + dy, (0xd4, 0xa7, 0x2c), a * k);
            }
        }
    }
}
