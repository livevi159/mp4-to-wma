"""解析 .lnk 内部结构，打印所有路径字符串与图标定位信息。"""
import os
import re
import struct
import sys

path = sys.argv[1]
data = open(path, "rb").read()
print("file:", path, "size:", len(data))

# 提取所有 ANSI 字符串（长度前缀 + 可打印串）
strings = []
i = 0
while i < len(data) - 1:
    if 0x20 <= data[i] < 0x7F and data[i + 1] == 0x00:
        j = i
        chars = []
        while j < len(data) - 1 and 0x20 <= data[j] < 0x7F and data[j + 1] == 0x00:
            chars.append(chr(data[j]))
            j += 2
        s = "".join(chars)
        if len(s) >= 4:
            strings.append((i, s))
        i = j
    else:
        i += 1

print("--- UTF-16LE 字符串 ---")
for off, s in strings:
    print(f"  @{off}: {s}")

print("--- ANSI 字符串 ---")
for m in re.finditer(rb"[ -~]{5,}", data):
    print(f"  @{m.start()}: {m.group().decode('latin-1')}")

# ShellLinkHeader
if len(data) >= 0x4C:
    (hdr_size, lnk_flags, attrs,) = struct.unpack_from("<II I", data, 0)
    print("--- Header ---")
    print("  HeaderSize:", hdr_size, " LinkFlags: 0x%08X" % lnk_flags)
    print("  HasLinkTargetIDList:", bool(lnk_flags & 0x01))
    print("  HasLinkInfo:", bool(lnk_flags & 0x02))
    print("  HasName:", bool(lnk_flags & 0x04))
    print("  HasRelativePath:", bool(lnk_flags & 0x08))
    print("  HasWorkingDir:", bool(lnk_flags & 0x10))
    print("  HasArguments:", bool(lnk_flags & 0x20))
    print("  HasIconLocation:", bool(lnk_flags & 0x40))

    # LocalBasePath (ANSI, at 0x4C for non-MSE)
    off = 0x4C
    if not (lnk_flags & 0x80):  # not unicode
        def read_cstr(o):
            e = data.index(b"\x00", o)
            return data[o:e].decode("latin-1"), e + 1
        c, off = read_cstr(off)
        print("  LocalBasePath:", c)
        c, off = read_cstr(off)
        print("  CommonPathSuffix:", c)
        if lnk_flags & 0x40:
            c, off = read_cstr(off)
            print("  IconLocation:", c)

print("--- 目标路径是否存在 ---")
for p in [
    r"D:\MP4转WMA工具\MP4转WMA音频转换.exe",
    r"D:\MP4转WMA工具",
]:
    print(" ", p, "->", os.path.exists(p))
