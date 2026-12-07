"""在桌面生成指向单文件 exe 的快捷方式（用 exe 内嵌图标）。

用法:
    python tools/create_shortcut.py
"""

import os

import win32com.client

EXE = r"D:\MP4转WMA工具\MP4转WMA音频转换.exe"
DESKTOP = r"E:\Desktop"
LNK = os.path.join(DESKTOP, "MP4转音频转换.lnk")

shell = win32com.client.Dispatch("WScript.Shell")
shortcut = shell.CreateShortcut(LNK)
shortcut.TargetPath = EXE
shortcut.WorkingDirectory = os.path.dirname(EXE)
shortcut.IconLocation = EXE + ",0"
shortcut.Description = "MP4 转音频转换（新能源电动车锁车提示音制作）"
shortcut.Save()

print("快捷方式已创建:", LNK)
