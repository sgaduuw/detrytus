//! What goes into the back end and what comes out, function by function,
//! for holding another back end to this one. Nothing is kept unless a
//! caller asks ([`watched`]).

use std::cell::RefCell;

/// A function the back end finished.
#[derive(Clone, Debug)]
pub struct Seen {
    pub name: String,
    pub results: usize,
    pub slots: i128,
    pub stack_params: bool,
    /// The body given to [`super::finish`].
    pub body: Vec<String>,
    pub code: Result<Vec<String>, String>,
    /// What came before that, in a function small ones are copied into.
    pub before: Option<Before>,
}

/// A function as code generation left it.
#[derive(Clone, Debug)]
pub struct Before {
    pub body: Vec<String>,
    /// How many copies of functions the program had before this one.
    pub copies: usize,
    /// How often the program calls it; `None` for one never copied.
    pub calls: Option<usize>,
    /// What [`super::inline_candidate`] says it costs.
    pub cost: Option<usize>,
}

thread_local! {
    static SEEN: RefCell<Option<Vec<Seen>>> = const { RefCell::new(None) };
}

/// What `f` gives, and the functions finished on this thread meanwhile.
pub fn watched<R>(f: impl FnOnce() -> R) -> (R, Vec<Seen>) {
    SEEN.set(Some(Vec::new()));
    let r = f();
    (r, SEEN.take().unwrap_or_default())
}

/// Whether anything is kept: whoever copies a body for it asks first.
pub fn on() -> bool {
    SEEN.with_borrow(Option::is_some)
}

pub(super) fn see(s: Seen) {
    SEEN.with_borrow_mut(|all| {
        if let Some(all) = all {
            all.push(s);
        }
    });
}

/// What the function finished last was before.
pub fn came_from(b: Before) {
    SEEN.with_borrow_mut(|all| {
        if let Some(last) = all.as_mut().and_then(|all| all.last_mut()) {
            last.before = Some(b);
        }
    });
}
