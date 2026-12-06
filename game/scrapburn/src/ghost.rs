//! Time-trial ghosts: record the kart's transform each lap, keep the best, replay it.

use std::path::{Path, PathBuf};

use glam::{Quat, Vec3};

const SAMPLE_DT: f32 = 1.0 / 30.0;
const MAGIC: &[u8; 4] = b"NRGH";
const VERSION: u32 = 1;
// Original readers stop after the sample array. The optional trailer stores both timing gates.
const SPLIT_TAG: &[u8; 4] = b"SPL1";
type GateTimes = [(u32, f64); 2];

fn read_gate_times(trailer: &[u8], lap_time: f64) -> Option<GateTimes> {
    let data = trailer.strip_prefix(SPLIT_TAG)?;
    let read = |bytes: &[u8]| {
        Some((
            u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?),
            f64::from_le_bytes(bytes.get(4..12)?.try_into().ok()?),
        ))
    };
    let (a, b) = (read(data.get(..12)?)?, read(data.get(12..)?)?);
    (a.0 > 0 && a.0 < b.0 && a.1 > 0.0 && a.1 < b.1 && b.1 < lap_time).then_some([a, b])
}
/// Bytes per sample: t, pos (3), rot (4).
const SAMPLE_BYTES: usize = 8 * 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostSample {
    /// Seconds since the lap started.
    pub t: f32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

/// One recorded lap.
#[derive(Debug, Clone, PartialEq)]
pub struct Ghost {
    pub lap_time: f64,
    pub samples: Vec<GhostSample>,
    gate_times: Option<GateTimes>,
}

impl Ghost {
    /// Interpolated transform `t` seconds into the lap, or `None` outside it.
    pub fn sample(&self, t: f32) -> Option<(Vec3, Quat)> {
        let s = &self.samples;
        if s.is_empty() || t < s[0].t || t > s[s.len() - 1].t {
            return None;
        }
        let i = s.partition_point(|x| x.t <= t).clamp(1, s.len() - 1);
        let (a, b) = (s[i - 1], s[i]);
        let k = ((t - a.t) / (b.t - a.t).max(1e-6)).clamp(0.0, 1.0);
        let pos = Vec3::from_array(a.pos).lerp(Vec3::from_array(b.pos), k);
        let rot = Quat::from_array(a.rot).slerp(Quat::from_array(b.rot), k);
        Some((pos, rot))
    }

    /// Use the recorded crossing, or reconstruct it from the ordered samples of an older lap.
    pub fn split_time(&self, checkpoints: &[crate::track::Checkpoint], gate: usize) -> Option<f64> {
        checkpoints.get(gate)?;
        if let Some((_, t)) = self
            .gate_times
            .iter()
            .flatten()
            .find(|(id, _)| *id as usize == gate)
        {
            return Some(*t);
        }
        let mut next = 1;
        for pair in self.samples.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            if let Some(f) =
                crate::laps::crossing_fraction(checkpoints.get(next)?, a.pos.into(), b.pos.into())
            {
                if next == gate {
                    return Some(f64::from(a.t + f * (b.t - a.t)));
                }
                next += 1;
            }
        }
        None
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + self.samples.len() * SAMPLE_BYTES);
        out.extend(MAGIC);
        out.extend(VERSION.to_le_bytes());
        out.extend(self.lap_time.to_le_bytes());
        out.extend((self.samples.len() as u32).to_le_bytes());
        for s in &self.samples {
            out.extend(s.t.to_le_bytes());
            for v in s.pos.iter().chain(&s.rot) {
                out.extend(v.to_le_bytes());
            }
        }
        if let Some(gates) = self.gate_times {
            out.extend(SPLIT_TAG);
            for (id, t) in gates {
                out.extend(id.to_le_bytes());
                out.extend(t.to_le_bytes());
            }
        }
        out
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.get(0..4)? != MAGIC || u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) != VERSION {
            return None;
        }
        let lap_time = f64::from_le_bytes(b.get(8..16)?.try_into().ok()?);
        let n = u32::from_le_bytes(b.get(16..20)?.try_into().ok()?) as usize;
        let (body, trailer) = b
            .get(20..)?
            .split_at_checked(n.checked_mul(SAMPLE_BYTES)?)?;
        let f =
            |i: usize| f32::from_le_bytes(body[i * 4..i * 4 + 4].try_into().expect("4-byte slice"));
        let samples: Vec<GhostSample> = (0..n)
            .map(|k| {
                let o = k * 8;
                GhostSample {
                    t: f(o),
                    pos: [f(o + 1), f(o + 2), f(o + 3)],
                    rot: [f(o + 4), f(o + 5), f(o + 6), f(o + 7)],
                }
            })
            .collect();
        // Only accept ghosts that can be played back: 2+ samples, finite values, ordered time.
        let finite =
            |s: &GhostSample| s.t.is_finite() && s.pos.iter().chain(&s.rot).all(|v| v.is_finite());
        let ordered = samples.windows(2).all(|w: &[GhostSample]| w[1].t > w[0].t);
        let ok = lap_time.is_finite()
            && lap_time > 0.0
            && samples.len() >= 2
            && samples.iter().all(finite)
            && ordered;
        ok.then(|| Ghost {
            lap_time,
            samples,
            gate_times: read_gate_times(trailer, lap_time),
        })
    }
}

/// Samples the kart at 30 Hz during a lap.
#[derive(Debug, Default)]
pub struct GhostRecorder {
    gates: [Option<(u32, f64)>; 2],
    samples: Vec<GhostSample>,
}

impl GhostRecorder {
    /// Records if at least one sample period passed since the last sample.
    pub fn record(&mut self, t: f32, pos: Vec3, rot: Quat) {
        if self
            .samples
            .last()
            .is_none_or(|s| t - s.t >= SAMPLE_DT - 1e-4)
        {
            self.samples.push(GhostSample {
                t,
                pos: pos.to_array(),
                rot: rot.to_array(),
            });
        }
    }

    pub fn record_gate(&mut self, index: usize, checkpoint: usize, elapsed: f64) {
        if let Some(slot) = self.gates.get_mut(index) {
            *slot = u32::try_from(checkpoint).ok().map(|id| (id, elapsed));
        }
    }

    /// Ends the lap and starts a fresh recording.
    pub fn finish(&mut self, lap_time: f64) -> Ghost {
        let [first, second] = std::mem::take(&mut self.gates);
        Ghost {
            gate_times: first.zip(second).map(|(a, b)| [a, b]),
            lap_time,
            samples: std::mem::take(&mut self.samples),
        }
    }
}

/// The fastest lap so far.
#[derive(Debug, Default)]
pub struct BestGhost {
    best: Option<Ghost>,
}

impl BestGhost {
    pub fn from_ghost(g: Option<Ghost>) -> Self {
        Self { best: g }
    }

    /// Keeps `g` if it is faster; returns true when it became the best.
    pub fn offer(&mut self, g: Ghost) -> bool {
        if self.best.as_ref().is_none_or(|b| g.lap_time < b.lap_time) && g.samples.len() >= 2 {
            self.best = Some(g);
            return true;
        }
        false
    }

    pub fn ghost(&self) -> Option<&Ghost> {
        self.best.as_ref()
    }
}

/// `$XDG_DATA_HOME/scrapburn`, `$HOME/.local/share/scrapburn`, or `%APPDATA%/scrapburn`.
pub fn data_dir_from(
    xdg: Option<PathBuf>,
    home: Option<PathBuf>,
    appdata: Option<PathBuf>,
) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute() || p.to_string_lossy().starts_with('/'))
        .or_else(|| appdata.clone().filter(|_| cfg!(windows)))
        .or_else(|| home.map(|h| h.join(".local").join("share")))
        .or(appdata)
        .map(|d| d.join("scrapburn"))
}

/// Write `bytes` to `path` so a crash never leaves a half-written file: write a sibling temp
/// file, then rename it into place. Creates the parent directory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub fn data_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    data_dir_from(env("XDG_DATA_HOME"), env("HOME"), env("APPDATA"))
}

pub fn ghost_path(dir: &Path, track: &str) -> PathBuf {
    dir.join("ghosts").join(format!("{track}.ghost"))
}

pub fn class_ghost_path(dir: &Path, track: &str, trail: bool) -> PathBuf {
    if trail {
        ghost_path(dir, &format!("trail/{track}"))
    } else {
        ghost_path(dir, track)
    }
}

pub fn load(path: &Path) -> Option<Ghost> {
    Ghost::decode(&std::fs::read(path).ok()?)
}

pub fn save(path: &Path, g: &Ghost) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Write then rename, so a crash never leaves a half-written best lap.
    let tmp = path.with_extension("ghost.tmp");
    std::fs::write(&tmp, g.encode())?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};

    #[test]
    fn recorded_gate_times_survive_sparse_samples_and_reset_at_the_finish() {
        use crate::track::{TRACKS, build_track, split_gates};
        let track = build_track(&TRACKS[0]);
        let [a, b] = split_gates(track.id, track.checkpoints.len());
        let mut recorder = GhostRecorder::default();
        // The two samples alone do not cross a gate.
        recorder.record(0.0, Vec3::ZERO, Quat::IDENTITY);
        recorder.record(1.0, Vec3::ZERO, Quat::IDENTITY);
        recorder.record_gate(0, a, 0.123456789);
        recorder.record_gate(1, b, 0.987654321);
        let bytes = recorder.finish(1.0).encode();
        let loaded = Ghost::decode(&bytes).unwrap();
        assert_eq!(loaded.split_time(&track.checkpoints, a), Some(0.123456789));
        assert_eq!(loaded.split_time(&track.checkpoints, b), Some(0.987654321));
        assert!(recorder.finish(1.0).gate_times.is_none());
        let truncated = Ghost::decode(&bytes[..bytes.len() - 1]).unwrap();
        assert!(truncated.split_time(&track.checkpoints, a).is_none());
        let mut invalid = bytes;
        let end = invalid.len();
        invalid[end - 8..].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(Ghost::decode(&invalid).unwrap().gate_times.is_none());
    }

    #[test]
    fn saved_ghost_interpolates_ordered_splits_on_every_track() {
        use crate::track::{TRACKS, build_track, split_gates};
        for def in &TRACKS {
            let track = build_track(def);
            let mut recorder = GhostRecorder::default();
            for (i, cp) in track.checkpoints.iter().enumerate().skip(1) {
                let t = i as f32;
                recorder.record(t - 0.125, cp.center - cp.forward, Quat::IDENTITY);
                recorder.record(t + 0.125, cp.center + cp.forward, Quat::IDENTITY);
            }
            let ghost = Ghost::decode(&recorder.finish(100.0).encode()).unwrap();
            for gate in split_gates(def.id, track.checkpoints.len()) {
                let t = ghost.split_time(&track.checkpoints, gate).unwrap();
                assert!((t - gate as f64).abs() < 0.001);
            }
        }
    }

    #[test]
    fn write_atomic_creates_dirs_and_replaces() {
        let dir = std::env::temp_dir().join(format!("scrapburn-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("sub").join("file");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temp file left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lap(time_scale: f32) -> Ghost {
        let mut r = GhostRecorder::default();
        for i in 0..=60 {
            let t = i as f32 / 30.0 * time_scale;
            r.record(
                t,
                Vec3::new(i as f32, 0.0, 0.0),
                Quat::from_rotation_y(i as f32 * 0.01),
            );
        }
        r.finish(2.0 * time_scale as f64)
    }

    #[test]
    fn records_at_30hz_and_interpolates() {
        let mut r = GhostRecorder::default();
        for i in 0..120 {
            r.record(
                i as f32 / 120.0,
                Vec3::new(i as f32, 0.0, 0.0),
                Quat::IDENTITY,
            );
        }
        let g = r.finish(1.0);
        assert!(
            (29..=31).contains(&g.samples.len()),
            "{} samples for 1 s",
            g.samples.len()
        );
        let (p, _) = g.sample(0.5).unwrap();
        assert!((p.x - 60.0).abs() < 2.5, "halfway position {p}");
        assert!(g.sample(5.0).is_none(), "past the end the ghost is gone");
    }

    #[test]
    fn keeps_only_better_laps() {
        let mut best = BestGhost::default();
        assert!(best.offer(lap(1.0)));
        assert!(!best.offer(lap(1.5)), "slower lap ignored");
        assert!(best.offer(lap(0.8)), "faster lap replaces");
        assert_eq!(best.ghost().unwrap().lap_time, 2.0 * 0.8f32 as f64);
    }

    #[test]
    fn encode_decode_round_trip() {
        let g = lap(1.0);
        let back = Ghost::decode(&g.encode()).unwrap();
        assert_eq!(back.lap_time, g.lap_time);
        assert_eq!(back.samples.len(), g.samples.len());
        assert_eq!(back.samples[7].pos, g.samples[7].pos);
        assert!(Ghost::decode(b"garbage").is_none());
    }

    #[test]
    fn decode_rejects_unplayable_ghosts() {
        let mut one = lap(1.0);
        one.samples.truncate(1);
        assert!(Ghost::decode(&one.encode()).is_none(), "one sample");
        let mut nan = lap(1.0);
        nan.samples[3].pos[0] = f32::NAN;
        assert!(Ghost::decode(&nan.encode()).is_none(), "NaN position");
        let mut backwards = lap(1.0);
        backwards.samples.swap(2, 5);
        assert!(
            Ghost::decode(&backwards.encode()).is_none(),
            "out-of-order time"
        );
    }

    #[test]
    fn data_dir_prefers_xdg() {
        let d = data_dir_from(Some("/x/data".into()), Some("/home/u".into()), None).unwrap();
        assert_eq!(d, std::path::PathBuf::from("/x/data/scrapburn"));
        let d = data_dir_from(None, Some("/home/u".into()), None).unwrap();
        assert_eq!(
            d,
            std::path::PathBuf::from("/home/u/.local/share/scrapburn")
        );
        let d = data_dir_from(None, None, Some("C:/Users/u/AppData/Roaming".into())).unwrap();
        assert_eq!(
            d,
            std::path::PathBuf::from("C:/Users/u/AppData/Roaming/scrapburn")
        );
    }
}
