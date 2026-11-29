// SPDX-License-Identifier: MIT OR Apache-2.0
use erp_sdk::client_actions::ClientActionDecl;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Map, Value as Json};
use erp_sdk::{BoxFuture, Operation, PrincipalKind};

fn declarations() -> Result<Vec<ClientActionDecl>> {
    Ok(vec![ClientActionDecl::new(
        "documents.workspace",
        "Documents",
        authorize,
    )?])
}
erp_sdk::client_action_declarations!(declarations);

fn authorize<'a>(
    env: &'a Env,
    tx: &'a mut Transaction,
    params: &'a Map<String, Json>,
) -> BoxFuture<'a, Result<Map<String, Json>>> {
    Box::pin(async move {
        let principal = env.principal();
        if principal.kind() != PrincipalKind::User
            || principal.scope().is_some()
            || principal.actor().is_some()
        {
            return Err(Error::access("You cannot open the Documents workspace."));
        }
        if !params.is_empty() {
            return Err(Error::validation(
                "The Documents workspace takes no action parameters.",
            ));
        }
        env.records("documents.document")?
            .check_access(tx, Operation::Read)
            .await?;
        Ok(Map::new())
    })
}
