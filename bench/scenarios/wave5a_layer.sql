-- Wave 5a bench layer, applied by scripts/bench_wave1.sh (BENCH_LAYER_SQL) to the bench copy only:
-- the dev clone has no vouchers, short links, clicks or capability grants. Adds 600 vouchers (one per user,
-- over the live tasks), 200 short links with 20,000 clicks (5,000 on the first link, which the analytics
-- scenario reads), and capability grants of every type to the Admins and Associate roles and to three users.
-- Task reports are left out: Django's list fails on any row (W5-TRP-2).
SET SESSION cte_max_recursion_depth = 30000;
SET @admin = '68815fda-88b7-4c6b-99c6-1aa86e671698';
SET @at = TIMESTAMP('2026-12-20 10:00:00');

INSERT INTO voucher_log (id, code, user_id, task_id, karma, week, month, claimed, event, description,
                         updated_by, updated_at, created_by, created_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 600),
    u AS (SELECT id, ROW_NUMBER() OVER (ORDER BY id) AS rn FROM user),
    t AS (SELECT id, ROW_NUMBER() OVER (ORDER BY id) AS rn FROM task_list WHERE deleted_at IS NULL),
    tc AS (SELECT COUNT(*) AS c FROM t)
SELECT CONCAT('b5a00000-0000-4000-8001-', LPAD(seq.n, 12, '0')), CONCAT('P201226', LPAD(seq.n, 4, '0')), u.id, t.id,
       10 + seq.n % 90, IF(seq.n % 5 = 0, NULL, CAST(1 + seq.n % 4 AS CHAR)),
       ELT(1 + seq.n % 12, 'January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September',
           'October', 'November', 'December'),
       seq.n % 3 = 0, NULL, CONCAT('bench voucher ', seq.n), @admin, @at + INTERVAL seq.n MINUTE, @admin,
       @at + INTERVAL seq.n MINUTE
FROM seq JOIN u ON u.rn = seq.n JOIN tc JOIN t ON t.rn = 1 + seq.n % tc.c;

INSERT INTO url_shortener (id, title, short_url, long_url, count, updated_by, updated_at, created_by, created_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 200)
SELECT CONCAT('b5a00000-0000-4000-8002-', LPAD(n, 12, '0')), CONCAT('Bench link ', n), CONCAT('bench-', n),
       CONCAT('https://mulearn.org/bench/', n), 0, @admin, @at + INTERVAL n MINUTE, @admin, @at + INTERVAL n MINUTE
FROM seq;

INSERT INTO url_shortener_tracker (id, url_shortener_id, ip_address, browser, operating_system, version, device_type,
                                   city, region, country, location, referrer, created_at)
WITH RECURSIVE seq (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 20000)
SELECT CONCAT('b5a00000-0000-4000-8003-', LPAD(n, 12, '0')),
       CONCAT('b5a00000-0000-4000-8002-', LPAD(IF(n <= 5000, 1, 2 + n % 199), 12, '0')),
       CONCAT('10.', n % 7, '.', n % 250, '.', n % 199), ELT(1 + n % 4, 'Chrome', 'Firefox', 'Safari', 'Edge'),
       ELT(1 + n % 3, 'Android', 'Windows', 'iOS'), CONCAT(100 + n % 20, '.0'),
       ELT(1 + n % 3, 'Mobile', 'Desktop', 'Tablet'), ELT(1 + n % 5, 'Kochi', 'Thrissur', 'Kozhikode', 'Kollam', 'Kannur'),
       'Kerala', 'India', NULL, ELT(1 + n % 3, 'direct', 'discord', 'whatsapp'), @at + INTERVAL n MINUTE
FROM seq;

UPDATE url_shortener s SET count = (SELECT COUNT(*) FROM url_shortener_tracker t WHERE t.url_shortener_id = s.id)
WHERE s.id LIKE 'b5a00000-0000-4000-8002-%';

INSERT INTO dynamic_role (id, type, role, updated_by, updated_at, created_by, created_at)
SELECT CONCAT('b5a00000-0000-4000-8004-', LPAD(ROW_NUMBER() OVER (ORDER BY k.n, r.title), 12, '0')), k.type, r.id,
       @admin, @at, @admin, @at
FROM (SELECT 1 AS n, 'Campus' AS type UNION ALL SELECT 2, 'Hackathon' UNION ALL SELECT 3, 'User Management'
      UNION ALL SELECT 4, 'Manage Organization' UNION ALL SELECT 5, 'Task Management' UNION ALL SELECT 6, 'Interest Group'
      UNION ALL SELECT 7, 'College Levels' UNION ALL SELECT 8, 'Karma Voucher' UNION ALL SELECT 9, 'Error Log'
      UNION ALL SELECT 10, 'Dynamic Type' UNION ALL SELECT 11, 'Manage Roles' UNION ALL SELECT 12, 'Manage Locations'
      UNION ALL SELECT 13, 'Channels' UNION ALL SELECT 14, 'Url Shortener' UNION ALL SELECT 15, 'Discord Moderation'
      UNION ALL SELECT 16, 'Push Notifications' UNION ALL SELECT 17, 'Achievement Management'
      UNION ALL SELECT 18, 'LC Reports') k
JOIN role r ON r.title IN ('Admins', 'Associate');

INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
SELECT CONCAT('b5a00000-0000-4000-8005-', LPAD(ROW_NUMBER() OVER (ORDER BY d.type, u.id), 12, '0')), d.type, u.id,
       @admin, @at, @admin, @at
FROM (SELECT DISTINCT type FROM dynamic_role WHERE id LIKE 'b5a00000-0000-4000-8004-%') d
JOIN (SELECT id FROM user ORDER BY id LIMIT 3) u;
