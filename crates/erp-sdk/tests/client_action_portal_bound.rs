// SPDX-License-Identifier: MIT OR Apache-2.0
//! The portal-tag bound is enforced where the client action registry is built: an installed addon
//! declaring more portal-capable tags than the portal shell lists is refused by name.
#![allow(clippy::unwrap_used, reason = "test registry assertions")]
#![cfg(not(target_family = "wasm"))]
use erp_sdk::client_actions::{ClientActionDecl, MAX_PORTAL_TAGS, registry_of};
use erp_sdk::serde_json::{Map, Value as Json};
use erp_sdk::{BoxFuture, Env, Result, Transaction};

erp_sdk::addon!(name = "test_portal_bound", depends = []);

fn accept<'a>(
    _env: &'a Env,
    _tx: &'a mut Transaction,
    params: &'a Map<String, Json>,
) -> BoxFuture<'a, Result<Map<String, Json>>> {
    Box::pin(async move { Ok(params.clone()) })
}

fn tags() -> Result<Vec<ClientActionDecl>> {
    (0..=MAX_PORTAL_TAGS)
        .map(|n| {
            let tag: &'static str =
                Box::leak(format!("test_portal_bound.tab_{n}").into_boxed_str());
            Ok(ClientActionDecl::new(tag, "Tab", accept)?.portal())
        })
        .collect()
}
erp_sdk::client_action_declarations!(tags);

#[test]
fn an_installed_addon_with_more_portal_tags_than_the_bound_is_refused() {
    let registry = erp_registry::RegistryBuilder::new([&ADDON])
        .build()
        .unwrap();
    let error = registry_of(&registry).unwrap_err();
    assert_eq!(
        error.message(),
        format!(
            "The installed addons declare {} portal client action tags; at most {MAX_PORTAL_TAGS} are allowed.",
            MAX_PORTAL_TAGS + 1
        )
    );
}
