-- Chess's migration 0011_verified_emails, copied so `identities` keeps chess's
-- shape: the same `store::*` SQL runs against both databases (ADR 0011), and
-- carrom_db_test compares the platform tables column for column.
--
-- Carrom never fills this column. Its accounts are linked, never merged
-- (carrom-guys ADR 0008), so no sign-in joins another account on an address
-- and none is recorded (`accounts::EmailJoining::Never`).
alter table identities add column verified_email text;

create index identities_verified_email_idx
    on identities (verified_email) where verified_email is not null;
