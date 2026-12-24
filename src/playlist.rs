//! When the wallpaper changes, and to which one.

use crate::random::Random;
use crate::settings::{Change, Clock, Daylight, DaylightSource, Order, Playlist, Within};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::w;

/// Where a playlist is. This is kept for the next time that the program starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Position {
    /// The entry in the settings that shows the playlist. This is empty for the one of all displays.
    pub entry: String,
    pub playlist: String,
    /// The wallpaper that is shown.
    pub wallpaper: String,
    /// Since when, in seconds after the start of 1970.
    pub since: u64,
    /// Which part of the day or the week it is for.
    pub slot: usize,
    /// Everything that was shown already in this round, for the random order.
    pub seen: Vec<String>,
}

/// Why it may be time for another wallpaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The program has just started, or the playlist has just been chosen.
    Start,
    /// Time has passed.
    Time,
    /// The user wants the next one.
    Wish,
    /// A video is over.
    End,
}

/// What matters about this moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    /// The seconds since the start of 1970.
    pub seconds: u64,
    pub clock: Clock,
    /// 0 is Monday.
    pub weekday: usize,
    pub is_day: bool,
}

impl Now {
    pub fn read(daylight: &Daylight) -> Self {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let time = unsafe { GetLocalTime() };
        let clock = Clock(time.wHour * 60 + time.wMinute);
        let is_day = match daylight.by {
            DaylightSource::Times => is_between(clock, daylight.sunrise, daylight.sunset),
            DaylightSource::Theme => has_light_theme(),
            // The upper edge of the sun can be seen a bit earlier than its center.
            DaylightSource::Place => sun(seconds, daylight.latitude, daylight.longitude) > -0.833,
        };
        Self { seconds, clock, weekday: (usize::from(time.wDayOfWeek) + 6) % 7, is_day }
    }
}

/// Whether a time lies in a part of the day, which may go on after midnight.
fn is_between(time: Clock, start: Clock, end: Clock) -> bool {
    if start <= end { (start..end).contains(&time) } else { time >= start || time < end }
}

/// Whether the programs of Windows are light.
fn has_light_theme() -> bool {
    let (mut light, mut size) = (1_u32, 4);
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let data = Some((&raw mut light).cast());
    let kind = RRF_RT_REG_DWORD;
    let read =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key, w!("AppsUseLightTheme"), kind, None, data, Some(&mut size)) };
    read != ERROR_SUCCESS || light != 0
}

/// How high the sun is above the horizon, in degrees. This is right to about a tenth of a degree.
fn sun(seconds: u64, latitude: f64, longitude: f64) -> f64 {
    // The days since the noon of the first of January 2000.
    let days = (seconds as f64 - 946_728_000.0) / 86_400.0;
    let anomaly = (357.529 + 0.985_600_28 * days).to_radians();
    let mean = 280.459 + 0.985_647_36 * days;
    let along = (mean + 1.915 * anomaly.sin() + 0.02 * (2.0 * anomaly).sin()).to_radians();
    let tilt = 23.439_f64.to_radians();
    let ascension = (tilt.cos() * along.sin()).atan2(along.cos());
    let declination = (tilt.sin() * along.sin()).asin();
    let turn = (280.460_618 + 360.985_647_37 * days + longitude).to_radians();
    let (angle, latitude) = (turn - ascension, latitude.to_radians());
    (latitude.sin() * declination.sin() + latitude.cos() * declination.cos() * angle.cos()).asin().to_degrees()
}

impl Playlist {
    /// The wallpapers for this moment.
    fn group(&self, slot: usize) -> &[String] {
        let is_night = self.change == Change::Daylight && slot == 1;
        if is_night && !self.night.is_empty() || self.items.is_empty() { &self.night } else { &self.items }
    }

    /// Which part of the day or the week it is, for playlists that go by that.
    fn slot(&self, now: &Now) -> usize {
        match self.change {
            // Before the first time of the day it is still the last one of the day before.
            Change::Clock => {
                let times = self.times.iter().zip(&self.items).enumerate();
                let latest = |limit| {
                    let started = times.clone().filter(|(_, (time, _))| **time <= limit);
                    started.max_by_key(|(_, (time, _))| **time).map(|(index, _)| index)
                };
                latest(now.clock).or_else(|| latest(Clock(u16::MAX))).unwrap_or_default()
            }
            Change::Weekday => now.weekday,
            Change::Daylight => usize::from(!now.is_day),
            Change::Timer | Change::Logon | Change::Never => 0,
        }
    }

    /// Whether the time says exactly which wallpaper it is.
    fn has_schedule(&self) -> bool {
        matches!(self.change, Change::Clock | Change::Weekday)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.night.is_empty()
    }

    /// Whether the wallpaper changes after some time.
    fn has_timer(&self) -> bool {
        self.change == Change::Timer || self.change == Change::Daylight && self.within == Within::Timer
    }

    /// Goes on to the next wallpaper if it is time to, and says whether it did.
    pub fn go_on(&self, position: &mut Position, cause: Cause, now: &Now, random: &mut Random) -> bool {
        let slot = self.slot(now);
        let group = self.group(slot);
        let Some(first) = group.first() else { return false };
        let is_known = group.contains(&position.wallpaper);
        let is_over = self.has_timer() && now.seconds >= position.since + 60 * u64::from(self.minutes);
        // Somebody may have set the clock of the computer back.
        let is_over = is_over || position.since > now.seconds + 60;
        let next = match cause {
            _ if self.has_schedule() && (position.slot != slot || !is_known) => group[slot % group.len()].clone(),
            Cause::Start if self.has_schedule() => return false,
            Cause::Start if self.from_first || self.intro => first.clone(),
            Cause::Start => {
                let at_logon = self.change == Change::Logon || self.within == Within::Logon;
                if is_known && !(at_logon || is_over) {
                    return false;
                }
                self.after(position, group, random)
            }
            Cause::Time if is_known && !is_over => return false,
            Cause::End if !self.after_video => return false,
            Cause::Time | Cause::Wish | Cause::End => self.after(position, group, random),
        };
        if !position.seen.contains(&next) {
            position.seen.push(next.clone());
        }
        position.since = now.seconds;
        position.slot = slot;
        let is_other = position.wallpaper != next;
        position.wallpaper = next;
        is_other
    }

    /// The wallpaper that follows the one that is shown.
    fn after(&self, position: &mut Position, group: &[String], random: &mut Random) -> String {
        // The first one may only be there for the start.
        let group = if self.intro && group.len() > 1 { &group[1..] } else { group };
        let at = group.iter().position(|item| *item == position.wallpaper);
        if self.order == Order::Sorted {
            return group[at.map_or(0, |at| (at + 1) % group.len())].clone();
        }
        let others = |seen: &[String]| {
            let left = group.iter().filter(|item| **item != position.wallpaper && !seen.contains(item));
            left.cloned().collect::<Vec<_>>()
        };
        let mut left = others(&position.seen);
        if left.is_empty() {
            position.seen.clear();
            left = others(&[]);
        }
        left.get(random.below(left.len())).unwrap_or(&group[0]).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;

    fn list(names: &str) -> Playlist {
        let items = names.split(' ').map(str::to_owned).collect();
        Playlist { items, order: Order::Sorted, ..Playlist::default() }
    }

    fn at(hours: u64) -> Now {
        Now { seconds: hours * HOUR, clock: Clock((hours % 24 * 60) as u16), weekday: 0, is_day: true }
    }

    fn go_on(list: &Playlist, position: &mut Position, cause: Cause, now: &Now) -> Option<String> {
        list.go_on(position, cause, now, &mut Random::new(3)).then(|| position.wallpaper.clone())
    }

    #[test]
    fn changes_on_a_timer() {
        let list = list("a b c");
        let mut position = Position::default();
        let mut step = |cause, hours| go_on(&list, &mut position, cause, &at(hours)).unwrap_or_default();
        assert_eq!([step(Cause::Start, 1), step(Cause::Time, 1), step(Cause::Time, 2)], ["a", "", "b"]);
        // A wish starts the timer again, and what is still new stays after a new start.
        assert_eq!([step(Cause::Wish, 2), step(Cause::Start, 2), step(Cause::Start, 3)], ["c", "", "a"]);
        assert_eq!(step(Cause::End, 3), "");
        // The clock was wrong.
        assert_eq!(step(Cause::Time, 1), "b");
    }

    #[test]
    fn shows_everything_before_it_repeats() {
        let list = Playlist { order: Order::Random, ..list("a b c d") };
        let (mut position, mut random) = (Position::default(), Random::new(9));
        list.go_on(&mut position, Cause::Start, &at(0), &mut random);
        for _ in 0..20 {
            let mut round = vec![position.wallpaper.clone()];
            position.seen = round.clone();
            for _ in 0..3 {
                assert!(list.go_on(&mut position, Cause::Wish, &at(0), &mut random));
                round.push(position.wallpaper.clone());
            }
            round.sort();
            assert_eq!(round, ["a", "b", "c", "d"]);
        }
        let lonely = Playlist { order: Order::Random, ..self::list("a") };
        assert!(!lonely.go_on(&mut Position { wallpaper: "a".into(), ..position }, Cause::Wish, &at(0), &mut random));
        assert!(!Playlist::default().go_on(&mut Position::default(), Cause::Wish, &at(0), &mut random));
    }

    #[test]
    fn changes_when_the_program_starts() {
        let mut list = Playlist { change: Change::Logon, ..list("a b c") };
        let mut position = Position { wallpaper: "b".to_owned(), ..Position::default() };
        assert_eq!(go_on(&list, &mut position, Cause::Time, &at(50)), None);
        assert_eq!(go_on(&list, &mut position, Cause::Start, &at(50)).as_deref(), Some("c"));
        list.from_first = true;
        assert_eq!(go_on(&list, &mut position, Cause::Start, &at(51)).as_deref(), Some("a"));
        // The first one never comes back.
        list.intro = true;
        let mut seen = |cause| go_on(&list, &mut position, cause, &at(52)).unwrap_or_default();
        assert_eq!([seen(Cause::Wish), seen(Cause::Wish), seen(Cause::Wish)], ["b", "c", "b"]);
        list = Playlist { change: Change::Never, after_video: true, ..self::list("a b c") };
        assert_eq!(go_on(&list, &mut position, Cause::Start, &at(60)), None);
        assert_eq!(go_on(&list, &mut position, Cause::End, &at(60)).as_deref(), Some("c"));
    }

    #[test]
    fn goes_by_the_clock_and_the_day() {
        let times = vec![Clock(8 * 60), Clock(20 * 60)];
        let by_clock = Playlist { change: Change::Clock, times, ..list("day night") };
        let mut position = Position::default();
        let mut step = |cause, hours| go_on(&by_clock, &mut position, cause, &at(hours)).unwrap_or_default();
        assert_eq!([step(Cause::Start, 7), step(Cause::Time, 8), step(Cause::Time, 19)], ["night", "day", ""]);
        // A wish counts until the next time.
        assert_eq!([step(Cause::Wish, 19), step(Cause::Time, 19), step(Cause::Time, 20)], ["night", "", ""]);
        assert_eq!(step(Cause::Time, 32), "day");

        let by_day = Playlist { change: Change::Weekday, ..list("mon tue wed") };
        let on = |weekday| Now { weekday, ..at(1) };
        assert_eq!(go_on(&by_day, &mut position, Cause::Time, &on(1)).as_deref(), Some("tue"));
        assert_eq!(go_on(&by_day, &mut position, Cause::Start, &on(1)), None);
        assert_eq!(go_on(&by_day, &mut position, Cause::Time, &on(3)).as_deref(), Some("mon"));
    }

    #[test]
    fn has_groups_for_day_and_night() {
        let night = vec!["owl".to_owned(), "moon".to_owned()];
        let mut list = Playlist { change: Change::Daylight, night, ..list("sun sea") };
        let mut position = Position::default();
        let when = |is_day, hours| Now { is_day, ..at(hours) };
        let mut step = |list: &Playlist, cause, is_day, hours| {
            go_on(list, &mut position, cause, &when(is_day, hours)).unwrap_or_default()
        };
        assert_eq!([step(&list, Cause::Start, true, 1), step(&list, Cause::Time, true, 9)], ["sun", ""]);
        assert_eq!([step(&list, Cause::Time, false, 9), step(&list, Cause::Time, false, 20)], ["owl", ""]);
        list.within = Within::Timer;
        assert_eq!([step(&list, Cause::Time, false, 20), step(&list, Cause::Time, true, 20)], ["moon", "sun"]);
        list.night.clear();
        assert_eq!([step(&list, Cause::Time, false, 20), step(&list, Cause::Time, false, 21)], ["", "sea"]);
    }

    #[test]
    fn knows_where_the_sun_is() {
        // Brussels on the 24th of December 2026: the sun rises at 7:43 and sets at 15:41, by the clock of London.
        let (midnight, brussels) = (1_798_070_400, |seconds| sun(seconds, 50.85, 4.35));
        assert!(brussels(midnight + 7 * HOUR + 33 * 60) < -0.833 && brussels(midnight + 7 * HOUR + 53 * 60) > -0.833);
        assert!(brussels(midnight + 15 * HOUR + 31 * 60) > -0.833 && brussels(midnight + 15 * HOUR + 51 * 60) < -0.833);
        let noon = brussels(midnight + 11 * HOUR + 42 * 60);
        assert!((noon - 15.7).abs() < 0.2, "{noon}");
        assert!(is_between(Clock(30), Clock(1200), Clock(400)) && !is_between(Clock(600), Clock(1200), Clock(400)));
    }
}
