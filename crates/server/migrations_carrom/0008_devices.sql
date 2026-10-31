-- Device binding (owner's item 17). The phone sends a salted SHA-256 of its
-- device identifier at sign-in, never the identifier itself. One row per
-- (device, account): the welcome reward is paid once per device, and the
-- admin dashboard shows accounts that share one.
create table devices (
    fingerprint text        not null check (fingerprint ~ '^[0-9a-f]{64}$'),
    user_id     uuid        not null references users (id) on delete cascade,
    first_seen  timestamptz not null default now(),
    last_seen   timestamptz not null default now(),
    primary key (fingerprint, user_id)
);
create index devices_by_user on devices (user_id);
