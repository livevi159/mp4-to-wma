"""把 ico 图标写进 Windows exe 的资源段（在 pack.py 追加 ffmpeg 之前调用）。

用法:
    python tools/add_icon.py <app.exe> <app.ico>

原理: 用 Windows UpdateResource API 逐个写入 RT_ICON, 再写 RT_GROUP_ICON 目录。
这样不需要 windres/gcc, 也不影响 pack.py 在 exe 尾部追加的 ffmpeg 数据。
"""

import struct
import sys

import win32api
import win32con


def parse_ico(blob: bytes):
    reserved, kind, count = struct.unpack_from("<HHH", blob, 0)
    if kind != 1:
        raise ValueError("不是有效的 ICO 文件")
    entries = []
    for i in range(count):
        w, h, colors, _, planes, bpp, size, offset = struct.unpack_from(
            "<BBBBHHII", blob, 6 + 16 * i
        )
        entries.append(
            {
                "w": w,
                "h": h,
                "colors": colors,
                "planes": planes,
                "bpp": bpp,
                "data": blob[offset : offset + size],
            }
        )
    return entries


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__)
        return 2

    exe, ico = sys.argv[1], sys.argv[2]
    entries = parse_ico(open(ico, "rb").read())

    # GRPICONDIR + N 个 GRPICONDIRENTRY (最后一项是图标 ID, 不是偏移)
    group = struct.pack("<HHH", 0, 1, len(entries))
    for idx, e in enumerate(entries, start=1):
        group += struct.pack(
            "<BBBBHHIH",
            e["w"],
            e["h"],
            e["colors"],
            0,
            e["planes"],
            e["bpp"],
            len(e["data"]),
            idx,
        )

    h = win32api.BeginUpdateResource(exe, 0)
    if not h:
        raise RuntimeError("BeginUpdateResource 失败")

    try:
        for idx, e in enumerate(entries, start=1):
            win32api.UpdateResource(h, win32con.RT_ICON, idx, e["data"], 0)
        win32api.UpdateResource(h, win32con.RT_GROUP_ICON, 1, group, 0)
    finally:
        win32api.EndUpdateResource(h, 0)

    print(f"[+] 已写入 {len(entries)} 个图标: " + ", ".join(
        f"{e['w'] or 256}x{e['h'] or 256}" for e in entries
    ))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
