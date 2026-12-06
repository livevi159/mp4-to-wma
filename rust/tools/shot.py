"""按窗口标题截取客户区, 用于核对界面渲染效果。

用法: python tools/shot.py <窗口标题> <输出png> [等待秒数]
"""

import ctypes
import sys
import time
from ctypes import wintypes

user32 = ctypes.WinDLL("user32", use_last_error=True)
shcore = ctypes.WinDLL("shcore", use_last_error=True)

user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND
user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.POINT)]
user32.GetDpiForWindow.argtypes = [wintypes.HWND]
user32.GetDpiForWindow.restype = wintypes.UINT
user32.SetForegroundWindow.argtypes = [wintypes.HWND]


def main() -> int:
    title = sys.argv[1] if len(sys.argv) > 1 else "MP4 转音频转换"
    out = sys.argv[2] if len(sys.argv) > 2 else "shot.png"
    wait = float(sys.argv[3]) if len(sys.argv) > 3 else 1.2

    h = user32.FindWindowW(None, title)
    if not h:
        print("找不到窗口:", title)
        return 1

    user32.ShowWindow(h, 9)
    user32.SetForegroundWindow(h)
    user32.SetWindowPos(h, 0, 0, 0, 0, 0, 0x0001 | 0x0004)  # 移到左上角, 不改变大小
    time.sleep(wait)

    dpi = user32.GetDpiForWindow(h)
    rc = wintypes.RECT()
    user32.GetClientRect(h, ctypes.byref(rc))
    pt = wintypes.POINT(0, 0)
    user32.ClientToScreen(h, ctypes.byref(pt))

    w, hgt = rc.right - rc.left, rc.bottom - rc.top
    print(f"DPI={dpi} 缩放={dpi/96:.2f} 客户区={w}x{hgt} @ ({pt.x},{pt.y})")

    from PIL import ImageGrab

    img = ImageGrab.grab(bbox=(pt.x, pt.y, pt.x + w, pt.y + hgt), all_screens=True)
    img.save(out)
    print("已保存", out, img.size)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
