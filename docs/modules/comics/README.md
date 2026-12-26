# muComics: comics, chapters, comments and the reader (`crates/comics`)

muComics publishes comics: an Admin creates a comic for a creator, the creator and their editor contributors write its chapters and pages, readers like, bookmark and comment on published comics and keep their reading place. Comic Admins and Admins moderate comments. The crate ports `api/muComics/`, all 52 operations, uncalled ones included (owner ruling: another app uses it), and adds one route, chapter unarchive (H-Q7).

## Routes

Every path is under `/api/v1/muComics/`. "Optional login" routes read a token when one is sent; a refused token answers 403/1000. "Login" routes answer Django's 403/1000 without a valid token.

| Method | Path | Access | Django view |
|---|---|---|---|
| GET | `comics/genres/` | optional login; Admins also see inactive genres and may filter `is_active` | `GenreListCreateView.get` |
| POST | `comics/genres/` | Admins (`comic.manage`) | `GenreListCreateView.post` |
| GET | `comics/genres/{id}/` | optional login; an inactive genre for Admins only | `GenreDetailView.get` |
| PATCH, DELETE | `comics/genres/{id}/` | Admins | `GenreDetailView` |
| POST | `comics/genres/{id}/reinstate/` | login, Admins | `GenreReinstateView` |
| GET | `comics/` | optional login; visibility below | `ComicListCreateView.get` |
| POST | `comics/` | Admins | `ComicListCreateView.post` |
| GET | `comics/{id}/` | optional login; visibility below | `ComicDetailView.get` |
| PATCH | `comics/{id}/` | the creator or an editor | `ComicDetailView.patch` |
| DELETE | `comics/{id}/` | the creator or Admins (soft delete) | `ComicDetailView.delete` |
| POST | `comics/{id}/publish/`, `archive/`, `unarchive/` | login; the creator or Admins | `ComicPublishView`, `ComicArchiveView`, `ComicUnarchiveView` |
| GET | `comics/{id}/contributors/` | optional login; visibility below | `ComicContributorListView.get` |
| POST | `comics/{id}/contributors/` | the creator or Admins | `ComicContributorListView.post` |
| PATCH, DELETE | `comics/{id}/contributors/{contributor_id}/` | login; the creator or Admins | `ComicContributorDetailView` |
| POST | `comics/{id}/genres/` | login; the creator, an editor or Admins | `ComicGenreListView.post` |
| DELETE | `comics/{id}/genres/{link_id}/` | login; the creator, an editor or Admins | `ComicGenreDetailView.delete` |
| POST | `chapters/upload-url/` | login; the creator or an editor of the comic named, or Admins | `ChapterUploadURLAPI` |
| GET | `chapters/?comic_id=` | login; visibility below | `ChapterListCreateView.get` |
| POST | `chapters/` | login; the creator or an editor | `ChapterListCreateView.post` |
| GET | `chapters/{id}/` | login; visibility below | `ChapterDetailView.get` |
| PATCH | `chapters/{id}/` | login; the creator or an editor | `ChapterDetailView.patch` |
| DELETE | `chapters/{id}/` | login; the creator or Admins (soft delete, with its pages) | `ChapterDetailView.delete` |
| POST | `chapters/{id}/publish/`, `archive/` | login; the creator or Admins | `ChapterPublishView`, `ChapterArchiveView` |
| POST | `chapters/{id}/unarchive/` | login; the creator or Admins | new (H-Q7) |
| GET | `chapters/{id}/pages/` | login; visibility below | `ChapterPageListCreateAPI.get` |
| POST | `chapters/{id}/pages/` | login; the creator or an editor | `ChapterPageListCreateAPI.post` |
| POST | `chapters/{id}/pages/reorder/`, `pages/register/` | login; the creator or an editor | `ChapterPageReorderAPI`, `ChapterRegisterImagesAPI` |
| PATCH, DELETE | `chapters/pages/{id}/` | login; the creator or an editor | `ChapterPageDetailAPI` |
| GET | `comments/comic/{id}/list/`, `comments/chapter/{id}/list/` | anyone (a bad token reads as none); visibility below | `ComicCommentListAPI`, `ChapterCommentListAPI` |
| POST | `comments/comic/{id}/create/`, `comments/chapter/{id}/create/` | login; visibility below; 10 per minute | `ComicCommentCreateAPI`, `ChapterCommentCreateAPI` |
| PATCH, DELETE | `comments/{id}/` | login; the comment's author | `CommentDetailAPI` |
| GET | `comments/admin/` | `comic.moderate` (Comic Admin, Admins) | `AdminCommentListAPI` |
| DELETE | `comments/admin/{id}/` | `comic.moderate` | `AdminCommentDeleteAPI` |
| GET | `reader/me/`, `reader/me/bookmarks/`, `reader/me/progress/` | login | `ReaderDashboardAPI`, `MyBookmarksAPI`, `MyReadingProgressAPI` |
| POST, DELETE | `reader/comics/{id}/likes/`, `reader/comics/{id}/bookmarks/` | login; a published comic to add | `LikeComicAPI`, `BookmarkComicAPI` |
| GET | `reader/comics/{id}/interaction-status/` | login | `InteractionStatusAPI` |
| GET, PUT | `reader/comics/{id}/progress/` | login | `ReadingProgressAPI` |

Other methods answer 405.

## Behaviour

### Who sees and changes what

- **Admins** hold `comic.manage` (a verified `Admins` role). The **creator** is the comic's `created_by` (the account an Admin named at creation); an **editor** holds an `editor` contributor link. Writer, artist and colorist contributors have no extra rights.
- **Visibility (H-Q8, W4-MUC-2).** Drafts and archived comics, unpublished chapters, and everything under them (pages, comments), are seen by the creator, the editors and Admins. Everyone else, logged in or not, sees published chapters of published comics and their comments, and gets Django's not-found answer for the rest. Deleted comments show `[deleted]` and no author.
- **Creator steps (H-Q5, W4-MUC-11).** Publishing, archiving, unarchiving and deleting a comic or chapter, and managing contributors, are for the creator or Admins. Edits of the comic, its chapters and pages stay with the creator and editors, as in Django; genre links and uploads also admit Admins, as in Django.
- **Deleted comics (W4-MUC-9).** A deleted comic hides its chapters, pages and comments from every route: each lookup asks for a live chapter of a live comic.
- **Moderation (H-Q4, W4-MUC-5).** Comic Admin and Admins (exact titles) list every comment, with `comic_id`, `chapter_id`, `user_id`, `include_deleted` and `deleted_only` filters, and remove any comment. A removal writes a `COMIC_COMMENT_REMOVE` audit row (the moderator, the comment, its author) in the same transaction.

### Files and keys (H-Q2, W4-MUC-3)

- An upload stays on disk under `MEDIA_ROOT/comics/chapters/<uuid>.<ext>`; the type comes from the bytes (JPEG, PNG, WebP or GIF up to 5 MB, PDF up to 20 MB). The answer is `{upload_url, image_key}`, the URL being `{BE_DOMAIN_NAME}/muback-media/<key>`.
- An upload names the chapter (`chapter_id`) or the comic (`comic_id`) it is for.
- **Quota:** an account keeps at most **1,000 comic files and 1 GiB**; the next upload is refused with "Upload limit reached: an account may keep 1000 comic files and 1 GB.". The uploader is carried in the file's uuid (a tag keyed by a secret derived from `SECRET_KEY`), so no table records uploads.
- Covers, page images and registered pages take a key of a file the caller uploaded, or this server's URL of one; an unchanged stored value is kept on an edit. A register files at most 200 keys, in one `INSERT`.

### Numbers, order and slugs

- Chapter numbers are decimals shown as `"1.00"`; page numbers start at 1. A number a live chapter of the comic (or page of the chapter) already holds answers DRF's unique-set error, as Django: `{"non_field_errors": ["The fields comic, chapter_number must make a unique set."]}` (`chapter, page_number` for pages). A reorder runs in one transaction: every page moves above the chapter's highest number, then takes its final number (W4-MUC-6). A deleted chapter or page that holds a wanted number is moved out of the way in the same transaction, and a register numbers new pages after the highest number of any row (W4-MUC-7).
- Slugs follow Django's `slugify`, cut to 70 characters, then `-1`, `-2`, … until free, found with one query; a title with no Latin letters or digits uses the row id's first 8 characters; a clash with a concurrent write is retried once (W4-MUC-8).
- Lists keep Django's `sortBy` fields; without one (or with an unknown one) they have a fixed order (W4-MUC-14, W4-MUC-17). A comic's `genres` and `contributors` come in link id order, the order Django's unordered prefetch read them in.

### Comments and the reader

- A comment list page holds top-level comments, newest first, each with its live replies, read with one query for the replies and one batched user and picture lookup per page.
- Creating a comment needs a comic (or chapter) the caller sees, takes at most 10 per account per minute (times `MULEARN_RS_THROTTLE_FACTOR`; DRF's 429 after that, W4-MUC-4), and keeps Django's `comment_count` updates in the same transaction (W4-MUC-12).
- Likes and bookmarks need a published, live comic; a second one answers 409. Removing one that does not exist answers 404. Counters move in the same transaction and never go below 0 (W4-MUC-12).
- Reading progress is one upsert on `uq_reading_progress`, with Django's chapter and page checks; with no progress the GET answers `{}`.

## Differences from Django

| # | Difference |
|---|---|
| W4-MUC-1 | Fixed (details in the confidential notes) |
| W4-MUC-2 | Fixed (details in the confidential notes) |
| W4-MUC-3 | Fixed (details in the confidential notes) |
| W4-MUC-4 | Fixed (details in the confidential notes) |
| W4-MUC-5 | Admins moderate too (H-Q4). |
| W4-MUC-6 | Reordering pages works (Django answered 500 on any swap); a non-integer number is a 400. |
| W4-MUC-7 | Numbers of deleted chapters and pages can be used again (Django answered 500). |
| W4-MUC-8 | Slugs: one query, the id fallback, one retry on a clash. |
| W4-MUC-9 | A deleted comic hides its chapters, pages and comments. |
| W4-MUC-10 | `chapters/{id}/unarchive/` added (H-Q7). |
| W4-MUC-11 | Admins pass every creator-only step (H-Q5). |
| W4-MUC-12 | Counters move as Django moved them; drift is left for a later recount. |
| W4-MUC-13 | Genre create errors answer `statusCode` 400 (Django sent `""`). |
| W4-MUC-14 | The comic, genre and contributor lists fall back to id order without a known `sortBy` (Django left them unordered). |
| W4-MUC-15 | Two requests racing on one genre name: the loser gets the field error "genre with this name already exists." (Django: 500). |
| W4-MUC-16 | Only a unique-key clash answers "Contributor with this role already exists."; other database errors are 500s (Django gave that text for every integrity error). |
| W4-MUC-17 | Chapter and page lists are ordered by number, then id, by default (Django: no order). |
| W4-MUC-18 | The comic comment list leaves out comments of deleted chapters, and of chapters the caller does not see. |
| W4-MUC-19 | A progress PUT whose body is not a JSON object answers 400 "Validation failed." (Django: 500). |
| W4-MUC-20 | A comic's genres and contributors (list, detail and edit answers) come in link id order. Django's had no order; MySQL read contributors by user id. |

Not changed: `reader/me/` counts likes, bookmarks and progress on deleted and unpublished comics, as Django does; the paged bookmark and progress lists leave out deleted comics.

## Tests

- `crates/comics` unit tests and doctests: slugs, states, the visibility and creator rules, upload keys and the quota, the forms, row rendering, page numbering and reorder plans.
- `crates/server/tests/api/comics/`:
  - `genres.rs`, `comic_reads.rs`, `comic_writes.rs`, `contributors.rs`: every genre, comic, contributor and genre-link route for anonymous callers, a refused token, a stranger, the creator, editor and writer contributors, a Comic Admin and Admins; visibility, filters, slugs and the publish, archive and unarchive steps;
  - `chapters.rs`, `pages.rs`, `uploads.rs`: chapter and page access and visibility, deleted comics, the chapter steps with unarchive, reorder swaps, reused numbers, register, upload types, sizes, keys and the quota;
  - `comments.rs`, `moderation.rs`, `reader.rs`: comment lists, replies, deleted comments, counters and the rate limit; moderation filters and its audit row; likes, bookmarks, progress and the reader's own pages.
- Every test makes its own accounts and rows (marked `w4c…`) and removes them; the Comic Admin role is made once per run, owned by the seeded owner of `Admins`.
