//! The envelope's shapes, checked against Django's.

use super::*;
use http_body_util::BodyExt;

async fn body(res: Response) -> (StatusCode, Value) {
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn token_error_has_no_response_key() {
    let (status, v) = body(ApiError::Token("Empty Token").into_response()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(v, json!({"hasError": true, "message": {"general": ["Empty Token"]}, "statusCode": 1000}));
}

#[tokio::test]
async fn bad_request_shapes() {
    let (status, v) = body(ApiError::bad("Invalid muid").into_response()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(v["message"]["general"], json!(["Invalid muid"]));
    assert_eq!(v["response"], json!({}));
    let mut fields = Map::new();
    fields.insert("is_public".into(), json!(["This field is required."]));
    let (_, v) = body(ApiError::bad_fields(fields).into_response()).await;
    assert_eq!(v["message"], json!({"general": [], "is_public": ["This field is required."]}));
}

#[tokio::test]
async fn coded_failures_keep_http_400() {
    let (status, v) = body(ApiError::coded(404, "Company not found.").into_response()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        v,
        json!({"hasError": true, "statusCode": 404, "message": {"general": ["Company not found."]}, "response": {}})
    );
    let mut extra = Map::new();
    extra.insert("error_code".into(), json!("JOB_NOT_FOUND"));
    let message = Box::new(Message { general: vec![json!("Job not found or access denied.")], extra });
    let (status, v) = body(ApiError::Coded { code: 404, message }.into_response()).await;
    assert_eq!((status, &v["statusCode"]), (StatusCode::BAD_REQUEST, &json!(404)));
    assert_eq!(v["message"], json!({"general": ["Job not found or access denied."], "error_code": "JOB_NOT_FOUND"}));
}

#[tokio::test]
async fn internal_error_hides_details() {
    let (status, v) = body(ApiError::internal(anyhow::anyhow!("secret")).into_response()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(v["message"]["general"], json!([INTERNAL_MESSAGE]));
    assert_eq!(v["response"]["error_id"].as_str().unwrap().len(), 32);
    assert!(!v.to_string().contains("secret"));
}

#[tokio::test]
async fn unavailable_is_a_503_with_its_text() {
    let (status, v) = body(ApiError::Unavailable("Try later.".into()).into_response()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(v, json!({"hasError": true, "statusCode": 503, "message": {"general": ["Try later."]}, "response": {}}));
}

#[tokio::test]
async fn a_failure_answers_its_own_status_and_payload() {
    let mut extra = serde_json::Map::new();
    extra.insert("error_code".into(), json!("email_taken"));
    let failure = |status| ApiError::Failure {
        status,
        message: Box::new(Message { general: vec![json!("Taken.")], extra: extra.clone() }),
        response: Box::new(json!({"retry_after": 3})),
    };
    let (status, v) = body(failure(409).into_response()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        v,
        json!({"hasError": true, "statusCode": 409, "message": {"general": ["Taken."], "error_code": "email_taken"},
               "response": {"retry_after": 3}})
    );
    for odd in [200, 302, 1000] {
        let (status, v) = body(failure(odd).into_response()).await;
        assert_eq!((status, &v["statusCode"]), (StatusCode::BAD_REQUEST, &json!(400)), "{odd}");
    }
}

#[tokio::test]
async fn conflict_keeps_the_general_line_and_its_code() {
    let mut extra = serde_json::Map::new();
    extra.insert("error_code".into(), json!("TASK_MODIFIED"));
    let message = Message { general: vec![json!("Task was modified.")], extra };
    let (status, v) = body(ApiError::Conflict(Box::new(message)).into_response()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(v["statusCode"], 409);
    assert_eq!(v["message"], json!({"general": ["Task was modified."], "error_code": "TASK_MODIFIED"}));
    assert_eq!(v["hasError"], true);
}

#[tokio::test]
async fn forbidden_not_found_and_unsupported_shapes() {
    let (status, v) = body(ApiError::Forbidden("You do not have the required role".into()).into_response()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(v["statusCode"], 403, "a 403 that is not a token refusal must not trigger a client refresh");
    let (status, v) = body(ApiError::NotFound.into_response()).await;
    assert_eq!((status, v["statusCode"].clone()), (StatusCode::NOT_FOUND, json!(404)));
    let (status, v) =
        body(ApiError::Unsupported("Unsupported media type \"text/plain\" in request.".into()).into_response()).await;
    assert_eq!((status, v["statusCode"].clone()), (StatusCode::UNSUPPORTED_MEDIA_TYPE, json!(415)));
    let (status, _) = body(ApiError::from(sqlx::Error::RowNotFound).into_response()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, v) = body(ok_message("Saved")).await;
    assert_eq!(
        (status, v["message"]["general"].clone(), v["response"].clone()),
        (StatusCode::OK, json!(["Saved"]), json!({}))
    );
}

#[tokio::test]
async fn method_not_allowed_and_throttled_shapes() {
    let (status, v) = body(ApiError::MethodNotAllowed("PUT".into()).into_response()).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        v,
        json!({"hasError": true, "statusCode": 405, "message": {"general": ["Method \"PUT\" not allowed."]}, "response": {}})
    );
    let res = ApiError::Throttled(7).into_response();
    assert_eq!(res.headers()[header::RETRY_AFTER], "7");
    let (status, v) = body(res).await;
    assert_eq!((status, v["statusCode"].clone()), (StatusCode::TOO_MANY_REQUESTS, json!(429)));
    assert_eq!(v["message"]["general"], json!(["Request was throttled. Expected available in 7 seconds."]));
}

#[test]
fn success_key_order_matches_django() {
    let bytes = success_bytes_with(&Message::general("hi"), &json!({"a": 1})).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap(),
        r#"{"hasError":false,"statusCode":200,"message":{"general":["hi"]},"response":{"a":1}}"#
    );
}
