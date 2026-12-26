//! The buffers that carry a frame's data to the GPU, kept between frames and shared by all windows.
//!
//! Merle's change to gpui-pre-apple (see `third_party/README.md`): the pool lives as long as the
//! app, so a closed window's buffers are let go. Cargo also builds this file on its own as a test
//! target, because the crate itself is empty on Linux, where our tests run.

const FIRST_SIZE: usize = 2 * 1024 * 1024;

pub struct BufferPool<B> {
    /// The size in bytes to make a buffer with.
    pub(crate) buffer_size: usize,
    /// Buffers may come back only while this is what it was when they were made. Every reset raises it.
    pub(crate) generation: usize,
    free: Vec<B>,
}

impl<B> Default for BufferPool<B> {
    fn default() -> Self {
        Self {
            buffer_size: FIRST_SIZE,
            generation: 0,
            free: Vec::new(),
        }
    }
}

impl<B> BufferPool<B> {
    pub fn take(&mut self) -> Option<B> {
        self.free.pop()
    }

    /// Keeps `buffer` for a later frame, unless the pool was reset since `generation`.
    pub fn release(&mut self, buffer: B, generation: usize) {
        if generation == self.generation {
            self.free.push(buffer);
        }
    }

    /// Drops the free buffers now, and those in use once their frames are done.
    pub fn reset(&mut self, buffer_size: usize) {
        self.buffer_size = buffer_size;
        self.generation += 1;
        self.free = Vec::new();
    }

    /// Drops every buffer when a window closes. Other windows make new ones with their next frame.
    pub fn window_closed(&mut self) {
        self.reset(FIRST_SIZE);
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn closing_a_window_drops_every_free_buffer() {
        let mut pool = BufferPool::default();
        let buffer = Rc::new(());
        for _ in 0..3 {
            pool.release(buffer.clone(), pool.generation);
        }
        pool.window_closed();
        assert_eq!(Rc::strong_count(&buffer), 1);
        assert!(pool.take().is_none());
    }

    #[test]
    fn a_buffer_a_frame_was_using_at_closing_is_dropped_too() {
        let mut pool = BufferPool::default();
        let buffer = Rc::new(());
        let taken_in = pool.generation;
        pool.window_closed();
        pool.release(buffer.clone(), taken_in);
        assert_eq!(Rc::strong_count(&buffer), 1);
    }

    #[test]
    fn a_buffer_is_used_again_by_later_frames() {
        let mut pool = BufferPool::default();
        pool.release('a', pool.generation);
        assert_eq!([pool.take(), pool.take()], [Some('a'), None]);
    }

    #[test]
    fn a_window_opened_after_a_heavy_one_starts_small_again() {
        let mut pool = BufferPool::<()>::default();
        let first = pool.buffer_size;
        pool.reset(4 * first);
        let grown = pool.buffer_size;
        pool.window_closed();
        assert_eq!([grown, pool.buffer_size], [4 * first, first]);
    }
}
