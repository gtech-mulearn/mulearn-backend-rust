use super::*;

fn donor(company: &str, address: &str) -> Donor {
    Donor {
        name: "Asha Nair".into(),
        email: "asha@example.org".into(),
        company: company.into(),
        address: address.into(),
        ..Donor::default()
    }
}

fn receipt(d: &Donor) -> Vec<u8> {
    let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap();
    let r = Receipt {
        invoice_number: invoice_number(at),
        date: date(at),
        donor: d,
        paise: 150_050,
        currency: "INR",
        label: one_time_label("one-time"),
        remarks: REMARKS,
    };
    pdf(&r)
}

/// The text of the document (its content stream is not compressed).
fn text(pdf: &[u8]) -> String {
    String::from_utf8_lossy(pdf).into_owned()
}

#[test]
fn the_receipt_carries_django_s_texts() {
    let pdf = receipt(&donor("", "12 MG Road"));
    assert!(pdf.starts_with(b"%PDF-1.4\n") && pdf.ends_with(b"%%EOF\n"));
    let t = text(&pdf);
    for shown in [
        "(INVOICE)",
        "(MULEARN FOUNDATION)",
        "(MUL20260102030405)",
        "(02-Jan-26)",
        "(Asha Nair)",
        "(12 MG Road)",
        "(Sponsorship-Mulearn)",
        "(\\(One Time Donation\\))",
        "(1,500.50)",
        "(Rs. 1,500.50)",
        "(INR One Thousand Five Hundred and Fifty Paise Only)",
        "(Sponsorship for Mulearn)",
        "(Technopark, Trivandrum & ICIC0002534)",
        "(This is a Computer Generated Invoice)",
    ] {
        assert!(t.contains(shown), "{shown} missing");
    }
    assert!(!t.contains("Contact:"), "no company, no contact line");
}

#[test]
fn a_company_names_its_contact_and_the_address_sits_below_it() {
    let address = "A".repeat(40) + &"B".repeat(40) + "C";
    let t = text(&receipt(&donor("Acme Ltd", &address)));
    assert!(t.contains("(Acme Ltd)") && t.contains("(Contact: Asha Nair)"));
    assert!(t.contains(&format!("({})", "A".repeat(40))) && t.contains(&format!("({})", "B".repeat(40))));
    assert!(!t.contains("(C)"), "two address lines at most");
    // Consignee: contact 37 points down, address from 49 (Django drew it at 37, over the contact).
    let top = A4_TOP - 30.0 - 80.0;
    assert!(t.contains(&format!("1 0 0 1 35 {} Tm (Contact: Asha Nair)", num(top - 37.0))));
    assert!(t.contains(&format!("1 0 0 1 35 {} Tm ({})", num(top - 49.0), "A".repeat(40))));
}

const A4_TOP: f64 = platform::pdf::A4.1 - 30.0;

/// A coordinate as the page writes it (at most three decimals).
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[test]
fn words_follow_the_indian_system() {
    assert_eq!(words(100), "One Only");
    assert_eq!(words(1_000_000_000), "One Crore Only");
    assert_eq!(words(1_234_567_800), "One Crore Twenty Three Lakh Forty Five Thousand Six Hundred Seventy Eight Only");
    assert_eq!(words(10_000_000_000_000), "Ten Thousand Crore Only");
    assert_eq!(words(11_500), "One Hundred Fifteen Only");
    assert_eq!(words(2_000_001), "Twenty Thousand and One Paise Only");
    assert_eq!(words(99), " and Ninety Nine Paise Only", "Django's text below one rupee");
}

#[test]
fn labels_follow_python_s_casing() {
    assert_eq!(one_time_label("monthly"), "Monthly Donation");
    assert_eq!(recurring_label("yearly"), "Yearly Recurring Donation");
    assert_eq!(recurring_label(""), " Recurring Donation");
    assert_eq!(title("ONE time-x"), "One Time-X");
    assert_eq!(capitalize("mONTHLY"), "Monthly");
}
