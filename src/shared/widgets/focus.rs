//! Walking the keyboard focus along a form's stops, given in the order
//! Tab visits them. A focus that is on none of them counts as being on
//! the first.

fn position<T: PartialEq>(stops: &[T], current: &T) -> usize {
    stops.iter().position(|stop| stop == current).unwrap_or(0)
}

/// The stop `step` places on, going round: a step past either end comes
/// out at the other. A form with no stops keeps the focus where it is.
pub fn wrapped<T: Copy + PartialEq>(stops: &[T], current: T, step: i64) -> T {
    if stops.is_empty() {
        return current;
    }
    let next = (position(stops, &current) as i64 + step).rem_euclid(stops.len() as i64);
    stops[next as usize]
}

/// The stop `step` places on, or `None` where that is off either end: a
/// form walked by lines has a first row and a last one.
pub fn bounded<T: Copy + PartialEq>(stops: &[T], current: T, step: i64) -> Option<T> {
    let next = position(stops, &current) as i64 + step;
    usize::try_from(next).ok().and_then(|next| stops.get(next)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOPS: [char; 3] = ['a', 'b', 'c'];

    #[test]
    fn tab_goes_round_the_form_in_both_directions() {
        assert_eq!(wrapped(&STOPS, 'a', 1), 'b');
        assert_eq!(wrapped(&STOPS, 'c', 1), 'a');
        assert_eq!(wrapped(&STOPS, 'a', -1), 'c');
    }

    #[test]
    fn a_line_step_stops_at_the_first_and_last_rows() {
        assert_eq!(bounded(&STOPS, 'b', 1), Some('c'));
        assert_eq!(bounded(&STOPS, 'c', 1), None);
        assert_eq!(bounded(&STOPS, 'a', -1), None);
    }

    #[test]
    fn a_focus_the_form_no_longer_holds_steps_from_its_first_stop() {
        assert_eq!(wrapped(&STOPS, 'z', 1), 'b');
        assert_eq!(bounded(&STOPS, 'z', 1), Some('b'));
    }

    #[test]
    fn a_form_with_no_stops_keeps_the_focus_it_has() {
        assert_eq!(wrapped(&[], 'z', 1), 'z');
        assert_eq!(bounded(&[], 'z', 1), None);
    }
}
