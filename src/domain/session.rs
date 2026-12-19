//! A session can be closed independently of all its tasks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: u64,
    pub owner: u32,
    pub closed: bool,
}
