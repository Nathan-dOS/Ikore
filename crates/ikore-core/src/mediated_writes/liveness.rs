//! A failed handshake is never evidence of death. Only a positive exit
//! notification or acquisition of an exclusive lease proves the old lease ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liveness {
    Alive,
    ProvenDead,
    Unknown,
}
impl Liveness {
    pub fn owner(confirmed_response: bool, confirmed_exit: bool) -> Self {
        match (confirmed_response, confirmed_exit) {
            (true, false) => Self::Alive,
            (false, true) => Self::ProvenDead,
            _ => Self::Unknown,
        }
    }
    pub fn pipe(authenticated: bool, revoked: bool) -> Self {
        Self::owner(authenticated, revoked)
    }
    pub(crate) fn failed_lock(e: &std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::WouldBlock
            || e.raw_os_error() == fs2::lock_contended_error().raw_os_error()
        {
            Self::Alive
        } else {
            Self::Unknown
        }
    }
    pub(crate) fn lock(outcome: &std::io::Result<()>) -> Self {
        match outcome {
            Ok(()) => Self::ProvenDead,
            Err(e) => Self::failed_lock(e),
        }
    }
    pub fn permits_cleanup(self) -> bool {
        self == Self::ProvenDead
    }
}
#[cfg(test)]
mod tests {
    use super::Liveness::{self, *};
    #[test]
    fn owner_probe() {
        assert_eq!(Liveness::owner(false, false), Unknown);
        assert_eq!(Liveness::owner(true, false), Alive);
        assert_eq!(Liveness::owner(false, true), ProvenDead);
    }
    #[test]
    fn pipe_probe() {
        assert_eq!(Liveness::pipe(false, false), Unknown);
        assert_eq!(Liveness::pipe(true, false), Alive);
        assert_eq!(Liveness::pipe(false, true), ProvenDead);
    }
    #[test]
    fn app_lock_probe() {
        use std::io::ErrorKind;
        assert_eq!(Liveness::lock(&Err(ErrorKind::WouldBlock.into())), Alive);
        assert_eq!(Liveness::lock(&Ok(())), ProvenDead);
        assert_eq!(
            Liveness::lock(&Err(ErrorKind::PermissionDenied.into())),
            Unknown
        );
    }
    #[test]
    fn cleanup_requires_proof() {
        assert!(!Alive.permits_cleanup() && !Unknown.permits_cleanup());
        assert!(ProvenDead.permits_cleanup());
    }
}
