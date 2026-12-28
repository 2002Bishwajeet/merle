/// What the user answers an invitation to a meeting with (RFC 5545 §3.2.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attendance {
    Accepted,
    Tentative,
    Declined,
}
