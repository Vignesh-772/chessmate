-- Blocking and reporting.
--
-- Both stores treat live voice as user-generated content and require a way to
-- block, a way to report, and a published moderation contact. Missing any of
-- them is a common rejection, and the code has to exist before the feature
-- ships rather than after review sends it back.

create table blocks (
    blocker_id uuid        not null references users (id) on delete cascade,
    blocked_id uuid        not null references users (id) on delete cascade,
    created_at timestamptz not null default now(),
    primary key (blocker_id, blocked_id),
    -- Blocking yourself is not a thing anybody means to do.
    check (blocker_id <> blocked_id)
);

create index blocks_blocked_id_idx on blocks (blocked_id);

create table reports (
    id           uuid primary key,
    reporter_id  uuid        not null references users (id) on delete cascade,
    reported_id  uuid        not null references users (id) on delete cascade,
    game_id      uuid,
    -- What was wrong, from a fixed list. Free text invites people to write
    -- things we would then have to store and read.
    reason       text        not null
                 check (reason in ('abusive_voice', 'abusive_chat', 'cheating',
                                   'stalling', 'other')),
    created_at   timestamptz not null default now(),
    -- Set when a moderator has looked at it.
    reviewed_at  timestamptz,
    action_taken text,
    check (reporter_id <> reported_id)
);

create index reports_reported_id_idx on reports (reported_id, created_at);

-- We deliberately do NOT store audio.
--
-- Recording would make moderation easier and drags in two-party consent laws
-- and GDPR obligations that are wildly disproportionate for this product. A
-- report carries who, when and which game; that is enough to act on a pattern,
-- which is what actually gets acted on.
