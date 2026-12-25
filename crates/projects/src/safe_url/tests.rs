//! Django's own cases (`api/dashboard/problem_statement/tests/test_url_validator.py`)
//! and the message each check gives.

use super::*;
use proptest::prelude::*;

fn check(v: &str) -> Result<String, String> {
    validate_safe_url(v, MAX_LEN, SUBMISSION_EXAMPLE)
}

#[test]
fn django_accepts() {
    for url in [
        "https://github.com/user/repo",
        "https://github.com/user/repo#readme",
        "https://example.com/a;b?x=1&y=2",
        "https://sub.domain.co.in:8443/path",
        "HTTPS://GitHub.com/User/Repo",
        "https://xn--80ak6aa92e.com/",
        "https://münchen.de/projekt",
        "https://my-project.vercel.app/",
        "https://github.com:443/user/repo",
        "  https://github.com/user/repo  ",
    ] {
        assert_eq!(check(url).as_deref(), Ok(url.trim()), "{url}");
    }
}

#[test]
fn django_rejects() {
    let long = format!("https://github.com/{}", "a".repeat(500));
    let label = format!("https://{}.com/", "a".repeat(64));
    for url in [
        "",
        "   ",
        "javascript:alert(1)",
        "JavaScript://github.com/%0aalert(1)",
        "data:text/html,<script>alert(1)</script>",
        "vbscript:msgbox(1)",
        "file:///etc/passwd",
        "ftp://example.com/x",
        "http://github.com/user/repo",
        "github.com/user/repo",
        "//github.com/user/repo",
        "https://",
        "https:///path-only",
        "https://user:pass@github.com/",
        "https://@github.com/",
        "https://github.com@evil.com/",
        "https://evil.com\\@github.com/",
        "https:\\\\evil.com",
        "https://github.com/a b",
        "https://github.com/\tx",
        "https://github.com/\x00",
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://[::1/",
        "https://2130706433/",
        "https://0x7f000001/",
        "https://127.1/",
        "https://localhost/",
        "https://intranet/",
        "https://github.com./",
        &long,
        "https://example.com:abc/",
        "https://example.com:0/",
        "https://example.com:99999/",
        "https://a..com/",
        "https://.github.com/",
        "https://-github.com/",
        "https://github-.com/",
        "https://git_hub.com/",
        &label,
    ] {
        assert!(check(url).is_err(), "{url:?} passed");
    }
}

#[test]
fn each_check_has_its_message() {
    let e = |v: &str| check(v).unwrap_err();
    assert_eq!(e("  "), "Link is required.");
    assert_eq!(
        e(&format!("https://a.com/{}", "x".repeat(490))),
        "Value exceeds maximum allowed length of 500 characters."
    );
    assert_eq!(e("https://a.com/\x7f"), "Link must not contain spaces or control characters.");
    assert_eq!(e("https://a.com/a\u{a0}b"), "Link must not contain spaces or control characters.");
    assert_eq!(e("https://a.com\\x"), "Link must not contain backslashes.");
    assert_eq!(e("https:/a.com"), "Enter a full link starting with https:// (e.g. https://github.com/you/project).");
    assert_eq!(e("https://[::1/"), "Enter a valid link.");
    assert_eq!(e("https://[127.0.0.1]/"), "Enter a valid link.", "an IPv4 address in brackets");
    assert_eq!(e("https://x[::1]/"), "Enter a valid link.", "text before the bracket");
    assert_eq!(e("https://[::1]x/"), "Enter a valid link.", "text after the bracket");
    assert_eq!(e("https://a[b]@github.com/"), "Enter a valid link.", "brackets in the user info");
    assert_eq!(e("https://a\u{2100}b.com/"), "Enter a valid link.", "℀ is a/c under NFKC");
    assert_eq!(e("https:///x"), "Link must include a domain.");
    assert_eq!(e("https://:443/"), "Link must include a domain.");
    assert_eq!(e("https://u@github.com/"), "Link must not contain credentials.");
    assert_eq!(e("https://github.com:0/"), "Link has an invalid port.");
    assert_eq!(e("https://github.com:６/"), "Link has an invalid port.", "non-ASCII digits");
    assert_eq!(
        e("https://[::1]:8/"),
        "Link must use a domain name, not an IP address (e.g. https://github.com/you/project)."
    );
    assert_eq!(
        e("https://10.0.0.1/"),
        "Link must use a domain name, not an IP address (e.g. https://github.com/you/project)."
    );
    assert_eq!(e("https://a..com/"), "Link has an invalid domain name.");
    assert_eq!(e("https://git_hub.com/"), "Link has an invalid domain name.");
    assert_eq!(e(&format!("https://{}.com/", vec!["a".repeat(60); 5].join("."))), "Link has an invalid domain name.");
    assert_eq!(e("https://localhost/"), "Link must use a public domain name (e.g. https://github.com/you/project).");
    assert_eq!(e("https://127.1/"), "Link must use a public domain name (e.g. https://github.com/you/project).");
    assert_eq!(e("https://[v1.x]/"), "Link must use a public domain name (e.g. https://github.com/you/project).");
    assert_eq!(
        validate_safe_url("x", 5, "https://e.g").unwrap_err(),
        "Enter a full link starting with https:// (e.g. https://e.g)."
    );
}

#[test]
fn ports_read_as_python_reads_them() {
    let port = |rest: &str| Netloc::split(rest).unwrap().port();
    assert_eq!(port("a.com:8443"), Some(8443));
    assert_eq!(port("a.com:"), None);
    assert_eq!(port("a.com"), None);
    assert_eq!(port("a.com:65535"), Some(65535));
    assert_eq!(port("a.com:65536"), Some(0));
    assert_eq!(port("a.com:-1"), Some(0));
    assert_eq!(port("[::1]:7"), Some(7));
    assert_eq!(check("https://a.com:/x").as_deref(), Ok("https://a.com:/x"));
}

#[test]
fn tld_and_label_rules() {
    assert!(is_tld("com") && is_tld("xn--p1ai") && !is_tld("c") && !is_tld("c0m") && !is_tld("xn--"));
    assert!(is_tld(&"a".repeat(63)) && !is_tld(&"a".repeat(64)));
    assert!(is_tld(&format!("xn--{}", "a".repeat(59))) && !is_tld(&format!("xn--{}", "a".repeat(60))));
    assert!(is_host_label("a") && is_host_label("a-b") && !is_host_label("-a") && !is_host_label("a-"));
    assert!(
        !is_host_label("") && !is_host_label("A") && is_host_label(&"a".repeat(63)) && !is_host_label(&"a".repeat(64))
    );
    assert!(is_control('\x0b') && !is_control('\n') && !is_control('a'));
}

proptest! {
    #[test]
    fn plain_github_links_pass_and_come_back_trimmed(path in "[a-zA-Z0-9/_-]{0,40}", pad in " {0,3}") {
        let url = format!("{pad}https://github.com/{path}{pad}");
        prop_assert_eq!(check(&url), Ok(format!("https://github.com/{path}")));
    }

    #[test]
    fn other_schemes_never_pass(scheme in "[a-z]{1,8}", rest in "[a-z./]{0,20}") {
        prop_assume!(scheme != "https");
        let url = format!("{scheme}://{rest}");
        prop_assert!(check(&url).is_err());
    }
}
