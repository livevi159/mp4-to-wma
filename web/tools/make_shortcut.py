"""在桌面创建「MP4转音频转换-网页版」快捷方式。

图标显式指向部署目录的 app.ico（不依赖「发送到→桌面快捷方式」那种
实时从 exe 解析图标的 IDList 型 lnk）。

用法: python tools/make_shortcut.py
"""
import os

import win32com.client

EXE = r"D:\MP4转音频-网页版\MP4转音频转换-网页版.exe"
ICO = r"D:\MP4转音频-网页版\app.ico"
LNK = os.path.join(r"E:\Desktop", "MP4转音频转换-网页版.lnk")

shell = win32com.client.Dispatch("WScript.Shell")
s = shell.CreateShortcut(LNK)
s.TargetPath = EXE
s.WorkingDirectory = os.path.dirname(EXE)
s.IconLocation = ICO + ",0"
s.Description = "MP4 转音频转换 · 浏览器操作版（新能源电动车锁车提示音制作）"
s.Save()

# 回读校验
chk = shell.CreateShortcut(LNK)
print("快捷方式已创建:", LNK)
print("  TargetPath   =", chk.TargetPath, "| 存在:", os.path.exists(chk.TargetPath))
print("  IconLocation =", chk.IconLocation, "| ico 存在:", os.path.exists(ICO))
print("  WorkingDir   =", chk.WorkingDirectory)
