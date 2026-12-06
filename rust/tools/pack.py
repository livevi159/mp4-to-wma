#!/usr/bin/env python3
"""把 ffmpeg.exe 追加到 Rust 生成的 exe 尾部, 产出单个可执行文件。

用法:
    python tools/pack.py <app.exe> <ffmpeg.exe> <输出.exe>

尾部结构 (最后 16 字节):
    [8 字节 little-endian: ffmpeg 长度] [8 字节标识 MP4AF001]
运行时会读自身 exe, 定位这段数据并释放到 %LOCALAPPDATA%\\MP4toAudio\\ffmpeg.exe
"""

import struct
import sys
from pathlib import Path

MAGIC = b"MP4AF001"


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
    if app_bytes[-16:].endswith(MAGIC):
        print("[x] 这个 exe 已经内嵌过 ffmpeg 了")
        return 1

    ff_bytes = ff.read_bytes()
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("wb") as f:
        f.write(app_bytes)
        f.write(ff_bytes)
        f.write(struct.pack("<Q", len(ff_bytes)))
        f.write(MAGIC)

    print(f"[+] 程序本体   : {len(app_bytes) / 1048576:.1f} MB")
    print(f"[+] ffmpeg     : {len(ff_bytes) / 1048576:.1f} MB")
    print(f"[=] 单文件产物 : {out}  ({out.stat().st_size / 1048576:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
