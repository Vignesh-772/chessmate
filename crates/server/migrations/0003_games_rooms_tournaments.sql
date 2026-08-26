-- Finished games, private rooms and arena tournaments.
--
-- Until this migration the server rated nothing: Glicko-2 was implemented and
-- tested but never called, and the `ratings` table from 0001 had no writer.

-- ---------------------------------------------------------------------------
-- The game archive.
--
-- Moves are stored as a single space-separated UCI string rather than a row per
-- ply. A game is only ever read back whole -- to replay it for review -- so a
-- moves table would buy nothing and cost a join over the hottest table here.
create table games (
    id            uuid primary key,
    white_id      uuid        not null references users (id) on delete cascade,
    black_id      uuid        not null references users (id) on delete cascade,
    time_control  text        not null,
    -- 'white_wins' | 'black_wins' | 'draw'
    result        text        not null,
    -- 'checkmate' | 'resignation' | 'timeout' | ...
    termination   text        not null,
    moves         text        not null default '',
    ply_count     integer     not null default 0,
    final_fen     text        not null,
    rated         boolean     not null default true,
    -- Ratings as they stood before the game, so a game record explains its own
    -- rating change without having to replay history.
    white_rating_before integer,
    black_rating_before integer,
    white_rating_after  integer,
    black_rating_after  integer,
    started_at    timestamptz not null,
    finished_at   timestamptz not null default now()
);

-- The profile query: this player's games, newest first.
create index games_white_idx on games (white_id, finished_at desc);
create index games_black_idx on games (black_id, finished_at desc);

-- ---------------------------------------------------------------------------
-- Private rooms: play a specific person via a short code.
create table rooms (
    id           uuid primary key,
    -- Short, human-shareable, and case-folded on lookup. Unique only among
    -- rooms still open, enforced by the partial index below, so codes can be
    -- recycled once a room is done.
    code         text        not null,
    host_id      uuid        not null references users (id) on delete cascade,
    guest_id     uuid                 references users (id) on delete set null,
    time_control text        not null,
    rated        boolean     not null default false,
    -- 'open' | 'started' | 'cancelled' | 'expired'
    status       text        not null default 'open',
    game_id      uuid                 references games (id) on delete set null,
    created_at   timestamptz not null default now(),
    expires_at   timestamptz not null
);

create unique index rooms_open_code_idx on rooms (upper(code)) where status = 'open';
create index rooms_host_idx on rooms (host_id, created_at desc);

-- ---------------------------------------------------------------------------
-- Arena tournaments.
--
-- Arena rather than Swiss or round-robin: players join whenever they like and
-- are paired continuously with whoever is free, so nobody waits on a round
-- barrier and a late arrival can still take part. That suits a mobile audience
-- who may only have twenty minutes, and it reuses the existing matchmaker --
-- pairing inside an arena is ordinary matchmaking over a smaller pool.
create table tournaments (
    id           uuid primary key,
    name         text        not null,
    time_control text        not null,
    created_by   uuid                 references users (id) on delete set null,
    -- 'scheduled' | 'running' | 'finished' | 'cancelled'
    status       text        not null default 'scheduled',
    starts_at    timestamptz not null,
    duration_minutes integer not null default 60,
    rated        boolean     not null default true,
    -- Null means open to everyone; otherwise the arena is rating-restricted.
    min_rating   integer,
    max_rating   integer,
    created_at   timestamptz not null default now()
);

create index tournaments_status_idx on tournaments (status, starts_at);

create table tournament_players (
    tournament_id uuid        not null references tournaments (id) on delete cascade,
    user_id       uuid        not null references users (id) on delete cascade,
    score         integer     not null default 0,
    games_played  integer     not null default 0,
    wins          integer     not null default 0,
    draws         integer     not null default 0,
    losses        integer     not null default 0,
    -- Consecutive wins, for the streak bonus.
    streak        integer     not null default 0,
    -- Set while the player is paired, so the arena never double-pairs anyone.
    playing       boolean     not null default false,
    joined_at     timestamptz not null default now(),
    primary key (tournament_id, user_id)
);

create index tournament_players_board_idx
    on tournament_players (tournament_id, score desc, games_played asc);

create table tournament_games (
    tournament_id uuid not null references tournaments (id) on delete cascade,
    game_id       uuid not null references games (id) on delete cascade,
    primary key (tournament_id, game_id)
);
