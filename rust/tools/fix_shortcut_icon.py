"""修复桌面快捷方式的图标显示。

问题：Windows「发送到→桌面快捷方式」生成的是 IDList 型 lnk
      (LinkFlags 里 HasIconLocation=False)，图标靠实时从目标 exe 解析。
      若 exe 刚被替换、Explorer 图标缓存仍是旧记录，就会画成白纸。

做法：把 lnk 换成显式指定 IconLocation(独立 .ico 文件) 的类型，
      并通知 shell 刷新图标。

用法: python tools/fix_shortcut_icon.py
"""
import os

import win32com.client

EXE = r"D:\MP4转WMA工具\MP4转WMA音频转换.exe"
ICO = r"D:\MP4转WMA工具\app.ico"
DESKTOP = r"E:\Desktop"

TARGETS = [
    os.path.join(DESKTOP, "MP4转音频转换.lnk"),
    os.path.join(DESKTOP, "MP4转WMA音频转换 - 快捷方式.lnk"),
]

shell = win32com.client.Dispatch("WScript.Shell")

for path in TARGETS:
    if not os.path.exists(path):
        print("skip (not found):", path)
        continue
    lnk = shell.CreateShortcut(path)
    lnk.TargetPath = EXE
    lnk.WorkingDirectory = os.path.dirname(EXE)
    lnk.IconLocation = ICO + ",0"
    lnk.Description = "MP4 转音频转换（新能源电动车锁车提示音制作）"
    lnk.Save()
    print("fixed:", path)
    print("   TargetPath   =", lnk.TargetPath)
    print("   IconLocation =", lnk.IconLocation)

# 通知 shell 关联/图标已变化，让 Explorer 重新取图标
try:
    import ctypes

    SHCNE_ASSOCCHANGED = 0x08000000
    SHCNF_IDLIST = 0x0000
    ctypes.windll.shell32.SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None)
    print("SHChangeNotify(ASSOCCHANGED) sent")
except Exception as e:
    print("SHChangeNotify err:", e)
