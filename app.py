# -*- coding: utf-8 -*-
"""
MP4 -> 音频转换工具 (WMA / MP3)

功能:
  * 从 MP4 / MOV / MKV 等视频(或音频文件)中提取音轨, 转成 WMA (wmav2) 或 MP3 (libmp3lame)
  * 输出格式可选, 默认 WMA
  * 多文件列表, 批量转换
  * 任意区间剪切(波形拖拽 / 时间框输入)
  * 试听预览(实时应用增益, 听到即所得)
  * 音量增益 / 衰减 (-20dB ~ +20dB)
  * 自选输出目录

运行: python app.py  ->  打开独立窗口(WebView2); UI_MODE=browser 走浏览器
说明: HTTP 层用标准库 http.server 实现, 不依赖 Flask —— 启动快约 0.6 秒
"""
import array
import ctypes
import json
import os
import re
import shutil
import socket
import socketserver
import subprocess
import sys
import threading
import time
import uuid
import webbrowser
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote, unquote, urlparse

IS_FROZEN = bool(getattr(sys, "frozen", False))
_BOOT = time.perf_counter()


def _boot(msg):
    """启动计时打点（直接写文件, 无控制台模式也能留下记录）"""
    line = f"{1000 * (time.perf_counter() - _BOOT):7.0f}ms  {msg}\n"
    try:
        with open(DATA_DIR / "boot.log", "a", encoding="utf-8") as fh:
            fh.write(line)
    except Exception:
        pass
    try:
        print(line, end="", flush=True)
    except Exception:
        pass

# ---------------------------------------------------------------- 路径
if IS_FROZEN:
    RES_DIR = Path(getattr(sys, "_MEIPASS", Path(sys.executable).parent))
    DATA_DIR = Path(os.environ.get("LOCALAPPDATA") or Path.home()) / "Mp4ToWma"
else:
    RES_DIR = Path(__file__).resolve().parent
    DATA_DIR = RES_DIR

UPLOAD_DIR = DATA_DIR / "uploads"
OUTPUT_DIR = DATA_DIR / "outputs"
for _d in (UPLOAD_DIR, OUTPUT_DIR):
    _d.mkdir(parents=True, exist_ok=True)

DEFAULT_OUT = Path.home() / "Music" / "MP4转音频"

# 输出格式表: 编码器 / 容器 / 扩展名 / MIME
CODECS = {
    "wma": {"enc": "wmav2", "fmt": "asf", "ext": "wma", "mime": "audio/x-ms-wma"},
    "mp3": {"enc": "libmp3lame", "fmt": "mp3", "ext": "mp3", "mime": "audio/mpeg"},
}
DEFAULT_FMT = "wma"

# 源文件里这些后缀在导出前统一剥掉, 避免 a.mp4.mp3 / a.wma.mp3 这类名字
AUDIO_EXT = {
    "wma", "mp3", "mp4", "m4a", "m4v", "mov", "mkv", "avi", "wav", "flac",
    "aac", "ogg", "opus", "webm", "wmv", "flv", "ts", "amr", "3gp", "mpg",
}

WINDOW_TITLE = "MP4 转 WMA/MP3 音频转换"
VERSION = "1.1.0"
# 旧版本窗口标题, 升级后老进程还在时也能唤醒, 不会开出两个窗口
LEGACY_TITLES = ("MP4 转 WMA 音频转换",)
TEMPLATES = RES_DIR / "templates"
STATIC = RES_DIR / "static"


# ---------------------------------------------------------------- ffmpeg 定位
def find_ffmpeg():
    """优先级: 资源目录 bin/ffmpeg.exe > imageio-ffmpeg > 系统 PATH"""
    local = RES_DIR / "bin" / "ffmpeg.exe"
    if local.exists():
        return str(local)
    try:
        import imageio_ffmpeg
        p = imageio_ffmpeg.get_ffmpeg_exe()
        if p and Path(p).exists():
            return p
    except Exception:
        pass
    return shutil.which("ffmpeg") or "ffmpeg"


FFMPEG = find_ffmpeg()

PORT = 8765
MIN_CLIP = 0.05
MAX_UPLOAD_MB = 4096

TASKS = {}
MEDIA = {}
LOCK = threading.Lock()


# ---------------------------------------------------------------- 工具函数
def run_ff(args, timeout=None):
    try:
        p = subprocess.run(
            [FFMPEG, "-hide_banner"] + args,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
            creationflags=0x08000000 if os.name == "nt" else 0,  # CREATE_NO_WINDOW
        )
        return p.returncode, p.stdout, p.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return -9, b"", "处理超时"
    except Exception as e:  # noqa
        return -1, b"", str(e)


def probe(path):
    rc, _, err = run_ff(["-i", str(path)])
    duration = 0.0
    m = re.search(r"Duration:\s*(\d+):(\d\d):(\d\d(?:\.\d+)?)", err)
    if m:
        duration = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))

    tracks = []
    ch_map = {"mono": 1, "stereo": 2, "quad": 4, "5.1": 6, "5.1(side)": 6,
              "7.1": 8, "7.1(wide)": 8}
    for line in err.splitlines():
        if "Audio:" not in line:
            continue
        codec = re.search(r"Audio:\s*([A-Za-z0-9_\-]+)", line)
        hz = re.search(r"(\d+)\s*Hz", line)
        ch = re.search(r"Hz,\s*([0-9a-z\.\(\) ]+?)(?:,|$)", line)
        ch_txt = ch.group(1).strip() if ch else ""
        ch_num = ch_map.get(ch_txt)
        if ch_num is None:
            m2 = re.search(r"(\d+)\s*channels", ch_txt)
            ch_num = int(m2.group(1)) if m2 else (1 if ch_txt == "mono" else 0)
        tracks.append({
            "codec": codec.group(1) if codec else "unknown",
            "sample_rate": int(hz.group(1)) if hz else 0,
            "channels": ch_txt,
            "channels_num": ch_num,
        })
    return {"duration": round(duration, 3), "tracks": tracks}


def make_preview(src, dst):
    rc, _, err = run_ff([
        "-y", "-v", "error", "-i", str(src), "-vn", "-map", "0:a:0",
        "-c:a", "aac", "-b:a", "128k", "-ar", "44100", "-ac", "2", str(dst),
    ], timeout=3600)
    return rc == 0 and dst.exists() and dst.stat().st_size > 0, err


def extract_peaks(path, bins=1600):
    rc, raw, err = run_ff([
        "-v", "quiet", "-i", str(path), "-vn", "-ac", "1", "-ar", "8000",
        "-f", "s16le", "-",
    ], timeout=3600)
    if rc != 0 or not raw:
        return []
    usable = len(raw) // 2 * 2
    pcm = array.array("h")
    pcm.frombytes(raw[:usable])
    n = len(pcm)
    if n == 0:
        return []
    step = max(1, n // bins)
    peaks = []
    for i in range(0, n, step):
        seg = pcm[i:i + step]
        if not seg:
            break
        peaks.append(round(max(max(seg), -min(seg)) / 32768.0, 4))
    return peaks


def human_size(n):
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.1f} {unit}" if unit != "B" else f"{int(n)} B"
        n /= 1024.0
    return f"{n:.1f} GB"


def safe_name(name, fallback="audio"):
    name = re.sub(r'[\\/:*?"<>|\r\n\t]+', "_", (name or "").strip())
    name = name.strip(" .")
    return (name or fallback)[:120]


def unique_path(dirpath: Path, name: str) -> Path:
    p = dirpath / name
    if not p.exists():
        return p
    stem, suf = p.stem, p.suffix
    i = 1
    while True:
        q = dirpath / f"{stem} ({i}){suf}"
        if not q.exists():
            return q
        i += 1


def cleanup_old(hours=48):
    cutoff = time.time() - hours * 3600
    for root in (UPLOAD_DIR, OUTPUT_DIR):
        if not root.exists():
            continue
        for p in root.iterdir():
            try:
                if p.stat().st_mtime < cutoff:
                    shutil.rmtree(p) if p.is_dir() else p.unlink()
            except Exception:
                pass


def pick_folder(title="选择保存文件夹"):
    """调用 Windows 原生目录选择框 (不依赖 tkinter)"""
    class BROWSEINFO(ctypes.Structure):
        _fields_ = [("hwndOwner", wintypes.HWND),
                    ("pidlRoot", ctypes.c_void_p),
                    ("pszDisplayName", wintypes.LPWSTR),
                    ("lpszTitle", wintypes.LPCWSTR),
                    ("ulFlags", ctypes.c_uint),
                    ("lpfn", ctypes.c_void_p),
                    ("lParam", ctypes.c_void_p),
                    ("iImage", ctypes.c_int)]

    try:
        ole32 = ctypes.windll.ole32
        shell32 = ctypes.windll.shell32
        ole32.CoInitialize(None)
        buf = ctypes.create_unicode_buffer(520)
        bi = BROWSEINFO()
        bi.hwndOwner = None
        bi.pszDisplayName = ctypes.cast(buf, wintypes.LPWSTR)
        bi.lpszTitle = title
        # BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX
        bi.ulFlags = 0x0001 | 0x0040 | 0x0010
        pidl = shell32.SHBrowseForFolderW(ctypes.byref(bi))
        if not pidl:
            return None
        path_buf = ctypes.create_unicode_buffer(520)
        shell32.SHGetPathFromIDListW(pidl, path_buf)
        ole32.CoTaskMemFree(pidl)
        return path_buf.value or None
    except Exception:
        return None


def open_folder(path, select=None):
    try:
        if select:
            subprocess.Popen(["explorer", "/select,", str(select)],
                             creationflags=0x08000000 if os.name == "nt" else 0)
        else:
            Path(path).mkdir(parents=True, exist_ok=True)
            subprocess.Popen(["explorer", str(path)],
                             creationflags=0x08000000 if os.name == "nt" else 0)
        return True
    except Exception:
        return False


# ---------------------------------------------------------------- 转换
def do_convert(task_id, src, out, start, end, gain_db, bitrate, ch_num, sr, fmt=DEFAULT_FMT):
    spec = CODECS.get(fmt, CODECS[DEFAULT_FMT])
    clip = max(MIN_CLIP, end - start)
    args = ["-y", "-v", "error", "-nostats"]
    if start > 0.005:
        args += ["-ss", f"{start:.3f}"]
    args += ["-i", str(src), "-t", f"{clip:.3f}"]
    args += ["-vn", "-map", "0:a:0", "-c:a", spec["enc"], "-b:a", f"{bitrate}k"]

    # mono/stereo 原样保留(避免 ffmpeg 默认上混矩阵吃掉 3dB), >2 声道才降混
    if ch_num and ch_num > 2:
        args += ["-ac", "2"]
    if not sr or sr > 48000:
        args += ["-ar", "48000" if sr > 48000 else "44100"]
    if abs(gain_db) > 0.01:
        args += ["-af", f"volume={gain_db:.2f}dB"]
    if spec["ext"] == "mp3":
        # 写标准 ID3v2.3 tag, 车机/播放器上能显示正确的曲名
        args += ["-id3v2_version", "3", "-write_id3v1", "0",
                 "-metadata", f"title={out.stem}"]
    args += ["-progress", "pipe:1", "-f", spec["fmt"], str(out)]

    log_path = out.with_suffix(".log")
    try:
        with open(log_path, "w", encoding="utf-8") as logf:
            proc = subprocess.Popen(
                [FFMPEG] + args, stdout=subprocess.PIPE, stderr=logf,
                text=True, encoding="utf-8", errors="replace", bufsize=1,
                creationflags=0x08000000 if os.name == "nt" else 0,
            )
            total_us = clip * 1_000_000
            for line in proc.stdout or []:
                line = line.strip()
                if "=" not in line:
                    continue
                key, _, val = line.partition("=")
                if key == "out_time_us":
                    try:
                        TASKS[task_id]["progress"] = round(
                            min(99.0, max(0.0, int(val) / total_us * 100)), 1)
                    except (ValueError, ZeroDivisionError):
                        pass
                elif key == "progress" and val == "end":
                    break
            proc.wait()

        if proc.returncode != 0 or not out.exists() or out.stat().st_size == 0:
            msg = "转换失败"
            try:
                tail = log_path.read_text(encoding="utf-8", errors="replace").strip()
                if tail:
                    msg += ": " + tail.splitlines()[-1][:200]
            except Exception:
                pass
            TASKS[task_id].update({"status": "error", "message": msg})
            return

        TASKS[task_id].update({
            "status": "done", "progress": 100.0, "path": str(out),
            "filename": out.name, "size": out.stat().st_size,
            "size_text": human_size(out.stat().st_size),
            "clip": round(clip, 3),
        })
    except Exception as e:  # noqa
        TASKS[task_id].update({"status": "error", "message": f"处理异常: {e}"})
    finally:
        try:
            log_path.unlink(missing_ok=True)
        except Exception:
            pass


# ---------------------------------------------------------------- HTTP 层
def api_config():
    return {"default_out": str(DEFAULT_OUT), "port": PORT}


def api_convert(data):
    fid = data.get("id", "")
    if fid not in MEDIA:
        return {"error": "文件不存在, 请重新添加"}, 400

    meta = MEDIA[fid]
    dur = meta["duration"]
    try:
        start = float(data.get("start", 0))
        end = float(data.get("end", dur))
        gain = float(data.get("gain", 0))
        bitrate = int(data.get("bitrate", 192))
    except (TypeError, ValueError):
        return {"error": "参数不正确"}, 400

    fmt = str(data.get("fmt") or DEFAULT_FMT).strip().lower().lstrip(".")
    if fmt not in CODECS:
        fmt = DEFAULT_FMT
    spec = CODECS[fmt]

    start = max(0.0, min(start, dur))
    end = max(0.0, min(end, dur))
    if end - start < MIN_CLIP:
        return {"error": f"剪切区间太短, 至少 {MIN_CLIP} 秒"}, 400
    gain = max(-40.0, min(30.0, gain))
    bitrate = max(32, min(320, bitrate))

    out_dir = str(data.get("out_dir") or "").strip() or str(DEFAULT_OUT)
    try:
        out_path_dir = Path(out_dir).expanduser()
        out_path_dir.mkdir(parents=True, exist_ok=True)
    except Exception as e:  # noqa
        return {"error": f"保存目录不可用: {e}"}, 400
    if not os.access(out_path_dir, os.W_OK):
        return {"error": f"没有写入权限: {out_path_dir}"}, 400

    base = safe_name(data.get("name") or Path(meta["filename"]).stem, "audio")
    if "." in base:
        stem, _, ext = base.rpartition(".")
        if ext.lower() in AUDIO_EXT:
            base = stem
    base += "." + spec["ext"]

    task_id = uuid.uuid4().hex[:12]
    with LOCK:
        out_path = unique_path(out_path_dir, base)
        # 占位, 避免并发同名
        try:
            out_path.touch()
        except Exception:
            pass
        TASKS[task_id] = {
            "status": "running", "progress": 0.0, "fmt": fmt,
            "clip": round(end - start, 3), "filename": out_path.name,
            "path": str(out_path), "started": time.time(),
        }

    track = meta.get("track") or {}
    threading.Thread(
        target=do_convert,
        args=(task_id, UPLOAD_DIR / fid / meta["src_name"], out_path,
              start, end, gain, bitrate,
              track.get("channels_num", 0), track.get("sample_rate", 0), fmt),
        daemon=True,
    ).start()
    return {"task_id": task_id, "filename": out_path.name}, 200


def save_upload(handler):
    """从请求体流式写入文件, 返回 (meta, None) 或 (None, (err, code))"""
    name = unquote(handler.headers.get("X-File-Name") or "")
    if not name:
        return None, ({"error": "没有收到文件"}, 400)

    try:
        length = int(handler.headers.get("Content-Length") or 0)
    except ValueError:
        length = 0
    if length <= 0:
        return None, ({"error": "没有收到文件内容"}, 400)
    if length > MAX_UPLOAD_MB * 1024 * 1024:
        return None, ({"error": f"文件太大, 上限 {MAX_UPLOAD_MB} MB"}, 413)

    fid = uuid.uuid4().hex[:12]
    work = UPLOAD_DIR / fid
    work.mkdir(parents=True, exist_ok=True)

    suffix = Path(name).suffix.lower() or ".mp4"
    src = work / ("source" + suffix)
    remaining = length
    try:
        with open(src, "wb") as fh:
            while remaining > 0:
                chunk = handler.rfile.read(min(262144, remaining))
                if not chunk:
                    break
                fh.write(chunk)
                remaining -= len(chunk)
    except Exception:
        shutil.rmtree(work, ignore_errors=True)
        return None, ({"error": "接收文件失败"}, 500)

    if remaining > 0 or src.stat().st_size != length:
        shutil.rmtree(work, ignore_errors=True)
        return None, ({"error": "文件传输不完整, 请重试"}, 400)

    info = probe(src)
    if not info["tracks"]:
        shutil.rmtree(work, ignore_errors=True)
        return None, ({"error": f"「{name}」里没有音频轨道, 无法转换"}, 400)
    if info["duration"] <= 0:
        shutil.rmtree(work, ignore_errors=True)
        return None, ({"error": f"「{name}」读不出时长, 文件可能损坏或格式不支持"}, 400)

    preview = work / "preview.m4a"
    ok, err = make_preview(src, preview)
    if not ok:
        shutil.rmtree(work, ignore_errors=True)
        tail = (err.strip().splitlines() or ["未知错误"])[-1][:200]
        return None, ({"error": f"「{name}」音频解码失败: {tail}"}, 400)

    peaks = extract_peaks(preview)
    meta = {
        "id": fid, "filename": name, "size": length,
        "size_text": human_size(length),
        "duration": info["duration"], "track": info["tracks"][0],
        "peaks": peaks, "src_name": src.name,
    }
    with LOCK:
        MEDIA[fid] = meta
    return {k: meta[k] for k in
            ("id", "filename", "size", "size_text", "duration", "track", "peaks")}, None


class Handler(BaseHTTPRequestHandler):
    server_version = "Mp4ToWma"
    protocol_version = "HTTP/1.1"

    # ---- 基础工具
    def log_message(self, fmt, *args):
        pass

    def _json(self, obj, code=200):
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        try:
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def _body_json(self):
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = 0
        raw = self.rfile.read(n) if n > 0 else b""
        try:
            return json.loads(raw.decode("utf-8") or "{}")
        except Exception:
            return {}

    def _send_file(self, path, ctype, download=None):
        try:
            size = os.path.getsize(path)
        except OSError:
            return self._json({"error": "not found"}, 404)

        start, end, partial = 0, size - 1, False
        rng = self.headers.get("Range")
        if rng:
            m = re.match(r"bytes=(\d*)-(\d*)\s*$", rng.strip())
            if m:
                a, b = m.group(1), m.group(2)
                if a:
                    start = int(a)
                    if b:
                        end = min(int(b), size - 1)
                elif b:
                    start = max(0, size - int(b))
                if start > end or start >= size:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                partial = True

        length = end - start + 1
        self.send_response(206 if partial else 200)
        self.send_header("Content-Type", ctype)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(length))
        if partial:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        if download:
            ascii_fb = re.sub(r"[^\x20-\x7e]", "", download)
            ascii_fb = re.sub(r"[^\w\-.() ]", "", ascii_fb).strip()
            ext = Path(download).suffix
            # 全是中文名的文件, 去掉非 ASCII 后只剩扩展名, 兜底成 audio.xxx
            base = ascii_fb
            if ext and base.lower().endswith(ext.lower()):
                base = base[: -len(ext)]
            if not base.strip(" .()"):
                ascii_fb = "audio" + ext
            self.send_header(
                "Content-Disposition",
                f'attachment; filename="{ascii_fb}"; filename*=UTF-8\'\'{quote(download)}')
        self.end_headers()

        if self.command == "HEAD":
            return
        try:
            with open(path, "rb") as fh:
                fh.seek(start)
                remain = length
                while remain > 0:
                    buf = fh.read(min(131072, remain))
                    if not buf:
                        break
                    self.wfile.write(buf)
                    remain -= len(buf)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def _static(self, rel):
        target = (STATIC / rel).resolve()
        try:
            target.relative_to(STATIC.resolve())
        except ValueError:
            return self._json({"error": "forbidden"}, 403)
        if not target.is_file():
            return self._json({"error": "not found"}, 404)
        ext = target.suffix.lower()
        ctype = {
            ".js": "application/javascript; charset=utf-8",
            ".css": "text/css; charset=utf-8",
            ".png": "image/png",
            ".ico": "image/x-icon",
            ".svg": "image/svg+xml",
        }.get(ext, "application/octet-stream")
        self._send_file(target, ctype)

    # ---- GET
    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        path = urlparse(self.path).path
        try:
            if path in ("/", "/index.html"):
                index = TEMPLATES / "index.html"
                if not index.is_file():
                    return self._json({"error": "index.html 缺失"}, 500)
                data = index.read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-cache")
                self.end_headers()
                if self.command != "HEAD":
                    self.wfile.write(data)
                return

            if path == "/favicon.ico":
                icon = RES_DIR / "app.ico"
                if icon.is_file():
                    return self._send_file(icon, "image/x-icon")
                return self._json({"error": "not found"}, 404)

            if path.startswith("/static/"):
                return self._static(path[len("/static/"):])

            if path == "/api/config":
                return self._json(api_config())

            m = re.fullmatch(r"/api/preview/([0-9a-f]{12})", path)
            if m:
                fid = m.group(1)
                if fid not in MEDIA:
                    return self._json({"error": "not found"}, 404)
                p = UPLOAD_DIR / fid / "preview.m4a"
                if not p.is_file():
                    return self._json({"error": "not found"}, 404)
                return self._send_file(p, "audio/mp4")

            m = re.fullmatch(r"/api/task/([0-9a-f]{12})", path)
            if m:
                t = TASKS.get(m.group(1))
                if not t:
                    return self._json({"error": "任务不存在"}, 404)
                return self._json({k: t.get(k) for k in
                                   ("status", "progress", "message", "filename",
                                    "size_text", "clip", "path")})

            m = re.fullmatch(r"/api/download/([0-9a-f]{12})", path)
            if m:
                t = TASKS.get(m.group(1))
                if not t or t.get("status") != "done":
                    return self._json({"error": "not found"}, 404)
                mime = CODECS.get(t.get("fmt", DEFAULT_FMT),
                                  CODECS[DEFAULT_FMT])["mime"]
                return self._send_file(t["path"], mime,
                                       download=t["filename"])

            return self._json({"error": "not found"}, 404)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:  # noqa
            try:
                self._json({"error": f"服务异常: {e}"}, 500)
            except Exception:
                pass

    # ---- POST
    def do_POST(self):
        path = urlparse(self.path).path
        try:
            if path == "/api/upload":
                res, err = save_upload(self)
                if err:
                    return self._json(err[0], err[1])
                return self._json(res)

            if path == "/api/convert":
                res, code = api_convert(self._body_json())
                return self._json(res, code)

            if path == "/api/pick_dir":
                return self._json({"path": pick_folder()})

            if path == "/api/open_dir":
                data = self._body_json()
                target = Path(str(data.get("path") or DEFAULT_OUT)).expanduser()
                return self._json({"ok": True}) if open_folder(target) \
                    else self._json({"error": "打开失败"}, 500)

            if path == "/api/reveal":
                data = self._body_json()
                tid = data.get("task_id")
                t = TASKS.get(tid) if tid else None
                target = t.get("path") if t and t.get("status") == "done" else None
                if target and Path(target).exists():
                    ok = open_folder(Path(target).parent, select=target)
                else:
                    ok = open_folder(Path(str(data.get("path") or DEFAULT_OUT)).expanduser())
                return self._json({"ok": True}) if ok \
                    else self._json({"error": "打开失败"}, 500)

            if path == "/api/quit":
                threading.Timer(0.4, lambda: os._exit(0)).start()
                return self._json({"ok": True})

            return self._json({"error": "not found"}, 404)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:  # noqa
            try:
                self._json({"error": f"服务异常: {e}"}, 500)
            except Exception:
                pass


class Server(ThreadingHTTPServer):
    daemon_threads = True
    # Windows 上 SO_REUSEADDR 会允许两个进程绑同一个端口, 必须关掉才能识别"已在运行"
    allow_reuse_address = False

    def server_bind(self):
        # 标准库这里会调 socket.getfqdn() 做反向 DNS, 某些 Windows 上要卡 1 秒
        # 本地单向工具用不到主机名, 直接跳过
        socketserver.TCPServer.server_bind(self)
        self.server_name = "127.0.0.1"
        self.server_port = self.server_address[1]


_server = None
_server_ready = threading.Event()
_bind_error = []


def run_server(port):
    global _server
    try:
        _server = Server(("127.0.0.1", port), Handler)
    except OSError as exc:
        _bind_error.append(exc)
        _server_ready.set()
        return
    _server_ready.set()
    _server.serve_forever()


def shutdown_server():
    if _server:
        try:
            _server.shutdown()
        except Exception:
            pass


# ---------------------------------------------------------------- 启动
def port_in_use(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=0.5):
            return True
    except OSError:
        return False


def wait_port(port, timeout=10.0):
    """等服务真正能接受连接（比 sleep 固定时间快且稳）"""
    deadline = time.time() + timeout
    while time.time() < deadline:
        if port_in_use(port):
            return True
        time.sleep(0.02)
    return False


def open_native_window(url):
    """用 Windows 自带的 WebView2 开一个原生窗口，不经过浏览器"""
    # 关掉 WebView2 的后台联网 / 组件更新 / 扩展等，窗口起得快很多
    os.environ.setdefault(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "--disable-background-networking --disable-component-update "
        "--disable-sync --disable-extensions --no-first-run "
        "--no-default-browser-check --disable-domain-reliability "
        "--disable-gpu --disable-gpu-compositing "
        "--disable-features=Translate,OptimizationHints,MediaRouter,msEdgeIdentity"
    )
    try:
        import webview
    except Exception as exc:
        print(f"[native] pywebview 不可用: {exc}")
        return False

    icon = RES_DIR / "app.ico"
    storage = DATA_DIR / "webview"
    try:
        storage.mkdir(parents=True, exist_ok=True)
    except Exception:
        storage = None

    try:
        w = webview.create_window(
            WINDOW_TITLE,
            url,
            width=1200,
            height=880,
            min_size=(960, 660),
            resizable=True,
            background_color="#f4f6f5",
        )
        try:
            w.events.loaded += lambda: _boot("page loaded")
        except Exception:
            pass
        _boot("window create")
        webview.start(
            lambda: _boot("window shown"),
            gui="edgechromium",
            icon=str(icon) if icon.exists() else None,
            private_mode=False,
            storage_path=str(storage) if storage else None,
        )
        return True
    except Exception as exc:
        print(f"[native] 窗口启动失败: {exc}")
        return False


def activate_existing_window(titles=(WINDOW_TITLE,) + LEGACY_TITLES):
    """把已经开着的窗口提到前台（重复双击时不会开出第二个窗口）"""
    try:
        u32 = ctypes.windll.user32
        hits = []
        PROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

        def cb(hwnd, _lparam):
            if not u32.IsWindowVisible(hwnd):
                return True
            n = u32.GetWindowTextLengthW(hwnd)
            if not n:
                return True
            buf = ctypes.create_unicode_buffer(n + 1)
            u32.GetWindowTextW(hwnd, buf, n + 1)
            if any(t in buf.value for t in titles):
                hits.append(hwnd)
                return False
            return True

        u32.EnumWindows(PROC(cb), 0)
        if not hits:
            return False
        hwnd = hits[0]
        u32.ShowWindow(hwnd, 9)          # SW_RESTORE
        u32.SetForegroundWindow(hwnd)
        u32.BringWindowToTop(hwnd)
        return True
    except Exception:
        return False


def main():
    # 打包成无控制台 exe 时 stdout/stderr 为 None, 统一重定向到日志文件
    if sys.stdout is None or sys.stderr is None:
        try:
            log_file = open(DATA_DIR / "app.log", "w", encoding="utf-8", buffering=1)
            sys.stdout = sys.stderr = log_file
        except Exception:
            pass

    cleanup_old()
    try:
        (DATA_DIR / "boot.log").unlink(missing_ok=True)
    except Exception:
        pass
    _boot("main start")
    port = int(os.environ.get("PORT", PORT))
    url = f"http://127.0.0.1:{port}/"

    print("=" * 56)
    print(f"  MP4 -> WMA / MP3 音频转换工具  v{VERSION}")
    print(f"  输出格式: 默认 {DEFAULT_FMT.upper()}, 可选 " + " / ".join(k.upper() for k in CODECS))
    print(f"  ffmpeg : {FFMPEG}")
    print(f"  数据目录: {DATA_DIR}")
    print(f"  地址   : {url}")
    print("=" * 56)

    # 直接绑定端口判断是否已在运行 —— 本机对未监听端口做 connect 会卡 500ms 超时,
    # 所以不能靠 connect 预检
    threading.Thread(target=run_server, args=(port,), daemon=True).start()
    _server_ready.wait(8)
    if _bind_error:
        _boot("already running")
        # 已经在运行: 把原窗口提到前台, 不开第二个
        if os.environ.get("NO_BROWSER") != "1":
            if os.environ.get("UI_MODE", "native") == "native":
                if not activate_existing_window():
                    open_native_window(url)
            else:
                webbrowser.open(url)
        return
    _boot("server ready")

    mode = os.environ.get("UI_MODE", "native")
    if mode == "native" and os.environ.get("NO_BROWSER") != "1":
        if open_native_window(url):
            return  # 窗口关闭后进程自然结束
        print("[main] 原生窗口不可用, 回退浏览器")

    if os.environ.get("NO_BROWSER") != "1":
        webbrowser.open(url)
    try:
        while True:
            time.sleep(1)
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
