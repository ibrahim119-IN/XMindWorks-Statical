// Check for a newer published release.
//
// TYREX CAD has no public release channel, so the check never reaches the
// network: the inherited upstream GitHub release check is off (Ibrahim,
// 2026-10-11). The message flow stays so a TYREX release channel can report
// through it later.

pub const RELEASES_PAGE: &str =
    "https://github.com/HakanSeven12/OpenCADStudio/releases/latest";

/// What `check_for_update` reports when a newer release exists.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    /// `tag_name` with the leading `v` stripped (e.g. `0.3.7`).
    pub version: String,
    /// Release notes / markdown body from the release. May be empty when the
    /// release was published without notes.
    pub body: String,
}

/// No release channel: never reports an update and makes no network request.
pub async fn check_for_update() -> Option<UpdateInfo> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;

    // The startup check must not offer the upstream release.
    #[test]
    fn the_update_check_reports_nothing() {
        let mut check = std::pin::pin!(check_for_update());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(matches!(
            check.as_mut().poll(&mut context),
            std::task::Poll::Ready(None)
        ));
    }
}
