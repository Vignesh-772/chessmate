-- Every action taken from the admin dashboard (owner's item 10), for the record:
-- grants of coins and room cards, rooms closed, reports closed.
create table admin_actions (
    id         bigserial   primary key,
    action     text        not null,
    target     text        not null,
    detail     jsonb       not null default '{}',
    created_at timestamptz not null default now()
);
create index admin_actions_recent on admin_actions (created_at desc);
