# Projects: showcase and problem statements (`crates/projects`)

The projects module serves the learners' project showcase (a project with its logo, images, links, skills, team, votes and comments) and problem statements: companies and Admins write them, learners try them and submit a solution link. It ports `api/dashboard/projects/` and `api/dashboard/problem_statement/`.

This is not the `groups` crate's `projects` module, which serves interest-group impact projects; this one reads the `projects` table.

## Routes

Every path is under `/api/v1/dashboard/`. 39 operations; the 8 method and path pairs Django could never serve answer 405.

| Method | Path | Access | Django view | Answer |
|---|---|---|---|---|
| GET | `projects/` | login | `projects_view.py::ProjectsAPIView.get` | `{data: [Project], pagination}` |
| POST | `projects/` | login | `ProjectsAPIView.post` | `{Project}` |
| GET | `projects/{id}/` | login, visible project | `ProjectDetailAPIView.get` | `{Project}` |
| PUT | `projects/{id}/` | owner | `ProjectDetailAPIView.put` | `{Project}` |
| DELETE | `projects/{id}/` | owner or Admins | `ProjectDetailAPIView.delete` | "Project deleted successfully" |
| PATCH | `projects/{id}/status/` | owner | `ProjectStatusAPI.patch` | `{Project}` |
| GET | `projects/{id}/members/` | login, visible project | `ProjectMemberAPI.get` | `[Member]` |
| POST | `projects/{id}/members/` | owner | `ProjectMemberAPI.post` | `{Member}` |
| DELETE | `projects/{id}/members/{member_id}/` | owner, or the member | `ProjectMemberAPI.delete` | message |
| POST | `projects/vote/` | login, a published project of someone else's | `ProjectVoteAPI.post` | `{Vote}` |
| DELETE | `projects/vote/{vote_id}/` | the voter | `ProjectVoteAPI.delete` | message |
| POST | `projects/comment/` | login, a published project | `ProjectCommentAPI.post` | `{Comment}` |
| PUT | `projects/comment/{comment_id}/` | the author | `ProjectCommentAPI.put` | `{Comment}` |
| DELETE | `projects/comment/{comment_id}/` | the author, the project's owner or Admins | `ProjectCommentAPI.delete` | "comment deleted successfully" |
| GET, POST | `problem-statements/company/` | `company.workspace` and a verified company of the caller's | `manage_views.py::CompanyProblemStatementListAPI` | page / statement |
| GET, PATCH, DELETE | `problem-statements/company/{id}/` | as above | `CompanyProblemStatementDetailAPI` | statement / message |
| POST | `problem-statements/company/{id}/publish/`, `…/unpublish/` | as above | `CompanyProblemStatementPublishAPI`, `…UnpublishAPI` | statement |
| GET | `problem-statements/company/{id}/interactions/` | as above | `CompanyProblemStatementInteractionsAPI` | `{counts, data, pagination}` |
| GET, POST | `problem-statements/admin/` | `problem_statement.admin` | `AdminProblemStatementListAPI` | page / statement |
| GET, PATCH, DELETE | `problem-statements/admin/{id}/` | as above | `AdminProblemStatementDetailAPI` | statement / message |
| POST | `problem-statements/admin/{id}/publish/`, `…/unpublish/` | as above | `AdminProblemStatementPublishAPI`, `…UnpublishAPI` | statement |
| GET | `problem-statements/admin/{id}/interactions/` | as above | `AdminProblemStatementInteractionsAPI` | `{counts, data, pagination}` |
| DELETE | `problem-statements/admin/{id}/interactions/{user_id}/` | as above | `AdminProblemStatementInteractionDetailAPI` | "Interaction removed." |
| GET | `problem-statements/`, `problem-statements/{id}/` | public; a login adds `my_interaction` | `learner_views.py::ProblemStatementListAPI`, `…DetailAPI` | page / statement |
| GET, PUT, DELETE | `problem-statements/{id}/interaction/` | login | `ProblemStatementInteractionAPI` | interaction / message |
| GET | `problem-statements/{id}/interaction/counts/` | login | `ProblemStatementInteractionCountsAPI` | `{Trying, Submitted}` |
| PUT, DELETE | `problem-statements/{id}/submission/` | login | `ProblemStatementSubmissionAPI` | interaction / message |

Answer 405: DELETE `projects/{id}/members/`; GET and POST `projects/{id}/members/{member_id}/`; DELETE `projects/vote/`; POST `projects/vote/{vote_id}/`; PUT and DELETE `projects/comment/`; POST `projects/comment/{comment_id}/`.

## Behaviour

### Projects

- Published projects are visible to every login; a draft or archived project only to its owner and its linked members. Anyone else gets 400 "project not found" on a read or a vote, an empty member list, and DRF's "Invalid pk" on a comment. `?status=` narrows the visible set; `?muid=` lists the projects made by or with that person; `created_by`, the search over title and description, and the `created_at` and `upvotes` sorts are Django's.
- A list page loads each child kind (images, links, skills, members, votes, comments) in one query for the whole page, and every user picture in one batch.
- A create or edit is one transaction: the row, its images, links and skills. The owner's project row is locked first. Title and description are required on create.
- Links are a JSON list of `{label, url, position}`; each item is type-checked, the label is at most 50 characters, and the URL must pass the same check as problem-statement submissions (`https://` only). A missing position is the item's index; links are shown by position.
- Skill ids are a JSON list; repeats count once, and unknown ids are listed in the error.
- Files go through `platform::media`: a logo of at most 5 MB, at most 10 images of 1 KB to 5 MB, each checked from its bytes (gif, jpg, png, webp), stored under a name the server chooses. An edit that sends images replaces them all; an empty `logo` clears it. Files a commit replaces or a delete removes are deleted from disk after the commit; files of a refused request are never kept. Names Django chose are left alone.
- A delete writes a `PROJECT_DELETE` audit row (subject: the owner) and removes the project's members, votes and comments with it.

### Team, votes and comments

- The owner adds a μLearn account (by muid or id) or an external name. An added account gets an in-app notification, "Added to a project": "You were added to the project "{title}".", written after the commit. A member may remove themself.
- One vote per person and project (`upvote` or `downvote`). Votes on one's own project ("you cannot vote on your own project") or on a project that is not published ("only published projects take votes and comments") are refused. Votes keep the voter's name.
- Comments are at most 2000 characters. An edit changes only the text: the project cannot be changed. The author, the project's owner and Admins may delete a comment; anyone else gets 400 "comment not found or not owned".

### Problem statements: company and admin

- A company caller needs `company.workspace` and a verified, not deleted company whose `company_user_id` is the caller (the first by id); without one the answer is 403 "Verified company profile not found or access denied.". It sees and changes only its company's statements; any other id is 404 "Problem statement not found.".
- An admin may link a statement to a verified company or a community (not both), and name a person it is on behalf of (`muid`; blank clears it). Linked rows are locked while checked.
- New statements are drafts. Publish, unpublish and delete lock the statement's row and check the status and deadline read there: "Problem statement is already published.", "Only a published problem statement can be unpublished.", "Cannot publish a problem statement whose deadline has passed." are 409.
- Publish and unpublish write a `PROBLEM_STATEMENT_PUBLISH` audit row (old and new status); delete writes `PROBLEM_STATEMENT_DELETE` and removes the interactions.
- `?status=` and `?source=` match without regard to case.
- Notifications, written after the commit, as Django's: the person named ("Problem statement drafted for you" on create, "Added to a problem statement" on an edit that names someone new); on an admin create for a company, the company's user ("Problem statement created for your company"); on an admin edit, the companies concerned ("… was assigned to your company", "… was moved from your company", "Your company's problem statement was updated", with the title before the edit).

### Problem statements: learners

- The feed and detail show published statements only, and never a company's statement while that company is not verified or is deleted. Filters: `category` (ignoring case), `skill` (any listed skill, ignoring case), `source`, `company_id`, `community_id`, `open_only=true`, and the search over title, description, category, company and community names.
- A login adds the caller's own interaction. `PUT interaction/` starts trying (only `Trying` is accepted); `PUT submission/` saves a solution link (`https://` only, at most 500 characters). Both need a published, live, open statement, checked again on the locked row. `DELETE submission/` withdraws back to `Trying`; neither it nor leaving (`DELETE interaction/`) is allowed for a submission past its deadline (409 "The deadline has passed; your submission can no longer be changed.").

## Roles

Projects need a login; deleting another person's project or comment needs `problem_statement.admin` (granted to Admins: projects have no permission of their own yet). The company routes need `company.workspace` (role Company), the admin routes `problem_statement.admin` (Admins); both are checked before the body is read, and anyone else gets 403 "You do not have the required role to access this page.". The two public statement reads refuse a bad token (403) rather than treat it as anonymous.

## Data

Reads and writes `projects`, `project_images`, `project_links`, `project_skill_link`, `project_members`, `projects_votes`, `projects_comments`, `problem_statement` and `problem_statement_interaction`; reads `user`, `skill`, `company` and `organization`; writes `notification` and `system_action_log`.

## Differences from Django

| Bug | Change |
|---|---|
| W4-PRJ-1 | The 8 method and path pairs Django could not serve answer 405, not 500 |
| W4-PRJ-2 | An unknown or missing project is 400 "project not found"; repeated skill ids count once; link items are type-checked; none of these is a 500 or leaves a half-built project |
| W4-PRJ-3 | Each project write is one transaction |
| W4-PRJ-4 | A list page reads each child kind in one query; the keys are Django's |
| W4-PRJ-5 | A comment edit cannot move the comment; comments are at most 2000 characters; the project's owner and Admins may delete any comment on it |
| W4-PRJ-6 | No votes on one's own or an unpublished project; an added person is notified and may remove themself |
| W4-PRJ-7 | Title and description are required on create |
| W4-PRJ-8 | Learners do not see, and cannot try or submit to, a statement of a company that is not verified or is deleted; the rows are kept |
| W4-PRJ-9 | `status` and `source` filter values match without regard to case |
| W4-PRJ-10 | Fixed (details in the confidential notes) |
| W4-PRJ-11 | Fixed (details in the confidential notes) |
| W4-PRJ-12 | Fixed (details in the confidential notes) |
| W4-PRJ-13 | Fixed (details in the confidential notes) |
| W4-PRJ-14 | A project edit may send images, which replace the old ones (Django refused any edit that sent images) |
| W4-PRJ-15 | A company caller's company must also not be deleted, and the first by id is used when there are several |
| W4-PRJ-16 | Lists end their default order with `id` |

## Tests

- `crates/projects` unit tests and doctests: the link, skill and file checks, DRF field reading, the URL check (with proptest), the statement form, re-link outcomes, status refusals and the feed filter.
- `crates/server/tests/api/projects/`:
  - `showcase.rs`: who sees drafts, owner edits and owner-or-Admin deletes with the audit row, the status action, the 405 pairs;
  - `uploads.rs`: a create with a logo, images, links and skills stored under server names, an edit replacing them and a delete removing them from disk; the caps, the image check, `https` links, required fields, nothing kept after a refusal;
  - `members.rs`: adds with the notification, leaving;
  - `social.rs`: votes and comments with their refusals and moderation;
  - `statement_manage.rs`: the company scope, the status actions with their 409s and audit rows, interactions, the admin's links and notifications, filters ignoring case;
  - `statement_learner.rs`: the feed's visibility and filters, trying, submitting and withdrawing, the deadline.
- Every test makes its own accounts and rows (marked `w4p…`) and removes them.
