-- Account linking (carrom-guys ADR 0008, docs/api.md "Accounts"): link codes
-- that carry an account to another phone, the record of every link, and Sign
-- in with Apple's spent nonces and refresh tokens. All carrom's own tables:
-- `users` and `identities` stay chess's shape (carrom_db_test).

-- ---------------------------------------------------------------------------
-- Link codes. The code itself is never stored: `prefix_hash` is an HMAC of
-- its first three characters, which finds the code, and `code_hash` of all
-- six, which proves it. Both are keyed from JWT_SECRET_CARROM, so rotating
-- that secret voids every live code.
--
-- A code is open while `ended` is null and `expires_at` is ahead. The two
-- partial unique indexes are the rules "one live code per account" and "a
-- prefix names one live code at most", which is what lets a wrong guess be
-- counted against the code it nearly named. An expired code still holds both
-- slots until something marks it `expired`; creating a code does that first.
create table link_codes (
    id            uuid        primary key,
    user_id       uuid        not null references users (id) on delete cascade,
    prefix_hash   bytea       not null,
    code_hash     bytea       not null,
    created_at    timestamptz not null default now(),
    expires_at    timestamptz not null,
    wrong_tries   integer     not null default 0 check (wrong_tries >= 0),
    ended         text        check (ended in ('used', 'cancelled', 'locked', 'expired')),
    ended_at      timestamptz,
    -- The redeeming phone's platform, when the code was used.
    used_platform text        check (used_platform in ('android', 'ios')),
    check ((ended is null) = (ended_at is null))
);
create unique index link_codes_open_prefix on link_codes (prefix_hash) where ended is null;
create unique index link_codes_open_user on link_codes (user_id) where ended is null;
create index link_codes_recent on link_codes (user_id, created_at desc);
create index link_codes_open_expiry on link_codes (expires_at) where ended is null;

-- ---------------------------------------------------------------------------
-- What happened to an account's ways in: codes made, cancelled, locked and
-- redeemed, accounts left behind, identities linked and moved. The admin
-- page shows them; they go with the account when it is erased.
create table account_events (
    id              bigserial   primary key,
    user_id         uuid        not null references users (id) on delete cascade,
    kind            text        not null
                    check (kind in ('link_code_created', 'link_code_cancelled',
                                    'link_code_locked', 'link_code_redeemed',
                                    'left_behind', 'identity_linked',
                                    'identity_moved_in', 'identity_moved_out')),
    provider        text,
    -- The other account in a redeem or a move, by the id a player can read.
    other_public_id text,
    platform        text,
    at              timestamptz not null default now()
);
create index account_events_user on account_events (user_id, at desc, id desc);

-- ---------------------------------------------------------------------------
-- Sign in with Apple.
--
-- A nonce is spent by the one request that succeeds with it, and remembered
-- for the life of the token that carried it, so a captured token and nonce
-- cannot sign in a second time. Keyed by SHA-256 of the raw nonce, which is
-- the token's own `nonce` claim.
create table apple_nonces (
    nonce_hash bytea       primary key,
    expires_at timestamptz not null
);
create index apple_nonces_expiry on apple_nonces (expires_at);

-- Apple's refresh token for each (account, Apple ID), kept only to revoke it
-- when the account is deleted, as Apple requires. Never logged and never sent
-- to the app. `client_id` is the token's audience, which a revocation must
-- name again.
create table apple_tokens (
    user_id       uuid        not null references users (id) on delete cascade,
    subject       text        not null,
    client_id     text        not null,
    refresh_token text        not null,
    created_at    timestamptz not null default now(),
    primary key (user_id, subject)
);
