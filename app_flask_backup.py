# -*- coding: utf-8 -*-
"""
MP4 -> WMA 音频转换工具

功能:
  * 从 MP4 / MOV / MKV 等视频(或音频文件)中提取音轨, 转成 WMA (wmav2)
  * 多文件列表, 批量转换
  * 任意区间剪切(波形拖拽 / 时间框输入)
  * 试听预览(浏览器 Web Audio 实时应用增益, 听到即所得)
  * 音量增益 / 衰减 (-20dB ~ +20dB)
  * 自选输出目录

运行: python app.py  ->  浏览器打开 http://127.0.0.1:8765
"""
import ctypes
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
import uuid
import webbrowser
from ctypes import wintypes
from pathlib import Path

from flask import Flask, jsonify, render_template, request, send_file

IS_FROZEN = bool(getattr(sys, "frozen", False))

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

DEFAULT_OUT = Path.home() / "Music" / "MP4转WMA"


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

app = Flask(
    __name__,
    template_folder=str(RES_DIR / "templates"),
    static_folder=str(RES_DIR / "static"),
)
app.config["MAX_CONTENT_LENGTH"] = MAX_UPLOAD_MB * 1024 * 1024
app.config["JSON_AS_ASCII"] = False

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
    import array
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


# ---------------------------------------------------------------- 页面
@app.get("/")
def index():
    return render_template("index.html")


@app.get("/api/config")
def api_config():
    return jsonify({"default_out": str(DEFAULT_OUT), "port": PORT})


# ---------------------------------------------------------------- 上传 + 分析
@app.post("/api/upload")
def api_upload():
    f = request.files.get("file")
    if not f or not f.filename:
        return jsonify({"error": "没有收到文件"}), 400

    fid = uuid.uuid4().hex[:12]
    work = UPLOAD_DIR / fid
    work.mkdir(parents=True, exist_ok=True)

    suffix = Path(f.filename).suffix.lower() or ".mp4"
    src = work / ("source" + suffix)
    f.save(src)
    size = src.stat().st_size
    if size == 0:
        shutil.rmtree(work, ignore_errors=True)
        return jsonify({"error": "文件是空的"}), 400

    info = probe(src)
    if not info["tracks"]:
        shutil.rmtree(work, ignore_errors=True)
        return jsonify({"error": f"「{f.filename}」里没有音频轨道, 无法转换"}), 400
    if info["duration"] <= 0:
        shutil.rmtree(work, ignore_errors=True)
        return jsonify({"error": f"「{f.filename}」读不出时长, 文件可能损坏或格式不支持"}), 400

    preview = work / "preview.m4a"
    ok, err = make_preview(src, preview)
    if not ok:
        shutil.rmtree(work, ignore_errors=True)
        tail = (err.strip().splitlines() or ["未知错误"])[-1][:200]
        return jsonify({"error": f"「{f.filename}」音频解码失败: {tail}"}), 400

    peaks = extract_peaks(preview)

    meta = {
        "id": fid,
        "filename": f.filename,
        "size": size,
        "size_text": human_size(size),
        "duration": info["duration"],
        "track": info["tracks"][0],
        "peaks": peaks,
        "src_name": src.name,
    }
    with LOCK:
        MEDIA[fid] = meta

    return jsonify({k: meta[k] for k in
                    ("id", "filename", "size", "size_text", "duration", "track", "peaks")})


@app.get("/api/preview/<fid>")
def api_preview(fid):
    if not re.fullmatch(r"[0-9a-f]{12}", fid or "") or fid not in MEDIA:
        return jsonify({"error": "not found"}), 404
    path = UPLOAD_DIR / fid / "preview.m4a"
    if not path.exists():
        return jsonify({"error": "not found"}), 404
    return send_file(path, mimetype="audio/mp4", conditional=True)


# ---------------------------------------------------------------- 转换
def do_convert(task_id, src, out, start, end, gain_db, bitrate, ch_num, sr):
    clip = max(MIN_CLIP, end - start)
    args = ["-y", "-v", "error", "-nostats"]
    if start > 0.005:
        args += ["-ss", f"{start:.3f}"]
    args += ["-i", str(src), "-t", f"{clip:.3f}"]
    args += ["-vn", "-map", "0:a:0", "-c:a", "wmav2", "-b:a", f"{bitrate}k"]

    # mono/stereo 原样保留(避免 ffmpeg 默认上混矩阵吃掉 3dB), >2 声道才降混
    if ch_num and ch_num > 2:
        args += ["-ac", "2"]
    if not sr or sr > 48000:
        args += ["-ar", "48000" if sr > 48000 else "44100"]
    if abs(gain_db) > 0.01:
        args += ["-af", f"volume={gain_db:.2f}dB"]
    args += ["-progress", "pipe:1", "-f", "asf", str(out)]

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


@app.post("/api/convert")
def api_convert():
    data = request.get_json(silent=True) or {}
    fid = data.get("id", "")
    if fid not in MEDIA:
        return jsonify({"error": "文件不存在, 请重新添加"}), 400

    meta = MEDIA[fid]
    dur = meta["duration"]
    try:
        start = float(data.get("start", 0))
        end = float(data.get("end", dur))
        gain = float(data.get("gain", 0))
        bitrate = int(data.get("bitrate", 192))
    except (TypeError, ValueError):
        return jsonify({"error": "参数不正确"}), 400

    start = max(0.0, min(start, dur))
    end = max(0.0, min(end, dur))
    if end - start < MIN_CLIP:
        return jsonify({"error": f"剪切区间太短, 至少 {MIN_CLIP} 秒"}), 400
    gain = max(-40.0, min(30.0, gain))
    bitrate = max(32, min(320, bitrate))

    out_dir = str(data.get("out_dir") or "").strip() or str(DEFAULT_OUT)
    try:
        out_path_dir = Path(out_dir).expanduser()
        out_path_dir.mkdir(parents=True, exist_ok=True)
    except Exception as e:  # noqa
        return jsonify({"error": f"保存目录不可用: {e}"}), 400
    if not os.access(out_path_dir, os.W_OK):
        return jsonify({"error": f"没有写入权限: {out_path_dir}"}), 400

    base = safe_name(data.get("name") or Path(meta["filename"]).stem, "audio")
    if not base.lower().endswith(".wma"):
        base += ".wma"

    task_id = uuid.uuid4().hex[:12]
    with LOCK:
        out_path = unique_path(out_path_dir, base)
        # 占位, 避免并发同名
        try:
            out_path.touch()
        except Exception:
            pass
        TASKS[task_id] = {
            "status": "running", "progress": 0.0,
            "clip": round(end - start, 3), "filename": out_path.name,
            "path": str(out_path), "started": time.time(),
        }

    track = meta.get("track") or {}
    threading.Thread(
        target=do_convert,
        args=(task_id, UPLOAD_DIR / fid / meta["src_name"], out_path,
              start, end, gain, bitrate,
              track.get("channels_num", 0), track.get("sample_rate", 0)),
        daemon=True,
    ).start()
    return jsonify({"task_id": task_id, "filename": out_path.name})


@app.get("/api/task/<task_id>")
def api_task(task_id):
    t = TASKS.get(task_id)
    if not t:
        return jsonify({"error": "任务不存在"}), 404
    return jsonify({k: t.get(k) for k in
                    ("status", "progress", "message", "filename",
                     "size_text", "clip", "path")})


@app.get("/api/download/<task_id>")
def api_download(task_id):
    t = TASKS.get(task_id)
    if not t or t.get("status") != "done":
        return jsonify({"error": "not found"}), 404
    return send_file(t["path"], as_attachment=True,
                     download_name=t["filename"], mimetype="audio/x-ms-wma")


# ---------------------------------------------------------------- 系统操作
@app.post("/api/pick_dir")
def api_pick_dir():
    path = pick_folder()
    return jsonify({"path": path})


@app.post("/api/open_dir")
def api_open_dir():
    data = request.get_json(silent=True) or {}
    target = Path(str(data.get("path") or DEFAULT_OUT)).expanduser()
    try:
        target.mkdir(parents=True, exist_ok=True)
        subprocess.Popen(["explorer", str(target)],
                         creationflags=0x08000000 if os.name == "nt" else 0)
        return jsonify({"ok": True})
    except Exception as e:  # noqa
        return jsonify({"error": str(e)}), 500


@app.post("/api/reveal")
def api_reveal():
    data = request.get_json(silent=True) or {}
    tid = data.get("task_id")
    t = TASKS.get(tid) if tid else None
    target = t.get("path") if t and t.get("status") == "done" else None
    try:
        if target and Path(target).exists():
            subprocess.Popen(["explorer", "/select,", target],
                             creationflags=0x08000000 if os.name == "nt" else 0)
        else:
            p = Path(str(data.get("path") or DEFAULT_OUT)).expanduser()
            p.mkdir(parents=True, exist_ok=True)
            subprocess.Popen(["explorer", str(p)],
                             creationflags=0x08000000 if os.name == "nt" else 0)
        return jsonify({"ok": True})
    except Exception as e:  # noqa
        return jsonify({"error": str(e)}), 500


@app.post("/api/quit")
def api_quit():
    threading.Timer(0.4, lambda: os._exit(0)).start()
    return jsonify({"ok": True})


@app.errorhandler(413)
def too_large(_e):
    return jsonify({"error": f"文件太大, 上限 {MAX_UPLOAD_MB} MB"}), 413


# ---------------------------------------------------------------- 启动
def port_in_use(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=0.5):
            return True
    except OSError:
        return False


def wait_port(port, timeout=20.0):
    """等服务真正能接受连接（比 sleep 固定时间快且稳）"""
    deadline = time.time() + timeout
    while time.time() < deadline:
        if port_in_use(port):
            return True
        time.sleep(0.03)
    return False


def run_server(port):
    app.run(host="127.0.0.1", port=port, threaded=True, debug=False, use_reloader=False)


def open_native_window(url):
    """用 Windows 自带的 WebView2 开一个原生窗口，不经过浏览器"""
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
        webview.create_window(
            "MP4 转 WMA 音频转换",
            url,
            width=1200,
            height=880,
            min_size=(960, 660),
            resizable=True,
            background_color="#f4f6f5",
        )
        webview.start(
            gui="edgechromium",
            icon=str(icon) if icon.exists() else None,
            private_mode=False,
            storage_path=str(storage) if storage else None,
        )
        return True
    except Exception as exc:
        print(f"[native] 窗口启动失败: {exc}")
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
    port = int(os.environ.get("PORT", PORT))
    url = f"http://127.0.0.1:{port}/"

    if port_in_use(port):
        # 已经在运行: 不再重复启动, 直接唤起界面
        if os.environ.get("UI_MODE", "native") == "native":
            open_native_window(url)
        else:
            webbrowser.open(url)
        return

    print("=" * 56)
    print("  MP4 -> WMA 音频转换工具")
    print(f"  ffmpeg : {FFMPEG}")
    print(f"  数据目录: {DATA_DIR}")
    print(f"  地址   : {url}")
    print("=" * 56)

    # 服务先起来, 再开窗口 —— 窗口加载时页面已就绪, 不会白屏
    threading.Thread(target=run_server, args=(port,), daemon=True).start()
    if not wait_port(port):
        print("[main] 服务启动失败")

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
