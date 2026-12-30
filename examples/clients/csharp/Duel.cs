// One duel between two invented players, from joining to the new ratings.
//
//     dotnet run Duel.cs [ADDRESS]
//
// The token comes from MATCH_ENGINE_TOKEN. No packages. Running a single file
// needs .NET 10; with an older version, put it into a console project.

using System.Net.Sockets;
using System.Text;
using System.Text.Json.Nodes;

var address = args.Length > 0 ? args[0] : "127.0.0.1:7411";
var colon = address.LastIndexOf(':');
using var connection = new TcpClient(address[..colon], int.Parse(address[(colon + 1)..]));
using var stream = connection.GetStream();
using var reader = new StreamReader(stream, new UTF8Encoding(false));
var events = new Queue<JsonNode>();

void Send(JsonObject message)
{
    lock (stream) stream.Write(Encoding.UTF8.GetBytes(message.ToJsonString() + "\n"));
}

JsonNode Read()
{
    while (true)
    {
        var line = reader.ReadLine() ?? throw new IOException("the server hung up");
        JsonNode message;
        try { message = JsonNode.Parse(line)!; }
        // The connection can end in the middle of a line, which is then no message.
        catch (System.Text.Json.JsonException) { throw new IOException("the server hung up"); }
        if (message["id"] == null) return message; // Not the answer to a ping below.
    }
}

// Send a request and wait for its answer. Keep events that come before it.
JsonNode Ask(JsonObject message)
{
    Send(message);
    var answer = Read();
    for (; answer["event"] != null; answer = Read()) events.Enqueue(answer);
    if (!(bool)answer["ok"]!)
        throw new InvalidOperationException($"{message["do"]} was refused: {answer["error"]!["text"]}");
    return answer;
}

IEnumerable<JsonNode> Flat(JsonNode? sides) =>
    (sides?.AsArray() ?? []).SelectMany(side => side!.AsArray()).Select(entry => entry!);

var hello = Ask(new()
{
    ["do"] = "hello",
    ["protocol"] = 1,
    ["token"] = Environment.GetEnvironmentVariable("MATCH_ENGINE_TOKEN"),
});
Console.WriteLine($"connected to run {hello["run"]}");
Ask(new() { ["do"] = "subscribe" });
// A client that says nothing for five minutes is disconnected.
var minute = TimeSpan.FromMinutes(1);
using var stay = new Timer(_ => Send(new() { ["do"] = "ping", ["id"] = "stay" }), null, minute, minute);
foreach (var player in new[] { "csharp-a", "csharp-b" })
{
    var joined = Ask(new() { ["do"] = "join", ["player"] = player, ["formats"] = new JsonArray("duel") });
    Console.WriteLine($"{player} joins with rating {joined["players"]![0]!["rating"]}");
}

while (true)
{
    var next = events.Count > 0 ? events.Dequeue() : Read();
    var players = Flat(next["sides"]).Select(entry => (string)entry["player"]!).ToList();
    // Other matches are the business of other clients.
    if (!players.Contains("csharp-a")) continue;
    var match = (string)next["match"]!;
    switch ((string)next["event"]!)
    {
        case "match_formed":
            Console.WriteLine($"match in arena {next["place"]!["arena"]}");
            foreach (var player in players)
                Ask(new() { ["do"] = "answer", ["match"] = match, ["player"] = player, ["answer"] = "accept" });
            break;
        case "match_ready":
            Ask(new() { ["do"] = "start", ["match"] = match });
            break;
        case "match_started":
            // Here your zone plays the game. The first side wins this one.
            var result = Ask(new() { ["do"] = "result", ["match"] = match, ["ranks"] = new JsonArray(1, 2) });
            foreach (var change in Flat(result["ratings"]))
                Console.WriteLine($"{change["player"]} {change["before"]} -> {change["after"]}");
            Ask(new() { ["do"] = "clear", ["match"] = match });
            return;
        case "match_ended":
            Console.WriteLine($"the match ended without a game: {next["reason"]}");
            Environment.ExitCode = 1;
            return;
    }
}
