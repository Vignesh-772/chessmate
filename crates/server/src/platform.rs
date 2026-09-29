//! One server, several apps.
//!
//! ChessMate and Carrom Guys share this process, its deploy and its TLS
//! certificate, and nothing else: each app has its own path prefix, its own
//! token audience and secret, and its own database. See ADR 0011.

use std::fmt;

/// Which app a request, a token or a database belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppId {
    Chess,
    Carrom,
}

impl AppId {
    pub const ALL: [AppId; 2] = [AppId::Chess, AppId::Carrom];

    /// The token audience and the path segment. One string for both, so a
    /// token's `aud` can be read against the URL it arrived on by eye.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            AppId::Chess => "chess",
            AppId::Carrom => "carrom",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|app| app.as_str() == value)
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Every app's routes on one router.
///
/// ChessMate keeps `/health`, `/v1/*` and `/chess/v1/*`; Carrom Guys lives
/// entirely under `/carrom/v1/*`. Carrom is optional so a deployment can run
/// chess alone.
pub fn router(
    chess: crate::api::AppState,
    carrom: Option<crate::carrom::CarromState>,
) -> axum::Router {
    let app = crate::api::router(chess);
    match carrom {
        Some(carrom) => app.nest("/carrom/v1", crate::carrom::api::router(carrom)),
        None => app,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_id_round_trips_through_its_audience_string() {
        for app in AppId::ALL {
            assert_eq!(
                AppId::parse(app.as_str()),
                Some(app),
                "{app} must parse back from the string its tokens carry"
            );
        }
        assert_eq!(
            AppId::parse("ludo"),
            None,
            "an app we do not serve is not guessed at"
        );
    }
}
