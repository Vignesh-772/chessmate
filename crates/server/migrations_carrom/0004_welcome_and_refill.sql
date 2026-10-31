-- The owner's economy rules of 3 October 2026 (carrom-guys docs/plan-2026-10.md):
--
-- * Every account is welcomed once with room cards and coins ('welcome').
-- * Free room cards come back one every 30 minutes while a player holds fewer
--   than 4 ('refill'). The clock is stored on the wallet; NULL means it is not
--   running (the player holds 4 or more). Cards above 4 are never touched.

alter table ledger drop constraint ledger_reason_check;
alter table ledger add constraint ledger_reason_check
    check (reason in ('daily', 'shop', 'iap', 'ad', 'win', 'room_start', 'admin',
                      'level_up', 'free_chest', 'stage', 'checkpoint', 'star_road',
                      'mission', 'match', 'career', 'division', 'badge',
                      'welcome', 'refill'));

alter table wallets add column cards_refill_at timestamptz;
