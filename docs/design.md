# Design

How the server works inside, and why. The messages are in [protocol.md](protocol.md).

## Threads

| Thread | Work |
| --- | --- |
| Engine, one | Owns the engine, the ratings, the journal and the event log. Nobody else touches them |
| Listener, one | Accepts connections and nothing more |
| Reader, one for each connection | Checks `hello`, splits lines, turns them into requests, puts them in line |
| Writer, one for each connection | Sends what is in the connection's outbox |

One owner means no locks around the state, and everything happens one after the other. Threads of the standard library are enough for the few clients a zone has, and need no async runtime. Reading and checking a message happens on the reader's thread, so that nonsense costs the engine thread almost nothing.

Refusals for unreadable lines take the same way through the line as good requests. That is what keeps the answers in order.

## The clock and deadlines

The clock is the steady clock of the system, in milliseconds since the start. It never goes back.

A request gets its time under the lock that also puts it in line. The engine thread learns under the same lock that the line is empty, and what time that was. So times in the line never go down, and once the engine has moved its clock to a time, no request with an earlier one can still turn up. Before each request the engine's clock moves to the time the request arrived, not to the time it is handled.

**Taking turns.** Each connection has a line of its own, and the engine thread takes one request from each in turn. So a client that sends thousands of requests holds up the others by one request at a time, not by all of them. Within a connection the order stays. Between connections there is one exception: while anybody waits with a request from before the next deadline of the engine, requests from after it must wait. A request can therefore be handled after one that arrived a little later, but never after a deadline between them.

It follows that an answer that arrived before a deadline counts, even if the engine thread was busy searching while the deadline passed.

One limit remains. A connection may have only so many requests in line (`max_waiting_requests`). A line that waits behind that limit has not arrived yet. So nobody can fill the memory, and nobody can hold up others.

**The clock begins at one hour, not at zero.** A player may bring up to an hour of waiting time along. The engine stores the time when the waiting began, and it knows no times before zero.

## Places

The engine keeps a place for a match until it is told that the place is clear. After a match that was started, only the zone can know that. A match that ended before its start never sent anybody there, so the server tells the engine at once. The event says which of the two it is.

## Forming matches

A search runs when somebody joined, left or came back, when a place became free, when a hold ends, or once a second while a rating limit is still relaxing or patience still running for somebody who waits. When time can make no difference there is no timer at all, and an idle server sleeps.

A search may take long with a long queue. So one step offers the engine one free place and forms at most one match. Then the requests in line get their turn, then comes the next step. The setting `search_limit` bounds the work of a step. A steady stream of requests cannot put off a search forever: after 256 requests a due search goes first.

The time to answer counts from the engine's clock at the beginning of the search, so the search itself uses up a little of it.

## Events

After every call to the engine its events are turned into lines at once, while the match is as the event left it. A line exists once in memory and is shared by the log and all outboxes.

A returning client gets the old events it asks for without counting them toward its outbox, because they are in the log anyway. Once per connection, so that this cannot be repeated until the memory is full. New events that arrive meanwhile do count.

`subscribe` runs on the engine thread like everything else. No event can fall between the old ones and the new ones.

## Slow clients

The engine thread never waits for a client. An outbox takes one more line as long as it is below its limit, so one long answer cannot throw out a client that reads. At the limit the connection is closed.

Closing a connection does not wake a thread that is stuck in it on every system. On Windows it does not. Therefore writing has a time limit, and reading looks up once a second to see whether its connection was closed. The look leaves the data in place, because Windows does not promise that nothing is lost when a read is cut short.

A client that says nothing for `idle_ms` is disconnected. The system does not always notice when the other computer is gone, and such a connection would hold its seat forever. Being subscribed does not help, because writing to a computer that is gone can seem to work for a long time.

## Stopping

After the stop signal nobody new is accepted and no match is formed. The engine thread goes on with what is in line, and with what clients had sent before and is still on its way. It ends when nothing came for a quarter of a second, or after three seconds. Then the outboxes are written, for up to a second, and the connections are closed.

## The order of saving

For a result:

1. The engine records it in memory and works out the ratings.
2. The record is appended to the journal in one write, and the file is flushed.
3. The server's own ratings change.
4. The events go out.
5. The answer goes out.

Nobody hears of a result before step 2 is done. If step 2 fails, memory and disk may differ, and nobody can tell what is on the disk. So the reporter gets `storage_failed`, no event is sent, and the server stops. The next run reads what is really there.

**A crash between 2 and 5.** The result is saved and nobody was told. The reporter asks the next run, which finds the match in the journal and says `already_counted`, with the rating changes from the journal. A crash before 2 is done leaves nothing or an unfinished line, and the next run says `match_lost`. After a crash both are exact. After a backup was put back, `match_lost` only means that this folder has no result.

**A flush for each result.** It costs about as much as one write to the disk. A zone reports a few results in a minute, so gathering several in one flush would only make the code harder to check.

## Files

`journal-N.jsonl` has the records after number N, `snapshot-N.json` the sum of all up to N. Each line has a checksum. Records are numbered without gaps over the life of the folder. The first line of each file has the random id of the folder, so a file from another folder is refused. JSON, because a person must be able to read it when something went wrong.

**Compacting** at record N:

1. Create `journal-N` with its first line; flush the file, then the folder. New records go there.
2. Write `snapshot-N.tmp`; flush it, rename it to `snapshot-N.json`, flush the folder.
3. Delete files older than the snapshot before this one. If that fails, say so and try again next time.

After a crash in step 1 the old snapshot and both journals fit together. After a crash in step 2 as well. The generation before stays, so even a rename that a system forgot costs nothing.

**Files in use.** On Windows a backup program or a virus scanner can hold a file for a moment. An old file that cannot be deleted is no danger, because nobody reads it, so it is never a reason to stop. The new snapshot must get its name, so the server tries that again for up to a second. Any other failure, or one that lasts, stops the server.

**Flushing the folder.** A new file can be lost in a power cut although its contents were flushed, if its name was not. Linux needs the folder flushed for that. Windows allows it too, if the folder is opened for writing. If a file system refuses, the server does not start, because it could not keep its promise.

**Starting.** Before anything else, the server flushes the journal and the folder it has read. A program that was killed can leave records and names that everybody can read but that are not on the disk yet. Without this flush, a later power cut could take away what the new run has already called counted.

**Reading.** The newest snapshot must be whole, the journal of the same number must be there, and the numbers must go on without a gap. The only fault that is accepted is an unfinished last line. Its bytes go into a file of their own before the journal is shortened, because a crash and an interrupted copy look the same from here. A whole record whose line feed was changed is damage. Damage stops the start, because a server that repairs silently can also lose silently.

The tests stop the disk at every single operation of a busy time, in two ways: the program dies, or the power is cut and any part of what was not flushed is gone. Then the server starts again, works for a while, and the power is cut once more.

## Names of runs

Every start appends a record to the journal and is numbered by it. The name is that number and 64 random bits: `r12-` and 16 digits. The number does not depend on the time of day. The random part is for a data folder that was deleted or put back from a copy.

The number also says which runs are older than the oldest result that is still remembered. For their matches the server says `match_too_old` instead of `match_lost`, because a result may have been counted and forgotten.

The random bits, here and in the id of a folder, come from the standard library: it seeds its hash maps from the random source of the system. That is enough to tell runs and folders apart. It is not a secret, and nothing depends on nobody guessing it.

## The MMR

The engine of the library rates with one whole number. An MMR needs the uncertainty too, and a result can say more than the ranks. So for a format with an MMR the engine keeps no ratings: it gets the rounded rating to form matches with, and the server calls the library's `skill` module with the result. The rules stay in the library.

The details of a result are checked and the new skills worked out before the engine hears of the result, so a wrong detail changes nothing and the result can be sent again. The skills before and after are in the journal, not the details. A start reads them back exactly as they were and never works them out again, so an update of the library cannot change the past.

In the journal a skill is a list where a plain rating is a number, and a snapshot with skills has version 2. Version 0.1 therefore refuses such a folder. Otherwise it would read the ratings and lose the uncertainty without a word.

## Where the library sets limits

- **One rating for each waiting player.** The library cannot hold a different rating for each format somebody waits for. So the formats of one `join` must share a rating list, and other joins are refused. Working the ratings out again here would be a second set of rules.
- **No expected players.** The library can hold a match for players who are expected soon. No message says who is expected, so the setting is refused instead of doing nothing.
- **Places are for every format.** The library gives the best match the first free place. It cannot keep a place for one format.
- **The keys to matches** (`HostCapability`) stay inside the server, because the library gives each out once and they cannot be saved.
