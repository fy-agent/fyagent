//! One bounded HTTPS POST. An OAuth refresh credential is single-use.
//! No automatic retry or redirect may forward it a second time.
use chrono::{DateTime, Utc};
use reqwest::{header, Response, StatusCode};
use std::time::Duration;

pub(crate) enum SendFailure {
    NotSent,
    Unknown,
    RateLimited(i64),
}

pub(crate) fn retry_at(value: Option<&str>, now: i64) -> i64 {
    let value = value.unwrap_or("").trim();
    if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
        return now.saturating_add(value.parse::<i64>().unwrap_or(i64::MAX).max(1));
    }
    DateTime::parse_from_rfc2822(value)
        .map(|d| d.timestamp().max(now.saturating_add(1)))
        .unwrap_or_else(|_| now.saturating_add(60))
}

pub(crate) async fn post(
    endpoint: &str,
    user_agent: &str,
    form: &[(&str, &str)],
) -> Result<Response, SendFailure> {
    let url = reqwest::Url::parse(endpoint).map_err(|_| SendFailure::NotSent)?;
    let secure = url.scheme() == "https";
    #[cfg(test)]
    let secure = secure || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
    if !secure || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()
    {
        return Err(SendFailure::NotSent);
    }
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never());
    let client = crate::proxy::http_client::apply_installer_proxy(builder)
        .map_err(|_| SendFailure::NotSent)?
        .build()
        .map_err(|_| SendFailure::NotSent)?;
    let response = client
        .post(url)
        .header(header::USER_AGENT, user_agent)
        .form(form)
        .send()
        .await
        .map_err(|e| {
            if e.is_connect() || e.is_builder() {
                SendFailure::NotSent
            } else {
                SendFailure::Unknown
            }
        })?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let value = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok());
        return Err(SendFailure::RateLimited(retry_at(
            value,
            Utc::now().timestamp(),
        )));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_respects_server_retry_floor_and_overflow() {
        assert_eq!(retry_at(Some("120"), 58), 178);
        assert_eq!(retry_at(Some("Thu, 01 Jan 1970 00:03:00 GMT"), 58), 180);
        assert_eq!(retry_at(Some("9999999999999999999999"), 58), i64::MAX);
        assert_eq!(retry_at(None, 58), 118);
    }
}
