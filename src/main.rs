use eframe::egui;
use egui::{Color32, Sense, Stroke, vec2};
use windows::Win32::UI::Magnification::{
    MAGCOLOREFFECT, MagInitialize, MagSetFullscreenColorEffect, MagUninitialize,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
// ───── state ─────
#[derive(PartialEq, Clone, Copy)]

enum Formula { Rec709 }

impl Formula {
    fn weights(&self) -> [f32; 3] {
        match self { Formula::Rec709 => [0.2126, 0.7152, 0.0722] }
    }
}
struct ScreenFilter { ready: bool }

impl ScreenFilter {
    fn new() -> Self {
        Self { ready: unsafe { MagInitialize() }.as_bool() }
    }

    fn apply(&self, formula: Formula, s: f32) {
        if !self.ready { return; }
        let [r, g, b] = formula.weights().map(|w| w * s);
        let k = 1.0 - s; // สีเดิมที่เหลือไว้
        let effect = MAGCOLOREFFECT { transform: [
            r + k, r,     r,     0.0, 0.0,
            g,     g + k, g,     0.0, 0.0,
            b,     b,     b + k, 0.0, 0.0,
            0.0,   0.0,   0.0,   1.0, 0.0,
            0.0,   0.0,   0.0,   0.0, 1.0,
        ] };
        let ok = unsafe { MagSetFullscreenColorEffect(&effect) }.as_bool();
        if !ok { eprintln!("เปลี่ยนสีจอไม่สำเร็จ"); }
    }
}
impl Drop for ScreenFilter {
    fn drop(&mut self) {
        self.apply(Formula::Rec709, 0.0); // ใช้ apply ของคุณเองคืนจอเป็นสีปกติ
        if self.ready {
            unsafe { let _ = MagUninitialize(); }
        }
    }
}
struct App {
    hue: f32,
    sat: f32,
    value: f32,
    daylight: bool,
    wheel: Option<egui::TextureHandle>,
    wheel_key: (f32, bool, bool), // (value, linear, gray) ที่ใช้สร้างภาพครั้งล่าสุด
    filter: ScreenFilter,
    gray_on: bool,
    linear: bool,
    preview: Option<Color32>, // สีใต้เมาส์ตอนกำลังลากดูดสี
    cache: Option<WheelCache>, // ข้อมูลที่คำนวณไว้ล่วงหน้า
}

impl Default for App {
    fn default() -> Self {
                Self { hue: 0.85, sat: 0.4, value: 0.9, daylight: true,
            wheel: None, wheel_key: (-1.0, false, false), filter: ScreenFilter::new(),
            gray_on: false, linear: false ,preview: None, cache: None}
    }
}

// ───── วงล้อ: สร้างภาพ ─────
fn wheel_image(n: usize, value: f32, linear: bool, gray: bool) -> egui::ColorImage {
    let mut pixels = vec![Color32::TRANSPARENT; n * n];
    for y in 0..n {
        for x in 0..n {
            let hue = (x as f32 + 0.5) / n as f32;
            let sat = (y as f32 + 0.5) / n as f32;
            let col = equal_gray_color(hue, sat, value, linear);
            // โหมด Luminance + Grayscale: Windows คิดคนละสูตร → แอปทำเทาเอง
            pixels[y * n + x] = if linear && gray { to_gray(col) } else { col };
        }
    }
    egui::ColorImage::new([n, n], pixels)
}
impl App {

    // ───── วงล้อ: วาด + คลิก ─────
    fn wheel_ui(&mut self, ui: &mut egui::Ui) {
        // สร้างภาพใหม่เฉพาะตอน value เปลี่ยน
        let key = (self.value, self.linear, self.gray_on);
        if self.wheel.is_none() || self.wheel_key != key {
            // สร้างแคชใหม่เฉพาะตอนเปลี่ยนโหมด (ไม่ขึ้นกับ value)
            if self.cache.as_ref().is_none_or(|c| c.linear != self.linear) {
                self.cache = Some(WheelCache::new(512, self.linear));
            }
            let img = self.cache.as_ref().unwrap().image(self.value, self.gray_on);
            match &mut self.wheel {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.wheel = Some(ui.ctx().load_texture("wheel", img, egui::TextureOptions::LINEAR)),
            }
            self.wheel_key = key;
        }

        let side = ui.available_width().min(240.0);
        let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());

        if let Some(tex) = &self.wheel {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
        }

        if let Some(pos) = response.interact_pointer_pos() {
            self.hue = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            self.sat = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        }        

        // ตัวชี้
        let p = egui::pos2(rect.left() + self.hue * rect.width(), rect.top() + self.sat * rect.height());
        ui.painter().circle_stroke(p, 7.0, Stroke::new(3.0, Color32::BLACK));
        ui.painter().circle_stroke(p, 7.0, Stroke::new(1.5, Color32::WHITE));
    }

    
}



// เลื่อน hue เข้าหา target ไม่เกิน amount โดยไปทางที่สั้นกว่าบนวงล้อ
fn hue_toward(h: f32, target: f32, amount: f32) -> f32 {
    let mut d = (target - h).rem_euclid(1.0);
    if d > 0.5 { d -= 1.0; }
    (h + d.signum() * amount.min(d.abs())).rem_euclid(1.0)
}

fn hsv_to_color(h: f32, s: f32, v: f32) -> Color32 {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x),
        3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x),
    };
    let m = v - c;
    let to_u8 = |f: f32| ((f + m) * 255.0).round() as u8;
    Color32::from_rgb(to_u8(r), to_u8(g), to_u8(b))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| self.wheel_ui(ui));
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.value, 0.0..=1.0).text("Value").fixed_decimals(2));

                // 1) กล่องสี: ปกติแสดงสีปัจจุบัน ระหว่างลากแสดงสีใต้เมาส์
                let shown = self.preview
                    .unwrap_or_else(|| equal_gray_color(self.hue, self.sat, self.value, self.linear));
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                ui.painter().rect_filled(rect, 3.0, shown);

                // 2) ปุ่มดูดสี: กดค้างแล้วลากไปวางบนสีไหนก็ได้ในจอ
                let pick = ui.add(egui::Button::new("Pick").sense(Sense::drag())).on_hover_text("Hold and drag onto any color on screen");
                if pick.dragged() {
                    self.preview = pixel_under_cursor();
                    ui.ctx().request_repaint(); // วาดใหม่ทุกเฟรมระหว่างลาก
                }
                if pick.drag_stopped() {
                    if let Some(c) = pixel_under_cursor() {
                        (self.hue, self.sat, self.value) = color_to_state(c, self.linear);
                    }
                    self.preview = None;
                }
            });

            ui.horizontal(|ui| {
                ui.label("Mode");
                ui.selectable_value(&mut self.linear, false, "Screen");
                ui.selectable_value(&mut self.linear, true, "Luminance");
            });
            ui.horizontal(|ui| {
                ui.label("Grayscale");
                if toggle_switch(ui, &mut self.gray_on).changed() {
                    let strength = if self.gray_on { 1.0 } else { 0.0 };
                    self.filter.apply(Formula::Rec709, strength);
                }
            });
            ui.separator();
        });
                // Ctrl+C → คัดลอกภาพสี่เหลี่ยมสีเป็น PNG
        let copy = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if copy && !ui.ctx().egui_wants_keyboard_input() {
            let img = wheel_image(512, self.value, self.linear, self.gray_on);
            ui.ctx().copy_image(img);
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([270.0, 470.0]).with_always_on_top(),
        ..Default::default()
    };
    eframe::run_native("Color Picker", options, Box::new(|_| Ok(Box::new(App::default()))))
}
// สวิตช์เปิด/ปิด (egui ไม่มีให้ ต้องวาดเอง)
fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed(); // ให้ .changed() เป็น true
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on); // 0.0 → 1.0 แบบค่อย ๆ เลื่อน
    let radius = rect.height() / 2.0;
    let bg = if *on { ui.visuals().selection.bg_fill } else { ui.visuals().widgets.inactive.bg_fill };
    ui.painter().rect_filled(rect, radius, bg);
    let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), radius - 3.0, Color32::WHITE);
    response
}

// สีที่ hue/saturation ตามที่ขอ แต่ค่าเทา (Rec.709) เท่ากับ target เสมอ
// สีที่ hue/saturation ตามที่ขอ แต่ luminance จริง (คิดในแสงแบบ linear) เท่ากับ target
fn equal_gray_color(h: f32, s: f32, target: f32, linear: bool) -> Color32 {
    let (decode, encode): (fn(f32) -> f32, fn(f32) -> f32) =
        if linear { (to_linear, to_srgb) } else { (|x| x, |x| x) };

    let base = hsv_to_color(h, s, 1.0);
    let rgb = [base.r(), base.g(), base.b()].map(|x| decode(x as f32 / 255.0));
    let gray = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];

    let mut out = rgb.map(|x| x * target / gray);
    let max = out[0].max(out[1]).max(out[2]);
    if max > 1.0 {
        let t = (1.0 - target) / (max - target);
        out = out.map(|x| t * x + (1.0 - t) * target);
    }

    let to_u8 = |x: f32| (encode(x.clamp(0.0, 1.0)) * 255.0).round() as u8;
    Color32::from_rgb(to_u8(out[0]), to_u8(out[1]), to_u8(out[2]))
}
// ค่าสีบนจอ (sRGB) → ปริมาณแสงจริง (linear)
fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

// ปริมาณแสงจริง (linear) → ค่าสีบนจอ (sRGB)
fn to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}
fn to_gray(c: Color32) -> Color32 {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|x| to_linear(x as f32 / 255.0));
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    Color32::from_gray((to_srgb(y) * 255.0).round() as u8)
}
// อ่านสีของ pixel ใต้เมาส์ (ได้ทั้งจอ ไม่ใช่แค่ในแอปเรา)
fn pixel_under_cursor() -> Option<Color32> {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        let hdc = GetDC(None);
        let c = GetPixel(hdc, p.x, p.y).0; // รูปแบบ 0x00BBGGRR
        ReleaseDC(None, hdc);
        if c == 0xFFFF_FFFF {
            return None; // อ่านไม่ได้
        }
        Some(Color32::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8))
    }
}

// แปลงสีกลับเป็น hue / sat / value ของแอป
fn color_to_state(c: Color32, linear: bool) -> (f32, f32, f32) {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|x| x as f32 / 255.0);

    // hue: สูตร HSV ปกติ
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let hue = if d == 0.0 { 0.0 }
        else if max == r { ((g - b) / d).rem_euclid(6.0) / 6.0 }
        else if max == g { ((b - r) / d + 2.0) / 6.0 }
        else { ((r - g) / d + 4.0) / 6.0 };

    // value: ค่าเทาของสีนี้ (สูตรเดียวกับ equal_gray_color)
    let f = |x: f32| if linear { to_linear(x) } else { x };
    let value = 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);

    // sat: ลอง 0.00–1.00 แล้วเลือกค่าที่ได้สีใกล้ที่สุด
    let dist = |s: f32| {
        let t = equal_gray_color(hue, s, value, linear);
        let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
        d(t.r(), c.r()) + d(t.g(), c.g()) + d(t.b(), c.b())
    };
    let sat = (0..=100).map(|i| i as f32 / 100.0).min_by_key(|&s| dist(s)).unwrap();

    (hue, sat, value)
}
// ข้อมูลที่ไม่ขึ้นกับ value: คำนวณครั้งเดียว ใช้ซ้ำได้ตลอด
struct WheelCache {
    n: usize,
    linear: bool,
    base: Vec<[f32; 3]>, // สีสดสุดของแต่ละ pixel
    gray: Vec<f32>,      // ค่าเทาของสีนั้น
    lut: Vec<u8>,        // ตารางแปลงกลับเป็นค่าบนจอ (4096 ช่อง)
}

impl WheelCache {
    fn new(n: usize, linear: bool) -> Self {
        let decode = |x: f32| if linear { to_linear(x) } else { x };
        let encode = |x: f32| if linear { to_srgb(x) } else { x };
        let mut base = Vec::with_capacity(n * n);
        let mut gray = Vec::with_capacity(n * n);
        for y in 0..n {
            for x in 0..n {
                let c = hsv_to_color((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32, 1.0);
                let rgb = [c.r(), c.g(), c.b()].map(|v| decode(v as f32 / 255.0));
                gray.push(0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]);
                base.push(rgb);
            }
        }
        let lut = (0..4096).map(|i| (encode(i as f32 / 4095.0) * 255.0).round() as u8).collect();
        Self { n, linear, base, gray, lut }
    }

    // สร้างภาพจากแคช: เหลือแค่คูณ/ผสม + เปิดตาราง ไม่มี powf แล้ว
    fn image(&self, target: f32, gray_on: bool) -> egui::ColorImage {
        let enc = |x: f32| self.lut[(x.clamp(0.0, 1.0) * 4095.0) as usize];
        let pixels = self.base.iter().zip(&self.gray).map(|(rgb, &g)| {
            if gray_on && self.linear {
                let v = enc(target); // โหมด Luminance + เทา: ทุก pixel เทาเท่ากันอยู่แล้ว
                return Color32::from_rgb(v, v, v);
            }
            let mut out = rgb.map(|x| x * target / g);
            let max = out[0].max(out[1]).max(out[2]);
            if max > 1.0 {
                let t = (1.0 - target) / (max - target);
                out = out.map(|x| t * x + (1.0 - t) * target);
            }
            let [r, gg, b] = out.map(|x| enc(x));
            Color32::from_rgb(r, gg, b)
        }).collect();
        egui::ColorImage::new([self.n, self.n], pixels)
    }
}