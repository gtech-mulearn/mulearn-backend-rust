# 0023. A location cannot be deleted while anything uses it

- Status: Accepted (owner, 2026-12-17)
- Date: 2026-12-17
- Deciders: product owner

## Context

The dashboard's Manage Locations page (Admins only) deletes countries, states, zones and districts through `DELETE api/v1/dashboard/location/{countries,states,zones,districts}/{id}/`. Django deletes the row and lets MySQL's foreign keys do the rest (W1-B6). The foreign keys on `mu_dev`, read from `information_schema` on 2026-12-17:

| Table deleted | Referenced by | Rule |
|---|---|---|
| `country` | `state.country_id` | CASCADE |
| `country` | `user_partner.country_id` | SET NULL |
| `state` | `zone.state_id` | CASCADE |
| `state` | `user_partner.state_id` | SET NULL |
| `zone` | `district.zone_id` | CASCADE |
| `district` | `organization.district_id` | CASCADE |
| `district` | `user.district_id` | CASCADE |
| `district` | `hackathon.district_id` | CASCADE |
| `district` | `user_partner.district_id` | SET NULL |

So one click on a district deletes every organisation in it and every user whose district it is, with all their dependent rows. Deleting a country removes everything below it.

The owner said on 2026-12-17: "location delete must be refused while still in use".

## Decision

- A location DELETE succeeds only if no row in any table above refers to it. The SET NULL references count too: deleting would silently erase a partner's address.
- Otherwise Rust answers the failure envelope with status 400 and a message that names what uses the row, for example "This district is in use (organizations: 12, users: 340) and cannot be deleted." The dashboard already shows a failed delete's message in a toast, so no dashboard change is needed.
- The check and the delete run in one transaction. The handler first locks the location row (`SELECT … FOR UPDATE`). A concurrent insert that references the row needs a shared lock on it for its foreign-key check, so it waits, and nothing can start using the row between the check and the delete.
- The list of referencing tables lives in code. An integration test reads the foreign keys from `information_schema` on the test database and fails if the database has one the list does not, so a later alter cannot silently bring back the cascade.
- An unknown id answers 400 "not found" (W1-B3), as already planned.

## Consequences

- An Admin who wants a location gone must first move or remove what uses it. That is deliberate: those rows are real organisations and people.
- The answer differs from Django for every location that is in use. Parity classes these as INTENDED under W1-B6.
- The parity and benchmark write cases still need a fresh database copy per run, because deleting an unused location is real.

## Alternatives considered

- **Soft delete.** The location tables have no deleted flag, and adding one is a schema change for a rare admin action.
- **Change the foreign keys to RESTRICT.** That protects every client, but is a schema change for Django too (a db-scripts alter), and the error would be a raw database error in Django. It can still be done later in db-scripts; this ADR does not depend on it.
- **Keep the cascade behind a confirmation dialog.** One click still destroys users.

## Notes

- 2026-12-18, while building it: `company` has `country_id`, `state_id` and `district_id` columns with no foreign key on `mu_dev` and the test database (db-scripts `latest.sql` gives them `ON DELETE SET NULL` foreign keys, from alter-1.80). Deleting a location a company points at would leave the company pointing at nothing, so these three columns are counted as well. The schema test therefore checks every column named `country_id`, `state_id`, `zone_id` or `district_id`, not only the foreign keys. An insert into `company` takes no lock on the location row, since there is no foreign key to check, so the row lock does not cover a company added at the same moment as the delete. Company writes are still on Django; the foreign keys of alter-1.80 close the gap when they reach the database.
