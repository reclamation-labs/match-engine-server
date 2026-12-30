"""A whole evening of 4v4 with 40 invented players, in a few seconds.

    python evening.py [ADDRESS] [MATCHES]

It shows what a zone has to do: answer events, report results until they are
acknowledged, and go on after a lost connection or a new start of the server.
Stop and start the server while it runs to see that. The token comes from
MATCH_ENGINE_TOKEN. Standard library only, Python 3.9+.

Every invented player has a hidden skill, and the stronger side wins more
often. At the end the ratings can be compared with the skills.
"""

import json
import os
import random
import socket
import sys
import threading
import time

ADDRESS = sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1:7411"
MATCHES = int(sys.argv[2]) if len(sys.argv) > 2 else 100
chance = random.Random(44)
skills = {f"pilot-{n:02}": chance.gauss(1500, 200) for n in range(40)}


class Refused(Exception):
    def __init__(self, error):
        super().__init__(error["text"])
        self.code = error["code"]


class Zone:
    def __init__(self):
        self.run = None
        self.next_event = None
        self.events = []
        self.results = {}  # Results that are not acknowledged yet.
        self.finished = set()  # Matches whose result is acknowledged.
        self.counted = 0
        self.lost = 0
        self.socket = None
        self.sending = threading.Lock()
        threading.Thread(target=self.stay, daemon=True).start()

    def connect(self):
        """Connect, and find out what happened meanwhile."""
        host, port = ADDRESS.rsplit(":", 1)
        for _ in range(100):
            try:
                self.socket = socket.create_connection((host, int(port)))
                break
            except OSError:
                time.sleep(0.2)
        else:
            sys.exit(f"nobody listens on {ADDRESS}")
        self.lines = self.socket.makefile("r", encoding="utf-8")
        self.events = []
        token = os.environ["MATCH_ENGINE_TOKEN"]
        run = self.ask(do="hello", protocol=1, token=token)["run"]
        if run == self.run:
            # The same run: go on with the first event that was not handled.
            try:
                self.ask(do="subscribe", run=run, **{"from": self.next_event})
            except Refused:
                # Too many events were missed. Give up what is going on.
                self.next_event = self.ask(do="subscribe")["next_event"]
                self.go_home()
        else:
            # A new run knows no queue and no matches.
            next_event = self.ask(do="subscribe")["next_event"]
            print("connected to run", run)
            self.run, self.next_event = run, next_event
        for match in list(self.results):
            self.report(match)
        # The connection may have been lost before these requests arrived.
        for match in self.ask(do="matches")["to_clear"]:
            if match["match"] in self.finished:
                self.ask(do="clear", match=match["match"])
        for player in skills:
            self.join(player)

    def send(self, message):
        with self.sending:
            self.socket.sendall((json.dumps(message) + "\n").encode())

    def stay(self):
        """A client that says nothing for five minutes is disconnected."""
        while True:
            time.sleep(60)
            try:
                self.send({"do": "ping", "id": "stay"})
            except (AttributeError, OSError):
                pass  # Not connected. The main thread notices it too.

    def read(self):
        while True:
            line = self.lines.readline()
            if not line.endswith("\n"):
                raise ConnectionError("the server hung up")
            message = json.loads(line)
            if message.get("id") != "stay":
                return message

    def ask(self, **message):
        self.send(message)
        while "event" in (answer := self.read()):
            self.events.append(answer)
        if not answer["ok"]:
            raise Refused(answer["error"])
        return answer

    def join(self, player):
        try:
            self.ask(do="join", player=player, formats=["4v4"])
        except Refused as refused:
            # A penalty is over sometime; this evening does not wait for it.
            if refused.code == "blocked":
                self.ask(do="pardon", player=player)
                self.ask(do="join", player=player, formats=["4v4"])
            elif refused.code not in ("already_queued", "in_match"):
                raise

    def report(self, match):
        """Report a result. It stays in the list until there is an answer."""
        try:
            self.ask(do="result", match=match, ranks=self.results[match])
            self.counted += 1
        except Refused as refused:
            if refused.code != "match_lost":
                raise
            self.lost += 1
        self.finished.add(match)
        del self.results[match]
        if match.startswith(self.run):
            self.ask(do="clear", match=match)

    def go_home(self):
        """Leave nothing behind: no player and no taken place."""
        while True:
            groups = self.ask(do="queue")["groups"]
            state = self.ask(do="matches")
            for match in state["to_clear"]:
                self.ask(do="clear", match=match["match"])
            if not groups and not state["matches"]:
                return
            try:
                for group in groups:
                    self.ask(do="leave", player=group["players"][0]["player"])
                for match in state["matches"]:
                    if match["state"] == "active":
                        self.ask(do="cancel", match=match["match"])
                    else:
                        # The others of this match go back to the queue.
                        player = match["sides"][0][0]["player"]
                        self.ask(
                            do="answer", match=match["match"], player=player, answer="disconnected"
                        )
            except Refused:
                pass  # A match began in between. Look again.

    def play(self, event):
        """The game itself. The better side wins more often."""
        first, second = (
            sum(skills[p["player"]] for p in side) / len(side) for side in event["sides"]
        )
        wins = chance.random() < 1 / (1 + 10 ** ((second - first) / 400))
        return [1, 2] if wins else [2, 1]

    def handle(self, event):
        what, match = event["event"], event.get("match")
        players = [p["player"] for side in event.get("sides", []) for p in side]
        if not all(player in skills for player in players):
            return
        if what == "match_formed":
            for player in players:
                # Now and then somebody does not want to play.
                answer = "decline" if chance.random() < 0.01 else "accept"
                self.ask(do="answer", match=match, player=player, answer=answer)
                if answer == "decline":
                    break
        elif what == "match_ready":
            self.ask(do="start", match=match)
        elif what == "match_started":
            # After a lost connection this event may come again. The game was
            # played all the same, so its result stays what it was.
            if match not in self.results and match not in self.finished:
                self.results[match] = self.play(event)
                if chance.random() < 0.05:
                    self.ask(do="left_early", match=match, player=chance.choice(players))
            if match in self.results:
                self.report(match)
        elif what == "match_ended":
            # A match that never started has given its place back by itself.
            if event["clear_needed"]:
                self.ask(do="clear", match=match)
            for player in players:
                self.join(player)


def main():
    zone = Zone()
    connected = False
    while True:
        try:
            if not connected:
                zone.connect()
                connected = True
            if zone.counted >= MATCHES:
                zone.go_home()
                best = zone.ask(do="top", format="4v4", count=10)["players"]
                break
            event = zone.events.pop(0) if zone.events else zone.read()
            try:
                zone.handle(event)
            except Refused as refused:
                # Something else happened first, for example the time ran out.
                print("refused:", refused)
            # Only now: an event that was not handled to its end comes again.
            zone.next_event = event["number"] + 1
        except OSError:
            print("the connection is lost, trying again")
            connected = False

    print(f"{zone.counted} matches counted, {zone.lost} lost with their run")
    print("player     rating  hidden skill")
    for entry in best:
        skill = skills.get(entry["player"])
        print(f"{entry['player']:10} {entry['rating']:6}  {round(skill) if skill else ''}")


main()
