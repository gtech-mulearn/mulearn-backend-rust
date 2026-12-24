//! What several campus test modules read: the region routes, a downloaded file's lines and the export
//! audit rows.

use std::io::Read as _;

use campus::region::Kind;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::Res;

/// The seven routes of `kind`, as `dashboard/<segment>/<path>`.
pub fn paths(kind: Kind) -> Vec<String> {
    let p = format!("dashboard/{}", kind.segment());
    [kind.details_path(), kind.top_path(), "student-level/", "student-details/", "student-details/csv/"]
        .into_iter()
        .chain(["college-details/", "college-details/csv/"])
        .map(|path| format!("{p}/{path}"))
        .collect()
}

/// The fourteen routes.
pub fn every_path() -> Vec<String> {
    Kind::BOTH.into_iter().flat_map(paths).collect()
}

/// The role title of `kind`'s lead.
pub fn lead_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Zone => platform::permission::role::ZONAL_CAMPUS_LEAD,
        Kind::District => platform::permission::role::DISTRICT_CAMPUS_LEAD,
    }
}

/// A downloaded file: its lines without the `\r\n`.
pub fn csv_lines(res: &Res) -> Vec<String> {
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    text.split_terminator("\r\n").map(str::to_owned).collect()
}

/// The `new_data` of every export `actor` recorded for `route`.
pub async fn exports(pool: &MySqlPool, actor: &str, route: &str) -> Vec<Value> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_name, CAST(new_data AS CHAR) FROM system_action_log
          WHERE action_type = 'USER_EXPORT' AND actor_user_id = ? AND entity_id = ? ORDER BY created_at, id",
    )
    .bind(actor)
    .bind(route)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(entity, data)| {
            let mut v: Value = serde_json::from_str(&data).unwrap();
            v["entity_name"] = Value::String(entity);
            v
        })
        .collect()
}
