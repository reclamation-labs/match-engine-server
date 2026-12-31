# Security

## Supported scope

Version 0.2.0 is a developer preview. No stable supported version or security response SLA is established.

What the server does:

- It listens on 127.0.0.1 unless the settings allow another address.
- Every connection must show the token first. The token comes from the environment or a file, is compared in constant time and is not written to logs or errors.
- Lines, lists in messages, connections, silent connections, outboxes and waiting requests have limits. Connections take turns, so that one busy client does not hold up the others.

What it does not do:

- **The connection is not encrypted.** Whoever can read along gets the token. Use a tunnel, such as SSH port forwarding or a VPN, for anything that leaves the computer.
- All clients with the token are trusted equally. Each of them can report any result, pardon any player and make the ratings what it wants.
- It does not slow down or lock out somebody who guesses tokens. Use a long random one.
- Whoever can reach the port can take all connections without knowing the token, each for the time allowed for `hello`, and again and again. On 127.0.0.1 that is every program on the same computer. With `allow_remote` it is everybody who can reach the address, so let a firewall or a VPN decide who that is.
- The checksums in the data folder find accidents, not forgery. Protect the folder with the rights of the system.
- It cannot know whether a reported result is true.

## Reporting a vulnerability

Do not disclose exploit details, secrets or private player data in public issues. Use the repository's private vulnerability reporting feature (Security tab, "Report a vulnerability"). If it is unavailable, write to support@subspacereclamation.com and ask for a private channel, without the details of the vulnerability.

Provide the affected version or revision, a minimal synthetic reproduction, expected and observed behavior, and potential impact. Never include real credentials or personal information. Coordinate disclosure with maintainers before releasing exploit details.
