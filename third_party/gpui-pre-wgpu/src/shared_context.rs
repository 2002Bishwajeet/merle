//! How long the GPU context that every window shares lives.
//!
//! Merle's addition to gpui-pre-wgpu (see `third_party/README.md`). Cargo also builds this file on its
//! own as a test target: the published crate's unit tests need fonts it doesn't ship.

use std::cell::RefCell;

/// Drops the shared context once no window is open, which hands the driver's memory back. The next
/// window's renderer makes a new one. Call it after the closed window's renderer is gone: a surface
/// must not outlive its instance.
pub fn release_unused_context<C>(context: &RefCell<Option<C>>, open_windows: usize) {
    if open_windows == 0 {
        drop(context.take());
    }
}

#[cfg(test)]
mod tests {
    use std::rc::{Rc, Weak};

    use super::*;

    /// Stands in for the platform client: the windows it has open and the context they share.
    #[derive(Default)]
    struct Client {
        context: RefCell<Option<Rc<()>>>,
        windows: Vec<Rc<()>>,
    }

    impl Client {
        fn open(&mut self) -> Weak<()> {
            let context = Rc::clone(self.context.borrow_mut().get_or_insert_default());
            let device = Rc::downgrade(&context);
            self.windows.push(context);
            device
        }

        fn close(&mut self) {
            self.windows.pop();
            release_unused_context(&self.context, self.windows.len());
        }
    }

    #[test]
    fn windows_share_one_context_until_the_last_closes() {
        let mut client = Client::default();
        let first = client.open();
        let second = client.open();
        assert!(first.ptr_eq(&second));
        client.close();
        assert!(first.upgrade().is_some());
        client.close();
        assert!(first.upgrade().is_none());
    }

    #[test]
    fn the_next_window_makes_a_new_context() {
        let mut client = Client::default();
        let closed = client.open();
        client.close();
        let reopened = client.open();
        assert!(closed.upgrade().is_none());
        assert!(reopened.upgrade().is_some());
    }
}
