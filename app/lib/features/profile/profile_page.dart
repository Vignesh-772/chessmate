import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/chess/moves.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../analysis/analysis_page.dart';
import '../pieces/clay_piece.dart';
import 'profile.dart';

// The landing screen's palette. The profile is part of that shop window, not
// a Material settings page.
const _ground = Color(0xFF10201A);
const _raised = Color(0xFF16291F);
const _buff = Color(0xFFE8EBE3);
const _muted = Color(0xFF8FA396);
const _brass = Color(0xFFC9A227);
const _hairline = Color(0xFF23392E);
const _win = Color(0xFF4FA97B);
const _loss = Color(0xFFC0563F);

/// A player's record: ratings, results, and the games behind them.
class ProfilePage extends StatefulWidget {
  const ProfilePage({
    super.key,
    required this.client,
    this.playerId,
    this.title,
    this.onOpenHistory,
    this.config,
  });

  final ProfileClient client;

  /// Null shows the signed-in player.
  final String? playerId;
  final String? title;

  /// Opens the full games list. Null on somebody else's profile — their game
  /// history is theirs.
  final VoidCallback? onOpenHistory;

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  @override
  State<ProfilePage> createState() => _ProfilePageState();
}

class _ProfilePageState extends State<ProfilePage> {
  Profile? _profile;
  bool _loading = true;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final id = widget.playerId;
    final profile =
        id == null ? await widget.client.me() : await widget.client.of(id);
    if (!mounted) return;
    setState(() {
      _profile = profile;
      _loading = false;
    });
  }

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// Opens the review screen for a finished game.
  ///
  /// The moves are fetched on demand rather than with the profile: a list of
  /// twenty games would otherwise carry a few thousand moves nobody has asked
  /// to see.
  Future<void> _review(GameSummary game) async {
    final moves = await widget.client.gameMoves(game.id);
    if (!mounted) return;
    if (moves == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Could not load that game.')),
      );
      return;
    }
    final replayed = replayUci(moves);
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => AnalysisPage(
          positions: replayed.positions,
          moves: replayed.moves,
          sans: replayed.sans,
          orientation: game.playedWhite ? Side.white : Side.black,
        ),
      ),
    );
  }

  /// Changes the display name.
  ///
  /// Offered only on your own profile: renaming somebody else is not a thing.
  Future<void> _rename(Profile profile) async {
    final controller = TextEditingController(text: profile.displayName);
    final chosen = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Your name'),
        content: TextField(
          controller: controller,
          autofocus: true,
          maxLength: 24,
          decoration: const InputDecoration(
            counterText: '',
            helperText: 'Shown on the leaderboard and in your games.',
          ),
          onSubmitted: (value) => Navigator.of(context).pop(value),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(controller.text),
            child: const Text('Save'),
          ),
        ],
      ),
    );
    controller.dispose();
    if (chosen == null || !mounted) return;

    final complaint = await widget.client.rename(chosen.trim());
    if (!mounted) return;
    if (complaint != null) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(complaint)));
      return;
    }
    await _load();
  }

  /// Adds an email and password to this account.
  ///
  /// Not a sign-up screen, and worded so: the account already exists and is
  /// holding their rating. This is only about being able to reach it again.
  Future<void> _linkEmail(Profile profile) async {
    final result = await showModalBottomSheet<({String email, String password})>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      backgroundColor: _raised,
      builder: (_) => const _EmailSheet(),
    );
    if (result == null || !mounted) return;

    final complaint =
        await widget.client.linkEmail(result.email, result.password);
    if (!mounted) return;
    if (complaint != null) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(complaint)));
      return;
    }
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(
        content: Text('Email added. Your games will follow you now.'),
      ),
    );
    await _load();
  }

  /// Links a platform account.
  ///
  /// There is no Google or Apple SDK wired up yet, so this asks the server and
  /// shows what it says — which is currently that the provider is not set up.
  /// That is a truthful answer, and better than a button that does nothing.
  Future<void> _link(String provider) async {
    final complaint = await widget.client.link(provider, '');
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(complaint ?? 'Linked.')),
    );
    if (complaint == null) await _load();
  }

  @override
  Widget build(BuildContext context) {
    final profile = _profile;
    return Scaffold(
      backgroundColor: _ground,
      appBar: AppBar(
        backgroundColor: _ground,
        foregroundColor: _buff,
        elevation: 0,
        title: Text(widget.title ?? 'Profile'),
      ),
      body: SafeArea(
        top: false,
        child: switch ((_loading, profile)) {
          (true, _) => const Center(
              child: CircularProgressIndicator(color: _brass),
            ),
          (false, null) => _Unavailable(onRetry: () {
              setState(() => _loading = true);
              _load();
            }),
          (false, final p!) => RefreshIndicator(
              color: _brass,
              backgroundColor: _raised,
              onRefresh: _load,
              child: ListView(
                padding: const EdgeInsets.fromLTRB(20, 8, 20, 32),
                children: [
                  _Identity(
                    profile: p,
                    onRename: () => _rename(p),
                  ),
                  const SizedBox(height: 18),
                  _AccountCard(
                    profile: p,
                    onLink: _link,
                    onLinkEmail: () => _linkEmail(p),
                  ),
                  const SizedBox(height: 24),
                  _Ratings(ratings: p.ratings),
                  const SizedBox(height: 22),
                  _Record(profile: p),
                  const SizedBox(height: 18),
                  _AllGamesButton(
                    total: p.allGamesPlayed,
                    onTap: widget.onOpenHistory,
                  ),
                  const SizedBox(height: 22),
                  _Wallet(points: p.points, coins: p.coins),
                  const SizedBox(height: 26),
                  const _Eyebrow('Recent games'),
                  const SizedBox(height: 8),
                  if (p.recentGames.isEmpty)
                    const Padding(
                      padding: EdgeInsets.symmetric(vertical: 18),
                      child: Text(
                        'No games yet. Play someone online and they will '
                        'appear here, rated and ready to review.',
                        style: TextStyle(color: _muted, height: 1.4),
                      ),
                    )
                  else
                    for (final game in p.recentGames)
                      _GameRow(
                        game: game,
                        // Null leaves the row as a record rather than a
                        // control, which is what it is with review off.
                        onTap: _flag(Feature.analysis)
                            ? () => _review(game)
                            : null,
                      ),
                ],
              ),
            ),
        },
      ),
    );
  }
}

class _Unavailable extends StatelessWidget {
  const _Unavailable({required this.onRetry});
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) => Center(
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              const Icon(Icons.cloud_off, color: _muted, size: 34),
              const SizedBox(height: 14),
              const Text(
                'Could not reach the server',
                style: TextStyle(
                  color: _buff,
                  fontSize: 17,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 6),
              const Text(
                'Your profile lives online. Everything you can play offline '
                'still works.',
                textAlign: TextAlign.center,
                style: TextStyle(color: _muted, height: 1.4),
              ),
              const SizedBox(height: 18),
              OutlinedButton(
                onPressed: onRetry,
                style: OutlinedButton.styleFrom(
                  foregroundColor: _buff,
                  side: const BorderSide(color: _hairline),
                ),
                child: const Text('Try again'),
              ),
            ],
          ),
        ),
      );
}

class _Identity extends StatelessWidget {
  const _Identity({required this.profile, this.onRename});

  final Profile profile;

  /// Null on somebody else's profile: renaming another player is not a thing.
  final VoidCallback? onRename;

  @override
  Widget build(BuildContext context) {
    final headline = profile.headline;
    return Row(
      children: [
        // The player's own piece, from the same set the opponents are drawn
        // from. Which piece is a function of their rating, so it changes as
        // they improve.
        PieceOnSquare(
          role: pieceForLevel(_levelForRating(headline.rating)),
          side: Side.white,
          squareIsLight: false,
          size: 78,
        ),
        const SizedBox(width: 16),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Flexible(
                    child: Text(
                      profile.displayName,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(
                        color: _buff,
                        fontSize: 23,
                        fontWeight: FontWeight.w800,
                        letterSpacing: -0.5,
                      ),
                    ),
                  ),
                  if (onRename != null)
                    IconButton(
                      tooltip: 'Change your name',
                      onPressed: onRename,
                      visualDensity: VisualDensity.compact,
                      icon: const Icon(Icons.edit_outlined,
                          size: 16, color: _muted),
                    ),
                ],
              ),
              const SizedBox(height: 2),
              // No "guest" anywhere. The account has been real since first
              // launch; what it may lack is a way back to it from another
              // phone, and that belongs on the account card below rather than
              // as a label on the person.
              // Every game counts here, however it was played. Offline games
              // used to be counted nowhere at all, so twenty against the
              // computer still read as "no games played".
              Text(
                '${profile.allGamesPlayed} '
                '${profile.allGamesPlayed == 1 ? 'game' : 'games'} played'
                '${profile.offlineGamesPlayed > 0 ? '  ·  ${profile.offlineGamesPlayed} offline' : ''}',
                style: const TextStyle(color: _muted, fontSize: 13),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

/// The account: who you are to the server, and how to reach it from a second
/// device.
///
/// There is no "guest" state here, because there never really was one. The
/// account is created on first launch with a name, an id and a rating, and it
/// stays the same account forever. The only thing it can be missing is a way
/// back to it if this phone is lost — which is what linking is for, and what
/// this card is about.
class _AccountCard extends StatelessWidget {
  const _AccountCard({
    required this.profile,
    required this.onLink,
    required this.onLinkEmail,
  });

  final Profile profile;
  final void Function(String provider) onLink;
  final VoidCallback onLinkEmail;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.fromLTRB(16, 14, 16, 14),
        decoration: BoxDecoration(
          color: _raised,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: _hairline),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const _Eyebrow('Your player id'),
            const SizedBox(height: 6),
            Row(
              children: [
                SelectableText(
                  profile.publicId.isEmpty ? '—' : profile.publicId,
                  style: const TextStyle(
                    color: _brass,
                    fontSize: 22,
                    fontWeight: FontWeight.w800,
                    letterSpacing: 3,
                  ),
                ),
                const SizedBox(width: 8),
                IconButton(
                  tooltip: 'Copy your id',
                  visualDensity: VisualDensity.compact,
                  icon: const Icon(Icons.copy, size: 15, color: _muted),
                  onPressed: profile.publicId.isEmpty
                      ? null
                      : () {
                          Clipboard.setData(
                            ClipboardData(text: profile.publicId),
                          );
                          ScaffoldMessenger.of(context).showSnackBar(
                            const SnackBar(content: Text('Player id copied')),
                          );
                        },
                ),
              ],
            ),
            const SizedBox(height: 2),
            const Text(
              'This is how other players find you. It never changes.',
              style: TextStyle(color: _muted, fontSize: 12, height: 1.35),
            ),
            const SizedBox(height: 18),
            const _Eyebrow('Getting back in'),
            const SizedBox(height: 8),
            if (profile.isRecoverable)
              Row(
                children: [
                  const Icon(Icons.check_circle_outline,
                      size: 16, color: _win),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      'Linked to ${profile.linkedProviders.map(_providerName).join(' and ')}. '
                      'Sign in with it on a new phone and everything follows.',
                      style: const TextStyle(
                        color: _muted,
                        fontSize: 12.5,
                        height: 1.4,
                      ),
                    ),
                  ),
                ],
              )
            else ...[
              const Text(
                'Your rating and games are on this phone only. Add an email '
                'and they follow you to the next one.',
                style: TextStyle(color: _muted, fontSize: 12.5, height: 1.4),
              ),
              const SizedBox(height: 12),
              SizedBox(
                width: double.infinity,
                child: FilledButton.icon(
                  onPressed: onLinkEmail,
                  style: FilledButton.styleFrom(
                    backgroundColor: _brass,
                    foregroundColor: _ground,
                  ),
                  icon: const Icon(Icons.mail_outline, size: 18),
                  label: const Text('Add an email'),
                ),
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: OutlinedButton(
                      onPressed: () => onLink('google'),
                      style: OutlinedButton.styleFrom(
                        foregroundColor: _buff,
                        side: const BorderSide(color: _hairline),
                      ),
                      child: const Text('Google'),
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: OutlinedButton(
                      onPressed: () => onLink('apple'),
                      style: OutlinedButton.styleFrom(
                        foregroundColor: _buff,
                        side: const BorderSide(color: _hairline),
                      ),
                      child: const Text('Apple'),
                    ),
                  ),
                ],
              ),
            ],
          ],
        ),
      );

  static String _providerName(String provider) => switch (provider) {
        'email' => 'an email',
        'google' => 'Google',
        'apple' => 'Apple',
        'play_games' => 'Play Games',
        'game_center' => 'Game Center',
        _ => provider,
      };
}

/// A rating maps onto the offline ladder so the profile piece means something.
int _levelForRating(int rating) => switch (rating) {
      < 800 => 1,
      < 1100 => 2,
      < 1350 => 3,
      < 1600 => 4,
      < 1850 => 5,
      < 2100 => 6,
      < 2350 => 7,
      _ => 8,
    };

class _Ratings extends StatelessWidget {
  const _Ratings({required this.ratings});
  final List<RatingEntry> ratings;

  @override
  Widget build(BuildContext context) {
    // Every pool is shown, played or not, so the shape of the screen does not
    // change as somebody tries a new time control for the first time.
    const pools = ['bullet', 'blitz', 'rapid', 'classical'];
    final byPool = {for (final r in ratings) r.speed: r};

    return Row(
      children: [
        for (final pool in pools) ...[
          Expanded(
            child: _RatingCard(
              pool: pool,
              entry: byPool[pool],
            ),
          ),
          if (pool != pools.last) const SizedBox(width: 8),
        ],
      ],
    );
  }
}

class _RatingCard extends StatelessWidget {
  const _RatingCard({required this.pool, required this.entry});
  final String pool;
  final RatingEntry? entry;

  @override
  Widget build(BuildContext context) {
    final played = entry != null && entry!.gamesPlayed > 0;
    return Container(
      padding: const EdgeInsets.symmetric(vertical: 12, horizontal: 6),
      decoration: BoxDecoration(
        color: _raised,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: _hairline),
      ),
      child: Column(
        children: [
          Text(
            pool[0].toUpperCase() + pool.substring(1),
            style: const TextStyle(
              color: _muted,
              fontSize: 10,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.9,
            ),
          ),
          const SizedBox(height: 6),
          Text(
            played ? entry!.label : '—',
            style: TextStyle(
              color: played ? _buff : _muted.withValues(alpha: 0.45),
              fontSize: 19,
              fontWeight: FontWeight.w800,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ],
      ),
    );
  }
}

class _Record extends StatelessWidget {
  const _Record({required this.profile});
  final Profile profile;

  @override
  Widget build(BuildContext context) {
    final total = profile.gamesPlayed;
    if (total == 0) return const SizedBox.shrink();

    Widget segment(int count, Color colour) => Expanded(
          flex: count == 0 ? 0 : count,
          child: Container(height: 8, color: colour),
        );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        const _Eyebrow('Record'),
        const SizedBox(height: 8),
        ClipRRect(
          borderRadius: BorderRadius.circular(4),
          child: Row(
            children: [
              segment(profile.wins, _win),
              segment(profile.draws, _muted),
              segment(profile.losses, _loss),
            ],
          ),
        ),
        const SizedBox(height: 8),
        Text(
          '${profile.wins} won  ·  ${profile.draws} drawn  ·  '
          '${profile.losses} lost',
          style: const TextStyle(
            color: _muted,
            fontSize: 12.5,
            fontFeatures: [FontFeature.tabularFigures()],
          ),
        ),
      ],
    );
  }
}

class _Wallet extends StatelessWidget {
  const _Wallet({required this.points, required this.coins});
  final int points;
  final int coins;

  @override
  Widget build(BuildContext context) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: _hairline),
        ),
        child: Row(
          children: [
            _Wallet._item('Points', points),
            const SizedBox(width: 24),
            _Wallet._item('Coins', coins),
            const Spacer(),
            const Text(
              'Coming soon',
              style: TextStyle(
                color: _muted,
                fontSize: 11,
                fontWeight: FontWeight.w600,
                letterSpacing: 0.6,
              ),
            ),
          ],
        ),
      );

  static Widget _item(String label, int value) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            label.toUpperCase(),
            style: const TextStyle(
              color: _muted,
              fontSize: 9.5,
              fontWeight: FontWeight.w700,
              letterSpacing: 1.1,
            ),
          ),
          const SizedBox(height: 3),
          Text(
            '$value',
            style: const TextStyle(
              color: _buff,
              fontSize: 17,
              fontWeight: FontWeight.w800,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
          ),
        ],
      );
}

class _GameRow extends StatelessWidget {
  const _GameRow({required this.game, this.onTap});
  final GameSummary game;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final colour = switch (game.outcome) {
      'win' => _win,
      'loss' => _loss,
      _ => _muted,
    };
    final delta = game.ratingDelta;

    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 11, horizontal: 4),
        child: Row(
          children: [
            Container(
              width: 8,
              height: 8,
              decoration: BoxDecoration(color: colour, shape: BoxShape.circle),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    game.opponentName,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      color: _buff,
                      fontSize: 14.5,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    '${game.timeControl}  ·  ${game.terminationLabel}  ·  '
                    '${game.moveCount} moves',
                    style: const TextStyle(color: _muted, fontSize: 11.5),
                  ),
                ],
              ),
            ),
            if (delta != null)
              Text(
                delta > 0 ? '+$delta' : '$delta',
                style: TextStyle(
                  color: delta > 0 ? _win : (delta < 0 ? _loss : _muted),
                  fontSize: 14,
                  fontWeight: FontWeight.w700,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            const SizedBox(width: 6),
            const Icon(Icons.chevron_right, color: _muted, size: 18),
          ],
        ),
      ),
    );
  }
}

class _Eyebrow extends StatelessWidget {
  const _Eyebrow(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => Text(
        text.toUpperCase(),
        style: const TextStyle(
          color: _muted,
          fontSize: 10.5,
          fontWeight: FontWeight.w700,
          letterSpacing: 1.6,
        ),
      );
}


/// Collects an email and a password.
///
/// One password field, not two. A confirmation field is a habit from an era
/// before password managers and reveal buttons; it catches almost nothing and
/// annoys everybody, and getting it wrong here is recoverable anyway.
class _EmailSheet extends StatefulWidget {
  const _EmailSheet();

  @override
  State<_EmailSheet> createState() => _EmailSheetState();
}

class _EmailSheetState extends State<_EmailSheet> {
  final _email = TextEditingController();
  final _password = TextEditingController();
  bool _reveal = false;
  String? _error;

  @override
  void dispose() {
    _email.dispose();
    _password.dispose();
    super.dispose();
  }

  void _submit() {
    final email = _email.text.trim();
    final password = _password.text;
    if (!email.contains('@') || !email.contains('.')) {
      setState(() => _error = 'That does not look like an email address.');
      return;
    }
    if (password.length < 8) {
      setState(() => _error = 'Use at least 8 characters.');
      return;
    }
    Navigator.of(context).pop((email: email, password: password));
  }

  @override
  Widget build(BuildContext context) => Padding(
        padding: EdgeInsets.fromLTRB(
          24,
          4,
          24,
          24 + MediaQuery.of(context).viewInsets.bottom,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Add an email',
              style: TextStyle(
                color: _buff,
                fontSize: 20,
                fontWeight: FontWeight.w800,
              ),
            ),
            const SizedBox(height: 6),
            const Text(
              'Your account and rating already exist — this is how you get '
              'back to them on a new phone.',
              style: TextStyle(color: _muted, fontSize: 13, height: 1.4),
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _email,
              autofocus: true,
              keyboardType: TextInputType.emailAddress,
              autofillHints: const [AutofillHints.email],
              textInputAction: TextInputAction.next,
              style: const TextStyle(color: _buff),
              decoration: const InputDecoration(
                labelText: 'Email',
                labelStyle: TextStyle(color: _muted),
                enabledBorder: OutlineInputBorder(
                  borderSide: BorderSide(color: _hairline),
                ),
                focusedBorder: OutlineInputBorder(
                  borderSide: BorderSide(color: _brass),
                ),
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _password,
              obscureText: !_reveal,
              autofillHints: const [AutofillHints.newPassword],
              onSubmitted: (_) => _submit(),
              style: const TextStyle(color: _buff),
              decoration: InputDecoration(
                labelText: 'Password',
                labelStyle: const TextStyle(color: _muted),
                helperText: 'At least 8 characters.',
                helperStyle: const TextStyle(color: _muted, fontSize: 11.5),
                suffixIcon: IconButton(
                  tooltip: _reveal ? 'Hide' : 'Show',
                  icon: Icon(
                    _reveal ? Icons.visibility_off : Icons.visibility,
                    size: 18,
                    color: _muted,
                  ),
                  onPressed: () => setState(() => _reveal = !_reveal),
                ),
                enabledBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: _hairline),
                ),
                focusedBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: _brass),
                ),
              ),
            ),
            if (_error case final message?) ...[
              const SizedBox(height: 12),
              Text(
                message,
                style: const TextStyle(color: _loss, fontSize: 13),
              ),
            ],
            const SizedBox(height: 18),
            SizedBox(
              width: double.infinity,
              height: 50,
              child: FilledButton(
                onPressed: _submit,
                style: FilledButton.styleFrom(
                  backgroundColor: _brass,
                  foregroundColor: _ground,
                ),
                child: const Text(
                  'Add email',
                  style: TextStyle(fontWeight: FontWeight.w800),
                ),
              ),
            ),
          ],
        ),
      );
}


/// The way through to every game, online and offline.
class _AllGamesButton extends StatelessWidget {
  const _AllGamesButton({required this.total, required this.onTap});

  final int total;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    if (onTap == null) return const SizedBox.shrink();
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(10),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: _hairline),
        ),
        child: Row(
          children: [
            const Icon(Icons.history, color: _brass, size: 19),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                total == 0 ? 'Your games' : 'All $total games',
                style: const TextStyle(
                  color: _buff,
                  fontSize: 14.5,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            const Icon(Icons.chevron_right, color: _muted, size: 18),
          ],
        ),
      ),
    );
  }
}
