//! HTTP for the ad blockers, behind a trait so tests can replace the network.
//!
//! The Twitch [`Engine`](crate::twitch_adblock::Engine) and the filter-list
//! downloader ([`crate::blocklist::load`]) only reach the network through
//! [`HttpClient::send`]. In the app that is [`UreqClient`]; their tests pass
//! scripted fakes instead, so every path can be tested offline.
//!
//! (A Rust *trait* is like a Python abstract base class / `Protocol`: a set
//! of methods a type promises to implement. `dyn HttpClient` is "some type
//! that implements it", chosen at runtime.)

use std::time::Duration;

/// Every request gives up after this long (connect + response).
const TIMEOUT: Duration = Duration::from_secs(10);

/// HTTP method, with the body where the method has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method<'a> {
    /// `GET`, no body.
    Get,
    /// `POST` with this body.
    Post {
        /// The request body, sent as is.
        body: &'a str,
    },
}

/// One outgoing request. Everything is borrowed: building a request
/// allocates nothing. (`'a` is a *lifetime*: it says the request may not
/// outlive the strings it points to.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpRequest<'a> {
    /// Method and body.
    pub method: Method<'a>,
    /// Absolute URL.
    pub url: &'a str,
    /// Extra headers as `(name, value)` pairs.
    pub headers: &'a [(&'a str, &'a str)],
}

impl<'a> HttpRequest<'a> {
    /// A `GET` of `url` with these headers.
    ///
    /// # Arguments
    ///
    /// * `url` - Absolute URL.
    /// * `headers` - Extra `(name, value)` headers; may be empty.
    ///
    /// # Returns
    ///
    /// The request, ready for [`HttpClient::send`].
    pub fn get(url: &'a str, headers: &'a [(&'a str, &'a str)]) -> Self {
        Self {
            method: Method::Get,
            url,
            headers,
        }
    }
}

/// A response: any status (4xx/5xx are not errors) and the whole body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Raw body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The body as text. Playlists and JSON are UTF-8; invalid bytes are
    /// replaced with U+FFFD rather than failing.
    ///
    /// # Returns
    ///
    /// The body as a `String`, without copying when it is valid UTF-8.
    pub fn into_text(self) -> String {
        // `String::from_utf8` reuses the Vec's buffer (no copy). Only when it
        // fails is a cleaned-up copy made.
        String::from_utf8(self.body)
            .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
    }
}

/// The request never got a complete response (DNS, connect, TLS, timeout,
/// or a broken body). An HTTP error *status* is not an `HttpError`.
#[derive(Debug, thiserror::Error)]
#[error("HTTP request failed: {0}")]
pub struct HttpError(#[source] Box<dyn std::error::Error + Send + Sync>);

impl HttpError {
    /// Wrap any error (the transport's own, or a test's).
    ///
    /// # Arguments
    ///
    /// * `source` - The underlying error.
    ///
    /// # Returns
    ///
    /// The wrapped error.
    pub fn new(source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Box::new(source))
    }
}

/// Something that can perform HTTP requests. `Send + Sync` because the
/// engine shares one client between its worker threads.
pub trait HttpClient: Send + Sync {
    /// Perform `request` and read the whole response.
    ///
    /// # Arguments
    ///
    /// * `request` - What to send.
    ///
    /// # Returns
    ///
    /// The response, whatever its status.
    ///
    /// # Errors
    ///
    /// Returns [`HttpError`] when no complete response was received.
    fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError>;
}

/// The real client: a `ureq` agent with connection pooling and a 10 s
/// timeout.
#[derive(Debug, Clone)]
pub struct UreqClient {
    agent: ureq::Agent,
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::with_timeout(TIMEOUT)
    }
}

impl UreqClient {
    /// A client whose requests each give up after `timeout`.
    ///
    /// # Arguments
    ///
    /// * `timeout` - Limit for one whole request (connect + response).
    ///
    /// # Returns
    ///
    /// The client.
    pub fn with_timeout(timeout: Duration) -> Self {
        let config = ureq::Agent::config_builder()
            // Report 4xx/5xx as responses, like a browser's fetch().
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl HttpClient for UreqClient {
    fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        // GET and POST builders are different types in ureq (a POST one can
        // take a body), so each branch finishes its own request.
        let response = match request.method {
            Method::Get => with_headers(self.agent.get(request.url), request.headers).call(),
            Method::Post { body } => {
                with_headers(self.agent.post(request.url), request.headers).send(body)
            }
        }
        .map_err(HttpError::new)?;
        let status = response.status().as_u16();
        let body = response.into_body().read_to_vec().map_err(HttpError::new)?;
        Ok(HttpResponse { status, body })
    }
}

/// Add `headers` to a ureq request of either kind. (`<B>` is a generic type
/// parameter: this one function works for GET and POST builders alike.)
fn with_headers<B>(
    builder: ureq::RequestBuilder<B>,
    headers: &[(&str, &str)],
) -> ureq::RequestBuilder<B> {
    headers.iter().fold(builder, |builder, (name, value)| {
        builder.header(*name, *value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_utf8_or_replaced() {
        let ok = HttpResponse {
            status: 200,
            body: "#EXTM3U".into(),
        };
        assert_eq!(ok.into_text(), "#EXTM3U");
        let bad = HttpResponse {
            status: 200,
            body: vec![b'a', 0xFF, b'b'],
        };
        assert_eq!(bad.into_text(), "a\u{FFFD}b");
    }

    #[test]
    fn get_requests_borrow_their_parts() {
        let headers = [("User-Agent", "test")];
        let request = HttpRequest::get("https://example.invalid/", &headers);
        assert_eq!(request.method, Method::Get);
        assert_eq!(request.headers, &[("User-Agent", "test")]);
    }

    #[test]
    fn errors_keep_their_source() {
        let err = HttpError::new(std::io::Error::other("connection reset"));
        assert_eq!(err.to_string(), "HTTP request failed: connection reset");
        assert!(std::error::Error::source(&err).is_some());
    }
}
