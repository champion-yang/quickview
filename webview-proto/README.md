# webview-proto — 方案 B 原型（WebView2 / wry + docx-preview）

用于评估「WebView2 + docx-preview」与 QuickView 原生 egui 渲染的观感与内存差异。

## 结构
- `src/main.rs`：winit 窗口 + wry WebView2；把 docx 以 base64 内联进 HTML，调用 `docx.renderAsync()` 渲染，经 IPC 回报渲染耗时 / 页数 / 图片数。
- `vendor/`：从 npm 下载的浏览器版 JS（全部内联进 exe，离线运行、不联网）
  - `docx-preview.min.js`（0.4.1，75 KB）
  - `jszip.min.js`（3.10.2，98 KB）

## 构建 / 运行
```cmd
:: 使用 QuickView 同一套 gnu 工具链 + ASCII 目标目录（见 quickview\build.cmd 的环境）
cargo build --release
:: 运行时需要把 WebView2Loader.dll 放到 exe 旁边（webview2-com-sys x64 目录自带）
webview_proto.exe <docx 路径>
```
本机实测（docx 43.9 KB，1 页 1 图）：

| 指标 | WebView2 + docx-preview | QuickView 原生 egui |
| --- | --- | --- |
| 进程数 | 7（浏览器/渲染/GPU/工具进程） | 1 |
| 工作集合计 | 453.8 MB | 96.7 MB |
| 私有提交合计 | 200.9 MB | 47.3 MB |
| 窗口出现 | 0.08–0.11 s | 0.14–0.17 s |
| 启动→内容就绪 | 0.93 s（其中 JS 渲染 102.5 ms） | ≈0.2 s（加载 11.3 ms） |
| 额外依赖 | 系统 WebView2 Runtime（本机 159.0.4402.78） | 无 |

复杂版式 docx（页眉/页脚/彩色上下标/居中/编号列表/Table Grid 表格底纹/分页 2 页）：
docx-preview 渲染 41.6 ms、启动→IPC 0.64 s、工作集 446 MB、私有 193 MB，观感接近 Word（表头底纹、边框、页眉、编号均正确）。
