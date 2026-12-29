# IrisPick

[English](README.md)

IrisPick 是一款适用于 Windows、macOS 26+ 和 Linux (Wayland) 的截图、标注与 OCR 工具。它常驻系统托盘或菜单栏，在你要截取的显示器上打开覆盖层，让你无需打开其他应用即可裁剪、标记、从图片中提取文字，或将截图变成悬浮贴图。

## 核心优势

### 快速连续截图

IrisPick 专为连续多次截图而设计。它默认在托盘空闲，并在后台尽可能提前准备，让首次截图也能快速响应。

关闭覆盖层后，IrisPick 默认将渲染环境保持热状态 30 秒，Windows 上还会保留捕获会话，因此下一次截图可以跳过大部分启动工作。热状态窗口开始几秒后，会释放大型 GPU 缓冲区和纹理以降低内存占用。热状态窗口到期后，捕获会话关闭，剩余 GPU 内存最迟在五分钟后释放。相关时长均可调整，你可以在更快的连续截图与更低的资源占用之间自行选择。

### HDR 捕获与实时曲线

在 HDR 显示器上，IrisPick 会捕获完整 HDR 范围，并将其转换为标准图像用于覆盖层显示和导出。按 `H` 或点击滑块按钮，可在冻结的截图上打开 HDR 曲线面板：调整纸白、峰值亮度、曝光、高光拐点/肩部、暗部趾部和对比度。预览会实时更新，曲线也可以保存并在后续截图中重新加载。

默认设置不会改变 SDR 内容——普通白色仍保持白色——所有复制或保存的图像均为标准 sRGB 文件。HDR 捕获在 Windows 和 Apple Silicon Mac 上可用。

### 本地 OCR，直接作用在截图上

OCR 完全在你的设备上运行，使用本地 PP-OCRv6 模型。无需账号或网络连接，模型已包含在发布下载包中。

识别完成后，截图中的识别行会出现蓝色框。拖动可选择字符，双击可选择单词，三击可选择整行。在框内右键可复制选中文本或全选所有识别文本。选择文本期间 OCR 按钮会保持激活，行内框和结果窗口都提供复制控件。OCR 框和高亮仅用于预览，不会绘制到导出的图像中。切换到其他工具会移除 OCR 覆盖层，同时保留当前截图选区。

### 标注、元素检测与贴图

覆盖层提供矩形、椭圆、聚光灯、箭头、折线、画笔、高亮笔、文本、序号、马赛克、模糊、纯色填充和橡皮擦，并支持撤销/重做、移动或调整标注大小，以及放大镜/取色器。截图区域还可固定为悬浮贴图窗口，支持缩放、透明度、鼠标穿透、图像编辑和保存。

覆盖层还支持窗口和 UI 元素检测：将鼠标悬停在窗口或控件上并点击即可截取。在 macOS 上，需要为该功能授予辅助功能权限。

## 快速开始

安装 IrisPick 最简单的方式是从 [GitHub Releases](https://github.com/ryans233/IrisPick/releases/latest) 下载构建版本。

- **Windows：** 下载 `IrisPick-<version>-windows-x64.zip`，解压后运行 `irispick.exe`。IrisPick 常驻系统托盘。按 `F1` 截取光标所在显示器。
- **macOS 26+：** 下载 `IrisPick-<version>-macos-*.dmg`，打开后把 `IrisPick.app` 拖入应用程序文件夹。首次截图时 macOS 会请求屏幕录制权限；窗口检测还会请求辅助功能权限。菜单栏项会显示 IrisPick；按 `⌥⇧1` 截取光标所在显示器。发布版本使用临时签名，macOS 可能会要求确认打开应用。

- **Linux (Wayland)：** 可通过 Nix Flake（`homeManagerModules.default`）、Arch Linux `packaging/aur/PKGBUILD` 或本地用户安装脚本 `scripts/install-linux.sh` 安装，详见下方 [Linux (Wayland) 使用指南](#linux-wayland-使用指南) 和 [docs/linux.md](docs/linux.md)。

`Esc` 关闭覆盖层并使 IrisPick 返回托盘。OCR 模型随发布包提供，无需单独下载或配置。

从源码构建请参阅 [docs/building.md](docs/building.md)；使用发布版本无需 Rust 工具链。

## Linux (Wayland) 使用指南

IrisPick 会自动检测当前运行的合成器/WM，并启用对应的原生增强功能。可在 **设置 → 系统 → 诊断**（或运行 `irispick --diagnostics-probe`）中查看检测到的平台、会话、合成器、检测依据以及各项功能的启用/降级状态。

| WM | 抓屏协议 | 零拷贝 | 活动屏幕 / 光标 | 元素框选 | 贴图自动浮动与定位 |
| --- | --- | --- | --- | --- | --- |
| **Niri** | `ext-image-copy-capture-v1` | Vulkan DMA-BUF | `FocusedOutput`（仅屏幕） | 滚动布局窗口（新版 Niri） | 自动浮动 + 精准移动 |
| **Hyprland** | `wlr-screencopy` | Vulkan DMA-BUF | `j/cursorpos` | 窗口 + Layer | `windowrulev2` + 移动 |
| **Sway** | `ext` / `wlr-screencopy` | Vulkan DMA-BUF | `GET_OUTPUTS`（仅屏幕） | 窗口 + 分屏容器 | `for_window` + 逻辑坐标移动 |
| **KWin (KDE)** | `ScreenShot2` → Portal | Portal 回退 | KWin 脚本光标 | 当前桌面/活动窗口 | `keepAbove` / 移动 |
| **其他 Wayland** | `xdg-desktop-portal` | CPU 回退 | 主屏幕 | 手动框选 | 依赖用户窗口规则 |

- **仅支持 Wayland：** 不支持纯 X11 会话。portal ScreenCast 抓屏使用原生 PipeWire（GStreamer `pipewiresrc` 仅作兜底）；全局快捷键需要 `GlobalShortcuts` portal 后端（GNOME、KDE Plasma），其他合成器请在合成器配置中绑定按键。详见 [docs/linux.md](docs/linux.md)。
- **NixOS（Home Manager）：** 引入 `inputs.irispick.homeManagerModules.default` 并设置 `services.irispick.enable = true;`，即可安装自包含包（内置 PP-OCRv6 模型、`.desktop` 和图标）并在 `graphical-session.target` 下常驻用户态 `systemd` 服务。
- **Arch Linux（AUR / `makepkg`）：** 执行 `cd packaging/aur && makepkg -si`，然后启用用户服务 `systemctl --user enable --now irispick.service`。
- **快捷键触发：** 在 WM 配置中绑定 `irispick`（通过 `$XDG_RUNTIME_DIR/irispick.sock` 热唤醒守护进程），或向 socket 发送 `pin-clipboard` / `restore-pin` / `toggle-pins` / `settings`。各 WM 配置片段见 [docs/linux.md](docs/linux.md)。

## 文档

- [使用说明](docs/usage.md)：热键、覆盖层工具、OCR、曲线面板、贴图与元素检测
- [设置](docs/settings.md)：全部设置、保存模板与环境变量
- [常见问题](docs/faq.md)：权限、OCR 模型、HDR、渲染器与故障排除
- [构建](docs/building.md)：源码构建、发布打包、macOS 签名与权限
- [架构](docs/architecture.md)：模块边界、渲染器、HDR 管线、热缓存与 OCR 内部实现
- [诊断](docs/diagnostics.md)：命令行探测、日志与后端对比
- [Linux 与 Wayland](docs/linux.md)：WM 适配矩阵、NixOS/Arch 安装、systemd 服务与快捷键配置
- [致谢](CREDIT.md)：第三方组件

## 许可证

IrisPick 以 MIT 许可证发布。许可证文本见 [LICENSE](LICENSE)，第三方组件声明见 [CREDIT.md](CREDIT.md)。
