-- The address a Google or Apple identity's issuer vouched for.
--
-- Signing in with Apple under the same address as an existing Google account
-- used to make a second account, because identities match on the issuer's own
-- subject and nothing else. This column is what lets the second provider join
-- the first one's account instead.
--
-- Only issuer-verified addresses are stored here, lower-cased. The email
-- provider's addresses are never verified — nothing sends mail yet — and stay
-- in `subject`, out of this column: otherwise a password account made with
-- somebody else's address could claim their Google or Apple sign-in.
alter table identities add column verified_email text;

create index identities_verified_email_idx
    on identities (verified_email) where verified_email is not null;
