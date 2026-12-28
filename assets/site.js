(() => {
  "use strict";

  const root = document.documentElement;
  root.classList.add("js");

  const lang = root.lang.toLowerCase().startsWith("zh") ? "zh" : "en";
  const os = detectOS();
  const isMac = os === "macos" || os === "other" && /Mac/i.test(navigator.platform || "");
  const modLabel = isMac ? "⌘" : "Ctrl+";

  function detectOS() {
    const platform = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent || "";
    const ua = navigator.userAgent || "";
    const isTouchMac = /Mac/i.test(platform) && navigator.maxTouchPoints > 1;
    if (/Win/i.test(platform)) return "windows";
    if (/Mac/i.test(platform) && !isTouchMac) return "macos";
    if (/Linux/i.test(platform) && !/Android/i.test(ua)) return "linux";
    return "other";
  }

  const COPY = {
    zh: {
      mod: modLabel,
      tools: {
        select: "选择工具",
        rect: "矩形",
        ellipse: "椭圆",
        spotlight: "聚光灯",
        arrow: "箭头",
        polyline: "折线",
        pen: "画笔",
        highlighter: "高亮笔",
        text: "文本",
        number: "序号",
        mosaic: "马赛克",
        blur: "模糊",
        eraser: "橡皮擦",
        ocr: "OCR 文字识别",
      },
      tooltips: {
        select: "选择工具 (1)",
        geometry: "矩形 / 椭圆 / 聚光灯 (2 循环)",
        arrow: "箭头 / 折线 (3 循环)",
        pencil: "画笔 / 高亮笔 (4 循环)",
        text: "文本 (5)",
        number: "序号 (6)",
        privacy: "马赛克 / 模糊 (7 循环)",
        eraser: "橡皮擦 (8)",
        undo: "撤销 ({mod}Z)",
        redo: "重做 ({mod}Shift+Z)",
        clear: "清除全部标注",
        hdr: "HDR → SDR 曲线（实时预览）(H)",
        ocr: "OCR 文字识别 (O)",
        pin: "将选区贴到屏幕上 (T)",
        copy: "复制图像并退出 ({mod}C)",
        save: "保存并退出 ({mod}S)",
        "quick-save": "快速保存并退出 ({mod}Shift+S)",
        close: "关闭 (Esc)",
      },
      style: {
        shape: "形状",
        rect: "矩形",
        ellipse: "椭圆",
        fill: "填充",
        lineStyle: "线型",
        width: "线宽",
        corner: "圆角",
        opacity: "透明度",
        color: "颜色",
        colorName: "颜色",
        customColor: "自定义颜色",
        lineStyles: { solid: "实线", dashed: "虚线", dotted: "点线", dashdot: "点划线", dashdotdot: "双点划线", wave: "波浪" },
        arrowKind: "箭头样式",
        arrowKinds: {
          straight: "直箭头",
          line: "线条箭头",
          solid: "实心箭头",
          outline: "箭头描边",
          filled: "箭头填充",
          dimensionLine: "尺寸线",
          dimensionArrow: "尺寸箭头",
        },
        double: "双向",
        curve: "曲线",
        end: "端点",
        ends: { none: "无", arrow: "箭头", dot: "圆点", diamond: "菱形", slash: "斜线", cross: "十字" },
        smooth: "平滑",
        highlightMode: "模式",
        lineMode: "直线",
        rectMode: "矩形",
        blend: "混合",
        blends: { multiply: "正片叠底", translucent: "半透明" },
        bold: "粗体",
        italic: "斜体",
        stroke: "描边",
        background: "背景",
        font: "字体",
        fonts: { sans: "无衬线", serif: "衬线", mono: "等宽" },
        fontSize: "字号",
        wrap: "换行",
        wraps: { none: "不换行", anywhere: "任意位置", word: "按词或任意位置" },
        form: "编号格式",
        forms: { arabic: "阿拉伯数字", roman: "罗马数字", lowerLetter: "小写字母", upperLetter: "大写字母", chinese: "中文数字" },
        numberStyle: "编号样式",
        numberStyles: { filled: "实心圆", stroked: "描边圆", hollow: "空心圆", text: "纯文字", rounded: "圆角方框" },
        size: "大小",
        next: "下一个",
        privacyMode: "效果",
        privacyModes: { mosaic: "马赛克", blur: "模糊", solid: "纯色填充" },
        brush: "画笔",
        strength: "强度",
        brushWidth: "笔刷宽度",
        eraserWidth: "笔刷宽度",
        clearAll: "清空全部",
      },
      hdr: {
        title: "HDR → SDR 曲线",
        note: "拖动滑杆会实时重新映射整张截图；页面为视觉近似，应用内由 CPU 与 GPU 使用同一条色调曲线。",
        labels: {
          paper: "纸白 (nits)",
          peak: "峰值 (nits)",
          exposure: "曝光",
          knee: "高光拐点",
          shoulder: "肩部软度",
          toe: "暗部趾部",
          contrast: "对比度",
        },
        save: "保存",
        load: "加载",
        reset: "重置",
        ok: "确定",
        cancel: "取消",
        namePlaceholder: "预设名称",
        saved: "已保存预设：{name}.json（演示）",
        loaded: "已加载预设：{name}",
        resetStatus: "已恢复应用曲线",
        noName: "请输入预设名称",
        appDefault: "app（应用默认）",
        white: "White = {white} nits · ×{ratio}",
      },
      ocr: {
        title: "OCR 识别结果",
        hint: "可在文本框中选择后复制，或一键复制全部。",
        copySelection: "复制选中",
        copyAll: "复制全部",
        close: "关闭",
        copiedSelection: "已复制选中内容",
        copiedAll: "已复制全部内容",
        copyFail: "复制失败：浏览器阻止了剪贴板访问",
        noSelection: "请先选中要复制的文字",
        menuCopy: "复制",
        menuSelectAll: "全选",
        toastCopied: "已复制选中内容",
      },
      qr: {
        title: "二维码",
        hint: "点击蓝点打开解码内容；可在文本框中选中复制，或一次复制全部。",
        copySelection: "复制选中",
        copyAll: "复制全部",
        close: "关闭",
        copiedSelection: "已复制选中内容",
        copiedAll: "已复制全部内容",
        copyFail: "复制失败：浏览器阻止了剪贴板访问",
        noSelection: "请先选中要复制的文字",
        marker: "打开二维码结果",
        markerTip: "二维码 · 点击查看",
        toastCopied: "已复制二维码内容",
      },
      pin: {
        menu: {
          copyImage: "复制图片 ({mod}C)",
          saveImage: "保存图片 ({mod}S)",
          copyOriginal: "复制原始图像",
          saveOriginal: "保存原始图像",
          thumbnail: "缩略图模式 (R)",
          thumbnailExit: "退出缩略图模式 (R)",
          brightnessUp: "亮度 +10% (7)",
          brightnessDown: "亮度 -10% (8)",
          restore: "恢复原图 (0)",
          resetZoom: "重置缩放到 100%",
          unpin: "取消置顶 (T)",
          pin: "置顶 (T)",
          unlock: "解锁 (L)",
          lock: "锁定 (L)",
          exitPassthrough: "退出鼠标穿透 (P)",
          passthrough: "鼠标穿透 (P)",
          opacityDown: "不透明度 −",
          opacityUp: "不透明度 +",
          close: "关闭",
        },
        current: "当前 {percent}%",
        bar: "鼠标穿透",
        exitBar: "退出鼠标穿透",
        statuses: {
          copiedImage: "已复制图像",
          savedImage: "已保存图像",
          copiedOriginal: "已复制原始图像",
          savedOriginal: "已保存原始图像",
          thumbnailOn: "缩略图模式：右键框选区域（演示）",
          thumbnailOff: "已退出缩略图模式",
          brightnessUp: "亮度 +10%",
          brightnessDown: "亮度 −10%",
          restored: "已恢复原图",
          zoomReset: "已还原 100% 缩放",
          pinned: "已置顶",
          unpinned: "取消置顶",
          locked: "已锁定",
          unlocked: "已解锁",
          passOn: "鼠标穿透（按 P 退出）",
          passOff: "已退出鼠标穿透",
          opacity: "不透明度 {percent}%",
          zoom: "缩放 {percent}%",
        },
      },
      hints: {
        title: "快捷键",
        close: "关闭快捷键提示",
        items: [
          ["1", "选择工具"],
          ["2", "矩形 / 椭圆 / 聚光灯（循环）"],
          ["3", "箭头 / 折线（循环）"],
          ["4", "画笔 / 高亮笔（循环）"],
          ["5", "文本"],
          ["6", "序号"],
          ["7", "马赛克 / 模糊（循环）"],
          ["8", "橡皮擦"],
          ["H", "HDR 曲线面板"],
          ["O", "OCR 文字识别"],
          ["T", "贴图"],
          ["Esc", "取消 / 退出"],
        ],
      },
      tour: {
        eyebrow: "正在试用",
        tools: {
          select: { title: "选择工具（1）", hint: "拖动选区移动，拖四边手柄缩放；点击二维码上的蓝色圆点查看结果。在选区外拖动可重新框选，工具栏图标可右键或点角标打开分组菜单。" },
          rect: { title: "矩形（2 循环）", hint: "在选区内拖动绘制；在工具栏样式行改颜色、线宽、圆角与透明度。右键形状按钮可切到椭圆或聚光灯。" },
          ellipse: { title: "椭圆（2 循环）", hint: "在选区内拖动绘制椭圆；样式行可调颜色、线宽、圆角与透明度。" },
          spotlight: { title: "聚光灯（2 循环）", hint: "拖动绘制聚光窗口；样式行可调矩形/椭圆、暗度、描边与圆角。" },
          arrow: { title: "箭头（3 循环）", hint: "在选区内拖动绘制；样式行可调 7 种箭头样式、线型、粗细与颜色。" },
          polyline: { title: "折线（3 循环）", hint: "依次点击加点，双击或 Enter 完成；样式行可调曲线、填充与端点。" },
          pen: { title: "画笔（4 循环）", hint: "按住拖动绘制自由线条；样式行可调线型、线宽、平滑与颜色。" },
          highlighter: { title: "高亮笔（4 循环）", hint: "拖动绘制高亮线或矩形；样式行可调混合模式、宽度与透明度。" },
          text: { title: "文本（5）", hint: "在选区内点击输入；Enter 完成，Esc 取消。样式行可调字体、字号、描边与背景。" },
          number: { title: "序号（6）", hint: "点击添加编号，自动递增；Z / X 调整下一个数字。样式行可切换格式、外观与大小。" },
          mosaic: { title: "马赛克（7 循环）", hint: "在选区内拖动矩形；样式行可切到模糊、纯色、画笔与强度（页面为视觉近似）。" },
          blur: { title: "模糊（7 循环）", hint: "在选区内拖动矩形；样式行可调强度、矩形/画笔与模式（页面为视觉近似）。" },
          eraser: { title: "橡皮擦（8）", hint: "点击或拖动擦除已有标注；样式行可切换矩形擦除、笔刷宽度并清空全部。" },
        },
        ocr: { title: "OCR 文字识别（O）", hint: "蓝框只用于预览。在画面文字或结果框中选中后复制，右键打开复制/全选；再按 O、Esc 或点击选区外退出 OCR（会清空选区）。" },
        qr: { title: "二维码识别", hint: "选区变化后自动重扫；点击画面二维码中心的蓝色圆点打开结果，在文本框中选中复制或一次复制全部。关闭结果窗口后蓝点仍会保留。" },
        hdr: { title: "HDR → SDR 曲线（H）", hint: "拖动任意滑杆，冻结画面立即重映射；默认参数保持 SDR 内容不变。可保存、加载与重置预设，页面为视觉近似。" },
        pin: { title: "悬浮贴图", hint: "拖动贴图；滚轮缩放，Ctrl+滚轮调透明度；右键打开贴图菜单，P 鼠标穿透、L 锁定、T 置顶。" },
        empty: { title: "等待框选", hint: "在画面上拖动框出截图区域，工具栏会重新出现。" },
        closed: { title: "覆盖层已关闭", hint: "点击画面中的按钮可重新打开覆盖层。" },
      },
      closed: {
        title: "覆盖层已关闭",
        hint: "演示：点击下方按钮重新打开覆盖层。",
        reopen: "重新打开覆盖层",
        copy: "已复制选区并退出覆盖层（模拟）",
        save: "已保存选区并退出覆盖层（模拟）",
        quickSave: "已快速保存并退出覆盖层（模拟）",
        exit: "已退出覆盖层（模拟）",
        pin: "贴图已关闭（模拟）",
      },
      textPlaceholder: "输入文本…",
      noSelectionToast: "请先框选区域",
      cleared: "已清除全部标注",
      undoDone: "已撤销",
      redoDone: "已重做",
      perf: {
        latency: { cold: "冷启动", device: "设备保留", warm: "热状态", hot: "持续热状态", long: "长时间热保留" },
        mem: { low: "低", medium: "中等", high: "高" },
      },
    },
    en: {
      mod: modLabel,
      tools: {
        select: "Select tool",
        rect: "Rectangle",
        ellipse: "Ellipse",
        spotlight: "Spotlight",
        arrow: "Arrow",
        polyline: "Polyline",
        pen: "Pen",
        highlighter: "Highlighter",
        text: "Text",
        number: "Number",
        mosaic: "Mosaic",
        blur: "Blur",
        eraser: "Eraser",
        ocr: "OCR text recognition",
      },
      tooltips: {
        select: "Select tool (1)",
        geometry: "Rectangle / Ellipse / Spotlight (2 cycles)",
        arrow: "Arrow / Polyline (3 cycles)",
        pencil: "Pen / Highlighter (4 cycles)",
        text: "Text (5)",
        number: "Number (6)",
        privacy: "Mosaic / Blur (7 cycles)",
        eraser: "Eraser (8)",
        undo: "Undo ({mod}Z)",
        redo: "Redo ({mod}Shift+Z)",
        clear: "Clear all annotations",
        hdr: "HDR → SDR curve (live preview) (H)",
        ocr: "OCR text recognition (O)",
        pin: "Pin the selection to the screen (T)",
        copy: "Copy image and exit ({mod}C)",
        save: "Save and exit ({mod}S)",
        "quick-save": "Quick save and exit ({mod}Shift+S)",
        close: "Close (Esc)",
      },
      style: {
        shape: "Shape",
        rect: "Rectangle",
        ellipse: "Ellipse",
        fill: "Fill",
        lineStyle: "Line",
        width: "Width",
        corner: "Corner radius",
        opacity: "Transparency",
        color: "Color",
        colorName: "Color",
        customColor: "Custom color",
        lineStyles: { solid: "Solid", dashed: "Dashed", dotted: "Dotted", dashdot: "Dash-dot", dashdotdot: "Dash-dot-dot", wave: "Wavy" },
        arrowKind: "Arrow style",
        arrowKinds: {
          straight: "Straight arrow",
          line: "Line arrow",
          solid: "Solid arrow",
          outline: "Arrow outline",
          filled: "Arrow fill",
          dimensionLine: "Dimension line",
          dimensionArrow: "Dimension arrow",
        },
        double: "Double",
        curve: "Curve",
        end: "End",
        ends: { none: "None", arrow: "Arrow", dot: "Dot", diamond: "Diamond", slash: "Slash", cross: "Cross" },
        smooth: "Smooth strokes",
        highlightMode: "Mode",
        lineMode: "Straight line",
        rectMode: "Rectangle",
        blend: "Blend",
        blends: { multiply: "Multiply", translucent: "Translucent" },
        bold: "Bold",
        italic: "Italic",
        stroke: "Stroke",
        background: "Background",
        font: "Font",
        fonts: { sans: "Sans serif", serif: "Serif", mono: "Monospace" },
        fontSize: "Font size",
        wrap: "Wrap",
        wraps: { none: "No wrap", anywhere: "Wrap anywhere", word: "Wrap at words or anywhere" },
        form: "Number form",
        forms: { arabic: "Arabic numerals", roman: "Roman numerals", lowerLetter: "Lowercase letters", upperLetter: "Uppercase letters", chinese: "Chinese numerals" },
        numberStyle: "Number style",
        numberStyles: { filled: "Filled circle", stroked: "Stroked circle", hollow: "Hollow circle", text: "Text only", rounded: "Rounded square" },
        size: "Size",
        next: "Next",
        privacyMode: "Effect",
        privacyModes: { mosaic: "Mosaic", blur: "Blur", solid: "Solid fill" },
        brush: "Brush",
        strength: "Strength",
        brushWidth: "Brush width",
        eraserWidth: "Brush width",
        clearAll: "Clear all",
      },
      hdr: {
        title: "HDR → SDR curve",
        note: "Dragging a slider re-maps the whole screenshot live; the page is a visual approximation, while the app runs the same tone curve on CPU and GPU.",
        labels: {
          paper: "Paper white (nits)",
          peak: "Peak (nits)",
          exposure: "Exposure",
          knee: "Highlight knee",
          shoulder: "Shoulder softness",
          toe: "Shadow toe",
          contrast: "Contrast",
        },
        save: "Save",
        load: "Load",
        reset: "Reset",
        ok: "OK",
        cancel: "Cancel",
        namePlaceholder: "Preset name",
        saved: "Saved preset: {name}.json (demo)",
        loaded: "Loaded preset: {name}",
        resetStatus: "Reset to the app curve",
        noName: "Enter a preset name",
        appDefault: "app (app default)",
        white: "White = {white} nits · ×{ratio}",
      },
      ocr: {
        title: "OCR result",
        hint: "Select text in the box to copy it, or copy everything at once.",
        copySelection: "Copy selection",
        copyAll: "Copy all",
        close: "Close",
        copiedSelection: "Copied selection.",
        copiedAll: "Copied all.",
        copyFail: "Copy failed: clipboard access was blocked",
        noSelection: "Select some text first",
        menuCopy: "Copy",
        menuSelectAll: "Select all",
        toastCopied: "Copied selection.",
      },
      qr: {
        title: "QR code",
        hint: "Click the blue dot to open the decoded payload; select text in the box to copy it, or copy everything at once.",
        copySelection: "Copy selection",
        copyAll: "Copy all",
        close: "Close",
        copiedSelection: "Copied selection.",
        copiedAll: "Copied all.",
        copyFail: "Copy failed: clipboard access was blocked",
        noSelection: "Select some text first",
        marker: "Open QR result",
        markerTip: "QR code · click to view",
        toastCopied: "Copied QR content.",
      },
      pin: {
        menu: {
          copyImage: "Copy image ({mod}C)",
          saveImage: "Save image ({mod}S)",
          copyOriginal: "Copy original image",
          saveOriginal: "Save original image",
          thumbnail: "Thumbnail mode (R)",
          thumbnailExit: "Exit thumbnail mode (R)",
          brightnessUp: "Brightness +10% (7)",
          brightnessDown: "Brightness -10% (8)",
          restore: "Restore original image (0)",
          resetZoom: "Reset zoom to 100%",
          unpin: "Unpin from top (T)",
          pin: "Pin on top (T)",
          unlock: "Unlock (L)",
          lock: "Lock (L)",
          exitPassthrough: "Exit mouse passthrough (P)",
          passthrough: "Mouse passthrough (P)",
          opacityDown: "Opacity −",
          opacityUp: "Opacity +",
          close: "Close",
        },
        current: "Current {percent}%",
        bar: "Mouse passthrough",
        exitBar: "Exit mouse passthrough",
        statuses: {
          copiedImage: "Copied image",
          savedImage: "Saved image",
          copiedOriginal: "Copied original image",
          savedOriginal: "Saved original image",
          thumbnailOn: "Thumbnail mode: right-drag to select a region (demo)",
          thumbnailOff: "Exited thumbnail mode",
          brightnessUp: "Brightness +10%",
          brightnessDown: "Brightness −10%",
          restored: "Restored original image",
          zoomReset: "Zoom reset to 100%",
          pinned: "Pinned on top",
          unpinned: "Unpinned",
          locked: "Locked",
          unlocked: "Unlocked",
          passOn: "Mouse passthrough (press P to exit)",
          passOff: "Exited mouse passthrough",
          opacity: "Opacity {percent}%",
          zoom: "Zoom {percent}%",
        },
      },
      hints: {
        title: "Shortcuts",
        close: "Hide shortcut hints",
        items: [
          ["1", "Select tool"],
          ["2", "Rectangle / Ellipse / Spotlight (cycle)"],
          ["3", "Arrow / Polyline (cycle)"],
          ["4", "Pen / Highlighter (cycle)"],
          ["5", "Text"],
          ["6", "Number"],
          ["7", "Mosaic / Blur (cycle)"],
          ["8", "Eraser"],
          ["H", "HDR curve panel"],
          ["O", "OCR text recognition"],
          ["T", "Pin"],
          ["Esc", "Cancel / Exit"],
        ],
      },
      tour: {
        eyebrow: "Now trying",
        tools: {
          select: { title: "Select tool (1)", hint: "Drag the selection to move it or drag an edge handle to resize. Click the blue dot on the QR code to view its result. Drag outside it to draw a new selection; right-click or use the corner badge on grouped toolbar buttons." },
          rect: { title: "Rectangle (2 cycles)", hint: "Drag inside the selection to draw. Tune color, width, corner radius, and opacity in the toolbar style row; right-click the shape button for Ellipse or Spotlight." },
          ellipse: { title: "Ellipse (2 cycles)", hint: "Drag inside the selection to draw an ellipse; tune color, width, corner radius, and opacity in the style row." },
          spotlight: { title: "Spotlight (2 cycles)", hint: "Drag to draw a spotlight window; tune Rectangle/Ellipse, dimming, stroke, and corner radius in the style row." },
          arrow: { title: "Arrow (3 cycles)", hint: "Drag inside the selection to draw; tune 7 arrowhead styles, line style, width, and color in the style row." },
          polyline: { title: "Polyline (3 cycles)", hint: "Click to add points, then double-click or press Enter to finish; tune curve, fill, and end marker in the style row." },
          pen: { title: "Pen (4 cycles)", hint: "Drag to draw freehand; tune line style, width, smoothing, and color in the style row." },
          highlighter: { title: "Highlighter (4 cycles)", hint: "Drag to draw a highlight line or rectangle; tune blend mode, width, and opacity in the style row." },
          text: { title: "Text (5)", hint: "Click inside the selection to type; Enter commits, Esc cancels. Tune font, size, stroke, and background in the style row." },
          number: { title: "Number (6)", hint: "Click to add a stamp; numbers increment automatically. Z / X adjust the next number; tune form, style, and size in the style row." },
          mosaic: { title: "Mosaic (7 cycles)", hint: "Drag a rectangle inside the selection; switch to Blur, Solid fill, or Brush and tune strength in the style row (visual approximation on the page)." },
          blur: { title: "Blur (7 cycles)", hint: "Drag a rectangle inside the selection; tune strength, Rectangle/Brush, and mode in the style row (visual approximation on the page)." },
          eraser: { title: "Eraser (8)", hint: "Click or drag to erase existing annotations; switch to rectangle erase, adjust brush width, or clear everything in the style row." },
        },
        ocr: { title: "OCR text recognition (O)", hint: "Blue boxes are preview-only. Select text in the image or result window, right-click for Copy / Select all; press O, Esc, or click outside the selection to exit OCR (which clears the selection)." },
        qr: { title: "QR recognition", hint: "The selection is rescanned when it changes; click the blue dot at the QR centre to open its result, then select text to copy or copy everything at once. The blue dot stays after the result window closes." },
        hdr: { title: "HDR → SDR curve (H)", hint: "Drag any slider to re-map the frozen frame live; defaults leave SDR content unchanged. Save, load, and reset presets; the page is a visual approximation." },
        pin: { title: "Floating pin", hint: "Drag the pin; scroll to zoom, Ctrl+scroll for opacity; right-click for the pin menu, P for mouse passthrough, L to lock, T to pin on top." },
        empty: { title: "Waiting for a selection", hint: "Drag across the frame to select a capture region and the toolbar will return." },
        closed: { title: "Overlay closed", hint: "Use the button in the frame to reopen the overlay." },
      },
      closed: {
        title: "Overlay closed",
        hint: "Demo: click the button below to reopen the overlay.",
        reopen: "Reopen overlay",
        copy: "Copied the selection and exited the overlay (simulated)",
        save: "Saved the selection and exited the overlay (simulated)",
        quickSave: "Quick-saved and exited the overlay (simulated)",
        exit: "Exited the overlay (simulated)",
        pin: "Pin closed (simulated)",
      },
      textPlaceholder: "Type here…",
      noSelectionToast: "Select a region first",
      cleared: "Cleared all annotations",
      undoDone: "Undone",
      redoDone: "Redone",
      perf: {
        latency: { cold: "Cold open", device: "Device kept", warm: "Warm", hot: "Always warm", long: "Long warm" },
        mem: { low: "Low", medium: "Medium", high: "High" },
      },
    },
  }[lang];

  /* Utility ----------------------------------------------------------------- */

  function clamp(value, min, max) {
    return Math.min(max, Math.max(min, value));
  }

  function fmt(str) {
    return String(str).replace(/\{mod\}/g, modLabel);
  }

  function esc(value) {
    return String(value)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  async function copyText(text) {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch {
      /* fall through to the legacy path */
    }

    try {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.top = "0";
      area.style.left = "-9999px";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand("copy");
      area.remove();
      return ok;
    } catch {
      return false;
    }
  }

  /* Static bits ------------------------------------------------------------- */

  const year = document.querySelector("[data-year]");
  if (year) year.textContent = String(new Date().getFullYear());

  root.dataset.os = os;

  const OS_DOWNLOAD = {
    zh: { windows: "下载 Windows 版", macos: "下载 macOS 版", linux: "查看 Linux 安装指南", other: "下载最新版" },
    en: { windows: "Download for Windows", macos: "Download for macOS", linux: "Linux install guide", other: "Download latest" },
  }[lang];
  const CURRENT_OS_LABEL = lang === "zh" ? "当前系统" : "Your system";

  document.querySelectorAll("[data-os-download]").forEach((link) => {
    const label = link.querySelector("[data-os-label]");
    const text = OS_DOWNLOAD[os] || OS_DOWNLOAD.other;
    if (label) label.textContent = text;
    link.setAttribute("aria-label", text);
    if (os === "linux" && link.dataset.linuxHref) {
      link.setAttribute("href", link.dataset.linuxHref);
      link.removeAttribute("target");
      link.removeAttribute("rel");
    }
  });

  const currentCard = document.querySelector(`[data-platform="${os}"]`);
  if (currentCard) {
    currentCard.classList.add("is-current");
    const top = currentCard.querySelector(".dl-card__top");
    if (top && !top.querySelector(".tag--current")) {
      const badge = document.createElement("span");
      badge.className = "tag tag--current";
      badge.textContent = CURRENT_OS_LABEL;
      top.appendChild(badge);
    }
  }

  /* Mobile navigation ------------------------------------------------------- */

  const drawer = document.querySelector(".nav-drawer");
  if (drawer) {
    drawer.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => {
        drawer.open = false;
      });
    });

    document.addEventListener("click", (event) => {
      if (drawer.open && !drawer.contains(event.target)) drawer.open = false;
    });

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && drawer.open) drawer.open = false;
    });
  }

  /* Reveal on scroll -------------------------------------------------------- */

  const revealItems = Array.from(document.querySelectorAll(".reveal"));
  if (revealItems.length) {
    if ("IntersectionObserver" in window && !window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      const observer = new IntersectionObserver(
        (entries) => {
          entries.forEach((entry) => {
            if (entry.isIntersecting) {
              entry.target.classList.add("is-visible");
              observer.unobserve(entry.target);
            }
          });
        },
        { threshold: 0.08, rootMargin: "0px 0px -32px 0px" }
      );
      revealItems.forEach((item) => observer.observe(item));
    } else {
      revealItems.forEach((item) => item.classList.add("is-visible"));
    }
  }

  /* Performance tuning widget ---------------------------------------------- */

  function initPerf() {
    const consoleEl = document.querySelector("[data-perf]");
    if (!consoleEl) return;

    const park = consoleEl.querySelector("[data-perf-park]");
    const parkOut = consoleEl.querySelector("[data-perf-park-out]");
    const gpu = consoleEl.querySelector("[data-perf-gpu]");
    const zeroCopy = consoleEl.querySelector("[data-perf-zerocopy]");
    const latencyFill = consoleEl.querySelector("[data-perf-latency]");
    const latencyLabel = consoleEl.querySelector("[data-perf-latency-label]");
    const memFill = consoleEl.querySelector("[data-perf-mem]");
    const memLabel = consoleEl.querySelector("[data-perf-mem-label]");
    const presets = Array.from(consoleEl.querySelectorAll("[data-perf-preset]"));

    const PRESETS = {
      low: { park: 0, gpu: false, zeroCopy: true },
      balanced: { park: 30, gpu: true, zeroCopy: true },
      fast: { park: 300, gpu: true, zeroCopy: true },
    };

    function update() {
      const seconds = Number(park.value);
      const keepGpu = gpu.checked;
      const zc = zeroCopy.checked;

      parkOut.textContent = `${seconds} s`;

      const mem = clamp(8 + (seconds > 0 ? 22 : 0) + (seconds >= 120 ? 10 : 0) + (seconds >= 600 ? 10 : 0) + (keepGpu ? 30 : 0) + (zc ? 0 : 8), 0, 100);
      const latency = clamp(18 + (seconds > 0 ? 32 : 0) + (seconds >= 60 ? 10 : 0) + (seconds >= 300 ? 6 : 0) + (keepGpu ? 22 : 0) + (zc ? 10 : 0), 0, 100);

      memFill.style.setProperty("--fill", `${mem}%`);
      latencyFill.style.setProperty("--fill", `${latency}%`);

      const latencyKey = seconds === 0 ? (keepGpu ? "device" : "cold") : seconds <= 60 ? "warm" : seconds <= 600 ? "hot" : "long";
      latencyLabel.textContent = COPY.perf.latency[latencyKey];
      memLabel.textContent = mem < 35 ? COPY.perf.mem.low : mem < 70 ? COPY.perf.mem.medium : COPY.perf.mem.high;

      let activePreset = "";
      for (const [name, preset] of Object.entries(PRESETS)) {
        if (preset.park === seconds && preset.gpu === keepGpu && preset.zeroCopy === zc) {
          activePreset = name;
          break;
        }
      }
      presets.forEach((button) => {
        const on = button.dataset.perfPreset === activePreset;
        button.classList.toggle("is-active", on);
        button.setAttribute("aria-pressed", String(on));
      });
    }

    presets.forEach((button) => {
      button.addEventListener("click", () => {
        const preset = PRESETS[button.dataset.perfPreset];
        if (!preset) return;
        park.value = String(preset.park);
        gpu.checked = preset.gpu;
        zeroCopy.checked = preset.zeroCopy;
        update();
      });
    });

    park.addEventListener("input", update);
    gpu.addEventListener("change", update);
    zeroCopy.addEventListener("change", update);
    update();
  }

  /* Interactive overlay demo ------------------------------------------------ */

  function initDemo() {
    const demo = document.querySelector(".demo");
    if (!demo) return;

    const screen = demo.querySelector(".screen");
    const selection = demo.querySelector("[data-selection]");
    const content = demo.querySelector("[data-selection-content]");
    const selectionLabel = demo.querySelector("[data-selection-label]");
    const emptyHint = demo.querySelector("[data-empty-hint]");
    const newSelectionEl = demo.querySelector("[data-new-selection]");
    const toolbar = demo.querySelector("[data-toolbar]");
    const toolbarRow = demo.querySelector("[data-toolbar-row]");
    const styleRow = demo.querySelector("[data-style-row]");
    const toolMenu = demo.querySelector("[data-tool-menu]");
    const hdrWindow = demo.querySelector('[data-window="hdr"]');
    const ocrWindow = demo.querySelector('[data-window="ocr"]');
    const qrWindow = demo.querySelector('[data-window="qr"]');
    const ocrMenu = demo.querySelector("[data-ocr-menu]");
    const hints = demo.querySelector("[data-hints]");
    const pinStage = demo.querySelector("[data-pin]");
    const closedEl = demo.querySelector("[data-closed]");
    const toast = demo.querySelector("[data-toast]");
    const ocrLayer = demo.querySelector(".ocr-layer");
    const qrLayer = demo.querySelector("[data-qr-layer]");
    const annoSvg = demo.querySelector("[data-anno-svg]");
    const annoDom = demo.querySelector("[data-anno-dom]");
    const tourEyebrow = demo.querySelector("[data-tour-eyebrow]");
    const tourTitle = demo.querySelector("[data-tour-title]");
    const tourHint = demo.querySelector("[data-tour-hint]");
    const tourChips = Array.from(demo.querySelectorAll("[data-tour]"));

    if (!screen || !selection || !content || !toolbar || !toolbarRow || !styleRow || !hdrWindow || !ocrWindow || !qrWindow || !qrLayer || !hints || !pinStage || !closedEl || !annoSvg || !annoDom) {
      return;
    }

    const DEFAULT_SELECTION = { x: 24, y: 9, w: 48, h: 58 };
    const SOURCE_W = 1920;
    const SOURCE_H = 1080;
    const PALETTE = ["#ff3b30", "#ffd60a", "#34c759", "#0a84ff", "#af52de", "#ff9f0a", "#000000", "#ffffff"];
    const GROUPS = {
      geometry: ["rect", "ellipse", "spotlight"],
      arrow: ["arrow", "polyline"],
      pencil: ["pen", "highlighter"],
      privacy: ["mosaic", "blur"],
    };
    const GROUP_OF_TOOL = {};
    Object.entries(GROUPS).forEach(([group, members]) => members.forEach((member) => (GROUP_OF_TOOL[member] = group)));
    const TOOL_ICONS = {
      select: "i-cursor",
      rect: "i-rectangle",
      ellipse: "i-ellipse",
      spotlight: "i-spotlight",
      arrow: "i-arrow",
      polyline: "i-polyline",
      pen: "i-pen",
      highlighter: "i-highlight",
      text: "i-text",
      number: "i-number",
      mosaic: "i-mosaic",
      blur: "i-blur",
      eraser: "i-eraser",
    };
    const TOOLBAR_ITEMS = [
      { type: "tool", id: "select", tool: "select", icon: "i-cursor" },
      { type: "tool", id: "geometry", group: "geometry", icon: "i-rectangle" },
      { type: "tool", id: "arrow", group: "arrow", icon: "i-arrow" },
      { type: "tool", id: "pencil", group: "pencil", icon: "i-pen" },
      { type: "tool", id: "text", tool: "text", icon: "i-text" },
      { type: "tool", id: "number", tool: "number", icon: "i-number" },
      { type: "tool", id: "privacy", group: "privacy", icon: "i-mosaic" },
      { type: "tool", id: "eraser", tool: "eraser", icon: "i-eraser" },
      { type: "sep" },
      { type: "action", action: "undo", icon: "i-undo" },
      { type: "action", action: "redo", icon: "i-redo" },
      { type: "action", action: "clear", icon: "i-trash" },
      { type: "sep" },
      { type: "action", action: "hdr", icon: "i-hdr" },
      { type: "action", action: "ocr", icon: "i-ocr" },
      { type: "action", action: "pin", icon: "i-pin" },
      { type: "action", action: "copy", icon: "i-copy" },
      { type: "action", action: "save", icon: "i-save" },
      { type: "action", action: "quick-save", icon: "i-bolt" },
      { type: "sep" },
      { type: "action", action: "close", icon: "i-close" },
    ];
    const HDR_DEFAULTS = { paper: 203, peak: 1000, exposure: 1, knee: 1, shoulder: 1 / 3, toe: 0, contrast: 0 };
    const HDR_FIELDS = [
      { key: "paper", min: 80, max: 600, step: 1, decimals: 0, sep: false },
      { key: "peak", min: 200, max: 4000, step: 10, decimals: 0, sep: false },
      { key: "exposure", min: 0.1, max: 4, step: 0.01, decimals: 2, sep: false },
      { key: "knee", min: 0.3, max: 1, step: 0.01, decimals: 2, sep: true },
      { key: "shoulder", min: 0.05, max: 2, step: 0.01, decimals: 2, sep: false },
      { key: "toe", min: -0.5, max: 1, step: 0.01, decimals: 2, sep: false },
      { key: "contrast", min: -1, max: 1, step: 0.01, decimals: 2, sep: true },
    ];
    const QR_CODES = [
      { source: "[data-qr-source]", text: "https://example.com/irispick-qr-test" },
    ];

    let tool = "select";
    let view = "overlay";
    let groupLast = { geometry: "rect", arrow: "arrow", pencil: "pen", privacy: "mosaic" };
    let hasSelection = true;
    let selectionRect = { ...DEFAULT_SELECTION };
    let styles = {};
    let annotations = [];
    let selectedId = null;
    let nextId = 1;
    let history = [[]];
    let historyIndex = 0;
    let draft = null;
    let nextNumber = 1;
    let hintLayerVisible = true;
    let demoInView = true;
    let toastTimer = 0;
    let flashTimer = 0;
    let editState = null;
    let ocrOpen = false;
    let ocrLines = [];
    let ocrAllText = "";
    let qrOpen = false;
    let qrIndex = 0;
    let hdr = { ...HDR_DEFAULTS };
    let hdrOpen = false;
    let hdrSaveOpen = false;
    let hdrLoadOpen = false;
    let hdrName = "";
    let hdrStatus = "";
    let hdrPresets = [];
    let pinState = null;
    let pinMenuPos = null;
    const annBounds = new Map();

    function tr(str) {
      return fmt(str);
    }

    function showToast(message) {
      if (!toast || !message) return;
      window.clearTimeout(toastTimer);
      toast.textContent = message;
      toast.classList.add("is-visible");
      toastTimer = window.setTimeout(() => toast.classList.remove("is-visible"), 2400);
    }

    function cloneStyle(style) {
      return { ...style };
    }

    function currentStyle() {
      if (!styles[tool]) {
        styles[tool] = makeDefaultStyle(tool);
      }
      return styles[tool];
    }

    function makeDefaultStyle(toolId) {
      const base = {
        color: "#ff3b30",
        width: 3,
        opacity: 1,
        lineStyle: "solid",
        fill: false,
        corner: 0,
        arrowKind: "straight",
        arrowDouble: false,
        endMarker: "arrow",
        polylineCurve: false,
        polylineFill: false,
        smoothPen: true,
        highlightMode: "line",
        highlightBlend: "multiply",
        textBold: false,
        textItalic: false,
        textOutline: false,
        textBackground: false,
        textFont: "sans",
        textFontSize: 28,
        textWrap: "word",
        numberForm: "arabic",
        numberStyle: "filled",
        numberSize: 48,
        mosaicMode: toolId === "blur" ? "blur" : "mosaic",
        mosaicBrush: false,
        mosaicBrushWidth: 24,
        mosaicStrength: 12,
        mosaicCorner: 0,
        spotlightEllipse: false,
        spotlightCorner: 0,
        spotlightOpacity: 0.7,
        spotlightStroke: false,
        eraserRect: false,
        eraserWidth: 12,
      };
      if (toolId === "highlighter") base.width = 18;
      if (toolId === "spotlight") base.opacity = 0.7;
      if (toolId === "eraser") base.width = 12;
      return base;
    }

    /* Small DOM/UI helpers -------------------------------------------------- */

    function uiScale() {
      return clamp(screen.clientWidth / 1600, 0.55, 1.15);
    }

    function isAnnotationTool(toolId) {
      return Boolean(toolId && toolId !== "select" && toolId !== "ocr");
    }

    function normalizeHex(hex) {
      if (/^#[0-9a-f]{6}$/i.test(hex)) return hex.toLowerCase();
      if (/^#[0-9a-f]{3}$/i.test(hex)) {
        return `#${hex[1]}${hex[1]}${hex[2]}${hex[2]}${hex[3]}${hex[3]}`.toLowerCase();
      }
      return "#ff3b30";
    }

    function rgba(hex, alpha) {
      const c = normalizeHex(hex);
      return `rgba(${parseInt(c.slice(1, 3), 16)}, ${parseInt(c.slice(3, 5), 16)}, ${parseInt(c.slice(5, 7), 16)}, ${alpha})`;
    }

    function inkFor(hex) {
      const c = normalizeHex(hex);
      const r = parseInt(c.slice(1, 3), 16);
      const g = parseInt(c.slice(3, 5), 16);
      const b = parseInt(c.slice(5, 7), 16);
      return r * 0.299 + g * 0.587 + b * 0.114 > 165 ? "#111318" : "#ffffff";
    }

    function formatNumber(n, form) {
      if (form === "roman") {
        const values = [[10, "X"], [9, "IX"], [5, "V"], [4, "IV"], [1, "I"]];
        let left = Math.max(1, Math.floor(n));
        let out = "";
        for (const [value, glyph] of values) {
          while (left >= value) {
            out += glyph;
            left -= value;
          }
        }
        return out;
      }
      if (form === "lowerLetter" || form === "upperLetter") {
        let left = Math.max(1, Math.floor(n));
        let out = "";
        while (left > 0) {
          left -= 1;
          out = String.fromCharCode(65 + (left % 26)) + out;
          left = Math.floor(left / 26);
        }
        return form === "lowerLetter" ? out.toLowerCase() : out;
      }
      if (form === "chinese") {
        const digits = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
        const num = Math.max(1, Math.floor(n));
        if (num < 10) return digits[num];
        if (num < 20) return `十${num % 10 ? digits[num % 10] : ""}`;
        if (num < 100) return `${digits[Math.floor(num / 10)]}十${num % 10 ? digits[num % 10] : ""}`;
        return String(num);
      }
      return String(n);
    }

    function defaultSelection() {
      const compact = screen.clientWidth > 0 ? screen.clientWidth < 780 : demo.classList.contains("demo--compact");
      return compact ? { x: 8, y: 9, w: 80, h: 50 } : { ...DEFAULT_SELECTION };
    }

    function selectionMapping() {
      return {
        x: Math.round((selectionRect.x / 100) * SOURCE_W),
        y: Math.round((selectionRect.y / 100) * SOURCE_H),
        w: Math.round((selectionRect.w / 100) * SOURCE_W),
        h: Math.round((selectionRect.h / 100) * SOURCE_H),
      };
    }

    function selectionLabelText() {
      const m = selectionMapping();
      return `${m.w} × ${m.h}   (${m.x}, ${m.y})`;
    }

    function updateSelectionUI() {
      selectionRect.x = clamp(selectionRect.x, 0, 100);
      selectionRect.y = clamp(selectionRect.y, 0, 100);
      selectionRect.w = clamp(selectionRect.w, 0, 100);
      selectionRect.h = clamp(selectionRect.h, 0, 100);
      selection.style.left = `${selectionRect.x}%`;
      selection.style.top = `${selectionRect.y}%`;
      selection.style.width = `${selectionRect.w}%`;
      selection.style.height = `${selectionRect.h}%`;
      selection.hidden = !hasSelection;
      screen.dataset.hasSelection = String(hasSelection);
      emptyHint.hidden = hasSelection || view !== "overlay";
      if (selectionLabel) {
        selectionLabel.textContent = selectionLabelText();
        selectionLabel.classList.toggle("selection__label--inside", selectionRect.y < 7);
      }
      toolbar.hidden = !hasSelection || view !== "overlay";
      positionToolbar();
      renderQrMarkers();
    }

    function updateCompactLayout() {
      const compact = screen.clientWidth < 780;
      demo.classList.toggle("demo--compact", compact);
      if (compact) {
        toolbar.style.left = "";
        toolbar.style.top = "";
      } else {
        positionToolbar();
      }
    }

    function positionToolbar() {
      if (!toolbar || toolbar.hidden || view !== "overlay" || !hasSelection) return;
      if (demo.classList.contains("demo--compact")) return;
      const sr = screen.getBoundingClientRect();
      const sel = selection.getBoundingClientRect();
      const tw = toolbar.offsetWidth;
      const th = toolbar.offsetHeight;
      const gap = 8;
      const margin = 8;
      let x = sel.left - sr.left;
      x = clamp(x, margin, Math.max(margin, sr.width - tw - margin));
      const below = sel.bottom - sr.top + gap;
      const above = sel.top - sr.top - gap - th;
      let y;
      if (below + th <= sr.height - margin) y = below;
      else if (above >= margin) y = above;
      else {
        const belowSpace = sr.height - margin - below;
        const aboveSpace = sel.top - sr.top - gap - margin;
        y = belowSpace >= aboveSpace ? Math.min(below, Math.max(margin, sr.height - margin - th)) : Math.max(above, margin);
      }
      y = clamp(y, margin, Math.max(margin, sr.height - th - margin));
      toolbar.style.left = `${x}px`;
      toolbar.style.top = `${y}px`;
    }

    function updateTour() {
      if (!tourEyebrow || !tourTitle || !tourHint) return;
      tourEyebrow.textContent = COPY.tour.eyebrow;
      let item;
      if (view === "pin") item = COPY.tour.pin;
      else if (view === "closed") item = COPY.tour.closed;
      else if (!hasSelection) item = COPY.tour.empty;
      else if (ocrOpen) item = COPY.tour.ocr;
      else if (qrOpen) item = COPY.tour.qr;
      else if (hdrOpen) item = COPY.tour.hdr;
      else item = COPY.tour.tools[tool] || COPY.tour.tools.select;
      tourTitle.textContent = item.title;
      tourHint.textContent = item.hint;
    }

    /* Toolbar --------------------------------------------------------------- */

    function renderToolbarShell() {
      toolbarRow.innerHTML = TOOLBAR_ITEMS.map((item) => {
        if (item.type === "sep") return '<span class="tb-sep" aria-hidden="true"></span>';
        const isGroup = item.type === "tool" && item.group;
        const cls = ["tb-btn", isGroup ? "tb-btn--group" : ""].filter(Boolean).join(" ");
        if (item.type === "tool") {
          const toolValue = isGroup ? groupLast[item.group] : item.tool;
          return `<button type="button" class="${cls}" data-kind="tool" data-id="${item.id}" data-action="${isGroup ? "group" : "tool"}"${isGroup ? ` data-group="${item.group}"` : ""} data-tool="${toolValue}" aria-label="" aria-pressed="false"><svg class="icon" aria-hidden="true"><use href="#${item.icon}"></use></svg>${isGroup ? '<span class="tb-caret" aria-hidden="true"><svg viewBox="0 0 24 24"><use href="#i-chevron-down"></use></svg></span>' : ""}</button>`;
        }
        return `<button type="button" class="${cls}" data-action="${item.action}" aria-label=""><svg class="icon" aria-hidden="true"><use href="#${item.icon}"></use></svg></button>`;
      }).join("");
    }

    function updateToolbar() {
      toolbarRow.querySelectorAll(".tb-btn").forEach((btn) => {
        const id = btn.dataset.id;
        const action = btn.dataset.action;
        const tipKey = id || action;
        let tip = COPY.tooltips[tipKey] || "";
        tip = tr(tip);
        btn.dataset.tip = tip;
        btn.setAttribute("aria-label", tip);

        if (action === "group") {
          const group = btn.dataset.group;
          const activeTool = groupLast[group];
          btn.dataset.tool = activeTool;
          const use = btn.querySelector("use");
          if (use) use.setAttribute("href", `#${TOOL_ICONS[activeTool]}`);
          const selected = GROUP_OF_TOOL[tool] === group && view === "overlay" && hasSelection;
          btn.classList.toggle("is-active", selected);
          btn.setAttribute("aria-pressed", String(selected));
        } else if (action === "tool") {
          const selected = tool === btn.dataset.tool && view === "overlay" && hasSelection;
          btn.classList.toggle("is-active", selected);
          btn.setAttribute("aria-pressed", String(selected));
        } else if (action === "hdr") {
          btn.classList.toggle("is-active", hdrOpen);
          btn.setAttribute("aria-pressed", String(hdrOpen));
        } else if (action === "ocr") {
          btn.classList.toggle("is-active", ocrOpen);
          btn.setAttribute("aria-pressed", String(ocrOpen));
        } else if (action === "undo") {
          btn.disabled = historyIndex <= 0;
        } else if (action === "redo") {
          btn.disabled = historyIndex >= history.length - 1;
        } else if (action === "clear") {
          btn.disabled = annotations.length === 0;
        }
      });
    }

    function closeToolMenu() {
      toolMenu.hidden = true;
      toolMenu.innerHTML = "";
    }

    function openToolMenu(group, anchor) {
      const members = GROUPS[group];
      if (!members) return;
      const cycleKey = (COPY.tooltips[group] || "").match(/\(([^)]+)\)/)?.[1]?.split(" ")[0] || "";
      toolMenu.innerHTML = members.map((member) => {
        return `<button type="button" class="menu-item${tool === member ? " is-active" : ""}" role="menuitem" data-tool-pick="${member}"><svg class="icon" aria-hidden="true"><use href="#${TOOL_ICONS[member]}"></use></svg><span>${esc(COPY.tools[member])}</span>${cycleKey ? `<span class="menu-item__key">${esc(cycleKey)}</span>` : ""}</button>`;
      }).join("");
      toolMenu.hidden = false;
      const sr = screen.getBoundingClientRect();
      const ar = anchor.getBoundingClientRect();
      const mw = toolMenu.offsetWidth;
      const mh = toolMenu.offsetHeight;
      let x = ar.left - sr.left;
      let y = ar.bottom - sr.top + 4;
      x = clamp(x, 8, Math.max(8, sr.width - mw - 8));
      if (y + mh > sr.height - 8) y = ar.top - sr.top - mh - 4;
      y = clamp(y, 8, Math.max(8, sr.height - mh - 8));
      toolMenu.style.left = `${x}px`;
      toolMenu.style.top = `${y}px`;
    }

    toolMenu.addEventListener("click", (event) => {
      const btn = event.target.closest("[data-tool-pick]");
      if (!btn) return;
      const chosen = btn.dataset.toolPick;
      const group = GROUP_OF_TOOL[chosen];
      if (group) groupLast[group] = chosen;
      closeToolMenu();
      setTool(chosen);
    });

    toolbarRow.addEventListener("click", (event) => {
      const btn = event.target.closest(".tb-btn");
      if (!btn || btn.disabled) return;
      const action = btn.dataset.action;
      if (action === "group") {
        const group = btn.dataset.group;
        if (event.target.closest(".tb-caret")) {
          event.stopPropagation();
          if (!toolMenu.hidden) {
            closeToolMenu();
          } else {
            openToolMenu(group, btn);
          }
          return;
        }
        closeToolMenu();
        if (GROUP_OF_TOOL[tool] === group) setTool("select");
        else setTool(groupLast[group]);
        return;
      }
      if (action === "tool") {
        closeToolMenu();
        const target = btn.dataset.tool;
        if (target === tool) setTool("select");
        else setTool(target);
        return;
      }
      closeToolMenu();
      handleAction(action);
    });

    toolbarRow.addEventListener("contextmenu", (event) => {
      const btn = event.target.closest(".tb-btn[data-action='group']");
      if (!btn) return;
      event.preventDefault();
      event.stopPropagation();
      openToolMenu(btn.dataset.group, btn);
    });

    /* Selection / styling controls ------------------------------------------ */

    function opt(value, label, selected) {
      return `<option value="${esc(value)}"${selected ? " selected" : ""}>${esc(label)}</option>`;
    }

    function slider(key, label, min, max, step, value, decimals = 0) {
      const display = decimals ? Number(value).toFixed(decimals) : String(Math.round(Number(value)));
      return `<label class="egui-slider"><span>${esc(label)}</span><input type="range" data-style="${key}" min="${min}" max="${max}" step="${step}" value="${value}" aria-label="${esc(label)}"><output data-style-out="${key}">${display}</output></label>`;
    }

    function check(key, label, checked) {
      return `<label class="egui-check"><input type="checkbox" data-style="${key}"${checked ? " checked" : ""}><span>${esc(label)}</span></label>`;
    }

    function select(key, label, options, value) {
      return `<label class="egui-select"><span>${esc(label)}</span><select data-style="${key}" aria-label="${esc(label)}">${options.map(([id, text]) => opt(id, text, id === value)).join("")}</select></label>`;
    }

    function seg(key, options, value, mode = "style") {
      const attr = mode === "tool" ? "data-tool-set" : "data-style-seg";
      return `<div class="egui-seg" role="group">${options.map(([id, label]) => `<button type="button" class="${id === value ? "is-active" : ""}" ${attr}="${key}" data-value="${esc(id)}" aria-pressed="${id === value}">${esc(label)}</button>`).join("")}</div>`;
    }

    function colorRow(style) {
      const active = PALETTE.includes(style.color);
      return `<span class="egui-color-row">${PALETTE.map((color) => `<button type="button" class="color-swatch${active && style.color === color ? " is-active" : ""}" style="--swatch:${color}" data-color="${color}" aria-label="${esc(COPY.style.colorName)} ${color}" title="${color}"></button>`).join("")}<input type="color" class="color-custom" data-style-color value="${esc(style.color)}" aria-label="${esc(COPY.style.customColor)}" title="${esc(COPY.style.customColor)}"></span>`;
    }

    function actionButton(action, label, extraClass = "") {
      return `<button type="button" class="egui-btn ${extraClass}" data-style-action="${action}">${esc(label)}</button>`;
    }

    function optionsOf(group) {
      return Object.entries(COPY.style[group]);
    }

    function renderStyleRow() {
      const style = currentStyle();
      const s = COPY.style;
      let html = "";
      switch (tool) {
        case "rect":
        case "ellipse":
          html += seg("shape", [["rect", s.rect], ["ellipse", s.ellipse]], tool, "tool");
          html += check("fill", s.fill, style.fill);
          html += select("lineStyle", s.lineStyle, optionsOf("lineStyles"), style.lineStyle);
          html += slider("width", s.width, 1, 64, 1, style.width);
          html += slider("corner", s.corner, 0, 120, 1, style.corner);
          html += slider("opacity", s.opacity, 0.05, 1, 0.01, style.opacity, 2);
          html += colorRow(style);
          break;
        case "spotlight":
          html += seg("spotlightEllipse", [["0", s.rect], ["1", s.ellipse]], style.spotlightEllipse ? "1" : "0");
          html += slider("spotlightCorner", s.corner, 0, 120, 1, style.spotlightCorner);
          html += slider("spotlightOpacity", s.opacity, 0.05, 1, 0.01, style.spotlightOpacity, 2);
          html += check("spotlightStroke", s.stroke, style.spotlightStroke);
          if (style.spotlightStroke) {
            html += slider("width", s.width, 1, 64, 1, style.width);
            html += colorRow(style);
          }
          break;
        case "arrow":
          html += select("arrowKind", s.arrowKind, optionsOf("arrowKinds"), style.arrowKind);
          if (["straight", "line", "solid"].includes(style.arrowKind)) {
            html += check("arrowDouble", s.double, style.arrowDouble);
          }
          html += select("lineStyle", s.lineStyle, optionsOf("lineStyles"), style.lineStyle);
          html += slider("width", s.width, 1, 64, 1, style.width);
          html += slider("opacity", s.opacity, 0.05, 1, 0.01, style.opacity, 2);
          html += colorRow(style);
          break;
        case "polyline":
          html += check("polylineCurve", s.curve, style.polylineCurve);
          html += check("polylineFill", s.fill, style.polylineFill);
          html += select("lineStyle", s.lineStyle, optionsOf("lineStyles"), style.lineStyle);
          html += slider("width", s.width, 1, 64, 1, style.width);
          html += slider("opacity", s.opacity, 0.05, 1, 0.01, style.opacity, 2);
          html += select("endMarker", s.end, optionsOf("ends"), style.endMarker);
          html += colorRow(style);
          break;
        case "pen":
          html += select("lineStyle", s.lineStyle, optionsOf("lineStyles"), style.lineStyle);
          html += slider("width", s.width, 1, 64, 1, style.width);
          html += slider("opacity", s.opacity, 0.05, 1, 0.01, style.opacity, 2);
          html += check("smoothPen", s.smooth, style.smoothPen);
          html += colorRow(style);
          break;
        case "highlighter":
          html += seg("highlightMode", [["line", s.lineMode], ["rect", s.rectMode]], style.highlightMode);
          html += slider("width", s.width, 1, 64, 1, style.width);
          html += slider("opacity", s.opacity, 0.05, 1, 0.01, style.opacity, 2);
          html += select("highlightBlend", s.blend, optionsOf("blends"), style.highlightBlend);
          html += colorRow(style);
          break;
        case "text":
          html += check("textBold", s.bold, style.textBold);
          html += check("textItalic", s.italic, style.textItalic);
          html += check("textOutline", s.stroke, style.textOutline);
          html += check("textBackground", s.background, style.textBackground);
          html += select("textFont", s.font, optionsOf("fonts"), style.textFont);
          html += slider("textFontSize", s.fontSize, 8, 200, 1, style.textFontSize);
          html += select("textWrap", s.wrap, optionsOf("wraps"), style.textWrap);
          html += colorRow(style);
          break;
        case "number":
          html += select("numberForm", s.form, optionsOf("forms"), style.numberForm);
          html += select("numberStyle", s.numberStyle, optionsOf("numberStyles"), style.numberStyle);
          html += slider("numberSize", s.size, 16, 160, 1, style.numberSize);
          html += `<span class="egui-next"><span>${esc(s.next)}</span><button type="button" data-next="-1" aria-label="−">−</button><strong data-next-value>${esc(formatNumber(nextNumber, style.numberForm))}</strong><button type="button" data-next="1" aria-label="+">+</button></span>`;
          html += colorRow(style);
          break;
        case "mosaic":
        case "blur":
          html += seg("mosaicBrush", [["0", s.rectMode], ["1", s.brush]], style.mosaicBrush ? "1" : "0");
          html += select("mosaicMode", s.privacyMode, optionsOf("privacyModes"), style.mosaicMode);
          if (style.mosaicBrush) {
            html += slider("mosaicBrushWidth", s.brushWidth, 4, 128, 1, style.mosaicBrushWidth);
          } else {
            html += slider("mosaicCorner", s.corner, 0, 120, 1, style.mosaicCorner);
          }
          if (style.mosaicMode === "solid") {
            html += colorRow(style);
          } else {
            html += slider("mosaicStrength", s.strength, 2, 48, 1, style.mosaicStrength);
          }
          break;
        case "eraser":
          html += seg("eraserRect", [["0", s.brush], ["1", s.rectMode]], style.eraserRect ? "1" : "0");
          if (!style.eraserRect) html += slider("eraserWidth", s.eraserWidth, 2, 96, 1, style.eraserWidth);
          html += actionButton("clear", s.clearAll);
          break;
        default:
          break;
      }
      styleRow.innerHTML = html;
      styleRow.hidden = !html;
    }

    function updateStyleOutput(key, value) {
      const out = styleRow.querySelector(`[data-style-out="${key}"]`);
      if (!out) return;
      const decimals = key === "opacity" || key === "spotlightOpacity" ? 2 : 0;
      out.textContent = decimals ? Number(value).toFixed(decimals) : String(Math.round(Number(value)));
    }

    function applyLiveStyle() {
      if (!selectedId) return;
      const ann = annotations.find((item) => item.id === selectedId);
      if (!ann || ann.tool !== tool) return;
      ann.style = cloneStyle(currentStyle());
      renderAnnotations();
    }

    function changeStyle(key, value, rerender) {
      const style = currentStyle();
      style[key] = value;
      if (rerender) renderStyleRow();
      positionToolbar();
      if (rerender) applyLiveStyle();
      else {
        const ann = selectedId ? annotations.find((item) => item.id === selectedId) : null;
        if (ann && ann.tool === tool) {
          ann.style[key] = value;
          renderAnnotations();
        }
      }
    }

    styleRow.addEventListener("input", (event) => {
      const range = event.target.closest("input[type='range'][data-style]");
      if (range) {
        const key = range.dataset.style;
        changeStyle(key, Number(range.value), false);
        updateStyleOutput(key, range.value);
        return;
      }
      const color = event.target.closest("[data-style-color]");
      if (color) {
        changeStyle("color", normalizeHex(color.value), false);
      }
    });

    styleRow.addEventListener("change", (event) => {
      const el = event.target;
      if (el.matches("input[type='checkbox'][data-style]")) {
        const key = el.dataset.style;
        changeStyle(key, el.checked, ["spotlightStroke"].includes(key));
        if (selectedId) pushHistory();
        return;
      }
      if (el.matches("select[data-style]")) {
        const key = el.dataset.style;
        let value = el.value;
        if (key === "endMarker" && value) value = value;
        changeStyle(key, value, false);
        if (key === "arrowKind" || key === "mosaicMode" || key === "numberForm") renderStyleRow();
        positionToolbar();
        if (selectedId) pushHistory();
        return;
      }
      if (el.matches("[data-style-color]")) {
        changeStyle("color", normalizeHex(el.value), true);
        if (selectedId) pushHistory();
        return;
      }
      if (event.target.matches("input[type='range'][data-style]") && selectedId) {
        pushHistory();
      }
    });

    styleRow.addEventListener("click", (event) => {
      const segBtn = event.target.closest("[data-style-seg]");
      if (segBtn) {
        const key = segBtn.dataset.styleSeg;
        const raw = segBtn.dataset.value;
        const isBool = ["spotlightEllipse", "mosaicBrush", "eraserRect"].includes(key);
        const value = isBool ? raw === "1" : raw;
        changeStyle(key, value, true);
        if (selectedId) pushHistory();
        return;
      }
      const toolSet = event.target.closest("[data-tool-set]");
      if (toolSet) {
        const chosen = toolSet.dataset.value;
        if (GROUP_TOOLS_contains("geometry", chosen)) {
          groupLast.geometry = chosen;
          setTool(chosen);
        }
        return;
      }
      const swatch = event.target.closest("[data-color]");
      if (swatch) {
        changeStyle("color", swatch.dataset.color, true);
        if (selectedId) pushHistory();
        return;
      }
      const nextBtn = event.target.closest("[data-next]");
      if (nextBtn) {
        nextNumber = Math.max(1, nextNumber + Number(nextBtn.dataset.next));
        const out = styleRow.querySelector("[data-next-value]");
        if (out) out.textContent = formatNumber(nextNumber, currentStyle().numberForm);
        return;
      }
      const action = event.target.closest("[data-style-action]");
      if (action && action.dataset.styleAction === "clear") clearAllAnnotations();
    });

    function GROUP_TOOLS_contains(group, value) {
      return (GROUPS[group] || []).includes(value);
    }

    /* Annotations ----------------------------------------------------------- */

    function uid() {
      const id = nextId;
      nextId += 1;
      return id;
    }

    function dashFor(lineStyle, width) {
      switch (lineStyle) {
        case "dashed":
          return `${width * 3} ${width * 2.4}`;
        case "dotted":
          return `${Math.max(0.1, width * 0.1)} ${width * 2}`;
        case "dashdot":
          return `${width * 4} ${width * 2} ${Math.max(0.1, width * 0.1)} ${width * 2}`;
        case "dashdotdot":
          return `${width * 4} ${width * 2} ${Math.max(0.1, width * 0.1)} ${width * 2} ${Math.max(0.1, width * 0.1)} ${width * 2}`;
        case "wave":
          return `${width * 1.6} ${width * 1.2}`;
        default:
          return "";
      }
    }

    function pixels(points, W, H) {
      return points.map(([x, y]) => ({ x: x * W, y: y * H }));
    }

    function pointPath(points, smooth) {
      if (!points.length) return "";
      if (points.length === 1) return `M${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)} l0.1 0`;
      if (!smooth || points.length === 2) {
        return points.map((p, index) => `${index === 0 ? "M" : "L"}${p.x.toFixed(1)} ${p.y.toFixed(1)}`).join(" ");
      }
      let d = `M${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`;
      for (let i = 1; i < points.length - 1; i += 1) {
        const midX = (points[i].x + points[i + 1].x) / 2;
        const midY = (points[i].y + points[i + 1].y) / 2;
        d += ` Q${points[i].x.toFixed(1)} ${points[i].y.toFixed(1)} ${midX.toFixed(1)} ${midY.toFixed(1)}`;
      }
      const last = points[points.length - 1];
      d += ` L${last.x.toFixed(1)} ${last.y.toFixed(1)}`;
      return d;
    }

    function arrowHead(tip, angle, size, color, opacity, mode) {
      const baseX = tip.x - Math.cos(angle) * size;
      const baseY = tip.y - Math.sin(angle) * size;
      const half = size * 0.48;
      const left = { x: baseX - Math.sin(angle) * half, y: baseY + Math.cos(angle) * half };
      const right = { x: baseX + Math.sin(angle) * half, y: baseY - Math.cos(angle) * half };
      const pts = `${left.x.toFixed(1)},${left.y.toFixed(1)} ${tip.x.toFixed(1)},${tip.y.toFixed(1)} ${right.x.toFixed(1)},${right.y.toFixed(1)}`;
      if (mode === "open") {
        return `<polyline points="${pts}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${Math.max(1.5, size * 0.24)}" stroke-linecap="round" stroke-linejoin="round"/>`;
      }
      if (mode === "outline") {
        return `<polygon points="${pts}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${Math.max(1.4, size * 0.18)}" stroke-linejoin="round"/>`;
      }
      return `<polygon points="${pts}" fill="${color}" fill-opacity="${opacity}"/>`;
    }

    function endMarker(marker, point, angle, size, color, opacity) {
      if (!marker || marker === "none") return "";
      if (marker === "arrow") return arrowHead(point, angle, size * 1.4, color, opacity, "open");
      if (marker === "dot") return `<circle cx="${point.x.toFixed(1)}" cy="${point.y.toFixed(1)}" r="${(size * 0.42).toFixed(1)}" fill="${color}" fill-opacity="${opacity}"/>`;
      if (marker === "diamond") {
        const r = size * 0.5;
        const pts = [
          [point.x + Math.cos(angle) * r, point.y + Math.sin(angle) * r],
          [point.x - Math.sin(angle) * r, point.y + Math.cos(angle) * r],
          [point.x - Math.cos(angle) * r, point.y - Math.sin(angle) * r],
          [point.x + Math.sin(angle) * r, point.y - Math.cos(angle) * r],
        ].map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
        return `<polygon points="${pts}" fill="${color}" fill-opacity="${opacity}"/>`;
      }
      const perp = angle + Math.PI / 2;
      const dx = Math.cos(perp) * size * 0.5;
      const dy = Math.sin(perp) * size * 0.5;
      if (marker === "cross") {
        return `<path d="M${(point.x - dx).toFixed(1)} ${(point.y - dy).toFixed(1)} L${(point.x + dx).toFixed(1)} ${(point.y + dy).toFixed(1)} M${(point.x + Math.cos(angle) * size * 0.45).toFixed(1)} ${(point.y + Math.sin(angle) * size * 0.45).toFixed(1)} L${(point.x - Math.cos(angle) * size * 0.45).toFixed(1)} ${(point.y - Math.sin(angle) * size * 0.45).toFixed(1)}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${Math.max(1.3, size * 0.2)}" stroke-linecap="round"/>`;
      }
      return `<path d="M${(point.x - dx).toFixed(1)} ${(point.y - dy).toFixed(1)} L${(point.x + dx).toFixed(1)} ${(point.y + dy).toFixed(1)}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${Math.max(1.5, size * 0.24)}" stroke-linecap="round"/>`;
    }

    function ellipsePath(cx, cy, rx, ry) {
      return `M${(cx - rx).toFixed(1)} ${cy.toFixed(1)} A${rx.toFixed(1)} ${ry.toFixed(1)} 0 1 0 ${(cx + rx).toFixed(1)} ${cy.toFixed(1)} A${rx.toFixed(1)} ${ry.toFixed(1)} 0 1 0 ${(cx - rx).toFixed(1)} ${cy.toFixed(1)} Z`;
    }

    function renderAnnotations() {
      const W = content.clientWidth;
      const H = content.clientHeight;
      if (!W || !H) return;
      annoSvg.setAttribute("viewBox", `0 0 ${W} ${H}`);
      const scale = uiScale();
      const list = draft ? annotations.concat([draft]) : annotations;
      const parts = [];
      const domNodes = [];
      annBounds.clear();

      for (const ann of list) {
        const style = ann.style;
        const sw = Math.max(1.2, Number(style.width || 3) * scale);
        const color = normalizeHex(style.color || "#ff3b30");
        const opacity = clamp(Number(style.opacity ?? 1), 0.02, 1);
        const dash = dashFor(style.lineStyle, sw);
        const dashAttr = dash ? ` stroke-dasharray="${dash}"` : "";
        const lineCap = style.lineStyle === "dotted" ? "round" : "round";

        if (ann.type === "rect" || ann.type === "ellipse") {
          const x = ann.x * W;
          const y = ann.y * H;
          const w = ann.w * W;
          const h = ann.h * H;
          const fill = style.fill ? `${rgba(color, opacity * 0.22)}` : "none";
          const rx = Math.min(style.corner * scale, Math.min(w, h) / 2);
          if (ann.type === "rect") {
            parts.push(`<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${Math.max(0.1, w).toFixed(1)}" height="${Math.max(0.1, h).toFixed(1)}" rx="${rx.toFixed(1)}" fill="${fill}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}"${dashAttr}/>`);
          } else {
            parts.push(`<ellipse cx="${(x + w / 2).toFixed(1)}" cy="${(y + h / 2).toFixed(1)}" rx="${Math.max(0.1, w / 2).toFixed(1)}" ry="${Math.max(0.1, h / 2).toFixed(1)}" fill="${fill}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}"${dashAttr}/>`);
          }
          continue;
        }

        if (ann.type === "spotlight") {
          const x = ann.x * W;
          const y = ann.y * H;
          const w = ann.w * W;
          const h = ann.h * H;
          const rx = Math.max(0, Math.min(style.spotlightCorner * scale, Math.min(w, h) / 2));
          const outer = `M0 0 H${W} V${H} H0 Z`;
          const hole = style.spotlightEllipse
            ? ellipsePath(x + w / 2, y + h / 2, Math.max(0.1, w / 2), Math.max(0.1, h / 2))
            : `M${x.toFixed(1)} ${y.toFixed(1)} H${(x + w).toFixed(1)} V${(y + h).toFixed(1)} H${x.toFixed(1)} Z`;
          parts.push(`<path d="${outer} ${hole}" fill="#000" fill-opacity="${clamp(style.spotlightOpacity, 0.05, 1)}" fill-rule="evenodd"/>`);
          if (style.spotlightStroke) {
            if (style.spotlightEllipse) {
              parts.push(`<ellipse cx="${(x + w / 2).toFixed(1)}" cy="${(y + h / 2).toFixed(1)}" rx="${Math.max(0.1, w / 2).toFixed(1)}" ry="${Math.max(0.1, h / 2).toFixed(1)}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}"/>`);
            } else {
              parts.push(`<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${Math.max(0.1, w).toFixed(1)}" height="${Math.max(0.1, h).toFixed(1)}" rx="${rx.toFixed(1)}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}"/>`);
            }
          }
          continue;
        }

        if (ann.type === "arrow") {
          const x1 = ann.x1 * W;
          const y1 = ann.y1 * H;
          const x2 = ann.x2 * W;
          const y2 = ann.y2 * H;
          const angle = Math.atan2(y2 - y1, x2 - x1);
          const length = Math.hypot(x2 - x1, y2 - y1);
          if (length < 1) continue;
          const size = Math.max(8, sw * 3.2);
          const kind = style.arrowKind || "straight";
          const mode = kind === "solid" || kind === "filled" || kind === "dimensionArrow" ? "fill" : kind === "outline" ? "outline" : "open";
          parts.push(`<line x1="${x1.toFixed(1)}" y1="${y1.toFixed(1)}" x2="${x2.toFixed(1)}" y2="${y2.toFixed(1)}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}" stroke-linecap="${lineCap}"${dashAttr}/>`);
          if (kind === "dimensionLine") {
            const perp = angle + Math.PI / 2;
            const tick = size * 0.75;
            for (const [px, py] of [[x1, y1], [x2, y2]]) {
              parts.push(`<line x1="${(px - Math.cos(perp) * tick).toFixed(1)}" y1="${(py - Math.sin(perp) * tick).toFixed(1)}" x2="${(px + Math.cos(perp) * tick).toFixed(1)}" y2="${(py + Math.sin(perp) * tick).toFixed(1)}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}"/>`);
            }
          } else {
            parts.push(arrowHead({ x: x2, y: y2 }, angle, size, color, opacity, mode));
            if (style.arrowDouble && ["straight", "line", "solid"].includes(kind)) {
              parts.push(arrowHead({ x: x1, y: y1 }, angle + Math.PI, size, color, opacity, mode));
            }
          }
          continue;
        }

        if (ann.type === "polyline") {
          const pts = pixels(ann.points, W, H);
          if (pts.length < 2) continue;
          const path = pointPath(pts, Boolean(style.polylineCurve));
          if (style.polylineFill) {
            parts.push(`<path d="${path} Z" fill="${rgba(color, opacity * 0.16)}" stroke="none"/>`);
          }
          parts.push(`<path d="${path}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}" stroke-linecap="round" stroke-linejoin="round"${dashAttr}/>`);
          const last = pts[pts.length - 1];
          const prev = pts[pts.length - 2];
          parts.push(endMarker(style.endMarker, last, Math.atan2(last.y - prev.y, last.x - prev.x), Math.max(7, sw * 2.8), color, opacity));
          continue;
        }

        if (ann.type === "pen") {
          const pts = pixels(ann.points, W, H);
          const path = pointPath(pts, Boolean(style.smoothPen));
          if (path) {
            parts.push(`<path d="${path}" fill="none" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}" stroke-linecap="round" stroke-linejoin="round"${dashAttr}/>`);
          }
          continue;
        }

        if (ann.type === "highlighterLine") {
          const x1 = ann.x1 * W;
          const y1 = ann.y1 * H;
          const x2 = ann.x2 * W;
          const y2 = ann.y2 * H;
          const blend = style.highlightBlend === "multiply" ? "multiply" : "normal";
          parts.push(`<line x1="${x1.toFixed(1)}" y1="${y1.toFixed(1)}" x2="${x2.toFixed(1)}" y2="${y2.toFixed(1)}" stroke="${color}" stroke-opacity="${opacity}" stroke-width="${sw.toFixed(2)}" stroke-linecap="round" style="mix-blend-mode:${blend}"/>`);
          continue;
        }

        if (ann.type === "highlighterRect") {
          const x = ann.x * W;
          const y = ann.y * H;
          const w = ann.w * W;
          const h = ann.h * H;
          const blend = style.highlightBlend === "multiply" ? "multiply" : "normal";
          parts.push(`<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${Math.max(0.1, w).toFixed(1)}" height="${Math.max(0.1, h).toFixed(1)}" rx="${(3 * scale).toFixed(1)}" fill="${color}" fill-opacity="${clamp(opacity * 0.86, 0.05, 0.95)}" style="mix-blend-mode:${blend}"/>`);
          continue;
        }

        if (ann.type === "privacy") {
          if (style.mosaicBrush) {
            const pts = pixels(ann.points, W, H);
            const path = pointPath(pts, true);
            if (!path) continue;
            const brushPx = Math.max(4, style.mosaicBrushWidth * scale);
            const stroke = style.mosaicMode === "solid" ? rgba(color, 0.9) : style.mosaicMode === "blur" ? "rgba(74, 82, 112, 0.42)" : "rgba(72, 78, 108, 0.55)";
            parts.push(`<path d="${path}" fill="none" stroke="${stroke}" stroke-width="${brushPx.toFixed(1)}" stroke-linecap="round" stroke-linejoin="round"/>`);
          } else {
            const node = document.createElement("div");
            node.className = "anno-privacy";
            node.dataset.annId = String(ann.id);
            node.style.left = `${ann.x * W}px`;
            node.style.top = `${ann.y * H}px`;
            node.style.width = `${Math.max(1, ann.w * W)}px`;
            node.style.height = `${Math.max(1, ann.h * H)}px`;
            node.style.borderRadius = `${Math.min(style.mosaicCorner * scale, Math.min(ann.w * W, ann.h * H) / 2)}px`;
            if (style.mosaicMode === "solid") {
              node.style.background = rgba(color, 0.92);
            } else {
              const radius = style.mosaicMode === "blur" ? Math.max(2, style.mosaicStrength * 0.55 * scale) : Math.max(1.5, style.mosaicStrength * 0.28 * scale);
              const filter = style.mosaicMode === "blur"
                ? `blur(${radius.toFixed(1)}px)`
                : `blur(${radius.toFixed(1)}px) contrast(1.8) saturate(0.72)`;
              node.style.webkitBackdropFilter = filter;
              node.style.backdropFilter = filter;
              node.style.background = "rgba(255, 255, 255, 0.015)";
            }
            domNodes.push({ ann, node });
          }
          continue;
        }

        if (ann.type === "text") {
          const node = document.createElement("div");
          node.className = "anno-text";
          node.dataset.annId = String(ann.id);
          node.textContent = ann.text;
          if (style.textBold) node.classList.add("anno-text--bold");
          if (style.textItalic) node.classList.add("anno-text--italic");
          if (style.textOutline) node.classList.add("anno-text--outline");
          if (style.textBackground) node.classList.add("anno-text--bg");
          if (style.textWrap === "none") node.classList.add("anno-text--nowrap");
          node.style.left = `${ann.x * W}px`;
          node.style.top = `${ann.y * H}px`;
          const fontPx = Math.max(10, Number(style.textFontSize || 28) * scale);
          node.style.fontSize = `${fontPx.toFixed(1)}px`;
          node.style.fontFamily = style.textFont === "serif" ? '"Iowan Old Style", "Palatino Linotype", Georgia, "Songti SC", serif' : style.textFont === "mono" ? "var(--font-mono)" : "var(--font-sans)";
          node.style.setProperty("--anno-color", color);
          node.style.maxWidth = style.textWrap === "none" ? "none" : `${W * 0.82}px`;
          domNodes.push({ ann, node });
          continue;
        }

        if (ann.type === "number") {
          const node = document.createElement("div");
          node.className = `anno-number anno-number--${style.numberStyle}`;
          node.dataset.annId = String(ann.id);
          node.textContent = formatNumber(ann.n, style.numberForm);
          const sizePx = Math.max(18, Number(style.numberSize || 48) * scale);
          node.style.left = `${ann.x * W}px`;
          node.style.top = `${ann.y * H}px`;
          node.style.setProperty("--anno-color", color);
          node.style.setProperty("--anno-ink", inkFor(color));
          node.style.setProperty("--anno-bg", rgba(color, 0.18));
          node.style.fontSize = `${Math.max(11, sizePx * 0.48).toFixed(1)}px`;
          if (style.numberStyle === "text") {
            node.style.padding = "0 2px";
          } else {
            node.style.width = `${sizePx.toFixed(1)}px`;
            node.style.height = `${sizePx.toFixed(1)}px`;
          }
          if (style.numberStyle === "filled" || style.numberStyle === "stroked" || style.numberStyle === "hollow") {
            node.style.borderRadius = "50%";
          }
          domNodes.push({ ann, node });
          continue;
        }
      }

      annoSvg.innerHTML = parts.join("");
      annoDom.replaceChildren(...domNodes.map((item) => item.node));

      const contentRect = content.getBoundingClientRect();
      for (const { ann, node } of domNodes) {
        const rect = node.getBoundingClientRect();
        annBounds.set(ann.id, {
          x: (rect.left - contentRect.left) / W,
          y: (rect.top - contentRect.top) / H,
          w: rect.width / W,
          h: rect.height / H,
        });
      }
    }

    function setDraftStyle(ann) {
      ann.style = cloneStyle(currentStyle());
      return ann;
    }

    function commitAnnotation(ann) {
      ann.id = uid();
      ann.tool = ann.tool || tool;
      annotations.push(ann);
      selectedId = ann.id;
      draft = null;
      pushHistory();
      renderAnnotations();
      updateToolbar();
    }

    function pushHistory() {
      history = history.slice(0, historyIndex + 1);
      history.push(JSON.parse(JSON.stringify(annotations)));
      if (history.length > 80) history.shift();
      historyIndex = history.length - 1;
      updateToolbar();
    }

    function undo() {
      if (historyIndex <= 0) return;
      historyIndex -= 1;
      annotations = JSON.parse(JSON.stringify(history[historyIndex]));
      selectedId = null;
      draft = null;
      renderAnnotations();
      updateToolbar();
      showToast(COPY.undoDone);
    }

    function redo() {
      if (historyIndex >= history.length - 1) return;
      historyIndex += 1;
      annotations = JSON.parse(JSON.stringify(history[historyIndex]));
      selectedId = null;
      draft = null;
      renderAnnotations();
      updateToolbar();
      showToast(COPY.redoDone);
    }

    function clearAllAnnotations() {
      if (!annotations.length) return;
      annotations = [];
      selectedId = null;
      draft = null;
      pushHistory();
      renderAnnotations();
      updateToolbar();
      showToast(COPY.cleared);
    }

    function resetHistory() {
      annotations = [];
      selectedId = null;
      draft = null;
      history = [[]];
      historyIndex = 0;
      nextNumber = 1;
      renderAnnotations();
      updateToolbar();
      if (tool === "number") renderStyleRow();
    }

    /* HDR window ------------------------------------------------------------- */

    function hdrFormat(key, value) {
      const field = HDR_FIELDS.find((item) => item.key === key);
      const decimals = field ? field.decimals : 0;
      return decimals ? Number(value).toFixed(decimals) : String(Math.round(Number(value)));
    }

    function hdrMetaText() {
      return tr(COPY.hdr.white).replace("{white}", Number(hdr.paper).toFixed(0)).replace("{ratio}", (hdr.peak / hdr.paper).toFixed(2));
    }

    function applyHdrPreview() {
      const paperFactor = Math.pow(203 / hdr.paper, 0.5);
      const brightness = clamp(paperFactor * Math.pow(hdr.exposure, 0.8) * (0.85 + hdr.shoulder * 0.15), 0.35, 2.2);
      const contrastCss = clamp(1 + hdr.contrast * 0.75 + (1 - hdr.knee) * 0.9 + hdr.toe * 0.2, 0.45, 2.2);
      const saturate = clamp(0.9 + hdr.exposure * 0.08 + hdr.contrast * 0.18 - Math.max(hdr.toe, 0) * 0.08, 0.55, 1.6);
      selection.style.setProperty("--hdr-filter", `brightness(${brightness.toFixed(3)}) contrast(${contrastCss.toFixed(3)}) saturate(${saturate.toFixed(3)})`);
    }

    function renderHdrWindow() {
      const h = COPY.hdr;
      const fields = HDR_FIELDS.map((field) => {
        const row = `<label class="egui-slider"><span>${esc(h.labels[field.key])}</span><input type="range" data-hdr="${field.key}" min="${field.min}" max="${field.max}" step="${field.step}" value="${hdr[field.key]}" aria-label="${esc(h.labels[field.key])}"><output data-hdr-out="${field.key}">${hdrFormat(field.key, hdr[field.key])}</output></label>`;
        return field.sep ? `<div class="window__sep"></div>${row}` : row;
      }).join("");

      const saveRow = hdrSaveOpen
        ? `<div class="hdr-save-row"><input type="text" data-hdr-name placeholder="${esc(h.namePlaceholder)}" value="${esc(hdrName)}" aria-label="${esc(h.namePlaceholder)}"><button type="button" class="egui-btn" data-hdr-action="save-ok">${esc(h.ok)}</button><button type="button" class="egui-btn" data-hdr-action="save-cancel">${esc(h.cancel)}</button></div>`
        : "";
      const loadRow = hdrLoadOpen
        ? `<div class="hdr-presets"><button type="button" class="hdr-preset" data-hdr-load="__app__">${esc(h.appDefault)}</button>${hdrPresets.map((preset) => `<button type="button" class="hdr-preset" data-hdr-load="${esc(preset.name)}">${esc(preset.name)}</button>`).join("")}</div>`
        : "";

      hdrWindow.innerHTML = `<div class="window__head"><span>${esc(h.title)}</span><button type="button" class="window__close" data-close-hdr aria-label="${esc(h.title)}"><svg class="icon" aria-hidden="true"><use href="#i-close"></use></svg></button></div>
        <div class="window__body">
          <p class="window__hint">${esc(h.note)}</p>
          <div class="window__sep"></div>
          ${fields}
          <div class="window__sep"></div>
          <div class="window__actions">
            <button type="button" class="egui-btn" data-hdr-action="save">${esc(h.save)}</button>
            <button type="button" class="egui-btn" data-hdr-action="load">${esc(h.load)}</button>
            <button type="button" class="egui-btn" data-hdr-action="reset">${esc(h.reset)}</button>
            <span class="window__meta" data-hdr-meta>${esc(hdrMetaText())}</span>
          </div>
          ${saveRow}
          ${loadRow}
          <p class="window__status" data-hdr-status>${esc(hdrStatus)}</p>
        </div>`;
    }

    function syncHdrInputs() {
      HDR_FIELDS.forEach((field) => {
        const input = hdrWindow.querySelector(`[data-hdr="${field.key}"]`);
        const out = hdrWindow.querySelector(`[data-hdr-out="${field.key}"]`);
        if (input) input.value = String(hdr[field.key]);
        if (out) out.textContent = hdrFormat(field.key, hdr[field.key]);
      });
      const meta = hdrWindow.querySelector("[data-hdr-meta]");
      if (meta) meta.textContent = hdrMetaText();
    }

    function setHdrStatus(text) {
      hdrStatus = text;
      const status = hdrWindow.querySelector("[data-hdr-status]");
      if (status) status.textContent = text;
    }

    hdrWindow.addEventListener("input", (event) => {
      const range = event.target.closest("input[data-hdr]");
      if (range) {
        const key = range.dataset.hdr;
        hdr[key] = Number(range.value);
        const out = hdrWindow.querySelector(`[data-hdr-out="${key}"]`);
        if (out) out.textContent = hdrFormat(key, range.value);
        const meta = hdrWindow.querySelector("[data-hdr-meta]");
        if (meta) meta.textContent = hdrMetaText();
        applyHdrPreview();
        return;
      }
      if (event.target.matches("[data-hdr-name]")) {
        hdrName = event.target.value;
      }
    });

    hdrWindow.addEventListener("keydown", (event) => {
      if (event.target.matches("[data-hdr-name]") && event.key === "Enter") {
        event.preventDefault();
        saveHdrPreset();
      }
      if (event.key === "Escape" && event.target.matches("[data-hdr-name]")) {
        event.stopPropagation();
        hdrSaveOpen = false;
        hdrName = "";
        renderHdrWindow();
      }
    });

    function saveHdrPreset() {
      const name = hdrName.trim();
      if (!name) {
        setHdrStatus(COPY.hdr.noName);
        return;
      }
      const existing = hdrPresets.find((preset) => preset.name === name);
      const state = { ...hdr };
      if (existing) existing.state = state;
      else hdrPresets.push({ name, state });
      hdrSaveOpen = false;
      hdrName = "";
      hdrStatus = tr(COPY.hdr.saved).replace("{name}", name);
      renderHdrWindow();
    }

    hdrWindow.addEventListener("click", (event) => {
      if (event.target.closest("[data-close-hdr]")) {
        toggleHdr(false);
        return;
      }
      const actionBtn = event.target.closest("[data-hdr-action]");
      if (actionBtn) {
        const action = actionBtn.dataset.hdrAction;
        if (action === "save") {
          hdrSaveOpen = !hdrSaveOpen;
          hdrLoadOpen = false;
          hdrStatus = "";
          renderHdrWindow();
          const input = hdrWindow.querySelector("[data-hdr-name]");
          if (input) window.requestAnimationFrame(() => input.focus());
        } else if (action === "save-ok") {
          saveHdrPreset();
        } else if (action === "save-cancel") {
          hdrSaveOpen = false;
          hdrName = "";
          hdrStatus = "";
          renderHdrWindow();
        } else if (action === "load") {
          hdrLoadOpen = !hdrLoadOpen;
          hdrSaveOpen = false;
          hdrStatus = "";
          renderHdrWindow();
        } else if (action === "reset") {
          hdr = { ...HDR_DEFAULTS };
          hdrStatus = COPY.hdr.resetStatus;
          applyHdrPreview();
          renderHdrWindow();
        }
        return;
      }
      const loadBtn = event.target.closest("[data-hdr-load]");
      if (loadBtn) {
        const name = loadBtn.dataset.hdrLoad;
        if (name === "__app__") {
          hdr = { ...HDR_DEFAULTS };
          hdrStatus = tr(COPY.hdr.loaded).replace("{name}", COPY.hdr.appDefault);
        } else {
          const preset = hdrPresets.find((item) => item.name === name);
          if (preset) {
            hdr = { ...preset.state };
            hdrStatus = tr(COPY.hdr.loaded).replace("{name}", name);
          }
        }
        hdrLoadOpen = false;
        applyHdrPreview();
        renderHdrWindow();
      }
    });

    function toggleHdr(force) {
      if (view !== "overlay") return;
      hdrOpen = typeof force === "boolean" ? force : !hdrOpen;
      hdrWindow.hidden = !hdrOpen;
      if (hdrOpen) {
        renderHdrWindow();
        layoutWindows();
      }
      updateToolbar();
      updateTour();
    }

    function layoutWindows() {
      if (!hdrOpen) return;
      if (demo.classList.contains("demo--compact")) {
        hdrWindow.style.right = "";
        return;
      }
      if (hdrWindow.dataset.dragged === "true") return;
      const dual = (ocrOpen && !ocrWindow.hidden) || (qrOpen && !qrWindow.hidden);
      hdrWindow.style.right = dual ? "428px" : "";
    }

    function makeWindowDraggable(win) {
      win.addEventListener("pointerdown", (event) => {
        if (event.button !== 0 || demo.classList.contains("demo--compact")) return;
        const head = event.target.closest(".window__head");
        if (!head || event.target.closest(".window__close")) return;
        event.preventDefault();
        const sr = screen.getBoundingClientRect();
        const wr = win.getBoundingClientRect();
        const startLeft = wr.left - sr.left;
        const startTop = wr.top - sr.top;
        win.style.right = "auto";
        win.style.left = `${startLeft}px`;
        win.style.top = `${startTop}px`;
        win.dataset.dragged = "true";
        const start = { x: event.clientX, y: event.clientY };
        beginWindowDrag((moveEvent) => {
          const maxLeft = Math.max(4, sr.width - win.offsetWidth - 4);
          const left = clamp(startLeft + (moveEvent.clientX - start.x), 4, maxLeft);
          const top = clamp(startTop + (moveEvent.clientY - start.y), 4, Math.max(4, sr.height - 44));
          win.style.left = `${left}px`;
          win.style.top = `${top}px`;
        });
      });
    }

    /* OCR ------------------------------------------------------------------- */

    function ocrLineTexts() {
      return Array.from(content.querySelectorAll(".ocr-line"), (line) => line.textContent.trim()).filter(Boolean);
    }

    function renderOcrBoxes() {
      if (!ocrLayer || !ocrOpen) return;
      const base = content.getBoundingClientRect();
      if (!base.width || !base.height) return;
      const boxes = Array.from(content.querySelectorAll(".ocr-line"), (line) => {
        const rect = line.getBoundingClientRect();
        if (!rect.width || !rect.height) return "";
        const left = (rect.left - base.left - 3).toFixed(1);
        const top = (rect.top - base.top - 3).toFixed(1);
        const width = (rect.width + 6).toFixed(1);
        const height = (rect.height + 6).toFixed(1);
        return `<span class="ocr-box" style="left:${left}px;top:${top}px;width:${width}px;height:${height}px"></span>`;
      });
      ocrLayer.innerHTML = boxes.join("");
    }

    function renderOcrWindow() {
      const o = COPY.ocr;
      ocrWindow.innerHTML = `<div class="window__head"><span>${esc(o.title)}</span><button type="button" class="window__close" data-close-ocr aria-label="${esc(o.close)}"><svg class="icon" aria-hidden="true"><use href="#i-close"></use></svg></button></div>
        <div class="window__body">
          <p class="window__hint">${esc(o.hint)}</p>
          <textarea class="ocr-textarea" data-ocr-text spellcheck="false" aria-label="${esc(o.title)}">${esc(ocrAllText)}</textarea>
          <div class="window__actions">
            <button type="button" class="egui-btn" data-ocr-action="copy-selection" disabled>${esc(o.copySelection)}</button>
            <button type="button" class="egui-btn egui-btn--primary" data-ocr-action="copy-all">${esc(o.copyAll)}</button>
            <button type="button" class="egui-btn" data-ocr-action="close">${esc(o.close)}</button>
          </div>
          <p class="window__status" data-ocr-status></p>
        </div>`;
    }

    function getOcrSelectedText() {
      const sel = window.getSelection();
      if (sel && sel.rangeCount && !sel.isCollapsed) {
        const range = sel.getRangeAt(0);
        if (content.contains(range.commonAncestorContainer)) return sel.toString();
      }
      const textarea = ocrWindow.querySelector("[data-ocr-text]");
      if (textarea && textarea.selectionStart !== textarea.selectionEnd) {
        return textarea.value.slice(textarea.selectionStart, textarea.selectionEnd);
      }
      return "";
    }

    function updateOcrCopyState() {
      if (!ocrOpen) return;
      const btn = ocrWindow.querySelector('[data-ocr-action="copy-selection"]');
      if (btn) btn.disabled = !getOcrSelectedText();
      const menuCopy = ocrMenu.querySelector('[data-ocr-action="menu-copy"]');
      if (menuCopy) menuCopy.disabled = !getOcrSelectedText();
    }

    function setOcrStatus(text) {
      const status = ocrWindow.querySelector("[data-ocr-status]");
      if (status) status.textContent = text;
    }

    async function copyOcrSelection() {
      const text = getOcrSelectedText();
      if (!text) {
        setOcrStatus(COPY.ocr.noSelection);
        return;
      }
      const ok = await copyText(text);
      setOcrStatus(ok ? COPY.ocr.copiedSelection : COPY.ocr.copyFail);
      if (ok) showToast(COPY.ocr.toastCopied);
    }

    async function copyAllOcr() {
      const ok = await copyText(ocrAllText);
      setOcrStatus(ok ? COPY.ocr.copiedAll : COPY.ocr.copyFail);
      if (ok) showToast(COPY.ocr.copiedAll);
    }

    function selectAllOcrImage() {
      const lines = Array.from(content.querySelectorAll(".ocr-line"));
      if (!lines.length) return;
      const range = document.createRange();
      range.setStartBefore(lines[0]);
      range.setEndAfter(lines[lines.length - 1]);
      const sel = window.getSelection();
      if (!sel) return;
      sel.removeAllRanges();
      sel.addRange(range);
      updateOcrCopyState();
    }

    ocrWindow.addEventListener("click", (event) => {
      if (event.target.closest("[data-close-ocr]")) {
        ocrWindow.hidden = true;
        layoutWindows();
        return;
      }
      const btn = event.target.closest("[data-ocr-action]");
      if (!btn) return;
      const action = btn.dataset.ocrAction;
      if (action === "copy-selection") copyOcrSelection();
      else if (action === "copy-all") copyAllOcr();
      else if (action === "close") {
        ocrWindow.hidden = true;
        layoutWindows();
      }
    });

    ocrWindow.addEventListener("input", updateOcrCopyState);
    ocrWindow.addEventListener("mouseup", updateOcrCopyState);
    ocrWindow.addEventListener("keyup", updateOcrCopyState);
    ocrWindow.addEventListener("select", updateOcrCopyState);
    document.addEventListener("selectionchange", updateOcrCopyState);

    function openOcrMenu(x, y) {
      ocrMenu.innerHTML = `<button type="button" class="menu-item" role="menuitem" data-ocr-action="menu-copy"${getOcrSelectedText() ? "" : " disabled"}>${esc(COPY.ocr.menuCopy)}</button><button type="button" class="menu-item" role="menuitem" data-ocr-action="menu-select-all">${esc(COPY.ocr.menuSelectAll)}</button>`;
      ocrMenu.hidden = false;
      const sr = screen.getBoundingClientRect();
      const mw = ocrMenu.offsetWidth;
      const mh = ocrMenu.offsetHeight;
      let left = clamp(x - sr.left, 8, Math.max(8, sr.width - mw - 8));
      let top = clamp(y - sr.top, 8, Math.max(8, sr.height - mh - 8));
      ocrMenu.style.left = `${left}px`;
      ocrMenu.style.top = `${top}px`;
    }

    function closeOcrMenu() {
      ocrMenu.hidden = true;
      ocrMenu.innerHTML = "";
    }

    ocrMenu.addEventListener("click", async (event) => {
      const btn = event.target.closest("[data-ocr-action]");
      if (!btn) return;
      if (btn.dataset.ocrAction === "menu-copy") {
        await copyOcrSelection();
      } else if (btn.dataset.ocrAction === "menu-select-all") {
        selectAllOcrImage();
      }
      closeOcrMenu();
    });

    function clearOcrResult(clearSelectionText = true) {
      ocrOpen = false;
      screen.dataset.ocr = "off";
      if (ocrLayer) ocrLayer.innerHTML = "";
      ocrWindow.hidden = true;
      closeOcrMenu();
      if (clearSelectionText) {
        const sel = window.getSelection();
        if (sel && sel.removeAllRanges) sel.removeAllRanges();
      }
      layoutWindows();
    }

    function startOcr() {
      if (!hasSelection) {
        showToast(COPY.noSelectionToast);
        return;
      }
      closeToolMenu();
      cancelTextEditor();
      if (qrOpen) closeQrWindow();
      if (ocrOpen) return;
      ocrOpen = true;
      tool = "ocr";
      screen.dataset.tool = "ocr";
      demo.dataset.tool = "ocr";
      screen.dataset.ocr = "on";
      ocrLines = ocrLineTexts();
      ocrAllText = ocrLines.join("\n");
      renderStyleRow();
      renderOcrWindow();
      ocrWindow.hidden = false;
      layoutWindows();
      window.requestAnimationFrame(() => {
        renderOcrBoxes();
        updateOcrCopyState();
      });
      updateToolbar();
      updateTour();
      positionToolbar();
    }

    function exitOcrMode() {
      if (!ocrOpen) return;
      clearOcrResult(true);
      tool = "select";
      screen.dataset.tool = "select";
      demo.dataset.tool = "select";
      hasSelection = false;
      selectionRect = defaultSelection();
      renderStyleRow();
      renderAnnotations();
      updateSelectionUI();
      updateToolbar();
      updateTour();
    }

    function toggleOcr() {
      if (view !== "overlay") return;
      if (ocrOpen) exitOcrMode();
      else startOcr();
    }

    /* QR recognition --------------------------------------------------------- */

    function renderQrMarkers() {
      if (!qrLayer) return;
      if (view !== "overlay" || !hasSelection || ocrOpen) {
        if (qrLayer.innerHTML) qrLayer.innerHTML = "";
        return;
      }
      const base = content.getBoundingClientRect();
      if (!base.width || !base.height) return;
      const html = QR_CODES.map((code, index) => {
        const source = content.querySelector(code.source);
        if (!source) return "";
        const rect = source.getBoundingClientRect();
        if (!rect.width || !rect.height) return "";
        const cx = rect.left - base.left + rect.width / 2;
        const cy = rect.top - base.top + rect.height / 2;
        return `<button type="button" class="qr-marker" data-qr-index="${index}" style="left:${cx.toFixed(1)}px;top:${cy.toFixed(1)}px" aria-label="${esc(COPY.qr.marker)}" title="${esc(COPY.qr.marker)}"><span class="qr-marker__dot" aria-hidden="true"></span><span class="qr-marker__tip" aria-hidden="true">${esc(COPY.qr.markerTip)}</span></button>`;
      }).join("");
      if (qrLayer.innerHTML !== html) qrLayer.innerHTML = html;
    }

    qrLayer.addEventListener("pointerdown", (event) => {
      if (event.target.closest(".qr-marker")) event.stopPropagation();
    });

    qrLayer.addEventListener("click", (event) => {
      const marker = event.target.closest(".qr-marker");
      if (!marker) return;
      event.preventDefault();
      event.stopPropagation();
      openQrResult(Number(marker.dataset.qrIndex) || 0);
    });

    function currentQrText() {
      const code = QR_CODES[qrIndex] || QR_CODES[0];
      return code ? code.text : "";
    }

    function renderQrWindow() {
      const q = COPY.qr;
      qrWindow.innerHTML = `<div class="window__head"><span>${esc(q.title)}</span><button type="button" class="window__close" data-close-qr aria-label="${esc(q.close)}"><svg class="icon" aria-hidden="true"><use href="#i-close"></use></svg></button></div>
        <div class="window__body">
          <p class="window__hint">${esc(q.hint)}</p>
          <textarea class="ocr-textarea qr-textarea" data-qr-text readonly spellcheck="false" aria-label="${esc(q.title)}">${esc(currentQrText())}</textarea>
          <div class="window__actions">
            <button type="button" class="egui-btn" data-qr-action="copy-selection" disabled>${esc(q.copySelection)}</button>
            <button type="button" class="egui-btn egui-btn--primary" data-qr-action="copy-all">${esc(q.copyAll)}</button>
            <button type="button" class="egui-btn" data-qr-action="close">${esc(q.close)}</button>
          </div>
          <p class="window__status" data-qr-status></p>
        </div>`;
    }

    function getQrSelectedText() {
      const textarea = qrWindow.querySelector("[data-qr-text]");
      if (textarea && textarea.selectionStart !== textarea.selectionEnd) {
        return textarea.value.slice(textarea.selectionStart, textarea.selectionEnd);
      }
      return "";
    }

    function updateQrCopyState() {
      if (!qrOpen) return;
      const btn = qrWindow.querySelector('[data-qr-action="copy-selection"]');
      if (btn) btn.disabled = !getQrSelectedText();
    }

    function setQrStatus(text) {
      const status = qrWindow.querySelector("[data-qr-status]");
      if (status) status.textContent = text;
    }

    async function copyQrSelection() {
      const text = getQrSelectedText();
      if (!text) {
        setQrStatus(COPY.qr.noSelection);
        return;
      }
      const ok = await copyText(text);
      setQrStatus(ok ? COPY.qr.copiedSelection : COPY.qr.copyFail);
      if (ok) showToast(COPY.qr.toastCopied);
    }

    async function copyAllQr() {
      const ok = await copyText(currentQrText());
      setQrStatus(ok ? COPY.qr.copiedAll : COPY.qr.copyFail);
      if (ok) showToast(COPY.qr.copiedAll);
    }

    function closeQrWindow() {
      if (!qrOpen) return;
      qrOpen = false;
      qrWindow.hidden = true;
      layoutWindows();
      updateTour();
    }

    qrWindow.addEventListener("click", (event) => {
      if (event.target.closest("[data-close-qr]")) {
        closeQrWindow();
        return;
      }
      const btn = event.target.closest("[data-qr-action]");
      if (!btn) return;
      const action = btn.dataset.qrAction;
      if (action === "copy-selection") copyQrSelection();
      else if (action === "copy-all") copyAllQr();
      else if (action === "close") closeQrWindow();
    });

    qrWindow.addEventListener("input", updateQrCopyState);
    qrWindow.addEventListener("mouseup", updateQrCopyState);
    qrWindow.addEventListener("keyup", updateQrCopyState);
    qrWindow.addEventListener("select", updateQrCopyState);
    document.addEventListener("selectionchange", updateQrCopyState);

    function openQrResult(index = 0) {
      if (view !== "overlay") return;
      if (!hasSelection) {
        showToast(COPY.noSelectionToast);
        return;
      }
      if (ocrOpen) return;
      cancelTextEditor();
      closeToolMenu();
      closeOcrMenu();
      qrIndex = clamp(Number(index) || 0, 0, Math.max(0, QR_CODES.length - 1));
      qrOpen = true;
      renderQrWindow();
      qrWindow.hidden = false;
      layoutWindows();
      updateTour();
      window.requestAnimationFrame(() => {
        renderQrMarkers();
        updateQrCopyState();
      });
    }

    /* Text editing ---------------------------------------------------------- */

    function cancelTextEditor() {
      if (!editState) return;
      const { node, cancelled } = editState;
      editState = null;
      node.remove();
    }

    function startTextEditor(pt) {
      cancelTextEditor();
      const style = cloneStyle(currentStyle());
      const W = content.clientWidth;
      const H = content.clientHeight;
      const node = document.createElement("div");
      node.className = "anno-text-editor";
      node.contentEditable = "true";
      node.dataset.placeholder = COPY.textPlaceholder;
      node.style.left = `${(pt.x * W).toFixed(1)}px`;
      node.style.top = `${(pt.y * H).toFixed(1)}px`;
      node.style.maxWidth = `${(W * 0.82).toFixed(1)}px`;
      node.style.fontSize = `${Math.max(10, style.textFontSize * uiScale()).toFixed(1)}px`;
      node.style.fontFamily = style.textFont === "serif" ? '"Iowan Old Style", "Palatino Linotype", Georgia, "Songti SC", serif' : style.textFont === "mono" ? "var(--font-mono)" : "var(--font-sans)";
      node.style.setProperty("--anno-color", normalizeHex(style.color));
      if (style.textBold) node.style.fontWeight = "700";
      if (style.textItalic) node.style.fontStyle = "italic";
      if (style.textWrap === "none") node.style.whiteSpace = "pre";
      node.style.pointerEvents = "auto";
      content.appendChild(node);
      editState = { node, pt, style, cancelled: false };
      node.focus();

      node.addEventListener("keydown", (event) => {
        event.stopPropagation();
        if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
          event.preventDefault();
          node.blur();
        } else if (event.key === "Escape") {
          event.preventDefault();
          if (editState) editState.cancelled = true;
          node.blur();
        }
      });
      node.addEventListener("blur", () => {
        if (!editState || editState.node !== node) return;
        const state = editState;
        editState = null;
        const text = node.innerText.replace(/\u00a0/g, " ").trim();
        node.remove();
        if (state.cancelled || !text) return;
        const ann = {
          type: "text",
          tool: tool,
          x: clamp(state.pt.x, 0, 0.96),
          y: clamp(state.pt.y, 0, 0.96),
          text: text.slice(0, 200),
          style: cloneStyle(state.style),
        };
        ann.id = uid();
        annotations.push(ann);
        selectedId = ann.id;
        pushHistory();
        renderAnnotations();
        updateToolbar();
      });
    }

    /* Drawing pointer handlers ---------------------------------------------- */

    function pointFromEvent(event) {
      const rect = content.getBoundingClientRect();
      return {
        x: clamp((event.clientX - rect.left) / Math.max(1, rect.width), 0, 1),
        y: clamp((event.clientY - rect.top) / Math.max(1, rect.height), 0, 1),
      };
    }

    function beginWindowDrag(onMove, onEnd) {
      const move = (event) => onMove(event);
      const up = (event) => {
        window.removeEventListener("pointermove", move);
        window.removeEventListener("pointerup", up);
        window.removeEventListener("pointercancel", up);
        if (onEnd) onEnd(event);
      };
      window.addEventListener("pointermove", move);
      window.addEventListener("pointerup", up);
      window.addEventListener("pointercancel", up);
    }

    function addNumber(pt) {
      const style = cloneStyle(currentStyle());
      const ann = { id: uid(), type: "number", tool: "number", x: pt.x, y: pt.y, n: nextNumber, style };
      annotations.push(ann);
      nextNumber += 1;
      selectedId = ann.id;
      pushHistory();
      renderAnnotations();
      updateToolbar();
      const out = styleRow.querySelector("[data-next-value]");
      if (out) out.textContent = formatNumber(nextNumber, style.numberForm);
    }

    function addPolylinePoint(pt) {
      if (!draft || draft.type !== "polyline") {
        draft = setDraftStyle({ type: "polyline", tool: "polyline", points: [[pt.x, pt.y]], preview: null });
      } else {
        draft.points.push([pt.x, pt.y]);
      }
      renderAnnotations();
    }

    function finishPolyline() {
      if (!draft || draft.type !== "polyline" || draft.points.length < 2) return;
      const points = [];
      for (const point of draft.points) {
        const last = points[points.length - 1];
        if (!last || Math.hypot(point[0] - last[0], point[1] - last[1]) > 0.004) points.push(point);
      }
      if (points.length < 2) return;
      const ann = { type: "polyline", tool: "polyline", points, style: cloneStyle(draft.style) };
      commitAnnotation(ann);
    }

    function hitBounds(ann) {
      if (annBounds.has(ann.id)) return annBounds.get(ann.id);
      if (["rect", "ellipse", "spotlight", "highlighterRect"].includes(ann.type) || (ann.type === "privacy" && !ann.style.mosaicBrush)) {
        return { x: ann.x, y: ann.y, w: ann.w, h: ann.h };
      }
      if (ann.type === "arrow" || ann.type === "highlighterLine") {
        const x = Math.min(ann.x1, ann.x2);
        const y = Math.min(ann.y1, ann.y2);
        return { x, y, w: Math.abs(ann.x2 - ann.x1), h: Math.abs(ann.y2 - ann.y1) };
      }
      if (ann.points && ann.points.length) {
        const xs = ann.points.map((p) => p[0]);
        const ys = ann.points.map((p) => p[1]);
        const x = Math.min(...xs);
        const y = Math.min(...ys);
        return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
      }
      return { x: ann.x || 0, y: ann.y || 0, w: 0.05, h: 0.05 };
    }

    function hitAnnotation(pt, ann, padding = 0.012) {
      const b = hitBounds(ann);
      return pt.x >= b.x - padding && pt.x <= b.x + b.w + padding && pt.y >= b.y - padding && pt.y <= b.y + b.h + padding;
    }

    function removeAt(pt, rectDelete, rect, padding = 0.016) {
      let removed = false;
      for (let i = annotations.length - 1; i >= 0; i -= 1) {
        const ann = annotations[i];
        const b = hitBounds(ann);
        const hit = rectDelete
          ? !(b.x > rect.x + rect.w || b.x + b.w < rect.x || b.y > rect.y + rect.h || b.y + b.h < rect.y)
          : hitAnnotation(pt, ann, padding);
        if (hit) {
          annotations.splice(i, 1);
          if (selectedId === ann.id) selectedId = null;
          removed = true;
          if (!rectDelete) break;
        }
      }
      if (removed) renderAnnotations();
      return removed;
    }

    content.addEventListener("pointerdown", (event) => {
      if (view !== "overlay" || !hasSelection || event.button !== 0) return;
      if (tool === "select" || tool === "ocr") return;
      if (event.target.closest('[contenteditable="true"]')) return;
      if (!isAnnotationTool(tool)) return;
      const pt = pointFromEvent(event);
      event.preventDefault();
      screen.focus({ preventScroll: true });

      if (tool === "text") {
        startTextEditor(pt);
        return;
      }
      if (tool === "number") {
        addNumber(pt);
        return;
      }
      if (tool === "polyline") {
        addPolylinePoint(pt);
        return;
      }
      if (tool === "eraser") {
        const style = cloneStyle(currentStyle());
        const erasePad = clamp((style.eraserWidth * uiScale()) / Math.max(1, content.clientWidth), 0.012, 0.15);
        let changed = removeAt(pt, false, null, erasePad);
        if (style.eraserRect) {
          const start = pt;
          let current = pt;
          draft = null;
          beginWindowDrag(
            (moveEvent) => {
              current = pointFromEvent(moveEvent);
              const rect = {
                x: Math.min(start.x, current.x),
                y: Math.min(start.y, current.y),
                w: Math.abs(current.x - start.x),
                h: Math.abs(current.y - start.y),
              };
              const el = newSelectionEl;
              el.hidden = false;
              el.style.left = `${rect.x * 100}%`;
              el.style.top = `${rect.y * 100}%`;
              el.style.width = `${rect.w * 100}%`;
              el.style.height = `${rect.h * 100}%`;
              el.style.borderStyle = "dashed";
              el.style.borderColor = "#fff";
            },
            () => {
              newSelectionEl.hidden = true;
              newSelectionEl.style.borderStyle = "";
              newSelectionEl.style.borderColor = "";
              const rect = {
                x: Math.min(start.x, current.x),
                y: Math.min(start.y, current.y),
                w: Math.abs(current.x - start.x),
                h: Math.abs(current.y - start.y),
              };
              const had = removeAt(pt, true, rect, erasePad);
              if (had || changed) pushHistory();
            }
          );
          return;
        }
        let changedBrush = changed;
        beginWindowDrag(
          (moveEvent) => {
            if (removeAt(pointFromEvent(moveEvent), false, null, erasePad)) changedBrush = true;
          },
          () => {
            if (changedBrush) pushHistory();
          }
        );
        return;
      }

      const style = cloneStyle(currentStyle());

      if (tool === "rect" || tool === "ellipse" || tool === "spotlight") {
        const type = tool;
        const start = pt;
        let current = pt;
        draft = setDraftStyle({ type, tool, x: start.x, y: start.y, w: 0, h: 0 });
        beginWindowDrag(
          (moveEvent) => {
            current = pointFromEvent(moveEvent);
            draft.x = Math.min(start.x, current.x);
            draft.y = Math.min(start.y, current.y);
            draft.w = Math.abs(current.x - start.x);
            draft.h = Math.abs(current.y - start.y);
            renderAnnotations();
          },
          () => {
            const W = content.clientWidth;
            const H = content.clientHeight;
            if (!draft) return;
            if (draft.w * W < 4 || draft.h * H < 4) {
              draft = null;
              renderAnnotations();
              return;
            }
            const ann = { type: draft.type, tool, x: draft.x, y: draft.y, w: draft.w, h: draft.h, style: cloneStyle(draft.style) };
            commitAnnotation(ann);
          }
        );
        return;
      }

      if (tool === "arrow") {
        const start = pt;
        draft = setDraftStyle({ type: "arrow", tool: "arrow", x1: start.x, y1: start.y, x2: start.x, y2: start.y });
        beginWindowDrag(
          (moveEvent) => {
            const current = pointFromEvent(moveEvent);
            draft.x2 = current.x;
            draft.y2 = current.y;
            renderAnnotations();
          },
          () => {
            if (!draft) return;
            const W = content.clientWidth;
            const H = content.clientHeight;
            if (Math.hypot((draft.x2 - draft.x1) * W, (draft.y2 - draft.y1) * H) < 5) {
              draft = null;
              renderAnnotations();
              return;
            }
            const ann = { type: "arrow", tool: "arrow", x1: draft.x1, y1: draft.y1, x2: draft.x2, y2: draft.y2, style: cloneStyle(draft.style) };
            commitAnnotation(ann);
          }
        );
        return;
      }

      if (tool === "pen") {
        const start = pt;
        draft = setDraftStyle({ type: "pen", tool: "pen", points: [[start.x, start.y]] });
        beginWindowDrag(
          (moveEvent) => {
            const p = pointFromEvent(moveEvent);
            const last = draft.points[draft.points.length - 1];
            const W = content.clientWidth;
            const H = content.clientHeight;
            if (Math.hypot((p.x - last[0]) * W, (p.y - last[1]) * H) >= 1.5) {
              draft.points.push([p.x, p.y]);
              renderAnnotations();
            }
          },
          () => {
            if (!draft || draft.points.length < 2) {
              draft = null;
              renderAnnotations();
              return;
            }
            const ann = { type: "pen", tool: "pen", points: draft.points.slice(), style: cloneStyle(draft.style) };
            commitAnnotation(ann);
          }
        );
        return;
      }

      if (tool === "highlighter") {
        if (style.highlightMode === "rect") {
          const start = pt;
          draft = setDraftStyle({ type: "highlighterRect", tool: "highlighter", x: start.x, y: start.y, w: 0, h: 0 });
          beginWindowDrag(
            (moveEvent) => {
              const current = pointFromEvent(moveEvent);
              draft.x = Math.min(start.x, current.x);
              draft.y = Math.min(start.y, current.y);
              draft.w = Math.abs(current.x - start.x);
              draft.h = Math.abs(current.y - start.y);
              renderAnnotations();
            },
            () => {
              if (!draft) return;
              const W = content.clientWidth;
              const H = content.clientHeight;
              if (draft.w * W < 4 || draft.h * H < 4) {
                draft = null;
                renderAnnotations();
                return;
              }
              commitAnnotation({ type: "highlighterRect", tool: "highlighter", x: draft.x, y: draft.y, w: draft.w, h: draft.h, style: cloneStyle(draft.style) });
            }
          );
        } else {
          const start = pt;
          draft = setDraftStyle({ type: "highlighterLine", tool: "highlighter", x1: start.x, y1: start.y, x2: start.x, y2: start.y });
          beginWindowDrag(
            (moveEvent) => {
              const current = pointFromEvent(moveEvent);
              draft.x2 = current.x;
              draft.y2 = current.y;
              renderAnnotations();
            },
            () => {
              if (!draft) return;
              const W = content.clientWidth;
              const H = content.clientHeight;
              if (Math.hypot((draft.x2 - draft.x1) * W, (draft.y2 - draft.y1) * H) < 5) {
                draft = null;
                renderAnnotations();
                return;
              }
              commitAnnotation({ type: "highlighterLine", tool: "highlighter", x1: draft.x1, y1: draft.y1, x2: draft.x2, y2: draft.y2, style: cloneStyle(draft.style) });
            }
          );
        }
        return;
      }

      if (tool === "mosaic" || tool === "blur") {
        if (style.mosaicBrush) {
          const start = pt;
          draft = setDraftStyle({ type: "privacy", tool, points: [[start.x, start.y]] });
          beginWindowDrag(
            (moveEvent) => {
              const p = pointFromEvent(moveEvent);
              const last = draft.points[draft.points.length - 1];
              const W = content.clientWidth;
              const H = content.clientHeight;
              if (Math.hypot((p.x - last[0]) * W, (p.y - last[1]) * H) >= 2) {
                draft.points.push([p.x, p.y]);
                renderAnnotations();
              }
            },
            () => {
              if (!draft || draft.points.length < 2) {
                draft = null;
                renderAnnotations();
                return;
              }
              commitAnnotation({ type: "privacy", tool, points: draft.points.slice(), style: cloneStyle(draft.style) });
            }
          );
        } else {
          const start = pt;
          draft = setDraftStyle({ type: "privacy", tool, x: start.x, y: start.y, w: 0, h: 0 });
          beginWindowDrag(
            (moveEvent) => {
              const current = pointFromEvent(moveEvent);
              draft.x = Math.min(start.x, current.x);
              draft.y = Math.min(start.y, current.y);
              draft.w = Math.abs(current.x - start.x);
              draft.h = Math.abs(current.y - start.y);
              renderAnnotations();
            },
            () => {
              if (!draft) return;
              const W = content.clientWidth;
              const H = content.clientHeight;
              if (draft.w * W < 4 || draft.h * H < 4) {
                draft = null;
                renderAnnotations();
                return;
              }
              commitAnnotation({ type: "privacy", tool, x: draft.x, y: draft.y, w: draft.w, h: draft.h, style: cloneStyle(draft.style) });
            }
          );
        }
      }
    });

    content.addEventListener("pointermove", (event) => {
      if (tool === "polyline" && draft && draft.type === "polyline") {
        draft.preview = pointFromEvent(event);
        renderAnnotations();
      }
    });

    content.addEventListener("dblclick", (event) => {
      if (tool === "polyline" && draft && draft.type === "polyline") {
        event.preventDefault();
        finishPolyline();
      }
    });

    /* Selection move / resize ------------------------------------------------ */

    selection.addEventListener("pointerdown", (event) => {
      if (view !== "overlay" || !hasSelection || event.button !== 0) return;
      if (tool !== "select") return;
      if (event.target.closest(".handle")) return;
      event.preventDefault();
      screen.focus({ preventScroll: true });
      const sr = screen.getBoundingClientRect();
      const start = { x: event.clientX, y: event.clientY };
      const origin = { ...selectionRect };
      let moved = false;
      selection.classList.add("is-moving");
      beginWindowDrag(
        (moveEvent) => {
          const dx = ((moveEvent.clientX - start.x) / Math.max(1, sr.width)) * 100;
          const dy = ((moveEvent.clientY - start.y) / Math.max(1, sr.height)) * 100;
          selectionRect.x = clamp(origin.x + dx, 0, 100 - origin.w);
          selectionRect.y = clamp(origin.y + dy, 0, 100 - origin.h);
          moved = true;
          updateSelectionUI();
        },
        () => {
          selection.classList.remove("is-moving");
          if (moved) updateTour();
        }
      );
    });

    function startResize(event, edge) {
      if (view !== "overlay" || !hasSelection || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      screen.focus({ preventScroll: true });
      const sr = screen.getBoundingClientRect();
      const start = { x: event.clientX, y: event.clientY };
      const origin = { ...selectionRect };
      const minW = 6;
      const minH = 6;
      beginWindowDrag(
        (moveEvent) => {
          const dx = ((moveEvent.clientX - start.x) / Math.max(1, sr.width)) * 100;
          const dy = ((moveEvent.clientY - start.y) / Math.max(1, sr.height)) * 100;
          const next = { ...origin };
          if (edge === "left") {
            const right = origin.x + origin.w;
            next.x = clamp(origin.x + dx, 0, right - minW);
            next.w = right - next.x;
          } else if (edge === "right") {
            next.w = clamp(origin.w + dx, minW, 100 - origin.x);
          } else if (edge === "top") {
            const bottom = origin.y + origin.h;
            next.y = clamp(origin.y + dy, 0, bottom - minH);
            next.h = bottom - next.y;
          } else if (edge === "bottom") {
            next.h = clamp(origin.h + dy, minH, 100 - origin.y);
          }
          selectionRect = next;
          updateSelectionUI();
          renderAnnotations();
        },
        () => {
          if (ocrOpen) window.requestAnimationFrame(renderOcrBoxes);
        }
      );
    }

    selection.querySelectorAll("[data-edge]").forEach((handle) => {
      handle.addEventListener("pointerdown", (event) => startResize(event, handle.dataset.edge));
    });

    /* New selection ---------------------------------------------------------- */

    function startNewSelection(event) {
      if (view !== "overlay" || event.button !== 0) return;
      const sr = screen.getBoundingClientRect();
      const start = { x: event.clientX - sr.left, y: event.clientY - sr.top };
      const el = newSelectionEl;
      el.hidden = false;
      el.style.borderStyle = "";
      el.style.borderColor = "";
      let current = { ...start };
      function paint() {
        const left = Math.min(start.x, current.x);
        const top = Math.min(start.y, current.y);
        const w = Math.abs(current.x - start.x);
        const h = Math.abs(current.y - start.y);
        el.style.left = `${(left / sr.width) * 100}%`;
        el.style.top = `${(top / sr.height) * 100}%`;
        el.style.width = `${(w / sr.width) * 100}%`;
        el.style.height = `${(h / sr.height) * 100}%`;
      }
      paint();
      beginWindowDrag(
        (moveEvent) => {
          current = { x: clamp(moveEvent.clientX - sr.left, 0, sr.width), y: clamp(moveEvent.clientY - sr.top, 0, sr.height) };
          paint();
        },
        () => {
          el.hidden = true;
          const w = Math.abs(current.x - start.x);
          const h = Math.abs(current.y - start.y);
          if (w < 12 || h < 12) {
            if (hasSelection) updateSelectionUI();
            return;
          }
          const left = Math.min(start.x, current.x);
          const top = Math.min(start.y, current.y);
          selectionRect = {
            x: clamp((left / sr.width) * 100, 0, 100),
            y: clamp((top / sr.height) * 100, 0, 100),
            w: clamp((w / sr.width) * 100, 4, 100),
            h: clamp((h / sr.height) * 100, 4, 100),
          };
          selectionRect.w = Math.min(selectionRect.w, 100 - selectionRect.x);
          selectionRect.h = Math.min(selectionRect.h, 100 - selectionRect.y);
          hasSelection = true;
          annotations = [];
          selectedId = null;
          draft = null;
          history = [[]];
          historyIndex = 0;
          nextId = 1;
          updateSelectionUI();
          renderAnnotations();
          updateToolbar();
          updateTour();
        }
      );
    }

    screen.addEventListener("pointerdown", (event) => {
      if (view !== "overlay" || event.button !== 0) return;
      const target = event.target;
      if (target.closest(".overlay-toolbar, .overlay-window, .tool-menu, .ocr-menu, .shortcut-hints, .pin-stage, .overlay-closed, .toast, .selection, .new-selection")) {
        return;
      }
      if (ocrOpen) {
        event.preventDefault();
        exitOcrMode();
        return;
      }
      if (hasSelection && tool !== "select") return;
      event.preventDefault();
      startNewSelection(event);
    });

    /* Context menus / OCR right click ---------------------------------------- */

    screen.addEventListener("contextmenu", (event) => {
      if (view !== "overlay") return;
      if (ocrOpen) {
        if (event.target.closest(".overlay-toolbar, .overlay-window, .ocr-menu, .shortcut-hints")) return;
        event.preventDefault();
        if (event.target.closest(".selection")) {
          openOcrMenu(event.clientX, event.clientY);
        } else {
          exitOcrMode();
        }
      }
    });

    /* Hints ------------------------------------------------------------------ */

    function renderHints() {
      const h = COPY.hints;
      hints.innerHTML = `<div class="hints__head"><span>${esc(h.title)}</span><button type="button" class="hints__close" data-hints-close aria-label="${esc(h.close)}">×</button></div><ul class="hints__list">${h.items.map(([key, desc]) => `<li><kbd>${esc(tr(key))}</kbd><span>${esc(desc)}</span></li>`).join("")}</ul>`;
      hints.hidden = !hintLayerVisible || view !== "overlay";
    }

    hints.addEventListener("click", (event) => {
      if (event.target.closest("[data-hints-close]")) {
        hintLayerVisible = false;
        hints.hidden = true;
      }
    });

    /* Actions / tools / session ---------------------------------------------- */

    function handleAction(action) {
      if (view !== "overlay") return;
      switch (action) {
        case "undo":
          undo();
          break;
        case "redo":
          redo();
          break;
        case "clear":
          clearAllAnnotations();
          break;
        case "hdr":
          toggleHdr();
          break;
        case "ocr":
          toggleOcr();
          break;
        case "pin":
          openPin();
          break;
        case "copy":
          closeOverlay(COPY.closed.copy);
          break;
        case "save":
          closeOverlay(COPY.closed.save);
          break;
        case "quick-save":
          closeOverlay(COPY.closed.quickSave);
          break;
        case "close":
          closeOverlay(COPY.closed.exit);
          break;
        default:
          break;
      }
    }

    function setTool(next) {
      if (!next || view !== "overlay") return;
      if (next === "ocr") {
        toggleOcr();
        return;
      }
      if (!isKnownTool(next) && next !== "select") return;
      if (next === tool && !ocrOpen) {
        return;
      }
      closeToolMenu();
      cancelTextEditor();
      if (ocrOpen) clearOcrResult(true);
      const group = GROUP_OF_TOOL[next];
      if (group) groupLast[group] = next;
      tool = next;
      selectedId = null;
      screen.dataset.tool = next;
      demo.dataset.tool = next;
      renderStyleRow();
      updateToolbar();
      updateTour();
      if (hasSelection) {
        positionToolbar();
        renderQrMarkers();
      }
    }

    function isKnownTool(value) {
      return Boolean(TOOL_ICONS[value]);
    }

    function cycleGroup(group) {
      const members = GROUPS[group];
      if (!members) return;
      const index = members.indexOf(tool);
      const next = index === -1 ? groupLast[group] : members[(index + 1) % members.length];
      groupLast[group] = next;
      setTool(next);
    }

    function resetSession(options = {}) {
      cancelTextEditor();
      closeToolMenu();
      closeOcrMenu();
      clearOcrResult(true);
      hdrWindow.hidden = true;
      hdrWindow.style.left = "";
      hdrWindow.style.top = "";
      hdrWindow.style.right = "";
      delete hdrWindow.dataset.dragged;
      ocrWindow.style.left = "";
      ocrWindow.style.top = "";
      ocrWindow.style.right = "";
      delete ocrWindow.dataset.dragged;
      qrWindow.style.left = "";
      qrWindow.style.top = "";
      qrWindow.style.right = "";
      delete qrWindow.dataset.dragged;
      hdrOpen = false;
      hdr = { ...HDR_DEFAULTS };
      hdrSaveOpen = false;
      hdrLoadOpen = false;
      hdrName = "";
      hdrStatus = "";
      hdrPresets = [];
      hdrWindow.innerHTML = "";
      selection.style.removeProperty("--hdr-filter");
      pinMenuPos = null;
      pinStage.hidden = true;
      pinStage.innerHTML = "";
      pinState = null;
      tool = "select";
      groupLast = { geometry: "rect", arrow: "arrow", pencil: "pen", privacy: "mosaic" };
      screen.dataset.tool = "select";
      demo.dataset.tool = "select";
      styles = {};
      annotations = [];
      selectedId = null;
      draft = null;
      nextId = 1;
      nextNumber = 1;
      history = [[]];
      historyIndex = 0;
      hintLayerVisible = true;
      ocrOpen = false;
      ocrLines = [];
      ocrAllText = "";
      ocrWindow.hidden = true;
      ocrWindow.innerHTML = "";
      qrWindow.hidden = true;
      qrWindow.innerHTML = "";
      qrOpen = false;
      qrIndex = 0;
      ocrMenu.hidden = true;
      closedEl.hidden = true;
      closedEl.innerHTML = "";
      screen.dataset.view = "overlay";
      demo.dataset.view = "overlay";
      screen.dataset.ocr = "off";
      view = "overlay";
      hasSelection = options.selection !== false;
      selectionRect = defaultSelection();
      updateSelectionUI();
      renderStyleRow();
      renderHints();
      renderAnnotations();
      updateToolbar();
      updateTour();
      layoutWindows();
      positionToolbar();
    }

    function resetDemo() {
      resetSession({ selection: true });
      showToast(lang === "zh" ? "已重置演示" : "Demo reset");
    }

    function renderClosed(message) {
      closedEl.innerHTML = `<div class="closed-card"><strong>${esc(COPY.closed.title)}</strong><p>${esc(message || COPY.closed.hint)}</p><button type="button" class="egui-btn egui-btn--primary" data-reopen>${esc(COPY.closed.reopen)}</button></div>`;
    }

    function closeOverlay(message) {
      if (view === "closed") return;
      cancelTextEditor();
      closeToolMenu();
      closeOcrMenu();
      qrOpen = false;
      qrWindow.hidden = true;
      if (view === "pin") {
        pinStage.hidden = true;
        pinState = null;
      }
      view = "closed";
      screen.dataset.view = "closed";
      demo.dataset.view = "closed";
      closedEl.hidden = false;
      renderClosed(message);
      updateToolbar();
      updateTour();
    }

    closedEl.addEventListener("click", (event) => {
      if (event.target.closest("[data-reopen]")) reopenOverlay();
    });

    function reopenOverlay() {
      resetSession({ selection: false });
      screen.focus({ preventScroll: true });
    }

    /* Pin stage -------------------------------------------------------------- */

    function showPinStatus(message) {
      const status = pinStage.querySelector("[data-pin-status]");
      if (!status) return;
      window.clearTimeout(flashTimer);
      status.textContent = message;
      status.classList.add("is-visible");
      flashTimer = window.setTimeout(() => status.classList.remove("is-visible"), 1900);
    }

    function applyPinStyles() {
      if (!pinState) return;
      const pinWindow = pinStage.querySelector("[data-pin-window]");
      if (!pinWindow) return;
      pinWindow.style.left = `${pinState.left.toFixed(1)}px`;
      pinWindow.style.top = `${pinState.top.toFixed(1)}px`;
      pinWindow.style.width = `${pinState.width.toFixed(1)}px`;
      pinWindow.style.height = `${pinState.height.toFixed(1)}px`;
      pinWindow.style.opacity = String(pinState.opacity);
      pinWindow.style.transform = `scale(${pinState.zoom})`;
      pinWindow.style.filter = `brightness(${pinState.brightness})`;
      pinWindow.classList.toggle("is-locked", pinState.locked);
      pinWindow.classList.toggle("is-passthrough", pinState.passthrough);
      const bar = pinStage.querySelector("[data-pin-passthrough]");
      if (bar) bar.hidden = !pinState.passthrough;
    }

    function pinMenuHtml() {
      const m = COPY.pin.menu;
      const items = [
        ["copyImage", m.copyImage],
        ["saveImage", m.saveImage],
        ["copyOriginal", m.copyOriginal],
        ["saveOriginal", m.saveOriginal],
        ["thumbnail", pinState.thumbnail ? m.thumbnailExit : m.thumbnail],
        { sep: true },
        ["brightnessUp", m.brightnessUp],
        ["brightnessDown", m.brightnessDown],
        ["restore", m.restore],
        ["resetZoom", m.resetZoom],
        { sep: true },
        ["topmost", pinState.topmost ? m.unpin : m.pin],
        ["lock", pinState.locked ? m.unlock : m.lock],
        ["passthrough", pinState.passthrough ? m.exitPassthrough : m.passthrough],
        { sep: true },
        ["opacityDown", m.opacityDown],
        ["opacityUp", m.opacityUp],
        { label: tr(COPY.pin.current).replace("{percent}", String(Math.round(pinState.opacity * 100))), static: true },
        { sep: true },
        ["close", m.close],
      ];
      return items.map((item) => {
        if (item.sep) return '<div class="menu-sep" role="separator"></div>';
        if (item.static) return `<div class="menu-item" style="min-height:22px;color:#929298;font-size:11px;cursor:default;pointer-events:none">${esc(item.label)}</div>`;
        return `<button type="button" class="menu-item" role="menuitem" data-pin-action="${item[0]}">${esc(tr(item[1]))}</button>`;
      }).join("");
    }

    function renderPinMenu(anchor) {
      const menu = pinStage.querySelector("[data-pin-menu]");
      if (!menu || !pinState) return;
      menu.innerHTML = pinMenuHtml();
      menu.hidden = false;
      const sr = screen.getBoundingClientRect();
      const mw = menu.offsetWidth;
      const mh = menu.offsetHeight;
      let left = anchor.left;
      let top = anchor.top;
      left = clamp(left, 8, Math.max(8, sr.width - mw - 8));
      if (top + mh > sr.height - 8) top = Math.max(8, sr.height - mh - 8);
      menu.style.left = `${left}px`;
      menu.style.top = `${top}px`;
      pinMenuPos = { left, top };
    }

    function closePinMenu() {
      const menu = pinStage.querySelector("[data-pin-menu]");
      if (menu) menu.hidden = true;
      pinMenuPos = null;
    }

    function togglePinPassthrough() {
      if (!pinState) return;
      pinState.passthrough = !pinState.passthrough;
      applyPinStyles();
      showPinStatus(pinState.passthrough ? COPY.pin.statuses.passOn : COPY.pin.statuses.passOff);
    }

    function togglePinLock() {
      if (!pinState) return;
      pinState.locked = !pinState.locked;
      applyPinStyles();
      showPinStatus(pinState.locked ? COPY.pin.statuses.locked : COPY.pin.statuses.unlocked);
    }

    function togglePinTopmost() {
      if (!pinState) return;
      pinState.topmost = !pinState.topmost;
      showPinStatus(pinState.topmost ? COPY.pin.statuses.pinned : COPY.pin.statuses.unpinned);
    }

    function adjustPinOpacity(delta) {
      if (!pinState) return;
      pinState.opacity = clamp(pinState.opacity + delta, 0.1, 1);
      applyPinStyles();
      showPinStatus(tr(COPY.pin.statuses.opacity).replace("{percent}", String(Math.round(pinState.opacity * 100))));
    }

    function handlePinAction(action) {
      if (!pinState) return;
      const s = COPY.pin.statuses;
      switch (action) {
        case "copyImage":
          showPinStatus(s.copiedImage);
          closePinMenu();
          break;
        case "saveImage":
          showPinStatus(s.savedImage);
          closePinMenu();
          break;
        case "copyOriginal":
          showPinStatus(s.copiedOriginal);
          closePinMenu();
          break;
        case "saveOriginal":
          showPinStatus(s.savedOriginal);
          closePinMenu();
          break;
        case "thumbnail":
          pinState.thumbnail = !pinState.thumbnail;
          showPinStatus(pinState.thumbnail ? s.thumbnailOn : s.thumbnailOff);
          closePinMenu();
          break;
        case "brightnessUp":
          pinState.brightness = clamp(pinState.brightness * 1.1, 0.2, 3);
          applyPinStyles();
          showPinStatus(s.brightnessUp);
          closePinMenu();
          break;
        case "brightnessDown":
          pinState.brightness = clamp(pinState.brightness * 0.9, 0.2, 3);
          applyPinStyles();
          showPinStatus(s.brightnessDown);
          closePinMenu();
          break;
        case "restore":
          pinState.brightness = 1;
          pinState.thumbnail = false;
          applyPinStyles();
          showPinStatus(s.restored);
          closePinMenu();
          break;
        case "resetZoom":
          pinState.zoom = 1;
          applyPinStyles();
          showPinStatus(s.zoomReset);
          closePinMenu();
          break;
        case "topmost":
          togglePinTopmost();
          closePinMenu();
          break;
        case "lock":
          togglePinLock();
          closePinMenu();
          break;
        case "passthrough":
          togglePinPassthrough();
          closePinMenu();
          break;
        case "opacityDown":
          adjustPinOpacity(-0.05);
          if (pinMenuPos) renderPinMenu(pinMenuPos);
          break;
        case "opacityUp":
          adjustPinOpacity(0.05);
          if (pinMenuPos) renderPinMenu(pinMenuPos);
          break;
        case "close":
          closePinMenu();
          pinStage.hidden = true;
          pinState = null;
          closeOverlay(COPY.closed.pin);
          break;
        default:
          break;
      }
    }

    function openPin() {
      if (view !== "overlay" || !hasSelection) return;
      cancelTextEditor();
      closeToolMenu();
      if (ocrOpen) clearOcrResult(true);
      closeOcrMenu();
      hdrWindow.hidden = true;
      hdrOpen = false;
      if (qrOpen) closeQrWindow();
      const sr = screen.getBoundingClientRect();
      const px = {
        left: (selectionRect.x / 100) * sr.width,
        top: (selectionRect.y / 100) * sr.height,
        width: (selectionRect.w / 100) * sr.width,
        height: (selectionRect.h / 100) * sr.height,
      };
      const clone = content.cloneNode(true);
      clone.querySelectorAll(".ocr-layer, .qr-layer, .anno-text-editor").forEach((node) => node.remove());
      const computedFilter = getComputedStyle(content).filter;
      if (computedFilter && computedFilter !== "none") clone.style.filter = computedFilter;
      clone.style.pointerEvents = "none";
      if (selection.style.getPropertyValue("--hdr-filter")) {
        clone.style.filter = getComputedStyle(content).filter;
      }

      pinStage.innerHTML = `<div class="pin-window" data-pin-window tabindex="0" role="group" aria-label="${esc(lang === "zh" ? "悬浮贴图，右键打开菜单" : "Floating pin, right-click for the menu")}"></div>
        <div class="pin-passthrough" data-pin-passthrough hidden><span>${esc(COPY.pin.bar)}</span><button type="button" class="egui-btn" data-pin-exit-pass>${esc(COPY.pin.exitBar)}</button></div>
        <div class="pin-menu" data-pin-menu role="menu" hidden></div>
        <div class="pin-status" data-pin-status aria-live="polite"></div>`;
      const pinWindow = pinStage.querySelector("[data-pin-window]");
      pinWindow.appendChild(clone);

      pinState = {
        left: px.left,
        top: px.top,
        width: px.width,
        height: px.height,
        zoom: 1,
        opacity: 1,
        brightness: 1,
        topmost: true,
        locked: false,
        passthrough: false,
        thumbnail: false,
      };
      view = "pin";
      screen.dataset.view = "pin";
      demo.dataset.view = "pin";
      pinStage.hidden = false;
      applyPinStyles();
      updateToolbar();
      updateTour();

      const pinExit = pinStage.querySelector("[data-pin-exit-pass]");
      if (pinExit) {
        pinExit.addEventListener("click", () => {
          if (!pinState) return;
          pinState.passthrough = false;
          applyPinStyles();
          showPinStatus(COPY.pin.statuses.passOff);
        });
      }

      pinWindow.addEventListener("pointerdown", (event) => {
        if (!pinState || event.button !== 0 || pinState.locked || pinState.passthrough) return;
        event.preventDefault();
        closePinMenu();
        pinWindow.focus({ preventScroll: true });
        const sr2 = screen.getBoundingClientRect();
        const start = { x: event.clientX, y: event.clientY, left: pinState.left, top: pinState.top };
        beginWindowDrag(
          (moveEvent) => {
            const dx = moveEvent.clientX - start.x;
            const dy = moveEvent.clientY - start.y;
            const effW = pinState.width * pinState.zoom;
            const effH = pinState.height * pinState.zoom;
            pinState.left = clamp(start.left + dx, 0, Math.max(0, sr2.width - effW));
            pinState.top = clamp(start.top + dy, 0, Math.max(0, sr2.height - effH));
            applyPinStyles();
          }
        );
      });

      pinWindow.addEventListener("wheel", (event) => {
        if (!pinState) return;
        event.preventDefault();
        if (event.ctrlKey || event.metaKey) {
          adjustPinOpacity(event.deltaY > 0 ? -0.05 : 0.05);
        } else {
          pinState.zoom = clamp(pinState.zoom + (event.deltaY > 0 ? -0.1 : 0.1), 0.2, 4);
          applyPinStyles();
          showPinStatus(tr(COPY.pin.statuses.zoom).replace("{percent}", String(Math.round(pinState.zoom * 100))));
        }
      }, { passive: false });

      pinWindow.addEventListener("contextmenu", (event) => {
        if (!pinState || pinState.passthrough) return;
        event.preventDefault();
        event.stopPropagation();
        const sr2 = screen.getBoundingClientRect();
        renderPinMenu({ left: event.clientX - sr2.left, top: event.clientY - sr2.top });
      });

      const pinMenu = pinStage.querySelector("[data-pin-menu]");
      pinMenu.addEventListener("click", (event) => {
        const btn = event.target.closest("[data-pin-action]");
        if (!btn) return;
        handlePinAction(btn.dataset.pinAction);
      });
    }

    /* Keyboard --------------------------------------------------------------- */

    if ("IntersectionObserver" in window) {
      demoInView = false;
      const visibility = new IntersectionObserver(
        (entries) => {
          demoInView = entries.some((entry) => entry.isIntersecting);
        },
        { threshold: 0.2 }
      );
      visibility.observe(demo);
    }

    document.addEventListener("pointerdown", (event) => {
      const target = event.target;
      if (!toolMenu.hidden && !target.closest("[data-tool-menu]") && !target.closest(".tb-btn[data-action='group']")) closeToolMenu();
      if (!ocrMenu.hidden && !target.closest("[data-ocr-menu]") && !target.closest(".selection")) closeOcrMenu();
      if (view === "pin") {
        const pinMenu = pinStage.querySelector("[data-pin-menu]");
        if (pinMenu && !pinMenu.hidden && !target.closest("[data-pin-menu]") && !target.closest("[data-pin-window]")) closePinMenu();
      }
    });

    document.addEventListener("keydown", (event) => {
      if (!demoInView || event.defaultPrevented) return;
      const target = event.target;
      if (target instanceof HTMLElement) {
        if (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
      }
      const key = event.key.toLowerCase();
      const mod = event.ctrlKey || event.metaKey;

      if (view === "closed") return;

      if (view === "pin") {
        if (key === "escape") {
          const menu = pinStage.querySelector("[data-pin-menu]");
          if (menu && !menu.hidden) {
            closePinMenu();
            return;
          }
          if (pinState && !pinState.locked) {
            event.preventDefault();
            closePinMenu();
            pinStage.hidden = true;
            pinState = null;
            closeOverlay(COPY.closed.pin);
          }
          return;
        }
        if (mod || event.altKey || !pinState) return;
        if (key === "p") {
          event.preventDefault();
          togglePinPassthrough();
        } else if (key === "l") {
          event.preventDefault();
          togglePinLock();
        } else if (key === "t") {
          event.preventDefault();
          togglePinTopmost();
        } else if (key === "7") {
          event.preventDefault();
          pinState.brightness = clamp(pinState.brightness * 1.1, 0.2, 3);
          applyPinStyles();
          showPinStatus(COPY.pin.statuses.brightnessUp);
        } else if (key === "8") {
          event.preventDefault();
          pinState.brightness = clamp(pinState.brightness * 0.9, 0.2, 3);
          applyPinStyles();
          showPinStatus(COPY.pin.statuses.brightnessDown);
        } else if (key === "0") {
          event.preventDefault();
          pinState.brightness = 1;
          applyPinStyles();
          showPinStatus(COPY.pin.statuses.restored);
        } else if (key === "r") {
          event.preventDefault();
          pinState.thumbnail = !pinState.thumbnail;
          showPinStatus(pinState.thumbnail ? COPY.pin.statuses.thumbnailOn : COPY.pin.statuses.thumbnailOff);
        } else if (key === "c" && !event.shiftKey) {
          event.preventDefault();
          showPinStatus(COPY.pin.statuses.copiedImage);
        } else if (key === "s") {
          event.preventDefault();
          showPinStatus(COPY.pin.statuses.savedImage);
        }
        return;
      }

      if (key === "escape") {
        if (!toolMenu.hidden) {
          closeToolMenu();
          event.preventDefault();
          return;
        }
        if (!ocrMenu.hidden) {
          closeOcrMenu();
          event.preventDefault();
          return;
        }
        if (ocrOpen) {
          event.preventDefault();
          exitOcrMode();
          return;
        }
        if (tool === "polyline" && draft) {
          draft = null;
          renderAnnotations();
          event.preventDefault();
          return;
        }
        event.preventDefault();
        closeOverlay(COPY.closed.exit);
        return;
      }

      if (tool === "polyline" && draft && key === "enter") {
        event.preventDefault();
        finishPolyline();
        return;
      }

      if (mod) {
        if (key === "z" && event.shiftKey) {
          event.preventDefault();
          redo();
        } else if (key === "z") {
          event.preventDefault();
          undo();
        } else if (key === "y") {
          event.preventDefault();
          redo();
        } else if (key === "c" && !event.shiftKey) {
          event.preventDefault();
          if (ocrOpen && getOcrSelectedText()) copyOcrSelection();
          else closeOverlay(COPY.closed.copy);
        } else if (key === "s" && event.shiftKey) {
          event.preventDefault();
          closeOverlay(COPY.closed.quickSave);
        } else if (key === "s") {
          event.preventDefault();
          closeOverlay(COPY.closed.save);
        }
        return;
      }

      if (event.altKey) return;

      if (key === "1") {
        event.preventDefault();
        setTool("select");
      } else if (key === "2") {
        event.preventDefault();
        cycleGroup("geometry");
      } else if (key === "3") {
        event.preventDefault();
        cycleGroup("arrow");
      } else if (key === "4") {
        event.preventDefault();
        cycleGroup("pencil");
      } else if (key === "5") {
        event.preventDefault();
        setTool("text");
      } else if (key === "6") {
        event.preventDefault();
        setTool("number");
      } else if (key === "7") {
        event.preventDefault();
        cycleGroup("privacy");
      } else if (key === "8") {
        event.preventDefault();
        setTool("eraser");
      } else if (key === "h") {
        event.preventDefault();
        toggleHdr();
      } else if (key === "o") {
        event.preventDefault();
        toggleOcr();
      } else if (key === "t") {
        event.preventDefault();
        openPin();
      } else if (key === "[" && hdrOpen) {
        event.preventDefault();
        hdr.exposure = clamp(hdr.exposure - 0.125, 0.1, 4);
        syncHdrInputs();
        applyHdrPreview();
      } else if (key === "]" && hdrOpen) {
        event.preventDefault();
        hdr.exposure = clamp(hdr.exposure + 0.125, 0.1, 4);
        syncHdrInputs();
        applyHdrPreview();
      } else if ((key === "z" || key === "x") && tool === "number") {
        event.preventDefault();
        nextNumber = Math.max(1, nextNumber + (key === "x" ? 1 : -1));
        const out = styleRow.querySelector("[data-next-value]");
        if (out) out.textContent = formatNumber(nextNumber, currentStyle().numberForm);
      } else if (key === "c" && tool === "select") {
        /* Color picker requires the magnifier; keep browser copy untouched here. */
      }
    });

    /* Quick try chips -------------------------------------------------------- */

    tourChips.forEach((chip) => {
      chip.addEventListener("click", () => {
        const action = chip.dataset.tour;
        if (action === "reset") {
          resetDemo();
          return;
        }
        if (view !== "overlay" || !hasSelection) {
          resetSession({ selection: true });
        }
        closeToolMenu();
        closeOcrMenu();
        if (action === "hdr") {
          toggleHdr(true);
        } else if (action === "ocr") {
          if (!ocrOpen) startOcr();
        } else if (action === "qr") {
          if (ocrOpen) resetSession({ selection: true });
          openQrResult(0);
        } else if (action === "annotate") {
          groupLast.geometry = "rect";
          setTool("rect");
        } else if (action === "pin") {
          if (!hasSelection) resetSession({ selection: true });
          openPin();
        }
      });
    });

    /* Layout observers ------------------------------------------------------- */

    if ("ResizeObserver" in window) {
      const observer = new ResizeObserver(() => {
        updateCompactLayout();
        if (view === "overlay") {
          renderAnnotations();
          renderQrMarkers();
          if (ocrOpen) renderOcrBoxes();
          positionToolbar();
        }
      });
      observer.observe(screen);
      observer.observe(content);
    } else {
      window.addEventListener("resize", () => {
        updateCompactLayout();
        renderAnnotations();
        renderQrMarkers();
        if (ocrOpen) renderOcrBoxes();
        positionToolbar();
      });
    }

    if (document.fonts && document.fonts.ready) {
      document.fonts.ready.then(() => {
        if (view === "overlay") {
          renderAnnotations();
          renderQrMarkers();
          if (ocrOpen) renderOcrBoxes();
          positionToolbar();
        }
      });
    }

    /* Initial state ---------------------------------------------------------- */

    makeWindowDraggable(hdrWindow);
    makeWindowDraggable(ocrWindow);
    makeWindowDraggable(qrWindow);
    renderToolbarShell();
    renderHints();
    styles = {};
    resetSession({ selection: true });
    window.requestAnimationFrame(() => {
      updateCompactLayout();
      positionToolbar();
      renderQrMarkers();
    });
  }

  function initDocs() {
    const copyButtons = Array.from(document.querySelectorAll("[data-copy-code]"));
    const copyIdle = lang === "zh" ? "复制" : "Copy";
    const copyDone = lang === "zh" ? "已复制" : "Copied";
    const copyFail = lang === "zh" ? "复制失败" : "Failed";

    copyButtons.forEach((button) => {
      let timer = 0;
      button.addEventListener("click", async () => {
        const block = button.closest(".code-block");
        const code = block ? block.querySelector("pre code") : null;
        if (!code) return;
        const ok = await copyText(code.textContent || "");
        window.clearTimeout(timer);
        button.classList.toggle("is-copied", ok);
        button.textContent = ok ? copyDone : copyFail;
        timer = window.setTimeout(() => {
          button.classList.remove("is-copied");
          button.textContent = copyIdle;
        }, 1800);
      });
    });

    const toc = document.querySelector("[data-doc-toc]");
    if (!toc) return;
    const links = Array.from(toc.querySelectorAll('a[href^="#"]'));
    const targets = links
      .map((link) => {
        const id = link.getAttribute("href").slice(1);
        const el = id ? document.getElementById(id) : null;
        return el ? { id, el, link } : null;
      })
      .filter(Boolean);
    if (!targets.length) return;

    function setActive(id) {
      targets.forEach((item) => {
        const active = item.id === id;
        item.link.classList.toggle("is-active", active);
        if (active) item.link.setAttribute("aria-current", "location");
        else item.link.removeAttribute("aria-current");
      });
    }

    let ticking = false;
    function updateActiveToc() {
      ticking = false;
      const threshold = 124;
      let activeId = targets[0].id;
      const atBottom =
        window.innerHeight + window.scrollY >=
        document.documentElement.scrollHeight - 4;
      if (atBottom) {
        activeId = targets[targets.length - 1].id;
      } else {
        for (const item of targets) {
          if (item.el.getBoundingClientRect().top <= threshold) {
            activeId = item.id;
          }
        }
      }
      setActive(activeId);
    }
    function onScrollOrResize() {
      if (!ticking) {
        ticking = true;
        window.requestAnimationFrame(updateActiveToc);
      }
    }
    window.addEventListener("scroll", onScrollOrResize, { passive: true });
    window.addEventListener("resize", onScrollOrResize, { passive: true });
    updateActiveToc();
  }

  initPerf();
  initDemo();
  initDocs();
})();
