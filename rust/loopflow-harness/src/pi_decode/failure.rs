use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Failure {
    CredentialInvalidated,
    SignedOut,
    UsageLimit,
    ModelUnavailable,
    Capacity,
    RateLimit,
    Unavailable,
    Transport,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::CredentialInvalidated => "provider_credential_invalidated",
            Self::SignedOut => "pi_signed_out",
            Self::UsageLimit => "provider_usage_limit",
            Self::ModelUnavailable => "provider_model_unavailable",
            Self::Capacity => "provider_capacity",
            Self::RateLimit => "provider_rate_limit",
            Self::Unavailable => "provider_unavailable",
            Self::Transport => "provider_transport",
        }
    }
}

/// Only Pi's failure fields and startup diagnostics belong here. Keep clues on
/// one line together and prefer a refusal over a secondary transport error.
pub fn classify(message: &str) -> Option<Failure> {
    message
        .lines()
        .filter_map(|line| classify_line(&line.trim().to_ascii_lowercase()))
        .min()
}

fn classify_line(line: &str) -> Option<Failure> {
    use Failure::*;
    static STATUS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?:^|\(|"code"\s*:\s*|\b(?:http|status(?: code)?)[: ]+)([45]\d\d)(?:$|[\s:),}])"#,
        )
        .expect("Pi provider HTTP status")
    });
    let status = STATUS.captures(line);
    let status = status.as_ref().map(|m| &m[1]);
    let has = |patterns: &[&str]| patterns.iter().any(|pattern| line.contains(pattern));
    if status == Some("401")
        || has(&[
            "authentication_error",
            "invalid x-api-key",
            "invalid_api_key",
            "api_key_invalid",
            "authentication failed for",
            "invalid_grant",
            "token refresh unauthorized",
            "token refresh failed",
            "token refresh error",
        ])
    {
        Some(CredentialInvalidated)
    } else if has(&["no api key found", "no api key for", "no models available"]) {
        Some(SignedOut)
    } else if has(&[
        "insufficient_quota",
        "quota exceeded",
        "exceeded your current quota",
        "credit balance is too low",
        "usage_limit_exceeded",
        "usagelimiterror",
        "usage limit reached",
        "hit your chatgpt usage limit",
        "hit your usage limit",
        "available balance",
        "out of budget",
        "monthly google ai ultra allowance reached",
    ]) {
        Some(UsageLimit)
    } else if has(&[
        "model_not_found",
        "unknown provider",
        "is not available on the google ai ultra plan",
    ]) || (line.contains("model \"") && line.contains("\" not found"))
        || (status == Some("404")
            && ((line.contains("not_found_error") && line.contains("model:"))
                || (line.contains("not_found") && line.contains("models/"))))
    {
        Some(ModelUnavailable)
    } else if status == Some("529") || line == "overloaded" || line.contains("overloaded_error") {
        Some(Capacity)
    } else if status == Some("429")
        || has(&[
            "rate_limit_error",
            "resource_exhausted",
            "too many requests",
        ])
    {
        Some(RateLimit)
    } else if matches!(
        status,
        Some("500" | "502" | "503" | "504" | "520" | "524" | "525")
    ) || has(&[
        "server_error",
        "service unavailable",
        "internal server error",
        "bad gateway",
        "gateway timeout",
    ]) {
        Some(Unavailable)
    } else if has(&[
        "connection error.",
        "und_err_socket",
        "econnreset",
        "econnrefused",
        "etimedout",
        "socket hang up",
        "fetch failed",
        "network error",
        "connection reset",
        "timed out",
    ]) {
        Some(Transport)
    } else {
        None
    }
}
