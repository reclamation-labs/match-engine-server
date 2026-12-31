# Changelog

## 0.2.0 (2026-12-31)

- Formats with an MMR: `"mode"` for 35 ready-made SubSpace modes, or `"rating": {"mmr": ...}` with Elo, Glicko or OpenSkill.
- `result` takes `margin`, `stake` and `pilots`, for clear wins, casual matches, substitutes and what each pilot did.
- `rating` and `top` know the uncertainty, what a player has proven, and placement matches.
- New requests `chance` and `teams`.
- `formats` says which `mmr` a format has.
- Settings, messages and data folders of 0.1 work as before. A folder with MMR matches cannot go back to 0.1.

## 0.1.0 (2026-12-30)

First developer preview.

- One program that holds one Match Engine and serves clients over TCP, one JSON object per line.
- Every operation of a zone: join, leave, ready checks, start, results, cancelling, clearing places, penalties, ratings.
- Numbered events, with a way to go on after a lost connection.
- Ratings and counted results that survive a stop, a crash and a power cut, in a journal with snapshots.
- A result is acknowledged only after it is on the disk, and counts once, also across a restart.
- Limits for lines, lists, connections, silence, slow readers and busy clients.
- Settings in one JSON file, checked strictly, with `--check`.
- Example clients in Python, JavaScript and C#.

Known limits: no encryption, no accounts for clients, the queue and running matches are lost when the server stops, and tested with invented players only, on Windows and Ubuntu Linux.
