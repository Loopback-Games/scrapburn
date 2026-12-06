//! Procedural sound: engines, skids, one-shot effects. Pure, sample-accurate, testable.

use std::f32::consts::TAU;

use crate::music::Music;
use crate::songs::Theme;

/// Soundtrack level in the final mix.
const MUSIC_LEVEL: f32 = 0.42;

/// Engine revs (0..~1.1) for a speed ratio (of top speed): idle at rest, climbing through
/// five gears and dropping at each shift, still pulling in top gear above top speed (boosts).
pub fn engine_rpm(ratio: f32) -> f32 {
    const SHIFTS: [f32; 6] = [0.0, 0.16, 0.34, 0.54, 0.76, 1.0];
    let r = ratio.max(0.0);
    let g = (0..5).find(|&g| r < SHIFTS[g + 1]).unwrap_or(4);
    let t = ((r - SHIFTS[g]) / (SHIFTS[g + 1] - SHIFTS[g])).min(1.3);
    let floor = if g == 0 { 0.16 } else { 0.42 };
    floor + (0.95 - floor) * t
}

/// One-shot effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sfx {
    Pickup,
    NailShot,
    NailBurst {
        rounds: u8,
        interval_ms: u16,
    },
    Scattershot,
    Shockwave,
    HolyChimes,
    Harpoon,
    Hit,
    Zap,
    Explosion,
    Whoosh,
    Beep,
    BeepGo,
    Finish,
    /// Menu: the selection moved.
    UiMove,
    /// Menu: a choice was activated.
    UiSelect,
    /// Menu: went back or closed.
    UiBack,
}

/// A volume group. `Master` scales the whole mix before the soft clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Master,
    Music,
    Effects,
    Engines,
    Ui,
}

impl Bus {
    const COUNT: usize = 5;
}

impl Sfx {
    /// Menu sounds go to the [`Bus::Ui`] bus, everything else to [`Bus::Effects`].
    fn is_ui(self) -> bool {
        matches!(self, Sfx::UiMove | Sfx::UiSelect | Sfx::UiBack)
    }

    fn duration(self) -> f32 {
        match self {
            Sfx::Pickup => 0.3,
            Sfx::NailShot => 0.09,
            Sfx::NailBurst {
                rounds,
                interval_ms,
            } => f32::from(rounds.max(1)) * f32::from(interval_ms.max(1)) / 1000.,
            Sfx::Scattershot => 0.24,
            Sfx::Shockwave => 0.54,
            Sfx::HolyChimes => 3.0,
            Sfx::Harpoon => 0.5,
            Sfx::Hit => 0.35,
            Sfx::Zap => 0.35,
            Sfx::Explosion => 1.8,
            Sfx::Whoosh => 0.7,
            Sfx::Beep => 0.2,
            Sfx::BeepGo => 0.6,
            Sfx::Finish => 1.24,
            Sfx::UiMove => 0.05,
            Sfx::UiSelect => 0.1,
            Sfx::UiBack => 0.09,
        }
    }
}

/// Combustion cadence and intake voicing for the four chassis classes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum EngineVoice {
    #[default]
    Sport,
    Diesel,
    Quad,
    Motocross,
}

impl EngineVoice {
    // Idle firing rate, rev range, exhaust body and intake brightness.
    fn tuning(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Sport => (30., 158., 0.31, 0.40),
            Self::Diesel => (22., 100., 0.49, 0.17),
            Self::Quad => (20., 125., 0.36, 0.56),
            Self::Motocross => (32., 207., 0.17, 0.83),
        }
    }
}

/// Messages from the game to the mixer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Voice {
        id: u8,
        voice: EngineVoice,
    },
    /// Continuous engine for kart `id`: `rpm` 0..1, `load` (throttle) 0..1, `gain` 0..1,
    /// `pan` -1 (left)..1 (right).
    Engine {
        id: u8,
        rpm: f32,
        load: f32,
        gain: f32,
        pan: f32,
    },
    /// Tire squeal for kart `id` while drifting (gain 0 stops it).
    Skid {
        id: u8,
        gain: f32,
        pan: f32,
    },
    Play {
        sfx: Sfx,
        gain: f32,
        pan: f32,
    },
    /// The Plasma Orb's hum (gain 0 when none is flying).
    OrbHum {
        gain: f32,
        pan: f32,
    },
    /// Silences every continuous voice (menus, pause). The soundtrack has its own control.
    StopLoops,
    /// The soundtrack: which piece (a change fades the old one out, then starts the new one
    /// from the top), `gain` 0..1 (0 fades it out, and it next starts from the top),
    /// `muffle` 0..1 (as heard behind the pause menu), `intensity` 0..1 (the final lap's
    /// extra layers).
    Music {
        theme: Theme,
        gain: f32,
        muffle: f32,
        intensity: f32,
    },
    /// The level of a volume group, 0..1 (1 is unity). Every bus starts at unity.
    Volume {
        bus: Bus,
        gain: f32,
    },
}

const VOICES: usize = 16;
const MAX_ONE_SHOTS: usize = 48;

#[derive(Debug, Clone, Copy, Default)]
struct Loop {
    voice: EngineVoice,
    intake_phase: f32,
    /// Remaining time in the ignition cut during a loaded upshift.
    shift_cut: f32,
    rpm: f32,
    gain: f32,
    pan: f32,
    target_rpm: f32,
    target_gain: f32,
    target_pan: f32,
    phase: f32,
    sub_phase: f32,
    lp: f32,
    load: f32,
    target_load: f32,
    /// Which cylinder fires next (uneven firing gives the burble).
    cyl: usize,
    /// DC-blocking filter state.
    hp: f32,
    /// Seconds of exhaust crackle left (after lifting off at high revs).
    crackle: f32,
    /// Envelope of the current backfire pop.
    pop: f32,
}

/// Relative strength of each firing in a cross-plane V8's cycle.
const FIRING: [f32; 8] = [1.0, 0.72, 0.9, 0.66, 0.95, 0.7, 0.85, 0.62];

#[derive(Debug, Clone, Copy)]
struct OneShot {
    sfx: Sfx,
    t: f32,
    gain: f32,
    pan: f32,
    phase: f32,
    lp: f32,
}

pub struct Mixer {
    rate: f32,
    engines: [Loop; VOICES],
    skids: [Loop; VOICES],
    orb: Loop,
    shots: Vec<OneShot>,
    music: Music,
    noise: u32,
    /// Gain per [`Bus`], indexed by `Bus as usize`.
    buses: [f32; Bus::COUNT],
}

/// Equal-power pan gains (left, right).
fn pan_gains(pan: f32) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * 0.25 * std::f32::consts::PI;
    (a.cos(), a.sin())
}

impl Mixer {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            engines: [Loop::default(); VOICES],
            skids: [Loop::default(); VOICES],
            orb: Loop::default(),
            shots: Vec::new(),
            music: Music::new(rate),
            noise: 0x1234_5678,
            buses: [1.0; Bus::COUNT],
        }
    }

    pub fn active_one_shots(&self) -> usize {
        self.shots.len()
    }

    /// Whether the soundtrack is running.
    pub fn music_playing(&self) -> bool {
        self.music.playing()
    }

    pub fn apply(&mut self, cmd: Command) {
        // A NaN would stick in the filters and silence the mix for good: drop such commands.
        let finite = match cmd {
            Command::Engine {
                rpm,
                load,
                gain,
                pan,
                ..
            } => rpm.is_finite() && load.is_finite() && gain.is_finite() && pan.is_finite(),
            Command::Skid { gain, pan, .. } | Command::Play { gain, pan, .. } => {
                gain.is_finite() && pan.is_finite()
            }
            Command::OrbHum { gain, pan } => gain.is_finite() && pan.is_finite(),
            Command::Music {
                gain,
                muffle,
                intensity,
                ..
            } => gain.is_finite() && muffle.is_finite() && intensity.is_finite(),
            Command::Volume { gain, .. } => gain.is_finite(),
            Command::StopLoops | Command::Voice { .. } => true,
        };
        if !finite {
            return;
        }
        match cmd {
            Command::Voice { id, voice } => self.engines[id as usize % VOICES].voice = voice,
            Command::Engine {
                id,
                rpm,
                load,
                gain,
                pan,
            } => {
                let e = &mut self.engines[id as usize % VOICES];
                if e.target_gain == 0.0 && e.gain < 1e-4 {
                    e.rpm = rpm; // start at pitch instead of sliding up from zero
                    e.pan = pan;
                }
                let load = load.clamp(0.0, 1.0);
                if e.target_gain > 0. && load > 0.55 && e.target_rpm - rpm > 0.30 {
                    e.shift_cut = 0.075;
                }
                // Lifting off hard at high revs: the exhaust crackles and pops.
                if e.target_load > 0.6 && load < 0.2 && e.rpm > 0.55 {
                    e.crackle = 0.7;
                }
                (e.target_rpm, e.target_gain, e.target_pan, e.target_load) =
                    (rpm.clamp(0.0, 1.2), gain.clamp(0.0, 1.0), pan, load);
            }
            Command::Skid { id, gain, pan } => {
                let k = &mut self.skids[id as usize % VOICES];
                (k.target_gain, k.target_pan) = (gain.clamp(0.0, 1.0), pan);
            }
            Command::Play { sfx, gain, pan } => {
                if self.shots.len() >= MAX_ONE_SHOTS {
                    self.shots.remove(0);
                }
                self.shots.push(OneShot {
                    sfx,
                    t: 0.0,
                    gain: gain.clamp(0.0, 1.0),
                    pan,
                    phase: 0.0,
                    lp: 0.0,
                });
            }
            Command::OrbHum { gain, pan } => {
                self.orb.target_gain = gain.clamp(0., 1.);
                self.orb.target_pan = pan.clamp(-1., 1.);
            }
            Command::Music {
                theme,
                gain,
                muffle,
                intensity,
            } => self.music.set(theme, gain, muffle, intensity),
            Command::Volume { bus, gain } => self.buses[bus as usize] = gain.clamp(0.0, 1.0),
            Command::StopLoops => {
                for v in self.engines.iter_mut().chain(self.skids.iter_mut()) {
                    v.target_gain = 0.0;
                }
                self.orb.target_gain = 0.0;
            }
        }
    }

    fn white(&mut self) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Fills interleaved `out` (`channels` per frame); stereo panning on the first two.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        let dt = 1.0 / self.rate;
        let smooth = 1.0 - (-dt * 20.0).exp();
        let bus = |b: Bus| self.buses[b as usize];
        let (g_master, g_music, g_fx, g_eng, g_ui) = (
            bus(Bus::Master),
            bus(Bus::Music),
            bus(Bus::Effects),
            bus(Bus::Engines),
            bus(Bus::Ui),
        );
        for frame in out.chunks_mut(channels.max(1)) {
            // Per-bus sums: engines (with skids), effects (with the orb hum), menu sounds.
            let (mut el, mut er) = (0.0f32, 0.0f32);
            let (mut fl, mut fr) = (0.0f32, 0.0f32);
            let (mut ul, mut ur) = (0.0f32, 0.0f32);

            // Engines: a V8-style train of combustion pulses (uneven firing for the burble),
            // combustion noise riding on each pulse, a load-dependent tone filter, DC blocking and
            // soft saturation; plus exhaust crackle when lifting off at high revs.
            for i in 0..VOICES {
                if self.engines[i].gain < 1e-4 && self.engines[i].target_gain == 0.0 {
                    continue;
                }
                let (n1, n2) = (self.white(), self.white());
                let e = &mut self.engines[i];
                e.rpm += (e.target_rpm - e.rpm) * smooth * 0.3;
                e.gain += (e.target_gain - e.gain) * smooth;
                e.pan += (e.target_pan - e.pan) * smooth;
                e.load += (e.target_load - e.load) * smooth * 0.5;
                let (idle, range, bass, bite) = e.voice.tuning();
                // A soft uneven idle gives way to an even firing rate under load.
                let cadence = 1.0 + (FIRING[e.cyl] - 0.8) * (0.15 - 0.1 * e.load);
                let f = (idle + e.rpm * range) * cadence;
                e.phase += f * dt;
                if e.phase >= 1.0 {
                    e.phase -= 1.0;
                    e.cyl = (e.cyl + 1) % FIRING.len();
                }
                e.sub_phase = (e.sub_phase + f * 0.5 * dt).fract();
                let pulse = (-e.phase * 7.0).exp() * FIRING[e.cyl];
                let body = (e.sub_phase * TAU).sin() * bass;
                // Intake resonance tracks shaft speed and opens as the throttle comes on.
                e.intake_phase = (e.intake_phase + f * 3.0 * dt).fract();
                let intake = (e.intake_phase * TAU + 0.8 * (e.phase * TAU).sin()).sin();
                let raw = pulse
                    + n1 * pulse * (0.14 + 0.16 * e.load)
                    + body
                    + intake * bite * (0.06 + e.load * 0.40);
                let cutoff = 0.04 + 0.22 * e.rpm.min(1.0) + 0.22 * e.load;
                e.lp += (raw - e.lp) * cutoff;
                e.hp += (e.lp - e.hp) * 0.004;
                let x = e.lp - e.hp;
                let drive = 1.6 + 2.4 * e.load;
                let mut y = (x * drive).tanh();
                if e.crackle > 0.0 {
                    e.crackle -= dt;
                    if n2 > 0.9997 {
                        e.pop = 1.0;
                    }
                }
                if e.pop > 1e-3 {
                    y += n1 * e.pop * 2.4;
                    e.pop *= 0.993;
                }
                // A brief dip between gears makes a shift audible over the music.
                let ignition = if e.shift_cut > 0. {
                    let cut = (std::f32::consts::PI * e.shift_cut / 0.075).sin();
                    e.shift_cut = (e.shift_cut - dt).max(0.);
                    1. - 0.70 * cut * cut
                } else {
                    1.
                };
                let s = y * ignition * e.gain * (0.18 + 0.1 * e.load);
                let (gl, gr) = pan_gains(e.pan);
                el += s * gl;
                er += s * gr;
            }

            // Skids: band-limited noise.
            for i in 0..VOICES {
                if self.skids[i].gain < 1e-4 && self.skids[i].target_gain == 0.0 {
                    continue;
                }
                let n = self.white();
                let k = &mut self.skids[i];
                k.gain += (k.target_gain - k.gain) * smooth;
                k.pan += (k.target_pan - k.pan) * smooth;
                k.lp += (n - k.lp) * 0.35;
                let s = (n - k.lp) * k.gain * 0.12;
                let (gl, gr) = pan_gains(k.pan);
                el += s * gl;
                er += s * gr;
            }

            // Plasma Orb hum: a low throb.
            {
                let o = &mut self.orb;
                o.gain += (o.target_gain - o.gain) * smooth;
                if o.gain > 1e-4 || o.target_gain > 0.0 {
                    o.phase = (o.phase + 55.0 * dt).fract();
                    o.sub_phase = (o.sub_phase + 3.0 * dt).fract();
                    let s = (o.phase * TAU).sin()
                        * (0.6 + 0.4 * (o.sub_phase * TAU).sin())
                        * o.gain
                        * 0.35;
                    o.pan += (o.target_pan - o.pan) * smooth;
                    let (left, right) = pan_gains(o.pan);
                    fl += s * left;
                    fr += s * right;
                }
            }

            // One-shots.
            let mut k = 0;
            while k < self.shots.len() {
                let n = self.white();
                let sh = &mut self.shots[k];
                let t = sh.t;
                let d = sh.sfx.duration();
                let env = (1.0 - t / d).clamp(0.0, 1.0);
                let s = match sh.sfx {
                    Sfx::Pickup => {
                        let f = if t < 0.12 { 880.0 } else { 1320.0 };
                        sh.phase = (sh.phase + f * dt).fract();
                        (sh.phase * TAU).sin() * env * 0.35
                    }
                    Sfx::NailShot | Sfx::NailBurst { .. } => {
                        let env = if let Sfx::NailBurst { interval_ms, .. } = sh.sfx {
                            1. - (t * 1000. / f32::from(interval_ms.max(1))).fract()
                        } else {
                            env
                        };
                        sh.phase = (sh.phase + (380. + 1720. * env.powi(4)) * dt).fract();
                        let click = n * env.powi(6);
                        ((sh.phase * TAU).sin() * 0.48 + click) * env * env * 0.48
                    }
                    Sfx::Scattershot => {
                        sh.phase = (sh.phase + (72. + 260. * env.powi(5)) * dt).fract();
                        sh.lp += (n - sh.lp) * (0.06 + env * 0.42);
                        ((sh.phase * TAU).sin() * 0.62 + sh.lp) * env.powi(3) * 0.65
                    }
                    Sfx::Shockwave => {
                        sh.phase = (sh.phase + (47. + 350. * env.powi(3)) * dt).fract();
                        let carrier = sh.phase * TAU;
                        (carrier + (carrier * 2.).sin() * env * 2.4).sin() * env * 0.55
                    }
                    Sfx::HolyChimes => {
                        // Three bells ascend through a major triad before the blast.
                        let hz = [392., 493.88, 587.33][(t as usize).min(2)];
                        sh.phase = (sh.phase + hz * dt).fract();
                        let p = sh.phase * TAU;
                        let beat = t.fract();
                        let envelope = (beat * 70.).min(1.) * (1. - beat).powi(3);
                        (p.sin() + 0.32 * (p * 2.).sin() + 0.13 * (p * 4.).sin()) * envelope * 0.30
                    }
                    Sfx::Harpoon => {
                        sh.phase += dt;
                        let ring = (sh.phase * 310.0 * TAU).sin()
                            + (sh.phase * 745.0 * TAU).sin() * 0.6
                            + (sh.phase * 1180.0 * TAU).sin() * 0.4;
                        (ring * 0.25 + n * 0.25 * env) * env * 0.35
                    }
                    Sfx::Hit => {
                        sh.phase = (sh.phase + (120.0 - 60.0 * t / d) * dt).fract();
                        sh.lp += (n - sh.lp) * 0.2;
                        ((sh.phase * TAU).sin() * 0.7 + sh.lp * 0.8) * env * env * 0.5
                    }
                    Sfx::Zap => {
                        sh.phase = (sh.phase + 95.0 * dt).fract();
                        let buzz = if sh.phase < 0.5 { 1.0 } else { -1.0 };
                        (buzz * 0.4 + n * 0.5) * env * 0.3
                    }
                    Sfx::Explosion => {
                        sh.phase = (sh.phase + (60.0 - 25.0 * t / d) * dt).fract();
                        sh.lp += (n - sh.lp) * (0.05 + 0.3 * env);
                        ((sh.phase * TAU).sin() * env * 0.9 + sh.lp * 1.4) * env * env * 0.6
                    }
                    Sfx::Whoosh => {
                        let cut = 0.02 + 0.3 * (t / d);
                        sh.lp += (n - sh.lp) * cut;
                        sh.lp * (env * (1.0 - env) * 4.0) * 0.5
                    }
                    Sfx::UiMove => {
                        // A short, soft tick.
                        sh.phase = (sh.phase + 1500.0 * dt).fract();
                        (sh.phase * TAU).sin() * env * env * 0.25
                    }
                    Sfx::UiSelect => {
                        // A rising two-note chirp.
                        let f = if t < 0.04 { 880.0 } else { 1320.0 };
                        sh.phase = (sh.phase + f * dt).fract();
                        (sh.phase * TAU).sin() * env * 0.28
                    }
                    Sfx::UiBack => {
                        // A falling two-note chirp.
                        let f = if t < 0.035 { 700.0 } else { 480.0 };
                        sh.phase = (sh.phase + f * dt).fract();
                        (sh.phase * TAU).sin() * env * 0.28
                    }
                    Sfx::Finish => {
                        // Short brass-like pickup notes resolve into a sustained octave.
                        let (hz, age) = if t < 0.42 {
                            let note = ((t / 0.14) as usize).min(2);
                            ([392., 493.88, 587.33][note], t - note as f32 * 0.14)
                        } else {
                            (783.99, t - 0.42)
                        };
                        sh.phase = (sh.phase + hz * dt).fract();
                        let p = sh.phase * TAU;
                        let attack = (age * 65.).clamp(0., 1.);
                        let release = if t < 0.42 {
                            ((0.14 - age) * 32.).clamp(0., 1.)
                        } else {
                            env.sqrt()
                        };
                        (p.sin() + 0.35 * (2. * p).sin() + 0.16 * (3. * p).sin())
                            * attack
                            * release
                            * 0.42
                    }
                    Sfx::Beep | Sfx::BeepGo => {
                        let f = if sh.sfx == Sfx::Beep { 520.0 } else { 1040.0 };
                        sh.phase = (sh.phase + f * dt).fract();
                        (sh.phase * TAU).sin() * env.sqrt() * 0.3
                    }
                };
                let s = s * sh.gain;
                let (gl, gr) = pan_gains(sh.pan);
                if sh.sfx.is_ui() {
                    ul += s * gl;
                    ur += s * gr;
                } else {
                    fl += s * gl;
                    fr += s * gr;
                }
                sh.t += dt;
                if sh.t >= d {
                    self.shots.swap_remove(k);
                } else {
                    k += 1;
                }
            }

            // The soundtrack sits under the race: engines and effects stay on top.
            let (ml, mr) = self.music.frame();
            let l = (el * g_eng + fl * g_fx + ul * g_ui + ml * MUSIC_LEVEL * g_music) * g_master;
            let r = (er * g_eng + fr * g_fx + ur * g_ui + mr * MUSIC_LEVEL * g_music) * g_master;

            // Soft clip so stacked effects never exceed full scale.
            let (l, r) = (l.tanh(), r.tanh());
            for (c, sample) in frame.iter_mut().enumerate() {
                *sample = match c {
                    0 => l,
                    1 => r,
                    _ => 0.5 * (l + r),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn render(m: &mut Mixer, secs: f32) -> Vec<f32> {
        let mut buf = vec![0.0; (RATE * secs) as usize * 2];
        m.render(&mut buf, 2);
        buf
    }

    /// Fundamental frequency (Hz) of the left channel by autocorrelation: the shortest lag
    /// whose correlation is close to the strongest (sub-harmonics would otherwise win).
    fn pitch(buf: &[f32]) -> f32 {
        let x: Vec<f32> = buf.chunks(2).map(|f| f[0]).collect();
        let (lo, hi) = ((RATE / 400.0) as usize, (RATE / 20.0) as usize);
        let corr: Vec<f32> = (lo..hi)
            .map(|lag| x.iter().zip(&x[lag..]).map(|(a, b)| a * b).sum::<f32>())
            .collect();
        let best = corr.iter().cloned().fold(f32::MIN, f32::max);
        let lag = corr.iter().position(|c| *c >= best * 0.8).unwrap_or(0) + lo;
        RATE / lag as f32
    }

    #[test]
    fn silent_by_default() {
        let mut m = Mixer::new(RATE);
        assert!(render(&mut m, 0.1).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn engine_pitch_rises_with_rpm() {
        let mut slow = Mixer::new(RATE);
        slow.apply(Command::Engine {
            id: 0,
            rpm: 0.1,
            load: 0.5,
            gain: 0.8,
            pan: 0.0,
        });
        render(&mut slow, 0.5);
        let low = pitch(&render(&mut slow, 0.5));
        let mut fast = Mixer::new(RATE);
        fast.apply(Command::Engine {
            id: 0,
            rpm: 0.95,
            load: 0.5,
            gain: 0.8,
            pan: 0.0,
        });
        render(&mut fast, 0.5);
        let high = pitch(&render(&mut fast, 0.5));
        assert!(high > low * 2.0, "low {low} Hz, high {high} Hz");
    }

    fn engine(m: &mut Mixer, rpm: f32, load: f32) {
        m.apply(Command::Engine {
            id: 0,
            rpm,
            load,
            gain: 0.8,
            pan: 0.0,
        });
    }

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
    }

    #[test]
    fn the_engine_is_louder_under_load() {
        let mut on = Mixer::new(RATE);
        engine(&mut on, 0.6, 1.0);
        render(&mut on, 0.5);
        let mut off = Mixer::new(RATE);
        engine(&mut off, 0.6, 0.0);
        render(&mut off, 0.5);
        let (a, b) = (rms(&render(&mut on, 0.5)), rms(&render(&mut off, 0.5)));
        assert!(a > b * 1.3, "on throttle {a}, coasting {b}");
    }

    #[test]
    fn lifting_off_at_high_revs_crackles() {
        let peaks = |lift: bool| {
            let mut m = Mixer::new(RATE);
            engine(&mut m, 0.9, if lift { 1.0 } else { 0.0 });
            render(&mut m, 0.5);
            engine(&mut m, 0.9, 0.0);
            render(&mut m, 0.05);
            let buf = render(&mut m, 0.6);
            let base = rms(&buf);
            buf.iter().filter(|s| s.abs() > base * 4.0).count()
        };
        assert!(
            peaks(true) > peaks(false) + 20,
            "lift-off {} vs steady {}",
            peaks(true),
            peaks(false)
        );
    }

    #[test]
    fn firing_one_burst_schedules_each_report_at_the_weapon_cadence() {
        let mut mixer = Mixer::new(RATE);
        mixer.apply(Command::Play {
            sfx: Sfx::NailBurst {
                rounds: 12,
                interval_ms: 50,
            },
            gain: 1.,
            pan: 0.8,
        });
        for _ in 0..12 {
            let report = render(&mut mixer, 0.05);
            let split = report.len() / 4;
            assert!(rms(&report[..split]) > 3. * rms(&report[report.len() - split..]));
            let (left, right) = report
                .as_chunks::<2>()
                .0
                .iter()
                .fold((0., 0.), |(l, r), p| (l + p[0] * p[0], r + p[1] * p[1]));
            assert!(right > 2. * left);
        }
        render(&mut mixer, 0.01);
        assert_eq!(mixer.active_one_shots(), 0);
    }

    #[test]
    fn one_shots_finish() {
        let mut m = Mixer::new(RATE);
        m.apply(Command::Play {
            sfx: Sfx::Pickup,
            gain: 1.0,
            pan: 0.0,
        });
        let first = render(&mut m, 0.1);
        assert!(first.iter().any(|s| s.abs() > 0.01), "audible");
        render(&mut m, 3.0);
        assert!(
            render(&mut m, 0.1).iter().all(|s| s.abs() < 1e-4),
            "and then silent"
        );
        assert_eq!(m.active_one_shots(), 0);
    }

    #[test]
    fn output_stays_bounded() {
        let mut m = Mixer::new(RATE);
        for _ in 0..40 {
            m.apply(Command::Play {
                sfx: Sfx::Explosion,
                gain: 1.0,
                pan: 0.0,
            });
        }
        for id in 0..8 {
            m.apply(Command::Engine {
                id,
                rpm: 1.0,
                load: 1.0,
                gain: 1.0,
                pan: 0.0,
            });
        }
        assert!(render(&mut m, 0.5).iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn non_finite_commands_cannot_poison_the_mix() {
        let mut m = Mixer::new(RATE);
        m.apply(Command::Engine {
            id: 0,
            rpm: f32::NAN,
            load: 0.5,
            gain: 0.8,
            pan: f32::INFINITY,
        });
        m.apply(Command::Play {
            sfx: Sfx::Hit,
            gain: f32::NAN,
            pan: 0.0,
        });
        m.apply(Command::Engine {
            id: 1,
            rpm: 0.5,
            load: 0.5,
            gain: 0.5,
            pan: 0.0,
        });
        assert!(render(&mut m, 0.2).iter().all(|s| s.is_finite()));
    }

    #[test]
    fn panning_moves_sound() {
        let mut m = Mixer::new(RATE);
        m.apply(Command::Engine {
            id: 0,
            rpm: 0.5,
            load: 0.5,
            gain: 1.0,
            pan: -1.0,
        });
        render(&mut m, 0.3);
        let buf = render(&mut m, 0.2);
        let (l, r) = buf.chunks(2).fold((0.0f32, 0.0f32), |(l, r), f| {
            (l + f[0].abs(), r + f[1].abs())
        });
        assert!(l > r * 4.0, "left {l} right {r}");
    }

    fn energy(buf: &[f32]) -> f32 {
        buf.iter().map(|s| s * s).sum::<f32>()
    }

    /// Output energy of a mixer that has `setup` applied, after `secs` of rendering.
    fn heard(setup: &[Command], secs: f32) -> f32 {
        let mut m = Mixer::new(RATE);
        for c in setup {
            m.apply(*c);
        }
        energy(&render(&mut m, secs))
    }

    const ENGINE: Command = Command::Engine {
        id: 0,
        rpm: 0.5,
        load: 0.5,
        gain: 1.0,
        pan: 0.0,
    };
    const SHOT: Command = Command::Play {
        sfx: Sfx::Pickup,
        gain: 1.0,
        pan: 0.0,
    };
    const CLICK: Command = Command::Play {
        sfx: Sfx::UiSelect,
        gain: 1.0,
        pan: 0.0,
    };
    const SONG: Command = Command::Music {
        theme: Theme::Menu,
        gain: 1.0,
        muffle: 0.0,
        intensity: 0.0,
    };

    fn vol(bus: Bus, gain: f32) -> Command {
        Command::Volume { bus, gain }
    }

    #[test]
    fn a_silent_bus_silences_only_itself() {
        let all = [ENGINE, SHOT, CLICK, SONG];
        let base = heard(&all, 0.3);
        assert!(base > 0.0);
        for (bus, only) in [
            (Bus::Engines, ENGINE),
            (Bus::Effects, SHOT),
            (Bus::Ui, CLICK),
            (Bus::Music, SONG),
        ] {
            assert!(heard(&[only], 0.3) > 0.0, "{bus:?} is audible alone");
            let mut setup = vec![vol(bus, 0.0)];
            setup.push(only);
            assert_eq!(heard(&setup, 0.3), 0.0, "{bus:?} at zero is silent");
            // The other three stay audible with this bus off.
            let mut rest: Vec<Command> = all.iter().copied().filter(|c| *c != only).collect();
            let mut with_off = vec![vol(bus, 0.0)];
            with_off.append(&mut rest);
            assert!(heard(&with_off, 0.3) > 0.0, "{bus:?} off leaves the rest");
        }
    }

    #[test]
    fn master_scales_everything() {
        for only in [ENGINE, SHOT, CLICK, SONG] {
            let full = heard(&[only], 0.3);
            let half = heard(&[vol(Bus::Master, 0.5), only], 0.3);
            let off = heard(&[vol(Bus::Master, 0.0), only], 0.3);
            assert!(half > 0.0 && half < full * 0.5, "{only:?}: half is quieter");
            assert_eq!(off, 0.0, "{only:?}: master zero is silent");
        }
    }

    #[test]
    fn buses_start_at_unity_and_ignore_nonsense() {
        let base = heard(&[SHOT], 0.2);
        assert_eq!(heard(&[vol(Bus::Effects, f32::NAN), SHOT], 0.2), base);
        assert_eq!(heard(&[vol(Bus::Effects, 7.0), SHOT], 0.2), base, "clamped");
    }

    #[test]
    fn menu_clicks_are_short_and_end() {
        for sfx in [Sfx::UiMove, Sfx::UiSelect, Sfx::UiBack] {
            let mut m = Mixer::new(RATE);
            m.apply(Command::Play {
                sfx,
                gain: 1.0,
                pan: 0.0,
            });
            assert!(energy(&render(&mut m, 0.03)) > 0.0, "{sfx:?} sounds");
            render(&mut m, 0.2);
            assert_eq!(m.active_one_shots(), 0, "{sfx:?} ends");
        }
    }
}
