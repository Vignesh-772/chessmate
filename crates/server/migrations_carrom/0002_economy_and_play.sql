-- Carrom Guys: coins, room cards, cosmetics, purchases, ads, rooms, matches.

-- ---------------------------------------------------------------------------
-- Money.
--
-- The ledger is the record and the wallet is its running total. Nothing but
-- the trigger below ever writes a balance: code inserts a ledger row and the
-- wallet follows in the same statement. So a balance cannot be changed
-- without an entry saying why, and the two cannot drift apart.
--
-- The CHECKs on the wallet are what refuse an overdraft. An entry that would
-- take a balance below zero fails as a whole, entry included. Nothing reads
-- the balance first and then writes it, so two purchases racing cannot both
-- spend the same coins.

create table wallets (
    user_id    uuid        primary key references users (id) on delete cascade,
    coins      bigint      not null default 0 check (coins >= 0),
    room_cards bigint      not null default 0 check (room_cards >= 0),
    updated_at timestamptz not null default now()
);

create table ledger (
    id               bigserial   primary key,
    user_id          uuid        not null references users (id) on delete cascade,
    delta_coins      bigint      not null default 0,
    delta_room_cards bigint      not null default 0,
    reason           text        not null
                     check (reason in ('daily', 'shop', 'iap', 'ad', 'win',
                                       'room_start', 'admin')),
    -- What the entry was for: an item id, an order id, a match id.
    ref              text,
    -- The replay guard. Every request that moves money names the one entry it
    -- may make, and a second attempt finds this taken and changes nothing.
    -- Server-made keys are unique by construction (`room:{id}:start`,
    -- `iap:{store}:{order}`); a key a client chose is prefixed with the
    -- user's id before it gets here, so one player's key cannot collide with
    -- another's.
    idempotency_key  text        not null unique,
    created_at       timestamptz not null default now(),
    check (delta_coins <> 0 or delta_room_cards <> 0)
);

create index ledger_user_idx on ledger (user_id, created_at desc);

create function ledger_apply() returns trigger
language plpgsql as $$
begin
    insert into wallets (user_id) values (new.user_id)
        on conflict (user_id) do nothing;
    update wallets
       set coins      = coins + new.delta_coins,
           room_cards = room_cards + new.delta_room_cards,
           updated_at = now()
     where user_id = new.user_id;
    return new;
end
$$;

create trigger ledger_apply after insert on ledger
    for each row execute function ledger_apply();

-- Append-only: a correction is a new entry, never an edit. Deletion is left
-- alone on purpose. Erasing an account has to take its ledger with it, and
-- that arrives as a cascade the trigger could not tell apart from anything
-- else.
create function ledger_is_append_only() returns trigger
language plpgsql as $$
begin
    raise exception 'ledger entries are never changed; append a correcting entry instead';
end
$$;

create trigger ledger_no_update before update on ledger
    for each row execute function ledger_is_append_only();

-- ---------------------------------------------------------------------------
-- Cosmetics.

create table inventory (
    user_id     uuid        not null references users (id) on delete cascade,
    item_id     text        not null,
    -- 'starter' | 'shop' | 'iap'
    source      text        not null,
    acquired_at timestamptz not null default now(),
    primary key (user_id, item_id)
);

-- What is equipped must be owned, and the foreign key says so. The starter
-- items are granted to every account, so there is always something to point at.
create table equipped (
    user_id    uuid        not null,
    slot       text        not null check (slot in ('striker', 'board', 'coins')),
    item_id    text        not null,
    updated_at timestamptz not null default now(),
    primary key (user_id, slot),
    foreign key (user_id, item_id) references inventory (user_id, item_id) on delete cascade
);

-- ---------------------------------------------------------------------------
-- Store purchases.
--
-- A row per order, kept even after the account is erased (`set null`): the
-- unique key is what guarantees one order grants once, and deleting it along
-- with an account would let the same purchase token be replayed into a new one.
create table purchases (
    id          uuid        primary key,
    user_id     uuid        references users (id) on delete set null,
    store       text        not null check (store in ('play', 'fake')),
    order_id    text        not null,
    product_id  text        not null,
    -- Hashed like a refresh token: a purchase token is a bearer credential
    -- against the Play API.
    token_hash  bytea       not null,
    granted     jsonb       not null,
    created_at  timestamptz not null default now(),
    -- Null until Play has been told the purchase is consumed. A grant whose
    -- consume failed is retried by the next verify of the same token.
    consumed_at timestamptz,
    unique (store, order_id)
);

-- ---------------------------------------------------------------------------
-- Rewarded ads.
--
-- A ticket is issued before the ad is shown and travels to AdMob as the SSV
-- `custom_data`; AdMob's signed callback names it again. Issuing tickets is
-- where the daily cap is enforced, so a client cannot bank tickets past it.
create table ad_tickets (
    ticket         text        primary key,
    user_id        uuid        not null references users (id) on delete cascade,
    reward         text        not null check (reward in ('coins', 'room_card')),
    created_at     timestamptz not null default now(),
    expires_at     timestamptz not null,
    redeemed_at    timestamptz,
    transaction_id text
);

create index ad_tickets_user_idx on ad_tickets (user_id, created_at desc);

-- One row per AdMob transaction, kept past account erasure for the same
-- reason as purchases: the unique key is the exactly-once guarantee.
create table ad_rewards (
    transaction_id text        primary key,
    ticket         text        not null,
    user_id        uuid        references users (id) on delete set null,
    reward         text        not null,
    ad_unit        text,
    created_at     timestamptz not null default now()
);

-- ---------------------------------------------------------------------------
-- Daily bonus. One row per player per UTC day; the key is the rule.
create table daily_claims (
    user_id    uuid        not null references users (id) on delete cascade,
    day        date        not null,
    claimed_at timestamptz not null default now(),
    primary key (user_id, day)
);

-- ---------------------------------------------------------------------------
-- Private rooms.
--
-- Members are an array on the room rather than a join table because joining
-- has to be one atomic check-and-take of a seat. A single-row UPDATE does that
-- under the row lock; a join table needs a count and an insert that two
-- players can interleave.
create table rooms (
    id         uuid        primary key,
    code       text        not null,
    host_id    uuid        not null references users (id) on delete cascade,
    seats      smallint    not null check (seats between 2 and 4),
    mode       text        not null check (mode in ('freestyle', 'classic', 'disc_pool')),
    -- Seat order. The host is always members[1].
    members    uuid[]      not null default '{}',
    status     text        not null default 'open' check (status in ('open', 'closed')),
    created_at timestamptz not null default now(),
    expires_at timestamptz not null,
    check (cardinality(members) <= seats)
);

create unique index rooms_open_code_idx on rooms (upper(code)) where status = 'open';
create index rooms_host_idx on rooms (host_id, created_at desc);

-- ---------------------------------------------------------------------------
-- Finished matches, for history and for the win-coin cap's audit trail.
create table matches (
    id          uuid        primary key,
    mode        text        not null,
    players     uuid[]      not null,
    winners     uuid[]      not null,
    reason      text        not null
                check (reason in ('finished', 'resigned', 'abandoned', 'timed_out')),
    room_id     uuid,
    shots       integer     not null,
    final_hash  text        not null,
    started_at  timestamptz not null,
    ended_at    timestamptz not null default now()
);
