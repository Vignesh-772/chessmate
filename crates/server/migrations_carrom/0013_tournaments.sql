-- Tournament rooms (carrom-guys docs/api.md, "Tournament rooms"; ADR 0007):
-- a room of kind 'tournament' runs a knockout among 3 to 8 of its members.

-- Every room before this was friendly: one game at a time, 2 to 4 seats. A
-- tournament room seats 3 to 8.
alter table rooms add column kind text not null default 'friendly'
    check (kind in ('friendly', 'tournament'));
alter table rooms drop constraint rooms_seats_check;
alter table rooms add constraint rooms_seats_check check (
    (kind = 'friendly' and seats between 2 and 4)
    or (kind = 'tournament' and seats between 3 and 8));

-- The card a tournament's host paid, given back once when a restart ends the
-- tournament (`room:{room}:tournament:{id}:refund`).
alter table ledger drop constraint ledger_reason_check;
alter table ledger add constraint ledger_reason_check
    check (reason in ('daily', 'shop', 'iap', 'ad', 'win', 'room_start', 'admin',
                      'level_up', 'free_chest', 'stage', 'checkpoint', 'star_road',
                      'mission', 'match', 'career', 'division', 'badge',
                      'welcome', 'refill', 'room_refund'));

-- Each tournament, written when it starts, after every decided match and when
-- it ends. A finished one is the record its champion's trophy is counted
-- from, so a trophy cannot be counted twice or lost to a crash between two
-- writes.
create table tournaments (
    id          uuid        primary key,
    -- No foreign key: erasing a host's account deletes their rooms, and the
    -- results of a tournament played in one are kept, as matches' are.
    room_id     uuid        not null,
    -- Who paid its card, and who a restart's refund goes to.
    host_id     uuid        references users (id) on delete set null,
    rules       integer     not null check (rules >= 1),
    mode        text        not null check (mode in ('freestyle', 'classic', 'disc_pool')),
    -- Seed order: entrants[1] holds seed 1.
    entrants    uuid[]      not null,
    status      text        not null check (status in ('running', 'finished', 'abandoned')),
    ended       text        check (ended in ('server_restart', 'closed', 'everyone_left')),
    -- carrom-core's `bracket::Bracket`, as the hub held it.
    bracket     jsonb       not null,
    -- The `tournament_update`'s `tournament`, as last sent.
    view        jsonb       not null,
    champion_id uuid        references users (id) on delete set null,
    -- Rises with every write, so a write that arrives late never replaces a
    -- newer one.
    version     integer     not null,
    started_at  timestamptz not null,
    finished_at timestamptz,
    updated_at  timestamptz not null default now(),
    check ((status = 'abandoned') = (ended is not null)),
    check (champion_id is null or status = 'finished'),
    check ((status = 'running') = (finished_at is null))
);

create index tournaments_room_idx on tournaments (room_id, started_at desc);
create index tournaments_champion_idx on tournaments (champion_id) where status = 'finished';
create index tournaments_running_idx on tournaments (id) where status = 'running';
