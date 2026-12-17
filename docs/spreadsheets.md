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

**Spreadsheet previews** can be disabled independently in **View → Extensions**.
Workbook decoding runs in a separate process with the document readers' memory
limit and a timeout. Oversized or invalid workbooks report an error rather than
being silently truncated.
