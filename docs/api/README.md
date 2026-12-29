# API description

[`openapi.json`](openapi.json) is the OpenAPI 3.1 description of the mulearn-backend-rust API, generated from the code. Do not edit it by hand: change the annotations and regenerate it ([engineering/openapi.md](../engineering/openapi.md)).

```sh
MULEARN_RS_BLESS_OPENAPI=1 cargo test -p server --lib openapi   # rewrite openapi.json from the code
cargo test -p server --lib openapi                              # fails when openapi.json is stale
```

## Viewing it

- Open `openapi.json` in Swagger Editor, Redocly, Scalar, Bruno, Postman or an IDE plugin.
- Or serve it from a running API with `MULEARN_RS_OPENAPI=true` and point a viewer at `http://127.0.0.1:8200/api/v1/openapi.json`.

Routes that need a login take `Authorization: Bearer <access token>` (the `bearer` scheme). Every JSON answer is the envelope `{hasError, statusCode, message, response}`; each operation documents its `response`. A rejected token is 403 with `statusCode` 1000, the signal to refresh it.

## Coverage

| Crate | Operations documented | Notes |
|---|---|---|
| vouchers | 7 of 7 | Django's aliases (`POST ''`, `GET create/`, `DELETE update/{id}/`, `PATCH delete/{id}/`) are named in the descriptions, not listed twice. |

The other crates are documented one at a time, each with its API tests calling `conforms`.
