import 'package:chessmate/features/tournaments/share_code.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('reading a shared code', () {
    test('takes a bare code', () {
      expect(JoinLinks.codeFrom('G3HMS'), 'G3HMS');
      expect(JoinLinks.codeFrom('  g3hms  '), 'G3HMS');
    });

    test('takes the link somebody was actually sent', () {
      // People paste whichever of the two they received. Refusing the link
      // would be pedantry.
      expect(JoinLinks.codeFrom(JoinLinks.room('G3HMS')), 'G3HMS');
      expect(JoinLinks.codeFrom(JoinLinks.arena('P4VJG')), 'P4VJG');
      expect(
        JoinLinks.codeFrom('https://chessmate.vickyapp.in/room/G3HMS?from=chat'),
        'G3HMS',
        reason: 'messaging apps append their own tracking',
      );
    });

    test('refuses things that are not codes', () {
      expect(JoinLinks.codeFrom(''), isNull);
      expect(JoinLinks.codeFrom('   '), isNull);
      expect(JoinLinks.codeFrom('hey, want a game?'), isNull);
      expect(JoinLinks.codeFrom('ab'), isNull, reason: 'too short');
    });

    test('links are https, not a custom scheme', () {
      // A custom scheme on a phone without the app installed produces an error
      // page, which is a poor first impression for somebody being invited.
      expect(JoinLinks.room('G3HMS'), startsWith('https://'));
      expect(JoinLinks.arena('G3HMS'), startsWith('https://'));
    });
  });
}
