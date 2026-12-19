# Spreadsheet previews

Open an Excel `.xlsx`, `.xlsm`, `.xls` or `.xlsb` file, or an OpenDocument `.ods`
workbook, from Explorer or **Ctrl+P**. It opens in a read-only editor tab. Local
and SSH files use the same bundled desktop decoder; Excel, LibreOffice and remote
conversion tools are not required.

- Select a worksheet with the tabs below the grid.
- Drag a column heading's right edge to resize it. Scroll in either direction or
  enter an address such as `C1000` and click **Go**.
- Click a cell, or drag/Shift-click to select a range. **Copy selection** and
  **Ctrl+C** copy tab-separated values, including values hidden by narrow columns.
- Use **Find in sheet** or **Ctrl+F**, then **Previous** and **Next**.
- Use the zoom percentage or **Fullscreen** / **F11**; **Escape** exits fullscreen.
- **Reload** reads the latest file while preserving the selected worksheet.
  A failed reload keeps the last usable preview.

The formula bar shows the selected cell's saved formula or value. Formulas use
cached results from the workbook: RODE does not calculate formulas, run macros,
update external links or edit the original file. Formatting support includes
cell text/fills and common number formats in modern Excel files. Charts, embedded
objects, merged-cell layout and print pagination are not reproduced; this is a
data grid rather than an exact Excel page-layout preview. Dates are shown in ISO
format. Older formats may have less formatting information.

The grid follows the active RODE theme and window transparency. Workbook cell
fills and text colors are retained where readable; low-contrast text is adjusted
for the cell background.

**Spreadsheet previews** can be disabled independently in **View → Extensions**.
Workbook decoding runs in a separate process with the document readers' memory
limit and a timeout. Oversized or invalid workbooks report an error rather than
being silently truncated.

## CSV and TSV

Open a `.csv` or `.tsv` file to view it in the same grid, with selection, copying,
search, column resizing, zoom and fullscreen. CSV separators are detected
automatically; choose **Comma**, **Semicolon**, **Tab** or **Pipe** when needed.
TSV files start with **Tab** selected. **Header row** emphasizes the first record;
it stays in the table as row 1.

Double-click a cell, press **F2**, or choose **Edit cell…** to change its value.
The cell editor supports multiple lines; **Apply** or **Ctrl+Enter** updates the
table, and **Escape** cancels. **Ctrl+Z** and **Ctrl+Shift+Z** undo and redo changes.
Use the normal **Save** command to write them to the file.

Use **Edit** to change the source text and **Preview** to return to the table.
Both views share unsaved changes and undo history. **Refresh** rebuilds the table
from that buffer. Cell edits preserve surrounding fields, whitespace and line
endings, quoting the changed value when needed. The detected separator becomes
explicit after the first cell edit so it remains stable. Quoted separators,
escaped quotes and multiline fields are supported; leading zeros and formula-like
values remain literal text.

CSV/TSV previews use the same bounded desktop decoder as workbooks. A failed or
oversized preview leaves the original text available through **Edit**, without
truncating or rewriting the file. Local and SSH projects use the same viewer.
