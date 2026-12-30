//! App data stored inside the encrypted state file, and writing that file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A group's reactions by message id: (member, reaction) each.
pub type Reactions = HashMap<u64, Vec<(Ed25519Key, u8)>>;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use termchat_core::store::{BACKUP_HEAD, file_id};
use termchat_proto::{
    self as proto, AdminGrant, AdminList, Body, DeviceList, Ed25519Key, EventUpdate, GroupId,
    Identity, InviteCode, ModeratorList, QueueId, QueueToken, ReaderGrant, Ref, Resign, Roster,
    RosterMember, SecretBytes,
};
use zeroize::{Zeroize, Zeroizing};

/// One of our queues on a relay (ADR-023). The token opens it, so no `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub recv_id: QueueId,
    /// What we hand out for writing to it.
    pub send_id: QueueId,
    pub token: QueueToken,
}

impl Queue {
    pub fn addr(&self) -> Addr {
        Addr {
            relay_url: self.relay_url.clone(),
            onion_url: self.onion_url.clone(),
            send_id: self.send_id,
        }
    }
}

/// ADR-090: a queue of ours whose deletion the relay has not confirmed.
#[derive(Clone, Serialize, Deserialize)]
pub struct Undeleted {
    pub queue: Queue,
    /// When we deleted it.
    pub at: u64,
}

/// ADR-091: what we gave one contact to find us nearby.
#[derive(Clone, Serialize, Deserialize)]
pub struct NearOurs {
    /// Our TLS key for them, PKCS#8 in base64: no `Debug`, erased on drop.
    pub secret: String,
    pub key: [u8; 32],
    /// The tags we show them, one a day from this UTC day on.
    pub first_day: u32,
    pub tags: Vec<proto::NearTag>,
}

impl Drop for NearOurs {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

/// ADR-091: what a contact gave us to know them nearby.
#[derive(Clone, Serialize, Deserialize)]
pub struct NearTheirs {
    pub key: [u8; 32],
    pub first_day: u32,
    pub tags: Vec<proto::NearTag>,
}

/// ADR-091: a sent envelope, kept until the contact has it nearby or the
/// relay had its time to deliver it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    pub at: u64,
    pub client_id: u64,
    /// Its Olm session and number there; `None` for a copy to a linked
    /// device, which goes through the relay alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<([u8; 16], u64)>,
    /// Where such a copy goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addr: Option<Addr>,
    /// The message in our chat it carries, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<u64>,
    /// The envelope as on the wire, in base64.
    pub envelope: String,
    /// The relay has it, or refused it for good.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relayed: bool,
    /// ADR-095: someone on the radio said it came. That proves nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub radio: bool,
    /// ADR-095: whether the radio may carry it.
    #[serde(default, skip_serializing_if = "Air::is_no")]
    pub air: Air,
    /// ADR-095 amendment 1: the number of its Olm chain, see `Turns`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub chain: u64,
    /// The contact has it: they answered to something the relay gave them later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proved: bool,
    /// When it was made, in this run.
    #[serde(skip)]
    pub since: Option<std::time::Instant>,
}

/// ADR-091: nearby, for one contact.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Near {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ours: Option<NearOurs>,
    /// They have not heard `ours`, or that it is gone, since it changed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub owed: bool,
    /// When it goes if nothing else does (as ADR-068: no burst over all queues).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theirs: Option<NearTheirs>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Kept>,
}

impl Near {
    pub fn is_empty(&self) -> bool {
        self.ours.is_none() && self.theirs.is_none() && !self.owed && self.kept.is_empty()
    }
}

/// ADR-095: what the LoRa radio does with an envelope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Air {
    /// It waits for the relay.
    #[default]
    No,
    /// A text, an edit, a deletion or a reaction.
    Yes,
    /// What we read of theirs: before anything else, or both sides could
    /// wait for each other's.
    First,
}

impl Air {
    fn is_no(&self) -> bool {
        *self == Self::No
    }

    pub fn of(body: &proto::Body) -> Self {
        use proto::Body;
        match body {
            Body::Text { .. }
            | Body::Message { .. }
            | Body::Edit { .. }
            | Body::Delete { .. }
            | Body::React { .. } => Self::Yes,
            Body::Lora { .. } => Self::First,
            _ => Self::No,
        }
    }
}

/// ADR-095 amendment 1: the Olm chains with a contact. A side starts a new one
/// when it writes after reading a new one of the other's.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turns {
    /// The session of our newest chain, its name from the core and our number.
    pub session: [u8; 16],
    pub ours: Option<u64>,
    pub chain: u64,
    /// The newest of our chains the radio carried anything of.
    pub aired: u64,
    /// Their newest chains. Olm opens messages of five.
    pub theirs: Vec<u64>,
}

impl Turns {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// ADR-095: the LoRa radio, for one contact.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lora {
    /// We told them that ours is on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ours: bool,
    /// Theirs is on, and what they had read when they last said so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub theirs: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub have: Vec<proto::NearHave>,
    /// They have not heard yet that ours is on or off, or what we read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub owed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<u64>,
}

impl Lora {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A setting of ours that contacts are told, and theirs: voice calls
/// (ADR-098), no voice messages (ADR-100). For one contact.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    /// It is on at theirs.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub theirs: bool,
    /// What they last heard about ours; `None`: never a word.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told: Option<ChoiceTold>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChoiceTold {
    pub on: bool,
    /// The number of their device list then: a new device has not heard.
    pub devices: u64,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Where to write to someone (ADR-023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Addr {
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub send_id: QueueId,
}

/// Everything the TUI keeps besides the crypto state. No personal data:
/// only our own nickname and what we chose to call our contacts (rule 14).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    /// ADR-102: only in a backup, whose records these are, in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) books: Vec<crate::engine::BookInfo>,
    /// ADR-103: our devices yet to hear that books sync here no more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) books_off: Vec<termchat_core::proto::Ed25519Key>,
    /// ADR-030 amendment 1: per relay, when a link to it was last up.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub synced_at: BTreeMap<String, u64>,
    /// ADR-030 amendment 1: the latest absence longer than a relay keeps
    /// messages, as (from, to).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<(u64, u64)>,
    /// ADR-030 amendment 2: digests of the latest envelopes read, so a
    /// relay's repeat after a lost ack is acked in silence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_envelopes: Vec<[u8; 16]>,
    /// ADR-091: the random tags that fill our hellos on this UTC day. The
    /// same all day, or repeats would show which of them are contacts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_filler: Option<(u32, Vec<proto::NearTag>)>,
    /// ADR-045: introductions in flight, whatever our part in them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intros: Vec<Intro>,
    /// A backup of the identity exists; until then the status bar nags.
    pub backed_up: bool,
    /// ADR-087: a block, refusal or removal since the last backup, which a
    /// restore of it would undo.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_since_backup: bool,
    pub relay_url: String,
    /// The relay's onion address, if it has one (ADR-004).
    pub onion_url: Option<String>,
    /// Connect only through Tor.
    pub tor: bool,
    /// One connection per identity for all its contacts, instead of one per
    /// contact (ADR-023, section 7): less battery, but the relay sees which
    /// queues are one person's.
    pub shared_link: bool,
    /// ADR-038: the open chat's link skips the rest of its spread. Off by
    /// default: under Tor it shows the relay which queue the user opened.
    pub hurry_open: bool,
    pub nickname: String,
    /// Where strangers write to the main identity (ADR-023).
    pub invite_queue: Option<Queue>,
    /// ADR-073 amendment 2: as `Group::stale_keys`, for `invite_queue`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stale_keys: bool,
    pub fallback_published: bool,
    /// When a fallback key was rotated out; forgotten a day after the relay TTL.
    pub old_fallback_since: Option<u64>,
    /// When the current fallback key was made; replaced once too old, whatever
    /// the relay says (ADR-019). `None` (an older account) counts as old.
    pub fallback_since: Option<u64>,
    pub contacts: Vec<Contact>,
    /// Requests we turned down; their messages are dropped unread (ADR-007).
    pub rejected: Vec<Ed25519Key>,
    /// ADR-078: keys blocked in groups: their join codes and contact
    /// requests are refused. Blocking itself is a later slice's work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_blocked: Vec<Ed25519Key>,
    /// The version whose "what's new" was opened; the status bar nags until then.
    pub news_seen: String,
    /// Where the relay wakes us for the main invite queue (UnifiedPush,
    /// ADR-012); told on every connect. Every queue has its own (ADR-023).
    pub push: Option<String>,
    /// Codes of our invites that still let a stranger in (ADR-013).
    pub invites: Invites,
    /// Incognito identities, one per contact (ADR-014).
    pub profiles: Vec<Profile>,
    /// Tor bridge lines; with any, Tor enters only through them (ADR-015).
    pub bridges: Vec<String>,
    /// The transport program, if not lyrebird next to termchat or on `PATH`.
    pub pt_program: Option<String>,
    /// Which Arti folder is current: a new one for each change of bridges.
    pub tor_generation: u32,
    /// Small private groups (ADR-027).
    pub groups: Vec<Group>,
    /// Invites into groups, waiting for an answer.
    pub group_invites: Vec<GroupInvite>,
    /// ADR-090: sent again until the relay confirms; never in a backup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undeleted: Vec<Undeleted>,
    /// ADR-078: live join codes we issued, in the encrypted state so they
    /// survive a lock; stripped from backups with the conversations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_join_codes: Vec<GroupJoinCode>,
    /// ADR-078: when our latest codes were issued, for the rolling daily limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_code_issues: Vec<u64>,
    /// ADR-078: joins being granted: the code spent, the answer on its way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub join_admissions: Vec<JoinAdmission>,
    /// ADR-078: a join we asked for with a code; one at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joining: Option<JoiningGroup>,
    /// ADR-078: members gone from every group whose key material still
    /// serves a goodbye on its way out; forgotten once nothing waits, or
    /// once the day's window in which a goodbye could still arrive is over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evict_pending: Vec<(Ed25519Key, u64)>,
    /// Our identity's devices, signed by the primary (ADR-028); `None`: this
    /// device alone, never linked.
    pub devices: Option<DeviceList>,
    /// Each device's label, seen only by our own devices.
    pub device_labels: Vec<(Ed25519Key, String)>,
    /// On a linked device: the identity it belongs to, the primary's.
    pub primary: Option<Identity>,
    /// A device waiting to be linked: the code its link code carries.
    pub link_code: Option<InviteCode>,
    /// Groups another device of ours joined, whose invite to this device
    /// has not come yet (ADR-028).
    pub pending_group_joins: Vec<GroupId>,
    /// ADR-042: admin lists a contact sent for a group we are not in yet,
    /// for the invite that follows them: (from, group, chain).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invite_admins: Vec<(Ed25519Key, GroupId, Vec<AdminList>)>,
    /// ADR-059, amendment 1: provider settings of each local pseudo-contact.
    /// Provider keys never leave this device and are stripped from backups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_contacts: Vec<AiConfig>,
    /// ADR-061: installed packs as stored, valid or not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emoji_packs: Vec<crate::emoji::Pack>,
    /// The valid ones, by hash: what drawing uses, so a message never
    /// re-checks or re-hashes packs. Rebuilt by `refresh_packs`.
    #[serde(skip)]
    pub drawable_packs: Vec<crate::emoji::Pack>,
    /// ADR-068: our own status, the winning write of all our devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusWrite>,
    /// ADR-106: "If I go silent". Never in a backup: a restored copy would
    /// send it again.
    #[serde(default, skip_serializing_if = "Silence::is_empty")]
    pub silence: Silence,
}

/// ADR-106.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Silence {
    /// The latest setup on any of our devices, off or on.
    pub watch: Option<SilenceWatch>,
    /// Only on the keeper, while it is on.
    pub plan: Option<SilencePlan>,
    /// When the person was last here; on the keeper, on any device.
    pub used: u64,
    /// The use the keeper has answered.
    pub known: u64,
    /// On the keeper: who got the message, and when.
    pub sent: Vec<(Ed25519Key, u64)>,
}

impl Silence {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilenceWatch {
    /// The later setup wins; the clock, or one more than the last.
    pub seq: u64,
    pub device: Ed25519Key,
    /// When the warning starts; `None`: off.
    pub due: Option<u64>,
}

/// What the keeper holds.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilencePlan {
    /// Who has not got the message yet.
    pub to: Vec<Ed25519Key>,
    pub text: String,
    /// Days without a sign of life.
    pub days: u16,
    /// How long the warning has stood, in seconds.
    pub warned: u32,
}

impl Drop for SilencePlan {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

/// ADR-106: what a device of ours was told last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilenceTold {
    pub seq: u64,
    pub due: Option<u64>,
}

/// ADR-059: an API key in the encrypted state. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiKey(pub String);

impl AiKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for AiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AiKey({} bytes)", self.0.len())
    }
}

impl Drop for AiKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// ADR-059: one device's AI provider settings. `memory_since` is the clear-memory
/// cutoff: nothing at or before it goes into a later request.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    pub contact: Ed25519Key,
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<AiKey>,
}

/// A group member's devices (ADR-028): the member, their signed list, and
/// the reader made for each linked device.
pub type MemberDevices = (Ed25519Key, DeviceList, Vec<(Ed25519Key, QueueId)>);

/// ADR-087: the one line a group shows while it waits after a restore.
pub const RESTORE_HOLD_LINE: &str = "Restored from a backup: check the members, then resume";

/// ADR-065: at most this many moderation rows are kept in a group.
pub const MODLOG_LIMIT: usize = 500;

/// ADR-065: one verified moderation fact, keyed by the identity keys it
/// names rather than by ids or display names. `None` for the actor of a
/// membership row means a catch-up gap: the final roster is verified, but
/// the individual signer is not.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ModLogEvent {
    Added {
        by: Option<Ed25519Key>,
        member: Ed25519Key,
        roster: u64,
    },
    Removed {
        by: Option<Ed25519Key>,
        member: Ed25519Key,
        roster: Option<u64>,
    },
    Left {
        member: Ed25519Key,
        roster: Option<u64>,
    },
    AdminMade {
        by: Ed25519Key,
        member: Ed25519Key,
        roster: u64,
    },
    AdminRemoved {
        by: Ed25519Key,
        member: Ed25519Key,
        roster: u64,
    },
    AdminSteppedDown {
        member: Ed25519Key,
        roster: u64,
    },
    AdminHandedOver {
        by: Ed25519Key,
        successor: Ed25519Key,
        left_group: bool,
        roster: u64,
    },
    MainAdminSucceeded {
        previous: Ed25519Key,
        successor: Ed25519Key,
        roster: u64,
    },
    MessagePinned {
        by: Ed25519Key,
        target: (u64, Ed25519Key),
        pin_at: u64,
    },
    MessageUnpinned {
        by: Ed25519Key,
        target: Option<(u64, Ed25519Key)>,
        pin_at: u64,
    },
    /// ADR-042, amendment 5: the main admin appointed a moderator.
    ModeratorMade {
        by: Ed25519Key,
        member: Ed25519Key,
        roster: u64,
    },
    /// ADR-042, amendment 5: the role ended for any verified reason.
    ModeratorRemoved {
        by: Ed25519Key,
        member: Ed25519Key,
        roster: u64,
    },
    /// ADR-042, amendment 5: `(id, author)` was removed; never its text.
    MessageRemoved {
        by: Ed25519Key,
        author: Ed25519Key,
        target: (u64, Ed25519Key),
        list_no: u64,
    },
    /// ADR-042, amendment 5: a mute became the current register.
    MemberMuted {
        by: Ed25519Key,
        member: Ed25519Key,
        seconds: u64,
        list_no: u64,
    },
    /// ADR-042, amendment 5: an unmute became the current register.
    MemberUnmuted {
        by: Ed25519Key,
        member: Ed25519Key,
        list_no: u64,
    },
    /// ADR-069: the main admin attached a pack; `seq` tells two attaches of
    /// the same pack apart.
    GroupPackSet {
        by: Ed25519Key,
        name: String,
        version: u32,
        short_hash: String,
        seq: u64,
    },
    GroupLabelMemberAdded {
        by: Ed25519Key,
        label: String,
        member: Ed25519Key,
        seq: u64,
    },
    GroupLabelMemberRemoved {
        by: Ed25519Key,
        label: String,
        member: Ed25519Key,
        seq: u64,
    },
    /// ADR-074: a channel write heard from the group removed `channel`.
    ChannelRemoved {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        name: String,
    },
    /// ADR-074: a channel write heard from the group created `channel`.
    ChannelCreated {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        name: String,
    },
    /// ADR-074: a channel write heard from the group renamed `channel`.
    ChannelRenamed {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        old: String,
        new: String,
    },
    /// ADR-074 I17: a channel write heard from the group turned **Only
    /// admins can post** on or off for `channel` (audit 2026-12-13, 11).
    ChannelPosting {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        name: String,
        admins_only: bool,
    },
    /// ADR-074 I16: the main admin set `channel`'s slow mode, 0 for off.
    ChannelSlow {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        name: String,
        slow: u16,
    },
    /// ADR-074 I16: the main admin made `member` a speaker on the stage
    /// `channel`, or took the role back.
    ChannelSpeaker {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channel: [u8; 16],
        name: String,
        member: Ed25519Key,
        speaker: bool,
    },
    /// ADR-074: a channel write heard from the group changed the relative
    /// order of the channels that stayed.
    ChannelsReordered {
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        channels: Vec<[u8; 16]>,
    },
    /// ADR-069: the main admin took the group's pack off.
    GroupPackRemoved {
        by: Ed25519Key,
        seq: u64,
    },
}

/// ADR-042, amendment 5: one member's mute register. `until` is the
/// moderator's clock for ordering and duration; local receipt time decides
/// what this device hides.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MuteWrite {
    pub member: Ed25519Key,
    pub by: Ed25519Key,
    pub list_no: u64,
    pub at: u64,
    pub until: Option<u64>,
}

/// ADR-042, amendment 5: a verified removal whose target is not here yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ModTombstone {
    pub author: Ed25519Key,
    pub id: u64,
    pub by: Ed25519Key,
    pub list_no: u64,
    pub learned_at: u64,
}

/// ADR-065: a moderation fact and the local time this device learned it.
/// The vector order is the ordering; `at` is only for display.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ModLogEntry {
    pub learned_at: u64,
    pub event: ModLogEvent,
}

/// ADR-065: one display-ready row, newest first when returned by the engine.
/// Names are already cleaned and resolved; clients do not inspect keys.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ModLogRow {
    pub at: u64,
    pub actor: String,
    pub action: String,
    pub subject: Option<String>,
    pub uncertain: bool,
}

/// A group (ADR-027). The roster is the last one whose signature checked.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub id: GroupId,
    /// Text typed and not sent yet, kept with the state.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub draft: String,
    /// Messages to send later, soonest first (PLAN Q4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<Later>,
    /// As for a chat: quiet until then, `u64::MAX` for always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted_until: Option<u64>,
    /// As for a chat: a local icon in place of the letter, never sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub roster: Option<Roster>,
    pub relay_url: String,
    pub onion_url: Option<String>,
    /// Where members write; zero until the relay made the group.
    pub send_id: QueueId,
    /// Our reader of the group queue.
    pub reader: Option<ReaderGrant>,
    /// The admin's handle and token for the group queue; only the admin has them.
    pub admin: Option<(QueueId, QueueToken)>,
    pub messages: Vec<Msg>,
    pub unread: usize,
    /// ADR-074: unread rows by channel id; `unread` stays their total.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_unread: Vec<([u8; 16], usize)>,
    pub next_client_id: u64,
    /// Members who hold our current Megolm session key.
    pub shared: Vec<Ed25519Key>,
    /// The index of our session each member joined at: their key starts there.
    pub since: Vec<(Ed25519Key, u32)>,
    /// Admin: readers asked of the relay, in order, for these (our own key
    /// for our own reader).
    pub asking: Vec<Ed25519Key>,
    /// Admin: contacts invited, with the reader made for them.
    pub invited: Vec<(Ed25519Key, ReaderGrant)>,
    /// Admin: contacts invited before their app said what it reads; the
    /// invite goes when it does.
    pub awaiting: Vec<Ed25519Key>,
    /// UnifiedPush endpoint for our reader (ADR-012).
    #[serde(default)]
    pub push: Option<String>,
    /// Names of members who left, for what they wrote before.
    #[serde(default)]
    pub former: Vec<(Ed25519Key, String)>,
    /// Our edits, deletes and reactions, waiting for the link.
    pub outbox: Vec<Body>,
    /// The poll update at the head of the outbox, awaiting relay acceptance.
    #[serde(skip)]
    pub(crate) poll_outbox_id: Option<u64>,
    /// Each member's reaction to a message: (message id, member, reaction).
    pub reactions: Vec<(u64, Ed25519Key, u8)>,
    /// Admin: each member's reader of the current queue, to move the group.
    pub readers: Vec<(Ed25519Key, QueueId)>,
    /// Admin: a move to a new queue under way (ADR-027).
    pub moving: Option<GroupMoving>,
    /// A member left the old queue and the admin's new grant has yet to arrive.
    pub waiting_for_move: bool,
    /// Group messages that came before their sender's key, to read later.
    pub early: Vec<Vec<u8>>,
    /// Envelopes to our reader from a member not known yet: their roster or
    /// proof (ADR-084) has still to come, and they do not send again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub early_keys: Vec<proto::Envelope>,
    /// ADR-028: each member's device list, as they signed it, and the reader
    /// made for each of their linked devices.
    pub member_devices: Vec<MemberDevices>,
    /// Session keys from members not on our roster yet: a newcomer's key can
    /// come over their chat before the admin's roster that names them.
    pub pending_keys: Vec<(Ed25519Key, SecretBytes)>,
    /// We left, or were removed: read-only.
    pub left: bool,
    /// ADR-078: joined with a one-time code. Our linked devices get in through
    /// the main admin's `GroupDeviceGrant`, never through `OwnGroupJoin`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub joined_by_code: bool,
    /// ADR-078, amendment 1: the level each code joiner announced, kept by
    /// the issuer, who has no contact row to read it from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_levels: Vec<(Ed25519Key, u16)>,
    /// ADR-078, amendment 1, main admin: code joiners' own signed device
    /// lists, for the members who have no contact row here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_lists: Vec<DeviceList>,
    /// ADR-084: members' own proofs of their roster key, each verified and
    /// matching a roster entry when kept; an admin also keeps joiners'.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<Identity>,
    /// ADR-084: members whose roster key is not proven, so not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Ed25519Key>,
    /// ADR-084, section 4: proven keys of contacts that differ from their
    /// contact key, already noted in this group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_noted: Vec<Identity>,
    /// ADR-078, amendment 1, joiner: our device list's `no` last sent to the
    /// main admin, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices_sent: Option<(u64, u64)>,
    /// Group messages missing, as last shown (ADR-030, section 6).
    pub missed: u64,
    /// ADR-030 amendment 1: unreadable group messages, as last shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unreadable: u64,
    /// ADR-042: admin lists taken, oldest first, the last in force; none
    /// while the creator is the only admin.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub admins: Vec<AdminList>,
    /// ADR-042: lists heard before the roster they came with, and who sent
    /// them: each sender holds a chain at most, so none crowds out another.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_admins: Vec<(Ed25519Key, AdminList)>,
    /// ADR-042: the main admin's word that they leave, for their successor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resign: Option<Resign>,
    /// ADR-042: the admin token from the main admin, before the roster that
    /// makes us an admin: (from, roster number, token).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_grant: Option<(Ed25519Key, u64, AdminGrant)>,
    /// ADR-042: we became the main admin and move the group once the
    /// token is here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub owe_move: bool,
    /// ADR-042, amendment 4: the roster our `admin` token was given for; a
    /// token for the same or an older roster never replaces it.
    #[serde(skip_serializing_if = "is_zero")]
    pub admin_no: u64,
    /// ADR-042, amendment 4: the main admin who handed the group to us, the
    /// one other than the main admin in force who may give us its token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handed_by: Option<Ed25519Key>,
    /// ADR-042, amendment 4: who invited each member, as the roster that
    /// first named them said; they and the main admin speak for its devices.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub invited_by: Vec<(Ed25519Key, Ed25519Key)>,
    /// ADR-042, amendment 2: what goes to a member through their reader,
    /// waiting for a key claimed from it: (device, body, reader's send_id).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reader_outbox: Vec<(Ed25519Key, Body, QueueId)>,
    /// ADR-042, amendment 3: the queue a move left, kept for those told
    /// through their reader in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retiring: Option<Retiring>,
    /// ADR-042, section 6: our roster has not come back from the queue yet,
    /// so another of the same number may still win.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unconfirmed: Option<Unconfirmed>,
    /// Members who joined, or whose add lost a race, waiting for our last
    /// roster to come back before theirs is signed: (key, reader's send_id).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<(Ed25519Key, QueueId)>,
    /// Admin: readers made whose invite waits for every other device of
    /// the same person: one refused is all refused.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<Ed25519Key>,
    /// ADR-087: restored from a backup, the group reads and sends nothing
    /// until a newer roster of another admin or the user's Resume.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restore_hold: bool,
    /// ADR-073 amendment 2: our reader whose one-time keys on the relay may be
    /// newer than the backup we came from. A move's new reader has none such.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_keys: Option<QueueId>,
    /// ADR-087: devices and members to move the group without on Resume:
    /// our own linked devices the restore dropped, and removals while held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_removals: Vec<Ed25519Key>,
    /// Admin: people a reader was refused for; answers still due for them
    /// are undone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Ed25519Key>,
    /// ADR-065: verified moderation facts, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modlog: Vec<ModLogEntry>,
    /// ADR-065: how many rows the fixed limit has evicted.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub modlog_dropped: u64,
    /// ADR-064: the pinned-message register, as in a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<Pin>,
    /// ADR-064: the register before our oldest unsent pin, for when a roster
    /// taking the main admin's role from us is accepted first. `Some` only
    /// while such a pin waits in the outbox; the inner `None` is a register
    /// that held nothing.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "undo")]
    pub pin_undo: Option<Option<Pin>>,
    /// ADR-065: the register from writes heard back from the relay only, in
    /// its order; the log reads this, not our optimistic `pin` (audit
    /// 2026-12-07, finding 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_heard: Option<Pin>,
    /// ADR-042, amendment 5: accepted moderator lists, oldest first. Each is
    /// a complete set bound to one exact admin list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moderators: Vec<ModeratorList>,
    /// ADR-042, amendment 5: lists heard before the roster they came with,
    /// one per sender.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_moderators: Vec<(Ed25519Key, ModeratorList)>,
    /// ADR-042, amendment 5: removals and mute writes naming an admin list
    /// not here yet, with their senders, oldest first, at most 16.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_mod: Vec<(Ed25519Key, Body)>,
    /// ADR-042, amendment 5: verified removals whose targets are not here yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mod_tombstones: Vec<ModTombstone>,
    /// ADR-042, amendment 5: at most one current mute register per member.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutes: Vec<MuteWrite>,
    /// ADR-067: the profile register, at most one write per current member
    /// identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<(Ed25519Key, ProfileWrite)>,
    /// ADR-067: devices our one-to-one catch-up copy already went to; unlike
    /// `shared`, a Megolm rotation does not clear it, so rotations and moves
    /// never rebroadcast unchanged profiles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles_sent: Vec<Ed25519Key>,
    /// ADR-069: the group's emoji pack register, kept after a removal so an
    /// older attach never comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<GroupPackWrite>,
    /// ADR-069: the register before our oldest unsent pack write, for when a
    /// roster taking the main admin's role from us is accepted first.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "undo")]
    pub pack_undo: Option<Option<GroupPackWrite>>,
    /// ADR-069: the highest `(seq, device)` heard from the queue, which the
    /// log reads, not our optimistic register.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_heard: Option<(u64, Ed25519Key)>,
    /// ADR-069: devices our one-to-one copy of the pack already went to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs_sent: Vec<Ed25519Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<GroupLabelsWrite>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "undo")]
    pub labels_undo: Option<Option<GroupLabelsWrite>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels_heard: Option<GroupLabelsWrite>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels_sent: Vec<Ed25519Key>,
    /// ADR-074: the channel register; the vector never names `#general`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<GroupChannelsWrite>,
    /// ADR-074: the register before our oldest unsent channel write.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "undo")]
    pub channels_undo: Option<Option<GroupChannelsWrite>>,
    /// ADR-074: the highest write heard from the group, the moderation log's base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels_heard: Option<GroupChannelsWrite>,
    /// ADR-074: devices our one-to-one catch-up copy already went to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels_sent: Vec<Ed25519Key>,
    /// ADR-074 I16: each channel's rules as shown; our own may be unsent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_rules: Vec<ChannelRulesWrite>,
    /// ADR-074 I16: the rules heard from the group or the main admin's copy;
    /// reception, slow mode and catch-up go by these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_rules_heard: Vec<ChannelRulesWrite>,
    /// ADR-074 I16: devices our catch-up copies of the rules went to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules_sent: Vec<Ed25519Key>,
    /// ADR-074: local quiet settings by channel id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_mutes: Vec<ChannelMute>,
    /// ADR-074: drafts outside `#general`; `draft` is the general one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel_drafts: Vec<ChannelDraft>,
    /// ADR-069: when we last changed the pack, for the local 60 second wait.
    #[serde(skip)]
    pub pack_changed_at: u64,
    /// ADR-069: the group's pack first, then ours: what this group draws.
    /// Empty while the group has no valid pack; `Data::packs_in_group`.
    #[serde(skip)]
    pub drawable: Vec<crate::emoji::Pack>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GroupLabelsWrite {
    pub seq: u64,
    pub device: Ed25519Key,
    pub labels: Vec<termchat_proto::GroupLabel>,
    pub broadcast: bool,
}

/// ADR-074: one full replacement of a group's channel list. `broadcast` is
/// false only for a one-to-one catch-up copy.
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupChannelsWrite {
    pub seq: u64,
    pub device: Ed25519Key,
    pub channels: Vec<termchat_proto::Channel>,
    pub broadcast: bool,
}

/// ADR-074 I16: one channel's slow mode (seconds, 0 off) and stage speakers,
/// the last write that won the `(seq, device)` ordering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRulesWrite {
    pub channel: [u8; 16],
    pub seq: u64,
    pub device: Ed25519Key,
    pub slow: u16,
    pub speakers: Vec<Ed25519Key>,
}

/// ADR-074: a local quiet setting of one channel; `u64::MAX` is always.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMute {
    pub channel: [u8; 16],
    pub until: Option<u64>,
}

/// ADR-074: text typed for one channel other than `#general`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDraft {
    pub channel: [u8; 16],
    pub text: String,
}

/// ADR-069: the group's pack, the last write that won the `(seq, device)`
/// ordering. `pack` is `None` after a removal, and also while the pack is not
/// kept for want of room (`over_cap`).
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupPackWrite {
    pub seq: u64,
    pub device: Ed25519Key,
    pub pack: Option<crate::emoji::Pack>,
    /// As for profiles: only a one-to-one copy is `false`, and it never
    /// replaces a `true`.
    pub broadcast: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_cap: bool,
}

/// ADR-069: all group packs together, canonical bytes.
pub const MAX_GROUP_PACKS_BYTES: usize = 256 * 1024;

/// ADR-067: a member's own name and icon in a group, the last write that
/// won the `(seq, device)` ordering.
#[derive(Clone, Serialize, Deserialize)]
pub struct ProfileWrite {
    pub seq: u64,
    /// The device whose write this is; a catch-up copy repeats it unchanged.
    pub device: Ed25519Key,
    pub nickname: Option<String>,
    pub icon: Option<u8>,
    /// Provenance: written locally or accepted inside Megolm. A one-to-one
    /// catch-up copy is the only `false` and can never replace a `true`.
    pub broadcast: bool,
}

impl ProfileWrite {
    /// Nothing chosen: no copy is worth sending to a joining device.
    pub fn is_default(&self) -> bool {
        self.nickname.is_none() && self.icon.is_none()
    }
}

/// ADR-068: one person's own status, the last write that won the
/// `(seq, device)` ordering. All empty with `dnd == false` is the reset.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusWrite {
    pub seq: u64,
    /// The device whose write this is; a copy repeats it unchanged.
    pub device: Ed25519Key,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dnd: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Unix seconds UTC; after it, nothing is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

impl StatusWrite {
    pub fn key(&self) -> (u64, Ed25519Key) {
        (self.seq, self.device)
    }

    pub fn is_reset(&self) -> bool {
        !self.dnd && self.text.is_none()
    }

    /// Something to show at `now`.
    pub fn shown(&self, now: u64) -> bool {
        !self.is_reset() && self.until.is_none_or(|t| t > now)
    }

    /// Ended at `now`: the content goes, the ordering key stays, so a late
    /// older write cannot bring it back. Whether anything changed.
    pub fn expire(&mut self, now: u64) -> bool {
        if self.is_reset() || self.until.is_none_or(|t| t > now) {
            return false;
        }
        (self.dnd, self.text, self.until) = (false, None, None);
        true
    }

    pub fn body(&self) -> Body {
        Body::Status {
            seq: self.seq,
            device: self.device,
            dnd: self.dnd,
            text: self.text.clone(),
            until: self.until,
        }
    }
}

/// ADR-068: `new` replaces the register only when its `(seq, device)` is
/// strictly greater; a repeat or an older write changes nothing.
pub fn apply_status(register: &mut Option<StatusWrite>, new: StatusWrite) -> bool {
    if register.as_ref().is_some_and(|w| w.key() >= new.key()) {
        return false;
    }
    *register = Some(new);
    true
}

/// The roster ours replaced, to judge a rival of the same number against:
/// none when ours came in an invite.
#[derive(Clone, Serialize, Deserialize)]
pub struct Unconfirmed {
    pub before: Option<Roster>,
    /// When we sent ours (unix seconds); 0 for one from an invite.
    #[serde(default)]
    pub at: u64,
    /// ADR-065: the admin keys before that roster, for logging it only
    /// after its echo confirms it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admins_before: Vec<Ed25519Key>,
    /// ADR-065: the local base used only for the log. Unlike `before`, this
    /// may name a verified roster that came in an invite; race rules still
    /// use `before` unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_before: Option<Roster>,
}

/// The queue a move left (ADR-042, amendment 3): deleted once everyone
/// waited for spoke on the new one, or at `until` (unix seconds).
#[derive(Clone, Serialize, Deserialize)]
pub struct Retiring {
    pub old: (QueueId, QueueToken),
    pub until: u64,
    pub waiting: Vec<Ed25519Key>,
    /// `RemoveReaderAt` went out and no answer came: a relay that closes the
    /// link on it is too old for it (amendment 3, point 5).
    pub probe: bool,
}

/// The admin moves group to a new queue: who stays, the readers made so far,
/// and the old queue to delete once everyone has their new reader.
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupMoving {
    pub stay: Vec<Ed25519Key>,
    pub removed: Vec<Ed25519Key>,
    pub grants: Vec<(Ed25519Key, ReaderGrant)>,
    pub old: Option<(QueueId, QueueToken)>,
    /// Contacts invited but not joined yet: invited again to the new queue.
    #[serde(default)]
    pub reinvite: Vec<Ed25519Key>,
    /// ADR-042, amendment 3: every device's reader in the old queue, taken
    /// before anyone was dropped, to tell or cut them there.
    #[serde(default)]
    pub at: Vec<(Ed25519Key, QueueId)>,
}

/// ADR-078: a live group join code of ours. At most 24 hours, gone on a
/// move, a lost admin role or a clock rollback; never synced to our devices.
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupJoinCode {
    pub group: GroupId,
    pub code: InviteCode,
    /// The invite queue the code names: replaced, the code is dead (ADR-078).
    pub queue: QueueId,
    pub issued_at: u64,
    pub expires_at: u64,
}

/// ADR-078: a join being granted. The code is spent first; then the relay
/// gives a reader (`grant`), the roster is signed, and the encrypted answer
/// waits for the relay's acceptance. Every stage is persisted, so a restart
/// anywhere in it resumes where it stopped.
#[derive(Clone, Serialize, Deserialize)]
pub struct JoinAdmission {
    pub group: GroupId,
    pub applicant: Ed25519Key,
    pub reply_send_id: QueueId,
    pub deadline: u64,
    pub grant: Option<ReaderGrant>,
    /// The encrypted answer and its client id, once built and sent.
    pub answer: Option<(u64, proto::Envelope)>,
}

/// ADR-078: a join we asked for with a code. The reply queue is ours alone,
/// made on the issuer's relay, erased once the answer is read or the join
/// times out. Never synced to our linked devices.
#[derive(Clone, Serialize, Deserialize)]
pub struct JoiningGroup {
    pub issuer: Ed25519Key,
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub invite_send_id: QueueId,
    /// The secret, kept until the request is sent; stripped from backups
    /// with the rest of the joining state.
    pub code: proto::InviteCode,
    pub reply: Option<Queue>,
    /// The request is written to the issuer's invite queue.
    pub asked: bool,
    pub nickname: String,
    pub deadline: u64,
}

/// An invite into a group, from the contact who is its admin.
#[derive(Clone, Serialize, Deserialize)]
pub struct GroupInvite {
    pub from: Ed25519Key,
    /// ADR-042: the group's admin lists, as the inviter sent them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admins: Vec<AdminList>,
    pub roster: Roster,
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub send_id: QueueId,
    pub reader: ReaderGrant,
}

impl Group {
    /// Our Megolm session is new: nobody has its key, and everyone in the
    /// group will read it from its start.
    pub fn session_started(&mut self) {
        self.shared.clear();
        self.since = self.devices().iter().map(|m| (m.ed25519, 0)).collect();
    }

    pub fn name(&self) -> &str {
        self.roster.as_ref().map_or("", |r| r.name.as_str())
    }

    /// A new roster; the names of those who left stay for their old messages.
    pub fn set_roster(&mut self, roster: Roster, me: &Ed25519Key) {
        // Who came in since the last roster, as a line in the history; we
        // have a line of our own for that.
        if let Some(old) = &self.roster {
            for m in &roster.members {
                if m.ed25519 != *me && !old.members.iter().any(|x| x.ed25519 == m.ed25519) {
                    self.messages.push(Msg {
                        mine: false,
                        text: format!("{} joined the group", m.nickname),
                        at: crate::engine::now(),
                        expires_at: None,
                        status: Status::System,
                        file: None,
                        poll: None,
                        event: None,
                        once: None,
                        ..Default::default()
                    });
                }
            }
        }
        if let Some(old) = self.roster.take() {
            for m in old.members {
                if !roster.members.iter().any(|x| x.ed25519 == m.ed25519) {
                    // ADR-067: the frozen name is the last effective base
                    // nickname; the live register and the icon are dropped,
                    // and rejoining starts from the roster fallback.
                    let name = self
                        .profiles
                        .iter()
                        .find(|(k, _)| *k == m.ed25519)
                        .and_then(|(_, w)| w.nickname.clone())
                        .filter(|n| !crate::engine::clean(n).trim().is_empty())
                        .unwrap_or(m.nickname);
                    self.profiles.retain(|(k, _)| *k != m.ed25519);
                    let devices: Vec<Ed25519Key> = self
                        .member_devices
                        .iter()
                        .filter(|(member, ..)| *member == m.ed25519)
                        .flat_map(|(_, list, _)| list.devices.iter().map(|d| d.ed25519))
                        .chain(std::iter::once(m.ed25519))
                        .collect();
                    self.profiles_sent.retain(|d| !devices.contains(d));
                    self.labels_sent.retain(|d| !devices.contains(d));
                    self.channels_sent.retain(|d| !devices.contains(d));
                    self.rules_sent.retain(|d| !devices.contains(d));
                    self.packs_sent.retain(|d| !devices.contains(d));
                    self.former.retain(|(k, _)| *k != m.ed25519);
                    self.former.push((m.ed25519, name));
                }
            }
        }
        self.roster = Some(roster);
    }

    /// The name of member `who`, present or past.
    pub fn name_of(&self, who: &Ed25519Key) -> Option<&str> {
        let now = self.members().iter().find(|m| m.ed25519 == *who);
        now.map(|m| m.nickname.as_str()).or_else(|| {
            self.former
                .iter()
                .find(|(k, _)| k == who)
                .map(|(_, n)| n.as_str())
        })
    }

    /// ADR-067: the profile write of member `who`, if one won so far.
    pub fn profile_of(&self, who: &Ed25519Key) -> Option<&ProfileWrite> {
        self.profiles.iter().find(|(k, _)| k == who).map(|(_, w)| w)
    }

    /// ADR-069: whether `write` would replace the pack register.
    pub fn pack_wins(&self, write: &GroupPackWrite) -> bool {
        if write.seq == 0 {
            return false;
        }
        match &self.pack {
            Some(old) => {
                (write.broadcast || !old.broadcast)
                    && (write.seq, write.device) > (old.seq, old.device)
            }
            None => true,
        }
    }

    /// ADR-069: canonical bytes of the packs kept for groups other than `g`.
    pub fn pack_bytes_except(groups: &[Group], g: usize) -> usize {
        groups
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != g)
            .filter_map(|(_, x)| x.pack.as_ref()?.pack.as_ref())
            .fold(0usize, |sum, p| {
                sum.saturating_add(crate::emoji::canonical_size(p))
            })
    }

    /// ADR-067: accepts a write in the `(seq, device)` ordering. A catch-up
    /// copy can never replace a write of broadcast provenance.
    pub(crate) fn apply_profile(&mut self, who: Ed25519Key, write: ProfileWrite) -> bool {
        if write.seq == 0 {
            return false;
        }
        match self.profiles.iter_mut().find(|(k, _)| *k == who) {
            Some((_, old)) => {
                if !write.broadcast && old.broadcast {
                    return false;
                }
                if (write.seq, write.device) <= (old.seq, old.device) {
                    return false;
                }
                *old = write;
                true
            }
            None => {
                self.profiles.push((who, write));
                true
            }
        }
    }

    /// ADR-067: the effective base name, before any fingerprint suffix: the
    /// profile nickname when one is in force, otherwise the roster nickname
    /// (or the frozen former name). Cleaned; `None` when nothing usable is
    /// known, so the surface's own empty-name fallback applies.
    pub fn base_name_of(&self, who: &Ed25519Key) -> Option<String> {
        let profile = self.profile_of(who).and_then(|w| w.nickname.clone());
        let raw = profile
            .filter(|n| !crate::engine::clean(n).trim().is_empty())
            .or_else(|| self.name_of(who).map(str::to_string))?;
        let cleaned = crate::engine::clean(raw.trim());
        (!cleaned.is_empty()).then_some(cleaned)
    }

    /// ADR-067: the group icon of member `who`: the profile choice is
    /// authoritative inside a group, `None` really is the letter fallback.
    /// Former members keep no icon.
    pub fn icon_of(&self, who: &Ed25519Key) -> Option<u8> {
        if !self.members().iter().any(|m| m.ed25519 == *who) {
            return None;
        }
        self.profile_of(who).and_then(|w| w.icon)
    }

    /// ADR-067: the display name every group surface uses: the base name,
    /// plus the first five fingerprint characters when it collides with
    /// another current member's base name, equals a role label, or mixes
    /// Latin, Cyrillic and Greek letters. Both sides of a collision are
    /// decorated; the suffix is computed here, never stored.
    pub fn display_name_of(&self, who: &Ed25519Key) -> Option<String> {
        let base = self.base_name_of(who)?;
        let fold = |s: &str| crate::engine::clean(s).trim().to_lowercase();
        let mine = fold(&base);
        let collision = self.members().iter().any(|m| {
            m.ed25519 != *who
                && self
                    .base_name_of(&m.ed25519)
                    .is_some_and(|n| fold(&n) == mine)
        });
        let role_word = matches!(
            mine.as_str(),
            "main admin" | "admin" | "moderator" | "all" | "here"
        ) || self.labels.iter().flat_map(|w| &w.labels).any(|l| {
            l.name.to_lowercase() == mine
                && self
                    .members()
                    .iter()
                    .any(|m| l.members.contains(&m.ed25519))
        });
        if collision || role_word || crate::engine::mixed_scripts(&base) {
            let short: String = termchat_core::fingerprint(who).chars().take(5).collect();
            Some(format!("{base}·{short}"))
        } else {
            Some(base)
        }
    }

    pub(crate) fn poll_row(
        &self,
        author: Ed25519Key,
        id: u64,
        own: Ed25519Key,
        now: u64,
    ) -> Option<usize> {
        self.messages.iter().position(|m| {
            m.id == Some(id)
                && m.author.or(m.mine.then_some(own)) == Some(author)
                && m.poll.is_some()
                && m.expires_at.is_none_or(|t| now < t)
        })
    }

    pub(crate) fn event_row(
        &self,
        author: Ed25519Key,
        id: u64,
        own: Ed25519Key,
        now: u64,
    ) -> Option<usize> {
        self.messages.iter().position(|m| {
            m.id == Some(id)
                && m.author.or(m.mine.then_some(own)) == Some(author)
                && m.event.is_some()
                && m.expires_at.is_none_or(|t| now < t)
        })
    }

    pub(crate) fn prune_poll_outbox(&mut self, own: Ed25519Key, now: u64) {
        let mut outbox = std::mem::take(&mut self.outbox);
        let keep = |body: &Body| match body {
            Body::Vote { target, author, .. } => {
                self.poll_row(*author, target.id, own, now).is_some()
            }
            Body::PollClose { id } => self.poll_row(own, *id, own, now).is_some(),
            Body::Rsvp { target, author, .. } => {
                self.event_row(*author, target.id, own, now).is_some()
            }
            Body::EventChange { id, .. } => self.event_row(own, *id, own, now).is_some(),
            _ => true,
        };
        let in_flight = Self::poll_update_at(&outbox);
        let removed = in_flight.is_some_and(|i| !keep(&outbox[i]));
        outbox.retain(keep);
        if removed {
            self.poll_outbox_id = None;
        }
        self.outbox = outbox;
    }

    /// The poll or event update in flight: the first one queued, since the
    /// flush sends them one at a time in order. A held edit can sit before it.
    pub(crate) fn poll_update_at(outbox: &[Body]) -> Option<usize> {
        outbox.iter().position(|b| {
            matches!(
                b,
                Body::Vote { .. }
                    | Body::PollClose { .. }
                    | Body::Rsvp { .. }
                    | Body::EventChange { .. }
            )
        })
    }

    /// The disappearing timer the admin set, seconds.
    pub fn timer(&self) -> Option<u32> {
        self.roster.as_ref().and_then(|r| r.expires_in)
    }

    /// We hold the group queue's admin token: the main admin or a helper.
    pub fn is_admin(&self) -> bool {
        self.admin.is_some()
    }

    /// ADR-042: the admins in force, the main admin first. Before any list,
    /// the creator alone: the roster's signer.
    pub fn admin_keys(&self) -> Vec<Ed25519Key> {
        match self.admins.last() {
            Some(l) => l.admins.clone(),
            None => self.roster.iter().map(|r| r.admin).collect(),
        }
    }

    /// ADR-065: the admin keys in force at roster number `no`; before any
    /// admin list, the signer of that roster alone.
    pub fn admin_keys_at(&self, no: u64, fallback: Ed25519Key) -> Vec<Ed25519Key> {
        self.admins
            .iter()
            .rfind(|l| l.no <= no)
            .map_or_else(|| vec![fallback], |l| l.admins.clone())
    }

    /// ADR-065: appends one fact unless it is already present, and keeps
    /// only the newest `MODLOG_LIMIT` rows.
    pub fn modlog_push(&mut self, at: u64, event: ModLogEvent) {
        if self.modlog.iter().any(|row| row.event == event) {
            return;
        }
        self.modlog_append(at, event);
    }

    /// ADR-065: one goodbye per membership epoch. A goodbye without a roster
    /// number looks the same each time, so exact-match dedup would drop the
    /// one after a re-add; the epoch since the last `Added` decides instead.
    pub fn modlog_left(&mut self, at: u64, member: Ed25519Key) {
        for row in self.modlog.iter().rev() {
            match row.event {
                ModLogEvent::Added { member: m, .. } if m == member => break,
                ModLogEvent::Left { member: m, .. } if m == member => return,
                _ => {}
            }
        }
        self.modlog_append(
            at,
            ModLogEvent::Left {
                member,
                roster: None,
            },
        );
    }

    fn modlog_append(&mut self, at: u64, event: ModLogEvent) {
        self.modlog.push(ModLogEntry {
            learned_at: at,
            event,
        });
        let drop = self.modlog.len().saturating_sub(MODLOG_LIMIT);
        if drop > 0 {
            self.modlog.drain(..drop);
            self.modlog_dropped = self.modlog_dropped.saturating_add(drop as u64);
        }
    }

    /// ADR-042: who moves the group, removes, names it and sets its timer.
    pub fn main_admin(&self) -> Option<Ed25519Key> {
        self.admin_keys().first().copied()
    }

    /// ADR-042, amendment 5: the number of the admin list in force; zero
    /// before the first one, when no moderation action can be fresh yet.
    pub fn current_admin_no(&self) -> u64 {
        self.admins.last().map_or(0, |l| l.no)
    }

    /// ADR-042, amendment 5: the latest accepted moderator list at or before
    /// the current roster, if its exact admin list is still known.
    pub fn moderator_list(&self) -> Option<&ModeratorList> {
        let no = self.roster.as_ref().map_or(0, |r| r.no);
        self.moderators
            .iter()
            .rfind(|l| l.no <= no && self.admins.iter().any(|a| a.signature == l.admin_signature))
    }

    /// ADR-042, amendment 5: the effective moderators now. A key counts only
    /// while it is a current member and not an admin.
    pub fn moderator_keys(&self) -> Vec<Ed25519Key> {
        let Some(list) = self.moderator_list() else {
            return Vec::new();
        };
        let admins = self.admin_keys();
        list.moderators
            .iter()
            .copied()
            .filter(|k| !admins.contains(k) && self.members().iter().any(|m| m.ed25519 == *k))
            .collect()
    }

    /// ADR-042, amendment 5: the current mute register of `member`, if any.
    pub fn mute_of(&self, member: &Ed25519Key) -> Option<&MuteWrite> {
        self.mutes.iter().find(|m| m.member == *member)
    }

    /// Every message's reactions, gathered in one pass: for a whole history,
    /// where `reactions_to` per message would scan them all each time.
    pub fn reactions_by_message(&self) -> Reactions {
        let mut by = Reactions::new();
        for &(id, k, r) in &self.reactions {
            by.entry(id).or_default().push((k, r));
        }
        by
    }

    /// What leaving says (ADR-042, section 4): who runs the group after us,
    /// when we are its main admin by the roster.
    pub fn leave_note(&self, me: Ed25519Key) -> String {
        let mut text = String::from("The others are told. The chat stays here, read-only.");
        let admins = self.admin_keys();
        if admins.first() == Some(&me) {
            text.push_str(&match admins.get(1).and_then(|k| self.display_name_of(k)) {
                Some(n) => format!(" {n} becomes the main admin."),
                None => " Nobody can change the group after you: make someone an admin \
                          first, or hand it over."
                    .into(),
            });
        }
        text
    }

    /// The reactions to the message with `id`, one per member.
    pub fn reactions_to(&self, id: u64) -> impl Iterator<Item = (Ed25519Key, u8)> + '_ {
        self.reactions
            .iter()
            .filter(move |(m, _, _)| *m == id)
            .map(|(_, k, r)| (*k, *r))
    }

    /// Sets `who`'s reaction to message `id`, or takes it back.
    pub fn set_reaction(&mut self, id: u64, who: Ed25519Key, reaction: Option<u8>) {
        self.reactions.retain(|(m, k, _)| !(*m == id && *k == who));
        if let Some(r) = reaction {
            self.reactions.push((id, who, r));
        }
    }

    /// ADR-074: when two rows share `id`, reactions naming only that id are
    /// ambiguous forever here; clear what they could mean.
    pub fn clear_ambiguous_reactions(&mut self, id: u64) {
        if self.messages.iter().filter(|m| m.id == Some(id)).count() > 1 {
            self.reactions.retain(|(m, _, _)| *m != id);
        }
    }

    /// Clears reactions of every id already shared by rows in stored state.
    pub(crate) fn clear_colliding_reactions(&mut self) {
        let mut seen = std::collections::BTreeSet::new();
        let mut colliding = std::collections::BTreeSet::new();
        for id in self.messages.iter().filter_map(|m| m.id) {
            if !seen.insert(id) {
                colliding.insert(id);
            }
        }
        self.reactions.retain(|(id, _, _)| !colliding.contains(id));
    }

    pub fn members(&self) -> &[RosterMember] {
        self.roster.as_ref().map_or(&[], |r| r.members.as_slice())
    }

    /// Every device in the group (ADR-028): each member's primary from the
    /// roster, and their linked devices with the readers made for them.
    pub fn devices(&self) -> Vec<RosterMember> {
        let mut all = self.members().to_vec();
        for (member, list, readers) in &self.member_devices {
            let Some(m) = self.members().iter().find(|m| m.ed25519 == *member) else {
                continue;
            };
            for d in list.devices.iter().filter(|d| d.ed25519 != *member) {
                if let Some((_, reader)) = readers.iter().find(|(k, _)| *k == d.ed25519) {
                    all.push(RosterMember {
                        ed25519: d.ed25519,
                        curve25519: d.curve25519,
                        nickname: m.nickname.clone(),
                        reader: *reader,
                    });
                }
            }
        }
        all
    }

    /// The member whose device `device` is, if any.
    pub fn owner(&self, device: &Ed25519Key) -> Option<Ed25519Key> {
        if self.members().iter().any(|m| m.ed25519 == *device) {
            return Some(*device);
        }
        self.member_devices
            .iter()
            .find(|(m, list, readers)| {
                self.members().iter().any(|x| x.ed25519 == *m)
                    && list.devices.iter().any(|d| d.ed25519 == *device)
                    && readers.iter().any(|(k, _)| k == device)
            })
            .map(|(m, ..)| *m)
    }
}

/// An identity of its own, used with one contact only (ADR-014).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Its Ed25519 key, which the contact and the relay know it by.
    pub key: Ed25519Key,
    /// What this contact sees as our name.
    pub nickname: String,
    /// `core::Client::export`, filled only while saving; the main state file seals it.
    pub state: String,
    /// Its own UnifiedPush endpoint: a shared one would link the identities.
    pub push: Option<String>,
    /// Where its stranger writes (ADR-023).
    pub invite_queue: Option<Queue>,
    /// As `Data::stale_keys`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stale_keys: bool,
    pub fallback_published: bool,
    pub old_fallback_since: Option<u64>,
    pub fallback_since: Option<u64>,
    /// The code of its invite until someone uses it; then the profile is theirs.
    pub code: Option<InviteCode>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Invites {
    /// Unused one-time codes, oldest first.
    pub once: Vec<InviteCode>,
    pub public: Option<InviteCode>,
}

/// A message to send later (PLAN Q4), kept only on this device: at `at`
/// (Unix seconds) it goes as any message would.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub struct Later {
    pub at: u64,
    pub text: String,
    /// A reminder for us of a message (PLAN Q4): `text` is never sent; at
    /// `at` the app points it out, and it stays listed until dismissed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remind: bool,
    /// The reminder was pointed out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rung: bool,
    /// The message reminded of: once its author deletes it, the reminder goes too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
    /// ADR-066: for an event reminder, the event author's primary identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Ed25519Key>,
    /// ADR-066: whether that author is this identity; group rows of ours carry no author key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub author_mine: bool,
    /// ADR-066: seconds before the event start this reminder rings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_offset: Option<u64>,
    /// ADR-074: the group channel a send-later belongs to.
    #[serde(default, skip_serializing_if = "is_zero_channel")]
    pub channel: [u8; 16],
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Contact {
    pub key: Ed25519Key,
    /// ADR-046: the Notes chat, no one's; its key is `NOTES_KEY`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes: bool,
    /// ADR-059: a local AI pseudo-contact, no one's; its key is random.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ai: bool,
    /// Local name; never sent anywhere.
    pub petname: Option<String>,
    /// Local icon in place of the letter (`contact_icons`); never sent anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Safety number compared out of band.
    pub verified: bool,
    /// Added from their invite; our `ContactRequest` is not sent yet.
    pub request_pending: bool,
    /// The code from their invite, echoed in our request (ADR-013).
    #[serde(default)]
    pub invite_code: Option<InviteCode>,
    /// Our incognito identity for this contact; `None` is the main one (ADR-014).
    #[serde(default)]
    pub profile: Option<Ed25519Key>,
    /// Disappearing timer for messages we send, seconds.
    pub expires_in: Option<u32>,
    /// Keep this chat in memory only, never on disk.
    pub no_history: bool,
    /// Text typed and not sent yet, kept with the state (not for `no_history`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub draft: String,
    /// Messages to send later, soonest first (PLAN Q4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<Later>,
    /// Our final `FileAck`s for their documents the relay has not taken
    /// yet: (document id, next, when whole). Apart from the messages, so a
    /// cleared history keeps them (ADR-043, note of 2026-11-30).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acks_due: Vec<(u32, u16, u64)>,
    /// ADR-097 amendment 2: keys of their documents not read from a file yet,
    /// oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carry_keys: Vec<CarryKey>,
    /// No sound or notification for its messages until then (Unix seconds,
    /// `u64::MAX` for always); unread still counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted_until: Option<u64>,
    /// Kept at the top of the list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Kept at the bottom of the list, out of the way; still receives.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// Their messages are dropped unread; we cannot write to them.
    pub blocked: bool,
    /// Texts from a request not accepted yet, shown once it is (ADR-007).
    pub hidden: Vec<Msg>,
    /// Further texts from that request that were not kept.
    pub held_back: u32,
    pub messages: Vec<Msg>,
    pub unread: usize,
    /// When the contact was added; orders the list until there are messages.
    pub added_at: u64,
    /// They wiped their account and said goodbye; the chat is read-only (ADR-009).
    #[serde(default)]
    pub left: bool,
    /// Messages from them known to be missing, as last shown in the chat.
    #[serde(default)]
    pub missed: u64,
    /// ADR-030 amendment 1: unreadable messages from them, as last shown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unreadable: u64,
    /// ADR-030 amendment 1: when the relay last lost our queue for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_lost_at: Option<u64>,
    /// Our queue for them (ADR-023). `None`: not made yet, or deleted on block.
    #[serde(default)]
    pub mine: Option<Queue>,
    /// Their queue for us, from their `QueueOffer`.
    #[serde(default)]
    pub theirs: Option<Addr>,
    /// Their invite queue, from their invite, until `theirs` is known.
    #[serde(default)]
    pub their_invite: Option<Addr>,
    /// `mine` is made and its `QueueOffer` not sent yet.
    #[serde(default)]
    pub offer_pending: bool,
    /// We accepted their request; `ContactAccept` goes after our `QueueOffer`.
    #[serde(default)]
    pub accept_pending: bool,
    /// Where the relay wakes us for `mine` (ADR-012): every queue its own.
    #[serde(default)]
    pub push: Option<String>,
    /// This link's `Send` numbering, from a random start: one counter for
    /// every link would show the relay which belong together.
    #[serde(default)]
    pub next_client_id: u64,
    /// What their client said it reads (`Body::Understands`, ADR-025); 0
    /// until it says: they get plain `Text` and nothing to point at.
    #[serde(default)]
    pub understands: u16,
    /// What we have told them we read; below `proto::UNDERSTANDS` it goes
    /// with the next flush.
    #[serde(default)]
    pub told: u16,
    /// Edits, deletes and reactions waiting for a session (ADR-025).
    #[serde(default)]
    pub outbox: Vec<Body>,
    /// Receipts gathered for them, not sent yet (ADR-041).
    #[serde(default)]
    pub receipts: Receipts,
    /// One of our own devices, not a person (ADR-028): never shown as a contact.
    #[serde(default)]
    pub own: bool,
    /// Our person confirmed the link with this device: the same fingerprint
    /// on both screens.
    #[serde(default)]
    pub link_ok: bool,
    /// The other side confirmed it too (`DeviceLinked`).
    #[serde(default)]
    pub link_theirs: bool,
    /// ADR-030: the new device's proof that it joins us, from `DeviceLinked`.
    #[serde(default)]
    pub link_proof: Vec<u8>,
    /// Our other devices' queues for this contact (`OwnQueue`): copies of
    /// what we send them go there.
    #[serde(default)]
    pub siblings: Vec<(Ed25519Key, Addr)>,
    /// Our own devices told where this device reads this contact.
    #[serde(default)]
    pub siblings_told: Vec<Ed25519Key>,
    /// The number of our device list this contact last heard (`Devices`).
    #[serde(default)]
    pub devices_told: u64,
    /// On the primary: handed to our linked devices (`LinkedContact`), at
    /// the link or, for a contact made later, once it is complete; again
    /// when they tell a higher level (ADR-028, amendment of 2026-11-26).
    #[serde(default)]
    pub handed: bool,
    /// Their device list, signed by them, if they have more than one device.
    #[serde(default)]
    pub their_devices: Option<DeviceList>,
    /// For one device of theirs only, waiting for a session with it.
    #[serde(default)]
    pub device_outbox: Vec<(Ed25519Key, Body)>,
    /// Where each of their devices but the primary reads us.
    #[serde(default)]
    pub device_addrs: Vec<(Ed25519Key, Addr)>,
    /// ADR-064: the pinned-message register, in force even right after an
    /// unpin (its `target` is `None` then); nothing was ever pinned without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<Pin>,
    /// ADR-068: their status, the winning write; never kept with ours off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusWrite>,
    /// ADR-068: the key of our status they were last sent, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_sent: Option<(u64, Ed25519Key)>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub status_sent_at: u64,
    /// ADR-068: when our changed status goes to them if nothing else does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_due: Option<u64>,
    /// ADR-068: "Notify during do not disturb", ours alone, never sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dnd_notify: bool,
    /// ADR-091: keys, tags and waiting envelopes for nearby.
    #[serde(default, skip_serializing_if = "Near::is_empty")]
    pub near: Near,
    /// ADR-095: the LoRa radio with them.
    #[serde(default, skip_serializing_if = "Lora::is_empty")]
    pub lora: Lora,
    /// ADR-098: voice calls with them.
    #[serde(default, skip_serializing_if = "Choice::is_empty")]
    pub calls: Choice,
    /// ADR-107: video in them.
    #[serde(default, skip_serializing_if = "Choice::is_empty")]
    pub video: Choice,
    /// ADR-100: no voice messages. Stays in a backup: the settings do not,
    /// and who was told "on" must then hear "off".
    #[serde(default, skip_serializing_if = "Choice::is_empty")]
    pub no_voice: Choice,
    /// ADR-106, of a device of ours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silence_told: Option<SilenceTold>,
    /// ADR-095 amendment 1.
    #[serde(default, skip_serializing_if = "Turns::is_empty")]
    pub turns: Turns,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Msg {
    /// ADR-074 I17: losing a thread root cannot promote a reply to a post.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thread_only: bool,
    pub mine: bool,
    pub text: String,
    /// Unix seconds, local clock.
    pub at: u64,
    pub expires_at: Option<u64>,
    pub status: Status,
    /// A document instead of a text; `text` holds its name (ADR-017).
    #[serde(default)]
    pub file: Option<FileMsg>,
    /// A group poll. The message text holds the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
    /// ADR-066: a group event. The message text holds the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Event>,
    /// From the contact and not yet taken by `termchat recv` (ADR-024).
    /// Absent in older files: everything there counts as taken.
    #[serde(default)]
    pub unfetched: bool,
    /// A document given back unwritten, held for the next reader.
    #[serde(skip)]
    pub kept: bool,
    /// A group text received since ADR-033, still available to script readers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_unfetched: bool,
    /// A locally queued group text, as opposed to a copy from another device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_local: bool,
    #[serde(skip)]
    pub group_accepted_at: Option<std::time::Instant>,
    /// It went from phone to phone (ADR-091). Never saved: a chat on disk
    /// does not say when two people were in one place.
    #[serde(skip)]
    pub nearby: bool,
    /// It went over the LoRa radio (ADR-095). Never saved either.
    #[serde(skip)]
    pub radio: bool,
    /// Who wrote it, in a group (ADR-027); a chat has two sides and no need.
    #[serde(default)]
    pub author: Option<Ed25519Key>,
    /// The message's name on the wire (ADR-025), chosen by its author.
    /// `None`: older, a file or a system line; it cannot be pointed at.
    #[serde(default)]
    pub id: Option<u64>,
    /// ADR-074: the channel this row belongs to; zero is `#general`.
    #[serde(default, skip_serializing_if = "is_zero_channel")]
    pub channel: [u8; 16],
    /// The message this one answers; `theirs`: the contact's (ADR-025).
    #[serde(default)]
    pub reply_to: Option<Ref>,
    /// ADR-062: in a group, who wrote what `reply_to` names, bound when this
    /// message came; never sent. `None`: nothing to quote, or it was unclear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_author: Option<QuoteAuthor>,
    #[serde(default)]
    pub edited: bool,
    /// ADR-046, amendment 5: the place of a note's text among its edits.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub version: u64,
    /// Wiped by its author or a verified moderator action: the text is gone,
    /// a line stays.
    #[serde(default)]
    pub deleted: bool,
    /// ADR-042, amendment 5: the moderator or admin whose action wiped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_by: Option<Ed25519Key>,
    /// Our reaction and the contact's, as `proto::REACTIONS` indices.
    #[serde(default)]
    pub my_reaction: Option<u8>,
    #[serde(default)]
    pub their_reaction: Option<u8>,
    /// Changes from the contact `termchat recv` has not printed yet.
    #[serde(default)]
    pub changes: Changes,
    /// Ours: the contact's device has it (ADR-041).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivered: bool,
    /// Ours: the contact saw it; theirs: we said we did (ADR-041).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read: bool,
    /// ADR-059: written before the AI memory was last cleared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ai_before_clear: bool,
    /// ADR-077: a secret shown once; `text` holds only its line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub once: Option<Once>,
}

/// ADR-077: the line a secret shows in its chat.
pub const ONCE_SENT: &str = "Secret sent";
pub const ONCE_WAITING: &str = "Secret";
pub const ONCE_OPENED: &str = "Secret opened";
/// ADR-077: an unopened secret goes after a week.
pub const ONCE_TTL: u32 = 7 * 86_400;

/// ADR-077: ours until the relay takes it, theirs until it is opened.
#[derive(Clone, Serialize, Deserialize)]
pub enum Once {
    Held(String),
    Gone,
}

impl Drop for Once {
    fn drop(&mut self) {
        if let Once::Held(text) = self {
            text.zeroize();
        }
    }
}

impl Msg {
    /// ADR-077: the secret is wiped, the row keeps `line`.
    pub fn spend_once(&mut self, line: &str) -> Option<Zeroizing<String>> {
        let Some(Once::Held(text)) = &mut self.once else {
            return None;
        };
        let held = Zeroizing::new(std::mem::take(text));
        self.once = Some(Once::Gone);
        self.replace_text(line.into());
        Some(held)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Poll {
    pub(crate) options: Vec<String>,
    pub(crate) multi: bool,
    pub(crate) expires_in: Option<u32>,
    pub(crate) closed: bool,
    pub(crate) ballots: Vec<Ballot>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Ballot {
    pub member: Ed25519Key,
    pub device: Ed25519Key,
    pub seq: u64,
    pub choices: Vec<u8>,
}

impl Poll {
    pub(crate) fn new(options: Vec<String>, multi: bool, expires_in: Option<u32>) -> Self {
        Self {
            options,
            multi,
            expires_in,
            closed: false,
            ballots: Vec::new(),
        }
    }

    pub(crate) fn set_ballot(&mut self, ballot: Ballot) -> Result<bool, proto::Error> {
        proto::check_choices(&ballot.choices, self.options.len(), self.multi)?;
        if self.closed {
            return Ok(false);
        }
        if let Some(old) = self.ballots.iter_mut().find(|b| b.member == ballot.member) {
            if (ballot.seq, ballot.device) <= (old.seq, old.device) {
                return Ok(false);
            }
            old.choices.zeroize();
            *old = ballot;
        } else {
            self.ballots.push(ballot);
        }
        Ok(true)
    }
}

impl Drop for Poll {
    fn drop(&mut self) {
        self.options.zeroize();
        for ballot in &mut self.ballots {
            ballot.choices.zeroize();
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub(crate) starts_at: u64,
    pub(crate) duration: Option<u32>,
    pub(crate) place: Option<String>,
    pub(crate) expires_in: Option<u32>,
    pub(crate) changed: bool,
    pub(crate) cancelled: bool,
    pub(crate) change_seq: u64,
    pub(crate) change_device: Ed25519Key,
    pub(crate) rsvps: Vec<Rsvp>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Rsvp {
    pub member: Ed25519Key,
    pub device: Ed25519Key,
    pub seq: u64,
    pub answer: u8,
}

impl Event {
    pub(crate) fn new(
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
        expires_in: Option<u32>,
    ) -> Self {
        Self {
            starts_at,
            duration,
            place,
            expires_in,
            ..Default::default()
        }
    }

    pub(crate) fn set_rsvp(&mut self, rsvp: Rsvp) -> Result<bool, proto::Error> {
        proto::check_rsvp(rsvp.answer)?;
        if self.cancelled || rsvp.seq == 0 {
            return Ok(false);
        }
        if let Some(old) = self.rsvps.iter_mut().find(|r| r.member == rsvp.member) {
            if (rsvp.seq, rsvp.device) <= (old.seq, old.device) {
                return Ok(false);
            }
            *old = rsvp;
        } else {
            self.rsvps.push(rsvp);
        }
        Ok(true)
    }

    pub(crate) fn apply_change(
        &mut self,
        device: Ed25519Key,
        seq: u64,
        change: &EventUpdate,
    ) -> bool {
        if seq == 0 || (seq, device) <= (self.change_seq, self.change_device) {
            return false;
        }
        self.change_seq = seq;
        self.change_device = device;
        match change {
            EventUpdate::Time {
                starts_at,
                duration,
            } => {
                self.starts_at = *starts_at;
                self.duration = *duration;
                self.cancelled = false;
                self.changed = true;
            }
            EventUpdate::Cancel => self.cancelled = true,
        }
        true
    }
}

pub struct EventView {
    pub starts_at: u64,
    pub duration: Option<u32>,
    pub place: Option<String>,
    pub changed: bool,
    pub cancelled: bool,
    pub active: bool,
    pub going: Vec<EventAnswer>,
    pub maybe: Vec<EventAnswer>,
    pub cant_go: Vec<EventAnswer>,
    pub own_answer: u8,
    /// Seconds before the start our waiting reminder rings, if one waits.
    pub reminder: Option<u64>,
}

pub struct EventAnswer {
    pub name: String,
    pub key: Ed25519Key,
}

pub struct PollView {
    pub options: Vec<PollOption>,
    pub voters: usize,
    pub multi: bool,
    pub closed: bool,
    pub active: bool,
}

pub struct PollOption {
    pub text: String,
    pub voters: Vec<String>,
    /// Each voter's key, beside `voters`: the apps colour names by it.
    pub keys: Vec<Ed25519Key>,
    pub selected: bool,
}

/// ADR-045: one introduction, from where this device stands in it. Alice
/// introduces Bob to Carol.
#[derive(Clone, Serialize, Deserialize)]
pub struct Intro {
    pub id: u64,
    /// Unix seconds it began here; it goes after `INTRO_TTL`.
    pub at: u64,
    pub part: IntroPart,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum IntroPart {
    /// We are Alice: Carol was asked.
    Asking { bob: Ed25519Key, carol: Ed25519Key },
    /// We are Carol: Alice asks us to meet `bob`.
    Asked {
        alice: Ed25519Key,
        nickname: String,
        bob: Ed25519Key,
    },
    /// We are Carol and said yes: a request from `bob` with `code` is let in
    /// and accepted. `profile`: the incognito identity it is for; `sent`
    /// once the invite went to Alice.
    Granted {
        alice: Ed25519Key,
        bob: Ed25519Key,
        code: InviteCode,
        profile: Option<Ed25519Key>,
        sent: bool,
    },
    /// We are Bob: Alice passes on Carol's invite.
    Offered {
        alice: Ed25519Key,
        nickname: String,
        invite: String,
    },
}

/// ADR-041: what a receipt names, a text by its id or a whole document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seen {
    Message(u64),
    File(u32),
}

/// ADR-041: receipts gathered for one contact, sent together at `due`
/// (Unix seconds) or before our next message to them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Receipts {
    pub delivered: Vec<Seen>,
    pub read: Vec<Seen>,
    pub due: Option<u64>,
}

/// What happened to a message after it arrived, for `termchat recv`.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Changes {
    pub edit: bool,
    pub delete: bool,
    pub react: bool,
    /// Ours, marked by the contact's receipt (ADR-041).
    #[serde(default)]
    pub delivered: bool,
    #[serde(default)]
    pub read: bool,
}

/// What was said is wiped when a message goes: on lock, when its timer runs
/// out, and with every copy made to save it.
impl Drop for Msg {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

impl Drop for FileMsg {
    fn drop(&mut self) {
        self.name.zeroize();
        self.data.zeroize();
    }
}

/// ADR-099: what became of a received voice message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceMark {
    /// Not one; or one in the state file that nobody played, which its bytes
    /// tell.
    #[default]
    No,
    /// One in the spool, where its bytes are not at hand.
    New,
    Heard,
    /// Heard, and its sound made room for a newer document.
    Gone,
    /// ADR-100 amendment 2: it came although we take none, and was erased.
    /// With its bytes still here: from 0.98.0, a document without Play.
    Unwanted,
}

impl VoiceMark {
    fn is_no(&self) -> bool {
        *self == Self::No
    }
}

/// A document in a chat (ADR-017).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct FileMsg {
    pub id: u32,
    pub name: String,
    pub size: u32,
    /// Chunks sent so far, or received so far.
    pub done: u16,
    /// The bytes: ours until the last chunk is sent, theirs until saved or
    /// discarded. Base64 in the state file.
    #[serde(with = "b64_bytes")]
    pub data: Option<Vec<u8>>,
    /// ADR-043: offered, sent on request, its bytes in the spool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large: Option<Large>,
    /// ADR-044: received, and it starts with an image signature.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub picture: bool,
    /// ADR-102: received, and it starts like a book.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub book: bool,
    #[serde(default, skip_serializing_if = "VoiceMark::is_no")]
    pub voice: VoiceMark,
    /// ADR-097 amendment 2: ours, for a contact it can reach in a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry: Option<CarryDoc>,
    /// Theirs: the device it comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Ed25519Key>,
}

/// ADR-097 amendment 2: a document of ours that can go in a file.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CarryDoc {
    /// The spool file of a small one until it starts over the relay; a large
    /// one has its own (`Large`). Empty: its bytes are in `FileMsg::data`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub spool: String,
    /// Made when it first goes into a file; the contact has its key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<termchat_core::DocumentSession>,
    /// The envelope its key last went in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<u64>,
    /// The contact said they have that envelope.
    pub key_there: bool,
    /// When it last went into a file.
    pub at: u64,
}

/// ADR-097 amendment 2: the key of a document of theirs that is to come in a
/// file.
#[derive(Clone, Serialize, Deserialize)]
pub struct CarryKey {
    pub id: u32,
    pub name: String,
    pub size: u32,
    pub expires_in: Option<u32>,
    /// Base64.
    pub key: String,
}

impl Drop for CarryKey {
    fn drop(&mut self) {
        self.name.zeroize();
        self.key.zeroize();
    }
}

/// ADR-043: where a document sent on request stands.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Large {
    /// The spool file holds its bytes: the sender's copy until every part is
    /// acknowledged, the receiver's until saved or discarded.
    pub held: bool,
    /// The receiver asked for it.
    pub wanted: bool,
    /// Declined, cancelled, expired or broken; nothing more moves.
    pub stopped: bool,
    /// Receiver: stopped by the person, so no file brings it back either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declined: bool,
    /// Sender: parts the receiver confirmed.
    pub acked: u16,
    /// Sender: parts the relay took; a restart or a dropped link sends again
    /// from here (audit 2026-11-25, finding 4).
    #[serde(default)]
    pub accepted: u16,
    /// The spool file's name, random hex.
    pub spool: String,
}

impl FileMsg {
    /// A document of ours, under a new random id: its bytes in `data`, or
    /// in the spool for one sent on request (`large`, ADR-043).
    pub fn new(
        name: &str,
        size: u32,
        data: Option<Vec<u8>>,
        large: Option<Large>,
    ) -> Result<FileMsg, String> {
        let mut id = [0; 4];
        getrandom::fill(&mut id).map_err(|e| e.to_string())?;
        Ok(FileMsg {
            id: u32::from_le_bytes(id),
            name: name.to_string(),
            size,
            done: 0,
            picture: false,
            book: false,
            voice: Default::default(),
            data,
            large,
            carry: None,
            device: None,
        })
    }

    /// Lets its bytes go, wiped: `data = None` alone would leave them in memory.
    pub fn forget(&mut self) {
        self.data.zeroize();
        self.data = None;
    }

    pub fn complete(&self) -> bool {
        usize::from(self.done) == self.parts()
    }

    /// Chunks, or parts for a document sent on request.
    pub fn parts(&self) -> usize {
        match self.large {
            Some(_) => termchat_proto::large_chunks(self.size),
            None => termchat_proto::file_chunks(self.size),
        }
    }

    /// Its bytes are still on this device, in the state file or the spool.
    pub fn held(&self) -> bool {
        self.data.is_some() || self.spool().is_some()
    }

    /// The spool file its bytes are in.
    pub fn spool(&self) -> Option<&str> {
        match &self.large {
            Some(l) => l.held.then_some(&l.spool),
            None => (self.carry.as_ref()).map(|c| &c.spool),
        }
        .map(String::as_str)
        .filter(|s| !s.is_empty())
    }

    /// ADR-044: a received image that can be viewed now: whole and held.
    /// Bytes in the state file are checked here, so a file that came before
    /// this version counts too; a spooled one by the mark set on arrival.
    pub fn viewable(&self) -> bool {
        let image = match &self.data {
            Some(bytes) => crate::picture::is_image(bytes),
            None => self.picture,
        };
        image && self.complete() && self.held()
    }

    /// ADR-102: a received book that can be added now, checked as `viewable`.
    pub fn is_book(&self) -> bool {
        let book = match &self.data {
            Some(bytes) => crate::books::is_book(&self.name, bytes),
            None => self.book,
        };
        book && self.complete() && self.held()
    }

    /// ADR-099: the packets of a received voice message that can be played
    /// now: whole and held. Checked as for `viewable`.
    pub fn playable(&self) -> Option<usize> {
        let size = self.size as usize;
        let packets = match &self.data {
            _ if self.voice == VoiceMark::Unwanted => None,
            Some(bytes) => crate::voice_file::packets(bytes, size),
            None if self.voice == VoiceMark::No => None,
            None => crate::voice_file::packets_in(size),
        };
        packets.filter(|_| self.complete() && self.held())
    }

    /// ADR-100 amendment 2: a voice message that came although we take none
    /// loses its bytes. A spooled one goes with the next sweep of the spool.
    pub(crate) fn refuse_voice(&mut self) {
        self.voice = VoiceMark::Unwanted;
        self.forget();
        if let Some(l) = &mut self.large {
            l.held = false;
        }
    }

    /// ADR-043: an offer the receiver has not answered yet.
    pub fn offered(&self) -> bool {
        self.large.as_ref().is_some_and(|l| !l.wanted && !l.stopped)
    }

    /// One line for the chat: name, size and, while it travels, progress.
    pub fn label(&self) -> String {
        let size = size_text(self.size);
        let total = self.parts();
        match &self.large {
            _ if self.voice == VoiceMark::Unwanted && !self.held() => {
                "Voice message not taken".into()
            }
            Some(l) if l.stopped && !self.complete() => {
                format!("{} · {size} · not taken", self.name)
            }
            Some(_) if self.offered() => format!("{} · {size} · offered", self.name),
            _ if self.voice == VoiceMark::Gone => {
                format!("{} · {size} · no longer here", self.name)
            }
            _ if self.complete() => format!("{} · {size}", self.name),
            _ => format!("{} · {size} · {}/{total}", self.name, self.done),
        }
    }

    /// Chunk number `done`, the next one to send; `None` once all are out.
    pub fn next_chunk(&self, expires_in: Option<u32>) -> Option<Body> {
        let len = termchat_proto::chunk_len(self.size, self.done)?;
        let start = usize::from(self.done) * termchat_proto::FILE_CHUNK;
        Some(Body::File {
            id: self.id,
            name: self.name.clone(),
            size: self.size,
            index: self.done,
            expires_in,
            data: self.data.as_ref()?.get(start..start + len)?.to_vec(),
        })
    }
}

pub fn new_ai_key(keys: &[Ed25519Key]) -> Ed25519Key {
    loop {
        let mut key = [0; 32];
        if getrandom::fill(&mut key).is_err() {
            std::process::abort();
        }
        if key != crate::engine::NOTES_KEY && !keys.contains(&key) {
            return key;
        }
    }
}

/// An undo whose register held nothing survives a restart: `Some(None)` is
/// written `[null]`, not `null`, which reads back as no undo (audit
/// 2026-12-10 R4). A bare value or `null` from an older file reads as before.
mod undo {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        undo: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match undo {
            Some(before) => [before].serialize(s),
            None => s.serialize_none(),
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form<T> {
        New([Option<T>; 1]),
        Old(Option<T>),
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Ok(match Form::deserialize(d)? {
            Form::New([before]) => Some(before),
            Form::Old(old) => old.map(Some),
        })
    }
}

/// ADR-017: received files waiting to be saved or discarded, in total.
pub const MAX_UNSAVED: usize = 8 << 20;

impl Data {
    /// Rebuild `drawable_packs` after `emoji_packs` changed.
    pub fn refresh_packs(&mut self) {
        self.drawable_packs = crate::emoji::drawable(&self.emoji_packs);
        for g in 0..self.groups.len() {
            self.refresh_group_pack(g);
        }
    }

    /// ADR-069: rebuild what group `g` draws: its own pack if it still
    /// passes the check, in front of ours.
    // shortcut: each group with a pack holds its own copy of our packs (at
    // most 16 such groups, a few MB); look up group-then-ours instead if
    // memory on small phones becomes a problem (audit 2026-12-10 R9).
    pub fn refresh_group_pack(&mut self, g: usize) {
        let own = self.groups.get(g).and_then(|x| {
            let pack = x.pack.as_ref()?.pack.as_ref()?;
            crate::emoji::pack_valid(pack).then(|| pack.clone())
        });
        let Some(group) = self.groups.get_mut(g) else {
            return;
        };
        group.drawable = match own {
            Some(pack) => std::iter::once(pack)
                .chain(self.drawable_packs.iter().cloned())
                .collect(),
            None => Vec::new(),
        };
    }

    /// ADR-069: the packs group `g` draws with.
    pub fn packs_in_group(&self, g: usize) -> &[crate::emoji::Pack] {
        match self.groups.get(g) {
            Some(group) if !group.drawable.is_empty() => &group.drawable,
            _ => &self.drawable_packs,
        }
    }

    /// For a backup (audit 2026-11-25, finding 1): no conversation at all,
    /// in chats and groups, a pending request's held texts, drafts and
    /// unsent edits included.
    pub fn strip_conversations(&mut self) {
        for c in &mut self.contacts {
            c.messages.clear();
            c.hidden.clear();
            c.held_back = 0;
            c.unread = 0;
            c.draft.clear();
            c.later.clear();
            c.outbox.clear();
            c.device_outbox.clear();
            // Which documents arrived and when (audit 2026-11-30e, finding 6).
            c.acks_due.clear();
            c.carry_keys.clear();
            c.unreadable = 0;
            c.queue_lost_at = None;
            // ADR-091: this phone's keys, tags and envelopes.
            c.near = Near::default();
            c.lora = Lora::default();
            c.calls = Choice::default();
            c.video = Choice::default();
            c.turns = Turns::default();
            c.silence_told = None;
        }
        self.near_filler = None;
        for g in &mut self.groups {
            g.messages.clear();
            g.unread = 0;
            g.channel_unread.clear();
            g.draft.clear();
            g.channel_drafts.clear();
            g.later.clear();
            g.outbox.clear();
            g.reader_outbox.clear();
            g.modlog.clear();
            g.modlog_dropped = 0;
            // Audit 2026-12-21 C6: waiting ciphertext with the keys to read it,
            // and who reacted to what, are conversation too.
            g.early.clear();
            g.early_keys.clear();
            g.pending_keys.clear();
            g.reactions.clear();
            g.unreadable = 0;
            g.rollback_registers();
            g.channels_sent.clear();
            g.rules_sent.clear();
            let active: Vec<_> = g
                .channels
                .as_ref()
                .map(|w| w.channels.iter().map(|c| c.id).collect())
                .unwrap_or_default();
            g.channel_mutes
                .retain(|m| m.channel == proto::GENERAL_CHANNEL || active.contains(&m.channel));
            g.pack_undo = None;
        }
        // ADR-078: join codes never leave this device in a backup, and are
        // zeroized where they are dropped, here as everywhere.
        use zeroize::Zeroize;
        for c in &mut self.group_join_codes {
            c.code.zeroize();
        }
        self.group_join_codes.clear();
        self.group_code_issues.clear();
        self.join_admissions.clear();
        if let Some(j) = &mut self.joining {
            j.code.zeroize();
        }
        self.joining = None;
        self.undeleted.clear();
        // ADR-030 amendment 1: facts about this device alone.
        self.synced_at.clear();
        self.books_off.clear();
        self.silence = Silence::default();
        self.away = None;
        self.read_envelopes.clear();
        for ai in &mut self.ai_contacts {
            ai.key = None;
        }
        self.forget_push();
    }

    /// ADR-086: push endpoints belong to this device's distributor, not to
    /// the account; a backup or a restore carries none.
    pub fn forget_push(&mut self) {
        self.push = None;
        self.profiles.iter_mut().for_each(|p| p.push = None);
        self.contacts.iter_mut().for_each(|c| c.push = None);
        self.groups.iter_mut().for_each(|g| g.push = None);
    }

    /// ADR-087: a restore keeps what it can prove. Linked devices go: the
    /// primary signs a list of itself alone, newer than any list contacts
    /// saw, also when the same backup comes back twice. Codes given out stop
    /// working. Each group waits for a newer roster or the user's Resume.
    pub fn reset_after_restore(&mut self, core: &mut termchat_core::Client) -> Result<(), String> {
        let me = core.identity();
        // By the clock, 2^32 ahead of it: past what a restore before 0.98.1
        // signed. Only a clock behind the backup counts on from its number.
        let no = (self.devices.as_ref().map_or(0, |l| l.no))
            .checked_add(1 << 16)
            .ok_or("the device list number ran out")?
            .max((crate::engine::now() << 16) + (1 << 32));
        let mut list = DeviceList {
            identity: me.ed25519,
            no,
            devices: vec![proto::Device {
                ed25519: me.ed25519,
                curve25519: me.curve25519,
                proof: core.device_proof(&me.ed25519),
            }],
            signature: [0; 64],
        };
        list.signature = core.sign_devices(&list).map_err(|e| e.to_string())?;
        self.contacts.retain_mut(|c| {
            if c.own {
                core.remove_contact(&c.key);
            }
            c.siblings.clear();
            c.siblings_told.clear();
            // The next connection writes to them at once: they take the new
            // list and leave the session that is gone (F-Droid review 2026-12-27).
            if c.understands > 0 {
                c.told = 0;
            }
            !c.own
        });
        self.device_labels.clear();
        self.link_code = None;
        self.invites.once.clear();
        self.intros
            .retain(|i| !matches!(i.part, IntroPart::Granted { .. }));
        // As `revoke_invites`: an incognito identity waiting for its code goes.
        self.profiles.retain_mut(|p| {
            if p.code.is_some() {
                p.state.zeroize();
            }
            p.code.is_none()
        });
        self.stale_keys = true;
        // Amendment 3: the relay may hold a newer fallback key as well.
        (self.fallback_since, self.old_fallback_since) = (None, None);
        for p in &mut self.profiles {
            p.stale_keys = true;
            (p.fallback_since, p.old_fallback_since) = (None, None);
        }
        for c in &mut self.group_join_codes {
            c.code.zeroize();
        }
        self.group_join_codes.clear();
        self.join_admissions.clear();
        for g in self.groups.iter_mut().filter(|g| !g.left) {
            g.restore_hold = true;
            g.stale_keys = g.reader.as_ref().map(|r| r.recv_id);
            // Our dropped devices leave with the move on Resume; a list of
            // ours older than this one is never taken again.
            let ours = (g.member_devices.iter())
                .filter(|(m, ..)| *m == me.ed25519)
                .flat_map(|(_, _, readers)| readers.iter().map(|(k, _)| *k));
            g.pending_removals.extend(ours);
            g.member_devices.retain(|(m, ..)| *m != me.ed25519);
            g.member_devices
                .push((me.ed25519, list.clone(), Vec::new()));
            // Without a session of ours the core takes no member's key, and
            // one may come over a chat before the group's own link is up.
            if core.group_start(g.id, crate::engine::now()).is_ok() {
                g.session_started();
            }
            g.messages.push(Msg {
                text: RESTORE_HOLD_LINE.into(),
                at: crate::engine::now(),
                status: Status::System,
                file: None,
                poll: None,
                event: None,
                once: None,
                ..Default::default()
            });
        }
        self.devices = Some(list);
        self.changed_since_backup = false;
        Ok(())
    }

    /// One received chunk for contact `i` (ADR-017): in order, one file per
    /// device of theirs at a time. `true` once the file is whole.
    pub fn take_chunk(&mut self, i: usize, device: Ed25519Key, chunk: Body, at: u64) -> bool {
        let from = (None, device);
        let need = (self.contacts.get(i)).map_or(0, |c| takes(&c.messages, from, &chunk));
        let unsaved = self.make_room(need);
        match self.contacts.get_mut(i) {
            Some(c) => take_into(
                &mut c.messages,
                from,
                unsaved,
                proto::GENERAL_CHANNEL,
                chunk,
                at,
            ),
            None => false,
        }
    }

    /// One chunk in group `g` from member `author`'s `device` (ADR-027 amendment).
    /// `channel` is the one chunk zero named (ADR-075), if wrapped.
    pub fn take_group_chunk(
        &mut self,
        g: usize,
        (author, device): (Ed25519Key, Ed25519Key),
        channel: Option<[u8; 16]>,
        chunk: Body,
        at: u64,
    ) -> bool {
        let from = (Some(author), device);
        let need = (self.groups.get(g)).map_or(0, |g| takes(&g.messages, from, &chunk));
        let unsaved = self.make_room(need);
        match self.groups.get_mut(g) {
            Some(group) => take_into(
                &mut group.messages,
                from,
                unsaved,
                channel.unwrap_or(proto::GENERAL_CHANNEL),
                chunk,
                at,
            ),
            None => false,
        }
    }

    /// ADR-099: before a piece that takes `need` bytes is dropped for want of
    /// room, the oldest voice messages already heard lose their sound, if
    /// that is enough. Returns the bytes held then.
    fn make_room(&mut self, need: usize) -> usize {
        let mut unsaved = self.unsaved();
        if need == 0 || unsaved + need <= MAX_UNSAVED {
            return unsaved;
        }
        let chats = self.contacts.iter_mut().flat_map(|c| &mut c.messages);
        let groups = self.groups.iter_mut().flat_map(|g| &mut g.messages);
        let sound = |m: &Msg| {
            let f = m.file.as_ref().filter(|f| f.voice == VoiceMark::Heard)?;
            Some(f.data.as_ref()?.len())
        };
        let mut heard: Vec<_> = (chats.chain(groups))
            .filter_map(|m| Some((sound(m)?, m)))
            .collect();
        let most: usize = heard.iter().map(|(len, _)| len).sum();
        if unsaved + need > MAX_UNSAVED + most {
            return unsaved;
        }
        heard.sort_by_key(|(_, m)| m.at);
        for (len, m) in heard {
            if unsaved + need <= MAX_UNSAVED {
                break;
            }
            unsaved -= len;
            // As for a discarded one: nothing is left to write.
            (m.unfetched, m.kept) = (false, false);
            if let Some(f) = &mut m.file {
                f.forget();
                f.voice = VoiceMark::Gone;
            }
        }
        unsaved
    }

    /// Bytes of received files not saved or discarded yet, chats and groups.
    fn unsaved(&self) -> usize {
        let chats = self.contacts.iter().flat_map(|c| &c.messages);
        let groups = self.groups.iter().flat_map(|g| &g.messages);
        chats
            .chain(groups)
            .filter(|m| !m.mine)
            .filter_map(|m| m.file.as_ref()?.data.as_ref())
            .map(Vec::len)
            .sum()
    }

    /// ADR-043: bytes of received documents in the spool, asked for and not
    /// saved or discarded yet, counted at their full size.
    pub fn spooled_theirs(&self) -> usize {
        self.contacts
            .iter()
            .flat_map(|c| &c.messages)
            .filter(|m| !m.mine)
            .filter_map(|m| m.file.as_ref())
            .filter(|f| f.large.as_ref().is_some_and(|l| l.held))
            .map(|f| f.size as usize)
            .sum()
    }

    /// Spool files a message still holds bytes in (ADR-043).
    pub fn spool_names(&self) -> BTreeSet<String> {
        self.contacts
            .iter()
            .flat_map(|c| &c.messages)
            .filter_map(|m| m.file.as_ref()?.spool())
            .map(String::from)
            .collect()
    }
}

/// Who sends a document: its author, in a group, and the device. Two devices
/// of one person may send at once.
type From = (Option<Ed25519Key>, Ed25519Key);

/// The document of `author`'s `device` that is not whole yet.
fn coming(msgs: &[Msg], (author, device): From) -> Option<usize> {
    // `None`: it began in a version before 0.104.2.
    let theirs = |f: &FileMsg| f.device.is_none_or(|d| d == device);
    let open = |f: &FileMsg| f.data.is_some() && !f.complete() && theirs(f);
    msgs.iter()
        .rposition(|m| !m.mine && m.author == author && m.file.as_ref().is_some_and(open))
}

/// The room `take_into` needs for `chunk`; 0 for one it will not take.
fn takes(msgs: &[Msg], from: From, chunk: &Body) -> usize {
    let Body::File {
        id,
        name,
        size,
        index,
        data,
        ..
    } = chunk
    else {
        return 0;
    };
    let open = coming(msgs, from);
    let mut freed = 0;
    if let Some(f) = open.and_then(|m| msgs[m].file.as_ref()) {
        if (f.id, &f.name, f.size, f.done) == (*id, name, *size, *index) {
            return data.len();
        }
        freed = f.data.as_ref().map_or(0, Vec::len);
    }
    let here = |(n, m): (usize, &Msg)| {
        Some(n) != open && !m.mine && m.file.as_ref().is_some_and(|f| f.id == *id)
    };
    match index {
        0 if !msgs.iter().enumerate().any(here) => (*size as usize).saturating_sub(freed),
        _ => 0,
    }
}

/// A chunk into `msgs`: the file it continues, or a new one at index 0.
/// `true` once the file is whole.
fn take_into(
    msgs: &mut Vec<Msg>,
    from: From,
    mut unsaved: usize,
    channel: [u8; 16],
    chunk: Body,
    at: u64,
) -> bool {
    let Body::File {
        id,
        name,
        size,
        index,
        expires_in,
        mut data,
    } = chunk
    else {
        return false;
    };
    let note = |text: String, channel: [u8; 16]| Msg {
        mine: false,
        text,
        at,
        expires_at: None,
        status: Status::System,
        file: None,
        poll: None,
        event: None,
        channel,
        unfetched: false,
        once: None,
        ..Default::default()
    };
    let too_many =
        |name: &str| format!("{name} was dropped: too many unsaved files, save or discard some");
    if let Some(m) = coming(msgs, from) {
        if let Some(f) = msgs[m].file.as_mut()
            && (f.id, &f.name, f.size, f.done) == (id, &name, size, index)
            && let Some(bytes) = f.data.as_mut()
        {
            // Checked when it began, but others came since.
            if unsaved + data.len() > MAX_UNSAVED {
                let channel = msgs[m].channel;
                msgs.remove(m);
                msgs.push(note(too_many(&name), channel));
                return false;
            }
            // Room for all of it, once: growing would leave copies behind.
            let whole = size as usize;
            if bytes.capacity() < whole {
                let mut all = Vec::with_capacity(whole);
                all.extend_from_slice(bytes);
                bytes.zeroize();
                *bytes = all;
            }
            bytes.extend_from_slice(&data);
            data.zeroize();
            f.done += 1;
            return f.complete();
        }
        let broken_channel = msgs[m].channel;
        let broken = msgs.remove(m);
        // Its bytes are free again: the same file may be starting over.
        let freed = broken.file.as_ref().and_then(|f| f.data.as_ref());
        unsaved -= freed.map_or(0, Vec::len);
        let broken = &broken.text;
        msgs.push(note(
            format!("{broken} did not arrive whole"),
            broken_channel,
        ));
    }
    if index != 0 {
        return false;
    }
    // Review 2026-11-29: ids are random, so a reused one is a sender's doing;
    // Save, View and Discard find a document by its id alone (`file_row`).
    if msgs
        .iter()
        .any(|m| !m.mine && m.file.as_ref().is_some_and(|f| f.id == id))
    {
        return false;
    }
    if unsaved + size as usize > MAX_UNSAVED {
        msgs.push(note(too_many(&name), channel));
        return false;
    }
    let file = FileMsg {
        id,
        name: name.clone(),
        size,
        done: 1,
        data: Some(data),
        large: None,
        picture: false,
        book: false,
        voice: Default::default(),
        carry: None,
        device: Some(from.1),
    };
    let whole = file.complete();
    msgs.push(Msg {
        mine: false,
        text: name,
        at,
        expires_at: expires_in.map(|s| at + u64::from(s)),
        status: Status::Received,
        file: Some(file),
        poll: None,
        event: None,
        author: from.0,
        channel,
        unfetched: true,
        once: None,
        ..Default::default()
    });
    whole
}

/// Creates `name` in `dir`, or `name (1)`, `name (2)`... if taken, mode 0600,
/// and writes `bytes` (ADR-017). Never overwrites anything.
pub fn save_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let (path, file) = create_new(dir, name)?;
    write_new(&path, file, bytes)?;
    Ok(path)
}

/// The same, still empty.
pub(crate) fn create_new(dir: &Path, name: &str) -> io::Result<(PathBuf, fs::File)> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    for n in 0..100 {
        let path = dir.join(match n {
            0 => name.to_string(),
            n => format!("{stem} ({n}){ext}"),
        });
        match open_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

/// The same exclusive write for a full path from a native save dialog.
pub fn save_new_at(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_new(path, open_new(path)?, bytes)
}

pub(crate) fn open_new(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)
}

fn write_new(path: &Path, mut file: fs::File, bytes: &[u8]) -> io::Result<()> {
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

mod b64_bytes {
    use super::{B64, Engine};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(b) => s.serialize_some(&B64.encode(b)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|t| B64.decode(t).map_err(D::Error::custom))
            .transpose()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    /// Waiting for a session with the contact.
    #[default]
    Queued,
    Sending(u64),
    /// Accepted by the relay.
    Sent,
    Failed(String),
    Received,
    /// A notice from the app, not from the contact.
    System,
}

impl Invites {
    /// Whether a stranger's request may in; spends a one-time code.
    pub fn admit(&mut self, body: &Body) -> bool {
        let code = match body {
            Body::ContactRequestV2 { code, .. } => code,
            // Invites without a code (before ADR-013) are refused since
            // ADR-023, so a request without one is never genuine; let in, it
            // would get past a renewed public invite.
            _ => return false,
        };
        // Every code is compared, so the time does not tell which one matched.
        let mut hit = None;
        for (i, c) in self.once.iter().enumerate() {
            if bool::from(c.ct_eq(code)) {
                hit = Some(i);
            }
        }
        let public = self.public.is_some_and(|c| bool::from(c.ct_eq(code)));
        if let Some(i) = hit {
            self.once.remove(i);
        }
        hit.is_some() || public
    }
}

impl Data {
    /// How many contacts are people: our own devices (ADR-028) are kept
    /// after them, so the first `people()` are the ones to show.
    pub fn people(&self) -> usize {
        self.contacts.iter().take_while(|c| !c.own).count()
    }

    /// Adds a person before Notes and our own devices; their index.
    pub fn push_person(&mut self, c: Contact) -> usize {
        let at = self
            .contacts
            .iter()
            .take_while(|c| !c.own && !c.notes)
            .count();
        self.contacts.insert(at, c);
        at
    }

    /// JSON for the state file, without chats marked "no history". Zeroized
    /// on drop: it holds the whole history in the clear.
    /// `states` are the incognito profiles' exported keys, in order.
    pub fn to_json(
        &self,
        states: &[Zeroizing<String>],
    ) -> Result<Zeroizing<String>, termchat_core::Error> {
        let mut copy = self.clone();
        for c in copy.contacts.iter_mut().filter(|c| c.no_history) {
            c.messages.clear();
            c.hidden.clear();
            c.draft.clear();
            c.later.clear();
            // They name documents.
            c.carry_keys.clear();
            // Waiting edits and copies are history too (audit 2026-12-20,
            // finding 2); what keeps the link working stays.
            c.outbox.retain(|b| !chat_content(b));
            c.device_outbox.retain(|(_, b)| !chat_content(b));
        }
        for (p, state) in copy.profiles.iter_mut().zip(states) {
            p.state.clone_from(state);
        }
        let json = termchat_core::to_json(&copy).and_then(termchat_core::json_string);
        copy.profiles.iter_mut().for_each(|p| p.state.zeroize());
        json
    }

    /// ADR-051 amendment 1, addition (audit 2026-11-30 G2): a received
    /// `secret CODE VALUE` kept by a version before it loses its value, as
    /// one received now does. Not Notes, not groups. Whether any did.
    pub fn redact_secrets(&mut self) -> bool {
        let mut any = false;
        for c in self.contacts.iter_mut().filter(|c| !c.notes) {
            for m in c.messages.iter_mut().filter(|m| !m.mine) {
                if secret_answer(&m.text).is_some() {
                    m.replace_text("secret received".into());
                    any = true;
                }
            }
        }
        any
    }

    /// After a restart, sends that were in flight have no transport to confirm them.
    /// Reads states of 0.70.0 and later; what an older one kept differently is lost.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let mut data: Self = serde_json::from_str(json)?;
        // ADR-074: unread rows and the one draft of an older state belong
        // to `#general`; the group's total is kept as before.
        for g in &mut data.groups {
            if g.unread > 0 && g.channel_unread.is_empty() {
                g.channel_unread.push((proto::GENERAL_CHANNEL, g.unread));
            }
            g.clear_colliding_reactions();
        }
        // Audit 2026-12-23, finding 1: parts given to a link that never came up
        // are gone with it, and nothing says which. The document starts over;
        // the receiver drops the piece it has.
        let chats = data.contacts.iter_mut().flat_map(|c| &mut c.messages);
        let groups = data.groups.iter_mut().flat_map(|g| &mut g.messages);
        for m in chats.chain(groups).filter(|m| m.mine) {
            if let (Status::Queued, Some(f)) = (&m.status, m.file.as_mut())
                && f.large.is_none()
            {
                f.done = 0;
            }
        }
        let contacts = data.contacts.iter_mut().flat_map(|c| {
            // ADR-091: a kept envelope goes on by itself. One saved right
            // before its message was marked must not go twice.
            for k in &c.near.kept {
                let row = c.messages.iter_mut().find(|m| m.mine && m.id == k.msg);
                if let Some(m) = row.filter(|m| k.msg.is_some() && m.status == Status::Queued) {
                    m.status = match k.relayed {
                        true => Status::Sent,
                        false => Status::Sending(k.client_id),
                    };
                }
            }
            let kept: BTreeSet<u64> = (c.near.kept.iter().filter(|k| !k.relayed))
                .map(|k| k.client_id)
                .collect();
            let goes_on = move |m: &&mut Msg| match m.status {
                Status::Sending(id) => !kept.contains(&id),
                _ => true,
            };
            c.messages.iter_mut().filter(goes_on)
        });
        let groups = data.groups.iter_mut().flat_map(|g| &mut g.messages);
        for m in contacts.chain(groups) {
            if matches!(m.status, Status::Sending(_)) {
                m.status = Status::Failed("not confirmed before exit".into());
            }
        }
        Ok(data)
    }
}

/// `$TERMCHAT_HOME`, else `~/.termchat`.
pub fn home() -> PathBuf {
    if let Some(dir) = std::env::var_os("TERMCHAT_HOME") {
        return dir.into();
    }
    std::env::home_dir().unwrap_or_default().join(".termchat")
}

/// `~/x` to the home folder; other paths as typed.
pub fn expand(path: &str) -> PathBuf {
    match path.trim().strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => path.trim().into(),
    }
}

/// Why a file a person picked cannot be read.
pub(crate) fn unreadable(e: io::Error) -> String {
    match e.raw_os_error() {
        // macOS: a file kept only in iCloud ("dataless") is not on this Mac.
        Some(11) if cfg!(target_os = "macos") => {
            "this file is in iCloud, not on this Mac: download it in Finder first".into()
        }
        _ => format!("cannot read: {e}"),
    }
}

/// A document to send (ADR-017): its name and bytes, at most 1 MiB. The
/// size is checked before reading, so a huge file is never loaded.
pub fn read_document(path: &Path) -> Result<(String, Vec<u8>), String> {
    let meta = fs::metadata(path).map_err(|e| format!("cannot read: {e}"))?;
    if !meta.is_file() || meta.len() > u64::from(termchat_proto::MAX_LARGE_FILE_BYTES) {
        return Err("pick a file of at most 25 MiB".into());
    }
    let bytes = fs::read(path).map_err(unreadable)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    Ok((name.ok_or("pick a file, not a folder")?, bytes))
}

/// Whether `a` and `b` name one file. On unix two existing paths compare as
/// the same inode (links, `..`, case on a case-insensitive disk); otherwise
/// by canonical folder and name.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    if let (Ok(x), Ok(y)) = (fs::metadata(a), fs::metadata(b)) {
        use std::os::unix::fs::MetadataExt;
        return (x.dev(), x.ino()) == (y.dev(), y.ino());
    }
    let full = |p: &Path| {
        let dir = p.parent().filter(|d| !d.as_os_str().is_empty());
        Some(
            dir.unwrap_or(Path::new("."))
                .canonicalize()
                .ok()?
                .join(p.file_name()?),
        )
    };
    full(a).is_some_and(|x| Some(x) == full(b))
}

/// Temp file, fsync, rename: a crash leaves either the old or the new state.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_landed(path, |f| f.write_all(bytes))?
}

/// As [`write_atomic`], telling the two failures apart (audit 2026-12-24,
/// finding 1). Outer error: `path` is as it was. Inner: the new bytes are in
/// place, but may not outlive a power cut.
pub(crate) fn write_landed(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<io::Result<()>> {
    // A backup may go to a folder others can write to: the temp file is new
    // and ours (`create_new`, so a planted link is never written through),
    // and nothing else there is touched (audit 2026-11-30 G1).
    // The folder first: a file in its place must fail here, not look like
    // a taken temp name below (audit 2026-12-06b, finding 5).
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let (tmp, mut file) = loop {
        let tmp = tmp_of(path, getrandom::u64().map_err(io::Error::other)?);
        match create_private(&tmp, true) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            opened => break (tmp, opened?),
        }
    };
    let written = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    #[cfg(test)]
    if DIR_SYNC_FAILS.get() {
        return Ok(Err(io::Error::other("test: directory sync")));
    }
    // The rename itself lives in the directory entry; flush that too.
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        return Ok(fs::File::open(dir).and_then(|d| d.sync_all()));
    }
    Ok(Ok(()))
}

#[cfg(test)]
thread_local! {
    /// Writes of this thread land, and then the directory does not sync.
    pub(crate) static DIR_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `.tc-<16 hex>.tmp` beside `path`: never a name the user's own files
/// have, and short, so any name the folder takes has room for it
/// (audit 2026-11-30d, finding 8).
fn tmp_of(path: &Path, n: u64) -> PathBuf {
    path.with_file_name(format!(".tc-{n:016x}.tmp"))
}

fn tmp_name(n: &str) -> bool {
    n.strip_prefix(".tc-")
        .and_then(|r| r.strip_suffix(".tmp"))
        .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Temp files of `write_atomic` a crash left beside `path`.
fn tmps_of(path: &Path) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    fs::read_dir(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    })
    .into_iter()
    .flatten()
    .flatten()
    .filter(|e| tmp_name(&e.file_name().to_string_lossy()))
    .map(|e| e.path())
    .collect()
}

/// Creates `dir` and its parents with mode 0700.
pub(crate) fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Opens `path` for writing with mode 0600, creating it and its folder
/// (0700) if needed. `new`: fail if anything is there, a link included.
pub(crate) fn create_private(path: &Path, new: bool) -> io::Result<fs::File> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let mut opts = OpenOptions::new();
    match new {
        true => opts.write(true).create_new(true),
        false => opts.write(true).create(true).truncate(true),
    };
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)
}

/// Takes the lock that keeps a second client off the same state: two would
/// each advance the Olm sessions and overwrite each other (ADR-018). Held
/// until the file is dropped or the process ends. `None`: another client has
/// it. The empty `lock` file stays, so a wiped folder still looks like a
/// fresh install that has been started once.
pub fn lock(state: &Path) -> io::Result<Option<fs::File>> {
    let file = create_private(&state.with_file_name("lock"), false)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// What a message would carry when forwarded to another chat.
pub enum Forward {
    Text(String),
    /// A received document still held here, before it is saved.
    File(String, Vec<u8>),
}

/// The reactions to one message by kind, each kind once in the order it
/// first came, with who chose it: every app draws them so.
pub fn reaction_buckets(items: &[(Ed25519Key, u8)]) -> Vec<(u8, Vec<Ed25519Key>)> {
    let mut out: Vec<(u8, Vec<Ed25519Key>)> = Vec::new();
    for &(k, r) in items {
        match out.iter_mut().find(|(x, _)| *x == r) {
            Some((_, who)) => who.push(k),
            None => out.push((r, vec![k])),
        }
    }
    out
}

/// ADR-032: a question from `termchat ask` or `termchat mcp`, with the two
/// exact replies that answer it.
pub fn approval_question(question: &str, code: &str) -> String {
    format!("{question}\n\nTo approve, send: yes {code}\nTo decline, send: no {code}")
}

/// ADR-032 amendment 1: the two replies `text` offers, if it ends as
/// `approval_question` makes it; the apps put them on two buttons.
pub fn approval_answers(text: &str) -> Option<[String; 2]> {
    let mut lines = text.lines().rev();
    let no = lines.next()?.strip_prefix("To decline, send: ")?;
    let yes = lines.next()?.strip_prefix("To approve, send: ")?;
    let code = yes.strip_prefix("yes ")?;
    let ok = no.strip_prefix("no ") == Some(code)
        && code.len() == 16
        && code.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| [yes.to_string(), no.to_string()])
}

/// ADR-051: the longest value `ask-secret` takes, in bytes.
pub const MAX_SECRET_BYTES: usize = 1024;

/// ADR-051: a question from `termchat ask-secret`, with the two exact replies.
pub fn secret_question(question: &str, code: &str) -> String {
    format!(
        "{question}\n\ntermchat.app 0.44 or later keeps no copy of the value once sent.\n\
         To answer, send: secret {code} YOUR-VALUE\nTo decline, send: no {code}"
    )
}

/// ADR-051: the code of a secret question, if `text` ends as
/// `secret_question` makes it; the apps offer Send secret under it.
pub fn secret_request(text: &str) -> Option<String> {
    let mut lines = text.lines().rev();
    let no = lines.next()?.strip_prefix("To decline, send: no ")?;
    let answer = lines.next()?.strip_prefix("To answer, send: secret ")?;
    let code = answer.strip_suffix(" YOUR-VALUE")?;
    let ok = no == code && code.len() == 16 && code.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| code.to_string())
}

/// ADR-051: `secret CODE VALUE`, the word and the 16 hex digits of the code
/// in any case: the code and the value, which is everything after the second
/// space, 1 to `MAX_SECRET_BYTES` bytes and no line break.
pub fn secret_answer(text: &str) -> Option<(&str, &str)> {
    let (word, rest) = text.split_once(' ')?;
    let (code, value) = rest.split_once(' ')?;
    // The code's own shape too: "secret plans tonight" is a chat line.
    let ok = word.eq_ignore_ascii_case("secret")
        && code.len() == 16
        && code.bytes().all(|b| b.is_ascii_hexdigit())
        && !value.is_empty()
        && value.len() <= MAX_SECRET_BYTES
        && !value.contains(['\n', '\r']);
    ok.then_some((code, value))
}

/// A document's size as every app shows it: B, then KB rounded up, then MB.
pub fn size_text(n: u32) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1 << 20 => format!("{} KB", n.div_ceil(1024)),
        n => format!("{:.1} MB", f64::from(n) / f64::from(1u32 << 20)),
    }
}

/// ADR-062: who wrote a quoted group message, as seen here.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum QuoteAuthor {
    Mine,
    Member(Ed25519Key),
}

impl QuoteAuthor {
    /// The identity key it names: ours for `Mine`.
    pub fn key(&self, own: &Ed25519Key) -> Ed25519Key {
        match self {
            QuoteAuthor::Mine => *own,
            QuoteAuthor::Member(key) => *key,
        }
    }
}

/// ADR-064: the pinned-message register of a chat or a group. One
/// last-writer-wins write: the pinned message, or `target: None` after an
/// unpin; the register itself stays for the ordering.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Pin {
    /// The sender's clock when it was written, Unix seconds; orders writes.
    pub at: u64,
    /// Who wrote it.
    pub by: QuoteAuthor,
    /// The message, as its id and its author; `None` after an unpin.
    pub target: Option<(u64, QuoteAuthor)>,
}

impl Pin {
    /// ADR-064, section 4: whether this write replaces the register `old`.
    /// The larger `at` wins; on a tie the larger author key, then a pin over
    /// an unpin, then the larger target id and target author. `own` resolves
    /// `QuoteAuthor::Mine`.
    pub fn beats(&self, old: Option<&Pin>, own: &Ed25519Key) -> bool {
        let Some(old) = old else { return true };
        if self.at != old.at {
            return self.at > old.at;
        }
        let (new_by, old_by) = (self.by.key(own), old.by.key(own));
        if new_by != old_by {
            return new_by > old_by;
        }
        match (self.target, old.target) {
            (Some((new_id, new_author)), Some((old_id, old_author))) => {
                (new_id, new_author.key(own)) > (old_id, old_author.key(own))
            }
            (Some(_), None) => true,
            _ => false,
        }
    }
}

/// Writes `new` into the register if it wins: whether anything changed.
pub fn apply_pin(slot: &mut Option<Pin>, new: Pin, own: &Ed25519Key) -> bool {
    if new.beats(slot.as_ref(), own) {
        *slot = Some(new);
        true
    } else {
        false
    }
}

impl Msg {
    /// ADR-064: whether this message is the pin target `(id, author)`, by id
    /// and side. Ours answer to `Mine` alone, whatever the key was.
    pub fn is_pin_target(&self, id: u64, author: QuoteAuthor) -> bool {
        if self.id != Some(id) || self.deleted {
            return false;
        }
        match author {
            QuoteAuthor::Mine => self.mine,
            QuoteAuthor::Member(key) => !self.mine && self.author.is_none_or(|a| a == key),
        }
    }
}

/// The row of the pin's target in `msgs`: the bar is drawn only while the
/// message is here and not deleted (ADR-064, section 5).
pub fn pinned_row(msgs: &[Msg], pin: &Pin) -> Option<usize> {
    let (id, author) = pin.target?;
    msgs.iter().position(|m| m.is_pin_target(id, author))
}

impl Msg {
    fn quote_author(&self) -> Option<QuoteAuthor> {
        match self.mine {
            true => Some(QuoteAuthor::Mine),
            false => self.author.map(QuoteAuthor::Member),
        }
    }

    /// ADR-062: `q` is what this group message quotes: the id and the author
    /// bound on arrival. A copy of the id by someone else never matches.
    /// A deleted `q` still matches: its thread stays, its quote shows it gone.
    pub fn quotes_in_group(&self, q: &Msg) -> bool {
        self.reply_to.is_some_and(|r| q.id == Some(r.id))
            && self.reply_author.is_some()
            && q.quote_author() == self.reply_author
    }
}

/// The one row named `id` in `before`; none when there is none or more
/// than one. A deleted one counts: its thread stays.
pub fn quote_row(before: &[Msg], id: u64) -> Option<usize> {
    let mut hits = before.iter().enumerate().filter(|(_, q)| q.id == Some(id));
    match (hits.next(), hits.next()) {
        (Some((row, _)), None) => Some(row),
        _ => None,
    }
}

/// ADR-062: the author of the one message named `id` in `before`; none when
/// there is none or more than one. A deleted one counts: its thread stays.
pub fn bind_quote(before: &[Msg], id: u64) -> Option<QuoteAuthor> {
    quote_row(before, id).and_then(|row| before[row].quote_author())
}

/// ADR-062: binds every unbound quote of a group's history, each against
/// the messages before it.
pub fn bind_quotes(msgs: &mut [Msg]) {
    for row in 0..msgs.len() {
        if let Some(r) = msgs[row]
            .reply_to
            .filter(|_| msgs[row].reply_author.is_none())
        {
            msgs[row].reply_author = bind_quote(&msgs[..row], r.id);
        }
    }
}

/// Names a message across time: rows move as older messages expire, so a
/// dialog or a draft that acts on one later keeps this, not its row.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct MsgKey {
    pub id: Option<u64>,
    pub mine: bool,
    pub at: u64,
    /// In a group two members may pick one id in one second (ADR-062;
    /// audit 2026-12-07, finding 4).
    pub author: Option<Ed25519Key>,
}

impl MsgKey {
    pub fn of(m: &Msg) -> MsgKey {
        MsgKey {
            id: m.id,
            mine: m.mine,
            at: m.at,
            author: m.author,
        }
    }

    /// Its row in `msgs` now, if it is still there.
    pub fn row(self, msgs: &[Msg]) -> Option<usize> {
        msgs.iter().position(|m| MsgKey::of(m) == self)
    }
}

impl Msg {
    /// The timer it was written with, not the chat's now: both copies
    /// disappear after the same time even if it waited in the queue.
    pub fn timer(&self) -> Option<u32> {
        self.expires_at
            .map(|end| u32::try_from(end.saturating_sub(self.at)).unwrap_or(u32::MAX))
    }

    /// Our document `file` going out, queued, under the chat's timer
    /// (ADR-017; ADR-043 when its bytes wait in the spool).
    pub fn outgoing_file(file: FileMsg, expires_in: Option<u32>) -> Msg {
        let at = crate::engine::now();
        Msg {
            mine: true,
            text: file.name.clone(),
            at,
            expires_at: expires_in.map(|s| at + u64::from(s)),
            status: Status::Queued,
            file: Some(file),
            poll: None,
            event: None,
            once: None,
            ..Default::default()
        }
    }

    /// What it goes out as; `rich`: their app reads `Message` (ADR-025).
    pub fn first_body(&self, rich: bool) -> Body {
        let expires_in = self.timer();
        match self.id {
            Some(id) if rich => self.message_body(id, expires_in),
            _ => Body::Text {
                sent_at: self.at,
                expires_in,
                text: self.text.clone(),
            },
        }
    }

    /// This message of ours on the wire, under message id `id` and the
    /// timer the caller chose (as written, or what is left of it).
    pub fn message_body(&self, id: u64, expires_in: Option<u32>) -> Body {
        if let Some(Once::Held(text)) = &self.once {
            return Body::Once {
                id,
                sent_at: self.at,
                expires_in,
                text: text.clone(),
            };
        }
        if let Some(event) = &self.event {
            return Body::Event {
                id,
                sent_at: self.at,
                expires_in: event.expires_in,
                title: self.text.clone(),
                starts_at: event.starts_at,
                duration: event.duration,
                place: event.place.clone(),
            };
        }
        if let Some(poll) = &self.poll {
            return Body::Poll {
                id,
                sent_at: self.at,
                expires_in: poll.expires_in,
                question: self.text.clone(),
                options: poll.options.clone(),
                multi: poll.multi,
            };
        }
        Body::Message {
            id,
            sent_at: self.at,
            expires_in,
            reply_to: self.reply_to,
            text: self.text.clone(),
        }
    }

    /// Its text, or a received document whose bytes are still here; nothing
    /// for notices, deleted messages and documents already saved or sent.
    pub fn forwardable(&self) -> Option<Forward> {
        if self.deleted
            || self.status == Status::System
            || self.once.is_some()
            || self.poll.is_some()
            || self.event.is_some()
        {
            return None;
        }
        match &self.file {
            Some(f) if !self.mine && f.complete() => f
                .data
                .clone()
                .map(|bytes| Forward::File(f.name.clone(), bytes)),
            Some(_) => None,
            None if self.text.trim().is_empty() => None,
            None => Some(Forward::Text(self.text.clone())),
        }
    }

    /// Its author deleted it (ADR-025): the text goes, a line stays.
    pub fn wipe(&mut self) {
        self.text.zeroize();
        self.text.clear();
        self.poll = None;
        self.event = None;
        self.deleted = true;
        self.edited = false;
        self.version = 0;
        self.reply_to = None;
        self.my_reaction = None;
        self.their_reaction = None;
    }

    /// New text in place of the old, which is wiped.
    /// It is with the relay or the contact. A secret of ours leaves only its
    /// line here (ADR-051, ADR-077).
    pub(crate) fn mark_sent(&mut self) {
        self.status = Status::Sent;
        if secret_answer(&self.text).is_some() {
            self.replace_text("secret sent".into());
        }
        self.spend_once(ONCE_SENT);
    }

    pub fn replace_text(&mut self, text: String) {
        std::mem::replace(&mut self.text, text).zeroize();
    }
}

/// What a person wrote in a chat, as opposed to what keeps the link working.
fn chat_content(b: &Body) -> bool {
    matches!(
        b,
        Body::Text { .. }
            | Body::Message { .. }
            | Body::Edit { .. }
            | Body::React { .. }
            | Body::Copy { .. }
            | Body::File { .. }
            | Body::FileOffer { .. }
            | Body::FilePart { .. }
            | Body::Note { .. }
            | Body::Poll { .. }
            | Body::Vote { .. }
            | Body::Pin { .. }
            | Body::Event { .. }
            | Body::Rsvp { .. }
            | Body::EventChange { .. }
            | Body::Once { .. }
            | Body::InChannel { .. }
    )
}

impl Contact {
    /// "No history": none of this chat's history stays on disk, so nothing
    /// waits to go later either (PLAN Q4). Large documents still pass
    /// through the sealed spool while they arrive (ADR-043).
    pub fn set_no_history(&mut self, on: bool) {
        self.no_history = on;
        if on {
            self.later.clear();
        }
    }

    /// Their message `id`, or ours (`theirs` false), if it is still here.
    pub fn find(&mut self, id: u64, theirs: bool) -> Option<&mut Msg> {
        self.messages
            .iter_mut()
            .find(|m| m.id == Some(id) && m.mine != theirs && !m.deleted)
    }

    /// The contact's edit, delete or reaction (ADR-025); whether it changed
    /// anything. Edits and deletes reach only their own messages.
    pub fn change(&mut self, body: Body) -> bool {
        match body {
            Body::Edit { id, text } => {
                let Some(m) = self.find(id, true) else {
                    return false;
                };
                m.replace_text(text);
                m.edited = true;
                // Not printed yet: `recv` shows the new text as it is.
                m.changes.edit |= !m.unfetched;
                true
            }
            Body::Delete { id } => {
                let Some(m) = self.find(id, true) else {
                    return false;
                };
                m.wipe();
                // Never printed: nothing to take back.
                m.changes = Changes {
                    delete: !m.unfetched,
                    ..Changes::default()
                };
                m.unfetched = false;
                true
            }
            // Their `theirs` is ours.
            Body::React { target, reaction } => {
                if reaction.is_some_and(|r| r >= termchat_proto::REACTIONS) {
                    return false;
                }
                let Some(m) = self.find(target.id, !target.theirs) else {
                    return false;
                };
                m.their_reaction = reaction;
                m.changes.react = true;
                true
            }
            _ => false,
        }
    }

    /// One of our own changes, made on another device of ours (ADR-028).
    pub fn own_change(&mut self, body: Body) -> bool {
        match body {
            Body::Edit { id, text } => {
                let Some(m) = self.find(id, false) else {
                    return false;
                };
                m.replace_text(text);
                m.edited = true;
                true
            }
            Body::Delete { id } => {
                let Some(m) = self.find(id, false) else {
                    return false;
                };
                m.wipe();
                true
            }
            Body::React { target, reaction } => {
                if reaction.is_some_and(|r| r >= termchat_proto::REACTIONS) {
                    return false;
                }
                let Some(m) = self.find(target.id, target.theirs) else {
                    return false;
                };
                m.my_reaction = reaction;
                true
            }
            _ => false,
        }
    }

    /// Latest activity, for "most recent first" in the list.
    pub fn last_at(&self) -> u64 {
        let last = |m: &[Msg]| m.last().map_or(0, |m| m.at);
        self.added_at
            .max(last(&self.messages))
            .max(last(&self.hidden))
    }
}

/// Interface settings (theme and the like): plain, so the lock screen can use
/// them before the password (ADR-008). Lives beside the state, wiped with it.
pub fn settings_path(state: &Path) -> PathBuf {
    state.with_file_name("settings.json")
}

/// Tor state and directory cache (ADR-004); shows that termchat was used
/// over Tor, and holds the bridge lines in use in the clear (ADR-015).
/// ADR-043: documents sent on request, one sealed file per transfer.
pub fn spool_dir(state: &Path) -> PathBuf {
    let mut name = state.file_name().unwrap_or_default().to_os_string();
    name.push(".spool");
    state.with_file_name(name)
}

/// ADR-102: the books, sealed, and their list.
pub fn books_dir(state: &Path) -> PathBuf {
    let mut name = state.file_name().unwrap_or_default().to_os_string();
    name.push(".books");
    state.with_file_name(name)
}

/// ADR-102: a restore's books, until the state they belong to is in place.
pub(crate) fn new_books_dir(state: &Path) -> PathBuf {
    let mut name = books_dir(state).into_os_string();
    name.push(".new");
    name.into()
}

pub(crate) fn erase_books(state: &Path) -> io::Result<()> {
    erase_dir(&new_books_dir(state)).and(erase_dir(&books_dir(state)))
}

pub(crate) fn erase_dir(dir: &Path) -> io::Result<()> {
    sweep(dir, &BTreeSet::new());
    remove_all(dir)
}

/// Deletes spool files no message holds bytes in any more; best effort.
pub fn sweep_spool(state: &Path, keep: &BTreeSet<String>) {
    sweep(&spool_dir(state), keep);
}

/// Deletes the files of a folder that are not in `keep`; best effort.
pub(crate) fn sweep(dir: &Path, keep: &BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if !e.file_name().to_str().is_some_and(|n| keep.contains(n)) {
            let _ = shred(&e.path());
        }
    }
}

pub fn tor_dir(state: &Path) -> PathBuf {
    state.with_file_name("arti")
}

/// Arti's folder for one set of bridges: a client that is still shutting
/// down keeps its own (ADR-015).
pub fn tor_dir_for(state: &Path, generation: u32) -> PathBuf {
    tor_dir(state).join(format!("g{generation}"))
}

/// Erases every Arti folder but the current one; best effort, as an old
/// client may still be closing.
pub fn prune_tor_dirs(state: &Path, generation: u32) {
    let keep = tor_dir_for(state, generation);
    let Ok(entries) = fs::read_dir(tor_dir(state)) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p != keep {
            let _ = if p.is_dir() {
                fs::remove_dir_all(&p)
            } else {
                fs::remove_file(&p)
            };
        }
    }
}

/// Crypto-erase (ADR-003): random bytes over the whole file, fsync, delete.
/// The interface settings and the Tor directory go too, so nothing is left
/// behind (ADR-004, ADR-008). Without the header the body is noise. On SSDs
/// old blocks may survive until TRIM; see the ADR for what that means.
/// Backups still at the path they were written to or restored from go as well.
pub fn wipe(path: &Path) -> io::Result<()> {
    let settings = settings_path(path);
    // `state.tmp`: the temp name before 0.48. `state.device` is ADR-070's
    // device-bound password slots; it is never a backup and always goes too.
    let mut files = vec![
        path.to_path_buf(),
        path.with_extension("tmp"),
        path.with_extension("device"),
        // ADR-088: a staged device file left by a crash.
        path.with_extension("device.new"),
        settings,
    ];
    files.extend(tmps_of(path));
    // One file that cannot be shredded must not spare the others; the first
    // error is still reported (audit 2026-12-05, finding 3).
    let mut done = Ok(());
    for p in files {
        done = done.and(shred(&p));
    }
    let list = backups(path);
    for line in fs::read_to_string(&list).unwrap_or_default().lines() {
        // Only the file we wrote. A read-only or missing stick must not stop
        // the wipe either.
        if let Some((id, p)) = backup_line(line)
            && matches!(backup_there(id, &p), Ok(true))
        {
            let _ = shred(&p);
        }
    }
    done = done.and(shred(&list));
    sweep_spool(path, &BTreeSet::new());
    done = done.and(erase_books(path));
    done.and(remove_all(&spool_dir(path)))
        .and(remove_tor_dir(path))
}

/// One line of the list: the backup's id and where it was written.
fn backup_line(line: &str) -> Option<(&str, PathBuf)> {
    let (id, p) = line.split_once(' ')?;
    let p = match p.strip_prefix(B64_PATH) {
        Some(enc) => String::from_utf8(B64.decode(enc).ok()?).ok()?,
        None => p.to_owned(), // before 0.62.1: the path as is
    };
    Some((id, p.into()))
}

/// The id of the backup at `p`, from its first bytes: with books it is large.
fn id_at(p: &Path) -> io::Result<Option<[u8; 16]>> {
    let mut head = Vec::new();
    let file = fs::File::open(p)?;
    file.take(BACKUP_HEAD as u64).read_to_end(&mut head)?;
    Ok(file_id(&head))
}

/// Whether backup `id` is still at `p`; `false`: gone, or another file is
/// there: a planted line must not name anything else.
fn backup_there(id: &str, p: &Path) -> io::Result<bool> {
    match id_at(p) {
        Ok(there) => Ok(there.is_some_and(|there| B64.encode(there) == id)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// ADR-093: every listed backup and whether it is there; an error where that
/// cannot be told.
pub(crate) fn listed_backups(state: &Path) -> io::Result<Vec<(PathBuf, io::Result<bool>)>> {
    let list = match fs::read_to_string(backups(state)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        list => list?,
    };
    let lines = list.lines().filter_map(backup_line);
    Ok(lines
        .map(|(id, p)| (p.clone(), backup_there(id, &p)))
        .collect())
}

/// ADR-093: only `keep` stays on the list, so the wipe finds nothing else.
pub(crate) fn keep_listed(state: &Path, keep: &[PathBuf]) -> io::Result<()> {
    let list = match fs::read_to_string(backups(state)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        list => list?,
    };
    let kept: String = (list.lines())
        .filter(|l| backup_line(l).is_some_and(|(_, p)| keep.contains(&p)))
        .flat_map(|l| [l, "\n"])
        .collect();
    write_atomic(&backups(state), kept.as_bytes())
}

/// Whether `file` is one of the app's own beside `state`: a backup there is
/// overwritten, or erased by a wipe that promised to keep it.
pub(crate) fn reserved(state: &Path, file: &Path) -> bool {
    let own = [
        state.to_path_buf(),
        state.with_extension("tmp"),
        state.with_extension("device"),
        state.with_extension("device.new"),
        settings_path(state),
        backups(state),
        state.with_file_name("lock"),
        spool_dir(state),
        books_dir(state),
        new_books_dir(state),
        tor_dir(state),
    ];
    // Any case: "Settings.json" is the same file on macOS and Windows.
    let name = |p: &Path| {
        let n = p.file_name().unwrap_or_default();
        n.to_string_lossy().to_lowercase()
    };
    let named = |f: &Path| tmp_name(&name(f)) || own.iter().any(|o| name(o) == name(f));
    let dir = |p: &Path| {
        let d = p.parent().filter(|d| !d.as_os_str().is_empty());
        d.unwrap_or(Path::new(".")).to_path_buf()
    };
    let home = dir(state);
    own.iter().any(|o| same_file(o, file))
        || same_file(&home, &dir(file)) && named(file)
        || [
            spool_dir(state),
            books_dir(state),
            new_books_dir(state),
            tor_dir(state),
        ]
        .iter()
        .any(|d| {
            let inside = d.canonicalize().ok();
            inside.is_some_and(|d| dir(file).canonicalize().is_ok_and(|f| f.starts_with(d)))
        })
}

/// The file chosen for restore is erased only when a fresh read still has the
/// salt of the file the duress password opened (ADR-003, amendment 1).
pub(crate) fn shred_backup(backup: &Path, opened: &[u8]) {
    if let Some(id) = file_id(opened)
        && id_at(backup).ok().flatten() == Some(id)
    {
        let _ = shred(backup);
    }
}

pub(crate) fn shred(p: &Path) -> io::Result<()> {
    // Not followed: a link goes itself, its target is never overwritten
    // (audit 2026-11-30d, finding 3).
    let Ok(meta) = fs::symlink_metadata(p) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return fs::remove_file(p);
    }
    if !meta.is_file() {
        return Ok(());
    }
    let mut opts = OpenOptions::new();
    opts.write(true);
    // Swapped for a link after the check above: the open fails instead of
    // following it (audit 2026-11-30e, finding 3).
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut opts,
        rustix::fs::OFlags::NOFOLLOW.bits() as i32,
    );
    // Not openable (swapped for a link, say): the entry still goes, and the
    // wipe goes on with the other files.
    let Ok(mut file) = opts.open(p) else {
        return fs::remove_file(p);
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(());
    }
    // A failed overwrite still unlinks the file before the error goes up.
    let wrote = overwrite(&mut file, meta.len());
    fs::remove_file(p).and(wrote)
}

/// Noise over `len` bytes, 1 MiB at a time: a large state must not need its
/// whole size in memory for the wipe to run (audit 2026-12-05, finding 3).
fn overwrite(file: &mut fs::File, len: u64) -> io::Result<()> {
    let mut noise = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let n = noise.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let chunk = &mut noise[..n];
        getrandom::fill(chunk).map_err(|e| io::Error::other(e.to_string()))?;
        file.write_all(chunk)?;
        left -= n as u64;
    }
    file.sync_all()
}

/// Where backups were written or restored from, for `wipe` (ADR-003). Plain,
/// because the duress password cannot open the state file: `id path` per line.
fn backups(state: &Path) -> PathBuf {
    state.with_file_name("backups")
}

/// Marks an encoded path; a canonical path never starts with it.
const B64_PATH: &str = "b64:";

/// Notes `backup` (a file with `bytes`) in the list `wipe` reads.
pub fn remember_backup(state: &Path, backup: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(id) = file_id(bytes) else {
        return Ok(());
    };
    // Before the file is written (Codex 2026-12-21 #4) only its folder exists.
    let backup = match fs::canonicalize(backup) {
        Ok(p) => p,
        Err(_) => {
            let name = backup.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let parent = backup.parent().filter(|p| !p.as_os_str().is_empty());
            fs::canonicalize(parent.unwrap_or(Path::new(".")))?.join(name)
        }
    };
    // Encoded: a newline in the name must not split the line (audit 2026-12-07, finding 1).
    let path = B64.encode(backup.to_string_lossy().as_bytes());
    let line = format!("{} {B64_PATH}{path}\n", B64.encode(id));
    let mut list = fs::read_to_string(backups(state)).unwrap_or_default();
    if !list.contains(&line) {
        list.push_str(&line);
        write_atomic(&backups(state), list.as_bytes())?;
    }
    Ok(())
}

/// Also run on a first-run screen: Arti may still have been flushing its state
/// while the wipe ran, and a fresh install has nothing to keep there anyway.
pub fn remove_tor_dir(state: &Path) -> io::Result<()> {
    remove_all(&tor_dir(state))
}

fn remove_all(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// A warning if other users could read the state file or its folder.
/// Not on Android: each app runs as its own user, so its folder is private anyway.
pub fn permission_warning(path: &Path) -> Option<String> {
    #[cfg(all(unix, not(target_os = "android")))]
    {
        use std::os::unix::fs::PermissionsExt;
        let loose = |p: &Path| fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o077 != 0);
        let dir = path.parent()?;
        if loose(path) || loose(dir) {
            return Some(format!(
                "WARNING: others can read {}; run: chmod 700 {} && chmod 600 {}",
                dir.display(),
                dir.display(),
                path.display()
            ));
        }
    }
    let _ = path;
    None
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_channel(id: &[u8; 16]) -> bool {
    *id == proto::GENERAL_CHANNEL
}

#[cfg(test)]
mod tests {
    /// ADR-067 test helpers: a roster with members `[1]`, `[2]`, ... and a
    /// group that holds it.
    fn roster_of(keys: &[u8], names: &[&str]) -> Roster {
        Roster {
            group: [9; 16],
            no: 1,
            admin: [99; 32],
            name: "group".into(),
            members: keys
                .iter()
                .zip(names)
                .map(|(k, n)| RosterMember {
                    ed25519: [*k; 32],
                    curve25519: [*k; 32],
                    nickname: n.to_string(),
                    reader: [0; 16],
                })
                .collect(),
            expires_in: None,
            signature: [0; 64],
        }
    }

    #[test]
    fn group_registers_round_trip_0_74_0_json() {
        use serde_json::json;

        let device = [1u8; 32];
        let member = [2u8; 32];
        let channel = [3u8; 16];
        let reset = json!({"seq": 4, "device": device, "channels": [], "broadcast": true});
        let fields = json!({
            "labels": {"seq": 3, "device": device, "broadcast": true,
                       "labels": [{"name": "ops", "members": [member]}]},
            "labels_heard": {"seq": 2, "device": device, "labels": [], "broadcast": true},
            "labels_undo": [null],
            "labels_sent": [member],
            "channels": {"seq": 5, "device": device, "broadcast": true,
                         "channels": [{"id": channel, "name": "dev"}]},
            "channels_heard": reset,
            "channels_undo": [reset],
            "channels_sent": [device, member]
        });
        let group: Group = serde_json::from_value(fields.clone()).unwrap();
        assert_eq!(group.labels.as_ref().unwrap().labels[0].members, [member]);
        assert_eq!(group.channels.as_ref().unwrap().channels[0].id, channel);
        assert!(matches!(group.labels_undo, Some(None)));
        assert!(matches!(group.channels_undo, Some(Some(ref w)) if w.seq == 4));
        let saved = serde_json::to_value(group).unwrap();
        for (key, value) in fields.as_object().unwrap() {
            assert_eq!(&saved[key], value, "{key}");
        }
    }

    /// Audit 2026-12-10 R4: "nothing before" survives a save.
    #[test]
    fn an_undo_of_nothing_survives_a_restart() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct W {
            #[serde(default, skip_serializing_if = "Option::is_none", with = "undo")]
            u: Option<Option<u32>>,
        }
        for u in [None, Some(None), Some(Some(7))] {
            let json = serde_json::to_string(&W { u }).unwrap();
            assert_eq!(serde_json::from_str::<W>(&json).unwrap(), W { u });
        }
        // Older files: a bare value, or null.
        assert_eq!(
            serde_json::from_str::<W>(r#"{"u":7}"#).unwrap().u,
            Some(Some(7))
        );
        assert_eq!(serde_json::from_str::<W>(r#"{"u":null}"#).unwrap().u, None);
    }

    fn write(
        seq: u64,
        device: u8,
        nickname: Option<&str>,
        icon: Option<u8>,
        broadcast: bool,
    ) -> ProfileWrite {
        ProfileWrite {
            seq,
            device: [device; 32],
            nickname: nickname.map(str::to_string),
            icon,
            broadcast,
        }
    }

    /// ADR-067, section 3: strictly-greater `(seq, device)` replacement,
    /// exact repeats are no-ops, zero is no write, and a catch-up copy never
    /// replaces a broadcast write while a later copy may replace an earlier.
    #[test]
    fn profile_writes_order_like_the_other_registers() {
        let mut group = Group::default();
        let member = [1; 32];
        assert!(!group.apply_profile(member, write(0, 1, Some("x"), None, true)));
        assert!(group.apply_profile(member, write(5, 1, Some("a"), None, true)));
        // A repeat and anything older change nothing.
        assert!(!group.apply_profile(member, write(5, 1, Some("b"), None, true)));
        assert!(!group.apply_profile(member, write(4, 9, Some("b"), None, true)));
        // The device key breaks an equal-sequence tie.
        assert!(!group.apply_profile(member, write(5, 0, Some("b"), None, true)));
        assert!(group.apply_profile(member, write(5, 2, Some("b"), None, true)));
        assert_eq!(
            group.profile_of(&member).unwrap().nickname.as_deref(),
            Some("b")
        );
        // A catch-up copy cannot replace the broadcast write, even newer.
        assert!(!group.apply_profile(member, write(9, 9, Some("c"), None, false)));
        assert_eq!(
            group.profile_of(&member).unwrap().nickname.as_deref(),
            Some("b")
        );
        // A broadcast write replaces an earlier catch-up copy.
        let mut other = Group::default();
        assert!(other.apply_profile(member, write(5, 1, Some("a"), None, false)));
        assert!(other.apply_profile(member, write(6, 1, Some("d"), None, true)));
        // A competing catch-up copy follows (seq, device) while no broadcast stands.
        let mut third = Group::default();
        assert!(third.apply_profile(member, write(5, 1, Some("a"), None, false)));
        assert!(!third.apply_profile(member, write(5, 1, Some("z"), None, false)));
        assert!(third.apply_profile(member, write(7, 1, Some("z"), None, false)));
        assert_eq!(
            third.profile_of(&member).unwrap().nickname.as_deref(),
            Some("z")
        );
    }

    /// ADR-067, section 4: the base name is the profile nickname, else the
    /// roster nickname; what cleans to nothing is absent.
    #[test]
    fn the_base_name_prefers_the_profile_and_skips_empty() {
        let mut group = Group {
            roster: Some(roster_of(&[1, 2], &["Ann", "Bob"])),
            ..Group::default()
        };
        assert_eq!(group.base_name_of(&[1; 32]).as_deref(), Some("Ann"));
        group.apply_profile([1; 32], write(5, 1, Some("Annie"), None, true));
        assert_eq!(group.base_name_of(&[1; 32]).as_deref(), Some("Annie"));
        // A nickname of bidi marks only is absent for display: roster fallback.
        group.apply_profile([1; 32], write(6, 1, Some("\u{202e}"), None, true));
        assert_eq!(group.base_name_of(&[1; 32]).as_deref(), Some("Ann"));
        // Resetting to None restores the roster nickname, the icon the letter.
        group.apply_profile([1; 32], write(7, 1, None, Some(3), true));
        assert_eq!(group.base_name_of(&[1; 32]).as_deref(), Some("Ann"));
        assert_eq!(group.icon_of(&[1; 32]), Some(3));
        group.apply_profile([1; 32], write(8, 1, None, None, true));
        assert_eq!(group.icon_of(&[1; 32]), None);
        assert_eq!(group.base_name_of(&[9; 32]), None);
    }

    /// ADR-067, section 4: collisions, role words and mixed scripts earn the
    /// five-digit suffix on both sides; it disappears with the collision.
    #[test]
    fn the_suffix_marks_collisions_roles_and_mixed_scripts() {
        let mut group = Group {
            roster: Some(roster_of(&[1, 2, 3], &["Ann", "Bob", "Cid"])),
            ..Group::default()
        };
        assert_eq!(group.display_name_of(&[1; 32]).as_deref(), Some("Ann"));
        // Bob takes Ann's name: both sides show the suffix.
        group.apply_profile([2; 32], write(5, 2, Some("Ann"), None, true));
        let one = group.display_name_of(&[1; 32]).unwrap();
        let two = group.display_name_of(&[2; 32]).unwrap();
        assert!(one.starts_with("Ann\u{b7}"), "{one}");
        assert!(two.starts_with("Ann\u{b7}"), "{two}");
        assert_ne!(one, two);
        // Case-only differences still collide.
        group.apply_profile([2; 32], write(6, 2, Some("ANN"), None, true));
        assert!(group.display_name_of(&[1; 32]).unwrap().contains('\u{b7}'));
        // The collision gone, the suffix is gone.
        group.apply_profile([2; 32], write(7, 2, Some("Bobby"), None, true));
        assert_eq!(group.display_name_of(&[1; 32]).as_deref(), Some("Ann"));
        assert_eq!(group.display_name_of(&[2; 32]).as_deref(), Some("Bobby"));
        // Role words are decorated, whatever member uses them.
        group.apply_profile([3; 32], write(5, 3, Some("Admin"), None, true));
        assert!(group.display_name_of(&[3; 32]).unwrap().contains('\u{b7}'));
        group.apply_profile([3; 32], write(6, 3, Some("moderator"), None, true));
        assert!(group.display_name_of(&[3; 32]).unwrap().contains('\u{b7}'));
        // Mixed Latin and Cyrillic, as for contact names.
        group.apply_profile([3; 32], write(7, 3, Some("A\u{0410}"), None, true));
        assert!(group.display_name_of(&[3; 32]).unwrap().contains('\u{b7}'));
    }

    /// ADR-067, section 6: leaving freezes the last effective base nickname,
    /// drops the register and the icon, and a rejoin starts from the fallback.
    #[test]
    fn leaving_freezes_the_effective_name_without_the_icon() {
        let mut group = Group {
            roster: Some(roster_of(&[1, 2], &["Ann", "Bob"])),
            ..Group::default()
        };
        group.apply_profile([2; 32], write(5, 2, Some("Bobby"), Some(4), true));
        let me = [1; 32];
        group.set_roster(roster_of(&[1], &["Ann"]), &me);
        assert_eq!(group.former.first().map(|(_, n)| n.as_str()), Some("Bobby"));
        assert!(group.profile_of(&[2; 32]).is_none());
        assert_eq!(group.icon_of(&[2; 32]), None);
        assert_eq!(group.display_name_of(&[2; 32]).as_deref(), Some("Bobby"));
        // Rejoining starts from the roster fallback until a new write.
        group.set_roster(roster_of(&[1, 2], &["Ann", "Bob"]), &me);
        assert_eq!(group.base_name_of(&[2; 32]).as_deref(), Some("Bob"));
        assert!(group.profile_of(&[2; 32]).is_none());
    }

    /// ADR-067, section 2: the wire constant matches the renderer's set.
    #[test]
    fn the_wire_icon_count_matches_the_drawings() {
        assert_eq!(
            usize::from(termchat_proto::GROUP_ICON_COUNT),
            crate::contact_icons::ALL.len()
        );
    }

    /// ADR-067, section 9: state written before profiles existed opens
    /// unchanged, and nothing written writes no keys back.
    #[test]
    fn state_without_profiles_loads_and_stays_silent() {
        let json = serde_json::to_string(&Group::default()).unwrap();
        assert!(!json.contains("profiles"));
        let old: Group = serde_json::from_str(&json).unwrap();
        assert!(old.profiles.is_empty());
        assert!(old.profiles_sent.is_empty());
    }

    fn pin(at: u64, by_key: u8, target: Option<(u64, u8)>) -> Pin {
        let author = |k: u8| match k {
            0 => QuoteAuthor::Mine,
            k => QuoteAuthor::Member([k; 32]),
        };
        Pin {
            at,
            by: author(by_key),
            target: target.map(|(id, k)| (id, author(k))),
        }
    }

    /// ADR-064, section 4: the register is last-writer-wins by `at`, ties go
    /// to the larger author key, a pin beats an unpin, then the target.
    #[test]
    fn pin_writes_order_as_the_adr_says() {
        let own = [9; 32];
        let older = pin(100, 1, Some((5, 1)));
        assert!(pin(101, 1, Some((5, 1))).beats(Some(&older), &own));
        assert!(!older.beats(Some(&pin(101, 1, Some((5, 1)))), &own));
        // A tie: the larger key wins, both ways around.
        let small = pin(100, 1, Some((5, 1)));
        let large = pin(100, 2, Some((5, 1)));
        assert!(large.beats(Some(&small), &own) && !small.beats(Some(&large), &own));
        // Same writer, a tie: a pin beats an unpin, an unpin beats nothing.
        let write = pin(100, 1, Some((5, 1)));
        let wipe = pin(100, 1, None);
        assert!(write.beats(Some(&wipe), &own) && !wipe.beats(Some(&write), &own));
        assert!(!wipe.beats(Some(&pin(100, 1, None)), &own));
        // Then the target id and the target's author.
        assert!(pin(100, 1, Some((6, 1))).beats(Some(&write), &own));
        assert!(pin(100, 1, Some((5, 2))).beats(Some(&write), &own));
        assert!(!write.beats(Some(&write), &own));
        // Mine orders by our own key: it beats a smaller member key.
        let mine = pin(100, 0, Some((5, 1)));
        assert!(mine.beats(Some(&small), &own) == ([9u8; 32] > [1u8; 32]));
        // Into an empty register everything goes, even an unpin.
        assert!(pin(1, 1, None).beats(None, &own));
    }

    /// ADR-065: exact repeats do not duplicate, the fixed limit evicts the
    /// oldest rows, and old state neither gains nor writes empty log keys.
    #[test]
    fn moderation_log_dedupes_caps_and_stays_silent_when_empty() {
        let mut group = Group::default();
        let event = ModLogEvent::Left {
            member: [7; 32],
            roster: None,
        };
        group.modlog_push(1, event.clone());
        group.modlog_push(2, event);
        assert_eq!(group.modlog.len(), 1);
        for n in 0..MODLOG_LIMIT + 3 {
            group.modlog_push(
                n as u64,
                ModLogEvent::Added {
                    by: Some([1; 32]),
                    member: [n as u8; 32],
                    roster: n as u64,
                },
            );
        }
        assert_eq!(group.modlog.len(), MODLOG_LIMIT);
        assert_eq!(group.modlog_dropped, 4);
        assert!(matches!(
            group.modlog[0].event,
            ModLogEvent::Added { roster: 3, .. }
        ));
        let json = serde_json::to_string(&Group::default()).unwrap();
        assert!(!json.contains("modlog"));
        let old: Group = serde_json::from_str(&json).unwrap();
        assert!(old.modlog.is_empty());
        assert_eq!(old.modlog_dropped, 0);
    }

    /// ADR-065: a member who leaves, is added back and leaves again gets
    /// two goodbye rows; a repeated goodbye in one epoch stays one.
    #[test]
    fn a_goodbye_after_a_re_add_is_logged_again() {
        let mut group = Group::default();
        let member = [7; 32];
        group.modlog_left(1, member);
        group.modlog_left(2, member);
        group.modlog_push(
            3,
            ModLogEvent::Added {
                by: Some([1; 32]),
                member,
                roster: 5,
            },
        );
        group.modlog_left(4, member);
        let left = group
            .modlog
            .iter()
            .filter(|row| matches!(row.event, ModLogEvent::Left { .. }))
            .count();
        assert_eq!(left, 2);
    }

    /// ADR-065: backups stripped by ADR-003 carry no moderation rows.
    #[test]
    fn stripping_a_backup_erases_moderation_rows() {
        let mut data = Data::default();
        let mut group = Group::default();
        group.modlog_push(
            1,
            ModLogEvent::Left {
                member: [7; 32],
                roster: None,
            },
        );
        group.early.push(vec![1]);
        group
            .pending_keys
            .push(([2; 32], proto::SecretBytes(vec![3])));
        group.reactions.push((4, [5; 32], 1));
        data.groups.push(group);
        data.strip_conversations();
        let g = &data.groups[0];
        assert!(g.modlog.is_empty());
        assert_eq!(g.modlog_dropped, 0);
        assert!(g.early.is_empty() && g.pending_keys.is_empty() && g.reactions.is_empty());
    }

    /// ADR-064: state written before pins existed loads, and nothing pinned
    /// writes no `pin` key back.
    #[test]
    fn state_without_pins_loads_and_stays_silent() {
        let contact = serde_json::to_string(&Contact::default()).unwrap();
        assert!(!contact.contains("pin"), "nothing pinned writes no key");
        let c: Contact = serde_json::from_str(&contact).unwrap();
        assert_eq!(c.pin, None);
        let group = serde_json::to_string(&Group::default()).unwrap();
        assert!(!group.contains("pin"));
        let g: Group = serde_json::from_str(&group).unwrap();
        assert_eq!(g.pin, None);
    }

    #[test]
    fn an_approval_question_offers_its_two_replies() {
        let q = approval_question("Deploy?\nbuild 42", "0123456789abcdef");
        let [yes, no] = approval_answers(&q).unwrap();
        assert_eq!(
            (yes.as_str(), no.as_str()),
            ("yes 0123456789abcdef", "no 0123456789abcdef")
        );
        // Another code on each line, a short code, or more text after: none.
        let mixed =
            "q\n\nTo approve, send: yes 0123456789abcdef\nTo decline, send: no 0123456789abcdee";
        assert!(approval_answers(mixed).is_none());
        assert!(approval_answers(&approval_question("q", "0123")).is_none());
        assert!(approval_answers(&format!("{q}\nok?")).is_none());
        assert!(approval_answers("To decline, send: no 0123456789abcdef").is_none());
    }

    #[test]
    fn a_secret_question_and_its_answer() {
        let q = secret_question("DB password?", "0123456789abcdef");
        assert_eq!(secret_request(&q).as_deref(), Some("0123456789abcdef"));
        // A secret question offers no Yes button, nor an approval Send secret.
        assert!(approval_answers(&q).is_none());
        assert!(secret_request(&approval_question("q", "0123456789abcdef")).is_none());
        assert!(secret_request(&secret_question("q", "0123")).is_none());
        assert_eq!(
            secret_answer("SECRET 0123456789abcdef pass word ё"),
            Some(("0123456789abcdef", "pass word ё"))
        );
        assert_eq!(
            secret_answer("secret 0123456789abcdef  lead"),
            Some(("0123456789abcdef", " lead"))
        );
        for bad in [
            "secret 0123456789abcdef",
            "secret 0123456789abcdef ",
            "secret 0123456789abcdef two\nlines",
            "yes 0123456789abcdef x",
            "secret",
        ] {
            assert!(secret_answer(bad).is_none(), "{bad:?}");
        }
        let long = format!(
            "secret 0123456789abcdef {}",
            "x".repeat(MAX_SECRET_BYTES + 1)
        );
        assert!(secret_answer(&long).is_none());
        assert!(secret_answer("secret plans tonight").is_none());
        assert!(secret_answer("secret 0123 x").is_none());
    }

    use super::*;

    #[test]
    fn a_backup_keeps_no_group_or_chat_text() {
        let said = |t: &str| {
            let mut m = Msg::default();
            m.text = t.into();
            m
        };
        let mut d = Data::default();
        d.contacts.push(Contact {
            messages: vec![said("direct secret")],
            draft: "draft secret".into(),
            acks_due: vec![(7, 3, 1_764_000_000)],
            carry_keys: vec![CarryKey {
                id: 7,
                name: "secret.pdf".into(),
                size: 1,
                expires_in: None,
                key: "secret".into(),
            }],
            ..Default::default()
        });
        d.groups.push(Group {
            messages: vec![said("group secret")],
            draft: "group draft".into(),
            ..Default::default()
        });
        let ai_key = [0xfe; 32];
        d.ai_contacts.push(AiConfig {
            contact: ai_key,
            enabled: true,
            base_url: "https://example.com/v1".into(),
            model: "model".into(),
            key: Some(AiKey("provider-secret".into())),
        });
        d.strip_conversations();
        let json = String::from_utf8(serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(!json.contains("secret") && !json.contains("group draft"));
        assert!(!json.contains("provider-secret"));
        assert!(
            d.contacts[0].acks_due.is_empty(),
            "nor which documents came when"
        );
        assert_eq!(d.groups.len(), 1, "the group itself stays");
    }

    #[test]
    fn ai_key_debug_is_redacted() {
        let key = AiKey("provider-secret".into());
        let shown = format!("{key:?}");
        assert!(shown.contains("AiKey"));
        assert!(!shown.contains("provider-secret"));
    }

    /// Audit 2026-12-20, finding 2: "No history" keeps no waiting edit or
    /// device copy in the saved state; a delete still waits.
    #[test]
    fn no_history_saves_no_waiting_text() {
        let mut d = Data::default();
        let mut c = Contact::default();
        c.set_no_history(true);
        let edit = || Body::Edit {
            id: 42,
            text: "edit_marker".into(),
        };
        c.outbox.push(edit());
        c.outbox.push(Body::Delete { id: 41 });
        c.device_outbox.push(([7; 32], edit()));
        d.contacts.push(c);
        let json = d.to_json(&[]).unwrap();
        assert!(!json.contains("edit_marker"));
        assert_eq!(d.contacts[0].outbox.len(), 2, "memory keeps them");
        let back = Data::from_json(&json).unwrap();
        assert!(matches!(
            back.contacts[0].outbox.as_slice(),
            [Body::Delete { id: 41 }]
        ));
        assert!(back.contacts[0].device_outbox.is_empty());
    }

    #[test]
    fn write_atomic_fails_when_a_file_holds_the_folder_name() {
        let dir = std::env::temp_dir().join(format!("termchat-dir-file-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        std::fs::write(&dir, b"not a folder").unwrap();
        assert!(write_atomic(&dir.join("state"), b"x").is_err());
        let _ = std::fs::remove_file(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_does_not_write_through_a_planted_link() {
        let dir = std::env::temp_dir().join(format!("termchat-atomic-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (target, backup) = (dir.join("victim"), dir.join("backup"));
        fs::write(&target, b"untouched").unwrap();
        // The names a temp file had before (F1, G1): never written through or removed.
        std::os::unix::fs::symlink(&target, backup.with_extension("tmp")).unwrap();
        write_atomic(&backup, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        assert_eq!(fs::read(&backup).unwrap(), b"new");
        // And again over itself, as every save of the state does.
        write_atomic(&backup, b"newer").unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"newer");
        // Audit 2026-11-30 F1, G1: `backup.tc` leaves the user's
        // `backup.tmp` and `backup.tc.tmp` alone, and leaves no temp file.
        let tc = dir.join("backup.tc");
        let theirs = [dir.join("backup.tmp"), dir.join("backup.tc.tmp")];
        for t in &theirs {
            fs::write(t, b"theirs").unwrap();
        }
        write_atomic(&tc, b"tc").unwrap();
        for t in &theirs {
            assert_eq!(fs::read(t).unwrap(), b"theirs");
        }
        assert!(tmps_of(&tc).is_empty());
        // Finding 8: a long name the folder takes is written, not refused.
        let long = dir.join(format!("{}.tc", "b".repeat(241)));
        write_atomic(&long, b"long").unwrap();
        assert_eq!(fs::read(&long).unwrap(), b"long");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Audit 2026-11-30 G2: received secrets of an older version lose
    /// their value on load; ours, Notes and plain text stay.
    #[test]
    fn old_received_secrets_are_redacted() {
        let secret = "secret 0123456789abcdef hunter2";
        let msg = |mine, text: &str| {
            let mut m = Msg::default();
            (m.mine, m.text) = (mine, text.into());
            m
        };
        let mut data = Data::default();
        data.contacts.push(Contact {
            messages: vec![
                msg(false, secret),
                msg(true, secret),
                msg(false, "secret plans tonight"),
            ],
            ..Contact::default()
        });
        data.contacts.push(Contact {
            notes: true,
            messages: vec![msg(false, secret)],
            ..Contact::default()
        });
        assert!(data.redact_secrets());
        let texts = |c: &Contact| {
            c.messages
                .iter()
                .map(|m| m.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            texts(&data.contacts[0]),
            ["secret received", secret, "secret plans tonight"]
        );
        assert_eq!(texts(&data.contacts[1]), [secret]);
        assert!(!data.redact_secrets(), "once is enough");
    }

    fn outgoing(bytes: Vec<u8>) -> FileMsg {
        FileMsg {
            id: 7,
            name: "report.pdf".into(),
            size: bytes.len() as u32,
            done: 0,
            picture: false,
            book: false,
            voice: Default::default(),
            data: Some(bytes),
            large: None,
            carry: None,
            device: None,
        }
    }

    fn chunks(mut f: FileMsg) -> Vec<Body> {
        let mut out = Vec::new();
        while let Some(chunk) = f.next_chunk(Some(60)) {
            out.push(chunk);
            f.done += 1;
        }
        out
    }

    fn one_contact() -> Data {
        let mut data = Data::default();
        data.contacts.push(Contact::default());
        data
    }

    #[test]
    fn file_goes_through_in_chunks_and_survives_the_state_file() {
        let bytes: Vec<u8> = (0..40_000u32).map(|n| n as u8).collect();
        let sent = chunks(outgoing(bytes.clone()));
        assert_eq!(sent.len(), 3);
        let mut data = one_contact();
        let whole: Vec<bool> = sent
            .into_iter()
            .map(|c| data.take_chunk(0, [19; 32], c, 100))
            .collect();
        assert_eq!(whole, [false, false, true]);
        let data = Data::from_json(&data.to_json(&[]).unwrap()).unwrap();
        let m = &data.contacts[0].messages[0];
        assert_eq!((m.text.as_str(), m.expires_at), ("report.pdf", Some(160)));
        assert_eq!(m.file.as_ref().unwrap().data.as_deref(), Some(&bytes[..]));
    }

    #[test]
    fn chunks_out_of_order_break_the_file() {
        let sent = chunks(outgoing(vec![1; 40_000]));
        let mut data = one_contact();
        assert!(!data.take_chunk(0, [19; 32], sent[1].clone(), 0));
        assert!(data.contacts[0].messages.is_empty());
        assert!(!data.take_chunk(0, [19; 32], sent[0].clone(), 0));
        assert!(!data.take_chunk(0, [19; 32], sent[2].clone(), 0));
        let msgs = &data.contacts[0].messages;
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].text, "report.pdf did not arrive whole");
        // A new file after a broken one starts clean.
        assert!(data.take_chunk(0, [19; 32], chunks(outgoing(vec![2; 10]))[0].clone(), 0));
    }

    #[test]
    fn two_devices_of_one_member_send_at_once() {
        let file = |id| {
            let mut f = outgoing(vec![id as u8; 40_000]);
            f.id = id;
            chunks(f)
        };
        let (phone, laptop) = ([1; 32], [2; 32]);
        let mut data = one_contact();
        data.groups.push(Group::default());
        let mut whole = [0; 2];
        for (a, b) in file(1).into_iter().zip(file(2)) {
            for (device, c) in [(phone, a), (laptop, b)] {
                whole[0] += usize::from(data.take_chunk(0, device, c.clone(), 0));
                let of = (phone, device);
                whole[1] += usize::from(data.take_group_chunk(0, of, None, c, 0));
            }
        }
        assert_eq!(whole, [2, 2]);
        assert_eq!(data.contacts[0].messages.len(), 2);
        // One that began before the update goes on, from whichever device.
        let mut data = one_contact();
        let pieces = file(3);
        data.take_chunk(0, phone, pieces[0].clone(), 0);
        let begun = data.contacts[0].messages[0].file.as_mut().unwrap();
        begun.device = None;
        data.take_chunk(0, phone, pieces[1].clone(), 0);
        assert!(data.take_chunk(0, phone, pieces[2].clone(), 0));
    }

    /// Review 2026-11-29: a second member reusing a document's id would make
    /// Save, View and Discard act on the first one; it is refused.
    #[test]
    fn a_reused_document_id_is_refused_in_a_group() {
        let mut data = Data::default();
        data.groups.push(Group::default());
        let first = chunks(outgoing(vec![1; 10]))[0].clone();
        assert!(data.take_group_chunk(0, ([1; 32], [1; 32]), None, first, 0));
        let again = chunks(outgoing(vec![2; 10]))[0].clone();
        assert!(!data.take_group_chunk(0, ([2; 32], [2; 32]), None, again, 0));
        assert_eq!(data.groups[0].messages.len(), 1);
    }

    #[test]
    fn reactions_group_by_kind_in_first_order() {
        let (a, b, c) = ([1; 32], [2; 32], [3; 32]);
        let got = reaction_buckets(&[(a, 2), (b, 0), (c, 2)]);
        assert_eq!(got, vec![(2, vec![a, c]), (0, vec![b])]);
        assert!(reaction_buckets(&[]).is_empty());
    }

    /// Sizes read the same in the history and before sharing (L.2).
    #[test]
    fn sizes_round_up_to_the_next_kilobyte() {
        assert_eq!(size_text(1023), "1023 B");
        assert_eq!(size_text(1024), "1 KB");
        assert_eq!(size_text(1025), "2 KB");
        assert_eq!(size_text(1 << 20), "1.0 MB");
        assert_eq!(size_text(25 << 20), "25.0 MB");
    }

    /// L.2: a message found again after an older one expired above it.
    #[test]
    fn a_message_key_follows_its_message() {
        let msg = |id, at| {
            let mut m = Msg::default();
            (m.id, m.mine, m.at) = (Some(id), true, at);
            m
        };
        let mut msgs = vec![msg(1, 10), msg(2, 20), msg(3, 30)];
        let key = MsgKey::of(&msgs[2]);
        msgs.remove(0);
        assert_eq!(key.row(&msgs), Some(1));
        msgs.remove(1);
        assert_eq!(key.row(&msgs), None);
    }

    /// Audit 2026-12-24, finding 3.
    #[test]
    fn a_file_that_starts_over_does_not_count_twice() {
        let max = termchat_proto::MAX_FILE_BYTES as usize;
        let file = |id| {
            let mut f = outgoing(vec![id as u8; max]);
            f.id = id;
            chunks(f)
        };
        let mut d = one_contact();
        let last = (MAX_UNSAVED / max) as u32 - 1;
        for id in 0..=last {
            if id == last {
                d.take_chunk(0, [19; 32], file(id)[0].clone(), 0);
            }
            let whole = file(id)
                .into_iter()
                .map(|c| d.take_chunk(0, [19; 32], c, 0))
                .last();
            assert_eq!(whole, Some(true), "file {id}");
        }
        let kept = d.contacts[0].messages.last().unwrap().file.as_ref();
        assert_eq!(kept.unwrap().data, Some(vec![last as u8; max]));
        assert!(!d.take_chunk(0, [19; 32], file(last + 1)[0].clone(), 0));
        let note = &d.contacts[0].messages.last().unwrap().text;
        assert!(note.contains("too many unsaved files"), "{note}");
    }

    #[test]
    fn unsaved_files_are_capped() {
        let big = |id| {
            let mut f = outgoing(vec![0; termchat_proto::MAX_FILE_BYTES as usize]);
            f.id = id;
            chunks(f)
        };
        let mut data = one_contact();
        for id in 0..8 {
            assert!(
                big(id)
                    .into_iter()
                    .map(|c| data.take_chunk(0, [19; 32], c, 0))
                    .last()
                    .unwrap()
            );
        }
        assert!(!data.take_chunk(0, [19; 32], big(9)[0].clone(), 0));
        let last = data.contacts[0].messages.last().unwrap();
        assert_eq!(last.status, Status::System);
        assert!(last.text.contains("too many unsaved files"));
        // Discarding one makes room again.
        data.contacts[0].messages[0].file.as_mut().unwrap().data = None;
        assert!(!data.take_chunk(0, [19; 32], big(10)[0].clone(), 0));
        assert_eq!(
            data.contacts[0].messages.last().unwrap().status,
            Status::Received
        );
    }

    /// Room is made only for a piece that `take_into` will take.
    #[test]
    fn a_piece_takes_room_only_in_turn() {
        let file = |id| {
            let mut f = outgoing(vec![1; 40_000]);
            f.id = id;
            chunks(f)
        };
        let (a, b) = (file(1), file(2));
        let mut data = one_contact();
        let need = |data: &Data, c: &Body| takes(&data.contacts[0].messages, (None, [19; 32]), c);
        assert_eq!((need(&data, &a[0]), need(&data, &a[1])), (40_000, 0));
        data.take_chunk(0, [19; 32], a[0].clone(), 1);
        assert_eq!((need(&data, &a[1]), need(&data, &a[2])), (16_000, 0));
        // Another one, or the same from its start, frees the first.
        assert_eq!((need(&data, &a[0]), need(&data, &b[0])), (24_000, 24_000));
        data.take_chunk(0, [19; 32], a[1].clone(), 1);
        data.take_chunk(0, [19; 32], a[2].clone(), 1);
        assert_eq!((need(&data, &a[0]), need(&data, &b[0])), (0, 40_000));
        // The same id in a group is another document.
        assert_eq!(takes(&[], (Some([9; 32]), [9; 32]), &a[0]), 40_000);
    }

    /// Audit 2026-12-25: put together in one buffer, also after a restart,
    /// so that no half of a document stays behind in memory.
    #[test]
    fn a_document_comes_together_in_one_place() {
        let mut data = one_contact();
        let pieces = chunks(outgoing(vec![7; 100_000]));
        let mut at = None;
        for piece in pieces {
            data.take_chunk(0, [19; 32], piece, 1);
            let bytes = data.contacts[0].messages[0].file.as_mut().unwrap();
            let bytes = bytes.data.as_mut().unwrap();
            // The first one keeps its own size, as one from the state file.
            if bytes.len() > termchat_proto::FILE_CHUNK {
                assert_eq!(*at.get_or_insert(bytes.as_ptr()), bytes.as_ptr());
                assert_eq!(bytes.capacity(), 100_000);
            }
        }
        let file = data.contacts[0].messages[0].file.as_mut().unwrap();
        assert!(file.complete() && at.is_some());
        file.forget();
        assert!(file.data.is_none());
    }

    /// ADR-099, section 4.
    #[test]
    fn the_oldest_heard_voice_makes_room() {
        let voice = crate::voice_file::pack(&[[7; 180]; 5_000]).unwrap();
        let file = |id: u32, bytes: &[u8]| {
            let mut f = outgoing(bytes.to_vec());
            f.id = id;
            chunks(f)
        };
        let mut data = one_contact();
        data.groups.push(Group::default());
        // Nine of five minutes fit, and little more; the third is the oldest.
        for id in 0..9 {
            let at = if id == 2 { 1 } else { 10 + u64::from(id) };
            for c in file(id, &voice) {
                match id {
                    2 => data.take_group_chunk(0, ([9; 32], [9; 32]), None, c, at),
                    _ => data.take_chunk(0, [19; 32], c, at),
                };
            }
        }
        let state = |data: &Data, id: u32| {
            let all = data.contacts[0].messages.iter();
            let mut all = all.chain(&data.groups[0].messages);
            let f = all.find_map(|m| m.file.as_ref().filter(|f| f.id == id));
            let f = f.unwrap();
            (f.voice, f.playable(), f.label().contains("no longer here"))
        };
        let there = |mark| (mark, Some(5_000), false);
        // None heard: the new one does not come in, as for any document.
        assert!(!data.take_chunk(0, [19; 32], file(20, &voice)[0].clone(), 50));
        let note = |data: &Data| data.contacts[0].messages.last().unwrap().text.clone();
        assert!(note(&data).contains("too many unsaved files"));

        let hear = |data: &mut Data, id: u32| {
            let all = data.contacts[0].messages.iter_mut();
            let all = all.chain(&mut data.groups[0].messages);
            for f in all.filter_map(|m| m.file.as_mut()).filter(|f| f.id == id) {
                f.voice = VoiceMark::Heard;
            }
        };
        hear(&mut data, 1);
        hear(&mut data, 2);
        for c in file(21, &voice) {
            data.take_chunk(0, [19; 32], c, 51);
        }
        assert_eq!(state(&data, 2), (VoiceMark::Gone, None, true));
        assert_eq!(state(&data, 1), there(VoiceMark::Heard));
        assert_eq!(state(&data, 0), there(VoiceMark::No));
        assert_eq!(state(&data, 21), there(VoiceMark::No));
        // The one left is not enough for a larger document: nothing goes.
        let large = vec![0; termchat_proto::MAX_FILE_BYTES as usize];
        for c in file(22, &large) {
            data.take_chunk(0, [19; 32], c, 52);
        }
        assert!(note(&data).contains("too many unsaved files"));
        assert_eq!(state(&data, 1), there(VoiceMark::Heard));
        // With no room for one more piece, those of a dropped document and of
        // one that is here already cost nothing.
        let left = MAX_UNSAVED - data.unsaved();
        for c in file(23, &vec![0; left - 100]) {
            data.take_chunk(0, [19; 32], c, 53);
        }
        for id in [22, 1] {
            for c in file(id, &large) {
                data.take_chunk(0, [19; 32], c, 54);
            }
            assert_eq!(state(&data, 1), there(VoiceMark::Heard), "{id}");
        }
        let back: Data = serde_json::from_str(&serde_json::to_string(&data).unwrap()).unwrap();
        assert_eq!(state(&back, 2), (VoiceMark::Gone, None, true));
    }

    /// Audit 2026-12-24 (before 0.95.0), finding 5.
    #[test]
    fn files_that_come_side_by_side_are_capped() {
        let mut data = Data::default();
        for key in 0..9 {
            data.contacts.push(Contact {
                key: [key; 32],
                ..Contact::default()
            });
        }
        let big = chunks(outgoing(vec![0; termchat_proto::MAX_FILE_BYTES as usize]));
        let mut whole = 0;
        for c in &big {
            for i in 0..9 {
                whole += usize::from(data.take_chunk(i, [19; 32], c.clone(), 0));
            }
        }
        assert!(data.unsaved() <= MAX_UNSAVED, "{}", data.unsaved());
        assert!(whole > 0);
        let dropped = |m: &Msg| m.text.contains("too many unsaved files");
        assert!(data.contacts.iter().any(|c| c.messages.iter().any(dropped)));
    }

    /// Security audit 2026-12-24, finding 2.
    #[test]
    fn a_wipe_takes_the_whole_spool() {
        let dir = std::env::temp_dir().join(format!("termchat-wipe-spool-{}", std::process::id()));
        let state = dir.join("state");
        let nested = spool_dir(&state).join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(&state, b"state").unwrap();
        fs::write(nested.join("left"), b"sealed").unwrap();
        wipe(&state).unwrap();
        assert!(!spool_dir(&state).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("termchat-save-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let first = save_new(&dir, "a.pdf", b"one").unwrap();
        assert_eq!(
            save_new_at(&first, b"replace").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let second = save_new(&dir, "a.pdf", b"two").unwrap();
        let bare = save_new(&dir, ".env", b"x").unwrap();
        let bare2 = save_new(&dir, ".env", b"y").unwrap();
        assert_eq!(first, dir.join("a.pdf"));
        assert_eq!(second, dir.join("a (1).pdf"));
        assert_eq!(bare2, dir.join(".env (1)"));
        assert_eq!(fs::read(&first).unwrap(), b"one");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&second).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for p in [first, second, bare, bare2] {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn overwrite_covers_a_file_larger_than_its_buffer() {
        let dir = std::env::temp_dir().join(format!("termchat-overwrite-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big");
        let len = (1 << 20) + 12_345;
        fs::write(&p, vec![0u8; len]).unwrap();
        let mut f = OpenOptions::new().write(true).open(&p).unwrap();
        overwrite(&mut f, len as u64).unwrap();
        let after = fs::read(&p).unwrap();
        assert_eq!(after.len(), len);
        // The tail past the first megabyte is noise too.
        assert!(after[1 << 20..].iter().any(|&b| b != 0));
        shred(&p).unwrap();
        assert!(!p.exists());
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn invite_codes_admit_once_public_until_renewed_and_old_by_setting() {
        let identity = termchat_proto::Identity {
            ed25519: [1; 32],
            curve25519: [2; 32],
            signature: [3; 64],
        };
        let v2 = |code| Body::ContactRequestV2 {
            identity: identity.clone(),
            nickname: "x".into(),
            note: String::new(),
            code,
        };
        let old = Body::ContactRequest {
            identity: identity.clone(),
            nickname: "x".into(),
            note: String::new(),
        };
        let mut inv = Invites {
            once: vec![[1; 16], [2; 16]],
            public: Some([7; 16]),
        };
        assert!(inv.admit(&v2([2; 16])));
        assert!(!inv.admit(&v2([2; 16])), "a one-time code works once");
        assert_eq!(inv.once, vec![[1; 16]]);
        assert!(inv.admit(&v2([7; 16])) && inv.admit(&v2([7; 16])));
        assert!(!inv.admit(&v2([9; 16])));
        assert!(!inv.admit(&old), "no code, no entry");
        inv.public = None;
        assert!(
            !inv.admit(&v2([7; 16])),
            "a renewed public code stops the old one"
        );
    }

    #[test]
    fn write_is_private_and_wipe_removes_everything() {
        let dir = std::env::temp_dir().join(format!("termchat-test-{}", std::process::id()));
        let path = dir.join("state");
        write_atomic(&path, b"secret").unwrap();
        assert_eq!(permission_warning(&path), None);
        #[cfg(all(unix, not(target_os = "android")))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(permission_warning(&path).is_some());
        }
        write_atomic(&settings_path(&path), b"{}").unwrap();
        write_atomic(&tor_dir(&path).join("state").join("guards"), b"[]").unwrap();
        // A known backup goes; one replaced by another file at its path stays.
        let header = |b: u8| vec![b; 200];
        let (ours, theirs) = (dir.join("ours\nline"), dir.join("theirs"));
        for (p, b) in [(&ours, 1), (&theirs, 2)] {
            write_atomic(p, &header(b)).unwrap();
            remember_backup(&path, p, &header(b)).unwrap();
        }
        write_atomic(&theirs, &header(3)).unwrap();
        // A list line from before 0.62.1 (plain path) is still read.
        let old = dir.join("old");
        write_atomic(&old, &header(4)).unwrap();
        let mut list = fs::read_to_string(backups(&path)).unwrap();
        list.push_str(&format!(
            "{} {}\n",
            B64.encode(file_id(&header(4)).unwrap()),
            fs::canonicalize(&old).unwrap().display()
        ));
        write_atomic(&backups(&path), list.as_bytes()).unwrap();
        // A crash between write and rename leaves a temp file; it goes too.
        fs::write(tmp_of(&path, 7), b"secret").unwrap();
        // A link planted under such a name goes, its target stays whole.
        #[cfg(unix)]
        let victim = {
            let victim = dir.join("victim");
            fs::write(&victim, b"untouched").unwrap();
            std::os::unix::fs::symlink(&victim, tmp_of(&path, 8)).unwrap();
            victim
        };
        wipe(&path).unwrap();
        assert!(!ours.exists() && !old.exists() && theirs.exists() && !backups(&path).exists());
        fs::remove_file(&theirs).unwrap();
        assert!(!path.exists() && tmps_of(&path).is_empty());
        #[cfg(unix)]
        assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        assert!(!settings_path(&path).exists());
        assert!(!tor_dir(&path).exists());
        // Nothing to remove is not an error.
        remove_tor_dir(&path).unwrap();
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn restore_backup_is_shredded_only_when_fresh_salt_matches() {
        let dir =
            std::env::temp_dir().join(format!("termchat-restore-wipe-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("backup");
        let opened = vec![1; 200];
        write_atomic(&backup, &opened).unwrap();
        shred_backup(&backup, &opened);
        assert!(!backup.exists());
        let other = vec![2; 200];
        write_atomic(&backup, &other).unwrap();
        shred_backup(&backup, &opened);
        assert_eq!(fs::read(&backup).unwrap(), other);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_lock_waits_for_the_first() {
        let dir = std::env::temp_dir().join(format!("termchat-lock-{}", std::process::id()));
        let path = dir.join("state");
        let first = lock(&path).unwrap();
        assert!(first.is_some());
        assert!(lock(&path).unwrap().is_none(), "a second client is refused");
        drop(first);
        assert!(lock(&path).unwrap().is_some(), "free again once dropped");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn last_at_orders_most_recent_first() {
        let msg = |at| Msg {
            mine: false,
            text: String::new(),
            at,
            expires_at: None,
            status: Status::Received,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            once: None,
            ..Default::default()
        };
        let new = Contact {
            key: [1; 32],
            added_at: 50,
            ..Default::default()
        };
        let mut old = Contact {
            key: [2; 32],
            added_at: 10,
            ..Default::default()
        };
        old.messages.push(msg(20));
        let mut talking = Contact {
            key: [3; 32],
            ..Default::default()
        };
        talking.hidden.push(msg(90));
        let mut list = [old, new, talking];
        list.sort_by_key(|c| std::cmp::Reverse(c.last_at()));
        let keys: Vec<u8> = list.iter().map(|c| c.key[0]).collect();
        assert_eq!(keys, [3, 1, 2]);
    }

    #[test]
    fn forwarding_takes_text_and_documents_still_held() {
        let text = |t: &str| {
            let mut m = Msg::default();
            m.text = t.into();
            m
        };
        assert!(matches!(text("hi").forwardable(), Some(Forward::Text(t)) if t == "hi"));
        assert!(text("  ").forwardable().is_none());
        let mut notice = text("⚠ 1 message missing");
        notice.status = Status::System;
        assert!(notice.forwardable().is_none());
        let mut gone = text("secret");
        gone.wipe();
        assert!(gone.forwardable().is_none());
        let file = |mine, data: Option<Vec<u8>>| {
            let mut m = text("a.txt");
            m.mine = mine;
            m.file = Some(FileMsg {
                id: 1,
                name: "a.txt".into(),
                size: 2,
                done: 1,
                picture: false,
                book: false,
                voice: Default::default(),
                data,
                large: None,
                carry: None,
                device: None,
            });
            m
        };
        assert!(matches!(
            file(false, Some(b"ok".to_vec())).forwardable(),
            Some(Forward::File(name, bytes)) if name == "a.txt" && bytes == b"ok"
        ));
        assert!(
            file(false, None).forwardable().is_none(),
            "saved: from disk"
        );
        assert!(
            file(true, Some(b"ok".to_vec())).forwardable().is_none(),
            "ours, on its way"
        );
    }

    #[test]
    fn no_history_chats_are_not_saved_and_inflight_sends_fail() {
        let mut data = Data::default();
        let msg = |status| Msg {
            mine: true,
            text: "x".into(),
            at: 0,
            expires_at: None,
            status,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            once: None,
            ..Default::default()
        };
        let mut kept = Contact {
            key: [1; 32],
            ..Default::default()
        };
        kept.messages.push(msg(Status::Sending(1)));
        let mut secret = Contact {
            key: [2; 32],
            ..Default::default()
        };
        secret.no_history = true;
        secret.messages.push(msg(Status::Sent));
        secret.draft = "half a secret".into();
        secret.later.push(Later {
            at: u64::MAX,
            text: "later secret".into(),
            ..Default::default()
        });
        kept.draft = "see you at".into();
        data.contacts = vec![kept, secret];

        let back = Data::from_json(&data.to_json(&[]).unwrap()).unwrap();
        assert!(back.contacts[1].messages.is_empty());
        assert_eq!(back.contacts[0].draft, "see you at");
        assert!(
            back.contacts[1].draft.is_empty(),
            "no-history drafts stay in memory"
        );
        assert!(back.contacts[1].later.is_empty());
        assert!(matches!(
            back.contacts[0].messages[0].status,
            Status::Failed(_)
        ));
    }

    #[test]
    fn event_registers_use_sequence_then_device_and_keep_withdrawals() {
        let mut event = Event::new(1, None, None, None);
        let low = Rsvp {
            member: [7; 32],
            device: [1; 32],
            seq: 1,
            answer: proto::RSVP_GOING,
        };
        let high = Rsvp {
            device: [2; 32],
            ..low.clone()
        };
        assert_eq!(event.set_rsvp(low.clone()), Ok(true));
        assert_eq!(event.set_rsvp(high), Ok(true));
        assert_eq!(event.rsvps[0].device, [2; 32]);
        assert_eq!(event.set_rsvp(low), Ok(false));

        let withdraw = Rsvp {
            member: [7; 32],
            device: [1; 32],
            seq: 2,
            answer: proto::RSVP_WITHDRAW,
        };
        assert_eq!(event.set_rsvp(withdraw), Ok(true));
        let stale = Rsvp {
            member: [7; 32],
            device: [9; 32],
            seq: 1,
            answer: proto::RSVP_GOING,
        };
        assert_eq!(event.set_rsvp(stale), Ok(false));
        assert_eq!(event.rsvps[0].answer, proto::RSVP_WITHDRAW);

        assert!(event.apply_change(
            [2; 32],
            1,
            &proto::EventUpdate::Time {
                starts_at: 10,
                duration: None,
            },
        ));
        assert!(!event.apply_change(
            [1; 32],
            1,
            &proto::EventUpdate::Time {
                starts_at: 20,
                duration: None,
            },
        ));
        assert_eq!(event.starts_at, 10);
    }

    #[test]
    fn a_contact_changes_only_its_own_messages() {
        let mut c = Contact::default();
        for (mine, id) in [(true, 1), (false, 2)] {
            c.messages.push(Msg {
                mine,
                text: "said".into(),
                status: Status::Received,
                file: None,
                poll: None,
                event: None,
                id: Some(id),
                once: None,
                ..Default::default()
            });
        }
        let edit = |id| Body::Edit {
            id,
            text: "forged".into(),
        };
        // Our message 1, named as theirs: nothing happens.
        assert!(!c.change(edit(1)));
        assert!(!c.change(Body::Delete { id: 1 }));
        assert_eq!(c.messages[0].text, "said");
        // A reaction outside the set is not one.
        let ours = Ref {
            id: 1,
            theirs: true,
        };
        let react = |reaction| Body::React {
            target: ours,
            reaction,
        };
        assert!(!c.change(react(Some(termchat_proto::REACTIONS))));
        assert!(c.change(react(Some(0))));
        assert_eq!(c.messages[0].their_reaction, Some(0));
        assert!(c.change(edit(2)));
        assert!(c.messages[1].edited);
        assert!(c.change(Body::Delete { id: 2 }));
        assert!(c.messages[1].deleted && c.messages[1].text.is_empty());
        // Gone: no more edits.
        assert!(!c.change(edit(2)));
    }

    /// ADR-087: a restore keeps what it can prove. Our devices start over
    /// with a newer list of the primary alone; codes, given introductions
    /// and older backups' join state go; each group waits, our dropped
    /// devices noted for its move.
    #[test]
    fn a_restore_starts_from_what_it_can_prove() {
        let mut core = termchat_core::Client::default();
        let me = core.identity();
        let laptop = termchat_core::Client::default().identity();
        core.add_contact(&laptop).unwrap();
        let (bob, code) = ([2; 32], [3; 16]);
        let addr = Addr {
            relay_url: "wss://relay.invalid/".into(),
            onion_url: None,
            send_id: [4; 16],
        };
        let old = DeviceList {
            identity: me.ed25519,
            no: 7,
            devices: Vec::new(),
            signature: [0; 64],
        };
        let mut d = Data {
            devices: Some(old.clone()),
            device_labels: vec![(laptop.ed25519, "laptop".into())],
            link_code: Some(code),
            changed_since_backup: true,
            ..Data::default()
        };
        d.contacts.push(Contact {
            key: laptop.ed25519,
            own: true,
            ..Contact::default()
        });
        d.contacts.push(Contact {
            key: bob,
            siblings: vec![(laptop.ed25519, addr)],
            siblings_told: vec![laptop.ed25519],
            ..Contact::default()
        });
        d.invites.once.push(code);
        let granted = IntroPart::Granted {
            alice: bob,
            bob,
            code,
            profile: None,
            sent: true,
        };
        let asking = IntroPart::Asking { bob, carol: bob };
        for (id, part) in [(1, granted), (2, asking)] {
            d.intros.push(Intro { id, at: 0, part });
        }
        d.profiles.push(Profile {
            key: [5; 32],
            code: Some(code),
            state: "its keys".into(),
            ..Profile::default()
        });
        d.profiles.push(Profile {
            key: [6; 32],
            ..Profile::default()
        });
        d.group_join_codes.push(GroupJoinCode {
            group: [7; 16],
            code,
            queue: [0; 16],
            issued_at: 0,
            expires_at: 0,
        });
        d.join_admissions.push(JoinAdmission {
            group: [7; 16],
            applicant: bob,
            reply_send_id: [0; 16],
            deadline: 0,
            grant: None,
            answer: None,
        });
        d.groups.push(Group {
            id: [7; 16],
            member_devices: vec![(me.ed25519, old, vec![(laptop.ed25519, [8; 16])])],
            ..Group::default()
        });
        d.groups.push(Group {
            id: [8; 16],
            left: true,
            ..Group::default()
        });

        d.reset_after_restore(&mut core).unwrap();
        // Before any link is up: a member's key may come over a chat first.
        assert!(core.group_index(&[7; 16]).is_some());
        let list = d.devices.clone().unwrap();
        assert_eq!(list.devices.len(), 1);
        assert_eq!(list.devices[0].ed25519, me.ed25519);
        assert!(list.no > 7 + (1 << 32) && list.no > crate::engine::now() << 16);
        assert!(termchat_core::verify_devices(&list).is_ok());
        assert_eq!(d.contacts.len(), 1);
        assert!(d.contacts[0].siblings.is_empty() && d.contacts[0].siblings_told.is_empty());
        assert!(core.curve_of(&laptop.ed25519).is_none());
        assert!(d.device_labels.is_empty() && d.link_code.is_none());
        assert!(d.invites.once.is_empty());
        assert!(matches!(d.intros[..], [Intro { id: 2, .. }]));
        assert_eq!(d.profiles.len(), 1);
        assert_eq!(d.profiles[0].key, [6; 32]);
        assert!(d.group_join_codes.is_empty() && d.join_admissions.is_empty());
        assert!(!d.changed_since_backup);
        let g = &d.groups[0];
        assert!(g.restore_hold);
        assert_eq!(g.pending_removals, [laptop.ed25519]);
        assert_eq!(g.member_devices, [(me.ed25519, list, Vec::new())]);
        let lines: Vec<_> = g.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(lines, [RESTORE_HOLD_LINE]);
        assert!(!d.groups[1].restore_hold && d.groups[1].messages.is_empty());

        // No number left to sign with: the restore stops, nothing half done.
        d.devices.as_mut().unwrap().no = u64::MAX - 1;
        assert!(d.reset_after_restore(&mut core).is_err());
    }
}
