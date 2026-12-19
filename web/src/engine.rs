//! 音频转换引擎（浏览器版复用同一套逻辑）:
//! 负责定位 / 释放内嵌的 zstd 压缩 ffmpeg, 探测媒体信息, 生成波形,
//! 生成试听片段, 以及真正执行 WMA / MP3 编码。

use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// 尾部结构 (最后 24 字节): [8 字节 zstd 压缩长度][8 字节解压后长度][8 字节标识 MP4AW001]
pub const MAGIC: &[u8; 8] = b"MP4AW001";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fmt {
    Wma,
    Mp3,
}

impl Fmt {
    pub fn ext(self) -> &'static str {
        match self {
            Fmt::Wma => "wma",
            Fmt::Mp3 => "mp3",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Fmt::Wma => "WMA",
            Fmt::Mp3 => "MP3",
        }
    }
    pub fn from_str(s: &str) -> Fmt {
        match s.to_ascii_lowercase().as_str() {
            "mp3" => Fmt::Mp3,
            _ => Fmt::Wma,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Meta {
    pub duration: f64,
    pub channels: u32,
    pub sample_rate: u32,
    pub has_video: bool,
}

fn cmd(program: &Path) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("MP4toAudio")
}

/// 从自身 exe 尾部读出内嵌压缩 ffmpeg 的 (偏移, 压缩长度, 原始长度)
pub fn embedded_info(exe: &Path) -> Option<(u64, u64, u64)> {
    let mut f = File::open(exe).ok()?;
    let total = f.metadata().ok()?.len();
    if total < 24 {
        return None;
    }
    let mut tail = [0u8; 24];
    f.seek(SeekFrom::Start(total - 24)).ok()?;
    f.read_exact(&mut tail).ok()?;
    if &tail[16..24] != MAGIC {
        return None;
    }
    let clen = u64::from_le_bytes(tail[0..8].try_into().ok()?);
    let olen = u64::from_le_bytes(tail[8..16].try_into().ok()?);
    if clen == 0 || olen == 0 || total < 24 + clen {
        return None;
    }
    Some((total - 24 - clen, clen, olen))
}

/// 找到可用的 ffmpeg: 同目录 > 已缓存 > 内嵌解压 > 开发目录 > PATH
pub fn ensure_ffmpeg() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("取程序路径失败: {e}"))?;
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();

    let side = dir.join("ffmpeg.exe");
    if side.is_file() {
        return Ok(side);
    }

    if let Some((off, clen, olen)) = embedded_info(&exe) {
        let cache = cache_dir().join("ffmpeg.exe");
        if fs::metadata(&cache).map(|m| m.len() == olen).unwrap_or(false) {
            return Ok(cache);
        }
        if let Some(parent) = cache.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("建缓存目录失败: {e}"))?;
        }
        let mut src = File::open(&exe).map_err(|e| format!("读取自身失败: {e}"))?;
        src.seek(SeekFrom::Start(off))
            .map_err(|e| format!("定位内嵌数据失败: {e}"))?;
        let limited = src.take(clen);
        let mut dec = ruzstd::StreamingDecoder::new(limited)
            .map_err(|e| format!("初始化解压失败: {e}"))?;
        let tmp = cache.with_extension("tmp");
        {
            let mut out = BufWriter::new(File::create(&tmp).map_err(|e| format!("写入失败: {e}"))?);
            std::io::copy(&mut dec, &mut out).map_err(|e| format!("解压写入失败: {e}"))?;
            out.flush().ok();
        }
        let _ = fs::remove_file(&cache);
        fs::rename(&tmp, &cache).map_err(|e| format!("落盘失败: {e}"))?;
        return Ok(cache);
    }

    // 开发期: 源码目录旁边的 bin/ffmpeg.exe
    for rel in ["../bin/ffmpeg.exe", "bin/ffmpeg.exe", "../../bin/ffmpeg.exe"] {
        let p = dir.join(rel);
        if p.is_file() {
            return Ok(p);
        }
    }
    Ok(PathBuf::from("ffmpeg.exe"))
}

fn parse_hms(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let sec: f64 = parts[2].replace(',', ".").parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// 读音频流的采样率与声道数
fn parse_audio_line(line: &str) -> (u32, u32) {
    let mut sr = 0u32;
    let mut ch = 0u32;
    if let Some(idx) = line.find(" Hz") {
        let head = &line[..idx];
        let digits: String = head
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        sr = digits.parse().unwrap_or(0);
    }
    let lower = line.to_ascii_lowercase();
    for (kw, n) in [
        ("7.1", 8u32),
        ("5.1", 6),
        (") 5.1", 6),
        ("stereo", 2),
        ("mono", 1),
        ("quad", 4),
    ] {
        if lower.contains(kw) {
            ch = n;
            break;
        }
    }
    if ch == 0 {
        if let Some(idx) = lower.find(" channels") {
            let head = &lower[..idx];
            let digits: String = head
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            ch = digits.parse().unwrap_or(0);
        }
    }
    (sr, ch)
}

pub fn probe(ff: &Path, src: &Path) -> Result<Meta, String> {
    let out = cmd(ff)
        .args(["-hide_banner", "-i"])
        .arg(src)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("调用 ffmpeg 失败: {e}"))?;
    let text = String::from_utf8_lossy(&out.stderr).to_string();

    let mut meta = Meta::default();
    let mut has_audio = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("Duration:") {
            let rest = l.trim_start_matches("Duration:").trim();
            let t = rest.split(',').next().unwrap_or("").trim();
            meta.duration = parse_hms(t).unwrap_or(0.0);
        } else if l.contains("Audio:") {
            has_audio = true;
            let (sr, ch) = parse_audio_line(l);
            if sr > 0 {
                meta.sample_rate = sr;
            }
            if ch > 0 {
                meta.channels = ch;
            }
        } else if l.contains("Video:") {
            meta.has_video = true;
        }
    }
    if !has_audio {
        return Err("这个文件里没有音频轨".to_string());
    }
    if meta.duration <= 0.0 {
        return Err("读不出时长, 文件可能损坏".to_string());
    }
    Ok(meta)
}

/// 解码成低采样率单声道 PCM 后归并成 N 个峰值, 用来画波形
pub fn peaks(ff: &Path, src: &Path, buckets: usize) -> Result<Vec<f32>, String> {
    let mut child = cmd(ff)
        .args(["-v", "error", "-i"])
        .arg(src)
        .args([
            "-vn", "-map", "0:a:0", "-ac", "1", "-ar", "4000", "-f", "s16le", "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("调用 ffmpeg 失败: {e}"))?;

    let mut data = Vec::new();
    if let Some(mut so) = child.stdout.take() {
        so.read_to_end(&mut data).map_err(|e| e.to_string())?;
    }
    let _ = child.wait();

    let samples = data.len() / 2;
    if samples == 0 {
        return Ok(Vec::new());
    }
    let n = buckets.max(32);
    let mut out = vec![0f32; n];
    for (i, slot) in out.iter_mut().enumerate() {
        let a = i * samples / n;
        let b = ((i + 1) * samples / n).max(a + 1).min(samples);
        let mut peak = 0f32;
        for k in a..b {
            let v = i16::from_le_bytes([data[k * 2], data[k * 2 + 1]]) as f32 / 32768.0;
            let a = v.abs();
            if a > peak {
                peak = a;
            }
        }
        *slot = peak;
    }
    let max = out.iter().cloned().fold(0f32, f32::max);
    if max > 0.001 && max < 0.7 {
        let k = 0.85 / max;
        for v in out.iter_mut() {
            *v = (*v * k).min(1.0);
        }
    }
    Ok(out)
}

/// 生成试听用的 WAV 字节流 (已应用剪切与增益)
pub fn preview_wav(ff: &Path, src: &Path, start: f64, dur: f64, gain: f32) -> Result<Vec<u8>, String> {
    let mut c = cmd(ff);
    c.args(["-v", "error", "-nostdin"]);
    if start > 0.005 {
        c.args(["-ss", &format!("{start:.3}")]);
    }
    c.arg("-i").arg(src);
    c.args(["-t", &format!("{dur:.3}")]);
    c.args(["-vn", "-map", "0:a:0", "-ac", "2", "-ar", "44100"]);
    if gain.abs() > 0.01 {
        c.args(["-af", &format!("volume={gain:.2}dB")]);
    }
    c.args(["-f", "wav", "-"]);
    let out = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("调用 ffmpeg 失败: {e}"))?;
    if out.stdout.len() < 1000 {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if msg.is_empty() {
            "试听生成失败".to_string()
        } else {
            msg.lines().last().unwrap_or("试听生成失败").to_string()
        });
    }
    Ok(out.stdout)
}

pub struct ConvertJob {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub start: f64,
    pub dur: f64,
    pub gain: f32,
    pub fmt: Fmt,
    pub bitrate: u32,
    pub channels: u32,
    pub sample_rate: u32,
    pub title: String,
}

pub fn build_args(job: &ConvertJob) -> Vec<String> {
    let mut a: Vec<String> = ["-y", "-v", "error", "-nostdin", "-stats_period", "0.2"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if job.start > 0.005 {
        a.push("-ss".into());
        a.push(format!("{:.3}", job.start));
    }
    a.push("-i".into());
    a.push(job.src.to_string_lossy().to_string());
    a.push("-t".into());
    a.push(format!("{:.3}", job.dur));
    a.extend(
        ["-vn", "-map", "0:a:0"]
            .iter()
            .map(|s| s.to_string()),
    );
    match job.fmt {
        Fmt::Wma => {
            a.extend(["-c:a", "wmav2", "-b:a"].iter().map(|s| s.to_string()));
            a.push(format!("{}k", job.bitrate));
            a.extend(["-f", "asf"].iter().map(|s| s.to_string()));
        }
        Fmt::Mp3 => {
            a.extend(["-c:a", "libmp3lame", "-b:a"].iter().map(|s| s.to_string()));
            a.push(format!("{}k", job.bitrate));
            a.extend(
                ["-id3v2_version", "3", "-metadata"]
                    .iter()
                    .map(|s| s.to_string()),
            );
            a.push(format!("title={}", job.title));
            a.extend(["-f", "mp3"].iter().map(|s| s.to_string()));
        }
    }
    // 保持源声道(避免单声道上混白掉 3dB), 超过双声道才降混
    if job.channels > 2 {
        a.push("-ac".into());
        a.push("2".into());
    }
    // 采样率跟随源; 超过 48k 或未知则收到 48k / 44.1k
    if job.sample_rate > 48000 || job.sample_rate == 0 {
        a.push("-ar".into());
        a.push(if job.sample_rate > 48000 { "48000" } else { "44100" }.into());
    }
    if job.gain.abs() > 0.01 {
        a.push("-af".into());
        a.push(format!("volume={:.2}dB", job.gain));
    }
    a.push("-progress".into());
    a.push("pipe:1".into());
    a.push(job.dst.to_string_lossy().to_string());
    a
}

/// 执行一次转换, 进度通过回调汇报 (0.0~1.0)
pub fn convert<F: FnMut(f32)>(ff: &Path, job: &ConvertJob, mut on_progress: F) -> Result<(), String> {
    let args = build_args(job);
    let mut child = cmd(ff)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 ffmpeg 失败: {e}"))?;

    // stderr 必须持续读走, 否则管道写满会卡死编码
    let mut err_pipe = child.stderr.take().unwrap();
    let err_thread = thread::spawn(move || {
        let mut s = String::new();
        let _ = err_pipe.read_to_string(&mut s);
        s
    });

    if let Some(so) = child.stdout.take() {
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(so);
        let total = job.dur.max(0.01);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(v) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = v.trim().parse::<f64>() {
                    let p = (us / 1_000_000.0 / total).clamp(0.0, 1.0) as f32;
                    on_progress(p);
                }
            }
        }
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err_thread.join().unwrap_or_default();
    if !status.success() {
        let msg = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("转换失败")
            .trim()
            .to_string();
        return Err(msg);
    }
    let size = fs::metadata(&job.dst).map(|m| m.len()).unwrap_or(0);
    if size < 512 {
        return Err("输出文件异常(过小)".to_string());
    }
    Ok(())
}

pub fn sanitize(name: &str) -> String {
    let bad = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    let mut s: String = name
        .chars()
        .map(|c| if bad.contains(&c) || c.is_control() { '_' } else { c })
        .collect();
    s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        s = "audio".into();
    }
    s
}

/// 同名文件不覆盖, 自动加 " (2)"
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let base = sanitize(stem);
    let mut p = dir.join(format!("{base}.{ext}"));
    let mut i = 2;
    while p.exists() {
        p = dir.join(format!("{base} ({i}).{ext}"));
        i += 1;
        if i > 999 {
            break;
        }
    }
    p
}

/// 文件主名(去扩展名)
pub fn file_stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string())
}
