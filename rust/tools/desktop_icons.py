"""截取桌面图标列表（Explorer 的 SysListView32），用于客观核对快捷方式图标。

用法: python tools/desktop_icons.py <输出png>
"""
import ctypes
import sys

import win32con
import win32gui
import win32ui
from ctypes import wintypes
from PIL import Image

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32


class RECT(ctypes.Structure):
    _fields_ = [("left", ctypes.c_long), ("top", ctypes.c_long),
                ("right", ctypes.c_long), ("bottom", ctypes.c_long)]


def find_desktop_listview():
    """找 Progman / WorkerW 下的 SysListView32。"""
    result = []

    def cb(hwnd, _):
        cls = win32gui.GetClassName(hwnd)
        if cls == "Progman" or cls == "WorkerW":
            # 在其子窗口里找 SysListView32
            def cb2(h, _):
                if win32gui.GetClassName(h) == "SysListView32":
                    result.append(h)
                return True
            try:
                win32gui.EnumChildWindows(hwnd, cb2, None)
            except Exception:
                pass
        return True

    win32gui.EnumWindows(cb, None)
    return result[0] if result else None


def capture(hwnd, out):
    l, t, r, b = win32gui.GetWindowRect(hwnd)
    w, h = r - l, b - t
    hdc = win32gui.GetDC(0)
    src = win32ui.CreateDCFromHandle(hdc)
    mem = src.CreateCompatibleDC()
    bmp = win32ui.CreateBitmap()
    bmp.CreateCompatibleBitmap(src, w, h)
    mem.SelectObject(bmp)
    # PrintWindow 直接渲染 ListView，即使被遮挡也能拿到内容
    ok = user32.PrintWindow(hwnd, mem.GetSafeHdc(), 2)  # PW_RENDERFULLCONTENT
    bits = bmp.GetBitmapBits(True)
    im = Image.frombuffer("RGBA", (w, h), bits, "raw", "BGRA", 0, 1).convert("RGB")
    im.save(out)
    print(f"saved {out} size={w}x{h} printwindow={ok}")
    win32gui.DeleteObject(bmp.GetHandle())
    mem.DeleteDC()
    src.DeleteDC()
    win32gui.ReleaseDC(0, hdc)
    return im


if __name__ == "__main__":
    lv = find_desktop_listview()
    print("desktop listview hwnd:", lv)
    if not lv:
        print("未找到桌面图标列表")
        sys.exit(1)
    capture(lv, sys.argv[1])
