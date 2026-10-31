-- The platform tables, for the Carrom Guys database.
--
-- These are ChessMate's account, session, configuration, deletion, push and
-- moderation tables, column for column, so the same `store::*` code runs
-- against either database (ADR 0011). They are written out whole here rather
-- than replayed migration by migration, but the result must match what
-- `migrations/0001..0010` leave behind: `carrom_db_test` compares the columns
-- of both, and fails until a chess change to any of these tables is copied
-- here as a new carrom migration.
--
-- The reasoning behind each column lives in the chess migration that added it.
-- It is not repeated here, so there is one place to read it.

create table users (
    id                    uuid        primary key,
    display_name          text        not null,
    created_at            timestamptz not null default now(),
    age_bracket           text        not null
                          check (age_bracket in ('under_13', 'under_18', 'adult')),
    is_guest              boolean     not null default false,
    restricted_until      timestamptz,
    public_id             text        not null,
    is_test               boolean     not null default false,
    deletion_requested_at timestamptz
);

create unique index users_public_id_idx on users (public_id);
create index users_test_idx on users (id) where is_test;
create index users_pending_deletion_idx
    on users (deletion_requested_at)
    where deletion_requested_at is not null;

create table identities (
    id          uuid        primary key,
    user_id     uuid        not null references users (id) on delete cascade,
    provider    text        not null
                check (provider in ('google', 'apple', 'play_games',
                                    'game_center', 'device', 'email')),
    subject     text        not null,
    created_at  timestamptz not null default now(),
    secret_hash text,
    verified_at timestamptz,
    unique (provider, subject)
);

create index identities_user_id_idx on identities (user_id);
create unique index identities_email_idx
    on identities (lower(subject)) where provider = 'email';

create table refresh_tokens (
    id          uuid        primary key,
    user_id     uuid        not null references users (id) on delete cascade,
    token_hash  bytea       not null unique,
    issued_at   timestamptz not null default now(),
    expires_at  timestamptz not null,
    revoked_at  timestamptz,
    replaced_by uuid references refresh_tokens (id)
);

create index refresh_tokens_user_id_idx on refresh_tokens (user_id);

-- Same table, different document: carrom's `CarromConfig`, not chess's.
create table app_config (
    id         integer     primary key default 1 check (id = 1),
    version    bigint      not null,
    document   jsonb       not null,
    updated_at timestamptz not null default now()
);

create table deletion_requests (
    id           uuid        primary key,
    email        text        not null,
    account_ref  text        not null default '',
    reason       text        not null default 'unspecified'
                 check (reason in ('stopping', 'privacy', 'duplicate',
                                   'problem', 'other', 'unspecified')),
    status       text        not null default 'pending'
                 check (status in ('pending', 'completed', 'rejected')),
    created_at   timestamptz not null default now(),
    handled_at   timestamptz,
    note         text,
    check ((status = 'pending') = (handled_at is null))
);

create unique index deletion_requests_open_idx
    on deletion_requests (lower(email)) where status = 'pending';
create index deletion_requests_pending_idx
    on deletion_requests (created_at) where status = 'pending';

create table push_tokens (
    token        text        primary key,
    user_id      uuid        not null references users (id) on delete cascade,
    platform     text        not null,
    created_at   timestamptz not null default now(),
    last_seen_at timestamptz not null default now()
);

create index push_tokens_user_idx on push_tokens (user_id);

create table blocks (
    blocker_id uuid        not null references users (id) on delete cascade,
    blocked_id uuid        not null references users (id) on delete cascade,
    created_at timestamptz not null default now(),
    primary key (blocker_id, blocked_id),
    check (blocker_id <> blocked_id)
);

create index blocks_blocked_id_idx on blocks (blocked_id);

create table reports (
    id           uuid        primary key,
    reporter_id  uuid        not null references users (id) on delete cascade,
    reported_id  uuid        not null references users (id) on delete cascade,
    game_id      uuid,
    reason       text        not null
                 check (reason in ('abusive_voice', 'abusive_chat', 'cheating',
                                   'stalling', 'other')),
    created_at   timestamptz not null default now(),
    reviewed_at  timestamptz,
    action_taken text,
    check (reporter_id <> reported_id)
);

create index reports_reported_id_idx on reports (reported_id, created_at);
