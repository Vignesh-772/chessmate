import 'package:flutter/widgets.dart';

/// Back to the home screen from wherever a game ended.
///
/// Pops to the first route rather than pushing a new home page, so the home
/// screen keeps its state and the stack does not grow by one every game. The
/// home page is the root route (see `main.dart`); anything above it is a
/// game, a review, or a sheet, and all of it goes.
void goHome(BuildContext context) {
  Navigator.of(context).popUntil((route) => route.isFirst);
}
