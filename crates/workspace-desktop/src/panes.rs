#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    /// Panes sit side by side.
    Horizontal,
    /// Panes are stacked.
    Vertical,
}

#[derive(Default)]
pub(crate) struct Panes {
    split: Option<Split>,
}

struct Split {
    first: u64,
    second: u64,
    axis: Axis,
    ratio: f32,
    maximized: bool,
}

impl Split {
    fn contains(&self, id: u64) -> bool {
        self.first == id || self.second == id
    }
}

impl Panes {
    pub(crate) fn split(&mut self, first: u64, second: u64, axis: Axis) {
        if first == second {
            return;
        }

        self.split = Some(Split {
            first,
            second,
            axis,
            ratio: 0.5,
            maximized: false,
        });
    }

    pub(crate) fn clear(&mut self) {
        self.split = None;
    }

    pub(crate) fn remove(&mut self, id: u64) {
        if self.split.as_ref().is_some_and(|split| split.contains(id)) {
            self.clear();
        }
    }

    pub(crate) fn toggle_maximize(&mut self, focused: u64) {
        if let Some(split) = self.split.as_mut().filter(|split| split.contains(focused)) {
            split.maximized = !split.maximized;
        }
    }

    pub(crate) fn set_ratio(&mut self, ratio: f32) {
        if !ratio.is_finite() {
            return;
        }

        if let Some(split) = &mut self.split {
            split.ratio = ratio.clamp(0.2, 0.8);
        }
    }

    pub(crate) fn pair(&self, focused: u64) -> Option<(u64, u64, Axis, f32)> {
        let split = self.focused_split(focused)?;
        Some((split.first, split.second, split.axis, split.ratio))
    }

    pub(crate) fn maximized(&self, focused: u64) -> bool {
        self.focused_split(focused)
            .is_some_and(|split| split.maximized)
    }

    fn focused_split(&self, focused: u64) -> Option<&Split> {
        self.split.as_ref().filter(|split| split.contains(focused))
    }
}

#[cfg(test)]
mod tests {
    use super::{Axis, Panes};

    #[test]
    fn pair_is_visible_only_to_its_members_and_keeps_its_order() {
        let mut panes = Panes::default();
        assert_eq!(panes.pair(1), None);
        assert!(!panes.maximized(1));

        panes.split(2, 1, Axis::Horizontal);
        let expected = Some((2, 1, Axis::Horizontal, 0.5));
        assert_eq!(panes.pair(1), expected);
        assert_eq!(panes.pair(3), None);
        assert_eq!(panes.pair(2), expected);
    }

    #[test]
    fn maximize_follows_focus_within_the_pair() {
        let mut panes = Panes::default();
        panes.split(1, 2, Axis::Vertical);
        panes.set_ratio(0.6);

        panes.toggle_maximize(1);
        assert!(panes.maximized(1));
        assert!(!panes.maximized(3));
        panes.toggle_maximize(3);
        assert!(panes.maximized(2));
        assert_eq!(panes.pair(2), Some((1, 2, Axis::Vertical, 0.6)));

        panes.toggle_maximize(2);
        assert!(!panes.maximized(1));
        assert_eq!(panes.pair(1), Some((1, 2, Axis::Vertical, 0.6)));
    }

    #[test]
    fn ratio_clamps_finite_values_and_rejects_non_finite_values() {
        let mut panes = Panes::default();
        panes.set_ratio(0.3);
        panes.split(1, 2, Axis::Horizontal);
        assert_eq!(panes.pair(1), Some((1, 2, Axis::Horizontal, 0.5)));

        panes.set_ratio(-1.0);
        assert_eq!(panes.pair(1), Some((1, 2, Axis::Horizontal, 0.2)));
        panes.set_ratio(2.0);
        assert_eq!(panes.pair(1), Some((1, 2, Axis::Horizontal, 0.8)));
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            panes.set_ratio(invalid);
            assert_eq!(panes.pair(1), Some((1, 2, Axis::Horizontal, 0.8)));
        }
    }

    #[test]
    fn new_pair_replaces_the_old_one_but_a_self_split_does_not() {
        let mut panes = Panes::default();
        panes.split(1, 1, Axis::Horizontal);
        assert_eq!(panes.pair(1), None);

        panes.split(1, 2, Axis::Horizontal);
        panes.set_ratio(0.4);
        panes.toggle_maximize(1);
        panes.split(3, 3, Axis::Vertical);
        assert_eq!(panes.pair(1), Some((1, 2, Axis::Horizontal, 0.4)));
        assert!(panes.maximized(2));

        panes.split(2, 3, Axis::Vertical);
        assert_eq!(panes.pair(1), None);
        assert_eq!(panes.pair(2), Some((2, 3, Axis::Vertical, 0.5)));
        assert!(!panes.maximized(2));
    }

    #[test]
    fn removing_either_member_or_clearing_drops_the_pair() {
        let mut panes = Panes::default();
        for id in [1, 2] {
            panes.split(1, 2, Axis::Horizontal);
            panes.toggle_maximize(1);
            panes.remove(3);
            assert!(panes.maximized(2));

            panes.remove(id);
            assert_eq!(panes.pair(1), None);
            assert_eq!(panes.pair(2), None);
            assert!(!panes.maximized(2));
        }

        panes.split(1, 2, Axis::Vertical);
        panes.clear();
        assert_eq!(panes.pair(1), None);
    }
}
