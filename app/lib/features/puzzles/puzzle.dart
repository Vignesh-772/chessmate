import 'dart:convert';

import 'package:dartchess/dartchess.dart';
import 'package:flutter/services.dart' show rootBundle;
import 'package:shared_preferences/shared_preferences.dart';

/// A position with one clearly best move.
class Puzzle {
  const Puzzle({
    required this.name,
    required this.theme,
    required this.fen,
    required this.solution,
    required this.solutionSan,
    this.hint,
    this.mateIn,
  });

  final String name;
  final String theme;
  final String fen;

  /// The move that solves it, in UCI.
  final String solution;
  final String solutionSan;
  final String? hint;
  final int? mateIn;

  Position get position => Chess.fromSetup(Setup.parseFen(fen));
  Side get sideToMove => position.turn;

  factory Puzzle.fromJson(Map<String, dynamic> json) => Puzzle(
    name: json['name'] as String,
    theme: json['theme'] as String,
    fen: json['fen'] as String,
    solution: json['solution'] as String,
    solutionSan: json['solution_san'] as String,
    hint: json['hint'] as String?,
    mateIn: json['mate_in'] as int?,
  );

  Map<String, dynamic> toJson() => {
    'name': name,
    'theme': theme,
    'fen': fen,
    'solution': solution,
    'solution_san': solutionSan,
    'hint': hint,
    'mate_in': mateIn,
  };
}

/// Where puzzles come from: a small built-in set, plus the positions where this
/// player actually went wrong.
class PuzzleStore {
  PuzzleStore._();

  static final PuzzleStore instance = PuzzleStore._();

  static const _savedKey = 'saved_puzzles';
  static const _maxSaved = 60;

  List<Puzzle>? _builtIn;
  List<Puzzle> _saved = const [];

  List<Puzzle> get saved => _saved;

  Future<List<Puzzle>> builtIn() async {
    if (_builtIn != null) return _builtIn!;
    final raw = await rootBundle.loadString('assets/puzzles.json');
    final decoded = jsonDecode(raw) as Map<String, dynamic>;
    _builtIn = [
      for (final p in decoded['puzzles'] as List<dynamic>)
        Puzzle.fromJson(p as Map<String, dynamic>),
    ];
    return _builtIn!;
  }

  /// The puzzle of the day.
  ///
  /// Chosen by date rather than at random so everyone playing today gets the
  /// same one, and so it does not change when the app is reopened.
  Future<Puzzle?> daily(DateTime day) async {
    final all = await builtIn();
    if (all.isEmpty) return null;
    final index = day.toUtc().difference(DateTime.utc(2026, 1, 1)).inDays;
    return all[index.abs() % all.length];
  }

  Future<void> loadSaved() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final raw = prefs.getStringList(_savedKey) ?? const [];
      _saved = [
        for (final entry in raw)
          Puzzle.fromJson(jsonDecode(entry) as Map<String, dynamic>),
      ];
    } on Object {
      _saved = const [];
    }
  }

  /// Keeps a position the player got wrong, to practise later.
  ///
  /// Silently ignores duplicates: replaying the same review twice should not
  /// fill the list with the same mistake.
  Future<void> save(Puzzle puzzle) async {
    if (_saved.any((p) => p.fen == puzzle.fen)) return;
    _saved = [puzzle, ..._saved].take(_maxSaved).toList();
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setStringList(_savedKey, [
        for (final p in _saved) jsonEncode(p.toJson()),
      ]);
    } on Object {
      // The in-memory list still works for this session.
    }
  }

  Future<void> clearSaved() async {
    _saved = const [];
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.remove(_savedKey);
    } on Object {
      // Nothing to do.
    }
  }
}
