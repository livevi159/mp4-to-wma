//! MP4 转音频转换 · Rust 单文件版
//! 原生窗口 (egui), 不依赖 WebView2 / 浏览器 / Python 运行时。
//! 内嵌 ffmpeg 在首次转换前释放到本地缓存目录, 因此整个程序只有一个 exe。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod engine;
mod icon;

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Layout, Rect, RichText, Rounding, Sense,
    Stroke, Vec2,
};
use engine::{ConvertJob, Fmt, Meta};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WINDOW_TITLE: &str = "MP4 转音频转换";
const LEGACY_TITLES: [&str; 2] = ["MP4 转 WMA/MP3 音频转换", "MP4 转 WMA 音频转换"];
const INSTANCE_PORT: u16 = 49765;

const GREEN: Color32 = Color32::from_rgb(0x31, 0xC2, 0x7C);
const GREEN_DEEP: Color32 = Color32::from_rgb(0x1F, 0xA0, 0x62);
const GREEN_SOFT: Color32 = Color32::from_rgba_premultiplied(0x0A, 0x2C, 0x1C, 0x0C);
const TEXT: Color32 = Color32::from_rgb(0x1B, 0x1F, 0x1D);
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x94, 0x90);
const LINE: Color32 = Color32::from_rgb(0xE6, 0xEA, 0xE8);
const CARD: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
const PAGE: Color32 = Color32::from_rgb(0xF4, 0xF6, 0xF5);
const WAVE_OFF: Color32 = Color32::from_rgb(0xC7, 0xD2, 0xCC);
const FAIL: Color32 = Color32::from_rgb(0xD9, 0x53, 0x4F);

#[derive(Clone, Copy, PartialEq)]
enum State {
    Probing,
    Ready,
    Running(f32),
    Done,
    Failed,
}

struct Item {
    id: u64,
    path: PathBuf,
    name: String,
    meta: Meta,
    sel: (f64, f64),
    gain: f32,
    checked: bool,
    state: State,
    note: String,
    peaks: Arc<Vec<f32>>,
    out: Option<PathBuf>,
}

enum Msg {
    Engine(Result<PathBuf, String>),
    Probed { id: u64, meta: Meta },
    ProbeFail { id: u64, msg: String },
    Peaks { id: u64, peaks: Vec<f32> },
    Progress { id: u64, p: f32 },
    Done { id: u64, out: PathBuf },
    Fail { id: u64, msg: String },
    AllDone,
    Preview { gen: u64, wav: Vec<u8>, dur: f64 },
    PreviewFail { gen: u64, msg: String },
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    New(f64),
    Start,
    End,
}

struct App {
    items: Vec<Item>,
    focused: Option<u64>,
    next_id: u64,
    pending_probe: Vec<u64>,

    fmt: Fmt,
    bitrate: u32,
    out_dir: String,

    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,

    ffmpeg: PathBuf,
    ff_ready: bool,
    ff_note: String,

    converting: bool,
    conv_total: usize,
    conv_done: usize,

    audio: Option<(OutputStream, OutputStreamHandle)>,
    sink: Option<Sink>,
    playing: bool,
    play_start: Instant,
    play_dur: f64,
    preview_gen: u64,
    preview_pending: bool,

    drag: Drag,
    toast: Option<(String, Instant)>,
    boot: Instant,
    first_frame: bool,
    _listener: Option<TcpListener>,
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 4 && args[1] == "--selftest" {
        run_selftest(PathBuf::from(&args[2]), PathBuf::from(&args[3]));
        return Ok(());
    }
    if args.len() >= 4 && args[1] == "--audiotest" {
        run_audiotest(PathBuf::from(&args[2]), PathBuf::from(&args[3]));
        return Ok(());
    }

    let boot = Instant::now();
    // 支持把视频/音频直接拖到 exe 图标上打开
    let initial_files: Vec<PathBuf> = args
        .iter()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    let listener = TcpListener::bind(("127.0.0.1", INSTANCE_PORT)).ok();
    if listener.is_none() {
        activate_existing();
        return Ok(());
    }

    let icon = egui::IconData {
        rgba: icon::rgba(128),
        width: 128,
        height: 128,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([1180.0, 812.0])
            .with_min_inner_size([980.0, 640.0])
            .with_icon(icon),
        vsync: true,
        ..Default::default()
    };

    eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, listener, boot, initial_files)))),
    )
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        listener: Option<TcpListener>,
        boot: Instant,
        initial_files: Vec<PathBuf>,
    ) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);

        let (tx, rx) = channel();
        let out_dir = default_out_dir();

        // 后台准备 ffmpeg, 窗口先出来
        {
            let tx = tx.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let r = engine::ensure_ffmpeg();
                send(&tx, &ctx, Msg::Engine(r));
            });
        }

        let mut app = Self {
            items: Vec::new(),
            focused: None,
            next_id: 0,
            pending_probe: Vec::new(),
            fmt: Fmt::Wma,
            bitrate: 192,
            out_dir,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            ffmpeg: PathBuf::new(),
            ff_ready: false,
            ff_note: "正在准备编码器…".to_string(),
            converting: false,
            conv_total: 0,
            conv_done: 0,
            audio: None,
            sink: None,
            playing: false,
            play_start: Instant::now(),
            play_dur: 0.0,
            preview_gen: 0,
            preview_pending: false,
            drag: Drag::None,
            toast: None,
            boot,
            first_frame: true,
            _listener: listener,
        };

        if !initial_files.is_empty() {
            app.add_paths(initial_files);
        }
        app
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        for p in paths {
            if !p.is_file() || self.items.iter().any(|i| i.path == p) {
                continue;
            }
            self.next_id += 1;
            let id = self.next_id;
            let name = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "audio".into());
            self.items.push(Item {
                id,
                path: p,
                name,
                meta: Meta::default(),
                sel: (0.0, 0.0),
                gain: 0.0,
                checked: true,
                state: State::Probing,
                note: "解析中…".into(),
                peaks: Arc::new(Vec::new()),
                out: None,
            });
            if self.ff_ready {
                self.spawn_probe(id);
            } else {
                self.pending_probe.push(id);
            }
            added += 1;
        }
        if added > 0 && self.focused.is_none() {
            self.focused = self.items.first().map(|i| i.id);
        }
        if added == 0 {
            self.toast("没有新增文件（可能已在列表里）");
        }
    }

    fn spawn_probe(&mut self, id: u64) {
        let Some(idx) = self.index_of(id) else { return };
        let path = self.items[idx].path.clone();
        let ff = self.ffmpeg.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || match engine::probe(&ff, &path) {
            Ok(meta) => {
                send(&tx, &ctx, Msg::Probed { id, meta });
                if let Ok(pk) = engine::peaks(&ff, &path, 1500) {
                    send(&tx, &ctx, Msg::Peaks { id, peaks: pk });
                }
            }
            Err(e) => {
                send(&tx, &ctx, Msg::ProbeFail { id, msg: e });
            }
        });
    }

    fn pick_files(&mut self) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("选择视频或音频文件")
            .add_filter(
                "视频 / 音频",
                &[
                    "mp4", "mov", "mkv", "m4v", "avi", "webm", "flv", "wmv", "ts", "mpg", "3gp",
                    "mp3", "wav", "m4a", "aac", "flac", "ogg", "wma", "opus", "amr",
                ],
            )
            .add_filter("所有文件", &["*"]);
        if let Some(dir) = std::env::var_os("USERPROFILE") {
            let music = PathBuf::from(&dir).join("Music");
            if music.is_dir() {
                dlg = dlg.set_directory(music);
            }
        }
        if let Some(files) = dlg.pick_files() {
            self.add_paths(files);
        }
    }

    fn pick_out_dir(&mut self) {
        let mut dlg = rfd::FileDialog::new().set_title("选择保存目录");
        let cur = PathBuf::from(self.out_dir.trim());
        if cur.is_dir() {
            dlg = dlg.set_directory(&cur);
        }
        if let Some(dir) = dlg.pick_folder() {
            self.out_dir = dir.to_string_lossy().to_string();
        }
    }

    fn request_preview(&mut self, id: u64) {
        let Some(idx) = self.index_of(id) else { return };
        let it = &self.items[idx];
        if it.meta.duration <= 0.0 {
            self.toast("文件还没解析完");
            return;
        }
        let dur = (it.sel.1 - it.sel.0).max(0.05).min(60.0);
        let start = it.sel.0;
        let gain = it.gain;
        let path = it.path.clone();
        let ff = self.ffmpeg.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();

        self.preview_gen += 1;
        let gen = self.preview_gen;
        self.preview_pending = true;
        std::thread::spawn(move || match engine::preview_wav(&ff, &path, start, dur, gain) {
            Ok(wav) => {
                send(&tx, &ctx, Msg::Preview { gen, wav, dur });
            }
            Err(e) => {
                send(&tx, &ctx, Msg::PreviewFail { gen, msg: e });
            }
        });
    }

    fn stop_audio(&mut self) {
        if let Some(s) = self.sink.take() {
            s.stop();
        }
        self.playing = false;
        self.preview_pending = false;
    }

    fn play_wav(&mut self, wav: Vec<u8>, dur: f64) {
        // 自己解析 ffmpeg 输出的 PCM, 不依赖任何解码器插件
        let (sr, ch, samples) = match parse_wav_pcm(&wav) {
            Ok(v) => v,
            Err(e) => {
                self.toast(e);
                return;
            }
        };
        if samples.is_empty() {
            self.toast("试听数据为空");
            return;
        }

        if self.audio.is_none() {
            self.audio = OutputStream::try_default().ok();
        }
        let Some((_, handle)) = &self.audio else {
            self.toast("没有可用的音频输出设备，无法试听（不影响转换）");
            return;
        };
        match Sink::try_new(handle) {
            Ok(sink) => {
                let buf = rodio::buffer::SamplesBuffer::new(ch, sr, samples);
                sink.append(buf.repeat_infinite());
                self.sink = Some(sink);
                self.playing = true;
                self.play_start = Instant::now();
                self.play_dur = dur.max(0.05);
            }
            Err(e) => self.toast(format!("试听播放失败: {e}")),
        }
    }

    fn start_convert(&mut self) {
        if self.converting {
            return;
        }
        if !self.ff_ready {
            self.toast("编码器还在准备，请稍等一下");
            return;
        }
        let out_dir = PathBuf::from(self.out_dir.trim());
        if out_dir.as_os_str().is_empty() {
            self.toast("请先选择保存目录");
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            self.toast(format!("建目录失败: {e}"));
            return;
        }

        let ids: Vec<u64> = self
            .items
            .iter()
            .filter(|i| {
                i.checked
                    && matches!(i.state, State::Ready | State::Done | State::Failed)
                    && i.meta.duration > 0.0
            })
            .map(|i| i.id)
            .collect();
        if ids.is_empty() {
            self.toast("请先勾选要转换的文件");
            return;
        }

        let fmt = self.fmt;
        let bitrate = self.bitrate;
        let mut jobs: Vec<(u64, ConvertJob)> = Vec::new();
        for id in &ids {
            let Some(idx) = self.index_of(*id) else { continue };
            let it = &self.items[idx];
            let start = it.sel.0;
            let dur = (it.sel.1 - it.sel.0).max(0.05);
            let dst = engine::unique_path(&out_dir, &it.name, fmt.ext());
            jobs.push((
                it.id,
                ConvertJob {
                    src: it.path.clone(),
                    dst,
                    start,
                    dur,
                    gain: it.gain,
                    fmt,
                    bitrate,
                    channels: it.meta.channels,
                    sample_rate: it.meta.sample_rate,
                    title: it.name.clone(),
                },
            ));
        }
        for (id, _) in &jobs {
            if let Some(idx) = self.index_of(*id) {
                self.items[idx].state = State::Running(0.0);
                self.items[idx].note = "排队中".into();
            }
        }

        self.converting = true;
        self.conv_total = jobs.len();
        self.conv_done = 0;

        let ff = self.ffmpeg.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            for (id, job) in jobs {
                let txp = tx.clone();
                let ctxp = ctx.clone();
                let r = engine::convert(&ff, &job, move |p| {
                    send(&txp, &ctxp, Msg::Progress { id, p });
                });
                match r {
                    Ok(()) => {
                        send(&tx, &ctx, Msg::Done { id, out: job.dst.clone() });
                    }
                    Err(e) => {
                        send(&tx, &ctx, Msg::Fail { id, msg: e });
                    }
                }
            }
            send(&tx, &ctx, Msg::AllDone);
        });
    }

    fn drain(&mut self, ctx: &egui::Context) {
        let mut dirty = false;
        while let Ok(msg) = self.rx.try_recv() {
            dirty = true;
            match msg {
                Msg::Engine(Ok(path)) => {
                    self.ffmpeg = path;
                    self.ff_ready = true;
                    self.ff_note = String::new();
                    let pending = std::mem::take(&mut self.pending_probe);
                    for id in pending {
                        self.spawn_probe(id);
                    }
                }
                Msg::Engine(Err(e)) => {
                    self.ff_note = format!("编码器不可用: {e}");
                }
                Msg::Probed { id, meta } => {
                    if let Some(idx) = self.index_of(id) {
                        let d = meta.duration;
                        self.items[idx].meta = meta;
                        self.items[idx].sel = (0.0, d);
                        self.items[idx].state = State::Ready;
                        self.items[idx].note = "就绪".into();
                    }
                }
                Msg::ProbeFail { id, msg } => {
                    if let Some(idx) = self.index_of(id) {
                        self.items[idx].state = State::Failed;
                        self.items[idx].note = msg;
                    }
                }
                Msg::Peaks { id, peaks } => {
                    if let Some(idx) = self.index_of(id) {
                        self.items[idx].peaks = Arc::new(peaks);
                    }
                }
                Msg::Progress { id, p } => {
                    if let Some(idx) = self.index_of(id) {
                        self.items[idx].state = State::Running(p);
                        self.items[idx].note = format!("转换中 {:.0}%", p * 100.0);
                    }
                }
                Msg::Done { id, out } => {
                    if let Some(idx) = self.index_of(id) {
                        self.items[idx].state = State::Done;
                        self.items[idx].out = Some(out.clone());
                        let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                        self.items[idx].note = format!("完成 · {}", human_size(size));
                    }
                    self.conv_done += 1;
                }
                Msg::Fail { id, msg } => {
                    if let Some(idx) = self.index_of(id) {
                        self.items[idx].state = State::Failed;
                        self.items[idx].note = msg;
                    }
                    self.conv_done += 1;
                }
                Msg::AllDone => {
                    self.converting = false;
                    self.toast("转换完成");
                }
                Msg::Preview { gen, wav, dur } => {
                    if gen == self.preview_gen {
                        self.preview_pending = false;
                        self.play_wav(wav, dur);
                    }
                }
                Msg::PreviewFail { gen, msg } => {
                    if gen == self.preview_gen {
                        self.preview_pending = false;
                        self.toast(format!("试听失败: {msg}"));
                    }
                }
            }
        }
        if dirty {
            ctx.request_repaint();
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .exact_height(62.0)
            .frame(
                egui::Frame::none()
                    .fill(CARD)
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    paint_logo(ui.painter(), r);

                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(RichText::new("MP4 转音频").size(17.0).strong().color(TEXT));
                        ui.label(
                            RichText::new("视频提取音轨 · 剪一段 · 调音量")
                                .size(11.0)
                                .color(MUTED),
                        );
                    });

                    ui.add_space(26.0);
                    if ui.add(ghost_button("＋  添加文件")).clicked() {
                        self.pick_files();
                    }
                    if !self.items.is_empty() && ui.add(ghost_button("清空列表")).clicked() {
                        self.items.clear();
                        self.focused = None;
                        self.stop_audio();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("bitrate")
                            .width(104.0)
                            .selected_text(RichText::new(format!("{} kbps", self.bitrate)).size(13.0))
                            .show_ui(ui, |ui| {
                                for b in [64u32, 96, 128, 160, 192, 256, 320] {
                                    ui.selectable_value(
                                        &mut self.bitrate,
                                        b,
                                        format!("{b} kbps"),
                                    );
                                }
                            });
                        ui.label(RichText::new("码率").size(12.0).color(MUTED));

                        egui::ComboBox::from_id_salt("fmt")
                            .width(84.0)
                            .selected_text(RichText::new(self.fmt.label()).size(13.0).strong())
                            .show_ui(ui, |ui| {
                                for f in [Fmt::Wma, Fmt::Mp3] {
                                    let txt = format!("{} · {}", f.label(), f.note());
                                    ui.selectable_value(&mut self.fmt, f, txt);
                                }
                            });
                        ui.label(RichText::new("输出格式").size(12.0).color(MUTED));
                    });
                });
            });
    }

    fn bottom_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom")
            .exact_height(74.0)
            .frame(
                egui::Frame::none()
                    .fill(CARD)
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0))
                    .stroke(Stroke::new(1.0_f32, LINE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("保存到").size(12.0).color(MUTED));
                            let path = self.out_dir.clone();
                            let shown = truncate_text(
                                ui.painter(),
                                &path,
                                FontId::proportional(13.0),
                                ui.available_width() - 96.0,
                            );
                            let resp = ui.add(
                                egui::Label::new(RichText::new(shown).size(13.0).color(TEXT))
                                    .sense(Sense::click()),
                            );
                            if resp.clicked() {
                                self.pick_out_dir();
                            }
                            if ui.add(ghost_button("选择目录")).clicked() {
                                self.pick_out_dir();
                            }
                        });
                        ui.add_space(2.0);
                        let hint = if self.converting {
                            format!("正在转换 {}/{}", self.conv_done + 1, self.conv_total)
                        } else if !self.ff_note.is_empty() {
                            self.ff_note.clone()
                        } else {
                            "内置 FFmpeg · 单文件免安装".to_string()
                        };
                        let color = if self.converting { GREEN_DEEP } else { MUTED };
                        ui.label(RichText::new(hint).size(11.5).color(color));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enabled = !self.items.is_empty();
                        let mut btn = egui::Button::new(
                            RichText::new("开始转换")
                                .size(15.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if enabled { GREEN } else { Color32::from_rgb(0xC8, 0xCF, 0xCB) })
                        .rounding(Rounding::same(22.0))
                        .min_size(Vec2::new(148.0, 44.0));
                        if !enabled {
                            btn = btn.fill(Color32::from_rgb(0xC8, 0xCF, 0xCB));
                        }
                        if ui.add_enabled(enabled, btn).clicked() {
                            self.start_convert();
                        }
                        if let Some(idx) = self.focused.and_then(|id| self.index_of(id)) {
                            if let Some(out) = self.items[idx].out.clone() {
                                if ui.add(ghost_button("打开输出目录")).clicked() {
                                    open_in_explorer(out.parent().unwrap_or(&out));
                                }
                            }
                        }
                    });
                });
            });
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("文件列表 · {}", self.items.len()))
                    .size(12.5)
                    .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.items.is_empty() {
                    let all = self.items.iter().all(|i| i.checked);
                    let label = if all { "全不选" } else { "全选" };
                    if ui
                        .add(egui::Label::new(RichText::new(label).size(12.0).color(GREEN_DEEP)).sense(Sense::click()))
                        .clicked()
                    {
                        for it in self.items.iter_mut() {
                            it.checked = !all;
                        }
                    }
                }
            });
        });
        ui.add_space(6.0);

        let mut focus: Option<u64> = None;
        let mut toggled: Option<u64> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in 0..self.items.len() {
                    let it = &self.items[i];
                    let id = it.id;
                    let is_focus = self.focused == Some(id);
                    let w = ui.available_width();
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(w, 64.0), Sense::click());

                    let p = ui.painter();
                    if resp.hovered() && !is_focus {
                        p.rect_filled(rect, Rounding::same(10.0), Color32::from_rgb(0xF7, 0xF9, 0xF8));
                    }
                    if is_focus {
                        p.rect_filled(rect, Rounding::same(10.0), GREEN_SOFT);
                        p.rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.0_f32, GREEN));
                    }
                    if resp.clicked() {
                        focus = Some(id);
                    }

                    // 复选框
                    let cb = Rect::from_center_size(
                        egui::pos2(rect.left() + 20.0, rect.center().y),
                        Vec2::splat(17.0),
                    );
                    let checked = it.checked;
                    p.rect(
                        cb,
                        Rounding::same(5.0),
                        if checked { GREEN } else { Color32::WHITE },
                        Stroke::new(1.2_f32, if checked { GREEN } else { Color32::from_rgb(0xCF, 0xD6, 0xD2) }),
                    );
                    if checked {
                        let s = Stroke::new(2.0_f32, Color32::WHITE);
                        p.line_segment(
                            [egui::pos2(cb.left() + 4.0, cb.center().y), egui::pos2(cb.center().x - 0.5, cb.bottom() - 4.5)],
                            s,
                        );
                        p.line_segment(
                            [egui::pos2(cb.center().x - 0.5, cb.bottom() - 4.5), egui::pos2(cb.right() - 3.5, cb.top() + 4.5)],
                            s,
                        );
                    }
                    if resp.clicked() && cb.expand(4.0).contains(resp.interact_pointer_pos().unwrap_or(cb.center())) {
                        toggled = Some(id);
                    }

                    let name_font = FontId::proportional(14.5);
                    let text_w = rect.width() - 120.0;
                    let nm = truncate_text(p, &it.name, name_font.clone(), text_w);
                    p.text(
                        egui::pos2(rect.left() + 38.0, rect.top() + 14.0),
                        Align2::LEFT_TOP,
                        nm,
                        name_font,
                        TEXT,
                    );

                    let meta_line = match it.state {
                        State::Probing => "解析中…".to_string(),
                        State::Failed => it.note.clone(),
                        State::Running(p) => format!("转换中 {:.0}%", p * 100.0),
                        State::Done => match it.out.as_ref().and_then(|p| p.file_name()) {
                            Some(f) => format!("已完成 · {}", f.to_string_lossy()),
                            None => "已完成".to_string(),
                        },
                        State::Ready => {
                            let ch = match it.meta.channels {
                                1 => "单声道".to_string(),
                                2 => "立体声".to_string(),
                                0 => "—".to_string(),
                                n => format!("{n} 声道"),
                            };
                            format!(
                                "{} · {} · {:.1} kHz",
                                fmt_time(it.meta.duration),
                                ch,
                                it.meta.sample_rate as f32 / 1000.0
                            )
                        }
                    };
                    let st_color = match it.state {
                        State::Failed => FAIL,
                        State::Done => GREEN_DEEP,
                        State::Running(_) => GREEN_DEEP,
                        _ => MUTED,
                    };
                    p.text(
                        egui::pos2(rect.left() + 38.0, rect.bottom() - 26.0),
                        Align2::LEFT_TOP,
                        truncate_text(p, &meta_line, FontId::proportional(11.5), text_w),
                        FontId::proportional(11.5),
                        st_color,
                    );

                    if let State::Running(pr) = it.state {
                        let bar = Rect::from_min_size(
                            egui::pos2(rect.left() + 38.0, rect.bottom() - 12.0),
                            Vec2::new((rect.width() - 60.0).max(10.0), 3.0),
                        );
                        p.rect_filled(bar, Rounding::same(2.0), Color32::from_rgb(0xE7, 0xEC, 0xE9));
                        let mut fill = bar;
                        fill.set_width(bar.width() * pr.clamp(0.0, 1.0));
                        p.rect_filled(fill, Rounding::same(2.0), GREEN);
                    } else if matches!(it.state, State::Done) {
                        p.circle_filled(
                            egui::pos2(rect.right() - 22.0, rect.top() + 22.0),
                            7.0,
                            GREEN,
                        );
                    }
                }
            });

        if let Some(id) = toggled {
            if let Some(idx) = self.index_of(id) {
                self.items[idx].checked = !self.items[idx].checked;
            }
        }
        if let Some(id) = focus {
            self.focused = Some(id);
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.focused else {
            self.empty_state(ui);
            return;
        };
        let Some(idx) = self.index_of(id) else {
            self.empty_state(ui);
            return;
        };

        let name = self.items[idx].name.clone();
        let meta = self.items[idx].meta.clone();
        let peaks = self.items[idx].peaks.clone();
        let note = self.items[idx].note.clone();
        let state = self.items[idx].state;
        let mut sel = self.items[idx].sel;
        let mut gain = self.items[idx].gain;
        let dur = meta.duration;

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&name).size(20.0).strong().color(TEXT));
            ui.add_space(8.0);
            if dur > 0.0 {
                ui.label(
                    RichText::new(format!(
                        "{} · {:.1} kHz · {}",
                        fmt_time(dur),
                        meta.sample_rate as f32 / 1000.0,
                        if meta.has_video { "含视频" } else { "纯音频" }
                    ))
                    .size(12.0)
                    .color(MUTED),
                );
            }
        });
        ui.add_space(10.0);

        let card = egui::Frame::none()
            .fill(CARD)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, LINE))
            .inner_margin(egui::Margin::same(16.0));

        let mut do_preview = false;
        let mut do_stop = false;

        card.show(ui, |ui| {
            // 剪裁点微调: 把起点/终点整体前移或后移 0.1 秒
            ui.horizontal(|ui| {
                ui.label(RichText::new("起点").size(12.0).color(MUTED));
                if nudge_btn(ui, "◀ 0.1s", "剪裁点前移 0.1 秒（起点更早）") {
                    sel.0 = step_sec(sel.0, -0.1).clamp(0.0, (sel.1 - 0.1).max(0.0));
                }
                let mut s = sel.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut s)
                            .speed(0.05)
                            .range(0.0..=dur)
                            .max_decimals(2)
                            .suffix(" s"),
                    )
                    .changed()
                {
                    sel.0 = s.min(sel.1 - 0.1).max(0.0);
                }
                if nudge_btn(ui, "0.1s ▶", "剪裁点后移 0.1 秒（起点更晚）") {
                    sel.0 = step_sec(sel.0, 0.1).clamp(0.0, (sel.1 - 0.1).max(0.0));
                }

                ui.add_space(12.0);
                ui.label(RichText::new("终点").size(12.0).color(MUTED));
                if nudge_btn(ui, "◀ 0.1s", "剪裁点前移 0.1 秒（终点更早）") {
                    sel.1 = step_sec(sel.1, -0.1).clamp((sel.0 + 0.1).min(dur), dur);
                }
                let mut e = sel.1;
                if ui
                    .add(
                        egui::DragValue::new(&mut e)
                            .speed(0.05)
                            .range(0.0..=dur)
                            .max_decimals(2)
                            .suffix(" s"),
                    )
                    .changed()
                {
                    sel.1 = e.max(sel.0 + 0.1).min(dur);
                }
                if nudge_btn(ui, "0.1s ▶", "剪裁点后移 0.1 秒（终点更晚）") {
                    sel.1 = step_sec(sel.1, 0.1).clamp((sel.0 + 0.1).min(dur), dur);
                }

                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("时长 {:.1}s", (sel.1 - sel.0).max(0.0)))
                        .size(12.5)
                        .color(GREEN_DEEP),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(ghost_button("还原全段")).clicked() {
                        sel = (0.0, dur);
                    }
                });
            });

            ui.add_space(10.0);

            // 波形
            let h = 170.0;
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), h),
                Sense::click_and_drag(),
            );
            let p = ui.painter_at(rect);
            p.rect_filled(rect, Rounding::same(10.0), Color32::from_rgb(0xFB, 0xFC, 0xFC));

            if peaks.is_empty() {
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "正在解析波形…",
                    FontId::proportional(12.5),
                    MUTED,
                );
            } else if dur > 0.0 {
                let w = rect.width();
                let step = 3.0f32;
                let cols = (w / step).floor().max(1.0) as usize;
                let n = peaks.len();
                let cy = rect.center().y;
                let max_h = h * 0.44;
                for c in 0..cols {
                    let i0 = c * n / cols;
                    let i1 = (((c + 1) * n / cols).max(i0 + 1)).min(n);
                    let mut peak = 0f32;
                    for k in i0..i1 {
                        peak = peak.max(peaks[k]);
                    }
                    let bh = (peak * max_h).max(0.7);
                    let x = rect.left() + c as f32 * step + step * 0.5;
                    let t = ((x - rect.left()) / w) as f64 * dur;
                    let col = if t >= sel.0 && t <= sel.1 { GREEN } else { WAVE_OFF };
                    p.line_segment(
                        [egui::pos2(x, cy - bh), egui::pos2(x, cy + bh)],
                        Stroke::new(1.1_f32, col),
                    );
                }
                p.line_segment(
                    [egui::pos2(rect.left(), cy), egui::pos2(rect.right(), cy)],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 10)),
                );

                // 选区
                let x0 = rect.left() + (sel.0 / dur) as f32 * w;
                let x1 = rect.left() + (sel.1 / dur) as f32 * w;
                p.rect_filled(
                    Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom())),
                    Rounding::same(6.0),
                    Color32::from_rgba_unmultiplied(0x31, 0xC2, 0x7C, 18),
                );
                for x in [x0, x1] {
                    p.line_segment(
                        [egui::pos2(x, rect.top() + 4.0), egui::pos2(x, rect.bottom() - 4.0)],
                        Stroke::new(2.0_f32, GREEN_DEEP),
                    );
                    p.rect_filled(
                        Rect::from_center_size(
                            egui::pos2(x, rect.center().y),
                            Vec2::new(3.0, 30.0),
                        ),
                        Rounding::same(2.0),
                        GREEN_DEEP,
                    );
                }

                // 播放游标
                if self.playing && self.play_dur > 0.0 {
                    let t = self.play_start.elapsed().as_secs_f64() % self.play_dur;
                    let rel = t / (sel.1 - sel.0).max(0.05);
                    let x = x0 + (x1 - x0) * rel.clamp(0.0, 1.0) as f32;
                    p.line_segment(
                        [egui::pos2(x, rect.top() + 4.0), egui::pos2(x, rect.bottom() - 4.0)],
                        Stroke::new(1.5_f32, Color32::from_rgb(0x18, 0x3A, 0x2A)),
                    );
                }

                // 拖拽交互: 只有真正拖动才改选区, 单击不破坏已有选区
                let pps = w / dur as f32;
                if let Some(pos) = resp.interact_pointer_pos() {
                    let t = (((pos.x - rect.left()) / w) as f64 * dur).clamp(0.0, dur);
                    let tol = (8.0 / pps) as f64;
                    if resp.drag_started() {
                        if (t - sel.0).abs() <= tol {
                            self.drag = Drag::Start;
                        } else if (t - sel.1).abs() <= tol {
                            self.drag = Drag::End;
                        } else {
                            self.drag = Drag::New(t);
                            sel = (t, t);
                        }
                    }
                    if resp.dragged() {
                        match self.drag {
                            Drag::New(anchor) => {
                                sel = (anchor.min(t), anchor.max(t));
                            }
                            Drag::Start => sel.0 = t.min(sel.1 - 0.05).max(0.0),
                            Drag::End => sel.1 = t.max(sel.0 + 0.05).min(dur),
                            Drag::None => {}
                        }
                    }
                    if resp.hovered() && self.drag == Drag::None {
                        if (t - sel.0).abs() <= tol || (t - sel.1).abs() <= tol {
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        }
                    }
                }
                if resp.drag_stopped() {
                    self.drag = Drag::None;
                    // 拖出来的选区太短就补到最小长度, 避免 0 秒片段
                    if sel.1 - sel.0 < 0.1 {
                        sel.1 = (sel.0 + 0.1).min(dur);
                        sel.0 = (sel.1 - 0.1).max(0.0);
                    }
                }

                // 鼠标停在波形上时, 方向键把距离最近的剪裁点前后挪 0.1 秒
                if resp.hovered() && self.drag == Drag::None {
                    let (kl, kr) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::ArrowLeft),
                            i.key_pressed(egui::Key::ArrowRight),
                        )
                    });
                    if kl || kr {
                        let d = if kl { -0.1 } else { 0.1 };
                        let at = resp
                            .hover_pos()
                            .map(|q| (((q.x - rect.left()) / w) as f64 * dur).clamp(0.0, dur))
                            .unwrap_or(sel.0);
                        if (at - sel.0).abs() <= (at - sel.1).abs() {
                            sel.0 = step_sec(sel.0, d).clamp(0.0, (sel.1 - 0.1).max(0.0));
                        } else {
                            sel.1 = step_sec(sel.1, d).clamp((sel.0 + 0.1).min(dur), dur);
                        }
                    }
                }
            }

            ui.add_space(10.0);

            // 音量
            ui.horizontal(|ui| {
                ui.label(RichText::new("音量").size(12.0).color(MUTED));
                draw_gain_slider(ui, &mut gain);
                ui.add_space(8.0);
                for v in [-6.0f32, -3.0, 0.0, 3.0, 6.0] {
                    let label = if v > 0.0 { format!("+{v:.0}") } else { format!("{v:.0}") };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).size(11.5).color(TEXT))
                                .fill(Color32::from_rgb(0xF1, 0xF4, 0xF2))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(34.0, 22.0)),
                        )
                        .clicked()
                    {
                        gain = v;
                    }
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if self.playing {
                    if ui.add(primary_small("■  停止试听")).clicked() {
                        do_stop = true;
                    }
                } else {
                    let label = if self.preview_pending {
                        "生成试听中…"
                    } else {
                        "▶  试听选区"
                    };
                    if ui.add(primary_small(label)).clicked() {
                        do_preview = true;
                    }
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("试听会实时套用剪切和音量 · 剪裁点可拖动, 或用 ◀ ▶ 按钮微调 0.1 秒")
                        .size(11.5)
                        .color(MUTED),
                );
                if self.playing {
                    ui.add_space(6.0);
                    ui.label(RichText::new("循环播放中").size(11.5).color(GREEN_DEEP));
                }
            });

            if matches!(state, State::Failed) {
                ui.add_space(8.0);
                ui.label(RichText::new(&note).size(12.0).color(FAIL));
            }
        });

        if let Some(idx) = self.index_of(id) {
            self.items[idx].sel = sel;
            self.items[idx].gain = gain;
        }
        if do_stop {
            self.stop_audio();
        }
        if do_preview {
            self.stop_audio();
            self.request_preview(id);
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(120.0);
            let (r, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
            paint_logo(ui.painter(), r.shrink(6.0));
            ui.add_space(14.0);
            ui.label(RichText::new("把视频拖进来，或者点「添加文件」").size(15.0).color(TEXT));
            ui.add_space(6.0);
            ui.label(
                RichText::new("支持 MP4 / MOV / MKV / AVI 等视频，也可以直接放 MP3、M4A、WAV")
                    .size(12.0)
                    .color(MUTED),
            );
            ui.add_space(18.0);
            if ui.add(primary_small("＋  选择文件")).clicked() {
                self.pick_files();
            }
        });
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((msg, at)) = self.toast.clone() else { return };
        let age = at.elapsed();
        if age > Duration::from_millis(2600) {
            self.toast = None;
            return;
        }
        let alpha = if age > Duration::from_millis(2100) {
            let k = 1.0 - (age.as_secs_f32() - 2.1) / 0.5;
            k.clamp(0.0, 1.0)
        } else {
            1.0
        };
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -96.0])
            .interactable(false)
            .show(ctx, |ui| {
                let text = RichText::new(msg).size(13.0).color(Color32::from_rgba_unmultiplied(
                    0xFF,
                    0xFF,
                    0xFF,
                    (255.0 * alpha) as u8,
                ));
                egui::Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(0x22, 0x26, 0x24, (230.0 * alpha) as u8))
                    .rounding(Rounding::same(18.0))
                    .inner_margin(egui::Margin::symmetric(18.0, 10.0))
                    .show(ui, |ui| {
                        ui.label(text);
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(120));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.first_frame {
            self.first_frame = false;
            write_boot_log(self.boot.elapsed().as_secs_f64() * 1000.0);
        }

        // 拖拽文件
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }

        self.drain(ctx);

        self.top_bar(ctx);
        self.bottom_bar(ctx);
        egui::SidePanel::left("files")
            .resizable(false)
            .exact_width(396.0)
            .frame(
                egui::Frame::none()
                    .fill(PAGE)
                    .inner_margin(egui::Margin::symmetric(14.0, 4.0)),
            )
            .show(ctx, |ui| self.file_list(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(PAGE)
                    .inner_margin(egui::Margin::symmetric(18.0, 4.0)),
            )
            .show(ctx, |ui| self.editor(ui));

        self.draw_toast(ctx);

        if self.playing {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        let busy = !self.ff_ready
            || self.items.iter().any(|i| matches!(i.state, State::Probing))
            || self.converting
            || self.preview_pending;
        if busy {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

// ---------- 辅助 ----------

/// 后台线程发消息给界面, 同时唤醒重绘 (否则窗口静止时不会刷新)
fn send(tx: &Sender<Msg>, ctx: &egui::Context, msg: Msg) {
    let _ = tx.send(msg);
    ctx.request_repaint();
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for path in [
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/Dengb.ttf",
        "C:/Windows/Fonts/msyh.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk".to_owned(), egui::FontData::from_owned(bytes));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push("cjk".to_owned());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::light();
    v.panel_fill = PAGE;
    v.window_fill = CARD;
    v.extreme_bg_color = CARD;
    v.faint_bg_color = Color32::from_rgb(0xF7, 0xF9, 0xF8);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x31, 0xC2, 0x7C, 80);
    v.selection.stroke = Stroke::new(1.0_f32, GREEN_DEEP);
    v.hyperlink_color = GREEN_DEEP;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0xEF, 0xF2, 0xF1);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0xEF, 0xF2, 0xF1);
    v.widgets.inactive.rounding = Rounding::same(7.0);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0xE3, 0xEC, 0xE7);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xE3, 0xEC, 0xE7);
    v.widgets.hovered.rounding = Rounding::same(7.0);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(0xD6, 0xE7, 0xDD);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0xD6, 0xE7, 0xDD);
    v.widgets.active.rounding = Rounding::same(7.0);
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.slider_width = 132.0;
    ctx.set_style(style);
}

fn ghost_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).size(12.5).color(TEXT))
        .fill(Color32::from_rgb(0xF1, 0xF4, 0xF2))
        .rounding(Rounding::same(8.0))
        .min_size(Vec2::new(0.0, 32.0))
}

fn primary_small(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).size(13.0).strong().color(Color32::WHITE))
        .fill(GREEN)
        .rounding(Rounding::same(18.0))
        .min_size(Vec2::new(112.0, 34.0))
}

/// 自绘音量条: 点击区固定, 中间是 0dB, 左右绿色填充, 右侧跟数值
fn draw_gain_slider(ui: &mut egui::Ui, gain: &mut f32) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(300.0, 24.0), Sense::click_and_drag());
    let bar = Rect::from_min_max(rect.min, egui::pos2(rect.left() + 232.0, rect.bottom()));
    let p = ui.painter();
    let cy = rect.center().y;
    let track = Rect::from_min_max(
        egui::pos2(bar.left() + 8.0, cy - 2.0),
        egui::pos2(bar.right() - 8.0, cy + 2.0),
    );
    p.rect_filled(track, Rounding::same(2.0), Color32::from_rgb(0xE7, 0xEC, 0xE9));

    let t = ((*gain + 20.0) / 40.0).clamp(0.0, 1.0);
    let x = track.left() + track.width() * t;
    let zero = track.center().x;
    let (a, b) = if x >= zero { (zero, x) } else { (x, zero) };
    if b - a > 0.5 {
        p.rect_filled(
            Rect::from_min_max(egui::pos2(a, track.top()), egui::pos2(b, track.bottom())),
            Rounding::same(2.0),
            GREEN,
        );
    }

    let hot = resp.hovered() || resp.dragged();
    p.circle_filled(egui::pos2(x, cy), 7.5, Color32::WHITE);
    p.circle_stroke(egui::pos2(x, cy), 7.5, Stroke::new(2.0_f32, GREEN));
    if hot && resp.hover_pos().map(|q| q.x <= bar.right()).unwrap_or(false) {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }

    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if pos.x <= bar.right() + 2.0 {
                let nt = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
                let raw = nt * 40.0 - 20.0;
                *gain = (raw * 2.0).round() / 2.0;
            }
        }
    }

    let txt = if gain.abs() < 0.05 {
        "0.0 dB".to_string()
    } else {
        format!("{gain:+.1} dB")
    };
    p.text(
        egui::pos2(bar.right() + 10.0, cy),
        Align2::LEFT_CENTER,
        txt,
        FontId::proportional(12.5),
        if gain.abs() < 0.05 { MUTED } else { GREEN_DEEP },
    );
}

fn nudge_btn(ui: &mut egui::Ui, label: &str, tip: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.0).color(TEXT))
            .fill(Color32::from_rgb(0xF1, 0xF4, 0xF2))
            .rounding(Rounding::same(5.0))
            .min_size(Vec2::new(54.0, 23.0)),
    )
    .on_hover_text(tip)
    .clicked()
}

/// 先对齐到 0.1 秒网格再加减, 保证得到 2.1 / 2.2 这种整数刻度
fn step_sec(v: f64, delta: f64) -> f64 {
    ((v * 10.0).round() + delta * 10.0).round() / 10.0
}

/// 解析 ffmpeg 输出的 16bit PCM WAV, 返回 (采样率, 声道数, 样本)
fn parse_wav_pcm(data: &[u8]) -> Result<(u32, u16, Vec<i16>), String> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("试听数据不是有效的 WAV".to_string());
    }
    let mut pos = 12;
    let mut ch = 2u16;
    let mut sr = 44100u32;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= data.len() {
            let fmt = u16::from_le_bytes([data[body], data[body + 1]]);
            ch = u16::from_le_bytes([data[body + 2], data[body + 3]]).max(1);
            sr = u32::from_le_bytes([
                data[body + 4],
                data[body + 5],
                data[body + 6],
                data[body + 7],
            ])
            .max(8000);
            let bits = u16::from_le_bytes([data[body + 14], data[body + 15]]);
            if fmt != 1 && fmt != 0xFFFE {
                return Err(format!("试听数据编码格式不支持 (fmt={fmt})"));
            }
            if bits != 16 {
                return Err(format!("试听数据位深不支持 ({bits} bit)"));
            }
        } else if id == b"data" {
            let end = (body + size).min(data.len());
            let raw = &data[body..end];
            let samples: Vec<i16> = raw
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Ok((sr, ch, samples));
        }
        pos = body + size + (size & 1);
    }
    Err("试听数据里找不到音频块".to_string())
}

fn paint_logo(p: &egui::Painter, rect: Rect) {    let s = rect.width();
    p.rect_filled(rect, Rounding::same(s * 0.26), GREEN);
    let bars = [(0.315, 0.150), (0.5, 0.265), (0.685, 0.205)];
    for (cx, bh) in bars {
        let c = egui::pos2(rect.left() + s * cx, rect.center().y);
        let half = Vec2::new(s * 0.048, s * bh);
        p.rect_filled(
            Rect::from_center_size(c, half * 2.0),
            Rounding::same(s * 0.05),
            Color32::WHITE,
        );
    }
}

fn truncate_text(p: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
    if max_w <= 12.0 {
        return String::new();
    }
    let g = p.layout_no_wrap(text.to_string(), font.clone(), Color32::BLACK);
    if g.size().x <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let per = (g.size().x / chars.len() as f32).max(1.0);
    let keep = ((max_w / per) as usize).saturating_sub(1).max(1);
    let mut s: String = chars.iter().take(keep).collect();
    s.push('…');
    s
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor() as i64;
    let s = t - m as f64 * 60.0;
    format!("{m:02}:{s:05.2}")
}

fn human_size(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        format!("{kb:.0} KB")
    } else {
        format!("{:.1} MB", kb / 1024.0)
    }
}

fn default_out_dir() -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:/".to_string());
    let p = PathBuf::from(home).join("Music").join("MP4转音频");
    p.to_string_lossy().to_string()
}

fn open_in_explorer(path: &std::path::Path) {
    #[allow(unused_imports)]
    use std::process::Command;
    let _ = Command::new("explorer").arg(path).spawn();
}

fn write_boot_log(ms: f64) {
    let dir = engine::cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("boot_rust.log"), format!("first_frame_ms={ms:.0}\n"));
}

#[cfg(windows)]
fn activate_existing() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let mut titles: Vec<&str> = vec![WINDOW_TITLE];
    titles.extend(LEGACY_TITLES.iter());
    unsafe {
        for t in titles {
            let wide: Vec<u16> = t.encode_utf16().chain(std::iter::once(0)).collect();
            let h = FindWindowW(std::ptr::null(), wide.as_ptr());
            if !h.is_null() {
                ShowWindow(h, SW_RESTORE);
                SetForegroundWindow(h);
                return;
            }
        }
    }
}

#[cfg(not(windows))]
fn activate_existing() {}

/// 无界面音频自检: 生成试听片段 → 解析 PCM → 真正播放, 验证试听链路
fn run_audiotest(src: PathBuf, out_dir: PathBuf) {
    use std::time::Instant as T;
    let mut lines: Vec<String> = Vec::new();
    let _ = std::fs::create_dir_all(&out_dir);

    let ff = match engine::ensure_ffmpeg() {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::write(out_dir.join("audiotest.txt"), format!("ffmpeg 失败: {e}"));
            return;
        }
    };

    let t0 = T::now();
    let wav = match engine::preview_wav(&ff, &src, 1.0, 2.0, -3.0) {
        Ok(w) => w,
        Err(e) => {
            let _ = std::fs::write(out_dir.join("audiotest.txt"), format!("试听片段生成失败: {e}"));
            return;
        }
    };
    lines.push(format!(
        "preview_wav = {} bytes / {}ms",
        wav.len(),
        t0.elapsed().as_millis()
    ));

    match parse_wav_pcm(&wav) {
        Ok((sr, ch, samples)) => {
            let peak = samples.iter().map(|s| s.abs()).max().unwrap_or(0);
            lines.push(format!(
                "parse_wav_pcm = {} Hz / {} ch / {} 样本 / 峰值 {} / {:.2}s",
                sr,
                ch,
                samples.len(),
                peak,
                samples.len() as f64 / (sr as f64 * ch as f64)
            ));

            match OutputStream::try_default() {
                Ok((stream, handle)) => {
                    lines.push("OutputStream = ok".to_string());
                    match Sink::try_new(&handle) {
                        Ok(sink) => {
                            let secs = samples.len() as f64 / (sr as f64 * ch as f64);
                            let buf = rodio::buffer::SamplesBuffer::new(ch, sr, samples);
                            sink.append(buf.repeat_infinite());
                            std::thread::sleep(Duration::from_millis(
                                (secs.min(1.0) * 1000.0) as u64,
                            ));
                            lines.push(format!(
                                "播放状态 = playing:{} 剩余队列:{}",
                                !sink.is_paused() && !sink.empty(),
                                sink.len()
                            ));
                            sink.stop();
                        }
                        Err(e) => lines.push(format!("Sink 创建失败: {e}")),
                    }
                    std::thread::sleep(Duration::from_millis(150));
                    drop(stream);
                }
                Err(e) => lines.push(format!("没有可用输出设备: {e}")),
            }
        }
        Err(e) => lines.push(format!("解析 WAV 失败: {e}")),
    }

    let _ = std::fs::write(out_dir.join("audiotest.txt"), lines.join("\n"));
}

/// 无界面自检: 探测 → 波形 → 两种格式各转一次, 结果写文件
fn run_selftest(src: PathBuf, out_dir: PathBuf) {
    let mut lines: Vec<String> = Vec::new();
    let ff = match engine::ensure_ffmpeg() {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::write(out_dir.join("selftest.txt"), format!("ffmpeg 失败: {e}"));
            return;
        }
    };
    lines.push(format!("ffmpeg = {}", ff.display()));
    let _ = std::fs::create_dir_all(&out_dir);

    match engine::probe(&ff, &src) {
        Ok(m) => lines.push(format!(
            "probe = dur {:.3}s / {} ch / {} Hz / video {}",
            m.duration, m.channels, m.sample_rate, m.has_video
        )),
        Err(e) => lines.push(format!("probe 失败: {e}")),
    }

    let t0 = Instant::now();
    match engine::peaks(&ff, &src, 1500) {
        Ok(pk) => {
            let max = pk.iter().cloned().fold(0f32, f32::max);
            lines.push(format!(
                "peaks = {} 点 / 最大 {:.3} / 耗时 {}ms",
                pk.len(),
                max,
                t0.elapsed().as_millis()
            ));
        }
        Err(e) => lines.push(format!("peaks 失败: {e}")),
    }

    let t1 = Instant::now();
    match engine::preview_wav(&ff, &src, 1.0, 2.0, -3.0) {
        Ok(w) => lines.push(format!(
            "preview = {} bytes / {}ms",
            w.len(),
            t1.elapsed().as_millis()
        )),
        Err(e) => lines.push(format!("preview 失败: {e}")),
    }

    let meta = engine::probe(&ff, &src).unwrap_or_default();
    for fmt in [Fmt::Wma, Fmt::Mp3] {
        let dst = engine::unique_path(&out_dir, "selftest", fmt.ext());
        let job = ConvertJob {
            src: src.clone(),
            dst: dst.clone(),
            start: 1.0,
            dur: ((meta.duration - 1.0).max(0.2)).min(4.0),
            gain: -3.0,
            fmt,
            bitrate: 192,
            channels: meta.channels,
            sample_rate: meta.sample_rate,
            title: "自检样本".to_string(),
        };
        let mut last = 0f32;
        let t2 = Instant::now();
        match engine::convert(&ff, &job, |p| last = p) {
            Ok(()) => {
                let size = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
                lines.push(format!(
                    "{} = {} bytes / 进度到 {:.2} / {}ms -> {}",
                    fmt.label(),
                    size,
                    last,
                    t2.elapsed().as_millis(),
                    dst.display()
                ));
            }
            Err(e) => lines.push(format!("{} 失败: {e}", fmt.label())),
        }
    }

    lines.push(format!("总耗时 {}ms", t0.elapsed().as_millis()));
    let _ = std::fs::write(out_dir.join("selftest.txt"), lines.join("\n"));
}
