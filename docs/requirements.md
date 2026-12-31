# Match Engine Server: requirements

A small program that runs beside a game zone, so that a server, bot or website written in any language can use [Match Engine](https://github.com/reclamation-labs/match-engine). This document says what it must do. Each requirement needs a test that carries its number in its name.

## Principles

1. **One program, one engine.** It holds one `match_engine::engine::Engine` and adds what a library cannot: a clock, a connection, and a memory that survives a restart.
2. **The zone still owns the game.** The server never decides who won.
3. **No second set of rules.** Matchmaking, ready checks, penalties and ratings are the engine's. The server translates, it does not reinterpret.
4. **A saved result is a promise.** A result is acknowledged only when it is safely on disk.
5. **Local by default.** Nothing is reachable from another computer unless the operator asks for it.
6. **Boring to run.** One file to start, one settings file, one data folder.

## 1. Starting

- **S1** `match-engine-server --config FILE` starts it, `--check` reads the settings and says what is wrong without starting, `--version` and `--help` do what they say.
- **S2** The settings are one JSON file: address, token source, data folder, formats, places, penalties, look-ahead, search limit and limits of this document. An unknown or impossible setting is refused with its name and the reason. An example file is included and tested.
- **S3** Every start uses a new run name, also when two starts happen within one clock tick or the clock was set back.
- **S4** It stops cleanly on Ctrl+C, and on the usual stop signal on Linux.

## 2. The connection

- **C1** TCP, one JSON object per line, UTF-8. A person can try it with netcat. The default address is 127.0.0.1.
- **C2** The first message is `hello` with the protocol version and a token. Nothing else is answered before it. The reply carries the run name and the server version. An unknown protocol version is refused clearly.
- **C3** The token comes from an environment variable or a file, never from the settings file or the command line. It is compared in constant time and never written to a log or an error. Without a token the server refuses to start.
- **C4** An address other than loopback needs an explicit setting. The documents say plainly that the connection is not encrypted, and to use a tunnel.
- **C5** Every request may carry an `id`, which is returned with its answer. Answers to one connection come in the order of its requests. Every refusal has a stable code and a readable text.
- **C6** Lines have a size limit, connections have a number limit and a time limit for `hello`. A broken line gets an error; it never stops the server or disturbs another connection.
- **C7** A client that does not read is disconnected when its bounded outbox is full. It never slows the others or uses unbounded memory.
- **C8** A lost connection changes nothing about players or matches. A client reconnects and goes on.

## 3. What a client can do

- **P1** Join alone or as a group, leave the queue, ask where a player is and list the queue, the matches and the formats.
- **P2** Answer a ready check for a player, start a match, report who left early, report a result, cancel a match and say that a place is clear.
- **P3** Ask for a player's penalty and pardon a player.
- **P4** Ask for a player's rating and for the top of a format's list. A player who joins without a rating gets the stored one, or the format's starting rating.
- **P5** Ratings are kept per format, or shared by formats that name the same rating list.
- **P6** All clients with the token are trusted equally. The server holds the engine's result keys itself, so that a zone can report a result after it reconnected.
- **P7** A format can have an MMR of the library: a rating with its uncertainty, placement matches and a board by what players have proven. A result can say how clear it was, how much it counts, who came in and what each player did. Wrong details are refused and change nothing.
- **P8** Ask for each side's chance to win, and for the two most even teams out of a list of players.

## 4. Events

- **V1** A client can subscribe. It gets every engine event in order, each with a number, as JSON.
- **V2** After a reconnect it can ask for events from a number on. If they are no longer kept, or belong to another run, the answer says so, and the client reads the current state instead.
- **V3** A match event carries what a zone needs to act on it: format, sides with players, place and deadlines.

## 5. The clock and forming matches

- **T1** Time comes from a clock that never goes back.
- **T2** Answers that arrived before a deadline are handled before the clock passes it.
- **T3** Matches are formed by the server itself, when something changed or time made a difference, and only for free places. A long queue does not stop answers from being accepted for longer than one bounded step; the settings limit that step.
- **T4** An idle server uses almost no processor time.

## 6. Memory that survives

- **M1** Ratings survive a stop, a crash and a power cut. Each settled match is one record in an append-only journal in the data folder, flushed to disk before the result is acknowledged.
- **M2** A result counts once, also across a restart. If the program dies after saving but before answering, reporting the same result to the next run says it is already counted. A different result for that match is refused.
- **M3** An incomplete last record, left by a crash, is ignored and reported. Any other damage stops the start with a clear message. Nothing is ever repaired silently.
- **M4** If a record cannot be saved, the server says so, does not acknowledge the result and stops, because its memory no longer matches the disk.
- **M5** The journal is compacted into a snapshot from time to time, without a moment in which a crash loses anything. How long old match numbers are remembered is stated.
- **M6** Only one server can use a data folder at a time.
- **M7** What does not survive is stated: the queue, running matches and penalties. After a restart clients see a new run name and join again.

## 7. Examples and evidence

- **X1** A client with the standard library only, in Python, C# and JavaScript, each a few dozen lines, plus one that plays a whole evening of 4v4 with invented players.
- **X2** An evening of 4v4 is stopped hard in the middle, more than once, and no rating is lost or counted twice. The test compares the ratings with ones computed independently.
- **X3** Random and hostile input over real connections, many clients at once, and slow clients.
- **X4** Measurements of delay and memory with a stated queue, on a stated computer, called measurements and not promises.

## Not part of this version

Encryption, accounts for clients, more than one engine, a database, a web page, the Subspace protocol itself, and a queue that survives a restart.
