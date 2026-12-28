# Pick and clean comments

`reforge comments pick` inventories comments with AST context; `reforge comments clean` previews (unified diff by default) or applies selected removals via Tree-sitter nodes—never regex.

## Supported grammars

The **13 core analyzer grammars** are compiled in by default. Build or install with `--features extended-comments` to enable the **13 additional cleanup-only grammars** (kept opt-in to keep the default `reforge` binary small and fast):

| Bundle | Language | Extensions / filenames |
| --- | --- | --- |
| Default (core) | Rust | `.rs` |
| Default (core) | JS / JSX / TS / TSX | `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts` |
| Default (core) | Python | `.py`, `.pyi`, `.pyw` |
| Default (core) | Go / Java / C# / Kotlin / Lean 4 | `.go`, `.java`, `.cs`, `.csx`, `.kt`, `.kts`, `.lean` |
| Default (core) | PHP / Ruby | `.php`, `.phtml`, `.rb`, `.rake`, `.gemspec`, `Gemfile`, `Rakefile`, `Vagrantfile` |
| Default (core) | Bash / PowerShell | `.sh`, `.bash`, `.ps1`, `.psm1`, `.psd1` |
| `--features extended-comments` | C / C++ | `.c`, `.h` (C); `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx`, `.C`, `.H` (C++) |
| `--features extended-comments` | Swift / Dart / Lua / Scala / R | `.swift`, `.dart`, `.lua`, `.scala`, `.sc`, `.r`, `.R` |
| `--features extended-comments` | SQL / HTML / CSS | `.sql`, `.html`, `.htm`, `.css` |
| `--features extended-comments` | JSON / JSONC / YAML / TOML | `.json`, `.jsonc`, `.yaml`, `.yml`, `.toml` |

**Boundaries:** Python docstrings, comment-like string literals, SQL `COMMENT ON`, and HTML embedded `<script>`/`<style>` text are always retained (even with `--all`). Unsupported or disabled grammars (e.g. Vue/Svelte, or extended grammars in a default build) and parse/encoding errors are skipped and listed in receipts.

## Inventory (`pick`) & cleanup (`clean`)

```sh
reforge comments pick . --candidates                                # deterministic JSON with --output json
reforge comments clean . --text 'your code here' [--apply]          # diff preview / apply (protected kept)
reforge comments clean . --id comment-<full-id>                     # exact group
reforge comments clean . --all --apply                              # remove ALL comments in scope
```

`pick` records original text, path, line/UTF-8 byte range (post-BOM), nearby symbol/source, protection reasons, and review hints (empty/separator, in-file duplicate, template placeholder, possible commented-out code). Consecutive standalone ordinary line comments form one atomic group.

| Selector | Semantics |
| --- | --- |
| `--contains TEXT` | Case-sensitive literal substring of original comment |
| `--text TEXT` | Exact trimmed body without delimiters (preserves multiline breaks) |
| `--id ID` | Content-hashed inventory ID (errors if file changed) |
| `--kind line\|block\|documentation` | Restrict comment kind |
| `--candidates` | Items with review hints only (cannot authorize deletion alone) |

Same-flag repeats OR; distinct selectors AND; empty selectors error. Scope honors `reforge.toml` `[scope]` and CLI overrides (`--config`, `--include-hidden`, `--include-generated`, `--no-gitignore`, `--exclude-tests`, repeatable `--ignore-path`).

- **`clean` contract:** requires `--all`, `--id`, `--text`, or `--contains`. Default stdout is unified diff; summary and skipped receipts write to stderr. Default mode protects doc comments, licenses, tool directives (`reforge:`, `@ts-ignore`, ESLint, source maps, Python lint/type/encoding, Go build directives, shebangs, PowerShell `#Requires`, formatters), `TODO`/`FIXME`, generated notices, and safety/rationale notes. `--all` removes protected comments too (`protected_comments = 0`) and is mutually exclusive with other selectors and `--plan`.
- **Saved plans (v1 protected, v2 `removal_mode: "all"`):** separate review from execution (`--output json --output-file cleanup.json`, then `--plan cleanup.json [--apply]`). Rejects selection/scope flags, verifies workspace root, file hashes, removal mode, and recomputed edits; outputs create parent directories cleanly, write `--output-file` only after `--apply` succeeds, require `.json`/`.diff`/`.patch`/`.txt`, and never overwrite existing files.

## Write guarantees & Codebase integration

- Standalone comment lines delete whole; inline comments become token-separating whitespace preserving newlines. Encoding (UTF-8, UTF-8/UTF-16 LE/BE BOM), line endings (LF/CRLF), and permissions stay intact (prefer `--apply` / `--plan` over external `patch`).
- Post-edit parse must match the original non-comment AST (ambiguous JS ASI shifts fail). Edits stage and validate first; stale hashes, symlinks, hard links, and read-only files fail; mid-commit errors attempt rollback (not crash-atomic across files; avoid concurrent writers).
- Enable read-only `reforge.codebase.comment_hygiene` (preview, default off) for unprotected-comment hints across Codebase analyzer languages (cleanup-only grammars do not expand Codebase/Dataflow coverage).
