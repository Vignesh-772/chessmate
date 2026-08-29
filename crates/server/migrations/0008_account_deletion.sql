-- Deleting an account, from inside the app and from the open web.
--
-- Two paths, because Google Play requires both and they are not the same
-- problem. Signed in, the account is already proven and the deletion happens
-- immediately — `delete from users` is enough, since every table referencing a
-- user cascades or nulls (see 0001..0007). From the website there is no proof
-- of anything: somebody typed an address. That path records a request, which a
-- person then matches to an account before acting on it.
--
-- Only the second needs a table. The first deletes rows and leaves none.

create table deletion_requests (
    id           uuid primary key,

    -- Where to reply. This is the only thing the form truly requires: without
    -- an address the request cannot be acknowledged, questioned, or confirmed
    -- as done.
    email        text        not null,

    -- Whatever the person offered to help find the account — a display name, a
    -- player id, the address they signed in with if it differs. Free text on
    -- purpose: unlike an abuse report, there is no fixed list of ways to say
    -- "this is which account I mean", and refusing the detail would mean
    -- writing back to ask for it every time.
    account_ref  text        not null default '',

    -- From a fixed list, and optional. It exists to spot a pattern in why
    -- people leave, not to make anyone justify themselves.
    reason       text        not null default 'unspecified'
                 check (reason in ('stopping', 'privacy', 'duplicate',
                                   'problem', 'other', 'unspecified')),

    status       text        not null default 'pending'
                 check (status in ('pending', 'completed', 'rejected')),

    created_at   timestamptz not null default now(),
    handled_at   timestamptz,

    -- What was done, for the audit trail that proves the request was honoured.
    note         text,

    -- Set once handled, and only then. A row claiming to be finished with no
    -- time on it is a bug, not a state.
    check ((status = 'pending') = (handled_at is null))
);

-- One open request per address.
--
-- Pressing the button twice is the same request, and a queue with the same
-- person in it four times wastes the time of whoever works through it. Once a
-- request is handled the index stops applying, so somebody who returns, makes
-- a new account and later wants that one gone is not blocked by their own
-- history.
create unique index deletion_requests_open_idx
    on deletion_requests (lower(email)) where status = 'pending';

-- The queue is read in the order it arrived.
create index deletion_requests_pending_idx
    on deletion_requests (created_at) where status = 'pending';
