# FilePreview

**一条命令，预览任意文件；关窗即退，不留后台。**

`FilePreview.exe` 是一个 Windows 命令行驱动的**一次性文件预览工具**：传入一个文件路径，弹出原生预览窗口，窗口关闭后进程立即退出。无全局热键、无系统托盘、无双实例锁、无常驻后台，方便被脚本、启动器、效率工具（如不忙盒子）或批处理直接调用。

基于 [QLRust / QuickLook-R](https://github.com/Lovepeace-art/QuickLook-R) 改造，保留其全部原生渲染能力，整体使用 **GPL-3.0-or-later** 许可证（见 [LICENSE](LICENSE) 与 [NOTICE.md](NOTICE.md)）。

## 命令行速览

```powershell
# 预览单个文件（关闭窗口后进程退出）
FilePreview.exe "D:\docs\report.pdf"

# 置顶显示
FilePreview.exe "D:\photos\cover.jpg" --top

# 固定窗口：防止 Esc / 空格误关（顶栏 × 仍可关闭）
FilePreview.exe "D:\docs\contract.docx" --pin

# 查看帮助 / 版本（在 cmd / PowerShell 中直接输出到终端）
FilePreview.exe -h
FilePreview.exe -v
```

| 参数 | 说明 |
|---|---|
| `<文件路径>` | **必需**，且只接受单个路径（文件、文件夹、压缩包均可）。相对路径会按调用方当前目录转为绝对路径 |
| `--pin` | 固定窗口：映射到「阻止关闭」能力，Esc / 空格不会误关，顶栏 × 仍可关闭 |
| `--top` | 强制窗口始终置顶（覆盖配置里的 `topmost`） |
| `-h`, `--help` | 显示帮助；有父控制台时直接打印到终端，否则写日志 |
| `-v`, `--version` | 显示版本；有父控制台时直接打印到终端，否则写日志 |

### 退出码（可直接用于脚本判断）

| 退出码 | 含义 |
|---:|---|
| `0` | 正常结束（预览窗口被关闭 / 显示帮助 / 显示版本） |
| `2` | 参数错误（缺少路径、未知开关、一次传入多个路径） |
| `3` | 文件不存在或无法访问 |
| `4` | 不支持的格式 |
| `5` | 窗口创建失败 |
| `6` | 预览未能显示 |

### 命令行行为约定

- **启动即预览，窗口关闭即退出**：进程不会常驻，不监听全局按键，不驻留托盘；`Esc`（窗口激活后）、顶栏 ×、Alt+F4 / `WM_CLOSE` 都会结束进程。
- **一次一个文件**：多文件由外部脚本循环调用；没有单实例锁与 IPC 转发，连续快速启动多个实例互不阻塞。
- **纯命令行错误反馈**：无参数 / 非法参数 / 文件不存在 / 格式不支持时，不弹任何窗口，向终端打印一行错误（有控制台时），并以非零码退出。
- **日志可追溯**：本程序是 GUI 子系统（不会闪黑色控制台窗口），启动参数、选中的渲染器、错误原因、退出码统一追加写入 `%TEMP%\FilePreview.log`。
- **可脚本化循环示例**：

```powershell
# 逐个预览目录下的 PDF（每个窗口关闭后才打开下一个）
Get-ChildItem .\docs\*.pdf | ForEach-Object {
    Start-Process -FilePath .\FilePreview.exe -ArgumentList ('"' + $_.FullName + '"') -Wait
}

# 根据退出码决定后续动作
& .\FilePreview.exe "D:\work\demo.mp4"
if ($LASTEXITCODE -ne 0) { Write-Warning "预览失败，退出码 $LASTEXITCODE" }
```

## 支持的格式

全部为内置渲染，**预览 Office / PDF 不需要安装 Office**；仅 ODF、老式 `.doc/.ppt` 等少数格式走系统 `IPreviewHandler`。

| 类别 | 扩展名 / 说明 |
|---|---|
| 图片 | `png jpg jpeg jpe jfif gif bmp dib webp tif tiff ico cur psd psb` |
| PDF | `pdf`（多页连续纵向滚动、翻页键、页码框跳页、书签目录） |
| 文本 / 日志 / 配置 | `txt text log nfo me rst ini cfg conf config toml yaml yml json jsonc json5 xml properties env` 等 |
| 源代码 | 常见语言源码与脚本（等宽字体 + 行号 + 语法着色） |
| Markdown | `md markdown mdown mkd mkdn` |
| SVG | `svg svgz` |
| HTML / EPUB | `html htm xhtml shtml epub` |
| 表格 | `xlsx xlsm xltx xltm xls`（原生网格，滚动 / 选格 / 公式缓存值 / 条件格式） |
| 文档 | `docx docm dotx dotm`（原生分页 + 连续纵向滚动） |
| 演示文稿 | `pptx pptm potx potm ppsx ppsm`（原生分页 + 连续滚动） |
| 压缩包 | `zip cbz jar war`（目录树、展开、滚动） |
| 文件夹 | 传入文件夹路径即可（单层列表 + 懒加载子目录 + 系统图标 + 底栏计数/总大小；盘符根目录不接） |
| 音频 | `wav mp3 m4a aac flac ogg oga opus wma aif aiff mid midi`（播放条、点击进度定位） |
| 视频 | `mp4 m4v mov avi wmv webm mkv mpg mpeg ts m2ts 3gp`（内嵌 libmpv，含声音） |
| 系统保真 / 插件 | ODF（`odt ods odp`）、老式 `doc`/`ppt`、`xps`、`rtf` 等走系统 `IPreviewHandler`；插件扩展字体（`ttf otf ttc otc`）、WIC 现代图片 + RAW、`tar` 等 |

## 运行时文件（按需准备）

```
FilePreview.exe                 主程序（约 4.5 MB）
pdfium.dll                      PDF 渲染（可选；缺了不能看 PDF）
libmpv-2.dll                    视频解码/渲染/音频（可选；缺了不能看视频）
libgcc_s_seh-1.dll              libmpv-2.dll 的 MinGW 运行库依赖
libwinpthread-1.dll             libmpv-2.dll 的 MinGW 运行库依赖
plugins\qlr_plugin_*.dll         可选插件（字体 / WIC 图片 / 文本与 Office 保真等）
```

缺失 `pdfium.dll` 时 PDF 会明确报错；缺失 `libmpv-2.dll` 或其运行库时视频会明确报错（不回退到无声旧后端）。本仓库不附带这些二进制运行库，请从上游 Release 或自备。

## 预览交互

- 窗口显示不抢焦点；点击窗口后可交互（`Esc` 关闭、方向键/翻页键、空格播放/暂停音视频）。
- 鼠标悬停在预览窗上时可直接滚轮：文本/表格/压缩包/文件夹滚动，PDF/docx/pptx 连续纵向滚动，图片/视频滚轮缩放。
- 顶栏按钮：阻止关闭（`--pin` 同效）、在其他应用打开、关闭；PDF / 文档带页码框。
- 文本/代码支持鼠标选中复制；表格支持点选单元格复制；音频/视频支持进度条点击定位。

## 从源码构建

需要 Rust 1.85+（Windows x64 MSVC 工具链）：

```powershell
cargo build --release          # 产物：target\release\FilePreview.exe
cargo test --workspace
```

> 跑单测前建议把 `TEMP`/`TMP` 指到可写目录（例如 `target\test-temp`）。

## 项目结构

| 目录 | 职责 |
|---|---|
| `crates/qlr-app/` | 可执行程序：命令行入口、窗口过程、预览会话与编排（内部 crate 前缀沿用上游 `qlr-`） |
| `crates/qlr-core/` | 纯逻辑：配置、路径、日志、格式注册表、插件清单（零 `windows` 依赖） |
| `crates/qlr-platform/` | Win32 / COM / GDI / DirectComposition / 音频 / libmpv / 系统预览处理器封装 |
| `crates/qlr-render/` | 解码与排版：图片、PDF、文本/代码、Markdown、HTML、SVG、表格、docx、pptx、压缩包 |
| `crates/qlr-plugin-*/` | 插件 ABI 与随包插件（字体、文本格式、WIC 图片、Office 保真等） |

## 许可证与上游

本项目是 [QLRust / QuickLook-R](https://github.com/Lovepeace-art/QuickLook-R) 的衍生改造版（移除常驻服务层并改为一次性命令行入口），沿用 **GPL-3.0-or-later**；交互范式与部分行为契约参考 [QuickLook](https://github.com/QL-Win/QuickLook)（Paddy Xu，GPL-3.0）。详见 [LICENSE](LICENSE) 与 [NOTICE.md](NOTICE.md)。


