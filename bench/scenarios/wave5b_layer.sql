-- Wave 5b bench layer, applied by scripts/bench_wave1.sh (BENCH_LAYER_SQL) to the bench copy only: the dev clone
-- has no KKEM row, no KKEM members and no media rows. Adds
--   - the DWMS (KKEM) integration row with test values (partner key `bench-kkem-key`, link passphrase
--     `bench-kkem-passphrase`, a closed local base URL): an existing row's values are overwritten, never read;
--   - 1,000 verified KKEM members (the first 999 users by id and the profile user, jsid 799999), so the member list
--     carries their IGs and per-IG karma;
--   - a cover on R2 for every user (6,002 media rows: an ATTACHED PUBLIC `user_cover` row with its `user`/`cover`
--     attachment per user, and as many PENDING, READY, DELETING and FAILED rows), which `resolve/`, `cover-pic/` and
--     the profile read look up.
-- The profile user is 21bd8a8f-0506-4f32-b63f-00ddfbc1afe7 (50 karma logs, 4 IGs, a college); its cover's media id is
-- med_b5b0000000000000000001. bench/scenarios/wave5b_get.json names both.
SET SESSION cte_max_recursion_depth = 10000;
SET @profile = '21bd8a8f-0506-4f32-b63f-00ddfbc1afe7';
SET @at = TIMESTAMP('2026-12-20 10:00:00');

UPDATE integration SET token = 'bench-kkem-key', auth_token = 'bench-kkem-passphrase', base_url = 'http://127.0.0.1:9'
WHERE name = 'DWMS';
INSERT INTO integration (id, name, token, auth_token, base_url, created_at, updated_at)
SELECT 'b5b00000-0000-4000-8007-000000000001', 'DWMS', 'bench-kkem-key', 'bench-kkem-passphrase', 'http://127.0.0.1:9',
       @at, @at
FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM integration WHERE name = 'DWMS');
SET @dwms = (SELECT id FROM integration WHERE name = 'DWMS' ORDER BY id LIMIT 1);

INSERT INTO integration_authorization (id, integration_id, user_id, integration_value, verified, additional_field,
                                       updated_at, created_at)
SELECT CONCAT('b5b00000-0000-4000-8008-', LPAD(rn, 12, '0')), @dwms, id, CAST(700000 + rn AS CHAR), 1, NULL, @at, @at
FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY id) AS rn FROM user WHERE id <> @profile) u
WHERE rn <= 999;
INSERT INTO integration_authorization (id, integration_id, user_id, integration_value, verified, additional_field,
                                       updated_at, created_at)
VALUES ('b5b00000-0000-4000-8008-000000099999', @dwms, @profile, '799999', 1, NULL, @at, @at);

-- Covers: n = 1 is the profile user's, then every other user by id; n > users are older uploads in other states.
INSERT INTO media_asset (id, upload_id, owner_id, purpose, storage_key, status, visibility, mime_type, size_bytes,
                         width, height, etag, expires_at, created_by, updated_by, created_at, updated_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 6002),
    u AS (SELECT id, ROW_NUMBER() OVER (ORDER BY id <> @profile, id) AS rn FROM user),
    uc AS (SELECT COUNT(*) AS c FROM u)
SELECT CONCAT('med_b5b', LPAD(seq.n, 19, '0')), CONCAT('upl_b5b', LPAD(seq.n, 19, '0')), u.id, 'user_cover',
       CONCAT('user/cover/b5b00000-0000-4000-8006-', LPAD(seq.n, 12, '0'), '.webp'),
       IF(seq.n <= uc.c, 'ATTACHED', ELT(1 + seq.n % 4, 'PENDING', 'READY', 'DELETING', 'FAILED')), 'PUBLIC',
       IF(seq.n <= uc.c OR seq.n % 4 <> 0, 'image/webp', NULL), IF(seq.n <= uc.c OR seq.n % 4 <> 0, 40000 + seq.n, NULL),
       1500, 500, CONCAT('bench-etag-', seq.n),
       IF(seq.n <= uc.c, NULL, @at + INTERVAL 1 DAY), u.id, u.id, @at + INTERVAL seq.n SECOND,
       @at + INTERVAL seq.n SECOND
FROM seq JOIN uc JOIN u ON u.rn = 1 + (seq.n - 1) % uc.c;

INSERT INTO media_attachment (media_id, target_type, target_id, role, sort_order, created_at)
SELECT id, 'user', owner_id, 'cover', 0, created_at FROM media_asset
WHERE id LIKE 'med_b5b%' AND status = 'ATTACHED' ORDER BY id;
