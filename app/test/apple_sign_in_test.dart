import 'dart:convert';

import 'package:chessmate/core/auth/apple_identity.dart';
import 'package:chessmate/core/auth/auth_client.dart';
import 'package:chessmate/features/account/sign_in.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:sign_in_with_apple/sign_in_with_apple.dart';

const _session = '''
{"access_token":"a","refresh_token":"r","expires_in":900,
 "user":{"id":"11111111-1111-1111-1111-111111111111","display_name":"Ada",
         "age_bracket":"adult","is_guest":false,"may_use_voice":true}}
''';

const _needsBracket =
    '{"error":"age_bracket_required","message":"a new account must state its age bracket"}';

List<Map<String, dynamic>> sent = [];

/// Stands in for the plugin, which has no platform channel under flutter_test.
class FakeApple implements AppleIdentitySource {
  FakeApple({this.available = true, this.attempt = _granted});

  static const AppleAttempt _granted = (
    idToken: 'apple-id-token',
    displayName: 'Ada Lovelace',
    cancelled: false,
  );

  final bool available;
  final AppleAttempt attempt;

  @override
  Future<bool> get isAvailable async => available;

  @override
  Future<AppleAttempt> signIn() async => attempt;
}

AuthClient client(List<({int status, String body})> replies) {
  var call = 0;
  return AuthClient(
    baseUrl: 'https://example.invalid',
    httpClient: MockClient((request) async {
      sent.add(jsonDecode(request.body) as Map<String, dynamic>);
      final reply = replies[call.clamp(0, replies.length - 1)];
      call++;
      return http.Response(reply.body, reply.status);
    }),
  );
}

Future<SignInOutcome?> Function() start(
  WidgetTester tester,
  AuthClient auth,
  AppleIdentitySource apple,
) {
  SignInOutcome? outcome;
  return () async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Builder(
            builder: (context) => TextButton(
              onPressed: () async =>
                  outcome = await ensureSignedIn(context, auth, apple: apple),
              child: const Text('go'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('go'));
    await tester.pumpAndSettle();
    return outcome;
  };
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    sent = [];
  });

  testWidgets('Apple is offered only where the platform can do it', (
    tester,
  ) async {
    await start(tester, client([]), FakeApple(available: false))();
    expect(
      find.byType(SignInWithAppleButton),
      findsNothing,
      reason: 'an Apple button on Android would open nothing',
    );
  });

  testWidgets('Apple is offered beside Google where it is available', (
    tester,
  ) async {
    await start(tester, client([]), FakeApple())();
    expect(
      find.byType(SignInWithAppleButton),
      findsOneWidget,
      reason: 'App Review rejects an iOS app offering Google without Apple',
    );
    expect(find.text('Continue with Google'), findsOneWidget);
  });

  testWidgets(
    'a new Apple account is asked its age once and keeps the name Apple sent',
    (tester) async {
      final auth = client([
        (status: 400, body: _needsBracket),
        (status: 200, body: _session),
      ]);
      await start(tester, auth, FakeApple())();

      await tester.tap(find.byType(SignInWithAppleButton));
      await tester.pumpAndSettle();

      expect(
        sent.first,
        allOf(
          containsPair('provider', 'apple'),
          containsPair('token', 'apple-id-token'),
          isNot(contains('age_bracket')),
        ),
        reason:
            'the first exchange carries no bracket: a returning Apple account '
            'must not be able to re-answer the age question',
      );
      expect(find.text('How old are you?'), findsOneWidget);

      await tester.tap(find.text('18 or over'));
      await tester.pumpAndSettle();

      expect(
        sent.last,
        allOf(contains('age_bracket'), containsPair('display_name', 'Ada Lovelace')),
        reason:
            'Apple sends the name once; the retry is the request that creates '
            'the account, so dropping the name there loses it for good',
      );
      expect(auth.isSignedIn, isTrue);
    },
  );

  testWidgets('backing out of the Apple sheet says nothing and sends nothing', (
    tester,
  ) async {
    final run = start(
      tester,
      client([]),
      FakeApple(attempt: (idToken: null, displayName: null, cancelled: true)),
    );
    await run();
    await tester.tap(find.byType(SignInWithAppleButton));
    await tester.pumpAndSettle();

    expect(sent, isEmpty, reason: 'there was no token to send');
    expect(
      find.byType(BottomSheet),
      findsNothing,
      reason: 'changing your mind is not a failure worth a sheet',
    );
  });
}
