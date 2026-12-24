//! Which displays show something together, and which ones on their own.

use crate::display::{Area, Display};
use crate::settings::{Arrangement, Group, Layout};
use crate::show::stage::{Spot, SpotKind};
use std::collections::HashSet;

/// A picture that is shown in one or more windows at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The entry in the settings that says what to show, or nothing for the one of all displays. Places with the same
    /// entry always show the same wallpaper.
    pub entry: String,
    pub spots: Vec<Spot>,
    /// How many pictures the fastest of its displays shows in a second.
    pub refresh: f64,
    pub muted: bool,
}

/// The name of a part of a display.
pub fn part(display: &str, number: usize) -> String {
    format!("{display}#{number}")
}

/// Divides a display.
pub fn parts(area: Area, splits: &[f32], down: bool) -> Vec<Area> {
    let mut splits: Vec<f32> = splits.iter().copied().filter(|split| (0.01..=0.99).contains(split)).collect();
    splits.sort_by(f32::total_cmp);
    splits.dedup();
    let length = if down { area.height } else { area.width };
    let ends = splits.iter().map(|split| (split * length as f32).round() as i32).chain([length]);
    let mut start = 0;
    let areas = ends.map(|end| {
        let from = std::mem::replace(&mut start, end);
        if down {
            Area { top: area.top + from, height: end - from, ..area }
        } else {
            Area { left: area.left + from, width: end - from, ..area }
        }
    });
    areas.collect()
}

/// Works out what the displays show together. `kind` says what windows there are.
pub fn places(arrangement: &Arrangement, displays: &[Display], kind: &SpotKind) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    let everybody = |stretch| {
        let displays = displays.iter().map(|display| display.id.clone()).collect();
        vec![Group { name: String::new(), stretch, displays }]
    };
    let groups = match arrangement.layout {
        Layout::Separate => arrangement.groups.clone(),
        Layout::Stretch => everybody(true),
        Layout::Clone => everybody(false),
    };
    let mut grouped = HashSet::new();
    for group in &groups {
        let members: Vec<_> = displays.iter().filter(|display| group.displays.contains(&display.id)).collect();
        let members: Vec<_> = members.into_iter().filter(|display| grouped.insert(&display.id)).collect();
        let entry = if arrangement.layout == Layout::Separate { group.name.as_str() } else { "" };
        if group.stretch {
            let Some(area) = members.iter().map(|display| display.area).reduce(|all, area| all.with(&area)) else {
                continue;
            };
            let refresh = members.iter().map(|display| display.refresh).fold(0.0, f64::max);
            let muted = members.iter().all(|display| is_muted(arrangement, display));
            let spots = vec![Spot { kind: kind.clone(), area, flipped: false }];
            places.push(Place { entry: entry.to_owned(), spots, refresh, muted });
        } else {
            for display in members {
                add(&mut places, arrangement, entry, display, display.area, kind);
            }
        }
    }
    for display in displays.iter().filter(|display| !grouped.contains(&display.id)) {
        let screen = arrangement.screens.get(&display.id);
        let splits = screen.map(|screen| (screen.splits.as_slice(), screen.split_down)).unwrap_or_default();
        let areas = parts(display.area, splits.0, splits.1);
        let is_whole = areas.len() == 1;
        for (number, area) in areas.into_iter().enumerate() {
            let name = if is_whole { display.id.clone() } else { part(&display.id, number + 1) };
            let has_own = arrangement.screens.get(&name).is_some_and(|screen| screen.own);
            add(&mut places, arrangement, if has_own { &name } else { "" }, display, area, kind);
        }
    }
    places
}

fn is_muted(arrangement: &Arrangement, display: &Display) -> bool {
    arrangement.screens.get(&display.id).is_some_and(|screen| screen.muted)
}

/// Adds a window, either to a picture that is there already, or to a new one.
fn add(places: &mut Vec<Place>, all: &Arrangement, entry: &str, display: &Display, area: Area, kind: &SpotKind) {
    let flipped = all.screens.get(&display.id).is_some_and(|screen| screen.flipped);
    let spot = Spot { kind: kind.clone(), area, flipped };
    let muted = is_muted(all, display);
    // The picture is made once for all displays of this shape, and scaled for the smaller ones.
    let has_shape = |place: &&mut Place| {
        let first = place.spots[0].area;
        i64::from(first.width) * i64::from(area.height) == i64::from(first.height) * i64::from(area.width)
    };
    match places.iter_mut().filter(|place| place.entry == entry).find(has_shape) {
        Some(place) => {
            place.refresh = place.refresh.max(display.refresh);
            place.muted &= muted;
            // The first one decides on the size.
            let at = if area.width > place.spots[0].area.width { 0 } else { place.spots.len() };
            place.spots.insert(at, spot);
        }
        None => places.push(Place { entry: entry.to_owned(), spots: vec![spot], refresh: display.refresh, muted }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Screen;

    fn display(id: &str, left: i32, width: i32, height: i32) -> Display {
        let area = Area { left, top: 0, width, height };
        let (name, device) = (id.to_owned(), id.to_owned());
        Display { id: id.to_owned(), name, device, is_main: left == 0, area, refresh: 60.0 }
    }

    fn displays() -> [Display; 3] {
        [display("a", 0, 1920, 1080), display("b", 1920, 3840, 2160), display("c", 5760, 3440, 1440)]
    }

    /// The entries of all places, with the widths of their windows.
    fn seen(arrangement: &Arrangement) -> Vec<(String, Vec<i32>)> {
        let places = places(arrangement, &displays(), &SpotKind::Desktop);
        let widths = |place: &Place| place.spots.iter().map(|spot| spot.area.width).collect();
        places.iter().map(|place| (place.entry.clone(), widths(place))).collect()
    }

    fn expect(entries: &[(&str, &[i32])]) -> Vec<(String, Vec<i32>)> {
        entries.iter().map(|(entry, widths)| (entry.to_string(), widths.to_vec())).collect()
    }

    #[test]
    fn shows_the_same_picture_where_it_can() {
        let mut arrangement = Arrangement::default();
        assert_eq!(seen(&arrangement), expect(&[("", &[3840, 1920]), ("", &[3440])]));
        arrangement.screens.insert("b".to_owned(), Screen { own: true, ..Screen::default() });
        assert_eq!(seen(&arrangement), expect(&[("", &[1920]), ("b", &[3840]), ("", &[3440])]));
        arrangement.layout = Layout::Clone;
        assert_eq!(seen(&arrangement), expect(&[("", &[3840, 1920]), ("", &[3440])]));
        arrangement.layout = Layout::Stretch;
        assert_eq!(seen(&arrangement), expect(&[("", &[9200])]));
    }

    #[test]
    fn puts_displays_together() {
        let group = |stretch| Group {
            name: "desk".to_owned(),
            stretch,
            displays: ["b", "c", "gone"].map(str::to_owned).to_vec(),
        };
        let mut arrangement = Arrangement { groups: vec![group(true)], ..Arrangement::default() };
        assert_eq!(seen(&arrangement), expect(&[("desk", &[7280]), ("", &[1920])]));
        arrangement.groups[0].stretch = false;
        assert_eq!(seen(&arrangement), expect(&[("desk", &[3840]), ("desk", &[3440]), ("", &[1920])]));
    }

    #[test]
    fn divides_a_display() {
        let mut arrangement = Arrangement::default();
        let divided = Screen { splits: vec![0.75, 0.25, 7.0], ..Screen::default() };
        arrangement.screens.insert("b".to_owned(), divided);
        arrangement.screens.insert(part("b", 2), Screen { own: true, ..Screen::default() });
        let expected = [("", &[1920][..]), ("", &[960, 960]), ("b#2", &[1920]), ("", &[3440])];
        assert_eq!(seen(&arrangement), expect(&expected));
        let halves = parts(Area { left: 10, top: 20, width: 100, height: 101 }, &[0.5], true);
        assert_eq!(halves.iter().map(|area| (area.top, area.height)).collect::<Vec<_>>(), [(20, 51), (71, 50)]);
    }

    #[test]
    fn takes_over_what_a_display_is_told() {
        let mut arrangement = Arrangement { layout: Layout::Clone, ..Arrangement::default() };
        let screen = Screen { flipped: true, muted: true, ..Screen::default() };
        arrangement.screens.insert("a".to_owned(), screen);
        let places = places(&arrangement, &displays(), &SpotKind::Desktop);
        assert_eq!(places[0].spots.iter().map(|spot| spot.flipped).collect::<Vec<_>>(), [false, true]);
        assert!(!places[0].muted);
    }
}
