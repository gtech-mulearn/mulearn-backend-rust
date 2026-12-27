//! `GET me/access`: what the caller may do, decided as checks are decided
//! (the source `MULEARN_RS_ACCESS_SOURCE` names). Clients read it instead
//! of role titles (roles-as-data plan, step 7). Any logged-in account may
//! ask; it learns only its own permissions.

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::permission::{Access, Permission};
use serde_json::{Value, json};

use crate::RolesState;

/// The answer for `all`: `{"permissions": [{"name", "scope"}]}`, the scope
/// `"everywhere"` or `{"igs": [id, ...]}`; a permission held nowhere is
/// left out.
///
/// ```
/// use std::collections::BTreeSet;
/// use platform::permission::{Access, Permission};
/// let all = vec![
///     (Permission::VoucherView, Access::Everywhere),
///     (Permission::VoucherCreate, Access::Nowhere),
///     (Permission::IgEdit, Access::InIgs(BTreeSet::from(["g1".to_string()]))),
/// ];
/// assert_eq!(roles::access::me::answer(&all), serde_json::json!({"permissions": [
///     {"name": "voucher.view", "scope": "everywhere"},
///     {"name": "ig.edit", "scope": {"igs": ["g1"]}},
/// ]}));
/// ```
pub fn answer(all: &[(Permission, Access)]) -> Value {
    let permissions: Vec<Value> = all
        .iter()
        .filter_map(|(permission, access)| {
            let scope = match access {
                Access::Everywhere => json!("everywhere"),
                Access::InIgs(ids) => json!({"igs": ids}),
                Access::Nowhere => return None,
            };
            Some(json!({"name": permission.name(), "scope": scope}))
        })
        .collect();
    json!({"permissions": permissions})
}

/// `GET me/access`.
pub async fn access(State(st): State<RolesState>, user: AuthUser) -> ApiResult<Response> {
    Ok(ok(&answer(&st.core.permissions.all_access(&user).await?)))
}
