# Changelog

## 0.1.0 (not released)

First developer preview.

- One program that holds one Match Engine and serves clients over TCP, one JSON object per line.
- Every operation of a zone: join, leave, ready checks, start, results, cancelling, clearing places, penalties, ratings.
- Numbered events, with a way to go on after a lost connection.
- Ratings and counted results that survive a stop, a crash and a power cut, in a journal with snapshots.
- A result is acknowledged only after it is on the disk, and counts once, also across a restart.
- Limits for lines, lists, connections, silence, slow readers and busy clients.
- Settings in one JSON file, checked strictly, with `--check`.
- Example clients in Python, JavaScript and C#.

Known limits: no encryption, no accounts for clients, the queue and running matches are lost when the server stops, tested with invented players only, and the tests have run on Windows only so far.
