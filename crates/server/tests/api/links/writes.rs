//! Short link writes: create, edit and delete on every path with audit
//! rows, the body checks in Django's words, and who may write.

use axum::http::StatusCode;
use serde_json::json;

use super::{BASE, assert_fields, click, create, link_id, start, stored};

/// Django's refusal of a short URL outside the character rule.
const RULE: &str = "Your shortened URL should be less than 300 characters in length,only include letters, numbers and \
                    following special characters (/_)";

/// The refusal of a short URL another link holds.
const TAKEN: &str = "url shortener with this short url already exists.";

/// A link's title, short URL, target and editor.
async fn row(pool: &sqlx::MySqlPool, id: &str) -> Option<(String, String, String, String)> {
    sqlx::query_as("SELECT title, short_url, long_url, updated_by FROM url_shortener WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_link_is_created_edited_and_deleted_with_audit_rows() {
    let Some((_turn, mut s)) = start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let (one, two) = (format!("rs-l-{tag}"), format!("rs-l2-{tag}"));
    let res = create(&s, &json!({"title": " Week 1 ", "long_url": "https://mulearn.org/a", "short_url": one})).await;
    assert_eq!(res.general(), Some("Url created successfully."));
    assert_eq!(res.ok(), &json!({}));
    let id = link_id(s.pool(), &one).await.unwrap();
    assert_eq!(
        row(s.pool(), &id).await,
        Some(("Week 1".into(), one.clone(), "https://mulearn.org/a".into(), s.admin.id.clone()))
    );
    let a = s.admin.id.clone();
    let data = |title: &str, short: &str, long: &str| json!({"title": title, "short_url": short, "long_url": long});
    assert_eq!(
        s.audits("SHORT_LINK_CREATE", &id).await,
        [(a.clone(), None, json!(null), data("Week 1", &one, "https://mulearn.org/a"))]
    );

    // The alias, with title and target left out: both stored empty.
    s.send("POST", &format!("{BASE}/list/"), &json!({"short_url": two})).await.ok();
    let id2 = link_id(s.pool(), &two).await.unwrap();
    assert_eq!(row(s.pool(), &id2).await.unwrap().0, "");

    // An edit writes the title when sent (W5-URL-4) and a new short URL.
    let editor = s.user("lke", "Editor", Some("Admins")).await;
    let et = crate::common::token(&editor);
    let renamed = format!("rs-l3-{tag}");
    let res =
        s.t.json("PUT", &format!("{BASE}/edit/{id}/"), Some(&et), &json!({"title": "Week 2", "short_url": renamed}))
            .await;
    assert_eq!(res.general(), Some("Url Edited Successfully"));
    res.ok();
    assert_eq!(
        row(s.pool(), &id).await,
        Some(("Week 2".into(), renamed.clone(), "https://mulearn.org/a".into(), editor.id.clone()))
    );
    assert_eq!(
        s.audits("SHORT_LINK_UPDATE", &id).await,
        [(
            editor.id.clone(),
            None,
            data("Week 1", &one, "https://mulearn.org/a"),
            data("Week 2", &renamed, "https://mulearn.org/a")
        )]
    );
    // The alias path, the id in capitals: the target changes, the rest stays.
    let upper = id.to_uppercase();
    s.send("PUT", &format!("{BASE}/delete/{upper}/"), &json!({"short_url": renamed, "long_url": "http://x.org/b"}))
        .await
        .ok();
    assert_eq!(row(s.pool(), &id).await.unwrap().2, "http://x.org/b");
    assert_fields(
        &s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"title": "x"})).await,
        &json!({"short_url": ["This field is required."]}),
    );

    // A delete takes the link and its clicks; the alias path works too.
    click(s.pool(), &id, [Some("Chrome"), None, None, None, Some("10.0.0.1"), None, None, None], "2026-12-20 10:00:00")
        .await;
    let res = s.send("DELETE", &format!("{BASE}/delete/{id}/"), &json!({})).await;
    assert_eq!(res.general(), Some("Url deleted successfully.."));
    res.ok();
    assert_eq!(row(s.pool(), &id).await, None);
    let clicks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM url_shortener_tracker WHERE url_shortener_id = ?")
        .bind(&id)
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_eq!(clicks, 0);
    assert_eq!(
        s.audits("SHORT_LINK_DELETE", &id).await,
        [(a, None, data("Week 2", &renamed, "http://x.org/b"), json!(null))]
    );
    s.send("DELETE", &format!("{BASE}/edit/{id2}/"), &json!({})).await.ok();
    assert_eq!(row(s.pool(), &id2).await, None);

    // Unknown links (W5-URL-7: a 400, not Django's 200).
    s.send("DELETE", &format!("{BASE}/delete/{id}/"), &json!({})).await.assert_bad("invalid URL id");
    s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"short_url": "x"})).await.assert_bad("Invalid Url ID");
    s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"nope": 1})).await.assert_bad("Invalid Url ID");
    s.finish().await;
}

#[tokio::test]
async fn bodies_are_checked_in_djangos_words_and_nothing_is_written() {
    let Some((_turn, s)) = start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let taken = format!("rs-lt-{tag}");
    create(&s, &json!({"short_url": taken})).await.ok();
    let refused = [
        (json!({"title": "t"}), json!({"short_url": ["This field is required."]})),
        (json!({"short_url": " "}), json!({"short_url": ["This field may not be blank."]})),
        (json!({"short_url": "ok-1", "long_url": "javascript:alert(1)"}), json!({"long_url": ["Enter a valid URL."]})),
        (json!({"short_url": "ok-1", "long_url": "mulearn.org/x"}), json!({"long_url": ["Enter a valid URL."]})),
        (
            json!({"short_url": "ok-1", "title": "t".repeat(101)}),
            json!({"title": ["Ensure this field has no more than 100 characters."]}),
        ),
        (
            json!({"short_url": "s".repeat(101)}),
            json!({"short_url": ["Ensure this field has no more than 100 characters."]}),
        ),
        (json!({"short_url": "a b"}), json!({"short_url": [RULE]})),
        (json!({"short_url": "/home"}), json!({"short_url": [RULE]})),
        (json!({"short_url": "a/../b"}), json!({"short_url": [RULE]})),
        (json!({"short_url": "café"}), json!({"short_url": [RULE]})),
        // The table's key folds case, so the check does too.
        (json!({"short_url": taken.to_uppercase()}), json!({"short_url": [TAKEN]})),
        (
            json!({"title": "", "long_url": "ftp://x", "short_url": "a b"}),
            json!({"title": ["This field may not be blank."], "long_url": ["Enter a valid URL."], "short_url": [RULE]}),
        ),
    ];
    for (body, message) in refused {
        assert_fields(&create(&s, &body).await, &message);
    }
    let res = create(&s, &json!({"short_url": "ok-2", "count": 9})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    let mine: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM url_shortener WHERE created_by = ?")
        .bind(&s.admin.id)
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_eq!(mine, 1);

    // A stored short URL outside the rule stays editable while it is kept.
    let old = format!("old link {tag}");
    let id =
        stored(s.pool(), &s.admin.id, ("Old", &old, "https://x.org"), ("2026-01-01 00:00:00", "2026-01-01 00:00:00"))
            .await;
    s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"short_url": old, "title": "Kept"})).await.ok();
    // Uniqueness is checked before the rule, and beside other fields' errors.
    assert_fields(&create(&s, &json!({"short_url": old})).await, &json!({"short_url": [TAKEN]}));
    let both = create(&s, &json!({"title": "", "short_url": taken})).await;
    assert_fields(&both, &json!({"title": ["This field may not be blank."], "short_url": [TAKEN]}));
    let changed = s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"short_url": format!("{old} 2")})).await;
    assert_fields(&changed, &json!({"short_url": [RULE]}));
    assert_fields(
        &s.send("PUT", &format!("{BASE}/edit/{id}/"), &json!({"short_url": taken})).await,
        &json!({"short_url": [TAKEN]}),
    );
    let audits = s.audits("SHORT_LINK_UPDATE", &id).await;
    assert_eq!(audits.len(), 1);
    s.finish().await;
}

#[tokio::test]
async fn admins_fellows_and_associates_write_and_broken_pairs_answer_405() {
    let Some((_turn, mut s)) = start().await else { return };
    let tag = s.admin.id[..8].to_owned();
    let student = s.user("lks", "Student", None).await;
    let fellow = s.user("lkf", "Fellow", Some("Fellow")).await;
    let associate = s.user("lka", "Associate", Some("Associate")).await;
    let id = stored(
        s.pool(),
        &s.admin.id,
        ("T", &format!("rs-lp-{tag}"), "https://x.org"),
        ("2026-01-01 00:00:00", "2026-01-01 00:00:00"),
    )
    .await;
    let st = crate::common::token(&student);
    for (method, path) in [
        ("GET", format!("{BASE}/list/")),
        ("POST", format!("{BASE}/create/")),
        ("PUT", format!("{BASE}/edit/{id}/")),
        ("DELETE", format!("{BASE}/delete/{id}/")),
        ("GET", format!("{BASE}/get-analytics/{id}/")),
    ] {
        let res = s.t.json(method, &path, Some(&st), &json!({"short_url": "x"})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    assert_eq!(s.t.get(&format!("{BASE}/list/"), None).await.status, StatusCode::FORBIDDEN);
    for (who, n) in [(&fellow, 1), (&associate, 2)] {
        let tok = crate::common::token(who);
        let short = format!("rs-lw{n}-{tag}");
        s.t.json("POST", &format!("{BASE}/create/"), Some(&tok), &json!({"short_url": short})).await.ok();
        s.t.get(&format!("{BASE}/list/"), Some(&tok)).await.ok();
        let made = link_id(s.pool(), &short).await.unwrap();
        s.t.get(&format!("{BASE}/get-analytics/{made}/"), Some(&tok)).await.ok();
        s.t.json("DELETE", &format!("{BASE}/delete/{made}/"), Some(&tok), &json!({})).await.ok();
    }
    // W5-URL-3: the pairs Django always answered 500 on.
    for (method, path) in [
        ("PUT", format!("{BASE}/create/")),
        ("DELETE", format!("{BASE}/create/")),
        ("PUT", format!("{BASE}/list/")),
        ("DELETE", format!("{BASE}/list/")),
        ("GET", format!("{BASE}/edit/{id}/")),
        ("POST", format!("{BASE}/edit/{id}/")),
        ("GET", format!("{BASE}/delete/{id}/")),
        ("POST", format!("{BASE}/delete/{id}/")),
        ("POST", format!("{BASE}/get-analytics/{id}/")),
    ] {
        let res = s.send(method, &path, &json!({"short_url": "x"})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
    }
    assert!(row(s.pool(), &id).await.is_some());
    s.finish().await;
}
