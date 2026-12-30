//! The `uid` helper the tests of every crate share: each includes this file by path.

use crate::Uid;

pub fn uid(n: u32) -> Uid {
    Uid::new(n).unwrap()
}
