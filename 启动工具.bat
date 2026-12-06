@echo off
chcp 65001 >nul
cd /d "%~dp0"
title MP4 - WMA 音频工具
echo.
echo   正在启动, 浏览器会自动打开...
echo   用完后关闭这个窗口即退出程序
echo.
python app.py
if errorlevel 1 (
  echo.
  echo   [启动失败] 请确认已安装 Python, 或把上面的错误信息发给滔哥的技术支持
  pause
)
