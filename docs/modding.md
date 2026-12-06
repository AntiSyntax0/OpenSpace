# Modding OpenSpace content

Every gameplay number in OpenSpace lives in four plain-text
[RON](https://github.com/ron-rs/ron) files in [`content/`](../content):

| File | Contents |
|---|---|
| `buildings.ron` | Every building: kind, footprint, level-1 stats, growth curves, limits |
| `units.ron` | Every unit: domain, class, targeting, level-1 stats, growth |
| `outposts.ron` | NPC outpost tiers: buildings, loot, XP, respawn time |
| `balance.ron` | Global knobs: starting resources, loot %, shields, XP curve, costs |

The defaults are compiled into the client and server. A server admin can
override any of them:

1. Create a folder, e.g. `/var/lib/openspace/content/`.
2. Copy the files you want to change into it. Missing files fall back to the built-in defaults.
3. Set `content_dir = "/var/lib/openspace/content"` in `server.toml` and restart.

Clients compare a content fingerprint when they connect. If it differs from
their built-in content, they download the server's content automatically, so
battles still simulate identically on both sides.

## Level curves

You describe level 1 in `base:`. Every later level multiplies the previous one
by integer percentages in `growth:` (100 = unchanged):

```ron
(
    id: "railgun",
    name: "Railgun Turret",
    kind: Defense,
    size: 2,              // footprint in tiles (square)
    max_level: 10,
    core_required: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],  // Core level needed per building level
    max_count: [2, 3, 4, 5, 6, 7, 8, 8, 9, 10],      // how many you may own at each Core level
    base: (cost: (ferrite: 300, helium3: 100), build_secs: 60, hp: 800, xp: 8,
           weapon: (damage: 45, cooldown_ticks: 10, range: 9000, hits: Ground)),
    growth: (cost_pct: 165, time_pct: 170, hp_pct: 125, damage_pct: 122),
)
```

- Distances (`range`, `splash`, `shield_radius`) are in **milli-tiles** (1000 = 1 tile).
- Battle time runs at 10 ticks per second, so `cooldown_ticks: 10` fires once per second.
- Unit `speed` is milli-tiles per tick.
- Timers are in seconds at `time_scale_pct = 100`. The server's time scale divides them.

Building kinds: `Core`, `Extractor(Ferrite|Helium3|Plasma)`, `Storage(...)`,
`Factory(Ground|Air)`, `Lab`, `Defense`, `Wall`, `ShieldPylon`, `Comms`, `DroneBay`.
There must be exactly one `Core`.

Unit `target_pref`: `Any`, `Defenses`, `Resources`, `Core`. Weapon `hits`:
`Ground`, `Air`, `Both`.

## Rules for modders

- Keep `id`s stable. Saved bases reference buildings and units by id.
- All values are integers. The simulation is deterministic and integer-only.
- Test your changes with `cargo test -p openspace-data`, which validates the
  built-in files. For a server override, the server refuses to start and prints
  the parse error if a file is invalid.
