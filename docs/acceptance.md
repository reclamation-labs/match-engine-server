# What is tested

Each requirement in [requirements.md](requirements.md) has at least one test that carries its number in its name, so `m2_` finds everything about M2. A test checks that this stays so. All players are invented; nothing here is evidence about a real zone.

## Run the checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --release
```

The example clients need Python, Node and .NET 10, so they run only when asked for:

```sh
cargo test --locked --test example_clients -- --ignored
```

## Where to look

| Requirements | File | What is checked |
| --- | --- | --- |
| S1, S3, S4, C3, M6 | `tests/command_line.rs` | The real program: its options, its refusals, the stop signal, two servers in one folder |
| S2, C3, C4, P5, P7 | `tests/settings.rs` | Both example files, every mode, 32 wrong settings and nine wrong MMRs with the name each is refused with, tokens |
| C1, C5 | `tests/protocol_document.rs` | Every example in protocol.md and in the README, byte by byte, and that every code is documented |
| C2, C4 to C8, S4 | `tests/connection.rs` | Limits at the limit and one past it, order, slow and silent clients, lost connections, requests sent just before a stop |
| P1 to P6, V1 to V3, T1 to T3 | `tests/requests.rs` | Each request, matches that end before their start, ties, shared ratings, events after a reconnect, the last millisecond before a deadline |
| P7, P8 | `tests/mmr.rs` | Skills against the library called directly, also after a restart; substitutes, wrong details, a change from plain ratings, placement, chances and teams |
| M1 to M7 | `tests/memory.rs` | A whole server: restarts, a full disk, a changed digit, an old file that another program holds |
| M1, M3 to M5, S3, P4 | `src/store/tests.rs` | See below |
| T1 to T4, V2, S4 | `src/core/tests.rs` | When the server searches, when it sleeps, answers that are handled late, connections taking turns, working off the line at a stop |
| C5, C6 | `src/protocol.rs`, `src/fields.rs`, `src/conn.rs` | Reading messages: names given twice, long lists, many long requests |
| M5 | `src/disk.rs` | On Windows: renaming a file that somebody holds for a moment |
| X1, X4 | `tests/example_clients.rs` | The clients against the real program, an evening through a killed server and one through 44 lost connections, the measuring tool |
| X2 | `tests/crash.rs` | See below |
| X3 | `tests/hostile.rs` | 150 clients that send 15,000 random and damaged requests, and 30 clients at once |

## Crashes

**Every operation.** The store runs on an invented disk that fails at the first operation, then at the second, and so on through a busy time with many snapshots. After each failure the program is dead, or the power is cut and a random part of what was not flushed is lost, names of files included. The next start must find every acknowledged result and at most the one being saved. Then it goes on, and the power is cut again. That is more than 1,000 crashes. Leaving out a flush of a journal, of a snapshot, of the folder, or of what a killed program left behind makes this test fail.

**Every byte.** Each byte of a journal and a snapshot is changed in three ways. The start must be refused each time and leave the files as they are.

**An evening.** A test plays 4v4 with 40 pilots against the real program and kills the process ten times while results are being reported. It works out the ratings with a formula of its own and compares all of them after each start.

## What is not shown

- Behavior with a real zone, a real network or real players.
- A real power cut. The invented disk is a model of one.
- The C# client on Linux, and systems other than Windows and Ubuntu Linux.
- Ctrl+C on Windows. The test sends Ctrl+Break, which takes the same way.
- Speed on other computers. See [measurements.md](measurements.md).
