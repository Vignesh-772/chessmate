# 0008 — Voice, and the moderation it obliges

Status: accepted · 2026-08-26

## Context
Voice chat is technically the easy part of this product and legally the hardest.
Both stores treat live voice as user-generated content: Apple's Guideline 1.2
and Google's UGC policy each require a way to **block**, a way to **report**, and
a published moderation contact. Missing any of them is a common rejection —
weeks after the code works.

## Decisions

**Audio never touches our infrastructure.** LiveKit carries it; we mint a
short-lived token saying who may join which room and what they may do there.
That is also what keeps LiveKit replaceable, which was the reason for choosing
it over a proprietary SDK in the first place.

**Tokens are microphone-only and ten minutes long.** Nothing in a chess game
needs a camera, and asking for the permission would be alarming and useless. A
join token is used once; a long-lived one is a credential waiting to be shared.
Data channels are off, so chat goes through our own server where it can be
filtered and retained — a peer-to-peer channel could be neither.

**Age is enforced server-side.** Under-13 accounts get no token at all, and it
is not a setting they can turn on. Under-18 may talk but voice does not start
switched on: an affirmative action is a far better default than discovering
afterwards that a stranger could hear you. The client is open source, so an old
or modified build must not be able to decide any of this for itself.

**The kill switch withholds tokens.** A flag the client can merely honour is not
a kill switch. Turning voice off has to mean nobody can join a room, not that a
button is hidden.

**We do not record audio.** Recording would make moderation easier and drags in
two-party consent laws and GDPR obligations wildly disproportionate to this
product. A report carries who, when and which game. That is enough to act on a
*pattern*, and patterns are what actually get acted on.

**Blocking is symmetric.** If either player has blocked the other they are never
matched. A one-way block would let the blocked party keep turning up, which is
exactly what the person blocking was trying to stop.

**Restriction counts distinct reporters, not reports.** One determined person
filing ten reports is not the same signal as ten people filing one each, and
treating them alike hands anybody a way to get a stranger restricted.

**Reporting blocks by default.** Somebody reporting abuse almost always wants it
to stop as well, and making them do it twice is a poor moment to be pedantic.

## What still needs credentials
Real audio needs a LiveKit account: an API key and secret, and a decision about
hosted versus self-hosted once concurrency is known. The token minting, the age
rules, the kill switch and the whole moderation model are implemented and tested
without one. What cannot be tested here is that two humans can actually hear
each other, which needs a LiveKit project and two devices.
