// SPDX-License-Identifier: MIT OR Apache-2.0
//! This endpoint accepts a current browser cookie and the same origin/CSRF proof as a password change.
use super::*;
use erp_security::auth::vault::VaultRequest;
use zeroize::Zeroizing;

pub(super) const PATH: &str = "/erp/vault";

impl WebApp {
    pub(super) async fn vault(
        &self,
        parts: &axum::http::request::Parts,
        body: Body,
        auth: &Auth,
    ) -> HttpResult<Response> {
        if parts.method != Method::POST {
            return Err(response(StatusCode::METHOD_NOT_ALLOWED, "POST required."));
        }
        let headers = &parts.headers;
        if headers.contains_key(header::AUTHORIZATION) || headers.contains_key("idempotency-key") {
            return Err(response(
                StatusCode::FORBIDDEN,
                "A current browser session is required.",
            ));
        }
        boundary::same_origin_fetch(
            one(headers, "sec-fetch-site")?,
            one(headers, "origin")?,
            self.config.origin(),
        )
        .map_err(|_| response(StatusCode::FORBIDDEN, "Cross-origin request refused."))?;
        let token = one(headers, "x-csrf-token")?
            .ok_or_else(|| response(StatusCode::FORBIDDEN, "A CSRF token is required."))?;
        self.verify_csrf(headers, token).await?;
        let secret = self.session(headers)?.ok_or_else(|| {
            response(StatusCode::UNAUTHORIZED, "Sign in to manage vault custody.")
        })?;
        if one(headers, "content-type")?.and_then(|s| s.split(';').next())
            != Some("application/json")
        {
            return Err(response(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Expected application/json.",
            ));
        }
        let bytes = to_bytes(body, 8192)
            .await
            .map_err(|_| response(StatusCode::PAYLOAD_TOO_LARGE, "Vault request is too large."))?;
        let bytes = Zeroizing::new(bytes.to_vec());
        let request: VaultRequest = serde_json::from_slice(bytes.as_slice())
            .map_err(|_| response(StatusCode::BAD_REQUEST, "Invalid vault request."))?;
        drop(bytes);
        let result = auth.vault(&secret, request).await.map_err(|error| {
            use erp_fields::ErrorKind;
            match error.kind() {
                ErrorKind::Access | ErrorKind::AccessDenied | ErrorKind::SessionExpired => {
                    response(
                        StatusCode::FORBIDDEN,
                        "Vault credentials or authority were refused.",
                    )
                }
                ErrorKind::Validation => response(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    error.message().to_string(),
                ),
                ErrorKind::Conflict | ErrorKind::Concurrency | ErrorKind::Lock => response(
                    StatusCode::CONFLICT,
                    "Vault or session changed. Check the current state.",
                ),
                _ => response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Unable to complete the vault operation.",
                ),
            }
        })?;
        let data = serde_json::to_vec(&result).map_err(|_| internal())?;
        let mut result = Response::new(Body::from(data));
        result.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        session_secret::protect(&mut result);
        Ok(result)
    }
}
