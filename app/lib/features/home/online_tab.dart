import 'dart:async';

import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';
import '../../core/auth/google_identity.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../../core/firebase/push_registration.dart';
import '../../core/firebase/telemetry.dart';
import '../../core/storage/game_sync.dart';
import '../account/sign_in.dart';
import '../play_online/match_client.dart';
import '../play_online/match_protocol.dart';
import '../play_online/online_game_page.dart';
import '../history/history.dart';
import '../history/history_page.dart';
import '../leaderboard/leaderboard.dart';
import '../leaderboard/leaderboard_page.dart';
import '../profile/profile.dart';
import '../profile/profile_page.dart';
import '../rooms/rooms.dart';
import '../tournaments/tournaments.dart';
import '../tournaments/scan_code.dart';
import '../tournaments/share_code.dart';
import '../tournaments/tournament_page.dart';
import '../voice/voice_controller.dart';
import 'home_style.dart';

/// Everything that needs the server: rated pairing, private rooms and arenas.
///
/// The tab keeps a socket open the whole time it is on screen, which is what
/// makes a private room possible at all: the host has to be reachable when the
/// person they invited types the code in.
class OnlineTab extends StatefulWidget {
  const OnlineTab({
    super.key,
    required this.auth,
    required this.apiBaseUrl,
    this.voiceTransport,
    this.config,
    this.googleIdentity,
  });

  final AuthClient auth;
  final String apiBaseUrl;
  final VoiceTransport? voiceTransport;

  /// Which features are on. Null means everything.
  final ConfigClient? config;

  /// Injected in tests so linking does not reach for the real SDK.
  final GoogleIdentitySource? googleIdentity;

  @override
  State<OnlineTab> createState() => _OnlineTabState();
}

class _OnlineTabState extends State<OnlineTab> {
  MatchClient? _client;
  StreamSubscription<ServerEvent>? _events;

  Profile? _profile;
  List<Tournament>? _arenas;

  bool _signingIn = false;
  bool _restoring = true;

  /// Set while a game page is on top, so a match arriving for that game is not
  /// pushed a second time by this screen.
  bool _inGame = false;

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// The time controls the server offers, so a new one needs no release.
  List<String> get _timeControls =>
      widget.config?.config.timeControls ??
      const ['1+0', '3+2', '5+0', '10+0'];

  String get _api => widget.apiBaseUrl;

  @override
  void initState() {
    super.initState();
    widget.auth.addListener(_onSessionChanged);
    _restoreSession();
  }

  @override
  void dispose() {
    widget.auth.removeListener(_onSessionChanged);
    _events?.cancel();
    _client?.close();
    super.dispose();
  }

  /// Drops everything belonging to a session that has ended.
  ///
  /// Nothing listened to the auth client before, so signing out — or deleting
  /// the account — left this screen exactly as it was: the socket still open,
  /// the profile still on screen, the arenas still listed. The session was
  /// genuinely gone and the only part of the app that showed it was the next
  /// request to fail.
  void _onSessionChanged() {
    if (!mounted || widget.auth.isSignedIn) return;
    _events?.cancel();
    _events = null;
    _client?.close();
    setState(() {
      _client = null;
      _profile = null;
      _arenas = null;
      _inGame = false;
    });
  }

  /// Picks up a saved session without showing anything.
  ///
  /// Deliberately silent: swiping to a tab is not consent to be asked your age.
  /// The gate only appears when somebody actually tries to play.
  Future<void> _restoreSession() async {
    final restored = await widget.auth.restore();
    if (!mounted) return;
    setState(() => _restoring = false);
    if (restored) _connect();
  }

  void _connect() {
    final token = widget.auth.accessToken;
    if (token == null || _client != null) return;
    // Build and platform are passed rather than left to default: they are what
    // the server's version gate reads, and the config client is where the rest
    // of the app already gets them from.
    final client = MatchClient(
      baseUrl: _api,
      accessToken: token,
      buildNumber: widget.config?.buildNumber,
      platform: widget.config?.platform.name,
    );
    _events = client.events.listen(_onEvent);
    client.open();
    setState(() => _client = client);
    unawaited(_refresh());
    // Offline games are pushed up whenever there is an account to attach them
    // to. Failure is silent: a game that does not upload today uploads
    // tomorrow, and the local copy is the one that matters.
    if (_flag(Feature.gameSync)) {
      unawaited(GameSync(baseUrl: _api, accessToken: token).push());
    }
  }

  Future<void> _refresh() async {
    final token = widget.auth.accessToken;
    if (token == null) return;
    final profile =
        await ProfileClient(baseUrl: _api, accessToken: token).me();
    // Not asked for at all when arenas are off: the endpoint would refuse, and
    // a request made only to be refused is a request worth not making.
    final arenas = _flag(Feature.tournaments)
        ? await TournamentsClient(baseUrl: _api, accessToken: token).list()
        : const <Tournament>[];
    if (!mounted) return;
    setState(() {
      _profile = profile;
      _arenas = arenas;
    });
  }

  /// A match can arrive without this screen asking for one: a private room
  /// being claimed, or an arena pairing you with somebody.
  void _onEvent(ServerEvent event) {
    if (event is! MatchFound || _inGame || !mounted) return;
    // Set before anything can await, so two matches arriving together cannot
    // both get past the guard and push two game screens.
    setState(() => _inGame = true);
    // Anything waiting on a room code has served its purpose.
    Navigator.of(context).popUntil((route) => route.isFirst);
    unawaited(_enterGame(event));
  }

  /// Opens a game that already exists.
  ///
  /// Separate from the queue path and deliberately free of any await before
  /// the push. Getting this message means there is a live socket and a signed
  /// in account by definition, so checking again would only add a gap for
  /// somebody else's `Navigator.pop` to land in — which is exactly the bug
  /// that stopped a guest ever reaching a private room.
  Future<void> _enterGame(MatchFound match) async {
    final client = _client;
    final token = widget.auth.accessToken;
    if (client == null || token == null) {
      if (mounted) setState(() => _inGame = false);
      return;
    }
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => OnlineGamePage(
          client: client,
          timeControl: match.timeControl,
          apiBaseUrl: _api,
          accessToken: token,
          voiceTransport: widget.voiceTransport,
          initialMatch: match,
          config: widget.config,
        ),
      ),
    );
    if (!mounted) return;
    setState(() => _inGame = false);
    unawaited(_refresh());
  }

  Future<void> _ensureConnected() async {
    if (widget.auth.isSignedIn && _client != null) return;
    setState(() => _signingIn = true);
    final outcome = await ensureSignedIn(context, widget.auth);
    if (!mounted) return;
    setState(() => _signingIn = false);
    if (outcome == SignInOutcome.signedIn) _connect();
  }

  /// Queues for a rated game, signing in first if necessary.
  Future<void> _openGame(String timeControl) async {
    await _ensureConnected();
    final client = _client;
    final token = widget.auth.accessToken;
    if (!mounted || client == null || token == null) return;

    setState(() => _inGame = true);
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => OnlineGamePage(
          client: client,
          timeControl: timeControl,
          apiBaseUrl: _api,
          accessToken: token,
          voiceTransport: widget.voiceTransport,
          config: widget.config,
        ),
      ),
    );
    if (!mounted) return;
    setState(() => _inGame = false);
    // The game just played is part of the record shown above.
    unawaited(_refresh());
  }

  Future<void> _openProfile() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => ProfilePage(
          client: ProfileClient(baseUrl: _api, accessToken: token),
          onOpenHistory: () => _openHistory(token),
          config: widget.config,
          onLinkGoogle: _linkGoogle,
        ),
      ),
    );
    if (mounted) unawaited(_refresh());
  }

  /// Runs the Google flow and attaches the identity to this account.
  ///
  /// Lives here rather than in the profile screen because this is where the
  /// `AuthClient` is: the profile used to post an empty token through its own
  /// client, which could only ever be refused.
  ///
  /// Three outcomes, not two. It used to return a nullable message where null
  /// meant success — so backing out of the account chooser reported "Connected.
  /// Your games will follow you now", the profile reloaded, and the Continue
  /// with Google button was still sitting there because nothing had been
  /// linked. Cancelling and succeeding are not the same event and cannot share
  /// a return value.
  ///
  /// A Google-side failure gets [GoogleProblem], which knows the difference
  /// between an unregistered signing certificate and a missing Play Services —
  /// a diagnosis this used to throw away and replace with "try again in a
  /// moment", which is advice that cannot possibly work for either.
  Future<GoogleLinkOutcome> _linkGoogle() async {
    final attempt = await (widget.googleIdentity ??
            PluginGoogleIdentitySource())
        .signIn();

    final idToken = attempt.idToken;
    if (idToken == null) {
      final trouble = attempt.trouble ?? GoogleTrouble.failed;
      if (trouble == GoogleTrouble.cancelled) {
        return (linked: false, message: null);
      }
      if (mounted) await GoogleProblem.show(context, trouble);
      return (linked: false, message: null);
    }

    if (await widget.auth.linkGoogle(idToken)) {
      return (linked: true, message: null);
    }
    return (
      linked: false,
      message:
          widget.auth.lastError ?? 'That Google account could not be linked.',
    );
  }

  Future<void> _openLeaderboard() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => LeaderboardPage(
          client: LeaderboardClient(baseUrl: _api, accessToken: token),
          profiles: ProfileClient(baseUrl: _api, accessToken: token),
          speed: _profile?.headline.speed ?? 'blitz',
        ),
      ),
    );
  }

  /// Every game this player has, online and offline.
  void _openHistory(String token) {
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => HistoryPage(
          client: HistoryClient(baseUrl: _api, accessToken: token),
          config: widget.config,
        ),
      ),
    );
  }

  Future<void> _hostRoom() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;
    await showModalBottomSheet<void>(
      context: context,
      backgroundColor: raised,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => HostRoomSheet(
        client: RoomsClient(baseUrl: _api, accessToken: token),
      ),
    );
  }

  Future<void> _joinRoom() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;
    await showModalBottomSheet<void>(
      context: context,
      backgroundColor: raised,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => JoinRoomSheet(
        client: RoomsClient(baseUrl: _api, accessToken: token),
      ),
    );
  }

  Future<void> _openArena(Tournament arena) async {
    final token = widget.auth.accessToken;
    if (token == null) return;
    // Asked for here rather than at first launch: somebody opening an arena
    // that has not started is the one moment where being told later is
    // obviously useful, and a notification prompt before anything has happened
    // is how you get it refused for good.
    if (!arena.isRunning && _flag(Feature.push)) {
      unawaited(
        PushRegistration(baseUrl: _api, accessToken: token).enable(),
      );
    }
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => TournamentPage(
          client: TournamentsClient(baseUrl: _api, accessToken: token),
          tournamentId: arena.id,
          initial: arena,
        ),
      ),
    );
    if (mounted) unawaited(_refresh());
  }

  /// Joins an arena somebody shared, by code or by camera.
  ///
  /// The list is for arenas open to anybody; a code is how you get into the
  /// one your friends are in, which is most of them.
  Future<void> _joinArenaByCode() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;

    final code = await showModalBottomSheet<String>(
      context: context,
      backgroundColor: raised,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => const _ArenaCodeSheet(),
    );
    if (code == null || !mounted) return;

    final client = TournamentsClient(baseUrl: _api, accessToken: token);
    final arena = await client.joinByCode(code);
    if (!mounted) return;
    if (arena == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('That code does not match an arena that is still open.'),
        ),
      );
      return;
    }
    unawaited(Telemetry.log(Telemetry.arenaJoined, {'by': 'code'}));
    unawaited(_refresh());
    await _openArena(arena);
  }

  Future<void> _createArena() async {
    await _ensureConnected();
    final token = widget.auth.accessToken;
    if (!mounted || token == null) return;
    final made = await showModalBottomSheet<Tournament>(
      context: context,
      backgroundColor: raised,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => CreateArenaSheet(
        client: TournamentsClient(baseUrl: _api, accessToken: token),
      ),
    );
    if (!mounted || made == null) return;
    unawaited(Telemetry.log(Telemetry.arenaJoined, {'created': 'true'}));
    unawaited(_refresh());
    await _openArena(made);
  }

  @override
  Widget build(BuildContext context) {
    if (_restoring) {
      return const Center(child: CircularProgressIndicator(color: brass));
    }

    return RefreshIndicator(
      color: brass,
      backgroundColor: raised,
      onRefresh: _refresh,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(20, 4, 20, 32),
        children: [
          _PlayerCard(
            profile: _profile,
            signedIn: widget.auth.isSignedIn,
            onTap: _openProfile,
          ),
          if (_flag(Feature.leaderboard)) ...[
            const SizedBox(height: 12),
            _BigAction(
              icon: Icons.leaderboard_outlined,
              label: 'Leaderboard',
              onTap: _openLeaderboard,
              wide: true,
            ),
          ],
          if (_flag(Feature.online)) ...[
            const SizedBox(height: 26),
            const Eyebrow('Quick pair'),
            const SizedBox(height: 6),
            const Text(
              'Rated. You are matched with somebody near your rating.',
              style: TextStyle(color: muted, fontSize: 12.5, height: 1.35),
            ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final control in _timeControls)
                  ChipButton(
                    label: control,
                    onTap: _signingIn ? null : () => _openGame(control),
                  ),
              ],
            ),
            if (_signingIn)
              const Padding(
                padding: EdgeInsets.only(top: 12),
                child: LinearProgressIndicator(
                  color: brass,
                  backgroundColor: hairline,
                ),
              ),
          ],
          if (_flag(Feature.rooms)) ...[
            const SizedBox(height: 26),
            const Eyebrow('Play a friend'),
            const SizedBox(height: 6),
            const Text(
              'Share a five-character code. Unrated, so nobody is farming '
              'anybody.',
              style: TextStyle(color: muted, fontSize: 12.5, height: 1.35),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                Expanded(
                  child: _BigAction(
                    icon: Icons.add_circle_outline,
                    label: 'Create a room',
                    onTap: _hostRoom,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _BigAction(
                    icon: Icons.login,
                    label: 'Join with a code',
                    onTap: _joinRoom,
                  ),
                ),
              ],
            ),
          ],
          if (_flag(Feature.tournaments)) ...[
            const SizedBox(height: 26),
            Row(
              children: [
                const Expanded(child: Eyebrow('Arenas')),
                TextButton(
                  onPressed: _joinArenaByCode,
                  style: TextButton.styleFrom(foregroundColor: buff),
                  child: const Text('Have a code?'),
                ),
                TextButton(
                  onPressed: _createArena,
                  style: TextButton.styleFrom(foregroundColor: brass),
                  child: const Text('New arena'),
                ),
              ],
            ),
            const SizedBox(height: 2),
            _ArenaList(
              arenas: _arenas,
              onOpen: _openArena,
              signedIn: widget.auth.isSignedIn,
            ),
          ],
        ],
      ),
    );
  }
}

class _PlayerCard extends StatelessWidget {
  const _PlayerCard({
    required this.profile,
    required this.signedIn,
    required this.onTap,
  });

  final Profile? profile;
  final bool signedIn;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = profile;
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(12),
      child: Container(
        padding: const EdgeInsets.fromLTRB(16, 14, 12, 14),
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
                  Text(
                    p?.displayName ?? (signedIn ? 'Your profile' : 'Not signed in'),
                    style: const TextStyle(
                      color: buff,
                      fontSize: 17,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const SizedBox(height: 3),
                  Text(
                    p == null
                        ? 'Sign in to play rated games and keep a record.'
                        : '${p.wins}W · ${p.draws}D · ${p.losses}L',
                    style: const TextStyle(
                      color: muted,
                      fontSize: 12.5,
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
            ),
            if (p != null) ...[
              Column(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Text(
                    p.headline.label,
                    style: const TextStyle(
                      color: brass,
                      fontSize: 22,
                      fontWeight: FontWeight.w800,
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                  Text(
                    p.headline.speed,
                    style: const TextStyle(
                      color: muted,
                      fontSize: 10.5,
                      letterSpacing: 0.8,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                ],
              ),
            ],
            const Icon(Icons.chevron_right, color: muted),
          ],
        ),
      ),
    );
  }
}

class _BigAction extends StatelessWidget {
  const _BigAction({
    required this.icon,
    required this.label,
    required this.onTap,
    this.wide = false,
  });

  final IconData icon;
  final String label;
  final VoidCallback onTap;

  /// A full-width row rather than a stacked tile, for an action that stands on
  /// its own instead of sitting beside a sibling.
  final bool wide;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(10),
        child: Container(
          padding: EdgeInsets.symmetric(
            vertical: wide ? 14 : 16,
            horizontal: wide ? 16 : 12,
          ),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: hairline),
            color: const Color(0xFF1C3327),
          ),
          child: wide
              ? Row(
                  children: [
                    Icon(icon, color: brass, size: 20),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Text(
                        label,
                        style: const TextStyle(
                          color: buff,
                          fontSize: 14.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                    const Icon(Icons.chevron_right, color: muted, size: 18),
                  ],
                )
              : Column(
                  children: [
                    Icon(icon, color: brass, size: 22),
                    const SizedBox(height: 8),
                    Text(
                      label,
                      textAlign: TextAlign.center,
                      style: const TextStyle(
                        color: buff,
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ],
                ),
        ),
      );
}

class _ArenaList extends StatelessWidget {
  const _ArenaList({
    required this.arenas,
    required this.onOpen,
    required this.signedIn,
  });

  final List<Tournament>? arenas;
  final void Function(Tournament) onOpen;
  final bool signedIn;

  @override
  Widget build(BuildContext context) {
    final list = arenas;
    if (list == null) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 14),
        child: Text(
          signedIn
              ? 'Could not load arenas. Pull down to try again.'
              : 'Sign in to see what is running.',
          style: const TextStyle(color: muted, fontSize: 13, height: 1.4),
        ),
      );
    }
    if (list.isEmpty) {
      return const Padding(
        padding: EdgeInsets.symmetric(vertical: 14),
        child: Text(
          'Nothing on right now. Start one and invite people — an arena '
          'pairs everybody continuously, so it works with any number of '
          'players.',
          style: TextStyle(color: muted, fontSize: 13, height: 1.4),
        ),
      );
    }
    final now = DateTime.now();
    return Column(
      children: [
        for (final arena in list)
          _ArenaRow(arena: arena, now: now, onTap: () => onOpen(arena)),
      ],
    );
  }
}

class _ArenaRow extends StatelessWidget {
  const _ArenaRow({
    required this.arena,
    required this.now,
    required this.onTap,
  });

  final Tournament arena;
  final DateTime now;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 12, horizontal: 4),
          child: Row(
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
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      arena.name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(
                        color: buff,
                        fontSize: 14.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      '${arena.timeControl}  ·  ${arena.timing(now)}  ·  '
                      '${arena.players} '
                      '${arena.players == 1 ? 'player' : 'players'}',
                      style: const TextStyle(color: muted, fontSize: 11.5),
                    ),
                    // Where this player stands, on the row. Somebody scanning
                    // the list wants their own arenas and their own score, not
                    // a directory of everyone else's.
                    if (arena.yourStanding case final standing?) ...[
                      const SizedBox(height: 3),
                      Text(
                        standing,
                        style: const TextStyle(
                          color: brass,
                          fontSize: 11.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
              const Icon(Icons.chevron_right, color: muted, size: 18),
            ],
          ),
        ),
      );
}

/// Opens a room and shows the code until somebody uses it.
class HostRoomSheet extends StatefulWidget {
  const HostRoomSheet({super.key, required this.client});
  final RoomsClient client;

  @override
  State<HostRoomSheet> createState() => _HostRoomSheetState();
}

class _HostRoomSheetState extends State<HostRoomSheet> {
  String _timeControl = '5+0';
  Room? _room;
  String? _error;
  bool _working = false;

  Future<void> _create() async {
    setState(() {
      _working = true;
      _error = null;
    });
    final result =
        await widget.client.create(timeControl: _timeControl, rated: false);
    if (!mounted) return;
    setState(() {
      _working = false;
      switch (result) {
        case RoomReady(:final room):
          _room = room;
        case RoomRefused(:final message):
          _error = message;
      }
    });
  }

  @override
  void dispose() {
    // A room left open would still be claimable after this sheet is gone, and
    // the host would be pulled into a game they had forgotten about.
    final room = _room;
    if (room != null) unawaited(widget.client.cancel(room.id));
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final room = _room;
    return Padding(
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
            'Create a room',
            style: TextStyle(
              color: buff,
              fontSize: 20,
              fontWeight: FontWeight.w800,
            ),
          ),
          const SizedBox(height: 18),
          if (room == null) ...[
            const Eyebrow('Time control'),
            const SizedBox(height: 10),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final control in const ['3+2', '5+0', '10+0', '15+10'])
                  _Selectable(
                    label: control,
                    selected: _timeControl == control,
                    onTap: () => setState(() => _timeControl = control),
                  ),
              ],
            ),
            const SizedBox(height: 22),
            PrimaryButton(
              label: _working ? 'Creating…' : 'Create room',
              onPressed: _working ? null : _create,
            ),
          ] else ...[
            const Text(
              'Give them this code, or let them scan it. The game starts the '
              'moment they are in.',
              style: TextStyle(color: muted, fontSize: 13.5, height: 1.4),
            ),
            const SizedBox(height: 18),
            Center(
              child: ShareCode(
                code: room.code,
                payload: JoinLinks.room(room.code),
              ),
            ),
            const SizedBox(height: 20),
            const Row(
              children: [
                SizedBox(
                  width: 14,
                  height: 14,
                  child: CircularProgressIndicator(strokeWidth: 2, color: brass),
                ),
                SizedBox(width: 10),
                Text(
                  'Waiting for them to join…',
                  style: TextStyle(color: muted, fontSize: 13),
                ),
              ],
            ),
            const SizedBox(height: 8),
            const Text(
              'The code lasts half an hour. Keep this screen open.',
              style: TextStyle(color: muted, fontSize: 11.5),
            ),
          ],
          if (_error case final message?) ...[
            const SizedBox(height: 14),
            Text(
              message,
              style: const TextStyle(color: Color(0xFFC0563F), fontSize: 13),
            ),
          ],
        ],
      ),
    );
  }
}

/// Enters somebody else's code.
class JoinRoomSheet extends StatefulWidget {
  const JoinRoomSheet({super.key, required this.client});
  final RoomsClient client;

  @override
  State<JoinRoomSheet> createState() => _JoinRoomSheetState();
}

class _JoinRoomSheetState extends State<JoinRoomSheet> {
  final _controller = TextEditingController();
  String? _error;
  bool _working = false;

  /// The room was claimed and the game is on its way over the socket. The
  /// screen behind this sheet closes it; this only stops the sheet looking
  /// like nothing happened in the moment before that.
  bool _joined = false;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  /// Opens the camera, and joins with whatever it finds.
  Future<void> _scan() async {
    final scanned = await ScanCodePage.show(context, title: 'Scan a room code');
    if (scanned == null || !mounted) return;
    _controller.text = scanned;
    await _join();
  }

  Future<void> _join() async {
    // Accepts a link as readily as a code: people paste whichever they were
    // sent, and refusing the link would be pedantry.
    final code = JoinLinks.codeFrom(_controller.text) ?? _controller.text.trim();
    if (code.length < 4) {
      setState(() => _error = 'A room code is five characters.');
      return;
    }
    setState(() {
      _working = true;
      _error = null;
    });
    final result = await widget.client.join(code);
    if (!mounted) return;
    switch (result) {
      case RoomReady():
        // Deliberately does NOT pop. The game arrives on the socket, usually
        // BEFORE this response does, and the screen behind this sheet closes
        // it and opens the game. Popping here as well popped the game instead
        // — which is why a guest could never get into a private room while the
        // host always could: the host's sheet never had a pop to race with.
        setState(() => _joined = true);
      case RoomRefused(:final message):
        setState(() {
          _working = false;
          _error = message;
        });
    }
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
              'Join with a code',
              style: TextStyle(
                color: buff,
                fontSize: 20,
                fontWeight: FontWeight.w800,
              ),
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _controller,
              autofocus: true,
              textCapitalization: TextCapitalization.characters,
              maxLength: 5,
              textAlign: TextAlign.center,
              onSubmitted: (_) => _join(),
              style: const TextStyle(
                color: brass,
                fontSize: 32,
                fontWeight: FontWeight.w800,
                letterSpacing: 8,
              ),
              decoration: InputDecoration(
                counterText: '',
                hintText: 'CODE',
                hintStyle: TextStyle(
                  color: muted.withValues(alpha: 0.4),
                  letterSpacing: 8,
                ),
                enabledBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: hairline),
                ),
                focusedBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: brass),
                ),
              ),
            ),
            const SizedBox(height: 12),
            Center(
              child: TextButton.icon(
                onPressed: _working || _joined ? null : _scan,
                style: TextButton.styleFrom(foregroundColor: brass),
                icon: const Icon(Icons.qr_code_scanner, size: 18),
                label: const Text('Scan their code instead'),
              ),
            ),
            const SizedBox(height: 12),
            PrimaryButton(
              label: _joined
                  ? 'Starting…'
                  : (_working ? 'Joining…' : 'Join'),
              onPressed: _working || _joined ? null : _join,
            ),
            if (_error case final message?) ...[
              const SizedBox(height: 14),
              Text(
                message,
                style: const TextStyle(color: Color(0xFFC0563F), fontSize: 13),
              ),
            ],
          ],
        ),
      );
}

/// Schedules an arena.
class CreateArenaSheet extends StatefulWidget {
  const CreateArenaSheet({super.key, required this.client});
  final TournamentsClient client;

  @override
  State<CreateArenaSheet> createState() => _CreateArenaSheetState();
}

class _CreateArenaSheetState extends State<CreateArenaSheet> {
  final _name = TextEditingController(text: 'Evening Arena');
  String _timeControl = '3+2';
  int _startsIn = 0;
  int _duration = 60;
  bool _working = false;
  String? _error;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _create() async {
    setState(() {
      _working = true;
      _error = null;
    });
    final made = await widget.client.create(
      name: _name.text.trim(),
      timeControl: _timeControl,
      startsInMinutes: _startsIn,
      durationMinutes: _duration,
    );
    if (!mounted) return;
    if (made == null) {
      setState(() {
        _working = false;
        _error = 'Could not create that arena. Check the name and try again.';
      });
      return;
    }
    Navigator.of(context).pop(made);
  }

  @override
  Widget build(BuildContext context) => Padding(
        padding: EdgeInsets.fromLTRB(
          24,
          4,
          24,
          24 + MediaQuery.of(context).viewInsets.bottom,
        ),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'New arena',
                style: TextStyle(
                  color: buff,
                  fontSize: 20,
                  fontWeight: FontWeight.w800,
                ),
              ),
              const SizedBox(height: 6),
              const Text(
                'Players are paired continuously for as long as it runs, so '
                'any number can take part and latecomers still get games.',
                style: TextStyle(color: muted, fontSize: 12.5, height: 1.35),
              ),
              const SizedBox(height: 18),
              TextField(
                controller: _name,
                maxLength: 60,
                style: const TextStyle(color: buff),
                decoration: const InputDecoration(
                  counterText: '',
                  labelText: 'Name',
                  labelStyle: TextStyle(color: muted),
                  enabledBorder: OutlineInputBorder(
                    borderSide: BorderSide(color: hairline),
                  ),
                  focusedBorder: OutlineInputBorder(
                    borderSide: BorderSide(color: brass),
                  ),
                ),
              ),
              const SizedBox(height: 18),
              const Eyebrow('Time control'),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  for (final control in const ['1+0', '3+2', '5+0', '10+0'])
                    _Selectable(
                      label: control,
                      selected: _timeControl == control,
                      onTap: () => setState(() => _timeControl = control),
                    ),
                ],
              ),
              const SizedBox(height: 18),
              const Eyebrow('Starts'),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  for (final option in const [
                    (0, 'Now'),
                    (15, 'In 15m'),
                    (60, 'In 1h'),
                    (24 * 60, 'Tomorrow'),
                  ])
                    _Selectable(
                      label: option.$2,
                      selected: _startsIn == option.$1,
                      onTap: () => setState(() => _startsIn = option.$1),
                    ),
                ],
              ),
              const SizedBox(height: 18),
              const Eyebrow('Runs for'),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  for (final option in const [
                    (30, '30m'),
                    (60, '1h'),
                    (120, '2h'),
                  ])
                    _Selectable(
                      label: option.$2,
                      selected: _duration == option.$1,
                      onTap: () => setState(() => _duration = option.$1),
                    ),
                ],
              ),
              const SizedBox(height: 24),
              PrimaryButton(
                label: _working ? 'Creating…' : 'Create arena',
                onPressed: _working ? null : _create,
              ),
              if (_error case final message?) ...[
                const SizedBox(height: 14),
                Text(
                  message,
                  style: const TextStyle(color: Color(0xFFC0563F), fontSize: 13),
                ),
              ],
            ],
          ),
        ),
      );
}

class _Selectable extends StatelessWidget {
  const _Selectable({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: selected ? brass : hairline),
            color: selected ? const Color(0xFF23392E) : Colors.transparent,
          ),
          child: Text(
            label,
            style: TextStyle(
              color: selected ? buff : muted,
              fontSize: 14,
              fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ),
      );
}


/// Asks for an arena code, or opens the camera.
class _ArenaCodeSheet extends StatefulWidget {
  const _ArenaCodeSheet();

  @override
  State<_ArenaCodeSheet> createState() => _ArenaCodeSheetState();
}

class _ArenaCodeSheetState extends State<_ArenaCodeSheet> {
  final _controller = TextEditingController();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _submit() {
    final code = JoinLinks.codeFrom(_controller.text);
    if (code == null) return;
    Navigator.of(context).pop(code);
  }

  Future<void> _scan() async {
    final scanned = await ScanCodePage.show(context, title: 'Scan an arena code');
    if (scanned == null || !mounted) return;
    Navigator.of(context).pop(scanned);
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
              'Join an arena',
              style: TextStyle(
                color: buff,
                fontSize: 20,
                fontWeight: FontWeight.w800,
              ),
            ),
            const SizedBox(height: 6),
            const Text(
              'The five characters from whoever set it up.',
              style: TextStyle(color: muted, fontSize: 13),
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _controller,
              autofocus: true,
              textCapitalization: TextCapitalization.characters,
              textAlign: TextAlign.center,
              onSubmitted: (_) => _submit(),
              style: const TextStyle(
                color: brass,
                fontSize: 30,
                fontWeight: FontWeight.w800,
                letterSpacing: 8,
              ),
              decoration: InputDecoration(
                hintText: 'CODE',
                hintStyle: TextStyle(
                  color: muted.withValues(alpha: 0.4),
                  letterSpacing: 8,
                ),
                enabledBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: hairline),
                ),
                focusedBorder: const OutlineInputBorder(
                  borderSide: BorderSide(color: brass),
                ),
              ),
            ),
            const SizedBox(height: 12),
            Center(
              child: TextButton.icon(
                onPressed: _scan,
                style: TextButton.styleFrom(foregroundColor: brass),
                icon: const Icon(Icons.qr_code_scanner, size: 18),
                label: const Text('Scan their code instead'),
              ),
            ),
            const SizedBox(height: 12),
            PrimaryButton(label: 'Join', onPressed: _submit),
          ],
        ),
      );
}
