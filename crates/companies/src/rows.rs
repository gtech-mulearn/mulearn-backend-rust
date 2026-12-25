//! A company row with its owner and place names, and the shapes Django's
//! serializers give it (serializers.py:284-500): the write responses, the
//! detail, the admin list and the public profile.

use chrono::NaiveDateTime;
use platform::py;
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};
use site::json_text;

/// `SELECT … FROM company c` with the owner (`u`) and the district → zone
/// → state → country names, as the serializers read them.
pub const SELECT: &str = "SELECT c.id, c.company_user_id, c.org_id, c.name, c.logo, c.description, c.short_pitch,
    c.industry_sector, c.website_link, c.email, c.slug, c.status, c.location, c.district_id, c.state_id,
    c.country_id, c.legal_name, c.registration_number, c.tax_id, c.company_size, c.linkedin_url,
    c.verification_document_url, c.verification_requested_at, c.verified_at, c.rejection_reason, c.created_at,
    c.updated_at, c.founded_year, c.remote_policy, c.culture_text, CAST(c.tech_stack AS CHAR) AS tech_stack,
    CAST(c.perks AS CHAR) AS perks, CAST(c.testimonials AS CHAR) AS testimonials,
    CAST(c.gallery AS CHAR) AS gallery, c.publish_impact_report, u.full_name AS owner_name, u.email AS owner_email,
    d.name AS district_name, st.name AS state_name, co.name AS country_name
    FROM company c
    LEFT JOIN `user` u ON u.id = c.company_user_id
    LEFT JOIN district d ON d.id = c.district_id
    LEFT JOIN zone z ON z.id = d.zone_id
    LEFT JOIN state st ON st.id = z.state_id
    LEFT JOIN country co ON co.id = st.country_id";

/// The joins of [`SELECT`] a filter on the place may need, for counts.
pub const FROM: &str =
    "FROM company c LEFT JOIN district d ON d.id = c.district_id LEFT JOIN zone z ON z.id = d.zone_id
    LEFT JOIN state st ON st.id = z.state_id";

/// One company as [`SELECT`] reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub company_user_id: String,
    pub org_id: Option<String>,
    pub name: String,
    pub logo: Option<String>,
    pub description: String,
    pub short_pitch: Option<String>,
    pub industry_sector: Option<String>,
    pub website_link: Option<String>,
    pub email: Option<String>,
    pub slug: String,
    pub status: String,
    pub location: Option<String>,
    pub district_id: Option<String>,
    pub state_id: Option<String>,
    pub country_id: Option<String>,
    pub legal_name: Option<String>,
    pub registration_number: Option<String>,
    pub tax_id: Option<String>,
    pub company_size: Option<String>,
    pub linkedin_url: Option<String>,
    pub verification_document_url: Option<String>,
    pub verification_requested_at: Option<NaiveDateTime>,
    pub verified_at: Option<NaiveDateTime>,
    pub rejection_reason: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub founded_year: Option<u16>,
    pub remote_policy: Option<String>,
    pub culture_text: Option<String>,
    pub tech_stack: Option<String>,
    pub perks: Option<String>,
    pub testimonials: Option<String>,
    pub gallery: Option<String>,
    pub publish_impact_report: bool,
    pub owner_name: Option<String>,
    pub owner_email: Option<String>,
    pub district_name: Option<String>,
    pub state_name: Option<String>,
    pub country_name: Option<String>,
}

/// `normalize_json_array`: a list as stored, `[]` for null or `""`, else
/// the value in a list.
///
/// ```
/// use companies::rows::normalize_array;
/// use serde_json::json;
/// assert_eq!(normalize_array(json!(["a"])), json!(["a"]));
/// assert_eq!(normalize_array(json!(null)), json!([]));
/// assert_eq!(normalize_array(json!("")), json!([]));
/// assert_eq!(normalize_array(json!("perk")), json!(["perk"]));
/// ```
pub fn normalize_array(value: Value) -> Value {
    match value {
        Value::Array(_) => value,
        Value::Null => json!([]),
        Value::String(ref s) if s.is_empty() => json!([]),
        other => json!([other]),
    }
}

/// `round(filled / 18 * 100)` of the 18 `COMPLETENESS_FIELDS` (no ties
/// exist, so rounding is plain).
///
/// ```
/// assert_eq!(companies::rows::completeness(0), 0);
/// assert_eq!(companies::rows::completeness(1), 6);
/// assert_eq!(companies::rows::completeness(9), 50);
/// assert_eq!(companies::rows::completeness(18), 100);
/// ```
pub fn completeness(filled: usize) -> u32 {
    let filled = u32::try_from(filled.min(18)).unwrap_or(18);
    (filled * 100 * 2 + 18) / 36
}

/// The company `id`.
///
/// # Errors
/// A failed query.
pub async fn by_id(conn: &mut sqlx::MySqlConnection, id: &str) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE c.id = ?"))).bind(id).fetch_optional(conn).await
}

/// The company `user_id` owns (the first registered, as Django's `.first()`
/// on its one row).
///
/// # Errors
/// A failed query.
pub async fn owned(conn: &mut sqlx::MySqlConnection, user_id: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE c.company_user_id = ? ORDER BY c.created_at, c.id LIMIT 1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await
}

/// The registration message while a company waits for review.
pub const SLA: &str = "Registrations are typically reviewed within 3 business days.";

impl Row {
    fn json(raw: Option<&String>) -> Value {
        json_text(raw.map(String::as_str))
    }

    /// The fields of `CompanyRegisterSerializer`/`CompanyUpdateSerializer`,
    /// as a write answers them.
    pub fn written(&self) -> Value {
        json!({
            "name": self.name,
            "logo": self.logo,
            "description": self.description,
            "short_pitch": self.short_pitch,
            "industry_sector": self.industry_sector,
            "website_link": self.website_link,
            "email": self.email,
            "location": self.location,
            "district_id": self.district_id,
            "state_id": self.state_id,
            "country_id": self.country_id,
            "legal_name": self.legal_name,
            "registration_number": self.registration_number,
            "tax_id": self.tax_id,
            "company_size": self.company_size,
            "linkedin_url": self.linkedin_url,
            "verification_document_url": self.verification_document_url,
            "founded_year": self.founded_year,
            "remote_policy": self.remote_policy,
            "culture_text": self.culture_text,
            "tech_stack": Self::json(self.tech_stack.as_ref()),
            "perks": Self::json(self.perks.as_ref()),
            "testimonials": Self::json(self.testimonials.as_ref()),
            "gallery": Self::json(self.gallery.as_ref()),
        })
    }

    /// How many of the 18 completeness fields hold a truthy value.
    pub fn filled(&self) -> usize {
        let texts = [
            &self.logo,
            &Some(self.description.clone()),
            &self.short_pitch,
            &self.industry_sector,
            &self.website_link,
            &self.location,
            &self.legal_name,
            &self.registration_number,
            &self.company_size,
            &self.linkedin_url,
            &self.verification_document_url,
            &self.remote_policy,
            &self.culture_text,
        ];
        let jsons = [&self.tech_stack, &self.perks, &self.testimonials, &self.gallery];
        texts.iter().filter(|t| t.as_deref().is_some_and(|s| !s.is_empty())).count()
            + usize::from(self.founded_year.is_some_and(|y| y != 0))
            + jsons.iter().filter(|j| py::truthy(&Self::json(j.as_ref()))).count()
    }

    /// `CompanyDetailSerializer`.
    pub fn detail(&self) -> Value {
        json!({
            "id": self.id,
            "company_user_id": self.company_user_id,
            "company_user_name": self.owner_name,
            "company_user_email": self.owner_email,
            "name": self.name,
            "logo": self.logo,
            "description": self.description,
            "short_pitch": self.short_pitch,
            "industry_sector": self.industry_sector,
            "website_link": self.website_link,
            "email": self.email,
            "slug": self.slug,
            "status": self.status,
            "location": self.location,
            "district": self.district_id,
            "district_name": self.district_name,
            "state": self.state_id,
            "country": self.country_id,
            "company_size": self.company_size,
            "linkedin_url": self.linkedin_url,
            "founded_year": self.founded_year,
            "remote_policy": self.remote_policy,
            "culture_text": self.culture_text,
            "tech_stack": Self::json(self.tech_stack.as_ref()),
            "perks": normalize_array(Self::json(self.perks.as_ref())),
            "testimonials": normalize_array(Self::json(self.testimonials.as_ref())),
            "gallery": normalize_array(Self::json(self.gallery.as_ref())),
            "rejection_reason": self.rejection_reason,
            "verification_requested_at": self.verification_requested_at.map(drf_datetime),
            "verified_at": self.verified_at.map(drf_datetime),
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
            "profile_completeness": completeness(self.filled()),
            "verification_sla_message": (self.status == "pending").then_some(SLA),
            "publish_impact_report": self.publish_impact_report,
        })
    }

    /// The admin detail: [`Self::detail`] with the review fields the admin
    /// sheet reads (W4-COM-5).
    pub fn admin_detail(&self) -> Value {
        let mut v = self.detail();
        if let Some(map) = v.as_object_mut() {
            map.insert("verification_document_url".into(), json!(self.verification_document_url));
            map.insert("legal_name".into(), json!(self.legal_name));
            map.insert("registration_number".into(), json!(self.registration_number));
            map.insert("tax_id".into(), json!(self.tax_id));
        }
        v
    }

    /// `CompanyListSerializer`.
    pub fn list_item(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "slug": self.slug,
            "status": self.status,
            "email": self.email,
            "company_user_id": self.company_user_id,
            "company_user_name": self.owner_name,
            "industry_sector": self.industry_sector,
            "company_size": self.company_size,
            "location": self.location,
            "district_name": self.district_name,
            "state_name": self.state_name,
            "country_name": self.country_name,
            "verification_requested_at": self.verification_requested_at.map(drf_datetime),
            "verified_at": self.verified_at.map(drf_datetime),
        })
    }

    /// `PublicCompanyProfileSerializer`, given the two summaries.
    pub fn public(&self, collaboration: Value, impact: Value) -> Value {
        let mut map = Map::new();
        let pairs = [
            ("id", json!(self.id)),
            ("name", json!(self.name)),
            ("slug", json!(self.slug)),
            ("logo", json!(self.logo)),
            ("description", json!(self.description)),
            ("short_pitch", json!(self.short_pitch)),
            ("industry_sector", json!(self.industry_sector)),
            ("website_link", json!(self.website_link)),
            ("email", json!(self.email)),
            ("location", json!(self.location)),
            ("district_name", json!(self.district_name)),
            ("state_name", json!(self.state_name)),
            ("country_name", json!(self.country_name)),
            ("company_size", json!(self.company_size)),
            ("linkedin_url", json!(self.linkedin_url)),
            ("founded_year", json!(self.founded_year)),
            ("remote_policy", json!(self.remote_policy)),
            ("culture_text", json!(self.culture_text)),
            ("tech_stack", Self::json(self.tech_stack.as_ref())),
            ("perks", normalize_array(Self::json(self.perks.as_ref()))),
            ("testimonials", normalize_array(Self::json(self.testimonials.as_ref()))),
            ("gallery", normalize_array(Self::json(self.gallery.as_ref()))),
            ("verified_since", json!(self.verified_at.map(drf_datetime))),
            ("collaboration_summary", collaboration),
            ("impact_summary", impact),
        ];
        for (k, v) in pairs {
            map.insert(k.to_owned(), v);
        }
        Value::Object(map)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample() -> Row {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(10, 0, 0).unwrap();
        Row {
            id: "c1".into(),
            company_user_id: "u1".into(),
            org_id: None,
            name: "Acme".into(),
            logo: None,
            description: "We build".into(),
            short_pitch: Some(String::new()),
            industry_sector: Some("Tech".into()),
            website_link: None,
            email: None,
            slug: "acme".into(),
            status: "pending".into(),
            location: None,
            district_id: None,
            state_id: None,
            country_id: None,
            legal_name: None,
            registration_number: None,
            tax_id: Some("T".into()),
            company_size: None,
            linkedin_url: None,
            verification_document_url: Some("https://a.io/doc".into()),
            verification_requested_at: Some(at),
            verified_at: None,
            rejection_reason: None,
            created_at: at,
            updated_at: at,
            founded_year: Some(0),
            remote_policy: None,
            culture_text: None,
            tech_stack: Some("[]".into()),
            perks: Some("\"free lunch\"".into()),
            testimonials: None,
            gallery: Some("[{\"image_url\": \"https://a.io/g.png\"}]".into()),
            publish_impact_report: false,
            owner_name: Some("Owner".into()),
            owner_email: Some("o@a.io".into()),
            district_name: None,
            state_name: None,
            country_name: None,
        }
    }

    #[test]
    fn completeness_counts_truthy_fields() {
        let r = sample();
        // description, industry_sector, verification_document_url, perks, gallery.
        assert_eq!(r.filled(), 5);
        let d = r.detail();
        assert_eq!(d["profile_completeness"], 28);
        assert_eq!(d["verification_sla_message"], SLA);
        assert_eq!(d["perks"], json!(["free lunch"]));
        assert_eq!(d["testimonials"], json!([]));
        assert_eq!(d["created_at"], "2026-12-25T10:00:00Z");
    }

    #[test]
    fn the_admin_detail_adds_the_review_fields() {
        let mut r = sample();
        r.status = "verified".into();
        let d = r.admin_detail();
        assert_eq!(d["verification_document_url"], "https://a.io/doc");
        assert_eq!(d["tax_id"], "T");
        assert_eq!(d["verification_sla_message"], Value::Null);
        assert!(r.detail().get("tax_id").is_none());
    }

    #[test]
    fn writes_answer_the_stored_json() {
        let w = sample().written();
        assert_eq!(w["perks"], json!("free lunch"));
        assert_eq!(w["tech_stack"], json!([]));
        assert_eq!(w.as_object().unwrap().len(), crate::form::NAMES.len());
    }

    #[test]
    fn the_public_shape_keeps_django_order() {
        let p = sample().public(json!({"total_partnerships": 0}), Value::Null);
        let keys: Vec<&String> = p.as_object().unwrap().keys().collect();
        assert_eq!(keys.first().map(|k| k.as_str()), Some("id"));
        assert_eq!(keys.last().map(|k| k.as_str()), Some("impact_summary"));
        assert_eq!(keys.len(), 25);
        assert!(p.get("tax_id").is_none() && p.get("verification_document_url").is_none());
    }
}
