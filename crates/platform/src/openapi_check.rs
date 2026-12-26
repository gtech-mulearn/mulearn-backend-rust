//! Checks and lookups on a rendered OpenAPI document (its JSON), for the
//! tests that keep the document sound and true to the router.

use std::collections::{BTreeSet, HashSet};

use serde_json::Value;

/// The HTTP methods an OpenAPI path item may hold.
pub const METHODS: [&str; 8] = ["get", "put", "post", "delete", "options", "head", "patch", "trace"];

/// Every operation as `(METHOD, path template)`, in document order.
///
/// ```
/// let doc = serde_json::json!({"paths": {"/a/{id}/": {"get": {}, "patch": {}, "parameters": []}}});
/// assert_eq!(platform::openapi::check::operations(&doc), [("GET".to_owned(), "/a/{id}/".to_owned()),
///     ("PATCH".to_owned(), "/a/{id}/".to_owned())]);
/// ```
#[must_use]
pub fn operations(doc: &Value) -> Vec<(String, String)> {
    let Some(paths) = doc["paths"].as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for (path, item) in paths {
        for method in METHODS.iter().filter(|m| item.get(**m).is_some()) {
            out.push((method.to_uppercase(), path.clone()));
        }
    }
    out
}

/// A concrete path for `template`: each `{name}` becomes `x`.
///
/// ```
/// assert_eq!(platform::openapi::check::fill("/v/{id}/edit/{n}/"), "/v/x/edit/x/");
/// ```
#[must_use]
pub fn fill(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut inside = false;
    for c in template.chars() {
        match c {
            '{' => inside = true,
            '}' if inside => {
                inside = false;
                out.push('x');
            }
            _ if inside => {}
            _ => out.push(c),
        }
    }
    out
}

/// Every local `$ref` (`#/…`) that points at nothing.
///
/// ```
/// let doc = serde_json::json!({"components": {"schemas": {"A": {}}},
///     "x": [{"$ref": "#/components/schemas/A"}, {"$ref": "#/components/schemas/B"}]});
/// assert_eq!(platform::openapi::check::dangling_refs(&doc), ["#/components/schemas/B"]);
/// ```
#[must_use]
pub fn dangling_refs(doc: &Value) -> Vec<String> {
    let mut refs = BTreeSet::new();
    collect_refs(doc, &mut refs);
    refs.into_iter().filter(|r| doc.pointer(&r[1..]).is_none()).collect()
}

fn collect_refs(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref")
                && r.starts_with("#/")
            {
                out.insert(r.clone());
            }
            map.values().for_each(|v| collect_refs(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

/// Operations whose declared path parameters differ from the `{names}` in
/// their path, as `"METHOD path"`.
///
/// ```
/// let p = |n: &str| serde_json::json!({"name": n, "in": "path"});
/// let doc = serde_json::json!({"paths": {
///     "/a/{id}/": {"get": {"parameters": [p("id")]}, "put": {"parameters": [p("other")]}}}});
/// assert_eq!(platform::openapi::check::path_param_mismatches(&doc), ["PUT /a/{id}/"]);
/// ```
#[must_use]
pub fn path_param_mismatches(doc: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for (method, path) in operations(doc) {
        let in_path: BTreeSet<String> =
            path.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(name, _)| name.to_owned()).collect();
        let item = &doc["paths"][&path];
        let declared: BTreeSet<String> = [&item["parameters"], &item[method.to_lowercase()]["parameters"]]
            .into_iter()
            .filter_map(Value::as_array)
            .flatten()
            .filter(|p| p["in"] == "path")
            .filter_map(|p| p["name"].as_str().map(str::to_owned))
            .collect();
        if in_path != declared {
            out.push(format!("{method} {path}"));
        }
    }
    out
}

/// `operationId`s used more than once, and operations without one.
///
/// ```
/// let doc = serde_json::json!({"paths": {"/a/": {"get": {"operationId": "a"}, "post": {"operationId": "a"}},
///     "/b/": {"get": {}}}});
/// assert_eq!(platform::openapi::check::operation_id_problems(&doc), ["duplicate a", "missing GET /b/"]);
/// ```
#[must_use]
pub fn operation_id_problems(doc: &Value) -> Vec<String> {
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for (method, path) in operations(doc) {
        match doc["paths"][&path][method.to_lowercase()]["operationId"].as_str() {
            Some(id) if !seen.insert(id.to_owned()) => out.push(format!("duplicate {id}")),
            Some(_) => {}
            None => out.push(format!("missing {method} {path}")),
        }
    }
    out
}

/// The response an operation documents for `status`, following a reusable
/// response's `$ref`; `None` when the operation or the status is not
/// documented.
///
/// ```
/// let doc = serde_json::json!({
///     "components": {"responses": {"R": {"description": "refused"}}},
///     "paths": {"/a/": {"get": {"responses": {"403": {"$ref": "#/components/responses/R"}, "204": {}}}}}});
/// let response = |s| platform::openapi::check::response(&doc, "GET", "/a/", s);
/// assert_eq!(response(403), Some(&serde_json::json!({"description": "refused"})));
/// assert_eq!(response(204), Some(&serde_json::json!({})));
/// assert_eq!(response(500), None);
/// ```
#[must_use]
pub fn response<'a>(doc: &'a Value, method: &str, path: &str, status: u16) -> Option<&'a Value> {
    let response = doc["paths"].get(path)?.get(method.to_lowercase())?.get("responses")?.get(status.to_string())?;
    match response.get("$ref").and_then(Value::as_str) {
        Some(r) => doc.pointer(r.strip_prefix('#')?),
        None => Some(response),
    }
}
