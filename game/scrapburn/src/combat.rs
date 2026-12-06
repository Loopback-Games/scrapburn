//! Position-weighted item boxes and race weapons.

use glam::Vec3;
use rivet_ai::RacingLine;
use rivet_physics::{TriMesh, VehicleState};

use crate::race::Racer;
use crate::track::Track;

pub const BOX_RESPAWN: f32 = 3.0;
const PICKUP_RADIUS: f32 = 2.8;
const BOX_LANES: [f32; 4] = [-4.5, -1.5, 1.5, 4.5];
const BOX_HEIGHT: f32 = 1.0;

pub(crate) const NAILS_PER_BURST: u8 = 12;
pub(crate) const NAIL_INTERVAL_MS: u16 = 50;
const NAIL_INTERVAL: f32 = NAIL_INTERVAL_MS as f32 / 1000.0;
const NAIL_SPEED: f32 = 90.0;
const NAIL_LIFE: f32 = 0.8;
const NAIL_HIT_RADIUS: f32 = 1.3;
const NAIL_SPIN: (f32, f32) = (0.6, 0.75);

pub(crate) const GRENADE_FUSE: f32 = 3.0;
const GRENADE_CONTACT: f32 = 1.65;
const GRENADE_RADIUS: f32 = 12.0;

pub const SHOCK_RADIUS: f32 = 9.0;

const HOOK_SPEED: f32 = 120.0;
const HOOK_RANGE: (f32, f32) = (5.0, 70.0);
const HOOK_CONE: f32 = 0.42; // radians
const REEL_ACCEL: f32 = 45.0;
const REEL_MAX: f32 = 1.2;
/// The reel can't drag a kart faster than this (m/s).
const REEL_MAX_SPEED: f32 = 44.0;
pub(crate) const SLINGSHOT: (f32, f32) = (10.0, 0.8);
pub(crate) const YANK_KEEP: f32 = 0.6;

/// Plasma Orb cruise speed (m/s): well clear of a kart on its biggest boost (38 + 14), so
/// nobody can outrun one, not even the racer who fired it.
const ORB_SPEED: f32 = 68.0;
const ORB_HOME_RANGE: f32 = 16.0;
const ORB_ZAP_RADIUS: f32 = 8.0;
const ORB_ZAP_SPIN: (f32, f32) = (0.35, 0.85);
const ORB_BLAST_SPIN: (f32, f32) = (1.6, 0.35);
const ORB_SPLASH: (f32, f32, f32) = (7.0, 0.8, 0.6);
const ORB_LIFE: f32 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Nailer,
    Harpoon,
    PlasmaOrb,
    Scattershot,
    Shockwave,
    HolyGrenade,
}

impl ItemKind {
    pub fn name(self) -> &'static str {
        match self {
            ItemKind::HolyGrenade => "HOLY HAND GRENADE",
            ItemKind::Scattershot => "SCATTERSHOT",
            ItemKind::Shockwave => "SHOCKWAVE",
            ItemKind::Nailer => "NAILER",
            ItemKind::Harpoon => "HARPOON",
            ItemKind::PlasmaOrb => "PLASMA ORB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatEvent {
    Pickup { racer: usize, item: ItemKind },
    Fire { racer: usize, item: ItemKind },
    Hit { victim: usize, item: ItemKind },
    Slingshot { racer: usize },
    Zap { victim: usize },
    HolyBlast { pos: Vec3 },
    Explode { victim: usize, pos: Vec3 },
}

/// Combat state as seen over the network.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CombatNet {
    pub grenades: Vec<Grenade>,
    pub boxes: Vec<bool>,
    pub held: Vec<Option<ItemKind>>,
    pub nails: Vec<(Vec3, Vec3, ItemKind)>,
    /// Position and target racer.
    pub orbs: Vec<(Vec3, usize)>,
    /// Owner, position, target racer.
    pub hooks: Vec<(usize, Vec3, Option<usize>)>,
}

#[derive(Debug, Clone, Copy)]
pub struct ItemBox {
    pub pos: Vec3,
    pub respawn: f32,
}

impl ItemBox {
    pub fn active(&self) -> bool {
        self.respawn <= 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grenade {
    pub pos: Vec3,
    pub fuse: f32,
    pub(crate) owner: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Nail {
    pub item: ItemKind,
    pub pos: Vec3,
    pub vel: Vec3,
    owner: usize,
    life: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum HookState {
    Flying(f32),
    Reeling(f32),
}

#[derive(Debug, Clone, Copy)]
pub struct Hook {
    pub owner: usize,
    pub pos: Vec3,
    target: Option<usize>,
    vel: Vec3,
    state: HookState,
}

#[derive(Debug, Clone)]
pub struct Orb {
    pub pos: Vec3,
    owner: usize,
    target: usize,
    line_pos: f32,
    zapped: Vec<bool>,
    life: f32,
}

impl Orb {
    /// The racer this orb hunts.
    pub fn target(&self) -> usize {
        self.target
    }
}

/// Applies one nail hit: a spin-out, but a kart already spinning just spins longer (a burst
/// can't grind it to a halt).
pub fn nail_hit(state: &mut VehicleState) {
    if state.spin > 0.0 {
        state.spin = state.spin.max(NAIL_SPIN.0);
    } else {
        state.spin_out(NAIL_SPIN.0, NAIL_SPIN.1);
    }
}

/// Where item boxes sit: rows of four across the road at three places on the lap, each lane
/// `BOX_HEIGHT` over the deck. The lanes follow the road's bank, so on a banked turn the row
/// tilts with the surface instead of hanging level with the centerline.
pub fn item_box_spots(track: &Track) -> Vec<Vec3> {
    let cl = &track.centerline;
    let n = cl.len() - 1;
    let mut out = Vec::new();
    for &row in &track.box_rows {
        let i = (n as f32 * row) as usize;
        let f = (cl[(i + 1) % n] - cl[(i + n - 1) % n]).normalize();
        let up = track.road_up[i];
        let right = f.cross(up).normalize();
        for lane in BOX_LANES {
            out.push(cl[i] + right * lane + Vec3::Y * BOX_HEIGHT);
        }
    }
    out
}

fn hash(seed: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65_536.0
}

/// The last active racer in a contested race favors forward weapons.
pub fn roll_item(pos: usize, racers: usize, seed: u32) -> ItemKind {
    let roll = hash(seed);
    if pos == racers && racers > 1 {
        return match roll {
            r if r < 0.36 => ItemKind::Harpoon,
            r if r < 0.65 => ItemKind::Nailer,
            r if r < 0.85 => ItemKind::PlasmaOrb,
            r if r < 0.93 => ItemKind::Scattershot,
            r if r < 0.98 => ItemKind::Shockwave,
            _ => ItemKind::HolyGrenade,
        };
    }
    let progress = pos.saturating_sub(1) as f32 / racers.saturating_sub(1).max(1) as f32;
    let nail = 0.35 - 0.15 * progress;
    let hook = 0.18 + 0.20 * progress;
    if roll < nail {
        ItemKind::Nailer
    } else if roll < nail + hook {
        ItemKind::Harpoon
    } else if roll < nail + hook + 0.24 {
        ItemKind::Scattershot
    } else if roll >= 0.88 + 0.05 * progress {
        ItemKind::HolyGrenade
    } else {
        ItemKind::Shockwave
    }
}

impl Nail {
    fn launch(owner: usize, state: &VehicleState, dir: Vec3, item: ItemKind, life: f32) -> Self {
        Self {
            pos: state.position + dir * 1.8 + Vec3::Y * 0.4,
            vel: dir * NAIL_SPEED + state.velocity,
            owner,
            item,
            life,
        }
    }
}

/// A finite segment query shared by projectiles and radial effects.
fn obstructed(world: &TriMesh, from: Vec3, delta: Vec3) -> bool {
    let len = delta.length();
    len > 1e-4 && world.raycast(from, delta / len, len).is_some()
}

pub struct Combat {
    pub boxes: Vec<ItemBox>,
    pub held: Vec<Option<ItemKind>>,
    pub grenades: Vec<Grenade>,
    pub nails: Vec<Nail>,
    pub hooks: Vec<Hook>,
    pub orbs: Vec<Orb>,
    bursts: Vec<(usize, u8, f32)>,
    fire_queue: Vec<usize>,
    hold_time: Vec<f32>,
    rolls: u32,
}

fn horizontal(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

impl Combat {
    pub fn new(track: &Track, racers: usize) -> Self {
        Self {
            boxes: item_box_spots(track)
                .into_iter()
                .map(|pos| ItemBox { pos, respawn: 0.0 })
                .collect(),
            held: vec![None; racers],
            grenades: Vec::new(),
            nails: Vec::new(),
            hooks: Vec::new(),
            orbs: Vec::new(),
            bursts: Vec::new(),
            fire_queue: Vec::new(),
            hold_time: vec![0.0; racers],
            rolls: 0,
        }
    }

    /// What a remote machine needs to show the combat state.
    pub fn net(&self) -> CombatNet {
        CombatNet {
            grenades: self.grenades.clone(),
            boxes: self.boxes.iter().map(ItemBox::active).collect(),
            held: self.held.clone(),
            nails: self.nails.iter().map(|n| (n.pos, n.vel, n.item)).collect(),
            orbs: self.orbs.iter().map(|o| (o.pos, o.target)).collect(),
            hooks: self
                .hooks
                .iter()
                .map(|h| (h.owner, h.pos, h.target))
                .collect(),
        }
    }

    /// Shows a host's combat state (display only: a client never simulates combat). Racer
    /// indices out of range are dropped.
    pub fn apply_net(&mut self, n: &CombatNet) {
        let racers = self.held.len();
        for (b, &active) in self.boxes.iter_mut().zip(&n.boxes) {
            b.respawn = if active { 0.0 } else { 1.0 };
        }
        for (h, item) in self.held.iter_mut().zip(&n.held) {
            *h = *item;
        }
        self.grenades.clone_from(&n.grenades);
        self.nails = n
            .nails
            .iter()
            .map(|&(pos, vel, item)| Nail {
                item,
                pos,
                vel,
                owner: usize::MAX,
                life: 1.0,
            })
            .collect();
        self.orbs = n
            .orbs
            .iter()
            .filter(|o| o.1 < racers)
            .map(|&(pos, target)| Orb {
                pos,
                owner: usize::MAX,
                target,
                line_pos: 0.0,
                zapped: vec![false; racers],
                life: 1.0,
            })
            .collect();
        self.hooks = n
            .hooks
            .iter()
            .filter(|h| h.0 < racers && h.2.is_none_or(|t| t < racers))
            .map(|&(owner, pos, target)| Hook {
                owner,
                pos,
                target,
                vel: Vec3::ZERO,
                state: HookState::Flying(0.0),
            })
            .collect();
    }

    /// Requests racer `i` to use its held item on the next tick.
    pub fn fire(&mut self, i: usize) {
        if !self.fire_queue.contains(&i) {
            self.fire_queue.push(i);
        }
    }

    /// Drops hooks that involve racer `r` (after a respawn teleports it).
    pub fn cancel_for(&mut self, r: usize) {
        self.hooks.retain(|h| h.owner != r && h.target != Some(r));
    }

    /// Nearest kart ahead of `i` inside the harpoon cone and range.
    fn harpoon_target(racers: &[Racer], i: usize) -> Option<usize> {
        let me = &racers[i].state;
        let fwd = horizontal(me.forward()).normalize_or(Vec3::Z);
        racers
            .iter()
            .enumerate()
            .filter(|(j, r)| *j != i && !r.out && r.finish.is_none())
            .filter_map(|(j, r)| {
                let rel = horizontal(r.state.position - me.position);
                let d = rel.length();
                let angle = fwd.angle_between(rel.normalize_or(fwd));
                ((HOOK_RANGE.0..HOOK_RANGE.1).contains(&d) && angle < HOOK_CONE).then_some((j, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(j, _)| j)
    }

    fn bot_wants_fire(racers: &[Racer], i: usize, item: ItemKind, held_for: f32) -> bool {
        if held_for > 8.0 {
            return true;
        }
        if held_for < 0.8 {
            return false;
        }
        let me = &racers[i].state;
        let fwd = horizontal(me.forward()).normalize_or(Vec3::Z);
        match item {
            ItemKind::HolyGrenade => racers.iter().enumerate().any(|(j, r)| {
                let rel = horizontal(r.state.position - me.position);
                let behind = -rel.dot(fwd);
                j != i
                    && !r.out
                    && r.finish.is_none()
                    && (8.0..110.0).contains(&behind)
                    && (rel + fwd * behind).length() < GRENADE_RADIUS
            }),
            ItemKind::Shockwave => racers.iter().enumerate().any(|(j, r)| {
                j != i
                    && !r.out
                    && r.finish.is_none()
                    && r.state.position.distance(me.position) < SHOCK_RADIUS
            }),
            ItemKind::Nailer | ItemKind::Scattershot => racers.iter().enumerate().any(|(j, r)| {
                let rel = horizontal(r.state.position - me.position);
                let ahead = rel.dot(fwd);
                j != i && (3.0..35.0).contains(&ahead) && (rel - fwd * ahead).length() < 3.0
            }),
            ItemKind::Harpoon => Self::harpoon_target(racers, i).is_some_and(|j| {
                horizontal(racers[j].state.position - me.position).length() > 12.0
            }),
            ItemKind::PlasmaOrb => held_for > 1.5,
        }
    }

    /// One tick. `standings` lists racers first to last.
    pub fn step(
        &mut self,
        racers: &mut [Racer],
        standings: &[usize],
        line: &RacingLine,
        world: &TriMesh,
        dt: f32,
    ) -> Vec<CombatEvent> {
        let mut events = Vec::new();
        let n = racers.len();

        // Boxes and pickups.
        for b in &mut self.boxes {
            b.respawn = (b.respawn - dt).max(0.0);
        }
        for (rank, &i) in standings.iter().enumerate() {
            if self.held[i].is_some() {
                continue;
            }
            let p = racers[i].state.position;
            if let Some(b) = self
                .boxes
                .iter_mut()
                .find(|b| b.active() && b.pos.distance(p) < PICKUP_RADIUS)
            {
                b.respawn = BOX_RESPAWN;
                self.rolls += 1;
                let item = roll_item(
                    rank + 1,
                    standings.len(),
                    self.rolls.wrapping_mul(7919) ^ i as u32,
                );
                self.held[i] = Some(item);
                self.hold_time[i] = 0.0;
                events.push(CombatEvent::Pickup { racer: i, item });
            }
        }

        // Bots decide.
        for &i in standings {
            if let Some(item) = self.held[i] {
                self.hold_time[i] += dt;
                if racers[i].bot.is_some()
                    && Self::bot_wants_fire(racers, i, item, self.hold_time[i])
                {
                    self.fire(i);
                }
            }
        }

        // Fire.
        for i in std::mem::take(&mut self.fire_queue) {
            if !standings.contains(&i) {
                continue;
            }
            let Some(item) = self.held[i].take() else {
                continue;
            };
            events.push(CombatEvent::Fire { racer: i, item });
            let me = &racers[i].state;
            match item {
                ItemKind::HolyGrenade => {
                    let back = -horizontal(me.forward()).normalize_or(Vec3::Z);
                    let origin = me.position + Vec3::Y * 0.65;
                    let distance = world
                        .raycast(origin, back, 3.5)
                        .map_or(3.5, |hit| (hit.t - 0.65).max(0.));
                    let release = origin + back * distance;
                    let pos = world
                        .raycast(release, Vec3::NEG_Y, 35.)
                        .map_or(release, |hit| hit.point + hit.normal * 0.62);
                    self.grenades.push(Grenade {
                        owner: i,
                        pos,
                        fuse: GRENADE_FUSE,
                    });
                }
                ItemKind::Scattershot => {
                    for lane in -2..=2 {
                        let dir =
                            glam::Quat::from_axis_angle(me.rotation * Vec3::Y, lane as f32 * 0.105)
                                * me.forward();
                        self.nails.push(Nail::launch(i, me, dir, item, 0.36));
                    }
                }
                ItemKind::Shockwave => {
                    let origin = me.position;
                    for &victim in standings {
                        let delta = racers[victim].state.position - origin;
                        if victim != i
                            && delta.length_squared() < SHOCK_RADIUS * SHOCK_RADIUS
                            && !obstructed(world, origin, delta)
                        {
                            racers[victim].state.spin_out(0.55, 0.70);
                            events.push(CombatEvent::Hit { victim, item });
                        }
                    }
                }
                ItemKind::Nailer => self.bursts.push((i, NAILS_PER_BURST, 0.0)),
                ItemKind::Harpoon => {
                    let target = Self::harpoon_target(racers, i);
                    let fwd = me.forward();
                    self.hooks.push(Hook {
                        owner: i,
                        pos: me.position + fwd * 1.5 + Vec3::Y * 0.6,
                        target,
                        vel: fwd * HOOK_SPEED + me.velocity,
                        state: HookState::Flying(0.0),
                    });
                }
                ItemKind::PlasmaOrb => {
                    // Nobody else still racing: the orb has no one to hunt.
                    let Some(leader) = standings.iter().copied().find(|&r| r != i) else {
                        continue;
                    };
                    self.orbs.push(Orb {
                        pos: me.position + Vec3::Y * 1.8,
                        owner: i,
                        target: leader,
                        line_pos: line.nearest(me.position) as f32,
                        zapped: vec![false; n],
                        life: ORB_LIFE,
                    });
                }
            }
        }

        self.grenades.retain_mut(|grenade| {
            grenade.fuse -= dt;
            let touched = standings.iter().copied().any(|i| {
                let delta = racers[i].state.position - grenade.pos;
                // A wall can shorten the drop. The owner must leave and drive back into it.
                let entered = i != grenade.owner
                    || racers[i].prev.position.distance_squared(grenade.pos)
                        > GRENADE_CONTACT.powi(2);
                entered
                    && delta.length_squared() <= GRENADE_CONTACT.powi(2)
                    && !obstructed(world, grenade.pos, delta)
            });
            if grenade.fuse > 0. && !touched {
                return true;
            }
            events.push(CombatEvent::HolyBlast { pos: grenade.pos });
            for &victim in standings {
                let delta = racers[victim].state.position - grenade.pos;
                if victim != grenade.owner
                    && delta.length_squared() < GRENADE_RADIUS.powi(2)
                    && !obstructed(world, grenade.pos, delta)
                {
                    racers[victim].state.spin_out(1.15, 0.48);
                    events.push(CombatEvent::Hit {
                        victim,
                        item: ItemKind::HolyGrenade,
                    });
                }
            }
            false
        });

        // Nailer bursts.
        for (owner, left, timer) in &mut self.bursts {
            *timer -= dt;
            while *timer <= 0.0 && *left > 0 {
                let s = &racers[*owner].state;
                self.nails.push(Nail::launch(
                    *owner,
                    s,
                    s.forward(),
                    ItemKind::Nailer,
                    NAIL_LIFE,
                ));
                *timer += NAIL_INTERVAL;
                *left -= 1;
            }
        }
        self.bursts.retain(|b| b.1 > 0);

        // Nails fly and hit.
        let mut hits = Vec::new();
        self.nails.retain_mut(|nail| {
            let from = nail.pos;
            nail.pos += nail.vel * dt;
            nail.life -= dt;
            let seg = nail.pos - from;
            let distance = seg.length();
            let dir = seg.normalize_or_zero();
            let wall = if distance > 0. {
                world.raycast(from, dir, distance)
            } else {
                None
            };
            let mut nearest = wall.map_or(f32::INFINITY, |hit| hit.t);
            let mut victim = None;
            for (j, r) in racers.iter().enumerate() {
                if j == nail.owner || r.out || r.finish.is_some() {
                    continue;
                }
                // Compare sphere entry distances with the wall on the same sweep.
                let offset = r.state.position - from;
                let along = offset.dot(dir);
                let across_sq = (offset - dir * along).length_squared();
                let chord_sq = NAIL_HIT_RADIUS.powi(2) - across_sq;
                if chord_sq < 0. {
                    continue;
                }
                let half_chord = chord_sq.sqrt();
                let entry = (along - half_chord).max(0.);
                if along + half_chord >= 0. && entry <= distance && entry < nearest {
                    nearest = entry;
                    victim = Some(j);
                }
            }
            if let Some(j) = victim {
                hits.push((j, nail.item));
                return false;
            }
            if wall.is_some() {
                return false;
            }
            nail.life > 0.0
        });
        for (j, item) in hits {
            nail_hit(&mut racers[j].state);
            events.push(CombatEvent::Hit { victim: j, item });
        }

        // Harpoons.
        let mut done = Vec::new();
        for (k, hook) in self.hooks.iter_mut().enumerate() {
            match hook.state {
                HookState::Flying(t) => {
                    let t = t + dt;
                    let from = hook.pos;
                    match hook.target {
                        Some(tg) => {
                            let to = racers[tg].state.position - hook.pos;
                            if to.length() < 2.0 {
                                hook.state = HookState::Reeling(0.0);
                            } else {
                                hook.pos += to.clamp_length_max(HOOK_SPEED * dt);
                                hook.state = HookState::Flying(t);
                            }
                        }
                        None => {
                            hook.pos += hook.vel * dt;
                            hook.state = HookState::Flying(t);
                        }
                    }
                    if obstructed(world, from, hook.pos - from)
                        || (t > 0.8 && hook.state == HookState::Flying(t))
                    {
                        done.push(k);
                    }
                }
                HookState::Reeling(t) => {
                    let (o, tg) = (hook.owner, hook.target.unwrap_or(hook.owner));
                    let to = racers[tg].state.position - racers[o].state.position;
                    if obstructed(world, racers[o].state.position + Vec3::Y * 0.6, to) {
                        done.push(k);
                        continue;
                    }
                    hook.pos = racers[tg].state.position + Vec3::Y * 0.6;
                    let t = t + dt;
                    let racer = &mut racers[o];
                    let owner = &mut racer.state;
                    let before = owner.velocity;
                    owner.velocity += to.normalize_or_zero() * REEL_ACCEL * dt;
                    owner.velocity = owner.velocity.clamp_length_max(REEL_MAX_SPEED);
                    racer.reel_impulse += owner.velocity - before;
                    if to.length() < 5.0 || t > REEL_MAX {
                        owner.boost_speed = owner.boost_speed.max(SLINGSHOT.0);
                        owner.boost_timer = owner.boost_timer.max(SLINGSHOT.1);
                        racers[tg].state.velocity *= YANK_KEEP;
                        events.push(CombatEvent::Slingshot { racer: o });
                        events.push(CombatEvent::Hit {
                            victim: tg,
                            item: ItemKind::Harpoon,
                        });
                        done.push(k);
                    } else {
                        hook.state = HookState::Reeling(t);
                    }
                }
            }
        }
        for k in done.into_iter().rev() {
            self.hooks.remove(k);
        }

        // Plasma orbs.
        let mut gone = Vec::new();
        for (k, orb) in self.orbs.iter_mut().enumerate() {
            orb.life -= dt;
            let target_pos = racers[orb.target].state.position;
            if orb.pos.distance(target_pos) < ORB_HOME_RANGE {
                orb.pos += (target_pos + Vec3::Y * 0.8 - orb.pos).normalize_or_zero()
                    * ORB_SPEED
                    * 1.2
                    * dt;
            } else {
                orb.line_pos += ORB_SPEED * dt / 2.0;
                let i = orb.line_pos as usize % line.len();
                let goal = line.point(i) + Vec3::Y * 1.8;
                orb.pos += (goal - orb.pos) * (1.0 - (-10.0 * dt).exp());
            }
            for (j, r) in racers.iter_mut().enumerate() {
                if j != orb.owner
                    && j != orb.target
                    && !r.out
                    && !orb.zapped[j]
                    && r.state.position.distance(orb.pos) < ORB_ZAP_RADIUS
                {
                    orb.zapped[j] = true;
                    r.state.spin_out(ORB_ZAP_SPIN.0, ORB_ZAP_SPIN.1);
                    events.push(CombatEvent::Zap { victim: j });
                }
            }
            if orb.pos.distance(target_pos) < 2.2 {
                let victim = orb.target;
                racers[victim]
                    .state
                    .spin_out(ORB_BLAST_SPIN.0, ORB_BLAST_SPIN.1);
                racers[victim].state.velocity.y += 9.0;
                for (j, r) in racers.iter_mut().enumerate() {
                    if j != victim
                        && j != orb.owner
                        && !r.out
                        && r.state.position.distance(orb.pos) < ORB_SPLASH.0
                    {
                        r.state.spin_out(ORB_SPLASH.1, ORB_SPLASH.2);
                    }
                }
                events.push(CombatEvent::Explode {
                    victim,
                    pos: orb.pos,
                });
                gone.push(k);
            } else if orb.life <= 0.0 {
                gone.push(k);
            }
        }
        for k in gone.into_iter().rev() {
            self.orbs.remove(k);
        }
        events
    }

    /// Chain segments (from shooter to hook) for rendering.
    pub fn chains<'a>(&'a self, racers: &'a [Racer]) -> impl Iterator<Item = (Vec3, Vec3)> + 'a {
        self.hooks.iter().map(|h| {
            (
                racers[h.owner].state.position + Vec3::Y * 1.0,
                h.pos + Vec3::Y * 0.4,
            )
        })
    }
}

/// Points along a harpoon cable from `from` to `to`: an arc lifted above the straight line so
/// the cable rides over the road, curbs and walls instead of cutting through them.
pub fn cable_points(from: Vec3, to: Vec3, segments: usize) -> Vec<Vec3> {
    let lift = 1.5 + from.distance(to) * 0.12;
    (0..=segments)
        .map(|k| {
            let t = k as f32 / segments as f32;
            from.lerp(to, t) + Vec3::Y * lift * 4.0 * t * (1.0 - t)
        })
        .collect()
}

#[cfg(test)]
mod cable_tests {
    use super::*;

    #[test]
    fn the_cable_arcs_over_the_track() {
        let (a, b) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, 40.0));
        let pts = cable_points(a, b, 12);
        assert_eq!(pts.len(), 13);
        assert_eq!(pts[0], a);
        assert_eq!(*pts.last().unwrap(), b);
        assert!(
            pts.iter().all(|p| p.y >= 1.0 - 1e-5),
            "never below the ends"
        );
        assert!(
            pts[6].y > 1.0 + 1.5 + 4.0,
            "mid-span lifted well clear ({})",
            pts[6].y
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::race::Race;
    use crate::track::build_graybox_loop;
    use glam::Vec3;
    use rivet_physics::DriveInput;
    use std::sync::OnceLock;

    fn track() -> &'static Track {
        static T: OnceLock<Track> = OnceLock::new();
        T.get_or_init(build_graybox_loop)
    }

    /// Two racers early on the first straight (room ahead for 2 s at full boost before the
    /// kink), `gap` meters apart, both moving.
    fn duel(gap: f32) -> Race {
        let t = track();
        let mut r = Race::new(t, 2, true, 3);
        r.phase = crate::race::Phase::Racing;
        let (a, b) = (t.centerline[8], t.centerline[8 + (gap / 2.0) as usize]);
        let f = (t.centerline[9] - t.centerline[7]).normalize();
        let yaw = f.x.atan2(f.z);
        for (k, p) in [a, b].into_iter().enumerate() {
            r.racers[k].state = rivet_physics::VehicleState::spawn(p + Vec3::Y * 0.5, yaw);
            r.racers[k].state.velocity = f * 25.0;
            r.racers[k].state.grounded = true;
            r.racers[k].prev = r.racers[k].state.clone();
            let pos = r.racers[k].state.position;
            r.racers[k].laps.sync_to(pos, &t.checkpoints);
        }
        r.racers[1].bot = None; // keep the target passive
        r
    }

    #[test]
    fn boxes_sit_on_the_road_in_rows() {
        let t = track();
        let boxes = item_box_spots(t);
        assert_eq!(boxes.len(), 12);
        for b in &boxes {
            let hit = t
                .collision
                .raycast(*b + Vec3::Y * 3.0, Vec3::NEG_Y, 6.0)
                .unwrap();
            assert_eq!(hit.surface, rivet_physics::Surface::Road);
        }
    }

    #[test]
    fn boxes_hover_at_one_height_over_the_road_on_every_track() {
        // A banked road tilts under the outer lanes; boxes must follow it, not hang level with
        // the centerline (on Skyway's steep banks the outer boxes floated meters above the deck).
        for def in &crate::track::TRACKS {
            let t = crate::track::build_track(def);
            for b in item_box_spots(&t) {
                let hit = t
                    .collision
                    .raycast(b + Vec3::Y * 4.0, Vec3::NEG_Y, 10.0)
                    .unwrap_or_else(|| panic!("{}: no road under the box at {b}", def.name));
                assert_eq!(hit.surface, rivet_physics::Surface::Road, "{}", def.name);
                let above = b.y - hit.point.y;
                assert!(
                    (above - BOX_HEIGHT).abs() < 0.35,
                    "{}: box at {b} hovers {above:.2} m over the road (want {BOX_HEIGHT})",
                    def.name
                );
            }
        }
    }

    #[test]
    fn orb_is_exclusive_to_last_in_a_contested_race() {
        let count = |pos, racers| {
            (0..10000u32)
                .filter(|&s| roll_item(pos, racers, s) == ItemKind::PlasmaOrb)
                .count()
        };
        assert_eq!(count(1, 1), 0);
        for racers in 2..=12 {
            for place in 1..racers {
                assert_eq!(count(place, racers), 0);
            }
            assert!((1850..2150).contains(&count(racers, racers)));
        }
        assert!((0..1000u32).any(|s| roll_item(1, 8, s) == ItemKind::Nailer));
    }

    #[test]
    fn pickup_gives_an_item_and_box_respawns() {
        let t = track();
        let mut r = duel(20.0);
        // Racer 1 already holds an item, so only racer 0 can take this box.
        r.combat.held[1] = Some(ItemKind::Nailer);
        let spot = r.combat.boxes[0].pos;
        r.racers[0].state.position = spot + Vec3::Y * 0.5;
        r.racers[0].prev = r.racers[0].state.clone();
        r.step(t, DriveInput::default(), 1.0 / 60.0);
        assert!(r.combat.held[0].is_some(), "picked up");
        assert!(!r.combat.boxes[0].active(), "box gone");
        for _ in 0..(BOX_RESPAWN * 60.0) as usize + 5 {
            r.step(t, DriveInput::default(), 1.0 / 60.0);
        }
        assert!(r.combat.boxes[0].active(), "box back");
    }

    #[test]
    fn nailer_hits_the_kart_ahead() {
        let t = track();
        let mut r = duel(16.0);
        r.combat.held[0] = Some(ItemKind::Nailer);
        r.fire(0);
        for _ in 0..40 {
            r.step(
                t,
                DriveInput {
                    throttle: 1.0,
                    ..Default::default()
                },
                1.0 / 60.0,
            );
        }
        assert!(r.racers[1].state.spin > 0.0, "target spun out");
        assert!(r.combat.held[0].is_none(), "item used up");
    }

    #[test]
    fn scattershot_launches_a_fan_and_registers_its_own_hit() {
        let t = track();
        let mut race = duel(14.);
        race.combat.held[0] = Some(ItemKind::Scattershot);
        race.fire(0);
        race.step(t, DriveInput::default(), 1. / 60.);
        let bolts = &race.combat.nails;
        assert_eq!(bolts.len(), 5);
        assert!(bolts[0].vel.angle_between(bolts[4].vel) > 0.25);
        let hit = (0..24)
            .flat_map(|_| race.step(t, DriveInput::default(), 1. / 60.))
            .any(|e| {
                matches!(
                    e,
                    crate::race::RaceEvent::Combat(CombatEvent::Hit {
                        victim: 1,
                        item: ItemKind::Scattershot
                    })
                )
            });
        assert!(hit);
    }

    #[test]
    fn shockwave_hits_only_nearby_unobstructed_opponents() {
        for (gap, wall, expected) in [(6., false, true), (12., false, false), (6., true, false)] {
            let mut race = duel(gap);
            let start = race.racers[0].state.position;
            let end = race.racers[1].state.position;
            let mid = (start + end) * 0.5;
            let side = (end - start).cross(Vec3::Y).normalize() * 3.;
            let up = Vec3::Y * 3.;
            let world = if wall {
                TriMesh::new(
                    vec![
                        mid - side - up,
                        mid + side - up,
                        mid + side + up,
                        mid - side + up,
                    ],
                    vec![[0, 1, 2], [0, 2, 3]],
                    8.,
                )
            } else {
                TriMesh::new(vec![], vec![], 8.)
            };
            race.combat.held[0] = Some(ItemKind::Shockwave);
            race.fire(0);
            race.combat.step(
                &mut race.racers,
                &[1, 0],
                &RacingLine::new(track().centerline.clone()),
                &world,
                1. / 60.,
            );
            assert_eq!(race.racers[1].state.spin > 0., expected);
            assert_eq!(race.racers[0].state.spin, 0.);
        }
    }

    #[test]
    fn grenade_drops_behind_and_blasts_once_after_three_counts() {
        let t = track();
        let mut race = duel(8.);
        let line = RacingLine::new(t.centerline.clone());
        race.combat.held[1] = Some(ItemKind::HolyGrenade);
        race.fire(1);
        let mut blasts = 0;
        for tick in 0..190 {
            let events = race
                .combat
                .step(&mut race.racers, &[1, 0], &line, &t.collision, 1. / 60.);
            if tick == 0 {
                let pos = race.combat.grenades[0].pos;
                let owner = &race.racers[1].state;
                assert!((pos - owner.position).dot(owner.forward()) < -2.);
                assert!(race.combat.held[1].is_none());
            }
            for event in events {
                if matches!(event, CombatEvent::HolyBlast { .. }) {
                    assert!((179..=180).contains(&tick));
                    blasts += 1;
                }
            }
            if tick < 179 {
                assert_eq!(race.racers[0].state.spin, 0.);
            }
        }
        assert_eq!(blasts, 1);
        assert!(race.combat.grenades.is_empty());
        assert!(race.racers[0].state.spin > 0.);
        assert_eq!(race.racers[1].state.spin, 0.);
    }

    #[test]
    fn rival_contact_triggers_one_early_blast() {
        let mut race = duel(8.);
        let line = RacingLine::new(track().centerline.clone());
        let world = TriMesh::new(vec![], vec![], 8.);
        race.combat.grenades.push(Grenade {
            pos: race.racers[0].state.position,
            fuse: GRENADE_FUSE,
            owner: 1,
        });
        let events = race
            .combat
            .step(&mut race.racers, &[1, 0], &line, &world, 1. / 60.);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, CombatEvent::HolyBlast { .. }))
                .count(),
            1
        );
        assert!(race.racers[0].state.spin > 0.);
        assert!(race.combat.grenades.is_empty());
    }

    #[test]
    fn last_place_keeps_all_items_and_favors_forward_weapons() {
        let mut counts = [0; 6];
        let items = [
            ItemKind::Harpoon,
            ItemKind::Nailer,
            ItemKind::PlasmaOrb,
            ItemKind::Scattershot,
            ItemKind::Shockwave,
            ItemKind::HolyGrenade,
        ];
        for seed in 0..10000 {
            let rolled = roll_item(8, 8, seed);
            counts[items.iter().position(|&item| item == rolled).unwrap()] += 1;
        }
        for (count, target) in counts
            .into_iter()
            .zip([3600_i32, 2900, 2000, 800, 500, 200])
        {
            assert!(
                (count - target).abs() < 150,
                "observed {count}, expected about {target}"
            );
        }
    }

    #[test]
    fn harpoon_reels_in_and_slingshots() {
        let t = track();
        let mut r = duel(40.0);
        r.combat.held[0] = Some(ItemKind::Harpoon);
        let gap0 = r.racers[0]
            .state
            .position
            .distance(r.racers[1].state.position);
        r.fire(0);
        let mut slingshot = false;
        for _ in 0..120 {
            for e in r.step(
                t,
                DriveInput {
                    throttle: 1.0,
                    ..Default::default()
                },
                1.0 / 60.0,
            ) {
                slingshot |= matches!(
                    e,
                    crate::race::RaceEvent::Combat(CombatEvent::Slingshot { racer: 0 })
                );
            }
        }
        let gap1 = r.racers[0]
            .state
            .position
            .distance(r.racers[1].state.position);
        assert!(slingshot, "release fires a slingshot");
        assert!(
            gap1 < gap0 * 0.5 || r.progress(0, t) > r.progress(1, t),
            "pulled close or past: {gap0} -> {gap1}"
        );
    }

    #[test]
    fn plasma_orb_hunts_the_leader() {
        let t = track();
        let mut r = duel(60.0);
        r.combat.held[0] = Some(ItemKind::PlasmaOrb);
        r.fire(0);
        let mut boom = false;
        for _ in 0..(6.0 * 60.0) as usize {
            for e in r.step(t, DriveInput::default(), 1.0 / 60.0) {
                boom |= matches!(
                    e,
                    crate::race::RaceEvent::Combat(CombatEvent::Explode { victim: 1, .. })
                );
            }
        }
        assert!(boom, "the orb detonated on the leader");
    }

    #[test]
    fn a_boosting_kart_cannot_outrun_its_own_orb() {
        let t = track();
        let mut r = duel(120.0);
        r.combat.held[0] = Some(ItemKind::PlasmaOrb);
        r.fire(0);
        let tier = r.racers[0].params.boost_tiers[2];
        for _ in 0..(2.0 * 60.0) as usize {
            // Flat out on the biggest drift boost the whole time.
            r.racers[0].state.boost_timer = tier.duration;
            r.racers[0].state.boost_speed = tier.speed;
            r.step(
                t,
                DriveInput {
                    throttle: 1.0,
                    ..Default::default()
                },
                1.0 / 60.0,
            );
        }
        let target = r.racers[1].state.position;
        let orb = r.combat.orbs.first().map(|o| o.pos.distance(target));
        let me = r.racers[0].state.position.distance(target);
        assert!(
            orb.is_none_or(|d| d < me - 15.0),
            "the orb pulls away: orb {orb:?} m from the leader, owner {me} m"
        );
    }

    #[test]
    fn plasma_orb_ignores_finished_racers() {
        let t = track();
        let mut r = Race::new(t, 3, true, 3);
        r.phase = crate::race::Phase::Racing;
        r.racers[1].finish = Some((1, 50.0)); // already done, on the cool-down lap
        r.combat.held[0] = Some(ItemKind::PlasmaOrb);
        r.fire(0);
        r.step(t, DriveInput::default(), 1.0 / 60.0);
        assert_eq!(
            r.combat.orbs[0].target(),
            2,
            "targets the leader of those still racing"
        );
    }

    #[test]
    fn harpoon_cancels_when_the_target_respawns() {
        let t = track();
        let mut r = duel(30.0);
        r.combat.held[0] = Some(ItemKind::Harpoon);
        r.fire(0);
        for _ in 0..10 {
            r.step(t, DriveInput::default(), 1.0 / 60.0);
        }
        assert!(!r.combat.hooks.is_empty(), "hook out");
        r.respawn_racer(1, t);
        assert!(
            r.combat.hooks.is_empty(),
            "respawn cancels hooks involving that racer"
        );
    }

    #[test]
    fn stacked_nail_hits_do_not_crush_speed() {
        let t = track();
        let mut r = duel(16.0);
        let v0 = 25.0;
        r.racers[1].state.velocity = r.racers[1].state.velocity.normalize() * v0;
        for _ in 0..12 {
            crate::combat::nail_hit(&mut r.racers[1].state);
        }
        let v = r.racers[1].state.velocity.length();
        assert!(v > v0 * 0.6, "12 nails left {v} of {v0}");
        let _ = t;
    }

    #[test]
    fn bolt_hits_the_first_hull_before_a_wall_in_the_same_tick() {
        let t = track();
        let mut race = Race::new(t, 3, true, 3);
        let origin = Vec3::Y * 2.;
        for (r, z) in race.racers.iter_mut().zip([0., 6., 3.]) {
            r.state.position = origin + Vec3::Z * z;
            r.bot = None;
        }
        let wall = TriMesh::new(
            vec![
                Vec3::new(-5., 0., 7.),
                Vec3::new(5., 0., 7.),
                Vec3::new(0., 8., 7.),
            ],
            vec![[0, 1, 2]],
            8.,
        );
        race.combat.nails.push(Nail {
            item: ItemKind::Scattershot,
            pos: origin,
            vel: Vec3::Z * 100.,
            owner: 0,
            life: 1.,
        });
        let events = race.combat.step(
            &mut race.racers,
            &[1, 2, 0],
            &RacingLine::new(t.centerline.clone()),
            &wall,
            0.1,
        );
        assert!(events.contains(&CombatEvent::Hit {
            victim: 2,
            item: ItemKind::Scattershot
        }));
        assert_eq!(race.racers[1].state.spin, 0.);
    }

    #[test]
    fn nails_stop_at_barriers() {
        let t = &crate::track::build_track(&crate::track::TRACKS[1]);
        let mut r = Race::new(t, 2, true, 3);
        r.phase = crate::race::Phase::Racing;
        r.racers[1].bot = None;
        // Aim racer 0 straight at the left barrier, racer 1 just beyond it (other side).
        let c = t.centerline[40];
        let f = (t.centerline[41] - t.centerline[39]).normalize();
        let left = -f.cross(Vec3::Y).normalize();
        r.racers[0].state =
            rivet_physics::VehicleState::spawn(c + Vec3::Y * 0.5, left.x.atan2(left.z));
        r.racers[0].prev = r.racers[0].state.clone();
        r.racers[1].state =
            rivet_physics::VehicleState::spawn(c + left * 12.0 + Vec3::Y * 0.5, 0.0);
        r.racers[1].prev = r.racers[1].state.clone();
        r.combat.held[0] = Some(ItemKind::Nailer);
        r.fire(0);
        for _ in 0..40 {
            r.step(t, DriveInput::default(), 1.0 / 60.0);
        }
        assert_eq!(
            r.racers[1].state.spin, 0.0,
            "nails went through the barrier"
        );
    }

    #[test]
    fn bots_use_items() {
        let t = track();
        let mut r = Race::new(t, 8, false, 3);
        let mut fired = 0;
        for _ in 0..(60.0 * 60.0) as usize {
            for e in r.step(t, DriveInput::default(), 1.0 / 60.0) {
                fired +=
                    matches!(e, crate::race::RaceEvent::Combat(CombatEvent::Fire { .. })) as u32;
            }
        }
        assert!(fired >= 5, "bots fired only {fired} items in a minute");
    }
}
