"""生成指向单文件 exe 的桌面快捷方式，显式指定图标位置与工作目录。

用法:
    python tools/create_shortcut.py [输出路径]
"""
import os
import sys

import win32com.client

EXE = r"D:\MP4转WMA工具\MP4转WMA音频转换.exe"
ICO = r"D:\WorkBuddy\2026-12-05-16-37-21\mp4-to-wma\rust\icons\app.ico"
DESKTOP = r"E:\Desktop"
NAME = "MP4转音频转换.lnk"

out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(DESKTOP, NAME)

shell = win32com.client.Dispatch("WScript.Shell")
shortcut = shell.CreateShortcut(out)
shortcut.TargetPath = EXE
shortcut.WorkingDirectory = os.path.dirname(EXE)
# 显式指向图标文件，绕开"从目标 exe 猜图标"这条不稳定路径
shortcut.IconLocation = ICO
shortcut.Description = "MP4 转音频转换（新能源电动车锁车提示音制作）"
shortcut.Save()

print("快捷方式已创建:", out)
print("  TargetPath   =", shortcut.TargetPath)
print("  IconLocation =", shortcut.IconLocation)
print("  目标存在     =", os.path.exists(shortcut.TargetPath))
