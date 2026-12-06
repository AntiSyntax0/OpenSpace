//! OpenSpace client/server protocol.
//!
//! Transport: WebSocket binary frames, each one a postcard-encoded
//! [`ClientMsg`] (client → server) or [`ServerMsg`] (server → client).
//! Requests carry an `id` that the matching response echoes back; the server
//! may also push [`Event`]s at any time.
//!
//! Timestamps are unix seconds (i64). Positions in battles are milli-tiles.

use serde::{Deserialize, Serialize};

pub use openspace_data::{Content, Resources};
pub use openspace_sim::{
    ArmyEntry, BaseLayout, BattleOutcome, BattleSetup, DeployCmd, PlacedBuilding,
};

/// Bump whenever any message layout changes.
pub const PROTOCOL_VERSION: u32 = 1;
/// Default TCP port for servers.
pub const DEFAULT_PORT: u16 = 7878;
/// WebSocket path on the server.
pub const WS_PATH: &str = "/ws";

pub type PlayerId = i64;
pub type BaseId = i64;
pub type SectorId = i64;
pub type AllianceId = i64;
pub type BattleId = i64;
pub type QueueId = i64;

// ---------------------------------------------------------------------------
// Envelopes
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClientMsg {
    pub id: u32,
    pub req: Request,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Response {
        id: u32,
        result: Result<Response, ApiError>,
    },
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum ApiError {
    #[error("not logged in")]
    NotAuthenticated,
    #[error("invalid username or password")]
    BadCredentials,
    #[error("name already taken")]
    NameTaken,
    #[error("protocol mismatch: server speaks v{server}")]
    ProtocolMismatch { server: u32 },
    #[error("not enough resources")]
    InsufficientResources,
    #[error("not enough Aether Shards")]
    InsufficientShards,
    #[error("all construction drones are busy")]
    BuildersBusy,
    #[error("not enough army housing")]
    NoHousing,
    #[error("target is shielded")]
    Shielded,
    #[error("target is under attack")]
    TargetBusy,
    #[error("target out of your level range")]
    OutOfRange,
    #[error("not found")]
    NotFound,
    #[error("not allowed")]
    Forbidden,
    #[error("rate limited")]
    RateLimited,
    #[error("{0}")]
    Invalid(String),
    #[error("server error")]
    Internal,
}

// ---------------------------------------------------------------------------
// Requests / responses
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    /// First message on a connection. No auth required.
    Hello {
        protocol: u32,
        client: String,
    },
    /// Fetch the server's full content (needed when its fingerprint differs
    /// from the client's built-in content). Remember to call `finalize()`.
    GetContent,
    Register {
        username: String,
        password: String,
    },
    Login {
        username: String,
        password: String,
    },
    Resume {
        token: String,
    },
    Logout,

    GetPlayer,
    /// Place a new building (starts construction to level 1).
    Place {
        def: String,
        x: i16,
        y: i16,
    },
    Upgrade {
        building: u32,
    },
    Move {
        building: u32,
        x: i16,
        y: i16,
    },
    Demolish {
        building: u32,
    },
    Train {
        unit: String,
        count: u32,
    },
    Research {
        unit: String,
    },
    /// Spend Aether Shards to finish a queue item now.
    SpeedUp {
        item: QueueId,
    },
    Cancel {
        item: QueueId,
    },
    ClaimDaily,

    ListSectors,
    GetSector {
        sector: SectorId,
    },
    Relocate {
        sector: SectorId,
    },
    Scout {
        base: BaseId,
    },
    StartAttack {
        base: BaseId,
    },
    FinishAttack {
        battle: BattleId,
        commands: Vec<DeployCmd>,
        end_tick: Option<u32>,
        client_hash: u64,
    },
    ListBattles,
    GetReplay {
        battle: BattleId,
    },

    ListAlliances,
    GetAlliance {
        alliance: AllianceId,
    },
    CreateAlliance {
        name: String,
        tag: String,
        description: String,
    },
    JoinAlliance {
        alliance: AllianceId,
    },
    LeaveAlliance,
    KickMember {
        player: PlayerId,
    },
    SetRank {
        player: PlayerId,
        rank: AllianceRank,
    },
    /// Station some of your units in an ally's Comms Array.
    Reinforce {
        player: PlayerId,
        unit: String,
        count: u32,
    },

    Chat {
        channel: ChatChannel,
        text: String,
    },
    ChatHistory {
        channel: ChatChannel,
    },
    Leaderboard {
        kind: LeaderboardKind,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Response {
    Welcome(ServerInfo),
    Content(Box<Content>),
    Authed {
        token: String,
        player: Box<PlayerView>,
    },
    Ok,
    Player(Box<PlayerView>),
    Sectors(Vec<SectorInfo>),
    Sector(SectorView),
    Scout(ScoutView),
    AttackStarted(Box<AttackStart>),
    AttackResult(AttackResult),
    Battles(Vec<BattleSummary>),
    Replay(Box<Replay>),
    Alliances(Vec<AllianceSummary>),
    Alliance(AllianceView),
    Chat(Vec<ChatMessage>),
    Leaderboard(Vec<LeaderRow>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// The player's state changed (queue finished, loot taken, ...).
    PlayerUpdated(Box<PlayerView>),
    Chat(ChatMessage),
    /// Your base was attacked.
    Attacked(BattleSummary),
    /// A world event started or ended.
    WorldEvent {
        text: String,
    },
    Notice(String),
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub motd: String,
    pub version: String,
    pub protocol: u32,
    pub content_fingerprint: u64,
    /// 100 = original pace; 1000 = ten times faster.
    pub time_scale_pct: u32,
    pub players_online: u32,
    pub players_total: u32,
    pub open_registration: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum QueueKind {
    /// Construct or upgrade a building to `level`.
    Build {
        building: u32,
        level: u8,
    },
    Train {
        unit: String,
        count: u32,
    },
    Research {
        unit: String,
        level: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: QueueId,
    pub kind: QueueKind,
    pub started_at: i64,
    pub finish_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AllianceBadge {
    pub id: AllianceId,
    pub name: String,
    pub tag: String,
    pub rank: AllianceRank,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerView {
    pub id: PlayerId,
    pub name: String,
    pub is_npc: bool,
    pub level: u32,
    pub xp: u64,
    pub shards: u64,
    /// Stored resources as of `server_time`. Clients extrapolate with
    /// `production_per_hour` capped at `capacity`.
    pub resources: Resources,
    pub capacity: Resources,
    pub production_per_hour: Resources,
    pub base_id: BaseId,
    pub sector: SectorId,
    pub slot: u32,
    pub layout: BaseLayout,
    pub queues: Vec<QueueItem>,
    pub builders: u32,
    /// Units at home ready to fight.
    pub army: Vec<ArmyEntry>,
    pub army_capacity: u32,
    /// Researched level per unit id (missing = level 1).
    pub unit_levels: Vec<(String, u8)>,
    /// Allied units stationed in our Comms Array.
    pub garrison: Vec<ArmyEntry>,
    pub shield_until: i64,
    pub alliance: Option<AllianceBadge>,
    pub server_time: i64,
    pub daily_available: bool,
    pub battles_unseen: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BaseKind {
    Player,
    /// NPC commander (bot player). Always labelled as NPC in the UI.
    NpcCommander,
    /// PvE outpost of the given tier.
    Outpost {
        tier: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectorInfo {
    pub id: SectorId,
    pub name: String,
    pub players: u32,
    pub npcs: u32,
    pub outposts: u32,
    pub free_slots: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseSummary {
    pub base: BaseId,
    pub kind: BaseKind,
    pub owner: Option<PlayerId>,
    pub name: String,
    pub level: u32,
    pub alliance_tag: Option<String>,
    pub shield_until: i64,
    /// Computed for the requesting player (level band, shield, own base...).
    pub attackable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectorSlot {
    pub slot: u32,
    pub base: Option<BaseSummary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SectorView {
    pub id: SectorId,
    pub name: String,
    pub slots: Vec<SectorSlot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoutView {
    pub summary: BaseSummary,
    pub layout: BaseLayout,
    pub lootable: Resources,
    pub garrison_size: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttackStart {
    pub battle: BattleId,
    pub target: BaseSummary,
    pub setup: BattleSetup,
    pub lootable: Resources,
    /// The server rejects FinishAttack after this time.
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttackResult {
    pub battle: BattleId,
    pub outcome: BattleOutcome,
    pub loot: Resources,
    pub shards: u64,
    pub xp: u64,
    /// False if the client's hash disagreed with the server (desync - logged).
    pub hash_matched: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BattleSummary {
    pub battle: BattleId,
    pub at: i64,
    pub attacker: String,
    pub attacker_id: Option<PlayerId>,
    pub defender: String,
    pub defender_id: Option<PlayerId>,
    pub stars: u8,
    pub destruction_pct: u8,
    pub loot: Resources,
    /// True if the requesting player was the attacker.
    pub outgoing: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    pub summary: BattleSummary,
    pub setup: BattleSetup,
    pub commands: Vec<DeployCmd>,
    pub end_tick: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AllianceRank {
    Member,
    Officer,
    Leader,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AllianceSummary {
    pub id: AllianceId,
    pub name: String,
    pub tag: String,
    pub members: u32,
    pub score: u64,
    pub is_npc: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AllianceMember {
    pub player: PlayerId,
    pub name: String,
    pub level: u32,
    pub rank: AllianceRank,
    pub is_npc: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AllianceView {
    pub summary: AllianceSummary,
    pub description: String,
    pub members: Vec<AllianceMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChatChannel {
    Global,
    Alliance,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub channel: ChatChannel,
    pub from: String,
    pub from_id: Option<PlayerId>,
    pub is_npc: bool,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeaderboardKind {
    Players,
    Alliances,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeaderRow {
    pub rank: u32,
    pub name: String,
    pub tag: Option<String>,
    pub level: u32,
    pub score: u64,
    pub is_npc: bool,
}

// ---------------------------------------------------------------------------
// Codec
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
#[error("codec error: {0}")]
pub struct CodecError(String);

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("protocol types always serialize")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, CodecError> {
    postcard::from_bytes(bytes).map_err(|e| CodecError(e.to_string()))
}

/// Validation shared by client and server for player / alliance names.
pub fn valid_name(s: &str, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    n >= min
        && n <= max
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ')
        && s.trim() == s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_request() {
        let m = ClientMsg {
            id: 7,
            req: Request::Place {
                def: "railgun".into(),
                x: 3,
                y: 4,
            },
        };
        let b = encode(&m);
        assert_eq!(decode::<ClientMsg>(&b).unwrap(), m);
    }

    #[test]
    fn content_roundtrip() {
        let c = Content::builtin();
        let msg = ServerMsg::Response {
            id: 1,
            result: Ok(Response::Content(Box::new(c.clone()))),
        };
        let b = encode(&msg);
        let ServerMsg::Response {
            result: Ok(Response::Content(mut back)),
            ..
        } = decode::<ServerMsg>(&b).unwrap()
        else {
            panic!()
        };
        back.finalize().unwrap();
        assert_eq!(back.fingerprint(), c.fingerprint());
    }

    #[test]
    fn names() {
        assert!(valid_name("Star_Lord-9", 3, 16));
        assert!(!valid_name(" x", 1, 16));
        assert!(!valid_name("a<b", 1, 16));
    }
}
