import 'dart:convert';

import 'package:chessmate/features/profile/profile.dart';
import 'package:flutter_test/flutter_test.dart';

Profile profileWith(List<String> linked) => Profile.fromJson(
      jsonDecode(jsonEncode({
        'user': {
          'id': 'u1',
          'public_id': 'BV2664',
          'display_name': 'Wily Rook',
          'age_bracket': 'adult',
          'is_guest': true,
          'linked_providers': linked,
        },
        'ratings': <dynamic>[],
        'wins': 0,
        'draws': 0,
        'losses': 0,
        'points': 0,
        'coins': 0,
        'recent_games': <dynamic>[],
      })) as Map<String, dynamic>,
    );

void main() {
  group('what an account is', () {
    test('is real from the start, whatever is linked to it', () {
      // "Guest" described how the account was made, never what it is. It has a
      // name, a player id and a rating from first launch.
      final fresh = profileWith([]);
      expect(fresh.publicId, 'BV2664');
      expect(fresh.displayName, 'Wily Rook');
      expect(fresh.headline.rating, 1500);
    });

    test('is recoverable only once something is linked', () {
      // This is the distinction that actually matters to somebody: not whether
      // the account is real, but whether they can reach it from another phone.
      expect(profileWith([]).isRecoverable, isFalse);
      expect(profileWith(['email']).isRecoverable, isTrue);
      expect(profileWith(['email']).hasEmail, isTrue);
      expect(profileWith(['google']).hasEmail, isFalse);
      expect(profileWith(['google']).isRecoverable, isTrue);
    });

    test('is_guest is ignored entirely', () {
      // The server still records how the account started, and the client must
      // not present that as status: an account stays is_guest forever even
      // after an email is linked to it.
      final linked = profileWith(['email']);
      expect(linked.isRecoverable, isTrue,
          reason: 'linked, despite is_guest still being true on the wire');
    });
  });
}
