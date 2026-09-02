-- Deleting an account becomes a request with a grace period.
--
-- It used to be `delete from users` the moment the button was pressed, which
-- is irreversible and immediate — and the one thing people do immediately
-- after deleting an account in anger or by accident is want it back. There is
-- nothing to give them: the games, the rating and the player id are gone in
-- the same statement, and no support conversation can undo it.
--
-- So the row is marked instead, every session is revoked, and the account is
-- actually erased 24 hours later by the sweeper in `main.rs`. Signing in
-- before then cancels the request, which is the whole point: the way back is
-- the thing they already know how to do, with no email to find and nobody to
-- ask.
--
-- The grace period does not weaken the promise. Play requires deletion to
-- happen, not to be instantaneous, and the account is unreachable throughout —
-- the sessions are gone, so "signing in" means proving it was theirs.
alter table users add column deletion_requested_at timestamptz;

-- The sweeper asks for exactly one thing: which rows are past their grace
-- period. Almost every row is null, so the index only carries the ones that
-- are not.
create index users_pending_deletion_idx
    on users (deletion_requested_at)
    where deletion_requested_at is not null;
