FilePreview
Copyright (C) 2026 FilePreview contributors

本程序是自由软件：你可以依据自由软件基金会发布的 GNU 通用公共许可证
（第 3 版，或你选择的任何更新版本）的条款重新分发和/或修改它。
本程序分发时希望它有用，但不提供任何担保，甚至不包括适销性或特定用途
适用性的默示担保。详见 GNU 通用公共许可证。

你应该已经随本程序收到一份 GNU 通用公共许可证副本（见 LICENSE）；
如果没有，见 <https://www.gnu.org/licenses/>。

---

## 与上游项目的关系

FilePreview 是 **QLRust / QuickLook-R**（<https://github.com/Lovepeace-art/QuickLook-R>，
Copyright (C) 2026 QLRust contributors，GPL-3.0-or-later）的衍生改造版，改造内容：

- 移除常驻后台能力：全局键盘/鼠标钩子、系统托盘、单实例互斥体与 IPC 转发、开机自启、自动更新；
- 新增一次性命令行入口 `FilePreview.exe <文件路径> [--pin] [--top]`，窗口关闭即进程退出；
- 保留上游全部原生渲染器（图片、PDF、Office、文本/代码、Markdown、SVG、HTML、EPUB、表格、压缩包、
  文件夹、音频、视频）及预览窗口的布局、绘制、缩放、翻页等交互逻辑；
- 更名并清理过时的开发文档与用户文案。

QLRust 是**独立重写**：代码不是从 QuickLook 拷贝的，但以下方面大量参考了
[QuickLook](https://github.com/QL-Win/QuickLook)（作者 Paddy Xu，GPL-3.0）：

- 交互契约：空格/Esc 预览开关语义、顶栏按钮的含义；
- 便携目录布局（`portable.lock` + `UserData\`）与插件语义；
- 系统预览处理器的接入方式（`IPreviewHandler`）。

按 GPL 的口径，本衍生作品整体沿用 **GPL-3.0-or-later**。

## 第三方组件

| 组件 | 许可 | 用法 |
|---|---|---|
| PDFium | BSD-3-Clause | **可选**：运行时动态加载 `pdfium.dll`，本仓库不分发该 DLL |
| libmpv / mpv | GPL-2.0-or-later（或 LGPL-2.1-or-later 构建） | **可选**：运行时动态加载 `libmpv-2.dll`，本仓库不分发该 DLL |
| Rust 标准库与 `windows` crate | MIT / Apache-2.0 | 编译期依赖 |
| 其余 Rust 依赖（见 Cargo.lock） | MIT / Apache-2.0 等 | 编译期静态链接 |

`windows` crate 为 MIT 或 Apache-2.0 双许可；本项目按其条款使用。

## 素材

`docs/screenshots/` 下的截图为本项目及其上游的预览窗口与测试文件；`assets/` 下的图标与资源文件随项目按 GPL-3.0-or-later 分发。
