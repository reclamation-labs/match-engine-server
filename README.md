# Match Engine Server

**RECLAMATION LABS / COMPETITION INFRASTRUCTURE**

A small program that runs matchmaking beside a game zone. Your server, bot or website connects to it over TCP and sends one JSON object per line, in whatever language it is written. The rules are those of [Match Engine](https://github.com/reclamation-labs/match-engine): who plays whom, ready checks, penalties, results that count once, ratings and MMR. This program adds a clock, a connection, and a memory that survives a restart.

**Status:** 0.2.0, a developer preview. The messages may change before 1.0. It has been tested with invented players only, never with a real zone.

## Five-minute start

You need [Rust](https://rustup.rs) 1.100.0 and, for the example, Python. In the source folder:

```sh
cargo build --release --locked
cp examples/settings.json settings.json
```

Choose a token. Every client needs it.

```sh
export MATCH_ENGINE_TOKEN=change-me-0123456789      # Linux
$env:MATCH_ENGINE_TOKEN = "change-me-0123456789"    # PowerShell
```

Start the server. Stop it with Ctrl+C.

```sh
./target/release/match-engine-server --config settings.json
```

```text
match-engine-server: the data folder is empty; starting with no ratings
listening on 127.0.0.1:7411 as run r1-21de10d80a803358
```

In a second window, with the same token, play a duel between two invented players:

```sh
python examples/clients/python/duel.py
```

```text
connected to run r1-21de10d80a803358
python-a joins with rating 1500
python-b joins with rating 1500
match in arena match1
python-a 1500 -> 1516
python-b 1500 -> 1484
```

Run it again, or stop the server and start it again first: the ratings go on where they were.

## What it looks like

You can send the messages yourself, for example with `nc 127.0.0.1 7411`. Have the first line ready to paste: `hello` must arrive within five seconds. `>` is what you send, `<` what comes back.

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"player","player":"pilot-a"}
< {"group":"pilot-a","ok":true,"player":"pilot-a","waited_ms":0,"where":"queue"}
> {"do":"leave","player":"pilot-b"}
< {"error":{"code":"not_queued","player":"pilot-b","text":"player pilot-b is not queued"},"ok":false}
```

[The connection](docs/protocol.md) describes every message, with a whole duel from joining to the new ratings.

## MMR

Name a mode in the settings, and it has fair matches, ranks by proof and a board:

```json
"formats": [{ "mode": "eg-baseduel-4v4" }, { "mode": "tw-javelin-5v5" }, { "mode": "svs-1v1" }]
```

There are 35 modes for SVS, Trench Wars, Extreme Games, Powerball, Hockey and free-for-all, or describe your own with Elo, Glicko or OpenSkill. A result can say how clear it was, who came in late and what each pilot did. `chance` tells who would win, and `teams` makes two even teams out of whoever is there. See [the settings](docs/settings.md#mmr) and [the messages](docs/protocol.md#with-an-mmr).

## What your program does

1. Say `hello`, then `subscribe`.
2. Send `join` when a player wants to play.
3. On `match_formed`, ask the players and send each `answer`.
4. On `match_ready`, send `start`. When the answer is ok, bring them to the `place`, and not before: until then the match can still end and the place go to another one.
5. Send `result` when the game is over, again and again until there is an answer. Or `cancel` if it cannot be finished.
6. Send `clear` when the place is empty. Every match that was started needs this, however it ended. A match that ended before its start, for example because somebody declined, has given its place back already; `clear_needed` in `match_ended` says which it is.
7. Send `ping` about once a minute. A client that says nothing for five minutes is disconnected.

The server forms the matches by itself, as soon as there are players and a free place.

## Example clients

In [examples/clients](examples/clients), each with the standard library only. All use `MATCH_ENGINE_TOKEN` and take another address as an argument.

| File | Shows |
| --- | --- |
| `python/duel.py` | One duel |
| `javascript/duel.mjs` | One duel, `node duel.mjs` |
| `csharp/Duel.cs` | One duel, `dotnet run Duel.cs` with .NET 10 |
| `python/evening.py` | An evening of 4v4 with 40 invented players. It goes on after a lost connection and after a new start of the server |

## What survives, and what does not

Ratings and the newest 10,000 results survive a stop, a crash and a power cut. When the server answers `counted`, the result is on the disk. If it dies after saving but before answering, report again to the next run: it says `already_counted` and gives the rating changes.

**The queue, the matches and the penalties are gone** when the server stops. Clients see a new `run` in the answer to `hello`. Stop the games that were being played, then let the players join again, because the new run believes that all places are free. The numbers of events and matches begin again. A player who joins again can bring the time waited so far with `waited_ms`.

A clean stop, with Ctrl+C, first answers the requests that have arrived, for up to three seconds.

That a power cut loses nothing assumes that the disk keeps what it says it has kept. Some cheap disks and virtual machines do not.

### Backups

Stop the server and copy the whole data folder. The files are text, one record in each line. Every file carries the random id of its folder, and the server refuses a file from another folder. Copies of one folder have the same id, so never mix files from copies of different days.

After you put a copy back, look at the first lines the server writes. If they say that a journal ended in an unfinished record, the copy was probably cut short: stop, and check it.

### When the data folder is damaged

An unfinished record at the very end is what a crash leaves, and then it was never acknowledged. A copy that was interrupted looks the same. So the server reports it, moves the bytes to a file named `removed-from-journal-…` in the same folder, and starts. That file is never read again; delete it when you know why it is there. For any other damage the server refuses to start, names the file and the line, and changes nothing. Copy the folder before you do anything else. Then:

- **The newest `snapshot-N.json` is damaged.** If there is an older snapshot, or `journal-000000000000.jsonl`, move the damaged one away. The server reads the older files and arrives at the same ratings, or says what is missing.
- **A file comes from another data folder.** The message names one file, but the one read before it, usually the newest snapshot, may be the wrong one. Put the right file back.
- **A journal is damaged.** Go back to a backup. Results after it are lost.
- **The very last line of the last journal is damaged.** After a power cut, a disk can in rare cases leave a last record that has its end but not its middle. If its match was not acknowledged to your zone, you can delete that line.

A file that was cut exactly between two records looks whole. Nothing can notice that.

## Limits

- **The connection is not encrypted.** The server listens on 127.0.0.1 unless you allow more. To reach it from another computer use a tunnel, such as SSH port forwarding or a VPN. See [SECURITY.md](SECURITY.md).
- All clients with the token are trusted equally, and the server believes every result they report.
- One engine: 16 formats, 1,024 groups in the queue and in matches together. Every place can host every format.
- One `join` can name several formats only if they share a rating list.
- Ratings of players who never come back stay forever. 100,000 of them need a few megabytes.
- The ratings and the MMR are not calibrated for any game.
- No game server integration is included, and compatibility with any server is not claimed.
- The tests run on Windows and on Ubuntu Linux. Other systems are not tested.
- Rust 1.100.0 is the only version that is tested.

## Documentation

- [The connection](docs/protocol.md): every message, event and error.
- [Settings](docs/settings.md)
- [Design](docs/design.md): how it works inside, and why.
- [Requirements](docs/requirements.md), [what is tested](docs/acceptance.md) and [measurements](docs/measurements.md)
- [Contributing](CONTRIBUTING.md), [security](SECURITY.md) and [changelog](CHANGELOG.md)

## Dependencies

| Crate | For | License |
| --- | --- | --- |
| `match-engine` | The rules | MIT |
| `serde_json` | Messages, settings and the journal | MIT or Apache-2.0 |
| `ctrlc` | Ctrl+C and the stop signal, which the standard library cannot catch without unsafe code | MIT or Apache-2.0 |

They bring along, on Windows and Linux: `itoa`, `serde_core`, `bitflags`, `cfg-if`, `libc`, `windows-link`, `windows-sys` (MIT or Apache-2.0), `cfg_aliases`, `nix`, `zmij` (MIT) and `memchr` (MIT or Unlicense). `Cargo.lock` also names crates for other systems, or that are not used: `block2`, `objc2`, `objc2-encode` (MIT), `dispatch2` (MIT, Apache-2.0 or Zlib), `proc-macro2`, `quote`, `serde`, `serde_derive`, `syn` (MIT or Apache-2.0) and `unicode-ident` (MIT or Apache-2.0, with Unicode-3.0). There is no unsafe code in this repository.

## License and brand

Match Engine Server and its documentation are under the [MIT License](LICENSE). Copyright (c) 2026 Reclamation Labs LLC. The separate [brand policy](BRAND.md) covers names and marks and does not restrict the rights the license grants.

---

[Reclamation Labs](https://github.com/reclamation-labs) · support@subspacereclamation.com

Preserving SubSpace's heritage. Engineering its future.
