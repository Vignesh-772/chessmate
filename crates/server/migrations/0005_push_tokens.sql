-- Where to send a push for one account.
--
-- One row per device, not per account: somebody with a phone and a tablet
-- should be told on both, and a token that stops working on one must not take
-- the other with it.
create table push_tokens (
    token       text        primary key,
    user_id     uuid        not null references users (id) on delete cascade,
    -- 'android' | 'ios'
    platform    text        not null,
    created_at  timestamptz not null default now(),
    last_seen_at timestamptz not null default now()
);

create index push_tokens_user_idx on push_tokens (user_id);
