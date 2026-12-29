# QuickView

本地、低内存、**保留原始格式**的多格式文件快速预览工具（Windows / Rust / egui）。不依赖 WebView2 / Electron，文件全程在本机内处理，不联网、不上传。

- 仓库地址：<https://github.com/champion-yang/quickview>
- 应用源码与完整说明：[`quickview/README.md`](quickview/README.md)

## 下载

- **最新版本（推荐）**：[Releases](https://github.com/champion-yang/quickview/releases/latest) · **[直接下载 quickview.exe](https://github.com/champion-yang/quickview/releases/latest/download/quickview.exe)**（Windows 10/11 x64，单文件免安装，约 21.2 MB；当前为 v0.1.0）
- 也可以直接使用仓库中的 [`quickview/dist/quickview.exe`](quickview/dist/quickview.exe)（与 Release 附件为同一构建）
- **SHA-256（v0.1.0）**：`74e137522a353c988ff3dd7b127437871d1116b75c356ebdb324e36627e2f656`

```bat
quickview.exe --install             :: 安装右键菜单
quickview.exe --install-autostart   :: 开机常驻，资源管理器选中文件按空格即可预览
```

![QuickView - Word 预览](quickview/docs/screenshots/word.png)

| 欢迎页 | Excel | PowerPoint |
| --- | --- | --- |
| ![欢迎页](quickview/docs/screenshots/welcome.png) | ![Excel](quickview/docs/screenshots/excel.png) | ![PowerPoint](quickview/docs/screenshots/powerpoint.png) |
| PDF（原始版面） | Markdown（本地图片） | 图片 |
| ![PDF](quickview/docs/screenshots/pdf.png) | ![Markdown](quickview/docs/screenshots/markdown.png) | ![图片](quickview/docs/screenshots/image.png) |

## 主要特性

- **类 QuickLook 的空格预览**：`quickview.exe --install-autostart` 常驻后，在资源管理器选中文件按 `空格` 弹出预览，再按 `空格` / `Esc` 隐藏；`Enter` 用默认程序打开，`←/→` 切换同目录文件
- **右键菜单**：“用 QuickView 快速查看”（`quickview.exe --install`，写在 HKCU，无需管理员）
- **保留原始格式的预览**：Word（.docx）按页面版式渲染；PowerPoint（.pptx）按幻灯片画布绘制形状 / 文本框 / 表格 / 图片；Excel（.xlsx / .xlsm）按列宽行高与单元格样式绘制工作表网格；PDF 用纯 Rust 的 hayro 逐页渲染原始版面；图片按原始像素显示；Markdown / 文本 / 代码原生排版
- **低内存**：单个可执行文件，实测打开文档约 47 MB 私有内存（同场景 WebView2 + docx-preview 约 200 MB）
- **易用**：`Ctrl + 鼠标滚轮` 缩放内容、`Ctrl+C` 复制文件（无文字选区时）/ 选中文字、`Ctrl+Shift+C` 复制路径、`Enter` 打开、置顶开关、窗口位置记忆、单实例转交

## 快速开始

```bat
quickview.exe --install             :: 安装右键菜单
quickview.exe --install-autostart   :: 开机常驻（空格预览）
quickview.exe 任意文件               :: 直接打开查看
```

构建、快捷键、支持格式与已知限制详见 [`quickview/README.md`](quickview/README.md)。
