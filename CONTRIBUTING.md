# Contributing

Reclamation Labs welcomes focused, reproducible improvements to Match Engine Server.

## Before proposing a change

Discuss changes of behavior against [the requirements](docs/requirements.md). Rules about matchmaking, penalties and ratings belong in the [Match Engine](https://github.com/reclamation-labs/match-engine) library, not here: the server translates, it does not reinterpret.

Propose one coherent change per pull request. Explain the problem, the affected requirement, the tests and any effect on clients that exist. A change of the messages needs a change of [docs/protocol.md](docs/protocol.md), whose examples are run by a test. A new dependency needs a reason why the standard library is not enough, and a permissive license.

Do not submit code, assets or data you lack permission to distribute. Disclose relevant third-party sources and applicable obligations. Use invented names in tests and examples.

## Contribution rights

By submitting a contribution for inclusion in Match Engine Server, you agree to license that contribution under the repository's MIT License, unless the maintainers expressly agree to different terms in writing. Submit only material you have the right to provide on those terms; disclose third-party material, applicable licenses and relevant provenance. Contributors retain their copyright unless a separate valid agreement provides otherwise. The project does not obtain an automatic right to relicense another contributor's work on proprietary terms merely by accepting an MIT contribution. Do not include confidential material in an issue or pull request.

## Local validation

Use Rust 1.100.0 with rustfmt and Clippy installed.

    cargo +1.100.0 fmt --all -- --check
    cargo +1.100.0 clippy --locked --all-targets -- -D warnings
    cargo +1.100.0 test --locked
    cargo +1.100.0 test --locked --release

With Python, Node and .NET 10 installed, also run the example clients:

    cargo +1.100.0 test --locked --test example_clients -- --ignored

Tests must not depend on luck. Do not prove anything by waiting a fixed time: wait for a message, or use the manual clock. Tests listen on 127.0.0.1 with port 0 only.

Use concise, descriptive commit messages. Report security issues through the private channel described in SECURITY.md, not a public pull request. Never include credentials, private records, machine-specific paths or production logs.
