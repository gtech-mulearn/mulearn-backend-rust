-- Wave 3 bench layer, applied by scripts/bench_wave1.sh (BENCH_LAYER_SQL) to the bench copy only:
-- mu_bench has no Zonal or District Campus Lead and no Enabler with a College, so the busiest Campus
-- Lead (3081538e, 167 verified members, a held link) also gets both regional roles, and one Enabler gets verified
-- links to the five colleges with the most members (the enabler workspace's campuses).
INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role) VALUES
  ('b3000000-0000-4000-8000-000000000001', 'Zonal Campus Lead', NULL, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801',
   '2026-12-25 00:00:00', '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00', 0),
  ('b3000000-0000-4000-8000-000000000002', 'District Campus Lead', NULL, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801',
   '2026-12-25 00:00:00', '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00', 0);
INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active) VALUES
  ('b3000000-0000-4000-8000-000000000011', '3081538e-a7db-40c2-b78e-bb4d02745c05', 'b3000000-0000-4000-8000-000000000001',
   1, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00', 1),
  ('b3000000-0000-4000-8000-000000000012', '3081538e-a7db-40c2-b78e-bb4d02745c05', 'b3000000-0000-4000-8000-000000000002',
   1, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00', 1);
INSERT INTO user_organization_link (id, user_id, org_id, verified, is_alumni, created_by, created_at) VALUES
  ('b3000000-0000-4000-8001-000000000001', '000d0343-e43b-4ded-a776-7e8cd7c3448d', '290a3abb-c35b-4fea-9578-d70948f9e3d0', 1, 0, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00'),
  ('b3000000-0000-4000-8001-000000000002', '000d0343-e43b-4ded-a776-7e8cd7c3448d', '43e458fc-63f2-4e24-bc3d-3348008d4127', 1, 0, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00'),
  ('b3000000-0000-4000-8001-000000000003', '000d0343-e43b-4ded-a776-7e8cd7c3448d', '75523327-0262-4f73-9292-2f83ef8c485b', 1, 0, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00'),
  ('b3000000-0000-4000-8001-000000000004', '000d0343-e43b-4ded-a776-7e8cd7c3448d', '96ef2ad6-b97e-4703-86c8-adfe7bf47042', 1, 0, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00'),
  ('b3000000-0000-4000-8001-000000000005', '000d0343-e43b-4ded-a776-7e8cd7c3448d', '33173470-38f1-4a81-b87f-2425dbccc477', 1, 0, '1e2c2e7d-502c-40ee-a24a-66a6ac0f6801', '2026-12-25 00:00:00');
