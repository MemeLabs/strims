// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Where the open threads are: among the pane's gems, or mini chats.

/// The open topics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topics<T> {
    main: Vec<T>,
    active: Option<T>,
    /// The mini chats, the newest first.
    mini: Vec<T>,
    /// How many mini chats there is room for.
    capacity: usize,
}

impl<T> Default for Topics<T> {
    fn default() -> Topics<T> {
        Topics {
            main: Vec::new(),
            active: None,
            mini: Vec::new(),
            capacity: 0,
        }
    }
}

impl<T: Clone + PartialEq> Topics<T> {
    pub fn main(&self) -> &[T] {
        &self.main
    }

    pub fn active(&self) -> Option<&T> {
        self.active.as_ref()
    }

    pub fn mini(&self) -> &[T] {
        &self.mini
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Adds a gem, or shows it if it is there. A mini chat stays one.
    pub fn open(&mut self, topic: T) {
        if self.mini.contains(&topic) {
            return;
        }
        if !self.main.contains(&topic) {
            self.main.push(topic.clone());
        }
        self.active = Some(topic);
    }

    pub fn close(&mut self, topic: &T) {
        self.take_main(topic);
        self.mini.retain(|t| t != topic);
    }

    /// Makes a gem the newest mini chat.
    pub fn pop_out(&mut self, topic: &T) {
        if self.capacity == 0 || !self.take_main(topic) {
            return;
        }
        self.mini.insert(0, topic.clone());
        self.fit();
    }

    /// Makes a mini chat the last gem, and shows it.
    pub fn put_back(&mut self, topic: &T) {
        if let Some(at) = self.mini.iter().position(|t| t == topic) {
            let topic = self.mini.remove(at);
            self.main.push(topic.clone());
            self.active = Some(topic);
        }
    }

    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        self.fit();
    }

    /// The oldest mini chats without room become the last gems.
    fn fit(&mut self) {
        let keep = self.mini.len().min(self.capacity);
        self.main.extend(self.mini.drain(keep..));
        if self.active.is_none() {
            self.active = self.main.first().cloned();
        }
    }

    /// Takes a gem away. The next is shown in its place, else the one
    /// before.
    fn take_main(&mut self, topic: &T) -> bool {
        let Some(at) = self.main.iter().position(|t| t == topic) else {
            return false;
        };
        self.main.remove(at);
        if self.active.as_ref() == Some(topic) {
            self.active = self.main.get(at).or(self.main.last()).cloned();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topics(main: &str, capacity: usize) -> Topics<char> {
        let mut t = Topics::default();
        t.set_capacity(capacity);
        main.chars().for_each(|c| t.open(c));
        t
    }

    fn state(t: &Topics<char>) -> (String, Option<char>, String) {
        (
            t.main().iter().collect(),
            t.active().copied(),
            t.mini().iter().collect(),
        )
    }

    #[test]
    fn the_next_gem_shows_once_one_is_gone() {
        let mut t = topics("abc", 2);
        t.open('b');
        t.pop_out(&'b');
        assert_eq!(state(&t), ("ac".into(), Some('c'), "b".into()));
        t.close(&'c');
        assert_eq!(state(&t), ("a".into(), Some('a'), "b".into()));
        t.pop_out(&'a');
        assert_eq!(state(&t), (String::new(), None, "ab".into()));
        t.close(&'b');
        assert_eq!(state(&t), (String::new(), None, "a".into()));
    }

    #[test]
    fn the_oldest_mini_chats_go_back_to_the_end() {
        let mut t = topics("abcd", 2);
        for c in "abc".chars() {
            t.pop_out(&c);
        }
        assert_eq!(state(&t), ("da".into(), Some('d'), "cb".into()));
        t.set_capacity(0);
        assert_eq!(state(&t), ("dacb".into(), Some('d'), String::new()));
        t.pop_out(&'d');
        assert_eq!(t.mini(), [], "there is no room");
    }

    #[test]
    fn what_comes_back_shows_when_nothing_else_does() {
        let mut t = topics("ab", 1);
        t.pop_out(&'a');
        t.pop_out(&'b');
        assert_eq!(state(&t), ("a".into(), Some('a'), "b".into()));
    }

    #[test]
    fn a_mini_chat_returns_last_and_shown() {
        let mut t = topics("abc", 2);
        t.pop_out(&'a');
        t.open('a');
        assert_eq!(t.mini(), ['a'], "opening it leaves it where it is");
        t.put_back(&'a');
        assert_eq!(state(&t), ("bca".into(), Some('a'), String::new()));
    }
}
