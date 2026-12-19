//! MP4 转音频转换 · 浏览器操作版
//! 一个极小的本地 HTTP 服务: 托管网页 UI (内嵌) + 调 ffmpeg 做探测 / 波形 / 试听 / 编码。
//! 单文件 exe, 尾部内嵌 zstd 压缩的 ffmpeg, 首次运行解压到缓存后复用。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod engine;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, Server};

const DEFAULT_PORT: u16 = 49765;
const UI_HTML: &str = include_str!("../ui/index.html");
const APP_ICON: &[u8] = include_bytes!("../icons/app.ico");

struct Item {
    id: u64,
    name: String,
    src: PathBuf,
    tmp: bool,
    meta: engine::Meta,
    peaks: Vec<f32>,
    err: Option<String>,
}

struct Task {
    id: u64,
    state: &'static str, // queued / running / done / failed
    progress: f32,
    out: Option<String>,
    msg: Option<String>,
}

struct Job {
    seq: u64,
    active: bool,
    total: usize,
    done: usize,
    tasks: Vec<Task>,
}

struct Inner {
    next_id: u64,
    items: Vec<Item>,
    job: Job,
}

type Shared = Arc<Mutex<Inner>>;

fn item_json(it: &Item) -> Value {
    let peaks: Vec<f64> = it
        .peaks
        .iter()
        .map(|v| ((*v as f64) * 1000.0).round() / 1000.0)
        .collect();
    json!({
        "id": it.id,
        "name": it.name,
        "meta": {
            "duration": it.meta.duration,
            "channels": it.meta.channels,
            "sample_rate": it.meta.sample_rate,
            "has_video": it.meta.has_video,
        },
        "peaks": peaks,
        "err": it.err,
    })
}

// ---------- HTTP 小工具 ----------

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        if b[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == key {
                return Some(pct_decode(v));
            }
        }
    }
    None
}

fn json_resp(rq: Request, status: u32, body: String) {
    let mut resp = Response::from_string(body).with_status_code(status);
    for (k, v) in [
        ("Content-Type", "application/json; charset=utf-8"),
        ("Cache-Control", "no-store"),
    ] {
        resp = resp.with_header(Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap());
    }
    let _ = rq.respond(resp);
}

fn ok_json(rq: Request, v: Value) {
    json_resp(rq, 200, v.to_string());
}

fn err_json(rq: Request, code: u32, msg: &str) {
    json_resp(rq, code, json!({ "error": msg }).to_string());
}

fn read_body(rq: &mut Request) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = rq.as_reader().read_to_end(&mut buf);
    buf
}

fn read_json(rq: &mut Request) -> Value {
    let buf = read_body(rq);
    serde_json::from_slice(&buf).unwrap_or(Value::Null)
}

fn boot_log(line: &str) {
    if std::env::var_os("MP4WEB_DEBUG").is_none() {
        return;
    }
    let dir = engine::cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("web.log"))
    {
        use std::io::Write as _;
        let _ = writeln!(f, "{line}");
    }
}

// ---------- 业务 ----------

fn add_path(shared: &Shared, ff: &Path, path: PathBuf, tmp: bool, display: Option<String>) -> Value {
    let name = display.unwrap_or_else(|| {
        path.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "audio".into())
    });
    let mut meta = engine::Meta::default();
    let mut peaks = Vec::new();
    let mut err = None;
    match engine::probe(ff, &path) {
        Ok(m) => {
            peaks = engine::peaks(ff, &path, 1500).unwrap_or_default();
            meta = m;
        }
        Err(e) => err = Some(e),
    }
    let mut inner = shared.lock().unwrap();
    inner.next_id += 1;
    let id = inner.next_id;
    let it = Item {
        id,
        name,
        src: path,
        tmp,
        meta,
        peaks,
        err,
    };
    let j = item_json(&it);
    inner.items.push(it);
    j
}

fn find_item(shared: &Shared, id: u64) -> Option<(PathBuf, engine::Meta, String)> {
    let inner = shared.lock().unwrap();
    inner
        .items
        .iter()
        .find(|i| i.id == id)
        .map(|i| (i.src.clone(), i.meta.clone(), i.name.clone()))
}

fn handle(mut rq: Request, shared: Shared, ff: Arc<PathBuf>) {
    let url = rq.url().to_string();
    let (path, query) = match url.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (url.clone(), String::new()),
    };
    let method = rq.method().as_str().to_ascii_uppercase();

    match (method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            let mut resp = Response::from_string(UI_HTML).with_header(
                Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
            );
            resp = resp
                .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
            let _ = rq.respond(resp);
        }
        ("GET", "/favicon.ico") | ("GET", "/api/icon") => {
            let mut resp = Response::from_data(APP_ICON).with_header(
                Header::from_bytes("Content-Type", "image/x-icon").unwrap(),
            );
            resp = resp.with_header(
                Header::from_bytes("Cache-Control", "max-age=86400").unwrap(),
            );
            let _ = rq.respond(resp);
        }
        ("GET", "/api/ping") => ok_json(rq, json!({ "ok": true, "name": "mp4-to-audio-web" })),
        ("GET", "/api/items") => {
            let inner = shared.lock().unwrap();
            let arr: Vec<Value> = inner.items.iter().map(item_json).collect();
            ok_json(rq, json!({ "items": arr }));
        }
        ("GET", "/api/defaults") => {
            let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
            let out_dir = Path::new(&profile).join("Music").join("MP4转音频");
            ok_json(
                rq,
                json!({
                    "out_dir": out_dir.to_string_lossy(),
                    "fmt": "wma",
                    "bitrate": 192,
                }),
            );
        }
        ("GET", "/api/progress") => {
            let inner = shared.lock().unwrap();
            ok_json(
                rq,
                json!({
                    "seq": inner.job.seq,
                    "active": inner.job.active,
                    "total": inner.job.total,
                    "done": inner.job.done,
                    "tasks": inner.job.tasks.iter().map(|t| json!({
                        "id": t.id, "state": t.state, "progress": t.progress,
                        "out": t.out, "msg": t.msg,
                    })).collect::<Vec<_>>(),
                }),
            );
        }
        ("POST", "/api/pick-files") => {
            let _ = read_body(&mut rq);
            let files = rfd::FileDialog::new()
                .set_title("选择视频或音频文件")
                .add_filter(
                    "视频 / 音频",
                    &[
                        "mp4", "mov", "mkv", "avi", "wmv", "flv", "webm", "m4v", "ts", "3gp",
                        "mp3", "m4a", "wav", "flac", "ogg", "aac", "wma",
                    ],
                )
                .add_filter("所有文件", &["*"])
                .pick_files()
                .unwrap_or_default();
            let mut arr = Vec::new();
            for f in files {
                arr.push(add_path(&shared, &ff, f, false, None));
            }
            ok_json(rq, json!({ "items": arr }));
        }
        ("POST", "/api/upload") => {
            let name = query_param(&query, "name").unwrap_or_else(|| "upload.bin".into());
            let bytes = read_body(&mut rq);
            let dir = engine::cache_dir().join("uploads");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return err_json(rq, 500, &format!("建缓存目录失败: {e}"));
            }
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            // 保留扩展名供 ffmpeg 识别容器
            let safe = engine::sanitize(&name);
            let tmp_path = dir.join(format!("u{ms}_{safe}"));
            if let Err(e) = std::fs::write(&tmp_path, &bytes) {
                return err_json(rq, 500, &format!("保存上传文件失败: {e}"));
            }
            let j = add_path(&shared, &ff, tmp_path, true, Some(name.clone()));
            ok_json(rq, j);
        }
        ("POST", "/api/remove") => {
            let v = read_json(&mut rq);
            let id = v["id"].as_u64().unwrap_or(0);
            let mut inner = shared.lock().unwrap();
            if let Some(pos) = inner.items.iter().position(|i| i.id == id) {
                let it = inner.items.remove(pos);
                if it.tmp {
                    let _ = std::fs::remove_file(&it.src);
                }
            }
            drop(inner);
            ok_json(rq, json!({ "ok": true }));
        }
        ("POST", "/api/clear") => {
            let _ = read_body(&mut rq);
            let mut inner = shared.lock().unwrap();
            for it in inner.items.drain(..) {
                if it.tmp {
                    let _ = std::fs::remove_file(&it.src);
                }
            }
            drop(inner);
            ok_json(rq, json!({ "ok": true }));
        }
        ("POST", "/api/preview") => {
            let v = read_json(&mut rq);
            let id = v["id"].as_u64().unwrap_or(0);
            let start = v["start"].as_f64().unwrap_or(0.0).max(0.0);
            let end = v["end"].as_f64().unwrap_or(0.0).max(0.0);
            let gain = v["gain"].as_f64().unwrap_or(0.0) as f32;
            let Some((src, _meta, _name)) = find_item(&shared, id) else {
                return err_json(rq, 404, "文件不在列表里");
            };
            let dur = (end - start).max(0.0);
            if dur < 0.05 {
                return err_json(rq, 400, "选区太短");
            }
            match engine::preview_wav(&ff, &src, start, dur, gain) {
                Ok(wav) => {
                    let mut resp = Response::from_data(wav).with_header(
                        Header::from_bytes("Content-Type", "audio/wav").unwrap(),
                    );
                    resp = resp
                        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
                    let _ = rq.respond(resp);
                }
                Err(e) => err_json(rq, 500, &format!("试听失败: {e}")),
            }
        }
        ("POST", "/api/pick-dir") => {
            let _ = read_body(&mut rq);
            let picked = rfd::FileDialog::new()
                .set_title("选择保存目录")
                .pick_folder();
            match picked {
                Some(p) => ok_json(rq, json!({ "path": p.to_string_lossy() })),
                None => ok_json(rq, json!({ "path": null })),
            }
        }
        ("POST", "/api/open-dir") => {
            let v = read_json(&mut rq);
            let dir = v["dir"].as_str().unwrap_or("").to_string();
            if dir.is_empty() {
                return err_json(rq, 400, "目录为空");
            }
            let _ = std::fs::create_dir_all(&dir);
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
            }
            ok_json(rq, json!({ "ok": true }));
        }
        ("POST", "/api/convert") => {
            let v = read_json(&mut rq);
            let out_dir = PathBuf::from(v["out_dir"].as_str().unwrap_or("").trim());
            if out_dir.as_os_str().is_empty() {
                return err_json(rq, 400, "请先选择保存目录");
            }
            let fmt = engine::Fmt::from_str(v["fmt"].as_str().unwrap_or("wma"));
            let bitrate = v["bitrate"].as_u64().unwrap_or(192).clamp(32, 512) as u32;
            let req_items: Vec<(u64, f64, f64, f32)> = v["items"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|it| {
                            (
                                it["id"].as_u64().unwrap_or(0),
                                it["start"].as_f64().unwrap_or(0.0),
                                it["end"].as_f64().unwrap_or(0.0),
                                it["gain"].as_f64().unwrap_or(0.0) as f32,
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            if req_items.is_empty() {
                return err_json(rq, 400, "请先勾选要转换的文件");
            }

            struct Plan {
                id: u64,
                job: engine::ConvertJob,
            }
            let mut plans: Vec<Plan> = Vec::new();
            {
                let inner = shared.lock().unwrap();
                for (id, start, end, gain) in &req_items {
                    let Some(it) = inner.items.iter().find(|i| i.id == *id) else {
                        continue;
                    };
                    if it.err.is_some() {
                        continue;
                    }
                    let dur = (end - start).max(0.05);
                    let stem = engine::file_stem(&it.name);
                    let dst = engine::unique_path(&out_dir, &stem, fmt.ext());
                    plans.push(Plan {
                        id: *id,
                        job: engine::ConvertJob {
                            src: it.src.clone(),
                            dst,
                            start: start.max(0.0),
                            dur,
                            gain: *gain,
                            fmt,
                            bitrate,
                            channels: it.meta.channels,
                            sample_rate: it.meta.sample_rate,
                            title: engine::sanitize(&stem),
                        },
                    });
                }
            }
            if plans.is_empty() {
                return err_json(rq, 400, "没有可转换的文件（都解析失败了？）");
            }
            if let Err(e) = std::fs::create_dir_all(&out_dir) {
                return err_json(rq, 500, &format!("建目录失败: {e}"));
            }
            let total = plans.len();
            {
                let mut inner = shared.lock().unwrap();
                inner.job.seq += 1;
                inner.job.active = true;
                inner.job.total = total;
                inner.job.done = 0;
                inner.job.tasks = plans
                    .iter()
                    .map(|p| Task {
                        id: p.id,
                        state: "queued",
                        progress: 0.0,
                        out: None,
                        msg: None,
                    })
                    .collect();
            }
            let shared2 = shared.clone();
            let ff2 = ff.clone();
            std::thread::spawn(move || {
                for (i, p) in plans.iter().enumerate() {
                    {
                        let mut inner = shared2.lock().unwrap();
                        if let Some(t) = inner.job.tasks.get_mut(i) {
                            t.state = "running";
                        }
                    }
                    let res = engine::convert(&ff2, &p.job, |pr| {
                        let mut inner = shared2.lock().unwrap();
                        if let Some(t) = inner.job.tasks.get_mut(i) {
                            t.progress = pr;
                        }
                    });
                    let mut inner = shared2.lock().unwrap();
                    if let Some(t) = inner.job.tasks.get_mut(i) {
                        match res {
                            Ok(()) => {
                                t.state = "done";
                                t.progress = 1.0;
                                t.out = Some(p.job.dst.to_string_lossy().to_string());
                            }
                            Err(e) => {
                                t.state = "failed";
                                t.msg = Some(e);
                            }
                        }
                    }
                    inner.job.done = i + 1;
                }
                let mut inner = shared2.lock().unwrap();
                inner.job.active = false;
            });
            ok_json(rq, json!({ "ok": true, "total": total }));
        }
        ("POST", "/api/quit") => {
            let _ = read_body(&mut rq);
            ok_json(rq, json!({ "ok": true }));
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(180));
                std::process::exit(0);
            });
        }
        _ => err_json(rq, 404, "not found"),
    }
}

fn open_browser(port: u16) {
    let url = format!("http://127.0.0.1:{port}/");
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(&url).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}

// ---------- 无界面自检 (发布前验证用) ----------

fn run_selftest(src: &Path, out_dir: &Path) {
    let t0 = Instant::now();
    let mut lines: Vec<String> = Vec::new();
    let _ = std::fs::create_dir_all(out_dir);
    let ff = match engine::ensure_ffmpeg() {
        Ok(p) => p,
        Err(e) => {
            lines.push(format!("ensure_ffmpeg 失败: {e}"));
            let _ = std::fs::write(out_dir.join("selftest.txt"), lines.join("\n"));
            return;
        }
    };
    lines.push(format!("ffmpeg = {}", ff.display()));

    let t = Instant::now();
    match engine::probe(&ff, src) {
        Ok(m) => lines.push(format!(
            "probe = dur {:.3}s / {} ch / {} Hz / video {} ({}ms)",
            m.duration,
            m.channels,
            m.sample_rate,
            m.has_video,
            t.elapsed().as_millis()
        )),
        Err(e) => lines.push(format!("probe 失败: {e}")),
    }
    let t = Instant::now();
    match engine::peaks(&ff, src, 1500) {
        Ok(p) => {
            let mx = p.iter().cloned().fold(0f32, f32::max);
            lines.push(format!(
                "peaks = {} 点 / 最大 {:.3} / {}ms",
                p.len(),
                mx,
                t.elapsed().as_millis()
            ));
        }
        Err(e) => lines.push(format!("peaks 失败: {e}")),
    }
    let t = Instant::now();
    match engine::preview_wav(&ff, src, 0.3, 2.0, 3.0) {
        Ok(w) => lines.push(format!(
            "preview = {} bytes / {}ms",
            w.len(),
            t.elapsed().as_millis()
        )),
        Err(e) => lines.push(format!("preview 失败: {e}")),
    }
    let meta = engine::probe(&ff, src).unwrap_or_default();
    let stem = engine::file_stem(
        &src.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
    );
    for fmt in [engine::Fmt::Wma, engine::Fmt::Mp3] {
        let t = Instant::now();
        let dst = engine::unique_path(out_dir, &format!("st_{stem}"), fmt.ext());
        let job = engine::ConvertJob {
            src: src.to_path_buf(),
            dst: dst.clone(),
            start: 0.3,
            dur: 2.0_f64.min(meta.duration),
            gain: 3.0,
            fmt,
            bitrate: 192,
            channels: meta.channels,
            sample_rate: meta.sample_rate,
            title: engine::sanitize(&stem),
        };
        let mut last = 0f32;
        match engine::convert(&ff, &job, |p| last = p) {
            Ok(()) => {
                let size = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
                lines.push(format!(
                    "{} = {} bytes / 进度到 {:.2} / {}ms -> {}",
                    fmt.label(),
                    size,
                    last,
                    t.elapsed().as_millis(),
                    dst.file_name().unwrap().to_string_lossy()
                ));
            }
            Err(e) => lines.push(format!("{} 失败: {e}", fmt.label())),
        }
    }
    lines.push(format!("总耗时 {}ms", t0.elapsed().as_millis()));
    let _ = std::fs::write(out_dir.join("selftest.txt"), lines.join("\n"));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--selftest") {
        let src = PathBuf::from(args.get(pos + 1).cloned().unwrap_or_default());
        let out = PathBuf::from(args.get(pos + 2).cloned().unwrap_or_default());
        run_selftest(&src, &out);
        return;
    }
    let no_browser = args.iter().any(|a| a == "--no-browser");
    let port: u16 = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PORT);

    let t0 = Instant::now();
    let ff = match engine::ensure_ffmpeg() {
        Ok(p) => Arc::new(p),
        Err(e) => {
            boot_log(&format!("ensure_ffmpeg 失败: {e}"));
            Arc::new(PathBuf::from("ffmpeg.exe"))
        }
    };
    boot_log(&format!(
        "ffmpeg = {} ({}ms)",
        ff.display(),
        t0.elapsed().as_millis()
    ));

    let shared: Shared = Arc::new(Mutex::new(Inner {
        next_id: 0,
        items: Vec::new(),
        job: Job {
            seq: 0,
            active: false,
            total: 0,
            done: 0,
            tasks: Vec::new(),
        },
    }));

    let server = match Server::http(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(_) => {
            // 端口已被占用: 视为已有一个实例在跑, 直接打开已有页面
            boot_log("端口被占用, 打开已有实例");
            if !no_browser {
                open_browser(port);
            }
            return;
        }
    };
    boot_log(&format!("listening on {port} ({}ms)", t0.elapsed().as_millis()));
    if !no_browser {
        open_browser(port);
    }
    for rq in server.incoming_requests() {
        let shared = shared.clone();
        let ff = ff.clone();
        std::thread::spawn(move || handle(rq, shared, ff));
    }
}
