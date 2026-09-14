import 'dart:async';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/go_home.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../../core/haptics.dart';
import '../../core/settings.dart';
import '../../core/sound.dart';
import '../../core/chess/moves.dart';
import '../../core/firebase/telemetry.dart';
import '../analysis/analysis_page.dart';
import '../feedback/report_sheet.dart';
import '../result/result_card.dart';
import '../result/result_sheet.dart';
import '../board/chess_board.dart';
import '../board/game_stage.dart';
import '../engine/isolate_engine.dart';
import '../eval/eval_bar.dart';
import '../eval/eval_controller.dart';
import '../voice/moderation_client.dart';
import '../voice/voice_bar.dart';
import '../voice/voice_controller.dart';
import 'match_client.dart';
import 'match_protocol.dart';

/// Playing a stranger.
///
/// The board here is a *view*. Moves are rendered optimistically so the game
/// feels instant, then reconciled against the server's echo — and rolled back
/// if the server disagrees. The server is the only thing that knows what
/// happened.
class OnlineGamePage extends StatefulWidget {
  const OnlineGamePage({
    super.key,
    required this.client,
    required this.timeControl,
    required this.apiBaseUrl,
    required this.accessToken,
    this.voiceTransport,
    this.initialMatch,
    this.config,
  });

  final MatchClient client;
  final String timeControl;
  final String apiBaseUrl;
  final String accessToken;

  /// Null until a LiveKit project exists. The voice bar then says so plainly
  /// rather than offering a button that does nothing.
  final VoiceTransport? voiceTransport;

  /// Set when the game already exists: a private room, or an arena pairing.
  /// The page starts from that match instead of joining the queue, because
  /// queueing would put the player back in the pool for a second game.
  final MatchFound? initialMatch;

  /// Which features are on. Null means everything, which is what a test and a
  /// config outage both look like.
  final ConfigClient? config;

  @override
  State<OnlineGamePage> createState() => _OnlineGamePageState();
}

class _OnlineGamePageState extends State<OnlineGamePage> {
  StreamSubscription<ServerEvent>? _events;
  Timer? _tick;

  /// Held so it can be cancelled; a timer outliving the page is a leak.
  Timer? _celebration;

  String? _gameId;
  Side _colour = Side.white;
  Position _position = Chess.initial;
  final List<String> _sanHistory = [];

  /// The position before each ply, and the move played from it, so a move in
  /// the rail can be looked at without replaying the game on every tap.
  final List<Position> _positions = [];
  final List<NormalMove> _movesPlayed = [];
  NormalMove? _lastMove;

  /// The move we have drawn but the server has not confirmed. Kept so a
  /// rejection can put the board back exactly as it was.
  ({Position before, NormalMove move, int seq})? _pending;

  int _whiteMs = 0;
  int _blackMs = 0;
  DateTime _clocksAsOf = DateTime.now();

  String? _finished;
  String? _notice;

  /// Arrives a moment after the result, and not at all for an unrated game.
  RatingUpdate? _ratingChange;

  /// Null while following the game; otherwise the ply being looked back at.
  /// Looking back never pauses anything: the clock is the server's and the
  /// opponent did not agree to wait.
  int? _previewPly;

  VoiceController? _voice;
  String? _opponentId;

  /// Both players, as the header shows them. Set from the match and again from
  /// a resume, so a client that comes back after being killed still knows who
  /// is sitting opposite it.
  PlayerProfile _you = PlayerProfile.unknown;
  PlayerProfile _opponent = PlayerProfile.unknown;
  late final _moderation = ModerationClient(
    baseUrl: widget.apiBaseUrl,
    accessToken: widget.accessToken,
  );

  /// Deliberately its own engine, never the one playing the game: Stockfish is
  /// one per process (ADR 0007), and sharing it would make a move wait on the
  /// bar. Off entirely unless both the player and the server say so.
  EvalController? _eval;

  /// Whether the bar is drawn at all.
  ///
  /// The server flag is the half that matters. Shipping this in an app update
  /// alone would give it to players as they updated, and for a while one side
  /// of a game would have it and the other would not — which is the only
  /// arrangement in which it is unfair. The flag turns it on for everyone at
  /// once.
  bool get _showEval =>
      Settings.instance.evalBar && _flag(Feature.evalBar);

  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// The position the bar was last asked about, so it is asked once per
  /// position rather than once per frame.
  String? _evaluatedFen;

  /// Points the bar at whatever the board is showing.
  ///
  /// Driven from build rather than from each of the places the position
  /// changes — a move arriving, a move sent, the timeline being scrubbed — so
  /// that a path added later cannot forget to call it. The work is deferred to
  /// after the frame because a decided position answers immediately, and
  /// notifying a listener during build is an error.
  void _syncEval() {
    final controller = _eval;
    if (controller == null) return;
    final position = _shownPosition;
    if (position.fen == _evaluatedFen) return;
    _evaluatedFen = position.fen;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) controller.evaluate(position);
    });
  }

  @override
  void initState() {
    super.initState();
    if (_showEval) {
      _eval = EvalController(engine: IsolateEngine());
    }
    _events = widget.client.events.listen(_onEvent);
    widget.client.addListener(_onConnectionChanged);
    widget.client.open();
    final match = widget.initialMatch;
    if (match == null) {
      widget.client.joinQueue(widget.timeControl);
    } else {
      _startMatch(match);
    }
    _tick = Timer.periodic(const Duration(milliseconds: 200), (_) {
      if (mounted && _gameId != null && _finished == null) setState(() {});
    });
  }

  /// Sets the board up for a game that is already running.
  ///
  /// Shared by the queue path and the room/arena path so a private game gets
  /// the same voice controller, clocks and reset as a matchmade one.
  void _startMatch(MatchFound match) {
    _voice?.dispose();
    final voice = VoiceController(
      baseUrl: widget.apiBaseUrl,
      accessToken: widget.accessToken,
      gameId: match.gameId,
      transport: widget.voiceTransport,
    );
    _voice = voice;
    // Connected straight away, microphone closed. Being in the room already is
    // what makes hearing your opponent's first "hello" possible; a button you
    // have to press first means the two of you are each waiting for the other
    // to have pressed it. The microphone stays shut until somebody opens it,
    // and the server still decides whether it may open at all.
    unawaited(voice.join());
    _opponentId = match.opponent;
    unawaited(Telemetry.startedGame(
      kind: 'online',
      timeControl: match.timeControl,
      hasClock: true,
    ));
    setState(() {
      _gameId = match.gameId;
      _colour = match.yourColour;
      _position = Chess.initial;
      _sanHistory.clear();
      _lastMove = null;
      _pending = null;
      _finished = null;
      _notice = null;
      _ratingChange = null;
      _you = match.you;
      _opponent = match.opponentProfile;
      _setClocks(match.whiteMs, match.blackMs);
    });
  }

  /// What the board shows: the live position, or the one being looked back at.
  Position get _shownPosition {
    final ply = _previewPly;
    if (ply == null || ply >= _positions.length) return _position;
    return ply + 1 < _positions.length ? _positions[ply + 1] : _position;
  }

  NormalMove? get _shownLastMove {
    final ply = _previewPly;
    if (ply == null) return _lastMove;
    return ply < _movesPlayed.length ? _movesPlayed[ply] : _lastMove;
  }

  /// Shows the result a beat after the game ends.
  ///
  /// Waits a moment longer than the offline one: the rating change arrives
  /// separately, just after the result, and a card that appears without it and
  /// then has to be re-read is worse than one that arrives whole.
  void _celebrate(GameOver event) {
    _celebration?.cancel();
    _celebration = Timer(const Duration(milliseconds: 1100), () {
      if (!mounted) return;
      final outcome = event.outcomeFor(_colour);
      final change = _ratingChange;
      ResultSheet.show(
        context,
        GameResult(
          verdict: switch (outcome) {
            'win' => Verdict.won,
            'loss' => Verdict.lost,
            _ => Verdict.drawn,
          },
          headline: switch (outcome) {
            'win' => 'You won',
            'loss' => 'You lost',
            _ => 'Draw',
          },
          detail: event.describe(_colour),
          opponent: _opponent.name,
          finalPosition: _position,
          orientation: _colour,
          moveCount: (_sanHistory.length + 1) ~/ 2,
          ratingLine: change == null
              ? null
              : '${change.speed} ${change.label}',
        ),
        onReview:
            _sanHistory.isEmpty || !_flag(Feature.analysis) ? null : _review,
        onHome: () => goHome(context),
      );
    });
  }

  /// Opens the finished game in the review screen.
  void _review() {
    final replayed = replayUci([for (final m in _movesPlayed) m.uci]);
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => AnalysisPage(
          positions: replayed.positions,
          moves: replayed.moves,
          sans: replayed.sans,
          orientation: _colour,
          gameId: _gameId,
        ),
      ),
    );
  }

  Future<void> _block() async {
    final id = _opponentId;
    if (id == null) return;
    await _moderation.block(id);
    if (!mounted) return;
    setState(
      () =>
          _notice = 'Blocked. You will not be matched with this player again.',
    );
  }

  Future<void> _report() async {
    final id = _opponentId;
    if (id == null) return;
    final reason = await showModalBottomSheet<ReportReason>(
      context: context,
      showDragHandle: true,
      builder: (context) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const ListTile(
              title: Text('What happened?'),
              subtitle: Text('Reporting also blocks this player.'),
            ),
            for (final reason in ReportReason.values)
              ListTile(
                title: Text(reason.label),
                onTap: () => Navigator.of(context).pop(reason),
              ),
            const SizedBox(height: 8),
          ],
        ),
      ),
    );
    if (reason == null || !mounted) return;
    await _moderation.report(id, reason, gameId: _gameId);
    if (!mounted) return;
    setState(
      () =>
          _notice = 'Thanks — reported and blocked. We look at repeat reports.',
    );
  }

  @override
  void dispose() {
    _eval?.dispose();
    _voice?.dispose();
    _tick?.cancel();
    _celebration?.cancel();
    _recovered?.cancel();
    _events?.cancel();
    widget.client.removeListener(_onConnectionChanged);
    // Deliberately NOT closing the client: the screen that opened this one owns
    // the socket and is still using it. Closing it here killed the connection
    // the moment anybody backed out of a game, after which no room or arena
    // pairing could reach them again.
    super.dispose();
  }

  /// Leaving a game in progress is a resignation, and says so first.
  ///
  /// Without this the server keeps you in the game for the full abandonment
  /// grace, so the next thing you try -- creating a room, joining a friend's --
  /// is refused because you are still, as far as it knows, playing.
  Future<bool> _confirmLeave() async {
    if (_gameId == null || _finished != null) return true;
    final leave = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Leave this game?'),
        content: const Text(
          'It counts as a resignation, and your opponent is told straight '
          'away rather than waiting to see whether you come back.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Keep playing'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Leave'),
          ),
        ],
      ),
    );
    if (leave ?? false) {
      widget.client.resign(_gameId!);
      return true;
    }
    return false;
  }

  /// True while the socket is down and the client is still retrying.
  bool _reconnecting = false;

  /// Cleared a few seconds after the connection returns.
  Timer? _recovered;

  /// Keeps the banner honest about what is happening to the connection.
  ///
  /// A drop used to put "Connection lost." on screen and then say nothing
  /// further — not that it was retrying, and not when it came back. During a
  /// rated game with both clocks running, silence is the worst of the three
  /// things it could have said.
  void _onConnectionChanged() {
    if (!mounted) return;
    final client = widget.client;
    final wasDown = _reconnecting;

    setState(() {
      _reconnecting = client.isReconnecting;
      if (client.isConnected) {
        // Only worth saying if they saw it go. The server pushes the game
        // state on every fresh connection, so by the time this shows, the
        // board and both clocks have already been reconciled against it.
        _notice = wasDown ? 'Back online. Your game is up to date.' : null;
      } else if (client.isReconnecting) {
        _notice = 'Connection lost. Reconnecting…';
      } else {
        // Not retrying: an expired session, or a build the server refuses.
        // That needs an answer from the player, so it stays on screen.
        _notice = client.lastDisconnect?.message;
      }
    });

    _recovered?.cancel();
    if (client.isConnected && wasDown) {
      _recovered = Timer(const Duration(seconds: 4), () {
        if (mounted) setState(() => _notice = null);
      });
    }
  }

  void _onEvent(ServerEvent event) {
    if (!mounted) return;
    switch (event) {
      case MatchFound():
        _startMatch(event);

      case MoveApplied():
        setState(() {
          // Our own optimistic move is confirmed; anything else is the
          // opponent's and has to be applied now.
          final wasOurs = _pending?.move.uci == event.uci;
          // The position before this move: for our own move the board has
          // already advanced optimistically, so the pending record is the only
          // place the earlier position still exists.
          _positions.add(wasOurs ? _pending!.before : _position);
          _movesPlayed.add(NormalMove.fromUci(event.uci));
          _pending = null;
          if (!wasOurs) {
            _position = _position.playUnchecked(NormalMove.fromUci(event.uci));
          }
          _lastMove = NormalMove.fromUci(event.uci);
          _sanHistory.add(event.san);
          _setClocks(event.whiteMs, event.blackMs);
        });
        _feedback(event.san);

      case MoveRejected():
        setState(() {
          final pending = _pending;
          if (pending != null && pending.seq == event.seq) {
            // Put the board back exactly as it was before we drew the move.
            _position = pending.before;
            _pending = null;
          }
          _notice = event.reason;
        });
        Sounds.instance.play(Sfx.illegal);

      case StateResume():
        setState(() {
          _gameId = event.gameId;
          _colour = event.yourColour;
          _you = event.you;
          _opponent = event.opponentProfile;
          _opponentId = event.opponent ?? _opponentId;
          _position = Chess.fromSetup(Setup.parseFen(event.fen));
          // A resume hands back UCI, so SAN and the per-ply positions are
          // rebuilt from it rather than guessed at.
          final replayed = replayUci(event.history);
          _sanHistory
            ..clear()
            ..addAll(replayed.sans.isEmpty ? event.history : replayed.sans);
          _positions
            ..clear()
            ..addAll(replayed.positions.take(replayed.moves.length));
          _movesPlayed
            ..clear()
            ..addAll(replayed.moves);
          _lastMove = event.history.isEmpty
              ? null
              : NormalMove.fromUci(event.history.last);
          _pending = null;
          _setClocks(event.whiteMs, event.blackMs);
          _notice = null;
        });

      case GameOver():
        unawaited(Telemetry.finishedGame(
          kind: 'online',
          outcome: event.outcomeFor(_colour),
          termination: event.reason,
          plyCount: _sanHistory.length,
        ));
        setState(() {
          _finished = event.describe(_colour);
          _pending = null;
        });
        Sounds.instance.play(Sfx.gameEnd);
        _celebrate(event);

      case RatingUpdate():
        setState(() => _ratingChange = event);

      case OpponentDisconnected():
        setState(
          () => _notice =
              'Your opponent disconnected. They have ${event.graceSeconds}s to return.',
        );

      case OpponentReconnected():
        setState(() => _notice = null);

      case OfferBotGame():
        setState(
          () =>
              _notice = 'Nobody is around right now. Try the computer instead?',
        );

      case Pong():
        break;
    }
  }

  void _setClocks(int whiteMs, int blackMs) {
    _whiteMs = whiteMs;
    _blackMs = blackMs;
    _clocksAsOf = DateTime.now();
  }

  /// The clock as it should look right now.
  ///
  /// Counted down locally between server messages so the display is smooth, and
  /// hard-corrected on every message that carries authoritative values. The
  /// server decides flag-fall; this only draws it.
  int _displayed(Side side) {
    final base = side == Side.white ? _whiteMs : _blackMs;
    if (_finished != null || _gameId == null) return base;
    if (_position.turn != side) return base;
    final elapsed = DateTime.now().difference(_clocksAsOf).inMilliseconds;
    return (base - elapsed).clamp(0, base);
  }

  void _feedback(String san) {
    if (san.contains('#')) {
      Haptics.heavy();
    } else if (san.contains('+')) {
      Haptics.heavy();
      Sounds.instance.play(Sfx.check);
    } else if (san.contains('x')) {
      Haptics.medium();
      Sounds.instance.play(Sfx.capture);
    } else {
      Haptics.selection();
      Sounds.instance.play(Sfx.move);
    }
  }

  void _onMove(NormalMove move) {
    final gameId = _gameId;
    if (gameId == null || _finished != null || _pending != null) return;
    if (_position.turn != _colour) return;

    final before = _position;
    final seq = widget.client.sendMove(gameId, move.uci);
    setState(() {
      // Drawn immediately; the echo will either confirm it or take it back.
      _position = _position.playUnchecked(move);
      _lastMove = move;
      _pending = (before: before, move: move, seq: seq);
    });
  }

  String _formatClock(int ms) {
    final total = (ms / 1000).ceil();
    final minutes = total ~/ 60;
    final seconds = total % 60;
    return '$minutes:${seconds.toString().padLeft(2, '0')}';
  }

  @override
  Widget build(BuildContext context) {
    _syncEval();
    final theme = Theme.of(context);
    final waiting = _gameId == null;
    final yourTurn = !waiting && _finished == null && _position.turn == _colour;

    return PopScope(
      canPop: _gameId == null || _finished != null,
      onPopInvokedWithResult: (didPop, _) async {
        if (didPop) return;
        // Captured before the await, so the dialog's own context going away
        // cannot leave us holding a stale one.
        final navigator = Navigator.of(context);
        if (await _confirmLeave()) navigator.pop();
      },
      child: Scaffold(
        appBar: AppBar(
          title: Text(waiting ? 'Finding a game' : widget.timeControl),
          actions: [
            IconButton(
              tooltip: 'Report a problem',
              icon: const Icon(Icons.flag_outlined),
              onPressed: () => ReportSheet.show(context, from: 'online game'),
            ),
            if (!waiting && _finished == null)
              TextButton(
                onPressed: () => widget.client.resign(_gameId!),
                child: const Text('Resign'),
              ),
            // Where Resign was: the one action a finished game still needs.
            if (_finished != null)
              TextButton.icon(
                onPressed: () => goHome(context),
                icon: const Icon(Icons.home_outlined, size: 18),
                label: const Text('Home'),
              ),
          ],
        ),
        body: SafeArea(
          child: Column(
            children: [
              if (_notice != null)
                Container(
                  width: double.infinity,
                  color: theme.colorScheme.secondaryContainer,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 16,
                    vertical: 8,
                  ),
                  child: Text(
                    _notice!,
                    style: theme.textTheme.bodySmall?.copyWith(
                      color: theme.colorScheme.onSecondaryContainer,
                    ),
                  ),
                ),
              if (waiting)
                const Expanded(
                  child: Center(
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        CircularProgressIndicator(),
                        SizedBox(height: 16),
                        Text('Looking for an opponent…'),
                      ],
                    ),
                  ),
                )
              else ...[
                _ClockRow(
                  name: _opponent.name,
                  rating: _opponent.ratingLabel,
                  time: _formatClock(
                    _displayed(_colour == Side.white ? Side.black : Side.white),
                  ),
                  active: !yourTurn && _finished == null,
                ),
                Expanded(
                  child: GameStage(
                    sans: _sanHistory,
                    previewPly: _previewPly,
                    onSeek: (ply) => setState(() => _previewPly = ply),
                    evalBar: _eval == null
                        ? null
                        : ListenableBuilder(
                            listenable: _eval!,
                            builder: (context, _) => EvalBar(
                              eval: _eval!.eval,
                              orientation: _colour,
                            ),
                          ),
                    board: ChessBoard(
                      position: _shownPosition,
                      orientation: _colour,
                      lastMove: _shownLastMove,
                      palette: Settings.instance.palette,
                      interactive:
                          yourTurn && _pending == null && _previewPly == null,
                      onMove: _onMove,
                    ),
                  ),
                ),
                _ClockRow(
                  name: _you.name,
                  rating: _you.ratingLabel,
                  time: _formatClock(_displayed(_colour)),
                  active: yourTurn,
                ),
                if (_voice != null)
                  VoiceBar(
                    controller: _voice!,
                    onBlock: _block,
                    onReport: _report,
                  ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 16),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        _finished ?? (yourTurn ? 'Your move' : 'Waiting…'),
                        style: theme.textTheme.titleMedium?.copyWith(
                          fontWeight: _finished != null
                              ? FontWeight.w700
                              : FontWeight.w500,
                        ),
                      ),
                      // Absent for an unrated game, and for the moment between
                      // the result and the write. Neither is worth a placeholder.
                      if (_ratingChange case final change?) ...[
                        const SizedBox(height: 4),
                        Text(
                          '${change.speed} ${change.label}',
                          style: theme.textTheme.bodyMedium?.copyWith(
                            color: change.delta > 0
                                ? const Color(0xFF1F8A5C)
                                : (change.delta < 0
                                      ? const Color(0xFFC0392B)
                                      : theme.colorScheme.onSurfaceVariant),
                            fontWeight: FontWeight.w600,
                            fontFeatures: const [FontFeature.tabularFigures()],
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _ClockRow extends StatelessWidget {
  const _ClockRow({
    required this.name,
    required this.rating,
    required this.time,
    required this.active,
  });

  final String name;

  /// Already carries the provisional `?`; see [PlayerProfile.ratingLabel].
  final String rating;
  final String time;
  final bool active;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 6),
      child: Row(
        children: [
          Expanded(
            child: Row(
              children: [
                // The name yields first: a long one must not push the rating
                // off the row, because the rating is the part that is read at
                // a glance.
                Flexible(
                  child: Text(
                    name,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.bodyMedium?.copyWith(
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                Text(
                  rating,
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ],
            ),
          ),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
            decoration: BoxDecoration(
              color: active
                  ? theme.colorScheme.primaryContainer
                  : theme.colorScheme.surfaceContainerHighest,
              borderRadius: BorderRadius.circular(6),
            ),
            child: Text(
              time,
              style: theme.textTheme.titleMedium?.copyWith(
                fontFeatures: const [FontFeature.tabularFigures()],
                fontWeight: active ? FontWeight.w700 : FontWeight.w500,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
