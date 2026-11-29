// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(
    clippy::unwrap_used,
    reason = "fixture literals and expected test outcomes"
)]

use super::*;
use erp_orm::{GroupSet, PrincipalBuilder, Resolution, UserId};

const MODEL: &str = "test.cashier";
const METHOD: &str = "issue";
const PATH: &str = "/erp/json/2/test.cashier/issue";

#[derive(Debug)]
struct Cookie;
impl RpcCredential for Cookie {
    fn secret_result_target(&self) -> Option<(&'static str, &'static str)> {
        Some((MODEL, METHOD))
    }
    fn begin<'a>(
        &'a self,
        _: &'a Orm,
        _: erp_orm::CredentialOptions,
    ) -> erp_orm::BoxFuture<'a, Result<Transaction>> {
        Box::pin(async { Err(Error::programming("No database in the admission test.")) })
    }
}

fn user() -> Principal {
    PrincipalBuilder::user(UserId::new(42).unwrap())
        .resolution(
            Resolution::in_id_order(GroupSet::default(), [], std::num::NonZeroU64::MIN).unwrap(),
        )
        .build()
        .unwrap()
}

fn direct() -> RpcCall {
    RpcCall::json2(PATH, [], Caller::Principal(user()))
        .client_address(std::net::Ipv4Addr::LOCALHOST.into())
        .credential(Arc::new(Cookie))
}

fn grant(call: &RpcCall) -> std::result::Result<Option<erp_orm::RequestInfo>, RpcFailure> {
    call.secret_request(call.route.as_ref().unwrap(), &user())
}

#[test]
fn only_one_session_entry_receives_the_grant() {
    let direct = direct();
    let marked = grant(&direct).unwrap().unwrap();
    assert!(marked.permits_secret_result(MODEL, METHOD));
    assert!(!marked.permits_secret_result("other.cashier", METHOD));
    assert!(!marked.permits_secret_result(MODEL, "nested"));
    assert!(
        !direct
            .request
            .as_ref()
            .unwrap()
            .permits_secret_result(MODEL, METHOD)
    );

    let body = br#"{"context":{"secret_result":"test.cashier.issue"}}"#.to_vec();
    let ordinary = RpcCall::json2(PATH, body, Caller::Principal(user()))
        .client_address(std::net::Ipv4Addr::LOCALHOST.into());
    assert!(grant(&ordinary).unwrap().is_none());

    let other_route = Route::parse_json2("/erp/json/2/test.cashier/nested").unwrap();
    assert!(direct.secret_request(&other_route, &user()).is_err());
    let call_kw = Route::call_kw(MODEL, METHOD).unwrap();
    assert!(direct.secret_request(&call_kw, &user()).is_err());
    let unresolved = PrincipalBuilder::user(UserId::new(42).unwrap())
        .build()
        .unwrap();
    assert!(
        direct
            .secret_request(direct.route.as_ref().unwrap(), &unresolved)
            .is_err()
    );
}

#[test]
fn even_an_unrestricted_user_api_key_cannot_receive_a_session_grant() {
    let scope = erp_orm::Scope::builder(ApiKeyId::new(5).unwrap(), "fixture")
        .models(erp_orm::ModelAllow::All)
        .methods(erp_orm::MethodAllow::All)
        .build()
        .unwrap();
    let principal = PrincipalBuilder::user(user().subject())
        .resolution(user().resolution().as_ref().clone())
        .scope(scope)
        .build()
        .unwrap();
    let call = direct();
    assert!(
        call.secret_request(call.route.as_ref().unwrap(), &principal)
            .is_err()
    );
}

#[test]
fn replay_capture_and_indirect_calls_cannot_issue_a_credential() {
    let key = IdempotencyKey::from_headers(&["0cffa7ab-de17-47bb-a39a-78b56925a0e8"])
        .unwrap()
        .unwrap();
    assert_eq!(
        grant(&direct().idempotency_key(key)).unwrap_err().status(),
        422
    );
    assert!(grant(&direct().assistant()).is_err());
    assert!(grant(&direct().signed_callback()).is_err());
    assert!(grant(&direct().capture_statements()).is_err());
    let without_request =
        RpcCall::json2(PATH, [], Caller::Principal(user())).credential(Arc::new(Cookie));
    assert!(grant(&without_request).is_err());
}

#[test]
fn response_debug_never_contains_the_response_or_captured_statements() {
    let response = RpcResponse {
        status: 200,
        body: b"fixture".to_vec(),
        replayed: false,
        retry_after: None,
        attempts: 1,
        statements: 2,
        captured: Some(vec!["captured text".into()]),
        hook_refusal: None,
        approval_request_id: None,
    };
    let debug = format!("{response:?}");
    assert_eq!(
        debug,
        "RpcResponse { status: 200, body_len: 7, replayed: false, .. }"
    );
}
