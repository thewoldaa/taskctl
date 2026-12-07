# taskctl

A small task manager for the terminal, written in Rust with **no external
dependencies** — just the standard library. Run `taskctl` and you get a
TEDI-style dashboard; the subcommands stay scriptable.

```
$ taskctl
  ╭─ taskctl ──────────────────────────────────────────── 1 open · 1 done ─╮
  ├──────────────────────────────────┬─────────────────────────────────────┤
  │ OPEN  1                          │ DONE  1                             │
  │                                  │                                     │
  │ ○   1  Buy milk                  │ ✔   2  Write the release notes      │
  ├──────────────────────────────────┴─────────────────────────────────────┤
  │ add <title> · done <id> · list --all · stats · help                    │
  ╰────────────────────────────────────────────────────────────────────────╯
```

Colour, rounded borders and glyphs appear on a real terminal. Piped output
stays plain ASCII (`+ - |`, `[ ]` / `[x]`, `+` / `x`) so it is safe for scripts
and diffs.

## Install

Requires Rust 1.89 or newer (the standard library's file locking is used, with
no external crates).

```sh
cargo install --path .
```

## Usage

```
taskctl [options] <command> [args]
```

| Command | What it does |
| --- | --- |
| `dashboard` | Open the overview (default when no command is given) |
| `add <title>` | Add a task (multiple words are joined) |
| `list` | List open tasks |
| `list --all` | List every task |
| `list --status todo\|done` | Filter by status |
| `done <id>...` | Mark tasks as done |
| `undone <id>...` | Mark tasks as open again |
| `rm <id>...` | Delete tasks |
| `clear --done` | Delete every finished task |
| `show <id>` | Show one task in detail |
| `stats` | Counts, file location, progress bar |
| `help` / `version` | Print help or the version |

| Option | Meaning |
| --- | --- |
| `-f, --file <path>` | Task file to use |
| `--no-color` | Disable colour and glyphs |
| `-h, --help` | Print help |

Everything after `--` is a title, so `taskctl add -- -weird title` works.
`NO_COLOR=1` disables styling too.

### Output

- `dashboard` frames OPEN and DONE side by side, shows up to six tasks per
  panel and summarises the rest as `+n more`.
- Titles longer than 48 characters (or the panel width) are shortened with `…`
  (or `...` when piped); use `show <id>` for the full text.
- `list` hides finished tasks unless you pass `--all` or `--status done`.
- Exit codes: `0` success, `1` runtime error, `2` command-line mistake.

### Where tasks are stored

1. `--file <path>`, if given.
2. `$TASKCTL_FILE`, if set.
3. `~/.taskctl/tasks.tsv` (`$HOME`, falling back to `%USERPROFILE%`).

The file is plain text and safe to edit by hand:

```text
# taskctl tasks v1
# next_id 3
1	todo	1700000000	Buy milk
2	done	1700000100	Write the release notes
```

Fields are tab-separated: id, status, creation time (Unix seconds), title.
The `# next_id` comment records the next free id so ids are never reused.
Titles escape `\`, tab, newline and carriage return, so each task stays on one
line. On Unix the file is created with mode `0600` (owner only), and saves go
through a `create_new` temp file so a planted symlink cannot redirect the write.
Commands that change tasks take an exclusive lock on `<file>.lock`, so two
`taskctl` processes cannot silently lose each other's update. The lock file is
left in place and holds no data.
When a title is displayed, control characters (such as `ESC`) are replaced with
spaces, so task text can never inject terminal escapes.

## Development

```sh
cargo build            # debug binary at target/debug/taskctl
cargo test             # unit + end-to-end tests
cargo fmt              # format
cargo clippy -- -D warnings
```

See [AGENTS.md](AGENTS.md) for the project conventions and the data-format
contract.

## License

MIT. See [LICENSE](LICENSE).
