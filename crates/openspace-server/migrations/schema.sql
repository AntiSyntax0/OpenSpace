-- OpenSpace schema. `{PK}` is replaced per backend (AUTOINCREMENT / BIGSERIAL).
-- All integers are BIGINT, booleans are 0/1, complex state is JSON TEXT (no semicolons in comments).
CREATE TABLE IF NOT EXISTS sectors (
  id {PK},
  name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS players (
  id {PK},
  name TEXT NOT NULL,
  name_key TEXT NOT NULL UNIQUE,
  pass_hash TEXT NOT NULL,
  is_npc BIGINT NOT NULL DEFAULT 0,
  banned BIGINT NOT NULL DEFAULT 0,
  level BIGINT NOT NULL DEFAULT 1,
  xp BIGINT NOT NULL DEFAULT 0,
  shards BIGINT NOT NULL DEFAULT 0,
  ferrite BIGINT NOT NULL DEFAULT 0,
  helium3 BIGINT NOT NULL DEFAULT 0,
  plasma BIGINT NOT NULL DEFAULT 0,
  last_settled BIGINT NOT NULL DEFAULT 0,
  next_due BIGINT NOT NULL DEFAULT 0,
  shield_until BIGINT NOT NULL DEFAULT 0,
  queue TEXT NOT NULL DEFAULT '[]',
  army TEXT NOT NULL DEFAULT '[]',
  unit_levels TEXT NOT NULL DEFAULT '{}',
  garrison TEXT NOT NULL DEFAULT '[]',
  alliance_id BIGINT NOT NULL DEFAULT 0,
  alliance_rank BIGINT NOT NULL DEFAULT 0,
  alliance_joined BIGINT NOT NULL DEFAULT 0,
  last_daily BIGINT NOT NULL DEFAULT 0,
  battles_unseen BIGINT NOT NULL DEFAULT 0,
  created_at BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS bases (
  id {PK},
  sector_id BIGINT NOT NULL,
  slot BIGINT NOT NULL,
  kind BIGINT NOT NULL,
  tier BIGINT NOT NULL DEFAULT 0,
  owner_id BIGINT NOT NULL DEFAULT 0,
  name TEXT NOT NULL DEFAULT '',
  level BIGINT NOT NULL DEFAULT 1,
  layout TEXT NOT NULL DEFAULT '{"buildings":[]}',
  seed BIGINT NOT NULL DEFAULT 0,
  shield_until BIGINT NOT NULL DEFAULT 0,
  locked_until BIGINT NOT NULL DEFAULT 0,
  respawn_until BIGINT NOT NULL DEFAULT 0,
  UNIQUE (sector_id, slot)
);
CREATE INDEX IF NOT EXISTS bases_owner ON bases (owner_id);
CREATE TABLE IF NOT EXISTS sessions (
  token TEXT PRIMARY KEY,
  player_id BIGINT NOT NULL,
  created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS alliances (
  id {PK},
  name TEXT NOT NULL UNIQUE,
  tag TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  is_npc BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS chat (
  id {PK},
  channel BIGINT NOT NULL,
  alliance_id BIGINT NOT NULL DEFAULT 0,
  from_id BIGINT NOT NULL,
  from_name TEXT NOT NULL,
  is_npc BIGINT NOT NULL DEFAULT 0,
  text TEXT NOT NULL,
  at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS battles (
  id {PK},
  attacker_id BIGINT NOT NULL,
  attacker_name TEXT NOT NULL,
  base_id BIGINT NOT NULL,
  defender_id BIGINT NOT NULL DEFAULT 0,
  defender_name TEXT NOT NULL,
  started_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  status BIGINT NOT NULL DEFAULT 0,
  setup TEXT NOT NULL,
  lootable TEXT NOT NULL DEFAULT '{}',
  commands TEXT NOT NULL DEFAULT '[]',
  end_tick BIGINT NOT NULL DEFAULT -1,
  at BIGINT NOT NULL DEFAULT 0,
  stars BIGINT NOT NULL DEFAULT 0,
  destruction_pct BIGINT NOT NULL DEFAULT 0,
  loot TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS npc_meta (
  player_id BIGINT PRIMARY KEY,
  last_acted BIGINT NOT NULL DEFAULT 0,
  last_raid BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS world_events (
  id {PK},
  kind TEXT NOT NULL,
  sector_id BIGINT NOT NULL DEFAULT 0,
  base_id BIGINT NOT NULL DEFAULT 0,
  started_at BIGINT NOT NULL,
  ends_at BIGINT NOT NULL,
  status BIGINT NOT NULL DEFAULT 0,
  winner_id BIGINT NOT NULL DEFAULT 0
);
