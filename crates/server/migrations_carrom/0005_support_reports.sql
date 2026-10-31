-- "Report a problem" from the game's Help & support (owner's item 9). The admin
-- dashboard lists and closes them. The log tail is the game's recent log lines,
-- attached only when the player leaves the box ticked.
create table support_reports (
    id          bigserial   primary key,
    user_id     uuid        not null references users (id) on delete cascade,
    category    text        not null check (category in ('bug', 'account', 'player', 'other')),
    message     text        not null check (char_length(message) between 1 and 2000),
    app_version text,
    device      text,
    log_tail    text        check (log_tail is null or octet_length(log_tail) <= 16384),
    status      text        not null default 'open' check (status in ('open', 'closed')),
    created_at  timestamptz not null default now()
);
create index support_reports_open on support_reports (created_at desc) where status = 'open';
create index support_reports_user on support_reports (user_id, created_at desc);
