//! `DynamicTypeDropDownAPI` and `RoleDropDownAPI`
//! (`dynamic_management_view.py`): the type names and the roles the grant
//! form offers. Only those who manage grants read them (W5-DYN-2).

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::capability::kind;
use platform::envelope::{ApiResult, ok};
use platform::permission::Permission;
use serde_json::{Value, json};

use crate::AdminState;

/// `GET types/`: `ManagementType.get_all_values()`, in Django's order.
pub async fn types(State(st): State<AdminState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CapabilityManage).await?;
    Ok(ok(&kind::ALL))
}

/// `GET roles/`: `[{id, title}]` of every role, in id order (the table's
/// own order, which `Role.objects.all()` read).
pub async fn roles(State(st): State<AdminState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CapabilityManage).await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role ORDER BY id").fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows.into_iter().map(|(id, title)| json!({"id": id, "title": title})).collect();
    Ok(ok(&data))
}
