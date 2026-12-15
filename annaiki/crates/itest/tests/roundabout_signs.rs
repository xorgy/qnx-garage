//! Roundabout signs, as Figure 2B-5's curved-stem lane-use arrows: an arrow
//! for each exit pointing the way its road goes, the way taken lit; one
//! sign for the whole roundabout, or one a lane where every exit's lane is
//! known.

use annaiki::ui::diagram::{Sign, shapes, tips};
use annaiki_itest::*;
use std::sync::LazyLock;

const FOUR: [f32; 4] = [90.0, 0.0, -90.0, -180.0];
const CHEYENNE: [f32; 5] = [101.0, 33.0, -23.0, -75.0, -173.0];

fn sign(turns: &[f32], exits: u32, taken: Option<usize>) -> Sign {
    Sign { turns: turns.to_vec(), exits, taken, clockwise: false, island: false }
}

/// Degrees between two headings.
fn apart(a: f32, b: f32) -> f32 {
    ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs()
}

mod geometry {
    use super::*;

    /// A sign of every exit at Cheyenne's roundabout.
    /// Each exit's arrow points the way its road goes.
    #[test]
    fn arrows_point_down_their_roads() {
        let t = tips(&sign(&CHEYENNE, 0b11111, Some(0)));
        assert_eq!(t.len(), 5);
        for (tip, want) in t.iter().zip(CHEYENNE) {
            assert!(apart(tip[2], want) < 2.0, "arrow at {} for {want}", tip[2]);
        }
    }

    /// The same where traffic keeps left.
    /// Laid out the other way round: each arrow mirrored.
    #[test]
    fn mirrored_clockwise() {
        let turns: Vec<f32> = FOUR.iter().map(|t| -t).collect();
        let s = Sign { clockwise: true, ..sign(&turns, 0b1111, Some(1)) };
        let (a, b) = (tips(&s), tips(&sign(&FOUR, 0b1111, Some(1))));
        for (m, o) in a.iter().zip(&b) {
            assert!((m[0] - (24.0 - o[0])).abs() < 0.01 && (m[1] - o[1]).abs() < 0.01 && apart(m[2], -o[2]) < 0.5, "{m:?} {o:?}");
        }
    }

    /// Signs at every exit taken, with the island and without.
    /// Everything stays inside the sign's box, the stem's foot in its lower
    /// part.
    #[test]
    fn inside_the_box() {
        for island in [false, true] {
            for taken in 0..5 {
                let (all, _) = shapes(&Sign { island, ..sign(&CHEYENNE, 0b11111, Some(taken)) });
                let pts = all.lines.iter().flatten().chain(all.heads.iter().flatten());
                assert!(pts.clone().all(|p| (0.0..=24.0).contains(&p[0]) && (0.0..=24.0).contains(&p[1])), "island {island}, taken {taken}");
                let foot = all.lines.iter().flatten().map(|p| p[1]).fold(0.0, f32::max);
                assert!(foot > 18.0, "foot at {foot}");
            }
        }
    }

    /// Every exit at Cheyenne's roundabout, and four at right angles.
    /// Each arrow's head is clear of the roundabout: wholly outside the
    /// bend's outer edge.
    #[test]
    fn heads_outside_the_roundabout() {
        for turns in [&CHEYENNE[..], &FOUR[..]] {
            let (all, _) = shapes(&sign(turns, (1 << turns.len()) - 1, Some(0)));
            let ((c, r), w) = (all.bend, all.half_width);
            for (h, t) in all.heads.iter().zip(turns) {
                let near = h.iter().map(|p| (p[0] - c[0]).hypot(p[1] - c[1])).fold(f32::MAX, f32::min);
                assert!(near > r + w, "head for {t} reaches {near}, the bend's edge {}", r + w);
            }
        }
    }

    /// Figure 2B-5 B itself: left, straight on and right, the island drawn.
    /// Its proportions: the head 2 stem widths long and 2.6 across, the
    /// island 1.7 across, the bend over it 4.95 across its middle line.
    #[test]
    fn the_figures_proportions() {
        let (all, _) = shapes(&Sign { island: true, ..sign(&[86.0, 0.0, -90.0], 0b111, Some(2)) });
        let w = all.half_width * 2.0;
        let h = all.heads[2];
        let base = [(h[1][0] + h[2][0]) * 0.5, (h[1][1] + h[2][1]) * 0.5];
        let near = |a: f32, b: f32| (a / w - b).abs() < 0.02;
        assert!(near((h[0][0] - base[0]).hypot(h[0][1] - base[1]), 2.0), "head length");
        assert!(near((h[1][0] - h[2][0]).hypot(h[1][1] - h[2][1]), 2.6), "head width");
        assert!(near(all.discs[0].1 * 2.0, 1.71), "island");
    }
}

mod lit {
    use super::*;

    /// A sign with its exit taken.
    /// Lit: the stem and that exit's arrow only, one head.
    #[test]
    fn the_way_taken() {
        let (all, taken) = shapes(&sign(&FOUR, 0b1111, Some(2)));
        assert_eq!(taken.heads.len(), 1);
        assert_eq!(taken.heads[0], all.heads[2]);
        assert!(taken.discs.is_empty(), "the island isn't the way");
    }

    /// The inside lane's sign, its lane leading the route's way: round to
    /// the left, or straight on shared with the outside lane.
    /// The island is lit with it.
    #[test]
    fn island_lit_with_its_lane() {
        for taken in [2, 1] {
            let (_, lit) = shapes(&Sign { island: true, ..sign(&FOUR, 0b1110, Some(taken)) });
            assert_eq!(lit.discs.len(), 1, "taken {taken}");
        }
    }

    /// The inside lane's sign, the route taking the outside lane's exit.
    /// The island stays faded with the rest of the sign.
    #[test]
    fn island_faded_with_its_lane() {
        let (all, lit) = shapes(&Sign { island: true, ..sign(&FOUR, 0b1110, None) });
        assert!(lit.discs.is_empty() && all.discs.len() == 1);
    }

    /// A lane's sign whose lane doesn't lead to the exit taken.
    /// Nothing lit.
    #[test]
    fn nothing_on_another_lane() {
        let (all, taken) = shapes(&sign(&FOUR, 0b0011, None));
        assert!(taken.lines.is_empty() && taken.heads.is_empty());
        assert_eq!(all.heads.len(), 2);
    }

    /// The first exit, to the right, taken.
    /// Only its arrow off the stem's foot is lit: none of the stem above.
    #[test]
    fn right_leaves_the_foot() {
        let (all, taken) = shapes(&sign(&FOUR, 0b1111, Some(0)));
        assert_eq!(taken.lines.len(), 1);
        let top = taken.lines[0].iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let stem_top = all.lines.iter().flatten().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(top > stem_top + 6.0, "lit to {top}, the sign to {stem_top}");
        assert!(taken.heads[0][0][0] > 18.0, "the arrow points right: {:?}", taken.heads[0]);
    }
}

mod forms {
    use super::*;

    /// An outside lane's sign, right and straight on.
    /// No island; straight on goes straight up, right to the right.
    #[test]
    fn outside_lane() {
        let s = sign(&FOUR, 0b0011, Some(1));
        let (all, _) = shapes(&s);
        assert!(all.discs.is_empty());
        let t = tips(&s);
        assert!(apart(t[1][2], 0.0) < 2.0 && apart(t[0][2], 90.0) < 2.0, "{t:?}");
    }

    /// The inside lane's sign.
    /// Its stem goes round the island, drawn in the middle of the bend.
    #[test]
    fn inside_lane() {
        let (all, _) = shapes(&Sign { island: true, ..sign(&FOUR, 0b1110, Some(2)) });
        assert_eq!(all.discs.len(), 1);
        let (c, b) = (all.discs[0].0, all.bend.0);
        assert!((c[0] - b[0]).abs() < 1e-4 && (c[1] - b[1]).abs() < 1e-4, "island at {c:?}, bend's middle {b:?}");
    }

    /// A sign of the whole roundabout.
    /// One arrow each exit, in the order passed going round, and no
    /// island: it doesn't tell lanes apart.
    #[test]
    fn whole_roundabout() {
        let s = sign(&FOUR, 0b1111, Some(1));
        let headings: Vec<f32> = tips(&s).iter().map(|t| t[2]).collect();
        assert!(headings.iter().zip(FOUR).all(|(h, w)| apart(*h, w) < 2.0), "{headings:?}");
        assert!(shapes(&s).0.discs.is_empty());
    }
}

/// A four-way roundabout, from the south; `lanes` on the way in.
fn ring(lanes: Option<&str>) -> Option<Fixture> {
    let mut m = Map::grid(
        30.0,
        "
            n

            b

        w a   c e

            d



            s
        ",
    );
    m.way("dcbad", &[("highway", "tertiary"), ("junction", "roundabout")]);
    let mut south = vec![("highway", "tertiary"), ("name", "South Road")];
    if let Some(l) = lanes {
        south.push(("turn:lanes:forward", l));
    }
    m.way("sd", &south);
    m.way("ce", &[("highway", "tertiary"), ("name", "East Road")]);
    m.way("bn", &[("highway", "tertiary"), ("name", "North Road")]);
    m.way("aw", &[("highway", "tertiary"), ("name", "West Road")]);
    Fixture::build_with_tiles(&m)
}

static TAGGED: LazyLock<Option<Fixture>> = LazyLock::new(|| ring(Some("left;through|through;right")));
static UNTAGGED: LazyLock<Option<Fixture>> = LazyLock::new(|| ring(None));

/// Driving north 40 m short of the roundabout, routed to `arm`.
fn approach(f: &Fixture, arm: char) -> Sim {
    let m = &f.map;
    let at = m.offset(m.ll('d'), 0.0, -40.0);
    let mut sim = Sim::new(f, at);
    let to = m.between(if arm == 'e' { 'c' } else { 'a' }, arm, 0.6);
    assert!(sim.nav_mut().plan(at, Some(0.0), to));
    sim.fix(at, 0.0);
    sim.run(0.3);
    sim
}

mod on_the_card {
    use super::*;

    /// Lanes tagged for every exit, routed round to the left.
    /// The card's sign of the whole roundabout, without the island, and a
    /// sign each lane: the left lane's with the island and lit, the right
    /// lane's without and not.
    #[test]
    fn lane_signs_when_lanes_are_known() {
        let Some(f) = TAGGED.as_ref() else { return };
        let sim = approach(f, 'w');
        let d = &sim.diagrams;
        assert_eq!(d.len(), 3, "{d:#?}");
        assert_eq!((d[0].sign.exits, d[0].sign.taken, d[0].sign.island), (0b1111, Some(2), false));
        assert_eq!((d[1].sign.exits, d[1].sign.taken, d[1].sign.island), (0b1110, Some(2), true));
        assert_eq!((d[2].sign.exits, d[2].sign.taken, d[2].sign.island), (0b0011, None, false));
        assert!(d[1].rect[0] < d[2].rect[0], "left lane on the left");
    }

    /// No lanes tagged.
    /// Only the card's sign of the whole roundabout, no island: no lane
    /// signs.
    #[test]
    fn one_sign_without_lanes() {
        let Some(f) = UNTAGGED.as_ref() else { return };
        let sim = approach(f, 'w');
        assert_eq!(sim.diagrams.len(), 1);
        assert_eq!((sim.diagrams[0].sign.taken, sim.diagrams[0].sign.island), (Some(2), false));
    }

    /// Round the roundabout, short of its exit.
    /// Its sign stays on the card, the next step still the roundabout's.
    #[test]
    fn kept_until_its_exit() {
        let Some(f) = UNTAGGED.as_ref() else { return };
        let mut sim = approach(f, 'e');
        sim.drive(115.0, 10.0);
        let (step, distance) = sim.nav().next_step().expect("a step");
        assert!(matches!(step.kind, annaiki_route::guidance::Kind::Roundabout(_)) && distance == 0.0, "{:?} {distance}", step.kind);
        assert_eq!(sim.diagrams.len(), 1);
    }

    /// Past the roundabout's exit, on to the destination.
    /// No signs.
    #[test]
    fn none_once_through() {
        let Some(f) = UNTAGGED.as_ref() else { return };
        let mut sim = approach(f, 'e');
        sim.drive(130.0, 10.0);
        assert!(sim.diagrams.is_empty(), "{:?}", sim.diagrams);
    }
}
