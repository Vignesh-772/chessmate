-- Carrom Guys: levels, the 7-day calendar, the free chest, missions, the
-- Journey, the career, badges and ranked play (carrom-guys docs/api.md,
-- "Progression, Journey, career and ranked").
--
-- These tables hold only what a player has done. Every amount, threshold and
-- unlock rule comes from carrom-core's tables at the moment of granting, so a
-- retuned table changes what is paid next, never what was paid before.

-- ---------------------------------------------------------------------------
-- The ledger carries progression grants too.
--
-- Its unique idempotency key is what makes a retried request pay once, and
-- that guarantee is needed for grants that move no money as much as for those
-- that do: a second star worth only XP, a badge. So the progression reasons
-- may post an entry of zero coins and zero cards, and the entry records the
-- XP and the items it carried. Money-only reasons still may not.

alter table ledger drop constraint ledger_reason_check;
alter table ledger add constraint ledger_reason_check
    check (reason in ('daily', 'shop', 'iap', 'ad', 'win', 'room_start', 'admin',
                      'level_up', 'free_chest', 'stage', 'checkpoint', 'star_road',
                      'mission', 'match', 'career', 'division', 'badge'));

alter table ledger add column delta_xp bigint not null default 0 check (delta_xp >= 0);
alter table ledger add column items text[] not null default '{}';

alter table ledger drop constraint ledger_check;
alter table ledger add constraint ledger_check
    check (delta_coins <> 0 or delta_room_cards <> 0
           or reason in ('daily', 'level_up', 'free_chest', 'stage', 'checkpoint',
                         'star_road', 'mission', 'match', 'career', 'division', 'badge'));

-- ---------------------------------------------------------------------------
-- One row per player: the totals and clocks of progression.
--
-- Every request that changes progress locks this row first (`for update`), so
-- one player's requests run one at a time. That is what keeps two reports
-- arriving together from both reading the same counters, and the ledger keys
-- are the second line: even run twice, a grant pays once.
create table progress (
    user_id           uuid        primary key references users (id) on delete cascade,
    xp_total          bigint      not null default 0 check (xp_total >= 0),
    -- Claims ever made; the next reward is days[daily_claims % 7]. The loop
    -- never resets. Seeded from daily_claims when the row is made, so a claim
    -- under the old flat bonus counts as a day of the loop.
    daily_claims      integer     not null default 0 check (daily_claims >= 0),
    last_claim_day    date,
    -- The free chest: how many wait to be opened, and when the next arrives.
    -- The clock is accrued when read, not by a job. While the bank is full
    -- it is stopped, and opening from full restarts it from that moment.
    chest_banked      integer     not null check (chest_banked >= 0),
    chest_next_at     timestamptz not null,
    -- Chests ever opened: the n of the ledger key chest:{n}.
    chest_opened      integer     not null default 0 check (chest_opened >= 0),
    -- The UTC day the first-online-win bonus was last paid.
    first_win_day     date,
    -- XP earned against the computer on computer_xp_day, for the daily cap.
    computer_xp_day   date,
    computer_xp_today bigint      not null default 0 check (computer_xp_today >= 0),
    -- Counters. Badge progress is computed from these on the phone, so the
    -- names are api.md's.
    games             bigint      not null default 0,
    wins              bigint      not null default 0,
    online_games      bigint      not null default 0,
    online_wins       bigint      not null default 0,
    online_streak     bigint      not null default 0,
    best_streak       bigint      not null default 0,
    pieces            bigint      not null default 0,
    queens            bigint      not null default 0,
    cushion_pots      bigint      not null default 0,
    multi_pots        bigint      not null default 0,
    clean_sweeps      bigint      not null default 0,
    updated_at        timestamptz not null default now()
);

-- ---------------------------------------------------------------------------
-- Daily missions. A row appears when a mission of that day first moves. The
-- day is the UTC day number (days since 1970-01-01), the same number
-- carrom-core picks the day's missions by.
create table mission_progress (
    user_id    uuid        not null references users (id) on delete cascade,
    day        integer     not null,
    mission_id text        not null,
    progress   integer     not null default 0 check (progress >= 0),
    claimed_at timestamptz,
    primary key (user_id, day, mission_id)
);

-- ---------------------------------------------------------------------------
-- The Journey: the best stars per stage, server-verified by replay, and the
-- checkpoints claimed.
create table journey_stars (
    user_id    uuid        not null references users (id) on delete cascade,
    stage_id   text        not null,
    stars      smallint    not null check (stars between 1 and 3),
    updated_at timestamptz not null default now(),
    primary key (user_id, stage_id)
);

create table journey_checkpoints (
    user_id    uuid        not null references users (id) on delete cascade,
    stage_id   text        not null,
    claimed_at timestamptz not null default now(),
    primary key (user_id, stage_id)
);

-- ---------------------------------------------------------------------------
-- The career: every event won, once. carrom-core derives the unlocks, titles
-- and current tier from this set alone.
create table career_wins (
    user_id  uuid        not null references users (id) on delete cascade,
    event_id text        not null,
    won_at   timestamptz not null default now(),
    primary key (user_id, event_id)
);

-- ---------------------------------------------------------------------------
-- Badges are permanent: earned once, never taken back.
create table player_badges (
    user_id   uuid        not null references users (id) on delete cascade,
    badge_id  text        not null,
    earned_at timestamptz not null default now(),
    primary key (user_id, badge_id)
);

-- ---------------------------------------------------------------------------
-- Ranked quick match: Glicko-2, on the rating scale players see. A player
-- with no row has never played ranked and stands at the table's start rating.
create table ranked (
    user_id    uuid             primary key references users (id) on delete cascade,
    rating     double precision not null,
    rd         double precision not null,
    volatility double precision not null,
    games      integer          not null default 0 check (games >= 0),
    -- The division the rating sits in now, by carrom-core's table.
    division   text             not null,
    updated_at timestamptz      not null default now()
);

-- ---------------------------------------------------------------------------
-- Offline reports, by the id the phone chose. The key is the replay guard:
-- a report sent twice, or twice at once, is processed once, and the second
-- answer is the first one's grants. Reports arrive late and in any order, so
-- nothing about them may depend on what came before them but these rows.
create table progress_reports (
    user_id    uuid        not null references users (id) on delete cascade,
    kind       text        not null check (kind in ('game', 'career')),
    local_id   text        not null,
    -- The first answer's grants. Null only inside the transaction that is
    -- processing the report.
    grants     jsonb,
    created_at timestamptz not null default now(),
    primary key (user_id, kind, local_id)
);

-- ---------------------------------------------------------------------------
-- What each player took from a finished online match: settled once per
-- (match, player), and kept so a player who was away when it ended still
-- gets their rating change and grants with the late game_over.
create table match_results (
    match_id   uuid        not null,
    user_id    uuid        not null references users (id) on delete cascade,
    ranked     boolean     not null,
    -- game_over's rating and grants for this player, as sent.
    rating     jsonb,
    grants     jsonb       not null,
    -- The win coins game_over's rewards reported; null for a player who
    -- did not win, whose game_over carries no rewards.
    win_coins  bigint,
    created_at timestamptz not null default now(),
    primary key (match_id, user_id)
);
