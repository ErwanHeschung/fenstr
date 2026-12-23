//! Ordered list of terminals with an active index. Pure logic, no GPUI types.

#[derive(Debug)]
pub struct TerminalList<T> {
    items: Vec<T>,
    active: usize,
}

impl<T> TerminalList<T> {
    pub fn new(first: T) -> Self {
        Self {
            items: vec![first],
            active: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.items.get_mut(index)
    }

    pub fn position(&self, pred: impl Fn(&T) -> bool) -> Option<usize> {
        self.items.iter().position(pred)
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    /// `None` only when the list is empty.
    pub fn active(&self) -> Option<&T> {
        self.items.get(self.active)
    }

    /// The sidebar is shown once there is more than one terminal.
    pub fn sidebar_visible(&self) -> bool {
        self.items.len() >= 2
    }

    /// Appends a terminal and makes it active.
    pub fn push(&mut self, item: T) {
        self.items.push(item);
        self.active = self.items.len() - 1;
    }

    /// Returns `false` (and changes nothing) for an out-of-range index.
    pub fn activate(&mut self, index: usize) -> bool {
        if index < self.items.len() {
            self.active = index;
            true
        } else {
            false
        }
    }

    pub fn activate_next(&mut self) {
        if !self.items.is_empty() {
            self.active = (self.active + 1) % self.items.len();
        }
    }

    pub fn activate_prev(&mut self) {
        if !self.items.is_empty() {
            self.active = (self.active + self.items.len() - 1) % self.items.len();
        }
    }

    /// Removes a terminal. Closing the active one activates the terminal that takes its
    /// place (the next one), or the new last one if it was last.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if index >= self.items.len() {
            return None;
        }
        let item = self.items.remove(index);
        if index < self.active || (index == self.active && self.active == self.items.len()) {
            self.active = self.active.saturating_sub(1);
        }
        Some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> TerminalList<usize> {
        let mut l = TerminalList::new(0);
        for i in 1..n {
            l.push(i);
        }
        l
    }

    #[test]
    fn push_activates_new_terminal() {
        let l = list(3);
        assert_eq!(l.iter().count(), 3);
        assert_eq!(l.active(), Some(&2));
    }

    #[test]
    fn sidebar_needs_two_terminals() {
        assert!(!list(1).sidebar_visible());
        assert!(list(2).sidebar_visible());
    }

    #[test]
    fn next_and_prev_wrap() {
        let mut l = list(3);
        l.activate_next();
        assert_eq!(l.active(), Some(&0));
        l.activate_prev();
        assert_eq!(l.active(), Some(&2));
        l.activate_prev();
        assert_eq!(l.active(), Some(&1));
    }

    #[test]
    fn activate_rejects_out_of_range() {
        let mut l = list(2);
        assert!(!l.activate(5));
        assert_eq!(l.active_index(), 1);
        assert!(l.activate(0));
        assert_eq!(l.active(), Some(&0));
    }

    #[test]
    fn closing_active_moves_to_next() {
        let mut l = list(3);
        l.activate(1);
        assert_eq!(l.remove(1), Some(1));
        assert_eq!(l.active(), Some(&2));
    }

    #[test]
    fn closing_last_active_moves_to_previous() {
        let mut l = list(3);
        assert_eq!(l.remove(2), Some(2));
        assert_eq!(l.active(), Some(&1));
    }

    #[test]
    fn closing_before_active_keeps_same_terminal() {
        let mut l = list(3);
        l.activate(2);
        l.remove(0);
        assert_eq!(l.active(), Some(&2));
    }

    #[test]
    fn closing_after_active_keeps_same_terminal() {
        let mut l = list(3);
        l.activate(0);
        l.remove(2);
        assert_eq!(l.active(), Some(&0));
    }

    #[test]
    fn closing_everything_empties_the_list() {
        let mut l = list(1);
        assert_eq!(l.remove(0), Some(0));
        assert!(l.is_empty());
        assert_eq!(l.active(), None);
        assert_eq!(l.remove(0), None);
    }
}
