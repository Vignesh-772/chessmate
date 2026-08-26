-- A short, shareable identifier for every account, and somewhere to keep the
-- games played away from the server.

-- ---------------------------------------------------------------------------
-- The id a player can read out.
--
-- A UUID is the right primary key and the wrong thing to ask somebody to type
-- or say. This is the one they see: short, unambiguous, and stable for the life
-- of the account.
alter table users add column public_id text;

-- Backfill before the constraint goes on, so an existing account is not left
-- without one. The alphabet matches the room codes: no 0/O, no 1/I/L.
update users
set public_id = (
    select string_agg(
        substr('23456789ABCDEFGHJKMNPQRSTUVWXYZ',
               1 + floor(random() * 31)::int, 1),
        ''
    )
    from generate_series(1, 6)
)
where public_id is null;

-- A duplicate from the backfill is astronomically unlikely but not impossible,
-- and a unique index would simply fail. Re-roll any collision first.
update users u
set public_id = (
    select string_agg(
        substr('23456789ABCDEFGHJKMNPQRSTUVWXYZ',
               1 + floor(random() * 31)::int, 1),
        ''
    )
    from generate_series(1, 6)
)
where exists (
    select 1 from users other
    where other.public_id = u.public_id and other.id < u.id
);

alter table users alter column public_id set not null;
create unique index users_public_id_idx on users (public_id);

-- ---------------------------------------------------------------------------
-- Games played offline, uploaded so a new phone still has the player's history.
--
-- Deliberately NOT the `games` table. Those are rated games between two
-- accounts and carry rating changes; these have no opponent account, are never
-- rated, and are client-reported -- which means they cannot be trusted the way
-- a server-adjudicated result can. Keeping them apart is what stops one ever
-- being mistaken for the other.
create table local_games (
    -- Chosen by the client so an upload can be retried without duplicating.
    id           uuid primary key,
    user_id      uuid        not null references users (id) on delete cascade,
    -- 'computer' | 'hot_seat'
    opponent     text        not null,
    -- The ladder rung, for a computer game.
    level        integer,
    -- 'win' | 'loss' | 'draw', from the uploading player's point of view.
    outcome      text        not null,
    termination  text        not null default '',
    moves        text        not null default '',
    ply_count    integer     not null default 0,
    played_white boolean     not null default true,
    played_at    timestamptz not null,
    uploaded_at  timestamptz not null default now()
);

create index local_games_user_idx on local_games (user_id, played_at desc);
