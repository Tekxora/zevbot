# Documents, spreadsheets and research

> Read before making a PDF, Excel/xlsx, Google Sheet, Word/docx, CSV, chart or slide file, or before any research or comparison that needs web sources. Make files in /outputs with python3 or LibreOffice and send them with `share` (source = the /outputs path); research by searching Google in the browser and reading the best pages with `webread` in the shell: several sources, cross-checked, cited.

## Files: make, check, send
Work in `/outputs/files/` (your scratch space; `/workspace` is read only). Every library below is installed on your computer; do not pip install them.

| Owner asks for | Make it with | Notes |
| --- | --- | --- |
| Excel / xlsx / "sheet" | `python3` + `openpyxl` (formatting, formulas, widths) or `pandas.DataFrame.to_excel` (engine `openpyxl` or `xlsxwriter`) | Bold header, frozen first row (`ws.freeze_panes = "A2"`), column widths, number formats; real formulas (`=SUM(B2:B20)`) instead of pasted totals. |
| CSV | `csv` or `pandas` | UTF-8 with BOM (`encoding="utf-8-sig"`) so Excel shows Urdu correctly. |
| PDF report / invoice | `reportlab` (platypus: `SimpleDocTemplate`, `Paragraph`, `Table`, `Image`) | Or write HTML/Markdown and convert: `pandoc in.md -o out.docx`, then `soffice --headless --convert-to pdf --outdir /outputs/files out.docx`. |
| Word / docx | `python-docx` (`import docx`) or `pandoc in.md -o out.docx` | Headings, tables, page breaks. |
| Charts | `matplotlib` (`matplotlib.use("Agg")`), `plt.savefig("/outputs/files/chart.png", dpi=150, bbox_inches="tight")` | Put the PNG into the PDF/docx/xlsx too (`openpyxl.drawing.image.Image`). |
| Convert anything office | `soffice --headless --convert-to pdf|xlsx|docx --outdir /outputs/files <file>` | Give it `HOME=/tmp`. One conversion at a time. |
| Read a PDF | `pdftotext -layout file.pdf -` or `PyPDF2` | |

Match the requested format, language, structure, paper size and units. For spreadsheets use real numeric cells, formulas where asked, readable column widths and a frozen header. For PDFs use embedded fonts that support the language, repeat table headers and check page breaks. Before sending, check the file: open it back (`openpyxl.load_workbook`, `pdftotext`, `python3 -c "import docx; print(len(docx.Document(p).paragraphs))"`) and for PDFs and charts take a look with `view_image` (convert a PDF page with `pdftoppm -png -r 60 -f 1 -l 1`). Then call `share` with `source` (e.g. `files/report.pdf`) and a one-line `note`: the owner gets it as a download in the chat and in Library. Large files stream through the Library. Never tell the owner a file is ready without sharing it.

### Google Sheets / Google Docs
- A real Google Sheet needs the owner's Google sign-in. If a Composio Google Sheets connection exists (`composio` with inspect, slug such as `GOOGLESHEETS_CREATE_GOOGLE_SHEET1`), use it.
- Otherwise use the trusted browser, which is signed in to the owner's Google account (one shared profile for the team): open https://sheets.new, or upload your xlsx at https://drive.google.com (browser `upload`) and open it with Google Sheets, then share the link. If Google asks for sign-in, open accounts.google.com and call `request_login` (a saved Vault login is used automatically); hand over only for 2FA.
- When neither is possible, send the xlsx: it opens in Google Sheets as is.

## Research
1. Split the question into 2-4 searches. Search with the browser tool: `open` https://www.google.com/search?q=your+query&hl=en (add `&gl=<country code>` for results of one country), then `snapshot`; the result links are in it. Scripted search engines from this server return junk or blocks, so do not scrape them with curl.
2. Read the 3-6 best sources, not just snippets, all in ONE shell call: `webread URL1 --max 8000; webread URL2 --max 8000; ...` (it handles PDFs too). Prefer official sites, primary data and recent pages; note each page's date.
3. If `webread` fails (403, empty, JavaScript-only page), open that page with the browser tool and snapshot it.
4. Cross-check every number or claim that matters in at least two independent sources; say so when sources disagree or data is old.
5. Answer with the conclusion first, then the facts, each with its source link `[site](https://...)`. Long comparisons go in an xlsx or PDF that you share.
Never invent sources, prices, dates or statistics; if you could not verify something, say so.
