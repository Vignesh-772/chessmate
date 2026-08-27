import 'dart:async';

import 'package:flutter/material.dart';

import '../home/home_style.dart';
import 'share_code.dart';
import 'tournaments.dart';

/// The arena lobby: what it is, who is winning, how you are doing, and the
/// button that puts you in the next game.
///
/// This is where a player sits between games, and the reason it exists. The
/// arena used to pair anybody who was free, so a game ended and the next one
/// started before the result had been read — correct on a computer with a
/// lobby on screen and wrong on a phone, where the game IS the screen. Being
/// ready is now something you say.
///
/// Standings are polled rather than pushed. An arena is a leaderboard that
/// changes every few seconds and nobody is harmed by seeing it a moment late,
/// which is not worth a second real-time channel alongside the game socket.
class TournamentPage extends StatefulWidget {
  const TournamentPage({
    super.key,
    required this.client,
    required this.tournamentId,
    this.initial,
  });

  final TournamentsClient client;
  final String tournamentId;

  /// What the list already knew, so the page opens with content rather than a
  /// spinner.
  final Tournament? initial;

  @override
  State<TournamentPage> createState() => _TournamentPageState();
}

class _TournamentPageState extends State<TournamentPage> {
  TournamentDetail? _detail;
  Timer? _poll;
  bool _working = false;
  bool _loaded = false;

  @override
  void initState() {
    super.initState();
    _load();
    _poll = Timer.periodic(const Duration(seconds: 5), (_) => _load());
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    final detail = await widget.client.detail(widget.tournamentId);
    if (!mounted) return;
    setState(() {
      if (detail != null) _detail = detail;
      _loaded = true;
    });
  }

  Future<void> _toggleJoin() async {
    final detail = _detail;
    if (detail == null) return;
    setState(() => _working = true);
    final ok = detail.joined
        ? await widget.client.leave(widget.tournamentId)
        : await widget.client.join(widget.tournamentId);
    if (!mounted) return;
    setState(() => _working = false);
    if (!ok) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            detail.joined
                ? 'Could not withdraw. You may already have played a game.'
                : 'Could not join. That arena may have finished.',
          ),
        ),
      );
    }
    await _load();
  }

  /// Puts this player in, or takes them out of, the pairing pool.
  Future<void> _toggleReady() async {
    final arena = _detail?.tournament;
    if (arena == null) return;
    setState(() => _working = true);
    final updated = await widget.client.setReady(
      widget.tournamentId,
      ready: !arena.yourReady,
    );
    if (!mounted) return;
    setState(() => _working = false);
    if (updated == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Could not reach the arena.')),
      );
    }
    await _load();
  }

  /// Shows the code and QR for getting somebody else in.
  void _share(Tournament arena) {
    showModalBottomSheet<void>(
      context: context,
      backgroundColor: raised,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => Padding(
        padding: const EdgeInsets.fromLTRB(24, 4, 24, 32),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              arena.name,
              textAlign: TextAlign.center,
              style: const TextStyle(
                color: buff,
                fontSize: 20,
                fontWeight: FontWeight.w800,
              ),
            ),
            const SizedBox(height: 18),
            ShareCode(
              code: arena.code,
              payload: JoinLinks.arena(arena.code),
              caption: 'Anyone with this can join, for as long as the arena '
                  'is running.',
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final detail = _detail;
    final arena = detail?.tournament ?? widget.initial;
    final now = DateTime.now();

    return Scaffold(
      backgroundColor: ground,
      appBar: AppBar(
        backgroundColor: ground,
        foregroundColor: buff,
        elevation: 0,
        title: Text(arena?.name ?? 'Arena'),
        actions: [
          if (arena != null && !arena.isFinished)
            IconButton(
              tooltip: 'Share this arena',
              icon: const Icon(Icons.qr_code_2),
              onPressed: () => _share(arena),
            ),
        ],
      ),
      body: SafeArea(
        top: false,
        child: arena == null
            ? Center(
                child: _loaded
                    ? const Text(
                        'That arena is not available.',
                        style: TextStyle(color: muted),
                      )
                    : const CircularProgressIndicator(color: brass),
              )
            : Column(
                children: [
                  Padding(
                    padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
                    child: _Header(arena: arena, now: now),
                  ),
                  const SizedBox(height: 16),
                  Expanded(
                    child: _Standings(
                      standings: detail?.standings ?? const [],
                      loaded: _loaded,
                    ),
                  ),
                  if (!arena.isFinished)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(20, 8, 20, 20),
                      child: _LobbyActions(
                        arena: arena,
                        joined: detail?.joined ?? false,
                        working: _working || detail == null,
                        onJoin: _toggleJoin,
                        onReady: _toggleReady,
                      ),
                    ),
                ],
              ),
      ),
    );
  }
}

class _Header extends StatelessWidget {
  const _Header({required this.arena, required this.now});
  final Tournament arena;
  final DateTime now;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.all(16),
        decoration: BoxDecoration(
          color: raised,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: hairline),
        ),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: arena.isRunning
                              ? winGreen
                              : (arena.isFinished ? muted : brass),
                        ),
                      ),
                      const SizedBox(width: 8),
                      Text(
                        arena.timing(now),
                        style: const TextStyle(
                          color: buff,
                          fontSize: 14,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  Text(
                    '${arena.timeControl}  ·  ${arena.players} '
                    '${arena.players == 1 ? 'player' : 'players'}'
                    '${arena.rated ? '  ·  rated' : ''}',
                    style: const TextStyle(color: muted, fontSize: 12.5),
                  ),
                  const SizedBox(height: 8),
                  const Text(
                    '2 points a win, 1 a draw. Three wins in a row and the '
                    'next one counts double.',
                    style: TextStyle(color: muted, fontSize: 11.5, height: 1.35),
                  ),
                  // Your own line, above everyone else's. Somebody coming back
                  // from a game wants to know what it did to their standing
                  // before they want the leaderboard.
                  if (arena.yourStanding case final standing?) ...[
                    const SizedBox(height: 10),
                    Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 8,
                      ),
                      decoration: BoxDecoration(
                        color: brass.withValues(alpha: 0.10),
                        borderRadius: BorderRadius.circular(8),
                        border: Border.all(color: brass.withValues(alpha: 0.4)),
                      ),
                      child: Row(
                        children: [
                          const Icon(Icons.person_pin, size: 15, color: brass),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Text(
                              standing,
                              style: const TextStyle(
                                color: buff,
                                fontSize: 12.5,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ],
        ),
      );
}

class _Standings extends StatelessWidget {
  const _Standings({required this.standings, required this.loaded});
  final List<Standing> standings;
  final bool loaded;

  @override
  Widget build(BuildContext context) {
    if (standings.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(28),
          child: Text(
            loaded
                ? 'Nobody has joined yet. Be first.'
                : 'Loading standings…',
            style: const TextStyle(color: muted, height: 1.4),
          ),
        ),
      );
    }
    return ListView.builder(
      padding: const EdgeInsets.symmetric(horizontal: 20),
      itemCount: standings.length,
      itemBuilder: (context, index) =>
          _StandingRow(place: index + 1, standing: standings[index]),
    );
  }
}

class _StandingRow extends StatelessWidget {
  const _StandingRow({required this.place, required this.standing});
  final int place;
  final Standing standing;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 10),
        child: Row(
          children: [
            SizedBox(
              width: 26,
              child: Text(
                '$place',
                style: TextStyle(
                  color: place <= 3 ? brass : muted,
                  fontSize: 14,
                  fontWeight: FontWeight.w700,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Flexible(
                        child: Text(
                          standing.displayName,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(
                            color: buff,
                            fontSize: 14.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                      if (standing.onStreak) ...[
                        const SizedBox(width: 6),
                        // The streak is worth showing because it changes what
                        // their next win is worth, not as decoration.
                        const Icon(
                          Icons.local_fire_department,
                          color: brass,
                          size: 15,
                        ),
                      ],
                    ],
                  ),
                  const SizedBox(height: 2),
                  Text(
                    '${standing.wins}W · ${standing.draws}D · '
                    '${standing.losses}L',
                    style: const TextStyle(
                      color: muted,
                      fontSize: 11.5,
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
            ),
            Text(
              '${standing.score}',
              style: const TextStyle(
                color: buff,
                fontSize: 18,
                fontWeight: FontWeight.w800,
                fontFeatures: [FontFeature.tabularFigures()],
              ),
            ),
          ],
        ),
      );
}


/// What the lobby offers: get in, then say when you want a game.
///
/// Two steps rather than one, deliberately. Joining is a commitment to the
/// arena; being ready is a commitment to the NEXT few minutes, and somebody
/// who has just finished a game and is reading the standings has made the
/// first and not the second.
class _LobbyActions extends StatelessWidget {
  const _LobbyActions({
    required this.arena,
    required this.joined,
    required this.working,
    required this.onJoin,
    required this.onReady,
  });

  final Tournament arena;
  final bool joined;
  final bool working;
  final VoidCallback onJoin;
  final VoidCallback onReady;

  @override
  Widget build(BuildContext context) {
    if (!joined) {
      return Column(
        children: [
          PrimaryButton(
            label: working ? '…' : 'Join arena',
            onPressed: working ? null : onJoin,
          ),
          const SizedBox(height: 10),
          const Text(
            'Joining puts you on the board. You choose when to play.',
            textAlign: TextAlign.center,
            style: TextStyle(color: muted, fontSize: 12, height: 1.35),
          ),
        ],
      );
    }

    if (!arena.isRunning) {
      return Column(
        children: [
          OutlinedButton(
            onPressed: working ? null : onJoin,
            style: OutlinedButton.styleFrom(
              foregroundColor: muted,
              side: const BorderSide(color: hairline),
            ),
            child: const Text('Withdraw'),
          ),
          const SizedBox(height: 10),
          Text(
            'You are in. It starts ${arena.timing(DateTime.now())}.',
            textAlign: TextAlign.center,
            style: const TextStyle(color: muted, fontSize: 12, height: 1.35),
          ),
        ],
      );
    }

    return Column(
      children: [
        if (arena.yourReady) ...[
          Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              const SizedBox(
                width: 15,
                height: 15,
                child: CircularProgressIndicator(strokeWidth: 2, color: brass),
              ),
              const SizedBox(width: 10),
              Text(
                'Looking for an opponent…',
                style: const TextStyle(
                  color: buff,
                  fontSize: 14,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ],
          ),
          const SizedBox(height: 12),
          OutlinedButton(
            onPressed: working ? null : onReady,
            style: OutlinedButton.styleFrom(
              foregroundColor: muted,
              side: const BorderSide(color: hairline),
            ),
            child: const Text('Not just yet'),
          ),
        ] else ...[
          PrimaryButton(
            label: working ? '…' : "I'm ready",
            onPressed: working ? null : onReady,
          ),
          const SizedBox(height: 10),
          const Text(
            'Nothing starts until you say so. Take as long as you like over '
            'the standings.',
            textAlign: TextAlign.center,
            style: TextStyle(color: muted, fontSize: 12, height: 1.35),
          ),
        ],
      ],
    );
  }
}
