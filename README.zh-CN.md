# IrisPick

[English](README.md)

IrisPick 是一款适用于 Windows、macOS 26+ 和 Linux（Wayland 和 X11）的截图、标注与 OCR 工具。它常驻系统托盘或菜单栏，在你要截取的显示器上打开覆盖层，让你无需打开其他应用即可裁剪、标记、从图片中提取文字，或将截图变成悬浮贴图。

## 核心优势

### 快速连续截图

IrisPick 专为连续多次截图而设计。它默认在托盘空闲，并在后台尽可能提前准备，让首次截图也能快速响应。

关闭覆盖层后，IrisPick 默认将渲染环境保持热状态 30 秒，Windows 上还会保留捕获会话，因此下一次截图可以跳过大部分启动工作。热状态窗口开始几秒后，会释放大型 GPU 缓冲区和纹理以降低内存占用。热状态窗口到期后，捕获会话关闭，剩余 GPU 内存最迟在五分钟后释放。相关时长均可调整，你可以在更快的连续截图与更低的资源占用之间自行选择。

### HDR 捕获与实时曲线

收到 HDR 截图时，按 `H` 或点击滑块按钮，可以实时调整 HDR 转 SDR 曲线并保存预设。即使显示器已启用 HDR，桌面也可能提供 SDR 截图，此时工具栏会隐藏曲线按钮。

默认设置会保留 SDR 内容的原色，复制和保存的图像均为标准 sRGB。Windows、系统报告 EDR 大于 1.0 的 Mac（已在 Apple Silicon 上验证）和[部分 Wayland 桌面](docs/linux.md#capture-and-color)支持 HDR 捕获。

### 本地 OCR，直接作用在截图上

OCR 完全在你的设备上运行，使用本地 PP-OCRv6 模型。OCR 本身无需账号或网络连接，模型已包含在发布下载包中。应用运行时的唯一联网行为是查询 GitHub 发布页以检查更新。

识别完成后，截图中的识别行会出现蓝色框。拖动可选择字符，双击可选择单词，三击可选择整行。在框内右键可复制选中文本或全选所有识别文本。选择文本期间 OCR 按钮会保持激活，行内框和结果窗口都提供复制控件。OCR 框和高亮仅用于预览，不会绘制到导出的图像中。切换到其他工具会移除 OCR 覆盖层，同时保留当前截图选区。

### 标注、元素检测与贴图

覆盖层提供矩形、椭圆、聚光灯、箭头、折线、画笔、高亮笔、文本、序号、马赛克、模糊、纯色填充和橡皮擦，并支持撤销/重做、移动或调整标注大小，以及放大镜/取色器。截图区域还可固定为悬浮贴图窗口，支持缩放、透明度、鼠标穿透、图像编辑和保存。

覆盖层还支持窗口和 UI 元素检测：将鼠标悬停在窗口或控件上并点击即可截取。在 macOS 上，需要为该功能授予辅助功能权限。

## 快速开始

安装 IrisPick 最简单的方式是从 [GitHub Releases](https://github.com/ryans233/IrisPick/releases/latest) 下载构建版本。

- **Windows：** 下载 `IrisPick-<version>-windows-x64.zip`，解压后运行 `irispick.exe`。IrisPick 常驻系统托盘。按 `F1` 截取光标所在显示器。
- **macOS 26+：** 下载 `IrisPick-<version>-macos-*.dmg`，打开后把 `IrisPick.app` 拖入应用程序文件夹。首次截图时 macOS 会请求屏幕录制权限；窗口检测还会请求辅助功能权限。菜单栏项会显示 IrisPick；按 `⌥⇧1` 截取光标所在显示器。发布版本使用临时签名，macOS 可能会要求确认打开应用。
- **Linux** 支持 Wayland 和 X11（x86_64、aarch64）。可安装对应架构的 `.deb` 或 `.rpm` 包，也可解压 `.tar.gz` 后运行 `./install-linux.sh`；仓库同时提供 Flatpak 清单。启动 `irispick` 后按 `Alt+Shift+1` 截图。桌面权限、手动绑定快捷键、Flatpak、NixOS 与 Arch Linux 安装方式见 [Linux 指南](docs/linux.md)。

`Esc` 关闭覆盖层并使 IrisPick 返回托盘。OCR 模型随发布包提供，无需单独下载或配置。

从源码构建请参阅 [docs/building.md](docs/building.md)；使用发布版本无需 Rust 工具链。

## 文档

- [使用说明](docs/usage.md)：热键、覆盖层工具、OCR、曲线面板、贴图与元素检测
- [设置](docs/settings.md)：全部设置、保存模板与环境变量
- [常见问题](docs/faq.md)：权限、OCR 模型、HDR、渲染器与故障排除
- [构建](docs/building.md)：源码构建、发布打包、macOS 签名与权限
- [架构](docs/architecture.md)：模块边界、渲染器、HDR 管线、热缓存与 OCR 内部实现
- [诊断](docs/diagnostics.md)：命令行探测、日志与后端对比
- [更新日志](CHANGELOG.md)：版本变更历史
- [Linux 功能支持矩阵（英文）](docs/linux.md#window-manager-support-matrix)和[安装指南](docs/linux.md#installation)
- [致谢](CREDIT.md)：第三方组件

## 许可证

IrisPick 以 MIT 许可证发布。许可证文本见 [LICENSE](LICENSE)，第三方组件声明见 [CREDIT.md](CREDIT.md)。
