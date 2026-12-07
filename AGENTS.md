# AGENTS.md

Guidance for AI agents (and humans) working on **taskctl**.

## What this project is

A single-binary CLI task manager written in Rust. The defining constraint is
**zero external dependencies**: only `std` is used. That keeps builds fast,
offline-friendly, and the whole codebase auditable in one sitting. Do not add a
crate (serde, clap, chrono, …) unless the user explicitly asks for it.

## Commands

```sh
cargo build                  # debug build
cargo run -- list            # run against the real task file
cargo test                   # unit tests + end-to-end tests
cargo fmt                    # format (default rustfmt settings)
cargo clippy --all-targets -- -D warnings
cargo build --release        # optimized, stripped binary
```

Use `TASKCTL_FILE=/tmp/tasks.tsv` (or any temp path) when experimenting so you
never modify a real task list. The end-to-end tests already do this.

## Layout

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | Thin wrapper: collect args, call `cli::run`, print errors, map to exit codes. |
| `src/cli.rs` | Parsing (`parse`), dispatch (`execute`), rendering (`render`, `render_list`, `render_dashboard`, `panel`, `help_text`). |
| `src/ui.rs` | `Ui`: colour codes, status glyphs, progress bar, terminal detection; `clean` strips control characters from rendered text. |
| `src/store.rs` | `Store`: load/save atomically, CRUD, counts, escaping. |
| `src/task.rs` | `Task` and `Status` model. |
| `src/time.rs` | Unix timestamp → `YYYY-MM-DD[ HH:MM:SS UTC]` (Hinnant's algorithm). |
| `src/error.rs` | `AppError` + `Result`, exit-code policy. |
| `tests/cli.rs` | End-to-end tests that spawn the real binary in a temp dir. |

## Invariants — do not break these

1. **No dependencies.** `Cargo.toml` has no `[dependencies]` table.
2. **No direct printing in the core.** `cli::execute` writes into a `String`
   via `fmt::Write`; only `cli::run` touches stdout, and it tolerates
   `BrokenPipe`. This is what makes output testable. Never add `println!` to
   `execute`.
3. **All styling goes through `Ui`.** Colour and glyphs appear only when the
   relevant stream is a terminal; `NO_COLOR` and `--no-color` disable them.
   Piped output must stay pure ASCII (no ANSI escapes, no Unicode glyphs), and
   `tests/cli.rs::piped_output_is_plain_ascii` enforces it. Every new glyph
   needs an ASCII fallback.
4. **Errors are typed.** Return `AppError`; never `panic!`/`unwrap` on user
   input, I/O, or file contents. `expect` is only acceptable for writing into a
   `String` (infallible) or after a lookup you just performed.
5. **Exit codes are part of the interface.** `0` success, `1` runtime error,
   `2` usage error. New commands must follow `AppError::exit_code`.
6. **Saves are atomic.** Write `<file>.tmp`, `sync_all`, then `rename` over the
   target. Do not write the task file in place. The temp file is opened with
   `create_new` (after clearing a stale one) so a planted symlink is never
   followed, and on Unix the result is `chmod 0600`. Mutating commands use
   `Store::open_locked`, which holds an exclusive `<file>.lock` (std
   `File::lock`) for the whole load-modify-save cycle; read-only opens do not
   lock.
7. **One task per line.** Any title character that could break the line format
   (`\`, tab, `\n`, `\r`) must go through `escape`/`unescape`. Update both
   together and keep the round-trip test passing.
8. **Ids are never reused.** `next_id` is persisted in the `# next_id` header
   line and is never allowed below `max(id) + 1`. Removal must not shrink it.
9. **Unicode-safe.** Iterate `char`s, never slice strings by byte index; width
   calculations in the list and `truncate` count characters.
10. **Batches validate before mutating.** `done`/`rm` check every id first, so a
    typo cannot half-apply a change.
11. **User text is sanitised on output.** Every title, path, and error message
    passes through `ui::clean` before rendering, which replaces control
    characters (notably `ESC`) with spaces. Storage keeps the original; only
    display is neutralised, so a task can never inject ANSI escapes or break the
    frame.

## UI guidelines

The visual language is modelled on TEDI: framed panes, one bright-blue accent,
yellow for open work, green for done work, dim metadata.

- `dashboard` (also the default when no command is given) is a fixed
  72-column frame: `╭─ taskctl ... counts ─╮` header, `OPEN`/`DONE` panels split
  34/37, up to six rows per panel, `+n more` for the rest, and a footer with
  the next commands. Every line must be exactly `DASH_WIDTH + 4` visible
  columns wide; unit tests assert this in both Unicode and ASCII modes.
- `stats` and `show` are single framed panels (`panel`), 72 columns inner.
- `list` is borderless: `  <id>  <state>  <title>  <date>`, with titles padded
  to the widest visible title and shortened at 48 characters.
- Markers: `○` open / `✔` done on a terminal; `[ ]` / `[x]` when piped.
  Success is `✔`/`+`, destructive actions are `✖`/`x`.
- Colours: bold bright blue for the app name and panel titles, yellow for
  OPEN, green for DONE and progress, dim for metadata, red for errors.
- Keep messages lowercase and terse (`no tasks`, not `No tasks found.`).
- Do not emit OSC sequences, hyperlinks, spinners, or cursor movement.
- Never measure styled text directly: `fit(plain, rendered, width)` pads using
  the unstyled copy, so ANSI codes never break alignment.

## Task file format (`v1`)

```
# taskctl tasks v1
# next_id <n>
<id>\t<todo|done>\t<unix_seconds>\t<escaped title>
```

- Lines starting with `#` and blank lines are ignored; `# next_id` is read on
  load so deleted ids are never handed out again.
- Missing file = empty store (not an error).
- Malformed lines produce `AppError::Corrupt` with the 1-based line number.
- Duplicate ids are rejected.
- Changing this format requires bumping the header and adding a migration path.

## Adding a command — checklist

1. Add a variant to `cli::Command`.
2. Parse it in `parse_command` (use `collect_ids` / `collect_title` helpers).
3. Handle it in `execute`, writing through `writeln!(out, …)` and styling via
   `ui`.
4. Call `store.save()?` after any mutation.
5. Add a unit test for parsing and an end-to-end test in `tests/cli.rs`.
6. Update `help_text`, `README.md`, and this file if behaviour is user-visible.

## Testing expectations

- **Parsing**: unit tests in `src/cli.rs` (flags, aliases, `--`, bad input).
- **Storage**: unit tests in `src/store.rs` (round-trip, escaping, corruption,
  id monotonicity) using a unique temp dir per test.
- **Behaviour**: `tests/cli.rs` runs `CARGO_BIN_EXE_taskctl` with an isolated
  `TASKCTL_FILE` and asserts on stdout, stderr, and exit codes.
- **Styling**: unit tests in `src/ui.rs`; piped output must be ASCII and free of
  ANSI escapes.
- Tests must pass in parallel and must not touch the user's home directory.
- When fixing a bug, add the failing test first.

## Style

- `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass before
  finishing.
- Public items get `///` doc comments; module-level `//!` explains intent.
- Prefer small functions with explicit names over comments.
- No magic numbers in rendering: keep them as named constants (`MAX_TITLE`,
  `BAR_WIDTH`).

## Known limitations

- Locking is advisory and best-effort: writers serialise on `<file>.lock`, but a
  process that ignores the lock (or edits the file by hand while a command runs)
  can still race. Read-only commands do not take the lock.
- The lock file persists next to the task file; it holds no data.
- The minimum supported Rust version is 1.89 (for `std::fs::File::lock`).
- Timestamps are UTC only; no local-time conversion.
- The dashboard frame is a fixed 76 columns; narrower terminals will wrap it.
- Column width counts characters, not display cells, so wide CJK glyphs can
  misalign the list by a column or two.
- `--file` is parsed before the command, so a title cannot contain a literal
  `--file` argument before `--`.
