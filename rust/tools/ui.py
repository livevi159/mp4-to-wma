"""驱动 Rust 版窗口做交互测试: 截图 / 点击 / 拖拽。

坐标以客户区左上角为原点 (与 shot.py 截图一致)。
用法:
    python tools/ui.py shot out.png
    python tools/ui.py click 487 372
    python tools/ui.py drag 560 240 880 240
"""

import ctypes
import sys
import time
from ctypes import wintypes

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND
user32.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.POINT)]
user32.SetForegroundWindow.argtypes = [wintypes.HWND]

TITLE = "MP4 转音频转换"


def window():
    h = user32.FindWindowW(None, TITLE)
    if not h:
        raise SystemExit("找不到窗口")
    user32.ShowWindow(h, 9)
    user32.SetForegroundWindow(h)
    time.sleep(0.4)
    return h


def to_screen(h, x, y):
    pt = wintypes.POINT(int(x), int(y))
    user32.ClientToScreen(h, ctypes.byref(pt))
    return pt.x, pt.y


def move(h, x, y):
    sx, sy = to_screen(h, x, y)
    user32.SetCursorPos(sx, sy)
    time.sleep(0.03)


def click(h, x, y):
    move(h, x, y)
    user32.mouse_event(0x0002, 0, 0, 0, 0)  # LEFTDOWN
    time.sleep(0.06)
    user32.mouse_event(0x0004, 0, 0, 0, 0)  # LEFTUP
    time.sleep(0.25)


def drag(h, x1, y1, x2, y2, steps=14):
    move(h, x1, y1)
    user32.mouse_event(0x0002, 0, 0, 0, 0)
    time.sleep(0.12)
    for i in range(1, steps + 1):
        move(h, x1 + (x2 - x1) * i / steps, y1 + (y2 - y1) * i / steps)
    time.sleep(0.12)
    user32.mouse_event(0x0004, 0, 0, 0, 0)
    time.sleep(0.35)


def key(vk, times=1):
    VK = {"left": 0x25, "up": 0x26, "right": 0x27, "down": 0x28}
    code = VK.get(vk, 0)
    for _ in range(times):
        user32.keybd_event(code, 0, 0x0001, 0)
        time.sleep(0.05)
        user32.keybd_event(code, 0, 0x0001 | 0x0002, 0)
        time.sleep(0.14)


def shot(path, wait=0.6):
    from PIL import ImageGrab

    h = window()
    time.sleep(wait)
    rc = wintypes.RECT()
    user32.GetClientRect(h, ctypes.byref(rc))
    pt = wintypes.POINT(0, 0)
    user32.ClientToScreen(h, ctypes.byref(pt))
    w, hh = rc.right - rc.left, rc.bottom - rc.top
    img = ImageGrab.grab(bbox=(pt.x, pt.y, pt.x + w, pt.y + hh), all_screens=True)
    img.save(path)
    print("saved", path, img.size)


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    cmd = sys.argv[1]
    h = window()
    if cmd == "shot":
        shot(sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else 0.6)
    elif cmd == "click":
        click(h, float(sys.argv[2]), float(sys.argv[3]))
        print("clicked", sys.argv[2], sys.argv[3])
    elif cmd == "drag":
        drag(h, *[float(v) for v in sys.argv[2:6]])
        print("dragged", sys.argv[2:6])
    elif cmd == "key":
        move(h, float(sys.argv[3]), float(sys.argv[4]))
        time.sleep(0.2)
        key(sys.argv[2], int(sys.argv[5]) if len(sys.argv) > 5 else 1)
        print("key", sys.argv[2])
    elif cmd == "clickshot":
        # 同一个进程里点击后立刻截图, 防止中间被其他窗口抢焦点
        click(h, float(sys.argv[2]), float(sys.argv[3]))
        wait = float(sys.argv[4]) if len(sys.argv) > 4 else 0.4
        time.sleep(wait)
        user32.SetForegroundWindow(h)
        time.sleep(0.15)
        rc = wintypes.RECT()
        user32.GetClientRect(h, ctypes.byref(rc))
        pt = wintypes.POINT(0, 0)
        user32.ClientToScreen(h, ctypes.byref(pt))
        from PIL import ImageGrab

        img = ImageGrab.grab(
            bbox=(pt.x, pt.y, pt.x + rc.right, pt.y + rc.bottom), all_screens=True
        )
        img.save(sys.argv[5])
        print("clicked+shot", sys.argv[5], img.size)
    elif cmd == "shotclick":
        # 先截图, 再点击, 再截图: 保证坐标和画面一致
        def grab(path):
            user32.SetForegroundWindow(h)
            time.sleep(0.25)
            rc = wintypes.RECT()
            user32.GetClientRect(h, ctypes.byref(rc))
            pt = wintypes.POINT(0, 0)
            user32.ClientToScreen(h, ctypes.byref(pt))
            from PIL import ImageGrab

            im = ImageGrab.grab(
                bbox=(pt.x, pt.y, pt.x + rc.right, pt.y + rc.bottom), all_screens=True
            )
            im.save(path)

        grab(sys.argv[6])
        click(h, float(sys.argv[2]), float(sys.argv[3]))
        time.sleep(float(sys.argv[4]))
        grab(sys.argv[5])
        print("shotclick ok")
    else:
        print("未知命令", cmd)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
