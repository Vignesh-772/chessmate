-- ChessMate initial schema.

create table users (
    id            uuid primary key,
    display_name  text        not null,
    created_at    timestamptz not null default now(),

    -- We store the OUTCOME of the age gate, never a date of birth.
    --
    -- The product needs three answers: may this account use voice (no, under
    -- 13, COPPA), should voice default off (yes, under 18), and otherwise
    -- nothing. A birthdate answers all three and also creates a liability we
    -- would then have to protect, justify and delete on request. Storing the
    -- bracket answers the questions we actually have.
    age_bracket   text        not null
                  check (age_bracket in ('under_13', 'under_18', 'adult')),

    -- Guests can play offline and unrated without an account of any kind.
    is_guest      boolean     not null default false,

    -- Set by moderation. Null means unrestricted.
    restricted_until timestamptz
);

-- A platform sign-in linked to an account. One user may have several.
create table identities (
    id         uuid primary key,
    user_id    uuid        not null references users (id) on delete cascade,
    provider   text        not null
               check (provider in ('google', 'apple', 'play_games',
                                   'game_center', 'device')),
    -- The provider's own stable id for this person. Never an email: Apple's
    -- private relay addresses change, and emails are reassigned.
    subject    text        not null,
    created_at timestamptz not null default now(),

    -- One platform identity belongs to exactly one account. Attempting to link
    -- it to a second is the conflict the merge screen exists for; it must fail
    -- here rather than silently move the link.
    unique (provider, subject)
);

create index identities_user_id_idx on identities (user_id);

-- Refresh tokens, rotated on every use.
create table refresh_tokens (
    id          uuid primary key,
    user_id     uuid        not null references users (id) on delete cascade,
    -- Hashed, so a database leak does not hand out live sessions.
    token_hash  bytea       not null unique,
    issued_at   timestamptz not null default now(),
    expires_at  timestamptz not null,
    revoked_at  timestamptz,
    -- Set when this token is rotated. A request presenting an already-rotated
    -- token means it leaked, and the whole chain gets revoked.
    replaced_by uuid references refresh_tokens (id)
);

create index refresh_tokens_user_id_idx on refresh_tokens (user_id);

-- Glicko-2 rating per time control. Kept separate from users because a player
-- has one identity but several strengths.
create table ratings (
    user_id      uuid             not null references users (id) on delete cascade,
    time_control text             not null,
    rating       double precision not null default 1500,
    -- Glicko-2 deviation: how unsure we are. New players start wide so their
    -- rating converges in a handful of games instead of fifty.
    deviation    double precision not null default 350,
    volatility   double precision not null default 0.06,
    games_played integer          not null default 0,
    updated_at   timestamptz      not null default now(),
    primary key (user_id, time_control)
);

-- The document served by /v1/app-config. A single row, versioned so clients can
-- tell whether anything changed without diffing the payload.
create table app_config (
    id         integer primary key default 1 check (id = 1),
    version    bigint      not null,
    document   jsonb       not null,
    updated_at timestamptz not null default now()
);
