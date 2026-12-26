use serde_json::{Map, Value, json};

use super::fake_smtp::Fake;
use super::smtp::{self, Attachment, Body, Outgoing};
use super::*;
use crate::registry::{ArgsRefused, bind};

fn args(address: &[&str], context: &Value) -> SendEmailArgs {
    SendEmailArgs {
        context: context.as_object().unwrap().clone(),
        subject: "Welcome".into(),
        address: address.iter().map(|s| (*s).to_owned()).collect(),
        attachment: None,
    }
}

fn mail(to: &str, body: Body) -> Outgoing {
    Outgoing { to: smtp::address(to).unwrap(), subject: "Hello µLearn".into(), body }
}

#[test]
fn only_allowed_templates_render_for_one_recipient() {
    let ok = outgoing(&args(&["user_registration.html"], &json!({"email": "a@x.org", "full_name": "A"})), "https://b")
        .unwrap();
    assert_eq!((ok.to.to_string().as_str(), ok.subject.as_str()), ("a@x.org", "Welcome"));
    let Body::Html(html) = ok.body else { panic!("a template mail is HTML") };
    assert!(html.contains("https://b") || html.contains('A'));
    let nested = outgoing(&args(&["KKEM", "verify_integration.html"], &json!({"email": "a@x.org"})), "").unwrap();
    assert!(matches!(nested.body, Body::Html(_)), "address parts join with '/'");
    for bad in [
        &["base_mail.html"][..],
        &["donation_confirmation.html"],
        &["..", "..", "settings.py"],
        &["KKEM/../user_registration.html"],
        &[],
    ] {
        let e = outgoing(&args(bad, &json!({"email": "a@x.org"})), "").unwrap_err();
        assert!(!e.retryable(), "{bad:?}");
    }
    for bad in [json!({}), json!({"email": ["a@x.org"]}), json!({"email": "a@x.org, b@x.org"})] {
        assert!(!outgoing(&args(&["mucoin.html"], &bad), "").unwrap_err().retryable());
    }
}

#[test]
fn the_message_binds_as_python_does_and_refuses_an_attachment() {
    let call = |a: Vec<Value>, k: Value| {
        bind::<SendEmailArgs>(SendEmail::PARAMS, a, k.as_object().cloned().unwrap_or_default())
    };
    let base = vec![json!({"email": "a@x.org"}), json!("S"), json!(["mucoin.html"])];
    assert!(call(base.clone(), json!({})).is_ok());
    assert!(call(base.clone(), json!({"attachment": null})).is_ok());
    assert_eq!(call(base.clone(), json!({"attachment": "/etc/passwd"})).unwrap_err(), ArgsRefused::Shape);
    let mut four = base.clone();
    four.push(json!(["r.pdf", "x", "application/pdf"]));
    assert_eq!(call(four, json!({})).unwrap_err(), ArgsRefused::Shape);
    assert_eq!(call(vec![json!("ctx"), json!("S"), json!(["a"])], json!({})).unwrap_err(), ArgsRefused::Shape);
    assert_eq!(call(base, json!({"cc": "b@x.org"})).unwrap_err(), ArgsRefused::Unknown);
}

#[tokio::test]
async fn a_template_mail_goes_out_as_text_and_html() {
    let fake = Fake::start(&[]).await;
    smtp::send(Some(&fake.settings()), mail("asha@x.org", Body::Html("<p>hi</p>".into()))).await.unwrap();
    let got = fake.accepted();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].from.as_str(), got[0].to.as_slice()), ("noreply@mulearn.test", &["asha@x.org".to_owned()][..]));
    let data = &got[0].data;
    assert!(data.contains("multipart/alternative"), "{data}");
    assert!(data.contains("text/plain") && data.contains("text/html"));
    assert_eq!(data.matches("<p>hi</p>").count(), 2, "the HTML is the text part too: {data}");
    assert!(data.contains("To: asha@x.org") && data.contains("Subject: "));
    assert!(!got[0].authed, "no login without EMAIL_HOST_USER");
}

#[tokio::test]
async fn attachments_ride_beside_the_body() {
    let fake = Fake::start(&[]).await;
    let pdf = Attachment {
        filename: "Mulearn_Donation_Receipt.pdf".into(),
        content_type: "application/pdf",
        bytes: b"%PDF-1.4".to_vec(),
    };
    smtp::send(Some(&fake.settings()), mail("a@x.org", Body::HtmlWith("<b>thanks</b>".into(), pdf))).await.unwrap();
    let png =
        Attachment { filename: "Asha.png".into(), content_type: "image/png", bytes: vec![0x89, b'P', b'N', b'G'] };
    smtp::send(Some(&fake.settings()), mail("a@x.org", Body::TextWith("Greetings".into(), png))).await.unwrap();
    let got = fake.accepted();
    let (html, text) = (&got[0].data, &got[1].data);
    assert!(html.contains("multipart/mixed") && html.contains("text/html") && !html.contains("text/plain"));
    assert!(html.contains("application/pdf") && html.contains("Mulearn_Donation_Receipt.pdf"));
    assert!(text.contains("text/plain") && !text.contains("text/html") && text.contains("Greetings"));
    assert!(text.contains("image/png") && text.contains("Asha.png"));
}

#[tokio::test]
async fn a_busy_server_is_retried_and_a_refusal_is_not() {
    let fake = Fake::start(&[451, 550]).await;
    let settings = fake.settings();
    let send = || smtp::send(Some(&settings), mail("a@x.org", Body::Html("x".into())));
    let busy = send().await.unwrap_err();
    assert!(busy.retryable());
    assert!(busy.to_string().contains("451") && !busy.to_string().contains("a@x.org"));
    let refused = send().await.unwrap_err();
    assert!(!refused.retryable() && refused.to_string().contains("550"));
    send().await.unwrap();
    assert_eq!(fake.accepted().len(), 1);
}

#[tokio::test]
async fn login_tls_and_missing_settings() {
    let fake = Fake::start(&[]).await;
    let mut login = fake.settings();
    login.login = Some(("mailer".into(), platform::config::Secret::new("pw")));
    smtp::send(Some(&login), mail("a@x.org", Body::Html("x".into()))).await.unwrap();
    assert!(fake.accepted()[0].authed);

    let mut starttls = fake.settings();
    starttls.starttls = true;
    let e = smtp::send(Some(&starttls), mail("a@x.org", Body::Html("x".into()))).await.unwrap_err();
    assert!(e.retryable(), "a server without STARTTLS gets nothing in the clear: {e}");
    assert_eq!(fake.accepted().len(), 1);
    assert_eq!(fake.ehlos(), 2, "STARTTLS greets in the clear first");
    let ssl = platform::config::Smtp { ssl: true, ..fake.settings() };
    assert!(smtp::send(Some(&ssl), mail("a@x.org", Body::Html("x".into()))).await.unwrap_err().retryable());
    assert_eq!(fake.ehlos(), 2, "EMAIL_USE_SSL speaks TLS from the first byte");

    let e = smtp::send(None, mail("a@x.org", Body::Html("x".into()))).await.unwrap_err();
    assert!(!e.retryable() && e.to_string().contains("EMAIL_HOST"));
    let mut bad_from = fake.settings();
    bad_from.from = "not a mailbox".into();
    assert!(!smtp::send(Some(&bad_from), mail("a@x.org", Body::Html("x".into()))).await.unwrap_err().retryable());

    let dead = platform::config::Smtp { port: 9, ..fake.settings() };
    assert!(smtp::send(Some(&dead), mail("a@x.org", Body::Html("x".into()))).await.unwrap_err().retryable());
}

#[test]
fn the_transport_takes_each_tls_mode() {
    let base = platform::config::Smtp {
        host: "smtp.example.org".into(),
        port: 465,
        starttls: false,
        ssl: true,
        login: None,
        from: "a@x.org".into(),
    };
    assert!(smtp::transport(&base).is_ok());
    assert!(smtp::transport(&platform::config::Smtp { ssl: false, starttls: true, ..base.clone() }).is_ok());
    assert!(smtp::transport(&platform::config::Smtp { ssl: false, ..base }).is_ok());
    assert_eq!(smtp::TIMEOUT, std::time::Duration::from_secs(30));
}

#[test]
fn the_context_is_the_template_s_user() {
    let ctx: Map<String, Value> = json!({"email": "a@x.org", "full_name": "Asha"}).as_object().unwrap().clone();
    let a = SendEmailArgs {
        context: ctx,
        subject: "s".into(),
        address: vec!["user_registration.html".into()],
        attachment: None,
    };
    let Body::Html(html) = outgoing(&a, "https://app.example").unwrap().body else { unreachable!() };
    assert!(html.contains("Asha"), "user.full_name renders");
}
