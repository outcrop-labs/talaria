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

/// A transport failure as a sentence — pure: a timeout (reqwest's
/// `is_timeout`, whether it struck while sending or while reading the body)
/// named as one, anything else as reqwest says it.
pub fn transport_error(is_timeout: bool, said: String, timeout_ms: u64) -> String {
    if is_timeout {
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
                let res = req
                    .send()
                    .await
                    .map_err(|e| transport_error(e.is_timeout(), e.to_string(), timeout_ms))?;
                let status = res.status().as_u16();
                let text = res
                    .text()
                    .await
                    .map_err(|e| transport_error(e.is_timeout(), e.to_string(), timeout_ms))?;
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
            transport_error(true, reqwest_said.clone(), 4000),
            "No answer within 4000 ms (the timeout)."
        );
        assert_eq!(
            transport_error(false, reqwest_said.clone(), 4000),
            reqwest_said
        );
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
