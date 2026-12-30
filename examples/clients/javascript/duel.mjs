// One duel between two invented players, from joining to the new ratings.
//
//     node duel.mjs [ADDRESS]
//
// The token comes from MATCH_ENGINE_TOKEN. Nothing to install, Node 18+.

import { connect } from "node:net";
import { createInterface } from "node:readline";

const address = process.argv[2] ?? "127.0.0.1:7411";
const colon = address.lastIndexOf(":");
const socket = connect(Number(address.slice(colon + 1)), address.slice(0, colon));
const waiting = []; // One entry for each request without an answer.
let nextId = 1;

// Send a request. The promise ends with its answer.
function ask(message) {
  const id = nextId++;
  socket.write(JSON.stringify({ ...message, id }) + "\n");
  return new Promise((resolve, reject) => waiting.push({ id, resolve, reject }));
}

// Matches of other players are the business of other clients.
const isOurs = (event) => (event.sides ?? []).flat().some((p) => p.player === "node-a");

async function onEvent(event) {
  if (!isOurs(event)) return;
  const match = event.match;
  if (event.event === "match_formed") {
    console.log("match in arena", event.place.arena);
    for (const { player } of event.sides.flat()) {
      await ask({ do: "answer", match, player, answer: "accept" });
    }
  } else if (event.event === "match_ready") {
    await ask({ do: "start", match });
  } else if (event.event === "match_started") {
    // Here your zone plays the game. The first side wins this one.
    const result = await ask({ do: "result", match, ranks: [1, 2] });
    for (const { player, before, after } of result.ratings.flat()) {
      console.log(player, before, "->", after);
    }
    await ask({ do: "clear", match });
    socket.end();
  } else if (event.event === "match_ended" && event.reason !== "settled") {
    throw new Error(`the match ended without a game: ${event.reason}`);
  }
}

function onLine(line) {
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    // The connection can end in the middle of a line, which is then no message.
    return fail(new Error("the server hung up"));
  }
  if ("event" in message) return onEvent(message).catch(fail);
  // Answers come in the order of the requests.
  const { resolve, reject } = waiting.shift();
  if (message.ok) resolve(message);
  else reject(new Error(`${message.error.code}: ${message.error.text}`));
}

function fail(error) {
  console.error(error.message);
  process.exit(1);
}

async function main() {
  const hello = await ask({ do: "hello", protocol: 1, token: process.env.MATCH_ENGINE_TOKEN });
  console.log("connected to run", hello.run);
  await ask({ do: "subscribe" });
  // A client that says nothing for five minutes is disconnected.
  setInterval(() => ask({ do: "ping" }).catch(fail), 60_000).unref();
  for (const player of ["node-a", "node-b"]) {
    const joined = await ask({ do: "join", player, formats: ["duel"] });
    console.log(player, "joins with rating", joined.players[0].rating);
  }
}

socket.setEncoding("utf8");
socket.on("error", fail);
createInterface({ input: socket }).on("line", onLine);
main().catch(fail);
