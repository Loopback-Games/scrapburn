//! Turns race state and events into mixer commands.

use glam::Vec3;
use rivet_audio::{Audio, Bus, Command, EngineVoice, Sfx, Theme};

use crate::combat::{CombatEvent, ItemKind, NAIL_INTERVAL_MS, NAILS_PER_BURST};
use crate::kart::{KARTS, VehicleType};
use crate::menu::{MenuInput, Screen};
use crate::prefs;
use crate::race::{Phase, Race, RaceEvent};
use crate::track::TrackId;

/// Engines fade out beyond this distance (m).
const HEARING: f32 = 140.0;

/// Gain and stereo pan of a sound at `pos` for a listener at `ear` facing with `right`.
pub fn spatial(ear: Vec3, right: Vec3, pos: Vec3, range: f32) -> (f32, f32) {
    let rel = pos - ear;
    let d = rel.length();
    let gain = (1.0 - d / range).clamp(0.0, 1.0).powi(2);
    let pan = if d > 1e-3 {
        (rel / d).dot(right).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (gain, pan * 0.85)
}

pub use rivet_audio::engine_rpm;

/// Where the player hears from: the camera position and its right vector.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    pub ear: Vec3,
    pub right: Vec3,
}

/// What the soundtrack does this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicCue {
    /// Silent: the countdown (the circuit's song starts on GO), or music switched off.
    Off,
    /// The menu theme.
    Menu,
    /// Racing: full level.
    Race,
    /// Behind the pause menu: quieter and muffled.
    Paused,
    /// The results screen: a little quieter.
    Results,
}

impl MusicCue {
    /// (gain, muffle) for the mixer.
    fn levels(self) -> (f32, f32) {
        match self {
            MusicCue::Off => (0.0, 0.0),
            MusicCue::Menu => (0.85, 0.0),
            MusicCue::Race => (1.0, 0.0),
            MusicCue::Paused => (0.55, 1.0),
            MusicCue::Results => (0.75, 0.0),
        }
    }
}

/// The mixer gain for a saved volume percent: squared, so the slider feels even to the ear.
/// 0 is silent and 100 is unity.
pub fn volume_gain(percent: u8) -> f32 {
    let v = f32::from(percent.min(100)) / 100.0;
    v * v
}

/// Sends every bus level from the saved settings (at startup, and after an edit).
pub fn send_volumes(audio: &Audio, a: &prefs::Audio) {
    for (bus, percent) in [
        (Bus::Master, a.master),
        (Bus::Music, a.music),
        (Bus::Effects, a.effects),
        (Bus::Engines, a.engines),
        (Bus::Ui, a.menus),
    ] {
        audio.send(Command::Volume {
            bus,
            gain: volume_gain(percent),
        });
    }
}

/// The song and cue to send. While a song is being previewed (the Settings Audio tab) it
/// plays at the menu level; otherwise the circuit's song or the menu theme per `cue`.
/// Music switched off stays silent either way.
pub fn music_choice(cue: MusicCue, track: TrackId, preview: Option<Theme>) -> (Theme, MusicCue) {
    match (cue, preview) {
        (MusicCue::Off, _) => (theme_for(track), MusicCue::Off),
        (_, Some(theme)) => (theme, MusicCue::Menu),
        (MusicCue::Menu, None) => (Theme::Menu, MusicCue::Menu),
        (cue, None) => (theme_for(track), cue),
    }
}

/// The menu sound for one frame of input, from where the menu was before and after
/// handling it: a back sound when going back, a select sound on activate, a move sound when
/// the selection or page changed. `None` when nothing happened.
pub fn ui_sound(input: &MenuInput, before: (Screen, usize), after: (Screen, usize)) -> Option<Sfx> {
    let moved = before != after;
    if input.back && moved {
        Some(Sfx::UiBack)
    } else if input.select {
        Some(Sfx::UiSelect)
    } else if moved {
        Some(Sfx::UiMove)
    } else {
        None
    }
}

/// Each circuit's own piece.
pub fn theme_for(track: TrackId) -> Theme {
    match track {
        TrackId::Dustbowl => Theme::Dust,
        TrackId::Grindstone => Theme::Castle,
        TrackId::Skyway => Theme::Sky,
        TrackId::Orchard => Theme::Glass,
        TrackId::Helios => Theme::Solar,
    }
}

/// Whether racer `focus` is on the last lap of a race of more than one lap (the soundtrack
/// adds layers).
pub fn final_lap(race: &Race, focus: usize) -> bool {
    race.laps_to_win > 1
        && race
            .racers
            .get(focus)
            .is_some_and(|r| r.finish.is_none() && !r.out && r.laps.laps() + 1 >= race.laps_to_win)
}

/// Remembers continuous sounds and countdown transitions between frames.
#[derive(Default)]
pub struct SoundDirector {
    boosting: Vec<bool>,
    countdown_step: i32,
    silent: bool,
    /// Last speed estimates load for racers whose pedal input is remote.
    speeds: Vec<f32>,
    voices: Vec<Option<EngineVoice>>,
    last_time: f64,
}

impl SoundDirector {
    /// The soundtrack: call once per rendered frame, in menus too. `track` picks the race
    /// song.
    pub fn music(
        &self,
        audio: &Audio,
        race: &Race,
        focus: usize,
        track: TrackId,
        cue: MusicCue,
        preview: Option<Theme>,
    ) {
        let (theme, cue) = music_choice(cue, track, preview);
        let (gain, muffle) = cue.levels();
        audio.send(Command::Music {
            theme,
            gain,
            muffle,
            intensity: if final_lap(race, focus) { 1.0 } else { 0.0 },
        });
    }

    /// Call once per rendered frame. `active` is false in menus and pause (loops stop).
    pub fn update(
        &mut self,
        audio: &Audio,
        race: &Race,
        events: &[RaceEvent],
        listener: Listener,
        focus: usize,
        active: bool,
    ) {
        let Listener { ear, right } = listener;
        if !active {
            if !self.silent {
                audio.send(Command::StopLoops);
                self.silent = true;
            }
            return;
        }
        if self.voices.len() > race.racers.len() && !self.silent {
            audio.send(Command::StopLoops);
        }
        self.silent = false;
        self.boosting.resize(race.racers.len(), false);
        self.speeds.resize(race.racers.len(), 0.0);
        self.voices.resize(race.racers.len(), None);
        let dt = (race.time - self.last_time).clamp(0.0, 0.1) as f32;
        self.last_time = race.time;

        for (i, r) in race.racers.iter().enumerate() {
            let (gain, pan) = if r.out {
                (0., 0.)
            } else {
                spatial(ear, right, r.state.position, HEARING)
            };
            let max = r.params.max_speed + r.params.boost_tiers[2].speed;
            let speed = r.state.speed().abs();
            let rpm = engine_rpm(speed / max);
            let voice = match KARTS[r.design].kind {
                VehicleType::Car => EngineVoice::Sport,
                VehicleType::Truck => EngineVoice::Diesel,
                VehicleType::Atv => EngineVoice::Quad,
                VehicleType::DirtBike => EngineVoice::Motocross,
            };
            if self.voices[i] != Some(voice) {
                audio.send(Command::Voice { id: i as u8, voice });
                self.voices[i] = Some(voice);
            }
            // Engine load: accelerating or boosting means on the throttle.
            let accel = if dt > 0.0 {
                (speed - self.speeds[i]) / dt
            } else {
                0.0
            };
            self.speeds[i] = speed;
            let want = if r.state.boost_timer > 0.0 {
                1.0
            } else {
                r.throttle
                    .unwrap_or_else(|| (accel / 8.0 + speed / max * 0.35).clamp(0.0, 1.0))
            };
            let me = if i == focus { 1.0 } else { 0.7 };
            audio.send(Command::Engine {
                id: i as u8,
                rpm,
                load: want,
                gain: gain * me,
                pan,
            });
            let skid = if r.state.grounded && (r.state.drift.is_some() || r.state.spin > 0.) {
                let lateral_speed = r.state.velocity.dot(r.state.rotation * Vec3::X).abs();
                (lateral_speed / 12.).min(1.) * 0.65
            } else {
                0.0
            };
            audio.send(Command::Skid {
                id: i as u8,
                gain: skid * gain,
                pan,
            });
            let boosting = r.state.boost_timer > 0.0;
            if boosting && !self.boosting[i] && gain > 0.05 {
                audio.send(Command::Play {
                    sfx: Sfx::Whoosh,
                    gain: gain * 0.8,
                    pan,
                });
            }
            self.boosting[i] = boosting;
        }

        // Countdown: 3, 2, 1 beeps then GO.
        let step = match race.phase {
            Phase::Countdown(left) => left.ceil() as i32,
            Phase::Racing => 0,
        };
        if step != self.countdown_step {
            if step > 0 {
                audio.send(Command::Play {
                    sfx: Sfx::Beep,
                    gain: 0.9,
                    pan: 0.0,
                });
            } else if self.countdown_step > 0 {
                audio.send(Command::Play {
                    sfx: Sfx::BeepGo,
                    gain: 1.0,
                    pan: 0.0,
                });
            }
            self.countdown_step = step;
        }

        let (gain, pan) = race
            .combat
            .orbs
            .iter()
            .map(|orb| spatial(ear, right, orb.pos, 120.0))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((0., 0.));
        audio.send(Command::OrbHum { gain, pan });

        for e in events {
            if matches!(*e, RaceEvent::Finish { racer, .. } if racer == focus) {
                audio.send(Command::Play {
                    sfx: Sfx::Finish,
                    gain: 1.,
                    pan: 0.,
                });
                continue;
            }
            if let RaceEvent::Eliminated { racer, .. } = *e {
                let (gain, pan) = spatial(ear, right, race.racers[racer].state.position, 400.0);
                audio.send(Command::Play {
                    sfx: Sfx::Explosion,
                    gain: gain.sqrt().max(0.4),
                    pan,
                });
                continue;
            }
            let RaceEvent::Combat(c) = e else { continue };
            let at = |i: usize| race.racers[i].state.position;
            let (sfx, pos, loud) = match *c {
                CombatEvent::Pickup { racer, .. } => (
                    Sfx::Pickup,
                    at(racer),
                    if racer == focus { 1.0 } else { 0.3 },
                ),
                CombatEvent::Fire {
                    racer,
                    item: ItemKind::Harpoon,
                } => (Sfx::Harpoon, at(racer), 1.0),
                CombatEvent::Fire {
                    racer,
                    item: ItemKind::Shockwave,
                } => (Sfx::Shockwave, at(racer), 1.0),
                CombatEvent::Fire {
                    racer,
                    item: ItemKind::Scattershot,
                } => (Sfx::Scattershot, at(racer), 1.0),
                CombatEvent::Fire {
                    racer,
                    item: ItemKind::Nailer,
                } => (
                    Sfx::NailBurst {
                        rounds: NAILS_PER_BURST,
                        interval_ms: NAIL_INTERVAL_MS,
                    },
                    at(racer),
                    0.5,
                ),
                CombatEvent::Fire {
                    racer,
                    item: ItemKind::HolyGrenade,
                } => (Sfx::HolyChimes, at(racer), 1.),
                CombatEvent::Fire { .. } => continue,
                CombatEvent::Hit { victim, .. } => (Sfx::Hit, at(victim), 1.0),
                CombatEvent::Zap { victim } => (Sfx::Zap, at(victim), 1.0),
                CombatEvent::HolyBlast { pos } | CombatEvent::Explode { pos, .. } => {
                    (Sfx::Explosion, pos, 1.0)
                }
                CombatEvent::Slingshot { racer } => (Sfx::Whoosh, at(racer), 1.0),
            };
            let (gain, pan) = spatial(ear, right, pos, 220.0);
            if gain * loud > 0.01 {
                audio.send(Command::Play {
                    sfx,
                    gain: (gain * loud).sqrt(),
                    pan,
                });
            }
        }
    }
}

#[cfg(test)]
mod gear_tests {
    use super::engine_rpm;

    #[test]
    fn revs_climb_through_the_gears_and_drop_at_each_shift() {
        assert!(engine_rpm(0.0) < 0.2, "idle");
        assert!(engine_rpm(0.15) > engine_rpm(0.05), "climbs in first");
        assert!(
            engine_rpm(0.161) < engine_rpm(0.159) - 0.3,
            "shift to second drops the revs"
        );
        assert!(engine_rpm(0.75) > engine_rpm(0.6));
        assert!(
            engine_rpm(1.15) > engine_rpm(0.95),
            "boost pulls in top gear"
        );
        assert!(engine_rpm(2.0) < 1.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_curve_is_silent_at_zero_unity_at_full_and_perceptual() {
        assert_eq!(volume_gain(0), 0.0);
        assert_eq!(volume_gain(100), 1.0);
        assert_eq!(volume_gain(50), 0.25);
        assert_eq!(volume_gain(200), 1.0, "clamped");
        assert!((0..100u8).all(|v| volume_gain(v) < volume_gain(v + 1)));
    }

    #[test]
    fn a_previewed_song_replaces_the_cue_at_menu_level() {
        let t = TrackId::Dustbowl;
        assert_eq!(
            music_choice(MusicCue::Menu, t, None),
            (Theme::Menu, MusicCue::Menu)
        );
        assert_eq!(
            music_choice(MusicCue::Paused, t, None),
            (Theme::Dust, MusicCue::Paused)
        );
        assert_eq!(
            music_choice(MusicCue::Menu, t, Some(Theme::Solar)),
            (Theme::Solar, MusicCue::Menu)
        );
        assert_eq!(
            music_choice(MusicCue::Paused, t, Some(Theme::Sky)),
            (Theme::Sky, MusicCue::Menu)
        );
        assert_eq!(
            music_choice(MusicCue::Off, t, Some(Theme::Sky)).1,
            MusicCue::Off,
            "music off stays off"
        );
    }

    #[test]
    fn menu_sounds_follow_what_changed() {
        use crate::menu::Tab;
        let a = (Screen::Title, 0);
        let b = (Screen::Title, 1);
        let c = (Screen::Settings(Tab::Audio), 0);
        let press = |f: fn(&mut MenuInput)| {
            let mut i = MenuInput::default();
            f(&mut i);
            i
        };
        let down = press(|i| i.down = true);
        let select = press(|i| i.select = true);
        let back = press(|i| i.back = true);
        assert_eq!(ui_sound(&down, a, b), Some(Sfx::UiMove));
        assert_eq!(ui_sound(&down, a, a), None, "a single row cannot move");
        assert_eq!(ui_sound(&select, a, c), Some(Sfx::UiSelect));
        assert_eq!(ui_sound(&select, a, a), Some(Sfx::UiSelect));
        assert_eq!(ui_sound(&back, c, a), Some(Sfx::UiBack));
        assert_eq!(ui_sound(&back, a, a), None, "nothing to go back to");
        assert_eq!(ui_sound(&MenuInput::default(), a, a), None);
    }

    #[test]
    fn spatial_falls_off_and_pans() {
        let (near, _) = spatial(Vec3::ZERO, Vec3::X, Vec3::new(0.0, 0.0, 5.0), 100.0);
        let (far, _) = spatial(Vec3::ZERO, Vec3::X, Vec3::new(0.0, 0.0, 90.0), 100.0);
        assert!(near > far * 10.0);
        assert_eq!(
            spatial(Vec3::ZERO, Vec3::X, Vec3::new(0.0, 0.0, 200.0), 100.0).0,
            0.0
        );
        let (_, right) = spatial(Vec3::ZERO, Vec3::X, Vec3::new(10.0, 0.0, 0.0), 100.0);
        let (_, left) = spatial(Vec3::ZERO, Vec3::X, Vec3::new(-10.0, 0.0, 0.0), 100.0);
        assert!(right > 0.5 && left < -0.5);
    }

    #[test]
    fn final_lap_is_the_last_of_several() {
        let t = crate::track::build_graybox_loop();
        let mut race = Race::new(&t, 2, true, 3);
        let p = race.player.expect("a player race");
        assert!(!final_lap(&race, p), "lap one");
        race.racers[p].laps.set_net_state(1, 2, 0.0);
        assert!(final_lap(&race, p), "two laps done of three");
        race.racers[p].finish = Some((1, 90.0));
        assert!(!final_lap(&race, p), "finished");
        let sprint = Race::new(&t, 2, true, 1);
        assert!(
            !final_lap(&sprint, p),
            "a one-lap race has no final-lap layer"
        );
        assert!(!final_lap(&race, 99), "no such racer");
    }

    #[test]
    fn every_circuit_has_its_own_theme() {
        let themes: Vec<_> = crate::track::TRACKS
            .iter()
            .map(|t| theme_for(t.id))
            .collect();
        for (i, a) in themes.iter().enumerate() {
            assert_ne!(*a, Theme::Menu);
            assert!(themes[i + 1..].iter().all(|b| b != a), "{themes:?}");
        }
    }
}
