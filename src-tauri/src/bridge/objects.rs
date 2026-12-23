//! A light object table for the "Objects nearby" list.
//!
//! The sim streams region contents on arrival, so tracking starts at login and the
//! table is cleared on teleport. One region only (EnableSimulator is ignored).
//!
//! Stores id, position, owner, parent, and flags - not mesh, textures, or inventory.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

/// PCode for a primitive; avatars (47) are tracked for parenting but not listed.
pub const PCODE_PRIM: u8 = 9;
pub const PCODE_AVATAR: u8 = 47;

/// Don't let a busy region grow the table without bound.
///
/// Set at a region's default prim allowance rather than a round guess: below that we'd be
/// dropping objects that genuinely exist, which is the one thing this list must not do.
/// A row is around 100 bytes, so the ceiling is ten megabytes - and only a region
/// that is truly full gets anywhere near it.
const MAX_OBJECTS: usize = 100000;

/// Longest parent chain any walk will follow. A real linkset is at most 32
/// deep; anything longer is a cycle left behind by a recycled local id.
const PARENT_CHAIN_CAP: usize = 33;

/// One tracked object, kept deliberately small: a busy region can mean thousands of
/// these, and they live for as long as you're in the region.
///
/// The ids are raw 16-byte keys rather than the 36-character strings they're usually
/// written as - that alone saves two heap allocations and ~45 bytes per object, and
/// the compressed update hands us the bytes anyway, so no conversion is needed on the
/// way in. The description isn't stored at all: only the detail view wants it, and
/// that reads it straight from the sim's reply.
#[derive(Debug, Clone)]
pub struct ObjectRow {
    pub local_id: u32,
    pub full_id: [u8; 16],
    pub owner_id: [u8; 16],
    /// Who made it. Only the full ObjectProperties reply carries this, so it stays zero
    /// until the properties round-trip finishes.
    pub creator_id: [u8; 16],
    pub parent_id: u32,
    /// PCode from the sim. Only primitives (9) appear in the nearby list.
    pub pcode: u8,
    /// Position in the parent's frame (the region's, for a root), metres.
    pub pos: [f32; 3],
    /// Rotation in the same frame: x, y and z of a unit quaternion whose w
    /// is not negative, in 32767ths. Six bytes that fit the row's padding,
    /// where three floats would have grown every row.
    pub rot: [i16; 3],
    /// Filled in later, from the properties reply. Boxed so an unnamed object costs a
    /// pointer rather than a full String.
    pub name: Option<Box<str>>,
    pub sale_price: i32,
    pub sale_type: u8,
    /// The sim's UpdateFlags word. Decides which row actions make sense.
    pub flags: u32,
    /// llSetClickAction, from the update itself. See `CLICK_ACTION_PAY`.
    pub click_action: u8,
    /// ObjectUpdate State byte. Non-zero means worn attachment.
    pub attachment_state: u8,
    /// True once properties have arrived, so we ask only once per object.
    pub have_props: bool,
    /// True once a request has gone out. Stops the drain re-asking the same ids
    /// before replies land.
    pub asked_props: bool,
    /// When `asked_props` was set, so unanswered rows can be retried (30s).
    pub props_asked_ms: u64,
}

impl Default for ObjectRow {
    fn default() -> Self {
        Self {
            local_id: 0,
            full_id: [0u8; 16],
            owner_id: [0u8; 16],
            creator_id: [0u8; 16],
            parent_id: 0,
            pcode: PCODE_PRIM,
            pos: [0.0; 3],
            rot: [0; 3],
            name: None,
            sale_price: 0,
            sale_type: 0,
            flags: 0,
            click_action: 0,
            attachment_state: 0,
            have_props: false,
            asked_props: false,
            props_asked_ms: 0,
        }
    }
}

/// Sim-to-viewer object flags we act on.
pub const FLAGS_USE_PHYSICS: u32 = 1 << 0;
pub const FLAGS_SCRIPTED: u32 = 1 << 6;
pub const FLAGS_HANDLE_TOUCH: u32 = 1 << 7;
pub const FLAGS_TAKES_MONEY: u32 = 1 << 9;
pub const FLAGS_TEMPORARY_ON_REZ: u32 = 1 << 29;

/// The one click action a row acts on: a click that pays.
pub const CLICK_ACTION_PAY: u8 = 3;

/// Permission bits decoded for the object detail view.
pub const PERM_TRANSFER: i64 = 0x00002000;
pub const PERM_MODIFY: i64 = 0x00004000;
pub const PERM_COPY: i64 = 0x00008000;

/// Type filters for the nearby objects list (applied in the core).
#[derive(Clone, Copy, Debug)]
pub struct ListFilters {
    pub include_attachments: bool,
    pub include_physical: bool,
}

impl Default for ListFilters {
    fn default() -> Self {
        Self {
            include_attachments: false,
            include_physical: true,
        }
    }
}

/// Human-readable modify / copy / transfer from an object permission mask.
pub fn perm_mask_text(mask: i64) -> String {
    let mut out = String::with_capacity(24);
    if mask & PERM_MODIFY != 0 {
        out.push_str("modify");
    }
    if mask & PERM_COPY != 0 {
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str("copy");
    }
    if mask & PERM_TRANSFER != 0 {
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str("transfer");
    }
    if out.is_empty() {
        "none".to_string()
    } else {
        out
    }
}

impl ObjectRow {
    pub fn is_listable(&self) -> bool {
        self.pcode == PCODE_PRIM
    }

    /// Would a touch reach a script? We only list root prims, so there is no parent
    /// to consult. PAY and BUY imply a scripted handler.
    pub fn can_touch(&self) -> bool {
        self.flags & FLAGS_HANDLE_TOUCH != 0
    }

    /// True when FLAGS_TAKES_MONEY is set or the click action is PAY.
    pub fn can_pay(&self) -> bool {
        self.flags & FLAGS_TAKES_MONEY != 0 || self.click_action == CLICK_ACTION_PAY
    }
}

/// 16 raw bytes as the canonical UUID string, for the UI.
pub fn id_string(b: &[u8; 16]) -> String {
    crate::bridge::util::format_uuid_bytes(b)
}

/// Parse a UUID string (with or without dashes) into raw bytes.
pub fn id_bytes(s: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut slot = 0usize;
    let mut pending: Option<u8> = None;
    for b in s.bytes() {
        if !b.is_ascii_hexdigit() {
            continue;
        }
        match pending {
            None => pending = Some(b),
            Some(hi) => {
                let hi = match hi {
                    b'0'..=b'9' => hi - b'0',
                    b'a'..=b'f' => hi - b'a' + 10,
                    b'A'..=b'F' => hi - b'A' + 10,
                    _ => return [0u8; 16],
                };
                let lo = match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    b'A'..=b'F' => b - b'A' + 10,
                    _ => return [0u8; 16],
                };
                if slot >= 16 {
                    return [0u8; 16];
                }
                out[slot] = (hi << 4) | lo;
                slot += 1;
                pending = None;
            }
        }
    }
    if slot == 16 && pending.is_none() {
        out
    } else {
        [0u8; 16]
    }
}

fn is_zero_id(b: &[u8; 16]) -> bool {
    b.iter().all(|x| *x == 0)
}

/// Read a little-endian f32 vector at `off`, if the slice is long enough and
/// holds numbers: a NaN or an infinity is no position, and one that reached
/// a distance would have no place in the order the lists are sorted by.
fn vec3_at(b: &[u8], off: usize) -> Option<[f32; 3]> {
    if b.len() < off + 12 {
        return None;
    }
    let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let v = [f(off), f(off + 4), f(off + 8)];
    v.iter().all(|x| x.is_finite()).then_some(v)
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    if b.len() < off + 4 {
        return None;
    }
    Some(u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
}

/// Position out of a full ObjectUpdate's packed ObjectData blob.
///
/// The blob's LENGTH names its layout: avatar forms (76, or 140 with appended
/// extended data) lead with a 16-byte collision plane before the position;
/// object forms (60 / 124) start straight at it. Reading an avatar blob at
/// offset 0 yields the plane's normal - (0,0,1) on flat ground - which is how
/// every avatar in the region once ended up "standing" at the region corner.
/// The 16-bit quantized forms (48 avatar / 32 object) follow the same rule.
pub fn position_from_object_data(data: &[u8]) -> Option<[f32; 3]> {
    match data.len() {
        76 | 140 => vec3_at(data, 16),
        60 | 124 => vec3_at(data, 0),
        48 => quantized_pos_at(data, 16),
        32 => quantized_pos_at(data, 0),
        _ => None,
    }
}

/// Rotation out of a full ObjectUpdate blob, as x, y, z, w. It follows the
/// position, the velocity and the acceleration, so where it stands goes by
/// the blob's length like the position does.
pub fn rotation_from_object_data(data: &[u8]) -> Option<[f32; 4]> {
    match data.len() {
        76 | 140 => packed_quat_at(data, 52),
        60 | 124 => packed_quat_at(data, 36),
        48 => quantized_quat_at(data, 34),
        32 => quantized_quat_at(data, 18),
        _ => None,
    }
}

/// A rotation the wire packs into three floats: x, y and z of a unit
/// quaternion, its w - never negative - left for the reader to work out.
fn packed_quat_at(b: &[u8], off: usize) -> Option<[f32; 4]> {
    let v = vec3_at(b, off)?;
    let w2 = (1.0 - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])).max(0.0);
    Some([v[0], v[1], v[2], w2.sqrt()])
}

/// A rotation the wire packs into four 16-bit steps over -1..1.
fn quantized_quat_at(b: &[u8], off: usize) -> Option<[f32; 4]> {
    let raw = b.get(off..off + 8)?;
    let part = |i: usize| u16_to_f32(u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]), -1.0, 1.0);
    Some([part(0), part(1), part(2), part(3)])
}

/// A rotation as a row keeps it. q and -q turn a vector the same way: with
/// w kept from going negative, three numbers say all four. Four numbers
/// that are no rotation - all zero, or one not finite - come out as no turn
/// at all: their division leaves nothing a whole number can hold.
pub fn pack_rot(q: [f32; 4]) -> [i16; 3] {
    let len = q.iter().map(|c| c * c).sum::<f32>().sqrt();
    let scale = if q[3] < 0.0 { -32767.0 } else { 32767.0 } / len;
    [0, 1, 2].map(|i| (q[i] * scale).round() as i16)
}

/// `v` turned by a rotation a row keeps.
fn rotate(rot: [i16; 3], v: [f32; 3]) -> [f32; 3] {
    let u = rot.map(|c| f32::from(c) / 32767.0);
    let w = (1.0 - (u[0] * u[0] + u[1] * u[1] + u[2] * u[2])).max(0.0).sqrt();
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    };
    let t = cross(u, v).map(|c| 2.0 * c);
    let ut = cross(u, t);
    [0, 1, 2].map(|i| v[i] + w * t[i] + ut[i])
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Decode one ObjectUpdateCompressed data blob (compressed, non-terse layout).
pub fn decode_compressed(data: &[u8]) -> Option<(ObjectRow, bool)> {
    if data.len() < 84 {
        return None;
    }
    let mut full_id = [0u8; 16];
    full_id.copy_from_slice(data.get(0..16)?);
    let local_id = u32_at(data, 16)?;
    let pcode = *data.get(20)?;
    if pcode != PCODE_PRIM && pcode != PCODE_AVATAR {
        return None;
    }
    // State@21 CRC@22 Material@26 ClickAction@27 Scale@28 Pos@40 Rot@52 Special@64 Owner@68
    let attachment_state = *data.get(21)?;
    let click_action = *data.get(27)?;
    let pos = vec3_at(data, 40)?;
    let rot = packed_quat_at(data, 52).map(pack_rot).unwrap_or_default();
    let special = u32_at(data, 64)?;
    let mut owner_id = [0u8; 16];
    owner_id.copy_from_slice(data.get(68..84)?);
    let mut off = 84usize;
    if special & 0x80 != 0 {
        if data.len() < off + 12 {
            return None;
        }
        off += 12; // Omega
    }
    let has_parent = special & 0x20 != 0 && data.len() >= off + 4;
    let parent_id = if has_parent {
        u32_at(data, off).unwrap_or(0)
    } else {
        0
    };
    Some((
        ObjectRow {
            local_id,
            full_id,
            owner_id,
            parent_id,
            pcode,
            pos,
            rot,
            click_action,
            attachment_state,
            ..Default::default()
        },
        has_parent,
    ))
}

/// The name-value lines an ObjectUpdateCompressed blob carries, when it has
/// any. Everything between the owner and those lines says its own length, so
/// a blob that does not add up has none to give.
pub fn compressed_name_values(data: &[u8]) -> Option<Cow<'_, str>> {
    let special = u32_at(data, 64)?;
    if special & 0x100 == 0 {
        return None;
    }
    let mut off = 84usize;
    if special & 0x80 != 0 {
        off += 12; // Omega
    }
    if special & 0x20 != 0 {
        off += 4; // ParentID
    }
    if special & 0x2 != 0 {
        off += 1; // which tree
    } else if special & 0x1 != 0 {
        off = past_sized(data, off + 4)?; // a size, then data under a size of its own
    }
    if special & 0x4 != 0 {
        off = past_text(data, off)? + 4; // hover text, then its colour
    }
    if special & 0x200 != 0 {
        off = past_text(data, off)?; // media address
    }
    if special & 0x8 != 0 {
        off += 86; // particle system, in its fixed form
    }
    let params = *data.get(off)?;
    off += 1;
    for _ in 0..params {
        off = past_sized(data, off + 2)?; // the kind, then the block
    }
    if special & 0x10 != 0 {
        off += 25; // sound: its id, gain, flags and radius
    }
    let rest = data.get(off..)?;
    let end = rest.iter().position(|b| *b == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]))
}

/// Where the bytes after a block that leads with its own length begin.
fn past_sized(data: &[u8], off: usize) -> Option<usize> {
    let len = u32_at(data, off)? as usize;
    let end = off.checked_add(4)?.checked_add(len)?;
    (end <= data.len()).then_some(end)
}

/// Where the bytes after a text that ends in a NUL begin.
fn past_text(data: &[u8], off: usize) -> Option<usize> {
    let end = data.get(off..)?.iter().position(|b| *b == 0)?;
    Some(off + end + 1)
}

/// The inventory item an attachment was put on from, out of the name-value
/// lines its update carries. A line reads the name, what kind of value it
/// has and who may see it, then the value; the last line under the name
/// decides, and an id that is none names no item.
pub fn attach_item_of(name_values: &str) -> Option<[u8; 16]> {
    let id = name_values.lines().rev().find_map(|line| {
        let mut words = line.split_ascii_whitespace();
        (words.next() == Some("AttachItemID")).then(|| words.last().map(id_bytes).unwrap_or_default())
    })?;
    (!is_zero_id(&id)).then_some(id)
}

/// Decode ImprovedTerseObjectUpdate `Data`: LocalID, State, agent flag, optional
/// collision plane, then a full-precision parent-relative position. Velocity
/// and acceleration (six bytes each) stand between it and the rotation, which
/// a blob cut short of it does not give.
pub fn decode_terse_improved(data: &[u8]) -> Option<(u32, [f32; 3], Option<[i16; 3]>)> {
    if data.len() < 18 {
        return None;
    }
    let local_id = u32_at(data, 0)?;
    let agent = *data.get(5)?;
    let pos_off = if agent != 0 {
        if data.len() < 34 {
            return None;
        }
        22
    } else {
        6
    };
    let pos = vec3_at(data, pos_off)?;
    let rot = quantized_quat_at(data, pos_off + 24).map(pack_rot);
    Some((local_id, pos, rot))
}

const REGION_SIZE: f32 = 256.0;
const REGION_MIN_HEIGHT: f32 = 0.0;
const REGION_MAX_HEIGHT: f32 = 4096.0;

fn u16_to_f32(v: u16, min: f32, max: f32) -> f32 {
    min + (max - min) * (f32::from(v) / 65535.0)
}

/// 16-bit quantised position at `off` in an ObjectUpdate ObjectData blob.
fn quantized_pos_at(data: &[u8], off: usize) -> Option<[f32; 3]> {
    if data.len() < off + 6 {
        return None;
    }
    Some([
        u16_to_f32(
            u16::from_le_bytes([data[off], data[off + 1]]),
            -0.5 * REGION_SIZE,
            1.5 * REGION_SIZE,
        ),
        u16_to_f32(
            u16::from_le_bytes([data[off + 2], data[off + 3]]),
            -0.5 * REGION_SIZE,
            1.5 * REGION_SIZE,
        ),
        u16_to_f32(
            u16::from_le_bytes([data[off + 4], data[off + 5]]),
            REGION_MIN_HEIGHT,
            REGION_MAX_HEIGHT,
        ),
    ])
}

/// The table itself, plus the bookkeeping the list command needs.
#[derive(Debug, Clone)]
pub struct ObjectTable {
    rows: HashMap<u32, ObjectRow>,
    /// LocalIDs of rows thrown away on the way out of a region - see
    /// `clear_for_teleport`. Empty unless a teleport is in flight.
    dropped: Vec<u32>,
    /// Which region those ids belong to. LocalIDs mean nothing outside it.
    dropped_region: (i64, i64),
    /// Every local id the sim listed in ObjectUpdateCached for this region.
    /// The sim only broadcasts that list once on arrival; Load re-asks for any
    /// we still do not have rows for.
    cached_ids: HashSet<u32>,
    /// Coarse avatar positions from CoarseLocationUpdate (1 m XY, 4 m Z steps).
    /// Used when an attachment's wearer never got a full ObjectUpdate row.
    coarse_agents: HashMap<[u8; 16], [f32; 3]>,
    /// The inventory item each worn object was put on from, by local id, as
    /// its updates name it. Beside the rows and not in them: few objects in
    /// a region are worn, and every row would have paid for the field.
    worn_items: HashMap<u32, [u8; 16]>,
}

impl Default for ObjectTable {
    fn default() -> Self {
        Self {
            rows: HashMap::new(),
            dropped: Vec::new(),
            dropped_region: (0, 0),
            cached_ids: HashSet::new(),
            coarse_agents: HashMap::new(),
            worn_items: HashMap::new(),
        }
    }
}

/// What an avatar wears, as far as the updates of its attachments say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Worn {
    /// The inventory items of the attachments that name one.
    pub items: HashSet<[u8; 16]>,
    /// How many attachments name no item.
    pub unknown: usize,
}

impl ObjectTable {
    /// Forget everything. Assigning a fresh map rather than calling `clear` hands the
    /// buckets back to the allocator instead of holding a busy region's worth of
    /// capacity for the rest of the session.
    pub fn clear(&mut self) {
        self.rows = HashMap::new();
        self.worn_items = HashMap::new();
        self.cached_ids.clear();
        self.coarse_agents.clear();
        self.forget_dropped();
    }

    /// Remember local ids from ObjectUpdateCached even before we have rows.
    pub fn note_cached_ids(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if id != 0 {
                self.cached_ids.insert(id);
            }
        }
    }

    pub fn cached_id_count(&self) -> usize {
        self.cached_ids.len()
    }

    /// The cached local ids the sim announced but we have no row for: what
    /// Load asks for again.
    pub fn ids_missing_rows_all(&self) -> Vec<u32> {
        self.cached_ids
            .iter()
            .filter(|id| !self.rows.contains_key(id))
            .copied()
            .collect()
    }

    /// Best region position for distance filtering: a root's update position
    /// is authoritative (it arrives region-relative on the wire); children
    /// resolve through the actual parent chain.
    pub fn region_pos(&self, local_id: u32) -> Option<[f32; 3]> {
        let root_id = self.root_local_id(local_id);
        let root_pos = self.resolve_root_region_pos(root_id)?;
        self.carried_up(local_id, [0.0; 3], Some((root_id, root_pos)))
    }

    /// Note the inventory item the update of a worn object names. An update
    /// that names none leaves what an earlier one said: the lines of an
    /// object stand until others take their place.
    pub fn note_worn_item(&mut self, local_id: u32, item: Option<[u8; 16]>) {
        let Some(item) = item else {
            return;
        };
        if self.rows.contains_key(&local_id) {
            self.worn_items.insert(local_id, item);
        }
    }

    /// What hangs directly off the given avatar, by the inventory items it
    /// was put on from. Used after arriving in a region to judge what the
    /// sim brought back of the worn outfit. An object put on for a while by
    /// a script comes from no item - the sim names the object itself in
    /// that place - and is left out: it stands for nothing in an outfit.
    pub fn worn_by(&self, agent_id: &str) -> Worn {
        let mut worn = Worn::default();
        let Some(avatar) = self.agent_local_id(agent_id) else {
            return worn;
        };
        for row in self.rows.values().filter(|r| r.parent_id == avatar) {
            match self.worn_items.get(&row.local_id) {
                Some(item) if *item == row.full_id => {}
                Some(item) => {
                    worn.items.insert(*item);
                }
                None => worn.unknown += 1,
            }
        }
        worn
    }

    /// Best known region position for a resident: their avatar row when we
    /// track it (exact), else the coarse radar spot.
    pub fn resident_region_pos(&self, agent_id: &str) -> Option<[f32; 3]> {
        if let Some(pos) = self.agent_region_pos(agent_id) {
            return Some(pos);
        }
        let id = id_bytes(agent_id);
        if is_zero_id(&id) {
            return None;
        }
        self.coarse_agents.get(&id).copied()
    }

    /// Remember a resident's coarse position from CoarseLocationUpdate (radar).
    /// It stays in its own map: a coarse spot is quantized to whole meters and
    /// must never overwrite an avatar row's precise update position - rows win,
    /// coarse is the fallback for residents we hold no row for.
    pub fn note_coarse_agent(&mut self, agent_id: &str, pos: [f32; 3]) {
        let id = id_bytes(agent_id);
        if is_zero_id(&id) {
            return;
        }
        self.coarse_agents.insert(id, pos);
    }

    /// Best region position for list distance: object resolution, then attachment
    /// fallbacks via avatar rows or coarse radar.
    pub fn region_pos_for_list(&self, local_id: u32) -> Option<[f32; 3]> {
        if let Some(pos) = self.region_pos(local_id) {
            return Some(pos);
        }
        self.attachment_fallback_pos(local_id)
    }

    fn attachment_fallback_pos(&self, local_id: u32) -> Option<[f32; 3]> {
        let root = self.root_local_id(local_id);
        if !self.is_attachment(root) {
            return None;
        }
        self.attachment_region_pos(root)
    }

    /// Region position for a worn attachment root: where its wearer is, and
    /// as far from there as the attachment says. The wearer's row answers
    /// when it can be carried up to the region. One whose seat is not held
    /// says only where on that seat the wearer sits, which is no place in the
    /// region: the radar's spot answers then, as it does for a wearer with no
    /// row at all.
    fn attachment_region_pos(&self, root_id: u32) -> Option<[f32; 3]> {
        let row = self.rows.get(&root_id)?;
        let wearer = match self.attachment_anchor_avatar(root_id) {
            Some(avatar_id) => self
                .frame_to_region(avatar_id, [0.0; 3])
                .or_else(|| self.coarse_agents.get(&self.rows.get(&avatar_id)?.full_id).copied()),
            None => self.coarse_agents.get(&row.owner_id).copied(),
        };
        wearer.map(|at| add(at, row.pos))
    }

    /// Region position for a linkset root. The sim's own update position is
    /// the truth for a root; only attachments need anchoring to their wearer.
    fn resolve_root_region_pos(&self, root_id: u32) -> Option<[f32; 3]> {
        let actual_root = self.root_local_id(root_id);
        let row = self.rows.get(&actual_root)?;
        if self.is_attachment(actual_root) {
            return self.attachment_region_pos(actual_root);
        }
        if row.parent_id != 0 {
            return None;
        }
        Some(row.pos)
    }

    /// Where a point given in the frame of the row `id` is in the region:
    /// every row on the way up turns it by its own rotation and moves it by
    /// its own position, as far as a row without a parent. Bounded like
    /// `root_local_id`: the sim recycles local ids, so a stale parent link
    /// can close a cycle (A -> B -> A), and an unbounded walk there
    /// overflowed the stack and took the whole app down. Past the cap there
    /// is no root to anchor to, so the position is unknown.
    pub fn frame_to_region(&self, id: u32, at: [f32; 3]) -> Option<[f32; 3]> {
        self.carried_up(id, at, None)
    }

    /// The walk of `frame_to_region`. `root` names a row whose place the
    /// caller knows better than the row does (what is worn is put where its
    /// wearer is): the walk ends there, the point turned as that row is and
    /// set where the caller says the row stands.
    fn carried_up(&self, mut id: u32, mut at: [f32; 3], root: Option<(u32, [f32; 3])>) -> Option<[f32; 3]> {
        for _ in 0..PARENT_CHAIN_CAP {
            let row = self.rows.get(&id)?;
            at = rotate(row.rot, at);
            match root {
                Some((root_id, root_pos)) if id == root_id => return Some(add(root_pos, at)),
                _ => at = add(row.pos, at),
            }
            if row.parent_id == 0 {
                return Some(at);
            }
            id = row.parent_id;
        }
        None
    }

    /// Drop the rows on the way out of a region, but keep their LocalIDs.
    ///
    /// A sim only describes its contents when you arrive, so if the teleport fails
    /// we'd be left standing in the old region with an empty list and no way to ask
    /// for it back. Four bytes per object - 400 KB at the cap, against the rows
    /// themselves - buys a second chance via RequestMultipleObjects. See
    /// `take_dropped`.
    pub fn clear_for_teleport(&mut self, region: (i64, i64)) {
        self.dropped = self.rows.keys().copied().collect();
        self.dropped_region = region;
        self.rows = HashMap::new();
        self.worn_items = HashMap::new();
    }

    /// Take up to `limit` of the ids kept by `clear_for_teleport`, so a stalled
    /// teleport can be recovered from a batch at a time rather than in one blast.
    ///
    /// Only while we're still in the region they came from: LocalIDs are region-scoped,
    /// so asking a new sim about them would be meaningless at best and a collision with
    /// somebody else's object at worst. If the region has changed they're forgotten.
    pub fn take_dropped(&mut self, region: (i64, i64), limit: usize) -> Vec<u32> {
        if self.dropped_region != region {
            self.forget_dropped();
            return Vec::new();
        }
        let n = limit.min(self.dropped.len());
        self.dropped.drain(..n).collect()
    }

    /// The teleport worked, so the ids belong to a region we've left.
    pub fn forget_dropped(&mut self) {
        self.dropped = Vec::new();
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Merge fields from a partial ObjectUpdate that carried no decodable position.
    pub fn merge_partial(
        &mut self,
        local_id: u32,
        parent_id: u32,
        flags: u32,
        click_action: u8,
        attachment_state: u8,
    ) {
        if let Some(existing) = self.rows.get_mut(&local_id) {
            // Partial updates may send ParentID 0 when the field is absent; avatars
            // must still accept an explicit stand-up (ParentID 0).
            if parent_id != 0 || existing.parent_id == 0 || existing.pcode == PCODE_AVATAR {
                existing.parent_id = parent_id;
            }
            if flags != 0 {
                existing.flags = flags;
            }
            existing.click_action = click_action;
            existing.attachment_state = attachment_state;
        }
    }

    /// Merge a decoded update, keeping any properties we've already fetched.
    pub fn upsert(&mut self, row: ObjectRow) {
        self.upsert_inner(row, true);
    }

    /// Merge a compressed ObjectUpdate blob. ParentID is optional in the blob; when it is
    /// absent we must not wipe a link we already learned from a fuller update.
    pub fn upsert_compressed(&mut self, row: ObjectRow, has_parent_field: bool) {
        self.upsert_inner(row, has_parent_field);
    }

    fn upsert_inner(&mut self, row: ObjectRow, has_parent_field: bool) {
        if self.rows.len() >= MAX_OBJECTS && !self.rows.contains_key(&row.local_id) {
            // Say so rather than quietly under-report the region. Once is enough - this
            // would otherwise fire for every further update in a full region.
            if self.rows.len() == MAX_OBJECTS {
                crate::dlog!("object table full at {MAX_OBJECTS}; further objects ignored");
            }
            return;
        }
        // The sim recycles local ids. A different FullID on a known local id
        // means a brand-new tenant: nothing learned about the old object (name,
        // props, attachment state) may leak onto it, and any children still
        // pointing here belonged to the OLD linkset - grouping them under the
        // newcomer painted unrelated objects as one linkset in the nearby list.
        let recycled = self
            .rows
            .get(&row.local_id)
            .is_some_and(|e| !is_zero_id(&row.full_id) && !is_zero_id(&e.full_id) && e.full_id != row.full_id);
        if recycled {
            self.remove_descendants(row.local_id);
            self.rows.remove(&row.local_id);
            self.worn_items.remove(&row.local_id);
            self.cached_ids.insert(row.local_id);
            self.rows.insert(row.local_id, row);
            return;
        }
        match self.rows.get_mut(&row.local_id) {
            Some(existing) => {
                self.cached_ids.insert(row.local_id);
                existing.full_id = row.full_id;
                if has_parent_field {
                    existing.parent_id = row.parent_id;
                } else if row.parent_id != 0 {
                    existing.parent_id = row.parent_id;
                } else if existing.pcode == PCODE_AVATAR {
                    // Uncompressed stand-up sends ParentID 0 explicitly; movement-only
                    // compressed updates omit the field and must not undo that.
                }
                existing.pos = row.pos;
                existing.rot = row.rot;
                existing.click_action = row.click_action;
                // Every update says where the object is worn, and a zero says
                // nowhere: what is taken off and left on the ground is worn no more.
                existing.attachment_state = row.attachment_state;
                // A cached-id update carries flags but no blob, so don't let a zero from
                // one message wipe what a fuller one told us.
                if row.flags != 0 {
                    existing.flags = row.flags;
                }
                if !is_zero_id(&row.owner_id) {
                    existing.owner_id = row.owner_id;
                }
            }
            None => {
                self.cached_ids.insert(row.local_id);
                self.rows.insert(row.local_id, row);
            }
        }
    }

    /// Do we already know this object? Lets the cached-update path ask only for the
    /// ones we're missing.
    pub fn contains(&self, local_id: u32) -> bool {
        self.rows.contains_key(&local_id)
    }

    /// Apply a movement update (parent-relative or region-local, same as the
    /// sim). One too short to say how the object is turned leaves that be.
    pub fn update_movement(&mut self, local_id: u32, pos: [f32; 3], rot: Option<[i16; 3]>) {
        if let Some(row) = self.rows.get_mut(&local_id) {
            row.pos = pos;
            if let Some(rot) = rot {
                row.rot = rot;
            }
        }
    }

    /// Rows with a parent id the table does not have yet (linksets need the root first).
    pub fn unresolved_parent_count(&self) -> usize {
        self.rows
            .values()
            .filter(|r| r.parent_id != 0 && !self.rows.contains_key(&r.parent_id))
            .count()
    }

    /// Parent local ids referenced by children but not present in the table yet.
    pub fn missing_parent_ids(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .rows
            .values()
            .filter(|r| r.parent_id != 0 && !self.rows.contains_key(&r.parent_id))
            .map(|r| r.parent_id)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn parent_id_of(&self, local_id: u32) -> Option<u32> {
        self.rows.get(&local_id).map(|r| r.parent_id)
    }

    /// Remove the objects one message names AND their descendants. A
    /// KillObject for a linkset root stands for the whole linkset; leaving
    /// the children behind kept ghost rows pointing at a dead id, and once
    /// the sim recycled that id they re-attached to whatever unrelated object
    /// received it. The table is walked once for each level of the linksets,
    /// not once for each object: leaving a busy place brings these by the
    /// hundred.
    pub fn remove_all(&mut self, local_ids: &[u32]) {
        for id in self.with_descendants(local_ids) {
            self.rows.remove(&id);
            self.worn_items.remove(&id);
            // A killed id must leave the cached set too, or every later Load
            // re-requests the dead object forever (ids_missing_rows_all never rests).
            self.cached_ids.remove(&id);
        }
    }

    /// Drop every row whose parent chain reaches `local_id` (not the row itself).
    fn remove_descendants(&mut self, local_id: u32) {
        for id in self.with_descendants(&[local_id]) {
            if id != local_id {
                self.rows.remove(&id);
                self.worn_items.remove(&id);
                self.cached_ids.remove(&id);
            }
        }
    }

    /// The ids given and every row whose parent chain reaches one of them. An
    /// avatar seated on an object is not part of it.
    fn with_descendants(&self, local_ids: &[u32]) -> HashSet<u32> {
        let mut found: HashSet<u32> = local_ids.iter().copied().collect();
        if found.is_empty() {
            return found;
        }
        // A child names its parent, so each walk reaches one level further
        // down; a walk that adds nothing ends it. "No parent" is written as
        // 0, which is no object: an id of 0 among those given is not the
        // parent of every root in the region.
        for _ in 0..PARENT_CHAIN_CAP {
            let before = found.len();
            for row in self.rows.values() {
                if row.parent_id != 0 && row.pcode != PCODE_AVATAR && found.contains(&row.parent_id) {
                    found.insert(row.local_id);
                }
            }
            if found.len() == before {
                break;
            }
        }
        found
    }

    /// Fold in a properties reply, from either the Family form or the full one.
    ///
    /// `creator_id` is empty for the Family reply - only the full ObjectProperties that
    /// a selection produces carries it. The description isn't stored: only the detail
    /// view wants it, and that reads it from the reply as it arrives.
    pub fn set_props(
        &mut self,
        full_id: &str,
        name: &str,
        owner_id: &str,
        creator_id: &str,
        sale_price: i64,
        sale_type: u8,
    ) {
        let want = id_bytes(full_id);
        for row in self.rows.values_mut() {
            if row.full_id == want {
                row.name = Some(name.into());
                if !owner_id.is_empty() {
                    row.owner_id = id_bytes(owner_id);
                }
                if !creator_id.is_empty() {
                    row.creator_id = id_bytes(creator_id);
                }
                row.sale_price = sale_price as i32;
                row.sale_type = sale_type;
                row.have_props = true;
                return;
            }
        }
    }

    /// Region position of a resident's avatar row, if we have one: its own
    /// when standing, carried up from its seat when sitting.
    pub fn agent_region_pos(&self, agent_id: &str) -> Option<[f32; 3]> {
        self.frame_to_region(self.agent_local_id(agent_id)?, [0.0; 3])
    }

    /// True when a prim is parented directly to an avatar (wearable attachment).
    fn is_parented_to_avatar(&self, local_id: u32) -> bool {
        let Some(row) = self.rows.get(&local_id) else {
            return false;
        };
        if row.parent_id == 0 {
            return false;
        }
        self.rows
            .get(&row.parent_id)
            .is_some_and(|p| p.pcode == PCODE_AVATAR)
    }

    /// Avatar local id an attachment hangs from: parent link, or owner UUID match.
    pub fn attachment_anchor_avatar(&self, local_id: u32) -> Option<u32> {
        let root = self.root_local_id(local_id);
        let row = self.rows.get(&root)?;
        if row.attachment_state == 0 && !self.is_parented_to_avatar(root) {
            return None;
        }
        if row.parent_id != 0 {
            if let Some(parent) = self.rows.get(&row.parent_id) {
                if parent.pcode == PCODE_AVATAR {
                    return Some(row.parent_id);
                }
            }
        }
        if !is_zero_id(&row.owner_id) {
            return self
                .rows
                .values()
                .find(|r| r.pcode == PCODE_AVATAR && r.full_id == row.owner_id)
                .map(|r| r.local_id);
        }
        None
    }

    /// True when a prim is a worn attachment (State byte or parented to an avatar).
    pub fn is_attachment(&self, local_id: u32) -> bool {
        let Some(row) = self.rows.get(&local_id) else {
            return false;
        };
        if row.attachment_state != 0 {
            return true;
        }
        self.is_parented_to_avatar(local_id)
    }

    /// Primitives that belong in the nearby interact list (not avatars).
    fn is_nearby_listable(&self, local_id: u32) -> bool {
        self.rows
            .get(&local_id)
            .is_some_and(|r| r.is_listable())
    }

    /// True when a prim belongs to a worn attachment linkset (root parent is an avatar).
    pub fn is_in_attachment(&self, local_id: u32) -> bool {
        self.is_attachment(self.root_local_id(local_id))
    }

    /// Whether the row `local_id` is the avatar of `agent_id`. Asked for every
    /// movement update, so it looks at that one row and never walks the table.
    pub fn is_avatar_of(&self, local_id: u32, agent_id: &str) -> bool {
        self.rows.get(&local_id).is_some_and(|r| {
            r.pcode == PCODE_AVATAR && !is_zero_id(&r.full_id) && r.full_id == id_bytes(agent_id)
        })
    }

    pub fn agent_local_id(&self, agent_id: &str) -> Option<u32> {
        let want = id_bytes(agent_id);
        if is_zero_id(&want) {
            return None;
        }
        self.rows
            .values()
            .find(|r| r.pcode == PCODE_AVATAR && r.full_id == want)
            .map(|r| r.local_id)
    }

    /// Walk the parent chain to the linkset root local id.
    ///
    /// Stops at avatars so attachments and sit targets are not folded into furniture linksets.
    pub fn root_local_id(&self, local_id: u32) -> u32 {
        let mut id = local_id;
        for _ in 0..PARENT_CHAIN_CAP {
            let Some(row) = self.rows.get(&id) else {
                return local_id;
            };
            if row.parent_id == 0 {
                return id;
            }
            let Some(parent) = self.rows.get(&row.parent_id) else {
                return id;
            };
            if parent.pcode == PCODE_AVATAR {
                return id;
            }
            id = row.parent_id;
        }
        local_id
    }

    /// In-range prims plus any linkset ancestors needed to group children under roots.
    pub fn nearby_for_list(&self, from: [f32; 3], range: f32) -> Vec<(&ObjectRow, [f32; 3])> {
        let in_range = self.nearby(from, range);
        let mut out: Vec<(&ObjectRow, [f32; 3])> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut add = |local_id: u32| {
            if seen.contains(&local_id) {
                return;
            }
            let Some(row) = self.rows.get(&local_id) else {
                return;
            };
            if !self.is_nearby_listable(local_id) {
                return;
            }
            let Some(pos) = self.region_pos_for_list(local_id) else {
                return;
            };
            seen.insert(local_id);
            out.push((row, pos));
        };
        for (row, _) in &in_range {
            add(row.local_id);
            // Bounded like every other walk up the parents: a stale link can
            // close a cycle (see `summed_parent_chain_pos`), and this one ran
            // round it for ever, holding the engine with it.
            let mut pid = row.parent_id;
            for _ in 0..PARENT_CHAIN_CAP {
                if pid == 0 {
                    break;
                }
                let Some(parent) = self.rows.get(&pid) else {
                    break;
                };
                if parent.pcode == PCODE_AVATAR {
                    break;
                }
                add(pid);
                pid = parent.parent_id;
            }
        }
        out.sort_by(|a, b| distance_sq(from, a.1).total_cmp(&distance_sq(from, b.1)));
        out
    }

    fn is_list_root(&self, local_id: u32) -> bool {
        let Some(row) = self.rows.get(&local_id) else {
            return false;
        };
        if row.parent_id == 0 {
            return true;
        }
        let root = self.root_local_id(local_id);
        local_id == root && self.is_attachment(local_id)
    }

    /// The linksets the type filters hide, by root: every worn one while
    /// attachments are off, every one with a physical prim in it while those
    /// are. One walk over the table however many linksets are listed - asked
    /// root by root, each answer was a walk of its own, and in a full region
    /// that held the engine, and every packet waiting for it, for seconds.
    fn linksets_filtered_out(&self, filters: ListFilters) -> HashSet<u32> {
        let mut hidden: HashSet<u32> = HashSet::new();
        if filters.include_attachments && filters.include_physical {
            return hidden;
        }
        for row in self.rows.values() {
            if !row.is_listable() {
                continue;
            }
            let root = self.root_local_id(row.local_id);
            if (!filters.include_attachments && self.is_attachment(root))
                || (!filters.include_physical && row.flags & FLAGS_USE_PHYSICS != 0)
            {
                hidden.insert(root);
            }
        }
        hidden
    }

    /// Nearby list as linkset roots with child rows, after type filters.
    ///
    /// Returns `(entries, owner/creator ids still needing a name lookup)`.
    pub fn nearby_list_entries(
        &self,
        from: [f32; 3],
        range: f32,
        filters: ListFilters,
    ) -> (Vec<Value>, Vec<String>) {
        let flat: Vec<(u32, [f32; 3])> = self
            .nearby_for_list(from, range)
            .into_iter()
            .map(|(r, pos)| (r.local_id, pos))
            .collect();
        let mut by_id: HashMap<u32, [f32; 3]> = HashMap::new();
        for (id, pos) in flat {
            by_id.insert(id, pos);
        }

        let mut root_ids: Vec<u32> = by_id
            .keys()
            .copied()
            .filter(|id| self.is_list_root(*id))
            .collect();
        root_ids.sort_by(|a, b| distance_sq(from, by_id[a]).total_cmp(&distance_sq(from, by_id[b])));

        let mut children_by_root: HashMap<u32, Vec<u32>> = HashMap::new();
        for &id in by_id.keys() {
            if let Some(row) = self.rows.get(&id) {
                if row.parent_id != 0 {
                    let root = self.root_local_id(id);
                    if root != id {
                        children_by_root.entry(root).or_default().push(id);
                    }
                }
            }
        }

        let mut resolve_ids: Vec<String> = Vec::new();
        let mut seen_resolve: HashSet<String> = HashSet::new();
        let mut note_id = |id: &str| {
            if id.is_empty() || is_zero_id(&id_bytes(id)) {
                return;
            }
            let key = id.to_ascii_lowercase();
            if seen_resolve.insert(key) {
                resolve_ids.push(id.to_string());
            }
        };

        let hidden = self.linksets_filtered_out(filters);
        let mut entries: Vec<Value> = Vec::new();
        for root_id in root_ids {
            if hidden.contains(&root_id) {
                continue;
            }
            let Some(root_row) = self.rows.get(&root_id) else {
                continue;
            };
            let Some(root_pos) = by_id.get(&root_id).copied() else {
                continue;
            };
            let list_dist = distance(from, root_pos);
            let in_attachment = self.is_in_attachment(root_id);

            let mut child_entries: Vec<Value> = Vec::new();
            let mut child_ids = children_by_root.remove(&root_id).unwrap_or_default();
            child_ids.sort_by(|a, b| distance_sq(from, by_id[a]).total_cmp(&distance_sq(from, by_id[b])));
            for child_id in child_ids {
                let Some(child_row) = self.rows.get(&child_id) else {
                    continue;
                };
                let child_pos = by_id[&child_id];
                let child_dist = distance(from, child_pos);
                let child_attachment = self.is_in_attachment(child_id);
                child_entries.push(row_json(
                    child_row,
                    child_pos,
                    root_id,
                    child_dist,
                    child_attachment,
                ));
                note_id(&id_string(&child_row.owner_id));
                note_id(&id_string(&child_row.creator_id));
            }

            note_id(&id_string(&root_row.owner_id));
            note_id(&id_string(&root_row.creator_id));

            let mut entry = row_json(root_row, root_pos, root_id, list_dist, in_attachment);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("children".to_string(), Value::Array(child_entries));
            }
            entries.push(entry);
        }

        (entries, resolve_ids)
    }

    /// Objects within `range` metres of `from`, nearest first.
    ///
    /// Child prims are included with their region position (root position plus
    /// parent-relative offsets), so a linkset skybox still lists its parts.
    pub fn nearby(&self, from: [f32; 3], range: f32) -> Vec<(&ObjectRow, [f32; 3])> {
        let range_sq = range * range;
        let mut out: Vec<(&ObjectRow, [f32; 3])> = self
            .rows
            .values()
            .filter(|r| self.is_nearby_listable(r.local_id))
            .filter_map(|r| {
                self.region_pos_for_list(r.local_id)
                    .map(|pos| (r, pos))
            })
            .filter(|(_, pos)| distance_sq(from, *pos) <= range_sq)
            .collect();
        out.sort_by(|a, b| distance_sq(from, a.1).total_cmp(&distance_sq(from, b.1)));
        out
    }

    /// Objects in range we haven't asked about yet, nearest first, up to `limit`.
    ///
    /// Marks each one as asked, so successive calls walk through the whole set instead
    /// of handing back the same batch until the replies land. Rows that were asked but
    /// never answered become eligible again once `timeout_ms` has passed.
    pub fn take_needing_props(
        &mut self,
        from: [f32; 3],
        range: f32,
        limit: usize,
        now_ms: u64,
        timeout_ms: u64,
    ) -> Vec<u32> {
        let stale = |r: &ObjectRow| {
            !r.have_props
                && (!r.asked_props
                    || now_ms.saturating_sub(r.props_asked_ms) >= timeout_ms)
        };
        let ids: Vec<u32> = self
            .nearby(from, range)
            .into_iter()
            .filter(|(r, _)| stale(r))
            .take(limit)
            .map(|(r, _)| r.local_id)
            .collect();
        for id in &ids {
            if let Some(row) = self.rows.get_mut(id) {
                row.asked_props = true;
                row.props_asked_ms = now_ms;
            }
        }
        ids
    }

    /// Let a question that has gone unanswered for `min_age_ms` be asked again.
    ///
    /// A press of Load is also the retry, and the panel looks again by itself
    /// within seconds of one: a question younger than that is left to its
    /// answer, or every such look would ask about the whole range once more.
    pub fn allow_props_retry(&mut self, now_ms: u64, min_age_ms: u64) {
        for row in self.rows.values_mut() {
            if now_ms.saturating_sub(row.props_asked_ms) >= min_age_ms {
                row.asked_props = false;
            }
        }
    }

    /// `(tracked, roots, nearest root m, nearest prim m)` measured from `from`.
    pub fn census(&self, from: [f32; 3]) -> (usize, usize, f32, f32) {
        let mut roots = 0usize;
        let mut nearest_root = f32::MAX;
        let mut nearest_any = f32::MAX;
        for r in self.rows.values() {
            if !self.is_nearby_listable(r.local_id) {
                continue;
            }
            if r.parent_id == 0 {
                roots += 1;
            }
            let Some(pos) = self.region_pos(r.local_id) else {
                continue;
            };
            let d = distance(from, pos);
            if d < nearest_any {
                nearest_any = d;
            }
            if r.parent_id == 0 && d < nearest_root {
                nearest_root = d;
            }
        }
        let root = if roots == 0 { -1.0 } else { nearest_root };
        let any = if nearest_any == f32::MAX { -1.0 } else { nearest_any };
        (self.rows.len(), roots, root, any)
    }

    /// `(tracked attachments, in-range attachment roots)` for diagnostics.
    pub fn attachment_stats(&self, from: [f32; 3], range: f32) -> (usize, usize) {
        let range_sq = range * range;
        let mut tracked = 0usize;
        let mut in_range = 0usize;
        for row in self.rows.values() {
            let root = self.root_local_id(row.local_id);
            if root != row.local_id || !self.is_attachment(root) {
                continue;
            }
            tracked += 1;
            if let Some(pos) = self.region_pos_for_list(root) {
                if distance_sq(from, pos) <= range_sq {
                    in_range += 1;
                }
            }
        }
        (tracked, in_range)
    }

    /// How many in-range objects are still waiting on a reply. Only for reporting.
    pub fn pending_props(&self, from: [f32; 3], range: f32) -> usize {
        self.nearby(from, range)
            .into_iter()
            .filter(|(r, _)| !r.have_props)
            .count()
    }
}

pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    distance_sq(a, b).sqrt()
}

/// Squared distance; use for ordering (same sort order as [`distance`]).
#[inline]
fn distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Shape one row for the UI.
pub fn row_json(
    row: &ObjectRow,
    region_pos: [f32; 3],
    root_local_id: u32,
    list_distance: f32,
    in_attachment: bool,
) -> Value {
    json!({
        "localId": row.local_id,
        "parentId": row.parent_id,
        "rootLocalId": root_local_id,
        "id": id_string(&row.full_id),
        "name": row.name.as_deref().unwrap_or(""),
        "ownerId": if is_zero_id(&row.owner_id) { String::new() } else { id_string(&row.owner_id) },
        "creatorId": if is_zero_id(&row.creator_id) { String::new() } else { id_string(&row.creator_id) },
        "distance": (list_distance * 10.0).round() / 10.0,
        "position": { "x": region_pos[0], "y": region_pos[1], "z": region_pos[2] },
        "salePrice": row.sale_price,
        "saleType": row.sale_type,
        "forSale": row.sale_type > 0 && row.sale_price > 0,
        "haveProps": row.have_props,
        // Row actions follow the sim's flags so the UI can hide useless buttons.
        "canTouch": row.can_touch(),
        "canPay": row.can_pay(),
        "scripted": row.flags & FLAGS_SCRIPTED != 0,
        "physical": row.flags & FLAGS_USE_PHYSICS != 0,
        "temporary": row.flags & FLAGS_TEMPORARY_ON_REZ != 0,
        "isAttachment": in_attachment,
        "clickAction": row.click_action,
    })
}

#[cfg(test)]
#[path = "../tests/bridge/objects.rs"]
mod tests;
