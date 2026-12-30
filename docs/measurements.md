# Measurements

Made on 2026-12-30 with `tools/measure.py` and a release build. They are measurements on one computer, not promises.

**The computer:** Intel Core i9-14900K, 32 GB of memory, a local solid-state disk, Windows 11. Client and server on the same computer, over 127.0.0.1.

```sh
cargo build --release --locked
python tools/measure.py target/release/match-engine-server
```

## A server with little to do

One duel format, one place, 10 connected clients.

| | Median | 99 of 100 below | Longest |
| --- | --- | --- | --- |
| Answer to `ping`, 5,000 times | 0.04 ms | 0.09 ms | 0.21 ms |
| Answer to `result`, saved on the disk, 500 times | 0.53 ms | 0.82 ms | 3.12 ms |

- Processor time in 30 idle seconds: too little for the system to count.
- Memory: 6 MiB.

A slower disk changes the second line most. A hard disk needs 10 ms or more for each flush.

## A long queue

1,000 single players with ratings from 800 to 2200. Each waits for the same 16 formats of 4 against 4, without rating limits. One place is freed again and again, so that one search follows the other. That is close to the worst case, and far from a normal evening.

| `search_limit` | One search and the match it forms, median | Longest | Answer to `ping` meanwhile, longest |
| --- | --- | --- | --- |
| 200000 (default) | 59 ms | 61 ms | 61 ms |
| 20000 | 28 ms | 31 ms | 31 ms |

- Each was done 50 times.
- Memory with this queue: 10 MiB.

A `ping` that arrives during a search waits for its end. This is the bounded step of requirement T3. The library's own figures show that other queues can take longer.

## Many ratings

100,000 players in one rating list, and a snapshot after every result instead of every 1,000 records.

| | Time |
| --- | --- |
| Start of the program until it listens | 57 ms |
| Answer to `top` with 100 players, median of 200 | 1.3 ms |
| Answer to a `ping` that arrives during compacting, longest of 20 | 38 ms |

Memory: 12 MiB.

## Many results

Measured once by hand, not with the tool: 10,000 matches of 4 against 4 in one run, all remembered with their rating changes. The server then used 25 MiB, and 16 MiB after a new start. A snapshot had 2.8 MB.
