//! Interest-group cover and icon images, and the short IG object that
//! carries them (`MinimalIGSerializer`).
//!
//! An image is the first attached media asset of the group for that role
//! (`media_attachment` by `sort_order`, `created_at`, `id`; Django
//! `media_service.get_media`). A group without one falls back to the file
//! uploaded before media assets existed, `interest_group/<role>/<id>.png`.
//! [`load`] answers for many groups with one query and one blocking task.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::MySqlPool;

use crate::media::{MediaStore, Picture};
use crate::sql::marks;

/// The four image fields of an interest group.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IgImages {
    /// Media asset of the cover, if any.
    pub cover_media_id: Option<String>,
    /// Media asset of the icon, if any.
    pub icon_media_id: Option<String>,
    /// Cover URL: the asset's, else the legacy file's.
    pub cover_image: Option<String>,
    /// Icon URL: the asset's, else the legacy file's.
    pub icon_image: Option<String>,
}

/// `{id, name, cover_media_id, icon_media_id, cover_image, icon_image}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MinimalIg {
    /// Group id.
    pub id: String,
    /// Group name.
    pub name: String,
    /// Images.
    #[serde(flatten)]
    pub images: IgImages,
}

impl MinimalIg {
    /// The object for one group, with its images from a [`load`] result.
    pub fn new(id: &str, name: &str, images: &ImageMap) -> Self {
        Self { id: id.to_owned(), name: name.to_owned(), images: images.get(id) }
    }
}

/// Images per group id, as [`load`] and [`assemble`] return them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageMap(HashMap<String, IgImages>);

impl ImageMap {
    /// The images of one group (none when it was not loaded).
    pub fn get(&self, id: &str) -> IgImages {
        self.0.get(id).cloned().unwrap_or_default()
    }
}

/// Builds the image fields from attached assets (`(target_id, role, media_id)`
/// in slot order) and a test for legacy files. Pure; [`load`] feeds it.
///
/// ```
/// use platform::media::Picture;
/// let m = platform::media::MediaStore::new("/srv", "https://api.example").with_public_base("https://img.example");
/// let rows = vec![("g1".into(), "cover".into(), "m2".into()), ("g1".into(), "cover".into(), "m9".into())];
/// let legacy = |kind, id: &str| kind == Picture::IgIcon && id == "g1";
/// let got = platform::ig_media::assemble(&m, &["g1".into(), "g2".into()], &rows, legacy);
/// assert_eq!(got.get("g1").cover_image.as_deref(), Some("https://img.example/v1/media/m2"));
/// assert_eq!(got.get("g1").icon_image.as_deref(), Some("https://api.example/muback-media/interest_group/icon/g1.png"));
/// assert_eq!(got.get("g2"), platform::ig_media::IgImages::default());
/// ```
pub fn assemble(
    media: &MediaStore,
    ids: &[String],
    rows: &[(String, String, String)],
    legacy: impl Fn(Picture, &str) -> bool,
) -> ImageMap {
    let mut first: HashMap<(&str, &str), &str> = HashMap::new();
    for (target, role, media_id) in rows {
        first.entry((target.as_str(), role.as_str())).or_insert(media_id.as_str());
    }
    ImageMap(
        ids.iter()
            .map(|id| {
                let pick = |role: &str, kind: Picture| {
                    let asset = first.get(&(id.as_str(), role)).map(|m| (*m).to_owned());
                    let url = match &asset {
                        Some(m) => Some(media.asset_url(m)),
                        None => legacy(kind, id).then(|| media.url(kind, id)),
                    };
                    (asset, url)
                };
                let (cover_media_id, cover_image) = pick("cover", Picture::IgCover);
                let (icon_media_id, icon_image) = pick("icon", Picture::IgIcon);
                (id.clone(), IgImages { cover_media_id, icon_media_id, cover_image, icon_image })
            })
            .collect(),
    )
}

/// Images of every listed group (duplicates and empty ids are ignored).
///
/// # Errors
/// A failed query.
pub async fn load(pool: &MySqlPool, media: &MediaStore, ids: &[&str]) -> sqlx::Result<ImageMap> {
    let mut seen = HashSet::new();
    let ids: Vec<String> =
        ids.iter().filter(|id| !id.is_empty() && seen.insert(**id)).map(|id| (*id).to_owned()).collect();
    if ids.is_empty() {
        return Ok(ImageMap::default());
    }
    let list = marks(ids.len());
    let sql = format!(
        "SELECT a.target_id, a.role, a.media_id FROM media_attachment a
         JOIN media_asset m ON m.id = a.media_id
         WHERE a.target_type = 'interest_group' AND a.role IN ('cover', 'icon') AND m.status = 'ATTACHED'
           AND a.target_id IN ({list})
         ORDER BY a.target_id, a.sort_order, a.created_at, a.id"
    );
    let mut query = sqlx::query_as::<_, (String, String, String)>(sqlx::AssertSqlSafe(sql));
    for id in &ids {
        query = query.bind(id);
    }
    // The collation also returns rows whose id or role differ in case;
    // Django's dict lookups (and `assemble`) match them exactly.
    let rows: Vec<(String, String, String)> = query.fetch_all(pool).await?;
    let with_asset: HashSet<(String, String)> = rows.iter().map(|(t, r, _)| (t.clone(), r.clone())).collect();
    let need = |role: &str| -> Vec<String> {
        ids.iter().filter(|id| !with_asset.contains(&((*id).clone(), role.to_owned()))).cloned().collect()
    };
    let (covers, icons) = (need("cover"), need("icon"));
    let store = media.clone();
    let (legacy_covers, legacy_icons) = tokio::task::spawn_blocking(move || {
        let present = |kind: Picture, ids: Vec<String>| -> HashSet<String> {
            ids.into_iter().filter(|id| store.path(kind, id).is_some_and(|p| p.try_exists().unwrap_or(false))).collect()
        };
        (present(Picture::IgCover, covers), present(Picture::IgIcon, icons))
    })
    .await
    .unwrap_or_default();
    Ok(assemble(media, &ids, &rows, |kind, id| match kind {
        Picture::IgCover => legacy_covers.contains(id),
        _ => legacy_icons.contains(id),
    }))
}
