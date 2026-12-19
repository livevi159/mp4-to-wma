# MP4 转音频（WMA / MP3） · 新能源电动车锁车提示音制作

一个给**新能源汽车 / 电动车自定义锁车提示音（锁车声、Lock Chime）**做素材准备的 Windows 小工具：
把手机拍的视频、网上下载的音效，转成车机认识的 **WMA（默认）或 MP3**，并且可以**自由剪切片段**、**增减音量**、**边调边试听**。

输出格式在界面底部「输出格式」里切换，默认 WMA，需要更通用的兼容性时选 MP3。

**三种实现，操作逻辑一致：**

| 版本 | 形态 | 说明 |
| --- | --- | --- |
| **浏览器操作版（v1.3 · 最小）** | **单个 exe，30.0 MB**，UI 在内置浏览器页面里 | FFmpeg 用 zstd 压缩后内嵌（100.5 MB → 29.3 MB），程序本体仅 **0.71 MB**；双击启动本地服务并自动打开浏览器，操作与原版完全一致。见 [浏览器操作版](#浏览器操作版v13--300-mb) |
| **Rust 桌面版（v1.2）** | 单个 exe，103.9 MB，内嵌 FFmpeg | egui 独立窗口（OpenGL，不经 WebView2），无浏览器依赖；双击即用，首帧约 0.22 秒。见 [Rust 单文件版](#rust-单文件版推荐) |
| Python 版（历史） | onedir 目录 + 外部 ffmpeg | 早期实现，源码便于二次修改；需自行准备 ffmpeg |

---

## 为什么需要它

现在很多新能源车（含支持自定义锁车音的品牌与车机）允许车主把锁车提示音换成自己的音频，但车机侧对文件格式、时长、音量都有要求：

- **格式**：多数车机只吃 MP3 / WMA，直接从视频里拿不到可用的音频文件；
- **时长**：一段提示音通常只有 1~3 秒，素材必须精确裁剪，前后不能留静音；
- **音量**：同一批素材响度差异大，太小声车外听不见，太大声破音，需要统一增益。

普通转换器只做"格式转换"，剪不了、听不到、也调不了音量。这个工具把这三件事放在一个界面里做完：**导入 → 拖波形选段 → 调增益试听 → 导出 WMA / MP3**。

## 功能

| 功能 | 说明 |
| --- | --- |
| 素材导入 | MP4 / MOV / MKV / AVI 等视频，以及 MP3 / WAV / M4A 等音频 |
| 输出格式 | **WMA（默认）/ MP3** 二选一，前端下拉切换，服务端按格式换编码器与容器 |
| 批量转换 | 文件列表多选，一次排队输出 |
| 任意剪切 | 波形上鼠标拖拽选区；拖两条边界线单独调整；`◀ 0.1s / 0.1s ▶` 把剪裁点前后微调 0.1 秒；鼠标停在波形上还可用方向键微调；也可直接填 `起始 / 结束` 时间 |
| 试听预览 | 按选区循环播放，**实时应用增益**，听到的就是导出的效果 |
| 音量增益 | `-20dB ~ +20dB` 滑块调节，导出前用 volumedetect 校验实际响度 |
| 参数可控 | 输出码率 32~320 kbps；采样率与声道跟随源文件（避免无谓的重采样损失） |
| 自选目录 | 输出目录可指定，默认记住上次选择 |
| 单文件成品 | Rust 版单个 exe 内嵌 FFmpeg，免安装零依赖；Python 版可 PyInstaller 打包 |

## 界面

借鉴 QQ 音乐格式转换工具的布局：上方文件列表（文件名 / 信息 / 状态），下方参数条（输出格式 / 码率 / 保存到 / 开始转换），双击文件进入波形编辑面板。

## 浏览器操作版（v1.3 · 30.0 MB）

`web/` 目录：**界面全部在浏览器里操作**，程序本体只剩一个本地 HTTP 服务，体积压到桌面版的 **约 29%**（103.9 MB → 30.0 MB），操作逻辑和界面布局与原版一致。

| 组成 | 大小 |
| --- | --- |
| 程序本体（本地 HTTP 服务，纯 Rust，不含窗口库） | **0.71 MB** |
| FFmpeg（zstd level 19 压缩后内嵌在 exe 尾部） | 29.3 MB（原始 100.5 MB） |
| **单文件合计** | **30.0 MB** |

### 它怎么工作

- **一个 exe 自带全部东西**：双击后起一个只监听 `127.0.0.1:49765` 的小服务，并用默认浏览器打开 `http://127.0.0.1:49765/`。页面 HTML/CSS/JS 直接 `include_str!` 编进程序里，不落地、不联网。
- **压缩内嵌的 FFmpeg**：`tools/pack_web.py` 用 zstd 把 `ffmpeg.exe` 压到 29.3 MB 追加到 exe 尾部（尾注 24 字节：压缩长度 + 原始长度 + 标识 `MP4AW001`）。首次启动流式解压到 `%LOCALAPPDATA%\MP4toAudio\ffmpeg.exe`（约 1.1 秒），之后直接复用 —— 与桌面版共用同一份缓存，装过桌面版的机器升级后零解压。
- **操作逻辑不变**：
  - 左侧文件列表（复选框 / 文件名 / 时长·声道·采样率 / 进度条 / 完成绿点 / 全选全不选 / 清空）
  - 右侧波形编辑卡片：`◀ 0.1s` `起点` `0.1s ▶` · `◀ 0.1s` `终点` `0.1s ▶` · 时长 · `还原全段`
  - 波形 Canvas：拖拽选区、两条剪裁边界线可单独拖、鼠标停在波形上 `← →` 方向键微调 0.1 秒
  - 音量：`-20 ~ +20 dB` 自绘滑块（0.5 dB 吸附）+ `-6 / -3 / 0 / +3 / +6` 快捷按钮
  - `▶ 试听选区`（`■ 停止试听` + 循环播放 + 波形播放游标）、`开始转换` 进度、`打开输出目录`、完成 toast
  - 输出格式 WMA / MP3、码率 64~320 kbps、保存目录（默认 `音乐\MP4转音频`，记忆上次选择）
- **添加文件的两种方式**：点「添加文件」走系统文件对话框（直接引用原文件，不复制）；把文件拖进页面则上传到 `%LOCALAPPDATA%\MP4toAudio\uploads\` 临时目录，移除/清空时自动清理。
- **试听不依赖本地声卡库**：后端用 FFmpeg 生成套好剪切与增益的 WAV，浏览器 `Audio` 元素循环播放，播放游标按 `audio.currentTime` 绘制。
- **刷新不丢列表**：页面 `F5` 后会从 `/api/items` 把服务端已有条目回读恢复。
- **单实例**：端口被占用时不再起第二个服务，直接打开已有页面；页面右上角「退出」按钮可停掉本地服务。

### 直接用

下载 Release 里的 `MP4toAudio-web.exe`，双击运行（会自动打开浏览器页面）。

命令行参数：

```bat
MP4转音频转换-网页版.exe --no-browser           :: 只起服务，不自动开浏览器
MP4转音频转换-网页版.exe --port 49780           :: 换端口
MP4转音频转换-网页版.exe --selftest "素材.mp4" out   :: 无界面全链路自检，写 out\selftest.txt
```

### 自己编译

```bat
cd web
cargo build --release                                    :: 产出 target\release\mp4-to-audio-web.exe (~0.69 MB)
python tools\add_icon.py target\release\mp4-to-audio-web.exe icons\app.ico
python tools\pack_web.py target\release\mp4-to-audio-web.exe ..\bin\ffmpeg.exe "dist\MP4转音频-web.exe"
```

`tools/make_shortcut.py` 可在桌面创建指向成品 exe 的快捷方式（图标显式指向独立 `app.ico`，不会出现「发送到→桌面快捷方式」在 exe 刚替换后显示白纸的问题）。

## Rust 单文件版（推荐）

`rust/` 目录是 Rust 重写版，用 `eframe/egui` 自绘界面（OpenGL，不经 WebView2），**FFmpeg 直接追加在 exe 尾部**，运行时释放到 `%LOCALAPPDATA%\MP4toAudio\ffmpeg.exe` 复用 —— 所以对外只有一个文件，拷到哪都能跑。

### 直接用

下载 Release 里的 `MP4转音频转换.exe`，双击运行。首次启动会把内嵌的 FFmpeg 释放到缓存目录（约 4 秒），之后启动 0.5 秒内完成。

支持把视频/音频文件拖进窗口，或命令行传入：

```bat
MP4转音频转换.exe "D:\素材\锁车声.mp4"
```

### 自己编译

需要 Rust 工具链（本仓库用 `x86_64-pc-windows-gnu` 目标，`-static` 静态链接，产物不依赖 MinGW 运行库）：

```bat
rustup default stable-x86_64-pc-windows-gnu
cd rust
cargo build --release                      :: 产出 target\release\mp4-to-audio.exe (~3.4 MB)
python tools\add_icon.py target\release\mp4-to-audio.exe icons\app.ico   :: 把绿色 EQ 图标写进 exe 资源段
python tools\pack.py target\release\mp4-to-audio.exe ..\bin\ffmpeg.exe "dist\MP4转音频转换.exe"
```

图标用 `icons/app.ico`（16/24/32/48/64/128/256 多尺寸），`tools/add_icon.py` 通过 Windows `UpdateResource` API 写入 exe 资源段——不需要 windres/gcc，也必须在 `pack.py` **之前**执行（否则追加的 ffmpeg 数据会被资源更新打乱）。`tools/create_shortcut.py` 可在桌面生成指向成品的快捷方式。

`tools/pack.py` 把 `ffmpeg.exe` 追加到程序末尾并写入 16 字节尾注（8 字节长度 + 8 字节标识 `MP4AF001`），输出体积极小的单文件 exe。

> GNU 目标编译时若报 `dlltool` / `as.exe` 找不到，需要把 MinGW 的 binutils 加入 PATH；也可以改用 `x86_64-pc-windows-msvc`（需装 Visual Studio Build Tools）。

### 无界面自检

```bat
MP4转音频转换.exe --selftest "素材.mp4" out      :: 探测/波形/试听 WAV/WMA/MP3 全链路，写 selftest.txt
MP4转音频转换.exe --audiotest "素材.mp4" out     :: 只测试听链路（PCM 解析 + 声卡输出）
```

## 快速开始（Python 版）

### 1. 准备 ffmpeg

转换依赖 ffmpeg，仓库不附带二进制（体积过大），需自行下载：

- 下载 <https://www.gyan.dev/ffmpeg/builds/> 的 `ffmpeg-release-essentials.zip`
- 解压后把 `bin\ffmpeg.exe`（建议连同 `ffprobe.exe`）放到本项目 `bin/` 目录下

> 也可以直接把 ffmpeg 装进系统 PATH，程序会优先用 `bin/` 下的版本。

### 2. 源码运行

```bat
pip install pywebview pywin32
python app.py
```

打开独立窗口。想用浏览器调试界面：

```bat
set UI_MODE=browser
python app.py
```

### 3. 打包成 exe

```bat
pip install pyinstaller
pyinstaller "MP4转WMA音频转换.spec" --noconfirm
```

产物在 `dist/MP4转WMA音频转换/`，双击 `MP4转WMA音频转换.exe` 运行（onedir 模式，比单文件启动快约 3 倍）。

## 技术要点

**Rust 版：**

- **单个 exe**：FFmpeg 以追加数据的形式内嵌（尾注 16 字节），运行时校验长度后释放到 `%LOCALAPPDATA%`，不写注册表、不装服务。
- **纯 Rust 试听**：不走音频解码库 —— ffmpeg 生成 44.1kHz/16bit 双声道 WAV 后，自写 RIFF 解析取出 PCM，喂给 `rodio::SamplesBuffer` 循环播放。这样不依赖任何解码器插件，也不会出现"解码器不可用"。
- **异步不卡界面**：探测、取波形峰值、生成试听、编码都在后台线程，结果用消息回传并主动唤醒重绘（egui 静止时不会自己刷新）。
- **进度真实**：`-progress pipe:1` 读 `out_time_us` 换算百分比，同时并发读 stderr 防止管道写满阻塞。
- **带内增益**：`-af volume=XdB`，与试听用的是同一条链路，听到什么就导出什么。
- **单实例**：绑定本地端口 49765 判定，重复启动时用 `FindWindowW` 找到已有窗口并前置。
- **静态链接**：`-static -static-libgcc`，`opt-level="s" + LTO + panic=abort + strip`，程序本体 3.4 MB。

**Python 版：**

- **零框架后端**：HTTP 层用标准库 `http.server`（`ThreadingHTTPServer`），不用 Flask —— 冷启动省掉约 0.6 秒导入时间。
- **启动优化**：跳过 `server_bind()` 里的反向 DNS 解析、直接 bind 端口判定"是否已在运行"，实测窗口 0.7s、完全就绪 1.5s。
- **单实例**：占用固定端口 8765，重复启动时唤醒已有窗口而不是再开一个。
- **试听**：`/api/preview` 支持 HTTP Range，浏览器音频元素可任意 seek；增益走 ffmpeg `volume` 滤镜实时生效。
- **波形**：前端 Canvas 绘制，按峰值归一化，安静的素材也能看清波形细节。
- **通道保持**：不加 `-ac 2`，跟随源文件声道数 —— 否则单声道素材转立体声会白掉 3dB。
- **格式分流**：`CODECS` 表把「格式」映射到编码器 / 容器 / 扩展名 / MIME —— WMA 走 `wmav2` + `-f asf`，MP3 走 `libmp3lame` + `-f mp3`，下载时的 `Content-Type` 也跟着变（`audio/x-ms-wma` / `audio/mpeg`）。
- **MP3 标签**：写入 ID3v2.3 的 `title`，车机和播放器上能显示正确曲名；导出前会把源文件已有的 `.mp4 / .wma` 等后缀剥掉，不会出现 `a.mp4.mp3` 这种名字。

## 目录结构

```
mp4-to-wma/
├─ web/                       # ★ 浏览器操作版 v1.3（30.0 MB 单文件）
│  ├─ src/main.rs             # 本地 HTTP 服务 + REST API + 转换队列 + 自检
│  ├─ src/engine.rs           # ffmpeg 调用：探测 / 波形峰值 / 试听 / 编码 / zstd 内嵌释放
│  ├─ ui/index.html           # 单文件网页 UI（内嵌 CSS/JS，原版布局与交互）
│  ├─ icons/app.ico           # 图标（同时用于 exe 资源与页面 favicon）
│  ├─ tools/pack_web.py       # zstd 压缩 ffmpeg 并追加进 exe
│  ├─ tools/add_icon.py       # 把 ico 写进 exe 资源段（打包前执行）
│  ├─ tools/make_shortcut.py  # 创建桌面快捷方式
│  └─ dist/                   # 单文件产物（已被 .gitignore 排除）
├─ rust/                      # ★ Rust 桌面版（推荐 · 无浏览器依赖）
│  ├─ src/main.rs             # 界面与交互（eframe/egui 自绘）
│  ├─ src/engine.rs           # ffmpeg 调用：探测 / 波形峰值 / 试听 / 编码 / 内嵌释放
│  ├─ src/icon.rs             # 运行时自绘窗口图标，免资源编译
│  ├─ tools/pack.py           # 把 ffmpeg 追加进 exe，产出单文件
│  ├─ tools/shot.py ui.py     # 界面自动化：截图 / 点击 / 拖拽 / 按键
│  └─ dist/                   # 单文件产物（已被 .gitignore 排除）
├─ app.py                     # Python 版主程序：HTTP 服务 + ffmpeg 调用 + 原生窗口
├─ app_flask_backup.py        # 早期 Flask 版本（备份，不再使用）
├─ templates/index.html       # 界面结构
├─ static/app.js              # 前端逻辑：上传 / 波形 / 选区 / 增益 / 转换
├─ static/style.css           # QQ 音乐风格样式
├─ app.ico  app_icon.png      # 图标
├─ bin/                       # 放 ffmpeg.exe（需自行下载，已被 .gitignore 排除）
├─ MP4转WMA音频转换.spec       # PyInstaller 打包配置
└─ 启动工具.bat                # 源码方式一键启动
```

## 使用提醒

- 锁车提示音属于**车外发声**，部分国家和地区对车辆外部提示音的音量、内容有法规或年检要求，自定义前请先确认当地规定与车辆保修条款。
- 素材请使用自己拥有版权或已获授权的声音，不要直接使用影视、音乐作品片段。
- 本工具只做本地文件转换，不上传任何素材到网络。

## 更新日志

**v1.3.0** — 新增**浏览器操作版**：界面改为浏览器页面，程序本体缩到 0.71 MB，FFmpeg 用 zstd 压缩内嵌，单文件从 103.9 MB 降到 **30.0 MB**；操作逻辑、界面布局、试听/微调/增益/批量转换与原版一致；拖拽文件上传、刷新恢复列表、单实例复用页面。

**v1.2.0** — Rust 重写为**单个 exe**（内嵌 FFmpeg，免安装零依赖，首帧 0.22 秒）；试听改为自带 PCM 解析（修复"音频解码器不可用"）；新增剪裁点 `◀ 0.1s / 0.1s ▶` 微调、波形边界线单独拖动、方向键微调；转换完成显示输出文件名。

**v1.1.0** — 新增 MP3 输出：底部「输出格式」可选 WMA（默认）/ MP3，编码器随格式自动切换；MP3 带 ID3 标题；默认保存目录改为 `音乐/MP4转音频`；修复纯中文文件名下载时变成 `.mp3` 的问题。

**v1.0.0** — 首个版本：MP4/视频提取音轨转 WMA、波形剪切、增益调节、试听预览、批量转换、原生窗口。

## License

MIT
