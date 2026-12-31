# Settings

One JSON file. [examples/settings.json](../examples/settings.json) is a complete one, and [examples/settings-mmr.json](../examples/settings-mmr.json) has formats with an MMR. Check yours without starting anything:

```sh
match-engine-server --config settings.json --check
```

A name the server does not know, or a value that cannot work, is refused with its name and the reason. So is a name that is given twice. Settings are read once, at the start. Relative paths start at the folder of the settings file.

## The outermost fields

| Name | If left out | Meaning |
| --- | --- | --- |
| `address` | `127.0.0.1:7411` | An IP address and a port. Port 0 lets the system choose one; the line on standard output says which. Everything else is written to standard error |
| `allow_remote` | `false` | Must be `true` for an address that other computers can reach |
| `token` | Needed | `{"env": NAME}` for an environment variable, or `{"file": PATH}` |
| `data_folder` | Needed | Where ratings are kept. Created if it is not there. Use a local disk |
| `formats` | Needed | 1 to 16 formats, see below |
| `places` | Needed | 1 to 1,024 places where matches are played, each with `server`, `arena` and `slot`. The three names mean what you want |
| `penalties` | None | See below |
| `look_ahead` | None | See below |
| `search_limit` | 200000 | Steps for one search, 1 to 100,000,000. It limits how long the server can be busy at a time |
| `limits` | See below | |

**The token** has 16 to 1,024 bytes without spaces. Everybody who has it can do everything. Make a long random one, for example with `openssl rand -hex 32`, and let only the server's user read the file.

**Other computers.** The connection is not encrypted: whoever can read along gets the token. Leave the address on `127.0.0.1` and use a tunnel, such as SSH port forwarding or a VPN. Set `allow_remote` only inside a network you trust, for example for the address of the VPN itself.

**Places** can host every format. The best match gets the first free place in the list. If some of your arenas fit only some formats, run a second server with its own port and data folder for them.

## Formats

| Name | If left out | Meaning |
| --- | --- | --- |
| `mode` | None | A ready-made mode of Match Engine, such as `"eg-baseduel-4v4"`. It sets the name, the sides and an MMR; see below |
| `name` | Needed, or the mode | 1 to 64 bytes |
| `sides` | Needed without a mode | A number of alike sides, or a list of `{"min": 1, "max": 5}`, one for each side |
| `players` | Needed with a number of sides | Players on each side: a number, or `{"min": 4, "max": 6}` if a match may start smaller |
| `max_size_difference` | 0 | How much larger one side may be than another |
| `balance_limit` | None | Largest gap between the side averages: `start` points, `points_per_sec` more for each second waited, never above `ceiling` |
| `spread_limit` | None | The same for the difference between the highest and the lowest player |
| `patience_ms` | 120000 | After this wait, serving the longest-waiting group comes before a fuller match. `null` turns it off |
| `ready_ms` | 15000 | Time to accept |
| `start_ms` | 60000 | Time for the zone to start the match after everyone accepted |
| `rating` | `"unrated"` | Or `"elo"`, or `{"fixed_step": 16}`, or an MMR: `{"mmr": "openskill"}`; see below |
| `rating_list` | The name of the format | Formats that name the same list share their ratings |
| `starting_rating` | 1500 | For players who are not in the list. Formats that share a list need the same |
| `after_match` | `"leave"` | Or `"requeue"`: whole groups go back to the queue |

The library's document on [forming matches](https://github.com/reclamation-labs/match-engine/blob/v0.2.0/docs/formation.md) explains sizes, limits and patience in detail.

If you rename a format or a list, its ratings stay in the data folder under the old name and come back when you use that name again.

### MMR

The shortest format there is:

```json
{ "mode": "eg-baseduel-4v4" }
```

| Modes | Sizes |
| --- | --- |
| `svs-…` | 1v1, 2v2, 3v3, 4v4, 5v5 |
| `tw-warbird-…`, `tw-javelin-…` | 1v1, 2v2, 4v4, 5v5 |
| `tw-basing-…` | 5v5, 8v8 |
| `eg-baseduel-…` | 1v1, 2v2, 4v4, 5v5, 10v10 |
| `eg-flags-…` | 5v5, 10v10 |
| `pb-…` | 1v1, 2v2, 4v4, 5v5, 8v8, 16v16 |
| `hockey-…` | 2v2, 4v4, 6v6, and `hockey-pickup` |
| `ffa-8`, `ffa-16`, `koth-4x2` | Free-for-all, and four pairs |

All other fields of a format work with a mode. For a format of your own, or other rules, `rating` is an object:

| Name | If left out | Meaning |
| --- | --- | --- |
| `mmr` | Needed | `"elo"`, `"glicko"` or `"openskill"` |
| `margin` | 0 | How much more a clear win counts. 0.5 is up to half as much again |
| `teammates` | `false` | `true` compares teammates by what they did, if a result says it. Or `{"weight": 0.3, "points_for_double": 300}` |
| `placement_matches` | 10 | Matches before a player is on the board |

The [MMR guide](https://github.com/reclamation-labs/match-engine/blob/v0.2.0/docs/mmr.md) says what they do and how to choose.

You can change from `"elo"` to an MMR at any time: players start with the rating they had, and the doubt of a newcomer. There is no way back to version 0.1 of the server after a match with an MMR.

## Penalties

| Name | If left out | Meaning |
| --- | --- | --- |
| `declined`, `no_answer`, `left_early` | 0 | Points for each kind |
| `ladder` | None | Steps of `from_points` and `wait_ms`: from that many points on, each new offence blocks the player for that long |
| `clean_match_credit` | 0 | Points forgiven for a match played to its end |
| `recovery` | None | `points` forgiven for each `every_ms` |

Without a ladder nobody is ever blocked. Penalties are lost when the server stops.

## Looking ahead

`{"keep": {"max_missing": 1, "max_keep_ms": 20000}}` keeps the players of a larger format out of smaller matches for up to 20 seconds while the larger one misses at most one player.

The library can also hold a match for players who are expected soon. That needs somebody who says whom to expect, and this version has no message for it, so `hold` is refused.

## Limits

| Name | Default | Meaning |
| --- | --- | --- |
| `max_line_bytes` | 16384 | Longest message from a client |
| `max_connections` | 64 | Connections at once |
| `hello_ms` | 5000 | Time for a new connection to say `hello` |
| `idle_ms` | 300000 | A client that sends nothing for this long is disconnected, also a subscriber. `ping` is enough to stay |
| `max_outbox_bytes` | 1048576 | What may wait for a client that reads slowly. When it is full, the client is disconnected |
| `write_ms` | 10000 | A client that takes nothing for this long is disconnected |
| `max_waiting_requests` | 256 | Requests of one connection that may wait for the engine, and never more than 256 KiB of them. The server reads no more from it until there is room |
| `keep_events` | 10000 | Events kept for clients that come back; also never more than 32 MiB |
| `remember_results` | 10000 | Counted results that are remembered, with their rating changes, so that a second report is recognized. 10,000 matches of 4 against 4 take about 10 MiB of memory |
| `compact_after` | 1000 | Records in the journal before it is compacted |
| `recheck_ms` | 1000 | How often to search again while waiting itself makes more matches possible |
