// SPDX-License-Identifier: MIT OR Apache-2.0
//! Session-only JSON-2 endpoints that return a credential after their transaction commits.
use super::*;

pub(super) const SESSION_REQUIRED: &str = "This operation requires a signed-in browser session.";

pub(super) fn target(canonical_path: &str) -> Option<(&'static str, &'static str)> {
    const POS_CASHIER_KEY: (&str, &str) = ("pos.session", "provision_cashier_key_v1");
    let entry = canonical_path
        .strip_prefix(routes::JSON2_PREFIX)?
        .split_once('/')?;
    (entry == POS_CASHIER_KEY).then_some(POS_CASHIER_KEY)
}

pub(super) fn admit(headers: &HeaderMap) -> HttpResult<()> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(response(StatusCode::FORBIDDEN, SESSION_REQUIRED));
    }
    if headers.contains_key("idempotency-key") {
        return Err(response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Idempotency-Key is not accepted for a one-time credential.",
        ));
    }
    Ok(())
}

pub(super) fn protect(result: &mut Response) {
    result
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_secret_has_an_exact_canonical_and_legacy_route() {
        for path in [
            "/erp/json/2/pos.session/provision_cashier_key_v1",
            "/json/2/pos.session/provision_cashier_key_v1",
        ] {
            assert_eq!(
                target(&canonical_path(path)),
                Some(("pos.session", "provision_cashier_key_v1"))
            );
        }
        for path in [
            "/erp/json/2/pos.session/provision_cashier_key_v1/",
            "/erp/json/2/pos.session/read",
            "/erp/dataset/call_kw/pos.session/provision_cashier_key_v1",
        ] {
            assert_eq!(target(&canonical_path(path)), None);
        }
    }

    #[test]
    fn session_secret_refuses_bearer_and_replay_before_reading_either_header() {
        let mut headers = HeaderMap::new();
        assert!(admit(&headers).is_ok());
        headers.insert("idempotency-key", HeaderValue::from_static(""));
        assert!(
            matches!(admit(&headers), Err(r) if r.status() == StatusCode::UNPROCESSABLE_ENTITY)
        );
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static(""));
        assert!(matches!(admit(&headers), Err(r) if r.status() == StatusCode::FORBIDDEN));
    }

    #[test]
    fn session_secret_success_and_refusals_are_never_cacheable() {
        for status in [
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let mut result = Response::new(Body::empty());
            *result.status_mut() = status;
            result
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("public"));
            protect(&mut result);
            assert_eq!(result.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(result.status(), status);
        }
    }
}
