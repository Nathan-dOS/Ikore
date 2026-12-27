# Workspace Reading Room Support Policy

The Workspace Reading Room (`crates/ikore-ui/src/workspace_v4` +
`crates/ikore-editor` + `crates/ikore-media`) lets a developer inspect project
files without leaving Ikore. To keep maintenance focused on Ikore's core
developer workflow while still giving quick basic visibility into common binary
formats, file readers are divided into **two explicit support tiers**.

## Tier 1 — Core Readers (Continuous Maintenance)

These formats sit directly on the software development, specification, and
agent-review critical path and receive ongoing maintenance, bug fixes, and
feature work:

- **Source code & plain text:** syntax highlighting, symbol outlines, Git
  blame/history, branch-to-branch diffs, and inline editing with revision/lock
  checks.
- **Markdown, Wiki, and Sky Observatory notes:** formatted reading view,
  Mermaid diagrams, interactive task checkboxes, Star callouts, and source mode.
- **Structured data & APIs:** JSON, JSONL/NDJSON, YAML, TOML, OpenAPI, JSON
  Schema, CSV/TSV tables, Jupyter notebooks, logs, and masked `.env` files.
- **Diagrams & visual assets:** Ikore canvas drawings, self-contained SVGs, and
  raster images (with side-by-side compare mode).
- **Read-only SQLite databases:** schema/table inspection with views and
  virtual tables excluded.
- **OS-delegated media & PDF (`ikore-media`):** audio, video, and PDF rendered
  through Windows native APIs without bundling codecs or a PDF engine.

## Tier 2 — Best-Effort Convenience Readers (Zero-Crash, No Layout Backlog)

These readers exist purely so a developer can quickly check basic contents
inline before deciding whether to open the file in a dedicated application:

- **OOXML Office documents (`ikore-editor::office`):** `.docx`/`.docm`
  (headings, paragraphs, lists, basic tables), `.pptx`/`.pptm` (slide text and
  speaker notes), and `.xlsx`/`.xlsm` (cached sheet values).
- **Font specimens (`ikore-editor::font`):** `.ttf` and `.otf` metadata and
  outline specimen lines (never registered into the OS font table).
- **ZIP-family archives (`ikore-editor::archive`):** `.zip`, `.vsix`, `.jar`,
  and `.nupkg` in-memory central directory listing and bounded single-entry
  preview (never extracts to disk).
- **Raw binary hex dump & info cards (`read_binary::bytes`, `read_other::card`):**
  bounded hex inspection and metadata cards for unsupported or legacy formats
  (`.doc`, `.xls`, `.ppt`, `.odt`, `.ods`, `.odp`, `.woff`, `.woff2`, `.exe`,
  `.dll`).

### Maintenance and Safety Contract for Tier 2

1. **No layout-parity backlog:** Visual fidelity issues in Office documents
   (complex tables, charts, tracked formatting, embedded images, macros,
   formulas), ZIP64 archives, password-protected files, or exotic font tables
   are intentionally **out of scope**. Developers open those files externally.
2. **Hard zero-crash / zero-hang invariant:** Because release builds compile
   with `panic = "abort"`, a panic in a Tier 2 parser would terminate the whole
   application. Every Tier 2 parser must:
   - Never panic on malformed, truncated, or adversarial input (checked
     indexing/arithmetic, no `unwrap`/`expect` on untrusted data);
   - Enforce strict upper bounds on input size, decompressed output (including
     stored and deflate zip-bomb protection), XML nesting depth, table rows,
     columns, sheet/slide counts, archive entry counts, and glyph outline steps;
   - Reject DTD/entity expansion payloads cleanly.
3. **Always fall back to the action card:** Whenever a Tier 2 file is
   oversized/truncated, password-protected, damaged, unsupported (e.g. ZIP64),
   or has no readable preview content, the Reading Room must surface an explicit
   reason and one-click **`Open in system app`** / **`Show in folder`** actions
   instead of failing silently or showing an empty dead end.
