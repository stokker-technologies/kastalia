/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a frame needs but must not wait for, such as a typeset formula or a decoded picture. A frame
// asks for it, draws something in its place, and is drawn again once a background thread has it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Answers worked out off the window's thread, kept by what they answer.
pub struct Later<K, V> {
    /// The answers, `None` while one is worked out, each with the frame that used it last.
    answers: RefCell<HashMap<K, (u64, Option<V>)>>,

    /// What frames asked for since the last [`Self::start`].
    wanted: RefCell<Vec<K>>,

    /// Counts how often the answers were dropped, so one asked for before that is not kept.
    generation: Cell<u64>,

    /// Counts frames.
    frame: Cell<u64>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<K, V> Default for Later<K, V> {
    fn default() -> Self {
        Self {
            answers: RefCell::default(),
            wanted: RefCell::default(),
            generation: Cell::default(),
            frame: Cell::default(),
        }
    }
}

impl<K: Clone + Eq + Hash + Send + 'static, V: Clone + Send + 'static> Later<K, V> {
    /// The answer for `key`; one not known yet is noted for [`Self::start`].
    pub fn get(&self, key: &K) -> Option<V> {
        if let Some((used, answer)) = self.answers.borrow_mut().get_mut(key) {
            *used = self.frame.get();
            return answer.clone();
        }
        self.answers.borrow_mut().insert(key.clone(), (self.frame.get(), None));
        self.wanted.borrow_mut().push(key.clone());
        None
    }

    /// Works out what frames asked for on a background thread with `work`, then draws the window
    /// again. `of` finds these answers in the outliner.
    pub fn start(&self, of: fn(&Outliner) -> &Self, work: impl Fn(&K) -> V + Send + 'static, cx: &mut Context<Outliner>) {
        let wanted = self.wanted.take();
        if wanted.is_empty() {
            return;
        }
        let generation = self.generation.get();
        let working = cx.background_spawn(async move { wanted.into_iter().map(|key| (work(&key), key)).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let answers = working.await;
            this.update(cx, |this, cx| {
                let later = of(this);
                if later.generation.get() == generation {
                    let used = later.frame.get();
                    later.answers.borrow_mut().extend(answers.into_iter().map(|(answer, key)| (key, (used, Some(answer)))));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Starts a frame. Once there are more than `limit` answers, those the last frame did not use are
    /// dropped and handed back.
    pub fn next_frame(&self, limit: usize) -> Vec<V> {
        let last = self.frame.replace(self.frame.get() + 1);
        let mut answers = self.answers.borrow_mut();
        if answers.len() <= limit {
            return Vec::new();
        }
        answers.extract_if(|_, (used, _)| *used < last).filter_map(|(_, (_, answer))| answer).collect()
    }

    /// Drops the answers for the keys `of` picks.
    pub fn forget(&self, of: impl Fn(&K) -> bool) {
        self.answers.borrow_mut().retain(|key, _| !of(key));
    }

    /// Drops every answer, handing them back; what is still shown is asked for again.
    pub fn clear(&self) -> Vec<V> {
        self.generation.set(self.generation.get() + 1);
        self.wanted.take();
        self.answers.take().into_values().filter_map(|(_, answer)| answer).collect()
    }

    /// Works out what was asked for at once, for tests without a window.
    #[cfg(test)]
    pub fn settle(&self, work: impl Fn(&K) -> V) {
        for key in self.wanted.take() {
            let answer = work(&key);
            self.answers.borrow_mut().insert(key, (self.frame.get(), Some(answer)));
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::Later;

    #[test]
    fn an_answer_is_worked_out_once_and_asked_for_again_after_a_clear() {
        let later: Later<u32, u32> = Later::default();
        assert_eq!((later.get(&2), later.get(&2)), (None, None));
        assert_eq!(later.wanted.borrow().len(), 1);
        later.settle(|key| key * 2);
        assert_eq!(later.get(&2), Some(4));
        later.forget(|key| *key == 2);
        assert_eq!(later.get(&2), None);
        later.settle(|key| key * 2);
        assert_eq!(later.clear(), [4]);
        assert_eq!(later.get(&2), None);
        assert_eq!(later.wanted.borrow().len(), 1);
    }

    #[test]
    fn past_the_limit_only_what_the_last_frame_used_stays() {
        let later: Later<u32, u32> = Later::default();
        for key in 0..4 {
            later.get(&key);
        }
        later.settle(|key| *key);
        assert!(later.next_frame(2).is_empty(), "the frame before used them all");
        later.get(&1);
        let mut dropped = later.next_frame(2);
        dropped.sort_unstable();
        assert_eq!(dropped, [0, 2, 3]);
        assert_eq!(later.get(&1), Some(1));
    }
}
