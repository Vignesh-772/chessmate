-- Friends (owner's item 14) and the in-app notification inbox (item 13).
--
-- A friendship is one row per direction, written together when a request is
-- accepted, so "my friends" is a plain index scan. Requests are separate rows
-- with their own state.
create table friend_requests (
    id         bigserial   primary key,
    from_user  uuid        not null references users (id) on delete cascade,
    to_user    uuid        not null references users (id) on delete cascade,
    status     text        not null default 'pending' check (status in ('pending', 'accepted', 'declined')),
    created_at timestamptz not null default now(),
    check (from_user <> to_user)
);
create unique index friend_requests_one_pending on friend_requests (from_user, to_user) where status = 'pending';
create index friend_requests_to on friend_requests (to_user) where status = 'pending';

create table friendships (
    user_id    uuid        not null references users (id) on delete cascade,
    friend_id  uuid        not null references users (id) on delete cascade,
    created_at timestamptz not null default now(),
    primary key (user_id, friend_id)
);

-- What the player is told: friend requests, room invites, game updates. Push
-- (FCM) mirrors these when the phone has registered a token.
create table notifications (
    id         bigserial   primary key,
    user_id    uuid        not null references users (id) on delete cascade,
    kind       text        not null check (kind in ('friend_request', 'friend_accepted', 'room_invite', 'game_update', 'reward')),
    title      text        not null,
    body       text        not null,
    data       jsonb       not null default '{}',
    read_at    timestamptz,
    created_at timestamptz not null default now()
);
create index notifications_inbox on notifications (user_id, created_at desc);

-- Push tokens live in the platform's push_tokens table (0001).
