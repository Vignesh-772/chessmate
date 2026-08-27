-- Signing in with an email address.
--
-- Every account has been real since first launch — the device identity makes
-- one immediately, with a generated name. What an account has NOT had is a way
-- to reach it from a second phone, which is the actual thing "guest" was
-- standing in for. This is the first way to do that which needs no OAuth
-- credentials and no store account.

alter table identities drop constraint identities_provider_check;
alter table identities add constraint identities_provider_check
    check (provider in ('google', 'apple', 'play_games',
                        'game_center', 'device', 'email'));

-- Only the email provider has one. The others are verified by their issuer and
-- we never see a secret at all.
--
-- Argon2id with a per-hash salt, stored in the PHC string that carries its own
-- parameters — so raising the cost later does not invalidate existing hashes.
alter table identities add column secret_hash text;

-- An email identifies one account, case-insensitively.
--
-- The comment on `subject` above says it is never an email, because a provider
-- subject must be stable and emails get reassigned. That still holds for
-- Google and Apple. Here the email IS the identifier the person types, so it
-- is the subject by definition — normalised to lower case on the way in, and
-- this index is what stops "Vicky@" and "vicky@" becoming two accounts.
create unique index identities_email_idx
    on identities (lower(subject)) where provider = 'email';

-- A password without an email to reset it is a lockout waiting to happen, so
-- the address is kept verifiable even though nothing sends mail yet.
alter table identities add column verified_at timestamptz;
