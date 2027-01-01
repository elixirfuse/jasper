//! The order of names in the file tree: case and accents do not count, and a
//! number in a name counts as a number, so "Day 2" comes before "Day 10".

use std::cmp::Ordering;
use std::iter::Peekable;

use crate::unicode_fold::plain_lower;

/// Compare two names. Only equal names are `Equal`, so the order never depends on
/// how the disk lists them.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let order = match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return a.cmp(b),
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (number(&mut left), number(&mut right));
                // Without leading zeros the longer number is the larger one.
                x.len().cmp(&y.len()).then_with(|| x.cmp(&y))
            }
            (x, y) => {
                left.next();
                right.next();
                x.map(plain_lower).cmp(&y.map(plain_lower))
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// Take the digits that come next, leading zeros left out.
fn number(chars: &mut Peekable<std::str::Chars<'_>>) -> String {
    while chars.next_if_eq(&'0').is_some() {}
    std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_case_and_accents_sort_as_a_reader_expects() {
        let sorted = [
            "2",
            "10",
            "apple",
            "Banana",
            "Day",
            "day 2",
            "Day 2a",
            "Day 10",
            "Day 10 b",
            "Day 99999999999999999999998",
            "Day 99999999999999999999999",
            "eclair",
            "Éclair 2",
            "Zebra",
            "한글",
        ];
        let mut names = sorted;
        names.reverse();
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, sorted);
    }

    #[test]
    fn names_that_differ_are_never_equal() {
        for (a, b) in [("a", "A"), ("1", "01"), ("e", "é"), ("a1", "a001")] {
            assert_ne!(natural_cmp(a, b), Ordering::Equal, "{a} {b}");
            assert_eq!(natural_cmp(a, b), natural_cmp(b, a).reverse());
        }
    }
}
