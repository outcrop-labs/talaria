use std::sync::Arc;

use futures_util::future::BoxFuture;
use serde_json::Value;

/// The injected HTTP edge: (method, url, body, headers, timeout_ms) →
/// (status, body text). Strings back, not parsed JSON — two of the three
/// clients need the raw text for their error sentences, and one (qdrant's
/// upsert) quotes it verbatim.
pub type HttpFetch = Arc<
    dyn Fn(
            &str,
            &str,
            Option<&Value>,
            &[(&str, &str)],
            u64,
        ) -> BoxFuture<'static, Result<(u16, String), String>>
        + Send
        + Sync,
>;

/// THE SENTENCE A REQUEST PAST ITS BUDGET FAILS WITH, in the caller's own
/// terms: the budget it set. reqwest says "error sending request for url
/// (…)", which reads as an address that could not be reached — when the
/// address answered the connection and simply took longer than it was given.
pub fn timed_out(timeout_ms: u64) -> String {
    format!("No answer within {timeout_ms} ms (the timeout).")
}

/// Is this transport error `timed_out`'s sentence? A caller that words its
/// own failures (the decision port's "could not be reached") leaves this one
/// as it is.
pub fn is_timed_out(err: &str) -> bool {
    err.starts_with("No answer within ") && err.ends_with(" ms (the timeout).")
}

/// A transport failure as a sentence — pure: the caller's budget running out
/// (reqwest's `is_timeout`, whether it struck while sending or while reading
/// the body) named as one, anything else as reqwest says it.
///
/// A CONNECT TIMEOUT IS NOT THE BUDGET. The shared client bounds the connect
/// phase on its own (`talaria_gateway::provider::http`, 10 s), and reqwest
/// flags that as a timeout too (`is_timeout` and `is_connect` both). A host
/// that never took the connection could not be reached; naming the budget
/// would say "No answer within 30000 ms" ten seconds in. When the budget
/// itself runs out mid-connect, reqwest's error is the request's own timeout
/// (not a connect error), and that one is the budget.
pub fn transport_error(
    is_timeout: bool,
    is_connect: bool,
    said: String,
    timeout_ms: u64,
) -> String {
    if is_timeout && !is_connect {
        timed_out(timeout_ms)
    } else {
        said
    }
}

/// The real edge: reqwest, per-call timeout (each client carries its own
/// budget — 30s for qdrant/embed writes, 15s for rerank, 5s for the
/// embed info probe — and the timeout is the caller's parameter, not the
/// client's). `content-type` is set only when a body is present — a GET
/// never sends the header.
pub fn real_http() -> HttpFetch {
    Arc::new(
        |method: &str,
         url: &str,
         body: Option<&Value>,
         headers: &[(&str, &str)],
         timeout_ms: u64| {
            let method = method.to_string();
            let url = url.to_string();
            let headers: Vec<(String, String)> = headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let payload =
                body.map(|b| serde_json::to_string(b).expect("the request body is plain data"));
            Box::pin(async move {
                let method: reqwest::Method =
                    method.parse().map_err(|e| format!("bad method: {e}"))?;
                let mut req = talaria_gateway::provider::http()
                    .request(method, &url)
                    .timeout(std::time::Duration::from_millis(timeout_ms));
                for (k, v) in &headers {
                    req = req.header(k.as_str(), v.as_str());
                }
                if let Some(p) = payload {
                    req = req.header("content-type", "application/json").body(p);
                }
                let res = req.send().await.map_err(|e| {
                    transport_error(e.is_timeout(), e.is_connect(), e.to_string(), timeout_ms)
                })?;
                let status = res.status().as_u16();
                let text = res.text().await.map_err(|e| {
                    transport_error(e.is_timeout(), e.is_connect(), e.to_string(), timeout_ms)
                })?;
                Ok((status, text))
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeout_is_named_in_the_budgets_terms_and_anything_else_is_reqwests() {
        let reqwest_said =
            "error sending request for url (http://10.0.0.5:11434/v1/systemone)".to_string();
        assert_eq!(
            transport_error(true, false, reqwest_said.clone(), 4000),
            "No answer within 4000 ms (the timeout)."
        );
        assert_eq!(
            transport_error(false, false, reqwest_said.clone(), 4000),
            reqwest_said
        );
        // A refused connection is a connect error and no timeout: as said.
        assert_eq!(
            transport_error(false, true, reqwest_said.clone(), 4000),
            reqwest_said
        );
    }

    #[test]
    fn a_connect_that_timed_out_is_unreachable_not_the_budget() {
        // The shared client's 10 s connect timeout sets both flags; a budget
        // of 30 s did not run out, so it is not named.
        let reqwest_said =
            "error sending request for url (http://10.0.0.5:11434/v1/systemone)".to_string();
        assert_eq!(
            transport_error(true, true, reqwest_said.clone(), 30_000),
            reqwest_said
        );
        assert!(!is_timed_out(&transport_error(
            true,
            true,
            reqwest_said,
            30_000
        )));
    }

    #[test]
    fn a_timeout_sentence_is_told_apart_from_every_other_failure() {
        for ms in [250, 4000, 60_000] {
            assert!(is_timed_out(&timed_out(ms)), "{ms}");
        }
        for other in [
            "error sending request for url (http://h/)",
            "error trying to connect: dns error",
            "bad method: x",
            "",
        ] {
            assert!(!is_timed_out(other), "{other}");
        }
    }
}
