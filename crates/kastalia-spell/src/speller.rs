/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Checks words against every dictionary chosen at once: a word any of them knows, or one in the
// personal word list, is spelled right. Guesses follow the languages' order of priority: the first
// language's guesses lead, and every other language that has a guess still gets a place.

/* === Imports === */

// Standard Library Imports
use std::ops::Range;
use std::sync::RwLock;

// Third Party Imports
use spellbook::Dictionary;

// Local Imports
use crate::personal::Personal;
use crate::words::words;

/* === Constants === */

/// The most guesses offered for one word.
pub const GUESSES: usize = 6;

/* === Structs === */

/// The dictionaries of the chosen languages and the personal word list.
pub struct Speller {
    dictionaries: Vec<(String, Dictionary)>,

    /// The dictionaries' indices, highest priority first.
    order: RwLock<Vec<usize>>,
    personal: Personal,
}

/* === Implementations === */

impl Speller {
    /// A speller over `dictionaries`, by language code and highest priority first, and the
    /// `personal` word list.
    pub fn new(dictionaries: Vec<(String, Dictionary)>, personal: Personal) -> Self {
        let order = RwLock::new((0..dictionaries.len()).collect());
        Self { dictionaries, order, personal }
    }

    /// Puts the languages in the order `languages` lists them, highest priority first. Ones it does
    /// not list go last. No dictionary is read again.
    pub fn prioritize(&self, languages: &[String]) {
        let Ok(mut order) = self.order.write() else { return };
        order.sort_by_key(|&index| languages.iter().position(|code| *code == self.dictionaries[index].0).unwrap_or(usize::MAX));
    }

    /// The languages checked, by code, highest priority first.
    pub fn languages(&self) -> Vec<&str> {
        self.ranked().into_iter().map(|index| self.dictionaries[index].0.as_str()).collect()
    }

    /// The personal word list.
    pub fn personal(&self) -> &Personal {
        &self.personal
    }

    /// Whether `word` is spelled right in any language, or is in the personal word list.
    pub fn check(&self, word: &str) -> bool {
        if self.dictionaries.is_empty() || self.personal.contains(word) {
            return true;
        }
        let word = word.replace('\u{2019}', "'");
        if self.dictionaries.iter().any(|(_, dictionary)| dictionary.check(&word)) {
            return true;
        }
        // An Elided Article, as in `l'amico` or `dell'anno`: Both Sides Must Be Words.
        if let Some(at) = word.find('\'') {
            let (head, tail) = (&word[..=at], &word[at + 1..]);
            let known = |part: &str| self.dictionaries.iter().any(|(_, dictionary)| dictionary.check(part));
            let short = head.chars().count() <= 3;
            return !tail.is_empty() && known(tail) && (short || known(head) || known(&head[..at]));
        }
        false
    }

    /// The byte ranges of the misspelled words in `text`, in order.
    pub fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
        if self.dictionaries.is_empty() {
            return Vec::new();
        }
        self.personal.refresh();
        words(text).into_iter().filter(|range| !self.check(&text[range.clone()])).collect()
    }

    /// What `word` may have been meant to be, best first: the highest-priority language's guesses
    /// lead, and at least one from each other language follows while there is room.
    pub fn guesses(&self, word: &str) -> Vec<String> {
        let word = word.replace('\u{2019}', "'");
        let lists: Vec<Vec<String>> = self
            .ranked()
            .into_iter()
            .map(|index| {
                let mut out = Vec::new();
                self.dictionaries[index].1.suggest(&word, &mut out);
                out
            })
            .collect();
        merge(&lists)
    }

    /// The dictionaries' indices, highest priority first.
    fn ranked(&self) -> Vec<usize> {
        self.order.read().map_or_else(|_| (0..self.dictionaries.len()).collect(), |order| order.clone())
    }

    /// The fix for a word just finished in `text`: when the caret at `caret` follows a space or a
    /// punctuation mark that ends a misspelled word, and the best guess is one letter away, the
    /// word's range and that guess, capitalised as the word was.
    pub fn autocorrect(&self, text: &str, caret: usize) -> Option<(Range<usize>, String)> {
        let before = text.get(..caret)?;
        let boundary = before.chars().next_back().filter(|c| c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')'))?;
        let end = caret - boundary.len_utf8();
        let range = words(text).into_iter().find(|range| range.end == end)?;
        let word = &text[range.clone()];
        if self.check(word) {
            return None;
        }
        let guess = self.guesses(word).into_iter().next()?;
        if guess.contains(' ') || distance(&word.to_lowercase(), &guess.to_lowercase()) != 1 {
            return None;
        }
        Some((range, match_case(word, &guess)))
    }

    /// `text` with every misspelled word replaced by its best guess, or none when nothing changes.
    pub fn fix_all(&self, text: &str) -> Option<String> {
        let mut fixed = String::with_capacity(text.len());
        let mut last = 0;
        for range in self.misspelled(text) {
            let Some(guess) = self.guesses(&text[range.clone()]).into_iter().next() else { continue };
            fixed.push_str(&text[last..range.start]);
            fixed.push_str(&match_case(&text[range.clone()], &guess));
            last = range.end;
        }
        if last == 0 {
            return None;
        }
        fixed.push_str(&text[last..]);
        Some(fixed)
    }
}

/* === Private Functions === */

/// At most [`GUESSES`] guesses from `lists`, which come highest priority first: each list in full
/// as far as there is room, keeping one place for every later list with something new.
fn merge(lists: &[Vec<String>]) -> Vec<String> {
    let mut guesses: Vec<String> = Vec::new();
    for (index, list) in lists.iter().enumerate() {
        let leading = &list[..list.len().min(GUESSES)];
        let new = |guess: &String| !guesses.contains(guess) && !leading.contains(guess);
        let waiting = lists[index + 1..].iter().filter(|later| later.iter().any(new)).count();
        let end = GUESSES.saturating_sub(waiting).max(guesses.len() + 1).min(GUESSES);
        for guess in list {
            if guesses.len() >= end {
                break;
            }
            if !guesses.contains(guess) {
                guesses.push(guess.clone());
            }
        }
    }
    guesses
}

/// `guess` capitalised like `word` when the word starts with a capital and the guess does not.
fn match_case(word: &str, guess: &str) -> String {
    let capital = word.chars().next().is_some_and(char::is_uppercase);
    let mut chars = guess.chars();
    match chars.next() {
        Some(first) if capital && first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => guess.to_owned(),
    }
}

/// How many letters must be added, removed, changed or swapped with a neighbour to turn `left`
/// into `right`.
fn distance(left: &str, right: &str) -> usize {
    let (left, right): (Vec<char>, Vec<char>) = (left.chars().collect(), right.chars().collect());
    let mut rows = vec![vec![0usize; right.len() + 1]; left.len() + 1];
    for (index, row) in rows.iter_mut().enumerate() {
        row[0] = index;
    }
    for (index, cell) in rows[0].iter_mut().enumerate() {
        *cell = index;
    }
    for i in 1..=left.len() {
        for j in 1..=right.len() {
            let cost = usize::from(left[i - 1] != right[j - 1]);
            let mut best = (rows[i - 1][j] + 1).min(rows[i][j - 1] + 1).min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && left[i - 1] == right[j - 2] && left[i - 2] == right[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[left.len()][right.len()]
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn english() -> Speller {
        Speller::new(vec![("en".to_owned(), catalog::bundled().unwrap())], Personal::default())
    }

    #[test]
    fn misspelled_words_are_found() {
        let text = "This sentense has a typo, and `cdoe` is code.";
        let found: Vec<&str> = english().misspelled(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["sentense"]);
    }

    #[test]
    fn guesses_include_the_word_meant() {
        assert!(english().guesses("sentense").iter().any(|guess| guess == "sentence"));
    }

    #[test]
    fn the_first_language_leads_and_the_others_keep_a_place() {
        let list = |name: &str, count: usize| (0..count).map(|index| format!("{name}{index}")).collect::<Vec<_>>();
        assert_eq!(merge(&[list("a", 9), list("b", 9)]), ["a0", "a1", "a2", "a3", "a4", "b0"]);
        assert_eq!(merge(&[list("a", 2), list("b", 9)]), ["a0", "a1", "b0", "b1", "b2", "b3"]);
        assert_eq!(merge(&[list("a", 9), list("a", 1)]).len(), GUESSES);
        assert_eq!(merge(&(0..8).map(|index| list(&format!("l{index}-"), 3)).collect::<Vec<_>>()).len(), GUESSES);
        assert!(merge(&[]).is_empty());
    }

    #[test]
    fn the_order_of_languages_decides_whose_guess_is_best() {
        let dictionary = |word: &str| Dictionary::new("SET UTF-8\nTRY abcdefghijklmnopqrstuvwxyz\n", &format!("1\n{word}\n")).unwrap();
        let speller =
            Speller::new(vec![("one".to_owned(), dictionary("house")), ("two".to_owned(), dictionary("mouse"))], Personal::default());
        assert_eq!(speller.guesses("wouse"), ["house", "mouse"]);
        speller.prioritize(&["two".to_owned(), "one".to_owned()]);
        assert_eq!(speller.languages(), ["two", "one"]);
        assert_eq!(speller.guesses("wouse"), ["mouse", "house"]);
        assert_eq!(speller.fix_all("wouse").as_deref(), Some("mouse"));
        assert!(speller.check("house") && speller.check("mouse"));
    }

    #[test]
    fn personal_words_are_accepted() {
        let speller = english();
        assert!(!speller.check("Kastalia"));
        speller.personal().add("Kastalia");
        assert!(speller.check("Kastalia"));
    }

    #[test]
    fn autocorrect_fixes_a_finished_word_one_letter_off() {
        let speller = english();
        let text = "the wrold ";
        assert_eq!(speller.autocorrect(text, text.len()), Some((4..9, "world".to_owned())));
        assert_eq!(speller.autocorrect("the wrold", 9), None, "a word still being typed stays");
        assert_eq!(speller.autocorrect("The world ", 10), None);
    }

    #[test]
    fn fix_all_keeps_capitals() {
        // Spellbook Ranks `eh` First for `Teh`; the Capital Is Carried Over All the Same.
        assert_eq!(english().fix_all("Teh wrold.").as_deref(), Some("Eh world."));
        assert_eq!(english().fix_all("All good here."), None);
    }

    #[test]
    fn distance_counts_swaps_once() {
        assert_eq!(distance("wrold", "world"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
    }
}
