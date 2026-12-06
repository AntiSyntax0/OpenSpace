# Self-hosting an OpenSpace server

The server is a single binary, `openspace-server`. It stores everything in
SQLite by default (one file, no setup). For large communities you can point it
at PostgreSQL instead. Clients connect over WebSocket on port **7878**.

## Option 1: Docker (recommended)

```sh
docker run -d --name openspace -p 7878:7878 -v openspace-data:/data \
  ghcr.io/antisyntax0/openspace-server:latest
```

On first start the container writes a default config to `/data/server.toml`.
Edit it, then `docker restart openspace`. You can also use
[`docker/docker-compose.yml`](../docker/docker-compose.yml).

## Option 2: Linux package (Debian/Ubuntu/Fedora/openSUSE)

Install `openspace-server_<version>_amd64.deb` or `openspace-server-<version>.x86_64.rpm`
from the Releases page. The package ships a hardened systemd unit:

```sh
sudo systemctl enable --now openspace-server
sudo nano /var/lib/openspace/server.toml   # created on first start
sudo systemctl restart openspace-server
journalctl -u openspace-server -f
```

## Option 3: Static binary (any Linux, x86-64 or ARM64), macOS, Windows

Download `openspace-server-<version>-linux-<arch>-static.tar.gz`, or use the
`openspace-server` binary bundled with the desktop downloads, then:

```sh
./openspace-server init-config server.toml   # write a commented default config
./openspace-server --config server.toml
```

## Configuration (`server.toml`)

| Key | Default | Meaning |
|---|---|---|
| `name` / `motd` | | Shown in the client's server browser and login screen |
| `bind` | `0.0.0.0:7878` | Listen address |
| `database_url` | `sqlite://openspace.db?mode=rwc` | SQLite file, or `postgres://user:pass@host/db` |
| `content_dir` | (built-in) | Folder with modded content files (see [modding.md](modding.md)) |
| `time_scale_pct` | `100` | Game speed. 100 = original slow pace, 1000 = 10x faster timers |
| `open_registration` | `true` | Allow anyone to create an account |
| `max_connections_per_ip` | `16` | 0 = unlimited (loopback is always exempt) |
| `initial_sectors` | `4` | Sectors created at first start (more are added automatically when full) |
| `[npc] enabled` | `true` | NPC outposts and NPC commanders |
| `[npc] target_density` | `24` | Bases per sector the director aims for. NPC commanders fill the gap and retire as humans join |
| `[npc] commander_aggression_pct` | `50` | How often NPC commanders raid |
| `[npc] outposts_per_sector` | `12` | PvE outposts kept in each sector |
| `[shards] daily_login`, `level_up`, `outpost_multiplier` | `10`, `5`, `1` | Aether Shard rewards (shards are always earned, never sold) |

Run `openspace-server init-config` to see every option, including the ones
added for NPCs and world events, with comments.

## Admin commands

Run these on the server machine, with the same `--config`:

```sh
openspace-server --config server.toml admin list-players
openspace-server --config server.toml admin grant-shards <player> <amount>
openspace-server --config server.toml admin ban <player>
```

## PostgreSQL

Release binaries include PostgreSQL support. Create a database, then set:

```toml
database_url = "postgres://openspace:secret@localhost/openspace"
```

The schema is created automatically on startup.

## Networking & security

- Open TCP port 7878 (or whatever you `bind`) in your firewall.
- The protocol is plain WebSocket. To encrypt traffic, put the server behind a
  TLS reverse proxy (Caddy, nginx) that forwards `/ws` with WebSocket upgrade.
- Back up the SQLite file (`openspace.db`) or your Postgres database regularly.

## License obligations

OpenSpace is AGPL-3.0. If you modify the server and let others play on it, you
must offer them the source code of your modified version, for example with a
link in your `motd`.
