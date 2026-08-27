-- Arena join codes, and a ready state.
--
-- Two changes to how an arena works, both from watching one being used.
--
-- A list of public arenas is the wrong front door for a game people play with
-- people they know. The room code turned out to be the thing anybody actually
-- used, so arenas get one too.
--
-- And continuous pairing -- the thing that makes an arena an arena -- is
-- correct on a computer with a lobby on screen, and wrong on a phone: a game
-- ends, the next one starts immediately, and the player never sees their own
-- result. Pairing now only takes players who have said they are ready, and
-- finishing a game clears that. The arena still runs continuously; it just
-- asks first.

alter table tournaments add column code text;

update tournaments
set code = (
    select string_agg(
        substr('23456789ABCDEFGHJKMNPQRSTUVWXYZ',
               1 + floor(random() * 31)::int, 1),
        ''
    )
    from generate_series(1, 5)
)
where code is null;

-- Re-roll any collision from the backfill before the unique index goes on.
update tournaments t
set code = (
    select string_agg(
        substr('23456789ABCDEFGHJKMNPQRSTUVWXYZ',
               1 + floor(random() * 31)::int, 1),
        ''
    )
    from generate_series(1, 5)
)
where exists (
    select 1 from tournaments other
    where other.code = t.code and other.id < t.id
);

alter table tournaments alter column code set not null;

-- Unique only among arenas somebody could still join, so a code can be reused
-- once its arena is over. Same rule as the room codes, for the same reason:
-- short codes are only short because the live pool is small.
create unique index tournaments_open_code_idx
    on tournaments (upper(code))
    where status in ('scheduled', 'running');

-- Only players who have said they are ready get paired.
alter table tournament_players
    add column ready boolean not null default false;

-- The pairing loop reads exactly this.
create index tournament_players_ready_idx
    on tournament_players (tournament_id, ready, score desc)
    where ready and not playing;
