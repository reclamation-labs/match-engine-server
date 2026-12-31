# The connection

How a program talks to Match Engine Server, protocol version 1. Every example here is run against the server by the test `c1_every_example_in_the_document_is_true`, line by line.

## Basics

- TCP. Each message is one JSON object on one line, in UTF-8, ending in a line feed. A carriage return before it does no harm, and empty lines are ignored.
- `>` is what the client sends and `<` what the server sends. Neither sign is part of the message. Words in brackets are not sent at all.
- The first message is `hello`. The server answers nothing else before it.
- Every other message is a request with `do`. It gets exactly one answer. Answers come in the order of the requests, so a client may send many without waiting.
- A request may have an `id`, a string of up to 64 bytes or a whole number. The answer has the same `id`. A message that cannot be read, for example because it is not JSON or a field appears twice, is answered without it.
- An answer has `"ok": true` and fields, or `"ok": false` and an `error` with a `code` for programs and a `text` for people. Codes stay the same; texts may change.
- After `subscribe`, events come between the answers. An event has `event`; an answer has `ok`.
- The order of the fields in a message means nothing. A field the server does not know is refused. A client should ignore fields it does not know, because later versions may add some.
- To send no value, leave the field out. `null` is not the same.

The examples use [examples/settings.json](../examples/settings.json). In them the run is always called `r1-0123456789abcdef`; a real name ends in other digits each time.

## Hello

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"ping","id":"first"}
< {"id":"first","now_ms":3600000,"ok":true}
(1500 ms pass)
> {"do":"ping","id":2}
< {"id":2,"now_ms":3601500,"ok":true}
```

| Field of the answer | Meaning |
| --- | --- |
| `run` | The name of this run. Every start of the server has a new one |
| `server` | The version of the server |
| `now_ms` | The clock of the server |

**When `run` is not the one you saw before, the server was started again.** The queue, the matches and the penalties are gone, and places are free. Stop matches that are still being played, or finish them without a result, and let the players join again. Then report results that were not acknowledged; see [After a restart](#after-a-restart).

If `hello` is refused, the server hangs up.

```session
> {"do":"queue"}
< {"error":{"code":"hello_expected","text":"the first message must be hello"},"ok":false}
```

```session
> {"do":"hello","protocol":1,"token":"a-wrong-token-1234"}
< {"error":{"code":"bad_token","text":"the token is wrong"},"ok":false}
```

```session
> {"do":"hello","protocol":2,"token":"change-me-0123456789"}
< {"error":{"code":"unsupported_protocol","supported":[1],"text":"this server speaks protocol 1"},"ok":false}
```

A client that does not say `hello` in time is told so:

```session {"hello_ms":100}
< {"error":{"code":"hello_timeout","text":"hello did not come in time"},"ok":false}
```

A client that sends nothing for five minutes is told so and disconnected, a subscriber too. The time is a setting, `idle_ms`. Send a `ping` now and then, for example every minute, and you stay.

```session {"idle_ms":100}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
< {"error":{"code":"idle_timeout","text":"nothing came for so long; send ping to stay connected"},"ok":false}
```

## Time

All times are in milliseconds and end in `_ms`. The clock begins at 3600000, one hour, at the start of each run and never goes back. So times of different runs cannot be compared. `waited_ms` is not a time but a duration: how long somebody has waited so far. `ping` and `hello` give the server's `now_ms`, so that a client can work out how long is left. A deadline itself is too late: with `"answer_before_ms": 3615000`, an answer that arrives at 3615000 does not count. An answer arrives when the server has read its line, however busy it is.

## Names

Names of players, groups and formats have 1 to 64 bytes and no control characters. They are compared exactly, so `Pilot` and `pilot` are two players. Give each player one name everywhere.

A match is named by one string, such as `r1-0123456789abcdef/1`. Send it back as it came.

## A duel from start to end

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"subscribe"}
< {"next_event":4,"ok":true,"run":"r1-0123456789abcdef"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-a","number":4,"players":[{"player":"pilot-a","rating":1500}],"waited_ms":0}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-b","number":5,"players":[{"player":"pilot-b","rating":1500}],"waited_ms":0}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
< {"accepted":[],"answer_before_ms":3615000,"at_ms":3600000,"event":"match_formed","format":"duel","formed_ms":3600000,"match":"r1-0123456789abcdef/1","number":6,"place":{"arena":"match1","server":"zone","slot":"1"},"sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"state":"ready_check"}
(2000 ms pass)
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"answer":"accept","at_ms":3602000,"event":"answered","match":"r1-0123456789abcdef/1","number":7,"player":"pilot-a"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-b","answer":"accept"}
< {"answer":"accept","at_ms":3602000,"event":"answered","match":"r1-0123456789abcdef/1","number":8,"player":"pilot-b"}
< {"at_ms":3602000,"event":"match_ready","format":"duel","formed_ms":3600000,"match":"r1-0123456789abcdef/1","number":9,"place":{"arena":"match1","server":"zone","slot":"1"},"sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"start_before_ms":3662000,"state":"ready"}
< {"match":"r1-0123456789abcdef/1","ok":true,"start_before_ms":3662000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"at_ms":3602000,"event":"match_started","format":"duel","formed_ms":3600000,"left_early":[],"match":"r1-0123456789abcdef/1","number":10,"place":{"arena":"match1","server":"zone","slot":"1"},"sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"state":"active"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"active"}
(90000 ms pass)
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2]}
< {"at_ms":3692000,"clear_needed":true,"ended_ms":3692000,"event":"match_ended","format":"duel","formed_ms":3600000,"match":"r1-0123456789abcdef/1","number":11,"place":{"arena":"match1","server":"zone","slot":"1"},"ranks":[1,2],"ratings":[[{"after":1516,"before":1500,"player":"pilot-a"}],[{"after":1484,"before":1500,"player":"pilot-b"}]],"reason":"settled","sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"state":"ended"}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1516,"before":1500,"player":"pilot-a"}],[{"after":1484,"before":1500,"player":"pilot-b"}]],"result":"counted"}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"at_ms":3692000,"event":"place_cleared","match":"r1-0123456789abcdef/1","number":12,"place":{"arena":"match1","server":"zone","slot":"1"}}
< {"cleared_now":true,"match":"r1-0123456789abcdef/1","ok":true}
> {"do":"rating","player":"pilot-a","format":"duel"}
< {"ok":true,"player":"pilot-a","rating":1516,"rating_list":"duel","stored":true}
> {"do":"top","format":"duel","count":2}
< {"ok":true,"players":[{"player":"pilot-a","rating":1516},{"player":"pilot-b","rating":1484}],"rating_list":"duel"}
```

The events that a request causes come before its answer. Matches are formed by the server a moment later, so `match_formed` comes after the answer to the last `join`.

## Joining

| Request | Fields |
| --- | --- |
| `join` alone | `player`, `formats`, and if you like `rating` and `waited_ms` |
| `join` as a group | `group`, `players` with a `player` and if you like a `rating` for each, `formats`, and if you like `waited_ms` |
| `leave` | `player` |

- **Rating.** Leave `rating` out. The player then gets the stored rating of that format, or the format's starting rating. If you give one, it is used instead, and the rating after the match is worked out from it and stored. A client that always sends the same rating undoes what its players have won.
- **Several formats.** A join may name several formats if they share a rating list. The engine knows one rating for each waiting player, so formats with different lists are refused.
- **Groups.** A group plays on one side. Someone who joins alone queues as a group with the player's name, so give your groups names that no player has, for example with a prefix as below.
- **Leaving.** The whole group leaves the queue with the player, because it is no longer the group that joined. The answer shows who they were, so that the others can join again. `waited_ms` from that answer keeps their waiting time.
- **Waiting time.** `waited_ms` says how long the group has waited already, for example before a restart of the server. More than an hour counts as an hour.

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","group":"group:wing","players":[{"player":"pilot-a"},{"player":"pilot-b","rating":1620}],"formats":["4v4"]}
< {"group":"group:wing","ok":true,"players":[{"player":"pilot-a","rating":1500},{"player":"pilot-b","rating":1620}]}
> {"do":"queue"}
< {"groups":[{"formats":["4v4"],"group":"group:wing","players":[{"player":"pilot-a","rating":1500},{"player":"pilot-b","rating":1620}],"waited_ms":0}],"next_event":5,"ok":true}
> {"do":"player","player":"pilot-b"}
< {"group":"group:wing","ok":true,"player":"pilot-b","waited_ms":0,"where":"queue"}
(5000 ms pass)
> {"do":"leave","player":"pilot-b"}
< {"formats":["4v4"],"group":"group:wing","ok":true,"players":[{"player":"pilot-a","rating":1500},{"player":"pilot-b","rating":1620}],"waited_ms":5000}
> {"do":"join","player":"pilot-a","formats":["4v4"],"waited_ms":5000}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"player","player":"pilot-b"}
< {"ok":true,"player":"pilot-b","where":"absent"}
```

What can be refused:

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["4v4"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-a","formats":["4v4"]}
< {"error":{"code":"already_queued","player":"pilot-a","text":"player pilot-a is already queued"},"ok":false}
> {"do":"join","player":"pilot-b","formats":["chess"]}
< {"error":{"code":"unknown_format","format":"chess","text":"there is no format chess"},"ok":false}
> {"do":"join","player":"pilot-b","formats":["duel","4v4"]}
< {"error":{"code":"different_rating_lists","text":"the formats of one join must share a rating list"},"ok":false}
> {"do":"join","player":"pilot-b","formats":[]}
< {"error":{"code":"no_format","text":"a join needs a format"},"ok":false}
> {"do":"join","player":"","formats":["duel"]}
< {"error":{"code":"invalid_id","text":"ids must be 1 to 64 bytes, no control codes"},"ok":false}
> {"do":"join","group":"pilot-a","players":[{"player":"pilot-b"}],"formats":["duel"]}
< {"error":{"code":"duplicate_group","group":"pilot-a","text":"group pilot-a already exists"},"ok":false}
> {"do":"join","group":"group:two","players":[{"player":"pilot-b"},{"player":"pilot-c"}],"formats":["duel"]}
< {"error":{"code":"group_too_large","text":"a group of 2 fits none of the formats"},"ok":false}
> {"do":"join","group":"group:two","players":[{"player":"pilot-b"},{"player":"pilot-b"}],"formats":["4v4"]}
< {"error":{"code":"duplicate_player","player":"pilot-b","text":"player pilot-b appears twice"},"ok":false}
> {"do":"join","group":"group:two","players":[],"formats":["4v4"]}
< {"error":{"code":"no_players","text":"a group of 0; 1 to 64 allowed"},"ok":false}
> {"do":"leave","player":"pilot-b"}
< {"error":{"code":"not_queued","player":"pilot-b","text":"player pilot-b is not queued"},"ok":false}
```

## Asking for the state

| Request | Answer |
| --- | --- |
| `player` with `player` | `where` is `absent`, `queue` or `match` |
| `queue` | Every waiting group |
| `matches` | `matches` that have not ended, and `to_clear`: places still held by a match that has |
| `formats` | The formats of the settings |
| `ping` | The time |

`queue` and `matches` have a `next_event`: the number of the first event that is not in the answer yet.

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"formats"}
< {"formats":[{"format":"duel","max_size_difference":0,"mmr":null,"rated":true,"rating_list":"duel","ready_ms":15000,"sides":[{"max":1,"min":1},{"max":1,"min":1}],"start_ms":60000,"starting_rating":1500},{"format":"4v4","max_size_difference":0,"mmr":null,"rated":true,"rating_list":"4v4","ready_ms":20000,"sides":[{"max":4,"min":4},{"max":4,"min":4}],"start_ms":60000,"starting_rating":1500},{"format":"hockey","max_size_difference":0,"mmr":null,"rated":true,"rating_list":"hockey","ready_ms":15000,"sides":[{"max":6,"min":4},{"max":6,"min":4}],"start_ms":60000,"starting_rating":1500}],"ok":true}
> {"do":"matches"}
< {"matches":[],"next_event":4,"ok":true,"to_clear":[]}
```

## The ready check

| `answer` | Meaning | Penalty |
| --- | --- | --- |
| `accept` | Ready to play | |
| `decline` | Does not want this match | As for a decline |
| `no_answer` | Will not answer; the same as letting the time run out | As for no answer |
| `disconnected` | Lost the connection | None |

Anything but `accept` ends the match, also after everyone accepted and until it starts. Groups in which nobody refused go back to the queue with their waiting time. A group in which someone did is `dissolved`; the event lists its `released` members, who may join again with the `waited_ms` of the event.

When everyone has accepted, the match is `ready` and must be started before `start_before_ms`. Otherwise it ends, nobody is penalized and everyone goes back to the queue.

**A match that ends before `start` gives its place back by itself**, whatever the reason. `match_ended` then has `"clear_needed": false`, and `place_cleared` follows. Nobody needs to send `clear`, but it does no harm. So bring the players to the place only when `start` was answered with ok; before that, the next match may get the same place. A match that was started always needs a `clear`, also when it was cancelled; see [below](#during-and-after-a-match).

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"subscribe"}
< {"next_event":4,"ok":true,"run":"r1-0123456789abcdef"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-a","number":4,"players":[{"player":"pilot-a","rating":1500}],"waited_ms":0}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-b","number":5,"players":[{"player":"pilot-b","rating":1500}],"waited_ms":0}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
< {"accepted":[],"answer_before_ms":3615000,"at_ms":3600000,"event":"match_formed","format":"duel","formed_ms":3600000,"match":"r1-0123456789abcdef/1","number":6,"place":{"arena":"match1","server":"zone","slot":"1"},"sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"answer":"accept","at_ms":3600000,"event":"answered","match":"r1-0123456789abcdef/1","number":7,"player":"pilot-a"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"error":{"code":"in_match","match":"r1-0123456789abcdef/1","player":"pilot-a","text":"player pilot-a is in match 1"},"ok":false}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"error":{"code":"wrong_state","state":"ready_check","text":"not possible while the match is ready_check"},"ok":false}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-c","answer":"accept"}
< {"error":{"code":"not_in_match","player":"pilot-c","text":"player pilot-c is not in this match"},"ok":false}
(15000 ms pass)
< {"at_ms":3615000,"clear_needed":false,"ended_ms":3615000,"event":"match_ended","format":"duel","formed_ms":3600000,"match":"r1-0123456789abcdef/1","number":8,"place":{"arena":"match1","server":"zone","slot":"1"},"reason":"ready_check_failed","sides":[[{"player":"pilot-a","rating":1500}],[{"player":"pilot-b","rating":1500}]],"state":"ended"}
< {"at_ms":3615000,"blocked_until_ms":3675000,"event":"reneged","kind":"no_answer","match":"r1-0123456789abcdef/1","number":9,"player":"pilot-b","points":2}
< {"at_ms":3615000,"event":"requeued","group":"pilot-a","match":"r1-0123456789abcdef/1","number":10}
< {"at_ms":3615000,"event":"dissolved","group":"pilot-b","match":"r1-0123456789abcdef/1","number":11,"released":[],"waited_ms":15000}
< {"at_ms":3615000,"event":"place_cleared","match":"r1-0123456789abcdef/1","number":12,"place":{"arena":"match1","server":"zone","slot":"1"}}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"error":{"code":"blocked","players":[{"player":"pilot-b","until_ms":3675000}],"text":"blocked: pilot-b until 3675000 ms"},"ok":false}
> {"do":"penalty","player":"pilot-b"}
< {"blocked_until_ms":3675000,"ok":true,"player":"pilot-b","points":2}
> {"do":"pardon","player":"pilot-b"}
< {"at_ms":3615000,"event":"pardoned","number":13,"player":"pilot-b"}
< {"forgiven":true,"ok":true,"player":"pilot-b"}
> {"do":"penalty","player":"pilot-b"}
< {"blocked_until_ms":null,"ok":true,"player":"pilot-b","points":0}
```

`penalty` gives the points and, while the player may not queue, `blocked_until_ms`. `pardon` forgives everything.

## During and after a match

| Request | Fields | Meaning |
| --- | --- | --- |
| `start` | `match` | The match begins. Only once |
| `left_early` | `match`, `player` | A player left for good. The match goes on and the player gets the penalty points |
| `result` | `match`, `ranks` | The result; see below |
| `cancel` | `match` | Call the match off, before or after its start. No rating changes |
| `clear` | `match` | The place is empty and may be used again. Until then no match gets it. Needed after every match that was started, whatever ended it |

`ranks` has one number for each side, in the order of `sides`. The lowest is best and equal numbers are a tie: `[1,2]` means the first side won, `[1,1]` is a draw, `[2,1,2]` means the second of three won. Only the order counts, so `[1,1,3]` and `[1,1,2]` are the same result.

**When the answer says `counted`, the result is saved on the disk.** Report until you get an answer. Reporting the same result again changes nothing, and the answer has the same `ratings` as the first time:

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
(the match is formed)
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-b","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"start_before_ms":3660000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"active"}
> {"do":"left_early","match":"r1-0123456789abcdef/1","player":"pilot-b"}
< {"ok":true,"player":"pilot-b","recorded_now":true}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"error":{"code":"match_not_ended","text":"the match has not ended"},"ok":false}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2,3]}
< {"error":{"code":"wrong_number_of_sides","expected":2,"text":"a ranking of 3 sides for a match of 2"},"ok":false}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2]}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1516,"before":1500,"player":"pilot-a"}],[{"after":1484,"before":1500,"player":"pilot-b"}]],"result":"counted"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2]}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1516,"before":1500,"player":"pilot-a"}],[{"after":1484,"before":1500,"player":"pilot-b"}]],"result":"already_counted"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[2,1]}
< {"error":{"code":"result_conflict","recorded":[1,2],"text":"a different result has been recorded"},"ok":false}
> {"do":"matches"}
< {"matches":[],"next_event":14,"ok":true,"to_clear":[{"match":"r1-0123456789abcdef/1","place":{"arena":"match1","server":"zone","slot":"1"}}]}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"cleared_now":true,"match":"r1-0123456789abcdef/1","ok":true}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"cleared_now":false,"match":"r1-0123456789abcdef/1","ok":true}
> {"do":"cancel","match":"r1-0123456789abcdef/1"}
< {"error":{"code":"wrong_state","state":"ended","text":"not possible while the match is ended"},"ok":false}
> {"do":"cancel","match":"r1-0123456789abcdef/2"}
< {"error":{"code":"unknown_match","text":"no such match"},"ok":false}
```

Every client may report on every match; the server does not care which one started it. A client that lost its connection connects again, asks for `matches` and goes on. If the answer to `start` was lost, starting again is refused with `wrong_state` and the state `active`: the match did start.

## Ratings

| Request | Fields | Answer |
| --- | --- | --- |
| `rating` | `player`, `format` | The stored rating. `stored` is false if there is none; `rating` is then what the player would start with |
| `top` | `format`, and `count` up to 100 (10 if left out) | The highest ratings. Equal ones are sorted by name |

A rating is stored when a rated match with that player is counted. Formats with the same `rating_list` share their ratings.

### With an MMR

Formats with a [`mode` or an `mmr`](settings.md#mmr) know more about each player, and a result may say more. All of it is optional:

| Field of `result` | Meaning |
| --- | --- |
| `margin` | How clearly it was won, from 0 for the closest result to 1 for a rout. For a score, the difference divided by the higher number: 5 to 2 is 0.6 |
| `stake` | How much the match counts, from 0 to 1. 0 moves nothing, for matches against bots |
| `pilots` | A list with one object for each player there is something to say about |

| Field of a pilot | Meaning |
| --- | --- |
| `player` | Needed |
| `performance` | What they did, in any number that is twice as high for twice as much. Compared with their teammates only |
| `share` | The part of the match they played, above 0 and up to 1 |
| `side` | From 1. Needed for somebody who came in and was not in the match before |

Other formats ignore these fields. `rating` and `top` answer with `rating`, `uncertainty`, `proven` and `matches`. `proven` is the rating less twice the uncertainty, and orders the board. `top` has only players who finished their placement matches, and `rating` says so in `placed`.

| Request | Fields | Answer |
| --- | --- | --- |
| `chance` | `format`, `sides` with a list of players for each | The chance of each side to win, if they played now |
| `teams` | `format`, `players`, 2 to 64 | The two most even teams, and their chances |

With [examples/settings-mmr.json](../examples/settings-mmr.json):

```session mmr
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["svs-1v1"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["svs-1v1"]}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
(the match is formed)
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-b","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"start_before_ms":3660000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"active"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2],"margin":0.6}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1675,"before":1500,"matches":1,"player":"pilot-a","proven":1167,"uncertainty_after":254,"uncertainty_before":300}],[{"after":1325,"before":1500,"matches":1,"player":"pilot-b","proven":816,"uncertainty_after":254,"uncertainty_before":300}]],"result":"counted"}
> {"do":"rating","player":"pilot-a","format":"svs-1v1"}
< {"matches":1,"ok":true,"placed":false,"player":"pilot-a","proven":1167,"rating":1675,"rating_list":"svs-1v1","stored":true,"uncertainty":254}
> {"do":"chance","format":"svs-1v1","sides":[["pilot-a"],["pilot-b"]]}
< {"chances":[0.7908,0.2092],"format":"svs-1v1","ok":true}
> {"do":"teams","format":"eg-baseduel-4v4","players":["pilot-a","pilot-b","pilot-c","pilot-d"]}
< {"chances":[0.5,0.5],"format":"eg-baseduel-4v4","ok":true,"sides":[["pilot-a","pilot-b"],["pilot-c","pilot-d"]]}
> {"do":"chance","format":"plain","sides":[["pilot-a"],["pilot-b"]]}
< {"error":{"code":"no_mmr","text":"the format plain has no MMR"},"ok":false}
```

## Events

`subscribe` without more begins with the next event. A connection can subscribe once.

To go on after a lost connection, give the `run` and the number of the first event you want:

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"subscribe"}
< {"next_event":4,"ok":true,"run":"r1-0123456789abcdef"}
> {"do":"subscribe"}
< {"error":{"code":"already_subscribed","text":"this connection is subscribed already"},"ok":false}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-a","number":4,"players":[{"player":"pilot-a","rating":1500}],"waited_ms":0}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
(the client connects again)
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"subscribe","run":"r1-0123456789abcdef","from":4}
< {"next_event":4,"ok":true,"run":"r1-0123456789abcdef"}
< {"at_ms":3600000,"event":"joined","formats":["duel"],"group":"pilot-a","number":4,"players":[{"player":"pilot-a","rating":1500}],"waited_ms":0}
```

If that is not possible, the answer says why. `subscribe` again without `from`, then ask for `queue` and `matches`. An event with a number below their `next_event` is in the answers already.

```session {"keep_events":2}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"subscribe","run":"r1-0123456789abcdef","from":1}
< {"error":{"code":"events_gone","next_event":4,"oldest":2,"text":"these events are no longer kept"},"ok":false}
> {"do":"subscribe","run":"r0-aaaaaaaaaaaaaaaa","from":3}
< {"error":{"code":"events_other_run","next_event":4,"oldest":2,"text":"these events are not from this run"},"ok":false}
> {"do":"subscribe","run":"r1-0123456789abcdef","from":9}
< {"error":{"code":"events_not_yet","next_event":4,"oldest":2,"text":"there is no such event yet"},"ok":false}
```

Numbers go up by one without gaps. All events have `event`, `number` and `at_ms`.

| Event | Fields | Meaning |
| --- | --- | --- |
| `format_registered` | `format` | At the start, one for each format |
| `joined` | `group`, `players`, `formats`, `waited_ms` | A group is in the queue |
| `left_queue` | `group`, `player` | A group left the queue, because of this player |
| `match_formed` | A match | Ask its players |
| `answered` | `match`, `player`, `answer` | |
| `match_ready` | A match | Everyone accepted; start it |
| `match_started` | A match | |
| `player_left_early` | `match`, `player` | |
| `match_ended` | A match, `clear_needed` | With the `reason`: `settled`, `ready_check_failed`, `start_timed_out` or `cancelled`. `clear_needed` is true if the match was started: send `clear` when the place is empty. Otherwise the place is free already |
| `requeued` | `match`, `group` | A group is back in the queue, with its waiting time |
| `dissolved` | `match`, `group`, `released`, `waited_ms` | A group is not, because of one of its members |
| `reneged` | `match`, `player`, `kind`, `points`, `blocked_until_ms` | A broken commitment: `declined`, `no_answer` or `left_early` |
| `standing_improved` | `player`, `points`, `blocked_until_ms` | A match played to its end earned points back |
| `pardoned` | `player` | |
| `place_cleared` | `match`, `place` | The place is free, after a `clear` or by itself |

A match, in these events and in `matches`, has:

| Field | When |
| --- | --- |
| `match`, `format`, `sides`, `state`, `formed_ms`, `place` | Always. `sides` has a list of players for each side, with the ratings they had when the match was formed |
| `answer_before_ms`, `accepted` | `ready_check` |
| `start_before_ms` | `ready` |
| `left_early` | `active` |
| `ended_ms`, `reason` | `ended` |
| `ranks`, `ratings` | `ended` and `settled`. The ranks are made simple: `[7,3]` becomes `[2,1]`. For an unrated format, `before` and `after` are equal |

`rating_updated` has a `player` and the new `rating`. It comes after a result with an MMR, for players who are back in the queue. `rating_model_registered` never happens in this version.

## After a restart

A result that was saved but not acknowledged is known to the next run. It answers `already_counted`, with the rating changes that were stored. For a match without a saved result it answers `match_lost`: no result of it is in the data folder. That is as much as the server can know. If the folder was put back from a backup, a result may have been counted that this folder does not have.

```session {"remember_results":1}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
(the match is formed)
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-b","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"start_before_ms":3660000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"active"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,1]}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1500,"before":1500,"player":"pilot-a"}],[{"after":1500,"before":1500,"player":"pilot-b"}]],"result":"counted"}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"cleared_now":true,"match":"r1-0123456789abcdef/1","ok":true}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
(the match is formed)
(the server starts again)
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r2-0123456789abcdef","server":"0.2.0"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,1]}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1500,"before":1500,"player":"pilot-a"}],[{"after":1500,"before":1500,"player":"pilot-b"}]],"result":"already_counted"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,2]}
< {"error":{"code":"result_conflict","recorded":[1,1],"text":"a different result has been recorded"},"ok":false}
> {"do":"result","match":"r1-0123456789abcdef/2","ranks":[1,2]}
< {"error":{"code":"match_lost","text":"the match is not from this run and no result of it is known here"},"ok":false}
> {"do":"start","match":"r1-0123456789abcdef/2"}
< {"error":{"code":"other_run","text":"from another run of the engine"},"ok":false}
```

The server remembers the newest results, 10,000 unless the settings say otherwise. For an older match it cannot say whether it was counted. Here it remembers one:

```session {"remember_results":1}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> {"do":"join","player":"pilot-a","formats":["duel"]}
< {"group":"pilot-a","ok":true,"players":[{"player":"pilot-a","rating":1500}]}
> {"do":"join","player":"pilot-b","formats":["duel"]}
< {"group":"pilot-b","ok":true,"players":[{"player":"pilot-b","rating":1500}]}
(the match is formed)
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-a","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/1","player":"pilot-b","answer":"accept"}
< {"match":"r1-0123456789abcdef/1","ok":true,"start_before_ms":3660000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/1"}
< {"match":"r1-0123456789abcdef/1","ok":true,"state":"active"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,1]}
< {"match":"r1-0123456789abcdef/1","ok":true,"ratings":[[{"after":1500,"before":1500,"player":"pilot-a"}],[{"after":1500,"before":1500,"player":"pilot-b"}]],"result":"counted"}
> {"do":"clear","match":"r1-0123456789abcdef/1"}
< {"cleared_now":true,"match":"r1-0123456789abcdef/1","ok":true}
> {"do":"join","player":"pilot-c","formats":["duel"]}
< {"group":"pilot-c","ok":true,"players":[{"player":"pilot-c","rating":1500}]}
> {"do":"join","player":"pilot-d","formats":["duel"]}
< {"group":"pilot-d","ok":true,"players":[{"player":"pilot-d","rating":1500}]}
(the match is formed)
> {"do":"answer","match":"r1-0123456789abcdef/2","player":"pilot-c","answer":"accept"}
< {"match":"r1-0123456789abcdef/2","ok":true,"state":"ready_check"}
> {"do":"answer","match":"r1-0123456789abcdef/2","player":"pilot-d","answer":"accept"}
< {"match":"r1-0123456789abcdef/2","ok":true,"start_before_ms":3660000,"state":"ready"}
> {"do":"start","match":"r1-0123456789abcdef/2"}
< {"match":"r1-0123456789abcdef/2","ok":true,"state":"active"}
> {"do":"result","match":"r1-0123456789abcdef/2","ranks":[1,2]}
< {"match":"r1-0123456789abcdef/2","ok":true,"ratings":[[{"after":1516,"before":1500,"player":"pilot-c"}],[{"after":1484,"before":1500,"player":"pilot-d"}]],"result":"counted"}
(the server starts again)
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r2-0123456789abcdef","server":"0.2.0"}
> {"do":"result","match":"r1-0123456789abcdef/1","ranks":[1,1]}
< {"error":{"code":"match_too_old","text":"the match is so old that it is not known whether it was counted"},"ok":false}
> {"do":"result","match":"r1-0123456789abcdef/2","ranks":[1,2]}
< {"match":"r1-0123456789abcdef/2","ok":true,"ratings":[[{"after":1516,"before":1500,"player":"pilot-c"}],[{"after":1484,"before":1500,"player":"pilot-d"}]],"result":"already_counted"}
```

## Broken messages

A broken line gets an error and the connection goes on.

```session
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
> what is this
< {"error":{"code":"bad_json","text":"expected value at line 1 column 1"},"ok":false}
> {"do":"dance","id":1}
< {"error":{"code":"unknown_request","text":"do: there is no such request"},"id":1,"ok":false}
> {"do":"leave","id":2}
< {"error":{"code":"bad_message","text":"player: is missing"},"id":2,"ok":false}
> {"do":"join","player":"pilot-a","player":"pilot-b","formats":["duel"]}
< {"error":{"code":"bad_message","text":"player: appears twice in one object"},"ok":false}
> {"do":"ping","id":3,"loud":true}
< {"error":{"code":"bad_message","text":"loud: is not a known field"},"id":3,"ok":false}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"error":{"code":"hello_again","text":"hello was said already"},"ok":false}
(a line with the byte FF)
< {"error":{"code":"not_utf8","text":"the line is not UTF-8"},"ok":false}
(a line of 20000 bytes)
< {"error":{"code":"line_too_long","max_bytes":16384,"text":"a line may have at most 16384 bytes"},"ok":false}
> {"do":"ping"}
< {"now_ms":3600000,"ok":true}
```

Lists in a message are limited to 16 `formats`, 64 `players` and 16 `ranks`.

A client over the limit of connections gets one line and is disconnected:

```session {"max_connections":1}
> {"do":"hello","protocol":1,"token":"change-me-0123456789"}
< {"now_ms":3600000,"ok":true,"protocol":1,"run":"r1-0123456789abcdef","server":"0.2.0"}
(another client connects)
< {"error":{"code":"too_many_connections","text":"the server has as many connections as it allows"},"ok":false}
```

## All codes

| Code | Meaning | More fields in `error` |
| --- | --- | --- |
| **The connection** | | |
| `bad_json` | The line is not JSON | |
| `bad_message` | A field is missing, unknown, wrong or given twice. The text names it | |
| `bad_token` | The token is wrong. The server hangs up | |
| `hello_again` | `hello` was said already | |
| `hello_expected` | The first message was not `hello`. The server hangs up | |
| `hello_timeout` | `hello` did not come in time. The server hangs up | |
| `idle_timeout` | Nothing came from the client for the time that the settings allow. The server hangs up | |
| `internal` | A fault of the server. Please report it | |
| `line_too_long` | The line has more bytes than the settings allow. The rest of it is skipped | `max_bytes` |
| `not_utf8` | The line is not UTF-8 | |
| `storage_failed` | The result could not be saved. The server stops. Report it again to the next run | |
| `too_many_connections` | The server hangs up | |
| `unknown_request` | There is no such request | |
| `unsupported_protocol` | The server hangs up | `supported` |
| **The queue** | | |
| `already_queued` | The player is in the queue | `player` |
| `blocked` | Players may not queue yet | `players` with `until_ms` |
| `different_rating_lists` | The formats do not share a rating list | |
| `duplicate_group` | A group with this name is in the queue or in a match | `group` |
| `duplicate_player` | A player is in the group twice | `player` |
| `group_too_large` | The group fits no side of the formats | |
| `in_match` | The player is in a match | `player`, `match` |
| `invalid_id` | A name is empty, too long or has a control character | |
| `no_format` | The join names no format | |
| `no_mmr` | The format has no MMR | |
| `no_players` | The group is empty | |
| `not_queued` | The player is not in the queue | `player` |
| `queue_full` | The queue and the matches have 1,024 groups together | |
| `unknown_format` | There is no such format | `format` |
| **Matches** | | |
| `match_lost` | The match is not from this run, and the data folder has no result of it | |
| `match_not_ended` | The place cannot be clear while the match is running | |
| `match_too_old` | The match is no longer remembered. It may have been counted | |
| `not_in_match` | The player is not in this match | `player` |
| `other_run` | The match is not from this run | |
| `result_conflict` | Another result was counted | `recorded` |
| `unknown_match` | There was no such match in this run | |
| `wrong_number_of_sides` | `ranks` needs one number for each side | `expected` |
| `wrong_state` | Not possible in the `state` the match is in | `state` |
| **Events** | | |
| `already_subscribed` | This connection has subscribed | |
| `events_gone` | The events are no longer kept | `oldest`, `next_event` |
| `events_not_yet` | There is no such event yet | `oldest`, `next_event` |
| `events_other_run` | The events are from another run | `oldest`, `next_event` |

## When the server hangs up

- After a refused `hello`.
- When it stops. It first answers the requests that clients have sent already, for up to three seconds. A request without an answer may or may not have been done; report such results to the next run.
- When nothing came from the client for five minutes, unless the settings say otherwise. `ping` keeps the connection.
- When a client does not read. Each connection has an outbox of limited size, 1 MiB unless the settings say otherwise. When it is full, or when nothing could be sent for 10 seconds, the client is disconnected without a message.

The connection can end in the middle of a line. A last line without its line feed is not a message: ignore it, and treat the connection as lost.

A lost connection never changes anything about players or matches. A client that closes only its sending side still gets the answers to what it has sent.
