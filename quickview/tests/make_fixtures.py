"""Generate sample fixtures for manual QuickView testing.

Requires: pip install python-docx openpyxl python-pptx pillow pymupdf
Run:  python tests/make_fixtures.py
"""
import os
import sys
import zipfile

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

from docx import Document
from openpyxl import Workbook
from PIL import Image, ImageDraw, ImageFont
from pptx import Presentation
from pptx.util import Inches

out = r"H:\AI开发工具\quickview\tests\fixtures"
os.makedirs(out, exist_ok=True)
p = lambda name: os.path.join(out, name)


def _font(size):
    for fp in [r"C:\Windows\Fonts\msyh.ttc", r"C:\Windows\Fonts\simhei.ttf"]:
        try:
            return ImageFont.truetype(fp, size)
        except Exception:
            pass
    return ImageFont.load_default()


def make_demo_images():
    os.makedirs(p("images"), exist_ok=True)
    img = Image.new("RGB", (640, 320), (244, 247, 252))
    d = ImageDraw.Draw(img)
    for y in range(320):
        t = y / 319
        d.line([(0, y), (640, y)], fill=(int(37 + 60 * t), int(99 + 100 * t), int(235 - 40 * t)))
    d.rounded_rectangle([40, 40, 600, 280], radius=24, fill=(255, 255, 255), outline=(203, 213, 225), width=2)
    d.ellipse([70, 86, 190, 206], fill=(251, 191, 36))
    d.rectangle([220, 96, 560, 136], fill=(37, 99, 235))
    d.rectangle([220, 160, 480, 184], fill=(148, 163, 184))
    d.rectangle([220, 204, 520, 228], fill=(203, 213, 225))
    d.text((62, 232), "QuickView 图片预览", font=_font(26), fill=(15, 23, 42))
    img.save(p("images/demo.png"))

    img2 = Image.new("RGB", (900, 560), (240, 244, 248))
    d2 = ImageDraw.Draw(img2)
    for i in range(0, 900, 60):
        d2.line([(i, 0), (i, 560)], fill=(226, 232, 240))
    for j in range(0, 560, 60):
        d2.line([(0, j), (900, j)], fill=(226, 232, 240))
    d2.ellipse([90, 90, 330, 330], fill=(59, 130, 246))
    d2.polygon([(430, 420), (640, 120), (800, 420)], fill=(16, 185, 129))
    d2.text((90, 452), "PNG 示意图 900×560", font=_font(30), fill=(15, 23, 42))
    img2.save(p("sample.png"))
    img2.save(p("sample.jpg"), quality=88)
    img2.save(p("sample.webp"), quality=85)


make_demo_images()

# ---------- markdown ----------
md = """# QuickView 测试文档

这是一段 **加粗**、*斜体* 和 `inline code` 混排的正文，还有一个 [链接](https://anydoc.wiki/) 与 ~~删除线~~。

## 功能列表

- 支持 Word / PowerPoint / Excel
- 支持 PDF 与 EPUB
  - 嵌套项目
- [x] 已完成任务
- [ ] 待办任务

1. 第一步
2. 第二步

> 引用块：所有转换都在本机完成，文件不会上传。

### 表格

| 格式 | 扩展名 | 说明 |
| --- | --- | --- |
| Word | .docx | 标题与段落 |
| Excel | .xlsx | 多工作表 |
| PDF | .pdf | 文本型 PDF |

### 代码块

```rust
fn main() {
    println!("Hello QuickView");
}
```

---

![示意图](images/demo.png)
"""
open(p("sample.md"), "w", encoding="utf-8").write(md)

# ---------- plain text ----------
open(p("sample.txt"), "w", encoding="utf-8").write(
    "QuickView 纯文本示例\n第二行：UTF-8 编码，自动换行的长段落 " + "很长的内容 " * 30 + "\n"
)
open(p("gbk.txt"), "wb").write("这是 GBK 编码的中文文本文件。\n第二行内容。\n".encode("gb18030"))
open(p("sample.json"), "w", encoding="utf-8").write(
    '{\n  "name": "QuickView",\n  "version": "0.1.0",\n  "features": ["fast", "low-memory", "offline"],\n  "nested": { "ok": true, "count": 3 }\n}\n'
)
open(p("sample.csv"), "w", encoding="utf-8").write(
    "姓名,部门,城市,备注\n张三,研发部,杭州,负责核心模块\n李四,测试部,上海,自动化测试\n王五,产品部,北京,需求分析\n"
)

# ---------- RTF ----------
rtf = r"""{\rtf1\ansi\ansicpg936\deff0{\fonttbl{\f0\fnil\fcharset134 SimSun;}}
\pard\fs32\b QuickView RTF Sample\b0\par
\pard\fs24 This is a simple RTF document.\par
\pard \u20013?\u25991?\u27979?\u35797? - CJK via unicode escapes.\par
}"""
open(p("sample.rtf"), "w", encoding="ascii").write(rtf)

# ---------- DOCX ----------
doc = Document()
doc.add_heading("QuickView Word 测试文档", level=1)
doc.add_paragraph("这是一个由 python-docx 生成的示例文档，用于验证 anydoc 的 Word 转换效果。段落中包含加粗内容。")
doc.add_heading("一、功能概览", level=2)
for t in ["支持 .docx 转 Markdown", "保留标题层级", "表格转为 GFM 表格"]:
    doc.add_paragraph(t, style="List Bullet")
doc.add_heading("二、数据表格", level=2)
tbl = doc.add_table(rows=3, cols=3)
data = [["格式", "扩展名", "说明"], ["Word", ".docx", "段落与标题"], ["Excel", ".xlsx", "多工作表"]]
for r, row in enumerate(data):
    for c, val in enumerate(row):
        tbl.cell(r, c).text = val
doc.add_heading("三、代码", level=2)
doc.add_paragraph("print('hello from docx')")
doc.add_heading("四、内嵌图片", level=2)
doc.add_paragraph("下面这张图是嵌入在 Word 文档里的 PNG 图片：")
doc.add_picture(p("images/demo.png"), width=Inches(4.2))
cap = doc.add_paragraph()
r1 = cap.add_run("图 1：")
r1.bold = True
r2 = cap.add_run("QuickView 直接渲染嵌入图片")
r2.italic = True
doc.save(p("sample.docx"))

# ---------- XLSX ----------
wb = Workbook()
ws = wb.active
ws.title = "人员名单"
ws.append(["姓名", "部门", "城市"])
ws.append(["张三", "研发部", "杭州"])
ws.append(["李四", "测试部", "上海"])
ws2 = wb.create_sheet("销售数据")
ws2.append(["月份", "销售额", "同比"])
ws2.append(["1月", 12000, "12%"])
ws2.append(["2月", 15000, "18%"])
wb.save(p("sample.xlsx"))

# ---------- PPTX ----------
prs = Presentation()
s1 = prs.slides.add_slide(prs.slide_layouts[0])
s1.shapes.title.text = "QuickView 演示文稿测试"
s1.placeholders[1].text = "由 python-pptx 生成，用于验证 anydoc 的 PPTX 转换"
s2 = prs.slides.add_slide(prs.slide_layouts[1])
s2.shapes.title.text = "核心特性"
tf = s2.placeholders[1].text_frame
tf.text = "本地转换，不上传文件"
for t in ["支持 14 种文档格式", "低内存占用", "一键右键查看"]:
    para = tf.add_paragraph()
    para.text = t
s3 = prs.slides.add_slide(prs.slide_layouts[5])
s3.shapes.title.text = "数据对比"
tbl = s3.shapes.add_table(3, 3, Inches(1), Inches(2), Inches(6), Inches(2)).table
rows = [["工具", "内存占用", "离线可用"], ["QuickView", "低", "是"], ["在线转换", "高", "否"]]
for r, row in enumerate(rows):
    for c, val in enumerate(row):
        tbl.cell(r, c).text = val
s3.shapes.add_picture(p("images/demo.png"), Inches(6.6), Inches(4.1), width=Inches(2.9))
prs.save(p("sample.pptx"))


# ---------- PDF (handcrafted) ----------
def build_pdf(path):
    objs = []
    objs.append(b"<< /Type /Catalog /Pages 2 0 R >>")
    objs.append(b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    objs.append(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
    )
    stream = (
        b"BT /F1 22 Tf 72 720 Td (QuickView PDF Sample) Tj ET\n"
        b"BT /F1 12 Tf 72 690 Td (This is a text-based PDF generated for conversion tests.) Tj ET\n"
        b"BT /F1 12 Tf 72 672 Td (AnyDoc should extract these lines as Markdown.) Tj ET\n"
    )
    objs.append(b"<< /Length " + str(len(stream)).encode() + b" >>\nstream\n" + stream + b"endstream")
    objs.append(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = [0]
    for i, body in enumerate(objs, start=1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objs)+1}\n".encode()
    out += b"0000000000 65535 f \n"
    for off in offsets[1:]:
        out += f"{off:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objs)+1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    open(path, "wb").write(out)


build_pdf(p("sample.pdf"))


# ---------- EPUB ----------
def build_epub(path):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        z.writestr(
            "META-INF/container.xml",
            '<?xml version="1.0" encoding="UTF-8"?>\n<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>',
        )
        z.writestr(
            "OEBPS/content.opf",
            """<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:quickview-test-1</dc:identifier>
<dc:title>QuickView EPUB 测试书</dc:title>
<dc:creator>QuickView</dc:creator>
<dc:language>zh-CN</dc:language>
<meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="c1"/><itemref idref="c2"/></spine>
</package>""",
        )
        z.writestr(
            "OEBPS/nav.xhtml",
            """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>目录</title></head><body>
<nav epub:type="toc"><ol><li><a href="chapter1.xhtml">第一章 快速开始</a></li><li><a href="chapter2.xhtml">第二章 进阶用法</a></li></ol></nav>
</body></html>""",
        )
        z.writestr(
            "OEBPS/chapter1.xhtml",
            """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>第一章</title></head><body>
<h1>第一章 快速开始</h1>
<p>QuickView 是一个本地文件快速查看工具，基于 anydoc 与 egui 实现。</p>
<p>它支持 <strong>Word</strong>、<em>PowerPoint</em>、Excel、PDF 和 EPUB 等格式。</p>
<ul><li>打开速度快</li><li>占用内存少</li><li>完全离线</li></ul>
</body></html>""",
        )
        z.writestr(
            "OEBPS/chapter2.xhtml",
            """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>第二章</title></head><body>
<h1>第二章 进阶用法</h1>
<p>在资源管理器中右键任意文件，选择“用 QuickView 快速查看”。</p>
<blockquote><p>提示：也可以把多个文件拖进窗口。</p></blockquote>
</body></html>""",
        )


build_epub(p("sample.epub"))


# ---------- ODT (minimal) ----------
def build_odt(path):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr(
            zipfile.ZipInfo("mimetype"),
            "application/vnd.oasis.opendocument.text",
            compress_type=zipfile.ZIP_STORED,
        )
        z.writestr(
            "META-INF/manifest.xml",
            """<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>""",
        )
        z.writestr(
            "content.xml",
            """<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" office:version="1.2">
<office:body><office:text>
<text:h text:outline-level="1">QuickView ODT 测试标题</text:h>
<text:p>这是一个 OpenDocument 文本示例，用来验证 anydoc 的 ODT 转换。</text:p>
<text:list><text:list-item><text:p>条目一</text:p></text:list-item><text:list-item><text:p>条目二</text:p></text:list-item></text:list>
<text:p>结束段落。</text:p>
</office:text></office:body>
</office:document-content>""",
        )


build_odt(p("sample.odt"))

# ---------- 中文多页 PDF（含矢量图形与内嵌图片，PyMuPDF 生成） ----------
def build_cn_pdf(path):
    try:
        import pymupdf as fitz
    except Exception:
        import fitz
    pdf = fitz.open()
    page = pdf.new_page(width=595, height=842)
    page.insert_text((56, 84), "QuickView 中文 PDF 原始版面测试", fontsize=22, fontname="china-s", color=(0.1, 0.1, 0.4))
    page.insert_text((56, 122), "这一页由 PyMuPDF 生成，包含中文段落、矢量图形与内嵌图片。", fontsize=12, fontname="china-s")
    page.insert_text((56, 144), "QuickView 直接按原始版面渲染页面，而不是转成 Markdown 文本。", fontsize=12, fontname="china-s")
    page.draw_rect(fitz.Rect(56, 170, 539, 250), color=(0.15, 0.39, 0.92), width=1.5, fill=(0.93, 0.95, 1.0))
    page.insert_text((70, 200), "• 矢量图形：蓝色边框 + 浅蓝底色", fontsize=12, fontname="china-s")
    page.insert_text((70, 224), "• 中文字体：未嵌入时用系统黑体回退", fontsize=12, fontname="china-s")
    page.insert_image(fitz.Rect(56, 270, 539, 511), filename=p("images/demo.png"))
    page.insert_text((56, 535), "图：内嵌 PNG 图片（随页面一起栅格化）", fontsize=10, fontname="china-s", color=(0.4, 0.4, 0.4))
    page2 = pdf.new_page(width=595, height=842)
    page2.insert_text((56, 84), "Page 2 — Second page", fontsize=20, fontname="helv")
    page2.insert_text((56, 120), "This page verifies multi-page scrolling and lazy rendering.", fontsize=12, fontname="helv")
    pdf.save(path)
    pdf.close()


build_cn_pdf(p("sample_cn.pdf"))

# ---------- empty & binary-ish unsupported ----------
open(p("empty.txt"), "w").write("")
open(p("binary.bin"), "wb").write(bytes([0, 1, 2, 3, 255, 254, 0, 99, 1, 2, 3]))
print("fixtures:", sorted(os.listdir(out)))
