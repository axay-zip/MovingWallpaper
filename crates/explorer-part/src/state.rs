//! Which taskbar rectangles a thread knows about, what each one had before
//! we changed it, and what a command means for each. Pure, so it is tested
//! without Explorer: `E` is the element and `O` its saved original value.

use engine::taskbar::{Command, Paint, Part, paint_for};

#[derive(Debug, Clone, PartialEq)]
pub struct Item<E, O> {
    pub handle: u64,
    pub element: E,
    pub part: Part,
    /// Saved before the first change; `None` while Windows' own value is showing.
    pub original: Option<O>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step<E, O> {
    /// Save the original first if `original` is `None`, then paint.
    Paint {
        handle: u64,
        element: E,
        paint: Paint,
        original: Option<O>,
    },
    /// Put the saved original back.
    Restore {
        handle: u64,
        element: E,
        original: O,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bars<E, O> {
    items: Vec<Item<E, O>>,
}

impl<E, O> Default for Bars<E, O> {
    fn default() -> Self {
        Bars { items: Vec::new() }
    }
}

impl<E: Clone, O: Clone> Bars<E, O> {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// False if the element is already known.
    pub fn add(&mut self, handle: u64, element: E, part: Part) -> bool {
        if self.items.iter().any(|i| i.handle == handle) {
            return false;
        }
        self.items.push(Item {
            handle,
            element,
            part,
            original: None,
        });
        true
    }

    /// The element left the tree; nothing to put back.
    pub fn remove(&mut self, handle: u64) {
        self.items.retain(|i| i.handle != handle);
    }

    /// What to do so every known element shows `command`.
    pub fn plan(&self, command: Command) -> Vec<Step<E, O>> {
        self.items.iter().filter_map(|i| step(i, command)).collect()
    }

    /// What to do for one element only (a newly found one).
    pub fn plan_one(&self, handle: u64, command: Command) -> Option<Step<E, O>> {
        self.items
            .iter()
            .find(|i| i.handle == handle)
            .and_then(|i| step(i, command))
    }

    /// Records the original saved for an element (`Some`) or that it was put back (`None`).
    pub fn set_original(&mut self, handle: u64, original: Option<O>) {
        if let Some(i) = self.items.iter_mut().find(|i| i.handle == handle) {
            i.original = original;
        }
    }

    /// How many elements show something other than Windows' own value.
    pub fn changed(&self) -> usize {
        self.items.iter().filter(|i| i.original.is_some()).count()
    }
}

fn step<E: Clone, O: Clone>(i: &Item<E, O>, command: Command) -> Option<Step<E, O>> {
    match (paint_for(i.part, command), &i.original) {
        (Some(paint), original) => Some(Step::Paint {
            handle: i.handle,
            element: i.element.clone(),
            paint,
            original: original.clone(),
        }),
        (None, Some(original)) => Some(Step::Restore {
            handle: i.handle,
            element: i.element.clone(),
            original: original.clone(),
        }),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::taskbar::Look;

    type B = Bars<&'static str, &'static str>;

    fn clear() -> Command {
        Command {
            look: Look::Clear,
            color: 0,
            line: false,
        }
    }

    fn two() -> B {
        let mut b = B::default();
        assert!(b.add(1, "fill", Part::Fill));
        assert!(b.add(2, "line", Part::Stroke));
        b
    }

    #[test]
    fn known_elements_are_not_added_twice() {
        let mut b = two();
        assert!(!b.add(1, "fill again", Part::Fill));
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn first_paint_asks_to_save_the_original() {
        let b = two();
        let steps = b.plan(clear());
        assert_eq!(
            steps,
            vec![
                Step::Paint {
                    handle: 1,
                    element: "fill",
                    paint: Paint::Solid(0),
                    original: None
                },
                Step::Paint {
                    handle: 2,
                    element: "line",
                    paint: Paint::Solid(0),
                    original: None
                },
            ]
        );
    }

    #[test]
    fn restore_puts_back_every_changed_element() {
        let mut b = two();
        b.set_original(1, Some("bar brush"));
        b.set_original(2, Some("line brush"));
        assert_eq!(b.changed(), 2);
        let steps = b.plan(Command::RESTORE);
        assert_eq!(
            steps,
            vec![
                Step::Restore {
                    handle: 1,
                    element: "fill",
                    original: "bar brush"
                },
                Step::Restore {
                    handle: 2,
                    element: "line",
                    original: "line brush"
                },
            ]
        );
        b.set_original(1, None);
        b.set_original(2, None);
        assert!(
            b.plan(Command::RESTORE).is_empty(),
            "nothing left to put back"
        );
    }

    #[test]
    fn line_kept_restores_only_the_line() {
        let mut b = two();
        b.set_original(1, Some("bar brush"));
        b.set_original(2, Some("line brush"));
        let keep_line = Command {
            line: true,
            ..clear()
        };
        let steps = b.plan(keep_line);
        assert!(matches!(
            steps.first(),
            Some(Step::Paint {
                handle: 1,
                original: Some("bar brush"),
                ..
            })
        ));
        assert!(matches!(
            steps.get(1),
            Some(Step::Restore { handle: 2, .. })
        ));
    }

    #[test]
    fn new_taskbar_gets_current_look() {
        let mut b = two();
        assert!(b.add(3, "second fill", Part::Fill));
        assert_eq!(
            b.plan_one(3, clear()),
            Some(Step::Paint {
                handle: 3,
                element: "second fill",
                paint: Paint::Solid(0),
                original: None
            })
        );
        assert_eq!(b.plan_one(3, Command::RESTORE), None);
        assert_eq!(b.plan_one(9, clear()), None);
    }

    #[test]
    fn removed_elements_are_forgotten() {
        let mut b = two();
        b.set_original(1, Some("bar brush"));
        b.remove(1);
        assert_eq!(b.len(), 1);
        assert_eq!(b.changed(), 0);
        assert!(b.plan(Command::RESTORE).is_empty());
    }
}
