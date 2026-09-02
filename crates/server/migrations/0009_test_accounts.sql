-- Accounts that exist to exercise the product, not to play in it.
--
-- A store reviewer has to create an arena and a private room to check that
-- those features work. Both are things other people can see and join, so a
-- review session leaves litter in front of real players: an arena named
-- "test" at the top of the list, a room somebody stumbles into. The reviewer
-- cannot be asked to tidy up, and we should not be deleting rows behind them
-- to compensate.
--
-- So the account is marked instead, and everything it creates is visible only
-- to accounts marked the same way. The reviewer sees a working product; nobody
-- else sees them working.
--
-- Deliberately NOT a role or a permission. A test account has no extra
-- ability — it cannot see more, do more, or reach anything a normal account
-- cannot. The flag only ever *removes* this account's output from other
-- people's view, which is why it is safe for it to be a plain boolean rather
-- than something that needs auditing.
alter table users add column is_test boolean not null default false;

-- Almost every row is false, so an index only earns its place on the true
-- ones. The queries that read this ask "is the creator of this thing a test
-- account", which is a lookup by id, not a scan — this partial index is for
-- the rarer direction, listing them.
create index users_test_idx on users (id) where is_test;
