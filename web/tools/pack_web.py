#!/usr/bin/env python3
"""把 ffmpeg.exe 用 zstd 压缩后追加到 exe 尾部, 产出单文件。

用法:
    python tools/pack_web.py <app.exe> <ffmpeg.exe> <输出.exe>

尾部结构 (最后 24 字节):
    [8 字节 LE: zstd 压缩长度] [8 字节 LE: 解压后长度] [8 字节标识 MP4AW001]
首次运行会流式解压到 %LOCALAPPDATA%\\MP4toAudio\\ffmpeg.exe, 之后直接复用。
"""

import struct
import sys
import time
from pathlib import Path

import zstandard as zstd

MAGIC = b"MP4AW001"
LEVEL = 19


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__)
        return 2
    app = Path(sys.argv[1])
    ff = Path(sys.argv[2])
    out = Path(sys.argv[3])
    if not app.is_file():
        print(f"[x] 找不到程序: {app}")
        return 1
    if not ff.is_file():
        print(f"[x] 找不到 ffmpeg: {ff}")
        return 1
    app_bytes = app.read_bytes()
    if not app_bytes.startswith(b"MZ"):
        print("[x] 目标不是有效的 exe")
        return 1
    if app_bytes[-24:].endswith(MAGIC):
        print("[x] 这个 exe 已经内嵌过压缩 ffmpeg 了")
        return 1

    ff_bytes = ff.read_bytes()
    t = time.time()
    cctx = zstd.ZstdCompressor(level=LEVEL)
    blob = cctx.compress(ff_bytes)
    print(f"[*] zstd 压缩 {len(ff_bytes)/1048576:.1f} MB -> {len(blob)/1048576:.1f} MB ({time.time()-t:.0f}s)")

    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("wb") as f:
        f.write(app_bytes)
        f.write(blob)
        f.write(struct.pack("<Q", len(blob)))
        f.write(struct.pack("<Q", len(ff_bytes)))
        f.write(MAGIC)
    total = out.stat().st_size
    print(f"[+] 程序本体   : {len(app_bytes)/1048576:.2f} MB")
    print(f"[+] 压缩 ffmpeg: {len(blob)/1048576:.1f} MB")
    print(f"[=] 单文件产物 : {out}  ({total/1048576:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
