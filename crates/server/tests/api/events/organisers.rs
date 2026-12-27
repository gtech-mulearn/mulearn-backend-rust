//! Who may organise an event as whom: Enablers create as μLearn
//! (`event.organise_as_mulearn`); Admins create and edit events for any
//! company or campus, linked or not (`event.organise_any`).

use serde_json::{Value, json};

use super::{E, Suite, cleanup, lone_campus, one};

const MARK: &str = "rs-w4-organise-";

/// The organiser an event row names, as `type:org`.
async fn organiser(pool: &sqlx::MySqlPool, id: &str) -> String {
    one(pool, "SELECT CONCAT(organiser_type, ':', COALESCE(organiser_org_id, '')) FROM events WHERE id = ?", &[id])
        .await
}

#[tokio::test]
async fn enablers_organise_as_mulearn_and_admins_for_anyone() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let (enabler, etok) = s.user(27).await;
    let (admin, atok) = s.user(28).await;
    s.give(&enabler, "Enabler").await;
    s.give(&admin, "Admins").await;
    let (campus, _, _) = lone_campus(pool, 4).await;
    let company = one(
        pool,
        "SELECT o.id FROM organization o WHERE o.org_type = 'Company'
            AND NOT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.org_id = o.id AND l.user_id = ?)
          ORDER BY o.id LIMIT 1",
        &[&admin.id],
    )
    .await;
    let create = |tok: &str, name: &str, organiser: Value| {
        let mut body = json!({
            "title": format!("{MARK}{name}"), "description": "All day", "start_datetime": "2030-01-10T10:00:00Z",
            "end_datetime": "2030-01-11T10:00:00Z", "event_scope": "coder", "scope": "campus", "scope_org": campus,
        });
        body.as_object_mut().unwrap().extend(organiser.as_object().unwrap().clone());
        let (app, tok) = (&s.t, tok.to_owned());
        async move {
            let res = app.json("POST", &format!("{E}/manage/"), Some(&tok), &body).await;
            assert_eq!(res.general(), Some("Event created successfully."), "{}", res.json);
            res.ok()["id"].as_str().unwrap().to_owned()
        }
    };

    // No organiser named means μLearn, which an Enabler may organise as.
    let ours = create(&etok, "Ours", json!({})).await;
    assert_eq!(organiser(pool, &ours).await, "admin:");

    // An Admin acts for a company and a campus it has no link to.
    let co = create(&atok, "Co", json!({"organiser_type": "company", "organiser_org": company})).await;
    assert_eq!(organiser(pool, &co).await, format!("company:{company}"));
    let fest = create(&atok, "Fest", json!({"organiser_type": "campus", "organiser_org": campus})).await;
    assert_eq!(organiser(pool, &fest).await, format!("campus:{campus}"));

    // And moves the Enabler's event to that company.
    let moved = json!({"organiser_type": "company", "organiser_org": company});
    let res = s.t.json("PATCH", &format!("{E}/manage/{ours}/"), Some(&atok), &moved).await;
    assert_eq!(res.status.as_u16(), 200, "{}", res.json);
    assert_eq!(organiser(pool, &ours).await, format!("company:{company}"));

    cleanup(pool, MARK).await;
    s.take_all(&[&enabler, &admin]).await;
}
