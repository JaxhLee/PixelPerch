//! Icons growing under the pointer, the nearest most.

/// Largest supported increase over the resting icon.
pub const MAX_GROWTH: f32 = 1.0;
/// How far the effect reaches, in buttons.
const REACH: f32 = 2.5;
/// One frame, and how much the effect comes or goes in it.
pub const FRAME_MS: u32 = 15;
const STEP: f32 = 0.125;

/// The effect on one dock: the pointer's place along it (DIP), and how far
/// the effect has come in (0 to 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lens {
    pub gap: f32,
    pub growth: f32,
    pub at: f32,
    pub strength: f32,
    pub on: bool,
}

impl Lens {
    /// How large the icon centred at `centre` is, buttons being `cell` long.
    pub fn scale(&self, centre: f32, cell: f32) -> f32 {
        let d = ((centre - self.at) / cell).abs() / REACH;
        if d >= 1.0 || self.strength <= 0.0 {
            return 1.0;
        }
        let near = (d * std::f32::consts::FRAC_PI_2).cos();
        1.0 + self.growth * self.eased() * near * near
    }

    /// Push shared button boundaries away from the pointer. The falloff
    /// keeps the two ends fixed, and never reverses two adjacent edges.
    pub fn boundary(&self, x: f32, button: f32, start: f32, end: f32) -> f32 {
        if self.strength <= 0.0 || x <= start || x >= end { return x; }
        // Spend only the available gap. Tightly packed rows spread the
        // motion further, leaving at least two DIP between neighbours.
        let d = x - self.at;
        let room = ((self.gap - 2.0) / button).clamp(0.0, 0.24);
        let reach = (button * self.growth * 0.65 - room * (d.abs() - button * 0.5).max(0.0)).max(0.0);
        let shift = (d * self.growth * 0.95).clamp(-reach, reach);
        x + self.eased() * shift.clamp(-room * (x - start), room * (end - x))
    }

    /// Starts and ends gently.
    fn eased(&self) -> f32 {
        self.strength * self.strength * (3.0 - 2.0 * self.strength)
    }

    /// The effect fully in, right at `centre`.
    pub fn full(centre: f32) -> Lens {
        Lens { gap: 12.0, growth: 0.55, at: centre, strength: 1.0, on: true }
    }

    /// Neither in nor coming.
    pub fn at_rest(&self) -> bool {
        !self.on && self.strength <= 0.0
    }

    /// The next frame; `None` when the effect is fully in or out. A `pace`
    /// over 1 takes longer (see `BarSpeed`).
    pub fn step(self, pace: f32) -> Option<Lens> {
        let to = if self.on { 1.0 } else { 0.0 };
        let by = STEP / pace.max(0.1);
        let strength = if self.on { (self.strength + by).min(1.0) } else { (self.strength - by).max(0.0) };
        (self.strength != to).then_some(Lens { strength, ..self })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_under_the_pointer_grows_most_and_far_ones_not_at_all() {
        let l = Lens::full(100.0);
        assert!((l.scale(100.0, 36.0) - (1.0 + l.growth)).abs() < 1e-5);
        let (near, next) = (l.scale(136.0, 36.0), l.scale(160.0, 36.0));
        assert!(near > next && next > 1.0);
        assert_eq!(l.scale(200.0, 36.0), 1.0);
        assert_eq!(Lens { strength: 0.0, ..l }.scale(100.0, 36.0), 1.0);
    }

    #[test]
    fn only_the_icon_magnification_eases_in() {
        let half = Lens { strength: 0.5, ..Lens::full(0.0) };
        assert!((half.scale(0.0, 36.0) - 1.275).abs() < 1e-4);
        assert!(Lens::default().at_rest() && !half.at_rest());
    }

    fn run(mut l: Lens, pace: f32) -> (f32, i32) {
        let mut n = 0;
        while let Some(next) = l.step(pace) {
            (l, n) = (next, n + 1);
        }
        (l.strength, n)
    }

    #[test]
    fn it_comes_and_goes_in_steps_and_then_rests() {
        assert_eq!(run(Lens { on: true, ..Lens::default() }, 1.0), (1.0, 8));
        assert_eq!(run(Lens { strength: 1.0, ..Lens::default() }, 1.0), (0.0, 8));
    }

    #[test]
    fn a_calm_dock_zooms_in_more_steps_and_a_quick_one_in_fewer() {
        let steps = |pace| run(Lens { on: true, ..Lens::default() }, pace);
        assert_eq!(steps(1.5).0, 1.0);
        assert!(steps(1.5).1 > 8 && steps(0.6).1 < 8, "{:?} {:?}", steps(1.5), steps(0.6));
    }
}
