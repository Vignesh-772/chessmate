import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/haptics.dart';
import '../../core/settings.dart';
import '../../core/sound.dart';
import '../board/chess_board.dart';
import '../home/home_style.dart';
import 'lesson.dart';

/// The course, one lesson at a time.
///
/// Deliberately not a slideshow with a "next" button: every lesson is passed by
/// making the move on a real board. Somebody who has read that knights move in
/// an L still cannot play one, and reading is not the part they are stuck on.
class TutorialPage extends StatefulWidget {
  const TutorialPage({super.key, this.lessons = course, this.startAt = 0});

  final List<Lesson> lessons;
  final int startAt;

  @override
  State<TutorialPage> createState() => _TutorialPageState();
}

class _TutorialPageState extends State<TutorialPage> {
  late int _index = widget.startAt.clamp(0, widget.lessons.length - 1);
  late Position _position = _lesson.position;

  NormalMove? _lastMove;
  bool _solved = false;
  bool _wrong = false;
  bool _showingHint = false;

  Lesson get _lesson => widget.lessons[_index];

  void _onMove(NormalMove move) {
    if (_solved) return;
    if (!_lesson.accepts(move)) {
      // Wrong move: say so and put the board back, rather than playing it and
      // leaving them somewhere the lesson no longer makes sense.
      setState(() => _wrong = true);
      Sounds.instance.play(Sfx.illegal);
      Haptics.light();
      return;
    }
    setState(() {
      _position = _position.playUnchecked(move);
      _lastMove = move;
      _solved = true;
      _wrong = false;
    });
    Sounds.instance.play(Sfx.move);
    Haptics.medium();
    TutorialProgress.instance.markDone(_lesson.id);
  }

  void _showMe() {
    final move = _lesson.solution(_position);
    if (move == null) return;
    setState(() => _showingHint = true);
    _onMove(move);
  }

  void _next() {
    if (_index + 1 >= widget.lessons.length) {
      Navigator.of(context).pop();
      return;
    }
    setState(() {
      _index++;
      _position = _lesson.position;
      _lastMove = null;
      _solved = false;
      _wrong = false;
      _showingHint = false;
    });
  }

  void _again() {
    setState(() {
      _position = _lesson.position;
      _lastMove = null;
      _solved = false;
      _wrong = false;
      _showingHint = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    final lesson = _lesson;
    return Scaffold(
      backgroundColor: ground,
      appBar: AppBar(
        backgroundColor: ground,
        foregroundColor: buff,
        elevation: 0,
        title: Text(lesson.title),
        actions: [
          Padding(
            padding: const EdgeInsets.only(right: 16),
            child: Center(
              child: Text(
                '${_index + 1} of ${widget.lessons.length}',
                style: const TextStyle(
                  color: muted,
                  fontSize: 12.5,
                  fontFeatures: [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ),
        ],
      ),
      body: SafeArea(
        top: false,
        child: Column(
          children: [
            LinearProgressIndicator(
              value: (_index + (_solved ? 1 : 0)) / widget.lessons.length,
              color: brass,
              backgroundColor: hairline,
              minHeight: 3,
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 16, 20, 12),
              child: Text(
                lesson.instruction,
                style: const TextStyle(
                  color: buff,
                  fontSize: 15,
                  height: 1.45,
                ),
              ),
            ),
            Expanded(
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 12),
                child: Center(
                  child: AspectRatio(
                    aspectRatio: 1,
                    child: ChessBoard(
                      position: _position,
                      orientation: Side.white,
                      lastMove: _lastMove,
                      interactive: !_solved,
                      palette: Settings.instance.palette,
                      onMove: _onMove,
                    ),
                  ),
                ),
              ),
            ),
            _Feedback(
              lesson: lesson,
              solved: _solved,
              wrong: _wrong,
              usedHelp: _showingHint,
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 8, 20, 20),
              child: _solved
                  ? Row(
                      children: [
                        Expanded(
                          child: OutlinedButton(
                            onPressed: _again,
                            style: OutlinedButton.styleFrom(
                              foregroundColor: buff,
                              side: const BorderSide(color: hairline),
                            ),
                            child: const Text('Try again'),
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          flex: 2,
                          child: PrimaryButton(
                            label: _index + 1 >= widget.lessons.length
                                ? 'Finish'
                                : 'Next lesson',
                            onPressed: _next,
                          ),
                        ),
                      ],
                    )
                  : Row(
                      children: [
                        if (lesson.hint != null)
                          Expanded(
                            child: OutlinedButton(
                              onPressed: () =>
                                  setState(() => _showingHint = true),
                              style: OutlinedButton.styleFrom(
                                foregroundColor: buff,
                                side: const BorderSide(color: hairline),
                              ),
                              child: const Text('Hint'),
                            ),
                          ),
                        if (lesson.hint != null) const SizedBox(width: 10),
                        Expanded(
                          child: OutlinedButton(
                            onPressed: _showMe,
                            style: OutlinedButton.styleFrom(
                              foregroundColor: muted,
                              side: const BorderSide(color: hairline),
                            ),
                            child: const Text('Show me'),
                          ),
                        ),
                      ],
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

class _Feedback extends StatelessWidget {
  const _Feedback({
    required this.lesson,
    required this.solved,
    required this.wrong,
    required this.usedHelp,
  });

  final Lesson lesson;
  final bool solved;
  final bool wrong;
  final bool usedHelp;

  @override
  Widget build(BuildContext context) {
    final (text, colour) = switch ((solved, wrong, usedHelp)) {
      (true, _, true) => ('${lesson.success}  Try it yourself now.', brass),
      (true, _, false) => (lesson.success, winGreen),
      (false, true, _) => (
          'Not that one. ${lesson.hint ?? 'Read the instruction again.'}',
          const Color(0xFFC0563F),
        ),
      _ when usedHelp && lesson.hint != null => (lesson.hint!, brass),
      _ => ('', muted),
    };

    return SizedBox(
      height: 62,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 6),
        child: Align(
          alignment: Alignment.topLeft,
          child: Text(
            text,
            style: TextStyle(color: colour, fontSize: 13.5, height: 1.35),
          ),
        ),
      ),
    );
  }
}
