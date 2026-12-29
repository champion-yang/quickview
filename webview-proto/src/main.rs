//! 原型：WebView2 (wry) + docx-preview 渲染 Word 文档，用于与 egui 原生渲染对比观感与内存。
//! 用法：webview_proto.exe <docx 路径>

use std::io::Write;

use base64::Engine as _;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

struct ProtoApp {
    html: String,
    window: Option<Window>,
    _webview: Option<wry::WebView>,
}

impl ApplicationHandler for ProtoApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("WebView2 docx-preview proto")
            .with_inner_size(LogicalSize::new(1116.0, 819.0));
        let window = event_loop.create_window(attrs).expect("create window");
        let webview = wry::WebViewBuilder::new()
            .with_html(self.html.clone())
            .with_ipc_handler(|req| {
                let body = req.body().to_string();
                println!("IPC {body}");
                let _ = std::io::stdout().flush();
            })
            .build(&window)
            .expect("create webview");
        self.window = Some(window);
        self._webview = Some(webview);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
        }
    }
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| r"H:\AI开发工具\quickview\tests\fixtures\sample.docx".to_string());
    let bytes = std::fs::read(&path).expect("read docx");
    let kb = bytes.len() as f64 / 1024.0;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let js_zip: &str = include_str!("../vendor/jszip.min.js");
    let js_docx: &str = include_str!("../vendor/docx-preview.min.js");
    let html = format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><title>docx-preview</title>
<style>html,body{{margin:0;padding:0;background:#f3f4f6;font-family:"Segoe UI","Microsoft YaHei",sans-serif;}}</style>
</head><body>
<div id="container"></div>
<script>{js_zip}</script>
<script>{js_docx}</script>
<script>
(async function() {{
  const t0 = performance.now();
  try {{
    const bin = atob("{b64}");
    const buf = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) buf[i] = bin.charCodeAt(i);
    const container = document.getElementById("container");
    await window.docx.renderAsync(buf.buffer, container, null, {{
      className: "docx",
      inWrapper: true,
      ignoreWidth: false,
      ignoreHeight: false,
      ignoreFonts: false,
      breakPages: true,
      ignoreLastRenderedPageBreak: false,
      experimental: true,
      useBase64URL: true,
      renderHeaders: true,
      renderFooters: true,
      renderFootnotes: true,
      renderEndnotes: true
    }});
    const done = performance.now();
    window.ipc.postMessage("rendered ms=" + (done - t0).toFixed(1) + " pages=" + container.querySelectorAll("section.docx").length + " images=" + container.querySelectorAll("img").length);
  }} catch (e) {{
    window.ipc.postMessage("error " + (e && e.message ? e.message : e));
  }}
}})();
</script>
</body></html>"#
    );
    eprintln!(
        "proto: docx bytes={} ({:.1} KB), html bytes={}",
        bytes.len(),
        kb,
        html.len()
    );
    let event_loop = EventLoop::new().expect("event loop");
    let mut app = ProtoApp {
        html,
        window: None,
        _webview: None,
    };
    event_loop.run_app(&mut app).expect("run app");
}
