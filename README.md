# OpenSpace

**An open-source, self-hostable space base-building strategy MMO, written in Rust.**

Build an outpost on a frontier world, extract Ferrite, Helium-3 and Plasma,
raise turrets and walls, train ground forces and aircraft, then raid NPC
outposts and rival commanders across the sectors of the galaxy. Band together
in alliances, station reinforcements in your allies' bases, and climb the
leaderboards.

OpenSpace is a love letter to the browser-era space strategy games of the early
2010s. It is an original game: all names, units, art and content are its own.

- **Native client** (Bevy, 2D isometric) for macOS (Apple Silicon), Windows (x86-64) and Linux (x86-64)
- **Self-hostable server**: a single binary with SQLite by default, Postgres optional, plus a Docker image
- **Play solo offline**: the client can launch an embedded local server
- **NPCs fill the world**: when a server has few humans, NPC commanders (clearly tagged) grow bases, raid and form alliances, and step aside as real players arrive
- **Fair combat**: real-time unit drops on a deterministic simulation that the server replays to verify every battle
- **No pay-to-win**: Aether Shards (the premium currency) are only ever *earned*
- **Moddable**: every number lives in plain-text RON files under [`content/`](content/)

## Status

Early development (v0.1). Expect breaking changes.

## Quick start

Download a release for your platform from the
[Releases page](https://github.com/AntiSyntax0/OpenSpace/releases), then:

- **Play solo**: launch OpenSpace and choose *Play Solo*.
- **Join a server**: enter the server address (default port `7878`).
- **Host a server**: see [docs/self-hosting.md](docs/self-hosting.md).

## Building from source

```sh
# Linux needs: libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev pkg-config
cargo run -p openspace-server            # server on 0.0.0.0:7878
cargo run -p openspace-client --release  # game client
cargo test                               # core + server tests
```

## Repository layout

| Path | What |
|---|---|
| `crates/openspace-data` | Content schema (buildings, units, outposts, balance) |
| `crates/openspace-sim` | Deterministic battle + economy simulation |
| `crates/openspace-proto` | Client/server protocol (WebSocket + postcard) |
| `crates/openspace-server` | Game server (axum, sqlx) |
| `crates/openspace-npc` | NPC outposts, NPC commanders, world director |
| `crates/openspace-client` | Bevy game client |
| `content/` | Default game content (RON) |
| `xtask/` | Asset generation and packaging helpers |

## License

OpenSpace is licensed under the [GNU AGPL-3.0-or-later](LICENSE). If you run a
modified server for others, you must offer them its source code.
