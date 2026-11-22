//! The pacing rule, without the game.
//!
//! Five groups of voice lines (unit clicks, order replies, building clicks, ready lines, work
//! done lines), each with an on/off switch, a scope and a gap. When a line plays, the group is
//! busy for the line's own length plus the gap. While it is busy, a new line of that group is
//! skipped: with scope "Same Unit Kind" only lines of the same unit type are skipped (a Footman
//! reply holds back other Footmen, not a Peasant), with "All Units" every line of the group is.
//! A skipped line does not extend the wait. Time is real time, so game speed does not change it.

use std::collections::HashMap;

/// The settings screen's category and heading.
pub const OPTIONS_CATEGORY: &str = "Sound";
pub const OPTIONS_HEADING: &str = "You Talk 2 Much";

/// The master switch.
pub const ENABLED_KEY: &str = "enabled";
/// Debug log (plugin manager card only).
pub const DEBUG_KEY: &str = "debug";

/// The gap choices, in milliseconds: 0 to 2 s in 0.25 s steps (the range You Talk 2 Much 0.1
/// testing settled on), then 3, 4 and 5 s.
pub const GAP_CHOICES_MS: [u32; 12] = [0, 250, 500, 750, 1000, 1250, 1500, 1750, 2000, 3000, 4000, 5000];
/// The choices' labels, in the same order.
pub const GAP_LABELS: [&str; 12] = [
    "0 s", "0.25 s", "0.5 s", "0.75 s", "1 s", "1.25 s", "1.5 s", "1.75 s", "2 s", "3 s", "4 s", "5 s",
];
/// 0.25 s.
pub const GAP_DEFAULT_INDEX: usize = 1;

/// Who a line holds back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Lines of the same unit type only (Quiet Unit Voices' rule).
    SameKind = 0,
    /// Every line of the group (You Talk 2 Much 0.1's rule).
    AllUnits = 1,
}

pub const SCOPE_LABELS: [&str; 2] = ["Same Unit Kind", "All Units"];

impl Scope {
    pub fn from_index(i: i64) -> Scope {
        if i == Scope::AllUnits as i64 { Scope::AllUnits } else { Scope::SameKind }
    }
}

/// One group of voice lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Units = 0,
    Orders = 1,
    Buildings = 2,
    Ready = 3,
    WorkDone = 4,
}

pub const GROUP_COUNT: usize = 5;
/// Also the order on the options screen.
pub const GROUPS: [Group; GROUP_COUNT] =
    [Group::Units, Group::Orders, Group::Buildings, Group::Ready, Group::WorkDone];

impl Group {
    /// On unless the player turns it off, except unit clicks: the game already pauses a repeat
    /// click on the same unit, so pacing clicks across units is opt-in.
    pub fn default_on(self) -> bool {
        !matches!(self, Group::Units)
    }

    fn name(self) -> &'static str {
        match self {
            Group::Units => "units",
            Group::Orders => "orders",
            Group::Buildings => "buildings",
            Group::Ready => "ready",
            Group::WorkDone => "workdone",
        }
    }

    pub fn on_key(self) -> &'static str {
        match self {
            Group::Units => "units_on",
            Group::Orders => "orders_on",
            Group::Buildings => "buildings_on",
            Group::Ready => "ready_on",
            Group::WorkDone => "workdone_on",
        }
    }

    pub fn scope_key(self) -> &'static str {
        match self {
            Group::Units => "units_scope",
            Group::Orders => "orders_scope",
            Group::Buildings => "buildings_scope",
            Group::Ready => "ready_scope",
            Group::WorkDone => "workdone_scope",
        }
    }

    /// The gap, stored as an index into `GAP_CHOICES_MS`. (0.1.x stored `<group>_gap_step`,
    /// which is not read any more.)
    pub fn gap_key(self) -> &'static str {
        match self {
            Group::Units => "units_gap",
            Group::Orders => "orders_gap",
            Group::Buildings => "buildings_gap",
            Group::Ready => "ready_gap",
            Group::WorkDone => "workdone_gap",
        }
    }

    /// The checkbox label (Title Case, at most 64 bytes).
    pub fn title(self) -> &'static str {
        match self {
            Group::Units => "Pace Unit Clicks ('What?')",
            Group::Orders => "Pace Order Replies",
            Group::Buildings => "Pace Building Clicks",
            Group::Ready => "Pace Ready Lines (Trained Units)",
            Group::WorkDone => "Pace Work Done Lines",
        }
    }

    /// The checkbox's hover text (at most 256 bytes).
    pub fn description(self) -> &'static str {
        match self {
            Group::Units => "A unit's line when clicked waits until the last one has finished, plus the gap. Clicking the same unit again is left to the game (its annoyed lines). Off by default.",
            Group::Orders => "A unit's reply to an order waits until the last reply has finished, plus the gap. A reply skipped in that time is not heard at all.",
            Group::Buildings => "A building's sound when clicked waits until the last one has finished, plus the gap.",
            Group::Ready => "A trained unit's ready line waits until the last one has finished, plus the gap.",
            Group::WorkDone => "A worker's work done line waits until the last one has finished, plus the gap.",
        }
    }

    /// For the debug log.
    pub fn log_name(self) -> &'static str {
        self.name()
    }
}

/// A gap index as stored, kept in range.
pub fn gap_ms(index: i64) -> u32 {
    let i = index.clamp(0, GAP_CHOICES_MS.len() as i64 - 1) as usize;
    GAP_CHOICES_MS[i]
}

/// One group's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub on: bool,
    pub scope: Scope,
    pub gap_ms: u32,
}

impl Setting {
    pub fn default_for(g: Group) -> Setting {
        Setting {
            on: g.default_on(),
            scope: Scope::SameKind,
            gap_ms: GAP_CHOICES_MS[GAP_DEFAULT_INDEX],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub groups: [Setting; GROUP_COUNT],
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: true,
            groups: GROUPS.map(Setting::default_for),
        }
    }
}

/// The game's emitters, as the hooks see them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emitter {
    /// `SoundAck`: an order's reply.
    Ack,
    /// `SoundUnitD`: a click on a unit or a building.
    Select,
    /// `SoundTrainedReady`: a trained unit's ready line.
    TrainedReady,
    /// `SoundUnitReady`: a worker's work done line.
    UnitReady,
}

/// Which group a line of `emitter` belongs to; `building` tells a building click from a unit's.
pub fn group_for(emitter: Emitter, building: bool) -> Group {
    match emitter {
        Emitter::Ack => Group::Orders,
        Emitter::Select if building => Group::Buildings,
        Emitter::Select => Group::Units,
        Emitter::TrainedReady => Group::Ready,
        Emitter::UnitReady => Group::WorkDone,
    }
}

/// The key a wait is kept under: the unit type with scope "Same Unit Kind", one key for the
/// whole group with "All Units".
const ALL: u16 = 0x100;

fn slot(scope: Scope, unit_type: u8) -> u16 {
    match scope {
        Scope::SameKind => u16::from(unit_type),
        Scope::AllUnits => ALL,
    }
}

/// What the play hook should do with a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Not paced (plugin or group off): play it and start no wait.
    Pass,
    /// Play it and start the wait.
    Play,
    /// Skip it: `left_ms` of the wait remain.
    Skip { left_ms: u64 },
}

/// The settings and the running waits (milliseconds on any monotonic clock).
#[derive(Clone, Debug, Default)]
pub struct Pacer {
    pub settings: Settings,
    busy_until: HashMap<(Group, u16), u64>,
}

impl Pacer {
    pub fn decide(&self, group: Group, unit_type: u8, now_ms: u64) -> Decision {
        let s = self.settings.groups[group as usize];
        if !self.settings.enabled || !s.on {
            return Decision::Pass;
        }
        match self.busy_until.get(&(group, slot(s.scope, unit_type))) {
            Some(&until) if now_ms < until => Decision::Skip { left_ms: until - now_ms },
            _ => Decision::Play,
        }
    }

    /// A line was played: its slot is busy for the line's length plus the gap.
    pub fn played(&mut self, group: Group, unit_type: u8, duration_ms: u32, now_ms: u64) {
        let s = self.settings.groups[group as usize];
        if !self.settings.enabled || !s.on {
            return;
        }
        let until = now_ms + u64::from(duration_ms) + u64::from(s.gap_ms);
        self.busy_until.insert((group, slot(s.scope, unit_type)), until);
    }

    /// Forget every running wait (a new match, settings changed).
    pub fn reset(&mut self) {
        self.busy_until.clear();
    }
}

/// Milliseconds for `len` bytes at `bytes_per_sec`, at most 30 s; 0 when either is missing.
pub fn duration_from(len: u32, bytes_per_sec: u32) -> u32 {
    if len == 0 || bytes_per_sec == 0 {
        return 0;
    }
    (u64::from(len) * 1000 / u64::from(bytes_per_sec)).min(30_000) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOOTMAN: u8 = 0;
    const PEASANT: u8 = 2;

    #[test]
    fn a_line_holds_back_its_own_unit_kind_for_its_length_plus_the_gap() {
        let mut p = Pacer::default();
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 0), Decision::Play);
        p.played(Group::Orders, FOOTMAN, 900, 0);
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 100), Decision::Skip { left_ms: 1050 });
        assert!(matches!(p.decide(Group::Orders, FOOTMAN, 1149), Decision::Skip { .. }));
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 1150), Decision::Play);
    }

    #[test]
    fn same_unit_kind_lets_another_kind_answer() {
        let mut p = Pacer::default();
        p.played(Group::Orders, FOOTMAN, 900, 0);
        assert_eq!(p.decide(Group::Orders, PEASANT, 100), Decision::Play);
    }

    #[test]
    fn all_units_holds_back_every_kind_of_the_group() {
        let mut p = Pacer::default();
        p.settings.groups[Group::Orders as usize].scope = Scope::AllUnits;
        p.played(Group::Orders, FOOTMAN, 900, 0);
        assert!(matches!(p.decide(Group::Orders, PEASANT, 100), Decision::Skip { .. }));
        assert_eq!(p.decide(Group::Orders, PEASANT, 1150), Decision::Play);
    }

    #[test]
    fn groups_are_independent() {
        let mut p = Pacer::default();
        p.played(Group::Orders, FOOTMAN, 900, 0);
        for g in [Group::Buildings, Group::Ready, Group::WorkDone] {
            assert_eq!(p.decide(g, FOOTMAN, 10), Decision::Play);
        }
    }

    #[test]
    fn a_skipped_line_does_not_extend_the_wait() {
        let mut p = Pacer::default();
        p.played(Group::Orders, FOOTMAN, 900, 0);
        // The hook only calls `played` for lines it let through, so asking again changes nothing.
        let _ = p.decide(Group::Orders, FOOTMAN, 1000);
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 1150), Decision::Play);
    }

    #[test]
    fn unit_clicks_are_off_by_default_and_paced_when_on() {
        let mut p = Pacer::default();
        p.played(Group::Units, FOOTMAN, 700, 0);
        assert_eq!(p.decide(Group::Units, FOOTMAN, 10), Decision::Pass);
        p.settings.groups[Group::Units as usize].on = true;
        p.played(Group::Units, FOOTMAN, 700, 0);
        assert!(matches!(p.decide(Group::Units, FOOTMAN, 949), Decision::Skip { .. }));
        assert_eq!(p.decide(Group::Units, FOOTMAN, 950), Decision::Play);
    }

    #[test]
    fn the_master_switch_turns_everything_off() {
        let mut p = Pacer::default();
        p.played(Group::Orders, FOOTMAN, 900, 0);
        p.settings.enabled = false;
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 10), Decision::Pass);
        p.played(Group::Ready, FOOTMAN, 900, 0);
        p.settings.enabled = true;
        assert_eq!(p.decide(Group::Ready, FOOTMAN, 10), Decision::Play);
    }

    #[test]
    fn reset_frees_every_wait() {
        let mut p = Pacer::default();
        p.played(Group::Orders, FOOTMAN, 900, 0);
        p.reset();
        assert_eq!(p.decide(Group::Orders, FOOTMAN, 1), Decision::Play);
    }

    #[test]
    fn defaults_match_the_plan() {
        let s = Settings::default();
        assert!(s.enabled);
        for g in GROUPS {
            let gs = s.groups[g as usize];
            assert_eq!(gs.on, g != Group::Units);
            assert_eq!(gs.scope, Scope::SameKind);
            assert_eq!(gs.gap_ms, 250);
        }
    }

    #[test]
    fn gap_choices_are_quarter_seconds_to_two_then_three_four_five() {
        assert_eq!(GAP_CHOICES_MS.len(), GAP_LABELS.len());
        assert!(GAP_CHOICES_MS.len() <= 16); // the settings screen's limit for a choice
        assert_eq!(gap_ms(-1), 0);
        assert_eq!(gap_ms(1), 250);
        assert_eq!(gap_ms(8), 2000);
        assert_eq!(gap_ms(9), 3000);
        assert_eq!(gap_ms(10), 4000);
        assert_eq!(gap_ms(11), 5000);
        assert_eq!(gap_ms(99), 5000);
        for (ms, label) in GAP_CHOICES_MS.iter().zip(GAP_LABELS) {
            let secs: f64 = label.trim_end_matches(" s").parse().unwrap();
            assert_eq!((secs * 1000.0) as u32, *ms);
        }
    }

    #[test]
    fn emitters_map_to_groups() {
        assert_eq!(group_for(Emitter::Ack, false), Group::Orders);
        assert_eq!(group_for(Emitter::Select, false), Group::Units);
        assert_eq!(group_for(Emitter::Select, true), Group::Buildings);
        assert_eq!(group_for(Emitter::TrainedReady, false), Group::Ready);
        assert_eq!(group_for(Emitter::UnitReady, false), Group::WorkDone);
    }

    #[test]
    fn scope_from_a_stored_index() {
        assert_eq!(Scope::from_index(0), Scope::SameKind);
        assert_eq!(Scope::from_index(1), Scope::AllUnits);
        assert_eq!(Scope::from_index(7), Scope::SameKind);
    }

    #[test]
    fn duration_is_bytes_over_rate_and_capped() {
        assert_eq!(duration_from(44_100, 44_100), 1000);
        assert_eq!(duration_from(22_050, 44_100), 500);
        assert_eq!(duration_from(0, 44_100), 0);
        assert_eq!(duration_from(44_100, 0), 0);
        assert_eq!(duration_from(u32::MAX, 1), 30_000);
    }

    #[test]
    fn text_fits_the_host_limits() {
        let keys = GROUPS.iter().flat_map(|g| [g.on_key(), g.scope_key(), g.gap_key()]);
        for k in keys.chain([ENABLED_KEY, DEBUG_KEY]) {
            assert!(k.len() <= 64 && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
        for g in GROUPS {
            assert!(g.title().len() <= 64 && g.title().is_ascii());
            assert!(g.description().len() <= 256 && g.description().is_ascii());
        }
        for l in GAP_LABELS.iter().chain(SCOPE_LABELS.iter()) {
            assert!(!l.is_empty() && l.len() <= 64);
        }
    }
}
