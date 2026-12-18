"""The wave 1 seed layer behind tools/seed_w1.py, one module per domain.

    constants        test handles (COUPONS, LEAD_ROLES, SHOWCASE, ...), vocabularies, TABLES, ADDED
    generator        seed.py loaded from its file; Base (seed.py's replayed rows) and Gen (this stream)
    context          Context: seed.py's rows as lookups, the generator and the fixture pool
    people           lead roles and holders, the grant-only mentor, org links, coupons, app settings
    interest_groups  the rich new group, IG images, community partners, impact projects, media
    campus           college rows, campus IG chapters, social links, learning circles
    event_factory    EventFactory: one event row and its connections and interests
    events           categories, showcase, grid and random events, event tasks
    jobs             company jobs with rules, hiring posts
    mentorship       mentorship sessions and participants
    top100           the TOP100 board

seed_w1.build() calls the sections in a fixed order. All of them draw from one random stream, so
the order of the calls, and of the draws inside each, fixes every id: moving one changes the ids
and values of everything after it.
"""
