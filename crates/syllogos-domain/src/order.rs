/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fractional order keys: strings that sort between their neighbours, so siblings keep their order across replicas without renumbering.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/// The key digits, in sorting order: base 62, so keys stay short and readable in SQLite.
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: usize = DIGITS.len();

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// A key that sorts after `before` and before `after`, where `None` is the start or the end.
///
/// Keys are base-62 fractions with no trailing zero digit, so there is always room between two of
/// them. When `before` does not sort below `after`, as with two keys made at once on different
/// devices, the key sorts after `before` and the node id breaks the tie with `after`.
pub fn between(before: Option<&str>, after: Option<&str>) -> String {
    let low = before.map(digits).unwrap_or_default();
    let high = after.map(digits).filter(|high| *high > low);
    let key = midpoint(&low, high.as_deref());
    key.into_iter().map(|digit| DIGITS[digit] as char).collect()
}

/// `count` keys in ascending order, spread evenly so later inserts between them stay short.
pub fn spread(count: usize) -> Vec<String> {
    let mut width = 1;
    while BASE.checked_pow(width).is_some_and(|room| room <= count) {
        width += 1;
    }
    let room = BASE.pow(width) as u128;
    (1..=count as u128)
        .map(|position| {
            let mut value = position * room / (count as u128 + 1);
            let mut key = vec![0; width as usize];
            for slot in key.iter_mut().rev() {
                *slot = (value % BASE as u128) as usize;
                value /= BASE as u128;
            }
            while key.last() == Some(&0) {
                key.pop();
            }
            key.into_iter().map(|digit| DIGITS[digit] as char).collect()
        })
        .collect()
}

/// Whether `key` is a well-formed order key: base-62 digits that do not end in zero.
pub fn is_valid(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|byte| DIGITS.contains(&byte)) && !key.ends_with('0')
}

/* === Private Functions === */

fn digits(key: &str) -> Vec<usize> {
    key.bytes().filter_map(|byte| DIGITS.iter().position(|digit| *digit == byte)).collect()
}

/// The shortest digit string strictly between `low` and `high`, read as fractions; `None` is one.
fn midpoint(low: &[usize], high: Option<&[usize]>) -> Vec<usize> {
    if let Some(high) = high {
        // A Shared Prefix Stays; the Midpoint Is Found in What Follows It.
        let shared = high.iter().enumerate().take_while(|(index, digit)| low.get(*index).copied().unwrap_or(0) == **digit).count();
        if shared > 0 {
            let mut key = high[..shared].to_vec();
            key.extend(midpoint(low.get(shared..).unwrap_or_default(), Some(&high[shared..])));
            return key;
        }
    }
    let first_low = low.first().copied().unwrap_or(0);
    let first_high = high.and_then(|high| high.first().copied()).unwrap_or(BASE);
    if first_high - first_low > 1 {
        return vec![(first_low + first_high) / 2];
    }
    match high {
        // The High Key's First Digit Alone Sorts Below It and Above Everything Under It.
        Some(high) if high.len() > 1 => vec![high[0]],
        _ => {
            let mut key = vec![first_low];
            key.extend(midpoint(low.get(1..).unwrap_or_default(), None));
            key
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_sort_between_their_neighbours() {
        let first = between(None, None);
        let last = between(Some(&first), None);
        let middle = between(Some(&first), Some(&last));
        let early = between(None, Some(&first));
        assert!(early < first && first < middle && middle < last, "{early} {first} {middle} {last}");
        for key in [&first, &last, &middle, &early] {
            assert!(is_valid(key), "{key}");
        }
    }

    #[test]
    fn repeated_inserts_stay_ordered_and_short() {
        let mut keys = vec![between(None, None)];
        for _ in 0..200 {
            let next = between(keys.last().map(String::as_str), None);
            keys.push(next);
        }
        let mut low = keys[0].clone();
        let high = keys[1].clone();
        for _ in 0..50 {
            let next = between(Some(&low), Some(&high));
            assert!(low < next && next < high);
            low = next;
        }
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(keys.iter().all(|key| key.len() <= 40 && is_valid(key)));
    }

    #[test]
    fn spread_keys_ascend_and_leave_room() {
        for count in [0, 1, 2, 61, 62, 63, 5000] {
            let keys = spread(count);
            assert_eq!(keys.len(), count);
            assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(keys.iter().all(|key| is_valid(key)));
        }
    }

    #[test]
    fn equal_neighbours_still_give_a_later_key() {
        let key = between(None, None);
        assert!(between(Some(&key), Some(&key)) > key);
    }
}
