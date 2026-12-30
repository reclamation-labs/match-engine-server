"""One duel between two invented players, from joining to the new ratings.

    python duel.py [ADDRESS]

The token comes from MATCH_ENGINE_TOKEN. Standard library only, Python 3.9+.
"""

import json
import os
import socket
import sys
import threading

host, port = (sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1:7411").rsplit(":", 1)
connection = socket.create_connection((host, int(port)))
lines = connection.makefile("r", encoding="utf-8")
events = []
sending = threading.Lock()
over = threading.Event()


def send(message):
    with sending:
        connection.sendall((json.dumps(message) + "\n").encode())


def stay():
    """A client that says nothing for five minutes is disconnected."""
    while not over.wait(60):
        send({"do": "ping", "id": "stay"})


def read():
    # The connection can end in the middle of a line, which is then no message.
    while (line := lines.readline()).endswith("\n"):
        message = json.loads(line)
        if message.get("id") != "stay":
            return message
    sys.exit("the server hung up")


def ask(**message):
    """Send a request and wait for its answer. Keep events that come before it."""
    send(message)
    while "event" in (answer := read()):
        events.append(answer)
    if not answer["ok"]:
        sys.exit(f"{message['do']} was refused: {answer['error']['text']}")
    return answer


def next_event():
    return events.pop(0) if events else read()


def main():
    hello = ask(do="hello", protocol=1, token=os.environ["MATCH_ENGINE_TOKEN"])
    print("connected to run", hello["run"])
    ask(do="subscribe")
    threading.Thread(target=stay, daemon=True).start()
    for player in ("python-a", "python-b"):
        joined = ask(do="join", player=player, formats=["duel"])
        print(player, "joins with rating", joined["players"][0]["rating"])

    while True:
        event = next_event()
        players = [p["player"] for side in event.get("sides", []) for p in side]
        # Other matches are the business of other clients.
        if "python-a" not in players:
            continue
        name = event["match"]
        if event["event"] == "match_formed":
            print("match in arena", event["place"]["arena"])
            for player in players:
                ask(do="answer", match=name, player=player, answer="accept")
        elif event["event"] == "match_ready":
            ask(do="start", match=name)
        elif event["event"] == "match_started":
            # Here your zone plays the game. The first side wins this one.
            result = ask(do="result", match=name, ranks=[1, 2])
            for change in (c for side in result["ratings"] for c in side):
                print(change["player"], change["before"], "->", change["after"])
            ask(do="clear", match=name)
            return
        elif event["event"] == "match_ended":
            sys.exit(f"the match ended without a game: {event['reason']}")


try:
    main()
finally:
    over.set()
