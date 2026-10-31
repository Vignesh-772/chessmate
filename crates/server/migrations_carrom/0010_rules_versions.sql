-- Rules versions (carrom-guys docs/api.md, "Rules versions"): a room belongs
-- to the rules version of the app that opened it, and only apps on that
-- version may join it or play its games. Rooms from before versions were all
-- opened by apps on rules 1, which is what an app that names no version plays.
alter table rooms add column rules integer not null default 1 check (rules >= 1);
