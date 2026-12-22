# 更新日志（CHANGELOG）

## 1.0.0（2026-12-22）— FilePreview 首个版本

基于 QLRust / QuickLook-R 1.15.17 改造为**命令行驱动的一次性文件预览工具**。

### 新增 / 改造

- 项目更名为 **FilePreview**（可执行文件 `FilePreview.exe`，日志 `%TEMP%\FilePreview.log`，数据目录 `%LOCALAPPDATA%\FilePreview`）。
- 新命令行入口：`FilePreview.exe <文件路径> [--pin] [--top]`。
  - 启动即预览指定文件，关闭预览窗口（顶栏 × / Esc / Alt+F4 / WM_CLOSE）后进程退出。
  - 无参数、未知开关、多路径、文件不存在、格式不支持：写日志后非零退出，不弹窗。
  - 退出码：`0` 正常、`2` 参数错误、`3` 文件不可访问、`4` 不支持格式、`5` 窗口创建失败、`6` 预览失败。
  - `--pin` 映射到现有「阻止关闭」；`--top` 强制窗口始终置顶。
- 日志固定追加到 `%TEMP%\FilePreview.log`，记录启动参数、选中渲染器、错误原因、退出码。
- 清理过时的常驻版文档、开发脚本与旧品牌文案，重写 README / NOTICE / CHANGELOG。

### 移除 / 停用

- 全局键盘/鼠标钩子（`WH_KEYBOARD_LL` / `WH_MOUSE_LL`）、系统托盘与菜单。
- 单实例互斥体、`WM_COPYDATA` 转发与 IPC 请求队列处理（一次性模式忽略外部转交）。
- 开机自启同步、后台自动更新检查、跟随资源管理器选中项、按选中项投机预热、全局 Ctrl+C 系统热键。
- 对比模式/锁窗口（顶栏锁按钮在一次性模式下停用）。

### 保留

- 全部原生渲染器与格式检测：图片（含 PSD/PSB）、PDF、文本/源码、Markdown、SVG、HTML、EPUB、表格（xlsx/xls）、
  文档（docx 等）、演示文稿（pptx 等）、压缩包（zip/cbz/jar/war）、文件夹、音频、视频（内嵌 libmpv）。
- 预览窗口布局、绘制、缩放、拖边改大小、翻页/连续滚动、目录、表格点选、文本选中复制等交互。
- 插件 ABI（`ABI_VERSION = 1`）与随包插件。

### 修复

- 一次性模式下补齐 PDF 多页滚动所需的页渲染线程（`spawn_prewarm_worker`），并在页缓存完成后通知 UI 重绘。
- 视频播放所需的 libmpv 运行时依赖（`libgcc_s_seh-1.dll`、`libwinpthread-1.dll`）说明写入 README。
