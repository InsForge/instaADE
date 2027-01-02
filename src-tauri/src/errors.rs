//! Errors the UI can act on: a kind to branch on and a message to show.

use serde::Serialize;

use crate::api;
use crate::auth;
use crate::sandbox::SandboxError;

/// What the app shows when a request got no answer from instabox (`api::Error::is_network`),
/// in place of reqwest's text.
pub const NO_CONNECTION: &str = "Can't reach instabox. Check your connection.";

/// Whether `e`, or an error it wraps, got no answer from a server: an API call with no
/// answer (`api::Error::is_network`), alone or in a `SandboxError`, or a request of the app's
/// own that could not be sent or read. An answer with an HTTP status is never one.
pub fn is_network(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<api::Error>()
            .is_some_and(api::Error::is_network)
            || matches!(c.downcast_ref::<SandboxError>(), Some(SandboxError::Api(a)) if a.is_network())
            || c.downcast_ref::<reqwest::Error>().is_some_and(|r| {
                r.status().is_none()
                    && (r.is_connect() || r.is_timeout() || r.is_request() || r.is_body())
            })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    /// The free plan's one sandbox exists. Offer Connect on it.
    FreeLimit,
    /// `minutes` says how long.
    Cooldown,
    /// The ADE is busy on the sandbox. The UI knows it as `t3Busy`.
    #[serde(rename = "t3Busy")]
    AdeBusy,
    /// The user's own T3 runs there. Connecting again adds a second one.
    OwnT3,
    Setup,
    SignedOut,
    Timeout,
    /// The Mac is stopped, or the sandbox waits in line for a free Mac or GPU.
    MacPower,
    /// An API error; `code` is the API's error code.
    Api,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorView {
    pub kind: ErrorKind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl ErrorView {
    fn new(kind: ErrorKind, message: String) -> Self {
        ErrorView {
            kind,
            message,
            minutes: None,
            code: None,
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Other, message.into())
    }

    /// A request that got no answer from instabox: `NO_CONNECTION`, never reqwest's text.
    pub fn no_connection() -> Self {
        ErrorView {
            code: Some("network".into()),
            ..Self::new(ErrorKind::Api, NO_CONNECTION.into())
        }
    }

    /// An error of `anyhow` for the screen: `no_connection` when it got no answer
    /// (`is_network`), else its whole chain.
    pub fn from_anyhow(e: &anyhow::Error) -> Self {
        if is_network(e) {
            Self::no_connection()
        } else {
            Self::other(format!("{e:#}"))
        }
    }

    pub fn from_auth(e: &auth::Error) -> Self {
        match e {
            auth::Error::Api(a) => ErrorView::from(a.clone()),
            other => ErrorView::other(other.to_string()),
        }
    }
}

impl From<api::Error> for ErrorView {
    fn from(e: api::Error) -> Self {
        if e.is_network() {
            return ErrorView::no_connection();
        }
        let kind = if e.status == 401 || e.code == "unauthenticated" {
            ErrorKind::SignedOut
        } else {
            ErrorKind::Api
        };
        ErrorView {
            kind,
            message: e.message,
            minutes: None,
            code: Some(e.code),
        }
    }
}

impl From<SandboxError> for ErrorView {
    fn from(e: SandboxError) -> Self {
        let message = e.to_string();
        match e {
            SandboxError::FreeLimit => ErrorView::new(ErrorKind::FreeLimit, message),
            SandboxError::Cooldown { minutes } => ErrorView {
                minutes: Some(minutes),
                ..ErrorView::new(ErrorKind::Cooldown, message)
            },
            SandboxError::AdeBusy(_) => ErrorView::new(ErrorKind::AdeBusy, message),
            SandboxError::OwnT3 => ErrorView::new(ErrorKind::OwnT3, message),
            SandboxError::Setup { .. } => ErrorView::new(ErrorKind::Setup, message),
            SandboxError::Timeout => ErrorView::new(ErrorKind::Timeout, message),
            SandboxError::MacStopped | SandboxError::InLine => {
                ErrorView::new(ErrorKind::MacPower, message)
            }
            SandboxError::FixedOnFree
            | SandboxError::NewerThanDesktop(_)
            | SandboxError::NoReinstall(_)
            | SandboxError::NotOn(..) => ErrorView::other(message),
            SandboxError::Api(a) => ErrorView::from(a),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ade::Ade;

    fn api_err(status: u16, code: &str) -> api::Error {
        api::Error {
            status,
            code: code.into(),
            message: "msg".into(),
            retryable: false,
            retry_after: None,
        }
    }

    #[test]
    fn sandbox_errors_map_to_kinds() {
        let v = ErrorView::from(SandboxError::FreeLimit);
        assert_eq!(v.kind, ErrorKind::FreeLimit);
        assert_eq!(v.message, "The free plan has one sandbox");

        let v = ErrorView::from(SandboxError::Cooldown { minutes: 12 });
        assert_eq!((v.kind, v.minutes), (ErrorKind::Cooldown, Some(12)));
        assert_eq!(v.message, "Cooling down, ready in about 12 min");

        assert_eq!(
            ErrorView::from(SandboxError::AdeBusy(Ade::T3)).kind,
            ErrorKind::AdeBusy
        );
        let v = ErrorView::from(SandboxError::Setup {
            ade: Ade::T3,
            stderr_tail: "boom".into(),
        });
        assert_eq!(v.kind, ErrorKind::Setup);
        assert!(v.message.contains("boom"));
        assert_eq!(
            ErrorView::from(SandboxError::Timeout).kind,
            ErrorKind::Timeout
        );
        assert_eq!(
            ErrorView::from(SandboxError::FixedOnFree).kind,
            ErrorKind::Other
        );
    }

    #[test]
    fn api_errors_carry_their_code_and_401_is_signed_out() {
        let v = ErrorView::from(SandboxError::Api(api_err(422, "bad_spec")));
        assert_eq!(v.kind, ErrorKind::Api);
        assert_eq!(v.code.as_deref(), Some("bad_spec"));
        assert_eq!(
            ErrorView::from(api_err(401, "http_401")).kind,
            ErrorKind::SignedOut
        );
        assert_eq!(
            ErrorView::from(api_err(0, "unauthenticated")).kind,
            ErrorKind::SignedOut
        );
        assert_eq!(
            ErrorView::from_auth(&auth::Error::Expired).kind,
            ErrorKind::Other
        );
    }

    fn no_answer() -> api::Error {
        api::Error {
            status: 0,
            code: "network".into(),
            message: "error sending request for url (https://api.instabox.sh/v1/me)".into(),
            retryable: true,
            retry_after: None,
        }
    }

    #[test]
    fn no_answer_shows_plain_text_and_keeps_the_network_code() {
        for v in [
            ErrorView::from(no_answer()),
            ErrorView::from(SandboxError::Api(no_answer())),
            ErrorView::from_auth(&auth::Error::Api(no_answer())),
        ] {
            assert_eq!(v, ErrorView::no_connection());
            assert_eq!(v.message, "Can't reach instabox. Check your connection.");
            assert_eq!(
                (v.kind, v.code.as_deref()),
                (ErrorKind::Api, Some("network"))
            );
        }
        // An answer from the server keeps its own message.
        assert_eq!(ErrorView::from(api_err(503, "http_503")).message, "msg");
    }

    #[tokio::test]
    async fn anyhow_errors_with_no_answer_anywhere_in_the_chain_show_plain_text() {
        let wrapped = anyhow::Error::new(no_answer()).context("Could not forward port 1455");
        assert_eq!(ErrorView::from_anyhow(&wrapped), ErrorView::no_connection());
        // A wake that got no answer, as an agent sign-in's `ensure_running(..)?` passes it on.
        let woke = anyhow::Error::new(SandboxError::Api(no_answer()));
        assert_eq!(ErrorView::from_anyhow(&woke), ErrorView::no_connection());
        assert_eq!(
            SandboxError::Api(no_answer()).to_string(),
            NO_CONNECTION,
            "its text for people, as the T3 proxy passes it to T3 Code"
        );
        assert_eq!(SandboxError::Api(api_err(409, "c")).to_string(), "msg");

        // A request of the app's own, to a closed local port.
        let sent = reqwest::get("http://127.0.0.1:9/").await.unwrap_err();
        let wrapped = anyhow::Error::new(sent).context("T3 on the sandbox");
        assert!(is_network(&wrapped));
        assert_eq!(ErrorView::from_anyhow(&wrapped), ErrorView::no_connection());

        // Not network failures: an answer with a status, a request that was never built,
        // and plain text.
        let answered = anyhow::Error::new(api_err(500, "http_500")).context("ctx");
        assert_eq!(
            ErrorView::from_anyhow(&answered),
            ErrorView::other("ctx: http_500 (500): msg")
        );
        let unbuilt = reqwest::Client::new().get("not a url").build().unwrap_err();
        assert!(!is_network(&anyhow::Error::new(unbuilt)));
        let plain = anyhow::anyhow!("This login has no local callback");
        assert_eq!(
            ErrorView::from_anyhow(&plain),
            ErrorView::other("This login has no local callback")
        );
    }

    #[test]
    fn json_is_camel_case_and_omits_empty_fields() {
        let v = serde_json::to_value(ErrorView::from(SandboxError::AdeBusy(Ade::T3))).unwrap();
        assert_eq!(v["kind"], "t3Busy");
        assert!(v.get("minutes").is_none() && v.get("code").is_none());
        let v = serde_json::to_value(ErrorView::from(SandboxError::FreeLimit)).unwrap();
        assert_eq!(v["kind"], "freeLimit");
        let v =
            serde_json::to_value(ErrorView::from(SandboxError::Cooldown { minutes: 3 })).unwrap();
        assert_eq!(v["minutes"], 3);
    }
}
