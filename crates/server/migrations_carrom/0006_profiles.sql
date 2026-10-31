-- Profile customization (owner's item 12): the avatar a player picks from the
-- game's shipped set. Kept in carrom's own table so the platform `users` table
-- stays the same shape as chess's.
create table profiles (
    user_id    uuid        primary key references users (id) on delete cascade,
    avatar     text        not null check (avatar ~ '^avatar_[0-9]{2}$'),
    updated_at timestamptz not null default now()
);
