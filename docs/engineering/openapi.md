# OpenAPI

mulearn-backend-rust describes its API in OpenAPI 3.1, generated from the code with [utoipa](https://docs.rs/utoipa). The description sits next to each handler, so it changes in the same commit as the route, and tests hold it to the router and to real answers.

| Where | What |
|---|---|
| `crates/platform/src/openapi.rs` | The shared parts: the envelope (`Envelope<T>`, `Page<T>`, `Empty`, `Message`), the refusals every route shares as reusable responses (`BadRequest`, `Forbidden`, `TooManyRequests`, `ServerError`), `PageParams`, `FileBytes`, the bearer scheme and `base()`. |
| `crates/platform/src/openapi_check.rs` | Checks on a rendered description: dangling `$ref`s, path parameters, operation ids, the routed operations, the documented response for a status. |
| `crates/<crate>/src/openapi.rs` | The crate's request and answer schemas that are not real types, and its `ApiDoc` listing its operations. |
| `#[utoipa::path(...)]` on each handler | One operation: method, path relative to the crate's `PREFIX`, operation id, tag, summary, description, parameters, body, responses, security. |
| `crates/server/src/openapi.rs` | `parts()`, one line per documented crate; `document()` nests each part under its prefix; `json()`; the route. |
| `docs/api/openapi.json` | The committed description. A test fails when it is stale. |

## Serving it

`GET /api/v1/openapi.json` answers the description when `MULEARN_RS_OPENAPI=true` ([configuration.md](../architecture/configuration.md)); it is off by default because it lists every route. The server ships no viewer, so no third-party script runs on the API's origin. To browse it, open `docs/api/openapi.json` in any OpenAPI viewer (Swagger Editor, Redocly, Scalar, Bruno, Postman); see [docs/api/README.md](../api/README.md).

## Documenting a crate

1. **Answers as real types.** Where a handler builds its answer with `json!`, give it a `Serialize + ToSchema` view struct in the crate (vouchers: `rows::Voucher`) and serialize that. The schema then cannot drift from the output. Keep the field order the wire uses (serde and utoipa both follow declaration order).
2. **Request bodies and odd answers** that have no type of their own (DRF-style forms parsed by `platform::form`, `{Success, Failed}` maps) get doc-only structs in `crates/<crate>/src/openapi.rs`. The API tests check real answers against them, so they stay true.
3. **Annotate each handler** with `#[utoipa::path]`:
   - `path` is relative to the crate's `PREFIX` (`"/"`, `"/update/{id}/"`), with Django's trailing slash;
   - `operation_id = "<crate>.<action>"`, unique in the whole description;
   - `tag = "<crate>"`, one tag per operation;
   - `summary` (a short imperative line) and `description` (rules the caller must know, the search fields and sort keys of a list, aliases such as "also answered at …"). Write them as attributes, not doc comments, so the handler's `# Errors` notes stay out of the API description;
   - `security(("bearer" = []))` unless the route is public;
   - `responses`: the success with its body (`Envelope<T>`, `Envelope<Page<T>>`, `Envelope<Empty>`, or a file with `content_type` and `headers`), then every refusal the route can give, using the shared responses: `(status = 400, response = BadRequest)`, `(status = 403, response = Forbidden)`, `(status = 429, response = TooManyRequests)`, `(status = "5XX", response = ServerError)`.
   - A field that is always sent but may be `null` gets `#[schema(required = true)]` on its `Option`: DRF sends `null`, never leaves the key out.
4. **List the crate's operations and schemas** in its `ApiDoc` (`#[openapi(paths(...), components(schemas(...)), tags(...))]`) and add one line to `server::openapi::parts()`.
5. **Call `conforms`** in the crate's API tests on each documented operation's answers: the success and each refusal the tests already check (`crate::openapi::conforms(method, documented_path, &res)`). It fails when a status, a content type or a JSON body is not what the description says.
6. **Regenerate the committed copy:** `MULEARN_RS_BLESS_OPENAPI=1 cargo test -p server --lib openapi`, then review the diff of `docs/api/openapi.json` like code.

## What the tests prove

| Test | Where | Proves |
|---|---|---|
| The description is sound | `server/src/openapi_tests.rs` | Every `$ref` resolves, path parameters match the paths, operation ids are present and unique, each operation has one tag, a summary and a success. |
| Parts never clash | same | Two crates never give one schema name two meanings (nesting would keep the first silently). |
| The committed copy is current | same | `docs/api/openapi.json` equals the generated description. |
| Every documented operation is routed | `server/tests/api/openapi.rs` | Each operation, sent to the real router without a token, reaches a route (the fallbacks mark their answers with `platform::http::Unrouted`) and is refused with 403. |
| Served only when turned on | same | Off: 404 from the fallback. On: the description, behind the shared layers. |
| Answers conform | each module's API tests | Real answers match the documented status, content type and schema (JSON Schema 2020-12). |

A route that is routed but not documented is not caught: the description grows crate by crate ([README](../api/README.md#coverage)).
