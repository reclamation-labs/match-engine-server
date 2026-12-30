"""Measure delays, memory and processor time of a server.

    python tools/measure.py PATH-TO-THE-PROGRAM [--quick]

Standard library only. The program should be a release build. --quick only
shows that this tool works. Everything is invented: names, ratings and results.
The figures belong to the computer they were made on.
"""

import json
import os
import platform
import random
import secrets
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import zlib

QUICK = "--quick" in sys.argv
PLACE = {"server": "zone", "arena": "1", "slot": "1"}


class Server:
    def __init__(self, program, folder, **changes):
        token = secrets.token_hex(16)
        settings = {
            "address": "127.0.0.1:0",
            "token": {"env": "MATCH_ENGINE_TOKEN"},
            "data_folder": "data",
            "formats": [{"name": "duel", "sides": 2, "players": 1, "rating": "elo"}],
            "places": [PLACE],
            **changes,
        }
        path = os.path.join(folder, "settings.json")
        with open(path, "w", encoding="utf-8") as file:
            json.dump(settings, file)
        begin = time.perf_counter()
        self.process = subprocess.Popen(
            [program, "--config", path],
            env={**os.environ, "MATCH_ENGINE_TOKEN": token},
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        words = self.process.stdout.readline().split()
        self.start_ms = (time.perf_counter() - begin) * 1000
        host, port = words[2].rsplit(":", 1)
        self.address, self.token = (host, int(port)), token

    def client(self):
        return Client(self.address, self.token)

    def usage(self):
        """Memory in MiB and processor time in seconds."""
        pid = self.process.pid
        if os.name == "nt":
            ask = f"$p = Get-Process -Id {pid}; $p.WorkingSet64; $p.TotalProcessorTime.Ticks"
            text = subprocess.check_output(["powershell", "-NoProfile", "-Command", ask], text=True)
            memory, ticks = text.split()
            return int(memory) / 2**20, int(ticks) / 1e7
        with open(f"/proc/{pid}/statm", encoding="ascii") as file:
            memory = int(file.read().split()[1]) * os.sysconf("SC_PAGE_SIZE")
        with open(f"/proc/{pid}/stat", encoding="ascii") as file:
            fields = file.read().rsplit(")", 1)[1].split()
        seconds = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
        return memory / 2**20, seconds

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()
        self.process.stdout.close()


class Client:
    def __init__(self, address, token):
        self.socket = socket.create_connection(address)
        self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.lines = self.socket.makefile("r", encoding="utf-8")
        self.ask({"do": "hello", "protocol": 1, "token": token})

    def ask(self, message):
        self.socket.sendall((json.dumps(message) + "\n").encode())
        return json.loads(self.lines.readline())

    def timed(self, message):
        begin = time.perf_counter()
        answer = self.ask(message)
        assert answer["ok"], answer
        return (time.perf_counter() - begin) * 1000

    def formed(self):
        """The match that waits for answers, once there is one."""
        while True:
            matches = self.ask({"do": "matches"})["matches"]
            if matches:
                return matches[0]


def show(what, times):
    times.sort()
    print(
        f"{what}: median {statistics.median(times):.2f} ms, "
        f"99 of 100 below {times[int(len(times) * 0.99)]:.2f} ms, longest {times[-1]:.2f} ms "
        f"({len(times)} times)",
        flush=True,
    )


def duel(client, ranks):
    """Play a duel. Returns how long the answers to the result and to the next
    message took."""
    for player in ("a", "b"):
        client.ask({"do": "join", "player": player, "formats": ["duel"]})
    name = client.formed()["match"]
    for player in ("a", "b"):
        client.ask({"do": "answer", "match": name, "player": player, "answer": "accept"})
    client.ask({"do": "start", "match": name})
    result = client.timed({"do": "result", "match": name, "ranks": ranks})
    ping = client.timed({"do": "ping"})
    client.ask({"do": "clear", "match": name})
    return result, ping


def small_things(program):
    with tempfile.TemporaryDirectory() as folder, Server(program, folder) as server:
        clients = [server.client() for _ in range(10)]
        memory, before = server.usage()
        seconds = 1 if QUICK else 30
        time.sleep(seconds)
        after = server.usage()[1]
        print(
            f"idle for {seconds} s with 10 clients: "
            f"{(after - before) * 1000:.0f} ms of processor time"
        )
        print(f"memory at the start: {memory:.1f} MiB")
        show("answer to ping", [clients[0].timed({"do": "ping"}) for _ in range(50 if QUICK else 5000)])
        results = [duel(clients[0], [1 + n % 2, 2 - n % 2])[0] for n in range(5 if QUICK else 500)]
        show("answer to result, saved on the disk", results)


def long_queue(program, limit):
    """1,000 players wait for 16 formats, and one match after the other forms."""
    formats = [
        {"name": f"4v4-{n}", "sides": 2, "players": 4, "rating_list": "all"} for n in range(16)
    ]
    names = [f["name"] for f in formats]
    numbers = random.Random(1)
    with (
        tempfile.TemporaryDirectory() as folder,
        Server(program, folder, formats=formats, search_limit=limit) as server,
    ):
        client = server.client()
        rating = lambda: numbers.randint(800, 2200)
        for n in range(100 if QUICK else 1000):
            client.ask({"do": "join", "player": f"p{n}", "rating": rating(), "formats": names})
        client.formed()
        times, done = [], threading.Event()

        def ping():
            other = server.client()
            while not done.is_set():
                times.append(other.timed({"do": "ping"}))
                time.sleep(0.001)

        thread = threading.Thread(target=ping)
        thread.start()
        steps = []
        for _ in range(5 if QUICK else 50):
            name = client.formed()["match"]
            # This gives the place back, and the next search begins.
            begin = time.perf_counter()
            client.ask({"do": "cancel", "match": name})
            client.formed()
            steps.append((time.perf_counter() - begin) * 1000)
        done.set()
        thread.join()
        show(f"search limit {limit}, one search", steps)
        show(f"search limit {limit}, answer to ping meanwhile", times)
        print(f"memory with this queue: {server.usage()[0]:.1f} MiB")


def many_ratings(program):
    """100,000 players in the list, and a snapshot after every result."""
    ratings = {f"player-{n:06}": 1500 + n % 700 for n in range(1_000 if QUICK else 100_000)}
    body = {"snapshot": 1, "after": 1, "folder": "made-up", "runs": 1, "forgotten_run": 0, "results": []}
    lines = {
        "snapshot-000000000001.json": {**body, "ratings": {"duel": ratings}},
        "journal-000000000001.jsonl": {"journal": 1, "after": 1, "folder": "made-up"},
    }
    with tempfile.TemporaryDirectory() as folder:
        os.mkdir(os.path.join(folder, "data"))
        for name, value in lines.items():
            text = json.dumps(value).encode()
            with open(os.path.join(folder, "data", name), "wb") as file:
                file.write(b"%08x %s\n" % (zlib.crc32(text), text))
        with Server(program, folder, limits={"compact_after": 1}) as server:
            print(f"start with 100,000 ratings: {server.start_ms:.0f} ms")
            client = server.client()
            print(f"memory with 100,000 ratings: {server.usage()[0]:.1f} MiB")
            top = {"do": "top", "format": "duel", "count": 100}
            show("answer to top of 100,000", [client.timed(top) for _ in range(200)])
            # The snapshot is written after the answer to the result.
            waits = [duel(client, [1, 1])[1] for _ in range(20)]
            show("answer to ping while 100,000 ratings are compacted", waits)


def main():
    program = os.path.abspath(sys.argv[1])
    print(f"{platform.platform()}, {platform.processor()}, {os.cpu_count()} threads")
    small_things(program)
    for limit in (200_000, 20_000):
        long_queue(program, limit)
    many_ratings(program)


if __name__ == "__main__":
    main()
